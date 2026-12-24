use dear_app::imgui::Ui;
use nif_core::model::NifFile;
use ui_kit::widgets::{scaled, semantic_color};

use super::particle_builder::{ParticleBuilderPopup, editable_active_id};
use super::properties::PropertiesPanel;
use super::{EditorAction, PanelCtx};
use crate::particles::authoring::{AuthoringResult, DraftValidationIssue, add_modifier_to_particle_system, remove_modifier_from_particle_system, undoable};
use crate::particles::builder_model::ModifierKind;
use crate::particles::catalog::modifier_entry;
use crate::particles::model::{ParticleSupportLevel, ParticleSystemModel, owner_system_for_block};

pub const WINDOW_NAME: &str = "Particle Systems";
const READ_ONLY_EDIT: &str = "Cannot edit particle effect in a read-only session.";

pub struct ParticleSystemsPanel {
    pub selected_system_block_id: Option<usize>,
    pub show_static_overlays: bool,
    pub show_runtime_particles: bool,
    pub builder_popup: ParticleBuilderPopup,
    pub selected_modifier_block_id: Option<usize>,
    selected_modifier_kind_index: usize,
}

impl Default for ParticleSystemsPanel {
    fn default() -> Self {
        Self {
            selected_system_block_id: None,
            show_static_overlays: true,
            show_runtime_particles: true,
            builder_popup: ParticleBuilderPopup::default(),
            selected_modifier_block_id: None,
            selected_modifier_kind_index: 0,
        }
    }
}

fn active_models(ctx: &PanelCtx) -> Vec<ParticleSystemModel> {
    ctx.registry.active_session().map(|s| s.extra.particle_models.clone()).unwrap_or_default()
}

impl ParticleSystemsPanel {
    pub fn on_selection_changed(&mut self, ctx: &PanelCtx, nif_id: &str, block_id: Option<usize>) {
        self.selected_system_block_id = block_id.and_then(|b| {
            let session = ctx.registry.get_session(nif_id).or_else(|| ctx.registry.active_session())?;
            owner_system_for_block(&session.extra.particle_models, b).map(|m| m.system_block_id)
        });
    }

    pub fn builder_action_labels(&self) -> [(&'static str, &'static str); 2] {
        [("add", "+ Effect"), ("copy_selected", "Copy Selected")]
    }

    fn selected_model(&self, ctx: &PanelCtx) -> Option<ParticleSystemModel> {
        let id = self.selected_system_block_id?;
        active_models(ctx).into_iter().find(|m| m.system_block_id == id)
    }

    pub fn open_new_builder(&mut self, ctx: &mut PanelCtx) {
        self.builder_popup.open_new(ctx.registry, Some(0));
    }

    pub fn open_builder_for_selected(&mut self, ctx: &mut PanelCtx) -> bool {
        let Some(model) = self.selected_model(ctx) else {
            ctx.actions.push(EditorAction::Status("Select a particle system to copy into the builder.".into()));
            return false;
        };
        self.builder_popup.open_for_model(ctx.registry, &model, Some(0));
        true
    }

    pub fn add_modifier_to_selected_system(&mut self, ctx: &mut PanelCtx, kind: ModifierKind) -> bool {
        let Some(model) = self.selected_model(ctx) else {
            ctx.actions.push(EditorAction::Status("Select a particle system before adding a modifier.".into()));
            return false;
        };
        add_modifier_to_particle_system_session(ctx, &model, kind).issues.is_empty()
    }

    pub fn remove_modifier_from_selected_system(&mut self, ctx: &mut PanelCtx, modifier_block_id: usize) -> bool {
        let Some(model) = self.selected_model(ctx) else {
            ctx.actions.push(EditorAction::Status("Select a particle system before removing a modifier.".into()));
            return false;
        };
        if !remove_modifier_from_particle_system_session(ctx, &model, modifier_block_id).issues.is_empty() {
            return false;
        }
        if self.selected_modifier_block_id == Some(modifier_block_id) {
            self.selected_modifier_block_id = None;
        }
        true
    }

