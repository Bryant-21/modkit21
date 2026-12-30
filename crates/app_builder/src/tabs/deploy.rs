use dear_app::imgui::{StyleVar, TableColumnFlags, Ui};
use ui_kit::widgets::{begin_form, combo_field, form_row_label, scaled};

use crate::app::ModBuilderApp;
use crate::mod_info::{ModKind, xse_name_for};
use crate::settings::PC_RES_OPTIONS;

pub fn layout(kind: ModKind) -> Vec<&'static str> {
    let xse_only = kind == ModKind::Xse;
    let mut sections = vec!["fo4_install", "Preserve existing XSE settings"];
    if xse_only {
        sections.extend(["xse_note", "deploy_folders"]);
    } else {
        sections.extend(["options:build", "options:archives", "options:textures", "deploy_folders"]);
    }
    sections.push("Deploy|Undeploy");
    if !xse_only {
        sections.push("Deploy Loose Assets|Undeploy Loose");
    }
    if kind.has_xse() {
        sections.push("xse_actions");
    }
    sections.push("Commit to Git|Pull From Git|Checkout from Git");
    sections
}

pub const BUILD_COLUMN: [&str; 6] = ["Skip Build", "Skip Pack", "Skip Compile", "ESP Only", "Skip Validation", "Verified Creation"];
pub const ARCHIVE_COLUMN: [&str; 7] =
    ["Xbox BA2s", "PlayStation BA2s", "Expanded BA2s", "Move BA2s", "FO4 Archive INI", "Include Patches", "BA2 Compression"];
const BA2_CODECS: [&str; 4] = ["Automatic", "Standard", "Starfield LZ4", "Asciim0v Faster Archives"];
pub const TEXTURE_COLUMN: [&str; 8] =
    ["PC Max", "PC Effects", "Xbox Max", "Xbox Effects", "PS Max", "PS Effects", "Archive Max", "Asset Workers"];

pub(crate) use ui_kit::widgets::{tooltip, tooltip as tooltip_disabled};

fn draw_fo4_install_picker(app: &mut ModBuilderApp, ui: &Ui) {
    if app.mod_game() != "fo4" {
        return;
    }
    app.refresh_fo4_install_choices();
    if app.fo4_install_choices.len() < 2 {
        return;
    }
    let labels: Vec<String> = app.fo4_install_choices.iter().map(|c| c.label.clone()).collect();
    let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
    let mut changed = false;
    begin_form(ui, "##deploy_fo4_install", 140.0, || {
        changed = combo_field(ui, "FO4 Install", &labels, &mut app.fo4_install_idx);
        tooltip(
            ui,
            "Which Fallout 4 install to use for build-time game data.\n\
             When Deploy to Folder is off, this is also the deploy target.\n\
             Add more installs in Settings → Paths → Fallout 4.",
        );
    });
    if changed {
        app.refresh_deployed_state();
    }
    ui.spacing();
}

/// Deploy to Folders checkbox and the folder list (+ adds a row, - removes one; the last cannot go).
pub fn draw_deploy_folders(app: &mut ModBuilderApp, ui: &Ui) {
    if ui.checkbox("Deploy to Folders##deploy_mo2", &mut app.ms.deploy_to_mo2) {
        app.save_mod_settings();
        app.refresh_deployed_state();
    }
    if !app.ms.deploy_to_mo2 {
        return;
    }
    let mut folders: Vec<String> =
        std::iter::once(app.ms.mo2_deploy_dir.clone()).chain(app.ms.additional_deploy_dirs.iter().cloned()).collect();
    let (mut edited, mut add, mut remove) = (false, false, None);
    let count = folders.len();
    begin_form(ui, "##deploy_folders", 140.0, || {
        let style = ui.clone_style();
        let button = ui.calc_text_size("+")[0] + style.frame_padding()[0] * 2.0;
        let browse = ui.calc_text_size("Browse…")[0] + style.frame_padding()[0] * 2.0;
        let gap = style.item_spacing()[0];
        for (index, folder) in folders.iter_mut().enumerate() {
            let _id = ui.push_id(&format!("deploy_folder_{index}"));
            form_row_label(ui, &if index == 0 { "Folder".to_string() } else { format!("Folder {}", index + 1) });
            ui.set_next_item_width(-(2.0 * (button + gap) + browse + gap));
            edited |= ui.input_text("##path", folder).build();
            ui.same_line();
            if ui.small_button("Browse…")
                && let Some(path) = ui_kit::dialogs::pick_folder("Select Deploy Folder", folder)
            {
                *folder = path.display().to_string();
                edited = true;
            }
            ui.same_line();
            add |= ui.small_button("+");
            ui.same_line();
            let _disabled = ui.begin_disabled_with_cond(count == 1);
            if ui.small_button("-") {
                remove = Some(index);
            }
        }
    });
    if let Some(index) = remove {
        folders.remove(index);
        edited = true;
    }
    if add {
        folders.push(String::new());
        edited = true;
    }
    if edited {
        app.ms.mo2_deploy_dir = folders.remove(0);
        app.ms.additional_deploy_dirs = folders;
        app.save_mod_settings();
        app.refresh_deployed_state();
    }
}

