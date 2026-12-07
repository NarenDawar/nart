use super::*;
use crate::commands::first_run::download_model_as;
use crate::error::AppError;
use crate::net::tests::door;
use crate::store::models::{self, InstalledModel};
use crate::store::{network_log, settings};
use httpmock::prelude::*;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio_util::sync::CancellationToken;

const REV: &str = "9217f5db79a29953eb74d5343926648285ec7e67";
const OID: &str = "8e0ae26000627ed62de0e78e41860af70094558b9d2913385c842a6aa06cf3fc";
const GIB: u64 = 1 << 30;

fn base_of(server: &MockServer) -> Url {
    Url::parse(&server.url("/")).unwrap()
}

fn entry(path: &str, size: u64, oid: &str) -> Value {
    json!({
        "type": "file", "oid": "e79ce6a89353fed9e05c6bd0e566fbd82c8d6d5f", "size": size,
        "lfs": { "oid": oid, "size": size, "pointerSize": 134 }, "path": path
    })
}

async fn mock_info(server: &MockServer, rev: &str, sha: &str, extra: Value) {
    let mut body = json!({
        "id": "Org/repo", "sha": sha, "gated": false,
        "tags": ["gguf", "license:apache-2.0"], "cardData": { "license": "apache-2.0" }
    });
    for (k, v) in extra.as_object().unwrap() {
        body[k] = v.clone();
    }
    let path = format!("/api/models/Org/repo/revision/{rev}");
    server
        .mock_async(move |when, then| {
            when.method(GET).path(path);
            then.status(200).json_body(body);
        })
        .await;
}

async fn mock_tree(server: &MockServer, rev: &str, entries: Vec<Value>) {
    let path = format!("/api/models/Org/repo/tree/{rev}");
    server
        .mock_async(move |when, then| {
            when.method(GET).path(path);
            then.status(200).json_body(Value::Array(entries));
        })
        .await;
}

/// Everything the download needs: a repo with one good file.
async fn serve_repo(server: &MockServer, name: &str, body: &[u8]) -> String {
    let sha = hex::encode(Sha256::digest(body));
    mock_info(server, "main", REV, json!({})).await;
    mock_info(server, REV, REV, json!({})).await;
    mock_tree(
        server,
        REV,
        vec![
            entry(".gitattributes", 10, OID),
            entry(name, body.len() as u64, &sha),
        ],
    )
    .await;
    sha
}

async fn deny_all(server: &MockServer) -> httpmock::Mock<'_> {
    server
        .mock_async(|when, then| {
            when.any_request();
            then.status(500);
        })
        .await
}

fn pc(ram_gib: u64) -> HardwareInfo {
    HardwareInfo {
        gpus: vec![],
        total_ram_bytes: ram_gib * GIB,
        available_ram_bytes: ram_gib * GIB / 2,
        free_disk_bytes: Some(500 * GIB),
        cpu_name: "Test CPU".into(),
        cpu_threads: 8,
    }
}

fn invalid(r: &Result<impl std::fmt::Debug>) -> &str {
    match r {
        Err(AppError::Invalid(m)) => m,
        other => panic!("expected Invalid, got {other:?}"),
    }
}

