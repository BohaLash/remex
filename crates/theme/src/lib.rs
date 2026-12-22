//! Color schemes (`.sublime-color-scheme`, `.tmTheme`) and UI themes
//! (`.sublime-theme`).

mod color;
mod png;
mod scheme;
mod theme;

pub use color::{Color, Vars};
pub use png::{Image, decode as decode_png};
pub use scheme::{ColorScheme, Style};
pub use theme::{Attrs, Layer, Node, Props, Theme, Tween};

#[cfg(test)]
mod tests;
