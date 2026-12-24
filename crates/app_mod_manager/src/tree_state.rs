//! The mod tree without imgui: visible rows over `ModTree::visible`.

use std::collections::BTreeSet;
use std::ops::Range;
use std::sync::Arc;

use mod_manager::controller::{Controller, Drag, DropPlan, Organize, Query, ViewOrder};
use mod_manager::error::{Error, Result};
use mod_manager::library::{ModChange, ModRow};
use mod_manager::trees::{ModTree, TreeRow};

use crate::ctx::Ctx;

/// One visible tree line: a group (`key` = `group:<path>`, `id` set when it is a separator row)
/// or a mod.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub key: String,
    pub name: String,
    pub depth: usize,
    pub count: usize,
    pub id: Option<String>,
    pub separator: bool,
}

impl Row {
    pub fn group(&self) -> Option<&str> {
        self.key.strip_prefix("group:")
    }

    /// A selectable mod (not a group or separator line).
    pub fn mod_id(&self) -> Option<&str> {
        self.id.as_deref().filter(|_| !self.separator && self.group().is_none())
    }
}

#[derive(Default)]
pub struct TreeState {
    pub enabled_only: bool,
    pub origin: String,
    pub rows: Vec<Row>,
    pub mod_count: usize,
    /// Matching descendants are expanded while any filter is active.
    pub reveal: bool,
    /// Scroll the selected row into view on the next draw.
    pub scroll_selected: bool,
    /// A click on a member of a multi-selection selects only it on release, unless it starts a drag.
    pub pending_select: Option<String>,
    pub drag: Option<Drag>,
    tree: Option<(Arc<Vec<usize>>, ModTree)>,
    visible_key: Option<(BTreeSet<String>, bool)>,
    selection_profile: String,
}

fn tree_row(row: &ModRow) -> TreeRow {
    TreeRow {
        id: row.id.clone(),
        name: row.name.clone(),
        group: row.group.clone(),
        priority: row.priority,
        separator: row.kind == "separator",
    }
}

/// Load order can only be dragged while the view is ascending priority.
pub fn drag_allowed(cx: &Ctx<'_>) -> bool {
    cx.shared.sort_by == "priority" && !cx.shared.descending
}

/// `format(n, ",")`.
fn grouped(n: usize) -> String {
    let digits = n.to_string();
    let mut text = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            text.push(',');
        }
        text.push(c);
    }
    text
}

/// Applies a validated drop as a job; the library re-checks the drag snapshot before it writes.
pub fn apply_drop(ctl: &mut Controller, plan: DropPlan) -> Result<()> {
    let library = ctl.library.clone().ok_or_else(|| Error::invalid("Open a library first."))?;
    let profile = ctl.state.profile_id.clone();
    let count = plan.mod_ids.len();
    ctl.submit(
        "Saving selected mod organization",
        false,
        move |op| plan.apply(&library, &profile, op),
        move |c, ()| {
            c.refresh()?;
            c.state.status = format!("Saved organization for {} selected mods. Undo is available.", grouped(count));
            Ok(())
        },
    )
}

/// Rows `range` of `count` rows of height `row_height` visible in a `view`-high window scrolled to `scroll`.
pub fn clip(count: usize, row_height: f32, scroll: f32, view: f32) -> Range<usize> {
    if count == 0 || row_height <= 0.0 {
        return 0..0;
    }
    let start = ((scroll.max(0.0) / row_height).floor() as usize).min(count);
    let end = (((scroll.max(0.0) + view.max(0.0)) / row_height).ceil() as usize + 1).min(count);
    start..end.max(start)
}

impl TreeState {
    pub fn query(&self, cx: &Ctx<'_>) -> Query {
        Query {
            text: cx.shared.query.clone(),
            group: cx.shared.group.clone(),
            enabled_only: self.enabled_only,
            sort_by: cx.shared.sort_by.clone(),
            descending: cx.shared.descending,
            origin: self.origin.clone(),
            category: cx.prefs.category_filter.clone(),
            statuses: cx.shared.status_filters.clone(),
        }
    }

