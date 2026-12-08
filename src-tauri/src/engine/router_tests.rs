use super::*;
use crate::catalog::CatalogModel;
use crate::chat::service::{self, ChatStream, PreparedReply};
use crate::engine::FakeEngine;
use crate::store::conversations::{
    EngineChoice, MessageId, create_conversation, get_conversation, get_message,
};
use crate::store::presets::{PresetInput, save as save_preset};
use crate::store::testutil::fresh;
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};
use tokio_util::sync::CancellationToken;

// ------------------------------------------------------------ fakes

struct FakeRunning {
    engine: Arc<dyn Engine>,
    stops: AtomicUsize,
    stopped: CancellationToken,
    gave_up: CancellationToken,
}

impl FakeRunning {
    fn stops(&self) -> usize {
        self.stops.load(AtomicOrdering::SeqCst)
    }
    fn give_up(&self) {
        self.gave_up.cancel();
    }
}

#[async_trait]
impl RunningEngine for FakeRunning {
    fn engine(&self) -> Arc<dyn Engine> {
        self.engine.clone()
    }
    fn stop(&self) {
        self.stops.fetch_add(1, AtomicOrdering::SeqCst);
        self.stopped.cancel();
    }
    fn stop_and_wait(&self, _within: Duration) -> bool {
        self.stop();
        true
    }
    async fn gave_up(&self) -> Option<AppError> {
        tokio::select! {
            biased;
            _ = self.gave_up.cancelled() => Some(AppError::EngineUnavailable("It gave up.".into())),
            _ = self.stopped.cancelled() => None,
        }
    }
}

/// Starts a `FakeEngine` per model id (one shared script queue per model),
/// after `delay`, and remembers every launch.
#[derive(Default)]
struct FakeLauncher {
    engines: Mutex<HashMap<i64, FakeEngine>>,
    launches: Mutex<Vec<LoadKey>>,
    running: Mutex<Vec<Arc<FakeRunning>>>,
    delay: Mutex<Option<Duration>>,
    fail: Mutex<Option<String>>,
}

impl FakeLauncher {
    fn engine(&self, model: i64) -> FakeEngine {
        self.engines
            .lock()
            .unwrap()
            .entry(model)
            .or_insert_with(|| FakeEngine::new(4096))
            .clone()
    }
    fn launches(&self) -> Vec<LoadKey> {
        self.launches.lock().unwrap().clone()
    }
    fn models(&self) -> Vec<i64> {
        self.launches().iter().map(|k| k.model_id).collect()
    }
    fn running(&self, i: usize) -> Arc<FakeRunning> {
        self.running.lock().unwrap()[i].clone()
    }
}

#[async_trait]
impl EngineLauncher for FakeLauncher {
    async fn launch(&self, spec: &LaunchSpec) -> Result<Launched> {
        self.launches.lock().unwrap().push(spec.key);
        let delay = *self.delay.lock().unwrap();
        if let Some(d) = delay {
            tokio::time::sleep(d).await;
        }
        let fail = self.fail.lock().unwrap().clone();
        if let Some(m) = fail {
            return Err(AppError::EngineUnavailable(m));
        }
        assert!(spec.path.is_file(), "launched a model with no file");
        let running = Arc::new(FakeRunning {
            engine: Arc::new(self.engine(spec.key.model_id)),
            stops: AtomicUsize::new(0),
            stopped: CancellationToken::new(),
            gave_up: CancellationToken::new(),
        });
        self.running.lock().unwrap().push(running.clone());
        Ok(Launched {
            running,
            cpu_only: false,
        })
    }
}

// -------------------------------------------------------------- rig

struct Rig {
    _d: tempfile::TempDir,
    _k: crate::store::key::MemoryKeySource,
    store: Arc<Store>,
    streams: Arc<ActiveStreams>,
    slot: Arc<EngineSlot>,
    router: EngineRouter,
    launcher: Arc<FakeLauncher>,
    catalog: Catalog,
    /// The default model (catalog default role).
    x: i64,
    /// Another installed model (catalog fallback role).
    y: i64,
}

fn install(store: &Store, m: &CatalogModel, dir: &Path) -> i64 {
    std::fs::create_dir_all(dir).unwrap();
    let path = dir.join(&m.file);
    std::fs::write(&path, b"model").unwrap();
    models::register_installed(
        store,
        InstalledModel {
            id: 0,
            source: m.source().into(),
            repo: m.repo.clone(),
            file: m.file.clone(),
            quant: None,
            size_bytes: 5,
            license: None,
            path: path.to_string_lossy().into_owned(),
            sha256: m.sha256.clone(),
            installed_at: 0,
            last_used: None,
        },
    )
    .unwrap()
}

