//! SnowEditor — core library.
//!
//! The binary in `main.rs` is a thin launcher around the modules defined here so
//! that every piece of editor logic can be tested without opening a window.

pub mod app;
pub mod app_icon;
pub mod config;
pub mod diff;
pub mod drafts;
pub mod editor;
pub mod git;
pub mod icons;
pub mod platform;
pub mod symbols;
pub mod syntax;
pub mod task;
pub mod tasks_config;
pub mod theme;
pub mod watch;
pub mod workspace;
