//! Visible same-package source repair and retry; never rewrites declarations.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use mod_manager::controller::Controller;
use mod_manager::error::{Error, Result};
use mod_manager::fomod::{self, Evaluation, Missing};
use mod_manager::op::Op;
use mod_manager::text::fold;
use ui_kit::dear_app::imgui::{TreeNodeFlags, Ui};

use crate::section::disclosure;
use crate::ctx::Ctx;
use crate::nexus::{button, report};

const SHOWN: usize = 20;

#[derive(Default)]
pub struct InstallerRepairUi {
    cached: Option<Evaluation>,
    pub issues: Vec<Missing>,
    pub original: String,
    pub replacement: String,
    seen: BTreeMap<String, String>,
}

/// What a source binding was reviewed against.
type Guard = (usize, String, String, BTreeMap<String, BTreeSet<String>>, BTreeMap<String, Option<String>>, BTreeMap<String, String>, String);

fn guard(ctl: &Controller) -> Guard {
    let install = &ctl.state.install;
    (
        install.prepared.as_ref().map_or(0, |p| Arc::as_ptr(&p.package) as usize),
        ctl.state.profile_id.clone(),
        ctl.state.target_id.clone(),
        install.choices.clone(),
        install.install_mapping.clone(),
        install.install_additions.clone(),
        install.install_mode.clone(),
    )
}

impl InstallerRepairUi {
    pub fn sync(&mut self, ctl: &Controller, evaluation: Option<&Evaluation>) {
        if self.cached.as_ref() == evaluation {
            return;
        }
        self.cached = evaluation.cloned();
        self.issues = match (ctl.state.install.prepared.as_ref(), evaluation) {
            (Some(prepared), Some(evaluation)) => {
                fomod::missing(prepared.package.index(), evaluation, &Op::none()).unwrap_or_default()
            }
            _ => vec![],
        };
        if !self.issues.iter().any(|issue| issue.source == self.original) {
            self.original = self.issues.first().map_or_else(String::new, |issue| issue.source.clone());
            self.replacement.clear();
        }
    }

    pub fn bind(&self, ctl: &mut Controller) -> Result<()> {
        let (Some(prepared), Some(evaluation)) = (ctl.state.install.prepared.as_ref(), self.cached.clone()) else {
            return Err(Error::invalid("Prepare a package first."));
        };
        let package = prepared.package.clone();
        let mut bindings = ctl.state.install.install_repairs.clone();
        bindings.insert(fold(&self.original), self.replacement.clone());
        let expected = guard(ctl);
        ctl.submit(
            "Reviewing explicit package source binding",
            false,
            move |op| fomod::validate_repairs(package.index(), &evaluation, &bindings, op),
            move |ctl, result| {
                if guard(ctl) != expected {
                    return Err(Error::invalid("Installer choices changed during source repair. Review again."));
                }
                ctl.state.install.install_repairs = result;
                ctl.state.status =
                    "Explicit package source binding recorded. Review every destination before installing.".into();
                Ok(())
            },
        )
    }

    /// True once after the recorded repairs changed: the caller invalidates its install review.
    fn repairs_changed(&mut self, ctl: &Controller) -> bool {
        let current = &ctl.state.install.install_repairs;
        if *current == self.seen {
            return false;
        }
        self.seen = current.clone();
        true
    }

