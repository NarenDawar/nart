//! The single network door. Every outbound request in the app goes through
//! `NetDoor`, which logs it (host, purpose, size) and announces it to the UI.
//! `scripts/check-no-direct-http.ps1` fails CI if `reqwest::` is used anywhere else.

pub mod download;
pub mod guard;
pub mod remote;
pub mod secret;

pub use secret::Secret;

use crate::brand;
use crate::error::{AppError, Result};
use crate::store::network_log::{self, NetLogEntry};
use crate::store::{Store, now_ms};
use futures_util::StreamExt;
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
    /// Downloading an update's installer, after the person chose to install it.
    UpdateDownload,
    /// Downloading the optional faster engine, after the person asked for it.
    EngineDownload,
    /// Downloading the small embedding model used for meaning search.
    SearchModelDownload,
    /// Downloading the speech model used for dictation.
    SpeechModelDownload,
    /// Every request to a remote engine (props, tokenize, chat).
    RemoteEngine,
    /// A web search the model ran on a message the person sent with Web on.
    WebSearch,
    /// A web page the model read on a message the person sent with Web on.
    WebPage,
}

impl Purpose {
    /// Plain-language label stored in the network log and shown to the user.
    pub fn label(self) -> &'static str {
        match self {
            Purpose::ModelDownload => "model download",
            Purpose::HuggingFaceSearch => "Hugging Face search",
            Purpose::UpdateCheck => "update check",
            Purpose::UpdateDownload => "update download",
            Purpose::EngineDownload => "Downloading the faster engine",
            Purpose::SearchModelDownload => "Downloading the search model",
            Purpose::SpeechModelDownload => "Downloading the speech model",
            Purpose::RemoteEngine => "Remote engine",
            Purpose::WebSearch => "Web search",
            Purpose::WebPage => "Reading a web page",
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
    /// For remote engines (`net::remote`): no read timeout of its own, since
    /// each read gets its own silence limit there.
    remote_client: reqwest::Client,
    /// Longest silence between reads of a remote answer.
    remote_idle: std::time::Duration,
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
        let not_ready = |e: reqwest::Error| {
            crate::log_error!("network client could not be set up: {e}");
            AppError::Network(
                "The app could not get ready to go online. Close the app and open it again.".into(),
            )
        };
        let user_agent = format!("{}/{}", brand::APP_NAME, env!("CARGO_PKG_VERSION"));
        let client = reqwest::Client::builder()
            .user_agent(user_agent.clone())
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(std::time::Duration::from_secs(15))
            .read_timeout(std::time::Duration::from_secs(60))
            .build()
            .map_err(not_ready)?;
        // No proxy from the environment: the remote engine's key goes
        // straight to the engine, never through a proxy someone else set.
        let remote_client = reqwest::Client::builder()
            .user_agent(user_agent)
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(remote::REMOTE_CONNECT_TIMEOUT)
            .build()
            .map_err(not_ready)?;
        let (events, _) = broadcast::channel(64);
        Ok(NetDoor {
            client,
            remote_client,
            remote_idle: remote::REMOTE_IDLE_TIMEOUT,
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

    /// A logged GET of a small answer (JSON, a web page). Returns the status
    /// and the body. The body is only read for a success status, and reading
    /// stops with an error once it passes `max_bytes`, so a server cannot make
    /// the app hold an endless answer in memory.
    pub async fn get_limited(
        &self,
        url: &Url,
        purpose: Purpose,
        max_bytes: usize,
    ) -> Result<(u16, Vec<u8>)> {
        let (resp, _guard) = self.get_ranged(url, purpose, None).await?;
        let status = resp.status().as_u16();
        if !resp.status().is_success() {
            return Ok((status, Vec::new()));
        }
        let body = read_limited(resp, max_bytes).await?;
        Ok((status, body))
    }

    /// Like `get_limited`, for an address the model chose (a web page).
    /// Every hop, the first included, must pass `guard::public_url`, so a
    /// page can never point the app at this computer or the local network.
    pub async fn get_public_limited(
        &self,
        url: &Url,
        purpose: Purpose,
        max_bytes: usize,
    ) -> Result<PublicPage> {
        self.get_checked_limited(url, purpose, max_bytes, &|u: Url| {
            Box::pin(async move { guard::public_url(&u).await })
        })
        .await
    }

    async fn get_checked_limited(
        &self,
        url: &Url,
        purpose: Purpose,
        max_bytes: usize,
        check: &HopCheck,
    ) -> Result<PublicPage> {
        let (resp, _guard) = self
            .get_ranged_checked(url, purpose, None, Some(check))
            .await?;
        let status = resp.status().as_u16();
        let content_type = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        let body = if resp.status().is_success() {
            read_limited(resp, max_bytes).await?
        } else {
            Vec::new()
        };
        Ok(PublicPage {
            status,
            content_type,
            body,
        })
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
        self.get_ranged_checked(url, purpose, range_from, None)
            .await
    }

    /// `get_ranged`, with an optional `check` run before every request
    /// (hop 0 and each redirect). A refused hop is never sent.
    async fn get_ranged_checked(
        &self,
        url: &Url,
        purpose: Purpose,
        range_from: Option<u64>,
        check: Option<&HopCheck>,
    ) -> Result<(reqwest::Response, ActivityGuard)> {
        let mut current = url.clone();
        for _ in 0..=MAX_REDIRECTS {
            let host = current.host_str().unwrap_or("unknown").to_string();
            if let Some(check) = check
                && let Err(why) = check(current.clone()).await
            {
                crate::log_error!("refused to open an address on {host}: {why}");
                return Err(AppError::Network(why));
            }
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
            let unanswered = UnansweredLog::new(&self.store, &host, purpose);
            let result = req.send().await;
            unanswered.answered();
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
                // The raw reason is for the log only; its address is left out (it may carry a query).
                crate::log_error!("request to {host} failed: {}", e.without_url());
                AppError::Network(format!(
                    "Could not reach {host}. Check the internet connection and try again."
                ))
            })?;
            if resp.status().is_redirection()
                && let Some(next) = resp
                    .headers()
                    .get(reqwest::header::LOCATION)
                    .and_then(|v| v.to_str().ok())
                    .and_then(|loc| current.join(loc).ok())
            {
                if let Err(why) = hop_allowed(url, &current, &next) {
                    crate::log_error!(
                        "refused a redirect from {host} to {}: {why}",
                        next.host_str().unwrap_or("an unknown host")
                    );
                    return Err(AppError::Network(format!(
                        "{host} sent the download somewhere this app will not follow. Try again later."
                    )));
                }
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

/// Logs a request that was given up before its answer came (the person
/// stopped it): it may already have left this computer. Dropped without
/// `answered`, it writes the same line as a request that failed.
struct UnansweredLog<'a> {
    store: &'a Store,
    host: &'a str,
    purpose: Purpose,
    waiting: bool,
}

impl<'a> UnansweredLog<'a> {
    fn new(store: &'a Store, host: &'a str, purpose: Purpose) -> Self {
        Self {
            store,
            host,
            purpose,
            waiting: true,
        }
    }

    fn answered(mut self) {
        self.waiting = false;
    }
}

impl Drop for UnansweredLog<'_> {
    fn drop(&mut self) {
        if !self.waiting {
            return;
        }
        let entry = NetLogEntry {
            at: now_ms(),
            host: self.host.to_string(),
            purpose: self.purpose.label().to_string(),
            method: "GET".into(),
            bytes_in: 0,
            bytes_out: 0,
            status: 0,
        };
        if let Err(e) = network_log::append(self.store, entry) {
            crate::log_error!("could not log a stopped request: {e}");
        }
    }
}

const MAX_REDIRECTS: usize = 10;

/// Whether a redirect from `prev` to `next` may be followed, for a request
/// that started at `start`. Refused, with the reason for the log:
/// - anything but http or https;
/// - https to plain http (a downgrade anyone on the network could read or change);
/// - a public server pointing at this computer or the local network
///   (loopback, private, link-local addresses, `localhost`). A request that
///   started on such an address may stay there (the tests do).
fn hop_allowed(start: &Url, prev: &Url, next: &Url) -> std::result::Result<(), &'static str> {
    if !matches!(next.scheme(), "http" | "https") {
        return Err("not a web address");
    }
    if prev.scheme() == "https" && next.scheme() == "http" {
        return Err("https to plain http");
    }
    if is_local_host(next) && !is_local_host(start) {
        return Err("a public server pointed at this computer or the local network");
    }
    Ok(())
}

use guard::is_local_host;

/// Checks an address before a request goes out (see `get_ranged_checked`).
type HopCheck = dyn Fn(Url) -> futures_util::future::BoxFuture<'static, std::result::Result<(), String>>
    + Send
    + Sync;

/// What `get_public_limited` read. `body` is empty unless `status` is a success.
#[derive(Debug)]
pub struct PublicPage {
    pub status: u16,
    pub content_type: Option<String>,
    pub body: Vec<u8>,
}

/// Reads a whole body, failing once it passes `max_bytes`, so a server cannot
/// make the app hold an endless answer in memory.
async fn read_limited(resp: reqwest::Response, max_bytes: usize) -> Result<Vec<u8>> {
    let host = resp.url().host_str().unwrap_or("unknown").to_string();
    let too_big = || {
        AppError::Network(format!(
            "{host} sent far more data than expected, so the app stopped reading it. Try again later."
        ))
    };
    if resp.content_length().is_some_and(|n| n > max_bytes as u64) {
        return Err(too_big());
    }
    let mut body = Vec::new();
    let mut stream = resp.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| {
            crate::log_error!("answer from {host} dropped: {}", e.without_url());
            AppError::Network(format!(
                "The connection to {host} dropped. Check the internet connection and try again."
            ))
        })?;
        if body.len().saturating_add(chunk.len()) > max_bytes {
            return Err(too_big());
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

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
    async fn get_limited_stops_at_the_cap_and_skips_error_bodies() {
        let (_d, _s, door) = door();
        let server = MockServer::start_async().await;
        server
            .mock_async(|when, then| {
                when.method(GET).path("/ok");
                then.status(200).body("12345");
            })
            .await;
        server
            .mock_async(|when, then| {
                when.method(GET).path("/missing");
                then.status(404).body("a long error page");
            })
            .await;
        let get = |p: &str, cap: usize| {
            let url = Url::parse(&server.url(p)).unwrap();
            let door = &door;
            async move {
                door.get_limited(&url, Purpose::HuggingFaceSearch, cap)
                    .await
            }
        };
        assert_eq!(get("/ok", 5).await.unwrap(), (200, b"12345".to_vec()));
        let err = get("/ok", 4).await.unwrap_err();
        let m = err.to_string();
        assert!(
            m.contains("stopped reading") && m.contains("Try again"),
            "{m}"
        );
        assert_eq!(get("/missing", 5).await.unwrap(), (404, Vec::new()));
        assert_eq!(door.active(), 0);
    }

    #[test]
    fn redirects_never_downgrade_or_turn_inward() {
        let u = |s: &str| Url::parse(s).unwrap();
        let hf = u("https://huggingface.co/a/resolve/x/m.gguf");
        assert!(hop_allowed(&hf, &hf, &u("https://cdn-lfs.hf.co/m.gguf")).is_ok());
        assert_eq!(
            hop_allowed(&hf, &hf, &u("http://cdn-lfs.hf.co/m.gguf")),
            Err("https to plain http")
        );
        for inward in [
            "https://127.0.0.1:8080/x",
            "https://localhost/x",
            "https://api.localhost/x",
            "https://10.0.0.5/x",
            "https://172.16.3.4/x",
            "https://192.168.1.1/x",
            "https://169.254.169.254/latest/meta-data",
            "https://0.0.0.0/x",
            "https://[::1]/x",
            "https://[fd00::1]/x",
            "https://[fe80::1]/x",
            "https://[::ffff:127.0.0.1]/x",
        ] {
            assert!(hop_allowed(&hf, &hf, &u(inward)).is_err(), "{inward}");
        }
        assert!(hop_allowed(&hf, &hf, &u("ftp://example.com/x")).is_err());
        // Plain http to http on public hosts is not a downgrade.
        let plain = u("http://example.com/x");
        assert!(hop_allowed(&plain, &plain, &u("http://example.org/x")).is_ok());
        // A request that started on this computer may stay there.
        let local = u("http://127.0.0.1:5000/start");
        assert!(hop_allowed(&local, &local, &u("http://localhost:5001/file")).is_ok());
    }

    #[tokio::test]
    async fn a_refused_redirect_is_logged_and_plain() {
        let (_d, store, door) = door();
        let a = MockServer::start_async().await;
        a.mock_async(|when, then| {
            when.method(GET).path("/start");
            then.status(302)
                .header("location", "ftp://example.com/m.gguf");
        })
        .await;
        let url = Url::parse(&a.url("/start")).unwrap();
        let err = door.get(&url, Purpose::ModelDownload).await.unwrap_err();
        let AppError::Network(m) = &err else {
            panic!("expected Network, got {err:?}");
        };
        assert!(m.contains("will not follow"), "{m}");
        assert!(!m.contains("ftp") && !m.contains("example.com"), "{m}");
        // The redirect itself is in the network log; nothing was fetched after it.
        let rows = network_log::list(&store, 10).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].status, 302);
        assert_eq!(door.active(), 0);
    }

