//! Validates the CLI options, then runs `nif_core::processors::process_nif_file` over every matching file.

use super::{emit, fail, leaf_args, resolve};
use crate::commands::archive::{check_choice, parse_float, parse_int};
use crate::error::CliError;
use crate::output::Ctx;
use clap::Parser;
use nif_core_native::processors::process_nif_file;
use serde_json::{Map, Value, json};
use std::path::{Path, PathBuf};

const PROCESSORS: [&str; 44] = [
    "update-tangents", "optimize-mesh", "decimate", "json-converter", "universal-tweaker", "universal-fixer", "update-bounds",
    "replace-assets", "remove-unused-nodes", "convert-block-type", "set-missing-names", "unskin-mesh",
    "update-shader-flags", "walls-reflection-flag", "soft-particles", "update-ragdoll-constraint",
    "update-havok-settings", "update-havok-inertia", "search-havok-material", "copy-controlled-blocks",
    "copy-priorities", "remove-controlled-blocks", "quadratic-to-linear", "fix-exported-kf", "optimize-animations",
    "add-transform-data", "add-headtracking-anim", "add-facial-anim", "weijiesen-blow-up", "add-skeleton-blocks",
    "update-mopp-code", "remove-nodes", "attach-parent", "adjust-transform", "copy-geometry-blocks",
    "merge-properties", "group-shapes", "vertex-paint", "merge-shapes", "apply-transform", "add-root-collision-node",
    "add-bounding-box", "add-lod-node", "remove-hidden-faces",
];
const VALUE_MODES: [&str; 12] =
    ["set", "add", "multiply", "replace", "prepend", "append", "and", "and-not", "or", "remove", "round", "multiply-round"];
const OLD_MODES: [&str; 11] =
    ["equal", "not-equal", "greater", "lesser", "contains", "doesnt-contain", "starts-with", "ends-with", "and", "and-not", "regex"];

