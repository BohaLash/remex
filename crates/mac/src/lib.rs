//! The macOS application: windows, Metal drawing, fonts and input.
#![cfg(target_os = "macos")]

mod atlas;
pub mod fonts;
mod keys;
mod menubar;
pub mod metal;
mod shell;
pub mod spelling;
mod tabs;
mod view;
mod watch;

pub use shell::{Options, run, since_start};
