use dear_app::imgui::{TableColumnFlags, Ui};

use super::deploy::tooltip_disabled;
use crate::actions::git::GitAction;
use crate::actions::plugin_tags::TagAction;
use crate::app::ModBuilderApp;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UtilAction {
    Previs,
    AnimData,
    NativeAnimData,
    Archlist,
    LipFuz,
    Xwm,
    Translate,
    TranslateUi,
    RestoreLocalized,
    ExportDialogue,
    Convert(&'static str),
    Tag(TagAction),
    Git(GitAction),
}

pub struct UtilButton {
    pub label: &'static str,
    pub enabled: bool,
    pub tooltip: String,
    pub action: UtilAction,
}

const NEEDS_CK: &str = "requires Creation Kit.\nSet the Fallout 4 path in Settings → Paths.";
const NO_REPO: &str = "This mod does not have a local Git repository yet.";

fn button(label: &'static str, enabled: bool, tooltip: impl Into<String>, action: UtilAction) -> UtilButton {
    UtilButton { label, enabled, tooltip: tooltip.into(), action }
}

pub fn columns(app: &ModBuilderApp) -> [(&'static str, Vec<UtilButton>); 4] {
    let is_fo4 = app.mod_game() == "fo4";
    let has_ck = app.has_creation_kit();
    let has_git = app.selected_mod_has_git_repo();
    let ui_tables = app.selected_mod_dir().map(|dir| mk_build::ui_translation::mod_tables(&dir)).unwrap_or_default();
    let base = !app.running && !app.mods.is_empty();
    let ck = base && is_fo4 && has_ck;
    let ck_tip = |what: &str, ok: &str| -> String {
        if !is_fo4 {
            format!("{what} is only available for Fallout 4 mods.")
        } else if !has_ck {
            format!("{what} {NEEDS_CK}")
        } else {
            ok.to_string()
        }
    };
    let git_tip = |ok: &str| if has_git { ok.to_string() } else { NO_REPO.to_string() };
    let archlist_tip = if app.mods.is_empty() {
        "Select a mod first."
    } else if app.running {
        "Wait for the current operation to finish."
    } else {
        "Build a Data-relative .archlist for the selected mod's loose files.\n\
         Includes data/ (including compiled Scripts/.pex), Meshes/ (.hkx only),\nand Strings/."
    };
    let tools = vec![
        button(
            "Generate PreVis##utils_previs",
            ck,
            ck_tip(
                "PreVis generation",
                "Generate precombined meshes and previsibility data via Creation Kit.\n\
                 Output goes to data/Meshes/PreCombined/ and data/Vis/.",
            ),
            UtilAction::Previs,
        ),
        button(
            "Generate Anim Data##utils_anim_data",
            ck,
            ck_tip(
                "Anim data generation",
                "Generate animation info data via Creation Kit (-GenerateAnimInfo).\nOutput goes to data/ inside the mod folder.",
            ),
            UtilAction::AnimData,
        ),
        button(
            "Native Anim Data##utils_native_anim",
            base && is_fo4,
            if is_fo4 {
                "Generate AnimTextData without Creation Kit (native CK-free generator).\n\
                 Writes the AnimationFileData bucket into data/Meshes/AnimTextData.\n\
                 Resolves clips against the mod's meshes first (overrides win), then\n\
                 the FO4 base meshes (Settings → Paths → extracted_dir) for weapon/\n\
                 character subgraphs that reference base-game behaviors."
            } else {
                "Anim data generation is only available for Fallout 4 mods."
            },
            UtilAction::NativeAnimData,
        ),
        button("Build Archlist##utils_archlist", base, archlist_tip, UtilAction::Archlist),
        button(
            "Create LIP/FUZ##utils_lip_fuz",
            base && is_fo4,
            if is_fo4 {
                "Generate LIP sync + FUZ archives from voice WAVs.\nRequires dialogue transcript text in YAML responses."
            } else {
                "LIP/FUZ generation is only available for Fallout 4 mods"
            },
            UtilAction::LipFuz,
        ),
        button(
            "Create XWM##utils_xwm",
            base && is_fo4,
            "Convert non-voice WAV sound effects to XWM format.\nWAV files with loop points or cue markers are kept as-is.",
            UtilAction::Xwm,
        ),
    ];
    let text = vec![
        button(
            "Translate Strings##utils_translate",
            base,
            "Auto-translate all Name/Description fields to 11 languages using NLLB-200.\n\
             Sets the Localized flag in plugin.yaml. Use 'Build ESP' in Deploy tab after translating.",
            UtilAction::Translate,
        ),
        button(
            "Translate UI Text##utils_translate_ui",
            base && !ui_tables.is_empty(),
            if ui_tables.is_empty() {
                "Translate a native mod's UI text tables (<Table>_<language>.txt).
                 This mod has none: start one with `modkit mod translate-ui <mod> --table <Table>`."
                    .to_string()
            } else {
                format!(
                    "Collect the mod's translations::Text strings and machine-translate new or changed lines
                     to every Fallout 4 language using NLLB-200. Hand edits are kept.
                     Tables: {}.
Rebuild the plugin afterwards to stage them into F4SE/Plugins.",
                    ui_tables.iter().map(|(table, dir)| format!("{table} ({dir})")).collect::<Vec<_>>().join(", ")
                )
            },
            UtilAction::TranslateUi,
        ),
        button(
            "Restore Localized##utils_restore_localized",
            base,
            "Turn {TargetLanguage, raw_hex} fields back into Values blocks\nusing the mod's shipped string tables.",
            UtilAction::RestoreLocalized,
        ),
        button(
            "Export Dialogue##utils_dialogue",
            ck,
            ck_tip("Dialogue export", "Export dialogue lines for this mod to dialogue_export.txt\nvia Creation Kit (-ExportDialogue)."),
            UtilAction::ExportDialogue,
        ),
    ];
    let plugin = vec![
        button(
            "Convert to ESP##utils_convert_esp",
            base,
            "Rewrite plugin.yaml as .esp and clear the LightPlugin flag.",
            UtilAction::Convert("esp"),
        ),
        button(
            "Convert to ESL##utils_convert_esl",
            base,
            "Rewrite plugin.yaml as .esl and add the LightPlugin flag.",
            UtilAction::Convert("esl"),
        ),
        button(
            "Convert to ESM##utils_convert_esm",
            base,
            "Rewrite plugin.yaml as .esm and clear the LightPlugin flag.",
            UtilAction::Convert("esm"),
        ),
        button(
            "Tag as Light##utils_tag_light",
            base,
            "Add the LightPlugin flag to the selected .esp plugin without changing its extension.",
            UtilAction::Tag(TagAction::TagLight),
        ),
        button(
            "Remove Light Tag##utils_remove_light_tag",
            base,
            "Remove the LightPlugin flag from the selected plugin without changing its extension.",
            UtilAction::Tag(TagAction::RemoveLight),
        ),
        button(
            "Tag as Master##utils_tag_master",
            base,
            "Add the MasterFile flag to the selected plugin without changing its extension.",
            UtilAction::Tag(TagAction::TagMaster),
        ),
        button(
            "Remove Master Flag##utils_remove_master_flag",
            base,
            "Remove the MasterFile flag from the selected plugin without changing its extension.",
            UtilAction::Tag(TagAction::RemoveMaster),
        ),
    ];
    let git = vec![
        button(
            "Create Git##utils_git_create",
            base && !has_git,
            if has_git { "This mod already has a local Git repository." } else { "Initialize a git repo for this mod and push to Gitea." },
            UtilAction::Git(GitAction::Create),
        ),
        button(
            "Commit to Git##utils_git_commit",
            base && has_git,
            git_tip("Stage all local changes, create an automatic commit, and push it to origin."),
            UtilAction::Git(GitAction::Commit),
        ),
        button(
            "Pull From Git##utils_git_pull",
            base && has_git,
            git_tip("Pull the latest remote changes into this mod repository (fast-forward only)."),
            UtilAction::Git(GitAction::Pull),
        ),
        button(
            "Checkout from Git##utils_git_checkout",
            base && has_git,
            git_tip("Discard all local tracked and untracked changes in this mod repository."),
            UtilAction::Git(GitAction::Checkout),
        ),
        button(
            "Prune LFS Cache##utils_git_prune_lfs",
            base && has_git,
            git_tip(
                "Delete local Git LFS copies of files Gitea already stores (git lfs prune --force --verify-remote).\n\
                 Checked-out files stay; restoring other versions re-downloads them.",
            ),
            UtilAction::Git(GitAction::PruneLfs),
        ),
    ];
    [("Tools", tools), ("Text", text), ("Plugin", plugin), ("Git", git)]
}

impl ModBuilderApp {
    pub fn run_util(&mut self, action: UtilAction) {
        match action {
            UtilAction::Previs => self.on_utils_previs(),
            UtilAction::AnimData => self.on_utils_anim_data(),
            UtilAction::NativeAnimData => self.on_utils_native_anim_data(),
            UtilAction::Archlist => self.on_utils_build_archlist(),
            UtilAction::LipFuz => self.on_utils_audio(true, false),
            UtilAction::Xwm => self.on_utils_audio(false, true),
            UtilAction::Translate => self.on_utils_translate(),
            UtilAction::TranslateUi => self.on_utils_translate_ui(),
            UtilAction::RestoreLocalized => self.on_utils_restore_localized(),
            UtilAction::ExportDialogue => self.on_utils_export_dialogue(),
            UtilAction::Convert(ext) => self.on_utils_convert_plugin_type(ext),
            UtilAction::Tag(tag) => self.on_utils_tag(tag),
            UtilAction::Git(git) => self.on_git(git),
        }
    }
}

pub fn draw(app: &mut ModBuilderApp, ui: &Ui) {
    let columns = columns(app);
    let mut clicked = None;
    if let Some(_table) = ui.begin_table("##utils_cols", columns.len()) {
        for (name, _) in &columns {
            ui.table_setup_column_stretch_weight(name, TableColumnFlags::NONE, 1.0);
        }
        ui.table_next_row();
        for (index, (_, buttons)) in columns.iter().enumerate() {
            ui.table_set_column_index(index);
            for b in buttons {
                let disabled = ui.begin_disabled_with_cond(!b.enabled);
                if ui.button_with_size(b.label, [-1.0, 0.0]) {
                    clicked = Some(b.action);
                }
                tooltip_disabled(ui, &b.tooltip);
                drop(disabled);
            }
        }
    }
    if let Some(action) = clicked {
        app.run_util(action);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::ModEntry;
    use crate::mod_info::ModKind;
    use std::collections::HashSet;

    #[test]
    fn utils_tab_buttons_have_unique_imgui_ids() {
        let tmp = tempfile::tempdir().unwrap();
        let app = ModBuilderApp::blank(tmp.path().to_path_buf(), None);
        let ids: Vec<&str> = columns(&app).iter().flat_map(|(_, b)| b.iter().map(|b| b.label.split_once("##").map_or(b.label, |p| p.1))).collect();
        let unique: HashSet<&str> = ids.iter().copied().collect();
        assert_eq!(unique.len(), ids.len(), "{ids:?}");
    }

    #[test]
    fn utils_buttons_follow_mod_state() {
        let tmp = tempfile::tempdir().unwrap();
        let mut app = ModBuilderApp::blank(tmp.path().to_path_buf(), None);
        let enabled = |app: &ModBuilderApp, id: &str| {
            columns(app).into_iter().flat_map(|(_, b)| b).find(|b| b.label.ends_with(id)).unwrap().enabled
        };
        assert!(!enabled(&app, "##utils_archlist"));
        app.mods = vec![ModEntry { name: "B21_A".into(), kind: ModKind::Mod, deployed: false }];
        assert!(enabled(&app, "##utils_archlist"));
        assert!(enabled(&app, "##utils_git_create") && !enabled(&app, "##utils_git_commit"));
        std::fs::create_dir_all(tmp.path().join("mods/B21_A/.git")).unwrap();
        assert!(!enabled(&app, "##utils_git_create") && enabled(&app, "##utils_git_commit"));
        assert!(!enabled(&app, "##utils_previs"), "no Creation Kit configured");
        assert!(!enabled(&app, "##utils_translate_ui"), "no UI tables");
        std::fs::create_dir_all(tmp.path().join("mods/B21_A/translations")).unwrap();
        std::fs::write(tmp.path().join("mods/B21_A/translations/B21_A.state.json"), "{}").unwrap();
        assert!(enabled(&app, "##utils_translate_ui"));
    }
}
