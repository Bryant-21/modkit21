//! Ragdoll templates: a vanilla skeleton's ragdoll (capsule bodies, biped parts and constraints with
//! their limits) re-hung on another rig's bones by name. Templates are read from the game's
//! skeleton NIF at runtime, never stored.

use std::collections::HashMap;
use std::ffi::{CStr, CString, c_char};

use crate::nif_collision::{CONSTRAINT_PROP, SHAPE_PROP};
use crate::nif_import::{Scene, SceneNode, read_scene};
use crate::xform::{self, Tm};

pub const TEMPLATES: [(&str, &str); 3] = [
    ("human", "Meshes/Actors/Character/CharacterAssets/skeleton.nif"),
    ("supermutant", "Meshes/Actors/SuperMutant/CharacterAssets/skeleton.nif"),
    ("dogmeat", "Meshes/Actors/Dogmeat/CharacterAssets/skeleton.nif"),
];

/// Props measured in game units, scaled with the rig (prismatic limits are lengths too).
const LENGTH_PROPS: [&str; 5] = ["collision_radius", "collision_half_length", "collision_convex_radius", "constraint_pivot_b", "constraint_length"];

/// The template's NIF: a template name, else a NIF path (a file, or Data-relative).
pub fn template_bytes(data_dir: &str, template: &str) -> Result<Vec<u8>, String> {
    if let Some((_, path)) = TEMPLATES.iter().find(|(name, _)| name.eq_ignore_ascii_case(template)) {
        return crate::read_game_file(data_dir, path);
    }
    if std::path::Path::new(template).is_file() {
        return std::fs::read(template).map_err(|e| format!("{template}: {e}"));
    }
    crate::read_game_file(data_dir, template)
}

fn prop<'a>(node: &'a SceneNode, key: &str) -> Option<&'a str> {
    node.props.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
}

fn world_of(scene: &Scene) -> Vec<Tm> {
    let mut world: Vec<Tm> = Vec::with_capacity(scene.nodes.len());
    for node in &scene.nodes {
        world.push(node.parent.map_or(node.local, |p| xform::mul(&node.local, &world[p])));
    }
    world
}

fn scaled_list(value: &str, scale: f64) -> String {
    value.split(',').map(|v| v.trim().parse::<f64>().map_or_else(|_| v.to_string(), |x| ((x * scale) as f32).to_string())).collect::<Vec<_>>().join(",")
}

fn unit(v: [f64; 3]) -> [f64; 3] {
    let len = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if len > 1e-9 { v.map(|c| c / len) } else { [0.0; 3] }
}

fn basis(tm: &Tm) -> Tm {
    [unit(tm[0]), unit(tm[1]), unit(tm[2]), [0.0; 3]]
}

fn direction(from: &Tm, to: &Tm) -> [f64; 3] {
    unit([to[3][0] - from[3][0], to[3][1] - from[3][1], to[3][2] - from[3][2]])
}

/// The smallest rotation (row-vector convention) taking unit `a` to unit `b`; identity when either
/// is zero or they are opposite (no unique axis).
fn shortest_arc(a: [f64; 3], b: [f64; 3]) -> Tm {
    let dot = a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    if a == [0.0; 3] || b == [0.0; 3] || dot < -0.999_999 {
        return xform::IDENTITY;
    }
    let v = [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
    let k = 1.0 / (1.0 + dot);
    let row = |r: usize| -> [f64; 3] {
        std::array::from_fn(|c| {
            let e = |i: usize, j: usize| f64::from(u8::from(i == j));
            e(r, c) + cross_entry(&v, r, c) + k * (v[r] * v[c] - (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]) * e(r, c))
        })
    };
    [row(0), row(1), row(2), [0.0; 3]]
}

fn cross_entry(v: &[f64; 3], r: usize, c: usize) -> f64 {
    match (r, c) {
        (0, 1) => v[2],
        (0, 2) => -v[1],
        (1, 0) => -v[2],
        (1, 2) => v[0],
        (2, 0) => v[1],
        (2, 1) => -v[0],
        _ => 0.0,
    }
}

/// Exactly identity when within rounding of it, so a matching rig's props stay byte-identical.
fn near_identity(m: Tm) -> Tm {
    let same = (0..3).all(|r| (0..3).all(|c| (m[r][c] - xform::IDENTITY[r][c]).abs() < 1e-6));
    if same { xform::IDENTITY } else { m }
}

