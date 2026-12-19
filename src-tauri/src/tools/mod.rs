pub mod calc;
pub mod clock;
pub mod folder;
pub mod web;

use crate::store::Store;
use crate::store::projects::ProjectId;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const MAX_OUTPUT_CHARS: usize = 12_000;
const LABEL_MAX_CHARS: usize = 80;

pub use crate::engine::ToolCall;

/// What running one call gave. Saved with the reply and shown in the UI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ToolUse {
    pub name: String,
    /// Plain one-line description for the UI, e.g. "Calculated 2 + 2".
    pub label: String,
    /// The text sent back to the model (and shown when the line is opened).
    pub output: String,
    pub ok: bool,
}

/// Where the tools run: the page's project, if it has an indexed folder.
pub struct ToolContext<'a> {
    pub store: &'a Store,
    pub folder_project: Option<ProjectId>,
    pub context_size: u32,
    pub web: Option<&'a web::WebContext>,
}

pub fn definitions(with_folder: bool) -> Value {
    let mut tools = vec![
        json!({
            "type": "function",
            "function": {
                "name": "calculate",
                "description": "Work out an arithmetic expression exactly. Use it for any sum you would otherwise do in your head.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "expression": {
                            "type": "string",
                            "description": "For example (12.5 * 4) / 3 or sqrt(2)"
                        }
                    },
                    "required": ["expression"]
                }
            }
        }),
        json!({
            "type": "function",
            "function": {
                "name": "current_time",
                "description": "Today's date, weekday and the local time on this computer.",
                "parameters": {"type": "object", "properties": {}}
            }
        }),
    ];
    if with_folder {
        tools.push(json!({
            "type": "function",
            "function": {
                "name": "list_folder_files",
                "description": "List the files in this project's folder.",
                "parameters": {"type": "object", "properties": {}}
            }
        }));
        tools.push(json!({
            "type": "function",
            "function": {
                "name": "read_folder_file",
                "description": "Read one file from this project's folder. Use a path exactly as list_folder_files gives it.",
                "parameters": {
                    "type": "object",
                    "properties": {"path": {"type": "string"}},
                    "required": ["path"]
                }
            }
        }));
    }
    Value::Array(tools)
}

fn clip(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let end = s.char_indices().nth(max).map_or(s.len(), |(i, _)| i);
    s[..end].to_string()
}

fn cut_label(s: &str) -> String {
    if s.chars().count() <= LABEL_MAX_CHARS {
        s.to_string()
    } else {
        format!("{}…", clip(s, LABEL_MAX_CHARS))
    }
}

fn tool_use(name: &str, label: String, output: String, ok: bool) -> ToolUse {
    ToolUse {
        name: name.to_string(),
        label,
        output: clip(&output, MAX_OUTPUT_CHARS),
        ok,
    }
}

fn no_such_tool(call: &ToolCall) -> ToolUse {
    tool_use(
        &call.name,
        format!("Tried to use {}", call.name),
        format!("There is no tool called {}.", call.name),
        false,
    )
}

fn web_label_url(raw: &str) -> String {
    let Some(normalized) = web::normalize_url(raw) else {
        return raw.to_string();
    };
    let Ok(url) = url::Url::parse(&normalized) else {
        return raw.to_string();
    };
    let host = url.host_str().unwrap_or("");
    let port = url.port().map(|p| format!(":{p}")).unwrap_or_default();
    let path = url.path();
    if path == "/" {
        format!("{host}{port}")
    } else {
        format!("{host}{port}{path}")
    }
}

