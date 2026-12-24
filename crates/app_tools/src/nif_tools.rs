use std::path::{Path, PathBuf};

use fbx_native::FbxExportOptions;
use nif_core_native::model::{NifFile, NifValue};
use nif_core_native::operations::collision_parts::{
    DetectedPart, GroupBy, PartMapping, PartShape, PerPartParams, generate_per_part_collision, identify_parts, weapon_presets,
};
use serde_json::{Value, json};
use tool_window::ToolWindow;
use ui_kit::dear_app::imgui::{TableColumnFlags, TableFlags, TableOptions, TableSizingPolicy, Ui};
use ui_kit::dialogs::{pick_file, pick_folder};
use ui_kit::widgets::{begin_form, expandable_section, path_row, scaled, semantic_color};

use crate::common::{Batch, Outcome, collect_files, has_ext, run_cancel_buttons, run_or_cancel, source_output_rows};

pub const SHAPE_TYPES: [&str; 9] = ["capsule", "cylinder", "sphere", "box", "convex_hull", "auto", "optimized", "mopp", "compressed_mesh"];
pub const LAYER_NAMES: [&str; 12] =
    ["STATIC", "ANIMSTATIC", "TRANSPARENT", "CLUTTER", "WEAPON", "PROJECTILE", "NPC", "TERRAIN", "BIPED", "TREES", "DEADBIP", "CHARCONTROLLER"];
pub const PRESET_NAMES: [&str; 2] = ["Weapon", "Custom"];

fn part_shape(name: &str) -> Option<PartShape> {
    Some(match name {
        "capsule" => PartShape::Capsule,
        "cylinder" => PartShape::Cylinder,
        "sphere" => PartShape::Sphere,
        "box" => PartShape::Box,
        "convex_hull" => PartShape::ConvexHull,
        "auto" => PartShape::Auto,
        "optimized" => PartShape::Optimized,
        // No shape is built for "mopp" / "compressed_mesh" rows; they are skipped here.
        _ => return None,
    })
}

pub fn part_mappings(rows: &[(String, String)]) -> Vec<PartMapping> {
    rows.iter().filter(|(p, _)| !p.trim().is_empty()).filter_map(|(p, s)| part_shape(s).map(|s| PartMapping::new(p, s))).collect()
}

fn block_name(nif: &NifFile, id: usize) -> String {
    match nif.get_block(id).and_then(|b| b.get_field("Name")) {
        Some(NifValue::String(s)) if !s.is_empty() => s.clone(),
        _ => "(unnamed)".into(),
    }
}

/// Bullet lines for matched parts, and the unmatched node lines.
pub fn preview_lines(nif: &NifFile, parts: &[DetectedPart]) -> (Vec<String>, Vec<String>) {
    let matched: Vec<String> = parts
        .iter()
        .map(|p| format!("{} -> {} ({}) [{} mesh(es), {} verts]", p.node_name, p.matched_pattern, p.shape_type.as_str(), p.mesh_block_ids.len(), p.vertex_count))
        .collect();
    let unmatched = nif
        .blocks
        .iter()
        .filter(|b| !parts.iter().any(|p| p.node_block_id == b.block_id))
        .filter(|b| ["NiNode", "BSFadeNode", "BSLeafAnimNode"].contains(&b.type_name.as_str()))
        .map(|b| format!("[{}] {}", b.type_name, block_name(nif, b.block_id)))
        .collect();
    (matched, unmatched)
}

/// Where a processed NIF is written: in place, mirrored under `output_dir` (relative to the input's parent),
/// or `<stem>_collision.nif` next to it.
pub fn collision_output_path(file: &Path, input: &Path, output_dir: &str, overwrite: bool) -> PathBuf {
    if overwrite {
        return file.to_path_buf();
    }
    if !output_dir.is_empty() {
        let base = input.parent().unwrap_or(Path::new(""));
        return Path::new(output_dir).join(file.strip_prefix(base).unwrap_or(file));
    }
    let stem = file.file_stem().unwrap_or_default().to_string_lossy();
    let ext = file.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    file.with_file_name(format!("{stem}_collision{ext}"))
}

