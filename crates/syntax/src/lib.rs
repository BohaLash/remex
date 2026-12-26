//! Syntax highlighting with `.sublime-syntax` and `.tmLanguage` grammars.
//!
//! [`SyntaxSet`] indexes the available syntaxes and compiles their contexts on
//! demand. [`Parser`] turns lines into [`Span`]s of interned scope stacks,
//! carrying a cheap [`State`] from line to line.

mod engine;
mod grammar;
mod scope;
mod selector;
mod set;
mod tm;

pub use engine::{Parser, Span, State};
pub use scope::{ScopeStack, scope_names, scope_string};
pub use selector::Selector;
pub use set::{SyntaxInfo, SyntaxSet, index_to_json};

#[cfg(test)]
mod tests;
