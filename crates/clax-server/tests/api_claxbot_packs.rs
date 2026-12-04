//! A clax's packs in ClaxBot's runs (the Pack API reference, sections 8
//! and 9.1; `clax_bot::library`, `clax_server::bot::library`): a thread
//! run on a clax binds each pack of its current version by its hash,
//! holding every operation the pack's library defines; its script calls
//! them, each answered by the pack's library over the artifact's documents
//! as the run's person, journaled and charged; a pack is bound once the
//! version that carries it is current; a run keeps the hash it was bound
//! to; and a library call stopped after its write is executed again
//! without writing twice.

use clax_core::audit::AuditCtx;
use clax_core::working::ManualClock;
use clax_store::bot_runs::{Bindings, CLAX_SURFACE, INNER_CALLS_SEQ};
use clax_testkit::TestServer;
use clax_testkit::cancel_on_data::CancelOnData;
use clax_testkit::fake_messages::{FakeMessages, Turn};
use clax_testkit::packs::{BOARD_HASH, board_files};
use clax_testkit::remotes::json_of;
use reqwest::Method;
use serde_json::{Value, json};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const KEY: &str = "sk-ant-api03-PACKSTESTKEYVALUE-abcd";
const START: &str = "2026-12-01T00:00:00Z";
/// The time a driver is given to become idle; no test comes near it.
const BUDGET: Duration = Duration::from_secs(3600);

/// A daemon on a clock the test moves, its driver ticked by the test,
/// its model `fake`'s, its instance key set.
struct Daemon {
    ts: TestServer,
    clock: Arc<ManualClock>,
    driver: Arc<clax_bot::Driver>,
}

async fn daemon(fake: &FakeMessages) -> Daemon {
    daemon_cancelling(fake, |_| false).await.0
}

/// [`daemon`], its artifact stores behind a [`CancelOnData`] that
/// cancels the run it is armed with at the first operation `matches`
/// takes.
async fn daemon_cancelling(
    fake: &FakeMessages,
    matches: fn(&clax_store::app_data::AppDataOp) -> bool,
) -> (Daemon, Arc<CancelOnData>) {
    let clock = Arc::new(ManualClock::at(START));
    let slot = Arc::new(Mutex::new(None));
    let (kept, held) = (slot.clone(), slot.clone());
    let ts = TestServer::spawn_with_clock_and(clock.clone(), move |state| {
        let cancel = CancelOnData::wrap(state, matches);
        *kept.lock().unwrap() = Some((clax_server::bot::driver(state), cancel));
    })
    .await;
    let (driver, cancel) = held.lock().unwrap().take().expect("a driver");
    configure(&ts, fake).await;
    (Daemon { ts, clock, driver }, cancel)
}

/// The settings of a daemon driving runs against `fake`, and its
/// instance key.
async fn configure(ts: &TestServer, fake: &FakeMessages) {
    ts.store
        .set_bot_settings(
            &AuditCtx::DAEMON,
            &[
                (
                    clax_store::bot_settings::Setting::BaseUrl,
                    Some(json!(fake.base)),
                ),
                // The model script's watchdog runs on real time: its budget
                // is set far past the hang guard.
                (
                    clax_store::bot_settings::Setting::ScriptCpuMs,
                    Some(json!(600_000)),
                ),
            ],
        )
        .unwrap();
    let r = ts
        .client
        .put(format!("{}/api/admin/provider/key", ts.base))
        .header("cookie", ts.owner_cookie())
        .json(&json!({"key": KEY}));
    assert_eq!(r.send().await.unwrap().status(), 200);
}

/// [`daemon`], listening on every address, so people may be connected;
/// its clock is the machine's.
async fn daemon_on_lan(fake: &FakeMessages) -> Daemon {
    let slot = Arc::new(Mutex::new(None));
    let kept = slot.clone();
    let ts = TestServer::spawn_on("0.0.0.0".parse().unwrap(), move |state| {
        *kept.lock().unwrap() = Some(clax_server::bot::driver(state));
    })
    .await;
    let driver = slot.lock().unwrap().take().expect("a driver");
    configure(&ts, fake).await;
    Daemon {
        ts,
        clock: Arc::new(ManualClock::at(START)),
        driver,
    }
}

impl Daemon {
    async fn send(&self, m: Method, path: &str, body: Option<Value>) -> (u16, Value) {
        // ClaxBot's routes as the owner in their browser; the artifact's
        // as the owner's agent.
        let r = self.ts.client.request(m, format!("{}{path}", self.ts.base));
        let mut r = if path.starts_with("/api/bot/") {
            r.header("cookie", self.ts.owner_cookie())
        } else {
            self.ts.authed(r)
        };
        if let Some(b) = body {
            r = r.json(&b);
        }
        json_of(r.send().await.unwrap()).await
    }

    /// The board clax, version 1, its cards and columns seeded: its ID.
    async fn board(&self, lib_edit: Option<(&str, &str)>) -> String {
        let mut files = board_files(&[]);
        if let Some((from, to)) = lib_edit {
            let lib = files["packs/board/lib.js"]["content"].as_str().unwrap();
            files["packs/board/lib.js"]["content"] = json!(lib.replacen(from, to, 1));
        }
        files["index.html"] = json!({"content": "<p>board</p>"});
        let (s, v) = self
            .send(
                Method::POST,
                "/api/artifacts",
                Some(json!({"title": "Board", "files": files})),
            )
            .await;
        assert_eq!(s, 201, "{v}");
        let aid = v["artifact"]["id"].as_str().unwrap().to_string();
        for (path, data) in [
            (
                "cards/c1",
                json!({"title": "Write the spec", "column": "Backlog"}),
            ),
            ("cards/c2", json!({"title": "Review", "column": "Backlog"})),
            ("columns/Backlog", json!({"position": 0})),
            ("columns/Doing", json!({"position": 1, "wip_limit": 2})),
        ] {
            let (s, v) = self
                .send(
                    Method::PUT,
                    &format!("/api/artifacts/{aid}/docs/{path}"),
                    Some(json!({"data": data})),
                )
                .await;
            assert_eq!(s, 200, "{path}: {v}");
        }
        aid
    }

