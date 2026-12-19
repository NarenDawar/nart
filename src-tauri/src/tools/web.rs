use crate::error::AppError;
use crate::net::{NetDoor, Purpose};
use dom_query::{Document, NodeRef};
use serde_json::{Value, json};
use url::Url;

pub const SEARCH_FAILED: &str =
    "Web search isn't working right now. DuckDuckGo didn't answer normally.";
pub const SEARX_NO_JSON: &str = "Your SearXNG server doesn't allow JSON results. Add json to search.formats in its settings.yml.";
pub const SEARX_UNREADABLE: &str = "Your SearXNG server sent an answer Nart could not read.";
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Provider {
    DuckDuckGo,
    SearXng(Url),
}

impl Provider {
    /// "DuckDuckGo", or the server's host and port (when not the default), e.g. "localhost:8888".
    pub fn name(&self) -> String {
        match self {
            Provider::DuckDuckGo => "DuckDuckGo".to_string(),
            Provider::SearXng(base) => {
                let host = base.host_str().unwrap_or("");
                match base.port() {
                    Some(port) => format!("{host}:{port}"),
                    None => host.to_string(),
                }
            }
        }
    }
}

fn clip_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let end = s.char_indices().nth(max).map_or(s.len(), |(i, _)| i);
    s[..end].to_string()
}

