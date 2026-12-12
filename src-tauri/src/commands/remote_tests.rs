use super::*;
use crate::chat::export;
use crate::chat::service;
use crate::commands::{conversations as conv_cmd, privacy, settings};
use crate::engine::remote::tests::{MODEL, TOKEN, fake_llama};
use crate::engine::remote_code;
use crate::engine::router::{ModelRef, page_model, set_page_model};
use crate::net::Secret;
use crate::store::conversations::{NewMessage, create_conversation, insert_message};
use crate::store::testutil::fresh;
use httpmock::prelude::*;
use serde_json::{Value, json};

/// The key the fake engine accepts.
const KEY: &str = TOKEN;
/// A recognisable part of it.
const KEY_PART: &str = "SENTINEL-KEY";

fn code(url: &str) -> String {
    remote_code::format(&url::Url::parse(url).unwrap(), &Secret::new(KEY))
}

/// Every value a command could hand the window, as JSON text.
fn json_of<T: Serialize>(v: &T) -> String {
    serde_json::to_string(v).unwrap()
}

fn all(results: &[String]) {
    for r in results {
        assert!(!r.contains(KEY), "the key left Rust: {r}");
        // Not even a recognisable part of it.
        assert!(!r.contains(KEY_PART), "part of the key left Rust: {r}");
    }
}

/// Every text and blob in every table except `remote_engines.secret`.
fn database_text(store: &Store) -> String {
    let conn = store.conn();
    let tables: Vec<String> = conn
        .prepare("SELECT name FROM sqlite_master WHERE type = 'table'")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(|r| r.unwrap())
        .collect();
    let mut out = String::new();
    for t in tables {
        let mut stmt = conn.prepare(&format!("SELECT * FROM \"{t}\"")).unwrap();
        let cols: Vec<String> = stmt.column_names().map(|c| c.to_string()).collect();
        let mut rows = stmt.query([]).unwrap();
        while let Some(row) = rows.next().unwrap() {
            for (i, col) in cols.iter().enumerate() {
                if t == "remote_engines" && col == "secret" {
                    continue;
                }
                let v: rusqlite::types::Value = row.get(i).unwrap();
                match v {
                    rusqlite::types::Value::Text(s) => out.push_str(&s),
                    rusqlite::types::Value::Blob(b) => out.push_str(&String::from_utf8_lossy(&b)),
                    _ => {}
                }
                out.push('\n');
            }
        }
    }
    out
}

