use std::path::{Path, PathBuf};

use bsarchive_native::manager::BA2Manager;
use mesh_workspace::texture_dirs::build_texture_dirs;
use nif_core::model::NifValue;
use toolkit_shell::view_menu;
use ui_kit::audio_player::InlineAudioPlayer;
use ui_kit::dialogs::{FileFilter, pick_file};

use super::keys::{GizmoOp, KeyCommand};
use super::EditorApp;
use crate::anim::sound_events::{SoundContext, SoundResolver, fallback_audio_dirs};
use crate::doc::file_types::NIF_LIKE_EXTENSIONS;
use crate::panels::properties::browse_filters;
use crate::panels::texture_editor::{game_relative_texture_path, set_texture_slot};
use crate::panels::toolbar::{self, ToolbarCommand};
use crate::panels::{EditorAction, PanelCtx};
use crate::workspace;

const ALL_FILES: FileFilter = ("All files", "*.*");

#[derive(Default)]
pub struct SoundPreview {
    resolver: SoundResolver,
    player: Option<InlineAudioPlayer>,
    archives: Option<(String, BA2Manager)>,
}

/// What the viewport applies next frame (it owns the camera, gizmo and overlays).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ViewportRequests {
    pub gizmo_op: Option<GizmoOp>,
    /// Escape: the viewport deactivates an active gizmo, else clears the selection.
    pub escape: bool,
    pub camera_view: Option<CameraView>,
    pub palette_scale: Option<(String, usize, f32)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CameraView {
    Front,
    Back,
    Side,
    Left,
    Top,
}

fn nif_like_filter() -> String {
    NIF_LIKE_EXTENSIONS.iter().map(|e| format!("*.{e}")).collect::<Vec<_>>().join(";")
}

fn pick_nif(title: &str) -> Option<PathBuf> {
    let pattern = nif_like_filter();
    pick_file(title, &[("NIF/BTO/BTR files", pattern.as_str()), ALL_FILES], "")
}

impl EditorApp {
    /// Applies and clears the queued panel actions; a batch rebuilds each scene at most once.
    pub fn apply_actions(&mut self) {
        let mut rebuild = false;
        for action in std::mem::take(&mut self.actions) {
            match action {
                EditorAction::RebuildScene => rebuild = true,
                other => self.apply_action(other),
            }
        }
        if rebuild {
            self.rebuild_scene(None);
        }
        // Actions applied above may have queued more (e.g. Status from a panel call).
        if !self.actions.is_empty() {
            self.apply_actions();
        }
    }

    fn select(&mut self, nif_id: &str, block_id: i64) {
        self.selection.select(nif_id, block_id);
        if self.registry.get_session(nif_id).is_some() {
            self.registry.active_id = nif_id.to_owned();
        }
        let nif = self.registry.get_session(nif_id).map(|s| &s.nif);
        self.panels.scene_tree.on_selection_changed(nif, Some(block_id));
        let ctx = PanelCtx { registry: &mut self.registry, undo: &mut self.undo, selection: &self.selection, actions: &mut self.actions };
        self.panels.particle_systems.on_selection_changed(&ctx, nif_id, usize::try_from(block_id).ok());
    }

