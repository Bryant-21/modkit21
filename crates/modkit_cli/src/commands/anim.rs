use super::GroupArgs;
use super::havok::{missing_command, parse_group};
use crate::error::CliError;
use crate::output::{Ctx, output};
use clap::{Parser, Subcommand};
use serde_json::{Map, Value, json};
use std::path::PathBuf;

#[derive(Parser, Debug)]
#[command(name = "anim", disable_help_flag = true, disable_help_subcommand = true)]
pub struct AnimCli {
    #[command(subcommand)]
    command: Option<AnimCommand>,
}

#[derive(Subcommand, Debug)]
enum AnimCommand {
    /// Encode or split the two CRC32 words of a SubgraphIdentifier.
    #[command(name = "subgraph-id")]
    SubgraphId {
        #[command(subcommand)]
        command: Option<SubgraphIdCommand>,
    },
    /// Retarget an FO4 clip between any two actors: human, supermutant, powerarmor, or a folder under Meshes/Actors.
    Retarget {
        clip: PathBuf,
        #[arg(long)]
        from: String,
        #[arg(long)]
        to: String,
        #[arg(short = 'o', long = "output")]
        output: PathBuf,
        /// Bone map YAML (same schema as the built-in maps); default: built-in, else suggested.
        #[arg(long)]
        map: Option<PathBuf>,
        /// A matching pose pair (first frames): a source clip and a target clip, e.g. both actors' wpnidleready
        /// with this weapon. The target keeps its own stance and grip; without it, changes are measured from rest.
        #[arg(long, num_args = 2, value_names = ["SOURCE_CLIP", "TARGET_CLIP"])]
        pose: Option<Vec<PathBuf>>,
        /// With --pose: hold the weapon this many units further out in front of the target's chest once it has
        /// left the pose (armor that stands out further than the source's body, e.g. power armor).
        #[arg(long, requires = "pose")]
        clearance: Option<f32>,
        /// With --pose: also hold the weapon this many units to the target's right (negative: left) once it has left
        /// the pose, so an arm reaching across a bulky chest keeps its elbow off it.
        #[arg(long, requires = "pose")]
        clearance_right: Option<f32>,
        /// With --pose: swing each elbow this many degrees further out around the shoulder-to-hand line once it
        /// has left the pose (arms bulkier than the source's, e.g. power armor's into its chest plate).
        #[arg(long, requires = "pose")]
        elbow_out: Option<f32>,
    },
    /// One clip's body under another clip's right arm and gun, keeping the base clip's root motion and events.
    Composite {
        base: PathBuf,
        #[arg(long)]
        body: PathBuf,
        #[arg(long)]
        skeleton: PathBuf,
        #[arg(short = 'o', long = "output")]
        output: PathBuf,
        /// Take the left arm from this clip, held against the chest.
        #[arg(long = "left-arm")]
        left_arm: Option<PathBuf>,
        /// Stretch the body clip over the base clip's length and scale root travel to its stride, instead of looping it.
        #[arg(long)]
        warp: bool,
        /// Both arms and the gun ride the chest as in the base clip (reloads, throws).
        #[arg(long = "two-handed")]
        two_handed: bool,
        /// The body clip also drives the gun arm; the hand keeps its grip on the gun.
        #[arg(long = "loose-gun-arm")]
        loose_gun_arm: bool,
    },
    /// First-person clip(s) to third person: the gun, hands and gun parts from the first-person clip, the body from a
    /// third-person base clip's first frame. With folders, each base clip (searched recursively, e.g. its Player and
    /// Synth copies) whose file name is a first-person clip is converted to the same place under the output.
    #[command(name = "to-third-person")]
    ToThirdPerson {
        /// A first-person .hkx, or a folder of them (its own files only).
        clip: PathBuf,
        /// The third-person base: a .hkx, or a folder searched recursively.
        #[arg(long)]
        base: PathBuf,
        #[arg(short = 'o', long = "output")]
        output: PathBuf,
    },
    /// Draw a clip's posed frames as a labelled PNG contact sheet (offscreen).
    Render(super::weapon::AnimRenderArgs),
    /// Validate a clip: each wrist's worst bend and roll from a straight wrist, and the frames bent past the limit.
    Check {
        clip: PathBuf,
        #[arg(long)]
        skeleton: PathBuf,
        /// Degrees of wrist bend that fail the check.
        #[arg(long, default_value_t = weapon_fit::sheet::WRIST_LIMIT)]
        max_wrist: f64,
        /// Actor body or armor NIF, repeatable; with --weapon, fails any frame where the weapon clips into the body.
        #[arg(long = "body", requires = "weapon")]
        bodies: Vec<PathBuf>,
        /// Weapon NIF, posed on the clip's weapon bone; needs --body.
        #[arg(long, requires = "bodies")]
        weapon: Option<PathBuf>,
        /// Deepest a weapon vertex travelling more than a unit a frame against both hands may sit in the body.
        #[arg(long, default_value_t = weapon_fit::sheet::MAX_SWING_DEPTH)]
        max_swing: f32,
        /// Deepest a slower one may (a fist on a handle, the hinge end of a swinging part).
        #[arg(long, default_value_t = weapon_fit::sheet::MAX_HELD_DEPTH)]
        max_held: f32,
        /// Fail a weapon that turns or slides in the hand while the thumb or the fingers stay still.
        #[arg(long)]
        fingers: bool,
        /// Report a failure without a nonzero exit.
        #[arg(long)]
        no_fail: bool,
    },
    /// Each frame's model-space transform of the named bones: rotation rows (each a local axis) then translation.
    Sample {
        clip: PathBuf,
        #[arg(long)]
        skeleton: PathBuf,
        /// Comma-separated bone names (case-insensitive); default every bone.
        #[arg(long)]
        bones: Option<String>,
    },
    /// A skeleton's trunk and limbs by bone name (the detection the CAT rig builder uses).
    Limbs { skeleton: PathBuf },
    /// Retarget a folder of FO4 clips onto another actor's layout, with a mapping report.
    #[command(name = "retarget-set")]
    RetargetSet {
        src_dir: PathBuf,
        #[arg(long)]
        from: String,
        #[arg(long)]
        to: String,
        #[arg(short = 'o', long = "output")]
        output: PathBuf,
        /// Bone map YAML (same schema as the built-in maps); default: built-in, else suggested.
        #[arg(long)]
        map: Option<PathBuf>,
        /// A matching pose pair for every clip of the set (see `retarget --pose`).
        #[arg(long, num_args = 2, value_names = ["SOURCE_CLIP", "TARGET_CLIP"])]
        pose: Option<Vec<PathBuf>>,
    },
}

