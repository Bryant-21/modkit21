//! NIF header view of the Properties panel: creator and export info are editable, the rest is derived and read-only;
//! `.bto`/`.btr` files add read diagnostics.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use dear_app::imgui::Ui;
use nif_core::model::{NifBlock, NifFile, NifValue};
use nif_core::operations::OperationResult;
use nif_core::operations::actions::NifAction;
use nif_core::operations::access::{num, string_field};
use ui_kit::widgets::{scaled, semantic_color};

use super::PanelCtx;

pub const HEADER_BLOCK_ID: i64 = -1;
const LOD_SHAPE_TYPES: [&str; 3] = ["BSTriShape", "BSSubIndexTriShape", "BSMeshLODTriShape"];

#[derive(Debug, Clone, PartialEq)]
pub enum HeaderValue {
    Creator(String),
    ExportInfo(Vec<String>),
}

pub struct SetHeaderFieldAction {
    old: HeaderValue,
    new: HeaderValue,
}

impl SetHeaderFieldAction {
    pub fn new(old: HeaderValue, new: HeaderValue) -> Self {
        Self { old, new }
    }

    fn field_name(&self) -> &'static str {
        match self.new {
            HeaderValue::Creator(_) => "creator",
            HeaderValue::ExportInfo(_) => "export_info",
        }
    }

    fn apply(nif: &mut NifFile, value: &HeaderValue) {
        match value {
            HeaderValue::Creator(s) => nif.header.creator = s.clone(),
            HeaderValue::ExportInfo(lines) => nif.header.export_info = lines.clone(),
        }
    }
}

impl NifAction for SetHeaderFieldAction {
    fn execute(&mut self, nif: &mut NifFile) -> OperationResult {
        Self::apply(nif, &self.new);
        OperationResult::ok(self.description(), Vec::new())
    }

    fn undo(&mut self, nif: &mut NifFile) -> OperationResult {
        Self::apply(nif, &self.old);
        OperationResult::ok(format!("Undo: {}", self.description()), Vec::new())
    }

