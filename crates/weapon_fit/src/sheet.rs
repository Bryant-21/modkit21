//! Builds contact sheets from files: NIF stills and posed clip frames. Callable from any tool;
//! the CLI only parses arguments and saves the image.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use glam::Vec3;
use havok_native::animation::parsers::SkeletonRecord;
use image::RgbaImage;
use max_core::clip::{SampledClip, sample_clip};
use max_core::xform::{self, Tm};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::clipping::{self, Surface};
use crate::parts::{NifModel, Part, bounds, point};
use crate::render::{BODY_COLOR, HEAT_RED, HEAT_YELLOW, Eye, Frame, HIGHLIGHT_COLOR, HandFrame, Marker, PALETTE, RenderMesh, Sheet, Texture, View, WEAPON_COLOR, WeaponFrame, contact_sheet};

const MARKER_COLOR: [u8; 3] = [230, 0, 90];
const BONE_MARKER_COLOR: [u8; 3] = [0, 70, 200];
const HAND_BONES: [&str; 2] = ["rarm_hand", "larm_hand"];
/// Room around the hand bones for what the hand holds.
const HAND_MARGIN: f32 = 4.0;
/// A bone "moves" between two frames past either of these (below it is sampling noise).
const MOTION_DEGREES: f64 = 1.0;
const MOTION_UNITS: f64 = 0.05;
/// A vertex in contact rests when it travels at most this in a frame against a hand (a body vertex: against the part
/// it is in): a grip, the hinge end of a swinging handle.
const SWEEP_UNITS: f32 = 1.0;
/// A contact this many frames or fewer from the same vertex resting in contact is that grip closing or opening
/// (fingers catching a handle, a handle leaving a fist). Any other contact is a part passing through.
const REST_FRAMES: usize = 2;
/// A sweeping vertex must not be inside the body at all; a held one reads ~0.6 where a fist closes on its handle.
pub const MAX_SWING_DEPTH: f32 = 0.25;
pub const MAX_HELD_DEPTH: f32 = 0.8;
/// Weapon motion in the hand: runs closer than this many still frames merge, and count only past a turn or slide.
const RUN_GAP: usize = 2;
const RUN_TURN: f64 = 15.0;
const RUN_SLIDE: f64 = 1.5;
/// Frames either side of a run in which the fingers may answer it.
const RUN_PAD: usize = 2;
/// Degrees a thumb or the fingers must turn while the weapon moves in the hand.
const FINGER_TRAVEL: f64 = 5.0;

/// One labelled point of a points file: Weapon space for a still; for a clip, `bone` space
/// (`Weapon` when omitted and the clip has that bone).
#[derive(Debug, Clone, Deserialize)]
pub struct PointMark {
    pub name: String,
    pub position: [f32; 3],
    pub bone: Option<String>,
}

pub fn load_points(path: &Path) -> Result<Vec<PointMark>, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    serde_saphyr::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))
}

pub struct NifRequest {
    pub nifs: Vec<PathBuf>,
    pub views: Vec<View>,
    pub points: Vec<PointMark>,
    pub color_parts: bool,
    pub show_bones: bool,
    pub cell: Option<(u32, u32)>,
    /// `;`-separated Data folders (loose or BA2) to draw each mesh with its diffuse texture from; `None` draws flat.
    pub textures: Option<String>,
    /// Parts whose name contains any of these (any case) get their triangles' edges drawn in HIGHLIGHT_COLOR.
    pub highlight: Vec<String>,
}

fn load_texture(data_dir: &str, relative: &str) -> Result<Texture, String> {
    let bytes = max_core::read_game_file(data_dir, relative)?;
    let image = directxtex_native::read_dds_rgba_image_bytes(&bytes).map_err(|e| format!("{relative}: {e}"))?;
    Ok(Texture::from_rgba(image.width as usize, image.height as usize, &image.rgba))
}

fn part_colors(start: usize, count: usize) -> Vec<[u8; 3]> {
    (start..start + count).map(|i| PALETTE[i % PALETTE.len()]).collect()
}

fn legend_label(index: usize, part: &Part) -> String {
    format!("{index} {}{}", part.name, part.bone.map_or(String::new(), |b| format!(" ({b})")))
}

fn weapon_frame(points: impl IntoIterator<Item = Vec3>, weapon: &Tm) -> WeaponFrame {
    let (lo, hi) = bounds(points);
    let axis = |r: usize| Vec3::new(weapon[r][0] as f32, weapon[r][1] as f32, weapon[r][2] as f32).normalize();
    WeaponFrame { center: (lo + hi) * 0.5, forward: axis(1), up: axis(2), radius: (hi - lo).length() * 0.5 + 8.0 }
}

