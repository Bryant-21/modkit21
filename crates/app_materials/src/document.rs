use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use materials_native::base::BaseHeader;
use materials_native::bgem::{self, BGEM_SIGNATURE, BgemData};
use materials_native::bgsm::{self, BGSM_SIGNATURE, BgsmData};
use serde_json::{Map, Value};

use crate::registry;

pub const MAX_UNDO: usize = 100;
pub const MAX_RECENT: usize = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileType {
    Bgsm,
    Bgem,
}

impl FileType {
    pub fn as_str(self) -> &'static str {
        match self {
            FileType::Bgsm => "bgsm",
            FileType::Bgem => "bgem",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "bgsm" => Some(FileType::Bgsm),
            "bgem" => Some(FileType::Bgem),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct UndoEntry {
    pub attr: String,
    pub old_value: Value,
    pub new_value: Value,
}

pub struct MaterialDocument {
    pub file_path: Option<String>,
    pub file_type: FileType,
    pub version: i32,
    pub fields: Map<String, Value>,
    pub dirty: bool,
    pub undo_stack: Vec<UndoEntry>,
    pub redo_stack: Vec<UndoEntry>,
    pub recent_files: Vec<String>,
}

impl Default for MaterialDocument {
    fn default() -> Self {
        Self {
            file_path: None,
            file_type: FileType::Bgsm,
            version: 2,
            fields: registry::defaults(),
            dirty: false,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            recent_files: Vec::new(),
        }
    }
}

fn object(value: Value) -> Map<String, Value> {
    match value {
        Value::Object(map) => map,
        _ => Map::new(),
    }
}

/// `_flatten`: defaults, overlaid with every non-null header field (but `signature`), then every body field.
pub fn flatten(data: Value) -> Map<String, Value> {
    let mut result = registry::defaults();
    let mut body = object(data);
    let header = object(body.remove("header").unwrap_or_default());
    for (key, value) in header.into_iter().chain(body) {
        if key != "signature" && !value.is_null() {
            result.insert(key, value);
        }
    }
    result
}

/// `_unflatten_*`: each struct field from the dict, else the registry default, else the Rust default.
fn unflatten(
    fields: &Map<String, Value>,
    version: i32,
    signature: u32,
    body_default: Value,
) -> anyhow::Result<Value> {
    let defaults = registry::defaults();
    let pick = |target: &mut Map<String, Value>| {
        for (key, value) in target.iter_mut() {
            if let Some(v) = fields.get(key).or_else(|| defaults.get(key)) {
                *value = v.clone();
            }
        }
    };
    let mut header = object(serde_json::to_value(BaseHeader::default())?);
    pick(&mut header);
    header.insert("signature".into(), signature.into());
    header.insert("version".into(), version.into());
    let mut body = object(body_default);
    body.remove("header");
    pick(&mut body);
    body.insert("header".into(), Value::Object(header));
    Ok(Value::Object(body))
}

pub fn detect_file_type(bytes: &[u8]) -> anyhow::Result<FileType> {
    let sig = u32::from_le_bytes(
        bytes
            .get(..4)
            .context("file too short")?
            .try_into()
            .expect("4 bytes"),
    );
    match sig {
        BGSM_SIGNATURE => Ok(FileType::Bgsm),
        BGEM_SIGNATURE => Ok(FileType::Bgem),
        _ => bail!("Unknown material signature: 0x{sig:08X}"),
    }
}

impl MaterialDocument {
    pub fn new_material(&mut self, file_type: FileType, version: Option<i32>) {
        self.version = version.unwrap_or(self.version);
        self.file_path = None;
        self.file_type = file_type;
        self.fields = registry::defaults();
        self.dirty = false;
        self.undo_stack.clear();
        self.redo_stack.clear();
        log::info!(
            "New {} material (v{})",
            file_type.as_str().to_uppercase(),
            self.version
        );
    }

    pub fn open_file(&mut self, path: &str) -> anyhow::Result<()> {
        let bytes = std::fs::read(path)?;
        let file_type = detect_file_type(&bytes)?;
        let (version, value) = match file_type {
            FileType::Bgsm => {
                let data = bgsm::parse(&bytes)?;
                (data.header.version, serde_json::to_value(data)?)
            }
            FileType::Bgem => {
                let data = bgem::parse(&bytes)?;
                (data.header.version, serde_json::to_value(data)?)
            }
        };
        self.file_type = file_type;
        self.version = version as i32;
        self.fields = flatten(value);
        self.file_path = Some(path.to_owned());
        self.dirty = false;
        self.undo_stack.clear();
        self.redo_stack.clear();
        self.add_recent(path);
        log::info!(
            "Opened {} (v{}): {path}",
            file_type.as_str().to_uppercase(),
            self.version
        );
        Ok(())
    }

    pub fn to_bytes(&self) -> anyhow::Result<Vec<u8>> {
        Ok(match self.file_type {
            FileType::Bgsm => {
                let value = unflatten(
                    &self.fields,
                    self.version,
                    BGSM_SIGNATURE,
                    serde_json::to_value(BgsmData::default())?,
                )?;
                bgsm::write(&serde_json::from_value::<BgsmData>(value)?)
            }
            FileType::Bgem => {
                let value = unflatten(
                    &self.fields,
                    self.version,
                    BGEM_SIGNATURE,
                    serde_json::to_value(BgemData::default())?,
                )?;
                bgem::write(&serde_json::from_value::<BgemData>(value)?)
            }
        })
    }

    pub fn save_file(&mut self, path: &str) -> anyhow::Result<()> {
        std::fs::write(path, self.to_bytes()?)?;
        self.file_path = Some(path.to_owned());
        self.dirty = false;
        self.add_recent(path);
        log::info!("Saved {}: {path}", self.file_type.as_str().to_uppercase());
        Ok(())
    }

    /// Merges known keys from a JSON object; `version` and `file_type` switch the document.
    pub fn import_json(&mut self, path: &Path) -> anyhow::Result<()> {
        let obj: Map<String, Value> = serde_json::from_str(&std::fs::read_to_string(path)?)?;
        for (key, value) in &obj {
            if self.fields.contains_key(key) {
                self.fields.insert(key.clone(), value.clone());
            }
        }
        if let Some(v) = obj.get("version").and_then(Value::as_i64) {
            self.version = v as i32;
        }
        if let Some(t) = obj
            .get("file_type")
            .and_then(Value::as_str)
            .and_then(FileType::parse)
        {
            self.file_type = t;
        }
        self.dirty = true;
        log::info!("Imported JSON: {}", path.display());
        Ok(())
    }

    /// `json.dump(obj, indent=2, ensure_ascii=False)` of the fields plus `version` and `file_type`.
    pub fn export_json_text(&self) -> String {
        let mut obj = self.fields.clone();
        obj.insert("version".into(), self.version.into());
        obj.insert("file_type".into(), self.file_type.as_str().into());
        mk_core::py_json::dumps_indent2_unicode(&Value::Object(obj))
    }

    pub fn export_json(&self, path: &Path) -> anyhow::Result<()> {
        std::fs::write(path, self.export_json_text())?;
        log::info!("Exported JSON: {}", path.display());
        Ok(())
    }

    pub fn set_field(&mut self, attr: &str, value: Value, track_undo: bool) {
        let old = self.fields.get(attr).cloned().unwrap_or(Value::Null);
        if old == value {
            return;
        }
        if track_undo {
            self.undo_stack.push(UndoEntry {
                attr: attr.into(),
                old_value: old,
                new_value: value.clone(),
            });
            if self.undo_stack.len() > MAX_UNDO {
                self.undo_stack.remove(0);
            }
            self.redo_stack.clear();
        }
        self.fields.insert(attr.into(), value);
        self.dirty = true;
    }

    pub fn undo(&mut self) {
        let Some(entry) = self.undo_stack.pop() else {
            return;
        };
        self.fields
            .insert(entry.attr.clone(), entry.old_value.clone());
        self.redo_stack.push(entry);
        self.dirty = true;
    }

    pub fn redo(&mut self) {
        let Some(entry) = self.redo_stack.pop() else {
            return;
        };
        self.fields
            .insert(entry.attr.clone(), entry.new_value.clone());
        self.undo_stack.push(entry);
        self.dirty = true;
    }

    pub fn add_recent(&mut self, path: &str) {
        let path = std::fs::canonicalize(path)
            .map(strip_verbatim)
            .unwrap_or_else(|_| PathBuf::from(path))
            .to_string_lossy()
            .into_owned();
        self.recent_files.retain(|p| *p != path);
        self.recent_files.insert(0, path);
        self.recent_files.truncate(MAX_RECENT);
    }
}

/// `Path.resolve()` has no `\\?\` prefix; `canonicalize` adds one on Windows.
fn strip_verbatim(path: PathBuf) -> PathBuf {
    match path.to_str().and_then(|s| s.strip_prefix(r"\\?\")) {
        Some(stripped) => PathBuf::from(stripped),
        None => path,
    }
}
