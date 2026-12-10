use std::io::IsTerminal as _;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand, ValueEnum};
use korin::compile::compile_path;
use korin::diag::Diag;
use korin::theme::{Choice, Theme};

/// A guided runbook language: every command is shown before it runs.
#[derive(Parser)]
#[command(version, about)]
struct Cli {
    /// When to use color: `auto` colors a terminal unless `NO_COLOR` is set. Also set by the
    /// config key `color`; the default is `auto`.
    #[arg(long, value_enum, global = true)]
    color: Option<ColorArg>,
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Clone, Copy, ValueEnum)]
enum ColorArg {
    Auto,
    Always,
    Never,
}

impl From<ColorArg> for Choice {
    fn from(arg: ColorArg) -> Self {
        match arg {
            ColorArg::Auto => Choice::Auto,
            ColorArg::Always => Choice::Always,
            ColorArg::Never => Choice::Never,
        }
    }
}

#[derive(Subcommand)]
enum Cmd {
    /// Parse and check a wizard without running anything.
    Check {
        /// The wizard file. `--from x.korin` with no stage also names it.
        file: Option<PathBuf>,
        /// Output format for diagnostics.
        #[arg(long, value_enum, default_value_t = Format::Human)]
        format: Format,
        /// Also list what a run that starts at this stage (title or number) asks for. With
        /// no stage, pick one from a list.
        #[arg(long, num_args = 0..=1, value_name = "STAGE")]
        #[expect(
            clippy::option_option,
            reason = "clap tells an absent, bare and valued --from apart"
        )]
        from: Option<Option<String>>,
    },
    /// Print every stage and command, with placeholders for values not yet known.
    Plan {
        /// The wizard file.
        file: PathBuf,
    },
    /// Run a wizard. Each stage is shown, and approved at its gate, before it runs.
    Run {
        /// The wizard file. `--from x.korin` with no stage also names it.
        file: Option<PathBuf>,
        /// A value for a param or an `ask`, as `name=value`. Repeatable.
        #[arg(long = "param", value_name = "NAME=VALUE", value_parser = parse_param)]
        params: Vec<(String, String)>,
        /// Approve every gate. Allowed only without a terminal, for wizards that declare `unattended allowed`.
        #[arg(long)]
        yes: bool,
        /// Start at this stage (title or number). Earlier stages count as done in an earlier
        /// run; a later stage that reads their values asks for them. With no stage, pick one
        /// from a list.
        #[arg(long, num_args = 0..=1, value_name = "STAGE")]
        #[expect(
            clippy::option_option,
            reason = "clap tells an absent, bare and valued --from apart"
        )]
        from: Option<Option<String>>,
        /// Skip this stage (title or number), and the stages that need its values. Repeatable.
        #[arg(long = "skip", value_name = "STAGE")]
        skip: Vec<String>,
        /// Skip the preflight.
        #[arg(long)]
        skip_preflight: bool,
        /// A value for a capture or expect of a skipped stage, as `name=value`. Repeatable.
        #[arg(long = "set", value_name = "NAME=VALUE", value_parser = parse_param)]
        set: Vec<(String, String)>,
        /// Seconds between SIGTERM and SIGKILL when korin ends a command (at most 3600).
        #[arg(long, default_value_t = 10, value_parser = clap::value_parser!(u64).range(0..=3600))]
        kill_grace: u64,
        /// Show a script in full at its gate when it has at most this many lines; 0 never shows
        /// it. Also set by `KORIN_SCRIPT_LINES` or the config key `script-lines`; default 20.
        #[arg(long, value_name = "N")]
        script_lines: Option<usize>,
        /// Answer gates and `confirm` with y or n and then Enter, instead of a single key. Also
        /// set by `KORIN_REQUIRE_ENTER=1` or the config key `require-enter`.
        #[arg(long)]
        require_enter: bool,
        /// Gate this run as usual, even if `korin trust` covers the wizard.
        #[arg(long)]
        gates: bool,
    },
    /// Run a wizard without gates or pauses from now on, while it, its scripts and the
    /// executables it runs by path stay as they are. `confirm`, `ask` and checks still ask.
    Trust {
        /// The wizard file.
        #[arg(required_unless_present = "list")]
        file: Option<PathBuf>,
        /// Stop trusting the wizard.
        #[arg(long, conflicts_with = "list")]
        revoke: bool,
        /// List every trusted wizard, and whether it is still as it was.
        #[arg(long)]
        list: bool,
    },
    /// Format wizard and module files in place.
    Fmt {
        /// Wizard and module files to format.
        files: Vec<PathBuf>,
        /// Report files that are not formatted, without changing them.
        #[arg(long)]
        check: bool,
    },
    /// List the built-in modules and their templates.
    Modules,
    /// Show the config file's path and each setting's value, with where it comes from.
    Config,
}

