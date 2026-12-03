//! Runs of a clax's own agents (`clax_server::routes::agent_runs`; the
//! Pack API reference, 5, 6.5, 6.6 and 11.2), end to end: the board's
//! groomer and a variant of it started on their clax, holding the pack's
//! narrowed operations and nothing of Clax's own, sent the agent's two
//! system blocks on the agent's tier, and refused at start as the
//! reference says.

use clax_core::audit::AuditCtx;
use clax_core::working::ManualClock;
use clax_store::bot_runs::Bindings;
use clax_testkit::TestServer;
use clax_testkit::fake_messages::{FakeMessages, Turn};
use clax_testkit::packs::{BOARD_HASH, board_files};
use clax_testkit::remotes::json_of;
use reqwest::Method;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const KEY: &str = "sk-ant-api03-AGENTRUNSTESTKEY-abcd";
const START: &str = "2026-12-01T00:00:00Z";
/// The time a driver is given to become idle; no test comes near it.
const BUDGET: Duration = Duration::from_secs(3600);

struct Daemon {
    ts: TestServer,
    driver: Arc<clax_bot::Driver>,
}

async fn configure(ts: &TestServer, fake: &FakeMessages) {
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
}

async fn daemon(fake: &FakeMessages) -> Daemon {
    let clock = Arc::new(ManualClock::at(START));
    let slot = Arc::new(Mutex::new(None));
    let kept = slot.clone();
    let ts = TestServer::spawn_with_clock_and(clock, move |state| {
        *kept.lock().unwrap() = Some(clax_server::bot::driver(state));
    })
    .await;
    let driver = slot.lock().unwrap().take().expect("a driver");
    configure(&ts, fake).await;
    Daemon { ts, driver }
}

/// [`daemon`] on every address, so a person may be connected.
async fn daemon_on_lan(fake: &FakeMessages) -> Daemon {
    let slot = Arc::new(Mutex::new(None));
    let kept = slot.clone();
    let ts = TestServer::spawn_on("0.0.0.0".parse().unwrap(), move |state| {
        *kept.lock().unwrap() = Some(clax_server::bot::driver(state));
    })
    .await;
    let driver = slot.lock().unwrap().take().expect("a driver");
    configure(&ts, fake).await;
    Daemon { ts, driver }
}

