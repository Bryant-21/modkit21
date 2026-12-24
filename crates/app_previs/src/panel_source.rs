use previs_native::build::DEFAULT_PATCH_NAME;
use ui_kit::dear_app::imgui::{StyleColor, Ui};
use ui_kit::dialogs::{pick_file, pick_folder};
use ui_kit::widgets::semantic_color;

use crate::app::PrevisApp;
use crate::state::{SOURCE_KINDS, source_label};

const PLUGINS: [(&str, &str); 1] = [("Plugins", "*.esm *.esp *.esl")];
const MASTER_PLUGINS: [(&str, &str); 1] = [("Plugins", "*.esm *.esp")];

use ui_kit::widgets::tooltip;

fn path_text(path: std::path::PathBuf) -> String {
    path.to_string_lossy().into_owned()
}

/// Label, text field and Browse button; edits `value` in place and returns true when Browse was pressed.
fn path_row(ui: &Ui, label: &str, key: &str, value: &mut String) -> bool {
    path_row_committed(ui, label, key, value).0
}

/// `path_row`, plus whether the text field was left after an edit.
fn path_row_committed(ui: &Ui, label: &str, key: &str, value: &mut String) -> (bool, bool) {
    ui.text(label);
    let width = ui.calc_text_size("Browse")[0] + ui.clone_style().frame_padding()[0] * 4.0;
    ui.set_next_item_width(-width);
    ui.input_text(format!("##previs_path_{key}"), value).build();
    let committed = ui.is_item_deactivated_after_edit();
    ui.same_line();
    (ui.button(format!("Browse##previs_browse_{key}")), committed)
}

pub fn draw(ui: &Ui, app: &mut PrevisApp) {
    {
        let _disabled = ui.begin_disabled_with_cond(app.state.running);
        draw_source(ui, app);
        draw_options(ui, app);
    }

    ui.separator();
    {
        let _disabled = ui.begin_disabled_with_cond(app.state.running);
        if ui.button_with_size("Check load order##previs_check", [-1.0, 0.0]) {
            app.start_check();
        }
    }
    let state = &app.state;
    if state.running || !state.progress_msg.is_empty() {
        ui.progress_bar(state.progress_frac).size([-1.0, 0.0]).overlay_text(state.progress_msg.as_str()).build();
    }
    if !state.error_message.is_empty() {
        let _color = ui.push_style_color(StyleColor::Text, semantic_color(ui, "error"));
        ui.text_wrapped(&state.error_message);
    }
    if app.state.report.is_some() {
        draw_generate(ui, app);
    }
    let state = &app.state;
    if !state.load_order_label.is_empty() {
        ui.separator();
        ui.text_wrapped(&state.load_order_label);
        if !state.plugins.is_empty()
            && let Some(_node) = ui.tree_node(format!("{} plugins##previs_plugins", state.plugins.len()))
        {
            for (index, name) in state.plugins.iter().enumerate() {
                ui.text(format!("{index:3}  {name}"));
            }
        }
    }
}

fn draw_source(ui: &Ui, app: &mut PrevisApp) {
    ui.text("Load order");
    for kind in SOURCE_KINDS {
        if ui.radio_button_bool(format!("{}##previs_src_{kind}", source_label(kind)), app.state.source_kind == kind) {
            app.state.source_kind = kind.into();
            if kind == "modbox" && app.state.modbox_profiles.is_empty() {
                app.refresh_modbox_profiles();
            }
        }
    }
    ui.spacing();
    match app.state.source_kind.as_str() {
        "mo2" => {
            let state = &mut app.state;
            if path_row(ui, "Profile folder", "mo2", &mut state.mo2_profile_dir)
                && let Some(p) = pick_folder("MO2 profile (profiles\\<name>)", &state.mo2_profile_dir)
            {
                state.mo2_profile_dir = path_text(p);
            }
            ui.text_disabled("The Fallout 4 folder comes from Settings > Paths,\nor a portable instance's ModOrganizer.ini.");
        }
        "modbox" => {
            let mut shown = if app.state.modbox_library.is_empty() {
                app.default_library.to_string_lossy().into_owned()
            } else {
                app.state.modbox_library.clone()
            };
            // shortcut: profiles re-read when the field is left, not on every keystroke.
            let (browse, mut changed) = path_row_committed(ui, "Library", "modbox", &mut shown);
            if changed {
                app.state.modbox_library = shown;
            }
            if browse && let Some(p) = pick_folder("ModBox21 library", &app.state.modbox_library) {
                app.state.modbox_library = path_text(p);
                changed = true;
            }
            if changed {
                app.refresh_modbox_profiles();
            }
            let state = &mut app.state;
            let names: Vec<&str> = state.modbox_profiles.iter().map(|(_, name)| name.as_str()).collect();
            let mut current = state.modbox_profiles.iter().position(|(id, _)| *id == state.modbox_profile_id).unwrap_or(0);
            if !names.is_empty() && ui.combo_simple_string("Profile##previs_modbox_profile", &mut current, &names) {
                state.modbox_profile_id = state.modbox_profiles[current].0.clone();
            }
            if ui.button("Refresh profiles##previs_modbox_refresh") {
                app.refresh_modbox_profiles();
            }
        }
        _ => {
            let state = &mut app.state;
            if path_row(ui, "Plugin", "plugin", &mut state.plugin_path)
                && let Some(p) = pick_file("Plugin", &PLUGINS, &state.plugin_path)
            {
                state.plugin_path = path_text(p);
            }
            draw_against(ui, app);
        }
    }
}

