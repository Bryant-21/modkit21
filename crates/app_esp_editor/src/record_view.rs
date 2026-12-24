//! Small, file-relative record snapshots for the editor, never a plugin dump.

use std::collections::HashMap;

use esp_authoring_core::editor::fields::{Field, FieldKind, FieldValue, cp1252_decode, cp1252_encode, decode_record, layout_size, numeric_kind, pack};
use esp_authoring_core::plugin_api::RecordSummary;
use esp_authoring_core::plugin_runtime as rt;
use esp_authoring_core::schema_meta::get_schema;
use esp_authoring_core::{RecordView, SubrecordView};

use crate::navigation::PluginInfo;

pub type Subrecord = (String, Vec<u8>, Option<String>);

#[derive(Debug, Clone, PartialEq)]
pub struct RecordDocument {
    pub handle: u64,
    pub plugin_name: String,
    pub game: String,
    pub summary: RecordSummary,
    pub subrecords: Vec<Subrecord>,
    pub fields: Vec<Field>,
    pub masters: Vec<String>,
    pub flags: u32,
    pub edit_errors: Vec<String>,
    pub localized_values: HashMap<u32, String>,
    pub is_localized: bool,
    pub plugin_flags: u32,
}

impl RecordDocument {
    pub fn new(handle: u64, plugin_name: &str, game: &str, summary: RecordSummary, masters: Vec<String>) -> Self {
        Self {
            handle,
            plugin_name: plugin_name.into(),
            game: game.into(),
            summary,
            subrecords: Vec::new(),
            fields: Vec::new(),
            masters,
            flags: 0,
            edit_errors: Vec::new(),
            localized_values: HashMap::new(),
            is_localized: false,
            plugin_flags: 0,
        }
    }

    pub fn is_partial(&self) -> bool {
        let Ok(schema) = get_schema(&self.game) else { return false };
        let Some(flags) = schema.record(&self.summary.signature).and_then(|r| r.record_flags.as_ref()) else { return false };
        flags.bits.iter().any(|bit| bit.name.to_lowercase() == "partial form" && bit.bit < 32 && self.flags & (1 << bit.bit) != 0)
    }

    pub fn form_key(&self, value: u32) -> String {
        if value == 0 {
            return "<null>".into();
        }
        let index = (value >> 24) as usize;
        let origin = if index == self.masters.len() || index == 255 {
            &self.plugin_name
        } else if let Some(master) = self.masters.get(index) {
            master
        } else {
            return format!("<unresolved {value:08X}>");
        };
        format!("{:06X}:{}", value & 0xFF_FFFF, origin.to_lowercase())
    }
}

pub fn load_document(plugin: &PluginInfo, summary: &RecordSummary) -> Result<RecordDocument, String> {
    let handle = plugin.handle;
    let payload = rt::plugin_handle_record_subrecords_no_py(handle, summary.form_id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("Record {:08X} is no longer available", summary.form_id))?;
    let (_, _, _, _, header, _, _) = rt::plugin_handle_get_meta_native(handle, false).map_err(|e| e.to_string())?;
    let (_, _, _, _, _, masters, _, _, header_flags, ..) = header;
    let is_localized = header_flags & 0x80 != 0;
    let view = RecordView {
        signature: summary.signature.clone(),
        form_id: Some(summary.form_id),
        raw_form_id: Some(summary.form_id),
        form_version: None,
        editor_id: summary.editor_id.clone(),
        subrecords: payload.iter().map(|(sig, data, _)| SubrecordView { signature: sig.clone(), data: data.clone() }).collect(),
        children: None,
    };
    let fields = decode_record(&view, &plugin.game, is_localized).map_err(|e| e.to_string())?;
    let mut doc = RecordDocument::new(handle, &plugin.plugin_name, &plugin.game, summary.clone(), masters);
    doc.flags = rt::plugin_handle_record_flags_native(handle, summary.form_id).map_err(|e| e.to_string())?.unwrap_or(0);
    doc.is_localized = is_localized;
    doc.plugin_flags = header_flags;
    doc.edit_errors = fields.iter().map(|f| edit_reason(f, is_localized)).collect();
    for fld in fields.iter().filter(|f| f.kind == FieldKind::LString) {
        let id = int_or_zero(&fld.value) as u32;
        let text = rt::plugin_handle_resolve_string_native(handle, id, None).map_err(|e| e.to_string())?.unwrap_or_default();
        doc.localized_values.insert(id, text);
    }
    doc.subrecords = payload;
    doc.fields = fields;
    Ok(doc)
}

