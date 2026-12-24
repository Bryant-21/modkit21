//! Builds a CAT `.rig` (ASCII rig preset) whose bones land exactly on a Havok skeleton's reference pose and carry
//! the game bone names.
//!
//! CAT places a bone at `world = SetupTM · P`, where `P` is its CAT parent's world (unscaled) moved to that parent's
//! end along the length axis. Every `SetupTM` is therefore `world · inverse(P)`, so the CAT hierarchy stays
//! FK-animatable while the setup pose matches the game exactly. Game bones CAT has no faithful slot for become arb
//! bones under their nearest rigged ancestor; bones above the main hub follow the CATParent node, which stands in for
//! `Root`. Limbs come from `skeleton_limbs::detect_limbs`, and `plan_limb` keeps those CAT can place. Hubs are the
//! main hub plus each trunk bone a limb hangs from, reachable through at least one spine link: CAT has no zero-link
//! spine, so a limb on a bone adjacent to another hub stays arb bones.

use std::fmt::Write as _;

use crate::skeleton_limbs::{self, LimbKind, Side};
use crate::xform::{self, Tm};

/// Layer flags: position and rotation from the CATParent (CATClipHierarchy.h).
const FLAGS_FROM_CATPARENT: u32 = 65536 | 131072;
const LIMB_ARM: u32 = 2;
const LIMB_LEG: u32 = 4;
const LIMB_LEFT: u32 = 8;
const LIMB_RIGHT: u32 = 32;

pub struct Skeleton<'a> {
    pub names: &'a [String],
    pub parents: &'a [i32],
    pub world: &'a [Tm],
}

impl Skeleton<'_> {
    fn children(&self, index: usize) -> impl Iterator<Item = usize> + '_ {
        (0..self.names.len()).filter(move |&c| self.parents[c] == index as i32)
    }

    fn parent(&self, bone: usize) -> Option<usize> {
        usize::try_from(self.parents[bone]).ok()
    }

    fn path(&self, from: usize, to: usize) -> Option<Vec<usize>> {
        let mut path = vec![to];
        let mut bone = to;
        while bone != from {
            bone = self.parent(bone)?;
            path.push(bone);
        }
        path.reverse();
        Some(path)
    }

    fn depth(&self, bone: usize) -> usize {
        std::iter::successors(self.parent(bone), |&b| self.parent(b)).count()
    }

    fn distance(&self, a: usize, b: usize) -> f64 {
        xform::translation_distance(&self.world[a], &self.world[b])
    }

    fn length_to_children(&self, bone: usize, fallback: f64) -> f64 {
        self.children(bone).map(|c| self.distance(bone, c)).filter(|d| *d > 0.01).fold(None, |best: Option<f64>, d| {
            Some(best.map_or(d, |b| b.min(d)))
        })
        .unwrap_or(fallback)
    }

    fn local_offset(&self, child: usize, parent: usize) -> [f64; 3] {
        let tm = xform::local(&self.world[child], &self.world[parent]);
        [tm[3][0], tm[3][1], tm[3][2]]
    }

    /// The axis bones run along: X on the human family, Z on radroach, chicken and rabbit (CAT only
    /// knows those two).
    fn length_axis(&self) -> usize {
        let (mut x, mut z) = (0, 0);
        for bone in 0..self.names.len() {
            let Some(parent) = self.parent(bone) else { continue };
            let offset = self.local_offset(bone, parent);
            let length = offset.iter().map(|v| v * v).sum::<f64>().sqrt();
            if length > 1.0 && offset[0].abs() > 0.9 * length {
                x += 1;
            } else if length > 1.0 && offset[2].abs() > 0.9 * length {
                z += 1;
            }
        }
        if z > x { 2 } else { 0 }
    }
}

/// World of a CAT bone's parent frame: the parent's (unscaled) world moved to its end along its axis.
fn end_frame(world: &Tm, length: f64, axis: usize) -> Tm {
    let mut frame = *world;
    for c in 0..3 {
        frame[3][c] += length * world[axis][c];
    }
    frame
}

fn fmt_matrix(tm: &Tm) -> String {
    let mut text = String::from("matrix");
    for value in tm.iter().flatten() {
        let v = if value.abs() < 1e-9 { 0.0 } else { *value };
        write!(text, " {v:.6}").unwrap();
    }
    text
}

