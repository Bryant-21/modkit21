//! Menu bar, right-aligned file name and FPS, and the Import NIF / Import into New NIF modals.
//! Work on the open NIFs goes through [`PanelCtx`]; what only the app can do goes out as [`ToolbarCommand`]s.

use std::path::{Path, PathBuf};

use dear_app::imgui::{Ui, WindowFlags};
use mk_core::game_profiles::PROFILES;
use nif_core::model::{NifFile, NifValue};
use nif_core::operations::collision::remove_collision;
use nif_core::operations::import::{ImportOptions, import_nif};
use nif_core::schema::SCHEMA;
use renderer::RenderMode;
use renderer::lighting::LightType;
use renderer::modes::RenderModeManager;
use renderer::toggles::RenderToggles;
use ui_kit::dialogs::{FileFilter, pick_file, pick_save_file};
use ui_kit::widgets::{scaled, semantic_color};

use super::settings::{SceneTargets, SettingsPanel};
use super::toolbar_tbr::fmt;
use super::{EditorAction, PanelCtx};
use crate::doc::file_types::is_nif_like_path;
use crate::doc::recent::RecentFiles;
use crate::export::{export_fbx, export_shape_to_obj, import_fbx_scene, import_fbx_to_shape, import_obj_to_shape};

const NIF_LIKE: FileFilter = ("NIF/BTO/BTR files", "*.nif *.bto *.btr");
const ALL_FILES: FileFilter = ("All files", "*.*");
const NIF_FILES: FileFilter = ("NIF files", "*.nif");

#[derive(Debug, Clone, PartialEq)]
pub enum ToolbarCommand {
    NewNif,
    OpenDialog,
    Save,
    SaveAll,
    CloseNif,
    Quit,
    Undo,
    Redo,
    FrameAll,
    FrontView,
    SideView,
    TopView,
    DeselectAll,
    ValidateNif,
    OpenRootCollisionDialog,
    ShowBones(bool),
    ShowSkeletonTools,
    ShowAbout,
    /// Replace every session with a blank NIF for `game_id` filled by [`build_import_new`].
    ImportNew { game_id: String, path: String },
    SaveSettings,
}

/// What the menus show and toggle; the app lends it for the frame.
pub struct ToolbarView<'a> {
    pub modes: &'a mut RenderModeManager,
    pub toggles: &'a mut RenderToggles,
    pub show_collision: &'a mut bool,
    pub show_connect_points: Option<&'a mut bool>,
    pub show_lights: Option<&'a mut bool>,
    /// `Some(current)` when the skeleton panel exists.
    pub bones_visible: Option<bool>,
    pub controls_overlay_visible: Option<&'a mut bool>,
    pub settings: &'a mut SettingsPanel,
    pub scene: SceneTargets<'a>,
    pub recent: &'a RecentFiles,
    pub import_options: &'a mut ImportOptions,
}

#[derive(Default)]
pub struct Toolbar {
    show_import_options: bool,
    import_source_path: String,
    show_import_new_modal: bool,
    import_new_source_path: String,
    import_new_game_idx: usize,
}

fn command(ctx: &mut PanelCtx, c: ToolbarCommand) {
    ctx.actions.push(EditorAction::Toolbar(c));
}

fn status(ctx: &mut PanelCtx, text: impl Into<String>) {
    ctx.actions.push(EditorAction::Status(text.into()));
}

fn active_id(ctx: &PanelCtx) -> Option<String> {
    ctx.registry.active_session().map(|s| s.nif_id.clone())
}

/// Game profiles sorted by id.
pub fn import_new_games() -> Vec<(&'static str, &'static str)> {
    let mut games: Vec<_> = PROFILES.iter().map(|p| (p.id, p.display_name)).collect();
    games.sort();
    games
}

fn file_name(path: &str) -> String {
    Path::new(path).file_name().map_or_else(|| path.to_owned(), |n| n.to_string_lossy().into_owned())
}

fn selected_tri_shape(ctx: &PanelCtx) -> Result<(String, usize), &'static str> {
    let block = ctx.selection.block_id.filter(|b| *b >= 0).map(|b| b as usize);
    let (Some(nif_id), Some(block)) = (active_id(ctx), block) else { return Err("") };
    let is_shape = ctx.nif(&nif_id).and_then(|n| n.blocks.get(block)).is_some_and(|b| SCHEMA.is_subtype_of(&b.type_name, "BSTriShape"));
    if is_shape { Ok((nif_id, block)) } else { Err("BSTriShape") }
}

