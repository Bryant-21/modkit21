use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use indexmap::IndexMap;
use nif_core::model::{NifFile, NifValue};
use nif_core::vehicle_cut::{Preview, Spec, cut};
use serde_json::{Value, json};

use crate::plugin::{NEW_FURN, PluginTarget, file_name, furn_key, save_furn};
use crate::project::{Aim, GUN, Hinge, MUZZLE, Middles, Project, Screw, Steering, TURRET, TankPart, UNITS_PER_METRE, track_wheel};

/// The preview in the vehicle's frame with part nodes and mod points as bones, for modelling parts round them
/// in Blender; a point's bone is turned by its yaw and sized by its scale. `points` are (name, origin, yaw in
/// degrees, scale).
pub fn blender_fbx(preview: &Preview, nodes: &[(String, [f64; 3])], points: &[(String, [f64; 3], f64, f64)]) -> anyhow::Result<Vec<u8>> {
    let mut bones: Vec<fbx_native::ExportBone> =
        nodes.iter().map(|(name, at)| fbx_native::ExportBone { name: name.clone(), translation: Some(*at), ..Default::default() }).collect();
    bones.extend(points.iter().map(|(name, at, yaw, scale)| {
        let (s, c) = yaw.to_radians().sin_cos();
        fbx_native::ExportBone { name: name.clone(), parent: None, translation: Some(*at), rotation: Some([[c, -s, 0.0], [s, c, 0.0], [0.0, 0.0, 1.0]]), scale: Some(*scale) }
    }));
    let shapes = preview
        .shapes
        .iter()
        .filter_map(|shape| {
            let mut index = std::collections::HashMap::new();
            let mut vertices = Vec::new();
            let triangles: Vec<[u32; 3]> = shape
                .triangles
                .iter()
                .zip(&shape.dropped)
                .filter(|(_, dropped)| !**dropped)
                .map(|(t, _)| {
                    t.map(|i| {
                        *index.entry(i).or_insert_with(|| {
                            vertices.push(shape.positions[i].map(|c| c as f32));
                            vertices.len() as u32 - 1
                        })
                    })
                })
                .collect();
            (!triangles.is_empty()).then(|| fbx_native::ExportShape {
                name: shape.name.clone(),
                vertices,
                triangles,
                material_name: format!("{}_mat", shape.name),
                ..Default::default()
            })
        })
        .collect();
    let options = fbx_native::FbxExportOptions { include_weights: false, ..Default::default() };
    Ok(fbx_native::write_fbx(&fbx_native::ExportScene { bones, shapes }, options)?)
}

/// A turn of +90 degrees about X: an FBX drawn Y-up stands on Z.
const Y_UP_TO_Z_UP: [[f32; 3]; 3] = [[1.0, 0.0, 0.0], [0.0, 0.0, -1.0], [0.0, 1.0, 0.0]];

/// Game units per FBX unit; the file gives its unit in centimetres.
pub fn fbx_game_scale(path: &Path) -> anyhow::Result<f64> {
    let bytes = fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    Ok(fbx_native::fbx_unit_scale(&bytes)? * UNITS_PER_METRE / 100.0)
}

/// A .nif as it is; an .fbx made into one shape per mesh with the project's materials.
pub fn source_bytes(project: &Project) -> anyhow::Result<Vec<u8>> {
    let path = Path::new(&project.source);
    let fbx = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("fbx"));
    if !fbx {
        return fs::read(path).with_context(|| format!("reading {}", path.display()));
    }
    let mut nif = NifFile::new("fo4");
    nif_core::fbx_import::import_fbx_scene(&mut nif, path).map_err(anyhow::Error::msg)?;
    let shapes: Vec<usize> = (0..nif.blocks.len()).filter(|&id| nif.blocks[id].type_name == "BSTriShape").collect();
    for id in shapes {
        let name = match nif.blocks[id].get_field("Name") {
            Some(NifValue::String(name)) => name.clone(),
            _ => String::new(),
        };
        if project.y_up {
            let turned = match nif.blocks[id].get_field("Rotation") {
                Some(NifValue::Matrix33(m)) => mul(Y_UP_TO_Z_UP, *m),
                _ => Y_UP_TO_Z_UP,
            };
            let t = match nif.blocks[id].get_field("Translation") {
                Some(NifValue::Vec3(t)) => *t,
                _ => [0.0; 3],
            };
            let t = Y_UP_TO_Z_UP.map(|row| row[0] * t[0] + row[1] * t[1] + row[2] * t[2]);
            nif.blocks[id].set_field("Rotation", NifValue::Matrix33(turned));
            nif.blocks[id].set_field("Translation", NifValue::Vec3(t));
        }
        // FO4 draws a shape only with a shader; one named after a .bgsm takes everything from that material.
        let material = project.materials.iter().find(|(shape, _)| *shape == name).map(|(_, m)| m.clone()).unwrap_or_default();
        let shader = nif.add_block(
            "BSLightingShaderProperty",
            Some(IndexMap::from([("Name".to_string(), NifValue::String(material))])),
        );
        nif.blocks[id].set_field("Shader Property", NifValue::Ref(shader as i32));
    }
    // The cutter marks the model dynamic in its BSX.
    let bsx = nif.add_block(
        "BSXFlags",
        Some(IndexMap::from([("Name".to_string(), NifValue::String("BSX".into())), ("Integer Data".to_string(), NifValue::UInt(642))])),
    );
    let root = &mut nif.blocks[0];
    root.set_field("Num Extra Data List", NifValue::UInt(1));
    root.set_field("Extra Data List", NifValue::Array(vec![NifValue::Ref(bsx as i32)]));
    nif.to_bytes().map_err(|e| anyhow::anyhow!("{e:?}"))
}