#[tokio::test]
async fn hf_search_goes_through_door_and_is_logged() {
    let (_d, store, door) = door();
    let server = MockServer::start_async().await;
    let m = server
        .mock_async(|when, then| {
            when.method(GET)
                .path("/api/models")
                .query_param("search", "qwen 3 & co?")
                .query_param("filter", "gguf")
                .query_param("limit", "20");
            then.status(200).json_body(json!([
                { "id": "Qwen/Qwen3-GGUF", "downloads": 1200, "likes": 7,
                  "tags": ["gguf", "license:apache-2.0"] },
                { "id": "someone/no-license-GGUF", "downloads": 5, "likes": 0, "tags": ["gguf"] },
                { "id": "../evil/x", "downloads": 9, "likes": 9, "tags": [] },
                { "id": "a/b/c", "downloads": 9, "likes": 9, "tags": [] },
                { "id": "x/custom-GGUF", "downloads": 1, "likes": 1, "tags": ["license:other"] },
                { "id": "x/weird-GGUF", "downloads": -3, "likes": 1.5,
                  "tags": ["license:<script>alert(1)</script>"] },
                { "downloads": 4 }
            ]));
        })
        .await;
    let got = search(&door, &base_of(&server), "  qwen 3 & co?  ")
        .await
        .unwrap();
    m.assert_async().await;
    let names: Vec<_> = got.iter().map(|r| r.repo.as_str()).collect();
    assert_eq!(
        names,
        [
            "Qwen/Qwen3-GGUF",
            "someone/no-license-GGUF",
            "x/custom-GGUF",
            "x/weird-GGUF"
        ]
    );
    assert_eq!(got[0].downloads, 1200);
    assert_eq!(got[0].likes, 7);
    assert_eq!(got[0].license.as_deref(), Some("apache-2.0"));
    assert_eq!(got[0].license_note, None);
    // Unknown, custom and unreadable licenses all come with a plain warning.
    assert_eq!(got[1].license, None);
    assert!(got[1].license_note.as_deref().unwrap().contains("license"));
    assert_eq!(got[2].license.as_deref(), Some("other"));
    assert!(got[2].license_note.is_some());
    assert_eq!(got[3].license, None);
    assert!(got[3].license_note.is_some());
    assert_eq!((got[3].downloads, got[3].likes), (0, 0));
    // The request went through the door and was logged.
    let rows = network_log::list(&store, 10).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].host, "127.0.0.1");
    assert_eq!(rows[0].purpose, "Hugging Face search");
    assert_eq!(rows[0].status, 200);
}

#[tokio::test]
async fn search_caps_the_query_and_the_number_of_results() {
    let (_d, _s, door) = door();
    let server = MockServer::start_async().await;
    let many: Vec<Value> = (0..40)
        .map(|i| json!({ "id": format!("o/m{i}"), "downloads": i, "likes": 0, "tags": [] }))
        .collect();
    let long = "a".repeat(100);
    let m = server
        .mock_async(|when, then| {
            when.method(GET)
                .path("/api/models")
                .query_param("search", long);
            then.status(200).json_body(Value::Array(many));
        })
        .await;
    let got = search(&door, &base_of(&server), &"a".repeat(150))
        .await
        .unwrap();
    m.assert_async().await;
    assert_eq!(got.len(), 20);
    // Nothing to search for: refused before any request.
    let deny = deny_all(&server).await;
    let r = search(&door, &base_of(&server), " \t\u{7}  ").await;
    assert!(invalid(&r).contains("search"));
    assert_eq!(deny.calls_async().await, 0);
}

#[tokio::test]
async fn search_answer_that_is_not_a_list_is_a_plain_error() {
    let (_d, _s, door) = door();
    let server = MockServer::start_async().await;
    server
        .mock_async(|when, then| {
            when.method(GET).path("/api/models");
            then.status(200).body("<html>nope</html>");
        })
        .await;
    let err = search(&door, &base_of(&server), "x").await.unwrap_err();
    let AppError::Network(m) = &err else {
        panic!("expected Network, got {err:?}");
    };
    assert!(m.contains("Hugging Face") && m.contains("Try again"), "{m}");
    assert!(!m.contains("html") && !m.contains("expected"), "{m}");
}