    pub fn apply_action(&mut self, action: EditorAction) {
        match action {
            // Blocks without a scene node (properties, extra data) select the same way; highlighting is the viewport's.
            EditorAction::Select { nif_id, block_id } => self.select(&nif_id, block_id),
            EditorAction::SelectCollisionShape(shape) => {
                self.select(&shape.nif_id.clone(), shape.block_id as i64);
                self.selection.collision_shape = Some(shape);
            }
            EditorAction::SelectConnectPoint { nif_id, block_id, index } => {
                self.select(&nif_id, block_id as i64);
                self.selection.connect_point = Some((block_id, index));
            }
            EditorAction::ToggleVisibility { nif_id, block_id } => self.toggle_visibility(&nif_id, block_id),
            EditorAction::SaveSession(id) => self.save_session(&id),
            EditorAction::DetachNif(id) => self.detach_nif(&id, false, false),
            EditorAction::PickBashNif => {
                if let Some(p) = pick_nif("Bash NIF") {
                    self.bash_nif(&p);
                }
            }
            EditorAction::PickAttachNif { parent, cp } => {
                if let Some(p) = pick_nif("Attach NIF") {
                    self.attach_nif(&p, &parent, &cp);
                }
            }
            EditorAction::AttachNifAuto(path) => {
                if let Err(e) = self.attach_nif_auto(Path::new(&path)) {
                    self.status_text = e;
                }
            }
            EditorAction::BashNifPath(path) => self.bash_nif(Path::new(&path)),
            EditorAction::OpenNif { path, read_only: true } => self.open_read_only(Path::new(&path)),
            EditorAction::OpenNif { path, read_only: false } => self.load_nif(Path::new(&path)),
            EditorAction::OpenCollisionDialog { node, sources } => self.panels.collision_dialog.open(node, Some(sources)),
            EditorAction::PasteBranchIntoNew { nif_id, block_id } => {
                let Some(s) = self.registry.get_session(&nif_id) else { return };
                let branch = crate::doc::block_ops::copy_branch(&s.nif, block_id);
                let game = s.game_profile.map_or("fo4", |p| p.id).to_owned();
                self.paste_branch_into_new(&branch, block_id, &game);
            }
            EditorAction::EditAnimation { nif_id, block_id } => {
                if self.registry.get_session(&nif_id).is_some() {
                    self.registry.active_id = nif_id;
                }
                let mut ctx = PanelCtx { registry: &mut self.registry, undo: &mut self.undo, selection: &self.selection, actions: &mut self.actions };
                self.panels.animation_editor.open_for_block(&mut ctx, &mut self.coordinator, block_id);
                view_menu::set_visible(workspace::ANIMATION_EDITOR, true);
            }
            EditorAction::BrowseTexture { nif_id, set, slot } => {
                if let Some(p) = pick_file("Select Texture", &[("DDS textures", "*.dds"), ALL_FILES], "") {
                    let rel = game_relative_texture_path(&p.to_string_lossy());
                    set_texture_slot(&mut self.ctx(), &nif_id, set, slot, &rel);
                }
            }
            EditorAction::BrowseFieldPath { nif_id, block_id, field } => {
                let filters = browse_filters(&field);
                if let Some(p) = pick_file(&format!("Select {field}"), &filters, "") {
                    let old = self.registry.get_session(&nif_id).and_then(|s| s.nif.get_block(block_id)).and_then(|b| b.get_field(&field)).cloned().unwrap_or(NifValue::Null);
                    let new = NifValue::String(game_relative_texture_path(&p.to_string_lossy()));
                    self.ctx().set_field(&nif_id, block_id, &field, old, new);
                }
            }
            EditorAction::PaletteScale { nif_id, shader_block, value } => self.viewport_requests.palette_scale = Some((nif_id, shader_block, value)),
            EditorAction::RebuildScene => self.rebuild_scene(None),
            EditorAction::PlaySoundCue(cue) => self.play_sound_cue(&cue),
            EditorAction::Status(s) => self.status_text = s,
            EditorAction::Toolbar(cmd) => self.apply_toolbar(cmd),
        }
    }

    pub fn apply_toolbar(&mut self, cmd: ToolbarCommand) {
        match cmd {
            ToolbarCommand::NewNif => {
                self.new_blank_nif(None);
            }
            ToolbarCommand::OpenDialog => self.open_file_dialog(),
            ToolbarCommand::Save => self.save(),
            ToolbarCommand::SaveAll => self.save_all(),
            // The workspace's exit guard prompts for unsaved files before these take effect.
            ToolbarCommand::CloseNif => self.close_nif(),
            ToolbarCommand::Quit => self.quit_requested = true,
            ToolbarCommand::Undo => self.undo_last(),
            ToolbarCommand::Redo => self.redo_last(),
            ToolbarCommand::FrameAll => self.frame_all(),
            ToolbarCommand::FrontView => self.viewport_requests.camera_view = Some(CameraView::Front),
            ToolbarCommand::SideView => self.viewport_requests.camera_view = Some(CameraView::Side),
            ToolbarCommand::TopView => self.viewport_requests.camera_view = Some(CameraView::Top),
            ToolbarCommand::DeselectAll => self.selection.clear(),
            ToolbarCommand::ValidateNif => {
                if let Some(s) = self.registry.active_session() {
                    self.panels.validation.validate(&s.nif);
                }
                view_menu::set_visible(workspace::VALIDATION, true);
            }
            ToolbarCommand::OpenRootCollisionDialog => self.panels.collision_dialog.open(0, None),
            ToolbarCommand::ShowBones(on) => {
                self.panels.skeleton_ops.bones_visible = on;
            }
            ToolbarCommand::ShowSkeletonTools => {
                self.settings.skeleton_ops_visible = true;
                view_menu::set_visible(workspace::SKELETON_TOOLS, true);
            }
            ToolbarCommand::ShowAbout => self.dialogs.show_about = true,
            ToolbarCommand::ImportNew { game_id, path } => match toolbar::build_import_new(&game_id, Path::new(&path), self.settings.import_options) {
                Ok((nif, status)) => self.install_imported(&game_id, nif, status),
                Err(status) => self.status_text = status,
            },
            ToolbarCommand::SaveSettings => self.save_settings(),
        }
    }

