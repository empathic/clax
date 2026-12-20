//! The thread routes over a deployment whose artifacts' threads can move
//! to stores of their own (`clax_http::thread_host`): each route holds its
//! artifact for the request's life (`threads::hold_threads`), so a request
//! never meets a move's fence.

use clax_core::{ArtifactId, CoreError, Result};
use clax_http::thread_host::ThreadHost;
use clax_store::Store;
use clax_store::app_data::Fold;
use clax_store::thread_calls::{HeldThreads, ThreadCall, ThreadWriteCall, WriteDone};
use clax_store::thread_rows::{ClaxOp, ThreadExport};
use clax_testkit::TestServer;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

/// Each artifact's own store, as the Worker's objects hold them, reached
/// in process; an import waits for [`Stores::gate`] when one is set. An
/// artifact given none is given an empty one at its first import, as
/// every clax on the Worker has a shell object.
///
/// While [`Stores::kept`] is set the daemon holds every artifact's threads
/// and moves none, as a local daemon does: a test writes its threads and
/// reads its answers then, and [`begun`] lets moves go on.
#[derive(Default)]
struct Stores {
    stores: Mutex<HashMap<String, Arc<Store>>>,
    imports: Mutex<usize>,
    gate: Mutex<Option<tokio::sync::oneshot::Receiver<()>>>,
    kept: std::sync::atomic::AtomicBool,
    dirs: Mutex<Vec<tempfile::TempDir>>,
    /// The next typed write is made, and its answer lost on the way back.
    lose_answer: std::sync::atomic::AtomicBool,
    /// The instance's database, when set: each import records how many
    /// re-filed threads' transfers it holds then
    /// ([`Stores::transfers_at_import`]).
    instance_db: Mutex<Option<std::path::PathBuf>>,
    transfers_at_import: Mutex<Vec<i64>>,
}

impl Stores {
    /// Stores whose daemon holds every artifact's threads until [`begun`].
    fn kept() -> Arc<Stores> {
        let s = Stores::default();
        s.kept.store(true, std::sync::atomic::Ordering::SeqCst);
        Arc::new(s)
    }

    fn store_of(&self, aid: &ArtifactId) -> Result<Arc<Store>> {
        self.stores
            .lock()
            .unwrap()
            .get(aid.as_str())
            .cloned()
            .ok_or(CoreError::NotFound)
    }

    /// `aid`'s own store, an empty one made when it has none.
    fn store_or_new(&self, aid: &ArtifactId) -> Arc<Store> {
        if let Ok(st) = self.store_of(aid) {
            return st;
        }
        let dir = tempfile::tempdir().unwrap();
        let own = Arc::new(Store::open(&clax_core::Home::at(dir.path().join("ax"))).unwrap());
        self.dirs.lock().unwrap().push(dir);
        self.stores
            .lock()
            .unwrap()
            .entry(aid.as_str().to_string())
            .or_insert(own)
            .clone()
    }
}

#[async_trait::async_trait]
impl ThreadHost for Stores {
    fn held_here(&self) -> bool {
        self.kept.load(std::sync::atomic::Ordering::SeqCst)
    }

    async fn import(&self, aid: &ArtifactId, rows: ThreadExport) -> Result<()> {
        *self.imports.lock().unwrap() += 1;
        let db = self.instance_db.lock().unwrap().clone();
        if let Some(db) = db {
            let n: i64 = rusqlite::Connection::open(db)
                .unwrap()
                .query_row("SELECT COUNT(*) FROM thread_transfers", [], |r| r.get(0))
                .unwrap();
            self.transfers_at_import.lock().unwrap().push(n);
        }
        let gate = self.gate.lock().unwrap().take();
        if let Some(g) = gate {
            let _ = g.await;
        }
        let id = aid.clone();
        self.store_or_new(aid)
            .call(move |st| clax_http::thread_host::import_into(st, &id, &rows))
            .await
    }

    async fn fold_mark(&self, aid: &ArtifactId) -> Result<i64> {
        let id = aid.clone();
        self.store_of(aid)?
            .call(move |st| st.thread_fold_mark(&id))
            .await
    }

    async fn fold(&self, aid: &ArtifactId, folds: Vec<Fold>) -> Result<i64> {
        let id = aid.clone();
        self.store_of(aid)?
            .call(move |st| st.fold_threads(&id, &folds))
            .await
    }

    async fn hand(&self, aid: &ArtifactId, ops: Vec<ClaxOp>) -> Result<usize> {
        let id = aid.clone();
        self.store_of(aid)?
            .call(move |st| st.apply_thread_ops(&id, &ops))
            .await
    }

    async fn outbox(&self, aid: &ArtifactId, limit: usize) -> Result<Vec<ClaxOp>> {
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
        // Over the wire, as JSON.
        let call: ThreadCall =
            serde_json::from_value(serde_json::to_value(&call).unwrap()).unwrap();
        let id = aid.clone();
        let held = self
            .store_of(aid)?
            .call(move |st| st.serve_thread_call(&id, &call))
            .await?;
        Ok(serde_json::from_value(serde_json::to_value(&held).unwrap()).unwrap())
    }

    async fn carry(
        &self,
        aid: &ArtifactId,
        step: clax_store::thread_transfer::CarryStep,
    ) -> Result<clax_store::thread_transfer::Carried> {
        use clax_http::thread_host::{ThreadOp, ThreadReply, serve_async};
        // Over the wire, as JSON, both ways.
        let op: ThreadOp =
            serde_json::from_value(serde_json::to_value(ThreadOp::Carry { step }).unwrap())
                .unwrap();
        let reply = serve_async(self.store_of(aid)?, aid.clone(), op).await?;
        let reply: ThreadReply =
            serde_json::from_value(serde_json::to_value(&reply).unwrap()).unwrap();
        reply.carried()
    }

    async fn clip(&self, aid: &ArtifactId, tid: &str) -> Result<Option<Vec<u8>>> {
        use clax_http::thread_host::{ThreadOp, ThreadReply, serve_async};
        // Over the wire, as JSON, both ways.
        let op = ThreadOp::Clip {
            thread_id: tid.to_string(),
        };
        let op: ThreadOp = serde_json::from_value(serde_json::to_value(op).unwrap()).unwrap();
        let reply = serve_async(self.store_of(aid)?, aid.clone(), op).await?;
        let reply: ThreadReply =
            serde_json::from_value(serde_json::to_value(&reply).unwrap()).unwrap();
        reply.clip()
    }

    async fn write(&self, aid: &ArtifactId, call: ThreadWriteCall) -> Result<WriteDone> {
        use clax_http::thread_host::{ThreadOp, ThreadReply, serve_async};
        // Over the wire, as JSON, both ways.
        let op: ThreadOp = serde_json::from_value(
            serde_json::to_value(ThreadOp::Write {
                call: Box::new(call),
            })
            .unwrap(),
        )
        .unwrap();
        let reply = serve_async(self.store_of(aid)?, aid.clone(), op).await?;
        if self
            .lose_answer
            .swap(false, std::sync::atomic::Ordering::SeqCst)
        {
            return Err(CoreError::TaskFailed);
        }
        let reply: ThreadReply =
            serde_json::from_value(serde_json::to_value(&reply).unwrap()).unwrap();
        reply.written()
    }
}

/// A daemon whose threads can move through `stores`, with an artifact
/// published by an agent's session and a thread on it, not sent (a sent
/// one's feedback rows refuse the move): `(server, session, artifact, thread, the artifact's own
/// store's directory)`.
async fn moving(stores: Arc<Stores>) -> (TestServer, String, String, String, tempfile::TempDir) {
    let host = stores.clone();
    let ts = TestServer::spawn_with(move |s| s.set_thread_host(host)).await;
    let sid = ts.register_session("claude", "h1").await["id"]
        .as_str()
        .unwrap()
        .to_string();
    let a = ts
        .publish_as(&sid, "Moving", "<main><h2>Hi</h2></main>")
        .await;
    let aid = a["artifact"]["id"].as_str().unwrap().to_string();
    let tid = ts.thread(&aid, 1, "Make it blue.").await["id"]
        .as_str()
        .unwrap()
        .to_string();
    let id = ArtifactId::parse(&aid).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let own = Arc::new(Store::open(&clax_core::Home::at(dir.path().join("ax"))).unwrap());
    own.import_clax(&ts.store.export_clax(&id).unwrap())
        .unwrap();
    stores.stores.lock().unwrap().insert(aid.clone(), own);
    (ts, sid, aid, tid, dir)
}

/// Begins a move of `aid`'s threads at `st` as one does before it stops:
/// fenced, nothing else (the test writes the fence's row itself), and
/// lets the daemon of `stores` move threads from now on.
fn begun(stores: &Stores, st: &Store, aid: &str) {
    stores
        .kept
        .store(false, std::sync::atomic::Ordering::SeqCst);
    rusqlite::Connection::open(st.home().db_path())
        .unwrap()
        .execute(
            "INSERT INTO threads_moved (artifact_id, state, at) VALUES (?1, 'moving', 'now')",
            rusqlite::params![aid],
        )
        .unwrap();
}

fn threads_at(st: &Store, aid: &str) -> usize {
    st.list_threads(&ArtifactId::parse(aid).unwrap(), true, None, 100)
        .unwrap()
        .0
        .len()
}

async fn agent_reply(ts: &TestServer, sid: &str, aid: &str, tid: &str) -> reqwest::Response {
    ts.authed(ts.client.post(format!(
        "{}/api/artifacts/{aid}/threads/{tid}/comments",
        ts.base
    )))
    .header("x-clax-session", sid)
    .json(&json!({"body": "On it.", "author_kind": "agent"}))
    .send()
    .await
    .unwrap()
}

async fn list(ts: &TestServer, aid: &str) -> reqwest::Response {
    ts.authed(
        ts.client
            .get(format!("{}/api/artifacts/{aid}/threads", ts.base)),
    )
    .send()
    .await
    .unwrap()
}

