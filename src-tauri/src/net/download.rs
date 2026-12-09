//! Resumable, checksum-verified file downloads through the network door.

use super::{NetDoor, Purpose};
use crate::error::{AppError, Result};
use futures_util::StreamExt;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_util::sync::CancellationToken;
use url::Url;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DownloadProgress {
    pub downloaded: u64,
    pub total: Option<u64>,
    pub bytes_per_sec: f64,
}

pub(crate) fn human_bytes(n: u64) -> String {
    const GB: f64 = 1_073_741_824.0;
    const MB: f64 = 1_048_576.0;
    if n as f64 >= GB {
        format!("{:.1} GB", n as f64 / GB)
    } else {
        format!("{:.0} MB", (n as f64 / MB).ceil().max(1.0))
    }
}

/// Windows reports a full disk as ERROR_DISK_FULL (112) or ERROR_HANDLE_DISK_FULL (39).
fn is_disk_full(e: &std::io::Error) -> bool {
    e.kind() == std::io::ErrorKind::StorageFull || matches!(e.raw_os_error(), Some(112) | Some(39))
}

/// Turn a write failure into a plain error. `still_needed` is the number of
/// bytes the download has yet to write, when known.
pub(crate) fn map_write_error(e: std::io::Error, still_needed: Option<u64>) -> AppError {
    if is_disk_full(&e) {
        let hint = match still_needed {
            Some(n) => format!("About {} more is needed.", human_bytes(n)),
            None => "More free space is needed.".to_string(),
        };
        AppError::DiskFull(format!(
            "{hint} Free up some space and try again; the download picks up where it stopped."
        ))
    } else {
        e.into()
    }
}

async fn hash_existing(part: &Path, hasher: &mut Sha256) -> Result<()> {
    let mut f = tokio::fs::File::open(part).await?;
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf).await?;
        if n == 0 {
            return Ok(());
        }
        hasher.update(&buf[..n]);
    }
}

fn bad_status(host: &str, status: reqwest::StatusCode) -> AppError {
    AppError::Network(format!(
        "{host} answered with an error ({status}). Try again in a little while."
    ))
}

/// First byte of a `Content-Range: bytes START-END/TOTAL` header.
fn content_range_start(resp: &reqwest::Response) -> Option<u64> {
    let v = resp
        .headers()
        .get(reqwest::header::CONTENT_RANGE)?
        .to_str()
        .ok()?;
    v.strip_prefix("bytes ")?
        .split('-')
        .next()?
        .trim()
        .parse()
        .ok()
}

