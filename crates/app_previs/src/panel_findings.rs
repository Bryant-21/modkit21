use previs_native::detect::{Action, CheckSummary, Finding};
use ui_kit::dear_app::imgui::{
    ListClipper, SelectableFlags, StyleColor, TableColumnFlags, TableFlags, TableOptions, Ui,
};

use ui_kit::widgets::semantic_color;

use crate::app::PrevisApp;
use crate::state::{ACTIONS, action_label};

pub fn action_color(ui: &Ui, action: Action) -> [f32; 4] {
    let role = match action {
        Action::RebuildPrecombines => "error",
        Action::RebuildPrevis | Action::Fix => "warning",
        Action::Warn => "accent",
        Action::Info => "muted",
    };
    semantic_color(ui, role)
}

fn thousands(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// `_location`: "interior", "<world> x,y", or the world alone.
pub fn location(interior: bool, world: Option<&str>, grid: Option<(i32, i32)>) -> String {
    if interior {
        return "interior".into();
    }
    match grid {
        Some((x, y)) => format!("{} {x},{y}", world.unwrap_or("?")),
        None => world.unwrap_or("interior").into(),
    }
}

pub fn draw(ui: &Ui, app: &mut PrevisApp) {
    let state = &mut app.state;
    let Some(report) = &state.report else {
        ui.text_disabled("Choose a load order and press Check load order.");
        return;
    };
    draw_summary(ui, &report.summary);
    ui.separator();
    for action in ACTIONS {
        let mut enabled = state.action_filter.contains(&action);
        let changed = {
            let _color = ui.push_style_color(StyleColor::Text, action_color(ui, action));
            ui.checkbox(format!("{}##previs_filter_{}", action_label(action), action_key(action)), &mut enabled)
        };
        if changed {
            if enabled {
                state.action_filter.insert(action);
            } else {
                state.action_filter.remove(&action);
            }
        }
        ui.same_line();
    }
    ui.checkbox("Mod-overridden, no findings##previs_filter_overridden", &mut state.show_overridden_only);
    ui.set_next_item_width(-1.0);
    ui.input_text("##previs_search", &mut state.search).hint("Search cell, EditorID, worldspace, plugin or rule").build();

    if let Some(_bar) = ui.tab_bar("##previs_tabs") {
        let cells = state.visible_cells().len();
        if let Some(_tab) = ui.tab_item(format!("Cells ({cells})###previs_tab_cells")) {
            draw_cells(ui, app);
        }
        let state = &app.state;
        let clusters = state.visible_clusters().len();
        if let Some(_tab) = ui.tab_item(format!("Previs clusters ({clusters})###previs_tab_clusters")) {
            draw_clusters(ui, app);
        }
    }
}

fn action_key(action: Action) -> &'static str {
    match action {
        Action::RebuildPrecombines => "rebuild_precombines",
        Action::RebuildPrevis => "rebuild_previs",
        Action::Fix => "fix",
        Action::Warn => "warn",
        Action::Info => "info",
    }
}

fn draw_summary(ui: &Ui, summary: &CheckSummary) {
    ui.text(format!("{} plugins, {} cells checked in {:.1} s", summary.plugins, thousands(summary.cells), summary.seconds));
    ui.text(format!(
        "{} cells changed by mods, {} previs clusters to rebuild",
        thousands(summary.overridden_by_mod),
        summary.clusters_to_rebuild
    ));
    let parts: Vec<String> = ACTIONS
        .iter()
        .filter_map(|a| summary.actions.iter().find(|(x, n)| x == a && *n > 0).map(|(_, n)| format!("{}: {n}", action_label(*a))))
        .collect();
    ui.text(format!("Cells needing work: {}", if parts.is_empty() { "none".to_string() } else { parts.join(", ") }));
    let count = summary.skipped_esl_origin;
    if count > 0 {
        let (noun, verb) = if count == 1 { ("cell", "was") } else { ("cells", "were") };
        ui.text_disabled(format!("{count} {noun} defined in ESL-flagged plugins can't have previsbines and {verb} skipped."));
    }
    if summary.loose_previsbines {
        let _color = ui.push_style_color(StyleColor::Text, action_color(ui, Action::Warn));
        ui.text_wrapped("Loose precombined meshes or tomes were found; their owning plugin is unknown, so ownership checks are less reliable.");
    }
}

fn table_options() -> TableOptions {
    TableOptions::new().flags(TableFlags::RESIZABLE | TableFlags::ROW_BG | TableFlags::SCROLL_Y | TableFlags::BORDERS_INNER_V)
}

