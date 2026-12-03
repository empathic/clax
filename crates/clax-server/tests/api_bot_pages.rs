//! The `bot` capability end to end over a clax's site
//! (`clax_server::routes::bot_pages`, `clax_bot::page_calls`): the board's
//! page registers to answer `board.selection` and `board.ask`, starts an
//! agent of its pack, and answers its run's calls; the refusals, a hostile
//! page's answers, a page that is not open, closes mid-call or is replaced
//! by another tab, and a capability withdrawn while a run goes on.
//!
//! The page's long-polls and the run's waits are on the pages' hub's
//! sleeper, which only the test fires ([`ManualSleeper`]), and its clock is
//! the test's ([`ManualClock`]): nothing waits on time.

use clax_core::audit::AuditCtx;
use clax_core::working::ManualClock;
use clax_store::bot_runs::Bindings;
use clax_testkit::fake_messages::{FakeMessages, Turn};
use clax_testkit::packs::board_files;
use clax_testkit::remotes::json_of;
use clax_testkit::{ManualSleeper, TestServer};
use reqwest::Method;
use reqwest::header::{COOKIE, HOST, ORIGIN};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const KEY: &str = "sk-ant-api03-BOTPAGESTESTKEY-abcd";
const START: &str = "2026-12-01T00:00:00Z";
/// The time a driver is given to become idle; no test comes near it.
const BUDGET: Duration = Duration::from_secs(3600);
/// How long a page's `serve` asks to be held: the hub's sleeper holds it
/// until something is due for the page.
const HOLD_MS: u64 = 5_000;
/// The daemon's deadline of a call that does not wait
/// (`clax_bot::Delivery::DAEMON`).
const CALL_TIMEOUT: Duration = Duration::from_secs(30);
/// How long a script waits on a call that waits before its run parks
/// (`clax_bot::Delivery::DAEMON`).
const PARK_AFTER: Duration = Duration::from_secs(10);

/// An agent of the board pack that holds the page's operations.
const PICKER: &str = r#"{"kind": "task", "allow": ["board.selection", "board.ask", "board.cards"], "model": "quick", "words": "You pick cards."}"#;
/// An agent of the board pack that holds the page's writes.
const PINNER: &str = r#"{"kind": "task", "allow": ["board.pin", "board.confirm", "board.ask"], "model": "quick", "words": "You pin cards."}"#;

/// The board's surface with two operations the page answers that write:
/// `pin` (the page's list) and `confirm` (tagged `@waits`).
fn surface() -> String {
    let base = clax_testkit::packs::BOARD
        .iter()
        .find(|(p, _)| *p == "packs/board/surface.d.ts")
        .unwrap()
        .1;
    base.replacen(
        "  selection(): Promise<string[]>;\n",
        "  selection(): Promise<string[]>;\n  /** Pins a card in the viewer's page. @write */\n  pin(id: string): Promise<string>;\n  /** Moves a card once the viewer confirms it in the page. @write @waits */\n  confirm(id: string): Promise<string>;\n",
        1,
    )
}

struct Daemon {
    ts: TestServer,
    driver: Arc<clax_bot::Driver>,
    clock: Arc<ManualClock>,
    sleeper: Arc<ManualSleeper>,
}

async fn daemon(fake: &FakeMessages) -> Daemon {
    let clock = Arc::new(ManualClock::at(START));
    let sleeper = Arc::new(ManualSleeper::default());
    let slot = Arc::new(Mutex::new(None));
    let (s, kept) = (sleeper.clone(), slot.clone());
    let ts = TestServer::spawn_with_clock_and(clock.clone(), move |state| {
        state.bot_pages.set_sleeper(s);
        *kept.lock().unwrap() = Some(clax_server::bot::driver(state));
    })
    .await;
    let driver = slot.lock().unwrap().take().expect("a driver");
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
        clock,
        sleeper,
    }
}

/// The board clax's files declaring `bot` as `bot`, with the picker agent.
fn files(bot: Option<Value>, n: u32) -> Value {
    let mut caps = json!({"db": {}});
    if let Some(b) = bot {
        caps["bot"] = b;
    }
    let clax = json!({"capabilities": caps, "bot": {"packs": ["board"]}}).to_string();
    let surface = surface();
    let manifest = clax_testkit::packs::BOARD
        .iter()
        .find(|(p, _)| *p == "packs/board/pack.json")
        .unwrap()
        .1
        .replace(
            r#""page": ["selection"]"#,
            r#""page": ["selection", "pin"]"#,
        );
    let mut files = board_files(&[
        ("clax.json", Some(clax.as_str())),
        ("packs/board/agents/picker.json", Some(PICKER)),
        ("packs/board/agents/pinner.json", Some(PINNER)),
        ("packs/board/surface.d.ts", Some(surface.as_str())),
        ("packs/board/pack.json", Some(manifest.as_str())),
    ]);
    files["index.html"] = json!({"content": format!("<p>board {n}</p>")});
    files
}

impl Daemon {
    /// A route of the public host as the owner's agent.
    async fn api(&self, m: Method, path: &str, body: Option<Value>) -> (u16, Value) {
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

    /// The board clax declaring `bot` as `bot`, its pack approved and,
    /// when `approve_bot`, its capabilities: its ID.
    async fn board(&self, bot: Option<Value>, approve_bot: bool) -> String {
        let (s, v) = self
            .api(
                Method::POST,
                "/api/artifacts",
                Some(json!({"title": "Board", "files": files(bot, 1)})),
            )
            .await;
        assert_eq!(s, 201, "{v}");
        let aid = v["artifact"]["id"].as_str().unwrap().to_string();
        for (path, data) in [
            ("cards/c1", json!({"title": "Spec", "column": "Backlog"})),
            ("columns/Backlog", json!({"position": 0})),
        ] {
            let (s, v) = self
                .api(
                    Method::PUT,
                    &format!("/api/artifacts/{aid}/docs/{path}"),
                    Some(json!({"data": data})),
                )
                .await;
            assert_eq!(s, 200, "{path}: {v}");
        }
        self.approve_pack(&aid, 1).await;
        if approve_bot {
            self.approve_caps(&aid).await;
        }
        aid
    }

    async fn approve_pack(&self, aid: &str, version: u32) {
        let (_, packs) = self
            .api(
                Method::GET,
                &format!("/api/artifacts/{aid}/pack-approvals"),
                None,
            )
            .await;
        let hash = packs["packs"][0]["hash"].as_str().unwrap().to_string();
        let (s, v) = self
            .api(
                Method::PUT,
                &format!("/api/artifacts/{aid}/pack-approvals/board"),
                Some(json!({"version": version, "hash": hash})),
            )
            .await;
        assert_eq!(s, 200, "{v}");
    }

    async fn approve_caps(&self, aid: &str) {
        let (_, a) = self
            .api(Method::GET, &format!("/api/artifacts/{aid}"), None)
            .await;
        let p = &a["artifact"]["pending_capabilities"];
        let (s, v) = self
            .api(
                Method::PUT,
                &format!("/api/artifacts/{aid}/capability-approval"),
                Some(
                    json!({"version": p["version"], "declaration_sha256": p["declaration_sha256"]}),
                ),
            )
            .await;
        assert_eq!(s, 200, "{v}");
    }

    async fn page(&self, aid: &str) -> Page<'_> {
        Page {
            d: self,
            aid: aid.to_string(),
            cookie: Some(self.ts.site_cookie(aid).await),
        }
    }

