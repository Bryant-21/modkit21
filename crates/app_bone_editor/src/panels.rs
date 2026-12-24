use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use havok::animation::bone_edit::PoseEdits;
use havok::animation::bone_edit::apply_pose::{FileResult, apply_pose_to_folder};
use nif_core::bone_edit::bone_classifier::BoneCategory;
use nif_core::bone_edit::skeleton::SkeletonManager;
use renderer::Gpu;
use ui_kit::dear_app::imgui::{StyleColor, TreeNodeFlags, Ui};
use ui_kit::dialogs::{pick_file, pick_folder};
use ui_kit::widgets::{scaled, semantic_color};

use crate::app::BoneEditorApp;

const HKX_FILTERS: &[(&str, &str)] = &[("HKX", "*.hkx"), ("All", "*.*")];
const NIF_FILTERS: &[(&str, &str)] = &[("NIF", "*.nif"), ("All", "*.*")];

fn existing_file(path: &str) -> Option<PathBuf> {
    let path = PathBuf::from(path.trim());
    path.is_file().then_some(path)
}

/// Text field + Browse; true when the path changed to an existing file (typed or picked).
fn file_row(ui: &Ui, id: &str, path: &mut String, title: &str, filters: &[(&str, &str)]) -> bool {
    let typed = ui.input_text(format!("##{id}"), path).build();
    ui.same_line();
    if ui.button(format!("Browse##{id}"))
        && let Some(picked) = pick_file(title, filters, "")
    {
        *path = picked.to_string_lossy().into_owned();
        return true;
    }
    typed && existing_file(path).is_some()
}

fn hkx_count(folder: &str, recursive: bool) -> usize {
    let folder = Path::new(folder.trim());
    if folder.as_os_str().is_empty() || !folder.is_dir() {
        return 0;
    }
    havok::animation::bone_edit::apply_pose::discover_hkx_files(folder, recursive).len()
}

#[derive(Default)]
pub struct SetupPanel {
    pub skeleton_path: String,
    pub body_mesh_path: String,
    pub weapon_mesh_path: String,
    pub reference_anim_path: String,
    pub anim_folder_path: String,
    pub output_folder_path: String,
    pub skeleton_loaded: bool,
    pub mesh_loaded: bool,
    pub anim_loaded: bool,
    pub anim_file_count: usize,
    pub recursive: bool,
}

impl SetupPanel {
    pub fn anim_folder(&self) -> Option<PathBuf> {
        let p = PathBuf::from(self.anim_folder_path.trim());
        (!p.as_os_str().is_empty() && p.is_dir()).then_some(p)
    }

    pub fn output_folder(&self) -> Option<PathBuf> {
        let p = self.output_folder_path.trim();
        (!p.is_empty()).then(|| PathBuf::from(p))
    }

    pub fn refresh_anim_count(&mut self) {
        self.anim_file_count = hkx_count(&self.anim_folder_path, self.recursive);
    }

