//! Error conventions: usage problems are JSON usage errors (exit 2); command failures print
//! `error: ...` on stderr and exit 2 (not JSON); `render` fails as a JSON command error (exit 1).

use super::{GroupArgs, stub};
use crate::error::{CliError, is_json_format};
use crate::output::{Ctx, output};
use clap::error::{ContextKind, ErrorKind};
use clap::{ArgAction, Parser, Subcommand};
use esp_authoring_core::plugin_runtime::{FO76_CUSTOM_ICONS, fo4_marker_export_name};
use serde_json::{Map, Value, json};
use std::fmt::Display;
use std::path::{Component, Path, PathBuf};
use swf_native::container::Signature;
use swf_native::markers::{self, MarkerIcon};
use swf_native::tags::SwfTag;
use swf_native::types::TWIPS_PER_PIXEL;
use swf_native::{parser, project, svg_io, writer};

#[derive(Parser, Debug)]
#[command(name = "swf", disable_help_flag = true, disable_version_flag = true, disable_help_subcommand = true)]
struct SwfCli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand, Debug)]
#[command(disable_help_subcommand = true)]
enum Cmd {
    Inspect {
        #[arg(value_name = "SWF_PATH")]
        swf: PathBuf,
        #[arg(long = "sprites")]
        sprites: bool,
    },
    Extract {
        #[arg(value_name = "SWF_PATH")]
        swf: PathBuf,
        #[arg(short = 'o', long = "output")]
        output: Option<PathBuf>,
        #[arg(long = "background", action = ArgAction::SetTrue, overrides_with = "no_background")]
        background: bool,
        #[arg(long = "no-background", action = ArgAction::SetTrue, overrides_with = "background")]
        no_background: bool,
    },
    Pack {
        #[arg(value_name = "PROJECT_PATH")]
        project: PathBuf,
        #[arg(short = 'o', long = "output")]
        output: PathBuf,
    },
    Render {
        #[arg(value_name = "SWF_PATH")]
        swf: PathBuf,
        #[arg(long)]
        symbol: String,
        #[arg(long, default_value = "1")]
        frame: String,
        #[arg(long, default_value = "1.0")]
        scale: String,
        #[arg(short = 'o', long = "output")]
        output: PathBuf,
    },
    Symbols {
        #[command(subcommand)]
        cmd: SymbolsCmd,
    },
    Abc {
        #[command(subcommand)]
        cmd: AbcCmd,
    },
    Markers {
        #[command(subcommand)]
        cmd: MarkersCmd,
    },
    Index,
}

#[derive(Subcommand, Debug)]
#[command(disable_help_subcommand = true)]
enum SymbolsCmd {
    List {
        #[arg(value_name = "SWF_PATH")]
        swf: PathBuf,
    },
    Validate {
        #[arg(value_name = "SWF_PATH")]
        swf: PathBuf,
        #[arg(long = "no-fail")]
        no_fail: bool,
    },
    Inject {
        #[arg(long)]
        src: PathBuf,
        #[arg(long)]
        dst: PathBuf,
        #[arg(short = 'n', long = "name", required = true)]
        names: Vec<String>,
        #[arg(short = 'o', long = "output")]
        output: PathBuf,
    },
}

#[derive(Subcommand, Debug)]
#[command(disable_help_subcommand = true)]
enum AbcCmd {
    Dump {
        #[arg(value_name = "SWF_PATH")]
        swf: PathBuf,
        #[arg(long = "strings", action = ArgAction::SetTrue, overrides_with = "no_strings")]
        strings: bool,
        #[arg(long = "no-strings", action = ArgAction::SetTrue, overrides_with = "strings")]
        no_strings: bool,
    },
    Markers {
        #[arg(value_name = "SWF_PATH")]
        swf: PathBuf,
    },
    Outline {
        #[arg(value_name = "SWF_PATH")]
        swf: PathBuf,
        #[arg(value_name = "CLASS_NAME")]
        class_name: String,
    },
    Disasm {
        #[arg(value_name = "SWF_PATH")]
        swf: PathBuf,
        #[arg(value_name = "CLASS_NAME")]
        class_name: String,
        #[arg(long)]
        method: Option<String>,
    },
    Deps {
        #[arg(value_name = "SWF_PATH")]
        swf: PathBuf,
        #[arg(value_name = "CLASS_NAME")]
        class_name: String,
        #[arg(long)]
        transitive: bool,
    },
    Decompile {
        #[arg(value_name = "SWF_PATH")]
        swf: PathBuf,
        #[arg(value_name = "CLASS_NAME")]
        class_name: String,
        #[arg(long)]
        method: Option<String>,
    },
    Export {
        #[arg(value_name = "SWF_PATH")]
        swf: PathBuf,
        #[arg(value_name = "OUT_DIR")]
        out_dir: PathBuf,
    },
}