    pub fn draw(&mut self, ui: &Ui, cx: &mut Ctx<'_>, evaluation: Option<&Evaluation>) -> bool {
        self.sync(cx.ctl, evaluation);
        let changed = self.repairs_changed(cx.ctl);
        let repairs = &cx.ctl.state.install.install_repairs;
        if (self.issues.is_empty() && repairs.is_empty())
            || !disclosure(ui, "Missing source repair##mm_repair", TreeNodeFlags::DEFAULT_OPEN)
        {
            return changed;
        }
        ui.text_wrapped("Bind a missing declared file/folder to an existing payload inside this package. Authored destination names stay intact. Required-choice conflicts need corrected choices, explicit dependency input, or manual layout; no requirement is dropped automatically.");
        for issue in self.issues.iter().take(SHOWN) {
            let bound = repairs.get(&fold(&issue.source)).map_or(" (unresolved)".to_owned(), |to| format!(" -> {to}"));
            ui.text_wrapped(format!("{}{}{bound}", if issue.folder { "Folder: " } else { "File: " }, issue.source));
        }
        if self.issues.len() > SHOWN {
            ui.text_disabled(format!(
                "{} additional missing declarations; enter their exact package path below.",
                self.issues.len() - SHOWN
            ));
        }
        let labels = ["Missing declared source", "Existing package payload"];
        let width = labels.iter().map(|label| ui.calc_text_size(label)[0]).fold(0.0, f32::max);
        let inner = ui.clone_style().item_inner_spacing()[0];
        for (label, id, value) in [
            (labels[0], "##missing_declared_source", &mut self.original),
            (labels[1], "##existing_package_payload", &mut self.replacement),
        ] {
            let start = ui.cursor_pos()[0];
            ui.text(label);
            ui.same_line_with_pos(start + width + inner);
            ui.set_next_item_width(-1.0);
            ui.input_text(id, value).build();
        }
        let busy = cx.busy();
        if button(ui, "Bind missing source##mm_repair", false, !self.original.is_empty() && !self.replacement.is_empty() && !busy) {
            let bound = self.bind(cx.ctl);
            report(cx.ctl, bound);
        }
        if button(ui, "Clear source repairs##mm_repair", false, !cx.ctl.state.install.install_repairs.is_empty() && !busy) {
            cx.ctl.state.install.install_repairs.clear();
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nexus::test_support::Fixture;

    /// Two required declarations whose sources are missing.
    fn repair_package(directory: &std::path::Path) {
        std::fs::create_dir_all(directory.join("fomod")).unwrap();
        std::fs::create_dir_all(directory.join("alternative")).unwrap();
        std::fs::write(directory.join("replacement.txt"), b"generated replacement").unwrap();
        std::fs::write(directory.join("alternative").join("file.txt"), b"generated folder replacement").unwrap();
        std::fs::write(
            directory.join("fomod").join("ModuleConfig.xml"),
            r#"<config><moduleName>Repair fixture</moduleName><requiredInstallFiles><file source="missing.txt" destination="textures/"/><folder source="missing-folder" destination="meshes"/></requiredInstallFiles></config>"#,
        )
        .unwrap();
    }

    #[test]
    fn same_package_source_repairs_bind_each_missing_declaration() {
        let mut fixture = Fixture::new();
        let root = fixture.dir.path().join("repair package");
        repair_package(&root);
        fixture.ctl.prepare_install(&root, "", false, None, "").unwrap();
        fixture.settle();
        assert!(fixture.ctl.state.error.is_empty(), "{}", fixture.ctl.state.error);
        let evaluation = {
            let install = &fixture.ctl.state.install;
            let prepared = install.prepared.as_ref().unwrap();
            prepared.fomod.as_ref().unwrap().evaluate(&install.choices, &prepared.environment, &Op::none()).unwrap()
        };
        let mut repair = InstallerRepairUi::default();
        repair.sync(&fixture.ctl, Some(&evaluation));
        let sources: BTreeSet<&str> = repair.issues.iter().map(|issue| issue.source.as_str()).collect();
        assert_eq!(sources, BTreeSet::from(["missing.txt", "missing-folder"]));
        for (original, replacement) in [("missing.txt", "replacement.txt"), ("missing-folder", "alternative")] {
            repair.original = original.into();
            repair.replacement = replacement.into();
            repair.bind(&mut fixture.ctl).unwrap();
            fixture.settle();
            assert!(fixture.ctl.state.error.is_empty(), "{}", fixture.ctl.state.error);
        }
        let expected = BTreeMap::from([
            ("missing.txt".to_owned(), "replacement.txt".to_owned()),
            ("missing-folder".to_owned(), "alternative".to_owned()),
        ]);
        assert_eq!(fixture.ctl.state.install.install_repairs, expected);
        assert!(fixture.ctl.state.status.starts_with("Explicit package source binding recorded"));
    }

    #[test]
    fn repair_changes_are_reported_once() {
        let mut fixture = Fixture::new();
        let mut repair = InstallerRepairUi::default();
        assert!(!repair.repairs_changed(&fixture.ctl));
        fixture.ctl.state.install.install_repairs.insert("a.esp".into(), "b.esp".into());
        assert!(repair.repairs_changed(&fixture.ctl));
        assert!(!repair.repairs_changed(&fixture.ctl));
        fixture.ctl.state.install.install_repairs.clear();
        assert!(repair.repairs_changed(&fixture.ctl));
    }
}
