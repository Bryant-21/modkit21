mod support;

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use app_swf_editor::document::{JobOutcome, Mode, RevisionJob, SwfEditingDocument};
use app_swf_editor::movie::{Movie, MovieTag};
use serde_json::{Value, json};
use support::{SOURCE, artwork_scene, compiled, replacement};
use swf_native::parser::parse_swf;
use swf_native::project::{build_document, load_project_file};
use swf_native::tags::DefineShapeTag;
use swf_native::writer::write_swf;

fn artwork() -> SwfEditingDocument {
    let mut doc = SwfEditingDocument::default();
    doc.scene = artwork_scene();
    doc
}

fn wait<T: Send + 'static>(jobs: &mut RevisionJob<T>, doc: &SwfEditingDocument) -> JobOutcome<T> {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(out) = jobs.poll(doc) {
            return out;
        }
        assert!(Instant::now() < deadline, "job timed out");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn visual_project_is_roundtrip_and_cli_packable() {
    let dir = tempfile::tempdir().unwrap();
    let mut doc = artwork();
    doc.scene.layers[0].keyframes[0].duration = 4;
    doc.scene.insert_keyframe(2, false).unwrap();
    doc.scene.layers[0].keyframes[1].display_list[0].transform.x = 150.0;
    doc.scene.layers[0].keyframes[1].label = "end".into();
    doc.scene.background.r = 12;
    let path = dir.path().join("art.swfproj");
    doc.save(&path).unwrap();
    let reopened = SwfEditingDocument::open(&path).unwrap();
    assert_eq!(reopened.mode, Mode::Visual);
    assert_eq!(reopened.scene.to_project().unwrap(), doc.scene.to_project().unwrap());
    assert!(!reopened.dirty());
    let packed = write_swf(&load_project_file(&path).unwrap(), None).unwrap();
    assert_eq!(packed, reopened.build(None).unwrap());
}

#[test]
fn export_writes_and_reopen_then_save_does_not_revert_art() {
    let dir = tempfile::tempdir().unwrap();
    let original = dir.path().join("original.swf");
    std::fs::write(&original, artwork().build(None).unwrap()).unwrap();
    let mut doc = SwfEditingDocument::open(&original).unwrap();
    assert_eq!(doc.mode, Mode::Visual);
    assert_eq!(doc.build(None).unwrap(), std::fs::read(&original).unwrap());
    doc.scene.layers[0].keyframes[0].display_list[0].transform.x = 333.0;
    doc.save(&dir.path().join("edited.swfproj")).unwrap();
    let out = dir.path().join("edited.swf");
    doc.export(&out).unwrap();
    let parsed = parse_swf(&std::fs::read(&out).unwrap()).unwrap();
    assert_eq!(parsed.main_timeline.display_list_at(0)[&1].matrix.translate_x, 6660);
    assert!(doc.export(&original).unwrap_err().contains("preserve"));
}

#[test]
fn as3_buffers_save_compile_and_diagnostics_preserve_external_source() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("Fixture.as"), SOURCE).unwrap();
    let path = dir.path().join("source.swfproj");
    std::fs::write(&path, json!({"scripts": ["Fixture.as"], "exports": [{"character": 0, "class": "B21_Fixture"}]}).to_string())
        .unwrap();
    let mut doc = SwfEditingDocument::open(&path).unwrap();
    assert_eq!(doc.mode, Mode::Source);
    doc.sources.insert("Fixture.as".into(), replacement());
    assert!(doc.dirty());
    doc.save(&dir.path().join("saved.swfproj")).unwrap();
    let mut reopened = SwfEditingDocument::open(&dir.path().join("saved.swfproj")).unwrap();
    let report = swf_native::abc_disassemble(&reopened.build(None).unwrap(), "B21_Fixture", Some("value")).unwrap();
    assert!(report.contains("42"));
    assert_eq!(std::fs::read_to_string(dir.path().join("Fixture.as")).unwrap(), SOURCE);
    reopened.sources.insert("Fixture.as".into(), "package { public class }".into());
    assert!(reopened.build(None).is_err());
    reopened.save(&dir.path().join("invalid-source.swfproj")).unwrap();
    let again = SwfEditingDocument::open(&dir.path().join("invalid-source.swfproj")).unwrap();
    assert!(again.sources["Fixture.as"].contains("public class }"));
}

#[test]
fn invalid_manifest_can_be_saved_reopened_and_repaired() {
    let dir = tempfile::tempdir().unwrap();
    let mut doc = SwfEditingDocument::menu();
    doc.manifest_buffer = "{\"scripts\":".into();
    doc.save(&dir.path().join("broken.swfproj")).unwrap();
    let mut reopened = SwfEditingDocument::open(&dir.path().join("broken.swfproj")).unwrap();
    assert_eq!(reopened.manifest_buffer, "{\"scripts\":");
    assert!(reopened.build(None).is_err());
    reopened.manifest_buffer = Value::Object(reopened.manifest.clone()).to_string();
    let names = swf_native::abc_class_names(&reopened.build(None).unwrap()).unwrap();
    assert!(names.iter().any(|n| n.contains("DocumentMenu")));
}

