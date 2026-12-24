use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};

use dear_imguizmo::{Mode, Operation};
use glam::{DVec3, Mat4, Vec2, Vec3};
use mesh_workspace::MeshViewport;
use mesh_workspace::texture_dirs::{archive_files, asset_context};
use mesh_workspace::lines::{LinesHandle, LinesOverlay};
use mesh_workspace::viewport::PickMesh;
use mk_core::settings::ToolkitSettings;
use nif_core::model::NifFile;
use nif_core::vehicle_cut::{Preview, Spec, preview};
use renderer::overlay::connect_point::{LABEL_COLOR, LABEL_SELECTED_COLOR};
use renderer::overlay::{DrawStyle, Labels};
use renderer::picking::{MeshPicker, Triangle};
use renderer::scene::SceneNode;
use renderer::texture::ResolvedTexture;
use renderer::{AssetContext, OrbitCamera, RenderMode, TextureCache, rebuild_scene_from_nif, update_world_transforms};
use serde_json::{Map, Value, json};
use toolkit_shell::dock::{DockSlot, DockWindow};
use toolkit_shell::user_guide::UserGuide;
use toolkit_shell::workspace::Workspace;
use ui_kit::dear_app::GpuApi;
use ui_kit::dear_app::imgui::{Key, MouseButton, StyleColor, TreeNodeFlags, Ui, WindowFlags};
use ui_kit::dialogs::{pick_file, pick_folder, pick_save_file};
use ui_kit::gizmo::{CUBE_SIZE, GizmoInput, GizmoManager, GizmoOutput};
use ui_kit::widgets::{action_button, begin_form, path_row, scaled, semantic_color, tooltip};

use crate::catalog::{Action, CATALOG, CatalogEditor, add_seat, catalogs_near, seat_cushions, seat_guides};
use crate::derive::{Derived, derive};
use crate::draw::{FRONT, SolidHandle, SolidOverlay, front_arrow, guides, highlight, model_triangles, part_colour, point_guides, wire};
use crate::export::{blender_fbx, export, fbx_game_scale, source_bytes};
use crate::layout::{button_width, check_width, flow, header, noted_list, row, row_before};
use crate::fit::{bounds, fit_gun, fit_hinge, fit_screw, fit_steering, fit_turret_ring, fit_wheel, pieces};
use crate::plugin::PluginTarget;
use crate::points::{self, ModPoint, OwnPoint};
use crate::project::{Aim, GUN, Hinge, Middles, Part, Project, Region, STEERING, Screw, ScrewMark, Steering, Surface, SurfaceMark, TURRET, TankPart};
use crate::select::{self, lasso, rectangle};

pub const VIEWPORT: &str = "Viewport##vehicle_maker";
pub const STEPS: &str = "Vehicle##vehicle_maker";
pub const PART: &str = "Part##vehicle_maker";
pub const SHAPES: &str = "Shapes##vehicle_maker";
pub const POINTS: &str = "Mod points##vehicle_maker";
const POINT_MODELS: &str = "vehicle_maker_points";
/// How far a lost pick or a mirrored one may be from the triangle it snaps to (game units).
const SNAP_REACH: f64 = 2.0;
/// A dropped piece's box reaches this far past it, so float noise keeps every vertex inside.
const DROP_PAD: f64 = 0.1;
const HANDLE_PX: f32 = 8.0;
const GUIDE: &str = include_str!("guide.md");
const MODEL_FILTERS: &[(&str, &str)] = &[("Models", "*.nif;*.fbx"), ("All files", "*.*")];
const PROJECT_FILTERS: &[(&str, &str)] = &[("Vehicle Maker project", "*.json"), ("All files", "*.*")];
const PLUGIN_FILTERS: &[(&str, &str)] = &[("Plugins", "*.esp;*.esl;*.esm"), ("All files", "*.*")];
const FBX_FILTERS: &[(&str, &str)] = &[("FBX", "*.fbx"), ("All files", "*.*")];
const UNDO_DEPTH: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PartKind {
    General,
    Wheel,
    Steering,
    Spinner,
    Surface(Surface),
    Tank(TankPart),
}

impl PartKind {
    fn of(part: &Part) -> Self {
        if matches!(part.region, Region::Wheel { .. }) {
            Self::Wheel
        } else if part.name == STEERING {
            Self::Steering
        } else if let Some(kind) = part.tank {
            Self::Tank(kind)
        } else if let Some(mark) = part.surface {
            Self::Surface(mark.kind)
        } else if part.screw.is_some() {
            Self::Spinner
        } else {
            Self::General
        }
    }

    fn choices(project: &Project) -> Vec<Self> {
        let mut kinds = vec![Self::General, Self::Wheel, Self::Steering, Self::Tank(TankPart::Turret), Self::Tank(TankPart::Gun)];
        if project.is_boat() || project.is_plane() || project.is_rotorcraft() {
            kinds.push(Self::Spinner);
        }
        if project.is_plane() {
            kinds.extend(Surface::ALL.map(Self::Surface));
        }
        if project.is_tank() {
            kinds.push(Self::Tank(TankPart::Track));
        }
        kinds
    }

    fn label(self, project: &Project) -> &'static str {
        match self {
            Self::General => "General",
            Self::Wheel => "Wheel",
            Self::Steering => "Steering wheel",
            Self::Spinner if project.is_rotorcraft() => "Rotor",
            Self::Spinner if project.is_plane() => "Propeller",
            Self::Spinner => "Screw",
            Self::Surface(kind) => kind.label(),
            Self::Tank(TankPart::Turret) => "Turret",
            Self::Tank(TankPart::Gun) => "Gun",
            Self::Tank(TankPart::Track) => "Track link",
        }
    }

    fn has_pivot(self) -> bool {
        !matches!(self, Self::Wheel | Self::Tank(TankPart::Track))
    }

    fn fixed_name(self) -> Option<&'static str> {
        match self {
            Self::Steering => Some(STEERING),
            Self::Tank(TankPart::Turret) => Some(TURRET),
            Self::Tank(TankPart::Gun) => Some(GUN),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tool {
    Look,
    Piece,
    Paint,
    Lasso,
    Wheel,
    Slice,
    Drop,
    Seat,
    Passenger,
    Lamp,
    Points,
    Pivot,
}

impl Tool {
    const ALL: [Tool; 12] = [
        Tool::Look,
        Tool::Piece,
        Tool::Paint,
        Tool::Lasso,
        Tool::Wheel,
        Tool::Slice,
        Tool::Drop,
        Tool::Seat,
        Tool::Passenger,
        Tool::Lamp,
        Tool::Points,
        Tool::Pivot,
    ];
    const KEYS: [Key; 10] = [Key::Key1, Key::Key2, Key::Key3, Key::Key4, Key::Key5, Key::Key6, Key::Key7, Key::Key8, Key::Key9, Key::Key0];

    fn label(self) -> &'static str {
        match self {
            Tool::Look => "Look",
            Tool::Piece => "Select piece",
            Tool::Paint => "Paint",
            Tool::Lasso => "Lasso",
            Tool::Wheel => "Quick wheel",
            Tool::Slice => "Slice",
            Tool::Drop => "Delete",
            Tool::Seat => "Seat",
            Tool::Passenger => "Passenger",
            Tool::Lamp => "Headlamp",
            Tool::Points => "Mod points",
            Tool::Pivot => "Move pivot",
        }
    }

    fn tip(self) -> &'static str {
        match self {
            Tool::Look => "Click to inspect a triangle and select its part.",
            Tool::Piece => "Click a piece to select it, then choose a part type. Shift+click to add or remove pieces.",
            Tool::Paint => "Drag to paint a part. Shift erases. Use New part to start another selection.",
            Tool::Lasso => "Drag around a part. Shift removes triangles. Use New part to start another selection.",
            Tool::Wheel => "Click each loose tyre to fit a wheel. For a partial selection, paint it first and choose Wheel.",
            Tool::Slice => "Click where the cut goes: the selected part (or a new one) takes the side behind the plane; drag its handle to move it.",
            Tool::Drop => "Click a piece to delete it from the model (with any piece inside its box); Shift+click a deleted spot brings it back.",
            Tool::Seat => "Click the top of the driver's cushion.",
            Tool::Passenger => "Click the top of a passenger's cushion: a seat in the catalog entry.",
            Tool::Lamp => "Click the middle of a headlamp's glass.",
            Tool::Points => "Click where the point picked in the Mod points window goes: its part's origin. Its R or L partner mirrors across X.",
            Tool::Pivot => "Drag an arrow to move the rotation point. Esc returns to Select piece.",
        }
    }

    fn cap(self) -> &'static str {
        let k = Tool::ALL.iter().position(|&t| t == self).expect("listed");
        ["1", "2", "3", "4", "5", "6", "7", "8", "9", "0"].get(k).copied().unwrap_or("")
    }

    fn key(self) -> String {
        let cap = self.cap();
        if cap.is_empty() { String::new() } else { format!(" [{cap}]") }
    }
}

struct Picking {
    picker: MeshPicker,
    vertices: Vec<[f32; 3]>,
    triangles: Vec<Triangle>,
    origin: Vec<(usize, usize)>,
    middles: Vec<DVec3>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Grip {
    Plane(usize),
    /// A box and the index of its side in `[x0, x1, y0, y1, z0, z1]`.
    BoxSide(usize, usize),
    Centre(usize),
    Radius,
    Width,
}

struct Handle {
    at: DVec3,
    axis: DVec3,
    grip: Grip,
}

pub struct VehicleMakerWorkspace {
    project: Project,
    project_path: Option<PathBuf>,
    source: Option<Arc<Vec<u8>>>,
    preview: Option<Preview>,
    error: String,
    job: Option<Receiver<Result<Preview, String>>>,
    /// The spec the shown (or coming) preview was made from; a different one asks for another.
    previewed: String,
    middles: Middles,
    picking: Option<Picking>,
    model_dirty: bool,
    /// Set by a paint stroke: redraw the colours only, not the mesh.
    recolour: bool,
    /// Paint shown on the preview since the coming one's spec was taken, put on it again when it lands.
    painted: Vec<(Vec<(usize, usize)>, String, bool)>,
    viewport: MeshViewport,
    solid: Option<SolidHandle>,
    lines: Option<LinesHandle>,
    framed: bool,
    tool: Tool,
    selected: Option<usize>,
    focus_part: bool,
    brush: f32,
    slice_axis: usize,
    slice_flip: bool,
    undo: Vec<Project>,
    redo: Vec<Project>,
    stroke: bool,
    out_dir: String,
    status: String,
    settings: Option<ToolkitSettings>,
    /// None: the parts in flat colours only; else the model as the renderer draws it in that mode.
    view_mode: Option<RenderMode>,
    part_colours: bool,
    backfaces: bool,
    assets: Option<AssetContext>,
    textures: TextureCache,
    scene_dirty: bool,
    /// Built off the UI thread (archive textures take seconds); returns the texture cache it borrowed.
    scene_job: Option<Receiver<(Result<SceneNode, String>, TextureCache)>>,
    extent: Option<([f64; 3], [f64; 3])>,
    hidden: HashSet<String>,
    isolate: bool,
    wire: bool,
    labels: bool,
    wire_lines: Option<LinesHandle>,
    highlight: Option<SolidHandle>,
    /// The shape and piece (or triangle) the highlight shows.
    hover_shown: Option<(usize, usize)>,
    /// Per shape: its loose pieces and each triangle's piece, built on first use.
    pieces: HashMap<usize, (Vec<Vec<usize>>, Vec<usize>)>,
    /// Every preview triangle's middle, to tell which picks a cut moved.
    index: Option<select::Middles>,
    /// Shown shapes, vertices and triangles.
    counts: (usize, usize, usize),
    lasso: Vec<Vec2>,
    lasso_rect: bool,
    lasso_through: bool,
    slice_face: bool,
    grab: Option<Grip>,
    derived: Option<Derived>,
    /// An existing plugin the FURN goes into; none = a new plugin.
    target: Option<PluginTarget>,
    catalog: CatalogEditor,
    point: Option<String>,
    point_mirror: bool,
    new_point: String,
    /// B21_Vehicles' mod folder, read for the part models where the game's data lacks them.
    parts_dir: String,
    /// Each part model's scene, none where it could not be read.
    part_scenes: HashMap<String, Option<SceneNode>>,
    part_textures: TextureCache,
    parts_job: Option<Receiver<(Vec<(String, Option<SceneNode>)>, TextureCache)>>,
    /// The part models as last hung in the scene: model, transform and whether it was read.
    points_drawn: Vec<(String, Mat4, bool)>,
    gizmo: GizmoManager,
    gizmo_held: bool,
}

impl Default for VehicleMakerWorkspace {
    fn default() -> Self {
        Self {
            project: Project::default(),
            project_path: None,
            source: None,
            preview: None,
            error: String::new(),
            job: None,
            previewed: String::new(),
            middles: Middles::new(),
            picking: None,
            model_dirty: false,
            recolour: false,
            painted: Vec::new(),
            viewport: MeshViewport::default(),
            solid: None,
            lines: None,
            framed: false,
            tool: Tool::Piece,
            selected: None,
            focus_part: false,
            brush: 6.0,
            slice_axis: 1,
            slice_flip: false,
            undo: Vec::new(),
            redo: Vec::new(),
            stroke: false,
            out_dir: String::new(),
            status: "Open a NIF or FBX to start.".into(),
            settings: None,
            view_mode: Some(RenderMode::Textured),
            part_colours: true,
            backfaces: false,
            assets: None,
            textures: TextureCache::default(),
            scene_dirty: false,
            scene_job: None,
            extent: None,
            hidden: HashSet::new(),
            isolate: false,
            wire: false,
            labels: true,
            wire_lines: None,
            highlight: None,
            hover_shown: None,
            pieces: HashMap::new(),
            index: None,
            counts: (0, 0, 0),
            lasso: Vec::new(),
            lasso_rect: false,
            lasso_through: false,
            slice_face: false,
            grab: None,
            derived: None,
            target: None,
            catalog: CatalogEditor::default(),
            point: None,
            point_mirror: true,
            new_point: String::new(),
            parts_dir: String::new(),
            part_scenes: HashMap::new(),
            part_textures: TextureCache::default(),
            parts_job: None,
            points_drawn: Vec::new(),
            gizmo: {
                let mut gizmo = GizmoManager::default();
                gizmo.set_mode(Mode::World);
                gizmo
            },
            gizmo_held: false,
        }
    }
}

pub fn workspace(settings: &ToolkitSettings) -> Box<dyn Workspace> {
    let mut ws = VehicleMakerWorkspace { settings: Some(settings.clone()), ..VehicleMakerWorkspace::default() };
    ws.apply_settings(&settings.get_workspace_settings("vehicle_maker"));
    Box::new(ws)
}

impl VehicleMakerWorkspace {
    fn remember(&mut self) {
        self.undo.push(self.project.clone());
        if self.undo.len() > UNDO_DEPTH {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    fn step_back(&mut self, redo: bool) {
        let (from, to) = if redo { (&mut self.redo, &mut self.undo) } else { (&mut self.undo, &mut self.redo) };
        if let Some(state) = from.pop() {
            to.push(std::mem::replace(&mut self.project, state));
            self.selected = self.selected.filter(|&k| k < self.project.parts.len());
            self.isolate &= self.selected.is_some();
            self.model_dirty = true;
            self.previewed.clear();
            self.painted.clear();
        }
    }

    fn open_model(&mut self, path: &Path) {
        let mut project = Project { source: path.to_string_lossy().into_owned(), ..Project::default() };
        project.vehicle = self.project.vehicle.clone();
        if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("fbx"))
            && let Ok(scale) = fbx_game_scale(path)
        {
            project.scale = scale;
        }
        self.set_project(project, None);
    }

    fn set_project(&mut self, project: Project, path: Option<PathBuf>) {
        match source_bytes(&project) {
            Ok(bytes) => {
                self.source = Some(Arc::new(bytes));
                self.status = format!("Opened {}", project.source);
            }
            Err(err) => {
                self.source = None;
                self.status = format!("Could not read the model: {err:#}");
            }
        }
        self.project = project;
        self.project_path = path;
        self.preview = None;
        self.assets = None;
        self.extent = None;
        self.previewed.clear();
        self.selected = None;
        self.isolate = false;
        self.tool = Tool::Piece;
        self.focus_part = false;
        self.undo.clear();
        self.redo.clear();
        self.framed = false;
        self.hidden.clear();
    }

    fn update_preview(&mut self) {
        if let Some(rx) = &self.job
            && let Ok(result) = rx.try_recv()
        {
            self.job = None;
            match result {
                Ok(preview) => {
                    self.error.clear();
                    // Painting changes only the parts, not the mesh the renderer draws.
                    let same = self.preview.as_ref().is_some_and(|shown| same_mesh(shown, &preview));
                    self.preview = Some(preview);
                    if same {
                        for (triangles, name, erase) in std::mem::take(&mut self.painted) {
                            self.show_paint(&triangles, &name, erase);
                        }
                    }
                    self.pieces.clear();
                    self.hover_shown = None;
                    self.model_dirty = true;
                    self.scene_dirty |= !same;
                }
                Err(err) => self.error = err,
            }
        }
        let Some(source) = self.source.clone() else { return };
        if self.job.is_some() || (self.tool == Tool::Pivot && self.gizmo_held) {
            return;
        }
        // Without the middles: they move only part nodes, not which triangles a part takes.
        let spec = self.project.spec(&Middles::new()).to_string();
        if spec == self.previewed {
            return;
        }
        self.previewed = spec.clone();
        self.painted.clear();
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let shown = Spec::parse(&spec).and_then(|spec| preview(&source, &[], &spec));
            let _ = tx.send(shown);
        });
        self.job = Some(rx);
    }

