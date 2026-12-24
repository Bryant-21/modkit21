//! The app owns the window (title from [`AnimationEditorPanel::window_title`]) and the coordinator.

use std::collections::HashMap;

use dear_app::imgui::{MouseButton, NumericFormat, StyleColor, TableColumnFlags, TableColumnWidth, TableFlags, TableOptions, TableSizingPolicy, TreeNodeFlags, Ui};
use dear_implot::{AxisFlags, DragToolFlags, DragToolId, LinePlot, Marker, Plot, PlotCond, PlotUi, ScatterPlot, XAxis};
use nif_core::model::NifValue;
use nif_core::operations::access::ref_id;
use nif_core::operations::actions::{CompositeAction, NifAction, SetFieldAction};
use nif_core::schema::SCHEMA;

use super::model::*;
use super::targets::{FRIENDLY_EFFECTS, link_context, selected_controller_target_id, selected_effect_target_id, template_to_chain_spec};
use crate::anim::authoring::{LinkContext, add_controller_chain, build_controller_registry, build_controller_templates, remove_sequence_controller, remove_standalone_controller};
use crate::anim::coordinator::AnimationCoordinator;
use crate::anim::effects::{EffectChannelSummary, EffectStack, build_effect_stacks};
use crate::anim::manager::{AnimationManager, PROPERTY_CONTROLLERS_SEQUENCE};
use crate::panels::properties::{field_def, float_field_slider_bounds, int_like, is_nif_float_sentinel};
use crate::panels::{EditorAction, PanelCtx};
use crate::particles::runtime::PARTICLE_PREVIEW_SEQUENCE;
use crate::session::EditorRegistry;

// FontAwesome 6 glyphs (play/pause/stop/volume-xmark/volume-high/repeat) from the shell font;
// the space before "##" keeps the button label stable for non-ASCII glyphs.
const WINDOW_NAME: &str = "Animation Editor";
const SLIDER_ABS_LIMIT: f64 = 1.7e38;

fn fmt(format: &str) -> NumericFormat<'_, f64> {
    NumericFormat::new(format).expect("valid format")
}

fn stretch(flags: TableFlags) -> TableOptions {
    TableOptions::new().flags(flags).sizing_policy(TableSizingPolicy::StretchProp)
}

use ui_kit::widgets::{scaled, semantic_color, tooltip};

fn active_manager(registry: &EditorRegistry) -> Option<&AnimationManager> {
    registry.active_session().map(|s| &s.extra.anim_manager)
}

fn for_each_manager(registry: &mut EditorRegistry, mut f: impl FnMut(&mut AnimationManager)) {
    let ids: Vec<String> = registry.all_sessions().iter().map(|s| s.nif_id.clone()).collect();
    for id in ids {
        if let Some(s) = registry.get_session_mut(&id) {
            f(&mut s.extra.anim_manager);
        }
    }
}

fn rescan(ctx: &mut PanelCtx, nif_id: &str) {
    if let Some(s) = ctx.registry.get_session_mut(nif_id) {
        s.extra.anim_manager.scan(Some(&s.nif));
    }
}

#[derive(Default)]
pub struct AnimationEditorPanel {
    /// Set when a new sequence is opened from elsewhere; the app focuses the window and clears it.
    pub focus_request: bool,
    /// True while the timeline or playhead is being dragged this frame (the app stops idling).
    pub scrub_active: bool,
    sequence: Option<EditableSequence>,
    selected_channel: Option<usize>,
    selected_key: Option<usize>,
    playhead: f64,
    plot_cache: HashMap<usize, (Vec<f64>, Vec<f64>)>,
    node_expanded: HashMap<String, bool>,
    show_legend: bool,
    show_context_curves: bool,
}

impl AnimationEditorPanel {
    pub fn sequence(&self) -> Option<&EditableSequence> {
        self.sequence.as_ref()
    }

    pub fn window_title(&self) -> String {
        match &self.sequence {
            Some(seq) => format!("Anim: {}###{WINDOW_NAME}", seq.name),
            None => WINDOW_NAME.to_owned(),
        }
    }

    fn channel(&self) -> Option<&EditableChannel> {
        self.selected_channel.and_then(|i| self.sequence.as_ref()?.channels.get(i))
    }

    fn rebuild_plot_cache(&mut self) {
        self.plot_cache.clear();
        let Some(seq) = &self.sequence else { return };
        for (i, ch) in seq.channels.iter().enumerate() {
            if let Some(samples) = sample_channel(seq, ch) {
                self.plot_cache.insert(i, samples);
            }
        }
    }

    fn set_sequence(&mut self, ctx: &mut PanelCtx, coord: &mut AnimationCoordinator, seq: EditableSequence) {
        self.selected_channel = (!seq.channels.is_empty()).then_some(0);
        self.selected_key = None;
        self.playhead = seq.start_time;
        self.node_expanded.clear();
        if let Some(first) = seq.channels.first() {
            self.node_expanded.insert(first.node_name.clone(), true);
        }
        coord.select(ctx.registry, &seq.name);
        self.sequence = Some(seq);
        self.rebuild_plot_cache();
    }

    fn load_sequence(&mut self, ctx: &mut PanelCtx, coord: &mut AnimationCoordinator, seq_block_id: usize) {
        let Some(seq) = ctx.nif(&ctx.registry.active_id).and_then(|nif| load_sequence(nif, seq_block_id)) else { return };
        self.set_sequence(ctx, coord, seq);
    }

    fn load_property_controllers(&mut self, ctx: &mut PanelCtx, coord: &mut AnimationCoordinator) {
        let Some(seq) = ctx.registry.active_session().and_then(|s| property_controllers_sequence(&s.extra.anim_manager, Some(&s.nif))) else { return };
        self.set_sequence(ctx, coord, seq);
    }

    /// Scene tree "Edit Animation": opens the NiControllerSequence owning `block_id` and plays it.
    pub fn open_for_block(&mut self, ctx: &mut PanelCtx, coord: &mut AnimationCoordinator, block_id: usize) {
        let Some(seq_id) = ctx.nif(&ctx.registry.active_id).and_then(|nif| resolve_owning_sequence(nif, block_id)) else { return };
        self.load_sequence(ctx, coord, seq_id);
        self.focus_request = true;
        if let Some(name) = self.sequence.as_ref().map(|s| s.name.clone()) {
            coord.play(ctx.registry, &name);
        }
    }

