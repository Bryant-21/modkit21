use std::collections::BTreeSet;
use std::sync::Arc;

use mod_manager::controller::Controller;
use mod_manager::error::{Error, Result};
use mod_manager::fs::relative_path;
use mod_manager::text::fold;
use ui_kit::dear_app::imgui::{ChildFlags, Condition, ListClipper, TreeNodeFlags, Ui};
use ui_kit::image_inspector::TextureRegistry;
use ui_kit::widgets::scaled;

use crate::section::disclosure;
use crate::ctx::Ctx;
use crate::nexus::{button, report};
use crate::package_preview::PackagePreviewUi;
use crate::testing::record;

fn name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn sync_pairs(ctl: &mut Controller) {
    let install = &mut ctl.state.install;
    install.install_addition_pairs = install.install_additions.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    install.install_plan = None;
}

#[derive(Default)]
pub struct SourcesUi {
    package: usize,
    /// Folded folder paths.
    expanded: BTreeSet<String>,
    pub query: String,
    pub selected: String,
    pub destination: String,
    pub preview: PackagePreviewUi,
}

impl SourcesUi {
    pub fn pre_frame(&mut self, textures: &mut dyn TextureRegistry) {
        self.preview.image.pre_frame(textures);
    }

    /// A newly prepared package starts with a collapsed tree and no selection.
    fn sync(&mut self, ctl: &Controller) {
        let current = ctl.state.install.prepared.as_ref().map_or(0, |prepared| Arc::as_ptr(&prepared.package) as usize);
        if current != self.package {
            *self = Self { package: current, preview: std::mem::take(&mut self.preview), ..Default::default() };
        }
    }

    /// Selects a package file; the destination drops the package's installer prefix.
    pub fn select(&mut self, ctl: &Controller, path: &str) {
        let prefix = ctl.state.install.prepared.as_ref().map_or("", |prepared| prepared.package.index().prefix.as_str());
        self.selected = path.into();
        self.destination = match path.get(..prefix.len()) {
            Some(head) if !prefix.is_empty() && fold(head) == fold(prefix) => path[prefix.len()..].into(),
            _ => path.into(),
        };
    }

    pub fn include(&self, ctl: &mut Controller) -> Result<()> {
        if self.selected.is_empty() {
            return Err(Error::invalid("Select a package file first."));
        }
        let destination = relative_path(&self.destination, false)?;
        ctl.state.install.install_additions.insert(destination, self.selected.clone());
        sync_pairs(ctl);
        Ok(())
    }

    pub fn remove(ctl: &mut Controller, target: &str) {
        ctl.state.install.install_additions.remove(target);
        sync_pairs(ctl);
    }

    pub fn draw(&mut self, ui: &Ui, cx: &mut Ctx<'_>) {
        self.sync(cx.ctl);
        let has_tree = cx.ctl.state.install.prepared.as_ref().is_some_and(|prepared| prepared.source_tree.is_some());
        if !has_tree || !disclosure(ui, "Additional package sources##mm_install_sources", TreeNodeFlags::NONE) {
            return;
        }
        ui.text_wrapped("Select an additional payload from this package and choose its destination. These explicit additions survive option changes; every change requires another destination review. Metadata and hidden files are excluded.");
        ui.set_next_item_width(-1.0);
        ui.input_text("##package_source_filter", &mut self.query).hint("Filter package paths").build();
        record(ui, "##package_source_filter");
        self.draw_tree(ui, cx.ctl);
        if !self.selected.is_empty() {
            ui.text(&self.selected);
            let selected = self.selected.clone();
            self.preview.draw(ui, cx, &selected);
            ui.set_next_item_width(-1.0);
            ui.input_text("##additional_destination", &mut self.destination).build();
            record(ui, "##additional_destination");
            if button(ui, "Include package source##mm_install_sources", false, true) {
                let included = self.include(cx.ctl);
                report(cx.ctl, included);
            }
        }
        let pairs = cx.ctl.state.install.install_addition_pairs.clone();
        if pairs.is_empty() {
            return;
        }
        let mut removed = None;
        ui.child_window("additional_destinations").size([0.0, scaled(ui, 120.0)]).child_flags(ChildFlags::BORDERS).build(ui, || {
            let mut clipper = ListClipper::new(pairs.len()).items_height(ui.frame_height_with_spacing()).begin(ui);
            while clipper.step() {
                for index in clipper.display_range() {
                    let (target, source) = &pairs[index];
                    let _id = ui.push_id(fold(target).as_str());
                    if button(ui, "Remove###remove_additional_source", false, true) {
                        removed = Some(target.clone());
                    }
                    ui.same_line();
                    ui.text(target);
                    ui.set_item_tooltip(source);
                }
            }
        });
        if let Some(target) = removed {
            Self::remove(cx.ctl, &target);
        }
    }

