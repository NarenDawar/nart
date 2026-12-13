//! Meaning vectors for chunks: 256 unit-length floats per chunk, made by the
//! search model and kept next to the chunk. `nearest` reads them back and
//! scores by dot product, which for unit vectors is the cosine similarity.

use super::search::Hit;
use crate::error::Result;
use crate::store::Store;
use crate::store::projects::ProjectId;
use rusqlite::params;

/// How many of the model's numbers a chunk keeps.
pub const DIMS: usize = 256;

/// Keeps the first `DIMS` numbers (the model is trained so a prefix still
/// works) and scales to unit length. `None` if `v` is shorter than `DIMS` or
/// all zeros.
pub fn prepare(v: &[f32]) -> Option<Vec<f32>> {
    if v.len() < DIMS {
        return None;
    }
    let mut out = v[..DIMS].to_vec();
    let norm_sq: f32 = out.iter().map(|x| x * x).sum();
    if !norm_sq.is_finite() || norm_sq <= 0.0 {
        return None;
    }
    let norm = norm_sq.sqrt();
    for x in &mut out {
        *x /= norm;
    }
    Some(out)
}

/// The little-endian bytes of `v`, as stored in the notebook.
pub fn to_blob(v: &[f32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(v.len() * 4);
    for x in v {
        out.extend_from_slice(&x.to_le_bytes());
    }
    out
}

/// Reads a stored vector back. `None` unless it holds exactly `DIMS` floats.
pub fn from_blob(b: &[u8]) -> Option<Vec<f32>> {
    if b.len() != DIMS * 4 {
        return None;
    }
    let mut out = Vec::with_capacity(DIMS);
    for bytes in b.chunks_exact(4) {
        out.push(f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]));
    }
    Some(out)
}

/// Stores the vector for `chunk_id`, replacing any earlier one. `v` is
/// already prepared (see [`prepare`]).
pub fn store(store: &Store, chunk_id: i64, v: &[f32]) -> Result<()> {
    store.conn().execute(
        "INSERT OR REPLACE INTO chunk_vectors (chunk_id, vec) VALUES (?1, ?2)",
        params![chunk_id, to_blob(v)],
    )?;
    Ok(())
}

