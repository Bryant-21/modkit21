use super::{emit, fail, leaf_args, resolve};
use crate::commands::archive::{check_choice, parse_float, parse_int};
use crate::error::CliError;
use crate::output::{Ctx, output};
use havok_native::hkx::{HkxFile, HkxMember, types::HkxValue};
use nif_core_native::model::NifValue;
use clap::Parser;
use serde_json::{Map, Value, json};
use std::path::{Path, PathBuf};

const PROCESSORS: [&str; 8] = [
    "analyze-mesh",
    "transform-information",
    "havok-information",
    "find-unwelded-vertices",
    "find-excessive-draw-calls",
    "find-uvs",
    "find-textures",
    "find-hidden-faces",
];
const RESOLUTIONS: [&str; 14] = [
    "not-power-of-two", "not-block-aligned", "lt-128", "lt-256", "lt-512", "lt-1024", "lt-2048", "lt-4096", "gte-128", "gte-256",
    "gte-512", "gte-1024", "gte-2048", "gte-4096",
];

#[derive(Parser, Debug)]
#[command(disable_help_flag = true, disable_version_flag = true, args_override_self = true)]
struct ReportArgs {
    processor: String,
    path: String,
    #[arg(long, overrides_with = "no_recursive")]
    recursive: bool,
    #[arg(long = "no-recursive", overrides_with = "recursive")]
    no_recursive: bool,
    #[arg(long = "cache-size", default_value = "16", allow_hyphen_values = true)]
    cache_size: String,
    #[arg(long = "per-shape")]
    per_shape: bool,
    #[arg(long, overrides_with = "no_threshold")]
    threshold: bool,
    #[arg(long = "no-threshold", overrides_with = "threshold")]
    no_threshold: bool,
    #[arg(long, default_value = "1.5", allow_hyphen_values = true)]
    acmr: String,
    #[arg(long, default_value = "1.5", allow_hyphen_values = true)]
    atvr: String,
    #[arg(long, default_value = "0", allow_hyphen_values = true)]
    vertices: String,
    #[arg(long, overrides_with = "no_translation")]
    translation: bool,
    #[arg(long = "no-translation", overrides_with = "translation")]
    no_translation: bool,
    #[arg(long, overrides_with = "no_rotation")]
    rotation: bool,
    #[arg(long = "no-rotation", overrides_with = "rotation")]
    no_rotation: bool,
    #[arg(long, overrides_with = "no_scale")]
    scale: bool,
    #[arg(long = "no-scale", overrides_with = "scale")]
    no_scale: bool,
    #[arg(long = "skip-empty", overrides_with = "include_empty")]
    skip_empty: bool,
    #[arg(long = "include-empty", overrides_with = "skip_empty")]
    include_empty: bool,
    #[arg(long = "per-object", overrides_with = "summary_only")]
    per_object: bool,
    #[arg(long = "summary-only", overrides_with = "per_object")]
    summary_only: bool,
    #[arg(long = "field")]
    fields: Vec<String>,
    #[arg(long, default_value = "0.1", allow_hyphen_values = true)]
    distance: String,
    #[arg(long = "skip-same")]
    skip_same: bool,
    #[arg(long = "report-vertices")]
    report_vertices: bool,
    #[arg(long = "draw-call-threshold", default_value = "10", allow_hyphen_values = true)]
    draw_call_threshold: String,
    #[arg(long = "u-min", default_value = "0.0", allow_hyphen_values = true)]
    u_min: String,
    #[arg(long = "u-max", allow_hyphen_values = true)]
    u_max: Option<String>,
    #[arg(long = "v-min", default_value = "0.0", allow_hyphen_values = true)]
    v_min: String,
    #[arg(long = "v-max", allow_hyphen_values = true)]
    v_max: Option<String>,
    #[arg(long = "texture-format")]
    texture_formats: Vec<String>,
    #[arg(long = "header-dump", overrides_with = "no_header_dump")]
    header_dump: bool,
    #[arg(long = "no-header-dump", overrides_with = "header_dump")]
    no_header_dump: bool,
    #[arg(long)]
    resolution: Option<String>,
    #[arg(long = "bits-per-pixel", allow_hyphen_values = true)]
    bits_per_pixel: Option<String>,
    #[arg(long)]
    mipmaps: Option<String>,
    #[arg(long = "has-alpha")]
    has_alpha: Option<String>,
    #[arg(long)]
    cubemap: Option<String>,
    #[arg(long)]
    compressed: Option<String>,
    #[arg(long = "dx10-supported")]
    dx10_supported: Option<String>,
    #[arg(long)]
    xbox: Option<String>,
    #[arg(long = "copy-to", default_value = "")]
    copy_to: String,
}

