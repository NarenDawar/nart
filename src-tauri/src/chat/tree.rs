//! Walking the message tree. Every walk is iterative and bounded, so a very
//! long conversation is fine and a damaged parent link returns an error
//! instead of looping or panicking.

use crate::error::{AppError, Result};
use crate::store::Store;
use crate::store::conversations::{self, Message, MessageId};
use std::collections::HashSet;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SiblingInfo {
    /// Zero-based position among the siblings, oldest first (`created_at`, then id).
    pub index: usize,
    pub count: usize,
    /// Ids of all siblings (including this message), oldest first (`created_at`, then id).
    pub ids: Vec<MessageId>,
}

fn damaged(what: &str) -> AppError {
    AppError::Data(format!(
        "This conversation's message links are damaged ({what})."
    ))
}

/// The messages from the first message down to `leaf`, in order.
pub fn path_to(store: &Store, leaf: MessageId) -> Result<Vec<Message>> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut cur = Some(leaf);
    while let Some(id) = cur {
        if !seen.insert(id) {
            return Err(damaged("a message is its own ancestor"));
        }
        let m = conversations::get_message(store, id).map_err(|e| match e {
            AppError::NotFound if id != leaf => damaged("a parent message is missing"),
            other => other,
        })?;
        cur = m.parent_id;
        out.push(m);
    }
    out.reverse();
    Ok(out)
}

/// Where `id` sits among the messages that share its parent (for "2 of 3").
pub fn siblings(store: &Store, id: MessageId) -> Result<SiblingInfo> {
    let m = conversations::get_message(store, id)?;
    let group = match m.parent_id {
        Some(p) => conversations::children(store, p)?,
        None => conversations::root_messages(store, m.conversation_id)?,
    };
    let ids: Vec<MessageId> = group.iter().map(|g| g.id).collect();
    let index = ids
        .iter()
        .position(|&i| i == id)
        .ok_or_else(|| damaged("a message is missing from its parent"))?;
    Ok(SiblingInfo {
        index,
        count: ids.len(),
        ids,
    })
}

