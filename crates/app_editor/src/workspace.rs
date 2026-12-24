use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

use dear_app::GpuApi;
use dear_app::imgui::{FontId, Ui, WindowFlags};
use dear_implot::PlotContext;
use mesh_workspace::scene_settings::nav_style_from_name;
use mk_core::settings::ToolkitSettings;
use renderer::RenderMode;
use renderer::camera::NavStyle;
use serde_json::{Map, Value, json};
use toolkit_shell::dock::{DockSlot, DockWindow};
use toolkit_shell::user_guide::UserGuide;
use toolkit_shell::workspace::{ExitVote, InitCx, Workspace};
use ui_kit::widgets::{scaled, semantic_color, toolbar_button};

use crate::app::actions::CameraView;
use crate::app::keys::frame_commands;
use crate::app::{AppPaths, EditorApp};
use crate::doc::file_types::is_nif_like_path;
use crate::panels::toolbar::{self, ToolbarCommand, ToolbarView};
use crate::panels::{EditorAction, PanelCtx, file_browser, help, texture_editor};
use crate::particles::runtime::PARTICLE_PREVIEW_SEQUENCE;
use crate::viewport::{EditorViewport, find_node};

pub const VIEWPORT: &str = "Viewport##nif";
pub const SCENE_TREE: &str = "Scene Tree##nif";
pub const FILE_BROWSER: &str = "File Browser##nif";
pub const PROPERTIES: &str = "Properties##nif";
pub const TEXTURE_SET_EDITOR: &str = "Texture Set Editor##nif";
pub const ANIMATION_EDITOR: &str = "Animation Editor##nif";
pub const PARTICLE_SYSTEMS: &str = "Particle Systems##nif";
pub const SKELETON_TOOLS: &str = "Skeleton Tools##nif";
pub const VALIDATION: &str = "Validation##nif";
pub const BATCH_OPERATIONS: &str = "Batch Operations##nif";
pub const HELP: &str = "Help##nif";

/// `(label, slot, visible by default)` in dock order.
pub const WINDOWS: [(&str, DockSlot, bool); 11] = [
    (SCENE_TREE, DockSlot::Left, true),
    (FILE_BROWSER, DockSlot::Left, true),
    (PROPERTIES, DockSlot::LeftBottom, true),
    (TEXTURE_SET_EDITOR, DockSlot::LeftBottom, true),
    (ANIMATION_EDITOR, DockSlot::Right, true),
    (PARTICLE_SYSTEMS, DockSlot::Right, true),
    (SKELETON_TOOLS, DockSlot::Bottom, false),
    (VALIDATION, DockSlot::Bottom, false),
    (BATCH_OPERATIONS, DockSlot::Bottom, true),
    (VIEWPORT, DockSlot::Main, true),
    (HELP, DockSlot::Right, false),
];

const EXIT_POPUP: &str = "Unsaved NIFs##nif_exit";

macro_rules! ctx {
    ($app:expr) => {
        PanelCtx { registry: &mut $app.registry, undo: &mut $app.undo, selection: &$app.selection, actions: &mut $app.actions }
    };
}

/// Where the editor keeps its files under the toolkit root: `ui/editor/editor_settings.json`
/// when present, the recent list in the home directory.
pub fn editor_paths(root: &Path) -> AppPaths {
    let legacy = root.join("ui").join("editor").join("editor_settings.json");
    let editor_settings = if legacy.is_file() { legacy } else { root.join("settings").join("editor_settings.json") };
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map_or_else(|| root.to_path_buf(), PathBuf::from);
    let mods = root.join("mods");
    AppPaths { editor_settings, recent: home.join(".nif_editor_recent.json"), mods_root: mods.is_dir().then_some(mods) }
}

pub struct NifWorkspace {
    pub app: Option<EditorApp>,
    pub viewport: EditorViewport,
    /// The Animation Editor's ImPlot context: from the shell's `attach_addons`, or set by the demo.
    pub plot: Option<PlotContext>,
    pending_settings: Option<Map<String, Value>>,
    exit_popup: bool,
    guide: UserGuide,
}

impl Default for NifWorkspace {
    fn default() -> Self {
        Self { app: None, viewport: EditorViewport::default(), plot: None, pending_settings: None, exit_popup: false, guide: help::user_guide() }
    }
}

