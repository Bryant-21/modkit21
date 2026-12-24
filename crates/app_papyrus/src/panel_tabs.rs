//! Tabbed editors: one ColorTextEdit editor per buffer, plus a close queue with a save prompt.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use dear_imgui_cte::{CteUiExt, Position, Selection, TextEditor};
use ui_kit::dear_app::imgui::{FocusedFlags, Key, MouseButton, TabBarFlags, TabItemFlags, Ui, WindowFlags, WindowHoveredFlags};

use ui_kit::widgets::{scaled, semantic_color};

use crate::editor_app::{PapyrusEditorApp, keep_tabs};
use crate::formatter::format_source;
use crate::lsp_service::{CompletionItem, LspRequest, Severity};

const DEBOUNCE: Duration = Duration::from_millis(300);
const GOTO_POPUP: &str = "##papyrus_goto";
const HOVER_DELAY: Duration = Duration::from_millis(400);

/// `(path, line, word start column)`: one hover request per word.
pub type HoverKey = (PathBuf, usize, usize);

struct HoverWait {
    key: HoverKey,
    since: Instant,
    sent: bool,
}

/// Start column of the identifier covering `col`, or `None` off a word or on a number.
pub fn hover_word_start(line: &str, col: usize) -> Option<usize> {
    let chars: Vec<char> = line.chars().collect();
    let is_word = |c: &char| c.is_alphanumeric() || *c == '_';
    if !chars.get(col).is_some_and(is_word) {
        return None;
    }
    let start = chars[..col].iter().rposition(|c| !is_word(c)).map_or(0, |i| i + 1);
    (!chars[start].is_numeric()).then_some(start)
}

pub fn filter_suggestions<'a>(items: &'a [CompletionItem], partial: &str) -> Vec<&'a CompletionItem> {
    let p = partial.to_lowercase();
    items.iter().filter(|i| i.label.to_lowercase().starts_with(&p)).take(20).collect()
}

fn line_len(editor: &TextEditor, line: usize) -> usize {
    editor.line_text(line).map(|t| t.chars().count()).unwrap_or(0)
}

/// Copies the current cursor's lines below themselves, as one undo step.
pub fn duplicate_lines(editor: &mut TextEditor) {
    let sel = editor.current_cursor_selection();
    let (first, last) = (sel.start.line.min(sel.end.line), sel.start.line.max(sel.end.line));
    let lines: Vec<String> = (first..=last).map(|l| editor.line_text(l).unwrap_or_default()).collect();
    let end = Position::new(last, line_len(editor, last));
    let copy = format!("\n{}", lines.join("\n"));
    let _ = keep_tabs(editor, |e| e.replace_section(Selection::new(end, end), &copy));
}

/// Re-indents the document in place (undoable). Returns whether anything changed.
pub fn format_buffer(editor: &mut TextEditor) -> bool {
    let text = editor.text().unwrap_or_default();
    let formatted = format_source(&text);
    if formatted == text {
        return false;
    }
    let last = editor.line_count().saturating_sub(1);
    let all = Selection::new(Position::new(0, 0), Position::new(last, line_len(editor, last)));
    editor.replace_section(all, &formatted).is_ok()
}

pub fn submit_completion(app: &mut PapyrusEditorApp, path: &Path) {
    let Some(buf) = app.buffer_mut(path) else { return };
    let Some(ask) = buf.take_completion_ask() else { return };
    let request = LspRequest::Complete { path: buf.path.clone(), text: buf.editor.text().unwrap_or_default(), line: ask.line, col: ask.col };
    app.lsp.submit(request);
}

pub struct EditorTabs {
    pub font_scale: f32,
    pub extra_line_spacing: f32,
    last_keystroke: HashMap<PathBuf, Instant>,
    last_drawn_active: Option<PathBuf>,
    close_queue: Vec<PathBuf>,
    confirm_path: Option<PathBuf>,
    open_confirm_popup: bool,
    open_goto_popup: bool,
    goto_input: String,
    save_error: Option<String>,
    pub hover_delay: Duration,
    /// Hover markdown by word; `None` = the LSP found nothing. A buffer's entries drop when it is edited.
    pub hover_cache: HashMap<HoverKey, Option<String>>,
    hover: Option<HoverWait>,
    /// Mouse position at the last edit or scroll; hover stays hidden until the mouse moves.
    hover_suppressed_at: Option<[f32; 2]>,
}