/// The rest-pose still of one or more NIFs. Returns the sheet and the part data as JSON.
pub fn render_nif(request: &NifRequest) -> Result<(RgbaImage, Value), String> {
    let mut frame = Frame { label: "rest pose".into(), meshes: Vec::new(), markers: Vec::new(), weapon: None, eye: None, hands: [None, None] };
    let (mut legend, mut reports, mut all_points, mut next) = (Vec::new(), Vec::new(), Vec::new(), 0usize);
    let mut textures: HashMap<String, Option<Arc<Texture>>> = HashMap::new();
    let mut texture_warnings = Vec::new();
    let highlight: Vec<String> = request.highlight.iter().map(|h| h.to_lowercase()).collect();
    for path in &request.nifs {
        let model = NifModel::load_with_data(path, request.textures.as_deref().unwrap_or_default()).map_err(|e| format!("{}: {e}", path.display()))?;
        for (i, part) in model.parts.iter().enumerate() {
            let points = part.weapon_points();
            let color = if request.color_parts { PALETTE[(next + i) % PALETTE.len()] } else { WEAPON_COLOR };
            let mut mesh = RenderMesh::new(color, &points, &part.triangles);
            if let Some(data_dir) = request.textures.as_deref().filter(|_| !part.diffuse.is_empty()) {
                let texture = textures.entry(part.diffuse.clone()).or_insert_with(|| {
                    load_texture(data_dir, &part.diffuse).map(Arc::new).map_err(|e| texture_warnings.push(e)).ok()
                });
                if let Some(texture) = texture {
                    mesh = mesh.with_texture(texture.clone(), &part.uvs, &part.triangles);
                }
            }
            let name = part.name.to_lowercase();
            if highlight.iter().any(|h| name.contains(h.as_str())) {
                mesh.highlight = Some(HIGHLIGHT_COLOR);
            }
            frame.meshes.push(mesh);
            if request.color_parts {
                legend.push((legend_label(next + i, part), color));
                let (lo, hi) = bounds(points.iter().copied());
                frame.markers.push(Marker { label: (next + i).to_string(), position: (lo + hi) * 0.5, color, small: true });
            }
            all_points.extend(points);
        }
        if request.show_bones {
            for (bone, position) in &model.weapon_nodes {
                frame.markers.push(Marker { label: (*bone).to_string(), position: *position, color: BONE_MARKER_COLOR, small: true });
            }
        }
        let mut report = model.report();
        report["path"] = json!(path.display().to_string());
        report["first_part_index"] = json!(next);
        next += model.parts.len();
        reports.push(report);
    }
    frame.weapon = Some(weapon_frame(all_points, &xform::IDENTITY));
    frame.markers.extend(request.points.iter().map(|p| Marker { label: p.name.clone(), position: Vec3::from_array(p.position), color: MARKER_COLOR, small: false }));
    let title = request.nifs.iter().filter_map(|p| p.file_name()).map(|n| n.to_string_lossy()).collect::<Vec<_>>().join(", ");
    let image = contact_sheet(&Sheet { title: &title, frames: std::slice::from_ref(&frame), views: &request.views, legend: &legend, cell: request.cell })?;
    Ok((image, json!({"views": request.views.iter().map(|v| format!("{v:?}")).collect::<Vec<_>>(), "nifs": reports, "texture_warnings": texture_warnings})))
}

#[derive(Debug, Clone)]
pub enum FrameSelect {
    List(Vec<usize>),
    Count(usize),
}

impl FrameSelect {
    pub fn resolve(&self, frames: usize) -> Vec<usize> {
        match self {
            FrameSelect::List(list) => list.iter().copied().filter(|f| *f < frames).collect(),
            FrameSelect::Count(n) if *n <= 1 || frames <= 1 => vec![0],
            FrameSelect::Count(n) => (0..*n).map(|i| i * (frames - 1) / (n - 1)).collect(),
        }
    }
}

pub struct ClipRequest {
    pub skeleton: PathBuf,
    pub clip: PathBuf,
    pub bodies: Vec<PathBuf>,
    pub weapon: Option<PathBuf>,
    pub frames: FrameSelect,
    /// Empty: side, three-quarter, close-up (first-person first for a 1st-person skeleton).
    pub views: Vec<View>,
    pub points: Vec<PointMark>,
    pub color_parts: bool,
    /// Bones to mark, by case-insensitive substring; empty means none.
    pub bones: Vec<String>,
    pub cell: Option<(u32, u32)>,
    /// Colour vertices by how far they sit inside another part. Overlap between bodies that already exists in the
    /// skeleton's reference pose (a frame under armor) is not counted; the weapon has no such baseline.
    pub clipping: bool,
}

fn load_skeleton_record(path: &Path) -> Result<SkeletonRecord, String> {
    Ok(max_core::load_skeleton(&path.display().to_string())?.record)
}

struct Posing<'a> {
    skeleton: &'a SkeletonRecord,
    index: HashMap<String, usize>,
    clip: &'a SampledClip,
    rest: Vec<Tm>,
    /// Skin-only bones (`Chest_skin`, ...) that exist in skeleton.nif but not in the .hkx: their
    /// nearest animated ancestor and offset from it.
    helpers: HashMap<String, (usize, Tm)>,
}

/// The `skeleton.nif` beside a `skeleton.hkx`; empty when there is none.
fn helper_bones(skeleton_hkx: &Path, index: &HashMap<String, usize>) -> HashMap<String, (usize, Tm)> {
    let Some(scene) = std::fs::read(skeleton_hkx.with_extension("nif")).ok().and_then(|b| max_core::nif_import::read_scene(&b, "").ok()) else {
        return HashMap::new();
    };
    let mut anchors: Vec<Option<(usize, Tm)>> = Vec::with_capacity(scene.nodes.len());
    let mut helpers = HashMap::new();
    for node in &scene.nodes {
        let lower = node.name.to_ascii_lowercase();
        let anchor = match index.get(&lower) {
            Some(bone) => Some((*bone, xform::IDENTITY)),
            None => node.parent.and_then(|p| anchors[p]).map(|(bone, local)| (bone, xform::mul(&node.local, &local))),
        };
        if let (Some(found), false) = (anchor, index.contains_key(&lower)) {
            helpers.insert(lower, found);
        }
        anchors.push(anchor);
    }
    helpers
}