pub fn workspace(settings: &ToolkitSettings) -> Box<dyn Workspace> {
    let mut ws = NifWorkspace::default();
    ws.apply_settings(&settings.get_workspace_settings("nif"));
    Box::new(ws)
}

impl NifWorkspace {
    /// A workspace over an existing app (tests, the demo); `initialize` builds one from the settings.
    pub fn with_app(app: EditorApp) -> Self {
        let mut ws = Self::default();
        ws.install(app);
        ws
    }

    fn install(&mut self, mut app: EditorApp) {
        app.panels.settings.apply_startup(&mut self.viewport.scene_targets(&mut app.lighting_tuning));
        self.app = Some(app);
        if let Some(settings) = self.pending_settings.take() {
            self.apply_settings(&settings);
        }
    }

    fn draw_menu_bar_items(&mut self, ui: &Ui) {
        let Some(app) = self.app.as_mut() else { return };
        let scene = self.viewport.scene_targets(&mut app.lighting_tuning);
        let panels = &mut app.panels;
        let mut view = ToolbarView {
            modes: &mut app.render_modes,
            toggles: &mut app.toggles,
            show_collision: &mut app.show_collision,
            show_connect_points: Some(&mut app.show_connect_points),
            show_lights: Some(&mut app.show_lights),
            bones_visible: Some(panels.skeleton_ops.bones_visible),
            controls_overlay_visible: Some(&mut panels.controls_overlay.visible),
            settings: &mut panels.settings,
            scene,
            recent: &app.recent,
            import_options: &mut app.settings.import_options,
        };
        let mut ctx = PanelCtx { registry: &mut app.registry, undo: &mut app.undo, selection: &app.selection, actions: &mut app.actions };
        panels.toolbar.draw_menu_items(ui, &mut ctx, &mut view, false);
        panels.toolbar.draw_modals(ui, &mut ctx, &mut view);
    }

    /// Floating panels and modal dialogs, then this frame's panel actions.
    fn draw_floating(&mut self, ui: &Ui) {
        let Some(app) = self.app.as_mut() else { return };
        let nav = self.viewport.camera().nav_style;
        app.panels.controls_overlay.draw(ui, nav, self.viewport.last_rect, None);
        app.panels.command_palette.draw(ui, &mut app.actions);
        app.panels.collision_dialog.draw(ui, &mut ctx!(app), &mut app.show_collision);
        app.panels.particle_builder.draw(ui, &mut ctx!(app));
        app.panels.settings.draw(ui, &mut self.viewport.scene_targets(&mut app.lighting_tuning));
        draw_about(ui, app);
        draw_reload_prompt(ui, app);
        draw_save_dialog(ui, app);
        draw_detach_dialog(ui, app);
        app.apply_actions();
    }