pub(crate) fn res_combo(ui: &Ui, label: &str, idx: &mut usize) -> bool {
    combo_field(ui, label, &PC_RES_OPTIONS, idx)
}

pub(crate) fn effects_combo(ui: &Ui, label: &str, max_idx: usize, effects: &mut Option<usize>) {
    let mut idx = effects.unwrap_or(max_idx);
    if res_combo(ui, label, &mut idx) {
        *effects = Some(idx);
    }
}

pub fn draw_archive_max_size_field(app: &mut ModBuilderApp, ui: &Ui, enabled: bool) {
    let disabled = ui.begin_disabled_with_cond(!enabled);
    form_row_label(ui, "Archive Max");
    ui.set_next_item_width(-1.0);
    let mut value = app.archive_max_size_gb();
    let input = ui.input_double_config("##Archive Max").step(0.25).step_fast(1.0);
    let changed = input.try_display_format("%.2f").is_ok_and(|input| input.build(&mut value));
    tooltip_disabled(ui, "Maximum expanded BA2/BSA archive size in GiB before splitting.\nOnly applies when Expanded BA2s is enabled.");
    drop(disabled);
    if changed && enabled {
        app.set_archive_max_size_gb(value.max(0.01));
    }
}

pub fn draw_asset_workers_field(app: &mut ModBuilderApp, ui: &Ui) {
    form_row_label(ui, "Asset Workers");
    ui.set_next_item_width(-1.0);
    let mut value = app.asset_workers() as i32;
    if ui.input_int_config("##Asset Workers").step(1).step_fast(4).build(&mut value) {
        app.set_asset_workers(i64::from(value.max(0)));
    }
    tooltip(ui, "Worker count for archive packing and loose asset copying.\n0 = auto. This setting is shared by Deploy and Release.");
}

fn draw_build_column(app: &mut ModBuilderApp, ui: &Ui) {
    let ms = &mut app.ms;
    let rows: [(&str, &mut bool, &str); 5] = [
        (BUILD_COLUMN[0], &mut ms.skip_build, "Use existing .esp without rebuilding"),
        (BUILD_COLUMN[1], &mut ms.skip_pack, "Use existing BA2s without repacking"),
        (BUILD_COLUMN[2], &mut ms.skip_papyrus_compile, "Skip Papyrus (.psc → .pex) compilation; use existing .pex"),
        (BUILD_COLUMN[3], &mut ms.esp_only, "Deploy only the .esp (no BA2 packing)"),
        (BUILD_COLUMN[4], &mut ms.skip_validation, "Skip the validation pass before building the .esp"),
    ];
    for (label, value, tip) in rows {
        ui.checkbox(label, value);
        tooltip(ui, tip);
    }
    let changed = ui.checkbox(BUILD_COLUMN[5], &mut app.ms.verified_creation);
    tooltip(
        ui,
        "Mark this mod as a verified Bethesda Creation.\n\
         Only verified Creations may use game DLCs or base Creation Club\n\
         plugins as masters — unverified mods that do are warned on build.",
    );
    if changed {
        app.save_mod_settings();
        app.refresh_mod_display(true);
    }
}

