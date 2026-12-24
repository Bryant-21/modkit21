//! Port of `ui/previs/tests/test_previs_state.py` plus the other `PrevisState` methods.

use app_previs::state::PrevisState;
use previs_native::detect::{Action, CellReport, CheckReport, CheckSummary, ClusterReport, Finding};

fn finding(action: Action, code: &'static str, blamed: &str) -> Finding {
    Finding { action, code, message: "m".into(), blamed: Some(blamed.into()), record: None }
}

fn cell(form_key: &str, editor_id: Option<&str>, world: Option<&str>, winner: &str, action: Option<Action>, findings: Vec<Finding>) -> CellReport {
    CellReport {
        form_key: form_key.into(),
        editor_id: editor_id.map(Into::into),
        world: world.map(Into::into),
        grid: None,
        interior: world.is_none(),
        winning_plugin: winner.into(),
        overridden_by_mod: true,
        cluster: None,
        action,
        findings,
    }
}

fn report() -> CheckReport {
    CheckReport {
        summary: CheckSummary::default(),
        cells: vec![
            cell("000800:Fallout4.esm", Some("Diner"), None, "Mod.esp", Some(Action::RebuildPrecombines),
                 vec![finding(Action::RebuildPrecombines, "game_disables_precombines", "Mod.esp")]),
            cell("000900:Fallout4.esm", Some("Shack"), None, "Fallout4.esm", Some(Action::Warn),
                 vec![finding(Action::Warn, "previs_disabled", "Other.esp")]),
            cell("000A00:Fallout4.esm", None, Some("Commonwealth"), "Mod.esp", None, vec![]),
        ],
        clusters: vec![ClusterReport {
            form_key: "000800:Fallout4.esm".into(),
            world: None,
            grid: None,
            members: vec![],
            previs_owner: None,
            action: Some(Action::RebuildPrevis),
            findings: vec![],
        }],
    }
}

fn keys(state: &PrevisState) -> Vec<String> {
    state.visible_cells().iter().map(|c| c.form_key.clone()).collect()
}

#[test]
fn state_filters_by_action_overrides_and_search() {
    let mut state = PrevisState { report: Some(report()), ..PrevisState::default() };
    assert_eq!(keys(&state), ["000800:Fallout4.esm", "000900:Fallout4.esm"]);
    state.action_filter = [Action::Warn].into();
    assert_eq!(state.visible_cells()[0].editor_id.as_deref(), Some("Shack"));
    assert_eq!(state.visible_cells().len(), 1);
    state.action_filter = [Action::RebuildPrecombines, Action::Warn].into();
    state.show_overridden_only = true;
    assert_eq!(state.visible_cells().len(), 3);
    state.search = "other.esp".into();
    assert_eq!(keys(&state), ["000900:Fallout4.esm"]);
    state.search = "PREVIS_DISABLED ".into();
    assert_eq!(keys(&state), ["000900:Fallout4.esm"], "rule codes match, trimmed and case-insensitive");
    state.search = "commonwealth".into();
    assert_eq!(keys(&state), ["000A00:Fallout4.esm"]);
    state.search.clear();
    assert!(state.visible_clusters().is_empty());
    state.action_filter.insert(Action::RebuildPrevis);
    assert_eq!(state.visible_clusters().len(), 1);
}

#[test]
fn state_default_patch_name_and_against() {
    let mut state = PrevisState::default();
    assert_eq!(state.default_patch_name("ModBox21 Previs Repair.esp"), "ModBox21 Previs Repair.esp");
    state.plugin_type = "esm".into();
    assert_eq!(state.default_patch_name("ModBox21 Previs Repair.esp"), "ModBox21 Previs Repair.esm");
    state.against = vec!["C:/Data/PPF.esm".into(), "  ".into()];
    state.plugin_path = "C:/Data/My Mod.esp".into();
    assert!(state.against_paths().is_empty(), "against only applies to the single-plugin source");
    state.source_kind = "plugin".into();
    assert_eq!(state.against_paths(), ["C:/Data/PPF.esm"]);
    assert_eq!(state.default_patch_name("x.esp"), "My Mod - PPF Patch.esm");
}