impl Default for EditorTabs {
    fn default() -> Self {
        Self {
            font_scale: 1.0,
            extra_line_spacing: 0.0,
            last_keystroke: HashMap::new(),
            last_drawn_active: None,
            close_queue: Vec::new(),
            confirm_path: None,
            open_confirm_popup: false,
            open_goto_popup: false,
            goto_input: String::new(),
            save_error: None,
            hover_delay: HOVER_DELAY,
            hover_cache: HashMap::new(),
            hover: None,
            hover_suppressed_at: None,
        }
    }
}

impl EditorTabs {
    pub fn draw(&mut self, ui: &Ui, app: &mut PapyrusEditorApp) {
        if !app.open_files.is_empty() {
            app.update();
            self.submit_debounced_parses(app, Instant::now());
            self.take_completions(app);
            self.take_hover(app);
            self.process_close_queue(app);
            self.draw_tabs(ui, app);
        }
        self.draw_goto(ui, app);
        self.draw_save_confirm(ui, app);
    }

    pub fn submit_debounced_parses(&mut self, app: &PapyrusEditorApp, now: Instant) {
        let due: Vec<PathBuf> =
            self.last_keystroke.iter().filter(|(_, t)| now.saturating_duration_since(**t) >= DEBOUNCE).map(|(p, _)| p.clone()).collect();
        for path in due {
            self.last_keystroke.remove(&path);
            if let Some(buf) = app.buffer(&path) {
                app.lsp.request_parse(path, buf.text());
            }
        }
    }

    pub fn take_completions(&mut self, app: &mut PapyrusEditorApp) {
        let Some(result) = app.lsp.poll_completions() else { return };
        let Some(buf) = app.buffer_mut(&result.path) else { return };
        let labels: Vec<&str> = filter_suggestions(&result.items, &buf.completion_term).into_iter().map(|i| i.label.as_str()).collect();
        if let Err(e) = buf.editor.set_autocomplete_suggestions(labels) {
            log::warn!("completion: {e}");
        }
    }

    /// Caches the answer to the hover still being waited on; answers for words the mouse left are dropped.
    pub fn take_hover(&mut self, app: &PapyrusEditorApp) {
        let Some(result) = app.lsp.poll_hover() else { return };
        let key = (result.path, result.line, result.col);
        if self.hover.as_ref().is_some_and(|h| h.key == key) {
            self.hover_cache.insert(key, result.markdown);
        }
    }

    /// Tracks the word under the mouse; after `hover_delay` shows its cached hover or returns the key to request.
    fn update_hover(&mut self, ui: &Ui, editor: &TextEditor, path: &Path, edited: bool) -> Option<HoverKey> {
        let mouse = ui.io().mouse_pos();
        if edited {
            self.hover_cache.retain(|k, _| k.0 != path);
        }
        if edited || ui.io().mouse_wheel() != 0.0 {
            self.hover_suppressed_at = Some(mouse);
        } else if self.hover_suppressed_at.is_some_and(|m| m != mouse) {
            self.hover_suppressed_at = None;
        }
        let key = if self.hover_suppressed_at.is_none() { hovered_word(ui, editor, path) } else { None };
        let Some(key) = key else {
            self.hover = None;
            return None;
        };
        if self.hover.as_ref().is_none_or(|h| h.key != key) {
            self.hover = Some(HoverWait { key, since: Instant::now(), sent: false });
        }
        let wait = self.hover.as_mut()?;
        if wait.since.elapsed() < self.hover_delay {
            return None;
        }
        match self.hover_cache.get(&wait.key) {
            Some(Some(markdown)) => draw_hover_tooltip(ui, markdown),
            Some(None) => {}
            None if !wait.sent => {
                wait.sent = true;
                return Some(wait.key.clone());
            }
            None => {}
        }
        None
    }

    pub fn open_goto(&mut self) {
        self.open_goto_popup = true;
    }