fn draw_archive_column(app: &mut ModBuilderApp, ui: &Ui) {
    ui.checkbox(ARCHIVE_COLUMN[0], &mut app.ms.xbox);
    tooltip(ui, "Also create Xbox-format BA2 archives (_xbox suffix)");
    ui.checkbox(ARCHIVE_COLUMN[1], &mut app.ms.ps);
    tooltip(ui, "Also create PlayStation-format BA2 archives (_ps suffix).\nXWM is omitted; FUZ voice files are repacked with companion WAV audio.");
    ui.checkbox(ARCHIVE_COLUMN[2], &mut app.ms.expanded_archives);
    tooltip(ui, "Use family archive labels such as Meshes, Sounds, and Scripts.\nOff always produces Main + Textures without size splitting.");
    let mut move_archives = app.move_archives;
    if ui.checkbox(ARCHIVE_COLUMN[3], &mut move_archives) {
        app.set_move_archives(move_archives);
    }
    tooltip(
        ui,
        "Pack generated BA2/BSA archives directly into the deploy target.\n\
         Existing generated archives for this mod are removed from the target first.",
    );
    if app.mod_game() == "fo4" {
        ui.checkbox(ARCHIVE_COLUMN[4], &mut app.ms.update_fo4_archive_ini);
        tooltip(ui, "Register deployed BA2s in Fallout4Custom.ini.\nUse this when FO4 needs explicit archive list entries.");
        let ms = &mut app.ms;
        let mut codec = [ms.lz4_archives, ms.standard_archives, ms.faster_archives]
            .iter()
            .position(|on| *on)
            .map_or(0, |set| [2, 1, 3][set]);
        ui.set_next_item_width(scaled(ui, 190.0));
        if ui.combo_simple_string(ARCHIVE_COLUMN[6], &mut codec, &BA2_CODECS) {
            (ms.standard_archives, ms.lz4_archives, ms.faster_archives) = (codec == 1, codec == 2, codec == 3);
        }
        tooltip(
            ui,
            "Automatic: Faster Archives for a mod that links Fusion Framework, else Standard. Releases too.\n\
             Standard: zlib, readable by every Fallout 4 install.\n\
             Starfield LZ4: Starfield v3 archives. Needs FusionFramework: Deploy turns on [Archives] \
             bStarfieldArchives in its TOML.\n\
             Asciim0v Faster Archives: Fallout 4 archives with LZ4-frame chunks, as Faster Archives repacks them. \
             Read by FusionFramework 4.1.0 and FasterArchives.dll.\n\
             Vanilla FO4 reads neither LZ4 option. Xbox and PlayStation archives are unaffected.",
        );
    }
    ui.checkbox(ARCHIVE_COLUMN[5], &mut app.ms.deploy_patches);
    tooltip(ui, "Also build and deploy all patch plugins from patches/");
}

fn draw_texture_column(app: &mut ModBuilderApp, ui: &Ui) {
    begin_form(ui, "##deploy_tex", 110.0, || {
        let ms = &mut app.ms;
        res_combo(ui, TEXTURE_COLUMN[0], &mut ms.pc_max_res_idx);
        tooltip(ui, "Max texture dimension for PC BA2s (0 = no resize)");
        effects_combo(ui, TEXTURE_COLUMN[1], ms.pc_max_res_idx, &mut ms.pc_effects_max_res_idx);
        tooltip(ui, "Max texture dimension for Textures/Effects in the PC archive.\nUse this to compress effects more than the rest of the texture set.");
        if ms.xbox {
            res_combo(ui, TEXTURE_COLUMN[2], &mut ms.xbox_max_res_idx);
            tooltip(ui, "Max texture dimension for Xbox BA2s (0 = no resize)");
            effects_combo(ui, TEXTURE_COLUMN[3], ms.xbox_max_res_idx, &mut ms.xbox_effects_max_res_idx);
            tooltip(ui, "Max texture dimension for Textures/Effects in the Xbox archive.\nUse this to compress Xbox effects more than the rest of the texture set.");
        }
        if ms.ps {
            res_combo(ui, TEXTURE_COLUMN[4], &mut ms.ps_max_res_idx);
            tooltip(ui, "Max texture dimension for PlayStation BA2s (0 = no resize)");
            effects_combo(ui, TEXTURE_COLUMN[5], ms.ps_max_res_idx, &mut ms.ps_effects_max_res_idx);
            tooltip(ui, "Max texture dimension for Textures/Effects in the PlayStation archive.");
        }
        let expanded = app.ms.expanded_archives;
        draw_archive_max_size_field(app, ui, expanded);
        draw_asset_workers_field(app, ui);
    });
}

