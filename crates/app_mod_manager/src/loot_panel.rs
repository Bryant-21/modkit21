//! The LOOT proposal goes into the draft (Save still required); its messages show in a popup.

use std::cell::RefCell;
use std::sync::{Arc, Mutex, PoisonError};

use mod_manager::loot::{Draft, Sorted};
use mod_manager::plugin_state::Catalog;
use ui_kit::dear_app::imgui::Ui;
use ui_kit::widgets::semantic_color;

use crate::ctx::Ctx;
use crate::plugin_keys::Plugins;
use crate::toolbar::{button, next_button};

const POPUP: &str = "LOOT sort##mm_loot";

#[derive(Default)]
struct State {
    pending: Arc<Mutex<Option<Sorted>>>,
    /// The draft catalog the running sort started from; a result for another one is dropped.
    started: Option<Arc<Catalog>>,
    last: Option<Sorted>,
}

thread_local! {
    // Pane state lives here so panes_plugins.rs only needs one call.
    static STATE: RefCell<State> = RefCell::default();
}

fn start(cx: &mut Ctx<'_>, plugins: &Plugins, state: &mut State, refresh: bool) {
    let Some(catalog) = plugins.panes.catalog.clone() else { return };
    let draft = Draft {
        catalog: catalog.clone(),
        order: plugins.panes.order.clone(),
        active: plugins.panes.active.clone(),
        locked: plugins.panes.locked.values().cloned().collect(),
    };
    let sink = state.pending.clone();
    let started = cx.act(|c| {
        Ok(c.sort_plugins_loot(draft, refresh, move |_, sorted| {
            *sink.lock().unwrap_or_else(PoisonError::into_inner) = Some(sorted);
            Ok(())
        })?)
    });
    state.started = started.map(|()| catalog);
}

/// Applies a finished sort to the draft; true when the messages popup should open.
fn collect(cx: &mut Ctx<'_>, plugins: &mut Plugins, state: &mut State) -> bool {
    let Some(sorted) = state.pending.lock().unwrap_or_else(PoisonError::into_inner).take() else { return false };
    let same = match (&state.started.take(), &plugins.panes.catalog) {
        (Some(a), Some(b)) => Arc::ptr_eq(a, b) && plugins.panes.order == sorted.current,
        _ => false,
    };
    if !same {
        cx.ctl.state.status = "The plugin draft changed while LOOT was sorting; sort again.".into();
        return false;
    }
    plugins.panes.order = sorted.order.clone();
    plugins.panes.plan = None;
    state.last = Some(sorted);
    true
}

pub fn draw(ui: &Ui, cx: &mut Ctx<'_>, plugins: &mut Plugins) {
    STATE.with_borrow_mut(|state| {
        let idle = !cx.ctl.busy() && !cx.ctl.runtime_active();
        if collect(cx, plugins, state) {
            ui.open_popup(POPUP);
        }
        next_button(ui, "Sort (LOOT)");
        if button(ui, "Sort (LOOT)", false, plugins.panes.catalog.is_some() && idle) {
            start(cx, plugins, state, false);
        }
        ui.set_item_tooltip("Propose a LOOT load order for the active plugins (official masterlist, cached). It is saved at once.");
        if state.last.is_some() {
            ui.same_line();
            if ui.small_button("LOOT messages") {
                ui.open_popup(POPUP);
            }
        }
        let mut again = false;
        ui.popup(POPUP, || {
            let Some(sorted) = &state.last else { return };
            ui.text(format!("{} position change(s) applied.", sorted.moved));
            ui.text_disabled(format!("Masterlist: {}", sorted.masterlist));
            if sorted.messages.is_empty() {
                ui.text("LOOT reported no messages.");
            }
            for message in sorted.messages.iter().take(200) {
                let role = match message.level.as_str() {
                    "error" | "incompatible" => "error",
                    "warn" | "dirty" | "requirement" => "warning",
                    _ => "muted",
                };
                let who = if message.plugin.is_empty() { "General" } else { &message.plugin };
                ui.text_colored(semantic_color(ui, role), format!("[{}] {who}", message.level));
                ui.same_line();
                ui.text_wrapped(&message.text);
            }
            if button(ui, "Update masterlist and sort again", false, idle) {
                ui.close_current_popup();
                again = true;
            }
        });
        if again {
            start(cx, plugins, state, true);
        }
    });
}
