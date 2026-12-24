//! Compiled-movie stage, used by every panel while the document is Binary.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::{Duration, Instant};

use swf_native::types::Matrix;
use ui_kit::dear_app::imgui::{Key, MouseButton, Ui};

use crate::app::SwfEditorApp;
use crate::core::Core;
use crate::document::Mode;
use crate::scene::py_round;
use crate::stage::{CompiledStage, StageNode, flatten};
use crate::textures::{Pixels, TextureSlots, decode_png};

pub const STAGE_TEXTURE: &str = "stage";
const FONT_LIMIT: u64 = 32 * 1024 * 1024;
const DEBOUNCE: Duration = Duration::from_millis(150);

/// Movie hash, timeline owner, 1-based frame, extracted dir (fonts).
pub type RenderKey = (u64, u16, usize, Option<PathBuf>);

struct Rendered {
    pixels: Pixels,
    bounds: Option<[f64; 4]>,
    warnings: Vec<String>,
}

struct Drag {
    node: StageNode,
    start: (f64, f64),
    delta: (f64, f64),
    generation: u64,
    key: RenderKey,
}

pub struct StageView {
    pub owner: u16,
    pub frame: usize,
    pub selection: Option<Vec<u16>>,
    pub model: Option<CompiledStage>,
    pub nodes: Vec<StageNode>,
    pub message: String,
    pub zoom: f32,
    pub pan: [f32; 2],
    model_key: Option<u64>,
    nodes_key: Option<(u64, u16, usize)>,
    image_key: Option<RenderKey>,
    requested_key: Option<RenderKey>,
    requested_at: Instant,
    running: Option<(RenderKey, Receiver<Result<Rendered, String>>)>,
    cancel: Arc<AtomicBool>,
    drag: Option<Drag>,
    last_viewport_frame: usize,
    render_bounds: Option<[f64; 4]>,
}

impl Default for StageView {
    fn default() -> Self {
        Self {
            owner: 0,
            frame: 1,
            selection: None,
            model: None,
            nodes: Vec::new(),
            message: String::new(),
            zoom: 1.0,
            pan: [0.0, 0.0],
            model_key: None,
            nodes_key: None,
            image_key: None,
            requested_key: None,
            requested_at: Instant::now(),
            running: None,
            cancel: Arc::new(AtomicBool::new(false)),
            drag: None,
            last_viewport_frame: 0,
            render_bounds: None,
        }
    }
}

fn movie_hash(movie: &[u8]) -> u64 {
    let mut h = DefaultHasher::new();
    movie.hash(&mut h);
    h.finish()
}

/// `<extracted>/Interface/fonts_en.swf` when present and under 32 MB.
fn load_fonts(extracted_dir: Option<&Path>) -> Vec<Vec<u8>> {
    let Some(path) = extracted_dir.map(|d| d.join("Interface").join("fonts_en.swf")) else { return Vec::new() };
    match std::fs::metadata(&path) {
        Ok(m) if m.is_file() && m.len() < FONT_LIMIT => std::fs::read(&path).map(|b| vec![b]).unwrap_or_default(),
        _ => Vec::new(),
    }
}

fn render_stage(movie: &[u8], frame: usize, owner: u16, extracted_dir: Option<&Path>, cancel: &AtomicBool) -> Result<Rendered, String> {
    let cancelled = || Err("Stage render cancelled".to_string());
    if cancel.load(Ordering::Relaxed) {
        return cancelled();
    }
    let fonts = load_fonts(extracted_dir);
    let frame = u16::try_from(frame).map_err(|_| "Frame out of range".to_string())?;
    let (png, bounds, warnings) = swf_native::render_frame_image(movie, frame, owner, &fonts)?;
    if cancel.load(Ordering::Relaxed) {
        return cancelled();
    }
    let bounds = (bounds.len() == 4).then(|| [0, 1, 2, 3].map(|i| f64::from(bounds[i])));
    Ok(Rendered { pixels: decode_png(&png)?, bounds, warnings })
}