/// Click's `--x/--no-x` pair with a default: only an explicit negative flips it.
fn on_by_default(negative: bool) -> bool {
    !negative
}

fn yes_no(hint: &str, value: &Option<String>) -> Result<Option<bool>, CliError> {
    match value {
        Some(v) => {
            check_choice(hint, v, &["yes", "no"])?;
            Ok(Some(v == "yes"))
        }
        None => Ok(None),
    }
}

fn dds_header_dump(path: &Path) -> Result<Value, String> {
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let data = &bytes[..bytes.len().min(148)];
    if data.len() < 128 || &data[..4] != b"DDS " {
        return Err("Not a valid DDS file".into());
    }
    let u32_at = |offset: usize| u32::from_le_bytes(data[offset..offset + 4].try_into().unwrap());
    let four_cc = String::from_utf8_lossy(data[84..88].split(|b| *b == 0).next().unwrap_or(&[])).into_owned();
    let mut dump = json!({
        "flags": u32_at(8), "height": u32_at(12), "width": u32_at(16), "pitch_or_linear_size": u32_at(20),
        "depth": u32_at(24), "mip_map_count": u32_at(28), "pixel_format_flags": u32_at(80), "four_cc": four_cc,
        "rgb_bit_count": u32_at(88), "red_mask": u32_at(92), "green_mask": u32_at(96), "blue_mask": u32_at(100),
        "alpha_mask": u32_at(104), "caps": u32_at(108), "caps2": u32_at(112),
    });
    if (four_cc == "DX10" || four_cc == "XBOX") && data.len() >= 148 {
        dump["dx10"] = json!({
            "dxgi_format": u32_at(128), "resource_dimension": u32_at(132), "misc_flag": u32_at(136),
            "array_size": u32_at(140), "misc_flags2": u32_at(144),
        });
    }
    Ok(dump)
}

fn collect(dir: &Path, extension: &str, recursive: bool, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if recursive {
                collect(&path, extension, recursive, out);
            }
        } else if path.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case(extension)) {
            out.push(path);
        }
    }
}

fn texture_report(file: &Path, source: &Path, args: &ReportArgs, filters: &TextureFilters) -> Result<Option<Value>, String> {
    let info = directxtex_native::texdiag_info_bytes(file)?;
    let mut data = json!({
        "width": info.width, "height": info.height, "depth": info.depth, "mip_levels": info.mip_levels,
        "array_size": info.array_size, "dxgi_format": info.format_bits, "format": info.format_name,
        "dimension": info.dimension, "alpha_mode": info.alpha_mode, "is_cubemap": info.is_cubemap,
        "is_compressed": info.is_compressed, "has_alpha": info.has_alpha, "is_dx10": info.is_dx10,
        "is_xbox": info.is_xbox, "is_power_of_two": info.is_power_of_two, "bits_per_pixel": info.bits_per_pixel,
        "bits_per_color": info.bits_per_color, "image_count": info.image_count, "file_size": info.file_size,
    });
    if args.header_dump {
        data["header"] = dds_header_dump(file)?;
    }
    if !args.texture_formats.is_empty()
        && !args.texture_formats.iter().any(|selected| {
            let selected = selected.to_uppercase();
            selected == info.format_name.to_uppercase() || selected == info.format_bits.to_string()
        })
    {
        return Ok(None);
    }
    let max_resolution = info.width.max(info.height);
    match args.resolution.as_deref() {
        Some("not-power-of-two") if info.is_power_of_two => return Ok(None),
        // D3D11 refuses these and the engine then crashes on the null texture.
        Some("not-block-aligned") if !info.is_compressed || (info.width % 4 == 0 && info.height % 4 == 0) => return Ok(None),
        Some(r) if r.starts_with("lt-") && max_resolution >= r[3..].parse().unwrap_or(0) => return Ok(None),
        Some(r) if r.starts_with("gte-") && max_resolution < r[4..].parse().unwrap_or(0) => return Ok(None),
        _ => {}
    }
    let booleans = [
        (filters.mipmaps, info.mip_levels > 1),
        (filters.has_alpha, info.has_alpha),
        (filters.cubemap, info.is_cubemap),
        (filters.compressed, info.is_compressed),
        (filters.dx10_supported, info.format_bits != 0),
        (filters.xbox, info.is_xbox),
    ];
    if booleans.iter().any(|(selected, actual)| selected.is_some_and(|s| s != *actual)) {
        return Ok(None);
    }
    if filters.bits_per_pixel.is_some_and(|b| b != info.bits_per_pixel as i64) {
        return Ok(None);
    }
    let mut copied_to = String::new();
    if !args.copy_to.is_empty() {
        let root = resolve(Path::new(&args.copy_to));
        let relative = if source.is_file() { file.file_name().map(PathBuf::from).unwrap_or_default() } else { file.strip_prefix(source).unwrap_or(file).to_path_buf() };
        let target = root.join(relative);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        std::fs::copy(file, &target).map_err(|e| e.to_string())?;
        copied_to = target.display().to_string();
    }
    Ok(Some(json!({
        "processor": "find-textures", "path": file.display().to_string(), "game": "dds", "data": data,
        "copied_to": copied_to,
    })))
}