fn size_params(length: f64) -> String {
    let thickness = (length * 0.3).clamp(0.5, 10.0);
    format!("Width = {thickness:.4}\nHeight = {thickness:.4}\nLength = {length:.4}\n")
}

struct Writer<'a> {
    skeleton: &'a Skeleton<'a>,
    axis: usize,
    rigged: Vec<bool>,
    /// Bones a later structure (spine, limb, digit) claims; never turned into arb bones early.
    reserved: Vec<bool>,
    out: String,
}

/// A rigged CAT node's world and length, i.e. what its children are placed against.
#[derive(Clone, Copy)]
struct Frame {
    world: Tm,
    length: f64,
}

impl Writer<'_> {
    fn line(&mut self, text: &str) {
        self.out.push_str(text);
        self.out.push('\n');
    }

    fn controller(&mut self, setup: &Tm, flags: u32) {
        let text = format!("Controller {{\nSetupTM = {}\nFlags = {flags}\n}}", fmt_matrix(setup));
        self.line(&text);
    }

    fn bone_frame(&self, bone: usize, fallback_length: f64) -> Frame {
        Frame { world: self.skeleton.world[bone], length: self.skeleton.length_to_children(bone, fallback_length) }
    }

    fn setup_against(&self, bone: usize, parent: &Frame) -> Tm {
        xform::local(&self.skeleton.world[bone], &end_frame(&parent.world, parent.length, self.axis))
    }

    fn arb_children(&mut self, owner: usize, owner_frame: &Frame) {
        let children: Vec<usize> =
            self.skeleton.children(owner).filter(|&c| !self.rigged[c] && !self.reserved(c)).collect();
        if children.is_empty() {
            return;
        }
        self.line("ArbBones {");
        for child in children {
            self.arb_bone(child, owner_frame, 0);
        }
        self.line("}");
    }

    fn reserved(&self, bone: usize) -> bool {
        self.reserved[bone]
    }

    fn arb_bone(&mut self, bone: usize, parent: &Frame, flags: u32) {
        self.rigged[bone] = true;
        let frame = self.bone_frame(bone, 2.0);
        let setup = if flags == FLAGS_FROM_CATPARENT { self.skeleton.world[bone] } else { self.setup_against(bone, parent) };
        let name = self.skeleton.names[bone].clone();
        self.line("ArbBone {");
        self.line(&format!("BoneName = \"{name}\""));
        self.out.push_str(&size_params(frame.length));
        self.controller(&setup, flags);
        self.arb_children(bone, &frame);
        self.line("}");
    }
}

struct Limb {
    flags: u32,
    collarbone: Option<usize>,
    bones: Vec<usize>,
    palm: usize,
    digits: Vec<Vec<usize>>,
}

impl Limb {
    fn anchor(&self, skeleton: &Skeleton) -> Option<usize> {
        skeleton.parent(self.collarbone.unwrap_or(self.bones[0]))
    }

    fn bones(&self) -> impl Iterator<Item = usize> + '_ {
        self.collarbone.iter().copied().chain(self.bones.iter().copied()).chain([self.palm]).chain(self.digits.iter().flatten().copied())
    }
}

fn off_axis(offset: &[f64; 3], axis: usize) -> f64 {
    (0..3).filter(|c| *c != axis).map(|c| offset[c] * offset[c]).sum::<f64>().sqrt()
}

/// A limb is kept only if CAT can place each joint: a limb bone or palm sits at the end of the bone
/// before it, on the length axis. The palm's position is fixed there (PalmTrans2), so a limb with an
/// off-axis palm stays arb bones; other bones a clip slides are unlocked at import (ClipImport.cpp).
fn plan_limb(skeleton: &Skeleton, found: &skeleton_limbs::Limb, axis: usize) -> Option<Limb> {
    let flags = (if found.kind == LimbKind::Arm { LIMB_ARM } else { LIMB_LEG }) | if found.side == Side::Left { LIMB_LEFT } else { LIMB_RIGHT };
    let mut chain = skeleton.path(found.upper, found.end)?;
    let palm = chain.pop()?;
    let on_axis = |bone: usize, parent: usize| {
        let offset = skeleton.local_offset(bone, parent);
        offset[axis] > 0.0 && off_axis(&offset, axis) < 0.5
    };
    if !chain.windows(2).all(|pair| on_axis(pair[1], pair[0])) || !on_axis(palm, *chain.last()?) {
        return None;
    }
    let digit_bones: Vec<usize> = found.tips.iter().chain(found.digits.iter().flat_map(|d| &d.bones)).copied().collect();
    let digits = skeleton.children(palm).map(|root| digit_chain(skeleton, root, &digit_bones)).filter(|c| !c.is_empty()).collect();
    let collarbone = found.collar.filter(|&c| skeleton.parent(found.upper) == Some(c));
    Some(Limb { flags, collarbone, bones: chain, palm, digits })
}