impl Daemon {
    /// A route as the owner's agent (the daemon's token).
    async fn send(&self, m: Method, path: &str, body: Option<Value>) -> (u16, Value) {
        // ClaxBot's own routes as the owner in their browser.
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

    /// The board clax with its cards and columns: its ID.
    async fn board(&self) -> String {
        let mut files = board_files(&[]);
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
                json!({"title": "Done: spec", "column": "Backlog"}),
            ),
            ("columns/Backlog", json!({"position": 0})),
            ("columns/Doing", json!({"position": 1})),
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

    async fn approve(&self, aid: &str, version: u32, hash: &str) {
        let (s, v) = self
            .send(
                Method::PUT,
                &format!("/api/artifacts/{aid}/pack-approvals/board"),
                Some(json!({"version": version, "hash": hash})),
            )
            .await;
        assert_eq!(s, 200, "{v}");
    }

    async fn start(&self, aid: &str, body: Value) -> (u16, Value) {
        self.send(
            Method::POST,
            &format!("/api/artifacts/{aid}/agent-runs"),
            Some(body),
        )
        .await
    }

    /// Writes the variant `name` (over version `over`, when it exists):
    /// its new version.
    async fn variant(&self, aid: &str, name: &str, data: Value, over: Option<u64>) -> u64 {
        let (s, v) = self
            .send(
                Method::PUT,
                &format!("/api/artifacts/{aid}/docs/clax:agents/{name}"),
                Some(json!({"data": data, "if_version": over})),
            )
            .await;
        assert_eq!(s, 200, "{v}");
        v["doc"]["version"].as_u64().unwrap()
    }

    fn bindings(&self, rid: &str) -> Bindings {
        let (_, made, _) = self.ts.store.run_with_steps_as_made(rid).unwrap().unwrap();
        made.bindings().unwrap()
    }

    fn pack_ops(&self, rid: &str) -> Vec<String> {
        let b = self.bindings(rid);
        b.of("board").unwrap().operations().unwrap().to_vec()
    }

    async fn script_value(&self, rid: &str) -> Value {
        let (s, v) = self
            .send(Method::GET, &format!("/api/bot/runs/{rid}"), None)
            .await;
        assert_eq!(s, 200, "{v}");
        let step = v["steps"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["kind"] == "script")
            .cloned()
            .unwrap_or_default();
        step["value"].clone()
    }
}

/// The reference's variant `triage-mine` (section 12).
fn triage() -> Value {
    json!({
        "base": "board/groomer",
        "allow": ["board.cards", "board.move"],
        "model": "quick",
        "limits": { "max_steps": 4 },
        "words": "Only look at the Backlog column. Never move cards out of Done."
    })
}

const PROBE: &str = "const out = {};\n\
    try { await clax.db.get(\"cards\", \"c1\"); out.db = \"read\"; } catch (e) { out.db = e.name; }\n\
    try { await clax.board.selection(); out.sel = \"ok\"; } catch (e) { out.sel = e.code ?? e.name; }\n\
    out.moved = (await clax.board.move(\"c1\", \"Doing\")).column;\n\
    return out;";

fn outcome() -> Value {
    json!({"summary": "Moved the spec card.", "moved": ["c1"]})
}

/// The owner's agent starts the groomer: on the `quick` tier, holding
/// the operations its kind and its `allow` both match and nothing of
/// Clax's own; sent Clax's block and the agent's; its result kept.
#[tokio::test]
async fn the_owner_s_agent_starts_the_groomer_holding_the_pack_alone() {
    let fake = FakeMessages::start(vec![
        Turn::script("tu_1", "Probe and move", PROBE),
        Turn::finish_with(outcome()),
    ])
    .await;
    let d = daemon(&fake).await;
    let aid = d.board().await;
    // Waiting for approval: refused with the resolver's code.
    let (s, v) = d
        .start(
            &aid,
            json!({"agent": "board/groomer", "request": {"ask": "Tidy"}}),
        )
        .await;
    assert_eq!(
        (s, v["error"]["code"].as_str()),
        (400, Some("unknown_agent")),
        "{v}"
    );
    d.approve(&aid, 1, BOARD_HASH).await;
    // A request not of the kind's type.
    let (s, v) = d
        .start(
            &aid,
            json!({"agent": "board/groomer", "request": {"nope": 1}}),
        )
        .await;
    assert_eq!(
        (s, v["error"]["code"].as_str()),
        (400, Some("invalid_request")),
        "{v}"
    );
    let (s, v) = d
        .start(
            &aid,
            json!({"agent": "board/groomer", "request": {"ask": "Tidy"}}),
        )
        .await;
    assert_eq!(s, 201, "{v}");
    let rid = v["run"]["id"].as_str().unwrap().to_string();
    assert_eq!(v["run"]["agent"], "board/groomer");
    assert_eq!(v["run"]["kind"], "board.task");
    // What it was made with, as the run panel shows it.
    assert_eq!(
        v["run"]["packs"],
        json!([{"name": "board", "hash": BOARD_HASH}])
    );
    assert_eq!(v["run"]["packs_left_out"], json!([]));
    assert_eq!(v["run"]["tier"], "quick");
    assert_eq!(
        (&v["run"]["variant"], &v["run"]["kept"]),
        (&Value::Null, &Value::Null)
    );
    let b = d.bindings(&rid);
    assert!(b.of("clax").is_none(), "nothing of Clax's own");
    assert_eq!(
        d.pack_ops(&rid),
        ["board.cards", "board.move", "board.columns.list"]
    );
    assert_eq!(b.of("board").unwrap().hash(), Some(BOARD_HASH));
    // Told of the pack's skill for the operations it holds.
    assert!(b.of("skills").is_some());
    d.driver.run_until_idle(BUDGET).await;
    let out = d.script_value(&rid).await;
    assert_eq!(out["db"], "TypeError", "{out}");
    // An operation outside the agent's list is no function of the run's
    // `clax.board`, as an unapproved one of a thread run's is not.
    assert_eq!(out["sel"], "TypeError", "{out}");
    assert_eq!(out["moved"], "Doing", "{out}");
    // On the quick tier, with two system blocks.
    let first = &fake.requests()[0];
    assert_eq!(
        first["model"],
        clax_core::config::BotModels::default().quick,
        "the agent's tier"
    );
    let system = first["system"].as_array().unwrap();
    assert_eq!(system.len(), 2);
    assert!(
        system[1]["text"]
            .as_str()
            .unwrap()
            .contains("You groom the board."),
        "{system:?}"
    );
    // Finished with the kind's result, which the route answers.
    let (s, v) = d
        .send(
            Method::GET,
            &format!("/api/artifacts/{aid}/agent-runs/{rid}"),
            None,
        )
        .await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["run"]["status"], "finished", "{v}");
    assert_eq!(v["run"]["result"], outcome());
    // The pieces name the agent.
    let pieces = d.ts.store.run_pieces(&rid).unwrap().unwrap();
    assert!(
        pieces
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["name"] == "agent:board/groomer"),
        "{pieces}"
    );
}

