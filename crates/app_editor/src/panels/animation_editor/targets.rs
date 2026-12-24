//! Which block an added effect/controller targets. Ids are `-1` when there is no valid target.

use nif_core::model::{NifBlock, NifFile};
use nif_core::operations::access::{ref_id, string_field};
use nif_core::schema::SCHEMA;

use super::model::{EditableChannel, EditableSequence, advanced_effect_template_rejection, default_template_value};
use crate::anim::authoring::{AuthoringTarget, ControllerChainSpec, KeyValue, LinkContext, ValueKind, build_controller_registry, build_controller_templates};

pub const FRIENDLY_EFFECTS: [(&str, &str); 4] =
    [("Texture Scroll U", "texture_scroll_u"), ("Texture Scroll V", "texture_scroll_v"), ("Glow Pulse", "glow_pulse"), ("Alpha Flicker", "alpha_flicker")];

fn block(nif: &NifFile, id: i64) -> Option<&NifBlock> {
    usize::try_from(id).ok().and_then(|i| nif.get_block(i))
}

fn field_ref(block: &NifBlock, name: &str) -> i64 {
    block.get_field(name).map_or(-1, |v| i64::from(ref_id(v)))
}

pub fn block_matches_target_kind(block: &NifBlock, target_kind: &str) -> bool {
    let t = block.type_name.as_str();
    let is_subtype = |base: &str| SCHEMA.is_subtype_of(t, base);
    match target_kind {
        "effect_shader_property" => t == "BSEffectShaderProperty",
        "lighting_shader_property" => t == "BSLightingShaderProperty",
        "shader_property" => matches!(t, "BSEffectShaderProperty" | "BSLightingShaderProperty") || is_subtype("NiProperty"),
        "node" => matches!(t, "NiNode" | "BSFadeNode" | "BSTriShape" | "BSSubIndexTriShape") || is_subtype("NiAVObject"),
        "light" => t.contains("Light") || is_subtype("NiLight"),
        "particle_system" => t.contains("PSys") || t.starts_with("NiPS") || t.starts_with("BSPSys"),
        "geometry" => matches!(t, "BSTriShape" | "BSSubIndexTriShape") || is_subtype("NiGeometry"),
        "extra_data" => t.contains("ExtraData"),
        _ => false,
    }
}

pub fn effect_shader_property_target_id(nif: &NifFile, id: i64) -> i64 {
    if block(nif, id).is_some_and(|b| b.type_name == "BSEffectShaderProperty") { id } else { -1 }
}

/// The block itself when it fits `target_kind`, else its shader (shader kinds) or the shape using
/// it as shader (node kind).
pub fn controller_target_id_for_block(nif: &NifFile, block_id: i64, target_kind: &str) -> i64 {
    let Some(b) = block(nif, block_id) else { return -1 };
    if block_matches_target_kind(b, target_kind) {
        return block_id;
    }
    if matches!(target_kind, "effect_shader_property" | "shader_property") {
        let shader = field_ref(b, "Shader Property");
        if block(nif, shader).is_some_and(|s| block_matches_target_kind(s, target_kind)) {
            return shader;
        }
    }
    if target_kind == "node" {
        let owner = nif.blocks.iter().find(|c| field_ref(c, "Shader Property") == block_id && block_matches_target_kind(c, target_kind));
        if let Some(owner) = owner {
            return owner.block_id as i64;
        }
    }
    -1
}

pub fn effect_target_id_for_channel_metadata(nif: &NifFile, ch: &EditableChannel) -> i64 {
    if !matches!(ch.property_type.as_str(), "" | "BSEffectShaderProperty") || ch.node_name.is_empty() {
        return -1;
    }
    nif.blocks
        .iter()
        .filter(|b| string_field(b, "Name") == ch.node_name)
        .map(|b| effect_shader_property_target_id(nif, field_ref(b, "Shader Property")))
        .find(|&id| id >= 0)
        .unwrap_or(-1)
}

pub fn effect_target_id_for_channel(nif: &NifFile, ch: &EditableChannel) -> i64 {
    if let Some(controller) = block(nif, ch.controller_block_id) {
        let id = effect_shader_property_target_id(nif, field_ref(controller, "Target"));
        if id >= 0 {
            return id;
        }
    }
    effect_target_id_for_channel_metadata(nif, ch)
}

