use dear_app::imgui::{ItemHoveredFlags as HoveredFlags, TableColumnFlags, Ui};
use log::Level;
use ui_kit::widgets::{begin_form, form_row_label, scaled, semantic_color};

use super::deploy::{draw_archive_max_size_field, draw_asset_workers_field, effects_combo, res_combo, tooltip, tooltip_disabled};
use crate::app::ModBuilderApp;
use crate::mod_info::{ModKind, xse_name_for};
use crate::refresh::has_strings_files;
use crate::release_metadata::latest_tracked_version;

const NEEDS_CK: &str = "requires Creation Kit.\nSet the Fallout 4 path in Settings → Paths.";

/// `(errors, warnings)` in the release log.
pub fn log_counts(log: &[(Level, String)]) -> (usize, usize) {
    (log.iter().filter(|(l, _)| *l == Level::Error).count(), log.iter().filter(|(l, _)| *l == Level::Warn).count())
}

fn draw_options(app: &mut ModBuilderApp, ui: &Ui, has_strings: bool) {
    let is_fo4 = app.mod_game() == "fo4";
    let previs_enabled = is_fo4 && app.has_creation_kit();
    let ms = &mut app.ms;
    ui.checkbox("Localize", &mut ms.release_localize);
    tooltip(
        ui,
        if has_strings {
            "Include Strings/ files in the release zip for localized in-game text."
        } else {
            "No Strings/ files yet — enabling this will run Translate first,\nthen include the generated files in the release zip."
        },
    );
    ui.checkbox("Xbox BA2s", &mut ms.release_xbox);
    tooltip(ui, "Create Xbox-format BA2 archives with tiled textures (_xbox suffix).");
    ui.checkbox("PlayStation BA2s", &mut ms.release_ps);
    tooltip(
        ui,
        "Create PlayStation-format BA2 archives (_ps suffix).\nTextures use GNRL archives with ordinary DDS payloads.\n\
         XWM is omitted; FUZ voice files are repacked with companion WAV audio.",
    );
    ui.checkbox("Expanded BA2s", &mut ms.release_expanded_archives);
    tooltip(ui, "Use family archive labels such as Meshes, Sounds, and Scripts.\nOff always produces Main + Textures without size splitting.");
    ui.checkbox("Create XWM", &mut ms.release_create_xwm);
    tooltip(
        ui,
        "Convert non-voice WAV sound effects to XWM format before packaging.\nWAV files with loop points or cue markers are kept as-is.\n\
         PlayStation archives keep the WAV and omit the generated XWM.",
    );
    {
        let _disabled = ui.begin_disabled_with_cond(!is_fo4);
        ui.checkbox("Create LIP/FUZ", &mut ms.release_create_fuz);
        tooltip_disabled(
            ui,
            if is_fo4 {
                "Generate LIP sync + FUZ archives from voice WAVs before packaging.\nRequires dialogue transcript text in YAML responses.\n\
                 PlayStation copies embed WAV audio instead of XWM."
            } else {
                "LIP/FUZ generation is only available for Fallout 4 mods"
            },
        );
    }
    if !is_fo4 {
        ms.release_create_fuz = false;
    }
    let ck_tip = |what: &str, ok: &str| -> String {
        if !is_fo4 {
            format!("{what} is only available for Fallout 4 mods.")
        } else if !previs_enabled {
            format!("{what} {NEEDS_CK}")
        } else {
            ok.to_string()
        }
    };
    {
        let _disabled = ui.begin_disabled_with_cond(!previs_enabled);
        ui.checkbox("PreCombines/PreVis", &mut ms.release_previs);
        if ui.is_item_hovered_with_flags(HoveredFlags::ALLOW_WHEN_DISABLED) {
            ui.set_tooltip(ck_tip(
                "PreVis generation",
                "Generate precombined meshes and previsibility data via Creation Kit.\nThis may take several minutes.",
            ));
        }
        ui.checkbox("Generate Anim Data", &mut ms.release_anim_data);
        if ui.is_item_hovered_with_flags(HoveredFlags::ALLOW_WHEN_DISABLED) {
            ui.set_tooltip(ck_tip(
                "Anim data generation",
                "Generate animation info data via Creation Kit (-GenerateAnimInfo).\nOutput goes to data/ inside the mod folder.",
            ));
        }
    }
    if !previs_enabled {
        ms.release_previs = false;
        ms.release_anim_data = false;
    }
}

