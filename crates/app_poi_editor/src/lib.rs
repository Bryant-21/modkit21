//! Editor for Fusion World locations: places made of a list of game objects, stored as one JSON file.

pub mod catalog;
pub mod check;
pub mod document;
mod panels;
pub mod pose;
pub mod scene;
pub mod workspace;

pub use workspace::workspace;
