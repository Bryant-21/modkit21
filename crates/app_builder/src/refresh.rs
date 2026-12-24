use std::fs;
use std::path::Path;

use mk_build::archive_plan::discover_mod_archives;
use mk_build::native_release::NativeProject;
use mk_core::game_profiles::get_profile;

use crate::app::{ModBuilderApp, ModEntry};
use crate::mod_info::{
    ModKind, XSE_COLOR, fmt_size, mod_kind, plugin_ext, plugin_text_color, plugin_type_label, read_ignored_mods,
    read_mod_game, xse_name_for, xse_plugin_label,
};
use crate::mod_settings;
use crate::release_metadata::read_mod_version;

fn file_size(path: &Path) -> u64 {
    fs::metadata(path).map(|m| m.len()).unwrap_or(0)
}

/// The `.game` file's profile display name (or raw id); `None` without a file or with a blank one.
fn game_label(mod_dir: &Path) -> Option<String> {
    let id = fs::read_to_string(mod_dir.join(".game")).ok()?.trim().to_string();
    let label = get_profile(&id).map_or(id, |p| p.display_name.to_string());
    (!label.is_empty()).then_some(label)
}

pub(crate) fn has_strings_files(mod_dir: &Path) -> bool {
    fs::read_dir(mod_dir.join("Strings")).into_iter().flatten().flatten().any(|entry| {
        let name = entry.file_name().to_string_lossy().to_uppercase();
        [".STRINGS", ".DLSTRINGS", ".ILSTRINGS"].iter().any(|ext| name.ends_with(ext))
    })
}

impl ModBuilderApp {
    /// Rescans `mods/` (sorted, dot folders skipped) and keeps the selection by (name, kind).
    pub fn refresh_mods(&mut self) {
        let old_key = self.selected_entry().map(|e| (e.name.clone(), e.kind));
        let mut names: Vec<String> = fs::read_dir(&self.mods_dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|entry| entry.path().is_dir())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| !name.starts_with('.'))
            .collect();
        names.sort();
        self.mods = names
            .into_iter()
            .map(|name| ModEntry { kind: mod_kind(&self.mods_dir.join(&name)), name, deployed: false })
            .collect();
        self.refresh_mod_display(false);
        self.refresh_deployed_state();
        self.mod_ignored = read_ignored_mods(&self.mods_dir);
        self.selected = old_key
            .and_then(|(name, kind)| self.mods.iter().position(|e| e.name == name && e.kind == kind))
            .unwrap_or(0);
        self.on_mod_changed();
    }

    /// Selector label and colour per mod, computed here so drawing never touches the disk.
    pub fn refresh_mod_display(&mut self, selected_only: bool) {
        if !selected_only {
            self.mod_display.clear();
        }
        let indices: Vec<usize> = if selected_only { vec![self.selected] } else { (0..self.mods.len()).collect() };
        for idx in indices {
            let Some(entry) = self.mods.get(idx) else { continue };
            let mod_dir = self.mods_dir.join(&entry.name);
            let metadata = if entry.kind.has_xse() {
                (xse_plugin_label(&mod_dir, entry.kind), XSE_COLOR)
            } else {
                let mut label = plugin_type_label(&mod_dir, &entry.name);
                if mod_settings::load(&mod_dir).verified_creation {
                    label.push_str(", Verified");
                }
                (label, plugin_text_color(&mod_dir))
            };
            self.mod_display.insert(entry.name.clone(), metadata);
        }
    }

    pub fn refresh_deployed_state(&mut self) {
        let active = self.active_game();
        let deployed: Vec<bool> = self
            .mods
            .iter()
            .map(|entry| {
                let mod_dir = self.mods_dir.join(&entry.name);
                let data_dir = self.game_data_path_for_game(&read_mod_game(&mod_dir, &active));
                crate::mod_info::is_mod_deployed(&mod_dir, &entry.name, entry.kind, data_dir.as_deref())
            })
            .collect();
        for (entry, deployed) in self.mods.iter_mut().zip(deployed) {
            entry.deployed = deployed;
        }
    }

    pub fn on_mod_changed(&mut self) {
        let Some(entry) = self.selected_entry().cloned() else {
            self.info_text = "No mod selected".into();
            return;
        };
        self.load_mod_settings();
        let mod_dir = self.mods_dir.join(&entry.name);
        self.next_version.clear();
        if entry.kind == ModKind::Xse {
            self.on_mod_changed_xse(&entry.name, &mod_dir);
            return;
        }
        self.current_mod_version = read_mod_version(&mod_dir);
        self.release_version = self.current_mod_version.clone();
        if entry.kind == ModKind::Combined {
            self.load_native_versions(&mod_dir);
        }
        self.release_notes.clear();
        let ext = plugin_ext(&mod_dir);
        let plugin = mod_dir.join(format!("{}.{ext}", entry.name));
        let has_scripts = mod_dir.join("Scripts").join("Source").join("User").is_dir() || mod_dir.join("scripts").is_dir();

        let mut parts = vec![entry.name.clone()];
        parts.extend(game_label(&mod_dir));
        if self.ms.verified_creation {
            parts.push("Verified Creation".into());
        }
        if !self.current_mod_version.is_empty() {
            parts.push(format!("Version: {}", self.current_mod_version));
        }
        if mod_dir.join("yaml").is_dir() {
            parts.push("YAML".into());
        }
        if plugin.is_file() {
            parts.push(format!("{}: {}", ext.to_uppercase(), fmt_size(file_size(&plugin))));
        } else {
            parts.push("Plugin: not built".into());
        }
        if has_scripts {
            parts.push("Scripts: yes".into());
        }
        if mod_dir.join("data").is_dir() {
            parts.push("Loose data".into());
        }
        for archive in discover_mod_archives(&mod_dir, &entry.name, &[".ba2", ".bsa"]).unwrap_or_default() {
            let name = archive.file_name().unwrap_or_default().to_string_lossy();
            parts.push(format!("{name}: {}", fmt_size(file_size(&archive))));
        }
        self.info_text = parts.join(" | ");

        if has_strings_files(&mod_dir) {
            self.ms.release_localize = true;
        }
    }

    /// The extender plugin's version is the release version.
    fn load_native_versions(&mut self, mod_dir: &Path) {
        if let Ok(project) = NativeProject::detect(mod_dir) {
            self.release_version = project.version.clone();
            self.current_mod_version = project.version;
        }
    }

    fn on_mod_changed_xse(&mut self, name: &str, mod_dir: &Path) {
        self.current_mod_version.clear();
        self.release_version.clear();
        self.load_native_versions(mod_dir);
        self.release_notes.clear();
        let xse = xse_name_for(mod_dir);
        let dll = mod_dir.join(xse).join("Plugins").join(format!("{name}.dll"));
        let mut parts = vec![format!("{name} [{xse} src]")];
        parts.extend(game_label(mod_dir));
        if dll.is_file() {
            parts.push(format!("DLL: {}", fmt_size(file_size(&dll))));
        } else {
            parts.push("DLL: not built".into());
        }
        if mod_dir.join("xmake.lua").is_file() {
            parts.push("Build: xmake".into());
        } else if mod_dir.join("CMakeLists.txt").is_file() {
            parts.push("Build: cmake".into());
        }
        self.info_text = parts.join(" | ");
    }
}

