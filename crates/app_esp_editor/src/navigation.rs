//! Pure presentation helpers; file IDs stay the edit/native identity.

use std::collections::HashMap;

use esp_authoring_core::editor::LoadedPlugin;
use esp_authoring_core::plugin_api::RecordSummary;

pub const SEARCH_FIELDS: [&str; 5] = ["All indexed fields", "Editor ID", "FormID", "Name", "Record type"];
pub const RECORD_SORTS: [&str; 3] = ["FormID", "Editor ID", "Record type"];

/// The plugin facts slot and identity projection need; built from a `LoadedPlugin` or a test row.
#[derive(Debug, Clone, PartialEq)]
pub struct PluginInfo {
    pub handle: u64,
    pub game: String,
    pub load_order_index: usize,
    pub plugin_name: String,
}

impl From<&LoadedPlugin> for PluginInfo {
    fn from(p: &LoadedPlugin) -> Self {
        Self { handle: p.handle, game: p.game.clone(), load_order_index: p.load_order_index, plugin_name: p.plugin_name.clone() }
    }
}

/// `text` is already case-folded by the caller.
pub fn matches(record: &RecordSummary, text: &str, signature: &str, search_field: &str, type_labels: Option<&HashMap<String, String>>) -> bool {
    if !signature.is_empty() && record.signature.to_uppercase() != signature {
        return false;
    }
    if text.is_empty() {
        return true;
    }
    let editor_id = record.editor_id.as_deref().unwrap_or("").to_lowercase();
    let form_id = format!("{:08x}", record.form_id);
    let label = type_labels.and_then(|l| l.get(&record.signature)).map_or("", String::as_str);
    let type_text = format!("{} {label}", record.signature).to_lowercase();
    let hex = text.strip_prefix("0x").unwrap_or(text);
    match search_field {
        "FormID" => form_id.contains(hex),
        "Editor ID" => editor_id.contains(text),
        "Record type" => type_text.contains(text),
        _ => editor_id.contains(text) || form_id.contains(hex) || type_text.contains(text),
    }
}