/// On a daemon whose store holds every artifact's threads, the routes
/// hold nothing and answer as they always did.
#[tokio::test]
async fn a_local_daemon_holds_its_threads_and_its_routes_answer_as_before() {
    let ts = TestServer::spawn().await;
    let sid = ts.register_session("claude", "h1").await["id"]
        .as_str()
        .unwrap()
        .to_string();
    let a = ts
        .publish_as(&sid, "Here", "<main><h2>Hi</h2></main>")
        .await;
    let aid = a["artifact"]["id"].as_str().unwrap();
    let tid = ts.thread_as_owner(aid, "Make it blue.").await["id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(agent_reply(&ts, &sid, aid, &tid).await.status(), 201);
    let res = list(&ts, aid).await;
    assert_eq!(res.status(), 200);
    let v: Value = res.json().await.unwrap();
    assert_eq!(v["threads"][0]["comments"].as_array().unwrap().len(), 2);
}

/// The first thread request after a move stopped part-way finishes it
/// before it goes on, so it never meets the fence (a write there would
/// abort with the store's `threads_moved`); the threads are then their own
/// store's, which a read and a write are handed to.
#[tokio::test]
async fn the_first_thread_request_after_a_stopped_move_finishes_it_and_never_meets_the_fence() {
    let stores = Stores::kept();
    let (ts, sid, aid, tid, _dir) = moving(stores.clone()).await;
    begun(&stores, &ts.store, &aid);
    // Handed to their own store, which answers it as one store does: the
    // thread was never sent, so the reply is guidance.
    let (status, v) = body(agent_reply(&ts, &sid, &aid, &tid).await).await;
    assert_eq!(status, 200, "{v}");
    assert!(v["guidance"].is_string(), "{v}");
    assert_eq!(*stores.imports.lock().unwrap(), 1);
    assert_eq!(threads_at(&ts.store, &aid), 0, "the instance forgot them");
    let own = stores.store_of(&ArtifactId::parse(&aid).unwrap()).unwrap();
    assert_eq!(threads_at(&own, &aid), 1, "their own store holds them");
    assert_eq!(list(&ts, &aid).await.status(), 200, "a read is handed");
    assert_eq!(*stores.imports.lock().unwrap(), 1, "moved once");
}

/// A thread request that arrives while a move runs waits for it, and is
/// answered once the threads moved.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_thread_request_during_a_move_waits_for_it() {
    let stores = Stores::kept();
    let (ts, sid, aid, tid, _dir) = moving(stores.clone()).await;
    let (open, gate) = tokio::sync::oneshot::channel();
    *stores.gate.lock().unwrap() = Some(gate);
    begun(&stores, &ts.store, &aid);
    let ts = Arc::new(ts);
    // The first request finishes the stopped move, and stops at its import.
    let first = {
        let (ts, sid, aid, tid) = (ts.clone(), sid.clone(), aid.clone(), tid.clone());
        tokio::spawn(async move { agent_reply(&ts, &sid, &aid, &tid).await })
    };
    while *stores.imports.lock().unwrap() == 0 && !first.is_finished() {
        tokio::task::yield_now().await;
    }
    assert_eq!(*stores.imports.lock().unwrap(), 1, "the move is under way");
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let second = {
        let (ts, aid) = (ts.clone(), aid.clone());
        tokio::spawn(async move {
            let res = list(&ts, &aid).await;
            tx.send(()).unwrap();
            res
        })
    };
    // The second is under way before the move ends: it has not answered.
    tokio::task::yield_now().await;
    assert!(rx.try_recv().is_err(), "it waits for the move");
    assert_eq!(
        threads_at(&ts.store, &aid),
        1,
        "the instance still holds them"
    );
    open.send(()).unwrap();
    assert_eq!(first.await.unwrap().status(), 200, "handed once moved");
    let second = second.await.unwrap();
    assert_eq!(second.status(), 200, "answered from their own store");
    assert_eq!(*stores.imports.lock().unwrap(), 1, "moved once");
}

/// Gives `aid` an own store that keeps its clips in the instance's content
/// store, as the Worker's thread stores share the deployment's: a clip
/// written before the move is read there after it.
fn sharing_content(ts: &TestServer, stores: &Stores, aid: &str, dir: &tempfile::TempDir) {
    let id = ArtifactId::parse(aid).unwrap();
    let home = clax_core::Home::at(dir.path().join("shared"));
    home.ensure_dirs().unwrap();
    let conn = rusqlite::Connection::open(home.db_path()).unwrap();
    let clock: Arc<dyn clax_core::working::Clock> = Arc::new(clax_core::working::SystemClock);
    let own = Arc::new(Store::open_on(&home, conn, clock, ts.store.content().clone()).unwrap());
    own.import_clax(&ts.store.export_clax(&id).unwrap())
        .unwrap();
    stores.stores.lock().unwrap().insert(aid.to_string(), own);
}

/// `GET path` with the daemon's token: `(status, bytes)`.
async fn bytes(ts: &TestServer, path: &str) -> (u16, Vec<u8>) {
    let res = ts
        .authed(ts.client.get(format!("{}{path}", ts.base)))
        .send()
        .await
        .unwrap();
    (res.status().as_u16(), res.bytes().await.unwrap().to_vec())
}

/// A moved thread's clip is read by the store that holds the thread, as
/// the caller may see it, and who approves first is weighed from the
/// moved threads' digests at the instance: each answers as before the
/// move, and a thread written after it has its clip read there too.
#[tokio::test]
async fn a_moved_threads_clip_and_who_approves_first_answer_as_before() {
    let stores = Stores::kept();
    let (ts, _sid, aid, tid, dir) = moving(stores.clone()).await;
    sharing_content(&ts, &stores, &aid, &dir);
    let made = ts
        .create_thread(&aid, 1, "Clipped.", Some(clax_testkit::FAKE_PNG))
        .await;
    let (status, v) = body(made).await;
    assert_eq!(status, 201, "{v}");
    let clipped = v["thread"]["id"].as_str().unwrap().to_string();
    let clip = |t: &str| format!("/api/artifacts/{aid}/threads/{t}/clip");
    let firsts = format!("/api/artifacts/{aid}/approves-first?threads={tid},{clipped}");
    let reads = async || {
        (
            bytes(&ts, &clip(&clipped)).await,
            bytes(&ts, &clip(&tid)).await.0,
            as_owner_browser(&ts, reqwest::Method::GET, &firsts, Value::Null).await,
        )
    };
    let before = reads().await;
    assert_eq!(before.0, (200, clax_testkit::FAKE_PNG.to_vec()));
    assert_eq!(before.1, 404, "a thread with no clip");
    assert_eq!(before.2.0, 200, "{:?}", before.2.1);
    begun(&stores, &ts.store, &aid);
    assert_eq!(list(&ts, &aid).await.status(), 200, "the move ends");
    assert_eq!(threads_at(&ts.store, &aid), 0, "moved");
    assert_eq!(reads().await, before);
    let (status, _) = bytes(&ts, &clip("t_none")).await;
    assert_eq!(status, 404);
    let (status, v) = as_owner_browser(
        &ts,
        reqwest::Method::GET,
        &format!("/api/artifacts/{aid}/approves-first?threads=t_none"),
        Value::Null,
    )
    .await;
    assert_eq!(status, 404, "{v}");
    let made = ts
        .create_thread(&aid, 1, "Clipped there.", Some(clax_testkit::FAKE_PNG))
        .await;
    let (status, v) = body(made).await;
    assert_eq!(status, 201, "{v}");
    let there = v["thread"]["id"].as_str().unwrap().to_string();
    assert_eq!(
        bytes(&ts, &clip(&there)).await,
        (200, clax_testkit::FAKE_PNG.to_vec())
    );
}

async fn get(ts: &TestServer, aid: &str, tid: &str) -> reqwest::Response {
    ts.authed(
        ts.client
            .get(format!("{}/api/artifacts/{aid}/threads/{tid}", ts.base)),
    )
    .send()
    .await
    .unwrap()
}

async fn body(res: reqwest::Response) -> (u16, Value) {
    (res.status().as_u16(), res.json().await.unwrap())
}

/// A read of an artifact's threads that moved is answered from their own
/// store, by the instance's view code: the same answer as before the move.
#[tokio::test]
async fn a_read_of_moved_threads_answers_as_one_store_did() {
    let stores = Stores::kept();
    let (ts, _sid, aid, tid, _dir) = moving(stores.clone()).await;
    let owners = ts.thread_as_owner(&aid, "And the title.").await["id"]
        .as_str()
        .unwrap()
        .to_string();
    let other = ts
        .authed(ts.client.post(format!(
            "{}/api/artifacts/{aid}/threads/{owners}/resolve",
            ts.base
        )))
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert!(other.status().is_success(), "{}", other.status());
    let before = (
        body(list(&ts, &aid).await).await,
        body(get(&ts, &aid, &tid).await).await,
        body(get(&ts, &aid, &owners).await).await,
    );
    assert_eq!(before.0.0, 200, "{:?}", before.0.1);
    begun(&stores, &ts.store, &aid);
    let after = (
        body(list(&ts, &aid).await).await,
        body(get(&ts, &aid, &tid).await).await,
        body(get(&ts, &aid, &owners).await).await,
    );
    assert_eq!(threads_at(&ts.store, &aid), 0, "the instance holds none");
    assert_eq!(after, before);
    let (status, v) = body(get(&ts, &aid, "t_none").await).await;
    assert_eq!(status, 404, "{v}");
}

/// The shape of `v`: its keys and the kinds of its values, every value
/// that names an object or a time left out.
fn shape(v: &Value) -> Value {
    match v {
        Value::Object(m) => Value::Object(m.iter().map(|(k, v)| (k.clone(), shape(v))).collect()),
        Value::Array(a) => Value::Array(a.iter().map(shape).collect()),
        Value::String(_) => json!("s"),
        Value::Number(_) => json!(0),
        other => other.clone(),
    }
}

/// Each thread write a viewer makes on `aid`: a new thread, a comment, a
/// resolve, a reopen and a delete; each answer's status and shape.
async fn writes(ts: &TestServer, aid: &str) -> Vec<(u16, Value)> {
    let mut out = Vec::new();
    let (st, v) = body(ts.create_thread(aid, 1, "A new one.", None).await).await;
    let tid = v["thread"]["id"].as_str().unwrap_or_default().to_string();
    out.push((st, shape(&v)));
    for (path, b) in [
        (
            format!("/api/artifacts/{aid}/threads/{tid}/comments"),
            json!({"body": "More."}),
        ),
        (
            format!("/api/artifacts/{aid}/threads/{tid}/resolve"),
            json!({}),
        ),
        (
            format!("/api/artifacts/{aid}/threads/{tid}/reopen"),
            json!({}),
        ),
    ] {
        let res = ts
            .authed(ts.client.post(format!("{}{path}", ts.base)))
            .json(&b)
            .send()
            .await
            .unwrap();
        let (st, v) = body(res).await;
        out.push((st, shape(&v)));
    }
    let del = ts
        .authed(
            ts.client
                .delete(format!("{}/api/artifacts/{aid}/threads/{tid}", ts.base)),
        )
        .send()
        .await
        .unwrap();
    let (st, v) = body(del).await;
    out.push((st, shape(&v)));
    out
}

