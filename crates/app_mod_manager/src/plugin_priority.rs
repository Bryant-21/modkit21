use mod_manager::error::Result;
use mod_manager::op::Op;
use mod_manager::plugin_priority::{Edit, apply, begin};
use ui_kit::dear_app::imgui::Ui;
use ui_kit::widgets::heading;

use crate::ctx::Ctx;
use crate::nav::Dialog;
use crate::plugin_keys::{Plugins, manager};
use crate::testing::record;
use crate::toolbar::button;

#[derive(Default)]
pub struct PluginPriorityUi {
    pub plan: Option<Edit>,
    pub value: i32,
}

impl PluginPriorityUi {
    pub fn open(&mut self, cx: &mut Ctx<'_>, plugins: &Plugins, name: &str) -> Result<()> {
        let plan = begin(&plugins.panes, &manager(cx.ctl, plugins.current.as_ref()), name)?;
        self.value = plan.priority as i32;
        self.plan = Some(plan);
        cx.nav.dialog = Dialog::EditPluginPriority;
        Ok(())
    }

    /// Moves the plugin in the draft; the Plugins pane review persists it.
    pub fn save(&mut self, cx: &mut Ctx<'_>, plugins: &mut Plugins) -> Result<()> {
        let Some(plan) = &self.plan else { return Ok(()) };
        apply(&mut plugins.panes, &manager(cx.ctl, plugins.current.as_ref()), plan, &self.value.to_string(), &Op::none())?;
        self.plan = None;
        cx.nav.dialog = Dialog::None;
        cx.shared.right_pane = "Plugins".into();
        cx.ctl.state.status =
            "Plugin draft priority changed. Review and apply from Plugins to save this local profile.".into();
        Ok(())
    }

    pub fn draw(&mut self, ui: &Ui, cx: &mut Ctx<'_>, plugins: &mut Plugins) {
        heading(ui, "Edit plugin draft priority", 22.0);
        ui.text_wrapped("Choose the plugin's position in the complete draft, including filtered rows. Details must be inspected and master/lock constraints must pass. After editing, review and apply from Plugins to persist this local profile.");
        let Some(plan) = &self.plan else {
            cx.nav.dialog = Dialog::None;
            return;
        };
        ui.text(&plan.name);
        ui.text_disabled(format!("Current priority: {}; {} draft entries", plan.priority, plan.order.len()));
        let last = plan.order.len().saturating_sub(1) as i32;
        let _disabled = ui.begin_disabled_with_cond(cx.busy() || cx.ctl.runtime_active());
        ui.set_next_item_width(-1.0);
        ui.slider("##plugin_priority_value", 0, last, &mut self.value);
        record(ui, "##plugin_priority_value");
        ui.set_item_tooltip("Ctrl+click to type an exact priority.");
        if button(ui, "Use reviewed draft priority", true, true)
            && let Err(error) = self.save(cx, plugins)
        {
            cx.ctl.state.error = error.to_string();
        }
        ui.same_line();
        if button(ui, "Cancel plugin priority edit", false, true) {
            self.plan = None;
            cx.nav.dialog = Dialog::None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::{self, Parts};
    use crate::plugin_keys::tests::draft;
    use crate::testing::Headless;
    use ui_kit::dear_app::imgui::Condition;

    #[test]
    fn exact_priority_moves_the_draft_and_keeps_the_selection() {
        let mut f = fixtures::seeded();
        let mut p = Parts::new(&mut f.controller);
        let mut plugins = draft(&mut f.controller);
        plugins.panes.selected_plugins = ["Alpha.esp", "Omega.esp"].map(String::from).into();
        let mut editor = PluginPriorityUi::default();
        editor.open(&mut p.cx(&mut f.controller), &plugins, "Omega.esp").unwrap();
        assert_eq!((editor.value, p.nav.dialog), (4, Dialog::EditPluginPriority));
        let mut h = Headless::new([800.0, 600.0]);
        macro_rules! draw {
            () => {
                |ui: &Ui| {
                    ui.window("Library##mod_manager").position([0.0, 0.0], Condition::Always).size([780.0, 580.0], Condition::Always).build(|| {
                        if p.nav.dialog == Dialog::EditPluginPriority {
                            editor.draw(ui, &mut p.cx(&mut f.controller), &mut plugins)
                        }
                    });
                }
            };
        }
        h.warm(draw!());
        editor.value = 1;
        h.click(&h.find("Use reviewed draft priority"), draw!());
        assert_eq!(plugins.panes.order, ["Core.esm", "Omega.esp", "Alpha.esp", "Hidden.esp", "Beta.esp"]);
        assert_eq!(plugins.panes.selected_plugins.len(), 2);
        assert_eq!(plugins.panes.scroll_plugin.as_deref(), Some("Omega.esp"));
        assert_eq!((p.nav.dialog, p.shared.right_pane.as_str()), (Dialog::None, "Plugins"));
    }

    #[test]
    fn changed_draft_and_forced_plugins_are_refused() {
        let mut f = fixtures::seeded();
        let mut p = Parts::new(&mut f.controller);
        let mut plugins = draft(&mut f.controller);
        let mut editor = PluginPriorityUi::default();
        assert!(editor.open(&mut p.cx(&mut f.controller), &plugins, "Core.esm").is_err() || {
            editor.value = 2;
            editor.save(&mut p.cx(&mut f.controller), &mut plugins).is_err()
        });
        editor.open(&mut p.cx(&mut f.controller), &plugins, "Alpha.esp").unwrap();
        plugins.panes.order.reverse();
        let before = plugins.panes.order.clone();
        editor.value = 2;
        assert!(editor.save(&mut p.cx(&mut f.controller), &mut plugins).is_err());
        assert_eq!(plugins.panes.order, before);
    }
}