/// One `.nif`, or every `.nif` in a folder (optionally recursive), sorted.
pub fn collect_nif_files(input: &Path, include_subdirs: bool) -> Vec<PathBuf> {
    if input.is_file() {
        return if has_ext(input, &["nif"]) { vec![input.to_path_buf()] } else { Vec::new() };
    }
    let mut files: Vec<PathBuf> = collect_files(input, |p| has_ext(p, &["nif"]), include_subdirs).into_iter().map(|(p, _)| p).collect();
    files.sort();
    files
}

#[derive(Clone)]
struct CollisionJob {
    input: PathBuf,
    output_dir: String,
    include_subdirs: bool,
    overwrite: bool,
    mappings: Vec<PartMapping>,
    group_by: GroupBy,
    layer: &'static str,
    mass: f64,
    friction: f64,
    restitution: f64,
    radius: f64,
    replace: bool,
}

pub struct CollisionGeneratorTool {
    input: String,
    output_dir: String,
    include_subdirs: bool,
    overwrite: bool,
    group_by_node: bool,
    preset_idx: usize,
    mappings: Vec<(String, String)>,
    layer_idx: usize,
    mass: f32,
    friction: f32,
    restitution: f32,
    radius: f32,
    replace_existing: bool,
    preview_parts: Vec<String>,
    preview_unmatched: Vec<String>,
    batch: Batch,
}

impl Default for CollisionGeneratorTool {
    fn default() -> Self {
        let mut tool = Self {
            input: String::new(),
            output_dir: String::new(),
            include_subdirs: true,
            overwrite: true,
            group_by_node: true,
            preset_idx: 0,
            mappings: Vec::new(),
            layer_idx: 4,
            mass: 0.0,
            friction: 0.5,
            restitution: 0.4,
            radius: 0.05,
            replace_existing: true,
            preview_parts: Vec::new(),
            preview_unmatched: Vec::new(),
            batch: Batch::default(),
        };
        tool.load_preset("Weapon");
        tool
    }
}

impl CollisionGeneratorTool {
    pub fn new() -> Self {
        Self::default()
    }

    fn load_preset(&mut self, name: &str) {
        self.mappings = if name == "Weapon" {
            weapon_presets().into_iter().map(|m| (m.pattern, m.shape_type.as_str().to_owned())).collect()
        } else {
            Vec::new()
        };
    }

    fn group_by(&self) -> GroupBy {
        if self.group_by_node { GroupBy::Node } else { GroupBy::Shape }
    }

    fn run_preview(&mut self) {
        self.preview_parts.clear();
        self.preview_unmatched.clear();
        let path = Path::new(&self.input);
        if self.input.is_empty() || !path.is_file() {
            return;
        }
        match NifFile::load(path) {
            Ok(nif) => {
                let parts = identify_parts(&nif, 0, &part_mappings(&self.mappings), self.group_by());
                (self.preview_parts, self.preview_unmatched) = preview_lines(&nif, &parts);
            }
            Err(e) => self.batch.error = format!("Preview failed: {e}"),
        }
    }

    fn job(&self) -> CollisionJob {
        CollisionJob {
            input: PathBuf::from(&self.input),
            output_dir: self.output_dir.clone(),
            include_subdirs: self.include_subdirs,
            overwrite: self.overwrite,
            mappings: part_mappings(&self.mappings),
            group_by: self.group_by(),
            layer: LAYER_NAMES[self.layer_idx.min(LAYER_NAMES.len() - 1)],
            mass: self.mass.into(),
            friction: self.friction.into(),
            restitution: self.restitution.into(),
            radius: self.radius.into(),
            replace: self.replace_existing,
        }
    }