    #[tokio::test]
    async fn an_unreachable_host_is_named_without_the_raw_error() {
        let (_d, _s, door) = door();
        let url = Url::parse("http://127.0.0.1:1/secret/path?q=1").unwrap();
        let err = door.get(&url, Purpose::UpdateCheck).await.unwrap_err();
        let m = err.to_string();
        assert!(m.contains("127.0.0.1") && m.contains("try again"), "{m}");
        assert!(!m.contains("secret") && !m.contains('('), "{m}");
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

    /// Allows the mock server (127.0.0.1) and refuses everything else the way
    /// `guard::public_url` refuses a local address.
    fn only_mock(
        u: Url,
    ) -> futures_util::future::BoxFuture<'static, std::result::Result<(), String>> {
        Box::pin(async move {
            if u.host_str() == Some("127.0.0.1") {
                Ok(())
            } else {
                Err(guard::MSG_LOCAL.to_string())
            }
        })
    }

    #[tokio::test]
    async fn redirect_to_local_is_refused() {
        let (_d, store, door) = door();
        let server = MockServer::start_async().await;
        let hop = server
            .mock_async(|when, then| {
                when.method(GET).path("/page");
                then.status(302)
                    .header("location", "http://192.168.1.1/admin");
            })
            .await;
        let url = Url::parse(&server.url("/page")).unwrap();
        let err = door
            .get_checked_limited(&url, Purpose::WebPage, 1000, &only_mock)
            .await
            .unwrap_err();
        assert!(
            matches!(&err, AppError::Network(m) if m == guard::MSG_LOCAL),
            "{err:?}"
        );
        hop.assert_async().await;
        // Only the first hop went out.
        assert_eq!(network_log::list(&store, 10).unwrap().len(), 1);
    }