fn mul(a: [[f32; 3]; 3], b: [[f32; 3]; 3]) -> [[f32; 3]; 3] {
    std::array::from_fn(|i| std::array::from_fn(|j| (0..3).map(|k| a[i][k] * b[k][j]).sum()))
}

/// Writes `Meshes/VehicleMaker/<id>.nif`, `F4SE/Plugins/B21_Vehicles/<id>.json`, the plugin and, with points,
/// `F4SE/Plugins/B21_Vehicles/Mods/<id>/Mounts.json` into `out`; returns what it wrote.
pub fn export(
    project: &Project,
    source: &[u8],
    middles: &Middles,
    steering: Option<&Steering>,
    screws: &[Screw],
    hinges: &[Hinge],
    aims: &[Aim],
    bounds: ([f64; 3], [f64; 3]),
    out: &Path,
    target: Option<&PluginTarget>,
) -> anyhow::Result<Vec<PathBuf>> {
    let id = &project.vehicle.id;
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        bail!("the vehicle's ID names files and records: letters, digits and _ only");
    }
    let marked = project.wheels().count();
    if marked < 2 && !(marked == 0 && (project.is_boat() || project.is_rotorcraft())) {
        bail!("a vehicle needs two wheels or more (a boat or a helicopter none)");
    }
    let plugin = &project.vehicle.plugin;
    if target.is_none() && !(plugin.ends_with(".esp") || plugin.ends_with(".esl")) {
        bail!("the plugin's name ends in .esp or .esl");
    }
    let entry = project.entry(steering, screws, hinges, aims);
    // A surface's node sits on its hinge, a turret's on its ring and a gun's on its trunnion, not at the
    // middle of what they take.
    let mut middles = middles.clone();
    middles.extend(hinges.iter().map(|h| (h.node.clone(), h.pivot)));
    middles.extend(aims.iter().map(|a| (a.node.clone(), a.pivot)));
    let mut spec = project.spec(&middles);
    if marked == 0 {
        spec["nodes"] = hidden_wheels(&entry, bounds);
    }
    if project.is_tank() {
        tank_spec(project, &entry, &mut spec)?;
    }
    let turret = project.parts.iter().any(|p| p.tank == Some(TankPart::Turret) && p.name == TURRET);
    if turret && !aims.iter().any(|a| a.node == TURRET) {
        bail!("select the turret base so its pivot can be fitted");
    }
    if project.parts.iter().any(|p| p.tank == Some(TankPart::Gun)) {
        if !turret {
            bail!("the gun needs a turret. Select its rotating base and choose Turret");
        }
        let muzzle = aims.iter().find(|a| a.node == GUN).and_then(|a| a.muzzle).context("select the gun barrel so its muzzle can be fitted")?;
        spec["parents"][GUN] = json!(TURRET);
        spec["nodes"][MUZZLE] = json!({"at": muzzle, "under": GUN});
    }
    let spec = Spec::parse(&spec.to_string()).map_err(anyhow::Error::msg)?;
    let model = cut(source, &[], &spec).map_err(anyhow::Error::msg)?;
    let nif = out.join("Meshes/VehicleMaker").join(format!("{id}.nif"));
    let catalog = out.join("F4SE/Plugins/B21_Vehicles").join(format!("{id}.json"));
    let (esp, furn) = match target {
        Some(target) => (target.path.clone(), save_furn(target, project, bounds)?),
        None => {
            let esp = out.join(plugin);
            write_plugin(project, bounds, &esp)?;
            (esp, NEW_FURN)
        }
    };
    for path in [&nif, &catalog] {
        fs::create_dir_all(path.parent().expect("a parent"))?;
    }
    fs::write(&nif, model.bytes)?;
    let key = furn_key(&file_name(&esp), furn);
    crate::catalog::write(&catalog, &key, entry)?;
    let mounts = crate::points::mounts_path(&catalog);
    let wrote = crate::points::write(&mounts, &key, &project.points)?;
    Ok([nif, catalog, esp].into_iter().chain(wrote.then_some(mounts)).collect())
}

/// Each track's link is laid round its wheels instead of cut out as a part; each hidden physics wheel gets an
/// empty node at its road wheel's hub.
fn tank_spec(project: &Project, entry: &Value, spec: &mut Value) -> anyhow::Result<()> {
    let road = project.road_wheels();
    if road.len() > 16 {
        bail!("{} road wheels: B21_Vehicles' Havok vehicle takes at most 16 (8 a side)", road.len());
    }
    let wheels = entry["wheels"].as_array().map(Vec::as_slice).unwrap_or_default();
    if ![0, 1].iter().all(|axle| wheels.iter().any(|w| w["axle"] == json!(axle))) {
        bail!("a tank needs road wheels ahead of and behind its middle");
    }
    let mut nodes = serde_json::Map::new();
    for (node, centre, _, _) in &road {
        nodes.insert(track_wheel(node), json!({"at": centre}));
    }
    spec["nodes"] = Value::Object(nodes);
    let chains = project.chains();
    for (name, chain) in &chains {
        let pulleys = chain["pulleys"].as_array().map(Vec::len).unwrap_or_default();
        if pulleys < 2 {
            bail!("{name}: its tread needs two wheels or more on its side");
        }
        spec["boxes"].as_object_mut().expect("boxes").remove(name);
    }
    spec["chains"] = Value::Object(chains.into_iter().collect());
    Ok(())
}