fn turned_vectors(value: &str, turn: &Tm) -> String {
    let Ok(numbers) = value.split(',').map(|v| v.trim().parse::<f64>()).collect::<Result<Vec<_>, _>>() else { return value.to_string() };
    if *turn == xform::IDENTITY || numbers.len() % 3 != 0 {
        return value.to_string();
    }
    numbers.chunks_exact(3).flat_map(|v| (0..3).map(move |c| ((v[0] * turn[0][c] + v[1] * turn[1][c] + v[2] * turn[2][c]) as f32).to_string()).collect::<Vec<_>>()).collect::<Vec<_>>().join(",")
}

/// The template's ragdoll on `bones` (target node name -> world transform, game units): bone
/// placeholders first (no parent, no props, named after the target node), then each ragdoll proxy
/// and constraint helper under its placeholder, turned by the body's frame difference (identity on
/// a rig with the template's bone axes). Lengths scale by the median ratio of the rig's joint spans
/// to the template's (1 on the same skeleton).
pub fn apply_template(template: &[u8], bones: &[(String, Tm)]) -> Result<Scene, String> {
    let source = read_scene(template, "")?;
    let world = world_of(&source);
    let is_ragdoll_proxy = |n: &SceneNode| prop(n, SHAPE_PROP).is_some() && prop(n, "collision_system") == Some("ragdoll");
    let mut bodies: Vec<usize> = source.nodes.iter().filter(|n| is_ragdoll_proxy(n)).filter_map(|n| n.parent).collect();
    bodies.sort_unstable();
    bodies.dedup();
    if bodies.is_empty() {
        return Err("the template has no ragdoll".into());
    }
    let exact: HashMap<&str, usize> = bones.iter().enumerate().map(|(i, (n, _))| (n.as_str(), i)).collect();
    let folded: HashMap<String, usize> = bones.iter().enumerate().map(|(i, (n, _))| (n.to_lowercase(), i)).collect();
    let target_of = |name: &str| exact.get(name).or_else(|| folded.get(&name.to_lowercase())).copied();
    let body_named = |name: &str| bodies.iter().copied().find(|&b| source.nodes[b].name == name);

    let helpers: Vec<usize> = (0..source.nodes.len())
        .filter(|&i| prop(&source.nodes[i], CONSTRAINT_PROP).is_some() && source.nodes[i].parent.is_some_and(|p| bodies.contains(&p)))
        .collect();
    let distance = |a: &Tm, b: &Tm| ((0..3).map(|k| (a[3][k] - b[3][k]).powi(2)).sum::<f64>()).sqrt();
    let mut ratios: Vec<f64> = helpers
        .iter()
        .filter_map(|&h| {
            let a = source.nodes[h].parent?;
            let b = body_named(prop(&source.nodes[h], "constraint_body_b")?)?;
            let (ta, tb) = (target_of(&source.nodes[a].name)?, target_of(&source.nodes[b].name)?);
            let span = distance(&world[a], &world[b]);
            (span > 1.0).then(|| distance(&bones[ta].1, &bones[tb].1) / span)
        })
        .collect();
    ratios.sort_by(f64::total_cmp);
    let scale = ratios.get(ratios.len() / 2).copied().unwrap_or(1.0);

    // A rig's bones may point along other axes than the template's: each body keeps the template's
    // world orientation, turned with its limb, instead of the template's bone-local one.
    let neighbour = |body: usize| {
        let name = source.nodes[body].name.as_str();
        helpers.iter().find_map(|&h| (source.nodes[h].parent == Some(body)).then(|| prop(&source.nodes[h], "constraint_body_b").and_then(body_named)).flatten())
            .or_else(|| helpers.iter().find_map(|&h| (prop(&source.nodes[h], "constraint_body_b") == Some(name)).then_some(source.nodes[h].parent).flatten()))
    };
    let turn: HashMap<usize, Tm> = bodies
        .iter()
        .filter_map(|&body| {
            let target = target_of(&source.nodes[body].name)?;
            let limb = neighbour(body).and_then(|n| target_of(&source.nodes[n].name).map(|t| (n, t)));
            let arc = limb.map_or(xform::IDENTITY, |(n, t)| shortest_arc(direction(&world[body], &world[n]), direction(&bones[target].1, &bones[t].1)));
            Some((body, near_identity(xform::mul(&xform::mul(&basis(&world[body]), &arc), &xform::inverse(&basis(&bones[target].1))))))
        })
        .collect();

    let mut scene = Scene { nodes: Vec::new(), materials: Vec::new(), warnings: Vec::new(), sequences: Vec::new(), lone: Vec::new() };
    let mut placeholder = HashMap::new();
    for &body in &bodies {
        match target_of(&source.nodes[body].name) {
            Some(t) => {
                placeholder.insert(body, scene.nodes.len());
                scene.nodes.push(SceneNode { name: bones[t].0.clone(), parent: None, local: bones[t].1, hidden: false, mesh: None, material: None, props: Vec::new() });
            }
            None => scene.warnings.push(format!("{}: no such bone in the rig, its body is skipped", source.nodes[body].name)),
        }
    }
    let prismatic = |n: &SceneNode| prop(n, CONSTRAINT_PROP) == Some("prismatic");
    for (i, node) in source.nodes.iter().enumerate() {
        let Some(&parent) = node.parent.and_then(|p| placeholder.get(&p)) else { continue };
        if !(is_ragdoll_proxy(node) || helpers.contains(&i)) {
            continue;
        }
        if let Some(b) = prop(node, "constraint_body_b") {
            if body_named(b).is_none_or(|b| !placeholder.contains_key(&b)) {
                scene.warnings.push(format!("{}: body B '{b}' is not in the rig, constraint skipped", node.name));
                continue;
            }
        }
        let mut local = node.local;
        local[3] = local[3].map(|c| c * scale);
        let body_a = node.parent.unwrap();
        local = xform::mul(&local, turn.get(&body_a).unwrap_or(&xform::IDENTITY));
        let turn_b = prop(node, "constraint_body_b").and_then(body_named).and_then(|b| turn.get(&b)).copied().unwrap_or(xform::IDENTITY);
        let props = node
            .props
            .iter()
            .map(|(k, v)| {
                let length = LENGTH_PROPS.contains(&k.as_str()) || (k == "constraint_limit" && prismatic(node));
                let value = if length { scaled_list(v, scale) } else { v.clone() };
                (k.clone(), if matches!(k.as_str(), "constraint_pivot_b" | "constraint_axes_b") { turned_vectors(&value, &turn_b) } else { value })
            })
            .collect();
        let mut mesh = node.mesh.clone();
        if let Some(m) = &mut mesh {
            m.vertices.iter_mut().for_each(|v| *v = v.map(|c| c * scale as f32));
        }
        let name = node.name.replacen(&source.nodes[node.parent.unwrap()].name, &scene.nodes[parent].name, 1);
        scene.nodes.push(SceneNode { name, parent: Some(parent), local, hidden: node.hidden, mesh, material: None, props });
    }
    if (scale - 1.0).abs() > 1e-6 {
        scene.warnings.push(format!("template scaled by {scale:.3} to the rig's joint spans"));
    }
    Ok(scene)
}

