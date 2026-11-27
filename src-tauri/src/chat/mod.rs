//! Conversation tree walking and prompt assembly.
//!
//! - `tree` reads branches (root to leaf paths, sibling position, newest leaf).
//! - `memory` measures how full the model's memory is and condenses old turns.
//! - `prompt` turns a path plus condensations into the messages sent to the model.

pub mod memory;
pub mod prompt;
pub mod tree;
