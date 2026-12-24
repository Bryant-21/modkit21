use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;

use mod_manager::controller::Controller;
use mod_manager::fomod::{Choices, EXTENDERS, Evaluation, FileStates, GroupView};
use mod_manager::op::Op;
use ui_kit::dear_app::imgui::{ChildFlags, ListClipper, TreeNodeFlags, Ui};
use ui_kit::dialogs::{pick_file, pick_folder};
use ui_kit::image_inspector::{ImageInspector, TextureRegistry};
use ui_kit::widgets::{heading, scaled, section, semantic_color, status_indicator};

use crate::section::disclosure;
use crate::ctx::Ctx;
use crate::download_install::Prepare;
use crate::download_jobs::thousands;
use crate::install_mapping::MappingUi;
use crate::install_sources::SourcesUi;
use crate::installer_decoration::HeaderUi;
use crate::installer_repair::InstallerRepairUi;
use crate::nav::{Dialog, Nav};
use crate::nexus::{button, report, show};
use crate::recovery::show_owned_review;
use crate::testing::record;
use crate::toolbar::fill_width;

const FILE_STATES: [&str; 4] = ["Unknown", "Missing", "Inactive", "Active"];
const EXCLUSIVE: [&str; 2] = ["SelectExactlyOne", "SelectAtMostOne"];

/// Package identity, policy, choices, game/FOMM versions, file-state revision, extender versions.
type EvaluationKey = (usize, String, Choices, String, String, u64, BTreeMap<String, String>);
/// Source, pixel buffer address and size of the shown artwork.
type ArtworkKey = (String, usize, u32, u32);

#[derive(Default)]
pub struct InstallUi {
    pub install_name: String,
    pub replacement_ack: bool,
    pub content_root: String,
    /// Package the root was last auto-detected for, with its entries and folder list.
    detected_for: Option<usize>,
    entries: Vec<String>,
    folders: Vec<String>,
    pub step: usize,
    pub manual: bool,
    /// Base mod of an additive update; empty for a new owned mod.
    pub overlay: String,
    pub repair: InstallerRepairUi,
    pub mapping: MappingUi,
    pub sources: SourcesUi,
    header: HeaderUi,
    cache: Option<EvaluationKey>,
    evaluation: Option<Evaluation>,
    evaluation_error: String,
    file_count: (usize, usize),
    artwork: Option<ImageInspector>,
    artwork_seen: Option<ArtworkKey>,
}

fn package_id(ctl: &Controller) -> Option<usize> {
    ctl.state.install.prepared.as_ref().map(|prepared| Arc::as_ptr(&prepared.package) as usize)
}

/// `_next_button`: stays on the line only when the next command still fits.
fn next_button(ui: &Ui, label: &str) {
    let style = ui.clone_style();
    let right = ui.window_pos()[0] + ui.window_size()[0] - style.window_padding()[0] - style.scrollbar_size();
    let needed = ui.calc_text_size(label)[0] + style.frame_padding()[0] * 2.0 + style.item_spacing()[0];
    if ui.item_rect_max()[0] + needed <= right {
        ui.same_line();
    }
}

fn toggled(group: &GroupView, option: &str, selected: bool) -> BTreeSet<String> {
    let mut chosen: BTreeSet<String> =
        group.options.iter().filter(|value| value.selected).map(|value| value.id.clone()).collect();
    if selected {
        if EXCLUSIVE.contains(&group.kind.as_str()) {
            chosen = group.options.iter().filter(|value| value.kind == "Required").map(|value| value.id.clone()).collect();
        }
        chosen.insert(option.into());
    } else {
        chosen.remove(option);
    }
    chosen
}

