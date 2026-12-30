use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};

use dear_imguizmo::{Mode, Operation};
use glam::{DVec3, Mat4, Vec2};
use mesh_workspace::MeshViewport;
use mesh_workspace::lines::{LinesHandle, LinesOverlay};
use mesh_workspace::texture_dirs::{archive_files, asset_context};
use mesh_workspace::undo::UndoStack;
use mk_core::settings::ToolkitSettings;
use renderer::AssetContext;
use renderer::debug_modes::Selection;
use renderer::lighting::ScenePreset;
use renderer::overlay::{DrawStyle, Labels};
use renderer::picking::unproject_ray;
use serde_json::{Map, Value, json};
use toolkit_shell::dock::{DockSlot, DockWindow};
use toolkit_shell::exit_prompt::{draw_exit_modal, exit_vote};
use toolkit_shell::user_guide::UserGuide;
use toolkit_shell::workspace::{ExitVote, Workspace};
use ui_kit::dear_app::GpuApi;
use ui_kit::dear_app::imgui::{Key, MouseButton, Ui, WindowFlags};
use ui_kit::dialogs::{pick_file, pick_folder, pick_save_file};
use ui_kit::gizmo::{CUBE_SIZE, GizmoInput, GizmoManager};

use crate::catalog::{Catalog, Filter, MASTER, Row, file_name, plugins_in, read_plugin};
use crate::check::{Problem, bounds_of, check, is_set, poses, rest_height, water_lift};
use crate::document::Document;
use crate::pose::{Bounds, Pose};
use crate::scene::{self, Scene};

pub const VIEWPORT: &str = "Scene##poi_editor";
pub const OBJECTS: &str = "Objects##poi_editor";
pub const CONTENTS: &str = "Contents##poi_editor";
pub const PLACE: &str = "Place##poi_editor";
pub const OBJECT: &str = "Selected##poi_editor";
pub const PROBLEMS: &str = "Problems##poi_editor";
pub(crate) const PAYLOAD: &str = "POI_OBJECT";
const GUIDE: &str = include_str!("guide.md");
const LOCATIONS: &str = "F4SE/Plugins/FusionWorld/Locations";
const FILTERS: &[(&str, &str)] = &[("Fusion World location", "*.json"), ("All files", "*.*")];
pub(crate) const PLUGIN_FILTERS: &[(&str, &str)] = &[("Plugins", "*.esm;*.esp;*.esl")];
/// How far above the point under the cursor a dragged object looks for a surface, to step onto a kerb or a floor.
const STEP_UP: f64 = 40.0;
const DRAG_START_PX: f32 = 4.0;

pub(crate) enum Reading {
    Now,
    Done,
    Failed(String),
    Absent,
}

type ReadPlugin = (String, Result<Vec<Row>, String>);

/// The selection as it was when a drag began, so that rounding never adds up over its frames.
struct Held {
    start: Vec<(usize, Pose)>,
    /// The handle's own matrix before and now.
    from: Mat4,
    to: Mat4,
}

struct Grab {
    mouse: [f32; 2],
    start: Vec<(usize, Pose)>,
    /// Where the object was taken hold of.
    at: DVec3,
    moving: bool,
}

#[derive(Clone)]
enum Pending {
    New,
    Open(PathBuf),
    Overwrite(PathBuf),
}

pub struct PoiEditorWorkspace {
    pub doc: Document,
    saved: Document,
    pub path: Option<PathBuf>,
    undo: UndoStack<Document>,
    /// The current drag or typing already has its undo step.
    stroke: bool,
    pub(crate) revision: u64,
    /// The last one is the one the handles sit on.
    pub selected: Vec<usize>,

    pub catalog: Catalog,
    pub(crate) reading: HashMap<String, Reading>,
    plugins_read: (Sender<ReadPlugin>, Receiver<ReadPlugin>),
    pub(crate) available: Vec<PathBuf>,
    /// Plugins from outside the game's folder.
    added: Vec<PathBuf>,
    pub(crate) filter: Filter,
    pub(crate) found: Vec<usize>,
    pub(crate) found_for: Option<(Filter, usize)>,
    pub(crate) dragged: Option<usize>,

    settings: Option<ToolkitSettings>,
    assets: Option<Arc<AssetContext>>,
    mod_dir: String,
    viewport: MeshViewport,
    lines: Option<(LinesHandle, LinesHandle)>,
    scene: Scene,
    framed: bool,
    landing: Option<Bounds>,
    gizmo: GizmoManager,
    held: Option<Held>,
    grab: Option<Grab>,
    snap_move: f32,
    snap_turn: f32,
    on_surface: bool,
    ground: bool,
    rooms: bool,

    pub problems: Vec<Problem>,
    checked: Option<(u64, usize, usize)>,
    /// Names of the other places in the folder of the open file, with their files.
    names: HashMap<String, String>,
    pub(crate) status: String,
    pub(crate) error: String,
    pending: Option<Pending>,
    exit_popup: bool,
    exit_error: Option<String>,
}

impl Default for PoiEditorWorkspace {
    fn default() -> Self {
        let mut gizmo = GizmoManager::default();
        gizmo.set_mode(Mode::World);
        gizmo.set_operation(Operation::TRANSLATE);
        Self {
            doc: Document::default(),
            saved: Document::default(),
            path: None,
            undo: UndoStack::new(100),
            stroke: false,
            revision: 0,
            selected: Vec::new(),
            catalog: Catalog::default(),
            reading: HashMap::new(),
            plugins_read: channel(),
            available: Vec::new(),
            added: Vec::new(),
            filter: Filter::default(),
            found: Vec::new(),
            found_for: None,
            dragged: None,
            settings: None,
            assets: None,
            mod_dir: String::new(),
            viewport: MeshViewport::default(),
            lines: None,
            scene: Scene::default(),
            framed: false,
            landing: None,
            gizmo,
            held: None,
            grab: None,
            snap_move: 0.0,
            snap_turn: 0.0,
            on_surface: true,
            ground: true,
            rooms: true,
            problems: Vec::new(),
            checked: None,
            names: HashMap::new(),
            status: String::new(),
            error: String::new(),
            pending: None,
            exit_popup: false,
            exit_error: None,
        }
    }
}

