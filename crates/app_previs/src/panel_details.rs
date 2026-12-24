use previs_native::detect::Finding;
use ui_kit::dear_app::imgui::{StyleColor, Ui};

use crate::app::PrevisApp;
use crate::panel_findings::action_color;
use crate::state::action_label;

fn field(ui: &Ui, label: &str, value: &str) {
    ui.text_disabled(format!("{label}:"));
    ui.same_line();
    ui.text_wrapped(value);
}

fn findings(ui: &Ui, findings: &[Finding], key: &str) {
    if findings.is_empty() {
        ui.text_disabled("No findings.");
        return;
    }
    for (index, finding) in findings.iter().enumerate() {
        let id = format!("{key}_{index}");
        let _id = ui.push_id(id.as_str());
        {
            let _color = ui.push_style_color(StyleColor::Text, action_color(ui, finding.action));
            ui.bullet_text(action_label(finding.action));
        }
        ui.indent();
        ui.text_wrapped(&finding.message);
        field(ui, "Rule", finding.code);
        if let Some(blamed) = finding.blamed.as_deref().filter(|b| !b.is_empty()) {
            field(ui, "Caused by", blamed);
        }
        if let Some(record) = finding.record.as_deref().filter(|r| !r.is_empty()) {
            field(ui, "Record", record);
        }
        ui.unindent();
    }
}

pub fn draw(ui: &Ui, app: &mut PrevisApp) {
    let cell = app.selected_cell();
    let cluster = app.cluster(&app.state.selected_cluster);
    if cell.is_none() && cluster.is_none() {
        ui.text_disabled("Select a cell or cluster.");
        return;
    }
    if let Some(cell) = cell {
        ui.text(&cell.form_key);
        if let Some(editor_id) = cell.editor_id.as_deref().filter(|e| !e.is_empty()) {
            ui.text(editor_id);
        }
        // Grid lists print as "Commonwealth [3, -2]".
        let location = if cell.interior {
            "interior".to_string()
        } else {
            let grid = cell.grid.map(|(x, y)| format!("[{x}, {y}]")).unwrap_or_default();
            format!("{} {grid}", cell.world.as_deref().unwrap_or("?"))
        };
        field(ui, "Location", &location);
        field(ui, "Winning plugin", &cell.winning_plugin);
        field(ui, "Changed by mods", if cell.overridden_by_mod { "yes" } else { "no" });
        field(ui, "Previs cluster", cell.cluster.as_deref().unwrap_or("-"));
        ui.separator();
        findings(ui, &cell.findings, "cell");
    }
    if let Some(cluster) = cluster {
        ui.separator();
        ui.text(format!("Previs cluster {}", cluster.form_key));
        field(ui, "Previs owner", cluster.previs_owner.as_deref().unwrap_or("unknown"));
        field(ui, "Members", &cluster.members.join(", "));
        findings(ui, &cluster.findings, "cluster");
    } else if let Some(cluster_key) = cell.and_then(|c| c.cluster.as_deref()) {
        ui.separator();
        ui.text_disabled(format!("Cluster {cluster_key} has no previs findings."));
    }
}