fn action_cell(ui: &Ui, action: Option<Action>) {
    match action {
        None => ui.text_disabled("-"),
        Some(a) => {
            let _color = ui.push_style_color(StyleColor::Text, action_color(ui, a));
            ui.text(action_label(a));
        }
    }
}

fn first_message(findings: &[Finding]) -> Option<&str> {
    findings.first().map(|f| f.message.as_str())
}

fn draw_cells(ui: &Ui, app: &mut PrevisApp) {
    let Some(_table) = ui.begin_table_with_flags("##previs_cells", 6, table_options()) else { return };
    ui.table_setup_scroll_freeze(0, 1);
    ui.table_setup_column_fixed_width("Action", TableColumnFlags::NONE, ui.calc_text_size("Rebuild precombines")[0]);
    for name in ["Cell", "EditorID", "Location", "Winning plugin"] {
        ui.table_setup_column(name, TableColumnFlags::NONE, None);
    }
    ui.table_setup_column_stretch_weight("First finding", TableColumnFlags::NONE, 2.0);
    ui.table_headers_row();
    let state = &app.state;
    let cells = state.visible_cells();
    let mut clicked = None;
    let mut clipper = ListClipper::new(cells.len()).begin(ui);
    while clipper.step() {
        for index in clipper.display_range() {
            let cell = cells[index];
            ui.table_next_row();
            ui.table_next_column();
            action_cell(ui, cell.action);
            ui.table_next_column();
            let flags = SelectableFlags::SPAN_ALL_COLUMNS | SelectableFlags::ALLOW_OVERLAP;
            if ui
                .selectable_config(format!("{}##previs_cell_{index}", cell.form_key))
                .selected(state.selected_cell == cell.form_key)
                .flags(flags)
                .build()
            {
                clicked = Some((cell.form_key.clone(), cell.cluster.clone().unwrap_or_default()));
            }
            ui.table_next_column();
            ui.text(cell.editor_id.as_deref().unwrap_or(""));
            ui.table_next_column();
            ui.text(location(cell.interior, cell.world.as_deref(), cell.grid));
            ui.table_next_column();
            ui.text(&cell.winning_plugin);
            ui.table_next_column();
            ui.text(first_message(&cell.findings).unwrap_or("changed by a mod; no findings"));
        }
    }
    drop(clipper);
    if let Some((cell, cluster)) = clicked {
        app.state.selected_cell = cell;
        app.state.selected_cluster = cluster;
    }
}

fn draw_clusters(ui: &Ui, app: &mut PrevisApp) {
    let Some(_table) = ui.begin_table_with_flags("##previs_clusters", 5, table_options()) else { return };
    ui.table_setup_scroll_freeze(0, 1);
    ui.table_setup_column_fixed_width("Action", TableColumnFlags::NONE, ui.calc_text_size("Rebuild precombines")[0]);
    for name in ["Cluster root", "Location", "Previs owner"] {
        ui.table_setup_column(name, TableColumnFlags::NONE, None);
    }
    ui.table_setup_column_stretch_weight("First finding", TableColumnFlags::NONE, 2.0);
    ui.table_headers_row();
    let state = &app.state;
    let clusters = state.visible_clusters();
    let mut clicked = None;
    let mut clipper = ListClipper::new(clusters.len()).begin(ui);
    while clipper.step() {
        for index in clipper.display_range() {
            let cluster = clusters[index];
            ui.table_next_row();
            ui.table_next_column();
            action_cell(ui, cluster.action);
            ui.table_next_column();
            let flags = SelectableFlags::SPAN_ALL_COLUMNS | SelectableFlags::ALLOW_OVERLAP;
            if ui
                .selectable_config(format!("{}##previs_cluster_{index}", cluster.form_key))
                .selected(state.selected_cluster == cluster.form_key)
                .flags(flags)
                .build()
            {
                clicked = Some(cluster.form_key.clone());
            }
            ui.table_next_column();
            // A cluster has no `interior` key.
            ui.text(location(false, cluster.world.as_deref(), cluster.grid));
            ui.table_next_column();
            ui.text(cluster.previs_owner.as_deref().unwrap_or(""));
            ui.table_next_column();
            ui.text(first_message(&cluster.findings).unwrap_or(""));
        }
    }
    drop(clipper);
    if let Some(key) = clicked {
        app.state.selected_cluster = key;
        app.state.selected_cell.clear();
    }
}