impl InstallUi {
    pub fn prepare(&mut self, ctl: &mut Controller, nav: &mut Nav, request: Prepare) {
        let overlay = request.overlay_id.unwrap_or_else(|| {
            if request.replace_id.is_empty() && request.download_review.is_none() { self.overlay.clone() } else { String::new() }
        });
        let prepared = ctl.prepare_install(&request.path, &request.replace_id, self.manual, request.download_review, &overlay);
        report(ctl, prepared);
        let row = ctl.state.rows_by_id.get(&request.replace_id).map(|&index| &ctl.state.rows[index]);
        self.install_name = match row {
            Some(row) => row.name.clone(),
            None => mod_manager::download_files::suggested_mod_name(&request.path),
        };
        self.replacement_ack = false;
        self.content_root.clear();
        self.detected_for = None;
        self.step = 0;
        self.cache = None;
        show(nav, Dialog::Install);
    }

    fn prepare_path(&mut self, ctl: &mut Controller, nav: &mut Nav, path: &Path, replace_id: &str) {
        let request = Prepare { path: path.into(), replace_id: replace_id.into(), ..Default::default() };
        self.prepare(ctl, nav, request);
    }

    /// `_invalidate_install`: choices or inputs changed, so the reviewed plan is stale.
    pub fn invalidate(&mut self, ctl: &mut Controller) {
        self.cache = None;
        let install = &mut ctl.state.install;
        install.install_plan = None;
        install.install_base_pairs.clear();
        install.install_mapping.clear();
    }

    pub fn pre_frame(&mut self, textures: &mut dyn TextureRegistry, ctl: &Controller) {
        self.header.pre_frame(textures, ctl);
        self.sources.pre_frame(textures);
        let install = &ctl.state.install;
        // shortcut: the buffer address stands in for Python's object identity; a freed buffer
        // reused by a same-sized image from the same source would not re-upload.
        let key = install.installer_image.as_ref().map(|image| {
            (install.installer_image_source.clone(), image.as_raw().as_ptr() as usize, image.width(), image.height())
        });
        if key == self.artwork_seen {
            return;
        }
        self.artwork_seen = key;
        if let Some(old) = self.artwork.take() {
            old.release(textures);
        }
        if let Some(image) = &install.installer_image {
            self.artwork = ImageInspector::new(textures, image.width(), image.height(), image.as_raw().clone()).ok();
        }
    }

    fn evaluate(&mut self, ctl: &Controller) {
        let install = &ctl.state.install;
        let Some(prepared) = &install.prepared else { return };
        let Some(fomod) = &prepared.fomod else { return };
        let environment = &prepared.environment;
        let key = (
            Arc::as_ptr(&prepared.package) as usize,
            fomod.compatibility.clone(),
            install.choices.clone(),
            environment.game_version.clone(),
            environment.fomm_version.clone(),
            environment.files.revision(),
            environment.extender_versions.clone(),
        );
        if self.cache.as_ref() == Some(&key) {
            return;
        }
        self.cache = Some(key);
        match fomod.evaluate(&install.choices, environment, &Op::none()) {
            Ok(evaluation) => {
                self.evaluation = Some(evaluation);
                self.evaluation_error.clear();
            }
            Err(error) => {
                self.evaluation = None;
                self.evaluation_error = error.to_string();
            }
        }
    }

    /// `package.files` is a cloned map, so the count is cached per package.
    fn source_files(&mut self, ctl: &Controller) -> usize {
        let Some(prepared) = &ctl.state.install.prepared else { return 0 };
        let id = Arc::as_ptr(&prepared.package) as usize;
        if self.file_count.0 != id {
            self.file_count = (id, prepared.package.index().files().len());
        }
        self.file_count.1
    }

