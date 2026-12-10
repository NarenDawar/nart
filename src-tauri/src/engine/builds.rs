//! The optional CUDA build of llama-server: where it lives and how it is
//! fetched. Pinned in engine.lock's [cuda] table.

use crate::error::{AppError, Result};
use crate::net::download::download_file;
use crate::net::{NetDoor, Purpose};
use std::path::{Path, PathBuf};
use tokio_util::sync::CancellationToken;
use url::Url;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CudaLock {
    pub build: String, // top-level `build` (e.g. "b12329")
    pub asset: String,
    pub sha256: String,
    pub size_bytes: u64,
    pub cudart_asset: String,
    pub cudart_sha256: String,
    pub cudart_size_bytes: u64,
}

const LOCK: &str = include_str!("../../engine.lock");

/// Parses engine.lock: `build` from the top part, the rest from the [cuda] table.
pub fn parse_lock(text: &str) -> Option<CudaLock> {
    let mut build = None;
    let mut asset = None;
    let mut sha256 = None;
    let mut size_bytes = None;
    let mut cudart_asset = None;
    let mut cudart_sha256 = None;
    let mut cudart_size_bytes = None;
    let mut in_cuda = false;
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line == "[cuda]" {
            in_cuda = true;
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        let value = value.trim();
        let value = value
            .strip_prefix('"')
            .and_then(|v| v.strip_suffix('"'))
            .unwrap_or(value);
        if in_cuda {
            match key {
                "asset" => asset = Some(value.to_string()),
                "sha256" => sha256 = Some(value.to_string()),
                "size_bytes" => size_bytes = value.parse().ok(),
                "cudart_asset" => cudart_asset = Some(value.to_string()),
                "cudart_sha256" => cudart_sha256 = Some(value.to_string()),
                "cudart_size_bytes" => cudart_size_bytes = value.parse().ok(),
                _ => {}
            }
        } else if key == "build" {
            build = Some(value.to_string());
        }
    }
    Some(CudaLock {
        build: build?,
        asset: asset?,
        sha256: sha256?,
        size_bytes: size_bytes?,
        cudart_asset: cudart_asset?,
        cudart_sha256: cudart_sha256?,
        cudart_size_bytes: cudart_size_bytes?,
    })
}

/// `parse_lock(LOCK)`, which a test proves always succeeds.
pub fn cuda_lock() -> CudaLock {
    parse_lock(LOCK).expect("engine.lock has a [cuda] table")
}

/// Total download size (both zips).
pub fn download_bytes(lock: &CudaLock) -> u64 {
    lock.size_bytes.saturating_add(lock.cudart_size_bytes)
}

/// `<data_dir>/engines/cuda-<build>`.
pub fn cuda_dir(data_dir: &Path) -> PathBuf {
    data_dir
        .join("engines")
        .join(format!("cuda-{}", cuda_lock().build))
}

/// Path of `llama-server.exe` inside `dir` when it is a file there.
pub fn cuda_installed(dir: &Path) -> Option<PathBuf> {
    let server = dir.join("llama-server.exe");
    server.is_file().then_some(server)
}

/// Release URL of an asset: `https://github.com/ggml-org/llama.cpp/releases/download/<build>/<asset>`.
pub fn asset_url(build: &str, asset: &str) -> Url {
    Url::parse(&format!(
        "https://github.com/ggml-org/llama.cpp/releases/download/{build}/{asset}"
    ))
    .expect("the release address is a web address")
}