#[test]
fn hf_file_name_cannot_escape_model_dir() {
    for bad in [
        "../x.gguf",
        "a/b.gguf",
        "a\\b.gguf",
        "x.exe",
        "x.gguf.exe",
        "C:x.gguf",
        "C:\\x.gguf",
        "/x.gguf",
        "\\\\host\\share\\x.gguf",
        "x.gguf:stream",
        "x\0.gguf",
        "..gguf",
        "a..b.gguf",
        ".gguf",
        ".hidden.gguf",
        "",
        "x .gguf",
        "x.gguf ",
        "CON.gguf",
        "nul.gguf",
        "Aux.Q4.gguf",
        "COM1.gguf",
        "lpt9.gguf",
        "モデル.gguf",
        "x\n.gguf",
    ] {
        let r = check_file_name(bad);
        assert!(
            matches!(r, Err(AppError::Invalid(_))),
            "{bad:?} was allowed"
        );
    }
    let long = format!("{}.gguf", "a".repeat(300));
    assert!(check_file_name(&long).is_err());
    for good in [
        "Qwen3-8B-Q4_K_M.gguf",
        "model.Q4_K_M.gguf",
        "gemma-2-9b-it-IQ3_XS.gguf",
        "Model+v1.5-F16.GGUF",
        "console-x.gguf",
    ] {
        assert!(check_file_name(good).is_ok(), "{good:?} was refused");
    }
    // The refusal never repeats what the server sent.
    let AppError::Invalid(m) = check_file_name("../secret-token.gguf").unwrap_err() else {
        panic!()
    };
    assert!(!m.contains("secret") && !m.contains(".."), "{m}");
}

#[tokio::test]
async fn hf_download_refuses_bad_names_before_any_request() {
    let (d, store, door) = door();
    let server = MockServer::start_async().await;
    let deny = deny_all(&server).await;
    let dir = d.path().join("models");
    for bad in ["../x.gguf", "a/b.gguf", "x.exe"] {
        let r =
            prepare_download(&store, &door, &base_of(&server), &dir, "Org/repo", bad, REV).await;
        assert!(matches!(r, Err(AppError::Invalid(_))), "{bad}");
    }
    assert_eq!(deny.calls_async().await, 0);
    assert!(!dir.exists(), "nothing was created");
}

#[tokio::test]
async fn hf_download_refuses_bad_repo_and_revision_before_any_request() {
    let (d, store, door) = door();
    let server = MockServer::start_async().await;
    let deny = deny_all(&server).await;
    let dir = d.path().to_path_buf();
    for bad in [
        "",
        "x",
        "a/b/c",
        "../x",
        "Org/..",
        "Org/re po",
        "Org/repo?x=1",
        "Org/repo/",
    ] {
        let r = prepare_download(&store, &door, &base_of(&server), &dir, bad, "m.gguf", REV).await;
        assert!(matches!(r, Err(AppError::Invalid(_))), "{bad}");
    }
    for bad in [
        "main",
        "",
        "../main",
        &REV[..39],
        &format!("{REV}0"),
        &"g".repeat(40),
        &REV.to_uppercase(),
    ] {
        let r = prepare_download(
            &store,
            &door,
            &base_of(&server),
            &dir,
            "Org/repo",
            "m.gguf",
            bad,
        )
        .await;
        assert!(matches!(r, Err(AppError::Invalid(_))), "{bad}");
    }
    assert_eq!(deny.calls_async().await, 0);
}

#[tokio::test]
async fn hf_download_will_not_overwrite_or_duplicate() {
    let (d, store, door) = door();
    let dir = d.path().join("models");
    std::fs::create_dir_all(&dir).unwrap();
    let server = MockServer::start_async().await;
    let deny = deny_all(&server).await;
    std::fs::write(dir.join("taken.gguf"), b"mine").unwrap();
    let r = prepare_download(
        &store,
        &door,
        &base_of(&server),
        &dir,
        "Org/repo",
        "taken.gguf",
        REV,
    )
    .await;
    assert!(invalid(&r).contains("already"));
    assert_eq!(std::fs::read(dir.join("taken.gguf")).unwrap(), b"mine");
    // A model with that name is in the library, even if its file went missing.
    models::register_installed(
        &store,
        InstalledModel {
            id: 0,
            source: "catalog".into(),
            repo: "Other/repo".into(),
            file: "Gone.gguf".into(),
            quant: None,
            size_bytes: 1,
            license: None,
            path: dir.join("Gone.gguf").to_string_lossy().into_owned(),
            sha256: "0".repeat(64),
            installed_at: 0,
            last_used: None,
        },
    )
    .unwrap();
    let r = prepare_download(
        &store,
        &door,
        &base_of(&server),
        &dir,
        "Org/repo",
        "gone.GGUF",
        REV,
    )
    .await;
    assert!(invalid(&r).contains("already"));
    assert_eq!(deny.calls_async().await, 0);
}

