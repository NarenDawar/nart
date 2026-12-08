//! The connection code the remote-engine notebook prints: `nart1:` followed
//! by base64url (no padding) of `{"u":"<address>","k":"<key>"}`.
//!
//! `remote/kaggle/connection-code.md` is the one definition of the format,
//! with valid and invalid examples; the tests below read them from there, as
//! does the notebook's own test. The address rules are `net::remote`'s
//! (checked again by the door on every request); this file adds what only a
//! code needs: the size limit, the encoding, the exact JSON shape, the key's
//! length and characters, and a bare base address (no path or query).
//!
//! Errors are plain and never repeat the code, the address or the key.

use crate::error::{AppError, Result};
use crate::net::Secret;
use crate::net::remote::{UrlRefusal, check_remote_url};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::Deserialize;
use url::Url;

/// The version prefix.
pub const PREFIX: &str = "nart1:";
/// Longest code accepted, in bytes, after trimming.
pub const MAX_CODE_BYTES: usize = 2048;
/// Shortest key accepted, in characters.
pub const MIN_KEY_CHARS: usize = 32;
/// Longest key accepted, in characters.
pub const MAX_KEY_CHARS: usize = 256;

/// A checked connection code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectionCode {
    /// The engine's base address (path `/`).
    pub url: Url,
    pub key: Secret,
    /// Plain http on the local network: show the warning.
    pub lan_http: bool,
}

/// Why a code was refused. `id` names the reason as the format file does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodeError {
    BadPrefix,
    TooLong,
    BadEncoding,
    BadJson,
    ShortKey,
    BadKey,
    Address(UrlRefusal),
}

impl CodeError {
    /// The reason's name in `connection-code.md`.
    pub fn id(self) -> &'static str {
        match self {
            CodeError::BadPrefix => "bad-prefix",
            CodeError::TooLong => "too-long",
            CodeError::BadEncoding => "bad-encoding",
            CodeError::BadJson => "bad-json",
            CodeError::ShortKey => "short-key",
            CodeError::BadKey => "bad-key",
            CodeError::Address(UrlRefusal::NotWeb) => "not-web",
            CodeError::Address(UrlRefusal::HttpPublic) => "http-public",
            CodeError::Address(UrlRefusal::Extras) => "address-extras",
            CodeError::Address(UrlRefusal::BadHost) => "bad-host",
        }
    }

    pub fn message(self) -> &'static str {
        match self {
            CodeError::BadPrefix => {
                "That isn't a Nart connection code. Copy the whole line the notebook printed, including the nart1 part at the start."
            }
            CodeError::TooLong => {
                "That connection code is far too long. Copy only the one line the notebook printed."
            }
            CodeError::BadEncoding | CodeError::BadJson => {
                "That connection code is damaged. Copy the whole line the notebook printed and paste it again."
            }
            CodeError::ShortKey | CodeError::BadKey => {
                "That connection code's key isn't valid. Run the notebook again to get a new code."
            }
            CodeError::Address(r) => r.message(),
        }
    }
}

impl std::fmt::Display for CodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.message())
    }
}

impl From<CodeError> for AppError {
    fn from(e: CodeError) -> Self {
        AppError::Invalid(e.message().into())
    }
}

