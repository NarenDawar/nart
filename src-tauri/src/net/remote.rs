//! Requests to a remote engine (a llama-server on another computer).
//!
//! They go through the same door as every other request, with stricter rules:
//!
//! - **Address rules** (`check_remote_url`), checked again here even though
//!   the connection code parser already checked them: `https://` anywhere;
//!   plain `http://` only to this computer (an SSH tunnel, say) or the
//!   private local network (10/8, 172.16/12, 192.168/16, 169.254/16, and
//!   `.local` names), which callers must flag with a warning; never a
//!   sign-in part (`user:pw@`) or a `#fragment`.
//! - **No redirects.** A remote engine answers directly. A 3xx is logged and
//!   refused, never followed, so the key never goes to a second address.
//! - **Timeouts:** 15 s to connect; 120 s of silence between reads of an
//!   answer. A streamed reply passes its own silence limit per read
//!   (`NetStream::next_chunk`), so a long prompt is not taken for a hang
//!   before its first token (Task 3's rule, see `engine::stall`).
//! - **One network log row per request,** with the host and purpose only:
//!   never the path, the query or the key.
//! - **The activity guard** stays held until the answer has been read to its
//!   end, or dropped.
//!
//! Failures come back as `RemoteFailure`, never as server text; the remote
//! engine turns them into plain sentences.

use super::secret::Secret;
use super::{ActivityGuard, NetActivity, NetDoor, Purpose, RequestLog};
use crate::error::AppError;
use futures_util::StreamExt;
use futures_util::stream::BoxStream;
use serde_json::Value;
use std::net::Ipv4Addr;
use std::sync::atomic::Ordering;
use std::time::Duration;
use url::{Host, Url};

/// How long a remote engine may take to accept the connection.
pub const REMOTE_CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// The longest silence allowed between two reads of a remote answer (and,
/// for the small JSON calls, before its headers).
pub const REMOTE_IDLE_TIMEOUT: Duration = Duration::from_secs(120);
/// At most this much of an error answer is read (only for diagnostics and to
/// recognise a context overflow); the rest is dropped.
pub(crate) const ERROR_BODY_MAX: usize = 16 * 1024;

/// Why a remote address is refused. Each has a plain message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UrlRefusal {
    /// Not `http://` or `https://`.
    NotWeb,
    /// Plain `http://` to a host on the internet.
    HttpPublic,
    /// A sign-in part, a fragment, or (in a connection code) a path or query.
    Extras,
    /// No host, or `0.0.0.0` / `::`.
    BadHost,
}

impl UrlRefusal {
    pub fn message(self) -> &'static str {
        match self {
            UrlRefusal::NotWeb => {
                "That connection code doesn't hold a web address Nart can use. Run the notebook again to get a new code."
            }
            UrlRefusal::HttpPublic => {
                "That connection code uses an unprotected http address on the internet. Nart only accepts https, or http on your own local network."
            }
            UrlRefusal::Extras => {
                "That connection code's address has extra parts Nart won't send a key to. Run the notebook again to get a new code."
            }
            UrlRefusal::BadHost => {
                "That connection code's address has no usable computer name. Run the notebook again to get a new code."
            }
        }
    }
}

/// An address that passed `check_remote_url`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RemoteUrl {
    /// Plain http on the local network: anyone on that network could read
    /// the messages and the key, so the app shows a warning.
    pub lan_http: bool,
}

