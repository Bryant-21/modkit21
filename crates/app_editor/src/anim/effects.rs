//! Plain-English grouping of editable animation channels.

use std::collections::{BTreeSet, HashSet};

use super::manager::PROPERTY_CONTROLLERS_SEQUENCE;

const FRIENDLY_EFFECT_CONTROLLERS: [&str; 8] = [
    "",
    "BSEffectShaderPropertyFloatController",
    "BSEffectShaderPropertyColorController",
    "BSLightingShaderPropertyFloatController",
    "BSLightingShaderPropertyColorController",
    "NiLightDimmerController",
    "NiLightRadiusController",
    "NiLightColorController",
];

/// What an editable channel exposes for grouping; the animation editor's channels implement it.
pub trait EffectChannel {
    fn node_name(&self) -> &str;
    fn component(&self) -> &str;
    fn target_property(&self) -> &str;
    fn controller_type(&self) -> &str;
    fn key_values(&self) -> Vec<f64>;
}

#[derive(Debug, Clone, PartialEq)]
pub struct EffectChannelSummary {
    pub channel_index: usize,
    pub node_name: String,
    pub component: String,
    pub property_label: String,
    pub controller_type: String,
    pub value_min: f64,
    pub value_max: f64,
    pub key_count: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct EffectStack {
    pub effect_type: &'static str,
    pub driver: &'static str,
    pub target_label: String,
    pub timing: &'static str,
    pub output_label: String,
    pub channels: Vec<EffectChannelSummary>,
}

pub fn build_effect_stacks<C: EffectChannel>(sequence_name: &str, channels: &[C]) -> Vec<EffectStack> {
    if channels.is_empty() {
        return Vec::new();
    }
    let summaries: Vec<_> = channels.iter().enumerate().map(|(i, c)| summarize(i, c)).collect();
    let all: Vec<&EffectChannelSummary> = summaries.iter().collect();
    if looks_like_display_flicker(sequence_name, &all) {
        return vec![make_stack("Display Flicker", sequence_name, &all)];
    }
    if looks_like_digit_counter(sequence_name, &all) {
        return vec![make_stack("Digit Counter", sequence_name, &all)];
    }

    let mut stacks = Vec::new();
    let mut consumed = HashSet::new();
    let targets = target_order(&all);
    for target in &targets {
        let uv: Vec<_> = summaries.iter().filter(|s| &s.node_name == target && is_uv(&s.property_label)).collect();
        if looks_like_progress_bar(&uv) {
            stacks.push(make_stack("Progress Bar", sequence_name, &uv));
            consumed.extend(uv.iter().map(|s| s.channel_index));
        }
    }
    for target in &targets {
        let remaining: Vec<_> = summaries.iter().filter(|s| &s.node_name == target && !consumed.contains(&s.channel_index)).collect();
        let uv: Vec<_> = remaining.iter().copied().filter(|s| is_uv(&s.property_label)).collect();
        if looks_like_texture_scroll(&uv) {
            stacks.push(make_stack("Texture Scroll", sequence_name, &uv));
            consumed.extend(uv.iter().map(|s| s.channel_index));
        }
        for s in remaining {
            if !consumed.contains(&s.channel_index) {
                stacks.push(make_stack(effect_type_for_channel(s), sequence_name, &[s]));
            }
        }
    }
    stacks
}

fn summarize<C: EffectChannel>(index: usize, c: &C) -> EffectChannelSummary {
    let values = c.key_values();
    let label = c.target_property().trim();
    EffectChannelSummary {
        channel_index: index,
        node_name: c.node_name().into(),
        component: c.component().into(),
        property_label: if label.is_empty() { component_label(c.component()).into() } else { label.into() },
        controller_type: c.controller_type().into(),
        value_min: values.iter().copied().reduce(f64::min).unwrap_or(0.0),
        value_max: values.iter().copied().reduce(f64::max).unwrap_or(0.0),
        key_count: values.len(),
    }
}

fn make_stack(effect_type: &'static str, sequence_name: &str, channels: &[&EffectChannelSummary]) -> EffectStack {
    let targets = target_order(channels);
    let target_count = channels.iter().map(|c| &c.node_name).collect::<HashSet<_>>().len();
    EffectStack {
        effect_type,
        driver: driver_for(effect_type, sequence_name),
        target_label: if targets.is_empty() { "Unknown Target".into() } else { targets.join(", ") },
        timing: timing_for(effect_type, channels),
        output_label: format!("{} {}, {} {}", channels.len(), plural("channel", channels.len()), target_count, plural("target", target_count)),
        channels: channels.iter().map(|c| (*c).clone()).collect(),
    }
}

fn plural(label: &str, count: usize) -> String {
    if count == 1 { label.into() } else { format!("{label}s") }
}

fn driver_for(effect_type: &str, sequence_name: &str) -> &'static str {
    if effect_type == "Digit Counter" || sequence_name.to_lowercase().contains("count") {
        "Scrub By Value"
    } else if sequence_name == PROPERTY_CONTROLLERS_SEQUENCE {
        "Always On"
    } else {
        "Play Named Sequence"
    }
}

