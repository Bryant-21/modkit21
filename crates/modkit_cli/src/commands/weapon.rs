//! `modkit weapon`, plus the argument glue for `nif render` and `anim render`.

use std::path::{Path, PathBuf};

use clap::{Parser, Subcommand};
use serde_json::{Value, json};
use weapon_fit::parts::NifModel;
use weapon_fit::render::View;
use weapon_fit::sheet::{ClipRequest, FrameSelect, NifRequest, load_points, render_clip, render_nif};
use weapon_fit::spec::FitSpec;

use super::GroupArgs;
use super::havok::{missing_command, parse_group};
use crate::error::CliError;
use crate::output::{Ctx, output};

#[derive(Parser, Debug)]
#[command(name = "weapon", disable_help_flag = true, disable_help_subcommand = true)]
pub struct WeaponCli {
    #[command(subcommand)]
    command: Option<WeaponCommand>,
}

#[derive(Subcommand, Debug)]
enum WeaponCommand {
    /// Report each mesh part of a weapon NIF and the Weapon* bone it follows.
    Inspect { nif: PathBuf },
    /// Propose an alignment and fit points for a new weapon against a vanilla base.
    Propose {
        #[arg(long)]
        new: PathBuf,
        #[arg(long)]
        base: PathBuf,
        /// Directory for fit_spec.yaml and proposal.png.
        #[arg(short = 'o', long = "output")]
        output: PathBuf,
    },
    /// Write the new weapon as a NIF laid out like a vanilla weapon.
    Align {
        #[arg(long)]
        spec: PathBuf,
        #[arg(short = 'o', long = "output")]
        output: PathBuf,
    },
    /// Fit every clip in a folder to the new weapon.
    Fit {
        #[arg(long)]
        spec: PathBuf,
        #[arg(long)]
        clips: PathBuf,
        #[arg(long)]
        skeleton: PathBuf,
        #[arg(long)]
        out: PathBuf,
    },
}

#[cfg(test)]
pub(super) fn command() -> clap::Command {
    <WeaponCli as clap::CommandFactory>::command()
}

pub fn run(args: &GroupArgs, ctx: &Ctx) -> Result<(), CliError> {
    let Some(cli) = parse_group::<WeaponCli>("weapon", args)? else { return Ok(()) };
    let data = match cli.command {
        None => return Err(missing_command(&["weapon"], args)),
        Some(WeaponCommand::Inspect { nif }) => {
            let mut report = NifModel::load(&nif).map_err(CliError::failed)?.report();
            report["path"] = json!(nif.display().to_string());
            report
        }
        Some(WeaponCommand::Propose { new, base, output }) => propose(&new, &base, &output)?,
        Some(WeaponCommand::Align { spec, output }) => align(&spec, &output)?,
        Some(WeaponCommand::Fit { spec, clips, skeleton, out }) => {
            let spec = FitSpec::load(&spec).map_err(CliError::failed)?;
            weapon_fit::fit::fit_set(&spec, &clips, &skeleton, &out).map_err(CliError::failed)?
        }
    };
    output(data, ctx, None, false, &[])
}

fn propose(new: &Path, base: &Path, out: &Path) -> Result<Value, CliError> {
    let proposal = weapon_fit::propose::propose(&new.display().to_string(), &base.display().to_string()).map_err(CliError::failed)?;
    std::fs::create_dir_all(out).map_err(CliError::io)?;
    let (spec_path, image_path) = (out.join("fit_spec.yaml"), out.join("proposal.png"));
    let header = "# Guess from names and geometry: check every point with a low confidence. Positions are Weapon space, +Y muzzle, +Z up.\n";
    std::fs::write(&spec_path, format!("{header}{}", proposal.spec.to_yaml().map_err(CliError::failed)?)).map_err(CliError::io)?;
    proposal.image.save(&image_path).map_err(|e| CliError::failed(format!("{}: {e}", image_path.display())))?;
    Ok(json!({"spec": spec_path.display().to_string(), "image": image_path.display().to_string(), "align": proposal.spec.align, "points": proposal.spec.points}))
}

fn align(spec_path: &Path, out: &Path) -> Result<Value, CliError> {
    let spec = FitSpec::load(spec_path).map_err(CliError::failed)?;
    let source = std::fs::read(&spec.new_nif).map_err(|e| CliError::failed(format!("{}: {e}", spec.new_nif)))?;
    let (bytes, warnings) = weapon_fit::align::align_nif(&spec, &source).map_err(CliError::failed)?;
    if let Some(parent) = out.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).map_err(CliError::io)?;
    }
    std::fs::write(out, &bytes).map_err(CliError::io)?;
    Ok(json!({"output": out.display().to_string(), "bytes": bytes.len(), "warnings": warnings}))
}

fn views(text: Option<&str>) -> Result<Vec<View>, CliError> {
    text.into_iter().flat_map(|t| t.split(',')).map(|v| View::parse(v.trim()).map_err(CliError::usage)).collect()
}

fn cell(text: Option<&str>) -> Result<Option<(u32, u32)>, CliError> {
    let Some(text) = text else { return Ok(None) };
    let bad = || CliError::usage(format!("--cell expects WIDTHxHEIGHT, got {text:?}"));
    let (w, h) = text.split_once(['x', 'X']).ok_or_else(bad)?;
    Ok(Some((w.parse().map_err(|_| bad())?, h.parse().map_err(|_| bad())?)))
}

