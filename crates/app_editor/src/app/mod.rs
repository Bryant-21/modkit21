//! GPU work is optional: until the viewport hands over a [`SceneGpu`], scenes are empty roots,
//! so every file operation works (and is tested) without a device.

pub mod actions;
pub mod attach;
pub mod keys;
pub mod settings;

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use glam::{Mat4, Vec3};
use mesh_workspace::texture_dirs::asset_context;
use mk_core::game_profiles::{GameProfile, detect_game, get_profile};
use mk_core::settings::ToolkitSettings;
use nif_core::io::BasicReader;
use nif_core::model::{NifBlock, NifFile, NifValue};
use renderer::modes::RenderModeManager;
use renderer::nif::prepare::PreparedNifData;
use renderer::scene::{SceneNode, update_world_transforms};
use renderer::texture::{AssetContext, TextureCache};
use renderer::toggles::RenderToggles;
use renderer::{Gpu, prepare_nif_data, rebuild_scene_from_nif, upload_nif};
use tool_window::job::BackgroundJob;

use crate::anim::coordinator::AnimationCoordinator;
use crate::doc::recent::RecentFiles;
use crate::doc::undo::UndoManager;
use crate::panels::animation_editor::ui::AnimationEditorPanel;
use crate::panels::batch_ops::BatchOpsPanel;
use crate::panels::collision_dialog::CollisionDialog;
use crate::panels::command_palette::CommandPalette;
use crate::panels::controls_overlay::ControlsOverlay;
use crate::panels::particle_builder::ParticleBuilderPopup;
use crate::panels::particle_systems::ParticleSystemsPanel;
use crate::panels::properties::PropertiesPanel;
use crate::panels::scene_tree::SceneTreePanel;
use crate::panels::settings::SettingsPanel;
use crate::panels::skeleton_ops::SkeletonOpsPanel;
use crate::panels::toolbar::Toolbar;
use crate::panels::validation::ValidationPanel;
use crate::panels::{EditorAction, PanelCtx};
use crate::particles::runtime::ParticleRuntime;
use crate::selection::Selection;
use crate::session::{EditorRegistry, EditorSession, refresh_particle_models};
use crate::watch::{AssetWatcher, NifFileWatcher};
use self::settings::EditorSettings;

pub const MAIN_ID: &str = "main";
pub const UNTITLED: &str = "untitled.nif";

#[derive(Debug, Clone)]
pub struct AppPaths {
    pub editor_settings: PathBuf,
    pub recent: PathBuf,
    pub mods_root: Option<PathBuf>,
}

/// The device the viewport lends for scene uploads, with its texture cache.
pub struct SceneGpu {
    pub gpu: Gpu,
    pub textures: TextureCache,
}

pub struct Panels {
    pub toolbar: Toolbar,
    pub scene_tree: SceneTreePanel,
    pub properties: PropertiesPanel,
    pub validation: ValidationPanel,
    pub skeleton_ops: SkeletonOpsPanel,
    pub batch_ops: BatchOpsPanel,
    pub collision_dialog: CollisionDialog,
    pub animation_editor: AnimationEditorPanel,
    pub particle_systems: ParticleSystemsPanel,
    pub particle_builder: ParticleBuilderPopup,
    pub settings: SettingsPanel,
    pub controls_overlay: ControlsOverlay,
    pub command_palette: CommandPalette,
}

struct PendingLoad {
    job: BackgroundJob<PreparedNifData>,
    filename: String,
    profile: &'static GameProfile,
}

#[derive(Default)]
pub struct Dialogs {
    pub save_open: bool,
    pub save_checks: HashMap<String, bool>,
    pub pending_detach: Option<String>,
    pub nif_reload_pending: Option<PathBuf>,
    pub show_about: bool,
}