impl Toolbar {
    /// Standalone mode: a main menu bar plus the modals.
    pub fn draw(&mut self, ui: &Ui, ctx: &mut PanelCtx, view: &mut ToolbarView) {
        if let Some(_bar) = ui.begin_main_menu_bar() {
            self.draw_menu_items(ui, ctx, view, true);
        }
        self.draw_modals(ui, ctx, view);
    }

    pub fn draw_modals(&mut self, ui: &Ui, ctx: &mut PanelCtx, view: &mut ToolbarView) {
        self.render_import_options_modal(ui, ctx, view);
        self.render_import_new_modal(ui, ctx);
    }

    /// Menus only, for a host that owns the menu bar.
    pub fn draw_menu_items(&mut self, ui: &Ui, ctx: &mut PanelCtx, view: &mut ToolbarView, include_help: bool) {
        self.file_menu(ui, ctx, view);
        edit_menu(ui, ctx);
        view_menu(ui, ctx, view);
        tools_menu(ui, ctx, view);
        scene_menu(ui, ctx, view);
        if include_help {
            help_menu(ui, ctx, view);
        }
        let mut right_edge = ui.window_width();
        if view.settings.fps_visible {
            let fps = ui.io().framerate();
            let text = format!("{fps:.0} FPS");
            right_edge -= ui.calc_text_size(&text)[0] + scaled(ui, 16.0);
            ui.same_line_with_pos(right_edge);
            let color = semantic_color(ui, if fps >= 50.0 { "success" } else if fps >= 25.0 { "warning" } else { "error" });
            ui.text_colored(color, text);
        }
        if let Some(path) = ctx.registry.active_session().map(|s| s.file_path.clone()).filter(|p| !p.is_empty()) {
            let name = file_name(&path);
            right_edge -= ui.calc_text_size(&name)[0] + scaled(ui, 16.0);
            ui.same_line_with_pos(right_edge);
            ui.text_disabled(name);
        }
    }

    fn file_menu(&mut self, ui: &Ui, ctx: &mut PanelCtx, view: &mut ToolbarView) {
        let Some(_menu) = ui.begin_menu("File") else { return };
        let item = |label: &str, shortcut: &str, enabled: bool| ui.menu_item_enabled_selected(label, Some(shortcut), false, enabled);
        if item("New NIF", "", true) {
            command(ctx, ToolbarCommand::NewNif);
        }
        ui.separator();
        if item("Open...", "O", true) {
            command(ctx, ToolbarCommand::OpenDialog);
        }
        open_recent_submenu(ui, ctx, view.recent);
        ui.separator();
        let has_nif = ctx.registry.active_session().is_some();
        if has_nif && ctx.registry.has_multiple_nifs() {
            if item("Save All", "Ctrl+S", true) {
                command(ctx, ToolbarCommand::SaveAll);
            }
            if item("Save All As...", "Ctrl+Shift+S", true) {
                save_all_as(ctx);
            }
        } else {
            if item("Save", "Ctrl+S", has_nif) {
                command(ctx, ToolbarCommand::Save);
            }
            if item("Save As...", "Ctrl+Shift+S", has_nif) {
                save_as(ctx);
            }
        }
        ui.separator();
        if item("Close NIF", "", has_nif) {
            command(ctx, ToolbarCommand::CloseNif);
        }
        ui.separator();
        if item("Attach NIF...", "", has_nif)
            && let Some(path) = pick_file("Attach NIF", &[NIF_LIKE, ALL_FILES], "")
        {
            ctx.actions.push(EditorAction::AttachNifAuto(path.to_string_lossy().into_owned()));
        }
        if item("Bash NIF...", "", has_nif)
            && let Some(path) = pick_file("Bash NIF into current", &[NIF_LIKE, ALL_FILES], "")
        {
            ctx.actions.push(EditorAction::BashNifPath(path.to_string_lossy().into_owned()));
        }
        ui.separator();
        if let Some(_export) = ui.begin_menu_with_enabled("Export", has_nif) {
            if ui.menu_item("Export NIF As...")
                && let Some(path) = pick_save_file("Export NIF As", &[NIF_FILES, ALL_FILES], ".nif", "", "")
            {
                export_nif_as(ctx, &path);
            }
            if ui.menu_item("Export Selection to OBJ...") {
                export_obj(ctx, None);
            }
            if ui.menu_item("Export Scene to FBX...") {
                export_scene_fbx(ctx, None);
            }
        }
        if let Some(_import) = ui.begin_menu("Import") {
            if item("New...", "", !has_nif)
                && let Some(path) = pick_file("Import into New NIF", &[NIF_LIKE, ("FBX files", "*.fbx"), ("OBJ files", "*.obj"), ALL_FILES], "")
            {
                self.import_new_source_path = path.to_string_lossy().into_owned();
                self.show_import_new_modal = true;
            }
            ui.separator();
            if item("NIF (Merge)...", "", has_nif)
                && let Some(path) = pick_file("Import NIF", &[NIF_LIKE, ALL_FILES], "")
            {
                self.import_source_path = path.to_string_lossy().into_owned();
                self.show_import_options = true;
            }
            ui.separator();
            if item("Into Selection...", "", has_nif) {
                import_into_selection(ctx, None);
            }
            if item("FBX as New Shapes...", "", has_nif) {
                import_fbx_as_shapes(ctx, None);
            }
        }
        ui.separator();
        if item("Quit", "Esc", true) {
            command(ctx, ToolbarCommand::Quit);
        }
    }