impl StageView {
    pub fn sync(&mut self, core: &Core, extracted_dir: Option<&Path>) -> Option<RenderKey> {
        if core.document.mode != Mode::Binary {
            self.cancel.store(true, Ordering::Relaxed);
            return None;
        }
        let movie = core.document.movie.as_deref()?;
        let key = movie_hash(movie);
        if self.model_key != Some(key) {
            self.model_key = Some(key);
            self.nodes_key = None;
            self.nodes.clear();
            match CompiledStage::new(movie) {
                Ok(model) => {
                    if model.timeline_frames(self.owner).is_none() {
                        self.owner = 0;
                    }
                    self.frame = self.frame.max(1).min(model.timeline_frames(self.owner).unwrap_or(1).max(1));
                    self.model = Some(model);
                }
                Err(e) => {
                    self.model = None;
                    self.message = e;
                }
            }
        }
        let model = self.model.as_mut()?;
        let nodes_key = (key, self.owner, self.frame);
        if self.nodes_key != Some(nodes_key) {
            self.nodes = model.nodes(self.owner, self.frame).unwrap_or_else(|e| {
                self.message = e;
                Vec::new()
            });
            self.nodes_key = Some(nodes_key);
        }
        Some((key, self.owner, self.frame, extracted_dir.map(Path::to_path_buf)))
    }

    pub fn selected(&self) -> Option<&StageNode> {
        let sel = self.selection.as_ref()?;
        flatten(&self.nodes).into_iter().find(|n| &n.key == sel)
    }

    fn set_owner(&mut self, owner: u16) {
        (self.owner, self.frame, self.selection) = (owner, 1, None);
    }

    /// Collects a finished render and starts the next one after the debounce.
    pub fn tick(&mut self, core: &Core, textures: &mut TextureSlots, extracted_dir: Option<&Path>, generation: u64, frame_count: usize) {
        let key = self.sync(core, extracted_dir);
        if let Some(drag) = &self.drag {
            if Some(&drag.key) != key.as_ref() || drag.generation != generation || frame_count > self.last_viewport_frame + 1 {
                self.drag = None;
            }
        }
        if let Some((running_key, rx)) = &self.running {
            match rx.try_recv() {
                Err(TryRecvError::Empty) => {}
                result => {
                    if Some(running_key) == key.as_ref() {
                        match result {
                            Ok(Ok(r)) => {
                                textures.set(STAGE_TEXTURE, r.pixels);
                                self.render_bounds = r.bounds;
                                self.image_key = key.clone();
                                self.message = r.warnings.iter().take(6).cloned().collect::<Vec<_>>().join("\n");
                            }
                            Ok(Err(e)) => self.message = e,
                            Err(_) => self.message = "Stage render stopped".into(),
                        }
                    }
                    self.running = None;
                }
            }
        }
        let Some(key) = key else {
            self.drag = None;
            return;
        };
        if self.requested_key.as_ref() != Some(&key) {
            self.cancel.store(true, Ordering::Relaxed);
            self.requested_key = Some(key.clone());
            self.requested_at = Instant::now();
            self.message.clear();
        }
        if self.image_key.as_ref() != Some(&key) && self.running.is_none() && self.message.is_empty() && self.requested_at.elapsed() >= DEBOUNCE {
            self.cancel = Arc::new(AtomicBool::new(false));
            let (tx, rx) = channel();
            let (movie, cancel, dir) = (core.document.movie.clone().unwrap_or_default(), self.cancel.clone(), key.3.clone());
            let (frame, owner) = (self.frame, self.owner);
            std::thread::spawn(move || {
                let _ = tx.send(render_stage(&movie, frame, owner, dir.as_deref(), &cancel));
            });
            self.running = Some((key, rx));
        }
    }

    pub fn rendered(&self) -> bool {
        self.image_key.is_some() && self.image_key == self.requested_key
    }

    pub fn retry(&mut self) {
        self.message.clear();
        self.image_key = None;
        self.requested_at = Instant::now() - DEBOUNCE;
    }

    pub fn close(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        self.running = None;
    }

    pub fn commit_matrix(&mut self, core: &mut Core, node: &StageNode, matrix: &Matrix, undo: bool) -> Result<(), String> {
        let model = self.model.as_ref().ok_or("No compiled stage")?;
        let data = model.set_matrix(&node.address, matrix)?;
        if core.document.movie.as_deref() != Some(&data[..]) {
            if undo {
                core.push_undo("Move compiled placement");
            }
            core.document.movie = Some(data);
            core.compiled = None;
            core.status_text = "Placement changed; save project or export a new SWF".into();
        }
        Ok(())
    }

