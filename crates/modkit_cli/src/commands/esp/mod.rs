//! `modkit esp`: every leaf subcommand routes to a `run_<name>` fn in `read` (inspection and queries),
//! `write` (anything that writes a plugin or a file) or `check` (validation and audits). A subcommand that is
//! not ported delegates to `stub`, which returns NOT_YET_PORTED with unchanged help and usage errors.

mod check;
mod read;
mod write;

use super::{GroupArgs, stub};
use crate::catalog;
use crate::error::CliError;
use crate::output::Ctx;

pub fn run(args: &GroupArgs, ctx: &Ctx) -> Result<(), CliError> {
    match leaf(&args.args).as_deref() {
        Some("inspect") => read::run_inspect(args, ctx),
        Some("list-records") => read::run_list_records(args, ctx),
        Some("cell-children") => read::run_cell_children(args, ctx),
        Some("quest-dialogue") => read::run_quest_dialogue(args, ctx),
        Some("collect-assets") => read::run_collect_assets(args, ctx),
        Some("search") => read::run_search(args, ctx),
        Some("get-record") => read::run_get_record(args, ctx),
        Some("get-records") => read::run_get_records(args, ctx),
        Some("diff") => read::run_diff(args, ctx),
        Some("header") => read::run_header(args, ctx),
        Some("count") => read::run_count(args, ctx),
        Some("masters list") => read::run_masters_list(args, ctx),
        Some("race-subgraphs") => read::inspect::run_race_subgraphs(args, ctx),
        Some("query") => read::inspect::run_query(args, ctx),
        Some("vmad") => read::inspect::run_vmad(args, ctx),
        Some("explain") => read::inspect::run_explain(args, ctx),
        Some("placed-models") => read::inspect::run_placed_models(args, ctx),
        Some("quest-status") => read::inspect::run_quest_status(args, ctx),
        Some("quest-papyrus") => read::inspect::run_quest_papyrus(args, ctx),
        Some("cell-collision") => read::inspect::run_cell_collision(args, ctx),
        Some("audit-topology") => check::run_audit_topology(args, ctx),
        Some("audit-fnv-quests") => check::run_audit_fnv_quests(args, ctx),
        Some("check-errors") => check::run_check_errors(args, ctx),
        Some("check-runtime-hazards") => check::run_check_runtime_hazards(args, ctx),
        Some("set-record") => write::run_set_record(args, ctx),
        Some("delete-record") => write::run_delete_record(args, ctx),
        Some("copy-record") => write::run_copy_record(args, ctx),
        Some("copy") => write::run_copy(args, ctx),
        Some("merge") => write::run_merge(args, ctx),
        Some("set-field") => write::run_set_field(args, ctx),
        Some("remove-formid-subrecord") => write::run_remove_formid_subrecord(args, ctx),
        Some("repair-term-marker-parameters") => {
            write::run_repair_term_marker_parameters(args, ctx)
        }
        Some("delete-matching") => write::run_delete_matching(args, ctx),
        Some("delete-placed-by-base") => write::run_delete_placed_by_base(args, ctx),
        Some("delete-cell-children") => write::run_delete_cell_children(args, ctx),
        Some("strip-record-subrecords") => write::run_strip_record_subrecords(args, ctx),
        Some("retain-race-subgraphs") => write::run_retain_race_subgraphs(args, ctx),
        Some("disable-quest-autostart") => write::run_disable_quest_autostart(args, ctx),
        Some("strip-distant-lod") => write::run_strip_distant_lod(args, ctx),
        Some("strip-empty-refr-xrgd") => write::run_strip_empty_refr_xrgd(args, ctx),
        Some("strip-cell-achr-pose") => write::run_strip_cell_achr_pose(args, ctx),
        Some("rename") => write::run_rename(args, ctx),
        Some("clean") => write::run_clean(args, ctx),
        Some("compact-esl") => write::run_compact_esl(args, ctx),
        Some("masters add") => write::run_masters_add(args, ctx),
        Some("masters remove") => write::run_masters_remove(args, ctx),
        Some("masters reorder") => write::run_masters_reorder(args, ctx),
        Some("export") => write::run_export(args, ctx),
        Some("export-authoring") => write::run_export_authoring(args, ctx),
        Some("import") => write::run_import(args, ctx),
        Some("build-authoring") => write::run_build_authoring(args, ctx),
        Some("build") => write::run_build(args, ctx),
        Some("new") => write::run_new(args, ctx),
        Some("build-mod") => write::run_build_mod(args, ctx),
        Some("inspect-mod") => write::run_inspect_mod(args, ctx),
        Some("import-mod") => write::run_import_mod(args, ctx),
        _ => stub("esp", &args.args),
    }
}

/// The leaf subcommand path (`"list-records"`, `"masters add"`) that the arguments name, walking
/// the catalog the same way `stub` does. `None` for groups, bare `esp`, or unknown names.
fn leaf(args: &[String]) -> Option<String> {
    let mut path = vec!["esp".to_string()];
    let mut skip_value = false;
    for arg in args.iter().take_while(|a| *a != "--") {
        if std::mem::take(&mut skip_value) {
            continue;
        }
        if arg.starts_with('-') {
            skip_value = matches!(arg.as_str(), "--game" | "--format");
        } else if catalog::has_child(&path, arg) {
            path.push(arg.clone());
        } else {
            break;
        }
    }
    (path.len() > 1 && !catalog::is_group(&path)).then(|| path[1..].join(" "))
}