    fn bindings(&self, rid: &str) -> Bindings {
        let (_, made, _) = self.ts.store.run_with_steps_as_made(rid).unwrap().unwrap();
        made.bindings().unwrap()
    }

    fn script_value(&self, rid: &str) -> Value {
        let (_, steps) = self.ts.store.run_with_steps(rid).unwrap().unwrap();
        let step = steps
            .iter()
            .find(|s| s.kind == clax_store::bot_runs::StepKind::Script)
            .expect("a script step");
        step.payload.as_ref().expect("committed")["outcome"]["value"].clone()
    }

    fn spawn_driver(&self) -> tokio::task::JoinHandle<()> {
        let driver = self.driver.clone();
        tokio::spawn(async move {
            driver.run_until_idle(BUDGET).await;
        })
    }
}

/// A clax's page, on its site, as the owner's browser there.
struct Page<'a> {
    d: &'a Daemon,
    aid: String,
    cookie: Option<String>,
}

impl Page<'_> {
    async fn send(&self, m: Method, path: &str, body: Option<Value>) -> (u16, Value) {
        let host = self.d.ts.site_host(&self.aid);
        let mut r = self
            .d
            .ts
            .client
            .request(m, format!("{}/_clax/api/{path}", self.d.ts.base))
            .header(HOST, &host)
            .header(ORIGIN, format!("http://{host}"));
        if let Some(c) = &self.cookie {
            r = r.header(COOKIE, c);
        }
        if let Some(b) = body {
            r = r.json(&b);
        }
        let res = r.send().await.unwrap();
        let s = res.status().as_u16();
        (s, res.json().await.unwrap_or(Value::Null))
    }

    async fn register(&self, operations: &[&str]) -> String {
        let (s, v) = self
            .send(
                Method::POST,
                "bot/pages",
                Some(json!({"pack": "board", "operations": operations})),
            )
            .await;
        assert_eq!(s, 200, "{v}");
        v["registration"].as_str().unwrap().to_string()
    }

    async fn start(&self, registration: &str, agent: &str) -> (u16, Value) {
        self.send(
            Method::POST,
            "bot/runs",
            Some(json!({"agent": agent, "request": {"ask": "Pick"}, "registration": registration})),
        )
        .await
    }

    /// One `serve` of `registration` with `answers`, held up to `wait_ms`.
    async fn serve(&self, registration: &str, wait_ms: u64, answers: Vec<Value>) -> Value {
        let (s, v) = self
            .send(
                Method::POST,
                &format!("bot/pages/{registration}/serve"),
                Some(json!({"wait_ms": wait_ms, "answers": answers})),
            )
            .await;
        assert_eq!(s, 200, "{v}");
        v
    }

    /// Serves `registration` until a call is delivered: that call, and
    /// every delivery seen before and with it.
    async fn serve_until_call(&self, registration: &str) -> (Value, Vec<Value>) {
        let mut seen = Vec::new();
        loop {
            let v = self.serve(registration, HOLD_MS, vec![]).await;
            let calls = v["calls"].as_array().cloned().unwrap_or_default();
            let call = calls
                .iter()
                .find(|c| ["read", "write", "effect"].contains(&c["call"].as_str().unwrap_or("")))
                .cloned();
            seen.extend(calls);
            if let Some(call) = call {
                return (call, seen);
            }
        }
    }
}

fn outcome() -> Value {
    json!({"summary": "Picked.", "moved": []})
}

const SELECT: &str = "return await clax.board.selection();";

