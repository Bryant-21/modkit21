use super::sessions::missing_session;
use super::{emit, fail, leaf_args, normpath_abs, skinning};
use crate::commands::archive::{check_choice, parse_float, parse_int};
use crate::error::CliError;
use crate::output::Ctx;
use crate::session::SessionStore;
use clap::Parser;
use mk_core::game_profiles::detect_game;
use nif_core_native::convert_file::detach_extra_data_refs;
use nif_core_native::model::{NifBlock, NifFile, NifValue};
use nif_core_native::operations::OperationResult;
use nif_core_native::operations::collision::{CollisionParams, ShapeType, generate_collision, remove_collision};
use nif_core_native::operations::copy::{collect_dependency_tree, copy_blocks};
use nif_core_native::schema::SCHEMA;
use serde_json::{Map, Value, json};
use std::path::PathBuf;

fn float_json(value: f64) -> Value {
    serde_json::Number::from_f64(value).map_or(Value::Null, Value::Number)
}

fn named(names: &[&str], values: &[f32]) -> Value {
    Value::Object(names.iter().zip(values).map(|(n, v)| ((*n).to_string(), float_json(f64::from(*v)))).collect())
}

/// `m{a}{b}` keys, `a` outer; the name is column-then-row, so each is `rows[b - 1][a - 1]`.
fn matrix_json<'a>(rows: impl Iterator<Item = &'a [f32]>) -> Value {
    let rows: Vec<&[f32]> = rows.collect();
    let mut map = Map::new();
    for a in 0..rows.len() {
        for (b, row) in rows.iter().enumerate() {
            map.insert(format!("m{}{}", a + 1, b + 1), float_json(f64::from(row[a])));
        }
    }
    Value::Object(map)
}

pub(super) fn to_json(value: &NifValue) -> Value {
    match value {
        NifValue::Null => Value::Null,
        NifValue::Bool(b) => json!(b),
        NifValue::Int(i) => json!(i),
        NifValue::UInt(u) => json!(u),
        NifValue::Float(f) => float_json(*f),
        NifValue::FloatNan(_) => Value::Null,
        NifValue::String(s) | NifValue::Char(s) => json!(s),
        NifValue::Ref(r) => json!(r),
        NifValue::Vec3(v) | NifValue::Color3(v) => named(if matches!(value, NifValue::Vec3(_)) { &["x", "y", "z"] } else { &["r", "g", "b"] }, v),
        NifValue::Vec4(v) => named(&["x", "y", "z", "w"], v),
        NifValue::Color4(v) => named(&["r", "g", "b", "a"], v),
        NifValue::Quaternion(v) => named(&["w", "x", "y", "z"], v),
        NifValue::Matrix33(m) => matrix_json(m.iter().map(|row| row.as_slice())),
        NifValue::Matrix44(m) => matrix_json(m.iter().map(|row| row.as_slice())),
        NifValue::Array(items) => Value::Array(items.iter().map(to_json).collect()),
        NifValue::Struct(fields) => Value::Object(fields.iter().map(|(k, v)| (k.clone(), to_json(v))).collect()),
        NifValue::Bytes(bytes) => Value::Array(bytes.iter().map(|b| json!(b)).collect()),
    }
}

pub(super) fn from_json(value: &Value) -> NifValue {
    match value {
        Value::Null => NifValue::Null,
        Value::Bool(b) => NifValue::Bool(*b),
        Value::Number(n) => match (n.as_i64(), n.as_u64()) {
            (Some(i), _) => NifValue::Int(i),
            (None, Some(u)) => NifValue::UInt(u),
            _ => NifValue::Float(n.as_f64().unwrap_or(0.0)),
        },
        Value::String(s) => NifValue::String(s.clone()),
        Value::Array(items) => NifValue::Array(items.iter().map(from_json).collect()),
        Value::Object(map) => NifValue::Struct(map.iter().map(|(k, v)| (k.clone(), from_json(v))).collect()),
    }
}

fn block_json(block: &NifBlock) -> Value {
    Value::Object(block.fields.iter().map(|(name, value)| (bare(name).to_string(), to_json(value))).collect())
}

fn bare(name: &str) -> &str {
    name.split(':').next().unwrap_or(name)
}

fn py_type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "NoneType",
        Value::Bool(_) => "bool",
        Value::Number(n) if n.is_f64() => "float",
        Value::Number(_) => "int",
        Value::String(_) => "str",
        Value::Array(_) => "list",
        Value::Object(_) => "dict",
    }
}

/// Python's `json.JSONDecodeError` text for the common failures (approximate for malformed containers).
pub(super) fn py_json_error(text: &str, error: &serde_json::Error) -> String {
    let chars: Vec<char> = text.chars().collect();
    let line_start: usize = text.split('\n').take(error.line().max(1) - 1).map(|l| l.chars().count() + 1).sum();
    let mut offset = (line_start + error.column().max(1) - 1).min(chars.len());
    if error.is_eof() {
        offset = chars.len();
    }
    let detail = error.to_string();
    if detail.starts_with("expected ident") {
        while offset > 0 && chars[offset - 1].is_alphanumeric() {
            offset -= 1;
        }
    }
    let message = if detail.starts_with("key must be a string") {
        "Expecting property name enclosed in double quotes"
    } else if detail.starts_with("trailing characters") {
        "Extra data"
    } else if detail.starts_with("expected `,`") {
        "Expecting ',' delimiter"
    } else if detail.starts_with("expected `:`") {
        "Expecting ':' delimiter"
    } else {
        "Expecting value"
    };
    let line = 1 + chars[..offset].iter().filter(|c| **c == '\n').count();
    let column = offset - chars[..offset].iter().rposition(|c| *c == '\n').map_or(0, |i| i + 1) + 1;
    format!("{message}: line {line} column {column} (char {offset})")
}

fn parse_json(text: &str) -> Result<Value, String> {
    serde_json::from_str(text).map_err(|e| format!("Invalid JSON: {}", py_json_error(text, &e)))
}

fn fields_object(value: &Value) -> Result<&Map<String, Value>, String> {
    value.as_object().ok_or_else(|| format!("'{}' object has no attribute 'items'", py_type_name(value)))
}