/// A viewer's thread writes of an artifact whose threads moved are made at
/// their own store, the instance keeping none of their rows, and each is
/// answered as a single store answers it.
#[tokio::test]
async fn a_viewers_writes_of_moved_threads_are_made_there_and_answered_as_before() {
    let stores = Stores::kept();
    let (ts, _sid, aid, tid, _dir) = moving(stores.clone()).await;
    let here = writes(&ts, &aid).await;
    assert!(here.iter().all(|(s, _)| *s < 300), "{here:?}");
    begun(&stores, &ts.store, &aid);
    let there = writes(&ts, &aid).await;
    assert_eq!(there, here);
    assert_eq!(threads_at(&ts.store, &aid), 0, "the instance holds none");
    let own = stores.store_of(&ArtifactId::parse(&aid).unwrap()).unwrap();
    // The first thread; each round deleted its own.
    assert_eq!(threads_at(&own, &aid), 1);
    let (st, v) = body(get(&ts, &aid, &tid).await).await;
    assert_eq!(st, 200, "{v}");
}

/// The bodies session `sid` is handed now (`wait_for_feedback`'s poll).
async fn handed(ts: &TestServer, sid: &str) -> Vec<String> {
    let res = ts
        .authed(ts.client.get(format!(
            "{}/api/sessions/{sid}/feedback?tier=piggyback",
            ts.base
        )))
        .send()
        .await
        .unwrap();
    let (status, v) = body(res).await;
    assert_eq!(status, 200, "{v}");
    v["feedback"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["body"].as_str().unwrap().to_string())
        .collect()
}

/// A send of a moved thread, and a person's later comment on it, reach
/// its agent as at one store: the instance delivers them from the
/// thread's facts and comment digests, and the thread reads as sent.
#[tokio::test]
async fn a_moved_thread_is_sent_and_its_later_comments_delivered_as_at_one_store() {
    let stores = Stores::kept();
    let (ts, sid, aid, tid, _dir) = moving(stores.clone()).await;
    begun(&stores, &ts.store, &aid);
    assert_eq!(list(&ts, &aid).await.status(), 200, "the move ends");
    assert_eq!(threads_at(&ts.store, &aid), 0);
    let sent = ts
        .authed(ts.client.post(format!(
            "{}/api/artifacts/{aid}/threads/{tid}/send",
            ts.base
        )))
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    let (status, v) = body(sent).await;
    assert_eq!(status, 200, "{v}");
    assert_eq!(v["thread"]["sent_to_agent"], true, "{v}");
    assert_eq!(handed(&ts, &sid).await, ["Make it blue."]);
    let more = ts
        .authed(ts.client.post(format!(
            "{}/api/artifacts/{aid}/threads/{tid}/comments",
            ts.base
        )))
        .json(&json!({"body": "And the title."}))
        .send()
        .await
        .unwrap();
    let (status, v) = body(more).await;
    assert_eq!(status, 201, "{v}");
    assert_eq!(handed(&ts, &sid).await, ["And the title."]);
    let (status, v) = body(get(&ts, &aid, &tid).await).await;
    assert_eq!(status, 200, "{v}");
    assert_eq!(v["thread"]["sent_to_agent"], true, "{v}");
}

/// A batch send of a moved thread reaches its agent and reads back with
/// its batch, and the owning session's handoff to nobody releases it, as
/// at one store.
#[tokio::test]
async fn a_moved_thread_is_batch_sent_and_handed_off_as_at_one_store() {
    let stores = Stores::kept();
    let (ts, sid, aid, tid, _dir) = moving(stores.clone()).await;
    begun(&stores, &ts.store, &aid);
    assert_eq!(list(&ts, &aid).await.status(), 200, "the move ends");
    assert_eq!(threads_at(&ts.store, &aid), 0);
    let sent = ts
        .authed(
            ts.client
                .post(format!("{}/api/artifacts/{aid}/threads:send", ts.base)),
        )
        .json(&json!({"thread_ids": [tid], "note": "both"}))
        .send()
        .await
        .unwrap();
    let (status, v) = body(sent).await;
    assert_eq!(status, 200, "{v}");
    assert_eq!(v["sent"], json!([tid]), "{v}");
    assert_eq!(v["threads"][0]["sent_to_agent"], true, "{v}");
    assert_eq!(v["threads"][0]["sends"][0]["note"], "both", "{v}");
    assert_eq!(handed(&ts, &sid).await, ["Make it blue."]);
    let (status, v) = body(get(&ts, &aid, &tid).await).await;
    assert_eq!(status, 200, "{v}");
    assert_eq!(v["thread"]["sends"].as_array().unwrap().len(), 1, "{v}");
    let off = ts
        .authed(ts.client.post(format!(
            "{}/api/sessions/{sid}/threads/{tid}/handoff",
            ts.base
        )))
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    let (status, v) = body(off).await;
    assert_eq!(status, 200, "{v}");
    assert!(v["thread"]["owner"].is_null(), "{v}");
}

/// ClaxBot on a moved artifact passes the host conformance cases with
/// its threads at their own store: its reads, replies and resolves are
/// made there, each journaled once, a crash between a write and its
/// journal entry writes once, and a person revoked between plan and
/// write writes nothing.
#[tokio::test]
async fn claxbot_on_moved_threads_passes_the_bot_host_conformance_suite() {
    use clax_bot::host_conformance::{HostFixture, check_host};
    use clax_core::audit::AuditCtx;
    use clax_store::bot_runs::{NewRun, RequestKind};
    use clax_store::credits::KeySource;
    use clax_store::flags::Flag;
    let stores = Stores::kept();
    let (ts, _sid, aid, inside, _dir) = moving(stores.clone()).await;
    let id_of = |v: &Value| v["id"].as_str().unwrap().to_string();
    let outside = id_of(&ts.thread(&aid, 1, "Not sent to ClaxBot.").await);
    let other = id_of(&ts.publish("Other", &[("index.html", "<p>x</p>")]).await["artifact"]);
    let foreign = id_of(&ts.thread(&other, 1, "Another artifact's.").await);
    let rae = ts.person("Rae").await.public_id;
    let vic = ts.person("Vic").await.public_id;
    begun(&stores, &ts.store, &aid);
    assert_eq!(list(&ts, &aid).await.status(), 200, "the move ends");
    assert_eq!(threads_at(&ts.store, &aid), 0, "moved");
    let st = ts.store.clone();
    let (a, i, r, v) = (aid.clone(), inside.clone(), rae.clone(), vic.clone());
    let (run, brief_run, reader_run, revoked_run) = tokio::task::spawn_blocking(move || {
        let read_only = clax_core::rights::Rights::parse(&json!([
            {"type": "clax-artifacts", "actions": ["read"], "locations": ["*"]},
            {"type": "clax-comments", "actions": ["read"], "locations": ["*"]},
        ]))
        .unwrap();
        st.set_person_rights(&AuditCtx::DAEMON, &r, Some(read_only))
            .unwrap();
        for p in [&r, &v] {
            st.set_flags(&AuditCtx::DAEMON, p, &[(Flag::Claxbot, true)])
                .unwrap();
        }
        let new = |person: &str, request| {
            st.create_run(
                &clax_bot::run::bot_ctx(person),
                NewRun {
                    artifact_id: a.clone(),
                    person: person.to_string(),
                    request,
                    thread_ids: vec![i.clone()],
                    model: "claude-sonnet-5-5".into(),
                    key_source: KeySource::Instance,
                    base_version: 1,
                    agent_grant: None,
                    web: String::new(),
                },
            )
            .unwrap()
        };
        (
            new("*owner", RequestKind::Thread),
            new("*owner", RequestKind::Brief),
            new(&r, RequestKind::Thread),
            new(&v, RequestKind::Thread),
        )
    })
    .await
    .unwrap();
    let st = ts.store.clone();
    let seam: Arc<dyn clax_store::thread_seam::ThreadSeam> =
        Arc::new(clax_http::thread_seam::StateThreads(ts.state.clone()));
    let fixture = HostFixture {
        host: Arc::new(clax_server::bot::ServerHost::new(ts.state.clone())),
        store: ts.store.clone(),
        run,
        brief_run,
        thread_outside_run: outside,
        foreign_thread: foreign,
        reader_run: Some(reader_run),
        revoked_run,
        revoke: Box::new(move |person| {
            st.set_flags(&AuditCtx::DAEMON, person, &[(Flag::Claxbot, false)])
                .unwrap();
        }),
        threads: Some(seam),
    };
    let results = check_host(&fixture).await;
    assert!(results.len() >= 9, "{}", results.len());
    for (name, result) in results {
        result.unwrap_or_else(|e| panic!("{name}: {e}"));
    }
    // The replies are ClaxBot's, in the artifact's own store; the
    // instance holds none of its thread rows.
    assert_eq!(threads_at(&ts.store, &aid), 0);
    let own = stores.store_of(&ArtifactId::parse(&aid).unwrap()).unwrap();
    let t = own.get_thread(&inside).unwrap().unwrap();
    let replies: Vec<&str> = t
        .comments
        .iter()
        .filter(|c| c.author_kind == "agent")
        .map(|c| c.author_name.as_str())
        .collect();
    assert!(!replies.is_empty(), "{t:?}");
    assert!(
        replies.iter().all(|n| n.starts_with("ClaxBot")),
        "{replies:?}"
    );
    assert_eq!(t.status, "resolved");
    let facts = ts.store.facts_thread(&inside).unwrap().unwrap();
    assert_eq!(facts.status, "resolved", "the instance's summary follows");
}

/// The owner's browser at `path`: `(status, body)`.
async fn as_owner_browser(
    ts: &TestServer,
    method: reqwest::Method,
    path: &str,
    b: Value,
) -> (u16, Value) {
    let res = ts
        .client
        .request(method, format!("{}{path}", ts.base))
        .header("cookie", ts.owner_cookie())
        .json(&b)
        .send()
        .await
        .unwrap();
    body(res).await
}

