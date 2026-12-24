use crate::build_info;
use crate::cli::VersionArgs;
use crate::commands::print_help;
use crate::error::CliError;
use crate::workspace;

pub fn run(args: &VersionArgs) -> Result<(), CliError> {
    if args.help {
        return print_help(&["version".into()]);
    }
    if let Some(dir) = args.workspace.as_ref().filter(|d| !d.is_dir()) {
        return Err(CliError::usage(format!(
            "Invalid value for '--workspace': Directory '{}' does not exist.",
            dir.display()
        )));
    }
    println!("modkit {}", build_info::VERSION);
    let root = args.workspace.clone().or_else(workspace::find_project_root);
    if root.is_some_and(|root| build_info::freshness(&root) == "stale") {
        eprintln!("Warning: this modkit.exe differs from the workspace source. Rebuild it; use modkit doctor for details.");
    }
    Ok(())
}