/// Equal-width buttons in one row; returns the index pressed.
pub fn button_row(ui: &Ui, labels: &[&str], enabled: &[bool], tooltips: &[&str]) -> Option<usize> {
    let spacing = ui.clone_style().item_spacing()[0];
    let width = (ui.content_region_avail()[0] - spacing * (labels.len() as f32 - 1.0)) / labels.len() as f32;
    let mut pressed = None;
    for (i, label) in labels.iter().enumerate() {
        if i > 0 {
            ui.same_line();
        }
        let _disabled = ui.begin_disabled_with_cond(!enabled.get(i).copied().unwrap_or(true));
        if ui.button_with_size(label, [width, 0.0]) {
            pressed = Some(i);
        }
        if let Some(tip) = tooltips.get(i).filter(|t| !t.is_empty()) {
            tooltip_disabled(ui, tip);
        }
    }
    pressed
}

fn draw_xse_action_row(app: &mut ModBuilderApp, ui: &Ui, suffix: &str) {
    let name = app.selected_mod().to_string();
    let xse = if name.is_empty() { "F4SE" } else { xse_name_for(&app.mods_dir.join(&name)) };
    let has_xmake = app.selected_xse_src_dir().is_some_and(|d| d.join("xmake.lua").is_file());
    let enabled = !app.running && !app.mods.is_empty();
    let staged = if name.is_empty() { String::new() } else { format!("  ·  staged: mods/{name}/{xse}/Plugins/{name}.dll") };
    ui.text_disabled(format!("{xse} debug: build / re-deploy / remove the plugin DLL{staged}"));
    ui.spacing();
    begin_form(ui, "##xse_build_env", 140.0, || {
        form_row_label(ui, "xmake Env");
        ui.set_next_item_width(-1.0);
        ui.input_text("##build_env", &mut app.ms.build_env).hint("KEY=VALUE; KEY2=VALUE2").build();
        tooltip(ui, "Environment variables for this mod's xmake runs (Build DLL and Deploy),\nas KEY=VALUE separated by ;. Example:\nFUSIONFRAMEWORK_DIR=D:/path/to/fusion-framework");
    });
    ui.spacing();
    let labels = [format!("Build DLL (xmake)##{suffix}"), format!("Deploy DLL Only##{suffix}"), format!("Undeploy DLL Only##{suffix}")];
    let build_tip = if has_xmake {
        format!("Build with xmake, then install the DLL\nto mods/<name>/{xse}/Plugins/.")
    } else {
        "No xmake.lua found — cannot build DLL.".to_string()
    };
    let tips = [
        build_tip,
        format!("Copy ONLY the staged {xse}/ tree to game Data/{xse}/.\n(For debug iteration — the regular Deploy button already handles this.)"),
        format!("Remove ONLY the deployed {xse}/ files from game Data/{xse}/.\n(For debug iteration — the regular Undeploy button already handles this.)"),
    ];
    let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
    let tips: Vec<&str> = tips.iter().map(String::as_str).collect();
    match button_row(ui, &labels, &[enabled && has_xmake, enabled, enabled], &tips) {
        Some(0) => app.on_xse_build(),
        Some(1) => app.on_xse_deploy(),
        Some(2) => app.on_xse_undeploy(),
        _ => {}
    }
}

fn draw_options_table(app: &mut ModBuilderApp, ui: &Ui) {
    let Some(_table) = ui.begin_table("##deploy_split", 3) else { return };
    ui.table_setup_column_stretch_weight("Build", TableColumnFlags::NONE, 1.0);
    ui.table_setup_column_stretch_weight("Archives", TableColumnFlags::NONE, 1.0);
    ui.table_setup_column_fixed_width("Tex", TableColumnFlags::NONE, scaled(ui, 360.0));
    ui.table_next_row();
    ui.table_set_column_index(0);
    draw_build_column(app, ui);
    ui.table_set_column_index(1);
    draw_archive_column(app, ui);
    ui.table_set_column_index(2);
    draw_texture_column(app, ui);
}

