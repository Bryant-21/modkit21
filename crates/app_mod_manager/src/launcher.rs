//! Selection, game and MCP choice persist through `Prefs`.

use std::path::{Path, PathBuf};

use mod_manager::controller::{Controller, LaunchReview, atomically};
use mod_manager::error::{Error, Result};
use mod_manager::executables::Executable;
use mod_manager::profile_state;
use ui_kit::dear_app::imgui::{StyleVar, TreeNodeFlags, Ui};
use ui_kit::dialogs::pick_folder;
use ui_kit::widgets::{action_button, heading, scaled};

use crate::section::disclosure;
use crate::ctx::Ctx;
use crate::download_jobs::thousands;
use crate::executable_editor::ExecutableEditor;
use crate::nav::Dialog;
use crate::nexus::{button, report};
use crate::monitors::Monitor;
use crate::prefs::{Prefs, WINDOW_MODES};
use crate::shared::Deferred;
use crate::shortcuts_ui::pressed;
use crate::targets::TargetsUi;
use crate::testing::record;
use crate::toolbar::menu_item;

pub const MODES: [(&str, &str); 2] = [("profile", "Selected mod profile"), ("direct", "Direct (no virtual mods)")];

pub fn mode_label(mode: &str) -> &str {
    MODES.iter().find(|(id, _)| *id == mode).map_or(mode, |(_, label)| label)
}

#[derive(Default)]
pub struct LauncherUi {
    /// The Fallout 4 folder configured in toolkit Settings; the host fills it.
    pub configured_root: String,
    pub minimal_ini_ack: bool,
    pub experimental_ack: bool,
    pub isolate_documents: bool,
    documents_profile: Option<(PathBuf, String)>,
    pub editor: ExecutableEditor,
    /// Read when Launch options opens, not every frame.
    monitors: Vec<Monitor>,
}

fn ready(review: &LaunchReview, minimal_ini: bool, experimental: bool) -> bool {
    match review {
        LaunchReview::Direct(_) => true,
        LaunchReview::Runtime(plan) => {
            (plan.minimal_ini.is_empty() || minimal_ini) && (!plan.experimental || experimental)
        }
    }
}

impl LauncherUi {
    pub fn preferred_game(&self, ctl: &Controller, prefs: &Prefs) -> String {
        ctl.preferred_game(&prefs.runtime_game, &self.configured_root)
    }

    /// The executable a launch uses: the profile's last choice, else the last one anywhere,
    /// else the default rules; remembers the resolved id.
    pub fn selected(ctl: &Controller, prefs: &mut Prefs) -> Result<Option<Executable>> {
        let chosen = prefs.profile_executables.get(&ctl.state.profile_id).unwrap_or(&prefs.executable_id);
        let (id, executable) = ctl.selected_executable(chosen)?;
        prefs.executable_id = id;
        Ok(executable)
    }

    pub fn choose(ctl: &Controller, prefs: &mut Prefs, id: String) {
        if !ctl.state.profile_id.is_empty() {
            prefs.profile_executables.insert(ctl.state.profile_id.clone(), id.clone());
        }
        prefs.executable_id = id;
    }

    fn reset_acks(&mut self) {
        self.minimal_ini_ack = false;
        self.experimental_ack = false;
    }

    pub fn run(&mut self, ctl: &mut Controller, id: &str) -> Result<()> {
        self.reset_acks();
        ctl.prepare_launch(id)
    }

    pub fn set_documents_mode(&mut self, ctl: &mut Controller, enabled: bool) -> Result<()> {
        let library = ctl.library.clone().ok_or_else(|| Error::invalid("Open a library first."))?;
        let profile = ctl.state.profile_id.clone();
        library.runtime_write_guard()?;
        self.isolate_documents = atomically(&library, |connection| profile_state::isolate_documents(connection, &profile, Some(enabled)))?;
        ctl.state.reviews.launch_review = None;
        Ok(())
    }

    fn sync_documents(&mut self, ctl: &mut Controller) {
        let Some(library) = ctl.library.clone() else { return };
        let scope = (library.root().to_path_buf(), ctl.state.profile_id.clone());
        if self.documents_profile.as_ref() == Some(&scope) {
            return;
        }
        let isolated = atomically(&library, |connection| profile_state::isolate_documents(connection, &scope.1, None));
        self.documents_profile = Some(scope);
        if let Some(isolated) = report(ctl, isolated) {
            self.isolate_documents = isolated;
        }
    }

