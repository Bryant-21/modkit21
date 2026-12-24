//! `modkit cloth`: thin wrappers over `havok_native::api` and `nif_core_native::cloth`. The only logic here is the
//! summaries, template/region glue and text output.

use super::GroupArgs;
use super::havok::{missing_command, parse_group, require_file};
use crate::error::{CliError, is_json_format};
use crate::output::{Ctx, output};
use crate::pyjson::{float_repr, py_repr, py_repr_str, py_str};
use clap::{Parser, Subcommand};
use havok_native::api;
use nif_core_native::cloth as nif_cloth;
use serde_json::{Map, Value, json};
use std::fmt::Display;
use std::io::Write as _;
use std::path::{Path, PathBuf};

#[derive(Parser, Debug)]
#[command(name = "cloth", disable_help_flag = true, disable_help_subcommand = true)]
struct ClothCli {
    #[command(subcommand)]
    command: Option<ClothCommand>,
}

#[derive(Subcommand, Debug)]
enum ClothCommand {
    Inspect {
        nif_path: PathBuf,
    },
    Extract {
        nif_path: PathBuf,
        #[arg(short, long)]
        out: Option<PathBuf>,
    },
    Pack {
        hkx_path: PathBuf,
        #[arg(long = "into")]
        source_nif: Option<PathBuf>,
        #[arg(short, long)]
        out: Option<PathBuf>,
    },
    Solve {
        nif_path: PathBuf,
        #[arg(short = 'n', long, default_value_t = 120)]
        frames: i64,
        #[arg(long, default_value_t = 4)]
        substeps: i64,
        #[arg(long, default_value_t = 8)]
        iterations: i64,
        #[arg(long = "gravity-z", default_value_t = -686.7, allow_hyphen_values = true)]
        gravity_z: f64,
        #[arg(long, num_args = 3, allow_hyphen_values = true, value_names = ["X", "Y", "Z"])]
        wind: Option<Vec<f64>>,
        #[arg(long, default_value_t = 0.999, allow_hyphen_values = true)]
        damping: f64,
        #[arg(short, long)]
        out: Option<PathBuf>,
    },
    Bake {
        setup_json: PathBuf,
        #[arg(long = "into")]
        source_nif: Option<PathBuf>,
        #[arg(short, long)]
        out: Option<PathBuf>,
        #[arg(long)]
        material: Option<String>,
    },
    Import {
        nif_path: PathBuf,
        #[arg(short, long)]
        out: Option<PathBuf>,
    },
    Dump {
        nif_path: PathBuf,
    },
    Validate {
        nif_path: PathBuf,
    },
    Template {
        #[command(subcommand)]
        command: Option<TemplateCommand>,
    },
    Region {
        #[command(subcommand)]
        command: Option<RegionCommand>,
    },
    Tweak(Box<TweakArgs>),
    /// Hair physics for a hair NIF (or every hair NIF under a folder) that has none.
    AddHair {
        path: PathBuf,
        #[arg(short, long)]
        out: Option<PathBuf>,
        /// The actor skeleton NIF; default: the human skeleton from FO4's data.
        #[arg(long)]
        skeleton: Option<PathBuf>,
    },
}

#[derive(Subcommand, Debug)]
enum TemplateCommand {
    List,
    Show {
        name: String,
    },
    Apply {
        name: String,
        #[arg(long = "into")]
        source_nif: Option<PathBuf>,
        #[arg(short, long)]
        out: Option<PathBuf>,
        #[arg(long)]
        material: Option<String>,
    },
}

#[derive(Subcommand, Debug)]
enum RegionCommand {
    Topologies,
    Show {
        name: String,
    },
    Generate {
        setup_json: PathBuf,
        #[arg(long = "topology", default_value = "thin_cloth")]
        topology_name: String,
        #[arg(long)]
        material: Option<String>,
        #[arg(long = "into")]
        source_nif: Option<PathBuf>,
        #[arg(short, long)]
        out: Option<PathBuf>,
        #[arg(long = "parent-bone", default_value = "COM")]
        parent_bone: String,
        #[arg(long = "bone-rows", default_value_t = 4)]
        bone_rows: i64,
        #[arg(long = "bone-cols", default_value_t = 4)]
        bone_cols: i64,
    },
}

#[derive(clap::Args, Debug)]
struct TweakArgs {
    nif_path: PathBuf,
    #[arg(short, long)]
    out: Option<PathBuf>,
    #[arg(long, allow_hyphen_values = true)]
    mass: Option<f64>,
    #[arg(long, allow_hyphen_values = true)]
    radius: Option<f64>,
    #[arg(long, allow_hyphen_values = true)]
    friction: Option<f64>,
    #[arg(long = "stiffness-scale", allow_hyphen_values = true)]
    stiffness_scale: Option<f64>,
    #[arg(long = "stiffness-class")]
    stiffness_class: Option<String>,
    #[arg(long = "gravity-z", allow_hyphen_values = true)]
    gravity_z: Option<f64>,
    #[arg(long, allow_hyphen_values = true)]
    damping: Option<f64>,
    #[arg(long = "collision-tolerance", allow_hyphen_values = true)]
    collision_tolerance: Option<f64>,
    #[arg(long)]
    substeps: Option<i64>,
    #[arg(long)]
    iterations: Option<i64>,
    #[arg(long = "capsule-radius-scale", allow_hyphen_values = true)]
    capsule_radius_scale: Option<f64>,
}