/// Extracts from `zip_path` into `dir` only `llama-server.exe` and files ending in `.dll`
/// (case-insensitive), flattened (directory parts inside the zip are dropped; use only the
/// file name, and skip any entry whose file name is empty, `.` or `..`). Returns the
/// number of files written. Blocking; callers run it in spawn_blocking.
pub fn unpack(zip_path: &Path, dir: &Path) -> Result<usize> {
    let file = std::fs::File::open(zip_path).map_err(damaged)?;
    let mut archive = zip::ZipArchive::new(file).map_err(damaged)?;
    std::fs::create_dir_all(dir)?;
    let mut written = 0;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(damaged)?;
        if entry.is_dir() {
            continue;
        }
        let name = entry.name();
        let file_name = name.rsplit(['/', '\\']).next().unwrap_or("");
        if file_name.is_empty() || file_name == "." || file_name == ".." {
            continue;
        }
        let keep = file_name.eq_ignore_ascii_case("llama-server.exe")
            || file_name.to_ascii_lowercase().ends_with(".dll");
        if !keep {
            continue;
        }
        let out_path = dir.join(file_name);
        let mut out = std::fs::File::create(&out_path)?;
        std::io::copy(&mut entry, &mut out)?;
        written += 1;
    }
    Ok(written)
}

/// Downloads both zips through the door into `<dir>.download/` with
/// `net::download::download_file(door, &url, purpose = Purpose::EngineDownload, dest, sha256, progress, cancel)`,
/// then unpacks both into a fresh `<dir>.staging/` (spawn_blocking), checks
/// `llama-server.exe` is there, removes any old `dir`, renames staging to `dir`, and
/// deletes the `.download` folder. On any failure removes `.staging` (keep `.download` only
/// when the error is `AppError::Cancelled`, so a resumed download can continue) and returns
/// the error. `progress` receives (bytes so far across both files, `download_bytes(lock)`).
pub async fn fetch(
    door: &NetDoor,
    lock: &CudaLock,
    dir: &Path,
    base_url: Option<&Url>, // tests pass a local server base; None = asset_url(...)
    progress: impl Fn(u64, u64) + Send + Sync,
    cancel: CancellationToken,
) -> Result<PathBuf> {
    let download_dir = side_path(dir, ".download");
    let staging = side_path(dir, ".staging");

    let result = async {
        tokio::fs::create_dir_all(&download_dir).await?;

        let resolve = |asset: &str| -> Result<Url> {
            match base_url {
                Some(base) => base.join(asset).map_err(|e| {
                    crate::log_error!("the faster engine download address could not be built: {e}");
                    AppError::Failed(
                        "The faster engine download could not start. Try again.".into(),
                    )
                }),
                None => Ok(asset_url(&lock.build, asset)),
            }
        };
        let main_url = resolve(&lock.asset)?;
        let cudart_url = resolve(&lock.cudart_asset)?;
        let main_zip = download_dir.join(&lock.asset);
        let cudart_zip = download_dir.join(&lock.cudart_asset);
        let first = lock.size_bytes;
        let total = download_bytes(lock);

        download_file(
            door,
            &main_url,
            Purpose::EngineDownload,
            &main_zip,
            &lock.sha256,
            |p| progress(p.downloaded, total),
            cancel.clone(),
        )
        .await?;
        download_file(
            door,
            &cudart_url,
            Purpose::EngineDownload,
            &cudart_zip,
            &lock.cudart_sha256,
            |p| progress(first.saturating_add(p.downloaded), total),
            cancel.clone(),
        )
        .await?;

        if staging.exists() {
            tokio::fs::remove_dir_all(&staging).await?;
        }
        tokio::fs::create_dir_all(&staging).await?;

        let main_for_unpack = main_zip.clone();
        let cudart_for_unpack = cudart_zip.clone();
        let staging_for_unpack = staging.clone();
        let _written = tokio::task::spawn_blocking(move || -> Result<usize> {
            let a = unpack(&main_for_unpack, &staging_for_unpack)?;
            let b = unpack(&cudart_for_unpack, &staging_for_unpack)?;
            Ok(a + b)
        })
        .await
        .map_err(|_| {
            AppError::Failed("The faster engine download could not be unpacked. Try again.".into())
        })??;

        if cuda_installed(&staging).is_none() {
            return Err(damaged("llama-server.exe was missing after unpacking"));
        }

        if dir.exists() {
            tokio::fs::remove_dir_all(dir).await?;
        }
        tokio::fs::rename(&staging, dir).await?;
        let _ = tokio::fs::remove_dir_all(&download_dir).await;

        Ok(dir.join("llama-server.exe"))
    }
    .await;

    match &result {
        Ok(_) => {}
        Err(AppError::Cancelled) => {
            let _ = tokio::fs::remove_dir_all(&staging).await;
        }
        Err(_) => {
            let _ = tokio::fs::remove_dir_all(&staging).await;
            let _ = tokio::fs::remove_dir_all(&download_dir).await;
        }
    }
    result
}