#[derive(Subcommand, Debug)]
#[command(disable_help_subcommand = true)]
enum MarkersCmd {
    Table,
    Build {
        #[arg(long = "fo76-lib")]
        fo76_lib: PathBuf,
        #[arg(long = "fo4-swf", required = true)]
        fo4_swfs: Vec<PathBuf>,
        #[arg(short = 'o', long = "output")]
        output: PathBuf,
    },
}

#[cfg(test)]
pub(super) fn command() -> clap::Command {
    <SwfCli as clap::CommandFactory>::command()
}

pub fn run(args: &GroupArgs, ctx: &Ctx) -> Result<(), CliError> {
    let tokens = &args.args;
    if tokens.iter().take_while(|t| *t != "--").any(|t| t == "--help") {
        return stub("swf", tokens);
    }
    let parsed = match SwfCli::try_parse_from(std::iter::once("swf".to_string()).chain(tokens.iter().cloned())) {
        Ok(parsed) => parsed,
        Err(error) if !is_argument_error(error.kind()) => return stub("swf", tokens),
        Err(error) => return Err(usage_error(error)),
    };
    match parsed.cmd {
        Cmd::Inspect { swf, sprites } => inspect(&swf, sprites, ctx),
        Cmd::Extract { swf, output: dest, no_background, .. } => extract(&swf, dest, !no_background),
        Cmd::Pack { project, output: dest } => pack(&project, &dest),
        Cmd::Render { swf, symbol, frame, scale, output: dest } => render(&swf, &symbol, &frame, &scale, &dest),
        Cmd::Symbols { cmd } => match cmd {
            SymbolsCmd::List { swf } => symbols_list(&swf, ctx),
            SymbolsCmd::Validate { swf, no_fail } => symbols_validate(&swf, no_fail, ctx),
            SymbolsCmd::Inject { src, dst, names, output: dest } => symbols_inject(&src, &dst, &names, &dest),
        },
        Cmd::Abc { cmd } => match cmd {
            AbcCmd::Dump { swf, strings, no_strings } => abc_dump(&swf, strings && !no_strings, ctx),
            AbcCmd::Markers { swf } => abc_markers(&swf, ctx),
            AbcCmd::Outline { swf, class_name } => {
                let text = swf_native::abc_class_outline(&read_checked(&swf)?, &class_name);
                output(json_report(text), &json_ctx(ctx), None, false, &[swf])
            }
            AbcCmd::Disasm { swf, class_name, method } => {
                let text = swf_native::abc_disassemble(&read_checked(&swf)?, &class_name, method.as_deref());
                output(json_report(text), &json_ctx(ctx), None, false, &[swf])
            }
            AbcCmd::Deps { swf, class_name, transitive } => {
                let text = swf_native::abc_class_references(&read_checked(&swf)?, &class_name, transitive);
                output(json_report(text), &json_ctx(ctx), None, false, &[swf])
            }
            AbcCmd::Decompile { swf, class_name, method } => abc_decompile(&swf, &class_name, method.as_deref(), ctx),
            AbcCmd::Export { swf, out_dir } => abc_export(&swf, &out_dir, ctx),
        },
        Cmd::Markers { cmd } => match cmd {
            MarkersCmd::Table => markers_table(ctx),
            MarkersCmd::Build { fo76_lib, fo4_swfs, output: dest } => markers_build(&fo76_lib, &fo4_swfs, &dest, ctx),
        },
        Cmd::Index => index(ctx),
    }
}