/// Every loaded version of the selected record, in load order, matched by origin file and object ID.
pub fn load_comparison(plugins: &[PluginInfo], selected_plugin: &PluginInfo, summary: &RecordSummary) -> Result<Vec<RecordDocument>, String> {
    let selected = load_document(selected_plugin, summary)?;
    let key = selected.form_key(summary.form_id);
    let Some((_, origin)) = key.split_once(':') else { return Ok(vec![selected]) };
    let origin = origin.to_owned();
    let mut ordered: Vec<&PluginInfo> = plugins.iter().collect();
    ordered.sort_by_key(|p| p.load_order_index);
    let mut documents = Vec::new();
    let mut selected = Some(selected);
    for plugin in ordered {
        if plugin.game != selected_plugin.game {
            continue;
        }
        if plugin.handle == selected_plugin.handle {
            documents.extend(selected.take());
            continue;
        }
        let mut names = rt::plugin_handle_master_names_no_py(plugin.handle)?;
        names.push(plugin.plugin_name.clone());
        let Some(index) = names.iter().position(|n| n.to_lowercase() == origin) else { continue };
        let local_id = ((index as u32) << 24) | (summary.form_id & 0xFF_FFFF);
        let other = rt::plugin_handle_record_summary_no_py(plugin.handle, local_id).map_err(|e| e.to_string())?;
        if let Some((form_id, signature, editor_id)) = other
            && signature == summary.signature
            && form_id == local_id
        {
            documents.push(load_document(plugin, &RecordSummary { form_id, signature, editor_id })?);
        }
    }
    Ok(documents)
}

/// Python `int(value)`: `None`, text and bytes are `TypeError`.
fn int_value(value: &FieldValue) -> Result<i128, String> {
    match value {
        FieldValue::Int(v) => Ok(*v),
        FieldValue::Float(v) if v.is_finite() => Ok(v.trunc() as i128),
        FieldValue::Float(_) => Err("cannot convert float NaN or infinity to integer".into()),
        _ => Err("int() argument must be a number".into()),
    }
}

fn int_or_zero(value: &FieldValue) -> i128 {
    int_value(value).unwrap_or(0)
}

fn float_value(value: &FieldValue) -> Result<f64, String> {
    match value {
        FieldValue::Int(v) => Ok(*v as f64),
        FieldValue::Float(v) => Ok(*v),
        _ => Err("float() argument must be a number".into()),
    }
}

fn pack_strict(fmt: &str, values: &[FieldValue]) -> Result<Vec<u8>, String> {
    // Python raises OverflowError when a finite double rounds to an infinite float32.
    let too_big_for_f32 = |v: &FieldValue| matches!(v, FieldValue::Float(f) if f.is_finite() && (*f as f32).is_infinite());
    if fmt.contains('f') && values.iter().any(too_big_for_f32) {
        return Err("float too large to pack with f format".into());
    }
    pack(fmt, values).ok_or_else(|| format!("struct.error: cannot pack {values:?} with {fmt}"))
}

fn has_non_finite<'a>(mut values: impl Iterator<Item = &'a FieldValue>) -> bool {
    values.any(|v| matches!(v, FieldValue::Float(f) if !f.is_finite()))
}

fn tail(raw: &[u8], from: usize) -> &[u8] {
    raw.get(from..).unwrap_or(&[])
}