    pub fn draw(&mut self, ui: &Ui, cx: &mut Ctx<'_>) {
        let Some(prepared) = &cx.ctl.state.install.prepared else {
            self.draw_open(ui, cx);
            return;
        };
        let fomod = prepared.fomod.is_some();
        let replacing = prepared.replacement_review.is_some();
        let identity = package_id(cx.ctl);
        let footer = ui.frame_height_with_spacing() * if fomod { 4.0 } else { 3.0 };
        ui.child_window("installer_details").size([0.0, -footer]).build(ui, || self.draw_details(ui, cx));
        if package_id(cx.ctl) != identity {
            return;
        }
        let _disabled = ui.begin_disabled_with_cond(cx.busy());
        if fomod && let Some(evaluation) = &self.evaluation {
            let (steps, can_advance) = (evaluation.steps.len(), evaluation.can_advance(self.step));
            let groups: Vec<String> =
                evaluation.steps.get(self.step).map(|step| step.groups.iter().map(|group| group.id.clone()).collect()).unwrap_or_default();
            if button(ui, "Back##mm_install", false, self.step > 0) {
                self.step -= 1;
            }
            ui.same_line();
            if button(ui, "Next##mm_install", false, can_advance) {
                self.step += 1;
            }
            next_button(ui, "Reset current step choices");
            if button(ui, "Reset current step choices##mm_install", false, self.step < steps) {
                for group in groups {
                    cx.ctl.state.install.choices.remove(&group);
                }
                self.invalidate(cx.ctl);
            }
        }
        if button(ui, "Review destination files##mm_install", true, true) {
            let root = self.content_root.clone();
            cx.act(|ctl| Ok(ctl.review_install(&root)?));
        }
        ui.same_line();
        if button(ui, "Close installer##mm_install", false, true) {
            cx.act(|ctl| Ok(ctl.discard_install()?));
        }
        let install = &cx.ctl.state.install;
        if install.install_plan.is_some() {
            let label = match (replacing, install.install_mode == "merge") {
                (false, _) => "Install into library##mm_install",
                (true, true) => "Merge with backup##mm_install",
                (true, false) => "Reinstall with backup##mm_install",
            };
            let pairs = install.install_pairs.len();
            let enabled = !self.install_name.is_empty() && !cx.ctl.state.profile_id.is_empty() && (!replacing || self.replacement_ack);
            if button(ui, label, true, enabled) {
                let (name, root) = (self.install_name.clone(), self.content_root.clone());
                cx.act(|ctl| Ok(ctl.install(&name, &root)?));
            }
            ui.same_line();
            ui.text_disabled(format!("{} reviewed files", thousands(pairs as u64)));
        }
    }

    fn draw_open(&mut self, ui: &Ui, cx: &mut Ctx<'_>) {
        heading(ui, "Install a mod", 22.0);
        ui.text_wrapped("Open a ZIP, 7z, RAR archive or unpacked mod folder. FOMOD options are shown when available. Choose the content root for a plain package. 7z/RAR require an installed 7-Zip or NanaZip tool.");
        let busy = cx.busy();
        {
            let _disabled = ui.begin_disabled_with_cond(busy || cx.ctl.runtime_active());
            let mut candidates = vec![(String::new(), "New owned mod".to_owned())];
            candidates.extend(
                cx.ctl.state.rows.iter()
                    .filter(|row| (row.kind == "external" || row.kind == "reference") && !row.source.is_empty())
                    .map(|row| (row.id.clone(), format!("Additive update: {}", row.name))),
            );
            let mut index = candidates.iter().position(|(id, _)| *id == self.overlay).unwrap_or(0);
            let labels: Vec<&str> = candidates.iter().map(|(_, label)| label.as_str()).collect();
            fill_width(ui, "Installation destination##mm_install");
            if ui.combo_simple_string("Installation destination##mm_install", &mut index, &labels) {
                self.overlay = candidates[index].0.clone();
            }
            ui.checkbox("Manual layout (skip FOMOD rules)##mm_install", &mut self.manual);
            record(ui, "Manual layout (skip FOMOD rules)##mm_install");
            ui.set_item_tooltip("Explicitly choose payload roots/variants and destinations. No FOMOD rules or installer scripts run; installer metadata is excluded.");
        }
        let ready = !cx.ctl.state.profile_id.is_empty() && !busy;
        if button(ui, "Open archive##mm_install", true, ready)
            && let Some(path) = pick_file("Open mod archive", &[("Mod archives", "*.zip *.7z *.rar *.fomod")], "")
        {
            self.prepare_path(cx.ctl, cx.nav, &path, "");
        }
        ui.same_line();
        if button(ui, "Open folder##mm_install", false, ready)
            && let Some(path) = pick_folder("Choose unpacked mod package", "")
        {
            self.prepare_path(cx.ctl, cx.nav, &path, "");
        }
    }