    /// Moves a placement by a stage-pixel delta, mapped through the inverse of its parent matrix.
    pub fn move_by(&mut self, core: &mut Core, node: &StageNode, dx: f64, dy: f64) -> Result<(), String> {
        let p = &node.parent_matrix;
        let det = p.scale_x * p.scale_y - p.rotate_skew_0 * p.rotate_skew_1;
        if det.abs() < 1e-8 {
            return Err("Cannot move through a singular parent transform".into());
        }
        let local_x = (p.scale_y * dx - p.rotate_skew_1 * dy) / det;
        let local_y = (-p.rotate_skew_0 * dx + p.scale_x * dy) / det;
        let mut m = node.matrix.clone();
        m.translate_x = py_round(m.translate_x as f64 + local_x * 20.0) as i64;
        m.translate_y = py_round(m.translate_y as f64 + local_y * 20.0) as i64;
        self.commit_matrix(core, node, &m, true)
    }
}

fn node_label(model: &CompiledStage, node: &StageNode) -> String {
    if !node.name.is_empty() {
        return node.name.clone();
    }
    model.symbols.get(&node.character).cloned().unwrap_or_else(|| format!("Character {}", node.character))
}

pub fn draw_hierarchy(ui: &Ui, app: &mut SwfEditorApp) {
    let view = &mut app.panels.stage;
    view.sync(&app.core, app.extracted_dir.as_deref());
    ui.text("Display list");
    ui.text_wrapped("Select an instance; double-click a sprite to inspect its timeline.");
    let Some(model) = &view.model else {
        ui.text_wrapped(&view.message);
        return;
    };
    let mut clicked = None;
    let mut open_owner = None;
    fn walk(ui: &Ui, model: &CompiledStage, nodes: &[StageNode], selection: &Option<Vec<u16>>, clicked: &mut Option<Vec<u16>>, open_owner: &mut Option<u16>) {
        for node in nodes {
            let mut name = node_label(model, node);
            if let Some(clip) = node.clip_depth {
                name += &format!(" [mask to {clip}]");
            }
            let leaf = node.children.is_empty();
            let token = ui
                .tree_node_config(format!("{}  {name}##stage_{:?}", node.depth, node.key))
                .open_on_arrow(true)
                .span_avail_width(true)
                .selected(selection.as_ref() == Some(&node.key))
                .leaf(leaf)
                .no_tree_push_on_open(leaf)
                .push();
            if ui.is_item_clicked() {
                *clicked = Some(node.key.clone());
            }
            if ui.is_item_hovered() && ui.is_mouse_double_clicked(MouseButton::Left) && model.is_timeline(node.character) {
                *open_owner = Some(node.character);
            }
            if let Some(token) = token {
                if !leaf {
                    walk(ui, model, &node.children, selection, clicked, open_owner);
                }
                token.pop();
            }
        }
    }
    walk(ui, model, &view.nodes, &view.selection, &mut clicked, &mut open_owner);
    for warning in &model.warnings {
        ui.text_wrapped(warning);
    }
    if clicked.is_some() {
        view.selection = clicked;
    }
    if let Some(owner) = open_owner {
        view.set_owner(owner);
    }
}

pub fn draw_timeline(ui: &Ui, app: &mut SwfEditorApp) {
    let view = &mut app.panels.stage;
    view.sync(&app.core, app.extracted_dir.as_deref());
    let Some(model) = &view.model else {
        ui.text_wrapped(&view.message);
        return;
    };
    let owners = model.timeline_owners();
    let labels: Vec<String> = owners
        .iter()
        .map(|&o| if o == 0 { "Stage".into() } else { format!("{o}: {}", model.symbols.get(&o).map_or("Sprite", String::as_str)) })
        .collect();
    let mut index = owners.iter().position(|&o| o == view.owner).unwrap_or(0);
    let count = model.timeline_frames(view.owner).unwrap_or(1).max(1);
    if ui.combo_simple_string("Timeline##compiled", &mut index, &labels) {
        view.set_owner(owners[index]);
    }
    let mut frame = view.frame.min(count) as i32;
    if ui.slider("Frame##compiled", 1, count as i32, &mut frame) {
        view.frame = frame.max(1) as usize;
        view.drag = None;
    }
    if ui.button("Stage root") {
        view.set_owner(0);
    }
    ui.text_wrapped("Authored frames are shown without executing AS3. Scripts and game callbacks can change the live HUD.");
}

