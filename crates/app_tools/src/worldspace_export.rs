//! Worldspace Export: placed references of one worldspace -> a composed FBX scene plus a `.worldspace.json` manifest.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use esp_authoring_core::normalize_form_id;
use esp_authoring_core::plugin_runtime::{ParsedItem, ParsedPlugin, ParsedRecord, parse_plugin_file_eager_compressed};
use fbx_native::{ExportScene, FbxExportOptions};
use nif_core_native::model::NifFile;
use serde_json::{Value, json};
use tool_window::ToolWindow;
use ui_kit::dear_app::imgui::{ChildFlags, Ui};
use ui_kit::dialogs::{pick_file, pick_folder, pick_save_file};
use ui_kit::widgets::{begin_form, combo_field, path_row, scaled};

use crate::common::{Batch, Outcome, write_text_py};

pub const PLACED_REFERENCE_SIGNATURES: [&str; 10] = ["REFR", "ACHR", "PGRE", "PMIS", "PHZD", "PARW", "PBAR", "PBEA", "PCON", "PFLA"];
const WORLD_CHILDREN_GROUP_TYPE: i32 = 1;
const CELL_CHILDREN_GROUP_TYPES: [i32; 4] = [6, 8, 9, 10];

#[derive(Clone, Debug, PartialEq)]
pub struct WorldspaceInfo {
    pub form_id: u32,
    pub editor_id: String,
    pub name: String,
    pub plugin_name: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CellInfo {
    pub form_id: u32,
    pub editor_id: String,
    pub worldspace_form_id: u32,
    pub plugin_name: String,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlacementTransform {
    pub position: [f64; 3],
    /// Radians, as stored in the REFR `DATA`.
    pub rotation: [f64; 3],
    pub scale: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PlacementEntry {
    pub source_form_id: u32,
    pub base_form_id: u32,
    pub plugin_name: String,
    pub worldspace_form_id: u32,
    pub cell_form_id: u32,
    pub model_path: String,
    pub transform: PlacementTransform,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ResolvedPlacement {
    pub entry: PlacementEntry,
    pub resolved_mesh_path: PathBuf,
    pub transform: PlacementTransform,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SkippedPlacement {
    pub entry: PlacementEntry,
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ExportManifest {
    pub origin: [f64; 3],
    pub placements: Vec<ResolvedPlacement>,
    pub skipped: Vec<SkippedPlacement>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct WorldspaceExportResult {
    pub fbx_path: PathBuf,
    pub manifest_path: PathBuf,
    pub placement_count: usize,
    pub skipped_count: usize,
}

fn sub<'a>(record: &'a ParsedRecord, signature: &str) -> Option<&'a [u8]> {
    record.subrecords.iter().find(|s| s.signature == signature).map(|s| s.data.as_ref())
}

/// The zstring up to the first NUL, cp1252.
fn record_text(record: &ParsedRecord, signature: &str) -> String {
    let Some(data) = sub(record, signature) else { return String::new() };
    let end = data.iter().position(|b| *b == 0).unwrap_or(data.len());
    encoding_rs::WINDOWS_1252.decode(&data[..end]).0.trim().to_owned()
}

fn f32_at(data: &[u8], index: usize) -> f64 {
    f64::from(f32::from_le_bytes(data[index * 4..index * 4 + 4].try_into().expect("4 bytes")))
}

pub fn parse_reference_transform(record: &ParsedRecord) -> PlacementTransform {
    let (mut position, mut rotation) = ([0.0; 3], [0.0; 3]);
    if let Some(data) = sub(record, "DATA").filter(|d| d.len() >= 24) {
        position = std::array::from_fn(|i| f32_at(data, i));
        rotation = std::array::from_fn(|i| f32_at(data, i + 3));
    }
    let scale = sub(record, "XSCL").filter(|d| d.len() >= 4).map_or(1.0, |d| f32_at(d, 0));
    PlacementTransform { position, rotation, scale }
}

pub fn canonical_model_path(path: &str) -> String {
    let normalized = path.replace('\\', "/").trim().to_lowercase();
    let normalized = normalized.trim_start_matches('/');
    normalized.strip_prefix("meshes/").unwrap_or(normalized).to_owned()
}

/// First non-empty model subrecord; `ARMO` prefers the male world model `MOD2`.
pub fn extract_model_path(record: &ParsedRecord) -> Option<String> {
    let order: [&str; 4] = if record.signature == "ARMO" { ["MOD2", "MODL", "MOD3", "MOD4"] } else { ["MODL", "MOD2", "MOD3", "MOD4"] };
    order.iter().filter(|s| sub(record, s).is_some()).map(|s| record_text(record, s)).find(|v| !v.is_empty()).map(|v| canonical_model_path(&v))
}

/// Walks each component, matching names case-insensitively.
fn case_insensitive_path(path: &Path) -> Option<PathBuf> {
    let mut components = path.components();
    let mut current = PathBuf::from(components.next()?.as_os_str());
    for part in components {
        if !current.is_dir() {
            return None;
        }
        let wanted = part.as_os_str().to_string_lossy().to_lowercase();
        let found = std::fs::read_dir(&current).ok()?.flatten().find(|e| e.file_name().to_string_lossy().to_lowercase() == wanted)?;
        current = found.path();
    }
    Some(current)
}

fn existing_file(candidate: PathBuf) -> Option<PathBuf> {
    if candidate.is_file() {
        return Some(candidate);
    }
    case_insensitive_path(&candidate).filter(|p| p.is_file())
}

pub fn resolve_mesh_path(model_path: &str, mesh_roots: &[PathBuf]) -> Option<PathBuf> {
    // Per-component join so the manifest prints native separators.
    let rel: PathBuf = canonical_model_path(model_path).split('/').collect();
    mesh_roots.iter().find_map(|root| [root.join(&rel), root.join("Meshes").join(&rel), root.join("meshes").join(&rel)].into_iter().find_map(existing_file))
}

pub fn build_export_manifest(placements: &[PlacementEntry], mesh_roots: &[PathBuf], normalize_origin: bool) -> ExportManifest {
    let origin = if normalize_origin && !placements.is_empty() {
        let n = placements.len() as f64;
        std::array::from_fn(|i| placements.iter().map(|p| p.transform.position[i]).sum::<f64>() / n)
    } else {
        [0.0; 3]
    };
    let (mut resolved, mut skipped) = (Vec::new(), Vec::new());
    for entry in placements {
        match resolve_mesh_path(&entry.model_path, mesh_roots) {
            Some(path) => {
                let mut transform = entry.transform;
                transform.position = std::array::from_fn(|i| transform.position[i] - origin[i]);
                resolved.push(ResolvedPlacement { entry: entry.clone(), resolved_mesh_path: path, transform });
            }
            None => skipped.push(SkippedPlacement { entry: entry.clone(), reason: "missing_mesh".into() }),
        }
    }
    ExportManifest { origin, placements: resolved, skipped }
}

fn group_label_form_id(label: [u8; 4]) -> u32 {
    u32::from_le_bytes(label)
}

/// Every record with its enclosing worldspace and cell form ids.
fn walk_records<'a>(items: &'a [ParsedItem], world: Option<u32>, cell: Option<u32>, out: &mut Vec<(&'a ParsedRecord, Option<u32>, Option<u32>)>) {
    for item in items {
        match item {
            ParsedItem::Record(record) => out.push((record, world, cell)),
            ParsedItem::Group(group) => {
                let (w, c) = if group.group_type == WORLD_CHILDREN_GROUP_TYPE {
                    (Some(group_label_form_id(group.label)), None)
                } else if CELL_CHILDREN_GROUP_TYPES.contains(&group.group_type) {
                    (world, Some(group_label_form_id(group.label)))
                } else {
                    (world, cell)
                };
                walk_records(&group.children, w, c, out);
            }
        }
    }
}

fn records(items: &[ParsedItem]) -> Vec<(&ParsedRecord, Option<u32>, Option<u32>)> {
    let mut out = Vec::new();
    walk_records(items, None, None, &mut out);
    out
}

pub fn list_worldspaces(items: &[ParsedItem], plugin_name: &str) -> Vec<WorldspaceInfo> {
    records(items)
        .into_iter()
        .filter(|(r, _, _)| r.signature == "WRLD")
        .map(|(r, _, _)| WorldspaceInfo { form_id: r.form_id, editor_id: record_text(r, "EDID"), name: record_text(r, "FULL"), plugin_name: plugin_name.to_owned() })
        .collect()
}

pub fn list_cells(items: &[ParsedItem], worldspace_form_id: u32, plugin_name: &str) -> Vec<CellInfo> {
    records(items)
        .into_iter()
        .filter(|(r, w, _)| r.signature == "CELL" && *w == Some(worldspace_form_id))
        .map(|(r, _, _)| CellInfo { form_id: r.form_id, editor_id: record_text(r, "EDID"), worldspace_form_id, plugin_name: plugin_name.to_owned() })
        .collect()
}

pub fn extract_placements(
    items: &[ParsedItem],
    plugin_name: &str,
    resolve_base_record: &dyn Fn(u32) -> Option<ParsedRecord>,
    worldspace_form_id: u32,
    cell_form_ids: Option<&BTreeSet<u32>>,
) -> Vec<PlacementEntry> {
    let selected = cell_form_ids.filter(|c| !c.is_empty());
    let mut placements = Vec::new();
    for (record, world, cell) in records(items) {
        if !PLACED_REFERENCE_SIGNATURES.contains(&record.signature.as_str()) || world != Some(worldspace_form_id) {
            continue;
        }
        if selected.is_some_and(|s| !cell.is_some_and(|c| s.contains(&c))) {
            continue;
        }
        let Some(name) = sub(record, "NAME").filter(|d| d.len() >= 4) else { continue };
        let base_form_id = u32::from_le_bytes(name[..4].try_into().expect("4 bytes"));
        let Some(model_path) = resolve_base_record(base_form_id).and_then(|b| extract_model_path(&b)) else { continue };
        placements.push(PlacementEntry {
            source_form_id: record.form_id,
            base_form_id,
            plugin_name: plugin_name.to_owned(),
            worldspace_form_id,
            cell_form_id: cell.unwrap_or(0),
            model_path,
            transform: parse_reference_transform(record),
        });
    }
    placements
}

/// The active plugin and its masters (found beside it or in `Data/`), indexed by `(plugin, object id)`.
pub struct LoadedPluginBundle {
    pub active: ParsedPlugin,
    index: HashMap<(String, u32), ParsedRecord>,
}

impl LoadedPluginBundle {
    pub fn new(active: ParsedPlugin, masters: Vec<ParsedPlugin>) -> Self {
        let mut index = HashMap::new();
        for plugin in masters.iter().chain(std::iter::once(&active)) {
            let name = plugin.plugin_name.to_lowercase();
            for (record, _, _) in records(&plugin.root_items) {
                index.insert((name.clone(), record.form_id & 0x00FF_FFFF), record.clone());
            }
        }
        Self { active, index }
    }

    pub fn load(plugin_path: &Path, game: &str, master_search_paths: &[PathBuf]) -> Result<Self, String> {
        let parse = |p: &Path| parse_plugin_file_eager_compressed(&p.display().to_string(), Some(game.to_owned())).map_err(|e| e.to_string());
        let mut search = vec![plugin_path.parent().unwrap_or(Path::new("")).to_path_buf()];
        search.extend(master_search_paths.iter().cloned());
        let active = parse(plugin_path)?;
        let mut loaded: HashMap<String, ParsedPlugin> = HashMap::new();
        let mut pending: Vec<String> = active.header.masters.clone();
        while let Some(master) = pending.pop() {
            let key = master.to_lowercase();
            if key == active.plugin_name.to_lowercase() || loaded.contains_key(&key) {
                continue;
            }
            let Some(path) = search.iter().find_map(|root| [root.join(&master), root.join("Data").join(&master)].into_iter().find_map(existing_file)) else { continue };
            let plugin = parse(&path)?;
            pending.extend(plugin.header.masters.iter().cloned());
            loaded.insert(key, plugin);
        }
        Ok(Self::new(active, loaded.into_values().collect()))
    }

    pub fn list_worldspaces(&self) -> Vec<WorldspaceInfo> {
        list_worldspaces(&self.active.root_items, &self.active.plugin_name)
    }

    pub fn list_cells(&self, worldspace_form_id: u32) -> Vec<CellInfo> {
        list_cells(&self.active.root_items, worldspace_form_id, &self.active.plugin_name)
    }

    pub fn resolve_base_record(&self, raw_form_id: u32) -> Option<ParsedRecord> {
        let form = normalize_form_id(raw_form_id, &self.active.plugin_name, &self.active.header.masters);
        let plugin = form.plugin.unwrap_or_else(|| self.active.plugin_name.clone()).to_lowercase();
        self.index.get(&(plugin, form.object_id)).cloned()
    }

    pub fn extract_placements(&self, worldspace_form_id: u32, cell_form_ids: Option<&BTreeSet<u32>>) -> Vec<PlacementEntry> {
        extract_placements(&self.active.root_items, &self.active.plugin_name, &|id| self.resolve_base_record(id), worldspace_form_id, cell_form_ids)
    }
}

fn format_form_id(form_id: u32) -> String {
    if form_id <= 0x00FF_FFFF { format!("{form_id:06X}") } else { format!("{form_id:08X}") }
}

fn entry_json(e: &PlacementEntry) -> serde_json::Map<String, Value> {
    let Value::Object(map) = json!({
        "source_form_id": format_form_id(e.source_form_id),
        "base_form_id": format_form_id(e.base_form_id),
        "plugin_name": e.plugin_name,
        "worldspace_form_id": format_form_id(e.worldspace_form_id),
        "cell_form_id": format_form_id(e.cell_form_id),
        "model_path": e.model_path,
    }) else {
        unreachable!()
    };
    map
}

pub fn manifest_to_json(manifest: &ExportManifest) -> Value {
    let placements: Vec<Value> = manifest
        .placements
        .iter()
        .map(|p| {
            let mut map = entry_json(&p.entry);
            map.insert("resolved_mesh_path".into(), json!(p.resolved_mesh_path.display().to_string()));
            map.insert("position".into(), json!(p.transform.position));
            map.insert("rotation".into(), json!(p.transform.rotation));
            map.insert("scale".into(), json!(p.transform.scale));
            Value::Object(map)
        })
        .collect();
    let skipped: Vec<Value> = manifest
        .skipped
        .iter()
        .map(|s| {
            let mut map = entry_json(&s.entry);
            map.insert("reason".into(), json!(s.reason));
            Value::Object(map)
        })
        .collect();
    json!({"origin": manifest.origin, "placements": placements, "skipped": skipped})
}

fn safe_node_name(value: &str) -> String {
    let file = value.replace('\\', "/");
    let file = file.rsplit('/').next().unwrap_or("");
    let stem = file.rsplit_once('.').map_or(file, |(s, _)| s);
    let cleaned: String = stem.chars().map(|c| if c.is_alphanumeric() || c == '_' || c == '-' { c } else { '_' }).collect();
    if cleaned.is_empty() { "placement".into() } else { cleaned }
}

fn mat_mul(a: &[[f64; 3]; 3], b: &[[f64; 3]; 3]) -> [[f64; 3]; 3] {
    std::array::from_fn(|r| std::array::from_fn(|c| (0..3).map(|k| a[r][k] * b[k][c]).sum()))
}

// fbx_native has no group nodes, so the placement is baked into each shape (rotation = CK's REFR Euler composition).
pub fn manifest_scene(manifest: &ExportManifest, load: &dyn Fn(&Path) -> Result<ExportScene, String>) -> Result<ExportScene, String> {
    let mut cache: HashMap<PathBuf, ExportScene> = HashMap::new();
    let mut scene = ExportScene::default();
    for placement in &manifest.placements {
        if !cache.contains_key(&placement.resolved_mesh_path) {
            cache.insert(placement.resolved_mesh_path.clone(), load(&placement.resolved_mesh_path)?);
        }
        let t = placement.transform;
        let r = t.rotation.map(|a| a as f32);
        // NIF-row (stored) rotation of the placement; column form is its transpose.
        let placement_rows = previs_native::f32ops::euler_rotation(r).map(|row| row.map(f64::from));
        let prefix = format!("{:08X}_", placement.entry.source_form_id);
        for shape in &cache[&placement.resolved_mesh_path].shapes {
            let mut shape = shape.clone();
            let local_t = shape.translation.unwrap_or([0.0; 3]);
            // world t = p + s_p * C_p * t_s with C_p = rowsᵀ.
            let rotated: [f64; 3] = std::array::from_fn(|i| (0..3).map(|k| placement_rows[k][i] * local_t[k]).sum());
            shape.translation = Some(std::array::from_fn(|i| t.position[i] + t.scale * rotated[i]));
            let shape_rows = shape.rotation.unwrap_or([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]);
            shape.rotation = Some(mat_mul(&shape_rows, &placement_rows));
            shape.scale = Some(shape.scale.unwrap_or(1.0) * t.scale);
            shape.name = format!("{prefix}{}", shape.name);
            shape.material_name = format!("{prefix}{}", shape.material_name);
            scene.shapes.push(shape);
        }
        log::debug!("placed ref_{:08X}_{}", placement.entry.source_form_id, safe_node_name(&placement.entry.model_path));
    }
    Ok(scene)
}

fn native_fbx_exporter(manifest: &ExportManifest, output: &Path) -> Result<PathBuf, String> {
    let options = FbxExportOptions { include_skeleton: false, include_weights: false, include_materials: true, axis_conversion: true };
    let load = |p: &Path| NifFile::load(p).map(|nif| nif_core_native::skinning::fbx_export::nif_to_export_scene(&nif, &options)).map_err(|e| format!("{}: {e}", p.display()));
    let scene = manifest_scene(manifest, &load)?;
    fbx_native::write_fbx_file(&scene, options, output).map_err(|e| e.to_string())?;
    Ok(output.to_path_buf())
}

pub type FbxExporter<'a> = dyn Fn(&ExportManifest, &Path) -> Result<PathBuf, String> + 'a;

pub fn export_manifest(manifest: &ExportManifest, output: &Path) -> Result<WorldspaceExportResult, String> {
    export_manifest_with(manifest, output, &native_fbx_exporter)
}

pub fn export_manifest_with(manifest: &ExportManifest, output: &Path, exporter: &FbxExporter<'_>) -> Result<WorldspaceExportResult, String> {
    if let Some(parent) = output.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let fbx_path = exporter(manifest, output).map_err(|e| format!("FBX export failed: {e}"))?;
    let manifest_path = output.with_extension("worldspace.json");
    write_text_py(&manifest_path, &mk_core::py_json::dumps_indent2(&manifest_to_json(manifest))).map_err(|e| e.to_string())?;
    Ok(WorldspaceExportResult { fbx_path, manifest_path, placement_count: manifest.placements.len(), skipped_count: manifest.skipped.len() })
}

pub const GAMES: [&str; 6] = ["fo4", "fo76", "skyrimse", "starfield", "fo3", "fnv"];

fn default_output_name(plugin: &str) -> String {
    if plugin.is_empty() {
        return "worldspace.fbx".into();
    }
    format!("{}_worldspace.fbx", Path::new(plugin).file_stem().unwrap_or_default().to_string_lossy())
}

pub struct WorldspaceExportTool {
    pub plugin_path: String,
    pub mesh_root: String,
    pub output_path: String,
    pub game_idx: usize,
    pub bundle: Option<std::sync::Arc<LoadedPluginBundle>>,
    pub worldspaces: Vec<WorldspaceInfo>,
    pub worldspace_idx: usize,
    pub cells: Vec<CellInfo>,
    pub selected_cells: BTreeSet<u32>,
    pub whole_worldspace: bool,
    pub normalize_origin: bool,
    pub batch: Batch,
}

impl Default for WorldspaceExportTool {
    fn default() -> Self {
        Self {
            plugin_path: String::new(),
            mesh_root: String::new(),
            output_path: String::new(),
            game_idx: 0,
            bundle: None,
            worldspaces: Vec::new(),
            worldspace_idx: 0,
            cells: Vec::new(),
            selected_cells: BTreeSet::new(),
            whole_worldspace: false,
            normalize_origin: true,
            batch: Batch::default(),
        }
    }
}

impl WorldspaceExportTool {
    pub fn load_plugin(&mut self) {
        if self.plugin_path.is_empty() || !Path::new(&self.plugin_path).is_file() {
            self.batch.error = "Select a valid plugin first.".into();
            return;
        }
        let path = PathBuf::from(&self.plugin_path);
        let dir = path.parent().unwrap_or(Path::new("")).to_path_buf();
        match LoadedPluginBundle::load(&path, GAMES[self.game_idx.min(GAMES.len() - 1)], &[dir]) {
            Ok(bundle) => {
                self.worldspaces = bundle.list_worldspaces();
                self.bundle = Some(std::sync::Arc::new(bundle));
                self.worldspace_idx = 0;
                self.refresh_cells();
                self.batch.result = format!("Loaded {} worldspace(s).", self.worldspaces.len());
                self.batch.error.clear();
            }
            Err(e) => {
                self.bundle = None;
                self.worldspaces.clear();
                self.cells.clear();
                self.selected_cells.clear();
                self.batch.error = format!("Plugin load failed: {e}");
            }
        }
    }

    pub fn refresh_cells(&mut self) {
        self.cells.clear();
        self.selected_cells.clear();
        let (Some(bundle), Some(world)) = (&self.bundle, self.worldspaces.get(self.worldspace_idx)) else { return };
        self.cells = bundle.list_cells(world.form_id);
        self.selected_cells.extend(self.cells.first().map(|c| c.form_id));
    }

    pub fn start_export(&mut self) {
        let (Some(bundle), Some(world)) = (self.bundle.clone(), self.worldspaces.get(self.worldspace_idx).cloned()) else {
            self.batch.error = "Load a plugin and select a worldspace first.".into();
            return;
        };
        let cells = (!self.whole_worldspace).then(|| self.selected_cells.clone());
        let (roots, output, normalize) = (vec![PathBuf::from(&self.mesh_root)], PathBuf::from(&self.output_path), self.normalize_origin);
        self.batch.start("Worldspace export", move |ctx| {
            ctx.report(0, 4, "Extracting placements");
            let placements = bundle.extract_placements(world.form_id, cells.as_ref());
            if ctx.is_cancelled() {
                return Ok(Outcome::default());
            }
            ctx.report(1, 4, "Resolving meshes");
            let manifest = build_export_manifest(&placements, &roots, normalize);
            if manifest.placements.is_empty() {
                return Ok(Outcome::error(format!("No exportable placements found. Skipped {}.", manifest.skipped.len())));
            }
            if ctx.is_cancelled() {
                return Ok(Outcome::default());
            }
            ctx.report(2, 4, "Writing FBX");
            let result = export_manifest(&manifest, &output)?;
            ctx.report(4, 4, "Done");
            Ok(Outcome::result(format!(
                "Exported {} placement(s) to {}. Skipped {}; manifest: {}.",
                result.placement_count,
                result.fbx_path.display(),
                result.skipped_count,
                result.manifest_path.display()
            )))
        });
    }

    fn label(editor_id: &str, form_id: u32) -> String {
        format!("{} ({form_id:06X})", if editor_id.is_empty() { "<unnamed>" } else { editor_id })
    }
}

impl ToolWindow for WorldspaceExportTool {
    fn id(&self) -> &'static str {
        "worldspace_export"
    }
    fn title(&self) -> &str {
        "Worldspace Export"
    }
    fn description(&self) -> &str {
        "Export placed worldspace geometry from a plugin to a composed FBX scene."
    }
    fn default_size(&self) -> [f32; 2] {
        [750.0, 560.0]
    }
    fn draw_content(&mut self, ui: &Ui) {
        self.batch.poll();
        let before = self.plugin_path.clone();
        let (mut pick_plugin, mut pick_mesh, mut pick_out) = (false, false, false);
        begin_form(ui, "##worldspace_export_form", 160.0, || {
            pick_plugin = path_row(ui, "Plugin", &mut self.plugin_path);
            pick_mesh = path_row(ui, "Meshes", &mut self.mesh_root);
            pick_out = path_row(ui, "Output", &mut self.output_path);
            combo_field(ui, "Game", &GAMES, &mut self.game_idx);
        });
        if pick_plugin && let Some(p) = pick_file("Select plugin", &[("Bethesda plugins", "*.esp *.esm *.esl"), ("All files", "*.*")], "") {
            self.plugin_path = p.display().to_string();
        }
        if self.plugin_path != before && Path::new(&self.plugin_path).is_file() && self.output_path.is_empty() {
            self.output_path = Path::new(&self.plugin_path).with_extension("fbx").display().to_string();
        }
        if pick_mesh && let Some(p) = pick_folder("Select extracted Meshes folder or Data folder", &self.mesh_root) {
            self.mesh_root = p.display().to_string();
        }
        if pick_out && let Some(p) = pick_save_file("Export FBX", &[("FBX", "*.fbx"), ("All files", "*.*")], ".fbx", &default_output_name(&self.plugin_path), "") {
            self.output_path = p.display().to_string();
        }
        if ui.button("Load Plugin##worldspace_export_load") {
            self.load_plugin();
        }
        ui.separator();
        if self.worldspaces.is_empty() {
            ui.text_disabled("No plugin loaded.");
        } else {
            let labels: Vec<String> = self.worldspaces.iter().map(|w| Self::label(&w.editor_id, w.form_id)).collect();
            let refs: Vec<&str> = labels.iter().map(String::as_str).collect();
            self.worldspace_idx = self.worldspace_idx.min(labels.len() - 1);
            if ui.combo_simple_string("Worldspace##worldspace_export_worldspace", &mut self.worldspace_idx, &refs) {
                self.refresh_cells();
            }
            ui.same_line();
            if ui.button("Refresh Cells##worldspace_export_refresh_cells") {
                self.refresh_cells();
            }
        }
        ui.separator();
        ui.checkbox("Normalize origin", &mut self.normalize_origin);
        ui.checkbox("Export whole worldspace", &mut self.whole_worldspace);
        if self.whole_worldspace {
            if !self.cells.is_empty() {
                ui.text_disabled(format!("{} cells selected by whole-world mode.", self.cells.len()));
            }
        } else if !self.cells.is_empty() {
            ui.text(format!("Cells ({}/{} selected)", self.selected_cells.len(), self.cells.len()));
            if ui.small_button("All##worldspace_export_cells_all") {
                self.selected_cells = self.cells.iter().map(|c| c.form_id).collect();
            }
            ui.same_line();
            if ui.small_button("None##worldspace_export_cells_none") {
                self.selected_cells.clear();
            }
            ui.child_window("##worldspace_export_cells").size([0.0, scaled(ui, 180.0)]).child_flags(ChildFlags::BORDERS).build(ui, || {
                for cell in &self.cells {
                    let mut selected = self.selected_cells.contains(&cell.form_id);
                    if ui.checkbox(format!("{}##worldspace_export_cell_{:08X}", Self::label(&cell.editor_id, cell.form_id), cell.form_id), &mut selected) {
                        if selected {
                            self.selected_cells.insert(cell.form_id);
                        } else {
                            self.selected_cells.remove(&cell.form_id);
                        }
                    }
                }
            });
        }
        let can_export = self.bundle.is_some()
            && !self.worldspaces.is_empty()
            && !self.mesh_root.is_empty()
            && !self.output_path.is_empty()
            && (self.whole_worldspace || !self.selected_cells.is_empty());
        let clicked = {
            let _disabled = ui.begin_disabled_with_cond(self.batch.running() || !can_export);
            ui.button_with_size("Export FBX##worldspace_export_run", [scaled(ui, 140.0), 0.0])
        };
        if clicked {
            self.start_export();
        }
    }
    fn draw_footer(&mut self, ui: &Ui) {
        self.batch.footer(ui);
    }
    fn settings(&self) -> Value {
        json!({
            "plugin_path": self.plugin_path, "mesh_root": self.mesh_root, "output_path": self.output_path,
            "game": GAMES[self.game_idx.min(GAMES.len() - 1)], "whole_worldspace": self.whole_worldspace, "normalize_origin": self.normalize_origin,
        })
    }
    fn default_settings(&self) -> Value {
        json!({"plugin_path": "", "mesh_root": "", "output_path": "", "game": "fo4", "whole_worldspace": false, "normalize_origin": true})
    }
    fn apply_settings(&mut self, saved: &Value) {
        let text = |k: &str| saved.get(k).and_then(Value::as_str).map(str::to_owned);
        self.plugin_path = text("plugin_path").unwrap_or_else(|| self.plugin_path.clone());
        self.mesh_root = text("mesh_root").unwrap_or_else(|| self.mesh_root.clone());
        self.output_path = text("output_path").unwrap_or_else(|| self.output_path.clone());
        self.game_idx = text("game").and_then(|g| GAMES.iter().position(|x| *x == g)).unwrap_or(0);
        self.whole_worldspace = saved.get("whole_worldspace").and_then(Value::as_bool).unwrap_or(false);
        self.normalize_origin = saved.get("normalize_origin").and_then(Value::as_bool).unwrap_or(true);
    }
    fn cleanup(&mut self) {
        self.batch.cleanup();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use esp_authoring_core::plugin_runtime::{ParsedGroup, ParsedSubrecord};

    fn subrecord(signature: &str, data: Vec<u8>) -> ParsedSubrecord {
        ParsedSubrecord { signature: signature.into(), data: data.into(), semantic_type: None }
    }

    fn record(signature: &str, form_id: u32, subrecords: Vec<ParsedSubrecord>) -> ParsedRecord {
        ParsedRecord { signature: signature.into(), form_id, flags: 0, version_control: 0, form_version: None, version2: None, subrecords, raw_payload: None, parse_error: None }
    }

    fn group(label: [u8; 4], group_type: i32, children: Vec<ParsedItem>) -> ParsedItem {
        ParsedItem::Group(ParsedGroup { label, group_type, tail: Vec::new().into(), children })
    }

    fn floats(values: &[f32]) -> Vec<u8> {
        values.iter().flat_map(|v| v.to_le_bytes()).collect()
    }

    fn zstring(value: &str) -> Vec<u8> {
        let mut bytes = value.as_bytes().to_vec();
        bytes.push(0);
        bytes
    }

    fn entry(source: u32, cell: u32, model: &str, x: f64, scale: f64) -> PlacementEntry {
        PlacementEntry {
            source_form_id: source,
            base_form_id: source + 0x10100,
            plugin_name: "Test.esp".into(),
            worldspace_form_id: 1,
            cell_form_id: cell,
            model_path: model.into(),
            transform: PlacementTransform { position: [x, 0.0, 0.0], rotation: [0.0; 3], scale },
        }
    }

    #[test]
    fn model_path_prefers_modl_and_falls_back_to_mod2() {
        let with_modl = record(
            "STAT",
            0x010801,
            vec![subrecord("MOD2", zstring("Meshes\\Fallback\\Wrong.nif")), subrecord("MODL", zstring("Meshes\\Architecture\\Town\\Wall01.NIF"))],
        );
        assert_eq!(extract_model_path(&with_modl).unwrap(), "architecture/town/wall01.nif");
        let armo = record("ARMO", 0x010802, vec![subrecord("MOD2", zstring("Armor\\Raider\\ArmorM.nif"))]);
        assert_eq!(extract_model_path(&armo).unwrap(), "armor/raider/armorm.nif");
    }

    #[test]
    fn build_export_manifest_normalizes_origin_and_reports_missing_mesh() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("Meshes");
        let existing = root.join("set/piece.nif");
        std::fs::create_dir_all(existing.parent().unwrap()).unwrap();
        std::fs::write(&existing, b"fake nif").unwrap();
        let manifest = build_export_manifest(&[entry(0x010800, 2, "set/piece.nif", 10.0, 1.0), entry(0x010801, 3, "set/missing.nif", 30.0, 2.0)], &[root], true);
        assert_eq!(manifest.origin, [20.0, 0.0, 0.0]);
        assert_eq!(manifest.placements.len(), 1);
        assert_eq!(manifest.placements[0].resolved_mesh_path, existing);
        assert_eq!(manifest.placements[0].transform.position, [-10.0, 0.0, 0.0]);
        assert_eq!(manifest.skipped[0].reason, "missing_mesh");
    }

    #[test]
    fn extract_placements_resolves_base_model_in_selected_cells() {
        let (world, cell, base_id) = (0x000123u32, 0x000200u32, 0x000900u32);
        let placed = record("REFR", 0x000800, vec![subrecord("NAME", base_id.to_le_bytes().to_vec()), subrecord("DATA", floats(&[10.0, 20.0, 30.0, 1.0, 2.0, 3.0])), subrecord("XSCL", floats(&[1.5]))]);
        let base = record("STAT", base_id, vec![subrecord("MODL", zstring("Set\\Piece.nif"))]);
        let items = vec![group(
            *b"WRLD",
            0,
            vec![
                ParsedItem::Record(record("WRLD", world, vec![])),
                group(world.to_le_bytes(), 1, vec![ParsedItem::Record(record("CELL", cell, vec![])), group(cell.to_le_bytes(), 6, vec![ParsedItem::Record(placed)])]),
            ],
        )];
        let resolve = |id: u32| (id == base_id).then(|| base.clone());
        let placements = extract_placements(&items, "Test.esp", &resolve, world, Some(&BTreeSet::from([cell])));
        assert_eq!(placements.len(), 1);
        let p = &placements[0];
        assert_eq!((p.source_form_id, p.base_form_id, p.model_path.as_str()), (0x000800, base_id, "set/piece.nif"));
        assert_eq!((p.transform.position, p.transform.rotation, p.transform.scale), ([10.0, 20.0, 30.0], [1.0, 2.0, 3.0], 1.5));
        assert_eq!(list_cells(&items, world, "Test.esp").len(), 1);
        assert!(extract_placements(&items, "Test.esp", &resolve, world, Some(&BTreeSet::from([0x999]))).is_empty());
    }

    #[test]
    fn export_manifest_writes_sidecar_and_delegates_fbx() {
        let tmp = tempfile::tempdir().unwrap();
        let mesh = tmp.path().join("meshes/set/piece.nif");
        let fbx = tmp.path().join("world.fbx");
        let manifest = ExportManifest {
            origin: [10.0, 20.0, 30.0],
            placements: vec![ResolvedPlacement {
                entry: entry(0x010800, 2, "set/piece.nif", 10.0, 1.0),
                resolved_mesh_path: mesh,
                transform: PlacementTransform { position: [0.0; 3], rotation: [0.0; 3], scale: 1.0 },
            }],
            skipped: vec![],
        };
        let calls = std::sync::Mutex::new(Vec::new());
        let exporter = |m: &ExportManifest, out: &Path| {
            calls.lock().unwrap().push((m.clone(), out.to_path_buf()));
            std::fs::write(out, b"fbx").unwrap();
            Ok(out.to_path_buf())
        };
        let result = export_manifest_with(&manifest, &fbx, &exporter).unwrap();
        assert_eq!(result.fbx_path, fbx);
        assert_eq!(result.manifest_path, tmp.path().join("world.worldspace.json"));
        assert_eq!(calls.into_inner().unwrap(), [(manifest, fbx)]);
        assert!(std::fs::read_to_string(&result.manifest_path).unwrap().contains("\"source_form_id\": \"010800\""));
    }

    #[test]
    #[allow(clippy::approx_constant)] // 3.14159 is the literal the golden was recorded with.
    fn manifest_sidecar_matches_baseline_bytes() {
        // MK_PARITY_DIR = data/parity; a1/tools/worldspace_export holds the recorded export_manifest output.
        let Some(dir) = std::env::var_os("MK_PARITY_DIR") else { return };
        let golden = Path::new(&dir).join("a1/tools/worldspace_export/fixture.worldspace.json");
        let placement = |source: u32, cell: u32, model: &str, pos: [f32; 3], rot: [f32; 3], scale: f32| PlacementEntry {
            source_form_id: source,
            base_form_id: 0x0100_0900 + source,
            plugin_name: "W\u{f6}rld Test.esp".into(),
            worldspace_form_id: 0x00003C,
            cell_form_id: cell,
            model_path: model.into(),
            transform: PlacementTransform { position: pos.map(f64::from), rotation: rot.map(f64::from), scale: f64::from(scale) },
        };
        let placements = [
            placement(0x000800, 0x00012A, "set/piece.nif", [1024.5, -2048.25, 12.1], [0.0, 0.1, 3.14159], 1.0),
            placement(0x0100_0801, 0x00012A, "set/piece.nif", [4096.0, 333.3, -7.75], [1.5707964, 0.0, -0.2], 1.25),
            placement(0x000802, 0x00012B, "set/missing.nif", [-100.0, 0.0, 0.0], [0.0; 3], 0.5),
        ];
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("Meshes");
        std::fs::create_dir_all(root.join("set")).unwrap();
        std::fs::write(root.join("set/piece.nif"), b"fake").unwrap();
        let mut manifest = build_export_manifest(&placements, &[root], true);
        for p in &mut manifest.placements {
            p.resolved_mesh_path = PathBuf::from(r"C:\Fixture\Data\Meshes\set\piece.nif");
        }
        let fbx = tmp.path().join("fixture.fbx");
        let result = export_manifest_with(&manifest, &fbx, &|_, out| Ok(out.to_path_buf())).unwrap();
        assert_eq!(std::fs::read(result.manifest_path).unwrap(), std::fs::read(golden).unwrap());
    }

    #[test]
    fn placement_is_baked_into_shapes() {
        let mesh = ExportScene {
            shapes: vec![fbx_native::ExportShape { name: "Wall".into(), material_name: "Wall".into(), translation: Some([1.0, 0.0, 0.0]), ..Default::default() }],
            ..Default::default()
        };
        let manifest = ExportManifest {
            origin: [0.0; 3],
            placements: vec![ResolvedPlacement {
                entry: entry(0x0ABCDE, 2, "set/piece.nif", 0.0, 2.0),
                resolved_mesh_path: PathBuf::from("piece.nif"),
                transform: PlacementTransform { position: [100.0, 0.0, 0.0], rotation: [0.0, 0.0, std::f64::consts::FRAC_PI_2], scale: 2.0 },
            }],
            skipped: vec![],
        };
        let scene = manifest_scene(&manifest, &|_| Ok(mesh.clone())).unwrap();
        let s = &scene.shapes[0];
        assert_eq!(s.name, "000ABCDE_Wall");
        let t = s.translation.unwrap();
        // A +90 degree yaw turns local +X into world +Y, then scale 2 and offset 100.
        assert!((t[0] - 100.0).abs() < 1e-4 && (t[1] - 2.0).abs() < 1e-4 && t[2].abs() < 1e-4, "{t:?}");
        assert_eq!(s.scale, Some(2.0));
    }
}