#[tokio::test]
async fn hf_download_pins_revision() {
    let (d, store, door) = door();
    let server = MockServer::start_async().await;
    let body: Vec<u8> = (0..5000).map(|i| (i % 241) as u8).collect();
    let sha = serve_repo(&server, "m-Q4_K_M.gguf", &body).await;
    // The file is only served under the pinned revision, never under "main".
    let file = {
        let body = body.clone();
        server
            .mock_async(move |when, then| {
                when.method(GET)
                    .path(format!("/Org/repo/resolve/{REV}/m-Q4_K_M.gguf"));
                then.status(200).body(body);
            })
            .await
    };
    let dir = d.path().join("models");
    let model = prepare_download(
        &store,
        &door,
        &base_of(&server),
        &dir,
        "Org/repo",
        "m-Q4_K_M.gguf",
        REV,
    )
    .await
    .unwrap();
    assert_eq!(model.id, "hf:Org/repo/m-Q4_K_M.gguf");
    assert_eq!(model.source(), "huggingface");
    assert_eq!(model.repo, "Org/repo");
    assert_eq!(model.file, "m-Q4_K_M.gguf");
    assert_eq!(model.sha256, sha);
    assert_eq!(model.size_bytes, body.len() as u64);
    assert_eq!(model.license, "apache-2.0");
    assert!(
        model
            .url
            .path()
            .ends_with(&format!("/Org/repo/resolve/{REV}/m-Q4_K_M.gguf")),
        "{}",
        model.url
    );
    // Download it the way the app does, without making it the default.
    let id = download_model_as(
        &store,
        &door,
        &model,
        &dir,
        None,
        false,
        |_| {},
        CancellationToken::new(),
    )
    .await
    .unwrap();
    file.assert_async().await;
    assert_eq!(std::fs::read(dir.join("m-Q4_K_M.gguf")).unwrap(), body);
    let row = models::get(&store, id).unwrap();
    assert_eq!(row.source, "huggingface");
    assert_eq!(row.repo, "Org/repo");
    assert_eq!(row.quant.as_deref(), Some("Q4_K_M"));
    assert_eq!(row.license.as_deref(), Some("apache-2.0"));
    assert_eq!(row.sha256, sha);
    assert_eq!(
        settings::get::<String>(&store, "default_model_id").unwrap(),
        None
    );
    // Every request is in the log: the pinned file under its host, the rest as searches.
    let rows = network_log::list(&store, 20).unwrap();
    assert!(rows.iter().any(|r| r.purpose == "model download"));
    assert!(rows.iter().all(|r| r.host == "127.0.0.1"));
}

#[tokio::test]
async fn a_download_that_does_not_match_the_listed_checksum_is_thrown_away() {
    let (d, store, door) = door();
    let server = MockServer::start_async().await;
    let body = vec![7u8; 3000];
    serve_repo(&server, "m.gguf", &body).await;
    server
        .mock_async(|when, then| {
            when.method(GET)
                .path(format!("/Org/repo/resolve/{REV}/m.gguf"));
            then.status(200).body(vec![8u8; 3000]);
        })
        .await;
    let dir = d.path().join("models");
    let model = prepare_download(
        &store,
        &door,
        &base_of(&server),
        &dir,
        "Org/repo",
        "m.gguf",
        REV,
    )
    .await
    .unwrap();
    let err = download_model_as(
        &store,
        &door,
        &model,
        &dir,
        None,
        false,
        |_| {},
        CancellationToken::new(),
    )
    .await
    .unwrap_err();
    assert!(matches!(err, AppError::ChecksumMismatch));
    assert!(!dir.join("m.gguf").exists());
    assert!(models::list_installed(&store).unwrap().is_empty());
}

