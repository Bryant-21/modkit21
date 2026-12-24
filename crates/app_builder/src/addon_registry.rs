//! `mods/.addon_registry.json`: every `NodeIndex` handed to an AddonNode record (and its NIF `BSValueNode`)
//! must be unique across all loaded plugins.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

pub const REGISTRY_FILENAME: &str = ".addon_registry.json";
pub const DEFAULT_START_INDEX: u64 = 20000;

pub type Info = Map<String, Value>;

pub struct AddonNodeRegistry {
    mods_dir: PathBuf,
    path: PathBuf,
    start_index: u64,
    seed_from_mods: bool,
    allocations: BTreeMap<u64, Info>,
    next_index: u64,
    loaded: bool,
}

fn info(mod_name: &str, editor_id: Value, game: &str) -> Info {
    let Value::Object(map) = json!({"mod": mod_name, "editor_id": editor_id, "game": game}) else { unreachable!() };
    map
}

/// Integer parse of a YAML value; hex text such as `0x4E2A` is refused.
fn py_int(value: &Value) -> Option<u64> {
    match value {
        Value::Number(n) => n.as_u64().or_else(|| n.as_f64().filter(|f| *f >= 0.0).map(|f| f as u64)),
        Value::Bool(b) => Some(*b as u64),
        Value::String(s) => s.trim().replace('_', "").trim_start_matches('+').parse().ok(),
        _ => None,
    }
}

fn read_game_file(mod_dir: &Path) -> String {
    fs::read_to_string(mod_dir.join(".game")).map(|g| g.trim().to_string()).unwrap_or_default()
}

impl AddonNodeRegistry {
    pub fn new(mods_dir: &Path) -> Self {
        Self::with_options(mods_dir, None, REGISTRY_FILENAME, true)
    }

