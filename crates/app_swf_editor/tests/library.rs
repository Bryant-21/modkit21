mod support;

use std::path::Path;
use std::time::{Duration, Instant};

use app_swf_editor::app::SwfEditorApp;
use app_swf_editor::document::SwfEditingDocument;
use app_swf_editor::library::catalog::{CANCELLED, Catalog, Filters, SHAPES_DDL, add_personal, payload};
use app_swf_editor::library::controller::{LibraryController, MAX_PAGES, MAX_PIXELS_BYTES};
use app_swf_editor::library::worker::{import_file, preview};
use rusqlite::Connection;
use serde_json::json;
use swf_native::library_assets::{decode_geometry, encoded_geometry};
use swf_native::shapes::ShapeDef;
use swf_native::svg_io::svg_to_shapes;
use support::SVG;

fn shape() -> ShapeDef {
    svg_to_shapes(SVG).unwrap().remove(0)
}

fn put(path: &Path, item: &ShapeDef, name: &str) {
    let conn = Connection::open(path).unwrap();
    conn.execute_batch(SHAPES_DDL).unwrap();
    conn.execute(
        "INSERT INTO shapes(name,source_swf,source_tag,shape_data,tags,user_added) VALUES (?,?,?,?,?,?)",
        rusqlite::params![name, "B21_Test.swf", 1, encoded_geometry(item).unwrap().to_json().into_bytes(), "Perk/Alpha", 0],
    )
    .unwrap();
    conn.execute("INSERT INTO shapes_fts(shapes_fts) VALUES ('rebuild')", []).unwrap();
}

/// Legacy record geometry, 100 assets per source movie, the last 500 user-added.
fn make_fixture(path: &Path, rows: usize) {
    let blob = json!({"records": [{"type": "sc", "move": true, "dx": 0, "dy": 0, "fill1": 1},
        {"type": "se", "dx": 600, "dy": 0}, {"type": "se", "dx": -300, "dy": 400},
        {"type": "se", "dx": -300, "dy": -400}, {"type": "end"}],
        "fill_styles": [{"type": 0, "color": "#ffffff"}], "bounds": [0, 0, 30, 20],
        "benchmark_padding": "x".repeat(7800)})
    .to_string();
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 30 20"><path d="M0 0 L30 0 L15 20 Z" fill="#ffffff"/></svg>"##;
    let mut conn = Connection::open(path).unwrap();
    conn.execute_batch(SHAPES_DDL).unwrap();
    let tx = conn.transaction().unwrap();
    {
        let mut insert = tx
            .prepare("INSERT INTO shapes(name,source_swf,source_tag,bounds,fill_colors,path_count,shape_data,svg_preview,tags,user_added) VALUES (?,?,?,?,?,?,?,?,?,?)")
            .unwrap();
        for i in 0..rows {
            insert
                .execute(rusqlite::params![
                    format!("B21_Asset{i:06}"),
                    format!("B21_Source{:04}.swf", i / 100),
                    (i % 100 + 1) as i64,
                    "[0,0,30,20]",
                    r##"["#ffffff"]"##,
                    1,
                    blob.as_bytes(),
                    svg,
                    format!("Perk/Group{}", i % 15),
                    i64::from(i >= rows - 500),
                ])
                .unwrap();
        }
    }
    tx.execute("INSERT INTO shapes_fts(shapes_fts) VALUES ('rebuild')", []).unwrap();
    tx.commit().unwrap();
}

fn catalog(dir: &Path, base: &Path) -> Catalog {
    Catalog::new(Some(base), &dir.join("personal.db"), &dir.join("metadata"), "fo4")
}

