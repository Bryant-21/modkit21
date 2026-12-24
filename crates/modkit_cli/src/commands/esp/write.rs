//! `modkit esp` subcommands that write a plugin or a file. Each `run_*` fn is the entry point
//! `esp/mod.rs` routes to; the work lives in the submodules.

mod args;
mod files;
mod io;
mod masters;
mod mod_cmds;
mod placed;
mod raw;
mod records;

use crate::commands::GroupArgs;
use crate::error::CliError;
use crate::output::Ctx;

macro_rules! routes {
    ($($name:ident => $target:path),* $(,)?) => {
        $(pub fn $name(args: &GroupArgs, ctx: &Ctx) -> Result<(), CliError> {
            $target(args, ctx)
        })*
    };
}

routes! {
    run_set_record => records::set_record,
    run_delete_record => records::delete_record,
    run_copy_record => records::copy_record,
    run_copy => records::copy,
    run_merge => records::merge,
    run_set_field => records::set_field,
    run_delete_matching => records::delete_matching,
    run_rename => records::rename,
    run_masters_add => masters::masters_add,
    run_masters_remove => masters::masters_remove,
    run_masters_reorder => masters::masters_reorder,
    run_compact_esl => masters::compact_esl,
    run_clean => masters::clean,
    run_remove_formid_subrecord => raw::remove_formid_subrecord,
    run_repair_term_marker_parameters => raw::repair_term_marker_parameters,
    run_strip_record_subrecords => raw::strip_record_subrecords,
    run_retain_race_subgraphs => raw::retain_race_subgraphs,
    run_disable_quest_autostart => raw::disable_quest_autostart,
    run_strip_distant_lod => raw::strip_distant_lod,
    run_strip_empty_refr_xrgd => raw::strip_empty_refr_xrgd,
    run_strip_cell_achr_pose => raw::strip_cell_achr_pose,
    run_delete_placed_by_base => placed::delete_placed_by_base,
    run_delete_cell_children => placed::delete_cell_children,
    run_export => files::export,
    run_export_authoring => files::export_authoring,
    run_import => files::import,
    run_build_authoring => files::build_authoring,
    run_build => files::build,
    run_new => files::new,
    run_build_mod => mod_cmds::build_mod,
    run_inspect_mod => mod_cmds::inspect_mod,
    run_import_mod => mod_cmds::import_mod,
}
