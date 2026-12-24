use std::collections::HashMap;

use esp_authoring_core::editor::fields::{Field, FieldKind, FieldValue};
use esp_authoring_core::schema_meta::FieldSpec;

use crate::field_widgets::{WidgetCtx, draw_value_widget};
use crate::test_support::field;

fn every_kind() -> anyhow::Result<Vec<Field>> {
    let mut enum_field = field("ENUM", FieldKind::Enum, FieldValue::Int(2));
    enum_field.enum_options = vec![(1, "One".into()), (2, "Two".into())];
    let mut flags = field("FLAG", FieldKind::FlagSet, FieldValue::Int(5));
    flags.flag_options = vec![(1, "Persistent".into()), (2, "Disabled".into()), (4, "Ignored".into())];
    let mut formid = field("FMID", FieldKind::FormId, FieldValue::Int(0x800));
    formid.formlink_target = Some("MISC".into());
    let mut bytes = field("BYTE", FieldKind::Bytes, FieldValue::Bytes(vec![0xDE, 0xAD, 0xBE, 0xEF]));
    bytes.raw = vec![0xDE, 0xAD, 0xBE, 0xEF];
    let mut strukt = field("STRC", FieldKind::Struct, FieldValue::None);
    strukt.components = vec![field("Value", FieldKind::Int, FieldValue::Int(5)), field("Weight", FieldKind::Float, FieldValue::Float(2.5))];
    let mut legacy = field("LGCY", FieldKind::Struct, FieldValue::List(vec![FieldValue::Int(1), FieldValue::Float(0.5)]));
    legacy.struct_layout = Some("<if".into());
    let spec: FieldSpec = serde_json::from_value(serde_json::json!({"name": "Keyword", "kind": "formid"}))?;
    let mut array = field("ARRY", FieldKind::Array, FieldValue::None);
    array.element_field_specs = vec![spec];
    array.rows = vec![vec![field("Keyword", FieldKind::FormId, FieldValue::Int(0x800))], vec![field("Keyword", FieldKind::FormId, FieldValue::Int(0))]];
    Ok(vec![
        field("INTV", FieldKind::Int, FieldValue::Int(-7)),
        field("FLTV", FieldKind::Float, FieldValue::Float(1.25)),
        field("EDID", FieldKind::String, FieldValue::Text("B21_Fixture".into())),
        formid,
        field("FULL", FieldKind::LString, FieldValue::Int(77)),
        enum_field,
        flags,
        field("EMPT", FieldKind::Empty, FieldValue::None),
        bytes,
        strukt,
        legacy,
        array,
    ])
}

pub fn run(screenshot: Option<&std::path::Path>) -> anyhow::Result<()> {
    let (_fx, app) = super::selected_app("E1Patch.esp", 0x800, "MISC")?;
    let doc = app.selection.document().cloned().ok_or_else(|| anyhow::anyhow!("record loaded"))?;
    let mut fields = every_kind()?;
    let mut pages = HashMap::new();
    super::render(screenshot, (900, 1150), |ui| {
        let mut ctx = WidgetCtx { doc: &doc, pages: &mut pages, errors: Vec::new() };
        for (i, fld) in fields.iter_mut().enumerate() {
            ui.text_disabled(format!("{} | {}", fld.signature, fld.kind.as_str()));
            draw_value_widget(ui, fld, &format!("##fx_{i}"), &mut ctx);
        }
    })
}