    pub fn draw_controls(&mut self, ui: &Ui, cx: &mut Ctx<'_>, targets: &mut TargetsUi) {
        let selected = Self::selected(cx.ctl, cx.prefs);
        let selected = report(cx.ctl, selected).flatten();
        let library = cx.ctl.library.is_some();
        let runnable = selected.is_some() && library && !cx.busy();
        let style = ui.clone_style();
        let height = ui.frame_height() + scaled(ui, 6.0);
        let run_width = scaled(ui, 84.0);
        let selector = ui.content_region_avail()[0] - run_width - height - style.item_spacing()[0] * 2.0;
        {
            let _disabled = ui.begin_disabled_with_cond(cx.busy());
            let _pad = ui.push_style_var(StyleVar::FramePadding([style.frame_padding()[0], (height - ui.text_line_height()) / 2.0]));
            ui.set_next_item_width(selector.max(scaled(ui, 80.0)));
            let preview = selected.as_ref().map_or_else(
                || "Choose executable".to_owned(),
                |item| {
                    let folder = Path::new(&item.binary).parent().and_then(Path::file_name).map(|name| format!("  ({})", name.to_string_lossy())).unwrap_or_default();
                    format!("{}  {}{folder}", glyph(item), item.title)
                },
            );
            if let Some(_combo) = ui.begin_combo("##runtime_executable", preview) {
                let items: Vec<Executable> = cx.ctl.state.executables.iter().filter(|item| !item.hidden).cloned().collect();
                for item in items {
                    let _id = ui.push_id(item.id.as_str());
                    let current = item.id == cx.prefs.executable_id && cx.ctl.state.target_id.is_empty();
                    if ui.selectable_config(format!("{}  {}###choose_executable", glyph(&item), item.title)).selected(current).build() {
                        if !cx.ctl.state.target_id.is_empty() {
                            cx.act(|ctl| Ok(ctl.select_target("")?));
                        }
                        Self::choose(cx.ctl, cx.prefs, item.id.clone());
                        cx.ctl.state.reviews.launch_review = None;
                    }
                    ui.set_item_tooltip(format!("{}\n{}\n{}", item.title, item.binary, mode_label(&item.mode)));
                }
            }
        }
        ui.same_line();
        let shortcut = cx.keys.get("run").to_owned();
        let run = action_button(ui, "Run##mm_launcher", true, run_width, height, "\u{f04b}", runnable);
        record(ui, "Run##mm_launcher");
        let key = if shortcut.is_empty() { String::new() } else { format!(" ({shortcut})") };
        let binary = selected.as_ref().map(|item| item.binary.as_str()).unwrap_or_default();
        ui.set_item_tooltip(format!("Run the selected executable{key}\n{binary}\nEach launch gets its own virtual mod files and output. Documents are shared unless isolation is enabled."));
        let hotkey = runnable && cx.nav.dialog == Dialog::None && !ui.io().want_text_input() && pressed(ui, cx.keys, "run");
        if (run || hotkey)
            && let Some(item) = &selected
        {
            let action = Deferred::Launch(item.id.clone());
            if crate::unsaved::proceed(cx, &action) {
                crate::unsaved::execute(cx, self, action);
            }
        }
        ui.same_line();
        if action_button(ui, "##launch_options_mm_launcher", false, height, height, "\u{f013}", library) {
            self.documents_profile = None;
            self.monitors = crate::monitors::monitors();
            ui.open_popup("launch_options");
        }
        record(ui, "##launch_options_mm_launcher");
        ui.set_item_tooltip("Launch options");
        if let Some(_popup) = ui.begin_popup("launch_options") {
            self.draw_options(ui, cx, selected.as_ref());
            ui.separator();
            targets.switcher(ui, cx);
        }
        if cx.prefs.disable_mcp {
            ui.text_disabled("MCP off");
        }
        draw_sessions(ui, cx.ctl);
    }