/// A moved thread is sent to ClaxBot from its summary, and a person's
/// comment on it while the run works queues their follow-up, as at one
/// store.
#[tokio::test]
async fn a_moved_thread_goes_to_claxbot_and_a_comment_queues_a_follow_up() {
    use reqwest::Method;
    let stores = Stores::kept();
    let (ts, _sid, aid, tid, _dir) = moving(stores.clone()).await;
    begun(&stores, &ts.store, &aid);
    assert_eq!(list(&ts, &aid).await.status(), 200, "the move ends");
    assert_eq!(threads_at(&ts.store, &aid), 0, "moved");
    let (s, v) = as_owner_browser(
        &ts,
        Method::PUT,
        "/api/admin/provider/key",
        json!({"key": "sk-ant-api03-MOVEDTHREADS-abcd"}),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    let (s, v) = as_owner_browser(
        &ts,
        Method::POST,
        "/api/bot/runs",
        json!({"thread_ids": [tid], "artifact_id": aid}),
    )
    .await;
    assert_eq!(s, 201, "{v}");
    let rid = v["run"]["id"].as_str().unwrap().to_string();
    let (s, v) = as_owner_browser(
        &ts,
        Method::POST,
        &format!("/api/artifacts/{aid}/threads/{tid}/comments"),
        json!({"body": "And the footer."}),
    )
    .await;
    assert_eq!(s, 201, "{v}");
    assert_eq!(v["run"], json!({"id": rid, "queued": true}), "{v}");
    assert_eq!(ts.store.follow_ups(&tid).unwrap(), ["*owner"]);
    assert_eq!(threads_at(&ts.store, &aid), 0, "still moved");
}

/// Posts a comment on live page `url` as viewer `cookie`; answers `(page
/// artifact ID, thread ID)`.
async fn live_comment(ts: &TestServer, cookie: &str, url: &str) -> (String, String) {
    let form = reqwest::multipart::Form::new()
        .text("url", url.to_string())
        .text("title", "Users")
        .text(
            "anchor",
            json!({"kind": "element", "selector": "main", "file": "index.html"}).to_string(),
        )
        .text("body", format!("A note on {url}"))
        .text("pending", "[]")
        .text("snapshot", format!("<!doctype html><p>{url}"));
    let res = ts
        .client
        .post(format!("{}/api/live/threads", ts.base))
        .header("cookie", format!("clax_viewer={cookie}"))
        .multipart(form)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 201, "{url}");
    let v: Value = res.json().await.unwrap();
    (
        v["page"]["artifact_id"].as_str().unwrap().into(),
        v["thread"]["id"].as_str().unwrap().into(),
    )
}

/// Posts a comment on live page `url` as viewer `cookie`, made from pick
/// `pick` when given: `(status, answer)`.
async fn live_post(ts: &TestServer, cookie: &str, url: &str, pick: Option<&str>) -> (u16, Value) {
    let mut form = reqwest::multipart::Form::new()
        .text("url", url.to_string())
        .text("title", "Users")
        .text(
            "anchor",
            json!({"kind": "element", "selector": "main", "file": "index.html"}).to_string(),
        )
        .text("body", format!("A note on {url}"))
        .text("pending", "[]")
        .text("snapshot", format!("<!doctype html><p>{url}"));
    if let Some(p) = pick {
        form = form.text("pick_id", p.to_string());
    }
    let res = ts
        .client
        .post(format!("{}/api/live/threads", ts.base))
        .header("cookie", format!("clax_viewer={cookie}"))
        .multipart(form)
        .send()
        .await
        .unwrap();
    body(res).await
}

/// A comment on a live page whose threads moved is made at the page's own
/// store, through a merge rule's path and from an element pick, and
/// answered as a single store answers it; the same pick sent again finds
/// the thread it made and writes nothing, there as here.
#[tokio::test]
async fn a_comment_on_a_live_page_whose_threads_moved_is_made_there_and_answered_as_at_one_store() {
    const ORIGIN: &str = "http://localhost:5173";
    let stores = Stores::kept();
    let host = stores.clone();
    let ts = TestServer::spawn_with(move |s| s.set_thread_host(host)).await;
    let v = ts.viewer(Some("Ana")).await;
    let (status, rule) = body(
        ts.post_json(
            "/api/live/rules",
            json!({"origin": ORIGIN, "pattern": "/users/:id"}),
        )
        .await,
    )
    .await;
    assert_eq!(status, 201, "{rule}");
    let pick = |n: u8| format!("{n:032x}");
    let at = |n: u32| format!("{ORIGIN}/users/{n}");
    let here = live_post(&ts, &v.cookie, &at(1), Some(&pick(1))).await;
    assert_eq!(here.0, 201, "{}", here.1);
    let here_again = live_post(&ts, &v.cookie, &at(1), Some(&pick(1))).await;
    assert_eq!(here_again.0, 200, "{}", here_again.1);
    assert_eq!(here_again.1["thread"]["id"], here.1["thread"]["id"]);
    let aid = here.1["page"]["artifact_id"].as_str().unwrap().to_string();
    let id = ArtifactId::parse(&aid).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let own = Arc::new(Store::open(&clax_core::Home::at(dir.path().join("ax"))).unwrap());
    own.import_clax(&ts.store.export_clax(&id).unwrap())
        .unwrap();
    stores
        .stores
        .lock()
        .unwrap()
        .insert(aid.clone(), own.clone());
    begun(&stores, &ts.store, &aid);

    // The comment finishes the page's move, then is made at its own store.
    let there = live_post(&ts, &v.cookie, &at(2), Some(&pick(2))).await;
    assert_eq!(there.0, 201, "{}", there.1);
    assert_eq!(*stores.imports.lock().unwrap(), 1);
    assert_eq!(threads_at(&ts.store, &aid), 0, "the instance holds none");
    assert_eq!(threads_at(&own, &aid), 2, "both at the page's own store");
    assert_eq!(there.1["page"]["artifact_id"], json!(aid));
    assert_eq!(there.1["thread"]["page_path"], "/users/2", "{}", there.1);
    assert_eq!(here.1["thread"]["page_path"], "/users/1", "{}", here.1);
    assert_eq!(shape(&there.1), shape(&here.1));
    let tid = there.1["thread"]["id"].as_str().unwrap().to_string();
    assert_eq!(
        own.get_thread(&tid).unwrap().unwrap().comments.len(),
        1,
        "made once"
    );

    let there_again = live_post(&ts, &v.cookie, &at(2), Some(&pick(2))).await;
    assert_eq!(there_again.0, 200, "{}", there_again.1);
    assert_eq!(there_again.1["thread"]["id"], json!(tid));
    assert_eq!(shape(&there_again.1), shape(&here_again.1));
    assert_eq!(threads_at(&own, &aid), 2, "the repeat wrote nothing");
    let mut both = vec![here.1["thread"]["id"].as_str().unwrap().to_string(), tid];
    both.sort();
    assert_eq!(listed(&ts, &aid).await, both);
    drop(dir);
}

/// A publish whose version addresses a moved thread announces the thread
/// as its own store holds it once the link reached it, as a publish at a
/// single store announces it: with the new version among `addressed_in`.
#[tokio::test]
async fn a_publish_addressing_a_moved_thread_announces_it_with_its_link() {
    let stores = Stores::kept();
    let (ts, sid, aid, tid, _dir) = moving(stores.clone()).await;
    begun(&stores, &ts.store, &aid);
    assert_eq!(list(&ts, &aid).await.status(), 200, "the move ends");
    assert_eq!(threads_at(&ts.store, &aid), 0);
    let mut ev = ts.events(&format!("?artifact={aid}&types=thread")).await;
    let res = ts
        .authed(
            ts.client
                .post(format!("{}/api/artifacts/{aid}/versions", ts.base)),
        )
        .header("x-clax-session", &sid)
        .json(&json!({"if_version": 1, "addresses": [tid], "files": {"index.html": {"content": "<main><h2>Blue</h2></main>", "encoding": "utf8"}}}))
        .send()
        .await
        .unwrap();
    let (status, v) = body(res).await;
    assert_eq!(status, 201, "{v}");
    assert_eq!(v["version"]["addresses"], json!([tid]));
    let e = ev.next_named("thread").await;
    assert_eq!(e["thread"]["id"], json!(tid), "{e}");
    assert_eq!(e["thread"]["addressed_in"], json!([2]), "{e}");
    let (status, t) = body(get(&ts, &aid, &tid).await).await;
    assert_eq!(status, 200, "{t}");
    assert_eq!(t["thread"]["addressed_in"], json!([2]), "{t}");
    assert_eq!(threads_at(&ts.store, &aid), 0, "still moved");
}

/// The thread IDs the instance's routes list on `aid`, wherever its
/// threads are held.
async fn listed(ts: &TestServer, aid: &str) -> Vec<String> {
    let (status, v) = body(list(ts, aid).await).await;
    assert_eq!(status, 200, "{v}");
    let mut ids: Vec<String> = v["threads"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["id"].as_str().unwrap().to_string())
        .collect();
    ids.sort();
    ids
}

/// A merge rule over two live pages whose threads moved to their own
/// stores re-files both threads onto the rule's page: each crosses from
/// its page's own store to the instance, which holds the new page's, once,
/// and moves with that page's threads at its first thread request;
/// deleting the rule sends each back to its own page's store, once. The
/// routes list them on the page they are on throughout.
#[tokio::test]
async fn a_merge_and_unmerge_of_live_pages_whose_threads_moved_carries_each_thread_once() {
    const ORIGIN: &str = "http://localhost:5173";
    let stores = Stores::kept();
    let host = stores.clone();
    let ts = TestServer::spawn_with(move |s| s.set_thread_host(host)).await;
    let v = ts.viewer(Some("Ana")).await;
    let (one, t1) = live_comment(&ts, &v.cookie, &format!("{ORIGIN}/users/1")).await;
    let (two, t2) = live_comment(&ts, &v.cookie, &format!("{ORIGIN}/users/2")).await;
    let mut dirs = Vec::new();
    for aid in [&one, &two] {
        let id = ArtifactId::parse(aid).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let own = Arc::new(Store::open(&clax_core::Home::at(dir.path().join("ax"))).unwrap());
        own.import_clax(&ts.store.export_clax(&id).unwrap())
            .unwrap();
        stores.stores.lock().unwrap().insert(aid.clone(), own);
        dirs.push(dir);
        begun(&stores, &ts.store, aid);
    }
    // The first thread request on each finishes its move.
    assert_eq!(listed(&ts, &one).await, vec![t1.clone()]);
    assert_eq!(listed(&ts, &two).await, vec![t2.clone()]);
    assert_eq!(*stores.imports.lock().unwrap(), 2);
    let own = |aid: &str| stores.store_of(&ArtifactId::parse(aid).unwrap()).unwrap();
    assert_eq!(threads_at(&ts.store, &one), 0);
    assert_eq!(threads_at(&own(&one), &one), 1);

    let res = ts
        .post_json(
            "/api/live/rules",
            json!({"origin": ORIGIN, "pattern": "/users/:id"}),
        )
        .await;
    let (status, merged) = body(res).await;
    assert_eq!(status, 201, "{merged}");
    assert_eq!(merged["remaining"], 0, "{merged}");
    let page = merged["page"]["artifact_id"]
        .as_str()
        .unwrap_or_else(|| panic!("{merged}"))
        .to_string();
    let mut both = vec![t1.clone(), t2.clone()];
    both.sort();
    // Carried before the answer: on the instance, which holds the rule's
    // page's threads, and on no page's own store.
    assert_eq!(threads_at(&ts.store, &page), 2);
    assert_eq!(threads_at(&own(&one), &one), 0);
    assert_eq!(threads_at(&own(&two), &two), 0);
    for t in [&t1, &t2] {
        let th = ts.store.get_thread(t).unwrap().unwrap();
        assert_eq!(th.comments.len(), 1, "carried once");
        assert!(ts.store.thread_transfer(t).unwrap().is_none());
    }
    // The first thread request on the rule's page moves its threads to a
    // store of its own, as any clax's.
    assert_eq!(listed(&ts, &page).await, both);
    assert_eq!(threads_at(&ts.store, &page), 0);
    assert_eq!(threads_at(&own(&page), &page), 2);

    let rule = merged["rule"]["id"].as_str().unwrap();
    let res = ts
        .authed(
            ts.client
                .delete(format!("{}/api/live/rules/{rule}", ts.base)),
        )
        .send()
        .await
        .unwrap();
    let (status, back) = body(res).await;
    assert_eq!(status, 200, "{back}");
    assert_eq!(back["remaining"], 0, "{back}");
    // Each back on its own page's store, once.
    assert_eq!(threads_at(&ts.store, &page), 0);
    assert_eq!(threads_at(&own(&page), &page), 0);
    for (aid, t) in [(&one, &t1), (&two, &t2)] {
        assert_eq!(threads_at(&ts.store, aid), 0);
        let st = own(aid);
        assert_eq!(threads_at(&st, aid), 1);
        assert_eq!(st.get_thread(t).unwrap().unwrap().comments.len(), 1);
        assert_eq!(listed(&ts, aid).await, vec![t.clone()]);
        assert!(ts.store.thread_transfer(t).unwrap().is_none());
    }
    drop(dirs);
}