fn parse_ids(text: &str) -> Result<Vec<usize>, String> {
    text.split(',')
        .map(|part| {
            part.trim()
                .parse::<i64>()
                .map(|id| usize::try_from(id).unwrap_or(usize::MAX))
                .map_err(|_| format!("invalid literal for int() with base 10: {}", py_quote(part.trim())))
        })
        .collect()
}

fn py_quote(text: &str) -> String {
    crate::pyjson::py_repr_str(text)
}

fn index(id: i64) -> usize {
    usize::try_from(id).unwrap_or(usize::MAX)
}

enum Step {
    Index(usize),
    Key(String),
}

/// `base[0].key` split into field and index steps.
fn split_field_path(name: &str) -> Option<(String, Vec<Step>)> {
    let first = [name.find('['), name.find('.')].into_iter().flatten().min()?;
    if first == 0 {
        return None;
    }
    let (base, mut rest) = (name[..first].to_string(), &name[first..]);
    let mut steps = vec![];
    while !rest.is_empty() {
        if let Some(inner) = rest.strip_prefix('[') {
            let end = inner.find(']')?;
            steps.push(Step::Index(inner[..end].parse().ok()?));
            rest = &inner[end + 1..];
        } else if let Some(inner) = rest.strip_prefix('.') {
            let mut chars = inner.chars();
            if !chars.next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_') {
                return None;
            }
            let end = inner.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == ' ')).unwrap_or(inner.len());
            steps.push(Step::Key(inner[..end].to_string()));
            rest = &inner[end..];
        } else {
            return None;
        }
    }
    Some((base, steps))
}

fn set_nested(value: &mut NifValue, steps: &[Step], new_value: NifValue) -> bool {
    let Some((last, init)) = steps.split_last() else { return false };
    let mut current = value;
    for step in init {
        current = match (step, current) {
            (Step::Index(i), NifValue::Array(items)) => match items.get_mut(*i) {
                Some(item) => item,
                None => return false,
            },
            (Step::Key(k), NifValue::Struct(fields)) => match fields.get_mut(k) {
                Some(item) => item,
                None => return false,
            },
            _ => return false,
        };
    }
    match (last, current) {
        (Step::Index(i), NifValue::Array(items)) if *i < items.len() => items[*i] = new_value,
        (Step::Key(k), NifValue::Struct(fields)) => {
            fields.insert(k.clone(), new_value);
        }
        _ => return false,
    }
    true
}

fn set_block_field(block: &mut NifBlock, name: &str, value: NifValue) {
    let direct = block.fields.contains_key(name) || block.fields.keys().any(|k| bare(k) == name);
    if !direct
        && let Some((base, steps)) = split_field_path(name)
    {
        let key = block.fields.keys().find(|k| k.as_str() == base || bare(k) == base).cloned();
        if let Some(key) = key {
            let mut updated = block.fields[&key].clone();
            if set_nested(&mut updated, &steps, value.clone()) {
                block.fields.insert(key, updated);
                return;
            }
        }
    }
    block.set_field(name, value);
}

struct Loaded {
    nif: NifFile,
    state: PathBuf,
}

fn load(session_id: &str) -> Result<Loaded, CliError> {
    let (state, _) = SessionStore::default().load(session_id).map_err(|_| missing_session(session_id))?;
    let nif = NifFile::load(&state).map_err(|e| CliError::failed(e.to_string()))?;
    Ok(Loaded { nif, state })
}

fn load_for_batch(session_id: &str) -> Result<Loaded, String> {
    let (state, _) = SessionStore::default().load(session_id).map_err(|_| format!("No session '{session_id}'"))?;
    let nif = NifFile::load(&state).map_err(|e| e.to_string())?;
    Ok(Loaded { nif, state })
}

impl Loaded {
    fn save(&mut self) -> Result<(), String> {
        self.nif.save(Some(self.state.clone())).map_err(|e| e.to_string())
    }
}

fn finish(result: Result<Value, String>, ctx: &Ctx) -> Result<(), CliError> {
    match result {
        Ok(data) => emit(data, ctx),
        Err(error) => fail(error, ctx),
    }
}

#[derive(Parser, Debug)]
#[command(disable_help_flag = true, disable_version_flag = true, args_override_self = true)]
struct InspectArgs {
    #[arg(long, default_value = "")]
    path: String,
    #[arg(long = "session", default_value = "")]
    session_id: String,
    #[arg(long = "block", default_value = "-1", allow_hyphen_values = true)]
    block_id: String,
    #[arg(long = "format")]
    fmt: Option<String>,
}

fn hierarchy(nif: &NifFile) -> Value {
    fn build(nif: &NifFile, id: i64, visited: &mut Vec<i64>) -> Option<Value> {
        if id < 0 || id as usize >= nif.blocks.len() || visited.contains(&id) {
            return None;
        }
        visited.push(id);
        let block = &nif.blocks[id as usize];
        let name = match block.get_field("Name") {
            Some(NifValue::String(s)) => s.clone(),
            _ => String::new(),
        };
        let mut node = Map::new();
        node.insert("id".into(), json!(id));
        node.insert("type".into(), json!(block.type_name));
        node.insert("name".into(), json!(name));
        let children: Vec<Value> =
            block.get_refs(&SCHEMA).into_iter().filter_map(|r| build(nif, i64::from(r), visited)).collect();
        if !children.is_empty() {
            node.insert("children".into(), Value::Array(children));
        }
        Some(Value::Object(node))
    }
    let mut visited = vec![];
    let mut root_ids: Vec<i64> = if nif.header.footer_roots.is_empty() && !nif.blocks.is_empty() {
        vec![0]
    } else {
        nif.header.footer_roots.iter().map(|r| i64::from(*r)).collect()
    };
    root_ids.retain(|r| *r >= 0 && (*r as usize) < nif.blocks.len());
    if root_ids.is_empty() && !nif.blocks.is_empty() {
        root_ids.push(0);
    }
    let mut roots: Vec<Value> = root_ids.iter().filter_map(|id| build(nif, *id, &mut visited)).collect();
    if roots.is_empty() && !nif.blocks.is_empty() {
        let referenced: Vec<i32> = nif.blocks.iter().flat_map(|b| b.get_refs(&SCHEMA)).collect();
        for block in &nif.blocks {
            if !referenced.contains(&(block.block_id as i32))
                && let Some(tree) = build(nif, block.block_id as i64, &mut visited)
            {
                roots.push(tree);
            }
        }
    }
    if roots.is_empty() && !nif.blocks.is_empty() {
        roots.extend(build(nif, 0, &mut visited));
    }
    json!({"roots": roots})
}

