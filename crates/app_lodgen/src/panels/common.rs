use serde_json::{Map, Value, json};
use ui_kit::dear_app::imgui::Ui;

pub const TEXTURE_FORMATS: [&str; 7] = ["Bc1", "Bc2", "Bc3", "Bc5", "Bc7", "Rgba8", "Bgr565"];

/// `settings[key]` as an object, created (or replaced when not an object) as needed.
pub fn section<'a>(settings: &'a mut Map<String, Value>, key: &str) -> &'a mut Map<String, Value> {
    let v = settings.entry(key).or_insert_with(|| json!({}));
    if !v.is_object() {
        *v = json!({});
    }
    v.as_object_mut().expect("just made an object")
}

fn as_f64(d: &Map<String, Value>, key: &str, default: f64) -> f64 {
    d.get(key).and_then(Value::as_f64).unwrap_or(default)
}

/// Python truthiness of `d.get(key, default)`.
pub fn as_bool(d: &Map<String, Value>, key: &str, default: bool) -> bool {
    match d.get(key) {
        None => default,
        Some(Value::Bool(b)) => *b,
        Some(Value::Null) => false,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|f| f != 0.0),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
    }
}

/// `_format_combo`: unknown formats show as the first entry.
pub fn format_combo(ui: &Ui, label: &str, current: &mut String) -> bool {
    let mut idx = TEXTURE_FORMATS.iter().position(|f| *f == current).unwrap_or(0);
    let changed = ui.combo_simple_string(label, &mut idx, &TEXTURE_FORMATS);
    if changed {
        *current = TEXTURE_FORMATS[idx].into();
    }
    changed
}

/// The combo's value is written back to `d[key]` every frame.
pub fn format_setting(ui: &Ui, label: &str, d: &mut Map<String, Value>, key: &str, default: &str) {
    let mut current = d.get(key).and_then(Value::as_str).unwrap_or(default).to_string();
    format_combo(ui, label, &mut current);
    d.insert(key.into(), Value::String(current));
}

pub fn slider_int_setting(ui: &Ui, label: &str, settings: &mut Map<String, Value>, key: &str, lo: i64, hi: i64) -> bool {
    slider_int_default(ui, label, settings, key, lo, hi, lo)
}

pub fn slider_int_default(ui: &Ui, label: &str, d: &mut Map<String, Value>, key: &str, lo: i64, hi: i64, default: i64) -> bool {
    let mut value = as_f64(d, key, default as f64) as i32;
    let changed = ui.slider_config(label, lo as i32, hi as i32).build(&mut value);
    if changed {
        d.insert(key.into(), json!(value));
    }
    changed
}

pub fn slider_float_setting(ui: &Ui, label: &str, settings: &mut Map<String, Value>, key: &str, lo: f64, hi: f64) -> bool {
    slider_float_default(ui, label, settings, key, lo, hi, lo)
}

pub fn slider_float_default(ui: &Ui, label: &str, d: &mut Map<String, Value>, key: &str, lo: f64, hi: f64, default: f64) -> bool {
    let mut value = as_f64(d, key, default) as f32;
    let changed = ui.slider_config(label, lo as f32, hi as f32).build(&mut value);
    if changed {
        d.insert(key.into(), json!(value));
    }
    changed
}

pub fn checkbox_setting(ui: &Ui, label: &str, d: &mut Map<String, Value>, key: &str, default: bool) {
    let mut value = as_bool(d, key, default);
    if ui.checkbox(label, &mut value) {
        d.insert(key.into(), Value::Bool(value));
    }
}

/// An int combo over fixed `values`; unknown values show as `values[fallback]`.
pub fn size_combo(ui: &Ui, label: &str, d: &mut Map<String, Value>, key: &str, values: &[i64], default: i64, fallback: usize) {
    let current = as_f64(d, key, default as f64) as i64;
    let mut idx = values.iter().position(|v| *v == current).unwrap_or(fallback);
    let labels: Vec<String> = values.iter().map(i64::to_string).collect();
    if ui.combo_simple_string(label, &mut idx, &labels) {
        d.insert(key.into(), json!(values[idx]));
    }
}
