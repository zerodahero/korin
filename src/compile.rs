//! Loads a wizard and its modules, expands template calls, resolves names, and checks every
//! rule that can be checked without running anything.

use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use crate::ast::{self, CaptureMode, CommandKind, Span, Spanned};
use crate::diag::{Diag, SourceFile};
use crate::ir::{self, IPart, Loc, Sym, SymInfo, SymKind, Ty};
use crate::jq::Jq;
use crate::parser;
use crate::stdlib;

/// The result of compiling a wizard: the program and any warnings, or every diagnostic.
pub type Compiled = Result<(ir::Program, Vec<Diag>), Vec<Diag>>;

/// Compiles the wizard at `path`.
///
/// # Errors
///
/// Returns every error and warning if any error was found.
pub fn compile_path(path: &Path) -> Compiled {
    let name = path.display().to_string();
    match std::fs::read_to_string(path) {
        Ok(text) => {
            let resolved = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
            compile(&SourceFile::new(resolved, name, text))
        }
        Err(error) => {
            let file = SourceFile::new(path, name, "");
            Err(vec![Diag::error(
                &file,
                "io",
                Span::default(),
                format!("cannot read {}: {error}", path.display()),
            )])
        }
    }
}

/// Compiles a wizard that is already loaded.
///
/// # Errors
///
/// Returns every error and warning if any error was found.
pub fn compile(file: &Arc<SourceFile>) -> Compiled {
    let wizard = parser::parse_wizard(file)?;
    let mut compiler = Compiler::new(file, &wizard);
    let program = compiler.wizard(file, &wizard);
    let has_error = compiler.diags.iter().any(Diag::is_error);
    if has_error {
        Err(compiler.diags)
    } else {
        Ok((program, compiler.diags))
    }
}

type ModId = usize;

struct LoadedModule {
    file: Arc<SourceFile>,
    key: String,
    defines: HashMap<String, Arc<ast::Define>>,
    imports: HashMap<String, ModId>,
}

#[derive(Clone)]
enum Binding {
    Sym(Sym),
    /// A template parameter, bound to the caller's argument. `list` is set when the argument
    /// is a whole list.
    Arg {
        text: ir::Interpolated,
        list: Option<Sym>,
    },
    Alias,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Guard {
    Not(Sym),
    Is(Sym),
    Exists(Sym),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ICtx {
    /// A command argument.
    Argv,
    /// A template call argument.
    Arg,
    /// A message or prompt shown to the human.
    Text,
    Env,
    Path,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ETy {
    Bool,
    Value,
    List,
}

struct Naming {
    alias: String,
    exports: HashSet<String>,
}

/// Why a block may only read, for [`Compiler::check_read_only`].
#[derive(Clone, Copy)]
enum ReadOnly {
    /// A stage of a `mode guide` wizard, with where the mode is declared.
    Guide(Option<Span>),
    /// The preflight.
    Preflight,
}

struct Ctx {
    imports: HashMap<String, ModId>,
    file: Arc<SourceFile>,
    scopes: Vec<HashMap<String, Binding>>,
    guards: Vec<Guard>,
    /// The stage being compiled: `Some(0)` for the preflight, `None` outside any stage.
    stage: Option<usize>,
    naming: Option<Naming>,
}

impl Ctx {
    fn loc(&self, span: Span) -> Loc {
        Loc {
            file: Arc::clone(&self.file),
            span,
        }
    }

    fn lookup(&self, name: &str) -> Option<&Binding> {
        self.scopes.iter().rev().find_map(|scope| scope.get(name))
    }

    fn has_guard(&self, fact: Guard) -> bool {
        self.guards.contains(&fact)
    }

    /// Value names in scope within two edits of `name`, closest first, for a "did you mean".
    fn close_names(&self, name: &str) -> Vec<String> {
        let mut found: Vec<(usize, String)> = self
            .scopes
            .iter()
            .flat_map(|scope| scope.iter())
            .filter(|(_, binding)| !matches!(binding, Binding::Alias))
            .map(|(candidate, _)| (edit_distance(name, candidate), candidate.clone()))
            .filter(|(distance, _)| *distance <= 2)
            .collect();
        found.sort();
        found.dedup_by(|a, b| a.1 == b.1);
        found.into_iter().map(|(_, n)| n).collect()
    }
}

/// The Levenshtein distance between two short names.
fn edit_distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut previous = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let current = row[j + 1];
            row[j + 1] = (previous + usize::from(ca != *cb))
                .min(row[j] + 1)
                .min(current + 1);
            previous = current;
        }
    }
    row[b.len()]
}

struct Allow {
    names: HashSet<String>,
    paths: HashSet<PathBuf>,
    span: Span,
}

struct Compiler {
    wizard_file: Arc<SourceFile>,
    mods: Vec<LoadedModule>,
    by_key: HashMap<String, ModId>,
    loading: Vec<String>,
    syms: Vec<SymInfo>,
    diags: Vec<Diag>,
    references: Vec<ir::Reference>,
    call_count: usize,
    call_stack: Vec<String>,
    allow: Option<Allow>,
    unattended: Option<Span>,
    korin_out: Sym,
    /// Set while lowering the root of a condition, where `env.NAME` may be read.
    env_ok: bool,
}

impl Compiler {
    fn new(file: &Arc<SourceFile>, wizard: &ast::Wizard) -> Self {
        let allow = wizard.header.allow.as_ref().map(|entries| {
            let mut names = HashSet::new();
            let mut paths = HashSet::new();
            for entry in entries {
                if entry.value.contains('/') {
                    paths.insert(normalize(&file.dir().join(&entry.value)));
                } else {
                    names.insert(entry.value.clone());
                }
            }
            let span = entries
                .iter()
                .map(|e| e.span)
                .reduce(Span::join)
                .unwrap_or_default();
            Allow { names, paths, span }
        });
        let korin_out = SymInfo {
            name: "korin.out".into(),
            kind: SymKind::KorinOut,
            ty: Ty::Scalar,
            secret: false,
            optional: false,
            stage: None,
            producer: None,
            step_expects: Vec::new(),
            on: None,
            from_secret_step: false,
            loc: Loc {
                file: Arc::clone(file),
                span: Span::default(),
            },
        };
        Self {
            wizard_file: Arc::clone(file),
            mods: Vec::new(),
            by_key: HashMap::new(),
            loading: Vec::new(),
            syms: vec![korin_out],
            diags: Vec::new(),
            references: Vec::new(),
            call_count: 0,
            call_stack: Vec::new(),
            allow,
            unattended: wizard.header.unattended,
            korin_out: 0,
            env_ok: false,
        }
    }

    fn error(
        &mut self,
        file: &Arc<SourceFile>,
        code: &'static str,
        span: Span,
        message: impl Into<String>,
    ) -> &mut Diag {
        self.diags.push(Diag::error(file, code, span, message));
        self.diags.last_mut().expect("just pushed")
    }

    fn push(&mut self, diag: Diag) {
        self.diags.push(diag);
    }

    // ---- modules ----