#[derive(Parser, Debug)]
#[command(disable_help_flag = true, disable_version_flag = true, args_override_self = true)]
struct ProcessArgs {
    processor: String,
    path: String,
    #[arg(long = "output", default_value = "")]
    output_path: String,
    #[arg(long = "in-place")]
    in_place: bool,
    #[arg(long, overrides_with = "no_recursive")]
    recursive: bool,
    #[arg(long = "no-recursive", overrides_with = "recursive")]
    no_recursive: bool,
    #[arg(long)]
    search: Option<String>,
    #[arg(long)]
    replace: Option<String>,
    #[arg(long = "replacement", num_args = 2, action = clap::ArgAction::Append, allow_hyphen_values = true)]
    replacement: Vec<String>,
    #[arg(long = "case-sensitive")]
    case_sensitive: bool,
    #[arg(long = "regex")]
    use_regex: bool,
    #[arg(long = "fix-absolute")]
    fix_absolute: bool,
    #[arg(long = "report-only")]
    report_only: bool,
    #[arg(long = "json-direction")]
    json_direction: Option<String>,
    #[arg(long = "default-extension", default_value = "nif")]
    default_extension: String,
    #[arg(long = "decimal-digits", default_value = "8", allow_hyphen_values = true)]
    decimal_digits: String,
    #[arg(long = "rotation-output")]
    rotation_output: Option<String>,
    #[arg(long = "block")]
    tweak_blocks: Vec<String>,
    #[arg(long)]
    inherited: bool,
    #[arg(long = "field-path")]
    field_path: Option<String>,
    #[arg(long = "value", default_value = "", allow_hyphen_values = true)]
    tweak_value: String,
    #[arg(long = "value-mode", default_value = "set")]
    value_mode: String,
    #[arg(long = "old-value-check")]
    old_value_check: bool,
    #[arg(long = "old-path", default_value = "")]
    old_path: String,
    #[arg(long = "old-mode", default_value = "equal")]
    old_mode: String,
    #[arg(long = "old-value", default_value = "", allow_hyphen_values = true)]
    old_value: String,
    #[arg(long = "add-if-missing")]
    add_if_missing: bool,
    #[arg(long = "face-normals")]
    face_normals: bool,
    #[arg(long)]
    triangulate: bool,
    #[arg(long)]
    stripify: bool,
    /// decimate: largest change it may make to a shape's surface, in NIF units.
    #[arg(long = "max-error", default_value = "0.5")]
    max_error: f64,
    /// decimate: share of each shape's triangles to stop at; 0 lets --max-error alone decide.
    #[arg(long = "ratio", default_value = "0")]
    ratio: f64,
    #[arg(long = "vertex-cache", overrides_with = "no_vertex_cache")]
    vertex_cache: bool,
    #[arg(long = "no-vertex-cache", overrides_with = "vertex_cache")]
    no_vertex_cache: bool,
    #[arg(long, overrides_with = "no_overdraw")]
    overdraw: bool,
    #[arg(long = "no-overdraw", overrides_with = "overdraw")]
    no_overdraw: bool,
    #[arg(long = "vertex-fetch", overrides_with = "no_vertex_fetch")]
    vertex_fetch: bool,
    #[arg(long = "no-vertex-fetch", overrides_with = "vertex_fetch")]
    no_vertex_fetch: bool,
    #[arg(long)]
    flags1: Option<String>,
    #[arg(long)]
    flags2: Option<String>,
    #[arg(long = "flag-mode", default_value = "add")]
    flag_mode: String,
    #[arg(long = "map-scale", default_value = "0.8", allow_hyphen_values = true)]
    map_scale: String,
    #[arg(long = "normal-intensity", allow_hyphen_values = true)]
    normal_intensity: Option<String>,
    #[arg(long = "blend-intensity", allow_hyphen_values = true)]
    blend_intensity: Option<String>,
    #[arg(long = "soft-scale", default_value = "0.05", allow_hyphen_values = true)]
    soft_scale: String,
    #[arg(long = "convert-to-malleable")]
    convert_to_malleable: bool,
    #[arg(long = "setting")]
    havok_settings: Vec<String>,
    #[arg(long = "update-inertia", overrides_with = "no_update_inertia")]
    update_inertia: bool,
    #[arg(long = "no-update-inertia", overrides_with = "update_inertia")]
    no_update_inertia: bool,
    #[arg(long = "update-center", overrides_with = "no_update_center")]
    update_center: bool,
    #[arg(long = "no-update-center", overrides_with = "update_center")]
    no_update_center: bool,
    #[arg(long = "update-penetration")]
    update_penetration: bool,
    #[arg(long = "penetration-statics")]
    penetration_statics: bool,
    #[arg(long = "depth-multiplier", default_value = "0.2", allow_hyphen_values = true)]
    depth_multiplier: String,
    #[arg(long = "body-part-mult")]
    body_part_mult: Vec<String>,
    #[arg(long = "material-search", allow_hyphen_values = true)]
    material_search: Option<String>,
    #[arg(long = "material-replace", allow_hyphen_values = true)]
    material_replace: Option<String>,
    #[arg(long = "skip-root-collision")]
    skip_root_collision: bool,
    #[arg(long = "source-dir")]
    source_dir: Option<String>,
    #[arg(long = "source-file")]
    source_file: Option<String>,
    #[arg(long = "copy-geometry", overrides_with = "no_copy_geometry")]
    copy_geometry: bool,
    #[arg(long = "no-copy-geometry", overrides_with = "copy_geometry")]
    no_copy_geometry: bool,
    #[arg(long = "copy-transform")]
    copy_transform: bool,
    #[arg(long = "copy-shader")]
    copy_shader: bool,
    #[arg(long = "copy-texture-set")]
    copy_texture_set: bool,
    #[arg(long = "name")]
    controlled_names: Vec<String>,
    #[arg(long = "exact-match", overrides_with = "partial_match")]
    exact_match: bool,
    #[arg(long = "partial-match", overrides_with = "exact_match")]
    partial_match: bool,
    #[arg(long = "not-matching")]
    not_matching: bool,
    #[arg(long = "rotation-keys", overrides_with = "no_rotation_keys")]
    rotation_keys: bool,
    #[arg(long = "no-rotation-keys", overrides_with = "rotation_keys")]
    no_rotation_keys: bool,
    #[arg(long = "translation-keys", overrides_with = "no_translation_keys")]
    translation_keys: bool,
    #[arg(long = "no-translation-keys", overrides_with = "translation_keys")]
    no_translation_keys: bool,
    #[arg(long = "cycle-clamp-only")]
    cycle_clamp_only: bool,
    #[arg(long = "head-key-value-14", default_value = "0.0", allow_hyphen_values = true)]
    key_value_14: String,
    #[arg(long = "head-key-value-23", default_value = "100.0", allow_hyphen_values = true)]
    key_value_23: String,
    #[arg(long = "head-key-time-2", default_value = "20.0", allow_hyphen_values = true)]
    key_time_2: String,
    #[arg(long = "head-key-time-3", default_value = "80.0", allow_hyphen_values = true)]
    key_time_3: String,
    #[arg(long = "remove-existing-facial")]
    remove_existing_facial: bool,
    #[arg(long = "facial-mod", allow_hyphen_values = true)]
    facial_mods: Vec<String>,
    #[arg(long = "no-facial-mods")]
    no_facial_mods: bool,
    #[arg(long = "node-type")]
    node_type: Option<String>,
    #[arg(long = "find-name", default_value = "##SightingNode")]
    find_name: String,
    #[arg(long = "parent-name", default_value = "##ISControl")]
    parent_name: String,
    #[arg(long = "transform-mode", default_value = "add")]
    transform_mode: String,
    #[arg(long = "translate-x", allow_hyphen_values = true)]
    translate_x: Option<String>,
    #[arg(long = "translate-y", allow_hyphen_values = true)]
    translate_y: Option<String>,
    #[arg(long = "translate-z", allow_hyphen_values = true)]
    translate_z: Option<String>,
    #[arg(long, allow_hyphen_values = true)]
    yaw: Option<String>,
    #[arg(long, allow_hyphen_values = true)]
    pitch: Option<String>,
    #[arg(long, allow_hyphen_values = true)]
    roll: Option<String>,
    #[arg(long, allow_hyphen_values = true)]
    scale: Option<String>,
    #[arg(long = "property-type")]
    property_types: Vec<String>,
    #[arg(long = "ignore-name", overrides_with = "compare_name")]
    ignore_name: bool,
    #[arg(long = "compare-name", overrides_with = "ignore_name")]
    compare_name: bool,
    #[arg(long)]
    split: bool,
    #[arg(long = "all-features")]
    all_features: bool,
    #[arg(long = "paint-mode", default_value = "set")]
    paint_mode: String,
    #[arg(long = "shape-name", default_value = "")]
    shape_name: String,
    #[arg(long, default_value = "FFFFFFFF")]
    color: String,
    #[arg(long = "replacement-color", default_value = "FFFFFFFF")]
    replacement_color: String,
    #[arg(long = "skip-color")]
    skip_color: Option<String>,
    #[arg(long = "all-white")]
    all_white: bool,
    #[arg(long = "adjust-mode", default_value = "multiply")]
    adjust_mode: String,
    #[arg(long = "adjust-h", allow_hyphen_values = true)]
    adjust_h: Option<String>,
    #[arg(long = "adjust-s", allow_hyphen_values = true)]
    adjust_s: Option<String>,
    #[arg(long = "adjust-l", allow_hyphen_values = true)]
    adjust_l: Option<String>,
    #[arg(long = "adjust-a", allow_hyphen_values = true)]
    adjust_a: Option<String>,
    #[arg(long = "apply-skinned")]
    apply_skinned: bool,
    #[arg(long = "apply-animated")]
    apply_animated: bool,
    #[arg(long = "apply-collision")]
    apply_collision: bool,
    #[arg(long = "apply-root")]
    apply_root: bool,
    #[arg(long = "apply-controller-manager")]
    apply_controller_manager: bool,
    #[arg(long = "bounding-flags", default_value = "12", allow_hyphen_values = true)]
    bounding_flags: String,
    #[arg(long, num_args = 3, allow_hyphen_values = true)]
    center: Vec<String>,
    #[arg(long, num_args = 3, allow_hyphen_values = true)]
    extent: Vec<String>,
    #[arg(long = "lod-data", default_value = "range")]
    lod_data: String,
    #[arg(long = "lod-extent", allow_hyphen_values = true)]
    lod_extents: Vec<String>,
    #[arg(long = "lod-proportion", allow_hyphen_values = true)]
    lod_proportions: Vec<String>,
    #[arg(long = "single-root", overrides_with = "multiple_roots")]
    single_root: bool,
    #[arg(long = "multiple-roots", overrides_with = "single_root")]
    multiple_roots: bool,
    #[arg(long = "from")]
    from_type: Option<String>,
    #[arg(long = "to")]
    to_type: Option<String>,
    #[arg(long = "root-only")]
    root_only: bool,
    #[arg(long = "rename-root", overrides_with = "keep_root_name")]
    rename_root: bool,
    #[arg(long = "keep-root-name", overrides_with = "rename_root")]
    keep_root_name: bool,
}