impl Posing<'_> {
    fn world(&self, frame: usize, name: &str) -> Option<Tm> {
        self.world_in(&self.clip.world[frame * self.clip.bones..][..self.clip.bones], name)
    }

    fn world_in(&self, pose: &[Tm], name: &str) -> Option<Tm> {
        let lower = name.to_ascii_lowercase();
        if let Some(bone) = self.index.get(&lower) {
            return Some(pose[*bone]);
        }
        let (bone, local) = self.helpers.get(&lower)?;
        Some(xform::mul(local, &pose[*bone]))
    }

    /// The `Camera` bone keeps the world's +Y forward at its reference pose.
    fn eye(&self, frame: usize) -> Option<Eye> {
        let world = self.world(frame, "Camera")?;
        let rest = self.rest[*self.index.get("camera")?];
        let turned = turn_from_rest(&world, &rest);
        let along = |axis: usize| Vec3::new(turned[axis][0] as f32, turned[axis][1] as f32, turned[axis][2] as f32).normalize();
        Some(Eye { position: point(Vec3::ZERO, &world), forward: along(1), up: along(2) })
    }
}

/// How a bone has turned in the world since its reference pose. Not `world * rest^-1`: that is the turn in the
/// bone's own axes, and the Camera bone's are not the world's (its Y is up), so its roll read as a turn to the side.
fn turn_from_rest(world: &Tm, rest: &Tm) -> Tm {
    xform::mul(&xform::inverse_rigid(rest), world)
}

/// Degrees of wrist bend past which a hand reads as broken (a real wrist flexes about 70).
pub const WRIST_LIMIT: f64 = 75.0;

/// Each wrist's worst bend and roll over a clip (degrees from a straight wrist, `max_core::clip::wrist_angles`) and
/// the frames whose bend passes `limit`.
pub fn wrist_report(wrists: &[max_core::clip::WristAngles], limit: f64) -> Value {
    let worst = |v: &[f64]| v.iter().copied().enumerate().max_by(|a, b| a.1.abs().total_cmp(&b.1.abs())).unwrap_or((0, 0.0));
    let rows: Vec<Value> = wrists
        .iter()
        .map(|w| {
            let ((bend_frame, bend), (roll_frame, roll)) = (worst(&w.bend), worst(&w.roll));
            let over: Vec<usize> = w.bend.iter().enumerate().filter(|(_, b)| **b > limit).map(|(f, _)| f).collect();
            json!({"side": w.side.to_string(), "worst_bend": bend, "bend_frame": bend_frame, "worst_roll": roll, "roll_frame": roll_frame, "frames_over": over})
        })
        .collect();
    json!({"limit": limit, "ok": wrists.iter().all(|w| w.bend.iter().all(|b| *b <= limit)), "wrists": rows})
}

fn make_posing<'a>(skeleton_path: &Path, skeleton: &'a SkeletonRecord, clip: &'a SampledClip) -> Posing<'a> {
    let index: HashMap<String, usize> = skeleton.bone_names.iter().enumerate().map(|(i, n)| (n.to_ascii_lowercase(), i)).collect();
    let helpers = helper_bones(skeleton_path, &index);
    Posing { skeleton, index, clip, rest: xform::world_matrices(&skeleton.reference_pose, &skeleton.parent_indices), helpers }
}

fn load_models(bodies: &[PathBuf], weapon: Option<&Path>) -> Result<(Vec<NifModel>, Option<NifModel>), String> {
    let load = |p: &Path| NifModel::load(p).map_err(|e| format!("{}: {e}", p.display()));
    Ok((bodies.iter().map(|p| load(p)).collect::<Result<_, _>>()?, weapon.map(load).transpose()?))
}

/// Body parts first, then the weapon's, as `clipping::penetration` indexes surfaces.
fn part_names(bodies: &[NifModel], body_paths: &[PathBuf], weapon: Option<(&NifModel, &Path)>) -> Vec<String> {
    let stem = |p: &Path| p.file_stem().map_or(String::new(), |s| s.to_string_lossy().into_owned());
    let mut names: Vec<String> = bodies.iter().zip(body_paths).flat_map(|(b, p)| b.parts.iter().map(move |part| format!("{} {}", stem(p), part.name))).collect();
    if let Some((w, p)) = weapon {
        names.extend(w.parts.iter().map(|part| format!("{} {}", stem(p), part.name)));
    }
    names
}

/// Posed vertices of every body part then every weapon part on frame `f`, and the `Weapon` bone's world transform.
fn pose_frame(posing: &Posing, body_parts: &[&Part], weapon_parts: &[Part], weapon_index: Option<usize>, f: usize) -> (Vec<Vec<Vec3>>, Tm) {
    let clip = posing.clip;
    let lookup = |name: &str| posing.world(f, name);
    let root = clip.world[f * clip.bones];
    let weapon_world = weapon_index.map_or(root, |i| clip.world[f * clip.bones + i]);
    let mut posed: Vec<Vec<Vec3>> = body_parts.iter().map(|part| part.posed(&lookup, &root)).collect();
    posed.extend(weapon_parts.iter().map(|part| part.posed(&lookup, &weapon_world)));
    (posed, weapon_world)
}