/// The address rules for remote engines (see the module notes).
///
/// Deliberate choices for odd hosts:
/// - IP literals are judged by the parsed address, so `http://0x0a.0.0.1`
///   (which the URL parser reads as 10.0.0.1) counts as local network, and
///   `http://10.0.0.1.nip.io` is a domain name, so it is public.
/// - IPv6 over plain http is refused except `[::1]`: the rule names IPv4
///   ranges only, and https works for IPv6. IPv4-mapped IPv6 is refused too.
/// - 100.64/10 (carrier NAT, some VPNs) is not in the list, so http there
///   is refused.
/// - This computer (127/8, `[::1]`, exactly `localhost`) is allowed over
///   http without a warning: the bytes never leave the computer (an SSH
///   tunnel to the engine, for example). `*.localhost` names are treated as
///   public (a resolver may send them anywhere), so http there is refused.
pub fn check_remote_url(u: &Url) -> Result<RemoteUrl, UrlRefusal> {
    let https = match u.scheme() {
        "https" => true,
        "http" => false,
        _ => return Err(UrlRefusal::NotWeb),
    };
    if !u.username().is_empty() || u.password().is_some() || u.fragment().is_some() {
        return Err(UrlRefusal::Extras);
    }
    let host = u.host().ok_or(UrlRefusal::BadHost)?;
    let unspecified = match &host {
        Host::Ipv4(ip) => ip.is_unspecified(),
        Host::Ipv6(ip) => ip.is_unspecified(),
        Host::Domain(d) => d.is_empty(),
    };
    if unspecified {
        return Err(UrlRefusal::BadHost);
    }
    if https {
        return Ok(RemoteUrl { lan_http: false });
    }
    let lan = |ip: Ipv4Addr| ip.is_private() || ip.is_link_local();
    match host {
        Host::Ipv4(ip) if ip.is_loopback() => Ok(RemoteUrl { lan_http: false }),
        Host::Ipv4(ip) if lan(ip) => Ok(RemoteUrl { lan_http: true }),
        Host::Ipv6(ip) if ip.is_loopback() => Ok(RemoteUrl { lan_http: false }),
        Host::Domain(d) => {
            let d = d.trim_end_matches('.').to_ascii_lowercase();
            if d == "localhost" {
                Ok(RemoteUrl { lan_http: false })
            } else if d.len() > ".local".len() && d.ends_with(".local") {
                Ok(RemoteUrl { lan_http: true })
            } else {
                Err(UrlRefusal::HttpPublic)
            }
        }
        _ => Err(UrlRefusal::HttpPublic),
    }
}

/// Why a remote request failed. Never carries server text or the address.
#[derive(Debug)]
pub enum RemoteFailure {
    /// The address broke the rules; nothing was sent.
    Refused(UrlRefusal),
    /// Could not connect, or the connection failed before an answer.
    Unreachable,
    /// Silent past the limit (before the headers, or between reads).
    TimedOut,
    /// The engine answered with a redirect, which is never followed.
    Redirected,
    /// A success answer larger than the caller allows.
    TooBig,
    /// The answer stopped part way.
    Dropped,
    /// The network log could not be written.
    Internal(AppError),
}

/// A remote answer read to its end (capped).
#[derive(Debug)]
pub struct RemoteReply {
    pub status: u16,
    pub body: Vec<u8>,
}

/// One read from a streamed remote answer.
#[derive(Debug, PartialEq, Eq)]
pub enum StreamRead {
    Data(Vec<u8>),
    /// The answer ended.
    End,
    /// The connection dropped part way.
    Dropped,
    /// Nothing arrived within the limit.
    Idle,
}

/// A streamed remote answer. Holds the door's activity guard until the
/// answer ends (or fails) or this is dropped.
pub struct NetStream {
    status: u16,
    body: BoxStream<'static, Result<Vec<u8>, ()>>,
    guard: Option<ActivityGuard>,
    /// The door's idle limit, for `read_truncated`.
    idle: Duration,
}

impl NetStream {
    pub fn status(&self) -> u16 {
        self.status
    }

    /// The next piece of the answer, waiting at most `limit`.
    pub async fn next_chunk(&mut self, limit: Duration) -> StreamRead {
        if self.guard.is_none() {
            return StreamRead::End;
        }
        let read = match tokio::time::timeout(limit, self.body.next()).await {
            Ok(Some(Ok(b))) => return StreamRead::Data(b),
            Ok(None) => StreamRead::End,
            Ok(Some(Err(()))) => StreamRead::Dropped,
            Err(_) => return StreamRead::Idle,
        };
        // The answer is over: the request is no longer in flight.
        self.guard = None;
        read
    }

