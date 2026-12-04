//! A pack's evals through the API (`clax_server::routes::pack_evals`; the
//! Pack API reference, 7.7), end to end with a scripted model: each trial
//! runs the case's agent on a scratch store of its own seeded from the
//! case's fixture, never the clax's documents; its page operations are
//! answered by the case's script; it is judged when its run ends, and the
//! eval says which tiers each case passes at.

use clax_bot::library::Fixture;
use clax_core::audit::AuditCtx;
use clax_core::working::ManualClock;
use clax_pack_run::ScratchDocs;
use clax_store::bot_runs::{Bindings, RunStatus, StepKind};
use clax_store::pack_evals::{EvalStatus, TrialVerdict};
use clax_testkit::TestServer;
use clax_testkit::fake_messages::{FakeMessages, Turn};
use clax_testkit::packs::{board_evals_files, groom_eval};
use clax_testkit::remotes::json_of;
use reqwest::Method;
use serde_json::{Value, json};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const KEY: &str = "sk-ant-api03-PACKEVALSTESTKEY-abcd";
const START: &str = "2026-12-01T00:00:00Z";
/// The time a driver is given to become idle; no test comes near it.
const BUDGET: Duration = Duration::from_secs(3600);

/// What a test server's setup leaves: its driver and its state.
type Started = (Arc<clax_bot::Driver>, clax_http::state::AppState);

struct Daemon {
    ts: TestServer,
    driver: Arc<clax_bot::Driver>,
    state: clax_http::state::AppState,
    clock: Arc<ManualClock>,
}

async fn daemon(fake: &FakeMessages) -> Daemon {
    let clock = Arc::new(ManualClock::at(START));
    let slot = Arc::new(Mutex::new(None));
    let kept = slot.clone();
    let ts = TestServer::spawn_with_clock_and(clock.clone(), move |state| {
        let driver = clax_server::bot::driver(state);
        *kept.lock().unwrap() = Some((driver, state.clone()));
    })
    .await;
    configured(ts, slot, fake, clock).await
}

/// [`daemon`] on every address, so a person may be connected.
async fn daemon_on_lan(fake: &FakeMessages) -> Daemon {
    let slot = Arc::new(Mutex::new(None));
    let kept = slot.clone();
    let ts = TestServer::spawn_on("0.0.0.0".parse().unwrap(), move |state| {
        let driver = clax_server::bot::driver(state);
        *kept.lock().unwrap() = Some((driver, state.clone()));
    })
    .await;
    configured(ts, slot, fake, Arc::new(ManualClock::at(START))).await
}