fn ancestors(parents: &[i32], bone: usize) -> impl Iterator<Item = usize> + '_ {
    std::iter::successors(Some(bone), |&b| usize::try_from(parents[b]).ok())
}

/// The hand bone and its descendants, minus the `Weapon` bone's subtree.
fn hand_subtree(parents: &[i32], index: &HashMap<String, usize>, hand: &str, weapon: Option<usize>) -> Vec<usize> {
    let Some(&hand) = index.get(hand) else { return Vec::new() };
    (0..parents.len()).filter(|&b| ancestors(parents, b).any(|a| a == hand) && !weapon.is_some_and(|w| ancestors(parents, b).any(|a| a == w))).collect()
}

fn turn_degrees(a: &Tm, b: &Tm) -> f64 {
    let trace: f64 = (0..3).flat_map(|r| (0..3).map(move |c| a[r][c] * b[r][c])).sum();
    ((trace - 1.0) / 2.0).clamp(-1.0, 1.0).acos().to_degrees()
}

fn moved(a: &Tm, b: &Tm) -> bool {
    turn_degrees(a, b) > MOTION_DEGREES || xform::translation_distance(a, b) > MOTION_UNITS
}

/// Whether a point sweeps: in every reference frame given, it is more than SWEEP_UNITS from where it was a frame
/// earlier or will be a frame later (`track` = its place there on the frames before, on and after; the clip's ends
/// have no neighbour). No reference frame: never.
fn sweeps(tracks: &[[Option<Vec3>; 3]]) -> bool {
    !tracks.is_empty() && tracks.iter().all(|[before, now, after]| [before, after].into_iter().flatten().any(|p| p.distance(now.unwrap_or(*p)) > SWEEP_UNITS))
}

fn near_rest(rests: impl Fn(usize) -> bool, f: usize, frames: usize) -> bool {
    (f.saturating_sub(REST_FRAMES)..=(f + REST_FRAMES).min(frames - 1)).any(rests)
}

struct Contact {
    frame: usize,
    part: usize,
    into: usize,
    depth: f32,
    swinging: bool,
}

fn clipping_verdict(contacts: &[Contact], names: &[String], max_swing: f32, max_held: f32) -> Value {
    let row = |c: &Contact| json!({"frame": c.frame, "part": names[c.part], "into": names[c.into], "depth": c.depth});
    let worst = |swing: bool| contacts.iter().filter(|c| c.swinging == swing).max_by(|a, b| a.depth.total_cmp(&b.depth)).map_or(Value::Null, row);
    let failures: Vec<Value> = contacts
        .iter()
        .filter(|c| c.depth > if c.swinging { max_swing } else { max_held })
        .map(|c| {
            let mut r = row(c);
            r["swinging"] = json!(c.swinging);
            r
        })
        .collect();
    json!({"max_swing": max_swing, "max_held": max_held, "ok": failures.is_empty(), "worst_swinging": worst(true), "worst_held": worst(false), "failures": failures})
}

pub struct CheckRequest {
    pub skeleton: PathBuf,
    pub clip: PathBuf,
    pub max_wrist: f64,
    /// With `weapon`: run the clipping gate on every frame.
    pub bodies: Vec<PathBuf>,
    pub weapon: Option<PathBuf>,
    pub max_swing: f32,
    pub max_held: f32,
    pub fingers: bool,
}