    fn render_import_options_modal(&mut self, ui: &Ui, ctx: &mut PanelCtx, view: &mut ToolbarView) {
        if self.show_import_options {
            ui.open_popup("Import NIF Options");
            self.show_import_options = false;
        }
        let mut visible = true;
        let Some(_popup) = ui.begin_modal_popup_config("Import NIF Options").opened(&mut visible).flags(WindowFlags::ALWAYS_AUTO_RESIZE).begin() else { return };
        let opts = &mut *view.import_options;
        ui.checkbox("Import Geometry", &mut opts.import_geometry);
        ui.checkbox("Import Animations", &mut opts.import_animations);
        ui.checkbox("Import Connect Points", &mut opts.import_connect_points);
        ui.checkbox("Import Root Extra Data", &mut opts.import_root_extra_data);
        ui.separator();
        if ui.button_with_size("Import", [scaled(ui, 120.0), 0.0]) {
            do_import_nif(ctx, Path::new(&self.import_source_path), *view.import_options);
            ui.close_current_popup();
        }
        ui.same_line();
        if ui.button_with_size("Cancel", [scaled(ui, 120.0), 0.0]) {
            ui.close_current_popup();
        }
    }

    fn render_import_new_modal(&mut self, ui: &Ui, ctx: &mut PanelCtx) {
        if self.show_import_new_modal {
            ui.open_popup("Import into New NIF");
            self.show_import_new_modal = false;
        }
        let mut visible = true;
        let Some(_popup) = ui.begin_modal_popup_config("Import into New NIF").opened(&mut visible).flags(WindowFlags::ALWAYS_AUTO_RESIZE).begin() else { return };
        let games = import_new_games();
        let labels: Vec<_> = games.iter().map(|(_, name)| *name).collect();
        ui.text("Target game:");
        ui.set_next_item_width(scaled(ui, 220.0));
        ui.combo_simple_string("##new_game", &mut self.import_new_game_idx, &labels);
        ui.spacing();
        ui.text_disabled(file_name(&self.import_new_source_path));
        ui.spacing();
        ui.separator();
        if ui.button_with_size("Import", [scaled(ui, 120.0), 0.0]) {
            let game_id = games[self.import_new_game_idx.min(games.len() - 1)].0.to_owned();
            command(ctx, ToolbarCommand::ImportNew { game_id, path: self.import_new_source_path.clone() });
            ui.close_current_popup();
        }
        ui.same_line();
        if ui.button_with_size("Cancel", [scaled(ui, 120.0), 0.0]) {
            ui.close_current_popup();
        }
    }
}

fn open_recent_submenu(ui: &Ui, ctx: &mut PanelCtx, recent: &RecentFiles) {
    let recents = recent.list();
    let Some(_menu) = ui.begin_menu_with_enabled("Open Recent", !recents.is_empty()) else { return };
    for (i, path) in recents.iter().enumerate() {
        if ui.menu_item(format!("{}##{i}", file_name(path))) {
            ctx.actions.push(EditorAction::OpenNif { path: path.clone(), read_only: false });
        }
        if ui.is_item_hovered() {
            ui.set_tooltip(path);
        }
    }
    if !recents.is_empty() {
        ui.separator();
        if ui.menu_item("Clear Recent") {
            recent.clear();
        }
    }
}

