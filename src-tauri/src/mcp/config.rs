//! Parsing pasted MCP configs and validating connection names.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ServerSpec {
    pub name: String,
    pub command: String,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
}

const NOT_JSON: &str = "That isn't valid JSON.";
const NO_SERVERS: &str = "No connections found. Paste a config with \"mcpServers\".";
const LOCAL_ONLY: &str = "Nart can only run local connections for now.";

fn setting_error(name: &str) -> String {
    format!("\"{name}\" has a setting Nart can't read.")
}

fn no_command(name: &str) -> String {
    format!("\"{name}\" has no command.")
}

/// Parses a Claude Desktop style config or a bare map of named servers.
pub fn parse_pasted(text: &str) -> Result<Vec<ServerSpec>, String> {
    let value: Value = serde_json::from_str(text).map_err(|_| NOT_JSON.to_string())?;
    let Value::Object(root) = value else {
        return Err(NO_SERVERS.to_string());
    };
    let servers = match root.get("mcpServers") {
        Some(Value::Object(map)) => map,
        Some(_) => return Err(NO_SERVERS.to_string()),
        None => &root,
    };
    if servers.is_empty() {
        return Err(NO_SERVERS.to_string());
    }
    let mut out = Vec::with_capacity(servers.len());
    for (raw_name, entry) in servers {
        let name = validate_name(raw_name)?;
        let Value::Object(entry) = entry else {
            return Err(no_command(&name));
        };
        if entry.contains_key("url") || is_remote_type(entry.get("type")) {
            return Err(LOCAL_ONLY.to_string());
        }
        let command = match entry.get("command") {
            Some(Value::String(s)) if !s.trim().is_empty() => s.trim().to_string(),
            _ => return Err(no_command(&name)),
        };
        let args = match entry.get("args") {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::Array(items)) => {
                let mut args = Vec::with_capacity(items.len());
                for item in items {
                    match item {
                        Value::String(s) => args.push(s.clone()),
                        _ => return Err(setting_error(&name)),
                    }
                }
                args
            }
            Some(_) => return Err(setting_error(&name)),
        };
        let env = match entry.get("env") {
            None | Some(Value::Null) => BTreeMap::new(),
            Some(Value::Object(map)) => {
                let mut env = BTreeMap::new();
                for (key, value) in map {
                    match value {
                        Value::String(s) => {
                            env.insert(key.clone(), s.clone());
                        }
                        _ => return Err(setting_error(&name)),
                    }
                }
                env
            }
            Some(_) => return Err(setting_error(&name)),
        };
        out.push(ServerSpec {
            name,
            command,
            args,
            env,
        });
    }
    Ok(out)
}

fn is_remote_type(t: Option<&Value>) -> bool {
    let Some(s) = t.and_then(Value::as_str) else {
        return false;
    };
    matches!(
        s.trim().to_ascii_lowercase().as_str(),
        "http" | "sse" | "streamable-http"
    )
}

/// Trims a connection name and checks it is 1 to 40 characters.
pub fn validate_name(name: &str) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 40 {
        return Err("A name needs 1 to 40 characters.".to_string());
    }
    Ok(name.to_string())
}

fn quote_if_needed(s: &str) -> String {
    if s.chars()
        .any(|c| c.is_whitespace() || c == '"' || c == '\'')
    {
        format!("\"{}\"", s.replace('"', "\\\""))
    } else {
        s.to_string()
    }
}