pub fn draw_properties(ui: &Ui, app: &mut SwfEditorApp) {
    let view = &mut app.panels.stage;
    view.sync(&app.core, app.extracted_dir.as_deref());
    let (Some(model), Some(node)) = (&view.model, view.selected().cloned()) else {
        ui.text_wrapped("Select an existing HUD element in the display list or stage. Drag it on the stage, or type coordinates with Ctrl+click on the sliders.");
        return;
    };
    ui.text_wrapped(node_label(model, &node));
    ui.text(format!("Depth {} | Character {} | Timeline {}", node.depth, node.character, node.owner));
    ui.text(format!("Placement begins at frame {}", node.placed_frame));
    let class_name = model.symbols.get(&node.character).cloned();
    if let Some(class) = class_name.filter(|c| app.panels.document.classes.contains(c)) {
        if ui.button("Inspect bound AS3") {
            app.panels.document.inspect(&class);
        }
    }
    if node.owner != 0 {
        ui.text_wrapped("This edits a shared sprite definition and affects all its instances. Move its parent to reposition only one instance.");
    }
    ui.text_wrapped("Changes start at this placement key and persist until the next matrix key or removal.");
    let m = node.matrix.clone();
    let fields = [
        ("X", m.translate_x as f64, 20.0, -8192.0, 8192.0),
        ("Y", m.translate_y as f64, 20.0, -8192.0, 8192.0),
        ("Scale X", m.scale_x, 1.0, -8.0, 8.0),
        ("Scale Y", m.scale_y, 1.0, -8.0, 8.0),
        ("Skew Y", m.rotate_skew_0, 1.0, -8.0, 8.0),
        ("Skew X", m.rotate_skew_1, 1.0, -8.0, 8.0),
    ];
    for (i, (label, value, factor, lo, hi)) in fields.into_iter().enumerate() {
        let mut v = (value / factor) as f32;
        let changed = ui.slider(format!("{label}##compiled"), lo as f32, hi as f32, &mut v);
        if ui.is_item_activated() {
            app.core.push_undo("Transform compiled placement");
        }
        if changed {
            let mut matrix = m.clone();
            let scaled = f64::from(v) * factor;
            match i {
                0 => matrix.translate_x = py_round(scaled) as i64,
                1 => matrix.translate_y = py_round(scaled) as i64,
                2 => matrix.scale_x = scaled,
                3 => matrix.scale_y = scaled,
                4 => matrix.rotate_skew_0 = scaled,
                _ => matrix.rotate_skew_1 = scaled,
            }
            if let Err(e) = app.panels.stage.commit_matrix(&mut app.core, &node, &matrix, false) {
                app.core.report_error(e);
            }
        }
    }
}

