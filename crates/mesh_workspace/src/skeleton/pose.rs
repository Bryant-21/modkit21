//! `animation_loader.py`: frame-0 world transforms of a sighted animation over `resource/skeleton.xml`.
//!
//! Translations come from the skeleton reference pose unless the animation stores one; rotations from the
//! animation's lossless tracks (`value & 3` = type, `value >> 2` = index) or the spline decompressor.
use std::path::Path;

use anyhow::{Context, bail};
use glam::{DMat3, DQuat, DVec3};
use havok::animation::spline::decompress_spline;
use havok::api::havok_hkx_to_xml;
use roxmltree::{Document, Node, ParsingOptions};

pub struct SkeletonXml {
    pub bone_names: Vec<String>,
    pub parent_indices: Vec<i64>,
    pub ref_translations: Vec<[f64; 3]>,
    pub ref_rotations: Vec<[f64; 4]>,
}

/// World position and rotation per skeleton bone, in skeleton order.
#[derive(Debug, Clone, Default)]
pub struct WorldPose {
    pub bones: Vec<(String, DVec3, DMat3)>,
}

impl WorldPose {
    /// The last bone of that name wins, like a dict.
    pub fn get(&self, name: &str) -> Option<(DVec3, DMat3)> {
        self.bones
            .iter()
            .rev()
            .find(|(n, ..)| n == name)
            .map(|(_, p, r)| (*p, *r))
    }

    pub fn position(&self, name: &str) -> Option<DVec3> {
        self.get(name).map(|(p, _)| p)
    }
}

fn parse(xml: &str) -> anyhow::Result<Document<'_>> {
    Ok(Document::parse_with_options(
        xml,
        ParsingOptions {
            allow_dtd: true,
            ..Default::default()
        },
    )?)
}

fn object<'a, 'i>(doc: &'a Document<'i>, class: &str) -> Option<Node<'a, 'i>> {
    doc.descendants()
        .find(|n| n.has_tag_name("hkobject") && n.attribute("class") == Some(class))
}

/// `.//hkparam[@name=...]` text; an empty element reads as "".
fn param_text<'a>(obj: Node<'a, '_>, name: &str) -> Option<&'a str> {
    obj.descendants()
        .find(|n| n.has_tag_name("hkparam") && n.attribute("name") == Some(name))
        .map(|n| n.text().unwrap_or(""))
}

fn numbers<T: std::str::FromStr>(text: &str) -> Vec<T> {
    text.split_whitespace()
        .filter_map(|x| x.parse().ok())
        .collect()
}

/// The `(...)` groups of a tuple array, each parsed as floats.
fn tuples(text: &str) -> Vec<Vec<f64>> {
    text.split('(')
        .skip(1)
        .filter_map(|g| g.split(')').next())
        .map(numbers)
        .collect()
}

pub fn parse_skeleton_xml(xml: &str) -> anyhow::Result<SkeletonXml> {
    let doc = parse(xml)?;
    let obj = object(&doc, "hkaSkeleton").context("No hkaSkeleton found in skeleton XML")?;
    let parent_indices = numbers(param_text(obj, "parentIndices").unwrap_or(""));
    let bones = obj
        .descendants()
        .find(|n| n.has_tag_name("hkparam") && n.attribute("name") == Some("bones"))
        .context("skeleton has no bones")?;
    let bone_names = bones
        .children()
        .filter(|c| c.has_tag_name("hkobject"))
        .map(|b| {
            let name = b
                .children()
                .find(|c| c.has_tag_name("hkparam") && c.attribute("name") == Some("name"));
            name.and_then(|n| n.text()).unwrap_or("").to_owned()
        })
        .collect();
    let groups = tuples(param_text(obj, "referencePose").unwrap_or(""));
    let (mut ref_translations, mut ref_rotations) = (Vec::new(), Vec::new());
    for chunk in groups.chunks(3) {
        let (t, q) = (&chunk[0], chunk.get(1).context("short referencePose")?);
        let (&[t0, t1, t2, ..], &[q0, q1, q2, q3, ..]) = (t.as_slice(), q.as_slice()) else {
            bail!("referencePose entry has fewer than 3 translation or 4 rotation values");
        };
        ref_translations.push([t0, t1, t2]);
        ref_rotations.push([q0, q1, q2, q3]);
    }
    Ok(SkeletonXml {
        bone_names,
        parent_indices,
        ref_translations,
        ref_rotations,
    })
}

type Frame0 = (Vec<Option<[f64; 4]>>, Vec<Option<[f64; 3]>>);

