//! Properties panel: schema-aware widgets for the selected block's
//! fields. Discrete edits are undoable at once; drags apply live and push one undo entry on release.

use std::borrow::Cow;

use dear_app::imgui::{ListClipper, NumericFormat, StyleColor, TableColumnFlags, TableFlags, Ui};
use nif_core::model::{NifBlock, NifFile, NifValue};
use nif_core::operations::access::{field, num, ref_id};
use nif_core::operations::actions::{CompositeAction, NifAction, SetFieldAction};
use nif_core::operations::bsx_flags::BSX_FLAG_DEFS;
use nif_core::schema::{BitfieldTypeDef, BitflagTypeDef, EnumTypeDef, FieldDef, SCHEMA};
use ui_kit::widgets::{scaled, semantic_color};

use super::collision_info::{
    COLL_OBJ_FLAGS, HavokShapeInfo, find_physics_system_shape, havok_shape_detail_lines, is_collision_block, summarize_collision_block,
};
use super::properties_header::{HEADER_BLOCK_ID, draw_header_props};
use super::{EditorAction, PanelCtx};

const BHK_COLL_OBJ_TYPES: [&str; 4] = ["bhkCollisionObject", "bhkNPCollisionObject", "bhkBlendCollisionObject", "bhkSPCollisionObject"];
pub const NIF_FLOAT_SENTINEL_THRESHOLD: f64 = 3.4e38;
pub const DEFAULT_FLOAT_FIELD_SLIDER_BOUNDS: (f32, f32) = (-100.0, 100.0);
const PALETTE_SCALE: &str = "Grayscale to Palette Scale";

pub fn is_nif_float_sentinel(value: f64) -> bool {
    value.is_infinite() || value.abs() >= NIF_FLOAT_SENTINEL_THRESHOLD
}

pub fn float_field_slider_bounds(name: &str, value: f64) -> Option<(f32, f32)> {
    if is_nif_float_sentinel(value) {
        None
    } else if name == PALETTE_SCALE {
        Some((0.0, 1.0))
    } else {
        Some(DEFAULT_FLOAT_FIELD_SLIDER_BOUNDS)
    }
}

/// Heuristic for int fields without a schema type.
pub fn looks_like_ref(name: &str) -> bool {
    let leaf = name.rsplit('.').next().unwrap_or(name).split('[').next().unwrap_or("");
    const REF_NAMES: [&str; 13] = [
        "Shader Property",
        "Alpha Property",
        "Collision Object",
        "Skin",
        "Skin Instance",
        "Texture Set",
        "Controller",
        "Interpolator",
        "Data",
        "Extra Data",
        "Target",
        "Root Node",
        "Manager",
    ];
    REF_NAMES.contains(&leaf) || leaf.contains("Property") || leaf.contains("Ref")
}

pub fn is_path_field(type_name: &str, name: &str) -> bool {
    let lower = name.to_lowercase();
    (type_name == "BSShaderTextureSet" && lower.starts_with("texture"))
        || (matches!(type_name, "BSLightingShaderProperty" | "BSEffectShaderProperty") && lower == "name")
        || (type_name == "BSLightingShaderProperty" && name == "RootMaterial")
        || (type_name == "BSBehaviorGraphExtraData" && matches!(lower.as_str(), "name" | "behaviour graph file"))
        || lower.contains("file")
        || lower.contains("path")
}

/// Pitch, yaw, roll in degrees from a row-major matrix (ZYX convention).
pub fn matrix33_to_euler(m: [[f64; 3]; 3]) -> (f64, f64, f64) {
    let sy = (-m[0][2]).clamp(-1.0, 1.0);
    let pitch = sy.asin();
    let (yaw, roll) = if sy.abs() < 0.9999 { (m[0][1].atan2(m[0][0]), m[1][2].atan2(m[2][2])) } else { ((-m[1][0]).atan2(m[1][1]), 0.0) };
    (pitch.to_degrees(), yaw.to_degrees(), roll.to_degrees())
}

pub fn euler_to_matrix33(pitch: f64, yaw: f64, roll: f64) -> [[f64; 3]; 3] {
    let (sp, cp) = pitch.to_radians().sin_cos();
    let (sy, cy) = yaw.to_radians().sin_cos();
    let (sr, cr) = roll.to_radians().sin_cos();
    [
        [cy * cp, sy * cp, -sp],
        [cy * sp * sr - sy * cr, sy * sp * sr + cy * cr, cp * sr],
        [cy * sp * cr + sy * sr, sy * sp * cr - cy * sr, cp * cr],
    ]
}

/// Pitch, yaw, roll in degrees.
pub fn quat_to_euler(w: f64, x: f64, y: f64, z: f64) -> (f64, f64, f64) {
    let roll = (2.0 * (w * x + y * z)).atan2(1.0 - 2.0 * (x * x + y * y));
    let pitch = (2.0 * (w * y - z * x)).clamp(-1.0, 1.0).asin();
    let yaw = (2.0 * (w * z + x * y)).atan2(1.0 - 2.0 * (y * y + z * z));
    (pitch.to_degrees(), yaw.to_degrees(), roll.to_degrees())
}