    /// Project part index of each preview part, matched by name.
    fn part_map(&self) -> Vec<Option<usize>> {
        let Some(preview) = &self.preview else { return Vec::new() };
        preview.parts.iter().map(|name| self.project.parts.iter().position(|p| &p.name == name)).collect()
    }

    /// `(s, t)`: shape `s` is not hidden and, while isolated, triangle `t` is in the selected part.
    fn shown(&self) -> impl Fn(usize, usize) -> bool + '_ {
        let part_of = self.part_map();
        move |s, t| {
            let Some(shape) = self.preview.as_ref().map(|p| &p.shapes[s]) else { return false };
            let isolated = !self.isolate || self.selected.is_none() || shape.part[t].and_then(|k| part_of.get(k).copied().flatten()) == self.selected;
            isolated && !self.hidden.contains(&shape.name)
        }
    }

    /// Depth bias for what is drawn over the model's surface: depth precision falls with the model's size.
    fn lift(&self) -> f32 {
        self.extent.map_or(0.05, |(lo, hi)| (DVec3::from(hi).distance(DVec3::from(lo)) * 0.0005).max(0.02) as f32)
    }

    fn rebuild_model(&mut self) {
        // Isolated, a part's triangles are what is shown and picked, so a change of parts changes those too.
        let recolour_only = !self.model_dirty && !self.isolate;
        self.recolour = false;
        let Some(preview) = &self.preview else { return };
        self.extent = bounds(preview.shapes.iter().flat_map(|s| s.positions.iter().copied()));
        let part_of = self.part_map();
        let (shown, lift) = (self.shown(), self.lift());
        if let Some(solid) = &self.solid {
            *solid.borrow_mut() = if self.view_mode.is_none() || self.isolate {
                model_triangles(preview, &part_of, self.selected, false, lift, &shown)
            } else if self.part_colours {
                model_triangles(preview, &part_of, self.selected, true, lift, &shown)
            } else {
                Vec::new()
            };
        }
        if recolour_only {
            drop(shown);
            return;
        }
        if let Some(lines) = &self.wire_lines {
            let mut lines = lines.borrow_mut();
            if self.wire {
                wire(&mut lines, preview, lift, &shown);
            } else {
                lines.batch.clear();
            }
        }
        let mut part_middles = Middles::new();
        for (k, name) in preview.parts.iter().enumerate() {
            let points = preview.shapes.iter().flat_map(|s| {
                s.triangles.iter().zip(&s.part).filter(move |(_, p)| **p == Some(k)).flat_map(move |(t, _)| t.map(|i| s.positions[i]))
            });
            if let Some((lo, hi)) = bounds(points) {
                part_middles.insert(name.clone(), [0, 1, 2].map(|i| (lo[i] + hi[i]) / 2.0));
            }
        }
        let (mut vertices, mut triangles, mut origin, mut middles) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        let mut all_middles = Vec::new();
        let mut shapes_shown = 0;
        for (s, shape) in preview.shapes.iter().enumerate() {
            all_middles.extend((0..shape.triangles.len()).map(|t| middle_of(&shape.positions, shape.triangles[t])));
            let first = vertices.len() as u32;
            let before = triangles.len();
            for (t, tri) in shape.triangles.iter().enumerate().filter(|(t, _)| shown(s, *t)) {
                triangles.push(tri.map(|i| first + i as u32));
                origin.push((s, t));
                middles.push(DVec3::from(middle_of(&shape.positions, *tri)));
            }
            // A shape with nothing shown adds no vertices, so the counts are of what is on screen.
            if triangles.len() > before {
                vertices.extend(shape.positions.iter().map(|p| p.map(|c| c as f32)));
                shapes_shown += 1;
            }
        }
        drop(shown);
        self.counts = (shapes_shown, vertices.len(), triangles.len());
        self.middles = part_middles;
        let index = select::Middles::new(all_middles, SNAP_REACH);
        let lost = self.lost_picks(&index);
        self.index = Some(index);
        self.picking = Some(Picking { picker: MeshPicker::new(&vertices, &triangles), vertices, triangles, origin, middles });
        self.model_dirty = false;
        if lost > 0 {
            self.status = format!("{lost} picked triangles are no longer on the model (a slice or turn moved them): select their part to re-pick them.");
        }
    }

    /// Painted triangles no preview triangle has at their middle.
    fn lost_picks(&self, index: &select::Middles) -> usize {
        let painted = self.project.parts.iter().filter_map(|p| match &p.region {
            Region::Paint { points } => Some(points),
            _ => None,
        });
        painted.flatten().filter(|p| !index.holds(**p)).count()
    }

    fn triangle_middle(&self, shape: usize, t: usize) -> [f64; 3] {
        let s = &self.preview.as_ref().expect("a preview").shapes[shape];
        middle_of(&s.positions, s.triangles[t])
    }

    fn select_part(&mut self, k: usize) {
        self.selected = Some(k);
        self.recolour = true;
        self.focus_part = true;
    }

    fn start_part(&mut self) {
        self.selected = None;
        self.model_dirty |= self.isolate;
        self.isolate = false;
        self.recolour = true;
        if !matches!(self.tool, Tool::Paint | Tool::Lasso) {
            self.tool = Tool::Piece;
        }
        self.status = "Select a piece or paint triangles, then choose a part type.".into();
    }

    fn delete_part(&mut self, k: usize) {
        self.remember();
        let part = self.project.parts.remove(k);
        self.project.sliced.retain(|name| *name != part.name);
        self.start_part();
    }

    fn next_part_name(&self) -> String {
        (self.project.parts.len()..).map(|i| format!("Part{i}")).find(|n| !self.project.parts.iter().any(|p| p.name == *n)).expect("endless")
    }

    fn wheel_name(&self, centre: [f64; 3]) -> String {
        let axle = if centre[1] >= 0.0 { "F" } else { "R" };
        let side = if centre[0] < -1.0 { "L" } else if centre[0] > 1.0 { "R" } else { "" };
        let base = format!("Wheel{axle}{side}");
        std::iter::once(base.clone()).chain((2..).map(|i| format!("{base}{i}"))).find(|n| !self.project.parts.iter().any(|p| p.name == *n)).expect("endless")
    }

    fn part_for(&mut self, region: Region) -> usize {
        if let Some(k) = self.selected.filter(|&k| std::mem::discriminant(&self.project.parts[k].region) == std::mem::discriminant(&region)) {
            return k;
        }
        let k = self.project.parts.len();
        self.project.parts.push(Part::new(self.next_part_name(), region));
        self.select_part(k);
        k
    }

    fn rename_part(&mut self, k: usize, name: String) {
        let old = std::mem::replace(&mut self.project.parts[k].name, name.clone());
        self.project.parts[k].original_name = None;
        for linked in self.project.sliced.iter_mut().chain(self.project.points.iter_mut().map(|p| &mut p.node)) {
            if *linked == old && !old.is_empty() {
                *linked = name.clone();
            }
        }
        // Until the next cut lands, picking and fitting still use the visible preview.
        if let Some(centre) = self.middles.remove(&old) {
            self.middles.insert(name.clone(), centre);
        }
        for shown in self.preview.iter_mut().flat_map(|p| &mut p.parts).chain(self.painted.iter_mut().map(|(_, n, _)| n)) {
            if *shown == old {
                *shown = name.clone();
            }
        }
    }

    fn pieces_of(&mut self, shape: usize) -> &(Vec<Vec<usize>>, Vec<usize>) {
        let preview = &self.preview;
        self.pieces.entry(shape).or_insert_with(|| {
            let s = &preview.as_ref().expect("a preview").shapes[shape];
            let groups = pieces(&s.positions, &s.triangles);
            let mut of = vec![0; s.triangles.len()];
            for (g, group) in groups.iter().enumerate() {
                group.iter().for_each(|&t| of[t] = g);
            }
            (groups, of)
        })
    }

    fn piece_of(&mut self, shape: usize, t: usize) -> Vec<usize> {
        let (groups, of) = self.pieces_of(shape);
        groups[of[t]].clone()
    }

    /// Paints (or with `erase` unpaints) `(shape, triangle)` picks onto the selected paint part; the next
    /// preview has the last word.
    fn paint(&mut self, triangles: &[(usize, usize)], erase: bool) -> String {
        if triangles.is_empty() {
            return "No triangles selected.".into();
        }
        if erase && !self.selected.is_some_and(|k| matches!(self.project.parts[k].region, Region::Paint { .. })) {
            return "Select a painted part to erase triangles.".into();
        }
        let middles: Vec<[f64; 3]> = triangles.iter().map(|&(s, t)| self.triangle_middle(s, t)).collect();
        let k = self.part_for(Region::Paint { points: Vec::new() });
        let name = self.project.parts[k].name.clone();
        let Region::Paint { points } = &mut self.project.parts[k].region else { return String::new() };
        let status = if erase {
            points.retain(|p| !middles.contains(p));
            format!("{} triangles off {name}", middles.len())
        } else {
            let new: Vec<[f64; 3]> = middles.iter().filter(|m| !points.contains(m)).copied().collect();
            points.extend(new);
            format!("{} triangles to {name}", middles.len())
        };
        self.show_paint(triangles, &name, erase);
        self.painted.push((triangles.to_vec(), name, erase));
        status
    }

    /// Moves the triangles into part `name` on the shown preview (or out, with `erase`); one another paint
    /// part holds stays, the cut decides.
    /// shortcut: the cut also takes triangles of other shapes at the same middle (a duplicate shape); those show
    /// when the preview lands. Match them here by middle key if a model's duplicate shapes make that visible.
    fn show_paint(&mut self, triangles: &[(usize, usize)], name: &str, erase: bool) {
        let Some(preview) = self.preview.as_mut() else { return };
        let index = preview.parts.iter().position(|p| p == name).unwrap_or_else(|| {
            preview.parts.push(name.to_string());
            preview.parts.len() - 1
        });
        let painted: Vec<bool> =
            preview.parts.iter().map(|p| self.project.parts.iter().any(|q| q.name == *p && matches!(q.region, Region::Paint { .. }))).collect();
        for &(s, t) in triangles {
            let Some(part) = preview.shapes.get_mut(s).and_then(|shape| shape.part.get_mut(t)) else { continue };
            if erase && *part == Some(index) {
                *part = None;
            } else if !erase && part.is_none_or(|p| p == index || !painted[p]) {
                *part = Some(index);
            }
        }
        self.recolour = true;
    }

    /// Paints (or with `erase` unpaints) triangles whose middles the lasso holds; `lasso_through` includes unseen ones.
    fn select_lasso(&mut self, polygon: &[Vec2], erase: bool) {
        let (Some(view), Some(picking)) = (self.viewport.view.as_ref(), self.picking.as_ref()) else { return };
        let size = self.viewport.size;
        let view_proj = view.camera.projection_matrix(size[0] / size[1].max(1.0)) * view.camera.view_matrix();
        let mut hits = lasso(&picking.middles, view_proj, size, polygon);
        if !self.lasso_through {
            let eye = view.camera.eye_position().as_dvec3();
            hits.retain(|&i| {
                let to = picking.middles[i] - eye;
                let far = to.length();
                // Seen when the first thing the ray meets is this triangle, or nothing nearer than its middle.
                picking.picker.pick_surface_point(eye, to / far).is_none_or(|(at, t)| t == i || at.distance(eye) >= far * (1.0 - 1e-4))
            });
        }
        let triangles: Vec<(usize, usize)> = hits.iter().map(|&i| picking.origin[i]).collect();
        if triangles.is_empty() {
            self.status = "The lasso held no triangles.".into();
            return;
        }
        self.remember();
        self.status = self.paint(&triangles, erase);
    }

    fn apply_tool(&mut self, shape: usize, t: usize, point: [f64; 3], first: bool, erase: bool) {
        let preview = self.preview.as_ref().expect("a preview");
        let s = &preview.shapes[shape];
        let owner = s.part[t].and_then(|i| self.project.parts.iter().position(|p| p.name == preview.parts[i]));
        match self.tool {
            Tool::Look if first => {
                let part = s.part[t].map_or("the body".to_string(), |k| preview.parts[k].clone());
                self.status = format!("{} triangle {t}: {part}, at {:.1}, {:.1}, {:.1}", s.name, point[0], point[1], point[2]);
                if let Some(k) = owner {
                    self.select_part(k);
                }
            }
            Tool::Piece if first => {
                if let Some(k) = owner && (!erase || self.selected != owner) {
                    self.select_part(k);
                    self.status = format!("Selected {}", self.project.parts[k].name);
                    return;
                }
                if !erase {
                    self.start_part();
                }
                self.remember();
                let piece = self.piece_of(shape, t);
                let parts = &self.preview.as_ref().expect("a preview").shapes[shape].part;
                let piece: Vec<_> = piece.into_iter().filter(|&i| parts[i] == parts[t]).map(|i| (shape, i)).collect();
                self.status = self.paint(&piece, owner.is_some());
            }
            Tool::Paint => {
                let r2 = f64::from(self.brush).powi(2);
                let near: Vec<(usize, usize)> = (0..s.triangles.len())
                    .filter(|&i| {
                        let m = self.triangle_middle(shape, i);
                        i == t || (0..3).map(|k| (m[k] - point[k]).powi(2)).sum::<f64>() <= r2
                    })
                    .map(|t| (shape, t))
                    .collect();
                if first {
                    self.remember();
                }
                self.status = self.paint(&near, erase);
            }
            Tool::Drop if first && erase => {
                let inside = |b: &[f64; 6]| (0..3).all(|k| b[2 * k] <= point[k] && point[k] <= b[2 * k + 1]);
                let gone = self.project.drop.iter().filter(|b| inside(b)).count();
                if gone > 0 {
                    self.remember();
                    self.project.drop.retain(|b| !inside(b));
                }
                self.status = format!("{gone} deleted box(es) brought back");
            }
            Tool::Drop if first => {
                let piece = self.piece_of(shape, t);
                let s = &self.preview.as_ref().expect("a preview").shapes[shape];
                let Some((lo, hi)) = bounds(piece.iter().flat_map(|&t| s.triangles[t].map(|i| s.positions[i]))) else { return };
                self.remember();
                self.project.drop.push([lo[0] - DROP_PAD, hi[0] + DROP_PAD, lo[1] - DROP_PAD, hi[1] + DROP_PAD, lo[2] - DROP_PAD, hi[2] + DROP_PAD]);
                self.status = format!("Deleted a piece of {} triangles", piece.len());
            }
            Tool::Wheel if first => {
                if let Some(k) = owner {
                    self.select_part(k);
                    self.set_part_kind(k, PartKind::Wheel);
                    return;
                }
                let piece = self.piece_of(shape, t);
                let s = &self.preview.as_ref().expect("a preview").shapes[shape];
                let points: Vec<[f64; 3]> = piece.into_iter().flat_map(|t| s.triangles[t].map(|i| s.positions[i])).collect();
                let Some((centre, radius, width)) = fit_wheel(&points) else { return };
                self.remember();
                let k = self.project.parts.len();
                self.project.parts.push(Part::new(self.wheel_name(centre), Region::Wheel { centre, radius, width }));
                self.select_part(k);
                self.status = format!("{}: radius {radius:.1}, width {width:.1}", self.project.parts[k].name);
            }
            Tool::Slice if first => {
                let mut n = [0.0; 3];
                n[self.slice_axis] = 1.0;
                if self.slice_face {
                    let c = s.triangles[t].map(|i| DVec3::from(s.positions[i]));
                    n = (c[1] - c[0]).cross(c[2] - c[0]).normalize_or_zero().to_array();
                }
                if self.slice_flip {
                    n = n.map(|c| -c);
                }
                self.remember();
                let d = n[0] * point[0] + n[1] * point[1] + n[2] * point[2];
                let k = self.part_for(Region::Slice { planes: Vec::new(), within: Vec::new() });
                if let Region::Slice { planes, .. } = &mut self.project.parts[k].region {
                    planes.push([n[0], n[1], n[2], d]);
                }
            }
            Tool::Seat if first => {
                self.remember();
                self.project.seat = Some(point);
            }
            Tool::Passenger if first => {
                let before = self.project.clone();
                match add_seat(&mut self.project, point) {
                    Ok(n) => {
                        self.undo.push(before);
                        self.redo.clear();
                        self.status = format!("Seat {n} at {:.1}, {:.1}, {:.1}", point[0], point[1], point[2]);
                    }
                    Err(err) => self.status = err.into(),
                }
            }
            Tool::Lamp if first => {
                self.remember();
                self.project.lamps.push(point);
            }
            Tool::Points if first => {
                let Some(name) = self.point.clone() else {
                    self.status = "Pick a point in the Mod points window, then click where it goes.".into();
                    return;
                };
                self.remember();
                let node = self.project.points.iter().find(|p| p.name == name).map_or_else(|| ModPoint::new(&name, point).node, |p| p.node.clone());
                let origin = self.node_origin(&node);
                let at = std::array::from_fn(|k| point[k] - origin[k]);
                match self.project.points.iter_mut().find(|p| p.name == name) {
                    Some(p) => p.at = at,
                    None => self.project.points.push(ModPoint::new(&name, at)),
                }
                self.follow_point(&name);
                self.status = format!("{name} at {:.1}, {:.1}, {:.1}", point[0], point[1], point[2]);
            }
            _ => {}
        }
    }

    fn draw_tool_bar(&mut self, ui: &Ui) {
        let style = ui.clone_style();
        let (pad, gap) = (2.0 * style.frame_padding()[0], style.item_spacing()[0]);
        let bar = ui.calc_text_size("|")[0] + gap;
        let can_move_pivot = self.selected.is_some_and(|k| PartKind::of(&self.project.parts[k]).has_pivot());
        if self.tool == Tool::Pivot && !can_move_pivot {
            self.tool = Tool::Piece;
        }
        for (k, tool) in Tool::ALL.into_iter().enumerate() {
            let cap = tool.cap();
            let caption = if cap.is_empty() { tool.label().to_string() } else { format!("{cap} {}", tool.label()) };
            let width = ui.calc_text_size(&caption)[0] + pad;
            if tool == Tool::Seat {
                if flow(ui, bar + width) {
                    ui.align_text_to_frame_padding();
                    ui.text_disabled("|");
                    ui.same_line();
                }
            } else if k > 0 {
                flow(ui, width);
            }
            let enabled = tool != Tool::Pivot || can_move_pivot;
            if action_button(ui, &format!("{caption}##tool"), self.tool == tool, 0.0, 0.0, "", enabled) {
                self.tool = tool;
            }
            tooltip(ui, &format!("{}{}\n{}", tool.label(), tool.key(), tool.tip()));
        }
        if flow(ui, bar + button_width(ui, "Undo") + gap + button_width(ui, "Redo")) {
            ui.align_text_to_frame_padding();
            ui.text_disabled("|");
            ui.same_line();
        }
        for (label, redo, tip) in [("Undo", false, "Ctrl+Z"), ("Redo", true, "Ctrl+Y")] {
            if redo {
                ui.same_line();
            }
            let _disabled = ui.begin_disabled_with_cond(if redo { self.redo.is_empty() } else { self.undo.is_empty() });
            if ui.button(label) {
                self.step_back(redo);
            }
            tooltip(ui, tip);
        }
        match self.tool {
            Tool::Paint => {
                ui.set_next_item_width(scaled(ui, 200.0));
                ui.slider("Brush", 0.5, 60.0, &mut self.brush);
            }
            Tool::Lasso => {
                ui.checkbox("Rectangle", &mut self.lasso_rect);
                flow(ui, check_width(ui, "Through (hidden triangles too)"));
                ui.checkbox("Through (hidden triangles too)", &mut self.lasso_through);
            }
            Tool::Slice => {
                ui.align_text_to_frame_padding();
                ui.text_disabled("Cut across");
                for (k, axis) in ["X (across)", "Y (along)", "Z (up)"].iter().enumerate() {
                    flow(ui, check_width(ui, axis));
                    if ui.radio_button_bool(axis, self.slice_axis == k && !self.slice_face) {
                        self.slice_axis = k;
                        self.slice_face = false;
                    }
                }
                flow(ui, check_width(ui, "Face normal"));
                ui.checkbox("Face normal", &mut self.slice_face);
                flow(ui, check_width(ui, "Keep the other side"));
                ui.checkbox("Keep the other side", &mut self.slice_flip);
            }
            _ => {}
        }
    }

    fn draw_view_bar(&mut self, ui: &Ui) {
        let labels: Vec<&str> = std::iter::once("Parts").chain(RenderMode::ALL.map(RenderMode::label)).collect();
        let mut index = self.view_mode.and_then(|m| RenderMode::ALL.iter().position(|&a| a == m)).map_or(0, |i| i + 1);
        ui.set_next_item_width(scaled(ui, 120.0));
        if ui.combo_simple_string("##vm_view", &mut index, &labels) {
            self.view_mode = index.checked_sub(1).map(|i| RenderMode::ALL[i]);
            self.scene_dirty = true;
            self.model_dirty = true;
        }
        tooltip(ui, "View: how the model is drawn (Parts: the parts alone in flat colours)");
        if self.view_mode.is_some() {
            flow(ui, check_width(ui, "Part colours"));
            if ui.checkbox("Part colours", &mut self.part_colours) {
                self.model_dirty = true;
            }
        }
        flow(ui, check_width(ui, "Backfaces"));
        ui.checkbox("Backfaces", &mut self.backfaces);
        flow(ui, check_width(ui, "Wire"));
        if ui.checkbox("Wire", &mut self.wire) {
            self.model_dirty = true;
        }
        flow(ui, check_width(ui, "Isolate"));
        if ui.checkbox("Isolate", &mut self.isolate) {
            self.model_dirty = true;
        }
        tooltip(ui, "Show only the selected part");
        flow(ui, check_width(ui, "Labels"));
        ui.checkbox("Labels", &mut self.labels);
        tooltip(ui, "Names beside the mod points, seats and lamps");
        if let Some(view) = self.viewport.view.as_mut() {
            for (label, set) in [("Front", OrbitCamera::set_front as fn(&mut OrbitCamera)), ("Side", OrbitCamera::set_side), ("Top", OrbitCamera::set_top)] {
                flow(ui, button_width(ui, label));
                if ui.button(label) {
                    set(&mut view.camera);
                }
            }
        }
        flow(ui, button_width(ui, "Frame all"));
        if ui.button("Frame all") {
            self.frame(self.extent);
        }
        tooltip(ui, "Home");
        flow(ui, button_width(ui, "Frame selected"));
        if ui.button("Frame selected") {
            self.frame(self.selected_bounds());
        }
        tooltip(ui, "F");
    }

    fn draw_status(&self, ui: &Ui) {
        let tip = format!("{}{}   (Ctrl+drag: orbit, middle drag: pan, wheel: zoom)", self.tool.tip(), self.tool.key());
        let (shapes, vertices, triangles) = self.counts;
        let selected = self.selected.and_then(|k| Some((self.project.parts.get(k)?.name.clone(), self.part_counts().get(k).copied()?)));
        let selected = selected.map_or(String::new(), |(name, n)| format!("; {name}: {n} triangles"));
        let counts = format!("{shapes} shapes, {vertices} vertices, {triangles} triangles shown{selected}");
        let status = if self.error.is_empty() { &self.status } else { &self.error };
        let style = ui.clone_style();
        let (pad, size) = (style.window_padding(), ui.window_size());
        let wrap = (size[0] - 2.0 * pad[0]).max(1.0);
        let height: f32 = [&tip, &counts, status].iter().map(|text| ui.calc_text_size_with_opts(text, false, wrap)[1] + style.item_spacing()[1]).sum();
        let y = size[1] - height - pad[1];
        {
            let (at, mut back) = (ui.window_pos(), semantic_color(ui, "background"));
            back[3] *= 0.75;
            ui.get_window_draw_list().add_rect([at[0], at[1] + y - pad[1]], [at[0] + size[0], at[1] + size[1]], back).filled(true).build();
        }
        ui.set_cursor_pos([pad[0], y]);
        let _wrap = ui.push_text_wrap_pos(0.0);
        ui.text_disabled(tip);
        ui.text_disabled(counts);
        if self.error.is_empty() {
            ui.text(status);
        } else {
            ui.text_colored(semantic_color(ui, "error"), status);
        }
    }

    fn frame(&mut self, extent: Option<([f64; 3], [f64; 3])>) {
        let (Some(view), Some((lo, hi))) = (self.viewport.view.as_mut(), extent) else { return };
        let (lo, hi) = (DVec3::from(lo), DVec3::from(hi));
        let radius = ((hi - lo).length() as f32 / 2.0).max(1.0);
        view.camera.frame_on_bounds(lo.lerp(hi, 0.5).as_vec3(), radius);
        // A near plane fitted to the model keeps depth precise enough for the tints and wire over its surface.
        view.camera.near = (radius * 0.005).clamp(0.1, 5.0);
    }

    fn selected_bounds(&self) -> Option<([f64; 3], [f64; 3])> {
        let k = self.selected?;
        let part_of = self.part_map();
        let preview = self.preview.as_ref()?;
        let taken = preview.shapes.iter().flat_map(|s| {
            let part_of = &part_of;
            s.triangles.iter().zip(&s.part).filter(move |(_, p)| p.and_then(|p| part_of.get(p).copied().flatten()) == Some(k)).flat_map(move |(t, _)| t.map(|i| s.positions[i]))
        });
        bounds(taken).or_else(|| {
            let (c, r) = match &self.project.parts.get(k)?.region {
                Region::Wheel { centre, radius, .. } | Region::Ball { centre, radius } => (*centre, *radius),
                Region::Box { boxes } => return bounds(boxes.iter().flat_map(|b| [[b[0], b[2], b[4]], [b[1], b[3], b[5]]])),
                _ => (self.middles.get(&self.project.parts[k].name).copied()?, 30.0),
            };
            Some((c.map(|v| v - r), c.map(|v| v + r)))
        })
    }

    fn sync_scene(&mut self) {
        let Some(view) = self.viewport.view.as_mut() else { return };
        view.renderer.mode = self.view_mode.unwrap_or_default();
        view.renderer.toggles.double_sided = self.backfaces;
        if let Some(job) = &self.scene_job
            && let Ok((scene, textures)) = job.try_recv()
        {
            self.scene_job = None;
            self.textures = textures;
            view.renderer.scene_root = match scene {
                Ok(mut root) => {
                    update_world_transforms(&mut root, Mat4::IDENTITY);
                    Some(root)
                }
                Err(err) => {
                    self.status = format!("Could not draw the model: {err}");
                    None
                }
            };
        }
        // One build at a time: a change while one runs builds again once it lands.
        if self.scene_dirty && self.scene_job.is_none() {
            self.scene_dirty = false;
            match (self.view_mode, &self.preview) {
                (Some(_), Some(preview)) => {
                    let gpu = view.gpu().clone();
                    let (settings, source) = (self.settings.as_ref(), Path::new(&self.project.source));
                    let assets = self.assets.get_or_insert_with(|| asset_context(settings, "fo4", Some(source), None)).clone();
                    let (nif, mut textures) = (preview.nif.clone(), std::mem::take(&mut self.textures));
                    let (tx, rx) = channel();
                    std::thread::spawn(move || {
                        let scene = rebuild_scene_from_nif(&gpu, &mut textures, &nif, &assets, "vehicle_maker").map_err(|err| format!("{err:#}"));
                        let _ = tx.send((scene, textures));
                    });
                    self.scene_job = Some(rx);
                }
                _ => view.renderer.scene_root = None,
            }
        }
        if let Some(root) = view.renderer.scene_root.as_mut() {
            show_shapes(root, &self.hidden, self.isolate);
        }
    }

    fn label_front(&self, ui: &Ui) {
        let (Some(view), Some(extent)) = (self.viewport.view.as_ref(), self.extent) else { return };
        let size = self.viewport.size;
        let view_proj = view.camera.projection_matrix(size[0] / size[1].max(1.0)) * view.camera.view_matrix();
        let Some(tip) = select::project(view_proj, size, DVec3::from(front_arrow(extent).1)) else { return };
        let text = ui.calc_text_size("Front");
        let at = (tip + Vec2::new(6.0, -8.0)).clamp(Vec2::ZERO, (Vec2::from(size) - Vec2::from(text)).max(Vec2::ZERO));
        ui.get_window_draw_list().add_text((at + Vec2::from(self.viewport.origin)).to_array(), FRONT, "Front");
    }

    fn label_markers(&self, ui: &Ui) {
        let Some(view) = self.viewport.view.as_ref() else { return };
        let (origin, size) = (Vec2::from(self.viewport.origin), Vec2::from(self.viewport.size));
        let view_proj = view.camera.projection_matrix(size.x / size.y.max(1.0)) * view.camera.view_matrix();
        let draw = ui.get_window_draw_list();
        let _clip = draw.push_clip_rect(origin.to_array(), (origin + size).to_array(), true);
        // A line and a little over the marker, so the name never covers it.
        let lift = ui.text_line_height() + scaled(ui, 6.0);
        let label = |at: [f64; 3], text: &str, colour: [f32; 4]| {
            if let Some(p) = Labels::project(DVec3::from(at).as_vec3(), view_proj, origin, size, lift) {
                draw.add_text([p.x - ui.calc_text_size(text)[0] * 0.5, p.y], colour, text);
            }
        };
        for p in &self.project.points {
            label(self.point_world(p), &p.name, if self.point.as_deref() == Some(p.name.as_str()) { LABEL_SELECTED_COLOR } else { LABEL_COLOR });
        }
        if let Some(seat) = self.project.seat {
            label(seat, "Seat", LABEL_COLOR);
        }
        for (k, at) in seat_cushions(&self.project).into_iter().enumerate() {
            label(at, &format!("Passenger {}", k + 1), LABEL_COLOR);
        }
        for (k, at) in self.project.lamps.iter().enumerate() {
            label(*at, &format!("Lamp {}", k + 1), LABEL_COLOR);
        }
    }

    fn draw_viewport(&mut self, ui: &Ui, gpu: &mut GpuApi<'_>) {
        self.draw_tool_bar(ui);
        self.draw_view_bar(ui);
        let (mut solid, mut wire_lines, mut hover, mut lines) = (None, None, None, None);
        self.viewport.ensure(gpu, |view| {
            view.renderer.init_grid(0.0);
            view.renderer.grid_visible = true;
            let (overlay, handle) = SolidOverlay::new();
            view.renderer.overlays.push(overlay);
            solid = Some(handle);
            let (overlay, handle) = LinesOverlay::new(1.0, DrawStyle { depth_test: true, blend: true });
            view.renderer.overlays.push(overlay);
            wire_lines = Some(handle);
            let (overlay, handle) = SolidOverlay::new();
            view.renderer.overlays.push(overlay);
            hover = Some(handle);
            let (overlay, handle) = LinesOverlay::new(1.5, DrawStyle { depth_test: false, blend: true });
            view.renderer.overlays.push(overlay);
            lines = Some(handle);
        });
        if solid.is_some() {
            (self.solid, self.wire_lines, self.highlight, self.lines) = (solid, wire_lines, hover, lines);
        }
        if self.model_dirty || self.recolour {
            self.rebuild_model();
            if !self.framed && self.extent.is_some() {
                self.frame(self.extent);
                self.framed = true;
            }
        }
        self.sync_scene();
        self.sync_point_models();
        if let Some(lines) = &self.lines {
            let highlighted = self.selected.filter(|_| self.tool != Tool::Pivot);
            guides(&mut lines.borrow_mut(), &self.project, highlighted, &self.middles, self.extent);
            seat_guides(&mut lines.borrow_mut(), &self.project);
            let placed: Vec<(&ModPoint, [f64; 3])> = self.project.points.iter().map(|p| (p, self.point_world(p))).collect();
            point_guides(&mut lines.borrow_mut(), &placed, self.point.as_deref());
        }
        let pick = self.picking.as_ref().map(|p| PickMesh { picker: &p.picker, vertices: &p.vertices, triangles: &p.triangles });
        self.viewport.draw(ui, gpu, None, pick);
        self.label_front(ui);
        if self.labels {
            self.label_markers(ui);
        }
        let io = ui.io();
        let navigating = io.key_ctrl() || io.key_alt();
        let on_handle = self.drive_handles(ui, navigating) || self.drive_gizmo(ui, navigating);
        self.update_highlight(on_handle || self.tool == Tool::Lasso);
        let down = ui.is_mouse_down(MouseButton::Left);
        if self.tool == Tool::Lasso {
            self.drive_lasso(ui, navigating || on_handle);
        } else if self.viewport.hovered && !navigating && !on_handle && down {
            if let (Some(hit), Some(picking)) = (self.viewport.hover, &self.picking) {
                let (shape, t) = picking.origin[hit.triangle];
                let first = !self.stroke;
                self.stroke = true;
                self.apply_tool(shape, t, hit.point.as_dvec3().to_array(), first, io.key_shift());
            }
        } else if !down {
            self.stroke = false;
        }
        self.draw_status(ui);
    }

    fn update_highlight(&mut self, off: bool) {
        let target = match (self.viewport.hover, &self.picking) {
            (Some(hit), Some(picking)) if !off => Some(picking.origin[hit.triangle]),
            _ => None,
        };
        let piecewise = matches!(self.tool, Tool::Piece | Tool::Wheel | Tool::Drop);
        let shown = target.map(|(s, t)| (s, if piecewise { self.pieces_of(s).1[t] } else { t }));
        if shown == self.hover_shown {
            return;
        }
        self.hover_shown = shown;
        let triangles = match (shown, piecewise) {
            (Some((s, g)), true) => Some((s, self.pieces_of(s).0[g].clone())),
            (Some((s, t)), false) => Some((s, vec![t])),
            (None, _) => None,
        };
        let lift = self.lift() * 2.0;
        if let (Some(handle), Some(preview)) = (&self.highlight, &self.preview) {
            *handle.borrow_mut() = triangles.map_or_else(Vec::new, |(s, ts)| highlight(preview, s, &ts, lift));
        }
    }

    fn drive_lasso(&mut self, ui: &Ui, navigating: bool) {
        let mouse = Vec2::from(ui.io().mouse_pos()) - Vec2::from(self.viewport.origin);
        if ui.is_mouse_down(MouseButton::Left) {
            if self.lasso.is_empty() {
                if self.viewport.hovered && !navigating && ui.is_mouse_clicked(MouseButton::Left) {
                    self.lasso.push(mouse);
                }
            } else if self.lasso_rect {
                self.lasso.truncate(1);
                self.lasso.push(mouse);
            } else if self.lasso.last().is_some_and(|last| last.distance(mouse) > 3.0) {
                self.lasso.push(mouse);
            }
        } else if !self.lasso.is_empty() {
            let drawn = std::mem::take(&mut self.lasso);
            let polygon = if self.lasso_rect { rectangle(drawn[0], *drawn.last().expect("one point")) } else { drawn };
            self.select_lasso(&polygon, ui.io().key_shift());
        }
        let shape = if self.lasso_rect && self.lasso.len() > 1 { rectangle(self.lasso[0], self.lasso[1]) } else { self.lasso.clone() };
        let origin = Vec2::from(self.viewport.origin);
        let points: Vec<[f32; 2]> = shape.iter().map(|p| (*p + origin).to_array()).collect();
        let draw = ui.get_window_draw_list();
        for (k, a) in points.iter().enumerate() {
            if let Some(b) = points.get(k + 1).or(points.first().filter(|_| points.len() > 2)) {
                draw.add_line(*a, *b, [1.0, 0.9, 0.3, 1.0]).thickness(1.5).build();
            }
        }
    }

    fn handles(&self) -> Vec<Handle> {
        if matches!(self.tool, Tool::Points | Tool::Pivot) {
            return Vec::new();
        }
        let Some(part) = self.selected.and_then(|k| self.project.parts.get(k)) else { return Vec::new() };
        let near = DVec3::from(part.pivot.or_else(|| self.middles.get(&part.name).copied()).unwrap_or_default());
        let axes = [DVec3::X, DVec3::Y, DVec3::Z];
        let mut out = Vec::new();
        match &part.region {
            Region::Slice { planes, .. } => {
                for (i, n) in planes.iter().enumerate() {
                    let length = DVec3::new(n[0], n[1], n[2]).length().max(1e-9);
                    let normal = DVec3::new(n[0], n[1], n[2]) / length;
                    let on = near - normal * (normal.dot(near) - n[3] / length);
                    out.push(Handle { at: on, axis: normal, grip: Grip::Plane(i) });
                }
            }
            Region::Box { boxes } => {
                for (b, sides) in boxes.iter().enumerate() {
                    let middle = DVec3::new(sides[0] + sides[1], sides[2] + sides[3], sides[4] + sides[5]) / 2.0;
                    for side in 0..6 {
                        let mut at = middle;
                        at[side / 2] = sides[side];
                        out.push(Handle { at, axis: axes[side / 2], grip: Grip::BoxSide(b, side) });
                    }
                }
            }
            Region::Ball { centre, radius } | Region::Wheel { centre, radius, .. } => {
                let c = DVec3::from(*centre);
                for (k, axis) in axes.into_iter().enumerate() {
                    out.push(Handle { at: c + axis * radius * 0.3, axis, grip: Grip::Centre(k) });
                }
                out.push(Handle { at: c + DVec3::Z * *radius, axis: DVec3::Z, grip: Grip::Radius });
                if let Region::Wheel { width, .. } = &part.region {
                    out.push(Handle { at: c + DVec3::X * width / 2.0 + DVec3::Z * radius * 0.7, axis: DVec3::X, grip: Grip::Width });
                }
            }
            Region::Paint { .. } => {}
        }
        out
    }

    fn move_grip(&mut self, grip: Grip, by: f64) {
        let Some(part) = self.selected.and_then(|k| self.project.parts.get_mut(k)) else { return };
        match (grip, &mut part.region) {
            (Grip::Plane(i), Region::Slice { planes, .. }) => {
                if let Some(n) = planes.get_mut(i) {
                    n[3] += by * DVec3::new(n[0], n[1], n[2]).length();
                }
            }
            (Grip::BoxSide(b, side), Region::Box { boxes }) => {
                if let Some(sides) = boxes.get_mut(b) {
                    sides[side] += by;
                }
            }
            (Grip::Centre(k), Region::Ball { centre, .. } | Region::Wheel { centre, .. }) => centre[k] += by,
            (Grip::Radius, Region::Ball { radius, .. } | Region::Wheel { radius, .. }) => *radius = (*radius + by).max(0.5),
            (Grip::Width, Region::Wheel { width, .. }) => *width = (*width + by).max(1.0),
            _ => {}
        }
    }

    fn selected_pivot(&self) -> Option<[f64; 3]> {
        let part = self.project.parts.get(self.selected?)?;
        let kind = PartKind::of(part);
        if !kind.has_pivot() {
            return None;
        }
        part.pivot.or_else(|| match kind {
            PartKind::Tank(_) => self.aims().into_iter().find(|a| a.node == part.name).map(|a| a.pivot),
            PartKind::Surface(_) => self.hinges().into_iter().find(|h| h.node == part.name).map(|h| h.pivot),
            _ => self.middles.get(&part.name).copied(),
        })
    }

    fn drive_gizmo(&mut self, ui: &Ui, navigating: bool) -> bool {
        if !matches!(self.tool, Tool::Points | Tool::Pivot) || (navigating && !self.gizmo_held) {
            self.gizmo_held = false;
            return false;
        }
        let selected_world = if self.tool == Tool::Pivot {
            self.gizmo.set_operation(Operation::TRANSLATE);
            self.selected_pivot().map(|at| Mat4::from_translation(DVec3::from(at).as_vec3()))
        } else {
            self.gizmo.set_operation(Operation::TRANSLATE | Operation::ROTATE_Z | Operation::SCALE_UNIFORM);
            self.picked_point().map(|p| {
                let at = DVec3::from(self.point_world(p)).as_vec3();
                let turn = Mat4::from_rotation_z((p.yaw_deg as f32).to_radians()) * Mat4::from_scale(Vec3::splat(p.scale as f32));
                Mat4::from_translation(at) * turn
            })
        };
        let Some(view) = self.viewport.view.as_mut() else { return false };
        let (origin, size) = (self.viewport.origin, self.viewport.size);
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
        self.apply_gizmo(out);
        let mouse = ui.io().mouse_pos();
        let on_cube = (origin[0] + size[0] - CUBE_SIZE..origin[0] + size[0]).contains(&mouse[0]) && (origin[1]..origin[1] + CUBE_SIZE).contains(&mouse[1]);
        self.tool == Tool::Pivot || out.using || on_cube
    }

    fn apply_gizmo(&mut self, out: GizmoOutput) {
        let Some(world) = out.manipulated else {
            self.gizmo_held &= out.using;
            return;
        };
        if !self.gizmo_held {
            self.remember();
        }
        self.gizmo_held = out.using;
        if self.tool == Tool::Pivot {
            if let Some(k) = self.selected {
                self.project.parts[k].pivot = Some(world.w_axis.truncate().as_dvec3().to_array());
            }
            return;
        }
        if let Some(name) = self.point.clone()
            && let Some(node) = self.picked_point().map(|p| self.node_origin(&p.node))
            && let Some(p) = self.project.points.iter_mut().find(|p| p.name == name)
        {
            let (scale, turn, at) = world.to_scale_rotation_translation();
            let x = turn * Vec3::X;
            p.at = std::array::from_fn(|k| f64::from(at[k]) - node[k]);
            // By the change, so a point only moved keeps its yaw as it was (180, not -179.99).
            let turned = (f64::from(x.y.atan2(x.x).to_degrees()) - p.yaw_deg + 180.0).rem_euclid(360.0) - 180.0;
            if turned.abs() > 1e-3 {
                p.yaw_deg += turned;
            }
            if (f64::from(scale.x) - p.scale).abs() > 1e-4 {
                p.scale = f64::from(scale.x).max(0.05);
            }
            self.follow_point(&name);
        }
    }

    /// True while the cursor is on a handle or one is held, so the tool leaves the click alone.
    fn drive_handles(&mut self, ui: &Ui, navigating: bool) -> bool {
        let Some(view) = self.viewport.view.as_ref() else { return false };
        let size = self.viewport.size;
        let view_proj = view.camera.projection_matrix(size[0] / size[1].max(1.0)) * view.camera.view_matrix();
        let origin = Vec2::from(self.viewport.origin);
        let mouse = Vec2::from(ui.io().mouse_pos()) - origin;
        let draw = ui.get_window_draw_list();
        let mut under = None;
        let mut held = None;
        for handle in self.handles() {
            let Some(at) = select::project(view_proj, size, handle.at) else { continue };
            // Pixels the handle moves for one unit along its axis.
            let Some(ahead) = select::project(view_proj, size, handle.at + handle.axis * 10.0) else { continue };
            let along = (ahead - at) / 10.0;
            let near = at.distance(mouse) <= HANDLE_PX;
            if near && under.is_none() {
                under = Some(handle.grip);
            }
            if self.grab == Some(handle.grip) {
                held = Some(along);
            }
            const AXES: [[f32; 4]; 3] = [[1.0, 0.35, 0.3, 1.0], [0.4, 1.0, 0.4, 1.0], [0.4, 0.6, 1.0, 1.0]];
            let colour = match handle.grip {
                Grip::Centre(k) => AXES[k],
                Grip::BoxSide(_, side) => AXES[side / 2],
                _ => [1.0, 0.9, 0.3, 1.0],
            };
            let tip = at + along.normalize_or_zero() * 18.0;
            let (a, s) = ((at + origin).to_array(), if near || self.grab == Some(handle.grip) { 6.0 } else { 4.0 });
            draw.add_line(a, (tip + origin).to_array(), colour).thickness(2.0).build();
            draw.add_rect([a[0] - s, a[1] - s], [a[0] + s, a[1] + s], colour).filled(true).build();
        }
        if let Some(grip) = self.grab {
            if !ui.is_mouse_down(MouseButton::Left) {
                self.grab = None;
            } else if let Some(along) = held.filter(|a| a.length_squared() > 1e-8) {
                let moved = Vec2::from(ui.io().mouse_delta()).dot(along) / along.length_squared();
                if moved != 0.0 {
                    self.move_grip(grip, f64::from(moved));
                }
            }
            return true;
        }
        if let Some(grip) = under
            && self.viewport.hovered
            && !navigating
            && ui.is_mouse_clicked(MouseButton::Left)
        {
            self.remember();
            self.grab = Some(grip);
        }
        under.is_some()
    }

    fn draw_steps(&mut self, ui: &Ui) {
        let _wrap = ui.push_text_wrap_pos(0.0);
        self.draw_files(ui);
        if header(ui, "1. Orient", TreeNodeFlags::DEFAULT_OPEN) {
            self.draw_orient(ui);
            ui.spacing();
        }
        if header(ui, &format!("2. {} parts###vehicle_parts", self.project.vehicle.preset.label()), TreeNodeFlags::DEFAULT_OPEN) {
            self.draw_part_list(ui);
            ui.spacing();
        }
        if header(ui, "3. Seats and lamps", TreeNodeFlags::DEFAULT_OPEN) {
            self.draw_seats(ui);
            ui.spacing();
        }
        if header(ui, "4. Vehicle", TreeNodeFlags::DEFAULT_OPEN) {
            self.draw_vehicle(ui);
            ui.spacing();
        }
        if header(ui, "5. Export", TreeNodeFlags::DEFAULT_OPEN) {
            begin_form(ui, "##export_to", 110.0, || {
                if path_row(ui, "Mod folder", &mut self.out_dir) && let Some(dir) = pick_folder("Export into a mod folder", &self.out_dir) {
                    self.out_dir = dir.to_string_lossy().into_owned();
                }
            });
            self.draw_plugin_target(ui);
            ui.text_disabled("Needs B21_Vehicles installed; the plugin holds the vehicle, spawn it with help <ID> 4.");
            if ui.button("Export vehicle") {
                self.export();
            }
            if ui.button("Export to FBX...") {
                self.export_blender();
            }
            tooltip(ui, "The model with its part nodes and mod points as bones, for Blender: model your own parts round them.");
        }
    }

    fn draw_files(&mut self, ui: &Ui) {
        if self.project.source.is_empty() {
            ui.text_disabled("No model: open a NIF or FBX (File menu)");
            if ui.button("Open model...") {
                self.pick_model();
            }
        } else {
            ui.text_disabled(Path::new(&self.project.source).file_name().map_or_else(|| self.project.source.clone(), |name| name.to_string_lossy().into_owned()));
            tooltip(ui, &self.project.source);
        }
        if self.project.source.to_ascii_lowercase().ends_with(".fbx") && ui.checkbox("Drawn Y-up", &mut self.project.y_up) {
            let project = self.project.clone();
            self.set_project(project, self.project_path.clone());
        }
        ui.spacing();
    }

    fn pick_model(&mut self) {
        if let Some(path) = pick_file("Open a model", MODEL_FILTERS, "") {
            self.open_model(&path);
        }
    }

    fn draw_file_menu(&mut self, ui: &Ui) {
        if ui.menu_item("Open model...") {
            self.pick_model();
        }
        tooltip(ui, "A NIF or FBX to make a vehicle of.");
        if ui.menu_item("Open vehicle...") && let Some(path) = pick_file("Open a finished vehicle's NIF", MODEL_FILTERS, "") {
            self.open_vehicle(&path);
        }
        tooltip(ui, "A finished B21_Vehicles NIF (already cut) and its catalog entry, to edit and save the entry.");
        if ui.menu_item("Open plugin...") {
            self.pick_plugin(true);
        }
        tooltip(ui, "An existing plugin to export into; the vehicle's name and ID come from its FURN.");
        ui.separator();
        if ui.menu_item("Open project...") && let Some(path) = pick_file("Open a Vehicle Maker project", PROJECT_FILTERS, "") {
            match std::fs::read_to_string(&path).map_err(anyhow::Error::from).and_then(|text| Project::from_spec(&text)) {
                Ok(project) => self.set_project(project, Some(path)),
                Err(err) => self.status = format!("Could not open the project: {err:#}"),
            }
        }
        tooltip(ui, "A project saved here: the model's path and everything marked on it.");
        if ui.menu_item("Save project...") {
            self.save_project();
        }
        tooltip(ui, "Writes the cut spec with everything you marked; open it again to carry on.");
    }

    fn draw_orient(&mut self, ui: &Ui) {
        ui.text_disabled("Nose to +Y (the green grid axis), wheels on the ground");
        let before = self.project.clone();
        let presets = ui_kit::widgets::value_column(ui);
        let mut yaw = self.project.yaw as f32;
        if ui.slider(row(ui, "Turn (deg)", false), -180.0, 180.0, &mut yaw) {
            self.project.yaw = f64::from(yaw);
        }
        let quarters: f32 = ["-90", "0", "90", "180"].iter().map(|q| button_width(ui, q) + ui.clone_style().item_spacing()[0]).sum();
        if ui.cursor_pos()[0] + ui.content_region_avail()[0] - presets >= quarters {
            ui.set_cursor_pos([presets, ui.cursor_pos()[1]]);
        }
        for (k, quarter) in [-90.0, 0.0, 90.0, 180.0].into_iter().enumerate() {
            if k > 0 {
                ui.same_line();
            }
            if ui.small_button(format!("{quarter}")) {
                self.project.yaw = quarter;
            }
        }
        let mut raise = self.project.raise as f32;
        if ui.drag_float(row(ui, "Raise", false), &mut raise) {
            self.project.raise = f64::from(raise);
        }
        ui.set_cursor_pos([presets, ui.cursor_pos()[1]]);
        if ui.small_button("Drop to ground")
            && let Some((lo, _)) = self.extent
        {
            self.project.raise -= lo[2];
        }
        tooltip(ui, "Raises or lowers the model so its lowest point stands on the grid.");
        let mut scale = self.project.scale as f32;
        if ui.input_float(row(ui, "Scale", false), &mut scale) && scale > 0.0 {
            self.project.scale = f64::from(scale);
        }
        if self.project != before && !ui.is_mouse_dragging(MouseButton::Left) {
            self.undo.push(before);
        }
    }

    fn draw_part_list(&mut self, ui: &Ui) {
        if action_button(ui, "New part", true, 0.0, 0.0, "", true) {
            self.start_part();
            self.focus_part = true;
        }
        tooltip(ui, "Keep the current part and start a new selection on the model.");
        let (lo, hi) = self.extent.unwrap_or(([-50.0; 3], [50.0; 3]));
        let (c, r) = ([0, 1, 2].map(|k| (lo[k] + hi[k]) / 2.0), (0..3).map(|k| hi[k] - lo[k]).fold(0.0, f64::max) / 10.0);
        flow(ui, button_width(ui, "+ Box"));
        if ui.button("+ Box") {
            self.add_part(Region::Box { boxes: vec![[c[0] - r, c[0] + r, c[1] - r, c[1] + r, c[2] - r, c[2] + r]] });
        }
        tooltip(ui, "Select geometry with a box. Drag its handles or edit the bounds in Part.");
        flow(ui, button_width(ui, "+ Ball"));
        if ui.button("+ Ball") {
            self.add_part(Region::Ball { centre: c, radius: r });
        }
        tooltip(ui, "Select geometry with a ball. Drag its handles or edit its size in Part.");

        ui.separator_with_text(format!("Parts list ({})", self.project.parts.len()));
        if self.project.parts.is_empty() {
            ui.text_disabled("Click a piece or paint the model. Then choose its type in Part.");
            return;
        }
        let counts = self.part_counts();
        let roles: Vec<_> = self.project.parts.iter().map(|p| PartKind::of(p).label(&self.project)).collect();
        let width = roles.iter().map(|role| ui.calc_text_size(role)[0]).fold(0.0, f32::max);
        let height = (ui.text_line_height() + 2.0 * ui.clone_style().cell_padding()[1]) * roles.len().min(7) as f32;
        let mut picked = None;
        ui.child_window("##parts_list").size([0.0, height.ceil() + 2.0]).build(ui, || {
            noted_list(ui, "##parts", width, || {
                for (k, part) in self.project.parts.iter().enumerate() {
                    ui.table_next_column();
                    let c = part_colour(k);
                    ui.text_colored([c[0], c[1], c[2], 1.0], "■");
                    ui.same_line();
                    let selected = self.selected == Some(k);
                    if ui.selectable_config(format!("{}##part{k}", part.name)).selected(selected).span_all_columns(true).build() {
                        picked = Some(k);
                    }
                    if selected && self.focus_part {
                        ui.set_scroll_here_y(0.5);
                    }
                    tooltip(ui, &format!("{} · {}\n{} triangles · {}", part.name, roles[k], counts[k], part.region.label()));
                    ui.table_next_column();
                    ui.text_disabled(roles[k]);
                }
            });
        });
        if let Some(k) = picked {
            self.select_part(k);
            if !matches!(self.tool, Tool::Paint | Tool::Lasso) {
                self.tool = Tool::Piece;
            }
        }
    }

    fn draw_seats(&mut self, ui: &Ui) {
        match self.project.seat {
            Some(s) => ui.text(format!("Cushion {:.1}, {:.1}, {:.1}; marker 44 under it", s[0], s[1], s[2])),
            None => ui.text_colored(semantic_color(ui, "warning"), "No seat yet: use the Seat tool"),
        }
        ui.align_text_to_frame_padding();
        ui.text(format!("{} headlamp(s)", self.project.lamps.len()));
        flow(ui, button_width(ui, "Clear lamps"));
        if ui.button("Clear lamps") {
            self.remember();
            self.project.lamps.clear();
        }
        let mut radius = self.project.lamp_radius as f32;
        if ui.drag_float(row(ui, "Lamp glass radius", false), &mut radius) {
            self.project.lamp_radius = f64::from(radius.max(0.5));
        }
        let ticked = self.project.hull.len();
        let Some(_open) = ui.tree_node(format!("Collision shapes ({})###hull", if ticked == 0 { "all".to_string() } else { ticked.to_string() })) else { return };
        ui.text_disabled("Collision is fitted to the ticked shapes (none ticked: all of them)");
        let names: Vec<String> = self.preview.iter().flat_map(|p| p.shapes.iter().map(|s| s.name.clone())).collect();
        for name in names {
            let mut on = self.project.hull.contains(&name);
            if ui.checkbox(format!("{name}##hull"), &mut on) {
                self.remember();
                if on {
                    self.project.hull.push(name);
                } else {
                    self.project.hull.retain(|h| *h != name);
                }
            }
        }
    }

    fn draw_vehicle(&mut self, ui: &Ui) {
        let v = &mut self.project.vehicle;
        ui.input_text(row(ui, "Name", false), &mut v.name).build();
        ui.input_text(row(ui, "ID", false), &mut v.id).build();
        tooltip(ui, "Names the exported files and the FURN.");
        ui.input_text(row(ui, "Plugin", false), &mut v.plugin).build();
        ui.text_disabled("Preset, physics, seats, sounds and the rest are in the Catalog window");
        if ui.button("Guess physics from the model") {
            self.derive_physics();
        }
        tooltip(ui, "Fills the catalog's mass, wheel, suspension and inertia from the model's size and marked wheels; a boat's draft, half beam and half length instead of its wheels.");
        if let Some(d) = self.derived {
            ui.text(format!("Mass {:.0} kg, wheels {:.2} x {:.2} m", d.mass, d.wheel_radius, d.wheel_width));
            ui.text(format!("Suspension {:.2} m, inertia {:.0} / {:.0} / {:.0} kg m2 (pitch / roll / yaw)", d.suspension_length, d.inertia[0], d.inertia[1], d.inertia[2]));
        }
        if self.project.source.to_ascii_lowercase().ends_with(".fbx") {
            ui.text_disabled("Materials (.bgsm, Data-relative) for the FBX's shapes:");
            let names: Vec<String> = self.preview.iter().flat_map(|p| p.shapes.iter().map(|s| s.name.clone())).collect();
            for name in names {
                let at = match self.project.materials.iter().position(|(s, _)| *s == name) {
                    Some(at) => at,
                    None => {
                        self.project.materials.push((name.clone(), String::new()));
                        self.project.materials.len() - 1
                    }
                };
                if ui.input_text(row(ui, &format!("{name}##mat"), true), &mut self.project.materials[at].1).build() {
                    self.source = source_bytes(&self.project).ok().map(Arc::new);
                }
            }
        }
    }

    fn add_part(&mut self, region: Region) {
        self.remember();
        self.start_part();
        self.part_for(region);
    }

    fn wheel_fit(&self, part: &Part) -> Option<Region> {
        // Resizing the cylinder can leave it empty. The original paint still identifies the tyre.
        let vertices = if let Region::Paint { points } = part.selection.as_ref().unwrap_or(&part.region) {
            let picked: HashSet<_> = points.iter().copied().map(select::key).collect();
            self.preview.as_ref()?.shapes.iter().flat_map(|s| {
                s.triangles.iter()
                    .filter(|&&tri| picked.contains(&select::key(middle_of(&s.positions, tri))))
                    .flat_map(|tri| tri.map(|i| s.positions[i]))
            }).collect()
        } else {
            self.taken_points(&part.name)?
        };
        let (centre, radius, width) = fit_wheel(&vertices)?;
        Some(Region::Wheel { centre, radius, width })
    }

    fn set_part_kind(&mut self, k: usize, kind: PartKind) {
        let part = &self.project.parts[k];
        let old = PartKind::of(part);
        if kind == old {
            return;
        }
        if let Some(name) = kind.fixed_name() && self.project.parts.iter().any(|p| p.name == name) {
            self.status = format!("{} is already assigned. Select {name} in Parts to edit it.", kind.label(&self.project));
            return;
        }
        let mut region = part.selection.clone().unwrap_or_else(|| part.region.clone());
        if matches!(region, Region::Wheel { .. }) {
            // A quick wheel or an older project has no saved selection. Take the faces it holds now.
            let vertices = self.taken_points(&part.name).unwrap_or_default();
            let points = vertices.chunks_exact(3).map(|tri| middle_of(tri, [0, 1, 2])).collect();
            region = Region::Paint { points };
        }
        let base = match &part.original_name {
            Some(name) if !self.project.parts.iter().any(|p| p.name == *name) => name.clone(),
            None if old.fixed_name().is_none() => part.name.clone(),
            _ => self.next_part_name(),
        };
        let mut name = kind.fixed_name().unwrap_or(&base).to_string();
        let fitted = match kind {
            PartKind::Wheel => {
                let Some(wheel @ Region::Wheel { centre, .. }) = self.wheel_fit(part) else {
                    self.status = "Select or paint the tyre before fitting a wheel.".into();
                    return;
                };
                if name.strip_prefix("Part").is_some_and(|n| n.parse::<usize>().is_ok()) {
                    name = self.wheel_name(centre);
                }
                Some(wheel)
            }
            PartKind::Tank(TankPart::Track) => {
                name = self.project.next_track_name();
                if matches!(region, Region::Box { .. }) {
                    None
                } else if let Some((lo, hi)) = self.taken_points(&part.name).and_then(bounds) {
                    Some(Region::Box { boxes: vec![[lo[0], hi[0], lo[1], hi[1], lo[2], hi[2]]] })
                } else {
                    self.status = "Select one track shoe or draw a box around it first.".into();
                    return;
                }
            }
            PartKind::Spinner => {
                name = self.project.next_screw_name();
                None
            }
            _ => None,
        };
        self.remember();
        self.project.sliced.retain(|name| *name != self.project.parts[k].name);
        if name != self.project.parts[k].name {
            self.rename_part(k, name);
        }
        let part = &mut self.project.parts[k];
        part.original_name = (part.name != base).then_some(base);
        part.selection = fitted.map(|fit| std::mem::replace(&mut region, fit));
        part.region = region;
        part.screw = (kind == PartKind::Spinner).then(ScrewMark::default);
        part.surface = if let PartKind::Surface(kind) = kind { Some(SurfaceMark { kind, flip: false }) } else { None };
        part.tank = if let PartKind::Tank(kind) = kind { Some(kind) } else { None };
        self.status = format!("Assigned {} to {}", kind.label(&self.project), self.project.parts[k].name);
    }

    fn derive_physics(&mut self) {
        let Some(preview) = &self.preview else {
            self.status = "Open a model first.".into();
            return;
        };
        let kept = preview.shapes.iter().flat_map(|s| s.triangles.iter().zip(&s.dropped).filter(|(_, d)| !**d).flat_map(|(t, _)| t.map(|i| s.positions[i])));
        let Some(extent) = bounds(kept) else { return };
        let wheels: Vec<(f64, f64)> = self.project.wheels().map(|w| (w.2, w.3)).collect();
        let mut derived = derive(extent, &wheels);
        if self.project.is_plane() || self.project.is_rotorcraft() {
            derived = crate::derive::airframe(derived);
        }
        self.remember();
        crate::derive::fill(&mut self.project.vehicle.entry, &derived);
        self.derived = Some(derived);
    }

    fn keys(&mut self, ui: &Ui) {
        let io = ui.io();
        if io.want_text_input() {
            return;
        }
        if io.key_ctrl() {
            if ui.is_key_pressed(Key::Z) {
                self.step_back(false);
            }
            if ui.is_key_pressed(Key::Y) {
                self.step_back(true);
            }
            return;
        }
        if self.tool == Tool::Pivot && ui.is_key_pressed(Key::Escape) {
            self.tool = Tool::Piece;
        }
        for (key, tool) in Tool::KEYS.into_iter().zip(Tool::ALL) {
            if ui.is_key_pressed(key) {
                self.tool = tool;
            }
        }
        if ui.is_key_pressed(Key::Delete)
            && let Some(k) = self.selected.filter(|&k| k < self.project.parts.len())
        {
            self.delete_part(k);
        }
        if ui.is_key_pressed(Key::F) {
            self.frame(self.selected_bounds());
        }
        if ui.is_key_pressed(Key::Home) {
            self.frame(self.extent);
        }
    }

    fn draw_shapes(&mut self, ui: &Ui) {
        let Some(preview) = &self.preview else {
            ui.text_disabled("No model yet.");
            return;
        };
        let _wrap = ui.push_text_wrap_pos(0.0);
        ui.text_disabled("A hidden shape is not drawn and cannot be clicked");
        if ui.button("Show all") {
            self.hidden.clear();
            self.model_dirty = true;
        }
        flow(ui, button_width(ui, "Hide all"));
        if ui.button("Hide all") {
            self.hidden = preview.shapes.iter().map(|s| s.name.clone()).collect();
            self.model_dirty = true;
        }
        let notes: Vec<String> = preview.shapes.iter().map(|s| s.triangles.len().to_string()).collect();
        let width = notes.iter().map(|note| ui.calc_text_size(note)[0]).fold(ui.calc_text_size("Triangles")[0], f32::max);
        noted_list(ui, "##shapes", width, || {
            ui.table_next_column();
            ui.table_next_column();
            ui.text_disabled("Triangles");
            for (s, shape) in preview.shapes.iter().enumerate() {
                ui.table_next_column();
                let mut on = !self.hidden.contains(&shape.name);
                if ui.checkbox(format!("{}##shape{s}", shape.name), &mut on) {
                    if on {
                        self.hidden.remove(&shape.name);
                    } else {
                        self.hidden.insert(shape.name.clone());
                    }
                    self.model_dirty = true;
                }
                ui.table_next_column();
                ui.align_text_to_frame_padding();
                ui.text_disabled(&notes[s]);
            }
        });
    }

    fn part_counts(&self) -> Vec<usize> {
        let mut counts = vec![0; self.project.parts.len()];
        let part_of = self.part_map();
        for shape in self.preview.iter().flat_map(|p| &p.shapes) {
            for k in shape.part.iter().flatten().filter_map(|&k| part_of.get(k).copied().flatten()) {
                counts[k] += 1;
            }
        }
        counts
    }

    fn draw_part_types(&mut self, ui: &Ui) {
        let current = self.selected.map(|k| PartKind::of(&self.project.parts[k]));
        let mut choices = PartKind::choices(&self.project);
        if let Some(kind) = current && !choices.contains(&kind) {
            choices.push(kind);
        }
        ui.separator_with_text("Part type");
        for (i, kind) in choices.into_iter().enumerate() {
            let label = kind.label(&self.project);
            if i > 0 {
                flow(ui, button_width(ui, label));
            }
            let active = current == Some(kind);
            if action_button(ui, label, active, 0.0, 0.0, "", current.is_some()) && let Some(k) = self.selected {
                self.set_part_kind(k, kind);
            }
            tooltip(ui, match kind {
                PartKind::General => "Keep this as a separate part without special movement.",
                PartKind::Wheel => "Fit a wheel to the selected triangles. Adjust the centre, radius and width below.",
                PartKind::Steering => "Fit the driver's hands to the steering wheel rim.",
                PartKind::Spinner => "Fit the shaft through the hub and spin the blades.",
                PartKind::Surface(_) => "Fit a hinge along the front edge of the control surface.",
                PartKind::Tank(TankPart::Turret) => "Turn the turret around its ring.",
                PartKind::Tank(TankPart::Gun) => "Mount the gun under the turret and fit its muzzle.",
                PartKind::Tank(TankPart::Track) => "Fit a box around one track shoe and repeat it around the wheels.",
            });
        }
    }

    fn draw_part(&mut self, ui: &Ui) {
        let _wrap = ui.push_text_wrap_pos(0.0);
        if std::mem::take(&mut self.focus_part) {
            ui.set_scroll_y(0.0);
        }
        let change = self.catalog.draw_vehicle_type(ui, &self.project.vehicle);
        self.take_action(change);
        let Some(k) = self.selected else {
            ui.text_wrapped("Click a piece, paint triangles or draw a lasso. Then choose a type below.");
            self.draw_part_types(ui);
            return;
        };
        self.draw_part_types(ui);
        let before = self.project.clone();
        let kind = PartKind::of(&self.project.parts[k]);
        let mut name = self.project.parts[k].name.clone();
        if kind.fixed_name().is_some() {
            ui.text_disabled(format!("Node  {name}"));
        } else if ui.input_text(row(ui, "Name", false), &mut name).build() {
            if name.trim().is_empty() || self.project.parts.iter().any(|p| p.name == name) || matches!(name.as_str(), STEERING | TURRET | GUN) {
                self.status = "Choose a unique part name. Steering, turret and gun names are reserved.".into();
            } else {
                self.rename_part(k, name);
                self.status = format!("Renamed part to {}", self.project.parts[k].name);
            }
        }
        let name = &self.project.parts[k].name;
        match kind {
            PartKind::General => {}
            PartKind::Wheel => {
                ui.separator_with_text("Fit wheel");
                if ui.button("Refit to selection") {
                    if let Some(wheel) = self.wheel_fit(&self.project.parts[k]) {
                        self.project.parts[k].region = wheel;
                    } else {
                        self.status = "No triangles to fit. Check the selection or adjust the cylinder.".into();
                    }
                }
                tooltip(ui, "Fit to the original painted triangles or, for a quick wheel, the pieces inside the cylinder.");
                if let Some(Region::Paint { points }) = &self.project.parts[k].selection {
                    ui.text_disabled(format!("Fitted from {} triangles. Choose General to edit the selection.", points.len()));
                }
            }
            PartKind::Steering => ui.text_disabled("The driver's hands follow the rim. Set the pivot at the hub."),
            PartKind::Spinner => {
                ui.separator_with_text("Shaft");
                match self.screws().iter().find(|s| s.node == *name) {
                    Some(s) => ui.text_disabled(format!("Axis {:.3}, {:.3}, {:.3} · Hub {:.1}, {:.1}, {:.1}", s.axis[0], s.axis[1], s.axis[2], s.hub[0], s.hub[1], s.hub[2])),
                    None => ui.text_disabled("Select the blades and hub to fit the shaft."),
                }
                if let Some(mark) = &mut self.project.parts[k].screw && ui.button("Flip shaft") {
                    mark.flip = !mark.flip;
                }
            }
            PartKind::Surface(_) => {
                ui.separator_with_text("Hinge");
                match self.hinges().iter().find(|h| h.node == *name) {
                    Some(h) => ui.text_disabled(format!("Axis {:.3}, {:.3}, {:.3} · Pivot {:.1}, {:.1}, {:.1}", h.axis[0], h.axis[1], h.axis[2], h.pivot[0], h.pivot[1], h.pivot[2])),
                    None => ui.text_disabled("Select the control surface to fit the hinge."),
                }
                if let Some(mark) = &mut self.project.parts[k].surface && ui.button("Flip hinge") {
                    mark.flip = !mark.flip;
                }
            }
            PartKind::Tank(TankPart::Track) => match self.project.chains().iter().find(|(n, _)| n == name) {
                Some((_, chain)) => ui.text_disabled(format!("{} links around {} wheels", chain["count"], chain["pulleys"].as_array().map_or(0, Vec::len))),
                None => ui.text_colored(semantic_color(ui, "warning"), "Use a box around one shoe of the track."),
            },
            PartKind::Tank(role) => {
                if role == TankPart::Turret {
                    ui.text_disabled("Select the rotating base only. For a working barrel, mark a separate part as Gun.");
                } else if !self.project.parts.iter().any(|p| p.tank == Some(TankPart::Turret)) {
                    ui.text_colored(semantic_color(ui, "warning"), "Select the rotating base and choose Turret before exporting.");
                } else if self.project.vehicle.entry.get("weapon").is_none() && !self.project.vehicle.entry["weapons"].is_array() {
                    ui.text_disabled("Uses the tank cannon by default. Change the weapon in Catalog > Turret.");
                } else {
                    ui.text_disabled("Uses the weapon settings in Catalog.");
                }
                match self.aims().iter().find(|a| a.node == *name) {
                    Some(a) => ui.text_disabled(format!(
                        "Pivot {:.1}, {:.1}, {:.1}{}",
                        a.pivot[0],
                        a.pivot[1],
                        a.pivot[2],
                        a.muzzle.map(|m| format!(" · Muzzle {:.1}, {:.1}, {:.1}", m[0], m[1], m[2])).unwrap_or_default()
                    )),
                    None => ui.text_disabled("Select the pieces to fit the pivot."),
                }
            }
        }
        let f3 = |ui: &Ui, label: &str, v: &mut [f64; 3]| {
            let mut x = v.map(|c| c as f32);
            if ui.drag_float3(row(ui, label, true), &mut x) {
                *v = x.map(f64::from);
            }
        };
        if kind.has_pivot() {
            ui.separator_with_text("Pivot");
            let moving = self.tool == Tool::Pivot;
            if action_button(ui, if moving { "Done" } else { "Move pivot" }, moving, 0.0, 0.0, "", true) {
                self.tool = if moving { Tool::Piece } else { Tool::Pivot };
            }
            tooltip(ui, Tool::Pivot.tip());
            if self.project.parts[k].pivot.is_some() {
                flow(ui, button_width(ui, "Reset to fit"));
                if ui.button("Reset to fit") {
                    self.project.parts[k].pivot = None;
                }
            }
            if self.tool == Tool::Pivot {
                ui.text_disabled("Drag an arrow in the viewport or enter coordinates.");
            }
            if self.tool == Tool::Pivot || self.project.parts[k].pivot.is_some() {
                if let Some(at) = self.selected_pivot() {
                    let mut edited = at;
                    f3(ui, "Position", &mut edited);
                    if edited != at {
                        self.project.parts[k].pivot = Some(edited);
                    }
                } else {
                    ui.text_disabled("Select geometry to fit the pivot.");
                }
            }
        }
        let part = &mut self.project.parts[k];
        if kind != PartKind::Wheel {
            ui.separator_with_text(part.region.label());
        }
        match &mut part.region {
            Region::Wheel { centre, radius, width } => {
                f3(ui, "Centre", centre);
                let (mut r, mut w) = (*radius as f32, *width as f32);
                if ui.drag_float(row(ui, "Radius", false), &mut r) {
                    *radius = f64::from(r.max(1.0));
                }
                if ui.drag_float(row(ui, "Width", false), &mut w) {
                    *width = f64::from(w.max(1.0));
                }
                let mut fused = self.project.sliced.contains(&part.name);
                if ui.checkbox("Fused to the body", &mut fused) {
                    self.project.sliced.retain(|name| *name != part.name);
                    if fused {
                        self.project.sliced.push(part.name.clone());
                    }
                }
                tooltip(ui, "Cut the tyre out of a solid body using this cylinder. Leave off for loose pieces.");
                if !fused && !self.middles.contains_key(&part.name) && self.job.is_none() {
                    ui.text_colored(semantic_color(ui, "warning"), "No loose pieces fit. Adjust the cylinder or enable Fused to the body for an attached tyre.");
                }
            }
            Region::Ball { centre, radius } => {
                f3(ui, "Centre", centre);
                let mut r = *radius as f32;
                if ui.drag_float(row(ui, "Radius", false), &mut r) {
                    *radius = f64::from(r.max(0.5));
                }
            }
            Region::Box { boxes } => {
                for (i, b) in boxes.iter_mut().enumerate() {
                    let (mut lo, mut hi) = ([b[0], b[2], b[4]], [b[1], b[3], b[5]]);
                    f3(ui, &format!("Min##box{i}"), &mut lo);
                    f3(ui, &format!("Max##box{i}"), &mut hi);
                    *b = [lo[0], hi[0], lo[1], hi[1], lo[2], hi[2]];
                }
                if ui.button("+ Box") {
                    let c = part.pivot.or_else(|| self.middles.get(&part.name).copied()).unwrap_or_default();
                    boxes.push([c[0] - 10.0, c[0] + 10.0, c[1] - 10.0, c[1] + 10.0, c[2] - 10.0, c[2] + 10.0]);
                }
            }
            Region::Slice { planes, within } => {
                for (i, n) in planes.iter_mut().enumerate() {
                    let mut x = n.map(|c| c as f32);
                    if ui.drag_float4(row_before(ui, &format!("Plane {i} (normal, offset)"), true, "Flip"), &mut x) {
                        *n = x.map(f64::from);
                    }
                    ui.same_line();
                    if ui.button(format!("Flip##plane{i}")) {
                        *n = n.map(|c| -c);
                    }
                }
                ui.text_disabled("Limit the cut to boxes (none: everywhere the planes reach):");
                for (i, b) in within.iter_mut().enumerate() {
                    let (mut lo, mut hi) = ([b[0], b[2], b[4]], [b[1], b[3], b[5]]);
                    f3(ui, &format!("Min##within{i}"), &mut lo);
                    f3(ui, &format!("Max##within{i}"), &mut hi);
                    *b = [lo[0], hi[0], lo[1], hi[1], lo[2], hi[2]];
                }
                if ui.button("+ Limit box") {
                    let c = self.middles.get(&part.name).copied().unwrap_or_default();
                    within.push([c[0] - 50.0, c[0] + 50.0, c[1] - 50.0, c[1] + 50.0, c[2] - 50.0, c[2] + 50.0]);
                }
            }
            Region::Paint { points } => {
                ui.text(format!("{} painted triangles", points.len()));
                if ui.button("Clear paint") {
                    points.clear();
                }
                if let Some(index) = &self.index {
                    flow(ui, button_width(ui, "Mirror across X"));
                    if ui.button("Mirror across X") {
                        let mirrored = select::mirror_x(points, index);
                        points.extend(mirrored);
                    }
                    if ui.is_item_hovered() {
                        ui.tooltip_text("Adds the triangles on the other side (left to right), where the model is symmetric");
                    }
                    let lost = points.iter().filter(|p| !index.holds(**p)).count();
                    if lost > 0 {
                        ui.text_colored(semantic_color(ui, "warning"), format!("{lost} of them are no longer on the model: a slice or turn moved their middles."));
                        if ui.button("Re-pick the nearest") {
                            let mut seen = HashSet::new();
                            *points = points.iter().filter_map(|p| index.nearest(*p)).filter(|m| seen.insert(select::key(*m))).collect();
                        }
                        flow(ui, button_width(ui, "Forget them"));
                        if ui.button("Forget them") {
                            points.retain(|p| index.holds(*p));
                        }
                    }
                }
            }
        }
        ui.separator();
        if ui.button("Delete part") {
            self.delete_part(k);
            return;
        }
        tooltip(ui, "Del");
        if self.project != before && !ui.is_mouse_dragging(MouseButton::Left) {
            self.undo.push(before);
            self.redo.clear();
        }
    }

    fn save_project(&mut self) {
        let start = self.project_path.as_ref().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
        let Some(path) = pick_save_file("Save the project", PROJECT_FILTERS, "json", &format!("{}.json", self.project.vehicle.id), &start) else {
            return;
        };
        let text = serde_json::to_string_pretty(&self.project.spec(&self.middles)).expect("a project serialises");
        match std::fs::write(&path, text) {
            Ok(()) => {
                self.status = format!("Saved {}", path.display());
                self.project_path = Some(path);
            }
            Err(err) => self.status = format!("Could not save: {err}"),
        }
    }

    /// Picks an existing plugin to save into; `prefill` also takes the vehicle's name and ID from its FURN.
    pub fn pick_plugin(&mut self, prefill: bool) {
        if let Some(path) = pick_file("Open a plugin", PLUGIN_FILTERS, "") {
            self.open_plugin(&path, None, prefill);
        }
    }

    /// Opens `path` as the export's plugin, set to update `furn` (or the vehicle FURN it finds when prefilling).
    pub fn open_plugin(&mut self, path: &Path, furn: Option<u32>, prefill: bool) {
        let mut target = match PluginTarget::open(path) {
            Ok(target) => target,
            Err(err) => {
                self.status = format!("Could not open the plugin: {err:#}");
                return;
            }
        };
        let found = match furn {
            Some(id) => target.furns.iter().find(|f| f.object_id == id).cloned(),
            None if prefill => target.vehicle().cloned(),
            None => None,
        };
        target.update = found.as_ref().map(|f| f.object_id);
        let v = &mut self.project.vehicle;
        v.plugin = target.name();
        if let Some(f) = &found {
            v.form = format!("{:06X}", f.object_id);
        }
        if let Some(f) = found.as_ref().filter(|_| prefill) {
            v.id = f.eid.clone();
            if !f.name.is_empty() {
                v.name = f.name.clone();
            }
        }
        self.status = match &found {
            Some(f) => format!("{}: updating {} ({:06X})", v.plugin, f.eid, f.object_id),
            None => format!("{}: adding a new FURN", v.plugin),
        };
        self.target = Some(target);
    }

    fn draw_plugin_target(&mut self, ui: &Ui) {
        let mut existing = self.target.is_some();
        if ui.radio_button_bool("New plugin", !existing) {
            self.target = None;
            existing = false;
        }
        flow(ui, check_width(ui, "Existing plugin..."));
        if ui.radio_button_bool("Existing plugin...", existing) {
            self.pick_plugin(false);
        }
        let Some(target) = &mut self.target else { return };
        ui.text_disabled(target.path.display().to_string());
        let mut labels = vec!["Add a new FURN".to_string()];
        labels.extend(target.furns.iter().map(|f| format!("Update {} ({:06X}) {} - {}", f.eid, f.object_id, f.name, f.model)));
        let mut at = target.update.and_then(|id| target.furns.iter().position(|f| f.object_id == id)).map_or(0, |k| k + 1);
        if ui.combo_simple_string(row(ui, "FURN", false), &mut at, &labels) {
            target.update = at.checked_sub(1).map(|k| target.furns[k].object_id);
        }
        let model = target.update.and_then(|id| target.furns.iter().find(|f| f.object_id == id)).and_then(|f| target.model_path(f));
        if let Some(model) = model && ui.small_button("Open its model") {
            self.open_model(&model);
        }
    }

    fn taken_points(&self, name: &str) -> Option<Vec<[f64; 3]>> {
        let preview = self.preview.as_ref()?;
        let k = preview.parts.iter().position(|p| p == name)?;
        Some(
            preview
                .shapes
                .iter()
                .flat_map(|s| s.triangles.iter().zip(&s.part).filter(|(_, p)| **p == Some(k)).flat_map(|(t, _)| t.map(|i| s.positions[i])))
                .collect(),
        )
    }

    fn steering(&self) -> Option<Steering> {
        let points = self.taken_points(STEERING)?;
        let part = self.project.parts.iter().find(|p| p.name == STEERING)?;
        let hub = part.pivot.or_else(|| self.middles.get(STEERING).copied())?;
        fit_steering(&points, hub)
    }

    /// Each screw's node sits at its pivot (the hub).
    fn screws(&self) -> Vec<Screw> {
        self.project
            .parts
            .iter()
            .filter_map(|part| {
                let mark = part.screw?;
                let axis = fit_screw(&self.taken_points(&part.name)?)?;
                let hub = part.pivot.or_else(|| self.middles.get(&part.name).copied())?;
                Some(Screw { node: part.name.clone(), hub, axis: if mark.flip { axis.map(|c| -c) } else { axis } })
            })
            .collect()
    }

    /// Each hinge's node sits on the fitted hinge unless its pivot is set.
    fn hinges(&self) -> Vec<Hinge> {
        self.project
            .parts
            .iter()
            .filter_map(|part| {
                let mark = part.surface?;
                let (axis, pivot) = fit_hinge(&self.taken_points(&part.name)?)?;
                let axis = if mark.flip { axis.map(|c| -c) } else { axis };
                Some(Hinge { node: part.name.clone(), kind: mark.kind, pivot: part.pivot.unwrap_or(pivot), axis })
            })
            .collect()
    }

    /// Turret on its fitted ring and gun on its trunnion unless a pivot is set by hand; the muzzle is at the gun's tip.
    fn aims(&self) -> Vec<Aim> {
        self.project
            .parts
            .iter()
            .filter_map(|part| {
                let role = part.tank?;
                let mut points = self.taken_points(&part.name)?;
                let (pivot, muzzle) = match role {
                    TankPart::Turret => (fit_turret_ring(&points)?, None),
                    TankPart::Gun => {
                        // Shared triangle corners would weight the barrel fit toward the mesh diagonals.
                        let mut seen = HashSet::new();
                        points.retain(|p| seen.insert(p.map(f64::to_bits)));
                        let (trunnion, tip) = fit_gun(&points)?;
                        (trunnion, Some(tip))
                    }
                    TankPart::Track => return None,
                };
                Some(Aim { node: part.name.clone(), pivot: part.pivot.unwrap_or(pivot), muzzle })
            })
            .collect()
    }

    fn open_vehicle(&mut self, nif: &Path) {
        match self.catalog.start_open(Some(nif), None, &mut self.project) {
            Ok(Some(project)) => self.set_project(project, None),
            Ok(None) => {}
            Err(err) => self.status = format!("Could not open the vehicle: {err:#}"),
        }
    }

    fn draw_catalog(&mut self, ui: &Ui) {
        let before = self.project.clone();
        let action = self.catalog.draw(ui, &mut self.project, self.source.as_deref().map(Vec::as_slice));
        if self.project != before && !ui.is_mouse_dragging(MouseButton::Left) {
            self.undo.push(before);
            self.redo.clear();
        }
        self.take_action(action);
    }

    fn take_action(&mut self, action: Option<Action>) {
        match action {
            Some(Action::Open(project)) => self.set_project(project, None),
            Some(Action::ChangeType(preset)) => {
                self.remember();
                self.project.vehicle.preset = preset;
                self.project.vehicle.entry = preset.template();
                self.derived = None;
            }
            Some(Action::Save { pick }) => {
                let entry = self.project.entry(self.steering().as_ref(), &self.screws(), &self.hinges(), &self.aims());
                match crate::catalog::save(&mut self.project, entry, pick) {
                    Ok(Some(path)) => {
                        let (key, mounts) = (self.project.furn_key(), points::mounts_path(&path));
                        self.status = match points::write(&mounts, &key, &self.project.points) {
                            Ok(true) => format!("Saved {key} into {} and its points into {}", path.display(), mounts.display()),
                            Ok(false) => format!("Saved {key} into {}", path.display()),
                            Err(err) => format!("Saved {key} into {}, but not its points: {err:#}", path.display()),
                        };
                    }
                    Ok(None) => {}
                    Err(err) => self.status = format!("Could not save the catalog: {err:#}"),
                }
            }
            Some(Action::Status(status)) => self.status = status,
            None => {}
        }
    }

    /// Frame origin of a node: a marked part's node (its pivot, else its middle), else the model's root.
    fn node_origin(&self, node: &str) -> [f64; 3] {
        let part = self.project.parts.iter().find(|p| p.name == node);
        part.and_then(|p| p.pivot.or_else(|| self.middles.get(&p.name).copied())).unwrap_or_default()
    }

    fn point_world(&self, p: &ModPoint) -> [f64; 3] {
        let origin = self.node_origin(&p.node);
        std::array::from_fn(|k| origin[k] + p.at[k])
    }

    fn picked_point(&self) -> Option<&ModPoint> {
        let name = self.point.as_deref()?;
        self.project.points.iter().find(|p| p.name == name)
    }

    fn follow_point(&mut self, name: &str) {
        let own = self.own_names();
        let mut placed = std::mem::take(&mut self.project.points);
        points::follow(&mut placed, name, self.point_mirror, &own, |node| self.node_origin(node));
        self.project.points = placed;
    }

    /// Points made here, then any placed point that is no shared mod's (one a points file gave).
    fn own_names(&self) -> Vec<String> {
        let made = self.project.own_points.iter().map(|p| p.name.clone());
        let found = self.project.points.iter().filter(|p| !points::known(&p.name)).map(|p| p.name.clone());
        let mut names: Vec<String> = made.chain(found).collect();
        let mut seen = HashSet::new();
        names.retain(|n| seen.insert(n.clone()));
        names
    }

    fn point_model(&self, name: &str) -> Option<String> {
        points::model(name).or_else(|| points::own_model(&self.project.own_points.iter().find(|p| p.name == name)?.model))
    }

    fn part_assets(&self) -> AssetContext {
        let mut assets = asset_context(self.settings.as_ref(), "fo4", Some(Path::new(&self.project.source)), None);
        if !self.parts_dir.is_empty() {
            let dir = PathBuf::from(&self.parts_dir);
            for data in [dir.join("data"), dir.clone()] {
                if data.is_dir() {
                    assets.texture_dirs.insert(0, data);
                }
            }
            assets.archives = archive_files(&[dir]).into_iter().chain(assets.archives).collect();
        }
        assets
    }

    /// Reads the part models the points need off the UI thread (textures come from archives) and hangs each at its point.
    fn sync_point_models(&mut self) {
        if let Some(job) = &self.parts_job
            && let Ok((loaded, textures)) = job.try_recv()
        {
            self.parts_job = None;
            self.part_textures = textures;
            self.part_scenes.extend(loaded);
        }
        let Some(view) = self.viewport.view.as_ref() else { return };
        let mut wanted: Vec<String> = self.project.points.iter().filter_map(|p| self.point_model(&p.name)).filter(|m| !self.part_scenes.contains_key(m)).collect();
        wanted.sort();
        wanted.dedup();
        if !wanted.is_empty() && self.parts_job.is_none() {
            let (gpu, assets, mut textures) = (view.gpu().clone(), self.part_assets(), std::mem::take(&mut self.part_textures));
            let (tx, rx) = channel();
            std::thread::spawn(move || {
                let loaded = wanted
                    .into_iter()
                    .map(|model| {
                        let scene = part_scene(&gpu, &mut textures, &assets, &model);
                        if let Err(err) = &scene {
                            log::warn!("vehicle maker: {model}: {err:#}");
                        }
                        (model, scene.ok())
                    })
                    .collect();
                let _ = tx.send((loaded, textures));
            });
            self.parts_job = Some(rx);
        }
        let placed: Vec<(String, Mat4, bool)> = self
            .project
            .points
            .iter()
            .filter_map(|p| {
                let model = self.point_model(&p.name)?;
                let at = DVec3::from(self.point_world(p)).as_vec3();
                let turn = Mat4::from_translation(at) * Mat4::from_rotation_z((p.yaw_deg as f32).to_radians()) * Mat4::from_scale(Vec3::splat(p.scale as f32));
                let read = matches!(self.part_scenes.get(&model), Some(Some(_)));
                Some((model, turn, read))
            })
            .collect();
        let Some(view) = self.viewport.view.as_mut() else { return };
        if placed.is_empty() && view.renderer.scene_root.is_none() {
            return;
        }
        let root = view.renderer.scene_root.get_or_insert_with(|| SceneNode::new("vehicle_maker", None, "vehicle_maker"));
        let hung = root.children.iter().position(|c| c.name == POINT_MODELS);
        if hung.is_some() && placed == self.points_drawn {
            return;
        }
        if let Some(k) = hung {
            root.children.remove(k);
        }
        let mut node = SceneNode::new(POINT_MODELS, None, "vehicle_maker");
        for (model, turn, _) in &placed {
            if let Some(Some(scene)) = self.part_scenes.get(model) {
                let mut part = scene.clone();
                part.transform = *turn * part.transform;
                node.children.push(part);
            }
        }
        update_world_transforms(&mut node, Mat4::IDENTITY);
        root.children.push(node);
        self.points_drawn = placed;
    }

    fn draw_points(&mut self, ui: &Ui) {
        let _wrap = ui.push_text_wrap_pos(0.0);
        ui.text_wrapped("Pick a point, then click the body where its part's origin goes. B21_Vehicles' shared mods go on this vehicle once it has all their points.");
        if ui.radio_button_bool("Place with a click", self.tool == Tool::Points) {
            self.tool = Tool::Points;
        }
        tooltip(ui, "The Mod points tool: picking a point below takes it too.");
        flow(ui, check_width(ui, "Mirror R and L"));
        ui.checkbox("Mirror R and L", &mut self.point_mirror);
        tooltip(ui, "Placing or moving an R point puts its L partner across X (and the reverse); the left jets turn 180.");
        ui.separator_with_text("Shared mods");
        let before = self.project.clone();
        for (i, (m, placed)) in points::coverage(&self.project.points).into_iter().enumerate() {
            let n = m.parts.len();
            let colour = match placed {
                _ if placed == n => semantic_color(ui, "success"),
                0 => semantic_color(ui, "muted"),
                _ => semantic_color(ui, "warning"),
            };
            let text = ui.push_style_color(StyleColor::Text, colour);
            let open = ui.tree_node_config(format!("{placed}/{n}  {}###pm{i}", m.name)).default_open(placed > 0).push();
            drop(text);
            let Some(_open) = open else { continue };
            ui.text_disabled(m.hint);
            for (point, _) in m.parts {
                let on = self.project.points.iter().any(|p| p.name == *point);
                let label = format!("{point}{}##pp{i}{point}", if on { "  (placed)" } else { "" });
                if ui.selectable_config(label).selected(self.point.as_deref() == Some(*point)).build() {
                    self.point = Some(point.to_string());
                    self.tool = Tool::Points;
                }
            }
        }
        self.draw_own_points(ui);
        ui.separator_with_text("Picked point");
        let mut removed = false;
        if let Some(own) = self.point.as_ref().and_then(|name| self.project.own_points.iter_mut().find(|p| p.name == *name)) {
            begin_form(ui, "##own_model", 110.0, || {
                if path_row(ui, "Model", &mut own.model)
                    && let Some(path) = pick_file("Its part's model", MODEL_FILTERS, &own.model)
                {
                    own.model = path.to_string_lossy().into_owned();
                }
                tooltip(ui, "Its part's model, drawn at the point: as your mod's parts name it (under Meshes), or a file.");
            });
        }
        match self.point.clone() {
            None => ui.text_disabled("No point picked."),
            Some(name) => match self.project.points.iter().position(|p| p.name == name) {
                None => ui.text(format!("{name}: not placed yet; click the body.")),
                Some(k) => {
                    let known_node = |node: &str| node.is_empty() || node == "Lean" || self.project.parts.iter().any(|p| p.name == node);
                    let node_known = known_node(&self.project.points[k].node);
                    let p = &mut self.project.points[k];
                    ui.text(&name);
                    let mut at = p.at.map(|c| c as f32);
                    if ui.drag_float3(row(ui, "At", true), &mut at) {
                        p.at = at.map(f64::from);
                    }
                    tooltip(ui, "Game units in the vehicle's frame, or its node's when it names one.");
                    let mut scale = p.scale as f32;
                    if ui.drag_float(row(ui, "Scale", false), &mut scale) {
                        p.scale = f64::from(scale.max(0.05));
                    }
                    let mut yaw = p.yaw_deg as f32;
                    if ui.drag_float(row(ui, "Yaw (deg)", false), &mut yaw) {
                        p.yaw_deg = f64::from(yaw);
                    }
                    ui.input_text(row(ui, "Node", false), &mut p.node).build();
                    tooltip(ui, "The node At and the yaw are in; empty: the model's root. A motorcycle's gun hangs on its steering node, its bags and mini boosters on Lean.");
                    if !node_known {
                        ui.text_colored(semantic_color(ui, "warning"), "No part of that name is marked here: drawn in the vehicle's frame.");
                    }
                    if ui.button("Remove point") {
                        self.project.points.remove(k);
                        removed = true;
                    }
                }
            },
        }
        if self.project != before {
            if !removed && let Some(name) = self.point.clone() {
                self.follow_point(&name);
            }
            if !ui.is_mouse_dragging(MouseButton::Left) {
                self.undo.push(before);
                self.redo.clear();
            }
        }
        ui.separator_with_text("Fits");
        let coverage = points::coverage(&self.project.points);
        let taken: Vec<&str> = coverage.iter().filter(|(m, n)| *n == m.parts.len()).map(|(m, _)| m.name).collect();
        ui.text_wrapped(if taken.is_empty() { "It takes no shared mod yet.".to_string() } else { format!("It takes: {}.", taken.join(", ")) });
        for (m, n) in coverage.iter().filter(|(m, n)| *n > 0 && *n < m.parts.len()) {
            ui.text_colored(semantic_color(ui, "warning"), format!("{}: {n} of {} points; it fits only with all of them.", m.name, m.parts.len()));
        }
        ui.separator_with_text("Part models");
        let missing = self.part_scenes.values().filter(|s| s.is_none()).count();
        if missing > 0 {
            ui.text_colored(semantic_color(ui, "warning"), format!("{missing} part model(s) not found: give B21_Vehicles' folder."));
        }
        let dir = self.parts_dir.clone();
        begin_form(ui, "##parts_dir", 150.0, || {
            if path_row(ui, "B21_Vehicles folder", &mut self.parts_dir)
                && let Some(dir) = pick_folder("B21_Vehicles' folder", &self.parts_dir)
            {
                self.parts_dir = dir.to_string_lossy().into_owned();
            }
            tooltip(ui, "Where the part models are read from when the game's data lacks them: B21_Vehicles' mod folder (its Meshes, or data/Meshes, and its BA2s).");
        });
        if self.parts_dir != dir {
            self.part_scenes.retain(|_, s| s.is_some());
        }
    }

    fn draw_own_points(&mut self, ui: &Ui) {
        let names = self.own_names();
        let placed = names.iter().filter(|n| self.project.points.iter().any(|p| p.name == **n)).count();
        ui.separator_with_text(format!("Your own points ({placed}/{})", names.len()));
        ui.text_disabled("For a mod of yours: name each point as its parts' `point`. An R point mirrors to its L.");
        let mut remove = None;
        for name in &names {
            let on = self.project.points.iter().any(|p| p.name == *name);
            let label = format!("{name}{}##own{name}", if on { "  (placed)" } else { "" });
            if ui.selectable_config(label).selected(self.point.as_deref() == Some(name.as_str())).size([(ui.content_region_avail()[0] - button_width(ui, "x") - ui.clone_style().item_spacing()[0]).max(1.0), 0.0]).build() {
                self.point = Some(name.clone());
                self.tool = Tool::Points;
            }
            ui.same_line();
            if ui.small_button(format!("x##own_rm{name}")) {
                remove = Some(name.clone());
            }
        }
        if let Some(name) = remove {
            self.project.own_points.retain(|p| p.name != name);
            self.project.points.retain(|p| p.name != name);
        }
        ui.set_next_item_width(-(button_width(ui, "+ Point") + ui.clone_style().item_spacing()[0]));
        ui.input_text("##new_point", &mut self.new_point).hint("New point, e.g. MyGunR").build();
        ui.same_line();
        let name = self.new_point.trim().to_string();
        let taken = points::known(&name) || names.contains(&name);
        if ui.button("+ Point") && !name.is_empty() && !taken {
            self.project.own_points.push(OwnPoint { name: name.clone(), model: String::new() });
            self.point = Some(name);
            self.tool = Tool::Points;
            self.new_point.clear();
        }
        if taken {
            ui.text_colored(semantic_color(ui, "warning"), "That name is taken");
        }
    }

    fn export_blender(&mut self) {
        let Some(preview) = &self.preview else {
            self.status = "Open a model first.".into();
            return;
        };
        let pivots: HashMap<String, [f64; 3]> =
            self.hinges().into_iter().map(|h| (h.node, h.pivot)).chain(self.aims().into_iter().map(|a| (a.node, a.pivot))).collect();
        // Where the cutter puts each part's node: a wheel's at its hub, a turned part's on what it turns about.
        let mut nodes: Vec<(String, [f64; 3])> = self
            .project
            .parts
            .iter()
            .map(|part| {
                let at = match part.region {
                    Region::Wheel { centre, .. } => centre,
                    _ => pivots.get(&part.name).copied().or(part.pivot).or_else(|| self.middles.get(&part.name).copied()).unwrap_or_default(),
                };
                (part.name.clone(), at)
            })
            .collect();
        if self.project.vehicle.preset == crate::project::Preset::Bike {
            nodes.push(("Lean".into(), [0.0; 3]));
        }
        let placed: Vec<(String, [f64; 3], f64, f64)> = self.project.points.iter().map(|p| (p.name.clone(), self.point_world(p), p.yaw_deg, p.scale)).collect();
        let name = format!("{}.fbx", self.project.vehicle.id);
        let Some(path) = pick_save_file("Export for Blender", FBX_FILTERS, "fbx", &name, &self.out_dir) else { return };
        self.status = match blender_fbx(preview, &nodes, &placed).and_then(|bytes| Ok(std::fs::write(&path, bytes)?)) {
            Ok(()) => format!("Wrote {} with {} nodes and {} mod points", path.display(), nodes.len(), placed.len()),
            Err(err) => format!("Could not write the FBX: {err:#}"),
        };
    }

    fn export(&mut self) {
        let steering = self.steering();
        let (Some(source), Some(preview)) = (&self.source, &self.preview) else {
            self.status = "Open a model first.".into();
            return;
        };
        if self.out_dir.is_empty() {
            self.status = "Pick the mod folder to export into.".into();
            return;
        }
        let kept = preview.shapes.iter().flat_map(|s| s.triangles.iter().zip(&s.dropped).filter(|(_, d)| !**d).flat_map(|(t, _)| t.map(|i| s.positions[i])));
        let Some(extent) = bounds(kept) else {
            self.status = "The model is empty.".into();
            return;
        };
        let (screws, hinges, aims) = (self.screws(), self.hinges(), self.aims());
        match export(&self.project, source, &self.middles, steering.as_ref(), &screws, &hinges, &aims, extent, Path::new(&self.out_dir), self.target.as_ref()) {
            Ok(written) => {
                let names: Vec<String> = written.iter().map(|p| p.display().to_string()).collect();
                self.status = format!("Exported {}", names.join(", "));
            }
            Err(err) => self.status = format!("Export failed: {err:#}"),
        }
    }
}

