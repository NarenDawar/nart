//! The single network door. Every outbound request in the app goes through
//! `NetDoor`, which logs it (host, purpose, size) and announces it to the UI.
//! `scripts/check-no-direct-http.ps1` fails CI if `reqwest::` is used anywhere else.

pub mod download;

use crate::brand;
use crate::error::{AppError, Result};
use crate::store::network_log::{self, NetLogEntry};
use crate::store::{Store, now_ms};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use tokio::sync::broadcast;
use url::Url;

/// The only reasons the app may go online.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    ModelDownload,
    HuggingFaceSearch,
    UpdateCheck,
}

impl Purpose {
    /// Plain-language label stored in the network log and shown to the user.
    pub fn label(self) -> &'static str {
        match self {
            Purpose::ModelDownload => "model download",
            Purpose::HuggingFaceSearch => "Hugging Face search",
            Purpose::UpdateCheck => "update check",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NetActivity {
    Started { host: String, purpose: Purpose },
    Finished { host: String },
}

pub struct NetDoor {
    client: reqwest::Client,
    store: Arc<Store>,
    events: broadcast::Sender<NetActivity>,
    /// Requests in flight right now (a long body download counts until its
    /// last byte). The status line reads this, so it never drifts.
    active: Arc<AtomicU32>,
}

/// Sends `NetActivity::Finished` when dropped, so a long body download
/// keeps the "online" indicator lit until the last byte arrives.
pub struct ActivityGuard {
    host: String,
    events: broadcast::Sender<NetActivity>,
    active: Arc<AtomicU32>,
}

impl Drop for ActivityGuard {
    fn drop(&mut self) {
        self.active.fetch_sub(1, Ordering::SeqCst);
        let _ = self.events.send(NetActivity::Finished {
            host: self.host.clone(),
        });
    }
}

impl NetDoor {
    pub fn new(store: Arc<Store>) -> Result<Self> {
        let client = reqwest::Client::builder()
            .user_agent(format!("{}/{}", brand::APP_NAME, env!("CARGO_PKG_VERSION")))
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(std::time::Duration::from_secs(15))
            .read_timeout(std::time::Duration::from_secs(60))
            .build()
            .map_err(|e| AppError::Network(e.to_string()))?;
        let (events, _) = broadcast::channel(64);
        Ok(NetDoor {
            client,
            store,
            events,
            active: Arc::new(AtomicU32::new(0)),
        })
    }

    /// How many requests are in flight right now.
    pub fn active(&self) -> u32 {
        self.active.load(Ordering::SeqCst)
    }

    pub fn activity(&self) -> broadcast::Receiver<NetActivity> {
        self.events.subscribe()
    }

    /// A logged GET. `Finished` is sent once the response headers arrive.
    pub async fn get(&self, url: &Url, purpose: Purpose) -> Result<reqwest::Response> {
        let (resp, _guard) = self.get_ranged(url, purpose, None).await?;
        Ok(resp)
    }

    /// A logged GET, optionally resuming from byte `range_from`. Redirects are
    /// followed by hand (up to 10) so every hop is logged under the host that
    /// answered, and the log shows which host the bytes really came from. The
    /// returned guard ends the activity of the final hop when dropped.
    pub async fn get_ranged(
        &self,
        url: &Url,
        purpose: Purpose,
        range_from: Option<u64>,
    ) -> Result<(reqwest::Response, ActivityGuard)> {
        let mut current = url.clone();
        for _ in 0..=MAX_REDIRECTS {
            let host = current.host_str().unwrap_or("unknown").to_string();
            // Counted before the event goes out, so a listener that reads the
            // count on `Started` never sees zero.
            self.active.fetch_add(1, Ordering::SeqCst);
            let guard = ActivityGuard {
                host: host.clone(),
                events: self.events.clone(),
                active: self.active.clone(),
            };
            let _ = self.events.send(NetActivity::Started {
                host: host.clone(),
                purpose,
            });
            let mut req = self.client.get(current.clone());
            if let Some(from) = range_from {
                req = req.header(reqwest::header::RANGE, format!("bytes={from}-"));
            }
            let result = req.send().await;
            let (status, bytes_in) = match &result {
                Ok(r) => (
                    i64::from(r.status().as_u16()),
                    r.content_length().unwrap_or(0),
                ),
                Err(_) => (0, 0),
            };
            network_log::append(
                &self.store,
                NetLogEntry {
                    at: now_ms(),
                    host: host.clone(),
                    purpose: purpose.label().to_string(),
                    method: "GET".into(),
                    bytes_in: bytes_in as i64,
                    bytes_out: 0,
                    status,
                },
            )?;
            let resp = result.map_err(|e| {
                AppError::Network(format!(
                    "Could not reach {host}. Check the internet connection and try again. ({e})"
                ))
            })?;
            if resp.status().is_redirection()
                && let Some(next) = resp
                    .headers()
                    .get(reqwest::header::LOCATION)
                    .and_then(|v| v.to_str().ok())
                    .and_then(|loc| current.join(loc).ok())
            {
                current = next;
                continue;
            }
            return Ok((resp, guard));
        }
        Err(AppError::Network(
            "The download address redirected too many times. Try again later.".into(),
        ))
    }
}

const MAX_REDIRECTS: usize = 10;

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::store::testutil::fresh;
    use httpmock::prelude::*;

    pub(crate) fn door() -> (tempfile::TempDir, Arc<Store>, NetDoor) {
        let (d, _k, s) = fresh();
        let s = Arc::new(s);
        let door = NetDoor::new(s.clone()).unwrap();
        (d, s, door)
    }

    #[tokio::test]
    async fn every_request_is_logged() {
        let (_d, store, door) = door();
        let server = MockServer::start_async().await;
        server
            .mock_async(|when, then| {
                when.method(GET).path("/x").header(
                    "user-agent",
                    format!("{}/{}", brand::APP_NAME, env!("CARGO_PKG_VERSION")),
                );
                then.status(200).body("hello");
            })
            .await;
        let url = Url::parse(&server.url("/x")).unwrap();
        let resp = door.get(&url, Purpose::HuggingFaceSearch).await.unwrap();
        assert_eq!(resp.status(), 200);
        let rows = network_log::list(&store, 10).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].host, "127.0.0.1");
        assert_eq!(rows[0].purpose, "Hugging Face search");
        assert_eq!(rows[0].method, "GET");
        assert_eq!(rows[0].status, 200);
        assert_eq!(rows[0].bytes_in, 5);
    }

    #[tokio::test]
    async fn failed_request_is_logged_with_status_zero() {
        let (_d, store, door) = door();
        let url = Url::parse("http://127.0.0.1:1/").unwrap();
        let err = door.get(&url, Purpose::UpdateCheck).await.unwrap_err();
        assert!(matches!(err, AppError::Network(_)));
        let rows = network_log::list(&store, 10).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].status, 0);
    }

    #[tokio::test]
    async fn activity_events_bracket_the_request() {
        let (_d, _s, door) = door();
        let mut rx = door.activity();
        let server = MockServer::start_async().await;
        server
            .mock_async(|when, then| {
                when.method(GET).path("/y");
                then.status(200).body("ok");
            })
            .await;
        let url = Url::parse(&server.url("/y")).unwrap();
        door.get(&url, Purpose::UpdateCheck).await.unwrap();
        assert_eq!(
            rx.recv().await.unwrap(),
            NetActivity::Started {
                host: "127.0.0.1".into(),
                purpose: Purpose::UpdateCheck
            }
        );
        assert_eq!(
            rx.recv().await.unwrap(),
            NetActivity::Finished {
                host: "127.0.0.1".into()
            }
        );
    }

    #[tokio::test]
    async fn active_counts_a_request_until_its_guard_drops() {
        let (_d, _s, door) = door();
        let server = MockServer::start_async().await;
        server
            .mock_async(|when, then| {
                when.method(GET).path("/z");
                then.status(200).body("ok");
            })
            .await;
        let url = Url::parse(&server.url("/z")).unwrap();
        assert_eq!(door.active(), 0);
        let (_resp, guard) = door
            .get_ranged(&url, Purpose::ModelDownload, None)
            .await
            .unwrap();
        assert_eq!(door.active(), 1);
        drop(guard);
        assert_eq!(door.active(), 0);
        // A failed request does not leave the count raised.
        let dead = Url::parse("http://127.0.0.1:1/").unwrap();
        assert!(door.get(&dead, Purpose::UpdateCheck).await.is_err());
        assert_eq!(door.active(), 0);
    }

    #[tokio::test]
    async fn redirect_logs_the_host_that_served_the_bytes() {
        let (_d, store, door) = door();
        let b = MockServer::start_async().await;
        b.mock_async(|when, then| {
            when.method(GET).path("/file");
            then.status(200).body("payload");
        })
        .await;
        let a = MockServer::start_async().await;
        let target = format!("http://localhost:{}/file", b.port());
        a.mock_async(|when, then| {
            when.method(GET).path("/start");
            then.status(302).header("location", &target);
        })
        .await;
        let url = Url::parse(&a.url("/start")).unwrap();
        let resp = door.get(&url, Purpose::ModelDownload).await.unwrap();
        assert_eq!(resp.text().await.unwrap(), "payload");
        let rows = network_log::list(&store, 10).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].host, "localhost");
        assert_eq!(rows[0].status, 200);
        assert_eq!(rows[1].host, "127.0.0.1");
        assert_eq!(rows[1].status, 302);
    }
}
