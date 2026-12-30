//! The objects of a plugin that a location can place. Follows `tools/locations/game.py` of Fusion World.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use esp::plugin_runtime::strings::localized_strings;
use esp::plugin_runtime::{ParsedItem, ParsedSubrecord, effective_subrecords_for_record, parse_plugin_file_projection_decompressed};
use regex::Regex;

pub const TYPES: [&str; 22] = [
    "STAT", "SCOL", "MSTT", "CONT", "FURN", "ACTI", "DOOR", "LIGH", "NPC_", "FLOR", "MISC", "TACT", "TERM", "ALCH", "AMMO", "WEAP",
    "ARMO", "BOOK", "NOTE", "INGR", "KEYM", "IDLM",
];
pub const MASTER: &str = "Fallout4.esm";
/// Fusion World's own plugin. All it has to place are people.
pub const OWN: &str = "fusion-world-fo4-private.esl";
pub(crate) const PERSON: [f64; 6] = [-20.0, -20.0, 0.0, 20.0, 20.0, 120.0];

/// Stands for the people of Fusion World's plugin, whether or not that has been read.
static TOWNSFOLK: LazyLock<Row> = LazyLock::new(|| Row { kind: "NPC_", id: "Townsfolk".into(), form: format!("{OWN}:000000"), leveled: true, bounds: PERSON, ..Row::default() });

const LOCALIZED: u32 = 0x80;
const HAS_DISTANT_LOD: u32 = 0x8000;
const MARKER: u32 = 0x80_0000;
const NPC_UNIQUE: u32 = 0x20;
/// Spot, hemisphere and omni lights that cast shadows.
const LIGHT_SHADOWS: u32 = 0x400 | 0x800 | 0x1000;

static SCRAPPED: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^([Tt]est[A-Z_]|TEST|[Dd]ebug|zz|CUT|POST|DEL|AudioTemplate)|(?i:obsolete|do_?not_?use)").expect("valid pattern"));
static QUEST: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^((?i:MQ|MS|DN|DM|RR[A-Z]?|BoS[MR]?|Inst[MR]?|FF[A-Z]*|V81|CIS)_?\d|Min[A-Z]*_?\d|(RE|COM)[A-Z]|CZ_|Arena)").expect("valid pattern")
});

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Row {
    /// `Plugin.ext:000000`, as a location file has it.
    pub form: String,
    pub kind: &'static str,
    pub id: String,
    pub name: String,
    pub model: String,
    pub bounds: [f64; 6],
    pub lod: bool,
    pub marker: bool,
    pub unique: bool,
    pub leveled: bool,
    pub shadow: bool,
    /// The forms a static collection is made of.
    pub(crate) parts: Vec<String>,
    pub(crate) haystack: String,
}

impl Row {
    pub fn is_static(&self) -> bool {
        matches!(self.kind, "STAT" | "SCOL")
    }

    pub fn has_bounds(&self) -> bool {
        self.bounds.iter().any(|&b| b != 0.0)
    }

    pub fn plugin(&self) -> &str {
        self.form.split(':').next().unwrap_or("")
    }

    /// Why it does not belong in a location.
    pub fn reserved(&self) -> Option<&'static str> {
        if self.marker {
            Some("an editor marker")
        } else if self.model.is_empty() && !matches!(self.kind, "LIGH" | "NPC_" | "IDLM") {
            Some("invisible: a trigger or a script object")
        } else if SCRAPPED.is_match(&self.id) {
            Some("a test or cut object")
        } else if self.kind == "NPC_" && self.unique {
            Some("a unique person")
        } else if self.kind == "NPC_" && !self.leveled {
            Some("not a leveled or templated NPC")
        } else if !self.is_static() && QUEST.is_match(&self.id) {
            Some("made for a quest or one place in the game")
        } else {
            None
        }
    }

    /// Also hides the workshop's copies of objects that exist under their own name.
    fn hidden(&self) -> bool {
        self.reserved().is_some() || self.id.to_ascii_lowercase().starts_with("workshop")
    }
}

/// `Plugin.ext` in lower case and the local id, or `None` where it is not written as the game reads it.
pub fn parse_form(form: &str) -> Option<(String, u32)> {
    let (plugin, id) = form.split_once(':')?;
    let known = plugin.len() > 4 && [".esm", ".esp", ".esl"].iter().any(|e| plugin.to_ascii_lowercase().ends_with(e));
    if !known || plugin.contains(['/', '\\']) || !(1..=6).contains(&id.len()) || !id.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    Some((plugin.to_ascii_lowercase(), u32::from_str_radix(id, 16).ok()?))
}

#[derive(Debug, Default)]
pub struct Catalog {
    rows: Vec<Row>,
    by_form: HashMap<(String, u32), usize>,
    pub plugins: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Filter {
    /// Every word must match the editor ID, name or model path; `a|b` matches either.
    pub words: String,
    pub kind: Option<&'static str>,
    pub plugin: Option<String>,
    pub lod: bool,
    pub all: bool,
}

impl Catalog {
    pub fn row(&self, index: usize) -> &Row {
        &self.rows[index]
    }