/// Strict encoding: preserve opaque tails, reject overflow and lossy text. Unlike the permissive
/// inspection codecs, this never keeps old bytes on invalid input, truncates text, or skips a row.
pub fn encode_edit(fld: &Field) -> Result<Vec<u8>, String> {
    let codec = fld.spec.as_ref().and_then(|s| s.codec.as_deref()).unwrap_or("").to_lowercase();
    match fld.kind {
        FieldKind::Int | FieldKind::Enum | FieldKind::FlagSet | FieldKind::FormId => {
            let fmt = format!("<{}", numeric_kind(&codec).map_or('I', |(_, ch)| ch));
            let size = layout_size(&fmt).unwrap_or(4);
            let value = int_value(&fld.value)?;
            let item = if fmt.ends_with(['f', 'd']) { FieldValue::Float(value as f64) } else { FieldValue::Int(value) };
            let mut out = pack_strict(&fmt, &[item])?;
            out.extend_from_slice(tail(&fld.raw, size));
            Ok(out)
        }
        FieldKind::Float => {
            let value = float_value(&fld.value)?;
            if !value.is_finite() {
                return Err("Enter a finite number".into());
            }
            let fmt = if matches!(codec.as_str(), "float64" | "f64") { "<d" } else { "<f" };
            let mut out = pack_strict(fmt, &[FieldValue::Float(value)])?;
            out.extend_from_slice(tail(&fld.raw, if fmt == "<d" { 8 } else { 4 }));
            Ok(out)
        }
        FieldKind::String => {
            let FieldValue::Text(text) = &fld.value else { return Err("Text value expected".into()) };
            if text.contains('\0') {
                return Err("Text cannot contain a null character".into());
            }
            let data = cp1252_encode(text);
            if cp1252_decode(&data) != *text {
                return Err("'charmap' codec can't encode the text".into());
            }
            if codec == "lenstring16" {
                let mut out = (data.len() as u16).to_le_bytes().to_vec();
                out.extend(data);
                return Ok(out);
            }
            if let Some(width) = codec.strip_prefix("fixed_string:") {
                let width: usize = width.parse().map_err(|_| format!("invalid width in {codec}"))?;
                if data.len() > width {
                    return Err(format!("Text must fit in {width} bytes"));
                }
                let mut out = data;
                out.resize(width, 0);
                out.extend_from_slice(tail(&fld.raw, width));
                return Ok(out);
            }
            let mut out = data;
            out.push(0);
            Ok(out)
        }
        FieldKind::Struct => {
            let values: Vec<FieldValue> = if fld.components.is_empty() {
                match &fld.value {
                    FieldValue::List(items) => items.clone(),
                    _ => return Err("struct value is not a sequence".into()),
                }
            } else {
                fld.components.iter().map(|c| c.value.clone()).collect()
            };
            if has_non_finite(values.iter()) {
                return Err("Enter finite numbers".into());
            }
            let layout = fld.struct_layout.as_deref().ok_or("struct layout is missing")?;
            let mut packed = pack_strict(layout, &values)?;
            let len = packed.len();
            packed.extend_from_slice(tail(&fld.raw, len));
            Ok(packed)
        }
        FieldKind::Array => {
            let layout = fld.element_layout.as_deref().filter(|l| !l.is_empty()).ok_or("This array has no supported element layout")?;
            let size = layout_size(layout).filter(|s| *s > 0).ok_or("struct.error: bad element layout")?;
            if fld.raw.len() % size != 0 {
                return Err("Array contains an opaque prefix or incomplete element".into());
            }
            if has_non_finite(fld.rows.iter().flatten().map(|c| &c.value)) {
                return Err("Enter finite numbers".into());
            }
            let mut out = Vec::new();
            for row in &fld.rows {
                let values: Vec<FieldValue> = row.iter().map(|c| c.value.clone()).collect();
                out.extend(pack_strict(layout, &values)?);
            }
            Ok(out)
        }
        FieldKind::Bytes => match &fld.value {
            FieldValue::Bytes(b) => Ok(b.clone()),
            _ => Err("bytes value expected".into()),
        },
        FieldKind::Empty => Ok(Vec::new()),
        FieldKind::LString => Err("This field requires a dedicated editor".into()),
    }
}

