//! Widgets edit a copy of the top-level field and report whether it changed; the caller commits.

use std::collections::HashMap;

use dear_app::imgui::{TableColumnFlags, TableFlags, Ui};
use esp_authoring_core::editor::fields::{Field, FieldKind, FieldValue, make_array_row};

use crate::record_view::RecordDocument;
use crate::state::EspEditorApp;

const ARRAY_PAGE: usize = 64;
pub const COUNTED_ARRAY_MESSAGE: &str = "This array has a separate count field. Editing existing entries is supported; resizing requires a dedicated editor.";

/// What a widget needs besides the field: the document (labels, strings, game), the array pages
/// and the errors to report once drawing is done.
pub struct WidgetCtx<'a> {
    pub doc: &'a RecordDocument,
    pub pages: &'a mut HashMap<String, usize>,
    pub errors: Vec<String>,
}

pub fn int_of(value: &FieldValue) -> i128 {
    match value {
        FieldValue::Int(v) => *v,
        FieldValue::Float(v) => *v as i128,
        _ => 0,
    }
}

/// `<null>` for 0, otherwise the FormKey in the selected document's master table.
pub fn formid_label(doc: &RecordDocument, form_id: u32) -> String {
    if form_id == 0 { "<null>".into() } else { doc.form_key(form_id) }
}

/// Arrays whose length lives in another field cannot grow or shrink here.
pub fn array_can_resize(fld: &Field) -> bool {
    let filled = |s: &Option<String>| s.as_deref().is_some_and(|s| !s.is_empty());
    let counted = fld.spec.as_ref().and_then(|s| s.array.as_ref()).is_some_and(|a| filled(&a.count_record_field) || filled(&a.count_field) || filled(&a.count_codec));
    fld.signature != "KWDA" && !counted
}

fn enum_options(fld: &Field, flags: bool) -> Vec<(i64, String)> {
    let own = if flags { &fld.flag_options } else { &fld.enum_options };
    if !own.is_empty() {
        return own.clone();
    }
    let Some(def) = &fld.enum_def else { return Vec::new() };
    let list = if def.labels.is_empty() { &def.values } else { &def.labels };
    list.iter().filter_map(|(n, label)| Some((n.as_i64()?, label.clone()))).collect()
}

/// Draws one value editor; true when `fld` changed and the record should be re-packed.
pub fn draw_value_widget(ui: &Ui, fld: &mut Field, id: &str, ctx: &mut WidgetCtx) -> bool {
    match fld.kind {
        FieldKind::Int => {
            let mut text = int_of(&fld.value).to_string();
            ui.set_next_item_width(-1.0);
            if ui.input_text(id, &mut text).chars_decimal(true).build()
                && !matches!(text.as_str(), "" | "+" | "-")
                && let Ok(v) = text.parse::<i128>()
            {
                fld.value = FieldValue::Int(v);
                return true;
            }
            false
        }
        FieldKind::Float => {
            let mut value = match fld.value {
                FieldValue::Float(v) => v,
                FieldValue::Int(v) => v as f64,
                _ => 0.0,
            };
            ui.set_next_item_width(-1.0);
            if ui.input_scalar(id, &mut value).try_display_format("%.9g").expect("constant format is valid").build() {
                fld.value = FieldValue::Float(value);
                return true;
            }
            false
        }
        FieldKind::String => {
            let mut text = match &fld.value {
                FieldValue::Text(t) => t.clone(),
                _ => String::new(),
            };
            ui.set_next_item_width(-1.0);
            if ui.input_text(id, &mut text).build() {
                fld.value = FieldValue::Text(text);
                return true;
            }
            false
        }
        FieldKind::FormId => draw_formid(ui, fld, id, ctx),
        FieldKind::LString => {
            let value = int_of(&fld.value) as u32;
            let resolved = ctx.doc.localized_values.get(&value).map_or("", String::as_str);
            ui.text(format!("#{value} = '{resolved}'"));
            false
        }
        FieldKind::Enum => draw_enum(ui, fld, id),
        FieldKind::FlagSet => {
            let current = int_of(&fld.value) as i64;
            let mut new = current;
            for (bit, name) in enum_options(fld, true) {
                let mut on = current & bit != 0;
                if ui.checkbox(format!("{name}{id}_{bit}"), &mut on) {
                    new = if on { new | bit } else { new & !bit };
                }
            }
            if new != current {
                fld.value = FieldValue::Int(new as i128);
                return true;
            }
            false
        }
        FieldKind::Empty => {
            ui.text_disabled("<empty marker>");
            false
        }
        FieldKind::Bytes => draw_bytes(ui, fld, id),
        FieldKind::Struct => draw_struct(ui, fld, id, ctx),
        FieldKind::Array => draw_array(ui, fld, id, ctx),
    }
}