pub fn controller_target_id_for_channel(nif: &NifFile, ch: &EditableChannel, target_kind: &str) -> i64 {
    if let Some(controller) = block(nif, ch.controller_block_id) {
        let id = controller_target_id_for_block(nif, field_ref(controller, "Target"), target_kind);
        if id >= 0 {
            return id;
        }
    }
    if target_kind == "node"
        && !ch.node_name.is_empty()
        && let Some(b) = nif.blocks.iter().find(|b| string_field(b, "Name") == ch.node_name)
    {
        return controller_target_id_for_block(nif, b.block_id as i64, target_kind);
    }
    if matches!(target_kind, "effect_shader_property" | "shader_property") {
        return effect_target_id_for_channel_metadata(nif, ch);
    }
    -1
}

/// Target for the friendly shader effects: the selected channel's, the selected block's, else the
/// first BSEffectShaderProperty.
pub fn selected_effect_target_id(nif: &NifFile, seq: &EditableSequence, channel: Option<usize>, selected_block: i64) -> i64 {
    if let Some(ch) = channel.and_then(|i| seq.channels.get(i)) {
        let id = effect_target_id_for_channel(nif, ch);
        if id >= 0 {
            return id;
        }
    }
    let id = controller_target_id_for_block(nif, selected_block, "effect_shader_property");
    if id >= 0 {
        return id;
    }
    nif.blocks.iter().find(|b| b.type_name == "BSEffectShaderProperty").map_or(-1, |b| b.block_id as i64)
}

pub fn selected_controller_target_id(nif: &NifFile, seq: &EditableSequence, channel: Option<usize>, selected_block: i64, target_kind: &str) -> i64 {
    let id = controller_target_id_for_block(nif, selected_block, target_kind);
    if id >= 0 {
        return id;
    }
    channel.and_then(|i| seq.channels.get(i)).map_or(-1, |ch| controller_target_id_for_channel(nif, ch, target_kind))
}

/// The name of the shape using `id` as shader, else the block's own name.
pub fn target_display_name(nif: &NifFile, id: i64) -> String {
    let name_or = |b: &NifBlock| {
        let name = string_field(b, "Name");
        if name.is_empty() { format!("Block {}", b.block_id) } else { name }
    };
    if let Some(shape) = nif.blocks.iter().find(|b| field_ref(b, "Shader Property") == id && id >= 0) {
        return name_or(shape);
    }
    block(nif, id).map_or_else(String::new, |b| {
        let name = string_field(b, "Name");
        if name.is_empty() { format!("Block {id}") } else { name }
    })
}

pub fn authoring_target_for_kind(nif: &NifFile, id: i64, target_kind: &str) -> Option<AuthoringTarget> {
    let b = block(nif, id).filter(|b| block_matches_target_kind(b, target_kind))?;
    let property_type = if target_kind.contains("shader_property") { b.type_name.as_str() } else { "" };
    Some(AuthoringTarget::new(id as i32, &target_display_name(nif, id), target_kind, property_type))
}

pub fn authoring_target_for_template(nif: &NifFile, id: i64, template_id: &str) -> Result<AuthoringTarget, String> {
    if template_id.starts_with("advanced:") {
        let registry = build_controller_registry();
        let templates = build_controller_templates(&registry);
        let template = templates.iter().find(|t| t.template_id == template_id).ok_or_else(|| format!("Unknown animation controller template: {template_id}"))?;
        let entry = &registry[&template.chain_specs[0].controller_type];
        return authoring_target_for_kind(nif, id, entry.target_kind).ok_or_else(|| format!("Selected block is not a valid {} target", entry.target_kind));
    }
    authoring_target_for_kind(nif, id, "effect_shader_property").ok_or_else(|| "Friendly effects require a BSEffectShaderProperty target".to_owned())
}