/// Failures are reported as `error: <text>` on stderr with a command-specific exit code.
fn die(message: impl Display, code: i32) -> ! {
    let _ = std::io::stdout().flush();
    eprintln!("error: {message}");
    exit_with(code)
}

fn exit_with(code: i32) -> ! {
    let _ = std::io::stdout().flush();
    let _ = std::io::stderr().flush();
    std::process::exit(code)
}

/// Click's missing required option.
fn required<'a>(value: &'a Option<PathBuf>, hint: &str) -> Result<&'a Path, CliError> {
    value.as_deref().ok_or_else(|| CliError::usage(format!("Missing option {hint}.")))
}

fn require_into(value: &Option<PathBuf>) -> Result<&Path, CliError> {
    let path = required(value, "'--into'")?;
    require_file("'--into'", path)?;
    Ok(path)
}

/// Python `str(Path)`: backslashes on Windows.
fn path_str(path: &Path) -> String {
    let text = path.display().to_string();
    if cfg!(windows) { text.replace('/', "\\") } else { text }
}

fn file_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

fn write_output(path: &Path, bytes: impl AsRef<[u8]>) -> Result<(), CliError> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).map_err(CliError::io)?;
    }
    std::fs::write(path, bytes).map_err(CliError::io)
}

/// Python text-mode writes translate newlines on Windows.
fn write_text(path: &Path, text: &str) -> Result<(), CliError> {
    if cfg!(windows) { write_output(path, text.replace('\n', "\r\n")) } else { write_output(path, text) }
}

fn extract_blob(nif_path: &Path) -> Result<Vec<u8>, String> {
    let bytes = std::fs::read(nif_path).map_err(|e| e.to_string())?;
    nif_cloth::extract_cloth_blob(&bytes).map_err(|e| e.to_string())
}

fn read_json(text: &str) -> Value {
    serde_json::from_str(text).expect("native cloth API returns valid JSON")
}

fn load_json(path: &Path) -> Result<Value, String> {
    let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    serde_json::from_str(&text).map_err(|e| e.to_string())
}

fn is_json(ctx: &Ctx) -> bool {
    is_json_format(&ctx.fmt)
}

#[cfg(test)]
pub(super) fn command() -> clap::Command {
    <ClothCli as clap::CommandFactory>::command()
}

pub fn run(args: &GroupArgs, ctx: &Ctx) -> Result<(), CliError> {
    let Some(cli) = parse_group::<ClothCli>("cloth", args)? else { return Ok(()) };
    match cli.command {
        None => Err(missing_command(&["cloth"], args)),
        Some(ClothCommand::Inspect { nif_path }) => {
            require_file("'NIF_PATH'", &nif_path)?;
            inspect(&nif_path, ctx)
        }
        Some(ClothCommand::Extract { nif_path, out }) => {
            require_file("'NIF_PATH'", &nif_path)?;
            let out = required(&out, "'-o' / '--out'")?;
            let blob = extract_blob(&nif_path).unwrap_or_else(|e| die(e, 2));
            write_output(out, &blob)?;
            println!("Wrote {} bytes to {}", blob.len(), path_str(out));
            Ok(())
        }
        Some(ClothCommand::Pack { hkx_path, source_nif, out }) => {
            require_file("'HKX_PATH'", &hkx_path)?;
            let source = require_into(&source_nif)?;
            let out = required(&out, "'-o' / '--out'")?;
            let blob = std::fs::read(&hkx_path).map_err(CliError::io)?;
            if blob.is_empty() {
                die("HKX file is empty", 2);
            }
            write_output(out, pack(source, &blob, 3))?;
            println!("Wrote {} ({} bytes of cloth data)", path_str(out), blob.len());
            Ok(())
        }
        Some(ClothCommand::Solve { nif_path, frames, substeps, iterations, gravity_z, wind, damping, out }) => {
            require_file("'NIF_PATH'", &nif_path)?;
            let config = SolveConfig { frames, substeps, iterations, gravity_z, wind, damping };
            solve(&nif_path, &config, out.as_deref())
        }
        Some(ClothCommand::Bake { setup_json, source_nif, out, material }) => {
            require_file("'SETUP_JSON'", &setup_json)?;
            let source = require_into(&source_nif)?;
            let out = required(&out, "'-o' / '--out'")?;
            bake(&setup_json, source, out, material.as_deref())
        }
        Some(ClothCommand::Import { nif_path, out }) => {
            require_file("'NIF_PATH'", &nif_path)?;
            import(&nif_path, required(&out, "'-o' / '--out'")?)
        }
        Some(ClothCommand::Dump { nif_path }) => {
            require_file("'NIF_PATH'", &nif_path)?;
            dump(&nif_path, ctx)
        }
        Some(ClothCommand::Validate { nif_path }) => {
            require_file("'NIF_PATH'", &nif_path)?;
            validate(&nif_path, ctx)
        }
        Some(ClothCommand::Template { command }) => match command {
            None => Err(missing_command(&["cloth", "template"], args)),
            Some(TemplateCommand::List) => template_list(ctx),
            Some(TemplateCommand::Show { name }) => template_show(&name, ctx),
            Some(TemplateCommand::Apply { name, source_nif, out, material }) => {
                let source = require_into(&source_nif)?;
                let out = required(&out, "'-o' / '--out'")?;
                template_apply(&name, source, out, material.as_deref())
            }
        },
        Some(ClothCommand::Region { command }) => match command {
            None => Err(missing_command(&["cloth", "region"], args)),
            Some(RegionCommand::Topologies) => region_topologies(ctx),
            Some(RegionCommand::Show { name }) => region_show(&name, ctx),
            Some(RegionCommand::Generate {
                setup_json,
                topology_name,
                material,
                source_nif,
                out,
                parent_bone,
                bone_rows,
                bone_cols,
            }) => {
                require_file("'SETUP_JSON'", &setup_json)?;
                let source = require_into(&source_nif)?;
                let out = required(&out, "'-o' / '--out'")?;
                let params = RegionParams { topology_name, material, parent_bone, bone_rows, bone_cols };
                region_generate(&setup_json, source, out, &params)
            }
        },
        Some(ClothCommand::Tweak(args)) => {
            require_file("'NIF_PATH'", &args.nif_path)?;
            let out = required(&args.out, "'-o' / '--out'")?;
            tweak(&args, out)
        }
        Some(ClothCommand::AddHair { path, out, skeleton }) => add_hair(&path, required(&out, "'-o' / '--out'")?, skeleton.as_deref(), ctx),
    }
}