/// A variant runs its base's blocks with its narrowing; its version is
/// pinned; a starter's `allow` narrows further and never widens.
#[tokio::test]
async fn a_variant_and_a_starter_narrow_and_a_stale_version_is_refused() {
    let fake = FakeMessages::start(vec![
        Turn::finish_with(outcome()),
        Turn::finish_with(outcome()),
    ])
    .await;
    let d = daemon(&fake).await;
    let aid = d.board().await;
    d.approve(&aid, 1, BOARD_HASH).await;
    let v1 = d.variant(&aid, "triage-mine", triage(), None).await;
    let (s, v) = d
        .start(
            &aid,
            json!({"agent": "clax:agents/triage-mine", "version": v1, "request": {"ask": "Triage"}}),
        )
        .await;
    assert_eq!(s, 201, "{v}");
    let rid = v["run"]["id"].as_str().unwrap().to_string();
    assert_eq!(v["run"]["agent"], "clax:agents/triage-mine");
    assert_eq!(v["run"]["variant"]["path"], "clax:agents/triage-mine");
    assert_eq!(v["run"]["variant"]["version"], v1);
    assert_eq!(v["run"]["variant"]["sha256"].as_str().unwrap().len(), 64);
    assert_eq!(d.pack_ops(&rid), ["board.cards", "board.move"]);
    // Written again: the chosen version is stale.
    let mut changed = triage();
    changed["words"] = json!("Move everything.");
    let v2 = d.variant(&aid, "triage-mine", changed, Some(v1)).await;
    let (s, v) = d
        .start(
            &aid,
            json!({"agent": "clax:agents/triage-mine", "version": v1, "request": {"ask": "Triage"}}),
        )
        .await;
    assert_eq!(
        (
            s,
            v["error"]["code"].as_str(),
            v["error"]["current"].as_u64()
        ),
        (409, Some("stale_version"), Some(v2)),
        "{v}"
    );
    // A starter's allow narrows, and never widens.
    let (s, v) = d
        .start(
            &aid,
            json!({"agent": "board/groomer", "allow": ["board.cards", "board.selection"], "request": {"ask": "Look"}}),
        )
        .await;
    assert_eq!(s, 201, "{v}");
    let narrowed = v["run"]["id"].as_str().unwrap().to_string();
    assert_eq!(d.pack_ops(&narrowed), ["board.cards"]);
    let (s, v) = d
        .start(
            &aid,
            json!({"agent": "board/groomer", "allow": ["nope!"], "request": {"ask": "x"}}),
        )
        .await;
    assert_eq!(
        (s, v["error"]["code"].as_str()),
        (400, Some("invalid_request")),
        "{v}"
    );
    // The variant's run is sent the groomer's blocks and its words beside
    // the request, from the copy kept when it started.
    d.driver.run_until_idle(BUDGET).await;
    let requests = fake.requests();
    let sent = requests
        .iter()
        .find(|r| {
            serde_json::to_string(&r["messages"])
                .unwrap()
                .contains("Never move cards")
        })
        .expect("the variant's run was sent its words");
    let user = serde_json::to_string(&sent["messages"][0]).unwrap();
    assert!(user.contains("In this run you hold only these"), "{user}");
    assert!(!user.contains("Move everything."), "{user}");
    assert_eq!(sent["system"].as_array().unwrap().len(), 2);
}

