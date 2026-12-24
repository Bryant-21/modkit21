use std::collections::BTreeSet;

use mod_manager::plugin_state::Plugin;
use mod_manager::text::fold;

pub fn header_text(plugin: &Plugin, key: &str) -> String {
    let Some(value) = plugin.header.as_ref().map(|h| &h[key]) else { return String::new() };
    match value {
        serde_json::Value::String(text) => text.trim().to_owned(),
        serde_json::Value::Number(n) if n.is_f64() => {
            let v = n.as_f64().unwrap_or_default();
            if v.fract() == 0.0 { format!("{v:.1}") } else { v.to_string() }
        }
        serde_json::Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}

pub fn localized(plugin: &Plugin) -> bool {
    plugin.header.as_ref().is_some_and(|h| h["flags"]["localized"].as_bool().unwrap_or(false))
}

/// The header was not read: no header on an available file, or a review notice says so.
pub fn unreadable(plugin: &Plugin, issues: &[String]) -> bool {
    if plugin.path.is_empty() {
        return false;
    }
    let name = fold(&plugin.name);
    plugin.header.is_none()
        || issues.iter().any(|i| {
            let i = fold(i);
            i.contains(&name) && (i.contains("could not be read") || i.contains("cannot read"))
        })
}

/// Masters not enabled earlier in `order`; empty for a disabled plugin or unknown masters.
pub fn missing_masters(plugin: &Plugin, order: &[String], active: &BTreeSet<String>) -> Vec<String> {
    let key = fold(&plugin.name);
    if !active.contains(&key) {
        return Vec::new();
    }
    let masters: Vec<String> = match (&plugin.masters, plugin.header.as_ref().and_then(|h| h["masters"].as_array())) {
        (Some(m), _) => m.clone(),
        (None, Some(m)) => m.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect(),
        _ => return Vec::new(),
    };
    let own = order.iter().position(|n| fold(n) == key).unwrap_or(order.len());
    masters
        .into_iter()
        .filter(|m| {
            let m = fold(m);
            !order.iter().take(own).any(|n| fold(n) == m && active.contains(&m))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugin_keys::tests::catalog;

    #[test]
    fn missing_masters_need_an_earlier_enabled_master() {
        let plugins = catalog().plugins;
        let order: Vec<String> = plugins.iter().map(|p| p.name.clone()).collect();
        let mut active: BTreeSet<String> = order.iter().map(|n| fold(n)).collect();
        assert!(missing_masters(&plugins[1], &order, &active).is_empty());
        active.remove("core.esm");
        assert_eq!(missing_masters(&plugins[1], &order, &active), ["Core.esm"]);
        let reversed: Vec<String> = order.iter().rev().cloned().collect();
        active.insert("core.esm".into());
        assert_eq!(missing_masters(&plugins[1], &reversed, &active), ["Core.esm"]);
    }

    #[test]
    fn unreadable_follows_headers_and_notices() {
        let mut plugins = catalog().plugins;
        assert!(!unreadable(&plugins[1], &[]));
        assert!(unreadable(&plugins[1], &["Alpha.esp header could not be read; its masters are unknown".into()]));
        plugins[2].header = None;
        assert!(unreadable(&plugins[2], &[]));
    }
}
