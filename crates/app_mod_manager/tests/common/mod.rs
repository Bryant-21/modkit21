#![allow(dead_code)]

use app_mod_manager::fixtures::{self, Fixture};
use app_mod_manager::testing::{Headless, Item};
use app_mod_manager::workspace::{LIBRARY, ModManagerWorkspace, SETTINGS};
use toolkit_shell::workspace::Workspace;
use ui_kit::dear_app::imgui::{Condition, Key, Ui, WindowFlags};

pub struct Scene {
    pub dir: tempfile::TempDir,
    pub package: std::path::PathBuf,
    pub ws: ModManagerWorkspace,
    pub h: Headless,
}

pub fn draw(ws: &mut ModManagerWorkspace, ui: &Ui) {
    ws.draw(ui).unwrap();
    ui.window("Menu##scenario").position([0.0, 0.0], Condition::Always).size([300.0, 30.0], Condition::Always).flags(WindowFlags::MENU_BAR).build(|| {
        if let Some(_bar) = ui.begin_menu_bar() {
            ws.draw_menu(ui);
        }
    });
    let [width, height] = ui.io().display_size();
    let page = [width / 2.0, height - 40.0];
    for (label, x) in [(LIBRARY, 0.0), (SETTINGS, page[0])] {
        ui.window(label).position([x, 40.0], Condition::Always).size(page, Condition::Always).build(|| {
            ws.draw_window(ui, label).unwrap();
        });
    }
}

impl Scene {
    pub fn new(fixture: Fixture, size: [f32; 2]) -> Self {
        let Fixture { dir, controller, package } = fixture;
        let mut ws = ModManagerWorkspace::new(controller);
        ws.shared.show_filters = true;
        ws.shared.right_pane = "Information".into();
        // The Settings page is placed off-screen right; double the width keeps both drawn.
        let h = Headless::new([size[0] * 2.0, size[1]]);
        let mut scene = Self { dir, package, ws, h };
        scene.warm();
        scene
    }

    pub fn seeded() -> Self {
        Self::new(fixtures::seeded(), [1280.0, 800.0])
    }

    /// Redraws until no job started by a frame is still running.
    pub fn warm(&mut self) {
        let ws = &mut self.ws;
        self.h.warm(|ui| draw(ws, ui));
        while self.ws.ctl.busy() {
            fixtures::settle(&mut self.ws.ctl);
            let ws = &mut self.ws;
            self.h.warm(|ui| draw(ws, ui));
        }
    }

    pub fn finish(&mut self) {
        fixtures::settle(&mut self.ws.ctl);
        assert_eq!(self.ws.ctl.state.error, "", "job failed");
        self.warm();
    }

    /// Waits for the background conflict scan (not a controller job) and returns its end state.
    pub fn scan(&mut self) -> String {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        loop {
            self.ws.ctl.poll().unwrap();
            let state = self.ws.ctl.state.indexes.conflict_scan_state.clone();
            if ["ready", "partial", "error"].contains(&state.as_str()) {
                self.warm();
                return state;
            }
            assert!(std::time::Instant::now() < deadline, "conflict scan stuck in {state}");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    pub fn rows(&self) -> Vec<Item> {
        self.h.all("##select_mod").into_iter().cloned().collect()
    }

    /// The tree row of `name` (rows show names as tooltips only, so match by selection).
    pub fn row_of(&mut self, name: &str) -> Item {
        for item in self.rows() {
            self.click_item(&item);
            let state = &self.ws.ctl.state;
            if state.rows_by_id.get(&state.selected_id).is_some_and(|&i| state.rows[i].name == name) {
                return item;
            }
        }
        panic!("no row named {name}");
    }

    pub fn menu(&mut self, entry: &str) {
        self.click("Mods");
        self.click(entry);
    }

    pub fn right_click(&mut self, item: &Item) {
        let ws = &mut self.ws;
        self.h.right_click(item, |ui| draw(ws, ui));
        self.warm();
    }

    pub fn add_menu(&mut self, entry: &str) {
        self.click("Add mod");
        self.click(entry);
    }

    pub fn find(&self, label: &str) -> Item {
        self.h.find(label)
    }

    pub fn has(&self, label: &str) -> bool {
        !self.h.all(label).is_empty()
    }

    pub fn click(&mut self, label: &str) {
        let item = self.h.find(label);
        let ws = &mut self.ws;
        self.h.click(&item, |ui| draw(ws, ui));
        self.warm();
    }

    pub fn click_item(&mut self, item: &Item) {
        let ws = &mut self.ws;
        self.h.click(item, |ui| draw(ws, ui));
        self.warm();
    }

    pub fn double_click(&mut self, label: &str) {
        let item = self.h.find(label);
        self.double_click_item(&item);
    }

    pub fn double_click_item(&mut self, item: &Item) {
        let ws = &mut self.ws;
        self.h.double_click(item, |ui| draw(ws, ui));
        self.warm();
    }

    pub fn chord(&mut self, mods: &[Key], key: Key) {
        let ws = &mut self.ws;
        self.h.chord(mods, key, |ui| draw(ws, ui));
        self.warm();
    }

    pub fn key(&mut self, key: Key) {
        self.chord(&[], key);
    }

    pub fn text(&mut self, label: &str, value: &str) {
        let item = self.h.find(label);
        let ws = &mut self.ws;
        self.h.text(&item, value, |ui| draw(ws, ui));
        self.warm();
    }

    /// Ctrl+click turns a slider into a text field; then types `value`.
    pub fn slider(&mut self, label: &str, value: &str) {
        let item = self.h.find(label);
        let ws = &mut self.ws;
        self.h.click_mods(&[Key::ModCtrl], &item, |ui| draw(ws, ui));
        self.text(label, value);
    }
}