/// `<db dir>/<game>_swf_shapes.db` from the extracted `Interface/` named by the game profile's env var.
fn index(ctx: &Ctx) -> Result<(), CliError> {
    let extracted = mk_core::game_profiles::get_profile(&ctx.game)
        .and_then(|profile| std::env::var_os(profile.env_var_name))
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    let log = |message: &str| println!("{message}");
    mk_index::swf::build_game_db(&ctx.game, extracted.as_deref(), &ctx.db_dir, &log)
        .map(|_| ())
        .map_err(|e| CliError::failed(e.to_string()))
}

fn inspect(swf: &Path, sprites: bool, ctx: &Ctx) -> Result<(), CliError> {
    check_file("'SWF_PATH'", swf)?;
    let doc = parse_document(swf);
    let header = &doc.header;
    let canvas = format!("{}x{}", header.frame_size.width_px(), header.frame_size.height_px());
    let background = doc.background_color.to_hex();
    let breakdown = tag_breakdown(&doc.tags);

    if is_json_format(&ctx.fmt) {
        let mut summary = json!({
            "file": py_path(swf),
            "version": header.version,
            "compression": signature_name(header.compression),
            "canvas": canvas,
            "fps": header.fps as i64,
            "frame_count": header.frame_count,
            "background": background,
            "shape_count": doc.shapes.len(),
            "sprite_count": doc.sprites.len(),
            "export_count": doc.symbols.len(),
            "total_tags": doc.tags.len(),
            "raw_tags": doc.raw_tags.len(),
            "tag_breakdown": breakdown.iter().map(|(name, count)| (name.to_string(), json!(count))).collect::<Map<String, Value>>(),
        });
        if sprites {
            summary["sprites"] = Value::Array(
                doc.sprites
                    .iter()
                    .map(|(id, sprite)| json!({"character_id": id, "frames": sprite.timeline.frame_count()}))
                    .collect(),
            );
        }
        return output(summary, ctx, None, false, &[swf.to_path_buf()]);
    }

    let name = swf.file_name().unwrap_or_default().to_string_lossy();
    println!("SWF: {name}");
    println!("  Version: {} ({})", header.version, signature_name(header.compression));
    println!("  Canvas:  {canvas}");
    println!("  FPS:     {}", header.fps as i64);
    println!("  Frames:  {}", header.frame_count);
    println!("  BG:      {background}");
    println!("  Shapes:  {}", doc.shapes.len());
    println!("  Sprites: {}", doc.sprites.len());
    println!("  Exports: {}", doc.symbols.len());
    println!("  Tags:    {} ({} unparsed)", doc.tags.len(), doc.raw_tags.len());
    let mut sorted = breakdown;
    sorted.sort_by_key(|(name, _)| *name);
    for (tag, count) in sorted {
        println!("    {tag}: {count}");
    }
    if sprites {
        println!("  Sprite timelines:");
        for (id, sprite) in &doc.sprites {
            println!("    sprite {id}: {} frames", sprite.timeline.frame_count());
        }
    }
    Ok(())
}

fn extract(swf: &Path, dest: Option<PathBuf>, background: bool) -> Result<(), CliError> {
    check_file("'SWF_PATH'", swf)?;
    let doc = parse_document(swf);
    let stem = swf.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    let out_dir = dest.unwrap_or_else(|| swf.parent().unwrap_or(Path::new("")).join(format!("{stem}_shapes")));
    std::fs::create_dir_all(&out_dir).map_err(CliError::io)?;
    let scale = 1.0 / TWIPS_PER_PIXEL as f64;
    let background = background.then_some("#333333");
    for (id, shape) in &doc.shapes {
        let svg = svg_io::shape_to_svg(shape, scale, background);
        std::fs::write(out_dir.join(format!("shape_{id}.svg")), svg).map_err(CliError::io)?;
    }
    println!("Extracted {} shapes to {}", doc.shapes.len(), py_path(&out_dir));
    Ok(())
}