pub fn workspace(settings: &ToolkitSettings) -> Box<dyn Workspace> {
    let mut ws = PoiEditorWorkspace::default();
    ws.use_settings(settings);
    ws.apply_settings(&settings.get_workspace_settings("poi_editor"));
    Box::new(ws)
}

/// The folder for places in a mod: a mod project keeps its game files under `data`.
pub fn locations_dir(mod_dir: &Path) -> PathBuf {
    if mod_dir.to_string_lossy().replace('\\', "/").to_lowercase().ends_with(&LOCATIONS.to_lowercase()) {
        return mod_dir.to_owned();
    }
    let data = mod_dir.join("data");
    if data.is_dir() { data.join(LOCATIONS) } else { mod_dir.join(LOCATIONS) }
}

/// `Scavenger's Lean-To` becomes `ScavengersLeanTo.json`.
pub fn default_file_name(name: &str) -> String {
    let words = name.split(|c: char| !c.is_alphanumeric() && c != '\'');
    let stem: String = words
        .map(|word| {
            let mut letters = word.chars().filter(|c| *c != '\'');
            letters.next().map(|c| c.to_uppercase().chain(letters).collect::<String>()).unwrap_or_default()
        })
        .collect();
    format!("{}.json", if stem.is_empty() { "NewPlace" } else { &stem })
}

fn names_beside(path: &Path) -> HashMap<String, String> {
    let files = path.parent().and_then(|dir| std::fs::read_dir(dir).ok()).into_iter().flatten().flatten().map(|e| e.path());
    files
        .filter(|p| p != path && p.extension().is_some_and(|e| e.eq_ignore_ascii_case("json")))
        .filter_map(|p| Some((Document::load(&p).ok()?.text("name").to_owned(), file_name(&p))))
        .collect()
}

impl PoiEditorWorkspace {
    fn use_settings(&mut self, settings: &ToolkitSettings) {
        if self.settings.as_ref().is_some_and(|old| old.paths == settings.paths) {
            return;
        }
        self.settings = Some(settings.clone());
        self.assets = None;
        self.available.clear();
        self.reading.retain(|_, state| !matches!(state, Reading::Absent | Reading::Failed(_)));
        self.scene.retry();
        self.revision += 1;
    }

    fn data_dir(&self) -> Option<PathBuf> {
        let paths = self.settings.as_ref()?.get_game_paths("fo4");
        let root = paths.get("root_dir").and_then(Value::as_str).filter(|r| !r.is_empty())?;
        Some(Path::new(root).join("Data"))
    }

    fn assets(&mut self) -> Arc<AssetContext> {
        if self.assets.is_none() {
            let mut assets = asset_context(self.settings.as_ref(), "fo4", None, None);
            let data = self.data_dir();
            assets.texture_dirs.extend(data.clone());
            for dir in self.added.iter().filter_map(|p| p.parent()).filter(|dir| Some(*dir) != data.as_deref()) {
                assets.texture_dirs.push(dir.to_owned());
                assets.archives.extend(archive_files(&[dir.to_owned()]));
            }
            self.assets = Some(Arc::new(assets));
        }
        self.assets.clone().expect("set above")
    }

    pub fn read(&mut self, path: &Path) {
        let name = file_name(path);
        let key = name.to_lowercase();
        if matches!(self.reading.get(&key), Some(Reading::Now | Reading::Done)) {
            return;
        }
        self.reading.insert(key, Reading::Now);
        let (path, done) = (path.to_owned(), self.plugins_read.0.clone());
        std::thread::spawn(move || {
            let _ = done.send((name, read_plugin(&path).map_err(|e| format!("{e:#}"))));
        });
    }

    pub fn add_plugin(&mut self, path: &Path) {
        if !self.added.contains(&path.to_owned()) {
            self.added.push(path.to_owned());
            self.assets = None;
            self.scene.retry();
        }
        self.reading.retain(|_, state| !matches!(state, Reading::Absent));
        self.read(path);
        self.revision += 1;
    }

    /// Reads every plugin the place uses, and the game's own.
    fn read_needed(&mut self) {
        if self.available.is_empty()
            && let Some(data) = self.data_dir()
        {
            self.available = plugins_in(&data);
        }
        for (name, rows) in self.plugins_read.1.try_iter().collect::<Vec<_>>() {
            let state = match rows {
                Ok(rows) => {
                    self.catalog.add(&name, rows);
                    Reading::Done
                }
                Err(err) => Reading::Failed(err),
            };
            self.reading.insert(name.to_lowercase(), state);
        }
        let mut needed: Vec<String> = vec![MASTER.to_lowercase()];
        for object in self.doc.objects() {
            let plugin = object.get("form").and_then(Value::as_str).and_then(|f| f.split(':').next()).unwrap_or("").to_lowercase();
            if !needed.contains(&plugin) {
                needed.push(plugin);
            }
        }
        for plugin in needed.into_iter().filter(|p| !p.is_empty()) {
            if self.reading.contains_key(&plugin) {
                continue;
            }
            let path = self.added.iter().chain(&self.available).find(|p| file_name(p).to_lowercase() == plugin).cloned();
            match path {
                Some(path) => self.read(&path),
                None => drop(self.reading.insert(plugin, Reading::Absent)),
            }
        }
    }

    pub fn busy(&self) -> bool {
        self.scene.reading() > 0 || self.reading.values().any(|r| matches!(r, Reading::Now))
    }

    fn recheck(&mut self) {
        let settled = self.reading.values().filter(|r| !matches!(r, Reading::Now)).count();
        let now = (self.revision, self.catalog.plugins.len(), settled);
        if self.stroke || self.checked == Some(now) {
            return;
        }
        self.checked = Some(now);
        let reading = &self.reading;
        self.problems = check(&self.doc, &self.catalog, |plugin| match reading.get(plugin) {
            Some(Reading::Done) => None,
            Some(Reading::Failed(err)) => Some(err.clone()),
            Some(Reading::Absent) => Some("its plugin is not in the game's folder; add it in the Objects panel".into()),
            _ => Some("its plugin is still being read".into()),
        });
        if self.doc.objects().is_empty() && self.path.is_none() && !self.dirty() {
            self.problems.clear();
        }
        if let Some(file) = self.names.get(self.doc.text("name")) {
            self.problems.push(Problem { error: false, object: None, text: format!("has the same name as {file}") });
        }
    }