    fn draw_toolbar(&mut self, ui: &Ui, icon_font: FontId) {
        let Some(app) = self.app.as_mut() else { return };
        let font = Some(icon_font);
        let has_nif = app.registry.active_session().is_some();
        let multi = app.registry.has_multiple_nifs();
        let button = |icon: &str, id: &str, enabled: bool, active: bool, tooltip: &str, glyph: bool| -> bool {
            let _disabled = ui.begin_disabled_with_cond(!enabled);
            let _color = active.then(|| ui.push_style_color(dear_app::imgui::StyleColor::Button, semantic_color(ui, "accent")));
            let clicked = toolbar_button(ui, glyph.then_some(font).flatten(), &format!("{icon}##{id}"));
            ui.set_item_tooltip(tooltip);
            clicked
        };
        let sep = || {
            ui.same_line();
            ui.text("|");
            ui.same_line();
        };
        let mut commands = Vec::new();
        if button("\u{f0c7}", "nif_save", has_nif, false, if multi { "Save All (Ctrl+S)" } else { "Save (Ctrl+S)" }, true) {
            commands.push(if multi { ToolbarCommand::SaveAll } else { ToolbarCommand::Save });
        }
        ui.same_line();
        if button("\u{f56e}", "nif_save_as", has_nif, false, if multi { "Save All As (Ctrl+Shift+S)" } else { "Save As (Ctrl+Shift+S)" }, true) {
            if multi {
                toolbar::save_all_as(&mut ctx!(app));
            } else {
                toolbar::save_as(&mut ctx!(app));
            }
        }
        ui.same_line();
        if button("\u{f07c}", "nif_open", true, false, "Open", true) {
            commands.push(ToolbarCommand::OpenDialog);
        }
        ui.same_line();
        let undo_tip = match app.undo.undo_description() {
            d if d.is_empty() => "Undo".to_owned(),
            d => format!("Undo: {d}"),
        };
        if button("\u{f2ea}", "nif_undo", app.undo.can_undo(), false, &undo_tip, true) {
            commands.push(ToolbarCommand::Undo);
        }
        ui.same_line();
        let redo_tip = match app.undo.redo_description() {
            d if d.is_empty() => "Redo".to_owned(),
            d => format!("Redo: {d}"),
        };
        if button("\u{f2f9}", "nif_redo", app.undo.can_redo(), false, &redo_tip, true) {
            commands.push(ToolbarCommand::Redo);
        }
        sep();
        let lit = app.toggles.lighting;
        if button(if lit { "\u{f0eb}" } else { "\u{f186}" }, "lighting", true, lit, "Toggle lighting", true) {
            app.toggles.lighting = !lit;
        }
        let mode = app.render_modes.mode();
        for (icon, id, target, tip, glyph) in [
            ("\u{f1b2}", "wireframe", RenderMode::Wireframe, "Toggle wireframe", true),
            ("UV", "uv", RenderMode::UvChecker, "Toggle UV checker", false),
            ("\u{f14e}", "normals", RenderMode::Normals, "Toggle normals view", true),
        ] {
            ui.same_line();
            if button(icon, id, true, mode == target, tip, glyph) {
                app.render_modes.set_mode(if mode == target { RenderMode::Textured } else { target });
            }
        }
        sep();
        let mut first = true;
        for (label, id, view, tip) in [
            ("L", "cam_left", CameraView::Left, "Left view"),
            ("R", "cam_right", CameraView::Side, "Right view"),
            ("F", "cam_front", CameraView::Front, "Front view"),
            ("B", "cam_back", CameraView::Back, "Back view"),
            ("T", "cam_top", CameraView::Top, "Top view"),
        ] {
            if !first {
                ui.same_line();
            }
            first = false;
            if button(label, id, true, false, tip, false) {
                app.viewport_requests.camera_view = Some(view);
            }
        }
        ui.same_line();
        if button("A", "cam_frame_all", has_nif, false, "Frame all", false) {
            commands.push(ToolbarCommand::FrameAll);
        }
        ui.same_line();
        let selected_bounds = selected_bounds(app);
        if button("S", "cam_frame_selected", selected_bounds.is_some(), false, "Frame selected", false)
            && let Some(bounds) = selected_bounds
        {
            app.frame_request = Some(bounds);
        }
        sep();
        let scene = self.viewport.scene_targets(&mut app.lighting_tuning);
        let grid = *scene.grid_visible;
        if button("\u{f84c}", "grid", true, grid, "Toggle grid", true) {
            app.panels.settings.set_grid_visible(!grid, scene.grid_visible);
        }
        ui.same_line();
        if button("\u{f5ee}", "collision", true, app.show_collision, "Toggle collision", true) {
            app.show_collision = !app.show_collision;
        }
        ui.same_line();
        let overlay = app.panels.controls_overlay.visible;
        if button("\u{f11c}", "controls_overlay", true, overlay, "Toggle controls overlay", true) {
            app.panels.controls_overlay.visible = !overlay;
        }
        ui.same_line();
        if button("\u{f185}", "reset_light", true, false, "Reset light position", true) {
            let lighting = self.viewport.scene_targets(&mut app.lighting_tuning).lighting;
            (lighting.key_heading, lighting.key_pitch) = (30.0, -55.0);
            lighting.shadow_dirty = true;
        }
        self.draw_animation_controls(ui, font);
        let Some(app) = self.app.as_mut() else { return };
        app.actions.extend(commands.into_iter().map(EditorAction::Toolbar));
    }