fn pack(project_path: &Path, dest: &Path) -> Result<(), CliError> {
    check_file("'PROJECT_PATH'", project_path)?;
    let doc = project::load_project_file(project_path).unwrap_or_else(|e| exit_error(format!("failed to build project: {e}")));
    let data = writer::write_swf(&doc, None).unwrap_or_else(|e| exit_error(format!("failed to build project: {e}")));
    let unbacked = swf_native::unbacked_symbol_classes(&data).unwrap_or_else(|e| exit_error(format!("failed to build project: {e}")));
    if !unbacked.is_empty() {
        exit_error::<()>(format!(
            "{} SymbolClass export(s) have no AS3 class behind them, so the engine could not construct them: {}",
            unbacked.len(),
            unbacked.join(", ")
        ));
    }
    create_parent(dest)?;
    std::fs::write(dest, &data).map_err(CliError::io)?;
    println!(
        "Packed SWF: {} ({} shapes, {} sprites, {} exports, {} frames)",
        py_path(dest),
        doc.shapes.len(),
        doc.sprites.len(),
        doc.symbols.len(),
        doc.header.frame_count
    );
    Ok(())
}

fn render(swf: &Path, symbol: &str, frame: &str, scale: &str, dest: &Path) -> Result<(), CliError> {
    check_file("'SWF_PATH'", swf)?;
    let frame = parse_frame(frame)?;
    let scale = parse_scale(scale)?;
    let png = swf_native::render_symbol_png(&read_input(swf), symbol, frame, scale).map_err(CliError::failed)?;
    create_parent(dest)?;
    std::fs::write(dest, png).map_err(CliError::io)?;
    println!("Rendered {symbol} frame {frame}: {}", py_path(dest));
    Ok(())
}

fn symbols_list(swf: &Path, ctx: &Ctx) -> Result<(), CliError> {
    check_file("'SWF_PATH'", swf)?;
    let symbols = swf_native::list_symbols(&read_input(swf)).unwrap_or_else(exit_error);
    if is_json_format(&ctx.fmt) {
        let rows = symbols.iter().map(|(id, name)| json!({"character_id": id, "name": name})).collect();
        return output(Value::Array(rows), ctx, None, false, &[swf.to_path_buf()]);
    }
    for (id, name) in &symbols {
        println!("  {id:>5}  {name}");
    }
    println!("{} symbols", symbols.len());
    Ok(())
}

fn symbols_validate(swf: &Path, no_fail: bool, ctx: &Ctx) -> Result<(), CliError> {
    check_file("'SWF_PATH'", swf)?;
    let data = read_input(swf);
    let defined = swf_native::abc_class_names(&data).unwrap_or_else(exit_error);
    let symbol_count = swf_native::list_symbols(&data).unwrap_or_else(exit_error).len();
    let unbacked = swf_native::unbacked_symbol_classes(&data).unwrap_or_else(exit_error);
    if is_json_format(&ctx.fmt) {
        let report = json!({"symbols": symbol_count, "defined_classes": defined.len(), "unbacked": unbacked});
        output(report, ctx, None, false, &[swf.to_path_buf()])?;
    } else {
        println!("{symbol_count} SymbolClass export(s), {} AS3 class(es) defined", defined.len());
        for name in &unbacked {
            println!("  UNBACKED  {name}");
        }
        println!("{} unbacked", unbacked.len());
    }
    if !unbacked.is_empty() && !no_fail {
        std::process::exit(1);
    }
    Ok(())
}

fn symbols_inject(src: &Path, dst: &Path, names: &[String], dest: &Path) -> Result<(), CliError> {
    check_file("'--src'", src)?;
    check_file("'--dst'", dst)?;
    let out = swf_native::inject_symbols_into(&read_input(src), &read_input(dst), names).unwrap_or_else(exit_error);
    create_parent(dest)?;
    std::fs::write(dest, &out).map_err(CliError::io)?;
    let name = dest.file_name().unwrap_or_default().to_string_lossy();
    println!("Injected {} symbol(s) into {name} ({} bytes)", names.len(), out.len());
    Ok(())
}