    pub fn dirty(&self) -> bool {
        self.doc != self.saved
    }

    pub fn edit(&mut self, label: &str, change: impl FnOnce(&mut Document)) {
        let before = self.doc.clone();
        change(&mut self.doc);
        if self.doc == before {
            return;
        }
        if !self.stroke {
            self.undo.push(label, before);
            self.stroke = true;
            self.status.clear();
        }
        self.revision += 1;
    }

    pub fn step_back(&mut self, redo: bool) {
        let current = self.doc.clone();
        let restored = if redo { self.undo.redo_swap(current) } else { self.undo.undo_swap(current) };
        if let Some(doc) = restored {
            self.doc = doc;
            let count = self.doc.objects().len();
            self.selected.retain(|&i| i < count);
            (self.held, self.grab, self.stroke) = (None, None, false);
            self.status.clear();
            self.revision += 1;
        }
    }

    fn start(&mut self, doc: Document, path: Option<PathBuf>) {
        self.names = path.as_deref().map(names_beside).unwrap_or_default();
        (self.saved, self.doc, self.path) = (doc.clone(), doc, path);
        self.undo.clear();
        self.selected.clear();
        (self.held, self.grab, self.stroke, self.framed, self.checked) = (None, None, false, false, None);
        self.error.clear();
        self.status.clear();
        self.revision += 1;
    }

    pub fn open(&mut self, path: &Path) {
        match Document::load(path) {
            Ok(doc) => {
                self.start(doc, Some(path.to_owned()));
                self.status = format!("Opened {}", file_name(path));
            }
            Err(err) => self.error = format!("{err:#}"),
        }
    }

    fn ask(&mut self, pending: Pending) {
        if self.dirty() {
            self.pending = Some(pending);
        } else {
            self.go_on(pending);
        }
    }

    fn go_on(&mut self, pending: Pending) {
        match pending {
            Pending::New => self.start(Document::default(), None),
            Pending::Open(path) => self.open(&path),
            Pending::Overwrite(path) => drop(self.save_to(&path)),
        }
    }

    pub fn save_to(&mut self, path: &Path) -> Result<(), String> {
        let result = self.doc.save(path).map_err(|e| format!("{e:#}"));
        match &result {
            Ok(()) => {
                self.saved = self.doc.clone();
                self.path = Some(path.to_owned());
                self.names = names_beside(path);
                self.checked = None;
                self.recheck();
                let errors = self.problems.iter().filter(|p| p.error).count();
                self.error.clear();
                self.status = format!("Saved {}", path.display());
                if errors > 0 {
                    self.status += &format!(". The Problems panel lists {errors} errors to fix first");
                }
            }
            Err(err) => self.error = format!("Not saved: {err}"),
        }
        result
    }

    /// `Err` also where the user closed the file dialog.
    fn save(&mut self) -> Result<(), String> {
        match self.path.clone() {
            Some(_) if !self.dirty() => {
                self.status = "Nothing to save".into();
                Ok(())
            }
            Some(path) => self.save_to(&path),
            None => self.save_as(),
        }
    }

    fn save_as(&mut self) -> Result<(), String> {
        let (dir, name) = match &self.path {
            Some(path) => (path.parent().unwrap_or(Path::new("")).to_owned(), file_name(path)),
            None => (PathBuf::new(), default_file_name(self.doc.text("name"))),
        };
        let path = pick_save_file("Save location", FILTERS, ".json", &name, &dir.to_string_lossy()).ok_or("No file was chosen")?;
        self.save_to(&path)
    }

    fn choose_mod(&mut self) -> bool {
        let Some(dir) = pick_folder("Mod folder", &self.mod_dir) else { return false };
        self.mod_dir = dir.to_string_lossy().into_owned();
        true
    }

    pub fn save_to_mod(&mut self) {
        if self.mod_dir.is_empty() && !self.choose_mod() {
            return;
        }
        let name = self.path.as_deref().map_or_else(|| default_file_name(self.doc.text("name")), file_name);
        let target = locations_dir(Path::new(&self.mod_dir)).join(name);
        if target.exists() && self.path.as_deref() != Some(&target) {
            self.pending = Some(Pending::Overwrite(target));
        } else {
            let _ = self.save_to(&target);
        }
    }

    pub fn set_mod_dir(&mut self, dir: &Path) {
        self.mod_dir = dir.to_string_lossy().into_owned();
    }

    pub(crate) fn row_of(&self, index: usize) -> Option<&Row> {
        self.catalog.find(self.doc.objects().get(index)?.get("form")?.as_str()?)
    }

    pub(crate) fn select(&mut self, index: usize, add: bool) {
        if !add {
            self.selected = vec![index];
        } else if self.selected.contains(&index) {
            self.selected.retain(|&i| i != index);
        } else {
            self.selected.push(index);
        }
    }

    pub(crate) fn add_object(&mut self, row: usize, at: DVec3) {
        let row = self.catalog.row(row);
        let (form, id) = (row.form.clone(), row.id.clone());
        let mut object = Map::from_iter([("form".to_owned(), form.into()), ("offset".to_owned(), json!([0, 0, 0]))]);
        Pose { at, turn: [0.0; 3], scale: 1.0 }.write(&mut object);
        let mut new = 0..0;
        self.stroke = false;
        self.edit("Add object", |doc| new = doc.append([object.into()]));
        self.selected = new.collect();
        self.status = format!("Added {id}");
    }

    /// In the middle of the view, on whatever is there.
    pub(crate) fn add_in_view(&mut self, row: usize) {
        let camera = self.viewport.view.as_ref().map(|v| (v.camera.eye_position().as_dvec3(), v.camera.target.as_dvec3()));
        let at = camera.map_or(DVec3::ZERO, |(eye, target)| self.landing_at(row, eye, (target - eye).normalize_or_zero(), &[]));
        self.add_object(row, at);
    }

    fn root(&self) -> Option<&renderer::SceneNode> {
        self.viewport.view.as_ref()?.renderer.scene_root.as_ref()
    }

    fn snapped(&self, at: DVec3) -> DVec3 {
        let step = f64::from(self.snap_move);
        if step <= 0.0 { at } else { DVec3::new((at.x / step).round() * step, (at.y / step).round() * step, at.z) }
    }

