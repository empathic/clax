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
use clax_testkit::cancel_on_data::CancelOnData;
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
    let ts = TestServer::spawn_with_clock_and(clock, move |state| {
        let cancel = CancelOnData::wrap(state, matches);
        *kept.lock().unwrap() = Some((clax_server::bot::driver(state), cancel));
    })
    .await;
    let (driver, cancel) = held.lock().unwrap().take().expect("a driver");
    configure(&ts, fake).await;
    (Daemon { ts, driver }, cancel)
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
        self.board_at(None).await
    }

    /// [`Daemon::board`], its groomer started at `start` (its file's
    /// `start`; left out for `None`).
    async fn board_at(&self, start: Option<&str>) -> String {
        let groomer = start.map(groomer_starting_at);
        let mut files = match &groomer {
            Some(g) => board_files(&[(GROOMER, Some(g.as_str()))]),
            None => board_files(&[]),
        };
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

const GROOMER: &str = "packs/board/agents/groomer.json";

/// The board's groomer file with `start` set to `level`: a copy of the
/// reference's, which leaves it out.
fn groomer_starting_at(level: &str) -> String {
    let text = clax_testkit::packs::BOARD
        .iter()
        .find(|(p, _)| *p == GROOMER)
        .unwrap()
        .1;
    let mut v: Value = serde_json::from_str(text).unwrap();
    v["start"] = json!(level);
    v.to_string()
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
    // A pack the clax has not.
    let (s, v) = d
        .start(
            &aid,
            json!({"agent": "sprints/planner", "request": {"ask": "Plan"}}),
        )
        .await;
    assert_eq!(
        (
            s,
            v["error"]["code"].as_str(),
            v["error"]["message"].as_str()
        ),
        (
            400,
            Some("unknown_agent"),
            Some("sprints/planner: this clax's current version has no pack `sprints`")
        ),
        "{v}"
    );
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
    // `clax.board`.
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
    // Clax's block lists the skill the run is told of in the pack's
    // section, before the section of `skills` (reference 4.3, 4.4).
    let clax_block = system[0]["text"].as_str().unwrap();
    let board_at = clax_block
        .find(
            "\n# board\n\nSkills for these operations, read with `clax.skills.read(name)` \
             when they help:\n- `board/wip-limits`: How to move cards without breaking a column's \
             work-in-progress limit.\n",
        )
        .unwrap_or_else(|| panic!("the board's section lists wip-limits: {clax_block}"));
    let skills_at = clax_block
        .find("\n# skills\n")
        .expect("the skills' section");
    assert!(board_at < skills_at, "{clax_block}");
    assert!(
        !system[1]["text"].as_str().unwrap().contains("wip-limits"),
        "the agent's block is the author's words alone: {system:?}"
    );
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

/// A variant runs its base's words with its narrowing; its version is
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
    // A starter's allow narrows, and never widens: a pattern that matches
    // nothing the agent holds is refused, as a variant's is.
    let (s, v) = d
        .start(
            &aid,
            json!({"agent": "board/groomer", "allow": ["board.cards", "board.selection"], "request": {"ask": "Look"}}),
        )
        .await;
    assert_eq!(
        (
            s,
            v["error"]["code"].as_str(),
            v["error"]["message"].as_str()
        ),
        (
            400,
            Some("agent_stale"),
            Some(
                "allow: `board.selection` matches no operation `board/groomer` holds; it holds \
                 `board.cards`, `board.move`, `board.columns.list`"
            )
        ),
        "{v}"
    );
    let (s, v) = d
        .start(
            &aid,
            json!({"agent": "board/groomer", "allow": ["board.selection", "board.ask"], "request": {"ask": "Look"}}),
        )
        .await;
    assert_eq!(s, 400, "{v}");
    assert!(
        v["error"]["message"].as_str().unwrap().starts_with(
            "allow: `board.selection`, `board.ask` match no operation `board/groomer`"
        ),
        "{v}"
    );
    let (s, v) = d
        .start(
            &aid,
            json!({"agent": "board/groomer", "allow": ["board.cards"], "request": {"ask": "Look"}}),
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
    // The variant's run is sent the groomer's words and its own beside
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
    assert!(!user.contains("In this run you hold"), "{user}");
    assert!(!user.contains("Move everything."), "{user}");
    assert_eq!(sent["system"].as_array().unwrap().len(), 2);
}

/// The declaration a narrowed run is sent names exactly the operations it
/// holds: a starter's `allow` and a variant's take the others out of the
/// system text, and no line beside the request lists them instead.
#[tokio::test]
async fn a_narrowed_run_is_declared_only_what_it_holds() {
    let fake = FakeMessages::start(vec![
        Turn::finish_with(outcome()),
        Turn::finish_with(outcome()),
        Turn::finish_with(outcome()),
    ])
    .await;
    let d = daemon(&fake).await;
    let aid = d.board().await;
    let v1 = d.variant(&aid, "triage-mine", triage(), None).await;
    for (body, holds) in [
        (
            json!({"agent": "board/groomer", "request": {"ask": "Tidy"}}),
            ["cards", "move", "list"].as_slice(),
        ),
        (
            json!({"agent": "board/groomer", "allow": ["board.cards"], "request": {"ask": "Look"}}),
            ["cards"].as_slice(),
        ),
        (
            json!({"agent": "clax:agents/triage-mine", "version": v1, "request": {"ask": "Triage"}}),
            ["cards", "move"].as_slice(),
        ),
    ] {
        let before = fake.requests().len();
        let (s, v) = d.start(&aid, body.clone()).await;
        assert_eq!(s, 201, "{v}");
        d.driver.run_until_idle(BUDGET).await;
        let sent = fake.requests()[before].clone();
        let clax_block = sent["system"][0]["text"].as_str().unwrap();
        let declaration = &clax_block[clax_block.find("declare const clax").unwrap()..];
        for (op, signature) in [
            ("cards", "cards(): Promise<board.Card[]>;"),
            ("move", "move(id: string, to: string): Promise<board.Card>;"),
            ("list", "list(): Promise<board.Column[]>;"),
        ] {
            assert_eq!(
                declaration.contains(signature),
                holds.contains(&op),
                "{body}: `{op}` declared exactly when held:\n{declaration}"
            );
        }
        let user = serde_json::to_string(&sent["messages"][0]).unwrap();
        assert!(!user.contains("In this run you hold"), "{user}");
    }
}

/// A run keeps the hash it was bound to and the variant's copy it was
/// started with, after the pack is republished and the variant rewritten.
#[tokio::test]
async fn a_run_keeps_its_hash_and_its_variant_s_copy() {
    let fake = FakeMessages::start(vec![Turn::finish_with(outcome())]).await;
    let d = daemon(&fake).await;
    let aid = d.board().await;
    let v1 = d.variant(&aid, "triage-mine", triage(), None).await;
    let (s, v) = d
        .start(
            &aid,
            json!({"agent": "clax:agents/triage-mine", "version": v1, "request": {"ask": "Triage"}}),
        )
        .await;
    assert_eq!(s, 201, "{v}");
    let rid = v["run"]["id"].as_str().unwrap().to_string();
    // Republished with another words file; the variant rewritten.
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
        .send(Method::GET, &format!("/api/artifacts/{aid}/packs"), None)
        .await;
    let h2 = packs["packs"][0]["hash"].as_str().unwrap().to_string();
    assert_eq!(packs["packs"][0]["current"], true, "{packs}");
    assert_ne!(h2, BOARD_HASH);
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
}

/// A run started on a long-lived state is bound to it, through the check
/// a thread run's start makes; a name that is no state's is refused.
#[tokio::test]
async fn a_run_may_start_on_a_long_lived_state() {
    let fake = FakeMessages::start(vec![]).await;
    let d = daemon(&fake).await;
    let aid = d.board().await;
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
    // Pat's grant gives no document right: `view`, which the groomer takes.
    let aid = d.board_at(Some("view")).await;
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
    let aid = d.board_at(Some("interact")).await;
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
    let aid = d.board_at(Some("interact")).await;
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

/// A run cancelled while its `kept.commit` is in the artifact's store:
/// the script stops waiting for it, and the commit still lands with its
/// journal row, once.
#[tokio::test]
async fn a_cancel_during_a_kept_commit_keeps_its_row() {
    let fake = FakeMessages::start(vec![
        Turn::script(
            "tu_1",
            "Note it",
            "return await kept.update(\"seen\", (s) => [...(s ?? []), \"c1\"]);",
        ),
        Turn::finish_with(outcome()),
    ])
    .await;
    let (d, cancel) = daemon_cancelling(&fake, |op| {
        matches!(op, clax_store::app_data::AppDataOp::KeptCommit { .. })
    })
    .await;
    let aid = d.board().await;
    let (s, v) = d
        .start(
            &aid,
            json!({"agent": "board/groomer", "kept": "triage", "request": {"ask": "Tidy"}}),
        )
        .await;
    assert_eq!(s, 201, "{v}");
    let rid = v["run"]["id"].as_str().unwrap().to_string();
    cancel.arm(d.driver.clone(), &rid);
    d.driver.run_until_idle(BUDGET).await;
    assert!(cancel.fired());
    cancel.settled().await;
    // The commit landed.
    let data = clax_store::app_data::shim::Docs::of(&d.ts.store)
        .data(&clax_core::ArtifactId::parse(&aid).unwrap())
        .unwrap();
    let parts = data.kept_read("triage", None).unwrap();
    assert_eq!(parts.len(), 1, "{parts:?}");
    assert_eq!(parts[0].json, r#"["c1"]"#);
    // Its row, kept on the commit's own task, which the cancel does not
    // stop: wait for it.
    let commits: Vec<bool> = loop {
        let (_, steps) = d.ts.store.run_with_steps(&rid).unwrap().unwrap();
        let rows: Vec<bool> = steps
            .iter()
            .flat_map(|s| d.ts.store.bot_calls(&rid, s.n).unwrap())
            .filter(|c| c.op() == "kept.commit")
            .map(|c| c.ok())
            .collect();
        if !rows.is_empty() {
            break rows;
        }
        tokio::task::yield_now().await;
    };
    assert_eq!(commits, [true], "the landed commit's row");
}

/// A run stopped at its agent's step cap says which cap it reached, with
/// its value, in the agent route's run and in `GET /api/bot/runs/<id>`'s,
/// and on its stopped step.
#[tokio::test]
async fn a_run_stopped_at_a_cap_says_which_cap_it_reached() {
    let fake = FakeMessages::start(vec![
        Turn::script("tu_1", "Look", "return 1;"),
        Turn::finish_with(outcome()),
    ])
    .await;
    let d = daemon(&fake).await;
    let aid = d.board().await;
    let mut one_step = triage();
    one_step["limits"] = json!({"max_steps": 1});
    let version = d.variant(&aid, "one-step", one_step, None).await;
    let (s, v) = d
        .start(
            &aid,
            json!({"agent": "clax:agents/one-step", "version": version, "request": {"ask": "Look"}}),
        )
        .await;
    assert_eq!(s, 201, "{v}");
    let rid = v["run"]["id"].as_str().unwrap().to_string();
    assert!(v["run"].get("limit").is_none(), "{v}");
    d.driver.run_until_idle(BUDGET).await;
    let (s, v) = d
        .send(
            Method::GET,
            &format!("/api/artifacts/{aid}/agent-runs/{rid}"),
            None,
        )
        .await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(
        (&v["run"]["status"], &v["run"]["reason"], &v["run"]["limit"]),
        (&json!("stopped"), &json!("run_cap"), &json!("1 steps")),
        "{v}"
    );
    let (s, v) = d
        .send(Method::GET, &format!("/api/bot/runs/{rid}"), None)
        .await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["limit"], "1 steps", "{v}");
    let stopped = v["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["kind"] == "stopped")
        .cloned()
        .unwrap_or_default();
    assert_eq!(
        (&stopped["reason"], &stopped["limit"]),
        (&json!("run_cap"), &json!("1 steps")),
        "{v}"
    );
}

/// A run of a clax's agent shows on its clax as the agent at work while
/// it goes, and no longer once it ended.
#[tokio::test]
async fn a_run_of_an_agent_shows_the_agent_working_on_its_clax() {
    let fake = FakeMessages::start(vec![
        Turn::script("tu_1", "Look", "return 1;"),
        Turn::finish_with(outcome()),
    ])
    .await;
    let d = daemon(&fake).await;
    let aid = d.board().await;
    let mut bus = d.ts.events.subscribe();
    let (s, v) = d
        .start(
            &aid,
            json!({"agent": "board/groomer", "request": {"ask": "Tidy"}}),
        )
        .await;
    assert_eq!(s, 201, "{v}");
    d.driver.run_until_idle(BUDGET).await;
    let mut shown = Vec::new();
    while let Ok(ev) = bus.try_recv() {
        if let clax_core::Event::Working {
            artifact_id,
            working,
        } = ev.event
            && artifact_id == aid
        {
            shown.push(
                working
                    .iter()
                    .map(|w| (w.agent.clone(), w.name.clone()))
                    .collect::<Vec<_>>(),
            );
        }
    }
    assert!(
        shown.iter().any(|list| list
            == &[(
                "claxbot:board/groomer".to_string(),
                Some("board/groomer".to_string())
            )]),
        "{shown:?}"
    );
    assert_eq!(shown.last(), Some(&Vec::new()), "{shown:?}");
    assert!(d.ts.working.for_artifact(&aid).is_empty());
}

/// On a hosted Clax the clax's maker stands where the owner stands on a
/// person's own Clax: Mia starts her board's agents from her browser, and
/// may leave a variant's version out; Bo, a collaborator who may send her
/// clax's threads, starts them acting as himself but must name the
/// version. Neither reads the other's run, and the instance's admin, who
/// did not make the clax, reads neither.
#[tokio::test]
async fn on_a_hosted_clax_the_maker_may_omit_a_variant_s_version_and_runs_stay_their_starter_s() {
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
    // An editor writes the clax's documents at `interact`.
    let groomer = groomer_starting_at("interact");
    let mut files = board_files(&[(GROOMER, Some(groomer.as_str()))]);
    files["index.html"] = json!({"content": "<p>board</p>"});
    let aid = h.made_by(&mia, "Board", files).await.unwrap();
    h.share(&mia, &aid, &bo, "editor").await;
    let (s, v) = h
        .api(
            &mia,
            Method::PUT,
            &format!("/api/artifacts/{aid}/docs/clax:agents/triage-mine"),
            Some(json!({"data": triage()})),
        )
        .await;
    assert_eq!(s, 200, "{v}");
    let version = v["doc"]["version"].as_u64().unwrap();
    let start = |b, body: Value| {
        let (h, path) = (&h, format!("/api/artifacts/{aid}/agent-runs"));
        async move { h.api(b, Method::POST, &path, Some(body)).await }
    };
    let variant = json!({"agent": "clax:agents/triage-mine", "request": {"ask": "Triage"}});
    let (s, v) = start(&mia, variant.clone()).await;
    assert_eq!(s, 201, "{v}");
    assert_eq!(v["run"]["variant"]["version"], version, "{v}");
    let mias = v["run"]["id"].as_str().unwrap().to_string();
    let (s, v) = start(&bo, variant.clone()).await;
    assert_eq!(
        (s, v["error"]["code"].as_str()),
        (400, Some("version_required")),
        "{v}"
    );
    let mut pinned = variant;
    pinned["version"] = json!(version);
    let (s, v) = start(&bo, pinned).await;
    assert_eq!(s, 201, "{v}");
    let bos = v["run"]["id"].as_str().unwrap().to_string();
    assert_eq!(h.ts.store.run(&bos).unwrap().unwrap().person, bo.pid);
    assert_eq!(h.ts.store.run(&mias).unwrap().unwrap().person, mia.pid);
    let get = |b, rid: &str| {
        let (h, path) = (&h, format!("/api/artifacts/{aid}/agent-runs/{rid}"));
        async move { h.api(b, Method::GET, &path, None).await }
    };
    assert_eq!(get(&mia, &mias).await.0, 200);
    assert_eq!(get(&bo, &bos).await.0, 200);
    assert_eq!(get(&mia, &bos).await.0, 404);
    assert_eq!(get(&bo, &mias).await.0, 404);
    // The instance's admin oversees it at most: never its agent or result.
    let (s, v) = get(&admin, &mias).await;
    assert!(
        s == 404 || (s == 200 && v["run"]["agent"].is_null() && v["run"]["result"].is_null()),
        "{s}: {v}"
    );
}

impl Daemon {
    /// The board's groomer's `words_by`, as `GET /api/artifacts/<aid>/packs`
    /// says it.
    async fn groomer_words_by(&self, aid: &str) -> Value {
        let (s, v) = self
            .send(Method::GET, &format!("/api/artifacts/{aid}/packs"), None)
            .await;
        assert_eq!(s, 200, "{v}");
        assert_eq!(v["packs"][0]["agents"][0]["name"], "groomer", "{v}");
        v["packs"][0]["agents"][0]["words_by"].clone()
    }

    /// The `words_by` of a start of the groomer, which is stopped before
    /// the driver runs it.
    async fn started_words_by(&self, aid: &str) -> Value {
        let (s, v) = self
            .start(
                aid,
                json!({"agent": "board/groomer", "request": {"ask": "Tidy"}}),
            )
            .await;
        assert_eq!(s, 201, "{v}");
        let rid = v["run"]["id"].as_str().unwrap();
        let (s, c) = self
            .send(
                Method::POST,
                &format!("/api/artifacts/{aid}/agent-runs/{rid}/cancel"),
                None,
            )
            .await;
        assert_eq!(s, 200, "{c}");
        v["run"]["words_by"].clone()
    }
}

/// `words_by` is information for the starter, never a condition of the
/// start: a version whose file map cannot be read leaves it `null`, and
/// the start makes exactly one run, handed to the driver.
#[tokio::test]
async fn a_start_whose_words_by_cannot_be_read_makes_one_run_and_starts_it() {
    let fake = FakeMessages::start(vec![Turn::finish_with(outcome())]).await;
    let d = daemon(&fake).await;
    let aid = d.board().await;
    // A later version that changes only the page: the walk for the words
    // goes down to version 1, whose file map is then made unreadable.
    let mut files = board_files(&[]);
    files["index.html"] = json!({"content": "<p>board 2</p>"});
    let r =
        d.ts.authed(
            d.ts.client
                .post(format!("{}/api/artifacts/{aid}/versions", d.ts.base)),
        )
        .json(&json!({"if_version": 1, "files": files}));
    let (s, v) = json_of(r.send().await.unwrap()).await;
    assert!(s == 200 || s == 201, "{s}: {v}");
    let db = rusqlite::Connection::open(d.ts.home.db_path()).unwrap();
    let changed = db
        .execute(
            "UPDATE versions SET files_json = '{' WHERE artifact_id = ?1 AND n = 1",
            [&aid],
        )
        .unwrap();
    assert_eq!(changed, 1);
    let (s, v) = d
        .start(
            &aid,
            json!({"agent": "board/groomer", "request": {"ask": "Tidy"}}),
        )
        .await;
    assert_eq!(s, 201, "{v}");
    assert_eq!(v["run"]["words_by"], Value::Null, "{v}");
    assert_eq!(d.ts.store.runs_for_artifact(&aid, 10).unwrap().len(), 1);
    d.driver.run_until_idle(BUDGET).await;
    assert_eq!(fake.requests().len(), 1, "the run was started");
}

/// Who last wrote an agent's words, as the packs read and a start say it:
/// a person's publish, then a person's agent's (through its session), then
/// a ClaxBot run's `draft.publish` (with the run); a later version that
/// changes only another file keeps the version that wrote them.
#[tokio::test]
async fn whoever_starts_an_agent_is_told_who_last_wrote_its_words() {
    let edit = "await clax.files.replace('packs/board/agents/groomer.txt', \
                'You groom the board.', 'You groom the board gently.');\n\
                const p = await clax.draft.publish({note: 'Gentler'});\n\
                return p.version;";
    let fake = FakeMessages::start(vec![
        Turn::script("tu_1", "Make the groomer gentler", edit),
        Turn::finish("Made the groomer gentler."),
    ])
    .await;
    let d = daemon(&fake).await;
    let aid = d.board().await;
    // Published by a person, with no agent session.
    let person = json!({"version": 1, "kind": "person"});
    assert_eq!(d.groomer_words_by(&aid).await, person);
    assert_eq!(d.started_words_by(&aid).await, person);
    // A person's agent rewrites the words through its session.
    let sid = d.ts.register_session("claude", "words-1").await["id"]
        .as_str()
        .unwrap()
        .to_string();
    let mut files = board_files(&[(
        "packs/board/agents/groomer.txt",
        Some("You groom the board. Read the cards and the columns.\n"),
    )]);
    files["index.html"] = json!({"content": "<p>board 2</p>"});
    let r =
        d.ts.authed(
            d.ts.client
                .post(format!("{}/api/artifacts/{aid}/versions", d.ts.base)),
        )
        .header("x-clax-session", &sid)
        .json(&json!({"if_version": 1, "files": files}));
    let (s, v) = json_of(r.send().await.unwrap()).await;
    assert!(s == 200 || s == 201, "{s}: {v}");
    let agent = json!({"version": 2, "kind": "agent"});
    assert_eq!(d.groomer_words_by(&aid).await, agent);
    assert_eq!(d.started_words_by(&aid).await, agent);
    // A ClaxBot run, sent a thread, rewrites them with `draft.publish`.
    let tid = d.ts.thread(&aid, 2, "Make the groomer gentler.").await["id"]
        .as_str()
        .unwrap()
        .to_string();
    let r =
        d.ts.client
            .post(format!(
                "{}/api/artifacts/{aid}/threads/{tid}/send",
                d.ts.base
            ))
            .header("cookie", d.ts.owner_cookie())
            .json(&json!({"to": "claxbot"}));
    let (s, v) = json_of(r.send().await.unwrap()).await;
    assert_eq!(s, 200, "{v}");
    let bot_run = v["run"]["id"].as_str().unwrap().to_string();
    // The words are the pack's, so its cases run: the run parks on the
    // version it proposed until the candidate is published, then goes on.
    d.driver.run_until_idle(BUDGET).await;
    clax_testkit::until("the run's candidate is published", || async {
        let run = d.ts.store.run(&bot_run).unwrap()?;
        (run.status != clax_store::bot_runs::RunStatus::Parked).then_some(())
    })
    .await;
    d.driver.run_until_idle(BUDGET).await;
    assert_eq!(d.script_value(&bot_run).await, 3);
    let claxbot = json!({"version": 3, "kind": "claxbot", "run": bot_run});
    assert_eq!(d.groomer_words_by(&aid).await, claxbot);
    assert_eq!(d.started_words_by(&aid).await, claxbot);
    // A version that changes only the page keeps the version that wrote
    // the words.
    let (s, v) = d
        .send(
            Method::POST,
            &format!("/api/artifacts/{aid}/versions"),
            Some(json!({"if_version": 3, "files": {"index.html": {"content": "<p>board 4</p>"}}})),
        )
        .await;
    assert!(s == 200 || s == 201, "{s}: {v}");
    assert_eq!(d.groomer_words_by(&aid).await, claxbot);
    assert_eq!(d.started_words_by(&aid).await, claxbot);
}

/// A connected person `name` with ClaxBot, their agent registered (its
/// client and session ID), their grant narrowed to reading every artifact
/// and sending its threads, and to `db`, a `clax-db` level for reading
/// and writing (none for `None`, which leaves them at `view`); `clax:full`
/// (`admin`) for `Some("full")`.
async fn person_at(d: &Daemon, name: &str, db: Option<&str>) -> (clax_testkit::TestClient, String) {
    use clax_store::flags::Flag;
    let c = d.ts.connect_person(name, "clax:full").await;
    let grant = c.grant_id();
    let person = d.ts.store.viewer_of_grant(&grant).unwrap().public_id;
    let st = d.ts.store.clone();
    let db = db.map(str::to_string);
    tokio::task::spawn_blocking(move || {
        st.set_flags(&AuditCtx::DAEMON, &person, &[(Flag::Claxbot, true)])
            .unwrap();
        if db.as_deref() != Some("full") {
            let mut rights = vec![
                json!({"type": "clax-artifacts", "actions": ["read"], "locations": ["*"]}),
                json!({"type": "clax-comments", "actions": ["read", "send"], "locations": ["*"]}),
            ];
            if let Some(level) = db {
                rights.push(json!({"type": "clax-db", "actions": ["read", "write"], "level": level, "locations": ["*"]}));
            }
            let narrow = clax_core::rights::Rights::parse(&json!(rights)).unwrap();
            st.narrow_grant(&AuditCtx::DAEMON, &grant, Some(narrow))
                .unwrap();
        }
    })
    .await
    .unwrap();
    let harness = format!("{}-1", name.to_lowercase());
    let sid = c.register("claude", &harness).await["id"]
        .as_str()
        .unwrap()
        .to_string();
    (c, sid)
}

/// What a start on `aid` by `who` (a person's agent) answers.
async fn start_as(
    who: &(clax_testkit::TestClient, String),
    aid: &str,
    body: Value,
) -> (u16, Value) {
    let (c, sid) = who;
    json_of(
        c.agent(
            "POST",
            &format!("/api/artifacts/{aid}/agent-runs"),
            Some(sid),
            Some(body),
        )
        .await,
    )
    .await
}

const NOT_ANSWERING: &str = "`board/groomer` is started only by whoever answers for this clax \
                             (its owner; on a hosted Clax its maker) and their agents";

/// An agent whose file names no start level is started by whoever
/// answers for the clax and their agents alone: a connected person who
/// may send the clax's threads to ClaxBot, at `admin`, is refused, and
/// so is a variant of it.
#[tokio::test]
async fn an_agent_with_no_start_level_is_started_only_by_who_answers_for_the_clax() {
    let fake = FakeMessages::start(vec![]).await;
    let d = daemon_on_lan(&fake).await;
    let aid = d.board().await;
    let body = json!({"agent": "board/groomer", "request": {"ask": "Tidy"}});
    let (s, v) = d.start(&aid, body.clone()).await;
    assert_eq!(s, 201, "the owner's agent: {v}");
    let ada = person_at(&d, "Ada", Some("full")).await;
    let (s, v) = start_as(&ada, &aid, body).await;
    assert_eq!(
        (
            s,
            v["error"]["code"].as_str(),
            v["error"]["message"].as_str()
        ),
        (403, Some("not_permitted"), Some(NOT_ANSWERING)),
        "{v}"
    );
    let v1 = d.variant(&aid, "triage-mine", triage(), None).await;
    let (s, v) = start_as(
        &ada,
        &aid,
        json!({"agent": "clax:agents/triage-mine", "version": v1, "request": {"ask": "x"}}),
    )
    .await;
    assert_eq!(
        (s, v["error"]["code"].as_str()),
        (403, Some("not_permitted")),
        "{v}"
    );
}

/// Each start level admits exactly the callers the clax's db rules put at
/// that level or above (the level a run of theirs writes the clax's
/// documents at), and the owner's agent at every one; sending the clax's
/// threads (Viv, Ian and Ada all may) counts for nothing. Two people at
/// the same level never see each other's runs.
#[tokio::test]
async fn each_start_level_admits_exactly_the_callers_at_that_level_or_above() {
    let fake = FakeMessages::start(vec![]).await;
    let d = daemon_on_lan(&fake).await;
    let viv = person_at(&d, "Viv", None).await;
    let ian = person_at(&d, "Ian", Some("interact")).await;
    let ada = person_at(&d, "Ada", Some("full")).await;
    let body = json!({"agent": "board/groomer", "request": {"ask": "Tidy"}});
    // Who of Viv (`view`), Ian (`interact`) and Ada (`admin`) may start.
    for (level, may) in [
        ("public", [true, true, true]),
        ("view", [true, true, true]),
        ("interact", [false, true, true]),
        ("admin", [false, false, true]),
        ("owner", [false, false, false]),
    ] {
        let aid = d.board_at(Some(level)).await;
        let (s, v) = d.start(&aid, body.clone()).await;
        assert_eq!(s, 201, "{level}, the owner's agent: {v}");
        let mut runs = Vec::new();
        for ((who, at), may) in [(&viv, "view"), (&ian, "interact"), (&ada, "admin")]
            .into_iter()
            .zip(may)
        {
            let (s, v) = start_as(who, &aid, body.clone()).await;
            if may {
                assert_eq!(s, 201, "{level}, {at}: {v}");
                runs.push((at, who, v["run"]["id"].as_str().unwrap().to_string()));
                continue;
            }
            let says = if level == "owner" {
                NOT_ANSWERING.to_string()
            } else {
                format!(
                    "`board/groomer` is started at level `{level}` or above, and you are at `{at}` on this clax"
                )
            };
            assert_eq!(
                (
                    s,
                    v["error"]["code"].as_str(),
                    v["error"]["message"].as_str()
                ),
                (403, Some("not_permitted"), Some(says.as_str())),
                "{level}, {at}: {v}"
            );
        }
        // Each run is its starter's: another starter finds none of it.
        for (at, _, rid) in &runs {
            let route = format!("/api/artifacts/{aid}/agent-runs/{rid}");
            for (other, (c, sid), _) in &runs {
                let (s, v) = json_of(c.agent("GET", &route, Some(sid), None).await).await;
                let want = if at == other { 200 } else { 404 };
                assert_eq!(s, want, "{level}: {other} reads {at}'s run: {v}");
            }
        }
    }
}

/// On a hosted Clax a member starts an agent at the level the clax's share
/// with them gives (never above their own rights'): Bo, a collaborator it
/// is shared with to view, is at `view`; Cy, shared with to edit, at
/// `interact`; its maker, Mia, answers for it and meets every level.
#[tokio::test]
async fn on_a_hosted_clax_a_share_caps_the_level_a_member_starts_at() {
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
    let collaborator = Some(json!("clax:collaborator"));
    let bo = h.person(&admin, "Bo", collaborator.clone()).await;
    let cy = h.person(&admin, "Cy", collaborator).await;
    for b in [&mia, &bo, &cy] {
        h.claxbot_for(&admin, b).await;
    }
    let body = json!({"agent": "board/groomer", "request": {"ask": "Tidy"}});
    for start in [None, Some("interact")] {
        let groomer = start.map(groomer_starting_at);
        let mut files = match &groomer {
            Some(g) => board_files(&[(GROOMER, Some(g.as_str()))]),
            None => board_files(&[]),
        };
        files["index.html"] = json!({"content": "<p>board</p>"});
        let aid = h.made_by(&mia, "Board", files).await.unwrap();
        h.share(&mia, &aid, &bo, "viewer").await;
        h.share(&mia, &aid, &cy, "editor").await;
        let path = format!("/api/artifacts/{aid}/agent-runs");
        let start_as = |b| h.api(b, Method::POST, &path, Some(body.clone()));
        let (s, v) = start_as(&mia).await;
        assert_eq!(s, 201, "{start:?}, the maker: {v}");
        let (s, v) = start_as(&cy).await;
        match start {
            None => assert_eq!(
                (s, v["error"]["message"].as_str()),
                (403, Some(NOT_ANSWERING)),
                "{v}"
            ),
            Some(_) => assert_eq!(s, 201, "an editor at interact: {v}"),
        }
        let (s, v) = start_as(&bo).await;
        let says = match start {
            None => NOT_ANSWERING.to_string(),
            Some(_) => "`board/groomer` is started at level `interact` or above, and you are at \
                        `view` on this clax"
                .to_string(),
        };
        assert_eq!(
            (
                s,
                v["error"]["code"].as_str(),
                v["error"]["message"].as_str()
            ),
            (403, Some("not_permitted"), Some(says.as_str())),
            "{start:?}: {v}"
        );
        // The instance's admin, beyond the clax and given no share,
        // does not read it: no start.
        let (s, v) = start_as(&admin).await;
        assert_eq!(s, 404, "{v}");
    }
}