fn inspect_nif(nif: &NifFile, block_id: i64) -> Value {
    if block_id == -1 {
        return hierarchy(nif);
    }
    let Some(block) = usize::try_from(block_id).ok().and_then(|id| nif.get_block(id)) else {
        return json!({"error": format!("Block {block_id} not found (0-{})", nif.blocks.len() as i64 - 1)});
    };
    let plan = SCHEMA.get_all_field_plan(&block.type_name);
    let mut fields = Map::new();
    for (name, value) in &block.fields {
        let fdef = plan.iter().find(|entry| &entry.key == name).map(|entry| entry.fdef);
        let integer = match value {
            NifValue::Int(i) => Some(*i),
            NifValue::UInt(u) => i64::try_from(*u).ok(),
            _ => None,
        };
        let shown = match (fdef, integer) {
            (Some(def), Some(i)) if SCHEMA.get_enum(def.type_name).is_some() => {
                let options = SCHEMA.get_enum(def.type_name).map_or(&[][..], |e| e.options);
                json!(options.iter().find(|o| o.value == i).map_or_else(|| i.to_string(), |o| o.name.to_string()))
            }
            (Some(def), Some(i)) if SCHEMA.get_bitflag(def.type_name).is_some() => {
                let options = SCHEMA.get_bitflag(def.type_name).map_or(&[][..], |e| e.options);
                json!(options.iter().filter(|o| (0..63).contains(&o.value) && i & (1 << o.value) != 0).map(|o| o.name).collect::<Vec<_>>())
            }
            _ => to_json(value),
        };
        fields.insert(bare(name).to_string(), shown);
    }
    json!({"block_id": block_id, "type": block.type_name, "fields": fields})
}

pub fn inspect(rest: &[String], ctx: &Ctx) -> Result<(), CliError> {
    let args: InspectArgs = leaf_args("inspect", rest)?;
    if let Some(fmt) = &args.fmt {
        check_choice("'--format'", fmt, &["json", "pretty", "compact", "table"])?;
    }
    let block_id = parse_int("'--block'", &args.block_id)?;
    let mut ctx = ctx.clone();
    if let Some(fmt) = args.fmt {
        ctx.fmt = fmt;
    }
    let result = if !args.path.is_empty() {
        let path = normpath_abs(&args.path);
        if !std::path::Path::new(&path).is_file() {
            Err(format!("File not found: {path}"))
        } else {
            NifFile::load(&path).map(|nif| inspect_nif(&nif, block_id)).map_err(|e| e.to_string())
        }
    } else if !args.session_id.is_empty() {
        let loaded = load(&args.session_id)?;
        Ok(inspect_nif(&loaded.nif, block_id))
    } else {
        Err("Provide either --path (stateless) or --session (open session)".to_string())
    };
    match result {
        Ok(data) => emit(data, &ctx),
        Err(error) => fail(error, &ctx),
    }
}

#[derive(Parser, Debug)]
#[command(disable_help_flag = true, disable_version_flag = true, args_override_self = true)]
struct ModifyArgs {
    session_id: String,
    block_id: String,
    fields_json: String,
}

fn modify_block(nif: &mut NifFile, block_id: i64, fields: &Value) -> Result<Value, String> {
    let object = fields_object(fields)?;
    let Some(block) = usize::try_from(block_id).ok().and_then(|id| nif.blocks.get_mut(id)) else {
        return Err(format!("Block {block_id} not found"));
    };
    for (name, value) in object {
        set_block_field(block, name, from_json(value));
    }
    Ok(json!({"block_id": block_id, "updated_fields": object.keys().collect::<Vec<_>>()}))
}

pub fn modify(rest: &[String], ctx: &Ctx) -> Result<(), CliError> {
    let args: ModifyArgs = leaf_args("modify", rest)?;
    let block_id = parse_int("'BLOCK_ID'", &args.block_id)?;
    let mut loaded = load(&args.session_id)?;
    let result = parse_json(&args.fields_json).and_then(|fields| {
        let outcome = modify_block(&mut loaded.nif, block_id, &fields);
        if outcome.as_ref().is_ok_and(|v| v.get("error").is_none()) {
            loaded.save()?;
        }
        outcome
    });
    finish(result, ctx)
}

fn attach_child(nif: &mut NifFile, parent_id: i64, child: usize) {
    let Some(parent) = usize::try_from(parent_id).ok().and_then(|id| nif.blocks.get_mut(id)) else { return };
    if let Some(NifValue::Array(children)) = parent.get_field_mut("Children") {
        children.push(NifValue::Ref(child as i32));
    }
    if let Some(count) = parent.get_field_mut("Num Children") {
        *count = match &*count {
            NifValue::Int(n) => NifValue::Int(n + 1),
            NifValue::UInt(n) => NifValue::UInt(n + 1),
            other => other.clone(),
        };
    }
}

fn add_block(nif: &mut NifFile, type_name: &str, fields: Option<&Value>, attach_to: i64) -> Result<Value, String> {
    let initial = match fields {
        Some(value) => Some(fields_object(value)?.iter().map(|(k, v)| (k.clone(), from_json(v))).collect()),
        None => None,
    };
    let id = nif.add_block(type_name, initial);
    if attach_to >= 0 {
        attach_child(nif, attach_to, id);
    }
    Ok(json!({"block_id": id, "type": type_name, "fields": block_json(&nif.blocks[id])}))
}

#[derive(Parser, Debug)]
#[command(disable_help_flag = true, disable_version_flag = true, args_override_self = true)]
struct AddArgs {
    session_id: String,
    type_name: String,
    #[arg(long = "fields-json", default_value = "{}")]
    fields_json: String,
    #[arg(long = "attach-to", default_value = "-1", allow_hyphen_values = true)]
    attach_to: String,
}