#[tokio::test]
async fn hf_download_checks_what_the_api_says_about_the_file() {
    let (d, store, door) = door();
    let dir = d.path().join("models");
    let server = MockServer::start_async().await;
    mock_info(&server, REV, REV, json!({})).await;
    mock_tree(
        &server,
        REV,
        vec![
            entry("nosha.gguf", 100, "not-a-sha"),
            entry("zero.gguf", 0, OID),
            entry("split-00001-of-00002.gguf", 100, OID),
            json!({ "type": "file", "size": 100, "path": "plain.gguf" }),
            entry("ok.gguf", 100, OID),
        ],
    )
    .await;
    let base = base_of(&server);
    for bad in [
        "nosha.gguf",
        "zero.gguf",
        "split-00001-of-00002.gguf",
        "plain.gguf",
        "absent.gguf",
    ] {
        let r = prepare_download(&store, &door, &base, &dir, "Org/repo", bad, REV).await;
        assert!(matches!(r, Err(AppError::Invalid(_))), "{bad}");
    }
    let m = prepare_download(&store, &door, &base, &dir, "Org/repo", "ok.gguf", REV)
        .await
        .unwrap();
    assert_eq!(m.sha256, OID);
}

#[tokio::test]
async fn the_server_cannot_move_the_pin() {
    let (d, store, door) = door();
    let server = MockServer::start_async().await;
    // Asked for REV, the server describes a different commit.
    mock_info(&server, REV, &"1".repeat(40), json!({})).await;
    mock_tree(&server, REV, vec![entry("ok.gguf", 100, OID)]).await;
    let r = prepare_download(
        &store,
        &door,
        &base_of(&server),
        d.path(),
        "Org/repo",
        "ok.gguf",
        REV,
    )
    .await;
    assert!(matches!(r, Err(AppError::Network(_))), "{r:?}");
}

#[tokio::test]
async fn split_ggufs_are_skipped() {
    let (_d, store, door) = door();
    let server = MockServer::start_async().await;
    mock_info(&server, "main", REV, json!({})).await;
    mock_tree(
        &server,
        REV,
        vec![
            json!({ "type": "directory", "oid": "a", "size": 0, "path": "BF16" }),
            entry("README.md", 100, OID),
            entry("m-Q4_K_M.gguf", 4_000_000_000, OID),
            entry("m-Q8_0-00001-of-00003.gguf", 9_000_000_000, OID),
            entry("m-Q8_0-00002-of-00003.gguf", 9_000_000_000, OID),
            entry("m-Q8_0-00003-of-00003.gguf", 9_000_000_000, OID),
            entry("mmproj-F16.gguf", 900_000_000, OID),
            entry("../evil.gguf", 100, OID),
            entry("bad name.gguf", 100, OID),
            entry("x-Q2_K.gguf", 100, "short"),
        ],
    )
    .await;
    let got = files(&door, &base_of(&server), "Org/repo").await.unwrap();
    let names: Vec<_> = got.files.iter().map(|f| f.file.as_str()).collect();
    assert_eq!(names, ["m-Q4_K_M.gguf"]);
    assert_eq!(got.revision, REV);
    assert_eq!(got.license.as_deref(), Some("apache-2.0"));
    assert_eq!(got.license_note, None);
    assert_eq!(got.files[0].quant.as_deref(), Some("Q4_K_M"));
    assert_eq!(got.files[0].size, 4_000_000_000);
    assert_eq!(got.files[0].sha256, OID);
    let notes = got.notes.join(" | ");
    assert!(notes.contains("3 split files"), "{notes}");
    assert!(notes.contains("single file"), "{notes}");
    assert!(notes.contains("folders"), "{notes}");
    assert!(notes.contains("image"), "{notes}");
    assert!(notes.contains("could not be checked"), "{notes}");
    // Nothing the server named is repeated back.
    assert!(
        !notes.contains("evil") && !notes.contains("bad name"),
        "{notes}"
    );
    assert!(got.notes.iter().all(|n| !n.contains('\u{2014}')));
    // Both requests were logged as Hugging Face searches.
    let rows = network_log::list(&store, 10).unwrap();
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|r| r.purpose == "Hugging Face search"));
}