    pub fn draw(&mut self, ui: &Ui, app: &mut BoneEditorApp, gpu: Option<&Gpu>) {
        ui.text("Skeleton HKX");
        if file_row(
            ui,
            "skel",
            &mut self.skeleton_path,
            "Select Skeleton HKX",
            HKX_FILTERS,
        ) {
            self.load_skeleton(app);
        }
        if self.skeleton_loaded
            && let Some(skeleton) = app.skeleton()
        {
            ui.text_colored(semantic_color(ui, "success"), format!("OK — {} bones", skeleton.bone_count()));
        }
        ui.spacing();
        ui.separator();
        ui.spacing();

        ui.text("Body Mesh NIF");
        if file_row(
            ui,
            "body",
            &mut self.body_mesh_path,
            "Select Body Mesh NIF",
            NIF_FILTERS,
        ) {
            self.load_mesh(app, gpu);
        }
        if self.mesh_loaded {
            ui.text_colored(semantic_color(ui, "success"), "OK");
        }
        ui.spacing();

        ui.text("Weapon NIF (optional)");
        if file_row(
            ui,
            "wpn",
            &mut self.weapon_mesh_path,
            "Select Weapon NIF",
            NIF_FILTERS,
        ) {
            self.load_weapon(app, gpu);
        }
        ui.spacing();
        ui.separator();
        ui.spacing();

        ui.text("Reference Animation HKX (optional)");
        if file_row(
            ui,
            "ref",
            &mut self.reference_anim_path,
            "Select Reference HKX",
            HKX_FILTERS,
        ) {
            self.load_reference_anim(app);
        }
        if self.anim_loaded {
            ui.text_colored(semantic_color(ui, "success"), "Pose loaded");
        }
        ui.spacing();
        ui.separator();
        ui.spacing();

        ui.text("Animation Folder");
        if ui.input_text("##af", &mut self.anim_folder_path).build() {
            self.refresh_anim_count();
        }
        ui.same_line();
        if ui.button("Browse##af")
            && let Some(p) = pick_folder("Select Animation Folder", &self.anim_folder_path)
        {
            self.anim_folder_path = p.to_string_lossy().into_owned();
            self.refresh_anim_count();
        }
        if ui.checkbox("Include subfolders", &mut self.recursive) {
            self.refresh_anim_count();
        }
        if self.anim_file_count > 0 {
            let label = if self.recursive {
                "files (recursive)"
            } else {
                "files"
            };
            ui.text(format!("{} .hkx {label} found", self.anim_file_count));
        }
        ui.spacing();

        ui.text("Output Folder");
        ui.input_text("##of", &mut self.output_folder_path).build();
        ui.same_line();
        if ui.button("Browse##of")
            && let Some(p) = pick_folder("Select Output Folder", &self.output_folder_path)
        {
            self.output_folder_path = p.to_string_lossy().into_owned();
        }
    }

    fn report(result: anyhow::Result<()>, app: &mut BoneEditorApp, what: &str) -> bool {
        match result {
            Ok(()) => true,
            Err(err) => {
                log::error!("{what} failed: {err:#}");
                app.status_text = format!("Error: {err}");
                false
            }
        }
    }

    fn load_skeleton(&mut self, app: &mut BoneEditorApp) {
        let Some(path) = existing_file(&self.skeleton_path) else {
            return;
        };
        if Self::report(app.load_skeleton(&path, None), app, "Skeleton load") {
            self.skeleton_loaded = true;
            let bones = app.skeleton().map_or(0, SkeletonManager::bone_count);
            app.status_text = format!("Skeleton loaded: {bones} bones");
        }
    }

    fn load_mesh(&mut self, app: &mut BoneEditorApp, gpu: Option<&Gpu>) {
        let (Some(path), Some(gpu)) = (existing_file(&self.body_mesh_path), gpu) else {
            return;
        };
        if Self::report(app.load_mesh(gpu, &path), app, "Body mesh load") {
            self.mesh_loaded = true;
            app.status_text = "Body mesh loaded".into();
        }
    }

    fn load_weapon(&mut self, app: &mut BoneEditorApp, gpu: Option<&Gpu>) {
        let (Some(path), Some(gpu)) = (existing_file(&self.weapon_mesh_path), gpu) else {
            return;
        };
        if Self::report(app.load_weapon(gpu, &path), app, "Weapon load") {
            app.status_text = "Weapon loaded".into();
        }
    }

    fn load_reference_anim(&mut self, app: &mut BoneEditorApp) {
        let Some(path) = existing_file(&self.reference_anim_path) else {
            return;
        };
        if Self::report(app.load_reference_pose(&path), app, "Reference pose load") {
            self.anim_loaded = true;
            app.status_text = format!(
                "Reference pose loaded from {}",
                path.file_name().unwrap_or_default().to_string_lossy()
            );
        }
    }

    pub fn on_preset_load(
        &mut self,
        app: &mut BoneEditorApp,
        gpu: &Gpu,
        hkx: &Path,
        skeleton_nif: Option<&Path>,
        body_nifs: &[PathBuf],
    ) {
        let result = app.load_composite_body(gpu, hkx, skeleton_nif, body_nifs);
        if Self::report(result, app, "Preset body load") {
            self.skeleton_path = hkx.to_string_lossy().into_owned();
            self.skeleton_loaded = app.session.is_some();
            self.mesh_loaded = app.mesh_count() > 0;
        }
    }
}