fn draw_formid(ui: &Ui, fld: &mut Field, id: &str, ctx: &mut WidgetCtx) -> bool {
    let value = int_of(&fld.value) as u32;
    ui.text(format!("{value:08X}"));
    ui.same_line();
    let label = formid_label(ctx.doc, value);
    if !label.is_empty() {
        ui.text_disabled(label);
    }
    if let Some(target) = &fld.formlink_target {
        ui.same_line();
        ui.text_disabled(format!("→ {target}"));
    }
    ui.same_line();
    ui.set_next_item_width(ui_kit::widgets::scaled(ui, 120.0));
    let mut text = format!("{value:08X}");
    if ui.input_text(id, &mut text).build() && !text.is_empty() {
        match crate::master_ops::parse_hex(&text) {
            Some(parsed) => {
                fld.value = FieldValue::Int(parsed as i128);
                return true;
            }
            None => ctx.errors.push("Enter a hexadecimal file FormID, optionally prefixed with 0x".into()),
        }
    }
    false
}

fn draw_enum(ui: &Ui, fld: &mut Field, id: &str) -> bool {
    let options = enum_options(fld, false);
    let current = int_of(&fld.value) as i64;
    let mut labels: Vec<String> = options.iter().map(|(v, n)| format!("{n} ({v})")).collect();
    let known = options.iter().position(|(v, _)| *v == current);
    if known.is_none() {
        labels.insert(0, format!("<unknown {current}>"));
    }
    let mut index = known.unwrap_or(0);
    ui.set_next_item_width(-1.0);
    if ui.combo_simple_string(id, &mut index, &labels) {
        let actual = if known.is_some() { Some(index) } else { index.checked_sub(1) };
        if let Some((value, _)) = actual.and_then(|i| options.get(i)) {
            fld.value = FieldValue::Int(*value as i128);
            return true;
        }
    }
    false
}

fn draw_bytes(ui: &Ui, fld: &mut Field, id: &str) -> bool {
    let raw = if !fld.raw.is_empty() {
        fld.raw.clone()
    } else if let FieldValue::Bytes(b) = &fld.value {
        b.clone()
    } else {
        Vec::new()
    };
    let hex_str = hex::encode(&raw);
    let mut text = hex_str.clone();
    ui.set_next_item_width(-1.0);
    if ui.input_text(id, &mut text).chars_hexadecimal(true).build() {
        let cleaned = text.trim().replace(' ', "");
        if cleaned.len() == hex_str.len()
            && let Ok(bytes) = hex::decode(&cleaned)
        {
            fld.value = FieldValue::Bytes(bytes.clone());
            fld.raw = bytes;
            return true;
        }
    }
    false
}

