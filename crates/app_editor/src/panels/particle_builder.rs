//! Particle Effect Builder modal: edits a friendly draft with a
//! live preview runtime swapped into the active session, then writes it into the NIF on Apply.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};

use dear_app::imgui::{StyleColor, Ui, WindowFlags};
use nif_core::operations::actions::{NifAction, SnapshotAction};
use serde_json::{Map, Value};
use ui_kit::widgets::{scaled, semantic_color};

use super::toolbar_tbr::fmt;
use super::{EditorAction, PanelCtx};
use crate::particles::authoring::{AuthoringResult, DraftValidationIssue, apply_draft_to_nif, draft_from_particle_model, validate_draft};
use crate::particles::builder_model::{BlendPreset, EmissionShape, ModifierKind, ParticleEffectDraft, ParticleSystemDraft};
use crate::particles::catalog::{PRESET_KEYS, blend_preset_entry, build_preset, emission_shape_entry, modifier_draft, modifier_entry};
use crate::particles::model::ParticleSystemModel;
use crate::particles::preview::build_preview_runtime_for_draft;
use crate::particles::runtime::{PARTICLE_PREVIEW_SEQUENCE, ParticlePreviewOverrides, ParticleRuntime};
use crate::session::EditorRegistry;

pub const POPUP_TITLE: &str = "Particle Effect Builder";

/// Runtimes are owned by the session, so the preview is recognised by its seed (comparing
/// object identity); the base keeps preview seeds apart from the app's rebuild seeds.
const PREVIEW_SEED_BASE: u64 = 0x5EED_B11D_0000_0000;
static NEXT_PREVIEW_SEED: AtomicU64 = AtomicU64::new(PREVIEW_SEED_BASE);

struct PreviewInstall {
    nif_id: String,
    original: Option<ParticleRuntime>,
    seed: u64,
}

pub struct ParticleBuilderPopup {
    pub is_open: bool,
    pending_open: bool,
    pub draft: ParticleEffectDraft,
    pub attach_to_block_id: Option<usize>,
    preview: Option<PreviewInstall>,
    selected_preset_index: usize,
    selected_modifier_index: usize,
    selected_modifier_kind_index: usize,
    raw_overrides_text: String,
    pub log_message: String,
    pub log_is_error: bool,
}

impl Default for ParticleBuilderPopup {
    fn default() -> Self {
        Self {
            is_open: false,
            pending_open: false,
            draft: default_draft(),
            attach_to_block_id: Some(0),
            preview: None,
            selected_preset_index: 0,
            selected_modifier_index: 0,
            selected_modifier_kind_index: 0,
            raw_overrides_text: "{}".into(),
            log_message: String::new(),
            log_is_error: false,
        }
    }
}

fn default_draft() -> ParticleEffectDraft {
    let system = build_preset("smoke_puff").expect("smoke_puff preset");
    ParticleEffectDraft::new(system.display_name.clone(), vec![system], None).expect("one system")
}

fn is_preview(runtime: Option<&ParticleRuntime>, seed: u64) -> bool {
    runtime.is_some_and(|r| r.seed == seed)
}

impl ParticleBuilderPopup {
    fn active_index(&self) -> usize {
        self.draft.active_system_index.unwrap_or(0)
    }

    pub fn active_system(&self) -> &ParticleSystemDraft {
        &self.draft.systems[self.active_index()]
    }