    fn draw_tree(&mut self, ui: &Ui, ctl: &mut Controller) {
        let expanded: Vec<String> = self.expanded.iter().cloned().collect();
        let Some(tree) = ctl.state.install.prepared.as_mut().and_then(|prepared| prepared.source_tree.as_mut()) else { return };
        let rows = tree.visible(&expanded, &self.query).to_vec();
        let mut chosen = None;
        let filtering = !self.query.is_empty();
        ui.child_window("additional_package_tree").size([0.0, scaled(ui, 160.0)]).child_flags(ChildFlags::BORDERS).build(ui, || {
            let mut clipper = ListClipper::new(rows.len()).begin(ui);
            while clipper.step() {
                for index in clipper.display_range() {
                    let row = &rows[index];
                    let indent = scaled(ui, 16.0) * row.depth as f32;
                    if indent > 0.0 {
                        ui.indent_by(indent);
                    }
                    let key = fold(&row.path);
                    let _id = ui.push_id(format!("{}{key}", if row.entry.is_some() { "file/" } else { "folder/" }).as_str());
                    if row.entry.is_none() {
                        let opened = ui
                            .tree_node_config(format!("{}###package_source_folder", name(&row.path)))
                            .opened(filtering || self.expanded.contains(&key), Condition::Always)
                            .no_tree_push_on_open(true)
                            .span_avail_width(true)
                            .push()
                            .is_some();
                        if !filtering {
                            if opened {
                                self.expanded.insert(key);
                            } else {
                                self.expanded.remove(&key);
                            }
                        }
                    } else if ui.selectable_config(format!("{}###package_source_file", name(&row.path))).selected(self.selected == row.path).build() {
                        chosen = Some(row.path.clone());
                    }
                    ui.set_item_tooltip(&row.path);
                    if indent > 0.0 {
                        ui.unindent_by(indent);
                    }
                }
            }
        });
        if let Some(path) = chosen {
            self.select(ctl, &path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nexus::test_support::Fixture;

    #[test]
    fn include_and_remove_additional_sources() {
        let mut fixture = Fixture::new();
        let package = fixture.dir.path().join("Extra");
        std::fs::create_dir_all(package.join("Optional/Textures")).unwrap();
        std::fs::write(package.join("Optional/Textures/b.dds"), b"DDS ").unwrap();
        fixture.ctl.prepare_install(&package, "", false, None, "").unwrap();
        fixture.settle();
        let mut sources = SourcesUi::default();
        sources.sync(&fixture.ctl);
        assert!(sources.include(&mut fixture.ctl).is_err());
        sources.select(&fixture.ctl, "Optional/Textures/b.dds");
        assert_eq!(sources.destination, "Optional/Textures/b.dds");
        sources.destination = "Textures\\b.dds".into();
        sources.include(&mut fixture.ctl).unwrap();
        let pairs = &fixture.ctl.state.install.install_addition_pairs;
        assert_eq!(pairs, &[("Textures/b.dds".to_owned(), "Optional/Textures/b.dds".to_owned())]);
        SourcesUi::remove(&mut fixture.ctl, "Textures/b.dds");
        assert!(fixture.ctl.state.install.install_addition_pairs.is_empty());
        assert_eq!(name("a/b/c.esp"), "c.esp");
    }
}