    /// Reads the rest, keeping at most `max` bytes (an error answer, kept
    /// for diagnostics only).
    pub async fn read_truncated(mut self, max: usize) -> Vec<u8> {
        let mut out = Vec::new();
        while out.len() < max {
            match self.next_chunk(self.idle).await {
                StreamRead::Data(b) => out.extend_from_slice(&b[..b.len().min(max - out.len())]),
                _ => break,
            }
        }
        out
    }
}

impl NetDoor {
    /// A logged GET to a remote engine with its key. Reads the answer to its
    /// end: a success answer over `max_bytes` fails with `TooBig`; an error
    /// answer is cut to a few kilobytes.
    pub async fn get_remote(
        &self,
        url: &Url,
        purpose: Purpose,
        bearer: &Secret,
        max_bytes: usize,
    ) -> Result<RemoteReply, RemoteFailure> {
        let s = self
            .remote_send(url, purpose, bearer, None, self.remote_idle)
            .await?;
        read_reply(s, max_bytes).await
    }

    /// A logged JSON POST to a remote engine with its key, read like
    /// `get_remote`.
    pub async fn post_json(
        &self,
        url: &Url,
        purpose: Purpose,
        bearer: &Secret,
        body: &Value,
        max_bytes: usize,
    ) -> Result<RemoteReply, RemoteFailure> {
        let s = self
            .remote_send(url, purpose, bearer, Some(body), self.remote_idle)
            .await?;
        read_reply(s, max_bytes).await
    }

    /// A logged JSON POST whose answer is read as a stream. Waits at most
    /// `header_wait` for the answer to begin. The caller reads it with
    /// `NetStream::next_chunk`; the activity stays lit until it ends.
    pub async fn post_stream(
        &self,
        url: &Url,
        purpose: Purpose,
        bearer: &Secret,
        body: &Value,
        header_wait: Duration,
    ) -> Result<NetStream, RemoteFailure> {
        self.remote_send(url, purpose, bearer, Some(body), header_wait)
            .await
    }

    /// The one path every remote request takes: check the address, light
    /// the activity, send with the key, log one row (host and purpose
    /// only), refuse a redirect. Returns the answer, still unread.
    async fn remote_send(
        &self,
        url: &Url,
        purpose: Purpose,
        bearer: &Secret,
        body: Option<&Value>,
        header_wait: Duration,
    ) -> Result<NetStream, RemoteFailure> {
        check_remote_url(url).map_err(RemoteFailure::Refused)?;
        let host = url.host_str().unwrap_or("unknown").to_string();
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
        let (method, mut req) = match body {
            Some(_) => ("POST", self.remote_client.post(url.clone())),
            None => ("GET", self.remote_client.get(url.clone())),
        };
        req = req.bearer_auth(bearer.expose());
        let mut bytes_out = 0;
        if let Some(b) = body {
            let text = b.to_string();
            bytes_out = text.len();
            req = req
                .header(reqwest::header::CONTENT_TYPE, "application/json")
                .body(text);
        }
        let log = RequestLog::new(&self.store, &host, purpose, method, bytes_out);
        let sent = tokio::time::timeout(header_wait, req.send()).await;
        log.answered(sent.as_ref().ok().and_then(|r| r.as_ref().ok()))
            .map_err(RemoteFailure::Internal)?;
        let resp = match sent {
            Ok(Ok(r)) => r,
            Ok(Err(e)) => {
                // The address is left out of the log line (`without_url`).
                crate::log_error!("remote engine at {host} failed: {}", e.without_url());
                return Err(RemoteFailure::Unreachable);
            }
            Err(_) => {
                crate::log_error!("remote engine at {host} sent no answer in time");
                return Err(RemoteFailure::TimedOut);
            }
        };
        if resp.status().is_redirection() {
            crate::log_error!("remote engine at {host} answered with a redirect; not followed");
            return Err(RemoteFailure::Redirected);
        }
        Ok(NetStream {
            status: resp.status().as_u16(),
            body: resp
                .bytes_stream()
                .map(|r| r.map(|b| b.to_vec()).map_err(|_| ()))
                .boxed(),
            guard: Some(guard),
            idle: self.remote_idle,
        })
    }
}