impl Workspace for VehicleMakerWorkspace {
    fn id(&self) -> &str {
        "vehicle_maker"
    }
    fn name(&self) -> &str {
        "Vehicle Maker"
    }
    fn icon(&self) -> &str {
        "VEH"
    }
    fn dock_windows(&self) -> Vec<DockWindow> {
        let w = |label: &str, slot| DockWindow { label: label.into(), slot, visible_by_default: true };
        vec![
            w(VIEWPORT, DockSlot::Main),
            w(STEPS, DockSlot::Left),
            w(PART, DockSlot::Right),
            w(CATALOG, DockSlot::Right),
            w(SHAPES, DockSlot::Right),
            w(POINTS, DockSlot::Right),
        ]
    }
    fn window_flags(&self, label: &str) -> WindowFlags {
        if label == VIEWPORT { WindowFlags::NO_SCROLLBAR | WindowFlags::NO_SCROLL_WITH_MOUSE } else { WindowFlags::empty() }
    }
    fn draw_menu(&mut self, ui: &Ui) {
        if let Some(_menu) = ui.begin_menu("File") {
            self.draw_file_menu(ui);
        }
        if let Some(_menu) = ui.begin_menu("Edit") {
            if ui.menu_item_enabled_selected("Undo", Some("Ctrl+Z"), false, !self.undo.is_empty()) {
                self.step_back(false);
            }
            if ui.menu_item_enabled_selected("Redo", Some("Ctrl+Y"), false, !self.redo.is_empty()) {
                self.step_back(true);
            }
        }
    }
    fn draw(&mut self, ui: &Ui) -> anyhow::Result<()> {
        self.keys(ui);
        self.update_preview();
        if self.focus_part && !ui.is_mouse_down(MouseButton::Left) {
            toolkit_shell::view_menu::set_visible(PART, true);
            ui.set_window_focus(Some(&format!("###{PART}")));
        }
        let action = self.catalog.draw_popups(ui, &mut self.project);
        self.take_action(action);
        Ok(())
    }
    fn draw_window(&mut self, ui: &Ui, label: &str) -> anyhow::Result<()> {
        match label {
            STEPS => self.draw_steps(ui),
            SHAPES => self.draw_shapes(ui),
            PART => self.draw_part(ui),
            CATALOG => self.draw_catalog(ui),
            POINTS => self.draw_points(ui),
            VIEWPORT => ui.text_disabled("Viewport unavailable"),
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
        Some(UserGuide { title: "Vehicle Maker".into(), body: GUIDE.replace("\r\n", "\n"), window_id: "vehicle_maker_guide".into() })
    }
    fn open_file(&mut self, path: &Path) -> anyhow::Result<bool> {
        let ext = path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
        match ext.as_str() {
            "nif" if catalogs_near(path).1.len() == 1 => self.open_vehicle(path),
            "nif" | "fbx" => self.open_model(path),
            "json" => {
                let project = Project::from_spec(&std::fs::read_to_string(path)?)?;
                self.set_project(project, Some(path.to_path_buf()));
            }
            _ => return Ok(false),
        }
        Ok(true)
    }
    fn handle_file_drop(&mut self, paths: &[PathBuf], _pos: [f32; 2]) -> bool {
        paths.first().is_some_and(|path| self.open_file(path).unwrap_or(false))
    }
    fn apply_settings(&mut self, settings: &Map<String, Value>) {
        if let Some(dir) = settings.get("out_dir").and_then(Value::as_str) {
            self.out_dir = dir.to_string();
        }
        if let Some(dir) = settings.get("parts_dir").and_then(Value::as_str) {
            self.parts_dir = dir.to_string();
        }
    }
    fn collect_settings(&self) -> Map<String, Value> {
        let mut map = Map::new();
        map.insert("out_dir".into(), json!(self.out_dir));
        map.insert("parts_dir".into(), json!(self.parts_dir));
        map
    }
}

fn part_scene(gpu: &renderer::Gpu, textures: &mut TextureCache, assets: &AssetContext, model: &str) -> anyhow::Result<SceneNode> {
    let found = if Path::new(model).is_absolute() { Some(ResolvedTexture::File(model.into())) } else { textures.resolve_texture_path(assets, model) };
    let bytes = match found {
        Some(ResolvedTexture::File(path)) => std::fs::read(path)?,
        Some(ResolvedTexture::Bytes(bytes)) => bytes,
        None => anyhow::bail!("not found in the game's data or B21_Vehicles' folder"),
    };
    let nif = NifFile::from_bytes(&bytes, None).map_err(|err| anyhow::anyhow!("{err:?}"))?;
    rebuild_scene_from_nif(gpu, textures, &nif, assets, model).map_err(|err| anyhow::anyhow!("{err:#}"))
}

fn same_mesh(a: &Preview, b: &Preview) -> bool {
    a.shapes.len() == b.shapes.len()
        && a.shapes.iter().zip(&b.shapes).all(|(a, b)| a.name == b.name && a.positions == b.positions && a.triangles == b.triangles)
}

fn middle_of(positions: &[[f64; 3]], triangle: [usize; 3]) -> [f64; 3] {
    let c = triangle.map(|i| positions[i]);
    [0, 1, 2].map(|k| (c[0][k] + c[1][k] + c[2][k]) / 3.0)
}

fn show_shapes(node: &mut SceneNode, hidden: &HashSet<String>, isolate: bool) {
    if !node.meshes.is_empty() {
        node.visible = !isolate && !hidden.contains(&node.name);
    }
    node.children.iter_mut().for_each(|child| show_shapes(child, hidden, isolate));
}

#[cfg(test)]
mod tests {
    use nif_core::vehicle_cut::PreviewShape;

