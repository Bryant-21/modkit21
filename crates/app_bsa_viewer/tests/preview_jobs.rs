use std::path::Path;
use std::time::{Duration, Instant};

use app_bsa_viewer::archive_model::{ArchiveDocument, normalize_archive_path};
use app_bsa_viewer::preview_jobs::{Key, Polled, PreviewJobs, audio_cache_id, prepare_texture_preview, texture_cache_id};
use bsarchive_native::pack::{PackEntrySpec, pack_archive_entries};

fn pack(dir: &Path, name: &str, kind: &str, members: &[(&str, Vec<u8>)]) -> String {
    let src = dir.join(format!("{name}-src"));
    let entries: Vec<PackEntrySpec> = members
        .iter()
        .map(|(member, bytes)| {
            let source_path = src.join(member);
            std::fs::create_dir_all(source_path.parent().unwrap()).unwrap();
            std::fs::write(&source_path, bytes).unwrap();
            PackEntrySpec { source_path, archive_path: (*member).into(), source_size: None }
        })
        .collect();
    let out = dir.join(name);
    pack_archive_entries(&entries, &out, kind, false, 0, false, None, Some(1)).unwrap();
    normalize_archive_path(&out.to_string_lossy())
}

fn open(jobs: &mut PreviewJobs, path: &str) -> ArchiveDocument {
    jobs.open_archive(path);
    let doc = wait(jobs, &[], None, |p| p.opened.is_some()).opened.unwrap();
    assert!(!jobs.is_busy());
    doc
}

