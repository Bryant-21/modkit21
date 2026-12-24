use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use esp::export::TextFormat;
use esp::import::text_to_value;
use esp::plugin_api::{LoadOptions, Plugin};
use serde_json::{Value, json};

use crate::export::furn_yaml;
use crate::project::Project;

pub const NEW_FURN: u32 = 0x800;
const LIGHT_LAST: u32 = 0xFFF;
const TES4_LIGHT_FLAG: u32 = 0x200;
/// What updating a FURN replaces; the rest of the record stays as it is.
const UPDATED: [&str; 3] = ["ObjectBounds", "FULL", "MODL"];
const OFFSETS: [&str; 3] = ["MarkerParametersOffsetX", "MarkerParametersOffsetY", "MarkerParametersOffsetZ"];

#[derive(Debug, Clone, PartialEq)]
pub struct PluginFurn {
    /// The plugin's own object id (no master byte).
    pub object_id: u32,
    pub eid: String,
    pub model: String,
    pub name: String,
}

#[derive(Debug, Clone)]
pub struct PluginTarget {
    pub path: PathBuf,
    pub light: bool,
    pub furns: Vec<PluginFurn>,
    /// The FURN to update; none = add a new one.
    pub update: Option<u32>,
}

impl PluginTarget {
    pub fn open(path: &Path) -> anyhow::Result<Self> {
        let plugin = load(path)?;
        let header = plugin.header()?;
        let own = header.masters.len() as u32;
        let mut furns = Vec::new();
        for record in plugin.records()?.into_iter().filter(|r| r.signature == "FURN" && r.form_id >> 24 == own) {
            let fields = plugin.read_authoring_record(record.form_id, false)?.map(|r| r["fields"].clone()).unwrap_or_default();
            let text = |name: &str| field(&fields, name).and_then(Value::as_str).unwrap_or_default().to_owned();
            furns.push(PluginFurn {
                object_id: record.form_id & 0xFF_FFFF,
                eid: record.editor_id.unwrap_or_default(),
                model: text("MODL"),
                name: text("FULL"),
            });
        }
        furns.sort_by_key(|f| f.object_id);
        let light = header.flags & TES4_LIGHT_FLAG != 0 || path.extension().is_some_and(|e| e.eq_ignore_ascii_case("esl"));
        Ok(Self { path: path.to_owned(), light, furns, update: None })
    }

    pub fn name(&self) -> String {
        file_name(&self.path)
    }

    /// The FURN to prefill from: one with a Vehicle Maker model, else the first.
    pub fn vehicle(&self) -> Option<&PluginFurn> {
        let ours = |f: &&PluginFurn| f.model.to_ascii_lowercase().starts_with("vehiclemaker\\");
        self.furns.iter().find(ours).or(self.furns.first())
    }

    pub fn model_path(&self, furn: &PluginFurn) -> Option<PathBuf> {
        let path = self.path.parent()?.join("Meshes").join(&furn.model);
        (!furn.model.is_empty() && path.is_file()).then_some(path)
    }
}

/// The catalog's key for a FURN: `<plugin file>|<6-hex object id>`, as B21_Vehicles looks it up.
pub fn furn_key(plugin: &str, object_id: u32) -> String {
    format!("{plugin}|{object_id:06X}")
}

pub fn rekey_catalog(doc: &mut Value, key: &str) {
    if let Some(vehicles) = doc["vehicles"].as_object_mut() {
        let entries: Vec<Value> = std::mem::take(vehicles).into_values().collect();
        for entry in entries {
            vehicles.insert(key.to_owned(), entry);
        }
    }
}

pub fn file_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Writes the vehicle's FURN into the target plugin in place, keeping `<plugin>.bak`, and returns its object id.
pub fn save_furn(target: &PluginTarget, project: &Project, bounds: ([f64; 3], [f64; 3])) -> anyhow::Result<u32> {
    let path = &target.path;
    let plugin = load(path)?;
    if plugin.is_localized()? {
        bail!("{} is localized; the Vehicle Maker writes plain names only", target.name());
    }
    if !plugin.masters()?.iter().any(|m| m.eq_ignore_ascii_case("Fallout4.esm")) {
        plugin.add_master("Fallout4.esm", 0)?;
    }
    let header = plugin.header()?;
    let own = header.masters.len() as u32;
    let own_ids: Vec<u32> = plugin.records()?.iter().filter(|r| r.form_id >> 24 == own).map(|r| r.form_id & 0xFF_FFFF).collect();
    let object_id = match target.update {
        Some(id) => id,
        None => {
            let mut next = own_ids.iter().map(|id| id + 1).max().unwrap_or(0).max(NEW_FURN);
            if !target.light {
                next = next.max(header.next_object_id);
            } else if next > LIGHT_LAST {
                bail!("{} is a light plugin and its ids (000800-000FFF) are all used", target.name());
            }
            next
        }
    };
    let mut record = text_to_value(&furn_yaml(project, bounds, object_id), TextFormat::Yaml)?;
    if target.update.is_some() {
        let raw = own << 24 | object_id;
        let mut old = plugin.read_authoring_record(raw, true)?.with_context(|| format!("{} has no FURN {object_id:06X}", target.name()))?;
        merge_update(&mut old["fields"], &record["fields"]);
        record = old;
    }
    record["signature"] = json!("FURN");
    plugin.upsert_authoring_record(&record)?;
    if object_id >= header.next_object_id {
        plugin.set_header_field("next_object_id", &json!(object_id + 1))?;
    }
    let bytes = plugin.to_bytes()?;
    drop(plugin);
    let mut bak = path.clone().into_os_string();
    bak.push(".bak");
    fs::copy(path, &bak).with_context(|| format!("backing up {}", path.display()))?;
    fs::write(path, bytes).with_context(|| format!("writing {}", path.display()))?;
    let reread = load(path)?;
    let back = reread.read_authoring_record(own << 24 | object_id, false)?;
    if back.is_none_or(|r| r["eid"].as_str().is_none()) {
        bail!("{} was written but its FURN {object_id:06X} did not read back; the original is {}", target.name(), PathBuf::from(bak).display());
    }
    Ok(object_id)
}

