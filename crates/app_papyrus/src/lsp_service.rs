//! Background Papyrus parse/complete/definition worker.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use papyrus_core::ast::ScriptNode;
use papyrus_core::parser::parse_script;
use papyrus_core::resolver::{self, DiagnosticSeverity};
use papyrus_core::script_db::ScriptDB;

pub use papyrus_core::lsp::{CompletionItem, CompletionKind, DefinitionResult};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    Error,
    Warning,
}

/// 0-based, UI-facing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub line: usize,
    pub col: usize,
    pub end_line: usize,
    pub end_col: usize,
    pub message: String,
    pub severity: Severity,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletionResult {
    pub path: PathBuf,
    pub items: Vec<CompletionItem>,
}

/// Answer to [`LspRequest::Hover`]; `markdown` is `None` when nothing resolves at that spot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HoverResult {
    pub path: PathBuf,
    pub line: usize,
    pub col: usize,
    pub markdown: Option<String>,
}

/// `(line_1based, col_1based, message)` per blanked line.
pub type RecoveryError = (u32, u32, String);

pub const RECOVERY_MAX_ITERATIONS: usize = 10;
pub const RECOVERY_TIME_BUDGET: Duration = Duration::from_secs(2);

/// Blanks each erroring line in turn and re-parses until the text parses clean, so the resolver
/// still gets an AST. Bounded by `max_iterations` parses and `budget` wall time (checked between parses).
pub fn parse_error_recovery(text: &str, max_iterations: usize, budget: Duration) -> (Vec<RecoveryError>, Option<ScriptNode>) {
    let started = Instant::now();
    let src: Vec<&str> = text.split('\n').collect();
    let mut blanked = vec![false; src.len()];
    let mut errors = Vec::new();
    for _ in 0..max_iterations {
        if started.elapsed() > budget {
            log::warn!("papyrus parse recovery stopped after {:?}", started.elapsed());
            break;
        }
        let working: Vec<&str> = src.iter().zip(&blanked).map(|(l, &b)| if b { "" } else { *l }).collect();
        let result = parse_script(&working.join("\n"));
        if result.errors.is_empty() {
            return (errors, result.ast);
        }
        let fresh = result.errors.iter().find(|e| !blanked.get(e.line.saturating_sub(1) as usize).copied().unwrap_or(false));
        let Some(e) = fresh else { break };
        errors.push((e.line, e.col, e.message.clone()));
        if let Some(b) = blanked.get_mut(e.line.saturating_sub(1) as usize) {
            *b = true;
        } else {
            // Error past the last line: nothing left to blank.
            break;
        }
    }
    (errors, None)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LspRequest {
    ParseResolve { path: PathBuf, text: String },
    Complete { path: PathBuf, text: String, line: usize, col: usize },
    Definition { path: PathBuf, text: String, line: usize, col: usize },
    Hover { path: PathBuf, text: String, line: usize, col: usize },
}

#[derive(Default)]
struct Shared {
    /// Latest text per path, in first-submitted order.
    pending_parse: Vec<(PathBuf, String)>,
    pending_complete: Option<LspRequest>,
    pending_definition: Option<LspRequest>,
    pending_hover: Option<LspRequest>,
    diagnostics: HashMap<PathBuf, Vec<Diagnostic>>,
    completion: Option<CompletionResult>,
    definition: Option<DefinitionResult>,
    hover: Option<HoverResult>,
    work: bool,
    stop: bool,
}

struct Worker {
    root: PathBuf,
    extra_source_dirs: Vec<PathBuf>,
    db: Option<ScriptDB>,
}

pub struct LspService {
    pub game_id: String,
    pub root: PathBuf,
    pub extra_source_dirs: Vec<PathBuf>,
    shared: Arc<(Mutex<Shared>, Condvar)>,
    thread: Option<JoinHandle<()>>,
}

/// `<root>/Scripts/Source/User`, then `<root>/mods/*/Scripts/Source/User` (sorted), then existing extras;
/// an extra holding `User`/`Base` (FO4's `Data/Scripts/Source`) contributes those instead of itself.
pub fn discover_source_dirs(root: &Path, extra: &[PathBuf]) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    let mut push = |p: PathBuf| {
        if p.is_dir() && !dirs.contains(&p) {
            dirs.push(p);
        }
    };
    push(root.join("Scripts/Source/User"));
    let mut mods: Vec<PathBuf> = std::fs::read_dir(root.join("mods"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path().join("Scripts/Source/User"))
        .collect();
    mods.sort();
    mods.into_iter().for_each(&mut push);
    for dir in extra {
        let split: Vec<PathBuf> = ["User", "Base"].iter().map(|s| dir.join(s)).filter(|p| p.is_dir()).collect();
        if split.is_empty() {
            push(dir.clone());
        } else {
            split.into_iter().for_each(&mut push);
        }
    }
    dirs
}

impl LspService {
    /// Not started; call [`start`](Self::start).
    pub fn new(game_id: &str, extra_source_dirs: Vec<PathBuf>) -> Self {
        Self::with_root(game_id, mk_core::paths::AppPaths::discover().app_root().to_path_buf(), extra_source_dirs)
    }

    pub fn with_root(game_id: &str, root: PathBuf, extra_source_dirs: Vec<PathBuf>) -> Self {
        Self { game_id: game_id.into(), root, extra_source_dirs, shared: Arc::default(), thread: None }
    }

    pub fn start(&mut self) {
        if self.thread.is_some() {
            return;
        }
        self.shared.0.lock().unwrap().stop = false;
        let shared = self.shared.clone();
        let mut worker = Worker { root: self.root.clone(), extra_source_dirs: self.extra_source_dirs.clone(), db: None };
        self.thread = Some(
            std::thread::Builder::new().name("LspWorker".into()).spawn(move || worker.run(&shared)).expect("spawn LspWorker"),
        );
        log::info!("LspService started");
    }

    pub fn is_running(&self) -> bool {
        self.thread.as_ref().is_some_and(|t| !t.is_finished())
    }

    pub fn stop(&mut self) {
        {
            let (lock, cv) = &*self.shared;
            lock.lock().unwrap().stop = true;
            cv.notify_all();
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        log::info!("LspService stopped");
    }

    pub fn set_game(&mut self, game_id: &str) {
        let running = self.thread.is_some();
        self.stop();
        self.game_id = game_id.into();
        if running {
            self.start();
        }
    }

    /// A parse replaces any pending parse of the same path; completion, definition and hover keep only the latest.
    pub fn submit(&self, request: LspRequest) {
        let (lock, cv) = &*self.shared;
        let mut s = lock.lock().unwrap();
        match request {
            LspRequest::ParseResolve { path, text } => match s.pending_parse.iter_mut().find(|(p, _)| *p == path) {
                Some(slot) => slot.1 = text,
                None => s.pending_parse.push((path, text)),
            },
            r @ LspRequest::Complete { .. } => s.pending_complete = Some(r),
            r @ LspRequest::Definition { .. } => s.pending_definition = Some(r),
            r @ LspRequest::Hover { .. } => s.pending_hover = Some(r),
        }
        s.work = true;
        cv.notify_all();
    }

    pub fn request_parse(&self, path: PathBuf, text: String) {
        self.submit(LspRequest::ParseResolve { path, text });
    }

    pub fn pending_parse_text(&self, path: &Path) -> Option<String> {
        self.shared.0.lock().unwrap().pending_parse.iter().find(|(p, _)| p == path).map(|(_, t)| t.clone())
    }

    pub fn poll_diagnostics(&self) -> HashMap<PathBuf, Vec<Diagnostic>> {
        std::mem::take(&mut self.shared.0.lock().unwrap().diagnostics)
    }

    pub fn poll_completions(&self) -> Option<CompletionResult> {
        self.shared.0.lock().unwrap().completion.take()
    }

    pub fn poll_definition(&self) -> Option<DefinitionResult> {
        self.shared.0.lock().unwrap().definition.take()
    }

    pub fn poll_hover(&self) -> Option<HoverResult> {
        self.shared.0.lock().unwrap().hover.take()
    }
}

impl Drop for LspService {
    fn drop(&mut self) {
        if self.thread.is_some() {
            self.stop();
        }
    }
}

impl Worker {
    fn run(&mut self, shared: &(Mutex<Shared>, Condvar)) {
        self.ensure_db();
        let (lock, cv) = shared;
        loop {
            let (parses, complete, definition, hover) = {
                let mut s = cv.wait_while(lock.lock().unwrap(), |s| !s.work && !s.stop).unwrap();
                if s.stop {
                    return;
                }
                s.work = false;
                (std::mem::take(&mut s.pending_parse), s.pending_complete.take(), s.pending_definition.take(), s.pending_hover.take())
            };
            for (path, text) in parses {
                let diags = assemble_diagnostics(&text, self.db.as_ref());
                lock.lock().unwrap().diagnostics.insert(path, diags);
            }
            if let Some(LspRequest::Hover { path, text, line, col }) = hover {
                // Without source dirs, hover still answers for symbols declared in the buffer.
                let empty;
                let db = match &self.db {
                    Some(db) => db,
                    None => {
                        empty = ScriptDB::empty();
                        &empty
                    }
                };
                let (_, ast) = parse_error_recovery(&text, RECOVERY_MAX_ITERATIONS, RECOVERY_TIME_BUDGET);
                let markdown = papyrus_core::lsp::get_hover(&text, line, col, ast.as_ref(), db);
                lock.lock().unwrap().hover = Some(HoverResult { path, line, col, markdown });
            }
            let Some(db) = &self.db else { continue };
            if let Some(LspRequest::Complete { path, text, line, col }) = complete {
                let items = papyrus_core::lsp::get_completions(&text, line, col, db);
                lock.lock().unwrap().completion = Some(CompletionResult { path, items });
            }
            if let Some(LspRequest::Definition { text, line, col, .. }) = definition
                && let Some(def) = papyrus_core::lsp::get_definition(&text, line, col, db)
            {
                lock.lock().unwrap().definition = Some(def);
            }
        }
    }

    fn ensure_db(&mut self) {
        if self.db.is_none() {
            let dirs: Vec<String> =
                discover_source_dirs(&self.root, &self.extra_source_dirs).iter().map(|p| p.display().to_string()).collect();
            if !dirs.is_empty() {
                log::info!("LspService indexing {} script source dirs", dirs.len());
                self.db = Some(ScriptDB::new(&dirs));
            }
        }
    }
}

/// Parser errors (line/col 1-based in, 0-based out, `end_col = col + 10`) plus resolver diagnostics when source dirs are indexed.
pub fn assemble_diagnostics(text: &str, db: Option<&ScriptDB>) -> Vec<Diagnostic> {
    let (errors, ast) = parse_error_recovery(text, RECOVERY_MAX_ITERATIONS, RECOVERY_TIME_BUDGET);
    let mut diags: Vec<Diagnostic> = errors
        .into_iter()
        .map(|(line, col, message)| Diagnostic {
            line: line.saturating_sub(1) as usize,
            col: col.saturating_sub(1) as usize,
            end_line: line.saturating_sub(1) as usize,
            end_col: col as usize + 10,
            message,
            severity: Severity::Error,
        })
        .collect();
    if let (Some(ast), Some(db)) = (ast, db) {
        db.register_ast(&ast);
        diags.extend(resolver::resolve(&ast, db).into_iter().map(|d| Diagnostic {
            line: d.line.saturating_sub(1) as usize,
            col: d.col.saturating_sub(1) as usize,
            end_line: d.end_line.saturating_sub(1) as usize,
            end_col: d.end_col.saturating_sub(1) as usize,
            message: d.message,
            severity: if matches!(d.severity, DiagnosticSeverity::Error) { Severity::Error } else { Severity::Warning },
        }));
    }
    diags
}