    pub fn select_modifier_for_edit(&mut self, block_id: usize) {
        self.selected_modifier_block_id = Some(block_id);
    }

    /// The app's `Select` also covers blocks without scene nodes.
    pub fn jump_to_modifier_in_tree(&mut self, ctx: &mut PanelCtx, nif_id: &str, block_id: usize) {
        select_block(ctx, nif_id, block_id);
    }

    pub fn diagnostics_lines(&self, model: &ParticleSystemModel) -> Vec<String> {
        let block_label = |b: Option<usize>| b.map_or_else(|| "None".to_owned(), |b| b.to_string());
        let emitter = match &model.emitter_type {
            Some(t) if !t.is_empty() => format!("Emitter: {t} [{}]", block_label(model.emitter_block_id)),
            _ => "Emitter: None".into(),
        };
        vec![
            format!("Name: {}", model.name),
            format!("System block: {}", model.system_block_id),
            format!("Data block: {}", block_label(model.data_block_id)),
            emitter,
            format!("Max particles: {}", model.max_particles.map_or_else(|| "Unknown".to_owned(), |c| c.to_string())),
            format!("Modifiers: {}", model.modifier_block_ids.len()),
            format!("Support: {}", model.support_level.value()),
        ]
    }

    /// Body of the docked window; `properties` renders the selected modifier's fields.
    pub fn draw(&mut self, ui: &Ui, ctx: &mut PanelCtx, mut properties: Option<&mut PropertiesPanel>) {
        let models = active_models(ctx);
        self.draw_builder_actions(ui, ctx);
        ui.separator();
        if models.is_empty() {
            ui.text_disabled("No particle systems found.");
        } else {
            ui.text_disabled("Effect / Source / Modifiers");
            for (index, model) in models.iter().enumerate() {
                self.draw_system(ui, ctx, model, index == 0, properties.as_deref_mut());
            }
        }
        self.builder_popup.draw(ui, ctx);
    }

    fn draw_builder_actions(&mut self, ui: &Ui, ctx: &mut PanelCtx) {
        let [(_, add), (_, copy)] = self.builder_action_labels();
        if ui.button(add) {
            self.open_new_builder(ctx);
        }
        ui.same_line();
        let _disabled = ui.begin_disabled_with_cond(self.selected_model(ctx).is_none());
        if ui.button(copy) {
            self.open_builder_for_selected(ctx);
        }
    }

    fn draw_system(&mut self, ui: &Ui, ctx: &mut PanelCtx, model: &ParticleSystemModel, first: bool, properties: Option<&mut PropertiesPanel>) {
        let id = model.system_block_id;
        let node = ui
            .tree_node_config(format!("{} [{id}]##particle_effect_{id}", model.name))
            .open_on_arrow(true)
            .default_open(first)
            .selected(self.selected_system_block_id == Some(id))
            .push();
        if ui.is_item_clicked() {
            self.selected_system_block_id = Some(id);
            select_block(ctx, &model.nif_id, id);
        }
        ui.same_line();
        if ui.small_button(format!("Copy##particle_effect_copy_{id}")) {
            self.selected_system_block_id = Some(id);
            self.open_builder_for_selected(ctx);
        }
        if node.is_some() {
            self.draw_system_details(ui, ctx, model, properties);
        }
    }

    fn draw_system_details(&mut self, ui: &Ui, ctx: &mut PanelCtx, model: &ParticleSystemModel, properties: Option<&mut PropertiesPanel>) {
        for line in self.diagnostics_lines(model) {
            ui.text(line);
        }
        ui.separator();
        ui.checkbox("Show static overlays", &mut self.show_static_overlays);
        ui.checkbox("Show runtime particles", &mut self.show_runtime_particles);
        ui.separator();
        ui.text("Modifiers");
        self.draw_add_modifier_controls(ui, ctx, model);
        if model.modifier_block_ids.is_empty() {
            ui.text_disabled("None");
        } else {
            self.draw_modifier_rows(ui, ctx, model);
        }
        self.draw_modifier_editor(ui, ctx, model, properties);
        if model.support_level != ParticleSupportLevel::Supported || !model.warnings.is_empty() {
            ui.separator();
            ui.text_colored(semantic_color(ui, "warning"), "Warnings");
            for w in &model.warnings {
                ui.text_wrapped(format!("Block {}: {}", w.block_id, w.message));
            }
            if model.warnings.is_empty() {
                ui.text_wrapped(format!("Preview support is {}.", model.support_level.value()));
            }
        }
    }