fn rig() -> Rig {
    let (d, k, store) = fresh();
    let catalog = catalog::load();
    let dir = d.path().join("models");
    let x = install(&store, catalog.default_model(), &dir);
    let y = install(&store, catalog.fallback_model(), &dir);
    library::set_default_model(&store, &catalog, x).unwrap();
    let streams = Arc::new(ActiveStreams::default());
    let slot = Arc::new(EngineSlot::default());
    let router = EngineRouter::new(streams.clone(), slot.clone());
    let launcher = Arc::new(FakeLauncher::default());
    router.set_launcher(launcher.clone());
    Rig {
        _d: d,
        _k: k,
        store: Arc::new(store),
        streams,
        slot,
        router,
        launcher,
        catalog,
        x,
        y,
    }
}

impl Rig {
    fn page(&self, model: i64) -> ConversationId {
        create_conversation(&self.store, "p", Some(model)).unwrap()
    }
    fn name(&self, model: i64) -> String {
        library::model_name(&self.catalog, &models::get(&self.store, model).unwrap())
    }
    fn engines(&self) -> PageEngines {
        PageEngines {
            router: self.router.clone(),
            store: self.store.clone(),
        }
    }
    async fn engine(&self, c: ConversationId) -> Result<Arc<dyn Engine>> {
        self.router.engine_for(&self.store, Some(c)).await
    }
    async fn run(&self, p: PreparedReply) {
        let ignore = |_: ChatStream| {};
        service::run_reply(&self.store, p, &ignore).await;
    }
    /// One finished exchange on `c` (or a new page); returns the page and the reply.
    async fn exchange(&self, c: Option<ConversationId>, text: &str) -> (ConversationId, MessageId) {
        let parent = c.and_then(|c| get_conversation(&self.store, c).unwrap().active_leaf_id);
        let p = service::send_message(
            &self.store,
            &self.engines(),
            &self.streams,
            c,
            parent,
            text,
            &[],
        )
        .await
        .unwrap();
        let r = p.result;
        self.run(p).await;
        (r.conversation_id, r.assistant_message_id)
    }
    fn set_model(&self, c: ConversationId, model: i64) -> Result<PageModel> {
        set_page_model(
            &self.store,
            &self.streams,
            &self.catalog,
            c,
            ModelRef::Local { model_id: model },
        )
    }
}

fn plain(e: AppError) -> String {
    e.to_string()
}

// ------------------------------------------------------------ tests