    pub fn open_for_sequence_name(&mut self, ctx: &mut PanelCtx, coord: &mut AnimationCoordinator, name: &str, focus: bool) {
        if self.sequence.as_ref().is_some_and(|s| s.name == name) {
            return;
        }
        if name == PARTICLE_PREVIEW_SEQUENCE {
            self.sequence = Some(EditableSequence::empty(PARTICLE_PREVIEW_SEQUENCE, 5.0));
        } else if name == PROPERTY_CONTROLLERS_SEQUENCE {
            self.load_property_controllers(ctx, coord);
        } else {
            let Some(id) = ctx.nif(&ctx.registry.active_id).and_then(|nif| find_sequence_by_name(nif, name)) else { return };
            self.load_sequence(ctx, coord, id);
        }
        self.focus_request |= focus;
    }

    fn commit(&mut self, ctx: &mut PanelCtx, actions: Vec<Box<dyn NifAction>>, description: String) -> bool {
        let nif_id = ctx.registry.active_id.clone();
        let Some(nif) = ctx.nif_mut(&nif_id).filter(|_| !actions.is_empty()) else { return false };
        let mut composite = CompositeAction::new(actions, description);
        composite.execute(nif);
        ctx.push_action(&nif_id, Box::new(composite));
        rescan(ctx, &nif_id);
        true
    }

    fn write_back_channel(&mut self, ctx: &mut PanelCtx, index: usize) {
        let nif_id = ctx.registry.active_id.clone();
        let (Some(seq), Some(nif)) = (&self.sequence, ctx.nif(&nif_id)) else { return };
        let Some(ch) = seq.channels.get(index) else { return };
        let has_data = usize::try_from(ch.data_block_id).ok().and_then(|i| nif.get_block(i)).is_some();
        if has_data {
            let (actions, label) = (channel_write_back(seq, nif, index), ch.label.clone());
            self.commit(ctx, actions, format!("Edit animation keyframes: {label}"));
        } else if ch.component == "float" {
            let ch = ch.clone();
            let created = ctx.run_snapshot(&nif_id, &format!("Create NiFloatData: {}", ch.label), |nif| materialize_float_data(nif, &ch), Option::is_some).flatten();
            if let (Some(data), Some(seq)) = (created, self.sequence.as_mut()) {
                seq.channels[index].data_block_id = data as i64;
                rescan(ctx, &nif_id);
            }
        }
        self.rebuild_plot_cache();
    }

    fn write_back_controller_field(&mut self, ctx: &mut PanelCtx, index: usize, field: &str, new: NifValue) {
        let nif_id = ctx.registry.active_id.clone();
        let Some(controller_id) = self.sequence.as_ref().and_then(|s| s.channels.get(index)).and_then(|c| usize::try_from(c.controller_block_id).ok()) else { return };
        let Some(old) = ctx.nif(&nif_id).and_then(|n| n.get_block(controller_id)).map(|b| b.get_field(field).cloned().unwrap_or(NifValue::Null)) else { return };
        if old == new {
            return;
        }
        let Some(nif) = ctx.nif_mut(&nif_id) else { return };
        let mut action = SetFieldAction::new(controller_id, field, old, new);
        action.execute(nif);
        ctx.push_action(&nif_id, Box::new(action));
        if CONTROLLED_CONTROLLER_FIELDS.contains(&field) {
            let controller = ctx.nif(&nif_id).and_then(|n| n.get_block(controller_id));
            if let Some(ch) = self.sequence.as_mut().and_then(|s| s.channels.get_mut(index)) {
                ch.controlled_field = field.to_owned();
                ch.target_property = resolve_controller_property(&ch.controller_type, None, controller);
                ch.label = channel_label(ch);
            }
            self.rebuild_plot_cache();
        }
        rescan(ctx, &nif_id);
    }

    fn write_back_timing(&mut self, ctx: &mut PanelCtx, index: usize, timing: [f64; 4]) {
        let nif_id = ctx.registry.active_id.clone();
        let (Some(seq), Some(nif)) = (&self.sequence, ctx.nif(&nif_id)) else { return };
        let Some(ch) = seq.channels.get(index) else { return };
        let (actions, label) = (timing_write_back(nif, seq, ch, timing), ch.label.clone());
        if !self.commit(ctx, actions, format!("Edit animation timing: {label}")) {
            return;
        }
        let seq_block = ctx.nif(&nif_id).zip(self.sequence.as_ref()).and_then(|(n, s)| usize::try_from(s.block_id).ok().and_then(|i| n.get_block(i))).map(|b| controller_timing(Some(b)));
        if let Some(seq) = self.sequence.as_mut() {
            let ch = &mut seq.channels[index];
            [ch.start_time, ch.stop_time, ch.frequency, ch.phase] = timing;
            if let Some([start, stop, ..]) = seq_block {
                (seq.start_time, seq.stop_time) = (start, stop);
            }
        }
        self.rebuild_plot_cache();
    }

    fn write_back_sound_events(&mut self, ctx: &mut PanelCtx) {
        let nif_id = ctx.registry.active_id.clone();
        let (Some(seq), Some(nif)) = (&self.sequence, ctx.nif(&nif_id)) else { return };
        let (actions, name, block_id) = (sound_events_write_back(nif, seq), seq.name.clone(), seq.block_id);
        if !self.commit(ctx, actions, format!("Edit animation sound events: {name}")) {
            return;
        }
        if let Some(reloaded) = ctx.nif(&nif_id).and_then(|n| load_sequence(n, usize::try_from(block_id).ok()?)) {
            self.sequence = Some(reloaded);
            self.rebuild_plot_cache();
        }
    }

    fn add_effect(&mut self, ctx: &mut PanelCtx, coord: &mut AnimationCoordinator, target_id: i64, template_id: &str, link: LinkContext) {
        let nif_id = ctx.registry.active_id.clone();
        let Some(nif) = ctx.nif(&nif_id) else { return };
        let seq_block = self.sequence.as_ref().map_or(-1, |s| s.block_id);
        let Ok(spec) = super::targets::authoring_target_for_template(nif, target_id, template_id).and_then(|t| template_to_chain_spec(t, template_id, link, seq_block)) else { return };
        ctx.run_snapshot(&nif_id, &format!("Add animation effect: {template_id}"), |nif| add_controller_chain(nif, &spec), Result::is_ok);
        self.after_authoring_mutation(ctx, coord);
    }