/// A file maps to `out`; a folder's NIFs map to the same relative paths under `out`. Hairs the tool
/// turns down (too short, already moving, not a hair) are listed and left out.
fn add_hair(path: &Path, out: &Path, skeleton: Option<&Path>, ctx: &Ctx) -> Result<(), CliError> {
    let skeleton = match skeleton {
        Some(file) => std::fs::read(file).map_err(CliError::io)?,
        None => max_core::read_game_file(&super::anim_retarget::data_dirs()?, "Meshes/Actors/Character/CharacterAssets/skeleton.nif").map_err(CliError::failed)?,
    };
    let jobs: Vec<(PathBuf, PathBuf)> = if path.is_dir() {
        let mut files = Vec::new();
        let mut dirs = vec![path.to_path_buf()];
        while let Some(dir) = dirs.pop() {
            for entry in std::fs::read_dir(&dir).map_err(CliError::io)?.flatten() {
                let p = entry.path();
                if p.is_dir() {
                    dirs.push(p);
                } else if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("nif")) {
                    files.push((out.join(p.strip_prefix(path).unwrap_or(&p)), p));
                }
            }
        }
        files.sort();
        files.into_iter().map(|(o, p)| (p, o)).collect()
    } else {
        require_file("'PATH'", path)?;
        vec![(path.to_path_buf(), out.to_path_buf())]
    };
    let mut rows = Vec::new();
    for (input, output_path) in &jobs {
        let result = std::fs::read(input).map_err(|e| e.to_string()).and_then(|bytes| max_core::hair_physics::add_hair_physics(&bytes, &skeleton));
        rows.push(match result {
            Ok((bytes, report)) => {
                write_output(output_path, bytes)?;
                json!({ "nif": path_str(input), "out": path_str(output_path), "layout": if report.ponytail { "ponytail" } else { "long" }, "chains": report.chains, "bones": report.bones,
                        "particles": report.particles, "pinned": report.pinned, "moving_vertices": report.moving_vertices })
            }
            Err(reason) => json!({ "nif": path_str(input), "skipped": reason }),
        });
    }
    if rows.iter().all(|r| r.get("skipped").is_some()) && !path.is_dir() {
        return Err(CliError::failed(rows[0]["skipped"].as_str().unwrap_or_default().to_string()));
    }
    output(Value::Array(rows), ctx, None, false, &[])
}

/// Embeds `blob` into the NIF at `source`; failures exit with `fail_code`.
fn pack(source: &Path, blob: &[u8], fail_code: i32) -> Vec<u8> {
    let bytes = std::fs::read(source).unwrap_or_else(|e| die(e, fail_code));
    nif_cloth::pack_cloth_blob(&bytes, blob).unwrap_or_else(|e| die(e, fail_code))
}

fn class_of(object: &Value) -> &str {
    object.get("class").and_then(Value::as_str).unwrap_or("unknown")
}

fn count_by_class<'a>(objects: impl Iterator<Item = &'a Value>) -> Vec<(String, usize)> {
    let mut counts: Vec<(String, usize)> = vec![];
    for object in objects {
        match counts.iter_mut().find(|(name, _)| name == class_of(object)) {
            Some((_, n)) => *n += 1,
            None => counts.push((class_of(object).to_string(), 1)),
        }
    }
    counts
}

fn counts_json(counts: &[(String, usize)]) -> Value {
    Value::Object(counts.iter().map(|(k, v)| (k.clone(), json!(v))).collect())
}

fn print_sorted(counts: &[(String, usize)]) {
    let mut sorted = counts.to_vec();
    sorted.sort();
    for (class, n) in sorted {
        println!("  {class}: {n}");
    }
}