/// Follow the newest child (by `created_at`, ties broken by the higher id) at
/// each step until a message with no children is reached.
pub fn latest_leaf_under(store: &Store, id: MessageId) -> Result<MessageId> {
    let mut seen = HashSet::new();
    let mut cur = conversations::get_message(store, id)?.id;
    loop {
        if !seen.insert(cur) {
            return Err(damaged("a message is its own ancestor"));
        }
        let kids = conversations::children(store, cur)?;
        match kids.iter().max_by_key(|m| (m.created_at, m.id.0)) {
            Some(k) => cur = k.id,
            None => return Ok(cur),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::conversations::{ConversationId, NewMessage, Role};
    use crate::store::testutil::fresh;

    fn add(s: &Store, c: ConversationId, parent: Option<MessageId>, role: Role) -> MessageId {
        let mut m = NewMessage::user(c, parent, "text");
        m.role = role;
        conversations::insert_message(s, m).unwrap()
    }

    fn chain(s: &Store) -> (ConversationId, [MessageId; 4]) {
        let c = conversations::create_conversation(s, "t", None).unwrap();
        let u1 = add(s, c, None, Role::User);
        let a1 = add(s, c, Some(u1), Role::Assistant);
        let u2 = add(s, c, Some(a1), Role::User);
        let a2 = add(s, c, Some(u2), Role::Assistant);
        (c, [u1, a1, u2, a2])
    }

    #[test]
    fn path_runs_root_to_leaf() {
        let (_d, _k, s) = fresh();
        let (_c, ids) = chain(&s);
        let p = path_to(&s, ids[3]).unwrap();
        assert_eq!(p.iter().map(|m| m.id).collect::<Vec<_>>(), ids.to_vec());
        assert_eq!(path_to(&s, ids[0]).unwrap().len(), 1);
        assert!(matches!(
            path_to(&s, MessageId(999)),
            Err(AppError::NotFound)
        ));
    }

    #[test]
    fn edit_creates_sibling_branch() {
        let (_d, _k, s) = fresh();
        let (c, ids) = chain(&s);
        let u2b = add(&s, c, Some(ids[1]), Role::User);
        let info = siblings(&s, u2b).unwrap();
        assert_eq!((info.index, info.count), (1, 2));
        assert_eq!(info.ids, vec![ids[2], u2b]);
        let first = siblings(&s, ids[2]).unwrap();
        assert_eq!((first.index, first.count), (0, 2));
        // an edited first message is a sibling of the original root
        let r2 = add(&s, c, None, Role::User);
        let root = siblings(&s, r2).unwrap();
        assert_eq!((root.index, root.count), (1, 2));
        assert_eq!(root.ids, vec![ids[0], r2]);
    }

    #[test]
    fn latest_leaf_follows_newest_children() {
        let (_d, _k, s) = fresh();
        let (c, ids) = chain(&s);
        let u2b = add(&s, c, Some(ids[1]), Role::User);
        let a2b = add(&s, c, Some(u2b), Role::Assistant);
        s.conn()
            .execute(
                "UPDATE messages SET created_at = id * 10 WHERE conversation_id = ?1",
                [c.0],
            )
            .unwrap();
        assert_eq!(latest_leaf_under(&s, ids[0]).unwrap(), a2b);
        assert_eq!(latest_leaf_under(&s, ids[2]).unwrap(), ids[3]);
        assert_eq!(latest_leaf_under(&s, a2b).unwrap(), a2b);
    }

    #[test]
    fn latest_leaf_breaks_created_at_ties_by_id() {
        let (_d, _k, s) = fresh();
        let (c, ids) = chain(&s);
        let u2b = add(&s, c, Some(ids[1]), Role::User);
        s.conn()
            .execute("UPDATE messages SET created_at = 5", [])
            .unwrap();
        assert_eq!(latest_leaf_under(&s, ids[1]).unwrap(), u2b);
        // a genuinely newer timestamp beats a higher id
        s.conn()
            .execute(
                "UPDATE messages SET created_at = 9 WHERE id = ?1",
                [ids[2].0],
            )
            .unwrap();
        assert_eq!(latest_leaf_under(&s, ids[1]).unwrap(), ids[3]);
    }

    #[test]
    fn parent_cycle_is_an_error_not_a_hang() {
        let (_d, _k, s) = fresh();
        let (_c, ids) = chain(&s);
        s.conn()
            .execute(
                "UPDATE messages SET parent_id = ?1 WHERE id = ?2",
                rusqlite::params![ids[3].0, ids[0].0],
            )
            .unwrap();
        assert!(matches!(path_to(&s, ids[3]), Err(AppError::Data(_))));
        assert!(matches!(
            latest_leaf_under(&s, ids[0]),
            Err(AppError::Data(_))
        ));
    }

    #[test]
    fn missing_parent_is_an_error() {
        let (_d, _k, s) = fresh();
        let (_c, ids) = chain(&s);
        {
            let conn = s.conn();
            conn.execute_batch("PRAGMA foreign_keys = OFF").unwrap();
            conn.execute(
                "UPDATE messages SET parent_id = 12345 WHERE id = ?1",
                [ids[1].0],
            )
            .unwrap();
        }
        assert!(matches!(path_to(&s, ids[3]), Err(AppError::Data(_))));
    }

    #[test]
    fn deep_conversation_is_fine() {
        let (_d, _k, s) = fresh();
        let c = conversations::create_conversation(&s, "deep", None).unwrap();
        let mut parent = None;
        let mut first = None;
        let mut last = None;
        for i in 0..5000 {
            let role = if i % 2 == 0 {
                Role::User
            } else {
                Role::Assistant
            };
            let id = add(&s, c, parent, role);
            first.get_or_insert(id);
            parent = Some(id);
            last = Some(id);
        }
        assert_eq!(path_to(&s, last.unwrap()).unwrap().len(), 5000);
        assert_eq!(
            latest_leaf_under(&s, first.unwrap()).unwrap(),
            last.unwrap()
        );
    }
}
