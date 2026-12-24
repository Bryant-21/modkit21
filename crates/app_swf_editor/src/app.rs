use std::path::PathBuf;

use ui_kit::dear_app::imgui::{Key, Ui};

use crate::canvas::Canvas;
use crate::commands::{JobValue, PendingAction, Preview, default_save_dialog, find_ruffle};
use crate::core::Core;
use crate::document::RevisionJob;
use crate::ops::BoolOp;
use crate::panels::Panels;
use crate::textures::TextureSlots;
use crate::tools::{ToolId, Tools};

pub struct SwfEditorApp {
    pub core: Core,
    pub tools: Tools,
    pub active_tool: ToolId,
    pub canvas: Canvas,
    pub jobs: RevisionJob<JobValue>,
    pub(crate) pending: Option<PendingAction>,
    pub(crate) pending_for_exit: bool,
    pub(crate) exit_cancelled: bool,
    pub(crate) exit_ready: bool,
    pub(crate) exit_ready_state: Option<String>,
    pub(crate) preview: Option<Preview>,
    pub preview_player: String,
    /// Save As chooser; tests swap it for a fixed answer.
    pub save_dialog: Box<dyn FnMut() -> Option<PathBuf>>,
    /// Bumped whenever the document object is replaced (exit-confirmation identity).
    pub(crate) generation: u64,
    pub trace_threshold: u8,
    pub panels: Panels,
    pub textures: TextureSlots,
    pub extracted_dir: Option<PathBuf>,
    /// Taken out while the Library panel draws so it can act on the app.
    pub library: Option<crate::panels::library::LibraryPanel>,
}

impl Default for SwfEditorApp {
    fn default() -> Self {
        Self {
            core: Core::default(),
            tools: Tools::new(),
            active_tool: ToolId::Select,
            canvas: Canvas::default(),
            jobs: RevisionJob::default(),
            pending: None,
            pending_for_exit: false,
            exit_cancelled: false,
            exit_ready: false,
            exit_ready_state: None,
            preview: None,
            preview_player: find_ruffle(),
            save_dialog: Box::new(default_save_dialog),
            generation: 0,
            trace_threshold: 128,
            panels: Panels::default(),
            textures: TextureSlots::default(),
            extracted_dir: None,
            library: None,
        }
    }
}

const TOOL_KEYS: [(Key, ToolId); 10] = [
    (Key::V, ToolId::Select),
    (Key::A, ToolId::DirectSelect),
    (Key::P, ToolId::Pen),
    (Key::R, ToolId::Rect),
    (Key::E, ToolId::Ellipse),
    (Key::L, ToolId::Line),
    (Key::G, ToolId::Fill),
    (Key::I, ToolId::Eyedropper),
    (Key::H, ToolId::Hand),
    (Key::Z, ToolId::Zoom),
];

impl SwfEditorApp {
    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn cancel_gesture(&mut self) {
        if self.canvas.captured.is_some() {
            self.core.cancel_gesture();
        }
        self.canvas.captured = None;
        let fill_color = self.core.fill_color;
        self.tools = Tools::new();
        self.core.fill_color = fill_color;
    }

    pub fn select_tool(&mut self, tool: ToolId) {
        if self.active_tool != tool {
            self.cancel_gesture();
            self.active_tool = tool;
        }
    }

    pub fn boolean_op(&mut self, op: BoolOp) {
        self.core.boolean_op(op);
    }

    pub fn outline_stroke(&mut self) {
        if let Err(e) = self.core.outline_stroke() {
            self.core.report_error(e);
        }
    }

    pub fn handle_canvas_keys(&mut self, ui: &Ui) {
        let io = ui.io();
        let (ctrl, shift, alt) = (io.key_ctrl(), io.key_shift(), io.key_alt());
        self.core.shift = shift;
        if io.want_text_input() {
            return;
        }
        if !(ctrl || alt || shift) {
            if let Some(&(_, tool)) = TOOL_KEYS.iter().find(|(k, _)| ui.is_key_pressed(*k)) {
                self.select_tool(tool);
            }
        }
        // Delete/Backspace/Enter are not forwarded: no tool handles them.
        if self.core.visual() && ui.is_key_pressed(Key::Escape) {
            self.tools.escape(self.active_tool);
            self.cancel_gesture();
        }
        if ctrl && ui.is_key_pressed(Key::Z) {
            if shift { self.core.redo() } else { self.core.undo() }
        }
        if ctrl && shift && self.core.visual() {
            if ui.is_key_pressed(Key::U) {
                self.boolean_op(BoolOp::Union);
            } else if ui.is_key_pressed(Key::I) {
                self.boolean_op(BoolOp::Intersect);
            } else if ui.is_key_pressed(Key::X) {
                self.boolean_op(BoolOp::Exclude);
            }
        }
    }
}