/// Gate ambiguous layouts rather than enable a misleading generic editor. Empty means editable.
pub fn edit_reason(fld: &Field, is_localized: bool) -> String {
    let spec = fld.spec.as_ref();
    if fld.kind == FieldKind::LString || (is_localized && spec.is_some_and(|s| s.localized)) {
        return "Localized string ID; edit the string table with a dedicated editor.".into();
    }
    let filled = |s: &Option<String>| s.as_deref().is_some_and(|s| !s.is_empty());
    if let Some(spec) = spec {
        if filled(&spec.union_selector) || !spec.union_variants.is_empty() || !spec.presence_conditions.is_empty() {
            return "Conditional layout; shown as read only to preserve its payload.".into();
        }
        let members = spec.fields.as_deref().unwrap_or(&[]);
        if members.iter().any(|fs| {
            !fs.nested_fields.is_empty() || filled(&fs.union_selector) || !fs.union_variants.is_empty() || !fs.presence_conditions.is_empty() || fs.array.is_some()
        }) {
            return "Nested variable layout; requires a dedicated editor.".into();
        }
        if fld.kind == FieldKind::Struct && members.len() > fld.components.len() {
            return "Schema includes variable members; requires a dedicated editor.".into();
        }
        if spec.array.as_ref().is_some_and(|a| filled(&a.count_codec) || filled(&a.count_field)) {
            return "Counted layout; requires a dedicated array editor.".into();
        }
    }
    match encode_edit(fld) {
        Ok(bytes) if bytes != fld.raw => "Schema does not fully describe these bytes; shown as read only.".into(),
        Ok(_) => String::new(),
        Err(_) => "Unsupported layout; shown as read only.".into(),
    }
}

/// xEdit's GetWinningOverride skips partial forms. A deleted full record still wins; deletion is
/// not permission to fall back to an earlier payload. Panics on an empty list.
pub fn winning_document(documents: &[RecordDocument]) -> &RecordDocument {
    documents.iter().rev().find(|d| !d.is_partial()).unwrap_or(&documents[0])
}

/// Python `repr(float)`.
pub fn py_float(v: f64) -> String {
    if v.is_nan() {
        return "nan".into();
    }
    if v.is_infinite() {
        return if v > 0.0 { "inf".into() } else { "-inf".into() };
    }
    let text = format!("{v:?}");
    match text.split_once('e') {
        Some((mantissa, exp)) => {
            let (sign, digits) = exp.strip_prefix('-').map_or(("+", exp), |d| ("-", d));
            format!("{mantissa}e{sign}{digits:0>2}")
        }
        None => text,
    }
}

/// Python `str(value)`.
pub fn py_str(value: &FieldValue) -> String {
    match value {
        FieldValue::None => "None".into(),
        FieldValue::Int(v) => v.to_string(),
        FieldValue::Float(v) => py_float(*v),
        FieldValue::Text(t) => t.clone(),
        FieldValue::Bytes(b) => format!("b'{}'", b.iter().map(|c| std::ascii::escape_default(*c).to_string()).collect::<String>()),
        FieldValue::List(items) => format!("[{}]", items.iter().map(py_repr).collect::<Vec<_>>().join(", ")),
        FieldValue::Rows(rows) => format!("{} rows", rows.len()),
    }
}

fn py_repr(value: &FieldValue) -> String {
    match value {
        FieldValue::Text(t) => format!("'{t}'"),
        other => py_str(other),
    }
}