    fn landing_at(&self, row: usize, origin: DVec3, direction: DVec3, skip: &[usize]) -> DVec3 {
        let hit = scene::pick(self.root(), origin, direction, skip).map_or(DVec3::ZERO, |(at, _)| at);
        let at = self.snapped(hit);
        let surface = scene::surface_below(self.root(), at + DVec3::Z * STEP_UP, skip);
        at.with_z(surface + rest_height(self.catalog.row(row), 1.0))
    }

    /// Writes poses as the scene shows them; one that is afloat goes back to counting from the surface.
    fn write_poses(&mut self, label: &str, poses: &[(usize, Pose)]) {
        let lift = water_lift(&self.doc);
        self.edit(label, |doc| {
            for &(index, mut pose) in poses {
                if doc.objects().get(index).is_some_and(|o| is_set(o, "afloat")) {
                    pose.at.z -= lift;
                }
                if let Some(object) = doc.object_mut(index) {
                    pose.write(object);
                }
            }
        });
    }

    fn selected_poses(&self) -> Vec<(usize, Pose)> {
        let poses = poses(&self.doc);
        self.selected.iter().filter_map(|&i| Some((i, *poses.get(i)?))).collect()
    }

    /// Sets each selected object on what is below it, the lowest first, so that a stack stays a stack.
    pub fn drop_selected(&mut self) {
        let mut chosen = self.selected_poses();
        chosen.sort_by(|a, b| a.1.at.z.total_cmp(&b.1.at.z));
        for (index, pose) in &mut chosen {
            let Some(row) = self.row_of(*index).cloned() else { continue };
            let b = bounds_of(&row, pose);
            let from = DVec3::new(pose.at.x, pose.at.y, b.low.z.max(0.0) + (b.size().z * 0.7).clamp(1.0, STEP_UP));
            pose.at.z = scene::surface_below(self.root(), from, &[*index]) + rest_height(&row, pose.scale);
            if let Some(root) = self.viewport.view.as_mut().and_then(|v| v.renderer.scene_root.as_mut()) {
                self.scene.move_object(root, *index, pose);
            }
        }
        self.stroke = false;
        self.write_poses("Drop to ground", &chosen);
    }

    pub fn duplicate_selected(&mut self) {
        let mut chosen = self.selected.clone();
        chosen.sort_unstable();
        let mut new = 0..0;
        self.stroke = false;
        self.edit("Duplicate", |doc| new = doc.duplicate(&chosen));
        self.selected = new.collect();
        // Beside the original, which it would otherwise hide.
        let moved: Vec<_> = self.selected_poses().into_iter().map(|(i, pose)| (i, Pose { at: pose.at + DVec3::X * 32.0, ..pose })).collect();
        self.write_poses("Duplicate", &moved);
    }

    pub fn delete_selected(&mut self) {
        let chosen = std::mem::take(&mut self.selected);
        let Some(&first) = chosen.iter().min() else { return };
        self.stroke = false;
        self.edit("Delete", |doc| doc.remove(&chosen));
        let shipped = self.path.is_some() && first < self.saved.objects().len() && first < self.doc.objects().len();
        self.status = if shipped {
            format!("Deleted {}. Objects from {first} on have new numbers, which saved games of players who have this file go by", chosen.len())
        } else {
            format!("Deleted {}", chosen.len())
        };
    }

    pub(crate) fn frame(&mut self, selection: bool) {
        let poses = poses(&self.doc);
        let [w, d] = scene::half_size(&self.doc);
        let (mut low, mut high) = (DVec3::new(-w, -d, 0.0), DVec3::new(w, d, 100.0));
        let chosen: Vec<Bounds> = self.selected.iter().filter_map(|&i| Some(bounds_of(self.row_of(i)?, poses.get(i)?))).collect();
        if selection && !chosen.is_empty() {
            low = chosen.iter().map(|b| b.low).reduce(DVec3::min).expect("not empty");
            high = chosen.iter().map(|b| b.high).reduce(DVec3::max).expect("not empty");
        }
        let Some(view) = self.viewport.view.as_mut() else { return };
        let radius = ((high - low).length() / 2.0).max(80.0) as f32;
        view.camera.frame_on_bounds(((low + high) / 2.0).as_vec3(), radius);
        view.camera.distance = radius * 1.9;
        view.camera.near = 4.0;
        view.camera.far = 60_000.0;
    }

    fn setup_viewport(&mut self, gpu: &GpuApi<'_>) {
        let mut handles = None;
        self.viewport.ensure(gpu, |view| {
            view.renderer.grid_visible = false;
            view.renderer.bg_color = [0.52, 0.62, 0.74];
            view.lighting.set_preset(ScenePreset::Outdoor);
            view.lighting.key_pitch = -50.0;
            (view.camera.azimuth, view.camera.elevation) = (-120.0, 25.0);
            let (overlay, below) = LinesOverlay::new(1.0, DrawStyle { depth_test: true, blend: true });
            view.renderer.overlays.push(overlay);
            let (overlay, above) = LinesOverlay::new(1.5, DrawStyle { depth_test: false, blend: true });
            view.renderer.overlays.push(overlay);
            handles = Some((below, above));
        });
        if handles.is_some() {
            self.lines = handles;
            let assets = self.assets();
            let view = self.viewport.view.as_mut().expect("created above");
            let device = view.gpu().clone();
            view.renderer.ensure_game_backend(&device, assets.game);
            view.renderer.update_default_env(&device, &assets);
        }
    }

    /// Brings the renderer up to date with the place.
    fn sync_scene(&mut self) {
        let assets = self.assets();
        let poses = poses(&self.doc);
        let rows = |i: usize| self.doc.objects()[i].get("form").and_then(Value::as_str).and_then(|f| self.catalog.find(f));
        let objects: Vec<(Option<&Row>, Pose)> = poses.iter().enumerate().map(|(i, pose)| (rows(i), *pose)).collect();
        let Some(view) = self.viewport.view.as_mut() else { return };
        let gpu = view.gpu().clone();
        let water = self.doc.text("kind") == "sea";
        self.scene.sync(&gpu, &mut view.renderer.scene_root, &objects, &assets, scene::player_spot(&self.doc), self.ground, water);
        view.renderer.selection = self.selected.last().map(|&i| Selection::new(scene::node_path(i)));
        if let Some((below, above)) = &self.lines {
            let chosen: Vec<Bounds> = self.selected.iter().filter_map(|&i| objects.get(i)).filter_map(|(row, pose)| Some(bounds_of((*row)?, pose))).collect();
            scene::grid(&mut below.borrow_mut(), &self.doc);
            scene::guides(&mut above.borrow_mut(), &self.doc, &chosen, self.landing.as_ref(), self.rooms);
        }
    }