    /// The preview runtime currently installed in its session, if it is still there.
    pub fn preview_runtime<'a>(&self, registry: &'a EditorRegistry) -> Option<&'a ParticleRuntime> {
        let p = self.preview.as_ref()?;
        let runtime = registry.get_session(&p.nif_id)?.extra.particle_runtime.as_ref();
        runtime.filter(|r| r.seed == p.seed)
    }

    pub fn open_new(&mut self, registry: &mut EditorRegistry, attach_to_block_id: Option<usize>) {
        self.open(registry, default_draft(), attach_to_block_id);
    }

    pub fn open_for_model(&mut self, registry: &mut EditorRegistry, model: &ParticleSystemModel, attach_to_block_id: Option<usize>) {
        self.open(registry, draft_from_particle_model(model), attach_to_block_id);
    }

    pub fn open(&mut self, registry: &mut EditorRegistry, draft: ParticleEffectDraft, attach_to_block_id: Option<usize>) {
        self.restore_preview_runtime(registry);
        self.draft = if draft.systems.is_empty() { ParticleEffectDraft { effect_name: draft.effect_name, ..default_draft() } } else { draft };
        self.attach_to_block_id = attach_to_block_id;
        self.log_message.clear();
        self.log_is_error = false;
        self.is_open = true;
        self.pending_open = true;
        self.sync_raw_overrides_text();
        self.install_preview_runtime(registry);
    }

    pub fn close(&mut self, registry: &mut EditorRegistry) {
        self.restore_preview_runtime(registry);
        self.is_open = false;
        self.pending_open = false;
    }

    pub fn add_preset_system(&mut self, registry: &mut EditorRegistry, preset_key: &str) {
        let Some(system) = build_preset(preset_key) else { return };
        self.draft.systems.push(system);
        self.draft.active_system_index = Some(self.draft.systems.len() - 1);
        self.sync_raw_overrides_text();
        self.install_preview_runtime(registry);
    }

    pub fn add_modifier(&mut self, registry: &mut EditorRegistry, kind: ModifierKind) {
        let index = self.active_index();
        let modifiers = &mut self.draft.systems[index].modifiers;
        modifiers.push(modifier_draft(kind));
        self.selected_modifier_index = modifiers.len() - 1;
        self.selected_modifier_kind_index = ModifierKind::ALL.iter().position(|k| *k == kind).unwrap_or(0);
        self.install_preview_runtime(registry);
    }

    pub fn raw_overrides_text(&self) -> &str {
        &self.raw_overrides_text
    }

    pub fn set_raw_overrides_from_json(&mut self, registry: &mut EditorRegistry, text: &str) -> bool {
        self.raw_overrides_text = if text.is_empty() { "{}".into() } else { text.into() };
        let text = self.raw_overrides_text.clone();
        self.apply_raw_overrides_text(registry, &text)
    }

    pub fn update_raw_overrides_text(&mut self, registry: &mut EditorRegistry, text: &str) -> bool {
        self.raw_overrides_text = text.into();
        self.apply_raw_overrides_text(registry, text)
    }

    fn apply_raw_overrides_text(&mut self, registry: &mut EditorRegistry, text: &str) -> bool {
        let value = match serde_json::from_str::<Value>(if text.is_empty() { "{}" } else { text }) {
            Ok(v) => v,
            Err(e) => {
                self.log_message = format!("Raw overrides JSON is invalid: {e}");
                self.log_is_error = true;
                return false;
            }
        };
        let Value::Object(map) = value else {
            self.log_message = "Raw overrides must be a JSON object.".into();
            self.log_is_error = true;
            return false;
        };
        let index = self.active_index();
        self.draft.systems[index].raw_overrides = map;
        self.log_message.clear();
        self.log_is_error = false;
        self.install_preview_runtime(registry);
        true
    }

    /// Restores the live runtime, writes the draft; on an issue the popup stays open and previewing.
    pub fn apply(&mut self, ctx: &mut PanelCtx) -> AuthoringResult {
        self.restore_preview_runtime(ctx.registry);
        let result = apply_draft_to_session(ctx, &self.draft, self.attach_to_block_id);
        if let Some(issue) = result.issues.first() {
            self.log_message = issue.message.clone();
            self.log_is_error = true;
            self.install_preview_runtime(ctx.registry);
            return result;
        }
        self.close(ctx.registry);
        result
    }

    fn install_preview_runtime(&mut self, registry: &mut EditorRegistry) {
        let Some(session) = registry.active_session_mut() else { return };
        let current = &mut session.extra.particle_runtime;
        match &mut self.preview {
            None => {
                self.preview = Some(PreviewInstall { nif_id: session.nif_id.clone(), original: current.take(), seed: 0 });
            }
            // The app rebuilt the runtime while the builder was open: that rebuild is the new original.
            Some(p) if p.nif_id == session.nif_id && !is_preview(current.as_ref(), p.seed) => p.original = current.take(),
            Some(_) => {}
        }
        let seed = NEXT_PREVIEW_SEED.fetch_add(1, Ordering::Relaxed);
        let mut runtime = build_preview_runtime_for_draft(&self.draft, seed);
        let overrides = ParticlePreviewOverrides { time_scale: Some(self.draft.preview_time_scale), ..Default::default() };
        let ids: Vec<usize> = runtime.models.iter().map(|m| m.system_block_id).collect();
        for id in ids {
            runtime.set_overrides(id, overrides);
        }
        if !self.draft.systems.is_empty() {
            runtime.play(PARTICLE_PREVIEW_SEQUENCE);
        }
        session.extra.particle_runtime = Some(runtime);
        if let Some(p) = &mut self.preview {
            p.seed = seed;
        }
    }

    fn restore_preview_runtime(&mut self, registry: &mut EditorRegistry) {
        let Some(p) = self.preview.take() else { return };
        if let Some(session) = registry.get_session_mut(&p.nif_id)
            && is_preview(session.extra.particle_runtime.as_ref(), p.seed)
        {
            session.extra.particle_runtime = p.original;
        }
    }

    fn sync_raw_overrides_text(&mut self) {
        self.raw_overrides_text = match self.draft.systems.get(self.active_index()) {
            Some(system) => serde_json::to_string_pretty(&sorted_keys(&Value::Object(system.raw_overrides.clone()))).unwrap_or_else(|_| "{}".into()),
            None => "{}".into(),
        };
    }

    pub fn draw(&mut self, ui: &Ui, ctx: &mut PanelCtx) {
        if self.pending_open {
            ui.open_popup(POPUP_TITLE);
            self.pending_open = false;
        }
        if !self.is_open {
            return;
        }
        // A closed close box makes BeginPopupModal return false, so it lands in the else branch.
        let mut visible = true;
        let Some(_popup) = ui.begin_modal_popup_config(POPUP_TITLE).opened(&mut visible).flags(WindowFlags::ALWAYS_AUTO_RESIZE).begin() else {
            self.close(ctx.registry);
            return;
        };
        self.draw_header(ui, ctx.registry);
        ui.separator();
        if let Some(_bar) = ui.tab_bar("##particle_builder_tabs") {
            if let Some(_tab) = ui.tab_item("Presets") {
                self.draw_presets_tab(ui, ctx.registry);
            }
            if let Some(_tab) = ui.tab_item("Stack") {
                self.draw_system_picker(ui, ctx.registry);
                ui.separator();
                self.draw_active_system_fields(ui, ctx.registry);
                ui.separator();
                self.draw_modifier_picker(ui, ctx.registry);
            }
            if let Some(_tab) = ui.tab_item("Advanced") {
                self.draw_advanced_tab(ui, ctx.registry);
            }
        }
        self.draw_log(ui);
        ui.separator();
        if ui.button_with_size("Apply", [scaled(ui, 120.0), 0.0]) && self.apply(ctx).issues.is_empty() {
            ui.close_current_popup();
        }
        ui.same_line();
        if ui.button_with_size("Close", [scaled(ui, 120.0), 0.0]) {
            self.close(ctx.registry);
            ui.close_current_popup();
        }
    }

    fn draw_header(&mut self, ui: &Ui, registry: &mut EditorRegistry) {
        ui.input_text("Name##particle_builder_effect", &mut self.draft.effect_name).build();
        let mut loop_preview = self.draft.loop_preview;
        if ui.checkbox("Loop Preview", &mut loop_preview) && loop_preview != self.draft.loop_preview {
            self.draft.loop_preview = loop_preview;
            self.install_preview_runtime(registry);
        }
        let mut scale = self.draft.preview_time_scale as f32;
        if ui.slider_config("Preview Time", 0.1, 4.0).display_format(fmt("%.2f")).build(&mut scale) {
            self.draft.preview_time_scale = scale as f64;
            self.install_preview_runtime(registry);
        }
    }

    fn draw_presets_tab(&mut self, ui: &Ui, registry: &mut EditorRegistry) {
        let labels = preset_labels();
        ui.combo_simple_string("Preset##particle_builder", &mut self.selected_preset_index, &labels);
        let key = PRESET_KEYS[self.selected_preset_index.min(PRESET_KEYS.len() - 1)];
        if ui.button_with_size("+ Add Preset", [scaled(ui, 140.0), 0.0]) {
            self.add_preset_system(registry, key);
        }
        ui.same_line();
        if ui.button_with_size("Replace Stack", [scaled(ui, 140.0), 0.0])
            && let Some(system) = build_preset(key)
        {
            self.draft.effect_name = system.display_name.clone();
            self.draft.systems = vec![system];
            self.draft.active_system_index = Some(0);
            self.sync_raw_overrides_text();
            self.install_preview_runtime(registry);
        }
    }

    fn draw_system_picker(&mut self, ui: &Ui, registry: &mut EditorRegistry) {
        ui.text("Systems");
        let mut picked = None;
        for (index, system) in self.draft.systems.iter().enumerate() {
            let label = format!("{} ({})##system_{index}", system.display_name, emission_shape_entry(system.emission_shape).friendly_name);
            if ui.selectable_config(label).selected(Some(index) == self.draft.active_system_index).build() {
                picked = Some(index);
            }
        }
        if let Some(index) = picked {
            self.draft.active_system_index = Some(index);
            self.sync_raw_overrides_text();
        }
        if ui.button_with_size("+ Add System", [scaled(ui, 140.0), 0.0]) {
            self.add_preset_system(registry, PRESET_KEYS[self.selected_preset_index.min(PRESET_KEYS.len() - 1)]);
        }
        if self.draft.systems.len() > 1 {
            ui.same_line();
            if ui.button_with_size("Remove System", [scaled(ui, 140.0), 0.0])
                && let Ok(draft) = self.draft.clone().remove_system(self.active_index())
            {
                self.draft = draft;
                self.sync_raw_overrides_text();
                self.install_preview_runtime(registry);
            }
        }
    }

    fn draw_active_system_fields(&mut self, ui: &Ui, registry: &mut EditorRegistry) {
        let index = self.active_index();
        let mut system = self.active_system().clone();

        ui.input_text("System Name##particle_builder", &mut system.display_name).build();

        let shapes = EmissionShape::ALL;
        let shape_labels: Vec<_> = shapes.iter().map(|s| emission_shape_entry(*s).friendly_name).collect();
        let mut shape_index = shapes.iter().position(|s| *s == system.emission_shape).unwrap_or(0);
        if ui.combo_simple_string("Emitter##particle_builder", &mut shape_index, &shape_labels) {
            system.emission_shape = shapes[shape_index];
        }

        let mut texture = system.texture_path.clone().unwrap_or_default();
        if ui.input_text("Texture##particle_builder", &mut texture).build() {
            system.texture_path = (!texture.is_empty()).then_some(texture);
        }

        let blends = BlendPreset::ALL;
        let blend_labels: Vec<_> = blends.iter().map(|b| blend_preset_entry(*b).friendly_name).collect();
        let mut blend_index = blends.iter().position(|b| *b == system.blend).unwrap_or(0);
        if ui.combo_simple_string("Blend##particle_builder", &mut blend_index, &blend_labels) {
            system.blend = blends[blend_index];
        }

        draw_numeric_system_fields(ui, &mut system);
        let mut color = system.color_rgba.map(|c| c as f32);
        if ui.color_edit4("Color##particle_builder", &mut color) {
            system.color_rgba = color.map(f64::from);
            system.alpha = system.color_rgba[3];
        }

        if system != *self.active_system() {
            self.draft.systems[index] = system;
            self.sync_raw_overrides_text();
            self.install_preview_runtime(registry);
        }
    }

    fn draw_modifier_picker(&mut self, ui: &Ui, registry: &mut EditorRegistry) {
        let index = self.active_index();
        let mut system = self.active_system().clone();
        ui.text("Modifiers");
        for (i, modifier) in system.modifiers.iter_mut().enumerate() {
            ui.checkbox(format!("##mod_enabled_{i}"), &mut modifier.enabled);
            ui.same_line();
            if ui.selectable_config(format!("{}##modifier_{i}", modifier.display_name)).selected(i == self.selected_modifier_index).build() {
                self.selected_modifier_index = i;
            }
        }
        let labels: Vec<_> = ModifierKind::ALL.iter().map(|k| modifier_entry(*k).friendly_name).collect();
        ui.combo_simple_string("Add##particle_builder_modifier", &mut self.selected_modifier_kind_index, &labels);
        if ui.button_with_size("+ Add Modifier", [scaled(ui, 140.0), 0.0]) {
            self.add_modifier(registry, ModifierKind::ALL[self.selected_modifier_kind_index.min(ModifierKind::ALL.len() - 1)]);
            return;
        }
        if !system.modifiers.is_empty() && ui.button_with_size("Remove Modifier", [scaled(ui, 140.0), 0.0]) {
            system.modifiers.remove(self.selected_modifier_index.min(system.modifiers.len() - 1));
            self.selected_modifier_index = self.selected_modifier_index.min(system.modifiers.len().saturating_sub(1));
        }
        if system != *self.active_system() {
            self.draft.systems[index] = system;
            self.install_preview_runtime(registry);
        }
    }

    fn draw_advanced_tab(&mut self, ui: &Ui, registry: &mut EditorRegistry) {
        ui.text("Raw Block Overrides");
        let mut text = self.raw_overrides_text.clone();
        if ui.input_text_multiline("##particle_builder_raw", &mut text, [scaled(ui, 520.0), scaled(ui, 180.0)]).build() {
            self.update_raw_overrides_text(registry, &text);
        }
        if ui.button_with_size("Update Raw Overrides", [scaled(ui, 170.0), 0.0]) {
            let text = self.raw_overrides_text.clone();
            self.set_raw_overrides_from_json(registry, &text);
        }
    }

    fn draw_log(&self, ui: &Ui) {
        if self.log_message.is_empty() {
            return;
        }
        let color = semantic_color(ui, if self.log_is_error { "error" } else { "success" });
        ui.separator();
        let _c = ui.push_style_color(StyleColor::Text, color);
        ui.text_wrapped(&self.log_message);
    }
}