/// A run keeps the hash it was bound to and the variant's copy it was
/// started with, after the pack is republished and the variant rewritten.
#[tokio::test]
async fn a_run_keeps_its_hash_and_its_variant_s_copy() {
    let fake = FakeMessages::start(vec![Turn::finish_with(outcome())]).await;
    let d = daemon(&fake).await;
    let aid = d.board().await;
    d.approve(&aid, 1, BOARD_HASH).await;
    let v1 = d.variant(&aid, "triage-mine", triage(), None).await;
    let (s, v) = d
        .start(
            &aid,
            json!({"agent": "clax:agents/triage-mine", "version": v1, "request": {"ask": "Triage"}}),
        )
        .await;
    assert_eq!(s, 201, "{v}");
    let rid = v["run"]["id"].as_str().unwrap().to_string();
    // Republished with another words file, approved; the variant rewritten.
    let mut files = board_files(&[(
        "packs/board/agents/groomer.txt",
        Some("You groom nothing.\n"),
    )]);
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
        .send(
            Method::GET,
            &format!("/api/artifacts/{aid}/pack-approvals"),
            None,
        )
        .await;
    let h2 = packs["packs"][0]["hash"].as_str().unwrap().to_string();
    assert_ne!(h2, BOARD_HASH);
    d.approve(&aid, 2, &h2).await;
    let mut changed = triage();
    changed["words"] = json!("Move everything.");
    d.variant(&aid, "triage-mine", changed, Some(v1)).await;
    d.driver.run_until_idle(BUDGET).await;
    assert_eq!(
        d.bindings(&rid).of("board").unwrap().hash(),
        Some(BOARD_HASH)
    );
    let sent = &fake.requests()[0];
    let system = serde_json::to_string(&sent["system"]).unwrap();
    assert!(system.contains("You groom the board."), "{system}");
    assert!(!system.contains("You groom nothing."), "{system}");
    let user = serde_json::to_string(&sent["messages"][0]).unwrap();
    assert!(user.contains("Never move cards out of Done."), "{user}");
    assert!(!user.contains("Move everything."), "{user}");
    // A new run takes the new hash.
    let (s, v) = d
        .start(
            &aid,
            json!({"agent": "board/groomer", "request": {"ask": "Tidy"}}),
        )
        .await;
    assert_eq!(s, 201, "{v}");
    let rid2 = v["run"]["id"].as_str().unwrap().to_string();
    assert_eq!(
        d.bindings(&rid2).of("board").unwrap().hash(),
        Some(h2.as_str())
    );
    // Withdrawn: refused at start.
    let (s, _) = d
        .send(
            Method::DELETE,
            &format!("/api/artifacts/{aid}/pack-approvals/board"),
            None,
        )
        .await;
    assert_eq!(s, 200);
    let (s, v) = d
        .start(
            &aid,
            json!({"agent": "board/groomer", "request": {"ask": "Tidy"}}),
        )
        .await;
    assert_eq!(
        (s, v["error"]["code"].as_str()),
        (400, Some("unknown_agent")),
        "{v}"
    );
}

/// A run started on a long-lived state is bound to it, through the check
/// a thread run's start makes; a name that is no state's is refused.
#[tokio::test]
async fn a_run_may_start_on_a_long_lived_state() {
    let fake = FakeMessages::start(vec![]).await;
    let d = daemon(&fake).await;
    let aid = d.board().await;
    d.approve(&aid, 1, BOARD_HASH).await;
    let (s, v) = d
        .start(
            &aid,
            json!({"agent": "board/groomer", "kept": "triage", "request": {"ask": "Tidy"}}),
        )
        .await;
    assert_eq!(s, 201, "{v}");
    let rid = v["run"]["id"].as_str().unwrap().to_string();
    assert!(d.bindings(&rid).of("kept").is_some());
    let (s, v) = d
        .start(
            &aid,
            json!({"agent": "board/groomer", "kept": "../x", "request": {"ask": "Tidy"}}),
        )
        .await;
    assert_eq!(
        (s, v["error"]["code"].as_str()),
        (400, Some("invalid_name")),
        "{v}"
    );
    // The owner's agent stops what it started.
    let (s, v) = d
        .send(
            Method::POST,
            &format!("/api/artifacts/{aid}/agent-runs/{rid}/cancel"),
            None,
        )
        .await;
    assert_eq!(s, 200, "{v}");
}

