//! The user interface of a window, independent of the platform: it turns the
//! state of the editor into shapes, and mouse events into commands.

pub mod atlas;
mod chrome;
pub mod controls;
pub mod float;
mod html;
pub mod menu;
mod overlay;
mod page;
pub mod paint;
mod panel;
pub mod scene;
mod text;
mod ui;

pub use scene::{Backend, FontId, FontMetrics, FontSpec, Instance, Rect, Scene, Sprite};
pub use text::mono_family;
pub use ui::{Blink, Button, Cursor, Ui};
