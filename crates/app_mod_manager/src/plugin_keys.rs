//! The plugin draft and its actions; persistence still requires review. No imgui here.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use mod_manager::controller::Controller;
use mod_manager::error::{Error, Result};
use mod_manager::plugin_priority::{Drag, Manager, Panes};
use mod_manager::plugin_state::{self, Catalog, Plugin};
use mod_manager::text::fold;
use mod_manager::{folder_actions, nexus_links};

/// The Plugins pane draft: the crate's `Panes` plus the focused row and the range anchor.
#[derive(Default)]
pub struct Plugins {
    pub panes: Panes,
    /// The controller catalog the draft was built from (`Manager::plugin_catalog`).
    pub current: Option<Arc<Catalog>>,
    pub selected: String,
    pub anchor: String,
    pub query: String,
    pub drag: Option<Drag>,
}

/// The controller as `plugin_priority` sees it.
pub fn manager<'a>(ctl: &'a Controller, current: Option<&'a Arc<Catalog>>) -> Manager<'a> {
    Manager {
        busy: ctl.busy(),
        runtime_active: ctl.runtime_active(),
        library_id: ctl.library.as_ref().map(|l| l.id()),
        profile_id: &ctl.state.profile_id,
        plugin_catalog: current,
    }
}

impl Plugins {
    /// Rebuilds the draft when the controller's catalog changed (or after `revert`).
    pub fn sync(&mut self, ctl: &Controller) {
        let Some(catalog) = &ctl.state.indexes.plugin_catalog else {
            self.current = None;
            return;
        };
        let same = self.panes.catalog.is_some() && self.current.as_deref().is_some_and(|c| c == catalog);
        if same {
            return;
        }
        let edits = self.dirty().then(|| self.panes.catalog.clone()).flatten().filter(|old| old.profile_id == catalog.profile_id);
        let catalog = Arc::new(catalog.clone());
        let panes = &mut self.panes;
        let mut order: Vec<String> = catalog.plugins.iter().map(|p| p.name.clone()).collect();
        let mut active: BTreeSet<String> = catalog.plugins.iter().filter(|p| p.enabled).map(|p| fold(&p.name)).collect();
        let mut locked: BTreeMap<String, (String, usize)> =
            catalog.locked.iter().map(|(name, priority)| (fold(name), (name.clone(), *priority))).collect();
        if let Some(old) = edits {
            // The saved state moved under an edited draft (a mod toggle): keep the user's edits, adopt the rest.
            let kept: Vec<String> = panes.order.iter().filter(|n| order.contains(n)).cloned().collect();
            let mut merged = kept.clone();
            for (index, name) in order.iter().enumerate() {
                if !kept.contains(name) {
                    let after = order[..index].iter().rev().find_map(|p| merged.iter().position(|m| m == p));
                    merged.insert(after.map_or(merged.len(), |i| i + 1), name.clone());
                }
            }
            for plugin in &old.plugins {
                let key = fold(&plugin.name);
                let draft_on = panes.active.contains(&key);
                if draft_on != plugin.enabled && order.contains(&plugin.name) {
                    if draft_on {
                        active.insert(key);
                    } else {
                        active.remove(&key);
                    }
                }
            }
            locked = panes.locked.iter().filter(|(_, (name, _))| order.contains(name)).map(|(k, v)| (k.clone(), v.clone())).collect();
            order = merged;
        }
        // An order from MO2 or an old save may break dependency rules; the draft fixes it (and
        // the pane auto-saves it). Locks pin positions the user chose, so they are left alone.
        if locked.is_empty()
            && let Ok(fixed) = plugin_state::repair_order(&catalog.plugins, &order)
        {
            order = fixed;
        }
        panes.order = order;
        panes.active = active;
        panes.locked = locked;
        panes.plan = None;
        panes.selected_plugins.retain(|name| panes.order.contains(name));
        if !panes.order.contains(&self.selected) {
            self.selected.clear();
        }
        if !panes.order.contains(&self.anchor) {
            self.anchor.clear();
        }
        panes.catalog = Some(catalog.clone());
        self.current = Some(catalog);
    }

    pub fn dirty(&self) -> bool {
        let Some(saved) = &self.panes.catalog else { return false };
        let panes = &self.panes;
        let enabled = saved.plugins.iter().filter(|p| p.enabled).count();
        panes.order.len() != saved.plugins.len()
            || !panes.order.iter().zip(&saved.plugins).all(|(n, p)| *n == p.name)
            || panes.active.len() != enabled
            || !saved.plugins.iter().filter(|p| p.enabled).all(|p| panes.active.contains(&fold(&p.name)))
            || panes.locked.len() != saved.locked.len()
            || !saved.locked.iter().all(|(n, pr)| panes.locked.get(&fold(n)).is_some_and(|(_, d)| d == pr))
    }

