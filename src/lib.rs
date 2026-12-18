//! SnowEditor — core library.
//!
//! The binary in `main.rs` is a thin launcher around the modules defined here so
//! that every piece of editor logic can be tested without opening a window.
//!
//! Modules are grouped by domain: `app` (UI shell), `editor`, `git`, `tasks`,
//! `workspace`, `config`, `syntax` and `ui`.

pub mod app;
pub mod config;
pub mod editor;
pub mod git;
pub mod syntax;
pub mod tasks;
pub mod ui;
pub mod workspace;
