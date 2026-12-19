//! Stored connection settings and cached tool lists.
use super::config::{self, ServerSpec};
use crate::error::{AppError, Result};
use crate::store::{Store, now_ms};
use rusqlite::{OptionalExtension, Row, params};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CachedTool {
    pub name: String,
    pub description: String,
    /// JSON schema object.
    #[specta(type = String)]
    pub input_schema: serde_json::Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ServerRow {
    pub id: i64,
    pub spec: ServerSpec,
    pub enabled: bool,
    pub confirmed: bool,
    pub tools: Vec<CachedTool>,
    pub disabled_tools: Vec<String>,
    pub always_allow: Vec<String>,
    pub created_at: i64,
}

const SELECT: &str = "SELECT id, name, command, args, env, enabled, confirmed, tools_cache, \
                      disabled_tools, always_allow, created_at FROM mcp_servers";

fn parse_or_empty<T: DeserializeOwned + Default>(text: &str) -> T {
    serde_json::from_str(text).unwrap_or_default()
}

fn from_row(r: &Row) -> rusqlite::Result<ServerRow> {
    let args: String = r.get(3)?;
    let env: String = r.get(4)?;
    let tools: String = r.get(7)?;
    let disabled: String = r.get(8)?;
    let always: String = r.get(9)?;
    Ok(ServerRow {
        id: r.get(0)?,
        spec: ServerSpec {
            name: r.get(1)?,
            command: r.get(2)?,
            args: parse_or_empty::<Vec<String>>(&args),
            env: parse_or_empty::<BTreeMap<String, String>>(&env),
        },
        enabled: r.get::<_, i64>(5)? != 0,
        confirmed: r.get::<_, i64>(6)? != 0,
        tools: parse_or_empty::<Vec<CachedTool>>(&tools),
        disabled_tools: parse_or_empty::<Vec<String>>(&disabled),
        always_allow: parse_or_empty::<Vec<String>>(&always),
        created_at: r.get(10)?,
    })
}

fn checked_name(name: &str) -> Result<String> {
    config::validate_name(name).map_err(AppError::Invalid)
}

fn duplicate_message(name: &str) -> AppError {
    AppError::Invalid(format!("A connection called {name} already exists."))
}

fn get_in(conn: &rusqlite::Connection, id: i64) -> Result<ServerRow> {
    conn.query_row(&format!("{SELECT} WHERE id = ?1"), params![id], from_row)
        .optional()?
        .ok_or(AppError::NotFound)
}

/// Updates one column of a connection and returns the updated row.
fn update_one(store: &Store, id: i64, sql: &str, value: impl rusqlite::ToSql) -> Result<ServerRow> {
    let n = store.conn().execute(sql, params![value, id])?;
    if n == 0 {
        return Err(AppError::NotFound);
    }
    get(store, id)
}

pub fn list(store: &Store) -> Result<Vec<ServerRow>> {
    let conn = store.conn();
    let mut stmt = conn.prepare(&format!("{SELECT} ORDER BY created_at, id"))?;
    let rows = stmt.query_map([], from_row)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn get(store: &Store, id: i64) -> Result<ServerRow> {
    get_in(&store.conn(), id)
}

pub fn add(store: &Store, spec: &ServerSpec) -> Result<ServerRow> {
    let name = checked_name(&spec.name)?;
    let id = {
        let conn = store.conn();
        let taken: Option<i64> = conn
            .query_row(
                "SELECT id FROM mcp_servers WHERE name = ?1 COLLATE NOCASE",
                params![name],
                |r| r.get(0),
            )
            .optional()?;
        if taken.is_some() {
            return Err(duplicate_message(&name));
        }
        let args = serde_json::to_string(&spec.args)?;
        let env = serde_json::to_string(&spec.env)?;
        conn.execute(
            "INSERT INTO mcp_servers (name, command, args, env, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![name, spec.command, args, env, now_ms()],
        )?;
        conn.last_insert_rowid()
    };
    get(store, id)
}

/// Adds every spec or none, in one transaction.
pub fn add_many(store: &Store, specs: &[ServerSpec]) -> Result<Vec<ServerRow>> {
    if specs.is_empty() {
        return Ok(Vec::new());
    }
    let mut names = Vec::with_capacity(specs.len());
    for spec in specs {
        names.push(checked_name(&spec.name)?);
    }
    let mut guard = store.conn();
    let tx = guard.transaction()?;
    let mut ids = Vec::with_capacity(specs.len());
    let created_at = now_ms();
    for (spec, name) in specs.iter().zip(names) {
        let taken: Option<i64> = tx
            .query_row(
                "SELECT id FROM mcp_servers WHERE name = ?1 COLLATE NOCASE",
                params![name],
                |r| r.get(0),
            )
            .optional()?;
        if taken.is_some() {
            return Err(duplicate_message(&name));
        }
        let args = serde_json::to_string(&spec.args)?;
        let env = serde_json::to_string(&spec.env)?;
        tx.execute(
            "INSERT INTO mcp_servers (name, command, args, env, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![name, spec.command, args, env, created_at],
        )?;
        ids.push(tx.last_insert_rowid());
    }
    tx.commit()?;
    let mut rows = Vec::with_capacity(ids.len());
    for id in ids {
        rows.push(get_in(&guard, id)?);
    }
    Ok(rows)
}

pub fn update_spec(store: &Store, id: i64, spec: &ServerSpec) -> Result<ServerRow> {
    let name = checked_name(&spec.name)?;
    let old = get(store, id)?;
    let changed =
        old.spec.command != spec.command || old.spec.args != spec.args || old.spec.env != spec.env;
    {
        let conn = store.conn();
        let taken: Option<i64> = conn
            .query_row(
                "SELECT id FROM mcp_servers WHERE name = ?1 COLLATE NOCASE AND id != ?2",
                params![name, id],
                |r| r.get(0),
            )
            .optional()?;
        if taken.is_some() {
            return Err(duplicate_message(&name));
        }
        let args = serde_json::to_string(&spec.args)?;
        let env = serde_json::to_string(&spec.env)?;
        let n = if changed {
            conn.execute(
                "UPDATE mcp_servers
                 SET name = ?1, command = ?2, args = ?3, env = ?4,
                     confirmed = 0, tools_cache = '[]'
                 WHERE id = ?5",
                params![name, spec.command, args, env, id],
            )?
        } else {
            conn.execute(
                "UPDATE mcp_servers SET name = ?1, command = ?2, args = ?3, env = ?4 WHERE id = ?5",
                params![name, spec.command, args, env, id],
            )?
        };
        if n == 0 {
            return Err(AppError::NotFound);
        }
    }
    get(store, id)
}

pub fn set_enabled(store: &Store, id: i64, on: bool) -> Result<ServerRow> {
    update_one(
        store,
        id,
        "UPDATE mcp_servers SET enabled = ?1 WHERE id = ?2",
        on,
    )
}

pub fn set_confirmed(store: &Store, id: i64, on: bool) -> Result<ServerRow> {
    update_one(
        store,
        id,
        "UPDATE mcp_servers SET confirmed = ?1 WHERE id = ?2",
        on,
    )
}

pub fn save_tools(store: &Store, id: i64, tools: &[CachedTool]) -> Result<ServerRow> {
    let json = serde_json::to_string(tools)?;
    update_one(
        store,
        id,
        "UPDATE mcp_servers SET tools_cache = ?1 WHERE id = ?2",
        json,
    )
}

fn set_in_list(
    store: &Store,
    id: i64,
    column: &str,
    tool: &str,
    present: bool,
) -> Result<ServerRow> {
    let row = get(store, id)?;
    let mut list = if column == "disabled_tools" {
        row.disabled_tools
    } else {
        row.always_allow
    };
    if present {
        list.push(tool.to_string());
    } else {
        list.retain(|t| t != tool);
    }
    list.sort();
    list.dedup();
    let json = serde_json::to_string(&list)?;
    let sql = format!("UPDATE mcp_servers SET {column} = ?1 WHERE id = ?2");
    update_one(store, id, &sql, json)
}

pub fn set_tool_disabled(store: &Store, id: i64, tool: &str, off: bool) -> Result<ServerRow> {
    set_in_list(store, id, "disabled_tools", tool, off)
}

pub fn set_always_allow(store: &Store, id: i64, tool: &str, on: bool) -> Result<ServerRow> {
    set_in_list(store, id, "always_allow", tool, on)
}

pub fn remove(store: &Store, id: i64) -> Result<()> {
    store
        .conn()
        .execute("DELETE FROM mcp_servers WHERE id = ?1", params![id])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::testutil::fresh;
    use serde_json::json;

    fn spec(name: &str) -> ServerSpec {
        ServerSpec {
            name: name.into(),
            command: "npx".into(),
            args: vec!["-y".into(), "pkg".into()],
            env: BTreeMap::from([("TOKEN".into(), "secret".into())]),
        }
    }

    fn tool(name: &str) -> CachedTool {
        CachedTool {
            name: name.into(),
            description: format!("Does {name}"),
            input_schema: json!({"type": "object", "properties": {"x": {"type": "string"}}}),
        }
    }

    fn invalid(r: Result<impl std::fmt::Debug>) -> String {
        match r {
            Err(AppError::Invalid(m)) => m,
            other => panic!("expected Invalid, got {other:?}"),
        }
    }

    #[test]
    fn add_list_and_get() {
        let (_d, _k, s) = fresh();
        let first = add(&s, &spec("  Alpha ")).unwrap();
        assert_eq!(first.spec.name, "Alpha");
        assert_eq!(first.spec.args, vec!["-y", "pkg"]);
        assert_eq!(first.spec.env["TOKEN"], "secret");
        assert!(first.enabled);
        assert!(!first.confirmed);
        assert!(first.tools.is_empty());
        assert!(first.disabled_tools.is_empty());
        assert!(first.always_allow.is_empty());
        assert!(first.created_at > 0);

        let second = add(&s, &spec("beta")).unwrap();
        assert_eq!(
            list(&s).unwrap().iter().map(|r| r.id).collect::<Vec<_>>(),
            vec![first.id, second.id]
        );
        assert_eq!(get(&s, first.id).unwrap(), first);
        assert!(matches!(get(&s, 999), Err(AppError::NotFound)));
    }

    #[test]
    fn add_refuses_bad_and_duplicate_names() {
        let (_d, _k, s) = fresh();
        add(&s, &spec("Alpha")).unwrap();
        assert_eq!(
            invalid(add(&s, &spec(" alpha "))),
            "A connection called alpha already exists."
        );
        assert_eq!(
            invalid(add(&s, &spec("   "))),
            "A name needs 1 to 40 characters."
        );
    }

    #[test]
    fn update_spec_clears_confirmation_and_tools_only_on_command_changes() {
        let (_d, _k, s) = fresh();
        let row = add(&s, &spec("A")).unwrap();
        save_tools(&s, row.id, &[tool("read")]).unwrap();
        set_confirmed(&s, row.id, true).unwrap();
        set_tool_disabled(&s, row.id, "write", true).unwrap();
        set_always_allow(&s, row.id, "read", true).unwrap();

        let mut renamed = spec("New name");
        let got = update_spec(&s, row.id, &renamed).unwrap();
        assert_eq!(got.spec.name, "New name");
        assert!(got.confirmed);
        assert_eq!(got.tools, vec![tool("read")]);

        renamed.args = vec!["-y".into(), "other".into()];
        let got = update_spec(&s, row.id, &renamed).unwrap();
        assert_eq!(got.spec.args, vec!["-y", "other"]);
        assert!(!got.confirmed);
        assert!(got.tools.is_empty());
        assert_eq!(got.disabled_tools, vec!["write"]);
        assert_eq!(got.always_allow, vec!["read"]);
    }

    #[test]
    fn update_spec_checks_names_and_existence() {
        let (_d, _k, s) = fresh();
        let a = add(&s, &spec("A")).unwrap();
        add(&s, &spec("B")).unwrap();
        let mut dup = spec("b");
        assert_eq!(
            invalid(update_spec(&s, a.id, &dup)),
            "A connection called b already exists."
        );
        dup.name = " ".into();
        assert_eq!(
            invalid(update_spec(&s, a.id, &dup)),
            "A name needs 1 to 40 characters."
        );
        assert!(matches!(
            update_spec(&s, 999, &spec("C")),
            Err(AppError::NotFound)
        ));
        // Changing only the case of its own name is allowed.
        let got = update_spec(&s, a.id, &spec("a")).unwrap();
        assert_eq!(got.spec.name, "a");
    }

    #[test]
    fn enable_and_confirm_round_trip() {
        let (_d, _k, s) = fresh();
        let row = add(&s, &spec("A")).unwrap();
        assert!(!set_enabled(&s, row.id, false).unwrap().enabled);
        assert!(set_enabled(&s, row.id, true).unwrap().enabled);
        assert!(set_confirmed(&s, row.id, true).unwrap().confirmed);
        assert!(!set_confirmed(&s, row.id, false).unwrap().confirmed);
        assert!(matches!(
            set_enabled(&s, 999, true),
            Err(AppError::NotFound)
        ));
    }

    #[test]
    fn save_tools_and_unreadable_json_falls_back_to_empty() {
        let (_d, _k, s) = fresh();
        let row = add(&s, &spec("A")).unwrap();
        let tools = vec![tool("one"), tool("two")];
        let got = save_tools(&s, row.id, &tools).unwrap();
        assert_eq!(got.tools, tools);
        assert_eq!(
            get(&s, row.id).unwrap().tools[0].input_schema["type"],
            "object"
        );

        s.conn()
            .execute(
                "UPDATE mcp_servers SET tools_cache = 'not json', disabled_tools = '{',
                        always_allow = '1', args = 'x', env = '[]' WHERE id = ?1",
                params![row.id],
            )
            .unwrap();
        let got = get(&s, row.id).unwrap();
        assert!(got.tools.is_empty());
        assert!(got.disabled_tools.is_empty());
        assert!(got.always_allow.is_empty());
        assert!(got.spec.args.is_empty());
        assert!(got.spec.env.is_empty());
    }

    #[test]
    fn disabled_and_always_allow_lists_are_sorted_and_deduped() {
        let (_d, _k, s) = fresh();
        let row = add(&s, &spec("A")).unwrap();
        set_tool_disabled(&s, row.id, "write", true).unwrap();
        set_tool_disabled(&s, row.id, "read", true).unwrap();
        set_tool_disabled(&s, row.id, "write", true).unwrap();
        let got = get(&s, row.id).unwrap();
        assert_eq!(got.disabled_tools, vec!["read", "write"]);
        let got = set_tool_disabled(&s, row.id, "write", false).unwrap();
        assert_eq!(got.disabled_tools, vec!["read"]);

        set_always_allow(&s, row.id, "b", true).unwrap();
        set_always_allow(&s, row.id, "a", true).unwrap();
        set_always_allow(&s, row.id, "a", true).unwrap();
        assert_eq!(get(&s, row.id).unwrap().always_allow, vec!["a", "b"]);
        assert!(
            set_always_allow(&s, row.id, "a", false)
                .unwrap()
                .always_allow
                == vec!["b"]
        );
        assert!(matches!(
            set_tool_disabled(&s, 999, "x", true),
            Err(AppError::NotFound)
        ));
    }

    #[test]
    fn remove_deletes_row_and_is_idempotent() {
        let (_d, _k, s) = fresh();
        let row = add(&s, &spec("A")).unwrap();
        remove(&s, row.id).unwrap();
        assert!(list(&s).unwrap().is_empty());
        remove(&s, row.id).unwrap();
        remove(&s, 999).unwrap();
    }
}
