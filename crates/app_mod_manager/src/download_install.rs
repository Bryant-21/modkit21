//! Choosing a download destination yields a `Prepare` that the install panel runs.

use std::path::{Path, PathBuf};

use mod_manager::controller::Controller;
use mod_manager::download_install::DownloadReview;
use mod_manager::error::Result;
use ui_kit::dear_app::imgui::{ListClipper, StyleColor, Ui};
use ui_kit::widgets::heading;

use crate::ctx::Ctx;
use crate::nav::{Dialog, Nav};
use crate::nexus::{button, show};

/// What the install panel prepares next. `overlay_id: None` lets it use its own additive choice.
#[derive(Debug, Clone, Default)]
pub struct Prepare {
    pub path: PathBuf,
    pub replace_id: String,
    pub download_review: Option<DownloadReview>,
    pub overlay_id: Option<String>,
}

#[derive(Default)]
pub struct DownloadInstaller {
    pub selected: String,
}

fn unknown(value: u64) -> String {
    if value == 0 { "Unknown".into() } else { value.to_string() }
}

impl DownloadInstaller {
    pub fn open(&mut self, ctl: &mut Controller, nav: &mut Nav, path: &Path, imported: bool) -> Result<()> {
        self.selected.clear();
        ctl.review_download(path, imported)?;
        show(nav, Dialog::DownloadDestination);
        Ok(())
    }

    /// The prepare for a reinstall of `mod_id`, or a new mod when empty.
    pub fn prepare(review: &DownloadReview, mod_id: &str) -> Prepare {
        Prepare {
            path: PathBuf::from(&review.path),
            replace_id: mod_id.into(),
            download_review: Some(review.clone()),
            overlay_id: Some(String::new()),
        }
    }

    pub fn additive(review: &DownloadReview, base_id: &str) -> Prepare {
        Prepare {
            path: PathBuf::from(&review.path),
            replace_id: String::new(),
            download_review: Some(review.clone()),
            overlay_id: Some(base_id.into()),
        }
    }

    pub fn cancel(&mut self, ctl: &mut Controller, nav: &mut Nav) {
        ctl.state.reviews.download_review = None;
        self.selected.clear();
        nav.dialog = Dialog::None;
    }

    pub fn draw(&mut self, ui: &Ui, cx: &mut Ctx<'_>) -> Option<Prepare> {
        heading(ui, "Install downloaded archive", 17.0);
        let busy = cx.busy();
        let Some(review) = cx.ctl.state.reviews.download_review.clone() else {
            ui.text_wrapped(if busy {
                "Reading the archive reference and available local destinations."
            } else {
                "Download review is unavailable. Refresh Downloads and open it again."
            });
            if button(ui, "Close download review##mm_download", false, !busy) {
                cx.nav.dialog = Dialog::None;
            }
            return None;
        };
        let _disabled = ui.begin_disabled_with_cond(busy || cx.ctl.runtime_active());
        ui.child_window("download_destinations")
            .size([0.0, -ui.frame_height_with_spacing() * 3.0])
            .build(ui, || self.draw_body(ui, cx.ctl, &review));
        let by_id = review.by_id();
        let selected = by_id.get(self.selected.as_str());
        let mut prepare = None;
        if button(ui, "Review reinstall##mm_download", true, selected.is_some_and(|c| c.eligible)) {
            prepare = Some(Self::prepare(&review, &self.selected));
        }
        ui.same_line();
        if button(ui, "Review additive update##mm_download", true, selected.is_some_and(|c| c.overlay_eligible)) {
            prepare = Some(Self::additive(&review, &self.selected));
        }
        if button(ui, "Install as a new mod##mm_download", false, true) {
            prepare = Some(Self::prepare(&review, ""));
        }
        ui.same_line();
        if button(ui, "Cancel download install##mm_download", false, true) {
            self.cancel(cx.ctl, cx.nav);
        }
        prepare
    }

    fn draw_body(&mut self, ui: &Ui, ctl: &Controller, review: &DownloadReview) {
        ui.text_wrapped(Path::new(&review.path).file_name().unwrap_or_default().to_string_lossy());
        let metadata = review.metadata();
        let profile = ctl.state.profiles.iter().find(|p| p.id == review.profile_id).map_or(review.profile_id.as_str(), |p| p.name.as_str());
        let target = ctl.state.targets.iter().find(|t| t.id == review.target_id).map_or(
            if review.target_id.is_empty() { "None" } else { review.target_id.as_str() },
            |t| t.name.as_str(),
        );
        ui.text_wrapped(format!(
            "Profile: {profile} | FO4 target: {target}\nArchive identity: {} / mod {} / file {}",
            if metadata.game.is_empty() { "Unknown" } else { &metadata.game },
            unknown(metadata.mod_id),
            unknown(metadata.file_id),
        ));
        ui.separator();
        let height = ui.text_line_height_with_spacing() * 2.0;
        let mut clipper = ListClipper::new(review.candidates.len()).items_height(height).begin(ui);
        while clipper.step() {
            for index in clipper.display_range() {
                let item = &review.candidates[index];
                let _id = ui.push_id(item.id.as_str());
                let position = ui.cursor_screen_pos();
                if ui.selectable_config("##download_destination").selected(self.selected == item.id).build() {
                    self.selected = item.id.clone();
                }
                ui.get_window_draw_list().add_text(position, ui.get_color_u32(StyleColor::Text), &item.name);
                ui.set_item_tooltip(format!(
                    "{}\nVersion: {} | file {}\n{}",
                    item.source,
                    if item.version.is_empty() { "Unknown" } else { &item.version },
                    unknown(item.file_id),
                    item.reason
                ));
                ui.text_disabled(&item.reason);
            }
        }
        ui.separator();
        let imported = review.imported;
        ui.text_wrapped(if imported { "Imported Nexus metadata is author/source supplied and unverified." } else { "Owned archive checksum verified." });
        ui.text_wrapped(if imported {
            "Original MO2 archive stays in place. Installation copies only the reviewed payload into this manager."
        } else {
            "Completed owned archive is retained. Review installer choices and destinations before applying."
        });
        ui.text_wrapped("Reinstall replaces owned content in all profiles with recovery. Additive updates create an owned layer above the selected reference for this profile/target. Neither identity matching nor a published replacement proves payload compatibility.");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nav::NavRequest;
    use crate::nexus::test_support::Fixture;

    #[test]
    fn open_requires_a_profile_and_cancel_drops_the_review() {
        let mut fixture = Fixture::new();
        let mut installer = DownloadInstaller { selected: "stale".into() };
        fixture.ctl.state.profile_id.clear();
        let error = installer.open(&mut fixture.ctl, &mut fixture.nav, Path::new("x.zip"), false).unwrap_err();
        assert_eq!(error.to_string(), "Choose a local profile before installing a download.");
        assert!(installer.selected.is_empty() && fixture.nav.request.is_none());

        fixture.ctl.state.profile_id = fixture.profile.clone();
        installer.open(&mut fixture.ctl, &mut fixture.nav, Path::new("x.zip"), false).unwrap();
        assert_eq!(fixture.nav.request, Some(NavRequest::Dialog(Dialog::DownloadDestination)));
        fixture.settle();
        fixture.nav.dialog = Dialog::DownloadDestination;
        installer.cancel(&mut fixture.ctl, &mut fixture.nav);
        assert!(fixture.ctl.state.reviews.download_review.is_none() && fixture.nav.dialog == Dialog::None);
    }
}
