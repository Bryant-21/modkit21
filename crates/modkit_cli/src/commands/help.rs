//! `modkit help search QUERY`: find a command by the question you need to answer.

use crate::catalog;
use crate::cli::{HelpArgs, HelpSub};
use crate::commands::{print_help, stub};
use crate::error::CliError;
use crate::output::{Ctx, output};
use serde_json::{Value, json};

pub fn run(args: &HelpArgs, ctx: &Ctx) -> Result<(), CliError> {
    match &args.sub {
        None if args.help => print_help(&["help".into()]),
        None => stub("help", &[]),
        Some(HelpSub::Search { help: true, .. }) => print_help(&["help".into(), "search".into()]),
        Some(HelpSub::Search { query: None, .. }) => Err(CliError::usage("Missing argument 'QUERY'.")),
        Some(HelpSub::Search { query: Some(query), .. }) => search(query, ctx),
    }
}

fn search(query: &str, ctx: &Ctx) -> Result<(), CliError> {
    let words: Vec<String> = query.to_lowercase().split_whitespace().map(String::from).collect();
    let matches: Vec<Value> = catalog::command_catalog()
        .iter()
        .filter(|row| {
            let mut corpus = vec![row["command"].as_str().unwrap_or_default(), row["description"].as_str().unwrap_or_default()];
            corpus.extend(
                row["parameters"].as_array().into_iter().flatten().map(|p| p["help"].as_str().unwrap_or_default()),
            );
            let corpus = corpus.join(" ").to_lowercase();
            words.iter().all(|word| corpus.contains(word))
        })
        .cloned()
        .collect();
    output(json!({"query": query, "matches": matches}), ctx, Some("matches"), false, &[])
}