struct TextureFilters {
    mipmaps: Option<bool>,
    has_alpha: Option<bool>,
    cubemap: Option<bool>,
    compressed: Option<bool>,
    dx10_supported: Option<bool>,
    xbox: Option<bool>,
    bits_per_pixel: Option<i64>,
}

pub fn report(rest: &[String], ctx: &Ctx) -> Result<(), CliError> {
    let args: ReportArgs = leaf_args("report", rest)?;
    check_choice("'PROCESSOR'", &args.processor, &PROCESSORS)?;
    if let Some(resolution) = &args.resolution {
        check_choice("'--resolution'", resolution, &RESOLUTIONS)?;
    }
    let cache_size = parse_int("'--cache-size'", &args.cache_size)?;
    let vertices = parse_int("'--vertices'", &args.vertices)?;
    let draw_call_threshold = parse_int("'--draw-call-threshold'", &args.draw_call_threshold)?;
    let acmr = parse_float("'--acmr'", &args.acmr)?;
    let atvr = parse_float("'--atvr'", &args.atvr)?;
    let distance = parse_float("'--distance'", &args.distance)?;
    let u_min = parse_float("'--u-min'", &args.u_min)?;
    let v_min = parse_float("'--v-min'", &args.v_min)?;
    let u_max = args.u_max.as_deref().map(|v| parse_float("'--u-max'", v)).transpose()?;
    let v_max = args.v_max.as_deref().map(|v| parse_float("'--v-max'", v)).transpose()?;
    let filters = TextureFilters {
        mipmaps: yes_no("'--mipmaps'", &args.mipmaps)?,
        has_alpha: yes_no("'--has-alpha'", &args.has_alpha)?,
        cubemap: yes_no("'--cubemap'", &args.cubemap)?,
        compressed: yes_no("'--compressed'", &args.compressed)?,
        dx10_supported: yes_no("'--dx10-supported'", &args.dx10_supported)?,
        xbox: yes_no("'--xbox'", &args.xbox)?,
        bits_per_pixel: args.bits_per_pixel.as_deref().map(|v| parse_int("'--bits-per-pixel'", v)).transpose()?,
    };

    let source = resolve(Path::new(&args.path));
    if !source.exists() {
        return fail(format!("Path not found: {}", source.display()), ctx);
    }
    let processor = args.processor.as_str();
    let extension = if processor == "find-textures" { "dds" } else { "nif" };
    let files = if source.is_file() {
        if source.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case(extension)) {
            vec![source.clone()]
        } else {
            vec![]
        }
    } else {
        let mut files = vec![];
        collect(&source, extension, !args.no_recursive, &mut files);
        files.sort();
        files
    };
    if files.is_empty() {
        return fail(format!("No .{extension} files found: {}", source.display()), ctx);
    }
    if !args.copy_to.is_empty() && processor != "find-textures" {
        return fail("--copy-to is only valid for find-textures", ctx);
    }

    let threshold = if processor == "find-excessive-draw-calls" {
        json!(draw_call_threshold)
    } else {
        json!(on_by_default(args.no_threshold))
    };
    let options = json!({
        "cache_size": cache_size, "per_shape": args.per_shape, "threshold": threshold, "acmr": acmr, "atvr": atvr,
        "vertices": vertices, "translation": on_by_default(args.no_translation),
        "rotation": on_by_default(args.no_rotation), "scale": on_by_default(args.no_scale),
        "skip_empty": on_by_default(args.include_empty), "per_object": on_by_default(args.summary_only),
        "fields": args.fields, "distance": distance, "skip_same": args.skip_same,
        "report_vertices": args.report_vertices, "draw_call_threshold": draw_call_threshold,
        "u_min": u_min, "u_max": u_max, "v_min": v_min, "v_max": v_max,
    })
    .to_string();

    let mut results = vec![];
    let mut examined = 0;
    for file in &files {
        examined += 1;
        let outcome: Result<Option<Value>, String> = if processor == "find-textures" {
            texture_report(file, &source, &args, &filters)
        } else {
            nif_core_native::reports::report_nif_file(file, processor, &options).map(Some)
        };
        match outcome {
            Ok(None) => {}
            Ok(Some(Value::Object(result))) => {
                let mut row = Map::new();
                row.insert("success".into(), json!(true));
                row.extend(result);
                results.push(Value::Object(row));
            }
            Ok(Some(_)) => {}
            Err(error) => results.push(json!({
                "success": false, "processor": processor, "path": file.display().to_string(), "error": error,
            })),
        }
    }
    emit(
        json!({
            "processor": processor,
            "path": source.display().to_string(),
            "files": examined,
            "matched": results.len(),
            "failures": results.iter().filter(|r| r["success"] != json!(true)).count(),
            "results": results,
        }),
        ctx,
    )
}