    /// Publishes version `n + 1` of `aid` with `pack.json` edited
    /// (`from` replaced by `to`): the new hash of `board`.
    async fn republish(&self, aid: &str, n: u32, from: &str, to: &str) -> String {
        let mut files = board_files(&[]);
        let manifest = files["packs/board/pack.json"]["content"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(manifest.contains(from), "{manifest}");
        files["packs/board/pack.json"]["content"] = json!(manifest.replacen(from, to, 1));
        files["index.html"] = json!({"content": format!("<p>board {}</p>", n + 1)});
        let (s, v) = self
            .send(
                Method::POST,
                &format!("/api/artifacts/{aid}/versions"),
                Some(json!({"if_version": n, "files": files})),
            )
            .await;
        assert!(s == 200 || s == 201, "{s}: {v}");
        let (_, packs) = self
            .send(Method::GET, &format!("/api/artifacts/{aid}/packs"), None)
            .await;
        packs["packs"][0]["hash"].as_str().unwrap().to_string()
    }

    /// A document of `aid`.
    async fn doc(&self, aid: &str, path: &str) -> Value {
        let (s, v) = self
            .send(
                Method::GET,
                &format!("/api/artifacts/{aid}/docs/{path}"),
                None,
            )
            .await;
        assert_eq!(s, 200, "{v}");
        v["doc"].clone()
    }

    /// A thread on `aid` sent to ClaxBot: the run's ID.
    async fn run_on(&self, aid: &str, version: u32) -> String {
        let tid = self
            .ts
            .thread(aid, version, "Move the spec card to Doing")
            .await["id"]
            .as_str()
            .unwrap()
            .to_string();
        let (s, v) = self
            .send(
                Method::POST,
                "/api/bot/runs",
                Some(json!({"thread_ids": [tid], "artifact_id": aid})),
            )
            .await;
        assert_eq!(s, 201, "{v}");
        v["run"]["id"].as_str().unwrap().to_string()
    }

    fn bindings(&self, rid: &str) -> Bindings {
        let (_, made, _) = self.ts.store.run_with_steps_as_made(rid).unwrap().unwrap();
        made.bindings().unwrap()
    }

    /// The run's view: its steps, with their calls.
    async fn view(&self, rid: &str) -> Value {
        let (s, v) = self
            .send(Method::GET, &format!("/api/bot/runs/{rid}"), None)
            .await;
        assert_eq!(s, 200, "{v}");
        v
    }

    /// Every call of every script step of the run's view.
    async fn calls(&self, rid: &str) -> Vec<Value> {
        let v = self.view(rid).await;
        v["steps"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|s| s["calls"].as_array().cloned().unwrap_or_default())
            .collect()
    }

    /// The script's value of the run's first script step.
    async fn script_value(&self, rid: &str) -> Value {
        let v = self.view(rid).await;
        let step = v["steps"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["kind"] == "script")
            .cloned()
            .unwrap_or_default();
        step["value"].clone()
    }

    fn status(&self, rid: &str) -> String {
        format!("{:?}", self.ts.store.run(rid).unwrap().unwrap().status)
    }

    /// The run's compute rows, script and library: each line and its
    /// number of rows, by line.
    fn compute_lines(&self, rid: &str) -> Vec<(String, usize)> {
        let mut out: std::collections::BTreeMap<String, usize> = Default::default();
        for r in self.ts.store.usage_of_run(rid).unwrap() {
            if r.line == SCRIPT || clax_store::credits::library_pack(&r.line).is_some() {
                *out.entry(r.line).or_default() += 1;
            }
        }
        out.into_iter().collect()
    }

    /// Every library compute row of the run was charged at script
    /// compute's rates, so the run's total is what it was when such rows
    /// were script compute's: each row's credits and cost are those of
    /// its quantity on script compute, and the run's credits are its
    /// rows'.
    fn priced_as_script_compute(&self, rid: &str) {
        use clax_store::credits::row_credits_milli;
        let rate = self.ts.store.rate_of(SCRIPT).unwrap().unwrap();
        let rows = self.ts.store.usage_of_run(rid).unwrap();
        let (mut now, mut before) = (0, 0);
        for r in &rows {
            now += r.credits_milli;
            if clax_store::credits::library_pack(&r.line).is_none() {
                before += r.credits_milli;
                continue;
            }
            assert!(r.qty > 0, "{r:?}");
            assert_eq!(
                (
                    r.unit,
                    r.rate_cost_micro_usd,
                    r.margin_bp,
                    r.fixed_credits_milli
                ),
                (
                    rate.unit,
                    rate.cost_micro_usd,
                    rate.margin_bp,
                    rate.fixed_credits_milli
                ),
                "{r:?}"
            );
            let on_script = row_credits_milli(
                r.qty,
                rate.cost_micro_usd,
                rate.margin_bp,
                rate.fixed_credits_milli,
                rate.credit_price_micro_usd,
                rate.unit.base(),
            )
            .unwrap();
            assert_eq!(r.credits_milli, on_script, "{r:?}");
            before += on_script;
        }
        assert_eq!(now, before);
        let run = self.ts.store.run(rid).unwrap().unwrap();
        assert_eq!(run.credits_milli, now, "{rows:?}");
    }
}

const SCRIPT: &str = clax_store::credits::LINE_SCRIPT_COMPUTE;

fn pack_binding(b: &Bindings) -> Option<&clax_store::bot_runs::StoredBinding> {
    b.all().iter().find(|b| b.surface() == "board")
}

#[tokio::test]
async fn a_run_moves_a_card_through_its_clax_s_pack_journaled_and_charged() {
    let fake = FakeMessages::start(vec![
        Turn::script(
            "tu_1",
            "Move the card",
            "return await clax.board.move(\"c1\", \"Doing\");",
        ),
        Turn::finish("Moved the spec card to Doing."),
    ])
    .await;
    let d = daemon(&fake).await;
    let aid = d.board(None).await;
    let rid = d.run_on(&aid, 1).await;
    // Bound by hash, with every operation of the library.
    let b = d.bindings(&rid);
    let pack = pack_binding(&b).expect("the board pack is bound");
    assert_eq!(pack.hash(), Some(BOARD_HASH));
    assert_eq!(pack.scope()["pack"]["hash"], BOARD_HASH);
    assert_eq!(pack.scope()["pack"]["artifact"], aid.as_str());
    assert_eq!(
        pack.operations().unwrap(),
        ["board.cards", "board.move", "board.columns.list"]
    );
    d.driver.run_until_idle(BUDGET).await;
    assert_eq!(d.status(&rid), "Finished");

    // The card moved, as the run's person; the column's revision rose.
    let c1 = d.doc(&aid, "cards/c1").await;
    assert_eq!(c1["data"]["column"], "Doing", "{c1}");
    assert_eq!(d.doc(&aid, "columns/Doing").await["data"]["revision"], 1);

    // The step shows the pack's call alone, never the library's.
    let calls = d.calls(&rid).await;
    let ops: Vec<&str> = calls.iter().map(|c| c["op"].as_str().unwrap()).collect();
    assert_eq!(ops, ["board.move"], "{calls:?}");
    assert_eq!(calls[0]["ok"], true);

    // The library's inner calls have rows of their own, above the
    // script's places.
    let rows = d.ts.store.bot_calls(&rid, 2).unwrap();
    let outer: Vec<&str> = rows
        .iter()
        .filter(|r| r.seq() < INNER_CALLS_SEQ)
        .map(|r| r.op())
        .collect();
    let inner: Vec<&str> = rows
        .iter()
        .filter(|r| r.seq() >= INNER_CALLS_SEQ && r.op() != "library.trace")
        .map(|r| r.op())
        .collect();
    assert_eq!(outer, ["board.move"]);
    assert_eq!(inner, ["db.get", "db.get", "db.query", "db.batch"]);

    // The model was declared the pack's operations.
    let first = serde_json::to_string(&fake.requests()[0]).unwrap();
    assert!(
        first.contains("move(id: string, to: string): Promise<board.Card>"),
        "{first}"
    );

    // The library's compute is charged beside the script's, on the pack's
    // own line, at script compute's rates, and the run's total is its rows'.
    let lines = d.compute_lines(&rid);
    assert_eq!(
        lines,
        [("library.compute.board".into(), 1), (SCRIPT.into(), 1)],
        "the model script's and the library call's"
    );
    d.priced_as_script_compute(&rid);

    // The person's usage names the pack's line, in script compute's unit.
    let (s, usage) = d.send(Method::GET, "/api/me/usage", None).await;
    assert_eq!(s, 200, "{usage}");
    let line = usage["totals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["line"] == "library.compute.board")
        .cloned()
        .unwrap_or_default();
    assert_eq!(line["label"], "Library compute (board)", "{usage}");
    assert_eq!(line["unit"], "cpu_gb_s", "{usage}");
}

/// A thread run holds every operation the pack's library defines, its
/// writes included, as soon as the version that carries it is published.
#[tokio::test]
async fn a_pack_is_bound_with_all_its_operations_once_its_version_is_published() {
    let fake = FakeMessages::start(vec![Turn::finish("Nothing to do.")]).await;
    let d = daemon(&fake).await;
    let aid = d.board(None).await;
    let rid = d.run_on(&aid, 1).await;
    let b = d.bindings(&rid);
    assert_eq!(
        pack_binding(&b).unwrap().hash(),
        Some(BOARD_HASH),
        "bound at the hash its version carries"
    );
    let clax = b
        .all()
        .iter()
        .find(|b| b.surface() == CLAX_SURFACE)
        .unwrap();
    assert!(
        clax.scope()["packs_left_out"]
            .as_array()
            .is_none_or(Vec::is_empty),
        "{:?}",
        clax.scope()
    );
    d.driver.run_until_idle(BUDGET).await;
    // Its library's reads and its write.
    assert_eq!(
        pack_binding(&b).unwrap().operations().unwrap(),
        ["board.cards", "board.move", "board.columns.list"]
    );
    let first = serde_json::to_string(&fake.requests()[0]).unwrap();
    assert!(first.contains("cards("), "{first}");
    assert!(first.contains("move(id: string, to: string)"), "{first}");
}

#[tokio::test]
async fn a_run_keeps_the_hash_it_was_bound_to_and_a_new_run_takes_the_new() {
    let fake = FakeMessages::start(vec![
        Turn::script("tu_1", "Cards", "return (await clax.board.cards()).length;"),
        Turn::finish("Counted."),
        Turn::script("tu_2", "Cards", "return (await clax.board.cards()).length;"),
        Turn::finish("Counted."),
    ])
    .await;
    let d = daemon(&fake).await;
    let aid = d.board(None).await;
    let old = d.run_on(&aid, 1).await;
    // A version whose library answers no cards, published before the
    // bound run is driven: current at once.
    let mut files = board_files(&[]);
    let lib = files["packs/board/lib.js"]["content"]
        .as_str()
        .unwrap()
        .to_string();
    let from = "return docs.filter((d) => !d.data.archived).map(asCard);";
    assert!(lib.contains(from));
    files["packs/board/lib.js"]["content"] = json!(lib.replacen(from, "return [];", 1));
    files["index.html"] = json!({"content": "<p>board 2</p>"});
    let (s, v) = d
        .send(
            Method::POST,
            &format!("/api/artifacts/{aid}/versions"),
            Some(json!({"if_version": 1, "files": files})),
        )
        .await;
    assert!(s == 200 || s == 201, "{s}: {v}");
    let (_, packs) = d
        .send(Method::GET, &format!("/api/artifacts/{aid}/packs"), None)
        .await;
    let new_hash = packs["packs"][0]["hash"].as_str().unwrap().to_string();
    assert_ne!(new_hash, BOARD_HASH);

    d.driver.run_until_idle(BUDGET).await;
    assert_eq!(
        d.script_value(&old).await,
        2,
        "the bound hash's library ran"
    );
    let new = d.run_on(&aid, 2).await;
    assert_eq!(
        pack_binding(&d.bindings(&new)).unwrap().hash(),
        Some(new_hash.as_str())
    );
    d.driver.run_until_idle(BUDGET).await;
    assert_eq!(d.script_value(&new).await, 0, "the new hash's library ran");
}

/// The library's write lands and its row cannot be kept: the step is
/// executed again, the library's calls answered from their rows and the
/// store's record, and the card moves once.
#[tokio::test]
async fn a_library_call_stopped_after_its_write_is_run_again_and_writes_once() {
    for fault in ["keep", "journal"] {
        let fake = FakeMessages::start(vec![
            Turn::script(
                "tu_1",
                "Move the card",
                "return await clax.board.move(\"c1\", \"Doing\");",
            ),
            Turn::finish("Moved."),
        ])
        .await;
        let d = daemon(&fake).await;
        let aid = d.board(None).await;
        let rid = d.run_on(&aid, 1).await;
        let failed = Arc::new(AtomicBool::new(false));
        let once = failed.clone();
        let hook: clax_store::bot_runs::JournalFault =
            Arc::new(move |e| e.op() == "db.batch" && !once.swap(true, Ordering::SeqCst));
        match fault {
            // The batch's row is journaled with the write; keeping it
            // again fails.
            "keep" => d.ts.store.set_record_fault(Some(hook)),
            // The write lands and its row is not journaled.
            _ => d.ts.store.set_journal_fault(Some(hook)),
        }
        d.driver.run_until_idle(BUDGET).await;
        assert!(failed.load(Ordering::SeqCst), "{fault}");
        // The attempt was dropped; nothing answered the script.
        assert_ne!(d.status(&rid), "Finished", "{fault}");
        let version = d.doc(&aid, "cards/c1").await["version"].clone();
        assert_eq!(d.doc(&aid, "cards/c1").await["data"]["column"], "Doing");
        // The step is executed again once its wait is over.
        // Past the stalled step's backoff (at most a minute).
        d.clock.advance(61);
        d.driver.run_until_idle(BUDGET).await;
        assert_eq!(d.status(&rid), "Finished", "{fault}");
        assert_eq!(
            d.script_value(&rid).await["column"],
            "Doing",
            "{fault}: the call answered"
        );
        let after = d.doc(&aid, "cards/c1").await;
        assert_eq!(
            after["version"], version,
            "{fault}: the card was written once"
        );
    }
}

/// The call's own row and charge cannot be written after its library ran:
/// the step runs again, the library answered from its inner rows, and
/// the card is written once.
#[tokio::test]
async fn a_library_call_whose_own_row_fails_is_run_again_from_its_inner_rows() {
    let fake = FakeMessages::start(vec![
        Turn::script(
            "tu_1",
            "Move the card",
            "return await clax.board.move(\"c1\", \"Doing\");",
        ),
        Turn::finish("Moved."),
    ])
    .await;
    let d = daemon(&fake).await;
    let aid = d.board(None).await;
    let rid = d.run_on(&aid, 1).await;
    let failed = Arc::new(AtomicBool::new(false));
    let once = failed.clone();
    d.ts.store.set_journal_fault(Some(Arc::new(move |e| {
        e.op() == "board.move" && !once.swap(true, Ordering::SeqCst)
    })));
    d.driver.run_until_idle(BUDGET).await;
    assert!(failed.load(Ordering::SeqCst));
    assert_ne!(d.status(&rid), "Finished");
    let landed = d.doc(&aid, "cards/c1").await;
    d.clock.advance(61);
    d.driver.run_until_idle(BUDGET).await;
    assert_eq!(d.status(&rid), "Finished");
    assert_eq!(d.script_value(&rid).await["column"], "Doing");
    assert_eq!(d.doc(&aid, "cards/c1").await["version"], landed["version"]);
}

/// The script step's error of run `rid`, as text (`null` when it
/// returned).
fn script_error(store: &clax_store::Store, rid: &str) -> String {
    let (_, steps) = store.run_with_steps(rid).unwrap().unwrap();
    let script = steps
        .iter()
        .find(|s| s.kind == clax_store::bot_runs::StepKind::Script)
        .expect("a script step");
    script.payload.as_ref().unwrap()["outcome"]["error"].to_string()
}

/// Drops the rows of every library inner call of run `rid`, as a store
/// that lost them would.
fn drop_inner_rows(home: &clax_core::Home, rid: &str) {
    let db = rusqlite::Connection::open(home.db_path()).unwrap();
    db.execute(
        "DELETE FROM bot_calls WHERE run_id = ?1 AND seq >= ?2",
        rusqlite::params![rid, INNER_CALLS_SEQ],
    )
    .unwrap();
}

/// A library call whose batch landed and whose rows were lost, made again:
/// it reads the card at the version its batch wrote, so its batch now has
/// other arguments at the place where the first landed. The replay ends
/// `replay_diverged` there: no `key_reused` refusal is journaled beside the
/// batch that landed, and nothing is written again.
#[tokio::test]
async fn a_library_batch_made_again_with_other_arguments_ends_the_replay() {
    let fake = FakeMessages::start(vec![
        Turn::script(
            "tu_1",
            "Move the card",
            "return await clax.board.move(\"c1\", \"Backlog\");",
        ),
        Turn::finish("Moved."),
    ])
    .await;
    let d = daemon(&fake).await;
    let aid = d.board(None).await;
    let rid = d.run_on(&aid, 1).await;
    let before = d.doc(&aid, "cards/c1").await["version"].clone();
    let failed = Arc::new(AtomicBool::new(false));
    let once = failed.clone();
    d.ts.store.set_journal_fault(Some(Arc::new(move |e| {
        e.op() == "db.batch" && !once.swap(true, Ordering::SeqCst)
    })));
    d.driver.run_until_idle(BUDGET).await;
    assert!(failed.load(Ordering::SeqCst));
    assert_ne!(d.status(&rid), "Finished");
    let landed = d.doc(&aid, "cards/c1").await["version"].clone();
    assert_ne!(landed, before, "the batch landed");
    drop_inner_rows(&d.ts.home, &rid);
    d.clock.advance(61);
    d.driver.run_until_idle(BUDGET).await;
    assert_eq!(d.status(&rid), "Finished");
    let error = script_error(&d.ts.store, &rid);
    assert!(error.contains("replay_diverged"), "{error}");
    let rows = d.ts.store.bot_calls(&rid, 2).unwrap();
    assert!(
        rows.iter()
            .all(|r| r.op() != "db.batch" && r.op() != "board.move"),
        "nothing journaled at the call's or its batch's place: {:?}",
        rows.iter()
            .map(|r| (r.op(), r.result()))
            .collect::<Vec<_>>()
    );
    assert_eq!(
        d.doc(&aid, "cards/c1").await["version"],
        landed,
        "written once"
    );
}

/// A pack's library that writes a variant on the real store is held to
/// the variants' rule (Pack API reference 6.4) as every writer is: an
/// invalid one is refused `invalid`, and nothing is stored.
#[tokio::test]
async fn a_library_s_write_of_an_invalid_variant_is_refused() {
    let fake = FakeMessages::start(vec![
        Turn::script(
            "tu_1",
            "Move the card",
            "try { await clax.board.move(\"c2\", \"Doing\"); return \"moved\"; } \
             catch (e) { return e.code; }",
        ),
        Turn::finish("Done."),
    ])
    .await;
    let d = daemon(&fake).await;
    // The bad write is the move of `c2` alone, so the pack's own cases
    // (which move `c1`) pass at publish.
    let batch = "await clax.db.batch(writes);";
    let bad = "if (id === \"c2\") { await clax.db.batch([{ op: \"set\", collection: \"clax:agents\", \
               id: \"mine\", data: { base: \"board/groomer\", kind: \"task\" } }]); } \
               else { await clax.db.batch(writes); }";
    let aid = d.board(Some((batch, bad))).await;
    // Version 2: the same library, and clax:agents among what it writes.
    let mut files = board_files(&[]);
    let lib = files["packs/board/lib.js"]["content"].as_str().unwrap();
    files["packs/board/lib.js"]["content"] = json!(lib.replacen(batch, bad, 1));
    let manifest = files["packs/board/pack.json"]["content"].as_str().unwrap();
    let from = "\"write\": [\"cards\", \"columns\"]";
    assert!(manifest.contains(from), "{manifest}");
    files["packs/board/pack.json"]["content"] = json!(manifest.replacen(
        from,
        "\"write\": [\"cards\", \"columns\", \"clax:agents\"]",
        1
    ));
    files["index.html"] = json!({"content": "<p>board 2</p>"});
    let (s, v) = d
        .send(
            Method::POST,
            &format!("/api/artifacts/{aid}/versions"),
            Some(json!({"if_version": 1, "files": files})),
        )
        .await;
    assert!(s == 200 || s == 201, "{s}: {v}");
    let rid = d.run_on(&aid, 2).await;
    d.driver.run_until_idle(BUDGET).await;
    // The library's batch was refused by the store's check, as `invalid`.
    let rows = d.ts.store.bot_calls(&rid, 2).unwrap();
    let batch_row = rows
        .iter()
        .find(|r| r.seq() >= INNER_CALLS_SEQ && r.op() == "db.batch")
        .expect("the library's batch");
    assert!(!batch_row.ok());
    assert_eq!(
        batch_row.result()["code"],
        "invalid",
        "{:?}",
        batch_row.result()
    );
    assert!(
        batch_row.result()["message"]
            .as_str()
            .unwrap()
            .contains("unknown_field: /kind: "),
        "{:?}",
        batch_row.result()
    );
    let (s, _) = d
        .send(
            Method::GET,
            &format!("/api/artifacts/{aid}/docs/clax:agents/mine"),
            None,
        )
        .await;
    assert_eq!(s, 404, "nothing stored");
}

/// Every operation of the pack's library is on a thread run's
/// `clax.board`, and each answers.
#[tokio::test]
async fn a_thread_run_holds_every_operation_of_the_library() {
    let fake = FakeMessages::start(vec![
        Turn::script(
            "tu_1",
            "Probe",
            "const out = {keys: Object.keys(clax.board).sort(), t: typeof clax.board.move};\n\
             out.m = (await clax.board.move(\"c1\", \"Doing\")).column;\n\
             out.columns = (await clax.board.columns.list()).length;\n\
             out.cards = (await clax.board.cards()).length;\n\
             return out;",
        ),
        Turn::finish("Done."),
    ])
    .await;
    let d = daemon(&fake).await;
    let aid = d.board(None).await;
    let rid = d.run_on(&aid, 1).await;
    d.driver.run_until_idle(BUDGET).await;
    assert_eq!(
        d.script_value(&rid).await,
        json!({"keys": ["cards", "columns", "move"], "t": "function", "m": "Doing", "columns": 2, "cards": 2})
    );
    assert_eq!(d.doc(&aid, "cards/c1").await["data"]["column"], "Doing");
    let first = serde_json::to_string(&fake.requests()[0]).unwrap();
    assert!(first.contains("move(id: string"), "{first}");
    assert!(first.contains("are this clax's own pack"), "{first}");
}

/// A run bound to a hash whose stored shape a newer published hash moved
/// on (reference 9.4): it reads, and its writes are refused.
#[tokio::test]
async fn a_run_s_hash_whose_data_moved_on_may_not_write() {
    let fake = FakeMessages::start(vec![
        Turn::script(
            "tu_1",
            "Move",
            "const n = (await clax.board.cards()).length;\n\
             try { await clax.board.move(\"c1\", \"Doing\"); return \"moved\"; } \
             catch (e) { return [n, e.code, e.message]; }",
        ),
        Turn::finish("Done."),
    ])
    .await;
    let d = daemon(&fake).await;
    let aid = d.board(None).await;
    let old = d.run_on(&aid, 1).await;
    d.republish(&aid, 1, "\"data\": 1", "\"data\": 2").await;
    d.driver.run_until_idle(BUDGET).await;
    let v = d.script_value(&old).await;
    assert_eq!((&v[0], &v[1]), (&json!(2), &json!("forbidden")), "{v}");
    assert!(
        v[2].as_str().unwrap().contains("pack_data_changed: "),
        "{v}"
    );
    assert_eq!(d.doc(&aid, "cards/c1").await["data"]["column"], "Backlog");
}

/// A run on a clax whose packs all bind is told of none left out, as a
/// run on a page with no pack.
#[tokio::test]
async fn a_run_is_told_of_no_pack_left_out_when_its_packs_all_bind() {
    let fake = FakeMessages::start(vec![Turn::finish("Done."), Turn::finish("Done.")]).await;
    let d = daemon(&fake).await;
    let aid = d.board(None).await;
    d.run_on(&aid, 1).await;
    d.driver.run_until_idle(BUDGET).await;
    let first = serde_json::to_string(&fake.requests()[0]).unwrap();
    assert!(!first.contains("packs that are not in this run"), "{first}");
    // A page with no pack: none of it.
    let plain = d.ts.publish("Notes", &[("index.html", "<p>hi</p>")]).await["artifact"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    d.run_on(&plain, 1).await;
    d.driver.run_until_idle(BUDGET).await;
    let second = serde_json::to_string(&fake.requests()[1]).unwrap();
    assert!(
        !second.contains("packs that are not in this run"),
        "{second}"
    );
}

/// A person whose rights hold no document write gets through the pack
/// exactly what `clax.db` gives them.
#[tokio::test]
async fn a_person_without_document_rights_gets_through_the_pack_what_db_gives_them() {
    use clax_store::flags::Flag;
    let fake = FakeMessages::start(vec![
        Turn::script(
            "tu_1",
            "Probe",
            "const out = {};\n\
             try { out.db_cards = (await clax.db.list(\"cards\")).docs.length; } catch (e) { out.db_cards = e.code; }\n\
             try { out.pk_cards = (await clax.board.cards()).length; } catch (e) { out.pk_cards = e.code; }\n\
             try { await clax.db.batch([{op: \"update\", collection: \"cards\", id: \"c2\", data: {column: \"Doing\"}, if_version: 2}]); out.db_w = \"ok\"; } catch (e) { out.db_w = e.code; }\n\
             try { await clax.board.move(\"c1\", \"Doing\"); out.pk_w = \"ok\"; } catch (e) { out.pk_w = e.code; }\n\
             return out;",
        ),
        Turn::finish("Done."),
    ])
    .await;
    let d = daemon_on_lan(&fake).await;
    let aid = d.board(None).await;
    let tid = d.ts.thread(&aid, 1, "Move it").await["id"]
        .as_str()
        .unwrap()
        .to_string();
    let c = d.ts.connect_person("Pat", "clax:full").await;
    let grant = c.grant_id();
    let pat = d.ts.store.viewer_of_grant(&grant).unwrap().public_id;
    let st = d.ts.store.clone();
    let (g, p) = (grant.clone(), pat.clone());
    tokio::task::spawn_blocking(move || {
        st.set_flags(&AuditCtx::DAEMON, &p, &[(Flag::Claxbot, true)])
            .unwrap();
        let narrow = clax_core::rights::Rights::parse(&json!([
            {"type": "clax-artifacts", "actions": ["read"], "locations": ["*"]},
            {"type": "clax-comments", "actions": ["read", "write", "reply", "send"], "locations": ["*"]},
        ]))
        .unwrap();
        st.narrow_grant(&AuditCtx::DAEMON, &g, Some(narrow)).unwrap();
    })
    .await
    .unwrap();
    let sid = c.register("claude", "pat-1").await["id"]
        .as_str()
        .unwrap()
        .to_string();
    let res = c
        .agent(
            "POST",
            &format!("/api/artifacts/{aid}/threads/{tid}/send"),
            Some(&sid),
            Some(json!({"to": "claxbot"})),
        )
        .await;
    let (s, v) = json_of(res).await;
    assert_eq!(s, 200, "{v}");
    let rid = v["run"]["id"].as_str().unwrap().to_string();
    assert_eq!(d.ts.store.run(&rid).unwrap().unwrap().person, pat);
    d.driver.run_until_idle(BUDGET).await;
    let out = d.script_value(&rid).await;
    assert_eq!(out["db_cards"], out["pk_cards"], "{out}");
    assert_ne!(out["db_w"], "ok", "{out}");
    assert_eq!(out["db_w"], out["pk_w"], "{out}");
    assert_eq!(d.doc(&aid, "cards/c1").await["data"]["column"], "Backlog");
    assert_eq!(d.doc(&aid, "cards/c2").await["data"]["column"], "Backlog");
}

/// A pack whose library calls another's (reference 8.10): `sprints.start`
/// calls `board.move`, the board at the hash the version carries, in the
/// step's one library service, its inner calls journaled one level
/// below the sprints call; the run is bound to both packs, none left out.
/// The sprints clax: the board pack and the sprints pack, which calls
/// `board.move`, both carried by version 1; card `c1` in `Backlog`. Its
/// ID.
async fn sprints_clax(d: &Daemon) -> String {
    let (s, v) = d
        .send(
            Method::POST,
            "/api/artifacts",
            Some(json!({"title": "Sprints", "files": sprints_files(1)})),
        )
        .await;
    assert_eq!(s, 201, "{v}");
    let aid = v["artifact"]["id"].as_str().unwrap().to_string();
    seed_sprints(d, &aid).await;
    let (_, packs) = d
        .send(Method::GET, &format!("/api/artifacts/{aid}/packs"), None)
        .await;
    let hash = |name: &str| {
        packs["packs"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["name"] == name)
            .unwrap()["hash"]
            .clone()
    };
    // The read names what sprints calls, at the hash the version carries.
    let sprints = packs["packs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "sprints")
        .unwrap();
    assert_eq!(
        sprints["depends_on"],
        json!([{"name": "board", "hash": hash("board"), "operations": ["move"]}])
    );
    // Beside what this build knows of its tests.
    assert_eq!(sprints["tests"]["status"], "passed", "{sprints}");
    assert_eq!(sprints["tests"]["binds"], true, "{sprints}");
    aid
}

/// The sprints clax's files, the board pack's `data` at `data`.
fn sprints_files(data: u32) -> Value {
    let mut files = board_files(&[(
        "clax.json",
        Some(r#"{"capabilities": {"db": {}}, "bot": {"packs": ["board", "sprints"]}}"#),
    )]);
    for (path, text) in [
        (
            "packs/sprints/pack.json",
            r#"{"clax_pack": "1.0", "needs": {"db": {"read": ["cards"], "write": []}, "packs": {"board": ["move"]}}}"#,
        ),
        (
            "packs/sprints/surface.d.ts",
            "/** Sprints over the board. */\ndeclare const sprints: {\n  /** Starts a card: moves it to Doing. @write @throws not_found @throws wip_limit */\n  start(id: string): Promise<unknown>;\n};\n",
        ),
        (
            "packs/sprints/lib.js",
            "export async function start(id) {\n  const card = await clax.board.move(id, \"Doing\");\n  return [card.column, (await clax.db.get(\"cards\", id)).data.column];\n}\n",
        ),
    ] {
        files[path] = json!({"content": text});
    }
    let board = files["packs/board/pack.json"]["content"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(board.contains("\"data\": 1"), "{board}");
    files["packs/board/pack.json"] =
        json!({"content": board.replacen("\"data\": 1", &format!("\"data\": {data}"), 1)});
    files["index.html"] = json!({"content": format!("<p>sprints {data}</p>")});
    files
}

/// Card `c1` in `Backlog` and the `Doing` column, among `aid`'s
/// documents.
async fn seed_sprints(d: &Daemon, aid: &str) {
    for (path, data) in [
        ("cards/c1", json!({"title": "Spec", "column": "Backlog"})),
        ("columns/Doing", json!({"position": 1})),
    ] {
        let (s, v) = d
            .send(
                Method::PUT,
                &format!("/api/artifacts/{aid}/docs/{path}"),
                Some(json!({"data": data})),
            )
            .await;
        assert_eq!(s, 200, "{v}");
    }
}

/// A fork of the sprints clax `source`'s version 1, its documents
/// seeded: its ID. The fork carries the source's packs at their hashes.
async fn sprints_fork(d: &Daemon, source: &str) -> String {
    let (s, v) = d
        .send(
            Method::POST,
            &format!("/api/artifacts/{source}/fork"),
            Some(json!({})),
        )
        .await;
    assert_eq!(s, 201, "{v}");
    let fork = v["artifact"]["id"].as_str().unwrap().to_string();
    seed_sprints(d, &fork).await;
    let hashes = |aid: String| async move {
        let (_, packs) = d
            .send(Method::GET, &format!("/api/artifacts/{aid}/packs"), None)
            .await;
        packs["packs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| (p["name"].clone(), p["hash"].clone()))
            .collect::<Vec<_>>()
    };
    assert_eq!(hashes(fork.clone()).await, hashes(source.to_string()).await);
    fork
}

/// The script that starts card `c1`'s sprint: its value, or the refusal's
/// code and message.
const START_C1: &str =
    "try { return await clax.sprints.start(\"c1\"); } catch (e) { return [e.code, e.message]; }";

/// One pack hash on two claxen: a run on the fork calls the dependency
/// under the fork's own versions, after a run on the source read the same
/// tree and the source was deleted.
#[tokio::test]
async fn a_fork_s_run_calls_its_dependency_after_its_source_is_deleted() {
    let fake = FakeMessages::start(vec![
        Turn::script("tu_1", "Start", START_C1),
        Turn::finish("Started."),
        Turn::script("tu_2", "Start", START_C1),
        Turn::finish("Started."),
    ])
    .await;
    let d = daemon(&fake).await;
    let source = sprints_clax(&d).await;
    let fork = sprints_fork(&d, &source).await;
    let first = d.run_on(&source, 1).await;
    d.driver.run_until_idle(BUDGET).await;
    assert_eq!(d.script_value(&first).await, json!(["Doing", "Doing"]));
    let (s, v) = d
        .send(Method::DELETE, &format!("/api/artifacts/{source}"), None)
        .await;
    assert!(s == 200 || s == 204, "{s}: {v}");

    let second = d.run_on(&fork, 1).await;
    d.driver.run_until_idle(BUDGET).await;
    assert_eq!(d.script_value(&second).await, json!(["Doing", "Doing"]));
    assert_eq!(d.doc(&fork, "cards/c1").await["data"]["column"], "Doing");
}

/// A fork whose new version raises its dependency's `data` (reference
/// 9.4): its run bound to the old hashes, which a run on the source read
/// first, may not write through the dependency, as the fork's current
/// version says; the source's own versions do not raise it.
#[tokio::test]
async fn a_fork_raising_a_dependency_s_data_is_judged_by_its_own_versions() {
    let fake = FakeMessages::start(vec![
        Turn::script("tu_1", "Start", START_C1),
        Turn::finish("Started."),
        Turn::script("tu_2", "Start", START_C1),
        Turn::finish("Refused."),
    ])
    .await;
    let d = daemon(&fake).await;
    let source = sprints_clax(&d).await;
    let fork = sprints_fork(&d, &source).await;
    let first = d.run_on(&source, 1).await;
    d.driver.run_until_idle(BUDGET).await;
    assert_eq!(d.script_value(&first).await, json!(["Doing", "Doing"]));

    let old = d.run_on(&fork, 1).await;
    let (s, v) = d
        .send(
            Method::POST,
            &format!("/api/artifacts/{fork}/versions"),
            Some(json!({"if_version": 1, "files": sprints_files(2)})),
        )
        .await;
    assert!(s == 200 || s == 201, "{s}: {v}");
    d.driver.run_until_idle(BUDGET).await;
    let v = d.script_value(&old).await;
    assert_eq!(v[0], "forbidden", "{v}");
    assert!(
        v[1].as_str().unwrap().contains("pack_data_changed: "),
        "{v}"
    );
    assert_eq!(d.doc(&fork, "cards/c1").await["data"]["column"], "Backlog");
}

#[tokio::test]
async fn a_pack_calls_another_pack_s_library_in_a_run() {
    let fake = FakeMessages::start(vec![
        Turn::script(
            "tu_1",
            "Start the sprint",
            "return await clax.sprints.start(\"c1\");",
        ),
        Turn::finish("Started."),
    ])
    .await;
    let d = daemon(&fake).await;
    let aid = sprints_clax(&d).await;
    let rid = d.run_on(&aid, 1).await;
    let b = d.bindings(&rid);
    assert!(
        b.all().iter().any(|b| b.surface() == "sprints"),
        "sprints is bound"
    );
    d.driver.run_until_idle(BUDGET).await;
    assert_eq!(d.status(&rid), "Finished");
    assert_eq!(d.script_value(&rid).await, json!(["Doing", "Doing"]));
    assert_eq!(d.doc(&aid, "cards/c1").await["data"]["column"], "Doing");
    // The sprints call's inner calls, the board's one level below theirs.
    let rows = d.ts.store.bot_calls(&rid, 2).unwrap();
    let inner: Vec<(i64, &str)> = rows
        .iter()
        .filter(|r| r.seq() >= INNER_CALLS_SEQ && r.op() != "library.trace")
        .map(|r| (r.seq(), r.op()))
        .collect();
    let ops: Vec<&str> = inner.iter().map(|(_, op)| *op).collect();
    assert_eq!(
        ops,
        ["board.move", "db.get", "db.get", "db.batch", "db.get"],
        "{inner:?}"
    );
    let outer = rows
        .iter()
        .find(|r| r.op() == "sprints.start")
        .unwrap()
        .seq();
    let at = |path: &[u8]| clax_pack_run::inner_seq(outer, path).unwrap();
    assert_eq!(inner[0].0, at(&[1]));
    assert_eq!(inner[1].0, at(&[1, 1]));
    assert_eq!(inner[3].0, at(&[1, 3]));
    assert_eq!(inner[4].0, at(&[2]));
    // The tree's compute is the outer call's: one row on the sprints
    // line, none on the board's.
    assert_eq!(
        d.compute_lines(&rid),
        [("library.compute.sprints".into(), 1), (SCRIPT.into(), 1)]
    );
    d.priced_as_script_compute(&rid);
    // The step view shows the dependency call with its own inner calls
    // nested beneath it, and the compute on the sprints line.
    let library = library_of(&d.calls(&rid).await, "sprints.start");
    assert_eq!(
        library["calls"],
        json!([
            {"op": "board.move", "ok": true, "calls": [
                {"op": "db.get", "ok": true, "target": "cards/c1"},
                {"op": "db.get", "ok": true, "target": "columns/Doing"},
                {"op": "db.batch", "ok": true, "writes": {"update": 1}},
            ]},
            {"op": "db.get", "ok": true, "target": "cards/c1"},
        ]),
        "{library}"
    );
    assert_eq!(library["compute"]["line"], "library.compute.sprints");
}

/// The `library` of the call of `op` among a step view's `calls`.
fn library_of(calls: &[Value], op: &str) -> Value {
    calls
        .iter()
        .find(|c| c["op"] == op)
        .unwrap_or_else(|| panic!("no call of {op}: {calls:?}"))["library"]
        .clone()
}

/// What the board's `move("c1", "Doing")` did, as the run's person sees
/// it: its four inner calls, what each named and never a value.
fn moved_c1(library: &Value) {
    assert_eq!(
        library["calls"],
        json!([
            {"op": "db.get", "ok": true, "target": "cards/c1"},
            {"op": "db.get", "ok": true, "target": "columns/Doing"},
            {"op": "db.query", "ok": true, "target": "cards"},
            {"op": "db.batch", "ok": true, "writes": {"update": 2}},
        ]),
        "{library}"
    );
    let text = library.to_string();
    for value in ["Write the spec", "Backlog", "wip_limit", "revision"] {
        assert!(!text.contains(value), "{value}: {library}");
    }
    assert_eq!(library["compute"]["line"], "library.compute.board");
    assert!(
        library["compute"]["mib_ms"].as_i64().unwrap() > 0,
        "{library}"
    );
}

/// The board's `move` with a console line before its batch.
const MOVE_LOGS: (&str, &str) = (
    "await clax.db.batch(writes);",
    "console.log(`moving ${id} to ${to}`); await clax.db.batch(writes);",
);

/// GET of run `rid`'s view as `viewer` (a connected person's cookie).
async fn view_as(d: &Daemon, cookie: &str, rid: &str) -> (u16, Value) {
    let r =
        d.ts.client
            .get(format!("{}/api/bot/runs/{rid}", d.ts.base))
            .header("cookie", format!("clax_viewer={cookie}"));
    json_of(r.send().await.unwrap()).await
}

/// A pack call's row shows what its library did: its inner calls with
/// what each named (never a value), its logs and its compute, to the run's
/// person and to an admin, as the step's own logs are; a reader of the
/// artifact sees the inner calls' ops and outcomes alone, as they see the
/// script's calls; one who may not read the artifact sees no run.
#[tokio::test]
async fn a_pack_call_shows_its_library_s_inner_calls_and_logs_to_whoever_sees_its_calls() {
    let fake = FakeMessages::start(vec![
        Turn::script(
            "tu_1",
            "Move the card",
            "console.log('script line'); return await clax.board.move(\"c1\", \"Doing\");",
        ),
        Turn::finish("Moved."),
    ])
    .await;
    let d = daemon(&fake).await;
    let aid = d.board(Some(MOVE_LOGS)).await;
    let rid = d.run_on(&aid, 1).await;
    d.driver.run_until_idle(BUDGET).await;
    assert_eq!(d.status(&rid), "Finished");

    // The run's person: everything.
    let mine = library_of(&d.calls(&rid).await, "board.move");
    moved_c1(&mine);
    assert_eq!(mine["logs"], json!(["moving c1 to Doing"]), "{mine}");

    // A reader of the artifact: ops and outcomes, as the step's calls.
    let rae = d.ts.person("Rae").await;
    let (s, v) = view_as(&d, &rae.cookie, &rid).await;
    assert_eq!(s, 200, "{v}");
    let script = v["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["kind"] == "script")
        .unwrap()
        .clone();
    assert!(script.get("logs").is_none(), "{script}");
    let read = library_of(script["calls"].as_array().unwrap(), "board.move");
    assert_eq!(
        read,
        json!({"calls": [
            {"op": "db.get", "ok": true},
            {"op": "db.get", "ok": true},
            {"op": "db.query", "ok": true},
            {"op": "db.batch", "ok": true},
        ]}),
        "{read}"
    );

    // An admin who is not the run's person (on a local daemon, an admin
    // sees a run whole): what the person sees, logs included, as the
    // step's own logs.
    d.ts.store
        .set_admin(&AuditCtx::DAEMON, &rae.public_id, true)
        .unwrap();
    let (s, v) = view_as(&d, &rae.cookie, &rid).await;
    assert_eq!(s, 200, "{v}");
    let script = v["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["kind"] == "script")
        .unwrap()
        .clone();
    assert_eq!(script["logs"], json!(["script line"]), "{script}");
    assert_eq!(
        library_of(script["calls"].as_array().unwrap(), "board.move"),
        mine
    );

    // One who may no longer read the artifact: no run at all.
    d.ts.store
        .set_admin(&AuditCtx::DAEMON, &rae.public_id, false)
        .unwrap();
    d.ts.store
        .set_person_rights(
            &AuditCtx::DAEMON,
            &rae.public_id,
            Some(clax_core::rights::Rights::parse(&json!([])).unwrap()),
        )
        .unwrap();
    let (s, v) = view_as(&d, &rae.cookie, &rid).await;
    assert_eq!(s, 404, "{v}");
}

/// A step executed again, its pack call replayed from the journal (the
/// library does not run again), shows the inner calls, logs and compute
/// its first execution journaled.
#[tokio::test]
async fn a_step_executed_again_shows_the_inner_calls_its_first_execution_journaled() {
    let fake = FakeMessages::start(vec![
        Turn::script(
            "tu_1",
            "Move and count",
            "await clax.board.move(\"c1\", \"Doing\"); return (await clax.board.cards()).length;",
        ),
        Turn::finish("Moved."),
    ])
    .await;
    let d = daemon(&fake).await;
    let aid = d.board(Some(MOVE_LOGS)).await;
    let rid = d.run_on(&aid, 1).await;
    // The second call's row fails once: the attempt is dropped after the
    // move was journaled.
    let failed = Arc::new(AtomicBool::new(false));
    let once = failed.clone();
    d.ts.store.set_journal_fault(Some(Arc::new(move |e| {
        e.op() == "board.cards" && !once.swap(true, Ordering::SeqCst)
    })));
    d.driver.run_until_idle(BUDGET).await;
    assert!(failed.load(Ordering::SeqCst));
    assert_ne!(d.status(&rid), "Finished");
    d.clock.advance(61);
    d.driver.run_until_idle(BUDGET).await;
    assert_eq!(d.status(&rid), "Finished");
    let calls = d.calls(&rid).await;
    let moved = library_of(&calls, "board.move");
    moved_c1(&moved);
    assert_eq!(moved["logs"], json!(["moving c1 to Doing"]), "{moved}");
    // The replayed call was not charged again; the trace keeps what was.
    let mv = calls.iter().find(|c| c["op"] == "board.move").unwrap();
    assert!(mv.get("cost_milli").is_none(), "{mv}");
    // The count's own library call, run in this attempt, shows its read.
    let counted = library_of(&calls, "board.cards");
    assert_eq!(counted["calls"][0]["op"], "db.list", "{counted}");
}

/// One script calling two packs: each call is charged on its own pack's
/// line, beside the script's own compute.
#[tokio::test]
async fn a_script_calling_two_packs_charges_each_on_its_own_line() {
    let fake = FakeMessages::start(vec![
        Turn::script(
            "tu_1",
            "Start the sprint and list the columns",
            "const a = await clax.sprints.start(\"c1\");\nconst b = await clax.board.columns.list();\nreturn [a, b.length];",
        ),
        Turn::finish("Started."),
    ])
    .await;
    let d = daemon(&fake).await;
    let aid = sprints_clax(&d).await;
    let rid = d.run_on(&aid, 1).await;
    d.driver.run_until_idle(BUDGET).await;
    assert_eq!(d.status(&rid), "Finished");
    assert_eq!(d.script_value(&rid).await, json!([["Doing", "Doing"], 1]));
    assert_eq!(
        d.compute_lines(&rid),
        [
            ("library.compute.board".into(), 1),
            ("library.compute.sprints".into(), 1),
            (SCRIPT.into(), 1),
        ]
    );
    d.priced_as_script_compute(&rid);
}

/// A run's library batch passes its pack's guard (`PackGuard`) and still
/// meets the clax's write check of `clax:agents` (reference 6.4): a
/// variant that is not one is refused `invalid`, nothing written.
#[tokio::test]
async fn a_run_s_library_write_of_a_variant_is_checked() {
    let fake = FakeMessages::start(vec![
        Turn::script("tu_1", "Write a variant", "return await clax.tune.bad();"),
        Turn::finish("Done."),
    ])
    .await;
    let d = daemon(&fake).await;
    let mut files = board_files(&[(
        "clax.json",
        Some(r#"{"capabilities": {"db": {}}, "bot": {"packs": ["board", "tune"]}}"#),
    )]);
    for (path, text) in [
        (
            "packs/tune/pack.json",
            r#"{"clax_pack": "1.0", "needs": {"db": {"read": ["clax:agents"], "write": ["clax:agents"]}}}"#,
        ),
        (
            "packs/tune/surface.d.ts",
            "/** Tunes the board's agents. */\ndeclare const tune: {\n  /** Writes a variant that is not one. @write */\n  bad(): Promise<unknown>;\n};\n",
        ),
        (
            "packs/tune/lib.js",
            "export async function bad() {\n  try {\n    await clax.db.batch([{ op: \"set\", collection: \"clax:agents\", id: \"mine\", data: { base: \"board/groomer\", kind: \"task\" } }]);\n    return \"wrote\";\n  } catch (e) {\n    return e.code;\n  }\n}\n",
        ),
    ] {
        files[path] = json!({"content": text});
    }
    files["index.html"] = json!({"content": "<p>tune</p>"});
    let (s, v) = d
        .send(
            Method::POST,
            "/api/artifacts",
            Some(json!({"title": "Tune", "files": files})),
        )
        .await;
    assert_eq!(s, 201, "{v}");
    let aid = v["artifact"]["id"].as_str().unwrap().to_string();
    let rid = d.run_on(&aid, 1).await;
    d.driver.run_until_idle(BUDGET).await;
    assert_eq!(d.script_value(&rid).await, json!("invalid"));
    let (s, _) = d
        .send(
            Method::GET,
            &format!("/api/artifacts/{aid}/docs/clax:agents/mine"),
            None,
        )
        .await;
    assert_eq!(s, 404);
}

/// The system text of the model's request `i`.
fn system_text(fake: &FakeMessages, i: usize) -> String {
    serde_json::to_string(&fake.requests()[i]["system"]).unwrap()
}

/// A run holding `board.move` is told of the pack's skill `board/wip-limits`
/// in the board's section, its binding of `skills` lists it by the hash
/// the run is bound to, and its script reads the text recorded for it;
/// both turns of the run are sent the same system text.
#[tokio::test]
async fn a_run_holding_board_move_is_told_of_wip_limits_and_reads_it() {
    let fake = FakeMessages::start(vec![
        Turn::script(
            "tu_1",
            "Read the skill",
            "const s = await clax.skills.read(\"board/wip-limits\");\n\
             return [s.name, s.pack, s.text];",
        ),
        Turn::finish("Read it."),
    ])
    .await;
    let d = daemon(&fake).await;
    let aid = d.board(None).await;
    let rid = d.run_on(&aid, 1).await;
    let b = d.bindings(&rid);
    let skills = b.all().iter().find(|b| b.surface() == "skills").unwrap();
    assert_eq!(
        skills.scope(),
        &json!({"skills": [{
            "name": "board/wip-limits",
            "pack": "board",
            "hash": BOARD_HASH,
            "description": "How to move cards without breaking a column's work-in-progress limit.",
        }]})
    );
    assert_eq!(skills.operations().unwrap(), ["skills.read"]);
    d.driver.run_until_idle(BUDGET).await;
    assert_eq!(d.status(&rid), "Finished");
    let v = d.script_value(&rid).await;
    assert_eq!(
        (&v[0], &v[1]),
        (&json!("board/wip-limits"), &json!("board")),
        "{v}"
    );
    assert!(
        v[2].as_str()
            .unwrap()
            .starts_with("# Work-in-progress limits\n"),
        "{v}"
    );
    let ops: Vec<String> = d
        .calls(&rid)
        .await
        .iter()
        .map(|c| c["op"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(ops, ["skills.read"]);
    let first = system_text(&fake, 0);
    assert!(
        first.contains("- `board/wip-limits`: How to move cards without breaking"),
        "{first}"
    );
    assert!(first.contains("# skills"), "{first}");
    // The skill's text is read, never sent in the prompt.
    assert!(!first.contains("Work-in-progress limits"), "{first}");
    assert_eq!(system_text(&fake, 1), first);
}

/// A pack that depends on another is read with it wherever its skills
/// are: a thread run holding `sprints.start` is told of the sprints pack's
/// skill, and its script reads the skill's text.
#[tokio::test]
async fn a_run_is_told_of_and_reads_the_skill_of_a_pack_that_depends_on_another() {
    let fake = FakeMessages::start(vec![
        Turn::script(
            "tu_1",
            "Read the skill",
            "const s = await clax.skills.read(\"sprints/planning\");\n\
             return [s.name, s.pack, s.text];",
        ),
        Turn::finish("Read it."),
    ])
    .await;
    let d = daemon(&fake).await;
    let mut files = sprints_files(1);
    files["packs/sprints/skills/planning.json"] = json!({"content": r#"{"description": "How to start a sprint.", "about": ["sprints.start"], "text": "Start one card at a time."}"#});
    let (s, v) = d
        .send(
            Method::POST,
            "/api/artifacts",
            Some(json!({"title": "Sprints", "files": files})),
        )
        .await;
    assert_eq!(s, 201, "{v}");
    let aid = v["artifact"]["id"].as_str().unwrap().to_string();
    let rid = d.run_on(&aid, 1).await;
    let b = d.bindings(&rid);
    let skills = b.all().iter().find(|b| b.surface() == "skills").unwrap();
    let names: Vec<&str> = skills.scope()["skills"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["board/wip-limits", "sprints/planning"]);
    d.driver.run_until_idle(BUDGET).await;
    assert_eq!(d.status(&rid), "Finished");
    assert_eq!(
        d.script_value(&rid).await,
        json!(["sprints/planning", "sprints", "Start one card at a time."])
    );
    let first = system_text(&fake, 0);
    assert!(
        first.contains("- `sprints/planning`: How to start a sprint."),
        "{first}"
    );
}

/// Cancels the run `rid` on `driver` when the store checks the first
/// write of a card: the run is cancelled while its library's batch is in
/// the store, after it was sent and before it is answered.
struct CancelOnWrite {
    driver: Arc<clax_bot::Driver>,
    rid: String,
    done: AtomicBool,
}

impl clax_core::db::DocCheck for CancelOnWrite {
    fn covers(&self, collection: &str) -> bool {
        collection == "cards"
    }
    fn check(&self, _: &str, _: &str, _: Option<&Value>) -> Result<(), String> {
        if !self.done.swap(true, Ordering::SeqCst) {
            self.driver.cancel(&self.rid);
        }
        Ok(())
    }
}

/// A run cancelled while its library's batch is in the store: the
/// library call stops waiting for it, and the write still lands with its
/// journal row and its change event, once; the call is never answered as
/// one that wrote nothing.
#[tokio::test]
async fn a_cancel_during_a_library_s_batch_keeps_its_row_and_its_event() {
    let fake = FakeMessages::start(vec![
        Turn::script(
            "tu_1",
            "Move the card",
            "return await clax.board.move(\"c1\", \"Doing\");",
        ),
        Turn::finish("Moved."),
    ])
    .await;
    let d = daemon(&fake).await;
    let aid = d.board(None).await;
    let rid = d.run_on(&aid, 1).await;
    d.ts.store.set_doc_check(Arc::new(CancelOnWrite {
        driver: d.driver.clone(),
        rid: rid.clone(),
        done: AtomicBool::new(false),
    }));
    let before = d.doc(&aid, "cards/c1").await["version"].as_u64().unwrap();
    let mut rx = d.ts.events.subscribe();
    d.driver.run_until_idle(BUDGET).await;
    // The write runs on a task of its own, which outlives the cancelled
    // call: the driver may be idle before it and its row have landed.
    let batch_row = |rows: &[clax_store::bot_runs::CallEntry]| {
        rows.iter()
            .any(|r| r.seq() >= INNER_CALLS_SEQ && r.op() == "db.batch" && r.ok())
    };
    let card = clax_testkit::until("the batch and its row", || async {
        let card = d.doc(&aid, "cards/c1").await;
        let rows = d.ts.store.bot_calls(&rid, 2).unwrap();
        (card["data"]["column"] == "Doing" && batch_row(&rows)).then_some(card)
    })
    .await;
    // One write since.
    let after = card["version"].as_u64().unwrap();
    assert!(after > before, "{card}");
    // The batch's inner row, kept.
    let rows = d.ts.store.bot_calls(&rid, 2).unwrap();
    assert!(
        rows.iter()
            .any(|r| r.seq() >= INNER_CALLS_SEQ && r.op() == "db.batch" && r.ok()),
        "{:?}",
        rows.iter().map(|r| (r.seq(), r.op())).collect::<Vec<_>>()
    );
    // Its change, announced once: it follows the row.
    let mut changes = 0;
    clax_testkit::until("the change's event", || {
        while let Ok(e) = rx.try_recv() {
            if let clax_core::Event::Doc { path, .. } = e.event
                && path == "cards/c1"
            {
                changes += 1;
            }
        }
        std::future::ready((changes > 0).then_some(()))
    })
    .await;
    assert_eq!(changes, 1);
    // No row of the call says it wrote nothing.
    assert!(
        !rows
            .iter()
            .any(|r| r.op() == "board.move" && r.result()["code"] == "cancelled"),
        "the call was answered as one that wrote nothing"
    );
}

/// ClaxBot's own `db.set` whose write lands and whose journal row cannot
/// be written: the script is never told it failed; the step runs again,
/// the call is answered from the artifact store's record of its
/// operation ID, and the document is written once.
#[tokio::test]
async fn a_db_write_whose_row_fails_after_it_landed_is_answered_and_written_once() {
    let fake = FakeMessages::start(vec![
        Turn::script(
            "tu_1",
            "Add a card",
            "try { const w = await clax.db.set(\"cards\", \"c9\", {title: \"New\", column: \"Backlog\"}, {}); \
             return {version: w.version}; } catch (e) { return {code: e.code}; }",
        ),
        Turn::finish("Added."),
    ])
    .await;
    let d = daemon(&fake).await;
    let aid = d.board(None).await;
    let rid = d.run_on(&aid, 1).await;
    let failed = Arc::new(AtomicBool::new(false));
    let once = failed.clone();
    d.ts.store.set_journal_fault(Some(Arc::new(move |e| {
        e.op() == "db.set" && !once.swap(true, Ordering::SeqCst)
    })));
    d.driver.run_until_idle(BUDGET).await;
    assert!(failed.load(Ordering::SeqCst));
    assert_ne!(d.status(&rid), "Finished", "nothing answered the script");
    let landed = d.doc(&aid, "cards/c9").await["version"].clone();
    assert!(landed.is_u64(), "{landed}");
    d.clock.advance(61);
    d.driver.run_until_idle(BUDGET).await;
    assert_eq!(d.status(&rid), "Finished");
    assert_eq!(d.script_value(&rid).await, json!({"version": landed}));
    assert_eq!(
        d.doc(&aid, "cards/c9").await["version"],
        landed,
        "written once"
    );
    let rows = d.ts.store.bot_calls(&rid, 2).unwrap();
    let set: Vec<bool> = rows
        .iter()
        .filter(|r| r.op() == "db.set")
        .map(|r| r.ok())
        .collect();
    assert_eq!(set, [true]);
}

/// A run cancelled while ClaxBot's own `db.set` is in the artifact's
/// store: the script stops waiting for it, and the write still lands with
/// its journal row and its change event, once.
#[tokio::test]
async fn a_cancel_during_a_db_write_keeps_its_row_and_its_event() {
    let fake = FakeMessages::start(vec![
        Turn::script(
            "tu_1",
            "Add a card",
            "await clax.db.set(\"cards\", \"c9\", {title: \"New\", column: \"Backlog\"}, {}); return 1;",
        ),
        Turn::finish("Added."),
    ])
    .await;
    let (d, cancel) = daemon_cancelling(&fake, |op| {
        matches!(op, clax_store::app_data::AppDataOp::Set { .. })
    })
    .await;
    let aid = d.board(None).await;
    let rid = d.run_on(&aid, 1).await;
    cancel.arm(d.driver.clone(), &rid);
    let mut rx = d.ts.events.subscribe();
    d.driver.run_until_idle(BUDGET).await;
    assert!(cancel.fired());
    cancel.settled().await;
    let card = d.doc(&aid, "cards/c9").await;
    assert_eq!(card["data"]["column"], "Backlog", "{card}");
    // Its change is announced once its row is kept, on the write's own
    // task, which the cancel does not stop: wait for it.
    loop {
        let e = rx.recv().await.expect("the events go on");
        if let clax_core::Event::Doc { path, .. } = e.event
            && path == "cards/c9"
        {
            break;
        }
    }
    let rows = d.ts.store.bot_calls(&rid, 2).unwrap();
    let set: Vec<bool> = rows
        .iter()
        .filter(|r| r.op() == "db.set")
        .map(|r| r.ok())
        .collect();
    assert_eq!(set, [true], "the landed write's row");
    // Announced once.
    while let Ok(e) = rx.try_recv() {
        if let clax_core::Event::Doc { path, .. } = e.event {
            assert_ne!(path, "cards/c9", "announced twice");
        }
    }
}

/// A build whose cases all pass: a runner that runs none of a pack's
/// library tests (its report then has no case, passed).
struct NoCases(&'static str);

#[async_trait::async_trait]
impl clax_server::pack_tests::PackTests for NoCases {
    fn build(&self) -> String {
        self.0.to_string()
    }

    async fn run(
        &self,
        _: &clax_pack::ValidPack,
        _: &[clax_pack::ValidPack],
        _: &[String],
    ) -> clax_server::pack_tests::CaseResults {
        Vec::new()
    }
}

/// After an upgrade (a new build key) a thread run leaves the current
/// version's pack out while its tests have not passed on the new build, and says so
/// (`tests_inconclusive`); the run start has started the suite, and once
/// it passes there the next run binds the pack.
#[tokio::test]
async fn after_a_new_build_a_run_leaves_a_pack_out_until_its_tests_pass_there() {
    let fake = FakeMessages::start(vec![Turn::finish("Done."), Turn::finish("Done.")]).await;
    let d = daemon(&fake).await;
    let aid = d.board(None).await;
    let next = "0.0.0+lib.1+next";
    let tests = clax_server::pack_tests::Tests::new(
        Arc::new(NoCases(next)),
        &d.ts.store,
        d.clock.clone(),
        Duration::from_secs(120),
    );
    let check = clax_server::packs::PackCheck::for_daemon().with_tests(tests);
    d.ts.store.set_version_check(Arc::new(check));
    let left_out = |rid: &str| {
        let b = d.bindings(rid);
        let clax = b
            .all()
            .iter()
            .find(|b| b.surface() == CLAX_SURFACE)
            .cloned()
            .unwrap();
        (
            pack_binding(&b).is_some(),
            clax.scope()["packs_left_out"].clone(),
        )
    };
    let first = d.run_on(&aid, 1).await;
    assert_eq!(
        left_out(&first),
        (
            false,
            json!([{"name": "board", "why": "tests_inconclusive"}])
        )
    );
    clax_testkit::until("the suite on the new build", || async {
        d.ts.store
            .pack_test_result(BOARD_HASH, "1.0", next)
            .unwrap()
            .filter(|r| r.status == clax_store::pack_tests::TestStatus::Passed)
    })
    .await;
    let second = d.run_on(&aid, 1).await;
    assert!(left_out(&second).0, "bound once its tests passed here");
}