pub async fn run(ctx: &ToolContext<'_>, call: &ToolCall) -> ToolUse {
    let args: Value = if call.arguments.trim().is_empty() {
        json!({})
    } else {
        match serde_json::from_str(&call.arguments) {
            Ok(v) => v,
            Err(_) => {
                return tool_use(
                    &call.name,
                    format!("Tried to use {}", call.name),
                    "The arguments were not valid JSON.".into(),
                    false,
                );
            }
        }
    };

    match call.name.as_str() {
        "calculate" => {
            let Some(expression) = args.get("expression").and_then(Value::as_str) else {
                return tool_use(
                    &call.name,
                    format!("Tried to use {}", call.name),
                    "Give an expression to work out.".into(),
                    false,
                );
            };
            let label = format!("Calculated {}", cut_label(expression));
            match calc::eval(expression) {
                Ok(output) => tool_use(&call.name, label, output, true),
                Err(e) => tool_use(&call.name, label, e, false),
            }
        }
        "current_time" => tool_use(
            &call.name,
            "Checked the date and time".into(),
            clock::now_text(),
            true,
        ),
        "list_folder_files" => match ctx.folder_project {
            None => no_such_tool(call),
            Some(project) => {
                let output = folder::list(ctx.store, project);
                tool_use(&call.name, "Listed the folder's files".into(), output, true)
            }
        },
        "read_folder_file" => match ctx.folder_project {
            None => no_such_tool(call),
            Some(project) => {
                let Some(path) = args.get("path").and_then(Value::as_str) else {
                    return tool_use(
                        &call.name,
                        format!("Tried to use {}", call.name),
                        "Give the file's path.".into(),
                        false,
                    );
                };
                let label = format!("Read {}", cut_label(path));
                let prepared = match folder::prepare(ctx.store, project, path) {
                    Ok(p) => p,
                    Err(e) => return tool_use(&call.name, label, e, false),
                };
                let max_chars = crate::chat::service::excerpt_budget_chars(ctx.context_size);
                let result =
                    tokio::task::spawn_blocking(move || folder::read_prepared(prepared, max_chars))
                        .await;
                match result {
                    Ok(Ok(output)) => tool_use(&call.name, label, output, true),
                    Ok(Err(e)) => tool_use(&call.name, label, e, false),
                    Err(_) => tool_use(
                        &call.name,
                        label,
                        "The file could not be read.".into(),
                        false,
                    ),
                }
            }
        },
        "web_search" => {
            let Some(web) = ctx.web else {
                return no_such_tool(call);
            };
            let query = args
                .get("query")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("");
            if query.is_empty() {
                return tool_use(
                    &call.name,
                    format!("Tried to use {}", call.name),
                    "Give something to search for.".into(),
                    false,
                );
            }
            let label = format!("Searched the web for \"{}\"", cut_label(query));
            let provider = match crate::commands::settings::searxng_url(ctx.store) {
                Some(url) => web::Provider::SearXng(url),
                None => web::Provider::DuckDuckGo,
            };
            match web::search(&web.door, &provider, query).await {
                Ok(hits) => {
                    let mut allowed = web
                        .allowed
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    for hit in &hits {
                        allowed.insert(hit.url.clone());
                    }
                    tool_use(&call.name, label, web::format_hits(&hits), true)
                }
                Err(m) => tool_use(&call.name, label, m, false),
            }
        }
        "read_web_page" => {
            let Some(web) = ctx.web else {
                return no_such_tool(call);
            };
            let Some(url) = args.get("url").and_then(Value::as_str) else {
                return tool_use(
                    &call.name,
                    format!("Tried to use {}", call.name),
                    "Give the page's address.".into(),
                    false,
                );
            };
            let shown = web_label_url(url);
            let label = format!("Read {}", cut_label(&shown));
            let Some(normalized) = web::normalize_url(url) else {
                return tool_use(&call.name, label, web::NOT_LISTED.into(), false);
            };
            let listed = web
                .allowed
                .lock()
                .map(|set| set.contains(&normalized))
                .unwrap_or(false);
            if !listed {
                return tool_use(&call.name, label, web::NOT_LISTED.into(), false);
            }
            let max_chars = crate::chat::service::excerpt_budget_chars(ctx.context_size);
            match web::read_page(&web.door, url, max_chars).await {
                Ok(output) => tool_use(&call.name, label, output, true),
                Err(m) => tool_use(&call.name, label, m, false),
            }
        }
        _ => no_such_tool(call),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::testutil::fresh;

    fn names(value: &Value) -> Vec<String> {
        value
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["function"]["name"].as_str().unwrap().to_string())
            .collect()
    }

    #[test]
    fn definitions_are_two_or_four_tools() {
        assert_eq!(names(&definitions(false)), ["calculate", "current_time"]);
        assert_eq!(
            names(&definitions(true)),
            [
                "calculate",
                "current_time",
                "list_folder_files",
                "read_folder_file"
            ]
        );
    }

    #[tokio::test]
    async fn runs_calculate() {
        let (_d, _k, store) = fresh();
        let ctx = ToolContext {
            store: &store,
            folder_project: None,
            context_size: 4096,
            web: None,
        };
        let call = ToolCall {
            id: "1".into(),
            name: "calculate".into(),
            arguments: r#"{"expression":"6*7"}"#.into(),
        };
        let used = run(&ctx, &call).await;
        assert_eq!(used.name, "calculate");
        assert!(used.ok);
        assert_eq!(used.output, "42");
        assert_eq!(used.label, "Calculated 6*7");
    }

    #[tokio::test]
    async fn bad_json_is_reported_plainly() {
        let (_d, _k, store) = fresh();
        let ctx = ToolContext {
            store: &store,
            folder_project: None,
            context_size: 4096,
            web: None,
        };
        let call = ToolCall {
            id: "1".into(),
            name: "calculate".into(),
            arguments: "{".into(),
        };
        let used = run(&ctx, &call).await;
        assert!(!used.ok);
        assert_eq!(used.output, "The arguments were not valid JSON.");
        assert_eq!(used.label, "Tried to use calculate");
    }

    #[tokio::test]
    async fn folder_tools_are_unknown_without_a_folder_project() {
        let (_d, _k, store) = fresh();
        let ctx = ToolContext {
            store: &store,
            folder_project: None,
            context_size: 4096,
            web: None,
        };
        let call = ToolCall {
            id: "1".into(),
            name: "read_folder_file".into(),
            arguments: r#"{"path":"a.txt"}"#.into(),
        };
        let used = run(&ctx, &call).await;
        assert!(!used.ok);
        assert_eq!(used.output, "There is no tool called read_folder_file.");
        assert_eq!(used.label, "Tried to use read_folder_file");
    }

    #[tokio::test]
    async fn web_tools_are_unknown_without_web_context() {
        let (_d, _k, store) = fresh();
        let ctx = ToolContext {
            store: &store,
            folder_project: None,
            context_size: 4096,
            web: None,
        };
        for name in ["web_search", "read_web_page"] {
            let call = ToolCall {
                id: "1".into(),
                name: name.into(),
                arguments: "{}".into(),
            };
            let used = run(&ctx, &call).await;
            assert!(!used.ok);
            assert_eq!(used.output, format!("There is no tool called {name}."));
        }
    }

    #[tokio::test]
    async fn unlisted_url_is_refused() {
        let (_d, store, door) = crate::net::tests::door();
        let web_ctx = web::WebContext {
            door: std::sync::Arc::new(door),
            allowed: std::sync::Mutex::new(std::collections::HashSet::new()),
        };
        let ctx = ToolContext {
            store: &store,
            folder_project: None,
            context_size: 4096,
            web: Some(&web_ctx),
        };
        let call = ToolCall {
            id: "1".into(),
            name: "read_web_page".into(),
            arguments: r#"{"url":"https://example.com/x"}"#.into(),
        };
        let used = run(&ctx, &call).await;
        assert!(!used.ok);
        assert_eq!(used.output, web::NOT_LISTED);
        assert_eq!(used.label, "Read example.com/x");
        assert!(
            crate::store::network_log::list(&store, 10)
                .unwrap()
                .is_empty()
        );
    }
}
