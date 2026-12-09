use crate::error::{AppError, Result};
use std::sync::Mutex;
use zeroize::{Zeroize, Zeroizing};

pub const KEYRING_SERVICE: &str = "dev.localchat.app";
pub const KEYRING_ACCOUNT: &str = "db-key";

/// The 256-bit database key. Never printed, and wiped from memory on drop.
#[derive(Clone, PartialEq, Eq)]
pub struct DbKey([u8; 32]);

impl Drop for DbKey {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

impl DbKey {
    pub fn generate() -> Result<Self> {
        let mut b = [0u8; 32];
        getrandom::fill(&mut b).map_err(|e| AppError::KeyStore(e.to_string()))?;
        Ok(DbKey(b))
    }

    pub fn from_bytes(b: [u8; 32]) -> Self {
        DbKey(b)
    }

    pub fn to_hex(&self) -> String {
        hex::encode(self.0)
    }

    /// `PRAGMA <name> = "x'<key>'"`, for `key` and `rekey`. The text holds
    /// the key, so it is wiped when dropped.
    pub fn pragma(&self, name: &str) -> Zeroizing<String> {
        Zeroizing::new(format!("PRAGMA {name} = \"x'{}'\";", self.to_hex()))
    }

    pub fn from_hex(s: &str) -> Result<Self> {
        let v = hex::decode(s.trim()).map_err(|e| AppError::KeyStore(e.to_string()))?;
        let arr: [u8; 32] = v
            .try_into()
            .map_err(|_| AppError::KeyStore("stored key has the wrong length".into()))?;
        Ok(DbKey(arr))
    }
}

impl std::fmt::Debug for DbKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("DbKey(<redacted>)")
    }
}

pub trait KeySource {
    fn load(&self) -> Result<Option<DbKey>>;
    fn store(&self, k: &DbKey) -> Result<()>;
    fn delete(&self) -> Result<()>;
}

/// The operating system credential store (Windows Credential Manager on Windows).
pub struct KeyringSource;

impl KeyringSource {
    fn entry() -> Result<keyring::Entry> {
        Ok(keyring::Entry::new(KEYRING_SERVICE, KEYRING_ACCOUNT)?)
    }
}

impl KeySource for KeyringSource {
    fn load(&self) -> Result<Option<DbKey>> {
        match Self::entry()?.get_password() {
            Ok(s) => Ok(Some(DbKey::from_hex(&s)?)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    fn store(&self, k: &DbKey) -> Result<()> {
        Ok(Self::entry()?.set_password(&k.to_hex())?)
    }

    fn delete(&self) -> Result<()> {
        match Self::entry()?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(e.into()),
        }
    }
}

/// In-memory key source for tests.
#[derive(Default)]
pub struct MemoryKeySource(Mutex<Option<DbKey>>);

impl KeySource for MemoryKeySource {
    fn load(&self) -> Result<Option<DbKey>> {
        Ok(self.0.lock().unwrap().clone())
    }
    fn store(&self, k: &DbKey) -> Result<()> {
        *self.0.lock().unwrap() = Some(k.clone());
        Ok(())
    }
    fn delete(&self) -> Result<()> {
        *self.0.lock().unwrap() = None;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_round_trip_and_redacted_debug() {
        let k = DbKey::generate().unwrap();
        assert_eq!(DbKey::from_hex(&k.to_hex()).unwrap(), k);
        assert!(!format!("{k:?}").contains(&k.to_hex()));
        assert!(DbKey::from_hex("abcd").is_err());
    }

    #[test]
    fn key_bytes_zeroized_on_drop() {
        use std::mem::MaybeUninit;
        let mut slot = MaybeUninit::new(DbKey::from_bytes([7u8; 32]));
        // SAFETY: `slot` holds an initialized key; it is dropped exactly once
        // and then only its (still allocated) bytes are read.
        let after = unsafe {
            std::ptr::drop_in_place(slot.as_mut_ptr());
            std::ptr::read(slot.as_ptr().cast::<[u8; 32]>())
        };
        assert_eq!(after, [0u8; 32]);
    }

    #[test]
    fn memory_source_round_trip() {
        let m = MemoryKeySource::default();
        assert!(m.load().unwrap().is_none());
        let k = DbKey::generate().unwrap();
        m.store(&k).unwrap();
        assert_eq!(m.load().unwrap().unwrap(), k);
        m.delete().unwrap();
        assert!(m.load().unwrap().is_none());
    }
}
