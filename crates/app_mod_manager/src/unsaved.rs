//! Holds Run and profile switches while the Plugins draft has unsaved changes.

use ui_kit::dear_app::imgui::Ui;

use crate::ctx::Ctx;
use crate::launcher::LauncherUi;
use crate::nav::Dialog;
use crate::nexus::report;
use crate::panes_plugins::PluginsPane;
use crate::shared::Deferred;
use crate::toolbar::button;

/// True when `action` may run now; otherwise it is held behind the save-first dialog.
pub fn proceed(cx: &mut Ctx<'_>, action: &Deferred) -> bool {
    if !cx.shared.plugins_dirty {
        return true;
    }
    cx.shared.deferred = Some((action.clone(), false));
    cx.nav.dialog = Dialog::UnsavedPlugins;
    false
}

pub fn execute(cx: &mut Ctx<'_>, launcher: &mut LauncherUi, action: Deferred) {
    if matches!(action, Deferred::Launch(_)) {
        cx.ctl.launch_overrides = cx.prefs.launch_overrides(&crate::monitors::monitors());
    }
    match action {
        Deferred::Launch(id) if cx.prefs.fast_launch => {
            let mcp = cx.prefs.disable_mcp;
            cx.act(|ctl| Ok(ctl.fast_launch(&id, mcp)?));
        }
        Deferred::Launch(id) => {
            let run = launcher.run(cx.ctl, &id);
            report(cx.ctl, run);
            cx.nav.dialog = Dialog::Launch;
        }
        Deferred::Profile(id) => {
            cx.act(|ctl| Ok(ctl.select_profile(&id)?));
        }
    }
}

/// Refreshes the dirty flag, then runs a held action once its save finished (dropped if the save failed).
pub fn tick(cx: &mut Ctx<'_>, launcher: &mut LauncherUi, plugins: &mut PluginsPane) {
    plugins.plugins.sync(cx.ctl);
    cx.shared.plugins_dirty = plugins.plugins.dirty();
    if !matches!(cx.shared.deferred, Some((_, true))) || cx.busy() {
        return;
    }
    let Some((action, _)) = cx.shared.deferred.take() else { return };
    cx.nav.dialog = Dialog::None;
    if !cx.shared.plugins_dirty && cx.ctl.state.error.is_empty() {
        execute(cx, launcher, action);
    }
}

