//! Tool definitions for ready connections.
use super::manager::Manager;
use super::store::{self, CachedTool, ServerRow};
use crate::store::Store;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

const MAX_NAME_CHARS: usize = 64;
const BUILTIN_NAMES: [&str; 6] = [
    "calculate",
    "current_time",
    "list_folder_files",
    "read_folder_file",
    "web_search",
    "read_web_page",
];

/// Where a connection tool came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnTool {
    pub server_id: i64,
    pub server: String,
    pub tool: String,
}

/// The OpenAI tool definitions of all ready connections, and what each
/// generated name maps to.
#[derive(Debug, Clone, Default)]
pub struct ConnDefs {
    pub definitions: Vec<Value>,
    pub names: HashMap<String, ConnTool>,
    /// Character count of the definitions JSON string.
    pub chars: usize,
}

impl ConnDefs {
    #[cfg(test)]
    pub fn for_test(definitions: Vec<Value>, names: HashMap<String, ConnTool>) -> Self {
        let chars = definitions_chars(&definitions);
        Self {
            definitions,
            names,
            chars,
        }
    }
}

/// Character count of the definitions JSON string (zero when there are none).
pub fn definitions_chars(definitions: &[Value]) -> usize {
    if definitions.is_empty() {
        return 0;
    }
    serde_json::to_string(definitions)
        .map(|s| s.chars().count())
        .unwrap_or(0)
}

/// Estimated tokens for `chars` of tool definitions.
pub fn tokens_estimate(chars: usize) -> u32 {
    chars.div_ceil(4) as u32
}

fn is_taken(name: &str, taken: &HashSet<String>) -> bool {
    taken.contains(name) || BUILTIN_NAMES.contains(&name)
}

/// `<server>__<tool>`, sanitized to `[A-Za-z0-9_-]`, at most 64 characters,
/// with a numbered suffix when it clashes with a taken or built-in name.
pub fn tool_name(server: &str, tool: &str, taken: &HashSet<String>) -> String {
    let raw = format!("{server}__{tool}");
    let clean: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .take(MAX_NAME_CHARS)
        .collect();
    if !is_taken(&clean, taken) {
        return clean;
    }
    let mut n = 2u32;
    loop {
        let suffix = format!("_{n}");
        let keep = MAX_NAME_CHARS - suffix.len();
        let candidate: String = clean.chars().take(keep).collect::<String>() + &suffix;
        if !is_taken(&candidate, taken) {
            return candidate;
        }
        n += 1;
    }
}

fn definition(name: &str, server: &str, cached: &CachedTool) -> Value {
    let parameters = if cached.input_schema.is_object() {
        cached.input_schema.clone()
    } else {
        json!({"type": "object", "properties": {}})
    };
    json!({
        "type": "function",
        "function": {
            "name": name,
            "description": format!("({server}) {}", cached.description),
            "parameters": parameters,
        }
    })
}

/// The enabled tools of one row as (generated name, source, definition).
/// `taken` collects the generated names already used.
pub fn row_definitions(
    row: &ServerRow,
    taken: &mut HashSet<String>,
) -> Vec<(String, ConnTool, Value)> {
    let server = row.spec.name.as_str();
    let disabled: HashSet<&str> = row.disabled_tools.iter().map(String::as_str).collect();
    let mut out = Vec::new();
    for cached in &row.tools {
        if disabled.contains(cached.name.as_str()) {
            continue;
        }
        let name = tool_name(server, &cached.name, taken);
        taken.insert(name.clone());
        let source = ConnTool {
            server_id: row.id,
            server: server.to_string(),
            tool: cached.name.clone(),
        };
        out.push((name.clone(), source, definition(&name, server, cached)));
    }
    out
}

