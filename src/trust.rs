//! Trust: a wizard the user approved with `korin trust` runs without gates or pauses, while
//! it holds the bytes it held then. The store is a file in the user's state directory, keyed
//! by the wizard's path, with a digest of its manifest: every source the wizard compiled from,
//! every script it runs, and every other executable it runs by path.
//!
//! Trust guards against the wizard changing, not against someone who can write files as the
//! user: such a writer could edit the store itself.

use std::fs::{DirBuilder, OpenOptions};
use std::io::Write as _;
use std::os::unix::fs::{DirBuilderExt as _, MetadataExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};

use kdl::KdlDocument;
use sha2::{Digest as _, Sha256};

use crate::ir::{Exe, Program};

/// The store's file name, in the state directory.
const STORE: &str = "trust.kdl";
/// The lock that grant and revoke hold while they rewrite the store.
const LOCK: &str = "trust.lock";

/// Every source a wizard compiled from, and every script and path executable it runs, each
/// with its hash.
#[derive(Debug, Clone)]
pub struct Manifest {
    /// `(identity, sha256)`, sorted by identity: `source:<key>` and `exe:<path>`.
    entries: Vec<(String, Vec<u8>)>,
    /// What could not be read. A manifest with any is incomplete, and trusts nothing.
    pub missing: Vec<String>,
}

impl Manifest {
    /// The manifest of a compiled program. Sources come as the compiler read them;
    /// executables are read now, from where a run would find them.
    pub fn of(program: &Program) -> Self {
        let mut entries = Vec::new();
        let mut missing = Vec::new();
        for (key, file) in &program.sources {
            entries.push((format!("source:{key}"), sha256(file.text.as_bytes())));
        }
        for exe in program.trusted_executables() {
            let resolved = match exe {
                Exe::Name(name) => crate::run::find_on_path(name),
                Exe::Path(path) => crate::run::is_executable(path).then(|| path.clone()),
            };
            match resolved.map(|path| (std::fs::read(&path), path)) {
                Some((Ok(bytes), path)) => {
                    entries.push((format!("exe:{}", path.display()), sha256(&bytes)));
                }
                _ => missing.push(exe.display()),
            }
        }
        entries.sort();
        entries.dedup();
        Self { entries, missing }
    }

    /// Whether every source and script could be read.
    pub fn complete(&self) -> bool {
        self.missing.is_empty()
    }

    /// One hash over every entry, each field preceded by its length, as lowercase hex.
    pub fn digest(&self) -> String {
        let mut hasher = Sha256::new();
        for (identity, hash) in &self.entries {
            hasher.update((identity.len() as u64).to_be_bytes());
            hasher.update(identity.as_bytes());
            hasher.update((hash.len() as u64).to_be_bytes());
            hasher.update(hash);
        }
        hex(&hasher.finalize())
    }

    /// The hash the executable at `path` had when the manifest was made.
    pub fn executable(&self, path: &Path) -> Option<&[u8]> {
        let identity = format!("exe:{}", path.display());
        self.entries
            .iter()
            .find(|(id, _)| *id == identity)
            .map(|(_, hash)| hash.as_slice())
    }
}

fn sha256(bytes: &[u8]) -> Vec<u8> {
    Sha256::digest(bytes).to_vec()
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::new(), |mut out, b| {
        let _ = write!(out, "{b:02x}");
        out
    })
}

/// Why the store cannot be used. Each one leaves every wizard untrusted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Problem {
    /// No absolute `KORIN_STATE`, `XDG_STATE_HOME` or `HOME` to put the store under.
    NoHome,
    /// The store or its directory is not the user's own, or others may write to it.
    Unsafe(String),
    /// The store is not a trust file korin can read.
    Malformed(String),
    /// Reading or writing the store failed.
    Io(String),
}

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Problem::NoHome => write!(
                f,
                "trust is off: no absolute KORIN_STATE, XDG_STATE_HOME or HOME"
            ),
            Problem::Unsafe(why) | Problem::Malformed(why) | Problem::Io(why) => {
                write!(f, "trust is off: {why}")
            }
        }
    }
}

/// One trusted wizard, as the store records it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// The wizard's canonical path.
    pub path: String,
    /// The manifest's digest when the user trusted it.
    pub digest: String,
    /// When the user trusted it, as an RFC 3339 timestamp.
    pub at: String,
}

