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
    /// Steps of transfers that fail once each, by their name (`take_out`,
    /// `take_in`, `drop_parcel`): `true` once the store made the step (its
    /// answer lost), `false` before.
    pub carry_faults: Mutex<Vec<(&'static str, bool)>>,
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

    async fn carry(&self, aid: &ArtifactId, step: CarryStep) -> Result<Carried> {
        let name = match &step {
            CarryStep::TakeOut { .. } => "take_out",
            CarryStep::TakeIn { .. } => "take_in",
            CarryStep::DropParcel { .. } => "drop_parcel",
        };
        let fault = {
            let mut faults = self.carry_faults.lock().unwrap();
            faults
                .iter()
                .position(|(n, _)| *n == name)
                .map(|i| faults.remove(i).1)
        };
        let lost = || CoreError::Io(std::io::Error::other(format!("the {name} failed")));
        if fault == Some(false) {
            return Err(lost());
        }
        let id = aid.clone();
        let done = self
            .store_of(aid)?
            .call(move |st| st.carry_step(&id, &step))
            .await?;
        if fault == Some(true) {
            return Err(lost());
        }
        Ok(done)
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
        st.call(move |st| import_into(st, &id, &rows)).await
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
/// else (the fence's row written directly, as a process that stopped
/// right after it left it).
fn begun(st: &Store, aid: &ArtifactId) {
    rusqlite::Connection::open(st.home().db_path())
        .unwrap()
        .execute(
            "INSERT INTO threads_moved (artifact_id, state, at) VALUES (?1, 'moving', 'now')",
            rusqlite::params![aid.as_str()],
        )
        .unwrap();
}

/// Makes `aid` one whose threads the instance keeps (`move_refusal`: a
/// queue's reports).
fn kept_here(st: &Store, aid: &ArtifactId) {
    rusqlite::Connection::open(st.home().db_path())
        .unwrap()
        .execute(
            "UPDATE threads SET queue_id = 'q_reports' WHERE artifact_id = ?1",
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
    kept_here(&st, &aid);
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
            Call::Import(aid.as_str().into()),
            Call::Outbox(aid.as_str().into())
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
    assert_eq!(
        host.host().calls(),
        [
            Call::Import(aid.as_str().into()),
            Call::Outbox(aid.as_str().into())
        ],
        "moved once"
    );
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
        [Call::Import(a.clone()), Call::Outbox(a.clone())],
        "no fold yet"
    );
    log_fold(&st, "u_old", "u_new");
    assert_eq!(host.hold(&aid).await.unwrap().0, Held::There);
    let newest = st.fold_newest().unwrap();
    assert_eq!(
        host.host().calls()[2..],
        [
            Call::FoldMark(a.clone()),
            Call::Fold(a.clone(), vec![newest])
        ]
    );
    assert_eq!(own.thread_fold_mark(&aid).unwrap(), newest);
    // Its mark is known now: the next request calls nothing.
    assert_eq!(host.hold(&aid).await.unwrap().0, Held::There);
    assert_eq!(host.host().calls().len(), 4);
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

    async fn carry(&self, aid: &ArtifactId, step: CarryStep) -> Result<Carried> {
        self.op(aid, ThreadOp::Carry { step }).await?.carried()
    }

    async fn ensure_moved(&self, aid: &ArtifactId) -> Result<()> {
        *self.asked.lock().unwrap() += 1;
        let instance = self.instance.lock().unwrap().clone();
        match instance {
            Some(i) => i.move_threads(aid).await,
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
    st.call(move |st| st.begin_threads_move(&id)).await.unwrap();
    let rows = st.export_threads(&aid).unwrap();
    wire.import(&aid, rows).await.unwrap();
    host.move_threads(&aid).await.unwrap();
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
    host.move_threads(&aid).await.unwrap();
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
    kept_here(&st, &aid);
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
    let rows: i64 = rusqlite::Connection::open(st.home().db_path())
        .unwrap()
        .query_row(
            "SELECT COUNT(*) FROM threads WHERE artifact_id = ?1",
            rusqlite::params![aid.as_str()],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(rows, 1, "the instance keeps them");
    assert_eq!(st.threads_move_state(&aid).unwrap(), None, "nothing fenced");
}

/// A clax's host whose ask to move is the instance's own move, which the
/// store refuses for an artifact whose threads it keeps.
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
    async fn carry(&self, aid: &ArtifactId, step: CarryStep) -> Result<Carried> {
        self.0.carry(aid, step).await
    }
    async fn ensure_moved(&self, aid: &ArtifactId) -> Result<()> {
        self.1.move_threads(aid).await
    }
}

#[tokio::test]
async fn the_pass_finishes_a_stopped_move_and_moves_the_artifacts_not_moved() {
    let (_d, st, aid) = instance();
    let (_o, own) = own_store(&st, &aid);
    let fake = FakeThreads::default();
    fake.serve(&aid, own.clone());
    let host = MovingThreads::new(fake, st.clone());
    begun(&st, &aid);
    assert_eq!(pass_over(&host, &st, 10).await, Some(1));
    assert_eq!(st.threads_move_state(&aid).unwrap(), Some(MoveState::Moved));
    assert_eq!(thread_count(&own, &aid), 1);
    assert_eq!(pass_over(&host, &st, 10).await, None, "nothing owed");
    // One not moved is moved by the pass, with no request for it.
    let (_d2, st2, aid2) = instance();
    let (_o2, own2) = own_store(&st2, &aid2);
    let fake2 = FakeThreads::default();
    fake2.serve(&aid2, own2.clone());
    let host2 = MovingThreads::new(fake2, st2.clone());
    assert_eq!(pass_over(&host2, &st2, 10).await, Some(1));
    assert_eq!(
        st2.threads_move_state(&aid2).unwrap(),
        Some(MoveState::Moved)
    );
    assert_eq!(thread_count(&own2, &aid2), 1);
    assert_eq!(pass_over(&host2, &st2, 10).await, None);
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

/// Two live pages of `st`, `/a` with a thread and `/b`, each with a store
/// of its own in `fake` to which its threads moved: `(a, b, thread,
/// directories)`.
async fn two_moved_pages(
    st: &Arc<Store>,
    fake: &FakeThreads,
) -> (ArtifactId, ArtifactId, String, Vec<tempfile::TempDir>) {
    let page = |path: &str| {
        let key = clax_core::live::PageKey {
            origin: "http://localhost:5173".into(),
            path: path.into(),
        };
        let e = st
            .ensure_live_page(&AuditCtx::DAEMON, &key, path, Some(b"<p>page"))
            .unwrap();
        ArtifactId::parse(&e.artifact.id).unwrap()
    };
    let (a, b) = (page("/a"), page("/b"));
    let anchor: clax_core::anchor::Anchor =
        serde_json::from_value(json!({"kind": "artifact", "file": ""})).unwrap();
    let t = st
        .create_thread(
            &AuditCtx::DAEMON,
            &a,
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
    let mut dirs = Vec::new();
    for aid in [&a, &b] {
        let (d, own) = own_store(st, aid);
        fake.serve(aid, own);
        dirs.push(d);
    }
    (a, b, t.id, dirs)
}

/// A re-filed thread between two pages whose threads moved crosses from
/// the one's store to the other's once, whichever step fails and whether
/// the store made it before the failure: the carry that failed leaves the
/// transfer, and the next resumes it.
#[tokio::test]
async fn a_carry_that_fails_at_any_step_resumes_and_the_thread_crosses_once() {
    for step in ["take_out", "take_in", "drop_parcel"] {
        for made in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let st = Arc::new(Store::open(&clax_core::Home::at(dir.path().join("ax"))).unwrap());
            let fake = FakeThreads::default();
            let (a, b, tid, _dirs) = two_moved_pages(&st, &fake).await;
            let host = MovingThreads::new(fake, st.clone());
            for aid in [&a, &b] {
                begun(&st, aid);
                drop(host.hold(aid).await.unwrap());
            }
            st.refile_threads(
                &AuditCtx::DAEMON,
                &[(
                    b.to_string(),
                    clax_store::site::Refile {
                        thread_id: tid.clone(),
                        live_path: None,
                        route: None,
                    },
                )],
                &clax_store::site::MoveBy {
                    by: "viewer:u_x".into(),
                    kind: clax_store::site::KIND_MOVE,
                    rule_id: None,
                },
                &[],
            )
            .unwrap();
            host.host().carry_faults.lock().unwrap().push((step, made));
            assert!(host.carry_transfers().await.is_err(), "{step} {made}");
            assert!(st.thread_transfer(&tid).unwrap().is_some());
            assert_eq!(host.carry_transfers().await.unwrap(), 1, "{step} {made}");
            assert_eq!(host.carry_transfers().await.unwrap(), 0);
            assert!(st.thread_transfer(&tid).unwrap().is_none());
            let (own_a, own_b) = (
                host.host().store_of(&a).unwrap(),
                host.host().store_of(&b).unwrap(),
            );
            assert_eq!(thread_count(&own_a, &a), 0, "{step} {made}");
            assert_eq!(thread_count(&own_b, &b), 1, "{step} {made}");
            let t = own_b.get_thread(&tid).unwrap().unwrap();
            assert_eq!(t.comments.len(), 1, "{step} {made}");
            assert_eq!(t.artifact_id, b.as_str());
            let facts = st.facts_thread(&tid).unwrap().unwrap();
            assert_eq!(facts.artifact_id, b.as_str(), "{step} {made}");
        }
    }
}

/// Adds a thread with `comments` more comments to `aid` at `st`; its ID.
fn more_thread(st: &Store, aid: &ArtifactId, comments: usize) -> String {
    let anchor: clax_core::anchor::Anchor = serde_json::from_value(json!({
        "kind": "artifact", "file": ""
    }))
    .unwrap();
    let t = st
        .create_thread(
            &AuditCtx::DAEMON,
            aid,
            clax_store::threads::NewThread {
                author_public_id: None,
                version_n: 1,
                anchor,
                author_name: "Alex".into(),
                body: "another".into(),
                clip: None,
                via_page: false,
            },
        )
        .unwrap();
    for n in 0..comments {
        st.add_comment(
            &AuditCtx::DAEMON,
            &t.id,
            clax_store::threads::NewComment {
                author_kind: clax_store::threads::AUTHOR_VIEWER,
                author_name: "Alex".into(),
                author_public_id: None,
                via_session_id: None,
                body: format!("more {n}"),
                via_page: false,
            },
        )
        .unwrap();
    }
    t.id
}

/// Each thread of `aid` at `st` with its comments' bodies, by ID.
fn threads_and_bodies(st: &Store, aid: &ArtifactId) -> Vec<(String, Vec<String>)> {
    let mut out: Vec<(String, Vec<String>)> = st
        .list_threads(aid, true, None, 100)
        .unwrap()
        .0
        .into_iter()
        .map(|t| (t.id, t.comments.into_iter().map(|c| c.body).collect()))
        .collect();
    out.sort();
    out
}

/// A move stopped at any of its steps, by a process that ended there,
/// is resumed by the next process's first request for the artifact, and
/// moves every thread and comment once: stopped after the fence, after
/// the export (its import never made), after the import (its own store
/// holds them, the instance too), between two pages of the instance's
/// summaries, and with every summary written but before the forget.
#[tokio::test]
async fn a_move_stopped_at_any_step_resumes_and_moves_each_thread_once() {
    for stop in ["fence", "export", "import", "summaries", "forget"] {
        let (_d, st, aid) = instance();
        more_thread(&st, &aid, 2);
        more_thread(&st, &aid, 0);
        let before = threads_and_bodies(&st, &aid);
        assert_eq!(before.len(), 3);
        let (_o, own) = own_store(&st, &aid);
        // What the process that stopped made.
        assert_eq!(st.begin_threads_move(&aid).unwrap(), MoveState::Moving);
        if stop != "fence" {
            let rows = st.export_threads(&aid).unwrap();
            if stop != "export" {
                own.import_threads(&aid, &rows).unwrap();
                match stop {
                    "summaries" => assert!(!st.summarise_moving(&aid, 1).unwrap(), "{stop}"),
                    "forget" => while !st.summarise_moving(&aid, 1).unwrap() {},
                    _ => {}
                }
            }
        }
        assert_eq!(
            st.threads_move_state(&aid).unwrap(),
            Some(MoveState::Moving),
            "{stop}"
        );
        assert_eq!(thread_count(&st, &aid), 3, "{stop}: still fenced here");
        // The next process: its first request finishes the move.
        let fake = FakeThreads::default();
        fake.serve(&aid, own.clone());
        let host = MovingThreads::new(fake, st.clone());
        assert_eq!(host.hold(&aid).await.unwrap().0, Held::There, "{stop}");
        assert_eq!(
            st.threads_move_state(&aid).unwrap(),
            Some(MoveState::Moved),
            "{stop}"
        );
        assert_eq!(
            thread_count(&st, &aid),
            0,
            "{stop}: the instance forgot them"
        );
        assert_eq!(threads_and_bodies(&own, &aid), before, "{stop}: each once");
        for (tid, bodies) in &before {
            let facts = st.facts_thread(tid).unwrap().unwrap();
            assert_eq!(facts.comments.len(), bodies.len(), "{stop}: one summary");
        }
        // Moved again, and asked again: nothing changes.
        host.move_threads(&aid).await.unwrap();
        assert_eq!(host.hold(&aid).await.unwrap().0, Held::There, "{stop}");
        assert_eq!(threads_and_bodies(&own, &aid), before, "{stop}");
    }
}

/// Writes a viewer's comment `body` on thread `tid` at `st`.
fn comment_at(st: &Store, tid: &str, body: &str) {
    st.add_comment(
        &AuditCtx::DAEMON,
        tid,
        clax_store::threads::NewComment {
            author_kind: clax_store::threads::AUTHOR_VIEWER,
            author_name: "Sam".into(),
            author_public_id: None,
            via_session_id: None,
            body: body.into(),
            via_page: false,
        },
    )
    .unwrap();
}

/// Stops a move of `aid` from `st` to `own` after its import, as a
/// process that ended there leaves it, and has `own`, which serves the
/// thread routes from the import on, take a comment on `tid`.
fn stopped_after_import_and_written(st: &Store, own: &Store, aid: &ArtifactId, tid: &str) {
    assert_eq!(st.begin_threads_move(aid).unwrap(), MoveState::Moving);
    own.import_threads(aid, &st.export_threads(aid).unwrap())
        .unwrap();
    comment_at(own, tid, "at the clax");
}

/// A move stopped after its import, whose clax's own store took a write
/// since, finishes at the next request: the store holds this move's rows
/// and is ahead of them, so the import is answered as made, the instance
/// forgets its rows, and the write is kept.
#[tokio::test]
async fn a_move_stopped_after_its_import_finishes_though_the_clax_wrote_since() {
    let (_d, st, aid) = instance();
    let tid = the_thread(&st, &aid);
    let (_o, own) = own_store(&st, &aid);
    stopped_after_import_and_written(&st, &own, &aid, &tid);
    let fake = FakeThreads::default();
    fake.serve(&aid, own.clone());
    let host = MovingThreads::new(fake, st.clone());
    assert_eq!(host.hold(&aid).await.unwrap().0, Held::There);
    assert_eq!(st.threads_move_state(&aid).unwrap(), Some(MoveState::Moved));
    assert_eq!(thread_count(&st, &aid), 0, "the instance forgot them");
    assert_eq!(
        threads_and_bodies(&own, &aid),
        [(tid.clone(), vec!["hello".to_string(), "at the clax".into()])]
    );
    assert_eq!(host.hold(&aid).await.unwrap().0, Held::There);
}

/// A clax's write between its move's import and forget, told to the
/// instance then, waits in the clax's outbox until the move ends and is
/// applied after the instance wrote its own summaries: the instance's
/// summary of the thread and its comments' digests hold the write.
#[tokio::test]
async fn a_clax_write_before_its_moves_forget_reaches_the_instances_summary_after_it() {
    let (_d, st, aid) = instance();
    let tid = the_thread(&st, &aid);
    let (_o, own) = own_store(&st, &aid);
    stopped_after_import_and_written(&st, &own, &aid, &tid);
    let fake = FakeThreads::default();
    fake.serve(&aid, own.clone());
    let host = MovingThreads::new(fake, st.clone());
    host.take_outbox(&aid).await.unwrap();
    assert!(
        !own.clax_outbox(&aid, 10).unwrap().is_empty(),
        "kept while the move is under way"
    );
    assert_eq!(host.hold(&aid).await.unwrap().0, Held::There);
    let facts = st.facts_thread(&tid).unwrap().unwrap();
    assert_eq!(
        facts
            .comments
            .iter()
            .map(|c| c.body.as_str())
            .collect::<Vec<_>>(),
        ["hello", "at the clax"]
    );
    assert!(own.clax_outbox(&aid, 10).unwrap().is_empty(), "taken");
}