fn lossless_frame0(obj: Node, num_bones: usize) -> Frame0 {
    let text = |name| param_text(obj, name).unwrap_or("");
    let num_frames: usize = text("numFrames").trim().parse().unwrap_or(0);
    let (static_rots, dyn_rots) = (
        tuples(text("staticRotations")),
        tuples(text("dynamicRotations")),
    );
    let rot_tao: Vec<i64> = numbers(text("rotationTypeAndOffsets"));
    let trans_tao: Vec<i64> = numbers(text("translationTypeAndOffsets"));
    let (static_trans, dyn_trans): (Vec<f64>, Vec<f64>) = (
        numbers(text("staticTranslations")),
        numbers(text("dynamicTranslations")),
    );

    let quat = |q: &Vec<f64>| match q.as_slice() {
        &[x, y, z, w, ..] => Some([x, y, z, w]),
        _ => None,
    };
    let mut rotations = vec![None; num_bones];
    for (bone, packed) in rot_tao.iter().enumerate().take(num_bones) {
        let offset = (packed >> 2) as usize;
        rotations[bone] = match packed & 3 {
            1 => static_rots.get(offset).and_then(quat),
            2 => dyn_rots.get(offset.saturating_mul(num_frames)).and_then(quat),
            _ => None,
        };
    }
    let mut translations = vec![None; num_bones];
    for (bone, packed) in trans_tao.iter().enumerate().take(num_bones) {
        let offset = (packed >> 2) as usize;
        let at = |v: &[f64], base: usize| {
            (base + 2 < v.len()).then(|| [v[base], v[base + 1], v[base + 2]])
        };
        translations[bone] = match packed & 3 {
            // Larger static offsets use a packed encoding that is not decoded: reference pose.
            1 if offset < static_trans.len() / 3 => at(&static_trans, offset * 3),
            2 => at(&dyn_trans, offset * num_frames * 3),
            _ => None,
        };
    }
    (rotations, translations)
}

fn spline_frame0(obj: Node, num_bones: usize) -> anyhow::Result<Frame0> {
    let text = |name| param_text(obj, name).unwrap_or("").trim();
    let int = |name, default: u32| text(name).parse().unwrap_or(default);
    let float = |name| text(name).parse().unwrap_or(0.0f32);
    let ints = |name| numbers::<u32>(text(name));
    let (tracks, floats) = (
        int("numberOfTransformTracks", 0),
        int("numberOfFloatTracks", 0),
    );
    let mut block_offsets = ints("blockOffsets");
    if block_offsets.is_empty() {
        block_offsets.push(0);
    }
    let data: Vec<u8> = numbers(text("data"));
    let frames = decompress_spline(
        &data,
        tracks,
        floats,
        1,
        int("maxFramesPerBlock", 256),
        int("numBlocks", 1),
        &block_offsets,
        &ints("floatBlockOffsets"),
        int("maskAndQuantizationSize", ((tracks * 4) + floats + 3) & !3),
        float("blockDuration"),
        float("blockInverseDuration"),
        float("frameDuration"),
    )?;
    let frame0 = frames
        .into_iter()
        .next()
        .map(|f| f.transforms)
        .unwrap_or_default();
    let mut rotations: Vec<_> = frame0
        .iter()
        .map(|t| Some(t.rotation.map(f64::from)))
        .collect();
    let mut translations: Vec<_> = frame0
        .iter()
        .map(|t| Some(t.translation.map(f64::from)))
        .collect();
    rotations.resize(rotations.len().max(num_bones), None);
    translations.resize(translations.len().max(num_bones), None);
    Ok((rotations, translations))
}

/// Animation values where present, else the reference pose; parents before children.
pub fn compute_world_transforms(skeleton: &SkeletonXml, frame0: &Frame0) -> anyhow::Result<WorldPose> {
    let n = skeleton.bone_names.len();
    if skeleton.ref_translations.len() < n
        || skeleton.ref_rotations.len() < n
        || frame0.0.len() < n
        || frame0.1.len() < n
    {
        bail!("skeleton has {n} bones but its reference pose or animation frame covers fewer");
    }
    let mut world: Vec<(DVec3, DMat3)> = Vec::with_capacity(n);
    for i in 0..n {
        let t = DVec3::from(frame0.1[i].unwrap_or_else(|| skeleton.ref_translations[i]));
        let [x, y, z, w] = frame0.0[i].unwrap_or_else(|| skeleton.ref_rotations[i]);
        let r = DMat3::from_quat(DQuat::from_xyzw(x, y, z, w));
        let parent = skeleton.parent_indices.get(i).copied().unwrap_or(-1);
        world.push(
            match usize::try_from(parent)
                .ok()
                .filter(|p| *p < i && parent != 65535)
            {
                Some(p) => (world[p].1 * t + world[p].0, world[p].1 * r),
                None => (t, r),
            },
        );
    }
    Ok(WorldPose {
        bones: skeleton
            .bone_names
            .iter()
            .cloned()
            .zip(world)
            .map(|(n, (p, r))| (n, p, r))
            .collect(),
    })
}

pub fn load_sighted_pose(hkx_path: &Path, skeleton_xml_path: &Path) -> anyhow::Result<WorldPose> {
    let skeleton = parse_skeleton_xml(&std::fs::read_to_string(skeleton_xml_path)?)?;
    let n = skeleton.bone_names.len();
    let xml = havok_hkx_to_xml(&std::fs::read(hkx_path)?)?;
    let doc = parse(&xml)?;
    let frame0 = if let Some(obj) = object(&doc, "hkaLosslessCompressedAnimation") {
        lossless_frame0(obj, n)
    } else if let Some(obj) = object(&doc, "hkaSplineCompressedAnimation") {
        spline_frame0(obj, n)?
    } else {
        bail!(
            "No supported animation class found in XML (expected hkaLosslessCompressedAnimation or hkaSplineCompressedAnimation)"
        );
    };
    compute_world_transforms(&skeleton, &frame0)
}