fn edit_menu(ui: &Ui, ctx: &mut PanelCtx) {
    let Some(_menu) = ui.begin_menu("Edit") else { return };
    let (can_undo, can_redo) = (ctx.undo.can_undo(), ctx.undo.can_redo());
    let undo = if can_undo { format!("Undo: {}", ctx.undo.undo_description()) } else { "Undo".into() };
    if ui.menu_item_enabled_selected(undo, Some("Ctrl+Z"), false, can_undo) {
        command(ctx, ToolbarCommand::Undo);
    }
    let redo = if can_redo { format!("Redo: {}", ctx.undo.redo_description()) } else { "Redo".into() };
    if ui.menu_item_enabled_selected(redo, Some("Ctrl+Shift+Z"), false, can_redo) {
        command(ctx, ToolbarCommand::Redo);
    }
}

pub const RENDER_MODE_ITEMS: [(&str, &str, RenderMode); 5] = [
    ("Textured", "1", RenderMode::Textured),
    ("Wireframe", "2", RenderMode::Wireframe),
    ("Normals", "3", RenderMode::Normals),
    ("UV Checker", "4", RenderMode::UvChecker),
    ("Unlit", "5", RenderMode::Unlit),
];

fn view_menu(ui: &Ui, ctx: &mut PanelCtx, view: &mut ToolbarView) {
    let Some(_menu) = ui.begin_menu("View") else { return };
    for (label, shortcut, c) in [
        ("Frame All", "F", ToolbarCommand::FrameAll),
        ("Front View", "Numpad 1", ToolbarCommand::FrontView),
        ("Side View", "Numpad 3", ToolbarCommand::SideView),
        ("Top View", "Numpad 7", ToolbarCommand::TopView),
    ] {
        if ui.menu_item_enabled_selected(label, Some(shortcut), false, true) {
            command(ctx, c);
        }
    }
    ui.separator();
    for (label, shortcut, mode) in RENDER_MODE_ITEMS {
        let mut on = view.modes.is_enabled(mode);
        if ui.checkbox(format!("{label} ({shortcut})"), &mut on) {
            view.modes.set_enabled(mode, on);
        }
    }
    ui.separator();
    let mut grid = *view.scene.grid_visible;
    if ui.checkbox("Show Grid", &mut grid) {
        view.settings.set_grid_visible(grid, view.scene.grid_visible);
    }
    if let Some(v) = view.show_connect_points.as_deref_mut() {
        ui.checkbox("Show Connect Points", v);
    }
    if let Some(mut bones) = view.bones_visible
        && ui.checkbox("Show Bones", &mut bones)
    {
        command(ctx, ToolbarCommand::ShowBones(bones));
    }
    ui.checkbox("Show Vertices", &mut view.toggles.show_vertices);
    ui.checkbox("Show Collision", view.show_collision);
    if let Some(v) = view.show_lights.as_deref_mut() {
        ui.checkbox("Show Lights", v);
    }
}

fn tools_menu(ui: &Ui, ctx: &mut PanelCtx, view: &mut ToolbarView) {
    let Some(_menu) = ui.begin_menu("Tools") else { return };
    if ui.menu_item("Deselect All") {
        command(ctx, ToolbarCommand::DeselectAll);
    }
    ui.separator();
    let has_nif = ctx.registry.active_session().is_some();
    if ui.menu_item_enabled_selected("Validate NIF", None::<&str>, false, has_nif) {
        command(ctx, ToolbarCommand::ValidateNif);
    }
    ui.separator();
    let has_coll = root_has_collision(ctx);
    if let Some(_coll) = ui.begin_menu_with_enabled("Collision", has_nif) {
        let label = if has_coll { "Regenerate Collision on Root..." } else { "Generate Collision on Root..." };
        if ui.menu_item_enabled_selected(label, None::<&str>, false, has_nif) {
            command(ctx, ToolbarCommand::OpenRootCollisionDialog);
        }
        if ui.menu_item_enabled_selected("Remove Collision from Root", None::<&str>, false, has_coll) {
            remove_root_collision(ctx);
        }
    }
    ui.separator();
    if ui.menu_item("Reset Light Position") {
        view.scene.lighting.key_heading = 30.0;
        view.scene.lighting.key_pitch = -55.0;
    }
    ui.text_disabled("Hold Alt + LMB drag to move light");
}

pub fn root_has_collision(ctx: &PanelCtx) -> bool {
    let Some(id) = active_id(ctx) else { return false };
    ctx.nif(&id).and_then(|n| n.blocks.first()).and_then(|b| b.get_field("Collision Object")).is_some_and(|v| matches!(v, NifValue::Ref(r) if *r >= 0))
}