    fn draw_viewport(&mut self, ui: &Ui, gpu: &mut GpuApi<'_>) {
        self.draw_tools(ui);
        self.setup_viewport(gpu);
        if !self.framed {
            self.frame(false);
            self.framed = true;
        }
        self.sync_scene();
        self.viewport.draw(ui, gpu, None, None);
        let ray = self.mouse_ray(ui);
        self.drive_drop(ui, ray);
        self.draw_labels(ui);
        let io = ui.io();
        if self.viewport.hovered && io.mouse_down(MouseButton::Right) && !io.key_alt()
            && let Some(view) = self.viewport.view.as_mut()
        {
            let [dx, dy] = io.mouse_delta();
            view.camera.orbit(dx, dy);
        }
        let on_handle = self.drive_gizmo(ui);
        self.drive_mouse(ui, ray, on_handle);
    }

    fn mouse_ray(&self, ui: &Ui) -> Option<(DVec3, DVec3)> {
        let camera = &self.viewport.view.as_ref()?.camera;
        let ([x, y], [w, h]) = (self.viewport.origin, self.viewport.size);
        let mouse = ui.io().mouse_pos();
        let (px, py) = (mouse[0] - x, mouse[1] - y);
        if !(0.0..w).contains(&px) || !(0.0..h).contains(&py) {
            return None;
        }
        let (origin, direction) = unproject_ray(px, py, w, h, &camera.view_matrix(), &camera.projection_matrix(w / h));
        Some((origin, direction.normalize_or_zero()))
    }

    /// An object dragged out of the list: shows where it would land, and adds it there.
    fn drive_drop(&mut self, ui: &Ui, ray: Option<(DVec3, DVec3)>) {
        use ui_kit::dear_app::imgui::DragDropTargetFlags;
        self.landing = None;
        let dropped = ui.drag_drop_target().is_some_and(|t| t.accept_payload_empty(PAYLOAD, DragDropTargetFlags::empty()).is_some());
        if let (Some(row), Some((origin, direction))) = (self.dragged, ray) {
            let at = self.landing_at(row, origin, direction, &[]);
            if dropped {
                self.add_object(row, at);
            } else {
                self.landing = Some(bounds_of(self.catalog.row(row), &Pose { at, turn: [0.0; 3], scale: 1.0 }));
            }
        }
        if !ui.is_mouse_down(MouseButton::Left) {
            self.dragged = None;
            self.landing = None;
        }
    }

    fn draw_labels(&self, ui: &Ui) {
        let Some(view) = self.viewport.view.as_ref() else { return };
        let (origin, size) = (Vec2::from(self.viewport.origin), Vec2::from(self.viewport.size));
        let view_proj = view.camera.projection_matrix(size.x / size.y.max(1.0)) * view.camera.view_matrix();
        let draw = ui.get_window_draw_list();
        let _clip = draw.push_clip_rect(origin.to_array(), (origin + size).to_array(), true);
        let label = |at: DVec3, color: [f32; 4], text: &str| {
            if let Some(p) = Labels::project(at.as_vec3(), view_proj, origin, size, ui.text_line_height()) {
                draw.add_text([p.x - ui.calc_text_size(text)[0] / 2.0, p.y], color, text);
            }
        };
        label(scene::front_tip(&self.doc), scene::FRONT, "Front");
        label(scene::player_spot(&self.doc) + DVec3::Z * 135.0, [0.85, 0.92, 1.0, 1.0], "Player");
        let at = (origin + Vec2::new(8.0, size.y - ui.text_line_height() * 2.0 - 12.0)).to_array();
        let reading = self.scene.reading();
        let line = if !self.error.is_empty() {
            self.error.clone()
        } else if reading > 0 {
            format!("Reading {reading} models")
        } else {
            self.status.clone()
        };
        let text = format!("{line}\nDrag: slide   Ctrl+click: add to selection   Right drag: turn view   Middle drag: move view   Wheel: zoom");
        draw.add_text([at[0] + 1.0, at[1] + 1.0], [0.0, 0.0, 0.0, 0.8], &text);
        draw.add_text(at, if self.error.is_empty() { [1.0; 4] } else { [1.0, 0.55, 0.5, 1.0] }, &text);
    }

    /// True while the cursor belongs to the handles or the view cube.
    fn drive_gizmo(&mut self, ui: &Ui) -> bool {
        let poses = self.selected_poses();
        let resting = poses.last().map(|(_, pose)| pose.matrix());
        let selected_world = self.held.as_ref().map(|h| h.to).or(resting).filter(|_| self.grab.as_ref().is_none_or(|g| !g.moving));
        let turning = self.gizmo.operation == Operation::ROTATE;
        let step = if turning { self.snap_turn } else if self.gizmo.operation == Operation::TRANSLATE { self.snap_move } else { 0.0 };
        self.gizmo.snap = (step > 0.0).then_some([step; 3]);
        let (origin, size) = (self.viewport.origin, self.viewport.size);
        let Some(view) = self.viewport.view.as_mut() else { return false };
        let input = GizmoInput {
            view: view.camera.view_matrix(),
            projection: view.camera.projection_matrix(size[0] / size[1].max(1.0)),
            viewport: [origin[0], origin[1], size[0], size[1]],
            selected_world,
            eye_from_target: view.camera.eye_position() - view.camera.target,
            distance: view.camera.distance,
        };
        let out = self.gizmo.draw(ui, &input);
        if let Some(orbit) = out.cube_orbit {
            view.camera.azimuth = orbit.azimuth_deg;
            view.camera.elevation = orbit.elevation_deg;
        }
        if let (Some(to), Some(from)) = (out.manipulated, resting) {
            let held = self.held.get_or_insert(Held { start: poses, from, to });
            held.to = to;
            let delta = held.to * held.from.inverse();
            let operation = self.gizmo.operation;
            let moved: Vec<_> = held.start.iter().map(|&(i, pose)| (i, transformed(pose, operation, delta))).collect();
            self.write_poses("Move object", &moved);
        }
        if !out.using {
            self.held = None;
        }
        let mouse = ui.io().mouse_pos();
        let on_cube = mouse[0] >= origin[0] + size[0] - CUBE_SIZE && mouse[1] <= origin[1] + CUBE_SIZE;
        out.using || on_cube || self.gizmo.manipulate_active && selected_world.is_some() && self.over_handles(mouse)
    }