#[tokio::test]
async fn page_with_missing_model_offers_choice() {
    let r = rig();
    let (c, reply) = r.exchange(None, "hello there").await;
    r.set_model(c, r.y).unwrap();
    let y_name = r.name(r.y);
    let x_name = r.name(r.x);
    let launches_before = r.launcher.launches().len();

    // The file is deleted outside the app.
    std::fs::remove_file(models::get(&r.store, r.y).unwrap().path).unwrap();
    let v = page_model(&r.store, &r.catalog, c).unwrap();
    assert!(!v.available);
    assert_eq!(v.place, ModelPlace::Local);
    assert_eq!(v.name, y_name);
    assert_eq!(
        v.message.as_deref(),
        Some(msg_unavailable(&y_name).as_str())
    );
    assert_eq!(
        v.message.as_deref(),
        Some(format!("This page's model ({y_name}) isn't available.").as_str())
    );
    let offer = v.fallback.clone().unwrap();
    assert_eq!(offer.model_id, r.x);
    assert_eq!(offer.label, format!("Use {x_name} instead"));

    // Sending says the same thing and never uses another model.
    let err = r.engine(c).await.err().unwrap();
    assert!(matches!(&err, AppError::EngineUnavailable(_)));
    assert_eq!(plain(err), msg_unavailable(&y_name));
    let parent = get_conversation(&r.store, c).unwrap().active_leaf_id;
    assert!(
        service::send_message(
            &r.store,
            &r.engines(),
            &r.streams,
            Some(c),
            parent,
            "more",
            &[]
        )
        .await
        .is_err()
    );
    assert_eq!(r.launcher.launches().len(), launches_before);
    assert!(!r.streams.is_active(c));
    // The history still opens.
    let t = service::get_thread(&r.store, None, c, None).await.unwrap();
    assert!(t.messages.iter().any(|m| m.message.id == reply));

    // Deleted from the library: the page still names it.
    let other = r.page(r.y);
    std::fs::write(models::get(&r.store, r.y).unwrap().path, b"back").unwrap();
    library::delete_model(&r.store, &r.streams, &r.catalog, r.y).unwrap();
    let v = page_model(&r.store, &r.catalog, other).unwrap();
    assert!(!v.available);
    assert_eq!(v.message, Some(msg_unavailable(&y_name)));
    assert_eq!(v.fallback.as_ref().map(|f| f.model_id), Some(r.x));

    // Taking the offer switches the page, with a marker, and it works again.
    let v = r.set_model(c, offer.model_id).unwrap();
    assert!(v.available && v.message.is_none() && v.fallback.is_none());
    let t = service::get_thread(&r.store, None, c, None).await.unwrap();
    let marker = t.messages.last().unwrap().marker.clone().unwrap();
    assert_eq!(
        (marker.switch.as_str(), marker.to.as_str()),
        ("model", x_name.as_str())
    );
    r.engine(c).await.unwrap();
    assert_eq!(r.launcher.models().last(), Some(&r.x));

    // A remote page whose engine was forgotten (and, until the remote
    // engine exists, every remote page) is read-only with the same offer.
    let remote = r.page(r.x);
    set_engine_choice(
        &r.store,
        remote,
        &EngineChoice {
            model_kind: ModelKind::Remote,
            model_id: Some(r.x),
            remote_engine_id: None,
            remote_model: Some("Big 70B".into()),
            preset_id: None,
        },
    )
    .unwrap();
    let v = page_model(&r.store, &r.catalog, remote).unwrap();
    assert_eq!(v.place, ModelPlace::Remote);
    assert!(!v.available);
    assert_eq!(v.message, Some(msg_unavailable("Big 70B")));
    assert_eq!(v.fallback.map(|f| f.model_id), Some(r.x));
    let n = r.launcher.launches().len();
    assert_eq!(
        plain(r.engine(remote).await.err().unwrap()),
        msg_unavailable("Big 70B")
    );
    assert_eq!(r.launcher.launches().len(), n);
}

#[tokio::test]
async fn switching_model_restarts_engine_once() {
    let r = rig();
    let a = r.page(r.x);
    let b = r.page(r.y);
    let b2 = r.page(r.y);
    r.engine(a).await.unwrap();
    assert_eq!(r.launcher.models(), vec![r.x]);
    *r.launcher.delay.lock().unwrap() = Some(Duration::from_millis(40));

    // Two pages on the other model ask at the same moment: one restart.
    let (e1, e2) = tokio::join!(r.engine(b), r.engine(b2));
    let (e1, e2) = (e1.unwrap(), e2.unwrap());
    assert!(Arc::ptr_eq(&e1, &e2));
    assert_eq!(r.launcher.models(), vec![r.x, r.y]);
    assert_eq!(r.launcher.running(0).stops(), 1);
    assert_eq!(r.launcher.running(1).stops(), 0);
    assert_eq!(r.router.loaded_model(), Some(r.y));
    assert_eq!(r.slot.get(), EnginePhase::Ready { cpu_only: false });

    // Asking again changes nothing; going back restarts once more.
    r.engine(b).await.unwrap();
    assert_eq!(r.launcher.launches().len(), 2);
    r.engine(a).await.unwrap();
    assert_eq!(r.launcher.models(), vec![r.x, r.y, r.x]);
    assert_eq!(r.launcher.running(1).stops(), 1);
}