pub fn remove_root_collision(ctx: &mut PanelCtx) {
    let Some(id) = active_id(ctx) else { return };
    let Some(result) = ctx.run_snapshot(&id, "Remove collision from root", |nif| remove_collision(nif, 0), |r| r.success) else { return };
    if !result.success {
        status(ctx, format!("Remove collision failed: {}", result.description));
        return;
    }
    status(ctx, if result.description.is_empty() { "Collision removed".to_owned() } else { result.description });
}

fn scene_menu(ui: &Ui, ctx: &mut PanelCtx, view: &mut ToolbarView) {
    let Some(_menu) = ui.begin_menu("Scene") else { return };
    let t = &mut *view.toggles;
    ui.checkbox("Vertex Colors", &mut t.vertex_colors);
    ui.separator();
    ui.checkbox("Diffuse Texture", &mut t.diffuse);
    ui.checkbox("Normal Map", &mut t.normal);
    ui.checkbox("Specular Map", &mut t.specular);
    ui.checkbox("Environment Map", &mut t.env_map);
    ui.separator();
    ui.checkbox("Ambient Occlusion", &mut t.ssao);
    if ui.checkbox("Shadows", &mut t.shadows) && t.shadows {
        view.scene.lighting.shadow_dirty = true;
    }
    ui.separator();

    ui.text_colored(semantic_color(ui, "accent"), "Lighting");
    let light_labels: Vec<_> = LightType::ALL.iter().map(|l| l.label()).collect();
    let mut light_idx = LightType::ALL.iter().position(|l| *l == view.scene.lighting.light_type()).unwrap_or(0);
    ui.set_next_item_width(scaled(ui, 150.0));
    if ui.combo_simple_string("Light Type", &mut light_idx, &light_labels) {
        view.scene.lighting.set_light_type(LightType::ALL[light_idx]);
        view.settings.light_type_idx = light_idx;
        view.settings.persist();
    }
    ui.set_next_item_width(scaled(ui, 150.0));
    if ui.slider_config("Exposure", 0.1, 8.0).display_format(fmt("%.2f")).build(&mut view.scene.tuning.exposure) {
        view.settings.exposure = view.scene.tuning.exposure;
    }
    if ui.is_item_deactivated_after_edit() {
        view.settings.persist();
    }
    ui.separator();

    let l = &mut *view.scene.lighting;
    ui.text_colored(semantic_color(ui, "accent"), "Light Position");
    for (label, value, lo, hi, shadow) in [
        ("Key Heading", &mut l.key_heading, -180.0, 180.0, true),
        ("Key Pitch", &mut l.key_pitch, -89.0, 89.0, true),
        ("Fill Heading", &mut l.fill_heading, -180.0, 180.0, false),
        ("Fill Pitch", &mut l.fill_pitch, -89.0, 89.0, false),
    ] {
        ui.set_next_item_width(scaled(ui, 150.0));
        if ui.slider_config(label, lo, hi).display_format(fmt("%.1f")).build(value) && shadow {
            l.shadow_dirty = true;
        }
    }
    ui.text_disabled(format!("Key: H={:.1} P={:.1}  Fill: H={:.1} P={:.1}", l.key_heading, l.key_pitch, l.fill_heading, l.fill_pitch));
    ui.checkbox("Mirror Light", &mut l.mirror_light);
    ui.checkbox("Skylight", &mut l.skylight);
    ui.set_next_item_width(scaled(ui, 150.0));
    if ui.slider_config("Key Intensity", 0.1, 5.0).display_format(fmt("%.2f")).build(&mut l.key_intensity) {
        l.shadow_dirty = true;
    }
    if ui.button("Reset Light Position") {
        (l.key_heading, l.key_pitch, l.fill_heading, l.fill_pitch) = (110.0, -21.0, -135.0, -15.0);
        l.shadow_dirty = true;
    }
    ui.separator();
    if view.bones_visible.is_some() && ui.menu_item("Show Skeleton Tools") {
        command(ctx, ToolbarCommand::ShowSkeletonTools);
    }
}

fn help_menu(ui: &Ui, ctx: &mut PanelCtx, view: &mut ToolbarView) {
    let Some(_menu) = ui.begin_menu("Help") else { return };
    if let Some(v) = view.controls_overlay_visible.as_deref_mut() {
        ui.checkbox("Show Controls", v);
        ui.separator();
    }
    if ui.menu_item("About") {
        command(ctx, ToolbarCommand::ShowAbout);
    }
}

