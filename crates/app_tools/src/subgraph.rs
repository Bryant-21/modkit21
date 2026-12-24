//! SubGraph Maker: rewrites rows of the bundled `SubGraphData_*.txt` tables into additive overlay files under
//! `<resource parent>/output/subgraph`.

use std::path::{Path, PathBuf};

use mk_core::paths::AppPaths;
use serde_json::{Value, json};
use tool_window::ToolWindow;
use ui_kit::dear_app::imgui::Ui;

use crate::common::{Batch, Outcome, run_or_cancel};

pub const RESOURCE_FILES: [(&str, &str); 3] = [
    ("Human", "SubGraphData_HumanRaceSubGraphData.txt"),
    ("PowerArmor", "SubGraphData_PowerArmorRace.txt"),
    ("SuperMutant", "SubGraphData_SuperMutantRace.txt"),
];

fn split_csv(s: &str) -> Vec<String> {
    s.split(',').map(str::trim).filter(|p| !p.is_empty()).map(str::to_owned).collect()
}

/// The rewrite for one TSV row (column 3 = animation keywords, column 5 = folders).
#[derive(Debug, Clone)]
pub struct Rewrite {
    pub target_anim: String,
    pub new_anim: String,
    pub target_folder: String,
    pub new_folder: String,
    /// Add the new folder before each match (on) or replace the matched segment (off).
    pub prepend: bool,
}

/// `Some(new line)` when the row matched both a keyword and a folder segment.
pub fn process_line(line: &str, rw: &Rewrite) -> Option<String> {
    if line.trim().is_empty() {
        return None;
    }
    let (core, newline) = if let Some(c) = line.strip_suffix("\r\n") {
        (c, "\r\n")
    } else if let Some(c) = line.strip_suffix('\n') {
        (c, "\n")
    } else {
        (line, "")
    };
    let mut cols: Vec<String> = core.split('\t').map(str::to_owned).collect();
    if cols.len() < 6 {
        return None;
    }
    let anim_tokens = split_csv(&cols[3]);
    let anim_targets = split_csv(&rw.target_anim);
    if anim_targets.is_empty() || !anim_tokens.iter().any(|t| anim_targets.contains(t)) {
        return None;
    }
    let mut folders = split_csv(&cols[5]);
    let folder_targets = split_csv(&rw.target_folder);
    let segments = |entry: &str| entry.replace('/', "\\").split('\\').map(str::to_owned).collect::<Vec<_>>();
    let matches: Vec<(usize, usize)> = folders
        .iter()
        .enumerate()
        .filter_map(|(i, entry)| segments(entry).iter().position(|s| folder_targets.contains(s)).map(|s| (i, s)))
        .collect();
    if matches.is_empty() {
        return None;
    }
    cols[3] = anim_tokens.iter().map(|t| if anim_targets.contains(t) { rw.new_anim.as_str() } else { t }).collect::<Vec<_>>().join(", ");
    let rewritten = |entry: &str, seg: usize| {
        let mut parts = segments(entry);
        parts[seg] = rw.new_folder.clone();
        parts.join("\\")
    };
    if rw.prepend {
        let mut offset = 0;
        for (idx, seg) in matches {
            let real = idx + offset;
            let new_entry = rewritten(&folders[real], seg);
            if real == 0 || folders[real - 1] != new_entry {
                folders.insert(real, new_entry);
                offset += 1;
            }
        }
    } else {
        for (idx, seg) in matches {
            folders[idx] = rewritten(&folders[idx], seg);
        }
    }
    cols[5] = folders.join(", ");
    Some(cols.join("\t") + newline)
}

/// UTF-8 (cp1252-ish fallback), universal newlines turned into `\n`.
fn read_lines(path: &Path) -> std::io::Result<Vec<String>> {
    let bytes = std::fs::read(path)?;
    // shortcut: Latin-1 stands in for cp1252 (differs only in 0x80-0x9F); the bundled tables are ASCII.
    let text = String::from_utf8(bytes).unwrap_or_else(|e| e.into_bytes().iter().map(|&b| b as char).collect());
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    Ok(text.split_inclusive('\n').map(str::to_owned).collect())
}

