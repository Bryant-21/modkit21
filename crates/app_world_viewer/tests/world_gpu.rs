//! Headless GPU renders of procedural landscape plugins over `extracted/<game>` (or `$MK_EXTRACTED_DIR/<game>`);
//! a game without extracted data is skipped. `WORLD_VIEWER_SHOTS` names a directory to keep the PNGs in.

use std::path::{Path, PathBuf};

use app_world_viewer::scene3d::WorldGpuScene;
use app_world_viewer::view::{WorldCamera, render_image, save_png};
use glam::Vec3;
use renderer::Gpu;
use renderer::picking::unproject_ray;
use world_renderer_native::extract::load_worldspace;
use world_renderer_native::fixtures::{LandscapeFixture, fixture_height, landscape_plugin};
use world_renderer_native::model::{BatchKind, CellBounds, RenderSettings, SupportedGame, WorldSession};

const CELLS: CellBounds = CellBounds { min_x: -1, min_y: -1, max_x: 1, max_y: 1 };
const SKY: [u8; 3] = [133, 158, 189];

struct Case {
    game: SupportedGame,
    dir: &'static str,
    form_version: u16,
    hedr_version: f32,
    land_textures: &'static [[&'static str; 3]],
    models: &'static [&'static str],
}

const CASES: [Case; 3] = [
    Case {
        game: SupportedGame::Fo4,
        dir: "fo4",
        form_version: 131,
        hedr_version: 1.0,
        land_textures: &[
            ["Landscape\\Ground\\DirtGravel01_d.dds", "Landscape\\Ground\\DirtGravel01_n.dds", "Landscape\\Ground\\DirtGravel01_s.dds"],
            ["Landscape\\Ground\\CoastGrassSand01_d.dds", "Landscape\\Ground\\CoastGrassSand01_n.dds", "Landscape\\Ground\\CoastGrassSand01_s.dds"],
            ["Landscape\\Grass\\ForestGrass01_d.dds", "Landscape\\Grass\\ForestGrass01_n.dds", "Landscape\\Grass\\ForestGrass01_s.dds"],
        ],
        models: &[
            "Landscape\\Rocks\\RockBoulder03.nif",
            "Landscape\\Trees\\BlastedForestBurntTreeFallen01.nif",
            "Architecture\\Shacks\\Prefabs\\ShackMetalPrefabCompleteSm01.nif",
            "SetDressing\\Vehicles\\Forklift.nif",
            "Landscape\\Trees\\BlastedForestBurntTreeUpright01.nif",
        ],
    },
    Case {
        game: SupportedGame::Skyrimse,
        dir: "skyrimse",
        form_version: 44,
        hedr_version: 1.7,
        land_textures: &[
            ["Landscape\\Dirt02.dds", "Landscape\\Dirt02_n.dds", ""],
            ["Landscape\\CoastBeach01.dds", "Landscape\\CoastBeach01_n.dds", ""],
            ["Landscape\\FieldGrass01.dds", "Landscape\\FieldGrass01_n.dds", ""],
        ],
        models: &["Landscape\\Rocks\\RockPileL01.nif", "Landscape\\Trees\\TreePineForest01.nif"],
    },
    Case {
        game: SupportedGame::Fnv,
        dir: "fnv",
        form_version: 15,
        hedr_version: 1.34,
        land_textures: &[
            ["Landscape\\DirtPebblesCanyon01.dds", "Landscape\\DirtPebblesCanyon01_n.dds", ""],
            ["Landscape\\DirtMudWasteland01.dds", "Landscape\\DirtMudWasteland01_n.dds", ""],
            ["Landscape\\CrackedDirtWastes01.dds", "Landscape\\CrackedDirtWastes01_n.dds", ""],
        ],
        models: &["Landscape\\NV_Rocks\\NVN_RockCanyon01.nif", "Landscape\\Trees\\NVBananaYucca.nif"],
    },
];