/// Checks a pasted code. Nothing is sent anywhere.
pub fn check(code: &str) -> std::result::Result<ConnectionCode, CodeError> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Payload {
        u: String,
        k: String,
    }
    let code = code.trim();
    if code.len() > MAX_CODE_BYTES {
        return Err(CodeError::TooLong);
    }
    let payload = code.strip_prefix(PREFIX).ok_or(CodeError::BadPrefix)?;
    if payload.is_empty() {
        return Err(CodeError::BadEncoding);
    }
    // Strict: no padding, no `+` or `/`, canonical trailing bits.
    let json = URL_SAFE_NO_PAD
        .decode(payload)
        .map_err(|_| CodeError::BadEncoding)?;
    // Must be an object (serde would also read a two-item array into
    // `Payload`); then missing, repeated, extra or non-string members fail.
    if json.trim_ascii_start().first() != Some(&b'{') {
        return Err(CodeError::BadJson);
    }
    let p: Payload = serde_json::from_slice(&json).map_err(|_| CodeError::BadJson)?;
    let key_len = p.k.chars().count();
    if key_len < MIN_KEY_CHARS {
        return Err(CodeError::ShortKey);
    }
    if key_len > MAX_KEY_CHARS
        || !p
            .k
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~'))
    {
        return Err(CodeError::BadKey);
    }
    let url = Url::parse(&p.u).map_err(|e| {
        CodeError::Address(match e {
            url::ParseError::EmptyHost
            | url::ParseError::InvalidIpv4Address
            | url::ParseError::InvalidIpv6Address
            | url::ParseError::IdnaError
            | url::ParseError::InvalidDomainCharacter
            | url::ParseError::InvalidPort => UrlRefusal::BadHost,
            _ => UrlRefusal::NotWeb,
        })
    })?;
    let checked = check_remote_url(&url).map_err(CodeError::Address)?;
    // A base address only: the app adds the engine's paths itself.
    if url.path() != "/" || url.query().is_some() {
        return Err(CodeError::Address(UrlRefusal::Extras));
    }
    Ok(ConnectionCode {
        url,
        key: Secret::new(p.k),
        lan_http: checked.lan_http,
    })
}

/// `check`, with the refusal as a plain `AppError::Invalid`.
pub fn parse(code: &str) -> Result<ConnectionCode> {
    Ok(check(code)?)
}