pub const CATEGORIES: [BoneCategory; 4] = [
    BoneCategory::LimbSegment,
    BoneCategory::IkTip,
    BoneCategory::IkPole,
    BoneCategory::Mount,
];

pub fn category_label(cat: BoneCategory) -> &'static str {
    match cat {
        BoneCategory::LimbSegment => "LIMB",
        BoneCategory::IkTip => "IK_TIP",
        BoneCategory::IkPole => "IK_POLE",
        BoneCategory::Mount => "MOUNT",
    }
}

fn category_text_color(cat: BoneCategory) -> [f32; 4] {
    match cat {
        BoneCategory::LimbSegment => [0.6, 0.6, 0.6, 1.0],
        BoneCategory::IkTip => [0.2, 0.8, 1.0, 1.0],
        BoneCategory::IkPole => [1.0, 0.3, 0.95, 1.0],
        BoneCategory::Mount => [0.95, 0.85, 0.2, 1.0],
    }
}

pub struct BonePanel {
    pub search: String,
    pub edited_only: bool,
    /// Per-category visibility, in `CATEGORIES` order; drives the list and the viewport overlay.
    pub show_categories: [bool; 4],
    pub show_pole_handles: bool,
}

impl Default for BonePanel {
    fn default() -> Self {
        Self {
            search: String::new(),
            edited_only: false,
            show_categories: [true; 4],
            show_pole_handles: true,
        }
    }
}

impl BonePanel {
    /// Bones hidden by the category filters, on top of the classifier's hidden set.
    pub fn extra_hidden(&self, app: &BoneEditorApp) -> std::collections::BTreeSet<String> {
        let Some(session) = &app.session else {
            return Default::default();
        };
        let hidden: Vec<BoneCategory> = CATEGORIES
            .iter()
            .zip(self.show_categories)
            .filter(|(_, shown)| !shown)
            .map(|(c, _)| *c)
            .collect();
        if hidden.is_empty() {
            return Default::default();
        }
        session
            .skeleton
            .bone_names
            .iter()
            .filter(|n| hidden.contains(&session.category(n)))
            .cloned()
            .collect()
    }