    /// ImGuizmo does not say through our wrapper whether the cursor is over a handle, so this goes by its size on screen.
    fn over_handles(&self, mouse: [f32; 2]) -> bool {
        let (Some(view), Some((_, pose))) = (self.viewport.view.as_ref(), self.selected_poses().last().copied()) else { return false };
        let (origin, size) = (Vec2::from(self.viewport.origin), Vec2::from(self.viewport.size));
        let view_proj = view.camera.projection_matrix(size.x / size.y.max(1.0)) * view.camera.view_matrix();
        Labels::project(pose.at.as_vec3(), view_proj, origin, size, 0.0).is_some_and(|p| p.distance(Vec2::from(mouse)) < size.min_element() * 0.12)
    }

    fn drive_mouse(&mut self, ui: &Ui, ray: Option<(DVec3, DVec3)>, on_handle: bool) {
        let io = ui.io();
        if !ui.is_mouse_down(MouseButton::Left) {
            self.grab = None;
        }
        let Some((origin, direction)) = ray else { return };
        if self.viewport.hovered && !on_handle && !io.key_alt() && ui.is_mouse_clicked(MouseButton::Left) {
            match scene::pick(self.root(), origin, direction, &[]) {
                Some((at, Some(index))) => {
                    if io.key_ctrl() {
                        return self.select(index, true);
                    }
                    if !self.selected.contains(&index) {
                        self.select(index, false);
                    }
                    self.grab = Some(Grab { mouse: io.mouse_pos(), start: self.selected_poses(), at, moving: false });
                }
                _ if !io.key_ctrl() => self.selected.clear(),
                _ => {}
            }
        }
        let Some(grab) = &mut self.grab else { return };
        grab.moving |= Vec2::from(grab.mouse).distance(Vec2::from(io.mouse_pos())) > DRAG_START_PX;
        if grab.moving {
            let (start, at) = (grab.start.clone(), grab.at);
            self.slide(&start, at, origin, direction);
        }
    }

    /// Moves the selection along with the cursor: over the surfaces under it, or level with where it was taken hold of.
    fn slide(&mut self, start: &[(usize, Pose)], taken: DVec3, origin: DVec3, direction: DVec3) {
        let Some(&(lead, lead_pose)) = start.last() else { return };
        let skip: Vec<usize> = start.iter().map(|(i, _)| *i).collect();
        let hit = if self.on_surface {
            scene::pick(self.root(), origin, direction, &skip).map(|(at, _)| at)
        } else {
            let along = (taken.z - origin.z) / direction.z;
            (along.is_finite() && along > 0.0).then(|| origin + direction * along)
        };
        // Near the horizon a pixel is a mile.
        let Some(hit) = hit.filter(|h| h.truncate().length() < 12_000.0) else { return };
        let mut to = self.snapped(lead_pose.at + (hit - taken).with_z(0.0));
        if self.on_surface {
            let rest = self.row_of(lead).map_or(0.0, |row| rest_height(row, lead_pose.scale));
            to.z = scene::surface_below(self.root(), to.with_z(hit.z + STEP_UP), &skip) + rest;
        }
        let by = to - lead_pose.at;
        let moved: Vec<_> = start.iter().map(|&(i, pose)| (i, Pose { at: pose.at + by, ..pose })).collect();
        self.write_poses("Move object", &moved);
    }

    fn draw_tools(&mut self, ui: &Ui) {
        for (label, operation) in [("Move (W)", Operation::TRANSLATE), ("Turn (E)", Operation::ROTATE), ("Scale (R)", Operation::SCALE_UNIFORM)] {
            if ui.radio_button(label, self.gizmo.manipulate_active && self.gizmo.operation == operation) {
                self.gizmo.set_operation(operation);
            }
            ui.same_line();
        }
        let mut own = self.gizmo.mode == Mode::Local;
        if ui.checkbox("Object's own axes", &mut own) {
            self.gizmo.set_mode(if own { Mode::Local } else { Mode::World });
        }
        ui.same_line();
        snap_combo(ui, "Grid", &mut self.snap_move, &[0.0, 1.0, 8.0, 16.0, 32.0, 64.0, 128.0, 256.0]);
        ui.same_line();
        snap_combo(ui, "Angle", &mut self.snap_turn, &[0.0, 5.0, 15.0, 45.0, 90.0]);
        ui.checkbox("Slide over surfaces", &mut self.on_surface);
        ui.same_line();
        {
            let _off = ui.begin_disabled_with_cond(self.selected.is_empty());
            if ui.button("Drop to ground (End)") {
                self.drop_selected();
            }
        }
        ui.same_line();
        ui.checkbox("Ground", &mut self.ground);
        ui.same_line();
        ui.checkbox("Rooms", &mut self.rooms);
    }

    fn keys(&mut self, ui: &Ui) {
        let io = ui.io();
        if io.want_text_input() || self.pending.is_some() {
            return;
        }
        let pressed = |key| ui.is_key_pressed(key);
        if io.key_ctrl() {
            if pressed(Key::Z) {
                self.step_back(io.key_shift());
            } else if pressed(Key::Y) {
                self.step_back(true);
            } else if pressed(Key::S) {
                let _ = self.save();
            } else if pressed(Key::D) {
                self.duplicate_selected();
            } else if pressed(Key::A) {
                self.selected = (0..self.doc.objects().len()).collect();
            }
            return;
        }
        for (key, operation) in [(Key::W, Operation::TRANSLATE), (Key::E, Operation::ROTATE), (Key::R, Operation::SCALE_UNIFORM)] {
            if pressed(key) {
                self.gizmo.set_operation(operation);
            }
        }
        if pressed(Key::Escape) {
            if self.gizmo.manipulate_active {
                self.gizmo.deactivate_manipulate();
            } else {
                self.selected.clear();
            }
        }
        if pressed(Key::Delete) {
            self.delete_selected();
        }
        if pressed(Key::End) {
            self.drop_selected();
        }
        if pressed(Key::F) {
            self.frame(true);
        }
        if pressed(Key::Home) {
            self.frame(false);
        }
    }