// The process-wide logger is held for the whole test on purpose: no other
// logging test may swap it while these requests run.
#[allow(clippy::await_holding_lock)]
#[tokio::test]
async fn secret_never_leaves_rust() {
    use crate::logging::{self, LOG_NAME};
    let _g = logging::tests::GLOBAL
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    logging::tests::reset();
    let logdir = tempfile::tempdir().unwrap();
    logging::init(logdir.path());

    let (_d, _k, store) = fresh();
    let store = Arc::new(store);
    let streams = Arc::new(ActiveStreams::default());
    let router = EngineRouter::new(streams.clone(), Arc::new(Default::default()));
    let door = Arc::new(NetDoor::new(store.clone()).unwrap());
    router.set_door(door.clone());
    let catalog = catalog::load();
    let mut seen: Vec<String> = Vec::new();

    // Codes that are refused: before anything is sent, and after.
    for bad in [
        code("http://example.com/"),
        code("https://example.com/v1/"),
        format!("{}x", code("https://example.com/")),
        format!("nart2:{KEY}"),
        KEY.to_string(),
    ] {
        let e = connect(&store, &router, door.clone(), &streams, &bad, false)
            .await
            .unwrap_err();
        seen.push(json_of(&e));
        seen.push(e.to_string());
        seen.push(format!("{e:?}"));
    }
    let e = connect(
        &store,
        &router,
        door.clone(),
        &streams,
        &code("http://127.0.0.1:1/"),
        false,
    )
    .await
    .unwrap_err();
    seen.push(json_of(&e));
    // An engine that refuses the key and echoes it back.
    let echo = MockServer::start_async().await;
    echo.mock_async(|when, then| {
        when.any_request();
        then.status(401)
            .body(format!(r#"{{"error":{{"message":"bad key {KEY}"}}}}"#));
    })
    .await;
    let e = connect(
        &store,
        &router,
        door.clone(),
        &streams,
        &code(&echo.base_url()),
        false,
    )
    .await
    .unwrap_err();
    seen.push(json_of(&e));
    seen.push(format!("{e:?}"));
    assert!(status(&store, &router).unwrap().is_none(), "nothing saved");

    // A good engine.
    let s = MockServer::start_async().await;
    fake_llama(&s).await;
    let v = connect(
        &store,
        &router,
        door.clone(),
        &streams,
        &code(&s.base_url()),
        false,
    )
    .await
    .unwrap();
    assert_eq!(v.model, MODEL);
    seen.push(json_of(&v));
    seen.push(format!("{v:?}"));
    seen.push(json_of(&status(&store, &router).unwrap()));

    // Pages, their models, switches and exports.
    let c = create_conversation(&store, "Page", None, None).unwrap();
    insert_message(&store, NewMessage::user(c, None, "hello")).unwrap();
    let pm = set_page_model(
        &store,
        &router,
        &catalog,
        c,
        ModelRef::Remote {
            engine_id: v.id,
            model: MODEL.into(),
        },
    )
    .unwrap();
    seen.push(json_of(&pm));
    seen.push(json_of(&page_model(&store, &catalog, &router, c).unwrap()));
    seen.push(json_of(
        &router::use_local_for_page(&store, &router, &catalog, c).unwrap_err(),
    ));
    seen.push(json_of(&conv_cmd::list(&store, None).unwrap()));
    seen.push(json_of(
        &service::get_thread(&store, None, c, None).await.unwrap(),
    ));
    seen.push(export::export_json(&store, c).unwrap());
    seen.push(export::export_markdown(&store, c).unwrap());
    seen.push(json_of(&settings::get_view(&store).unwrap()));
    seen.push(json_of(&privacy::log_view(&store, 500).unwrap()));
    // The engine itself, and the router's view of it.
    let e = router.engine_for(&store, Some(c)).await;
    seen.push(format!("{:?}", e.as_ref().map(|_| "engine")));

    // Forgetting it.
    seen.push(json_of(&forget(&store, &router, &streams).unwrap()));
    seen.push(json_of(&status(&store, &router).unwrap()));
    seen.push(json_of(&page_model(&store, &catalog, &router, c).unwrap()));

    all(&seen);
    // Nowhere in the database but its own column, and gone from there too.
    assert!(!database_text(&store).contains(KEY));
    let left: i64 = store
        .conn()
        .query_row("SELECT COUNT(*) FROM remote_engines", [], |r| r.get(0))
        .unwrap();
    assert_eq!(left, 0);
    // Nor in the release log, which did record the failures.
    let log = std::fs::read_to_string(logdir.path().join(LOG_NAME)).unwrap();
    logging::tests::reset();
    assert!(log.contains("remote engine at"), "premise: {log}");
    assert!(!log.contains(KEY) && !log.contains(KEY_PART), "{log}");
    // The settings JSON never mentions the remote engine at all.
    let settings_json: Value = serde_json::to_value(settings::get_view(&store).unwrap()).unwrap();
    assert_eq!(settings_json.get("secret"), None);
    let _ = json!(null);
}

/// A plain-http LAN code sends nothing (no request, no network log row,
/// nothing saved) until the person says yes; the check that lets the
/// window ask first sends nothing either.
#[tokio::test]
async fn a_lan_http_code_sends_nothing_until_the_person_says_yes() {
    let (_d, _k, store) = fresh();
    let store = Arc::new(store);
    let streams = Arc::new(ActiveStreams::default());
    let router = EngineRouter::new(streams.clone(), Arc::new(Default::default()));
    let door = Arc::new(NetDoor::new(store.clone()).unwrap());
    router.set_door(door.clone());
    let lan = code("http://192.168.1.20:9/");

    let c = check(&lan).unwrap();
    assert_eq!(
        c,
        RemoteCodeCheck {
            label: "192.168.1.20".into(),
            lan_http: true
        }
    );
    assert!(!json_of(&c).contains(KEY_PART));
    assert!(
        !check(&code("https://gpu.example.com/")).unwrap().lan_http,
        "only plain http on the local network asks"
    );

    let e = connect(&store, &router, door.clone(), &streams, &lan, false)
        .await
        .unwrap_err();
    assert!(format!("{e:?}").contains(MSG_LAN_HTTP_UNCONFIRMED), "{e:?}");
    assert!(!json_of(&e).contains(KEY_PART));
    assert!(
        crate::store::network_log::list(&store, 50)
            .unwrap()
            .is_empty(),
        "nothing was sent"
    );
    assert!(status(&store, &router).unwrap().is_none(), "nothing saved");
}

/// The key column is read in exactly one place (`store::remote::secret_of`),
/// and the view sent to the window has no field that could hold it.
#[test]
fn the_key_column_is_read_in_one_place_only() {
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut hits = vec![];
    let mut stack = vec![src];
    while let Some(dir) = stack.pop() {
        for e in std::fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().is_some_and(|x| x == "rs") && !p.ends_with("remote_tests.rs") {
                let text = std::fs::read_to_string(&p).unwrap();
                for line in text.lines() {
                    if line.contains("SELECT secret") {
                        hits.push(p.display().to_string());
                    }
                }
            }
        }
    }
    assert_eq!(hits.len(), 1, "{hits:?}");
    assert!(hits[0].ends_with("remote.rs") && hits[0].contains("store"));
    let view = serde_json::to_value(RemoteView {
        id: 1,
        label: "h".into(),
        model: "m".into(),
        context: 1,
        lan_http_warning: false,
        reachable: None,
    })
    .unwrap();
    let mut keys: Vec<_> = view.as_object().unwrap().keys().cloned().collect();
    keys.sort();
    assert_eq!(
        keys,
        [
            "context",
            "id",
            "label",
            "lanHttpWarning",
            "model",
            "reachable"
        ]
    );
}
