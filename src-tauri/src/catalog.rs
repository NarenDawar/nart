//! The built-in list of downloadable models, embedded at compile time.
//!
//! `role` marks which entry the recommender treats as the default (the
//! better model) and which as the fallback (the small one for weak PCs).
//! Exactly one entry of each role must exist; `load()` panics otherwise,
//! which the `catalog_entries_are_complete` test catches in CI.

use serde::{Deserialize, Serialize};
use url::Url;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CatalogRole {
    Default,
    Fallback,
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
    serde_json::from_str(include_str!("../../catalog/models.json"))
        .expect("catalog/models.json is valid")
}

#[cfg(test)]
mod tests {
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
    }
}
