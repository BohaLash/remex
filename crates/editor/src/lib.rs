//! The editor without its user interface: buffers, views, windows and all
//! commands. Everything runs on one thread and can be tested without a screen.

pub mod api;
pub mod app;
pub mod buffer;
mod cmd_app;
pub mod cmd_diff;
pub mod cmd_find;
pub mod cmd_fold;
mod cmd_lines;
mod cmd_marks;
pub mod cmd_select;
mod cmd_snippet;
pub mod cmd_text;
pub mod cmd_window;
pub mod complete;
pub mod context;
pub mod disk;
pub mod exec;
pub mod files;
pub mod find;
pub mod fuzzy;
pub mod highlight;
pub mod ime;
mod import;
pub mod keymap;
pub mod layout;
pub mod metadata;
pub mod motion;
pub mod page;
pub mod phantom;
pub mod plugin;
pub mod prefs;
pub mod preload;
pub mod project;
pub mod quick;
pub mod region;
pub mod sidebar;
pub mod snippet;
pub mod symbols;
pub mod view;
pub mod walk;
pub mod window;

pub use app::{App, Effect, Platform};
pub use region::{Region, Selection};
pub use view::ViewId;
pub use window::WindowId;