    use super::*;

    fn square(parts: &[&str], part: Vec<Option<usize>>, z: f64) -> Preview {
        let shape = PreviewShape {
            name: "Body".into(),
            positions: vec![[0.0, 0.0, z], [1.0, 0.0, z], [0.0, 1.0, z], [1.0, 1.0, z]],
            triangles: vec![[0, 1, 2], [1, 3, 2], [0, 2, 3]],
            dropped: vec![false; 3],
            part,
        };
        Preview { parts: parts.iter().map(|p| p.to_string()).collect(), shapes: vec![shape], nif: NifFile::default() }
    }

    fn land(ws: &mut VehicleMakerWorkspace, preview: Preview) {
        let (tx, rx) = channel();
        tx.send(Ok(preview)).unwrap();
        ws.job = Some(rx);
        ws.update_preview();
    }

    #[test]
    fn selected_and_painted_wheels_reach_the_preview_model_and_catalog() {
        let source = crate::export::tests::boxes_nif(&[
            ([0.0, 0.0, 40.0], [50.0, 150.0, 30.0]),
            ([-70.0, 120.0, 20.0], [10.0, 20.0, 4.0]),
            ([-70.0, -120.0, 20.0], [10.0, 20.0, 4.0]),
        ]);
        let preview_of = |p: &Project| preview(&source, &[], &Spec::parse(&p.spec(&Middles::new()).to_string()).unwrap()).unwrap();
        let mut ws = VehicleMakerWorkspace::default();
        ws.preview = Some(preview_of(&ws.project));
        ws.apply_tool(0, 12, [0.0; 3], true, false);
        ws.set_part_kind(0, PartKind::Wheel);
        ws.start_part();
        ws.paint(&(24..36).map(|t| (0, t)).collect::<Vec<_>>(), false);
        ws.set_part_kind(1, PartKind::Wheel);
        ws.preview = Some(preview_of(&ws.project));
        assert_eq!(ws.part_counts(), [12, 12]);
        let dir = tempfile::tempdir().unwrap();
        let extent = ([-80.0, -150.0, 0.0], [50.0, 150.0, 70.0]);
        let written = export(&ws.project, &source, &Middles::new(), None, &[], &[], &[], extent, dir.path(), None).unwrap();
        let (entry, nodes) = crate::export::tests::exported(&written);
        for (index, (name, y)) in [("WheelFL", 120.0), ("WheelRL", -120.0)].into_iter().enumerate() {
            assert_eq!(nodes[name], [-70.0, y, 20.0]);
            assert_eq!(entry["wheels"][index]["node"], name);
            assert_eq!(entry["wheels"][index]["axle"], index);
        }
    }