fn points(path: Option<&Path>) -> Result<Vec<weapon_fit::sheet::PointMark>, CliError> {
    path.map_or(Ok(Vec::new()), |p| load_points(p).map_err(CliError::failed))
}

fn save(image: &image::RgbaImage, out: &Path) -> Result<(), CliError> {
    if let Some(parent) = out.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).map_err(CliError::io)?;
    }
    image.save(out).map_err(|e| CliError::failed(format!("{}: {e}", out.display())))
}

#[derive(Parser, Debug)]
pub(super) struct NifRenderArgs {
    #[arg(required = true)]
    nifs: Vec<PathBuf>,
    #[arg(short = 'o', long = "output")]
    output: PathBuf,
    #[arg(long)]
    views: Option<String>,
    #[arg(long)]
    points: Option<PathBuf>,
    #[arg(long)]
    color_parts: bool,
    #[arg(long)]
    bones: bool,
    #[arg(long)]
    cell: Option<String>,
    /// Draw each mesh with its diffuse texture, from these `;`-separated Data folders (loose or BA2); bare:
    /// FO4_EXTRACTED_DIR, then FO4_DIR's Data.
    #[arg(long, num_args = 0..=1, default_missing_value = "")]
    textures: Option<String>,
    /// Draw the triangle edges of the parts whose name contains any of these comma-separated words.
    #[arg(long)]
    highlight: Option<String>,
}

pub(super) fn nif_render(args: NifRenderArgs) -> Result<Value, CliError> {
    let mut chosen = views(args.views.as_deref())?;
    if chosen.is_empty() {
        chosen = vec![View::Side, View::Top, View::Front, View::ThreeQuarter];
    }
    let textures = match args.textures {
        Some(dirs) if dirs.is_empty() => Some(super::anim_retarget::data_dirs()?),
        other => other,
    };
    let highlight = args.highlight.iter().flat_map(|h| h.split(',')).map(str::trim).filter(|h| !h.is_empty()).map(str::to_string).collect();
    let request = NifRequest {
        nifs: args.nifs,
        views: chosen,
        points: points(args.points.as_deref())?,
        color_parts: args.color_parts,
        show_bones: args.bones,
        cell: cell(args.cell.as_deref())?,
        textures,
        highlight,
    };
    let (image, report) = render_nif(&request).map_err(CliError::failed)?;
    save(&image, &args.output)?;
    let json_path = args.output.with_extension("json");
    std::fs::write(&json_path, serde_json::to_vec_pretty(&report).map_err(|e| CliError::failed(e.to_string()))?).map_err(CliError::io)?;
    Ok(json!({"image": args.output.display().to_string(), "data": json_path.display().to_string(), "width": image.width(), "height": image.height()}))
}

#[derive(clap::Args, Debug)]
pub(super) struct AnimRenderArgs {
    /// An .hkx clip, or a .json pose: one frame, {bone name: {"rows": [x, y, z axes], "t": [x, y, z]}} in model
    /// space; bones it leaves out stay at rest.
    clip: PathBuf,
    #[arg(long)]
    skeleton: PathBuf,
    #[arg(short = 'o', long = "output")]
    output: PathBuf,
    /// Actor body or armor NIF, repeatable.
    #[arg(long = "body")]
    bodies: Vec<PathBuf>,
    #[arg(long)]
    weapon: Option<PathBuf>,
    /// Frame numbers, comma-separated.
    #[arg(long)]
    frames: Option<String>,
    /// Evenly spaced frames (default 4).
    #[arg(long)]
    count: Option<usize>,
    #[arg(long)]
    views: Option<String>,
    #[arg(long)]
    points: Option<PathBuf>,
    #[arg(long)]
    color_parts: bool,
    /// Mark bones whose name contains any of these comma-separated words.
    #[arg(long)]
    bones: Option<String>,
    #[arg(long)]
    cell: Option<String>,
    /// Heat-map vertices that pass through another part (x-ray overlay) and report the depths in the JSON. Bodies that
    /// already overlap in the same NIF, at the rest pose or in the clip's first frame do not count; the weapon always does.
    #[arg(long)]
    clipping: bool,
}

pub(super) fn anim_render(args: AnimRenderArgs) -> Result<Value, CliError> {
    let frames = match (&args.frames, args.count) {
        (Some(list), _) => FrameSelect::List(list.split(',').map(|f| f.trim().parse().map_err(|_| CliError::usage(format!("bad frame number {f:?}")))).collect::<Result<_, _>>()?),
        (None, count) => FrameSelect::Count(count.unwrap_or(4)),
    };
    let request = ClipRequest {
        skeleton: args.skeleton,
        clip: args.clip,
        bodies: args.bodies,
        weapon: args.weapon,
        frames,
        views: views(args.views.as_deref())?,
        points: points(args.points.as_deref())?,
        color_parts: args.color_parts,
        bones: args.bones.iter().flat_map(|b| b.split(',')).map(str::to_string).collect(),
        cell: cell(args.cell.as_deref())?,
        clipping: args.clipping,
    };
    let (image, mut report) = render_clip(&request).map_err(CliError::failed)?;
    save(&image, &args.output)?;
    report["image"] = json!(args.output.display().to_string());
    report["width"] = json!(image.width());
    report["height"] = json!(image.height());
    Ok(report)
}