fn optional_float(hint: &str, value: &Option<String>) -> Result<Value, CliError> {
    value.as_deref().map(|text| parse_float(hint, text).map(|f| json!(f))).transpose().map(|v| v.unwrap_or(Value::Null))
}

fn float_list(hint: &str, values: &[String]) -> Result<Value, CliError> {
    values.iter().map(|v| parse_float(hint, v).map(|f| json!(f))).collect::<Result<Vec<_>, _>>().map(Value::Array)
}

/// Python `int(text, 0)`.
fn int_base0(text: &str) -> Option<i64> {
    let trimmed = text.trim();
    let (negative, unsigned) = match trimmed.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, trimmed.strip_prefix('+').unwrap_or(trimmed)),
    };
    let lower = unsigned.to_ascii_lowercase();
    let value = if let Some(hex) = lower.strip_prefix("0x") {
        i64::from_str_radix(hex, 16).ok()?
    } else if let Some(oct) = lower.strip_prefix("0o") {
        i64::from_str_radix(oct, 8).ok()?
    } else if let Some(bin) = lower.strip_prefix("0b") {
        i64::from_str_radix(bin, 2).ok()?
    } else if lower.len() > 1 && lower.starts_with('0') && lower.bytes().any(|b| b != b'0') {
        return None;
    } else {
        lower.parse::<i64>().ok()?
    };
    Some(if negative { -value } else { value })
}