    pub fn filtering(&self, cx: &Ctx<'_>) -> bool {
        !cx.shared.query.is_empty()
            || !cx.shared.group.is_empty()
            || self.enabled_only
            || !self.origin.is_empty()
            || cx.prefs.category_filter.is_some()
            || cx.shared.status_filters.values().any(|v| v != "all")
    }

    pub fn closed<'a>(&self, cx: &'a mut Ctx<'_>) -> &'a mut BTreeSet<String> {
        cx.prefs.closed_groups.entry(cx.ctl.state.profile_id.clone()).or_default()
    }

    pub fn refresh(&mut self, cx: &mut Ctx<'_>) -> Result<()> {
        let query = self.query(cx);
        let matching = cx.ctl.filtered(&query)?;
        if !self.tree.as_ref().is_some_and(|(key, _)| Arc::ptr_eq(key, &matching)) {
            let rows = &cx.ctl.state.rows;
            let all: Vec<TreeRow> = rows.iter().map(tree_row).collect();
            let shown: Vec<TreeRow> = matching.iter().map(|&i| tree_row(&rows[i])).collect();
            self.mod_count = shown.iter().filter(|r| !r.separator).count();
            self.tree = Some((matching, ModTree::build(&all, &shown)));
            self.visible_key = None;
        }
        let reveal = self.filtering(cx);
        let closed = self.closed(cx).clone();
        let key = (closed, reveal);
        if self.visible_key.as_ref() != Some(&key) {
            let (_, tree) = self.tree.as_ref().expect("built above");
            self.rows = tree
                .visible(&key.0, reveal)
                .into_iter()
                .map(|node| Row {
                    key: node.key.clone(),
                    name: node.name.clone(),
                    depth: node.depth,
                    count: node.count,
                    id: node.row.as_ref().map(|r| r.id.clone()),
                    separator: node.row.as_ref().is_some_and(|r| r.separator),
                })
                .collect();
            self.reveal = reveal;
            self.visible_key = Some(key);
        }
        if self.selection_profile != cx.ctl.state.profile_id {
            self.selection_profile = cx.ctl.state.profile_id.clone();
            cx.shared.selected_mods.clear();
        }
        let rows_by_id = &cx.ctl.state.rows_by_id;
        cx.shared.selected_mods.retain(|id| rows_by_id.contains_key(id));
        Ok(())
    }

    fn visible_mods(&self) -> Vec<String> {
        self.rows.iter().filter(|r| r.id.is_some() && !r.separator).filter_map(|r| r.id.clone()).collect()
    }

    pub fn click(&mut self, cx: &mut Ctx<'_>, id: &str, ctrl: bool, shift: bool) {
        cx.ctl.state.selected_id = id.into();
        let shared = &mut *cx.shared;
        let anchor = shared.selection_anchor.clone().filter(|a| !a.is_empty());
        if let (true, Some(anchor)) = (shift, anchor) {
            let visible = self.visible_mods();
            if let (Some(a), Some(b)) = (visible.iter().position(|v| v == id), visible.iter().position(|v| *v == anchor)) {
                shared.selected_mods = visible[a.min(b)..=a.max(b)].iter().cloned().collect();
            }
        } else if ctrl {
            if !shared.selected_mods.remove(id) {
                shared.selected_mods.insert(id.into());
            }
        } else if shared.selected_mods.contains(id) && shared.selected_mods.len() > 1 {
            self.pending_select = Some(id.into());
        } else {
            shared.selected_mods = BTreeSet::from([id.to_owned()]);
            shared.selection_anchor = Some(id.into());
        }
    }

    /// The mouse was released: a pending click that did not become a drag selects only its row.
    pub fn release(&mut self, cx: &mut Ctx<'_>, dragging: bool) {
        if let Some(id) = self.pending_select.take()
            && !dragging
        {
            cx.shared.selected_mods = BTreeSet::from([id.clone()]);
            cx.shared.selection_anchor = Some(id);
        }
    }