/// A person's comment that names `@agent` on a moved thread, and a new
/// thread that does, are written at the thread's own store and sent at
/// the instance from the `comment.sends` operation that write leaves, each
/// once: the agent is handed them, and a second poll hands nothing.
#[tokio::test]
async fn a_persons_at_agent_on_moved_threads_is_sent_at_the_instance_once() {
    let stores = Stores::kept();
    let (ts, sid, aid, tid, _dir) = moving(stores.clone()).await;
    begun(&stores, &ts.store, &aid);
    assert_eq!(list(&ts, &aid).await.status(), 200, "the move ends");
    assert_eq!(threads_at(&ts.store, &aid), 0);
    let more = ts
        .authed(ts.client.post(format!(
            "{}/api/artifacts/{aid}/threads/{tid}/comments",
            ts.base
        )))
        .json(&json!({"body": "@agent and the title."}))
        .send()
        .await
        .unwrap();
    let (status, v) = body(more).await;
    assert_eq!(status, 201, "{v}");
    let got = handed(&ts, &sid).await;
    assert!(got.iter().any(|b| b == "@agent and the title."), "{got:?}");
    assert!(handed(&ts, &sid).await.is_empty(), "once");
    let (status, v) = body(get(&ts, &aid, &tid).await).await;
    assert_eq!(status, 200, "{v}");
    assert_eq!(v["thread"]["sent_to_agent"], true, "{v}");
    let made = ts.create_thread(&aid, 1, "@agent a new one", None).await;
    let (status, v) = body(made).await;
    assert_eq!(status, 201, "{v}");
    assert_eq!(threads_at(&ts.store, &aid), 0, "made at its own store");
    assert_eq!(handed(&ts, &sid).await, ["@agent a new one"]);
    assert!(handed(&ts, &sid).await.is_empty(), "once");
}

/// The open threads each session owns, by the owner's roster.
async fn owned(ts: &TestServer) -> Vec<Value> {
    let (status, v) = body(ts.get_authed("/api/agents").await).await;
    assert_eq!(status, 200, "{v}");
    v["agents"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|a| a["builtin"] != true)
        .map(|a| a["threads_owned"].clone())
        .collect()
}

/// The roster counts a moved thread its session owns, and the session's
/// end releases it as at one store: the instance's summary loses its
/// owner, and so does the thread at its own store, which reads it so.
#[tokio::test]
async fn a_sessions_end_releases_its_moved_threads_as_at_one_store() {
    let stores = Stores::kept();
    let (ts, sid, aid, tid, _dir) = moving(stores.clone()).await;
    begun(&stores, &ts.store, &aid);
    assert_eq!(list(&ts, &aid).await.status(), 200, "the move ends");
    let sent = ts
        .authed(ts.client.post(format!(
            "{}/api/artifacts/{aid}/threads/{tid}/send",
            ts.base
        )))
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    let (status, v) = body(sent).await;
    assert_eq!(status, 200, "{v}");
    // Its agent's reply makes the session its owner.
    let (status, v) = body(agent_reply(&ts, &sid, &aid, &tid).await).await;
    assert_eq!(status, 201, "{v}");
    let (status, v) = body(get(&ts, &aid, &tid).await).await;
    assert_eq!(status, 200, "{v}");
    assert!(!v["thread"]["owner"].is_null(), "{v}");
    assert_eq!(owned(&ts).await, [json!(1)]);
    ts.end_session(&sid).await;
    assert_eq!(owned(&ts).await, [json!(0)]);
    let (status, v) = body(get(&ts, &aid, &tid).await).await;
    assert_eq!(status, 200, "{v}");
    assert!(v["thread"]["owner"].is_null(), "{v}");
    let own = stores.store_of(&ArtifactId::parse(&aid).unwrap()).unwrap();
    let at_own: Option<String> = rusqlite::Connection::open(own.home().db_path())
        .unwrap()
        .query_row(
            "SELECT target_session_id FROM threads WHERE id = ?1",
            [&tid],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(at_own, None, "its own store hears of the release");
    assert_eq!(threads_at(&ts.store, &aid), 0, "still moved");
}

/// An artifact's delete takes what the instance keeps of its moved
/// threads with it: their summaries and comment digests are gone, and no
/// reader at the instance finds them.
#[tokio::test]
async fn an_artifacts_delete_takes_what_the_instance_keeps_of_its_moved_threads() {
    let stores = Stores::kept();
    let (ts, _sid, aid, tid, _dir) = moving(stores.clone()).await;
    begun(&stores, &ts.store, &aid);
    assert_eq!(list(&ts, &aid).await.status(), 200, "the move ends");
    assert!(ts.store.facts_thread(&tid).unwrap().is_some());
    let res = ts
        .authed(ts.client.delete(format!("{}/api/artifacts/{aid}", ts.base)))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 204);
    assert!(ts.store.facts_thread(&tid).unwrap().is_none());
    let left: i64 = rusqlite::Connection::open(ts.store.home().db_path())
        .unwrap()
        .query_row(
            "SELECT (SELECT COUNT(*) FROM thread_summaries WHERE artifact_id = ?1)
                  + (SELECT COUNT(*) FROM comment_digests WHERE thread_id = ?2)",
            rusqlite::params![aid, tid],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(left, 0);
}

/// A kind of thread write a move may meet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Write {
    Create,
    Comment,
    AgentReply,
    Resolve,
    Reopen,
    Delete,
    Send,
    BatchSend,
    Handoff,
    BotReply,
}

async fn post(ts: &TestServer, path: &str, b: Value) -> (u16, Value) {
    let res = ts
        .authed(ts.client.post(format!("{}{path}", ts.base)))
        .json(&b)
        .send()
        .await
        .unwrap();
    body(res).await
}

/// What write `w` of thread `tid` needs made before the move: the thread
/// sent to the agent of session `sid` for its reply or handoff, resolved
/// for a reopen, given to a ClaxBot run of the owner's for its reply.
async fn before_move(ts: &TestServer, w: Write, aid: &str, tid: &str) {
    if w == Write::BotReply {
        let (st, a, t) = (ts.store.clone(), aid.to_string(), tid.to_string());
        tokio::task::spawn_blocking(move || {
            st.create_run(
                &clax_bot::run::bot_ctx("*owner"),
                clax_store::bot_runs::NewRun {
                    artifact_id: a,
                    person: "*owner".to_string(),
                    request: clax_store::bot_runs::RequestKind::Thread,
                    thread_ids: vec![t],
                    model: "claude-sonnet-5-5".into(),
                    key_source: clax_store::credits::KeySource::Instance,
                    base_version: 1,
                    agent_grant: None,
                    web: String::new(),
                },
            )
            .unwrap()
        })
        .await
        .unwrap();
        return;
    }
    let (path, b) = match w {
        Write::AgentReply | Write::Handoff => (
            format!("/api/artifacts/{aid}/threads/{tid}/send"),
            json!({}),
        ),
        Write::Reopen => (
            format!("/api/artifacts/{aid}/threads/{tid}/resolve"),
            json!({}),
        ),
        _ => return,
    };
    let (status, v) = post(ts, &path, b).await;
    assert_eq!(status, 200, "{w:?}: {v}");
}

/// Makes write `w` on thread `tid` of `aid` (an agent's, as session
/// `sid`): its answer.
async fn make(ts: &TestServer, w: Write, sid: &str, aid: &str, tid: &str) -> (u16, Value) {
    let thread = format!("/api/artifacts/{aid}/threads/{tid}");
    match w {
        Write::Create => body(ts.create_thread(aid, 1, "Raced in.", None).await).await,
        Write::Comment => {
            post(
                ts,
                &format!("{thread}/comments"),
                json!({"body": "Raced in."}),
            )
            .await
        }
        Write::AgentReply => body(agent_reply(ts, sid, aid, tid).await).await,
        Write::Resolve => post(ts, &format!("{thread}/resolve"), json!({})).await,
        Write::Reopen => post(ts, &format!("{thread}/reopen"), json!({})).await,
        Write::Delete => {
            let res = ts
                .authed(ts.client.delete(format!("{}{thread}", ts.base)))
                .send()
                .await
                .unwrap();
            body(res).await
        }
        Write::Send => post(ts, &format!("{thread}/send"), json!({})).await,
        Write::BatchSend => {
            post(
                ts,
                &format!("/api/artifacts/{aid}/threads:send"),
                json!({"thread_ids": [tid]}),
            )
            .await
        }
        Write::Handoff => {
            post(
                ts,
                &format!("/api/sessions/{sid}/threads/{tid}/handoff"),
                json!({}),
            )
            .await
        }
        Write::BotReply => bot_reply(ts, tid).await,
    }
}

/// ClaxBot's reply "On it." on thread `tid` in the run [`before_move`]
/// made, through the server's bot host, journaled: `(200, its value)`, or
/// `(500, the host's error code)`.
async fn bot_reply(ts: &TestServer, tid: &str) -> (u16, Value) {
    use clax_bot::host::{BotHost, OpCtx, args_hash, run_plan};
    const STEP: i64 = 900_000;
    let run = ts.store.runs_for_thread(tid, 1).unwrap().remove(0);
    let driver = clax_store::bot_runs::DriverId::mint();
    ts.store.claim_run(&run.id, &driver, 0).unwrap();
    let host = clax_server::bot::ServerHost::new(ts.state.clone());
    let audit = clax_bot::run::bot_ctx(&run.person);
    let cx = OpCtx::new(&run, &audit, STEP, 1, 0);
    let args = vec![json!(tid), json!("On it.")];
    let plan = match host.plan_write(&cx, "threads.reply", &args).await {
        Ok(p) => p,
        Err(e) => return (500, json!(e.code)),
    };
    let entry = ts
        .store
        .call_entry(
            &run.id,
            &driver,
            STEP,
            1,
            0,
            "threads.reply",
            &args_hash(&json!(args)),
        )
        .unwrap();
    match run_plan(plan, entry).await {
        Ok(v) => (200, v),
        Err(e) => (500, json!(e.code)),
    }
}