    fn draw_options(&mut self, ui: &Ui, cx: &mut Ctx<'_>, selected: Option<&Executable>) {
        let idle = !cx.busy() && !cx.ctl.runtime_active();
        if menu_item(ui, "Edit executables...", "", idle) {
            cx.nav.dialog = Dialog::Executables;
            let opened = self.editor.open(cx.ctl, selected);
            report(cx.ctl, opened);
        }
        ui.separator();
        ui.checkbox("Keep MCP disabled##mm_launcher", &mut cx.prefs.disable_mcp);
        record(ui, "Keep MCP disabled##mm_launcher");
        ui.set_item_tooltip("Keep the MCP server off for launches until you turn this option off.");
        ui.checkbox("Fast launch##mm_launcher", &mut cx.prefs.fast_launch);
        record(ui, "Fast launch##mm_launcher");
        ui.set_item_tooltip("Run starts at once without the review screen. Missing INIs get minimal local settings and incompatible F4SE plugins are shown as warnings instead of blocking.");
        self.draw_display(ui, cx);
        if cx.ctl.library.is_some() && !cx.ctl.state.profile_id.is_empty() {
            self.sync_documents(cx.ctl);
            let _disabled = ui.begin_disabled_with_cond(cx.busy());
            let mut enabled = self.isolate_documents;
            if ui.checkbox("Isolate Documents##mm_launcher", &mut enabled) {
                let changed = self.set_documents_mode(cx.ctl, enabled);
                report(cx.ctl, changed);
            }
            ui.set_item_tooltip("Off: use normal Documents saves, logs and other game files. On: use private session folders. Saved for this profile in both CLI and UI.");
        }
    }

    /// Per-launch display overrides; they change only the launch's own INI copies.
    fn draw_display(&mut self, ui: &Ui, cx: &mut Ctx<'_>) {
        ui.separator();
        ui.text_disabled("Display (this launch's INI copies only)");
        let width = scaled(ui, 180.0);
        ui.set_next_item_width(width);
        let preview = WINDOW_MODES.iter().find(|(mode, _)| *mode == cx.prefs.window_mode).map_or("From INI", |(_, label)| label);
        if let Some(_combo) = ui.begin_combo("Window mode##mm_launcher", preview) {
            for (mode, label) in WINDOW_MODES {
                if ui.selectable_config(label).selected(cx.prefs.window_mode == mode).build() {
                    cx.prefs.window_mode = mode.to_owned();
                }
            }
        }
        record(ui, "Window mode##mm_launcher");
        ui.set_next_item_width(width);
        let label = |[w, h]: [i32; 2]| if w > 0 && h > 0 { format!("{w} x {h}  {}", aspect([w, h])) } else { "From INI".to_owned() };
        if let Some(_combo) = ui.begin_combo("Resolution##mm_launcher", label(cx.prefs.resolution)) {
            for size in RESOLUTIONS {
                if ui.selectable_config(label(size)).selected(cx.prefs.resolution == size).build() {
                    cx.prefs.resolution = size;
                }
            }
        }
        record(ui, "Resolution##mm_launcher");
        ui.set_next_item_width(width);
        let monitors = &self.monitors;
        let current = monitors.iter().find(|m| m.device == cx.prefs.monitor).map_or_else(
            || if cx.prefs.monitor.is_empty() { "From INI".to_owned() } else { format!("{} (not connected)", cx.prefs.monitor) },
            Monitor::label,
        );
        if let Some(_combo) = ui.begin_combo("Monitor##mm_launcher", current) {
            if ui.selectable_config("From INI").selected(cx.prefs.monitor.is_empty()).build() {
                cx.prefs.monitor.clear();
            }
            for monitor in monitors {
                if ui.selectable_config(monitor.label()).selected(monitor.device == cx.prefs.monitor).build() {
                    cx.prefs.monitor = monitor.device.clone();
                }
            }
        }
        record(ui, "Monitor##mm_launcher");
        ui.set_item_tooltip("Opens the game window at this monitor's top-left corner (iLocation X/Y). Works for windowed and borderless; exclusive fullscreen follows the Windows primary monitor.");
        ui.checkbox("Keep playing when unfocused##mm_launcher", &mut cx.prefs.background_play);
        record(ui, "Keep playing when unfocused##mm_launcher");
        ui.set_item_tooltip("The game keeps running when you alt-tab away (bAlwaysActive).");
    }