    fn remove_effect(&mut self, ctx: &mut PanelCtx, coord: &mut AnimationCoordinator, controller_id: usize) {
        let nif_id = ctx.registry.active_id.clone();
        let Some(seq) = &self.sequence else { return };
        let target = ctx.nif(&nif_id).and_then(|n| n.get_block(controller_id)).and_then(|c| c.get_field("Target")).map_or(-1, ref_id);
        let description = format!("Remove animation effect: {controller_id}");
        if seq.name == PROPERTY_CONTROLLERS_SEQUENCE && target >= 0 {
            ctx.run_snapshot(&nif_id, &description, |nif| remove_standalone_controller(nif, target as usize, controller_id), Result::is_ok);
        } else if let Ok(seq_block) = usize::try_from(seq.block_id) {
            ctx.run_snapshot(&nif_id, &description, |nif| remove_sequence_controller(nif, seq_block, controller_id), Result::is_ok);
        } else {
            return;
        }
        self.after_authoring_mutation(ctx, coord);
    }

    fn after_authoring_mutation(&mut self, ctx: &mut PanelCtx, coord: &mut AnimationCoordinator) {
        let nif_id = ctx.registry.active_id.clone();
        rescan(ctx, &nif_id);
        let Some(seq) = &self.sequence else { return };
        if seq.name == PROPERTY_CONTROLLERS_SEQUENCE {
            if active_manager(ctx.registry).is_none_or(|m| m.property_channels().is_empty()) {
                self.sequence = Some(EditableSequence::empty(PROPERTY_CONTROLLERS_SEQUENCE, 0.001));
                (self.selected_channel, self.selected_key) = (None, None);
                self.plot_cache.clear();
            } else {
                self.load_property_controllers(ctx, coord);
            }
        } else if let Ok(id) = usize::try_from(seq.block_id) {
            self.load_sequence(ctx, coord, id);
        }
    }

    fn transport_state(&self, registry: &EditorRegistry, name: &str) -> (bool, bool) {
        if name == PARTICLE_PREVIEW_SEQUENCE {
            let runtimes: Vec<_> = registry.all_sessions().into_iter().filter_map(|s| s.extra.particles()).filter(|r| r.has_particles()).collect();
            if runtimes.iter().any(|r| r.is_paused()) {
                return (false, true);
            }
            if runtimes.iter().any(|r| r.is_playing()) {
                return (true, false);
            }
            if !runtimes.is_empty() {
                return (false, false);
            }
        }
        active_manager(registry).map_or((false, false), |m| (m.is_playing(), m.is_paused() && m.current_sequence().is_some()))
    }

    fn apply_playhead_time(&mut self, ctx: &mut PanelCtx, coord: &mut AnimationCoordinator, t: f64) {
        let Some(seq) = &self.sequence else { return };
        self.playhead = t.clamp(seq.start_time, seq.stop_time.max(seq.start_time));
        coord.select(ctx.registry, &seq.name);
        coord.set_time(ctx.registry, self.playhead);
    }

    fn select_sequence_by_name(&mut self, ctx: &mut PanelCtx, coord: &mut AnimationCoordinator, name: &str) {
        self.open_for_sequence_name(ctx, coord, name, false);
        if let Some(start) = self.sequence.as_ref().filter(|s| s.name == name).map(|s| s.start_time) {
            coord.select(ctx.registry, name);
            self.apply_playhead_time(ctx, coord, start);
        }
    }

    pub fn draw(&mut self, ui: &Ui, plot: &PlotUi, ctx: &mut PanelCtx, coord: &mut AnimationCoordinator) {
        self.scrub_active = false;
        let current = active_manager(ctx.registry).and_then(|m| Some((m.current_sequence()?.name.clone(), m.current_time())));
        if let (Some(seq), Some((name, time))) = (&self.sequence, current) {
            if name == seq.name {
                self.playhead = time;
            } else {
                self.open_for_sequence_name(ctx, coord, &name, false);
            }
        }

        let names: Vec<String> = coord.get_all_sequences(ctx.registry).into_keys().collect();
        if self.sequence.as_ref().is_some_and(|s| !names.contains(&s.name)) {
            self.sequence = None;
        }
        if self.sequence.is_none() {
            match names.first() {
                Some(first) => self.open_for_sequence_name(ctx, coord, first, false),
                None => {
                    ui.text_disabled("No animations found.");
                    return;
                }
            }
            if self.sequence.is_none() {
                return;
            }
        }

        self.draw_sequence_nav(ui, ctx, coord, &names);
        self.draw_transport(ui, ctx, coord);
        self.draw_sound_events(ui, ctx);
        if let Some(_bar) = ui.tab_bar("##animation_editor_tabs") {
            if let Some(_tab) = ui.tab_item("Effects") {
                self.draw_effects_view(ui, ctx, coord);
            }
            if let Some(_tab) = ui.tab_item("Animation Curves") {
                self.draw_curve_editor(ui, plot, ctx, coord);
            }
        }
    }

    fn nav_button(ui: &Ui, label: &str, tip: &str, enabled: bool, active: bool) -> bool {
        let _color = active.then(|| ui.push_style_color(StyleColor::Button, semantic_color(ui, "accent")));
        let clicked = {
            let _disabled = ui.begin_disabled_with_cond(!enabled);
            ui.button_with_size(label, [scaled(ui, 30.0), 0.0])
        };
        tooltip(ui, tip);
        clicked && enabled
    }