    fn draw_pending(&mut self, ui: &Ui) {
        const ID: &str = "Location##poi_pending";
        let Some(pending) = self.pending.clone() else { return };
        ui.open_popup(ID);
        let Some(_popup) = ui.begin_modal_popup_config(ID).flags(WindowFlags::ALWAYS_AUTO_RESIZE).begin() else { return };
        let done = if let Pending::Overwrite(path) = &pending {
            ui.text(format!("{} is there already. Replace it with this place?", path.display()));
            if ui.button("Replace") {
                self.go_on(pending.clone());
                true
            } else {
                false
            }
        } else {
            ui.text(format!("\"{}\" has changes that are not saved.", self.doc.text("name")));
            let save = ui.button("Save");
            ui.same_line();
            let discard = ui.button("Discard");
            let go = discard || save && self.save().is_ok();
            if go {
                self.go_on(pending.clone());
            }
            go
        };
        ui.same_line();
        if ui.button("Cancel") || done {
            self.pending = None;
            ui.close_current_popup();
        }
    }
}

fn transformed(pose: Pose, operation: Operation, delta: Mat4) -> Pose {
    let whole = Pose::from_matrix(delta * pose.matrix());
    // Each handle changes only what it is for, so no other number picks up noise.
    if operation == Operation::TRANSLATE {
        Pose { at: whole.at, ..pose }
    } else if operation == Operation::ROTATE {
        Pose { scale: pose.scale, ..whole }
    } else {
        Pose { turn: pose.turn, ..whole }
    }
}

fn snap_combo(ui: &Ui, label: &str, value: &mut f32, steps: &[f32]) {
    let shown = |step: f32| if step == 0.0 { "off".to_owned() } else { step.to_string() };
    ui.set_next_item_width(ui.text_line_height() * 5.0);
    if let Some(_combo) = ui.begin_combo(label, shown(*value)) {
        for &step in steps {
            if ui.selectable_config(shown(step)).selected(*value == step).build() {
                *value = step;
            }
        }
    }
}