#[tokio::test]
async fn switch_refused_while_other_page_streams() {
    let r = rig();
    let a = r.page(r.x);
    let b = r.page(r.y);
    // Page a is writing a reply with x.
    let slot_a = r.streams.reserve(a).unwrap();
    let ea = r.engine(a).await.unwrap();

    let err = r.engine(b).await.err().unwrap();
    assert!(matches!(&err, AppError::Invalid(_)));
    assert_eq!(plain(err), MSG_SWITCH_BUSY);
    assert_eq!(r.launcher.models(), vec![r.x]);
    assert_eq!(r.launcher.running(0).stops(), 0);
    // A send on b is refused before anything is written.
    let before = r
        .store
        .conn()
        .query_row("SELECT count(*) FROM messages", [], |x| x.get::<_, i64>(0))
        .unwrap();
    assert!(
        service::send_message(&r.store, &r.engines(), &r.streams, Some(b), None, "hi", &[])
            .await
            .is_err()
    );
    let after = r
        .store
        .conn()
        .query_row("SELECT count(*) FROM messages", [], |x| x.get::<_, i64>(0))
        .unwrap();
    assert_eq!(before, after);
    assert!(!r.streams.is_active(b));
    // A context change is a restart too, and is refused the same way.
    let long = PresetInput {
        id: None,
        name: "Long".into(),
        system_prompt: String::new(),
        temperature: None,
        top_p: None,
        top_k: None,
        min_p: None,
        repeat_penalty: None,
        max_tokens: None,
        context_size: Some(8192),
    };
    let long_p = save_preset(&r.store, &long).unwrap();
    let c = r.page(r.x);
    let mut choice = get_engine_choice(&r.store, c).unwrap();
    choice.preset_id = Some(long_p.id.0);
    set_engine_choice(&r.store, c, &choice).unwrap();
    assert_eq!(plain(r.engine(c).await.err().unwrap()), MSG_SWITCH_BUSY);
    // A page on the same model and size is not held up.
    let same = r.page(r.x);
    assert!(Arc::ptr_eq(&r.engine(same).await.unwrap(), &ea));
    // An unload for a delete is refused too.
    let busy = r
        .router
        .while_unloaded(Some(r.x), library::MSG_IN_USE, || Ok(()))
        .await
        .err()
        .unwrap();
    assert_eq!(plain(busy), library::MSG_IN_USE);
    assert_eq!(r.launcher.running(0).stops(), 0);

    // Once a's reply ends, the switch goes ahead.
    drop(slot_a);
    r.engine(b).await.unwrap();
    assert_eq!(r.launcher.models(), vec![r.x, r.y]);
    assert_eq!(r.launcher.running(0).stops(), 1);

    // A page that holds its slot but has not taken the engine yet (it is
    // waiting its turn) does not block a switch.
    let _waiting = r.streams.reserve(b).unwrap();
    r.engine(a).await.unwrap();
    assert_eq!(r.launcher.models(), vec![r.x, r.y, r.x]);
}

#[tokio::test]
async fn new_page_uses_default_model() {
    let r = rig();
    let (c, _) = r.exchange(None, "first words").await;
    assert_eq!(get_conversation(&r.store, c).unwrap().model_id, Some(r.x));
    assert_eq!(r.launcher.models(), vec![r.x]);
    // The reply (and then the title) came from the default model.
    assert!(!r.launcher.engine(r.x).requests().is_empty());
    let v = page_model(&r.store, &r.catalog, c).unwrap();
    assert!(v.available);
    assert_eq!((v.model_id, v.name.clone()), (Some(r.x), r.name(r.x)));

    // A new default does not move existing pages; new pages use it.
    library::set_default_model(&r.store, &r.catalog, r.y).unwrap();
    assert_eq!(
        page_model(&r.store, &r.catalog, c).unwrap().model_id,
        Some(r.x)
    );
    let (c2, _) = r.exchange(None, "second page").await;
    assert_eq!(get_conversation(&r.store, c2).unwrap().model_id, Some(r.y));
    assert_eq!(r.launcher.models(), vec![r.x, r.y]);

    // A page from before pages remembered their model follows the default.
    let old = create_conversation(&r.store, "old", None).unwrap();
    let v = page_model(&r.store, &r.catalog, old).unwrap();
    assert_eq!((v.model_id, v.available), (None, true));
    assert_eq!(v.name, r.name(r.y));
}