fn abc_dump(swf: &Path, strings: bool, ctx: &Ctx) -> Result<(), CliError> {
    check_file("'SWF_PATH'", swf)?;
    let pools = swf_native::abc_string_pools(&read_input(swf)).unwrap_or_else(exit_error);
    let report = pools
        .iter()
        .map(|(code, minor, major, ints, uints, doubles, list)| {
            let mut entry = json!({
                "tag_code": code,
                "version": format!("{major}.{minor}"),
                "int_count": ints,
                "uint_count": uints,
                "double_count": doubles,
                "string_count": list.len(),
            });
            if strings {
                entry["strings"] = json!(list);
            }
            entry
        })
        .collect();
    output(Value::Array(report), &json_ctx(ctx), None, false, &[swf.to_path_buf()])
}

fn abc_markers(swf: &Path, ctx: &Ctx) -> Result<(), CliError> {
    check_file("'SWF_PATH'", swf)?;
    let presence = markers::abc_class_name_presence(&read_input(swf), &marker_table()).unwrap_or_else(exit_error);
    let mut present: Vec<String> = presence.iter().filter(|(_, ok)| *ok).map(|(n, _)| n.clone()).collect();
    let mut absent: Vec<String> = presence.iter().filter(|(_, ok)| !*ok).map(|(n, _)| n.clone()).collect();
    present.sort();
    absent.sort();
    if is_json_format(&ctx.fmt) {
        let report = json!({"total": presence.len(), "present": present, "absent": absent});
        return output(report, ctx, None, false, &[swf.to_path_buf()]);
    }
    let listed = |names: &[String]| if names.is_empty() { "-".to_string() } else { names.join(", ") };
    println!("present ({}): {}", present.len(), listed(&present));
    println!("absent  ({}): {}", absent.len(), listed(&absent));
    Ok(())
}

fn abc_decompile(swf: &Path, class_name: &str, method: Option<&str>, ctx: &Ctx) -> Result<(), CliError> {
    check_file("'SWF_PATH'", swf)?;
    let source = swf_native::abc_decompile(&read_input(swf), class_name, method).unwrap_or_else(exit_error);
    if format_given_explicitly() && is_json_format(&ctx.fmt) {
        let report = json!({"class": class_name, "method": method, "source": source});
        return output(report, ctx, None, false, &[swf.to_path_buf()]);
    }
    if source.ends_with('\n') {
        print!("{source}");
    } else {
        println!("{source}");
    }
    Ok(())
}

fn abc_export(swf: &Path, out_dir: &Path, ctx: &Ctx) -> Result<(), CliError> {
    check_file("'SWF_PATH'", swf)?;
    let (classes, fallbacks) = swf_native::abc_decompile_movie(&read_input(swf)).unwrap_or_else(exit_error);
    for (name, source) in &classes {
        let mut path = out_dir.to_path_buf();
        for part in name.split('.') {
            path.push(part);
        }
        path.set_extension("as");
        create_parent(&path)?;
        std::fs::write(&path, source).map_err(CliError::io)?;
    }
    let report = json!({"output": py_path(out_dir), "classes": classes.len(), "fallback_methods": fallbacks});
    output(report, &json_ctx(ctx), None, false, &[swf.to_path_buf()])
}

fn markers_table(ctx: &Ctx) -> Result<(), CliError> {
    let table = marker_table();
    if is_json_format(&ctx.fmt) {
        let rows = table
            .iter()
            .map(|m| json!({"fo76_type": m.fo76_type, "fo4_byte": m.fo4_byte, "symbol": m.symbol, "source_symbol": m.source_symbol}))
            .collect();
        return output(Value::Array(rows), ctx, None, false, &[]);
    }
    for m in &table {
        let renamed = if m.symbol == m.source_symbol { String::new() } else { format!("  (from {})", m.source_symbol) };
        println!("  {:>3} -> {:>3}  {}{renamed}", m.fo76_type, m.fo4_byte, m.symbol);
    }
    println!("{} icons", table.len());
    Ok(())
}