#[derive(Clone, Copy, ValueEnum)]
enum Format {
    Human,
    Json,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let flags = korin::config::Flags {
        require_enter: matches!(
            &cli.command,
            Cmd::Run {
                require_enter: true,
                ..
            }
        ),
        script_lines: match &cli.command {
            Cmd::Run { script_lines, .. } => *script_lines,
            _ => None,
        },
        color: cli.color.map(Choice::from),
    };
    // The config can set the color, so its own errors use the flag's color, or none.
    let config = match korin::config::load() {
        Ok(config) => config,
        Err(diags) => {
            let choice = flags.color.unwrap_or_default();
            let diagnostics = Theme::stderr(choice).diagnostics();
            let _ = miette::set_hook(Box::new(move |_| {
                Box::new(
                    miette::MietteHandlerOpts::new()
                        .graphical_theme(diagnostics.clone())
                        .build(),
                )
            }));
            report(&diags, Format::Human);
            return ExitCode::FAILURE;
        }
    };
    let effective = korin::config::resolve(&config, flags);
    let choice = effective.color.0;
    let diagnostics = Theme::stderr(choice).diagnostics();
    // Diagnostics are always graphical; the theme alone decides color. `force_graphical(false)`
    // would mean "narrated", the screen-reader format, so it is never set.
    let _ = miette::set_hook(Box::new(move |_| {
        Box::new(
            miette::MietteHandlerOpts::new()
                .graphical_theme(diagnostics.clone())
                .build(),
        )
    }));
    match cli.command {
        Cmd::Check { file, format, from } => match select(file, from) {
            Ok((_, Start::Pick)) if matches!(format, Format::Json) => {
                usage("--from needs a stage with --format json")
            }
            Ok((file, from)) => check(&file, format, from, Theme::stderr(choice), choice),
            Err(message) => usage(&message),
        },
        Cmd::Plan { file } => plan(&file, Theme::stdout(choice)),
        Cmd::Run {
            file,
            params,
            yes,
            from,
            skip,
            skip_preflight,
            set,
            kill_grace,
            require_enter: _,
            script_lines: _,
            gates,
        } => match select(file, from) {
            Ok((file, from)) => run(
                &file,
                params,
                (yes, gates),
                from,
                (skip, skip_preflight, set),
                kill_grace,
                &effective,
                Theme::stdout(choice).with_icons(effective.icons.0),
            ),
            Err(message) => usage(&message),
        },
        Cmd::Trust { file, revoke, list } => trust(file.as_deref(), revoke, list),
        Cmd::Fmt { files, check } => fmt(&files, check),
        Cmd::Modules => {
            print!("{}", korin::stdlib::listing());
            ExitCode::SUCCESS
        }
        Cmd::Config => {
            let state = if config.exists { "" } else { " (not found)" };
            println!("{}{state}", config.path.display());
            for (key, value, source) in effective.listing() {
                println!("{key:<14} {value:<10} {source}");
            }
            ExitCode::SUCCESS
        }
    }
}

/// Where a run starts, as `--from` gives it.
#[derive(Debug, PartialEq, Eq)]
enum Start {
    /// No `--from`: the first stage.
    First,
    /// A bare `--from`: the operator picks a stage from a list.
    Pick,
    /// `--from <stage>`: a title or number.
    Stage(String),
}