fn draw_texture_form(app: &mut ModBuilderApp, ui: &Ui) {
    begin_form(ui, "##release_tex", 110.0, || {
        let ms = &mut app.ms;
        res_combo(ui, "PC Max", &mut ms.release_pc_max_res_idx);
        tooltip(ui, "Max texture dimension for PC archives (0 = no resize)");
        effects_combo(ui, "PC Effects", ms.release_pc_max_res_idx, &mut ms.release_pc_effects_max_res_idx);
        tooltip(ui, "Max texture dimension for Textures/Effects in the PC archive.\nUse this to compress effects more than the rest of the texture set.");
        if ms.release_xbox {
            res_combo(ui, "Xbox Max", &mut ms.release_xbox_max_res_idx);
            tooltip(ui, "Max texture dimension for Xbox BA2s (0 = no resize)");
            effects_combo(ui, "Xbox Effects", ms.release_xbox_max_res_idx, &mut ms.release_xbox_effects_max_res_idx);
            tooltip(ui, "Max texture dimension for Textures/Effects in the Xbox archive.\nUse this to compress Xbox effects more than the rest of the texture set.");
        }
        if ms.release_ps {
            res_combo(ui, "PS Max", &mut ms.release_ps_max_res_idx);
            tooltip(ui, "Max texture dimension for PlayStation BA2s (0 = no resize)");
            effects_combo(ui, "PS Effects", ms.release_ps_max_res_idx, &mut ms.release_ps_effects_max_res_idx);
            tooltip(ui, "Max texture dimension for Textures/Effects in the PlayStation archive.");
        }
        let expanded = app.ms.release_expanded_archives;
        draw_archive_max_size_field(app, ui, expanded);
        draw_asset_workers_field(app, ui);
    });
}

fn draw_release_log(app: &mut ModBuilderApp, ui: &Ui) {
    ui.text("Release Log");
    if app.release_active {
        ui.same_line();
        ui.text_colored(semantic_color(ui, "success"), "(running)");
    }
    if !app.release_log.is_empty() {
        ui.same_line_with_pos(ui.content_region_avail()[0] - scaled(ui, 50.0));
        if ui.button("Clear##release_log") {
            app.release_log.clear();
        }
    }
    let (errors, warnings) = log_counts(&app.release_log);
    if errors > 0 {
        ui.text_colored(semantic_color(ui, "error"), format!("{errors} error(s)"));
        ui.same_line();
    }
    if warnings > 0 {
        ui.text_colored(semantic_color(ui, "warning"), format!("{warnings} warning(s)"));
    }
    ui.child_window("release_log_scroll").size([0.0, 0.0]).build(ui, || {
        if app.release_log.is_empty() {
            ui.text_disabled("Click 'Package Release' to start. Output will appear here.");
            return;
        }
        for (level, text) in &app.release_log {
            match level {
                Level::Error => ui.text_colored(semantic_color(ui, "error"), format!("[ERROR] {text}")),
                Level::Warn => ui.text_colored(semantic_color(ui, "warning"), format!("[WARN]  {text}")),
                Level::Info => ui.text(text),
                _ => ui.text_disabled(text),
            }
        }
        if ui.scroll_y() >= ui.scroll_max_y() - 10.0 {
            ui.set_scroll_here_y(1.0);
        }
    });
}