fn inspect(nif_path: &Path, ctx: &Ctx) -> Result<(), CliError> {
    let graph = extract_blob(nif_path)
        .and_then(|blob| api::cloth_inspect_blob_json(&blob).map_err(|e| e.to_string()))
        .unwrap_or_else(|e| die(e, 2));
    let graph = read_json(&graph);
    let objects: Vec<Value> = graph.get("objects").and_then(Value::as_array).cloned().unwrap_or_default();
    let name_to_idx: std::collections::HashMap<&str, usize> = objects
        .iter()
        .enumerate()
        .filter_map(|(i, o)| o.get("name").and_then(Value::as_str).filter(|n| !n.is_empty()).map(|n| (n, i)))
        .collect();
    let resolve = |ptr: &Value| -> Option<&Value> {
        let ptr = ptr.as_str()?;
        let index = match ptr.strip_prefix('#')?.trim().parse::<i64>() {
            Ok(n) => usize::try_from(n).ok()?,
            Err(_) => *name_to_idx.get(ptr)?,
        };
        objects.get(index)
    };
    let members = |object: &Value, key: &str| -> Vec<Value> {
        object.get("members").and_then(|m| m.get(key)).and_then(Value::as_array).cloned().unwrap_or_default()
    };
    let resolve_all = |object: &Value, key: &str| -> Vec<&Value> {
        members(object, key).iter().filter_map(&resolve).collect()
    };

    let Some(cloth) = objects.iter().find(|o| class_of(o) == "hclClothData") else {
        die("NIF has BSClothExtraData but no hclClothData inside", 3);
    };
    let cloth_name = cloth.get("members").and_then(|m| m.get("name")).cloned().unwrap_or_else(|| json!(""));
    let sim_cloths = resolve_all(cloth, "simClothDatas");
    let total_particles: usize = sim_cloths.iter().map(|s| members(s, "particleDatas").len()).sum();
    let total_fixed: usize = sim_cloths.iter().map(|s| members(s, "fixedParticles").len()).sum();
    let constraint_sets: Vec<&Value> = sim_cloths.iter().flat_map(|s| resolve_all(s, "staticConstraintSets")).collect();
    let cset_counts = count_by_class(constraint_sets.iter().copied());
    let collidables: usize = sim_cloths.iter().map(|s| resolve_all(s, "perInstanceCollidables").len()).sum();
    let operators = resolve_all(cloth, "operators");
    let op_counts = count_by_class(operators.iter().copied());
    let count_class = |class: &str| objects.iter().filter(|o| class_of(o) == class).count();
    let (states, buffers, transforms) =
        (count_class("hclClothState"), count_class("hclBufferDefinition"), count_class("hclTransformSetDefinition"));

    if is_json(ctx) {
        let summary = json!({
            "nif_path": path_str(nif_path),
            "class_name": "hclClothData",
            "cloth_name": cloth_name,
            "num_sim_cloths": sim_cloths.len(),
            "total_particles": total_particles,
            "total_fixed_particles": total_fixed,
            "num_constraint_sets": constraint_sets.len(),
            "constraint_set_counts_by_class": counts_json(&cset_counts),
            "num_collidables": collidables,
            "num_cloth_states": states,
            "num_operators": operators.len(),
            "operator_counts_by_class": counts_json(&op_counts),
            "num_buffer_definitions": buffers,
            "num_transform_set_definitions": transforms,
        });
        return output(summary, ctx, None, false, &[]);
    }
    println!("NIF:              {}", path_str(nif_path));
    println!("Cloth class:      hclClothData");
    println!("Cloth name:       {}", cloth_name.as_str().map_or_else(|| py_repr(&cloth_name), py_repr_str));
    println!("Sim cloths:       {}", sim_cloths.len());
    println!("Total particles:  {total_particles}");
    println!("  pinned:         {total_fixed}");
    println!("Constraint sets:  {}", constraint_sets.len());
    print_sorted(&cset_counts);
    println!("Collidables:      {collidables}");
    println!("Cloth states:     {states}");
    println!("Operators:        {}", operators.len());
    print_sorted(&op_counts);
    println!("Buffer defs:      {buffers}");
    println!("Transform defs:   {transforms}");
    Ok(())
}

struct SolveConfig {
    frames: i64,
    substeps: i64,
    iterations: i64,
    gravity_z: f64,
    wind: Option<Vec<f64>>,
    damping: f64,
}

fn simulate(blob: &[u8], frames: i64, config: &str) -> Value {
    let steps = u32::try_from(frames).unwrap_or_else(|e| die(format!("simulating cloth: {e}"), 3));
    let result = api::cloth_simulate_from_blob(blob, steps, Some(config))
        .unwrap_or_else(|e| die(format!("simulating cloth: {e}"), 3));
    read_json(&result)
}

fn positions_of(result: &Value) -> Vec<[f32; 3]> {
    result["positions"]
        .as_array()
        .map(|rows| {
            rows.iter()
                .map(|row| {
                    let c = |i: usize| row[i].as_f64().unwrap_or(f64::NAN) as f32;
                    [c(0), c(1), c(2)]
                })
                .collect()
        })
        .unwrap_or_default()
}