    #[test]
    fn a_car_can_mount_a_turret_and_gun_without_tracks_or_skid_steering() {
        use crate::project::{MUZZLE, Preset};
        let source = crate::export::tests::boxes_nif(&[
            ([0.0, 0.0, 40.0], [50.0, 150.0, 30.0]),
            ([-70.0, 120.0, 20.0], [10.0, 20.0, 4.0]),
            ([70.0, 120.0, 20.0], [10.0, 20.0, 4.0]),
            ([-70.0, -120.0, 20.0], [10.0, 20.0, 4.0]),
            ([70.0, -120.0, 20.0], [10.0, 20.0, 4.0]),
            ([0.0, -10.0, 85.0], [25.0, 30.0, 15.0]),
            ([0.0, 60.0, 90.0], [2.0, 40.0, 2.0]),
        ]);
        let mut ws = VehicleMakerWorkspace::default();
        let turret = PartKind::Tank(TankPart::Turret);
        let gun = PartKind::Tank(TankPart::Gun);
        let choices = PartKind::choices(&ws.project);
        assert!(choices.contains(&turret) && choices.contains(&gun));
        assert!(!choices.contains(&PartKind::Tank(TankPart::Track)));
        let spec = Spec::parse(&ws.project.spec(&Middles::new()).to_string()).unwrap();
        ws.preview = Some(preview(&source, &[], &spec).unwrap());
        for k in 0..5 {
            ws.apply_tool(0, 12 * (k + 1), [0.0; 3], true, false);
            ws.set_part_kind(k, if k == 4 { turret } else { PartKind::Wheel });
        }
        let dir = tempfile::tempdir().unwrap();
        let extent = ([-80.0, -150.0, 0.0], [80.0, 150.0, 100.0]);
        let write = |ws: &VehicleMakerWorkspace| export(&ws.project, &source, &Middles::new(), None, &[], &[], &ws.aims(), extent, dir.path(), None);
        let (unarmed, base) = crate::export::tests::exported(&write(&ws).unwrap());
        assert_eq!(base[TURRET], [0.0, -10.0, 70.0]);
        assert!(!base.contains_key(MUZZLE));
        assert!(unarmed.get("weapon").is_none());
        assert_eq!(unarmed["turret"]["pitch_deg_per_s"], 0.0);
        ws.start_part();
        ws.paint(&(72..84).map(|t| (0, t)).collect::<Vec<_>>(), false);
        ws.set_part_kind(5, gun);
        ws.project = Project::from_spec(&ws.project.spec(&Middles::new()).to_string()).unwrap();
        assert_eq!(ws.project.vehicle.preset, Preset::Car);
        let (entry, nodes) = crate::export::tests::exported(&write(&ws).unwrap());
        assert_eq!(entry["wheels"], unarmed["wheels"]);
        assert_eq!(entry["wheels"][0]["steers"], true);
        assert_eq!(entry["wheels"][3]["handbrake"], true);
        assert_eq!(entry["physics"]["steering"], Preset::Car.template()["physics"]["steering"]);
        assert!(["skid_steer", "tracks", "chains"].iter().all(|key| entry.get(key).is_none()));
        assert_eq!(nodes[TURRET], [0.0, -10.0, 70.0]);
        assert_eq!(nodes[GUN], [0.0, 30.0, 20.0]);
        assert_eq!(nodes[MUZZLE], [0.0, 80.0, 0.0]);
        assert_eq!(entry["weapon"], Preset::Tank.template()["weapon"]);
        assert_eq!(entry["turret"]["muzzle_node"], MUZZLE);
        assert_eq!(entry["turret"]["muzzles"][0]["node"], MUZZLE);
        assert_eq!(ws.project.vehicle.entry, Preset::Car.template());
        ws.tool = Tool::Pivot;
        ws.select_part(5);
        assert_eq!(ws.selected_pivot(), Some([0.0, 20.0, 90.0]));
        ws.select_part(4);
        ws.middles.insert(TURRET.into(), [0.0, -10.0, 85.0]);
        assert_eq!(ws.selected_pivot(), Some([0.0, -10.0, 70.0]));
        let original = ws.project.clone();
        for x in [1.0, 3.0, 5.0] {
            let world = Mat4::from_translation(Vec3::new(x, -10.0, 70.0));
            ws.apply_gizmo(GizmoOutput { manipulated: Some(world), using: true, ..Default::default() });
        }
        ws.apply_gizmo(GizmoOutput::default());
        assert_eq!(ws.project.parts[4].region, original.parts[4].region);
        ws.step_back(false);
        assert_eq!(ws.project, original);
        ws.step_back(true);
        ws.project = Project::from_spec(&ws.project.spec(&ws.middles).to_string()).unwrap();
        let (_, moved) = crate::export::tests::exported(&write(&ws).unwrap());
        assert_eq!(moved[TURRET], [5.0, -10.0, 70.0]);
        assert_eq!(moved[GUN], [-5.0, 30.0, 20.0]);
        assert_eq!(moved[MUZZLE], nodes[MUZZLE]);
        ws.set_part_kind(5, PartKind::General);
        assert!(ws.project.entry(None, &[], &[], &ws.aims()).get("weapon").is_none());
        ws.set_part_kind(5, gun);
        ws.project.vehicle.entry["weapon"] = json!("Custom.esp|000800");
        ws.project.vehicle.entry["turret"] = json!({"name": "Roof gun", "muzzles": [{"travel": 3.0}]});
        let (custom, _) = crate::export::tests::exported(&write(&ws).unwrap());
        assert_eq!(custom["weapon"], "Custom.esp|000800");
        assert_eq!(custom["turret"]["name"], "Roof gun");
        assert_eq!(custom["turret"]["muzzles"][0]["travel"], 3.0);
        assert!(custom["turret"].get("projectile").is_none());
        ws.delete_part(4);
        assert!(write(&ws).unwrap_err().to_string().contains("turret"));
    }

