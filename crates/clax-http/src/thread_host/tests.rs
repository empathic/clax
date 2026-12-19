use super::*;
use clax_core::audit::AuditCtx;
use serde_json::json;

/// One call to a [`FakeThreads`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Call {
    Import(String),
    FoldMark(String),
    Fold(String, Vec<i64>),
    Hand(String, usize),
    Outbox(String),
}

/// Each artifact's own store, and the calls made.
#[derive(Default)]
pub struct FakeThreads {
    pub stores: Mutex<HashMap<String, Arc<Store>>>,
    pub calls: Mutex<Vec<Call>>,
    /// How many imports fail before one is let through.
    pub fail_imports: Mutex<usize>,
    /// How many hands fail before one is let through.
    pub fail_hands: Mutex<usize>,
    /// When set, an import waits for it before it is taken in.
    pub gate: Mutex<Option<tokio::sync::oneshot::Receiver<()>>>,
}

impl FakeThreads {
    /// Gives artifact `aid` the store `st` of its own.
    pub fn serve(&self, aid: &ArtifactId, st: Arc<Store>) {
        self.stores
            .lock()
            .unwrap()
            .insert(aid.as_str().to_string(), st);
    }

    fn store_of(&self, aid: &ArtifactId) -> Result<Arc<Store>> {
        self.stores
            .lock()
            .unwrap()
            .get(aid.as_str())
            .cloned()
            .ok_or(CoreError::NotFound)
    }

    pub fn calls(&self) -> Vec<Call> {
        self.calls.lock().unwrap().clone()
    }
}

#[async_trait::async_trait]
impl ThreadHost for FakeThreads {
    fn held_here(&self) -> bool {
        false
    }

    async fn fold_mark(&self, aid: &ArtifactId) -> Result<i64> {
        self.calls
            .lock()
            .unwrap()
            .push(Call::FoldMark(aid.as_str().to_string()));
        let id = aid.clone();
        self.store_of(aid)?
            .call(move |st| st.thread_fold_mark(&id))
            .await
    }

    async fn fold(&self, aid: &ArtifactId, folds: Vec<Fold>) -> Result<i64> {
        self.calls.lock().unwrap().push(Call::Fold(
            aid.as_str().to_string(),
            folds.iter().map(|f| f.seq).collect(),
        ));
        let id = aid.clone();
        self.store_of(aid)?
            .call(move |st| st.fold_threads(&id, &folds))
            .await
    }

    async fn hand(&self, aid: &ArtifactId, ops: Vec<ClaxOp>) -> Result<usize> {
        self.calls
            .lock()
            .unwrap()
            .push(Call::Hand(aid.as_str().to_string(), ops.len()));
        {
            let mut fail = self.fail_hands.lock().unwrap();
            if *fail > 0 {
                *fail -= 1;
                return Err(CoreError::Io(std::io::Error::other("the hand failed")));
            }
        }
        let id = aid.clone();
        self.store_of(aid)?
            .call(move |st| st.apply_thread_ops(&id, &ops))
            .await
    }

    async fn outbox(&self, aid: &ArtifactId, limit: usize) -> Result<Vec<ClaxOp>> {
        self.calls
            .lock()
            .unwrap()
            .push(Call::Outbox(aid.as_str().to_string()));
        let id = aid.clone();
        self.store_of(aid)?
            .call(move |st| st.clax_outbox(&id, limit))
            .await
    }

    async fn outbox_taken(&self, aid: &ArtifactId, seq: i64) -> Result<()> {
        let id = aid.clone();
        self.store_of(aid)?
            .call(move |st| st.clax_outbox_taken(&id, seq))
            .await
    }

    async fn call(&self, aid: &ArtifactId, call: ThreadCall) -> Result<HeldThreads> {
        let id = aid.clone();
        self.store_of(aid)?
            .call(move |st| st.serve_thread_call(&id, &call))
            .await
    }

