//! A location file as JSON, edited in place so that keys this editor does not know survive a save.

use std::fmt;
use std::io::Write;
use std::path::Path;

use anyhow::{Context, bail};
use serde::de::{Deserialize, Deserializer, Error, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Number, Value, json};

/// JSON that refuses a key written twice: a plain map would keep only one of them.
struct Strict(Value);

impl<'de> Deserialize<'de> for Strict {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Reader;
        impl<'de> Visitor<'de> for Reader {
            type Value = Strict;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("JSON")
            }
            fn visit_unit<E>(self) -> Result<Strict, E> {
                Ok(Strict(Value::Null))
            }
            fn visit_bool<E>(self, v: bool) -> Result<Strict, E> {
                Ok(Strict(v.into()))
            }
            fn visit_i64<E>(self, v: i64) -> Result<Strict, E> {
                Ok(Strict(v.into()))
            }
            fn visit_u64<E>(self, v: u64) -> Result<Strict, E> {
                Ok(Strict(v.into()))
            }
            fn visit_f64<E>(self, v: f64) -> Result<Strict, E> {
                Ok(Strict(v.into()))
            }
            fn visit_str<E>(self, v: &str) -> Result<Strict, E> {
                Ok(Strict(v.into()))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Strict, A::Error> {
                let mut items = Vec::new();
                while let Some(Strict(item)) = seq.next_element()? {
                    items.push(item);
                }
                Ok(Strict(items.into()))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut entries: A) -> Result<Strict, A::Error> {
                let mut map = Map::new();
                while let Some((key, Strict(value))) = entries.next_entry::<String, Strict>()? {
                    if map.contains_key(&key) {
                        return Err(A::Error::custom(format!("key written twice: {key}")));
                    }
                    map.insert(key, value);
                }
                Ok(Strict(map.into()))
            }
        }
        deserializer.deserialize_any(Reader)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Document {
    pub root: Map<String, Value>,
    crlf: bool,
}

impl Default for Document {
    fn default() -> Self {
        let root = json!({"name": "New Place", "kind": "land", "radius": 800, "objects": []});
        let Value::Object(root) = root else { unreachable!("json! object") };
        Self { root, crlf: false }
    }
}

impl Document {
    pub fn parse(text: &str) -> anyhow::Result<Self> {
        let Strict(root) = serde_json::from_str(text.trim_start_matches('\u{feff}'))?;
        let Value::Object(root) = root else { bail!("the file must hold one object") };
        if root.get("objects").is_some_and(|o| !o.as_array().is_some_and(|o| o.iter().all(Value::is_object))) {
            bail!("objects must be a list of objects");
        }
        Ok(Self { root, crlf: text.contains("\r\n") })
    }

    pub fn load(path: &Path) -> anyhow::Result<Self> {
        let text = std::fs::read_to_string(path).with_context(|| path.display().to_string())?;
        Self::parse(&text).with_context(|| path.display().to_string())
    }

    /// Writes beside the target first, so a failed write leaves the old file whole.
    pub fn save(&self, path: &Path) -> anyhow::Result<()> {
        let dir = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
        std::fs::create_dir_all(dir).with_context(|| dir.display().to_string())?;
        let mut file = tempfile::NamedTempFile::new_in(dir)?;
        file.write_all(self.to_text().as_bytes())?;
        file.persist(path).with_context(|| path.display().to_string())?;
        Ok(())
    }

    /// One line per key, and one per object and room.
    pub fn to_text(&self) -> String {
        let mut lines = Vec::new();
        for (key, value) in &self.root {
            let key = Value::from(key.as_str());
            match value {
                Value::Array(items) if items.iter().any(Value::is_object) => {
                    let items: Vec<String> = items.iter().map(|item| format!("    {}", inline(item))).collect();
                    lines.push(format!("  {key}: [\n{}\n  ]", items.join(",\n")));
                }
                _ => lines.push(format!("  {key}: {}", inline(value))),
            }
        }
        let text = format!("{{\n{}\n}}\n", lines.join(",\n"));
        if self.crlf { text.replace('\n', "\r\n") } else { text }
    }