#[cfg(test)]
mod tests {
    use crate::app::ModBuilderApp;
    use crate::mod_info::ModKind;
    use std::fs;

    #[test]
    fn refresh_keeps_selection_and_builds_info_line() {
        let tmp = tempfile::tempdir().unwrap();
        let mods = tmp.path().join("mods");
        for name in ["B21_B", "B21_A", ".hidden"] {
            fs::create_dir_all(mods.join(name).join("yaml")).unwrap();
        }
        fs::write(mods.join("B21_B").join("yaml").join("plugin.yaml"), "header: {}\n").unwrap();
        fs::write(mods.join("B21_B").join(".game"), "fo4\n").unwrap();
        fs::write(mods.join("B21_B").join(".version"), "1.2.0").unwrap();
        fs::write(mods.join("B21_B").join("B21_B.esp"), [0u8; 2048]).unwrap();
        fs::write(mods.join(".ignore"), "/B21_A/\n").unwrap();
        let mut app = ModBuilderApp::new(tmp.path().to_path_buf(), None);
        assert_eq!(app.mods.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), ["B21_A", "B21_B"]);
        assert!(app.mod_ignored.contains("B21_A"));
        app.selected = 1;
        app.refresh_mods();
        assert_eq!(app.selected_mod(), "B21_B");
        assert_eq!(app.selected_kind(), ModKind::Mod);
        assert!(app.info_text.starts_with("B21_B | Fallout 4 | Version: 1.2.0 | YAML | ESP: "), "{}", app.info_text);
        assert_eq!(app.release_version, "1.2.0");
        assert!(app.mod_display.contains_key("B21_A"));
        fs::remove_dir_all(mods.join("B21_B")).unwrap();
        app.refresh_mods();
        assert_eq!(app.selected_mod(), "B21_A");
    }
}