    fn draw_sequence_nav(&mut self, ui: &Ui, ctx: &mut PanelCtx, coord: &mut AnimationCoordinator, names: &[String]) {
        if names.is_empty() {
            return;
        }
        let cur_name = self.sequence.as_ref().map_or_else(|| names[0].clone(), |s| s.name.clone());
        let cur = names.iter().position(|n| *n == cur_name).unwrap_or(0);
        let (playing, paused) = self.transport_state(ctx.registry, &cur_name);

        if Self::nav_button(ui, "<##seq_prev", "Previous animation", cur > 0, false) {
            self.select_sequence_by_name(ctx, coord, &names[cur - 1]);
        }
        ui.same_line();
        ui.set_next_item_width((ui.content_region_avail()[0] - scaled(ui, 285.0)).clamp(scaled(ui, 120.0), scaled(ui, 240.0)));
        let mut picked = cur;
        if ui.combo_simple_string("##seq_nav", &mut picked, names) && picked != cur {
            self.select_sequence_by_name(ctx, coord, &names[picked]);
        }
        ui.same_line();
        if Self::nav_button(ui, ">##seq_next", "Next animation", cur + 1 < names.len(), false) {
            self.select_sequence_by_name(ctx, coord, &names[cur + 1]);
        }
        ui.same_line();
        ui.text_disabled(format!("{}/{}", cur + 1, names.len()));
        ui.same_line();
        ui.text("|");
        ui.same_line();

        if Self::nav_button(ui, if playing { "\u{f04c} ##anim_play_pause" } else { "\u{f04b} ##anim_play_pause" }, "Play / pause animation", !cur_name.is_empty(), false) {
            if playing {
                coord.pause(ctx.registry);
            } else if paused {
                coord.resume(ctx.registry);
            } else {
                coord.play(ctx.registry, &cur_name);
            }
        }
        ui.same_line();
        if Self::nav_button(ui, "\u{f04d} ##anim_stop", "Stop animation", true, false) {
            coord.stop(ctx.registry);
            if let Some(seq) = &self.sequence {
                self.playhead = seq.start_time;
            }
        }
        ui.same_line();
        let mgr = active_manager(ctx.registry);
        let (has_mgr, muted, looping, speed) = mgr.map_or((false, false, false, 1.0), |m| (true, m.sound_muted, m.loop_playback, m.speed()));
        if Self::nav_button(ui, if muted { "\u{f6a9} ##anim_mute" } else { "\u{f028} ##anim_mute" }, "Mute animation sounds", has_mgr, muted) {
            for_each_manager(ctx.registry, |m| m.sound_muted = !muted);
        }
        ui.same_line();
        if Self::nav_button(ui, "\u{f363} ##anim_loop", "Toggle loop", true, looping) {
            for_each_manager(ctx.registry, |m| m.loop_playback = !looping);
        }
        ui.same_line();
        let mut new_speed = None;
        if Self::nav_button(ui, "-##anim_speed_down", "Slow down", has_mgr, false) {
            new_speed = Some(speed - 0.25);
        }
        ui.same_line();
        if ui.button_with_size(format!("{speed:.2}x##anim_speed_reset"), [scaled(ui, 54.0), 0.0]) {
            new_speed = Some(1.0);
        }
        tooltip(ui, "Reset speed to 1.00x");
        ui.same_line();
        if Self::nav_button(ui, "+##anim_speed_up", "Speed up", has_mgr, false) {
            new_speed = Some(speed + 0.25);
        }
        if let Some(s) = new_speed {
            for_each_manager(ctx.registry, |m| m.set_speed(s.clamp(0.1, 5.0)));
        }
        if playing || paused {
            ui.same_line();
            if playing { ui.text_colored(semantic_color(ui, "success"), "Playing") } else { ui.text_colored(semantic_color(ui, "warning"), "Paused") }
        }
    }

    fn draw_transport(&mut self, ui: &Ui, ctx: &mut PanelCtx, coord: &mut AnimationCoordinator) {
        let Some(seq) = &self.sequence else { return };
        let (start, stop) = (seq.start_time, seq.stop_time);
        let (playing, _) = self.transport_state(ctx.registry, &seq.name);
        let safe = [start, stop].iter().all(|v| v.is_finite() && !is_nif_float_sentinel(*v) && v.abs() < SLIDER_ABS_LIMIT);
        ui.text_disabled("Time");
        ui.same_line();
        if !safe {
            ui.text_disabled(format!("{}/{}s", format_effect_channel_range_value(self.playhead), format_effect_channel_range_value(stop)));
            ui.separator();
            return;
        }
        let mut t = self.playhead.clamp(start, stop.max(start));
        let changed = {
            let _disabled = ui.begin_disabled_with_cond(stop - start <= 0.0);
            ui.set_next_item_width((ui.content_region_avail()[0] - scaled(ui, 110.0)).max(scaled(ui, 120.0)));
            let changed = ui.slider_config("##anim_time", start, stop).display_format(fmt("%.3f")).build(&mut t);
            self.scrub_active |= ui.is_item_active();
            changed
        };
        if changed {
            if playing {
                coord.pause(ctx.registry);
            }
            self.apply_playhead_time(ctx, coord, t);
        }
        ui.same_line();
        ui.text_disabled(format!("{:.3}/{stop:.3}s", self.playhead));
        ui.separator();
    }

