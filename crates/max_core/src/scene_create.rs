//! "Create" actions of the Scene tab: new lag bone, lightning, particle, light and camera setups as
//! the same props import produces, block layout taken from vanilla examples (brahmin pack lag bone,
//! `effects/lasersmallbeamltblue.nif`, `effects/rain/rain_rainsplashground_generica.nif`).

use std::ffi::{CStr, CString, c_char};

use serde_json::{Value, json};

use crate::scene_fields::{get, props_of, put};

const FLT_MAX: f64 = 3.4028234663852886e38;
const LIGHTNING: &str = "BSProceduralLightningController";

fn shift_refs(value: &mut Value, from: u64, by: u64) {
    match value {
        Value::Object(map) => {
            if let Some(b) = map.get_mut("$b") {
                if b.as_u64().is_some_and(|k| k >= from) {
                    *b = json!(b.as_u64().unwrap_or(0) + by);
                }
            }
            map.values_mut().for_each(|v| shift_refs(v, from, by));
        }
        Value::Array(items) => items.iter_mut().for_each(|v| shift_refs(v, from, by)),
        _ => {}
    }
}

/// Adds a controller to the node's `controllers` chain; `extra` are the blocks only it refers to,
/// addressed by `$b` from the end of the new list (`extra[i]` = `{"$b": first_extra + i}`).
fn add_controller(buffer: &str, controller: impl FnOnce(u64) -> Value, extra: Vec<Value>) -> Result<String, String> {
    let props = props_of(buffer);
    let mut doc: Value = get(&props, "controllers").map_or(Ok(json!({"chain":0,"blocks":[]})), |t| serde_json::from_str(t).map_err(|e| e.to_string()))?;
    let chain = doc["chain"].as_u64().unwrap_or(0);
    let blocks = doc["blocks"].as_array_mut().ok_or("controllers: no blocks")?;
    let new_type = |v: &Value| v["$type"].as_str().unwrap_or_default().to_string();
    let built = controller(blocks.len() as u64 + 1);
    let kind = new_type(&built);
    if blocks.iter().any(|b| b["$type"] == kind.as_str()) {
        return Err(format!("this node already has a {kind}"));
    }
    blocks.iter_mut().for_each(|b| shift_refs(b, chain, 1));
    blocks.insert(chain as usize, built);
    blocks.extend(extra);
    doc["chain"] = json!(chain + 1);
    Ok(put(buffer, "controllers", Some(&doc.to_string())))
}

fn lag_bone(buffer: &str) -> Result<String, String> {
    add_controller(
        buffer,
        |_| json!({"$type":"BSLagBoneController","Flags":76,"Frequency":1.0,"Phase":0.0,"Start Time":FLT_MAX,"Stop Time":-FLT_MAX,"Target":{"$owner":0},"Linear Velocity":10.0,"Linear Rotation":0.0,"Maximum Distance":5.0}),
        Vec::new(),
    )
}

fn lightning(buffer: &str, shape: &str) -> Result<String, String> {
    let none = || json!({"$ref":-1});
    add_controller(
        buffer,
        |first_extra| {
            json!({"$type":LIGHTNING,"Flags":108,"Frequency":1.0,"Phase":0.0,"Start Time":0.0,"Stop Time":1.0,"Target":{"$owner":0},
                "Interpolator 1: Generation":{"$b":first_extra},"Interpolator 2: Mutation":none(),"Interpolator 3: Subdivision":none(),"Interpolator 4: Num Branches":none(),
                "Interpolator 5: Num Branches Var":none(),"Interpolator 6: Length":none(),"Interpolator 7: Length Var":none(),"Interpolator 8: Width":none(),"Interpolator 9: Arc Offset":none(),
                "Subdivisions":6,"Num Branches":0,"Num Branches Variation":0,"Length":512.0,"Length Variation":0.0,"Width":5.0,"Child Width Mult":0.15000000596046448,"Arc Offset":0.20000000298023224,
                "Fade Main Bolt":0,"Fade Child Bolts":0,"Animate Arc Offset":1,"Shader Property":{"$shader":{"$node":shape}}})
        },
        vec![json!({"$type":"NiBlendBoolInterpolator","Flags":1,"Array Size":2,"Weight Threshold":0.0,"Value":2})],
    )
}