pub fn draw_viewport(ui: &Ui, app: &mut SwfEditorApp) {
    let key = app.panels.stage.sync(&app.core, app.extracted_dir.as_deref());
    let view = &mut app.panels.stage;
    view.last_viewport_frame = ui.frame_count();
    if ui.button("Refresh stage") {
        view.retry();
    }
    ui.same_line();
    if ui.button("Fit") {
        (view.zoom, view.pan) = (1.0, [0.0, 0.0]);
    }
    ui.text_wrapped("Authored layout | Drag to move | Alt-click selects deeper content | Wheel zoom | Middle drag pan");
    let current = view.rendered();
    if !view.message.is_empty() {
        ui.text_wrapped(&view.message);
    } else if !current {
        ui.text_disabled("Rendering compiled stage...");
    }
    let Some((texture, size)) = app.textures.get(STAGE_TEXTURE) else {
        ui.text_wrapped("The hierarchy and coordinates are available in Layers, Properties and Timeline.");
        return;
    };
    if !current {
        let same_view = matches!((&view.image_key, &view.requested_key), (Some(a), Some(b)) if a.1 == b.1 && a.2 == b.2);
        if !same_view {
            ui.text_wrapped("The hierarchy and coordinates are available in Layers, Properties and Timeline.");
            return;
        }
        ui.text_disabled("Previous revision shown while updating");
    }
    let origin = ui.cursor_screen_pos();
    let avail = ui.content_region_avail();
    let [x0, y0, x1, y1] = view.render_bounds.unwrap_or([0.0, 0.0, f64::from(size[0]), f64::from(size[1])]);
    let (sw, sh) = ((x1 - x0).max(1.0) as f32, (y1 - y0).max(1.0) as f32);
    let scale = (avail[0].max(1.0) / sw).min(avail[1].max(1.0) / sh) * view.zoom;
    let offset = [origin[0] + view.pan[0] + (avail[0] - sw * scale) / 2.0, origin[1] + view.pan[1] + (avail[1] - sh * scale) / 2.0];
    ui.invisible_button("Compiled stage##swf", [avail[0].max(1.0), avail[1].max(1.0)]);
    let hovered = ui.is_item_hovered();
    {
        let dl = ui.get_window_draw_list();
        let selected_bounds = view.selected().and_then(|n| n.bounds);
        let (ddx, ddy) = view.drag.as_ref().map_or((0.0, 0.0), |d| d.delta);
        dl.with_clip_rect(origin, [origin[0] + avail[0], origin[1] + avail[1]], || {
            dl.add_image(texture, offset, [offset[0] + sw * scale, offset[1] + sh * scale], [0.0, 0.0], [1.0, 1.0], [1.0, 1.0, 1.0, 1.0]);
            if let Some((a, b, c, d)) = selected_bounds {
                let p = |x: f64, y: f64| [offset[0] + ((x - x0 + ddx) as f32) * scale, offset[1] + ((y - y0 + ddy) as f32) * scale];
                dl.add_rect(p(a, b), p(c, d), [1.0, 0.78, 0.25, 1.0]).thickness(2.0).build();
            }
        });
    }
    let io = ui.io();
    if hovered && io.mouse_wheel() != 0.0 {
        view.zoom = (view.zoom * 1.15f32.powf(io.mouse_wheel())).clamp(0.05, 20.0);
    }
    if hovered && ui.is_mouse_down(MouseButton::Middle) {
        let d = io.mouse_delta();
        view.pan = [view.pan[0] + d[0], view.pan[1] + d[1]];
    }
    let mouse = io.mouse_pos();
    let (wx, wy) = (f64::from((mouse[0] - offset[0]) / scale) + x0, f64::from((mouse[1] - offset[1]) / scale) + y0);
    if hovered && ui.is_mouse_clicked(MouseButton::Left) && current {
        let alt = io.key_alt();
        let candidates: Vec<&StageNode> = flatten(&view.nodes)
            .into_iter()
            .filter(|n| n.clip_depth.is_none() && n.bounds.is_some_and(|(a, b, c, d)| a <= wx && wx <= c && b <= wy && wy <= d))
            .collect();
        let mut hit = candidates.iter().find(|n| Some(&n.key) == view.selection.as_ref()).copied();
        if hit.is_none() || alt {
            hit = candidates
                .iter()
                .copied()
                .min_by_key(|n| (if alt { -(n.key.len() as i64) } else { n.key.len() as i64 }, -i64::from(n.depth)));
        }
        let hit = hit.cloned();
        view.selection = hit.as_ref().map(|n| n.key.clone());
        if let (Some(node), Some(key)) = (hit, key.clone()) {
            view.drag = Some(Drag { node, start: (wx, wy), delta: (0.0, 0.0), generation: app.generation, key });
        }
    }
    let Some(drag) = &mut view.drag else { return };
    drag.delta = (wx - drag.start.0, wy - drag.start.1);
    if ui.is_key_pressed(Key::Escape) || drag.generation != app.generation || Some(&drag.key) != key.as_ref() {
        view.drag = None;
    } else if ui.is_mouse_released(MouseButton::Left) {
        let drag = view.drag.take().unwrap();
        let (dx, dy) = drag.delta;
        if dx.abs() + dy.abs() > 0.05 {
            if let Err(e) = view.move_by(&mut app.core, &drag.node, dx, dy) {
                app.core.report_error(e);
            }
        }
    }
}