#[tokio::test]
async fn files_without_a_license_get_a_plain_warning() {
    let (_d, _s, door) = door();
    let server = MockServer::start_async().await;
    mock_info(
        &server,
        "main",
        REV,
        json!({ "tags": ["gguf"], "cardData": {} }),
    )
    .await;
    mock_tree(&server, REV, vec![entry("m.gguf", 100, OID)]).await;
    let got = files(&door, &base_of(&server), "Org/repo").await.unwrap();
    assert_eq!(got.license, None);
    let note = got.license_note.unwrap();
    assert!(
        note.contains("does not say") && note.contains("license"),
        "{note}"
    );
    assert!(!note.contains('\u{2014}'));
}

#[tokio::test]
async fn a_repo_that_needs_an_account_lists_nothing_to_download() {
    let (_d, _s, door) = door();
    let server = MockServer::start_async().await;
    mock_info(&server, "main", REV, json!({ "gated": "manual" })).await;
    let deny = server
        .mock_async(|when, then| {
            when.method(GET).path_includes("/tree/");
            then.status(500);
        })
        .await;
    let got = files(&door, &base_of(&server), "Org/repo").await.unwrap();
    assert!(got.files.is_empty());
    assert!(got.notes.iter().any(|n| n.contains("account")));
    assert_eq!(deny.calls_async().await, 0);
}

#[tokio::test]
async fn a_missing_repo_is_a_plain_error() {
    let (_d, _s, door) = door();
    let server = MockServer::start_async().await;
    server
        .mock_async(|when, then| {
            when.method(GET).path_includes("/api/models/");
            then.status(404)
                .body("{\"error\":\"Repository not found\"}");
        })
        .await;
    let err = files(&door, &base_of(&server), "Org/repo")
        .await
        .unwrap_err();
    let AppError::Network(m) = &err else {
        panic!("expected Network, got {err:?}");
    };
    assert!(m.contains("Hugging Face does not have"), "{m}");
    assert!(!m.contains("Repository not found"), "{m}");
}

#[tokio::test]
async fn hf_offline_is_plain_error() {
    let (_d, _s, door) = door();
    let dead = Url::parse("http://127.0.0.1:1/").unwrap();
    for err in [
        search(&door, &dead, "qwen").await.unwrap_err(),
        files(&door, &dead, "Org/repo")
            .await
            .map(|_| ())
            .unwrap_err(),
    ] {
        let AppError::Network(m) = &err else {
            panic!("expected Network, got {err:?}");
        };
        assert!(
            m.contains("internet connection") && m.contains("try again"),
            "{m}"
        );
        assert!(
            !m.to_lowercase().contains("reqwest") && !m.contains("error sending"),
            "{m}"
        );
    }
}

#[test]
fn parameters_come_from_the_name_or_stay_unknown() {
    let p = params_from_name;
    assert_eq!(p("Qwen3-8B-Q4_K_M.gguf"), Some(8.0));
    assert_eq!(p("qwen2.5-0.5b-instruct-q2_k.gguf"), Some(0.5));
    assert_eq!(p("Llama-3.2-1B-Instruct-Q8_0.gguf"), Some(1.0));
    assert_eq!(p("model.7b.Q4_K_M.gguf"), Some(7.0));
    assert_eq!(p("SmolLM2-360M-Instruct-Q8_0.gguf"), Some(0.36));
    assert_eq!(p("gemma-3-270m-it-Q4_K_M.gguf"), Some(0.27));
    assert_eq!(p("Qwen2.5-7B-Instruct-1M-Q4_K_M.gguf"), Some(7.0));
    // Mixture of experts: the size on the file name is not what runs.
    assert_eq!(p("Mixtral-8x7B-Instruct-v0.1.Q4_K_M.gguf"), None);
    assert_eq!(p("Qwen3-30B-A3B-Q4_K_M.gguf"), None);
    assert_eq!(p("Phi-3.5-MoE-instruct-Q4_K_M.gguf"), None);
    // Several different sizes, or none.
    assert_eq!(p("merge-7B-and-13B-Q4_K_M.gguf"), None);
    assert_eq!(p("Meta-Llama-3-Instruct-Q4_K_M.gguf"), None);
    assert_eq!(p("gemma-3n-E2B-it-Q4_K_M.gguf"), None);
    assert_eq!(p("model-Q4_K_M.gguf"), None);
    assert_eq!(p("m-7Bit-Q4_K_M.gguf"), None);
    assert_eq!(p("m-0B-Q4_K_M.gguf"), None);
    assert_eq!(p(""), None);
}