pub struct EditorApp {
    pub registry: EditorRegistry,
    pub undo: UndoManager,
    pub selection: Selection,
    pub coordinator: AnimationCoordinator,
    pub actions: Vec<EditorAction>,
    pub status_text: String,
    pub paths: AppPaths,
    pub toolkit_settings: Option<ToolkitSettings>,
    pub settings: EditorSettings,
    pub recent: RecentFiles,
    pub panels: Panels,
    pub dialogs: Dialogs,
    pub nif_watcher: NifFileWatcher,
    pub texture_watcher: AssetWatcher,
    pub material_watcher: AssetWatcher,
    material_watch_nif_ids: HashMap<String, BTreeSet<String>>,
    pub scene_gpu: Option<SceneGpu>,
    pub render_modes: RenderModeManager,
    pub toggles: RenderToggles,
    pub show_collision: bool,
    pub show_lights: bool,
    pub show_connect_points: bool,
    pub lighting_tuning: renderer::ShadingTuning,
    /// Camera framing the viewport applies next frame: `(center, radius)`.
    pub frame_request: Option<(Vec3, f32)>,
    pub scene_radius: f32,
    /// Light / connect-point overlays need rebuilding from the NIF.
    pub overlays_dirty: bool,
    /// Bumped whenever a new main NIF is installed (the viewport resets its game environment).
    pub main_generation: u64,
    pub quit_requested: bool,
    pub viewport_requests: actions::ViewportRequests,
    pub sound: actions::SoundPreview,
    loading: Option<PendingLoad>,
    attaching: Option<attach::PendingAttach>,
}

fn file_name(path: &str) -> String {
    Path::new(path).file_name().map_or_else(|| path.to_owned(), |n| n.to_string_lossy().into_owned())
}

/// Game of a NIF from its header alone; unknown or unreadable files are FO4.
pub fn detect_game_profile(path: &Path) -> &'static GameProfile {
    let fo4 = get_profile("fo4").expect("fo4 profile");
    let header = std::fs::File::open(path).ok().and_then(|f| nif_core::io::reader::read_header(&mut BasicReader::new(std::io::BufReader::new(f))).ok());
    match header.and_then(|h| detect_game(i64::from(h.bs_version))) {
        Some(profile) => profile,
        None => {
            log::info!("Unknown BS version in {}, defaulting to FO4", path.display());
            fo4
        }
    }
}

pub fn aggregate_bounds(node: &SceneNode) -> (Vec3, f32) {
    fn collect(n: &SceneNode, out: &mut Vec<(Vec3, f32)>) {
        if n.bound_radius > 0.0 {
            out.push((n.bound_center, n.bound_radius));
        }
        for c in &n.children {
            collect(c, out);
        }
    }
    let mut spheres = Vec::new();
    collect(node, &mut spheres);
    if spheres.is_empty() {
        return (Vec3::ZERO, 0.0);
    }
    let avg = spheres.iter().map(|s| s.0).sum::<Vec3>() / spheres.len() as f32;
    let radius = spheres.iter().map(|(c, r)| (*c - avg).length() + r).fold(0.0, f32::max);
    (avg, radius)
}

/// Root NiNode with empty children, the shape of a new blank NIF.
pub fn force_root_ninode(nif: &mut NifFile) {
    let Some(root) = nif.blocks.first_mut() else { return };
    root.type_name = "NiNode".into();
    for (name, value) in [("Name", NifValue::String(String::new())), ("Children", NifValue::Array(Vec::new())), ("Num Children", NifValue::UInt(0))] {
        if root.get_field(name).is_none() {
            root.set_field(name, value);
        }
    }
}

fn empty_root(nif_id: &str) -> SceneNode {
    SceneNode::new("nif_root", None, nif_id)
}

/// World matrix the attachment chain above `nif_id` puts its scene root under.
pub fn session_base_transform(registry: &EditorRegistry, nif_id: &str) -> Mat4 {
    let Some(s) = registry.get_session(nif_id) else { return Mat4::IDENTITY };
    match (&s.parent_nif_id, &s.attachment_node) {
        (Some(parent), Some(node)) if parent != nif_id => session_base_transform(registry, parent) * node.node.transform,
        _ => Mat4::IDENTITY,
    }
}

pub fn update_session_transforms(registry: &mut EditorRegistry) {
    let ids: Vec<String> = registry.all_sessions().iter().map(|s| s.nif_id.clone()).collect();
    for id in ids {
        let base = session_base_transform(registry, &id);
        if let Some(s) = registry.get_session_mut(&id) {
            update_world_transforms(&mut s.scene_root, base);
        }
    }
}

fn sync_visibility(node: &mut SceneNode, hidden: &BTreeSet<u32>) {
    node.visible = node.block_id.is_none_or(|b| !hidden.contains(&b));
    for c in &mut node.children {
        sync_visibility(c, hidden);
    }
}