#[test]
fn binary_noop_and_class_edit_preserve_opaque_tags_and_original() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("menu.swf");
    let original = compiled();
    std::fs::write(&path, &original).unwrap();
    let mut doc = SwfEditingDocument::open(&path).unwrap();
    assert_eq!(doc.mode, Mode::Binary);
    assert_eq!(doc.build(None).unwrap(), original);
    let keep = |data: &[u8]| {
        Movie::new(data).unwrap().tags.into_iter().filter(|t| t.code != 72 && t.code != 82).map(|t| t.encoded).collect::<Vec<_>>()
    };
    let before = keep(&original);
    let targets = BTreeMap::from([("B21_Fixture".to_string(), replacement())]);
    doc.apply_sources(&targets, false, &[]).unwrap();
    assert_eq!(before, keep(doc.movie.as_ref().unwrap()));
    assert!(doc.inspect_class("B21_Fixture", "disassembly", Some("value")).unwrap().contains("42"));
    doc.save(&dir.path().join("session.swfproj")).unwrap();
    let reopened = SwfEditingDocument::open(&dir.path().join("session.swfproj")).unwrap();
    assert_eq!(&reopened.build(None).unwrap(), doc.movie.as_ref().unwrap());
    assert_eq!((reopened.scene.canvas_width, reopened.scene.canvas_height), (128, 64));
    assert_eq!(reopened.scene.fps, doc.scene.fps);
    assert_eq!(reopened.scene.background, doc.scene.background);
    assert!(reopened.export(&path).unwrap_err().contains("preserve"));
    assert_eq!(std::fs::read(&path).unwrap(), original);
    let previous = doc.movie.clone();
    let broken = BTreeMap::from([("B21_Fixture".to_string(), "broken source".to_string())]);
    assert!(doc.apply_sources(&broken, false, &[]).is_err());
    assert_eq!(doc.movie, previous);
}

#[test]
fn async_stale_cancelled_and_repeated_builds_cannot_commit() {
    let mut doc = SwfEditingDocument::menu();
    let mut jobs: RevisionJob<Vec<u8>> = RevisionJob::default();
    let release = Arc::new(AtomicBool::new(false));
    let r = release.clone();
    jobs.start(&doc, "build", move |_, _| {
        while !r.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(2));
        }
        Ok(b"old".to_vec())
    })
    .unwrap();
    assert!(jobs.start(&doc, "build", |_, _| Ok(b"duplicate".to_vec())).unwrap_err().contains("already"));
    doc.sources.get_mut("DocumentMenu.as").unwrap().push_str("\n// changed");
    release.store(true, Ordering::Relaxed);
    assert!(matches!(wait(&mut jobs, &doc), JobOutcome::Stale(_)));
    jobs.start(&doc, "build", |_, _| Ok(b"cancelled".to_vec())).unwrap();
    jobs.cancel();
    assert!(jobs.poll(&doc).is_none());
    jobs.start(&doc, "build", |_, _| Ok(b"current".to_vec())).unwrap();
    assert_eq!(wait(&mut jobs, &doc), JobOutcome::Done("build".into(), b"current".to_vec()));
}

#[test]
fn external_job_cancellation_keeps_its_own_token() {
    let doc = SwfEditingDocument::default();
    let mut jobs: RevisionJob<bool> = RevisionJob::default();
    let (tx, rx) = std::sync::mpsc::channel();
    jobs.start(&doc, "build", move |_, cancel| {
        while !cancel.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(2));
        }
        tx.send(()).unwrap();
        Ok(false)
    })
    .unwrap();
    jobs.cancel();
    rx.recv_timeout(Duration::from_secs(3)).expect("old job saw its cancel");
    jobs.start(&doc, "build", |_, cancel| Ok(!cancel.load(Ordering::Relaxed))).unwrap();
    assert_eq!(wait(&mut jobs, &doc), JobOutcome::Done("build".into(), true));
}

#[test]
fn failed_save_is_atomic_and_does_not_clear_dirty() {
    let dir = tempfile::tempdir().unwrap();
    let mut doc = artwork();
    doc.mark_saved();
    doc.scene.background.g = 1;
    // A directory at the destination makes the final rename fail.
    let destination = dir.path().join("existing.swfproj");
    std::fs::create_dir(&destination).unwrap();
    std::fs::write(destination.join("keep"), b"original").unwrap();
    assert!(doc.save(&destination).is_err());
    assert_eq!(std::fs::read(destination.join("keep")).unwrap(), b"original");
    assert!(doc.dirty());
    let entries: Vec<_> = std::fs::read_dir(dir.path()).unwrap().collect();
    assert_eq!(entries.len(), 1, "temporary file left behind");
}

