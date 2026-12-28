//! Text storage for Remex.
//!
//! [`Rope`] is a persistent (cheaply clonable) balanced tree of text leaves. A
//! leaf either points into memory or at a range of a file on disk, which is
//! how files far larger than RAM can be opened and edited: only the edits, the
//! tree and a small block cache are held in memory.

pub mod encoding;
pub mod metrics;
pub mod rope;
pub mod save;
pub mod search;
pub mod source;

pub use encoding::{Encoding, LineEnding};
pub use metrics::Metrics;
pub use rope::{Edit, Places, Rope};
pub use source::FileSource;

#[cfg(test)]
mod tests;