/// The state directory: `KORIN_STATE`, else `$XDG_STATE_HOME/korin`, else
/// `$HOME/.local/state/korin`. Each must be an absolute path to count.
///
/// # Errors
///
/// [`Problem::NoHome`] when none of them is an absolute path.
pub fn state_dir() -> Result<PathBuf, Problem> {
    let absolute = |name: &str| {
        std::env::var_os(name)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    };
    if let Some(dir) = absolute("KORIN_STATE") {
        return Ok(dir);
    }
    if let Some(dir) = absolute("XDG_STATE_HOME") {
        return Ok(dir.join("korin"));
    }
    absolute("HOME")
        .map(|home| home.join(".local").join("state").join("korin"))
        .ok_or(Problem::NoHome)
}

/// Fails unless `path` belongs to the user and no one else may write to it.
fn check_private(path: &Path) -> Result<(), Problem> {
    let meta = std::fs::metadata(path)
        .map_err(|e| Problem::Io(format!("cannot read {}: {e}", path.display())))?;
    if meta.uid() != nix::unistd::geteuid().as_raw() {
        return Err(Problem::Unsafe(format!(
            "{} belongs to another user",
            path.display()
        )));
    }
    if meta.mode() & 0o022 != 0 {
        return Err(Problem::Unsafe(format!(
            "others may write to {}",
            path.display()
        )));
    }
    Ok(())
}

/// Reads the store in `dir`. A missing directory or file holds no entries.
///
/// # Errors
///
/// A [`Problem`] when the store is unsafe, unreadable or not a trust file.
pub fn read(dir: &Path) -> Result<Vec<Entry>, Problem> {
    if !dir.exists() {
        return Ok(Vec::new());
    }
    check_private(dir)?;
    let file = dir.join(STORE);
    if !file.exists() {
        return Ok(Vec::new());
    }
    check_private(&file)?;
    let text = std::fs::read_to_string(&file)
        .map_err(|e| Problem::Io(format!("cannot read {}: {e}", file.display())))?;
    parse(&text).map_err(|why| Problem::Malformed(format!("{} {why}", file.display())))
}

fn parse(text: &str) -> Result<Vec<Entry>, String> {
    let doc = KdlDocument::parse_v2(text).map_err(|_| "is not valid KDL".to_string())?;
    let mut entries = Vec::new();
    for node in doc.nodes() {
        if node.name().value() != "trust" {
            return Err(format!("has an unknown node `{}`", node.name().value()));
        }
        let path = node
            .entries()
            .iter()
            .find(|e| e.name().is_none())
            .and_then(|e| e.value().as_string());
        let prop = |name: &str| node.get(name).and_then(|v| v.as_string());
        match (path, prop("digest"), prop("at")) {
            (Some(path), Some(digest), Some(at)) => entries.push(Entry {
                path: path.to_string(),
                digest: digest.to_string(),
                at: at.to_string(),
            }),
            _ => return Err("has a `trust` node without its path, digest or time".into()),
        }
    }
    Ok(entries)
}

fn render(entries: &[Entry]) -> String {
    use std::fmt::Write as _;
    let mut out = String::new();
    for entry in entries {
        let _ = writeln!(
            out,
            "trust {} digest={} at={}",
            kdl_string(&entry.path),
            kdl_string(&entry.digest),
            kdl_string(&entry.at)
        );
    }
    out
}