    fn draw_sound_events(&mut self, ui: &Ui, ctx: &mut PanelCtx) {
        let Some(seq) = &mut self.sequence else { return };
        if seq.name == PROPERTY_CONTROLLERS_SEQUENCE {
            return;
        }
        if !ui.collapsing_header(format!("Sound Events ({})###sound_events", seq.sound_events.len()), TreeNodeFlags::DEFAULT_OPEN) {
            return;
        }
        let has_text_keys = seq.text_keys_block_id >= 0;
        if !has_text_keys {
            ui.text_disabled("No NiTextKeyExtraData block on this sequence.");
        }
        ui.same_line();
        let mut changed = {
            let _disabled = ui.begin_disabled_with_cond(!has_text_keys);
            ui.small_button("Add @ Playhead##add_sound")
        };
        if changed {
            let time = self.playhead.clamp(seq.start_time, seq.stop_time.max(seq.start_time));
            seq.sound_events.push(EditableSoundEvent { time, cue: "NewSoundDescriptor".into(), source_key_index: -1 });
        }
        if has_text_keys && seq.sound_events.is_empty() {
            ui.text_disabled("No sound cues.");
            ui.separator();
            return;
        }
        let flags = stretch(TableFlags::BORDERS_INNER_H | TableFlags::ROW_BG | TableFlags::RESIZABLE);
        let mut delete = None;
        if let Some(_table) = ui.begin_table_with_flags("##sound_events", 3, flags) {
            ui.table_setup_column_fixed_width("Time", TableColumnFlags::NONE, scaled(ui, 128.0));
            ui.table_setup_column("Cue", TableColumnFlags::NONE, Some(TableColumnWidth::Stretch(1.0)));
            ui.table_setup_column_fixed_width("Actions", TableColumnFlags::NONE, scaled(ui, 78.0));
            ui.table_headers_row();
            let (start, stop) = (seq.start_time, seq.stop_time.max(seq.start_time));
            for (i, event) in seq.sound_events.iter_mut().enumerate() {
                let _id = ui.push_id(i as i32);
                ui.table_next_row();
                ui.table_next_column();
                ui.set_next_item_width(-1.0);
                let mut time = event.time;
                let changed_t = ui.input_double_config("##time").step(0.01).step_fast(0.1).display_format(fmt("%.5f")).build(&mut time);
                ui.table_next_column();
                ui.set_next_item_width(-1.0);
                let mut cue = event.cue.clone();
                let changed_cue = ui.input_text("##cue", &mut cue).build();
                ui.table_next_column();
                if ui.small_button(">##play") {
                    ctx.actions.push(EditorAction::PlaySoundCue(event.cue.clone()));
                }
                tooltip(ui, "Preview sound");
                ui.same_line();
                if ui.small_button("X##remove") {
                    delete = Some(i);
                }
                tooltip(ui, "Remove sound event");
                if changed_t || changed_cue {
                    event.time = time.clamp(start, stop);
                    event.cue = cue.trim().to_owned();
                    changed = true;
                }
            }
        }
        seq.sound_events.sort_by(|a, b| a.time.total_cmp(&b.time));
        if let Some(i) = delete {
            seq.sound_events.remove(i);
            changed |= has_text_keys;
        }
        if changed {
            self.write_back_sound_events(ctx);
        }
        ui.separator();
    }

    fn draw_add_effect_menu(&mut self, ui: &Ui, ctx: &mut PanelCtx, coord: &mut AnimationCoordinator) {
        let link = link_context(self.sequence.as_ref());
        let selected_block = ctx.selection.block_id.filter(|_| ctx.selection.nif_id.as_deref() == Some(ctx.registry.active_id.as_str())).unwrap_or(-1);
        let (Some(seq), Some(nif)) = (&self.sequence, ctx.nif(&ctx.registry.active_id)) else { return };
        let effect_target = selected_effect_target_id(nif, seq, self.selected_channel, selected_block);
        let mut add = None;
        if effect_target < 0 {
            ui.text_disabled("Select a BSEffectShaderProperty or shape for shader effects.");
        } else {
            for (label, template_id) in FRIENDLY_EFFECTS {
                if ui.menu_item(label) {
                    add = Some((effect_target, template_id.to_owned()));
                }
            }
        }
        if let Some(_menu) = ui.begin_menu("Advanced Controller") {
            let registry = build_controller_registry();
            for template in build_controller_templates(&registry) {
                if template.friendly || !template.authorable {
                    continue;
                }
                let entry = &registry[&template.chain_specs[0].controller_type];
                if !advanced_effect_template_rejection(entry, link).is_empty() {
                    continue;
                }
                let target = if matches!(entry.target_kind, "effect_shader_property" | "shader_property") && effect_target >= 0 {
                    effect_target
                } else {
                    selected_controller_target_id(nif, seq, self.selected_channel, selected_block, entry.target_kind)
                };
                if target >= 0 && ui.menu_item(&template.display_name) {
                    add = Some((target, template.template_id.clone()));
                }
            }
        }
        if let Some((target, template_id)) = add {
            self.add_effect(ctx, coord, target, &template_id, link);
        }
    }

    fn draw_effects_view(&mut self, ui: &Ui, ctx: &mut PanelCtx, coord: &mut AnimationCoordinator) {
        if self.sequence.is_none() {
            return;
        }
        if ui.button("+ Effect") {
            ui.open_popup("##add_effect_popup");
        }
        if let Some(_popup) = ui.begin_popup("##add_effect_popup") {
            self.draw_add_effect_menu(ui, ctx, coord);
        }
        let Some(seq) = &self.sequence else { return };
        let stacks = build_effect_stacks(&seq.name, &seq.channels);
        if stacks.is_empty() {
            ui.text_disabled("No editable non-particle effect channels in this sequence.");
            return;
        }
        ui.text_disabled("Driver / Target / Effect / Timing / Output");
        ui.separator();
        for (i, stack) in stacks.iter().enumerate() {
            self.draw_effect_stack(ui, ctx, coord, i, stack);
        }
    }

    fn draw_effect_stack(&mut self, ui: &Ui, ctx: &mut PanelCtx, coord: &mut AnimationCoordinator, index: usize, stack: &EffectStack) {
        let Some(_node) = ui.tree_node_config(format!("{}##effect_stack_{index}", stack.effect_type)).default_open(index == 0).push() else { return };
        if let Some(_table) = ui.begin_table_with_flags(format!("##effect_stack_meta_{index}"), 2, stretch(TableFlags::NONE)) {
            for (label, value) in [("Driver", stack.driver), ("Target", stack.target_label.as_str()), ("Timing", stack.timing), ("Output", stack.output_label.as_str())] {
                ui.table_next_row();
                ui.table_next_column();
                ui.text_disabled(label);
                ui.table_next_column();
                ui.text(value);
            }
        }
        self.draw_effect_channel_controls(ui, ctx, index, stack);
        let controller = stack.channels.first().and_then(|s| self.sequence.as_ref()?.channels.get(s.channel_index)).and_then(|c| usize::try_from(c.controller_block_id).ok());
        if let Some(controller) = controller
            && ui.small_button(format!("Remove##remove_effect_{controller}"))
        {
            self.remove_effect(ctx, coord, controller);
        }
    }