fn draw_numeric_system_fields(ui: &Ui, system: &mut ParticleSystemDraft) {
    let slider = |label: &str, value: f64, min: f32, max: f32, fmt: &str| {
        let mut v = value as f32;
        let changed = ui.slider_config(label, min, max).display_format(super::toolbar_tbr::fmt(fmt)).build(&mut v);
        (changed, v as f64)
    };
    let (c_rate, rate) = slider("Rate##particle_builder", system.emission_rate, 0.0, 512.0, "%.1f");
    let (c_life, lifetime) = slider("Lifetime##particle_builder", system.lifetime, 0.01, 30.0, "%.2f");
    let (c_speed, speed) = slider("Speed##particle_builder", system.speed, 0.0, 20.0, "%.2f");
    let (c_spread, spread) = slider("Spread##particle_builder", system.spread_degrees, 0.0, 180.0, "%.1f");
    let (c_size, size) = slider("Size##particle_builder", system.particle_size, 0.01, 10.0, "%.2f");
    let mut rows = system.atlas_rows as i32;
    let c_rows = ui.input_int("Atlas Rows##particle_builder", &mut rows);
    let mut columns = system.atlas_columns as i32;
    let c_columns = ui.input_int("Atlas Columns##particle_builder", &mut columns);
    let max_index = (rows.max(1) * columns.max(1) - 1).max(0);
    let mut cell = (system.subtexture_index as i32).min(max_index);
    let c_cell = ui.slider_config("Atlas Cell##particle_builder", 0, max_index).build(&mut cell);
    if c_rate || c_life || c_speed || c_spread || c_size || c_rows || c_columns || c_cell {
        system.emission_rate = rate;
        system.lifetime = lifetime;
        system.speed = speed;
        system.spread_degrees = spread;
        system.particle_size = size;
        system.atlas_rows = rows.max(1) as u32;
        system.atlas_columns = columns.max(1) as u32;
        system.subtexture_index = cell.max(0) as u32;
    }
}