fn settle(controller: &mut LibraryController, condition: impl Fn(&LibraryController) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline {
        controller.poll();
        if condition(controller) {
            return;
        }
        assert!(controller.error.is_empty(), "{}", controller.error);
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("Timed out: {}, {}, {}, {:?}", controller.status, controller.selection_error, controller.import_status, controller.errors);
}

#[test]
fn metadata_pages_all_assets_filter_before_paging_and_literal_queries() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().join("large.db");
    make_fixture(&base, 25000);
    let before = std::fs::metadata(&base).unwrap();
    let mut c = catalog(dir.path(), &base);
    let page = c.query(&Filters::default(), 0, 128, None).unwrap();
    assert_eq!((page.total, page.assets.len()), (25000, 128));
    let user = Filters { origin: "user".into(), ..Filters::default() };
    let users = c.query(&user, 0, 128, None).unwrap();
    assert_eq!(users.total, 500);
    assert!(users.assets.iter().all(|a| a.user_added));
    let last = c.query(&Filters::default(), 24960, 128, None).unwrap();
    assert_eq!(last.assets.len(), 40);
    assert_eq!(last.assets.last().unwrap().name, "B21_Asset024999");
    assert_eq!(c.query(&Filters::query("B21_Asset02499"), 0, 128, None).unwrap().total, 10);
    assert_eq!(c.query(&Filters::query("\" B21_Asset024999 OR:*"), 0, 128, None).unwrap().total, 0);
    assert_eq!(c.query(&Filters::query("%%%"), 0, 128, None).unwrap().total, 0);
    let category = Filters { category: "Perk".into(), ..Filters::default() };
    assert_eq!(c.query(&category, 0, 128, None).unwrap().total, 25000);
    let source = Filters { source: "B21_Source0249.swf".into(), ..Filters::default() };
    assert_eq!(c.query(&source, 0, 128, None).unwrap().total, 100);
    let after = std::fs::metadata(&base).unwrap();
    assert_eq!((before.len(), before.modified().unwrap()), (after.len(), after.modified().unwrap()));
    let snapshot = Connection::open(c.snapshot(None).unwrap().0).unwrap();
    let columns: Vec<String> = snapshot.prepare("PRAGMA table_info(assets)").unwrap().query_map([], |r| r.get(1)).unwrap().map(Result::unwrap).collect();
    assert!(!columns.contains(&"shape_data".to_string()));
}

#[test]
fn geometry_survives_index_preview_placement_save_and_undo() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().join("base.db");
    let item = shape();
    put(&base, &item, "B21_Alpha");
    let asset = catalog(dir.path(), &base).query(&Filters::default(), 0, 128, None).unwrap().assets.remove(0);
    let (pixels, warning, hit) = preview(&asset, 96, &dir.path().join("previews")).unwrap();
    assert_eq!(pixels.len(), 96 * 96 * 4);
    assert!(pixels.iter().skip(3).step_by(4).any(|&a| a > 0));
    assert!(warning.is_empty() && !hit);
    assert!(preview(&asset, 96, &dir.path().join("previews")).unwrap().2);

    let (blob, svg) = payload(&asset).unwrap();
    let (restored, _) = decode_geometry(&blob, &svg).unwrap();
    let mut editor = SwfEditorApp::default();
    assert!(editor.core.place_library_asset(&restored, &asset.name));
    let placed = editor.core.scene().library_symbols[&1].clone();
    assert_eq!(placed.fill_styles, item.fill_styles);
    let path = dir.path().join("copy.swfproj");
    editor.core.document.save(&path).unwrap();
    assert_eq!(SwfEditingDocument::open(&path).unwrap().scene.library_symbols[&1], placed);
    editor.core.undo();
    assert!(editor.core.scene().library_symbols.is_empty());
    editor.core.redo();
    assert_eq!(editor.core.scene().library_symbols[&1], placed);
    editor.core.scene_mut().layers[0].locked = true;
    assert!(!editor.core.place_library_asset(&item, "locked"));
}

#[test]
fn changed_sources_same_row_ids_and_corrupt_preview_cache() {
    let dir = tempfile::tempdir().unwrap();
    let (first, second) = (dir.path().join("first.db"), dir.path().join("second.db"));
    put(&first, &shape(), "B21_Alpha");
    put(&second, &shape(), "B21_Alpha");
    let a = catalog(dir.path(), &first).query(&Filters::default(), 0, 128, None).unwrap().assets.remove(0);
    let b = catalog(dir.path(), &second).query(&Filters::default(), 0, 128, None).unwrap().assets.remove(0);
    assert!(a.source_id == b.source_id && a.key != b.key);
    let cache = dir.path().join("previews");
    preview(&a, 64, &cache).unwrap();
    let png = std::fs::read_dir(&cache).unwrap().flatten().map(|e| e.path()).find(|p| p.extension().is_some_and(|e| e == "png")).unwrap();
    std::fs::write(&png, b"corrupt").unwrap();
    assert!(!preview(&a, 64, &cache).unwrap().2);
    let image = image::open(&png).unwrap();
    assert_eq!((image.width(), image.height()), (64, 64));
    std::thread::sleep(Duration::from_millis(20));
    Connection::open(&first).unwrap().execute("UPDATE shapes SET name=? WHERE id=1", ["B21_Changed"]).unwrap();
    assert!(payload(&a).unwrap_err().contains("changed"));
    let replacement = catalog(dir.path(), &first).query(&Filters::default(), 0, 128, None).unwrap().assets.remove(0);
    assert_ne!(replacement.key, a.key);
}