#[tokio::test]
async fn marker_added_on_model_switch() {
    let r = rig();
    let (c, first_reply) = r.exchange(None, "hello").await;
    let v = r.set_model(c, r.y).unwrap();
    assert_eq!((v.model_id, v.available), (Some(r.y), true));
    assert_eq!(get_engine_choice(&r.store, c).unwrap().model_id, Some(r.y));
    let leaf = get_conversation(&r.store, c)
        .unwrap()
        .active_leaf_id
        .unwrap();
    let marker = get_message(&r.store, leaf).unwrap();
    assert_eq!(marker.parent_id, Some(first_reply));
    assert_eq!(
        marker.switch_marker().unwrap(),
        SwitchMarker {
            switch: "model".into(),
            to: r.name(r.y),
            place: "local".into(),
        }
    );
    // Lazy: nothing loads until the page sends.
    assert_eq!(r.launcher.models(), vec![r.x]);

    // The same model again: no second note.
    r.set_model(c, r.y).unwrap();
    assert_eq!(
        get_conversation(&r.store, c).unwrap().active_leaf_id,
        Some(leaf)
    );
    // A page with nothing on it yet gets no note.
    let empty = r.page(r.x);
    r.set_model(empty, r.y).unwrap();
    assert_eq!(
        get_conversation(&r.store, empty).unwrap().active_leaf_id,
        None
    );
    // Refused while the page writes, and for a model that is not installed.
    let held = r.streams.reserve(c).unwrap();
    assert!(matches!(r.set_model(c, r.x), Err(AppError::Busy)));
    drop(held);
    assert!(matches!(r.set_model(c, 9999), Err(AppError::Invalid(_))));
    // A remote engine that is not saved is refused before anything changes.
    let err = set_page_model(
        &r.store,
        &r.streams,
        &r.catalog,
        c,
        ModelRef::Remote {
            engine_id: 7,
            model: "Big".into(),
        },
    )
    .unwrap_err();
    assert_eq!(plain(err), MSG_REMOTE_NOT_CONNECTED);
    assert_eq!(
        get_conversation(&r.store, c).unwrap().active_leaf_id,
        Some(leaf)
    );

    // Right after the switch (the page ends on the marker): send, then
    // write the reply again, then edit; all answered by the new model.
    let y_engine = r.launcher.engine(r.y);
    y_engine.push_reply("from y");
    let p = service::send_message(
        &r.store,
        &r.engines(),
        &r.streams,
        Some(c),
        Some(leaf),
        "next",
        &[],
    )
    .await
    .unwrap();
    let sent = p.result;
    r.run(p).await;
    assert_eq!(
        get_message(&r.store, sent.user_message_id)
            .unwrap()
            .parent_id,
        Some(leaf)
    );
    assert_eq!(
        get_message(&r.store, sent.assistant_message_id)
            .unwrap()
            .content,
        "from y"
    );
    assert_eq!(r.launcher.models(), vec![r.x, r.y]);
    let req = y_engine.requests().last().unwrap().clone();
    assert!(
        req.messages
            .iter()
            .all(|m| m.content != crate::store::conversations::MARKER_CONTENT)
    );

    // Regenerate asked about the marker itself (ruling R2-2: under the old
    // user message), with the new model.
    let c3 = r.page(r.x);
    let (_, r3) = r.exchange(Some(c3), "q").await;
    r.set_model(c3, r.y).unwrap();
    let m3 = get_conversation(&r.store, c3)
        .unwrap()
        .active_leaf_id
        .unwrap();
    let n = y_engine.requests().len();
    let p = service::regenerate(&r.store, &r.engines(), &r.streams, m3)
        .await
        .unwrap();
    let again = p.result;
    r.run(p).await;
    assert_eq!(
        get_message(&r.store, again.assistant_message_id)
            .unwrap()
            .parent_id,
        get_message(&r.store, r3).unwrap().parent_id
    );
    assert_eq!(y_engine.requests().len(), n + 1);

    // Edit the user message above the marker: answered by y too.
    let u = get_message(&r.store, sent.user_message_id).unwrap();
    let p = service::edit_message(&r.store, &r.engines(), &r.streams, u.id, "edited", None)
        .await
        .unwrap();
    r.run(p).await;
    assert_eq!(y_engine.requests().len(), n + 2);
}

#[tokio::test]
async fn two_pages_same_model_share_engine() {
    let r = rig();
    let a = r.page(r.x);
    let b = r.page(r.x);
    let ea = r.engine(a).await.unwrap();
    let eb = r.engine(b).await.unwrap();
    assert!(Arc::ptr_eq(&ea, &eb));
    assert_eq!(r.launcher.launches().len(), 1);
    // Both writing at once is fine: neither needs a switch.
    let _sa = r.streams.reserve(a).unwrap();
    let _sb = r.streams.reserve(b).unwrap();
    assert!(Arc::ptr_eq(
        &r.engine(a).await.unwrap(),
        &r.engine(b).await.unwrap()
    ));
    assert_eq!(r.launcher.launches().len(), 1);
    assert!(Arc::ptr_eq(
        &r.router.loaded_for(&r.store, Some(a)).unwrap(),
        &ea
    ));
    // `loaded_for` never loads: a page on another model gets nothing.
    let c = r.page(r.y);
    assert!(r.router.loaded_for(&r.store, Some(c)).is_none());
    assert_eq!(r.launcher.launches().len(), 1);
}