    fn draw_details(&mut self, ui: &Ui, cx: &mut Ctx<'_>) {
        let files = self.source_files(cx.ctl);
        let Some(prepared) = &cx.ctl.state.install.prepared else { return };
        let path = prepared.package.path.clone();
        let replace_id = prepared.replacement_review.as_ref().map_or_else(String::new, |review| review.mod_id.clone());
        let fomod = prepared.fomod.is_some();
        let manual = prepared.manual;
        if fomod {
            self.header.draw(ui, prepared);
        } else {
            heading(ui, "Plain package", 22.0);
        }
        ui.text_disabled(format!("{} source files | {}", thousands(files as u64), path.display()));
        let busy = cx.busy();
        if button(ui, "Reopen package and dependencies##mm_install", false, !busy) {
            self.prepare_path(cx.ctl, cx.nav, &path, &replace_id);
            return;
        }
        if manual {
            ui.text_wrapped("Manual layout: FOMOD rules were skipped. Select the correct Data root and variants, then review every destination. Installer scripts and metadata are excluded.");
        } else if fomod && button(ui, "Reopen in manual layout##mm_install", false, !busy) {
            self.manual = true;
            self.prepare_path(cx.ctl, cx.nav, &path, &replace_id);
            return;
        }
        let Some(prepared) = &cx.ctl.state.install.prepared else { return };
        if let Some(metadata) = prepared.metadata.as_ref().and_then(|value| value.as_object())
            && disclosure(ui, "Package information##mm_install", TreeNodeFlags::NONE)
        {
            for (field, value) in metadata {
                let text = value.as_str().map_or_else(|| value.to_string(), str::to_owned);
                if field == "_error" {
                    status_indicator(ui, &format!("Optional info.xml: {text}"), "warning");
                } else {
                    ui.text_wrapped(format!("{field}: {text}"));
                }
            }
            ui.text_disabled("Author-supplied metadata; Nexus identity is unverified.");
        }
        let _disabled = ui.begin_disabled_with_cond(busy);
        ui.text("Installed name");
        {
            let _locked = ui.begin_disabled_with_cond(prepared.replacement_review.is_some());
            ui.set_next_item_width(-1.0);
            ui.input_text("##installed_name", &mut self.install_name).build();
            record(ui, "##installed_name");
        }
        if let Some(overlay) = &prepared.overlay_review {
            ui.text_wrapped(format!("Additive update above {}. Incoming reviewed files are stored in a new owned mod; unmatched referenced files remain. No original payload is copied. This patch follows its reference's enabled state in this profile and target. You can adjust its priority afterward; other higher-priority mods can still win. File removals and full replacement are unavailable.", overlay.name));
        }
        if let Some(review) = prepared.replacement_review.clone() {
            section(ui, "replacement_review", "Reinstall owned mod", || {
                show_owned_review(ui, &review);
                ui.text_wrapped("The current folder will be retained in recovery history. Every profile keeps its enabled state, group, and priority; all those profiles use the replacement content.");
                let install = &mut cx.ctl.state.install;
                let mut mode = usize::from(install.install_mode == "merge");
                if ui.combo_simple_string("Content behavior##mm_install", &mut mode, &["Replace current files", "Merge; keep unmatched current files"]) {
                    install.install_mode = if mode == 1 { "merge" } else { "replace" }.into();
                    install.install_plan = None;
                }
                ui.text_wrapped("Incoming files win path collisions. Merge retains unmatched existing files, including hidden content; Replace uses only the reviewed incoming plan.");
                ui.checkbox("Replace owned content in all affected profiles; keep backup##mm_install", &mut self.replacement_ack);
                record(ui, "Replace owned content in all affected profiles; keep backup##mm_install");
            });
        }
        if fomod {
            self.draw_fomod(ui, cx);
        } else {
            self.draw_content_root(ui, cx.ctl);
        }
        ui.spacing();
        let install = &mut cx.ctl.state.install;
        let Some(prepared) = &install.prepared else { return };
        let module_image = prepared.fomod.as_ref().map(|fomod| fomod.image.clone()).filter(|image| !image.is_empty());
        if prepared.replacement_review.is_none() {
            ui.checkbox("Enable mod after install##mm_install", &mut install.enable_on_install);
            record(ui, "Enable mod after install##mm_install");
        }
        if let Some(image) = module_image
            && button(ui, "Preview module artwork##mm_install", false, true)
        {
            cx.act(|ctl| Ok(ctl.preview_installer_image(&image)?));
        }
        self.draw_artwork(ui, cx.ctl);
        self.mapping.draw(ui, cx.ctl);
        self.sources.draw(ui, cx);
        self.draw_plan(ui, cx.ctl);
    }