    fn draw_animation_controls(&mut self, ui: &Ui, font: Option<FontId>) {
        let Some(app) = self.app.as_mut() else { return };
        let names: Vec<String> = app.coordinator.get_all_sequences(&app.registry).into_keys().collect();
        if names.is_empty() {
            return;
        }
        ui.same_line();
        ui.text("|");
        ui.same_line();
        let (current, playing, paused) = playback_state(app, &names);
        let mut idx = names.iter().position(|n| *n == current).unwrap_or(0);
        if toolbar_button(ui, font, if playing { "\u{f04c}##anim_play_pause" } else { "\u{f04b}##anim_play_pause" }) {
            if playing {
                app.coordinator.pause(&mut app.registry);
            } else if paused {
                app.coordinator.resume(&mut app.registry);
            } else {
                app.coordinator.play(&mut app.registry, &names[idx]);
            }
        }
        ui.set_item_tooltip("Play / pause animation");
        ui.same_line();
        let loop_on = app.registry.active_session().is_some_and(|s| s.extra.anim_manager.loop_playback);
        let clicked = {
            let _color = loop_on.then(|| ui.push_style_color(dear_app::imgui::StyleColor::Button, semantic_color(ui, "accent")));
            toolbar_button(ui, font, "\u{f2f1}##anim_loop")
        };
        if clicked {
            let ids: Vec<String> = app.registry.all_sessions().iter().map(|s| s.nif_id.clone()).collect();
            for id in ids {
                if let Some(s) = app.registry.get_session_mut(&id) {
                    s.extra.anim_manager.loop_playback = !loop_on;
                }
            }
        }
        ui.set_item_tooltip("Toggle animation loop");
        ui.same_line();
        ui.set_next_item_width(scaled(ui, 220.0));
        if ui.combo_simple_string("##anim_sequence", &mut idx, &names) {
            app.coordinator.select(&mut app.registry, &names[idx]);
        }
    }
}

fn selected_bounds(app: &EditorApp) -> Option<(glam::Vec3, f32)> {
    let session = app.registry.get_session(app.selection.nif_id.as_deref()?)?;
    let node = find_node(&session.scene_root, u32::try_from(app.selection.block_id?).ok()?)?;
    (node.bound_radius > 0.0).then_some((node.bound_center, node.bound_radius))
}

/// `(current sequence, playing, paused)` for the toolbar.
fn playback_state(app: &EditorApp, names: &[String]) -> (String, bool, bool) {
    let manager = app.registry.active_session().map(|s| &s.extra.anim_manager);
    let current = app
        .coordinator
        .current_sequence_name
        .clone()
        .filter(|n| names.contains(n))
        .or_else(|| manager.and_then(|m| m.current_sequence()).map(|s| s.name.clone()).filter(|n| names.contains(n)))
        .unwrap_or_else(|| names[0].clone());
    if current == PARTICLE_PREVIEW_SEQUENCE {
        let runtimes: Vec<_> = app.registry.all_sessions().into_iter().filter_map(|s| s.extra.particles()).collect();
        if runtimes.iter().any(|r| r.is_paused()) {
            return (current, false, true);
        }
        if runtimes.iter().any(|r| r.is_playing()) {
            return (current, true, false);
        }
        if !runtimes.is_empty() {
            return (current, false, false);
        }
    }
    let playing = manager.is_some_and(|m| m.is_playing());
    let paused = manager.is_some_and(|m| m.is_paused() && m.current_sequence().is_some());
    (current, playing, paused)
}

fn file_name(path: &str) -> String {
    Path::new(path).file_name().map_or_else(|| path.to_owned(), |n| n.to_string_lossy().into_owned())
}

fn draw_about(ui: &Ui, app: &mut EditorApp) {
    if !app.dialogs.show_about {
        return;
    }
    ui.open_popup("About NIF Editor");
    let Some(_popup) = ui.begin_modal_popup_config("About NIF Editor").flags(WindowFlags::NO_RESIZE | WindowFlags::ALWAYS_AUTO_RESIZE).begin() else {
        app.dialogs.show_about = false;
        return;
    };
    ui.text_colored(semantic_color(ui, "accent"), "NIF Editor");
    ui.separator();
    ui.spacing();
    ui.text("Slider Controls");
    ui.separator();
    for line in ["Ctrl+Click  \u{2014} type a value directly into any slider", "Click+drag  \u{2014} scrub the slider", "Sliders clamp to their displayed min/max range"] {
        ui.bullet_text(line);
    }
    ui.spacing();
    ui.text("Keyboard Shortcuts");
    ui.separator();
    for line in [
        "Ctrl+Z / Ctrl+Y  \u{2014} Undo / Redo",
        "Ctrl+S           \u{2014} Save active NIF",
        "Ctrl+O           \u{2014} Open NIF",
        "Delete           \u{2014} Remove selected block",
        "F                \u{2014} Frame selected",
    ] {
        ui.bullet_text(line);
    }
    ui.spacing();
    if ui.button_with_size("Close", [scaled(ui, 120.0), 0.0]) {
        app.dialogs.show_about = false;
        ui.close_current_popup();
    }
}