/// Bodies of thread `tid`'s comments at `st`.
fn bodies(st: &Store, tid: &str) -> Vec<String> {
    st.get_thread(tid)
        .unwrap()
        .map(|t| t.comments.into_iter().map(|c| c.body).collect())
        .unwrap_or_default()
}

/// Checks that write `w` answered `(status, v)` and was made once, at
/// the artifact's own store `own`.
async fn made_once(
    ts: &TestServer,
    own: &Store,
    w: Write,
    sid: &str,
    aid: &str,
    tid: &str,
    (status, v): (u16, Value),
) {
    assert!(status < 300, "{w:?}: {status} {v}");
    let raced = |b: &Vec<String>| b.iter().filter(|x| *x == "Raced in.").count();
    match w {
        Write::Create => {
            let made: Vec<String> = own
                .list_threads(&ArtifactId::parse(aid).unwrap(), true, None, 100)
                .unwrap()
                .0
                .into_iter()
                .filter(|t| t.comments.first().is_some_and(|c| c.body == "Raced in."))
                .map(|t| t.id)
                .collect();
            assert_eq!(made, [v["thread"]["id"].as_str().unwrap()], "{w:?}");
        }
        Write::Comment => assert_eq!(raced(&bodies(own, tid)), 1, "{w:?}"),
        Write::AgentReply => {
            let b = bodies(own, tid);
            assert_eq!(
                b.iter().filter(|x| *x == "On it.").count(),
                1,
                "{w:?}: {b:?}"
            );
        }
        Write::BotReply => {
            let t = own.get_thread(tid).unwrap().unwrap();
            let replies: Vec<&str> = t
                .comments
                .iter()
                .filter(|c| c.body == "On it.")
                .map(|c| c.author_name.as_str())
                .collect();
            assert_eq!(replies.len(), 1, "{w:?}: {replies:?}");
            assert!(replies[0].starts_with("ClaxBot"), "{w:?}: {replies:?}");
            assert_eq!(v["comment_id"], json!(t.comments[1].id), "{w:?}: {v}");
        }
        Write::Resolve => {
            assert_eq!(own.get_thread(tid).unwrap().unwrap().status, "resolved");
        }
        Write::Reopen => assert_eq!(own.get_thread(tid).unwrap().unwrap().status, "open"),
        Write::Delete => assert!(own.get_thread(tid).unwrap().is_none(), "{w:?}"),
        Write::Send | Write::BatchSend => {
            assert_eq!(handed(ts, sid).await, ["Make it blue."], "{w:?}: delivered");
            assert!(handed(ts, sid).await.is_empty(), "{w:?}: once");
        }
        Write::Handoff => assert!(v["thread"]["owner"].is_null(), "{w:?}: {v}"),
    }
    if w != Write::Delete {
        assert_eq!(bodies(own, tid)[0], "Make it blue.", "{w:?}");
    }
}

/// Each kind of thread write that arrives while its artifact's threads
/// move waits for the move, and is then made once at the threads' own
/// store: none meets the fence, none is lost, none is made twice.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_write_of_each_kind_during_a_move_waits_and_is_made_there_once() {
    for w in [
        Write::Create,
        Write::Comment,
        Write::AgentReply,
        Write::Resolve,
        Write::Reopen,
        Write::Delete,
        Write::Send,
        Write::BatchSend,
        Write::Handoff,
        Write::BotReply,
    ] {
        let stores = Stores::kept();
        let (ts, sid, aid, tid, _dir) = moving(stores.clone()).await;
        before_move(&ts, w, &aid, &tid).await;
        let (open, gate) = tokio::sync::oneshot::channel();
        *stores.gate.lock().unwrap() = Some(gate);
        begun(&stores, &ts.store, &aid);
        let ts = Arc::new(ts);
        // A read finishes the stopped move, and stops at its import.
        let first = {
            let (ts, aid) = (ts.clone(), aid.clone());
            tokio::spawn(async move { list(&ts, &aid).await })
        };
        while *stores.imports.lock().unwrap() == 0 && !first.is_finished() {
            tokio::task::yield_now().await;
        }
        assert_eq!(
            *stores.imports.lock().unwrap(),
            1,
            "{w:?}: the move is under way"
        );
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let write = {
            let (ts, sid, aid, tid) = (ts.clone(), sid.clone(), aid.clone(), tid.clone());
            tokio::spawn(async move {
                let out = make(&ts, w, &sid, &aid, &tid).await;
                tx.send(()).unwrap();
                out
            })
        };
        tokio::task::yield_now().await;
        assert!(rx.try_recv().is_err(), "{w:?}: it waits for the move");
        assert_eq!(threads_at(&ts.store, &aid), 1, "{w:?}: still here");
        open.send(()).unwrap();
        assert_eq!(first.await.unwrap().status(), 200, "{w:?}");
        let out = write.await.unwrap();
        assert_eq!(
            threads_at(&ts.store, &aid),
            0,
            "{w:?}: the instance holds none"
        );
        let own = stores.store_of(&ArtifactId::parse(&aid).unwrap()).unwrap();
        made_once(&ts, &own, w, &sid, &aid, &tid, out).await;
        assert_eq!(*stores.imports.lock().unwrap(), 1, "{w:?}: moved once");
    }
}

/// A comment on a live page that arrives while the page's threads move
/// waits for the move, and is made once at the page's own store.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_live_pages_comment_during_its_move_waits_and_is_made_there_once() {
    const URL: &str = "http://localhost:5173/users";
    let stores = Stores::kept();
    let host = stores.clone();
    let ts = TestServer::spawn_with(move |s| s.set_thread_host(host)).await;
    let v = ts.viewer(Some("Ana")).await;
    let (aid, first_tid) = live_comment(&ts, &v.cookie, URL).await;
    let id = ArtifactId::parse(&aid).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let own = Arc::new(Store::open(&clax_core::Home::at(dir.path().join("ax"))).unwrap());
    own.import_clax(&ts.store.export_clax(&id).unwrap())
        .unwrap();
    stores
        .stores
        .lock()
        .unwrap()
        .insert(aid.clone(), own.clone());
    let (open, gate) = tokio::sync::oneshot::channel();
    *stores.gate.lock().unwrap() = Some(gate);
    begun(&stores, &ts.store, &aid);
    let ts = Arc::new(ts);
    let first = {
        let (ts, aid) = (ts.clone(), aid.clone());
        tokio::spawn(async move { list(&ts, &aid).await })
    };
    while *stores.imports.lock().unwrap() == 0 && !first.is_finished() {
        tokio::task::yield_now().await;
    }
    assert_eq!(*stores.imports.lock().unwrap(), 1, "the move is under way");
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let comment = {
        let (ts, cookie) = (ts.clone(), v.cookie.clone());
        tokio::spawn(async move {
            let out = live_post(&ts, &cookie, URL, Some(&format!("{:032x}", 7))).await;
            tx.send(()).unwrap();
            out
        })
    };
    tokio::task::yield_now().await;
    assert!(rx.try_recv().is_err(), "it waits for the move");
    open.send(()).unwrap();
    assert_eq!(first.await.unwrap().status(), 200);
    let (status, v) = comment.await.unwrap();
    assert_eq!(status, 201, "{v}");
    assert_eq!(threads_at(&ts.store, &aid), 0, "the instance holds none");
    let tid = v["thread"]["id"].as_str().unwrap();
    let mut both = vec![first_tid, tid.to_string()];
    both.sort();
    assert_eq!(listed(&ts, &aid).await, both);
    assert_eq!(bodies(&own, tid), [format!("A note on {URL}")], "made once");
    assert_eq!(*stores.imports.lock().unwrap(), 1, "moved once");
    drop(dir);
}

/// A merge rule made while one of its pages' threads move re-files each
/// page's thread onto the rule's page once: neither is lost nor doubled,
/// wherever its rows are when the move ends.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refiling_during_a_pages_move_carries_each_thread_once() {
    const ORIGIN: &str = "http://localhost:5173";
    let stores = Stores::kept();
    let host = stores.clone();
    let ts = TestServer::spawn_with(move |s| s.set_thread_host(host)).await;
    let v = ts.viewer(Some("Ana")).await;
    let (one, t1) = live_comment(&ts, &v.cookie, &format!("{ORIGIN}/users/1")).await;
    let (two, t2) = live_comment(&ts, &v.cookie, &format!("{ORIGIN}/users/2")).await;
    let mut dirs = Vec::new();
    for aid in [&one, &two] {
        let id = ArtifactId::parse(aid).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let own = Arc::new(Store::open(&clax_core::Home::at(dir.path().join("ax"))).unwrap());
        own.import_clax(&ts.store.export_clax(&id).unwrap())
            .unwrap();
        stores.stores.lock().unwrap().insert(aid.clone(), own);
        dirs.push(dir);
    }
    let (open, gate) = tokio::sync::oneshot::channel();
    *stores.gate.lock().unwrap() = Some(gate);
    begun(&stores, &ts.store, &one);
    let ts = Arc::new(ts);
    let first = {
        let (ts, one) = (ts.clone(), one.clone());
        tokio::spawn(async move { list(&ts, &one).await })
    };
    while *stores.imports.lock().unwrap() == 0 && !first.is_finished() {
        tokio::task::yield_now().await;
    }
    assert_eq!(*stores.imports.lock().unwrap(), 1, "the move is under way");
    let rule = {
        let ts = ts.clone();
        tokio::spawn(async move {
            body(
                ts.post_json(
                    "/api/live/rules",
                    json!({"origin": ORIGIN, "pattern": "/users/:id"}),
                )
                .await,
            )
            .await
        })
    };
    tokio::task::yield_now().await;
    open.send(()).unwrap();
    assert_eq!(first.await.unwrap().status(), 200);
    let (status, merged) = rule.await.unwrap();
    assert_eq!(status, 201, "{merged}");
    let page = merged["page"]["artifact_id"]
        .as_str()
        .unwrap_or_else(|| panic!("{merged}"))
        .to_string();
    let mut both = vec![t1.clone(), t2.clone()];
    both.sort();
    assert_eq!(listed(&ts, &page).await, both, "{merged}");
    for aid in [&one, &two] {
        assert!(listed(&ts, aid).await.is_empty(), "{aid}: re-filed away");
    }
    let held = stores.store_of(&ArtifactId::parse(&page).unwrap()).unwrap();
    for t in [&t1, &t2] {
        assert_eq!(bodies(&held, t).len(), 1, "{t}: once");
        assert!(ts.store.thread_transfer(t).unwrap().is_none());
    }
    drop(dirs);
}