/// Schema definition of a block field; matches `Name` or `Name:Suffix` keys.
pub fn field_def(defs: &[&'static FieldDef], key: &str) -> Option<&'static FieldDef> {
    defs.iter().copied().find(|d| d.name == key || d.suffix.is_some_and(|s| key.strip_prefix(d.name).and_then(|r| r.strip_prefix(':')) == Some(s)))
}

fn struct_defs(fdef: Option<&FieldDef>) -> Vec<&'static FieldDef> {
    fdef.and_then(|f| SCHEMA.get_struct(f.type_name)).map(|s| s.fields.iter().collect()).unwrap_or_default()
}

fn has_keys(value: &NifValue, wanted: &[&str]) -> bool {
    match value {
        NifValue::Struct(fields) => fields.len() == wanted.len() && wanted.iter().all(|k| fields.contains_key(*k)),
        _ => false,
    }
}

fn int_of(value: &NifValue) -> i64 {
    match value {
        NifValue::Int(i) => *i,
        NifValue::UInt(u) => *u as i64,
        NifValue::Float(f) => *f as i64,
        NifValue::Ref(r) => i64::from(*r),
        NifValue::Bool(b) => i64::from(*b),
        _ => 0,
    }
}

pub(crate) fn int_like(old: &NifValue, v: i64) -> NifValue {
    match old {
        NifValue::UInt(_) if v >= 0 => NifValue::UInt(v as u64),
        NifValue::Ref(_) => NifValue::Ref(v as i32),
        _ => NifValue::Int(v),
    }
}

#[derive(Debug, Clone, Copy)]
pub enum FieldKind {
    BsxFlags,
    BhkCollFlags,
    Null,
    Bytes,
    Array,
    Enum(&'static EnumTypeDef),
    Bitflags(&'static BitflagTypeDef),
    Bitfield(&'static BitfieldTypeDef),
    Ref,
    Color,
    StringIndex,
    Quaternion,
    Vector3,
    Matrix33,
    Struct,
    Bool,
    Int,
    Float,
    Path,
    Text,
    Other,
}

fn is_color_struct(value: &NifValue) -> bool {
    has_keys(value, &["r", "g", "b"]) || has_keys(value, &["r", "g", "b", "a"])
}

fn is_matrix_struct(value: &NifValue) -> bool {
    field(value, "m11").is_some() && field(value, "m33").is_some()
}

pub fn classify_field(type_name: &str, name: &str, value: &NifValue, fdef: Option<&FieldDef>) -> FieldKind {
    if type_name == "BSXFlags" && name == "Integer Data" {
        return FieldKind::BsxFlags;
    }
    if BHK_COLL_OBJ_TYPES.contains(&type_name) && name == "Flags" {
        return FieldKind::BhkCollFlags;
    }
    match value {
        NifValue::Null => return FieldKind::Null,
        NifValue::Bytes(_) => return FieldKind::Bytes,
        NifValue::Array(_) => return FieldKind::Array,
        NifValue::Ref(_) => return FieldKind::Ref,
        _ => {}
    }
    if let Some(def) = fdef {
        let t = def.type_name;
        if let Some(e) = SCHEMA.get_enum(t) {
            return FieldKind::Enum(e);
        }
        if let Some(b) = SCHEMA.get_bitflag(t) {
            return FieldKind::Bitflags(b);
        }
        if let Some(b) = SCHEMA.get_bitfield(t) {
            return FieldKind::Bitfield(b);
        }
        match t {
            "Ref" | "Ptr" => return FieldKind::Ref,
            "Color3" | "ByteColor3" | "Color4" | "ByteColor4" | "ByteColor4BGRA" => return FieldKind::Color,
            "StringIndex" if matches!(value, NifValue::Int(_) | NifValue::UInt(_)) => return FieldKind::StringIndex,
            _ => {}
        }
    }
    match value {
        NifValue::Color3(_) | NifValue::Color4(_) => FieldKind::Color,
        NifValue::Quaternion(_) => FieldKind::Quaternion,
        NifValue::Vec3(_) => FieldKind::Vector3,
        NifValue::Matrix33(_) => FieldKind::Matrix33,
        v @ NifValue::Struct(_) => {
            if has_keys(v, &["w", "x", "y", "z"]) {
                FieldKind::Quaternion
            } else if has_keys(v, &["x", "y", "z"]) {
                FieldKind::Vector3
            } else if is_color_struct(v) {
                FieldKind::Color
            } else if is_matrix_struct(v) {
                FieldKind::Matrix33
            } else {
                FieldKind::Struct
            }
        }
        NifValue::Int(_) | NifValue::UInt(_) if looks_like_ref(name) => FieldKind::Ref,
        NifValue::Bool(_) => FieldKind::Bool,
        NifValue::Int(_) | NifValue::UInt(_) => FieldKind::Int,
        NifValue::Float(_) => FieldKind::Float,
        NifValue::String(_) | NifValue::Char(_) if is_path_field(type_name, name) => FieldKind::Path,
        NifValue::String(_) | NifValue::Char(_) => FieldKind::Text,
        _ => FieldKind::Other,
    }
}

/// Display order is row-major; nif.xml `mRC` struct names are column-major.
fn matrix_rows(value: &NifValue) -> [[f64; 3]; 3] {
    match value {
        NifValue::Matrix33(m) => m.map(|r| r.map(f64::from)),
        v => std::array::from_fn(|r| {
            std::array::from_fn(|c| field(v, &format!("m{}{}", c + 1, r + 1)).and_then(num).unwrap_or(if r == c { 1.0 } else { 0.0 }))
        }),
    }
}

fn matrix_value(old: &NifValue, m: [[f64; 3]; 3]) -> NifValue {
    match old {
        NifValue::Matrix33(_) => NifValue::Matrix33(m.map(|r| r.map(|v| v as f32))),
        _ => NifValue::Struct(
            (0..3).flat_map(|c| (0..3).map(move |r| (c, r))).map(|(c, r)| (format!("m{}{}", c + 1, r + 1), NifValue::Float(m[r][c]))).collect(),
        ),
    }
}

/// Components in `order`, from a struct (missing read as `default`) or an array variant.
fn components<const N: usize>(value: &NifValue, order: [&str; N], default: [f64; N]) -> [f64; N] {
    let from_slice = |v: &[f32]| std::array::from_fn(|i| v.get(i).map_or(default[i], |c| f64::from(*c)));
    match value {
        NifValue::Vec3(v) | NifValue::Color3(v) => from_slice(v),
        // Quaternion arrays are w, x, y, z like the struct order used here.
        NifValue::Vec4(v) | NifValue::Color4(v) | NifValue::Quaternion(v) => from_slice(v),
        v => std::array::from_fn(|i| field(v, order[i]).and_then(num).unwrap_or(default[i])),
    }
}

/// Writes components back in the old value's variant; struct extras (a vector's `w`) are kept.
fn with_components(old: &NifValue, order: &[&str], vals: &[f64]) -> NifValue {
    let f = |i: usize| vals[i] as f32;
    match old {
        NifValue::Vec3(_) => NifValue::Vec3([f(0), f(1), f(2)]),
        NifValue::Color3(_) => NifValue::Color3([f(0), f(1), f(2)]),
        NifValue::Color4(_) => NifValue::Color4([f(0), f(1), f(2), f(3)]),
        NifValue::Vec4(v) => NifValue::Vec4([f(0), f(1), f(2), v[3]]),
        NifValue::Quaternion(_) => NifValue::Quaternion([f(0), f(1), f(2), f(3)]),
        NifValue::Struct(fields) => {
            let mut fields = fields.clone();
            for (k, v) in order.iter().zip(vals) {
                fields.insert((*k).to_owned(), NifValue::Float(*v));
            }
            NifValue::Struct(fields)
        }
        _ => NifValue::Struct(order.iter().zip(vals).map(|(k, v)| ((*k).to_owned(), NifValue::Float(*v))).collect()),
    }
}

fn color_has_alpha(value: &NifValue, fdef: Option<&FieldDef>) -> bool {
    match value {
        NifValue::Color4(_) | NifValue::Vec4(_) => true,
        NifValue::Color3(_) | NifValue::Vec3(_) => false,
        NifValue::Struct(_) => field(value, "a").is_some(),
        _ => fdef.is_some_and(|f| f.type_name.contains('4')),
    }
}

fn text_value(value: &NifValue) -> &str {
    match value {
        NifValue::String(s) | NifValue::Char(s) => s,
        _ => "",
    }
}

fn text_like(old: &NifValue, s: String) -> NifValue {
    match old {
        NifValue::Char(_) => NifValue::Char(s),
        _ => NifValue::String(s),
    }
}

fn fmt(format: &str) -> NumericFormat<'_, f32> {
    NumericFormat::<f32>::new(format).expect("valid format")
}

/// Requests a frame of widgets produced; applied after drawing so the block can stay borrowed.
#[derive(Debug, Clone, PartialEq)]
pub enum Edit {
    Set { name: String, old: NifValue, new: NifValue },
    Drag { name: String, old: NifValue, new: NifValue },
    Release { name: String },
    Select(usize),
    Browse(String),
    ResetTransform,
}

#[derive(Debug, Clone, PartialEq)]
struct DragState {
    nif_id: String,
    block_id: usize,
    name: String,
    old: NifValue,
    current: NifValue,
}

#[derive(Default)]
pub struct PropertiesPanel {
    drag: Option<DragState>,
}

struct Fields<'a> {
    ui: &'a Ui,
    nif: &'a NifFile,
    block: &'a NifBlock,
    game_id: Option<&'static str>,
    edits: Vec<Edit>,
    /// Window-local x where controls start, so values line up in one column at any nesting depth.
    value_x: f32,
}

impl Fields<'_> {
    fn field_label(&self, label: &str) -> String {
        ui_kit::widgets::field_label(self.ui, label, self.value_x)
    }

    fn set(&mut self, name: &str, old: &NifValue, new: NifValue) {
        self.edits.push(Edit::Set { name: name.to_owned(), old: old.clone(), new });
    }

    fn drag(&mut self, name: &str, old: &NifValue, new: NifValue) {
        self.edits.push(Edit::Drag { name: name.to_owned(), old: old.clone(), new });
    }

    fn release(&mut self, name: &str, released: bool) {
        if released {
            self.edits.push(Edit::Release { name: name.to_owned() });
        }
    }

    fn draw(&mut self, name: &str, value: &NifValue, fdef: Option<&FieldDef>) {
        let ui = self.ui;
        match classify_field(&self.block.type_name, name, value, fdef) {
            FieldKind::BsxFlags => self.draw_bsx_flags(name, value),
            FieldKind::BhkCollFlags => self.draw_bhk_coll_flags(name, value),
            FieldKind::Null => ui.text_disabled(format!("{name}: None")),
            FieldKind::Bytes => self.draw_bytes(name, value),
            FieldKind::Array => self.draw_array(name, value, fdef),
            FieldKind::Enum(def) => self.draw_enum(name, value, def),
            FieldKind::Bitflags(def) => self.draw_bitflags(name, value, def),
            FieldKind::Bitfield(def) => self.draw_bitfield(name, value, def),
            FieldKind::Ref => self.draw_ref(name, value),
            FieldKind::Color => self.draw_color(name, value, fdef),
            FieldKind::StringIndex => self.draw_string_index(name, value),
            FieldKind::Quaternion => self.draw_quaternion(name, value),
            FieldKind::Vector3 => self.draw_vector3(name, value),
            FieldKind::Matrix33 => self.draw_matrix33(name, value),
            FieldKind::Struct => self.draw_struct(name, value, fdef),
            FieldKind::Bool => {
                let mut b = matches!(value, NifValue::Bool(true));
                if ui.checkbox(self.field_label(name), &mut b) {
                    self.set(name, value, NifValue::Bool(b));
                }
            }
            FieldKind::Int => {
                let v = int_of(value);
                match i32::try_from(v) {
                    Ok(mut i) => {
                        if ui.input_int(self.field_label(name), &mut i) {
                            self.set(name, value, int_like(value, i64::from(i)));
                        }
                    }
                    Err(_) => ui.text(format!("{name}: {v} (0x{v:X})")),
                }
            }
            FieldKind::Float => self.draw_float(name, value),
            FieldKind::Path => {
                let mut s = text_value(value).to_owned();
                let id = self.field_label(&format!("{name}##path"));
                let browse = ui.calc_text_size("...")[0] + ui.clone_style().frame_padding()[0] * 2.0;
                ui.set_next_item_width(ui.content_region_avail()[0] - browse - ui.clone_style().item_spacing()[0]);
                if ui.input_text(id, &mut s).build() {
                    self.set(name, value, text_like(value, s));
                }
                ui.same_line();
                if ui.small_button(format!("...##{name}")) {
                    self.edits.push(Edit::Browse(name.to_owned()));
                }
            }
            FieldKind::Text => {
                let mut s = text_value(value).to_owned();
                if ui.input_text(self.field_label(name), &mut s).build() {
                    self.set(name, value, text_like(value, s));
                }
            }
            FieldKind::Other => {
                let text = format!("{value:?}");
                let text = if text.chars().count() > 120 { format!("{}...", text.chars().take(120).collect::<String>()) } else { text };
                ui.text(format!("{name}: {text}"));
            }
        }
    }

    fn slider(&self, label: impl AsRef<str>, v: &mut f32, lo: f32, hi: f32, format: &str) -> (bool, bool) {
        let changed = self.ui.slider_config(self.field_label(label.as_ref()), lo, hi).display_format(fmt(format)).build(v);
        (changed, self.ui.is_item_deactivated_after_edit())
    }

    fn draw_float(&mut self, name: &str, value: &NifValue) {
        let ui = self.ui;
        let v = num(value).unwrap_or(0.0);
        let Some((lo, hi)) = float_field_slider_bounds(name, v) else {
            ui.text(format!("{name}: {}  ({v:e})", if v > 0.0 { "FLT_MAX" } else { "-FLT_MAX" }));
            return;
        };
        let is_palette = name == PALETTE_SCALE;
        if is_palette && self.game_id.is_some_and(|g| g != "fo4") {
            ui.text_disabled(format!("{name}: {v:.3}  (FO4 only)"));
            return;
        }
        let mut f = v as f32;
        let (changed, released) = self.slider(name, &mut f, lo, hi, if is_palette { "%.3f" } else { "%.4f" });
        if changed {
            self.drag(name, value, NifValue::Float(f64::from(f)));
        }
        self.release(name, released);
    }

    fn draw_bytes(&mut self, name: &str, value: &NifValue) {
        let ui = self.ui;
        let NifValue::Bytes(bytes) = value else { return };
        let Some(_node) = ui.tree_node(format!("{name} [{} bytes]", bytes.len())) else { return };
        ui.child_window(format!("hex_{name}")).size([0.0, scaled(ui, 200.0)]).border(true).build(ui, || {
            let rows: Vec<&[u8]> = bytes.chunks(16).collect();
            let mut clipper = ListClipper::new(rows.len()).begin(ui);
            while clipper.step() {
                for i in clipper.display_range() {
                    ui.text(hex_row(i * 16, rows[i]));
                }
            }
        });
    }

    fn draw_array(&mut self, name: &str, value: &NifValue, fdef: Option<&FieldDef>) {
        let ui = self.ui;
        let NifValue::Array(items) = value else { return };
        if items.len() <= 20 {
            if let Some(_node) = ui.tree_node(format!("{name} [{}]", items.len())) {
                for (i, item) in items.iter().enumerate() {
                    self.draw(&format!("{name}[{i}]"), item, fdef);
                }
            }
            return;
        }
        if name == "Vertex Data" && matches!(items[0], NifValue::Struct(_)) {
            draw_vertex_table(ui, name, items);
            return;
        }
        let Some(_node) = ui.tree_node(format!("{name} [{} items]", items.len())) else { return };
        ui.child_window(format!("array_{name}")).size([0.0, scaled(ui, 300.0)]).border(true).build(ui, || {
            let mut clipper = ListClipper::new(items.len()).begin(ui);
            while clipper.step() {
                for i in clipper.display_range() {
                    self.draw(&format!("{name}[{i}]"), &items[i], fdef);
                }
            }
        });
    }

    fn draw_enum(&mut self, name: &str, value: &NifValue, def: &EnumTypeDef) {
        let ui = self.ui;
        let current = int_of(value);
        let preview = def.options.iter().find(|o| o.value == current).map_or_else(|| format!("Unknown ({current})"), |o| o.name.to_owned());
        if let Some(_combo) = ui.begin_combo(self.field_label(name), &preview) {
            for opt in def.options {
                let selected = opt.value == current;
                if ui.selectable_config(opt.name).selected(selected).build() && !selected {
                    self.set(name, value, int_like(value, opt.value));
                }
                if selected {
                    ui.set_item_default_focus();
                }
            }
        }
    }

    /// One checkbox per `(mask, label, description)`; returns the edited value.
    fn flag_boxes(&self, value: i64, flags: impl Iterator<Item = (i64, String, &'static str)>) -> i64 {
        let ui = self.ui;
        let mut new = value;
        for (mask, label, description) in flags {
            let mut set = value & mask != 0;
            if ui.checkbox(&label, &mut set) {
                new = if set { new | mask } else { new & !mask };
            }
            if !description.is_empty() {
                ui.same_line();
                ui.text_disabled(format!("- {description}"));
            }
        }
        new
    }

    fn draw_bitflags(&mut self, name: &str, value: &NifValue, def: &BitflagTypeDef) {
        let v = int_of(value);
        let Some(_node) = self.ui.tree_node(format!("{name}: 0x{v:X}")) else { return };
        let new = self.flag_boxes(v, def.options.iter().map(|o| (1i64 << o.value, format!("{} (bit {})##{name}_{}", o.name, o.value, o.name), "")));
        if new != v {
            self.set(name, value, int_like(value, new));
        }
    }

    fn draw_bsx_flags(&mut self, name: &str, value: &NifValue) {
        let v = int_of(value);
        let Some(_node) = self.ui.tree_node(format!("{name}: {v} (0x{v:X})")) else { return };
        let new = self.flag_boxes(
            v,
            BSX_FLAG_DEFS.iter().map(|f| (i64::from(f.mask()), format!("Bit {}: {} ({})##bsx_{}", f.bit, f.label, f.mask(), f.bit), f.description)),
        );
        if new != v {
            self.set(name, value, int_like(value, new));
        }
    }

    fn draw_bhk_coll_flags(&mut self, name: &str, value: &NifValue) {
        let v = int_of(value);
        let named: Vec<&str> = COLL_OBJ_FLAGS.iter().filter(|(bit, _)| v & bit != 0).map(|(_, n)| *n).collect();
        let summary = if named.is_empty() { format!("0x{v:02X}") } else { named.join(", ") };
        let Some(_node) = self.ui.tree_node(format!("{name}: {summary}")) else { return };
        let new = self.flag_boxes(v, COLL_OBJ_FLAGS.iter().map(|(bit, n)| (*bit, format!("{n} (0x{bit:03X})##bhk_flag_{bit}"), "")));
        if new != v {
            self.set(name, value, int_like(value, new));
        }
    }

    fn draw_bitfield(&mut self, name: &str, value: &NifValue, def: &BitfieldTypeDef) {
        let ui = self.ui;
        let v = int_of(value);
        let Some(_node) = ui.tree_node(format!("{name}: 0x{v:X}")) else { return };
        let mut new = v;
        for m in def.members {
            let max = (1i64 << m.width) - 1;
            let mask = max << m.pos;
            let extracted = (v & mask) >> m.pos;
            let put = |new: i64, member: i64| (new & !mask) | ((member << m.pos) & mask);
            if let Some(e) = SCHEMA.get_enum(m.type_name) {
                let preview = e.options.iter().find(|o| o.value == extracted).map_or("", |o| o.name);
                if let Some(_combo) = ui.begin_combo(self.field_label(&format!("{}##{name}_{}", m.name, m.name)), preview) {
                    for opt in e.options {
                        if ui.selectable_config(opt.name).selected(opt.value == extracted).build() {
                            new = put(new, opt.value);
                        }
                    }
                }
            } else if let Some(b) = SCHEMA.get_bitflag(m.type_name) {
                if let Some(_sub) = ui.tree_node(format!("{}: 0x{extracted:X}##{name}_{}", m.name, m.name)) {
                    let member = self.flag_boxes(extracted, b.options.iter().map(|o| (1i64 << o.value, format!("{}##{name}_{}_{}", o.name, m.name, o.name), "")));
                    if member != extracted {
                        new = put(new, member);
                    }
                }
            } else {
                let mut i = extracted as i32;
                if ui.input_int(self.field_label(&format!("{}##{name}_{}", m.name, m.name)), &mut i) {
                    new = put(new, i64::from(i).clamp(0, max));
                }
            }
        }
        if new != v {
            self.set(name, value, int_like(value, new));
        }
    }

    fn draw_ref(&mut self, name: &str, value: &NifValue) {
        let ui = self.ui;
        let id = ref_id(value);
        let Ok(target_id) = usize::try_from(id) else {
            ui.text_disabled(format!("{name}: None"));
            return;
        };
        if let Some(target) = self.nif.get_block(target_id) {
            let _c = ui.push_style_color(StyleColor::Text, semantic_color(ui, "accent"));
            if ui.selectable_config(format!("{name}: -> [{id}] {}", target.type_name)).build() {
                self.edits.push(Edit::Select(target_id));
            }
        } else {
            ui.text(format!("{name}: -> [{id}] (missing)"));
        }
        ui.same_line();
        if ui.small_button(format!("Go##{name}")) {
            self.edits.push(Edit::Select(target_id));
        }
        ui.same_line();
        if ui.small_button(format!("Clear##{name}")) {
            self.set(name, value, int_like(value, -1));
        }
    }

    fn draw_color(&mut self, name: &str, value: &NifValue, fdef: Option<&FieldDef>) {
        let ui = self.ui;
        let changed = if color_has_alpha(value, fdef) {
            let mut rgba = components(value, ["r", "g", "b", "a"], [1.0; 4]).map(|v| v as f32);
            ui.color_edit4(self.field_label(name), &mut rgba).then(|| with_components(value, &["r", "g", "b", "a"], &rgba.map(f64::from)))
        } else {
            let mut rgb = components(value, ["r", "g", "b"], [1.0; 3]).map(|v| v as f32);
            ui.color_edit3(self.field_label(name), &mut rgb).then(|| with_components(value, &["r", "g", "b"], &rgb.map(f64::from)))
        };
        if let Some(new) = changed {
            self.drag(name, value, new);
        }
        self.release(name, ui.is_item_deactivated_after_edit());
    }

    fn draw_vector3(&mut self, name: &str, value: &NifValue) {
        let ui = self.ui;
        let mut v = components(value, ["x", "y", "z"], [0.0; 3]).map(|c| c as f32);
        if ui.slider_config(self.field_label(name), -1000.0, 1000.0).display_format(fmt("%.3f")).build_array(&mut v) {
            self.drag(name, value, with_components(value, &["x", "y", "z"], &v.map(f64::from)));
        }
        self.release(name, ui.is_item_deactivated_after_edit());
    }

    fn draw_matrix33(&mut self, name: &str, value: &NifValue) {
        let ui = self.ui;
        let Some(_node) = ui.tree_node(format!("{name} (Matrix33)")) else { return };
        let m = matrix_rows(value);
        let (p, y, r) = matrix33_to_euler(m);
        ui.text("Euler (degrees):");
        let mut angles = [p as f32, y as f32, r as f32];
        let (mut changed, mut released) = (false, false);
        for (label, a) in ["Pitch", "Yaw", "Roll"].iter().zip(angles.iter_mut()) {
            let (c, rel) = self.slider(format!("{label}##{name}"), a, -180.0, 180.0, "%.1f");
            changed |= c;
            released |= rel;
        }
        if changed {
            let [p, y, r] = angles.map(f64::from);
            self.drag(name, value, matrix_value(value, euler_to_matrix33(p, y, r)));
        }
        if let Some(_raw) = ui.tree_node(format!("Raw Matrix##{name}")) {
            let mut rows = m.map(|row| row.map(|v| v as f32));
            let mut raw_changed = false;
            for (i, row) in rows.iter_mut().enumerate() {
                raw_changed |= ui.slider_config(self.field_label(&format!("Row {}##{name}", i + 1)), -1.0, 1.0).display_format(fmt("%.4f")).build_array(row);
                released |= ui.is_item_deactivated_after_edit();
            }
            if raw_changed {
                self.drag(name, value, matrix_value(value, rows.map(|r| r.map(f64::from))));
            }
        }
        self.release(name, released);
    }

    fn draw_quaternion(&mut self, name: &str, value: &NifValue) {
        let ui = self.ui;
        let [w, x, y, z] = components(value, ["w", "x", "y", "z"], [1.0, 0.0, 0.0, 0.0]);
        let Some(_node) = ui.tree_node(format!("{name} (Quaternion)")) else { return };
        let mut q = [w as f32, x as f32, y as f32, z as f32];
        let (mut changed, mut released) = (false, false);
        for (label, c) in ["W", "X", "Y", "Z"].iter().zip(q.iter_mut()) {
            let (ch, rel) = self.slider(format!("{label}##{name}"), c, -1.0, 1.0, "%.4f");
            changed |= ch;
            released |= rel;
        }
        if changed {
            self.drag(name, value, with_components(value, &["w", "x", "y", "z"], &q.map(f64::from)));
        }
        self.release(name, released);
        let (p, yaw, r) = quat_to_euler(w, x, y, z);
        ui.text_colored(semantic_color(ui, "muted"), format!("Euler: P={p:.1} Y={yaw:.1} R={r:.1}"));
        let len = (w * w + x * x + y * y + z * z).sqrt();
        if len > 0.0 && (len - 1.0).abs() > 0.001 {
            ui.same_line();
            if ui.small_button(format!("Normalize##{name}")) {
                self.set(name, value, with_components(value, &["w", "x", "y", "z"], &[w / len, x / len, y / len, z / len]));
            }
        }
    }

    fn draw_string_index(&mut self, name: &str, value: &NifValue) {
        let ui = self.ui;
        let strings = &self.nif.header.strings;
        let v = int_of(value);
        if strings.is_empty() {
            let mut i = v as i32;
            if ui.input_int(self.field_label(name), &mut i) {
                self.set(name, value, int_like(value, i64::from(i)));
            }
            return;
        }
        let current = usize::try_from(v).ok().filter(|&i| i < strings.len());
        let preview = current.map_or_else(|| format!("<invalid: {v}>"), |i| format!("[{i}] {}", strings[i]));
        if let Some(_combo) = ui.begin_combo(self.field_label(&format!("{name}##str_idx")), &preview) {
            for (i, s) in strings.iter().enumerate() {
                let selected = Some(i) == current;
                if ui.selectable_config(format!("[{i}] {s}")).selected(selected).build() && !selected {
                    self.set(name, value, int_like(value, i as i64));
                }
                if selected {
                    ui.set_item_default_focus();
                }
            }
        }
    }

    fn draw_struct(&mut self, name: &str, value: &NifValue, fdef: Option<&FieldDef>) {
        let NifValue::Struct(fields) = value else { return };
        let Some(_node) = self.ui.tree_node(format!("{name} ({} fields)", fields.len())) else { return };
        let nested = struct_defs(fdef);
        for (k, v) in fields {
            self.draw(&format!("{name}.{k}"), v, field_def(&nested, k));
        }
    }

    fn draw_transform_group(&mut self) {
        let (ui, block) = (self.ui, self.block);
        ui_kit::widgets::expandable_section(ui, "Transform", "", || {
            if let Some(t) = block.get_field("Translation") {
                self.draw_vector3("Translation", t);
            }
            if let Some(r) = block.get_field("Rotation").filter(|r| matches!(r, NifValue::Matrix33(_)) || is_matrix_struct(r)) {
                self.draw_matrix33("Rotation", r);
            }
            if let Some(s) = block.get_field("Scale") {
                let mut v = num(s).unwrap_or(1.0) as f32;
                let (changed, released) = self.slider("Scale", &mut v, 0.0, 10.0, "%.4f");
                if changed {
                    self.drag("Scale", s, NifValue::Float(f64::from(v)));
                }
                self.release("Scale", released);
            }
            if ui.small_button("Reset Transform") {
                self.edits.push(Edit::ResetTransform);
            }
        });
    }
}

fn hex_row(offset: usize, row: &[u8]) -> String {
    let hex: Vec<String> = row.iter().map(|b| format!("{b:02X}")).collect();
    let ascii: String = row.iter().map(|&b| if (32..127).contains(&b) { b as char } else { '.' }).collect();
    format!("{offset:08X}  {:<48}  {ascii}", hex.join(" "))
}

fn join_floats(values: impl Iterator<Item = f64>, precision: usize) -> String {
    values.map(|v| format!("{v:.precision$}")).collect::<Vec<_>>().join(" ")
}

fn vertex_cell(value: &NifValue) -> Cow<'static, str> {
    match value {
        NifValue::Struct(f) => Cow::Owned(join_floats(f.values().filter_map(num), 3)),
        NifValue::Vec3(v) | NifValue::Color3(v) => Cow::Owned(join_floats(v.iter().map(|c| f64::from(*c)), 3)),
        NifValue::Vec4(v) | NifValue::Color4(v) | NifValue::Quaternion(v) => Cow::Owned(join_floats(v.iter().map(|c| f64::from(*c)), 3)),
        NifValue::Array(items) => Cow::Owned(
            items
                .iter()
                .map(|i| match i {
                    NifValue::Float(f) => format!("{f:.2}"),
                    other => num(other).map_or_else(|| format!("{other:?}"), |n| format!("{n}")),
                })
                .collect::<Vec<_>>()
                .join(" "),
        ),
        other => Cow::Owned(num(other).map_or_else(|| format!("{other:?}"), |n| format!("{n}"))),
    }
}

fn draw_vertex_table(ui: &Ui, name: &str, items: &[NifValue]) {
    const COLUMNS: [&str; 10] =
        ["Vertex", "Normal", "UV", "Vertex Colors", "Tangent", "Bitangent X", "Bitangent Y", "Bitangent Z", "Bone Weights", "Bone Indices"];
    let cols: Vec<&str> = COLUMNS.into_iter().filter(|c| field(&items[0], c).is_some()).collect();
    let Some(_node) = ui.tree_node(format!("{name} [{} vertices]", items.len())) else { return };
    let flags = TableFlags::BORDERS | TableFlags::SCROLL_Y | TableFlags::RESIZABLE | TableFlags::ROW_BG;
    let Some(_table) = ui.begin_table_with_sizing(format!("vtx_{name}"), cols.len() + 1, flags, [0.0, scaled(ui, 300.0)], 0.0) else { return };
    ui.table_setup_column_fixed_width("#", TableColumnFlags::NONE, scaled(ui, 40.0));
    for c in &cols {
        ui.table_setup_column(*c, TableColumnFlags::NONE, None);
    }
    ui.table_setup_scroll_freeze(1, 1);
    ui.table_headers_row();
    let mut clipper = ListClipper::new(items.len()).begin(ui);
    while clipper.step() {
        for i in clipper.display_range() {
            ui.table_next_row();
            ui.table_next_column();
            ui.text(i.to_string());
            for c in &cols {
                ui.table_next_column();
                match field(&items[i], c) {
                    None => ui.text_disabled("-"),
                    Some(v) => ui.text(vertex_cell(v)),
                }
            }
        }
    }
}

/// Draws a block's fields (Translation/Rotation/Scale grouped) and returns the edits.
pub fn draw_fields(ui: &Ui, nif: &NifFile, block: &NifBlock, game_id: Option<&'static str>, skip: &[&str]) -> Vec<Edit> {
    let defs = SCHEMA.get_all_fields(&block.type_name);
    let has_transform = block.get_field("Translation").is_some() && block.get_field("Rotation").is_some();
    let value_x = ui_kit::widgets::value_column(ui);
    let mut f = Fields { ui, nif, block, game_id, edits: Vec::new(), value_x };
    let mut transform_drawn = false;
    for (name, value) in &block.fields {
        if skip.contains(&name.as_str()) {
            continue;
        }
        if has_transform && matches!(name.as_str(), "Translation" | "Rotation" | "Scale") {
            if !transform_drawn {
                transform_drawn = true;
                f.draw_transform_group();
            }
            continue;
        }
        f.draw(name, value, field_def(&defs, name));
    }
    f.edits
}

fn draw_havok_shape_properties(ui: &Ui, block: &NifBlock, shape: &HavokShapeInfo) {
    ui.text_colored(semantic_color(ui, "accent"), &shape.display_type);
    ui.separator();
    ui.text(format!("Physics System Block: [{}]", block.block_id));
    for line in havok_shape_detail_lines(shape) {
        ui.text(line);
    }
    if !shape.sub_shapes.is_empty() {
        ui.separator();
        ui.text("Contained Shapes");
        for child in &shape.sub_shapes {
            let mut geometry = Vec::new();
            geometry.extend(child.vertex_count.map(|v| format!("{v} verts")));
            geometry.extend(child.triangle_count.map(|t| format!("{t} tris")));
            let suffix = if geometry.is_empty() { String::new() } else { format!(" ({})", geometry.join(", ")) };
            ui.bullet_text(format!("[{}] {}{suffix}", child.shape_index.unwrap_or(0), child.display_type));
        }
    }
}

impl PropertiesPanel {
    pub fn draw(&mut self, ui: &Ui, ctx: &mut PanelCtx) {
        // The field surface fills the whole panel, padding included, instead of sitting inset on the window colour.
        let (pos, size) = (ui.window_pos(), ui.window_size());
        ui.get_window_draw_list().add_rect(pos, [pos[0] + size[0], pos[1] + size[1]], ui.style_color(StyleColor::ChildBg)).filled(true).build();
        let nif_id = ctx.selection.nif_id.clone().unwrap_or_else(|| ctx.registry.active_id.clone());
        let Some(block_id) = ctx.selection.block_id else {
            ui.text_disabled("No selection");
            return;
        };
        if block_id == HEADER_BLOCK_ID {
            draw_header_props(ui, ctx, &nif_id);
            return;
        }
        let Some(nif) = ctx.nif(&nif_id) else {
            ui.text_disabled(format!("No selection (nif_id={nif_id})"));
            return;
        };
        let Some(block) = usize::try_from(block_id).ok().and_then(|id| nif.get_block(id)) else {
            ui.text_colored(semantic_color(ui, "error"), "Block not found");
            return;
        };
        if let Some(vs) = ctx.selection.collision_shape.as_ref().filter(|c| c.nif_id == nif_id && c.block_id == block.block_id)
            && let Some(shape) = find_physics_system_shape(block, vs.body_id, vs.shape_index)
        {
            draw_havok_shape_properties(ui, block, &shape);
            return;
        }
        ui.text_colored(semantic_color(ui, "accent"), format!("[{}] {}", block.block_id, block.type_name));
        ui.separator();
        let attached = block.get_field("Collision Object").and_then(|v| usize::try_from(ref_id(v)).ok()).and_then(|id| nif.get_block(id));
        let (header, lines) = match (is_collision_block(&block.type_name), attached) {
            (true, _) => (None, summarize_collision_block(Some(nif), block).1),
            (false, Some(coll)) => (Some("Attached Collision:"), summarize_collision_block(Some(nif), coll).1),
            (false, None) => (None, Vec::new()),
        };
        if !lines.is_empty() {
            {
                let _c = ui.push_style_color(StyleColor::Text, semantic_color(ui, "accent"));
                if let Some(h) = header {
                    ui.text(h);
                }
                lines.iter().for_each(|l| ui.text(l));
            }
            ui.separator();
        }
        let block_id = block.block_id;
        let surface = ui.style_color(StyleColor::ChildBg);
        let flat = ui.push_style_color(StyleColor::ChildBg, [0.0; 4]);
        ui.child_window("props_scroll").size([0.0, 0.0]).build(ui, || {
            let _nested = ui.push_style_color(StyleColor::ChildBg, surface);
            self.draw_block_fields(ui, ctx, &nif_id, block_id, &[]);
        });
        drop(flat);
    }

    /// Draws and applies the editable fields of any block; other
    /// panels embed it, `skip` hides fields they draw themselves.
    pub fn draw_block_fields(&mut self, ui: &Ui, ctx: &mut PanelCtx, nif_id: &str, block_id: usize, skip: &[&str]) {
        let Some(session) = ctx.registry.get_session(nif_id) else { return };
        let Some(block) = session.nif.get_block(block_id) else { return };
        let edits = draw_fields(ui, &session.nif, block, session.game_profile.map(|p| p.id), skip);
        self.apply_edits(ctx, nif_id, block_id, edits);
    }

    pub fn apply_edits(&mut self, ctx: &mut PanelCtx, nif_id: &str, block_id: usize, edits: Vec<Edit>) {
        for edit in edits {
            match edit {
                Edit::Set { name, old, new } => ctx.set_field(nif_id, block_id, &name, old, new),
                Edit::Drag { name, old, new } => {
                    match &mut self.drag {
                        Some(d) if d.nif_id == nif_id && d.block_id == block_id && d.name == name => d.current = new.clone(),
                        _ => self.drag = Some(DragState { nif_id: nif_id.into(), block_id, name: name.clone(), old, current: new.clone() }),
                    }
                    if name == PALETTE_SCALE
                        && let Some(v) = num(&new)
                    {
                        ctx.actions.push(EditorAction::PaletteScale { nif_id: nif_id.into(), shader_block: block_id, value: v as f32 });
                    }
                    ctx.set_field_live(nif_id, block_id, &name, new);
                }
                Edit::Release { name } => self.finalize_drag(ctx, nif_id, block_id, &name),
                Edit::Select(target) => ctx.actions.push(EditorAction::Select { nif_id: nif_id.into(), block_id: target as i64 }),
                Edit::Browse(field) => ctx.actions.push(EditorAction::BrowseFieldPath { nif_id: nif_id.into(), block_id, field }),
                Edit::ResetTransform => reset_transform(ctx, nif_id, block_id),
            }
        }
    }

    /// Pushes one undo entry for a finished drag; the value is already applied.
    pub fn finalize_drag(&mut self, ctx: &mut PanelCtx, nif_id: &str, block_id: usize, name: &str) {
        let Some(d) = self.drag.take_if(|d| d.nif_id == nif_id && d.block_id == block_id && d.name == name) else { return };
        if d.old == d.current {
            return;
        }
        let palette = if name == PALETTE_SCALE { num(&d.current) } else { None };
        ctx.push_action(nif_id, Box::new(SetFieldAction::new(block_id, name, d.old, d.current)));
        // The rebuild recreates materials, so the live palette preview is re-applied after it.
        if let Some(v) = palette {
            ctx.actions.push(EditorAction::PaletteScale { nif_id: nif_id.into(), shader_block: block_id, value: v as f32 });
        }
    }
}

fn reset_transform(ctx: &mut PanelCtx, nif_id: &str, block_id: usize) {
    let Some(block) = ctx.nif(nif_id).and_then(|n| n.get_block(block_id)) else { return };
    let get = |n: &str| block.get_field(n).cloned().unwrap_or(NifValue::Null);
    let (t, r, s) = (get("Translation"), get("Rotation"), get("Scale"));
    let zero = with_components(&t, &["x", "y", "z"], &[0.0; 3]);
    let identity = matrix_value(&r, [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]);
    let children: Vec<Box<dyn NifAction>> = vec![
        Box::new(SetFieldAction::new(block_id, "Translation", t, zero)),
        Box::new(SetFieldAction::new(block_id, "Rotation", r, identity)),
        Box::new(SetFieldAction::new(block_id, "Scale", s, NifValue::Float(1.0))),
    ];
    let mut action = CompositeAction::new(children, "Reset Transform");
    let Some(nif) = ctx.nif_mut(nif_id) else { return };
    action.execute(nif);
    ctx.push_action(nif_id, Box::new(action));
}

/// File dialog filters for a path field's browse button: `(label, patterns)`.
pub fn browse_filters(field_name: &str) -> Vec<(&'static str, &'static str)> {
    let lower = field_name.to_lowercase();
    let mut out = if lower.contains("texture") {
        vec![("DDS Textures", "*.dds")]
    } else if lower.contains("behavior") || lower.contains("bsgraph") {
        vec![("HKX files", "*.hkx")]
    } else if lower.contains("material") || lower.contains("bgsm") {
        vec![("Material files", "*.bgsm *.bgem")]
    } else {
        Vec::new()
    };
    out.push(("All files", "*.*"));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::panels::test_support::Harness;

    #[test]
    fn helper_rules() {
        assert!(!looks_like_ref("Shader Property Data.SF1[0]"));
        assert!(!looks_like_ref("Shader Property Data.SF2[3]"));
        assert!(looks_like_ref("Shader Property"));
        assert!(is_path_field("BSLightingShaderProperty", "RootMaterial"));
        assert!(!is_path_field("BSEffectShaderProperty", "RootMaterial"));
        assert_eq!(float_field_slider_bounds(PALETTE_SCALE, 0.5), Some((0.0, 1.0)));
        assert_eq!(float_field_slider_bounds("X", f64::from(f32::MAX)), None);
        assert_eq!(browse_filters("Behaviour Graph File"), [("All files", "*.*")]);
        assert_eq!(browse_filters("Textures[0]")[0].1, "*.dds");
    }

    #[test]
    fn euler_round_trips_and_quaternion_matches() {
        let (p, y, r) = matrix33_to_euler(euler_to_matrix33(30.0, 40.0, 50.0));
        assert!((p - 30.0).abs() < 1e-9 && (y - 40.0).abs() < 1e-9 && (r - 50.0).abs() < 1e-9);
        assert_eq!(quat_to_euler(1.0, 0.0, 0.0, 0.0), (0.0, 0.0, 0.0));
        let h = std::f64::consts::FRAC_1_SQRT_2;
        assert!((quat_to_euler(h, 0.0, 0.0, h).1 - 90.0).abs() < 1e-9);
    }

    #[test]
    fn matrix_struct_is_column_major() {
        let rows = [[1.0, 2.0, 3.0], [4.0, 5.0, 6.0], [7.0, 8.0, 9.0]];
        let v = matrix_value(&NifValue::Null, rows);
        assert_eq!(field(&v, "m21").and_then(num), Some(2.0));
        assert_eq!(matrix_rows(&v), rows);
        assert_eq!(matrix_rows(&matrix_value(&NifValue::Matrix33([[0.0; 3]; 3]), rows)), rows);
    }

    #[test]
    fn drag_pushes_one_undo_then_rebuild_then_palette() {
        let mut nif = NifFile::new("fo4");
        let shader = nif.add_block("BSLightingShaderProperty", None);
        nif.blocks[shader].set_field(PALETTE_SCALE, NifValue::Float(0.25));
        let mut h = Harness::new(nif);
        let mut panel = PropertiesPanel::default();
        let drag = |v: f64, old: f64| Edit::Drag { name: PALETTE_SCALE.into(), old: NifValue::Float(old), new: NifValue::Float(v) };
        panel.apply_edits(&mut h.ctx(), "main", shader, vec![drag(0.5, 0.25), drag(0.75, 0.5)]);
        assert_eq!(h.undo.undo_len(), 0);
        assert_eq!(h.nif().blocks[shader].get_field(PALETTE_SCALE), Some(&NifValue::Float(0.75)));
        h.actions.clear();
        panel.apply_edits(&mut h.ctx(), "main", shader, vec![Edit::Release { name: PALETTE_SCALE.into() }]);
        assert_eq!(h.undo.undo_len(), 1);
        assert_eq!(h.actions, [EditorAction::RebuildScene, EditorAction::PaletteScale { nif_id: "main".into(), shader_block: shader, value: 0.75 }]);
        h.undo.undo(&mut h.registry);
        assert_eq!(h.nif().blocks[shader].get_field(PALETTE_SCALE), Some(&NifValue::Float(0.25)));
        panel.apply_edits(&mut h.ctx(), "main", shader, vec![Edit::Set { name: PALETTE_SCALE.into(), old: NifValue::Float(0.25), new: NifValue::Float(0.25) }]);
        assert_eq!(h.undo.undo_len(), 0);
    }

    #[test]
    fn reset_transform_is_one_undo() {
        let mut nif = NifFile::new("fo4");
        let t = NifValue::Struct([("x", 5.0), ("y", 0.0), ("z", 1.0)].into_iter().map(|(k, v)| (k.to_owned(), NifValue::Float(v))).collect());
        nif.blocks[0].set_field("Translation", t);
        nif.blocks[0].set_field("Scale", NifValue::Float(2.0));
        let mut h = Harness::new(nif);
        PropertiesPanel::default().apply_edits(&mut h.ctx(), "main", 0, vec![Edit::ResetTransform]);
        assert_eq!(h.nif().blocks[0].get_field("Scale"), Some(&NifValue::Float(1.0)));
        assert_eq!(h.nif().blocks[0].get_field("Translation").and_then(|t| field(t, "x")).and_then(num), Some(0.0));
        assert_eq!(h.undo.undo_len(), 1);
        h.undo.undo(&mut h.registry);
        assert_eq!(h.nif().blocks[0].get_field("Scale"), Some(&NifValue::Float(2.0)));
    }
}