/// File > Save As: writes the active NIF and points its session at the new file.
pub fn save_as(ctx: &mut PanelCtx) {
    if let Some(path) = pick_save_file("Save NIF As", &[NIF_FILES, ALL_FILES], ".nif", "", "") {
        save_as_to(ctx, &path);
    }
}

pub fn save_as_to(ctx: &mut PanelCtx, path: &Path) {
    let Some(session) = ctx.registry.active_session_mut() else { return };
    match session.nif.save(Some(path.to_path_buf())) {
        Ok(()) => {
            session.file_path = path.to_string_lossy().into_owned();
            status(ctx, format!("Saved: {}", path.display()));
        }
        Err(e) => status(ctx, format!("Save error: {e}")),
    }
}

/// File > Save All As: one Save dialog per open NIF, prefilled with its name.
pub fn save_all_as(ctx: &mut PanelCtx) {
    let ids: Vec<(String, String)> = ctx.registry.all_sessions().iter().map(|s| (s.nif_id.clone(), file_name(&s.file_path))).collect();
    let mut saved = 0;
    for (id, name) in ids {
        let Some(path) = pick_save_file(&format!("Save {name} As"), &[NIF_FILES, ALL_FILES], ".nif", &name, "") else { continue };
        let session = ctx.registry.get_session_mut(&id).expect("listed session");
        if let Err(e) = session.nif.save(Some(path.clone())) {
            status(ctx, format!("Save error ({name}): {e}"));
            return;
        }
        session.file_path = path.to_string_lossy().into_owned();
        session.dirty = false;
        saved += 1;
    }
    status(ctx, format!("Saved {saved} NIF(s)"));
}

/// File > Export > Export NIF As: a copy; the working file and path stay unchanged.
pub fn export_nif_as(ctx: &mut PanelCtx, path: &Path) {
    let Some(id) = active_id(ctx) else { return };
    let mut copy = ctx.nif(&id).expect("active session").clone();
    match copy.save(Some(path.to_path_buf())) {
        Ok(()) => status(ctx, format!("Exported to {}", file_name(&path.to_string_lossy()))),
        Err(e) => status(ctx, format!("Export error: {e}")),
    }
}

fn shape_file_name(nif: &NifFile, block: usize) -> String {
    match nif.blocks[block].get_field("Name") {
        Some(NifValue::String(s)) if !s.is_empty() => s.clone(),
        Some(NifValue::Array(chars)) => chars.iter().filter_map(|c| if let NifValue::Char(s) | NifValue::String(s) = c { Some(s.as_str()) } else { None }).collect(),
        _ => format!("shape_{block}"),
    }
}

/// `path` skips the dialog.
pub fn export_obj(ctx: &mut PanelCtx, path: Option<PathBuf>) {
    let (id, block) = match selected_tri_shape(ctx) {
        Ok(v) => v,
        Err("") => return status(ctx, "Select a shape to export"),
        Err(_) => return status(ctx, "Select a BSTriShape to export"),
    };
    let nif = ctx.nif(&id).expect("active session");
    let initial = format!("{}.obj", shape_file_name(nif, block));
    let Some(path) = path.or_else(|| pick_save_file("Export to OBJ", &[("OBJ files", "*.obj"), ALL_FILES], ".obj", &initial, "")) else { return };
    match export_shape_to_obj(nif, block, &path) {
        Ok(count) => status(ctx, format!("Exported {count} triangles to OBJ")),
        Err(e) => status(ctx, format!("Export error: {e}")),
    }
}

/// `path` skips the dialog.
pub fn export_scene_fbx(ctx: &mut PanelCtx, path: Option<PathBuf>) {
    let Some(session) = ctx.registry.active_session() else { return };
    let current = session.file_path.clone();
    let stem = Path::new(&current).file_stem().map_or_else(|| "export".to_owned(), |s| s.to_string_lossy().into_owned());
    let Some(path) = path.or_else(|| pick_save_file("Export to FBX", &[("FBX Binary", "*.fbx"), ALL_FILES], ".fbx", &format!("{stem}.fbx"), "")) else { return };
    let nif_path = (!current.is_empty()).then(|| PathBuf::from(&current));
    let message = match export_fbx(&session.nif, Some(&path), nif_path.as_deref(), true, true) {
        Ok(out) => format!("Exported FBX to {}", out.display()),
        Err(e) => format!("FBX export error: {e}"),
    };
    status(ctx, message);
}

