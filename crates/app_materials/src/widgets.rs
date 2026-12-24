//! `ui/materials/widgets.py` `draw_field`: one form row per visible field.
use serde_json::{Map, Value, json};
use toolkit_shell_modding::game_paths::{GameFileKind, to_game_relative_path};
use ui_kit::dear_app::imgui::Ui;
use ui_kit::dialogs::pick_file;
use ui_kit::widgets::{form_row_label, scaled};

use crate::registry::{FieldDef, Kind};

pub fn is_visible(field: &FieldDef, version: i32, fields: &Map<String, Value>) -> bool {
    field.gate.visible(version) && field.depends_on.is_none_or(|dep| truthy(fields.get(dep)))
}

/// Python truthiness of a JSON value.
pub fn truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64() != Some(0.0),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
    }
}

fn browse_path(attr: &str, kind: Kind) -> Option<String> {
    let (filters, file_kind): (&[(&str, &str)], _) = if kind == Kind::TexturePath {
        (
            &[("DDS Textures", "*.dds"), ("All files", "*.*")],
            GameFileKind::Texture,
        )
    } else {
        (
            &[("Material files", "*.bgsm *.bgem"), ("All files", "*.*")],
            GameFileKind::Material,
        )
    };
    let path = pick_file(&format!("Browse {attr}"), filters, "")?;
    Some(to_game_relative_path(&path.to_string_lossy(), file_kind))
}

/// Draws the field; `Some(new value)` when the user changed it.
pub fn draw_field(
    ui: &Ui,
    field: &FieldDef,
    value: Option<&Value>,
    version: i32,
    fields: &Map<String, Value>,
) -> Option<Value> {
    if !is_visible(field, version, fields) {
        return None;
    }
    form_row_label(ui, field.name);
    ui.set_next_item_width(-1.0);
    let tag = format!("##{}", field.attr);
    match field.kind {
        Kind::Bool => {
            let mut v = truthy(value);
            ui.checkbox(&tag, &mut v).then(|| json!(v))
        }
        Kind::Float => {
            let mut v = value.and_then(Value::as_f64).unwrap_or(0.0) as f32;
            ui.slider(&tag, 0.0, 1.0, &mut v)
                .then(|| json!(f64::from(v)))
        }
        Kind::Int => {
            let mut v = value.and_then(Value::as_i64).unwrap_or(0) as i32;
            ui.input_int(&tag, &mut v).then(|| json!(v))
        }
        Kind::Color3 => {
            let mut c = [1.0f32; 3];
            if let Some(Value::Array(a)) = value
                && a.len() >= 3
            {
                c = [0, 1, 2].map(|i| a[i].as_f64().unwrap_or(1.0) as f32);
            }
            ui.color_edit3(&tag, &mut c)
                .then(|| json!(c.map(f64::from)))
        }
        Kind::TexturePath | Kind::MaterialPath => {
            let mut text = value.and_then(Value::as_str).unwrap_or_default().to_owned();
            ui.set_next_item_width(-scaled(ui, 35.0));
            let mut changed = ui.input_text(&tag, &mut text).build();
            ui.same_line();
            if ui.small_button(format!("...{tag}"))
                && let Some(path) = browse_path(field.attr, field.kind)
            {
                text = path;
                changed = true;
            }
            changed.then(|| json!(text))
        }
        Kind::Str => {
            let mut text = value.and_then(Value::as_str).unwrap_or_default().to_owned();
            ui.input_text(&tag, &mut text).build().then(|| json!(text))
        }
        Kind::Dropdown => {
            let items = field.dropdown_items;
            let mut idx = value.and_then(Value::as_i64).unwrap_or(0) as usize;
            if idx >= items.len() {
                idx = 0;
            }
            ui.combo_simple_string(&tag, &mut idx, items)
                .then(|| json!(idx))
        }
    }
}
