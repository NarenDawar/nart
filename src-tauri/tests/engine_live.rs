//! Live tests against a real llama-server. Skipped unless `MOSS_TEST_MODEL`
//! points at a GGUF file (CI uses SmolLM2-135M-Instruct Q8_0).
//!
//! The server binary defaults to `binaries/llama-server-x86_64-pc-windows-msvc.exe`
//! (put there by `scripts/fetch-engine.ps1`); `MOSS_TEST_ENGINE` overrides it.
//!
//! Run: `MOSS_TEST_MODEL=<path> cargo test --test engine_live -- --test-threads=1`

use localchat_lib::engine::sidecar::Supervisor;
use localchat_lib::engine::{ChatMessage, ChatRequest, Engine, Role, StreamEvent};
use std::path::PathBuf;
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

fn model() -> Option<PathBuf> {
    let p = PathBuf::from(std::env::var_os("MOSS_TEST_MODEL")?);
    assert!(
        p.is_file(),
        "MOSS_TEST_MODEL does not point at a file: {p:?}"
    );
    Some(p)
}

fn binary() -> PathBuf {
    std::env::var_os("MOSS_TEST_ENGINE")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("binaries")
                .join("llama-server-x86_64-pc-windows-msvc.exe")
        })
}

async fn start() -> Option<Supervisor> {
    let m = model()?;
    let s = Supervisor::start_with_binary(&binary(), &m, None, 2048, 99, false).await;
    match s {
        Ok(s) => Some(s),
        Err(e) => panic!("engine did not start: {e}"),
    }
}

#[tokio::test]
async fn streams_a_reply() {
    let Some(sup) = start().await else { return };
    let (tx, mut rx) = mpsc::channel(256);
    let req = ChatRequest {
        messages: vec![ChatMessage::new(Role::User, "Say hi")],
        max_tokens: 32,
        temperature: 0.2,
        top_p: 0.9,
        top_k: None,
        min_p: None,
        repeat_penalty: None,
        thinking_budget: None,
        tools: None,
    };
    let t = Instant::now();
    let r = sup.engine().stream(req, tx, CancellationToken::new()).await;
    let mut tokens = 0;
    let mut text = String::new();
    let mut last = None;
    while let Some(ev) = rx.recv().await {
        if let StreamEvent::Token(s) = &ev {
            tokens += 1;
            text.push_str(s);
        }
        last = Some(ev);
    }
    let secs = t.elapsed().as_secs_f64();
    println!(
        "REPLY ({tokens} tokens in {secs:.2}s, {:.1} tok/s incl. prompt): {text:?}",
        tokens as f64 / secs
    );
    for l in sup
        .recent_log()
        .iter()
        .filter(|l| l.contains("eval time") || l.to_lowercase().contains("vulkan"))
    {
        println!("LOG: {l}");
    }
    assert!(r.is_ok(), "{r:?}");
    assert!(tokens >= 1);
    assert!(
        matches!(last, Some(StreamEvent::Done { completion_tokens, .. }) if completion_tokens >= 1)
    );
}

#[tokio::test]
async fn count_tokens_matches_server() {
    let Some(sup) = start().await else { return };
    let e = sup.engine();
    let n = e.count_tokens("hello world").await.unwrap();
    assert!(n > 0);
    let chat = e
        .count_chat_tokens(&[ChatMessage::new(Role::User, "hello world")])
        .await
        .unwrap();
    // The template adds role markers around the text.
    assert!(chat > n, "chat {chat} vs plain {n}");
}

#[tokio::test]
async fn supervisor_restarts_after_kill() {
    let Some(sup) = start().await else { return };
    let pid = sup.child_pid().expect("server running");
    let old_port = sup.engine().port();
    let status = std::process::Command::new("taskkill")
        .args(["/F", "/PID", &pid.to_string()])
        .status()
        .unwrap();
    assert!(status.success());
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if let Ok(n) = sup.engine().count_tokens("hello world").await
            && sup.child_pid().is_some_and(|p| p != pid)
        {
            assert!(n > 0);
            println!("restarted: port {old_port} -> {}", sup.engine().port());
            break;
        }
        assert!(
            Instant::now() < deadline,
            "engine did not come back within 30 s"
        );
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

#[tokio::test]
async fn rejects_requests_without_key() {
    let Some(sup) = start().await else { return };
    let port = sup.engine().port();
    let r = reqwest::Client::builder()
        .no_proxy()
        .build()
        .unwrap()
        .get(format!("http://127.0.0.1:{port}/v1/models"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 401);
}

/// The chat service end to end on a real model: send, reply saved, title set.
#[tokio::test]
async fn chat_service_sends_and_titles() {
    use localchat_lib::chat::service::{self, ActiveStreams};
    use localchat_lib::chat::titles::DEFAULT_TITLE;
    use localchat_lib::store::conversations::{self, MessageStatus};
    use localchat_lib::store::key::MemoryKeySource;
    use localchat_lib::store::{OpenOutcome, Store};
    use std::sync::Arc;

    let Some(sup) = start().await else { return };
    let dir = tempfile::tempdir().unwrap();
    let OpenOutcome::Opened(store) =
        Store::open_or_create(dir.path(), &MemoryKeySource::default()).unwrap()
    else {
        panic!("key missing")
    };
    let engine = sup.engine();
    let streams = Arc::new(ActiveStreams::default());
    let p = service::send_message(
        &store,
        &engine,
        &streams,
        None,
        None,
        "Name three colors.",
        &[],
        false,
        false,
        None,
        Vec::new(),
    )
    .await
    .unwrap();
    let res = p.result;
    let out = service::run_reply(&store, p, &|_| {}).await;
    println!("REPLY {:?}: {:?}", out.status, out.content);
    assert_eq!(out.status, MessageStatus::Complete);
    assert!(!out.content.trim().is_empty());
    let saved = conversations::get_message(&store, res.assistant_message_id).unwrap();
    assert_eq!(saved.content, out.content);
    let title = conversations::get_conversation(&store, res.conversation_id)
        .unwrap()
        .title;
    println!("TITLE: {title:?}");
    assert_ne!(title, DEFAULT_TITLE);
    assert!(title.split_whitespace().count() <= 6);
    let t = service::get_thread(&store, Some(&*engine), res.conversation_id, None)
        .await
        .unwrap();
    assert_eq!(t.messages.len(), 2);
    println!("MEMORY: {:?}", t.memory);
    assert!(t.memory.unwrap().used > 0);
}