fn load(path: &Path) -> anyhow::Result<Plugin> {
    Plugin::load(path, &LoadOptions { game: Some("fo4".into()), ..Default::default() }).with_context(|| format!("reading {}", path.display()))
}

fn field<'a>(fields: &'a Value, name: &str) -> Option<&'a Value> {
    fields.as_array()?.iter().find_map(|f| f.get(name))
}

/// `old` takes `new`'s bounds, name and model and the first marker's offset.
fn merge_update(old: &mut Value, new: &Value) {
    let Some(list) = old.as_array_mut() else { return };
    for name in UPDATED.into_iter().chain(["MarkerParameters"]) {
        let Some(value) = field(new, name) else { continue };
        let Some(at) = list.iter().position(|f| f.get(name).is_some()) else {
            list.push(json!({name: value}));
            continue;
        };
        if name != "MarkerParameters" {
            list[at][name] = value.clone();
        } else if let (Some(marker), Some(from)) = (list[at][name].get_mut(0), value.get(0)) {
            for offset in OFFSETS {
                marker[offset] = from[offset].clone();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::export::write_plugin;

    const BOUNDS: ([f64; 3], [f64; 3]) = ([-80.0, -200.0, 0.0], [80.0, 200.0, 140.0]);

    fn project(id: &str, name: &str) -> Project {
        let mut project = Project::default();
        project.vehicle.id = id.into();
        project.vehicle.name = name.into();
        project
    }

    #[test]
    fn adds_a_furn_and_updates_another_leaving_the_rest() {
        let dir = tempfile::tempdir().unwrap();
        let esp = dir.path().join("Garage.esl");
        write_plugin(&project("First", "First car"), BOUNDS, &esp).unwrap();
        let mut plugin = load(&esp).unwrap();
        let keyword = json!({"signature": "KYWD", "form_id": "000900", "form_version": 131, "eid": "GarageKeyword", "fields": []});
        plugin.upsert_authoring_record(&keyword).unwrap();
        plugin.save(Some(&esp)).unwrap();
        let keyword_before = plugin.read_authoring_record(1 << 24 | 0x900, false).unwrap();
        drop(plugin);

        let mut target = PluginTarget::open(&esp).unwrap();
        assert!(target.light);
        assert_eq!(target.vehicle().map(|f| (f.object_id, f.name.as_str())), Some((0x800, "First car")));
        assert_eq!(save_furn(&target, &project("Second", "Second car"), BOUNDS).unwrap(), 0x901);
        target.update = Some(0x800);
        save_furn(&target, &project("Renamed", "Renamed car"), ([-1.0; 3], [1.0; 3])).unwrap();
        assert!(dir.path().join("Garage.esl.bak").is_file());

        let target = PluginTarget::open(&esp).unwrap();
        let summary: Vec<_> = target.furns.iter().map(|f| (f.object_id, f.eid.as_str(), f.name.as_str(), f.model.as_str())).collect();
        assert_eq!(
            summary,
            [(0x800, "First", "Renamed car", "VehicleMaker\\Renamed.nif"), (0x901, "Second", "Second car", "VehicleMaker\\Second.nif")]
        );
        let plugin = load(&esp).unwrap();
        let first = plugin.read_authoring_record(1 << 24 | 0x800, false).unwrap().unwrap();
        assert_eq!(field(&first["fields"], "ObjectBounds").unwrap()["ObjectBoundsX2"], json!(1));
        assert!(field(&first["fields"], "Keywords").is_some(), "the FURN keeps its other fields");
        assert_eq!(plugin.read_authoring_record(1 << 24 | 0x900, false).unwrap(), keyword_before);
        assert_eq!(plugin.header().unwrap().next_object_id, 0x902);
    }

    #[test]
    fn a_full_light_plugin_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let esp = dir.path().join("Full.esp");
        write_plugin(&project("First", "First car"), BOUNDS, &esp).unwrap();
        let mut plugin = load(&esp).unwrap();
        plugin.upsert_authoring_record(&json!({"signature": "KYWD", "form_id": "000FFF", "form_version": 131, "eid": "Last", "fields": []})).unwrap();
        plugin.save(Some(&esp)).unwrap();
        drop(plugin);
        let err = save_furn(&PluginTarget::open(&esp).unwrap(), &project("Second", "x"), BOUNDS).unwrap_err();
        assert!(err.to_string().contains("all used"), "{err}");
    }
}