    #[test]
    fn the_pivot_gizmo_and_mod_point_gizmo_move_only_their_own_target() {
        let mut ws = VehicleMakerWorkspace::default();
        let region = Region::Ball { centre: [5.0; 3], radius: 8.0 };
        ws.add_part(region.clone());
        ws.middles.insert(ws.project.parts[0].name.clone(), [5.0; 3]);
        ws.point = Some("RoofGun".into());
        ws.project.points.push(ModPoint::new("RoofGun", [1.0; 3]));
        ws.tool = Tool::Pivot;
        assert!(ws.handles().is_empty());
        assert_eq!(ws.selected_pivot(), Some([5.0; 3]));
        ws.apply_gizmo(GizmoOutput { manipulated: Some(Mat4::from_translation(Vec3::splat(7.0))), ..Default::default() });
        assert_eq!(ws.project.parts[0].region, region);
        assert_eq!(ws.project.points[0].at, [1.0; 3]);
        let spec = ws.project.spec(&ws.middles);
        let ball = &spec["balls"][&ws.project.parts[0].name];
        assert_eq!(ball["centre"], json!([5.0, 5.0, 5.0]));
        assert_eq!(ball["pivot"], json!([7.0, 7.0, 7.0]));
        ws.tool = Tool::Points;
        let world = Mat4::from_translation(Vec3::splat(9.0)) * Mat4::from_rotation_z(1.0) * Mat4::from_scale(Vec3::splat(2.0));
        ws.apply_gizmo(GizmoOutput { manipulated: Some(world), ..Default::default() });
        assert_eq!(ws.project.parts[0].pivot, Some([7.0; 3]));
        assert_eq!(ws.project.points[0].at, [9.0; 3]);
        assert!((ws.project.points[0].scale - 2.0).abs() < 1e-5);
        assert!((ws.project.points[0].yaw_deg.to_radians() - 1.0).abs() < 1e-5);
    }

