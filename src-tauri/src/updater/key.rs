//! The public half of the updater signing key, base64 of the `.pub` file
//! `tauri signer generate` writes. Only installers signed with the matching
//! private key (a GitHub Actions secret, backed up by the owner) are run.
//!
//! Key id A24634DF39902B59. If it is ever emptied, every update is refused at
//! the signature check and the release workflow refuses to build. The release build also needs
//! `bundle.createUpdaterArtifacts: true` (Task 6's tauri.release.conf.json),
//! or no `.sig` and no `latest.json` are published and every check fails.

pub const UPDATE_PUBKEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IEEyNDYzNERGMzk5MDJCNTkKUldSWks1QTUzelJHb3FBOUFCUXpQTzJkZnZ2eUFDb2c1UXNXbkI4QjVqK292UTBLUWMrYk5MODIK";