    pub fn text(&self, key: &str) -> &str {
        self.root.get(key).and_then(Value::as_str).unwrap_or("")
    }

    pub fn number(&self, key: &str) -> Option<f64> {
        self.root.get(key).and_then(Value::as_f64)
    }

    pub fn pair(&self, key: &str) -> Option<[f64; 2]> {
        let pair = self.root.get(key)?.as_array()?;
        Some([pair.first()?.as_f64()?, pair.get(1)?.as_f64()?])
    }

    pub fn objects(&self) -> &[Value] {
        self.root.get("objects").and_then(Value::as_array).map_or(&[], Vec::as_slice)
    }

    pub fn object_mut(&mut self, index: usize) -> Option<&mut Map<String, Value>> {
        self.root.get_mut("objects")?.as_array_mut()?.get_mut(index)?.as_object_mut()
    }

    /// `None` takes the key out. A new key goes in front of the objects.
    pub fn set(&mut self, key: &str, value: Option<Value>) {
        match value {
            None => drop(self.root.shift_remove(key)),
            Some(value) if self.root.contains_key(key) => drop(self.root.insert(key.into(), value)),
            Some(value) => {
                let at = self.root.keys().position(|k| k == "objects" || k == "rooms").unwrap_or(self.root.len());
                self.root.shift_insert(at, key.into(), value);
            }
        }
    }

    /// Adds at the end, the only place that leaves the numbers of the others alone. Returns the new numbers.
    pub fn append(&mut self, objects: impl IntoIterator<Item = Value>) -> std::ops::Range<usize> {
        let list = self.root.entry("objects").or_insert_with(|| json!([]));
        let Value::Array(list) = list else { return 0..0 };
        let start = list.len();
        list.extend(objects);
        start..list.len()
    }

    /// Copies of objects, at the end. A trader copied together with the chest it sells from sells from the copy.
    pub fn duplicate(&mut self, indices: &[usize]) -> std::ops::Range<usize> {
        let start = self.objects().len();
        let mut copies: Vec<Value> = indices.iter().filter_map(|&i| self.objects().get(i).cloned()).collect();
        for copy in &mut copies {
            if let Some(stock) = copy.get_mut("stock")
                && let Some(at) = stock.as_u64().and_then(|n| indices.iter().position(|&i| i as u64 == n))
            {
                *stock = (start + at).into();
            }
        }
        self.append(copies)
    }