    fn select_one(&mut self, cx: &mut Ctx<'_>, id: String) {
        cx.ctl.state.selected_id = id.clone();
        cx.shared.selection_anchor = Some(id.clone());
        cx.shared.selected_mods = BTreeSet::from([id]);
        self.scroll_selected = true;
    }

    /// Alt+click on a group: every filtered mod in it or below it.
    pub fn select_group_descendants(&mut self, cx: &mut Ctx<'_>, group: &str) {
        let query = self.query(cx);
        let Some(matching) = cx.act(|c| Ok(c.filtered(&query)?)) else { return };
        let prefix = format!("{group}/");
        let rows = &cx.ctl.state.rows;
        let selected: Vec<String> = matching
            .iter()
            .map(|&i| &rows[i])
            .filter(|r| r.kind != "separator" && (r.group == group || r.group.starts_with(&prefix)))
            .map(|r| r.id.clone())
            .collect();
        if let Some(first) = selected.first() {
            cx.ctl.state.selected_id = first.clone();
            cx.shared.selection_anchor = Some(first.clone());
        }
        cx.ctl.state.status = format!("Selected {} matching descendants in {group}.", grouped(selected.len()));
        cx.shared.selected_mods = selected.into_iter().collect();
    }

    pub fn select_all(&mut self, cx: &mut Ctx<'_>) {
        cx.shared.selected_mods = self.visible_mods().into_iter().collect();
    }

    /// Up/Down arrow: the next visible row (separators included) becomes the selected row.
    pub fn step(&mut self, cx: &mut Ctx<'_>, down: bool) {
        let ordered: Vec<&str> = self.rows.iter().filter_map(|r| r.id.as_deref()).collect();
        if ordered.is_empty() {
            return;
        }
        let current = ordered.iter().position(|id| *id == cx.ctl.state.selected_id).map_or(-1, |i| i as isize);
        let next = (current + if down { 1 } else { -1 }).clamp(0, ordered.len() as isize - 1) as usize;
        cx.ctl.state.selected_id = ordered[next].into();
        self.scroll_selected = true;
    }

    /// A letter key: the next mod after the selected one whose name starts with it, wrapping.
    pub fn letter(&mut self, cx: &mut Ctx<'_>, letter: char) {
        let ordered: Vec<(&str, &str)> =
            self.rows.iter().filter_map(|r| Some((r.mod_id()?, r.name.as_str()))).collect();
        let current = ordered.iter().position(|(id, _)| *id == cx.ctl.state.selected_id).map_or(0, |i| i + 1);
        let letter = letter.to_lowercase().to_string();
        let found = ordered[current..]
            .iter()
            .chain(&ordered[..current])
            .find(|(_, name)| name.to_lowercase().starts_with(&letter))
            .map(|(id, _)| (*id).to_owned());
        if let Some(id) = found {
            self.select_one(cx, id);
        }
    }

    pub fn move_priority(&mut self, cx: &mut Ctx<'_>, down: bool) {
        let selected = cx.ctl.state.selected_id.clone();
        if !cx.ctl.state.rows_by_id.contains_key(&selected) {
            return;
        }
        let chosen: BTreeSet<String> = if cx.shared.selected_mods.contains(&selected) {
            cx.shared.selected_mods.clone()
        } else {
            BTreeSet::from([selected])
        };
        let mut ordered: Vec<&ModRow> = cx.ctl.state.rows.iter().collect();
        ordered.sort_by(|a, b| (a.priority, &a.id).cmp(&(b.priority, &b.id)));
        let positions: Vec<usize> = (0..ordered.len()).filter(|&i| chosen.contains(&ordered[i].id)).collect();
        let (Some(&first), Some(&last)) = (positions.first(), positions.last()) else { return };
        if (down && last + 1 < ordered.len()) || (!down && first > 0) {
            let target = if down { first + 1 } else { first - 1 } as i64;
            let ids: Vec<String> = chosen.into_iter().collect();
            cx.act(|c| Ok(c.bulk_organize(ids, Organize { priority: Some(target), ..Organize::default() })?));
            self.scroll_selected = true;
        }
    }