fn draw_reload_prompt(ui: &Ui, app: &mut EditorApp) {
    let Some(path) = app.dialogs.nif_reload_pending.clone() else { return };
    ui.open_popup("##nif_changed");
    let Some(_popup) = ui.begin_modal_popup_config("##nif_changed").flags(WindowFlags::NO_RESIZE | WindowFlags::ALWAYS_AUTO_RESIZE).begin() else { return };
    ui.text(format!("\"{}\" was modified externally.", file_name(&path.to_string_lossy())));
    ui.text("Reload the file?");
    ui.spacing();
    if ui.button_with_size("Reload", [scaled(ui, 120.0), 0.0]) {
        app.dialogs.nif_reload_pending = None;
        app.load_nif(&path);
        ui.close_current_popup();
    }
    ui.same_line();
    if ui.button_with_size("Dismiss", [scaled(ui, 120.0), 0.0]) {
        app.dialogs.nif_reload_pending = None;
        ui.close_current_popup();
    }
}

fn draw_save_dialog(ui: &Ui, app: &mut EditorApp) {
    if !app.dialogs.save_open {
        return;
    }
    ui.open_popup("Save NIFs");
    let Some(_popup) = ui.begin_modal_popup("Save NIFs") else { return };
    let rows: Vec<(String, String, bool)> = app
        .registry
        .all_sessions()
        .iter()
        .map(|s| {
            let role = s.attachment_point.as_deref().filter(|_| s.parent_nif_id.is_some()).map_or_else(|| "(main)".to_owned(), |cp| format!("({cp})"));
            (s.nif_id.clone(), format!("{} {role}{}", file_name(&s.file_path), if s.dirty { " *" } else { "" }), s.dirty)
        })
        .collect();
    for (id, label, dirty) in rows {
        let checked = app.dialogs.save_checks.entry(id).or_insert(dirty);
        ui.checkbox(label, checked);
    }
    if ui.button("Save Selected") {
        let ids: Vec<String> = app.dialogs.save_checks.iter().filter(|(_, c)| **c).map(|(id, _)| id.clone()).collect();
        for id in ids {
            app.save_session(&id);
        }
        app.dialogs.save_open = false;
        app.dialogs.save_checks.clear();
    }
    ui.same_line();
    if ui.button("Cancel") {
        app.dialogs.save_open = false;
        app.dialogs.save_checks.clear();
    }
}

