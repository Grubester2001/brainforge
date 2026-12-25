//! BrainForge application: the window, vault picker, workspace, editor and viewers.
//!
//! The `brainforge` binary in `main.rs` only sets up logging and starts the window;
//! everything else lives in this library so benchmarks and tests can use it.

pub mod app;
pub mod appearance;
pub mod attachments;
pub mod bases;
pub mod canvas;
pub mod commands;
pub mod config;
pub mod crash;
pub mod diagrams;
pub mod editor;
pub mod fonts;
pub mod fuzzy;
pub mod graph;
pub mod i18n;
pub mod icons;
pub mod logging;
pub mod media;
pub mod modules;
pub mod palette;
pub mod picker;
pub mod plugin_ui;
pub mod reading;
pub mod recovery;
pub mod search;
pub mod theme;
pub mod user_files;
pub mod workspace;