    pub fn queue_close(&mut self, app: &PapyrusEditorApp, paths: &[PathBuf]) {
        for p in paths {
            if !self.close_queue.contains(p) && app.buffer(p).is_some() {
                self.close_queue.push(p.clone());
            }
        }
    }

    /// Closes queued tabs until a dirty, editable one needs the save prompt.
    pub fn process_close_queue(&mut self, app: &mut PapyrusEditorApp) {
        if self.confirm_path.is_some() {
            return;
        }
        while !self.close_queue.is_empty() {
            let path = self.close_queue.remove(0);
            let Some(buf) = app.buffer(&path) else { continue };
            if buf.is_dirty() && !buf.read_only() {
                self.confirm_path = Some(path);
                self.open_confirm_popup = true;
                return;
            }
            self.close_tab(app, &path);
        }
    }

    fn close_tab(&mut self, app: &mut PapyrusEditorApp, path: &Path) {
        self.hover_cache.retain(|k, _| k.0 != path);
        app.close_file(path);
    }

    pub fn pending_confirm(&self) -> Option<&Path> {
        self.confirm_path.as_deref()
    }

    /// Answers the save prompt: `Some(true)` save+close, `Some(false)` close, `None` cancel (drops the queue).
    pub fn answer_confirm(&mut self, app: &mut PapyrusEditorApp, save: Option<bool>) {
        let Some(path) = self.confirm_path.take() else { return };
        match save {
            Some(save) => {
                if save && let Err(e) = app.save_file(&path) {
                    log::error!("{e}");
                    self.save_error = Some(e.to_string());
                    self.confirm_path = Some(path);
                    self.open_confirm_popup = true;
                    return;
                }
                self.save_error = None;
                self.close_tab(app, &path);
            }
            None => {
                self.save_error = None;
                self.close_queue.clear();
            }
        }
    }

    fn draw_tabs(&mut self, ui: &Ui, app: &mut PapyrusEditorApp) {
        let need_select = app.active_path != self.last_drawn_active;
        let Some(_bar) = ui.tab_bar_with_flags("##papyrus_tabs", TabBarFlags::REORDERABLE | TabBarFlags::AUTO_SELECT_NEW_TABS) else {
            return;
        };
        let paths: Vec<PathBuf> = app.open_files.iter().map(|b| b.path.clone()).collect();
        for (idx, path) in paths.iter().enumerate() {
            let Some(buf) = app.buffer(path) else { continue };
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            let label = format!("{name}{}##{}", if buf.is_dirty() { " \u{25cf}" } else { "" }, path.display());
            let flags = if need_select && app.active_path.as_ref() == Some(path) { TabItemFlags::SET_SELECTED } else { TabItemFlags::NONE };
            let mut still_open = true;
            let tab = ui.tab_item_with_flags(&label, Some(&mut still_open), flags);
            if let Some(_menu) = ui.begin_popup_context_item_with_label(Some(&format!("##tabctx_{}", path.display()))) {
                if ui.menu_item_enabled_selected("Close", None::<&str>, false, true) {
                    self.queue_close(app, std::slice::from_ref(path));
                }
                if ui.menu_item_enabled_selected("Close All to Left", None::<&str>, false, idx > 0) {
                    self.queue_close(app, &paths[..idx]);
                }
                if ui.menu_item_enabled_selected("Close All to Right", None::<&str>, false, idx + 1 < paths.len()) {
                    self.queue_close(app, &paths[idx + 1..]);
                }
                ui.separator();
                if ui.menu_item_enabled_selected("Close All", None::<&str>, false, true) {
                    self.queue_close(app, &paths);
                }
            }
            if let Some(_tab) = tab {
                if app.active_path.as_ref() != Some(path) {
                    app.active_path = Some(path.clone());
                }
                self.draw_buffer(ui, app, path);
            }
            if !still_open {
                self.queue_close(app, std::slice::from_ref(path));
            }
        }
        self.last_drawn_active = app.active_path.clone();
    }