    pub fn find(&self, form: &str) -> Option<&Row> {
        let form = parse_form(form)?;
        let own = form.0.eq_ignore_ascii_case(OWN);
        self.by_form.get(&form).map(|&i| &self.rows[i]).or_else(|| own.then(|| &*TOWNSFOLK))
    }

    pub fn has_plugin(&self, name: &str) -> bool {
        self.plugins.iter().any(|p| p.eq_ignore_ascii_case(name))
    }

    pub fn add(&mut self, plugin: &str, mut rows: Vec<Row>) {
        // Many workshop copies carry empty bounds; the original of the same model has them.
        let measured: HashMap<String, [f64; 6]> =
            rows.iter().filter(|r| r.has_bounds() && !r.model.is_empty()).map(|r| (r.model.to_lowercase(), r.bounds)).collect();
        let lod: Vec<String> = rows.iter().filter(|r| r.lod).map(|r| r.form.clone()).collect();
        let lod: std::collections::HashSet<&str> = lod.iter().map(String::as_str).collect();
        for row in &mut rows {
            if !row.has_bounds() {
                row.bounds = measured.get(&row.model.to_lowercase()).copied().unwrap_or_default();
            }
            if matches!(row.id.as_str(), "OilLampOn" | "rl_Lantern_Working") {
                row.bounds[2] = 0.0; // the record puts the lowest point 13 units under the lamp's foot
            }
            row.lod |= row.parts.iter().any(|p| lod.contains(p.as_str()) || self.find(p).is_some_and(|r| r.lod));
            row.haystack = format!("{} {} {}", row.id, row.name, row.model).to_lowercase();
        }
        for row in rows {
            if let Some(key) = parse_form(&row.form) {
                self.by_form.insert(key, self.rows.len());
                self.rows.push(row);
            }
        }
        self.plugins.push(plugin.to_owned());
    }

    /// Row numbers, by editor ID.
    pub fn search(&self, filter: &Filter) -> Vec<usize> {
        let words: Vec<String> = filter.words.to_lowercase().split_whitespace().map(str::to_owned).collect();
        let mut found: Vec<usize> = (0..self.rows.len())
            .filter(|&i| {
                let row = &self.rows[i];
                filter.kind.is_none_or(|k| row.kind == k)
                    && filter.plugin.as_ref().is_none_or(|p| row.plugin().eq_ignore_ascii_case(p))
                    && (!filter.lod || row.lod)
                    && (filter.all || !row.hidden())
                    && words.iter().all(|w| w.split('|').any(|w| row.haystack.contains(w)))
            })
            .collect();
        found.sort_by_cached_key(|&i| self.rows[i].id.to_lowercase());
        found
    }
}

/// The plugins of a folder, the game's own master first.
pub fn plugins_in(dir: &Path) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| is_plugin(p)).collect();
    found.sort_by_key(|p| (!file_name(p).eq_ignore_ascii_case(MASTER), p.extension().map(|e| e.to_ascii_lowercase()) != Some("esm".into()), file_name(p).to_lowercase()));
    found
}

fn is_plugin(path: &Path) -> bool {
    path.extension().is_some_and(|e| ["esm", "esp", "esl"].iter().any(|known| e.eq_ignore_ascii_case(known)))
}