#[tokio::test]
async fn engine_follows_the_page_context_size() {
    let r = rig();
    let a = r.page(r.x);
    r.engine(a).await.unwrap();
    assert_eq!(r.launcher.launches()[0].ctx_request, None);
    // The Settings size applies at the next send.
    crate::store::settings::set(
        &r.store,
        crate::commands::settings::CONTEXT_OVERRIDE,
        &4096u32,
    )
    .unwrap();
    r.engine(a).await.unwrap();
    assert_eq!(r.launcher.launches()[1].ctx_request, Some(4096));
    // A page whose preset has its own size wins over Settings.
    let p = save_preset(
        &r.store,
        &PresetInput {
            id: None,
            name: "Long".into(),
            system_prompt: String::new(),
            temperature: None,
            top_p: None,
            top_k: None,
            min_p: None,
            repeat_penalty: None,
            max_tokens: None,
            context_size: Some(16384),
        },
    )
    .unwrap();
    let b = r.page(r.x);
    crate::commands::presets::apply_page_preset(&r.store, &r.streams, b, p.id).unwrap();
    r.engine(b).await.unwrap();
    assert_eq!(
        r.launcher.launches()[2],
        LoadKey {
            model_id: r.x,
            ctx_request: Some(16384)
        }
    );
    assert_eq!(r.launcher.launches().len(), 3);
}

#[tokio::test]
async fn unloading_for_a_delete_stops_only_that_model() {
    let r = rig();
    let a = r.page(r.y);
    r.engine(a).await.unwrap();
    // Another model: nothing is stopped.
    let ((), unloaded) = r
        .router
        .while_unloaded(Some(r.x), library::MSG_IN_USE, || Ok(()))
        .await
        .unwrap();
    assert!(!unloaded);
    assert_eq!(r.launcher.running(0).stops(), 0);
    // The loaded model: stopped and waited for before the closure runs.
    let running = r.launcher.running(0);
    let seen = r
        .router
        .while_unloaded(Some(r.y), library::MSG_IN_USE, move || Ok(running.stops()))
        .await
        .unwrap();
    assert_eq!(seen, (1, true));
    assert!(r.router.current().is_none());
    assert_eq!(r.slot.get(), EnginePhase::None);
    // The next send loads it again.
    r.engine(a).await.unwrap();
    assert_eq!(r.launcher.models(), vec![r.y, r.y]);
}

#[tokio::test]
async fn a_failed_load_is_reported_and_retried_on_the_next_send() {
    let r = rig();
    let a = r.page(r.x);
    *r.launcher.fail.lock().unwrap() = Some("The model did not load.".into());
    assert_eq!(
        plain(r.engine(a).await.err().unwrap()),
        "The model did not load."
    );
    assert!(matches!(r.slot.get(), EnginePhase::Failed { .. }));
    assert!(r.router.loading_name().is_none());
    *r.launcher.fail.lock().unwrap() = None;
    r.engine(a).await.unwrap();
    assert_eq!(r.slot.get(), EnginePhase::Ready { cpu_only: false });
}