/// Vanilla lightning hangs its bolts on an empty BSTriShape carrying the effect shader.
fn lightning_shape() -> String {
    "nif_type=BSTriShape\r\nnif_flags=15\r\nshader=BSEffectShaderProperty\r\nshader_flags=3221225488,16\r\nempty_shape=0,0;0,0,0,0".to_string()
}

/// The sequence that runs the bolt: a Generation signal (timeline bool, constantly on) on `node`'s controller.
fn lightning_sequence(root_buffer: &str, node: &str, sequence: &str) -> Result<String, String> {
    let key = format!("sequence_controllers:{sequence}");
    let props = props_of(root_buffer);
    let mut doc: Value = get(&props, &key).map_or(Ok(json!({"controlled":[],"blocks":[]})), |t| serde_json::from_str(t).map_err(|e| e.to_string()))?;
    let at = doc["blocks"].as_array().map_or(0, Vec::len);
    let entry = json!({"Interpolator":{"$b":at},"Controller":{"$ctrl":{"at":{"$node":node},"prop":"controllers","i":0}},"Priority":0,"Node Name":node,"Property Type":null,"Controller Type":LIGHTNING,"Controller ID":"ProcLightningController","Interpolator ID":"Generation"});
    doc["controlled"].as_array_mut().ok_or("no controlled list")?.push(entry);
    doc["blocks"].as_array_mut().ok_or("no blocks list")?.push(json!({"$type":"NiBoolTimelineInterpolator","Value":1,"Data":{"$ref":-1}}));
    Ok(put(root_buffer, &key, Some(&doc.to_string())))
}