/// The command and arguments as shown before the first start. Env is not shown.
pub fn command_line(spec: &ServerSpec) -> String {
    let mut parts = Vec::with_capacity(spec.args.len() + 1);
    parts.push(quote_if_needed(&spec.command));
    parts.extend(spec.args.iter().map(|a| quote_if_needed(a)));
    parts.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn spec(name: &str, command: &str) -> ServerSpec {
        ServerSpec {
            name: name.into(),
            command: command.into(),
            args: Vec::new(),
            env: BTreeMap::new(),
        }
    }

    #[test]
    fn parses_wrapped_and_bare_configs_in_key_order() {
        let wrapped = json!({
            "mcpServers": {
                "alpha": {"command": "npx", "args": ["-y", "pkg"], "env": {"TOKEN": "x"}},
                "beta": {"command": "python"}
            }
        });
        let got = parse_pasted(&wrapped.to_string()).unwrap();
        assert_eq!(
            got,
            vec![
                ServerSpec {
                    name: "alpha".into(),
                    command: "npx".into(),
                    args: vec!["-y".into(), "pkg".into()],
                    env: BTreeMap::from([("TOKEN".into(), "x".into())]),
                },
                spec("beta", "python"),
            ]
        );
        let bare = json!({"one": {"command": "tool"}, "two": {"command": "other"}});
        let got = parse_pasted(&bare.to_string()).unwrap();
        assert_eq!(
            got.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(),
            vec!["one", "two"]
        );
    }

    #[test]
    fn trims_names_and_rejects_bad_names() {
        let text = r#"{"mcpServers":{"  mine  ":{"command":" npx "}}}"#;
        let got = parse_pasted(text).unwrap();
        assert_eq!(got[0].name, "mine");
        assert_eq!(got[0].command, "npx");
        assert_eq!(validate_name("  abc ").unwrap(), "abc");
        assert_eq!(
            validate_name("   ").unwrap_err(),
            "A name needs 1 to 40 characters."
        );
        assert_eq!(
            validate_name(&"x".repeat(41)).unwrap_err(),
            "A name needs 1 to 40 characters."
        );
        assert!(validate_name(&"é".repeat(40)).is_ok());
    }

    #[test]
    fn reports_exact_errors() {
        assert_eq!(parse_pasted("not json").unwrap_err(), NOT_JSON);
        assert_eq!(parse_pasted("[]").unwrap_err(), NO_SERVERS);
        assert_eq!(parse_pasted("{}").unwrap_err(), NO_SERVERS);
        assert_eq!(
            parse_pasted(r#"{"mcpServers":{}}"#).unwrap_err(),
            NO_SERVERS
        );
        assert_eq!(
            parse_pasted(r#"{"remote":{"url":"https://x.test"}}"#).unwrap_err(),
            LOCAL_ONLY
        );
        for kind in ["http", "sse", "streamable-http"] {
            let text = format!(r#"{{"remote":{{"type":"{kind}","command":"x"}}}}"#);
            assert_eq!(parse_pasted(&text).unwrap_err(), LOCAL_ONLY);
        }
        assert_eq!(
            parse_pasted(r#"{"x":{"args":[]}}"#).unwrap_err(),
            "\"x\" has no command."
        );
        assert_eq!(
            parse_pasted(r#"{"x":{"command":"  "}}"#).unwrap_err(),
            "\"x\" has no command."
        );
        assert_eq!(
            parse_pasted(r#"{"x":{"command":"c","args":[1]}}"#).unwrap_err(),
            "\"x\" has a setting Nart can't read."
        );
        assert_eq!(
            parse_pasted(r#"{"x":{"command":"c","env":{"A":2}}}"#).unwrap_err(),
            "\"x\" has a setting Nart can't read."
        );
        assert_eq!(
            parse_pasted(r#"{"x":{"command":"c","args":"nope"}}"#).unwrap_err(),
            "\"x\" has a setting Nart can't read."
        );
    }

    #[test]
    fn command_line_quotes_spaces_and_quotes_but_hides_env() {
        let s = ServerSpec {
            name: "x".into(),
            command: "C:\\Program Files\\tool.exe".into(),
            args: vec![
                "plain".into(),
                "two words".into(),
                r#"say "hi""#.into(),
                "it's".into(),
            ],
            env: BTreeMap::from([("SECRET".into(), "hidden".into())]),
        };
        assert_eq!(
            command_line(&s),
            r#""C:\Program Files\tool.exe" plain "two words" "say \"hi\"" "it's""#
        );
        assert!(!command_line(&s).contains("hidden"));
    }
}