fn numeric_or_symbolic(value: &Option<String>) -> Value {
    match value {
        None => Value::Null,
        Some(text) => int_base0(text).map_or_else(|| json!(text.trim()), |n| json!(n)),
    }
}

fn sort_key(path: &Path) -> Vec<String> {
    path.components().map(|c| c.as_os_str().to_string_lossy().to_lowercase()).collect()
}

fn walk(dir: &Path, recursive: bool, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if recursive {
                walk(&path, recursive, out);
            }
        } else if path.is_file() {
            out.push(path);
        }
    }
}

fn extensions_for(processor: &str, json_direction: Option<&str>) -> Vec<&'static str> {
    if processor == "json-converter" {
        return match json_direction {
            Some("to-json") => vec![".nif", ".kf"],
            Some(_) => vec![".json"],
            None => vec![".nif", ".kf", ".json"],
        };
    }
    match processor {
        "replace-assets" => vec![".nif", ".bgsm", ".bgem"],
        "remove-unused-nodes" => vec![".nif", ".kf", ".kfm"],
        "remove-controlled-blocks" | "optimize-animations" | "remove-nodes" | "adjust-transform" => vec![".nif", ".kf"],
        "quadratic-to-linear" | "fix-exported-kf" | "add-transform-data" | "add-headtracking-anim" | "add-facial-anim"
        | "copy-controlled-blocks" | "copy-priorities" | "add-skeleton-blocks" => vec![".kf"],
        "universal-tweaker" => vec![".nif", ".kf", ".bgsm", ".bgem"],
        _ => vec![".nif"],
    }
}

fn suffix_lower(path: &Path) -> String {
    path.extension().map_or(String::new(), |e| format!(".{}", e.to_string_lossy().to_lowercase()))
}

fn relative(file: &Path, root: &Path) -> PathBuf {
    file.strip_prefix(root).map_or_else(|_| file.to_path_buf(), Path::to_path_buf)
}

fn parse_havok_settings(settings: &[String]) -> Result<Map<String, Value>, String> {
    let mut out = Map::new();
    for setting in settings {
        let Some((name, value)) = setting.split_once('=') else {
            return Err(format!("Invalid --setting {}; expected NAME=VALUE", crate::pyjson::py_repr_str(setting)));
        };
        let name = name.trim().to_lowercase().replace(['-', ' '], "_");
        let lowered = value.to_lowercase();
        let parsed = if lowered.contains(['.', 'e']) {
            value.trim().parse::<f64>().ok().map(|f| json!(f))
        } else {
            int_base0(value).map(|n| json!(n))
        };
        out.insert(name, parsed.unwrap_or_else(|| json!(value.trim())));
    }
    Ok(out)
}

