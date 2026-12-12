//! Optional passphrase mode (spec 6.6).
//!
//! In the default mode the database key sits in the operating system's
//! credential store. In passphrase mode there is no stored key: it is derived
//! from what the user types (Argon2id) every launch.
//!
//! Two small files in the data folder record the mode. They never hold a key:
//! - `key-mode` is the committed mode, and in passphrase mode the salt and
//!   cost settings the key is derived with.
//! - `key-mode.pending` is written before a switch to passphrase mode starts
//!   and removed when it ends. It carries the same salt and cost settings, so
//!   a launch that finds the database already re-keyed can still ask for the
//!   passphrase.
//!
//! Switching re-keys the database in place. The order keeps a usable key at
//! every moment, and `open_at_launch` finishes or discards a half-done switch.

use super::{Store, db_path, key::DbKey, key::KeySource};
use crate::error::{AppError, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use zeroize::Zeroizing;

const MODE_FILE: &str = "key-mode";
const PENDING_FILE: &str = "key-mode.pending";

/// The shortest passphrase accepted when setting one.
pub const MIN_LEN: usize = 8;

pub const MSG_WRONG: &str = "That passphrase didn't open your notebook. Try again.";
pub const MSG_TOO_SHORT: &str = "Use a passphrase of at least 8 characters.";
pub const MSG_MISMATCH: &str = "The two passphrases are different. Type the same one twice.";
pub const MSG_ALREADY_SET: &str =
    "A passphrase is already set. Remove it first to choose a new one.";
pub const MSG_NOT_SET: &str = "No passphrase is set, so there is nothing to remove.";
pub const MSG_SWITCH_FAILED: &str = "Changing how your notebook is locked did not finish. Your pages are safe. Close the app and open it again, then check Settings.";
pub const MSG_NOT_LOCKED: &str = "Your notebook is not waiting for a passphrase.";

/// Argon2id cost: 256 MiB, 4 passes, 1 lane. Measured at about 1 s on the
/// owner's PC (Ryzen 7 7730U, release build; 256 MiB x 2 took 0.52 s). A
/// different cost can be chosen later: each notebook stores its own.
#[cfg(not(test))]
const COST: (u32, u32, u32) = (256 * 1024, 4, 1);
/// Tests derive many keys, so they use a token cost (the cost is stored with
/// each notebook, so this exercises the same code).
#[cfg(test)]
const COST: (u32, u32, u32) = (64, 1, 1);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Kdf {
    /// Hex, 16 random bytes.
    salt: String,
    m_kib: u32,
    t: u32,
    p: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
enum Marker {
    Credential,
    Passphrase { kdf: Kdf },
}

fn read_marker(path: &Path) -> Result<Option<Marker>> {
    match std::fs::read_to_string(path) {
        Ok(s) => serde_json::from_str(&s)
            .map(Some)
            .map_err(|e| AppError::Data(format!("{}: {e}", path.display()))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// Writes the file whole or not at all: a temporary file, then a rename.
fn write_marker(path: &Path, m: &Marker) -> Result<()> {
    use std::io::Write;
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    let json = serde_json::to_vec(m).map_err(|e| AppError::Data(e.to_string()))?;
    let mut f = std::fs::File::create(&tmp)?;
    f.write_all(&json)?;
    f.sync_all()?;
    drop(f);
    std::fs::rename(&tmp, path)?;
    Ok(())
}

fn remove_file(path: &Path) -> Result<()> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}

/// Removes both mode files (the notebook they describe is gone).
pub fn clear_markers(dir: &Path) -> Result<()> {
    for name in [MODE_FILE, PENDING_FILE] {
        remove_file(&dir.join(name))?;
        remove_file(&dir.join(format!("{name}.tmp")))?;
    }
    Ok(())
}

/// Whether the notebook in `dir` is locked with a passphrase.
pub fn is_enabled(dir: &Path) -> Result<bool> {
    Ok(matches!(
        read_marker(&dir.join(MODE_FILE))?,
        Some(Marker::Passphrase { .. })
    ))
}

fn new_kdf() -> Result<Kdf> {
    let mut salt = [0u8; 16];
    getrandom::fill(&mut salt).map_err(|e| AppError::KeyStore(e.to_string()))?;
    Ok(Kdf {
        salt: hex::encode(salt),
        m_kib: COST.0,
        t: COST.1,
        p: COST.2,
    })
}

/// The database key for `passphrase`. Takes about a second: call it off the
/// interface thread.
pub fn derive_key(passphrase: &str, kdf: &Kdf) -> Result<DbKey> {
    use argon2::{Algorithm, Argon2, Params, Version};
    let fail = |e: &dyn std::fmt::Display| AppError::KeyStore(format!("key derivation: {e}"));
    let params = Params::new(kdf.m_kib, kdf.t, kdf.p, Some(32)).map_err(|e| fail(&e))?;
    let salt = hex::decode(&kdf.salt).map_err(|e| fail(&e))?;
    let mut out = Zeroizing::new([0u8; 32]);
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(passphrase.as_bytes(), &salt, out.as_mut())
        .map_err(|e| fail(&e))?;
    Ok(DbKey::from_bytes(*out))
}

/// What launch found.
#[derive(Debug)]
pub enum Launch {
    Open(super::OpenOutcome),
    /// The notebook is locked with a passphrase. Nothing was opened.
    Locked,
}

/// Opens the notebook at launch, or says it is waiting for a passphrase.
/// Finishes or discards a switch that an earlier run did not complete; only
/// the files and the credential store are read for that, never the user's text.
pub fn open_at_launch(dir: &Path, keys: &dyn KeySource) -> Result<Launch> {
    let db = db_path(dir);
    if !db.try_exists()? {
        // Nothing to unlock: stale mode files belong to a notebook that is gone.
        clear_markers(dir)?;
        return Store::open_or_create(dir, keys).map(Launch::Open);
    }
    let marker = dir.join(MODE_FILE);
    let pending = dir.join(PENDING_FILE);
    match read_marker(&marker)? {
        Some(Marker::Passphrase { .. }) => {
            // A switch back to the credential store may have stopped after the
            // re-key and before the marker was updated: then the stored key opens it.
            // The credential store may be unavailable: a passphrase notebook
            // does not need it, so that is not an error here.
            if let Some(key) = keys.load().ok().flatten()
                && Store::try_key(&db, &key)?.is_some()
            {
                crate::log_info!("finishing an interrupted switch to the stored key");
                write_marker(&marker, &Marker::Credential)?;
                remove_file(&pending)?;
                return Store::open_or_create(dir, keys).map(Launch::Open);
            }
            Ok(Launch::Locked)
        }
        Some(Marker::Credential) | None => {
            let Some(Marker::Passphrase { .. }) = read_marker(&pending)? else {
                return Store::open_or_create(dir, keys).map(Launch::Open);
            };
            // A switch to a passphrase started. If the stored key still opens the
            // notebook the re-key never happened: drop the note and carry on.
            if let Some(key) = keys.load()?
                && Store::try_key(&db, &key)?.is_some()
            {
                crate::log_info!("discarding a passphrase switch that never started");
                remove_file(&pending)?;
                return Store::open_or_create(dir, keys).map(Launch::Open);
            }
            // The re-key happened but the marker was not written: only the
            // passphrase opens it now, and unlocking completes the switch.
            crate::log_info!("an interrupted switch to a passphrase will finish at unlock");
            Ok(Launch::Locked)
        }
    }
}

/// The cost settings to unlock with: the committed ones, else those of a
/// switch that stopped part way.
fn unlock_params(dir: &Path) -> Result<Option<Kdf>> {
    for name in [MODE_FILE, PENDING_FILE] {
        if let Some(Marker::Passphrase { kdf }) = read_marker(&dir.join(name))? {
            return Ok(Some(kdf));
        }
    }
    Ok(None)
}

#[derive(Debug)]
pub enum Unlocked {
    Opened(Store),
    WrongPassphrase,
}

/// Opens the locked notebook with `passphrase`. Takes about a second.
pub fn unlock(dir: &Path, keys: &dyn KeySource, passphrase: &str) -> Result<Unlocked> {
    let Some(kdf) = unlock_params(dir)? else {
        return Err(AppError::Invalid(MSG_NOT_LOCKED.into()));
    };
    let key = derive_key(passphrase, &kdf)?;
    let Some(conn) = Store::open_keyed(&db_path(dir), &key)? else {
        return Ok(Unlocked::WrongPassphrase);
    };
    // Settle anything an interrupted switch left behind. The notebook is
    // open and correct either way, so a failure here is logged, not shown.
    let settle = write_marker(&dir.join(MODE_FILE), &Marker::Passphrase { kdf })
        .and_then(|()| remove_file(&dir.join(PENDING_FILE)))
        .and_then(|()| keys.delete());
    if let Err(e) = settle {
        crate::log_error!("could not settle the key state after unlock: {e:?}");
    }
    Ok(Unlocked::Opened(Store::from_connection(conn)))
}

/// A point in a mode switch, reported to a test hook that can stop it there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// The new key is in the credential store (switching back only).
    KeyStored,
    Rekeyed,
    MarkerWritten,
    /// The old credential entry is deleted (switching to a passphrase only).
    CredentialDeleted,
}

fn check_new(passphrase: &str, confirm: &str) -> Result<()> {
    if passphrase.chars().count() < MIN_LEN {
        return Err(AppError::Invalid(MSG_TOO_SHORT.into()));
    }
    if passphrase != confirm {
        return Err(AppError::Invalid(MSG_MISMATCH.into()));
    }
    Ok(())
}

impl Store {
    /// Changes the key of the open database in place.
    fn rekey(&self, new: &DbKey) -> Result<()> {
        self.conn().execute_batch(&new.pragma("rekey"))?;
        Ok(())
    }

    /// Credential store to passphrase. `after` is called after each step and
    /// may fail to simulate the app stopping there.
    pub(crate) fn set_passphrase_with(
        &self,
        dir: &Path,
        keys: &dyn KeySource,
        passphrase: &str,
        confirm: &str,
        mut after: impl FnMut(Step) -> Result<()>,
    ) -> Result<()> {
        if is_enabled(dir)? {
            return Err(AppError::Invalid(MSG_ALREADY_SET.into()));
        }
        check_new(passphrase, confirm)?;
        let kdf = new_kdf()?;
        let key = derive_key(passphrase, &kdf)?;
        let marker = Marker::Passphrase { kdf };
        let pending = dir.join(PENDING_FILE);
        // The note goes first, so a stop after the re-key can still ask for the passphrase.
        write_marker(&pending, &marker)?;
        if let Err(e) = self.rekey(&key) {
            remove_file(&pending)?;
            return Err(e);
        }
        after(Step::Rekeyed)?;
        write_marker(&dir.join(MODE_FILE), &marker)?;
        after(Step::MarkerWritten)?;
        keys.delete()?;
        after(Step::CredentialDeleted)?;
        remove_file(&pending)
    }

    /// Passphrase back to the credential store, after checking `current`.
    pub(crate) fn remove_passphrase_with(
        &self,
        dir: &Path,
        keys: &dyn KeySource,
        current: &str,
        mut after: impl FnMut(Step) -> Result<()>,
    ) -> Result<()> {
        let Some(Marker::Passphrase { kdf }) = read_marker(&dir.join(MODE_FILE))? else {
            return Err(AppError::Invalid(MSG_NOT_SET.into()));
        };
        let held = derive_key(current, &kdf)?;
        // The database is open already; a second connection checks the passphrase.
        if Store::try_key(&db_path(dir), &held)?.is_none() {
            return Err(AppError::Invalid(MSG_WRONG.into()));
        }
        let new = DbKey::generate()?;
        // The credential store has no entry in this mode, so the new key can
        // go there first: a stop after the re-key leaves a key that opens it.
        keys.store(&new)?;
        after(Step::KeyStored)?;
        self.rekey(&new)?;
        after(Step::Rekeyed)?;
        write_marker(&dir.join(MODE_FILE), &Marker::Credential)?;
        after(Step::MarkerWritten)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::OpenOutcome;
    use crate::store::conversations;
    use crate::store::key::MemoryKeySource;
    use crate::store::testutil::open;

    const PASS: &str = "correct horse battery";

    /// A notebook with one page in it, so a relaunch can prove nothing was lost.
    fn notebook() -> (tempfile::TempDir, MemoryKeySource, Store) {
        let (d, k, s) = crate::store::testutil::fresh();
        conversations::create_conversation(&s, "Kept page", None, None).unwrap();
        (d, k, s)
    }

    fn has_page(s: &Store) -> bool {
        conversations::list_conversations(s, None)
            .unwrap()
            .iter()
            .any(|c| c.title == "Kept page")
    }

    /// Opens the way a new launch would, unlocking with `PASS` when asked to.
    fn relaunch(dir: &Path, keys: &MemoryKeySource) -> Store {
        match open_at_launch(dir, keys).unwrap() {
            Launch::Open(OpenOutcome::Opened(s)) => s,
            Launch::Open(_) => panic!("key trouble at launch"),
            Launch::Locked => match unlock(dir, keys, PASS).unwrap() {
                Unlocked::Opened(s) => s,
                Unlocked::WrongPassphrase => panic!("passphrase refused"),
            },
        }
    }

    fn stop_at(step: Step) -> impl FnMut(Step) -> Result<()> {
        move |s| {
            if s == step {
                Err(AppError::Failed("simulated stop".into()))
            } else {
                Ok(())
            }
        }
    }

    fn set(s: &Store, d: &Path, k: &MemoryKeySource, after: impl FnMut(Step) -> Result<()>) {
        let _ = s.set_passphrase_with(d, k, PASS, PASS, after);
    }

    #[test]
    fn rekey_crash_at_each_step_recovers() {
        for step in [Step::Rekeyed, Step::MarkerWritten, Step::CredentialDeleted] {
            let (d, k, s) = notebook();
            let r = s.set_passphrase_with(d.path(), &k, PASS, PASS, stop_at(step));
            assert!(r.is_err(), "{step:?}");
            drop(s);
            let s = relaunch(d.path(), &k);
            assert!(has_page(&s), "set, stopped after {step:?}");
            drop(s);
            // And the next launch is stable: whichever mode it settled on opens again.
            let s = relaunch(d.path(), &k);
            assert!(has_page(&s), "second launch after {step:?}");
        }
        for step in [Step::KeyStored, Step::Rekeyed, Step::MarkerWritten] {
            let (d, k, s) = notebook();
            s.set_passphrase_with(d.path(), &k, PASS, PASS, |_| Ok(()))
                .unwrap();
            drop(s);
            let s = relaunch(d.path(), &k);
            let r = s.remove_passphrase_with(d.path(), &k, PASS, stop_at(step));
            assert!(r.is_err(), "{step:?}");
            drop(s);
            let s = relaunch(d.path(), &k);
            assert!(has_page(&s), "remove, stopped after {step:?}");
            drop(s);
            let s = relaunch(d.path(), &k);
            assert!(has_page(&s), "second launch after {step:?}");
        }
    }

    #[test]
    fn a_failed_rekey_leaves_credential_mode_untouched() {
        let (d, k, s) = notebook();
        std::fs::write(d.path().join(PENDING_FILE), "{}").ok();
        // Too short: refused before anything is written.
        assert!(matches!(
            s.set_passphrase_with(d.path(), &k, "short", "short", |_| Ok(())),
            Err(AppError::Invalid(m)) if m == MSG_TOO_SHORT
        ));
        assert!(matches!(
            s.set_passphrase_with(d.path(), &k, PASS, "other pass phrase", |_| Ok(())),
            Err(AppError::Invalid(m)) if m == MSG_MISMATCH
        ));
        assert!(!is_enabled(d.path()).unwrap());
        assert!(k.load().unwrap().is_some());
    }

    #[test]
    fn locked_start_opens_nothing() {
        let (d, k, s) = notebook();
        set(&s, d.path(), &k, |_| Ok(()));
        drop(s);
        assert!(k.load().unwrap().is_none());
        // The launch answer is only "locked": no store, no key, no new files.
        let before: Vec<_> = std::fs::read_dir(d.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert!(matches!(
            open_at_launch(d.path(), &k).unwrap(),
            Launch::Locked
        ));
        assert!(k.load().unwrap().is_none());
        let after: Vec<_> = std::fs::read_dir(d.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(before, after);
    }

    #[test]
    fn wrong_passphrase_is_refused_and_right_one_opens() {
        let (d, k, s) = notebook();
        set(&s, d.path(), &k, |_| Ok(()));
        drop(s);
        assert!(matches!(
            unlock(d.path(), &k, "not the passphrase").unwrap(),
            Unlocked::WrongPassphrase
        ));
        let s = relaunch(d.path(), &k);
        assert!(has_page(&s));
    }

    #[test]
    fn remove_passphrase_restores_credential_mode() {
        let (d, k, s) = notebook();
        set(&s, d.path(), &k, |_| Ok(()));
        assert!(is_enabled(d.path()).unwrap());
        assert!(matches!(
            s.remove_passphrase_with(d.path(), &k, "wrong one entirely", |_| Ok(())),
            Err(AppError::Invalid(m)) if m == MSG_WRONG
        ));
        s.remove_passphrase_with(d.path(), &k, PASS, |_| Ok(()))
            .unwrap();
        drop(s);
        assert!(!is_enabled(d.path()).unwrap());
        assert!(k.load().unwrap().is_some());
        // Opens straight away, with no passphrase.
        let s = open(d.path(), &k);
        assert!(has_page(&s));
    }

    /// A credential store that always fails, as when Windows will not answer.
    struct BrokenKeys;
    impl KeySource for BrokenKeys {
        fn load(&self) -> Result<Option<DbKey>> {
            Err(AppError::KeyStore("unavailable".into()))
        }
        fn store(&self, _: &DbKey) -> Result<()> {
            Err(AppError::KeyStore("unavailable".into()))
        }
        fn delete(&self) -> Result<()> {
            Err(AppError::KeyStore("unavailable".into()))
        }
    }

    #[test]
    fn a_passphrase_notebook_asks_for_the_passphrase_without_the_credential_store() {
        let (d, k, s) = notebook();
        set(&s, d.path(), &k, |_| Ok(()));
        drop(s);
        assert!(matches!(
            open_at_launch(d.path(), &BrokenKeys).unwrap(),
            Launch::Locked
        ));
        // Unlocking still works; only the clean-up of a stale entry is skipped.
        assert!(matches!(
            unlock(d.path(), &BrokenKeys, PASS).unwrap(),
            Unlocked::Opened(_)
        ));
    }

    #[test]
    fn markers_hold_no_key_and_go_with_the_notebook() {
        let (d, k, s) = notebook();
        set(&s, d.path(), &k, |_| Ok(()));
        let text = std::fs::read_to_string(d.path().join(MODE_FILE)).unwrap();
        assert!(text.contains("passphrase") && text.contains("salt"));
        assert!(!text.contains(PASS));
        drop(s);
        Store::wipe(d.path(), &k).unwrap();
        assert!(!d.path().join(MODE_FILE).exists());
        // A leftover marker without a notebook does not lock a new one.
        write_marker(
            &d.path().join(MODE_FILE),
            &Marker::Passphrase {
                kdf: new_kdf().unwrap(),
            },
        )
        .unwrap();
        assert!(matches!(
            open_at_launch(d.path(), &k).unwrap(),
            Launch::Open(OpenOutcome::Opened(_))
        ));
    }
}
