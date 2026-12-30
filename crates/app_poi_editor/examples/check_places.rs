//! `cargo run -p app_poi_editor --example check_places -- <Data folder> <file.json>...` prints what `check.py` prints.
use std::path::Path;

use app_poi_editor::catalog::{Catalog, MASTER, read_plugin};
use app_poi_editor::check::check;
use app_poi_editor::document::Document;

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut catalog = Catalog::default();
    let started = std::time::Instant::now();
    catalog.add(MASTER, read_plugin(&Path::new(&args[0]).join(MASTER))?);
    eprintln!("catalog: {:?}", started.elapsed());
    let started = std::time::Instant::now();
    for path in &args[1..] {
        let doc = Document::load(Path::new(path))?;
        println!("{}", Path::new(path).file_name().unwrap_or_default().to_string_lossy());
        anyhow::ensure!(Document::parse(&doc.to_text())? == doc, "{path} changes when it is saved");
        for problem in check(&doc, &catalog, |_| None) {
            println!("  {}: {}", if problem.error { "error" } else { "warning" }, problem.text);
        }
    }
    eprintln!("checks: {:?}", started.elapsed());
    Ok(())
}