fn snapshot_edit(ctx: &mut PanelCtx, id: &str, description: &str, edit: impl FnOnce(&mut NifFile) -> Result<usize, String>) -> Result<usize, String> {
    ctx.run_snapshot(id, description, edit, Result::is_ok).unwrap_or_else(|| Err("No NIF loaded".into()))
}

/// File > Import > Into Selection: OBJ or FBX into the selected BSTriShape. `path` skips the dialog.
pub fn import_into_selection(ctx: &mut PanelCtx, path: Option<PathBuf>) {
    let (id, block) = match selected_tri_shape(ctx) {
        Ok(v) => v,
        Err("") => return status(ctx, "Select a shape to import into"),
        Err(_) => return status(ctx, "Select a BSTriShape to import into"),
    };
    let filters = [("Mesh files", "*.obj *.fbx"), ("OBJ files", "*.obj"), ("FBX files", "*.fbx"), ALL_FILES];
    let Some(path) = path.or_else(|| pick_file("Import Mesh into Selection", &filters, "")) else { return };
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    let (label, result) = match ext.as_str() {
        "obj" => ("OBJ", snapshot_edit(ctx, &id, "Import OBJ", |nif| import_obj_to_shape(nif, block, &path))),
        "fbx" => ("FBX", snapshot_edit(ctx, &id, "Import FBX", |nif| import_fbx_to_shape(nif, block, &path))),
        _ => return status(ctx, format!("Unsupported format: .{ext}")),
    };
    match result {
        Ok(count) => status(ctx, format!("Imported {count} vertices from {label}")),
        Err(e) => status(ctx, format!("{label} import failed: {e}")),
    }
}

/// `path` skips the dialog.
pub fn import_fbx_as_shapes(ctx: &mut PanelCtx, path: Option<PathBuf>) {
    let Some(id) = active_id(ctx) else { return status(ctx, "No NIF loaded") };
    let Some(path) = path.or_else(|| pick_file("Import FBX Scene", &[("FBX files", "*.fbx"), ALL_FILES], "")) else { return };
    match snapshot_edit(ctx, &id, "Import FBX Scene", |nif| import_fbx_scene(nif, &path)) {
        Ok(count) => status(ctx, format!("Imported {count} shapes from FBX")),
        Err(e) => status(ctx, format!("FBX scene import failed: {e}")),
    }
}

/// File > Import > NIF (Merge), after the options modal.
pub fn do_import_nif(ctx: &mut PanelCtx, source_path: &Path, options: ImportOptions) {
    let source = match NifFile::load(source_path) {
        Ok(n) => n,
        Err(e) => return status(ctx, format!("Failed to load source NIF: {e}")),
    };
    let Some(id) = active_id(ctx) else { return };
    let result = import_nif(ctx.nif_mut(&id).expect("active session"), &source, options);
    if !result.error.is_empty() {
        return status(ctx, format!("Import failed: {}", result.error));
    }
    if let Some(action) = result.action {
        ctx.push_action(&id, Box::new(action));
    }
    command(ctx, ToolbarCommand::SaveSettings);
    let mut message = format!("Imported {} blocks from {}", result.imported_count, file_name(&source_path.to_string_lossy()));
    if !result.skipped.is_empty() {
        message.push_str(&format!(" ({} skipped)", result.skipped.len()));
    }
    status(ctx, message);
}