/// numpy float32 `mean(axis=0)`: sequential float32 sum, float32 divide.
fn mean32<'a>(points: impl Iterator<Item = &'a [f32; 3]>) -> [f32; 3] {
    let (mut sum, mut n) = ([0f32; 3], 0f32);
    for p in points {
        (0..3).for_each(|i| sum[i] += p[i]);
        n += 1.0;
    }
    sum.map(|s| s / n)
}

fn solve(nif_path: &Path, cfg: &SolveConfig, out: Option<&Path>) -> Result<(), CliError> {
    let blob = extract_blob(nif_path).unwrap_or_else(|e| die(format!("extracting cloth blob: {e}"), 2));
    let config = json!({
        "substeps": cfg.substeps,
        "constraint_iterations": cfg.iterations,
        "gravity": [0.0, 0.0, cfg.gravity_z],
        "wind": cfg.wind.clone().unwrap_or_else(|| vec![0.0; 3]),
        "damping": cfg.damping,
    })
    .to_string();
    let frames = cfg.frames;
    let start = std::time::Instant::now();
    let result = simulate(&blob, frames, &config);
    let total_ms = start.elapsed().as_secs_f64() * 1000.0;
    let positions = positions_of(&result);
    let n_particles = result["n_particles"].as_u64().unwrap_or(0);
    let fixed_count = result["fixed_count"].as_u64().unwrap_or(0);
    if positions.iter().any(|p| p.iter().any(|c| c.is_nan())) {
        eprintln!("WARNING: NaN detected in final positions!");
    }
    let avg = if frames > 0 { total_ms / frames as f64 } else { 0.0 };
    let fps = if avg > 0.0 { 1000.0 / avg } else { 0.0 };
    println!("Solver ready: {n_particles} particles ({fixed_count} fixed)");
    println!("Config: substeps={}, iterations={}, gravity_z={}", cfg.substeps, cfg.iterations, float_repr(cfg.gravity_z));
    println!("\nSimulated {frames} frames (batch):");
    println!("  Total: {total_ms:.1} ms");
    println!("  Avg:  {avg:.2} ms/frame ({fps:.0} FPS)");
    let verdict = if fps >= 50.0 {
        "OK"
    } else if fps >= 30.0 {
        "SLOW (consider reducing substeps/iterations)"
    } else {
        "TOO SLOW"
    };
    println!("  Performance: {verdict}");
    let Some(out) = out else { return Ok(()) };
    match out.extension().map(|e| e.to_string_lossy().to_lowercase()).as_deref() {
        Some("obj") => {
            let mut text = format!("# Cloth solver output: {n_particles} particles, {frames} frames\n");
            for p in positions.iter().take(n_particles as usize) {
                text.push_str(&format!("v {:.6} {:.6} {:.6}\n", p[0], p[1], p[2]));
            }
            write_text(out, &text)?;
            println!("\nWrote OBJ to {}", path_str(out));
        }
        Some("csv") => {
            let pos0 = positions_of(&simulate(&blob, 0, &config));
            let mut checkpoints: Vec<i64> = (0..=frames).step_by(10).collect();
            if !checkpoints.contains(&frames) {
                checkpoints.push(frames);
            }
            let mut text = String::from("frame,com_x,com_y,com_z\n");
            for frame in checkpoints {
                let com = if frame == 0 {
                    mean32(pos0.iter())
                } else {
                    let pos = positions_of(&simulate(&blob, frame, &config));
                    let moved: Vec<&[f32; 3]> = pos
                        .iter()
                        .zip(&pos0)
                        .filter(|(p, q)| {
                            ((p[0] - q[0]).powi(2) + (p[1] - q[1]).powi(2) + (p[2] - q[2]).powi(2)).sqrt() > 0.01
                        })
                        .map(|(p, _)| p)
                        .collect();
                    if moved.is_empty() { mean32(pos.iter()) } else { mean32(moved.into_iter()) }
                };
                text.push_str(&format!("{frame},{:.4},{:.4},{:.4}\n", com[0], com[1], com[2]));
            }
            write_text(out, &text)?;
            println!("\nWrote position trace to {}", path_str(out));
        }
        _ => {}
    }
    Ok(())
}

fn bake(setup_json: &Path, source: &Path, out: &Path, material: Option<&str>) -> Result<(), CliError> {
    let mut setup = load_json(setup_json).unwrap_or_else(|e| die(format!("failed to load setup JSON: {e}"), 2));
    if let Some(material) = material {
        let patched = api::cloth_material_apply(&setup.to_string(), material).unwrap_or_else(|e| die(e, 2));
        setup = read_json(&patched);
    }
    let blob = api::cloth_bake(&setup.to_string()).unwrap_or_else(|e| die(format!("bake failed: {e}"), 3));
    write_output(out, pack(source, &blob, 5))?;
    let sim_cloths = setup.get("sim_cloth_setups").and_then(Value::as_array).map_or(0, Vec::len);
    println!("Baked {}: {sim_cloths} sim cloth(s), {} bytes -> {}", file_name(setup_json), blob.len(), path_str(out));
    if let Some(material) = material {
        println!("  Material preset: {material}");
    }
    Ok(())
}