#[derive(Subcommand, Debug)]
enum SubgraphIdCommand {
    /// Calculate an identifier using the native CK-compatible algorithm.
    Encode {
        behavior: String,
        /// SAPT path, self first then parents; repeatable. Preserve authored case.
        #[arg(long = "path")]
        paths: Vec<String>,
    },
    /// Split a decimal or 0x-prefixed ID. Hashes cannot recover original paths.
    Decode { value: String },
}

#[cfg(test)]
pub(super) fn command() -> clap::Command {
    <AnimCli as clap::CommandFactory>::command()
}

pub fn run(args: &GroupArgs, ctx: &Ctx) -> Result<(), CliError> {
    let Some(cli) = parse_group::<AnimCli>("anim", args)? else { return Ok(()) };
    match cli.command {
        None => Err(missing_command(&["anim"], args)),
        Some(AnimCommand::SubgraphId { command: None }) => Err(missing_command(&["anim", "subgraph-id"], args)),
        Some(AnimCommand::SubgraphId { command: Some(SubgraphIdCommand::Encode { behavior, paths }) }) => {
            let chain: Vec<&str> = paths.iter().map(String::as_str).collect();
            let id = ck_native::anim_text_data::core::subgraph_id(&behavior, &chain);
            let mut data = id_report(id);
            data.insert("behavior".into(), json!(behavior));
            data.insert("paths".into(), json!(paths));
            output(Value::Object(data), ctx, None, false, &[])
        }
        Some(AnimCommand::SubgraphId { command: Some(SubgraphIdCommand::Decode { value }) }) => {
            let id = parse_identifier(&value)?;
            let mut data = id_report(id);
            data.insert("reversible".into(), json!(false));
            output(Value::Object(data), ctx, None, false, &[])
        }
        Some(AnimCommand::Retarget { clip, from, to, output: out, map, pose, clearance, clearance_right, elbow_out }) => {
            output(super::anim_retarget::retarget_clip(&clip, &from, &to, &out, map.as_deref(), pose.as_deref(), (clearance_right, clearance), elbow_out)?, ctx, None, false, &[])
        }
        Some(AnimCommand::Composite { base, body, skeleton, output: out, left_arm, warp, two_handed, loose_gun_arm }) => {
            output(super::anim_retarget::composite_clip(&base, &body, &skeleton, &out, left_arm.as_deref(), warp, two_handed, loose_gun_arm)?, ctx, None, false, &[])
        }
        Some(AnimCommand::ToThirdPerson { clip, base, output: out }) => {
            output(super::anim_retarget::to_third_person(&clip, &base, &out)?, ctx, None, false, &[])
        }
        Some(AnimCommand::Render(render)) => output(super::weapon::anim_render(render)?, ctx, None, false, &[]),
        Some(AnimCommand::Check { clip, skeleton, max_wrist, bodies, weapon, max_swing, max_held, fingers, no_fail }) => {
            let request = weapon_fit::sheet::CheckRequest { skeleton, clip: clip.clone(), max_wrist, bodies, weapon, max_swing, max_held, fingers };
            let report = weapon_fit::sheet::check_clip(&request).map_err(CliError::failed)?;
            let mut failures = Vec::new();
            if report["wrists"].as_array().is_some_and(|w| w.iter().any(|w| w["frames_over"].as_array().is_some_and(|f| !f.is_empty()))) {
                failures.push(format!("a wrist bends past {max_wrist} degrees"));
            }
            for failure in report["clipping"]["failures"].as_array().into_iter().flatten().take(3) {
                failures.push(format!("clipping: frame {} {} into {} ({:.2} units)", failure["frame"], failure["part"], failure["into"], failure["depth"].as_f64().unwrap_or(0.0)));
            }
            for run in report["fingers"]["runs"].as_array().into_iter().flatten().filter(|r| !r["still"].as_array().is_none_or(|s| s.is_empty())) {
                failures.push(format!("fingers: frames {}-{} weapon moves in the hand, still: {}", run["frames"][0], run["frames"][1], run["still"]));
            }
            output(report, ctx, None, false, &[])?;
            if !failures.is_empty() && !no_fail {
                return Err(CliError::failed(format!("{}: {}", clip.display(), failures.join("; "))));
            }
            Ok(())
        }
        Some(AnimCommand::Sample { clip, skeleton, bones }) => output(sample(&clip, &skeleton, bones.as_deref())?, ctx, None, false, &[]),
        Some(AnimCommand::Limbs { skeleton }) => output(limbs(&skeleton)?, ctx, None, false, &[]),
        Some(AnimCommand::RetargetSet { src_dir, from, to, output: out, map, pose }) => {
            output(super::anim_retarget::retarget_set(&src_dir, &from, &to, &out, map.as_deref(), pose.as_deref())?, ctx, None, false, &[])
        }
    }
}