/// The done-when: the page starts an agent and answers `board.selection`;
/// the run holds nothing of Clax's own, is told to the page as it goes and
/// when it ends, and the page is asked once.
#[tokio::test]
async fn a_page_starts_an_agent_and_answers_its_selection() {
    let fake = FakeMessages::start(vec![
        Turn::script("tu_1", "Pick", SELECT),
        Turn::finish_with(outcome()),
    ])
    .await;
    let d = daemon(&fake).await;
    let aid = d.board(Some(json!({})), true).await;
    let page = d.page(&aid).await;
    let reg = page.register(&["board.selection"]).await;
    let (s, v) = page.start(&reg, "board/picker").await;
    assert_eq!(s, 201, "{v}");
    let rid = v["run"]["id"].as_str().unwrap().to_string();
    assert_eq!(v["run"]["agent"], "board/picker");
    // Nothing of Clax's own: a page's run cannot edit its clax.
    let b = d.bindings(&rid);
    assert!(b.of("clax").is_none(), "no draft, publish or files");
    let board = b.of("board").unwrap();
    let mut ops = board.operations().unwrap().to_vec();
    ops.sort();
    assert_eq!(ops, ["board.ask", "board.cards", "board.selection"]);
    assert_eq!(
        clax_bot::library::started_by_page(board.scope()).as_deref(),
        Some(reg.as_str())
    );
    let ticking = d.spawn_driver();
    let (call, seen) = page.serve_until_call(&reg).await;
    // The page is told the operation, its arguments and the run: never
    // the run's request or its words.
    assert_eq!(
        (call["op"].as_str(), call["call"].as_str()),
        (Some("selection"), Some("read"))
    );
    assert_eq!(call["run"], rid);
    let told = ["args", "call", "expires_in_ms", "id", "key", "op", "run"];
    assert!(
        call.as_object()
            .unwrap()
            .keys()
            .all(|k| told.contains(&k.as_str())),
        "{call}"
    );
    assert!(!call.to_string().contains("Pick"), "{call}");
    // Its run's first step is told as an event.
    assert!(
        seen.iter()
            .any(|d| d["call"] == "event" && d["run"] == rid && d["event"]["type"] == "step"),
        "{seen:?}"
    );
    page.serve(&reg, 0, vec![json!({"id": call["id"], "result": ["c1"]})])
        .await;
    ticking.await.unwrap();
    assert_eq!(d.script_value(&rid), json!(["c1"]));
    let (s, v) = page
        .send(Method::GET, &format!("bot/runs/{rid}"), None)
        .await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(
        (v["run"]["status"].as_str(), &v["run"]["result"]),
        (Some("finished"), &outcome())
    );
    // The page is told the run ended, with its result, and nothing more
    // once it has said it has it.
    let told = page.serve(&reg, 0, vec![]).await;
    let ended = told["calls"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["call"] == "ended")
        .cloned()
        .unwrap_or_else(|| panic!("{told}"));
    assert_eq!((&ended["run"], &ended["result"]), (&json!(rid), &outcome()));
    assert!(ended["end"].get("finished").is_some(), "{ended}");
    let after = page
        .serve(&reg, 0, vec![json!({"id": ended["id"], "result": null})])
        .await;
    assert!(
        !after["calls"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["call"] == "ended" || d["call"] == "read"),
        "{after}"
    );
    // Cancelling a finished run: it stays finished.
    let (s, _) = page
        .send(Method::POST, &format!("bot/runs/{rid}/cancel"), None)
        .await;
    assert_ne!(s, 404);
}

/// Who may, and what a page may register and start.
#[tokio::test]
async fn a_page_is_refused_what_its_clax_and_viewer_do_not_allow() {
    let fake = FakeMessages::start(vec![]).await;
    let d = daemon(&fake).await;
    // Not declared.
    let plain = d.board(None, false).await;
    let page = d.page(&plain).await;
    let (s, v) = page
        .send(
            Method::POST,
            "bot/pages",
            Some(json!({"pack": "board", "operations": []})),
        )
        .await;
    assert_eq!(
        (s, v["error"]["code"].as_str()),
        (403, Some("not_declared")),
        "{v}"
    );
    // Declared, waiting for approval: nothing starts, nothing is spent.
    let waiting = d.board(Some(json!({})), false).await;
    let page = d.page(&waiting).await;
    let (s, v) = page
        .send(
            Method::POST,
            "bot/pages",
            Some(json!({"pack": "board", "operations": []})),
        )
        .await;
    assert_eq!(
        (s, v["error"]["code"].as_str()),
        (403, Some("not_approved")),
        "{v}"
    );
    let (s, v) = page
        .send(
            Method::POST,
            "bot/runs",
            Some(json!({"agent": "board/picker", "request": {"ask": "x"}, "registration": "0".repeat(32)})),
        )
        .await;
    assert_eq!(
        (s, v["error"]["code"].as_str()),
        (403, Some("not_approved")),
        "{v}"
    );
    // Approved.
    let aid = d.board(Some(json!({})), true).await;
    let page = d.page(&aid).await;
    // An operation the library answers is not the page's.
    let (s, v) = page
        .send(
            Method::POST,
            "bot/pages",
            Some(json!({"pack": "board", "operations": ["board.move"]})),
        )
        .await;
    assert_eq!(
        (s, v["error"]["code"].as_str()),
        (400, Some("not_page_operation")),
        "{v}"
    );
    // Another pack's operation, and a pack the clax has not.
    let (s, v) = page
        .send(
            Method::POST,
            "bot/pages",
            Some(json!({"pack": "board", "operations": ["other.ping"]})),
        )
        .await;
    assert_eq!(
        (s, v["error"]["code"].as_str()),
        (400, Some("invalid_request")),
        "{v}"
    );
    let (s, v) = page
        .send(
            Method::POST,
            "bot/pages",
            Some(json!({"pack": "sprints", "operations": []})),
        )
        .await;
    assert_eq!(
        (s, v["error"]["code"].as_str()),
        (404, Some("unknown_pack")),
        "{v}"
    );
    assert_eq!(
        v["error"]["message"], "this clax has no pack `sprints`",
        "{v}"
    );
    let reg = page.register(&["board.selection"]).await;
    // Another clax's page cannot serve, start for or go on as this
    // page's registration.
    let other = d.board(Some(json!({})), true).await;
    let elsewhere = d.page(&other).await;
    let (s, v) = elsewhere
        .send(
            Method::POST,
            &format!("bot/pages/{reg}/serve"),
            Some(json!({"wait_ms": 0})),
        )
        .await;
    assert_eq!(
        (s, v["error"]["code"].as_str()),
        (404, Some("unknown_registration")),
        "{v}"
    );
    let (s, v) = elsewhere.start(&reg, "board/picker").await;
    assert_eq!(
        (s, v["error"]["code"].as_str()),
        (404, Some("unknown_registration")),
        "{v}"
    );
    let (s, v) = elsewhere
        .send(
            Method::POST,
            "bot/pages",
            Some(json!({"pack": "board", "registration": reg, "operations": []})),
        )
        .await;
    assert_eq!(
        (s, v["error"]["code"].as_str()),
        (404, Some("unknown_registration")),
        "{v}"
    );
    // A body that names the registration itself is refused.
    let (s, v) = page
        .send(
            Method::POST,
            &format!("bot/pages/{reg}/serve"),
            Some(json!({"wait_ms": 0, "registration": reg})),
        )
        .await;
    assert_eq!(
        (s, v["error"]["code"].as_str()),
        (400, Some("invalid_request")),
        "{v}"
    );
    // A page with no site session is no one: the site refuses it.
    let anon = Page {
        d: &d,
        aid: aid.clone(),
        cookie: None,
    };
    let (s, _) = anon
        .send(
            Method::POST,
            "bot/pages",
            Some(json!({"pack": "board", "operations": []})),
        )
        .await;
    assert!(s == 401 || s == 403, "{s}");
    // Who pays: the author, which nothing bounds yet: refused, nothing
    // started, nothing spent; nor was anything for the clax waiting for
    // approval.
    let author = d.board(Some(json!({"pays": "author"})), true).await;
    let payer = d.page(&author).await;
    let reg_author = payer.register(&[]).await;
    let (s, v) = payer.start(&reg_author, "board/picker").await;
    assert_eq!(
        (s, v["error"]["code"].as_str()),
        (403, Some("author_pays_unavailable")),
        "{v}"
    );
    d.driver.run_until_idle(BUDGET).await;
    assert!(fake.requests().is_empty(), "nothing was spent");
    // A run the owner's agent started is not the page's to read.
    let (s, v) = d
        .api(
            Method::POST,
            &format!("/api/artifacts/{aid}/agent-runs"),
            Some(json!({"agent": "board/picker", "request": {"ask": "x"}})),
        )
        .await;
    assert_eq!(s, 201, "{v}");
    let rid = v["run"]["id"].as_str().unwrap();
    let (s, v) = page
        .send(Method::GET, &format!("bot/runs/{rid}"), None)
        .await;
    assert_eq!(
        (s, v["error"]["code"].as_str()),
        (404, Some("unknown_run")),
        "{v}"
    );
    // No public route is the page routes' twin.
    let (s, _) = d
        .api(
            Method::POST,
            &format!("/api/artifacts/{aid}/bot/pages"),
            Some(json!({})),
        )
        .await;
    assert_eq!(s, 404);
}