    async fn import(&self, aid: &ArtifactId, rows: ThreadExport) -> Result<()> {
        self.calls
            .lock()
            .unwrap()
            .push(Call::Import(aid.as_str().to_string()));
        let gate = self.gate.lock().unwrap().take();
        if let Some(g) = gate {
            let _ = g.await;
        }
        {
            let mut fail = self.fail_imports.lock().unwrap();
            if *fail > 0 {
                *fail -= 1;
                return Err(CoreError::Io(std::io::Error::other("the import failed")));
            }
        }
        let st = self
            .stores
            .lock()
            .unwrap()
            .get(aid.as_str())
            .cloned()
            .ok_or(CoreError::NotFound)?;
        let id = aid.clone();
        st.call(move |st| st.import_threads(&id, &rows)).await
    }
}

/// A store with an artifact and a thread on it: `(dir, store, artifact)`.
fn instance() -> (tempfile::TempDir, Arc<Store>, ArtifactId) {
    instance_with(Store::open)
}

/// [`instance`] of the store `open` opens.
fn instance_with(
    open: impl FnOnce(&clax_core::Home) -> Result<Store>,
) -> (tempfile::TempDir, Arc<Store>, ArtifactId) {
    let dir = tempfile::tempdir().unwrap();
    let st = Arc::new(open(&clax_core::Home::at(dir.path().join("ax"))).unwrap());
    let req = serde_json::from_value(json!({"contract": "clax@1.0", "title": "T",
        "files": {"index.html": {"content": "<main><h2>Hi</h2></main>", "encoding": "utf8"}}
    }))
    .unwrap();
    let (a, _) = st
        .create_artifact(
            &AuditCtx::DAEMON,
            clax_core::publish::validate(req).unwrap(),
            None,
        )
        .unwrap();
    let aid = ArtifactId::parse(&a.id).unwrap();
    let anchor: clax_core::anchor::Anchor = serde_json::from_value(json!({
        "kind": "artifact", "file": ""
    }))
    .unwrap();
    st.create_thread(
        &AuditCtx::DAEMON,
        &aid,
        clax_store::threads::NewThread {
            author_public_id: None,
            version_n: 1,
            anchor,
            author_name: "Alex".into(),
            body: "hello".into(),
            clip: None,
            via_page: false,
        },
    )
    .unwrap();
    (dir, st, aid)
}

/// A store holding `aid`'s site copy from `st`: its own.
fn own_store(st: &Store, aid: &ArtifactId) -> (tempfile::TempDir, Arc<Store>) {
    let dir = tempfile::tempdir().unwrap();
    let own = Arc::new(Store::open(&clax_core::Home::at(dir.path().join("ax"))).unwrap());
    own.import_clax(&st.export_clax(aid).unwrap()).unwrap();
    (dir, own)
}

/// Begins a move of `aid` as one does before it stops: fenced, nothing
/// else (the store refuses to begin one while its outbox carries too
/// little, so the test writes the fence's row itself).
fn begun(st: &Store, aid: &ArtifactId) {
    rusqlite::Connection::open(st.home().db_path())
        .unwrap()
        .execute(
            "INSERT INTO threads_moved (artifact_id, state, at) VALUES (?1, 'moving', 'now')",
            rusqlite::params![aid.as_str()],
        )
        .unwrap();
}

fn thread_count(st: &Store, aid: &ArtifactId) -> usize {
    st.list_threads(aid, true, None, 100).unwrap().0.len()
}

#[tokio::test]
async fn a_local_daemon_holds_every_artifacts_threads_and_moves_none() {
    let (_d, st, aid) = instance();
    let host = MovingThreads::new(LocalThreads, st.clone());
    let (held, _g) = host.hold(&aid).await.unwrap();
    assert_eq!(held, Held::Here);
    host.move_threads(&aid).await.unwrap();
    assert_eq!(st.threads_move_state(&aid).unwrap(), None);
    assert_eq!(thread_count(&st, &aid), 1);
}

#[tokio::test]
async fn a_move_refused_by_the_store_leaves_the_threads_here() {
    let (_d, st, aid) = instance();
    let host = MovingThreads::new(FakeThreads::default(), st.clone());
    let e = host.move_threads(&aid).await.unwrap_err();
    assert!(
        matches!(
            e,
            CoreError::Invalid {
                code: "threads_not_movable",
                ..
            }
        ),
        "{e:?}"
    );
    assert_eq!(host.hold(&aid).await.unwrap().0, Held::Here);
    assert!(host.host().calls().is_empty());
}