pub fn process(rest: &[String], ctx: &Ctx) -> Result<(), CliError> {
    let args: ProcessArgs = leaf_args("process", rest)?;
    check_choice(&format!("'{{{}}}'", PROCESSORS.join("|")), &args.processor, &PROCESSORS)?;
    let processor = args.processor.as_str();
    if let Some(direction) = &args.json_direction {
        check_choice("'--json-direction'", direction, &["to-json", "from-json"])?;
    }
    if let Some(mode) = &args.rotation_output {
        check_choice("'--rotation-output'", mode, &["angle-axis", "euler", "matrix"])?;
    }
    check_choice("'--value-mode'", &args.value_mode, &VALUE_MODES)?;
    check_choice("'--old-mode'", &args.old_mode, &OLD_MODES)?;
    check_choice("'--flag-mode'", &args.flag_mode, &["add", "set", "remove"])?;
    check_choice("'--transform-mode'", &args.transform_mode, &["add", "multiply", "set"])?;
    check_choice("'--paint-mode'", &args.paint_mode, &["set", "adjust", "remove", "replace"])?;
    check_choice("'--adjust-mode'", &args.adjust_mode, &["multiply", "add"])?;
    check_choice("'--lod-data'", &args.lod_data, &["range", "screen"])?;
    if !args.replacement.len().is_multiple_of(2) {
        return Err(CliError::usage("Option '--replacement' requires 2 arguments."));
    }
    let decimal_digits = parse_int("'--decimal-digits'", &args.decimal_digits)?;
    if !(6..=16).contains(&decimal_digits) {
        return Err(CliError::bad_parameter("'--decimal-digits'", format!("{decimal_digits} is not in the range 6<=x<=16.")));
    }
    let bounding_flags = parse_int("'--bounding-flags'", &args.bounding_flags)?;
    let map_scale = parse_float("'--map-scale'", &args.map_scale)?;
    let soft_scale = parse_float("'--soft-scale'", &args.soft_scale)?;
    let depth_multiplier = parse_float("'--depth-multiplier'", &args.depth_multiplier)?;
    let key_value_14 = parse_float("'--head-key-value-14'", &args.key_value_14)?;
    let key_value_23 = parse_float("'--head-key-value-23'", &args.key_value_23)?;
    let key_time_2 = parse_float("'--head-key-time-2'", &args.key_time_2)?;
    let key_time_3 = parse_float("'--head-key-time-3'", &args.key_time_3)?;
    let normal_intensity = optional_float("'--normal-intensity'", &args.normal_intensity)?;
    let blend_intensity = optional_float("'--blend-intensity'", &args.blend_intensity)?;
    let translate = [
        optional_float("'--translate-x'", &args.translate_x)?,
        optional_float("'--translate-y'", &args.translate_y)?,
        optional_float("'--translate-z'", &args.translate_z)?,
    ];
    let (yaw, pitch, roll, scale) = (
        optional_float("'--yaw'", &args.yaw)?,
        optional_float("'--pitch'", &args.pitch)?,
        optional_float("'--roll'", &args.roll)?,
        optional_float("'--scale'", &args.scale)?,
    );
    let adjust = [
        optional_float("'--adjust-h'", &args.adjust_h)?,
        optional_float("'--adjust-s'", &args.adjust_s)?,
        optional_float("'--adjust-l'", &args.adjust_l)?,
        optional_float("'--adjust-a'", &args.adjust_a)?,
    ];
    let lod_extents = float_list("'--lod-extent'", &args.lod_extents)?;
    let lod_proportions = float_list("'--lod-proportion'", &args.lod_proportions)?;
    let center = if args.center.is_empty() { Value::Null } else { float_list("'--center'", &args.center)? };
    let extent = if args.extent.is_empty() { Value::Null } else { float_list("'--extent'", &args.extent)? };

    let mut report_only = args.report_only;
    if processor == "search-havok-material" && args.material_replace.is_none() {
        report_only = true;
    }
    let mut controlled_names = args.controlled_names.clone();
    if controlled_names.is_empty() {
        controlled_names = match processor {
            "quadratic-to-linear" | "remove-controlled-blocks" => vec!["Head".into(), "Neck".into()],
            "add-skeleton-blocks" => vec!["Weapon".into(), "HeadAnims".into()],
            "merge-shapes" => vec![".dds".into()],
            _ => vec![],
        };
    }
    let exact_match = if args.exact_match { true } else if args.partial_match { false } else { processor != "merge-shapes" };
    let mut facial_mods = args.facial_mods.clone();
    if processor == "add-facial-anim" && facial_mods.is_empty() && !args.no_facial_mods {
        facial_mods = vec![
            "99 Aah 0.466667 0 1.499999 1".into(),
            "99 Eh 1.500000 1".into(),
            "99 BigAah 1.5 1 1.833333 0.1 3.333333 0.5 4.033333 1".into(),
        ];
    }
    let in_place = args.in_place;
    if processor == "json-converter" && in_place {
        return fail("json-converter requires --output", ctx);
    }
    if report_only && !matches!(processor, "replace-assets" | "universal-tweaker" | "update-shader-flags" | "search-havok-material") {
        return fail("--report-only is not valid for this processor", ctx);
    }
    if !report_only && in_place != args.output_path.is_empty() {
        return fail("Select exactly one of --output or --in-place", ctx);
    }
    if report_only && (in_place || !args.output_path.is_empty()) {
        return fail("--report-only does not accept --output or --in-place", ctx);
    }
    let source = resolve(Path::new(&args.path));
    if !source.exists() {
        return fail(format!("Path not found: {}", source.display()), ctx);
    }
    let extensions = extensions_for(processor, args.json_direction.as_deref());
    let mut files: Vec<PathBuf> = vec![];
    let source_root = if source.is_file() {
        if extensions.contains(&suffix_lower(&source).as_str()) {
            files.push(source.clone());
        }
        source.parent().map_or_else(|| source.clone(), Path::to_path_buf)
    } else {
        walk(&source, !args.no_recursive, &mut files);
        files.retain(|f| extensions.contains(&suffix_lower(f).as_str()));
        files.sort_by_key(|f| sort_key(f));
        source.clone()
    };
    if files.is_empty() {
        let mut expected: Vec<&str> = extensions.clone();
        expected.sort_unstable();
        return fail(format!("No {} files found: {}", expected.join(", "), source.display()), ctx);
    }
    let mut source_dir = args.source_dir.as_ref().map(PathBuf::from);
    let mut copy_source_file = args.source_file.as_ref().map(PathBuf::from);
    if matches!(processor, "copy-controlled-blocks" | "copy-priorities") && source_dir.is_none() {
        return fail("--source-dir is required for this processor", ctx);
    }
    if processor == "copy-geometry-blocks" {
        if source_dir.is_some() == copy_source_file.is_some() {
            return fail("Select exactly one of --source-dir or --source-file", ctx);
        }
        if let Some(dir) = source_dir.take() {
            let dir = resolve(&dir);
            if !dir.is_dir() {
                return fail(format!("Source directory not found: {}", dir.display()), ctx);
            }
            source_dir = Some(dir);
        } else if let Some(file) = copy_source_file.take() {
            let file = resolve(&file);
            if !file.is_file() {
                return fail(format!("Source file not found: {}", file.display()), ctx);
            }
            copy_source_file = Some(file);
        }
    }
    let destination = (!args.output_path.is_empty()).then(|| resolve(Path::new(&args.output_path)));
    let mask = |text: &Option<String>| -> Result<Value, String> {
        match text {
            None => Ok(Value::Null),
            Some(text) => int_base0(text)
                .map(|n| json!(n))
                .ok_or_else(|| format!("invalid literal for int() with base 0: {}", crate::pyjson::py_repr_str(text))),
        }
    };
    let (flags1, flags2) = match mask(&args.flags1).and_then(|a| mask(&args.flags2).map(|b| (a, b))) {
        Ok(pair) => pair,
        Err(error) => return fail(format!("Invalid numeric option: {error}"), ctx),
    };
    let settings = match parse_havok_settings(&args.havok_settings) {
        Ok(settings) => settings,
        Err(message) => return fail(message, ctx),
    };
    let mut multipliers = Map::new();
    for value in &args.body_part_mult {
        let Some((part, multiplier)) = value.split_once('=') else {
            return fail(format!("Invalid --body-part-mult {}; expected PART=MULTIPLIER", crate::pyjson::py_repr_str(value)), ctx);
        };
        match (int_base0(part), multiplier.trim().parse::<f64>()) {
            (Some(part), Ok(multiplier)) => {
                multipliers.insert(part.to_string(), json!(multiplier));
            }
            _ => return fail(format!("Invalid --body-part-mult {}", crate::pyjson::py_repr_str(value)), ctx),
        }
    }
    let flag = |positive: bool, negative: bool, default: bool| if positive { true } else if negative { false } else { default };
    let mut options = Map::new();
    let mut set = |key: &str, value: Value| {
        options.insert(key.to_string(), value);
    };
    set("search", json!(args.search));
    set("replace", json!(args.replace));
    set("pairs", Value::Array(args.replacement.chunks(2).map(|pair| json!(pair)).collect()));
    set("case_sensitive", json!(args.case_sensitive));
    set("regex", json!(args.use_regex));
    set("fix_absolute", json!(args.fix_absolute));
    set("report_only", json!(report_only));
    set("json_direction", json!(args.json_direction));
    set("default_extension", json!(args.default_extension.trim_start_matches('.')));
    set("decimal_digits", json!(decimal_digits));
    set("rotation_output", json!(args.rotation_output));
    set("blocks", json!(args.tweak_blocks));
    set("inherited", json!(args.inherited));
    set("field_path", json!(args.field_path));
    set("value", json!(args.tweak_value));
    set("value_mode", json!(args.value_mode));
    set("old_value_check", json!(args.old_value_check));
    set("old_path", json!(args.old_path));
    set("old_mode", json!(args.old_mode));
    set("old_value", json!(args.old_value));
    set("add_if_missing", json!(args.add_if_missing));
    set("face_normals", json!(args.face_normals));
    set("triangulate", json!(args.triangulate));
    set("stripify", json!(args.stripify));
    set("max_error", json!(args.max_error));
    set("ratio", json!(args.ratio));
    set("vertex_cache", json!(flag(args.vertex_cache, args.no_vertex_cache, true)));
    set("overdraw", json!(flag(args.overdraw, args.no_overdraw, true)));
    set("vertex_fetch", json!(flag(args.vertex_fetch, args.no_vertex_fetch, true)));
    set("flags1", flags1);
    set("flags2", flags2);
    set("mode", json!(args.flag_mode));
    set("map_scale", json!(map_scale));
    set("normal_intensity", normal_intensity);
    set("blend_intensity", blend_intensity);
    set("soft_scale", json!(soft_scale));
    set("convert_to_malleable", json!(args.convert_to_malleable));
    set("settings", Value::Object(settings));
    set("update_inertia", json!(flag(args.update_inertia, args.no_update_inertia, true)));
    set("update_center", json!(flag(args.update_center, args.no_update_center, true)));
    set("update_penetration", json!(args.update_penetration));
    set("penetration_statics", json!(args.penetration_statics));
    set("depth_multiplier", json!(depth_multiplier));
    set("body_part_multipliers", if args.body_part_mult.is_empty() { Value::Null } else { Value::Object(multipliers) });
    set("material_search", numeric_or_symbolic(&args.material_search));
    set("material_replace", numeric_or_symbolic(&args.material_replace));
    set("skip_root", json!(args.skip_root_collision));
    set("copy_geometry", json!(flag(args.copy_geometry, args.no_copy_geometry, true)));
    set("copy_transform", json!(args.copy_transform));
    set("copy_shader", json!(args.copy_shader));
    set("copy_texture_set", json!(args.copy_texture_set));
    set("names", json!(controlled_names));
    set("exact_match", json!(exact_match));
    set("not_matching", json!(args.not_matching));
    set("add_rotation", json!(flag(args.rotation_keys, args.no_rotation_keys, true)));
    set("add_translation", json!(flag(args.translation_keys, args.no_translation_keys, true)));
    set("cycle_clamp_only", json!(args.cycle_clamp_only));
    set("key_value_14", json!(key_value_14));
    set("key_value_23", json!(key_value_23));
    set("key_time_2", json!(key_time_2));
    set("key_time_3", json!(key_time_3));
    set("remove_existing_facial", json!(args.remove_existing_facial));
    set("facial_mods", if !facial_mods.is_empty() || args.no_facial_mods { json!(facial_mods) } else { Value::Null });
    set("node_type", json!(args.node_type));
    set("find_name", json!(args.find_name));
    set("parent_name", json!(args.parent_name));
    set("transform_mode", json!(args.transform_mode));
    let [translate_x, translate_y, translate_z] = translate;
    set("translate_x", translate_x);
    set("translate_y", translate_y);
    set("translate_z", translate_z);
    set("yaw", yaw);
    set("pitch", pitch);
    set("roll", roll);
    set("scale", scale);
    set("property_types", if args.property_types.is_empty() { Value::Null } else { json!(args.property_types) });
    set("ignore_name", json!(flag(args.ignore_name, args.compare_name, true)));
    set("split", json!(args.split));
    set("all_features", json!(args.all_features));
    set("paint_mode", json!(args.paint_mode));
    set("shape_name", json!(args.shape_name));
    set("color", json!(args.color));
    set("replacement_color", json!(args.replacement_color));
    set("skip_color", json!(args.skip_color));
    set("skip_color_enabled", json!(args.skip_color.is_some()));
    set("all_white", json!(args.all_white));
    set("adjust_mode", json!(args.adjust_mode));
    let [adjust_h, adjust_s, adjust_l, adjust_a] = adjust;
    set("adjust_h", adjust_h);
    set("adjust_s", adjust_s);
    set("adjust_l", adjust_l);
    set("adjust_a", adjust_a);
    set("apply_skinned", json!(args.apply_skinned));
    set("apply_animated", json!(args.apply_animated));
    set("apply_collision", json!(args.apply_collision));
    set("apply_root", json!(args.apply_root));
    set("apply_controller_manager", json!(args.apply_controller_manager));
    set("bounding_flags", json!(bounding_flags));
    set("center", center);
    set("extent", extent);
    set("lod_data", json!(args.lod_data));
    set("extents", if args.lod_extents.is_empty() { Value::Null } else { lod_extents });
    set("proportions", if args.lod_proportions.is_empty() { Value::Null } else { lod_proportions });
    set("single_root", json!(flag(args.single_root, args.multiple_roots, true)));
    set("from", json!(args.from_type));
    set("to", json!(args.to_type));
    set("root_only", json!(args.root_only));
    set("rename_root", json!(flag(args.rename_root, args.keep_root_name, true)));

    let mut results: Vec<Value> = vec![];
    for file in &files {
        let mut target = if report_only || in_place {
            file.clone()
        } else if source.is_file() {
            match &destination {
                Some(dest) if dest.is_dir() => dest.join(file.file_name().unwrap_or_default()),
                Some(dest) => dest.clone(),
                None => file.clone(),
            }
        } else {
            destination.clone().unwrap_or_default().join(relative(file, &source_root))
        };
        if processor == "json-converter" {
            let to_json = match args.json_direction.as_deref() {
                Some(direction) => direction == "to-json",
                None => suffix_lower(file) != ".json",
            };
            let name = file.file_name().unwrap_or_default().to_string_lossy().to_string();
            let target_name = if to_json {
                format!("{name}.json")
            } else {
                let stem = file.file_stem().unwrap_or_default().to_string_lossy().to_string();
                if Path::new(&stem).extension().is_none() { format!("{stem}.{}", args.default_extension.trim_start_matches('.')) } else { stem }
            };
            let destination = destination.clone().unwrap_or_default();
            if source.is_dir() {
                target = destination.join(relative(file, &source_root).parent().unwrap_or(Path::new(""))).join(&target_name);
            } else if destination.is_dir() {
                target = destination.join(&target_name);
            }
        }
        let mut file_options = options.clone();
        let relative_name = if source.is_file() { PathBuf::from(file.file_name().unwrap_or_default()) } else { relative(file, &source_root) };
        if matches!(processor, "copy-controlled-blocks" | "copy-priorities") {
            let dir = source_dir.clone().unwrap_or_default();
            file_options.insert("source_file".into(), json!(dir.join(&relative_name).display().to_string()));
        } else if processor == "copy-geometry-blocks" {
            let path = match (&copy_source_file, &source_dir) {
                (Some(file), _) => file.clone(),
                (None, Some(dir)) => dir.join(&relative_name),
                (None, None) => PathBuf::new(),
            };
            file_options.insert("source_file".into(), json!(path.display().to_string()));
        }
        let outcome = process_nif_file(file, &target, processor, &Value::Object(file_options).to_string());
        results.push(match outcome {
            Ok(Value::Object(result)) => {
                let mut merged = Map::new();
                merged.insert("success".into(), json!(true));
                merged.extend(result);
                Value::Object(merged)
            }
            Ok(other) => json!({"success": true, "result": other}),
            Err(error) => json!({
                "success": false,
                "processor": processor,
                "path": file.display().to_string(),
                "output": target.display().to_string(),
                "error": error,
                "changed": false,
                "changes": [],
            }),
        });
    }
    let changed = results.iter().filter(|r| r["changed"].as_bool().unwrap_or(false)).count();
    let failures = results.iter().filter(|r| !r["success"].as_bool().unwrap_or(false)).count();
    emit(
        json!({
            "processor": processor,
            "path": source.display().to_string(),
            "files": results.len(),
            "changed": changed,
            "failures": failures,
            "results": results,
        }),
        ctx,
    )
}
