use super::Store;
use crate::error::Result;
use rusqlite::params;
use serde::{Deserialize, Serialize};

/// One outbound request, recorded by `net::NetDoor`.
/// `status` is the HTTP status, or 0 when no response arrived. Only the host
/// is stored, never a full address, so no query string can end up here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct NetLogEntry {
    /// Milliseconds since the Unix epoch.
    pub at: i64,
    pub host: String,
    pub purpose: String,
    pub method: String,
    pub bytes_in: i64,
    pub bytes_out: i64,
    pub status: i64,
}

pub fn append(store: &Store, e: NetLogEntry) -> Result<()> {
    store.conn().execute(
        "INSERT INTO network_log (at, host, purpose, method, bytes_in, bytes_out, status)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            e.at,
            e.host,
            e.purpose,
            e.method,
            e.bytes_in,
            e.bytes_out,
            e.status
        ],
    )?;
    Ok(())
}

/// Newest first.
pub fn list(store: &Store, limit: u32) -> Result<Vec<NetLogEntry>> {
    let conn = store.conn();
    let mut stmt = conn.prepare(
        "SELECT at, host, purpose, method, bytes_in, bytes_out, status
         FROM network_log ORDER BY id DESC LIMIT ?1",
    )?;
    let rows = stmt.query_map(params![limit], |r| {
        Ok(NetLogEntry {
            at: r.get(0)?,
            host: r.get(1)?,
            purpose: r.get(2)?,
            method: r.get(3)?,
            bytes_in: r.get(4)?,
            bytes_out: r.get(5)?,
            status: r.get(6)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::testutil::fresh;

    fn entry(n: i64) -> NetLogEntry {
        NetLogEntry {
            at: n,
            host: "huggingface.co".into(),
            purpose: "model download".into(),
            method: "GET".into(),
            bytes_in: n * 10,
            bytes_out: 5,
            status: 200,
        }
    }

    #[test]
    fn append_then_list_newest_first_with_limit() {
        let (_d, _k, s) = fresh();
        for n in 1..=3 {
            append(&s, entry(n)).unwrap();
        }
        let got = list(&s, 2).unwrap();
        assert_eq!(got, vec![entry(3), entry(2)]);
    }
}