    #[test]
    fn choosing_wheel_fits_only_the_painted_faces_and_keeps_the_selection() {
        let mut ws = VehicleMakerWorkspace::default();
        let mut mesh = square(&[], vec![None; 3], 0.0);
        mesh.shapes[0].positions = vec![[-80.0, 100.0, 0.0], [-60.0, 140.0, 0.0], [-80.0, 120.0, 40.0], [200.0; 3]];
        ws.preview = Some(mesh);
        ws.paint(&[(0, 0)], false);
        let painted = ws.project.parts[0].region.clone();
        ws.set_part_kind(0, PartKind::Wheel);
        assert_eq!(ws.selected, Some(0));
        assert_eq!(ws.project.parts.len(), 1);
        assert_eq!(ws.project.wheels().next(), Some(("WheelFL", [-70.0, 120.0, 20.0], 20.0, 20.0)));
        let spec = ws.project.spec(&Middles::new()).to_string();
        let cut = Spec::parse(&spec).unwrap();
        assert_eq!(cut.wheel_sizes["WheelFL"], [20.0, 20.0]);
        assert!(cut.picks.is_empty());
        ws.preview.as_mut().unwrap().shapes[0].part.fill(None);
        assert_eq!(ws.wheel_fit(&ws.project.parts[0]), Some(ws.project.parts[0].region.clone()));
        ws.step_back(false);
        assert_eq!(ws.project.parts[0].region, painted);
        ws.step_back(true);
        assert_eq!(ws.project, Project::from_spec(&spec).unwrap());
        ws.project.sliced.push("WheelFL".into());
        ws.set_part_kind(0, PartKind::Steering);
        assert_eq!(ws.project.parts[0].name, STEERING);
        assert_eq!(ws.project.parts[0].region, painted);
        assert!(ws.project.sliced.is_empty());
        assert_eq!(ws.project.wheels().count(), 0);
    }