/// Empty wheel nodes at the model's corners, front axle ahead, first of an axle on the left; a boat's touch
/// nothing, a helicopter's stand it on the ground, a radius over its bottom.
fn hidden_wheels(entry: &Value, (lo, hi): ([f64; 3], [f64; 3])) -> Value {
    let z = if entry.get("boat").is_some() {
        lo[2] + (hi[2] - lo[2]) / 4.0
    } else {
        lo[2] + entry["physics"]["wheel"]["radius"].as_f64().unwrap_or(0.3) * UNITS_PER_METRE
    };
    let mid = [0, 1].map(|k| (lo[k] + hi[k]) / 2.0);
    let half = [0, 1].map(|k| (hi[k] - lo[k]) / 2.0);
    let mut nodes = serde_json::Map::new();
    let mut seen = [0, 0];
    for wheel in entry["wheels"].as_array().into_iter().flatten() {
        let Some(node) = wheel["node"].as_str() else { continue };
        let axle = usize::from(wheel["axle"].as_u64() == Some(1));
        let side = if seen[axle] % 2 == 0 { -1.0 } else { 1.0 };
        seen[axle] += 1;
        let along = if axle == 0 { 0.75 } else { -0.75 };
        nodes.insert(node.into(), json!({"at": [mid[0] + side * half[0], mid[1] + along * half[1], z]}));
    }
    Value::Object(nodes)
}

/// A light plugin with the FURN at 000800; keywords and marker flags are the vanilla single-seat chair's, as
/// B21_Vehicles' own FURNs have them.
pub(crate) fn write_plugin(project: &Project, bounds: ([f64; 3], [f64; 3]), esp: &Path) -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let plugin = &project.vehicle.plugin;
    fs::write(
        dir.path().join("plugin.yaml"),
        format!(
            "format_version: 1\nplugin: {plugin}\ngame: fo4\nheader_size: 24\nheader:\n  version: 1.0\n  num_records: 0\n  next_object_id: \"000801\"\n  author: Vehicle Maker\n  description: \"{name} for B21_Vehicles\"\n  masters:\n  - Fallout4.esm\n  master_sizes:\n  - 0\n  overridden_forms: []\n  version_control: 0\n  flags:\n  - LightPlugin\n  extra_subrecords: []\n  form_version: 131\n",
            name = yaml_text(&project.vehicle.name),
        ),
    )?;
    let records = dir.path().join("records/FURN");
    fs::create_dir_all(&records)?;
    fs::write(records.join(format!("{} - 000800_{plugin}.yaml", project.vehicle.id)), furn_yaml(project, bounds, NEW_FURN))?;
    esp::mod_authoring::build_plugin(dir.path(), esp, "fo4", None, None).map_err(|e| anyhow::anyhow!("building {plugin}: {e}"))?;
    Ok(())
}

pub(crate) fn furn_yaml(project: &Project, (lo, hi): ([f64; 3], [f64; 3]), object_id: u32) -> String {
    let [x, y, z] = project.marker();
    let b = |v: f64, up: bool| if up { v.ceil() as i64 } else { v.floor() as i64 };
    let id = &project.vehicle.id;
    format!(
            r#"form_id: "{object_id:06X}"
form_version: 131
eid: {id}
fields:
- ObjectBounds:
    ObjectBoundsX1: {x1}
    ObjectBoundsY1: {y1}
    ObjectBoundsZ1: {z1}
    ObjectBoundsX2: {x2}
    ObjectBoundsY2: {y2}
    ObjectBoundsZ2: {z2}
- FULL: "{name}"
- MODL: VehicleMaker\{id}.nif
- KeywordCount: 2
- Keywords:
  - reference:
      plugin: Fallout4.esm
      object_id: "030BB2"
  - reference:
      plugin: Fallout4.esm
      object_id: "144A65"
- MarkerColorUnused:
    MarkerColorUnusedRed: 204
    MarkerColorUnusedGreen: 76
    MarkerColorUnusedBlue: 51
    MarkerColorUnusedUnknownByte4: 0
- FNAM: []
- ActiveMarkersFlags:
  - InteractionPoint0
  - HasModel
- WorkbenchData:
    BenchType: None
- MarkerParameters:
  - MarkerParametersOffsetX: {x}
    MarkerParametersOffsetY: {y}
    MarkerParametersOffsetZ: {z}
    MarkerParametersRotationZ: 0.0
    MarkerParametersEntryTypes:
    - Front
    - Rear
    - Right
    - Left
    - Other
    - Unused5
    - Unused6
    - Unused7
    MarkerParametersUnknownByte7: 255
    MarkerParametersUnknownByte8: 255
    MarkerParametersUnknownByte9: 255
"#,
            x1 = b(lo[0], false),
            y1 = b(lo[1], false),
            z1 = b(lo[2], false),
            x2 = b(hi[0], true),
            y2 = b(hi[1], true),
            z2 = b(hi[2], true),
            name = yaml_text(&project.vehicle.name),
    )
}