const TWICE: &str = "const out = {};\n\
    for (const k of [\"a\", \"b\"]) { try { out[k] = await clax.board.selection(); } catch (e) { out[k] = e.code; } }\n\
    return out;";

/// What a hostile page answers is checked before a run sees it: a value
/// not of the result's type and one past the result limit settle
/// `invalid_result`; an answer again, or for no call of its own, is
/// ignored.
#[tokio::test]
async fn a_hostile_page_s_answers_reach_the_run_as_invalid_results() {
    let fake = FakeMessages::start(vec![
        Turn::script("tu_1", "Pick twice", TWICE),
        Turn::finish_with(outcome()),
    ])
    .await;
    let d = daemon(&fake).await;
    let aid = d.board(Some(json!({})), true).await;
    let page = d.page(&aid).await;
    let reg = page.register(&["board.selection"]).await;
    let (s, v) = page.start(&reg, "board/picker").await;
    assert_eq!(s, 201, "{v}");
    let rid = v["run"]["id"].as_str().unwrap().to_string();
    let ticking = d.spawn_driver();
    let (first, _) = page.serve_until_call(&reg).await;
    let answered = page
        .serve(
            &reg,
            0,
            vec![
                json!({"id": first["id"], "result": 5}),
                json!({"id": "not-a-call", "result": ["c1"]}),
            ],
        )
        .await;
    assert_eq!(answered["ignored"], json!(["not-a-call"]), "{answered}");
    let (second, _) = page.serve_until_call(&reg).await;
    assert_ne!(second["id"], first["id"]);
    // A replay of the first answer is not taken.
    let big = vec![json!("x".repeat(1024)); 1100];
    let answered = page
        .serve(
            &reg,
            0,
            vec![
                json!({"id": first["id"], "result": ["c1"]}),
                json!({"id": second["id"], "result": big}),
            ],
        )
        .await;
    assert_eq!(answered["ignored"], json!([first["id"]]), "{answered}");
    ticking.await.unwrap();
    assert_eq!(
        d.script_value(&rid),
        json!({"a": "invalid_result", "b": "invalid_result"})
    );
}

const ASKS: &str = "const out = {};\n\
    try { out.sel = await clax.board.selection(); } catch (e) { out.sel = e.code; }\n\
    out.ask = await clax.board.ask(\"Which card?\");\n\
    return out;";

/// With no page of the viewer's open, a read is `unavailable` and a call
/// that waits parks the run; the page that opens wakes it and is asked.
#[tokio::test]
async fn a_run_waits_for_its_viewer_s_page_to_open() {
    let fake = FakeMessages::start(vec![
        Turn::script("tu_1", "Ask", ASKS),
        Turn::finish_with(outcome()),
    ])
    .await;
    let d = daemon(&fake).await;
    let aid = d.board(Some(json!({})), true).await;
    // The owner's agent starts it: no page is open.
    let (s, v) = d
        .api(
            Method::POST,
            &format!("/api/artifacts/{aid}/agent-runs"),
            Some(json!({"agent": "board/picker", "request": {"ask": "Pick"}})),
        )
        .await;
    assert_eq!(s, 201, "{v}");
    let rid = v["run"]["id"].as_str().unwrap().to_string();
    d.driver.run_until_idle(BUDGET).await;
    let run = d.ts.store.run(&rid).unwrap().unwrap();
    assert_eq!(run.status.as_str(), "parked");
    assert_eq!(fake.requests().len(), 1, "one turn so far");
    // The page opens: the run is woken, and its question is the page's.
    let page = d.page(&aid).await;
    let reg = page.register(&["board.selection", "board.ask"]).await;
    let ticking = d.spawn_driver();
    let (call, _) = page.serve_until_call(&reg).await;
    assert_eq!(call["op"], "ask");
    assert_eq!(call["args"][0], "Which card?");
    page.serve(
        &reg,
        0,
        vec![json!({"id": call["id"], "result": "The spec"})],
    )
    .await;
    ticking.await.unwrap();
    // The read made while no page was open stays as it was answered.
    assert_eq!(
        d.script_value(&rid),
        json!({"sel": "unavailable", "ask": "The spec"})
    );
}