    /// Discards the draft; the next `sync` rebuilds it from the catalog.
    pub fn revert(&mut self) {
        self.panes.catalog = None;
        self.panes.plan = None;
    }

    pub fn by_name(&self) -> BTreeMap<String, &Plugin> {
        self.panes.catalog.iter().flat_map(|c| &c.plugins).map(|p| (fold(&p.name), p)).collect()
    }

    /// Draft order filtered by the query (name or provider). Plugins no enabled mod provides are
    /// hidden (they stay in the saved order) unless the launch install note explains them.
    pub fn visible(&self) -> Vec<String> {
        let query = fold(&self.query);
        let by_name = self.by_name();
        self.panes
            .order
            .iter()
            .filter(|name| {
                let plugin = by_name.get(&fold(name));
                plugin.is_none_or(|p| !p.path.is_empty() || !p.install_note.is_empty())
                    && (query.is_empty() || plugin.is_some_and(|p| fold(&format!("{name} {}", p.provider)).contains(&query)))
            })
            .cloned()
            .collect()
    }

    pub fn select(&mut self, name: &str, visible: &[String], ctrl: bool, shift: bool) {
        let panes = &mut self.panes;
        match (shift, visible.iter().position(|v| *v == self.anchor), visible.iter().position(|v| v == name)) {
            (true, Some(a), Some(b)) => {
                let chosen: BTreeSet<String> = visible[a.min(b)..=a.max(b)].iter().cloned().collect();
                panes.selected_plugins = if ctrl { &panes.selected_plugins | &chosen } else { chosen };
            }
            _ if ctrl => {
                if !panes.selected_plugins.remove(name) {
                    panes.selected_plugins.insert(name.into());
                }
                self.anchor = name.into();
            }
            _ => {
                panes.selected_plugins = BTreeSet::from([name.to_owned()]);
                self.anchor = name.into();
            }
        }
        self.selected = name.into();
    }

    fn chosen(&self) -> BTreeSet<String> {
        if self.panes.selected_plugins.contains(&self.selected) {
            self.panes.selected_plugins.clone()
        } else {
            BTreeSet::from([self.selected.clone()])
        }
    }

    /// Space: sets every unforced chosen plugin to the opposite of the focused one's state.
    pub fn toggle(&mut self) {
        let by_name = self.by_name();
        let mutable: Vec<String> = self
            .chosen()
            .iter()
            .map(|n| fold(n))
            .filter(|n| by_name.get(n).is_some_and(|p| !p.forced))
            .collect();
        if mutable.is_empty() {
            return;
        }
        let enable = !self.panes.active.contains(&fold(&self.selected));
        for name in mutable {
            if enable {
                self.panes.active.insert(name);
            } else {
                self.panes.active.remove(&name);
            }
        }
        self.panes.plan = None;
    }

    pub fn select_all(&mut self, visible: &[String]) {
        self.panes.selected_plugins = visible.iter().cloned().collect();
        if !visible.contains(&self.selected)
            && let Some(first) = visible.first()
        {
            self.selected = first.clone();
            self.anchor = first.clone();
        }
    }

    /// Moves `selected` so the block starts at `destination` in the draft (locks respected).
    pub fn move_plugins(&mut self, selected: &BTreeSet<String>, destination: usize) -> Result<()> {
        let catalog = self.panes.catalog.as_ref().ok_or_else(|| Error::invalid("Refresh plugins first."))?;
        let locks: Vec<(String, usize)> = self.panes.locked.values().cloned().collect();
        let names: Vec<String> = selected.iter().cloned().collect();
        self.panes.order = plugin_state::move_plugins(catalog, &self.panes.order, &names, destination as i64, &locks)?;
        self.panes.plan = None;
        Ok(())
    }

    pub fn move_selected(&mut self, down: bool) -> Result<()> {
        let chosen = self.chosen();
        let positions: Vec<usize> = (0..self.panes.order.len()).filter(|&i| chosen.contains(&self.panes.order[i])).collect();
        let (Some(&first), Some(&last)) = (positions.first(), positions.last()) else { return Ok(()) };
        if (down && last + 1 < self.panes.order.len()) || (!down && first > 0) {
            self.move_plugins(&chosen, if down { first + 1 } else { first - 1 })?;
            self.panes.scroll_plugin = Some(self.selected.clone());
        }
        Ok(())
    }