    pub fn draw_settings(&mut self, ui: &Ui, cx: &mut Ctx<'_>, setup: bool) {
        if !setup {
            heading(ui, "Modded runtime", 17.0);
        }
        ui.text_wrapped("Run uses this project's native virtual filespace. It merges selected mod/game files with owned output and protects referenced sources by copying a file to output on its first write. Development builds it locally with MSVC; packaged apps include it. Native fixtures pass; real FO4/F4SE boot remains unverified.");
        ui.text("Fallout 4 game directory");
        let hint = self.preferred_game(cx.ctl, cx.prefs);
        ui.set_next_item_width(-1.0);
        ui.input_text("##runtime_game", &mut cx.prefs.runtime_game).hint(if hint.is_empty() { "Game directory" } else { &hint }).build();
        record(ui, "##runtime_game");
        if button(ui, "Browse game directory##mm_launcher", false, true)
            && let Some(path) = pick_folder("Choose Fallout 4 game directory", &cx.prefs.runtime_game)
        {
            cx.prefs.runtime_game = path.display().to_string();
        }
    }

    pub fn draw_setup(&mut self, ui: &Ui, cx: &mut Ctx<'_>) {
        heading(ui, "Runtime setup", 22.0);
        let footer = ui.frame_height_with_spacing() * 2.0;
        ui.child_window("runtime_setup_details").size([0.0, -footer]).build(ui, || self.draw_settings(ui, cx, true));
        if button(ui, "Continue to launch review##mm_launcher", true, !cx.busy()) {
            let selected = Self::selected(cx.ctl, cx.prefs);
            if let Some(Some(item)) = report(cx.ctl, selected) {
                cx.ctl.launch_overrides = cx.prefs.launch_overrides(&crate::monitors::monitors());
                let run = self.run(cx.ctl, &item.id);
                report(cx.ctl, run);
                cx.nav.dialog = Dialog::Launch;
            }
        }
        ui.same_line();
        if button(ui, "Cancel runtime setup##mm_launcher", false, true) {
            cx.nav.dialog = Dialog::None;
        }
    }

    pub fn draw_review(&mut self, ui: &Ui, cx: &mut Ctx<'_>) {
        heading(ui, "Review launch", 22.0);
        let Some(review) = cx.ctl.state.reviews.launch_review.clone() else {
            ui.text_wrapped("Launch preparation must complete successfully before a process can start. Configure executables and the modded runtime in Settings if needed.");
            if button(ui, "Open runtime setup##mm_launcher", false, true) {
                cx.nav.dialog = Dialog::RuntimeSetup;
            }
            if button(ui, "Cancel launch##mm_launcher", false, true) {
                if cx.busy() {
                    cx.ctl.cancel();
                }
                cx.ctl.state.reviews.launch_review = None;
                cx.nav.dialog = Dialog::None;
            }
            return;
        };
        let rows = match &review {
            LaunchReview::Direct(_) => 2,
            LaunchReview::Runtime(plan) => 3 + usize::from(!plan.minimal_ini.is_empty()) + usize::from(plan.experimental),
        };
        let footer = ui.frame_height_with_spacing() * rows as f32;
        ui.child_window("launch_review_details").size([0.0, -footer]).build(ui, || review_details(ui, &review));
        if let LaunchReview::Runtime(plan) = &review {
            ui.text_wrapped("Project filespace: existing mapped files and new writes use owned output; direct writes to protected sources are refused. Delete/rename and unsupported native paths fail closed. This is not a security sandbox or a verified game/tool runtime.");
            if !plan.minimal_ini.is_empty() {
                ui.checkbox("Use minimal local settings for missing INIs##mm_launcher", &mut self.minimal_ini_ack);
                record(ui, "Use minimal local settings for missing INIs##mm_launcher");
            }
            if plan.experimental {
                ui.checkbox("Try the experimental managed F4SE launch route##mm_launcher", &mut self.experimental_ack);
                record(ui, "Try the experimental managed F4SE launch route##mm_launcher");
            }
        }
        let enabled = !cx.busy() && ready(&review, self.minimal_ini_ack, self.experimental_ack);
        if button(ui, "Start reviewed executable##mm_launcher", true, enabled) {
            let (ini, experimental, mcp) = (self.minimal_ini_ack, self.experimental_ack, cx.prefs.disable_mcp);
            cx.act(|ctl| Ok(ctl.start_launch(ini, experimental, mcp)?));
            cx.nav.dialog = Dialog::None;
        }
        ui.same_line();
        if button(ui, "Cancel launch##mm_launcher", false, true) {
            cx.ctl.state.reviews.launch_review = None;
            cx.nav.dialog = Dialog::None;
        }
    }

    pub fn draw_editor(&mut self, ui: &Ui, cx: &mut Ctx<'_>) {
        let selected = Self::selected(cx.ctl, cx.prefs);
        let selected = report(cx.ctl, selected).flatten();
        self.editor.draw(ui, cx, selected.as_ref());
    }
}