fn sample(clip: &std::path::Path, skeleton: &std::path::Path, bones: Option<&str>) -> Result<Value, CliError> {
    let skeleton = max_core::load_skeleton(&skeleton.display().to_string()).map_err(CliError::failed)?.record;
    let bytes = std::fs::read(clip).map_err(|e| CliError::failed(format!("{}: {e}", clip.display())))?;
    let sampled = max_core::clip::sample_clip(&bytes, &skeleton).map_err(CliError::failed)?;
    let picked: Vec<usize> = match bones {
        None => (0..skeleton.bone_count).collect(),
        Some(list) => list
            .split(',')
            .map(|name| {
                let name = name.trim();
                skeleton.bone_names.iter().position(|n| n.eq_ignore_ascii_case(name)).ok_or_else(|| CliError::usage(format!("no bone {name:?} in {}", skeleton.name)))
            })
            .collect::<Result<_, _>>()?,
    };
    let frames: Vec<Vec<Value>> = (0..sampled.frames).map(|f| picked.iter().map(|&b| json!(sampled.world[f * sampled.bones + b])).collect()).collect();
    Ok(json!({
        "fps": sampled.fps,
        "frames": sampled.frames,
        "additive": sampled.additive,
        "bones": picked.iter().map(|&b| &skeleton.bone_names[b]).collect::<Vec<_>>(),
        "world": frames,
        "warnings": sampled.warnings,
    }))
}

