//! Headless imgui context for the ColorTextEdit buffers: one context at a time per test binary
//! (imgui's current context is process-global).

#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use app_papyrus::editor_app::{PapyrusEditorApp, normalize};
use app_papyrus::lsp_service::LspService;
use toolkit_shell::workspace::text_editor_factory;
use ui_kit::dear_app::imgui::{Condition, Context, Ui};

static ONE_CONTEXT: Mutex<()> = Mutex::new(());

/// Fields drop in order: the context goes before the lock.
pub struct Headless {
    pub ctx: Context,
    _serial: MutexGuard<'static, ()>,
}

pub fn headless() -> Headless {
    let serial = ONE_CONTEXT.lock().unwrap_or_else(|e| e.into_inner());
    let mut ctx = Context::create();
    ctx.set_ini_filename(None::<PathBuf>).unwrap();
    ui_kit::fonts::install(&mut ctx);
    ctx.font_atlas().try_claim_legacy_renderer().expect("legacy font atlas").build();
    ctx.io_mut().set_display_size([1200.0, 800.0]);
    ctx.io_mut().set_delta_time(1.0 / 60.0);
    Headless { ctx, _serial: serial }
}

impl Headless {
    /// Declare the app after the `Headless` so it drops first.
    pub fn app(&self) -> PapyrusEditorApp {
        let mut app = PapyrusEditorApp::new(LspService::with_root("fo4", "/nonexistent".into(), vec![]));
        app.editor_factory = Some(text_editor_factory(&self.ctx));
        app
    }

    pub fn frame(&mut self, draw: impl FnOnce(&Ui)) {
        let ui = self.ctx.frame();
        draw(ui);
        let _ = self.ctx.render_legacy();
    }

    pub fn window_frame(&mut self, label: &str, draw: impl FnOnce(&Ui)) {
        self.frame(|ui| {
            ui.window(label).position([0.0, 0.0], Condition::Always).size([900.0, 600.0], Condition::Always).build(|| draw(ui));
        });
    }
}

pub fn open_files(app: &mut PapyrusEditorApp, files: &[(&str, &str)]) -> (tempfile::TempDir, Vec<PathBuf>) {
    let dir = tempfile::tempdir().unwrap();
    let mut paths = Vec::new();
    for (name, text) in files {
        let p = dir.path().join(name);
        std::fs::write(&p, text).unwrap();
        app.open_file(&p).unwrap();
        paths.push(normalize(&p));
    }
    (dir, paths)
}

/// Goes through the editor, so the edit is undoable.
pub fn insert(app: &mut PapyrusEditorApp, path: &Path, line: usize, col: usize, text: &str) {
    use dear_imgui_cte::{Position, Selection};
    let at = Position::new(line, col);
    app.buffer_mut(path).unwrap().editor.replace_section(Selection::new(at, at), text).unwrap();
}