/// A person's agent starts a run acting for that person, under the
/// clax's db rules as them, and must name a variant's version.
#[tokio::test]
async fn a_person_s_agent_starts_a_run_as_its_person() {
    use clax_store::flags::Flag;
    let fake = FakeMessages::start(vec![
        Turn::script(
            "tu_1",
            "Probe",
            "try { await clax.board.move(\"c1\", \"Doing\"); return \"ok\"; } catch (e) { return e.code; }",
        ),
        Turn::finish_with(outcome()),
    ])
    .await;
    let d = daemon_on_lan(&fake).await;
    let aid = d.board().await;
    d.approve(&aid, 1, BOARD_HASH).await;
    let v1 = d.variant(&aid, "triage-mine", triage(), None).await;
    let c = d.ts.connect_person("Pat", "clax:full").await;
    let grant = c.grant_id();
    let pat = d.ts.store.viewer_of_grant(&grant).unwrap().public_id;
    let st = d.ts.store.clone();
    let (g, p) = (grant.clone(), pat.clone());
    tokio::task::spawn_blocking(move || {
        st.set_flags(&AuditCtx::DAEMON, &p, &[(Flag::Claxbot, true)])
            .unwrap();
        // No document rights: the pack's writes are refused as db's are.
        let narrow = clax_core::rights::Rights::parse(&json!([
            {"type": "clax-artifacts", "actions": ["read"], "locations": ["*"]},
            {"type": "clax-comments", "actions": ["read", "send"], "locations": ["*"]},
        ]))
        .unwrap();
        st.narrow_grant(&AuditCtx::DAEMON, &g, Some(narrow))
            .unwrap();
    })
    .await
    .unwrap();
    let sid = c.register("claude", "pat-1").await["id"]
        .as_str()
        .unwrap()
        .to_string();
    let url = format!("/api/artifacts/{aid}/agent-runs");
    let start = |body: Value| c.agent("POST", &url, Some(&sid), Some(body));
    let (s, v) =
        json_of(start(json!({"agent": "clax:agents/triage-mine", "request": {"ask": "x"}})).await)
            .await;
    assert_eq!(
        (s, v["error"]["code"].as_str()),
        (400, Some("version_required")),
        "{v}"
    );
    let (s, v) = json_of(
        start(json!({"agent": "clax:agents/triage-mine", "version": v1, "request": {"ask": "x"}}))
            .await,
    )
    .await;
    assert_eq!(s, 201, "{v}");
    let rid = v["run"]["id"].as_str().unwrap().to_string();
    let run = d.ts.store.run(&rid).unwrap().unwrap();
    assert_eq!(run.person, pat);
    assert_eq!(run.agent_grant.as_deref(), Some(grant.as_str()));
    d.driver.run_until_idle(BUDGET).await;
    assert_ne!(d.script_value(&rid).await, "ok");
    let (s, v) = d
        .send(
            Method::GET,
            &format!("/api/artifacts/{aid}/docs/cards/c1"),
            None,
        )
        .await;
    assert_eq!(
        (s, &v["doc"]["data"]["column"]),
        (200, &json!("Backlog")),
        "{v}"
    );
}

/// Two connected people, Bea and Cid, each with their agent registered
/// (their clients and session IDs), both allowed ClaxBot.
async fn bea_and_cid(
    d: &Daemon,
) -> (
    (clax_testkit::TestClient, String),
    (clax_testkit::TestClient, String),
) {
    use clax_store::flags::Flag;
    let mut out = Vec::new();
    for (name, harness) in [("Bea", "bea-1"), ("Cid", "cid-1")] {
        let c = d.ts.connect_person(name, "clax:full").await;
        let person = d.ts.store.viewer_of_grant(&c.grant_id()).unwrap().public_id;
        let st = d.ts.store.clone();
        tokio::task::spawn_blocking(move || {
            st.set_flags(&AuditCtx::DAEMON, &person, &[(Flag::Claxbot, true)])
                .unwrap();
        })
        .await
        .unwrap();
        let sid = c.register("claude", harness).await["id"]
            .as_str()
            .unwrap()
            .to_string();
        out.push((c, sid));
    }
    let cid = out.pop().unwrap();
    (out.pop().unwrap(), cid)
}