fn draw_against(ui: &Ui, app: &mut PrevisApp) {
    let state = &mut app.state;
    ui.text("Against (optional)");
    tooltip(
        ui,
        "Plugins the mod is checked against without mastering them, loaded before it: PPF.esm, or another mod.\n\
         A patch then fixes what the mod breaks in them and masters both.",
    );
    let mut remove = None;
    for index in 0..state.against.len() {
        let path = &mut state.against[index];
        if path_row(ui, &format!("Against {}", index + 1), &format!("against_{index}"), path)
            && let Some(p) = pick_file("Plugin to check against", &MASTER_PLUGINS, path)
        {
            *path = path_text(p);
        }
        ui.same_line();
        if ui.button(format!("Remove##previs_against_remove_{index}")) {
            remove = Some(index);
            break;
        }
    }
    if let Some(index) = remove {
        state.against.remove(index);
    }
    if ui.button("Add plugin to check against##previs_against_add")
        && let Some(p) = pick_file("Plugin to check against", &MASTER_PLUGINS, "")
    {
        state.against.push(path_text(p));
    }
}

fn draw_options(ui: &Ui, app: &mut PrevisApp) {
    let state = &mut app.state;
    ui.separator();
    ui.text("Options");
    ui.checkbox("Include base-game conflicts##previs_base", &mut state.include_base_conflicts);
    tooltip(ui, "Also report inconsistencies between Bethesda plugins alone, the way a full PRP-style rebuild would.");
    ui.checkbox("Restore disabled previsbines##previs_restore", &mut state.restore_disabled);
    tooltip(ui, "Treat previs or precombines that a mod deliberately disabled as broken.");
    ui.checkbox("Rebuild for performance##previs_perf", &mut state.unprecombined_enabled);
    tooltip(ui, "Rebuild precombined cells where mods placed at least this many precombinable objects outside the precombines.");
    if state.unprecombined_enabled {
        ui.slider_config("Min references##previs_perf_n", 1, 50).build(&mut state.unprecombined_threshold);
    }
    ui.text("Rebuild");
    if ui.radio_button_bool("Broken cells##previs_scope_broken", state.scope == "broken") {
        state.scope = "broken".into();
    }
    tooltip(ui, "Only cells whose precombines or previs the load order broke. With PPF.esm loaded, that is what your mods changed.");
    if state.source_kind == "plugin" {
        if ui.radio_button_bool("All cells of this plugin##previs_scope_plugin", state.scope == "plugin") {
            state.scope = "plugin".into();
        }
        tooltip(
            ui,
            "Every cell the plugin defines, overrides or places objects in, not only the broken ones.\n\
             Use it to give a mod its own precombines and previs.",
        );
    } else if state.scope == "plugin" {
        state.scope = "broken".into();
    }
    if ui.radio_button_bool("All cells of the load order##previs_scope_all", state.scope == "all") {
        state.scope = "all".into();
    }
    tooltip(
        ui,
        "Every cell, broken or not: a full base such as PPF.esm, built over Fallout4.esm, the DLC and UFO4P.\n\
         Takes as long as a full regeneration.",
    );
}

