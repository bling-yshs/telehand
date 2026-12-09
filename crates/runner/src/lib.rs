//! Telehand runner: connects to a server and executes file tools locally.

mod client;
pub mod config;
mod watch;

pub use client::{RunExit, RunStatus, check_key, run, run_with_claude_config};
pub use config::RunnerConfig;
pub use watch::{ConfigWatcher, watch_config};