    /// Up/Down arrow over the visible rows (Shift extends from the anchor).
    pub fn step(&mut self, visible: &[String], down: bool, shift: bool) {
        if visible.is_empty() {
            return;
        }
        let current = visible.iter().position(|v| *v == self.selected).map_or(-1, |i| i as isize);
        let name = visible[(current + if down { 1 } else { -1 }).clamp(0, visible.len() as isize - 1) as usize].clone();
        self.select(&name, visible, false, shift);
        self.panes.scroll_plugin = Some(name);
    }

    /// A letter key: the next visible plugin starting with it, wrapping.
    pub fn letter(&mut self, visible: &[String], letter: char) {
        let current = visible.iter().position(|v| *v == self.selected).map_or(0, |i| i + 1);
        let letter = letter.to_lowercase().to_string();
        let found = visible[current..].iter().chain(&visible[..current]).find(|n| fold(n).starts_with(&letter)).cloned();
        if let Some(name) = found {
            self.select(&name, visible, false, false);
            self.panes.scroll_plugin = Some(name);
        }
    }

    pub fn toggle_lock(&mut self, name: &str) {
        let key = fold(name);
        if self.panes.locked.remove(&key).is_none()
            && let Some(index) = self.panes.order.iter().position(|n| n == name)
        {
            self.panes.locked.insert(key, (name.into(), index));
        }
        self.panes.plan = None;
    }