pub fn draw(app: &mut ModBuilderApp, ui: &Ui) {
    let before = app.ms.clone();
    let kind = app.selected_kind();
    let xse_only = kind == ModKind::Xse;
    let enabled = !app.running && !app.mods.is_empty();
    let style = ui.clone_style();
    for section in layout(kind) {
        match section {
            "fo4_install" => draw_fo4_install_picker(app, ui),
            "Preserve existing XSE settings" => {
                ui.checkbox(section, &mut app.ms.preserve_xse_inis);
                tooltip(ui, "Keep installed script-extender settings files (.toml, .ini). Missing ones and other files are copied normally.");
            }
            "xse_note" => {
                let name = app.selected_mod().to_string();
                let xse = if name.is_empty() { "F4SE" } else { xse_name_for(&app.mods_dir.join(&name)) };
                if name.is_empty() {
                    ui.text_disabled(format!("{xse} plugin (no .esp)."));
                } else {
                    ui.text_disabled(format!("{xse} plugin (no .esp). Deploy copies mods/{name}/{xse}/ → game Data/{xse}/."));
                }
                ui.spacing();
            }
            "deploy_folders" => {
                draw_deploy_folders(app, ui);
                if xse_only {
                    ui.spacing();
                }
                ui.separator();
                if xse_only {
                    ui.spacing();
                }
            }
            "options:build" => draw_options_table(app, ui),
            "options:archives" | "options:textures" => {}
            "Deploy|Undeploy" => {
                let tips = if xse_only {
                    ["Copy plugin DLLs, INIs and loose translation tables to the selected Data target.", "Remove deployed plugin DLL/INI tree from game Data."]
                } else {
                    [
                        "Build + pack archives + copy to game Data.\nAlso copies the loose F4SE/SKSE/SFSE/NVSE/FOSE runtime files, including translation tables.",
                        "Remove mod files from game Data (esp, BA2s, Strings, Meshes, plugin DLL tree).",
                    ]
                };
                let _spacing = ui.push_style_var(StyleVar::ItemSpacing([style.item_spacing()[0], style.item_spacing()[1] * 0.75]));
                match button_row(ui, &["Deploy##deploy", "Undeploy##deploy"], &[enabled, enabled], &tips) {
                    Some(0) => app.on_deploy(),
                    Some(1) => app.on_undeploy(),
                    _ => {}
                }
            }
            "Deploy Loose Assets|Undeploy Loose" => {
                let tips = [
                    "Build + compile, then copy all mod assets to the game\nData folder as loose files (no BA2 packing).\n\
                     Applies PC texture size settings to data/Textures and data/Textures/Effects.\n\
                     Remembers what was deployed via .loose_manifest.json.",
                    "Remove every file listed in .loose_manifest.json\nfrom the game Data folder, then delete the manifest.",
                ];
                match button_row(ui, &["Deploy Loose Assets##deploy_loose", "Undeploy Loose##deploy_loose"], &[enabled, enabled], &tips) {
                    Some(0) => app.on_deploy_loose(),
                    Some(1) => app.on_undeploy_loose(),
                    _ => {}
                }
            }
            "xse_actions" => {
                ui.separator();
                draw_xse_action_row(app, ui, if kind == ModKind::Combined { "combined" } else { "xse" });
            }
            _ => {
                let has_git = app.selected_mod_has_git_repo();
                let tips = if has_git {
                    [
                        "Stage all local changes, create an automatic commit, and push it to origin.",
                        "Pull the latest remote changes into this mod repository (fast-forward only).",
                        "Discard all local tracked and untracked changes in this mod repository.",
                    ]
                } else {
                    ["This mod does not have a local Git repository yet."; 3]
                };
                let labels = ["Commit to Git##deploy", "Pull From Git##deploy", "Checkout from Git##deploy"];
                match button_row(ui, &labels, &[enabled && has_git; 3], &tips) {
                    Some(0) => app.on_git_commit(),
                    Some(1) => app.on_git_pull(),
                    Some(2) => app.on_git_checkout(),
                    _ => {}
                }
            }
        }
    }
    if app.ms != before {
        app.save_mod_settings();
    }
}