    fn draw_buffer(&mut self, ui: &Ui, app: &mut PapyrusEditorApp, path: &Path) {
        let Some(i) = app.open_files.iter().position(|b| b.path == path) else { return };
        let mut reload = false;
        {
            let buf = &mut app.open_files[i];
            if buf.read_only() {
                ui.text_colored(semantic_color(ui, "accent"), "Base game file \u{2014} read only");
                ui.separator();
            }
            if buf.external_changed {
                ui.text_colored(semantic_color(ui, "warning"), "File changed on disk \u{2014}");
                ui.same_line();
                reload = ui.small_button("Reload");
                ui.same_line();
                if ui.small_button("Keep") {
                    buf.external_changed = false;
                }
                ui.separator();
            }
            let errors = buf.diagnostics.iter().filter(|d| d.severity == Severity::Error).count();
            let warnings = buf.diagnostics.len() - errors;
            if errors + warnings > 0 {
                ui.text_colored(semantic_color(ui, "error"), format!("  {errors} error(s)  {warnings} warning(s)"));
            }
            if ui.small_button("Find / Replace") {
                buf.editor.open_find_replace();
            }
            ui.set_item_tooltip("Find / Replace  (Ctrl+F, Ctrl+H)");
            ui.same_line();
            if ui.small_button("Go to Line") {
                self.open_goto_popup = true;
            }
            ui.set_item_tooltip("Go to Line  (Ctrl+G)");
            ui.separator();
        }
        if reload && let Err(e) = app.reload(path) {
            log::error!("reload failed: {e}");
        }

        let mono = ui_kit::fonts::ui_fonts().map(|f| f.mono);
        let buf = &mut app.open_files[i];
        let changed = {
            let _font = ui.push_font_with_size(mono, ui.current_font_size() * self.font_scale);
            let spacing = 1.0 + self.extra_line_spacing / ui.current_font_size().max(1.0);
            if (buf.editor.line_spacing() - spacing).abs() > 1e-3 {
                let _ = buf.editor.set_line_spacing(spacing);
            }
            let avail = ui.content_region_avail();
            ui.text_editor(&mut buf.editor, format!("##editor_{}", path.display())).size(avail).build().unwrap_or_else(|e| {
                log::warn!("Papyrus editor {}: {e}", path.display());
                false
            })
        };
        if changed {
            self.last_keystroke.insert(path.to_path_buf(), Instant::now());
        }
        let hover = self.update_hover(ui, &buf.editor, path, changed);
        let definition = definition_click(ui, &mut buf.editor);
        if ui.is_window_focused_with_flags(FocusedFlags::CHILD_WINDOWS) {
            let io = ui.io();
            let (ctrl, shift, alt) = (io.key_ctrl(), io.key_shift(), io.key_alt());
            if !buf.read_only() && ctrl && shift && !alt && ui.is_key_pressed(Key::F) && format_buffer(&mut buf.editor) {
                self.last_keystroke.insert(path.to_path_buf(), Instant::now());
            }
            if !buf.read_only() && alt && shift && !ctrl && ui.is_key_pressed(Key::DownArrow) {
                duplicate_lines(&mut buf.editor);
                self.last_keystroke.insert(path.to_path_buf(), Instant::now());
            }
            if ctrl && !shift && !alt && ui.is_key_pressed(Key::H) {
                buf.editor.open_find_replace();
            }
            if ctrl && !shift && !alt && ui.is_key_pressed(Key::G) {
                self.open_goto_popup = true;
            }
        }
        if let Some(pos) = definition {
            let text = buf.editor.text().unwrap_or_default();
            app.lsp.submit(LspRequest::Definition { path: path.to_path_buf(), text, line: pos.line, col: pos.column });
        }
        if let Some((path, line, col)) = hover {
            let text = app.open_files[i].editor.text().unwrap_or_default();
            app.lsp.submit(LspRequest::Hover { path, text, line, col });
        }
        submit_completion(app, path);
    }