    fn draw_add_modifier_controls(&mut self, ui: &Ui, ctx: &mut PanelCtx, model: &ParticleSystemModel) {
        let labels: Vec<_> = ModifierKind::ALL.iter().map(|k| modifier_entry(*k).friendly_name).collect();
        self.selected_modifier_kind_index = self.selected_modifier_kind_index.min(labels.len() - 1);
        let id = model.system_block_id;
        ui.combo_simple_string(format!("Add##particle_add_modifier_{id}"), &mut self.selected_modifier_kind_index, &labels);
        ui.same_line();
        if ui.small_button(format!("+ Modifier##particle_add_modifier_btn_{id}")) {
            self.add_modifier_to_selected_system(ctx, ModifierKind::ALL[self.selected_modifier_kind_index]);
        }
    }

    fn draw_modifier_rows(&mut self, ui: &Ui, ctx: &mut PanelCtx, model: &ParticleSystemModel) {
        for (index, (&block_id, type_name)) in model.modifier_block_ids.iter().zip(&model.modifier_types).enumerate() {
            let indent = model.modifier_depths.get(index).copied().unwrap_or(0) as f32 * scaled(ui, 16.0);
            if indent > 0.0 {
                ui.indent_by(indent);
            }
            let label = format!("{} [{block_id}]", modifier_label(type_name));
            if ui.selectable_config(label).selected(self.selected_modifier_block_id == Some(block_id)).build() {
                self.select_modifier_for_edit(block_id);
            }
            ui.same_line();
            if ui.small_button(format!("Tree##particle_mod_jump_{block_id}")) {
                self.jump_to_modifier_in_tree(ctx, &model.nif_id, block_id);
            }
            ui.same_line();
            if ui.small_button(format!("X##particle_mod_remove_{block_id}")) {
                self.remove_modifier_from_selected_system(ctx, block_id);
            }
            if indent > 0.0 {
                ui.unindent_by(indent);
            }
        }
    }

    fn draw_modifier_editor(&mut self, ui: &Ui, ctx: &mut PanelCtx, model: &ParticleSystemModel, properties: Option<&mut PropertiesPanel>) {
        let Some(block_id) = self.selected_modifier_block_id.filter(|b| model.modifier_block_ids.contains(b)) else { return };
        let Some(type_name) = ctx.nif(&model.nif_id).and_then(|n| n.blocks.get(block_id)).map(|b| b.type_name.clone()) else { return };
        ui.separator();
        ui.text(format!("Edit Modifier: {} [{block_id}]", modifier_label(&type_name)));
        match properties {
            Some(properties) => properties.draw_block_fields(ui, ctx, &model.nif_id, block_id, &[]),
            None => ui.text_disabled("Open the Properties panel to edit this modifier."),
        }
    }
}

fn select_block(ctx: &mut PanelCtx, nif_id: &str, block_id: usize) {
    ctx.actions.push(EditorAction::Select { nif_id: nif_id.into(), block_id: block_id as i64 });
}

