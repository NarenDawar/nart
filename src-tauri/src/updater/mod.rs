//! Opt-in updates, through the network door.
//!
//! Not `tauri-plugin-updater`: it makes its own HTTP requests, which would
//! bypass `NetDoor` and the network log (spec §6.6). This module reads the
//! `latest.json` that `tauri-action` publishes on GitHub Releases, downloads
//! the installer through the door, checks its minisign signature (the scheme
//! Tauri uses) and runs the NSIS installer the way the plugin does.

pub mod key;
pub mod manifest;
pub mod verify;

use crate::chat::service::ActiveStreams;
use crate::error::{AppError, Result};
use crate::net::{NetDoor, Purpose};
use crate::store::{Store, settings};
use futures_util::StreamExt;
use semver::Version;
use serde::Serialize;
use std::path::{Path, PathBuf};
use tokio::io::AsyncWriteExt;
use url::Url;

pub use manifest::Manifest;

/// Where the newest release's manifest lives. GitHub redirects renamed
/// repositories, so this keeps working if the repository is renamed (as long
/// as no new repository takes the old name).
pub const MANIFEST_URL: &str =
    "https://github.com/NarenDawar/nart/releases/latest/download/latest.json";

/// A manifest is a few hundred bytes; anything far bigger is not one.
const MAX_MANIFEST_BYTES: usize = 64 * 1024;
/// The installer is about 25 MB; refuse to hold more than this.
const MAX_INSTALLER_BYTES: u64 = 150 * 1024 * 1024;
/// Progress goes to the window at most this often.
const PROGRESS_EVERY: std::time::Duration = std::time::Duration::from_millis(250);
/// Automatic checks happen at most once a day.
pub const CHECK_EVERY_SECS: i64 = 24 * 60 * 60;
/// Settings key: Unix seconds of the last finished check.
pub const LAST_CHECK: &str = "update_last_check";
/// The folder under the data folder that holds downloaded installers.
pub const UPDATES_DIR: &str = "updates";

/// What `tauri-plugin-updater` 2.x passes to an NSIS installer in passive
/// mode with restart-after-install: progress only, update mode, start the app
/// again afterwards, no extra arguments for it. See `updater_parameters` and
/// `WindowsUpdateInstallMode::nsis_args` in tauri-apps/plugins-workspace,
/// plugins/updater/src/updater.rs and config.rs (v2 branch, December 2026).
pub const NSIS_ARGS: [&str; 4] = ["/P", "/UPDATE", "/R", "/ARGS"];

pub const MSG_CHECK_FAILED: &str = "Nart could not check for updates right now. Try again later.";
pub const MSG_BAD_UPDATE: &str =
    "The update did not pass its check, so it was not installed. Try again later.";
pub const MSG_WRITING: &str = "Wait for the reply to finish, then install.";
pub const MSG_DOWNLOADING: &str = "Wait for the model download to finish, then install.";
pub const MSG_NO_UPDATE: &str = "There is no update to install. Check for updates first.";
pub const MSG_INSTALLING: &str = "The update is already being installed.";
pub const MSG_START_FAILED: &str =
    "The installer could not be started. Try again, or download Nart again from its website.";

/// An update, as the window shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct UpdateView {
    pub version: String,
    pub notes: String,
    pub date: Option<String>,
}

impl From<&Manifest> for UpdateView {
    fn from(m: &Manifest) -> Self {
        UpdateView {
            version: m.version.to_string(),
            notes: m.notes.clone(),
            date: m.pub_date.clone(),
        }
    }
}

/// This build's version.
pub fn current_version() -> Version {
    Version::parse(env!("CARGO_PKG_VERSION")).expect("Cargo.toml version is semver")
}

/// Fetches the manifest at `url` through the door and returns it when it
/// offers something newer than `current` (see `manifest::is_offered`).
/// A connection failure keeps the door's plain message; a bad answer
/// (an error status, not a manifest) gives `MSG_CHECK_FAILED`.
pub async fn check(door: &NetDoor, url: &Url, current: &Version) -> Result<Option<Manifest>> {
    let (status, body) = door
        .get_limited(url, Purpose::UpdateCheck, MAX_MANIFEST_BYTES)
        .await?;
    if !(200..300).contains(&status) {
        crate::log_error!("update check answered {status}");
        return Err(AppError::Network(MSG_CHECK_FAILED.into()));
    }
    let m = manifest::parse(&body)?;
    Ok(manifest::is_offered(current, &m.version).then_some(m))
}