    fn draw_goto(&mut self, ui: &Ui, app: &mut PapyrusEditorApp) {
        if std::mem::take(&mut self.open_goto_popup) && app.active().is_some() {
            self.goto_input.clear();
            ui.open_popup(GOTO_POPUP);
        }
        let Some(_popup) = ui.begin_popup(GOTO_POPUP) else { return };
        let lines = app.active().map_or(0, |b| b.editor.line_count());
        if ui.is_window_appearing() {
            ui.set_keyboard_focus_here();
        }
        let entered = ui.input_text("##goto_line", &mut self.goto_input).hint(format!("Go to line (1-{lines})")).enter_returns_true(true).build();
        if entered {
            if let (Ok(line), Some(buf)) = (self.goto_input.trim().parse::<usize>(), app.active_mut()) {
                buf.goto_line(line.saturating_sub(1));
                buf.editor.focus();
            }
            ui.close_current_popup();
        }
    }

    fn draw_save_confirm(&mut self, ui: &Ui, app: &mut PapyrusEditorApp) {
        if std::mem::take(&mut self.open_confirm_popup) {
            ui.open_popup("##save_confirm");
        }
        let flags = WindowFlags::NO_TITLE_BAR | WindowFlags::ALWAYS_AUTO_RESIZE;
        let Some(_modal) = ui.begin_modal_popup_config("##save_confirm").flags(flags).begin() else { return };
        let name = self.confirm_path.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        ui.text(format!("Save changes to {name}?"));
        if let Some(err) = &self.save_error {
            ui.text_colored(semantic_color(ui, "error"), err);
        }
        ui.spacing();
        let w = ((scaled(ui, 460.0) - 2.0 * ui.clone_style().item_spacing()[0]) / 3.0).max(scaled(ui, 80.0));
        let mut answer = None;
        if ui.button_with_size("Save", [w, 0.0]) {
            answer = Some(Some(true));
        }
        ui.same_line();
        if ui.button_with_size("Don't Save", [w, 0.0]) {
            answer = Some(Some(false));
        }
        ui.same_line();
        if ui.button_with_size("Cancel", [w, 0.0]) {
            answer = Some(None);
        }
        if let Some(a) = answer {
            self.answer_confirm(app, a);
            ui.close_current_popup();
        }
    }
}

/// Ctrl+click on a word: collapses the cursor CTE added for the click and returns where to look up the definition.
fn definition_click(ui: &Ui, editor: &mut TextEditor) -> Option<Position> {
    if !(ui.io().key_ctrl() && ui.is_mouse_clicked(MouseButton::Left)) {
        return None;
    }
    let mouse = ui.io().mouse_pos();
    if !editor.is_mouse_over_glyph(mouse).unwrap_or(false) {
        return None;
    }
    let word = editor.word_at_mouse(mouse).unwrap_or_default();
    if !word.starts_with(|c: char| c.is_alphabetic() || c == '_') {
        return None;
    }
    let pos = editor.position_at_mouse(mouse).ok()?;
    let _ = editor.set_cursor(pos);
    Some(pos)
}

fn hovered_word(ui: &Ui, editor: &TextEditor, path: &Path) -> Option<HoverKey> {
    if !ui.is_window_hovered_with_flags(WindowHoveredFlags::CHILD_WINDOWS) {
        return None;
    }
    let mouse = ui.io().mouse_pos();
    if !editor.is_mouse_over_glyph(mouse).unwrap_or(false) {
        return None;
    }
    let pos = editor.position_at_mouse(mouse).ok()?;
    let start = hover_word_start(&editor.line_text(pos.line).ok()?, pos.column)?;
    Some((path.to_path_buf(), pos.line, start))
}

/// Minimal markdown: ``` fences in the mono font, everything else wrapped text.
fn draw_hover_tooltip(ui: &Ui, markdown: &str) {
    let mono = ui_kit::fonts::ui_fonts().map(|f| f.mono);
    ui.tooltip(|| {
        let _wrap = ui.push_text_wrap_pos(ui.current_font_size() * 40.0);
        for (i, part) in markdown.split("```").enumerate() {
            if i % 2 == 1 {
                let code = part.split_once('\n').map_or(part, |(_lang, code)| code);
                let _font = ui.push_font_with_size(mono, ui.current_font_size());
                ui.text(code.trim_end());
            } else if !part.trim().is_empty() {
                ui.text_wrapped(part.trim());
            }
        }
    });
}