pub fn modifier_label(type_name: &str) -> &str {
    match type_name {
        "NiPSysSphereEmitter" => "Sphere Emitter",
        "NiPSysBoxEmitter" => "Box Emitter",
        "NiPSysCylinderEmitter" => "Cylinder Emitter",
        "NiPSysGravityModifier" => "Gravity",
        "NiPSysDragModifier" => "Drag",
        "BSWindModifier" => "Wind",
        "NiPSysRotationModifier" => "Rotation",
        "BSPSysScaleModifier" => "Size Over Life",
        "NiPSysGrowFadeModifier" => "Grow/Fade",
        "BSPSysSimpleColorModifier" => "Color Over Life",
        "NiPSysColorModifier" => "Color Modifier",
        "NiPSysColliderManager" => "Collision",
        "NiPSysSpawnModifier" => "Spawn Rate",
        "NiPSysAgeDeathModifier" => "Age/Death",
        "NiPSysPositionModifier" => "Position",
        "NiPSysBoundUpdateModifier" => "Bounds",
        other => other,
    }
}

/// One undoable edit of the active NIF; `Err` carries the issue result (status already queued).
fn modifier_session_edit(
    ctx: &mut PanelCtx,
    description: String,
    failure: &str,
    edit: impl FnOnce(&mut NifFile) -> Result<usize, String>,
) -> Result<(String, usize), AuthoringResult> {
    let nif_id = editable_active_id(ctx, READ_ONLY_EDIT)?;
    let nif = ctx.nif_mut(&nif_id).expect("active session");
    match undoable(nif, description, edit) {
        Ok((block_id, action)) => {
            ctx.push_action(&nif_id, Box::new(action));
            Ok((nif_id, block_id))
        }
        Err(e) => {
            let message = format!("{failure}: {e}");
            ctx.actions.push(EditorAction::Status(message.clone()));
            Err(AuthoringResult { system_block_ids: Vec::new(), issues: vec![DraftValidationIssue::error(message, None)] })
        }
    }
}

pub fn add_modifier_to_particle_system_session(ctx: &mut PanelCtx, model: &ParticleSystemModel, kind: ModifierKind) -> AuthoringResult {
    let edit = modifier_session_edit(ctx, format!("Add particle modifier: {}", kind.value()), "Failed to add particle modifier", |nif| {
        add_modifier_to_particle_system(nif, model, kind)
    });
    match edit {
        Ok((nif_id, modifier)) => {
            select_block(ctx, &nif_id, modifier);
            ctx.actions.push(EditorAction::Status(format!("Added particle modifier: {}", kind.value())));
            AuthoringResult { system_block_ids: vec![model.system_block_id], issues: Vec::new() }
        }
        Err(result) => result,
    }
}

pub fn remove_modifier_from_particle_system_session(ctx: &mut PanelCtx, model: &ParticleSystemModel, modifier_block_id: usize) -> AuthoringResult {
    let edit = modifier_session_edit(ctx, format!("Remove particle modifier: {modifier_block_id}"), "Failed to remove particle modifier", |nif| {
        remove_modifier_from_particle_system(nif, model, modifier_block_id)
    });
    match edit {
        Ok((nif_id, _)) => {
            select_block(ctx, &nif_id, model.system_block_id);
            ctx.actions.push(EditorAction::Status(format!("Removed particle modifier: {modifier_block_id}")));
            AuthoringResult { system_block_ids: vec![model.system_block_id], issues: Vec::new() }
        }
        Err(result) => result,
    }
}

#[cfg(test)]
mod tests {
    use super::super::particle_builder::tests::{harness_with_runtime, runtime_seed};
    use super::super::test_support::Harness;
    use super::*;
    use crate::particles::builder_model::ParticleEffectDraft;
    use crate::particles::catalog::build_preset;
    use crate::session::refresh_particle_models;

    fn model(system_block_id: usize, name: &str) -> ParticleSystemModel {
        ParticleSystemModel {
            nif_id: "main".into(),
            system_block_id,
            name: name.into(),
            data_block_id: Some(system_block_id + 1),
            shader_property_block_id: Some(system_block_id + 2),
            alpha_property_block_id: Some(system_block_id + 3),
            emitter_block_id: Some(system_block_id + 4),
            emitter_type: Some("NiPSysBoxEmitter".into()),
            modifier_block_ids: vec![system_block_id + 4, system_block_id + 5],
            modifier_types: vec!["NiPSysBoxEmitter".into(), "NiPSysGravityModifier".into()],
            source_texture: Some(r"textures\effects\mist.dds".into()),
            emitter_speed: Some(0.75),
            emitter_lifetime: Some(1.5),
            emitter_radius: Some(0.4),
            max_particles: Some(128),
            support_level: ParticleSupportLevel::Supported,
            ..Default::default()
        }
    }

