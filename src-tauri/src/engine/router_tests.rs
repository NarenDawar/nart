use super::*;
use crate::catalog::CatalogModel;
use crate::chat::service::{self, COMPARE_SLOT, ChatStream, PreparedReply};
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
        create_conversation(&self.store, "p", Some(model), None).unwrap()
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
            false,
            false,
            None,
            Vec::new(),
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
            &self.router,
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
    let v = page_model(&r.store, &r.catalog, &r.router, c).unwrap();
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
            &[],
            false,
            false,
            None,
            Vec::new()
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
    let v = page_model(&r.store, &r.catalog, &r.router, other).unwrap();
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
    let v = page_model(&r.store, &r.catalog, &r.router, remote).unwrap();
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
        service::send_message(
            &r.store,
            &r.engines(),
            &r.streams,
            Some(b),
            None,
            "hi",
            &[],
            false,
            false,
            None,
            Vec::new()
        )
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
    let v = page_model(&r.store, &r.catalog, &r.router, c).unwrap();
    assert!(v.available);
    assert_eq!((v.model_id, v.name.clone()), (Some(r.x), r.name(r.x)));

    // A new default does not move existing pages; new pages use it.
    library::set_default_model(&r.store, &r.catalog, r.y).unwrap();
    assert_eq!(
        page_model(&r.store, &r.catalog, &r.router, c)
            .unwrap()
            .model_id,
        Some(r.x)
    );
    let (c2, _) = r.exchange(None, "second page").await;
    assert_eq!(get_conversation(&r.store, c2).unwrap().model_id, Some(r.y));
    assert_eq!(r.launcher.models(), vec![r.x, r.y]);

    // A page from before pages remembered their model follows the default.
    let old = create_conversation(&r.store, "old", None, None).unwrap();
    let v = page_model(&r.store, &r.catalog, &r.router, old).unwrap();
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
        &r.router,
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
        false,
        false,
        None,
        Vec::new(),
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
    let p = service::edit_message(
        &r.store,
        &r.engines(),
        &r.streams,
        u.id,
        "edited",
        None,
        Vec::new(),
    )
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
            ctx_request: Some(16384),
            vision: false,
        }
    );
    assert_eq!(r.launcher.launches().len(), 3);
}