fn yaml_text(text: &str) -> String {
    text.replace('\\', "\\\\").replace('"', "\\\"")
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn an_fbx_source_keeps_its_vertices_with_tangents_and_scales_by_its_unit() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("q.fbx");
        let shape = fbx_native::ExportShape {
            name: "Body".into(),
            vertices: vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
            normals: Some(vec![[0.0, 0.0, 1.0]; 3]),
            uvs: Some(vec![[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]]),
            triangles: vec![[0, 1, 2]],
            material_name: "Paint".into(),
            ..Default::default()
        };
        fbx_native::write_fbx_file(&fbx_native::ExportScene { bones: vec![], shapes: vec![shape] }, fbx_native::FbxExportOptions::default(), &path).unwrap();
        let project = Project { source: path.to_string_lossy().into_owned(), ..Default::default() };
        let nif = NifFile::from_bytes(&source_bytes(&project).unwrap(), None).unwrap();
        let vertices = nif.blocks.iter().find(|b| b.type_name == "BSTriShape").unwrap().vertex_data().into_owned();
        assert_eq!(vertices.len(), 3);
        assert!(matches!(&vertices[1], NifValue::Struct(f) if f.contains_key("Vertex") && f.contains_key("Tangent")), "{:?}", vertices[1]);
        assert!((fbx_game_scale(&path).unwrap() - UNITS_PER_METRE / 100.0).abs() < 1e-9, "a file without a unit is in centimetres");
    }
    use nif_core::vehicle_cut::PreviewShape;

    #[test]
    fn the_blender_fbx_holds_the_kept_model_and_a_bone_for_each_node_and_point() {
        let shape = PreviewShape {
            name: "Body".into(),
            positions: vec![[0.0, 0.0, 0.0], [10.0, 0.0, 0.0], [0.0, 10.0, 0.0], [0.0, 0.0, 10.0]],
            triangles: vec![[0, 1, 2], [0, 1, 3]],
            part: vec![None, None],
            dropped: vec![false, true],
        };
        let preview = Preview { parts: Vec::new(), shapes: vec![shape], nif: NifFile::new("fo4") };
        let bytes = blender_fbx(&preview, &[("WheelFL".into(), [-70.0, 140.0, 28.0])], &[("RoofGun".into(), [0.0, -26.0, 120.0], 180.0, 0.85)]).unwrap();
        let meshes = fbx_native::extract_fbx_meshes_from_bytes(&bytes, true).unwrap();
        assert_eq!((meshes.len(), meshes[0].triangles.len()), (1, 1), "the deleted triangle stays out");
        for name in ["WheelFL", "RoofGun"] {
            assert!(bytes.windows(name.len()).any(|w| w == name.as_bytes()), "{name} is a bone");
        }
    }

    fn boat_nif() -> Vec<u8> {
        boxes_nif(&[([0.0, 0.0, 30.0], [60.0, 200.0, 30.0]), ([0.0, -210.0, 10.0], [10.0, 2.0, 10.0])])
    }

    /// One shape of boxes, each (centre, half size).
    pub(crate) fn boxes_nif(boxes: &[([f32; 3], [f32; 3])]) -> Vec<u8> {
        let mut points = Vec::new();
        let mut faces = Vec::new();
        for &(c, h) in boxes {
            let first = points.len();
            points.extend((0..8).map(|k| [0, 1, 2].map(|a| c[a] + if k >> a & 1 == 1 { h[a] } else { -h[a] })));
            let quads = [[0, 1, 3], [0, 3, 2], [4, 6, 7], [4, 7, 5], [0, 4, 5], [0, 5, 1], [2, 3, 7], [2, 7, 6], [0, 2, 6], [0, 6, 4], [1, 5, 7], [1, 7, 3]];
            faces.extend(quads.map(|f: [usize; 3]| f.map(|i| i + first)));
        }
        let vertex = |p: [f32; 3]| {
            NifValue::Struct(IndexMap::from([
                ("Vertex".to_string(), NifValue::Vec3(p)),
                ("Unused W".to_string(), NifValue::UInt(0)),
                ("UV".to_string(), NifValue::Struct(IndexMap::from([("u".to_string(), NifValue::Float(0.0)), ("v".to_string(), NifValue::Float(0.0))]))),
                ("Normal".to_string(), NifValue::Vec3([0.0, 0.0, 1.0])),
                ("Bitangent Y".to_string(), NifValue::Float(0.0)),
            ]))
        };
        let triangle = |f: &[usize; 3]| NifValue::Struct(["v1", "v2", "v3"].iter().zip(f).map(|(k, &i)| (k.to_string(), NifValue::UInt(i as u64))).collect());
        let mut nif = NifFile::new("fo4");
        let shape = nif.add_block(
            "BSTriShape",
            Some(IndexMap::from([
                ("Name".to_string(), NifValue::String("Hull".into())),
                ("Translation".to_string(), NifValue::Vec3([0.0; 3])),
                ("Rotation".to_string(), NifValue::Matrix33([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]])),
                ("Scale".to_string(), NifValue::Float(1.0)),
                ("Shader Property".to_string(), NifValue::Ref(-1)),
                ("Alpha Property".to_string(), NifValue::Ref(-1)),
                ("Skin".to_string(), NifValue::Ref(-1)),
                ("Vertex Desc".to_string(), NifValue::Int(193_514_046_685_700)),
                ("Num Triangles".to_string(), NifValue::UInt(faces.len() as u64)),
                ("Num Vertices".to_string(), NifValue::UInt(points.len() as u64)),
                ("Data Size".to_string(), NifValue::UInt(0)),
                ("Vertex Data".to_string(), NifValue::Array(points.into_iter().map(vertex).collect())),
                ("Triangles".to_string(), NifValue::Array(faces.iter().map(triangle).collect())),
            ])),
        );
        let bsx = nif.add_block(
            "BSXFlags",
            Some(IndexMap::from([("Name".to_string(), NifValue::String("BSX".into())), ("Integer Data".to_string(), NifValue::UInt(642))])),
        );
        nif.blocks[0].set_field("Num Extra Data List", NifValue::UInt(1));
        nif.blocks[0].set_field("Extra Data List", NifValue::Array(vec![NifValue::Ref(bsx as i32)]));
        nif.blocks[0].set_field("Num Children", NifValue::UInt(1));
        nif.blocks[0].set_field("Children", NifValue::Array(vec![NifValue::Ref(shape as i32)]));
        nif.to_bytes().unwrap()
    }

    #[test]
    fn a_boat_exports_with_no_wheels_marked_and_its_screw_spins() {
        use crate::project::{Part, Preset, Region, ScrewMark};
        let mut project = Project::default();
        project.vehicle.preset = Preset::Boat;
        project.vehicle.entry = Preset::Boat.template();
        project.seat = Some([0.0, 0.0, 70.0]);
        let screw = project.next_screw_name();
        project.parts.push(Part { screw: Some(ScrewMark::default()), ..Part::new(screw.clone(), Region::Ball { centre: [0.0, -210.0, 10.0], radius: 16.0 }) });
        let screws = [Screw { node: screw.clone(), hub: [0.0, -210.0, 10.0], axis: [0.0, 1.0, 0.0] }];
        let dir = tempfile::tempdir().unwrap();
        let bounds = ([-60.0, -212.0, 0.0], [60.0, 200.0, 60.0]);
        let written = export(&project, &boat_nif(), &Middles::new(), None, &screws, &[], &[], bounds, dir.path(), None).unwrap();
        assert!(written.iter().all(|p| p.exists()), "{written:?}");

        let nodes = crate::catalog::node_names(&fs::read(&written[0]).unwrap());
        for node in [screw.as_str(), "BoatWheelFL", "BoatWheelRR"] {
            assert!(nodes.iter().any(|n| n == node), "{node} not in {nodes:?}");
        }
        let catalog: Value = serde_json::from_str(&fs::read_to_string(&written[1]).unwrap()).unwrap();
        let entry = catalog["vehicles"].as_object().unwrap().values().next().unwrap();
        assert_eq!(entry["boat"]["propeller_spin"], json!({"nodes": ["B21Veh_Propeller"], "axis": [0.0, 1.0, 0.0], "rpm": 300.0}));
        assert_eq!(entry["boat"]["propeller"], json!([0.0, -210.0, 10.0]));
        assert_eq!(entry["wheels"].as_array().unwrap().len(), 4);

        project.vehicle.entry.as_object_mut().unwrap().remove("boat");
        assert!(export(&project, &boat_nif(), &Middles::new(), None, &[], &[], &[], bounds, dir.path(), None).is_err(), "a car still needs wheels");
    }

    /// What B21_Vehicles' VehicleRules.h refuses an entry for or quietly leaves off, for the keys the maker writes.
    fn check_rules(entry: &Value) {
        let wheels = entry["wheels"].as_array().expect("wheels");
        assert!(wheels.len() >= 2 && [0, 1].iter().all(|a| wheels.iter().any(|w| w["axle"] == json!(a))), "two axles: {wheels:?}");
        assert!(wheels.iter().all(|w| w["node"].as_str().is_some_and(|n| !n.is_empty())));
        assert!(entry["physics"]["chassis"]["mass"].as_f64().unwrap() > 0.0);
        let turns = |part: &Value| part["node"].as_str().is_some_and(|n| !n.is_empty()) && vec_len(&part["axis"]) > 1e-3 && part["deg"].as_f64().is_some();
        let spins = |group: &Value| vec_len(&group["axis"]) > 1e-3 && group["rpm"].as_f64().unwrap_or(0.0) > 0.0 && group["nodes"].as_array().is_some_and(|n| !n.is_empty());
        if let Some(plane) = entry.get("plane") {
            assert!(entry.get("rotor").is_none() && entry.get("hover").is_none());
            for group in ["flaps", "ailerons", "elevators", "rudders"] {
                assert!(plane[group]["seconds"].as_f64().unwrap() > 0.0, "{group}");
                assert!(plane[group]["parts"].as_array().into_iter().flatten().all(turns), "{group}: {}", plane[group]);
            }
            let f = &plane["flight"];
            let n = |k: &str| f[k].as_f64().unwrap();
            assert!(n("stall_kmh") > 0.0 && n("top_speed_kmh") > n("stall_kmh") && n("thrust") > 0.0 && n("roll_deg_per_s") > 0.0 && n("pitch_deg_per_s") > 0.0);
            assert!(spins(&plane["propeller"]), "{}", plane["propeller"]);
        }
        // A tank: at most 16 physics wheels; tracks with a node, a radius and one or two wheels; chains of
        // 1-99 links round two or more pulleys.
        if entry["skid_steer"] == json!(true) {
            let names: Vec<&str> = wheels.iter().filter_map(|w| w["node"].as_str()).collect();
            assert!(names.len() <= 16);
            for track in entry["tracks"].as_array().expect("tracks") {
                assert!(track["node"].as_str().is_some_and(|n| !n.is_empty()) && track["radius"].as_f64().unwrap() > 0.0, "{track}");
                if let Some(on) = track.get("wheels") {
                    let on = on.as_array().unwrap();
                    assert!((1..=2).contains(&on.len()) && on.iter().all(|w| names.contains(&w.as_str().unwrap())), "{track}");
                }
            }
            for chain in entry["chains"].as_array().expect("chains") {
                let count = chain["count"].as_f64().unwrap();
                assert!(chain["node"].as_str().is_some_and(|n| !n.is_empty()) && count > 0.0 && count < 100.0 && chain["x"].is_number(), "{chain}");
                let pulleys = chain["pulleys"].as_array().unwrap();
                assert!(pulleys.len() >= 2);
                let yzr: Vec<[f64; 3]> = pulleys
                    .iter()
                    .map(|p| {
                        let p = p.as_array().unwrap();
                        assert!(p.len() == 3 || (p.len() == 4 && names.contains(&p[3].as_str().unwrap())), "{p:?}");
                        [0, 1, 2].map(|k| p[k].as_f64().unwrap())
                    })
                    .collect();
                assert!(yzr[0][0] > yzr[yzr.len() - 1][0], "listed from the front: {yzr:?}");
                for i in 0..yzr.len() {
                    let (a, b) = (yzr[(i + yzr.len() - 1) % yzr.len()], yzr[i]);
                    assert!(b[2] > 0.0 && (b[0] - a[0]).hypot(b[1] - a[1]) > (b[2] - a[2]).abs(), "{a:?} {b:?}");
                }
            }
            assert!(entry["weapon"].as_str().unwrap().contains(".esm|"));
            assert!(entry["turret"]["muzzles"].as_array().unwrap().iter().all(|m| m["node"].as_str().is_some_and(|n| !n.is_empty())));
        }
        if let Some(rotor) = entry.get("rotor") {
            let f = &rotor["flight"];
            assert!(["cruise_kmh", "climb", "sink", "turn_deg_per_s"].iter().all(|k| f[k].as_f64().unwrap() > 0.0));
            assert!(rotor["rotors"]["rpm"].as_f64().unwrap() > 0.0);
            assert!(rotor["rotors"]["nodes"].as_array().unwrap().iter().all(|r| r["node"].as_str().is_some() && vec_len(&r["axis"]) > 1e-3));
        }
    }

    fn vec_len(v: &Value) -> f64 {
        v.as_array().map(|a| a.iter().filter_map(Value::as_f64).map(|c| c * c).sum::<f64>().sqrt()).unwrap_or(0.0)
    }

    /// The exported catalog's one entry, and the NIF's node translations by name.
    pub(crate) fn exported(written: &[PathBuf]) -> (Value, std::collections::HashMap<String, [f32; 3]>) {
        let catalog: Value = serde_json::from_str(&fs::read_to_string(&written[1]).unwrap()).unwrap();
        let entry = catalog["vehicles"].as_object().unwrap().values().next().unwrap().clone();
        let nif = NifFile::from_bytes(&fs::read(&written[0]).unwrap(), None).unwrap();
        let nodes = nif
            .blocks
            .iter()
            .filter(|b| b.type_name.ends_with("Node"))
            .filter_map(|b| match (b.get_field("Name"), b.get_field("Translation")) {
                (Some(NifValue::String(name)), Some(NifValue::Struct(t))) => {
                    let c = |k: &str| match t.get(k) {
                        Some(NifValue::Float(v)) => *v as f32,
                        _ => f32::NAN,
                    };
                    Some((name.clone(), [c("x"), c("y"), c("z")]))
                }
                (Some(NifValue::String(name)), Some(NifValue::Vec3(t))) => Some((name.clone(), *t)),
                _ => None,
            })
            .collect();
        (entry, nodes)
    }

    fn near(a: [f32; 3], b: [f64; 3]) -> bool {
        a.iter().zip(b).all(|(a, b)| (f64::from(*a) - b).abs() < 0.01)
    }

    #[test]
    fn a_plane_exports_its_propeller_and_its_surfaces_on_their_hinges() {
        use crate::project::{Part, Preset, Region, ScrewMark, Surface, SurfaceMark};
        let mut project = Project::default();
        project.vehicle.preset = Preset::Plane;
        project.vehicle.entry = Preset::Plane.template();
        project.seat = Some([0.0, 50.0, 90.0]);
        let wheel = |name: &str, x: f64, y: f64| Part::new(name.into(), Region::Wheel { centre: [x, y, 20.0], radius: 20.0, width: 10.0 });
        let block = |name: &str, lo: [f64; 3], hi: [f64; 3], surface: Option<Surface>| Part {
            surface: surface.map(|kind| SurfaceMark { kind, flip: false }),
            ..Part::new(name.into(), Region::Box { boxes: vec![[lo[0] - 1.0, hi[0] + 1.0, lo[1] - 1.0, hi[1] + 1.0, lo[2] - 1.0, hi[2] + 1.0]] })
        };
        let prop = project.next_screw_name();
        project.parts = vec![
            wheel("WheelN", 0.0, 150.0),
            wheel("WheelL", -80.0, -20.0),
            wheel("WheelR", 80.0, -20.0),
            Part { pivot: Some([0.0, 262.0, 80.0]), screw: Some(ScrewMark::default()), ..block(&prop, [-40.0, 258.0, 40.0], [40.0, 266.0, 120.0], None) },
            block("AileronL", [-400.0, -10.0, 95.0], [-250.0, 10.0, 105.0], Some(Surface::Aileron)),
            block("AileronR", [250.0, -10.0, 95.0], [400.0, 10.0, 105.0], Some(Surface::Aileron)),
            block("Rudder", [-5.0, -330.0, 100.0], [5.0, -300.0, 220.0], Some(Surface::Rudder)),
        ];
        let screws = [Screw { node: prop.clone(), hub: [0.0, 262.0, 80.0], axis: [0.0, 1.0, 0.0] }];
        let hinges = [
            Hinge { node: "AileronL".into(), kind: Surface::Aileron, pivot: [-325.0, 10.0, 100.0], axis: [1.0, 0.0, 0.0] },
            Hinge { node: "AileronR".into(), kind: Surface::Aileron, pivot: [325.0, 10.0, 100.0], axis: [1.0, 0.0, 0.0] },
            Hinge { node: "Rudder".into(), kind: Surface::Rudder, pivot: [0.0, -300.0, 160.0], axis: [0.0, 0.0, 1.0] },
        ];
        let source = boxes_nif(&[
            ([0.0, 0.0, 80.0], [40.0, 250.0, 40.0]),
            ([-325.0, 0.0, 100.0], [75.0, 10.0, 5.0]),
            ([325.0, 0.0, 100.0], [75.0, 10.0, 5.0]),
            ([0.0, -315.0, 160.0], [5.0, 15.0, 60.0]),
            ([0.0, 262.0, 80.0], [40.0, 4.0, 40.0]),
            ([0.0, 150.0, 20.0], [5.0, 12.0, 12.0]),
            ([-80.0, -20.0, 20.0], [5.0, 12.0, 12.0]),
            ([80.0, -20.0, 20.0], [5.0, 12.0, 12.0]),
        ]);
        let dir = tempfile::tempdir().unwrap();
        let bounds = ([-400.0, -330.0, 0.0], [400.0, 266.0, 220.0]);
        let written = export(&project, &source, &Middles::new(), None, &screws, &hinges, &[], bounds, dir.path(), None).unwrap();
        assert!(written.iter().all(|p| p.exists()), "{written:?}");
        assert!(fs::read(&written[2]).unwrap().windows(4).any(|w| w == b"FURN"));

        let (entry, nodes) = exported(&written);
        check_rules(&entry);
        for hinge in &hinges {
            let at = nodes.get(&hinge.node).unwrap_or_else(|| panic!("{} not in {nodes:?}", hinge.node));
            assert!(near(*at, hinge.pivot), "{}: {at:?} is not on its hinge {:?}", hinge.node, hinge.pivot);
        }
        assert!(nodes.contains_key(&prop) && nodes.contains_key("WheelN"));
        let plane = &entry["plane"];
        assert_eq!(plane["propeller"], json!({"axis": [0.0, 1.0, 0.0], "rpm": 700, "nodes": [prop]}));
        assert_eq!(
            plane["ailerons"],
            json!({"seconds": 0.4, "parts": [{"node": "AileronL", "axis": [1.0, 0.0, 0.0], "deg": 18.0}, {"node": "AileronR", "axis": [1.0, 0.0, 0.0], "deg": -18.0}]})
        );
        assert_eq!(plane["rudders"]["parts"], json!([{"node": "Rudder", "axis": [0.0, 0.0, 1.0], "deg": 22.0}]));
        assert!(plane["flaps"].get("parts").is_none(), "no flap marked: {}", plane["flaps"]);
    }

    #[test]
    fn a_helicopter_on_skids_stands_on_hidden_wheels_and_spins_each_rotor_about_its_own_axis() {
        use crate::project::{Part, Preset, Region, ScrewMark};
        let mut project = Project::default();
        project.vehicle.preset = Preset::Helicopter;
        project.vehicle.entry = Preset::Helicopter.template();
        project.seat = Some([0.0, 60.0, 70.0]);
        let ball = |name: &str, centre: [f64; 3], radius: f64| Part { pivot: Some(centre), screw: Some(ScrewMark::default()), ..Part::new(name.into(), Region::Ball { centre, radius }) };
        let (main, tail) = (project.next_screw_name(), "TailRotor");
        project.parts.push(ball(&main, [0.0, 0.0, 400.0], 290.0));
        project.parts.push(ball(tail, [10.0, -380.0, 120.0], 50.0));
        assert_eq!(project.next_screw_name(), "Rotor");
        let screws = [
            Screw { node: main.clone(), hub: [0.0, 0.0, 400.0], axis: [0.0, 0.0, 1.0] },
            Screw { node: tail.into(), hub: [10.0, -380.0, 120.0], axis: [1.0, 0.0, 0.0] },
        ];
        let source = boxes_nif(&[
            ([0.0, 0.0, 80.0], [60.0, 150.0, 60.0]),
            ([0.0, 0.0, 400.0], [200.0, 200.0, 2.0]),
            ([10.0, -380.0, 120.0], [2.0, 30.0, 30.0]),
        ]);
        let dir = tempfile::tempdir().unwrap();
        let bounds = ([-200.0, -410.0, 20.0], [200.0, 200.0, 402.0]);
        let written = export(&project, &source, &Middles::new(), None, &screws, &[], &[], bounds, dir.path(), None).unwrap();
        let (entry, nodes) = exported(&written);
        check_rules(&entry);
        assert_eq!(
            entry["rotor"]["rotors"],
            json!({"rpm": 290, "nodes": [{"node": "MainRotor", "axis": [0.0, 0.0, 1.0]}, {"node": "TailRotor", "axis": [1.0, 0.0, 0.0]}]})
        );
        assert!(entry.get("boat").is_none() && entry.get("plane").is_none());
        let wheels: Vec<&str> = entry["wheels"].as_array().unwrap().iter().filter_map(|w| w["node"].as_str()).collect();
        assert_eq!(wheels, ["SkidWheelFL", "SkidWheelFR", "SkidWheelRL", "SkidWheelRR"]);
        for wheel in wheels {
            let at = nodes.get(wheel).unwrap_or_else(|| panic!("{wheel} not in {nodes:?}"));
            assert!((f64::from(at[2]) - (20.0 + 0.296 * 70.0)).abs() < 0.01, "{wheel} at {at:?}: a wheel's radius over the skids");
        }
        assert!(nodes.contains_key("MainRotor") && nodes.contains_key("TailRotor"));
    }

    #[test]
    fn a_tank_rides_hidden_wheels_under_its_road_wheels_lays_its_treads_and_aims_its_gun() {
        use crate::project::{Part, Preset, Region, TankPart};
        let mut project = Project::default();
        project.vehicle.preset = Preset::Tank;
        project.vehicle.entry = Preset::Tank.template();
        project.seat = Some([0.0, 0.0, 100.0]);
        let part = |name: &str, region: Region, tank: Option<TankPart>| Part { tank, ..Part::new(name.into(), region) };
        let wheel = |name: &str, x: f64, y: f64, z: f64, radius: f64| part(name, Region::Wheel { centre: [x, y, z], radius, width: 10.0 }, None);
        let mut source = vec![([0.0, 0.0, 70.0], [60.0, 150.0, 30.0]), ([0.0, -1.0, 115.0], [40.0, 39.0, 15.0]), ([0.0, 90.0, 118.0], [3.0, 50.0, 3.0])];
        for (side, x) in [("L", -80.0), ("R", 80.0)] {
            for (k, y) in [80.0, 0.0, -80.0].into_iter().enumerate() {
                project.parts.push(wheel(&format!("Wheel{side}{}", k + 1), x, y, 20.0, 18.0));
                source.push(([x as f32, y as f32, 20.0], [5.0, 12.0, 12.0]));
            }
            project.parts.push(wheel(&format!("Sprocket{side}"), x, 130.0, 40.0, 14.0));
            project.parts.push(wheel(&format!("Idler{side}"), x, -130.0, 40.0, 14.0));
            source.extend([([x as f32, 130.0, 40.0], [5.0, 9.0, 9.0]), ([x as f32, -130.0, 40.0], [5.0, 9.0, 9.0]), ([x as f32, 40.0, 0.0], [6.0, 5.0, 2.0])]);
            project.parts.push(part(&format!("Track{side}"), Region::Box { boxes: vec![[x - 7.0, x + 7.0, 34.0, 46.0, -3.0, 3.0]] }, Some(TankPart::Track)));
        }
        project.parts.push(part(TURRET, Region::Box { boxes: vec![[-41.0, 41.0, -41.0, 39.0, 99.0, 131.0]] }, Some(TankPart::Turret)));
        project.parts.push(part(GUN, Region::Box { boxes: vec![[-4.0, 4.0, 39.0, 141.0, 114.0, 122.0]] }, Some(TankPart::Gun)));
        let aims = [
            Aim { node: TURRET.into(), pivot: [0.0, 0.0, 100.0], muzzle: None },
            Aim { node: GUN.into(), pivot: [0.0, 40.0, 118.0], muzzle: Some([0.0, 140.0, 118.0]) },
        ];
        let dir = tempfile::tempdir().unwrap();
        let bounds = ([-85.0, -150.0, -2.0], [85.0, 150.0, 130.0]);
        let written = export(&project, &boxes_nif(&source), &Middles::new(), None, &[], &[], &aims, bounds, dir.path(), None).unwrap();
        assert!(written.iter().all(|p| p.exists()) && fs::read(&written[2]).unwrap().windows(4).any(|w| w == b"FURN"));

        let (entry, nodes) = exported(&written);
        check_rules(&entry);
        let wheels = entry["wheels"].as_array().unwrap();
        assert_eq!(wheels.len(), 6, "a physics wheel under each road wheel, none under the sprockets: {wheels:?}");
        assert_eq!(wheels[0], json!({"node": "TrackWheelL1", "axle": 0}));
        assert_eq!(wheels[2], json!({"node": "TrackWheelL3", "axle": 1, "handbrake": true}));
        assert_eq!(entry["physics"]["wheel"]["radius"], json!(0.343), "down to the tread's bottom: 18 + 6");
        let tracks = entry["tracks"].as_array().unwrap();
        assert_eq!(tracks.len(), 10);
        assert!(tracks.contains(&json!({"node": "WheelL1", "radius": 18.0, "wheels": ["TrackWheelL1"]})));
        assert!(tracks.contains(&json!({"node": "SprocketL", "radius": 17.0})), "a sprocket turns with the links' middles");
        let chain = &entry["chains"][0];
        assert_eq!(chain["node"], json!("TrackL"));
        assert_eq!(chain["x"], json!(-80.0));
        assert_eq!(
            chain["pulleys"],
            json!([[130.0, 40.0, 17.0], [80.0, 20.0, 21.0, "TrackWheelL1"], [0.0, 20.0, 21.0, "TrackWheelL2"], [-80.0, 20.0, 21.0, "TrackWheelL3"], [-130.0, 40.0, 17.0]])
        );
        assert_eq!(entry["turret"]["muzzles"], json!([{"node": MUZZLE, "recoil": GUN, "travel": 20.0}]));
        assert_eq!(entry["weapon"], json!("Fallout4.esm|0CA0B0"));

        let count = chain["count"].as_u64().unwrap() as usize;
        assert!(count > 20, "{count} links");
        for k in 0..count {
            assert!(nodes.contains_key(&format!("TrackL{k:02}")) && nodes.contains_key(&format!("TrackR{k:02}")), "link {k} of {count}");
        }
        assert!(!nodes.contains_key("TrackL"), "a link is laid round its loop, not cut out as a part");
        assert!(near(nodes["TrackWheelL1"], [-80.0, 80.0, 20.0]) && near(nodes["WheelR3"], [80.0, -80.0, 20.0]));
        // Under its parent: the turret on its ring, the gun on its trunnion over it, the muzzle at the gun's tip.
        assert!(near(nodes[TURRET], [0.0, 0.0, 100.0]) && near(nodes[GUN], [0.0, 40.0, 18.0]) && near(nodes[MUZZLE], [0.0, 100.0, 0.0]), "{nodes:?}");

        project.parts.retain(|p| p.name != TURRET);
        assert!(export(&project, &boxes_nif(&source), &Middles::new(), None, &[], &[], &aims, bounds, dir.path(), None).is_err(), "a gun needs its turret");
    }
}