    fn draw_effect_channel_controls(&mut self, ui: &Ui, ctx: &mut PanelCtx, index: usize, stack: &EffectStack) {
        let flags = stretch(TableFlags::BORDERS_INNER_H | TableFlags::ROW_BG);
        let Some(_table) = ui.begin_table_with_flags(format!("##effect_channels_{index}"), 4, flags) else { return };
        ui.table_setup_column("Target", TableColumnFlags::NONE, Some(TableColumnWidth::Stretch(1.1)));
        ui.table_setup_column("Control", TableColumnFlags::NONE, Some(TableColumnWidth::Stretch(1.0)));
        ui.table_setup_column("Value", TableColumnFlags::NONE, Some(TableColumnWidth::Stretch(1.4)));
        ui.table_setup_column_fixed_width("Action", TableColumnFlags::NONE, scaled(ui, 68.0));
        ui.table_headers_row();
        for summary in &stack.channels {
            let i = summary.channel_index;
            let Some(ch) = self.sequence.as_ref().and_then(|s| s.channels.get(i)).cloned() else { continue };
            let _id = ui.push_id(i as i32);
            let (lo, hi) = channel_range(&ch);
            let bounds = effect_channel_slider_bounds(lo, hi, &summary.property_label);
            if ch.controller_block_id >= 0 && !ch.controlled_field.is_empty() {
                Self::row_start(ui, &summary.node_name, "Controller Variable");
                self.draw_controller_variable(ui, ctx, i, &ch, &summary.property_label);
                ui.table_next_column();
            }
            let new_min = Self::effect_slider_row(ui, summary, &format!("{} Min", summary.property_label), lo, bounds, true).map(|v| (v, hi));
            if ui.small_button("Curve") {
                (self.selected_channel, self.selected_key) = (Some(i), None);
            }
            let new_max = Self::effect_slider_row(ui, summary, &format!("{} Max", summary.property_label), hi, bounds, false).map(|v| (lo, v));
            if let Some((min, max)) = new_min.or(new_max) {
                if let Some(seq) = self.sequence.as_mut() {
                    set_channel_range(seq, i, min, max);
                }
                self.rebuild_plot_cache();
                self.write_back_channel(ctx, i);
            }
            if ch.component == "float" && ch.interp_block_id >= 0 {
                Self::row_start(ui, "", "NiFloatData");
                ui.text_disabled(if ch.data_block_id >= 0 { format!("{} keys", ch.keys.len()) } else { "Inline value".to_owned() });
                ui.same_line_with_spacing(0.0, scaled(ui, 12.0));
                let ramp = ui.small_button("Ramp");
                ui.same_line_with_spacing(0.0, scaled(ui, 6.0));
                let pulse = ui.small_button("Pulse");
                ui.table_next_column();
                if let Some(shape) = ramp.then_some(EffectShape::Ramp).or(pulse.then_some(EffectShape::Pulse))
                    && self.sequence.as_mut().is_some_and(|s| apply_effect_shape(s, i, shape))
                {
                    (self.selected_channel, self.selected_key) = (Some(i), None);
                    self.rebuild_plot_cache();
                    self.write_back_channel(ctx, i);
                }
            }
            if ch.controller_block_id >= 0 {
                let mut timing = [ch.start_time, ch.stop_time, ch.frequency, ch.phase];
                let mut changed = false;
                for (name, value) in TIMING_FIELDS.iter().zip(timing.iter_mut()) {
                    Self::row_start(ui, "", name);
                    match float_field_slider_bounds(name, *value) {
                        Some((lo, hi)) => {
                            ui.set_next_item_width(-1.0);
                            let label = format!("##{}", name.to_lowercase().replace(' ', "_"));
                            changed |= ui.slider_config(label, f64::from(lo), f64::from(hi)).display_format(fmt("%.4f")).build(value);
                        }
                        None => ui.text_disabled(format_effect_channel_range_value(*value)),
                    }
                    ui.table_next_column();
                }
                if changed {
                    let [start, stop, frequency, phase] = timing;
                    self.write_back_timing(ctx, i, [start, stop.max(start), frequency.max(0.0), phase]);
                }
            }
        }
    }

    fn row_start(ui: &Ui, target: &str, control: &str) {
        ui.table_next_row();
        ui.table_next_column();
        ui.text(target);
        ui.table_next_column();
        ui.text_disabled(control);
        ui.table_next_column();
    }

    /// A Min/Max row; leaves the cursor in the action column. Returns the new value when edited.
    fn effect_slider_row(ui: &Ui, summary: &EffectChannelSummary, label: &str, value: f64, bounds: Option<(f64, f64)>, first: bool) -> Option<f64> {
        Self::row_start(ui, if first { &summary.node_name } else { "" }, label);
        let mut v = value;
        let changed = match bounds {
            Some((lo, hi)) => {
                ui.set_next_item_width(-1.0);
                ui.slider_config(format!("##range_{}", label.to_lowercase().replace(' ', "_")), lo, hi).display_format(fmt("%.4f")).build(&mut v)
            }
            None => {
                ui.text_disabled(format_effect_channel_range_value(value));
                false
            }
        };
        ui.table_next_column();
        changed.then_some(v)
    }

    fn draw_controller_variable(&mut self, ui: &Ui, ctx: &mut PanelCtx, index: usize, ch: &EditableChannel, fallback: &str) {
        let controller = ctx.nif(&ctx.registry.active_id).and_then(|n| n.get_block(usize::try_from(ch.controller_block_id).ok()?));
        let defs = controller.map(|c| SCHEMA.get_all_fields(&c.type_name)).unwrap_or_default();
        let (Some(controller), Some(e)) = (controller, field_def(&defs, &ch.controlled_field).and_then(|f| SCHEMA.get_enum(f.type_name))) else {
            ui.text(fallback);
            return;
        };
        let current = controller.get_field(&ch.controlled_field).cloned().unwrap_or(NifValue::Null);
        let label = controller_field_display_value(controller, &ch.controlled_field, &current);
        let mut picked = None;
        if let Some(_combo) = ui.begin_combo("##controlled_variable", &label) {
            for opt in e.options {
                let selected = opt.name == label;
                if ui.selectable_config(opt.name).selected(selected).build() && !selected {
                    picked = Some(match &current {
                        NifValue::String(_) | NifValue::Char(_) => NifValue::String(opt.name.to_owned()),
                        other => int_like(other, opt.value),
                    });
                }
                if selected {
                    ui.set_item_default_focus();
                }
            }
        }
        if let Some(value) = picked {
            self.write_back_controller_field(ctx, index, &ch.controlled_field, value);
        }
    }

