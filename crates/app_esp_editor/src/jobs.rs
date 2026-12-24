//! The modal "busy" lane runs one job at a time; its completion callback runs on the UI thread in
//! [`EspEditorApp::poll`]. [`Worker`] is the non-modal lane: a job plus the stamp it was started for,
//! so a result computed for an older view is dropped instead of applied.

use std::any::Any;

use dear_app::imgui::{Condition, Ui, WindowFlags};
use tool_window::job::BackgroundJob;

use crate::state::EspEditorApp;

type Payload = Box<dyn Any + Send>;
type DoneFn = Box<dyn FnOnce(&mut EspEditorApp, Result<Payload, String>)>;

pub struct BusyJob {
    pub message: String,
    job: BackgroundJob<Result<Payload, String>>,
    done: Option<DoneFn>,
}

pub struct Worker<S, T: Send + 'static> {
    pub stamp: S,
    job: Option<BackgroundJob<Result<T, String>>>,
}

impl<S, T: Send + 'static> Worker<S, T> {
    pub fn spawn(stamp: S, label: &str, work: impl FnOnce() -> Result<T, String> + Send + 'static) -> Self {
        Self { stamp, job: Some(BackgroundJob::spawn(label, move |_| Ok(work()))) }
    }

    pub fn is_done(&self) -> bool {
        self.job.as_ref().is_none_or(|j| !j.is_running())
    }

    /// The result once finished (a panic becomes an error); `None` while running.
    pub fn take(&mut self) -> Option<Result<T, String>> {
        let job = self.job.as_mut()?;
        if job.is_running() {
            return None;
        }
        job.take_result().map(|r| r.and_then(|inner| inner))
    }
}

impl<S, T: Send + 'static> Drop for Worker<S, T> {
    /// A superseded job finishes on its own thread: `BackgroundJob`'s drop would wait for it here.
    fn drop(&mut self) {
        if let Some(job) = self.job.take().filter(BackgroundJob::is_running) {
            std::thread::spawn(move || drop(job));
        }
    }
}

impl EspEditorApp {
    /// Runs `work` on a worker behind the busy overlay; `on_done` gets its result on the UI thread.
    /// Ignored while another busy job runs, so callers need not check busy first.
    pub fn start_background<T: Send + 'static>(
        &mut self,
        message: impl Into<String>,
        work: impl FnOnce() -> Result<T, String> + Send + 'static,
        on_done: impl FnOnce(&mut EspEditorApp, Result<T, String>) + 'static,
    ) -> bool {
        if self.busy.is_some() {
            return false;
        }
        let message = message.into();
        let job = BackgroundJob::spawn(&message, move |_| Ok(work().map(|v| Box::new(v) as Payload)));
        let done: DoneFn = Box::new(move |app, result| {
            on_done(app, result.map(|payload| *payload.downcast::<T>().expect("busy job payload type")));
        });
        self.busy = Some(BusyJob { message, job, done: Some(done) });
        true
    }

    pub fn busy_message(&self) -> Option<&str> {
        self.busy.as_ref().map(|b| b.message.as_str())
    }

    pub fn poll(&mut self) {
        self.flush_invalidations();
        self.poll_workers();
        let Some(busy) = self.busy.as_mut() else { return };
        if busy.job.is_running() {
            return;
        }
        let mut busy = self.busy.take().expect("checked above");
        let result = busy.job.take_result().unwrap_or_else(|| Err("job result missing".into())).and_then(|r| r);
        self.refresh_plugins();
        if let Some(done) = busy.done.take() {
            if let Err(err) = &result {
                log::error!("Background task failed: {err}");
            }
            done(self, result);
        }
    }

    fn poll_workers(&mut self) {
        self.poll_selection();
        self.poll_nav();
        self.poll_auto_scan();
        self.poll_analysis();
        self.poll_overview();
        self.poll_references();
        self.poll_headers();
    }

    pub fn draw_busy_overlay(&self, ui: &Ui) {
        let Some(message) = self.busy_message() else { return };
        let viewport = ui.main_viewport();
        let (pos, size) = (viewport.work_pos(), viewport.work_size());
        ui.window("Working##esp_editor_busy")
            .position([pos[0] + size[0] * 0.5 - ui_kit::widgets::scaled(ui, 160.0), pos[1] + size[1] * 0.5 - ui_kit::widgets::scaled(ui, 40.0)], Condition::Always)
            .flags(WindowFlags::NO_DECORATION | WindowFlags::ALWAYS_AUTO_RESIZE | WindowFlags::NO_SAVED_SETTINGS | WindowFlags::NO_MOVE)
            .build(|| {
                ui.text("Working");
                ui.text_disabled(message);
            });
    }
}

#[cfg(test)]
mod tests {
    use esp_authoring_core::editor::SessionOptions;

    use super::*;
    use crate::test_support::wait_idle;

    #[test]
    fn busy_job_result_reaches_callback_on_poll() {
        let mut app = EspEditorApp::new(SessionOptions::default());
        assert!(app.start_background("Adding...", || Ok(2 + 2), |app, r| app.add_message(format!("got {}", r.unwrap()))));
        assert!(!app.start_background("Second", || Ok(()), |_, _| {}), "one busy job at a time");
        assert_eq!(app.busy_message(), Some("Adding..."));
        wait_idle(&mut app);
        assert_eq!(app.messages(), ["got 4"]);
    }

    #[test]
    fn busy_job_error_and_panic_become_err() {
        let mut app = EspEditorApp::new(SessionOptions::default());
        app.start_background::<()>("Bad", || Err("nope".into()), |app, r| app.show_error(format!("Failed: {}", r.unwrap_err())));
        wait_idle(&mut app);
        assert_eq!(app.latest_error(), Some("Failed: nope"));
        app.start_background::<()>("Boom", || panic!("kaboom"), |app, r| app.show_error(r.unwrap_err()));
        wait_idle(&mut app);
        assert!(app.latest_error().unwrap().contains("kaboom"));
    }
}
