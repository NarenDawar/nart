//! Blind A/B comparison: two local models answer the same prompt, and the
//! person picks the better answer before learning which model wrote which.
//!
//! A comparison borrows the one local engine through the engine router
//! (`EngineRouter::engine_for_model`) while holding the stream slot
//! `chat::service::COMPARE_SLOT`, so it never stops a model a page is
//! writing with, and no page stops the model it is writing with.

/// `delete_model` while a comparison runs (any model: its sides may load
/// either one at any moment).
pub const MSG_COMPARE_RUNNING: &str =
    "A comparison is running. Wait for it to finish, then try again.";