    fn draw_curve_editor(&mut self, ui: &Ui, plot: &PlotUi, ctx: &mut PanelCtx, coord: &mut AnimationCoordinator) {
        ui.text_disabled("Graph");
        ui.same_line();
        ui.checkbox("Context curves", &mut self.show_context_curves);
        ui.same_line();
        ui.checkbox("Legend", &mut self.show_legend);
        ui.same_line();
        match self.channel() {
            Some(ch) => ui.text_colored(ch.color, format!("Editing: {}", ch.label)),
            None => ui.text_disabled("Select a channel to edit"),
        }
        ui.separator();

        let avail = ui.content_region_avail();
        let channel_w = (avail[0] * 0.34).clamp(scaled(ui, 150.0), scaled(ui, 220.0));
        let plot_h = (avail[1] - scaled(ui, 86.0 + 8.0)).max(scaled(ui, 100.0));
        ui.child_window("##channels").size([channel_w, plot_h]).border(true).build(ui, || self.draw_channel_list(ui));
        ui.same_line();
        ui.child_window("##curves").size([0.0, plot_h]).build(ui, || self.draw_curve_view(ui, plot, ctx, coord));
        ui.separator();
        self.draw_detail_bar(ui, ctx);
    }

    fn draw_channel_list(&mut self, ui: &Ui) {
        let Some(seq) = &mut self.sequence else { return };
        let mut nodes: Vec<(String, Vec<usize>)> = Vec::new();
        for (i, ch) in seq.channels.iter().enumerate() {
            match nodes.iter_mut().find(|(n, _)| *n == ch.node_name) {
                Some((_, list)) => list.push(i),
                None => nodes.push((ch.node_name.clone(), vec![i])),
            }
        }
        let mut visibility_changed = false;
        for (node, indices) in nodes {
            let expanded = self.node_expanded.get(&node).copied().unwrap_or(false);
            let token = ui.tree_node_config(format!("{node}##node")).default_open(expanded).push();
            self.node_expanded.insert(node, token.is_some());
            let Some(_token) = token else { continue };
            for i in indices {
                let ch = &mut seq.channels[i];
                let _id = ui.push_id(i as i32);
                visibility_changed |= ui.checkbox("##visible", &mut ch.visible);
                ui.same_line();
                ui.text_colored(ch.color, "*");
                ui.same_line();
                if ui.selectable_config(format!("{} ({})", component_label(&ch.component), ch.keys.len())).selected(self.selected_channel == Some(i)).build() {
                    (self.selected_channel, self.selected_key) = (Some(i), None);
                }
            }
        }
        if visibility_changed {
            self.rebuild_plot_cache();
        }
    }

    fn draw_curve_view(&mut self, ui: &Ui, plot: &PlotUi, ctx: &mut PanelCtx, coord: &mut AnimationCoordinator) {
        let Some(seq) = &self.sequence else { return };
        if self.channel().is_none() && !seq.channels.is_empty() {
            self.selected_channel = Some(0);
        }
        let avail = ui.content_region_avail();
        let Some(_plot) = plot.begin_plot_with_size("##curves_plot", [avail[0].max(1.0), avail[1].max(1.0)]) else { return };
        plot.setup_axes(Some("Time (s)"), Some("Value"), AxisFlags::NONE, AxisFlags::NONE);
        if seq.stop_time > seq.start_time {
            plot.setup_x_axis_limits(XAxis::X1, seq.start_time, seq.stop_time, PlotCond::Once);
        }
        for (i, ch) in seq.channels.iter().enumerate() {
            let selected = self.selected_channel == Some(i);
            if !ch.visible || (!selected && !self.show_context_curves) {
                continue;
            }
            let Some((xs, ys)) = self.plot_cache.get(&i) else { continue };
            let color = [ch.color[0], ch.color[1], ch.color[2], if selected { 1.0 } else { 0.28 }];
            // Labels starting with "##" stay out of the legend, which hides it when the box is off.
            let label = if self.show_legend { ch.label.clone() } else { format!("##{}", ch.label) };
            LinePlot::new(&label, xs, ys).with_line_color(color).with_line_weight(if selected { 2.4 } else { 1.0 }).plot(plot);
            if self.show_context_curves && !selected && !ch.keys.is_empty() {
                let (kt, kv): (Vec<f64>, Vec<f64>) = ch.keys.iter().map(|k| (k.time, k.value)).unzip();
                ScatterPlot::new(&format!("##{}_keys", ch.label), &kt, &kv).with_marker(Marker::Diamond).with_marker_size(4.0).with_marker_fill_color(color).with_marker_line_color(color).plot(plot);
            }
        }

        let (mut clicked, mut dragged) = (None, None);
        if let Some(ch) = self.channel().filter(|c| c.visible) {
            for (ki, key) in ch.keys.iter().enumerate() {
                let (mut x, mut y) = (key.time, key.value);
                let color = if self.selected_key == Some(ki) { [1.0; 4] } else { ch.color };
                let r = plot.drag_point(DragToolId::new(ki as i32), &mut x, &mut y, color, 5.0, DragToolFlags::NONE);
                if r.clicked {
                    clicked = Some(ki);
                }
                if r.changed {
                    dragged = Some((ki, x, y));
                }
            }
        }
        if let Some(ki) = clicked {
            self.selected_key = Some(ki);
        }
        if let (Some((ki, x, y)), Some(ci)) = (dragged, self.selected_channel) {
            let seq = self.sequence.as_mut().expect("checked above");
            let (start, stop) = (seq.start_time, seq.stop_time.max(seq.start_time));
            let keys = &mut seq.channels[ci].keys;
            let mut key = keys.remove(ki);
            (key.time, key.value) = (x.clamp(start, stop), y);
            let at = keys.partition_point(|k| k.time <= key.time);
            keys.insert(at, key);
            self.selected_key = Some(at);
            self.rebuild_plot_cache();
            self.write_back_channel(ctx, ci);
        }

        let mut t = self.playhead;
        if plot.drag_line_x(DragToolId::new(0), &mut t, [1.0, 0.8, 0.0, 0.9], 2.0, DragToolFlags::NONE).changed {
            self.scrub_active = true;
            self.apply_playhead_time(ctx, coord, t);
        }
        if plot.is_plot_hovered() && ui.is_mouse_clicked(MouseButton::Left) {
            let p = plot.get_plot_mouse_pos(None);
            if let Some((c, k)) = self.sequence.as_ref().and_then(|s| pick_nearest_key(s, p.x, p.y)) {
                (self.selected_channel, self.selected_key) = (Some(c), Some(k));
            }
        }
    }