    pub fn start(&mut self) {
        let job = self.job();
        self.batch.start("Collision", move |ctx| {
            let files = collect_nif_files(&job.input, job.include_subdirs);
            if files.is_empty() {
                return Ok(Outcome::error("No .nif files found"));
            }
            let params = PerPartParams { layer: job.layer, mass: job.mass, friction: job.friction, restitution: job.restitution, radius: job.radius, replace: job.replace };
            let (mut processed, mut skipped, mut errors) = (0, 0, 0);
            for (i, file) in files.iter().enumerate() {
                if ctx.is_cancelled() {
                    break;
                }
                ctx.report(i as u64, files.len() as u64, &file.file_name().unwrap_or_default().to_string_lossy());
                let outcome = (|| -> Result<bool, String> {
                    let mut nif = NifFile::load(file).map_err(|e| e.to_string())?;
                    let parts = identify_parts(&nif, 0, &job.mappings, job.group_by);
                    if parts.is_empty() {
                        return Ok(false);
                    }
                    let result = generate_per_part_collision(&mut nif, 0, &parts, &params);
                    if !result.success {
                        return Err(result.description);
                    }
                    let out = collision_output_path(file, &job.input, &job.output_dir, job.overwrite);
                    if let Some(parent) = out.parent() {
                        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                    }
                    nif.save(Some(out)).map_err(|e| e.to_string())?;
                    Ok(true)
                })();
                match outcome {
                    Ok(true) => processed += 1,
                    Ok(false) => skipped += 1,
                    Err(e) => {
                        log::warn!("Collision gen failed for {}: {e}", file.display());
                        errors += 1;
                    }
                }
            }
            ctx.report(files.len() as u64, files.len() as u64, "Done");
            Ok(Outcome::result(format!("Processed {processed} file(s), skipped {skipped}, errors {errors} (out of {} total)", files.len())))
        });
    }

    fn draw_mappings(&mut self, ui: &Ui) {
        ui.text("Preset:");
        ui.same_line();
        ui.set_next_item_width(scaled(ui, 150.0));
        if ui.combo_simple_string("##preset", &mut self.preset_idx, &PRESET_NAMES) {
            self.load_preset(PRESET_NAMES[self.preset_idx]);
        }
        let flags = TableOptions::new().flags(TableFlags::BORDERS_INNER_H | TableFlags::ROW_BG).sizing_policy(TableSizingPolicy::StretchProp);
        let mut remove = None;
        if let Some(_table) = ui.begin_table_with_flags("mappings", 3, flags) {
            ui.table_setup_column_stretch_weight("Pattern", TableColumnFlags::NONE, 1.0);
            ui.table_setup_column_fixed_width("Shape Type", TableColumnFlags::NONE, scaled(ui, 150.0));
            ui.table_setup_column_fixed_width("", TableColumnFlags::NONE, scaled(ui, 30.0));
            ui.table_headers_row();
            for (i, (pattern, shape)) in self.mappings.iter_mut().enumerate() {
                ui.table_next_row();
                ui.table_set_column_index(0);
                ui.set_next_item_width(-1.0);
                ui.input_text(format!("##pat_{i}"), pattern).build();
                ui.table_set_column_index(1);
                ui.set_next_item_width(-1.0);
                let mut idx = SHAPE_TYPES.iter().position(|s| s == shape).unwrap_or(0);
                if ui.combo_simple_string(format!("##st_{i}"), &mut idx, &SHAPE_TYPES) {
                    *shape = SHAPE_TYPES[idx].to_owned();
                }
                ui.table_set_column_index(2);
                if ui.small_button(format!("-##rm_{i}")) {
                    remove = Some(i);
                }
            }
        }
        if let Some(i) = remove {
            self.mappings.remove(i);
        }
        if ui.button("+ Add Row") {
            self.mappings.push((String::new(), "convex_hull".into()));
        }
    }

    fn draw_physics(&mut self, ui: &Ui) {
        let float = |ui: &Ui, label: &str, id: &str, value: &mut f32, fmt: &str| {
            ui.text(label);
            ui.same_line();
            ui.set_next_item_width(scaled(ui, 80.0));
            let fmt = ui_kit::dear_app::imgui::NumericFormat::<f32>::new(fmt).expect("valid format");
            ui.input_float_config(id).display_format(fmt).build(value);
        };
        ui.text("Layer:");
        ui.same_line();
        ui.set_next_item_width(scaled(ui, 150.0));
        ui.combo_simple_string("##layer", &mut self.layer_idx, &LAYER_NAMES);
        ui.same_line_with_spacing(0.0, scaled(ui, 20.0));
        float(ui, "Mass:", "##mass", &mut self.mass, "%.1f");
        float(ui, "Friction:", "##friction", &mut self.friction, "%.2f");
        ui.same_line_with_spacing(0.0, scaled(ui, 20.0));
        float(ui, "Restitution:", "##restitution", &mut self.restitution, "%.2f");
        float(ui, "Radius:", "##radius", &mut self.radius, "%.3f");
        ui.same_line_with_spacing(0.0, scaled(ui, 20.0));
        ui.checkbox("Replace existing collision", &mut self.replace_existing);
    }
}

