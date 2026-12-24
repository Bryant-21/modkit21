use mesh_workspace::undo::UndoStack;
use swf_native::library_assets::validate_geometry;
use swf_native::shapes::ShapeDef;
use swf_native::types::Rgba;

use crate::camera::OrthoCamera;
use crate::document::{Mode, SwfEditingDocument};
use crate::ops::{BoolOp, boolean_op, outline_stroke};
use crate::scene::{AffineTransform, EditorDisplayEntry, Keyframe, SwfScene};

/// Undo entries pushed while a viewport gesture is captured are held back so Esc can drop them.
struct Gesture {
    snapshot: SwfEditingDocument,
    pending: Vec<(String, SwfEditingDocument)>,
}

pub struct Core {
    pub document: SwfEditingDocument,
    pub undo_stack: UndoStack<SwfEditingDocument>,
    pub camera: OrthoCamera,
    pub status_text: String,
    pub fill_color: Rgba,
    pub shift: bool,
    gesture: Option<Gesture>,
    /// Last successful build: bytes and the state key they were built from.
    pub compiled: Option<(Vec<u8>, String)>,
    /// Set when the document was swapped; the Document panel drops its cached views.
    pub document_changed: bool,
    /// Set after a build or binary edit; the Document panel re-reads the movie structure.
    pub refresh_structure: bool,
    /// AS3 source buffer the Document panel should select and focus.
    pub focus_source: Option<String>,
}

impl Default for Core {
    fn default() -> Self {
        Self {
            document: SwfEditingDocument::default(),
            undo_stack: UndoStack::new(50),
            camera: OrthoCamera::default(),
            status_text: "Ready".into(),
            fill_color: Rgba::new(255, 255, 255, 255),
            shift: false,
            gesture: None,
            compiled: None,
            document_changed: false,
            refresh_structure: false,
            focus_source: None,
        }
    }
}

impl Core {
    pub fn scene(&self) -> &SwfScene {
        &self.document.scene
    }

    pub fn scene_mut(&mut self) -> &mut SwfScene {
        &mut self.document.scene
    }

    pub fn visual(&self) -> bool {
        self.document.mode == Mode::Visual
    }

    pub fn report_error(&mut self, error: impl std::fmt::Display) {
        self.status_text = format!("Error: {error}");
        self.document.diagnostics = error.to_string();
    }

    pub fn push_undo(&mut self, label: &str) {
        let snapshot = self.document.clone();
        match &mut self.gesture {
            Some(g) => g.pending.push((label.to_string(), snapshot)),
            None => self.undo_stack.push(label, snapshot),
        }
        self.document.scene.dirty = true;
    }

    fn restore_snapshot(&mut self, snapshot: SwfEditingDocument) {
        let (saved_state, path) = (self.document.saved_state.clone(), self.document.path.clone());
        self.document = snapshot;
        self.document.saved_state = saved_state;
        self.document.path = path;
        self.compiled = None;
        self.document_changed = true;
    }

    pub fn undo(&mut self) {
        let current = self.document.clone();
        if let Some(snapshot) = self.undo_stack.undo_swap(current) {
            self.restore_snapshot(snapshot);
        }
    }

    pub fn redo(&mut self) {
        let current = self.document.clone();
        if let Some(snapshot) = self.undo_stack.redo_swap(current) {
            self.restore_snapshot(snapshot);
        }
    }

    pub fn begin_gesture(&mut self) {
        self.gesture = Some(Gesture { snapshot: self.document.clone(), pending: Vec::new() });
    }

    pub fn end_gesture(&mut self) {
        if let Some(g) = self.gesture.take() {
            for (label, snapshot) in g.pending {
                self.undo_stack.push(label, snapshot);
            }
        }
    }

    pub fn cancel_gesture(&mut self) {
        if let Some(g) = self.gesture.take() {
            self.restore_snapshot(g.snapshot);
        }
    }

    pub fn in_gesture(&self) -> bool {
        self.gesture.is_some()
    }

    pub fn next_shape_id(&self) -> u32 {
        self.scene().library_symbols.keys().max().map_or(1, |&m| m as u32 + 1)
    }