    /// Auto-detects the data root once per package, then lets the user pick a folder or type one.
    fn draw_content_root(&mut self, ui: &Ui, ctl: &mut Controller) {
        let Some(id) = package_id(ctl) else { return };
        if self.detected_for != Some(id) {
            self.detected_for = Some(id);
            self.entries = ctl.state.install.prepared.as_ref().map(|prepared| prepared.package.files().into_values().collect()).unwrap_or_default();
            let mut folders = BTreeSet::new();
            for entry in &self.entries {
                for (index, _) in entry.match_indices('/') {
                    folders.insert(entry[..index].to_owned());
                }
            }
            self.folders = folders.into_iter().collect();
            self.content_root = mod_manager::data_root::detect_data_root(&self.entries).unwrap_or_default();
            self.invalidate(ctl);
        }
        let valid = mod_manager::data_root::looks_valid(&self.entries, &self.content_root);
        if valid {
            ui.text_colored(semantic_color(ui, "success"), "Looks valid");
        } else {
            ui.text_colored(semantic_color(ui, "warning"), "No game data on top level");
        }
        ui.text_disabled("Click a folder (or right-click, Set as data directory) to use it as the content root.");
        let mut chosen = None;
        let tree_height = ((self.folders.len() + 1) as f32 * ui.frame_height_with_spacing() + scaled(ui, 8.0)).min(scaled(ui, 160.0));
        ui.child_window("install_root_tree").size([0.0, tree_height]).child_flags(ChildFlags::BORDERS).build(ui, || {
            let mut row = |ui: &Ui, label: String, path: &str, depth: usize| {
                let label = format!("{}{label}##root_{path}", "    ".repeat(depth));
                if ui.selectable_config(&label).selected(self.content_root == path).build() {
                    chosen = Some(path.to_owned());
                }
                if let Some(_popup) = ui.begin_popup_context_item_with_label(Some(&format!("root_menu_{path}")))
                    && ui.menu_item("Set as data directory")
                {
                    chosen = Some(path.to_owned());
                }
            };
            row(ui, "(archive root)".into(), "", 0);
            let mut clipper = ListClipper::new(self.folders.len()).begin(ui);
            while clipper.step() {
                for index in clipper.display_range() {
                    let path = &self.folders[index];
                    let name = path.rsplit('/').next().unwrap_or(path);
                    row(ui, name.to_owned(), path, path.matches('/').count() + 1);
                }
            }
        });
        if let Some(root) = chosen {
            self.content_root = root;
            self.invalidate(ctl);
        }
        fill_width(ui, "Content root##mm_install");
        if ui.input_text("Content root##mm_install", &mut self.content_root).hint("Empty for archive root, or Data / wrapper/Data").build() {
            self.invalidate(ctl);
        }
    }

