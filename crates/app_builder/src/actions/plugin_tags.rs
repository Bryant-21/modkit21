use std::path::Path;

use log::Level;

use crate::app::ModBuilderApp;
use crate::mod_info::{PLUGIN_TYPES, plugin_ext};
use crate::plugin_edit::{LIGHT, MASTER, set_plugin_header_flags, set_plugin_type_files};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TagAction {
    TagLight,
    RemoveLight,
    TagMaster,
    RemoveMaster,
}

impl TagAction {
    fn description(self, name: &str) -> String {
        match self {
            TagAction::TagLight => format!("Tagging {name} as light"),
            TagAction::RemoveLight => format!("Removing light tag from {name}"),
            TagAction::TagMaster => format!("Tagging {name} as master"),
            TagAction::RemoveMaster => format!("Removing master flag from {name}"),
        }
    }
}

pub fn apply_tag(mod_dir: &Path, action: TagAction) -> Result<String, String> {
    let ext = plugin_ext(mod_dir);
    Ok(match action {
        TagAction::TagLight if ext == "esm" => "Tag as Light skipped — .esm plugins do not support the LightPlugin flag.".into(),
        TagAction::TagLight if ext == "esl" => "Tag as Light skipped — .esl plugins already carry the LightPlugin flag.".into(),
        TagAction::TagLight => {
            set_plugin_header_flags(mod_dir, &[LIGHT], &[])?;
            "Tagged the selected .esp as a light plugin.".into()
        }
        TagAction::RemoveLight if ext == "esl" => {
            "Remove Light Tag skipped - convert the plugin to .esp before clearing LightPlugin.".into()
        }
        TagAction::RemoveLight => {
            set_plugin_header_flags(mod_dir, &[], &[LIGHT])?;
            "Removed the LightPlugin flag from the selected plugin.".into()
        }
        TagAction::TagMaster => {
            set_plugin_header_flags(mod_dir, &[MASTER], &[])?;
            "Tagged the selected plugin as a master.".into()
        }
        TagAction::RemoveMaster => {
            set_plugin_header_flags(mod_dir, &[], &[MASTER])?;
            "Removed the MasterFile flag from the selected plugin.".into()
        }
    })
}

pub fn convert_plugin_type(mod_dir: &Path, name: &str, new_ext: &str) -> Result<String, String> {
    let cur_ext = plugin_ext(mod_dir);
    let needs_light = new_ext == "esl";
    set_plugin_type_files(mod_dir, new_ext, needs_light)?;
    Ok(format!(
        "Converted {name} from .{cur_ext} to .{new_ext}{}. Rebuild the plugin to materialize the new extension.",
        if needs_light { " with LightPlugin flag" } else { "" }
    ))
}

impl ModBuilderApp {
    pub fn on_utils_tag(&mut self, action: TagAction) {
        let Some(mod_dir) = self.selected_mod_dir() else { return };
        let description = action.description(self.selected_mod());
        self.run_fn(
            Box::new(move |emit| {
                emit(&apply_tag(&mod_dir, action)?);
                Ok(())
            }),
            None,
            &description,
        );
    }

    pub fn on_utils_convert_plugin_type(&mut self, new_ext: &'static str) {
        let Some(mod_dir) = self.selected_mod_dir() else { return };
        if !PLUGIN_TYPES.contains(&new_ext) {
            self.log(Level::Error, format!("Unsupported plugin type: {new_ext}"));
            return;
        }
        let name = self.selected_mod().to_string();
        let description = format!("Converting {name} to .{new_ext}");
        self.run_fn(
            Box::new(move |emit| {
                emit(&convert_plugin_type(&mod_dir, &name, new_ext)?);
                Ok(())
            }),
            None,
            &description,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugin_edit::{is_light_tagged, is_master_tagged};
    use std::fs;

    fn mod_dir(plugin: &str) -> tempfile::TempDir {
        let tmp = tempfile::tempdir().unwrap();
        fs::create_dir_all(tmp.path().join("yaml")).unwrap();
        fs::write(tmp.path().join("yaml/plugin.yaml"), format!("plugin: {plugin}\ngame: fo4\nheader:\n  flags: []\n")).unwrap();
        tmp
    }

    #[test]
    fn plugin_tags_follow_the_extension_rules() {
        let esp = mod_dir("B21_A.esp");
        assert_eq!(apply_tag(esp.path(), TagAction::TagLight).unwrap(), "Tagged the selected .esp as a light plugin.");
        assert!(is_light_tagged(esp.path()));
        apply_tag(esp.path(), TagAction::RemoveLight).unwrap();
        assert!(!is_light_tagged(esp.path()));
        apply_tag(esp.path(), TagAction::TagMaster).unwrap();
        assert!(is_master_tagged(esp.path()));
        apply_tag(esp.path(), TagAction::RemoveMaster).unwrap();
        assert!(!is_master_tagged(esp.path()));

        let esm = mod_dir("B21_A.esm");
        assert!(apply_tag(esm.path(), TagAction::TagLight).unwrap().starts_with("Tag as Light skipped — .esm"));
        assert!(!is_light_tagged(esm.path()));
    }

    #[test]
    fn convert_to_esl_adds_the_light_flag() {
        let dir = mod_dir("B21_A.esp");
        assert_eq!(
            convert_plugin_type(dir.path(), "B21_A", "esl").unwrap(),
            "Converted B21_A from .esp to .esl with LightPlugin flag. Rebuild the plugin to materialize the new extension."
        );
        assert!(is_light_tagged(dir.path()));
        assert_eq!(plugin_ext(dir.path()), "esl");
        assert!(apply_tag(dir.path(), TagAction::RemoveLight).unwrap().starts_with("Remove Light Tag skipped"));
    }
}