    /// Objects refer to each other by number, so `stock` moves along; a trader whose chest goes loses the key.
    pub fn remove(&mut self, indices: &[usize]) {
        let Some(Value::Array(list)) = self.root.get_mut("objects") else { return };
        let mut index = 0;
        list.retain(|_| {
            index += 1;
            !indices.contains(&(index - 1))
        });
        for object in list.iter_mut().filter_map(Value::as_object_mut) {
            let Some(stock) = object.get("stock").and_then(Value::as_u64) else { continue };
            if indices.iter().any(|&i| i as u64 == stock) {
                object.shift_remove("stock");
            } else {
                let before = indices.iter().filter(|&&i| (i as u64) < stock).count() as u64;
                object.insert("stock".into(), (stock - before).into());
            }
        }
    }
}

fn inline(value: &Value) -> String {
    match value {
        Value::Array(items) => format!("[{}]", items.iter().map(inline).collect::<Vec<_>>().join(", ")),
        Value::Object(map) => {
            let entries: Vec<String> = map.iter().map(|(k, v)| format!("{}: {}", Value::from(k.as_str()), inline(v))).collect();
            format!("{{{}}}", entries.join(", "))
        }
        _ => value.to_string(),
    }
}

/// Rounded to `decimals`, and without a fraction where there is none.
pub fn number(value: f64, decimals: i32) -> Value {
    let unit = 10f64.powi(decimals);
    let value = (value * unit).round() / unit;
    if value.fract() == 0.0 { Value::from(value as i64) } else { Number::from_f64(value).map_or(Value::Null, Value::Number) }
}

/// Sets a key of an object, or takes it out where `value` is what the game assumes without it.
pub fn set_or_default(object: &mut Map<String, Value>, key: &str, value: Value, default: Value) {
    if value == default {
        object.shift_remove(key);
    } else {
        object.insert(key.into(), value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLACE: &str = "{\n  \"name\": \"Müller's\",\n  \"future\": {\"b\": 1, \"a\": [1.0, 0.1, -3]},\n  \"kind\": \"scene\",\n  \"radius\": 300,\n  \"objects\": [\n    {\"form\": \"A.esm:000001\", \"offset\": [0, 30.5, 0], \"stock\": 2, \"later\": null},\n    {\"form\": \"A.esm:000002\", \"offset\": [1, 2, 3]},\n    {\"form\": \"A.esm:000003\", \"offset\": [0, 0, -300]}\n  ],\n  \"rooms\": [\n    {\"use\": \"hall\", \"at\": [0, 0, 0], \"size\": [100, 100, 100], \"gaps\": [{\"side\": \"south\", \"span\": [-5, 5]}]}\n  ]\n}\n";

    fn stock(doc: &Document, index: usize) -> Option<u64> {
        doc.objects()[index].get("stock").and_then(Value::as_u64)
    }

    #[test]
    fn saving_what_was_opened_changes_nothing() {
        assert_eq!(Document::parse(PLACE).unwrap().to_text(), PLACE);
        let windows = PLACE.replace('\n', "\r\n");
        assert_eq!(Document::parse(&format!("\u{feff}{windows}")).unwrap().to_text(), windows);
    }

    #[test]
    fn a_save_lands_in_a_new_folder_and_replaces_the_old_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("F4SE/Locations/Place.json");
        Document::default().save(&path).unwrap();
        Document::parse(PLACE).unwrap().save(&path).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), PLACE);
        assert_eq!(std::fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
    }

    #[test]
    fn a_key_written_twice_is_refused_instead_of_lost() {
        let error = Document::parse(r#"{"objects": [{"yaw": 1, "yaw": 2}]}"#).unwrap_err();
        assert!(error.to_string().contains("key written twice: yaw"), "{error}");
        assert!(Document::parse("[]").is_err() && Document::parse(r#"{"objects": [1]}"#).is_err());
    }

    #[test]
    fn keys_keep_their_order_when_others_come_and_go() {
        let mut doc = Document::parse(PLACE).unwrap();
        doc.set("future", None);
        doc.set("weight", Some(3.into()));
        doc.set("name", Some("B".into()));
        assert_eq!(doc.root.keys().collect::<Vec<_>>(), ["name", "kind", "radius", "weight", "objects", "rooms"]);
    }

    #[test]
    fn new_objects_go_last_and_traders_keep_their_chest() {
        let mut doc = Document::parse(PLACE).unwrap();
        assert_eq!(doc.duplicate(&[0, 2]), 3..5);
        assert_eq!((stock(&doc, 0), stock(&doc, 3)), (Some(2), Some(4)));
        assert_eq!(doc.duplicate(&[0]), 5..6);
        assert_eq!(stock(&doc, 5), Some(2));
        doc.remove(&[1, 4]);
        assert_eq!((stock(&doc, 0), stock(&doc, 2), stock(&doc, 3)), (Some(1), None, Some(1)));
        assert_eq!(doc.objects()[1]["form"], "A.esm:000003");
    }

    #[test]
    fn numbers_are_written_as_a_person_would() {
        assert_eq!(number(17.0004, 2).to_string(), "17");
        assert_eq!(number(-0.0001, 2).to_string(), "0");
        assert_eq!(number(12.3456, 2).to_string(), "12.35");
    }
}