    pub fn draw(&mut self, ui: &Ui, app: &mut BoneEditorApp) {
        if app.session.is_none() {
            ui.text_disabled("Load a skeleton first");
            return;
        }
        let style = ui.clone_style();
        let checkbox_width = |label: &str| ui.calc_text_size(label)[0] + ui.frame_height() + style.item_inner_spacing()[0];
        let search_label = ui.calc_text_size("Search")[0] + style.item_inner_spacing()[0];
        ui.set_next_item_width(-(search_label + checkbox_width("Edited only") + style.item_spacing()[0] * 2.0));
        ui.input_text("Search", &mut self.search).build();
        ui.same_line();
        ui.checkbox("Edited only", &mut self.edited_only);
        let wrapping_same_line = |label: &str| {
            ui.same_line();
            if ui.content_region_avail()[0] < checkbox_width(label) {
                ui.new_line();
            }
        };
        for (i, cat) in CATEGORIES.into_iter().enumerate() {
            if i > 0 {
                wrapping_same_line(category_label(cat));
            }
            let _c = ui.push_style_color(StyleColor::Text, category_text_color(cat));
            ui.checkbox(category_label(cat), &mut self.show_categories[i]);
        }
        wrapping_same_line("POLE");
        {
            let _c = ui.push_style_color(StyleColor::Text, [1.0, 0.55, 0.1, 1.0]);
            ui.checkbox("POLE", &mut self.show_pole_handles);
        }
        ui.separator();

        let extra_hidden = self.extra_hidden(app);
        let search = self.search.trim().to_lowercase();
        let Some(session) = app.session.as_mut() else {
            return;
        };
        let edited: std::collections::BTreeSet<String> = session
            .pose
            .edited_bones()
            .into_iter()
            .map(str::to_owned)
            .collect();
        let names = session.skeleton.bone_names.clone();
        ui.child_window("##bone_list")
            .size([0.0, -scaled(ui, 110.0)])
            .build(ui, || {
                for name in &names {
                    if app.classifier_hidden.contains(name)
                        || extra_hidden.contains(name)
                        || (!search.is_empty() && !name.to_lowercase().contains(&search))
                        || (self.edited_only && !edited.contains(name))
                    {
                        continue;
                    }
                    let cat = session.category(name);
                    let marker = if edited.contains(name) { " *" } else { "" };
                    let selected = app.interact.selected_bone.as_deref() == Some(name.as_str());
                    let clicked = {
                        let _c = ui.push_style_color(StyleColor::Text, category_text_color(cat));
                        ui.selectable_config(format!("{name}  [{}]{marker}", category_label(cat)))
                            .selected(selected)
                            .build()
                    };
                    if clicked {
                        app.interact.select_bone(Some(name.clone()), session);
                    }
                    if let Some(_popup) = ui.begin_popup_context_item() {
                        ui.text("Set type:");
                        ui.separator();
                        for new_cat in CATEGORIES {
                            if ui.menu_item(category_label(new_cat)) {
                                session.set_category_override(name, new_cat);
                            }
                        }
                        ui.separator();
                        let has_transforms = session.pose.get_local_transform(name).is_some();
                        if ui.menu_item_enabled_selected_no_shortcut(
                            "Clear transforms",
                            false,
                            has_transforms,
                        ) {
                            session.reset_bone(name);
                        }
                    }
                }
            });
        ui.separator();

        let Some(sel) = app.interact.selected_bone.clone() else {
            ui.text_disabled("(no bone selected)");
            return;
        };
        ui.text(format!("Selected: {sel}"));
        match session.pose.get_local_transform(&sel) {
            None => ui.text_disabled("  no edits"),
            Some((r, t)) => {
                ui.text(format!(
                    "  rot: ({:+.3}, {:+.3}, {:+.3}, {:+.3})",
                    r[0], r[1], r[2], r[3]
                ));
                ui.text(format!(
                    "  trans: ({:+.3}, {:+.3}, {:+.3})",
                    t[0], t[1], t[2]
                ));
                if ui.button("Reset Bone") {
                    session.reset_bone(&sel);
                }
            }
        }
    }
}

#[derive(Default)]
struct ApplyState {
    running: bool,
    progress: f32,
    current_file: String,
    results_text: String,
    failed: Vec<(String, String)>,
}

#[derive(Default)]
pub struct ApplyPanel {
    pub dry_run: bool,
    state: Arc<Mutex<ApplyState>>,
}

pub fn summarize(results: &[FileResult], dry_run: bool) -> String {
    let successes = results.iter().filter(|r| r.success).count();
    let failures = results.len() - successes;
    let mode = if dry_run { "DRY RUN" } else { "Done" };
    let failed = if failures > 0 {
        format!(" ({failures} failed)")
    } else {
        String::new()
    };
    format!(
        "{mode}: {successes}/{} files processed{failed}",
        results.len()
    )
}

impl ApplyPanel {
    pub fn is_running(&self) -> bool {
        self.state.lock().is_ok_and(|s| s.running)
    }