/// Download `url` to `dest`, verifying `expected_sha256` (hex). Data goes to
/// `dest.with_extension("part")` and is resumed from there if it exists. The
/// final file only appears once the checksum matches. Cancelling keeps the partial file.
///
/// On a checksum mismatch the `.part` file is deleted. A file that already
/// existed at `dest` is left untouched: this run never wrote it, and deleting
/// something it did not create risks data loss.
pub async fn download_file(
    door: &NetDoor,
    url: &Url,
    purpose: Purpose,
    dest: &Path,
    expected_sha256: &str,
    progress: impl Fn(DownloadProgress) + Send,
    cancel: CancellationToken,
) -> Result<PathBuf> {
    let part = dest.with_extension("part");
    if let Some(parent) = dest.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    let host = url.host_str().unwrap_or("unknown").to_string();

    let mut existing = match tokio::fs::metadata(&part).await {
        Ok(m) => m.len(),
        Err(_) => 0,
    };

    let (resp, _guard) = loop {
        let range = (existing > 0).then_some(existing);
        let (resp, guard) = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(AppError::Cancelled),
            r = door.get_ranged(url, purpose, range) => r?,
        };
        let status = resp.status();
        if range.is_some() && status == reqwest::StatusCode::RANGE_NOT_SATISFIABLE {
            // Either the partial file is already complete, or it does not fit
            // what the server has.
            let mut hasher = Sha256::new();
            hash_existing(&part, &mut hasher).await?;
            if hex::encode(hasher.finalize()).eq_ignore_ascii_case(expected_sha256.trim()) {
                tokio::fs::rename(&part, dest).await?;
                return Ok(dest.to_path_buf());
            }
            tokio::fs::remove_file(&part).await?;
            existing = 0;
            continue;
        }
        if range.is_some()
            && status == reqwest::StatusCode::PARTIAL_CONTENT
            && content_range_start(&resp) != range
        {
            // The server sent a different slice than we asked for: start over.
            tokio::fs::remove_file(&part).await?;
            existing = 0;
            continue;
        }
        if !status.is_success() {
            return Err(bad_status(&host, status));
        }
        break (resp, guard);
    };

    let mut hasher = Sha256::new();
    let mut file;
    let mut downloaded;
    if existing > 0 && resp.status() == reqwest::StatusCode::PARTIAL_CONTENT {
        hash_existing(&part, &mut hasher).await?;
        file = tokio::fs::OpenOptions::new()
            .append(true)
            .open(&part)
            .await?;
        downloaded = existing;
    } else {
        // Fresh start, or the server ignored the Range header (200): never append.
        file = tokio::fs::File::create(&part).await?;
        downloaded = 0;
    }
    let total = resp.content_length().map(|len| len + downloaded);

    let started = Instant::now();
    let base = downloaded;
    let mut last_report = Instant::now() - Duration::from_secs(1);
    let report = |downloaded: u64| {
        let secs = started.elapsed().as_secs_f64();
        progress(DownloadProgress {
            downloaded,
            total,
            bytes_per_sec: if secs > 0.0 {
                (downloaded - base) as f64 / secs
            } else {
                0.0
            },
        });
    };

    let mut stream = resp.bytes_stream();
    loop {
        let next = tokio::select! {
            biased;
            _ = cancel.cancelled() => {
                let _ = file.flush().await;
                return Err(AppError::Cancelled);
            }
            next = stream.next() => next,
        };
        let Some(chunk) = next else { break };
        let chunk = chunk.map_err(|e| {
            // The raw reason (it names the address) is for the log only.
            crate::log_error!("download from {host} dropped: {}", e.without_url());
            AppError::Network(format!(
                "The connection to {host} dropped. Try again to resume."
            ))
        })?;
        hasher.update(&chunk);
        file.write_all(&chunk)
            .await
            .map_err(|e| map_write_error(e, total.map(|t| t.saturating_sub(downloaded))))?;
        downloaded += chunk.len() as u64;
        if last_report.elapsed() >= Duration::from_millis(100) {
            last_report = Instant::now();
            report(downloaded);
        }
    }
    file.flush().await.map_err(|e| map_write_error(e, None))?;
    drop(file);
    report(downloaded);

    let actual = hex::encode(hasher.finalize());
    if !actual.eq_ignore_ascii_case(expected_sha256.trim()) {
        let _ = tokio::fs::remove_file(&part).await;
        return Err(AppError::ChecksumMismatch);
    }
    tokio::fs::rename(&part, dest).await?;
    Ok(dest.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::tests::door;
    use httpmock::prelude::*;

    fn sha(data: &[u8]) -> String {
        hex::encode(Sha256::digest(data))
    }

    fn data(n: usize) -> Vec<u8> {
        (0..n).map(|i| (i % 251) as u8).collect()
    }

    fn url(server: &MockServer) -> Url {
        Url::parse(&server.url("/m.gguf")).unwrap()
    }

    #[tokio::test]
    async fn download_resumes_from_partial() {
        let (d, _s, door) = door();
        let all = data(5000);
        let dest = d.path().join("m.gguf");
        std::fs::write(dest.with_extension("part"), &all[..1000]).unwrap();
        let server = MockServer::start_async().await;
        let m = server
            .mock_async(|when, then| {
                when.method(GET)
                    .path("/m.gguf")
                    .header("range", "bytes=1000-");
                then.status(206)
                    .header("content-range", "bytes 1000-4999/5000")
                    .body(&all[1000..]);
            })
            .await;
        let out = download_file(
            &door,
            &url(&server),
            Purpose::ModelDownload,
            &dest,
            &sha(&all),
            |_| {},
            CancellationToken::new(),
        )
        .await
        .unwrap();
        m.assert_async().await;
        assert_eq!(out, dest);
        assert_eq!(std::fs::read(&dest).unwrap(), all);
        assert!(!dest.with_extension("part").exists());
    }

    #[tokio::test]
    async fn server_ignoring_range_restarts_from_zero() {
        let (d, _s, door) = door();
        let all = data(3000);
        let dest = d.path().join("m.gguf");
        std::fs::write(dest.with_extension("part"), &all[..500]).unwrap();
        let server = MockServer::start_async().await;
        let m = server
            .mock_async(|when, then| {
                when.method(GET)
                    .path("/m.gguf")
                    .header("range", "bytes=500-");
                then.status(200).body(&all);
            })
            .await;
        download_file(
            &door,
            &url(&server),
            Purpose::ModelDownload,
            &dest,
            &sha(&all),
            |_| {},
            CancellationToken::new(),
        )
        .await
        .unwrap();
        m.assert_async().await;
        assert_eq!(std::fs::read(&dest).unwrap(), all);
    }

    #[tokio::test]
    async fn checksum_mismatch_deletes_file() {
        let (d, _s, door) = door();
        let all = data(2000);
        let dest = d.path().join("m.gguf");
        let server = MockServer::start_async().await;
        server
            .mock_async(|when, then| {
                when.method(GET).path("/m.gguf");
                then.status(200).body(&all);
            })
            .await;
        let err = download_file(
            &door,
            &url(&server),
            Purpose::ModelDownload,
            &dest,
            &sha(b"something else"),
            |_| {},
            CancellationToken::new(),
        )
        .await
        .unwrap_err();
        assert!(matches!(err, AppError::ChecksumMismatch));
        assert!(!dest.exists());
        assert!(!dest.with_extension("part").exists());
    }

    #[tokio::test]
    async fn cancel_keeps_partial_for_resume() {
        let (d, _s, door) = door();
        let all = data(4000);
        let dest = d.path().join("m.gguf");
        let part = dest.with_extension("part");
        std::fs::write(&part, &all[..1000]).unwrap();
        let server = MockServer::start_async().await;
        server
            .mock_async(|when, then| {
                when.method(GET).path("/m.gguf");
                then.status(206).body(&all[1000..]);
            })
            .await;
        let token = CancellationToken::new();
        token.cancel();
        let err = download_file(
            &door,
            &url(&server),
            Purpose::ModelDownload,
            &dest,
            &sha(&all),
            |_| {},
            token,
        )
        .await;
        assert!(matches!(err, Err(AppError::Cancelled)));
        assert_eq!(std::fs::read(&part).unwrap(), &all[..1000]);
        assert!(!dest.exists());
    }

    #[tokio::test]
    async fn non_success_status_is_a_plain_error() {
        let (d, _s, door) = door();
        let dest = d.path().join("m.gguf");
        let server = MockServer::start_async().await;
        server
            .mock_async(|when, then| {
                when.method(GET).path("/m.gguf");
                then.status(404);
            })
            .await;
        let err = download_file(
            &door,
            &url(&server),
            Purpose::ModelDownload,
            &dest,
            "00",
            |_| {},
            CancellationToken::new(),
        )
        .await
        .unwrap_err();
        assert!(matches!(err, AppError::Network(_)));
        assert!(!dest.exists());
        assert!(!dest.with_extension("part").exists());
    }

    #[test]
    fn disk_full_is_a_plain_error() {
        let e = std::io::Error::from(std::io::ErrorKind::StorageFull);
        let err = map_write_error(e, Some(3 * 1_073_741_824));
        assert!(matches!(err, AppError::DiskFull(_)));
        let msg = err.to_string();
        assert!(msg.contains("3.0 GB"), "{msg}");
        assert!(msg.contains("free space"), "{msg}");
        let other = map_write_error(std::io::Error::other("x"), None);
        assert!(matches!(other, AppError::Io(_)));
    }

    #[tokio::test]
    async fn complete_part_with_416_is_finished_without_redownload() {
        let (d, _s, door) = door();
        let all = data(2500);
        let dest = d.path().join("m.gguf");
        std::fs::write(dest.with_extension("part"), &all).unwrap();
        let server = MockServer::start_async().await;
        server
            .mock_async(|when, then| {
                when.method(GET).path("/m.gguf").header_exists("range");
                then.status(416);
            })
            .await;
        download_file(
            &door,
            &url(&server),
            Purpose::ModelDownload,
            &dest,
            &sha(&all),
            |_| {},
            CancellationToken::new(),
        )
        .await
        .unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), all);
        assert!(!dest.with_extension("part").exists());
    }

    #[tokio::test]
    async fn wrong_part_with_416_restarts_from_zero() {
        let (d, _s, door) = door();
        let all = data(2500);
        let dest = d.path().join("m.gguf");
        std::fs::write(dest.with_extension("part"), b"junk junk").unwrap();
        let server = MockServer::start_async().await;
        server
            .mock_async(|when, then| {
                when.method(GET).path("/m.gguf").header_exists("range");
                then.status(416);
            })
            .await;
        server
            .mock_async(|when, then| {
                when.method(GET).path("/m.gguf").is_true(|r| {
                    !r.headers_vec()
                        .iter()
                        .any(|(k, _)| k.eq_ignore_ascii_case("range"))
                });
                then.status(200).body(&all);
            })
            .await;
        download_file(
            &door,
            &url(&server),
            Purpose::ModelDownload,
            &dest,
            &sha(&all),
            |_| {},
            CancellationToken::new(),
        )
        .await
        .unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), all);
    }

    #[tokio::test]
    async fn mismatched_content_range_restarts_from_zero() {
        let (d, _s, door) = door();
        let all = data(3000);
        let dest = d.path().join("m.gguf");
        std::fs::write(dest.with_extension("part"), &all[..1000]).unwrap();
        let server = MockServer::start_async().await;
        server
            .mock_async(|when, then| {
                when.method(GET).path("/m.gguf").header_exists("range");
                then.status(206)
                    .header("content-range", "bytes 0-2999/3000")
                    .body(&all);
            })
            .await;
        server
            .mock_async(|when, then| {
                when.method(GET).path("/m.gguf").is_true(|r| {
                    !r.headers_vec()
                        .iter()
                        .any(|(k, _)| k.eq_ignore_ascii_case("range"))
                });
                then.status(200).body(&all);
            })
            .await;
        download_file(
            &door,
            &url(&server),
            Purpose::ModelDownload,
            &dest,
            &sha(&all),
            |_| {},
            CancellationToken::new(),
        )
        .await
        .unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), all);
    }

    #[tokio::test]
    async fn cancel_mid_stream_keeps_flushed_bytes() {
        let (d, _s, door) = door();
        let all = data(4000);
        let dest = d.path().join("m.gguf");
        let part = dest.with_extension("part");
        let server = MockServer::start_async().await;
        server
            .mock_async(|when, then| {
                when.method(GET).path("/m.gguf");
                then.status(200).body(&all);
            })
            .await;
        let token = CancellationToken::new();
        let t2 = token.clone();
        // The first progress report fires right after bytes were written.
        let err = download_file(
            &door,
            &url(&server),
            Purpose::ModelDownload,
            &dest,
            &sha(&all),
            move |_| t2.cancel(),
            token,
        )
        .await;
        assert!(matches!(err, Err(AppError::Cancelled)));
        let kept = std::fs::read(&part).unwrap();
        assert!(!kept.is_empty());
        assert_eq!(kept, &all[..kept.len()]);
        assert!(!dest.exists());
    }

    #[tokio::test]
    async fn cancel_before_headers_keeps_partial() {
        let (d, _s, door) = door();
        let all = data(2000);
        let dest = d.path().join("m.gguf");
        let part = dest.with_extension("part");
        std::fs::write(&part, &all[..300]).unwrap();
        let server = MockServer::start_async().await;
        server
            .mock_async(|when, then| {
                when.method(GET).path("/m.gguf");
                then.status(206)
                    .header("content-range", "bytes 300-1999/2000")
                    .delay(Duration::from_secs(60))
                    .body(&all[300..]);
            })
            .await;
        let token = CancellationToken::new();
        let t2 = token.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(200)).await;
            t2.cancel();
        });
        let started = Instant::now();
        let err = download_file(
            &door,
            &url(&server),
            Purpose::ModelDownload,
            &dest,
            &sha(&all),
            |_| {},
            token,
        )
        .await;
        assert!(matches!(err, Err(AppError::Cancelled)));
        // The server holds its answer for a minute, so ending well before
        // that proves the cancel did not wait for the headers. The bound is
        // loose so a busy test machine cannot make it flake.
        assert!(started.elapsed() < Duration::from_secs(30));
        assert_eq!(std::fs::read(&part).unwrap(), &all[..300]);
    }
}
