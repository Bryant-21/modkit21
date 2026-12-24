use crate::catalog;
use crate::cli::CapabilitiesArgs;
use crate::commands::print_help;
use crate::error::CliError;
use crate::output::{Ctx, output};
use serde_json::{Map, Value, json};

pub fn run(args: &CapabilitiesArgs, ctx: &Ctx) -> Result<(), CliError> {
    if args.help {
        return print_help(&["capabilities".into()]);
    }
    let mut rows = catalog::command_catalog().to_vec();
    if let Some(filter) = args.command_filter.as_deref().filter(|f| !f.is_empty()) {
        let path = format!("modkit {}", filter.strip_prefix("modkit ").unwrap_or(filter));
        let prefix = format!("{path} ");
        rows.retain(|row| {
            let command = row["command"].as_str().unwrap_or_default();
            command == path || command.starts_with(&prefix)
        });
        if rows.is_empty() {
            return Err(CliError::failed(format!("Unknown command path: {filter}")));
        }
    }
    let template = catalog::capabilities_data();
    let mut data = Map::new();
    data.insert("contract_version".into(), template["contract_version"].clone());
    data.insert("executable".into(), json!(std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default()));
    data.insert("frozen".into(), json!(true));
    data.insert("games".into(), template["games"].clone());
    data.insert("commands".into(), Value::Array(rows));
    for key in ["report_options", "jsonl", "limitations"] {
        data.insert(key.into(), template[key].clone());
    }
    output(Value::Object(data), ctx, Some("commands"), false, &[])
}