    fn imports(&mut self, file: &Arc<SourceFile>, uses: &[ast::Use]) -> HashMap<String, ModId> {
        let mut imports = HashMap::new();
        for u in uses {
            let loaded = match &u.target {
                ast::UseTarget::Builtin(name) => {
                    let Some(text) = stdlib::source(&name.value) else {
                        let known = stdlib::NAMES.join(", ");
                        self.push(
                            Diag::error(file, "module", name.span, format!("unknown built-in module `{}`", name.value))
                                .help(format!("built-in modules are: {known}; a file needs a quoted path, such as `use \"./lib/x.korin\"`")),
                        );
                        continue;
                    };
                    let key = format!("builtin:{}", name.value);
                    let source = || {
                        Ok(SourceFile::new(
                            format!("<built-in>/{}.korin", name.value),
                            format!("{} (built-in)", name.value),
                            text,
                        ))
                    };
                    self.load(file, u.span, &key, source)
                        .map(|id| (id, name.value.clone()))
                }
                ast::UseTarget::Path(path) => {
                    let joined = file.dir().join(&path.value);
                    let Ok(canonical) = std::fs::canonicalize(&joined) else {
                        self.push(
                            Diag::error(
                                file,
                                "module",
                                path.span,
                                format!("cannot find module `{}`", path.value),
                            )
                            .label(format!("looked for {}", joined.display()))
                            .help("paths are relative to the file that contains the `use`"),
                        );
                        continue;
                    };
                    let stem = canonical
                        .file_stem()
                        .map(|s| s.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    let key = canonical.display().to_string();
                    let display = path.value.clone();
                    let source = || {
                        std::fs::read_to_string(&canonical)
                            .map(|text| SourceFile::new(canonical.clone(), display.clone(), text))
                            .map_err(|e| e.to_string())
                    };
                    self.load(file, u.span, &key, source).map(|id| (id, stem))
                }
            };
            let Some((id, default_name)) = loaded else {
                continue;
            };
            let namespace = u.alias.as_ref().map_or(default_name, |a| a.value.clone());
            if namespace == "env" {
                self.push(
                    Diag::error(
                        file,
                        "module",
                        u.span,
                        "the name `env` is reserved for environment values, as in `env.HOME`",
                    )
                    .help("import it under another name, as in `use \"./env.korin\" as config`"),
                );
                continue;
            }
            if imports.insert(namespace.clone(), id).is_some() {
                self.push(
                    Diag::error(
                        file,
                        "module",
                        u.span,
                        format!("the name `{namespace}` is already used by another import"),
                    )
                    .help("rename one import with `as <name>`"),
                );
            }
        }
        imports
    }

    fn load(
        &mut self,
        from: &Arc<SourceFile>,
        span: Span,
        key: &str,
        source: impl FnOnce() -> Result<Arc<SourceFile>, String>,
    ) -> Option<ModId> {
        if let Some(position) = self.loading.iter().position(|k| k == key) {
            let mut chain: Vec<String> = self.loading[position..]
                .iter()
                .map(|k| short_key(k))
                .collect();
            chain.push(short_key(key));
            self.push(
                Diag::error(from, "import-cycle", span, "this import creates a cycle")
                    .label("imported here")
                    .help(format!("import chain: {}", chain.join(" → "))),
            );
            return None;
        }
        if let Some(id) = self.by_key.get(key) {
            return Some(*id);
        }
        let file = match source() {
            Ok(file) => file,
            Err(error) => {
                self.push(Diag::error(
                    from,
                    "module",
                    span,
                    format!("cannot read module: {error}"),
                ));
                return None;
            }
        };
        let module = match parser::parse_module(&file) {
            Ok(module) => module,
            Err(diags) => {
                self.diags.extend(diags);
                return None;
            }
        };
        self.loading.push(key.to_string());
        let imports = self.imports(&file, &module.uses);
        self.loading.pop();
        let mut defines = HashMap::new();
        for define in module.defines {
            let name = define.name.value.clone();
            let span = define.name.span;
            if defines.insert(name.clone(), Arc::new(define)).is_some() {
                self.push(Diag::error(
                    &file,
                    "template",
                    span,
                    format!("template `{name}` is defined twice"),
                ));
            }
        }
        let id = self.mods.len();
        self.mods.push(LoadedModule {
            file,
            key: key.to_string(),
            defines,
            imports,
        });
        self.by_key.insert(key.to_string(), id);
        Some(id)
    }

    // ---- wizard ----

    fn wizard(&mut self, file: &Arc<SourceFile>, wizard: &ast::Wizard) -> ir::Program {
        let imports = self.imports(file, &wizard.uses);
        let mut ctx = Ctx {
            imports,
            file: Arc::clone(file),
            scopes: vec![HashMap::new()],
            guards: Vec::new(),
            stage: None,
            naming: None,
        };

        let mut params = Vec::new();
        for param in &wizard.params {
            let (required, secret, default) = match &param.kind {
                ast::ParamKind::Required => (true, false, None),
                ast::ParamKind::Secret => (false, true, None),
                ast::ParamKind::Default(template) => (
                    false,
                    false,
                    Some(self.interpolated(&mut ctx, template, ICtx::Text)),
                ),
            };
            let sym = self.new_sym(
                &ctx,
                &param.name.value,
                SymKind::Param,
                Ty::Scalar,
                param.name.span,
            );
            // A default built from a secret is itself secret.
            let derived = default
                .as_ref()
                .is_some_and(|d| d.syms().any(|s| self.syms[s].secret));
            self.syms[sym].secret = secret || derived;
            self.define_name(
                &mut ctx,
                &param.name.value,
                param.name.span,
                Binding::Sym(sym),
            );
            params.push(ir::Param {
                sym,
                required,
                secret,
                default,
            });
        }

        let preflight = wizard.preflight.as_ref().map(|preflight| {
            ctx.stage = Some(0);
            let gate = self.gate_text(&mut ctx, preflight.gate.as_ref());
            let steps = self.steps(&mut ctx, &preflight.steps, "p");
            self.check_read_only(&steps, None, ReadOnly::Preflight);
            self.check_no_checks_in_preflight(&steps);
            let gate = self.check_gate(&ctx, 0, preflight, gate, &steps, &wizard.header);
            self.check_leading_confirm(&ctx, 0, &steps, &wizard.header);
            ir::Stage {
                number: 0,
                title: preflight.title.value.clone(),
                skip: ir::SkipRule::Free,
                retry: preflight.retry.is_some(),
                gate,
                env_files: env_files(&ctx.file, &preflight.env_files),
                mutating: steps_mutating(&steps),
                steps,
                loc: ctx.loc(preflight.span),
            }
        });

        let mut stages = Vec::new();
        let mut titles: HashMap<&str, Span> = HashMap::new();
        for (index, stage) in wizard.stages.iter().enumerate() {
            if let Some(first) = titles.insert(&stage.title.value, stage.title.span) {
                self.push(
                    Diag::error(
                        file,
                        "stage",
                        stage.title.span,
                        format!("two stages are titled \"{}\"", stage.title.value),
                    )
                    .related(first, "first used here")
                    .help("stage titles must be unique, so `--from` can name them"),
                );
            }
            ctx.stage = Some(index + 1);
            let gate = self.gate_text(&mut ctx, stage.gate.as_ref());
            let steps = self.steps(&mut ctx, &stage.steps, &(index + 1).to_string());
            if wizard.header.mode == ast::Mode::Guide {
                self.check_read_only(&steps, None, ReadOnly::Guide(wizard.header.mode_span));
            }
            let gate = self.check_gate(&ctx, index + 1, stage, gate, &steps, &wizard.header);
            self.check_leading_confirm(&ctx, index + 1, &steps, &wizard.header);
            stages.push(ir::Stage {
                number: index + 1,
                title: stage.title.value.clone(),
                skip: ir::SkipRule::Free,
                retry: stage.retry.is_some(),
                gate,
                env_files: env_files(&ctx.file, &stage.env_files),
                mutating: steps_mutating(&steps),
                steps,
                loc: ctx.loc(stage.span),
            });
        }

        // `skip` lines name stages by title, so they resolve once every stage is known.
        let numbered: Vec<(usize, &ast::Stage)> = wizard
            .preflight
            .iter()
            .map(|p| (0, p))
            .chain(wizard.stages.iter().enumerate().map(|(i, s)| (i + 1, s)))
            .collect();
        let rules: Vec<ir::SkipRule> = numbered
            .iter()
            .map(|(number, stage)| self.skip_rule(file, *number, stage, wizard))
            .collect();
        let mut preflight = preflight;
        for ((number, _), rule) in numbered.iter().zip(rules) {
            if *number == 0 {
                if let Some(p) = preflight.as_mut() {
                    p.skip = rule;
                }
            } else {
                stages[number - 1].skip = rule;
            }
        }

        ir::Program {
            file: Arc::clone(file),
            title: wizard.header.title.value.clone(),
            gates: wizard.header.gates,
            mode: wizard.header.mode,
            unattended: wizard.header.unattended.is_some(),
            trust_never: wizard.header.trust_never.is_some(),
            sources: std::iter::once((file.path.display().to_string(), Arc::clone(file)))
                .chain(
                    self.mods
                        .iter()
                        .map(|m| (m.key.clone(), Arc::clone(&m.file))),
                )
                .collect(),
            params,
            preflight,
            stages,
            syms: std::mem::take(&mut self.syms),
            references: std::mem::take(&mut self.references),
            korin_out: self.korin_out,
            env_files: env_files(file, &wizard.header.env_files),
        }
    }

    /// Resolves a stage's `skip` line: each `skip also` title to a later stage that can be
    /// skipped.
    fn skip_rule(
        &mut self,
        file: &Arc<SourceFile>,
        number: usize,
        stage: &ast::Stage,
        wizard: &ast::Wizard,
    ) -> ir::SkipRule {
        let Some(rule) = &stage.skip else {
            return ir::SkipRule::Free;
        };
        match &rule.value {
            ast::SkipRule::Never => ir::SkipRule::Never,
            ast::SkipRule::Ends => ir::SkipRule::Ends,
            ast::SkipRule::Also(titles) => {
                let mut targets = Vec::new();
                for title in titles {
                    let found = wizard
                        .stages
                        .iter()
                        .enumerate()
                        .find(|(_, s)| s.title.value == title.value);
                    let Some((index, target)) = found else {
                        let names: Vec<String> = wizard
                            .stages
                            .iter()
                            .map(|s| format!("\"{}\"", s.title.value))
                            .collect();
                        self.push(
                            Diag::error(
                                file,
                                "skip",
                                title.span,
                                format!("no stage is titled \"{}\"", title.value),
                            )
                            .help(format!("stages are: {}", names.join(", "))),
                        );
                        continue;
                    };
                    let target_number = index + 1;
                    if target_number <= number {
                        let what = if target_number == number {
                            "this stage itself".to_string()
                        } else {
                            format!("stage {target_number}, which runs before this one")
                        };
                        self.push(
                            Diag::error(
                                file,
                                "skip",
                                title.span,
                                format!("`skip also` names {what}"),
                            )
                            .help(
                                "`skip also` names later stages; earlier stages have already run",
                            ),
                        );
                        continue;
                    }
                    if let Some(Spanned {
                        value: ast::SkipRule::Never,
                        span,
                    }) = &target.skip
                    {
                        self.push(
                            Diag::error(
                                file,
                                "skip",
                                title.span,
                                format!(
                                    "stage {target_number} \"{}\" is `skip never`, so `skip also` cannot skip it",
                                    title.value
                                ),
                            )
                            .related(*span, "declared here"),
                        );
                        continue;
                    }
                    targets.push(target_number);
                }
                ir::SkipRule::Also(targets)
            }
        }
    }

    // ---- names ----

    fn new_sym(&mut self, ctx: &Ctx, local: &str, kind: SymKind, ty: Ty, span: Span) -> Sym {
        let name = match &ctx.naming {
            None => local.to_string(),
            Some(naming) if naming.exports.contains(local) => format!("{}.{local}", naming.alias),
            Some(naming) => format!("{}${local}", naming.alias),
        };
        self.syms.push(SymInfo {
            name,
            kind,
            ty,
            secret: false,
            optional: false,
            stage: ctx.stage,
            producer: None,
            step_expects: Vec::new(),
            on: None,
            from_secret_step: false,
            loc: ctx.loc(span),
        });
        self.syms.len() - 1
    }

    fn define_name(&mut self, ctx: &mut Ctx, name: &str, span: Span, binding: Binding) -> bool {
        if name == "env" && matches!(binding, Binding::Alias) {
            let file = Arc::clone(&ctx.file);
            self.error(
                &file,
                "name",
                span,
                "the name `env` is reserved for environment values, as in `env.HOME`",
            )
            .help = Some("call the template `as` another name".into());
            return false;
        }
        if ctx.lookup(name).is_some() || name == "korin" {
            let file = Arc::clone(&ctx.file);
            self.error(&file, "name", span, format!("`{name}` is already defined"))
                .help =
                Some("names are unique within a wizard and cannot be redefined or shadowed".into());
            return false;
        }
        ctx.scopes
            .last_mut()
            .expect("there is always a scope")
            .insert(name.to_string(), binding);
        true
    }

    fn require_available(&mut self, ctx: &Ctx, sym: Sym, span: Span) {
        let info = &self.syms[sym];
        if info.kind != SymKind::Capture {
            return;
        }
        let name = info.name.clone();
        if let Some(on) = info.on {
            if !ctx.has_guard(Guard::Is(on)) {
                let expect = self.syms[on].name.clone();
                let file = Arc::clone(&ctx.file);
                self.error(
                    &file,
                    "guard",
                    span,
                    format!("`{name}` exists only when `expect {expect}` matched"),
                )
                .help = Some(format!("use it inside `when {expect}`"));
                return;
            }
        } else if !info.step_expects.is_empty() {
            let missing: Vec<Sym> = info
                .step_expects
                .iter()
                .copied()
                .filter(|o| !ctx.has_guard(Guard::Not(*o)))
                .collect();
            if !missing.is_empty() {
                let all: Vec<String> = info
                    .step_expects
                    .iter()
                    .map(|o| format!("not {}", self.syms[*o].name))
                    .collect();
                let file = Arc::clone(&ctx.file);
                self.error(
                    &file,
                    "guard",
                    span,
                    format!("`{name}` exists only when no `expect` of its step matched"),
                )
                .help = Some(format!("use it inside `when {}`", all.join(" and ")));
                return;
            }
        }
        if self.syms[sym].optional && !ctx.has_guard(Guard::Exists(sym)) {
            let file = Arc::clone(&ctx.file);
            self.error(
                &file,
                "guard",
                span,
                format!("`{name}` is optional and may be absent"),
            )
            .help = Some(format!("use it inside `when exists {name}`"));
        }
    }

    /// Records a read of a runtime value. `exists` says the read is an `exists` test, which
    /// works whether or not the value is there.
    fn record_reference(&mut self, ctx: &Ctx, sym: Sym, span: Span, exists: bool) {
        let info = &self.syms[sym];
        if matches!(info.kind, SymKind::Param | SymKind::KorinOut) || info.stage.is_none() {
            return;
        }
        self.references.push(ir::Reference {
            stage: ctx.stage.unwrap_or(0),
            guarded: exists || ctx.guards.contains(&Guard::Exists(sym)),
            sym,
            loc: ctx.loc(span),
        });
    }

    /// The korin values a `jq` filter uses as `$name`. Each counts as a use, like `{name}`.
    /// A `$name` that is no korin value is left to jq: the filter may bind it itself.
    fn jq_vars(
        &mut self,
        ctx: &mut Ctx,
        filter: &str,
        span: Span,
    ) -> Vec<(String, ir::Interpolated)> {
        static VAR: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
        let var = VAR.get_or_init(|| {
            regex::Regex::new(r"\$([A-Za-z_][A-Za-z0-9_]*)").expect("pattern compiles")
        });
        let file = Arc::clone(&ctx.file);
        let mut out: Vec<(String, ir::Interpolated)> = Vec::new();
        for found in var.captures_iter(filter) {
            let name = found[1].to_string();
            if out.iter().any(|(n, _)| *n == name) {
                continue;
            }
            let loc = ctx.loc(span);
            let value = match ctx.lookup(&name).cloned() {
                None => continue,
                Some(Binding::Alias) => {
                    self.error(
                        &file,
                        "name",
                        span,
                        format!("`${name}` is a template alias, not a value"),
                    )
                    .help = Some("a jq filter can use a param, an `ask` or a capture".into());
                    continue;
                }
                Some(
                    Binding::Arg {
                        list: Some(sym), ..
                    }
                    | Binding::Sym(sym),
                ) => {
                    self.require_available(ctx, sym, span);
                    self.record_reference(ctx, sym, span, false);
                    ir::Interpolated {
                        parts: vec![IPart::Sym {
                            sym,
                            splat: false,
                            loc: loc.clone(),
                        }],
                        loc,
                    }
                }
                Some(Binding::Arg { text, list: None }) => text,
            };
            out.push((name, value));
        }
        out
    }

    // ---- templates ----

    fn interpolated(
        &mut self,
        ctx: &mut Ctx,
        template: &ast::Interpolated,
        kind: ICtx,
    ) -> ir::Interpolated {
        let whole = template.parts.len() == 1;
        let mut parts = Vec::new();
        for part in &template.parts {
            match part {
                ast::Part::Lit(text) => parts.push(IPart::Lit(text.clone())),
                ast::Part::Ref(r) => parts.extend(self.interpolated_ref(ctx, r, kind, whole)),
            }
        }
        ir::Interpolated {
            parts,
            loc: ctx.loc(template.span),
        }
    }

    fn interpolated_ref(
        &mut self,
        ctx: &mut Ctx,
        r: &ast::Ref,
        kind: ICtx,
        whole: bool,
    ) -> Vec<IPart> {
        let file = Arc::clone(&ctx.file);
        let dotted = r.dotted();
        if r.path.first().map(String::as_str) == Some("env") && r.path.len() == 2 {
            self.error(
                &file,
                "name",
                r.span,
                format!("`{dotted}` works only in a condition"),
            )
            .help = Some(
                "read it in a `when`, an `assert`, or a poll's `until` or `fail`; commands get the environment on their own".into(),
            );
            return Vec::new();
        }
        if dotted == "korin.out" {
            if kind == ICtx::Text {
                self.error(
                    &file,
                    "name",
                    r.span,
                    "`{korin.out}` can be used only in a command, an `env` value or a file path",
                );
            } else if r.splat {
                self.error(&file, "type", r.span, "`korin.out` is not a list");
            }
            return vec![IPart::Sym {
                sym: self.korin_out,
                splat: false,
                loc: ctx.loc(r.span),
            }];
        }
        match ctx.lookup(&dotted).cloned() {
            None => {
                self.unknown_name(ctx, r);
                Vec::new()
            }
            Some(Binding::Alias) => {
                self.error(
                    &file,
                    "name",
                    r.span,
                    format!("`{dotted}` is a template alias, not a value"),
                )
                .help = Some(format!(
                    "use one of its exports, such as `{{{dotted}.<name>}}`"
                ));
                Vec::new()
            }
            Some(Binding::Arg {
                text: template,
                list,
            }) => match (list, r.splat) {
                (Some(sym), true) => {
                    if !(whole && matches!(kind, ICtx::Argv | ICtx::Arg)) {
                        self.error(
                            &file,
                            "type",
                            r.span,
                            "`{list...}` must be a whole word in a command",
                        );
                    }
                    vec![IPart::Sym {
                        sym,
                        splat: true,
                        loc: ctx.loc(r.span),
                    }]
                }
                (Some(sym), false) if kind == ICtx::Arg && whole => vec![IPart::Sym {
                    sym,
                    splat: false,
                    loc: ctx.loc(r.span),
                }],
                (Some(_), false) => {
                    self.error(&file, "type", r.span, format!("`{dotted}` is a list"))
                        .help = Some(format!(
                        "write `{{{dotted}...}}` to pass one argument per item"
                    ));
                    Vec::new()
                }
                (None, true) => {
                    self.error(&file, "type", r.span, format!("`{dotted}` is not a list"));
                    Vec::new()
                }
                (None, false) => {
                    let has_out = template
                        .parts
                        .iter()
                        .any(|p| matches!(p, IPart::Sym { sym, .. } if *sym == self.korin_out));
                    if kind == ICtx::Text && has_out {
                        self.error(
                            &file,
                            "name",
                            r.span,
                            format!("`{dotted}` holds `{{korin.out}}`, which can be used only in a command, an `env` value or a file path"),
                        );
                    }
                    template.parts
                }
            },
            Some(Binding::Sym(sym)) => {
                self.check_interpolation(ctx, sym, r, kind, whole);
                self.require_available(ctx, sym, r.span);
                self.record_reference(ctx, sym, r.span, false);
                vec![IPart::Sym {
                    sym,
                    splat: r.splat,
                    loc: ctx.loc(r.span),
                }]
            }
        }
    }

    fn check_interpolation(&mut self, ctx: &Ctx, sym: Sym, r: &ast::Ref, kind: ICtx, whole: bool) {
        let file = Arc::clone(&ctx.file);
        let info = &self.syms[sym];
        let name = info.name.clone();
        match info.ty {
            Ty::Bool => {
                self.error(
                    &file,
                    "type",
                    r.span,
                    format!("`{name}` is an `expect`, so it cannot be interpolated"),
                )
                .help = Some(format!("use it in a condition, such as `when {name}`"));
            }
            Ty::List => {
                let command_word = whole && matches!(kind, ICtx::Argv | ICtx::Arg);
                if !matches!(kind, ICtx::Argv | ICtx::Arg) {
                    self.error(
                        &file,
                        "type",
                        r.span,
                        format!("`{name}` is a list, which cannot be interpolated into a string"),
                    );
                } else if r.splat && !command_word {
                    self.error(
                        &file,
                        "type",
                        r.span,
                        "`{list...}` must be a whole word in a command",
                    );
                } else if !r.splat && (kind != ICtx::Arg || !whole) {
                    self.error(&file, "type", r.span, format!("`{name}` is a list"))
                        .help = Some(format!(
                        "write `{{{name}...}}` to pass one argument per item"
                    ));
                }
            }
            Ty::Scalar | Ty::Json => {
                if r.splat {
                    self.error(
                        &file,
                        "type",
                        r.span,
                        format!("`{name}` is not a list, so it cannot be splatted"),
                    );
                }
            }
        }
    }

    fn unknown_name(&mut self, ctx: &Ctx, r: &ast::Ref) {
        let file = Arc::clone(&ctx.file);
        let dotted = r.dotted();
        let help = if r.path.len() > 1 && matches!(ctx.lookup(&r.path[0]), Some(Binding::Alias)) {
            format!(
                "the template behind `{}` does not export `{}`",
                r.path[0],
                r.path[1..].join(".")
            )
        } else if r.path.len() > 1 {
            "captures have no fields; dotted names exist only for template exports".into()
        } else {
            "define it with `param`, `ask` or `capture` before this line".into()
        };
        self.error(&file, "name", r.span, format!("unknown name `{dotted}`"))
            .help = Some(help);
    }

    /// A stage's `gate` text, compiled in the scope the stage starts with: before its steps,
    /// so it can name only params and values from earlier stages. Its diagnostics are held
    /// back for [`Self::check_gate`], which can say more once the steps are known.
    fn gate_text(
        &mut self,
        ctx: &mut Ctx,
        text: Option<&ast::Interpolated>,
    ) -> Option<(ir::Interpolated, Vec<Diag>)> {
        let text = text?;
        let before = self.diags.len();
        let gate = self.interpolated(ctx, text, ICtx::Text);
        self.check_no_secret(&gate, "a `gate` question");
        let held = self.diags.split_off(before);
        Some((gate, held))
    }

    /// Reports a `gate` line's problems once the stage's steps are compiled: a name the stage
    /// itself sets, and a gate line on a stage that has no gate.
    fn check_gate(
        &mut self,
        ctx: &Ctx,
        number: usize,
        stage: &ast::Stage,
        gate: Option<(ir::Interpolated, Vec<Diag>)>,
        steps: &[ir::Step],
        header: &ast::Header,
    ) -> Option<ir::Interpolated> {
        let (gate, held) = gate?;
        let text = stage
            .gate
            .as_ref()
            .expect("a gate text came from a gate line");
        let file = Arc::clone(&ctx.file);
        let name = if number == 0 {
            "the preflight".to_string()
        } else {
            format!("stage {number}")
        };
        for diag in held {
            // A name that is unknown before the stage but known after it is set inside it.
            let late = (diag.code == "name")
                .then(|| {
                    text.parts.iter().find_map(|part| match part {
                        ast::Part::Ref(r) if r.span == diag.span => Some(r.dotted()),
                        _ => None,
                    })
                })
                .flatten()
                .filter(|dotted| match ctx.lookup(dotted) {
                    Some(Binding::Sym(sym)) => self.syms[*sym].stage == Some(number),
                    _ => false,
                });
            match late {
                Some(dotted) => self.push(
                    Diag::error(
                        &file,
                        "gate",
                        diag.span,
                        format!("the gate asks before {name} runs; `{dotted}` is set inside it"),
                    )
                    .help("a gate can name params and values from earlier stages"),
                ),
                None => self.push(diag),
            }
        }
        let why = if header.mode == ast::Mode::Guide {
            Some("a guide has no gates".to_string())
        } else if header.gates == ast::GateMode::Mutating && !steps_mutating(steps) {
            Some(format!(
                "{name} only reads, so it has no gate under `gates mutating`"
            ))
        } else {
            None
        };
        if let Some(why) = why {
            self.push(
                Diag::error(
                    &file,
                    "gate",
                    text.span,
                    format!("a `gate` line, but {why}"),
                )
                .help("remove the line; a `note` can say what the stage does"),
            );
        }
        Some(gate)
    }

    /// Warns when a gated stage opens with a `confirm`: the gate has just asked, so the person
    /// answers the same question twice. Only `note`, `warn` and `record` may come before it.
    fn check_leading_confirm(
        &mut self,
        ctx: &Ctx,
        number: usize,
        steps: &[ir::Step],
        header: &ast::Header,
    ) {
        let gated = header.mode != ast::Mode::Guide
            && (header.gates == ast::GateMode::All || steps_mutating(steps));
        if !gated {
            return;
        }
        let first = steps
            .iter()
            .find(|step| !matches!(step.kind, ir::StepKind::Say { .. }));
        if let Some(step) = first
            && matches!(step.kind, ir::StepKind::Confirm(_))
        {
            let name = if number == 0 {
                "the preflight".to_string()
            } else {
                format!("stage {number}")
            };
            self.push(
                Diag::warning(
                    &ctx.file,
                    "confirm",
                    step.loc.span,
                    format!(
                        "`confirm` at {} asks right after the gate of {name}",
                        step.id
                    ),
                )
                .help("put its question in a `gate \"<text>\"` line before the stage's steps"),
            );
        }
    }

    fn check_no_secret(&mut self, template: &ir::Interpolated, what: &str) {
        for part in &template.parts {
            if let IPart::Sym { sym, loc, .. } = part
                && self.syms[*sym].secret
            {
                let name = self.syms[*sym].name.clone();
                self.push(
                    Diag::error(
                        &loc.file,
                        "secret",
                        loc.span,
                        format!("secret `{name}` cannot appear in {what}"),
                    )
                    .help(
                        "korin never shows secrets; pass them to commands with `env NAME={secret}`",
                    ),
                );
            }
        }
    }

    /// Whether a path names a file inside `{korin.out}`: exactly `{korin.out}` followed by one
    /// literal `/name...` with no `..`. Anything else, such as `{korin.out}-x` or a `{value}`
    /// that could hold `../` at run time, could reach outside the scratch directory.
    fn inside_korin_out(&self, path: &ir::Interpolated) -> bool {
        match path.parts.as_slice() {
            [IPart::Sym { sym, .. }, IPart::Lit(rest)] if *sym == self.korin_out => {
                rest.starts_with('/')
                    && rest.split('/').any(|c| !c.is_empty())
                    && !rest.split('/').any(|c| c == "..")
            }
            _ => false,
        }
    }

    /// A poll repeats reads until a condition holds. Anything that changes state, asks the
    /// human or takes the terminal would repeat with it, so the checker rejects it.
    fn check_poll_body(&mut self, body: &[ir::Step]) {
        for step in body {
            let what = match &step.kind {
                ir::StepKind::Command(c) if c.kind.is_mutating() => Some(c.kind.keyword()),
                ir::StepKind::Confirm(_) => Some("confirm"),
                ir::StepKind::Check(_) => Some("check"),
                ir::StepKind::Ask { .. } => Some("ask"),
                ir::StepKind::When { body, .. }
                | ir::StepKind::Each { body, .. }
                | ir::StepKind::Poll { body, .. }
                | ir::StepKind::Call { body, .. } => {
                    self.check_poll_body(body);
                    None
                }
                _ => None,
            };
            if let Some(what) = what {
                self.push(
                    Diag::error(
                        &step.loc.file,
                        "poll",
                        step.loc.span,
                        format!("a `poll` repeats reads only, so it cannot contain `{what}`"),
                    )
                    .help("move the step before or after the poll"),
                );
            }
        }
    }

    /// A guide wizard only reads, so the checker rejects every step that changes state, at
    /// any depth. A step inside a template is reported at the call in the wizard, which is
    /// where the author can act; `call` is that call's step, once the walk is inside one.
    /// Rejects `mutate` and `script mutate` in a block that may only read: a guide's stages,
    /// or the preflight. Steps inside templates count, and are reported at the call.
    fn check_read_only(&mut self, steps: &[ir::Step], call: Option<&ir::Step>, why: ReadOnly) {
        let (code, what) = match why {
            ReadOnly::Guide(_) => ("guide", "a guide"),
            ReadOnly::Preflight => ("preflight", "a preflight"),
        };
        for step in steps {
            match &step.kind {
                ir::StepKind::Command(c)
                    if matches!(c.kind, CommandKind::Mutate | CommandKind::ScriptMutate) =>
                {
                    let keyword = c.kind.keyword();
                    let way_out = match why {
                        ReadOnly::Guide(_) => "remove `mode guide`",
                        ReadOnly::Preflight => "move it into a stage",
                    };
                    let mut diag = match call {
                        Some(call) => {
                            let label = match &call.kind {
                                ir::StepKind::Call { label, .. } => label.as_str(),
                                _ => "the template",
                            };
                            let (line, _) = step.loc.file.line_col(step.loc.span.start);
                            Diag::error(
                                &call.loc.file,
                                code,
                                call.loc.span,
                                format!("`{label}` runs `{keyword}`, and {what} only reads"),
                            )
                            .label("this template call")
                            .help(format!(
                                "step {} at {}:{line} is `{keyword}`; call a template that only \
                                 reads, or {way_out}",
                                step.id, step.loc.file.name
                            ))
                        }
                        None => Diag::error(
                            &step.loc.file,
                            code,
                            step.loc.span,
                            format!("{what} only reads, so it cannot contain `{keyword}`"),
                        )
                        .help(match why {
                            ReadOnly::Guide(_) => {
                                "use `read` or `script read`, or remove `mode guide` to gate each stage"
                            }
                            ReadOnly::Preflight => {
                                "use `read` or `script read`, or move the step into a stage"
                            }
                        }),
                    };
                    let in_wizard = Arc::ptr_eq(&diag_file(call, step), &self.wizard_file);
                    if let ReadOnly::Guide(Some(mode)) = why
                        && in_wizard
                    {
                        diag = diag.related(mode, "guide mode declared here");
                    }
                    self.push(diag);
                }
                ir::StepKind::Call { body, .. } => {
                    self.check_read_only(body, call.or(Some(step)), why);
                }
                ir::StepKind::When { body, .. }
                | ir::StepKind::Each { body, .. }
                | ir::StepKind::Poll { body, .. } => self.check_read_only(body, call, why),
                _ => {}
            }
        }
    }

    // ---- expressions ----

    /// The condition of a `when`, an `assert` or a poll's `until` or `fail`: the only places
    /// `env.NAME` may be read.
    fn condition_root(&mut self, ctx: &mut Ctx, expr: &ast::Expr) -> ir::Expr {
        let outer = std::mem::replace(&mut self.env_ok, true);
        let lowered = self.condition(ctx, expr);
        self.env_ok = outer;
        lowered
    }

    /// `env.NAME` as a condition reads it, or an error where it may not be read.
    fn env_ref(&mut self, ctx: &Ctx, r: &ast::Ref, exists: bool) -> Option<ir::Expr> {
        // A bare `env` is an ordinary name, such as a param; only `env.<NAME>` reads one.
        if r.path.len() < 2 || r.path[0] != "env" {
            return None;
        }
        let file = Arc::clone(&ctx.file);
        let dotted = r.dotted();
        let poison = Some(ir::Expr::Num("0".into()));
        if r.path.len() != 2 {
            self.error(
                &file,
                "name",
                r.span,
                format!("`{dotted}` is not an environment value"),
            )
            .help = Some("name one variable, as in `env.HOME`".into());
            return poison;
        }
        let name = r.path[1].clone();
        if !self.env_ok {
            self.error(
                &file,
                "name",
                r.span,
                format!("`{dotted}` works only in a condition"),
            )
            .help = Some(
                "read it in a `when`, an `assert`, or a poll's `until` or `fail`; commands get the environment on their own".into(),
            );
            return poison;
        }
        if name.starts_with("KORIN_SECRET_") {
            self.error(
                &file,
                "secret",
                r.span,
                format!("`{dotted}` is a secret, and secrets reach a wizard as params"),
            )
            .help = Some("declare it with `param <name> secret`".into());
            return poison;
        }
        Some(if exists {
            ir::Expr::EnvExists(name)
        } else {
            ir::Expr::Env(name)
        })
    }

    fn condition(&mut self, ctx: &mut Ctx, expr: &ast::Expr) -> ir::Expr {
        let (lowered, ty) = self.expr(ctx, expr);
        if ty != ETy::Bool {
            let file = Arc::clone(&ctx.file);
            self.error(
                &file,
                "type",
                expr.span(),
                "a condition must be true or false",
            )
            .help = Some("use an `expect`, a comparison, `in`, `~` or `exists`".into());
        }
        lowered
    }

    fn expr(&mut self, ctx: &mut Ctx, expr: &ast::Expr) -> (ir::Expr, ETy) {
        let file = Arc::clone(&ctx.file);
        let poison = (ir::Expr::Num("0".into()), ETy::Bool);
        match expr {
            ast::Expr::Ref(r) => {
                if let Some(env) = self.env_ref(ctx, r, false) {
                    return (env, ETy::Value);
                }
                let dotted = r.dotted();
                match ctx.lookup(&dotted).cloned() {
                    None => {
                        self.unknown_name(ctx, r);
                        poison
                    }
                    Some(Binding::Alias) => {
                        self.error(
                            &file,
                            "name",
                            r.span,
                            format!("`{dotted}` is a template alias, not a value"),
                        );
                        poison
                    }
                    Some(Binding::Arg {
                        text: template,
                        list,
                    }) => match list {
                        Some(sym) => (ir::Expr::Sym(sym), ETy::List),
                        None => (ir::Expr::Str(template), ETy::Value),
                    },
                    Some(Binding::Sym(sym)) => {
                        let ty = self.syms[sym].ty;
                        if ty != Ty::Bool {
                            self.require_available(ctx, sym, r.span);
                        }
                        self.record_reference(ctx, sym, r.span, false);
                        let ety = match ty {
                            Ty::Bool => ETy::Bool,
                            Ty::List => ETy::List,
                            Ty::Scalar | Ty::Json => ETy::Value,
                        };
                        (ir::Expr::Sym(sym), ety)
                    }
                }
            }
            ast::Expr::Exists(r) => {
                if let Some(env) = self.env_ref(ctx, r, true) {
                    return (env, ETy::Bool);
                }
                let dotted = r.dotted();
                match ctx.lookup(&dotted).cloned() {
                    Some(Binding::Sym(sym)) if self.syms[sym].optional => {
                        self.record_reference(ctx, sym, r.span, true);
                        (ir::Expr::Exists(sym), ETy::Bool)
                    }
                    Some(_) => {
                        self.error(&file, "type", r.span, format!("`exists` applies only to an optional capture, and `{dotted}` is not one"))
                            .help = Some("mark a capture optional with `?`, as in `capture name? = ...`".into());
                        poison
                    }
                    None => {
                        self.unknown_name(ctx, r);
                        poison
                    }
                }
            }
            ast::Expr::Str(template) => (
                ir::Expr::Str(self.interpolated(ctx, template, ICtx::Text)),
                ETy::Value,
            ),
            ast::Expr::Num(n) => (ir::Expr::Num(n.value.clone()), ETy::Value),
            ast::Expr::List(items, _) => {
                let mut lowered = Vec::new();
                for item in items {
                    let (e, ty) = self.expr(ctx, item);
                    if ty != ETy::Value {
                        self.error(
                            &file,
                            "type",
                            item.span(),
                            "list items must be strings, numbers or names of scalars",
                        );
                    }
                    lowered.push(e);
                }
                (ir::Expr::List(lowered), ETy::List)
            }
            ast::Expr::Cmp(op, a, b) => {
                let (la, ta) = self.expr(ctx, a);
                let (lb, tb) = self.expr(ctx, b);
                for (ty, e) in [(ta, a), (tb, b)] {
                    if ty != ETy::Value {
                        self.error(
                            &file,
                            "type",
                            e.span(),
                            "comparisons take values, not `expect` names or lists",
                        );
                    }
                }
                (ir::Expr::Cmp(*op, Box::new(la), Box::new(lb)), ETy::Bool)
            }
            ast::Expr::In(a, b) => {
                let (la, ta) = self.expr(ctx, a);
                let (lb, tb) = self.expr(ctx, b);
                if ta != ETy::Value {
                    self.error(
                        &file,
                        "type",
                        a.span(),
                        "the left side of `in` must be a value",
                    );
                }
                if tb != ETy::List {
                    self.error(
                        &file,
                        "type",
                        b.span(),
                        "the right side of `in` must be a list",
                    );
                }
                (ir::Expr::In(Box::new(la), Box::new(lb)), ETy::Bool)
            }
            ast::Expr::Regex(a, re) => {
                let (la, ta) = self.expr(ctx, a);
                if ta != ETy::Value {
                    self.error(
                        &file,
                        "type",
                        a.span(),
                        "the left side of `~` must be a value",
                    );
                }
                let pattern = self.regex_template(ctx, &re.value, re.span, false);
                (ir::Expr::Regex(Box::new(la), pattern), ETy::Bool)
            }
            ast::Expr::Not(inner, _) => {
                let lowered = self.condition(ctx, inner);
                (ir::Expr::Not(Box::new(lowered)), ETy::Bool)
            }
            ast::Expr::And(a, b) => {
                let la = self.condition(ctx, a);
                let guards = self.guards_of(&la);
                let depth = ctx.guards.len();
                ctx.guards.extend(guards);
                let lb = self.condition(ctx, b);
                ctx.guards.truncate(depth);
                (ir::Expr::And(Box::new(la), Box::new(lb)), ETy::Bool)
            }
            ast::Expr::Or(a, b) => {
                let la = self.condition(ctx, a);
                let lb = self.condition(ctx, b);
                (ir::Expr::Or(Box::new(la), Box::new(lb)), ETy::Bool)
            }
        }
    }

    /// The guards a condition proves when it is true: its top-level conjuncts.
    fn guards_of(&self, expr: &ir::Expr) -> Vec<Guard> {
        match expr {
            ir::Expr::And(a, b) => {
                let mut guards = self.guards_of(a);
                guards.extend(self.guards_of(b));
                guards
            }
            ir::Expr::Not(inner) => match inner.as_ref() {
                ir::Expr::Sym(sym) if self.syms[*sym].kind == SymKind::Expect => {
                    vec![Guard::Not(*sym)]
                }
                _ => Vec::new(),
            },
            ir::Expr::Sym(sym) if self.syms[*sym].kind == SymKind::Expect => vec![Guard::Is(*sym)],
            ir::Expr::Exists(sym) => vec![Guard::Exists(*sym)],
            _ => Vec::new(),
        }
    }

    /// A regex's text as a template: each `{name}` (a name starts with a letter or `_`)
    /// becomes the value, matched as literal text. `{2,3}` stays a count, and `\{` stays a
    /// literal brace. The pattern is checked with each value as `x`.
    fn regex_template(
        &mut self,
        ctx: &mut Ctx,
        pattern: &str,
        span: Span,
        needs_group: bool,
    ) -> ir::Interpolated {
        let mut parts: Vec<IPart> = Vec::new();
        let mut literal = String::new();
        let mut chars = pattern.char_indices().peekable();
        while let Some((index, ch)) = chars.next() {
            if ch == '\\' {
                literal.push(ch);
                if let Some((_, next)) = chars.next() {
                    literal.push(next);
                }
                continue;
            }
            if ch == '{'
                && let Some(end) = pattern[index + 1..].find('}')
            {
                let inner = &pattern[index + 1..index + 1 + end];
                let path: Vec<&str> = inner.split('.').collect();
                let is_name = path.iter().all(|part| {
                    part.chars().next().is_some_and(is_name_start)
                        && part.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                });
                if is_name {
                    if !literal.is_empty() {
                        parts.push(IPart::Lit(std::mem::take(&mut literal)));
                    }
                    let r = ast::Ref {
                        path: path.iter().map(|p| (*p).to_string()).collect(),
                        splat: false,
                        span,
                    };
                    parts.extend(self.interpolated_ref(ctx, &r, ICtx::Text, false));
                    // Skip past the `}`.
                    while chars.next_if(|(i, _)| *i <= index + 1 + end).is_some() {}
                    continue;
                }
            }
            literal.push(ch);
        }
        if !literal.is_empty() {
            parts.push(IPart::Lit(literal));
        }
        let checked: String = parts
            .iter()
            .map(|part| match part {
                IPart::Lit(text) => text.clone(),
                IPart::Sym { .. } => "x".to_string(),
            })
            .collect();
        let file = Arc::clone(&ctx.file);
        self.check_regex(&file, &checked, span, needs_group);
        ir::Interpolated {
            parts,
            loc: ctx.loc(span),
        }
    }

    fn check_regex(
        &mut self,
        file: &Arc<SourceFile>,
        pattern: &str,
        span: Span,
        needs_group: bool,
    ) {
        match regex::Regex::new(pattern) {
            Err(error) => {
                let text = error.to_string();
                let reason = text
                    .lines()
                    .find_map(|line| line.strip_prefix("error: "))
                    .unwrap_or(&text)
                    .to_string();
                self.push(Diag::error(
                    file,
                    "regex",
                    span,
                    format!("invalid regex: {reason}"),
                ));
            }
            Ok(re) if needs_group && re.captures_len() < 2 => {
                self.push(
                    Diag::error(file, "regex", span, "a `regex` capture needs a group")
                        .help("wrap the part to capture in parentheses, as in `/(\\d+) rows/`"),
                );
            }
            Ok(_) => {}
        }
    }

    // ---- steps ----

    fn steps(&mut self, ctx: &mut Ctx, steps: &[ast::Step], prefix: &str) -> Vec<ir::Step> {
        steps
            .iter()
            .enumerate()
            .filter_map(|(index, step)| self.step(ctx, step, format!("{prefix}.{}", index + 1)))
            .collect()
    }

    fn unattended_error(&mut self, ctx: &Ctx, span: Span, what: &str) {
        if let Some(header) = self.unattended {
            let file = Arc::clone(&ctx.file);
            let wizard = Arc::clone(&self.wizard_file);
            let mut diag = Diag::error(
                &file,
                "unattended",
                span,
                format!("{what} cannot run unattended"),
            )
            .help("remove `unattended allowed`, or remove this step");
            if Arc::ptr_eq(&file, &wizard) {
                diag = diag.related(header, "declared here");
            }
            self.push(diag);
        }
    }

    /// A line of a `check`, shown to the operator: its values are tracked like any other
    /// use, so `--from` and skips account for them, and it may not show a secret.
    fn check_text(
        &mut self,
        ctx: &mut Ctx,
        text: &ast::Interpolated,
        what: &str,
    ) -> ir::Interpolated {
        let text = self.interpolated(ctx, text, ICtx::Text);
        self.check_no_secret(&text, what);
        text
    }

    /// The preflight runs before any stage, as setup the operator does not judge, so it
    /// holds no `check`, even inside a template. A check in a template is reported at the
    /// call.
    fn check_no_checks_in_preflight(&mut self, steps: &[ir::Step]) {
        for step in steps {
            let Some(check) = first_check(std::slice::from_ref(step)) else {
                continue;
            };
            let diag = if std::ptr::eq(check, step) {
                Diag::error(
                    &step.loc.file,
                    "preflight",
                    step.loc.span,
                    "a preflight cannot contain `check`",
                )
            } else {
                Diag::error(
                    &step.loc.file,
                    "preflight",
                    step.loc.span,
                    format!(
                        "this step runs the `check` at {}, and a preflight cannot contain one",
                        check.id
                    ),
                )
            };
            self.push(diag.help("move the check into a stage"));
        }
    }

    fn step(&mut self, ctx: &mut Ctx, step: &ast::Step, id: String) -> Option<ir::Step> {
        let loc = ctx.loc(step.span());
        let kind = match step {
            ast::Step::Command(command) => ir::StepKind::Command(self.command(ctx, command, &id)),
            ast::Step::Confirm { text, span } => {
                self.unattended_error(ctx, *span, "`confirm`");
                let text = self.interpolated(ctx, text, ICtx::Text);
                self.check_no_secret(&text, "a `confirm` message");
                ir::StepKind::Confirm(text)
            }
            ast::Step::Check(check) => {
                self.unattended_error(ctx, check.span, "`check`");
                let title = self.check_text(ctx, &check.title, "a `check` title");
                let action = check
                    .action
                    .as_ref()
                    .map(|t| self.check_text(ctx, t, "a `check` line"));
                let look = check
                    .look
                    .as_ref()
                    .map(|t| self.check_text(ctx, t, "a `check` line"));
                let criteria = check
                    .criteria
                    .as_ref()
                    .map(|t| self.check_text(ctx, t, "a `check` line"));
                ir::StepKind::Check(ir::Check {
                    title,
                    action,
                    look,
                    criteria,
                })
            }
            ast::Step::Ask {
                name,
                secret,
                prompt,
                ..
            } => {
                let prompt = self.interpolated(ctx, prompt, ICtx::Text);
                self.check_no_secret(&prompt, "a prompt");
                let sym = self.new_sym(ctx, &name.value, SymKind::Ask, Ty::Scalar, name.span);
                self.syms[sym].secret = *secret;
                self.syms[sym].producer = Some(id.clone());
                self.define_name(ctx, &name.value, name.span, Binding::Sym(sym));
                ir::StepKind::Ask {
                    sym,
                    secret: *secret,
                    prompt,
                }
            }
            ast::Step::Assert { cond, message, .. } => {
                let cond = self.condition_root(ctx, cond);
                let message = self.interpolated(ctx, message, ICtx::Text);
                self.check_no_secret(&message, "an `assert` message");
                ir::StepKind::Assert { cond, message }
            }
            ast::Step::When { cond, body, .. } => {
                let cond = self.condition_root(ctx, cond);
                let guards = self.guards_of(&cond);
                let depth = ctx.guards.len();
                ctx.guards.extend(guards);
                ctx.scopes.push(HashMap::new());
                let body = self.steps(ctx, body, &id);
                ctx.scopes.pop();
                ctx.guards.truncate(depth);
                ir::StepKind::When { cond, body }
            }
            ast::Step::Each {
                var, list, body, ..
            } => {
                let (list_expr, ty) = self.expr(ctx, list);
                if ty != ETy::List {
                    let file = Arc::clone(&ctx.file);
                    self.error(&file, "type", list.span(), "`each` needs a list")
                        .help =
                        Some("use a list literal, a `lines` capture or a `jq list` capture".into());
                }
                let secret = expr_syms(&list_expr).iter().any(|s| self.syms[*s].secret);
                ctx.scopes.push(HashMap::new());
                let sym = self.new_sym(ctx, &var.value, SymKind::EachVar, Ty::Scalar, var.span);
                self.syms[sym].secret = secret;
                // An item of a list that may be withheld may be withheld too.
                self.syms[sym].from_secret_step = expr_syms(&list_expr)
                    .iter()
                    .any(|s| self.syms[*s].from_secret_step);
                self.syms[sym].producer = Some(id.clone());
                self.define_name(ctx, &var.value, var.span, Binding::Sym(sym));
                let body = self.steps(ctx, body, &id);
                ctx.scopes.pop();
                ir::StepKind::Each {
                    var: sym,
                    list: list_expr,
                    body,
                }
            }
            ast::Step::Poll(poll) => {
                if poll.every.value.0 > poll.limit.value.0 {
                    let file = Arc::clone(&ctx.file);
                    self.error(
                        &file,
                        "poll",
                        poll.every.span,
                        "the poll interval is longer than its limit",
                    );
                }
                let body = self.steps(ctx, &poll.body, &id);
                self.check_poll_body(&body);
                let until = self.condition_root(ctx, &poll.until);
                let fail = poll.fail.as_ref().map(|f| self.condition_root(ctx, f));
                ir::StepKind::Poll {
                    every: poll.every.value.0,
                    limit: poll.limit.value.0,
                    body,
                    until,
                    fail,
                }
            }
            ast::Step::Say { kind, text, .. } => {
                let text = self.interpolated(ctx, text, ICtx::Text);
                let what = match kind {
                    ast::SayKind::Note => "a `note`",
                    ast::SayKind::Warn => "a `warn`",
                    ast::SayKind::Record => "a `record`",
                };
                self.check_no_secret(&text, what);
                ir::StepKind::Say { kind: *kind, text }
            }
            ast::Step::Call(call) => return self.call(ctx, call, id, loc),
        };
        Some(ir::Step { id, loc, kind })
    }

    #[allow(clippy::too_many_lines)]
    fn command(&mut self, ctx: &mut Ctx, command: &ast::Command, id: &str) -> ir::Command {
        let file = Arc::clone(&ctx.file);
        let argv: Vec<ir::Interpolated> = command
            .argv
            .iter()
            .map(|word| self.interpolated(ctx, word, ICtx::Argv))
            .collect();

        let exe = match argv[0].literal() {
            Some(name) if name.contains('/') => ir::Exe::Path(normalize(&file.dir().join(&name))),
            Some(name) => ir::Exe::Name(name),
            None => {
                self.error(&file, "exe", command.argv[0].span, "the executable must be literal text")
                    .help = Some("korin resolves every executable before stage 1, so it cannot come from a param, an `ask` or a capture".into());
                ir::Exe::Name(String::new())
            }
        };
        if let Some(allow) = &self.allow {
            let allowed = match &exe {
                ir::Exe::Name(name) => name.is_empty() || allow.names.contains(name),
                ir::Exe::Path(path) => allow.paths.contains(path),
            };
            if !allowed {
                let span = allow.span;
                let wizard = Arc::clone(&self.wizard_file);
                let mut diag = Diag::error(
                    &file,
                    "allow",
                    command.argv[0].span,
                    format!("`{}` is not in the `allow` list", exe.display()),
                )
                .help("add it to the `allow` header, or run a different program");
                if Arc::ptr_eq(&file, &wizard) {
                    diag = diag.related(span, "allowed executables");
                }
                self.push(diag);
            }
        }

        if command.kind == CommandKind::Interactive {
            self.unattended_error(ctx, command.span, "`interactive`");
            if let Some(timeout) = &command.timeout {
                self.error(
                    &file,
                    "timeout",
                    timeout.span,
                    "`timeout` is not allowed on `interactive`",
                )
                .help = Some("a human is using the terminal; korin will not interrupt them".into());
            }
            for template in &argv {
                self.check_no_secret(
                    template,
                    "an `interactive` command, whose screen korin cannot redact",
                );
            }
        }

        let env: Vec<(String, ir::Interpolated)> = command
            .env
            .iter()
            .map(|(name, value)| (name.value.clone(), self.interpolated(ctx, value, ICtx::Env)))
            .collect();

        // Expects first, so captures can name them with `on`.
        let mut expects = Vec::new();
        let mut expect_names: HashMap<String, Sym> = HashMap::new();
        for expect in &command.expects {
            let matches = expect
                .matches
                .iter()
                .map(|p| match &p.value {
                    ast::Match::Exit(code) => ir::Match::Exit(*code),
                    ast::Match::ExitNonZero => ir::Match::ExitNonZero,
                    ast::Match::Signal(name) => ir::Match::Signal(name.clone()),
                    ast::Match::Stdout(re) => {
                        ir::Match::Stdout(self.regex_template(ctx, re, p.span, false))
                    }
                    ast::Match::Stderr(re) => {
                        ir::Match::Stderr(self.regex_template(ctx, re, p.span, false))
                    }
                    ast::Match::Missing(path) => {
                        ir::Match::Missing(self.interpolated(ctx, path, ICtx::Path))
                    }
                })
                .collect();
            let sym = self.new_sym(
                ctx,
                &expect.name.value,
                SymKind::Expect,
                Ty::Bool,
                expect.name.span,
            );
            self.syms[sym].producer = Some(id.to_string());
            expect_names.insert(expect.name.value.clone(), sym);
            expects.push((expect.name.clone(), ir::Expect { sym, matches }));
        }

        let secret_producing = command.captures.iter().any(|c| c.secret);
        let mut captures = Vec::new();
        let mut capture_names = Vec::new();
        for capture in &command.captures {
            let mut jq_vars = Vec::new();
            let mut regex = None;
            match &capture.mode.value {
                CaptureMode::Jq(filter)
                | CaptureMode::JqList(filter)
                | CaptureMode::JqJson(filter) => {
                    jq_vars = self.jq_vars(ctx, filter, capture.mode.span);
                    let names: Vec<String> = jq_vars.iter().map(|(n, _)| n.clone()).collect();
                    if let Err(error) = Jq::compile_with(filter, &names) {
                        let mut diag = Diag::error(&file, "jq", capture.mode.span, error.clone());
                        if let Some(at) = error.find("undefined $") {
                            let missing: String = error[at + "undefined $".len()..]
                                .chars()
                                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                                .collect();
                            let close = ctx.close_names(&missing);
                            let help = if close.is_empty() {
                                "a jq filter uses a korin value as `$name`; define it with `param`, `ask` or `capture` before this line".to_string()
                            } else {
                                let names: Vec<String> =
                                    close.iter().map(|n| format!("`${n}`")).collect();
                                format!("did you mean {}?", names.join(" or "))
                            };
                            diag = diag.help(help);
                        }
                        self.push(diag);
                    }
                }
                CaptureMode::Regex(re) => {
                    regex = Some(self.regex_template(ctx, re, capture.mode.span, true));
                }
                CaptureMode::Text | CaptureMode::Lines => {}
            }
            let on = capture.on.as_ref().and_then(|on| {
                let found = expect_names.get(&on.value).copied();
                if found.is_none() {
                    self.push(
                        Diag::error(
                            &file,
                            "name",
                            on.span,
                            format!("`{}` is not an `expect` of this command", on.value),
                        )
                        .help("`on` names an `expect` declared on the same command"),
                    );
                }
                found
            });
            let file_template = capture
                .file
                .as_ref()
                .map(|path| self.interpolated(ctx, path, ICtx::Path));
            if capture.secret
                && let Some(path) = &file_template
                && !self.inside_korin_out(path)
            {
                self.error(
                    &file,
                    "secret",
                    path.loc.span,
                    "a secret file capture must read from inside `{korin.out}`",
                )
                .help = Some(
                    "korin deletes `{korin.out}` when the step ends; it cannot delete other files"
                        .into(),
                );
            }
            let ty = match capture.mode.value {
                CaptureMode::JqList(_) | CaptureMode::Lines => Ty::List,
                CaptureMode::JqJson(_) => Ty::Json,
                _ => Ty::Scalar,
            };
            let sym = self.new_sym(
                ctx,
                &capture.name.value,
                SymKind::Capture,
                ty,
                capture.name.span,
            );
            let info = &mut self.syms[sym];
            info.secret = capture.secret;
            info.optional = capture.optional;
            info.producer = Some(id.to_string());
            info.on = on;
            info.step_expects = if on.is_some() {
                Vec::new()
            } else {
                expects.iter().map(|(_, o)| o.sym).collect()
            };
            info.from_secret_step = secret_producing && !capture.secret;
            capture_names.push((capture.name.clone(), sym));
            captures.push(ir::Capture {
                sym,
                mode: capture.mode.value.clone(),
                jq_vars,
                regex,
                file: file_template,
                on,
                optional: capture.optional,
                secret: capture.secret,
            });
        }
        for (name, expect) in &expects {
            self.define_name(ctx, &name.value, name.span, Binding::Sym(expect.sym));
        }
        for (name, sym) in capture_names {
            self.define_name(ctx, &name.value, name.span, Binding::Sym(sym));
        }

        // Withheld values may never reach a command; warn where one might.
        for template in argv.iter().chain(env.iter().map(|(_, t)| t)) {
            for part in &template.parts {
                if let IPart::Sym { sym, loc, .. } = part
                    && self.syms[*sym].from_secret_step
                {
                    let name = self.syms[*sym].name.clone();
                    self.push(
                        Diag::warning(&loc.file, "withheld", loc.span, format!("`{name}` may be withheld at runtime"))
                            .help("it comes from a step with a secret capture; if that secret does not resolve, korin refuses to pass this value to a command"),
                    );
                }
            }
        }

        ir::Command {
            kind: command.kind,
            exe,
            argv,
            captures,
            expects: expects.into_iter().map(|(_, o)| o).collect(),
            env,
            timeout: command.timeout.as_ref().map(|t| t.value.0),
            output: command.output.as_ref().map(|o| o.value),
            secret_producing,
        }
    }

    fn call(&mut self, ctx: &mut Ctx, call: &ast::Call, id: String, loc: Loc) -> Option<ir::Step> {
        let file = Arc::clone(&ctx.file);
        let Some(&module) = ctx.imports.get(&call.module.value) else {
            self.error(
                &file,
                "module",
                call.module.span,
                format!("unknown module `{}`", call.module.value),
            )
            .help = Some(format!("import it with `use {}`", call.module.value));
            return None;
        };
        let Some(define) = self.mods[module].defines.get(&call.template.value).cloned() else {
            let mut names: Vec<&String> = self.mods[module].defines.keys().collect();
            names.sort();
            let names = names
                .iter()
                .map(|n| n.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            self.error(
                &file,
                "template",
                call.template.span,
                format!(
                    "module `{}` has no template `{}`",
                    call.module.value, call.template.value
                ),
            )
            .help = Some(format!("its templates are: {names}"));
            return None;
        };
        if call.args.len() != define.params.len() {
            self.error(
                &file,
                "template",
                call.span,
                format!(
                    "`{}.{}` takes {} argument(s), but {} were given",
                    call.module.value,
                    call.template.value,
                    define.params.len(),
                    call.args.len()
                ),
            );
            return None;
        }
        if !define.exports.is_empty() && call.alias.is_none() {
            let exports: Vec<&str> = define.exports.iter().map(|e| e.value.as_str()).collect();
            self.error(
                &file,
                "template",
                call.span,
                format!(
                    "`{}.{}` exports values, so it needs `as <alias>`",
                    call.module.value, call.template.value
                ),
            )
            .help = Some(format!("its exports are: {}", exports.join(", ")));
        }
        let key = format!("{}#{}", self.mods[module].key, define.name.value);
        if let Some(position) = self.call_stack.iter().position(|k| *k == key) {
            let mut chain: Vec<String> = self.call_stack[position..]
                .iter()
                .map(|k| short_key(k))
                .collect();
            chain.push(short_key(&key));
            self.push(
                Diag::error(
                    &file,
                    "call-cycle",
                    call.span,
                    "this call makes a template call itself",
                )
                .help(format!("call chain: {}", chain.join(" → "))),
            );
            return None;
        }

        let args: Vec<(ir::Interpolated, Option<Sym>)> = call
            .args
            .iter()
            .map(|arg| {
                let template = self.interpolated(ctx, arg, ICtx::Arg);
                let list = match template.parts.as_slice() {
                    [IPart::Sym { sym, .. }] if self.syms[*sym].ty == Ty::List => Some(*sym),
                    _ => None,
                };
                (template, list)
            })
            .collect();

        self.call_count += 1;
        let alias = call
            .alias
            .as_ref()
            .map_or_else(|| format!("$call{}", self.call_count), |a| a.value.clone());
        let alias_ok = match &call.alias {
            Some(a) => self.define_name(ctx, &a.value, a.span, Binding::Alias),
            None => true,
        };

        let mut params = HashMap::new();
        for (param, (template, list)) in define.params.iter().zip(args) {
            params.insert(
                param.value.clone(),
                Binding::Arg {
                    text: template,
                    list,
                },
            );
        }
        let mod_file = Arc::clone(&self.mods[module].file);
        let mut body_ctx = Ctx {
            imports: self.mods[module].imports.clone(),
            file: Arc::clone(&mod_file),
            scopes: vec![params],
            guards: Vec::new(),
            stage: ctx.stage,
            naming: Some(Naming {
                alias: alias.clone(),
                exports: define.exports.iter().map(|e| e.value.clone()).collect(),
            }),
        };
        self.call_stack.push(key);
        let body = self.steps(&mut body_ctx, &define.body, &id);
        self.call_stack.pop();

        if let Some(a) = call.alias.as_ref().filter(|_| alias_ok) {
            for export in &define.exports {
                match body_ctx.scopes[0].get(&export.value) {
                    Some(Binding::Sym(sym)) => {
                        let sym = *sym;
                        let name = format!("{}.{}", a.value, export.value);
                        self.define_name(ctx, &name, a.span, Binding::Sym(sym));
                    }
                    _ => {
                        self.push(Diag::error(
                            &mod_file,
                            "template",
                            export.span,
                            format!(
                                "`{}` is exported but never defined in the template body",
                                export.value
                            ),
                        ));
                    }
                }
            }
        }

        let label = file.text[call.span.start..call.span.end].to_string();
        Some(ir::Step {
            id,
            loc,
            kind: ir::StepKind::Call {
                label,
                alias: call.alias.as_ref().map(|a| a.value.clone()),
                body,
            },
        })
    }
}

/// `env file` lines, with each path joined to the wizard file's directory. The path keeps its
/// `..` parts, so the OS resolves them after any symlink, as a tool opening the same path does.
fn env_files(file: &SourceFile, lines: &[Spanned<String>]) -> Vec<ir::EnvFile> {
    lines
        .iter()
        .map(|line| ir::EnvFile {
            written: line.value.clone(),
            path: file.dir().join(&line.value),
        })
        .collect()
}

fn expr_syms(expr: &ir::Expr) -> Vec<Sym> {
    match expr {
        ir::Expr::Sym(s) | ir::Expr::Exists(s) => vec![*s],
        ir::Expr::Str(t) => t.syms().collect(),
        ir::Expr::List(items) => items.iter().flat_map(expr_syms).collect(),
        ir::Expr::Or(a, b) | ir::Expr::And(a, b) | ir::Expr::Cmp(_, a, b) | ir::Expr::In(a, b) => {
            let mut v = expr_syms(a);
            v.extend(expr_syms(b));
            v
        }
        ir::Expr::Not(e) => expr_syms(e),
        ir::Expr::Regex(e, pattern) => {
            let mut v = expr_syms(e);
            v.extend(pattern.syms());
            v
        }
        ir::Expr::Num(_) | ir::Expr::Env(_) | ir::Expr::EnvExists(_) => Vec::new(),
    }
}

/// The file a guide diagnostic points into: the call's, else the step's.
fn diag_file(call: Option<&ir::Step>, step: &ir::Step) -> Arc<SourceFile> {
    Arc::clone(&call.map_or(&step.loc, |c| &c.loc).file)
}

/// Whether any step in `steps`, at any depth, makes a stage mutating.
pub fn steps_mutating(steps: &[ir::Step]) -> bool {
    steps.iter().any(|step| match &step.kind {
        ir::StepKind::Command(c) => c.kind.is_mutating(),
        ir::StepKind::When { body, .. }
        | ir::StepKind::Each { body, .. }
        | ir::StepKind::Poll { body, .. }
        | ir::StepKind::Call { body, .. } => steps_mutating(body),
        _ => false,
    })
}

/// Removes `.` and `..` components without touching the filesystem.
pub fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

fn short_key(key: &str) -> String {
    if let Some(rest) = key.strip_prefix("builtin:") {
        return rest.split('#').next().unwrap_or(rest).to_string()
            + key.find('#').map_or("", |i| &key[i..]);
    }
    let (path, template) = key
        .split_once('#')
        .map_or((key, None), |(p, t)| (p, Some(t)));
    let name = Path::new(path)
        .file_name()
        .map_or_else(|| path.to_string(), |n| n.to_string_lossy().into_owned());
    match template {
        Some(t) => format!("{name}#{t}"),
        None => name,
    }
}

fn is_name_start(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_'
}

/// The first `check` among `steps`, at any depth.
fn first_check(steps: &[ir::Step]) -> Option<&ir::Step> {
    steps.iter().find_map(|step| match &step.kind {
        ir::StepKind::Check(_) => Some(step),
        ir::StepKind::When { body, .. }
        | ir::StepKind::Each { body, .. }
        | ir::StepKind::Poll { body, .. }
        | ir::StepKind::Call { body, .. } => first_check(body),
        _ => None,
    })
}