/// The ragdoll template `template` (a name from `TEMPLATES` or a NIF path) on `count` rig nodes
/// (`names`, world transforms 12 floats each) as a scene handle: placeholders for the bones (no
/// parent, no props), then the new proxies and constraint helpers under them. Null on failure.
///
/// # Safety
/// Strings NUL-terminated UTF-8; `names` and `worlds` hold `count` entries (12 floats each).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mc_ragdoll_template(data_dir: *const c_char, template: *const c_char, names: *const *const c_char, worlds: *const f32, count: i32) -> *mut crate::McScene {
    let text = |p: *const c_char| unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned();
    let (data_dir, template) = (text(data_dir), text(template));
    let bones: Vec<(String, Tm)> = (0..count.max(0) as usize)
        .map(|i| {
            let m = unsafe { std::slice::from_raw_parts(worlds.add(i * 12), 12) };
            (text(unsafe { *names.add(i) }), std::array::from_fn(|r| std::array::from_fn(|c| f64::from(m[r * 3 + c]))))
        })
        .collect();
    let scene = match template_bytes(&data_dir, &template).and_then(|bytes| apply_template(&bytes, &bones)) {
        Ok(scene) => scene,
        Err(e) => {
            crate::set_error(format!("ragdoll template {template}: {e}"));
            return std::ptr::null_mut();
        }
    };
    let strings = |items: Vec<String>| items.into_iter().map(|s| CString::new(s.replace('\0', " ")).unwrap_or_default()).collect::<Vec<_>>();
    Box::into_raw(Box::new(crate::McScene {
        node_names: strings(scene.nodes.iter().map(|n| n.name.clone()).collect()),
        node_props: strings(scene.nodes.iter().map(|n| n.props.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("\r\n")).collect()),
        material_names: Vec::new(),
        material_textures: Vec::new(),
        material_inline: Vec::new(),
        warnings: strings(scene.warnings.clone()),
        sequence_names: Vec::new(),
        text_keys: Vec::new(),
        track_locals: Vec::new(),
        scene,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn props_of(n: &SceneNode) -> Vec<(String, Vec<f64>)> {
        n.props.iter().filter_map(|(k, v)| Some((k.clone(), v.split(',').map(|x| x.parse::<f64>()).collect::<Result<Vec<_>, _>>().ok()?))).collect()
    }

    /// Strips a vanilla skeleton to its bones, applies its own template, exports and re-reads it:
    /// every vanilla ragdoll body and constraint comes back (names, frames, limits, parts).
    #[test]
    fn templates_rebuild_vanilla_ragdolls() {
        let Ok(root) = std::env::var("FO4_EXTRACTED_DIR") else { return };
        for (name, path) in TEMPLATES {
            let bytes = std::fs::read(std::path::Path::new(&root).join(path)).unwrap();
            let vanilla = read_scene(&bytes, "").unwrap();
            let world = world_of(&vanilla);
            // Bones only: drop every ragdoll proxy and constraint helper (keeps the CharacterBumper).
            let dropped = |n: &SceneNode| prop(n, CONSTRAINT_PROP).is_some() || prop(n, "collision_system") == Some("ragdoll");
            let keep: Vec<usize> = (0..vanilla.nodes.len()).filter(|&i| !dropped(&vanilla.nodes[i])).collect();
            let bones: Vec<(String, Tm)> = keep.iter().map(|&i| (vanilla.nodes[i].name.clone(), world[i])).collect();
            let template = apply_template(&bytes, &bones).unwrap();
            assert!(template.warnings.is_empty(), "{name}: {:?}", template.warnings);

            let mut rig = Scene { nodes: Vec::new(), materials: Vec::new(), warnings: Vec::new(), sequences: Vec::new(), lone: Vec::new() };
            let index: HashMap<usize, usize> = keep.iter().enumerate().map(|(new, &old)| (old, new)).collect();
            let copy = |n: &SceneNode, parent: Option<usize>| SceneNode { name: n.name.clone(), parent, local: n.local, hidden: n.hidden, mesh: n.mesh.clone(), material: n.material, props: n.props.clone() };
            for &i in &keep {
                rig.nodes.push(copy(&vanilla.nodes[i], vanilla.nodes[i].parent.map(|p| index[&p])));
            }
            let by_name: HashMap<String, usize> = rig.nodes.iter().enumerate().map(|(i, n)| (n.name.clone(), i)).collect();
            let mut placed = HashMap::new();
            for (i, n) in template.nodes.iter().enumerate() {
                match n.parent {
                    None => drop(placed.insert(i, by_name[&n.name])),
                    Some(p) => {
                        placed.insert(i, rig.nodes.len());
                        rig.nodes.push(copy(n, Some(placed[&p])));
                    }
                }
            }
            let (written, warnings) = crate::nif_export::write_scene(&rig).unwrap();
            assert!(!warnings.iter().any(|w| w.starts_with("error ")), "{name}: {warnings:?}");
            let back = read_scene(&written, "").unwrap();
            let (mut bodies, mut constraints, mut worst_t, mut worst_p) = (0, 0, 0.0f64, 0.0f64);
            for v in vanilla.nodes.iter().filter(|n| dropped(n)) {
                let b = back.nodes.iter().find(|b| b.name == v.name).unwrap_or_else(|| panic!("{name}: {} missing", v.name));
                assert_eq!(b.parent.map(|p| &back.nodes[p].name), v.parent.map(|p| &vanilla.nodes[p].name), "{name}: {}", v.name);
                worst_t = worst_t.max((0..4).flat_map(|r| (0..3).map(move |c| (r, c))).map(|(r, c)| (v.local[r][c] - b.local[r][c]).abs()).fold(0.0, f64::max));
                let (pv, pb) = (props_of(v), props_of(b));
                assert_eq!(pv.iter().map(|p| &p.0).collect::<Vec<_>>(), pb.iter().map(|p| &p.0).collect::<Vec<_>>(), "{name}: {} props", v.name);
                for ((_, x), (_, y)) in pv.iter().zip(&pb) {
                    worst_p = worst_p.max(x.iter().zip(y).map(|(p, q)| (p - q).abs() / p.abs().max(1.0)).fold(0.0, f64::max));
                }
                assert_eq!(v.props.iter().filter(|(k, _)| k == CONSTRAINT_PROP || k == "collision_part" || k == SHAPE_PROP).collect::<Vec<_>>(), b.props.iter().filter(|(k, _)| k == CONSTRAINT_PROP || k == "collision_part" || k == SHAPE_PROP).collect::<Vec<_>>());
                if prop(v, CONSTRAINT_PROP).is_some() { constraints += 1 } else { bodies += 1 }
            }
            eprintln!("{name}: {bodies} bodies, {constraints} constraints, worst transform {worst_t:.2e}, worst prop {worst_p:.2e} (relative)");
            assert!(worst_t < 1e-3 && worst_p < 1e-3, "{name}");
            assert!(bodies > 5 && constraints > 5, "{name}");
        }
    }

    /// Bones re-axed (every world rotation permuted, joints where they were): the bodies and both
    /// constraint frames land where the template has them in world space.
    #[test]
    fn templates_follow_differently_oriented_bones() {
        let Ok(root) = std::env::var("FO4_EXTRACTED_DIR") else { return };
        let bytes = std::fs::read(std::path::Path::new(&root).join(TEMPLATES[0].1)).unwrap();
        let vanilla = read_scene(&bytes, "").unwrap();
        let world = world_of(&vanilla);
        let permute: Tm = [[0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0], [0.0; 3]];
        let is_rig = |n: &SceneNode| prop(n, CONSTRAINT_PROP).is_none() && prop(n, SHAPE_PROP).is_none();
        let bones: Vec<(String, Tm)> = vanilla.nodes.iter().zip(&world).filter(|(n, _)| is_rig(n)).map(|(n, w)| {
            let mut turned = xform::mul(&permute, w);
            turned[3] = w[3];
            (n.name.clone(), turned)
        }).collect();
        let template = apply_template(&bytes, &bones).unwrap();
        let target = |name: &str| bones.iter().find(|(n, _)| n == name).unwrap().1;
        let source = |name: &str| vanilla.nodes.iter().position(|n| n.name == name).unwrap();
        let (mut checked, mut worst) = (0, 0.0f64);
        for node in template.nodes.iter().filter(|n| n.parent.is_some()) {
            let at = source(&node.name);
            let placed = xform::mul(&node.local, &target(&template.nodes[node.parent.unwrap()].name));
            worst = worst.max((0..4).flat_map(|r| (0..3).map(move |c| (r, c))).map(|(r, c)| (placed[r][c] - world[at][r][c]).abs()).fold(0.0, f64::max));
            if let (Some(pivot), Some(b)) = (prop(node, "constraint_pivot_b"), prop(node, "constraint_body_b")) {
                let parse = |s: &str| s.split(',').map(|x| x.parse::<f64>().unwrap()).collect::<Vec<_>>();
                let point = |p: &[f64], w: &Tm| -> [f64; 3] { std::array::from_fn(|c| p[0] * w[0][c] + p[1] * w[1][c] + p[2] * w[2][c] + w[3][c]) };
                let (ours, theirs) = (point(&parse(pivot), &target(b)), point(&parse(prop(&vanilla.nodes[at], "constraint_pivot_b").unwrap()), &world[source(b)]));
                worst = worst.max((0..3).map(|k| (ours[k] - theirs[k]).abs()).fold(0.0, f64::max));
            }
            checked += 1;
        }
        eprintln!("re-axed rig: {checked} nodes, worst {worst:.2e}");
        assert!(checked > 30 && worst < 1e-3, "{checked} nodes, worst {worst}");
    }

    /// A rig twice the template's size gets bodies, pivots and radii twice as large.
    #[test]
    fn templates_scale_to_the_rig() {
        let Ok(root) = std::env::var("FO4_EXTRACTED_DIR") else { return };
        let bytes = std::fs::read(std::path::Path::new(&root).join(TEMPLATES[0].1)).unwrap();
        let vanilla = read_scene(&bytes, "").unwrap();
        let world = world_of(&vanilla);
        let bones: Vec<(String, Tm)> = vanilla.nodes.iter().zip(&world).map(|(n, w)| {
            let mut w = *w;
            w[3] = w[3].map(|c| c * 2.0);
            (n.name.clone(), w)
        }).collect();
        let (one, two) = (apply_template(&bytes, &world.iter().zip(&vanilla.nodes).map(|(w, n)| (n.name.clone(), *w)).collect::<Vec<_>>()).unwrap(), apply_template(&bytes, &bones).unwrap());
        let radius = |s: &Scene| s.nodes.iter().find_map(|n| prop(n, "collision_radius")?.parse::<f64>().ok()).unwrap();
        assert!((radius(&two) / radius(&one) - 2.0).abs() < 1e-3, "{} vs {}", radius(&two), radius(&one));
    }
}