/// A NiParticleSystem's props: emits from the node named `emitter`, its parent in the vanilla layout.
fn particles(emitter: &str) -> String {
    let controllers = json!({"chain":2,"blocks":[
        {"$type":"NiPSysEmitterCtlr","Flags":72,"Frequency":1.0,"Phase":0.0,"Start Time":0.0,"Stop Time":5.0,"Target":{"$owner":0},"Interpolator":{"$b":2},"Modifier Name":"NiPSysBoxEmitter:0","Visibility Interpolator":{"$b":3}},
        {"$type":"NiPSysUpdateCtlr","Flags":76,"Frequency":1.0,"Phase":0.0,"Start Time":0.0,"Stop Time":0.0,"Target":{"$owner":0}},
        {"$type":"NiFloatInterpolator","Value":20.0,"Data":{"$ref":-1}},
        {"$type":"NiBoolInterpolator","Value":2,"Data":{"$b":4}},
        {"$type":"NiBoolData","Data":{"Num Keys":2,"Interpolation":5,"Keys":[{"Time":0.0,"Value":1},{"Time":5.0,"Value":1}]}}
    ]});
    let modifier = |kind: &str, name: &str, order: u64, rest: Value| {
        let mut block = json!({"$type":kind,"Name":name,"Order":order,"Target":{"$owner":0},"Active":1});
        block.as_object_mut().expect("object").extend(rest.as_object().cloned().unwrap_or_default());
        block
    };
    let system_data = json!({"$type":"NiPSysData","Group ID":0,"BS Max Vertices":256,"Keep Flags":0,"Compress Flags":0,"Has Vertices":1,"Vertices":[],"BS Data Flags":0,"Material CRC":0,"Has Normals":0,
        "Bounding Sphere":{"Center":{"x":0.0,"y":0.0,"z":0.0},"Radius":0.0},"Has Vertex Colors":1,"Vertex Colors":[],"UV Sets":[],"Consistency Flags":0,"Additional Data":{"$ref":-1},
        "Has Radii":1,"Num Active":0,"Has Sizes":1,"Has Rotations":0,"Has Rotation Angles":0,"Has Rotation Axes":0,"Has Texture Indices":1,"Num Subtexture Offsets":1,
        "Subtexture Offsets":[{"x":0.0,"y":1.0,"z":0.0,"w":1.0}],"Aspect Ratio":1.0,"Aspect Flags":0,"Speed to Aspect Aspect 2":0.0,"Speed to Aspect Speed 1":0.0,"Speed to Aspect Speed 2":0.0,"Has Rotation Speeds":0});
    let blocks = vec![
        system_data,
        modifier("NiPSysAgeDeathModifier", "NiPSysAgeDeath:2", 0, json!({"Spawn on Death":0,"Spawn Modifier":{"$b":4}})),
        modifier("BSPSysLODModifier", "BSPSysLODModifier:6", 1, json!({"LOD Begin Distance":0.10000000149011612,"LOD End Distance":0.699999988079071,"End Emit Scale":0.20000000298023224,"End Size":1.0})),
        modifier("NiPSysBoxEmitter", "NiPSysBoxEmitter:0", 1000, json!({"Speed":10.0,"Speed Variation":0.0,"Declination":0.0,"Declination Variation":3.1415927410125732,"Planar Angle":0.0,"Planar Angle Variation":6.2831854820251465,
            "Initial Color":{"r":1.0,"g":1.0,"b":1.0,"a":1.0},"Initial Radius":4.0,"Radius Variation":2.0,"Life Span":1.0,"Life Span Variation":0.25,"Emitter Object":{"$node":emitter},"Width":32.0,"Height":32.0,"Depth":1.0})),
        modifier("NiPSysSpawnModifier", "NiPSysSpawnModifier:1", 1000, json!({"Num Spawn Generations":0,"Percentage Spawned":1.0,"Min Num to Spawn":1,"Max Num to Spawn":1,"Spawn Speed Variation":0.0,"Spawn Dir Variation":0.0,"Life Span":1.0,"Life Span Variation":0.25})),
        modifier("BSPSysSimpleColorModifier", "BSPSysSimpleColorModifier:3", 3000, json!({"Fade In Percent":0.1,"Fade Out Percent":0.9,"Color 1 End Percent":0.0,"Color 1 Start Percent":0.0,"Color 2 End Percent":0.0,"Color 2 Start Percent":0.0,
            "Colors":[{"r":1.0,"g":1.0,"b":1.0,"a":0.0},{"r":1.0,"g":1.0,"b":1.0,"a":1.0},{"r":1.0,"g":1.0,"b":1.0,"a":0.0}]})),
        modifier("BSPSysSubTexModifier", "BSPSysSimpleColorModifier:4", 3000, json!({"Start Frame":0.0,"Start Frame Fudge":0.0,"End Frame":0.0,"Loop Start Frame":0.0,"Loop Start Frame Fudge":0.0,"Frame Count":1.0,"Frame Count Fudge":0.0})),
        modifier("BSPSysScaleModifier", "BSPSysScaleModifier:5", 3000, json!({"Num Scales":2,"Scales":[1.0,1.0]})),
        modifier("NiPSysPositionModifier", "NiPSysPositionModifier:7", 6000, json!({})),
        modifier("NiPSysBoundUpdateModifier", "NiPSysBoundUpdateModifier:8", 7000, json!({"Update Skip":0})),
    ];
    let modifiers: Vec<Value> = (1..blocks.len()).map(|b| json!({"$b":b})).collect();
    let fields = json!({"Bounding Sphere":{"Center":{"x":0.0,"y":0.0,"z":0.0},"Radius":0.0},"Skin":{"$ref":-1},"Vertex Desc":594510335218548785u64,"Far Begin":0,"Far End":0,"Near Begin":0,"Near End":0,
        "Data":{"$b":0},"World Space":1,"Num Modifiers":modifiers.len(),"Modifiers":modifiers});
    let system = json!({"fields":fields,"blocks":blocks});
    format!("nif_type=NiParticleSystem\r\nnif_flags=14\r\nshader=BSEffectShaderProperty\r\nshader_flags=2147549184,32\r\nfull_precision=1\r\nempty_shape=0,0;0,0,0,0\r\ncontrollers={controllers}\r\nnif_fields={system}")
}

fn light(buffer: &str) -> String {
    let mut b = put(buffer, "nif_type", Some("NiPointLight"));
    for (key, value) in [("nif_flags", "14"), ("light_dimmer", "1"), ("light_ambient", "0,0,0"), ("light_specular", "1,1,1"), ("light_attenuation", "1,0,0")] {
        b = put(&b, key, Some(value));
    }
    b
}

fn camera(buffer: &str) -> String {
    let mut b = put(buffer, "nif_type", Some("NiCamera"));
    for (key, value) in [("nif_flags", "14"), ("camera_flags", "0"), ("camera_orthographic", "0"), ("camera_viewport", "0,1,1,0"), ("camera_lod_adjust", "1")] {
        b = put(&b, key, Some(value));
    }
    b
}