    fn draw_fomod(&mut self, ui: &Ui, cx: &mut Ctx<'_>) {
        let Some(fomod) = cx.ctl.state.install.prepared.as_ref().and_then(|prepared| prepared.fomod.as_ref()) else { return };
        let mut policy = usize::from(fomod.compatibility != "mo2");
        fill_width(ui, "Installer compatibility##mm_install");
        let changed = ui.combo_simple_string("Installer compatibility##mm_install", &mut policy, &["MO2 (defined compatibility)", "Schema-oriented"]);
        ui.set_item_tooltip("MO2: earlier-step flags, first checked duplicate flag, trimmed flag text, forced SelectAll and legacy encoding. Schema-oriented: same-page fixed-point flags, last duplicate flag, unavailable-choice rejection and strict Unicode. Changing policy resets choices and destination edits.");
        ui.text_disabled(format!("XML decoding: {}", fomod.encoding));
        for notice in &fomod.notices {
            ui.text_wrapped(notice);
        }
        if changed {
            cx.act(|ctl| Ok(ctl.change_fomod_policy(if policy == 0 { "mo2" } else { "schema" })?));
        }
        if disclosure(ui, "Dependency environment##mm_install", TreeNodeFlags::NONE) && Self::draw_environment(ui, cx.ctl) {
            self.invalidate(cx.ctl);
        }
        self.evaluate(cx.ctl);
        if !self.evaluation_error.is_empty() {
            status_indicator(ui, &self.evaluation_error, "error");
        }
        // Taken so the wizard can edit choices while reading it; restored unless an edit
        // invalidated it this frame.
        let evaluation = self.evaluation.take();
        if self.repair.draw(ui, cx, evaluation.as_ref()) {
            self.invalidate(cx.ctl);
        }
        if let Some(evaluation) = &evaluation {
            self.draw_step(ui, cx, evaluation);
        }
        if self.cache.is_some() {
            self.evaluation = evaluation;
        }
    }

    /// Dependency inputs; true when one changed.
    fn draw_environment(ui: &Ui, ctl: &mut Controller) -> bool {
        let Some(prepared) = &mut ctl.state.install.prepared else { return false };
        let Some(fomod) = &prepared.fomod else { return false };
        ui.text_wrapped("Known states use loose providers, plugin activation and the bounded FO4 archive load-plan policy. Requested game/matching F4SE versions use read-only metadata when available. Unknown states/versions need explicit input; this does not establish in-game archive attachment or a successful extender launch.");
        if let Some(context) = &prepared.context {
            for issue in context.archives.issues.iter().chain(&context.versions.issues) {
                ui.text_wrapped(issue);
            }
        }
        let environment = &mut prepared.environment;
        let mut changed = ui.input_text("Game version##mm_install", &mut environment.game_version).build();
        changed |= ui.input_text("FOMM compatibility version##mm_install", &mut environment.fomm_version).build();
        let used = fomod.version_dependencies();
        for (node, identifier) in EXTENDERS {
            if !used.contains(node) {
                continue;
            }
            let mut value = environment.extender_versions.get(identifier).cloned().unwrap_or_default();
            if ui.input_text(format!("{} version##mm_install", identifier.to_uppercase()), &mut value).build() {
                environment.extender_versions.insert(identifier.into(), value);
                changed = true;
            }
        }
        let mut dependencies = BTreeMap::new();
        for name in fomod.file_dependencies() {
            if let Ok(key) = FileStates::key(name) {
                dependencies.entry(key).or_insert_with(|| name.to_owned());
            }
        }
        for (key, name) in dependencies {
            let current = environment.files.get(&key).unwrap_or("Unknown");
            let mut index = FILE_STATES.iter().position(|state| *state == current).unwrap_or(0);
            ui.text(&name);
            ui.set_next_item_width(-1.0);
            let _id = ui.push_id(key.as_str());
            if ui.combo_simple_string("##file_state", &mut index, &FILE_STATES) {
                let result = if index == 0 { environment.files.pop(&key).map(drop) } else { environment.files.set(&key, FILE_STATES[index]) };
                changed |= result.is_ok();
            }
        }
        changed
    }