#[test]
fn import_svg_raster_swf_and_atomic_cancel() {
    let dir = tempfile::tempdir().unwrap();
    let svg = dir.path().join("B21_Artwork.svg");
    std::fs::write(&svg, SVG).unwrap();
    let original = std::fs::read(&svg).unwrap();
    let (entries, warnings) = import_file(&svg, 128).unwrap();
    assert!(entries.len() == 1 && warnings.is_empty());
    let personal = dir.path().join("personal.db");
    assert_eq!(add_personal(&personal, "fo4", &entries, &|| true).unwrap_err(), CANCELLED);
    assert!(!personal.exists());
    assert_eq!(add_personal(&personal, "fo4", &entries, &|| false).unwrap(), 1);
    let stored: String = rusqlite::Connection::open(&personal).unwrap().query_row("SELECT bounds FROM shapes", [], |r| r.get(0)).unwrap();
    assert!(stored.starts_with('[') && stored.split(", ").all(|v| v.trim_matches(|c| c == '[' || c == ']').contains('.')), "{stored}");
    let user = Filters { origin: "user".into(), ..Filters::default() };
    assert_eq!(Catalog::new(None, &personal, &dir.path().join("metadata"), "fo4").query(&user, 0, 128, None).unwrap().total, 1);
    assert_eq!(Catalog::new(None, &personal, &dir.path().join("metadata"), "skyrimse").query(&Filters::default(), 0, 128, None).unwrap().total, 0);

    let raster = dir.path().join("B21_Raster.png");
    let mut tile = image::RgbImage::new(100, 100);
    for (x, y, p) in tile.enumerate_pixels_mut() {
        if (20..80).contains(&x) && (20..80).contains(&y) {
            *p = image::Rgb([255, 255, 255]);
        }
    }
    tile.save(&raster).unwrap();
    assert!(!import_file(&raster, 128).unwrap().0.is_empty());
    let movie = dir.path().join("B21_Artwork.swf");
    let project = json!({"shapes": [{"id": 1, "svg": "B21_Artwork.svg"}]});
    let data = swf_native::writer::write_swf(&swf_native::project::build_document(&project, dir.path()).unwrap(), None).unwrap();
    std::fs::write(&movie, data).unwrap();
    assert!(!import_file(&movie, 128).unwrap().0.is_empty());
    assert_eq!(std::fs::read(&svg).unwrap(), original);
    let invalid = dir.path().join("invalid.svg");
    std::fs::write(&invalid, "broken").unwrap();
    assert!(import_file(&invalid, 128).is_err());
    let transformed = dir.path().join("transformed.svg");
    std::fs::write(&transformed, r#"<svg><rect width="20" height="20" transform="translate(5 5)"/></svg>"#).unwrap();
    assert!(import_file(&transformed, 128).unwrap_err().contains("Expand transforms"));
}

#[test]
fn worker_stale_jobs_game_changes_import_and_cleanup() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().join("base.db");
    make_fixture(&base, 700);
    let mut controller = LibraryController::new(Some(&base), &dir.path().join("personal.db"), &dir.path().join("cache"), "fo4");
    settle(&mut controller, |c| c.total == 700 && !c.loading());
    let first = controller.asset_at(0).unwrap();
    controller.select(Some(first));
    let visible: Vec<_> = (0..6).filter_map(|i| controller.asset_at(i)).collect();
    controller.want_previews(&visible, 96);
    settle(&mut controller, |c| c.worker_running());
    for text in ["B21_Asset0001", "B21_Asset0002", "\"bad :"] {
        controller.search(Some(Filters::query(text)), false);
    }
    controller.set_source(Some(&base), "skyrimse");
    assert!(controller.selection.is_none() && controller.geometry.is_none());
    settle(&mut controller, |c| c.total == 700 && !c.loading());
    let second = controller.asset_at(1).unwrap();
    controller.select(Some(second.clone()));
    controller.want_previews(std::slice::from_ref(&second), 64);
    let key = (second.key.clone(), 64);
    settle(&mut controller, |c| c.shape.is_some() && c.pixels.contains_key(&key));
    assert_eq!(controller.selection.as_ref(), Some(&second));
    assert!(controller.pages.len() <= MAX_PAGES && controller.pixels.values().map(Vec::len).sum::<usize>() <= MAX_PIXELS_BYTES);

    let source = dir.path().join("B21_Copy.svg");
    std::fs::write(&source, SVG).unwrap();
    assert!(controller.request_import(&source, 128));
    controller.set_source(Some(&base), "fo4");
    settle(&mut controller, |c| !c.importing());
    assert!(controller.import_status.contains("Added 1"), "{}", controller.import_status);
    let personal = controller.personal().to_path_buf();
    assert_eq!(Catalog::new(None, &personal, &dir.path().join("verify"), "skyrimse").query(&Filters::default(), 0, 128, None).unwrap().total, 1);
    assert_eq!(Catalog::new(None, &personal, &dir.path().join("verify"), "fo4").query(&Filters::default(), 0, 128, None).unwrap().total, 0);
    assert!(controller.request_import(&source, 128));
    controller.cancel_import();
    settle(&mut controller, |c| !c.importing());
    controller.pause();
    assert_eq!(controller.wanted_len(), 0);
    controller.close();
    controller.close();
    assert!(!controller.worker_running());
}