fn import(nif_path: &Path, out: &Path) -> Result<(), CliError> {
    let json_text = extract_blob(nif_path)
        .and_then(|blob| api::cloth_reverse_to_setup(&blob).map_err(|e| e.to_string()))
        .unwrap_or_else(|e| die(e, 2));
    write_text(out, &json_text)?;
    let setup = read_json(&json_text);
    let sims = setup.get("sim_cloth_setups").and_then(Value::as_array).cloned().unwrap_or_default();
    let particles: u64 = sims
        .iter()
        .map(|sc| sc.get("simulation_mesh").and_then(|m| m.get("num_particles")).and_then(Value::as_u64).unwrap_or(0))
        .sum();
    println!("Imported {}: {} sim cloth(s), {particles} particles -> {}", file_name(nif_path), sims.len(), path_str(out));
    Ok(())
}

fn dump(nif_path: &Path, ctx: &Ctx) -> Result<(), CliError> {
    let graph = extract_blob(nif_path)
        .and_then(|blob| api::cloth_inspect_blob_json(&blob).map_err(|e| e.to_string()))
        .unwrap_or_else(|e| die(e, 2));
    let graph = read_json(&graph);
    let data = json!({
        "nif_path": path_str(nif_path),
        "havok_version": graph.get("havok_version").cloned().unwrap_or_else(|| json!("unknown")),
        "object_count": graph.get("object_count").cloned().unwrap_or_else(|| json!(0)),
        "objects": graph.get("objects").cloned().unwrap_or_else(|| json!([])),
    });
    let mut ctx = ctx.clone();
    if !is_json(&ctx) {
        ctx.fmt = "json".into();
    }
    output(data, &ctx, None, false, &[])
}

fn validate(nif_path: &Path, ctx: &Ctx) -> Result<(), CliError> {
    let result = extract_blob(nif_path)
        .and_then(|blob| api::cloth_validate(&blob).map_err(|e| e.to_string()))
        .unwrap_or_else(|e| die(e, 3));
    let mut result = read_json(&result);
    let count = |key: &str| result.get(key).and_then(Value::as_i64).unwrap_or(0);
    let (errors, warnings, infos) = (count("errors"), count("warnings"), count("info"));
    if is_json(ctx) {
        result["nif_path"] = json!(path_str(nif_path));
        output(result, ctx, None, false, &[])?;
    } else {
        let valid = result.get("valid").and_then(Value::as_bool).unwrap_or(false);
        println!("{}: {}", path_str(nif_path), if valid { "VALID" } else { "INVALID" });
        println!("  {errors} error(s), {warnings} warning(s), {infos} info(s)");
        for issue in result.get("issues").and_then(Value::as_array).into_iter().flatten() {
            let icon = match issue.get("severity").and_then(Value::as_str).unwrap_or("info") {
                "error" => "X",
                "warning" => "!",
                "info" => "-",
                _ => "?",
            };
            println!("  [{icon}] {}: {}", field_or(issue, "code", "?"), field_or(issue, "message", ""));
        }
    }
    if errors != 0 {
        exit_with(2)
    } else if warnings != 0 {
        exit_with(1)
    }
    Ok(())
}

fn field(value: &Value, key: &str) -> String {
    field_or(value, key, "None")
}

fn field_or(value: &Value, key: &str, default: &str) -> String {
    value.get(key).map_or_else(|| default.to_string(), py_str)
}

fn strings(value: &Value, key: &str) -> Vec<String> {
    value.get(key).and_then(Value::as_array).into_iter().flatten().map(py_str).collect()
}

fn template_list(ctx: &Ctx) -> Result<(), CliError> {
    let summaries = read_json(&api::cloth_template_list().map_err(|e| CliError::failed(e.to_string()))?);
    if is_json(ctx) {
        return output(summaries, ctx, None, false, &[]);
    }
    for s in summaries.as_array().into_iter().flatten() {
        println!(
            "{:<15} {:<5}  {:>3}p  {:>2} fixed  {} caps  mat={:<8}  {}",
            field(s, "name"),
            field(s, "bone_grid"),
            field(s, "num_particles"),
            field(s, "num_fixed"),
            field(s, "num_capsules"),
            field(s, "material_preset"),
            field(s, "description")
        );
    }
    Ok(())
}