pub fn sort_records(records: &mut [RecordSummary], mode: &str, descending: bool) {
    let key = |r: &RecordSummary| {
        let eid = r.editor_id.as_deref().unwrap_or("").to_lowercase();
        let lead = match mode {
            "Editor ID" => eid.clone(),
            "Record type" => r.signature.clone(),
            _ => String::new(),
        };
        (lead, r.form_id, r.signature.clone(), eid)
    };
    // Stable both ways, like Python's sorted(reverse=True).
    if descending {
        records.sort_by_cached_key(|r| std::cmp::Reverse(key(r)));
    } else {
        records.sort_by_cached_key(key);
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionSlot {
    pub label: String,
    pub base: u32,
    pub object_mask: u32,
}

/// Engine-style slots for this session's order (ESL and Starfield medium). A projection of the editor
/// order, not of the game's Plugins.txt; header flags, not extensions, decide light/medium.
pub fn session_slots(plugins: &[PluginInfo], flags: &HashMap<u64, u32>) -> HashMap<u64, SessionSlot> {
    let mut counters: HashMap<&str, (u32, u32, u32)> = HashMap::new();
    let mut slots = HashMap::new();
    let mut ordered: Vec<&PluginInfo> = plugins.iter().collect();
    ordered.sort_by_key(|p| p.load_order_index);
    for plugin in ordered {
        let value = flags.get(&plugin.handle).copied().unwrap_or(0);
        let game = plugin.game.as_str();
        let (mut full, mut light, mut medium) = counters.get(game).copied().unwrap_or_default();
        let light_flag = if game == "starfield" { 0x100 } else { 0x200 };
        if matches!(game, "fo4" | "skyrimse" | "starfield") && value & light_flag != 0 {
            if light < 0x1000 {
                slots.insert(plugin.handle, SessionSlot { label: format!("FE:{light:03X}"), base: 0xFE00_0000 | light << 12, object_mask: 0xFFF });
            }
            light += 1;
        } else if game == "starfield" && value & 0x400 != 0 {
            if medium < 0x100 {
                slots.insert(plugin.handle, SessionSlot { label: format!("FD:{medium:02X}"), base: 0xFD00_0000 | medium << 16, object_mask: 0xFFFF });
            }
            medium += 1;
        } else {
            let maximum = match game {
                "starfield" => 0xFD,
                "fo4" | "skyrimse" => 0xFE,
                _ => 0xFF,
            };
            if full < maximum {
                slots.insert(plugin.handle, SessionSlot { label: format!("{full:02X}"), base: full << 24, object_mask: 0xFF_FFFF });
            }
            full += 1;
        }
        counters.insert(game, (full, light, medium));
    }
    slots
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordIdentity {
    pub file_id: String,
    pub owner: Option<String>,
    pub object_id: u32,
    pub session_id: Option<String>,
}

pub fn record_identity(plugin: &PluginInfo, form_id: u32, masters: &[String], plugins: &[PluginInfo], slots: &HashMap<u64, SessionSlot>) -> RecordIdentity {
    let index = (form_id >> 24) as usize;
    let owner = if index == masters.len() || index == 255 {
        Some(plugin.plugin_name.clone())
    } else {
        masters.get(index).cloned()
    };
    let object_id = form_id & 0xFF_FFFF;
    let origin = owner.as_ref().and_then(|o| {
        let o = o.to_lowercase();
        plugins.iter().find(|p| p.plugin_name.to_lowercase() == o && p.game == plugin.game)
    });
    let slot = origin.and_then(|p| slots.get(&p.handle));
    let session_id = slot.filter(|s| object_id <= s.object_mask).map(|s| format!("{:08X}", s.base | object_id));
    RecordIdentity { file_id: format!("{form_id:08X}"), owner, object_id, session_id }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn golden() -> Option<Value> {
        let dir = std::env::var_os("MK_PARITY_DIR")?;
        let path = std::path::Path::new(&dir).join("a1/esp_editor/navigation.json");
        Some(serde_json::from_str(&std::fs::read_to_string(path).ok()?).unwrap())
    }

    fn records(g: &Value) -> Vec<RecordSummary> {
        g["records"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| RecordSummary {
                form_id: r["form_id"].as_u64().unwrap() as u32,
                signature: r["signature"].as_str().unwrap().into(),
                editor_id: r["editor_id"].as_str().map(Into::into),
            })
            .collect()
    }

    fn plugins(v: &Value) -> Vec<PluginInfo> {
        v.as_array()
            .unwrap()
            .iter()
            .map(|p| PluginInfo {
                handle: p["handle"].as_u64().unwrap(),
                game: p["game"].as_str().unwrap().into(),
                load_order_index: p["load_order_index"].as_u64().unwrap() as usize,
                plugin_name: p["plugin_name"].as_str().unwrap().into(),
            })
            .collect()
    }

    fn slot_json(slots: &HashMap<u64, SessionSlot>) -> Value {
        let mut rows: Vec<_> = slots.iter().collect();
        rows.sort_by_key(|(h, _)| **h);
        rows.into_iter().map(|(h, s)| json!({"handle": h, "label": s.label, "base": s.base, "object_mask": s.object_mask})).collect()
    }

    #[test]
    fn navigation_matches_golden() {
        let Some(g) = golden() else {
            eprintln!("MK_PARITY_DIR not set; skipping navigation golden");
            return;
        };
        assert_eq!(g["constants"]["SEARCH_FIELDS"], json!(SEARCH_FIELDS));
        assert_eq!(g["constants"]["RECORD_SORTS"], json!(RECORD_SORTS));
        let recs = records(&g);
        let labels: HashMap<String, String> =
            g["type_labels"].as_object().unwrap().iter().map(|(k, v)| (k.clone(), v.as_str().unwrap().into())).collect();
        for case in g["matches"].as_array().unwrap() {
            let lab = case["labels"].as_bool().unwrap().then_some(&labels);
            let (text, sig, field) = (case["text"].as_str().unwrap(), case["signature"].as_str().unwrap(), case["search_field"].as_str().unwrap());
            let got: Vec<bool> = recs.iter().map(|r| matches(r, text, sig, field, lab)).collect();
            assert_eq!(json!(got), case["result"], "{case}");
        }
        for case in g["sort"].as_array().unwrap() {
            let mut sorted = recs.clone();
            sort_records(&mut sorted, case["mode"].as_str().unwrap(), case["descending"].as_bool().unwrap());
            let want: Vec<&RecordSummary> = case["order"].as_array().unwrap().iter().map(|i| &recs[i.as_u64().unwrap() as usize]).collect();
            assert_eq!(sorted.iter().collect::<Vec<_>>(), want, "{case}");
        }
        let mut sets: Vec<(String, Vec<PluginInfo>, HashMap<u64, SessionSlot>)> = Vec::new();
        for case in g["session_slots"].as_array().unwrap() {
            let flags: HashMap<u64, u32> =
                case["flags"].as_object().unwrap().iter().map(|(k, v)| (k.parse().unwrap(), v.as_u64().unwrap() as u32)).collect();
            let ps = plugins(&case["plugins"]);
            let slots = session_slots(&ps, &flags);
            assert_eq!(slot_json(&slots), case["slots"], "{}", case["name"]);
            sets.push((case["name"].as_str().unwrap().to_owned(), ps, slots));
        }
        assert!(!g["record_identity"].as_array().unwrap().is_empty());
        for case in g["record_identity"].as_array().unwrap() {
            let slots = &sets.iter().find(|s| s.0 == case["slots_from"].as_str().unwrap()).unwrap().2;
            // The plugin list is the set that holds the plugin (handles are unique across sets).
            let handle = case["plugin_handle"].as_u64().unwrap();
            let plugin_set = &sets.iter().find(|s| s.1.iter().any(|p| p.handle == handle)).unwrap().1;
            let plugin = plugin_set.iter().find(|p| p.handle == handle).unwrap();
            let masters: Vec<String> = case["masters"].as_array().unwrap().iter().map(|m| m.as_str().unwrap().into()).collect();
            let r = record_identity(plugin, case["form_id"].as_u64().unwrap() as u32, &masters, plugin_set, slots);
            let got = json!({"file_id": r.file_id, "owner": r.owner, "object_id": r.object_id, "session_id": r.session_id});
            assert_eq!(got, case["result"], "{}", case["name"]);
        }
    }

    fn rec(form_id: u32, sig: &str, eid: Option<&str>) -> RecordSummary {
        RecordSummary { form_id, signature: sig.into(), editor_id: eid.map(Into::into) }
    }

    #[test]
    fn form_id_search_strips_0x_and_signature_filter_is_exact() {
        let r = rec(0x0100_0802, "armo", Some("b21_armor"));
        assert!(matches(&r, "0x0802", "", "FormID", None));
        assert!(!matches(&r, "0802", "ARMO", "Editor ID", None));
        assert!(matches(&r, "b21", "ARMO", "Editor ID", None));
    }

    #[test]
    fn light_slot_overflow_still_counts() {
        let ps: Vec<PluginInfo> = (0..0x1002u64)
            .map(|i| PluginInfo { handle: i, game: "fo4".into(), load_order_index: i as usize, plugin_name: format!("L{i}.esl") })
            .collect();
        let flags = ps.iter().map(|p| (p.handle, 0x200)).collect();
        let slots = session_slots(&ps, &flags);
        assert_eq!(slots.len(), 0x1000);
        assert_eq!(slots[&0xFFF].label, "FE:FFF");
    }
}