#[derive(Parser, Debug)]
#[command(disable_help_flag = true, disable_version_flag = true, args_override_self = true)]
struct CollisionArgs {
    path: String,
}

pub fn collision_report(rest: &[String], ctx: &Ctx) -> Result<(), CliError> {
    let args: CollisionArgs = leaf_args("collision-report", rest)?;
    crate::commands::archive::check_existing("'PATH'", &args.path, true, false)?;
    let path = resolve(Path::new(&args.path));
    let nif = nif_core_native::model::NifFile::load(&path).map_err(|e| CliError::failed(e.to_string()))?;
    let mut report = Map::new();
    report.insert("path".into(), json!(path.display().to_string()));
    report.extend(collision_report_value(&nif).as_object().cloned().unwrap_or_default());
    output(Value::Object(report), ctx, Some("blocks"), false, &[])
}

/// `inspection.collision.collision_report`: the `bhk*` blocks of a NIF and their embedded Havok bodies.
pub(crate) fn collision_report_value(nif: &nif_core_native::model::NifFile) -> Value {
    let (mut rows, mut issues) = (vec![], vec![]);
    for block in nif.blocks.iter().filter(|b| b.type_name.starts_with("bhk")) {
        let mut row = Map::new();
        row.insert("block_id".into(), json!(block.block_id));
        row.insert("type".into(), json!(block.type_name));
        for field in COLLISION_FIELDS {
            if let Some(value) = block.fields.get(*field) {
                row.insert((*field).into(), nif_json(value));
            }
        }
        if matches!(block.type_name.as_str(), "bhkPhysicsSystem" | "bhkRagdollSystem") {
            let blob = match block.fields.get("Binary Data") {
                Some(NifValue::Struct(binary)) => match binary.get("Data") {
                    Some(NifValue::Bytes(bytes)) => bytes.clone(),
                    Some(NifValue::Array(items)) => items.iter().map(|v| v.as_i64() as u8).collect(),
                    _ => vec![],
                },
                _ => vec![],
            };
            row.insert("blob_bytes".into(), json!(blob.len()));
            match havok_native::hkx::HkxFile::read(&blob) {
                Ok(hkx) => describe_blob(&hkx, &mut row),
                Err(error) => {
                    row.insert("parse_error".into(), json!(error.to_string()));
                    issues.push(json!({"block_id": block.block_id, "message": error.to_string()}));
                }
            }
        }
        rows.push(Value::Object(row));
    }
    json!({"has_collision": !rows.is_empty(), "collision_block_count": rows.len(), "blocks": rows,
        "issues": issues, "complete": issues.is_empty()})
}

const COLLISION_FIELDS: &[&str] =
    &["Target", "Body", "Flags", "Shape", "Havok Filter", "Havok Filter Copy", "Motion System", "Mass", "Layer", "Material"];