    #[test]
    fn selecting_an_existing_piece_edits_it_without_repainting_or_overwriting_other_parts() {
        let mut ws = VehicleMakerWorkspace::default();
        let mut mesh = square(&[], vec![None; 3], 0.0);
        mesh.shapes.extend(square(&[], vec![None; 3], 2.0).shapes);
        ws.preview = Some(mesh);
        ws.apply_tool(0, 0, [0.0; 3], true, false);
        ws.set_part_kind(0, PartKind::Steering);
        ws.apply_tool(1, 0, [0.0; 3], true, false);
        assert_eq!(ws.selected, Some(1));
        let before = ws.project.clone();
        ws.set_part_kind(1, PartKind::Steering);
        assert_eq!(ws.project, before);
        ws.apply_tool(0, 1, [0.0; 3], true, false);
        assert_eq!(ws.selected, Some(0));
        assert_eq!(ws.project, before);
        ws.set_part_kind(0, PartKind::General);
        assert_ne!(ws.project.parts[0].name, STEERING);
        assert_eq!(ws.project.parts[0].region, before.parts[0].region);
    }

    #[test]
    fn quick_wheels_are_independent_and_old_wheels_can_be_reclassified() {
        let mut ws = VehicleMakerWorkspace::default();
        let mut mesh = square(&[], vec![None; 3], 0.0);
        mesh.shapes.extend(square(&[], vec![None; 3], 2.0).shapes);
        ws.preview = Some(mesh);
        ws.tool = Tool::Wheel;
        ws.apply_tool(0, 0, [0.0; 3], true, false);
        ws.apply_tool(1, 0, [0.0; 3], true, false);
        assert_eq!(ws.project.wheels().count(), 2);
        assert_ne!(ws.project.parts[0].name, ws.project.parts[1].name);
        let spec = ws.project.spec(&Middles::new());
        assert!(spec["_maker"]["parts"][0].get("selection").is_none());
        ws.project = Project::from_spec(&spec.to_string()).unwrap();
        ws.preview = Some(square(&[&ws.project.parts[1].name], vec![Some(0); 3], 2.0));
        ws.set_part_kind(1, PartKind::General);
        assert!(matches!(&ws.project.parts[1].region, Region::Paint { points } if points.len() == 3));
        assert_eq!(ws.project.wheels().count(), 1);
    }

    #[test]
    fn preset_types_replace_each_other_and_track_links_restore_paint() {
        use crate::project::Preset;
        let mut ws = VehicleMakerWorkspace::default();
        ws.preview = Some(square(&[], vec![None; 3], 0.0));
        ws.apply_tool(0, 0, [0.0; 3], true, false);
        let original = ws.project.parts[0].region.clone();
        let flap = PartKind::Surface(Surface::Flap);
        let track = PartKind::Tank(TankPart::Track);
        assert!(!PartKind::choices(&ws.project).contains(&flap));
        ws.take_action(Some(Action::ChangeType(Preset::Plane)));
        assert!(PartKind::choices(&ws.project).contains(&flap));
        assert!(!PartKind::choices(&ws.project).contains(&track));
        ws.set_part_kind(0, PartKind::Spinner);
        assert_eq!(ws.project.parts[0].name, "Propeller");
        ws.set_part_kind(0, flap);
        assert_eq!(ws.project.parts[0].name, "Part0");
        assert!(ws.project.parts[0].screw.is_none());
        assert_eq!(ws.hinges()[0].kind, Surface::Flap);
        ws.take_action(Some(Action::ChangeType(Preset::Tank)));
        assert_eq!(ws.project.vehicle.preset, Preset::Tank);
        assert_eq!(ws.selected, Some(0));
        assert_eq!(ws.project.parts[0].region, original);
        assert!(PartKind::choices(&ws.project).contains(&track));
        ws.step_back(false);
        assert_eq!(ws.project.vehicle.preset, Preset::Plane);
        assert!(!PartKind::choices(&ws.project).contains(&track));
        ws.step_back(true);
        assert!(ws.project.is_tank());
        ws.set_part_kind(0, track);
        assert!(ws.project.parts[0].surface.is_none());
        assert_eq!(ws.project.track_links().next().unwrap().1, [0.0, 1.0, 0.0, 1.0, 0.0, 0.0]);
        ws.set_part_kind(0, PartKind::Tank(TankPart::Turret));
        assert_eq!(ws.project.parts[0].name, TURRET);
        assert_eq!(ws.project.parts[0].region, original);
        ws.set_part_kind(0, PartKind::Wheel);
        assert!(ws.project.parts[0].tank.is_none());
    }

    #[test]
    fn renaming_an_assigned_wheel_keeps_the_cut_and_attached_points_together() {
        let mut ws = VehicleMakerWorkspace::default();
        ws.preview = Some(square(&[], vec![None; 3], 0.0));
        ws.apply_tool(0, 0, [0.0; 3], true, false);
        let mut point = ModPoint::new("Mount", [0.0; 3]);
        point.node = "Part0".into();
        ws.project.points.push(point);
        ws.set_part_kind(0, PartKind::Wheel);
        let name = ws.project.parts[0].name.clone();
        assert_eq!(ws.project.points[0].node, name);
        ws.project.sliced.push(name);
        ws.rename_part(0, "Front".into());
        assert_eq!(ws.project.points[0].node, "Front");
        assert_eq!(ws.project.sliced, ["Front"]);
        assert_eq!(ws.part_counts(), [3]);
        assert!(ws.project.parts[0].original_name.is_none());
        ws.delete_part(0);
        assert!(ws.project.sliced.is_empty());
    }

    #[test]
    fn paint_shows_at_once_and_outlives_a_preview_cut_before_it() {
        let mut ws = VehicleMakerWorkspace::default();
        ws.preview = Some(square(&["Part0"], vec![None, None, Some(0)], 0.0));
        let held = ws.triangle_middle(0, 2);
        ws.project.parts.push(Part::new("Part0".into(), Region::Paint { points: vec![held] }));

        ws.paint(&[(0, 0), (0, 2)], false);
        let shown = |ws: &VehicleMakerWorkspace| ws.preview.as_ref().unwrap().shapes[0].part.clone();
        assert_eq!(ws.preview.as_ref().unwrap().parts, ["Part0", "Part1"]);
        // Part0 keeps the triangle it held: which paint part takes it is the cut's call.
        assert_eq!(shown(&ws), [Some(1), None, Some(0)]);
        assert!(ws.recolour && !ws.model_dirty);

        land(&mut ws, square(&["Part0"], vec![None, None, Some(0)], 0.0));
        assert_eq!(shown(&ws), [Some(1), None, Some(0)]);
        assert!(!ws.scene_dirty);

        ws.paint(&[(0, 0), (0, 2)], true);
        assert_eq!(shown(&ws), [None, None, Some(0)]);

        land(&mut ws, square(&["Part0"], vec![None, None, Some(0)], 1.0));
        assert!(ws.scene_dirty);
    }
}