/// The app's half of [`ToolbarCommand::ImportNew`]: a blank `game_id` NIF with `path` imported into
/// it, plus the status line. The app then replaces every session with it.
pub fn build_import_new(game_id: &str, path: &Path, options: ImportOptions) -> Result<(NifFile, String), String> {
    if mk_core::game_profiles::get_profile(game_id).is_none() {
        return Err(format!("Unknown game: {game_id}"));
    }
    let mut nif = NifFile::new(game_id);
    let name = file_name(&path.to_string_lossy());
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    let message = if is_nif_like_path(path) {
        let source = NifFile::load(path).map_err(|e| format!("Import error: {e}"))?;
        let result = import_nif(&mut nif, &source, options);
        if !result.error.is_empty() {
            return Err(format!("Import failed: {}", result.error));
        }
        format!("Imported {} blocks from {name}", result.imported_count)
    } else if ext == "fbx" {
        let count = import_fbx_scene(&mut nif, path).map_err(|_| "FBX import failed".to_owned())?;
        format!("Imported {count} shapes from {name}")
    } else if ext == "obj" {
        let shape = nif.add_block("BSTriShape", Some([("Name".to_owned(), NifValue::String("ImportedMesh".into()))].into_iter().collect()));
        let root = &mut nif.blocks[0];
        let mut children = match root.get_field("Children") {
            Some(NifValue::Array(c)) => c.clone(),
            _ => Vec::new(),
        };
        children.push(NifValue::Ref(shape as i32));
        let count = children.len();
        root.set_field("Children", NifValue::Array(children));
        root.set_field("Num Children", NifValue::UInt(count as u64));
        let count = import_obj_to_shape(&mut nif, shape, path).map_err(|_| "OBJ import failed".to_owned())?;
        format!("Imported {count} vertices from {name}")
    } else {
        return Err(format!("Unsupported format: .{ext}"));
    };
    Ok((nif, message))
}

#[cfg(test)]
mod tests {
    use super::super::test_support::Harness;
    use super::*;

    fn harness() -> Harness {
        let mut nif = NifFile::new("fo4");
        nif.blocks[0].set_field("Name", NifValue::String("Root".into()));
        Harness::new(nif)
    }

    fn statuses(h: &Harness) -> Vec<String> {
        h.actions.iter().filter_map(|a| if let EditorAction::Status(s) = a { Some(s.clone()) } else { None }).collect()
    }

    #[test]
    fn save_as_and_export_nif_as() {
        let tmp = tempfile::tempdir().unwrap();
        let mut h = harness();
        let saved = tmp.path().join("saved.nif");
        save_as_to(&mut h.ctx(), &saved);
        assert!(saved.is_file());
        assert_eq!(h.registry.get_session("main").unwrap().file_path, saved.to_string_lossy());
        let exported = tmp.path().join("copy.nif");
        export_nif_as(&mut h.ctx(), &exported);
        assert!(exported.is_file());
        assert_eq!(h.registry.get_session("main").unwrap().file_path, saved.to_string_lossy());
        assert_eq!(statuses(&h).last().unwrap(), "Exported to copy.nif");
    }

    #[test]
    fn import_nif_merge_is_undoable_and_saves_settings() {
        let tmp = tempfile::tempdir().unwrap();
        let mut source = NifFile::new("fo4");
        let shape = source.add_block("BSTriShape", Some([("Name".to_owned(), NifValue::String("Barrel".into()))].into_iter().collect()));
        source.blocks[0].set_field("Children", NifValue::Array(vec![NifValue::Ref(shape as i32)]));
        source.blocks[0].set_field("Num Children", NifValue::UInt(1));
        let path = tmp.path().join("src.nif");
        source.save(Some(path.clone())).unwrap();
        let mut h = harness();
        do_import_nif(&mut h.ctx(), &path, ImportOptions::default());
        assert!(h.actions.contains(&EditorAction::Toolbar(ToolbarCommand::SaveSettings)));
        let last = statuses(&h).last().unwrap().clone();
        assert!(last.starts_with("Imported 1 blocks from src.nif"), "{last}");
        assert!(h.undo.can_undo());
        do_import_nif(&mut h.ctx(), &tmp.path().join("missing.nif"), ImportOptions::default());
        assert!(statuses(&h).last().unwrap().starts_with("Failed to load source NIF: "));
    }

    #[test]
    fn build_import_new_dispatches_on_extension() {
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(build_import_new("nope", Path::new("a.nif"), ImportOptions::default()).err().unwrap(), "Unknown game: nope");
        assert_eq!(build_import_new("fo4", Path::new("a.txt"), ImportOptions::default()).err().unwrap(), "Unsupported format: .txt");
        let obj = tmp.path().join("tri.obj");
        std::fs::write(&obj, "v 0 0 0\nv 1 0 0\nv 0 1 0\nvt 0 0\nvt 1 0\nvt 0 1\nvn 0 0 1\nf 1/1/1 2/2/1 3/3/1\n").unwrap();
        let (nif, message) = build_import_new("fo4", &obj, ImportOptions::default()).unwrap();
        assert_eq!(message, "Imported 3 vertices from tri.obj");
        assert_eq!(nif.blocks[1].type_name, "BSTriShape");
        assert!(matches!(nif.blocks[0].get_field("Children"), Some(NifValue::Array(c)) if c == &vec![NifValue::Ref(1)]));
    }
}