#[test]
fn quant_labels_are_read_from_common_names() {
    let q = |f: &str| quant_label(f);
    assert_eq!(q("Qwen3.5-4B-Q4_K_M.gguf").as_deref(), Some("Q4_K_M"));
    assert_eq!(q("model.Q5_K_S.gguf").as_deref(), Some("Q5_K_S"));
    assert_eq!(q("gemma-IQ3_XS.gguf").as_deref(), Some("IQ3_XS"));
    assert_eq!(q("m-UD-Q4_K_XL.gguf").as_deref(), Some("Q4_K_XL"));
    assert_eq!(
        q("qwen2.5-0.5b-instruct-q8_0.gguf").as_deref(),
        Some("q8_0")
    );
    assert_eq!(q("m-BF16.gguf").as_deref(), Some("BF16"));
    assert_eq!(q("m-f16.gguf").as_deref(), Some("f16"));
    assert_eq!(q("model.gguf"), None);
    assert_eq!(q("Qwen3-8B.gguf"), None);
}

#[test]
fn fit_badge_is_unknown_without_a_parameter_count() {
    let mk = |file: &str, size: u64| HfFile {
        file: file.into(),
        size,
        quant: None,
        sha256: OID.into(),
        params_b: None,
        badge: None,
        badge_label: String::new(),
        est_tokens_per_sec: None,
    };
    let mut f = HfFiles {
        repo: "Org/Mystery-GGUF".into(),
        revision: REV.into(),
        license: None,
        license_note: None,
        files: vec![
            mk("model-Q4_K_M.gguf", 4 * GIB),
            mk("tiny-0.5B-Q4_K_M.gguf", GIB / 2),
            mk("huge-70B-Q8_0.gguf", 200 * GIB),
        ],
        notes: vec![],
    };
    add_fit(&mut f, &pc(16), None);
    assert_eq!(f.files[0].badge, None);
    assert_eq!(f.files[0].badge_label, "Fit unknown");
    assert_eq!(f.files[0].params_b, None);
    assert_eq!(f.files[1].params_b, Some(0.5));
    assert!(f.files[1].badge.is_some());
    assert_ne!(f.files[1].badge_label, "Fit unknown");
    assert_eq!(f.files[2].badge, Some(Fit::TooBig));
    assert_eq!(f.files[2].badge_label, "Too big for this PC");
    // A size in the repo name counts when the file name has none.
    let mut g = HfFiles {
        repo: "Org/Thing-3B-GGUF".into(),
        files: vec![mk("model-Q4_K_M.gguf", GIB)],
        ..f.clone()
    };
    add_fit(&mut g, &pc(16), None);
    assert_eq!(g.files[0].params_b, Some(3.0));
}

#[test]
fn hf_ids_round_trip_and_partials_are_discarded_safely() {
    let d = tempfile::tempdir().unwrap();
    assert_eq!(
        parse_id("hf:Org/repo/m.gguf"),
        Some(("Org/repo".into(), "m.gguf".into()))
    );
    for bad in [
        "m",
        "hf:Org/repo",
        "hf:Org/repo/../x.gguf",
        "hf:Org/repo/a/b.gguf",
        "hf:Org/repo/x.exe",
        "qwen3-4b",
    ] {
        assert_eq!(parse_id(bad), None, "{bad}");
        assert!(discard_partial(d.path(), bad).is_err(), "{bad}");
    }
    std::fs::write(d.path().join("m.part"), b"half").unwrap();
    std::fs::write(d.path().join("m.gguf"), b"whole").unwrap();
    discard_partial(d.path(), "hf:Org/repo/m.gguf").unwrap();
    assert!(!d.path().join("m.part").exists());
    assert!(
        d.path().join("m.gguf").exists(),
        "a finished file is never touched"
    );
    // Nothing to discard is fine.
    discard_partial(d.path(), "hf:Org/repo/m.gguf").unwrap();
}
