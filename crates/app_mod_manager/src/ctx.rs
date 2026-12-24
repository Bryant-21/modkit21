use anyhow::Result;
use mod_manager::controller::Controller;
use ui_kit::dear_app::imgui::Ui;

use crate::nav::Nav;
use crate::prefs::Prefs;
use crate::shared::Shared;
use crate::shortcuts::Shortcuts;

pub struct Ctx<'a> {
    pub ctl: &'a mut Controller,
    pub nav: &'a mut Nav,
    pub shared: &'a mut Shared,
    pub prefs: &'a mut Prefs,
    pub keys: &'a Shortcuts,
}

impl Ctx<'_> {
    pub fn act<T>(&mut self, f: impl FnOnce(&mut Controller) -> Result<T>) -> Option<T> {
        match f(self.ctl) {
            Ok(value) => Some(value),
            Err(err) => {
                self.ctl.state.error = err.to_string();
                None
            }
        }
    }

    pub fn busy(&self) -> bool {
        self.ctl.busy()
    }
}

pub trait Panel {
    fn draw(&mut self, ui: &Ui, cx: &mut Ctx<'_>);
    fn poll(&mut self, _cx: &mut Ctx<'_>) {}
    fn cleanup(&mut self) {}
}
