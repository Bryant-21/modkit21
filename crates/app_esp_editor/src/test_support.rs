//! Test fixtures: the plugin set built into a temp dir.

use std::path::{Path, PathBuf};

use esp_authoring_core::editor::SessionOptions;
use esp_authoring_core::plugin_api::{NewRecord, Plugin};
use serde_json::json;

use crate::state::EspEditorApp;

pub const NAMES: [&str; 4] = ["E1Base.esm", "E1Patch.esp", "E1Third.esp", "E1Loc.esp"];

/// A schema-less field of `kind` holding `value`.
pub fn field(signature: &str, kind: esp_authoring_core::editor::fields::FieldKind, value: esp_authoring_core::editor::fields::FieldValue) -> esp_authoring_core::editor::fields::Field {
    esp_authoring_core::editor::fields::Field {
        name: signature.into(),
        signature: signature.into(),
        kind,
        value,
        raw: Vec::new(),
        spec: None,
        enum_options: Vec::new(),
        flag_options: Vec::new(),
        notes: String::new(),
        struct_layout: None,
        enum_def: None,
        formlink_target: None,
        components: Vec::new(),
        rows: Vec::new(),
        element_field_specs: Vec::new(),
        element_layout: None,
    }
}

pub fn misc_data(value: i32) -> Vec<u8> {
    [value.to_le_bytes(), 2.5f32.to_le_bytes()].concat()
}

fn misc(value: i32) -> Vec<(String, Vec<u8>, Option<String>)> {
    vec![
        ("EDID".into(), b"B21_Fixture\0".to_vec(), None),
        ("FULL".into(), b"Fixture value\0".to_vec(), None),
        ("DATA".into(), misc_data(value), None),
        ("MODF".into(), vec![0x80], None),
        ("ZZZZ".into(), b"opaque untouched payload".to_vec(), None),
    ]
}

fn qust(eid: &str) -> Vec<(String, Vec<u8>, Option<String>)> {
    vec![("EDID".into(), format!("{eid}\0").into_bytes(), None)]
}

type Rec = (&'static str, u32, u32, Vec<(String, Vec<u8>, Option<String>)>);

pub fn build_plugin(dir: &Path, name: &str, records: Vec<Rec>, masters: &[&str], header_flags: u32) -> PathBuf {
    let mut plugin = Plugin::new(name, "fo4").unwrap();
    if header_flags != 0 {
        plugin.set_header_field("flags", &json!(header_flags)).unwrap();
    }
    for master in masters {
        plugin.add_master(master, 0).unwrap();
    }
    for (signature, form_id, flags, subrecords) in records {
        plugin.add_record(NewRecord { signature: signature.into(), form_id, flags, version_control: 0, form_version: Some(131), version2: Some(0), subrecords }).unwrap();
    }
    let path = dir.join(name);
    plugin.save(Some(&path)).unwrap();
    plugin.close();
    path
}

pub fn build_fixtures(dir: &Path) {
    build_plugin(dir, "E1Base.esm", vec![
        ("MISC", 0x800, 0, misc(1)),
        ("MISC", 0x801, 0, misc(7)),
        ("MISC", 0x802, 0x4000, misc(8)),
        ("QUST", 0x810, 0, qust("B21_Q1")),
        ("QUST", 0x811, 0, qust("B21_Q2")),
    ], &[], 1);
    build_plugin(dir, "E1Patch.esp", vec![
        ("MISC", 0x0100_0800, 0, misc(9)),
        ("MISC", 0x0100_0802, 0x4000, misc(10)),
        ("MISC", 0x0100_0803, 0, misc(3)),
        ("MISC", 0x800, 0, misc(5)),
        ("QUST", 0x810, 0x4000, qust("B21_Q1")),
        ("QUST", 0x811, 0x4000, qust("B21_Q2")),
    ], &["E1Base.esm"], 0);
    let mut third_800 = misc(9);
    third_800.push(("MODF".into(), vec![0x81], None));
    let mut q2 = qust("B21_Q2");
    q2.push(("FULL".into(), b"Quest two\0".to_vec(), None));
    build_plugin(dir, "E1Third.esp", vec![
        ("MISC", 0x0100_0800, 0, third_800),
        ("MISC", 0x0100_0801, 0x20, misc(7)[..3].to_vec()),
        ("QUST", 0x810, 0x4000, qust("B21_Q1")),
        ("QUST", 0x811, 0, q2),
    ], &["E1Base.esm", "E1Patch.esp"], 0);
    build_plugin(dir, "E1Loc.esp", vec![("MISC", 0x800, 0, vec![
        ("EDID".into(), b"B21_Loc\0".to_vec(), None),
        ("FULL".into(), 77u32.to_le_bytes().to_vec(), None),
        ("DATA".into(), misc_data(1), None),
    ])], &[], 0x80);
}

pub struct FixtureSession {
    pub dir: tempfile::TempDir,
}

impl FixtureSession {
    pub fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        build_fixtures(dir.path());
        Self { dir }
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    pub fn options(&self) -> SessionOptions {
        SessionOptions { master_search_paths: vec![self.dir.path().to_path_buf()], ..SessionOptions::default() }
    }

    pub fn app(&self) -> EspEditorApp {
        let mut app = EspEditorApp::new(self.options());
        {
            let mut session = app.session().write().unwrap();
            for name in NAMES {
                session.load(&self.path(name), Some("fo4"), None).unwrap();
            }
        }
        app.refresh_plugins();
        for handle in app.plugins().iter().map(|p| p.handle).collect::<Vec<_>>() {
            app.absorb_warmup(crate::loading::warmup(handle));
        }
        app
    }

    pub fn handle(&self, app: &EspEditorApp, name: &str) -> u64 {
        app.plugins().iter().find(|p| p.plugin_name == name).unwrap().handle
    }
}

#[cfg(test)]
pub fn wait_idle(app: &mut EspEditorApp) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while app.is_busy() {
        assert!(std::time::Instant::now() < deadline, "busy job did not finish");
        std::thread::sleep(std::time::Duration::from_millis(2));
        app.poll();
    }
}
