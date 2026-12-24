//! Headless Dear ImGui harness for this crate's UI tests, and the item recorder panels call.
//!
//! dear-imgui-rs has no widget hook without the `test-engine` build of imgui (it would rebuild
//! imgui for the whole workspace), so panels report each interactive widget through `record` /
//! `tracked!` right after drawing it. Outside a `Headless` frame that is one thread-local check.

use std::cell::RefCell;
use std::ffi::CStr;

use ui_kit::dear_app::imgui::{Ui, sys};

#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub label: String,
    pub id: u32,
    pub window: String,
    /// `[x1, y1, x2, y2]`
    pub rect: [f32; 4],
}

impl Item {
    pub fn center(&self) -> [f32; 2] {
        [(self.rect[0] + self.rect[2]) / 2.0, (self.rect[1] + self.rect[3]) / 2.0]
    }

    /// The visible part of the label (before `##`).
    pub fn text(&self) -> &str {
        self.label.split("##").next().unwrap_or_default()
    }
}

thread_local! {
    static ITEMS: RefCell<Option<Vec<Item>>> = const { RefCell::new(None) };
}

pub fn record(ui: &Ui, label: &str) {
    ITEMS.with_borrow_mut(|items| {
        let Some(items) = items else { return };
        // SAFETY: called inside a frame, so the current context and window exist.
        let (id, window) = unsafe {
            let window = sys::igGetCurrentWindowRead();
            (sys::igGetItemID(), CStr::from_ptr((*window).Name).to_string_lossy().into_owned())
        };
        if id == 0 || !ui.is_item_visible() {
            return;
        }
        let (min, max) = (ui.item_rect_min(), ui.item_rect_max());
        items.push(Item { label: label.into(), id, window, rect: [min[0], min[1], max[0], max[1]] });
    });
}

/// `tracked!(ui, button("Install##mm_install"))`: calls the widget and records it.
#[macro_export]
macro_rules! tracked {
    ($ui:expr, $method:ident($label:expr $(, $arg:expr)* $(,)?)) => {{
        let ui = $ui;
        let label = $label;
        let result = ui.$method(&label $(, $arg)*);
        $crate::testing::record(ui, ::core::convert::AsRef::<str>::as_ref(&label));
        result
    }};
}

#[cfg(any(test, feature = "fixtures"))]
pub use harness::Headless;

#[cfg(any(test, feature = "fixtures"))]
mod harness {
    use super::{ITEMS, Item};
    use std::collections::BTreeMap;
    use std::sync::{Mutex, MutexGuard};
    use ui_kit::dear_app::imgui::{ConfigFlags, Context, Key, MouseButton, Ui, sys};

    /// imgui keeps one global current context, so headless tests take turns.
    static ONE_CONTEXT: Mutex<()> = Mutex::new(());

    pub struct Headless {
        ctx: Context,
        pub items: Vec<Item>,
        /// Fail a frame on duplicate ids (on by default).
        pub unique: bool,
        popup_open: bool,
        _serial: MutexGuard<'static, ()>,
    }

    impl Headless {
        pub fn new(size: [f32; 2]) -> Self {
            let serial = ONE_CONTEXT.lock().unwrap_or_else(|e| e.into_inner());
            let mut ctx = Context::create();
            ctx.set_ini_filename(None::<std::path::PathBuf>).unwrap();
            ctx.font_atlas().try_claim_legacy_renderer().expect("legacy font atlas").build();
            let io = ctx.io_mut();
            io.set_display_size(size);
            io.set_delta_time(0.1);
            io.set_config_flags(io.config_flags() | ConfigFlags::NAV_ENABLE_KEYBOARD);
            io.set_config_debug_highlight_id_conflicts(true);
            Self { ctx, items: vec![], unique: true, popup_open: false, _serial: serial }
        }

        pub fn frame(&mut self, mut draw: impl FnMut(&Ui)) -> &[Item] {
            ITEMS.with_borrow_mut(|items| *items = Some(vec![]));
            let ui = self.ctx.frame();
            draw(ui);
            // SAFETY: inside the frame of the current context.
            self.popup_open = unsafe {
                sys::igIsPopupOpen_Str(c"".as_ptr(), sys::ImGuiPopupFlags_AnyPopup as sys::ImGuiPopupFlags)
            };
            let _ = self.ctx.render_legacy();
            self.items = ITEMS.with_borrow_mut(Option::take).unwrap_or_default();
            if self.unique {
                self.assert_unique();
            }
            &self.items
        }

        fn assert_unique(&self) {
            let mut seen: BTreeMap<u32, Vec<&Item>> = BTreeMap::new();
            for item in &self.items {
                seen.entry(item.id).or_default().push(item);
            }
            let duplicates: Vec<_> = seen.values().filter(|v| v.len() > 1).collect();
            assert!(duplicates.is_empty(), "duplicate widget ids: {duplicates:#?}");
            // SAFETY: the context is alive; reads two counters of `ImGuiContext`.
            let (hovered, conflicts) = unsafe {
                let raw = &*self.ctx.as_raw();
                (raw.HoveredIdPreviousFrameItemCount, raw.DebugDrawIdConflictsCount)
            };
            assert!(hovered <= 1 && conflicts == 0, "imgui reported an id conflict");
        }

        pub fn warm(&mut self, mut draw: impl FnMut(&Ui)) {
            for _ in 0..3 {
                self.frame(&mut draw);
            }
        }

        pub fn popup_open(&self) -> bool {
            self.popup_open
        }