    pub fn draw(&mut self, ui: &Ui, app: &BoneEditorApp, setup: &SetupPanel) {
        let Some(session) = &app.session else {
            ui.text_disabled("Load a skeleton first");
            return;
        };
        let edited: Vec<&str> = session.pose.edited_bones().into_iter().collect();
        ui.text(format!("Edited bones: {}", edited.len()));
        if !edited.is_empty() {
            let more = if edited.len() > 6 { "..." } else { "" };
            ui.text_disabled(format!(
                "  {}{more}",
                edited[..edited.len().min(6)].join(", ")
            ));
        }
        let (anim_folder, out_folder) = (setup.anim_folder(), setup.output_folder());
        ui.text(format!("Animations: {}", setup.anim_file_count));
        ui.spacing();
        ui.checkbox("Dry run", &mut self.dry_run);

        let running = self.is_running();
        let can_apply =
            !running && !edited.is_empty() && anim_folder.is_some() && out_folder.is_some();
        {
            let _d = ui.begin_disabled_with_cond(!can_apply);
            if ui.button_with_size("Apply to All", [-1.0, 0.0])
                && let (Some(anim), Some(out)) = (anim_folder, out_folder)
            {
                self.start_batch(app, setup, anim, out);
            }
        }

        let Ok(state) = self.state.lock() else {
            return;
        };
        if state.running {
            ui.progress_bar(state.progress).size([-1.0, 0.0]).build();
            if !state.current_file.is_empty() {
                ui.text(&state.current_file);
            }
        }
        if !state.results_text.is_empty() {
            ui.spacing();
            ui.text_wrapped(&state.results_text);
        }
        if !state.failed.is_empty() {
            ui.spacing();
            let header = format!("Failed files ({})##fail", state.failed.len());
            if ui.collapsing_header(header, TreeNodeFlags::NONE) {
                for (name, msg) in &state.failed {
                    ui.text_colored(semantic_color(ui, "error"), format!("  {name}"));
                    ui.indent_by(scaled(ui, 24.0));
                    ui.text_wrapped(format!("— {msg}"));
                    ui.unindent_by(scaled(ui, 24.0));
                }
            }
        }
    }

    fn start_batch(
        &mut self,
        app: &BoneEditorApp,
        setup: &SetupPanel,
        anim: PathBuf,
        out: PathBuf,
    ) {
        let skeleton_path = PathBuf::from(setup.skeleton_path.trim());
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        if skeleton_path.as_os_str().is_empty() {
            state.results_text = "No skeleton path".into();
            return;
        }
        let Some(session) = &app.session else {
            return;
        };
        let pose = PoseEdits {
            rotations: session
                .pose
                .rotations
                .iter()
                .map(|(k, v)| (k.clone(), *v))
                .collect(),
            translations: session
                .pose
                .translations
                .iter()
                .map(|(k, v)| (k.clone(), *v))
                .collect(),
        };
        *state = ApplyState {
            running: true,
            ..Default::default()
        };
        drop(state);
        let (shared, dry_run, recursive) = (self.state.clone(), self.dry_run, setup.recursive);
        std::thread::spawn(move || {
            let text = run_batch(
                &shared,
                &pose,
                &skeleton_path,
                &anim,
                &out,
                dry_run,
                recursive,
            );
            if let Ok(mut s) = shared.lock() {
                s.results_text = text;
                s.running = false;
                s.current_file.clear();
            }
        });
    }
}

fn run_batch(
    shared: &Arc<Mutex<ApplyState>>,
    pose: &PoseEdits,
    skeleton_path: &Path,
    anim: &Path,
    out: &Path,
    dry_run: bool,
    recursive: bool,
) -> String {
    // apply_pose_to_folder reads bone names from the plain HKX skeleton (no NIF augmentation).
    let skeleton = match std::fs::read(skeleton_path)
        .map_err(|e| e.to_string())
        .and_then(|b| SkeletonManager::from_hkx_bytes(&b))
    {
        Ok(s) => s,
        Err(err) => {
            log::error!("Batch apply failed: {err}");
            return format!("Error: {err}");
        }
    };
    let mut progress = |cur: usize, total: usize, name: &str| {
        if let Ok(mut s) = shared.lock() {
            s.progress = cur as f32 / total.max(1) as f32;
            s.current_file = name.to_owned();
        }
    };
    let results = apply_pose_to_folder(
        pose,
        &skeleton.bone_names,
        anim,
        out,
        dry_run,
        Some(&mut progress),
        recursive,
    );
    let failed: Vec<(String, String)> = results
        .iter()
        .filter(|r| !r.success)
        .map(|r| (r.filename.clone(), r.message.clone()))
        .collect();
    for (name, msg) in &failed {
        log::warn!("apply failed: {name} — {msg}");
    }
    if let Ok(mut s) = shared.lock() {
        s.failed = failed;
    }
    summarize(&results, dry_run)
}
