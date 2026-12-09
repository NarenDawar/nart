//! The remote engine's key never travels through a proxy named in the
//! environment (`HTTP_PROXY` and friends). Its own test binary, because it
//! sets process-wide environment variables before building the door.

use httpmock::prelude::*;
use localchat_lib::net::remote::RemoteFailure;
use localchat_lib::net::{NetDoor, Purpose, Secret};
use localchat_lib::store::key::MemoryKeySource;
use localchat_lib::store::{OpenOutcome, Store};
use std::sync::Arc;
use url::Url;

const TOKEN: &str = "PROXY-SENTINEL-0123456789abcdefghijklmnop";

#[tokio::test]
async fn remote_requests_ignore_proxy_environment() {
    let proxy = MockServer::start_async().await;
    let caught = proxy
        .mock_async(|when, then| {
            when.any_request();
            then.status(200).body("{}");
        })
        .await;
    let target = MockServer::start_async().await;
    let hit = target
        .mock_async(|when, then| {
            when.method(GET).path("/props");
            then.status(200).body("{}");
        })
        .await;
    for var in [
        "HTTP_PROXY",
        "http_proxy",
        "HTTPS_PROXY",
        "https_proxy",
        "ALL_PROXY",
        "all_proxy",
    ] {
        // SAFETY: this test binary has one test, so no other thread reads
        // the environment while it is changed.
        unsafe { std::env::set_var(var, proxy.base_url()) };
    }
    for var in ["NO_PROXY", "no_proxy"] {
        // SAFETY: as above.
        unsafe { std::env::remove_var(var) };
    }
    let dir = tempfile::tempdir().unwrap();
    let store = match Store::open_or_create(dir.path(), &MemoryKeySource::default()).unwrap() {
        OpenOutcome::Opened(s) => Arc::new(s),
        _ => panic!("store did not open"),
    };
    let door = NetDoor::new(store).unwrap();
    let url = Url::parse(&target.url("/props")).unwrap();
    let r = door
        .get_remote(&url, Purpose::RemoteEngine, &Secret::new(TOKEN), 1024)
        .await;
    assert!(
        !matches!(r, Err(RemoteFailure::Unreachable)),
        "the request did not reach the engine"
    );
    assert_eq!(hit.calls_async().await, 1, "the engine was not asked");
    assert_eq!(caught.calls_async().await, 0, "the proxy saw the request");
}