pub fn add(rest: &[String], ctx: &Ctx) -> Result<(), CliError> {
    let args: AddArgs = leaf_args("add", rest)?;
    let attach_to = parse_int("'--attach-to'", &args.attach_to)?;
    let mut loaded = load(&args.session_id)?;
    let result = (|| {
        let fields = if args.fields_json == "{}" { None } else { Some(parse_json(&args.fields_json)?) };
        let data = add_block(&mut loaded.nif, &args.type_name, fields.as_ref(), attach_to)?;
        loaded.save()?;
        Ok(data)
    })();
    finish(result, ctx)
}

fn remove_blocks(nif: &mut NifFile, ids: &[usize]) -> Value {
    let before = nif.blocks.len();
    // FO4 clones every extra-data slot with no null check: a removed block leaves the list, not a -1 in it.
    detach_extra_data_refs(nif, &ids.iter().copied().collect());
    nif.remove_blocks(ids);
    json!({"removed": before - nif.blocks.len()})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removing_an_extra_data_block_takes_it_out_of_the_owner_list() {
        let mut nif = NifFile::new("fo4");
        let root = 0;
        let cloth = nif.add_block("BSClothExtraData", None);
        let flags = nif.add_block("BSXFlags", None);
        nif.blocks[root].set_field("Num Extra Data List", NifValue::UInt(2));
        nif.blocks[root]
            .set_field("Extra Data List", NifValue::Array(vec![NifValue::Ref(cloth as i32), NifValue::Ref(flags as i32)]));

        assert_eq!(remove_blocks(&mut nif, &[cloth]), json!({"removed": 1}));

        let root = &nif.blocks[root];
        assert!(matches!(root.get_field("Num Extra Data List"), Some(NifValue::UInt(1))));
        let Some(NifValue::Array(list)) = root.get_field("Extra Data List") else { panic!("no extra data list") };
        assert!(matches!(list.as_slice(), [NifValue::Ref(1)]), "{list:?}");
    }
}

#[derive(Parser, Debug)]
#[command(disable_help_flag = true, disable_version_flag = true, args_override_self = true)]
struct RemoveArgs {
    session_id: String,
    block_ids: String,
}

pub fn remove(rest: &[String], ctx: &Ctx) -> Result<(), CliError> {
    let args: RemoveArgs = leaf_args("remove", rest)?;
    let mut loaded = load(&args.session_id)?;
    let result = parse_ids(&args.block_ids).and_then(|ids| {
        let data = remove_blocks(&mut loaded.nif, &ids);
        loaded.save()?;
        Ok(data)
    });
    finish(result, ctx)
}

fn copy_between(source: &NifFile, ids: &[usize], target: &mut NifFile, attach_to: i64) -> Result<Value, String> {
    let order = collect_dependency_tree(source, ids);
    let id_map = copy_blocks(source, ids, target, usize::try_from(attach_to).ok());
    let ordered: Map<String, Value> =
        order.iter().filter_map(|src| id_map.get(src).map(|dst| (src.to_string(), json!(dst)))).collect();
    Ok(json!({"id_map": ordered}))
}

#[derive(Parser, Debug)]
#[command(disable_help_flag = true, disable_version_flag = true, args_override_self = true)]
struct CopyArgs {
    source_session: String,
    block_ids: String,
    target_session: String,
    #[arg(long = "attach-to", default_value = "-1", allow_hyphen_values = true)]
    attach_to: String,
}

pub fn copy(rest: &[String], ctx: &Ctx) -> Result<(), CliError> {
    let args: CopyArgs = leaf_args("copy", rest)?;
    let attach_to = parse_int("'--attach-to'", &args.attach_to)?;
    let source = load(&args.source_session)?;
    let mut target = load(&args.target_session)?;
    let result = parse_ids(&args.block_ids).and_then(|ids| {
        let data = copy_between(&source.nif, &ids, &mut target.nif, attach_to)?;
        target.save()?;
        Ok(data)
    });
    finish(result, ctx)
}

fn result_json(result: &OperationResult, with_modified: bool) -> Value {
    let mut map = Map::new();
    map.insert("success".into(), json!(result.success));
    map.insert("description".into(), json!(result.description));
    if with_modified {
        map.insert("modified_block_ids".into(), json!(result.modified_block_ids));
    }
    map.insert("warnings".into(), json!(result.warnings));
    Value::Object(map)
}

struct CollisionRequest<'a> {
    node: i64,
    shape_type: &'a str,
    source_blocks: Option<Vec<usize>>,
    layer: &'a str,
    mass: f64,
    friction: f64,
    restitution: f64,
    radius: f64,
    replace: bool,
    hull_mass: bool,
}

fn generate(nif: &mut NifFile, request: &CollisionRequest) -> Result<Value, String> {
    let profile = detect_game(i64::from(nif.header.bs_version));
    let params = CollisionParams {
        shape_type: request.shape_type.parse::<ShapeType>()?,
        source_block_ids: request.source_blocks.clone(),
        layer: request.layer,
        mass: request.mass,
        friction: request.friction,
        restitution: request.restitution,
        radius: request.radius,
        replace: request.replace,
        profile,
        hull_mass: request.hull_mass,
        ..CollisionParams::default()
    };
    let result = generate_collision(nif, index(request.node), &params);
    Ok(result_json(&result, true))
}

const SHAPE_TYPES: [&str; 11] = [
    "convex_hull", "convex_fit", "box", "sphere", "capsule", "cylinder", "list", "auto", "mesh", "compressed_mesh",
    "auto_compressed_mesh",
];