/// Runs the rewrite for each race over `resource_dir`; returns the result lines and the output folder.
pub fn make_subgraphs(resource_dir: &Path, races: &[&str], rw: &Rewrite, mut each: impl FnMut(usize, usize, &str) -> bool) -> (Vec<String>, PathBuf) {
    let out_dir = resource_dir.parent().unwrap_or(resource_dir).join("output").join("subgraph");
    let _ = std::fs::create_dir_all(&out_dir);
    let mut results = Vec::new();
    for (idx, race) in races.iter().enumerate() {
        let Some((_, filename)) = RESOURCE_FILES.iter().find(|(r, _)| r == race) else { continue };
        let in_path = resource_dir.join(filename);
        let Ok(lines) = read_lines(&in_path) else {
            each(idx + 1, races.len(), &format!("Missing: {filename}"));
            results.push(format!("{filename}: MISSING"));
            continue;
        };
        let stem = filename.trim_end_matches(".txt");
        let label = rw.new_folder.replace(',', "+").replace(' ', "");
        let out_name = format!("{stem}_{}_additive.txt", if label.is_empty() { "new" } else { &label });
        let matches: Vec<String> = lines.iter().skip(1).filter_map(|l| process_line(l, rw)).collect();
        if matches.is_empty() {
            results.push(format!("{filename}: no matching rows"));
        } else {
            let mut body = lines.first().cloned().unwrap_or_default();
            if !body.is_empty() && !body.ends_with('\n') {
                body.push('\n');
            }
            for m in &matches {
                body.push_str(m);
                if !m.ends_with('\n') {
                    body.push('\n');
                }
            }
            match std::fs::write(out_dir.join(&out_name), body) {
                Ok(()) => results.push(format!("{out_name}: {} entries", matches.len())),
                Err(e) => results.push(format!("{out_name}: {e}")),
            }
        }
        if !each(idx + 1, races.len(), &format!("Processed: {race}")) {
            break;
        }
    }
    (results, out_dir)
}

pub struct SubGraphMakerTool {
    target_anim: String,
    new_anim: String,
    target_folder: String,
    new_folder: String,
    prepend_mode: bool,
    human: bool,
    power_armor: bool,
    super_mutant: bool,
    resource_dir: Option<PathBuf>,
    batch: Batch,
}

impl Default for SubGraphMakerTool {
    fn default() -> Self {
        Self {
            target_anim: String::new(),
            new_anim: String::new(),
            target_folder: String::new(),
            new_folder: String::new(),
            prepend_mode: true,
            human: true,
            power_armor: false,
            super_mutant: false,
            resource_dir: None,
            batch: Batch::default(),
        }
    }
}

impl SubGraphMakerTool {
    pub fn new() -> Self {
        Self::default()
    }

    fn find_resource_dir(&self) -> Option<PathBuf> {
        if let Some(dir) = self.resource_dir.as_ref().filter(|d| d.is_dir()) {
            return Some(dir.clone());
        }
        let res = AppPaths::discover().resource_dir();
        res.join(RESOURCE_FILES[0].1).is_file().then_some(res)
    }

    pub fn start(&mut self) {
        let races: Vec<&'static str> = [(self.human, "Human"), (self.power_armor, "PowerArmor"), (self.super_mutant, "SuperMutant")]
            .into_iter()
            .filter_map(|(on, r)| on.then_some(r))
            .collect();
        let checks = [
            (races.is_empty(), "Please select at least one race."),
            (self.target_anim.trim().is_empty(), "Please enter Target Animation Keyword."),
            (self.new_anim.trim().is_empty(), "Please enter My Animation Keyword."),
            (self.target_folder.trim().is_empty(), "Please enter Target Animation Path(s)."),
            (self.new_folder.trim().is_empty(), "Please enter My Mod Animation Path."),
        ];
        if let Some((_, msg)) = checks.iter().find(|(bad, _)| *bad) {
            self.batch.error = (*msg).into();
            return;
        }
        let rw = Rewrite {
            target_anim: self.target_anim.trim().into(),
            new_anim: self.new_anim.trim().into(),
            target_folder: self.target_folder.trim().into(),
            new_folder: self.new_folder.trim().into(),
            prepend: self.prepend_mode,
        };
        let resource_dir = self.find_resource_dir();
        self.batch.start("SubGraph", move |ctx| {
            let Some(resource_dir) = resource_dir else {
                return Ok(Outcome::error("Could not find resource/ directory with SubGraphData files."));
            };
            let (results, out_dir) = make_subgraphs(&resource_dir, &races, &rw, |d, t, m| {
                ctx.report(d as u64, t as u64, m);
                !ctx.is_cancelled()
            });
            Ok(Outcome::result(format!("Results:\n{}\nOutput: {}", results.join("\n"), out_dir.display())))
        });
    }
}

