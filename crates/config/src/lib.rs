//! Formats and lookup rules of Sublime Text configuration files.

pub mod json;
pub mod packages;
pub mod plist;
pub mod settings;
pub mod value;
pub mod xml;
pub mod yaml;
pub mod zip;

pub use packages::Packages;
pub use settings::Settings;
pub use value::{Map, Value};

#[cfg(test)]
mod tests;