#[test]
fn invalid_catalog_is_visible_and_retry_recovers() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().join("broken.db");
    std::fs::write(&base, b"not sqlite").unwrap();
    let mut controller = LibraryController::new(Some(&base), &dir.path().join("user.db"), &dir.path().join("cache"), "fo4");
    let deadline = Instant::now() + Duration::from_secs(5);
    while controller.error.is_empty() && Instant::now() < deadline {
        controller.poll();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(!controller.error.is_empty() && controller.total == 0);
    std::fs::remove_file(&base).unwrap();
    put(&base, &shape(), "B21_Alpha");
    controller.retry();
    settle(&mut controller, |c| c.total == 1 && !c.loading());
}

#[test]
fn cancel_during_personal_transaction_rolls_back_all_rows() {
    let dir = tempfile::tempdir().unwrap();
    let entries = vec![("B21_Copy".to_string(), encoded_geometry(&shape()).unwrap().to_json().into_bytes(), "test.svg".to_string(), "Imported".to_string())];
    let calls = std::cell::Cell::new(0);
    let path = dir.path().join("personal.db");
    let cancel_at_commit = || {
        calls.set(calls.get() + 1);
        calls.get() >= 2
    };
    assert_eq!(add_personal(&path, "fo4", &entries, &cancel_at_commit).unwrap_err(), CANCELLED);
    assert_eq!(Catalog::new(None, &path, &dir.path().join("metadata"), "fo4").query(&Filters::default(), 0, 128, None).unwrap().total, 0);
}

#[test]
fn wal_changes_invalidate_cached_assets_and_snapshot_repairs() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().join("wal.db");
    put(&base, &shape(), "B21_Alpha");
    let writer = Connection::open(&base).unwrap();
    writer.pragma_update(None, "journal_mode", "WAL").unwrap();
    let mut c = catalog(dir.path(), &base);
    let asset = c.query(&Filters::default(), 0, 128, None).unwrap().assets.remove(0);
    writer.execute("UPDATE shapes SET name=?", ["B21_NewName"]).unwrap();
    assert!(payload(&asset).unwrap_err().contains("changed"));
    let refreshed = c.query(&Filters::default(), 0, 128, None).unwrap().assets.remove(0);
    assert!(refreshed.key != asset.key && refreshed.name == "B21_NewName");
    let (snapshot, _) = c.snapshot(None).unwrap();
    std::fs::write(&snapshot, b"corrupt private sidecar").unwrap();
    assert_eq!(c.query(&Filters::default(), 0, 128, None).unwrap().assets[0].name, "B21_NewName");
}

#[test]
fn legacy_svg_curves_keep_alpha_and_preview() {
    let dir = tempfile::tempdir().unwrap();
    let svg = r##"<svg><path fill="#ffffff" fill-opacity=".4" d="M 7.33 -15.31 C 7.525 -15.285 7.665 -15.185 7.755 -15.005 L 7.39 -12.63 C 6.685 -12.795 6.495 -12.765 6.305 -12.67 Z"/></svg>"##;
    let (item, warning) = decode_geometry(b"{}", svg).unwrap();
    assert_eq!(item.fill_styles[0].color.unwrap().a, 102);
    assert!(!warning.is_empty());
    let base = dir.path().join("legacy.db");
    put(&base, &item, "B21_Alpha");
    let asset = catalog(dir.path(), &base).query(&Filters::default(), 0, 128, None).unwrap().assets.remove(0);
    let (pixels, _, _) = preview(&asset, 96, &dir.path().join("previews")).unwrap();
    assert!(pixels.iter().skip(3).step_by(4).any(|&a| a > 0));
}

#[test]
fn a_cancelled_import_never_reaches_controller_state_or_the_personal_library() {
    let dir = tempfile::tempdir().unwrap();
    let personal = dir.path().join("personal.db");
    let mut controller = LibraryController::new(None, &personal, &dir.path().join("cache"), "fo4");
    settle(&mut controller, |c| !c.loading());
    let source = dir.path().join("B21_Copy.svg");
    std::fs::write(&source, SVG).unwrap();
    assert!(controller.request_import(&source, 128));
    controller.poll();
    controller.cancel_import();
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        controller.poll();
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(controller.import_status, "Import cancelled.");
    assert!(!controller.importing());
    assert!(!personal.exists(), "the stale import result was dropped before any write");
}