    pub fn toggle(&mut self, cx: &mut Ctx<'_>, id: &str) {
        let Some(enabled) = cx.ctl.state.rows_by_id.get(id).map(|&i| cx.ctl.state.rows[i].enabled) else { return };
        let id = id.to_owned();
        cx.act(|c| Ok(c.customize(&id, ModChange { enabled: Some(!enabled), ..ModChange::default() })?));
    }

    pub fn set_closed(&mut self, cx: &mut Ctx<'_>, key: &str, closed: bool) {
        let set = self.closed(cx);
        if closed {
            set.insert(key.into());
        } else {
            set.remove(key);
        }
    }

    /// Freezes the selection (or the dragged row alone) for a drag starting on `origin`.
    pub fn begin_drag(&mut self, cx: &mut Ctx<'_>, origin: &str) {
        self.pending_select = None;
        if self.drag.is_none() {
            let selected: Vec<String> = cx.shared.selected_mods.iter().cloned().collect();
            let (sort_by, descending) = (cx.shared.sort_by.clone(), cx.shared.descending);
            let order = ViewOrder { sort_by: &sort_by, descending };
            self.drag = cx.act(|c| Ok(c.drag_begin(order, &selected, origin)?));
        }
    }

    /// Drops the frozen drag on a mod (`after` = lower half) or on a group.
    pub fn drop(&mut self, cx: &mut Ctx<'_>, target: &str, group: Option<&str>, after: bool) {
        let Some(drag) = self.drag.take() else { return };
        let (sort_by, descending) = (cx.shared.sort_by.clone(), cx.shared.descending);
        let order = ViewOrder { sort_by: &sort_by, descending };
        cx.act(|c| {
            if let Some(plan) = c.drag_drop(order, &drag, target, group, after)? {
                apply_drop(c, plan)?;
            }
            Ok(())
        });
    }

