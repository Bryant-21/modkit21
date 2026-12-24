pub mod create;
pub mod deploy;
pub mod addon_registry;
pub mod import;
pub mod migrate;
pub mod release;
pub mod utils;

use crate::app::ModBuilderApp;
use dear_app::imgui::Ui;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Create,
    Deploy,
    AddonRegistry,
    Import,
    Migrate,
    Release,
    Utils,
}

pub fn draw(tab: Tab, app: &mut ModBuilderApp, ui: &Ui) {
    match tab {
        Tab::Create => create::draw(app, ui),
        Tab::Deploy => deploy::draw(app, ui),
        Tab::AddonRegistry => addon_registry::draw(app, ui),
        Tab::Import => import::draw(app, ui),
        Tab::Migrate => migrate::draw(app, ui),
        Tab::Release => release::draw(app, ui),
        Tab::Utils => utils::draw(app, ui),
    }
}
