pub mod document;
pub mod layers;
pub mod library;
pub mod properties;
pub mod stage;
pub mod timeline;

use std::time::Instant;

pub struct Panels {
    pub document: document::DocumentPanel,
    /// ColorTextEdit editors for the AS3 and manifest buffers (`Workspace::attach_text_editors`); headless
    /// tests fall back to multiline inputs.
    pub editors: Option<document::CodeEditors>,
    pub stage: stage::StageView,
    pub last_frame_time: Instant,
}

impl Default for Panels {
    fn default() -> Self {
        Self { document: Default::default(), editors: None, stage: Default::default(), last_frame_time: Instant::now() }
    }
}