/// Reads a remote answer to its end. A success answer over `max` bytes is
/// refused; an error answer is cut to `ERROR_BODY_MAX`.
async fn read_reply(s: NetStream, max: usize) -> Result<RemoteReply, RemoteFailure> {
    let status = s.status;
    if !(200..300).contains(&status) {
        return Ok(RemoteReply {
            status,
            body: s.read_truncated(ERROR_BODY_MAX).await,
        });
    }
    let mut s = s;
    let mut body = Vec::new();
    loop {
        match s.next_chunk(s.idle).await {
            StreamRead::Data(b) => {
                if body.len().saturating_add(b.len()) > max {
                    return Err(RemoteFailure::TooBig);
                }
                body.extend_from_slice(&b);
            }
            StreamRead::End => return Ok(RemoteReply { status, body }),
            StreamRead::Dropped => return Err(RemoteFailure::Dropped),
            StreamRead::Idle => return Err(RemoteFailure::TimedOut),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::tests::door;
    use crate::store::Store;
    use crate::store::network_log::{self, NetLogEntry};
    use httpmock::prelude::*;
    use serde_json::json;
    use std::sync::Arc;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    const TOKEN: &str = "SENTINEL-TOKEN-0123456789abcdefghijklmnop";

    fn key() -> Secret {
        Secret::new(TOKEN)
    }

    /// A one-connection server on 127.0.0.1 that reads the request, writes
    /// `response`, then holds the connection open, silent.
    async fn raw(response: Vec<u8>) -> u16 {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (mut s, _) = l.accept().await.unwrap();
            let mut buf = [0u8; 8192];
            let _ = s.read(&mut buf).await;
            let _ = s.write_all(&response).await;
            let _ = s.flush().await;
            tokio::time::sleep(Duration::from_secs(60)).await;
        });
        port
    }

    fn rows(store: &Arc<Store>) -> Vec<NetLogEntry> {
        network_log::list(store, 50).unwrap()
    }

    #[test]
    fn remote_timeouts_are_as_specified() {
        assert_eq!(REMOTE_CONNECT_TIMEOUT, Duration::from_secs(15));
        assert_eq!(REMOTE_IDLE_TIMEOUT, Duration::from_secs(120));
    }

    #[test]
    fn remote_url_rules() {
        let check = |s: &str| check_remote_url(&Url::parse(s).unwrap());
        let ok = |lan_http| Ok(RemoteUrl { lan_http });
        // https anywhere, including IPv6 literals.
        assert_eq!(check("https://abc.trycloudflare.com"), ok(false));
        assert_eq!(check("https://example.com:8443/v1"), ok(false));
        assert_eq!(check("https://[2001:db8::1]:8443"), ok(false));
        assert_eq!(check("https://192.168.1.4"), ok(false));
        // http on the local network, with the warning.
        for lan in [
            "http://10.0.0.5:8080",
            "http://172.16.0.1",
            "http://172.31.255.254",
            "http://192.168.1.20:8080",
            "http://169.254.10.10",
            "http://gpu-box.local:8080",
            "http://GPU-Box.Local.",
            "http://0x0a.0.0.1",
        ] {
            assert_eq!(check(lan), ok(true), "{lan}");
        }
        // http on this computer, no warning (the bytes never leave it).
        for here in [
            "http://127.0.0.1:8080",
            "http://localhost:9000",
            "http://[::1]:80",
        ] {
            assert_eq!(check(here), ok(false), "{here}");
        }
        // http to anything else is refused.
        for public in [
            "http://example.com",
            "http://8.8.8.8",
            "http://172.32.0.1",
            "http://172.15.255.255",
            "http://100.64.0.1",
            "http://10.0.0.1.nip.io",
            "http://local",
            "http://[fd00::1]",
            "http://[fe80::1]",
            "http://[::ffff:192.168.1.1]",
            "http://evil.local.example.com",
            // Only the exact name `localhost` is this computer; a
            // `*.localhost` name is resolved like any other.
            "http://gpu.localhost",
            "http://a.b.localhost:8080",
        ] {
            assert_eq!(check(public), Err(UrlRefusal::HttpPublic), "{public}");
        }
        for odd in ["ftp://example.com", "file:///c:/x", "ws://192.168.1.1"] {
            assert_eq!(check(odd), Err(UrlRefusal::NotWeb), "{odd}");
        }
        for extras in [
            "https://user@example.com",
            "https://user:pw@example.com",
            "https://example.com/#frag",
        ] {
            assert_eq!(check(extras), Err(UrlRefusal::Extras), "{extras}");
        }
        assert_eq!(check("https://0.0.0.0"), Err(UrlRefusal::BadHost));
        assert_eq!(check("http://[::]"), Err(UrlRefusal::BadHost));
    }

    #[tokio::test]
    async fn remote_post_is_logged_with_host_and_purpose_only() {
        let (_d, store, door) = door();
        let server = MockServer::start_async().await;
        let m = server
            .mock_async(|when, then| {
                when.method(POST)
                    .path("/deep/path")
                    .query_param("q", "1")
                    .header("authorization", format!("Bearer {TOKEN}"))
                    .header("content-type", "application/json");
                then.status(200).body(r#"{"ok":true}"#);
            })
            .await;
        let url = Url::parse(&server.url("/deep/path?q=1")).unwrap();
        let body = json!({"content": "hi"});
        let reply = door
            .post_json(&url, Purpose::RemoteEngine, &key(), &body, 1024)
            .await
            .unwrap();
        m.assert_async().await;
        assert_eq!(
            (reply.status, reply.body.as_slice()),
            (200, &br#"{"ok":true}"#[..])
        );
        let rows = rows(&store);
        assert_eq!(rows.len(), 1);
        let r = &rows[0];
        assert_eq!(r.host, "127.0.0.1");
        assert_eq!(r.purpose, "Remote engine");
        assert_eq!(r.method, "POST");
        assert_eq!(r.status, 200);
        assert_eq!(r.bytes_out, body.to_string().len() as i64);
        let all = format!("{r:?}");
        assert!(
            !all.contains(TOKEN) && !all.contains("deep") && !all.contains("q=1"),
            "{all}"
        );
        assert_eq!(door.active(), 0);
    }

    #[tokio::test]
    async fn remote_redirect_is_never_followed() {
        let (_d, store, door) = door();
        let other = MockServer::start_async().await;
        let landed = other
            .mock_async(|when, then| {
                when.any_request();
                then.status(200).body("{}");
            })
            .await;
        let server = MockServer::start_async().await;
        let target = other.url("/props");
        server
            .mock_async(|when, then| {
                when.method(GET).path("/props");
                then.status(302).header("location", &target);
            })
            .await;
        let url = Url::parse(&server.url("/props")).unwrap();
        let r = door
            .get_remote(&url, Purpose::RemoteEngine, &key(), 1024)
            .await;
        assert!(matches!(r, Err(RemoteFailure::Redirected)), "{r:?}");
        assert_eq!(landed.calls_async().await, 0);
        let rows = rows(&store);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].status, 302);
        assert_eq!(door.active(), 0);
    }

    #[tokio::test]
    async fn unsafe_remote_urls_are_refused_before_any_request() {
        let (_d, store, door) = door();
        for (u, why) in [
            ("http://example.com/props", UrlRefusal::HttpPublic),
            ("ftp://192.168.1.2/props", UrlRefusal::NotWeb),
            ("https://u:p@example.com/props", UrlRefusal::Extras),
        ] {
            let url = Url::parse(u).unwrap();
            let r = door
                .post_json(&url, Purpose::RemoteEngine, &key(), &json!({}), 1024)
                .await;
            assert!(
                matches!(r, Err(RemoteFailure::Refused(w)) if w == why),
                "{u}: {r:?}"
            );
            let s = door
                .post_stream(
                    &url,
                    Purpose::RemoteEngine,
                    &key(),
                    &json!({}),
                    Duration::from_secs(1),
                )
                .await;
            assert!(
                matches!(s, Err(RemoteFailure::Refused(w)) if w == why),
                "{u}"
            );
            let g = door
                .get_remote(&url, Purpose::RemoteEngine, &key(), 1024)
                .await;
            assert!(
                matches!(g, Err(RemoteFailure::Refused(w)) if w == why),
                "{u}"
            );
        }
        assert!(rows(&store).is_empty());
        assert_eq!(door.active(), 0);
    }

    #[tokio::test]
    async fn unreachable_remote_is_logged_with_status_zero() {
        let (_d, store, door) = door();
        let url = Url::parse("http://127.0.0.1:1/props").unwrap();
        let r = door
            .get_remote(&url, Purpose::RemoteEngine, &key(), 1024)
            .await;
        assert!(matches!(r, Err(RemoteFailure::Unreachable)), "{r:?}");
        let rows = rows(&store);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].status, 0);
        assert_eq!(door.active(), 0);
    }

    #[tokio::test]
    async fn a_large_success_answer_is_refused_and_error_bodies_are_cut() {
        let (_d, _s, door) = door();
        let server = MockServer::start_async().await;
        server
            .mock_async(|when, then| {
                when.path("/big");
                then.status(200).body("x".repeat(2000));
            })
            .await;
        server
            .mock_async(|when, then| {
                when.path("/err");
                then.status(500).body("e".repeat(ERROR_BODY_MAX * 2));
            })
            .await;
        let url = Url::parse(&server.url("/big")).unwrap();
        let r = door
            .get_remote(&url, Purpose::RemoteEngine, &key(), 1000)
            .await;
        assert!(matches!(r, Err(RemoteFailure::TooBig)), "{r:?}");
        let url = Url::parse(&server.url("/err")).unwrap();
        let r = door
            .get_remote(&url, Purpose::RemoteEngine, &key(), 1000)
            .await
            .unwrap();
        assert_eq!(r.status, 500);
        assert_eq!(r.body.len(), ERROR_BODY_MAX);
        assert_eq!(door.active(), 0);
    }

    #[tokio::test]
    async fn a_remote_request_given_up_before_its_answer_is_logged() {
        let (_d, store, door) = door();
        let port = raw(Vec::new()).await; // takes the request, never answers
        let url = Url::parse(&format!("http://127.0.0.1:{port}/x")).unwrap();
        let body = json!({"text": "a page"});
        let k = key();
        let send = door.post_stream(
            &url,
            Purpose::RemoteEngine,
            &k,
            &body,
            Duration::from_secs(60),
        );
        assert!(
            tokio::time::timeout(Duration::from_millis(500), send)
                .await
                .is_err()
        );
        let rows = rows(&store);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].method, "POST");
        assert_eq!(rows[0].status, 0);
        assert_eq!(rows[0].bytes_out, body.to_string().len() as i64);
        assert_eq!(door.active(), 0);
    }

    #[tokio::test]
    async fn a_silent_remote_answer_times_out() {
        let (_d, _s, mut door) = door();
        door.remote_idle = Duration::from_millis(300);
        // Headers and a little of the body, then silence.
        let port = raw(
            b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 100\r\n\r\n{\"a\":"
                .to_vec(),
        )
        .await;
        let url = Url::parse(&format!("http://127.0.0.1:{port}/props")).unwrap();
        let t0 = std::time::Instant::now();
        let r = door
            .get_remote(&url, Purpose::RemoteEngine, &key(), 1024)
            .await;
        assert!(matches!(r, Err(RemoteFailure::TimedOut)), "{r:?}");
        assert!(t0.elapsed() < Duration::from_secs(5));
        // No answer at all.
        let port = raw(vec![]).await;
        let url = Url::parse(&format!("http://127.0.0.1:{port}/tokenize")).unwrap();
        let r = door
            .post_json(&url, Purpose::RemoteEngine, &key(), &json!({}), 1024)
            .await;
        assert!(matches!(r, Err(RemoteFailure::TimedOut)), "{r:?}");
        assert_eq!(door.active(), 0);
    }

    #[tokio::test]
    async fn post_stream_holds_activity_until_end() {
        let (_d, store, door) = door();
        let mut events = door.activity();
        // A stream that sends one event, then stays open and silent.
        let first = "data: {\"x\":1}\n\n";
        let head = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{first}\r\n",
            first.len()
        );
        let port = raw(head.into_bytes()).await;
        let url = Url::parse(&format!("http://127.0.0.1:{port}/v1/chat/completions")).unwrap();
        let mut s = door
            .post_stream(
                &url,
                Purpose::RemoteEngine,
                &key(),
                &json!({"stream":true}),
                Duration::from_secs(5),
            )
            .await
            .unwrap();
        assert_eq!(s.status(), 200);
        assert_eq!(door.active(), 1);
        assert_eq!(
            s.next_chunk(Duration::from_secs(5)).await,
            StreamRead::Data(first.as_bytes().to_vec())
        );
        // Headers and a first chunk are not the end: still in flight.
        assert_eq!(door.active(), 1);
        assert_eq!(
            s.next_chunk(Duration::from_millis(200)).await,
            StreamRead::Idle
        );
        assert_eq!(door.active(), 1);
        drop(s);
        assert_eq!(door.active(), 0);
        assert!(matches!(
            events.recv().await.unwrap(),
            NetActivity::Started { .. }
        ));
        assert!(matches!(
            events.recv().await.unwrap(),
            NetActivity::Finished { .. }
        ));

        // A stream read to its end lets go at the end, before it is dropped.
        let server = MockServer::start_async().await;
        server
            .mock_async(|when, then| {
                when.method(POST).path("/v1/chat/completions");
                then.status(200)
                    .header("content-type", "text/event-stream")
                    .body("data: [DONE]\n\n");
            })
            .await;
        let url = Url::parse(&server.url("/v1/chat/completions")).unwrap();
        let mut s = door
            .post_stream(
                &url,
                Purpose::RemoteEngine,
                &key(),
                &json!({}),
                Duration::from_secs(5),
            )
            .await
            .unwrap();
        assert_eq!(door.active(), 1);
        let mut got = Vec::new();
        loop {
            match s.next_chunk(Duration::from_secs(5)).await {
                StreamRead::Data(b) => got.extend(b),
                StreamRead::End => break,
                other => panic!("{other:?}"),
            }
        }
        assert_eq!(got, b"data: [DONE]\n\n");
        assert_eq!(door.active(), 0);
        drop(s);
        assert_eq!(door.active(), 0);
        // One row per request.
        assert_eq!(rows(&store).len(), 2);
    }

    /// The Rust twin of `scripts/check-no-direct-http.ps1`: `reqwest::` is
    /// used only under `net/` and in `engine/llama.rs` (localhost only).
    #[test]
    fn check_no_direct_http_still_passes() {
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut offenders = Vec::new();
        let mut stack = vec![src.clone()];
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(&dir).unwrap() {
                let p = entry.unwrap().path();
                if p.is_dir() {
                    stack.push(p);
                    continue;
                }
                if p.extension().is_none_or(|e| e != "rs") {
                    continue;
                }
                let rel = p.strip_prefix(&src).unwrap();
                let rel_s = rel.to_string_lossy().replace('\\', "/");
                if rel_s.starts_with("net/") || rel_s == "engine/llama.rs" {
                    continue;
                }
                let text = std::fs::read_to_string(&p).unwrap();
                if text.contains("reqwest::") {
                    offenders.push(rel_s);
                }
            }
        }
        assert!(
            offenders.is_empty(),
            "direct HTTP outside net/: {offenders:?}"
        );
        // The engine that reaches other computers never holds a client.
        let remote = std::fs::read_to_string(src.join("engine/remote.rs")).unwrap();
        assert!(!remote.contains("reqwest"));
    }
}