/// Chunks of the project with no vector yet, oldest first: `(chunk_id, text)`.
/// At most `limit`.
pub fn missing(store: &Store, project: ProjectId, limit: usize) -> Result<Vec<(i64, String)>> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    let conn = store.conn();
    let mut stmt = conn.prepare(
        "SELECT c.id, c.text
           FROM chunks c
           JOIN project_files f ON f.id = c.file_id
           LEFT JOIN chunk_vectors v ON v.chunk_id = c.id
          WHERE f.project_id = ?1 AND v.chunk_id IS NULL
          ORDER BY c.id
          LIMIT ?2",
    )?;
    let rows = stmt.query_map(params![project.0, limit as i64], |r| {
        Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// How many chunks of the project have a vector.
pub fn count(store: &Store, project: ProjectId) -> Result<u32> {
    let n: i64 = store.conn().query_row(
        "SELECT count(*)
           FROM chunk_vectors v
           JOIN chunks c ON c.id = v.chunk_id
           JOIN project_files f ON f.id = c.file_id
          WHERE f.project_id = ?1",
        params![project.0],
        |r| r.get(0),
    )?;
    Ok(n.max(0) as u32)
}

/// Top `limit` chunks by dot product with `query` (prepared). Rows are read
/// one at a time and only the best `limit` are kept. Returns `Hit` (`score` =
/// dot product), best first.
pub fn nearest(store: &Store, project: ProjectId, query: &[f32], limit: usize) -> Result<Vec<Hit>> {
    if limit == 0 || query.is_empty() {
        return Ok(Vec::new());
    }
    let conn = store.conn();
    let mut stmt = conn.prepare(
        "SELECT c.id, f.rel_path, c.start_line, c.text, v.vec
           FROM chunk_vectors v
           JOIN chunks c ON c.id = v.chunk_id
           JOIN project_files f ON f.id = c.file_id
          WHERE f.project_id = ?1",
    )?;
    let mut rows = stmt.query(params![project.0])?;
    let mut best: Vec<Hit> = Vec::with_capacity(limit.min(64));
    while let Some(row) = rows.next()? {
        let blob: Vec<u8> = row.get(4)?;
        let Some(v) = from_blob(&blob) else {
            continue;
        };
        if v.len() != query.len() {
            continue;
        }
        let score: f64 = v
            .iter()
            .zip(query)
            .map(|(a, b)| f64::from(*a) * f64::from(*b))
            .sum();
        let hit = Hit {
            chunk_id: row.get(0)?,
            rel_path: row.get(1)?,
            start_line: row.get::<_, i64>(2)?.max(0) as u32,
            text: row.get(3)?,
            score,
        };
        keep_best(&mut best, hit, limit);
    }
    Ok(best)
}

/// Inserts `hit` into `best` (kept sorted, highest score first) and drops the
/// worst once it would hold more than `limit`.
fn keep_best(best: &mut Vec<Hit>, hit: Hit, limit: usize) {
    let at = best.partition_point(|h| h.score >= hit.score);
    if at >= limit {
        return;
    }
    best.insert(at, hit);
    if best.len() > limit {
        best.pop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::projects;
    use crate::store::testutil::fresh;

    fn unit(index: usize) -> Vec<f32> {
        let mut v = vec![0.0f32; DIMS];
        v[index] = 1.0;
        v
    }

    fn project_with_chunks(store: &Store, texts: &[&str]) -> ProjectId {
        let p = projects::create(store, "P").unwrap();
        {
            let conn = store.conn();
            conn.execute(
                "INSERT INTO project_files (project_id, rel_path, size, mtime, status)
                 VALUES (?1, 'a.txt', 0, 0, 'ok')",
                params![p.id.0],
            )
            .unwrap();
            let file_id = conn.last_insert_rowid();
            for (i, text) in texts.iter().enumerate() {
                conn.execute(
                    "INSERT INTO chunks (file_id, ord, start_line, text) VALUES (?1, ?2, ?3, ?4)",
                    params![file_id, i as i64, i as i64 + 1, text],
                )
                .unwrap();
            }
        }
        p.id
    }

    #[test]
    fn prepare_truncates_and_normalizes() {
        let mut v = vec![0.0f32; 300];
        v[0] = 3.0;
        v[1] = 4.0;
        let p = prepare(&v).unwrap();
        assert_eq!(p.len(), DIMS);
        assert!((p[0] - 0.6).abs() < 1e-6, "{}", p[0]);
        assert!((p[1] - 0.8).abs() < 1e-6, "{}", p[1]);
        assert!(p[2..].iter().all(|x| *x == 0.0));
        // Too short, or all zeros.
        assert!(prepare(&vec![1.0f32; DIMS - 1]).is_none());
        assert!(prepare(&vec![0.0f32; DIMS]).is_none());
    }

    #[test]
    fn blob_round_trips() {
        let v = prepare(&{
            let mut raw = vec![0.0f32; DIMS];
            raw[0] = 2.0;
            raw[7] = -1.0;
            raw
        })
        .unwrap();
        let blob = to_blob(&v);
        assert_eq!(blob.len(), DIMS * 4);
        assert_eq!(from_blob(&blob), Some(v));
        assert!(from_blob(&blob[..4]).is_none());
    }

    #[test]
    fn store_missing_and_count() {
        let (_d, _k, s) = fresh();
        let p = project_with_chunks(&s, &["one", "two", "three"]);
        assert_eq!(count(&s, p).unwrap(), 0);
        let without = missing(&s, p, 10).unwrap();
        assert_eq!(
            without.iter().map(|(_, t)| t.as_str()).collect::<Vec<_>>(),
            vec!["one", "two", "three"]
        );
        // Limit and oldest first.
        let first_two = missing(&s, p, 2).unwrap();
        assert_eq!(first_two.len(), 2);
        assert_eq!(first_two[0].1, "one");
        store(&s, first_two[0].0, &unit(0)).unwrap();
        assert_eq!(count(&s, p).unwrap(), 1);
        let left = missing(&s, p, 10).unwrap();
        assert_eq!(
            left.iter().map(|(_, t)| t.as_str()).collect::<Vec<_>>(),
            vec!["two", "three"]
        );
        // Storing again replaces, not adds.
        store(&s, first_two[0].0, &unit(1)).unwrap();
        assert_eq!(count(&s, p).unwrap(), 1);
    }

    #[test]
    fn nearest_orders_by_dot_product_and_respects_the_limit() {
        let (_d, _k, s) = fresh();
        let p = project_with_chunks(&s, &["aligned", "diagonal", "off"]);
        let ids: Vec<i64> = missing(&s, p, 10)
            .unwrap()
            .into_iter()
            .map(|(id, _)| id)
            .collect();
        // Query points at axis 0.
        let query = unit(0);
        store(&s, ids[0], &unit(0)).unwrap(); // dot 1.0
        let mut diagonal = vec![0.0f32; DIMS];
        diagonal[0] = 1.0;
        diagonal[1] = 1.0;
        store(&s, ids[1], &prepare(&diagonal).unwrap()).unwrap(); // dot 0.707
        store(&s, ids[2], &unit(5)).unwrap(); // dot 0.0

        let all = nearest(&s, p, &query, 10).unwrap();
        assert_eq!(
            all.iter().map(|h| h.text.as_str()).collect::<Vec<_>>(),
            vec!["aligned", "diagonal", "off"]
        );
        assert!(all[0].score > all[1].score && all[1].score > all[2].score);
        assert!((all[0].score - 1.0).abs() < 1e-6);

        let top = nearest(&s, p, &query, 2).unwrap();
        assert_eq!(top.len(), 2);
        assert_eq!(top[0].text, "aligned");
        assert_eq!(top[1].text, "diagonal");
        assert!(nearest(&s, p, &query, 0).unwrap().is_empty());
    }
}