fn wait(jobs: &mut PreviewJobs, archives: &[ArchiveDocument], selected: Option<&Key>, done: impl Fn(&Polled) -> bool) -> Polled {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let polled = jobs.poll(archives, selected);
        if done(&polled) {
            return polled;
        }
        assert!(Instant::now() < deadline, "job did not finish");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn wait_idle(jobs: &mut PreviewJobs, archives: &[ArchiveDocument], selected: Option<&Key>) -> Polled {
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut last = Polled::default();
    while jobs.audio_busy() || jobs.texture_busy() {
        let polled = jobs.poll(archives, selected);
        if polled.audio_ready.is_some() {
            last = polled;
        }
        assert!(Instant::now() < deadline, "preview job did not finish");
        std::thread::sleep(Duration::from_millis(5));
    }
    last
}

fn key(doc: &ArchiveDocument, member: &str) -> Key {
    (doc.path.clone(), member.into())
}

#[test]
fn preview_jobs_cache_ids_match_baseline_sha1() {
    let cases = [
        (r"C:\Games\Fallout 4\Data\Fallout4 - Sounds.ba2", "sound/fx/weapon_fire.xwm", "070372a79f0aaa7c", "3db0eeb8259f6737"),
        (r"D:\Mods\My Mod - Main.ba2", "sound/voice/mymod.esp/npc/line_01.fuz", "6c183087c99b9bdf", "558a2a49461c37d1"),
        (r"C:\tmp\Skyrim - Textures0.bsa", "textures/armor/body_d.dds", "a4e96c84a400d795", "d4b9582520a108bf"),
    ];
    for (archive, member, audio, texture) in cases {
        assert_eq!(audio_cache_id(archive, member), audio);
        assert_eq!(texture_cache_id(archive, member), texture);
    }
}

fn gradient(w: u32, h: u32) -> Vec<u8> {
    (0..w * h).flat_map(|i| [(i % w * 16) as u8, (i / w * 16) as u8, 128, 255]).collect()
}

/// An uncompressed A8R8G8B8 file with a pre-DX10 header (the directxtex writer cannot emit BGRA).
fn legacy_bgra_dds(w: u32, h: u32, rgba: &[u8]) -> Vec<u8> {
    let mut header = [0u32; 31];
    header[0] = 124;
    header[1] = 0x1 | 0x2 | 0x4 | 0x8 | 0x1000;
    header[2] = h;
    header[3] = w;
    header[4] = w * 4;
    header[18] = 32; // pixel format: size, flags RGB|ALPHAPIXELS, no fourcc, 32 bits, masks
    header[19] = 0x41;
    header[21] = 32;
    header[22..26].copy_from_slice(&[0x00ff_0000, 0x0000_ff00, 0x0000_00ff, 0xff00_0000]);
    header[26] = 0x1000;
    let mut out = b"DDS ".to_vec();
    header.iter().for_each(|v| out.extend_from_slice(&v.to_le_bytes()));
    rgba.chunks(4).for_each(|p| out.extend_from_slice(&[p[2], p[1], p[0], p[3]]));
    out
}

/// One fixture per format the archives hold; a failure here is a `directxtex` gap.
#[test]
fn preview_jobs_dds_fixture_per_format_decodes() {
    let dir = tempfile::tempdir().unwrap();
    let rgba = gradient(16, 16);
    let mut members: Vec<(String, Vec<u8>)> = Vec::new();
    for (format, mips) in [
        ("BC1_UNORM", false),
        ("BC1_UNORM_SRGB", false),
        ("BC3_UNORM", false),
        ("BC4_UNORM", false),
        ("BC5_UNORM", false),
        ("BC7_UNORM", true),
        ("R8G8B8A8_UNORM", false),
    ] {
        let path = dir.path().join(format!("{format}.dds"));
        directxtex_native::write_dds_rgba_image(&path, 16, 16, &rgba, format, mips).unwrap_or_else(|e| panic!("{format}: {e}"));
        members.push((format!("textures/fixture/{}.dds", format.to_lowercase()), std::fs::read(path).unwrap()));
    }
    let array = directxtex_native::encode_dds_rgba8_array(16, 16, &[&rgba, &rgba], "BC7_UNORM", false, false).unwrap();
    members.push(("textures/fixture/array_bc7.dds".into(), array));
    members.push(("textures/fixture/legacy_bgra.dds".into(), legacy_bgra_dds(16, 16, &rgba)));
    let refs: Vec<(&str, Vec<u8>)> = members.iter().map(|(m, b)| (m.as_str(), b.clone())).collect();

    for kind in ["fo4dds", "sse"] {
        let archive = pack(dir.path(), &format!("tex-{kind}.ba2"), kind, &refs);
        for (member, _) in &members {
            let (_, image) = prepare_texture_preview(&dir.path().join(format!("cache-{kind}")), &archive, member)
                .unwrap_or_else(|e| panic!("{kind} {member}: {e}"));
            assert_eq!((image.width, image.height, image.rgba.len()), (16, 16, 16 * 16 * 4), "{kind} {member}");
        }
    }
}

#[test]
fn preview_jobs_texture_job_loads_selected_dds_and_caches_it() {
    let dir = tempfile::tempdir().unwrap();
    let dds_path = dir.path().join("a.dds");
    directxtex_native::write_dds_rgba_image(&dds_path, 8, 4, &gradient(8, 4), "R8G8B8A8_UNORM", false).unwrap();
    let archive = pack(dir.path(), "t.ba2", "fo4", &[("textures/a.dds", std::fs::read(&dds_path).unwrap()), ("textures/b.dds", b"not a dds".to_vec())]);
    let mut jobs = PreviewJobs::new();
    let doc = open(&mut jobs, &archive);
    let archives = [doc.clone()];

    let a = key(&doc, "textures/a.dds");
    jobs.sync_texture(Some(a.clone()));
    assert_eq!(jobs.texture_label, "Preparing DDS preview for a.dds");
    wait_idle(&mut jobs, &archives, Some(&a));
    assert_eq!(jobs.texture.as_ref().map(|t| (t.width, t.height)), Some((8, 4)));
    assert_eq!(jobs.texture_result_msg, "Preview ready for a.dds.");
    assert_eq!(jobs.texture_label, "");

    let b = key(&doc, "textures/b.dds");
    jobs.sync_texture(Some(b.clone()));
    wait_idle(&mut jobs, &archives, Some(&b));
    assert!(!jobs.texture_error_msg.is_empty(), "a broken DDS reports an error");
    assert_eq!(jobs.texture_pending, None);

    jobs.sync_texture(None);
    assert!(jobs.texture.is_none() && jobs.texture_loaded.is_none());
    jobs.sync_texture(Some(a.clone()));
    assert!(!jobs.texture_busy(), "a cached DDS loads without a job");
    assert_eq!(jobs.texture_loaded, Some(a));

    jobs.drop_archive(&doc.path);
    assert!(jobs.texture.is_none());
}

fn wav_bytes(seconds: f32) -> Vec<u8> {
    let rate = 44_100u32;
    let samples: Vec<i16> = (0..(rate as f32 * seconds) as u32).map(|i| ((i as f32 * 0.05).sin() * 8_000.0) as i16).collect();
    let data_len = (samples.len() * 2) as u32;
    let mut out = Vec::new();
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&(rate * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    samples.iter().for_each(|s| out.extend_from_slice(&s.to_le_bytes()));
    out
}

#[test]
fn preview_jobs_wav_audio_prepares_autoplays_and_caches() {
    let dir = tempfile::tempdir().unwrap();
    let archive = pack(dir.path(), "s.ba2", "fo4", &[("sound/fx/shot.wav", wav_bytes(0.1))]);
    let mut jobs = PreviewJobs::new();
    let doc = open(&mut jobs, &archive);
    let k = key(&doc, "sound/fx/shot.wav");
    assert_eq!(jobs.request_audio(k.clone()), None);
    assert_eq!(jobs.request_audio(k.clone()), None, "a pending key does not start a second job");
    let (ready_key, path, autoplay) = wait_idle(&mut jobs, std::slice::from_ref(&doc), None).audio_ready.unwrap();
    assert_eq!((ready_key, autoplay), (k.clone(), true));
    assert!(path.ends_with("sound/fx/shot.wav") && path.is_file());
    assert!(path.starts_with(std::env::temp_dir()) || path.to_string_lossy().contains("modbox_bsa_audio_"));

    jobs.audio_load_finished(k.clone(), Ok(()));
    assert_eq!((jobs.audio_result_msg.as_str(), jobs.audio_loaded.clone()), ("Preview ready for shot.wav.", Some(k.clone())));
    assert_eq!(jobs.request_audio(k.clone()), Some(path), "cached");
    jobs.audio_load_finished(k.clone(), Err("bad wav".into()));
    assert_eq!((jobs.audio_error_msg.as_str(), jobs.audio_result_msg.as_str()), ("bad wav", ""));

    assert!(jobs.drop_archive(&doc.path), "loaded audio belonged to the closed archive");
    assert_eq!(jobs.audio_loaded, None);
    assert!(jobs.request_audio(k).is_none(), "cache dropped with the archive");
}

#[test]
fn preview_jobs_xwm_decodes_to_wav() {
    let dir = tempfile::tempdir().unwrap();
    let wav = dir.path().join("in.wav");
    std::fs::write(&wav, wav_bytes(0.5)).unwrap();
    let xwm = dir.path().join("in.xwm");
    audio_native::xwma::encode_file(&wav, &xwm, Some(48_000)).unwrap();
    let archive = pack(dir.path(), "x.ba2", "fo4", &[("sound/fx/line.xwm", std::fs::read(&xwm).unwrap())]);
    let mut jobs = PreviewJobs::new();
    let doc = open(&mut jobs, &archive);
    jobs.request_audio(key(&doc, "sound/fx/line.xwm"));
    let polled = wait_idle(&mut jobs, std::slice::from_ref(&doc), None);
    assert_eq!(jobs.audio_error_msg, "");
    let (_, path, _) = polled.audio_ready.unwrap();
    assert_eq!(path.file_name().unwrap(), "line.wav");
    assert_eq!(path.parent().unwrap().file_name().unwrap().to_string_lossy(), audio_cache_id(&doc.path, "sound/fx/line.xwm"));
    assert_eq!(&std::fs::read(&path).unwrap()[..4], b"RIFF");
}

#[test]
fn preview_jobs_temp_roots_are_lazy_and_removed_on_cleanup() {
    let dir = tempfile::tempdir().unwrap();
    let dds_path = dir.path().join("a.dds");
    directxtex_native::write_dds_rgba_image(&dds_path, 8, 4, &gradient(8, 4), "R8G8B8A8_UNORM", false).unwrap();
    let archive = pack(dir.path(), "t.ba2", "fo4", &[("textures/a.dds", std::fs::read(&dds_path).unwrap())]);
    let mut jobs = PreviewJobs::new();
    assert_eq!(jobs.temp_roots(), [None, None], "nothing is created at startup");
    let doc = open(&mut jobs, &archive);
    let archives = [doc.clone()];
    let a = key(&doc, "textures/a.dds");
    jobs.sync_texture(Some(a.clone()));
    wait_idle(&mut jobs, &archives, Some(&a));
    let root = jobs.temp_roots()[1].expect("texture root created on first use").to_path_buf();
    assert!(root.is_dir());
    jobs.remove_temp_roots();
    assert!(!root.exists());
}