    fn draw_step(&mut self, ui: &Ui, cx: &mut Ctx<'_>, evaluation: &Evaluation) {
        self.step = self.step.min(evaluation.steps.len());
        if let Some(step) = evaluation.steps.get(self.step) {
            status_indicator(ui, &format!("Step {} of {}", self.step + 1, evaluation.steps.len()), "accent");
            heading(ui, &step.name, 17.0);
            for group in &step.groups {
                section(ui, &group.id, &group.name, || {
                    ui.text_disabled(&group.kind);
                    let required_choice = EXCLUSIVE.contains(&group.kind.as_str()) && group.options.iter().any(|value| value.kind == "Required");
                    for option in &group.options {
                        let _id = ui.push_id(option.id.as_str());
                        let mut selected = option.selected;
                        let locked = matches!(option.kind.as_str(), "Required" | "NotUsable") || group.kind == "SelectAll" || required_choice;
                        let changed = {
                            let _disabled = ui.begin_disabled_with_cond(locked);
                            let label = format!("{}###choose_option", option.name);
                            let changed = ui.checkbox(&label, &mut selected);
                            record(ui, &label);
                            changed
                        };
                        if !option.description.is_empty() {
                            ui.text_wrapped(&option.description);
                        }
                        if !option.image.is_empty() && button(ui, "Preview option artwork##mm_install", false, true) {
                            cx.act(|ctl| Ok(ctl.preview_installer_image(&option.image)?));
                        }
                        if matches!(option.kind.as_str(), "Required" | "NotUsable" | "CouldBeUsable") {
                            status_indicator(ui, &option.kind, "muted");
                        }
                        if changed {
                            cx.ctl.state.install.choices.insert(group.id.clone(), toggled(group, &option.id, selected));
                            self.invalidate(cx.ctl);
                        }
                    }
                });
            }
        } else {
            heading(ui, "Review your installation", 17.0);
        }
        for error in &evaluation.errors {
            status_indicator(ui, error, "error");
        }
    }

    fn draw_artwork(&mut self, ui: &Ui, ctl: &mut Controller) {
        let install = &mut ctl.state.install;
        let (Some(image), Some(artwork)) = (&install.installer_image, &mut self.artwork) else { return };
        let (width, height) = (image.width() as f32, image.height() as f32);
        let maximum = scaled(ui, 220.0).min(ui.content_region_avail()[0]);
        let ratio = (maximum / width).min(scaled(ui, 180.0) / height).min(1.0);
        artwork.draw(ui, "##installer_artwork", [(width * ratio).max(1.0), (height * ratio).max(1.0)]);
        ui.set_item_tooltip(format!("{}\nFirst frame; bounded preview.", install.installer_image_source));
        if button(ui, "Close artwork preview##mm_install", false, true) {
            install.installer_image = None;
            install.installer_image_source.clear();
        }
    }

    fn draw_plan(&self, ui: &Ui, ctl: &Controller) {
        let install = &ctl.state.install;
        if install.install_plan.is_none() {
            return;
        }
        let pairs = &install.install_pairs;
        ui.text_disabled(format!("{} reviewed files will be staged into the owned mod folder.", thousands(pairs.len() as u64)));
        ui.child_window("install_file_plan").size([0.0, scaled(ui, 220.0)]).child_flags(ChildFlags::BORDERS).build(ui, || {
            let mut clipper = ListClipper::new(pairs.len()).begin(ui);
            while clipper.step() {
                for index in clipper.display_range() {
                    let (target, source) = &pairs[index];
                    ui.text(format!("{target}  <-  {source}"));
                }
            }
        });
    }
}

