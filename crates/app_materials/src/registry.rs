//! The field tables are the shared `materials_native::field_registry`; `defaults` is the UI document's seed.
use serde_json::{Value, json};

pub use materials_native::field_registry::{
    EFFECT_FIELDS, FieldDef, GENERAL_FIELDS, Gate, Kind, MATERIAL_FIELDS,
};

/// `_build_defaults`: every registry field at its kind default (first occurrence fixes the key order), the
/// two non-UI blend modes, then the overrides.
pub fn defaults() -> serde_json::Map<String, Value> {
    let mut map = serde_json::Map::new();
    for field in GENERAL_FIELDS
        .iter()
        .chain(MATERIAL_FIELDS)
        .chain(EFFECT_FIELDS)
    {
        map.insert(field.attr.into(), field.kind.default_value());
    }
    map.insert("alpha_blend_mode1".into(), json!(0));
    map.insert("alpha_blend_mode2".into(), json!(0));
    for (key, value) in [
        ("u_scale", json!(1.0)),
        ("v_scale", json!(1.0)),
        ("alpha", json!(1.0)),
        ("alpha_test_ref", json!(128)),
        ("zbuffer_write", json!(true)),
        ("zbuffer_test", json!(true)),
        ("SpecularMult", json!(1.0)),
        ("FresnelPower", json!(5.0)),
        ("ReceiveShadows", json!(true)),
        ("CastShadows", json!(true)),
        ("GrayscaleToPaletteScale", json!(1.0)),
    ] {
        map.insert(key.into(), value);
    }
    map
}

#[cfg(test)]
mod tests {
    use super::*;
    use materials_native::field_registry::field_by_attr;

    #[test]
    fn every_ui_field_maps_to_a_shared_registry_entry() {
        for field in GENERAL_FIELDS
            .iter()
            .chain(MATERIAL_FIELDS)
            .chain(EFFECT_FIELDS)
        {
            let shared = field_by_attr(field.attr)
                .unwrap_or_else(|| panic!("{} missing from shared registry", field.attr));
            assert_eq!(shared.kind, field.kind, "{}", field.attr);
        }
    }
}