fn digit_chain(skeleton: &Skeleton, root: usize, digit_bones: &[usize]) -> Vec<usize> {
    let is_digit = |b: usize| {
        let name = &skeleton.names[b];
        digit_bones.contains(&b) || name.contains("Finger") || name.contains("Toe") || name.contains("Thumb")
    };
    if !is_digit(root) {
        return Vec::new();
    }
    let mut chain = vec![root];
    while let Some(next) = skeleton.children(*chain.last().unwrap()).find(|&c| is_digit(c)) {
        chain.push(next);
    }
    chain
}

struct Spine {
    links: Vec<usize>,
    tip: Hub,
}

struct Hub {
    bone: usize,
    limbs: Vec<Limb>,
    spines: Vec<Spine>,
    tails: Vec<Vec<usize>>,
}

/// The hub of a rig: a named pelvis or torso (or the bone beside it most limbs hang from), else where
/// the most chains branch, else COM. Never the root, which is the CATParent.
fn main_hub(skeleton: &Skeleton, found: &skeleton_limbs::SkeletonLimbs, limbs: &[Limb]) -> Result<usize, String> {
    let limbs_on = |bone: usize| limbs.iter().filter(|l| l.anchor(skeleton) == Some(bone)).count();
    let non_root = |b: &usize| skeleton.parent(*b).is_some();
    if let Some(pelvis) = found.pelvis.filter(non_root) {
        let parent = skeleton.parent(pelvis).unwrap();
        let beside = skeleton.children(pelvis).chain(skeleton.children(parent)).filter(non_root);
        return Ok(beside.fold(pelvis, |best, b| if limbs_on(b) > limbs_on(best) { b } else { best }));
    }
    let chains = |b: usize| skeleton.children(b).filter(|&c| skeleton.children(c).next().is_some()).count();
    let branching = (0..skeleton.names.len()).filter(non_root).rev().max_by_key(|&b| chains(b)).filter(|&b| chains(b) > 0);
    branching.or(found.com.filter(non_root)).or((0..skeleton.names.len()).find(non_root)).ok_or_else(|| "skeleton has no bone below its root".to_string())
}

/// Grows hubs from `main` towards `targets` (chest, head, limb anchors), shallowest first. A hub takes
/// the links between it and its parent hub; a target with no bone between them, or whose links another
/// spine already holds, stays where it is and its limbs become arb bones.
fn plan_trunk(skeleton: &Skeleton, main: usize, mut targets: Vec<usize>, limbs: &[Limb]) -> Vec<(usize, usize, Vec<usize>)> {
    let origin = skeleton.parent(main);
    let limb_bones: Vec<usize> = limbs.iter().flat_map(|l| l.bones()).collect();
    targets.sort_by_key(|&t| (skeleton.depth(t), t));
    targets.dedup();
    let mut hubs: Vec<(usize, usize, Vec<usize>)> = vec![(main, main, Vec::new())];
    for target in targets {
        if hubs.iter().any(|h| h.0 == target) {
            continue;
        }
        let mut links = Vec::new();
        let mut bone = skeleton.parent(target);
        let parent_hub = loop {
            let Some(b) = bone else { break None };
            if hubs.iter().any(|h| h.0 == b) {
                break Some(b);
            }
            if Some(b) == origin {
                break Some(main);
            }
            if limb_bones.contains(&b) {
                break None;
            }
            links.push(b);
            bone = skeleton.parent(b);
        };
        let Some(parent_hub) = parent_hub else { continue };
        links.reverse();
        if links.is_empty() || hubs.iter().any(|h| h.2.iter().any(|l| links.contains(l))) {
            continue;
        }
        hubs.push((target, parent_hub, links));
    }
    hubs
}