fn timing_for(effect_type: &str, channels: &[&EffectChannelSummary]) -> &'static str {
    let many = channels.iter().any(|c| c.key_count > 2);
    match effect_type {
        "Display Flicker" => "Random-Looking Flicker",
        "Texture Scroll" | "Progress Bar" => if many { "Looping Ramp" } else { "Two-Key Ramp" },
        "Digit Counter" => "Digit Atlas Steps",
        _ if many => "Manual Keyframes",
        _ if channels.iter().any(|c| c.key_count == 2) => "Two-Key Ramp",
        _ => "Constant",
    }
}

fn target_order(channels: &[&EffectChannelSummary]) -> Vec<String> {
    channels.iter().filter(|c| !c.node_name.is_empty()).map(|c| c.node_name.clone()).collect::<BTreeSet<_>>().into_iter().collect()
}

fn friendly(channels: &[&EffectChannelSummary]) -> bool {
    channels.iter().all(|c| FRIENDLY_EFFECT_CONTROLLERS.contains(&c.controller_type.as_str()))
}

fn is_uv(label: &str) -> bool {
    matches!(label.to_lowercase().as_str(), "u offset" | "v offset" | "u scale" | "v scale")
}

fn looks_like_display_flicker(sequence_name: &str, channels: &[&EffectChannelSummary]) -> bool {
    if !friendly(channels) {
        return false;
    }
    let has_color = channels.iter().any(|c| c.component.starts_with("color_"));
    let has_light = channels.iter().any(|c| matches!(c.property_label.to_lowercase().as_str(), "dimmer" | "radius"));
    sequence_name.to_lowercase().contains("flicker") || (has_color && has_light)
}

fn looks_like_digit_counter(sequence_name: &str, channels: &[&EffectChannelSummary]) -> bool {
    friendly(channels)
        && (sequence_name.to_lowercase().contains("count") || channels.iter().any(|c| c.node_name.to_lowercase().contains("count")))
        && !channels.is_empty()
        && channels.iter().all(|c| is_uv(&c.property_label))
}

fn looks_like_progress_bar(channels: &[&EffectChannelSummary]) -> bool {
    if channels.is_empty() || !friendly(channels) {
        return false;
    }
    let text = channels.iter().map(|c| c.node_name.to_lowercase()).collect::<Vec<_>>().join(" ");
    (text.contains("bar") || text.contains("progress")) && channels.iter().any(|c| is_uv(&c.property_label))
}

fn looks_like_texture_scroll(channels: &[&EffectChannelSummary]) -> bool {
    friendly(channels) && channels.iter().any(|c| is_uv(&c.property_label))
}

fn advanced_type(c: &EffectChannelSummary) -> &'static str {
    let ct = c.controller_type.as_str();
    if ct == "NiPSysEmitterCtlr" {
        "Particle Emitter"
    } else if ct.contains("PSys") || ct.starts_with("NiPS") || ct.starts_with("BSPSys") {
        "Particle Effect"
    } else if !ct.is_empty() && !FRIENDLY_EFFECT_CONTROLLERS.contains(&ct) {
        "Advanced Controller"
    } else if c.component.starts_with("color_") {
        "Advanced Color"
    } else if c.component == "bool" {
        "Advanced Bool"
    } else if c.component.starts_with("pos_") || c.component.starts_with("rot_") || c.component == "scale" {
        "Advanced Transform"
    } else {
        "Advanced Scalar"
    }
}

fn effect_type_for_channel(c: &EffectChannelSummary) -> &'static str {
    match c.property_label.to_lowercase().replace(' ', "").as_str() {
        "alphatransparency" | "alpha" => "Alpha Flicker",
        "emissivemultiple" | "emissivemultiplier" => "Glow Pulse",
        _ => advanced_type(c),
    }
}