    fn draw_detail_bar(&mut self, ui: &Ui, ctx: &mut PanelCtx) {
        let Some(seq) = &mut self.sequence else { return };
        let ci = self.selected_channel.filter(|&i| i < seq.channels.len());
        let ki = ci.zip(self.selected_key).filter(|&(c, k)| k < seq.channels[c].keys.len());
        let mut write = false;
        if let Some((c, k)) = ki {
            let (start, stop) = (seq.start_time, seq.stop_time.max(seq.start_time));
            let ch = &mut seq.channels[c];
            ui.text_colored(ch.color, format!("Editing {}", ch.label));
            ui.same_line_with_spacing(0.0, scaled(ui, 20.0));
            let key = &mut ch.keys[k];
            let (mut t, mut v) = (key.time, key.value);
            ui.set_next_item_width(scaled(ui, 80.0));
            let changed_t = ui.input_double_config("Time##key_t").step(0.001).step_fast(0.01).display_format(fmt("%.4f")).build(&mut t);
            ui.same_line();
            ui.set_next_item_width(scaled(ui, 100.0));
            let changed_v = ui.input_double_config("Value##key_v").step(0.01).step_fast(0.1).display_format(fmt("%.4f")).build(&mut v);
            ui.same_line();
            ui.set_next_item_width(scaled(ui, 100.0));
            if let Some(_combo) = ui.begin_combo("Type##key_type", key_type_name(key.key_type).unwrap_or("Unknown")) {
                for kt in [KEY_LINEAR, KEY_QUADRATIC, KEY_TBC, KEY_CONST] {
                    let selected = kt == key.key_type;
                    if ui.selectable_config(key_type_name(kt).unwrap_or_default()).selected(selected).build() {
                        key.key_type = kt;
                    }
                    if selected {
                        ui.set_item_default_focus();
                    }
                }
            }
            if changed_v {
                key.value = v;
            }
            if changed_t {
                let mut moved = ch.keys.remove(k);
                moved.time = t.clamp(start, stop);
                let at = ch.keys.partition_point(|x| x.time <= moved.time);
                ch.keys.insert(at, moved);
                self.selected_key = Some(at);
            }
            write = changed_t || changed_v;
        } else if let Some(ch) = ci.map(|c| &seq.channels[c]) {
            ui.text_colored(ch.color, format!("Editing {}", ch.label));
            ui.same_line();
            ui.text_disabled("Click or drag a key to edit its time/value.");
        } else {
            ui.text_disabled("Select a channel to edit.");
        }

        let add = {
            let _disabled = ui.begin_disabled_with_cond(ci.is_none());
            ui.button("Add Key")
        };
        ui.same_line();
        let delete = {
            let _disabled = ui.begin_disabled_with_cond(ki.is_none());
            ui.button("Delete Key")
        };
        ui.same_line();
        let normalize = ui.button("Normalize Quat");

        let mut target = write.then_some(ci).flatten();
        if let Some(c) = ci {
            if add && let Some(k) = add_key_at(&mut seq.channels[c], self.playhead) {
                (self.selected_key, target) = (Some(k), Some(c));
            }
            if delete && let Some((c, k)) = ki && let Some(next) = delete_key(&mut seq.channels[c], k) {
                (self.selected_key, target) = (Some(next), Some(c));
            }
            if normalize && let Some(i) = normalize_quaternion(seq, c) {
                target = Some(i);
            }
        }
        if let Some(c) = target {
            self.write_back_channel(ctx, c);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::panels::test_support::Harness;

    fn effect_harness() -> (Harness, usize) {
        let mut nif = nif_core::model::NifFile::new("fo4");
        let shape = nif.add_block("BSTriShape", None);
        let shader = nif.add_block("BSEffectShaderProperty", None);
        nif.blocks[shape].set_field("Name", NifValue::String("Screen".into()));
        nif.blocks[shape].set_field("Shader Property", NifValue::Ref(shader as i32));
        nif.blocks[0].set_field("Children", NifValue::Array(vec![NifValue::Ref(shape as i32)]));
        (Harness::new(nif), shader)
    }

    #[test]
    fn friendly_effect_adds_and_removes_as_undo_steps() {
        let (mut h, shader) = effect_harness();
        let mut coord = AnimationCoordinator::default();
        let mut panel = AnimationEditorPanel::default();
        let mut ctx = h.ctx();
        rescan(&mut ctx, "main");
        panel.sequence = Some(EditableSequence::empty(PROPERTY_CONTROLLERS_SEQUENCE, 0.001));
        panel.add_effect(&mut ctx, &mut coord, shader as i64, "glow_pulse", LinkContext::Standalone);
        let seq = panel.sequence().expect("reloaded");
        assert_eq!(seq.channels.len(), 1, "{seq:?}");
        assert_eq!(seq.channels[0].target_property, "EmissiveMultiple");
        let controller = seq.channels[0].controller_block_id as usize;
        assert_eq!(h.undo.undo_len(), 1);

        let mut ctx = h.ctx();
        panel.write_back_timing(&mut ctx, 0, [0.0, 2.0, 1.0, 0.0]);
        assert_eq!(panel.sequence().unwrap().channels[0].stop_time, 2.0);
        panel.remove_effect(&mut ctx, &mut coord, controller);
        assert!(panel.sequence().unwrap().channels.is_empty());
        assert_eq!(h.undo.undo_len(), 3);
    }

    #[test]
    fn sound_events_write_back_reloads_the_sequence() {
        let (nif, seq_id, _) = super::super::model::tests::transform_nif();
        let mut h = Harness::new(nif);
        let mut coord = AnimationCoordinator::default();
        let mut panel = AnimationEditorPanel::default();
        let mut ctx = h.ctx();
        panel.load_sequence(&mut ctx, &mut coord, seq_id);
        assert_eq!(panel.window_title(), "Anim: Idle###Animation Editor");
        panel.sequence.as_mut().unwrap().sound_events[0].cue = "Click".into();
        panel.write_back_sound_events(&mut ctx);
        assert_eq!(panel.sequence().unwrap().sound_events[0].cue, "Click");
        assert_eq!(h.undo.undo_len(), 1);
    }
}