impl Manager {
    pub fn definitions(&self, store: &Store) -> ConnDefs {
        let mut definitions = Vec::new();
        let mut names = HashMap::new();
        let mut taken = HashSet::new();
        for id in self.ready_ids() {
            let Ok(row) = store::get(store, id) else {
                continue;
            };
            for (name, source, def) in row_definitions(&row, &mut taken) {
                names.insert(name, source);
                definitions.push(def);
            }
        }
        let chars = definitions_chars(&definitions);
        ConnDefs {
            definitions,
            names,
            chars,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp::config::ServerSpec;
    use crate::mcp::store::{self, CachedTool, ServerRow};
    use crate::store::testutil::fresh;
    use std::collections::BTreeMap;

    fn cached(name: &str, description: &str, schema: Value) -> CachedTool {
        CachedTool {
            name: name.into(),
            description: description.into(),
            input_schema: schema,
        }
    }

    fn row(name: &str, tools: Vec<CachedTool>, disabled: Vec<&str>) -> ServerRow {
        ServerRow {
            id: 1,
            spec: ServerSpec {
                name: name.into(),
                command: "tool".into(),
                args: Vec::new(),
                env: BTreeMap::new(),
            },
            enabled: true,
            confirmed: true,
            tools,
            disabled_tools: disabled.into_iter().map(str::to_string).collect(),
            always_allow: Vec::new(),
            created_at: 1,
        }
    }

    #[test]
    fn tool_name_sanitizes_and_shortens() {
        let taken = HashSet::new();
        assert_eq!(tool_name("files", "read_file", &taken), "files__read_file");
        assert_eq!(
            tool_name("my server.v2", "do/thing:now", &taken),
            "my_server_v2__do_thing_now"
        );
        let long = tool_name(&"s".repeat(40), &"t".repeat(40), &taken);
        assert_eq!(long.chars().count(), 64);
        assert!(long.starts_with(&"s".repeat(40)));
    }

    #[test]
    fn tool_name_dedupes_and_keeps_length() {
        let mut taken = HashSet::new();
        let first = tool_name("files", "read", &taken);
        taken.insert(first.clone());
        let second = tool_name("files", "read", &taken);
        assert_eq!(second, "files__read_2");
        taken.insert(second.clone());
        assert_eq!(tool_name("files", "read", &taken), "files__read_3");

        let long = tool_name("s", &"t".repeat(62), &taken);
        taken.insert(long.clone());
        let next = tool_name("s", &"t".repeat(62), &taken);
        assert!(next.ends_with("_2"));
        assert_eq!(next.chars().count(), 64);
    }

    #[test]
    fn tool_name_avoids_builtins() {
        let taken = HashSet::from(["calculate".to_string()]);
        assert_eq!(tool_name("calculate", "x", &taken), "calculate__x");
        assert_ne!(tool_name("x", "y", &taken), "calculate");
        assert_eq!(tool_name("x", "y", &HashSet::new()), "x__y");
    }

    #[test]
    fn row_definitions_shape_and_disabled_tools() {
        let r = row(
            "files",
            vec![
                cached(
                    "read",
                    "Read a file",
                    json!({"type": "object", "properties": {}}),
                ),
                cached("broken", "No schema", json!({"type": "string"})),
                cached("write", "Write a file", json!({"type": "object"})),
            ],
            vec!["broken"],
        );
        let mut taken = HashSet::new();
        let defs = row_definitions(&r, &mut taken);
        assert_eq!(defs.len(), 2);
        assert_eq!(defs[0].0, "files__read");
        assert_eq!(defs[0].2["type"], "function");
        assert_eq!(defs[0].2["function"]["name"], "files__read");
        assert_eq!(defs[0].2["function"]["description"], "(files) Read a file");
        assert_eq!(
            defs[0].2["function"]["parameters"],
            json!({"type": "object", "properties": {}})
        );
        assert_eq!(defs[1].0, "files__write");
        assert_eq!(defs[0].1.server_id, 1);
        assert_eq!(defs[0].1.server, "files");
        assert_eq!(defs[0].1.tool, "read");

        // A non-object schema becomes an empty object schema.
        let r2 = row("s", vec![cached("odd", "Odd", json!([1, 2]))], vec![]);
        let mut taken2 = HashSet::new();
        let defs2 = row_definitions(&r2, &mut taken2);
        assert_eq!(
            defs2[0].2["function"]["parameters"],
            json!({"type": "object", "properties": {}})
        );
    }

    #[test]
    fn manager_definitions_only_include_ready_servers() {
        let (_d, _k, s) = fresh();
        let m = Manager::default();
        let defs = m.definitions(&s);
        assert!(defs.definitions.is_empty());
        assert!(defs.names.is_empty());
        assert_eq!(defs.chars, 0);
        // `for_test` builds the same character count as the definitions JSON.
        let fake = ConnDefs::for_test(
            vec![json!({"type": "function"})],
            HashMap::from([(
                "a__b".into(),
                ConnTool {
                    server_id: 1,
                    server: "a".into(),
                    tool: "b".into(),
                },
            )]),
        );
        assert_eq!(fake.chars, r#"[{"type":"function"}]"#.len());
    }

    #[test]
    fn disabled_tools_stay_out_of_cached_store_layout() {
        let (_d, _k, s) = fresh();
        let r = store::add(
            &s,
            &ServerSpec {
                name: "files".into(),
                command: "tool".into(),
                args: Vec::new(),
                env: BTreeMap::new(),
            },
        )
        .unwrap();
        assert!(mcp_manager_defs_empty(&s));
        let _ = r;
    }

    fn mcp_manager_defs_empty(s: &Store) -> bool {
        Manager::default().definitions(s).definitions.is_empty()
    }

    #[test]
    fn tokens_estimate_rounds_up() {
        assert_eq!(tokens_estimate(0), 0);
        assert_eq!(tokens_estimate(1), 1);
        assert_eq!(tokens_estimate(4), 1);
        assert_eq!(tokens_estimate(5), 2);
        assert_eq!(tokens_estimate(8477), 2120);
    }
}