fn clipping_gate(posing: &Posing, request: &CheckRequest) -> Result<Value, String> {
    let (bodies, weapon) = load_models(&request.bodies, request.weapon.as_deref())?;
    let weapon = weapon.ok_or("--body needs --weapon")?;
    let names = part_names(&bodies, &request.bodies, Some((&weapon, request.weapon.as_deref().unwrap_or(Path::new("")))));
    let body_parts: Vec<&Part> = bodies.iter().flat_map(|b| &b.parts).collect();
    let nb = body_parts.len();
    let clip = posing.clip;
    let weapon_index = posing.index.get("weapon").copied();
    let all_bodies = (0..nb).fold(0u128, |m, b| m | 1u128.checked_shl(b as u32).unwrap_or(0));
    let skip_body_pairs: Vec<Vec<u128>> = body_parts.iter().map(|p| vec![all_bodies; p.vertices.len()]).collect();
    let all_parts: Vec<&Part> = body_parts.iter().copied().chain(&weapon.parts).collect();
    let posed: Vec<Vec<Vec<Vec3>>> = (0..clip.frames).map(|f| pose_frame(posing, &body_parts, &weapon.parts, weapon_index, f).0).collect();

    // Where a posed vertex is in a bone's own space on the frames around `f`.
    let inverse = |bone: usize| -> Vec<Tm> { (0..clip.frames).map(|f| xform::inverse_rigid(&clip.world[f * clip.bones + bone])).collect() };
    let hands: Vec<Vec<Tm>> = HAND_BONES.iter().filter_map(|n| posing.index.get(*n).copied()).map(inverse).collect();
    let part_bones: Vec<Vec<Tm>> = weapon.parts.iter().map(|part| inverse(part.bone.and_then(|b| posing.index.get(&b.to_ascii_lowercase()).copied()).or(weapon_index).unwrap_or(0))).collect();
    let track = |space: &[Tm], f: usize, surface: usize, v: usize| -> [Option<Vec3>; 3] {
        let at = |g: usize| point(posed[g][surface][v], &space[g]);
        [f.checked_sub(1).map(at), Some(at(f)), (f + 1 < clip.frames).then(|| at(f + 1))]
    };

    let heats: Vec<Vec<clipping::VertexDepth>> = posed
        .iter()
        .map(|frame| {
            let surfaces: Vec<Surface> = frame.iter().zip(&all_parts).map(|(points, p)| Surface { points, triangles: &p.triangles }).collect();
            clipping::penetration(&surfaces, nb, &skip_body_pairs)
        })
        .collect();
    let mut contacts = Vec::new();
    for f in 0..clip.frames {
        for w in 0..weapon.parts.len() {
            // Deepest (depth, body part) of this weapon part on the frame, passing through and held apart.
            let mut worst = [(0.0f32, 0usize); 2];
            let mut note = |depth: f32, into: usize, through: bool| {
                if depth > worst[usize::from(through)].0 {
                    worst[usize::from(through)] = (depth, into);
                }
            };
            let own = &heats[f][nb + w];
            for (v, (&depth, &into)) in own.depth.iter().zip(&own.into).enumerate().filter(|(_, (d, _))| **d > 0.0) {
                let rests = |g: usize| heats[g][nb + w].depth[v] > 0.0 && !sweeps(&hands.iter().map(|hand| track(hand, g, nb + w, v)).collect::<Vec<_>>());
                note(depth, into, !near_rest(rests, f, clip.frames));
            }
            for b in 0..nb {
                let inside = |g: usize, v: usize| heats[g][b].depth[v] > 0.0 && heats[g][b].into[v] == nb + w;
                for v in (0..heats[f][b].depth.len()).filter(|&v| inside(f, v)) {
                    let rests = |g: usize| inside(g, v) && !sweeps(&[track(&part_bones[w], g, b, v)]);
                    note(heats[f][b].depth[v], b, !near_rest(rests, f, clip.frames));
                }
            }
            for (through, (depth, into)) in worst.into_iter().enumerate().filter(|(_, (d, _))| *d > 0.0) {
                contacts.push(Contact { frame: f, part: nb + w, into, depth, swinging: through == 1 });
            }
        }
    }
    Ok(clipping_verdict(&contacts, &names, request.max_swing, request.max_held))
}

/// Per run of in-hand weapon motion, whether the thumb and the fingers moved with it. `weapon_in_hand` is the
/// `Weapon` bone in the hand's frame per frame; each joint series is that joint's local transform per frame.
fn fingers_verdict(weapon_in_hand: &[Tm], thumb: &[Vec<Tm>], fingers: &[Vec<Tm>]) -> (bool, Vec<Value>) {
    let moving: Vec<usize> = (1..weapon_in_hand.len()).filter(|&f| moved(&weapon_in_hand[f - 1], &weapon_in_hand[f])).collect();
    let mut runs: Vec<(usize, usize)> = Vec::new();
    for f in moving {
        match runs.last_mut() {
            Some(run) if f - run.1 - 1 <= RUN_GAP => run.1 = f,
            _ => runs.push((f, f)),
        }
    }
    let spread = |series: &[Tm], lo: usize, hi: usize, measure: &dyn Fn(&Tm, &Tm) -> f64| (lo..=hi).flat_map(|a| (a..=hi).map(move |b| measure(&series[a], &series[b]))).fold(0.0, f64::max);
    let travel = |joints: &[Vec<Tm>], lo: usize, hi: usize| joints.iter().map(|s| spread(s, lo, hi, &turn_degrees)).fold(0.0, f64::max);
    let mut report = Vec::new();
    for (start, end) in runs {
        let (weapon_turn, weapon_slide) = (spread(weapon_in_hand, start - 1, end, &turn_degrees), spread(weapon_in_hand, start - 1, end, &xform::translation_distance));
        if weapon_turn <= RUN_TURN && weapon_slide <= RUN_SLIDE {
            continue;
        }
        let (lo, hi) = (start.saturating_sub(RUN_PAD), (end + RUN_PAD).min(weapon_in_hand.len() - 1));
        let (thumb_travel, finger_travel) = (travel(thumb, lo, hi), travel(fingers, lo, hi));
        let still: Vec<&str> = [("thumb", thumb_travel), ("fingers", finger_travel)].iter().filter(|(_, t)| *t < FINGER_TRAVEL).map(|(n, _)| *n).collect();
        report.push(json!({"frames": [start, end], "weapon_turn": weapon_turn, "weapon_slide": weapon_slide, "thumb_travel": thumb_travel, "finger_travel": finger_travel, "still": still}));
    }
    (report.iter().all(|r| r["still"].as_array().is_some_and(|s| s.is_empty())), report)
}