    /// The active layer's keyframe at the current frame, created when the frame has none.
    pub fn active_keyframe(&mut self) -> &mut Keyframe {
        let scene = &mut self.document.scene;
        let frame = scene.current_frame;
        let layer = &mut scene.layers[scene.active_layer_index];
        if layer.keyframe_index_at(frame).is_none() {
            layer.keyframes.push(Keyframe::new(frame));
            layer.keyframes.sort_by_key(|k| k.frame);
        }
        layer.keyframe_at_mut(frame).unwrap()
    }

    pub fn active_layer_locked(&self) -> bool {
        let s = self.scene();
        s.layers.get(s.active_layer_index).is_none_or(|l| l.locked)
    }

    pub fn place_library_asset(&mut self, shape: &ShapeDef, name: &str) -> bool {
        if !self.visual() {
            self.report_error("Library placement is available in vector artwork projects");
            return false;
        }
        if self.scene().layers.is_empty() {
            self.report_error("Add a layer before placing library artwork");
            return false;
        }
        if self.active_layer_locked() {
            self.report_error("The active layer is locked");
            return false;
        }
        if let Err(e) = validate_geometry(shape) {
            self.report_error(e);
            return false;
        }
        let id = self.next_shape_id();
        if id > 65535 {
            self.report_error("SWF character ID limit reached");
            return false;
        }
        let mut new_shape = shape.clone();
        new_shape.shape_id = id as u16;
        self.push_undo("Place Library Shape");
        self.scene_mut().library_symbols.insert(id as u16, new_shape);
        let kf = self.active_keyframe();
        kf.display_list.push(EditorDisplayEntry::new(id as u16, AffineTransform::default()));
        let index = kf.display_list.len() - 1;
        let layer = self.scene().active_layer_index;
        self.scene_mut().selection = vec![(layer, index)];
        self.scene_mut().dirty = true;
        self.status_text = format!("Placed {name}");
        true
    }

    pub fn duplicate_layer(&mut self, index: usize) {
        self.push_undo("Duplicate Layer");
        let mut copy = self.scene().layers[index].clone();
        copy.name = format!("{} copy", copy.name);
        self.scene_mut().layers.insert(index, copy);
    }

    pub fn move_layer(&mut self, index: usize, up: bool) {
        let len = self.scene().layers.len();
        let Some(target) = (if up { (index + 1 < len).then_some(index + 1) } else { index.checked_sub(1) }) else {
            return;
        };
        self.push_undo("Reorder layer");
        let scene = self.scene_mut();
        scene.layers.swap(index, target);
        scene.active_layer_index = target;
        scene.selection.clear();
    }

    /// Timeline "Hold frames": later keyframes on the layer shift by the change.
    pub fn set_keyframe_duration(&mut self, duration: usize) {
        let frame = self.scene().current_frame;
        let layer_index = self.scene().active_layer_index;
        let layer = &self.scene().layers[layer_index];
        let Some(ki) = layer.keyframe_index_at(frame) else { return };
        let delta = duration as i64 - layer.keyframes[ki].duration as i64;
        self.push_undo("Keyframe duration");
        let layer = &mut self.scene_mut().layers[layer_index];
        let start = layer.keyframes[ki].frame;
        layer.keyframes[ki].duration = duration;
        for following in layer.keyframes.iter_mut().filter(|k| k.frame > start) {
            following.frame = (following.frame as i64 + delta) as usize;
        }
    }

    pub fn set_fill(&mut self, shape_id: u16, color: [f32; 4]) {
        let has_fill = self.scene().library_symbols.get(&shape_id).is_some_and(|s| !s.fill_styles.is_empty());
        if !has_fill {
            return;
        }
        self.push_undo("Fill color");
        let c = color.map(|v| crate::scene::py_round(f64::from(v) * 255.0) as u8);
        let rgba = Rgba::new(c[0], c[1], c[2], c[3]);
        let shape = self.scene_mut().library_symbols.get_mut(&shape_id).unwrap();
        shape.fill_styles[0].color = Some(rgba);
        shape.fill_styles[0].fill_type = 0;
        self.fill_color = rgba;
    }

    pub fn boolean_op(&mut self, op: BoolOp) {
        if let Some(scene) = boolean_op(self.scene(), op) {
            self.push_undo(&op.undo_label());
            self.document.scene = scene;
        }
    }

    pub fn outline_stroke(&mut self) -> Result<(), String> {
        let scene = outline_stroke(self.scene())?;
        self.push_undo("Outline stroke");
        self.document.scene = scene;
        Ok(())
    }
}
