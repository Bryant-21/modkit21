use mk_build::archlist::create_loose_archlist;

use crate::app::ModBuilderApp;

impl ModBuilderApp {
    pub fn on_utils_build_archlist(&mut self) {
        let Some(mod_dir) = self.selected_mod_dir() else { return };
        let name = self.selected_mod().to_string();
        let output = mod_dir.join(format!("{name}.archlist"));
        let description = format!("Building archlist for {name}");
        self.run_fn(
            Box::new(move |emit| {
                emit(&format!("Building archlist for {name}..."));
                match create_loose_archlist(&mod_dir, &output) {
                    Ok(Some(count)) => {
                        emit(&format!("Archlist created: {count} file(s) -> {}", output.display()));
                        Ok(())
                    }
                    _ => Err(format!("Failed to build archlist for {name}")),
                }
            }),
            None,
            &description,
        );
    }
}