/// The wizard file and where the run starts. A file given in its own place always wins.
/// Without one, a `--from` value that ends in `.korin` and is an existing file is the
/// wizard, and the operator picks the stage. This needs no stage lookup, so it comes before
/// the wizard compiles.
#[expect(
    clippy::option_option,
    reason = "clap tells an absent, bare and valued --from apart"
)]
fn select(file: Option<PathBuf>, from: Option<Option<String>>) -> Result<(PathBuf, Start), String> {
    if matches!(&from, Some(Some(value)) if value.is_empty()) {
        return Err("--from needs a stage, or nothing at all to pick one".into());
    }
    match (file, from) {
        (Some(file), None) => Ok((file, Start::First)),
        (Some(file), Some(None)) => Ok((file, Start::Pick)),
        (Some(file), Some(Some(stage))) => Ok((file, Start::Stage(stage))),
        (None, Some(Some(value)))
            if std::path::Path::new(&value)
                .extension()
                .is_some_and(|ext| ext == "korin")
                && std::path::Path::new(&value).is_file() =>
        {
            Ok((PathBuf::from(value), Start::Pick))
        }
        (None, _) => Err("missing wizard file".into()),
    }
}

/// Reports a usage error as clap does, and exits 2.
fn usage(message: &str) -> ExitCode {
    eprintln!("error: {message}\n\nFor more information, try '--help'.");
    ExitCode::from(2)
}

/// The names that the command line gives values for, which a picked start does not ask for.
fn given_names<'a>(lists: &[&'a [(String, String)]]) -> Vec<&'a str> {
    lists
        .iter()
        .flat_map(|list| list.iter().map(|(name, _)| name.as_str()))
        .collect()
}

fn report(diags: &[Diag], format: Format) {
    match format {
        Format::Human => {
            for diag in diags {
                eprintln!("{:?}", miette::Report::new(diag.clone()));
            }
        }
        Format::Json => {
            let json: Vec<_> = diags.iter().map(Diag::to_json).collect();
            println!(
                "{}",
                serde_json::to_string_pretty(&json).expect("diagnostics serialize")
            );
        }
    }
}

fn check(
    file: &std::path::Path,
    format: Format,
    from: Start,
    theme: Theme,
    choice: Choice,
) -> ExitCode {
    match compile_path(file) {
        Ok((program, mut diags)) => {
            let stage = match from {
                Start::First => None,
                Start::Stage(stage) => match korin::run::resolve_from(&program, &stage) {
                    Ok(stage) => Some(stage),
                    Err(diag) => {
                        diags.push(*diag);
                        None
                    }
                },
                Start::Pick if diags.iter().any(Diag::is_error) => None,
                Start::Pick => {
                    match korin::run::picker::pick_stage(&program, &[], Theme::stdout(choice)) {
                        Ok(stage) => Some(stage),
                        Err(ending) => return ExitCode::from(ending.exit_code()),
                    }
                }
            };
            if let Some(stage) = stage {
                diags.extend(korin::run::from_warnings(&program, stage));
            }
            let failed = diags.iter().any(Diag::is_error);
            report(&diags, format);
            if failed {
                ExitCode::FAILURE
            } else {
                if matches!(format, Format::Human) {
                    eprintln!("{}", theme.lines(&format!("✓ {} is valid", file.display())));
                }
                ExitCode::SUCCESS
            }
        }
        Err(diags) => {
            report(&diags, format);
            ExitCode::FAILURE
        }
    }
}

fn plan(file: &std::path::Path, theme: Theme) -> ExitCode {
    match compile_path(file) {
        Ok((program, diags)) => {
            report(&diags, Format::Human);
            let width = if std::io::stdout().is_terminal() {
                terminal_size::terminal_size()
                    .map_or(korin::render::DEFAULT_WIDTH, |(w, _)| usize::from(w.0))
            } else {
                korin::render::DEFAULT_WIDTH
            };
            print!("{}", theme.lines(&korin::render::plan(&program, width)));
            ExitCode::SUCCESS
        }
        Err(diags) => {
            report(&diags, Format::Human);
            ExitCode::FAILURE
        }
    }
}

fn parse_param(text: &str) -> Result<(String, String), String> {
    text.split_once('=')
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .ok_or_else(|| format!("expected NAME=VALUE, got `{text}`"))
}