/// A page that takes a call and closes: a read it was sent and did not
/// accept is offered to the viewer's next page; with none, the call is
/// `expired` at its deadline.
#[tokio::test]
async fn a_closed_page_s_call_goes_to_the_next_page_or_expires() {
    let fake = FakeMessages::start(vec![
        Turn::script("tu_1", "Pick twice", TWICE),
        Turn::finish_with(outcome()),
    ])
    .await;
    let d = daemon(&fake).await;
    let aid = d.board(Some(json!({})), true).await;
    let tab_a = d.page(&aid).await;
    let reg_a = tab_a.register(&["board.selection"]).await;
    let (s, v) = tab_a.start(&reg_a, "board/picker").await;
    assert_eq!(s, 201, "{v}");
    let rid = v["run"]["id"].as_str().unwrap().to_string();
    let ticking = d.spawn_driver();
    let (first, _) = tab_a.serve_until_call(&reg_a).await;
    // Tab A closes: once it is no longer connected, tab B opens.
    d.clock.advance(16);
    let tab_b = d.page(&aid).await;
    let reg_b = tab_b.register(&["board.selection"]).await;
    assert_ne!(reg_a, reg_b);
    let offered = tab_b.serve(&reg_b, 0, vec![]).await;
    let again = offered["calls"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["call"] == "read")
        .cloned()
        .unwrap_or_else(|| panic!("{offered}"));
    assert_eq!(again["id"], first["id"], "the same call, offered to tab B");
    tab_b
        .serve(
            &reg_b,
            0,
            vec![json!({"id": again["id"], "result": ["c2"]})],
        )
        .await;
    // Tab B takes the second call and closes too, with no page after it:
    // the call comes to its deadline unanswered.
    let (second, _) = tab_b.serve_until_call(&reg_b).await;
    assert_eq!(second["op"], "selection");
    d.sleeper.wait_for(CALL_TIMEOUT, 1).await;
    d.clock.advance(31);
    d.sleeper.fire(CALL_TIMEOUT);
    ticking.await.unwrap();
    assert_eq!(d.script_value(&rid), json!({"a": ["c2"], "b": "expired"}));
}

/// `bot` withdrawn after a run started: the run's next page call is
/// `forbidden`, nothing is sent, and the page is refused.
#[tokio::test]
async fn a_withdrawn_bot_refuses_the_next_page_call() {
    let fake = FakeMessages::start(vec![
        Turn::script(
            "tu_1",
            "Pick",
            "try { return await clax.board.selection(); } catch (e) { return e.code; }",
        ),
        Turn::finish_with(outcome()),
    ])
    .await;
    let d = daemon(&fake).await;
    let aid = d.board(Some(json!({})), true).await;
    let page = d.page(&aid).await;
    let reg = page.register(&["board.selection"]).await;
    let (s, v) = page.start(&reg, "board/picker").await;
    assert_eq!(s, 201, "{v}");
    let rid = v["run"]["id"].as_str().unwrap().to_string();
    // A version that no longer declares `bot`.
    let (s, v) = d
        .api(
            Method::POST,
            &format!("/api/artifacts/{aid}/versions"),
            Some(json!({"if_version": 1, "files": files(None, 2)})),
        )
        .await;
    assert!(s == 200 || s == 201, "{s}: {v}");
    d.driver.run_until_idle(BUDGET).await;
    // Withdrawn, `bot` answers no call: at once, nothing sent.
    assert_eq!(d.script_value(&rid), json!("unavailable"));
    let (s, v) = page
        .send(
            Method::POST,
            &format!("bot/pages/{reg}/serve"),
            Some(json!({"wait_ms": 0})),
        )
        .await;
    assert_eq!(
        (s, v["error"]["code"].as_str()),
        (403, Some("not_declared")),
        "{v}"
    );
}

const PIN: &str = "try { return await clax.board.pin(\"c1\"); } catch (e) { return e.code; }";

/// A page's write runs its handler at most once: the page takes it
/// (`accepted`) before it runs, a second `accepted` (a reloaded page going
/// on as the registration, or a tab that cloned it) is not taken, the call
/// is never delivered again, and a page that goes away after taking it
/// leaves the run `unknown_outcome`.
#[tokio::test]
async fn a_page_write_is_taken_once_and_a_page_gone_after_taking_it_is_an_unknown_outcome() {
    let fake = FakeMessages::start(vec![
        Turn::script("tu_1", "Pin", PIN),
        Turn::finish_with(outcome()),
    ])
    .await;
    let d = daemon(&fake).await;
    let aid = d.board(Some(json!({})), true).await;
    let page = d.page(&aid).await;
    let reg = page.register(&["board.pin"]).await;
    let (s, v) = page.start(&reg, "board/pinner").await;
    assert_eq!(s, 201, "{v}");
    let rid = v["run"]["id"].as_str().unwrap().to_string();
    let ticking = d.spawn_driver();
    let (call, _) = page.serve_until_call(&reg).await;
    assert_eq!(
        (call["op"].as_str(), call["call"].as_str()),
        (Some("pin"), Some("write"))
    );
    let taken = page
        .serve(&reg, 0, vec![json!({"id": call["id"], "accepted": true})])
        .await;
    assert!(
        taken["ignored"].as_array().is_none_or(Vec::is_empty),
        "{taken}"
    );
    // The page reloads: it goes on as its registration, takes nothing
    // again, and is not delivered the call again.
    let (s, v) = page
        .send(
            Method::POST,
            "bot/pages",
            Some(json!({"pack": "board", "registration": reg, "operations": ["board.pin"]})),
        )
        .await;
    assert_eq!(
        (s, v["registration"].as_str()),
        (200, Some(reg.as_str())),
        "{v}"
    );
    let again = page
        .serve(&reg, 0, vec![json!({"id": call["id"], "accepted": true})])
        .await;
    assert_eq!(again["ignored"], json!([call["id"]]), "{again}");
    assert!(
        !again["calls"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["id"] == call["id"]),
        "{again}"
    );
    // The page goes away without answering: the call's deadline.
    d.sleeper.wait_for(CALL_TIMEOUT, 1).await;
    d.clock.advance(31);
    d.sleeper.fire(CALL_TIMEOUT);
    ticking.await.unwrap();
    assert_eq!(d.script_value(&rid), json!("unknown_outcome"));
}

const ASK_AND_CONFIRM: &str = "const out = {};\n\
    try { out.ask = await clax.board.ask(\"Which?\"); } catch (e) { out.ask = e.code; }\n\
    try { out.confirm = await clax.board.confirm(\"c1\"); } catch (e) { out.confirm = e.code; }\n\
    return out;";