/// The damaged-download message, with the cause for the log only.
fn damaged(cause: impl std::fmt::Display) -> AppError {
    crate::log_error!("the faster engine download could not be read: {cause}");
    AppError::Failed("The faster engine download was damaged. Try again.".into())
}

/// `<dir><suffix>`, e.g. `<dir>.download`, built by appending to the path.
fn side_path(dir: &Path, suffix: &str) -> PathBuf {
    let mut path = dir.as_os_str().to_os_string();
    path.push(suffix);
    PathBuf::from(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use httpmock::prelude::*;
    use sha2::{Digest, Sha256};
    use std::io::Write;
    use std::path::Component;

    fn sha(data: &[u8]) -> String {
        hex::encode(Sha256::digest(data))
    }

    fn write_zip(path: &Path, files: &[(&str, &[u8])]) {
        let mut zip = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
        for (name, data) in files.iter().copied() {
            zip.start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(data).unwrap();
        }
        zip.finish().unwrap();
    }

    fn lock_for(main: &[u8], cudart: &[u8]) -> CudaLock {
        CudaLock {
            build: "b-test".into(),
            asset: "engine.zip".into(),
            sha256: sha(main),
            size_bytes: main.len() as u64,
            cudart_asset: "cudart.zip".into(),
            cudart_sha256: sha(cudart),
            cudart_size_bytes: cudart.len() as u64,
        }
    }

    #[test]
    fn lock_parses_cuda_table() {
        let lock = cuda_lock();
        assert_eq!(lock.build, "b12329");
        assert_eq!(lock.asset, "llama-b12329-bin-win-cuda-12.4-x64.zip");
        assert_eq!(lock.cudart_size_bytes, 391443627);
        assert!(parse_lock("build = \"b1\"\n").is_none());
    }

    #[test]
    fn cuda_dir_is_under_engines() {
        let path = cuda_dir(Path::new("D"));
        let mut parts = path.components().rev();
        assert_eq!(
            parts.next(),
            Some(Component::Normal(std::ffi::OsStr::new("cuda-b12329")))
        );
        assert_eq!(
            parts.next(),
            Some(Component::Normal(std::ffi::OsStr::new("engines")))
        );
    }

    #[test]
    fn unpack_keeps_only_server_and_dlls() {
        let temp = tempfile::tempdir().unwrap();
        let zip_path = temp.path().join("build.zip");
        write_zip(
            &zip_path,
            &[
                ("build/bin/llama-server.exe", b"server"),
                ("build/bin/ggml-cuda.dll", b"dll"),
                ("build/bin/CUBLAS64_12.DLL", b"cublas"),
                ("build/bin/llama-cli.exe", b"cli"),
                ("README.md", b"readme"),
                ("../evil.dll", b"evil"),
            ],
        );
        let dir = temp.path().join("out");
        let written = unpack(&zip_path, &dir).unwrap();
        assert_eq!(written, 4);
        let mut names: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(
            names,
            [
                "CUBLAS64_12.DLL",
                "evil.dll",
                "ggml-cuda.dll",
                "llama-server.exe"
            ]
        );
        assert_eq!(std::fs::read(dir.join("evil.dll")).unwrap(), b"evil");
        // Nothing was written outside `dir`.
        let mut roots: Vec<String> = std::fs::read_dir(temp.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        roots.sort();
        assert_eq!(roots, ["build.zip", "out"]);
    }

    #[tokio::test]
    async fn engine_download_is_logged_and_verified() {
        let (d, store, door) = crate::net::tests::door();
        let main_zip = d.path().join("engine.zip");
        let cudart_zip = d.path().join("cudart.zip");
        write_zip(
            &main_zip,
            &[
                ("build/bin/llama-server.exe", b"server"),
                ("build/bin/ggml-cuda.dll", b"dll"),
            ],
        );
        write_zip(&cudart_zip, &[("build/bin/cudart64_12.dll", b"cudart")]);
        let main_bytes = std::fs::read(&main_zip).unwrap();
        let cudart_bytes = std::fs::read(&cudart_zip).unwrap();
        let lock = lock_for(&main_bytes, &cudart_bytes);

        let server = MockServer::start_async().await;
        let main_body = main_bytes.clone();
        server
            .mock_async(move |when, then| {
                when.method(GET).path("/engine.zip");
                then.status(200).body(main_body);
            })
            .await;
        let cudart_body = cudart_bytes.clone();
        server
            .mock_async(move |when, then| {
                when.method(GET).path("/cudart.zip");
                then.status(200).body(cudart_body);
            })
            .await;

        let base = Url::parse(&server.url("/")).unwrap();
        let dir = d.path().join("engines").join("cuda-test");
        let reports = std::sync::Mutex::new(Vec::<(u64, u64)>::new());
        let out = fetch(
            &door,
            &lock,
            &dir,
            Some(&base),
            |so_far, total| reports.lock().unwrap().push((so_far, total)),
            CancellationToken::new(),
        )
        .await
        .unwrap();

        assert_eq!(out, dir.join("llama-server.exe"));
        assert!(cuda_installed(&dir).is_some());
        assert!(out.is_file());
        assert!(!side_path(&dir, ".download").exists());
        let total = download_bytes(&lock);
        assert_eq!(*reports.lock().unwrap().last().unwrap(), (total, total));

        let rows = crate::store::network_log::list(&store, 10).unwrap();
        assert!(!rows.is_empty());
        assert!(
            rows.iter()
                .all(|r| r.purpose == "Downloading the faster engine"),
            "{rows:?}"
        );

        // A wrong checksum for the second zip fails and leaves nothing installed.
        let mut bad = lock.clone();
        bad.cudart_sha256 = "00".repeat(32);
        let dir2 = d.path().join("engines").join("cuda-bad");
        let err = fetch(
            &door,
            &bad,
            &dir2,
            Some(&base),
            |_, _| {},
            CancellationToken::new(),
        )
        .await
        .unwrap_err();
        assert!(matches!(err, AppError::ChecksumMismatch));
        assert!(cuda_installed(&dir2).is_none());
        assert!(!side_path(&dir2, ".staging").exists());
    }

    #[tokio::test]
    async fn fetch_without_server_in_zip_fails_cleanly() {
        let (d, _store, door) = crate::net::tests::door();
        let main_zip = d.path().join("engine.zip");
        let cudart_zip = d.path().join("cudart.zip");
        write_zip(&main_zip, &[("build/bin/ggml-cuda.dll", b"dll")]);
        write_zip(&cudart_zip, &[("build/bin/cudart64_12.dll", b"cudart")]);
        let main_bytes = std::fs::read(&main_zip).unwrap();
        let cudart_bytes = std::fs::read(&cudart_zip).unwrap();
        let lock = lock_for(&main_bytes, &cudart_bytes);

        let server = MockServer::start_async().await;
        let main_body = main_bytes.clone();
        server
            .mock_async(move |when, then| {
                when.method(GET).path("/engine.zip");
                then.status(200).body(main_body);
            })
            .await;
        let cudart_body = cudart_bytes.clone();
        server
            .mock_async(move |when, then| {
                when.method(GET).path("/cudart.zip");
                then.status(200).body(cudart_body);
            })
            .await;

        let base = Url::parse(&server.url("/")).unwrap();
        let dir = d.path().join("engines").join("cuda-noserver");
        let err = fetch(
            &door,
            &lock,
            &dir,
            Some(&base),
            |_, _| {},
            CancellationToken::new(),
        )
        .await
        .unwrap_err();
        assert_eq!(
            err.to_string(),
            "The faster engine download was damaged. Try again."
        );
        assert!(!dir.exists());
    }
}
