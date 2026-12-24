use mod_manager::controller::{CategoryEdit, Controller};
use mod_manager::error::Result;
use mod_manager::text::fold;
use ui_kit::dear_app::imgui::{ChildFlags, ListClipper, Ui};
use ui_kit::widgets::{heading, scaled};

use crate::ctx::Ctx;
use crate::download_jobs::thousands;
use crate::nexus::{button, report};
use crate::testing::record;
use crate::toolbar::fill_width;

#[derive(Default)]
pub struct CategoriesUi {
    pub selected: String,
    pub name: String,
    pub nexus_id: i32,
}

impl CategoriesUi {
    pub fn choose(&mut self, name: &str, nexus_id: i64) {
        self.selected = name.into();
        self.name = name.into();
        self.nexus_id = nexus_id as i32;
    }

    pub fn save(&self, ctl: &mut Controller) -> Result<()> {
        ctl.edit_category(CategoryEdit::Save { name: self.name.clone(), nexus_id: i64::from(self.nexus_id) })
    }

    pub fn rename(&mut self, ctl: &mut Controller) -> Result<()> {
        ctl.edit_category(CategoryEdit::Rename { name: self.selected.clone(), replacement: self.name.clone() })?;
        self.selected = self.name.clone();
        Ok(())
    }

    pub fn remove(&mut self, ctl: &mut Controller) -> Result<()> {
        ctl.edit_category(CategoryEdit::Remove { name: std::mem::take(&mut self.selected) })
    }

    pub fn draw(&mut self, ui: &Ui, cx: &mut Ctx<'_>) {
        heading(ui, "Library categories", 22.0);
        ui.text_wrapped("Categories are shared across local profiles. Import the complete Nexus game catalog, including parent categories, or manage local categories below. Renames preserve mod assignments and Nexus mappings.");
        let _disabled = ui.begin_disabled_with_cond(cx.busy() || cx.ctl.runtime_active());
        ui.text(format!("Nexus game: {}", cx.ctl.state.nexus.nexus_game));
        if button(ui, "Import Nexus categories##mm_categories", false, cx.ctl.state.nexus.nexus_client.is_some()) {
            cx.act(|ctl| Ok(ctl.import_nexus_categories(true)?));
        }
        ui.same_line();
        if button(ui, "Import cached categories##mm_categories", false, true) {
            cx.act(|ctl| Ok(ctl.import_nexus_categories(false)?));
        }
        if button(ui, "Refresh categories##mm_categories", false, true) {
            cx.act(|ctl| Ok(ctl.inspect_categories()?));
        }
        let categories = &cx.ctl.state.categories;
        let mut chosen = None;
        ui.child_window("library_categories")
            .size([0.0, scaled(ui, 170.0)])
            .child_flags(ChildFlags::BORDERS)
            .build(ui, || {
                let mut clipper = ListClipper::new(categories.len()).begin(ui);
                while clipper.step() {
                    for index in clipper.display_range() {
                        let item = &categories[index];
                        let _id = ui.push_id(fold(&item.name).as_str());
                        let label = format!("{} | {} mods###library_category", item.name, thousands(item.usage as u64));
                        if ui.selectable_config(label).selected(self.selected == item.name).build() {
                            chosen = Some((item.name.clone(), item.nexus_id));
                        }
                    }
                }
            });
        if let Some((name, nexus_id)) = chosen {
            self.choose(&name, nexus_id);
        }
        ui.set_next_item_width(-1.0);
        ui.input_text("##category_name", &mut self.name).hint("New name or replacement category path").build();
        record(ui, "##category_name");
        fill_width(ui, "Nexus category ID (optional)##mm_categories");
        ui.slider("Nexus category ID (optional)##mm_categories", 0, 1_000_000, &mut self.nexus_id);
        if button(ui, "Save category##mm_categories", false, !self.name.is_empty()) {
            let saved = self.save(cx.ctl);
            report(cx.ctl, saved);
        }
        if !self.selected.is_empty() {
            if button(ui, "Rename selected category##mm_categories", false, !self.name.is_empty()) {
                let renamed = self.rename(cx.ctl);
                report(cx.ctl, renamed);
            }
            if button(ui, "Remove unused category##mm_categories", false, true) {
                let removed = self.remove(cx.ctl);
                report(cx.ctl, removed);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nexus::test_support::Fixture;

    #[test]
    fn save_rename_and_remove_edit_the_library_taxonomy() {
        let mut fixture = Fixture::new();
        let mut categories = CategoriesUi { name: "Visual".into(), nexus_id: 7, ..Default::default() };
        categories.save(&mut fixture.ctl).unwrap();
        fixture.settle();
        assert!(fixture.ctl.state.error.is_empty(), "{}", fixture.ctl.state.error);
        fixture.ctl.inspect_categories().unwrap();
        fixture.settle();
        let saved = fixture.ctl.state.categories.iter().find(|c| c.name == "Visual").expect("saved category");
        assert_eq!(saved.nexus_id, 7);

        categories.choose("Visual", 7);
        categories.name = "Visuals".into();
        categories.rename(&mut fixture.ctl).unwrap();
        fixture.settle();
        assert_eq!(categories.selected, "Visuals");
        categories.remove(&mut fixture.ctl).unwrap();
        fixture.settle();
        assert!(categories.selected.is_empty());
        fixture.ctl.inspect_categories().unwrap();
        fixture.settle();
        assert!(fixture.ctl.state.categories.iter().all(|c| c.name != "Visuals" && c.name != "Visual"));
    }
}
