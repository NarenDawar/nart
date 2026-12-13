//! Hybrid search: reciprocal rank fusion of keyword hits and meaning hits, so
//! a chunk found well by both lists rises above a chunk found well by one.

use super::search::{self, Hit};
use super::vectors;
use crate::error::Result;
use crate::store::Store;
use crate::store::projects::ProjectId;
use std::collections::HashMap;

/// The constant in `1 / (RRF_K + rank)`; it softens the top of each list.
pub const RRF_K: f64 = 60.0;
/// How many hits each list contributes.
pub const EACH: usize = 20;

/// Reciprocal rank fusion of keyword hits and (when `query_vec` is `Some`)
/// vector hits: each list's top [`EACH`]; score = sum of `1/(RRF_K + rank)`
/// with rank starting at 1; the same chunk merged; best first, ties by
/// `chunk_id` ascending; at most `limit`. `Hit.score` is the fused score.
pub fn search(
    store: &Store,
    project: ProjectId,
    query: &str,
    query_vec: Option<&[f32]>,
    limit: usize,
) -> Result<Vec<Hit>> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    let keyword_hits = search::keyword(store, project, query, EACH)?;
    let vector_hits = match query_vec {
        Some(q) => vectors::nearest(store, project, q, EACH)?,
        None => Vec::new(),
    };
    Ok(fuse(&keyword_hits, &vector_hits, limit))
}

/// The fused list. A chunk in both lists adds both contributions; its other
/// fields come from the first list it appeared in.
fn fuse(keyword: &[Hit], vector: &[Hit], limit: usize) -> Vec<Hit> {
    let mut merged: HashMap<i64, (f64, Hit)> = HashMap::new();
    for list in [keyword, vector] {
        for (rank, hit) in list.iter().enumerate() {
            let add = 1.0 / (RRF_K + (rank as f64 + 1.0));
            merged
                .entry(hit.chunk_id)
                .and_modify(|(score, _)| *score += add)
                .or_insert_with(|| (add, hit.clone()));
        }
    }
    let mut out: Vec<Hit> = merged
        .into_values()
        .map(|(score, mut hit)| {
            hit.score = score;
            hit
        })
        .collect();
    out.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(a.chunk_id.cmp(&b.chunk_id))
    });
    out.truncate(limit);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(chunk_id: i64) -> Hit {
        Hit {
            chunk_id,
            rel_path: format!("{chunk_id}.txt"),
            start_line: 1,
            text: format!("chunk {chunk_id}"),
            score: 0.0,
        }
    }

    #[test]
    fn a_chunk_high_in_both_lists_rises_above_a_chunk_high_in_one() {
        // Chunk 1: 1st by keyword, 3rd by vector. Chunk 2: 1st by vector only.
        let keyword = vec![hit(1), hit(3), hit(4)];
        let vector = vec![hit(2), hit(5), hit(1)];
        let fused = fuse(&keyword, &vector, 10);
        let rank = |id: i64| fused.iter().position(|h| h.chunk_id == id).unwrap();
        assert!(
            rank(1) < rank(2),
            "chunk 1 (both lists) should beat chunk 2 (vector only): {fused:?}"
        );
        assert_eq!(fused[0].chunk_id, 1);
        // Its score is the sum of both contributions.
        let expected = 1.0 / (RRF_K + 1.0) + 1.0 / (RRF_K + 3.0);
        assert!((fused[0].score - expected).abs() < 1e-12);
        // The next is chunk 2, ranked 1st by vector only.
        assert_eq!(fused[1].chunk_id, 2);
    }

    #[test]
    fn without_a_query_vector_the_keyword_order_is_kept() {
        let keyword = vec![hit(9), hit(2), hit(7)];
        let fused = fuse(&keyword, &[], 10);
        assert_eq!(
            fused.iter().map(|h| h.chunk_id).collect::<Vec<_>>(),
            vec![9, 2, 7]
        );
        assert!(fused[0].score > fused[1].score);
    }

    #[test]
    fn the_limit_and_ties_are_honored() {
        let keyword = vec![hit(5), hit(3), hit(8)];
        let limited = fuse(&keyword, &[], 2);
        assert_eq!(limited.len(), 2);
        assert_eq!(limited[0].chunk_id, 5);
        // Same rank in each list means the same score: the lower id wins.
        let keyword = vec![hit(9)];
        let vector = vec![hit(4)];
        let fused = fuse(&keyword, &vector, 10);
        assert_eq!(fused[0].chunk_id, 4);
        assert_eq!(fused[1].chunk_id, 9);
    }
}