pub fn template_to_chain_spec(target: AuthoringTarget, template_id: &str, link_context: LinkContext, sequence_block_id: i64) -> Result<ControllerChainSpec, String> {
    let node_name = target.display_name.clone();
    let sequence_block_id = sequence_block_id as i32;
    if template_id.starts_with("advanced:") {
        let registry = build_controller_registry();
        let templates = build_controller_templates(&registry);
        let template = templates.iter().find(|t| t.template_id == template_id).ok_or_else(|| format!("Unknown animation controller template: {template_id}"))?;
        if !template.authorable {
            return Err(template.unsupported_reason.clone());
        }
        let entry = &registry[&template.chain_specs[0].controller_type];
        let rejection = advanced_effect_template_rejection(entry, link_context);
        if !rejection.is_empty() {
            return Err(rejection.to_owned());
        }
        let value = default_template_value(entry.value_kind);
        let keys = vec![(0.0, value.clone()), (1.0, value)];
        let mut spec = ControllerChainSpec::new(&entry.controller_type, target, entry.value_kind, entry.interpolator_type, entry.data_type, link_context, keys);
        (spec.sequence_block_id, spec.node_name) = (sequence_block_id, node_name);
        return Ok(spec);
    }
    let variable = match template_id {
        "texture_scroll_u" => "U Offset",
        "texture_scroll_v" => "V Offset",
        "glow_pulse" => "EmissiveMultiple",
        "alpha_flicker" => "Alpha Transparency",
        _ => return Err(format!("Unknown animation effect template: {template_id}")),
    };
    let keys = vec![(0.0, KeyValue::Float(0.0)), (1.0, KeyValue::Float(1.0))];
    let mut spec = ControllerChainSpec::new("BSEffectShaderPropertyFloatController", target, ValueKind::Float, "NiFloatInterpolator", "NiFloatData", link_context, keys)
        .with_controlled("Controlled Variable", variable);
    (spec.sequence_block_id, spec.node_name) = (sequence_block_id, node_name);
    Ok(spec)
}

pub fn link_context(seq: Option<&EditableSequence>) -> LinkContext {
    if seq.is_some_and(|s| s.block_id >= 0) { LinkContext::Sequence } else { LinkContext::Standalone }
}

#[cfg(test)]
mod tests {
    use nif_core::model::NifValue;

    use super::*;

    fn effect_nif() -> (NifFile, usize, usize) {
        let mut nif = NifFile::new("fo4");
        let shape = nif.add_block("BSTriShape", None);
        let shader = nif.add_block("BSEffectShaderProperty", None);
        nif.blocks[shape].set_field("Name", NifValue::String("Screen".into()));
        nif.blocks[shape].set_field("Shader Property", NifValue::Ref(shader as i32));
        (nif, shape, shader)
    }

    #[test]
    fn resolves_effect_targets_like_the_baseline() {
        let (nif, shape, shader) = effect_nif();
        let (shape, shader) = (shape as i64, shader as i64);
        assert_eq!(controller_target_id_for_block(&nif, shape, "effect_shader_property"), shader);
        assert_eq!(controller_target_id_for_block(&nif, shader, "node"), shape);
        assert_eq!(target_display_name(&nif, shader), "Screen");
        let seq = EditableSequence::empty("[Property Controllers]", 1.0);
        assert_eq!(selected_effect_target_id(&nif, &seq, None, -1), shader);
        let ch = EditableChannel::new("Screen", "float", Vec::new(), -1, -1);
        assert_eq!(effect_target_id_for_channel(&nif, &ch), shader);
        assert_eq!(link_context(Some(&seq)), LinkContext::Standalone);
    }

    #[test]
    fn friendly_template_spec() {
        let (nif, _, shader) = effect_nif();
        assert!(authoring_target_for_template(&nif, 0, "glow_pulse").is_err());
        let target = authoring_target_for_template(&nif, shader as i64, "glow_pulse").unwrap();
        assert_eq!((target.property_type.as_str(), target.display_name.as_str()), ("BSEffectShaderProperty", "Screen"));
        let spec = template_to_chain_spec(target.clone(), "glow_pulse", LinkContext::Standalone, -1).unwrap();
        assert_eq!(spec.controlled_fields.get("Controlled Variable"), Some(&NifValue::String("EmissiveMultiple".into())));
        assert_eq!((spec.node_name.as_str(), spec.data_type.as_str()), ("Screen", "NiFloatData"));
        assert!(template_to_chain_spec(target, "nope", LinkContext::Standalone, -1).is_err());
    }
}