/// `[0, 0]` keeps the INIs' resolution; the rest are common 16:9, 16:10, 21:9 and 32:9 sizes.
/// The small ultrawide sizes fit windowed on a 1440p 16:9 monitor, for testing ultrawide layouts.
const RESOLUTIONS: [[i32; 2]; 17] = [
    [0, 0],
    [1280, 720],
    [1366, 768],
    [1600, 900],
    [1920, 1080],
    [2560, 1440],
    [3200, 1800],
    [3840, 2160],
    [1680, 1050],
    [1920, 1200],
    [2560, 1600],
    [1920, 800],
    [2560, 1080],
    [3440, 1440],
    [2560, 720],
    [3840, 1080],
    [5120, 1440],
];

fn aspect([w, h]: [i32; 2]) -> &'static str {
    match w * 9 / h {
        16 => "16:9",
        14 => "16:10",
        20 | 21 => "21:9",
        32 => "32:9",
        _ => "",
    }
}

/// Font Awesome stand-in for the executable's own icon: gamepad for the game and its loader.
fn glyph(item: &Executable) -> &'static str {
    let name = Path::new(&item.binary).file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    if name == "fallout4.exe" || name.ends_with("_loader.exe") { "\u{f11b}" } else { "\u{f0ad}" }
}

fn draw_sessions(ui: &Ui, ctl: &Controller) {
    let sessions = &ctl.state.runtime.runtime_sessions;
    if sessions.is_empty() || !disclosure(ui, format!("Sessions ({})##mm_launcher", sessions.len()), TreeNodeFlags::NONE) {
        return;
    }
    for (session, status) in sessions {
        let text = |key: &str| status[key].as_str().filter(|value| !value.is_empty()).map(str::to_owned);
        let endpoint = if status["mcp_disabled"].as_bool().unwrap_or(false) {
            "MCP disabled".to_owned()
        } else {
            text("mcp_endpoint").unwrap_or_else(|| "MCP port pending".into())
        };
        let name: String = session.file_name().map(|n| n.to_string_lossy().chars().take(8).collect()).unwrap_or_default();
        let output = session.join("output");
        ui.text_wrapped(format!(
            "{name}: {} - {} - {endpoint}",
            text("title").unwrap_or_else(|| "Game".into()),
            text("state").unwrap_or_else(|| "unknown".into())
        ));
        let documents = text("documents_root").unwrap_or_else(|| output.join("ini").display().to_string());
        ui.text_wrapped(format!("Documents: {documents}"));
        ui.text_wrapped(format!("Output: {}", output.display()));
        ui.set_item_tooltip(output.display().to_string());
    }
}