impl ToolWindow for CollisionGeneratorTool {
    fn id(&self) -> &'static str {
        "nif_collision_gen"
    }
    fn title(&self) -> &str {
        "NIF Collision Generator"
    }
    fn description(&self) -> &str {
        "Generate per-part collision for NIF meshes"
    }
    fn default_size(&self) -> [f32; 2] {
        [750.0, 500.0]
    }
    fn draw_content(&mut self, ui: &Ui) {
        self.batch.poll();
        ui.separator_with_text("Input / Output");
        let (mut pick_input, mut pick_output) = (false, false);
        begin_form(ui, "io##colgen", 160.0, || {
            pick_input = path_row(ui, "Input", &mut self.input);
            pick_output = path_row(ui, "Output", &mut self.output_dir);
        });
        if pick_input && let Some(p) = pick_file("Select NIF file or folder", &[("NIF", "*.nif"), ("All", "*.*")], &self.input) {
            self.input = p.display().to_string();
        }
        if pick_output && let Some(p) = pick_folder("Output directory (optional)", &self.output_dir) {
            self.output_dir = p.display().to_string();
        }
        ui.checkbox("Include subdirectories", &mut self.include_subdirs);
        ui.same_line();
        ui.checkbox("Overwrite originals", &mut self.overwrite);
        ui.spacing();
        ui.separator_with_text("Grouping");
        if ui.radio_button_bool("By parent NiNode name", self.group_by_node) {
            self.group_by_node = true;
        }
        ui.same_line();
        if ui.radio_button_bool("By BSTriShape name", !self.group_by_node) {
            self.group_by_node = false;
        }
        ui.spacing();
        ui.separator_with_text("Part Mappings");
        self.draw_mappings(ui);
        ui.spacing();
        ui.separator_with_text("Physics");
        self.draw_physics(ui);
        ui.spacing();
        ui.separator_with_text("Preview");
        let mut preview = false;
        expandable_section(ui, "Preview Results", "", || {
            preview = ui.button("Preview Single NIF");
            if !self.preview_parts.is_empty() {
                ui.text(format!("Detected {} part(s):", self.preview_parts.len()));
                self.preview_parts.iter().for_each(|l| ui.bullet_text(l));
                if !self.preview_unmatched.is_empty() {
                    ui.spacing();
                    ui.text_colored(semantic_color(ui, "warning"), "Unmatched nodes:");
                    self.preview_unmatched.iter().for_each(|l| ui.bullet_text(l));
                }
            } else if !self.input.is_empty() {
                ui.text_disabled("No parts detected. Check mappings and grouping mode.");
            }
        });
        if preview {
            self.run_preview();
        }
        ui.spacing();
        ui.separator();
        if run_cancel_buttons(ui, &self.batch, !self.input.is_empty() && !self.mappings.is_empty()) {
            self.start();
        }
    }
    fn draw_footer(&mut self, ui: &Ui) {
        self.batch.footer(ui);
    }
    fn settings(&self) -> Value {
        json!({})
    }
    fn cleanup(&mut self) {
        self.batch.cleanup();
    }
}

/// Every NIF under `src` to `<out>/<rel>/<stem>.fbx`; returns `(exported, failed)`.
pub fn export_fbx_batch(
    tasks: &[(PathBuf, Option<String>)],
    out: &Path,
    options: &FbxExportOptions,
    mut each: impl FnMut(usize, usize, &str) -> bool,
) -> (usize, usize) {
    let (mut exported, mut failed) = (0, 0);
    for (i, (nif_path, rel)) in tasks.iter().enumerate() {
        let name = nif_path.file_name().unwrap_or_default().to_string_lossy();
        if !each(i, tasks.len(), &format!("Converting {name}")) {
            break;
        }
        let dir = out.join(rel.as_deref().unwrap_or(""));
        let target = dir.join(format!("{}.fbx", nif_path.file_stem().unwrap_or_default().to_string_lossy()));
        let result = std::fs::create_dir_all(&dir)
            .map_err(|e| e.to_string())
            .and_then(|()| NifFile::load(nif_path).map_err(|e| e.to_string()))
            .and_then(|nif| nif_core_native::skinning::fbx_export::export_nif_to_fbx(&nif, &target, options).map_err(|e| e.to_string()));
        match result {
            Ok(()) => exported += 1,
            Err(e) => {
                failed += 1;
                log::warn!("Error converting {}: {e}", nif_path.display());
            }
        }
    }
    (exported, failed)
}