fn template_show(name: &str, ctx: &Ctx) -> Result<(), CliError> {
    let mut summary = read_json(&api::cloth_template_get(name).unwrap_or_else(|e| die(e, 2)));
    let dimension = |key: &str| summary.get(key).and_then(Value::as_i64).unwrap_or(1);
    let (rows, cols) = (dimension("rows"), dimension("cols"));
    let prefix = summary.get("bone_prefix").map_or("Cloth_BN".to_string(), py_str);
    let bone_names: Vec<Value> = (0..rows)
        .flat_map(|r| (0..cols).map(move |c| (r, c)))
        .map(|(r, c)| json!(format!("{prefix}_{}_{:03}", char::from(65 + r as u8), c + 1)))
        .collect();
    let capsule_names: Vec<Value> = summary
        .get("capsules")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|cap| cap.get("name").cloned().unwrap_or(Value::Null))
        .collect();
    let map = summary.as_object_mut().expect("template summary is an object");
    map.insert("bone_names".into(), Value::Array(bone_names));
    map.insert("capsule_names".into(), Value::Array(capsule_names));
    map.entry("num_triangles").or_insert_with(|| json!(2 * (rows - 1) * (cols - 1)));
    if is_json(ctx) {
        return output(summary, ctx, None, false, &[]);
    }
    let capsules = strings(&summary, "capsule_names").join(", ");
    println!("Template:     {}", field(&summary, "name"));
    println!("Description:  {}", field(&summary, "description"));
    println!("Material:     {}", field(&summary, "material_preset"));
    println!("Parent bone:  {}", field(&summary, "parent_bone"));
    println!("Bone grid:    {}", field(&summary, "bone_grid"));
    println!("Particles:    {} ({} fixed)", field(&summary, "num_particles"), field(&summary, "num_fixed"));
    println!("Triangles:    {}", field(&summary, "num_triangles"));
    println!("Capsules:     {}", if capsules.is_empty() { "none" } else { &capsules });
    println!(
        "Stiffness:    std={} stretch={} bend={}",
        field(&summary, "standard_link_stiffness"),
        field(&summary, "stretch_link_stiffness"),
        field(&summary, "bend_stiffness")
    );
    println!("Gravity:      {}", summary.get("gravity").map_or("[0, 0, -686.7, 0]".to_string(), py_repr));
    println!("Damping:      {}", field_or(&summary, "global_damping", "0.1"));
    println!("Bones:");
    for bone in strings(&summary, "bone_names") {
        println!("  {bone}");
    }
    Ok(())
}

fn template_apply(name: &str, source: &Path, out: &Path, material: Option<&str>) -> Result<(), CliError> {
    let args = material.map_or_else(|| json!({}), |m| json!({"material": m})).to_string();
    let source_bytes = std::fs::read(source).map_err(CliError::io)?;
    let nif = nif_cloth::apply_cloth_template(name, &source_bytes, &args).unwrap_or_else(|e| die(e, 2));
    write_output(out, &nif)?;
    let info = read_json(&api::cloth_template_get(name).unwrap_or_else(|e| die(e, 2)));
    let material = material.map_or_else(|| field_or(&info, "material_preset", ""), String::from);
    println!("Applied template '{name}' -> {}", path_str(out));
    println!(
        "  Particles: {}, Bones: {}x{}, Material: {material}, Size: {} bytes",
        field(&info, "num_particles"),
        field(&info, "bone_rows"),
        field(&info, "bone_cols"),
        nif.len()
    );
    Ok(())
}

fn region_topologies(ctx: &Ctx) -> Result<(), CliError> {
    let summaries = read_json(&api::cloth_topology_list().map_err(|e| CliError::failed(e.to_string()))?);
    if is_json(ctx) {
        return output(summaries, ctx, None, false, &[]);
    }
    for s in summaries.as_array().into_iter().flatten() {
        println!(
            "{:<15} mat={:<10}  constraints=[{}]",
            field(s, "name"),
            field(s, "default_material"),
            strings(s, "constraints").join(", ")
        );
        println!("  {}", field(s, "description"));
    }
    Ok(())
}

fn region_show(name: &str, ctx: &Ctx) -> Result<(), CliError> {
    let summary = read_json(&api::cloth_topology_get(name).unwrap_or_else(|e| die(e, 2)));
    if is_json(ctx) {
        return output(summary, ctx, None, false, &[]);
    }
    let nested = |group: &str, key: &str| summary.get(group).map_or("0".to_string(), |g| field_or(g, key, "0"));
    println!("Topology:     {}", field(&summary, "name"));
    println!("Description:  {}", field_or(&summary, "description", ""));
    println!("Material:     {}", field_or(&summary, "default_material", ""));
    println!("Constraints:  {}", strings(&summary, "constraints").join(", "));
    println!(
        "Stiffness:    std={} stretch={} bend={}",
        nested("stiffness", "standard_link"),
        nested("stiffness", "stretch_link"),
        nested("stiffness", "bend")
    );
    println!("Substeps:     {}", nested("simulation", "num_substeps"));
    println!("Iterations:   {}", nested("simulation", "num_solve_iterations"));
    let capsule_bones = strings(&summary, "auto_capsule_bones");
    if !capsule_bones.is_empty() {
        println!("Capsule bones: {}", capsule_bones.join(", "));
    }
    Ok(())
}

struct RegionParams {
    topology_name: String,
    material: Option<String>,
    parent_bone: String,
    bone_rows: i64,
    bone_cols: i64,
}