pub fn preset_labels() -> Vec<String> {
    PRESET_KEYS.iter().map(|k| build_preset(k).map_or_else(|| (*k).to_owned(), |s| s.display_name)).collect()
}

/// `json.dumps(sort_keys=True)`: the workspace's serde_json keeps insertion order.
fn sorted_keys(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let sorted: BTreeMap<&String, Value> = map.iter().map(|(k, v)| (k, sorted_keys(v))).collect();
            Value::Object(sorted.into_iter().map(|(k, v)| (k.clone(), v)).collect::<Map<_, _>>())
        }
        Value::Array(items) => Value::Array(items.iter().map(sorted_keys).collect()),
        other => other.clone(),
    }
}

fn session_issue(ctx: &mut PanelCtx, message: &str) -> AuthoringResult {
    ctx.actions.push(EditorAction::Status(message.into()));
    AuthoringResult { system_block_ids: Vec::new(), issues: vec![DraftValidationIssue::error(message, None)] }
}

/// Active NIF id, or the issue result when there is none or it is read-only.
pub(crate) fn editable_active_id(ctx: &mut PanelCtx, read_only_message: &str) -> Result<String, AuthoringResult> {
    let Some(session) = ctx.registry.active_session() else { return Err(session_issue(ctx, "No active NIF session.")) };
    if session.read_only {
        return Err(session_issue(ctx, read_only_message));
    }
    Ok(session.nif_id.clone())
}

