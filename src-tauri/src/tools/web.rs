pub const SEARCH_FAILED: &str = "Web search isn't working right now. DuckDuckGo didn't answer normally.";
pub const NOT_LISTED: &str = "Only pages from the search results or your messages can be opened.";
pub const NOT_A_PAGE: &str = "Only web pages can be read.";
pub const MAX_HITS: usize = 5;
pub const SNIPPET_CHARS: usize = 200;
pub const QUERY_CHARS: usize = 300;
pub const SEARCH_MAX_BYTES: usize = 1_000_000;
pub const PAGE_MAX_BYTES: usize = 2_000_000;
pub const CUT_MARKER: &str = "\n[…the page continues]";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchHit {
    pub title: String,
    pub url: String,
    pub snippet: String,
}

pub fn parse_results(_html: &str) -> Result<Vec<SearchHit>, String> {
    unimplemented!()
}

pub fn format_hits(_hits: &[SearchHit]) -> String {
    unimplemented!()
}

pub fn page_text(_html: &str, _max_chars: usize) -> String {
    unimplemented!()
}

pub fn plain_text(_text: &str, _max_chars: usize) -> String {
    unimplemented!()
}

pub fn normalize_url(_s: &str) -> Option<String> {
    unimplemented!()
}

pub fn definitions() -> serde_json::Value {
    unimplemented!()
}

pub async fn search(
    _door: &crate::net::NetDoor,
    _query: &str,
) -> Result<Vec<SearchHit>, String> {
    unimplemented!()
}

pub async fn read_page(
    _door: &crate::net::NetDoor,
    _url: &str,
    _max_chars: usize,
) -> Result<String, String> {
    unimplemented!()
}

pub struct WebContext {
    pub door: std::sync::Arc<crate::net::NetDoor>,
    pub allowed: std::sync::Mutex<std::collections::HashSet<String>>,
}

#[cfg(test)]
mod tests {
    use super::*;

    const RESULTS: &str = include_str!("../../tests/fixtures/web/ddg_results.html");
    const NO_RESULTS: &str = include_str!("../../tests/fixtures/web/ddg_no_results.html");
    const ARTICLE: &str = include_str!("../../tests/fixtures/web/article.html");

    #[test]
    fn parses_results_and_skips_ads() {
        let hits = parse_results(RESULTS).unwrap();
        assert_eq!(hits.len(), 5);
        assert!(hits.iter().all(|h| !h.url.contains("ads.example.com")));
        assert!(hits.iter().all(|h| !h.title.is_empty()));
    }

    #[test]
    fn uddg_links_are_decoded() {
        let hits = parse_results(RESULTS).unwrap();
        assert!(hits.iter().all(|h| h.url.starts_with("https://")));
        assert!(hits.iter().all(|h| !h.url.contains("duckduckgo.com/l/")));
        assert!(hits.iter().any(|h| h.url.contains("docs.rs")));
    }

    #[test]
    fn snippets_are_cut() {
        let hits = parse_results(RESULTS).unwrap();
        assert!(
            hits.iter()
                .all(|h| h.snippet.chars().count() <= SNIPPET_CHARS)
        );
    }

    #[test]
    fn no_results_page_is_empty_ok() {
        assert_eq!(parse_results(NO_RESULTS), Ok(vec![]));
    }

    #[test]
    fn odd_page_is_a_failure() {
        assert_eq!(
            parse_results("<html><body>blocked</body></html>"),
            Err(SEARCH_FAILED.to_string())
        );
        assert_eq!(parse_results(""), Err(SEARCH_FAILED.to_string()));
    }

    #[test]
    fn format_hits_numbers_results() {
        let hits = vec![
            SearchHit {
                title: "One".into(),
                url: "https://a.com/1".into(),
                snippet: "first".into(),
            },
            SearchHit {
                title: "Two".into(),
                url: "https://b.com/2".into(),
                snippet: String::new(),
            },
        ];
        let out = format_hits(&hits);
        assert!(out.starts_with("1. "), "{out}");
        assert!(out.contains("\n\n2. "), "{out}");
        assert_eq!(format_hits(&[]), "No results.");
    }

    #[test]
    fn page_text_prefers_article_and_drops_chrome() {
        let text = page_text(ARTICLE, 10_000);
        let mut lines = text.lines();
        assert_eq!(lines.next(), Some("How Tide Pools Work | Coast Notes"));
        assert_eq!(lines.next(), Some(""));
        assert!(text.contains("How tide pools work"), "{text}");
        assert!(text.contains("Hermit crabs"), "{text}");
        assert!(
            text.contains("These pools become small worlds"),
            "{text}"
        );
        assert!(!text.contains("MUST-NOT-APPEAR"), "{text}");
        let anemones = text.lines().position(|l| l.contains("Anemones"));
        let crabs = text.lines().position(|l| l.contains("Hermit crabs"));
        assert!(anemones.is_some() && crabs.is_some() && anemones != crabs);
        assert!(!text.contains("\n\n\n"), "{text}");
    }

    #[test]
    fn page_text_is_cut_with_marker() {
        let text = page_text(ARTICLE, 120);
        assert!(text.ends_with(CUT_MARKER), "{text}");
        assert!(
            text.chars().count() <= 120 + CUT_MARKER.chars().count(),
            "{}",
            text.chars().count()
        );
    }

    #[test]
    fn normalize_drops_fragment_and_refuses_other_schemes() {
        assert_eq!(
            normalize_url("https://a.com/x#y"),
            Some("https://a.com/x".into())
        );
        assert_eq!(normalize_url("ftp://a.com"), None);
        assert_eq!(normalize_url("not a url"), None);
        assert_eq!(normalize_url("javascript:alert(1)"), None);
    }

    #[test]
    fn definitions_name_both_tools() {
        let v = definitions();
        let names: Vec<&str> = v
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["function"]["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["web_search", "read_web_page"]);
    }
}
