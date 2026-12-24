//! Translate Strings (NLLB via `tools/translate_nllb`) and restoring `{TargetLanguage, raw_hex}` fields from
//! the mod's shipped string tables.

use std::path::{Path, PathBuf};

use log::Level;
use mk_build::nllb::{BatchTranslator, target_codes};
use mk_build::translation::{LANGUAGE_ORDER, collect_translatable_strings, load_tables_native, restore_localized_values, translate_mod};
use mk_build::ui_translation::{mod_tables, update_mod_table};

use crate::app::ModBuilderApp;

type Emit<'a> = &'a mut (dyn FnMut(&str) + Send);

pub fn nllb_tool_dir(project_root: &Path) -> PathBuf {
    project_root.join("tools").join("translate_nllb")
}

pub fn run_translate(mod_dir: &Path, tool_dir: &Path, emit: Emit) -> Result<(), String> {
    let strings = collect_translatable_strings(mod_dir).map_err(|e| e.to_string())?;
    emit(&format!("Translating {} string(s) to {} language(s)...", strings.len(), LANGUAGE_ORDER.len()));
    let translator = BatchTranslator::run(tool_dir, &strings, &target_codes(&LANGUAGE_ORDER))?;
    let report = translate_mod(mod_dir, &translator, &mut |line| emit(line)).map_err(|e| e.to_string())?;
    emit(&format!(
        "Translation done — {} record(s) translated, {} skipped, {} error(s)",
        report.translated,
        report.skipped,
        report.errors.len()
    ));
    emit("Use 'Build ESP' in the Deploy tab to rebuild with localized strings.");
    Ok(())
}

/// Every UI table of the mod (`translations/<Table>.state.json`), each written beside its `<Table>_en.txt`.
pub fn run_translate_ui(mod_dir: &Path, tool_dir: &Path, emit: Emit) -> Result<(), String> {
    let tables = mod_tables(mod_dir);
    if tables.is_empty() {
        return Err("No UI tables: the mod has no translations/<Table>.state.json (start one with `modkit mod translate-ui`).".into());
    }
    for (table, out) in tables {
        emit(&format!("Translating UI table {table} into {out}..."));
        let (keys, reports) = update_mod_table(mod_dir, &table, &out, false, tool_dir)?;
        let translated: usize = reports.iter().map(|r| r.translated).sum();
        let failed: usize = reports.iter().map(|r| r.failed.len()).sum();
        emit(&format!("{table}: {keys} key(s), {translated} line(s) translated, {failed} left in English"));
    }
    emit("Rebuild the plugin to stage the tables into F4SE/Plugins.");
    Ok(())
}

pub fn run_restore(mod_dir: &Path, emit: Emit) -> Result<(), String> {
    let report = restore_localized_values(mod_dir, None, &load_tables_native, &mut |line| emit(line));
    if let Some(error) = report.errors.first() {
        return Err(error.clone());
    }
    emit(&format!(
        "Restored {} field(s) in {} record(s) from {} language(s); {} unresolved",
        report.fields, report.records, report.languages, report.unresolved
    ));
    Ok(())
}

impl ModBuilderApp {
    pub fn on_utils_translate(&mut self) {
        let Some(mod_dir) = self.selected_mod_dir() else { return };
        let tool_dir = nllb_tool_dir(&self.project_root);
        if !tool_dir.join("pyproject.toml").is_file() {
            self.log(Level::Error, format!("Translation tool not found: {}", tool_dir.display()));
            return;
        }
        let description = format!("Starting translation for {}...", self.selected_mod());
        self.run_fn(Box::new(move |emit| run_translate(&mod_dir, &tool_dir, emit)), None, &description);
    }

    pub fn on_utils_translate_ui(&mut self) {
        let Some(mod_dir) = self.selected_mod_dir() else { return };
        let tool_dir = nllb_tool_dir(&self.project_root);
        let description = format!("Translating UI text for {}...", self.selected_mod());
        self.run_fn(Box::new(move |emit| run_translate_ui(&mod_dir, &tool_dir, emit)), None, &description);
    }

    pub fn on_utils_restore_localized(&mut self) {
        let Some(mod_dir) = self.selected_mod_dir() else { return };
        let description = format!("Restoring localized values for {}", self.selected_mod());
        self.run_fn(Box::new(move |emit| run_restore(&mod_dir, emit)), None, &description);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::ModEntry;
    use crate::mod_info::ModKind;

    #[test]
    fn translate_without_the_tool_logs_and_starts_no_job() {
        let tmp = tempfile::tempdir().unwrap();
        let mut app = ModBuilderApp::blank(tmp.path().to_path_buf(), None);
        app.mods = vec![ModEntry { name: "B21_A".into(), kind: ModKind::Mod, deployed: false }];
        app.release_active = true;
        app.on_utils_translate();
        assert!(!app.running);
        let (level, message) = app.release_log.last().unwrap();
        assert_eq!(*level, Level::Error);
        assert!(message.starts_with("Translation tool not found:"), "{message}");
    }
}