impl EditorApp {
    pub fn new(paths: AppPaths, toolkit_settings: Option<ToolkitSettings>) -> Self {
        let settings = EditorSettings::load(&paths.editor_settings);
        let panels_settings = SettingsPanel::load(&paths.editor_settings);
        let toggles = RenderToggles { shadows: settings.shadows, ssao: settings.ssao, show_vertices: settings.show_vertices, ..RenderToggles::default() };
        let lighting_tuning = renderer::ShadingTuning { exposure: panels_settings.exposure };
        let panels = Panels {
            toolbar: Toolbar::default(),
            scene_tree: SceneTreePanel::default(),
            properties: PropertiesPanel::default(),
            validation: ValidationPanel::default(),
            skeleton_ops: SkeletonOpsPanel::default(),
            batch_ops: BatchOpsPanel::default(),
            collision_dialog: CollisionDialog::default(),
            animation_editor: AnimationEditorPanel::default(),
            particle_systems: ParticleSystemsPanel::default(),
            particle_builder: ParticleBuilderPopup::default(),
            settings: panels_settings,
            controls_overlay: ControlsOverlay::default(),
            command_palette: CommandPalette::with_menu_commands(),
        };
        Self {
            registry: EditorRegistry::default(),
            undo: UndoManager::new(settings.undo_limit),
            selection: Selection::default(),
            coordinator: AnimationCoordinator::default(),
            actions: Vec::new(),
            status_text: "Drop a NIF file or press O to open".into(),
            recent: RecentFiles::at(paths.recent.clone()),
            paths,
            toolkit_settings,
            show_collision: settings.show_collision,
            show_lights: settings.show_lights,
            settings,
            panels,
            dialogs: Dialogs::default(),
            nif_watcher: NifFileWatcher::default(),
            texture_watcher: AssetWatcher::new("Texture"),
            material_watcher: AssetWatcher::new("Material"),
            material_watch_nif_ids: HashMap::new(),
            scene_gpu: None,
            render_modes: RenderModeManager::default(),
            toggles,
            show_connect_points: true,
            lighting_tuning,
            frame_request: None,
            scene_radius: 0.0,
            overlays_dirty: false,
            main_generation: 0,
            quit_requested: false,
            viewport_requests: actions::ViewportRequests::default(),
            sound: actions::SoundPreview::default(),
            loading: None,
            attaching: None,
        }
    }