/// New prop buffer for `kind`. `buffer` is the node's buffer, or for the node-less kinds a name.
pub fn create(kind: &str, buffer: &str, a: &str, b: &str) -> Result<String, String> {
    Ok(match kind {
        "lag_bone" => lag_bone(buffer)?,
        "lightning" => lightning(buffer, a)?,
        "lightning_shape" => lightning_shape(),
        "lightning_sequence" => lightning_sequence(buffer, a, b)?,
        "particles" => particles(a),
        "light" => light(buffer),
        "camera" => camera(buffer),
        other => return Err(format!("unknown scene item {other}")),
    })
}

fn c_text(p: *const c_char) -> String {
    if p.is_null() { String::new() } else { unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned() }
}

/// `create` over NUL-terminated strings; NULL (mc_last_error) on a bad request. Free with `mc_string_free`.
///
/// # Safety
/// Strings are NULL or NUL-terminated UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_scene_create(kind: *const c_char, props: *const c_char, a: *const c_char, b: *const c_char) -> *mut c_char {
    match create(&c_text(kind), &c_text(props), &c_text(a), &c_text(b)) {
        Ok(text) => CString::new(text).unwrap_or_default().into_raw(),
        Err(e) => {
            crate::set_error(e);
            std::ptr::null_mut()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nif_import::{Scene, SceneMaterial, SceneNode, read_scene};
    use crate::xform::IDENTITY;
    use nif_core_native::model::NifFile;
    use std::collections::BTreeMap;

    fn node(name: &str, parent: Option<usize>, buffer: &str) -> SceneNode {
        SceneNode { name: name.into(), parent, local: IDENTITY, hidden: false, mesh: None, material: None, props: props_of(buffer) }
    }

    fn scene(nodes: Vec<SceneNode>) -> Scene {
        Scene { nodes, materials: Vec::new(), warnings: Vec::new(), sequences: Vec::new(), lone: Vec::new() }
    }

    fn material(file: &str) -> SceneMaterial {
        let vanilla = std::env::var("FO4_EXTRACTED_DIR").unwrap();
        let bytes = std::fs::read(format!("{vanilla}/Meshes/{file}")).unwrap();
        read_scene(&bytes, "").unwrap().materials.into_iter().next().unwrap()
    }

    fn type_counts(nif: &NifFile) -> BTreeMap<String, usize> {
        let mut counts = BTreeMap::new();
        nif.blocks.iter().for_each(|b| *counts.entry(b.type_name.clone()).or_insert(0) += 1);
        counts
    }

    fn field_names(nif: &NifFile, kind: &str) -> Vec<String> {
        nif.blocks.iter().find(|b| b.type_name == kind).unwrap_or_else(|| panic!("no {kind}")).fields.keys().cloned().collect()
    }

    fn vanilla(file: &str) -> NifFile {
        let root = std::env::var("FO4_EXTRACTED_DIR").unwrap();
        NifFile::from_bytes(&std::fs::read(format!("{root}/Meshes/{file}")).unwrap(), None).unwrap()
    }

    fn write_checked(scene: &Scene) -> NifFile {
        let (bytes, warnings) = crate::nif_export::write_scene(scene).unwrap();
        let bad: Vec<_> = warnings.iter().filter(|w| w.starts_with("error ") || w.contains("not exported") || w.contains("not kept")).collect();
        assert!(bad.is_empty(), "{bad:?}");
        NifFile::from_bytes(&bytes, None).unwrap()
    }

    #[test]
    fn created_setups_match_vanilla_layouts_when_extracted() {
        if std::env::var("FO4_EXTRACTED_DIR").is_err() {
            return;
        }
        let props = create("lag_bone", "nif_type=NiNode", "", "").unwrap();
        let written = write_checked(&scene(vec![node("Root", None, "nif_type=NiNode"), node("Lag", Some(0), &props)]));
        let pack = vanilla("actors/brahmin/characterassets/packtop01.nif");
        assert_eq!(field_names(&written, "BSLagBoneController"), field_names(&pack, "BSLagBoneController"));
        assert!(create("lag_bone", &props, "", "").is_err(), "one lag bone per node");

        let system = {
            let mut s = node("Particles", Some(1), &particles("Particles-Emitter"));
            s.material = Some(0);
            s
        };
        let mut built = scene(vec![node("Root", None, "nif_type=NiNode"), node("Particles-Emitter", Some(0), "nif_type=NiNode"), system]);
        built.materials.push(material("effects/rain/rain_rainsplashground_generica.nif"));
        let written = write_checked(&built);
        let rain = vanilla("effects/rain/rain_rainsplashground_generica.nif");
        let mut expected = type_counts(&rain);
        expected.remove("BSBehaviorGraphExtraData");
        assert_eq!(type_counts(&written), expected);
        let mine: Vec<&str> = written.blocks.iter().map(|b| b.type_name.as_str()).collect();
        let theirs: Vec<&str> = rain.blocks.iter().map(|b| b.type_name.as_str()).filter(|t| *t != "BSBehaviorGraphExtraData").collect();
        assert_eq!(mine[..3], theirs[..3], "root, BSX, emitter node");
        for kind in ["NiParticleSystem", "NiPSysData", "NiPSysEmitterCtlr", "NiPSysBoxEmitter", "BSPSysSimpleColorModifier", "BSPSysScaleModifier", "NiPSysSpawnModifier"] {
            assert_eq!(field_names(&written, kind), field_names(&rain, kind), "{kind}");
        }

        // Lightning: controller + blend interpolator on the node, shape with the shared shader, a
        // sequence with the Generation timeline; compared against the vanilla laser beam.
        let beam = vanilla("effects/lasersmallbeamltblue.nif");
        let mut root = lightning_sequence("nif_type=NiNode", "Bolt", "SpecialIdle").unwrap();
        root.push_str("\r\nextra:BSXFlags:BSX=1");
        let mut shape = node("Bolt_Shape", Some(1), &lightning_shape());
        shape.material = Some(0);
        let mut built = scene(vec![node("Root", None, &root), node("Bolt", Some(0), &lightning("nif_type=NiNode", "Bolt_Shape").unwrap()), shape]);
        built.materials.push(material("effects/lasersmallbeamltblue.nif"));
        built.sequences.push(crate::nif_anim::new_sequence("SpecialIdle".into(), true, 1.0));
        let written = write_checked(&built);
        for kind in [LIGHTNING, "NiControllerManager", "NiControllerSequence", "NiBlendBoolInterpolator", "NiBoolTimelineInterpolator"] {
            assert_eq!(field_names(&written, kind), field_names(&beam, kind), "{kind}");
        }
        let counts = type_counts(&written);
        for kind in [LIGHTNING, "BSEffectShaderProperty", "NiBlendBoolInterpolator", "NiBoolTimelineInterpolator"] {
            assert_eq!(counts.get(kind), Some(&1), "{kind}: {counts:?}");
        }
        let controller = written.blocks.iter().find(|b| b.type_name == LIGHTNING).unwrap();
        let shader = written.blocks.iter().position(|b| b.type_name == "BSEffectShaderProperty").unwrap() as i32;
        assert!(matches!(controller.get_field("Shader Property"), Some(nif_core_native::model::NifValue::Ref(r)) if *r == shader));
        let sequence = written.blocks.iter().find(|b| b.type_name == "NiControllerSequence").unwrap();
        assert_eq!(crate::nif_import::number(sequence.get_field("Num Controlled Blocks"), 0.0), 1.0);

        // A vanilla lightning file does not double its shader on the way through (the reference is `$shader`).
        let bytes = std::fs::read(format!("{}/Meshes/effects/lasersmallbeamltblue.nif", std::env::var("FO4_EXTRACTED_DIR").unwrap())).unwrap();
        let round = write_checked(&read_scene(&bytes, "").unwrap());
        assert_eq!(type_counts(&round).get("BSEffectShaderProperty"), type_counts(&beam).get("BSEffectShaderProperty"));
        assert_eq!(type_counts(&round).get("BSEffectShaderPropertyFloatController"), type_counts(&beam).get("BSEffectShaderPropertyFloatController"));

        let switch = crate::scene_fields::set("nif_type=NiNode", "switch", "1", -1).unwrap();
        let written = write_checked(&scene(vec![node("Root", None, "nif_type=NiNode"), node("S", Some(0), &switch)]));
        let plant = vanilla("landscape/plants/bloodleaf01.nif");
        assert_eq!(field_names(&written, "NiSwitchNode"), field_names(&plant, "NiSwitchNode"));
    }
}