/// Applies a draft to the session: one undoable snapshot, then a rebuild and
/// selection of the first new system.
pub fn apply_draft_to_session(ctx: &mut PanelCtx, draft: &ParticleEffectDraft, attach_to_block_id: Option<usize>) -> AuthoringResult {
    let nif_id = match editable_active_id(ctx, "Cannot apply particle effect to a read-only session.") {
        Ok(id) => id,
        Err(result) => return result,
    };
    let issues = validate_draft(draft);
    if let Some(first) = issues.first() {
        ctx.actions.push(EditorAction::Status(first.message.clone()));
        return AuthoringResult { system_block_ids: Vec::new(), issues };
    }
    let nif = ctx.nif_mut(&nif_id).expect("active session");
    let mut action = SnapshotAction::new(format!("Apply particle effect: {}", draft.effect_name));
    action.capture_before(nif);
    let result = apply_draft_to_nif(nif, draft, attach_to_block_id);
    if let Some(first) = result.issues.first() {
        action.undo(nif);
        ctx.actions.push(EditorAction::Status(first.message.clone()));
        return result;
    }
    action.capture_after(nif);
    ctx.push_action(&nif_id, Box::new(action));
    if let Some(&first) = result.system_block_ids.first() {
        ctx.actions.push(EditorAction::Select { nif_id, block_id: first as i64 });
    }
    ctx.actions.push(EditorAction::Status(format!("Applied particle effect: {}", draft.effect_name)));
    result
}

