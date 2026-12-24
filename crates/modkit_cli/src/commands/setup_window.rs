//! The `modkit setup` window: default game, mod prefix and per-game install and extracted folders, over `SetupForm`.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use mk_core::settings::ToolkitSettings;
use ui_kit::dear_app::imgui::{Condition, Context, TableFlags, TableOptions, TableSizingPolicy, Ui, WindowFlags};
use ui_kit::dear_app::{AppConfig, Application, EventContext, FrameContext, InitContext, PrepareFrameContext, RunError};
use ui_kit::widgets::{action_button, heading, scaled, status_indicator};
use ui_kit::{dialogs, fonts, screenshot, theme};

use super::setup::SetupForm;

enum Stage {
    ConfirmReopen,
    Form,
    ConfirmInvalid(Vec<&'static str>),
}

struct SetupWindow {
    settings: ToolkitSettings,
    form: SetupForm,
    env_path: PathBuf,
    stage: Stage,
    error: String,
    written: Rc<RefCell<Option<PathBuf>>>,
    done: bool,
}

impl SetupWindow {
    fn new(settings: ToolkitSettings, form: SetupForm, env_path: PathBuf, confirm_reopen: bool) -> Self {
        let stage = if confirm_reopen { Stage::ConfirmReopen } else { Stage::Form };
        Self { settings, form, env_path, stage, error: String::new(), written: Rc::default(), done: false }
    }

    fn init(&self, ctx: &mut Context) {
        let _ = ctx.set_ini_filename(None::<PathBuf>);
        fonts::install(ctx);
        theme::apply(ctx.style_mut(), &theme::get_theme(&self.settings.theme), &theme::ColorOverrides::new(), 1.0);
    }

    fn commit(&mut self) {
        match self.form.save(&mut self.settings, &self.env_path) {
            Ok(()) => {
                *self.written.borrow_mut() = Some(self.env_path.clone());
                self.done = true;
            }
            Err(message) => {
                self.error = message;
                self.stage = Stage::Form;
            }
        }
    }

    fn save_clicked(&mut self) {
        let invalid = self.form.invalid_roots();
        if invalid.is_empty() {
            self.commit();
        } else {
            self.stage = Stage::ConfirmInvalid(invalid);
        }
    }

    fn draw(&mut self, ui: &Ui) {
        let viewport = ui.main_viewport();
        ui.window("ModBox21 CLI Setup##setup")
            .position(viewport.work_pos(), Condition::Always)
            .size(viewport.work_size(), Condition::Always)
            .flags(WindowFlags::NO_DECORATION | WindowFlags::NO_MOVE)
            .build(|| {
                heading(ui, "ModBox21 Setup", 21.0);
                match &self.stage {
                    Stage::ConfirmReopen => self.draw_confirm(ui, "Setup is already complete. Open setup again?".to_owned(), false),
                    Stage::ConfirmInvalid(names) => {
                        let text = format!("These install folders did not validate: {}.\n\nSave anyway?", names.join(", "));
                        self.draw_confirm(ui, text, true);
                    }
                    Stage::Form => self.draw_form(ui),
                }
            });
    }

    fn draw_confirm(&mut self, ui: &Ui, text: String, saving: bool) {
        ui.text_wrapped(&text);
        ui.spacing();
        if action_button(ui, "Yes", true, scaled(ui, 100.0), 0.0, "", true) {
            if saving {
                self.commit();
            } else {
                self.stage = Stage::Form;
            }
        }
        ui.same_line();
        if action_button(ui, "No", false, scaled(ui, 100.0), 0.0, "", true) {
            if saving {
                self.stage = Stage::Form;
            } else {
                self.done = true;
            }
        }
    }