/// Whether the launch check should run: checks are on and the last one
/// finished more than a day before `now_secs` (or never).
pub fn should_check_on_launch(store: &Store, now_secs: i64) -> Result<bool> {
    if !crate::commands::first_run::update_checks_enabled(store)? {
        return Ok(false);
    }
    let last = settings::get::<i64>(store, LAST_CHECK)?;
    // A clock that went backwards also checks, rather than waiting it out.
    Ok(last.is_none_or(|t| now_secs - t > CHECK_EVERY_SECS || now_secs < t))
}

pub fn record_check(store: &Store, now_secs: i64) -> Result<()> {
    settings::set(store, LAST_CHECK, &now_secs)
}

pub fn now_secs() -> i64 {
    crate::store::now_ms() / 1000
}

/// Refuses to install while a reply or comparison is being written, while
/// delete all data runs, or while a model downloads: the installer closes the
/// app, which would cut them off.
pub fn ensure_idle(streams: &ActiveStreams, model_downloading: bool) -> Result<()> {
    if !streams.active_conversations().is_empty() || streams.is_deleting() {
        return Err(AppError::Invalid(MSG_WRITING.into()));
    }
    if model_downloading {
        return Err(AppError::Invalid(MSG_DOWNLOADING.into()));
    }
    Ok(())
}

/// Downloads the installer `m` points to into `dir/<version>/` through the
/// door, then checks its signature against `pubkey_b64`. Only a file that
/// passed is left on disk; on any failure the folder for this version is
/// removed. `progress` gets (bytes so far, total if known).
pub async fn download(
    door: &NetDoor,
    m: &Manifest,
    dir: &Path,
    pubkey_b64: &str,
    progress: impl Fn(u64, Option<u64>) + Send,
) -> Result<PathBuf> {
    let folder = dir.join(m.version.to_string());
    let result = download_into(door, m, &folder, pubkey_b64, progress).await;
    if result.is_err() {
        let _ = tokio::fs::remove_dir_all(&folder).await;
    }
    result
}

async fn download_into(
    door: &NetDoor,
    m: &Manifest,
    folder: &Path,
    pubkey_b64: &str,
    progress: impl Fn(u64, Option<u64>) + Send,
) -> Result<PathBuf> {
    // Start clean: an earlier attempt may have left files.
    let _ = tokio::fs::remove_dir_all(folder).await;
    tokio::fs::create_dir_all(folder).await?;
    let done = folder.join(format!("Nart-{}-setup.exe", m.version));

    let (resp, _guard) = door
        .get_ranged(&m.url, Purpose::UpdateDownload, None)
        .await?;
    let host = m.url.host_str().unwrap_or("unknown").to_string();
    if !resp.status().is_success() {
        crate::log_error!("update download answered {}", resp.status());
        return Err(AppError::Network(format!(
            "The update download failed ({}). Try again in a little while.",
            resp.status()
        )));
    }
    let total = resp.content_length();
    if total.is_some_and(|n| n > MAX_INSTALLER_BYTES) {
        crate::log_error!("update installer announced {total:?} bytes; refused");
        return Err(AppError::Failed(MSG_BAD_UPDATE.into()));
    }
    // Kept in memory (about 25 MB): the bytes that are checked are the bytes
    // written and run, with no window for the file to change in between.
    let mut bytes: Vec<u8> =
        Vec::with_capacity(total.unwrap_or(0).min(MAX_INSTALLER_BYTES) as usize);
    let mut last_report = std::time::Instant::now();
    let mut stream = resp.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| {
            crate::log_error!("update download from {host} dropped: {}", e.without_url());
            AppError::Network(
                "The connection dropped while downloading the update. Check the internet connection and try again.".into(),
            )
        })?;
        if (bytes.len() + chunk.len()) as u64 > MAX_INSTALLER_BYTES {
            crate::log_error!("update installer passed {MAX_INSTALLER_BYTES} bytes; refused");
            return Err(AppError::Failed(MSG_BAD_UPDATE.into()));
        }
        bytes.extend_from_slice(&chunk);
        if last_report.elapsed() >= PROGRESS_EVERY {
            last_report = std::time::Instant::now();
            progress(bytes.len() as u64, total);
        }
    }
    progress(bytes.len() as u64, total);

    let (signature, pubkey, version) = (
        m.signature.clone(),
        pubkey_b64.to_string(),
        m.version.clone(),
    );
    let bytes = tokio::task::spawn_blocking(move || {
        verify::check(&bytes, &signature, &pubkey, &version).map(|()| bytes)
    })
    .await
    .map_err(|e| AppError::Io(e.to_string()))??;
    let mut file = tokio::fs::File::create(&done).await?;
    file.write_all(&bytes).await?;
    file.flush().await?;
    Ok(done)
}