    fn with_models(models: Vec<ParticleSystemModel>) -> Harness {
        let mut h = harness_with_runtime(7);
        h.registry.get_session_mut("main").unwrap().extra.particle_models = models;
        h
    }

    /// A NIF holding one real particle system written by the authoring code.
    fn with_real_system() -> (Harness, usize) {
        let mut h = harness_with_runtime(7);
        let draft = ParticleEffectDraft::new("Mist", vec![build_preset("smoke_puff").unwrap()], None).unwrap();
        let session = h.registry.get_session_mut("main").unwrap();
        let id = crate::particles::authoring::apply_draft_to_nif(&mut session.nif, &draft, Some(0)).system_block_ids[0];
        refresh_particle_models(session);
        (h, id)
    }

    #[test]
    fn open_builder_new_and_for_selected() {
        let mut h = with_models(vec![model(20, "Mist"), model(40, "Steam")]);
        let mut panel = ParticleSystemsPanel::default();
        panel.open_new_builder(&mut h.ctx());
        assert!(panel.builder_popup.is_open && panel.builder_popup.preview_runtime(&h.registry).unwrap().is_playing());
        assert!(!ParticleSystemsPanel::default().open_builder_for_selected(&mut h.ctx()));
        panel.selected_system_block_id = Some(40);
        assert!(panel.open_builder_for_selected(&mut h.ctx()));
        assert_eq!(panel.builder_popup.draft.effect_name, "Steam");
        assert_eq!(panel.builder_popup.draft.systems[0].raw_overrides["source"]["system_block_id"], 40);
        panel.builder_popup.close(&mut h.registry);
        assert_eq!(runtime_seed(&h), Some(7));
    }

    #[test]
    fn add_and_remove_modifier_on_selected_system_edit_the_nif_undoably() {
        let (mut h, system) = with_real_system();
        let mut panel = ParticleSystemsPanel::default();
        assert!(!panel.add_modifier_to_selected_system(&mut h.ctx(), ModifierKind::Gravity));
        assert_eq!(h.actions.pop(), Some(EditorAction::Status("Select a particle system before adding a modifier.".into())));

        panel.selected_system_block_id = Some(system);
        let before = h.nif().blocks.len();
        assert!(panel.add_modifier_to_selected_system(&mut h.ctx(), ModifierKind::Gravity));
        let gravity = before;
        assert_eq!(h.nif().blocks[gravity].type_name, "NiPSysGravityModifier");
        assert!(h.undo.can_undo() && h.actions.contains(&EditorAction::RebuildScene));
        assert!(h.actions.contains(&EditorAction::Status("Added particle modifier: gravity".into())));

        refresh_particle_models(h.registry.get_session_mut("main").unwrap());
        panel.selected_modifier_block_id = Some(gravity);
        assert!(panel.remove_modifier_from_selected_system(&mut h.ctx(), gravity));
        assert_eq!(panel.selected_modifier_block_id, None);
        refresh_particle_models(h.registry.get_session_mut("main").unwrap());
        let models = &h.registry.get_session("main").unwrap().extra.particle_models;
        assert!(!models[0].modifier_block_ids.contains(&gravity));
    }

    #[test]
    fn modifier_edits_refuse_read_only_sessions() {
        let (mut h, system) = with_real_system();
        h.registry.get_session_mut("main").unwrap().read_only = true;
        let mut panel = ParticleSystemsPanel { selected_system_block_id: Some(system), ..Default::default() };
        assert!(!panel.add_modifier_to_selected_system(&mut h.ctx(), ModifierKind::Drag));
        assert_eq!(h.actions.last(), Some(&EditorAction::Status(READ_ONLY_EDIT.into())));
    }
}