#[allow(clippy::too_many_arguments)]
fn run(
    file: &std::path::Path,
    params: Vec<(String, String)>,
    (yes, gates): (bool, bool),
    from: Start,
    (skip, skip_preflight, set): (Vec<String>, bool, Vec<(String, String)>),
    kill_grace: u64,
    effective: &korin::config::Effective,
    theme: Theme,
) -> ExitCode {
    let program = match compile_path(file) {
        Ok((program, diags)) => {
            report(&diags, Format::Human);
            program
        }
        Err(diags) => {
            report(&diags, Format::Human);
            return ExitCode::FAILURE;
        }
    };
    let from = match from {
        Start::First => None,
        Start::Stage(stage) => Some(stage),
        Start::Pick => {
            let given = given_names(&[&params, &set]);
            match korin::run::picker::pick_stage(&program, &given, theme) {
                Ok(stage) => Some(stage.to_string()),
                Err(ending) => return ExitCode::from(ending.exit_code()),
            }
        }
    };
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let options = korin::run::Options {
        params,
        yes,
        from,
        skip,
        skip_preflight,
        set,
        grace: std::time::Duration::from_secs(kill_grace),
        require_enter: effective.require_enter.0,
        view: effective.view.0,
        legend: effective.legend.0,
        script_lines: effective.script_lines.0,
        pager: effective.pager.0.clone(),
        openers: effective
            .open
            .iter()
            .filter_map(|(kind, command, _)| Some(((*kind).to_string(), command.clone()?)))
            .collect(),
        runs_dir: cwd.join(".korin").join("runs"),
        cwd,
        theme,
        invocation: invocation(),
        trust: if gates {
            korin::trust::State::Untrusted(None)
        } else {
            korin::trust::state(&program)
        },
    };
    ExitCode::from(korin::run::run(&program, options).exit_code())
}

/// `korin trust`: grants, revokes or lists trust.
fn trust(file: Option<&std::path::Path>, revoke: bool, list: bool) -> ExitCode {
    if list {
        let entries = match korin::trust::list() {
            Ok(entries) => entries,
            Err(why) => return refuse(&korin::render::escape_controls(&why)),
        };
        if entries.is_empty() {
            println!("no wizard is trusted");
        }
        for entry in entries {
            let status = match compile_path(std::path::Path::new(&entry.path)) {
                Ok((program, _)) => {
                    let manifest = korin::trust::Manifest::of(&program);
                    if program.trust_never {
                        "ignored: the wizard says `trust never`"
                    } else if manifest.complete() && manifest.digest() == entry.digest {
                        "current"
                    } else {
                        "stale: it changed since `korin trust`"
                    }
                }
                Err(_) => "stale: it no longer compiles",
            };
            println!(
                "{}  {}  {status}",
                korin::render::escape_controls(&entry.path),
                korin::render::escape_controls(&entry.at)
            );
        }
        return ExitCode::SUCCESS;
    }
    let Some(file) = file else {
        return usage("missing wizard file");
    };
    if revoke {
        let path = std::fs::canonicalize(file).unwrap_or_else(|_| file.to_path_buf());
        return match korin::trust::revoke(&path) {
            Ok(true) => {
                println!(
                    "{} is no longer trusted",
                    korin::render::escape_controls(&path.display().to_string())
                );
                ExitCode::SUCCESS
            }
            Ok(false) => {
                println!(
                    "{} was not trusted",
                    korin::render::escape_controls(&path.display().to_string())
                );
                ExitCode::SUCCESS
            }
            Err(why) => refuse(&korin::render::escape_controls(&why)),
        };
    }
    let program = match compile_path(file) {
        Ok((program, diags)) => {
            report(&diags, Format::Human);
            program
        }
        Err(diags) => {
            report(&diags, Format::Human);
            return ExitCode::FAILURE;
        }
    };
    match korin::trust::grant(&program) {
        Ok(()) => {
            println!(
                "{} is trusted: its gates and pauses open by themselves until it or an executable it runs changes",
                korin::render::escape_controls(&program.file.path.display().to_string())
            );
            ExitCode::SUCCESS
        }
        Err(why) => refuse(&korin::render::escape_controls(&format!(
            "cannot trust {}: {why}",
            file.display()
        ))),
    }
}

/// Reports why korin refuses, and exits 2.
fn refuse(message: &str) -> ExitCode {
    eprintln!("error: {message}");
    ExitCode::from(2)
}