pub fn draw(app: &mut ModBuilderApp, ui: &Ui) {
    let kind = app.selected_kind();
    let before = app.ms.clone();
    if kind == ModKind::Xse {
        let xse = xse_name_for(&app.mods_dir.join(app.selected_mod()));
        ui.text_disabled(format!("Package the {xse} plugin for distribution: sets its version, builds it, and zips it"));
        ui.text_disabled("with a public-symbols PDB (no local paths), its loose files and compiled scripts.");
    } else {
        ui.text_disabled("Package the mod for distribution. Creates a release zip containing the .esp,");
        ui.text_disabled("BA2 archives, and any checked options below.");
    }
    if kind == ModKind::Combined {
        ui.text_disabled("The extender plugin's version is set, and it is built and shipped with its public-symbols PDB.");
    }
    ui.spacing();

    let mod_dir = app.selected_mod_dir();
    let tracked = mod_dir.as_ref().map(|d| latest_tracked_version(&d.join("release"))).unwrap_or_default();
    let has_strings = mod_dir.as_ref().is_some_and(|d| has_strings_files(d));
    let has_patches = kind != ModKind::Xse && mod_dir.as_ref().is_some_and(|d| d.join("patches").is_dir());

    if kind != ModKind::Xse {
        if let Some(_table) = ui.begin_table("##release_split", 2) {
            ui.table_setup_column_stretch_weight("Opts", TableColumnFlags::NONE, 1.0);
            ui.table_setup_column_fixed_width("Tex", TableColumnFlags::NONE, scaled(ui, 360.0));
            ui.table_next_row();
            ui.table_set_column_index(0);
            draw_options(app, ui, has_strings);
            ui.table_set_column_index(1);
            draw_texture_form(app, ui);
        }
        ui.separator();
    }

    let mut include_markdown = !app.ms.release_omit_markdown;
    if ui.checkbox("Include release notes (.md) in the zip", &mut include_markdown) {
        app.ms.release_omit_markdown = !include_markdown;
    }
    tooltip(ui, "RELEASE_NOTES.md, Release Notes - <version>.md and CHANGELOG.md.\nThey are written to the release folder either way.");

    if has_patches {
        ui.checkbox("One zip per patch", &mut app.ms.release_per_patch);
        tooltip(
            ui,
            "<patch>-<version>.zip for each plugin under patches/: its plugin, its archives and the loose files named for it.\n\
             Files of no patch go in the main plugin's zip, or in every patch's zip when the mod has no main plugin.",
        );
    }

    let current = if app.current_mod_version.is_empty() { "none" } else { &app.current_mod_version };
    ui.text_disabled(format!("Current mod version: {current}"));
    ui.text_disabled(format!("Tracked release version: {}", if tracked.is_empty() { "none" } else { &tracked }));
    begin_form(ui, "##release_meta", 110.0, || {
        form_row_label(ui, "Release Version");
        ui.set_next_item_width(-1.0);
        ui.input_text("##Release Version", &mut app.release_version).build();
        if kind.has_xse() {
            tooltip(
                ui,
                "Written to the plugin's xmake set_version() or Version.h (and .version), then committed.\n\
                 Defaults to the current version; blank also releases the current version.",
            );
        } else {
            tooltip(ui, "Optional version label stored in release history and notes.\nLeave blank to keep the release unversioned.");
        }
        form_row_label(ui, "Next Version");
        ui.set_next_item_width(-1.0);
        ui.input_text("##Next Version", &mut app.next_version).build();
        tooltip(ui, "The version the mod moves on to once the release is done.
Leave blank to stay on the released version.");
        form_row_label(ui, "Release Notes");
        ui.input_text_multiline("##release_notes", &mut app.release_notes, [-1.0, scaled(ui, 110.0)]).build();
    });
    ui.separator();

    let enabled = !app.running && !app.mods.is_empty();
    {
        let _disabled = ui.begin_disabled_with_cond(!enabled);
        if ui.button_with_size("Package Release##release", [ui.content_region_avail()[0] / 5.0, 0.0]) {
            app.on_release();
        }
        tooltip_disabled(ui, "Create a distributable zip of the mod");
    }
    ui.same_line();
    {
        let on_nexus = mk_build::nexus::find(app.selected_mod()).is_some();
        let _disabled = ui.begin_disabled_with_cond(!enabled || !on_nexus || !kind.has_xse());
        if ui.button_with_size("Release and Publish##release", [ui.content_region_avail()[0] / 4.0, 0.0]) {
            // A finished job reloads the mod and clears the notes, so they are taken now.
            app.publish_after_release = Some(app.release_notes.trim().to_string());
            app.on_release();
        }
        tooltip_disabled(
            ui,
            if on_nexus {
                "Package the release, then upload it to Nexus as the new main file (the old one archived)\n\
                 and post the Release Notes as the version's changelog. Asks before anything is uploaded."
            } else {
                "This mod has no Nexus page in mk_build::nexus::MODS."
            },
        );
    }

    ui.spacing();
    ui.separator();
    ui.spacing();
    draw_release_log(app, ui);

    if app.ms != before {
        app.save_mod_settings();
    }
}