/// A run of a clax's agent is its person's and an admin's: another reader
/// of the clax finds it nowhere, not by its route, ClaxBot's run routes,
/// the clax's run list nor its events.
#[tokio::test]
async fn another_reader_of_the_clax_never_sees_a_person_s_agent_run() {
    let fake = FakeMessages::start(vec![]).await;
    let d = daemon_on_lan(&fake).await;
    let aid = d.board().await;
    d.approve(&aid, 1, BOARD_HASH).await;
    let ((bea, bea_sid), (cid, cid_sid)) = bea_and_cid(&d).await;
    let (s, v) = json_of(
        bea.agent(
            "POST",
            &format!("/api/artifacts/{aid}/agent-runs"),
            Some(&bea_sid),
            Some(json!({"agent": "board/groomer", "request": {"ask": "Tidy"}})),
        )
        .await,
    )
    .await;
    assert_eq!(s, 201, "{v}");
    let rid = v["run"]["id"].as_str().unwrap().to_string();
    let route = format!("/api/artifacts/{aid}/agent-runs/{rid}");
    // Bea's agent and the owner (an admin) read it.
    let (s, v) = json_of(bea.agent("GET", &route, Some(&bea_sid), None).await).await;
    assert_eq!(
        (s, &v["run"]["agent"]),
        (200, &json!("board/groomer")),
        "{v}"
    );
    let (s, _) = d.send(Method::GET, &route, None).await;
    assert_eq!(s, 200);
    // Cid's agent does not, nor stops it.
    let (s, v) = json_of(cid.agent("GET", &route, Some(&cid_sid), None).await).await;
    assert_eq!(s, 404, "{v}");
    let cancel = format!("{route}/cancel");
    let (s, v) = json_of(cid.agent("POST", &cancel, Some(&cid_sid), None).await).await;
    assert_eq!(s, 404, "{v}");
    // Cid's browser does not, by ClaxBot's routes.
    let cookie = clax_testkit::where_to_ask::browser_of(&d.ts, &cid);
    let get = |path: String| {
        d.ts.client
            .get(format!("{}{path}", d.ts.base))
            .header("cookie", cookie.clone())
            .send()
    };
    let (s, v) = json_of(get(format!("/api/bot/runs/{rid}")).await.unwrap()).await;
    assert_eq!(s, 404, "{v}");
    let r = get(format!("/api/bot/runs/{rid}/events")).await.unwrap();
    assert_eq!(r.status(), 404);
    let (s, v) = json_of(get(format!("/api/bot/runs?artifact={aid}")).await.unwrap()).await;
    assert_eq!(s, 200, "{v}");
    assert!(
        !v["runs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["id"] == rid.as_str()),
        "{v}"
    );
    // The owner's list holds it.
    let (_, v) = d
        .send(Method::GET, &format!("/api/bot/runs?artifact={aid}"), None)
        .await;
    assert!(
        v["runs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["id"] == rid.as_str()),
        "{v}"
    );
}

/// The cap on live runs of a clax's agents is each person's: Bea at hers
/// is refused 429, and the owner still starts one.
#[tokio::test]
async fn one_person_at_the_cap_does_not_stop_another() {
    let fake = FakeMessages::start(vec![]).await;
    let d = daemon_on_lan(&fake).await;
    let aid = d.board().await;
    d.approve(&aid, 1, BOARD_HASH).await;
    let ((bea, bea_sid), _) = bea_and_cid(&d).await;
    let cap = clax_bot::bot_surfaces::HubLimits::default().runs_per_registration;
    let url = format!("/api/artifacts/{aid}/agent-runs");
    let body = json!({"agent": "board/groomer", "request": {"ask": "Tidy"}});
    for _ in 0..cap {
        let (s, v) = json_of(
            bea.agent("POST", &url, Some(&bea_sid), Some(body.clone()))
                .await,
        )
        .await;
        assert_eq!(s, 201, "{v}");
    }
    let (s, v) = json_of(
        bea.agent("POST", &url, Some(&bea_sid), Some(body.clone()))
            .await,
    )
    .await;
    assert_eq!(
        (s, v["error"]["code"].as_str()),
        (429, Some("too_many_runs")),
        "{v}"
    );
    let (s, v) = d.start(&aid, body).await;
    assert_eq!(s, 201, "{v}");
}

/// A run started on a long-lived state shows its name in its view, and
/// each script step what it did with the state: the parts it began with,
/// read and committed, by name and version, never a value.
#[tokio::test]
async fn a_run_on_a_long_lived_state_shows_its_name_and_each_step_s_parts() {
    let fake = FakeMessages::start(vec![
        Turn::script(
            "tu_1",
            "Note it",
            "return await kept.update(\"seen\", (s) => [...(s ?? []), \"c1\"]);",
        ),
        Turn::finish_with(outcome()),
    ])
    .await;
    let d = daemon(&fake).await;
    let aid = d.board().await;
    d.approve(&aid, 1, BOARD_HASH).await;
    let (s, v) = d
        .start(
            &aid,
            json!({"agent": "board/groomer", "kept": "triage", "request": {"ask": "Tidy"}}),
        )
        .await;
    assert_eq!(s, 201, "{v}");
    assert_eq!(v["run"]["kept"], "triage");
    let rid = v["run"]["id"].as_str().unwrap().to_string();
    d.driver.run_until_idle(BUDGET).await;
    let (s, v) = d
        .send(Method::GET, &format!("/api/bot/runs/{rid}"), None)
        .await;
    assert_eq!(s, 200, "{v}");
    let step = v["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["kind"] == "script")
        .cloned()
        .unwrap();
    let kept = &step["kept"];
    assert_eq!(kept["name"], "triage", "{step}");
    assert_eq!(kept["began"], json!([]), "{kept}");
    let committed = kept["committed"].as_array().unwrap();
    assert_eq!(committed.len(), 1, "{kept}");
    assert_eq!(committed[0]["part"], "seen");
    assert!(committed[0]["version"].as_u64().is_some(), "{kept}");
    assert!(!kept.to_string().contains("c1"), "never a value: {kept}");
}

/// A run of an agent of a pack that calls another's library (reference
/// 8.10) is held to the rules a thread run's call tree is: its write goes
/// through the dependency, and an operation tagged `@read` that would
/// write through it is refused `forbidden`, nothing written.
#[tokio::test]
async fn an_agent_run_calls_a_dependent_pack_under_the_tree_s_rules() {
    let fake = FakeMessages::start(vec![
        Turn::script(
            "tu_1",
            "Peek and start",
            "const out = {};\n\
             try { await clax.sprints.peek(\"c1\"); out.peek = \"wrote\"; } catch (e) { out.peek = e.code; }\n\
             out.started = await clax.sprints.start(\"c1\");\n\
             return out;",
        ),
        Turn::finish_with(outcome()),
    ])
    .await;
    let d = daemon(&fake).await;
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
            "/** Sprints over the board. */\ndeclare const sprints: {\n  /** Starts a card: moves it to Doing. @write @throws not_found @throws wip_limit */\n  start(id: string): Promise<unknown>;\n  /** A card's column after a move, as a read. @read */\n  peek(id: string): Promise<unknown>;\n};\ninterface Kinds {\n  /**\n   * A task about the sprint.\n   * @allow sprints.*\n   */\n  task(request: Task): Outcome;\n}\ninterface Task {\n  ask: string;\n}\ninterface Outcome {\n  summary: string;\n  moved: string[];\n}\n",
        ),
        (
            "packs/sprints/lib.js",
            "export async function start(id) {\n  const card = await clax.board.move(id, \"Doing\");\n  return [card.column, (await clax.db.get(\"cards\", id)).data.column];\n}\nexport async function peek(id) {\n  return (await clax.board.move(id, \"Doing\")).column;\n}\n",
        ),
        (
            "packs/sprints/agents/planner.json",
            r#"{"kind": "task", "allow": ["sprints.start", "sprints.peek"], "model": "quick", "words": {"file": "planner.txt"}}"#,
        ),
        (
            "packs/sprints/agents/planner.txt",
            "You start sprint cards.\n",
        ),
    ] {
        files[path] = json!({"content": text});
    }
    files["index.html"] = json!({"content": "<p>sprints</p>"});
    let (s, v) = d
        .send(
            Method::POST,
            "/api/artifacts",
            Some(json!({"title": "Sprints", "files": files})),
        )
        .await;
    assert_eq!(s, 201, "{v}");
    let aid = v["artifact"]["id"].as_str().unwrap().to_string();
    for (path, data) in [
        ("cards/c1", json!({"title": "Spec", "column": "Backlog"})),
        ("columns/Backlog", json!({"position": 0})),
        ("columns/Doing", json!({"position": 1})),
    ] {
        let (s, v) = d
            .send(
                Method::PUT,
                &format!("/api/artifacts/{aid}/docs/{path}"),
                Some(json!({"data": data})),
            )
            .await;
        assert_eq!(s, 200, "{path}: {v}");
    }
    let (_, packs) = d
        .send(
            Method::GET,
            &format!("/api/artifacts/{aid}/pack-approvals"),
            None,
        )
        .await;
    for name in ["board", "sprints"] {
        let hash = packs["packs"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["name"] == name)
            .unwrap()["hash"]
            .clone();
        let (s, v) = d
            .send(
                Method::PUT,
                &format!("/api/artifacts/{aid}/pack-approvals/{name}"),
                Some(json!({"version": 1, "hash": hash})),
            )
            .await;
        assert_eq!(s, 200, "{name}: {v}");
    }
    let (s, v) = d
        .start(
            &aid,
            json!({"agent": "sprints/planner", "request": {"ask": "Start c1"}}),
        )
        .await;
    assert_eq!(s, 201, "{v}");
    let rid = v["run"]["id"].as_str().unwrap().to_string();
    d.driver.run_until_idle(BUDGET).await;
    let out = d.script_value(&rid).await;
    assert_eq!(out["peek"], "forbidden", "{out}");
    assert_eq!(out["started"], json!(["Doing", "Doing"]), "{out}");
}

/// The owner's agent may leave a variant's version out, and is given the
/// current one; a variant deleted since its starter read it is
/// `unknown_agent`, as a missing one is, never `stale_version`; a
/// starter's `allow` is held to an allow list's bounds.
#[tokio::test]
async fn the_owner_may_omit_the_version_and_a_deleted_variant_is_unknown() {
    let fake = FakeMessages::start(vec![]).await;
    let d = daemon(&fake).await;
    let aid = d.board().await;
    d.approve(&aid, 1, BOARD_HASH).await;
    let v1 = d.variant(&aid, "triage-mine", triage(), None).await;
    let (s, v) = d
        .start(
            &aid,
            json!({"agent": "clax:agents/triage-mine", "request": {"ask": "Triage"}}),
        )
        .await;
    assert_eq!(s, 201, "{v}");
    assert_eq!(v["run"]["variant"]["version"], v1);
    let (s, v) = d
        .send(
            Method::DELETE,
            &format!("/api/artifacts/{aid}/docs/clax:agents/triage-mine?if_version={v1}"),
            None,
        )
        .await;
    assert_eq!(s, 200, "{v}");
    let (s, v) = d
        .start(
            &aid,
            json!({"agent": "clax:agents/triage-mine", "version": v1, "request": {"ask": "Triage"}}),
        )
        .await;
    assert_eq!(
        (s, v["error"]["code"].as_str()),
        (400, Some("unknown_agent")),
        "{v}"
    );
    let many: Vec<String> = (0..129).map(|i| format!("board.op{i}")).collect();
    let (s, v) = d
        .start(
            &aid,
            json!({"agent": "board/groomer", "allow": many, "request": {"ask": "Tidy"}}),
        )
        .await;
    assert_eq!(
        (s, v["error"]["code"].as_str()),
        (400, Some("invalid_request")),
        "{v}"
    );
    let long = format!("board.{}", "a".repeat(64 * 1024));
    let (s, v) = d
        .start(
            &aid,
            json!({"agent": "board/groomer", "allow": [long], "request": {"ask": "Tidy"}}),
        )
        .await;
    assert_eq!(
        (s, v["error"]["code"].as_str()),
        (400, Some("invalid_request")),
        "{v}"
    );
}
