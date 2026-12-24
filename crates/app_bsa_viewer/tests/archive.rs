use std::path::{Path, PathBuf};

use app_bsa_viewer::archive_io::{document_from_listing, extract_archive, extract_member, read_archive};
use app_bsa_viewer::archive_model::{
    ArchiveDocument, FileFilter, SortColumn, archive_format_for_path, build_file_entries, is_audio_member, is_texture_member,
    safe_member_output_path,
};
use bsarchive_native::pack::{PackEntrySpec, pack_archive_entries};

fn pack(dir: &Path, name: &str, kind: &str, members: &[(&str, Vec<u8>)]) -> String {
    let src = dir.join(format!("{name}-src"));
    let entries: Vec<PackEntrySpec> = members
        .iter()
        .map(|(member, bytes)| {
            let source_path = src.join(member.replace('\\', "/"));
            std::fs::create_dir_all(source_path.parent().unwrap()).unwrap();
            std::fs::write(&source_path, bytes).unwrap();
            PackEntrySpec { source_path, archive_path: (*member).into(), source_size: None }
        })
        .collect();
    let out = dir.join(name);
    pack_archive_entries(&entries, &out, kind, false, 0, false, None, Some(1)).unwrap();
    out.to_string_lossy().into_owned()
}

fn dds_bytes(dir: &Path) -> Vec<u8> {
    let path = dir.join("fixture.dds");
    directxtex_native::write_dds_rgba_image(&path, 4, 4, &[200u8; 64], "R8G8B8A8_UNORM", false).unwrap();
    std::fs::read(path).unwrap()
}

#[test]
fn archive_member_and_format_detection() {
    for (member, audio, texture) in [
        ("sound/fx/weapon_fire.xwm", true, false),
        ("sound/voice/line_01.FUZ", true, false),
        ("sound/voice/line_01.wav", true, false),
        ("textures/armor/body_d.dds", false, true),
        ("textures/armor/body_d.png", false, false),
    ] {
        assert_eq!((is_audio_member(member), is_texture_member(member)), (audio, texture), "{member}");
    }
    assert_eq!(archive_format_for_path("x/Skyrim - Misc.BSA"), "bsa");
    assert_eq!(archive_format_for_path("Fallout4 - Misc.ba2"), "ba2");
}

#[test]
fn archive_build_file_entries_normalizes_paths() {
    let entries = build_file_entries(&[r"Textures\Actors\Robot\Body.DDS".into(), "meshes/weapons/pistol.nif".into()]);
    let paths: Vec<&str> = entries.iter().map(|e| e.path.as_str()).collect();
    assert_eq!(paths, ["meshes/weapons/pistol.nif", "textures/actors/robot/body.dds"]);
    assert_eq!((entries[0].folder.as_str(), entries[0].name.as_str(), entries[0].ext.as_str()), ("meshes/weapons", "pistol.nif", "nif"));
    let bare = build_file_entries(&["README".into()]);
    assert_eq!((bare[0].folder.as_str(), bare[0].ext.as_str()), ("", ""));
}

#[test]
fn archive_unsafe_member_paths_are_refused() {
    let root = Path::new("C:/out");
    for bad in ["", "/", "./.", "../evil.txt", "meshes/../../evil", r"C:\Windows\x.dll", "meshes/c:stream"] {
        let err = safe_member_output_path(root, bad).unwrap_err().to_string();
        assert_eq!(err, format!("Unsafe archive member path: {bad}"));
    }
    let ok = safe_member_output_path(root, r"\meshes\.\a.nif").unwrap();
    assert_eq!(ok, PathBuf::from("C:/out").join("meshes").join("a.nif"));
}