fn fingers_gate(posing: &Posing, skeleton: &SkeletonRecord) -> Value {
    let clip = posing.clip;
    let parents = &skeleton.parent_indices;
    let hand = posing.index.get("weapon").and_then(|&w| ancestors(parents, w).find_map(|b| HAND_BONES.iter().position(|h| skeleton.bone_names[b].eq_ignore_ascii_case(h)).map(|side| (w, b, side))));
    let Some((weapon, hand, side)) = hand else { return json!({"ok": true, "skipped": "Weapon bone has no hand ancestor"}) };
    let prefix = ["R", "L"][side];
    let world = |f: usize, bone: usize| clip.world[f * clip.bones + bone];
    let weapon_in_hand: Vec<Tm> = (0..clip.frames).map(|f| xform::local(&world(f, weapon), &world(f, hand))).collect();
    let joints = |names: Vec<String>| -> Vec<Vec<Tm>> {
        names
            .iter()
            .filter_map(|n| posing.index.get(&n.to_ascii_lowercase()).copied())
            .filter_map(|j| usize::try_from(parents[j]).ok().map(|p| (0..clip.frames).map(|f| xform::local(&world(f, j), &world(f, p))).collect()))
            .collect()
    };
    let thumb = joints((1..=3).map(|k| format!("{prefix}Arm_Finger1{k}")).collect());
    let fingers = joints((2..=5).flat_map(|d| (1..=3).map(move |k| format!("{prefix}Arm_Finger{d}{k}"))).collect());
    let (ok, runs) = fingers_verdict(&weapon_in_hand, &thumb, &fingers);
    json!({"ok": ok, "hand": prefix, "runs": runs})
}

/// `modkit anim check`: the wrist report of one clip, plus the opt-in clipping and fingers gates.
pub fn check_clip(request: &CheckRequest) -> Result<Value, String> {
    if request.bodies.is_empty() != request.weapon.is_none() {
        return Err("the clipping gate needs both --body and --weapon".into());
    }
    let skeleton = load_skeleton_record(&request.skeleton)?;
    let bytes = std::fs::read(&request.clip).map_err(|e| format!("{}: {e}", request.clip.display()))?;
    let sampled = sample_clip(&bytes, &skeleton)?;
    let mut report = wrist_report(&max_core::clip::wrist_angles(&sampled, &skeleton), request.max_wrist);
    report["clip"] = json!(request.clip.display().to_string());
    report["frames"] = json!(sampled.frames);
    if request.weapon.is_some() || request.fingers {
        let posing = make_posing(&request.skeleton, &skeleton, &sampled);
        let mut ok = report["ok"] == json!(true);
        if request.weapon.is_some() {
            let gate = clipping_gate(&posing, request)?;
            ok &= gate["ok"] == json!(true);
            report["clipping"] = gate;
        }
        if request.fingers {
            let gate = fingers_gate(&posing, &skeleton);
            ok &= gate["ok"] == json!(true);
            report["fingers"] = gate;
        }
        report["ok"] = json!(ok);
    }
    Ok(report)
}

/// Posed frames of a clip with bodies and an optional weapon. Returns the sheet and clip facts as JSON.
/// One frame from a pose file: {bone name: {"rows": [x, y, z axes], "t": [x, y, z]}}, model space, names matched
/// without case; the skeleton's other bones stay at rest. A posing solver's output drawn without writing a clip.
fn pose_clip(bytes: &[u8], skeleton: &SkeletonRecord) -> Result<SampledClip, String> {
    let bones: HashMap<String, Tm> = serde_json::from_slice::<HashMap<String, PoseBone>>(bytes)
        .map_err(|e| format!("pose: {e}"))?
        .into_iter()
        .map(|(name, b)| (name.to_ascii_lowercase(), [b.rows[0], b.rows[1], b.rows[2], b.t]))
        .collect();
    let rest = xform::world_matrices(&skeleton.reference_pose, &skeleton.parent_indices);
    let world = skeleton.bone_names.iter().zip(&rest).map(|(name, rest)| bones.get(&name.to_ascii_lowercase()).copied().unwrap_or(*rest)).collect();
    Ok(SampledClip { fps: 30.0, frames: 1, bones: skeleton.bone_count, world, root_motion: vec![xform::IDENTITY], events: Vec::new(), additive: false, warnings: Vec::new() })
}

#[derive(Deserialize)]
struct PoseBone {
    rows: [[f64; 3]; 3],
    t: [f64; 3],
}

