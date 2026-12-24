use mod_manager::controller::Controller;
use mod_manager::error::{Error, Result};
use mod_manager::fs::relative_path;
use mod_manager::text::fold;
use ui_kit::dear_app::imgui::{ChildFlags, ListClipper, TreeNodeFlags, Ui};
use ui_kit::widgets::scaled;

use crate::section::disclosure;
use crate::nexus::{button, report};
use crate::testing::record;

#[derive(Default)]
pub struct MappingUi {
    pub target: String,
    pub destination: String,
}

impl MappingUi {
    pub fn select(&mut self, ctl: &Controller, target: &str) {
        let mapped = ctl.state.install.install_mapping.get(target).cloned().unwrap_or_else(|| Some(target.to_owned()));
        self.target = target.into();
        self.destination = mapped.unwrap_or_else(|| target.to_owned());
    }

    pub fn set_destination(&self, ctl: &mut Controller) -> Result<()> {
        if self.target.is_empty() {
            return Err(Error::invalid("Select a reviewed file first."));
        }
        let destination = relative_path(&self.destination, false)?;
        let install = &mut ctl.state.install;
        install.install_mapping.insert(self.target.clone(), Some(destination));
        install.install_plan = None;
        Ok(())
    }

    pub fn exclude(&self, ctl: &mut Controller) {
        let install = &mut ctl.state.install;
        install.install_mapping.insert(self.target.clone(), None);
        install.install_plan = None;
    }

    pub fn draw(&mut self, ui: &Ui, ctl: &mut Controller) {
        let install = &ctl.state.install;
        if install.install_base_pairs.is_empty()
            || !disclosure(ui, "Customize destination mapping##mm_install_mapping", TreeNodeFlags::NONE)
        {
            return;
        }
        ui.text_wrapped("Rename, relocate or exclude reviewed incoming files. Review again after edits. Changing installer choices or the content root resets these mappings.");
        if !install.install_base_pairs.iter().any(|(target, _)| *target == self.target) {
            self.target.clear();
            self.destination.clear();
        }
        let mut chosen = None;
        ui.child_window("mapping_sources").size([0.0, scaled(ui, 130.0)]).child_flags(ChildFlags::BORDERS).build(ui, || {
            let pairs = &install.install_base_pairs;
            let mut clipper = ListClipper::new(pairs.len()).begin(ui);
            while clipper.step() {
                for index in clipper.display_range() {
                    let (target, source) = &pairs[index];
                    let _id = ui.push_id(fold(target).as_str());
                    let mapped = match install.install_mapping.get(target) {
                        Some(Some(mapped)) => mapped.as_str(),
                        Some(None) => "Excluded",
                        None => target.as_str(),
                    };
                    if ui.selectable_config(format!("{target} → {mapped}###mapping_source")).selected(self.target == *target).build() {
                        chosen = Some(target.clone());
                    }
                    ui.set_item_tooltip(format!("Source: {source}"));
                }
            }
        });
        if let Some(target) = chosen {
            self.select(ctl, &target);
        }
        if !self.target.is_empty() {
            ui.set_next_item_width(-1.0);
            ui.input_text("##mapping_destination", &mut self.destination).build();
            record(ui, "##mapping_destination");
            if button(ui, "Set destination##mm_install_mapping", false, true) {
                let set = self.set_destination(ctl);
                report(ctl, set);
            }
            ui.same_line();
            if button(ui, "Exclude file##mm_install_mapping", false, true) {
                self.exclude(ctl);
            }
        }
        if !ctl.state.install.install_mapping.is_empty() && button(ui, "Reset custom mappings##mm_install_mapping", false, true) {
            let install = &mut ctl.state.install;
            install.install_mapping.clear();
            install.install_plan = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nexus::test_support::Fixture;

    #[test]
    fn mapping_edits_normalize_and_drop_the_plan() {
        let mut fixture = Fixture::new();
        let mut mapping = MappingUi::default();
        assert!(mapping.set_destination(&mut fixture.ctl).is_err());
        fixture.ctl.state.install.install_base_pairs = vec![("Textures/a.dds".into(), "Data/Textures/a.dds".into())];
        mapping.select(&fixture.ctl, "Textures/a.dds");
        assert_eq!(mapping.destination, "Textures/a.dds");
        mapping.destination = "Textures\\b.dds".into();
        mapping.set_destination(&mut fixture.ctl).unwrap();
        assert_eq!(fixture.ctl.state.install.install_mapping["Textures/a.dds"], Some("Textures/b.dds".into()));
        mapping.destination = "../escape.dds".into();
        assert!(mapping.set_destination(&mut fixture.ctl).is_err());
        mapping.exclude(&mut fixture.ctl);
        mapping.select(&fixture.ctl, "Textures/a.dds");
        assert_eq!(mapping.destination, "Textures/a.dds", "an excluded file starts from its own path");
    }
}