fn fmt(files: &[PathBuf], check: bool) -> ExitCode {
    let mut status = ExitCode::SUCCESS;
    for path in files {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(e) => {
                eprintln!("cannot read {}: {e}", path.display());
                status = ExitCode::FAILURE;
                continue;
            }
        };
        // Refuse to reformat a file that does not parse; its indentation may be the error.
        let file = korin::diag::SourceFile::new(path, path.display().to_string(), text.clone());
        // A wizard's first line of code is `korin <version>`; comments may come before it.
        let is_wizard = text
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty() && !l.starts_with('#'))
            .is_some_and(|l| l.starts_with("korin "));
        let parsed = if is_wizard {
            korin::parser::parse_wizard(&file).map(|_| ())
        } else {
            korin::parser::parse_module(&file).map(|_| ())
        };
        if let Err(diags) = parsed {
            report(&diags, Format::Human);
            status = ExitCode::FAILURE;
            continue;
        }
        let formatted = korin::fmt::format(&text);
        if formatted == text {
            continue;
        }
        if check {
            eprintln!("{} is not formatted", path.display());
            status = ExitCode::FAILURE;
        } else if let Err(e) = std::fs::write(path, formatted) {
            eprintln!("cannot write {}: {e}", path.display());
            status = ExitCode::FAILURE;
        }
    }
    status
}

/// The command line korin was started with, as the run's intro shows it.
fn invocation() -> String {
    std::iter::once("korin".to_string())
        .chain(std::env::args().skip(1).map(|a| korin::render::quote(&a)))
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[expect(clippy::option_option, reason = "the shape clap gives --from")]
    fn parse(args: &[&str]) -> (Option<PathBuf>, Option<Option<String>>) {
        let cli = Cli::try_parse_from(std::iter::once("korin").chain(args.iter().copied()))
            .expect("the arguments parse");
        match cli.command {
            Cmd::Run { file, from, .. } | Cmd::Check { file, from, .. } => (file, from),
            _ => unreachable!(),
        }
    }

    #[test]
    fn from_takes_a_stage_nothing_or_the_wizard() {
        for command in ["run", "check"] {
            // A bare --from after the file picks.
            assert_eq!(
                parse(&[command, "w.korin", "--from"]),
                (Some("w.korin".into()), Some(None))
            );
            // A stage before or after the file.
            assert_eq!(
                parse(&[command, "--from", "2", "w.korin"]),
                (Some("w.korin".into()), Some(Some("2".into())))
            );
            assert_eq!(
                parse(&[command, "w.korin", "--from=Deploy"]),
                (Some("w.korin".into()), Some(Some("Deploy".into())))
            );
            // With no file of its own, the value is what --from got.
            assert_eq!(
                parse(&[command, "--from", "w.korin"]),
                (None, Some(Some("w.korin".into())))
            );
            assert_eq!(
                parse(&[command, "--from="]),
                (None, Some(Some(String::new())))
            );
        }
    }

    #[test]
    fn select_finds_the_wizard_before_it_compiles() {
        let dir = tempfile::tempdir().unwrap();
        let wizard = dir.path().join("w.korin");
        std::fs::write(&wizard, "").unwrap();
        let other = dir.path().join("notes.txt");
        std::fs::write(&other, "").unwrap();
        let wizard_s = wizard.display().to_string();
        let other_s = other.display().to_string();

        // An existing .korin file in the stage's place is the wizard, and the stage is picked.
        assert_eq!(
            select(None, Some(Some(wizard_s.clone()))),
            Ok((wizard.clone(), Start::Pick))
        );
        // A file given in its own place wins: the value is a stage, even one that names a file.
        assert_eq!(
            select(Some("x.korin".into()), Some(Some(wizard_s.clone()))),
            Ok(("x.korin".into(), Start::Stage(wizard_s)))
        );
        // Any other file is no wizard.
        assert!(select(None, Some(Some(other_s))).is_err());
        assert!(select(None, Some(Some("missing.korin".into()))).is_err());
        assert!(select(None, None).is_err());
        assert!(select(Some("x.korin".into()), Some(Some(String::new()))).is_err());
        assert_eq!(
            select(Some("x.korin".into()), Some(Some("3".into()))),
            Ok(("x.korin".into(), Start::Stage("3".into())))
        );
        assert_eq!(
            select(Some("x.korin".into()), None),
            Ok(("x.korin".into(), Start::First))
        );
    }
}
