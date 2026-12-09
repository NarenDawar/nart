//! Blind A/B comparison: two local models answer the same prompt, and the
//! person picks the better answer before learning which model wrote which.
//!
//! A comparison borrows the one local engine through the engine router
//! (`EngineRouter::engine_for_model`) while holding the stream slot
//! `chat::service::COMPARE_SLOT`, so it never stops a model a page is
//! writing with, and no page stops the model it is writing with.

pub mod export;
pub mod keep;
pub mod run;

/// `delete_model` while a comparison runs (any model: its sides may load
/// either one at any moment).
pub const MSG_COMPARE_RUNNING: &str =
    "A comparison is running. Wait for it to finish, then try again.";

/// A comparison's model is gone (file or row). Blind: it names neither
/// model, so it does not tell which side was which before the vote.
pub const MSG_COMPARE_MODEL_UNAVAILABLE: &str =
    "One of the two models isn't available now. Check Settings, under Models, then try again.";

/// The name the engine status shows while a comparison loads a side
/// ("Loading a model…"), so the status line never names either model.
pub const COMPARE_LOADING_NAME: &str = "a model";