fn markers_build(fo76_lib: &Path, fo4_swfs: &[PathBuf], dest: &Path, ctx: &Ctx) -> Result<(), CliError> {
    check_file("'--fo76-lib'", fo76_lib)?;
    for swf in fo4_swfs {
        check_file("'--fo4-swf'", swf)?;
    }
    let build = markers::build_marker_swfs(fo76_lib, fo4_swfs, dest, &marker_table()).unwrap_or_else(exit_error);
    let swfs: Vec<Value> = build
        .swfs
        .iter()
        .map(|s| json!({"name": s.name, "in_bytes": s.in_bytes, "out_bytes": s.out_bytes, "symbols_added": s.symbols_added}))
        .collect();
    let summary = json!({"symbols": build.symbols, "swfs": swfs, "sidecar": py_path(&build.sidecar)});
    let mut inputs = fo4_swfs.to_vec();
    inputs.push(fo76_lib.to_path_buf());
    output(summary, &json_ctx(ctx), None, false, &inputs)
}

/// The canonical FO76 -> FO4 marker table, sorted by FO4 byte.
fn marker_table() -> Vec<MarkerIcon> {
    markers::sorted_by_fo4_byte(
        FO76_CUSTOM_ICONS
            .iter()
            .map(|&(fo76_type, fo4_byte, source)| MarkerIcon {
                fo76_type,
                fo4_byte,
                source_symbol: source.to_string(),
                symbol: fo4_marker_export_name(fo4_byte, source).to_string(),
            })
            .collect(),
    )
}

fn parse_document(swf: &Path) -> parser::SwfDocument {
    parser::parse_swf_file(swf).unwrap_or_else(|e| exit_error(format!("failed to parse {}: {e}", py_path(swf))))
}

fn read_input(path: &Path) -> Vec<u8> {
    std::fs::read(path).unwrap_or_else(exit_error)
}

fn read_checked(path: &Path) -> Result<Vec<u8>, CliError> {
    check_file("'SWF_PATH'", path)?;
    Ok(read_input(path))
}

fn json_report(text: Result<String, String>) -> Value {
    let text = text.unwrap_or_else(exit_error);
    serde_json::from_str(&text).unwrap_or_else(exit_error)
}

/// Prints JSON for json formats and falls back to json for the others.
fn json_ctx(ctx: &Ctx) -> Ctx {
    let mut json_ctx = ctx.clone();
    if !is_json_format(&json_ctx.fmt) {
        json_ctx.fmt = "json".into();
    }
    json_ctx
}

/// Click's `get_parameter_source("fmt")`: the global default is json, so only an explicit
/// `--format` makes `abc decompile` wrap its source in a JSON report.
fn format_given_explicitly() -> bool {
    std::env::args().any(|a| a == "--format" || a.starts_with("--format="))
}

fn tag_breakdown(tags: &[SwfTag]) -> Vec<(&'static str, usize)> {
    let mut counts: Vec<(&'static str, usize)> = Vec::new();
    for tag in tags {
        let name = tag_name(tag);
        match counts.iter_mut().find(|(n, _)| *n == name) {
            Some((_, count)) => *count += 1,
            None => counts.push((name, 1)),
        }
    }
    counts
}

/// The class name for each tag, which keys `tag_breakdown`.
fn tag_name(tag: &SwfTag) -> &'static str {
    match tag {
        SwfTag::End => "EndTag",
        SwfTag::ShowFrame => "ShowFrameTag",
        SwfTag::SetBackgroundColor(_) => "SetBackgroundColorTag",
        SwfTag::FileAttributes(_) => "FileAttributesTag",
        SwfTag::Metadata(_) => "MetadataTag",
        SwfTag::SymbolClass(_) => "SymbolClassTag",
        SwfTag::DefineShape(_) => "DefineShapeTag",
        SwfTag::PlaceObject2(_) => "PlaceObject2Tag",
        SwfTag::RemoveObject2 { .. } => "RemoveObject2Tag",
        SwfTag::FrameLabel(_) => "FrameLabelTag",
        SwfTag::DefineSprite(_) => "DefineSpriteTag",
        SwfTag::Raw(_) => "RawTag",
    }
}