fn component_label(component: &str) -> &str {
    match component {
        "float" => "Float",
        "bool" => "Bool",
        "color_r" => "Color R",
        "color_g" => "Color G",
        "color_b" => "Color B",
        "pos_x" => "Pos X",
        "pos_y" => "Pos Y",
        "pos_z" => "Pos Z",
        "rot_w" => "Rot W",
        "rot_x" => "Rot X",
        "rot_y" => "Rot Y",
        "rot_z" => "Rot Z",
        "scale" => "Scale",
        "" => "Channel",
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Ch(&'static str, &'static str, &'static str, Vec<f64>, &'static str);

    impl EffectChannel for Ch {
        fn node_name(&self) -> &str {
            self.0
        }
        fn component(&self) -> &str {
            self.1
        }
        fn target_property(&self) -> &str {
            self.2
        }
        fn controller_type(&self) -> &str {
            self.4
        }
        fn key_values(&self) -> Vec<f64> {
            self.3.clone()
        }
    }

    const EFFECT: &str = "BSEffectShaderPropertyFloatController";

    fn ch(node: &'static str, prop: &'static str, values: &[f64]) -> Ch {
        Ch(node, "float", prop, values.to_vec(), EFFECT)
    }

    fn types(name: &str, channels: &[Ch]) -> Vec<&'static str> {
        build_effect_stacks(name, channels).iter().map(|s| s.effect_type).collect()
    }

    #[test]
    fn digit_counter_groups_uv_offsets_on_count_nodes() {
        let channels = [
            ch("RadsCountTens:0", "V Offset", &[0.0, 0.9]),
            ch("RadsCountTens:0", "U Offset", &[0.0, 0.0]),
            ch("RadsCountOnes:0", "V Offset", &[0.0, 0.9]),
            ch("RadsCountOnes:0", "U Offset", &[0.0, 0.9]),
        ];
        let stacks = build_effect_stacks("GaussAmmoCount", &channels);
        assert_eq!(stacks.len(), 1);
        assert_eq!((stacks[0].effect_type, stacks[0].driver), ("Digit Counter", "Scrub By Value"));
        assert_eq!(stacks[0].target_label, "RadsCountOnes:0, RadsCountTens:0");
        let labels: Vec<_> = stacks[0].channels.iter().map(|c| c.property_label.as_str()).collect();
        assert_eq!(labels, ["V Offset", "U Offset", "V Offset", "U Offset"]);
    }

    #[test]
    fn progress_bar_texture_scroll_and_separate_stacks() {
        assert_eq!(types("x_ammoLoopOn", &[ch("UIProgressBar:0", "U Offset", &[0.0, -0.5])]), ["Progress Bar"]);
        assert_eq!(types("laser", &[ch("Plane032:0", "V Offset", &[0.0, 9.0])]), ["Texture Scroll"]);
        let fx = [ch("fx1:0", "V Offset", &[0.0, 9.0]), ch("fx1:0", "Alpha Transparency", &[0.0, 1.0]), ch("fx1:0", "EmissiveMultiple", &[0.5, 2.0])];
        assert_eq!(types("x_fx", &fx), ["Texture Scroll", "Alpha Flicker", "Glow Pulse"]);
        let always_on = build_effect_stacks(PROPERTY_CONTROLLERS_SEQUENCE, &fx[..1]);
        assert_eq!((always_on[0].driver, always_on[0].timing), ("Always On", "Two-Key Ramp"));
    }

    #[test]
    fn display_flicker_from_color_and_light() {
        let channels = [
            Ch("RadsCountTens:0", "color_r", "Emissive Color", vec![1.0, 0.3], "BSEffectShaderPropertyColorController"),
            Ch("object0", "float", "Dimmer", vec![1.0, 0.2], "NiLightDimmerController"),
        ];
        let stack = &build_effect_stacks("DisplayFlicker", &channels)[0];
        assert_eq!((stack.effect_type, stack.timing), ("Display Flicker", "Random-Looking Flicker"));
        assert_eq!(stack.output_label, "2 channels, 2 targets");
    }

    #[test]
    fn advanced_and_particle_controllers() {
        let path = |prop| Ch("PathNode", "float", prop, vec![0.0, 1.0], "NiPathController");
        assert_eq!(types("x_path", &[path("Float")]), ["Advanced Controller"]);
        assert_eq!(types("laser", &[path("V Offset")]), ["Advanced Controller"]);
        let emitter = |prop| Ch("SmokeL", "float", prop, vec![0.0, 10.0], "NiPSysEmitterCtlr");
        assert_eq!(types("Smoke", &[emitter("Birth Rate")]), ["Particle Emitter"]);
        assert_eq!(types("Smoke", &[emitter("U Offset")]), ["Particle Emitter"]);
        let stack = &build_effect_stacks("x", &[Ch("n", "pos_x", "", vec![1.0, 2.0, 3.0], "")])[0];
        assert_eq!((stack.effect_type, stack.timing), ("Advanced Transform", "Manual Keyframes"));
        assert_eq!(stack.channels[0].property_label, "Pos X");
        assert_eq!((stack.channels[0].value_min, stack.channels[0].value_max), (1.0, 3.0));
    }
}