fn build_hub(bone: usize, hubs: &[(usize, usize, Vec<usize>)], limbs: &mut Vec<Option<Limb>>, tails: &[Vec<usize>], skeleton: &Skeleton) -> Hub {
    let mut own = Vec::new();
    for limb in limbs.iter_mut() {
        if limb.as_ref().is_some_and(|l| l.anchor(skeleton) == Some(bone)) {
            own.push(limb.take().unwrap());
        }
    }
    let spines = hubs
        .iter()
        .filter(|h| h.1 == bone && h.0 != bone)
        .map(|h| Spine { links: h.2.clone(), tip: build_hub(h.0, hubs, limbs, tails, skeleton) })
        .collect();
    let tails = tails.iter().filter(|t| skeleton.parent(t[0]) == Some(bone)).cloned().collect();
    Hub { bone, limbs: own, spines, tails }
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct RigSummary {
    pub hub: String,
    pub hubs: usize,
    pub legs: usize,
    pub arms: usize,
    pub tails: usize,
    pub spine_links: usize,
    pub arb_bones: usize,
}

fn summarize(hub: &Hub, names: &[String], out: &mut RigSummary) {
    if out.hub.is_empty() {
        out.hub = names[hub.bone].clone();
    }
    out.hubs += 1;
    out.legs += hub.limbs.iter().filter(|l| l.flags & LIMB_LEG != 0).count();
    out.arms += hub.limbs.iter().filter(|l| l.flags & LIMB_ARM != 0).count();
    out.tails += hub.tails.len();
    for spine in &hub.spines {
        out.spine_links += spine.links.len();
        summarize(&spine.tip, names, out);
    }
}

fn write_hub_contents(w: &mut Writer, hub: &Hub, frame: &Frame) {
    for limb in &hub.limbs {
        write_limb(w, limb, frame);
    }
    for spine in &hub.spines {
        write_spine(w, spine, frame);
    }
    for tail in &hub.tails {
        write_tail(w, tail, frame);
    }
}

pub fn generate_rig_text(skeleton: &Skeleton) -> Result<String, String> {
    Ok(plan_rig(skeleton)?.0)
}

pub fn plan_rig(skeleton: &Skeleton) -> Result<(String, RigSummary), String> {
    let axis = skeleton.length_axis();
    let found = skeleton_limbs::detect_limbs(skeleton.names, skeleton.parents);
    let limbs: Vec<Limb> = found.limbs.iter().filter_map(|l| plan_limb(skeleton, l, axis)).collect();

    let main = main_hub(skeleton, &found, &limbs)?;
    let mut targets: Vec<usize> = found.chest.iter().chain(&found.head).copied().collect();
    targets.extend(limbs.iter().filter_map(|l| l.anchor(skeleton)));
    let trunk = plan_trunk(skeleton, main, targets, &limbs);

    let hub_bones: Vec<usize> = trunk.iter().map(|h| h.0).collect();
    let mut placed: Vec<Option<Limb>> = limbs.into_iter().map(Some).collect();
    let tails: Vec<Vec<usize>> = found.tails.iter().filter(|t| skeleton.parent(t[0]).is_some_and(|p| hub_bones.contains(&p))).cloned().collect();
    let tree = build_hub(main, &trunk, &mut placed, &tails, skeleton);

    let mut reserved_mask = vec![false; skeleton.names.len()];
    fn reserve(hub: &Hub, mask: &mut [bool]) {
        for limb in &hub.limbs {
            limb.bones().for_each(|b| mask[b] = true);
        }
        hub.tails.iter().flatten().for_each(|&b| mask[b] = true);
        for spine in &hub.spines {
            spine.links.iter().for_each(|&b| mask[b] = true);
            mask[spine.tip.bone] = true;
            reserve(&spine.tip, mask);
        }
    }
    reserve(&tree, &mut reserved_mask);

    let mut w = Writer { skeleton, axis, rigged: vec![false; skeleton.names.len()], reserved: reserved_mask, out: String::new() };
    w.line("# Generated by ModBox21 FO4 Tools from a Havok skeleton");
    w.line("CATParent {");
    w.line("Version = 3500");
    w.line("Units = 1");
    w.line(&format!("LengthAxis = {axis}"));

    let hub_frame = Frame { world: skeleton.world[main], length: 10.0 };
    w.rigged[main] = true;
    w.line("Hub {");
    w.line(&format!("BoneName = \"{}\"", skeleton.names[main]));
    w.line("Width = 10\nHeight = 10\nLength = 10");
    w.controller(&skeleton.world[main], FLAGS_FROM_CATPARENT);

    // Root's other descendants above the hub (COM, cameras, anim objects) follow the CATParent.
    let mut above: Vec<usize> = Vec::new();
    let mut ancestor = skeleton.parent(main);
    while let Some(bone) = ancestor {
        w.rigged[bone] = true;
        above.push(bone);
        ancestor = skeleton.parent(bone);
    }
    let root = above.last().copied();
    let mut free: Vec<usize> = Vec::new();
    for &a in &above {
        if Some(a) != root {
            free.push(a);
        } else {
            free.extend(skeleton.children(a).filter(|&c| !w.rigged[c] && !w.reserved(c) && c != main));
        }
    }
    // The hub's own children that aren't limbs become ordinary arbs below.
    w.line("ArbBones {");
    for bone in free {
        w.rigged[bone] = false;
        w.arb_bone(bone, &hub_frame, FLAGS_FROM_CATPARENT);
    }
    let hub_children: Vec<usize> = skeleton.children(main).filter(|&c| !w.rigged[c] && !w.reserved(c)).collect();
    for bone in hub_children {
        w.arb_bone(bone, &hub_frame, 0);
    }
    w.line("}");

    write_hub_contents(&mut w, &tree, &hub_frame);
    w.line("}");
    w.line("}");

    let unrigged: Vec<&str> =
        (0..skeleton.names.len()).filter(|&i| !w.rigged[i] && Some(i) != root).map(|i| skeleton.names[i].as_str()).collect();
    if !unrigged.is_empty() {
        return Err(format!("bones left out of the rig: {}", unrigged.join(", ")));
    }
    let mut summary = RigSummary::default();
    summarize(&tree, skeleton.names, &mut summary);
    summary.arb_bones = w.out.matches("ArbBone {").count();
    Ok((w.out, summary))
}

fn write_spine(w: &mut Writer, spine: &Spine, base: &Frame) {
    let names = w.skeleton.names;
    let single = spine.links.len() == 1;
    w.line("Spine {");
    w.line(&format!("BoneName = \"{}\"", if single { names[spine.links[0]].as_str() } else { "" }));
    w.line("Flags = 8");
    w.line(&format!("NumLinks = {}", spine.links.len()));
    let tip = spine.tip.bone;
    let mut parent = *base;
    for (i, &link) in spine.links.iter().enumerate() {
        w.rigged[link] = true;
        let next = spine.links.get(i + 1).copied().unwrap_or(tip);
        let frame = Frame { world: w.skeleton.world[link], length: w.skeleton.distance(link, next).max(0.5) };
        let setup = w.setup_against(link, &parent);
        w.line("SpineLink {");
        w.line(&format!("BoneName = \"{}\"", if single { "" } else { names[link].as_str() }));
        w.out.push_str(&size_params(frame.length));
        w.controller(&setup, 0);
        w.arb_children(link, &frame);
        w.line("}");
        parent = frame;
    }
    w.rigged[tip] = true;
    let tip_frame = Frame { world: w.skeleton.world[tip], length: 10.0 };
    let setup = w.setup_against(tip, &parent);
    w.line("Hub {");
    w.line(&format!("BoneName = \"{}\"", names[tip]));
    w.line("Width = 10\nHeight = 10\nLength = 10");
    w.controller(&setup, 0);
    write_hub_contents(w, &spine.tip, &tip_frame);
    w.arb_children(tip, &tip_frame);
    w.line("}");
    w.line("}");
}

fn write_tail(w: &mut Writer, tail: &[usize], hub: &Frame) {
    let names = w.skeleton.names;
    let single = tail.len() == 1;
    w.line("Tail {");
    w.line(&format!("BoneName = \"{}\"", if single { names[tail[0]].as_str() } else { "" }));
    w.line(&format!("NumLinks = {}", tail.len()));
    let mut parent = *hub;
    for (i, &bone) in tail.iter().enumerate() {
        w.rigged[bone] = true;
        let length = tail.get(i + 1).map_or(parent.length * 0.5, |&n| w.skeleton.distance(bone, n)).max(0.3);
        let frame = Frame { world: w.skeleton.world[bone], length };
        let setup = w.setup_against(bone, &parent);
        w.line("TailBone {");
        w.line(&format!("BoneName = \"{}\"", if single { "" } else { names[bone].as_str() }));
        w.out.push_str(&size_params(length));
        w.controller(&setup, 0);
        w.arb_children(bone, &frame);
        w.line("}");
        parent = frame;
    }
    w.line("}");
}

fn write_limb(w: &mut Writer, limb: &Limb, hub: &Frame) {
    w.line("Limb {");
    w.line(&format!("Flags = {}", limb.flags));
    w.line("BoneName = \"\"");
    w.line("IKFKValue = 1");
    let mut parent = *hub;
    if let Some(collarbone) = limb.collarbone {
        w.rigged[collarbone] = true;
        let frame = Frame { world: w.skeleton.world[collarbone], length: w.skeleton.distance(collarbone, limb.bones[0]) };
        let setup = w.setup_against(collarbone, &parent);
        let name = w.skeleton.names[collarbone].clone();
        w.line("Collarbone {");
        w.line(&format!("BoneName = \"{name}\""));
        w.out.push_str(&size_params(frame.length));
        w.controller(&setup, 0);
        w.arb_children(collarbone, &frame);
        w.line("}");
        parent = frame;
    }
    for (i, &bone) in limb.bones.iter().enumerate() {
        w.rigged[bone] = true;
        let next = limb.bones.get(i + 1).copied().unwrap_or(limb.palm);
        let frame = Frame { world: w.skeleton.world[bone], length: w.skeleton.distance(bone, next) };
        let setup = w.setup_against(bone, &parent);
        let name = w.skeleton.names[bone].clone();
        w.line("LimbBone {");
        w.line(&format!("BoneName = \"{name}\""));
        w.line("NumBoneSegs = 1");
        w.out.push_str(&size_params(frame.length));
        w.controller(&setup, 0);
        w.line("BoneSeg {");
        w.line(&format!("BoneName = \"{name}\""));
        w.arb_children(bone, &frame);
        w.line("}");
        w.line("}");
        parent = frame;
    }
    w.rigged[limb.palm] = true;
    let palm_frame = w.bone_frame(limb.palm, 6.0);
    let setup = w.setup_against(limb.palm, &parent);
    let name = w.skeleton.names[limb.palm].clone();
    w.line("Palm {");
    w.line(&format!("BoneName = \"{name}\""));
    w.out.push_str(&size_params(palm_frame.length));
    w.controller(&setup, 0);
    for chain in &limb.digits {
        w.line("Digit {");
        w.line("BoneName = \"\"");
        w.line("SetupPos = point 0 0 0");
        let mut seg_parent = palm_frame;
        for (i, &seg) in chain.iter().enumerate() {
            w.rigged[seg] = true;
            let length = chain.get(i + 1).map_or(seg_parent.length * 0.5, |&n| w.skeleton.distance(seg, n)).max(0.3);
            let frame = Frame { world: w.skeleton.world[seg], length };
            let setup = w.setup_against(seg, &seg_parent);
            let name = w.skeleton.names[seg].clone();
            w.line("DigitSeg {");
            w.line(&format!("BoneName = \"{name}\""));
            w.line(&format!("ObjectParams {{\n{}}}", size_params(length)));
            w.controller(&setup, 0);
            w.arb_children(seg, &frame);
            w.line("}");
            seg_parent = frame;
        }
        w.line("}");
    }
    w.arb_children(limb.palm, &palm_frame);
    w.line("}");
    w.line("}");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn extracted() -> Option<String> {
        std::env::var("FO4_EXTRACTED_DIR").ok().filter(|r| std::path::Path::new(r).exists())
    }

    fn plan(path: &str) -> (String, RigSummary, crate::McSkeleton) {
        let loaded = crate::load_skeleton(path).unwrap();
        let skeleton = Skeleton { names: &loaded.record.bone_names, parents: &loaded.record.parent_indices, world: &loaded.world };
        let (text, summary) = plan_rig(&skeleton).unwrap_or_else(|e| panic!("{path}: {e}"));
        (text, summary, loaded)
    }

    fn fnv(bytes: &[u8]) -> u64 {
        bytes.iter().fold(0xcbf29ce484222325, |h, b| (h ^ *b as u64).wrapping_mul(0x100000001b3))
    }

    /// Hashes taken from the generator before it handled creatures: these are the shipped rigs.
    #[test]
    fn shipped_rigs_are_unchanged_when_extracted() {
        let Some(root) = extracted() else { return };
        for (actor, expected) in [
            ("Character", 0x49bdcb71ba236f32),
            ("Character/_1stperson", 0x03ff0747b8c1667a),
            ("SuperMutant", 0x09f5e66a7799dda0),
            ("PowerArmor", 0x8ad0df5ede2a2af3),
        ] {
            let (text, ..) = plan(&format!("{root}/Meshes/Actors/{actor}/CharacterAssets/skeleton.hkx"));
            assert_eq!(fnv(text.as_bytes()), expected, "{actor}");
        }
    }

    fn actor_skeletons(dir: &std::path::Path, found: &mut Vec<String>) {
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                actor_skeletons(&path, found);
            } else if path.file_name().unwrap().to_string_lossy().eq_ignore_ascii_case("skeleton.hkx") {
                found.push(path.to_string_lossy().into_owned());
            }
        }
    }

    #[test]
    fn every_actor_skeleton_rigs_when_extracted() {
        let Some(root) = extracted() else { return };
        let mut skeletons = Vec::new();
        actor_skeletons(&std::path::Path::new(&root).join("Meshes/Actors"), &mut skeletons);
        assert_eq!(skeletons.len(), 40);
        for path in skeletons {
            let (text, summary, loaded) = plan(&path);
            assert_eq!(text.matches('{').count(), text.matches('}').count(), "{path}");
            assert!(!summary.hub.is_empty(), "{path}");
            let root_bone = loaded.record.parent_indices.iter().position(|p| *p < 0).unwrap();
            for (bone, name) in loaded.record.bone_names.iter().enumerate().filter(|(b, _)| *b != root_bone) {
                let quoted = format!("BoneName = \"{name}\"");
                let seg_copy = text.matches(&format!("BoneSeg {{\n{quoted}")).count();
                assert_eq!(text.matches(&quoted).count() - seg_copy, 1, "{path}: bone {bone} {name}");
            }
        }
    }

    #[test]
    fn creature_limbs_become_cat_limbs_when_extracted() {
        let Some(root) = extracted() else { return };
        // (actor, hub, legs, arms, tails); the radroach's front pair is named as arms.
        for (actor, hub, legs, arms, tails) in [
            ("FeralGhoul", "Pelvis", 2, 2, 0),
            ("Deathclaw", "Pelvis", 2, 2, 1),
            ("Dogmeat", "Dogmeat_COMBone001", 4, 0, 0),
            ("Radroach", "Pelivis", 4, 2, 1),
            ("Radscorpion", "Hub", 8, 2, 1),
            ("MirelurkHunter", "Hub", 8, 2, 1),
            ("Stingwing", "Torso", 0, 6, 1),
            ("Eyebot", "Body", 0, 0, 0),
            ("Vertibird", "COM", 0, 0, 0),
        ] {
            let (_, summary, _) = plan(&format!("{root}/Meshes/Actors/{actor}/CharacterAssets/skeleton.hkx"));
            assert_eq!((summary.hub.as_str(), summary.legs, summary.arms, summary.tails), (hub, legs, arms, tails), "{actor}: {summary:?}");
        }
    }

    #[test]
    fn hub_falls_back_to_where_chains_branch() {
        let names: Vec<String> = ["Root", "A", "B", "C1", "C2", "D1", "D2"].map(String::from).to_vec();
        let parents = [-1, 0, 1, 2, 3, 2, 5];
        let world: Vec<Tm> = (0..names.len())
            .map(|i| {
                let mut tm = xform::IDENTITY;
                tm[3][0] = i as f64;
                tm
            })
            .collect();
        let (_, summary) = plan_rig(&Skeleton { names: &names, parents: &parents, world: &world }).unwrap();
        assert_eq!(summary.hub, "B");
    }
}