fn signature_name(signature: Signature) -> &'static str {
    match signature {
        Signature::Uncompressed => "FWS",
        Signature::Zlib => "CWS",
        Signature::Lzma => "ZWS",
    }
}

fn parse_frame(text: &str) -> Result<u16, CliError> {
    let frame: i64 = text
        .parse()
        .map_err(|_| CliError::bad_parameter("'--frame'", format!("'{text}' is not a valid integer.")))?;
    if !(1..=i64::from(u16::MAX)).contains(&frame) {
        return Err(CliError::bad_parameter("'--frame'", format!("{frame} is not in the range x>=1.")));
    }
    Ok(frame as u16)
}

fn parse_scale(text: &str) -> Result<f32, CliError> {
    let scale: f32 = text
        .parse()
        .map_err(|_| CliError::bad_parameter("'--scale'", format!("'{text}' is not a valid float.")))?;
    if scale.is_nan() || scale <= 0.0 {
        return Err(CliError::bad_parameter("'--scale'", format!("{text} is not in the range x>0.")));
    }
    Ok(scale)
}

/// Click's `click.Path(exists=True, dir_okay=False)` check.
fn check_file(hint: &str, path: &Path) -> Result<(), CliError> {
    let shown = path.display();
    if !path.exists() {
        return Err(CliError::bad_parameter(hint, format!("File '{shown}' does not exist.")));
    }
    if path.is_dir() {
        return Err(CliError::bad_parameter(hint, format!("File '{shown}' is a directory.")));
    }
    Ok(())
}

fn create_parent(path: &Path) -> Result<(), CliError> {
    match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => std::fs::create_dir_all(parent).map_err(CliError::io),
        _ => Ok(()),
    }
}

/// Python `str(Path(...))`: drops `.` components and uses the platform separator.
fn py_path(path: &Path) -> String {
    let normal: PathBuf = path.components().filter(|c| !matches!(c, Component::CurDir)).collect();
    let text = normal.display().to_string();
    if text.is_empty() { ".".to_string() } else { text }
}

/// A command failure reported as plain `error: ...` on stderr with exit 2.
fn exit_error<T>(message: impl Display) -> T {
    eprintln!("error: {message}");
    std::process::exit(2)
}

/// Errors about one command's own arguments; anything else is a group-level problem for `stub`.
fn is_argument_error(kind: ErrorKind) -> bool {
    matches!(
        kind,
        ErrorKind::MissingRequiredArgument
            | ErrorKind::UnknownArgument
            | ErrorKind::InvalidValue
            | ErrorKind::NoEquals
            | ErrorKind::ValueValidation
            | ErrorKind::TooManyValues
            | ErrorKind::TooFewValues
            | ErrorKind::WrongNumberOfValues
            | ErrorKind::ArgumentConflict
    )
}

/// Click usage errors, worded as Click words them (they ship inside the JSON error body).
fn usage_error(error: clap::Error) -> CliError {
    let arg = error.get(ContextKind::InvalidArg).map(|v| v.to_string()).unwrap_or_default();
    let first = arg.lines().next().unwrap_or_default().trim();
    let token = first.split_whitespace().next().unwrap_or_default().trim_end_matches(',');
    match error.kind() {
        ErrorKind::MissingRequiredArgument if token.starts_with('-') => {
            CliError::usage(format!("Missing option '{token}'."))
        }
        ErrorKind::MissingRequiredArgument => {
            CliError::usage(format!("Missing argument '{}'.", token.trim_matches(['<', '>'])))
        }
        ErrorKind::UnknownArgument if token.starts_with('-') => CliError::usage(format!("No such option '{token}'.")),
        ErrorKind::UnknownArgument => CliError::usage(format!("Got unexpected extra argument ({first})")),
        _ => {
            let rendered = error.render().to_string();
            CliError::usage(rendered.lines().next().unwrap_or_default().trim_start_matches("error: ").to_string())
        }
    }
}