fn draw_struct(ui: &Ui, fld: &mut Field, id: &str, ctx: &mut WidgetCtx) -> bool {
    if fld.components.is_empty() {
        return draw_struct_legacy(ui, fld, id);
    }
    let flags = TableFlags::BORDERS | TableFlags::ROW_BG;
    let Some(_table) = ui.begin_table_with_sizing(format!("struct_tbl{id}"), 2, flags, [0.0, 0.0], 0.0) else { return false };
    ui.table_setup_column_fixed_width("Member", TableColumnFlags::NONE, ui_kit::widgets::scaled(ui, 160.0));
    ui.table_setup_column("Value", TableColumnFlags::NONE, None);
    let mut changed = false;
    for (ci, comp) in fld.components.iter_mut().enumerate() {
        ui.table_next_row();
        ui.table_set_column_index(0);
        ui.text(&comp.name);
        if !comp.notes.is_empty() {
            ui.same_line();
            ui.text_disabled("(?)");
            if ui.is_item_hovered() {
                ui.set_tooltip(&comp.notes);
            }
        }
        ui.table_set_column_index(1);
        changed |= draw_value_widget(ui, comp, &format!("{id}_c{ci}"), ctx);
    }
    changed
}

/// Numeric tuple editor for structs decoded without named components.
fn draw_struct_legacy(ui: &Ui, fld: &mut Field, id: &str) -> bool {
    let Some(layout) = fld.struct_layout.clone().filter(|l| !l.is_empty()) else {
        return draw_bytes(ui, fld, id);
    };
    let FieldValue::List(values) = &fld.value else {
        ui.text_disabled(format!("<struct parse error, {} bytes>", fld.raw.len()));
        return false;
    };
    let mut new_values = values.clone();
    let mut changed = false;
    let kinds = layout.chars().filter(|c| "iIhHbBqQfd".contains(*c));
    for (ci, (kind, value)) in kinds.zip(new_values.iter_mut()).enumerate() {
        ui.text(format!("[{ci}]"));
        ui.same_line();
        ui.set_next_item_width(ui_kit::widgets::scaled(ui, 120.0));
        let comp_id = format!("{id}_c{ci}");
        if "fd".contains(kind) {
            let mut v = match value {
                FieldValue::Float(f) => *f as f32,
                FieldValue::Int(i) => *i as f32,
                _ => 0.0,
            };
            if ui.input_float(&comp_id, &mut v) {
                *value = FieldValue::Float(f64::from(v));
                changed = true;
            }
        } else {
            let mut v = int_of(value) as i64;
            if ui.input_scalar(&comp_id, &mut v).step(1).build() {
                *value = FieldValue::Int(i128::from(v));
                changed = true;
            }
        }
    }
    if changed {
        fld.value = FieldValue::List(new_values);
    }
    changed
}