#[test]
fn archive_round_trips_ba2_gnrl_dx10_and_bsa() {
    let dir = tempfile::tempdir().unwrap();
    let dds = dds_bytes(dir.path());
    let cases = [
        ("Test - Main.ba2", "fo4", "fo4_gnrl", vec![("Meshes\\Weapons\\Pistol.nif", b"nif".to_vec()), ("Sound/FX/Shot.WAV", b"RIFF".to_vec())]),
        ("Test - Textures.ba2", "fo4dds", "fo4_dx10", vec![("Textures/Armor/Body_D.dds", dds.clone())]),
        ("Test.bsa", "sse", "tes4", vec![("meshes/a.nif", b"a".to_vec()), ("textures/b.dds", dds.clone())]),
    ];
    for (name, kind, format, members) in cases {
        let path = pack(dir.path(), name, kind, &members);
        let doc = read_archive(&path).unwrap();
        assert_eq!((doc.archive_name.as_str(), doc.format.as_str(), doc.file_count), (name, format, members.len()), "{name}");
        let mut expected: Vec<String> = members.iter().map(|(m, _)| m.replace('\\', "/").to_lowercase()).collect();
        expected.sort();
        assert_eq!(doc.files.iter().map(|e| e.path.clone()).collect::<Vec<_>>(), expected, "{name}");

        let out = dir.path().join(format!("{name}-one"));
        for entry in &doc.files {
            let written = extract_member(&path, &entry.path, &out).unwrap();
            let original = &members.iter().find(|(m, _)| m.replace('\\', "/").to_lowercase() == entry.path).unwrap().1;
            let got = std::fs::read(&written).unwrap();
            if entry.ext == "dds" {
                // DX10 rebuilds the DDS header from its chunk records, so compare pixels.
                let rgba = |b: &[u8]| directxtex_native::read_dds_rgba_image_bytes(b).unwrap().rgba;
                assert_eq!(rgba(&got), rgba(original), "{name} {}", entry.path);
            } else {
                assert_eq!(&got, original, "{name} {}", entry.path);
            }
        }
        let missing = extract_member(&path, "meshes/missing.nif", &out).unwrap_err().to_string();
        assert!(missing.starts_with("Archive member not found: meshes/missing.nif"), "{missing}");

        let (all_dir, count) = extract_archive(&path, &dir.path().join(format!("{name}-all"))).unwrap();
        assert_eq!(count, members.len(), "{name}");
        assert!(all_dir.is_absolute());
    }
}

fn doc(paths: &[&str]) -> ArchiveDocument {
    let files: Vec<String> = paths.iter().map(|p| p.to_string()).collect();
    document_from_listing("a.ba2", &files, None, None, 0)
}

#[test]
fn archive_filter_selects_first_row_and_search_wraps() {
    let d = doc(&["meshes/a.nif", "textures/a_d.dds", "textures/b_d.dds", "sound/c.wav"]);
    let mut f = FileFilter::default();
    f.ensure(Some(&d));
    assert_eq!(f.filtered().len(), 4);
    assert_eq!((f.selected.as_str(), f.current_match), ("meshes/a.nif", Some(0)), "no search still selects the first row");

    f.search_text = " _D.DDS ".into();
    f.mark_dirty();
    f.ensure(Some(&d));
    assert_eq!((f.selected.as_str(), f.current_match), ("textures/a_d.dds", Some(0)));
    f.advance(Some(&d), 1);
    assert_eq!(f.selected, "textures/b_d.dds");
    f.advance(Some(&d), 1);
    assert_eq!(f.selected, "textures/a_d.dds", "next wraps");
    f.advance(Some(&d), -1);
    assert_eq!(f.selected, "textures/b_d.dds", "previous wraps");

    f.search_text = "zzz".into();
    f.mark_dirty();
    f.ensure(Some(&d));
    assert_eq!((f.selected.as_str(), f.current_match), ("", None));
    f.advance(Some(&d), 1);
    assert_eq!(f.selected, "");

    f.clear_search();
    f.ensure(Some(&d));
    assert_eq!(f.filtered().len(), 4);
    f.ensure(None);
    assert_eq!(f.filtered().len(), 4, "clean filter is not recomputed");
    f.mark_dirty();
    f.ensure(None);
    assert!(f.filtered().is_empty());
}

#[test]
fn archive_filter_sorts_by_column() {
    let d = doc(&["b/x.nif", "a/y.dds", "c/z.dds"]);
    let mut f = FileFilter::default();
    f.set_sort(Some((SortColumn::Type, false)));
    f.ensure(Some(&d));
    let paths: Vec<&str> = f.filtered().iter().map(|&i| d.files[i].path.as_str()).collect();
    assert_eq!(paths, ["a/y.dds", "c/z.dds", "b/x.nif"]);
    f.set_sort(Some((SortColumn::Path, true)));
    f.ensure(Some(&d));
    let paths: Vec<&str> = f.filtered().iter().map(|&i| d.files[i].path.as_str()).collect();
    assert_eq!(paths, ["c/z.dds", "b/x.nif", "a/y.dds"]);
}
