pub mod navigation;
pub mod record_view;
pub mod workspace;
pub mod state;
pub mod jobs;
pub mod history;
pub mod loading;
pub mod save_export;
pub mod close;
pub mod backup;
pub mod analysis;
pub mod overview;
pub mod nav_tree;
pub mod selection;
pub mod patch_ui;
pub mod context_menus;
pub mod copy_ui;
pub mod master_ops;
pub mod record_panel;
pub mod field_widgets;
pub mod field_commit;
pub mod info_tabs;
pub mod fixtures;
pub(crate) mod test_support;
#[cfg(test)]
mod e2e;

pub use workspace::EspEditorWorkspace;