pub fn file_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// The placeable objects a plugin brings itself.
/// shortcut: its changes to objects of its masters are left out; read them too once a mod's own look of a vanilla object matters.
pub fn read_plugin(path: &Path) -> anyhow::Result<Vec<Row>> {
    let signatures: Vec<[u8; 4]> = TYPES.iter().map(|t| t.as_bytes().try_into().expect("four letters")).collect();
    let plugin = parse_plugin_file_projection_decompressed(&path.to_string_lossy(), Some("fo4".into()), &signatures).map_err(|e| anyhow::anyhow!("{e}"))?;
    let strings = if plugin.header.flags & LOCALIZED != 0 { Some(localized_strings(path, "en")) } else { None };
    let masters = &plugin.header.masters;
    let form = |id: u32| {
        let owner = masters.get((id >> 24) as usize).unwrap_or(&plugin.plugin_name);
        format!("{owner}:{:06X}", id & 0xFF_FFFF)
    };
    let mut rows = Vec::new();
    for item in &plugin.root_items {
        let ParsedItem::Record(record) = item else { continue };
        let Some(kind) = TYPES.into_iter().find(|t| *t == record.signature.as_str()) else { continue };
        if ((record.form_id >> 24) as usize) < masters.len() {
            continue;
        }
        let fields = effective_subrecords_for_record(record);
        let first = |tag: &str| fields.iter().find(|f| f.signature.as_str() == tag);
        let model = first(if kind == "ARMO" { "MOD2" } else { "MODL" }).map(zstring).unwrap_or_default();
        let marked = model.to_lowercase().contains("marker");
        rows.push(Row {
            form: form(record.form_id),
            kind,
            id: first("EDID").map(zstring).unwrap_or_default(),
            name: first("FULL").map(|f| match &strings {
                Some(strings) => word(f, 0).and_then(|id| strings.get(&id).cloned()).unwrap_or_default(),
                None => zstring(f),
            }).unwrap_or_default(),
            bounds: first("OBND").filter(|f| f.data.len() >= 12).map_or([0.0; 6], |f| {
                std::array::from_fn(|i| f64::from(i16::from_le_bytes([f.data[2 * i], f.data[2 * i + 1]])))
            }),
            lod: matches!(kind, "STAT" | "SCOL") && record.flags & HAS_DISTANT_LOD != 0,
            // The spots where people lean, sweep or warm their hands are furniture with the model of a marker, which the game never shows.
            marker: matches!(kind, "STAT" | "FURN") && record.flags & MARKER != 0 || !matches!(kind, "FURN" | "IDLM") && marked,
            unique: kind == "NPC_" && first("ACBS").and_then(|f| word(f, 0)).unwrap_or(0) & NPC_UNIQUE != 0,
            leveled: kind == "NPC_" && (first("TPLT").is_some() || first("TPTA").is_some()),
            shadow: kind == "LIGH" && first("DATA").and_then(|f| word(f, 12)).unwrap_or(0) & LIGHT_SHADOWS != 0,
            parts: if kind == "SCOL" { fields.iter().filter(|f| f.signature.as_str() == "ONAM").filter_map(|f| word(f, 0)).map(form).collect() } else { Vec::new() },
            model,
            haystack: String::new(),
        });
    }
    Ok(rows)
}

fn zstring(field: &ParsedSubrecord) -> String {
    let end = field.data.iter().position(|&b| b == 0).unwrap_or(field.data.len());
    String::from_utf8_lossy(&field.data[..end]).into_owned()
}

fn word(field: &ParsedSubrecord, at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(field.data.get(at..at + 4)?.try_into().ok()?))
}

#[cfg(test)]
pub(crate) fn test_row(form: &str, kind: &'static str, id: &str, bounds: [f64; 6]) -> Row {
    Row { form: form.into(), kind, id: id.into(), model: format!("{id}.nif"), bounds, ..Row::default() }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn catalog() -> Catalog {
        let mut catalog = Catalog::default();
        let wall = test_row("Fallout4.esm:00000A", "STAT", "ShackWall01", [0.0, 0.0, 0.0, 8.0, 8.0, 8.0]);
        let copy = Row { model: "shackwall01.NIF".into(), ..test_row("Fallout4.esm:00000B", "STAT", "workshop_Wall", [0.0; 6]) };
        let far = Row { lod: true, ..test_row("Fallout4.esm:00000C", "STAT", "Tower", [1.0; 6]) };
        let house = Row { parts: vec![far.form.clone()], ..test_row("Fallout4.esm:00000D", "SCOL", "House", [1.0; 6]) };
        let quest = test_row("Fallout4.esm:00000E", "CONT", "MQ101Chest", [1.0; 6]);
        catalog.add(MASTER, vec![wall, copy, far, house, quest]);
        catalog
    }

    #[test]
    fn copies_take_the_bounds_and_collections_the_distance_of_what_they_are_made_of() {
        let catalog = catalog();
        assert_eq!(catalog.find("fallout4.ESM:b").unwrap().bounds[5], 8.0);
        assert!(catalog.find("Fallout4.esm:00000D").unwrap().lod);
    }

    #[test]
    fn search_needs_every_word_and_hides_what_does_not_belong() {
        let catalog = catalog();
        let ids = |filter: Filter| catalog.search(&filter).into_iter().map(|i| catalog.row(i).id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(Filter { words: "wall|tower".into(), ..Filter::default() }), ["ShackWall01", "Tower"]);
        assert_eq!(ids(Filter { words: "WALL shack".into(), all: true, ..Filter::default() }), ["ShackWall01", "workshop_Wall"]);
        assert_eq!(ids(Filter { kind: Some("CONT"), ..Filter::default() }), [""; 0]);
        assert_eq!(ids(Filter { lod: true, ..Filter::default() }), ["House", "Tower"]);
    }

    #[test]
    fn forms_are_read_as_the_game_reads_them() {
        assert_eq!(parse_form("SeventySix.ESM:1f"), Some(("seventysix.esm".into(), 0x1F)));
        for bad in ["Fallout4.esm", "Fallout4.esm:", "Fallout4.esm:0001F97C2", "Fallout4:1F", ".esm:1", "a/b.esm:1", "A.esm:+1F"] {
            assert_eq!(parse_form(bad), None, "{bad}");
        }
    }
}