#[tokio::test]
async fn an_engine_that_gives_up_leaves_a_retryable_failure() {
    let r = rig();
    let a = r.page(r.x);
    r.engine(a).await.unwrap();
    let gen0 = r.launcher.running(0);
    gen0.give_up();
    tokio::time::timeout(Duration::from_secs(5), async {
        while r.router.current().is_some() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    assert!(matches!(r.slot.get(), EnginePhase::Failed { .. }));
    // The next send starts it again.
    r.engine(a).await.unwrap();
    assert_eq!(r.launcher.launches().len(), 2);
    // An engine already replaced giving up changes nothing.
    let b = r.page(r.y);
    r.engine(b).await.unwrap();
    r.launcher.running(1).give_up();
    r.router.follow_give_up(0, r.launcher.running(1)).await;
    assert_eq!(r.router.loaded_model(), Some(r.y));
    assert_eq!(r.slot.get(), EnginePhase::Ready { cpu_only: false });
}

#[tokio::test]
async fn a_pinned_engine_serves_every_page() {
    let r = rig();
    let pinned = Arc::new(FakeRunning {
        engine: Arc::new(FakeEngine::new(2048)),
        stops: AtomicUsize::new(0),
        stopped: CancellationToken::new(),
        gave_up: CancellationToken::new(),
    });
    r.router.install_pinned(pinned.clone(), true);
    assert_eq!(r.slot.get(), EnginePhase::Ready { cpu_only: true });
    let a = r.page(r.y);
    assert_eq!(r.engine(a).await.unwrap().context_size(), 2048);
    assert!(r.launcher.launches().is_empty());
    assert!(r.router.shutdown(Duration::from_millis(10)));
    assert_eq!(pinned.stops(), 1);
    assert!(!r.router.shutdown(Duration::from_millis(10)));
}

#[tokio::test]
async fn preload_loads_the_default_model_and_shows_its_name() {
    let r = rig();
    *r.launcher.delay.lock().unwrap() = Some(Duration::from_millis(60));
    let router = r.router.clone();
    let store = r.store.clone();
    let job = tokio::spawn(async move { router.preload(&store, None).await });
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert_eq!(r.router.loading_name(), Some(r.name(r.x)));
    assert_eq!(r.slot.get(), EnginePhase::Starting);
    assert!(!job.await.unwrap().unwrap());
    assert_eq!(r.launcher.models(), vec![r.x]);
    assert!(r.router.loading_name().is_none());
    // The default's file is gone: a plain error, nothing launched.
    std::fs::remove_file(models::get(&r.store, r.x).unwrap().path).unwrap();
    r.router.unload_now();
    assert!(r.router.preload(&r.store, None).await.is_err());
    assert_eq!(r.launcher.launches().len(), 1);
}

#[tokio::test]
async fn a_real_supervisor_that_gives_up_leaves_a_retryable_failure() {
    let r = rig();
    let (sup, crash) = crate::engine::sidecar::tests::supervisor_that_will_give_up().await;
    let sup: Arc<dyn RunningEngine> = Arc::new(sup);
    let generation = r.router.install_pinned(sup.clone(), false);
    crash();
    tokio::time::timeout(
        Duration::from_secs(10),
        r.router.follow_give_up(generation, sup),
    )
    .await
    .unwrap();
    let EnginePhase::Failed { message, .. } = r.slot.get() else {
        panic!("expected a failure, got {:?}", r.slot.get());
    };
    assert!(message.contains("Try again"), "{message}");
    assert!(r.router.current().is_none());
    assert!(r.slot.begin_start());
}

#[tokio::test]
async fn a_slotless_caller_never_stops_the_pages_own_reply() {
    let r = rig();
    let p = r.page(r.x);
    // P is writing a reply with x (slot held, engine taken).
    let slot_p = r.streams.reserve(p).unwrap();
    r.engine(p).await.unwrap();
    // P's key changes while it writes: the Settings context size.
    crate::store::settings::set(
        &r.store,
        crate::commands::settings::CONTEXT_OVERRIDE,
        &4096u32,
    )
    .unwrap();
    // Attaching a file or measuring room on P (no slot held) must not
    // unload the engine P is writing with.
    let err = r
        .router
        .engine_for_unslotted(&r.store, Some(p))
        .await
        .err()
        .unwrap();
    assert_eq!(plain(err), MSG_SWITCH_BUSY);
    assert_eq!(r.launcher.running(0).stops(), 0);
    assert_eq!(r.launcher.launches().len(), 1);
    // The same key is still served to a slot-less caller while P writes.
    r.store
        .conn()
        .execute(
            "DELETE FROM settings WHERE key = ?1",
            [crate::commands::settings::CONTEXT_OVERRIDE],
        )
        .unwrap();
    assert!(
        r.router
            .engine_for_unslotted(&r.store, Some(p))
            .await
            .is_ok()
    );
    assert_eq!(r.launcher.launches().len(), 1);
    // A slot-less call does not mark P: once P's reply ends nothing holds x.
    drop(slot_p);
    // An idle page still loads and switches as before through the slot-less path.
    let q = r.page(r.y);
    r.router
        .engine_for_unslotted(&r.store, Some(q))
        .await
        .unwrap();
    assert_eq!(r.launcher.models(), vec![r.x, r.y]);
    assert_eq!(r.launcher.running(0).stops(), 1);
    // ...and a new page (no page yet) too.
    r.router.engine_for_unslotted(&r.store, None).await.unwrap();
    assert_eq!(r.launcher.models(), vec![r.x, r.y, r.x]);
}
