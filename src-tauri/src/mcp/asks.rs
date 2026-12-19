//! Pending approval questions for connection tool calls, owned by `Manager`.
use super::manager::Manager;
use serde::Deserialize;
use std::collections::HashMap;
use tokio::sync::oneshot;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum Decision {
    Once,
    Always,
    Deny,
}

impl Manager {
    /// Waits for the person's answer. Replaces any older ask for the same key.
    pub fn ask(&self, reply: i64, call_id: &str) -> oneshot::Receiver<Decision> {
        let (tx, rx) = oneshot::channel();
        let mut asks: std::sync::MutexGuard<'_, HashMap<(i64, String), oneshot::Sender<Decision>>> =
            self.asks.lock().unwrap_or_else(|e| e.into_inner());
        asks.insert((reply, call_id.to_string()), tx);
        rx
    }

    /// `false` when nothing was waiting for this key.
    pub fn answer(&self, reply: i64, call_id: &str, d: Decision) -> bool {
        let tx = {
            let mut asks = self.asks.lock().unwrap_or_else(|e| e.into_inner());
            asks.remove(&(reply, call_id.to_string()))
        };
        match tx {
            Some(tx) => tx.send(d).is_ok(),
            None => false,
        }
    }

    /// Clears every pending ask for `reply`; their receivers end with an error.
    pub fn drop_asks(&self, reply: i64) {
        let mut asks = self.asks.lock().unwrap_or_else(|e| e.into_inner());
        asks.retain(|(r, _), _| *r != reply);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn ask_then_answer_reaches_the_receiver() {
        let m = Manager::default();
        let rx = m.ask(7, "call-1");
        assert!(m.answer(7, "call-1", Decision::Always));
        assert_eq!(rx.await.unwrap(), Decision::Always);
        // The ask is consumed.
        assert!(!m.answer(7, "call-1", Decision::Once));
    }

    #[test]
    fn answering_an_unknown_ask_is_false() {
        let m = Manager::default();
        assert!(!m.answer(1, "nope", Decision::Deny));
        let _rx = m.ask(2, "c");
        assert!(!m.answer(1, "c", Decision::Deny));
        assert!(!m.answer(2, "other", Decision::Deny));
    }

    #[tokio::test]
    async fn drop_asks_ends_receivers_with_an_error() {
        let m = Manager::default();
        let rx = m.ask(3, "c");
        let other = m.ask(4, "c");
        m.drop_asks(3);
        assert!(rx.await.is_err());
        assert!(m.answer(4, "c", Decision::Once));
        assert_eq!(other.await.unwrap(), Decision::Once);
    }

    #[tokio::test]
    async fn a_new_ask_replaces_an_older_one_with_the_same_key() {
        let m = Manager::default();
        let old = m.ask(5, "c");
        let new = m.ask(5, "c");
        assert!(old.await.is_err());
        assert!(m.answer(5, "c", Decision::Deny));
        assert_eq!(new.await.unwrap(), Decision::Deny);
    }

    #[test]
    fn decision_reads_lowercase_names() {
        assert_eq!(
            serde_json::from_str::<Decision>(r#""once""#).unwrap(),
            Decision::Once
        );
        assert_eq!(
            serde_json::from_str::<Decision>(r#""always""#).unwrap(),
            Decision::Always
        );
        assert_eq!(
            serde_json::from_str::<Decision>(r#""deny""#).unwrap(),
            Decision::Deny
        );
    }
}