#[cfg(test)]
pub(crate) mod tests {
    use nif_core::model::{NifFile, NifValue};

    use super::super::test_support::Harness;
    use super::*;

    pub(crate) fn harness_with_runtime(seed: u64) -> Harness {
        let mut nif = NifFile::new("fo4");
        nif.blocks[0].set_field("Name", NifValue::String("Root".into()));
        let mut h = Harness::new(nif);
        h.registry.get_session_mut("main").unwrap().extra.particle_runtime = Some(ParticleRuntime::new(Vec::new(), seed));
        h
    }

    pub(crate) fn runtime_seed(h: &Harness) -> Option<u64> {
        h.registry.get_session("main").unwrap().extra.particle_runtime.as_ref().map(|r| r.seed)
    }

    #[test]
    fn stacks_presets_and_modifiers_with_friendly_names() {
        let mut h = harness_with_runtime(7);
        let mut popup = ParticleBuilderPopup::default();
        popup.open_new(&mut h.registry, Some(0));
        popup.add_preset_system(&mut h.registry, "spark_burst");
        popup.add_modifier(&mut h.registry, ModifierKind::Wind);
        let names: Vec<_> = popup.draft.systems.iter().map(|s| s.display_name.as_str()).collect();
        assert_eq!(names, ["Smoke Puff", "Spark Burst"]);
        assert_eq!(popup.active_system().display_name, "Spark Burst");
        assert_eq!(popup.active_system().modifiers.last().unwrap().display_name, "Wind");
    }