/// A KDL quoted string. Quotes, backslashes and every control character are escaped, since
/// KDL forbids some code points inside strings, and a path may hold any of them.
fn kdl_string(text: &str) -> String {
    use std::fmt::Write as _;
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if c.is_control()
                || matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}') =>
            {
                let _ = write!(out, "\\u{{{:x}}}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Changes the store in `dir` under its lock: reads it, applies `change`, and writes it to
/// a new private file that then replaces the old one.
fn update<T>(dir: &Path, change: impl FnOnce(&mut Vec<Entry>) -> T) -> Result<T, Problem> {
    let io = |what: &str, e: std::io::Error| Problem::Io(format!("cannot {what}: {e}"));
    if !dir.exists() {
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
            .map_err(|e| io(&format!("create {}", dir.display()), e))?;
    }
    check_private(dir)?;
    let lock = OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(dir.join(LOCK))
        .map_err(|e| io("open the trust lock", e))?;
    let _lock = nix::fcntl::Flock::lock(lock, nix::fcntl::FlockArg::LockExclusive)
        .map_err(|(_, e)| Problem::Io(format!("cannot lock the trust store: {e}")))?;
    let mut entries = read(dir)?;
    let result = change(&mut entries);
    let text = render(&entries);
    // Never write a store that would not read back as written: it would turn trust off.
    if parse(&text).as_ref() != Ok(&entries) {
        return Err(Problem::Io(
            "cannot write the trust store: an entry does not survive a round trip".into(),
        ));
    }
    let temp = dir.join(format!("{STORE}.{}", std::process::id()));
    let _ = std::fs::remove_file(&temp);
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temp)
        .map_err(|e| io("write the trust store", e))?;
    file.write_all(text.as_bytes())
        .and_then(|()| file.sync_all())
        .map_err(|e| io("write the trust store", e))?;
    std::fs::rename(&temp, dir.join(STORE)).map_err(|e| io("replace the trust store", e))?;
    Ok(result)
}

/// Records `program` as trusted, with its manifest's digest now.
///
/// # Errors
///
/// A message when the wizard says `trust never`, a script cannot be read, or the store
/// cannot be used.
pub fn grant(program: &Program) -> Result<(), String> {
    if program.trust_never {
        return Err("the wizard says `trust never`".into());
    }
    let manifest = Manifest::of(program);
    if !manifest.complete() {
        return Err(format!("cannot read {}", manifest.missing.join(", ")));
    }
    let dir = state_dir().map_err(|p| p.to_string())?;
    let path = program.file.path.display().to_string();
    let entry = Entry {
        path: path.clone(),
        digest: manifest.digest(),
        at: jiff::Timestamp::now()
            .round(jiff::Unit::Second)
            .map_or_else(|_| jiff::Timestamp::now().to_string(), |t| t.to_string()),
    };
    update(&dir, |entries| {
        entries.retain(|e| e.path != path);
        entries.push(entry);
        entries.sort_by(|a, b| a.path.cmp(&b.path));
    })
    .map_err(|p| p.to_string())
}

/// Removes the entry for the wizard at `path`, a canonical path. Tells whether there was one.
///
/// # Errors
///
/// A message when the store cannot be used.
pub fn revoke(path: &Path) -> Result<bool, String> {
    let dir = state_dir().map_err(|p| p.to_string())?;
    let path = path.display().to_string();
    update(&dir, |entries| {
        let before = entries.len();
        entries.retain(|e| e.path != path);
        entries.len() != before
    })
    .map_err(|p| p.to_string())
}

/// Every entry in the store.
///
/// # Errors
///
/// A message when the store cannot be used.
pub fn list() -> Result<Vec<Entry>, String> {
    let dir = state_dir().map_err(|p| p.to_string())?;
    read(&dir).map_err(|p| p.to_string())
}

/// Whether a run of `program` is trusted, and if not, why, when it is worth saying.
#[derive(Debug, Clone)]
pub enum State {
    /// Trusted: the manifest matches the store. Each stage still checks its own scripts.
    Trusted(Manifest),
    /// Not trusted. The note says why, when the wizard was trusted once or the store is
    /// broken; a wizard never trusted gets none.
    Untrusted(Option<String>),
}

/// Whether `program` is trusted now.
pub fn state(program: &Program) -> State {
    if program.trust_never {
        return State::Untrusted(None);
    }
    let entries = match state_dir().and_then(|dir| read(&dir)) {
        Ok(entries) => entries,
        Err(Problem::NoHome) => return State::Untrusted(None),
        Err(problem) => return State::Untrusted(Some(problem.to_string())),
    };
    let path = program.file.path.display().to_string();
    let Some(entry) = entries.iter().find(|e| e.path == path) else {
        return State::Untrusted(None);
    };
    let manifest = Manifest::of(program);
    if !manifest.complete() {
        return State::Untrusted(Some(format!(
            "not trusted: cannot read {}",
            manifest.missing.join(", ")
        )));
    }
    if manifest.digest() != entry.digest {
        return State::Untrusted(Some(
            "not trusted: the wizard or a script changed since `korin trust`".into(),
        ));
    }
    State::Trusted(manifest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_store_round_trips() {
        let entries = vec![Entry {
            path: "/a/\"q\" b\\\u{1b}[31m\u{7f}\u{202e}.korin".into(),
            digest: "ab".into(),
            at: "2026-12-10T18:00:00Z".into(),
        }];
        assert_eq!(parse(&render(&entries)).unwrap(), entries);
        assert!(parse("other 1").is_err());
        assert!(parse("trust \"/a\"").is_err());
        assert!(parse("{").is_err());
    }

    #[test]
    fn the_digest_keeps_fields_apart() {
        let a = Manifest {
            entries: vec![("ab".into(), vec![1]), ("c".into(), vec![2])],
            missing: Vec::new(),
        };
        let b = Manifest {
            entries: vec![("a".into(), vec![1]), ("bc".into(), vec![2])],
            missing: Vec::new(),
        };
        assert_ne!(a.digest(), b.digest());
    }
}