/// A merge rule added, and then deleted, while a move of one of the pages
/// it re-files from stopped part-way (fenced at the instance, no request
/// finishing it) holds those pages before it re-files: the move is
/// finished before any thread of theirs is re-filed (its import finds no
/// transfer written), so the re-filing never meets the move's fence, and
/// each thread is carried once.
#[tokio::test]
async fn a_rule_change_while_a_pages_move_is_stopped_finishes_the_move_first() {
    const ORIGIN: &str = "http://localhost:5173";
    let stores = Stores::kept();
    let host = stores.clone();
    let ts = TestServer::spawn_with(move |s| s.set_thread_host(host)).await;
    let v = ts.viewer(Some("Ana")).await;
    let (one, t1) = live_comment(&ts, &v.cookie, &format!("{ORIGIN}/users/1")).await;
    let (two, t2) = live_comment(&ts, &v.cookie, &format!("{ORIGIN}/users/2")).await;
    let mut dirs = Vec::new();
    for aid in [&one, &two] {
        let id = ArtifactId::parse(aid).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let own = Arc::new(Store::open(&clax_core::Home::at(dir.path().join("ax"))).unwrap());
        own.import_clax(&ts.store.export_clax(&id).unwrap())
            .unwrap();
        stores.stores.lock().unwrap().insert(aid.clone(), own);
        dirs.push(dir);
    }
    let state = |aid: &str| {
        ts.store
            .threads_move_state(&ArtifactId::parse(aid).unwrap())
            .unwrap()
    };
    *stores.instance_db.lock().unwrap() = Some(ts.store.home().db_path());
    begun(&stores, &ts.store, &one);
    let (status, merged) = body(
        ts.post_json(
            "/api/live/rules",
            json!({"origin": ORIGIN, "pattern": "/users/:id"}),
        )
        .await,
    )
    .await;
    assert_eq!(status, 201, "{merged}");
    assert_eq!(merged["remaining"], 0, "{merged}");
    assert_eq!(state(&one), Some(clax_store::thread_rows::MoveState::Moved));
    let seen = stores.transfers_at_import.lock().unwrap().clone();
    assert!(!seen.is_empty() && seen.iter().all(|n| *n == 0), "{seen:?}");
    let page = merged["page"]["artifact_id"]
        .as_str()
        .unwrap_or_else(|| panic!("{merged}"))
        .to_string();
    // On the instance, which holds the rule's page's threads, until a
    // move of that page, which stops part-way now.
    assert_eq!(threads_at(&ts.store, &page), 2);
    begun(&stores, &ts.store, &page);
    let rule = merged["rule"]["id"].as_str().unwrap();
    let res = ts
        .authed(
            ts.client
                .delete(format!("{}/api/live/rules/{rule}", ts.base)),
        )
        .send()
        .await
        .unwrap();
    let (status, back) = body(res).await;
    assert_eq!(status, 200, "{back}");
    assert_eq!(back["remaining"], 0, "{back}");
    assert_eq!(
        state(&page),
        Some(clax_store::thread_rows::MoveState::Moved)
    );
    let later = stores.transfers_at_import.lock().unwrap()[seen.len()..].to_vec();
    assert!(
        !later.is_empty() && later.iter().all(|n| *n == 0),
        "{later:?}"
    );
    for (aid, t) in [(&one, &t1), (&two, &t2)] {
        assert_eq!(listed(&ts, aid).await, vec![t.clone()]);
        let st = stores.store_of(&ArtifactId::parse(aid).unwrap()).unwrap();
        assert_eq!(bodies(&st, t).len(), 1, "{t}: once");
        assert!(ts.store.thread_transfer(t).unwrap().is_none());
    }
    drop(dirs);
}

/// The threads in the shell's bootstrap of `/a/<aid>`, for this
/// machine's browser with no session.
async fn boot_threads(ts: &TestServer, aid: &str) -> Value {
    const OPEN: &str = r#"<script type="application/json" id="clax-boot">"#;
    let html = ts
        .client
        .get(format!("{}/a/{aid}", ts.base))
        .header("cookie", format!("clax_viewer={}", ts.local_browser()))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    let start = html.find(OPEN).expect("a bootstrap block") + OPEN.len();
    let end = start + html[start..].find("</script>").unwrap();
    let boot: Value = serde_json::from_str(&html[start..end]).unwrap();
    boot["threads"].clone()
}

/// The shell's bootstrap of an artifact whose threads moved carries them
/// as it did while the instance held them, read at their own store.
#[tokio::test]
async fn the_shells_bootstrap_carries_threads_that_moved() {
    let web = tempfile::tempdir().unwrap();
    std::fs::write(
        web.path().join("artifact.html"),
        include_str!("../../../web/shell/artifact.html"),
    )
    .unwrap();
    let stores = Stores::kept();
    let host = stores.clone();
    let tree = Arc::new(clax_core::embedded::DiskTree::new(web.path()));
    let ts = TestServer::spawn_with(move |s| {
        s.set_thread_host(host);
        s.web = tree;
    })
    .await;
    let a = ts
        .publish("Booted", &[("index.html", "<main>Hi</main>")])
        .await;
    let aid = a["artifact"]["id"].as_str().unwrap().to_string();
    let tid = ts.thread(&aid, 1, "Make it blue.").await["id"]
        .as_str()
        .unwrap()
        .to_string();
    let id = ArtifactId::parse(&aid).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let own = Arc::new(Store::open(&clax_core::Home::at(dir.path().join("ax"))).unwrap());
    own.import_clax(&ts.store.export_clax(&id).unwrap())
        .unwrap();
    stores.stores.lock().unwrap().insert(aid.clone(), own);
    let before = boot_threads(&ts, &aid).await;
    assert_eq!(before.as_array().map(Vec::len), Some(1), "{before}");
    begun(&stores, &ts.store, &aid);
    assert_eq!(list(&ts, &aid).await.status(), 200);
    assert_eq!(threads_at(&ts.store, &aid), 0, "moved");
    let after = boot_threads(&ts, &aid).await;
    assert_eq!(after[0]["id"], json!(tid), "{after}");
    assert_eq!(after, before);
}

/// The app's queue owner on `ts`: its event stream (kept open while the
/// owner is) and its token.
async fn jobs_owner(ts: &TestServer) -> (clax_testkit::EventReader, String) {
    let res = ts
        .authed(ts.client.get(format!("{}/api/stream", ts.base)))
        .send()
        .await
        .unwrap();
    let mut events = clax_testkit::EventReader::from_response(res);
    let stream = events.next_named("ready").await["stream"]
        .as_str()
        .unwrap()
        .to_string();
    let (status, v) = post(
        ts,
        "/api/jobs/owner",
        json!({"client": "app", "stream": stream}),
    )
    .await;
    assert_eq!(status, 200, "{v}");
    (events, v["owner"].as_str().unwrap().to_string())
}

/// `method` on job path `path` as queue owner `token`.
async fn job_call(
    ts: &TestServer,
    token: &str,
    method: reqwest::Method,
    path: &str,
    b: Value,
) -> (u16, Value) {
    let res = ts
        .authed(ts.client.request(method, format!("{}{path}", ts.base)))
        .header("x-clax-jobs-owner", token)
        .json(&b)
        .send()
        .await
        .unwrap();
    body(res).await
}

/// A job's reply step on an artifact whose threads moved replies and
/// resolves at their own store, from the session that published the
/// job's version, and commits once; a step whose reply was made but whose
/// answer was lost, sent again, finds that reply and makes no other.
#[tokio::test]
async fn a_jobs_reply_step_on_moved_threads_is_made_there_once() {
    use reqwest::Method;
    let stores = Stores::kept();
    let (ts, sid, aid, tid, _dir) = moving(stores.clone()).await;
    ts.send_thread(&aid, &tid).await;
    let (_events, token) = jobs_owner(&ts).await;
    let (status, v) = job_call(
        &ts,
        &token,
        Method::POST,
        "/api/jobs",
        json!({"id": "j1", "client": "app", "kind": "change", "artifact_id": aid,
            "title": "Green", "input": {"request": "green"}}),
    )
    .await;
    assert_eq!(status, 201, "{v}");
    let (status, v) = job_call(
        &ts,
        &token,
        Method::PATCH,
        "/api/jobs/j1",
        json!({"if_rev": 1, "state": "running"}),
    )
    .await;
    assert_eq!(status, 200, "{v}");
    let (status, v) = job_call(
        &ts,
        &token,
        Method::POST,
        "/api/jobs/j1/steps/publish:1",
        json!({"publish": {"artifact_id": aid, "base": 1, "session_id": sid,
            "request": {"contract": "clax@1.0", "title": "Green",
                "files": {"index.html": {"content": "<main><h2>Green</h2></main>", "encoding": "utf8"}}}}}),
    )
    .await;
    assert_eq!(status, 200, "{v}");
    begun(&stores, &ts.store, &aid);
    assert_eq!(list(&ts, &aid).await.status(), 200, "the move ends");
    assert_eq!(threads_at(&ts.store, &aid), 0, "moved");
    let own = stores.store_of(&ArtifactId::parse(&aid).unwrap()).unwrap();
    let reply = json!({"reply": {"threads": [tid], "body": "Made it green.", "resolve": true},
        "state": "done"});

    // The reply is made there; its answer is lost before the step commits.
    stores
        .lose_answer
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let (status, v) = job_call(
        &ts,
        &token,
        Method::POST,
        "/api/jobs/j1/steps/reply:0",
        reply.clone(),
    )
    .await;
    assert!(status >= 400, "{status} {v}");
    let replies = |st: &Store| {
        bodies(st, &tid)
            .into_iter()
            .filter(|b| b == "Made it green.")
            .count()
    };
    assert_eq!(replies(&own), 1, "made before the answer was lost");
    assert_eq!(own.get_thread(&tid).unwrap().unwrap().status, "open");

    let mut ev = ts
        .events(&format!("?artifact={aid}&types=comment,thread"))
        .await;
    let (status, v) = job_call(
        &ts,
        &token,
        Method::POST,
        "/api/jobs/j1/steps/reply:0",
        reply.clone(),
    )
    .await;
    assert_eq!(status, 200, "{v}");
    assert_eq!(v["replayed"], json!(false), "{v}");
    assert_eq!(v["job"]["job"]["state"], "done", "{v}");
    assert_eq!(replies(&own), 1, "the reply made once");
    let t = own.get_thread(&tid).unwrap().unwrap();
    assert_eq!(t.status, "resolved");
    let agent: Vec<&str> = t
        .comments
        .iter()
        .filter(|c| c.author_kind == "agent")
        .map(|c| c.author_name.as_str())
        .collect();
    assert_eq!(agent, ["claude"], "from the publishing session");
    let e = ev.next_named("comment").await;
    assert_eq!(e["comment"]["body"], "Made it green.", "{e}");
    let mut e = ev.next_named("thread").await;
    while e["thread"]["status"] != "resolved" {
        assert_eq!(e["thread"]["id"], json!(tid), "{e}");
        e = ev.next_named("thread").await;
    }
    assert_eq!(e["thread"]["id"], json!(tid), "{e}");

    let (status, again) = job_call(
        &ts,
        &token,
        Method::POST,
        "/api/jobs/j1/steps/reply:0",
        reply,
    )
    .await;
    assert_eq!((status, &again["replayed"]), (200, &json!(true)), "{again}");
    assert_eq!(replies(&own), 1, "the replay wrote nothing");
    assert_eq!(threads_at(&ts.store, &aid), 0, "still moved");
    let facts = ts.store.facts_thread(&tid).unwrap().unwrap();
    assert_eq!(facts.status, "resolved", "the instance's summary follows");
}