    #[test]
    fn raw_override_editor_updates_active_system() {
        let mut h = harness_with_runtime(7);
        let mut popup = ParticleBuilderPopup::default();
        popup.open_new(&mut h.registry, Some(0));
        assert!(popup.set_raw_overrides_from_json(&mut h.registry, r#"{"emitter": {"Speed Variation": 1.25}}"#));
        assert_eq!(popup.active_system().raw_overrides["emitter"]["Speed Variation"], 1.25);
        assert!(!popup.set_raw_overrides_from_json(&mut h.registry, "[1]"));
        assert_eq!(popup.log_message, "Raw overrides must be a JSON object.");
        assert!(!popup.update_raw_overrides_text(&mut h.registry, "{"));
        assert!(popup.log_is_error && popup.log_message.starts_with("Raw overrides JSON is invalid: "));
    }

    #[test]
    fn apply_restores_live_runtime_writes_and_closes() {
        let mut h = harness_with_runtime(7);
        let mut popup = ParticleBuilderPopup::default();
        popup.open_new(&mut h.registry, Some(0));
        let blocks_before = h.nif().blocks.len();
        let result = popup.apply(&mut h.ctx());
        assert!(result.issues.is_empty());
        assert_eq!(result.system_block_ids.len(), 1);
        assert!(!popup.is_open && popup.preview_runtime(&h.registry).is_none());
        assert_eq!(runtime_seed(&h), Some(7));
        assert!(h.nif().blocks.len() > blocks_before);
        assert!(h.undo.can_undo());
        assert!(h.actions.contains(&EditorAction::Select { nif_id: "main".into(), block_id: result.system_block_ids[0] as i64 }));
        assert!(h.actions.contains(&EditorAction::Status("Applied particle effect: Smoke Puff".into())));
    }

    #[test]
    fn apply_issue_keeps_popup_open_and_previewing() {
        let mut h = harness_with_runtime(7);
        h.registry.get_session_mut("main").unwrap().read_only = true;
        let mut popup = ParticleBuilderPopup::default();
        popup.open_new(&mut h.registry, Some(0));
        let result = popup.apply(&mut h.ctx());
        assert_eq!(result.issues[0].message, "Cannot apply particle effect to a read-only session.");
        assert!(popup.is_open && popup.preview_runtime(&h.registry).is_some());
        assert_eq!(popup.log_message, "Cannot apply particle effect to a read-only session.");
    }

    #[test]
    fn close_does_not_overwrite_runtime_rebuilt_while_open() {
        let mut h = harness_with_runtime(7);
        let mut popup = ParticleBuilderPopup::default();
        popup.open_new(&mut h.registry, Some(0));
        h.registry.get_session_mut("main").unwrap().extra.particle_runtime = Some(ParticleRuntime::new(Vec::new(), 99));
        popup.close(&mut h.registry);
        assert_eq!(runtime_seed(&h), Some(99));
    }
}
