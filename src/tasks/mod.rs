//! Developer tasks: resolve Cargo / script commands and run them with
//! streamed stdout/stderr for the output drawer.
//!
//! This module is the public façade for the `tasks` domain:
//!
//! - [`config`] — task specifications, built-in resolution and `tasks.json`.
//! - `runner` — task execution coordination and lifecycle.
//! - `process` — process spawning, monitoring, exit status and process-tree
//!   cancellation (platform-specific code is isolated there).
//! - `output` — stdout/stderr reader threads, events and line formatting.
//!
//! Processes run without a console window on Windows. Stopping or dropping a
//! [`RunningTask`] terminates the whole process tree, descendants included, and
//! leaves no reader threads blocked on output pipes inherited by descendants.

pub mod config;
mod output;
mod process;
mod runner;

pub use config::{TaskKind, TaskSpec, default_task, find_cargo_dir, resolve_task, shell_spec};
pub use output::{OutputStream, TaskEvent};
pub use runner::{RunningTask, spawn};