#[tokio::test]
async fn vision_addon_arriving_reloads_the_model() {
    let r = rig();
    let a = r.page(r.x);
    r.engine(a).await.unwrap();
    assert_eq!(
        r.launcher.launches()[0],
        LoadKey {
            model_id: r.x,
            ctx_request: None,
            vision: false,
        }
    );
    let row = models::get(&r.store, r.x).unwrap();
    let addon = library::addon_path(Path::new(&row.path));
    std::fs::write(&addon, b"addon").unwrap();
    assert!(library::ready_addon(&r.catalog, &row).is_some());
    r.engine(a).await.unwrap();
    assert_eq!(r.launcher.launches().len(), 2);
    assert_eq!(
        r.launcher.launches()[1],
        LoadKey {
            model_id: r.x,
            ctx_request: None,
            vision: true,
        }
    );
    assert_eq!(r.launcher.running(0).stops(), 1);
    // With the add-on there the same key is reused: no second reload.
    r.engine(a).await.unwrap();
    assert_eq!(r.launcher.launches().len(), 2);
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

// ----------------------------------------------------------- compare

impl Rig {
    async fn compare_engine(&self, model: i64) -> Result<Arc<dyn Engine>> {
        self.router
            .engine_for_model(&self.store, model, COMPARE_SLOT)
            .await
    }
}

#[tokio::test]
async fn compare_never_unloads_a_model_a_page_is_writing_with() {
    let r = rig();
    let page = r.page(r.x);
    // The page is writing a reply with x.
    let _writing = r.streams.reserve(page).unwrap();
    let e = r.engine(page).await.unwrap();
    let _compare = r.streams.reserve(COMPARE_SLOT).unwrap();

    let err = r.compare_engine(r.y).await.err().unwrap();
    assert!(matches!(&err, AppError::Invalid(_)));
    assert_eq!(plain(err), MSG_SWITCH_BUSY);
    // The page's engine is untouched.
    assert_eq!(r.launcher.models(), vec![r.x]);
    assert_eq!(r.launcher.running(0).stops(), 0);
    assert_eq!(r.router.loaded_model(), Some(r.x));
    assert!(Arc::ptr_eq(&r.engine(page).await.unwrap(), &e));
    // The model the page uses is shared, not reloaded.
    assert!(Arc::ptr_eq(&r.compare_engine(r.x).await.unwrap(), &e));
    assert_eq!(r.launcher.models(), vec![r.x]);
}

#[tokio::test]
async fn a_page_never_unloads_the_model_a_comparison_is_writing_with() {
    let r = rig();
    let _compare = r.streams.reserve(COMPARE_SLOT).unwrap();
    r.compare_engine(r.y).await.unwrap();
    assert_eq!(r.router.loaded_model(), Some(r.y));

    let page = r.page(r.x);
    // The refusal names the comparison, not "another page".
    let err = r.engine(page).await.err().unwrap();
    assert!(matches!(&err, AppError::Invalid(_)));
    assert_eq!(plain(err), MSG_SWITCH_COMPARE_BUSY);
    // Without the page's slot too (attaching a file, measuring room).
    let err = r
        .router
        .engine_for_unslotted(&r.store, Some(page))
        .await
        .err()
        .unwrap();
    assert_eq!(plain(err), MSG_SWITCH_COMPARE_BUSY);
    // A send on the page is refused before anything is written.
    assert!(
        service::send_message(
            &r.store,
            &r.engines(),
            &r.streams,
            Some(page),
            None,
            "hi",
            &[],
            false,
            false,
            None,
            Vec::new()
        )
        .await
        .is_err()
    );
    assert!(!r.streams.is_active(page));
    // An unload (delete a model, move the folder) is refused too, saying
    // a comparison is running rather than "a reply" or "a page".
    for busy in [MSG_UNLOAD_BUSY, library::MSG_IN_USE] {
        let err = r
            .router
            .while_unloaded(None, busy, || Ok(()))
            .await
            .err()
            .unwrap();
        assert_eq!(plain(err), crate::compare::MSG_COMPARE_RUNNING);
    }
    assert_eq!(r.launcher.models(), vec![r.y]);
    assert_eq!(r.launcher.running(0).stops(), 0);

    // A page writing with the same engine as the comparison: "another
    // page" is true, so that is what is said.
    let same = r.page(r.y);
    let _writing = r.streams.reserve(same).unwrap();
    r.engine(same).await.unwrap();
    assert_eq!(plain(r.engine(page).await.err().unwrap()), MSG_SWITCH_BUSY);
    let err = r
        .router
        .while_unloaded(None, MSG_UNLOAD_BUSY, || Ok(()))
        .await
        .err()
        .unwrap();
    assert_eq!(plain(err), MSG_UNLOAD_BUSY);
    drop(_writing);

    // Once the comparison ends, the page loads its model.
    drop(_compare);
    r.engine(page).await.unwrap();
    assert_eq!(r.launcher.models(), vec![r.y, r.x]);
}

#[tokio::test]
async fn compare_switches_models_between_its_own_sides() {
    let r = rig();
    let _compare = r.streams.reserve(COMPARE_SLOT).unwrap();
    let a = r.compare_engine(r.x).await.unwrap();
    let b = r.compare_engine(r.y).await.unwrap();
    assert!(!Arc::ptr_eq(&a, &b));
    assert_eq!(r.launcher.models(), vec![r.x, r.y]);
    assert_eq!(r.launcher.running(0).stops(), 1);
    assert_eq!(r.router.loaded_model(), Some(r.y));
    // The context size is the one a new page would get.
    let want = crate::commands::settings::context_request(&r.store, None);
    assert!(r.launcher.launches().iter().all(|k| k.ctx_request == want));
    // Asking again for the loaded side loads nothing.
    assert!(Arc::ptr_eq(&r.compare_engine(r.y).await.unwrap(), &b));
    assert_eq!(r.launcher.launches().len(), 2);
    // Both sides noted when they were last used.
    assert!(models::get(&r.store, r.x).unwrap().last_used.is_some());
    assert!(models::get(&r.store, r.y).unwrap().last_used.is_some());
}

#[tokio::test]
async fn engine_for_model_refuses_a_missing_file_plainly() {
    let r = rig();
    let _compare = r.streams.reserve(COMPARE_SLOT).unwrap();
    let y_name = r.name(r.y);
    std::fs::remove_file(models::get(&r.store, r.y).unwrap().path).unwrap();
    // Blind: the refusal names neither model.
    let err = r.compare_engine(r.y).await.err().unwrap();
    assert!(matches!(&err, AppError::EngineUnavailable(_)));
    let text = plain(err);
    assert_eq!(text, crate::compare::MSG_COMPARE_MODEL_UNAVAILABLE);
    assert!(!text.contains(&y_name) && !text.contains(&r.name(r.x)));
    // A model that is not installed at all is refused the same way.
    let err = r.compare_engine(9999).await.err().unwrap();
    assert!(matches!(&err, AppError::EngineUnavailable(_)));
    assert_eq!(plain(err), crate::compare::MSG_COMPARE_MODEL_UNAVAILABLE);
    // Nothing was started, and no other model stood in.
    assert!(r.launcher.launches().is_empty());
}

#[tokio::test]
async fn a_compare_load_never_shows_a_model_name() {
    let r = rig();
    let names = [r.name(r.x), r.name(r.y)];
    let _compare = r.streams.reserve(COMPARE_SLOT).unwrap();
    *r.launcher.delay.lock().unwrap() = Some(Duration::from_millis(60));
    let seen = Mutex::new(Vec::new());
    for model in [r.x, r.y] {
        let done = CancellationToken::new();
        let watch = async {
            while !done.is_cancelled() {
                seen.lock().unwrap().push(r.router.loading_name());
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        let load = async {
            let e = r.compare_engine(model).await;
            done.cancel();
            e
        };
        let (_, e) = tokio::join!(watch, load);
        e.unwrap();
    }
    let seen = seen.into_inner().unwrap();
    // The status line said something was loading, never which model.
    assert!(seen.iter().any(|n| n.is_some()));
    for n in seen.iter().flatten() {
        assert_eq!(n, crate::compare::COMPARE_LOADING_NAME);
        assert!(!names.contains(n));
    }
    assert_eq!(r.launcher.models(), vec![r.x, r.y]);
    // A page load still names its model.
    drop(_compare);
    let page = r.page(r.x);
    let seen_page = Mutex::new(Vec::new());
    let done = CancellationToken::new();
    let watch = async {
        while !done.is_cancelled() {
            seen_page.lock().unwrap().push(r.router.loading_name());
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    let load = async {
        let e = r.engine(page).await;
        done.cancel();
        e
    };
    let (_, e) = tokio::join!(watch, load);
    e.unwrap();
    let seen_page = seen_page.into_inner().unwrap();
    assert!(seen_page.iter().flatten().any(|n| *n == names[0]));
}

#[tokio::test]
async fn a_second_comparison_is_busy_and_the_slot_can_be_stopped_by_key() {
    let r = rig();
    let guard = r.streams.reserve(COMPARE_SLOT).unwrap();
    assert!(matches!(
        r.streams.reserve(COMPARE_SLOT),
        Err(AppError::Busy)
    ));
    // Stopping a page's reply by id never touches the comparison.
    service::stop_generation(&r.streams, MessageId(1));
    assert!(!guard.cancel.is_cancelled());
    // A command with no handle stops it by its slot.
    assert!(r.streams.stop_slot(COMPARE_SLOT));
    assert!(guard.cancel.is_cancelled());
    drop(guard);
    assert!(!r.streams.stop_slot(COMPARE_SLOT));
    r.streams.reserve(COMPARE_SLOT).unwrap();
}

#[tokio::test]
async fn page_model_says_whether_the_model_thinks() {
    let r = rig();
    // The catalog's default entry is Qwen3.5 4B, which thinks.
    let q = r.page(r.x);
    assert!(
        page_model(&r.store, &r.catalog, &r.router, q)
            .unwrap()
            .thinks
    );

    // Phi-4 is in the catalog and marked as not thinking.
    let dir = r._d.path().join("models");
    let phi = install(&r.store, r.catalog.get("phi-4-q4km").unwrap(), &dir);
    let p = r.page(phi);
    assert!(
        !page_model(&r.store, &r.catalog, &r.router, p)
            .unwrap()
            .thinks
    );

    // A model whose repo and file are not in the catalog thinks.
    let path = dir.join("unknown.gguf");
    std::fs::write(&path, b"model").unwrap();
    let unknown = models::register_installed(
        &r.store,
        InstalledModel {
            id: 0,
            source: "catalog".into(),
            repo: "someone/unknown-GGUF".into(),
            file: "unknown.gguf".into(),
            quant: None,
            size_bytes: 5,
            license: None,
            path: path.to_string_lossy().into_owned(),
            sha256: String::new(),
            installed_at: 0,
            last_used: None,
        },
    )
    .unwrap();
    let u = r.page(unknown);
    assert!(
        page_model(&r.store, &r.catalog, &r.router, u)
            .unwrap()
            .thinks
    );
}

// ------------------------------------------------------------ remote

mod remote {
    use super::*;
    use crate::chat::service::ReplyOutcome;
    use crate::engine::remote::MSG_UNREACHABLE;
    use crate::engine::remote::tests::{MODEL, TOKEN, fake_llama, token};
    use crate::net::{NetDoor, Secret};
    use crate::store::conversations::{MessageStatus, get_engine_choice};
    use crate::store::remote as saved_remote;
    use httpmock::prelude::*;
    use serde_json::json;

    /// A fake llama-server. `chat`, when given, is the chat answer (it is
    /// registered first, so it wins over the usual one); any text can be
    /// tokenized.
    async fn server(chat: Option<String>) -> MockServer {
        let s = MockServer::start_async().await;
        if let Some(body) = chat {
            s.mock_async(|when, then| {
                when.method(POST).path("/v1/chat/completions");
                then.status(200)
                    .header("content-type", "text/event-stream")
                    .body(body);
            })
            .await;
        }
        fake_llama(&s).await;
        s.mock_async(|when, then| {
            when.method(POST).path("/tokenize");
            then.status(200).json_body(json!({"tokens": [1, 2, 3]}));
        })
        .await;
        s
    }

    impl Rig {
        async fn connect(&self, s: &MockServer) -> i64 {
            let door = Arc::new(NetDoor::new(self.store.clone()).unwrap());
            self.router.set_door(door.clone());
            let url = url::Url::parse(&s.base_url()).unwrap();
            let code = crate::engine::remote_code::format(&url, &Secret::new(TOKEN));
            crate::commands::remote::connect(
                &self.store,
                &self.router,
                door,
                &self.streams,
                &code,
                false,
            )
            .await
            .unwrap()
            .id
        }

        fn to_remote(&self, c: ConversationId, id: i64) -> Result<PageModel> {
            set_page_model(
                &self.store,
                &self.router,
                &self.catalog,
                c,
                ModelRef::Remote {
                    engine_id: id,
                    model: MODEL.into(),
                },
            )
        }

        /// Sends `text` on `c` and writes the reply; returns its events and outcome.
        async fn send(
            &self,
            c: ConversationId,
            text: &str,
        ) -> (Vec<ChatStream>, ReplyOutcome, MessageId) {
            let parent = get_conversation(&self.store, c).unwrap().active_leaf_id;
            let p = service::send_message(
                &self.store,
                &self.engines(),
                &self.streams,
                Some(c),
                parent,
                text,
                &[],
                false,
                false,
                None,
                Vec::new(),
            )
            .await
            .unwrap();
            let id = p.result.assistant_message_id;
            let seen = Mutex::new(Vec::new());
            let emit = |e: ChatStream| seen.lock().unwrap().push(e);
            let out = service::run_reply(&self.store, p, &emit).await;
            (seen.into_inner().unwrap(), out, id)
        }

        fn page_model(&self, c: ConversationId) -> PageModel {
            page_model(&self.store, &self.catalog, &self.router, c).unwrap()
        }
    }

    #[tokio::test]
    async fn remote_drop_marks_interrupted_and_offers_local() {
        let r = rig();
        // The engine sends one token, then the connection is gone (the
        // notebook stopped, or the tunnel dropped).
        let s = server(Some(format!("data: {}\n\n", token("partial")))).await;
        let id = r.connect(&s).await;
        let (c, _) = r.exchange(None, "hello there").await;
        let local_page = r.page(r.y);
        r.to_remote(c, id).unwrap();
        let launches = r.launcher.launches().len();
        let v = r.page_model(c);
        assert_eq!((v.place, v.available), (ModelPlace::Remote, true));
        assert_eq!(v.reachable, Some(true));

        let (events, out, reply) = r.send(c, "tell me more").await;
        // The partial reply is kept and marked interrupted, with the plain reason.
        assert_eq!(out.status, MessageStatus::Interrupted);
        assert_eq!(out.content, "partial");
        let saved = get_message(&r.store, reply).unwrap();
        assert_eq!(
            (saved.status, saved.content.as_str()),
            (MessageStatus::Interrupted, "partial")
        );
        let last = events.last().unwrap();
        assert_eq!(last.kind, service::StreamKind::Error);
        assert_eq!(last.text.as_deref(), Some(MSG_UNREACHABLE));
        // Nothing fell back to this computer.
        assert_eq!(r.launcher.launches().len(), launches);

        // The page says so and offers this computer's model.
        let v = r.page_model(c);
        assert_eq!(v.place, ModelPlace::Remote);
        assert!(v.available, "the engine may come back; the page can retry");
        assert_eq!(v.reachable, Some(false));
        assert_eq!(v.message.as_deref(), Some(MSG_UNREACHABLE));
        assert_eq!(v.fallback.as_ref().map(|f| f.model_id), Some(r.x));

        // Local pages are unaffected.
        let lv = r.page_model(local_page);
        assert_eq!(
            (lv.place, lv.available, lv.reachable),
            (ModelPlace::Local, true, None)
        );
        let (_, local_out, _) = r.send(local_page, "still here?").await;
        assert_eq!(local_out.status, MessageStatus::Complete);

        // One click: the page moves to this computer, with a marker.
        let v = use_local_for_page(&r.store, &r.router, &r.catalog, c).unwrap();
        assert_eq!(
            (v.place, v.available, v.model_id),
            (ModelPlace::Local, true, Some(r.x))
        );
        assert!(v.message.is_none());
        let t = service::get_thread(&r.store, None, c, None).await.unwrap();
        let marker = t.messages.last().unwrap().marker.clone().unwrap();
        assert_eq!(
            (
                marker.switch.as_str(),
                marker.to.as_str(),
                marker.place.as_str()
            ),
            ("model", r.name(r.x).as_str(), "local")
        );
        // The interrupted reply is still there, above the marker.
        assert!(t.messages.iter().any(|m| m.message.id == reply
            && m.message.status == MessageStatus::Interrupted
            && m.message.content == "partial"));
        // The next reply is written here.
        let before = r.launcher.engine(r.x).requests().len();
        let (_, next, _) = r.send(c, "go on").await;
        assert_eq!(next.status, MessageStatus::Complete);
        assert!(r.launcher.engine(r.x).requests().len() > before);
    }

    #[tokio::test]
    async fn new_page_never_defaults_to_remote() {
        let r = rig();
        let s = server(None).await;
        let id = r.connect(&s).await;
        // The last page used was remote, and it worked.
        let (c, _) = r.exchange(None, "hi").await;
        r.to_remote(c, id).unwrap();
        let (_, out, _) = r.send(c, "remote please").await;
        assert_eq!(out.status, MessageStatus::Complete);
        assert_eq!(out.content, "Hello");

        // A new page is a local page on the default model, written here.
        let before = r.launcher.engine(r.x).requests().len();
        let (fresh, _) = r.exchange(None, "a new page").await;
        let choice = get_engine_choice(&r.store, fresh).unwrap();
        assert_eq!(choice.model_kind, ModelKind::Local);
        assert_eq!(choice.model_id, Some(r.x));
        assert_eq!((choice.remote_engine_id, choice.remote_model), (None, None));
        let v = r.page_model(fresh);
        assert_eq!((v.place, v.reachable), (ModelPlace::Local, None));
        assert!(r.launcher.engine(r.x).requests().len() > before);
        // And the engine for "no page yet" is never the remote one.
        let e = r.router.engine_for_unslotted(&r.store, None).await.unwrap();
        assert_eq!(
            e.context_size(),
            4096,
            "the fake local engine, not the remote's 16384"
        );
    }

    #[tokio::test]
    async fn forget_remote_leaves_pages_readable() {
        let r = rig();
        let s = server(None).await;
        let id = r.connect(&s).await;
        let (c, _) = r.exchange(None, "hi").await;
        r.to_remote(c, id).unwrap();
        let (_, out, reply) = r.send(c, "remote please").await;
        assert_eq!(out.content, "Hello");

        // Not while a reply is being written with it.
        let held = r.streams.reserve(c).unwrap();
        let busy = crate::commands::remote::forget(&r.store, &r.router, &r.streams).unwrap_err();
        assert_eq!(plain(busy), MSG_REMOTE_BUSY);
        drop(held);

        assert!(crate::commands::remote::forget(&r.store, &r.router, &r.streams).unwrap());
        // The key is gone from the database.
        let rows: i64 = r
            .store
            .conn()
            .query_row("SELECT COUNT(*) FROM remote_engines", [], |x| x.get(0))
            .unwrap();
        assert_eq!(rows, 0);
        assert!(saved_remote::saved(&r.store).unwrap().is_none());
        assert!(
            crate::commands::remote::status(&r.store, &r.router)
                .unwrap()
                .is_none()
        );

        // The page opens with its history and names the missing model.
        let t = service::get_thread(&r.store, None, c, None).await.unwrap();
        assert!(
            t.messages
                .iter()
                .any(|m| m.message.id == reply && m.message.content == "Hello")
        );
        let v = r.page_model(c);
        assert_eq!(v.place, ModelPlace::Remote);
        assert!(!v.available);
        assert_eq!(v.name, MODEL);
        assert_eq!(v.message, Some(msg_unavailable(MODEL)));
        assert_eq!(v.fallback.as_ref().map(|f| f.model_id), Some(r.x));
        // Sending is refused plainly; nothing is sent anywhere or loaded.
        let launches = r.launcher.launches().len();
        let err = r.engine(c).await.err().unwrap();
        assert!(matches!(&err, AppError::EngineUnavailable(_)));
        assert_eq!(plain(err), msg_unavailable(MODEL));
        assert!(r.router.loaded_for(&r.store, Some(c)).is_none());
        assert_eq!(r.launcher.launches().len(), launches);
        // Choosing the remote engine again is refused; this computer works.
        assert_eq!(
            plain(r.to_remote(c, id).unwrap_err()),
            MSG_REMOTE_NOT_CONNECTED
        );
        let v = use_local_for_page(&r.store, &r.router, &r.catalog, c).unwrap();
        assert!(v.available);
        let t = service::get_thread(&r.store, None, c, None).await.unwrap();
        assert_eq!(
            t.messages.last().unwrap().marker.as_ref().unwrap().place,
            "local"
        );
    }

    #[tokio::test]
    async fn an_unreachable_remote_never_falls_back_to_local() {
        let r = rig();
        let s = server(None).await;
        let id = r.connect(&s).await;
        let (c, _) = r.exchange(None, "hi").await;
        r.to_remote(c, id).unwrap();
        let count = |r: &Rig| -> i64 {
            r.store
                .conn()
                .query_row("SELECT COUNT(*) FROM messages", [], |x| x.get(0))
                .unwrap()
        };
        let launches = r.launcher.launches().len();
        let local_requests = r.launcher.engine(r.x).requests().len();
        drop(s);
        let before = count(&r);
        let parent = get_conversation(&r.store, c).unwrap().active_leaf_id;
        // The notebook stopped and nothing listens at the address any more.
        r.store
            .conn()
            .execute("UPDATE remote_engines SET url = 'http://127.0.0.1:1/'", [])
            .unwrap();

        // After a restart the engine is connected again on first use; it is
        // not there, and nothing falls back.
        let fresh = EngineRouter::new(r.streams.clone(), r.slot.clone());
        fresh.set_launcher(r.launcher.clone());
        fresh.set_door(Arc::new(NetDoor::new(r.store.clone()).unwrap()));
        let err = fresh.engine_for(&r.store, Some(c)).await.err().unwrap();
        assert_eq!(plain(err), MSG_UNREACHABLE);
        assert_eq!(fresh.remote_reachable(id), Some(false));
        let engines = PageEngines {
            router: fresh.clone(),
            store: r.store.clone(),
        };
        let err = service::send_message(
            &r.store,
            &engines,
            &r.streams,
            Some(c),
            parent,
            "more",
            &[],
            false,
            false,
            None,
            Vec::new(),
        )
        .await
        .err()
        .unwrap();
        assert_eq!(plain(err), MSG_UNREACHABLE);
        assert_eq!(count(&r), before, "nothing is written");
        assert_eq!(r.launcher.launches().len(), launches);
        assert_eq!(r.launcher.engine(r.x).requests().len(), local_requests);
        assert_eq!(
            get_engine_choice(&r.store, c).unwrap().model_kind,
            ModelKind::Remote
        );
    }
}

// ------------------------------------------------------ picture status

#[test]
fn picture_status_offers_the_addon_then_is_ready_for_a_local_model() {
    let r = rig();
    let c = r.page(r.x);
    let st = picture_status(&r.store, &r.catalog, Some(c)).unwrap();
    assert_eq!(st.state, crate::commands::chat::PictureState::NeedsAddon);
    assert_eq!(st.model_id, Some(r.x));
    assert_eq!(st.model_name, r.name(r.x));
    let entry =
        library::catalog_entry_of(&r.catalog, &models::get(&r.store, r.x).unwrap()).unwrap();
    assert_eq!(
        st.addon_bytes,
        Some(entry.projector.as_ref().unwrap().size_bytes)
    );
    assert!(st.message.is_none());

    let row = models::get(&r.store, r.x).unwrap();
    let addon = library::addon_path(Path::new(&row.path));
    std::fs::write(&addon, b"projector").unwrap();
    let st = picture_status(&r.store, &r.catalog, Some(c)).unwrap();
    assert_eq!(st.state, crate::commands::chat::PictureState::Ready);
    assert_eq!(st.model_id, Some(r.x));
    assert_eq!(st.model_name, r.name(r.x));
    assert_eq!(st.addon_bytes, None);
    assert!(st.message.is_none());
}

#[test]
fn picture_status_says_a_local_model_without_a_projector_cannot_see() {
    let r = rig();
    let m = r.catalog.get("phi-4-q4km").unwrap();
    let id = install(&r.store, m, &r._d.path().join("models"));
    let c = r.page(id);
    let name = r.name(id);
    let st = picture_status(&r.store, &r.catalog, Some(c)).unwrap();
    assert_eq!(st.state, crate::commands::chat::PictureState::Unable);
    assert_eq!(st.model_id, Some(id));
    assert_eq!(st.model_name, name);
    assert_eq!(
        st.message.as_deref(),
        Some(
            format!(
                "{name} can't see pictures. Pick a model that can, such as Qwen3.5, to send this."
            )
            .as_str()
        )
    );
    assert_eq!(st.addon_bytes, None);
}

#[test]
fn picture_status_says_remote_engines_cannot_see() {
    let r = rig();
    let c = r.page(r.x);
    let key = crate::net::Secret::new("0123456789abcdef0123456789abcdef");
    let id = saved_remote::save(
        &r.store,
        &saved_remote::NewRemote {
            label: "other",
            url: "http://127.0.0.1:1/",
            secret: &key,
            model: "Big 70B",
            context: 4096,
        },
    )
    .unwrap();
    set_engine_choice(
        &r.store,
        c,
        &EngineChoice {
            model_kind: ModelKind::Remote,
            model_id: Some(r.x),
            remote_engine_id: Some(id),
            remote_model: Some("Big 70B".into()),
            preset_id: None,
        },
    )
    .unwrap();
    let st = picture_status(&r.store, &r.catalog, Some(c)).unwrap();
    assert_eq!(st.state, crate::commands::chat::PictureState::Unable);
    assert_eq!(st.model_id, None);
    assert_eq!(st.model_name, "Big 70B");
    assert_eq!(
        st.message.as_deref(),
        Some("Pictures work with models on this computer, not with a remote engine.")
    );
}

#[test]
fn picture_status_reports_an_unavailable_model_plainly() {
    let r = rig();
    let c = r.page(r.x);
    let name = r.name(r.x);
    std::fs::remove_file(models::get(&r.store, r.x).unwrap().path).unwrap();
    let st = picture_status(&r.store, &r.catalog, Some(c)).unwrap();
    assert_eq!(st.state, crate::commands::chat::PictureState::Unable);
    assert_eq!(st.model_id, None);
    assert_eq!(st.model_name, name);
    assert_eq!(st.message, Some(msg_unavailable(&name)));
    assert_eq!(st.addon_bytes, None);
}
