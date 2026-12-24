use mod_manager::controller::Controller;
use mod_manager::download_scheduler::Selector;
use mod_manager::downloads::DownloadJob;
use ui_kit::dear_app::imgui::{ChildFlags, ListClipper, Ui};
use ui_kit::widgets::scaled;

use crate::ctx::Ctx;
use crate::nexus::button;
use crate::toolbar::fill_width;

/// `{value:,}`.
pub fn thousands(value: u64) -> String {
    let digits = value.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// The two buttons of a queue row: (resume label, remove label). A completed job has no resume.
pub fn row_labels(job: &DownloadJob) -> (Option<&'static str>, &'static str) {
    if job.state == "complete" {
        return (None, "Remove completed history");
    }
    let resume = if Controller::download_local_recovery(job) { "Finish local recovery" } else { "Resume queued download" };
    (Some(resume), "Discard partial and queue entry")
}

pub fn draw(ui: &Ui, cx: &mut Ctx<'_>) {
    let (busy, runtime, active) = (cx.busy(), cx.ctl.runtime_active(), cx.ctl.downloads_active());
    {
        let _disabled = ui.begin_disabled_with_cond(busy || active || runtime);
        let mut slots = cx.ctl.state.nexus.download_slots as i32;
        fill_width(ui, "Simultaneous downloads##mm_downloads");
        if ui.slider("Simultaneous downloads##mm_downloads", 1, 8, &mut slots) {
            cx.act(|ctl| Ok(ctl.set_download_slots(slots as usize)?));
        }
    }
    draw_queue(ui, cx);
}

pub fn slots_input(ui: &Ui, cx: &mut Ctx<'_>) {
    let disabled = cx.busy() || cx.ctl.downloads_active() || cx.ctl.runtime_active();
    let _disabled = ui.begin_disabled_with_cond(disabled);
    ui.text("Simultaneous");
    ui.same_line();
    let mut slots = cx.ctl.state.nexus.download_slots as i32;
    ui.set_next_item_width(scaled(ui, 36.0));
    if ui.input_int_config("##mm_downloads_slots").step(0).step_fast(0).build(&mut slots) {
        let slots = slots.clamp(1, 8);
        cx.act(|ctl| Ok(ctl.set_download_slots(slots as usize)?));
    }
    if ui.is_item_hovered() {
        ui.tooltip_text("Simultaneous downloads (1-8)");
    }
}

pub fn draw_queue(ui: &Ui, cx: &mut Ctx<'_>) {
    let (busy, runtime, active) = (cx.busy(), cx.ctl.runtime_active(), cx.ctl.downloads_active());
    if active {
        let transfers = cx
            .ctl
            .state
            .nexus
            .download_jobs
            .iter()
            .filter(|job| cx.ctl.transfer_active(&Selector::Id(&job.id)))
            .count();
        ui.text(format!("{transfers} active/queued requests, {} transfer slots", cx.ctl.state.nexus.download_slots));
        if button(ui, "Pause all downloads##mm_downloads", false, true) {
            cx.ctl.pause_download(&Selector::All);
        }
    }
    let jobs = cx.ctl.state.nexus.download_jobs.clone();
    if jobs.is_empty() {
        return;
    }
    ui.separator();
    ui.text("Persistent download queue");
    ui.text_wrapped("Resume obtains a fresh download URL. Free accounts need a fresh browser link for this file in Nexus connection and requests. Strong ETags allow range resume; other responses restart safely. Completed archives are retained when history is removed.");
    let connected = cx.ctl.state.nexus.nexus_client.is_some();
    ui.child_window("persistent_download_jobs")
        .size([0.0, scaled(ui, 220.0)])
        .child_flags(ChildFlags::BORDERS)
        .build(ui, || {
            let spacing = ui.clone_style().item_spacing()[1];
            let row_height = ui.text_line_height_with_spacing() + ui.frame_height_with_spacing() * 2.0;
            let mut clipper = ListClipper::new(jobs.len()).items_height(row_height).begin(ui);
            while clipper.step() {
                for index in clipper.display_range() {
                    let job = &jobs[index];
                    let top = ui.cursor_pos_y();
                    let _id = ui.push_id(job.id.as_str());
                    ui.text(format!(
                        "{} / mod {} / file {} | {} | {} bytes",
                        job.game,
                        job.mod_id,
                        job.file_id,
                        job.state,
                        thousands(job.record.bytes)
                    ));
                    let transferring = cx.ctl.transfer_active(&Selector::Id(&job.id));
                    let (resume, remove) = row_labels(job);
                    if let Some(resume) = resume {
                        let local = Controller::download_local_recovery(job);
                        let label = if transferring { "Pause download" } else { resume };
                        let enabled = transferring || ((local || connected) && !busy && !runtime);
                        if button(ui, &format!("{label}##mm_downloads"), false, enabled) {
                            if transferring {
                                cx.ctl.pause_download(&Selector::Id(&job.id));
                            } else {
                                cx.act(|ctl| Ok(ctl.resume_download(&job.id)?));
                            }
                        }
                        if ui.content_region_avail()[0] >= ui.calc_text_size(format!("{resume}{remove}"))[0] + scaled(ui, 80.0) {
                            ui.same_line();
                        }
                    }
                    if button(ui, &format!("{remove}##mm_downloads"), false, !busy && !runtime && !transferring) {
                        cx.act(|ctl| Ok(ctl.remove_download_job(&job.id)?));
                    }
                    ui.set_item_tooltip(if job.state == "complete" {
                        "Completed archives remain available to install."
                    } else {
                        "Permanently discard this manager-owned partial download and its queued metadata."
                    });
                    ui.set_cursor_pos_y(top + row_height - spacing);
                    ui.dummy([0.0, 0.0]);
                }
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use mod_manager::downloads::JobRecord;

    fn job(state: &str, bytes: u64, total: u64) -> DownloadJob {
        DownloadJob {
            id: "j".into(),
            game: "fallout4".into(),
            mod_id: 1,
            file_id: 2,
            state: state.into(),
            record: JobRecord {
                filename: "a.zip".into(),
                version: String::new(),
                bytes,
                total,
                etag: String::new(),
                sha256: String::new(),
                md5: String::new(),
            },
        }
    }

    #[test]
    fn row_labels_follow_job_state() {
        assert_eq!(row_labels(&job("complete", 5, 5)), (None, "Remove completed history"));
        assert_eq!(row_labels(&job("paused", 5, 5)), (Some("Finish local recovery"), "Discard partial and queue entry"));
        assert_eq!(row_labels(&job("paused", 1, 5)), (Some("Resume queued download"), "Discard partial and queue entry"));
    }

    #[test]
    fn slot_changes_are_bounded() {
        let mut fixture = crate::nexus::test_support::Fixture::new();
        let error = fixture.ctl.set_download_slots(9).unwrap_err().to_string();
        assert_eq!(error, "Choose between one and eight simultaneous downloads.");
        fixture.ctl.set_download_slots(3).unwrap();
        assert_eq!(fixture.ctl.state.nexus.download_slots, 3);
    }
}