/// A thread of a live page whose threads moved, re-filed by
/// `POST /api/live/threads/{tid}/move` onto another page whose threads
/// moved, crosses from the one store to the other once, is answered as it
/// is there, and is announced on its new page.
#[tokio::test]
async fn a_thread_moved_between_two_moved_pages_crosses_once_and_is_announced_there() {
    const ORIGIN: &str = "http://localhost:5173";
    let stores = Stores::kept();
    let host = stores.clone();
    let ts = TestServer::spawn_with(move |s| s.set_thread_host(host)).await;
    let v = ts.viewer(Some("Ana")).await;
    let (one, t1) = live_comment(&ts, &v.cookie, &format!("{ORIGIN}/users/1")).await;
    let (two, t2) = live_comment(&ts, &v.cookie, &format!("{ORIGIN}/users/2")).await;
    let mut dirs = Vec::new();
    for aid in [&one, &two] {
        let id = ArtifactId::parse(aid).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let own = Arc::new(Store::open(&clax_core::Home::at(dir.path().join("ax"))).unwrap());
        own.import_clax(&ts.store.export_clax(&id).unwrap())
            .unwrap();
        stores.stores.lock().unwrap().insert(aid.clone(), own);
        dirs.push(dir);
        begun(&stores, &ts.store, aid);
    }
    assert_eq!(listed(&ts, &one).await, vec![t1.clone()]);
    assert_eq!(listed(&ts, &two).await, vec![t2.clone()]);
    let own = |aid: &str| stores.store_of(&ArtifactId::parse(aid).unwrap()).unwrap();
    assert_eq!(threads_at(&ts.store, &one) + threads_at(&ts.store, &two), 0);

    let mut ev = ts.events(&format!("?artifact={two}&types=thread")).await;
    let (status, v) = body(
        ts.post_json(
            &format!("/api/live/threads/{t1}/move"),
            json!({"page_url": format!("{ORIGIN}/users/2")}),
        )
        .await,
    )
    .await;
    assert_eq!(status, 200, "{v}");
    assert_eq!(v["moved"], json!(true), "{v}");
    assert_eq!(v["page"]["artifact_id"], json!(two), "{v}");
    assert_eq!(v["thread"]["id"], json!(t1), "{v}");
    assert_eq!(
        v["thread"]["comments"][0]["body"],
        format!("A note on {ORIGIN}/users/1"),
        "{v}"
    );
    let e = ev.next_named("thread").await;
    assert_eq!(e["thread"]["id"], json!(t1), "{e}");
    assert_eq!(e["artifact_id"], json!(two), "{e}");

    assert_eq!(threads_at(&own(&one), &one), 0);
    assert_eq!(
        own(&two).get_thread(&t1).unwrap().unwrap().comments.len(),
        1,
        "once"
    );
    assert!(ts.store.thread_transfer(&t1).unwrap().is_none());
    let mut both = vec![t1.clone(), t2.clone()];
    both.sort();
    assert_eq!(listed(&ts, &two).await, both);
    assert_eq!(threads_at(&ts.store, &two), 0, "the instance holds none");
    drop(dirs);
}

/// A brief sent again under its key once its artifact's threads moved is
/// answered as before the move: the same artifact, and its brief read at
/// the artifact's own store.
#[tokio::test]
async fn a_brief_repeated_under_its_key_after_its_threads_moved_answers_the_first() {
    let stores = Stores::kept();
    let host = stores.clone();
    let ts = TestServer::spawn_with(move |s| s.set_thread_host(host)).await;
    let post = || async {
        let res = ts
            .client
            .post(format!("{}/api/artifacts:new", ts.base))
            .header("cookie", ts.owner_cookie())
            .header("idempotency-key", "k-moved")
            .json(&json!({"title": "Once", "brief": "A chart of Q3 revenue"}))
            .send()
            .await
            .unwrap();
        body(res).await
    };
    let (status, first) = post().await;
    assert_eq!(status, 201, "{first}");
    let aid = first["artifact"]["id"].as_str().unwrap().to_string();
    let (status, before) = post().await;
    assert_eq!(status, 200, "{before}");
    let id = ArtifactId::parse(&aid).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let own = Arc::new(Store::open(&clax_core::Home::at(dir.path().join("ax"))).unwrap());
    own.import_clax(&ts.store.export_clax(&id).unwrap())
        .unwrap();
    stores.stores.lock().unwrap().insert(aid.clone(), own);
    begun(&stores, &ts.store, &aid);
    assert_eq!(list(&ts, &aid).await.status(), 200, "the move ends");
    assert_eq!(threads_at(&ts.store, &aid), 0, "moved");

    let (status, again) = post().await;
    assert_eq!(status, 200, "{again}");
    assert_eq!(again["artifact"]["id"], json!(aid));
    assert_eq!(again["thread"]["id"], first["thread"]["id"], "{again}");
    assert_eq!(again["thread"], before["thread"], "as before the move");
    assert_eq!(again["url"], first["url"]);
    drop(dir);
}

/// An agent's address of a thread on a live page whose threads moved is
/// pending at the page's own store, and is settled there by the page's
/// next snapshot as at one store: by `POST /api/live/snapshots`, then by a
/// comment's snapshot (`POST /api/live/threads`), each linking the thread
/// to the version it wrote, with the address's source.
#[tokio::test]
async fn a_moved_live_pages_pending_address_is_settled_by_its_next_snapshot() {
    const URL: &str = "http://localhost:5173/users";
    let stores = Stores::kept();
    let host = stores.clone();
    let ts = TestServer::spawn_with(move |s| s.set_thread_host(host)).await;
    let v = ts.viewer(Some("Ana")).await;
    let (aid, tid) = live_comment(&ts, &v.cookie, URL).await;
    let sid = ts.register_session("claude", "pending-moved").await["id"]
        .as_str()
        .unwrap()
        .to_string();
    let res = ts
        .authed(
            ts.client
                .put(format!("{}/api/sessions/{sid}/watches/{aid}", ts.base)),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    ts.send_thread(&aid, &tid).await;
    let id = ArtifactId::parse(&aid).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let own = Arc::new(Store::open(&clax_core::Home::at(dir.path().join("ax"))).unwrap());
    own.import_clax(&ts.store.export_clax(&id).unwrap())
        .unwrap();
    stores
        .stores
        .lock()
        .unwrap()
        .insert(aid.clone(), own.clone());
    begun(&stores, &ts.store, &aid);
    assert_eq!(listed(&ts, &aid).await, vec![tid.clone()], "the move ends");
    assert_eq!(threads_at(&ts.store, &aid), 0, "moved");
    let address = || async {
        let res = ts
            .authed(ts.client.post(format!(
                "{}/api/artifacts/{aid}/threads/{tid}/comments",
                ts.base
            )))
            .header("x-clax-session", &sid)
            .json(&json!({"body": "Fixed", "author_kind": "agent", "addressed": true}))
            .send()
            .await
            .unwrap();
        let (status, v) = body(res).await;
        assert_eq!(status, 201, "{v}");
    };
    let thread = || async {
        let (status, t) = body(get(&ts, &aid, &tid).await).await;
        assert_eq!(status, 200, "{t}");
        t["thread"].clone()
    };

    address().await;
    assert!(!thread().await["addressed_pending"].is_null());
    let form = reqwest::multipart::Form::new()
        .text("url", URL)
        .text("title", "Users")
        .text("pending", json!([tid]).to_string())
        .text("snapshot", "<!doctype html><p>after");
    let res = ts
        .client
        .post(format!("{}/api/live/snapshots", ts.base))
        .header("cookie", format!("clax_viewer={}", v.cookie))
        .multipart(form)
        .send()
        .await
        .unwrap();
    let (status, s) = body(res).await;
    assert_eq!(status, 200, "{s}");
    assert_eq!(s["linked"], json!([tid]), "{s}");
    let n = s["version"].as_u64().unwrap();
    let t = thread().await;
    assert!(t["addressed_pending"].is_null(), "settled: {t}");
    assert_eq!(t["addressed_in"], json!([n]), "{t}");
    let source: String = rusqlite::Connection::open(own.home().db_path())
        .unwrap()
        .query_row(
            "SELECT source FROM version_threads WHERE thread_id = ?1 AND version_n = ?2",
            rusqlite::params![tid, n],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(source, "explicit");

    // Addressed again: a comment's snapshot settles it.
    address().await;
    let mut form = reqwest::multipart::Form::new()
        .text("url", URL)
        .text("title", "Users")
        .text(
            "anchor",
            json!({"kind": "element", "selector": "main", "file": "index.html"}).to_string(),
        )
        .text("body", "And the header.")
        .text("pending", json!([tid]).to_string())
        .text("snapshot", "<!doctype html><p>after again");
    form = form.text("pick_id", format!("{:032x}", 9));
    let res = ts
        .client
        .post(format!("{}/api/live/threads", ts.base))
        .header("cookie", format!("clax_viewer={}", v.cookie))
        .multipart(form)
        .send()
        .await
        .unwrap();
    let (status, c) = body(res).await;
    assert_eq!(status, 201, "{c}");
    let m = c["version"].as_u64().unwrap();
    assert!(m > n, "{c}");
    let t = thread().await;
    assert!(t["addressed_pending"].is_null(), "settled: {t}");
    assert_eq!(t["addressed_in"], json!([n, m]), "{t}");
    assert_eq!(threads_at(&ts.store, &aid), 0, "still moved");
    drop(dir);
}