fn draw_detach_dialog(ui: &Ui, app: &mut EditorApp) {
    let Some(nif_id) = app.dialogs.pending_detach.clone() else { return };
    ui.open_popup("Detach NIF");
    let Some(_popup) = ui.begin_modal_popup("Detach NIF") else { return };
    let name = app.registry.get_session(&nif_id).map_or_else(|| nif_id.clone(), |s| file_name(&s.file_path));
    ui.text(format!("{name} has unsaved changes."));
    if ui.button("Save and Detach") {
        app.save_session(&nif_id);
        app.detach_nif(&nif_id, false, true);
        app.dialogs.pending_detach = None;
    }
    ui.same_line();
    if ui.button("Discard and Detach") {
        app.detach_nif(&nif_id, false, true);
        app.dialogs.pending_detach = None;
    }
    ui.same_line();
    if ui.button("Cancel##detach") {
        app.dialogs.pending_detach = None;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExitChoice {
    SaveAll,
    Discard,
    Cancel,
}

/// One step of the quit guard: ready when nothing is unsaved or busy, else the user's choice.
pub fn exit_step(app: &mut EditorApp, choice: Option<ExitChoice>) -> ExitVote {
    let busy = app.is_loading() || app.is_attaching();
    if !busy && app.dirty_sessions().is_empty() {
        return ExitVote::Ready;
    }
    match choice {
        Some(ExitChoice::Cancel) => ExitVote::Cancel,
        Some(ExitChoice::Discard) if !busy => ExitVote::Ready,
        Some(ExitChoice::SaveAll) if !busy => {
            for id in app.dirty_sessions() {
                app.save_session(&id);
            }
            if app.dirty_sessions().is_empty() { ExitVote::Ready } else { ExitVote::Waiting }
        }
        _ => ExitVote::Waiting,
    }
}

pub fn exit_state_hash(app: &EditorApp) -> u64 {
    let mut hasher = DefaultHasher::new();
    app.dirty_sessions().hash(&mut hasher);
    (app.is_loading() || app.is_attaching()).hash(&mut hasher);
    hasher.finish()
}

fn nav_style_name(nav: NavStyle) -> &'static str {
    match nav {
        NavStyle::Default => "default",
        NavStyle::Blender => "blender",
        NavStyle::ThreeDsMax => "3dsmax",
    }
}

impl Workspace for NifWorkspace {
    fn id(&self) -> &str {
        "nif"
    }

    fn name(&self) -> &str {
        "NIF Editor"
    }

    fn icon(&self) -> &str {
        "NIF"
    }

    fn dock_windows(&self) -> Vec<DockWindow> {
        WINDOWS.iter().map(|(label, slot, visible)| DockWindow { label: (*label).into(), slot: *slot, visible_by_default: *visible }).collect()
    }

    fn required_addons(&self) -> toolkit_shell::addons::Addons {
        toolkit_shell::addons::Addons::IMPLOT
    }

    fn attach_plot_context(&mut self, plot: PlotContext) {
        self.plot = Some(plot);
    }

    fn initialize(&mut self, cx: &mut InitCx<'_, '_>) -> anyhow::Result<()> {
        let root = mk_core::paths::AppPaths::discover().app_root().to_path_buf();
        self.install(EditorApp::new(editor_paths(&root), Some(cx.settings.clone())));
        log::info!("NIF workspace initialized");
        Ok(())
    }

    fn draw(&mut self, ui: &Ui) -> anyhow::Result<()> {
        let Some(app) = self.app.as_mut() else { return Ok(()) };
        app.update();
        let blender = self.viewport.camera().nav_style == NavStyle::Blender;
        let commands = frame_commands(ui, app.registry.has_multiple_nifs(), blender);
        app.apply_keys(&commands);
        app.tick(f64::from(ui.io().delta_time()));
        self.draw_floating(ui);
        Ok(())
    }

    fn window_flags(&self, label: &str) -> WindowFlags {
        if label == VIEWPORT { WindowFlags::NO_SCROLLBAR | WindowFlags::NO_SCROLL_WITH_MOUSE } else { WindowFlags::empty() }
    }
    fn window_padding(&self, label: &str) -> Option<[f32; 2]> {
        (label == VIEWPORT).then_some([0.0, 0.0])
    }
    fn draw_window(&mut self, ui: &Ui, label: &str) -> anyhow::Result<()> {
        let Some(app) = self.app.as_mut() else { return Ok(()) };
        match label {
            VIEWPORT => self.viewport.draw_placeholder(ui, app),
            SCENE_TREE => app.panels.scene_tree.draw(ui, &mut ctx!(app)),
            FILE_BROWSER => file_browser::draw_file_browser(ui, &mut ctx!(app)),
            PROPERTIES => app.panels.properties.draw(ui, &mut ctx!(app)),
            TEXTURE_SET_EDITOR => texture_editor::draw_texture_editor(ui, &mut ctx!(app)),
            SKELETON_TOOLS => app.panels.skeleton_ops.draw(ui, &mut ctx!(app)),
            VALIDATION => app.panels.validation.draw(ui, &mut ctx!(app)),
            BATCH_OPERATIONS => app.panels.batch_ops.draw(ui, &mut ctx!(app), &mut app.show_collision),
            PARTICLE_SYSTEMS => app.panels.particle_systems.draw(ui, &mut ctx!(app), Some(&mut app.panels.properties)),
            ANIMATION_EDITOR => match &self.plot {
                Some(plot) => app.panels.animation_editor.draw(ui, &plot.get_plot_ui(ui), &mut ctx!(app), &mut app.coordinator),
                None => ui.text_disabled("The Animation Editor needs ImPlot (no plot context attached)."),
            },
            HELP => help::draw_help(ui, &self.guide),
            _ => {}
        }
        Ok(())
    }

    fn draw_window_gpu(&mut self, ui: &Ui, label: &str, gpu: &mut GpuApi<'_>) -> anyhow::Result<()> {
        match (label, self.app.as_mut()) {
            (VIEWPORT, Some(app)) => {
                self.viewport.draw(ui, gpu, app);
                Ok(())
            }
            _ => self.draw_window(ui, label),
        }
    }

    fn draw_menu(&mut self, ui: &Ui) {
        self.draw_menu_bar_items(ui);
    }

    fn toolbar(&mut self, ui: &Ui, icon_font: FontId) -> bool {
        self.draw_toolbar(ui, icon_font);
        self.app.is_some()
    }

    fn draw_settings(&mut self, ui: &Ui) -> bool {
        let Some(app) = self.app.as_mut() else {
            ui.text("NIF editor not initialized.");
            return true;
        };
        app.panels.settings.draw_body(ui, &mut self.viewport.scene_targets(&mut app.lighting_tuning));
        true
    }

    fn settings_defaults(&self) -> Map<String, Value> {
        let Value::Object(map) = json!({
            "nav_style": "3dsmax",
            "fov": 45.0,
            "bg_color": [0.18, 0.18, 0.20],
            "grid_visible": true,
            "panel_visibility": {"animation": true, "validation": false, "skeleton_ops": false},
        }) else {
            unreachable!("json! object")
        };
        map
    }

    fn apply_settings(&mut self, settings: &Map<String, Value>) {
        if self.app.is_none() {
            self.pending_settings = Some(settings.clone());
            return;
        }
        let camera = self.viewport.camera_mut();
        if let Some(nav) = settings.get("nav_style").and_then(Value::as_str).and_then(nav_style_from_name) {
            camera.nav_style = nav;
        }
        if let Some(fov) = settings.get("fov").and_then(Value::as_f64) {
            camera.fov = fov as f32;
        }
    }

    fn collect_settings(&self) -> Map<String, Value> {
        if self.app.is_none() {
            return self.pending_settings.clone().unwrap_or_default();
        }
        let camera = self.viewport.camera();
        let mut map = Map::new();
        map.insert("nav_style".into(), json!(nav_style_name(camera.nav_style)));
        map.insert("fov".into(), json!(camera.fov));
        map
    }

    fn user_guide(&self) -> Option<UserGuide> {
        Some(self.guide.clone())
    }

    fn open_file(&mut self, path: &Path) -> anyhow::Result<bool> {
        let Some(app) = self.app.as_mut() else { return Ok(false) };
        if !is_nif_like_path(path) {
            return Ok(false);
        }
        app.load_nif(path);
        Ok(true)
    }

    fn handle_file_drop(&mut self, paths: &[PathBuf], _pos: [f32; 2]) -> bool {
        self.app.as_mut().is_some_and(|app| app.handle_file_drop(paths))
    }

    fn exit_state(&self) -> Option<u64> {
        self.app.as_ref().map(exit_state_hash)
    }

    fn confirm_exit(&mut self, ui: &Ui) -> ExitVote {
        let Some(app) = self.app.as_mut() else { return ExitVote::Ready };
        if !self.exit_popup {
            let vote = exit_step(app, None);
            if vote != ExitVote::Waiting {
                return vote;
            }
            self.exit_popup = true;
            ui.open_popup(EXIT_POPUP);
        }
        let Some(_popup) = ui.begin_modal_popup_config(EXIT_POPUP).flags(WindowFlags::ALWAYS_AUTO_RESIZE).begin() else { return ExitVote::Waiting };
        ui.text_wrapped("Save your changed NIFs before quitting?");
        for id in app.dirty_sessions() {
            let name = app.registry.get_session(&id).map_or(id.clone(), |s| file_name(&s.file_path));
            ui.text_wrapped(format!("* {name}"));
        }
        if let Some(label) = app.busy_label() {
            ui.text_wrapped(format!("{label}\u{2026}"));
        }
        ui.separator();
        let mut choice = None;
        if ui.button("Save all and quit") {
            choice = Some(ExitChoice::SaveAll);
        }
        ui.same_line();
        if ui.button("Discard all and quit") {
            choice = Some(ExitChoice::Discard);
        }
        ui.same_line();
        if ui.button("Cancel##nif_exit") {
            choice = Some(ExitChoice::Cancel);
        }
        let vote = exit_step(app, choice);
        if vote != ExitVote::Waiting {
            self.exit_popup = false;
            ui.close_current_popup();
        }
        vote
    }

    fn reset_exit_confirmation(&mut self) {
        self.exit_popup = false;
    }

    fn take_quit_request(&mut self) -> bool {
        self.app.as_mut().is_some_and(|app| std::mem::take(&mut app.quit_requested))
    }

    fn cleanup(&mut self) {
        if let Some(app) = self.app.as_mut() {
            app.save_settings();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::tests::{test_app, write_nif};
    use crate::app::MAIN_ID;

    #[test]
    fn settings_round_trip_before_and_after_install() {
        let dir = tempfile::tempdir().unwrap();
        let mut ws = NifWorkspace::default();
        let Value::Object(saved) = json!({"nav_style": "blender", "fov": 60.0}) else { unreachable!() };
        ws.apply_settings(&saved);
        assert_eq!(ws.collect_settings(), saved);
        ws.install(test_app(dir.path()));
        assert_eq!(ws.viewport.camera().nav_style, NavStyle::Blender);
        assert_eq!(ws.collect_settings().get("fov"), Some(&json!(60.0)));
    }

    #[test]
    fn open_file_accepts_nifs_only() {
        let dir = tempfile::tempdir().unwrap();
        let mut ws = NifWorkspace::with_app(test_app(dir.path()));
        assert!(!ws.open_file(Path::new("x.esp")).unwrap());
        assert!(ws.open_file(&write_nif(dir.path(), "a.nif")).unwrap());
        ws.app.as_mut().unwrap().wait_for_background();
        assert!(ws.app.as_ref().unwrap().registry.get_session(MAIN_ID).is_some());
        ws.app.as_mut().unwrap().apply_toolbar(ToolbarCommand::Quit);
        assert!(ws.take_quit_request() && !ws.take_quit_request());
    }

    #[test]
    fn exit_guard_waits_on_unsaved_nifs() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        assert_eq!(exit_step(&mut app, None), ExitVote::Ready);
        app.load_nif(&write_nif(dir.path(), "a.nif"));
        app.wait_for_background();
        let clean = exit_state_hash(&app);
        app.registry.get_session_mut(MAIN_ID).unwrap().dirty = true;
        assert_ne!(exit_state_hash(&app), clean);
        assert_eq!(exit_step(&mut app, None), ExitVote::Waiting);
        assert_eq!(exit_step(&mut app, Some(ExitChoice::Cancel)), ExitVote::Cancel);
        assert_eq!(exit_step(&mut app, Some(ExitChoice::Discard)), ExitVote::Ready);
        assert_eq!(exit_step(&mut app, Some(ExitChoice::SaveAll)), ExitVote::Ready);
        assert!(app.dirty_sessions().is_empty());
    }

    #[test]
    fn shell_attaches_the_plot_context() {
        let dir = tempfile::tempdir().unwrap();
        let settings = ToolkitSettings::from_path(dir.path().join("toolkit_settings.json"), dir.path().join("editor.json"));
        let workspaces: Vec<Box<dyn Workspace>> = vec![Box::new(NifWorkspace::with_app(test_app(dir.path())))];
        let mut host = toolkit_shell::host::ToolkitHost::new(settings, workspaces);
        let mut ctx = dear_app::imgui::Context::create();
        ctx.set_ini_filename(None::<PathBuf>).unwrap();
        ctx.font_atlas().try_claim_legacy_renderer().expect("legacy font atlas").build();
        ctx.io_mut().set_display_size([800.0, 600.0]);
        ctx.io_mut().set_delta_time(1.0 / 60.0);
        host.attach_addons(&ctx, None);
        host.switch_workspace("nif", false).unwrap();
        for _ in 0..2 {
            let ui = ctx.frame();
            ui.window(ANIMATION_EDITOR).build(|| assert!(host.draw_workspace_window(ui, ANIMATION_EDITOR, None)));
            let _ = ctx.render_legacy();
        }
        drop(host);
    }

}