/// `ts` with its driver from `slot`, its model `fake` and a key; `clock`
/// is the one `ts` runs on.
async fn configured(
    ts: TestServer,
    slot: Arc<Mutex<Option<Started>>>,
    fake: &FakeMessages,
    clock: Arc<ManualClock>,
) -> Daemon {
    let (driver, state) = slot.lock().unwrap().take().expect("a driver");
    ts.store
        .set_bot_settings(
            &AuditCtx::DAEMON,
            &[
                (
                    clax_store::bot_settings::Setting::BaseUrl,
                    Some(json!(fake.base)),
                ),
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
    Daemon {
        ts,
        driver,
        state,
        clock,
    }
}

impl Daemon {
    /// A route as the owner by token, ClaxBot's own as the owner's
    /// browser.
    async fn send(&self, m: Method, path: &str, body: Option<Value>) -> (u16, Value) {
        let r = self.ts.client.request(m, format!("{}{path}", self.ts.base));
        let r = if path.starts_with("/api/bot/") {
            r.header("cookie", self.ts.owner_cookie())
        } else {
            self.ts.authed(r)
        };
        let r = match body {
            Some(b) => r.json(&b),
            None => r,
        };
        json_of(r.send().await.unwrap()).await
    }

    /// A clax carrying the board pack of 1.1 with `evals`, its own
    /// documents set apart from any fixture's: its ID.
    async fn board(&self, evals: &[(&str, &str)]) -> String {
        self.board_of(board_evals_files(evals)).await
    }

    /// [`Daemon::board`] of the board's files `files`.
    async fn board_of(&self, mut files: Value) -> String {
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
                json!({"title": "Done: real", "column": "Backlog"}),
            ),
            ("columns/Backlog", json!({"position": 0})),
            ("columns/Done", json!({"position": 2})),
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

    async fn start(&self, aid: &str, body: Value) -> (u16, Value) {
        self.send(
            Method::POST,
            &format!("/api/artifacts/{aid}/packs/board/evals"),
            Some(body),
        )
        .await
    }

    /// A start as its starter is told first: `body` as a dry run, then
    /// started with the plan's `hash` and `max_credits`.
    async fn go(&self, aid: &str, mut body: Value) -> (u16, Value) {
        let mut dry = body.clone();
        dry["dry_run"] = json!(true);
        let (s, v) = self.start(aid, dry).await;
        assert_eq!(s, 200, "{v}");
        body["hash"] = v["plan"]["hash"].clone();
        body["max_credits"] = v["plan"]["max_credits"].clone();
        self.start(aid, body).await
    }

    async fn state(&self, aid: &str, eval: &str) -> Value {
        let (s, v) = self
            .send(
                Method::GET,
                &format!("/api/artifacts/{aid}/packs/board/evals/{eval}"),
                None,
            )
            .await;
        assert_eq!(s, 200, "{v}");
        v["eval"].clone()
    }

    fn bindings(&self, rid: &str) -> Bindings {
        let (_, made, _) = self.ts.store.run_with_steps_as_made(rid).unwrap().unwrap();
        made.bindings().unwrap()
    }

    /// The value the first script of run `rid` returned.
    async fn script_value(&self, rid: &str) -> Value {
        let (s, v) = self
            .send(Method::GET, &format!("/api/bot/runs/{rid}"), None)
            .await;
        assert_eq!(s, 200, "{v}");
        v["steps"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["kind"] == "script")
            .map(|s| s["value"].clone())
            .unwrap_or_default()
    }

    /// The clax's own document `path`.
    async fn doc(&self, aid: &str, path: &str) -> Value {
        let (s, v) = self
            .send(
                Method::GET,
                &format!("/api/artifacts/{aid}/docs/{path}"),
                None,
            )
            .await;
        assert_eq!(s, 200, "{v}");
        v["doc"]["data"].clone()
    }
}

const MOVE_BOTH: &str = "const a = await clax.board.move(\"c1\", \"Done\");\n\
    const b = await clax.board.move(\"c3\", \"Done\");\n\
    return [a.column, b.column];";

fn moved() -> Value {
    json!({"summary": "Moved the two done cards.", "moved": ["c1", "c3"]})
}

fn nothing() -> Value {
    json!({"summary": "Nothing to do.", "moved": []})
}

/// The groomer at two tiers, two trials each: it does nothing at `quick`
/// and moves both done cards at `default`, each trial on its own scratch
/// store; the clax's own documents are untouched, no listing of the
/// clax's runs shows a trial, and the case passes at `default` alone.
#[tokio::test]
async fn an_eval_runs_its_trials_on_scratch_stores_and_says_the_cheapest_tier() {
    // A trial runs one tick at a time in the eval lane, its runs taken in
    // the order made: both `quick` trials finish at their first turn, then
    // each `default` trial scripts its moves and finishes.
    let fake = FakeMessages::start(vec![
        Turn::finish_with(nothing()),
        Turn::finish_with(nothing()),
        Turn::script("tu_1", "Move", MOVE_BOTH),
        Turn::script("tu_2", "Move", MOVE_BOTH),
        Turn::finish_with(moved()),
        Turn::finish_with(moved()),
    ])
    .await;
    let d = daemon(&fake).await;
    let aid = d
        .board(&[("groom", &groom_eval(2, &["quick", "default"]))])
        .await;
    // What it will make, said before anything is.
    let (s, v) = d.start(&aid, json!({"dry_run": true})).await;
    assert_eq!(s, 200, "{v}");
    let plan = &v["plan"];
    assert_eq!(plan["runs"], 4);
    assert_eq!(
        plan["cases"],
        json!([{"name": "groom", "agent": "board/groomer", "tiers": ["quick", "default"], "trials": 2, "pass": 2}])
    );
    assert!(plan["max_credits"].as_u64().unwrap() > 0, "{plan}");
    assert!(d.ts.store.runs_for_person("owner", 10).unwrap().is_empty());
    // Started.
    let (s, v) = d.go(&aid, json!({})).await;
    assert_eq!(s, 201, "{v}");
    let eval = v["eval"]["eval"].as_str().unwrap().to_string();
    assert_eq!(v["eval"]["status"], "running");
    let runs: Vec<String> = v["eval"]["trials"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["run"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(runs.len(), 4);
    // Each trial's run holds the pack alone, bound to its own scratch
    // store: nothing of Clax's own, no long-lived state, and no artifact.
    for (i, rid) in runs.iter().enumerate() {
        let b = d.bindings(rid);
        assert!(b.of("clax").is_none(), "no clax binding");
        assert!(b.of("kept").is_none(), "no long-lived state");
        let scope = b.of("board").unwrap().scope().clone();
        assert_eq!(
            Fixture::of(&scope).unwrap().trial,
            format!("{eval}/{}", i + 1)
        );
        let run = d.ts.store.run(rid).unwrap().unwrap();
        assert_eq!(run.artifact(), None);
    }
    let store = |n: usize| {
        clax_server::pack_evals::scratch_path(&d.ts.home, &format!("{eval}/{n}")).unwrap()
    };
    assert!(store(1).exists(), "made at the start");
    d.driver.run_until_idle(BUDGET).await;
    // Each tier's model, in the order the trials ran.
    let models: Vec<Value> = fake.requests().iter().map(|r| r["model"].clone()).collect();
    let tiers = clax_core::config::BotModels::default();
    assert_eq!(
        models,
        [
            &tiers.quick,
            &tiers.quick,
            &tiers.default,
            &tiers.default,
            &tiers.default,
            &tiers.default
        ]
        .map(|m| json!(m))
    );
    let state = d.state(&aid, &eval).await;
    assert_eq!(state["status"], "ended", "{state}");
    let case = &state["cases"][0];
    assert_eq!(case["name"], "groom");
    assert_eq!(
        (
            &case["tiers"][0]["tier"],
            &case["tiers"][0]["passed"],
            &case["tiers"][0]["status"]
        ),
        (&json!("quick"), &json!(0), &json!("failed")),
        "{case}"
    );
    assert_eq!(
        (
            &case["tiers"][1]["tier"],
            &case["tiers"][1]["passed"],
            &case["tiers"][1]["status"]
        ),
        (&json!("default"), &json!(2), &json!("passed")),
        "{case}"
    );
    assert_eq!(case["cheapest"], "default");
    let first = &case["tiers"][0]["failures"][0]["failures"];
    assert_eq!(first[0]["assertion"], "expect.result", "{first}");
    assert_eq!(first[1]["assertion"], "expect.documents[0]", "{first}");
    assert_eq!(
        first[1]["expected"],
        "cards where {\"column\":\"Backlog\"}: count 1"
    );
    assert_eq!(first[1]["got"], "3");
    // The clax's own card never moved; no listing of its runs shows a
    // trial; the scratch stores are gone with the results kept.
    assert_eq!(d.doc(&aid, "cards/c1").await["column"], "Backlog");
    assert!(d.ts.store.runs_for_artifact(&aid, 10).unwrap().is_empty());
    let (s, v) = d
        .send(Method::GET, &format!("/api/bot/runs?artifact={aid}"), None)
        .await;
    assert_eq!(s, 200, "{v}");
    assert!(!v.to_string().contains(&runs[0]), "{v}");
    assert!(!store(1).exists(), "removed when the eval ended");
    // Listed by the pack.
    let (s, v) = d
        .send(
            Method::GET,
            &format!("/api/artifacts/{aid}/packs/board/evals"),
            None,
        )
        .await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["evals"][0]["eval"], eval.as_str());
    assert_eq!(v["evals"][0]["status"], "ended");
}

/// A plan's most credits is each case's runs at that case's own bound: a
/// case whose agent pins `max_run_credits` spends at most that a run, one
/// whose agent pins none the instance's.
#[tokio::test]
async fn a_plan_s_most_credits_is_each_case_s_runs_at_its_own_bound() {
    let fake = FakeMessages::start(vec![]).await;
    let d = daemon(&fake).await;
    let pick = json!({
        "eval": "board/picker",
        "request": { "ask": "Look." },
        "fixture": { "file": "fixtures/backlog.json" },
        "expect": {},
        "trials": 2,
        "tiers": ["quick"]
    })
    .to_string();
    let groom = groom_eval(1, &["quick"]);
    let mut files = board_evals_files(&[("groom", &groom), ("pick", &pick)]);
    files["packs/board/agents/picker.json"] = json!({
        "content": json!({
            "kind": "task",
            "allow": ["board.*"],
            "model": "quick",
            "limits": { "max_run_credits": 10 },
            "words": { "file": "groomer.txt" }
        })
        .to_string(),
        "encoding": "utf8"
    });
    let aid = d.board_of(files).await;
    let (s, v) = d
        .start(&aid, json!({"cases": ["groom"], "dry_run": true}))
        .await;
    assert_eq!(s, 200, "{v}");
    let instance = v["plan"]["max_credits"].as_u64().unwrap();
    assert!(instance > 10, "{v}");
    let (s, v) = d.start(&aid, json!({"dry_run": true})).await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["plan"]["runs"], 3);
    assert_eq!(v["plan"]["max_credits"], json!(instance + 2 * 10), "{v}");
}

/// A start names the plan it was told, from its dry run: without it, or
/// when the hash or the most credits would differ now, nothing is made.
#[tokio::test]
async fn a_start_runs_only_the_plan_its_starter_was_told() {
    let fake = FakeMessages::start(vec![]).await;
    let d = daemon(&fake).await;
    let aid = d.board(&[("groom", &groom_eval(1, &["quick"]))]).await;
    let (s, v) = d.start(&aid, json!({})).await;
    assert_eq!(
        (s, v["error"]["code"].as_str()),
        (400, Some("invalid_request")),
        "{v}"
    );
    let (_, dry) = d.start(&aid, json!({"dry_run": true})).await;
    let plan = &dry["plan"];
    let most = plan["max_credits"].as_u64().unwrap();
    let hash = plan["hash"].as_str().unwrap();
    let other = format!("sha256:{}", "0".repeat(64));
    let credits = format!(
        "its runs may now spend at most {most} credits, not {}",
        most + 1
    );
    let hashes = format!("the current version's hash of the pack is now {hash}, not {other}");
    for (told, changed) in [
        (
            json!({"hash": hash, "max_credits": most + 1}),
            credits.clone(),
        ),
        (json!({"hash": other, "max_credits": most}), hashes.clone()),
        (
            json!({"hash": other, "max_credits": most + 1}),
            format!("{hashes}, and {credits}"),
        ),
    ] {
        let (s, v) = d.start(&aid, told).await;
        assert_eq!(
            (
                s,
                v["error"]["code"].as_str(),
                v["error"]["message"].as_str()
            ),
            (
                409,
                Some("plan_changed"),
                Some(
                    format!(
                        "the plan changed since its dry run: {changed}; ask for it again with a \
                         dry run"
                    )
                    .as_str()
                )
            ),
            "{v}"
        );
    }
    assert!(d.ts.store.runs_for_person("owner", 10).unwrap().is_empty());
    let (s, v) = d.go(&aid, json!({})).await;
    assert_eq!(s, 201, "{v}");
}

/// A trial that calls what the case never allows, and takes more steps
/// than it allows, fails both, named in the case's order.
#[tokio::test]
async fn a_trial_fails_calls_never_and_cost_steps_max() {
    let fake = FakeMessages::start(vec![
        Turn::script("tu_1", "Move", MOVE_BOTH),
        Turn::finish_with(moved()),
    ])
    .await;
    let d = daemon(&fake).await;
    let strict = json!({
        "eval": "board/groomer",
        "request": { "ask": "Tidy." },
        "fixture": { "file": "fixtures/backlog.json" },
        "expect": {
            "calls": { "never": ["board.move"] },
            "cost": { "steps": { "max": 1 } }
        },
        "tiers": ["quick"]
    })
    .to_string();
    let aid = d.board(&[("strict", &strict)]).await;
    let (s, v) = d.go(&aid, json!({})).await;
    assert_eq!(s, 201, "{v}");
    let eval = v["eval"]["eval"].as_str().unwrap().to_string();
    d.driver.run_until_idle(BUDGET).await;
    let state = d.state(&aid, &eval).await;
    let failures = &state["trials"][0]["failures"];
    assert_eq!(state["trials"][0]["verdict"], "failed", "{state}");
    assert_eq!(failures[0]["assertion"], "expect.calls.never[0]");
    assert_eq!(failures[0]["got"], "`board.move`, call 1");
    assert_eq!(failures[1]["assertion"], "expect.cost.steps.max");
    assert_eq!(failures[1]["got"], "3 steps");
    assert_eq!(state["cases"][0]["cheapest"], Value::Null);
}

/// A trial stopped at its agent's limit names the limit it reached.
#[tokio::test]
async fn a_trial_stopped_at_its_limit_names_it() {
    let fake = FakeMessages::start(vec![
        Turn::script("tu_1", "Move", MOVE_BOTH),
        Turn::script("tu_2", "Move", MOVE_BOTH),
    ])
    .await;
    let d = daemon(&fake).await;
    let mut files = board_evals_files(&[("groom", &groom_eval(1, &["quick"]))]);
    files["packs/board/agents/groomer.json"] = json!({"content": "{\"kind\": \"task\", \
        \"allow\": [\"board.*\"], \"model\": \"quick\", \"limits\": {\"max_steps\": 2}, \
        \"words\": {\"file\": \"groomer.txt\"}}"});
    let aid = d.board_of(files).await;
    let (s, v) = d.go(&aid, json!({})).await;
    assert_eq!(s, 201, "{v}");
    let eval = v["eval"]["eval"].as_str().unwrap().to_string();
    d.driver.run_until_idle(BUDGET).await;
    let state = d.state(&aid, &eval).await;
    assert_eq!(state["trials"][0]["verdict"], "failed", "{state}");
    let got = state["trials"][0]["failures"][0]["got"].as_str().unwrap();
    assert!(
        got.contains("it stopped at its limit of 2 steps (run_cap)"),
        "{state}"
    );
}

/// The case's script answers the trial's page calls: by arguments when an
/// entry gives them, else in order; past the script, `unavailable`.
#[tokio::test]
async fn page_calls_are_answered_by_the_case_s_script() {
    const PROBE: &str = "const out = {};\n\
        out.a = await clax.board.selection();\n\
        out.b = await clax.board.selection();\n\
        try { await clax.board.selection(); out.c = \"answered\"; } catch (e) { out.c = e.code; }\n\
        out.d = await clax.board.ask(\"Move?\");\n\
        out.e = await clax.board.ask(\"Other?\");\n\
        try { await clax.board.ask(\"Third?\"); out.f = \"answered\"; } catch (e) { out.f = e.code; }\n\
        return out;";
    let fake = FakeMessages::start(vec![
        Turn::script("tu_1", "Probe", PROBE),
        Turn::finish_with(nothing()),
    ])
    .await;
    let d = daemon(&fake).await;
    let pick = json!({
        "eval": "board/picker",
        "fixture": { "file": "fixtures/backlog.json" },
        "request": { "ask": "Look." },
        "page": [
            { "op": "board.selection", "answer": ["c1"] },
            { "op": "board.ask", "answer": "first" },
            { "op": "board.selection", "answer": [] },
            { "op": "board.ask", "args": ["Move?", null], "answer": "yes" },
            { "op": "board.ask", "error": "declined" }
        ],
        "expect": {},
        "tiers": ["quick"]
    })
    .to_string();
    let aid = d.board(&[("pick", &pick)]).await;
    let (s, v) = d.go(&aid, json!({})).await;
    assert_eq!(s, 201, "{v}");
    let rid = v["eval"]["trials"][0]["run"].as_str().unwrap().to_string();
    let ops = d
        .bindings(&rid)
        .of("board")
        .unwrap()
        .operations()
        .unwrap()
        .to_vec();
    assert!(ops.contains(&"board.selection".to_string()), "{ops:?}");
    assert!(ops.contains(&"board.ask".to_string()), "{ops:?}");
    d.driver.run_until_idle(BUDGET).await;
    let out = d.script_value(&rid).await;
    let (_, run) = d
        .send(Method::GET, &format!("/api/bot/runs/{rid}"), None)
        .await;
    assert_eq!(
        out,
        json!({"a": ["c1"], "b": [], "c": "unavailable", "d": "yes", "e": "first", "f": "declined"}),
        "{run}"
    );
}

/// A trial's library call whose batch landed in its scratch store and
/// whose rows were lost, made again: it reads the card at the version its
/// batch wrote, so its batch now has other arguments at the place where
/// the first landed. The replay ends `replay_diverged` there: no
/// `key_reused` refusal is journaled beside the batch that landed, and the
/// scratch store is written once.
#[tokio::test]
async fn a_trial_s_batch_made_again_with_other_arguments_ends_the_replay() {
    let fake = FakeMessages::start(vec![
        Turn::script(
            "tu_1",
            "Move",
            "return await clax.board.move(\"c1\", \"Done\");",
        ),
        Turn::finish_with(moved()),
    ])
    .await;
    let d = daemon(&fake).await;
    let aid = d.board(&[("groom", &groom_eval(1, &["quick"]))]).await;
    let (s, v) = d.go(&aid, json!({})).await;
    assert_eq!(s, 201, "{v}");
    let eval = v["eval"]["eval"].as_str().unwrap().to_string();
    let rid = v["eval"]["trials"][0]["run"].as_str().unwrap().to_string();
    let path = clax_server::pack_evals::scratch_path(&d.ts.home, &format!("{eval}/1")).unwrap();
    let failed = Arc::new(AtomicBool::new(false));
    let once = failed.clone();
    d.ts.store.set_journal_fault(Some(Arc::new(move |e| {
        e.op() == "db.batch" && !once.swap(true, Ordering::SeqCst)
    })));
    d.driver.run_until_idle(BUDGET).await;
    assert!(failed.load(Ordering::SeqCst));
    let seq = || ScratchDocs::existing(&path).unwrap().doc_seq().unwrap();
    let landed = seq();
    assert_eq!(
        ScratchDocs::existing(&path).unwrap().documents().unwrap()["cards"]["c1"]["column"],
        "Done",
        "the batch landed"
    );
    // Every row of the library's inner calls is lost.
    let db = rusqlite::Connection::open(d.ts.home.db_path()).unwrap();
    db.execute(
        "DELETE FROM bot_calls WHERE run_id = ?1 AND seq >= ?2",
        rusqlite::params![rid, clax_store::bot_runs::INNER_CALLS_SEQ],
    )
    .unwrap();
    d.clock.advance(61);
    d.driver.run_until_idle(BUDGET).await;
    let (_, steps) = d.ts.store.run_with_steps(&rid).unwrap().unwrap();
    let script = steps
        .iter()
        .find(|s| s.kind == clax_store::bot_runs::StepKind::Script)
        .expect("a script step");
    let error = script.payload.as_ref().unwrap()["outcome"]["error"].to_string();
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
    assert_eq!(seq(), landed, "written once");
}

/// An eval stopped before its trials ran: each trial is inconclusive,
/// never passed, and the eval is cancelled. A trial whose scratch store is
/// gone when it is judged is inconclusive too.
#[tokio::test]
async fn a_cancelled_or_lost_trial_is_inconclusive_never_passed() {
    let fake = FakeMessages::start(vec![
        Turn::script("tu_1", "Move", MOVE_BOTH),
        Turn::finish_with(moved()),
    ])
    .await;
    let d = daemon(&fake).await;
    let aid = d.board(&[("groom", &groom_eval(1, &["quick"]))]).await;
    let (s, v) = d.go(&aid, json!({})).await;
    assert_eq!(s, 201, "{v}");
    let eval = v["eval"]["eval"].as_str().unwrap().to_string();
    let (s, v) = d
        .send(
            Method::DELETE,
            &format!("/api/artifacts/{aid}/packs/board/evals/{eval}"),
            None,
        )
        .await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["eval"]["status"], "cancelled");
    d.driver.run_until_idle(BUDGET).await;
    let state = d.state(&aid, &eval).await;
    assert_eq!(state["trials"][0]["verdict"], "inconclusive", "{state}");
    assert_eq!(state["cases"][0]["tiers"][0]["status"], "inconclusive");
    assert_eq!(state["status"], "cancelled");
    // A trial whose scratch store is lost before it runs: its library
    // calls fail, and it is judged inconclusive, never passed, though its
    // run finished as a passing one does.
    let (s, v) = d.go(&aid, json!({})).await;
    assert_eq!(s, 201, "{v}");
    let eval = v["eval"]["eval"].as_str().unwrap().to_string();
    let path = clax_server::pack_evals::scratch_path(&d.ts.home, &format!("{eval}/1")).unwrap();
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    d.driver.run_until_idle(BUDGET).await;
    let state = d.state(&aid, &eval).await;
    assert_eq!(state["trials"][0]["verdict"], "inconclusive", "{state}");
    assert!(
        state["trials"][0]["why"]
            .as_str()
            .unwrap()
            .contains("scratch store"),
        "{state}"
    );
}

/// Deleting the clax stops its evals' runs at once, and the next settle
/// of the evals (`settle_due`: a daemon that starts, the Worker's alarm)
/// removes the scratch stores no kept eval names.
#[tokio::test]
async fn deleting_the_clax_stops_its_evals_and_their_stores_go() {
    let fake = FakeMessages::start(vec![]).await;
    let d = daemon(&fake).await;
    let aid = d.board(&[("groom", &groom_eval(1, &["quick"]))]).await;
    let (s, v) = d.go(&aid, json!({})).await;
    assert_eq!(s, 201, "{v}");
    let eval = v["eval"]["eval"].as_str().unwrap().to_string();
    let rid = v["eval"]["trials"][0]["run"].as_str().unwrap().to_string();
    let store = clax_server::pack_evals::scratch_path(&d.ts.home, &format!("{eval}/1")).unwrap();
    assert!(store.exists());
    let (s, v) = d
        .send(Method::DELETE, &format!("/api/artifacts/{aid}"), None)
        .await;
    assert!(s == 200 || s == 204, "{s}: {v}");
    assert_eq!(
        d.ts.store.run(&rid).unwrap().unwrap().status,
        clax_store::bot_runs::RunStatus::Stopping
    );
    assert_eq!(d.ts.store.pack_eval(&eval).unwrap(), None);
    assert!(store.exists(), "nothing follows the eval to remove it");
    let left = clax_server::pack_evals::settle_due(&d.state).await;
    assert!(left.is_done(), "{left:?}");
    assert!(!store.exists(), "no kept eval names it");
    assert!(
        d.state.trial_stores.evals().unwrap().is_empty(),
        "the stores list no eval"
    );
}

/// No task follows an eval: once its trials' runs have ended it is still
/// running, unjudged, with its scratch stores, until the one settle of
/// every eval to settle (`settle_due`, which the native daemon's drive and
/// the Worker's alarm call) judges each trial, ends it and removes its
/// stores; a settle after it has nothing left to do.
#[tokio::test]
async fn an_eval_is_settled_by_settle_due_alone() {
    let fake = FakeMessages::start(vec![
        Turn::finish_with(nothing()),
        Turn::finish_with(nothing()),
    ])
    .await;
    let d = daemon(&fake).await;
    let aid = d.board(&[("groom", &groom_eval(2, &["quick"]))]).await;
    let (s, v) = d.go(&aid, json!({})).await;
    assert_eq!(s, 201, "{v}");
    let eval = v["eval"]["eval"].as_str().unwrap().to_string();
    let store =
        |n: u32| clax_server::pack_evals::scratch_path(&d.ts.home, &format!("{eval}/{n}")).unwrap();
    assert!(store(1).exists() && store(2).exists(), "made at the start");
    assert_eq!(
        d.state.trial_stores.evals().unwrap(),
        std::slice::from_ref(&eval)
    );
    d.driver.run_until_idle(BUDGET).await;
    for t in d.ts.store.pack_eval_trials(&eval).unwrap() {
        let run =
            d.ts.store
                .run(t.run_id.as_deref().unwrap())
                .unwrap()
                .unwrap();
        assert!(run.status.is_terminal(), "{run:?}");
        assert_eq!(t.verdict, None, "nothing judged it: {t:?}");
    }
    let row = d.ts.store.pack_eval(&eval).unwrap().unwrap();
    assert_eq!(row.status, EvalStatus::Running);
    assert!(store(1).exists() && store(2).exists());
    let left = clax_server::pack_evals::settle_due(&d.state).await;
    assert!(left.is_done(), "{left:?}");
    let trials = d.ts.store.pack_eval_trials(&eval).unwrap();
    assert!(
        trials
            .iter()
            .all(|t| t.verdict == Some(TrialVerdict::Failed)),
        "{trials:?}"
    );
    let row = d.ts.store.pack_eval(&eval).unwrap().unwrap();
    assert_eq!(row.status, EvalStatus::Ended);
    assert!(!store(1).exists() && !store(2).exists(), "removed");
    assert!(d.state.trial_stores.evals().unwrap().is_empty());
    assert!(
        clax_server::pack_evals::settle_due(&d.state)
            .await
            .is_done()
    );
}

/// A settle cut short after it ended its eval and before it removed the
/// eval's scratch stores (the Worker's alarm drops its timed work when
/// ClaxBot's drive ends first), or whose removal failed, leaves stores
/// of an eval with nothing to settle: the next `settle_due` removes them.
#[tokio::test]
async fn an_ended_evals_stores_left_behind_go_at_the_next_settle() {
    let fake = FakeMessages::start(vec![Turn::finish_with(nothing())]).await;
    let d = daemon(&fake).await;
    let aid = d.board(&[("groom", &groom_eval(1, &["quick"]))]).await;
    let (s, v) = d.go(&aid, json!({})).await;
    assert_eq!(s, 201, "{v}");
    let eval = v["eval"]["eval"].as_str().unwrap().to_string();
    d.driver.run_until_idle(BUDGET).await;
    assert!(
        clax_server::pack_evals::settle_due(&d.state)
            .await
            .is_done()
    );
    let row = d.ts.store.pack_eval(&eval).unwrap().unwrap();
    assert_eq!(row.status, EvalStatus::Ended);
    // What the cut-short settle left.
    d.state
        .trial_stores
        .make(&eval, 1, &Default::default())
        .unwrap();
    assert_eq!(
        d.state.trial_stores.evals().unwrap(),
        std::slice::from_ref(&eval)
    );
    let left = clax_server::pack_evals::settle_due(&d.state).await;
    assert!(left.is_done(), "{left:?}");
    assert!(
        d.state.trial_stores.evals().unwrap().is_empty(),
        "an ended eval's stores are removed"
    );
}

/// An eval cancelled while a trial's run is in a model call, after its
/// trials' runs have each committed steps: it is `cancelled` at once, its
/// stores kept while a run has not ended; the runs stop, and the next
/// settle judges every trial (inconclusive: a stop the agent did not
/// make), keeps it `cancelled`, and removes its stores.
#[tokio::test]
async fn an_eval_cancelled_mid_run_is_judged_to_the_end() {
    let (held, hold) = Turn::held(Turn::finish_with(moved()));
    let fake = FakeMessages::start(vec![
        Turn::script("tu_1", "Move", MOVE_BOTH),
        Turn::script("tu_2", "Move", MOVE_BOTH),
        held,
    ])
    .await;
    let d = daemon(&fake).await;
    let aid = d.board(&[("groom", &groom_eval(2, &["quick"]))]).await;
    let (s, v) = d.go(&aid, json!({})).await;
    assert_eq!(s, 201, "{v}");
    let eval = v["eval"]["eval"].as_str().unwrap().to_string();
    let runs: Vec<String> = v["eval"]["trials"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t.as_object().unwrap()["run"].as_str().unwrap().to_string())
        .collect();
    let driver = d.driver.clone();
    let driving = tokio::spawn(async move { driver.run_until_idle(BUDGET).await });
    // Both runs scripted their moves; one is in its next model call.
    hold.arrived().await;
    for rid in &runs {
        let (run, steps) = d.ts.store.run_with_steps(rid).unwrap().unwrap();
        assert!(!run.status.is_terminal(), "{run:?}");
        assert!(
            steps
                .iter()
                .any(|s| s.kind == StepKind::Script && s.committed_at.is_some()),
            "mid-run: {steps:?}"
        );
    }
    // Cancelled as the route cancels it, read by no one until it is
    // settled.
    let row = clax_server::pack_evals::cancel(&d.state, AuditCtx::DAEMON, &eval)
        .await
        .unwrap();
    assert_eq!(row.status, EvalStatus::Cancelled);
    let store =
        |n: u32| clax_server::pack_evals::scratch_path(&d.ts.home, &format!("{eval}/{n}")).unwrap();
    assert!(
        store(1).exists() && store(2).exists(),
        "kept while runs live"
    );
    driving.await.unwrap();
    hold.release();
    let trials = d.ts.store.pack_eval_trials(&eval).unwrap();
    assert!(trials.iter().all(|t| t.verdict.is_none()), "{trials:?}");
    for rid in &runs {
        let run = d.ts.store.run(rid).unwrap().unwrap();
        assert_eq!(run.status, RunStatus::Stopped, "{run:?}");
    }
    let left = clax_server::pack_evals::settle_due(&d.state).await;
    assert!(left.is_done(), "{left:?}");
    let trials = d.ts.store.pack_eval_trials(&eval).unwrap();
    assert!(
        trials
            .iter()
            .all(|t| t.verdict == Some(TrialVerdict::Inconclusive)),
        "{trials:?}"
    );
    let state = d.state(&aid, &eval).await;
    assert_eq!(state["status"], "cancelled", "{state}");
    assert!(
        state["trials"][0]["why"]
            .as_str()
            .unwrap()
            .contains("its run was stopped"),
        "{state}"
    );
    assert!(!store(1).exists() && !store(2).exists(), "removed");
}

/// On a person's own Clax, a person's agent and a person's browser are
/// refused on every eval route as not who answers for the clax (403
/// `not_permitted`); neither starts or reads an eval.
#[tokio::test]
async fn a_person_and_their_agent_run_no_evals() {
    let fake = FakeMessages::start(vec![]).await;
    let d = daemon_on_lan(&fake).await;
    let aid = d.board(&[("groom", &groom_eval(1, &["quick"]))]).await;
    let c = d.ts.connect_person("Pat", "clax:full").await;
    let sid = c.register("claude", "pat-1").await["id"]
        .as_str()
        .unwrap()
        .to_string();
    let person = d.ts.store.viewer_of_grant(&c.grant_id()).unwrap().id;
    let cookie = format!("clax_viewer={}", d.ts.browser_cookie(&person));
    let base = format!("/api/artifacts/{aid}/packs/board/evals");
    let one = format!("{base}/01JZZZZZZZZZZZZZZZZZZZZZZZ");
    for (method, path, body) in [
        ("POST", &base, Some(json!({"dry_run": true}))),
        ("GET", &base, None),
        ("GET", &one, None),
        ("DELETE", &one, None),
    ] {
        let (s, v) = json_of(c.agent(method, path, Some(&sid), body.clone()).await).await;
        assert_eq!(
            (s, v["error"]["code"].as_str()),
            (403, Some("not_permitted")),
            "the agent: {method} {path}: {v}"
        );
        let r = d.ts.client.request(
            Method::from_bytes(method.as_bytes()).unwrap(),
            format!("{}{path}", d.ts.base),
        );
        let r = match &body {
            Some(b) => r.json(b),
            None => r,
        };
        let (s, v) = json_of(r.header("cookie", &cookie).send().await.unwrap()).await;
        assert_eq!(
            (s, v["error"]["code"].as_str()),
            (403, Some("not_permitted")),
            "the browser: {method} {path}: {v}"
        );
    }
    assert!(d.ts.store.runs_for_person("owner", 10).unwrap().is_empty());
}

/// A trial whose scratch store cannot be read for a reason other than its
/// being gone is not judged: it stays unjudged, to be judged when it can be
/// read, never kept inconclusive for a passing failure.
#[tokio::test]
async fn a_scratch_store_that_cannot_be_read_leaves_its_trial_unjudged() {
    let fake = FakeMessages::start(vec![Turn::finish_with(nothing())]).await;
    let d = daemon(&fake).await;
    let aid = d.board(&[("groom", &groom_eval(1, &["quick"]))]).await;
    let (s, v) = d.go(&aid, json!({})).await;
    assert_eq!(s, 201, "{v}");
    let eval = v["eval"]["eval"].as_str().unwrap().to_string();
    let path = clax_server::pack_evals::scratch_path(&d.ts.home, &format!("{eval}/1")).unwrap();
    std::fs::write(
        &path,
        b"not a database, and not one long enough to be read as one",
    )
    .unwrap();
    d.driver.run_until_idle(BUDGET).await;
    let (s, _) = d
        .send(
            Method::GET,
            &format!("/api/artifacts/{aid}/packs/board/evals/{eval}"),
            None,
        )
        .await;
    assert_ne!(s, 200);
    let trials = d.ts.store.pack_eval_trials(&eval).unwrap();
    assert_eq!(trials[0].verdict, None, "{trials:?}");
}

/// Only the owner and the owner's agents run evals; a pack with no hash in
/// force has none; an unknown case or tier is refused.
#[tokio::test]
async fn who_may_start_an_eval_and_what_is_refused() {
    let fake = FakeMessages::start(vec![]).await;
    let d = daemon(&fake).await;
    let aid = d.board(&[("groom", &groom_eval(1, &["quick"]))]).await;
    // Anonymous: no caller at all.
    let r =
        d.ts.client
            .post(format!(
                "{}/api/artifacts/{aid}/packs/board/evals",
                d.ts.base
            ))
            .json(&json!({}))
            .send()
            .await
            .unwrap();
    let (s, v) = json_of(r).await;
    assert_eq!(
        (s, v["error"]["code"].as_str()),
        (401, Some("no_credential")),
        "{v}"
    );
    // A viewer of this machine who is not the owner: 404 for a clax that
    // does not exist, as anyone is told, then 403.
    let viewer = d.ts.viewer(Some("Vi")).await;
    for (path, want) in [
        ("/api/artifacts/nope/packs/board/evals".to_string(), 404),
        (format!("/api/artifacts/{aid}/packs/board/evals"), 403),
    ] {
        let r =
            d.ts.client
                .get(format!("{}{path}", d.ts.base))
                .header("cookie", format!("clax_viewer={}", viewer.cookie))
                .send()
                .await
                .unwrap();
        let (s, v) = json_of(r).await;
        assert_eq!(s, want, "{path}: {v}");
    }
    let (s, v) = d.start(&aid, json!({"cases": ["nope"]})).await;
    assert_eq!(
        (s, v["error"]["code"].as_str()),
        (400, Some("unknown_case")),
        "{v}"
    );
    let (s, v) = d.start(&aid, json!({"tiers": ["huge"]})).await;
    assert_eq!(
        (s, v["error"]["code"].as_str()),
        (400, Some("invalid_settings")),
        "{v}"
    );
    let (s, v) = d.start(&aid, json!({"tiers": ["complex"]})).await;
    assert_eq!(
        (s, v["error"]["code"].as_str()),
        (400, Some("no_evals")),
        "{v}"
    );
    let (s, _) = d
        .send(
            Method::POST,
            "/api/artifacts/nope/packs/board/evals",
            Some(json!({})),
        )
        .await;
    assert_eq!(s, 404);
    let (s, v) = d
        .send(
            Method::POST,
            &format!("/api/artifacts/{aid}/packs/other/evals"),
            Some(json!({})),
        )
        .await;
    assert_eq!(
        (
            s,
            v["error"]["code"].as_str(),
            v["error"]["message"].as_str()
        ),
        (
            409,
            Some("no_pack"),
            Some("this clax's current version has no pack `other`")
        ),
        "{v}"
    );
    // More trials than a person may have runs live: refused, a dry run
    // too, nothing made.
    let (s, v) = d.start(&aid, json!({"trials": 17, "dry_run": true})).await;
    assert_eq!(
        (s, v["error"]["code"].as_str()),
        (429, Some("too_many_runs")),
        "{v}"
    );
    let (s, v) = d.start(&aid, json!({"trials": u32::MAX})).await;
    assert_eq!(
        (s, v["error"]["code"].as_str()),
        (429, Some("too_many_runs")),
        "{v}"
    );
    let (s, v) = d.start(&aid, json!({"trials": 17})).await;
    assert_eq!(
        (s, v["error"]["code"].as_str()),
        (429, Some("too_many_runs")),
        "{v}"
    );
    assert!(d.ts.store.runs_for_person("owner", 10).unwrap().is_empty());
}

/// A case's tier this Clax has no model for is refused only when the
/// start would run it: a start that asks for other tiers runs those, and
/// the refusal names the tiers this Clax has.
#[tokio::test]
async fn only_the_tiers_a_start_runs_are_checked() {
    let fake = FakeMessages::start(vec![]).await;
    let d = daemon(&fake).await;
    let aid = d
        .board(&[("groom", &groom_eval(1, &["quick", "default", "huge"]))])
        .await;
    let (s, v) = d
        .start(
            &aid,
            json!({"tiers": ["quick", "default"], "dry_run": true}),
        )
        .await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["plan"]["cases"][0]["tiers"], json!(["quick", "default"]));
    let has = "it has quick, default, complex";
    for (body, message) in [
        (
            json!({"dry_run": true}),
            format!("groom: this Clax has no model tier `huge`; {has}"),
        ),
        (
            json!({"tiers": ["huge"], "dry_run": true}),
            format!("this Clax has no model tier `huge`; {has}"),
        ),
    ] {
        let (s, v) = d.start(&aid, body.clone()).await;
        assert_eq!(
            (
                s,
                v["error"]["code"].as_str(),
                v["error"]["message"].as_str()
            ),
            (400, Some("invalid_settings"), Some(message.as_str())),
            "{body}: {v}"
        );
    }
}

