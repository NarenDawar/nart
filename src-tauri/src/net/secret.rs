//! A value that must never be printed: a remote engine's key.
//!
//! `Debug` and `Display` show `<redacted>`, it is not `Serialize`, and the
//! only way to read it is `expose`, which `NetDoor` calls to set the
//! `Authorization` header (reqwest marks that header sensitive, so its own
//! `Debug` hides it too). Search for `expose(` to audit every use.

#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    pub fn new(value: impl Into<String>) -> Self {
        Secret(value.into())
    }

    /// The raw value. Only for sending it where it belongs, or storing it in
    /// the encrypted database; never for logs, messages or errors.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(<redacted>)")
    }
}

impl std::fmt::Display for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("<redacted>")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secret_never_prints_its_value() {
        let s = Secret::new("SENTINEL-abcdefghijklmnopqrstuvwxyz0123");
        assert_eq!(format!("{s:?}"), "Secret(<redacted>)");
        assert_eq!(format!("{s}"), "<redacted>");
        assert_eq!(
            format!("{:#?}", Some(&s)),
            "Some(\n    Secret(<redacted>),\n)"
        );
        assert_eq!(s.expose(), "SENTINEL-abcdefghijklmnopqrstuvwxyz0123");
    }
}