fn collapse_ws(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn resolve_href(href: &str) -> Option<String> {
    let href = href.trim();
    if href.contains("duckduckgo.com/l/") {
        let full = if href.starts_with("//") {
            format!("https:{href}")
        } else {
            href.to_string()
        };
        let url = Url::parse(&full).ok()?;
        let target = url
            .query_pairs()
            .find(|(key, _)| key == "uddg")
            .map(|(_, value)| value.into_owned())?;
        return normalize_url(&target);
    }
    if let Some(rest) = href.strip_prefix("//") {
        return normalize_url(&format!("https://{rest}"));
    }
    normalize_url(href)
}

pub fn parse_results(html: &str) -> Result<Vec<SearchHit>, String> {
    let doc = Document::from(html);
    let mut hits = Vec::new();
    for result in doc.select("div.result").iter() {
        if hits.len() >= MAX_HITS {
            break;
        }
        if result.has_class("result--ad") || result.has_class("result--no-result") {
            continue;
        }
        let link = result.select("a.result__a");
        let Some(href) = link.attr("href") else {
            continue;
        };
        let Some(url) = resolve_href(&href) else {
            continue;
        };
        let title = link.text().trim().to_string();
        let snippet = collapse_ws(&result.select(".result__snippet").text());
        let snippet = clip_chars(&snippet, SNIPPET_CHARS);
        hits.push(SearchHit {
            title,
            url,
            snippet,
        });
    }
    if hits.is_empty() {
        if doc.select(".no-results").exists() {
            return Ok(hits);
        }
        return Err(SEARCH_FAILED.to_string());
    }
    Ok(hits)
}

pub fn format_hits(hits: &[SearchHit]) -> String {
    if hits.is_empty() {
        return "No results.".to_string();
    }
    hits.iter()
        .enumerate()
        .map(|(i, hit)| {
            let mut out = format!("{}. {}\n   {}", i + 1, hit.title, hit.url);
            if !hit.snippet.is_empty() {
                out.push_str("\n   ");
                out.push_str(&hit.snippet);
            }
            out
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

const BLOCK_TAGS: &[&str] = &[
    "p",
    "div",
    "li",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "br",
    "tr",
    "section",
    "pre",
    "blockquote",
    "ul",
    "ol",
    "table",
    "article",
    "main",
];

fn walk_text(node: NodeRef<'_>, raw: &mut Vec<String>, current: &mut String) {
    if node.is_text() {
        current.push_str(&node.text());
        return;
    }
    let is_block = node
        .node_name()
        .is_some_and(|name| BLOCK_TAGS.contains(&name.to_string().as_str()));
    for child in node.children() {
        walk_text(child, raw, current);
    }
    if is_block {
        raw.push(std::mem::take(current));
    }
}

fn tidy_lines(lines: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for line in lines {
        let clean = collapse_ws(&line);
        if clean.is_empty() {
            if out.last().is_some_and(|last| !last.is_empty()) {
                out.push(String::new());
            }
        } else {
            out.push(clean);
        }
    }
    while out.last().is_some_and(|last| last.is_empty()) {
        out.pop();
    }
    out
}

fn cut_text(text: String, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text;
    }
    let end = text
        .char_indices()
        .nth(max_chars)
        .map_or(text.len(), |(i, _)| i);
    let mut out = text;
    out.truncate(end);
    out.push_str(CUT_MARKER);
    out
}

pub fn page_text(html: &str, max_chars: usize) -> String {
    let doc = Document::from(html);
    let title = doc
        .select("title")
        .nodes()
        .first()
        .map(|node| node.text().trim().to_string())
        .unwrap_or_default();
    doc.select("script, style, noscript, svg, nav, header, footer, aside, form, iframe, template")
        .remove();
    let root = doc
        .select("article")
        .nodes()
        .first()
        .copied()
        .or_else(|| doc.select("main").nodes().first().copied())
        .or_else(|| doc.body())
        .unwrap_or_else(|| doc.root());
    let mut raw = Vec::new();
    let mut current = String::new();
    walk_text(root, &mut raw, &mut current);
    if !current.is_empty() {
        raw.push(current);
    }
    let body = tidy_lines(raw);
    let mut lines: Vec<String> = Vec::new();
    if !title.is_empty() {
        lines.push(title);
        lines.push(String::new());
    }
    lines.extend(body);
    cut_text(lines.join("\n"), max_chars)
}

pub fn plain_text(text: &str, max_chars: usize) -> String {
    let lines = tidy_lines(text.lines().map(str::to_string));
    cut_text(lines.join("\n"), max_chars)
}

pub fn normalize_url(s: &str) -> Option<String> {
    let mut url = Url::parse(s.trim()).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    url.set_fragment(None);
    Some(url.to_string())
}

pub fn definitions() -> Value {
    json!([
        {
            "type": "function",
            "function": {
                "name": "web_search",
                "description": "Search the web. Use short keyword queries.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "query": {"type": "string"}
                    },
                    "required": ["query"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "read_web_page",
                "description": "Read a web page from the search results or the person's message.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "url": {"type": "string"}
                    },
                    "required": ["url"]
                }
            }
        }
    ])
}

pub fn parse_searxng(json: &str) -> Result<Vec<SearchHit>, String> {
    let value: Value = serde_json::from_str(json).map_err(|_| SEARX_UNREADABLE.to_string())?;
    let items = value
        .get("results")
        .and_then(Value::as_array)
        .ok_or_else(|| SEARX_UNREADABLE.to_string())?;
    let mut hits = Vec::new();
    for item in items {
        if hits.len() >= MAX_HITS {
            break;
        }
        let Some(url) = item
            .get("url")
            .and_then(Value::as_str)
            .and_then(normalize_url)
        else {
            continue;
        };
        let title = item
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();
        let snippet = item.get("content").and_then(Value::as_str).unwrap_or("");
        let snippet = clip_chars(&collapse_ws(snippet), SNIPPET_CHARS);
        hits.push(SearchHit {
            title,
            url,
            snippet,
        });
    }
    Ok(hits)
}

pub async fn search(
    door: &NetDoor,
    provider: &Provider,
    query: &str,
) -> Result<Vec<SearchHit>, String> {
    let query = query.trim();
    if query.is_empty() {
        return Err("Give something to search for.".to_string());
    }
    let query = clip_chars(query, QUERY_CHARS);
    match provider {
        Provider::DuckDuckGo => {
            let mut url = Url::parse("https://html.duckduckgo.com/html/")
                .map_err(|_| SEARCH_FAILED.to_string())?;
            url.query_pairs_mut().append_pair("q", &query);
            match door
                .get_limited(&url, Purpose::WebSearch, SEARCH_MAX_BYTES)
                .await
            {
                Ok((200, body)) => {
                    let html = String::from_utf8_lossy(&body);
                    parse_results(&html)
                }
                Ok(_) => Err(SEARCH_FAILED.to_string()),
                Err(AppError::Network(m)) => Err(m),
                Err(_) => Err(SEARCH_FAILED.to_string()),
            }
        }
        Provider::SearXng(base) => {
            let unreachable = || format!("Could not reach your SearXNG server at {base}.");
            let mut url = base.join("search").map_err(|_| unreachable())?;
            url.query_pairs_mut()
                .append_pair("q", &query)
                .append_pair("format", "json");
            match door
                .get_limited(&url, Purpose::WebSearch, SEARCH_MAX_BYTES)
                .await
            {
                Ok((200, body)) => parse_searxng(&String::from_utf8_lossy(&body)),
                Ok((403, _)) => Err(SEARX_NO_JSON.to_string()),
                Ok((status, _)) => {
                    Err(format!("Your SearXNG server answered with error {status}."))
                }
                Err(_) => Err(unreachable()),
            }
        }
    }
}

pub async fn read_page(door: &NetDoor, url: &str, max_chars: usize) -> Result<String, String> {
    let normalized = normalize_url(url).ok_or_else(|| "That is not a web address.".to_string())?;
    let parsed = Url::parse(&normalized).map_err(|_| "That is not a web address.".to_string())?;
    let page = match door
        .get_public_limited(&parsed, Purpose::WebPage, PAGE_MAX_BYTES)
        .await
    {
        Ok(page) => page,
        Err(AppError::Network(m)) => return Err(m),
        Err(_) => return Err("The page could not be read.".to_string()),
    };
    if !(200..=299).contains(&page.status) {
        return Err(format!("The page answered with error {}.", page.status));
    }
    let is_plain = match page.content_type.as_deref() {
        None => false,
        Some(raw) => match raw
            .split(';')
            .next()
            .unwrap_or("")
            .trim()
            .to_lowercase()
            .as_str()
        {
            "text/html" | "application/xhtml+xml" => false,
            "text/plain" => true,
            _ => return Err(NOT_A_PAGE.to_string()),
        },
    };
    let body = String::from_utf8_lossy(&page.body).into_owned();
    tokio::task::spawn_blocking(move || {
        if is_plain {
            plain_text(&body, max_chars)
        } else {
            page_text(&body, max_chars)
        }
    })
    .await
    .map_err(|_| "The page could not be read.".to_string())
}

pub struct WebContext {
    pub door: std::sync::Arc<NetDoor>,
    pub allowed: std::sync::Mutex<std::collections::HashSet<String>>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use httpmock::prelude::*;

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
        assert!(text.contains("These pools become small worlds"), "{text}");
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
    fn searxng_json_is_parsed() {
        let long = "word ".repeat(60);
        let json = format!(
            r#"{{
              "results": [
                {{"url": "javascript:x", "title": "bad", "content": "nope"}},
                {{"url": "https://a.example/1", "title": "  One  ", "content": "  a   b  "}},
                {{"url": "https://a.example/2", "title": "Two", "content": "{long}"}},
                {{"url": "https://a.example/3"}},
                {{"url": "https://a.example/4", "title": "Four", "content": "four"}},
                {{"url": "https://a.example/5", "title": "Five", "content": "five"}}
              ]
            }}"#
        );
        let hits = parse_searxng(&json).unwrap();
        assert_eq!(hits.len(), MAX_HITS);
        assert!(hits.iter().all(|h| !h.url.contains("javascript")));
        assert_eq!(hits[0].title, "One");
        assert_eq!(hits[0].snippet, "a b");
        assert_eq!(hits[1].title, "Two");
        assert_eq!(hits[1].snippet.chars().count(), SNIPPET_CHARS);
        assert_eq!(hits[2].title, "");
        assert_eq!(hits[2].snippet, "");
        assert_eq!(hits[4].title, "Five");
    }

    #[test]
    fn searxng_empty_results_are_ok() {
        assert_eq!(parse_searxng(r#"{"results": []}"#), Ok(vec![]));
    }

    #[test]
    fn searxng_garbage_is_unreadable() {
        assert_eq!(parse_searxng("<html>"), Err(SEARX_UNREADABLE.to_string()));
        assert_eq!(parse_searxng("{}"), Err(SEARX_UNREADABLE.to_string()));
    }

    #[test]
    fn provider_names() {
        assert_eq!(Provider::DuckDuckGo.name(), "DuckDuckGo");
        assert_eq!(
            Provider::SearXng(Url::parse("http://localhost:8888/").unwrap()).name(),
            "localhost:8888"
        );
        assert_eq!(
            Provider::SearXng(Url::parse("https://s.example/searx/").unwrap()).name(),
            "s.example"
        );
    }

    #[tokio::test]
    async fn searxng_search_uses_json_and_maps_403() {
        let (_d, _s, door) = crate::net::tests::door();
        let server = MockServer::start_async().await;
        server
            .mock_async(|when, then| {
                when.method(GET)
                    .path("/search")
                    .query_param("q", "tide pools")
                    .query_param("format", "json");
                then.status(200)
                    .header("content-type", "application/json")
                    .json_body(serde_json::json!({
                        "results": [
                            {"url": "https://a.example/tide", "title": "Tides", "content": "about pools"}
                        ]
                    }));
            })
            .await;
        let base = Url::parse(&server.url("/")).unwrap();
        let hits = search(&door, &Provider::SearXng(base), "  tide pools  ")
            .await
            .unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].url, "https://a.example/tide");
        assert_eq!(hits[0].title, "Tides");

        let forbidden = MockServer::start_async().await;
        forbidden
            .mock_async(|when, then| {
                when.method(GET).path("/search");
                then.status(403);
            })
            .await;
        let base = Url::parse(&forbidden.url("/")).unwrap();
        let err = search(&door, &Provider::SearXng(base), "tide pools")
            .await
            .unwrap_err();
        assert_eq!(err, SEARX_NO_JSON);

        let base = Url::parse("http://127.0.0.1:9/").unwrap();
        let err = search(&door, &Provider::SearXng(base), "tide pools")
            .await
            .unwrap_err();
        assert!(
            err.starts_with("Could not reach your SearXNG server at"),
            "{err}"
        );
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