    pub fn ctx(&mut self) -> PanelCtx<'_> {
        PanelCtx { registry: &mut self.registry, undo: &mut self.undo, selection: &self.selection, actions: &mut self.actions }
    }

    pub fn is_loading(&self) -> bool {
        self.loading.is_some()
    }

    pub fn is_attaching(&self) -> bool {
        self.attaching.is_some()
    }

    /// `"Loading x.nif"` / `"Attaching x.nif"` for the viewport's loading overlay.
    pub fn busy_label(&self) -> Option<String> {
        self.loading.as_ref().map(|l| format!("Loading {}", l.filename)).or_else(|| self.attaching.as_ref().map(|a| format!("Attaching {}", a.filename)))
    }

    pub fn assets_for(&self, game_id: &str, nif_path: Option<&Path>) -> AssetContext {
        asset_context(self.toolkit_settings.as_ref(), game_id, nif_path, self.paths.mods_root.as_deref())
    }

    fn default_new_game_id(&self) -> String {
        if let Some(p) = self.registry.active_session().and_then(|s| s.game_profile) {
            return p.id.to_owned();
        }
        self.toolkit_settings.as_ref().map(|s| s.get_active_game().to_owned()).filter(|g| !g.is_empty()).unwrap_or_else(|| "fo4".into())
    }

    /// An empty root without a GPU.
    fn build_scene(&mut self, nif: &NifFile, nif_id: &str, assets: &AssetContext) -> SceneNode {
        let Some(g) = self.scene_gpu.as_mut() else { return empty_root(nif_id) };
        rebuild_scene_from_nif(&g.gpu, &mut g.textures, nif, assets, nif_id).unwrap_or_else(|e| {
            log::error!("Scene rebuild failed for {nif_id}: {e}");
            empty_root(nif_id)
        })
    }

    fn upload_prepared(&mut self, prepared: PreparedNifData) -> (SceneNode, NifFile) {
        let nif_arc = prepared.nif.clone();
        let nif_id = prepared.nif_id.clone();
        let root = match self.scene_gpu.as_mut() {
            Some(g) => upload_nif(&g.gpu, &mut g.textures, prepared).unwrap_or_else(|e| {
                log::error!("GPU upload failed for {nif_id}: {e}");
                empty_root(&nif_id)
            }),
            None => {
                drop(prepared);
                empty_root(&nif_id)
            }
        };
        (root, Arc::try_unwrap(nif_arc).unwrap_or_else(|a| (*a).clone()))
    }

    fn make_session(nif_id: &str, nif: NifFile, path: &str, root: SceneNode, profile: Option<&'static GameProfile>) -> EditorSession {
        let mut s = EditorSession::new(nif_id, nif, path, root);
        s.game_profile = profile;
        s.extra.anim_manager.scan(Some(&s.nif));
        refresh_particle_models(&mut s);
        s.extra.particle_runtime = (!s.extra.particle_models.is_empty()).then(|| ParticleRuntime::new(s.extra.particle_models.clone(), 0));
        s
    }

    fn install_main(&mut self, session: EditorSession) {
        self.nif_watcher.stop_watching();
        self.dialogs.nif_reload_pending = None;
        self.registry.clear();
        self.registry.add_session(session);
        self.registry.active_id = MAIN_ID.into();
        self.selection.clear();
        self.undo.clear();
        self.overlays_dirty = true;
        self.main_generation += 1;
        self.refresh_asset_watchers();
        self.load_particle_textures(MAIN_ID);
    }

    pub fn load_particle_textures(&mut self, nif_id: &str) {
        let Some(session) = self.registry.get_session(nif_id) else { return };
        if self.scene_gpu.is_none() || session.extra.particle_runtime.is_none() {
            return;
        }
        let assets = self.assets_for(session.game_profile.map_or("fo4", |p| p.id), Some(Path::new(&session.file_path)));
        let wanted: Vec<(usize, Option<String>, Option<String>)> =
            session.extra.particle_models.iter().map(|m| (m.system_block_id, m.source_texture.clone(), m.greyscale_texture.clone())).collect();
        let g = self.scene_gpu.as_mut().expect("checked");
        let mut load = |path: Option<String>, id: usize| {
            let path = path.filter(|p| !p.is_empty())?;
            g.textures.load_texture_path(&g.gpu, &assets, &path).inspect_err(|e| log::warn!("Failed to load particle texture {path} for block {id}: {e}")).ok()
        };
        let (mut textures, mut greyscale) = (HashMap::new(), HashMap::new());
        for (id, source, grey) in wanted {
            if let Some(t) = load(source, id) {
                textures.insert(id, t);
            }
            if let Some(t) = load(grey, id) {
                greyscale.insert(id, t);
            }
        }
        let session = self.registry.get_session_mut(nif_id).expect("checked");
        session.extra.particle_runtime = session.extra.particle_runtime.take().map(|r| r.with_textures(textures, greyscale));
    }

    pub fn new_blank_nif(&mut self, game_id: Option<&str>) -> bool {
        let game_id = game_id.map_or_else(|| self.default_new_game_id(), str::to_owned);
        let Some(profile) = get_profile(&game_id) else {
            self.status_text = format!("Unknown game: {game_id}");
            return false;
        };
        let mut nif = NifFile::new(&game_id);
        force_root_ninode(&mut nif);
        let assets = self.assets_for(&game_id, None);
        let root = self.build_scene(&nif, MAIN_ID, &assets);
        let mut session = Self::make_session(MAIN_ID, nif, UNTITLED, root, Some(profile));
        session.dirty = true;
        self.install_main(session);
        self.status_text = format!("New NIF: {UNTITLED}");
        true
    }

    /// Import New: replaces every session with an imported file (`toolbar::build_import_new`).
    pub fn install_imported(&mut self, game_id: &str, nif: NifFile, status: String) {
        let profile = get_profile(game_id);
        let assets = self.assets_for(game_id, None);
        let root = self.build_scene(&nif, MAIN_ID, &assets);
        let mut session = Self::make_session(MAIN_ID, nif, UNTITLED, root, profile);
        session.dirty = true;
        self.install_main(session);
        self.status_text = status;
    }

    pub fn paste_branch_into_new(&mut self, branch: &[NifBlock], source_block_id: usize, game_id: &str) {
        if !self.new_blank_nif(Some(game_id)) {
            return;
        }
        let pasted = self.registry.get_session_mut(MAIN_ID).and_then(|s| crate::doc::block_ops::paste_branch_into_new(&mut s.nif, branch));
        match pasted {
            Some(id) => {
                self.rebuild_scene(Some(MAIN_ID));
                self.selection.select(MAIN_ID, id as i64);
                self.status_text = format!("Pasted branch {source_block_id} into new NIF");
            }
            None => self.status_text = "Paste Branch Into New failed: empty branch".into(),
        }
    }

    pub fn load_nif(&mut self, path: &Path) {
        self.loading = None;
        if !path.exists() {
            self.recent.remove(path);
            self.status_text = format!("File not found (removed from recents): {}", file_name(&path.to_string_lossy()));
            return;
        }
        let profile = detect_game_profile(path);
        let assets = self.assets_for(profile.id, Some(path));
        let filename = file_name(&path.to_string_lossy());
        let owned = path.to_path_buf();
        let job = BackgroundJob::spawn("NIF load", move |_| prepare_nif_data(&owned, &assets, MAIN_ID).map_err(|e| e.to_string()));
        self.status_text = format!("Loading {filename}…");
        self.loading = Some(PendingLoad { job, filename, profile });
    }

    pub fn poll_loading(&mut self) {
        let Some(pending) = self.loading.as_mut() else { return };
        let Some(result) = pending.job.take_result() else { return };
        let PendingLoad { filename, profile, .. } = self.loading.take().expect("checked");
        let prepared = match result {
            Ok(p) => p,
            Err(e) => {
                log::error!("Failed to load NIF: {e}");
                self.status_text = format!("Error: {e}");
                return;
            }
        };
        let path = prepared.filepath.clone();
        let (root, nif) = self.upload_prepared(prepared);
        let session = Self::make_session(MAIN_ID, nif, &path.to_string_lossy(), root, Some(profile));
        self.install_main(session);
        self.status_text = format!("Loaded: {filename}");
        self.frame_all();
        self.recent.add(&path);
        self.nif_watcher.watch_session(&path);
    }

    /// Blocks until a pending load or attach finished and was applied (tests and screenshot runs).
    pub fn wait_for_background(&mut self) {
        while self.loading.as_ref().is_some_and(|l| l.job.is_running()) || self.attaching.as_ref().is_some_and(|a| a.job.is_running()) {
            std::thread::yield_now();
        }
        self.poll_loading();
        self.poll_attaching();
    }

    pub fn frame_all(&mut self) {
        let Some(root) = self.registry.get_session(MAIN_ID).map(|s| &s.scene_root) else { return };
        let (center, radius) = aggregate_bounds(root);
        self.scene_radius = radius;
        if radius > 0.0 {
            self.frame_request = Some((center, radius));
        }
    }

    /// Re-uploads a session after an edit and re-scans its animation and particles.
    pub fn rebuild_scene(&mut self, nif_id: Option<&str>) {
        let nif_id = nif_id.map_or_else(|| self.registry.active_id.clone(), str::to_owned);
        let Some(session) = self.registry.get_session(&nif_id) else { return };
        let game = session.game_profile.map_or("fo4", |p| p.id);
        let assets = self.assets_for(game, Some(Path::new(&session.file_path)));
        let nif = session.nif.clone();
        let root = self.build_scene(&nif, &nif_id, &assets);
        let session = self.registry.get_session_mut(&nif_id).expect("checked");
        session.scene_root = root;
        sync_visibility(&mut session.scene_root, &session.hidden_block_ids);
        session.extra.anim_manager.scan(Some(&session.nif));
        session.extra.anim_manager.invalidate_node_cache();
        refresh_particle_models(session);
        let previous = session.extra.particle_runtime.take();
        if !session.extra.particle_models.is_empty() {
            let mut runtime = ParticleRuntime::new(session.extra.particle_models.clone(), 0);
            if let Some(prev) = &previous {
                runtime.restore_playback_from(prev);
            }
            session.extra.particle_runtime = Some(runtime);
        }
        update_session_transforms(&mut self.registry);
        self.overlays_dirty = true;
        self.load_particle_textures(&nif_id);
    }

    /// Toggles display of a scene node of the active NIF (the file is unchanged).
    pub fn toggle_visibility(&mut self, nif_id: &str, block_id: usize) {
        let Some(s) = self.registry.get_session_mut(nif_id) else { return };
        let id = block_id as u32;
        if !s.hidden_block_ids.remove(&id) {
            s.hidden_block_ids.insert(id);
        }
        let hidden = s.hidden_block_ids.clone();
        sync_visibility(&mut s.scene_root, &hidden);
    }

    pub fn unhide_all(&mut self, nif_id: &str) {
        let Some(s) = self.registry.get_session_mut(nif_id) else { return };
        s.hidden_block_ids.clear();
        sync_visibility(&mut s.scene_root, &BTreeSet::new());
    }

    pub fn undo_last(&mut self) {
        let target = self.undo.undo_target().map(str::to_owned);
        if self.undo.undo(&mut self.registry).is_some() {
            self.rebuild_scene(target.as_deref().filter(|t| self.registry.get_session(t).is_some()));
            self.status_text = "Undo".into();
        }
    }

    pub fn redo_last(&mut self) {
        let target = self.undo.redo_target().map(str::to_owned);
        if self.undo.redo(&mut self.registry).is_some() {
            self.rebuild_scene(target.as_deref().filter(|t| self.registry.get_session(t).is_some()));
            self.status_text = "Redo".into();
        }
    }

    /// Ctrl+S: saves the main NIF, or opens the per-NIF dialog when several are open.
    pub fn save(&mut self) {
        let Some(active) = self.registry.active_session() else { return };
        if active.read_only {
            self.status_text = "Cannot save: read-only session".into();
            return;
        }
        if self.registry.has_multiple_nifs() {
            self.dialogs.save_open = true;
        } else {
            self.save_session(MAIN_ID);
        }
    }

    pub fn save_all(&mut self) {
        let dirty: Vec<String> = self.registry.all_sessions().iter().filter(|s| s.dirty && !s.read_only).map(|s| s.nif_id.clone()).collect();
        for id in dirty {
            self.save_session(&id);
        }
    }

    pub fn save_session(&mut self, nif_id: &str) {
        let Some(session) = self.registry.get_session_mut(nif_id) else { return };
        let path = PathBuf::from(&session.file_path);
        match session.nif.save(Some(path.clone())) {
            Ok(()) => {
                session.dirty = false;
                self.nif_watcher.mark_saved(&path);
                self.status_text = format!("Saved: {}", file_name(&session.file_path));
                log::info!("Saved NIF: {}", path.display());
            }
            Err(e) => {
                log::error!("Failed to save {nif_id}: {e}");
                self.status_text = format!("Save error: {e}");
            }
        }
    }

    pub fn close_nif(&mut self) {
        self.registry.clear();
        self.selection.clear();
        self.undo.clear();
        self.nif_watcher.stop_watching();
        self.texture_watcher.stop();
        self.material_watcher.stop();
        self.material_watch_nif_ids.clear();
        self.dialogs.nif_reload_pending = None;
        self.loading = None;
        self.attaching = None;
        self.status_text.clear();
    }

    /// Dirty sessions that unsaved-changes prompts (close, quit) should name.
    pub fn dirty_sessions(&self) -> Vec<String> {
        self.registry.all_sessions().iter().filter(|s| s.dirty && !s.read_only).map(|s| s.nif_id.clone()).collect()
    }

    /// Detaches a child NIF and its own children; a dirty one opens the save/discard prompt unless `force`.
    pub fn detach_nif(&mut self, nif_id: &str, save: bool, force: bool) {
        let Some(session) = self.registry.get_session(nif_id) else { return };
        if session.dirty && !save && !force {
            self.dialogs.pending_detach = Some(nif_id.to_owned());
            return;
        }
        if save && session.dirty {
            self.save_session(nif_id);
        }
        let children: Vec<String> = self.registry.get_children(nif_id).iter().map(|c| c.nif_id.clone()).collect();
        for child in children {
            self.detach_nif(&child, save, true);
        }
        self.undo.filter_nif(nif_id);
        if let Some(removed) = self.registry.remove_session(nif_id) {
            let others: Vec<String> = self.registry.all_sessions().iter().map(|s| s.file_path.clone()).collect();
            self.nif_watcher.unwatch_session(Path::new(&removed.file_path), others.iter().map(String::as_str));
        }
        if self.selection.nif_id.as_deref() == Some(nif_id) {
            self.selection.clear();
        }
        self.refresh_asset_watchers();
        update_session_transforms(&mut self.registry);
        self.overlays_dirty = true;
        log::info!("Detached NIF: {nif_id}");
    }

    pub fn bash_nif(&mut self, path: &Path) {
        if self.registry.get_session(MAIN_ID).is_none() {
            self.status_text = "No NIF loaded — open a NIF before bashing".into();
            return;
        }
        let source = match NifFile::load(path) {
            Ok(s) => s,
            Err(e) => {
                self.status_text = format!("Failed to load source NIF: {e}");
                return;
            }
        };
        let target = &mut self.registry.get_session_mut(MAIN_ID).expect("checked").nif;
        let result = crate::doc::bash::bash_nif(target, &source, &path.to_string_lossy());
        if !result.error.is_empty() {
            self.status_text = format!("Bash failed: {}", result.error);
            return;
        }
        if let Some(action) = result.action {
            self.undo.push(&mut self.registry, MAIN_ID, Box::new(action));
        }
        self.rebuild_scene(Some(MAIN_ID));
        let mut msg = format!("Bashed {} ({} blocks added)", file_name(&path.to_string_lossy()), result.blocks_added);
        if !result.skipped.is_empty() {
            msg.push_str(&format!(", {} skipped", result.skipped.len()));
        }
        self.status_text = msg;
    }

    /// Opens the first dropped NIF-like file; the workspace checks the drop landed in the viewport.
    pub fn handle_file_drop(&mut self, paths: &[PathBuf]) -> bool {
        if let Some(p) = paths.iter().find(|p| crate::doc::file_types::is_nif_like_path(p)) {
            self.load_nif(p);
            return true;
        }
        self.status_text = "Drop a .nif, .bto, or .btr file to open it".into();
        false
    }

    pub fn refresh_asset_watchers(&mut self) {
        if let Some(g) = &self.scene_gpu {
            self.texture_watcher.start(g.textures.loaded_paths());
        }
        let mut paths = Vec::new();
        let mut owners: HashMap<String, BTreeSet<String>> = HashMap::new();
        for s in self.registry.all_sessions() {
            let assets = asset_context(self.toolkit_settings.as_ref(), s.game_profile.map_or("fo4", |p| p.id), Some(Path::new(&s.file_path)), self.paths.mods_root.as_deref());
            for p in renderer::collect_nif_material_paths(&s.nif, &assets) {
                owners.entry(watch_key(&p)).or_default().insert(s.nif_id.clone());
                paths.push(p);
            }
        }
        self.material_watch_nif_ids = owners;
        self.material_watcher.start(paths);
    }

    /// Per frame: NIF changed on disk (reload or prompt), materials and textures changed.
    pub fn poll_watchers(&mut self) {
        if let Some(path) = self.nif_watcher.check_reload() {
            if self.panels.settings.nif_reload_prompt {
                self.dialogs.nif_reload_pending = Some(path);
            } else {
                self.load_nif(&path);
            }
        }
        let changed = self.material_watcher.check_reloads();
        if !changed.is_empty() && !self.registry.is_empty() {
            let mut ids: BTreeSet<String> = BTreeSet::new();
            for p in &changed {
                if let Some(g) = self.scene_gpu.as_mut() {
                    g.textures.invalidate_material_source(&p.to_string_lossy());
                }
                ids.extend(self.material_watch_nif_ids.get(&watch_key(&p.to_string_lossy())).into_iter().flatten().cloned());
            }
            if ids.is_empty() {
                ids.insert(self.registry.active_id.clone());
            }
            for id in ids {
                self.rebuild_scene(Some(&id));
            }
            self.refresh_asset_watchers();
            self.status_text = if changed.len() == 1 {
                format!("Reloaded material: {}", file_name(&changed[0].to_string_lossy()))
            } else {
                format!("Reloaded {} materials", changed.len())
            };
        }
        let textures = self.texture_watcher.check_reloads();
        if let Some(g) = self.scene_gpu.as_mut() {
            let assets = AssetContext { texture_dirs: Vec::new(), archives: Vec::new(), game: renderer::GameId::Fo4 };
            for p in textures {
                if let Err(e) = g.textures.reload_texture_inplace(&g.gpu, &assets, &p.to_string_lossy()) {
                    log::warn!("Texture reload failed ({}): {e}", p.display());
                }
            }
        }
    }

    pub fn save_settings(&mut self) {
        self.settings.shadows = self.toggles.shadows;
        self.settings.ssao = self.toggles.ssao;
        self.settings.show_vertices = self.toggles.show_vertices;
        self.settings.show_collision = self.show_collision;
        self.settings.show_lights = self.show_lights;
        self.settings.save(&self.paths.editor_settings);
    }

    /// Per frame, before the panels draw: finished jobs, watchers.
    pub fn update(&mut self) {
        self.poll_loading();
        self.poll_attaching();
        self.poll_watchers();
    }
}