pub struct NifToFbxTool {
    src_dir: String,
    out_dir: String,
    recurse: bool,
    include_skeleton: bool,
    include_weights: bool,
    include_materials: bool,
    batch: Batch,
}

impl Default for NifToFbxTool {
    fn default() -> Self {
        Self {
            src_dir: String::new(),
            out_dir: String::new(),
            recurse: true,
            include_skeleton: true,
            include_weights: true,
            include_materials: true,
            batch: Batch::default(),
        }
    }
}

impl NifToFbxTool {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn start(&mut self) {
        if self.src_dir.is_empty() || !Path::new(&self.src_dir).is_dir() {
            self.batch.error = "Please select a valid source folder.".into();
            return;
        }
        if self.out_dir.is_empty() {
            self.batch.error = "Please select an output folder.".into();
            return;
        }
        let options = FbxExportOptions {
            include_skeleton: self.include_skeleton,
            include_weights: self.include_weights,
            include_materials: self.include_materials,
            ..Default::default()
        };
        let (src, out, recurse) = (PathBuf::from(&self.src_dir), PathBuf::from(&self.out_dir), self.recurse);
        self.batch.start("NIF to FBX", move |ctx| {
            let tasks = collect_files(&src, |p| has_ext(p, &["nif"]), recurse);
            if tasks.is_empty() {
                return Ok(Outcome::error("No NIF files found in source folder."));
            }
            std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
            let (exported, failed) = export_fbx_batch(&tasks, &out, &options, |i, n, m| {
                ctx.report(i as u64, n as u64, m);
                !ctx.is_cancelled()
            });
            ctx.report(tasks.len() as u64, tasks.len() as u64, "Done");
            Ok(Outcome::result(format!("Converted {exported}/{} NIF files to FBX. {failed} failed.", tasks.len())))
        });
    }
}