    /// The scroll offset that centers the selected row, once after `scroll_selected` was set.
    pub fn take_scroll(&mut self, selected: &str, row_height: f32, view: f32) -> Option<f32> {
        if !std::mem::take(&mut self.scroll_selected) {
            return None;
        }
        let position = self.rows.iter().position(|r| r.id.as_deref() == Some(selected)).unwrap_or(0);
        Some((position as f32 * row_height - view * 0.5).max(0.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::{self, Parts, settle};

    fn ids(ctl: &Controller) -> Vec<String> {
        let mut rows: Vec<_> = ctl.state.rows.iter().collect();
        rows.sort_by_key(|r| (r.priority, r.id.clone()));
        rows.into_iter().map(|r| r.id.clone()).collect()
    }

    fn mods(tree: &TreeState) -> Vec<String> {
        tree.rows.iter().filter_map(|r| r.mod_id().map(String::from)).collect()
    }

    fn setup() -> (fixtures::Fixture, Parts, TreeState) {
        let mut f = fixtures::seeded();
        let parts = Parts::new(&mut f.controller);
        (f, parts, TreeState::default())
    }

    #[test]
    fn rows_follow_groups_closed_state_and_reveal() {
        let (mut f, mut p, mut tree) = setup();
        let mut cx = p.cx(&mut f.controller);
        tree.refresh(&mut cx).unwrap();
        let group = tree.rows.iter().find(|r| r.group().is_some()).expect("a group row").clone();
        assert!(mods(&tree).len() >= 3);
        assert_eq!(tree.mod_count, 3);
        tree.set_closed(&mut cx, &group.key, true);
        tree.refresh(&mut cx).unwrap();
        let hidden = mods(&tree).len();
        assert!(hidden < 3, "{:?}", tree.rows);
        cx.shared.query = "Base".into();
        tree.refresh(&mut cx).unwrap();
        assert!(tree.reveal);
        assert_eq!(mods(&tree).len(), 1);
        cx.shared.query.clear();
        tree.refresh(&mut cx).unwrap();
        assert_eq!(mods(&tree).len(), hidden);
        assert!(cx.prefs.closed_groups[&cx.ctl.state.profile_id].contains(&group.key));
    }

    #[test]
    fn click_ctrl_shift_and_pending_selection() {
        let (mut f, mut p, mut tree) = setup();
        let mut cx = p.cx(&mut f.controller);
        tree.refresh(&mut cx).unwrap();
        let v = mods(&tree);
        tree.click(&mut cx, &v[0], false, false);
        assert_eq!(cx.shared.selected_mods, BTreeSet::from([v[0].clone()]));
        tree.click(&mut cx, &v[2], false, true);
        assert_eq!(cx.shared.selected_mods.len(), 3);
        tree.click(&mut cx, &v[1], true, false);
        assert_eq!(cx.shared.selected_mods, BTreeSet::from([v[0].clone(), v[2].clone()]));
        // A plain click on a member keeps the block until release (it may start a drag).
        tree.click(&mut cx, &v[2], false, false);
        assert_eq!(cx.shared.selected_mods.len(), 2);
        tree.release(&mut cx, true);
        assert_eq!(cx.shared.selected_mods.len(), 2);
        tree.click(&mut cx, &v[2], false, false);
        tree.release(&mut cx, false);
        assert_eq!(cx.shared.selected_mods, BTreeSet::from([v[2].clone()]));
        assert_eq!(cx.shared.selection_anchor.as_deref(), Some(v[2].as_str()));
        tree.select_all(&mut cx);
        assert_eq!(cx.shared.selected_mods.len(), 3);
    }

    #[test]
    fn group_descendants_keyboard_steps_and_letter_jump() {
        let (mut f, mut p, mut tree) = setup();
        let mut cx = p.cx(&mut f.controller);
        tree.refresh(&mut cx).unwrap();
        let group = tree.rows.iter().find_map(|r| r.group().map(String::from)).unwrap();
        tree.select_group_descendants(&mut cx, &group);
        let expected: BTreeSet<String> = cx
            .ctl
            .state
            .rows
            .iter()
            .filter(|r| r.kind != "separator" && (r.group == group || r.group.starts_with(&format!("{group}/"))))
            .map(|r| r.id.clone())
            .collect();
        assert!(!expected.is_empty());
        assert_eq!(cx.shared.selected_mods, expected);
        assert!(expected.contains(&cx.ctl.state.selected_id));
        assert!(cx.ctl.state.status.starts_with("Selected ") && cx.ctl.state.status.ends_with(&format!(" in {group}.")));

        let v = mods(&tree);
        tree.click(&mut cx, &v[0], false, false);
        tree.step(&mut cx, true);
        assert_ne!(cx.ctl.state.selected_id, v[0]);
        tree.step(&mut cx, false);
        assert_eq!(cx.ctl.state.selected_id, v[0]);
        let name = |cx: &Ctx<'_>| cx.ctl.state.rows[cx.ctl.state.rows_by_id[&cx.ctl.state.selected_id]].name.clone();
        tree.letter(&mut cx, 'o');
        assert_eq!(name(&cx), "Override");
        tree.letter(&mut cx, 'd');
        assert_eq!(name(&cx), "Disabled");
        assert!(tree.scroll_selected);
        assert!(tree.take_scroll(&cx.ctl.state.selected_id.clone(), 20.0, 100.0).is_some());
        assert!(tree.take_scroll("", 20.0, 100.0).is_none());
    }

    #[test]
    fn keyboard_move_toggle_and_undo() {
        let (mut f, mut p, mut tree) = setup();
        let before = ids(&f.controller);
        {
            let mut cx = p.cx(&mut f.controller);
            tree.refresh(&mut cx).unwrap();
            let first = before.iter().find(|id| cx.ctl.state.rows[cx.ctl.state.rows_by_id[*id]].kind != "separator").unwrap().clone();
            tree.click(&mut cx, &first, false, false);
            tree.move_priority(&mut cx, true);
            assert_eq!(cx.ctl.state.error, "");
        }
        settle(&mut f.controller);
        assert_ne!(ids(&f.controller), before);
        f.controller.undo_organization().unwrap();
        settle(&mut f.controller);
        assert_eq!(ids(&f.controller), before);

        let mut cx = p.cx(&mut f.controller);
        let id = cx.ctl.state.selected_id.clone();
        let enabled = cx.ctl.state.rows[cx.ctl.state.rows_by_id[&id]].enabled;
        tree.toggle(&mut cx, &id);
        settle(&mut f.controller);
        assert_eq!(f.controller.state.rows[f.controller.state.rows_by_id[&id]].enabled, !enabled);
    }

    #[test]
    fn block_drag_moves_after_target_and_group_drop_is_local() {
        let (mut f, mut p, mut tree) = setup();
        let before = ids(&f.controller);
        let externals: Vec<String> =
            f.controller.state.rows.iter().filter(|r| r.kind == "external").map(|r| r.id.clone()).collect();
        {
            let mut cx = p.cx(&mut f.controller);
            tree.refresh(&mut cx).unwrap();
            tree.click(&mut cx, &externals[0], false, false);
            tree.click(&mut cx, &externals[1], true, false);
            tree.begin_drag(&mut cx, &externals[0]);
            assert_eq!(tree.drag.as_ref().unwrap().mod_ids.len(), 2);
            let target = before.iter().rev().find(|id| !externals[..2].contains(id)).unwrap().clone();
            tree.drop(&mut cx, &target, None, true);
            assert_eq!(cx.ctl.state.error, "");
        }
        settle(&mut f.controller);
        assert_eq!(&ids(&f.controller)[before.len() - 2..], &before.iter().filter(|id| externals[..2].contains(id)).cloned().collect::<Vec<_>>()[..]);
        assert!(f.controller.state.status.starts_with("Saved organization for 2 selected mods."));
        {
            let mut cx = p.cx(&mut f.controller);
            tree.refresh(&mut cx).unwrap();
            tree.begin_drag(&mut cx, &externals[0]);
            tree.drop(&mut cx, "", Some("Visual/Custom"), false);
        }
        settle(&mut f.controller);
        let group = |id: &str| f.controller.state.rows[f.controller.state.rows_by_id[id]].group.clone();
        assert_eq!(group(&externals[0]), "Visual/Custom");
        assert_eq!(group(&externals[1]), "Visual/Custom");
        assert_eq!(p.shared.selected_mods.len(), 2);
    }

    #[test]
    fn drag_is_rejected_when_entries_change_during_the_gesture_or_view_is_sorted() {
        let (mut f, mut p, mut tree) = setup();
        let externals: Vec<String> =
            f.controller.state.rows.iter().filter(|r| r.kind == "external").map(|r| r.id.clone()).collect();
        {
            let mut cx = p.cx(&mut f.controller);
            tree.refresh(&mut cx).unwrap();
            tree.click(&mut cx, &externals[0], false, false);
            tree.begin_drag(&mut cx, &externals[0]);
            assert!(tree.drag.is_some());
        }
        f.controller.bulk_organize(vec![externals[0].clone()], Organize { group: Some("Later".into()), ..Organize::default() }).unwrap();
        settle(&mut f.controller);
        let before = ids(&f.controller);
        {
            let mut cx = p.cx(&mut f.controller);
            tree.drop(&mut cx, &externals[1], None, false);
            assert!(cx.ctl.state.error.contains("changed"), "{}", cx.ctl.state.error);
        }
        assert_eq!(ids(&f.controller), before);
        let mut cx = p.cx(&mut f.controller);
        cx.shared.sort_by = "name".into();
        assert!(!drag_allowed(&cx));
        tree.begin_drag(&mut cx, &externals[0]);
        assert!(tree.drag.is_none() && !cx.ctl.state.error.is_empty());
    }

    #[test]
    fn clip_covers_the_visible_window_of_twenty_thousand_rows() {
        assert_eq!(clip(20_000, 20.0, 0.0, 100.0), 0..6);
        assert_eq!(clip(20_000, 20.0, 399_900.0, 500.0), 19_995..20_000);
        assert_eq!(clip(0, 20.0, 0.0, 100.0), 0..0);
        assert_eq!(grouped(1_234_567), "1,234,567");
    }
}