    #[tokio::test]
    async fn the_first_address_is_checked_too() {
        let (_d, store, door) = door();
        let url = Url::parse("http://192.168.1.1/").unwrap();
        let err = door
            .get_checked_limited(&url, Purpose::WebPage, 1000, &only_mock)
            .await
            .unwrap_err();
        assert!(
            matches!(&err, AppError::Network(m) if m == guard::MSG_LOCAL),
            "{err:?}"
        );
        assert!(network_log::list(&store, 10).unwrap().is_empty());
    }

    #[tokio::test]
    async fn the_real_guard_refuses_the_mock_server() {
        let (_d, store, door) = door();
        let server = MockServer::start_async().await;
        let url = Url::parse(&server.url("/x")).unwrap();
        let err = door
            .get_public_limited(&url, Purpose::WebPage, 1000)
            .await
            .unwrap_err();
        assert!(
            matches!(&err, AppError::Network(m) if m == guard::MSG_LOCAL),
            "{err:?}"
        );
        assert!(network_log::list(&store, 10).unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_checked_page_returns_its_type_and_body() {
        let (_d, store, door) = door();
        let server = MockServer::start_async().await;
        server
            .mock_async(|when, then| {
                when.method(GET).path("/a");
                then.status(200)
                    .header("content-type", "text/html; charset=utf-8")
                    .body("<p>hi</p>");
            })
            .await;
        let url = Url::parse(&server.url("/a")).unwrap();
        let page = door
            .get_checked_limited(&url, Purpose::WebPage, 1000, &only_mock)
            .await
            .unwrap();
        assert_eq!(page.status, 200);
        assert_eq!(
            page.content_type.as_deref(),
            Some("text/html; charset=utf-8")
        );
        assert_eq!(page.body, b"<p>hi</p>");
        assert_eq!(
            network_log::list(&store, 10).unwrap()[0].purpose,
            "Reading a web page"
        );
    }
}
