//! Core library for iosforge: build, simulate, test, and deploy iOS apps
//! from Linux and Windows (WSL 2) without a Mac.

pub mod builder;
pub mod cli;
pub mod config;
pub mod deploy;
pub mod detect;
pub mod doctor;
pub mod error;
pub mod paths;
pub mod scaffold;
pub mod ship;
pub mod signing;
pub mod simulator;
pub mod templates;
pub mod toolchain;
pub mod ui_server;
pub mod update;
pub mod util;
pub mod watcher;
pub mod watchos;
pub mod web;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