fn review_details(ui: &Ui, review: &LaunchReview) {
    let launch = match review {
        LaunchReview::Direct(plan) => plan.as_ref(),
        LaunchReview::Runtime(plan) => &plan.launch,
    };
    let arguments = if launch.executable.arguments.is_empty() { "(none)" } else { &launch.executable.arguments };
    ui.text_wrapped(format!(
        "{}\nExecutable: {}\nWorking directory: {}\nArguments: {arguments}",
        launch.executable.title,
        launch.argv.first().map_or("", String::as_str),
        launch.cwd
    ));
    let LaunchReview::Runtime(plan) = review else {
        ui.text_wrapped("Direct launch: normal filesystem, without the selected mod profile.");
        return;
    };
    ui.text_wrapped(if plan.isolate_documents {
        "Private Documents: saves and logs stay in this session's output."
    } else {
        "Shared Documents: saves, logs and other game files use the normal Documents folder. Profile INI overrides stay in this session's output until the game exits, then carry into the next launch."
    });
    let output = Path::new(&plan.library_root).join("runtime").join("sessions").join(&plan.session_id).join("output");
    ui.text_wrapped(format!("Associated game installation: {}", plan.game_root));
    if !mod_manager::executables::game_binary(Path::new(&launch.executable.binary)) {
        ui.text_wrapped("Tool launch: it sees the game's Data with this profile's mods. Files it creates or changes land in this session's overwrite; mod sources are never modified.");
    }
    ui.text_wrapped(format!(
        "Selected local profile: {}\n{} installed file mappings. Existing runtime output has higher precedence.\nRuntime overwrite: {}",
        launch.profile_name,
        thousands(plan.files.len() as u64),
        output.join("overwrite").display()
    ));
    let documents = if plan.isolate_documents { output.join("ini").display().to_string() } else { plan.ini_target.clone() };
    ui.text_wrapped(format!("Documents: {documents}"));
    if plan.isolate_documents {
        ui.text_wrapped(format!("Saves: {}\nF4SE logs: {}", output.join("saves").display(), output.join("f4se-logs").display()));
    }
    for finding in &plan.compatibility {
        ui.text_wrapped(finding);
    }
    if plan.experimental {
        ui.text_wrapped("Experimental managed F4SE staging: virtual root files and explicit executable/DLL paths are implemented, but a real FO4/F4SE boot has not established this launch route.");
    }
    if plan.main_inis {
        ui.text_wrapped(format!("Game INIs: your own files in {} (as MO2 with LocalSettings off).", plan.ini_target));
    }
    if !plan.minimal_ini.is_empty() {
        ui.text_wrapped(format!("These profile INIs use a minimal local baseline: {}", plan.minimal_ini.join(", ")));
    }
    ui.text_wrapped("Cancel applies before process creation. A running game and its child processes continue if this UI closes.");
    ui.text_wrapped("If the helper crashes or supervision fails, its Windows job terminates the supervised game and children.");
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nexus::test_support::Fixture;

    #[test]
    fn each_profile_remembers_its_executable_and_new_ones_prefer_f4se() {
        let mut fixture = Fixture::new();
        let item = |id: &str, binary: &str| Executable { id: id.into(), title: id.into(), binary: binary.into(), ..Default::default() };
        fixture.ctl.state.executables = vec![item("game", "C:/g/Fallout4.exe"), item("f4se", "C:/g/f4se_loader.exe"), item("xedit", "C:/t/FO4Edit.exe")];
        let mut prefs = Prefs::default();
        let first = fixture.ctl.state.profile_id.clone();
        assert_eq!(LauncherUi::selected(&fixture.ctl, &mut prefs).unwrap().unwrap().id, "f4se");
        LauncherUi::choose(&fixture.ctl, &mut prefs, "xedit".into());
        fixture.ctl.state.profile_id = "other".into();
        LauncherUi::choose(&fixture.ctl, &mut prefs, "game".into());
        fixture.ctl.state.profile_id = first;
        assert_eq!(LauncherUi::selected(&fixture.ctl, &mut prefs).unwrap().unwrap().id, "xedit");
        fixture.ctl.state.profile_id = "other".into();
        assert_eq!(LauncherUi::selected(&fixture.ctl, &mut prefs).unwrap().unwrap().id, "game");
    }

    #[test]
    fn documents_isolation_round_trips_for_the_profile() {
        let mut fixture = Fixture::new();
        let mut launcher = LauncherUi::default();
        launcher.sync_documents(&mut fixture.ctl);
        assert!(!launcher.isolate_documents);
        launcher.set_documents_mode(&mut fixture.ctl, true).unwrap();
        launcher.documents_profile = None;
        launcher.isolate_documents = false;
        launcher.sync_documents(&mut fixture.ctl);
        assert!(launcher.isolate_documents, "{}", fixture.ctl.state.error);
    }

    #[test]
    fn a_direct_executable_review_needs_no_acknowledgement() {
        let mut fixture = Fixture::new();
        let game = fixture.dir.path().join("game");
        let item = Executable {
            title: "Direct tool".into(),
            binary: game.join("Fallout4.exe").display().to_string(),
            working_directory: game.display().to_string(),
            mode: "direct".into(),
            ..Default::default()
        };
        let instance = fixture.ctl.instance_id();
        let expected = mod_manager::executable_catalog::snapshot(fixture.ctl.library.as_ref().unwrap(), &instance).unwrap();
        let saved = fixture.ctl.save_executables(&instance, &expected, &[item], "").unwrap();
        let id = saved.iter().find(|e| e.title == "Direct tool").unwrap().id.clone();
        let mut launcher = LauncherUi { minimal_ini_ack: true, ..Default::default() };
        launcher.run(&mut fixture.ctl, &id).unwrap();
        fixture.settle();
        assert!(!launcher.minimal_ini_ack);
        let review = fixture.ctl.state.reviews.launch_review.as_ref().expect("launch review");
        assert!(matches!(review, LaunchReview::Direct(_)));
        assert!(ready(review, false, false));
    }
}