fn draw_array(ui: &Ui, fld: &mut Field, id: &str, ctx: &mut WidgetCtx) -> bool {
    if fld.element_field_specs.is_empty() {
        ui.text_disabled(format!("<array, {} bytes>", fld.raw.len()));
        if fld.raw.len() <= 64 {
            ui.same_line();
            ui.text_disabled(hex::encode(&fld.raw));
        }
        return false;
    }
    let mut changed = false;
    if ui.button(format!("+ Add##{id}_add")) {
        if !array_can_resize(fld) {
            ctx.errors.push(COUNTED_ARRAY_MESSAGE.into());
        } else {
            match make_array_row(fld, &ctx.doc.game) {
                Ok(row) => {
                    fld.rows.push(row);
                    changed = true;
                }
                Err(err) => ctx.errors.push(format!("Unable to add an entry: {err}")),
            }
        }
    }
    let n_rows = fld.rows.len();
    ui.same_line();
    ui.text_disabled(format!("({n_rows} {})", if n_rows == 1 { "entry" } else { "entries" }));
    if n_rows == 0 {
        return changed;
    }
    let last_page = (n_rows - 1) / ARRAY_PAGE;
    let mut page = ctx.pages.get(id).copied().unwrap_or(0).min(last_page);
    if n_rows > ARRAY_PAGE {
        if ui.small_button(format!("Previous##{id}_prev")) {
            page = page.saturating_sub(1);
        }
        ui.same_line();
        if ui.small_button(format!("Next##{id}_next")) {
            page = (page + 1).min(last_page);
        }
        ui.same_line();
        ui.text_disabled(format!("Entries {}-{} of {n_rows}", page * ARRAY_PAGE + 1, n_rows.min((page + 1) * ARRAY_PAGE)));
    }
    ctx.pages.insert(id.to_owned(), page);
    let n_cols = fld.element_field_specs.len().max(fld.rows.first().map_or(0, Vec::len));
    if n_cols == 0 {
        return changed;
    }
    let flags = TableFlags::BORDERS | TableFlags::ROW_BG;
    let Some(table) = ui.begin_table_with_sizing(format!("arr_tbl{id}"), n_cols + 2, flags, [0.0, 0.0], 0.0) else { return changed };
    ui.table_setup_column_fixed_width("#", TableColumnFlags::NONE, ui_kit::widgets::scaled(ui, 32.0));
    for ci in 0..n_cols {
        let label = fld.element_field_specs.get(ci).map_or_else(|| format!("col{ci}"), |s| s.authoring_label.clone().filter(|l| !l.is_empty()).unwrap_or_else(|| s.name.clone()));
        ui.table_setup_column(label, TableColumnFlags::NONE, None);
    }
    ui.table_setup_column_fixed_width("", TableColumnFlags::NONE, ui_kit::widgets::scaled(ui, 160.0));
    ui.table_headers_row();
    let (mut to_swap, mut to_copy, mut to_remove) = (None, None, None);
    for ri in page * ARRAY_PAGE..n_rows.min((page + 1) * ARRAY_PAGE) {
        ui.table_next_row();
        ui.table_set_column_index(0);
        ui.text(ri.to_string());
        for (ci, comp) in fld.rows[ri].iter_mut().enumerate() {
            ui.table_set_column_index(1 + ci);
            changed |= draw_value_widget(ui, comp, &format!("{id}_r{ri}_c{ci}"), ctx);
        }
        ui.table_set_column_index(1 + n_cols);
        if ui.small_button(format!("^##{id}_up_{ri}")) && ri > 0 {
            to_swap = Some((ri, ri - 1));
        }
        ui.same_line();
        if ui.small_button(format!("v##{id}_dn_{ri}")) && ri + 1 < n_rows {
            to_swap = Some((ri, ri + 1));
        }
        ui.same_line();
        if ui.small_button(format!("copy##{id}_cp_{ri}")) {
            to_copy = Some(ri);
        }
        ui.same_line();
        if ui.small_button(format!("x##{id}_rm_{ri}")) {
            to_remove = Some(ri);
        }
    }
    drop(table);
    if let Some((a, b)) = to_swap {
        fld.rows.swap(a, b);
        return true;
    }
    if to_copy.is_some() || to_remove.is_some() {
        if !array_can_resize(fld) {
            ctx.errors.push(COUNTED_ARRAY_MESSAGE.into());
            return changed;
        }
        if let Some(ri) = to_copy {
            let row = fld.rows[ri].clone();
            fld.rows.insert(ri + 1, row);
        } else if let Some(ri) = to_remove {
            fld.rows.remove(ri);
        }
        return true;
    }
    changed
}

impl EspEditorApp {
    pub(crate) fn draw_field_widget(&mut self, ui: &Ui, idx: usize) {
        let Some(doc) = self.selection.document() else { return };
        let Some(mut fld) = doc.fields.get(idx).cloned() else { return };
        let mut ctx = WidgetCtx { doc, pages: &mut self.p.array_pages, errors: Vec::new() };
        let changed = draw_value_widget(ui, &mut fld, &format!("##fld_{idx}"), &mut ctx);
        let errors = std::mem::take(&mut ctx.errors);
        for err in errors {
            self.show_error(err);
        }
        if changed {
            self.commit_field(idx, fld);
        }
    }
}