#[test]
fn blank_tail_and_frame_labels_survive_edit_export() {
    let dir = tempfile::tempdir().unwrap();
    let data =
        write_swf(&build_document(&json!({"stage": [{"label": "start"}, {}, {"label": "end"}]}), Path::new(".")).unwrap(), None)
            .unwrap();
    let path = dir.path().join("blank.swf");
    std::fs::write(&path, data).unwrap();
    let mut doc = SwfEditingDocument::open(&path).unwrap();
    doc.scene.background.r = 1;
    let parsed = parse_swf(&doc.build(None).unwrap()).unwrap();
    assert_eq!(parsed.header.frame_count, 3);
    assert_eq!(parsed.main_timeline.frames[0].label.as_deref(), Some("start"));
    assert_eq!(parsed.main_timeline.frames[2].label.as_deref(), Some("end"));
}

#[test]
fn attached_as3_to_unchanged_artwork_is_actually_compiled() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("art.swf");
    std::fs::write(&path, artwork().build(None).unwrap()).unwrap();
    let mut doc = SwfEditingDocument::open(&path).unwrap();
    doc.sources.insert("Fixture.as".into(), SOURCE.into());
    doc.manifest.insert("exports".into(), json!([{"character": 0, "class": "B21_Fixture"}]));
    let names = swf_native::abc_class_names(&doc.build(None).unwrap()).unwrap();
    assert!(names.iter().any(|n| n.contains("B21_Fixture")));
}

#[test]
fn opacity_animation_can_reopen_as_editable_artwork() {
    let dir = tempfile::tempdir().unwrap();
    let mut doc = artwork();
    doc.scene.layers[0].keyframes[0].duration = 3;
    doc.scene.insert_keyframe(1, false).unwrap();
    doc.scene.layers[0].keyframes[1].display_list[0].color_alpha = 128.0;
    let path = dir.path().join("alpha.swf");
    std::fs::write(&path, doc.build(None).unwrap()).unwrap();
    let mut reopened = SwfEditingDocument::open(&path).unwrap();
    assert_eq!(reopened.mode, Mode::Visual);
    assert_eq!(reopened.scene.layers[0].keyframes.len(), 2);
    let original_alpha = parse_swf(&std::fs::read(&path).unwrap()).unwrap().main_timeline.display_list_at(1)[&1].color_transform.clone();
    reopened.scene.layers[0].keyframes[0].display_list[0].transform.x += 1.0;
    let rebuilt = parse_swf(&reopened.build(None).unwrap()).unwrap().main_timeline.display_list_at(1)[&1].color_transform.clone();
    assert_eq!(rebuilt, original_alpha);
}

#[test]
fn fractional_rate_and_shape4_flags_remain_opaque() {
    let dir = tempfile::tempdir().unwrap();
    let movie = Movie::new(&artwork().build(None).unwrap()).unwrap();
    let mut header = movie.header.clone();
    let n = header.len();
    header[n - 4..n - 2].copy_from_slice(&(30u16 * 256 + 128).to_le_bytes());
    let mut body = header;
    for t in &movie.tags {
        body.extend_from_slice(&t.encoded);
    }
    let mut data = b"FWS".to_vec();
    data.push(movie.version);
    data.extend_from_slice(&((body.len() + 8) as u32).to_le_bytes());
    data.extend_from_slice(&body);
    let path = dir.path().join("fractional.swf");
    std::fs::write(&path, &data).unwrap();
    let doc = SwfEditingDocument::open(&path).unwrap();
    assert_eq!(doc.mode, Mode::Binary);
    assert_eq!(doc.scene.fps, 30.5);
    assert_eq!(doc.build(None).unwrap(), data);

    let mut shape = artwork_scene().library_symbols[&1].clone();
    shape.shape_version = 4;
    shape.edge_bounds = Some(shape.bounds);
    let mut payload = DefineShapeTag { shape, tag_id: 83 }.to_bytes().unwrap();
    let mut offset = 2;
    for _ in 0..2 {
        offset += (5 + 4 * (payload[offset] >> 3) as usize).div_ceil(8);
    }
    payload[offset] = 1;
    let tags: Vec<MovieTag> = movie
        .tags
        .iter()
        .map(|t| if [2, 22, 32, 83].contains(&t.code) { MovieTag::new(83, &payload).unwrap() } else { t.clone() })
        .collect();
    let path = dir.path().join("shape4.swf");
    std::fs::write(&path, movie.assemble(Some(&tags)).unwrap()).unwrap();
    let doc = SwfEditingDocument::open(&path).unwrap();
    assert_eq!(doc.mode, Mode::Binary);
    assert_eq!(doc.build(None).unwrap(), std::fs::read(&path).unwrap());
}