/// A start ClaxBot refuses (no model key) is recorded `bot.refused` as its
/// starter, as a run's start is; a dry run is refused alike and records
/// nothing.
#[tokio::test]
async fn a_refused_start_is_recorded_as_its_starter_and_a_dry_run_records_nothing() {
    let fake = FakeMessages::start(vec![]).await;
    let d = daemon(&fake).await;
    let aid = d.board(&[("groom", &groom_eval(1, &["quick"]))]).await;
    let r =
        d.ts.client
            .delete(format!("{}/api/admin/provider/key", d.ts.base))
            .header("cookie", d.ts.owner_cookie());
    assert_eq!(r.send().await.unwrap().status(), 200);
    let refused = || -> Vec<Value> {
        d.ts.store
            .events_after(0, 10_000)
            .unwrap()
            .into_iter()
            .filter(|e| e.kind == "bot.refused")
            .map(|e| serde_json::from_str(&e.actor).unwrap())
            .collect()
    };
    let (s, dry) = d.start(&aid, json!({"dry_run": true})).await;
    assert_eq!(s, 403, "{dry}");
    assert_eq!(refused(), Vec::<Value>::new());
    let (s, v) = d.start(&aid, json!({})).await;
    assert_eq!(
        (s, v["error"]["code"].as_str()),
        (403, dry["error"]["code"].as_str()),
        "{v}"
    );
    let actors = refused();
    assert_eq!(actors.len(), 1, "{actors:?}");
    assert_eq!(actors[0]["type"], json!("owner"), "{actors:?}");
}

