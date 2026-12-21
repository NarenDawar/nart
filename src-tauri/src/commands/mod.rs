//! Tauri commands. Each one unwraps app state and calls a service function;
//! the logic lives in the service modules so it can be tested without Tauri.

pub mod about;
pub mod canvas;
pub mod chat;
pub mod compare;
pub mod connections;
pub mod conversations;
pub mod faster_engine;
pub mod first_run;
pub mod library;
pub mod passphrase;
pub mod picture_addon;
pub mod presets;
pub mod privacy;
pub mod projects;
pub mod rag;
pub mod remote;
pub mod search_model;
pub mod settings;
pub mod updates;
pub mod voice;