        pub fn all(&self, label: &str) -> Vec<&Item> {
            self.items.iter().filter(|i| i.label == label || i.text() == label).collect()
        }

        /// The one item labelled `label` (full label or visible text) in a window containing `window`.
        pub fn find_in(&self, label: &str, window: &str) -> Item {
            let found: Vec<_> = self.all(label).into_iter().filter(|i| i.window.contains(window)).collect();
            if found.len() != 1 {
                let labels: Vec<_> = self.items.iter().map(|i| (&i.label, &i.window)).collect();
                panic!("{label:?} in {window:?} matched {}: {found:#?}\nrecorded: {labels:?}", found.len());
            }
            found[0].clone()
        }

        pub fn find(&self, label: &str) -> Item {
            self.find_in(label, "")
        }

        pub fn mouse(&mut self, pos: [f32; 2], down: Option<bool>, draw: impl FnMut(&Ui)) {
            let io = self.ctx.io_mut();
            io.add_mouse_pos_event(pos);
            if let Some(down) = down {
                io.add_mouse_button_event(MouseButton::Left, down);
            }
            self.frame(draw);
        }

        pub fn click(&mut self, item: &Item, mut draw: impl FnMut(&Ui)) {
            let pos = item.center();
            for down in [None, Some(true), Some(false), None] {
                self.mouse(pos, down, &mut draw);
            }
        }

        pub fn right_click(&mut self, item: &Item, mut draw: impl FnMut(&Ui)) {
            let pos = item.center();
            self.mouse(pos, None, &mut draw);
            for down in [true, false] {
                self.ctx.io_mut().add_mouse_button_event(MouseButton::Right, down);
                self.frame(&mut draw);
            }
            self.frame(&mut draw);
        }

        pub fn click_mods(&mut self, mods: &[Key], item: &Item, mut draw: impl FnMut(&Ui)) {
            for &m in mods {
                self.ctx.io_mut().add_key_event(m, true);
            }
            self.click(item, &mut draw);
            for &m in mods {
                self.ctx.io_mut().add_key_event(m, false);
            }
            self.frame(&mut draw);
        }

        pub fn double_click(&mut self, item: &Item, mut draw: impl FnMut(&Ui)) {
            let pos = item.center();
            for down in [None, Some(true), Some(false), Some(true), Some(false), None] {
                self.mouse(pos, down, &mut draw);
            }
        }

        pub fn chord(&mut self, mods: &[Key], key: Key, mut draw: impl FnMut(&Ui)) {
            for &m in mods {
                self.ctx.io_mut().add_key_event(m, true);
            }
            self.ctx.io_mut().add_key_event(key, true);
            self.frame(&mut draw);
            self.ctx.io_mut().add_key_event(key, false);
            for &m in mods {
                self.ctx.io_mut().add_key_event(m, false);
            }
            self.frame(&mut draw);
        }

        pub fn key(&mut self, key: Key, draw: impl FnMut(&Ui)) {
            self.chord(&[], key, draw);
        }

        /// Focuses the text field `item`, replaces its text with `value` and presses Enter.
        pub fn text(&mut self, item: &Item, value: &str, mut draw: impl FnMut(&Ui)) {
            self.click(item, &mut draw);
            self.chord(&[Key::ModCtrl], Key::A, &mut draw);
            if value.is_empty() {
                self.key(Key::Backspace, &mut draw);
            } else {
                self.ctx.io_mut().add_input_characters_utf8(value);
                self.frame(&mut draw);
            }
            self.key(Key::Enter, &mut draw);
        }

        pub fn scroll(&mut self, item: &Item, amount: f32, mut draw: impl FnMut(&Ui)) {
            self.mouse(item.center(), None, &mut draw);
            self.ctx.io_mut().add_mouse_wheel_event([0.0, amount]);
            self.frame(&mut draw);
            self.warm(&mut draw);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Headless;
    use ui_kit::dear_app::imgui::{Condition, Ui};

    fn window(ui: &Ui, body: impl FnOnce()) {
        ui.window("Library##mod_manager")
            .position([0.0, 0.0], Condition::Always)
            .size([1024.0, 720.0], Condition::Always)
            .build(body);
    }

    fn rows(ui: &Ui, names: &[String], clicked: &mut Vec<String>) {
        window(ui, || {
            for name in names {
                if tracked!(ui, button(format!("{name}##mm_row_{name}"))) {
                    clicked.push(name.clone());
                }
            }
        });
    }

    #[test]
    fn click_and_type_reach_their_widgets() {
        let mut h = Headless::new([1024.0, 720.0]);
        let names = vec!["Base".to_string(), "Override".to_string()];
        let mut clicked = vec![];
        h.warm(|ui| rows(ui, &names, &mut clicked));
        let target = h.find("Override");
        h.click(&target, |ui| rows(ui, &names, &mut clicked));
        assert_eq!(clicked, ["Override"]);

        let mut text = String::from("old");
        let mut draw = |ui: &Ui| {
            window(ui, || {
                ui.input_text("Search##mm_search", &mut text).build();
                crate::testing::record(ui, "Search##mm_search");
            })
        };
        h.warm(&mut draw);
        let field = h.find("Search");
        h.text(&field, "new text", &mut draw);
        assert_eq!(text, "new text");
    }

    #[test]
    #[should_panic(expected = "duplicate widget ids")]
    fn duplicate_ids_fail_the_frame() {
        let mut h = Headless::new([800.0, 600.0]);
        h.frame(|ui| {
            window(ui, || {
                tracked!(ui, button("Same"));
                tracked!(ui, button("Same"));
            })
        });
    }
}