fn limbs(skeleton: &std::path::Path) -> Result<Value, CliError> {
    use max_core::skeleton_limbs::{LimbKind, Placement, Side, detect_limbs};
    let record = max_core::load_skeleton(&skeleton.display().to_string()).map_err(CliError::failed)?.record;
    let found = detect_limbs(&record.bone_names, &record.parent_indices);
    let name = |b: &usize| record.bone_names[*b].clone();
    let one = |b: Option<usize>| b.as_ref().map(name);
    let many = |bones: &[usize]| bones.iter().map(name).collect::<Vec<_>>();
    let limbs: Vec<Value> = found
        .limbs
        .iter()
        .map(|l| {
            json!({
                "side": if l.side == Side::Left { "L" } else { "R" },
                "kind": if l.kind == LimbKind::Arm { "arm" } else { "leg" },
                "placement": match l.placement { Placement::Front => Some("front"), Placement::Rear => Some("rear"), Placement::Unspecified => None },
                "collar": one(l.collar),
                "upper": name(&l.upper),
                "mid": many(&l.mid),
                "end": name(&l.end),
                "tips": many(&l.tips),
                "digits": l.digits.iter().map(|d| json!({"finger": d.finger, "bones": many(&d.bones)})).collect::<Vec<_>>(),
                "upper_twists": many(&l.upper_twists),
                "mid_twists": many(&l.mid_twists),
            })
        })
        .collect();
    Ok(json!({
        "root": one(found.root),
        "com": one(found.com),
        "pelvis": one(found.pelvis),
        "spine": many(&found.spine),
        "chest": one(found.chest),
        "neck": many(&found.neck),
        "head": one(found.head),
        "tails": found.tails.iter().map(|t| many(t)).collect::<Vec<_>>(),
        "limbs": limbs,
    }))
}

fn id_report(value: u64) -> Map<String, Value> {
    let mut data = Map::new();
    data.insert("id".into(), json!(value.to_string()));
    data.insert("hex".into(), json!(format!("{value:016X}")));
    data.insert("behavior_crc32".into(), json!(format!("{:08X}", value & 0xFFFF_FFFF)));
    data.insert("path_chain_crc32".into(), json!(format!("{:08X}", value >> 32)));
    data.insert("filename".into(), json!(format!("{value}.txt")));
    data
}

fn parse_identifier(text: &str) -> Result<u64, CliError> {
    let trimmed = text.trim();
    let lower = trimmed.to_ascii_lowercase();
    let parsed = match lower.strip_prefix("0x") {
        Some(hex) => i128::from_str_radix(hex, 16),
        None => trimmed.parse::<i128>(),
    };
    let number = parsed.map_err(|_| CliError::usage("Expected a decimal or 0x-prefixed 64-bit identifier"))?;
    u64::try_from(number).map_err(|_| CliError::usage("Identifier must be an unsigned 64-bit integer"))
}