/// The code for `url` and `key` (tests, and the format file's examples).
pub fn format(url: &Url, key: &Secret) -> String {
    let json = serde_json::json!({ "u": url.as_str(), "k": key.expose() });
    format!("{PREFIX}{}", URL_SAFE_NO_PAD.encode(json.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Valid {
        code: String,
        url: String,
        key: String,
        warning: bool,
    }

    /// The examples in `remote/kaggle/connection-code.md`.
    fn doc_examples() -> (Vec<Valid>, Vec<(String, String)>) {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../remote/kaggle/connection-code.md");
        // Line endings may be CRLF after a Windows checkout.
        let doc = std::fs::read_to_string(&path)
            .expect("connection-code.md exists")
            .replace("\r\n", "\n");
        let block = |tag: &str| -> Vec<Vec<String>> {
            let start = doc
                .find(&format!("```{tag}\n"))
                .unwrap_or_else(|| panic!("no {tag} block"));
            let body = &doc[start + tag.len() + 4..];
            let body = &body[..body.find("```").expect("block ends")];
            body.lines()
                .map(str::trim)
                .filter(|l| !l.is_empty() && !l.starts_with('#'))
                .map(|l| l.split(" | ").map(str::to_string).collect())
                .collect()
        };
        let valid = block("nart-valid")
            .into_iter()
            .map(|f| {
                assert_eq!(f.len(), 4, "{f:?}");
                Valid {
                    code: f[0].clone(),
                    url: f[1].clone(),
                    key: f[2].clone(),
                    warning: match f[3].as_str() {
                        "yes" => true,
                        "no" => false,
                        other => panic!("warning must be yes or no, not {other}"),
                    },
                }
            })
            .collect();
        let invalid = block("nart-invalid")
            .into_iter()
            .map(|f| {
                assert_eq!(f.len(), 2, "{f:?}");
                (f[0].clone(), f[1].clone())
            })
            .collect();
        (valid, invalid)
    }

    #[test]
    fn connection_code_accepts_the_documented_examples() {
        let (valid, _) = doc_examples();
        assert!(valid.len() >= 5);
        for v in &valid {
            let c = check(&v.code).unwrap_or_else(|e| panic!("{}: {e:?}", v.code));
            assert_eq!(c.url.as_str(), v.url);
            assert_eq!(c.key.expose(), v.key);
            assert_eq!(c.lan_http, v.warning, "{}", v.url);
            // Spaces and line breaks around a code are ignored.
            assert_eq!(check(&format!("  {}\r\n", v.code)).unwrap(), c);
        }
    }

    #[test]
    fn connection_code_rejects_bad_input() {
        let (_, invalid) = doc_examples();
        let mut ids: Vec<&str> = Vec::new();
        for (code, want) in &invalid {
            let got = check(code).map(|_| ()).map_err(CodeError::id);
            assert_eq!(got, Err(want.as_str()), "{code}");
            ids.push(want);
        }
        // The cases the plan names are all covered by the file.
        for id in [
            "bad-prefix",
            "bad-encoding",
            "bad-json",
            "short-key",
            "http-public",
            "not-web",
        ] {
            assert!(ids.contains(&id), "no {id} example");
        }
        let missing_key = format!(
            "{PREFIX}{}",
            URL_SAFE_NO_PAD.encode(r#"{"u":"https://a.example.com"}"#)
        );
        assert_eq!(check(&missing_key), Err(CodeError::BadJson));
        let ftp = format!(
            "{PREFIX}{}",
            URL_SAFE_NO_PAD.encode(format!(
                r#"{{"u":"ftp://a.example.com","k":"{}"}}"#,
                "k".repeat(40)
            ))
        );
        assert_eq!(check(&ftp), Err(CodeError::Address(UrlRefusal::NotWeb)));
        // Over 2 KB: refused before anything else is looked at.
        let url = Url::parse("https://a.example.com").unwrap();
        let long = format(&url, &Secret::new("a".repeat(2100)));
        assert!(long.len() > MAX_CODE_BYTES);
        assert_eq!(check(&long), Err(CodeError::TooLong));
        assert_eq!(check(&"x".repeat(5000)), Err(CodeError::TooLong));
        let just_fits = format(&url, &Secret::new("a".repeat(MAX_KEY_CHARS)));
        assert!(check(&just_fits).is_ok());
        // Every message is plain and repeats nothing from the code.
        for e in [
            CodeError::BadPrefix,
            CodeError::TooLong,
            CodeError::BadEncoding,
            CodeError::BadJson,
            CodeError::ShortKey,
            CodeError::BadKey,
            CodeError::Address(UrlRefusal::NotWeb),
            CodeError::Address(UrlRefusal::HttpPublic),
            CodeError::Address(UrlRefusal::Extras),
            CodeError::Address(UrlRefusal::BadHost),
        ] {
            let m = e.message();
            assert!(m.ends_with('.') && !m.contains('\u{2014}'), "{m}");
            assert!(matches!(AppError::from(e), AppError::Invalid(s) if s == m));
        }
    }

    #[test]
    fn lan_http_allowed_with_warning_flag() {
        let key = Secret::new("k".repeat(43));
        let code = |u: &str| check(&format(&Url::parse(u).unwrap(), &key));
        for lan in [
            "http://192.168.1.20:8080",
            "http://10.1.2.3",
            "http://172.20.0.9:8080",
            "http://169.254.3.4",
            "http://gpu-box.local:8080",
        ] {
            let c = code(lan).unwrap_or_else(|e| panic!("{lan}: {e:?}"));
            assert!(c.lan_http, "{lan}");
        }
        assert!(
            !code("https://quiet-river.trycloudflare.com")
                .unwrap()
                .lan_http
        );
        assert!(!code("https://192.168.1.20:8443").unwrap().lan_http);
        assert!(!code("http://127.0.0.1:8080").unwrap().lan_http);
        assert_eq!(
            code("http://example.com"),
            Err(CodeError::Address(UrlRefusal::HttpPublic))
        );
    }

    #[test]
    fn format_round_trips_and_debug_hides_the_key() {
        let url = Url::parse("https://quiet-river-1234.trycloudflare.com").unwrap();
        let key = Secret::new("SENTINEL0123456789abcdefghijklmnopqrstuv");
        let s = format(&url, &key);
        assert!(s.starts_with(PREFIX) && !s.contains('='));
        let c = check(&s).unwrap();
        assert_eq!(
            (c.url.clone(), c.key.clone(), c.lan_http),
            (url, key, false)
        );
        let dbg = format!("{c:?}");
        assert!(!dbg.contains("SENTINEL"), "{dbg}");
    }
}