impl ToolWindow for SubGraphMakerTool {
    fn id(&self) -> &'static str {
        "subgraph_maker"
    }
    fn title(&self) -> &str {
        "SubGraph Maker"
    }
    fn description(&self) -> &str {
        "Create subgraph overlay files"
    }
    fn default_size(&self) -> [f32; 2] {
        [750.0, 500.0]
    }
    fn draw_content(&mut self, ui: &Ui) {
        self.batch.poll();
        for (label, id, value) in [
            ("Target Animation Keyword", "##target_anim", &mut self.target_anim),
            ("My Animation Keyword", "##new_anim", &mut self.new_anim),
            ("Target Animation Path(s) (CSV)", "##target_folder", &mut self.target_folder),
            ("My Mod Animation Path", "##new_folder", &mut self.new_folder),
        ] {
            ui.text(label);
            ui.set_next_item_width(-1.0);
            ui.input_text(id, value).build();
        }
        ui.separator();
        ui.checkbox("Add paths (on) or Replace (off)", &mut self.prepend_mode);
        ui.spacing();
        ui.text("Races:");
        ui.checkbox("Human", &mut self.human);
        ui.same_line();
        ui.checkbox("PowerArmor", &mut self.power_armor);
        ui.same_line();
        ui.checkbox("SuperMutant", &mut self.super_mutant);
        ui.spacing();
        ui.separator();
        if run_or_cancel(ui, &self.batch) {
            self.start();
        }
    }
    fn draw_footer(&mut self, ui: &Ui) {
        self.batch.footer(ui);
    }
    fn settings(&self) -> Value {
        json!({})
    }
    fn cleanup(&mut self) {
        self.batch.cleanup();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rw(prepend: bool) -> Rewrite {
        Rewrite { target_anim: "AnimsPistol".into(), new_anim: "MyPistol".into(), target_folder: "Pistol".into(), new_folder: "MyMod".into(), prepend }
    }

    #[test]
    fn process_line_add_and_replace() {
        let line = "a\tb\tc\tAnimsPistol, Other\td\tActors\\Character\\Pistol, Weapons/Pistol/Sub\n";
        assert_eq!(
            process_line(line, &rw(false)).unwrap(),
            "a\tb\tc\tMyPistol, Other\td\tActors\\Character\\MyMod, Weapons\\MyMod\\Sub\n"
        );
        assert_eq!(
            process_line(line, &rw(true)).unwrap(),
            "a\tb\tc\tMyPistol, Other\td\tActors\\Character\\MyMod, Actors\\Character\\Pistol, Weapons\\MyMod\\Sub, Weapons/Pistol/Sub\n"
        );
        assert_eq!(process_line("a\tb\tc\tOther\td\tPistol\n", &rw(true)), None);
        assert_eq!(process_line("a\tb\tc\tAnimsPistol\td\tRifle\n", &rw(true)), None);
        assert_eq!(process_line("short\trow\n", &rw(true)), None);
        // An identical entry right before a match is not added twice.
        assert_eq!(process_line("a\tb\tc\tAnimsPistol\td\tMyMod, Pistol", &rw(true)).unwrap(), "a\tb\tc\tMyPistol\td\tMyMod, Pistol");
    }

    #[test]
    fn writes_overlay_per_race_and_reports_missing() {
        let dir = tempfile::tempdir().unwrap();
        let res = dir.path().join("resource");
        std::fs::create_dir_all(&res).unwrap();
        std::fs::write(res.join(RESOURCE_FILES[0].1), "h1\th2\r\nx\tx\tx\tAnimsPistol\tx\tPistol\r\nx\tx\tx\tNone\tx\tPistol\r\n").unwrap();
        let (results, out) = make_subgraphs(&res, &["Human", "PowerArmor"], &rw(false), |_, _, _| true);
        assert_eq!(out, dir.path().join("output").join("subgraph"));
        assert_eq!(results, ["SubGraphData_HumanRaceSubGraphData_MyMod_additive.txt: 1 entries", "SubGraphData_PowerArmorRace.txt: MISSING"]);
        assert_eq!(
            std::fs::read_to_string(out.join("SubGraphData_HumanRaceSubGraphData_MyMod_additive.txt")).unwrap(),
            "h1\th2\nx\tx\tx\tMyPistol\tx\tMyMod\n"
        );
    }
}