    fn draw_form(&mut self, ui: &Ui) {
        status_indicator(ui, "Configure the CLI once. Setup writes toolkit_settings.json and .env.", "muted");
        ui.spacing();
        let moddable: Vec<&str> = self.form.rows.iter().filter(|r| mk_core::game_profiles::get_profile(r.id).is_some_and(|p| p.is_moddable)).map(|r| r.id).collect();
        let mut selected = moddable.iter().position(|id| *id == self.form.default_game).unwrap_or(0);
        ui.set_next_item_width(scaled(ui, 160.0));
        if ui.combo_simple_string("Default game", &mut selected, &moddable) {
            self.form.default_game = moddable[selected].to_owned();
        }
        ui.same_line();
        ui.set_next_item_width(scaled(ui, 160.0));
        ui.input_text("Mod prefix", &mut self.form.mod_prefix).build();
        ui.spacing();
        ui.text("Game paths");
        let options = TableOptions::new().flags(TableFlags::BORDERS | TableFlags::ROW_BG).sizing_policy(TableSizingPolicy::StretchSame);
        if let Some(_table) = ui.begin_table_with_flags("##setup_games", 3, options) {
            for text in ["Game", "Install folder", "Extracted data"] {
                ui.table_next_column();
                ui.text_disabled(text);
            }
            for row in &mut self.form.rows {
                ui.table_next_row();
                ui.table_next_column();
                ui.checkbox(format!("{}##use_{}", row.display_name, row.id), &mut row.enabled);
                for (column, value) in [("root", &mut row.root), ("extracted", &mut row.extracted)] {
                    ui.table_next_column();
                    ui.set_next_item_width(-scaled(ui, 80.0));
                    ui.input_text(format!("##{column}_{}", row.id), value).build();
                    ui.same_line();
                    if ui.button(format!("Browse##{column}_{}", row.id))
                        && let Some(path) = dialogs::pick_folder("Select folder", value)
                    {
                        *value = path.display().to_string();
                    }
                }
            }
        }
        if !self.error.is_empty() {
            status_indicator(ui, &self.error, "error");
        }
        ui.spacing();
        if action_button(ui, "Save Setup", true, scaled(ui, 140.0), 0.0, "", true) {
            self.save_clicked();
        }
        ui.same_line();
        if action_button(ui, "Cancel", false, scaled(ui, 100.0), 0.0, "", true) {
            self.done = true;
        }
    }
}

impl Application for SetupWindow {
    fn configure_imgui(&mut self, context: &mut InitContext<'_>) -> Result<(), RunError> {
        self.init(context.imgui());
        Ok(())
    }

    fn event(&mut self, context: &mut EventContext<'_>) -> Result<(), RunError> {
        ui_kit::dpi::event(context);
        Ok(())
    }

    fn prepare_frame(&mut self, context: &mut PrepareFrameContext<'_>) -> Result<(), RunError> {
        ui_kit::dpi::prepare_frame(context);
        Ok(())
    }

    fn frame(&mut self, context: &mut FrameContext<'_>) -> Result<(), RunError> {
        self.draw(context.ui());
        if self.done {
            context.request_exit();
        }
        Ok(())
    }
}

/// Opens the window; `Some(env path)` when the user saved, `None` when cancelled.
pub fn run(settings: ToolkitSettings, form: SetupForm, env_path: PathBuf, confirm_reopen: bool) -> Result<Option<PathBuf>, String> {
    let window = SetupWindow::new(settings, form, env_path, confirm_reopen);
    let written = window.written.clone();
    let config = AppConfig { window_title: "ModBox21 CLI Setup".to_owned(), window_size: (900.0, 560.0), ..AppConfig::default() };
    ui_kit::dear_app::run(config, window).map_err(|e| e.to_string())?;
    Ok(written.take())
}

/// Headless render of the first frames to `png`, then the outcome is always "cancelled".
pub fn screenshot(settings: ToolkitSettings, form: SetupForm, env_path: PathBuf, confirm_reopen: bool, png: &Path) -> Result<Option<PathBuf>, String> {
    let mut window = SetupWindow::new(settings, form, env_path, confirm_reopen);
    let mut ctx = Context::create();
    window.init(&mut ctx);
    screenshot::render_png(png, &mut ctx, (900, 560), 12, theme::tokens().background, |ui| window.draw(ui)).map_err(|e| e.to_string())?;
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(dir: &Path, confirm_reopen: bool) -> SetupWindow {
        let settings = ToolkitSettings::from_path(dir.join("variant.json"), dir.join("editor.json"));
        let form = SetupForm::load(&settings, &[], |_| None);
        SetupWindow::new(settings, form, dir.join(".env"), confirm_reopen)
    }

    #[test]
    fn invalid_roots_ask_before_saving_and_yes_writes_both_files() {
        let dir = tempfile::tempdir().unwrap();
        let mut w = window(dir.path(), false);
        w.form.rows.iter_mut().find(|r| r.id == "fo4").unwrap().root = dir.path().join("nowhere").display().to_string();
        w.save_clicked();
        assert!(matches!(w.stage, Stage::ConfirmInvalid(_)) && !dir.path().join(".env").exists());
        w.commit();
        assert!(w.done && w.written.borrow().as_deref() == Some(dir.path().join(".env").as_path()));
        assert!(dir.path().join(".env").is_file() && dir.path().join("shared_settings.json").is_file());
    }
}