#[derive(Parser, Debug)]
#[command(disable_help_flag = true, disable_version_flag = true, args_override_self = true)]
struct CollisionArgs {
    session_id: String,
    #[arg(long = "node", default_value = "0", allow_hyphen_values = true)]
    node: String,
    #[arg(long = "shape-type", default_value = "convex_hull")]
    shape_type: String,
    #[arg(long = "source-blocks", default_value = "")]
    source_blocks: String,
    #[arg(long, default_value = "STATIC")]
    layer: String,
    #[arg(long, default_value = "0.0", allow_hyphen_values = true)]
    mass: String,
    #[arg(long, default_value = "0.5", allow_hyphen_values = true)]
    friction: String,
    #[arg(long, default_value = "0.4", allow_hyphen_values = true)]
    restitution: String,
    #[arg(long, default_value = "0.05", allow_hyphen_values = true)]
    radius: String,
    #[arg(long, overrides_with = "no_replace")]
    replace: bool,
    #[arg(long = "no-replace", overrides_with = "replace")]
    no_replace: bool,
    /// Every keyframed body's centre of mass at its hull's middle (a vehicle chassis).
    #[arg(long = "hull-mass")]
    hull_mass: bool,
}

pub fn collision(rest: &[String], ctx: &Ctx) -> Result<(), CliError> {
    let args: CollisionArgs = leaf_args("collision", rest)?;
    check_choice("'--shape-type'", &args.shape_type, &SHAPE_TYPES)?;
    let node = parse_int("'--node'", &args.node)?;
    let (mass, friction) = (parse_float("'--mass'", &args.mass)?, parse_float("'--friction'", &args.friction)?);
    let (restitution, radius) = (parse_float("'--restitution'", &args.restitution)?, parse_float("'--radius'", &args.radius)?);
    let mut loaded = load(&args.session_id)?;
    let result = (|| {
        let source_blocks = if args.source_blocks.is_empty() { None } else { Some(parse_ids(&args.source_blocks)?) };
        let request = CollisionRequest {
            node,
            shape_type: &args.shape_type,
            source_blocks,
            layer: &args.layer,
            mass,
            friction,
            restitution,
            radius,
            replace: !args.no_replace,
            hull_mass: args.hull_mass,
        };
        let data = generate(&mut loaded.nif, &request)?;
        loaded.save()?;
        Ok(data)
    })();
    finish(result, ctx)
}

#[derive(Parser, Debug)]
#[command(disable_help_flag = true, disable_version_flag = true, args_override_self = true)]
struct RmCollisionArgs {
    session_id: String,
    #[arg(long = "node", default_value = "0", allow_hyphen_values = true)]
    node: String,
}

pub fn rm_collision(rest: &[String], ctx: &Ctx) -> Result<(), CliError> {
    let args: RmCollisionArgs = leaf_args("rm-collision", rest)?;
    let node = parse_int("'--node'", &args.node)?;
    let mut loaded = load(&args.session_id)?;
    let result = (|| {
        let outcome = remove_collision(&mut loaded.nif, index(node));
        loaded.save()?;
        Ok(result_json(&outcome, false))
    })();
    finish(result, ctx)
}

const METHODS: [&str; 3] = ["barycentric", "proximity", "hybrid"];

#[derive(Parser, Debug)]
#[command(disable_help_flag = true, disable_version_flag = true, args_override_self = true)]
struct AutoSkinArgs {
    session_id: String,
    #[arg(long = "shape", default_value = "0", allow_hyphen_values = true)]
    shape: String,
    #[arg(long = "reference", default_value = "")]
    reference: String,
    #[arg(long, default_value = "hybrid")]
    method: String,
    #[arg(long, default_value = "fo4")]
    game: String,
    #[arg(long, default_value = "female")]
    gender: String,
}

pub fn auto_skin(rest: &[String], ctx: &Ctx) -> Result<(), CliError> {
    let args: AutoSkinArgs = leaf_args("auto-skin", rest)?;
    check_choice("'--method'", &args.method, &METHODS)?;
    check_choice("'--gender'", &args.gender, &["male", "female"])?;
    let shape = parse_int("'--shape'", &args.shape)?;
    let mut loaded = load(&args.session_id)?;
    let result = skinning::auto_skin(&mut loaded.nif, shape, &args.reference, &args.method, &args.game, &args.gender)
        .and_then(|data| loaded.save().map(|()| data));
    finish(result, ctx)
}

#[derive(Parser, Debug)]
#[command(disable_help_flag = true, disable_version_flag = true, args_override_self = true)]
struct TransferArgs {
    source_session: String,
    source_shape_id: String,
    target_session: String,
    target_shape_id: String,
    #[arg(long, default_value = "hybrid")]
    method: String,
    #[arg(long = "radius", default_value = "10.0", allow_hyphen_values = true)]
    radius: String,
}

pub fn transfer(rest: &[String], ctx: &Ctx) -> Result<(), CliError> {
    let args: TransferArgs = leaf_args("transfer", rest)?;
    check_choice("'--method'", &args.method, &METHODS)?;
    let source_shape = parse_int("'SOURCE_SHAPE_ID'", &args.source_shape_id)?;
    let target_shape = parse_int("'TARGET_SHAPE_ID'", &args.target_shape_id)?;
    let radius = parse_float("'--radius'", &args.radius)?;
    let source = load(&args.source_session)?;
    let mut target = load(&args.target_session)?;
    let result = skinning::transfer(&source.nif, source_shape, &mut target.nif, target_shape, &args.method, radius)
        .and_then(|data| target.save().map(|()| data));
    finish(result, ctx)
}

#[derive(Parser, Debug)]
#[command(disable_help_flag = true, disable_version_flag = true, args_override_self = true)]
struct PartitionsArgs {
    session_id: String,
    #[arg(long = "shape", default_value = "0", allow_hyphen_values = true)]
    shape: String,
    #[arg(long = "reference", default_value = "")]
    reference: String,
    #[arg(long, default_value = "from_bones")]
    method: String,
}

pub fn partitions(rest: &[String], ctx: &Ctx) -> Result<(), CliError> {
    let args: PartitionsArgs = leaf_args("partitions", rest)?;
    check_choice("'--method'", &args.method, &["from_bones", "from_reference"])?;
    let shape = parse_int("'--shape'", &args.shape)?;
    let loaded = load(&args.session_id)?;
    finish(skinning::partitions(&loaded.nif, shape, &args.reference, &args.method), ctx)
}

#[derive(Parser, Debug)]
#[command(disable_help_flag = true, disable_version_flag = true, args_override_self = true)]
struct NormalizeArgs {
    session_id: String,
    #[arg(long = "shape", default_value = "0", allow_hyphen_values = true)]
    shape: String,
    #[arg(long = "max-bones", default_value = "4", allow_hyphen_values = true)]
    max_bones: String,
}