fn nif_json(value: &NifValue) -> Value {
    let floats = |items: &[f32]| json!(items.iter().map(|x| f64::from(*x)).collect::<Vec<_>>());
    match value {
        NifValue::Null => Value::Null,
        NifValue::Bool(b) => json!(b),
        NifValue::Int(i) => json!(i),
        NifValue::UInt(u) => json!(u),
        NifValue::Float(f) => json!(f),
        NifValue::FloatNan(u) => json!(*u as i64),
        NifValue::String(s) | NifValue::Char(s) => json!(s),
        NifValue::Ref(r) => json!(r),
        NifValue::Bytes(b) => json!(b),
        NifValue::Vec3(a) | NifValue::Color3(a) => floats(a),
        NifValue::Vec4(a) | NifValue::Color4(a) | NifValue::Quaternion(a) => floats(a),
        NifValue::Matrix33(m) => Value::Array(m.iter().map(|r| floats(r)).collect()),
        NifValue::Matrix44(m) => Value::Array(m.iter().map(|r| floats(r)).collect()),
        NifValue::Array(items) => Value::Array(items.iter().map(nif_json).collect()),
        NifValue::Struct(map) => Value::Object(map.iter().map(|(k, v)| (k.clone(), nif_json(v))).collect()),
    }
}

fn describe_blob(hkx: &HkxFile, row: &mut Map<String, Value>) {
    let mut classes: std::collections::BTreeMap<&str, usize> = Default::default();
    for object in hkx.objects() {
        *classes.entry(object.class_name.as_str()).or_default() += 1;
    }
    let shapes: std::collections::BTreeSet<&str> = classes.keys().copied().filter(|c| c.contains("Shape")).collect();
    row.insert("classes".into(), json!(classes));
    row.insert("shape_classes".into(), json!(shapes));
    let systems: Vec<Value> = hkx
        .objects()
        .iter()
        .filter(|o| matches!(o.class_name.as_str(), "hknpPhysicsSystemData" | "hknpRagdollData"))
        .map(|object| {
            let members = |name: &str| -> Vec<&[HkxMember]> {
                match object.members.iter().rev().find(|m| m.name == name).map(|m| &m.value) {
                    Some(HkxValue::Array(items)) => items.iter().filter_map(HkxValue::as_object_members).collect(),
                    _ => vec![],
                }
            };
            let count = |name: &str| match object.members.iter().rev().find(|m| m.name == name).map(|m| &m.value) {
                Some(HkxValue::Array(items)) => items.len(),
                _ => 0,
            };
            json!({"class": object.class_name,
                "bodies": members("bodyCinfos").into_iter().map(body_row).collect::<Vec<_>>(),
                "motions": members("motionCinfos").into_iter().map(body_row).collect::<Vec<_>>(),
                "materials": count("materials"), "constraints": count("constraintCinfos")})
        })
        .collect();
    row.insert("systems".into(), Value::Array(systems));
}

fn hkx_json(value: &HkxValue) -> Option<Value> {
    Some(match value {
        HkxValue::Bool(v) => json!(v),
        HkxValue::I8(v) => json!(v),
        HkxValue::U8(v) => json!(v),
        HkxValue::I16(v) => json!(v),
        HkxValue::U16(v) => json!(v),
        HkxValue::I32(v) => json!(v),
        HkxValue::U32(v) => json!(v),
        HkxValue::I64(v) => json!(v),
        HkxValue::U64(v) => json!(v),
        HkxValue::F32(v) | HkxValue::Half(v) => json!(f64::from(*v)),
        HkxValue::F32List(vs) => json!(vs.iter().map(|v| f64::from(*v)).collect::<Vec<_>>()),
        HkxValue::String { value, .. } => json!(value),
        HkxValue::Array(items) => Value::Array(items.iter().filter_map(hkx_json).collect()),
        _ => return None,
    })
}

fn body_row(members: &[HkxMember]) -> Value {
    const KEYS: [&str; 12] = [
        "motionId", "motionType", "motionPropertiesId", "reservedMotionId", "qualityId", "materialId",
        "collisionFilterInfo", "flags", "mass", "inverseMass", "position", "orientation",
    ];
    let value = |key: &str| members.iter().rev().find(|m| m.name == key).and_then(|m| hkx_json(&m.value));
    let mut row = Map::new();
    for key in KEYS {
        if let Some(found) = value(key) {
            row.insert(key.into(), found);
        }
    }
    if let Some(info) = row.get("collisionFilterInfo").and_then(Value::as_i64) {
        row.insert("collisionLayer".into(), json!(info & 0xFF));
    }
    Value::Object(row)
}