fn draw_generate(ui: &Ui, app: &mut PrevisApp) {
    ui.separator();
    ui.text("Rebuild");
    let (precombine, seed) = app.rebuild_counts();
    if seed == 0 {
        ui.text_disabled("Nothing to rebuild.");
        return;
    }
    ui.text_wrapped(format!("{precombine} cell(s) get new precombines; {seed} cell(s) get new previs, whole clusters included."));
    let build;
    {
        let _disabled = ui.begin_disabled_with_cond(app.state.running);
        let state = &mut app.state;
        if state.single_plugin() {
            if ui.radio_button_bool("New patch##previs_mode_patch", !state.into_plugin) {
                state.into_plugin = false;
            }
            tooltip(ui, "Write a separate patch plugin loaded after everything else.");
            ui.same_line();
            if ui.radio_button_bool("Into the plugin##previs_mode_plugin", state.into_plugin) {
                state.into_plugin = true;
            }
            tooltip(
                ui,
                "Write a copy of the plugin with its own precombines and previs: the cells keep their data and\n\
                 take the new stamps; its CSG, CDX, meshes and tomes are named after it. The original is not touched.",
            );
        }
        let stamping = state.stamps_plugin();
        if path_row(ui, "Output folder", "output", &mut state.output_dir)
            && let Some(p) = pick_folder("Output folder", &state.output_dir)
        {
            state.output_dir = path_text(p);
        }
        tooltip(
            ui,
            if stamping {
                "The plugin copy and its files go here. Replace the mod's plugin with it."
            } else {
                "The patch, its BA2, CSG and CDX go here. Install the folder as a mod and load the patch last."
            },
        );
        if !stamping {
            if ui.radio_button_bool("ESP##previs_type_esp", state.plugin_type == "esp") {
                state.plugin_type = "esp".into();
            }
            tooltip(ui, "A plain plugin, loaded where you put it after the plugins it patches.");
            ui.same_line();
            if ui.radio_button_bool("ESM##previs_type_esm", state.plugin_type == "esm") {
                state.plugin_type = "esm".into();
            }
            tooltip(
                ui,
                "A master, loaded ahead of every plain ESP. A patch that masters a plain ESP\n\
                 is written as an ESP anyway, since as an ESM it would load before that plugin.",
            );
            ui.text("Patch name");
            ui.set_next_item_width(-1.0);
            let hint = state.default_patch_name(DEFAULT_PATCH_NAME);
            ui.input_text("##previs_patch_name", &mut state.patch_name).hint(hint).build();
        }
        ui.checkbox("Pack meshes and tomes into a BA2##previs_pack", &mut state.pack);
        tooltip(ui, "Off: leave them loose. A plugin that already ships <Name> - Main.ba2 always gets loose files to add to it.");
        ui.checkbox("CK small-object previs cull##previs_small_model_cull", &mut state.small_model_cull);
        tooltip(
            ui,
            "Keep the Creation Kit's 4096-unit previs cull distance on models smaller than 100 units. \
             Off: small precombined parts of larger objects stay visible past 4096 units.",
        );
        let label = if stamping { "Stamp plugin##previs_build" } else { "Build patch##previs_build" };
        build = ui.button_with_size(label, [-1.0, 0.0]);
    }
    if build {
        app.start_build();
    }
    let state = &app.state;
    if let Some(result) = &state.build_result {
        if !result.patch.is_empty() {
            ui.text_wrapped(format!("Wrote {} with {} cell(s).", result.patch, result.cells.len()));
        }
        if !result.added.is_empty() {
            ui.text_wrapped(format!(
                "It now also overrides {} cell(s) its previs clusters need: {}",
                result.added.len(),
                result.added.join(", ")
            ));
        }
        if !result.unchanged.is_empty() {
            let _color = ui.push_style_color(StyleColor::Text, semantic_color(ui, "warning"));
            ui.text_wrapped(format!("{} cell(s) could not be rebuilt and kept what they had.", result.unchanged.len()));
        }
        if let Some(after) = &result.after {
            let parts: Vec<String> = after
                .actions
                .iter()
                .map(|(action, count)| format!("{}: {count}", serde_json::to_value(action).ok().and_then(|v| v.as_str().map(str::to_owned)).unwrap_or_default()))
                .collect();
            ui.text_wrapped(format!(
                "With the patch: {}",
                if parts.is_empty() { "no cells need work".to_string() } else { parts.join(", ") }
            ));
        }
    }
    if !state.build_log.is_empty()
        && let Some(_node) = ui.tree_node(format!("Build log ({})##previs_build_log", state.build_log.len()))
    {
        for line in &state.build_log {
            ui.text_wrapped(line);
        }
    }
}