pub fn render_clip(request: &ClipRequest) -> Result<(RgbaImage, Value), String> {
    let skeleton = load_skeleton_record(&request.skeleton)?;
    let bytes = std::fs::read(&request.clip).map_err(|e| format!("{}: {e}", request.clip.display()))?;
    let clip = if request.clip.extension().is_some_and(|e| e.eq_ignore_ascii_case("json")) { pose_clip(&bytes, &skeleton)? } else { sample_clip(&bytes, &skeleton)? };
    let wrists = max_core::clip::wrist_angles(&clip, &skeleton);
    let posing = make_posing(&request.skeleton, &skeleton, &clip);
    let (bodies, weapon) = load_models(&request.bodies, request.weapon.as_deref())?;

    let weapon_parts = weapon.as_ref().map_or(&[][..], |w| &w.parts[..]);
    let part_names = part_names(&bodies, &request.bodies, weapon.as_ref().zip(request.weapon.as_deref()));
    let body_parts: Vec<&Part> = bodies.iter().flat_map(|b| &b.parts).collect();
    // Overlap by design between bodies: shapes of one NIF (armor and its decal, a body and its meat caps), and what
    // already overlaps at the skeleton's rest pose (frame under armor) or in the clip's first frame (the stance the
    // clip starts from, where skinned frame and armor bend apart).
    let rest_mask = if request.clipping {
        let file_of: Vec<usize> = bodies.iter().enumerate().flat_map(|(i, b)| std::iter::repeat_n(i, b.parts.len())).collect();
        let siblings: Vec<u128> = file_of.iter().map(|&f| file_of.iter().enumerate().filter(|(_, g)| **g == f).fold(0u128, |m, (b, _)| m | 1u128.checked_shl(b as u32).unwrap_or(0))).collect();
        let mask_at = |lookup: &dyn Fn(&str) -> Option<Tm>, root: &Tm| {
            let points: Vec<Vec<Vec3>> = body_parts.iter().map(|p| p.posed(lookup, root)).collect();
            let surfaces: Vec<Surface> = points.iter().zip(&body_parts).map(|(points, p)| Surface { points, triangles: &p.triangles }).collect();
            clipping::rest_mask(&surfaces, surfaces.len())
        };
        let at_rest = mask_at(&|name: &str| posing.world_in(&posing.rest, name), &posing.rest[0]);
        let at_start = mask_at(&|name: &str| posing.world(0, name), &clip.world[0]);
        at_rest.into_iter().zip(at_start).zip(&siblings).map(|((rest, start), same)| rest.into_iter().zip(start).map(|(r, s)| r | s | same).collect()).collect()
    } else {
        Vec::new()
    };
    let mut clipping_report = Vec::new();
    let mut legend: Vec<(String, [u8; 3])> = Vec::new();
    if !bodies.is_empty() {
        legend.push(("body".into(), BODY_COLOR));
    }
    if request.clipping {
        legend.push((format!("clipping {HEAT_YELLOW} / {HEAT_RED} units"), [255, 0, 0]));
    }
    let weapon_colors = part_colors(0, weapon_parts.len());
    if request.color_parts {
        legend.extend(weapon_parts.iter().enumerate().map(|(i, p)| (legend_label(i, p), weapon_colors[i])));
    } else if !weapon_parts.is_empty() {
        legend.push(("weapon".into(), WEAPON_COLOR));
    }

    let first_person = skeleton.bone_names.iter().any(|b| b == "Camera") && request.skeleton.to_string_lossy().to_ascii_lowercase().contains("1stperson");
    let views = if request.views.is_empty() {
        let mut views = vec![View::Side, View::ThreeQuarter, View::CloseUp];
        if first_person {
            views.insert(0, View::FirstPerson);
        }
        views
    } else {
        request.views.clone()
    };

    let wanted = request.frames.resolve(clip.frames);
    if wanted.is_empty() {
        return Err(format!("no requested frame is inside the clip (0..{})", clip.frames));
    }
    let weapon_index = posing.index.get("weapon").copied();
    let mut frames = Vec::with_capacity(wanted.len());
    let hand_bones = HAND_BONES.map(|name| hand_subtree(&skeleton.parent_indices, &posing.index, name, weapon_index));
    for f in &wanted {
        let f = *f;
        let bent: String = wrists.iter().filter(|w| w.bend[f] > WRIST_LIMIT).map(|w| format!("  {} wrist {:.0} deg", w.side, w.bend[f])).collect();
        let hands = hand_bones.each_ref().map(|bones| {
            let points: Vec<Vec3> = bones.iter().map(|&b| point(Vec3::ZERO, &clip.world[f * clip.bones + b])).collect();
            (!points.is_empty()).then(|| {
                let (lo, hi) = bounds(points);
                HandFrame { center: (lo + hi) * 0.5, radius: (hi - lo).length() * 0.5 + HAND_MARGIN }
            })
        });
        let mut frame = Frame { label: format!("f{f} {:.2}s{bent}", f as f32 / clip.fps), meshes: Vec::new(), markers: Vec::new(), weapon: None, eye: posing.eye(f), hands };
        let (posed, weapon_world) = pose_frame(&posing, &body_parts, weapon_parts, weapon_index, f);
        let all_parts: Vec<&Part> = body_parts.iter().copied().chain(weapon_parts).collect();
        let heat = if request.clipping {
            let surfaces: Vec<Surface> = posed.iter().zip(&all_parts).map(|(points, p)| Surface { points, triangles: &p.triangles }).collect();
            let heat = clipping::penetration(&surfaces, body_parts.len(), &rest_mask);
            let worst = heat.iter().enumerate().flat_map(|(a, h)| h.depth.iter().zip(&h.into).map(move |(d, b)| (*d, a, *b))).max_by(|x, y| x.0.total_cmp(&y.0)).filter(|w| w.0 > 0.0);
            let over_one = heat.iter().flat_map(|h| &h.depth).filter(|d| **d > 1.0).count();
            clipping_report.push(match worst {
                Some((depth, a, b)) => json!({"frame": f, "worst": depth, "part": part_names[a], "into": part_names[b], "vertices_over_1": over_one}),
                None => json!({"frame": f, "worst": 0.0, "part": null, "into": null, "vertices_over_1": 0}),
            });
            heat
        } else {
            Vec::new()
        };
        for (i, points) in posed.iter().enumerate() {
            let color = match i.checked_sub(body_parts.len()) {
                None => BODY_COLOR,
                Some(w) if request.color_parts => weapon_colors[w],
                Some(_) => WEAPON_COLOR,
            };
            let mut mesh = RenderMesh::new(color, points, &all_parts[i].triangles);
            if request.clipping {
                mesh = mesh.with_heat(&heat[i].depth, &all_parts[i].triangles);
            }
            frame.meshes.push(mesh);
        }
        let mut weapon_points: Vec<Vec3> = posed[body_parts.len()..].concat();
        if weapon_points.is_empty() {
            let origin = point(Vec3::ZERO, &weapon_world);
            weapon_points.extend([origin - Vec3::splat(25.0), origin + Vec3::splat(25.0)]);
        }
        frame.weapon = Some(weapon_frame(weapon_points, &weapon_world));
        for mark in &request.points {
            let anchor = posing.world(f, mark.bone.as_deref().unwrap_or("Weapon")).unwrap_or(xform::IDENTITY);
            frame.markers.push(Marker { label: mark.name.clone(), position: point(Vec3::from_array(mark.position), &anchor), color: MARKER_COLOR, small: false });
        }
        for wanted_bone in &request.bones {
            let needle = wanted_bone.to_ascii_lowercase();
            for (bone, name) in posing.skeleton.bone_names.iter().enumerate() {
                if name.to_ascii_lowercase().contains(&needle) {
                    let position = point(Vec3::ZERO, &clip.world[f * clip.bones + bone]);
                    frame.markers.push(Marker { label: name.clone(), position, color: BONE_MARKER_COLOR, small: true });
                }
            }
        }
        frames.push(frame);
    }

    let name = request.clip.file_name().map_or(String::new(), |n| n.to_string_lossy().into_owned());
    let title = format!("{name}  {} frames, {} fps{}", clip.frames, clip.fps.round(), if clip.additive { ", additive" } else { "" });
    let image = contact_sheet(&Sheet { title: &title, frames: &frames, views: &views, legend: &legend, cell: request.cell })?;
    let events: Vec<Value> = clip.events.iter().map(|(t, e)| json!({"time": t, "text": e})).collect();
    Ok((image, json!({"clip": name, "frames": clip.frames, "fps": clip.fps, "additive": clip.additive, "events": events, "shown_frames": wanted, "warnings": clip.warnings, "clipping": clipping_report, "wrists": wrist_report(&wrists, WRIST_LIMIT)})))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roll(degrees: f64) -> Tm {
        let (s, c) = degrees.to_radians().sin_cos();
        [[c, s, 0.0], [-s, c, 0.0], [0.0, 0.0, 1.0], [0.0, 0.0, 0.0]]
    }

    fn series(degrees: impl Fn(usize) -> f64, frames: usize) -> Vec<Tm> {
        (0..frames).map(|f| roll(degrees(f))).collect()
    }

    #[test]
    fn a_camera_rolled_about_its_view_axis_still_looks_ahead() {
        // The first-person Camera bone at rest: X right, Y up, Z back.
        let rest: Tm = [[1.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, -1.0, 0.0], [0.0, 0.0, 120.0]];
        let turned = turn_from_rest(&xform::mul(&roll(30.0), &rest), &rest);
        let (s, c) = 30f64.to_radians().sin_cos();
        for (got, want) in turned[1].iter().chain(&turned[2]).zip([0.0, 1.0, 0.0, -s, 0.0, c]) {
            assert!((got - want).abs() < 1e-9, "forward and up: {turned:?}");
        }
    }

    #[test]
    fn a_vertex_fast_against_both_hands_sweeps_and_one_a_hand_carries_is_held() {
        let at = |x: f32| Some(Vec3::new(x, 0.0, 0.0));
        let (fast, carried, slow) = ([at(0.0), at(2.0), at(4.0)], [at(0.0), at(0.0), at(0.0)], [at(0.0), at(0.5), at(1.0)]);
        assert!(sweeps(&[fast, fast]));
        assert!(!sweeps(&[fast, carried]));
        assert!(!sweeps(&[slow, slow]));
        assert!(sweeps(&[[None, at(0.0), at(2.0)]]));
        assert!(!sweeps(&[]));
        assert!(near_rest(|g| g == 5, 3, 10) && near_rest(|g| g == 0, 2, 10) && !near_rest(|g| g == 6, 3, 10));
        let names = vec!["body".to_string(), "blade".to_string()];
        let contact = |swinging| Contact { frame: 2, part: 1, into: 0, depth: 0.6, swinging };
        assert_eq!(clipping_verdict(&[contact(false)], &names, 0.25, 0.8)["ok"], json!(true));
        let verdict = clipping_verdict(&[contact(true)], &names, 0.25, 0.8);
        assert_eq!(verdict["ok"], json!(false));
        assert_eq!(verdict["failures"][0]["part"], json!("blade"));
        assert_eq!(verdict["worst_swinging"]["frame"], json!(2));
        assert!(verdict["worst_held"].is_null());
    }

    #[test]
    fn a_weapon_rolling_in_the_hand_needs_the_thumb_and_fingers_to_move() {
        let rolling = series(|f| f as f64 * 5.0, 9);
        let frozen = vec![series(|_| 0.0, 9)];
        let turning = vec![series(|f| f as f64 * 1.5, 9)];
        let (ok, runs) = fingers_verdict(&rolling, &frozen, &turning);
        assert!(!ok);
        assert_eq!(runs[0]["still"], json!(["thumb"]));
        assert_eq!(runs[0]["frames"], json!([1, 8]));
        assert!(fingers_verdict(&rolling, &turning, &turning).0);
        let (ok, runs) = fingers_verdict(&series(|_| 0.0, 9), &frozen, &frozen);
        assert!(ok && runs.is_empty());
    }
}