/// Starts the verified installer with `NSIS_ARGS`; the caller stops the
/// engine first and exits the app after, and the installer starts it again.
///
/// A plain spawn, not `ShellExecuteW` like `tauri-plugin-updater`: the
/// installer is per-user (`bundle.windows.nsis.installMode: "currentUser"`
/// in tauri.conf.json, pinned by `installer_is_per_user`), so it never asks
/// for elevation. A per-machine installer would fail here with error 740.
pub fn start_installer(installer: &Path) -> Result<()> {
    std::process::Command::new(installer)
        .args(NSIS_ARGS)
        .spawn()
        .map(|_| ())
        .map_err(|e| {
            crate::log_error!("could not start the installer: {e}");
            AppError::Failed(MSG_START_FAILED.into())
        })
}

/// Removes installers left from an earlier update. Run at launch: by then
/// the installer that needed them has finished.
pub async fn clear_downloads(data_dir: &Path) {
    let dir = data_dir.join(UPDATES_DIR);
    if tokio::fs::try_exists(&dir).await.unwrap_or(false)
        && let Err(e) = tokio::fs::remove_dir_all(&dir).await
    {
        crate::log_error!("could not remove old update files: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::verify::tests::{PAYLOAD, PUBKEY, SIG, signed_version_of_fixture};
    use super::*;
    use crate::net::tests::door;
    use crate::store::network_log;
    use httpmock::prelude::*;
    use std::sync::Arc;

    const MANIFEST: &str = r#"{"version":"0.9.0","notes":"n","platforms":{"windows-x86_64":{"signature":"c2ln","url":"https://github.com/x/y/releases/download/v0.9.0/a.exe"}}}"#;

    fn local_manifest(server: &MockServer) -> Manifest {
        Manifest {
            version: signed_version_of_fixture(),
            notes: String::new(),
            pub_date: None,
            url: Url::parse(&server.url("/setup.exe")).unwrap(),
            signature: SIG.trim().to_string(),
        }
    }

    fn files_in(dir: &Path) -> Vec<PathBuf> {
        fn walk(d: &Path, out: &mut Vec<PathBuf>) {
            if let Ok(rd) = std::fs::read_dir(d) {
                for e in rd.flatten() {
                    let p = e.path();
                    if p.is_dir() {
                        walk(&p, out);
                    } else {
                        out.push(p);
                    }
                }
            }
        }
        let mut out = Vec::new();
        walk(dir, &mut out);
        out
    }

    #[tokio::test]
    async fn good_installer_is_kept() {
        let (d, _store, door) = door();
        let server = MockServer::start_async().await;
        server
            .mock_async(|when, then| {
                when.method(GET).path("/setup.exe");
                then.status(200).body(PAYLOAD);
            })
            .await;
        let seen = std::sync::Mutex::new(0u64);
        let path = download(&door, &local_manifest(&server), d.path(), PUBKEY, |n, _| {
            *seen.lock().unwrap() = n;
        })
        .await
        .unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), PAYLOAD);
        assert_eq!(*seen.lock().unwrap(), PAYLOAD.len() as u64);
        assert!(path.ends_with("1.2.3/Nart-1.2.3-setup.exe"));
    }

    #[tokio::test]
    async fn tampered_installer_is_refused_and_deleted() {
        let (d, _store, door) = door();
        let mut bad = PAYLOAD.to_vec();
        bad[10] ^= 0x40;
        let server = MockServer::start_async().await;
        server
            .mock_async(|when, then| {
                when.method(GET).path("/setup.exe");
                then.status(200).body(bad);
            })
            .await;
        let dir = d.path().join("updates");
        let e = download(&door, &local_manifest(&server), &dir, PUBKEY, |_, _| {})
            .await
            .unwrap_err();
        assert!(
            matches!(e, AppError::Failed(ref m) if m == MSG_BAD_UPDATE),
            "{e:?}"
        );
        assert!(files_in(&dir).is_empty(), "{:?}", files_in(&dir));
    }

    #[tokio::test]
    async fn truncated_installer_is_refused_and_deleted() {
        let (d, _store, door) = door();
        let server = MockServer::start_async().await;
        server
            .mock_async(|when, then| {
                when.method(GET).path("/setup.exe");
                then.status(200).body(&PAYLOAD[..500]);
            })
            .await;
        let dir = d.path().join("updates");
        assert!(
            download(&door, &local_manifest(&server), &dir, PUBKEY, |_, _| {})
                .await
                .is_err()
        );
        assert!(files_in(&dir).is_empty());
    }

    #[tokio::test]
    async fn download_is_logged_as_update_download() {
        let (d, store, door) = door();
        let server = MockServer::start_async().await;
        server
            .mock_async(|when, then| {
                when.method(GET).path("/setup.exe");
                then.status(200).body(PAYLOAD);
            })
            .await;
        download(&door, &local_manifest(&server), d.path(), PUBKEY, |_, _| {})
            .await
            .unwrap();
        let rows = network_log::list(&store, 10).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].purpose, "update download");
    }

    #[tokio::test]
    async fn check_goes_through_door() {
        let (_d, store, door) = door();
        let server = MockServer::start_async().await;
        server
            .mock_async(|when, then| {
                when.method(GET).path("/latest.json");
                then.status(200).body(MANIFEST);
            })
            .await;
        let url = Url::parse(&server.url("/latest.json")).unwrap();
        let m = check(&door, &url, &Version::parse("0.1.0").unwrap())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(m.version.to_string(), "0.9.0");
        // Not newer: nothing offered.
        assert!(
            check(&door, &url, &Version::parse("0.9.0").unwrap())
                .await
                .unwrap()
                .is_none()
        );
        let rows = network_log::list(&store, 10).unwrap();
        assert_eq!(rows.len(), 2);
        assert!(
            rows.iter()
                .all(|r| r.purpose == "update check" && r.host == "127.0.0.1")
        );
    }

    #[tokio::test]
    async fn check_failure_is_plain_and_logged() {
        let (_d, store, door) = door();
        let server = MockServer::start_async().await;
        server
            .mock_async(|when, then| {
                when.method(GET).path("/latest.json");
                then.status(404).body("Not Found");
            })
            .await;
        let url = Url::parse(&server.url("/latest.json")).unwrap();
        let e = check(&door, &url, &current_version()).await.unwrap_err();
        assert!(
            matches!(e, AppError::Network(ref m) if m == MSG_CHECK_FAILED),
            "{e:?}"
        );

        // Nothing listening there: the door's own plain message.
        let closed = {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            l.local_addr().unwrap().port()
        };
        let url = Url::parse(&format!("http://127.0.0.1:{closed}/latest.json")).unwrap();
        let e = check(&door, &url, &current_version()).await.unwrap_err();
        assert!(
            matches!(e, AppError::Network(ref m) if m.starts_with("Could not reach")),
            "{e:?}"
        );
        let rows = network_log::list(&store, 10).unwrap();
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().all(|r| r.purpose == "update check"));
    }

    #[test]
    fn install_refused_while_writing() {
        let streams = Arc::new(ActiveStreams::default());
        ensure_idle(&streams, false).unwrap();
        let guard = streams
            .reserve(crate::store::conversations::ConversationId(7))
            .unwrap();
        let e = ensure_idle(&streams, false).unwrap_err();
        assert!(matches!(e, AppError::Invalid(ref m) if m == MSG_WRITING));
        drop(guard);
        let compare = crate::compare::run::reserve_slot(&streams, "busy").unwrap();
        assert!(ensure_idle(&streams, false).is_err());
        drop(compare);
        let e = ensure_idle(&streams, true).unwrap_err();
        assert!(matches!(e, AppError::Invalid(ref m) if m == MSG_DOWNLOADING));
        let deleting = streams.begin_delete().unwrap();
        assert!(ensure_idle(&streams, false).is_err());
        drop(deleting);
    }

    #[test]
    fn closing_refuses_new_replies_and_deletes() {
        let streams = Arc::new(ActiveStreams::default());
        streams.set_closing(true);
        let Err(e) = streams.reserve(crate::store::conversations::ConversationId(3)) else {
            panic!("a reply started while closing");
        };
        assert!(matches!(e, AppError::Invalid(ref m) if m == crate::chat::service::MSG_CLOSING));
        assert!(streams.begin_delete().is_none());
        streams.set_closing(false);
        assert!(
            streams
                .reserve(crate::store::conversations::ConversationId(3))
                .is_ok()
        );
    }

    #[tokio::test]
    async fn shipped_key_refuses_until_the_owner_sets_it() {
        if !key::UPDATE_PUBKEY.is_empty() {
            return; // The real key is in: covered by the release check.
        }
        let (d, _store, door) = door();
        let server = MockServer::start_async().await;
        server
            .mock_async(|when, then| {
                when.method(GET).path("/setup.exe");
                then.status(200).body(PAYLOAD);
            })
            .await;
        let e = download(
            &door,
            &local_manifest(&server),
            d.path(),
            key::UPDATE_PUBKEY,
            |_, _| {},
        )
        .await
        .unwrap_err();
        assert!(matches!(e, AppError::Failed(ref m) if m == MSG_BAD_UPDATE));
    }

    #[test]
    fn installer_is_per_user() {
        let conf: serde_json::Value =
            serde_json::from_str(include_str!("../../tauri.conf.json")).unwrap();
        assert_eq!(
            conf["bundle"]["windows"]["nsis"]["installMode"], "currentUser",
            "start_installer spawns without elevation; see its comment"
        );
    }

    #[test]
    fn launch_check_only_when_enabled_and_stale() {
        let (_d, store, _door) = door();
        let now = 1_800_000_000;
        assert!(
            !should_check_on_launch(&store, now).unwrap(),
            "off by default"
        );
        crate::commands::first_run::set_update_checks_enabled(&store, true).unwrap();
        assert!(
            should_check_on_launch(&store, now).unwrap(),
            "never checked"
        );
        record_check(&store, now - 3600).unwrap();
        assert!(!should_check_on_launch(&store, now).unwrap(), "an hour ago");
        record_check(&store, now - 25 * 3600).unwrap();
        assert!(should_check_on_launch(&store, now).unwrap(), "25 hours ago");
        record_check(&store, now + 3600).unwrap();
        assert!(
            should_check_on_launch(&store, now).unwrap(),
            "clock went back"
        );
    }

    #[tokio::test]
    async fn clear_downloads_removes_old_installers() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join(UPDATES_DIR).join("0.2.0");
        std::fs::create_dir_all(&f).unwrap();
        std::fs::write(f.join("Nart-0.2.0-setup.exe"), b"x").unwrap();
        clear_downloads(d.path()).await;
        assert!(!d.path().join(UPDATES_DIR).exists());
    }

    #[test]
    fn manifest_url_is_https_github() {
        let u = Url::parse(MANIFEST_URL).unwrap();
        assert_eq!(u.scheme(), "https");
        assert_eq!(u.host_str(), Some("github.com"));
        assert!(u.path().ends_with("/releases/latest/download/latest.json"));
    }
}