fn watch_key(path: &str) -> String {
    std::path::absolute(path).map_or_else(|_| path.to_owned(), |p| p.to_string_lossy().to_lowercase())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn test_app(dir: &Path) -> EditorApp {
        let paths = AppPaths { editor_settings: dir.join("editor_settings.json"), recent: dir.join("recent.json"), mods_root: None };
        EditorApp::new(paths, None)
    }

    pub(crate) fn write_nif(dir: &Path, name: &str) -> PathBuf {
        let mut nif = NifFile::new("fo4");
        force_root_ninode(&mut nif);
        let shape = nif.add_block("BSTriShape", None);
        nif.blocks[shape].set_field("Name", NifValue::String("Shape".into()));
        nif.blocks[0].set_field("Children", NifValue::Array(vec![NifValue::Ref(shape as i32)]));
        nif.blocks[0].set_field("Num Children", NifValue::UInt(1));
        let path = dir.join(name);
        nif.save(Some(path.clone())).expect("save fixture");
        path
    }

    #[test]
    fn background_load_installs_main_and_records_recent() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        let path = write_nif(dir.path(), "a.nif");
        app.load_nif(&path);
        assert!(app.is_loading() && app.status_text.starts_with("Loading a.nif"));
        app.wait_for_background();
        assert!(!app.is_loading());
        assert_eq!(app.status_text, "Loaded: a.nif");
        let main = app.registry.get_session(MAIN_ID).unwrap();
        assert_eq!(main.game_profile.unwrap().id, "fo4");
        assert_eq!(main.nif.blocks.len(), 2);
        assert_eq!(app.recent.list().len(), 1);
    }

    #[test]
    fn missing_file_is_removed_from_recents() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        let gone = dir.path().join("gone.nif");
        std::fs::write(&gone, b"x").unwrap();
        app.recent.add(&gone);
        std::fs::remove_file(&gone).unwrap();
        app.load_nif(&gone);
        assert!(!app.is_loading());
        assert!(app.status_text.contains("removed from recents"));
        assert!(app.recent.list().is_empty());
    }

    #[test]
    fn unreadable_nif_reports_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        let bad = dir.path().join("bad.nif");
        std::fs::create_dir(&bad).unwrap(); // exists but cannot be read as a file
        app.load_nif(&bad);
        app.wait_for_background();
        assert!(app.status_text.starts_with("Error:"), "{}", app.status_text);
        assert!(app.registry.is_empty());
    }

    #[test]
    fn new_blank_save_close_and_undo() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        assert!(!app.new_blank_nif(Some("nope")));
        assert!(app.new_blank_nif(Some("skyrimse")));
        let main = app.registry.get_session(MAIN_ID).unwrap();
        assert!(main.dirty && main.file_path == UNTITLED);
        assert_eq!(main.nif.blocks[0].type_name, "NiNode");
        assert_eq!(app.default_new_game_id(), "skyrimse");

        let path = write_nif(dir.path(), "b.nif");
        app.load_nif(&path);
        app.wait_for_background();
        app.registry.get_session_mut(MAIN_ID).unwrap().read_only = true;
        app.save();
        assert_eq!(app.status_text, "Cannot save: read-only session");
        app.registry.get_session_mut(MAIN_ID).unwrap().read_only = false;
        app.ctx().set_field(MAIN_ID, 1, "Name", NifValue::String("Shape".into()), NifValue::String("Renamed".into()));
        assert!(app.registry.get_session(MAIN_ID).unwrap().dirty);
        app.save();
        assert_eq!(app.status_text, "Saved: b.nif");
        assert_eq!(NifFile::load(&path).unwrap().blocks[1].get_field("Name"), Some(&NifValue::String("Renamed".into())));
        app.undo_last();
        assert_eq!(app.status_text, "Undo");
        assert_eq!(app.registry.get_session(MAIN_ID).unwrap().nif.blocks[1].get_field("Name"), Some(&NifValue::String("Shape".into())));
        app.redo_last();
        assert_eq!(app.status_text, "Redo");

        app.close_nif();
        assert!(app.registry.is_empty() && !app.undo.can_undo() && app.status_text.is_empty());
    }

    #[test]
    fn file_drop_opens_only_nif_like_files() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        assert!(!app.handle_file_drop(&[dir.path().join("a.txt")]));
        assert_eq!(app.status_text, "Drop a .nif, .bto, or .btr file to open it");
        let path = write_nif(dir.path(), "c.btr");
        assert!(app.handle_file_drop(&[dir.path().join("a.txt"), path]));
        app.wait_for_background();
        assert_eq!(app.status_text, "Loaded: c.btr");
    }

    #[test]
    fn aggregate_bounds_spans_all_spheres() {
        let mut root = SceneNode::new("r", None, "main");
        for x in [-1.0, 1.0] {
            let mut n = SceneNode::new("n", Some(1), "main");
            (n.bound_center, n.bound_radius) = (Vec3::new(x, 0.0, 0.0), 0.5);
            root.children.push(n);
        }
        assert_eq!(aggregate_bounds(&root), (Vec3::ZERO, 1.5));
        assert_eq!(aggregate_bounds(&SceneNode::new("e", None, "main")).1, 0.0);
    }
}