impl ToolWindow for NifToFbxTool {
    fn id(&self) -> &'static str {
        "nif_fbx_exporter"
    }
    fn title(&self) -> &str {
        "NIF to FBX"
    }
    fn description(&self) -> &str {
        "Batch convert NIF meshes to FBX"
    }
    fn default_size(&self) -> [f32; 2] {
        [750.0, 500.0]
    }
    fn draw_content(&mut self, ui: &Ui) {
        self.batch.poll();
        begin_form(ui, "##nif_fbx_exporter", 160.0, || {
            source_output_rows(ui, &mut self.src_dir, &mut self.out_dir, "_fbx", "Select folder with NIF files", "Select output folder for FBX files");
        });
        ui.separator();
        ui.checkbox("Include subdirectories", &mut self.recurse);
        ui.spacing();
        ui.text("Export Options:");
        ui.checkbox("Include skeleton", &mut self.include_skeleton);
        ui.checkbox("Include skin weights", &mut self.include_weights);
        ui.checkbox("Include materials", &mut self.include_materials);
        ui.spacing();
        ui.separator();
        if run_or_cancel(ui, &self.batch) {
            self.start();
        }
    }
    fn draw_footer(&mut self, ui: &Ui) {
        self.batch.footer(ui);
    }
    fn settings(&self) -> Value {
        json!({})
    }
    fn cleanup(&mut self) {
        self.batch.cleanup();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use indexmap::IndexMap;

    fn fields<const N: usize>(items: [(&str, NifValue); N]) -> IndexMap<String, NifValue> {
        items.into_iter().map(|(k, v)| (k.to_string(), v)).collect()
    }

    fn weapon_nif() -> NifFile {
        let xyz = |x: f64, y: f64, z: f64| NifValue::Struct(fields([("x", NifValue::Float(x)), ("y", NifValue::Float(y)), ("z", NifValue::Float(z))]));
        let mut nif = NifFile::new("fo4");
        let root = 0; // NifFile::new already holds the root BSFadeNode
        nif.blocks[root].set_field("Name", NifValue::String("Root".into()));
        let barrel = nif.add_block("NiNode", Some(fields([("Name", NifValue::String("Barrel01".into()))])));
        let verts = [(0.0, 0.0, 0.0), (10.0, 0.0, 0.0), (0.0, 1.0, 0.0), (0.0, 0.0, 1.0)]
            .map(|p| NifValue::Struct(fields([("Vertex", xyz(p.0, p.1, p.2))])));
        let shape = nif.add_block("BSTriShape", Some(fields([("Name", NifValue::String("BarrelMesh".into())), ("Vertex Data", NifValue::Array(verts.to_vec()))])));
        nif.blocks[barrel].set_field("Children", NifValue::Array(vec![NifValue::Ref(shape as i32)]));
        let other = nif.add_block("NiNode", Some(fields([("Name", NifValue::String("Sight".into()))])));
        nif.blocks[root].set_field("Children", NifValue::Array(vec![NifValue::Ref(barrel as i32), NifValue::Ref(other as i32)]));
        nif
    }

    #[test]
    fn preset_mappings_and_preview() {
        let tool = CollisionGeneratorTool::new();
        let rows = [("x".to_string(), "mopp".to_string()), ("  ".into(), "box".into()), ("barrel".into(), "capsule".into())];
        assert_eq!(part_mappings(&rows), [PartMapping::new("barrel", PartShape::Capsule)]);

        let nif = weapon_nif();
        let parts = identify_parts(&nif, 0, &part_mappings(&tool.mappings), GroupBy::Node);
        let (matched, unmatched) = preview_lines(&nif, &parts);
        assert_eq!(matched, ["Barrel01 -> barrel (capsule) [1 mesh(es), 4 verts]"]);
        assert_eq!(unmatched, ["[BSFadeNode] Root", "[NiNode] Sight"]);
    }

    #[test]
    fn output_paths() {
        let input = Path::new("C:/mods/meshes");
        let file = Path::new("C:/mods/meshes/w/gun.nif");
        assert_eq!(collision_output_path(file, input, "D:/out", true), file);
        assert_eq!(collision_output_path(file, input, "D:/out", false), Path::new("D:/out").join("meshes/w/gun.nif"));
        assert_eq!(collision_output_path(file, input, "", false), Path::new("C:/mods/meshes/w/gun_collision.nif"));
    }

    #[test]
    fn batch_counts_and_messages() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("meshes");
        std::fs::create_dir_all(&src).unwrap();
        weapon_nif().save(Some(src.join("gun.nif"))).unwrap();
        let mut empty = NifFile::new("fo4");
        empty.save(Some(src.join("plain.nif"))).unwrap();
        let mut tool = CollisionGeneratorTool::new();
        tool.input = src.display().to_string();
        tool.overwrite = false;
        tool.start();
        tool.batch.wait();
        // The synthetic vertex list does not survive a save (no vertex descriptor), so both files have no
        // parts on disk; generation is checked in memory below.
        assert_eq!(tool.batch.result, "Processed 0 file(s), skipped 2, errors 0 (out of 2 total)", "{}", tool.batch.error);
        assert!(!src.join("gun_collision.nif").exists());
        let mut nif = weapon_nif();
        let parts = identify_parts(&nif, 0, &weapon_presets(), GroupBy::Node);
        let params = PerPartParams { layer: "WEAPON", ..Default::default() };
        let result = generate_per_part_collision(&mut nif, 0, &parts, &params);
        assert!(result.success, "{}", result.description);
        assert!(nif.blocks.iter().any(|b| b.type_name.starts_with("bhk")));
        tool.input = dir.path().join("none").display().to_string();
        tool.start();
        tool.batch.wait();
        assert_eq!(tool.batch.error, "No .nif files found");

        let mut fbx = NifToFbxTool::new();
        fbx.start();
        assert_eq!(fbx.batch.error, "Please select a valid source folder.");
        fbx.src_dir = src.display().to_string();
        fbx.out_dir = dir.path().join("fbx").display().to_string();
        fbx.recurse = false;
        fbx.start();
        fbx.batch.wait();
        assert_eq!(fbx.batch.result, "Converted 2/2 NIF files to FBX. 0 failed.", "{}", fbx.batch.error);
        assert!(dir.path().join("fbx/gun.fbx").is_file());
    }
}
