//! Release and Publish: after a release, read the mod's Nexus page, ask, then upload the zip as the main file
//! and post the Release Notes as the changelog.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use log::Level;
use mk_build::native_release::NativeProject;
use mk_build::nexus::{self, Client, Plan};

use crate::app::ModBuilderApp;

pub struct NexusConfirm {
    pub plan: Plan,
    pub zip: PathBuf,
    pub changelog: String,
    pub text: String,
}

impl ModBuilderApp {
    /// GETs only; on success opens the confirm popup.
    pub fn plan_nexus_publish(&mut self, version: String, changelog: String) {
        let Some(entry) = nexus::find(self.selected_mod()) else { return };
        let Some(mod_dir) = self.selected_mod_dir() else { return };
        let project_root = self.project_root.clone();
        let result = Arc::new(Mutex::new(None::<NexusConfirm>));
        let result_in_job = Arc::clone(&result);
        self.release_active = true;
        self.run_fn(
            Box::new(move |emit| {
                let target = NativeProject::detect(&mod_dir).map_err(|e| e.to_string())?.target;
                let zip = mod_dir.join("release").join(format!("{target}-{version}.zip"));
                if !zip.is_file() {
                    return Err(format!("{} was not written", zip.display()));
                }
                let plan = Client::from_env(&project_root)?.plan(entry, &version)?;
                let text = plan.describe(&zip, &changelog);
                emit(&text);
                *result_in_job.lock().unwrap() = Some(NexusConfirm { plan, zip, changelog, text });
                Ok(())
            }),
            Some(Box::new(move |app: &mut ModBuilderApp| {
                app.release_active = false;
                match result.lock().unwrap().take() {
                    Some(confirm) => {
                        app.nexus_confirm = Some(confirm);
                        app.nexus_confirm_popup_open = true;
                    }
                    None => app.fail_release("Reading the mod's Nexus page failed. Check the release log for details.".into()),
                }
            })),
            "Reading the Nexus page",
        );
    }

    pub fn on_nexus_publish(&mut self) {
        let Some(confirm) = self.nexus_confirm.take() else { return };
        let project_root = self.project_root.clone();
        let failure = Arc::new(Mutex::new(None::<String>));
        let failure_in_job = Arc::clone(&failure);
        self.release_active = true;
        self.run_fn(
            Box::new(move |emit| {
                Client::from_env(&project_root)?
                    .publish(&confirm.plan, &confirm.zip, &confirm.changelog, emit)
                    .inspect_err(|e| *failure_in_job.lock().unwrap() = Some(format!("Publishing to Nexus failed: {e}")))
            }),
            Some(Box::new(move |app: &mut ModBuilderApp| match failure.lock().unwrap().take() {
                Some(message) => app.fail_release(message),
                None => {
                    app.release_active = false;
                    app.log(Level::Info, "=== Published to Nexus ===");
                }
            })),
            "Publishing to Nexus",
        );
    }
}
