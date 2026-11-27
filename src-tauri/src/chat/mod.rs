//! Conversation tree walking and prompt assembly.
//!
//! - `tree` reads branches (root to leaf paths, sibling position, newest leaf).
//! - `prompt` turns a path plus condensations into the messages sent to the model.

pub mod prompt;
pub mod tree;
