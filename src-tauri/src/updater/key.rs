//! The public half of the updater signing key, base64 of the `.pub` file
//! `tauri signer generate` writes. Only installers signed with the matching
//! private key (a GitHub Actions secret, backed up by the owner) are run.
//!
//! Empty until the owner creates the release key (Plan 4, Task 3, Step 7).
//! While it is empty every update is refused at the signature check, and the
//! release workflow refuses to build. The release build also needs
//! `bundle.createUpdaterArtifacts: true` (Task 6's tauri.release.conf.json),
//! or no `.sig` and no `latest.json` are published and every check fails.

pub const UPDATE_PUBKEY: &str = "";