/// The daemon starts again while its runs wait on a page: the page that
/// registers on the new daemon is offered the question it had been sent
/// (a read), and the write it had been sent is never sent again: it is
/// `unknown_outcome` at once.
#[tokio::test]
async fn after_a_restart_a_page_takes_over_its_reads_and_its_sent_writes_are_unknown_outcomes() {
    let fake = FakeMessages::start(vec![
        Turn::script("tu_1", "Ask and confirm", ASK_AND_CONFIRM),
        Turn::finish_with(outcome()),
    ])
    .await;
    let d = daemon(&fake).await;
    let aid = d.board(Some(json!({})), true).await;
    let page = d.page(&aid).await;
    let reg = page.register(&["board.ask", "board.confirm"]).await;
    let (s, v) = page.start(&reg, "board/pinner").await;
    assert_eq!(s, 201, "{v}");
    let rid = v["run"]["id"].as_str().unwrap().to_string();
    let ticking = d.spawn_driver();
    let (ask, _) = page.serve_until_call(&reg).await;
    assert_eq!(ask["op"], "ask");
    // The question parks the run (it waits); the daemon stops.
    d.sleeper.wait_for(PARK_AFTER, 1).await;
    d.clock.advance(10);
    d.sleeper.fire(PARK_AFTER);
    ticking.await.unwrap();
    assert_eq!(
        d.ts.store.run(&rid).unwrap().unwrap().status.as_str(),
        "parked"
    );
    let sleeper = Arc::new(ManualSleeper::default());
    let slot = Arc::new(Mutex::new(None));
    let (sl, kept) = (sleeper.clone(), slot.clone());
    let again =
        d.ts.reopened_with_clock(d.clock.clone(), move |state| {
            state.bot_pages.set_sleeper(sl);
            *kept.lock().unwrap() = Some(clax_server::bot::driver(state));
        })
        .await;
    let driver = slot.lock().unwrap().take().expect("a driver");
    let d2 = Daemon {
        ts: again,
        driver,
        clock: d.clock.clone(),
        sleeper,
    };
    // The page opens on the new daemon: the question is its.
    let page2 = d2.page(&aid).await;
    let reg2 = page2.register(&["board.ask", "board.confirm"]).await;
    let offered = page2.serve(&reg2, 0, vec![]).await;
    let asked = offered["calls"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["op"] == "ask")
        .cloned()
        .unwrap_or_else(|| panic!("{offered}"));
    assert_eq!(asked["id"], ask["id"]);
    page2
        .serve(
            &reg2,
            0,
            vec![json!({"id": asked["id"], "result": "The spec"})],
        )
        .await;
    // Answered, the run is due: the new daemon's driver goes on with it.
    let ticking = d2.spawn_driver();
    // The confirmation goes to the page, which takes it; the daemon
    // starts again before the page answers.
    let (confirm, _) = page2.serve_until_call(&reg2).await;
    assert_eq!(confirm["op"], "confirm");
    page2
        .serve(
            &reg2,
            0,
            vec![json!({"id": confirm["id"], "accepted": true})],
        )
        .await;
    d2.sleeper.wait_for(PARK_AFTER, 1).await;
    d2.clock.advance(10);
    d2.sleeper.fire(PARK_AFTER);
    ticking.await.unwrap();
    let slot = Arc::new(Mutex::new(None));
    let kept = slot.clone();
    let third = d2
        .ts
        .reopened_with_clock(d2.clock.clone(), move |state| {
            *kept.lock().unwrap() = Some(clax_server::bot::driver(state));
        })
        .await;
    let driver = slot.lock().unwrap().take().expect("a driver");
    let d3 = Daemon {
        ts: third,
        driver,
        clock: d2.clock.clone(),
        sleeper: Arc::new(ManualSleeper::default()),
    };
    let page3 = d3.page(&aid).await;
    page3.register(&["board.ask", "board.confirm"]).await;
    d3.driver.run_until_idle(BUDGET).await;
    assert_eq!(
        d3.script_value(&rid),
        json!({"ask": "The spec", "confirm": "unknown_outcome"})
    );
}

/// A run its person cannot be served a page for (the clax does not declare
/// `bot`) is told `unavailable` at once on a call that waits, and does not
/// park.
#[tokio::test]
async fn a_run_no_page_can_serve_is_not_parked_for_one() {
    let fake = FakeMessages::start(vec![
        Turn::script("tu_1", "Ask", ASKS),
        Turn::finish_with(outcome()),
    ])
    .await;
    let d = daemon(&fake).await;
    let aid = d.board(None, false).await;
    let (s, v) = d
        .api(
            Method::POST,
            &format!("/api/artifacts/{aid}/agent-runs"),
            Some(json!({"agent": "board/picker", "request": {"ask": "Pick"}})),
        )
        .await;
    assert_eq!(s, 201, "{v}");
    let rid = v["run"]["id"].as_str().unwrap().to_string();
    d.driver.run_until_idle(BUDGET).await;
    assert_eq!(
        d.ts.store.run(&rid).unwrap().unwrap().status.as_str(),
        "finished"
    );
    assert_eq!(fake.requests().len(), 2);
}

/// A page names no long-lived state: approving `bot` named none.
#[tokio::test]
async fn a_page_s_start_names_no_long_lived_state() {
    let fake = FakeMessages::start(vec![]).await;
    let d = daemon(&fake).await;
    let aid = d.board(Some(json!({})), true).await;
    let page = d.page(&aid).await;
    let reg = page.register(&[]).await;
    let (s, v) = page
        .send(
            Method::POST,
            "bot/runs",
            Some(json!({"agent": "board/picker", "request": {"ask": "x"}, "registration": reg, "kept": "triage"})),
        )
        .await;
    assert_eq!(
        (s, v["error"]["code"].as_str()),
        (400, Some("kept_not_for_pages")),
        "{v}"
    );
}

