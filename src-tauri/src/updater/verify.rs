//! Checks an installer against its minisign signature, the scheme Tauri's
//! updater uses (`tauri signer`). Both the signature and the public key come
//! as base64 of their text files.

use super::MSG_BAD_UPDATE;
use crate::error::{AppError, Result};
use base64::Engine as _;
use minisign_verify::{PublicKey, Signature};
use semver::Version;

/// Passes only when `bytes` were signed by `pubkey_b64` and the signature's
/// trusted comment names `version` (`tauri build` writes `version:<v>` there,
/// and the comment is covered by the signature, so a tampered manifest cannot
/// pair a new version number with an older installer). Any failure gives the
/// plain "did not pass its check" message; the cause goes to the log.
pub fn check(bytes: &[u8], signature_b64: &str, pubkey_b64: &str, version: &Version) -> Result<()> {
    check_inner(bytes, signature_b64, pubkey_b64, version).map_err(|why| {
        crate::log_error!("update {version} refused: {why}");
        AppError::Failed(MSG_BAD_UPDATE.into())
    })
}

fn decode_text(b64: &str) -> std::result::Result<String, String> {
    let raw = base64::engine::general_purpose::STANDARD
        .decode(b64.trim())
        .map_err(|e| format!("not base64: {e}"))?;
    String::from_utf8(raw).map_err(|_| "not text".to_string())
}

fn check_inner(
    bytes: &[u8],
    signature_b64: &str,
    pubkey_b64: &str,
    version: &Version,
) -> std::result::Result<(), String> {
    if pubkey_b64.trim().is_empty() {
        return Err("no update key is built into this copy of the app".into());
    }
    let key =
        PublicKey::decode(&decode_text(pubkey_b64)?).map_err(|e| format!("public key: {e}"))?;
    let sig =
        Signature::decode(&decode_text(signature_b64)?).map_err(|e| format!("signature: {e}"))?;
    key.verify(bytes, &sig, false)
        .map_err(|e| format!("signature does not match: {e}"))?;
    let signed = signed_version(sig.trusted_comment())
        .ok_or_else(|| "the signature names no version".to_string())?;
    if signed != version.to_string() {
        return Err(format!("signed for version {signed}, offered as {version}"));
    }
    Ok(())
}

/// The `version:` field of a trusted comment such as
/// `timestamp:1796847956\tfile:Nart_0.2.0_x64-setup.exe\tversion:0.2.0`.
fn signed_version(comment: &str) -> Option<&str> {
    comment
        .split('\t')
        .find_map(|field| field.trim().strip_prefix("version:"))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) const PUBKEY: &str = include_str!("../../tests/fixtures/updater/test.key.pub");
    pub(crate) const PAYLOAD: &[u8] = include_bytes!("../../tests/fixtures/updater/payload.bin");
    pub(crate) const SIG: &str = include_str!("../../tests/fixtures/updater/payload.bin.sig");
    const OTHER_SIG: &str = include_str!("../../tests/fixtures/updater/payload.other-key.sig");

    pub(crate) fn signed_version_of_fixture() -> Version {
        Version::parse("1.2.3").unwrap()
    }

    fn refused(r: Result<()>) {
        assert!(
            matches!(r, Err(AppError::Failed(ref m)) if m == MSG_BAD_UPDATE),
            "{r:?}"
        );
    }

    #[test]
    fn good_signature_passes() {
        check(PAYLOAD, SIG, PUBKEY, &signed_version_of_fixture()).unwrap();
    }

    #[test]
    fn other_key_is_refused() {
        refused(check(
            PAYLOAD,
            OTHER_SIG,
            PUBKEY,
            &signed_version_of_fixture(),
        ));
    }

    #[test]
    fn changed_byte_is_refused() {
        let mut bytes = PAYLOAD.to_vec();
        bytes[100] ^= 1;
        refused(check(&bytes, SIG, PUBKEY, &signed_version_of_fixture()));
    }

    #[test]
    fn signed_version_must_match_the_offer() {
        refused(check(
            PAYLOAD,
            SIG,
            PUBKEY,
            &Version::parse("9.9.9").unwrap(),
        ));
    }

    #[test]
    fn signature_without_a_version_is_refused() {
        // Good signature from its own key, but no `version:` in the comment.
        refused(check(
            PAYLOAD,
            include_str!("../../tests/fixtures/updater/payload.no-version.sig"),
            include_str!("../../tests/fixtures/updater/legacy.key.pub"),
            &signed_version_of_fixture(),
        ));
    }

    #[test]
    fn missing_key_or_garbage_is_refused() {
        refused(check(PAYLOAD, SIG, "", &signed_version_of_fixture()));
        refused(check(
            PAYLOAD,
            "not base64!",
            PUBKEY,
            &signed_version_of_fixture(),
        ));
        refused(check(
            PAYLOAD,
            SIG,
            "aGVsbG8=",
            &signed_version_of_fixture(),
        ));
    }

    /// Run by the release workflow on the installer it just built
    /// (`RELEASE_SETUP`, with its `.sig` beside it): the shipped key and
    /// version must accept it, or no copy of this release could update.
    #[test]
    #[ignore = "release workflow only"]
    fn release_installer_verifies() {
        let setup = std::env::var("RELEASE_SETUP").expect("RELEASE_SETUP names the installer");
        let bytes = std::fs::read(&setup).unwrap();
        let sig = std::fs::read_to_string(format!("{setup}.sig")).unwrap();
        check(
            &bytes,
            &sig,
            crate::updater::key::UPDATE_PUBKEY,
            &crate::updater::current_version(),
        )
        .unwrap();
    }

    #[test]
    fn reads_the_version_field() {
        assert_eq!(
            signed_version("timestamp:1\tfile:a.exe\tversion:0.2.0"),
            Some("0.2.0")
        );
        assert_eq!(signed_version("timestamp:1\tfile:a.exe"), None);
    }
}