pub fn field_text(fld: &Field, document: &RecordDocument) -> String {
    match fld.kind {
        FieldKind::FormId => return document.form_key(int_or_zero(&fld.value) as u32),
        FieldKind::LString => {
            let value = int_or_zero(&fld.value) as u32;
            return match document.localized_values.get(&value) {
                Some(text) if !text.is_empty() => text.clone(),
                _ => format!("<unresolved string #{value}>"),
            };
        }
        FieldKind::Enum | FieldKind::FlagSet => {
            let options = if fld.enum_options.is_empty() { &fld.flag_options } else { &fld.enum_options };
            let current = int_or_zero(&fld.value) as i64;
            if fld.kind == FieldKind::Enum {
                let label = options.iter().find(|(v, _)| *v == current).map_or("Unknown", |(_, l)| l.as_str());
                return format!("{label} ({current})");
            }
            let labels: Vec<&str> = options.iter().filter(|(bit, _)| *bit != 0 && current & bit == *bit).map(|(_, l)| l.as_str()).collect();
            let joined = if labels.is_empty() { "None".to_owned() } else { labels.join(", ") };
            return format!("{joined} (0x{current:X})");
        }
        _ => {}
    }
    if !fld.components.is_empty() {
        return fld.components.iter().map(|c| format!("{}: {}", c.name, field_text(c, document))).collect::<Vec<_>>().join("; ");
    }
    match fld.kind {
        FieldKind::Array => format!("{} entries", fld.rows.len()),
        FieldKind::Bytes => {
            let head = hex::encode(&fld.raw[..fld.raw.len().min(32)]);
            if fld.raw.len() > 32 { format!("{head}... ({} bytes)", fld.raw.len()) } else { head }
        }
        _ => py_str(&fld.value),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum KeyPart {
    Sig(String),
    Index(usize),
}

pub type RowKey = Vec<KeyPart>;

/// One aligned comparison row: key, label and one value per document (`None` = absent there).
pub type ComparisonRow = (RowKey, String, Vec<Option<String>>);

/// Align repeated subrecords and named members without merging occurrences.
pub fn comparison_rows(documents: &[RecordDocument]) -> Vec<ComparisonRow> {
    let mut labels: Vec<(RowKey, String)> = Vec::new();
    let mut seen: HashMap<RowKey, ()> = HashMap::new();
    let mut label = |labels: &mut Vec<(RowKey, String)>, key: &RowKey, text: String| {
        if seen.insert(key.clone(), ()).is_none() {
            labels.push((key.clone(), text));
        }
    };
    let mut columns: Vec<HashMap<RowKey, String>> = Vec::new();
    for doc in documents {
        let header = vec![KeyPart::Sig("header".into())];
        let mut values = HashMap::from([(header.clone(), format!("0x{:08X}", doc.flags))]);
        label(&mut labels, &header, "Record flags".into());
        let mut occurrences: HashMap<&str, usize> = HashMap::new();
        for fld in &doc.fields {
            let occurrence = *occurrences.entry(&fld.signature).and_modify(|n| *n += 1).or_insert(1) - 1;
            let key = vec![KeyPart::Sig(fld.signature.clone()), KeyPart::Index(occurrence)];
            let suffix = if occurrence > 0 { format!(" [{}]", occurrence + 1) } else { String::new() };
            values.insert(key.clone(), field_text(fld, doc));
            label(&mut labels, &key, format!("{} ({}){suffix}", fld.name, fld.signature));
            // Members get their own rows so a summary like "2 entries" cannot hide differing values.
            if !fld.rows.is_empty() {
                for (ri, row) in fld.rows.iter().enumerate() {
                    for (ci, comp) in row.iter().enumerate() {
                        let member = [key.clone(), vec![KeyPart::Index(ri), KeyPart::Index(ci)]].concat();
                        label(&mut labels, &member, format!("  [{ri}] {}", comp.name));
                        values.insert(member, field_text(comp, doc));
                    }
                }
            } else {
                for (ci, comp) in fld.components.iter().enumerate() {
                    let member = [key.clone(), vec![KeyPart::Index(ci)]].concat();
                    label(&mut labels, &member, format!("  {}", comp.name));
                    values.insert(member, field_text(comp, doc));
                }
            }
            if fld.kind == FieldKind::Bytes {
                values.insert(key, hex::encode(&fld.raw));
            }
        }
        columns.push(values);
    }
    labels.into_iter().map(|(key, text)| {
        let row = columns.iter().map(|c| c.get(&key).cloned()).collect();
        (key, text, row)
    }).collect()
}

#[cfg(test)]
mod tests;