    fn description(&self) -> String {
        format!("Set header.{}", self.field_name())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LodTile {
    pub world: String,
    pub level: i64,
    pub x: i64,
    pub y: i64,
    pub season: String,
}

/// `World.level.x.y[.Season...].bto|btr`; the season only counts for `.bto`.
pub fn parse_lod_tile_name(file_path: &str) -> Option<LodTile> {
    let name = file_path.rsplit(['/', '\\']).next()?;
    let (stem, kind) = name.rsplit_once('.')?;
    let is_bto = kind.eq_ignore_ascii_case("bto");
    if !is_bto && !kind.eq_ignore_ascii_case("btr") {
        return None;
    }
    let parts: Vec<&str> = stem.split('.').collect();
    let is_int = |s: &str| s.strip_prefix('-').unwrap_or(s).chars().all(|c| c.is_ascii_digit()) && !s.trim_start_matches('-').is_empty();
    // The world name may itself contain dots: take the first run of three ints after a non-empty world.
    (1..parts.len().saturating_sub(2)).find_map(|i| {
        let (l, x, y) = (parts[i], parts[i + 1], parts[i + 2]);
        if !(is_int(l) && is_int(x) && is_int(y)) || parts[..i].join(".").is_empty() || parts[i + 3..].iter().any(|s| s.is_empty()) {
            return None;
        }
        let season: String = parts[i + 3..].iter().map(|s| format!(".{s}")).collect();
        Some(LodTile { world: parts[..i].join("."), level: l.parse().ok()?, x: x.parse().ok()?, y: y.parse().ok()?, season: if is_bto { season } else { String::new() } })
    })
}

#[derive(Debug, Clone, PartialEq)]
pub struct ShapeSummary {
    pub block_id: usize,
    pub type_name: String,
    pub name: String,
    pub vertices: i64,
    pub triangles: i64,
    pub segments: i64,
    pub vertex_desc: Option<i64>,
    pub translation: Option<String>,
    pub scale: Option<String>,
    pub shader_property: Option<i64>,
    pub alpha_property: Option<i64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LodDiagnostics {
    pub kind: &'static str,
    pub tile: Option<LodTile>,
    pub block_type_counts: Vec<(String, usize)>,
    pub fields_by_type: Vec<(String, Vec<String>)>,
    pub shape_summaries: Vec<ShapeSummary>,
    pub shape_lines: Vec<String>,
    pub texture_paths: Vec<String>,
    /// `(block id, type, unread bytes)`.
    pub remainders: Vec<(usize, String, usize)>,
    /// `(vertices, triangles, segments)`.
    pub totals: (i64, i64, i64),
}

fn int_value(value: Option<&NifValue>) -> Option<i64> {
    match value? {
        NifValue::Int(i) => Some(*i),
        NifValue::UInt(u) => i64::try_from(*u).ok(),
        NifValue::Ref(r) => Some(i64::from(*r)),
        NifValue::Float(f) if f.fract() == 0.0 => Some(*f as i64),
        _ => None,
    }
}

/// `x or len(list) or 0`: a zero count falls through to the list length.
fn count_or_len(block: &NifBlock, count: &str, list: &str) -> i64 {
    int_value(block.get_field(count)).filter(|n| *n != 0).or_else(|| match block.get_field(list) {
        Some(NifValue::Array(items)) if !items.is_empty() => Some(items.len() as i64),
        _ => None,
    })
    .unwrap_or(0)
}

/// Float repr: integral values keep a `.0`.
pub(crate) fn py_float(v: f64) -> String {
    if v.is_finite() && v.fract() == 0.0 && v.abs() < 1e16 { format!("{v:.1}") } else { format!("{v}") }
}

fn format_vec3(value: Option<&NifValue>) -> Option<String> {
    let coords = match value? {
        v @ NifValue::Struct(_) => ["x", "y", "z"].map(|k| nif_core::operations::access::field(v, k).and_then(num)),
        NifValue::Vec3(v) => v.map(|c| Some(f64::from(c))),
        _ => return None,
    };
    let [Some(x), Some(y), Some(z)] = coords else { return None };
    Some(format!("({x:.2}, {y:.2}, {z:.2})"))
}

fn shape_summary(block: &NifBlock) -> ShapeSummary {
    ShapeSummary {
        block_id: block.block_id,
        type_name: block.type_name.clone(),
        name: string_field(block, "Name"),
        vertices: count_or_len(block, "Num Vertices", "Vertex Data"),
        triangles: count_or_len(block, "Num Triangles", "Triangles"),
        segments: count_or_len(block, "Num Segments", "Segment"),
        vertex_desc: int_value(block.get_field("Vertex Desc")),
        translation: format_vec3(block.get_field("Translation")),
        scale: block.get_field("Scale").and_then(|v| match v {
            NifValue::Float(f) => Some(py_float(*f)),
            other => int_value(Some(other)).map(|i| i.to_string()),
        }),
        shader_property: int_value(block.get_field("Shader Property")),
        alpha_property: int_value(block.get_field("Alpha Property")),
    }
}

pub fn shape_summary_line(s: &ShapeSummary) -> String {
    let mut label = format!("[{}] {}", s.block_id, s.type_name);
    if !s.name.is_empty() {
        label.push_str(&format!(" '{}'", s.name));
    }
    let mut parts = vec![format!("verts={}", s.vertices), format!("tris={}", s.triangles)];
    if s.segments != 0 {
        parts.push(format!("segments={}", s.segments));
    }
    parts.extend(s.vertex_desc.map(|d| format!("vertex_desc=0x{d:X}")));
    parts.extend(s.translation.as_ref().map(|t| format!("translation={t}")));
    parts.extend(s.scale.as_ref().map(|v| format!("scale={v}")));
    parts.extend(s.shader_property.filter(|p| *p >= 0).map(|p| format!("shader={p}")));
    parts.extend(s.alpha_property.filter(|p| *p >= 0).map(|p| format!("alpha={p}")));
    format!("{label}: {}", parts.join(", "))
}

fn texture_paths(nif: &NifFile) -> Vec<String> {
    let mut set = BTreeSet::new();
    for block in nif.blocks.iter().filter(|b| b.type_name == "BSShaderTextureSet") {
        if let Some(NifValue::Array(items)) = block.get_field("Textures") {
            for item in items {
                if let NifValue::String(s) | NifValue::Char(s) = item
                    && !s.is_empty()
                {
                    set.insert(s.clone());
                }
            }
        }
    }
    let mut out: Vec<String> = set.into_iter().collect();
    out.sort_by_key(|s| s.to_lowercase());
    out
}

pub fn collect_bto_btr_diagnostics(nif: &NifFile, file_path: &str) -> Option<LodDiagnostics> {
    let ext = Path::new(file_path).extension()?.to_string_lossy().to_lowercase();
    let kind = match ext.as_str() {
        "bto" => "Object LOD (.bto)",
        "btr" => "Terrain LOD (.btr)",
        _ => return None,
    };
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut fields: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut remainders = Vec::new();
    let mut shapes = Vec::new();
    for block in &nif.blocks {
        *counts.entry(block.type_name.clone()).or_default() += 1;
        fields.entry(block.type_name.clone()).or_default().extend(block.fields.keys().cloned());
        if !block.remainder.is_empty() {
            remainders.push((block.block_id, block.type_name.clone(), block.remainder.len()));
        }
        if LOD_SHAPE_TYPES.contains(&block.type_name.as_str()) {
            shapes.push(shape_summary(block));
        }
    }
    let lower_sorted = |mut v: Vec<(String, usize)>| {
        v.sort_by_key(|(k, _)| k.to_lowercase());
        v
    };
    let mut fields_by_type: Vec<(String, Vec<String>)> = fields
        .into_iter()
        .map(|(t, set)| {
            let mut names: Vec<String> = set.into_iter().collect();
            names.sort_by_key(|n| n.to_lowercase());
            (t, names)
        })
        .collect();
    fields_by_type.sort_by_key(|(t, _)| t.to_lowercase());
    let totals = shapes.iter().fold((0, 0, 0), |(v, t, s), x| (v + x.vertices, t + x.triangles, s + x.segments));
    Some(LodDiagnostics {
        kind,
        tile: parse_lod_tile_name(file_path),
        block_type_counts: lower_sorted(counts.into_iter().collect()),
        fields_by_type,
        shape_lines: shapes.iter().map(shape_summary_line).collect(),
        shape_summaries: shapes,
        texture_paths: texture_paths(nif),
        remainders,
        totals,
    })
}

fn endian_label(value: u8) -> String {
    match value {
        1 => "Little-endian (1)".into(),
        0 => "Big-endian (0)".into(),
        v => format!("Unknown ({v})"),
    }
}

fn lines_child(ui: &Ui, id: &str, lines: &[String], height: f32) {
    ui.child_window(id).size([0.0, scaled(ui, height)]).border(true).build(ui, || {
        for line in lines {
            ui.text(line);
        }
    });
}

fn section(ui: &Ui, label: &str, body: impl FnOnce()) {
    if ui.collapsing_header(label, dear_app::imgui::TreeNodeFlags::empty()) {
        body();
    }
}

fn draw_bto_btr_diagnostics(ui: &Ui, nif: &NifFile, file_path: &str) {
    let Some(d) = collect_bto_btr_diagnostics(nif, file_path) else { return };
    ui.separator();
    ui.text_colored(semantic_color(ui, "accent"), "BTO/BTR Read Diagnostics");
    ui.separator();
    ui.text(format!("LOD file kind: {}", d.kind));
    if let Some(tile) = &d.tile {
        ui.text(format!("Tile: world={} level={} x={} y={}", tile.world, tile.level, tile.x, tile.y));
        if !tile.season.is_empty() {
            ui.text(format!("Season suffix: {}", tile.season));
        }
    }
    let (v, t, s) = d.totals;
    ui.text(format!("Shape totals: {} shapes, {v} verts, {t} tris, {s} segments", d.shape_summaries.len()));
    if d.remainders.is_empty() {
        ui.text("Unread remainder bytes: 0");
    } else {
        let bytes: usize = d.remainders.iter().map(|r| r.2).sum();
        ui.text_colored(semantic_color(ui, "warning"), format!("Unread remainder bytes: {bytes} across {} blocks", d.remainders.len()));
    }
    if !d.shape_lines.is_empty() {
        section(ui, &format!("LOD Shape Readout [{}]", d.shape_lines.len()), || lines_child(ui, "lod_shape_readout", &d.shape_lines, 180.0));
    }
    if !d.texture_paths.is_empty() {
        section(ui, &format!("Texture Paths [{}]", d.texture_paths.len()), || lines_child(ui, "lod_texture_paths", &d.texture_paths, 160.0));
    }
    if !d.block_type_counts.is_empty() {
        let lines: Vec<String> = d.block_type_counts.iter().map(|(t, c)| format!("{t}: {c}")).collect();
        section(ui, &format!("Block Type Counts [{}]", lines.len()), || lines_child(ui, "lod_block_type_counts", &lines, 160.0));
    }
    if !d.fields_by_type.is_empty() {
        let lines: Vec<String> = d.fields_by_type.iter().map(|(t, f)| format!("{t}: {}", f.join(", "))).collect();
        section(ui, &format!("Unique Read Fields by Block Type [{}]", lines.len()), || lines_child(ui, "lod_unique_read_fields", &lines, 260.0));
    }
    if !d.remainders.is_empty() {
        let lines: Vec<String> = d.remainders.iter().map(|(id, t, b)| format!("[{id}] {t}: {b} bytes")).collect();
        section(ui, &format!("Unread Remainders [{}]", lines.len()), || lines_child(ui, "lod_unread_remainders", &lines, 140.0));
    }
}

fn push_header(ctx: &mut PanelCtx, nif_id: &str, old: HeaderValue, new: HeaderValue) {
    let Some(nif) = ctx.nif_mut(nif_id) else { return };
    let mut action = SetHeaderFieldAction::new(old, new);
    action.execute(nif);
    ctx.undo.push(ctx.registry, nif_id, Box::new(action));
}

pub fn draw_header_props(ui: &Ui, ctx: &mut PanelCtx, nif_id: &str) {
    let Some(session) = ctx.registry.get_session(nif_id) else {
        ui.text_colored(semantic_color(ui, "error"), format!("No session: {nif_id}"));
        return;
    };
    let h = session.nif.header.clone();
    ui.text_colored(semantic_color(ui, "accent"), "NIF Header");
    ui.same_line();
    ui.text_disabled(format!("({nif_id})"));
    ui.separator();

    let mut edit: Option<(HeaderValue, HeaderValue)> = None;
    ui.child_window("header_scroll").size([0.0, 0.0]).build(ui, || {
        ui.text_colored(semantic_color(ui, "success"), "Editable");
        ui.separator();
        let mut creator = h.creator.clone();
        if ui.input_text("Creator", &mut creator).build() {
            edit = Some((HeaderValue::Creator(h.creator.clone()), HeaderValue::Creator(creator)));
        }
        section(ui, &format!("Export Info [{}]", h.export_info.len()), || {
            let mut remove = None;
            for (i, line) in h.export_info.iter().enumerate() {
                let _id = ui.push_id(i as i32);
                let mut text = line.clone();
                if ui.input_text(format!("[{i}]"), &mut text).build() {
                    let mut lines = h.export_info.clone();
                    lines[i] = text;
                    edit = Some((HeaderValue::ExportInfo(h.export_info.clone()), HeaderValue::ExportInfo(lines)));
                }
                ui.same_line();
                if ui.small_button("X") {
                    remove = Some(i);
                }
            }
            if let Some(i) = remove {
                let mut lines = h.export_info.clone();
                lines.remove(i);
                edit = Some((HeaderValue::ExportInfo(h.export_info.clone()), HeaderValue::ExportInfo(lines)));
            }
            if ui.small_button("+ Add line") {
                let mut lines = h.export_info.clone();
                lines.push(String::new());
                edit = Some((HeaderValue::ExportInfo(h.export_info.clone()), HeaderValue::ExportInfo(lines)));
            }
        });

        ui.separator();
        ui.text_colored(semantic_color(ui, "accent"), "Version / Format");
        ui.separator();
        ui.text(format!("Header string: {}", h.header_string));
        let (a, b, c, d) = h.version;
        ui.text(format!("Version: {a}.{b}.{c}.{d}"));
        ui.text(format!("Version packed: 0x{:08X}", h.version_packed));
        ui.text(format!("User version: {}", h.user_version));
        ui.text(format!("BS version: {}", h.bs_version));
        ui.text(format!("Endian: {}", endian_label(h.endian_type)));
        if let Some(profile) = session.game_profile {
            ui.text(format!("Detected game: {}", profile.display_name));
        }

        ui.separator();
        ui.text_colored(semantic_color(ui, "accent"), "Derived (read-only)");
        ui.separator();
        ui.text(format!("Block count: {}", session.nif.blocks.len()));
        ui.text(format!("Block type names: {}", h.block_type_names.len()));
        ui.text(format!("String table: {} entries", h.strings.len()));
        ui.text(format!("Max string length: {}", h.max_string_length));
        ui.text(format!("Groups: {}", h.groups.len()));
        if !h.sf_export_data.is_empty() {
            ui.text(format!("Starfield export data: {} bytes", h.sf_export_data.len()));
        }
        draw_bto_btr_diagnostics(ui, &session.nif, &session.file_path);

        if !h.strings.is_empty() {
            let lines: Vec<String> = h.strings.iter().enumerate().map(|(i, s)| format!("[{i}] {s}")).collect();
            section(ui, &format!("Strings [{}]", lines.len()), || lines_child(ui, "strings_scroll", &lines, 200.0));
        }
        if !h.block_type_names.is_empty() {
            let lines: Vec<String> = h.block_type_names.iter().enumerate().map(|(i, s)| format!("[{i}] {s}")).collect();
            section(ui, &format!("Block Type Names [{}]", lines.len()), || lines_child(ui, "btn_scroll", &lines, 200.0));
        }
    });
    if let Some((old, new)) = edit {
        push_header(ctx, nif_id, old, new);
    }
}

#[cfg(test)]
mod tests {
    use indexmap::IndexMap;

    use super::*;
    use crate::panels::test_support::Harness;

    fn block(id: usize, type_name: &str, fields: Vec<(&str, NifValue)>, remainder: &[u8]) -> NifBlock {
        let mut b = NifBlock::new(id, type_name);
        b.fields = fields.into_iter().map(|(k, v)| (k.to_owned(), v)).collect::<IndexMap<_, _>>();
        b.remainder = remainder.to_vec();
        b
    }

    fn st(entries: Vec<(&str, NifValue)>) -> NifValue {
        NifValue::Struct(entries.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
    }

    #[test]
    fn bto_diagnostics_report_tile_fields_and_remainders() {
        let mut nif = NifFile::new("fo4");
        nif.blocks = vec![
            block(
                0,
                "BSSubIndexTriShape",
                vec![
                    ("Name", NifValue::String("obj".into())),
                    ("Num Vertices", NifValue::UInt(12)),
                    ("Num Triangles", NifValue::UInt(5)),
                    ("Num Segments", NifValue::UInt(2)),
                    ("Segment", NifValue::Array(vec![st(vec![]), st(vec![])])),
                    ("Vertex Desc", NifValue::UInt(0x1B00000430205)),
                    ("Translation", st(vec![("x", NifValue::Float(1.0)), ("y", NifValue::Float(2.0)), ("z", NifValue::Float(3.0))])),
                    ("Scale", NifValue::Float(1.0)),
                    ("Shader Property", NifValue::Ref(1)),
                    ("Alpha Property", NifValue::Ref(-1)),
                ],
                &[],
            ),
            block(1, "BSLightingShaderProperty", vec![("Shader Type", NifValue::UInt(0)), ("Shader Flags 1:FO4", NifValue::UInt(0x80400201))], &[0xAA, 0xBB]),
            block(2, "BSShaderTextureSet", vec![("Textures", NifValue::Array(vec![NifValue::String(r"Data\textures\terrain\w\objects\w.objects.dds".into())]))], &[]),
        ];
        let d = collect_bto_btr_diagnostics(&nif, r"Meshes\Terrain\W\Objects\W.16.-9.5.Winter.bto").unwrap();
        assert_eq!(d.kind, "Object LOD (.bto)");
        assert_eq!(d.tile, Some(LodTile { world: "W".into(), level: 16, x: -9, y: 5, season: ".Winter".into() }));
        assert_eq!(d.totals, (12, 5, 2));
        assert_eq!(d.remainders, [(1, "BSLightingShaderProperty".to_owned(), 2)]);
        assert_eq!(d.texture_paths, [r"Data\textures\terrain\w\objects\w.objects.dds"]);
        assert!(d.fields_by_type.iter().find(|(t, _)| t == "BSLightingShaderProperty").unwrap().1.contains(&"Shader Flags 1:FO4".to_owned()));
        assert_eq!(d.shape_lines[0], "[0] BSSubIndexTriShape 'obj': verts=12, tris=5, segments=2, vertex_desc=0x1B00000430205, translation=(1.00, 2.00, 3.00), scale=1.0, shader=1");
    }

    #[test]
    fn btr_counts_fall_back_to_array_lengths() {
        let mut nif = NifFile::new("fo4");
        let tri = st(vec![("v1", NifValue::UInt(0)), ("v2", NifValue::UInt(1)), ("v3", NifValue::UInt(2))]);
        nif.blocks = vec![block(0, "BSTriShape", vec![("Vertex Data", NifValue::Array(vec![st(vec![]); 3])), ("Triangles", NifValue::Array(vec![tri]))], &[])];
        let d = collect_bto_btr_diagnostics(&nif, "Tamriel.4.0.0.btr").unwrap();
        assert_eq!(d.kind, "Terrain LOD (.btr)");
        assert_eq!(d.tile.unwrap().season, "");
        assert_eq!(d.totals, (3, 1, 0));
        assert!(collect_bto_btr_diagnostics(&nif, "x.nif").is_none());
        assert!(parse_lod_tile_name("NotATile.bto").is_none());
    }

    #[test]
    fn header_edit_is_undoable() {
        let mut h = Harness::new(NifFile::new("fo4"));
        let mut ctx = h.ctx();
        push_header(&mut ctx, "main", HeaderValue::Creator(String::new()), HeaderValue::Creator("Me".into()));
        assert_eq!(h.nif().header.creator, "Me");
        assert!(h.registry.get_session("main").unwrap().dirty);
        h.undo.undo(&mut h.registry);
        assert_eq!(h.nif().header.creator, "");
    }
}