impl Workspace for PoiEditorWorkspace {
    fn id(&self) -> &str {
        "poi_editor"
    }
    fn name(&self) -> &str {
        "POI Editor"
    }
    fn icon(&self) -> &str {
        "POI"
    }
    fn dock_windows(&self) -> Vec<DockWindow> {
        [
            (VIEWPORT, DockSlot::Main),
            (OBJECTS, DockSlot::Left),
            (CONTENTS, DockSlot::LeftBottom),
            (PLACE, DockSlot::Right),
            (OBJECT, DockSlot::Right),
            (PROBLEMS, DockSlot::Bottom),
        ]
        .into_iter()
        .map(|(label, slot)| DockWindow { label: label.into(), slot, visible_by_default: true })
        .collect()
    }
    fn window_flags(&self, label: &str) -> WindowFlags {
        if label == VIEWPORT { WindowFlags::NO_SCROLLBAR | WindowFlags::NO_SCROLL_WITH_MOUSE } else { WindowFlags::empty() }
    }
    fn draw_menu(&mut self, ui: &Ui) {
        if let Some(_menu) = ui.begin_menu("File") {
            if ui.menu_item("New") {
                self.ask(Pending::New);
            }
            if ui.menu_item("Open...") {
                let dir = self.path.as_deref().and_then(Path::parent).map(|d| d.to_string_lossy().into_owned());
                if let Some(path) = pick_file("Open location", FILTERS, &dir.unwrap_or_default()) {
                    self.ask(Pending::Open(path));
                }
            }
            ui.separator();
            if ui.menu_item_enabled_selected("Save", Some("Ctrl+S"), false, true) {
                let _ = self.save();
            }
            if ui.menu_item("Save as...") {
                let _ = self.save_as();
            }
            let folder = file_name(Path::new(&self.mod_dir));
            let label = if folder.is_empty() { "Save to mod folder...".to_owned() } else { format!("Save to mod folder {folder}") };
            if ui.menu_item(label) {
                self.save_to_mod();
            }
            if ui.menu_item("Choose mod folder...") {
                self.choose_mod();
            }
        }
        if let Some(_menu) = ui.begin_menu("Edit") {
            if ui.menu_item_enabled_selected("Undo", Some("Ctrl+Z"), false, self.undo.can_undo()) {
                self.step_back(false);
            }
            if ui.menu_item_enabled_selected("Redo", Some("Ctrl+Y"), false, self.undo.can_redo()) {
                self.step_back(true);
            }
            ui.separator();
            let some = !self.selected.is_empty();
            if ui.menu_item_enabled_selected("Duplicate", Some("Ctrl+D"), false, some) {
                self.duplicate_selected();
            }
            if ui.menu_item_enabled_selected("Delete", Some("Del"), false, some) {
                self.delete_selected();
            }
            if ui.menu_item_enabled_selected("Drop to ground", Some("End"), false, some) {
                self.drop_selected();
            }
        }
    }
    fn draw(&mut self, ui: &Ui) -> anyhow::Result<()> {
        if !ui.is_any_item_active() && !ui.is_mouse_down(MouseButton::Left) {
            self.stroke = false;
        }
        self.keys(ui);
        self.read_needed();
        self.recheck();
        self.draw_pending(ui);
        Ok(())
    }
    fn draw_window(&mut self, ui: &Ui, label: &str) -> anyhow::Result<()> {
        match label {
            OBJECTS => self.draw_objects(ui),
            CONTENTS => self.draw_contents(ui),
            PLACE => self.draw_place(ui),
            OBJECT => self.draw_selected(ui),
            PROBLEMS => self.draw_problems(ui),
            VIEWPORT => ui.text_disabled("The scene needs a graphics card"),
            _ => {}
        }
        Ok(())
    }
    fn draw_window_gpu(&mut self, ui: &Ui, label: &str, gpu: &mut GpuApi<'_>) -> anyhow::Result<()> {
        if label == VIEWPORT {
            self.draw_viewport(ui, gpu);
            return Ok(());
        }
        self.draw_window(ui, label)
    }
    fn user_guide(&self) -> Option<UserGuide> {
        UserGuide::from_body(self.name(), self.id(), GUIDE)
    }
    fn open_file(&mut self, path: &Path) -> anyhow::Result<bool> {
        if !path.extension().is_some_and(|e| e.eq_ignore_ascii_case("json")) {
            return Ok(false);
        }
        self.ask(Pending::Open(path.to_owned()));
        Ok(true)
    }
    fn handle_file_drop(&mut self, paths: &[PathBuf], _pos: [f32; 2]) -> bool {
        paths.first().is_some_and(|path| self.open_file(path).unwrap_or(false))
    }
    fn exit_state(&self) -> Option<u64> {
        Some(self.revision << 1 | u64::from(self.dirty()))
    }
    fn confirm_exit(&mut self, ui: &Ui) -> ExitVote {
        const ID: &str = "Unsaved location##poi_quit";
        if !self.exit_popup {
            let (vote, _) = exit_vote(self.dirty(), None, || Ok(()));
            if vote != ExitVote::Waiting {
                return vote;
            }
            self.exit_popup = true;
            ui.open_popup(ID);
        }
        let (dirty, name) = (self.dirty(), self.doc.text("name").to_owned());
        let mut error = self.exit_error.take();
        let vote = draw_exit_modal(ui, ID, "Save your changed location before quitting?", &[name], &mut error, true, |choice| {
            exit_vote(dirty, choice, || self.save())
        });
        self.exit_error = error;
        self.exit_popup = vote == ExitVote::Waiting;
        vote
    }
    fn reset_exit_confirmation(&mut self) {
        self.exit_popup = false;
    }
    fn sync_settings(&mut self, settings: &mut ToolkitSettings) -> bool {
        self.use_settings(settings);
        false
    }
    fn settings_defaults(&self) -> Map<String, Value> {
        Map::from_iter([("mod_dir".to_owned(), "".into()), ("plugins".to_owned(), json!([]))])
    }
    fn apply_settings(&mut self, settings: &Map<String, Value>) {
        if let Some(dir) = settings.get("mod_dir").and_then(Value::as_str) {
            self.mod_dir = dir.to_owned();
        }
        let plugins = settings.get("plugins").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str);
        self.added = plugins.map(PathBuf::from).filter(|p| p.is_file()).collect();
        self.assets = None;
    }
    fn collect_settings(&self) -> Map<String, Value> {
        let plugins: Vec<_> = self.added.iter().map(|p| p.to_string_lossy()).collect();
        Map::from_iter([("mod_dir".to_owned(), self.mod_dir.as_str().into()), ("plugins".to_owned(), json!(plugins))])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_place_goes_where_the_game_looks_for_it() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(locations_dir(dir.path()), dir.path().join(LOCATIONS));
        std::fs::create_dir(dir.path().join("data")).unwrap();
        assert_eq!(locations_dir(dir.path()), dir.path().join("data").join(LOCATIONS));
        let already = dir.path().join("f4se").join("plugins").join("FusionWorld").join("locations");
        assert_eq!(locations_dir(&already), already);
        assert_eq!(default_file_name("Scavenger's Lean-To"), "ScavengersLeanTo.json");
        assert_eq!(default_file_name("?"), "NewPlace.json");
    }

    #[test]
    fn saving_to_a_mod_asks_before_it_replaces_another_place() {
        let dir = tempfile::tempdir().unwrap();
        let mut ws = PoiEditorWorkspace::default();
        ws.set_mod_dir(dir.path());
        ws.save_to_mod();
        let file = dir.path().join(LOCATIONS).join("NewPlace.json");
        assert_eq!(ws.path.as_deref(), Some(file.as_path()));
        let mut other = PoiEditorWorkspace::default();
        other.set_mod_dir(dir.path());
        other.edit("Weight", |doc| doc.set("weight", Some(9.into())));
        other.save_to_mod();
        assert!(matches!(&other.pending, Some(Pending::Overwrite(path)) if *path == file));
        assert!(Document::load(&file).unwrap().root.get("weight").is_none());
    }

    #[test]
    fn a_drag_is_one_step_back() {
        let mut ws = PoiEditorWorkspace::default();
        ws.edit("Add", |doc| drop(doc.append([json!({"form": "Fallout4.esm:000001", "offset": [0, 0, 0]})])));
        ws.stroke = false;
        ws.selected = vec![0];
        for x in [5.0, 9.0] {
            ws.write_poses("Move object", &[(0, Pose { at: DVec3::new(x, 0.0, 0.0), turn: [0.0; 3], scale: 1.0 })]);
        }
        assert_eq!(ws.doc.objects()[0]["offset"], json!([9, 0, 0]));
        ws.step_back(false);
        assert_eq!(ws.doc.objects()[0]["offset"], json!([0, 0, 0]));
        ws.step_back(true);
        assert_eq!(ws.doc.objects()[0]["offset"], json!([9, 0, 0]));
        (0..2).for_each(|_| ws.step_back(false));
        assert!(!ws.dirty() && ws.selected.is_empty());
    }

    #[test]
    fn handles_change_only_what_they_are_for() {
        let pose = Pose { at: DVec3::new(10.0, 0.0, 0.0), turn: [3.0, 4.0, 200.0], scale: 1.25 };
        let moved = transformed(pose, Operation::TRANSLATE, Mat4::from_translation(glam::Vec3::Y * 7.0));
        assert_eq!((moved.turn, moved.scale, moved.at.y), (pose.turn, 1.25, 7.0));
        let turned = transformed(Pose { turn: [0.0, 0.0, 200.0], ..pose }, Operation::ROTATE, Mat4::from_rotation_z(-std::f32::consts::FRAC_PI_2));
        assert!((turned.at - DVec3::new(0.0, -10.0, 0.0)).length() < 1e-4 && turned.scale == 1.25);
        assert!((turned.turn[2].rem_euclid(360.0) - 290.0).abs() < 1e-3);
    }
}