fn region_generate(setup_json: &Path, source: &Path, out: &Path, params: &RegionParams) -> Result<(), CliError> {
    let def = load_json(setup_json).unwrap_or_else(|e| die(format!("failed to load region JSON: {e}"), 2));
    let list = |key: &str| def.get(key).and_then(Value::as_array).cloned().unwrap_or_default();
    let (positions, triangles, fixed) = (list("positions"), list("triangles"), list("fixed_indices"));
    if positions.is_empty() || triangles.is_empty() {
        die("region JSON must contain non-empty 'positions' and 'triangles'", 2);
    }
    let name = def.get("name").map_or("Region".to_string(), py_str);
    println!("Region '{name}': {} particles, {} triangles, {} fixed", positions.len(), triangles.len(), fixed.len());

    let region = json!({"name": name, "positions": positions, "triangles": triangles, "fixed_indices": fixed});
    let mut args = Map::new();
    if let Some(material) = &params.material {
        args.insert("material".into(), json!(material));
    }
    args.insert("parent_bone".into(), json!(params.parent_bone));
    args.insert("bone_rows".into(), json!(params.bone_rows));
    args.insert("bone_cols".into(), json!(params.bone_cols));
    let setup = api::cloth_region_generate(&region.to_string(), &params.topology_name, &Value::Object(args).to_string())
        .unwrap_or_else(|e| die(e, 3));
    let setup = read_json(&setup);

    let material = params.material.clone().unwrap_or_else(|| {
        let topology = api::cloth_topology_get(&params.topology_name).map(|t| read_json(&t)).unwrap_or(Value::Null);
        field_or(&topology, "default_material", "")
    });
    let sim = &setup["sim_cloth_setups"][0];
    let bones = sim["simulation_mesh"]["source_mesh"]["bone_names"].as_array().map_or(0, Vec::len);
    let constraints = sim["constraint_setups"].as_array().map_or(0, Vec::len);
    println!("  Topology: {}, Material: {material}", params.topology_name);
    println!("  Bones: {bones}, Constraints: {constraints}");

    let blob = api::cloth_bake(&setup.to_string()).unwrap_or_else(|e| die(format!("bake failed: {e}"), 4));
    let nif = pack(source, &blob, 5);
    write_output(out, &nif)?;
    println!("Generated region cloth -> {} ({} bytes)", path_str(out), nif.len());
    Ok(())
}

fn tweak(args: &TweakArgs, out: &Path) -> Result<(), CliError> {
    let nif_bytes = std::fs::read(&args.nif_path).unwrap_or_else(|e| die(e, 2));
    let mut blob = nif_cloth::extract_cloth_blob(&nif_bytes).unwrap_or_else(|e| die(e, 2));
    let mut changes: Vec<String> = vec![];

    if let Some(v) = args.mass {
        let (b, n) = api::cloth_set_particle_mass_all(&blob, v as f32, 0).unwrap_or_else(|e| die(e, 3));
        blob = b;
        changes.push(format!("mass={v:.4} ({n} particles)"));
    }
    if let Some(v) = args.radius {
        let (b, n) = api::cloth_set_particle_radius_all(&blob, v as f32, 0).unwrap_or_else(|e| die(e, 3));
        blob = b;
        changes.push(format!("radius={v:.4} ({n} particles)"));
    }
    if let Some(v) = args.friction {
        let (b, n) = api::cloth_set_particle_friction_all(&blob, v as f32, 0).unwrap_or_else(|e| die(e, 3));
        blob = b;
        changes.push(format!("friction={v:.4} ({n} particles)"));
    }
    if let Some(v) = args.stiffness_scale {
        let class = args.stiffness_class.as_deref().filter(|c| !c.is_empty());
        let (b, n) = api::cloth_scale_stiffness(&blob, class, v as f32, 0).unwrap_or_else(|e| die(e, 3));
        blob = b;
        changes.push(format!("stiffness x{v:.2} ({}, {n} links)", class.unwrap_or("all")));
    }
    if let Some(v) = args.gravity_z {
        blob = api::cloth_set_gravity(&blob, [0.0, 0.0, v as f32, 1.0], 0).unwrap_or_else(|e| die(e, 3));
        changes.push(format!("gravity_z={v:.1}"));
    }
    if let Some(v) = args.damping {
        blob = api::cloth_set_damping(&blob, v as f32, 0).unwrap_or_else(|e| die(e, 3));
        changes.push(format!("damping={v:.6}"));
    }
    if let Some(v) = args.collision_tolerance {
        blob = api::cloth_set_collision_tolerance(&blob, v as f32, 0).unwrap_or_else(|e| die(e, 3));
        changes.push(format!("collision_tolerance={v:.2}"));
    }
    if let Some(v) = args.substeps {
        let steps = u32::try_from(v).unwrap_or_else(|e| die(e, 3));
        blob = api::cloth_set_substeps(&blob, steps).unwrap_or_else(|e| die(e, 3));
        changes.push(format!("substeps={v}"));
    }
    if let Some(v) = args.iterations {
        let iterations = u32::try_from(v).unwrap_or_else(|e| die(e, 3));
        blob = api::cloth_set_solver_iterations(&blob, iterations).unwrap_or_else(|e| die(e, 3));
        changes.push(format!("iterations={v}"));
    }
    if let Some(v) = args.capsule_radius_scale {
        let (b, n) = api::cloth_scale_all_capsule_radii(&blob, v as f32, 0).unwrap_or_else(|e| die(e, 3));
        blob = b;
        changes.push(format!("capsule_radius x{v:.2} ({n} capsules)"));
    }

    if changes.is_empty() {
        println!("No changes specified — use options like --mass, --stiffness-scale, etc.");
        exit_with(1);
    }
    let packed = nif_cloth::pack_cloth_blob(&nif_bytes, &blob).unwrap_or_else(|e| die(e, 4));
    write_output(out, packed)?;
    println!("Tweaked {} -> {}", file_name(&args.nif_path), path_str(out));
    for change in changes {
        println!("  {change}");
    }
    Ok(())
}