    pub fn with_options(mods_dir: &Path, start_index: Option<u64>, registry_filename: &str, seed_from_mods: bool) -> Self {
        let start_index = start_index.filter(|s| *s != 0).unwrap_or(DEFAULT_START_INDEX);
        Self {
            mods_dir: mods_dir.to_path_buf(),
            path: mods_dir.join(registry_filename),
            start_index,
            seed_from_mods,
            allocations: BTreeMap::new(),
            next_index: start_index,
            loaded: false,
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Seeds from `mods/*/yaml/AddonNodes` when the file does not exist; a corrupt file is logged and left untouched.
    pub fn load(&mut self) {
        if self.path.is_file() {
            let parsed = fs::read_to_string(&self.path)
                .map_err(|e| e.to_string())
                .and_then(|text| serde_json::from_str::<Value>(&text).map_err(|e| e.to_string()))
                .and_then(|data| self.apply(&data));
            if let Err(err) = parsed {
                log::warn!("Failed to load addon registry: {err}");
            }
        } else if self.seed_from_mods {
            self.seed();
        }
        self.loaded = true;
    }

    fn apply(&mut self, data: &Value) -> Result<(), String> {
        let data = data.as_object().ok_or("registry is not a JSON object")?;
        for (key, info) in data.get("allocations").and_then(Value::as_object).into_iter().flatten() {
            let index = key.trim().parse().map_err(|_| format!("invalid index {key:?}"))?;
            self.allocations.insert(index, info.as_object().cloned().unwrap_or_default());
        }
        self.next_index = data.get("next_index").and_then(Value::as_u64).unwrap_or(self.start_index);
        Ok(())
    }

    fn ensure_loaded(&mut self) {
        if !self.loaded {
            self.load();
        }
    }

    /// Writes `{version, allocations (by index), next_index}` as 2-space-indented JSON, CRLF on Windows.
    pub fn save(&self) -> std::io::Result<()> {
        let allocations: Map<String, Value> =
            self.allocations.iter().map(|(k, v)| (k.to_string(), Value::Object(v.clone()))).collect();
        let data = json!({"version": 1, "allocations": allocations, "next_index": self.next_index});
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&self.path, crate::text_mode(&mk_core::py_json::dumps_indent2(&data)))
    }

    fn seed(&mut self) {
        let mut files: Vec<PathBuf> = fs::read_dir(&self.mods_dir)
            .into_iter()
            .flatten()
            .flatten()
            .flat_map(|mod_entry| fs::read_dir(mod_entry.path().join("yaml").join("AddonNodes")).into_iter().flatten().flatten())
            .map(|e| e.path())
            .filter(|p| p.is_file() && p.extension().is_some_and(|ext| ext == "yaml"))
            .collect();
        files.sort();
        let (mut count, mut max_index) = (0, None::<u64>);
        for path in files {
            match self.seed_one(&path) {
                Ok(Some(index)) => {
                    max_index = max_index.max(Some(index));
                    count += 1;
                }
                Ok(None) => {}
                Err(err) => log::warn!("Failed to read AddonNode YAML {}: {err}", path.display()),
            }
        }
        if let Some(max) = max_index.filter(|m| *m >= self.start_index) {
            self.next_index = max + 1;
        }
        if count > 0 {
            log::info!("Seeded addon registry with {count} allocations from existing mods");
            if let Err(err) = self.save() {
                log::warn!("Failed to save addon registry: {err}");
            }
        }
    }

    fn seed_one(&mut self, path: &Path) -> Result<Option<u64>, String> {
        let text = fs::read_to_string(path).map_err(|e| e.to_string())?;
        let record: Value = serde_saphyr::from_str(&text).map_err(|e| e.to_string())?;
        let Some(record) = record.as_object() else { return Ok(None) };
        let Some(raw) = record.get("NodeIndex").filter(|v| !v.is_null()) else { return Ok(None) };
        // `0x..` scalars load as strings and are rejected as non-integers.
        let hex_text = text.lines().any(|l| {
            l.strip_prefix("NodeIndex:").is_some_and(|v| v.trim().trim_start_matches(['+', '-']).to_lowercase().starts_with("0x"))
        });
        let index = py_int(raw).filter(|_| !hex_text).ok_or_else(|| format!("invalid literal for int(): {raw}"))?;
        // The mod is named after the path component that follows the first `mods` folder.
        let components: Vec<String> = path.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
        let mod_name = components
            .iter()
            .position(|part| part.eq_ignore_ascii_case("mods"))
            .and_then(|at| components.get(at + 1))
            .cloned()
            .unwrap_or_else(|| "unknown".into());
        let game = read_game_file(&self.mods_dir.join(&mod_name));
        let editor_id = record.get("EditorID").cloned().unwrap_or_else(|| json!(""));
        self.allocations.insert(index, info(&mod_name, editor_id, &game));
        Ok(Some(index))
    }

    pub fn is_allocated(&mut self, index: u64) -> bool {
        self.ensure_loaded();
        self.allocations.contains_key(&index)
    }

    pub fn get_allocation(&mut self, index: u64) -> Option<Info> {
        self.ensure_loaded();
        self.allocations.get(&index).cloned()
    }

    pub fn get_mod_allocations(&mut self, mod_name: &str) -> BTreeMap<u64, Info> {
        self.ensure_loaded();
        self.allocations.iter().filter(|(_, i)| i.get("mod") == Some(&json!(mod_name))).map(|(k, v)| (*k, v.clone())).collect()
    }

    pub fn items(&mut self) -> Vec<(u64, Info)> {
        self.ensure_loaded();
        self.allocations.iter().map(|(k, v)| (*k, v.clone())).collect()
    }

    pub fn next_index(&mut self) -> u64 {
        self.ensure_loaded();
        self.next_index
    }

    /// An allocation without a mod name, or whose `mods/<mod>` folder is missing.
    pub fn is_stale(mods_dir: &Path, info: &Info) -> bool {
        let name = info.get("mod").map(mk_core::py_json::py_str).unwrap_or_default();
        let name = name.trim();
        name.is_empty() || !mods_dir.join(name).is_dir()
    }

    pub fn get_stale_allocations(&mut self) -> BTreeMap<u64, Info> {
        self.ensure_loaded();
        let mods_dir = self.mods_dir.clone();
        self.allocations.iter().filter(|(_, i)| Self::is_stale(&mods_dir, i)).map(|(k, v)| (*k, v.clone())).collect()
    }

    pub fn allocate(&mut self, mod_name: &str, editor_id: &str, game: &str) -> u64 {
        self.ensure_loaded();
        let mut index = self.next_index;
        while self.allocations.contains_key(&index) {
            index += 1;
        }
        self.allocations.insert(index, info(mod_name, json!(editor_id), game));
        self.next_index = index + 1;
        index
    }

    pub fn register(&mut self, index: u64, mod_name: &str, editor_id: &str, game: &str) {
        self.ensure_loaded();
        self.allocations.insert(index, info(mod_name, json!(editor_id), game));
        self.next_index = self.next_index.max(index + 1);
    }

    fn removed(&mut self, indices: Vec<u64>) -> usize {
        for index in &indices {
            self.allocations.remove(index);
        }
        if !indices.is_empty() {
            self.next_index = self.allocations.keys().next_back().map_or(self.start_index, |max| max + 1);
            if let Err(err) = self.save() {
                log::warn!("Failed to save addon registry: {err}");
            }
        }
        indices.len()
    }

    pub fn release_mod(&mut self, mod_name: &str) -> usize {
        let indices = self.get_mod_allocations(mod_name).into_keys().collect();
        self.removed(indices)
    }

    pub fn remove(&mut self, index: u64) -> bool {
        self.ensure_loaded();
        self.allocations.contains_key(&index) && self.removed(vec![index]) == 1
    }

    pub fn release_stale(&mut self) -> usize {
        let indices = self.get_stale_allocations().into_keys().collect();
        self.removed(indices)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{golden_dir, copy_tree, golden};

    fn items_json(items: Vec<(u64, Info)>) -> Value {
        Value::Array(items.into_iter().map(|(i, info)| json!([i, info])).collect())
    }

    fn map_json(map: BTreeMap<u64, Info>) -> Value {
        Value::Object(map.into_iter().map(|(k, v)| (k.to_string(), Value::Object(v))).collect())
    }

    fn crlf(v: &Value) -> String {
        v.as_str().unwrap().to_string()
    }

    #[test]
    fn matches_golden() {
        if crate::test_support::parity_missing() { return; }
        let g = golden("addon_registry");
        let tmp = tempfile::tempdir().unwrap();
        // No `mods` path component, so every mod reads as `unknown`.
        let mods = tmp.path().join("areg_mods");
        copy_tree(&golden_dir().join("fixtures/addon_mods"), &mods);
        let read = || fs::read_to_string(mods.join(REGISTRY_FILENAME)).unwrap();

        let mut reg = AddonNodeRegistry::new(&mods);
        reg.load();
        assert_eq!(read(), crlf(&g["seed_json"]));
        assert_eq!(items_json(reg.items()), g["seed_items"]);
        assert_eq!(reg.next_index(), g["seed_next_index"]);
        for (index, expected) in g["is_allocated"].as_object().unwrap() {
            assert_eq!(reg.is_allocated(index.parse().unwrap()), *expected, "{index}");
        }
        assert_eq!(json!(reg.get_allocation(20005)), g["get_allocation_20005"]);
        assert_eq!(json!(reg.get_allocation(1)), g["get_allocation_missing"]);
        assert_eq!(map_json(reg.get_mod_allocations("ModOne")), g["mod_allocations_ModOne"]);

        let a1 = reg.allocate("ModThree", "ModThree_X", "fo4");
        let a2 = reg.allocate("ModThree", "ModThree_Y", "fo4");
        reg.register(30000, "ModThree", "ModThree_Z", "fo4");
        let a3 = reg.allocate("ModThree", "ModThree_W", "fo4");
        reg.register(21000, "ModThree", "Lower", "fo4");
        assert_eq!(json!([a1, a2, a3]), g["allocated"]);
        assert_eq!(reg.next_index(), g["next_after_alloc"]);
        reg.save().unwrap();
        assert_eq!(read(), crlf(&g["after_alloc_json"]));

        let mut r2 = AddonNodeRegistry::with_options(&tmp.path().join("skip"), Some(100), REGISTRY_FILENAME, false);
        r2.register(100, "M", "E", "fo4");
        r2.next_index = 100;
        assert_eq!(r2.allocate("M", "E2", "fo4"), g["allocate_skips_taken"]);
        let mut r2d = AddonNodeRegistry::with_options(&tmp.path().join("default"), None, REGISTRY_FILENAME, false);
        assert_eq!(r2d.allocate("M", "E", ""), g["default_start_first_alloc"]);

        assert_eq!(reg.release_mod("ModThree"), g["release_ModThree"]);
        assert_eq!(reg.release_mod("ModThree"), g["release_ModThree_again"]);
        assert_eq!(reg.next_index(), g["next_after_release"]);
        assert_eq!(read(), crlf(&g["json_after_release"]));
        assert_eq!(reg.remove(20010), g["remove_present"]);
        assert_eq!(reg.remove(20010), g["remove_absent"]);
        assert_eq!(reg.next_index(), g["next_after_remove"]);

        reg.register(20500, "GoneMod", "Gone", "fo4");
        reg.register(20501, "", "NoMod", "fo4");
        assert_eq!(map_json(reg.get_stale_allocations()), g["stale"]);
        assert_eq!(reg.release_stale(), g["release_stale"]);
        assert_eq!(read(), crlf(&g["json_after_stale"]));
        assert_eq!(reg.next_index(), g["next_after_stale"]);
        for module in ["ModOne", "LowIdx"] {
            reg.release_mod(module);
        }
        assert_eq!(read(), crlf(&g["empty_json"]));
        assert_eq!(reg.next_index(), g["empty_next"]);
        assert_eq!(items_json(AddonNodeRegistry::new(&mods).items()), g["reload_items"]);

        let bad = tmp.path().join("bad");
        fs::create_dir_all(&bad).unwrap();
        fs::write(bad.join(REGISTRY_FILENAME), "{nope").unwrap();
        let mut rb = AddonNodeRegistry::new(&bad);
        assert_eq!(items_json(rb.items()), g["corrupt_items"]);
        assert_eq!(rb.next_index(), g["corrupt_next"]);
        assert_eq!(fs::read_to_string(bad.join(REGISTRY_FILENAME)).unwrap(), g["corrupt_file_untouched"]);

        let ns = tmp.path().join("nonseed");
        let mut rn = AddonNodeRegistry::with_options(&ns, None, REGISTRY_FILENAME, false);
        rn.load();
        assert_eq!(ns.join(REGISTRY_FILENAME).exists(), g["noseed_file_exists"]);
        rn.save().unwrap();
        assert_eq!(fs::read_to_string(ns.join(REGISTRY_FILENAME)).unwrap(), crlf(&g["noseed_saved_json"]));
        let mut rc = AddonNodeRegistry::with_options(&tmp.path().join("custom"), Some(7), "x.json", false);
        rc.allocate("M", "E", "g");
        rc.save().unwrap();
        assert_eq!(fs::read_to_string(rc.path()).unwrap(), crlf(&g["custom_json"]));
    }

    #[test]
    fn baseline_written_registry_reloads_and_resaves_identically() {
        if crate::test_support::parity_missing() { return; }
        let tmp = tempfile::tempdir().unwrap();
        let text = crlf(&golden("addon_registry")["after_alloc_json"]);
        fs::write(tmp.path().join(REGISTRY_FILENAME), &text).unwrap();
        let mut reg = AddonNodeRegistry::new(tmp.path());
        reg.load();
        reg.save().unwrap();
        assert_eq!(fs::read_to_string(tmp.path().join(REGISTRY_FILENAME)).unwrap(), text);
    }

    #[test]
    fn seeding_under_a_mods_folder_names_the_mod() {
        if crate::test_support::parity_missing() { return; }
        let tmp = tempfile::tempdir().unwrap();
        let mods = tmp.path().join("mods");
        copy_tree(&golden_dir().join("fixtures/addon_mods"), &mods);
        fs::write(mods.join("ModOne/yaml/AddonNodes/hex.yaml"), "EditorID: Hex\nNodeIndex: 0x4E2B\n").unwrap();
        let mut reg = AddonNodeRegistry::new(&mods);
        let alloc = reg.get_allocation(20005).unwrap();
        assert_eq!((alloc["mod"].as_str(), alloc["game"].as_str()), (Some("ModOne"), Some("fo4")));
        assert!(!reg.is_allocated(0x4E2B), "hex NodeIndex is skipped");
    }
}
