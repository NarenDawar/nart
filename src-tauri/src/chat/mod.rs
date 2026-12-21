//! Conversation tree walking and prompt assembly.
//!
//! - `tree` reads branches (root to leaf paths, sibling position, newest leaf).
//! - `attachments` reads text and PDF files and holds them until a message is sent.
//! - `export` writes pages to Markdown or JSON files.
//! - `images` turns picture files into small JPEGs for the model.
//! - `memory` measures how full the model's memory is and condenses old turns.
//! - `prompt` turns a path plus condensations into the messages sent to the model.
//! - `service` sends messages, streams replies and reads threads (no Tauri types).
//! - `titles` names a conversation after its first exchange.
//! - `about_suggest` offers a lasting fact when the person says something about themselves.

pub mod about_suggest;
pub mod attachments;
pub mod canvas;
pub mod export;
pub mod images;
pub mod memory;
pub mod prompt;
pub mod service;
pub mod titles;
pub mod tree;
