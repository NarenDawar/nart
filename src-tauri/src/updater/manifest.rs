//! The update manifest (`latest.json`) as `tauri-action` publishes it.

use super::MSG_CHECK_FAILED;
use crate::error::{AppError, Result};
use semver::Version;
use serde::Deserialize;
use std::collections::HashMap;
use url::Url;

/// The platform key `tauri-action` writes for a 64-bit Windows NSIS build.
pub const PLATFORM: &str = "windows-x86_64";

/// One offered update for this platform.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    pub version: Version,
    pub notes: String,
    pub pub_date: Option<String>,
    /// Where the installer is. Always https.
    pub url: Url,
    /// Base64 of the minisign `.sig` file, as `tauri signer sign` prints it.
    pub signature: String,
}

#[derive(Deserialize)]
struct Raw {
    version: String,
    #[serde(default)]
    notes: Option<String>,
    #[serde(default)]
    pub_date: Option<String>,
    platforms: HashMap<String, RawPlatform>,
}

#[derive(Deserialize)]
struct RawPlatform {
    signature: String,
    url: String,
}

/// Reads a `latest.json`. Refused, with the plain "could not check" message
/// (the cause goes to the log): not JSON, no Windows entry, a version that is
/// not semver, or an installer address that is not https.
pub fn parse(bytes: &[u8]) -> Result<Manifest> {
    let fail = |why: String| {
        crate::log_error!("update manifest refused: {why}");
        AppError::Network(MSG_CHECK_FAILED.into())
    };
    let raw: Raw = serde_json::from_slice(bytes).map_err(|e| fail(format!("not valid: {e}")))?;
    let version = Version::parse(raw.version.trim().trim_start_matches('v'))
        .map_err(|e| fail(format!("version {:?}: {e}", raw.version)))?;
    let platform = raw
        .platforms
        .get(PLATFORM)
        .ok_or_else(|| fail(format!("no {PLATFORM} entry")))?;
    let url = Url::parse(&platform.url).map_err(|e| fail(format!("installer address: {e}")))?;
    if url.scheme() != "https" {
        return Err(fail("installer address is not https".into()));
    }
    if platform.signature.trim().is_empty() {
        return Err(fail("no signature".into()));
    }
    Ok(Manifest {
        version,
        notes: raw.notes.unwrap_or_default(),
        pub_date: raw.pub_date,
        url,
        signature: platform.signature.trim().to_string(),
    })
}

/// Whether `offered` should be offered to someone running `current`: it must
/// be newer, and a pre-release (`1.1.0-beta.1`) only reaches people who are
/// already on a pre-release.
pub fn is_offered(current: &Version, offered: &Version) -> bool {
    offered > current && (offered.pre.is_empty() || !current.pre.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"{
      "version": "0.2.0",
      "notes": "Faster first run.",
      "pub_date": "2026-12-20T10:00:00Z",
      "platforms": {
        "windows-x86_64": {
          "signature": "c2lnbmF0dXJl",
          "url": "https://github.com/NarenDawar/moss/releases/download/v0.2.0/Nart_0.2.0_x64-setup.exe"
        }
      }
    }"#;

    fn v(s: &str) -> Version {
        Version::parse(s).unwrap()
    }

    #[test]
    fn manifest_parses_tauri_action_format() {
        let m = parse(SAMPLE.as_bytes()).unwrap();
        assert_eq!(m.version, v("0.2.0"));
        assert_eq!(m.notes, "Faster first run.");
        assert_eq!(m.pub_date.as_deref(), Some("2026-12-20T10:00:00Z"));
        assert_eq!(m.url.host_str(), Some("github.com"));
        assert_eq!(m.signature, "c2lnbmF0dXJl");
    }

    #[test]
    fn manifest_accepts_a_v_prefix_and_no_notes() {
        let text = SAMPLE
            .replace(r#""version": "0.2.0""#, r#""version": "v0.2.0""#)
            .replace(r#""notes": "Faster first run.","#, "");
        let m = parse(text.as_bytes()).unwrap();
        assert_eq!(m.version, v("0.2.0"));
        assert_eq!(m.notes, "");
    }

    #[test]
    fn manifest_without_windows_is_refused() {
        let text = SAMPLE.replace("windows-x86_64", "darwin-aarch64");
        let e = parse(text.as_bytes()).unwrap_err();
        assert!(matches!(e, AppError::Network(ref m) if m == MSG_CHECK_FAILED));
    }

    #[test]
    fn manifest_rejects_http_url() {
        let text = SAMPLE.replace("https://github.com", "http://github.com");
        assert!(parse(text.as_bytes()).is_err());
    }

    #[test]
    fn manifest_rejects_garbage_and_bad_versions() {
        assert!(parse(b"<html>rate limited</html>").is_err());
        let text = SAMPLE.replace(r#""0.2.0""#, r#""latest""#);
        assert!(parse(text.as_bytes()).is_err());
    }

    #[test]
    fn prerelease_only_offered_to_prerelease() {
        assert!(!is_offered(&v("1.0.0"), &v("1.1.0-beta.1")));
        assert!(is_offered(&v("1.0.0-beta.1"), &v("1.0.0-beta.2")));
        assert!(is_offered(&v("1.0.0-beta.2"), &v("1.0.0")));
        assert!(is_offered(&v("1.0.0"), &v("1.0.1")));
        assert!(!is_offered(&v("1.0.0"), &v("1.0.0")));
        assert!(!is_offered(&v("1.0.1"), &v("1.0.0")));
    }
}
