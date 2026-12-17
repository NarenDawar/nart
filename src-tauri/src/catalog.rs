//! The built-in list of downloadable models, embedded at compile time.
//!
//! `role` marks which entry the recommender treats as the default (the
//! better model) and which as the fallback (the small one for weak PCs).
//! Exactly one entry of each of those two roles must exist; `load()` panics
//! otherwise, which the `catalog_entries_are_complete` test catches in CI.
//! Every other entry has the role `library`: it shows in the model library
//! but is never recommended at first run.

use serde::{Deserialize, Serialize};
use url::Url;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CatalogRole {
    Default,
    Fallback,
    /// Extra entries for the library. Never the recommended or fallback model.
    Library,
}

/// Ids of models taken from Hugging Face start with this. The built-in list
/// never uses it.
pub const HF_ID_PREFIX: &str = "hf:";

/// A model's picture add-on (llama.cpp `mmproj`): what lets it see pictures.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Projector {
    pub file: String,
    pub url: Url,
    pub sha256: String,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CatalogModel {
    pub role: CatalogRole,
    pub id: String,
    pub name: String,
    pub blurb: String,
    pub repo: String,
    pub file: String,
    pub url: Url,
    pub sha256: String,
    pub size_bytes: u64,
    pub license: String,
    pub params_b: f32,
    pub max_context: u32,
    /// The model can think before it answers (Qwen3.5's `enable_thinking`).
    /// Missing in the JSON means true.
    #[serde(default = "thinks_by_default")]
    pub thinks: bool,
    /// Set for models that can see pictures, once their add-on is downloaded.
    #[serde(default)]
    pub projector: Option<Projector>,
}

fn thinks_by_default() -> bool {
    true
}

impl CatalogModel {
    /// Where the model came from, as stored in the `models` table.
    pub fn source(&self) -> &'static str {
        if self.id.starts_with(HF_ID_PREFIX) {
            "huggingface"
        } else {
            "catalog"
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Catalog {
    pub models: Vec<CatalogModel>,
}

impl Catalog {
    pub fn default_model(&self) -> &CatalogModel {
        self.by_role(CatalogRole::Default)
    }

    pub fn fallback_model(&self) -> &CatalogModel {
        self.by_role(CatalogRole::Fallback)
    }

    pub fn get(&self, id: &str) -> Option<&CatalogModel> {
        self.models.iter().find(|m| m.id == id)
    }

    fn by_role(&self, role: CatalogRole) -> &CatalogModel {
        self.models
            .iter()
            .find(|m| m.role == role)
            .expect("catalog has one entry per role")
    }
}

/// Parses the embedded catalog. The file ships inside the app, so a parse
/// failure is a build defect, not a runtime condition.
pub fn load() -> Catalog {
    #[cfg(debug_assertions)]
    if let Some(path) = std::env::var_os("MOSS_CATALOG_OVERRIDE") {
        return load_override(std::path::Path::new(&path));
    }
    serde_json::from_str(include_str!("../../catalog/models.json"))
        .expect("catalog/models.json is valid")
}

/// Debug builds only: the catalog from a JSON file named by
/// `MOSS_CATALOG_OVERRIDE`, so end-to-end tests download a tiny model from a
/// local server instead of the internet. Stops with a clear message when the
/// file is unusable, rather than quietly falling back to the real catalog.
#[cfg(debug_assertions)]
fn load_override(path: &std::path::Path) -> Catalog {
    let text = std::fs::read_to_string(path)
        .unwrap_or_else(|e| panic!("MOSS_CATALOG_OVERRIDE {}: {e}", path.display()));
    let c: Catalog = serde_json::from_str(&text)
        .unwrap_or_else(|e| panic!("MOSS_CATALOG_OVERRIDE {}: {e}", path.display()));
    for role in [CatalogRole::Default, CatalogRole::Fallback] {
        assert_eq!(
            c.models.iter().filter(|m| m.role == role).count(),
            1,
            "MOSS_CATALOG_OVERRIDE needs exactly one {role:?} entry"
        );
    }
    c
}

#[cfg(test)]
mod tests {
    #[cfg(debug_assertions)]
    #[test]
    fn override_file_replaces_the_catalog() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("catalog.json");
        let mut c = load();
        c.models[0].url = "http://127.0.0.1:9/m.gguf".parse().unwrap();
        c.models[0].file = "m.gguf".into();
        std::fs::write(&path, serde_json::to_string(&c).unwrap()).unwrap();
        let got = load_override(&path);
        assert_eq!(got.models[0].url.host_str(), Some("127.0.0.1"));
        assert_eq!(got.models.len(), c.models.len());
    }

    #[cfg(debug_assertions)]
    #[test]
    #[should_panic(expected = "exactly one")]
    fn override_needs_both_roles() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("catalog.json");
        let mut c = load();
        c.models.truncate(1);
        std::fs::write(&path, serde_json::to_string(&c).unwrap()).unwrap();
        load_override(&path);
    }

