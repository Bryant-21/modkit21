use mod_manager::columns::{self, Config, Input, LABELS, MAX, MIN, ORDER};
use ui_kit::dear_app::imgui::Ui;

use crate::ctx::Ctx;
use crate::nav::Dialog;
use crate::prefs::{columns_input, columns_value};
use crate::testing::record;
use crate::toolbar::{button, fill_width, next_button};

pub fn current(cx: &Ctx<'_>) -> Config {
    columns::normalize(&columns_input(&cx.shared.columns))
}

#[derive(Default)]
pub struct ColumnsUi {
    pub draft: Option<Config>,
    expected: Option<Config>,
    pub error: String,
}

impl ColumnsUi {
    pub fn open(&mut self, cx: &mut Ctx<'_>) {
        let config = current(cx);
        self.draft = Some(config.clone());
        self.expected = Some(config);
        self.error.clear();
        cx.nav.dialog = Dialog::Columns;
    }

    fn close(&mut self, cx: &mut Ctx<'_>) {
        cx.nav.dialog = Dialog::None;
        self.draft = None;
    }

    pub fn save(&mut self, cx: &mut Ctx<'_>) {
        if self.expected.as_ref() != Some(&current(cx)) {
            self.error = "Column preferences changed while this draft was open. Cancel and reopen it.".into();
        } else if let Some(draft) = &self.draft {
            cx.shared.columns = columns_value(draft);
            self.close(cx);
        }
    }

    pub fn draw(&mut self, ui: &Ui, cx: &mut Ctx<'_>) {
        if self.draft.is_none() {
            self.open(cx);
        }
        ui.text_wrapped("Arrange and size the table-free mod tree. Customized columns scroll horizontally when they do not fit. Save applies this draft; Cancel discards it.");
        if !self.error.is_empty() {
            ui.text_wrapped(&self.error);
        }
        let height = -ui.frame_height_with_spacing() * 2.0;
        ui.child_window("column_preferences").size([0.0, height]).build(ui, || {
            let Some(draft) = self.draft.as_mut() else { return };
            let order = draft.order.clone();
            for (position, &index) in order.iter().enumerate() {
                let key = ORDER[index];
                let _id = ui.push_id(key);
                ui.text(LABELS[index]);
                ui.same_line();
                let input: Input = draft.input();
                if button(ui, "Move up", false, position > 0)
                    && let Ok(config) = columns::moved(&input, key, ORDER[order[position - 1]])
                {
                    *draft = config;
                }
                ui.same_line();
                if button(ui, "Move down", false, position + 1 < ORDER.len())
                    && let Ok(config) = columns::moved(&input, ORDER[order[position + 1]], key)
                {
                    *draft = config;
                }
                let mut width = draft.widths[index].unwrap_or(columns::DEFAULT[index]) as i32;
                fill_width(ui, "Width##column_width");
                if ui.slider("Width##column_width", MIN[index] as i32, MAX[index] as i32, &mut width)
                    && let Ok(config) = columns::resized(&draft.input(), key, Some(f64::from(width)))
                {
                    *draft = config;
                }
                record(ui, "Width##column_width");
            }
        });
        if button(ui, "Reset draft to defaults", false, true) {
            self.draft = Some(columns::normalize(&Input::default()));
        }
        next_button(ui, "Save column preferences");
        if button(ui, "Save column preferences", true, true) {
            self.save(cx);
        }
        next_button(ui, "Cancel column preferences");
        if button(ui, "Cancel column preferences", false, true) {
            self.close(cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::{self, Parts};
    use crate::testing::Headless;
    use ui_kit::dear_app::imgui::Condition;

    #[test]
    fn draft_cancel_save_and_stale_draft() {
        let mut f = fixtures::empty();
        let mut p = Parts::new(&mut f.controller);
        let original = p.shared.columns.clone();
        let mut page = ColumnsUi::default();
        let mut h = Headless::new([1024.0, 720.0]);
        macro_rules! draw {
            () => {
                |ui: &Ui| {
                    ui.window("Settings##mod_manager").position([0.0, 0.0], Condition::Always).size([1000.0, 700.0], Condition::Always).build(|| {
                        if p.nav.dialog == Dialog::Columns {
                            page.draw(ui, &mut p.cx(&mut f.controller))
                        }
                    });
                }
            };
        }
        page.open(&mut p.cx(&mut f.controller));
        h.warm(draw!());
        let moved = |page: &mut ColumnsUi| {
            let draft = page.draft.as_mut().unwrap();
            *draft = columns::moved(&draft.input(), "name", "priority").unwrap();
        };
        moved(&mut page);
        h.click(&h.find("Cancel column preferences"), draw!());
        assert_eq!(p.shared.columns, original);
        page.open(&mut p.cx(&mut f.controller));
        h.warm(draw!());
        moved(&mut page);
        h.click(&h.find("Save column preferences"), draw!());
        let order: Vec<&str> = p.shared.columns["order"].as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect();
        assert!(order.iter().position(|k| *k == "name") < order.iter().position(|k| *k == "priority"));
        assert_eq!(p.nav.dialog, Dialog::None);

        page.open(&mut p.cx(&mut f.controller));
        h.warm(draw!());
        p.shared.columns = columns_value(&columns::resized(&Input::default(), "name", Some(500.0)).unwrap());
        h.click(&h.find("Save column preferences"), draw!());
        assert!(page.error.contains("changed"));
        assert_eq!(p.shared.columns["widths"]["name"], 500.0);
    }
}
