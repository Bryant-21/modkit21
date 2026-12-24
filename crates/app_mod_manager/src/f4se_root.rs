use mod_manager::controller::Controller;
use mod_manager::f4se_root_setup::Review;
use mod_manager::target_settings::Target;
use serde_json::Value;
use ui_kit::dear_app::imgui::{TreeNodeFlags, Ui};

use crate::section::disclosure;
use crate::ctx::Ctx;
use crate::nexus::{button, report};
use crate::testing::record;

/// Python truthiness of a target's F4SE status field.
pub fn flag(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
        Value::Number(n) => n.as_f64().is_some_and(|n| n != 0.0),
    }
}

#[derive(Default)]
pub struct RootSetupUi {
    pub ack: bool,
    seen: Option<Review>,
}

fn change(plan: &Review, old: bool, new: bool) -> &'static str {
    match (plan.restore, old, new) {
        (true, _, true) => "restore original",
        (true, _, false) => "remove created file",
        (false, true, _) => "replace; original backed up",
        (false, false, _) => "create",
    }
}

impl RootSetupUi {
    pub fn sync(&mut self, ctl: &Controller) {
        let plan = &ctl.state.reviews.root_setup_review;
        if *plan != self.seen {
            self.seen = plan.clone();
            self.ack = false;
        }
    }

    /// `archive`/`nxm` are the targets panel's cached archive and one-use browser link.
    pub fn details(&mut self, ui: &Ui, cx: &mut Ctx<'_>, selected: &Target, archive: &str, nxm: &mut String) {
        self.sync(cx.ctl);
        if let Some(plan) = cx.ctl.state.reviews.root_setup_review.clone() {
            ui.text(if plan.restore { "Restore original F4SE bootstrap" } else { "Review F4SE game-root bootstrap" });
            ui.text_wrapped(&selected.game_root);
            if !plan.restore && plan.files.iter().any(|(_, old, _)| old.is_some()) {
                ui.text_wrapped("Original bytes and basic metadata are retained. Full NTFS permissions/alternate streams are not preserved by this backup contract.");
            }
            if plan.files.is_empty() {
                ui.text_wrapped("Already installed: applying verifies the same setup without replacement.");
            }
            for (name, old, new) in &plan.files {
                ui.text(format!("{name} - {}", change(&plan, old.is_some(), new.is_some())));
            }
            for (name, _) in &plan.temporaries {
                ui.text_wrapped(format!("{name} - remove reviewed retained temporary"));
            }
            ui.text_wrapped("Scripts stay private. No game starts. Close all FO4/F4SE processes first.");
            if disclosure(ui, "Hashes and recovery details##mm_f4se_root", TreeNodeFlags::NONE) {
                for (name, old, new) in &plan.files {
                    ui.text(name);
                    if let Some(old) = old {
                        ui.text_wrapped(format!("Current SHA-256: {}", old.sha256));
                    }
                    if let Some(new) = new {
                        ui.text_wrapped(format!("Result SHA-256: {}", new.sha256));
                    }
                }
                for (name, info) in &plan.temporaries {
                    ui.text_wrapped(format!("{name}\nCurrent SHA-256: {}", info.sha256));
                }
                ui.text_wrapped("Only the listed bootstrap files and transaction temporaries/lock are written in the game root. Originals are retained in target-owned history. Restore refuses unrelated changes. Mod payloads and game Data are not copied.");
            }
            return;
        }
        ui.text("Recoverable game-root bootstrap");
        ui.text_wrapped("Optional standard placement for F4SE loader/runtime DLLs. Existing components are backed up. Scripts stay private and are mapped by the virtual filespace; source mods and game Data are not copied. Real FO4/F4SE boot remains unverified.");
        if button(ui, "Review root restore/recovery##mm_f4se_root", false, true) {
            cx.act(|ctl| Ok(ctl.review_target_root_setup(true)?));
        }
        if flag(&selected.f4se["managed"]) && !flag(&selected.f4se["root_setup"]) {
            ui.same_line();
            if button(ui, "Prepare matching F4SE again##mm_f4se_root", false, true) {
                let link = std::mem::take(nxm);
                cx.act(|ctl| Ok(ctl.prepare_target_f4se(archive, &link)?));
            }
        }
    }

    pub fn apply(&self, ctl: &mut Controller) -> mod_manager::error::Result<()> {
        ctl.apply_target_root_setup(self.ack)
    }

    pub fn footer(&mut self, ui: &Ui, cx: &mut Ctx<'_>) {
        self.sync(cx.ctl);
        let Some(restore) = cx.ctl.state.reviews.root_setup_review.as_ref().map(|plan| plan.restore) else { return };
        ui.checkbox("Allow the listed root-file writes with recoverable backups##mm_f4se_root", &mut self.ack);
        record(ui, "Allow the listed root-file writes with recoverable backups##mm_f4se_root");
        let label = if restore { "Apply root restore##mm_f4se_root" } else { "Apply root setup##mm_f4se_root" };
        if button(ui, label, true, self.ack) {
            let applied = self.apply(cx.ctl);
            report(cx.ctl, applied);
        }
        ui.same_line();
        if button(ui, "Cancel root review##mm_f4se_root", false, true) {
            cx.ctl.state.reviews.root_setup_review = None;
            self.ack = false;
        }
    }
}
