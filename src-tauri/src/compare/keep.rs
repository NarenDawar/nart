//! Keep chatting: after the vote, one side's model and answer become an
//! ordinary page (the prompt, the whole answer, that model), so the person
//! can carry on with whichever model they liked.
//!
//! Refused before the vote: the page would name the model, and the vote
//! must come first.

use crate::chat::titles;
use crate::error::{AppError, Result};
use crate::store::Store;
use crate::store::compare::{self, CompareId, Side};
use crate::store::conversations::{
    self, ConversationId, EngineChoice, MessageStatus, ModelKind, NewMessage, Role,
};
use crate::store::{models, presets};
use std::path::Path;

/// `keep_chatting` before the vote.
pub const MSG_NOT_VOTED: &str =
    "Pick the better answer first. Then you can keep chatting with either model.";
/// The chosen side's model was deleted, or its file is gone.
pub const MSG_MODEL_GONE: &str =
    "That model is no longer on this computer. Download it again to keep chatting with it.";

/// Makes a page from `side` of voted comparison `id`: titled from the
/// prompt, using that side's model and the default preset, holding the
/// prompt and the whole answer (written by that model) so it opens like any
/// page and continues with `send_message`.
pub fn keep_chatting(store: &Store, id: CompareId, side: Side) -> Result<ConversationId> {
    let session = compare::get_session(store, id)?;
    if session.vote.is_none() {
        return Err(AppError::Invalid(MSG_NOT_VOTED.into()));
    }
    let (model, answer) = match side {
        Side::A => (session.model_a, &session.answer_a),
        Side::B => (session.model_b, &session.answer_b),
    };
    match models::get(store, model) {
        Ok(row) if Path::new(&row.path).is_file() => {}
        Ok(_) | Err(AppError::NotFound) => return Err(AppError::Invalid(MSG_MODEL_GONE.into())),
        Err(e) => return Err(e),
    }
    let preset = presets::default_preset(store)?;
    let title = titles::fallback(&session.prompt);
    let page = conversations::create_conversation(store, &title, Some(model), None)?;
    let filled = (|| -> Result<()> {
        conversations::set_engine_choice(
            store,
            page,
            &EngineChoice {
                model_kind: ModelKind::Local,
                model_id: Some(model),
                remote_engine_id: None,
                remote_model: None,
                // A built-in that is missing reads as no preset (Balanced).
                preset_id: (preset.id.0 > 0).then_some(preset.id.0),
            },
        )?;
        conversations::insert_exchange(
            store,
            Some(NewMessage::user(page, None, &session.prompt)),
            NewMessage {
                conversation_id: page,
                parent_id: None,
                role: Role::Assistant,
                content: answer.clone(),
                status: MessageStatus::Complete,
                model_id: Some(model),
                token_count: None,
            },
        )?;
        Ok(())
    })();
    if let Err(e) = filled {
        // No half-made page is left behind.
        let _ = conversations::delete_conversation(store, page);
        return Err(e);
    }
    Ok(page)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::service::{self, ActiveStreams, ChatStream, StreamKind};
    use crate::engine::FakeEngine;
    use crate::store::compare::{SideStatus, Verdict, cast_vote, create_session, set_side};
    use crate::store::conversations::{get_conversation, get_engine_choice, get_message};
    use crate::store::models::{InstalledModel, register_installed};
    use crate::store::testutil::fresh;
    use std::sync::{Arc, Mutex};

    fn install(store: &Store, dir: &Path, name: &str) -> (i64, std::path::PathBuf) {
        let path = dir.join(format!("{name}.gguf"));
        std::fs::write(&path, b"model").unwrap();
        let id = register_installed(
            store,
            InstalledModel {
                id: 0,
                source: "huggingface".into(),
                repo: format!("org/{name}"),
                file: format!("{name}.gguf"),
                quant: None,
                size_bytes: 5,
                license: None,
                path: path.to_string_lossy().into_owned(),
                sha256: "ab".into(),
                installed_at: 0,
                last_used: None,
            },
        )
        .unwrap();
        (id, path)
    }

    struct Voted {
        _d: tempfile::TempDir,
        _k: crate::store::key::MemoryKeySource,
        store: Store,
        id: CompareId,
        a: (i64, std::path::PathBuf),
        b: (i64, std::path::PathBuf),
    }

    /// A comparison with both answers in; `vote` decides whether it was voted.
    fn rig(vote: bool) -> Voted {
        let (d, k, store) = fresh();
        let a = install(&store, d.path(), "Zebra-9B");
        let b = install(&store, d.path(), "Quokka-4B");
        let id = create_session(
            &store,
            "Why is the sky blue?\nExplain it simply.",
            (a.0, "Zebra-9B"),
            (b.0, "Quokka-4B"),
        )
        .unwrap();
        set_side(
            &store,
            id,
            Side::A,
            SideStatus::Done,
            Some("Light scatters."),
        )
        .unwrap();
        set_side(&store, id, Side::B, SideStatus::Done, Some("Because air.")).unwrap();
        if vote {
            cast_vote(&store, id, Verdict::A).unwrap();
        }
        Voted {
            _d: d,
            _k: k,
            store,
            id,
            a,
            b,
        }
    }

    #[test]
    fn refused_before_the_vote_and_makes_no_page() {
        let r = rig(false);
        for side in [Side::A, Side::B] {
            let err = keep_chatting(&r.store, r.id, side).unwrap_err();
            assert_eq!(err.to_string(), MSG_NOT_VOTED);
        }
        assert!(
            conversations::list_conversations(&r.store, None)
                .unwrap()
                .is_empty()
        );
        assert!(matches!(
            keep_chatting(&r.store, CompareId(99), Side::A),
            Err(AppError::NotFound)
        ));
    }

    #[test]
    fn keep_chatting_makes_a_normal_page_with_the_chosen_answer() {
        let r = rig(true);
        // The loser can be kept too: the side is the caller's choice.
        for (side, model, answer) in [
            (Side::B, r.b.0, "Because air."),
            (Side::A, r.a.0, "Light scatters."),
        ] {
            let page = keep_chatting(&r.store, r.id, side).unwrap();
            let summary = get_conversation(&r.store, page).unwrap();
            assert_eq!(summary.title, titles::fallback("Why is the sky blue?"));
            assert_eq!(summary.model_id, Some(model));
            let choice = get_engine_choice(&r.store, page).unwrap();
            assert_eq!(choice.model_kind, ModelKind::Local);
            assert_eq!(choice.model_id, Some(model));
            assert_eq!(choice.remote_engine_id, None);
            let default = presets::default_preset(&r.store).unwrap();
            assert_eq!(choice.preset_id, Some(default.id.0));

            let msgs = conversations::all_messages(&r.store, page).unwrap();
            assert_eq!(msgs.len(), 2);
            assert_eq!(msgs[0].role, Role::User);
            assert_eq!(msgs[0].content, "Why is the sky blue?\nExplain it simply.");
            assert_eq!(msgs[1].role, Role::Assistant);
            assert_eq!(msgs[1].content, answer);
            assert_eq!(msgs[1].status, MessageStatus::Complete);
            assert_eq!(msgs[1].model_id, Some(model));
            assert_eq!(msgs[1].parent_id, Some(msgs[0].id));
            assert_eq!(summary.active_leaf_id, Some(msgs[1].id));
        }
        // The comparison itself is untouched.
        let s = compare::get_session(&r.store, r.id).unwrap();
        assert_eq!(
            (s.answer_a.as_str(), s.vote),
            ("Light scatters.", Some(Verdict::A))
        );
    }

    #[tokio::test]
    async fn the_kept_page_continues_through_send_message() {
        let r = rig(true);
        let page = keep_chatting(&r.store, r.id, Side::B).unwrap();
        let leaf = conversations::get_conversation(&r.store, page)
            .unwrap()
            .active_leaf_id;
        let engine = FakeEngine::new(4096);
        engine.push_reply("sure thing");
        let streams = Arc::new(ActiveStreams::default());
        let p = service::send_message(
            &r.store,
            &engine,
            &streams,
            Some(page),
            leaf,
            "and why red?",
            &[],
            false,
            false,
            None,
            Vec::new(),
        )
        .await
        .unwrap();
        let reply = p.result.assistant_message_id;
        let events: Arc<Mutex<Vec<ChatStream>>> = Arc::default();
        let sink = events.clone();
        service::run_reply(&r.store, p, &move |e| sink.lock().unwrap().push(e)).await;
        assert!(
            events
                .lock()
                .unwrap()
                .iter()
                .any(|e| e.kind == StreamKind::Done)
        );
        let msgs = conversations::all_messages(&r.store, page).unwrap();
        assert_eq!(msgs.len(), 4);
        assert_eq!(get_message(&r.store, reply).unwrap().content, "sure thing");
        // The model read the kept exchange first.
        let req = &engine.requests()[0];
        let texts: Vec<&str> = req.messages.iter().map(|m| m.content.as_str()).collect();
        assert!(texts.contains(&"Because air."));
        assert_eq!(texts.last(), Some(&"and why red?"));
    }

    #[test]
    fn a_deleted_model_or_missing_file_says_so_and_makes_no_page() {
        let r = rig(true);
        std::fs::remove_file(&r.a.1).unwrap();
        let err = keep_chatting(&r.store, r.id, Side::A).unwrap_err();
        assert_eq!(err.to_string(), MSG_MODEL_GONE);
        models::remove_installed(&r.store, r.b.0).unwrap();
        let err = keep_chatting(&r.store, r.id, Side::B).unwrap_err();
        assert_eq!(err.to_string(), MSG_MODEL_GONE);
        assert!(
            conversations::list_conversations(&r.store, None)
                .unwrap()
                .is_empty()
        );
    }
}