fn extracted(dir: &str) -> Option<PathBuf> {
    let root = std::env::var_os("MK_EXTRACTED_DIR").map_or_else(|| PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../extracted")), PathBuf::from);
    Some(root.join(dir)).filter(|p| p.join("meshes").is_dir())
}

fn shots_dir(scratch: &Path) -> PathBuf {
    std::env::var_os("WORLD_VIEWER_SHOTS").map_or_else(|| scratch.to_path_buf(), PathBuf::from)
}

#[test]
fn renders_landscape_fixtures_with_game_shading() {
    let Ok(gpu) = Gpu::headless() else {
        eprintln!("no GPU adapter; skipped");
        return;
    };
    let scratch = tempfile::tempdir().unwrap();
    let mut rendered = 0;
    for case in &CASES {
        let Some(data) = extracted(case.dir) else {
            eprintln!("{}: no extracted data; skipped", case.dir);
            continue;
        };
        let plugin = scratch.path().join(format!("WorldFixture_{}.esm", case.dir));
        let fixture = LandscapeFixture {
            worldspace: "WorldViewerFixture",
            form_version: case.form_version,
            hedr_version: case.hedr_version,
            cells: CELLS,
            land_textures: case.land_textures,
            models: case.models,
            refs_per_cell: 14,
            water_height: -120.0,
        };
        std::fs::write(&plugin, landscape_plugin(&fixture)).unwrap();
        let session = WorldSession {
            game: case.game,
            plugin_paths: vec![plugin.to_string_lossy().into_owned()],
            data_paths: vec![data.to_string_lossy().into_owned()],
            archive_paths: Vec::new(),
        };
        let settings = RenderSettings::default();
        let scene = load_worldspace(&session, "WorldViewerFixture", CELLS, settings.clone()).unwrap();
        assert_eq!(scene.land.len(), 9, "{}", case.dir);

        let mut gpu_scene = WorldGpuScene::build(&gpu, &scene, &session);
        assert_eq!(gpu_scene.models_failed, 0, "{}: {:?}", case.dir, gpu_scene.warnings);
        assert!(
            !gpu_scene.warnings.iter().any(|w| w.code == "missing_land_texture"),
            "{}: {:?}",
            case.dir,
            gpu_scene.warnings
        );
        assert_eq!(gpu_scene.models_loaded, case.models.len(), "{}", case.dir);
        assert_eq!(gpu_scene.slots.iter().filter(|s| s.kind == BatchKind::Terrain).count(), 9);
        assert_eq!(gpu_scene.slots.iter().filter(|s| s.kind == BatchKind::Water).count(), 9);
        assert_eq!(gpu_scene.slots.iter().filter(|s| s.kind == BatchKind::Static).count(), 9 * 14);

        let mut view = WorldCamera::default();
        view.frame(&gpu_scene);
        let size = (1280, 720);
        let image = render_image(&gpu, &mut gpu_scene, &view, &settings, None, size).unwrap();
        let path = shots_dir(scratch.path()).join(format!("world_viewer_{}.png", case.dir));
        save_png(&image, &path).unwrap();
        eprintln!("{}: {}", case.dir, path.display());
        let pixels = image.pixels().count() as f64;
        let is_sky = |p: &image::Rgba<u8>| p.0[..3].iter().zip(SKY).all(|(a, b)| a.abs_diff(b) <= 2);
        let lower_half = image.enumerate_pixels().filter(|(_, y, _)| *y >= size.1 / 2);
        let lower_sky = lower_half.filter(|(_, _, p)| is_sky(p)).count() as f64 / (pixels / 2.0);
        let magenta = image.pixels().filter(|p| p.0[0] > 240 && p.0[1] < 20 && p.0[2] > 240).count() as f64;
        assert!(lower_sky < 0.25, "{}: {:.0}% of the lower half is sky, the terrain is missing", case.dir, 100.0 * lower_sky);
        assert!(magenta / pixels < 0.001, "{}: missing textures show magenta", case.dir);

        let land_id = scene.instances.iter().find(|i| i.kind == BatchKind::Terrain && i.cell == [0, 0]).unwrap().instance_id;
        let ground = Vec3::new(2000.0, 2100.0, fixture_height(2000.0, 2100.0));
        view.camera.target = ground;
        view.camera.elevation = 89.0;
        view.camera.distance = 3000.0;
        let (v, p) = (view.camera.view_matrix(), view.camera.projection_matrix(1280.0 / 720.0));
        let no_water = RenderSettings { include_water: false, ..settings.clone() };
        gpu_scene.cull(view.camera.eye_position(), p * v, &no_water, f32::MAX);
        let (origin, dir) = unproject_ray(640.0, 360.0, 1280.0, 720.0, &v, &p);
        let picked = gpu_scene.pick(origin, dir).unwrap();
        let picked_instance = scene.instances.iter().find(|i| i.instance_id == picked).unwrap();
        assert!(picked == land_id || picked_instance.kind == BatchKind::Static, "{}: picked {picked_instance:?}", case.dir);
        rendered += 1;
    }
    eprintln!("rendered {rendered} games");
}