    pub fn apply_keys(&mut self, commands: &[KeyCommand]) {
        for cmd in commands {
            match *cmd {
                KeyCommand::Save => self.save(),
                KeyCommand::SaveAll => self.save_all(),
                KeyCommand::SaveAs => toolbar::save_as(&mut self.ctx()),
                KeyCommand::SaveAllAs => toolbar::save_all_as(&mut self.ctx()),
                KeyCommand::Open => self.open_file_dialog(),
                KeyCommand::FrameAll => self.frame_all(),
                KeyCommand::Undo => self.undo_last(),
                KeyCommand::Redo => self.redo_last(),
                KeyCommand::ToggleRenderMode(m) => self.render_modes.toggle_mode(m),
                KeyCommand::Gizmo(op) => self.viewport_requests.gizmo_op = Some(op),
                KeyCommand::TogglePalette => self.panels.command_palette.toggle(),
                KeyCommand::Escape => self.viewport_requests.escape = true,
            }
        }
        self.apply_actions();
    }

    pub fn open_file_dialog(&mut self) {
        if let Some(p) = pick_nif("Open NIF File") {
            self.load_nif(&p);
        }
    }

    /// Resolves against the active game's records, loose files and archives.
    pub fn play_sound_cue(&mut self, cue: &str) {
        let session = self.registry.active_session();
        let game = session.and_then(|s| s.game_profile).map_or("fo4", |p| p.id).to_owned();
        let nif_path = session.map(|s| PathBuf::from(&s.file_path));
        let dirs = build_texture_dirs(self.toolkit_settings.as_ref(), &game, nif_path.as_deref(), self.paths.mods_root.as_deref());
        let loose = if dirs.texture_dirs.is_empty() { fallback_audio_dirs(&[], nif_path.as_deref(), None) } else { dirs.texture_dirs.clone() };
        let ctx = SoundContext::new(&game, loose);
        let sound = &mut self.sound;
        if sound.archives.as_ref().is_none_or(|(g, _)| *g != game) {
            let mut mgr = BA2Manager::new();
            mgr.scan_directories(&dirs.user_archive_dirs.iter().chain(&dirs.base_archive_dirs).cloned().collect::<Vec<_>>());
            sound.archives = Some((game.clone(), mgr));
        }
        let player = sound.player.get_or_insert_with(InlineAudioPlayer::new);
        let archives = sound.archives.as_mut().map(|(_, m)| m as &mut dyn crate::anim::sound_events::ArchiveLookup);
        let result = sound.resolver.play(cue, &ctx, archives, player);
        self.status_text = if result.error.is_empty() { format!("Playing sound: {cue}") } else { format!("Sound unavailable: {cue} ({})", result.error) };
    }

    pub fn tick(&mut self, dt: f64) {
        let fired = self.coordinator.update(&mut self.registry, dt);
        for (nif_id, event) in fired {
            let muted = self.registry.get_session(&nif_id).is_some_and(|s| s.extra.anim_manager.sound_muted);
            if !muted {
                self.play_sound_cue(&event.cue);
            }
        }
        super::update_session_transforms(&mut self.registry);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::MAIN_ID;
    use crate::app::tests::{test_app, write_nif};

    #[test]
    fn paste_branch_into_new_and_import_new() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        let src = write_nif(dir.path(), "a.nif");
        app.load_nif(&src);
        app.wait_for_background();
        app.apply_action(EditorAction::PasteBranchIntoNew { nif_id: MAIN_ID.into(), block_id: 1 });
        let main = app.registry.get_session(MAIN_ID).unwrap();
        assert_eq!((main.file_path.as_str(), main.nif.blocks.len()), (super::super::UNTITLED, 2));
        assert_eq!(app.status_text, "Pasted branch 1 into new NIF");

        app.apply_toolbar(ToolbarCommand::ImportNew { game_id: "fo4".into(), path: src.to_string_lossy().into_owned() });
        assert!(app.status_text.starts_with("Imported"), "{}", app.status_text);
        assert!(app.registry.get_session(MAIN_ID).unwrap().dirty);
        assert!(!app.undo.can_undo());
    }
}