#[tokio::test]
async fn the_first_request_after_a_stopped_move_finishes_it_before_it_goes_on() {
    let (_d, st, aid) = instance();
    let (_o, own) = own_store(&st, &aid);
    let fake = FakeThreads::default();
    fake.serve(&aid, own.clone());
    *fake.fail_imports.lock().unwrap() = 1;
    let host = MovingThreads::new(fake, st.clone());
    begun(&st, &aid);
    // The import fails: the request fails, nothing is lost, the fence stays.
    assert!(host.hold(&aid).await.is_err());
    assert_eq!(
        st.threads_move_state(&aid).unwrap(),
        Some(MoveState::Moving)
    );
    assert_eq!(thread_count(&st, &aid), 1);
    // The next request finishes the move and is handed on.
    let (held, _g) = host.hold(&aid).await.unwrap();
    assert_eq!(held, Held::There);
    assert_eq!(thread_count(&st, &aid), 0);
    assert_eq!(thread_count(&own, &aid), 1);
    assert_eq!(
        host.host().calls(),
        [
            Call::Import(aid.as_str().into()),
            Call::Import(aid.as_str().into())
        ]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_request_during_a_move_waits_for_it_and_never_meets_the_fence() {
    let (_d, st, aid) = instance();
    let (_o, own) = own_store(&st, &aid);
    let fake = FakeThreads::default();
    fake.serve(&aid, own.clone());
    let (open, gate) = tokio::sync::oneshot::channel();
    *fake.gate.lock().unwrap() = Some(gate);
    let host = Arc::new(MovingThreads::new(fake, st.clone()));
    begun(&st, &aid);
    let first = {
        let (host, aid) = (host.clone(), aid.clone());
        tokio::spawn(async move { host.hold(&aid).await.map(|(h, _)| h) })
    };
    // The move is under way, at its import: a second request waits.
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    while host.host().calls().is_empty() {
        tokio::task::yield_now().await;
    }
    let second = {
        let (host, aid) = (host.clone(), aid.clone());
        tokio::spawn(async move {
            let h = host.hold(&aid).await.map(|(h, _)| h);
            tx.send(()).unwrap();
            h
        })
    };
    tokio::task::yield_now().await;
    assert!(rx.try_recv().is_err(), "it waits for the move");
    assert_eq!(thread_count(&st, &aid), 1, "the instance still holds them");
    open.send(()).unwrap();
    assert_eq!(first.await.unwrap().unwrap(), Held::There);
    assert_eq!(second.await.unwrap().unwrap(), Held::There);
    assert_eq!(host.host().calls().len(), 1, "moved once");
    assert_eq!(thread_count(&own, &aid), 1);
}

/// Logs a fold of viewer `old` into `new` at `st`, as a viewer fold does.
fn log_fold(st: &Store, old: &str, new: &str) {
    rusqlite::Connection::open(st.home().db_path())
        .unwrap()
        .execute(
            "INSERT INTO app_data_folds (old, new, into_owner, audit) VALUES (?1, ?2, 0, ?3)",
            rusqlite::params![
                old,
                new,
                serde_json::to_string(&clax_store::app_data::AuditEnv::of(&AuditCtx::DAEMON))
                    .unwrap()
            ],
        )
        .unwrap();
}

#[tokio::test]
async fn a_moved_artifacts_store_is_handed_the_folds_past_its_mark_before_a_request() {
    let (_d, st, aid) = instance();
    let (_o, own) = own_store(&st, &aid);
    let fake = FakeThreads::default();
    fake.serve(&aid, own.clone());
    let host = MovingThreads::new(fake, st.clone());
    begun(&st, &aid);
    assert_eq!(host.hold(&aid).await.unwrap().0, Held::There);
    let a = aid.as_str().to_string();
    assert_eq!(
        host.host().calls(),
        [Call::Import(a.clone())],
        "no fold yet"
    );
    log_fold(&st, "u_old", "u_new");
    assert_eq!(host.hold(&aid).await.unwrap().0, Held::There);
    let newest = st.fold_newest().unwrap();
    assert_eq!(
        host.host().calls()[1..],
        [
            Call::FoldMark(a.clone()),
            Call::Fold(a.clone(), vec![newest])
        ]
    );
    assert_eq!(own.thread_fold_mark(&aid).unwrap(), newest);
    // Its mark is known now: the next request calls nothing.
    assert_eq!(host.hold(&aid).await.unwrap().0, Held::There);
    assert_eq!(host.host().calls().len(), 3);
}

/// The ID of `aid`'s one thread in `st` (held or summarised).
fn the_thread(st: &Store, aid: &ArtifactId) -> String {
    st.list_threads(aid, true, None, 100).unwrap().0[0]
        .id
        .clone()
}

/// Publishes the next version of `aid` at `st`, addressing `tid`.
fn publish_addressing(st: &Store, aid: &ArtifactId, tid: &str) {
    let current = st.get_artifact(aid).unwrap().unwrap().current_version;
    let req = serde_json::from_value(json!({"contract": "clax@1.0", "if_version": current,
        "addresses": [tid],
        "files": {"index.html": {"content": "<main><h2>Hi</h2></main>", "encoding": "utf8"}}
    }))
    .unwrap();
    st.publish_version(
        &AuditCtx::DAEMON,
        aid,
        clax_core::publish::validate(req).unwrap(),
        None,
    )
    .unwrap();
}

#[tokio::test]
async fn a_publish_never_waits_on_a_moved_artifacts_store_and_its_links_reach_it_before_a_request()
{
    let (_d, st, aid) = instance();
    let tid = the_thread(&st, &aid);
    let (_o, own) = own_store(&st, &aid);
    let fake = FakeThreads::default();
    fake.serve(&aid, own.clone());
    *fake.fail_hands.lock().unwrap() = 1;
    let host = MovingThreads::new(fake, st.clone());
    begun(&st, &aid);
    assert_eq!(host.hold(&aid).await.unwrap().0, Held::There);
    // The publish writes the instance's side and asks nothing of the store.
    let calls = host.host().calls().len();
    publish_addressing(&st, &aid, &tid);
    assert_eq!(host.host().calls().len(), calls);
    assert_eq!(
        st.list_versions(&aid).unwrap()[1].addresses,
        std::slice::from_ref(&tid)
    );
    assert!(own.addressed_in(&tid).unwrap().is_empty());
    // The store unreachable: the request fails, the link stays queued.
    assert!(host.hold(&aid).await.is_err());
    assert_eq!(st.threads_inbound(&aid, 10).unwrap().len(), 1);
    assert_eq!(host.hold(&aid).await.unwrap().0, Held::There);
    assert_eq!(own.addressed_in(&tid).unwrap(), [2]);
    assert!(st.threads_inbound(&aid, 10).unwrap().is_empty());
    let a = aid.as_str().to_string();
    assert_eq!(
        host.host()
            .calls()
            .iter()
            .filter(|c| matches!(c, Call::Hand(..)))
            .cloned()
            .collect::<Vec<_>>(),
        [Call::Hand(a.clone(), 1), Call::Hand(a.clone(), 1)]
    );
}

#[tokio::test]
async fn settling_a_moved_artifact_applies_its_stores_outbox_at_the_instance_once() {
    let (_d, st, aid) = instance();
    let tid = the_thread(&st, &aid);
    let (_o, own) = own_store(&st, &aid);
    let fake = FakeThreads::default();
    fake.serve(&aid, own.clone());
    let host = MovingThreads::new(fake, st.clone());
    begun(&st, &aid);
    assert_eq!(host.hold(&aid).await.unwrap().0, Held::There);
    own.resolve_thread(&AuditCtx::DAEMON, &tid, "viewer:u_someone")
        .unwrap();
    let resolves = |st: &Store| {
        st.events_after(0, 1000)
            .unwrap()
            .iter()
            .filter(|r| r.kind == "thread.resolve")
            .count()
    };
    assert_eq!(resolves(&st), 0);
    host.settle(&aid).await.unwrap();
    assert_eq!(resolves(&st), 1);
    assert!(own.clax_outbox(&aid, 10).unwrap().is_empty());
    host.settle(&aid).await.unwrap();
    assert_eq!(resolves(&st), 1);
}

/// Each artifact's thread store reached as a host in another process
/// reaches it: every call a [`ThreadOp`] and its [`ThreadReply`] through
/// JSON, answered by [`serve`]; a clax's ask to move its threads made of
/// `instance`, when set.
#[derive(Default)]
struct WireThreads {
    stores: Mutex<HashMap<String, Arc<Store>>>,
    instance: Mutex<Option<Arc<MovingThreads<Arc<WireThreads>>>>>,
    asked: Mutex<usize>,
}

impl WireThreads {
    async fn op(&self, aid: &ArtifactId, op: ThreadOp) -> Result<ThreadReply> {
        let st = self
            .stores
            .lock()
            .unwrap()
            .get(aid.as_str())
            .cloned()
            .ok_or(CoreError::NotFound)?;
        let sent: ThreadOp = serde_json::from_str(&serde_json::to_string(&op).unwrap()).unwrap();
        let id = aid.clone();
        let reply = st.call(move |st| serve(st, &id, sent)).await?;
        Ok(serde_json::from_str(&serde_json::to_string(&reply).unwrap()).unwrap())
    }
}

#[async_trait::async_trait]
impl ThreadHost for WireThreads {
    fn held_here(&self) -> bool {
        false
    }

    async fn import(&self, aid: &ArtifactId, rows: ThreadExport) -> Result<()> {
        self.op(aid, ThreadOp::Import { rows }).await.map(drop)
    }

    async fn fold_mark(&self, aid: &ArtifactId) -> Result<i64> {
        self.op(aid, ThreadOp::FoldMark).await?.mark()
    }

    async fn fold(&self, aid: &ArtifactId, folds: Vec<Fold>) -> Result<i64> {
        self.op(aid, ThreadOp::Fold { folds }).await?.mark()
    }

    async fn hand(&self, aid: &ArtifactId, ops: Vec<ClaxOp>) -> Result<usize> {
        self.op(aid, ThreadOp::Hand { ops }).await?.applied()
    }

    async fn outbox(&self, aid: &ArtifactId, limit: usize) -> Result<Vec<ClaxOp>> {
        self.op(aid, ThreadOp::Outbox { limit }).await?.ops()
    }

    async fn outbox_taken(&self, aid: &ArtifactId, seq: i64) -> Result<()> {
        self.op(aid, ThreadOp::OutboxTaken { seq }).await.map(drop)
    }

    async fn call(&self, aid: &ArtifactId, call: ThreadCall) -> Result<HeldThreads> {
        self.op(aid, ThreadOp::Call { call }).await?.held()
    }

    async fn holds(&self, aid: &ArtifactId) -> Result<bool> {
        self.op(aid, ThreadOp::Holds).await?.holds()
    }

    async fn ensure_moved(&self, aid: &ArtifactId) -> Result<()> {
        *self.asked.lock().unwrap() += 1;
        let instance = self.instance.lock().unwrap().clone();
        match instance {
            Some(i) => i.move_threads_for_test(aid).await,
            None => Err(CoreError::NotFound),
        }
    }
}

/// An empty store of nothing but threads, as a clax's shell object holds.
fn thread_store() -> (tempfile::TempDir, Arc<Store>) {
    let dir = tempfile::tempdir().unwrap();
    let st = Arc::new(Store::open(&clax_core::Home::at(dir.path().join("ax"))).unwrap());
    (dir, st)
}

#[tokio::test]
async fn a_store_of_nothing_but_threads_takes_a_move_over_the_wire_and_answers_from_it() {
    let (_d, st, aid) = instance();
    let (_t, threads) = thread_store();
    let wire = Arc::new(WireThreads::default());
    wire.stores
        .lock()
        .unwrap()
        .insert(aid.as_str().to_string(), threads.clone());
    let host = MovingThreads::new(wire.clone(), st.clone());
    // A crash after the import and before the forget: the next import
    // takes the same rows again, and nothing is doubled.
    let id = aid.clone();
    st.call(move |st| st.begin_threads_move_for_test(&id))
        .await
        .unwrap();
    let rows = st.export_threads(&aid).unwrap();
    wire.import(&aid, rows).await.unwrap();
    host.move_threads_for_test(&aid).await.unwrap();
    assert_eq!(st.threads_move_state(&aid).unwrap(), Some(MoveState::Moved));
    assert_eq!(thread_count(&st, &aid), 0);
    assert_eq!(thread_count(&threads, &aid), 1);
    assert!(wire.holds(&aid).await.unwrap());
    let held = wire
        .call(
            &aid,
            ThreadCall::List {
                include_resolved: true,
                cursor: None,
                limit: 10,
            },
        )
        .await
        .unwrap();
    assert_eq!(held.threads.len(), 1);
    assert_eq!(host.hold(&aid).await.unwrap().0, Held::There);
    // Moved again: nothing changes.
    host.move_threads_for_test(&aid).await.unwrap();
    assert_eq!(thread_count(&threads, &aid), 1);
}

#[tokio::test]
async fn a_clax_side_reads_its_threads_there_and_has_the_instance_move_them_once() {
    let (_d, st, aid) = instance();
    let (_t, threads) = thread_store();
    let (_c, copy) = own_store(&st, &aid);
    let wire = Arc::new(WireThreads::default());
    wire.stores
        .lock()
        .unwrap()
        .insert(aid.as_str().to_string(), threads.clone());
    *wire.instance.lock().unwrap() = Some(Arc::new(MovingThreads::new(wire.clone(), st.clone())));
    let clax = MovingThreads::clax_side(wire.clone(), copy.clone());
    assert_eq!(clax.hold(&aid).await.unwrap().0, Held::There);
    assert_eq!(clax.hold(&aid).await.unwrap().0, Held::There);
    assert_eq!(*wire.asked.lock().unwrap(), 1, "asked the instance once");
    assert_eq!(thread_count(&threads, &aid), 1);
    // The clax's side moves nothing itself, and its pass has nothing to do.
    clax.move_threads(&aid).await.unwrap();
    assert_eq!(pass_over(&clax, &copy, 10).await, None);
}

#[tokio::test]
async fn a_clax_side_refuses_threads_the_instance_keeps() {
    let (_d, st, aid) = instance();
    let (_t, threads) = thread_store();
    let wire = Arc::new(WireThreads::default());
    wire.stores
        .lock()
        .unwrap()
        .insert(aid.as_str().to_string(), threads.clone());
    let instance = Arc::new(MovingThreads::new(wire.clone(), st.clone()));
    let clax = MovingThreads::clax_side(Arc::new(KeepsThem(wire.clone(), instance)), threads);
    let Err(e) = clax.hold(&aid).await else {
        panic!("the clax's side held threads the instance keeps");
    };
    assert!(
        matches!(
            e,
            CoreError::Invalid {
                code: "threads_not_movable",
                ..
            }
        ),
        "{e:?}"
    );
    assert_eq!(thread_count(&st, &aid), 1, "the instance keeps them");
}

/// A clax's host whose ask to move is the instance's own move, which the
/// store refuses while `thread_rows::UNMOVED` lists anything.
struct KeepsThem(Arc<WireThreads>, Arc<MovingThreads<Arc<WireThreads>>>);

#[async_trait::async_trait]
impl ThreadHost for KeepsThem {
    fn held_here(&self) -> bool {
        false
    }
    async fn import(&self, aid: &ArtifactId, rows: ThreadExport) -> Result<()> {
        self.0.import(aid, rows).await
    }
    async fn fold_mark(&self, aid: &ArtifactId) -> Result<i64> {
        self.0.fold_mark(aid).await
    }
    async fn fold(&self, aid: &ArtifactId, folds: Vec<Fold>) -> Result<i64> {
        self.0.fold(aid, folds).await
    }
    async fn hand(&self, aid: &ArtifactId, ops: Vec<ClaxOp>) -> Result<usize> {
        self.0.hand(aid, ops).await
    }
    async fn outbox(&self, aid: &ArtifactId, limit: usize) -> Result<Vec<ClaxOp>> {
        self.0.outbox(aid, limit).await
    }
    async fn outbox_taken(&self, aid: &ArtifactId, seq: i64) -> Result<()> {
        self.0.outbox_taken(aid, seq).await
    }
    async fn call(&self, aid: &ArtifactId, call: ThreadCall) -> Result<HeldThreads> {
        self.0.call(aid, call).await
    }
    async fn holds(&self, aid: &ArtifactId) -> Result<bool> {
        self.0.holds(aid).await
    }
    async fn ensure_moved(&self, aid: &ArtifactId) -> Result<()> {
        self.1.move_threads(aid).await
    }
}

#[tokio::test]
async fn the_pass_finishes_a_stopped_move_and_moves_none_while_moves_are_closed() {
    let (_d, st, aid) = instance();
    let (_o, own) = own_store(&st, &aid);
    let fake = FakeThreads::default();
    fake.serve(&aid, own.clone());
    let host = MovingThreads::new(fake, st.clone());
    assert!(!clax_store::thread_rows::moves_open());
    assert_eq!(pass_over(&host, &st, 10).await, None, "nothing owed");
    assert_eq!(st.threads_move_state(&aid).unwrap(), None);
    begun(&st, &aid);
    assert_eq!(pass_over(&host, &st, 10).await, Some(1));
    assert_eq!(st.threads_move_state(&aid).unwrap(), Some(MoveState::Moved));
    assert_eq!(thread_count(&own, &aid), 1);
    assert_eq!(pass_over(&host, &st, 10).await, None);
}

/// Whatever an earlier pass found, the next is wanted at once while the
/// store lists something owed: a moved artifact's operations queued after
/// a pass that found nothing are handed by the next, with no request for
/// the artifact; after a pass in which every one failed, the next is
/// wanted [`PASS_RETRY`] later.
#[tokio::test]
async fn the_pass_is_wanted_again_for_operations_queued_after_one_found_nothing() {
    let clock = Arc::new(clax_core::working::ManualClock::at("2026-12-19T10:00:00Z"));
    let c = clock.clone();
    let (_d, st, aid) = instance_with(move |home| Store::open_with_clock(home, c));
    let tid = the_thread(&st, &aid);
    let (_o, own) = own_store(&st, &aid);
    let fake = FakeThreads::default();
    fake.serve(&aid, own.clone());
    let host = MovingThreads::new(fake, st.clone());
    begun(&st, &aid);
    assert_eq!(host.hold(&aid).await.unwrap().0, Held::There);
    assert_eq!(next_pass_over(&host, &st).await, None, "nothing owed");
    assert_eq!(pass_over(&host, &st, 10).await, None);
    // A publish queues a link for the moved artifact's store.
    publish_addressing(&st, &aid, &tid);
    let now = st.now_utc();
    assert_eq!(next_pass_over(&host, &st).await, Some(now));
    assert_eq!(pass_over(&host, &st, 10).await, Some(1));
    assert_eq!(own.addressed_in(&tid).unwrap(), [2]);
    assert_eq!(next_pass_over(&host, &st).await, None);
    // The store unreachable: the pass fails, and is wanted a while later.
    *host.host().fail_hands.lock().unwrap() = 1;
    publish_addressing(&st, &aid, &tid);
    assert_eq!(pass_over(&host, &st, 10).await, Some(0));
    assert_eq!(next_pass_over(&host, &st).await, Some(now + PASS_RETRY));
    clock.advance(PASS_RETRY.num_seconds());
    assert!(next_pass_over(&host, &st).await <= Some(st.now_utc()));
    assert_eq!(pass_over(&host, &st, 10).await, Some(1));
    assert_eq!(own.addressed_in(&tid).unwrap(), [2, 3]);
    assert_eq!(next_pass_over(&host, &st).await, None);
}
