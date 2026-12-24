pub mod actions;
pub mod fixtures;
pub mod panels;
pub mod tabs;
pub mod release_metadata;
pub mod plugin_edit;
pub mod mod_info;
pub mod mod_settings;
pub mod progress;
pub mod app;
pub mod settings;
pub mod runner;
pub mod selector;
pub mod popups;
pub mod refresh;
pub mod addon_registry;
pub mod workspace;

pub use workspace::ModBuilderWorkspace;

#[cfg(test)]
pub(crate) mod test_support;

/// `\n` becomes `\r\n` on Windows, so saved files use CRLF there.
pub fn text_mode(text: &str) -> String {
    if cfg!(windows) { text.replace('\n', "\r\n") } else { text.to_string() }
}