    /// Opens the selected plugin's managed provider folder, or its Nexus page.
    pub fn provider_action(&self, ctl: &Controller, nexus: bool) -> Result<()> {
        if ctl.busy() || ctl.runtime_active() {
            return Err(Error::invalid("Wait for the current worker and runtime before opening this provider."));
        }
        let plugin = self.panes.catalog.iter().flat_map(|c| &c.plugins).find(|p| p.name == self.selected);
        let (Some(plugin), Some(library)) = (plugin, &ctl.library) else {
            return Err(Error::invalid("This plugin has no managed mod provider. Game files remain game context."));
        };
        if plugin.mod_id.is_empty() || !ctl.state.rows_by_id.contains_key(&plugin.mod_id) {
            return Err(Error::invalid("This plugin has no managed mod provider. Game files remain game context."));
        }
        let profile = &ctl.state.profile_id;
        if nexus {
            library.db(|db| nexus_links::open_mod(db.conn(), profile, &plugin.mod_id, &nexus_links::shell_open))
        } else {
            folder_actions::reveal_mod(library, profile, &plugin.mod_id)
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use serde_json::json;

    pub fn catalog() -> Catalog {
        let names = ["Core.esm", "Alpha.esp", "Hidden.esp", "Beta.esp", "Omega.esp"];
        let plugins = names
            .iter()
            .enumerate()
            .map(|(index, name)| Plugin {
                name: (*name).into(),
                path: format!("fixture/{name}"),
                provider: "generated".into(),
                mod_id: String::new(),
                enabled: true,
                priority: index as i64,
                forced: index == 0,
                header: Some(json!({"flags": {"esm": index == 0}})),
                masters: Some(if index == 0 { vec![] } else { vec!["Core.esm".into()] }),
                fingerprint: None,
                ghosted: false,
                library_priority: index as i64,
                install_note: String::new(),
            })
            .collect();
        Catalog { profile_id: "local".into(), signature: "generated".into(), game: "fo4".into(), plugins, ..Catalog::default() }
    }

    pub fn draft(ctl: &mut Controller) -> Plugins {
        ctl.state.indexes.plugin_catalog = Some(catalog());
        let mut plugins = Plugins::default();
        plugins.sync(ctl);
        plugins
    }

    fn names(list: &[&str]) -> BTreeSet<String> {
        list.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn sync_builds_the_draft_once_and_revert_rebuilds_it() {
        let mut f = crate::fixtures::empty();
        let mut p = draft(&mut f.controller);
        assert_eq!(p.panes.order.len(), 5);
        assert_eq!(p.panes.active.len(), 5);
        p.panes.order.reverse();
        p.sync(&f.controller);
        assert_eq!(p.panes.order[0], "Omega.esp");
        p.revert();
        p.sync(&f.controller);
        assert_eq!(p.panes.order[0], "Core.esm");
    }

    #[test]
    fn a_loaded_order_with_a_master_below_regular_plugins_is_repaired_into_the_draft() {
        let mut f = crate::fixtures::empty();
        let mut catalog = catalog();
        catalog.plugins[4].header = Some(json!({"flags": {"esm": true}}));
        f.controller.state.indexes.plugin_catalog = Some(catalog);
        let mut p = Plugins::default();
        p.sync(&f.controller);
        assert_eq!(p.panes.order, ["Core.esm", "Omega.esp", "Alpha.esp", "Hidden.esp", "Beta.esp"]);
        assert!(p.dirty(), "the repaired order is saved by the pane");
    }

    #[test]
    fn plugins_no_enabled_mod_provides_are_hidden_unless_an_install_note_explains_them() {
        let mut f = crate::fixtures::empty();
        let mut catalog = catalog();
        catalog.plugins[3].path.clear();
        catalog.plugins[4].path.clear();
        catalog.plugins[4].install_note = "Only in the instance game's Data.".into();
        f.controller.state.indexes.plugin_catalog = Some(catalog);
        let mut p = Plugins::default();
        p.sync(&f.controller);
        assert_eq!(p.visible(), ["Core.esm", "Alpha.esp", "Hidden.esp", "Omega.esp"]);
        assert_eq!(p.panes.order.len(), 5, "the hidden plugin keeps its place in the saved order");
    }

    #[test]
    fn select_ctrl_shift_range_and_select_all() {
        let mut f = crate::fixtures::empty();
        let mut p = draft(&mut f.controller);
        let visible = p.visible();
        p.select("Alpha.esp", &visible, false, false);
        p.select("Beta.esp", &visible, false, true);
        assert_eq!(p.panes.selected_plugins, names(&["Alpha.esp", "Hidden.esp", "Beta.esp"]));
        p.select("Hidden.esp", &visible, true, false);
        assert_eq!(p.panes.selected_plugins, names(&["Alpha.esp", "Beta.esp"]));
        assert_eq!(p.anchor, "Hidden.esp");
        p.select("Omega.esp", &visible, true, true);
        assert_eq!(p.panes.selected_plugins, names(&["Alpha.esp", "Hidden.esp", "Beta.esp", "Omega.esp"]));
        p.query = "alp".into();
        let filtered = p.visible();
        assert_eq!(filtered, ["Alpha.esp"]);
        p.select_all(&filtered);
        assert_eq!(p.panes.selected_plugins, names(&["Alpha.esp"]));
    }

    #[test]
    fn toggle_skips_forced_plugins_and_follows_the_focused_state() {
        let mut f = crate::fixtures::empty();
        let mut p = draft(&mut f.controller);
        let visible = p.visible();
        p.select("Core.esm", &visible, false, false);
        p.select("Alpha.esp", &visible, true, false);
        p.selected = "Alpha.esp".into();
        p.toggle();
        assert!(p.panes.active.contains("core.esm") && !p.panes.active.contains("alpha.esp"));
        p.toggle();
        assert!(p.panes.active.contains("alpha.esp"));
    }

    #[test]
    fn keyboard_moves_steps_and_letters() {
        let mut f = crate::fixtures::empty();
        let mut p = draft(&mut f.controller);
        let visible = p.visible();
        p.select("Omega.esp", &visible, false, false);
        p.move_selected(false).unwrap();
        assert_eq!(p.panes.order, ["Core.esm", "Alpha.esp", "Hidden.esp", "Omega.esp", "Beta.esp"]);
        assert_eq!(p.panes.scroll_plugin.as_deref(), Some("Omega.esp"));
        let visible = p.visible();
        p.step(&visible, false, false);
        assert_eq!(p.selected, "Hidden.esp");
        p.step(&visible, true, true);
        assert_eq!(p.panes.selected_plugins, names(&["Hidden.esp", "Omega.esp"]));
        p.letter(&visible, 'b');
        assert_eq!(p.selected, "Beta.esp");
        p.letter(&visible, 'a');
        assert_eq!(p.selected, "Alpha.esp");
    }

    #[test]
    fn move_shifts_around_absolute_locks_with_stable_free_order() {
        let mut f = crate::fixtures::empty();
        let mut p = draft(&mut f.controller);
        p.toggle_lock("Alpha.esp");
        assert_eq!(p.panes.locked["alpha.esp"], ("Alpha.esp".into(), 1));
        p.move_plugins(&names(&["Omega.esp"]), 1).unwrap();
        assert_eq!(p.panes.order, ["Core.esm", "Alpha.esp", "Omega.esp", "Hidden.esp", "Beta.esp"]);
        p.move_plugins(&names(&["Hidden.esp", "Beta.esp"]), 1).unwrap();
        assert_eq!(p.panes.order, ["Core.esm", "Alpha.esp", "Hidden.esp", "Beta.esp", "Omega.esp"]);
    }
}