pub fn normalize(rest: &[String], ctx: &Ctx) -> Result<(), CliError> {
    let args: NormalizeArgs = leaf_args("normalize", rest)?;
    let shape = parse_int("'--shape'", &args.shape)?;
    let max_bones = parse_int("'--max-bones'", &args.max_bones)?;
    let mut loaded = load(&args.session_id)?;
    let result = skinning::normalize(&mut loaded.nif, shape, usize::try_from(max_bones).unwrap_or(0))
        .and_then(|data| loaded.save().map(|()| data));
    finish(result, ctx)
}

#[derive(Parser, Debug)]
#[command(disable_help_flag = true, disable_version_flag = true, args_override_self = true)]
struct BatchArgs {
    commands_json: Option<String>,
    #[arg(long = "file")]
    commands_file: Option<String>,
}

struct Batch {
    sessions: Vec<(String, Loaded)>,
}

impl Batch {
    fn slot(&mut self, session_id: &str) -> Result<usize, String> {
        if let Some(position) = self.sessions.iter().position(|(id, _)| id == session_id) {
            return Ok(position);
        }
        self.sessions.push((session_id.to_string(), load_for_batch(session_id)?));
        Ok(self.sessions.len() - 1)
    }
}

fn key_error(key: &str) -> String {
    format!("'{key}'")
}

fn required<'a>(args: &'a Value, key: &str) -> Result<&'a Value, String> {
    args.get(key).ok_or_else(|| key_error(key))
}

fn required_str<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
    required(args, key)?.as_str().ok_or_else(|| format!("{key} must be a string"))
}

fn required_i64(args: &Value, key: &str) -> Result<i64, String> {
    required(args, key)?.as_i64().ok_or_else(|| format!("{key} must be an integer"))
}

fn optional_i64(args: &Value, key: &str, default: i64) -> i64 {
    args.get(key).and_then(Value::as_i64).unwrap_or(default)
}

fn optional_f64(args: &Value, key: &str, default: f64) -> f64 {
    args.get(key).and_then(Value::as_f64).unwrap_or(default)
}

fn optional_str<'a>(args: &'a Value, key: &str, default: &'a str) -> &'a str {
    args.get(key).and_then(Value::as_str).unwrap_or(default)
}

fn id_list(args: &Value, key: &str) -> Result<Vec<usize>, String> {
    required(args, key)?
        .as_array()
        .ok_or_else(|| format!("{key} must be a list"))?
        .iter()
        .map(|v| v.as_i64().map(index).ok_or_else(|| format!("{key} must contain integers")))
        .collect()
}

/// `fn(nif, **args)` style calls reject unknown keywords like Python.
fn check_keywords(function: &str, args: &Value, allowed: &[&str]) -> Result<(), String> {
    let Some(map) = args.as_object() else { return Ok(()) };
    match map.keys().find(|k| *k != "session_id" && !allowed.contains(&k.as_str())) {
        Some(extra) => Err(format!("{function}() got an unexpected keyword argument '{extra}'")),
        None => Ok(()),
    }
}

