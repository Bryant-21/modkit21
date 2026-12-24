//! Open buffers, file watching and LSP coordination.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::SystemTime;

use dear_imgui_cte::{
    AutocompleteConfig, Palette, PaletteColor, Position, ScrollAlignment, Selection, SquiggleKind, SquiggleStyle, TextEditor,
};
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use toolkit_shell::workspace::{ExitVote, TextEditorFactory};

use crate::lsp_service::{Diagnostic, LspService, Severity};

/// Completion asks fewer characters than this never reach the LSP.
pub const MIN_PARTIAL: usize = 3;

/// Base game sources (`.../scripts/source/base/...`) open read-only.
pub fn is_base_game_path(path: &Path) -> bool {
    path.to_string_lossy().replace('\\', "/").to_lowercase().contains("/scripts/source/base/")
}

/// Lexical `os.path.normpath` stand-in: native separators, no `.` parts.
pub fn normalize(path: &Path) -> PathBuf {
    path.components().collect()
}

fn mtime(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

const fn rgba(rgb: u32, alpha: f32) -> u32 {
    let a = (alpha * 255.0) as u32;
    (a << 24) | ((rgb & 0xFF) << 16) | (rgb & 0xFF00) | ((rgb >> 16) & 0xFF)
}

const ERROR: u32 = 0xE67E80;
const WARNING: u32 = 0xE69875;

/// ClassName uses the `Preprocessor` slot, FunctionCall shares `String`.
fn papyrus_palette() -> Palette {
    let mut p = Palette::dark();
    for (slot, rgb, a) in [
        (PaletteColor::Text, 0xD3C6AA, 1.0),
        (PaletteColor::Keyword, 0xE67E80, 1.0),
        (PaletteColor::Declaration, 0x83C092, 1.0),
        (PaletteColor::Number, 0xD699B6, 1.0),
        (PaletteColor::String, 0xA7C080, 1.0),
        (PaletteColor::Punctuation, 0x859289, 1.0),
        (PaletteColor::Preprocessor, 0xDBBC7F, 1.0),
        (PaletteColor::Identifier, 0x7FBBB3, 1.0),
        (PaletteColor::KnownIdentifier, 0xE69875, 1.0),
        (PaletteColor::Comment, 0x859289, 1.0),
        (PaletteColor::Background, 0x232A2E, 1.0),
        (PaletteColor::Cursor, 0xD3C6AA, 1.0),
        (PaletteColor::Selection, 0x425047, 0.8),
        (PaletteColor::Whitespace, 0x475258, 0.45),
        (PaletteColor::MatchingBracketBackground, 0x83C092, 0.35),
        (PaletteColor::LineNumber, 0x7A8478, 1.0),
        (PaletteColor::CurrentLineNumber, 0xD3C6AA, 1.0),
        (PaletteColor::CurrentLineHighlight, 0x293236, 1.0),
        (PaletteColor::CurrentLineHighlightBorder, 0x293236, 1.0),
    ] {
        p.set(slot, rgba(rgb, a));
    }
    p
}

/// Runs `f` with tab-to-space conversion off: CTE also expands tabs in text set or inserted through the API.
pub fn keep_tabs<R>(editor: &mut TextEditor, f: impl FnOnce(&mut TextEditor) -> R) -> R {
    let spaces = editor.inserts_spaces_on_tabs();
    editor.set_insert_spaces_on_tabs(false);
    let result = f(editor);
    editor.set_insert_spaces_on_tabs(spaces);
    result
}

/// Recorded by the autocomplete callback; the tabs send it to the LSP after the frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletionAsk {
    pub term: String,
    pub line: usize,
    pub col: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExitAction {
    SaveAll,
    DiscardAll,
    Cancel,
}

pub struct EditorBuffer {
    pub path: PathBuf,
    pub editor: TextEditor,
    pub diagnostics: Vec<Diagnostic>,
    /// Set by the watcher; the tab offers Reload / Keep.
    pub external_changed: bool,
    /// The file had CRLF endings; CTE keeps `\n` only, so `text()` rejoins with `\r\n`.
    pub crlf: bool,
    /// The search term of the completion last sent to the LSP, for filtering its answer.
    pub completion_term: String,
    pub(crate) completion_ask: Rc<RefCell<Option<CompletionAsk>>>,
    saved_undo: usize,
    known_mtime: Option<SystemTime>,
}

impl EditorBuffer {
    fn new(path: PathBuf, text: &str, mut editor: TextEditor) -> anyhow::Result<Self> {
        editor.set_language(None);
        // SAFETY: the editor is alive; SetLanguage only stores the pointer (no imgui call), and the
        // language is a static that lives in the same C++ library.
        unsafe { dear_imgui_cte_sys::TextEditor_SetLanguage(editor.as_raw(), dear_imgui_cte_sys::Language_Papyrus()) };
        editor.set_palette(&papyrus_palette())?;
        editor.set_tab_size(4)?;
        editor.set_insert_spaces_on_tabs(true);
        editor.set_auto_indent_enabled(true);
        editor.set_show_matching_brackets(true);
        editor.set_show_whitespaces(true);
        // A queued input burst can leave an extra ')' (see app_swf_editor's CodeEditors).
        editor.set_complete_paired_glyphs(false);
        editor.set_read_only(is_base_game_path(&path));
        let completion_ask = Rc::new(RefCell::new(None));
        let sink = Rc::clone(&completion_ask);
        editor.set_autocomplete(&AutocompleteConfig::new(), move |req| {
            let term = req.search_term().unwrap_or_default().to_string();
            if term.chars().count() < MIN_PARTIAL {
                let _ = req.clear_suggestions();
                return;
            }
            let Ok(range) = req.range() else { return };
            let _ = req.set_promised(true);
            *sink.borrow_mut() = Some(CompletionAsk { term, line: range.end.line, col: range.end.column });
        })?;
        let mut buf = Self {
            path,
            editor,
            diagnostics: Vec::new(),
            external_changed: false,
            crlf: false,
            completion_term: String::new(),
            completion_ask,
            saved_undo: 0,
            known_mtime: None,
        };
        buf.set_text(text)?;
        Ok(buf)
    }

    pub fn text(&self) -> String {
        let text = self.editor.text().unwrap_or_default();
        if self.crlf { text.replace('\n', "\r\n") } else { text }
    }

    /// Replaces the document (no undo), keeping its tabs, and marks it saved.
    pub fn set_text(&mut self, text: &str) -> anyhow::Result<()> {
        self.crlf = text.contains("\r\n");
        keep_tabs(&mut self.editor, |e| e.set_text(&text.replace("\r\n", "\n")))?;
        self.mark_saved();
        Ok(())
    }

    pub fn read_only(&self) -> bool {
        self.editor.is_read_only()
    }

    pub fn is_dirty(&self) -> bool {
        self.editor.undo_index() != self.saved_undo
    }

    pub fn mark_saved(&mut self) {
        self.saved_undo = self.editor.undo_index();
    }

    pub fn take_completion_ask(&mut self) -> Option<CompletionAsk> {
        let ask = self.completion_ask.borrow_mut().take()?;
        self.completion_term = ask.term.clone();
        Some(ask)
    }

    /// Caret to the start of `line` (0-based, clamped), scrolled to the middle.
    pub fn goto_line(&mut self, line: usize) {
        let line = line.min(self.editor.line_count().saturating_sub(1));
        let _ = self.editor.set_cursor(Position::new(line, 0));
        let _ = self.editor.scroll_to_line(line, ScrollAlignment::Middle);
    }

    pub fn set_diagnostics(&mut self, diagnostics: Vec<Diagnostic>) {
        self.editor.clear_markers();
        self.editor.clear_squiggles();
        let lines = self.editor.line_count();
        for d in diagnostics.iter().filter(|d| d.line < lines) {
            let (rgb, kind) = match d.severity {
                Severity::Error => (ERROR, 0),
                Severity::Warning => (WARNING, 1),
            };
            let _ = self.editor.add_marker(d.line, rgba(rgb, 1.0), rgba(rgb, 0.12), &d.message, &d.message);
            let len = |line: usize| self.editor.line_text(line).map(|t| t.chars().count()).unwrap_or(0);
            let end_line = d.end_line.min(lines - 1);
            let mut range =
                Selection::new(Position::new(d.line, d.col.min(len(d.line))), Position::new(end_line, d.end_col.min(len(end_line))));
            if !range.is_ordered() || range.is_empty() {
                // No usable column range: underline the whole line.
                range = Selection::new(Position::new(d.line, 0), Position::new(d.line, len(d.line)));
            }
            if !range.is_empty() {
                let _ = self.editor.add_squiggle(range, SquiggleKind::new(kind), rgba(rgb, 1.0), &d.message, SquiggleStyle::Wave);
            }
        }
        self.diagnostics = diagnostics;
    }
}

pub struct PapyrusEditorApp {
    pub open_files: Vec<EditorBuffer>,
    pub active_path: Option<PathBuf>,
    pub lsp: LspService,
    /// From `Workspace::attach_text_editors`; without it files cannot open.
    pub editor_factory: Option<TextEditorFactory>,
    watchers: HashMap<PathBuf, RecommendedWatcher>,
    events_tx: Sender<notify::Result<notify::Event>>,
    events: Receiver<notify::Result<notify::Event>>,
}

impl Default for PapyrusEditorApp {
    fn default() -> Self {
        Self::new(LspService::new("fo4", Vec::new()))
    }
}

impl PapyrusEditorApp {
    pub fn new(lsp: LspService) -> Self {
        let (events_tx, events) = channel();
        Self { open_files: Vec::new(), active_path: None, lsp, editor_factory: None, watchers: HashMap::new(), events_tx, events }
    }

    pub fn buffer(&self, path: &Path) -> Option<&EditorBuffer> {
        let path = normalize(path);
        self.open_files.iter().find(|b| b.path == path)
    }

    pub fn buffer_mut(&mut self, path: &Path) -> Option<&mut EditorBuffer> {
        let path = normalize(path);
        self.open_files.iter_mut().find(|b| b.path == path)
    }

    pub fn active(&self) -> Option<&EditorBuffer> {
        self.buffer(self.active_path.as_deref()?)
    }

    pub fn active_mut(&mut self) -> Option<&mut EditorBuffer> {
        let path = self.active_path.clone()?;
        self.buffer_mut(&path)
    }

    /// Loads a `.psc` (or focuses it when already open) and submits its first parse.
    pub fn open_file(&mut self, path: &Path) -> anyhow::Result<()> {
        let path = normalize(path);
        if self.buffer(&path).is_some() {
            self.active_path = Some(path);
            return Ok(());
        }
        let make = self.editor_factory.as_ref().ok_or_else(|| anyhow::anyhow!("no text editor available to open {}", path.display()))?;
        let bytes = std::fs::read(&path).map_err(|e| anyhow::anyhow!("cannot open {}: {e}", path.display()))?;
        let text = String::from_utf8_lossy(&bytes).into_owned();
        let mut buf = EditorBuffer::new(path.clone(), &text, make()?)?;
        buf.known_mtime = mtime(&path);
        self.open_files.push(buf);
        self.active_path = Some(path.clone());
        if let Some(parent) = path.parent() {
            self.ensure_watcher(parent);
        }
        self.lsp.request_parse(path.clone(), text);
        log::info!("opened {}", path.display());
        Ok(())
    }

    pub fn close_file(&mut self, path: &Path) {
        let path = normalize(path);
        let Some(i) = self.open_files.iter().position(|b| b.path == path) else { return };
        self.open_files.remove(i);
        if self.active_path.as_ref() == Some(&path) {
            self.active_path = self.open_files.first().map(|b| b.path.clone());
        }
        if let Some(parent) = path.parent()
            && !self.open_files.iter().any(|b| b.path.parent() == Some(parent))
        {
            self.watchers.remove(parent);
        }
    }

    pub fn save_file(&mut self, path: &Path) -> anyhow::Result<()> {
        let Some(buf) = self.buffer_mut(path) else { return Ok(()) };
        let text = buf.text();
        std::fs::write(&buf.path, &text).map_err(|e| anyhow::anyhow!("cannot save {}: {e}", buf.path.display()))?;
        buf.mark_saved();
        buf.external_changed = false;
        buf.known_mtime = mtime(&buf.path);
        let path = buf.path.clone();
        log::info!("saved {}", path.display());
        self.lsp.request_parse(path, text);
        Ok(())
    }

    /// Buffers a quit would lose: edited and writable.
    pub fn dirty_paths(&self) -> Vec<PathBuf> {
        self.open_files.iter().filter(|b| b.is_dirty() && !b.read_only()).map(|b| b.path.clone()).collect()
    }

    /// Changes with every edit or save, so an earlier quit approval stops covering the buffers.
    pub fn exit_state_hash(&self) -> u64 {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut hasher = DefaultHasher::new();
        for b in self.open_files.iter().filter(|b| b.is_dirty() && !b.read_only()) {
            (&b.path, b.editor.undo_index()).hash(&mut hasher);
        }
        hasher.finish()
    }

    /// One frame of the quit decision; a failed save keeps the guard up and returns the error.
    pub fn exit_step(&mut self, action: Option<ExitAction>) -> (ExitVote, Option<String>) {
        let dirty = self.dirty_paths();
        if dirty.is_empty() {
            return (ExitVote::Ready, None);
        }
        match action {
            Some(ExitAction::Cancel) => (ExitVote::Cancel, None),
            Some(ExitAction::DiscardAll) => (ExitVote::Ready, None),
            Some(ExitAction::SaveAll) => {
                for path in dirty {
                    if let Err(e) = self.save_file(&path) {
                        return (ExitVote::Waiting, Some(e.to_string()));
                    }
                }
                (ExitVote::Ready, None)
            }
            None => (ExitVote::Waiting, None),
        }
    }

    pub fn save_active(&mut self) -> anyhow::Result<()> {
        match self.active_path.clone() {
            Some(p) => self.save_file(&p),
            None => Ok(()),
        }
    }

    pub fn reload(&mut self, path: &Path) -> anyhow::Result<()> {
        let Some(buf) = self.buffer_mut(path) else { return Ok(()) };
        let text = String::from_utf8_lossy(&std::fs::read(&buf.path)?).into_owned();
        buf.set_text(&text)?;
        buf.external_changed = false;
        buf.known_mtime = mtime(&buf.path);
        Ok(())
    }

    pub fn update(&mut self) {
        while let Ok(event) = self.events.try_recv() {
            let Ok(event) = event else { continue };
            if !matches!(event.kind, EventKind::Modify(_) | EventKind::Create(_)) {
                continue;
            }
            for p in &event.paths {
                self.on_modified(&normalize(p));
            }
        }
        for (path, diags) in self.lsp.poll_diagnostics() {
            if let Some(buf) = self.buffer_mut(&path) {
                buf.set_diagnostics(diags);
            }
        }
        if let Some(def) = self.lsp.poll_definition() {
            let target = if def.path.is_empty() {
                self.active_path.clone()
            } else {
                let p = PathBuf::from(&def.path);
                if let Err(e) = self.open_file(&p) {
                    log::warn!("{e}");
                }
                Some(normalize(&p))
            };
            if let Some(buf) = target.and_then(|t| self.buffer_mut(&t)) {
                buf.goto_line(def.line);
            }
        }
    }

    fn on_modified(&mut self, path: &Path) {
        let Some(buf) = self.buffer_mut(path) else { return };
        let Some(now) = mtime(path) else { return };
        // Our own saves and duplicate events leave the mtime unchanged.
        if buf.known_mtime.is_some_and(|known| now <= known) {
            return;
        }
        buf.known_mtime = Some(now);
        buf.external_changed = true;
        log::debug!("external change: {}", path.display());
    }

    fn ensure_watcher(&mut self, parent: &Path) {
        if self.watchers.contains_key(parent) {
            return;
        }
        let tx = self.events_tx.clone();
        let made = notify::recommended_watcher(move |ev| {
            let _ = tx.send(ev);
        })
        .and_then(|mut w| w.watch(parent, RecursiveMode::NonRecursive).map(|_| w));
        match made {
            Ok(w) => {
                self.watchers.insert(parent.to_path_buf(), w);
            }
            Err(e) => log::warn!("cannot watch {}: {e}", parent.display()),
        }
    }

    pub fn watched_dirs(&self) -> Vec<PathBuf> {
        self.watchers.keys().cloned().collect()
    }

    pub fn cleanup(&mut self) {
        self.watchers.clear();
    }
}