pub fn draw(ui: &Ui, cx: &mut Ctx<'_>, launcher: &mut LauncherUi, plugins: &mut PluginsPane) {
    let Some((action, saving)) = cx.shared.deferred.clone() else {
        if cx.nav.dialog == Dialog::UnsavedPlugins {
            cx.nav.dialog = Dialog::None;
        }
        return;
    };
    let (question, save, skip) = match action {
        Deferred::Launch(_) => ("Save load order before launching?", "Save and launch", "Launch without saving"),
        Deferred::Profile(_) => ("Save load order before switching profiles?", "Save and switch", "Switch without saving"),
    };
    ui.text_wrapped(question);
    ui.text_wrapped("The Plugins tab has load order changes that are not saved yet.");
    if button(ui, save, true, !saving && !cx.busy()) {
        plugins.save(cx);
        if cx.ctl.busy() {
            cx.shared.deferred = Some((action.clone(), true));
        } else {
            cx.shared.deferred = None;
            cx.nav.dialog = Dialog::None;
        }
    }
    ui.same_line();
    if button(ui, skip, false, !saving && !cx.busy()) {
        cx.shared.deferred = None;
        cx.nav.dialog = Dialog::None;
        if matches!(action, Deferred::Profile(_)) {
            plugins.plugins.revert();
        }
        execute(cx, launcher, action);
    }
    ui.same_line();
    if button(ui, "Cancel", false, !saving) {
        cx.shared.deferred = None;
        cx.nav.dialog = Dialog::None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::{self, Parts};
    use crate::plugin_keys::tests::catalog;
    use crate::testing::Headless;
    use ui_kit::dear_app::imgui::Condition;

    #[test]
    fn a_mod_toggle_under_an_open_draft_keeps_edits_and_adopts_new_plugins() {
        let mut f = fixtures::seeded();
        f.controller.state.indexes.plugin_catalog = Some(catalog());
        let mut p = Parts::new(&mut f.controller);
        let (mut pane, mut launcher) = (PluginsPane::default(), LauncherUi::default());
        tick(&mut p.cx(&mut f.controller), &mut launcher, &mut pane);
        let moved = |c: &mut mod_manager::plugin_state::Catalog| {
            let mut added = c.plugins[1].clone();
            added.name = "New.esp".into();
            c.plugins.push(added);
            c.plugins[2].enabled = false;
        };

        let mut external = catalog();
        moved(&mut external);
        f.controller.state.indexes.plugin_catalog = Some(external.clone());
        tick(&mut p.cx(&mut f.controller), &mut launcher, &mut pane);
        assert!(!p.shared.plugins_dirty, "an unedited draft just reloads");
        assert!(pane.plugins.panes.order.contains(&"New.esp".to_owned()));
        assert!(!pane.plugins.panes.active.contains("hidden.esp"));

        pane.plugins.selected = "Omega.esp".into();
        pane.plugins.toggle();
        let mut again = external;
        again.plugins[3].enabled = false;
        again.plugins.push({
            let mut late = again.plugins[1].clone();
            late.name = "Late.esp".into();
            late
        });
        f.controller.state.indexes.plugin_catalog = Some(again);
        tick(&mut p.cx(&mut f.controller), &mut launcher, &mut pane);
        assert!(p.shared.plugins_dirty, "the user's edit survives");
        assert!(!pane.plugins.panes.active.contains("omega.esp"));
        assert!(!pane.plugins.panes.active.contains("beta.esp"), "external disable adopted");
        assert!(pane.plugins.panes.order.contains(&"Late.esp".to_owned()));
        assert!(pane.plugins.panes.active.contains("late.esp"));
    }

    #[test]
    fn dirty_tracks_the_draft_and_the_launch_guard_asks_before_each_choice() {
        let mut f = fixtures::seeded();
        f.controller.state.indexes.plugin_catalog = Some(catalog());
        let mut p = Parts::new(&mut f.controller);
        let (mut pane, mut launcher) = (PluginsPane::default(), LauncherUi::default());
        tick(&mut p.cx(&mut f.controller), &mut launcher, &mut pane);
        assert!(!p.shared.plugins_dirty);
        pane.plugins.selected = "Omega.esp".into();
        pane.plugins.toggle();
        tick(&mut p.cx(&mut f.controller), &mut launcher, &mut pane);
        assert!(p.shared.plugins_dirty);
        pane.plugins.revert();
        tick(&mut p.cx(&mut f.controller), &mut launcher, &mut pane);
        assert!(!p.shared.plugins_dirty);

        pane.plugins.toggle();
        tick(&mut p.cx(&mut f.controller), &mut launcher, &mut pane);
        let action = Deferred::Launch("missing".into());
        assert!(!proceed(&mut p.cx(&mut f.controller), &action));
        assert_eq!(p.nav.dialog, Dialog::UnsavedPlugins);

        let mut h = Headless::new([1024.0, 720.0]);
        macro_rules! draw {
            () => {
                |ui: &Ui| {
                    ui.window("Library##mod_manager").position([0.0, 0.0], Condition::Always).size([1000.0, 700.0], Condition::Always).build(|| {
                        draw(ui, &mut p.cx(&mut f.controller), &mut launcher, &mut pane)
                    });
                }
            };
        }
        h.warm(draw!());
        h.click(&h.find("Cancel"), draw!());
        assert_eq!((p.nav.dialog, p.shared.deferred.clone()), (Dialog::None, None));

        p.shared.deferred = Some((action.clone(), false));
        h.warm(draw!());
        h.click(&h.find("Launch without saving"), draw!());
        assert!(!f.controller.busy(), "no save job");
        assert_eq!(p.nav.dialog, Dialog::Launch);
        assert!(pane.plugins.dirty());
        assert!(f.controller.state.error.contains("executable"), "{}", f.controller.state.error);

        f.controller.state.error.clear();
        p.shared.deferred = Some((action, false));
        h.warm(draw!());
        h.click(&h.find("Save and launch"), draw!());
        assert!(f.controller.busy(), "save job started");
        assert!(matches!(p.shared.deferred, Some((_, true))));
    }
}