fn run_batch_tool(batch: &mut Batch, tool: &str, args: &Value) -> Result<Value, String> {
    match tool {
        "inspect" => {
            let block_id = optional_i64(args, "block_id", -1);
            if let Some(path) = args.get("path").and_then(Value::as_str).filter(|p| !p.is_empty()) {
                let nif = NifFile::load(normpath_abs(path)).map_err(|e| e.to_string())?;
                Ok(inspect_nif(&nif, block_id))
            } else if let Some(id) = args.get("session_id").and_then(Value::as_str).filter(|p| !p.is_empty()) {
                let slot = batch.slot(id)?;
                Ok(inspect_nif(&batch.sessions[slot].1.nif, block_id))
            } else {
                Ok(json!({"error": "Provide path or session_id"}))
            }
        }
        "modify" => {
            let slot = batch.slot(required_str(args, "session_id")?)?;
            let block_id = required_i64(args, "block_id")?;
            let fields = args.get("fields").cloned().unwrap_or_else(|| json!({}));
            modify_block(&mut batch.sessions[slot].1.nif, block_id, &fields)
        }
        "save" => {
            let session_id = required_str(args, "session_id")?;
            let slot = batch.slot(session_id)?;
            let explicit = args.get("path").and_then(Value::as_str).filter(|p| !p.is_empty());
            let original = SessionStore::default().load(session_id).map(|(_, original)| original).unwrap_or_default();
            let Some(path) = explicit.map(str::to_string).or_else(|| Some(original).filter(|p| !p.is_empty())) else {
                return Ok(json!({"error": "Provide path for a session without an original path"}));
            };
            let path = normpath_abs(&path);
            if let Some(parent) = std::path::Path::new(&path).parent() {
                std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            batch.sessions[slot].1.nif.save(Some(PathBuf::from(&path))).map_err(|e| e.to_string())?;
            Ok(json!({"saved": path}))
        }
        "copy_blocks" => {
            let source = batch.slot(required_str(args, "source_session")?)?;
            let target = batch.slot(required_str(args, "target_session")?)?;
            let ids = id_list(args, "block_ids")?;
            let attach = optional_i64(args, "attach_to", -1);
            if source == target {
                let snapshot = batch.sessions[source].1.nif.clone();
                copy_between(&snapshot, &ids, &mut batch.sessions[target].1.nif, attach)
            } else {
                let (source_nif, mut target_loaded) = take_pair(batch, source, target);
                let outcome = copy_between(&source_nif.nif, &ids, &mut target_loaded.nif, attach);
                restore_pair(batch, source, source_nif, target, target_loaded);
                outcome
            }
        }
        "add_block" => {
            let slot = batch.slot(required_str(args, "session_id")?)?;
            let type_name = required_str(args, "type_name")?.to_string();
            let fields = args.get("fields").filter(|v| !v.is_null());
            add_block(&mut batch.sessions[slot].1.nif, &type_name, fields, optional_i64(args, "attach_to", -1))
        }
        "remove_blocks" => {
            let slot = batch.slot(required_str(args, "session_id")?)?;
            let ids = id_list(args, "block_ids")?;
            Ok(remove_blocks(&mut batch.sessions[slot].1.nif, &ids))
        }
        "generate_collision" => {
            let slot = batch.slot(required_str(args, "session_id")?)?;
            let source_blocks = match args.get("source_block_ids").filter(|v| !v.is_null()) {
                Some(_) => Some(id_list(args, "source_block_ids")?),
                None => None,
            };
            let request = CollisionRequest {
                node: optional_i64(args, "node_block_id", 0),
                shape_type: optional_str(args, "shape_type", "convex_hull"),
                source_blocks,
                layer: optional_str(args, "layer", "STATIC"),
                mass: optional_f64(args, "mass", 0.0),
                friction: optional_f64(args, "friction", 0.5),
                restitution: optional_f64(args, "restitution", 0.4),
                radius: optional_f64(args, "radius", 0.05),
                replace: args.get("replace").and_then(Value::as_bool).unwrap_or(true),
                hull_mass: args.get("hull_mass").and_then(Value::as_bool).unwrap_or(false),
            };
            generate(&mut batch.sessions[slot].1.nif, &request)
        }
        "remove_collision" => {
            let slot = batch.slot(required_str(args, "session_id")?)?;
            let node = optional_i64(args, "node_block_id", 0);
            Ok(result_json(&remove_collision(&mut batch.sessions[slot].1.nif, index(node)), false))
        }
        "auto_skin" => {
            check_keywords("auto_skin", args, &["shape_id", "reference_path", "method", "game", "gender"])?;
            let slot = batch.slot(required_str(args, "session_id")?)?;
            skinning::auto_skin(
                &mut batch.sessions[slot].1.nif,
                optional_i64(args, "shape_id", 0),
                optional_str(args, "reference_path", ""),
                optional_str(args, "method", "hybrid"),
                optional_str(args, "game", "fo4"),
                optional_str(args, "gender", "female"),
            )
        }
        "transfer_weights" => {
            let source = batch.slot(required_str(args, "source_session")?)?;
            let target = batch.slot(required_str(args, "target_session")?)?;
            let (source_shape, target_shape) = (required_i64(args, "source_shape_id")?, required_i64(args, "target_shape_id")?);
            let (method, radius) = (optional_str(args, "method", "hybrid"), optional_f64(args, "search_radius", 10.0));
            if source == target {
                let snapshot = batch.sessions[source].1.nif.clone();
                skinning::transfer(&snapshot, source_shape, &mut batch.sessions[target].1.nif, target_shape, method, radius)
            } else {
                let (source_nif, mut target_loaded) = take_pair(batch, source, target);
                let outcome = skinning::transfer(&source_nif.nif, source_shape, &mut target_loaded.nif, target_shape, method, radius);
                restore_pair(batch, source, source_nif, target, target_loaded);
                outcome
            }
        }
        "generate_partitions" => {
            check_keywords("generate_partitions", args, &["shape_id", "reference_path", "method"])?;
            let slot = batch.slot(required_str(args, "session_id")?)?;
            skinning::partitions(
                &batch.sessions[slot].1.nif,
                optional_i64(args, "shape_id", 0),
                optional_str(args, "reference_path", ""),
                optional_str(args, "method", "from_bones"),
            )
        }
        "validate_weights" => {
            check_keywords("validate_weights", args, &["shape_id"])?;
            let slot = batch.slot(required_str(args, "session_id")?)?;
            skinning::validate_weights(&batch.sessions[slot].1.nif, optional_i64(args, "shape_id", 0))
        }
        "normalize_weights" => {
            check_keywords("normalize_weights", args, &["shape_id", "max_bones"])?;
            let slot = batch.slot(required_str(args, "session_id")?)?;
            let max_bones = usize::try_from(optional_i64(args, "max_bones", 4)).unwrap_or(0);
            skinning::normalize(&mut batch.sessions[slot].1.nif, optional_i64(args, "shape_id", 0), max_bones)
        }
        other => Err(format!("Unknown tool '{other}'")),
    }
}

const BATCH_TOOLS: [&str; 13] = [
    "add_block", "auto_skin", "copy_blocks", "generate_collision", "generate_partitions", "inspect", "modify",
    "normalize_weights", "remove_blocks", "remove_collision", "save", "transfer_weights", "validate_weights",
];

fn take_pair(batch: &mut Batch, source: usize, target: usize) -> (Loaded, Loaded) {
    let placeholder = || Loaded { nif: NifFile::new("FO4"), state: PathBuf::new() };
    let src = std::mem::replace(&mut batch.sessions[source].1, placeholder());
    let tgt = std::mem::replace(&mut batch.sessions[target].1, placeholder());
    (src, tgt)
}

fn restore_pair(batch: &mut Batch, source: usize, src: Loaded, target: usize, tgt: Loaded) {
    batch.sessions[source].1 = src;
    batch.sessions[target].1 = tgt;
}

pub fn batch(rest: &[String], ctx: &Ctx) -> Result<(), CliError> {
    let args: BatchArgs = leaf_args("batch", rest)?;
    if args.commands_json.is_some() == args.commands_file.is_some() {
        return fail("Provide exactly one of COMMANDS_JSON or --file", ctx);
    }
    let text = match (&args.commands_json, &args.commands_file) {
        (Some(text), _) => text.clone(),
        (None, Some(file)) => {
            if !std::path::Path::new(file).is_file() {
                return Err(CliError::usage(format!("Invalid value for '--file': File '{file}' does not exist.")));
            }
            match std::fs::read_to_string(file) {
                Ok(text) => text,
                Err(error) => return fail(format!("Could not read commands file: {error}"), ctx),
            }
        }
        (None, None) => unreachable!("exactly one input was checked above"),
    };
    let commands = match parse_json(&text) {
        Ok(commands) => commands,
        Err(error) => return fail(error, ctx),
    };
    let Some(commands) = commands.as_array() else {
        return fail(format!("'{}' object is not iterable", py_type_name(&commands)), ctx);
    };
    let mut state = Batch { sessions: vec![] };
    let mut results = vec![];
    for command in commands {
        let tool = command.get("tool").and_then(Value::as_str).unwrap_or("");
        let command_args = command.get("args").cloned().unwrap_or_else(|| json!({}));
        let result = if BATCH_TOOLS.contains(&tool) {
            run_batch_tool(&mut state, tool, &command_args).unwrap_or_else(|error| json!({"error": error}))
        } else {
            json!({"error": format!("Unknown tool '{tool}'. Valid: {}", BATCH_TOOLS.join(", "))})
        };
        results.push(json!({"tool": tool, "args": command_args, "result": result}));
    }
    for (_, loaded) in &mut state.sessions {
        if let Err(error) = loaded.save() {
            return Err(CliError::failed(error));
        }
    }
    emit(Value::Array(results), ctx)
}

#[derive(Parser, Debug)]
#[command(disable_help_flag = true, disable_version_flag = true, args_override_self = true)]
struct FirstPersonArmsArgs {
    #[arg(long)]
    data: String,
    #[arg(long)]
    out: String,
}

/// Fallout 4's own first-person arms (`mk_build::hooks_native::write_fo4_first_person_arms`, which Fusion Framework's
/// pack also runs): sources from `--data`, models to `--out/Meshes/FusionFramework/1stPerson`.
pub fn first_person_arms(rest: &[String], ctx: &Ctx) -> Result<(), CliError> {
    let args: FirstPersonArmsArgs = leaf_args("first-person-arms", rest)?;
    let out = PathBuf::from(normpath_abs(&args.out));
    let result = mk_build::hooks_native::write_fo4_first_person_arms(std::path::Path::new(&args.data), &out).map(|written| {
        let written: Vec<Value> = written
            .iter()
            .map(|(path, shapes)| json!({
                "path": path.display().to_string(),
                "shapes": shapes.iter().map(|s| json!({"name": s.name, "vertices": s.vertices, "triangles": s.triangles, "bones": s.bones})).collect::<Vec<_>>(),
            }))
            .collect();
        json!({"written": written})
    });
    finish(result, ctx)
}

#[derive(Parser, Debug)]
#[command(disable_help_flag = true, disable_version_flag = true, args_override_self = true)]
struct VehicleCutArgs {
    #[arg(long)]
    spec: String,
    #[arg(long)]
    data: String,
    #[arg(long)]
    output: String,
    #[arg(long)]
    wreck: Option<String>,
}

/// The vehicle cut (`nif_core::vehicle_cut`): the spec's source and extra NIFs come
/// from `--data`, the drivable model goes to `--output` and, with `--wreck`, the spec's wreck there.
pub fn vehicle_cut(rest: &[String], ctx: &Ctx) -> Result<(), CliError> {
    use nif_core_native::vehicle_cut::{Spec, cut, wreck};
    let args: VehicleCutArgs = leaf_args("vehicle-cut", rest)?;
    let result = (|| {
        let spec = Spec::parse(&std::fs::read_to_string(&args.spec).map_err(|e| format!("{}: {e}", args.spec))?)?;
        // Data-relative, as the regen reads them: a leading `/` or `data/` names the same file.
        let read = |relative: &str| {
            let trimmed = relative.trim().replace('\\', "/");
            let trimmed = trimmed.trim_start_matches('/');
            let trimmed = if trimmed.len() >= 5 && trimmed[..5].eq_ignore_ascii_case("data/") { &trimmed[5..] } else { trimmed };
            std::fs::read(std::path::Path::new(&args.data).join(trimmed)).map_err(|e| format!("{relative}: {e}"))
        };
        let source = read(&spec.source)?;
        let extras = spec.extra.iter().map(|extra| read(extra.source())).collect::<Result<Vec<_>, _>>()?;
        let made = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| cut(&source, &extras, &spec)))
            .map_err(|_| "the cut panicked".to_string())??;
        let write = |path: &str, bytes: &[u8]| {
            let path = normpath_abs(path);
            if let Some(parent) = std::path::Path::new(&path).parent() {
                std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            std::fs::write(&path, bytes).map_err(|e| format!("{path}: {e}"))?;
            Ok::<_, String>(path)
        };
        let output = write(&args.output, &made.bytes)?;
        let wrecked = match (&args.wreck, &spec.wreck) {
            (Some(path), Some(plan)) => {
                let hulk = plan.source.as_deref().map(read).transpose()?;
                Some(write(path, &wreck(&made.bytes, hulk.as_deref(), &spec)?)?)
            }
            (Some(_), None) => return Err("the spec has no `wreck`".to_string()),
            (None, _) => None,
        };
        let parts: Vec<Value> = made.parts.iter().map(|(name, triangles)| json!({"part": name, "triangles": triangles})).collect();
        Ok(json!({"output": output, "wreck": wrecked, "parts": parts}))
    })();
    finish(result, ctx)
}