/// A build whose results the test keeps itself: it runs no case.
struct KeptOnly(&'static str);

#[async_trait::async_trait]
impl clax_server::pack_tests::PackTests for KeptOnly {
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

/// A page registers for its pack after the pack's approval was
/// withdrawn: a withdrawal takes no pack out of force.
#[tokio::test]
async fn a_page_registers_for_its_pack_after_a_withdrawal() {
    let fake = FakeMessages::start(vec![]).await;
    let d = daemon(&fake).await;
    let aid = d.board(Some(json!({})), true).await;
    let (s, v) = d
        .api(
            Method::DELETE,
            &format!("/api/artifacts/{aid}/pack-approvals/board"),
            None,
        )
        .await;
    assert_eq!(s, 200, "{v}");
    let (s, v) = d
        .page(&aid)
        .await
        .send(
            Method::POST,
            "bot/pages",
            Some(json!({"pack": "board", "operations": []})),
        )
        .await;
    assert_eq!(s, 200, "{v}");
}

/// A pack that failed its tests on this build is out of force for pages
/// too: a page's registration for it is refused 400 `tests_failed`, as a
/// start of its agents is, while the clax still takes a version that
/// carries the pack unchanged.
#[tokio::test]
async fn a_page_does_not_register_for_a_pack_that_failed_on_this_build() {
    let fake = FakeMessages::start(vec![]).await;
    let d = daemon(&fake).await;
    let aid = d.board(Some(json!({})), true).await;
    let id = clax_core::ArtifactId::parse(&aid).unwrap();
    let pack = d.ts.store.version_packs(&id, 1).unwrap().remove(0);
    // This build: one whose result for the pack is failed.
    let build = "0.0.0+lib.1+next";
    let tests = clax_server::pack_tests::Tests::new(
        Arc::new(KeptOnly(build)),
        &d.ts.store,
        d.clock.clone(),
        Duration::from_secs(120),
    );
    let check = clax_server::packs::PackCheck::for_daemon().with_tests(tests);
    d.ts.store.set_version_check(Arc::new(check));
    d.ts.store
        .keep_pack_test_result(
            &pack.hash,
            &pack.clax_pack,
            build,
            clax_store::pack_tests::TestStatus::Failed,
            &json!({"pack": "board", "hash": pack.hash}),
            1,
        )
        .unwrap();
    let page = d.page(&aid).await;
    let (s, v) = page
        .send(
            Method::POST,
            "bot/pages",
            Some(json!({"pack": "board", "operations": []})),
        )
        .await;
    assert_eq!(
        (s, v["error"]["code"].as_str()),
        (400, Some("tests_failed")),
        "{v}"
    );
    // The clax itself goes on: it still takes a version that carries the
    // pack unchanged.
    let (s, v) = d
        .api(
            Method::POST,
            &format!("/api/artifacts/{aid}/versions"),
            Some(json!({"if_version": 1, "files": files(Some(json!({})), 2)})),
        )
        .await;
    assert_eq!(s, 201, "{v}");
}

/// A hosted daemon with a driver, its owner and two people: Mia, who
/// makes the board, and Bo, a collaborator. The model is `fake`'s.
async fn hosted(
    fake: &FakeMessages,
) -> (
    clax_testkit::hosted::Hosted,
    clax_testkit::hosted::Browser,
    clax_testkit::hosted::Browser,
    clax_testkit::hosted::Browser,
) {
    let slot = Arc::new(Mutex::new(None));
    let kept = slot.clone();
    let h = clax_testkit::hosted::Hosted::new(START, move |state| {
        *kept.lock().unwrap() = Some(clax_server::bot::driver(state));
    })
    .await;
    assert!(slot.lock().unwrap().is_some(), "a driver");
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
    (h, admin, mia, bo)
}

/// On a hosted Clax the page's maker stands where the owner stands on a
/// person's own Clax: Mia's page registers for her board's pack and starts
/// its agent, the run acting for her. The instance's admin and Bo, each
/// with a site session on her page (she shared it to edit), are refused
/// `owner_only`, and neither reaches her registration or her run; a page
/// of Bo's own board is his alone.
#[tokio::test]
async fn on_a_hosted_clax_the_page_s_maker_alone_uses_its_bot() {
    let fake = FakeMessages::start(vec![]).await;
    let (h, admin, mia, bo) = hosted(&fake).await;
    let aid = h
        .made_by(&mia, "Board", files(Some(json!({})), 1))
        .await
        .unwrap();
    let approve = |b, path: String, body: Value| {
        let h = &h;
        async move {
            let (s, v) = h.api(b, Method::PUT, &path, Some(body)).await;
            assert_eq!(s, 200, "{path}: {v}");
        }
    };
    approve(
        &mia,
        format!("/api/artifacts/{aid}/pack-approvals/board"),
        json!({"version": 1, "hash": d_hash(&h, &aid)}),
    )
    .await;
    let (_, a) = h
        .api(&mia, Method::GET, &format!("/api/artifacts/{aid}"), None)
        .await;
    let p = &a["artifact"]["pending_capabilities"];
    approve(
        &mia,
        format!("/api/artifacts/{aid}/capability-approval"),
        json!({"version": p["version"], "declaration_sha256": p["declaration_sha256"]}),
    )
    .await;
    h.share(&mia, &aid, &admin, "editor").await;
    h.share(&mia, &aid, &bo, "editor").await;
    let page = |aid: &str, cookie: String| {
        let (h, aid) = (&h, aid.to_string());
        move |m: Method, path: String, body: Option<Value>| {
            let (cookie, aid) = (cookie.clone(), aid.clone());
            async move { h.site(&aid, &cookie, m, &path, body).await }
        }
    };
    let register = json!({"pack": "board", "operations": ["board.selection"]});
    let mias = page(
        &aid,
        h.site_cookie(&mia, &aid).await.expect("Mia's site session"),
    );
    // whoami says to whom the server serves `bot`, which the bridge offers
    // it by: the maker, a person here.
    let (s, v) = mias(Method::GET, "whoami".into(), None).await;
    assert_eq!(
        (s, v["kind"].as_str(), v["answers_for"].as_bool()),
        (200, Some("person"), Some(true)),
        "{v}"
    );
    let (s, v) = mias(Method::POST, "bot/pages".into(), Some(register.clone())).await;
    assert_eq!(s, 200, "{v}");
    let reg = v["registration"].as_str().unwrap().to_string();
    let (s, v) = mias(
        Method::POST,
        "bot/runs".into(),
        Some(json!({"agent": "board/picker", "request": {"ask": "Pick"}, "registration": reg})),
    )
    .await;
    assert_eq!(s, 201, "{v}");
    let rid = v["run"]["id"].as_str().unwrap().to_string();
    assert_eq!(h.ts.store.run(&rid).unwrap().unwrap().person, mia.pid);
    for (who, b) in [("the admin", &admin), ("Bo", &bo)] {
        let theirs = page(&aid, h.site_cookie(b, &aid).await.expect("a site session"));
        let (s, v) = theirs(Method::GET, "whoami".into(), None).await;
        assert_eq!(
            (s, v["answers_for"].as_bool()),
            (200, Some(false)),
            "{who}: {v}"
        );
        let (s, v) = theirs(Method::POST, "bot/pages".into(), Some(register.clone())).await;
        assert_eq!(
            (s, v["error"]["code"].as_str()),
            (403, Some("owner_only")),
            "{who}: {v}"
        );
        for (m, path, body) in [
            (
                Method::POST,
                format!("bot/pages/{reg}/serve"),
                Some(json!({"wait_ms": 0})),
            ),
            (
                Method::POST,
                "bot/runs".to_string(),
                Some(
                    json!({"agent": "board/picker", "request": {"ask": "x"}, "registration": reg}),
                ),
            ),
            (Method::GET, format!("bot/runs/{rid}"), None),
            (Method::POST, format!("bot/runs/{rid}/cancel"), None),
        ] {
            let (s, v) = theirs(m.clone(), path.clone(), body).await;
            assert_eq!(
                (s, v["error"]["code"].as_str()),
                (403, Some("owner_only")),
                "{who}: {m} {path}: {v}"
            );
        }
    }
    // Bo's own board's page is his: Mia's registration is not his to go on
    // as, nor her run his to read.
    let bos_board = h
        .made_by(&bo, "Bo's board", files(Some(json!({})), 1))
        .await
        .unwrap();
    approve(
        &bo,
        format!("/api/artifacts/{bos_board}/pack-approvals/board"),
        json!({"version": 1, "hash": d_hash(&h, &bos_board)}),
    )
    .await;
    let (_, a) = h
        .api(
            &bo,
            Method::GET,
            &format!("/api/artifacts/{bos_board}"),
            None,
        )
        .await;
    let p = &a["artifact"]["pending_capabilities"];
    approve(
        &bo,
        format!("/api/artifacts/{bos_board}/capability-approval"),
        json!({"version": p["version"], "declaration_sha256": p["declaration_sha256"]}),
    )
    .await;
    let bos = page(
        &bos_board,
        h.site_cookie(&bo, &bos_board)
            .await
            .expect("Bo's site session"),
    );
    let (s, v) = bos(Method::POST, "bot/pages".into(), Some(register.clone())).await;
    assert_eq!(s, 200, "{v}");
    let mut again = register.clone();
    again["registration"] = json!(reg);
    let (s, v) = bos(Method::POST, "bot/pages".into(), Some(again)).await;
    assert_eq!(
        (s, v["error"]["code"].as_str()),
        (404, Some("unknown_registration")),
        "{v}"
    );
    let (s, v) = bos(Method::GET, format!("bot/runs/{rid}"), None).await;
    assert_eq!(
        (s, v["error"]["code"].as_str()),
        (404, Some("unknown_run")),
        "{v}"
    );
}

/// The hash of the board pack `aid`'s first version carries.
fn d_hash(h: &clax_testkit::hosted::Hosted, aid: &str) -> String {
    let id = clax_core::ArtifactId::parse(aid).unwrap();
    h.ts.store.version_packs(&id, 1).unwrap().remove(0).hash
}

/// A build under which every library test of a pack fails.
struct FailsOn(&'static str);

#[async_trait::async_trait]
impl clax_server::pack_tests::PackTests for FailsOn {
    fn build(&self) -> String {
        self.0.to_string()
    }

    async fn run(
        &self,
        pack: &clax_pack::ValidPack,
        _: &[clax_pack::ValidPack],
        names: &[String],
    ) -> clax_server::pack_tests::CaseResults {
        pack.cases
            .iter()
            .filter(|(name, _)| names.contains(name))
            .filter_map(|(name, case)| case.test().map(|t| (name, t)))
            .map(|(name, case)| {
                let o = clax_pack::Observed {
                    outcome: Ok(json!("not what any case expects")),
                    documents: case.documents.clone(),
                    logs: Vec::new(),
                    inconclusive: None,
                };
                (name.clone(), clax_pack::judge_case(case, &o), o)
            })
            .collect()
    }
}

/// After an upgrade (a new build key) a page's registration for a pack in
/// force is refused 409 `tests_inconclusive` until its tests are decided
/// on the new build, the refusal starting them; once they fail there, 400
/// `tests_failed`.
#[tokio::test]
async fn after_a_new_build_a_page_registers_only_once_the_pack_s_tests_pass_there() {
    let fake = FakeMessages::start(vec![]).await;
    let d = daemon(&fake).await;
    let aid = d.board(Some(json!({})), true).await;
    let id = clax_core::ArtifactId::parse(&aid).unwrap();
    let pack = d.ts.store.version_packs(&id, 1).unwrap().remove(0);
    let build = "0.0.0+lib.1+next";
    let tests = clax_server::pack_tests::Tests::new(
        Arc::new(FailsOn(build)),
        &d.ts.store,
        d.clock.clone(),
        Duration::from_secs(120),
    );
    let check = clax_server::packs::PackCheck::for_daemon().with_tests(tests);
    d.ts.store.set_version_check(Arc::new(check));
    let page = d.page(&aid).await;
    let register = || {
        page.send(
            Method::POST,
            "bot/pages",
            Some(json!({"pack": "board", "operations": []})),
        )
    };
    let (s, v) = register().await;
    assert_eq!(
        (s, v["error"]["code"].as_str()),
        (409, Some("tests_inconclusive")),
        "{v}"
    );
    clax_testkit::until("the suite on the new build", || async {
        d.ts.store
            .pack_test_result(&pack.hash, &pack.clax_pack, build)
            .unwrap()
    })
    .await;
    let (s, v) = register().await;
    assert_eq!(
        (s, v["error"]["code"].as_str()),
        (400, Some("tests_failed")),
        "{v}"
    );
}