    use super::*;

    #[test]
    fn catalog_entries_are_complete() {
        let c = load();
        assert!(c.models.len() >= 2);
        for m in &c.models {
            assert_eq!(m.sha256.len(), 64, "{}", m.id);
            assert!(
                m.sha256.chars().all(|ch| ch.is_ascii_hexdigit()),
                "{}",
                m.id
            );
            assert!(
                ["Apache-2.0", "MIT"].contains(&m.license.as_str()),
                "{}",
                m.id
            );
            assert_eq!(m.url.host_str(), Some("huggingface.co"), "{}", m.id);
            assert_eq!(m.url.scheme(), "https");
            assert!(m.url.path().ends_with(&m.file), "{}", m.id);
            // Pinned to an immutable 40-hex commit revision, never `main`.
            let segs: Vec<&str> = m.url.path_segments().unwrap().collect();
            let rev = segs[segs.len() - 2];
            assert_eq!(segs[segs.len() - 3], "resolve", "{}", m.id);
            assert!(
                rev.len() == 40 && rev.chars().all(|c| c.is_ascii_hexdigit()),
                "{} url revision is {rev}",
                m.id
            );
            assert!(m.size_bytes > 0 && m.max_context > 0);
        }
        assert_eq!(
            c.models
                .iter()
                .filter(|m| m.role == CatalogRole::Default)
                .count(),
            1
        );
        assert_eq!(
            c.models
                .iter()
                .filter(|m| m.role == CatalogRole::Fallback)
                .count(),
            1
        );
        assert!(c.default_model().size_bytes > c.fallback_model().size_bytes);
        // Ids pick the model everywhere (settings, downloads): no two alike.
        let mut ids: Vec<&str> = c.models.iter().map(|m| m.id.as_str()).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), c.models.len(), "catalog ids must be unique");
    }

    #[test]
    fn qwen_models_think_and_phi_does_not() {
        let c = load();
        for m in c.models.iter().filter(|m| m.id.starts_with("qwen3.5-")) {
            assert!(m.thinks, "{}", m.id);
        }
        assert!(!c.get("phi-4-q4km").unwrap().thinks);
    }

    #[test]
    fn qwen_models_have_a_picture_addon_and_phi_does_not() {
        let c = load();
        for m in c.models.iter().filter(|m| m.id.starts_with("qwen3.5-")) {
            let p = m
                .projector
                .as_ref()
                .unwrap_or_else(|| panic!("{} has no projector", m.id));
            assert_eq!(p.file, "mmproj-F16.gguf", "{}", m.id);
            assert_eq!(p.url.host_str(), Some("huggingface.co"), "{}", m.id);
            assert_eq!(p.url.scheme(), "https", "{}", m.id);
            assert!(p.url.path().ends_with("/mmproj-F16.gguf"), "{}", m.id);
            let segs: Vec<&str> = p.url.path_segments().unwrap().collect();
            let msegs: Vec<&str> = m.url.path_segments().unwrap().collect();
            assert_eq!(
                segs[segs.len() - 2],
                msegs[msegs.len() - 2],
                "{} projector uses a different revision",
                m.id
            );
            assert_eq!(p.sha256.len(), 64, "{}", m.id);
            assert!(
                p.sha256
                    .chars()
                    .all(|ch| ch.is_ascii_digit() || ('a'..='f').contains(&ch)),
                "{}",
                m.id
            );
            assert!(p.size_bytes > 100 * 1024 * 1024, "{}", m.id);
        }
        assert!(c.get("phi-4-q4km").unwrap().projector.is_none());
    }

    #[test]
    fn thinks_defaults_to_true_when_missing() {
        let m: CatalogModel = serde_json::from_value(serde_json::json!({
            "role": "library",
            "id": "example-1b-q4km",
            "name": "Example 1B",
            "blurb": "",
            "repo": "example/model-GGUF",
            "file": "model-Q4_K_M.gguf",
            "url": "https://huggingface.co/example/model-GGUF/resolve/0123456789abcdef0123456789abcdef01234567/model-Q4_K_M.gguf",
            "sha256": "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
            "size_bytes": 1,
            "license": "MIT",
            "params_b": 1.0,
            "max_context": 2048
        }))
        .unwrap();
        assert!(m.thinks);
    }
}