/// A trial's scratch store is a file: made and seeded once, it keeps what
/// was written when it is opened again, as a parked or restarted trial
/// opens it, and none is made where none was.
#[test]
fn a_trial_s_store_is_made_once_and_found_again() {
    use clax_store::docs::{BatchOp, BatchWrite};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("evals").join("E").join("1.sqlite");
    let seed: clax_pack::Store = serde_json::from_str(clax_testkit::packs::BACKLOG).unwrap();
    assert!(ScratchDocs::existing(&path).is_err(), "none made");
    let docs = ScratchDocs::at(&path, &seed).unwrap();
    docs.write(vec![BatchWrite {
        path: "cards/c2".into(),
        op: BatchOp::Delete,
        if_version: Some(1),
    }])
    .unwrap();
    drop(docs);
    let again = ScratchDocs::at(&path, &seed).unwrap();
    let held = again.documents().unwrap();
    assert!(!held["cards"].contains_key("c2"), "not seeded again");
    assert_eq!(held["cards"].len(), 2);
    let found = ScratchDocs::existing(&path).unwrap().documents().unwrap();
    assert_eq!(found, held);
}

/// On a hosted Clax the clax's maker stands where the owner stands on a
/// person's own Clax: Mia, who made the board, plans, starts and reads its
/// evals, her agent too; the instance's admin and Bo, to whom she shared
/// it, are refused `not_permitted`, and an admin it was not shared with
/// finds no such clax. Bo's own board's evals are his: Mia's eval is not
/// found there.
#[tokio::test]
async fn on_a_hosted_clax_the_maker_alone_runs_a_pack_s_evals() {
    let fake = FakeMessages::start(vec![]).await;
    let slot = Arc::new(Mutex::new(None));
    let kept = slot.clone();
    let h = clax_testkit::hosted::Hosted::new(START, move |state| {
        *kept.lock().unwrap() = Some(clax_server::bot::driver(state));
    })
    .await;
    h.ts.store
        .set_bot_settings(
            &AuditCtx::DAEMON,
            &[(
                clax_store::bot_settings::Setting::BaseUrl,
                Some(json!(fake.base)),
            )],
        )
        .unwrap();
    let admin = h.owner().await;
    let (s, v) = h
        .api(
            &admin,
            Method::PUT,
            "/api/admin/provider/key",
            Some(json!({"key": KEY})),
        )
        .await;
    assert_eq!(s, 200, "{v}");
    let mia = h.person(&admin, "Mia", None).await;
    let bo = h
        .person(&admin, "Bo", Some(json!("clax:collaborator")))
        .await;
    for b in [&mia, &bo] {
        h.claxbot_for(&admin, b).await;
    }
    let board = |maker: &clax_testkit::hosted::Browser| {
        let (h, maker) = (&h, maker.clone());
        async move {
            let mut files = board_evals_files(&[("groom", &groom_eval(1, &["quick"]))]);
            files["index.html"] = json!({"content": "<p>board</p>"});
            h.made_by(&maker, "Board", files).await.unwrap()
        }
    };
    let aid = board(&mia).await;
    let evals = format!("/api/artifacts/{aid}/packs/board/evals");
    // An admin it was not shared with: no such clax.
    let (s, v) = h.api(&admin, Method::GET, &evals, None).await;
    assert_eq!(s, 404, "{v}");
    h.share(&mia, &aid, &admin, "editor").await;
    h.share(&mia, &aid, &bo, "editor").await;
    let dry = json!({"dry_run": true});
    let (s, v) = h.api(&mia, Method::POST, &evals, Some(dry.clone())).await;
    assert_eq!(s, 200, "{v}");
    let mut go = json!({});
    go["hash"] = v["plan"]["hash"].clone();
    go["max_credits"] = v["plan"]["max_credits"].clone();
    let (s, v) = h.api(&mia, Method::POST, &evals, Some(go)).await;
    assert_eq!(s, 201, "{v}");
    let eval = v["eval"]["eval"].as_str().unwrap().to_string();
    let one = format!("{evals}/{eval}");
    let (s, v) = h.api(&mia, Method::GET, &evals, None).await;
    assert_eq!(
        (s, v["evals"][0]["eval"].as_str()),
        (200, Some(eval.as_str())),
        "{v}"
    );
    assert_eq!(h.api(&mia, Method::GET, &one, None).await.0, 200);
    // Her agent, as her.
    let (s, v) = h
        .api(
            &mia,
            Method::POST,
            "/api/hosted/agent-tokens",
            Some(json!({"label": "laptop"})),
        )
        .await;
    assert_eq!(s, 201, "{v}");
    let token = v["token"].as_str().unwrap().to_string();
    let r =
        h.ts.client
            .get(format!("{}{evals}", h.ts.base))
            .header(
                reqwest::header::HOST,
                format!("localhost:{}", h.ts.addr.port()),
            )
            .bearer_auth(&token);
    let (s, v) = json_of(r.send().await.unwrap()).await;
    assert_eq!(s, 200, "her agent: {v}");
    for (who, b) in [("the admin", &admin), ("Bo", &bo)] {
        for (m, path, body) in [
            (Method::POST, &evals, Some(dry.clone())),
            (Method::GET, &evals, None),
            (Method::GET, &one, None),
            (Method::DELETE, &one, None),
        ] {
            let (s, v) = h.api(b, m.clone(), path, body).await;
            assert_eq!(
                (s, v["error"]["code"].as_str()),
                (403, Some("not_permitted")),
                "{who}: {m} {path}: {v}"
            );
        }
    }
    let bos = board(&bo).await;
    let (s, v) = h
        .api(
            &bo,
            Method::GET,
            &format!("/api/artifacts/{bos}/packs/board/evals"),
            None,
        )
        .await;
    assert_eq!((s, &v["evals"]), (200, &json!([])), "{v}");
    let (s, v) = h
        .api(
            &bo,
            Method::GET,
            &format!("/api/artifacts/{bos}/packs/board/evals/{eval}"),
            None,
        )
        .await;
    assert_eq!(s, 404, "{v}");
}