#[derive(Parser, Debug)]
#[command(disable_help_flag = true, disable_version_flag = true, args_override_self = true)]
struct VehicleSurfacesArgs {
    #[arg(long)]
    spec: String,
    #[arg(long)]
    path: String,
    #[arg(long)]
    output: String,
}

/// A vehicle-cut spec's `surfaces` and `covers`, on a drivable model already built.
pub fn vehicle_surfaces(rest: &[String], ctx: &Ctx) -> Result<(), CliError> {
    use nif_core_native::vehicle_cut::{Surfaces, add_surfaces};
    let args: VehicleSurfacesArgs = leaf_args("vehicle-surfaces", rest)?;
    let result = (|| {
        let text = std::fs::read_to_string(&args.spec).map_err(|e| format!("{}: {e}", args.spec))?;
        let spec: Surfaces = serde_json::from_str(&text).map_err(|e| format!("{}: {e}", args.spec))?;
        let made = add_surfaces(&std::fs::read(&args.path).map_err(|e| format!("{}: {e}", args.path))?, &spec)?;
        let output = normpath_abs(&args.output);
        std::fs::write(&output, &made.bytes).map_err(|e| format!("{output}: {e}"))?;
        let parts: Vec<Value> = made.parts.iter().map(|(name, triangles)| json!({"part": name, "triangles": triangles})).collect();
        Ok(json!({"output": output, "parts": parts}))
    })();
    finish(result, ctx)
}