pub fn draw_stage(ui: &Ui, cx: &mut Ctx<'_>) {
    heading(ui, "Stage this profile", 22.0);
    ui.text_wrapped("Review enabled mods and create a combined copy inside your library's exports folder. Each export uses a new folder. The separate reviewed launcher uses this project's native virtual filespace.");
    let busy = cx.busy();
    if button(ui, "Preview files and conflicts##mm_stage", true, !cx.ctl.state.profile_id.is_empty() && !busy) {
        cx.act(|ctl| Ok(ctl.preview_export()?));
    }
    let Some(plan) = cx.ctl.state.reviews.export_preview.as_ref() else { return };
    let summary = format!("{} winning files | {} conflicts", thousands(plan.files.len() as u64), thousands(plan.conflicts.len() as u64));
    let title = plan.profile_name.clone();
    ui.spacing();
    section(ui, "stage_summary", &title, || {
        ui.text(&summary);
        if button(ui, "Create staged export##mm_stage", true, !busy) {
            cx.act(|ctl| Ok(ctl.export()?));
        }
    });
    let conflicts = &cx.ctl.state.indexes.conflict_pairs;
    ui.child_window("conflict_files").size([0.0, 0.0]).child_flags(ChildFlags::BORDERS).build(ui, || {
        let mut clipper = ListClipper::new(conflicts.len()).begin(ui);
        while clipper.step() {
            for index in clipper.display_range() {
                let (path, names) = &conflicts[index];
                ui.text(format!("{path} | Winner: {}", names.last().map_or("", String::as_str)));
                ui.set_item_tooltip(names.join(" < "));
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nav::NavRequest;
    use crate::nexus::test_support::Fixture;
    use mod_manager::fomod::OptionView;

    fn plain_package(fixture: &Fixture) -> std::path::PathBuf {
        let package = fixture.dir.path().join("Plain Package");
        std::fs::create_dir_all(package.join("Data/Textures")).unwrap();
        std::fs::write(package.join("Data/Plain.esp"), b"TES4").unwrap();
        std::fs::write(package.join("Data/Textures/a.dds"), b"DDS ").unwrap();
        package
    }

    #[test]
    fn prepare_review_and_install_a_plain_folder() {
        let mut fixture = Fixture::new();
        let package = plain_package(&fixture);
        let mut install = InstallUi { replacement_ack: true, step: 3, content_root: "x".into(), ..Default::default() };
        install.prepare_path(&mut fixture.ctl, &mut fixture.nav, &package, "");
        fixture.settle();
        assert_eq!(fixture.nav.request, Some(NavRequest::Dialog(Dialog::Install)));
        assert!(fixture.ctl.state.install.prepared.is_some(), "{}", fixture.ctl.state.error);
        assert_eq!((install.install_name.as_str(), install.replacement_ack, install.step), ("Plain Package", false, 0));
        assert!(install.content_root.is_empty());
        assert_eq!(install.source_files(&fixture.ctl), 2);
        fixture.ctl.review_install("Data").unwrap();
        fixture.settle();
        assert!(fixture.ctl.state.install.install_plan.is_some(), "{}", fixture.ctl.state.error);
        assert_eq!(fixture.ctl.state.install.install_pairs.len(), 2);
        install.invalidate(&mut fixture.ctl);
        assert!(fixture.ctl.state.install.install_plan.is_none());
        fixture.ctl.review_install("Data").unwrap();
        fixture.settle();
        fixture.ctl.install(&install.install_name, "Data").unwrap();
        fixture.settle();
        assert!(fixture.ctl.state.error.is_empty(), "{}", fixture.ctl.state.error);
        assert!(fixture.ctl.state.rows.iter().any(|row| row.name == "Plain Package"));
    }

    #[test]
    fn toggling_an_exclusive_option_keeps_only_required_choices() {
        let option = |id: &str, kind: &str, selected: bool| OptionView {
            id: id.into(),
            name: id.into(),
            description: String::new(),
            kind: kind.into(),
            selected,
            image: String::new(),
        };
        let mut group = GroupView {
            id: "g".into(),
            name: "G".into(),
            kind: "SelectExactlyOne".into(),
            options: vec![option("a", "Optional", true), option("b", "Optional", false), option("r", "Required", true)],
        };
        assert_eq!(toggled(&group, "b", true).into_iter().collect::<Vec<_>>(), ["b", "r"]);
        group.kind = "SelectAny".into();
        assert_eq!(toggled(&group, "b", true).into_iter().collect::<Vec<_>>(), ["a", "b", "r"]);
        assert_eq!(toggled(&group, "a", false).into_iter().collect::<Vec<_>>(), ["r"]);
    }
}
