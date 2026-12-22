//! The decisions that matter, confirmed in the owner's browser while an
//! agent is live (`clax_http::confirm`): a decision made with the daemon
//! token answers 202 `confirmation_pending` and changes nothing until the
//! owner clicks Confirm in a browser an agent cannot have opened; the same
//! call made again with the confirmation's ID then goes ahead, once.

use clax_core::working::ManualClock;
use clax_testkit::passkey::SoftPasskey;
use clax_testkit::remotes::{self, Public};
use clax_testkit::{TestServer, error_code as code};
use reqwest::Method;
use serde_json::{Value, json};
use std::sync::Arc;

/// The confirmation a 202 asked for: its ID, after checking the answer's
/// shape.
fn pending(ts: &TestServer, (status, v): &(u16, Value)) -> String {
    assert_eq!(*status, 202, "{v}");
    assert_eq!(v["status"], "confirmation_pending", "{v}");
    let id = v["confirmation_id"].as_str().unwrap().to_string();
    assert!(id.starts_with("cf_"), "{id}");
    let url = v["confirm_url"].as_str().unwrap();
    assert!(url.starts_with("http://"), "{url}");
    assert!(
        url.ends_with(&format!(":{}/inbox?confirm={id}", ts.addr.port())),
        "{url}"
    );
    id
}

async fn open_world(ts: &TestServer, aid: &str, confirm: Option<&str>) -> (u16, Value) {
    ts.token_call(
        Method::PATCH,
        &format!("/api/artifacts/{aid}"),
        json!({"site_access": "world"}),
        confirm,
    )
    .await
}

async fn site_is_open(ts: &TestServer, aid: &str) -> bool {
    ts.site_get_anon(aid, "/").await.status() == 200
}

async fn page(ts: &TestServer, title: &str) -> String {
    ts.publish(title, &[("index.html", "<h1>hi</h1>")]).await["artifact"]["id"]
        .as_str()
        .unwrap()
        .to_string()
}

fn ask_body() -> Value {
    json!({"source": "ask", "questions": [{"question": "Ship it?", "header": "Ship",
        "options": [{"label": "Yes"}, {"label": "No"}]}]})
}

#[tokio::test]
async fn a_token_decision_waits_for_the_browser_while_an_agent_is_live() {
    let ts = TestServer::spawn().await;
    let aid = page(&ts, "Ship").await;
    ts.register_session("claude", "c-1").await;
    let first = open_world(&ts, &aid, None).await;
    let id = pending(&ts, &first);
    assert_eq!(first.1["decision"], "open “Ship”'s site to the world");
    assert!(!site_is_open(&ts, &aid).await, "nothing changed");
    // Asked again, it is the same confirmation, still waiting.
    assert_eq!(pending(&ts, &open_world(&ts, &aid, None).await), id);
    // The token reads it, and the owner's browser lists it with the agents live now.
    let (s, v) = ts
        .token_call(
            Method::GET,
            &format!("/api/confirmations/{id}"),
            json!(null),
            None,
        )
        .await;
    assert_eq!(
        (s, v["confirmation"]["status"].as_str()),
        (200, Some("open"))
    );
    let (s, v) = ts
        .as_browser_confirming(
            &ts.owner_cookie(),
            Method::GET,
            "/api/confirmations",
            json!(null),
            None,
        )
        .await;
    assert_eq!(s, 200);
    let listed = &v["confirmations"][0];
    assert_eq!(listed["id"], id.as_str());
    assert_eq!(listed["words"], "open “Ship”'s site to the world");
    assert_eq!(listed["agents"][0]["harness"], "claude");
    ts.confirm(&id, true).await;
    let (s, v) = ts
        .token_call(
            Method::GET,
            &format!("/api/confirmations/{id}?wait=5"),
            json!(null),
            None,
        )
        .await;
    assert_eq!(
        (s, v["confirmation"]["status"].as_str()),
        (200, Some("approved"))
    );
    let (s, v) = open_world(&ts, &aid, Some(&id)).await;
    assert_eq!(s, 200, "{v}");
    assert!(site_is_open(&ts, &aid).await);
}

/// An answer, like a comment, is advice the agent acts on, not a decision
/// the daemon carries out: the token's answer is made at once while an
/// agent is live, recorded as the CLI's. The owner's agent answering is
/// refused as before.
#[tokio::test]
async fn a_token_answer_is_made_at_once_while_an_agent_is_live() {
    let ts = TestServer::spawn().await;
    let sid = ts.register_session("claude", "c-a").await["id"]
        .as_str()
        .unwrap()
        .to_string();
    let qid = ts.ask(&sid, ask_body()).await["question"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let (s, v) = ts
        .token_call(
            Method::POST,
            &format!("/api/questions/{qid}/answer"),
            json!({"answers": [{"selected": ["Yes"]}]}),
            None,
        )
        .await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["question"]["answered_via"], "cli", "{v}");
    assert_eq!(ts.question_status(&qid).await, "answered");
    let qid = ts.ask(&sid, ask_body()).await["question"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let res = ts
        .authed(
            ts.client
                .post(format!("{}/api/questions/{qid}/answer", ts.base)),
        )
        .header("x-clax-channel", "agent")
        .json(&json!({"answers": [{"selected": ["Yes"]}]}))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 403);
    let v: Value = res.json().await.unwrap();
    assert_eq!(code(&v), "not_for_agents");
}

/// On a localhost daemon the token is an external driver's, and a session
/// named `app` is one only a holder of the token could register: it makes
/// the token's decisions wait like any other agent's. (The Clax app's own
/// core is in process and asks for none: crates/clax-embed/tests/embed.rs
/// the_apps_own_calls_decide_at_once_while_an_agent_is_live.)
#[tokio::test]
async fn on_a_localhost_daemon_the_token_still_waits_while_an_app_session_is_live() {
    let ts = TestServer::spawn().await;
    ts.register_session("app", "install-1").await;
    let aid = page(&ts, "Site").await;
    let first = open_world(&ts, &aid, None).await;
    pending(&ts, &first);
    assert!(!site_is_open(&ts, &aid).await, "nothing changed");
}

#[tokio::test]
async fn with_no_agent_live_the_token_answers_at_once() {
    let ts = TestServer::spawn().await;
    let aid = page(&ts, "Plain").await;
    let (s, v) = open_world(&ts, &aid, None).await;
    assert_eq!(s, 200, "{v}");
    assert!(site_is_open(&ts, &aid).await);
}

/// Ending every session with the token does not turn confirmations off:
/// an agent ended less than ten minutes ago still counts.
#[tokio::test]
async fn ending_every_agent_keeps_confirmations_on_for_ten_minutes() {
    let clock = Arc::new(ManualClock::at("2026-10-29T10:00:00Z"));
    let ts = TestServer::spawn_with_clock(clock.clone()).await;
    let aid = page(&ts, "Held").await;
    let sid = ts.register_session("claude", "c-2").await["id"]
        .as_str()
        .unwrap()
        .to_string();
    ts.end_session(&sid).await;
    let id = pending(&ts, &open_world(&ts, &aid, None).await);
    // The card lists the agent that ended, as one that could have asked.
    let (_, v) = ts
        .as_browser_confirming(
            &ts.owner_cookie(),
            Method::GET,
            "/api/confirmations",
            json!(null),
            None,
        )
        .await;
    assert!(
        v["confirmations"][0]["agents"][0]["ended_at"].is_string(),
        "{v}"
    );
    clock.advance(clax_http::confirm::CONFIRMATION_TTL_SECS - 1);
    assert_eq!(pending(&ts, &open_world(&ts, &aid, None).await), id);
    clock.advance(1);
    let (s, v) = open_world(&ts, &aid, None).await;
    assert_eq!(s, 200, "{v}");
    assert!(site_is_open(&ts, &aid).await);
}

/// Only the owner's own agents on this machine count: an agent of another
/// machine never holds the daemon token.
#[tokio::test]
async fn a_connected_persons_agent_alone_makes_nothing_wait() {
    let ts = TestServer::spawn_on("0.0.0.0".parse().unwrap(), |_| {}).await;
    let sam = ts.connect_person("Sam", "clax:collaborator").await;
    sam.register("claude", "sam-1").await;
    let aid = page(&ts, "Plain").await;
    let (s, v) = open_world(&ts, &aid, None).await;
    assert_eq!(s, 200, "{v}");
    // The owner's own agent does.
    ts.register_session("claude", "owner-1").await;
    let other = page(&ts, "Other").await;
    pending(&ts, &open_world(&ts, &other, None).await);
    let (_, v) = ts
        .as_browser_confirming(
            &ts.owner_cookie(),
            Method::GET,
            "/api/confirmations",
            json!(null),
            None,
        )
        .await;
    let agents = v["confirmations"][0]["agents"].as_array().unwrap().clone();
    assert_eq!(
        agents.len(),
        1,
        "only the owner's agent is listed: {agents:?}"
    );
}

/// Pairing the extension is itself confirmed while an agent is live; a
/// paired extension then decides as the owner's browser.
#[tokio::test]
async fn pairing_the_extension_while_an_agent_is_live_asks_first() {
    let ts = TestServer::spawn().await;
    let sid = ts.register_session("claude", "c-9").await["id"]
        .as_str()
        .unwrap()
        .to_string();
    let mint = json!({"extension_id": ts.extension_id()});
    let first = ts
        .token_call(
            Method::POST,
            "/api/extension/credentials",
            mint.clone(),
            None,
        )
        .await;
    let id = pending(&ts, &first);
    assert!(
        first.1.get("credential").is_none(),
        "no credential before it is confirmed"
    );
    assert_eq!(
        first.1["decision"],
        "pair the Clax extension, which then acts as your browser"
    );
    ts.confirm(&id, true).await;
    let (s, v) = ts
        .token_call(Method::POST, "/api/extension/credentials", mint, Some(&id))
        .await;
    assert_eq!(s, 200, "{v}");
    assert!(v["credential"].is_string());
    // The paired extension then acts for the owner: it answers a question.
    let ext = ts.extension().await;
    let qid = ts.ask(&sid, ask_body()).await["question"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let res = ext
        .post(
            &format!("/api/questions/{qid}/answer"),
            json!({"answers": [{"selected": ["Yes"]}]}),
        )
        .await;
    assert_eq!(res.status(), 200, "{}", res.text().await.unwrap());
    assert_eq!(ts.question_status(&qid).await, "answered");
}

#[tokio::test]
async fn a_confirmation_approves_only_its_own_decision_once() {
    let ts = TestServer::spawn().await;
    let (a, b) = (page(&ts, "A").await, page(&ts, "B").await);
    ts.register_session("claude", "c-3").await;
    let id = pending(&ts, &open_world(&ts, &a, None).await);
    ts.confirm(&id, true).await;
    // B's opening is another decision.
    let (s, v) = open_world(&ts, &b, Some(&id)).await;
    assert_eq!((s, code(&v)), (403, "confirmation_mismatch"));
    assert!(!site_is_open(&ts, &b).await);
    let (s, v) = open_world(&ts, &a, Some(&id)).await;
    assert_eq!(s, 200, "{v}");
    assert!(site_is_open(&ts, &a).await);
    // Closed again (closing asks no one), it is not opened by the same confirmation twice.
    let (s, _) = ts
        .token_call(
            Method::PATCH,
            &format!("/api/artifacts/{a}"),
            json!({"site_access": "private"}),
            None,
        )
        .await;
    assert_eq!(s, 200);
    let (s, v) = open_world(&ts, &a, Some(&id)).await;
    assert_eq!((s, code(&v)), (409, "confirmation_used"));
    assert!(!site_is_open(&ts, &a).await);
    let (s, v) = open_world(&ts, &a, Some("cf_none")).await;
    assert_eq!((s, code(&v)), (404, "unknown_confirmation"));
}

#[tokio::test]
async fn a_declined_or_expired_confirmation_changes_nothing() {
    let clock = Arc::new(ManualClock::at("2026-10-29T10:00:00Z"));
    let ts = TestServer::spawn_with_clock(clock.clone()).await;
    let aid = page(&ts, "Held").await;
    ts.register_session("claude", "c-4").await;
    let id = pending(&ts, &open_world(&ts, &aid, None).await);
    ts.confirm(&id, false).await;
    let (s, v) = open_world(&ts, &aid, Some(&id)).await;
    assert_eq!((s, code(&v)), (403, "declined"));
    assert!(!site_is_open(&ts, &aid).await);
    // A new call asks anew; ten minutes on, it has expired unanswered.
    let id = pending(&ts, &open_world(&ts, &aid, None).await);
    clock.advance(clax_http::confirm::CONFIRMATION_TTL_SECS);
    let (s, v) = open_world(&ts, &aid, Some(&id)).await;
    assert_eq!((s, code(&v)), (410, "confirmation_expired"));
    let res = ts.confirm_raw(&id, true).await;
    assert_eq!(res.status(), 410);
    assert!(!site_is_open(&ts, &aid).await);
    // Approved but left unused past its time, it expires too.
    let id = pending(&ts, &open_world(&ts, &aid, None).await);
    ts.confirm(&id, true).await;
    clock.advance(clax_http::confirm::CONFIRMATION_TTL_SECS);
    let (s, v) = open_world(&ts, &aid, Some(&id)).await;
    assert_eq!((s, code(&v)), (410, "confirmation_expired"));
    assert!(!site_is_open(&ts, &aid).await);
}

/// By default any owner browser session decides and confirms, one opened
/// while an agent was live among them; the token and the extension confirm
/// nothing.
#[tokio::test]
async fn any_owner_browser_session_confirms_by_default() {
    let ts = TestServer::spawn().await;
    let aid = page(&ts, "Mine").await;
    ts.register_session("claude", "c-5").await;
    let minted = ts.login("").await.cookie;
    let path = format!("/api/artifacts/{aid}");
    let body = json!({"site_access": "world"});
    let id = pending(
        &ts,
        &ts.token_call(Method::PATCH, &path, body.clone(), None)
            .await,
    );
    let answer = format!("/api/confirmations/{id}");
    let (s, v) = ts
        .token_call(Method::POST, &answer, json!({"approve": true}), None)
        .await;
    assert_eq!((s, code(&v)), (403, "browser_required"), "the token");
    let ext = ts.extension().await;
    let res = ext.post(&answer, json!({"approve": true})).await;
    assert_ne!(res.status(), 200, "the extension");
    assert!(!site_is_open(&ts, &aid).await);
    // A session opened while the agent was live confirms it.
    let (s, v) = ts
        .as_browser_confirming(
            &minted,
            Method::POST,
            &answer,
            json!({"approve": true}),
            None,
        )
        .await;
    assert_eq!(
        (s, v["confirmation"]["status"].as_str()),
        (200, Some("approved")),
        "{v}"
    );
    let (s, v) = ts
        .token_call(Method::PATCH, &path, body.clone(), Some(&id))
        .await;
    assert_eq!(s, 200, "{v}");
    assert!(site_is_open(&ts, &aid).await);
    // And decides at once.
    let other = page(&ts, "Other").await;
    let (s, v) = ts
        .as_browser_confirming(
            &minted,
            Method::PATCH,
            &format!("/api/artifacts/{other}"),
            body,
            None,
        )
        .await;
    assert_eq!(s, 200, "{v}");
}

/// The owner's browser's answer to a confirmation is in the audit.
#[tokio::test]
async fn a_confirmation_answered_in_the_browser_is_audited() {
    let ts = TestServer::spawn().await;
    let aid = page(&ts, "Audited").await;
    ts.register_session("claude", "c-k").await;
    let id = pending(&ts, &open_world(&ts, &aid, None).await);
    ts.confirm(&id, true).await;
    let (s, v) = open_world(&ts, &aid, Some(&id)).await;
    assert_eq!(s, 200, "{v}");
    let answered: Vec<_> = ts
        .store
        .events_after(0, 10_000)
        .unwrap()
        .into_iter()
        .filter(|r| r.kind == "confirmation.answer")
        .collect();
    assert_eq!(answered.len(), 1);
    assert!(
        answered[0].body.contains("\"via\":\"shell\""),
        "{answered:?}"
    );
    assert!(answered[0].actor.contains("\"owner\""), "{answered:?}");
}

/// The question an agent's site opening waits on asks no browser
/// confirmation of a token answer, since only an answer made in the
/// browser approves it: the token's answer is the CLI's, and the opening is
/// refused.
#[tokio::test]
async fn a_token_answer_to_a_site_openings_question_asks_nothing_and_approves_nothing() {
    let ts = TestServer::spawn().await;
    let aid = page(&ts, "Mine").await;
    let sid = ts.register_session("claude", "c-w").await["id"]
        .as_str()
        .unwrap()
        .to_string();
    let open = |qid: Option<String>| {
        let mut body = json!({"site_access": "world"});
        if let Some(q) = qid {
            body["question_id"] = json!(q);
        }
        let req = ts
            .authed(ts.client.patch(format!("{}/api/artifacts/{aid}", ts.base)))
            .header("x-clax-session", &sid)
            .json(&body);
        async move {
            let res = req.send().await.unwrap();
            let status = res.status().as_u16();
            (status, res.json::<Value>().await.unwrap_or_default())
        }
    };
    let (s, v) = open(None).await;
    assert_eq!(
        (s, v["status"].as_str()),
        (202, Some("approval_pending")),
        "{v}"
    );
    let qid = v["question_id"].as_str().unwrap().to_string();
    let (s, v) = ts
        .token_call(
            Method::POST,
            &format!("/api/questions/{qid}/answer"),
            json!({"answers": [{"selected": ["Open to the world"]}]}),
            None,
        )
        .await;
    assert_eq!(
        (s, v["question"]["answered_via"].as_str()),
        (200, Some("cli")),
        "{v}"
    );
    let (s, v) = open(Some(qid)).await;
    assert_eq!((s, code(&v)), (403, "not_approved"), "{v}");
    assert!(!site_is_open(&ts, &aid).await);
}

/// The assertion of `key` over a new challenge for `purpose` (with its
/// IDs in `body`), at signature counter `count`.
async fn assertion(ts: &TestServer, key: &SoftPasskey, body: Value, count: u32) -> Value {
    let (origin, rp) = ts.passkey_rp().await;
    let c = ts.passkey_challenge(&ts.owner_cookie(), body).await;
    key.assertion(&c, &origin, &rp, count)
}

/// With a passkey registered and required, approving takes its assertion
/// over a challenge bound to that very confirmation, used once, with a
/// growing counter.
#[tokio::test]
async fn with_passkeys_required_confirming_takes_a_valid_assertion() {
    let ts = TestServer::spawn().await;
    let key = SoftPasskey::new();
    ts.require_passkey(&key).await;
    let (a, b) = (page(&ts, "A").await, page(&ts, "B").await);
    ts.register_session("claude", "c-p1").await;
    let ida = pending(&ts, &open_world(&ts, &a, None).await);
    let idb = pending(&ts, &open_world(&ts, &b, None).await);
    let owner = ts.owner_cookie();
    let post = |id: &str, body: Value| {
        let (ts, owner, path) = (&ts, owner.clone(), format!("/api/confirmations/{id}"));
        async move {
            ts.as_browser_confirming(&owner, Method::POST, &path, body, None)
                .await
        }
    };
    let (s, v) = post(&ida, json!({"approve": true})).await;
    assert_eq!((s, code(&v)), (403, "passkey_required"), "{v}");
    let good = assertion(
        &ts,
        &key,
        json!({"purpose": "confirm", "confirmation_id": ida}),
        1,
    )
    .await;
    // A's assertion is not B's.
    let (s, v) = post(&idb, json!({"approve": true, "assertion": good})).await;
    assert_eq!((s, code(&v)), (403, "passkey_refused"), "{v}");
    // Spent by that try, A's challenge answers nothing more either.
    let (s, v) = post(&ida, json!({"approve": true, "assertion": good})).await;
    assert_eq!((s, code(&v)), (403, "passkey_refused"), "{v}");
    let good = assertion(
        &ts,
        &key,
        json!({"purpose": "confirm", "confirmation_id": ida}),
        1,
    )
    .await;
    let (s, v) = post(&ida, json!({"approve": true, "assertion": good.clone()})).await;
    assert_eq!(
        (s, v["confirmation"]["status"].as_str()),
        (200, Some("approved")),
        "{v}"
    );
    let (s, v) = open_world(&ts, &a, Some(&ida)).await;
    assert_eq!(s, 200, "{v}");
    // Replayed for B: its challenge is A's, and spent.
    let (s, v) = post(&idb, json!({"approve": true, "assertion": good})).await;
    assert_eq!((s, code(&v)), (403, "passkey_refused"), "{v}");
    // A counter that did not grow (a cloned key) is refused.
    let stale = assertion(
        &ts,
        &key,
        json!({"purpose": "confirm", "confirmation_id": idb}),
        1,
    )
    .await;
    let (s, v) = post(&idb, json!({"approve": true, "assertion": stale})).await;
    assert_eq!((s, code(&v)), (403, "passkey_refused"), "{v}");
    assert!(
        v["error"]["message"].as_str().unwrap().contains("counter"),
        "{v}"
    );
    let next = assertion(
        &ts,
        &key,
        json!({"purpose": "confirm", "confirmation_id": idb}),
        2,
    )
    .await;
    let (s, v) = post(&idb, json!({"approve": true, "assertion": next})).await;
    assert_eq!(s, 200, "{v}");
    assert!(
        !site_is_open(&ts, &b).await,
        "B waits for its own call again"
    );
}

/// While passkeys are required, a browser session's own decisions wait
/// for a confirmation too: an agent holding the token can open a session
/// of its own. Decision 4 refuses the token alone as before.
#[tokio::test]
async fn with_passkeys_required_a_browser_sessions_decisions_ask() {
    let ts = TestServer::spawn().await;
    let key = SoftPasskey::new();
    ts.require_passkey(&key).await;
    let mia = ts.person("Mia").await;
    let aid = page(&ts, "Mine").await;
    ts.register_session("claude", "c-6").await;
    let minted = ts.login("").await.cookie;
    let first = ts
        .as_browser_confirming(
            &minted,
            Method::PATCH,
            &format!("/api/artifacts/{aid}"),
            json!({"site_access": "world"}),
            None,
        )
        .await;
    pending(&ts, &first);
    let rights = format!("/api/people/{}/rights", mia.public_id);
    let first = ts
        .as_browser_confirming(
            &minted,
            Method::PUT,
            &rights,
            json!({"rights": "clax:reader"}),
            None,
        )
        .await;
    let id = pending(&ts, &first);
    assert_eq!(first.1["decision"], "change a person's rights");
    let ok = assertion(
        &ts,
        &key,
        json!({"purpose": "confirm", "confirmation_id": id}),
        1,
    )
    .await;
    let (s, v) = ts
        .as_browser_confirming(
            &ts.owner_cookie(),
            Method::POST,
            &format!("/api/confirmations/{id}"),
            json!({"approve": true, "assertion": ok}),
            None,
        )
        .await;
    assert_eq!(s, 200, "{v}");
    let (s, v) = ts
        .as_browser_confirming(
            &minted,
            Method::PUT,
            &rights,
            json!({"rights": "clax:reader"}),
            Some(&id),
        )
        .await;
    assert_eq!(s, 200, "{v}");
    let revoke = format!("/api/people/{}", mia.public_id);
    pending(
        &ts,
        &ts.as_browser_confirming(&minted, Method::DELETE, &revoke, json!(null), None)
            .await,
    );
    let (s, v) = ts
        .token_call(Method::DELETE, &revoke, json!(null), None)
        .await;
    assert_eq!((s, code(&v)), (403, "browser_required"));
}

/// Approving a machine's connection, which already needs the owner's
/// browser, waits for a confirmation too while passkeys are required: on
/// a LAN-bound daemon, the passkey and the requirement written to its
/// store.
#[tokio::test]
async fn with_passkeys_required_approving_a_machine_asks() {
    let ts = TestServer::spawn_on("0.0.0.0".parse().unwrap(), |_| {}).await;
    let key = clax_core::webauthn::Registered {
        credential_id: "c1".into(),
        public_key: vec![1],
        alg: clax_core::webauthn::ES256,
        sign_count: 0,
    };
    ts.store
        .add_passkey(&clax_core::audit::AuditCtx::DAEMON, &key, &json!({}))
        .unwrap();
    ts.store
        .set_confirm_prefs(
            &clax_core::audit::AuditCtx::DAEMON,
            clax_store::passkeys::ConfirmPrefs {
                require_passkey: true,
                offer_dismissed: false,
            },
        )
        .unwrap();
    let c = clax_testkit::TestClient::new(&ts);
    let r = c
        .grant_request(json!({"access_token": {"access": ["clax:reader"]}}))
        .await;
    let code_ = r["interact"]["user_code"].as_str().unwrap().to_string();
    ts.register_session("claude", "c-g1").await;
    let minted = ts.login("").await.cookie;
    let approve = format!("/api/grants/{}/approve", c.grant_id());
    let first = ts
        .as_browser_confirming(
            &minted,
            Method::POST,
            &approve,
            json!({"user_code": code_, "name": "Sam"}),
            None,
        )
        .await;
    let id = pending(&ts, &first);
    assert_eq!(first.1["decision"], "connect a new machine as Sam");
    assert_eq!(id.len(), 35);
}

/// The owner's passkey settings, as their browser reads them.
async fn passkey_settings(ts: &TestServer) -> Value {
    let (s, v) = ts
        .as_browser(
            &ts.owner_cookie(),
            Method::GET,
            "/api/passkeys",
            Value::Null,
        )
        .await;
    assert_eq!(s, 200, "{v}");
    v
}

/// Registering a passkey while an agent is live is a confirmed decision,
/// from any browser: checked as it is asked, and added, required from then
/// on, as its confirmation is approved, wherever that is answered.
#[tokio::test]
async fn registering_a_passkey_while_an_agent_is_live_is_confirmed() {
    let ts = TestServer::spawn().await;
    ts.register_session("claude", "c-p2").await;
    let key = SoftPasskey::new();
    let (origin, rp) = ts.passkey_rp().await;
    let owner = ts.owner_cookie();
    let c = ts
        .passkey_challenge(&owner, json!({"purpose": "register"}))
        .await;
    let reg = key.registration(&c, &origin, &rp);
    let first = ts
        .as_browser_confirming(&owner, Method::POST, "/api/passkeys", reg.clone(), None)
        .await;
    let id = pending(&ts, &first);
    assert_eq!(
        first.1["decision"],
        "add a passkey that confirms these decisions from now on"
    );
    assert!(
        passkey_settings(&ts).await["passkeys"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    ts.confirm(&id, true).await;
    let v = passkey_settings(&ts).await;
    assert_eq!(
        v["passkeys"][0]["credential_id"],
        key.credential_id(),
        "{v}"
    );
    assert_eq!(v["required"], true, "{v}");
    // Sending it again finds its challenge spent.
    let (s, v) = ts
        .as_browser_confirming(
            &owner,
            Method::POST,
            "/api/passkeys",
            reg.clone(),
            Some(&id),
        )
        .await;
    assert_eq!((s, code(&v)), (403, "passkey_refused"), "{v}");
    // An agent holding the token reads the confirmation and the credential
    // ID it names, and posts its own key under that ID with the approved
    // confirmation: the registration it approved is another.
    let agent = SoftPasskey::claiming(&key.id);
    let minted = ts.login("").await.cookie;
    let c2 = ts
        .passkey_challenge(&minted, json!({"purpose": "register"}))
        .await;
    let forged = agent.registration(&c2, &origin, &rp);
    assert_eq!(forged["credential_id"], reg["credential_id"]);
    let (s, v) = ts
        .as_browser_confirming(&minted, Method::POST, "/api/passkeys", forged, Some(&id))
        .await;
    assert_eq!((s, code(&v)), (403, "confirmation_mismatch"), "{v}");
    assert_eq!(
        passkey_settings(&ts).await["passkeys"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    // A registration over another ceremony's challenge does not check, so
    // asks for no confirmation.
    let other = SoftPasskey::new();
    let c = ts
        .passkey_challenge(&owner, json!({"purpose": "disable"}))
        .await;
    let (s, v) = ts
        .as_browser_confirming(
            &owner,
            Method::POST,
            "/api/passkeys",
            other.registration(&c, &origin, &rp),
            None,
        )
        .await;
    assert_eq!((s, code(&v)), (403, "passkey_refused"), "{v}");
}

/// A declined registration adds nothing.
#[tokio::test]
async fn a_declined_passkey_registration_adds_nothing() {
    let ts = TestServer::spawn().await;
    ts.register_session("claude", "c-p4").await;
    let key = SoftPasskey::new();
    let (origin, rp) = ts.passkey_rp().await;
    let owner = ts.owner_cookie();
    let c = ts
        .passkey_challenge(&owner, json!({"purpose": "register"}))
        .await;
    let id = pending(
        &ts,
        &ts.as_browser_confirming(
            &owner,
            Method::POST,
            "/api/passkeys",
            key.registration(&c, &origin, &rp),
            None,
        )
        .await,
    );
    ts.confirm(&id, false).await;
    let v = passkey_settings(&ts).await;
    assert!(v["passkeys"].as_array().unwrap().is_empty(), "{v}");
    assert_eq!(v["required"], false, "{v}");
}

/// A registration whose authenticator data attests another key than the
/// one sent is refused, and every passkey says how it was added.
#[tokio::test]
async fn a_registration_must_send_the_key_its_authenticator_attests() {
    let ts = TestServer::spawn().await;
    let (a, b) = (SoftPasskey::new(), SoftPasskey::new());
    let (origin, rp) = ts.passkey_rp().await;
    let owner = ts.owner_cookie();
    let c = ts
        .passkey_challenge(&owner, json!({"purpose": "register"}))
        .await;
    let mut reg = a.registration(&c, &origin, &rp);
    reg["public_key"] = b.registration(&c, &origin, &rp)["public_key"].clone();
    let (s, v) = ts
        .as_browser_confirming(&owner, Method::POST, "/api/passkeys", reg, None)
        .await;
    assert_eq!((s, code(&v)), (403, "passkey_refused"), "{v}");
    assert!(
        v["error"]["message"]
            .as_str()
            .unwrap()
            .contains("another public key"),
        "{v}"
    );
    ts.register_session("claude", "c-p3").await;
    let c = ts
        .passkey_challenge(&owner, json!({"purpose": "register"}))
        .await;
    let reg = a.registration(&c, &origin, &rp);
    let id = pending(
        &ts,
        &ts.as_browser_confirming(&owner, Method::POST, "/api/passkeys", reg, None)
            .await,
    );
    ts.confirm(&id, true).await;
    let v = passkey_settings(&ts).await;
    let by = &v["passkeys"][0]["added_by"];
    assert_eq!(by["via"], "a browser session", "{v}");
    assert!(
        by["agents_live"][0].as_str().unwrap().contains("claude"),
        "{v}"
    );
}

/// Turning the requirement off, and removing a passkey, take an assertion.
#[tokio::test]
async fn turning_passkeys_off_takes_an_assertion() {
    let ts = TestServer::spawn().await;
    let key = SoftPasskey::new();
    ts.require_passkey(&key).await;
    let owner = ts.owner_cookie();
    let (s, v) = ts
        .as_browser_confirming(
            &owner,
            Method::PUT,
            "/api/passkeys/settings",
            json!({"required": false}),
            None,
        )
        .await;
    assert_eq!((s, code(&v)), (403, "passkey_required"), "{v}");
    let remove = format!("/api/passkeys/{}/remove", key.credential_id());
    let (s, v) = ts
        .as_browser_confirming(&owner, Method::POST, &remove, json!({}), None)
        .await;
    assert_eq!((s, code(&v)), (403, "passkey_required"), "{v}");
    let off = assertion(&ts, &key, json!({"purpose": "disable"}), 1).await;
    let (s, v) = ts
        .as_browser_confirming(
            &owner,
            Method::PUT,
            "/api/passkeys/settings",
            json!({"required": false, "assertion": off}),
            None,
        )
        .await;
    assert_eq!((s, v["required"].as_bool()), (200, Some(false)), "{v}");
    // Off, a passkey goes without one.
    let (s, v) = ts
        .as_browser_confirming(&owner, Method::POST, &remove, json!({}), None)
        .await;
    assert_eq!(
        (s, v["passkeys"].as_array().map(Vec::len)),
        (200, Some(0)),
        "{v}"
    );
}

#[tokio::test]
async fn connecting_a_remote_and_widening_its_public_copy_ask_first() {
    let ts = TestServer::spawn().await;
    ts.register_session("claude", "c-7").await;
    // Asked before any request leaves for the remote.
    let first = ts
        .token_call(
            Method::POST,
            "/api/remotes",
            json!({"url": "https://clax.example"}),
            None,
        )
        .await;
    let id = pending(&ts, &first);
    assert_eq!(
        first.1["decision"],
        "connect this Clax to https://clax.example"
    );
    let link = "/api/remotes/r1/artifacts/7q3k9mzx2b4t/sharing/link";
    let first = ts
        .token_call(Method::PUT, link, json!({"access": "commenter"}), None)
        .await;
    assert_ne!(pending(&ts, &first), id);
    // Narrowing asks no one (and fails here for the remote it names).
    let (s, v) = ts
        .token_call(Method::PUT, link, json!({"access": null}), None)
        .await;
    assert_eq!((s, code(&v)), (404, "no_remote"), "{v}");
    // Sharing the public copy with a person, and turning its comments on,
    // widen it too.
    let share = "/api/remotes/r1/artifacts/7q3k9mzx2b4t/sharing/shares";
    let first = ts
        .token_call(
            Method::PUT,
            share,
            json!({"github_login": "octocat", "access": "viewer"}),
            None,
        )
        .await;
    pending(&ts, &first);
    assert!(
        first.1["decision"]
            .as_str()
            .unwrap()
            .starts_with("share the public copy 7q3k9mzx2b4t"),
        "{}",
        first.1
    );
    let comments = "/api/remotes/r1/artifacts/7q3k9mzx2b4t/sharing/comments";
    let first = ts
        .token_call(Method::PUT, comments, json!({"on": true}), None)
        .await;
    pending(&ts, &first);
    let (s, v) = ts
        .token_call(Method::PUT, comments, json!({"on": false}), None)
        .await;
    assert_eq!((s, code(&v)), (404, "no_remote"), "{v}");
}

/// `method path` as an agent of the owner's: with the token and `headers`,
/// naming confirmation `confirm`.
async fn by_agent(
    ts: &TestServer,
    headers: &[(&str, &str)],
    method: &Method,
    path: &str,
    body: &Value,
    confirm: Option<&str>,
) -> (u16, Value) {
    let mut req = ts.authed(
        ts.client
            .request(method.clone(), format!("{}{path}", ts.base)),
    );
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    if let Some(id) = confirm {
        req = req.header(clax_core::confirm::CONFIRMATION_HEADER, id);
    }
    if !body.is_null() {
        req = req.json(body);
    }
    let res = req.send().await.unwrap();
    let status = res.status().as_u16();
    (status, res.json().await.unwrap_or_default())
}

/// A page declaring `sample` and two network hosts, all approved, none of
/// it granted.
async fn declaring_page(ts: &TestServer) -> String {
    let body = json!({"contract": "clax@1.0", "title": "Weather",
        "capabilities": {"sample": {}, "net": {"hosts": ["b.example.com", "a.example.com"]}},
        "files": {"index.html": {"content": "<p>x</p>"}}});
    let (s, v) = ts
        .token_call(Method::POST, "/api/artifacts", body, None)
        .await;
    assert_eq!(s, 201, "{v}");
    let aid = v["artifact"]["id"].as_str().unwrap().to_string();
    ts.approve(&aid).await;
    for kind in ["net-grants", "sample-grant"] {
        let path = format!("/api/artifacts/{aid}/{kind}");
        ts.token_call(Method::DELETE, &path, json!(null), None)
            .await;
    }
    aid
}

/// Every delete and grant an agent may ask for, each made as an agent: held,
/// answerable by no agent, done once the owner approves, and only once.
#[tokio::test]
async fn an_agents_deletes_and_grants_wait_for_the_owner() {
    let ts = TestServer::spawn().await;
    let sid = ts.register_session("claude", "held-1").await["id"]
        .as_str()
        .unwrap()
        .to_string();
    let me = [("x-clax-session", sid.as_str())];
    let app = declaring_page(&ts).await;
    let source = page(&ts, "Source").await;
    let doomed = page(&ts, "Doomed").await;
    let tid = ts.thread_as_owner(&app, "Please\n  drop this").await["id"]
        .as_str()
        .unwrap()
        .to_string();
    ts.send_thread(&app, &tid).await;
    let (s, v) = ts
        .token_call(Method::POST, "/api/tags", json!({"name": "old"}), None)
        .await;
    assert!(s < 300, "{v}");
    let tag = v["tag"]["id"].as_str().unwrap().to_string();

    let app_path = format!("/api/artifacts/{app}");
    let cases = [
        (
            Method::DELETE,
            format!("/api/artifacts/{doomed}"),
            json!(null),
            format!("delete {doomed} and all its versions"),
        ),
        (
            Method::DELETE,
            format!("{app_path}/threads/{tid}?as=agent"),
            json!(null),
            format!("delete the comment thread {tid} on {app}"),
        ),
        (
            Method::DELETE,
            format!("/api/tags/{tag}"),
            json!(null),
            "delete the tag “old” from every page".to_string(),
        ),
        (
            Method::PUT,
            format!("{app_path}/net-grants"),
            json!({"hosts": ["b.example.com", "a.example.com", "unseen.example.com"]}),
            format!("let {app} exchange data with a.example.com, b.example.com"),
        ),
        (
            Method::PUT,
            format!("{app_path}/sample-grant"),
            json!(null),
            format!("let {app} ask a model, at your cost"),
        ),
        (
            Method::PUT,
            format!("{app_path}/db-grants/{source}"),
            json!(null),
            format!("let {app} read the documents of {source}"),
        ),
    ];
    let state = async || {
        let mut out = Vec::new();
        for path in [
            "/api/artifacts".to_string(),
            "/api/tags".to_string(),
            format!("{app_path}/threads"),
            format!("{app_path}/net-grants"),
            format!("{app_path}/sample-grant"),
            format!("{app_path}/db-grants"),
        ] {
            out.push(
                ts.token_call(Method::GET, &path, json!(null), None)
                    .await
                    .1
                    .to_string(),
            );
        }
        out
    };
    for (method, path, body, words) in &cases {
        let before = state().await;
        let first = by_agent(&ts, &me, method, path, body, None).await;
        let id = pending(&ts, &first);
        let said = first.1["decision"].as_str().unwrap();
        assert!(said.starts_with(words), "{said}");
        assert!(said.ends_with(" asked"), "{said}");
        // Still open, the agent's retry changes nothing.
        assert_eq!(
            pending(
                &ts,
                &by_agent(&ts, &me, method, path, body, Some(&id)).await
            ),
            id
        );
        // The asker cannot answer it, nor can the token it holds.
        let answer = format!("/api/confirmations/{id}");
        let yes = json!({"approve": true});
        for headers in [&me[..], &[("x-clax-channel", "agent")], &[]] {
            let (s, v) = by_agent(&ts, headers, &Method::POST, &answer, &yes, None).await;
            assert_eq!(s, 403, "{path}: {v}");
        }
        assert_eq!(state().await, before, "{path}: nothing changed");

        ts.confirm(&id, true).await;
        let (s, v) = by_agent(&ts, &me, method, path, body, Some(&id)).await;
        assert!(s == 200 || s == 204, "{path}: {s} {v}");
        assert_ne!(state().await, before, "{path}: done");
        let (s, v) = by_agent(&ts, &me, method, path, body, Some(&id)).await;
        // Spent; or what it deleted is no longer there to ask about.
        assert!(
            (s, code(&v)) == (409, "confirmation_used") || s == 404,
            "{path}: {s} {v}"
        );
    }
}

/// An agent named by its channel alone waits too, though no session is
/// live; the owner's browser and the token by hand do not.
#[tokio::test]
async fn an_agents_delete_waits_with_no_session_live() {
    let ts = TestServer::spawn().await;
    let (a, b) = (page(&ts, "One").await, page(&ts, "Two").await);
    let c = page(&ts, "Three").await;
    let path = |aid: &str| format!("/api/artifacts/{aid}");
    let marked = [("x-clax-channel", "agent")];
    let held = by_agent(&ts, &marked, &Method::DELETE, &path(&a), &json!(null), None).await;
    pending(&ts, &held);
    let (s, v) = ts
        .token_call(Method::DELETE, &path(&b), json!(null), None)
        .await;
    assert_eq!(s, 204, "{v}");
    // With an agent live, the token by hand waits as for any decision of
    // these, and the owner's browser still does not.
    ts.register_session("claude", "held-2").await;
    let held = ts
        .token_call(Method::DELETE, &path(&a), json!(null), None)
        .await;
    pending(&ts, &held);
    // As the shell deletes: the browser session beside the token.
    let cookie = ts.owner_cookie();
    let res = reqwest::Client::new()
        .delete(format!("{}{}", ts.base, path(&c)))
        .header("cookie", &cookie)
        .header(clax_http::local_trust::PROOF_HEADER, ts.proof_for(&cookie))
        .bearer_auth(&ts.token)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 204);
    assert_eq!(ts.get_authed(&path(&a)).await.status(), 200);
}

/// A confirmation lets only the agent that asked make only that call, and a
/// declined one nothing.
#[tokio::test]
async fn an_agents_confirmation_is_its_own() {
    let ts = TestServer::spawn().await;
    let mut sids = Vec::new();
    for hsid in ["held-3", "held-4"] {
        let s = ts.register_session("claude", hsid).await;
        sids.push(s["id"].as_str().unwrap().to_string());
    }
    let (me, other) = (
        [("x-clax-session", sids[0].as_str())],
        [("x-clax-session", sids[1].as_str())],
    );
    let app = declaring_page(&ts).await;
    let path = format!("/api/artifacts/{app}/net-grants");
    let one = json!({"hosts": ["a.example.com"]});
    let two = json!({"hosts": ["a.example.com", "b.example.com"]});
    let id = pending(
        &ts,
        &by_agent(&ts, &me, &Method::PUT, &path, &one, None).await,
    );
    ts.confirm(&id, true).await;
    for (who, body) in [(&other, &one), (&me, &two)] {
        let (s, v) = by_agent(&ts, who, &Method::PUT, &path, body, Some(&id)).await;
        assert_eq!((s, code(&v)), (403, "confirmation_mismatch"), "{v}");
    }
    let (s, v) = ts
        .token_call(Method::PUT, &path, one.clone(), Some(&id))
        .await;
    assert_eq!((s, code(&v)), (403, "confirmation_mismatch"), "{v}");

    let id = pending(
        &ts,
        &by_agent(&ts, &me, &Method::PUT, &path, &two, None).await,
    );
    ts.confirm(&id, false).await;
    let (s, v) = by_agent(&ts, &me, &Method::PUT, &path, &two, Some(&id)).await;
    assert_eq!((s, code(&v)), (403, "declined"), "{v}");
    let (_, v) = ts.token_call(Method::GET, &path, json!(null), None).await;
    assert_eq!(v["grants"], json!([]), "{v}");
}

/// What an agent may not or cannot do is refused as before, and asks the
/// owner nothing.
#[tokio::test]
async fn an_agents_refused_delete_asks_nothing() {
    let ts = TestServer::spawn().await;
    let sid = ts.register_session("claude", "held-5").await["id"]
        .as_str()
        .unwrap()
        .to_string();
    let me = [("x-clax-session", sid.as_str())];
    let aid = page(&ts, "Plain").await;
    // Never sent, so no agent's to delete.
    let tid = ts.thread(&aid, 1, "Mine alone").await["id"]
        .as_str()
        .unwrap()
        .to_string();
    let del = async |path: String| {
        by_agent(&ts, &me, &Method::DELETE, &path, &json!(null), None).await
    };
    let (s, v) = del(format!("/api/artifacts/{aid}/threads/{tid}?as=agent")).await;
    assert_eq!(s, 200, "{v}");
    assert!(v["guidance"].is_string(), "{v}");
    let gone = "00000000000000000000000000";
    assert_eq!(del(format!("/api/tags/{gone}")).await.0, 404);
    let (s, v) = by_agent(
        &ts,
        &me,
        &Method::PUT,
        &format!("/api/artifacts/{aid}/net-grants"),
        &json!({"hosts": ["a.example.com"]}),
        None,
    )
    .await;
    assert_eq!((s, code(&v)), (400, "not_declared"), "{v}");
    let (_, v) = ts
        .as_browser_confirming(
            &ts.owner_cookie(),
            Method::GET,
            "/api/confirmations",
            json!(null),
            None,
        )
        .await;
    assert_eq!(v["confirmations"], json!([]), "{v}");
}

#[tokio::test]
async fn a_token_push_waits_for_the_browser_while_an_agent_is_live() {
    let public = Public::new().await;
    let local = TestServer::spawn().await;
    remotes::connect(&local, &public).await;
    let aid = page(&local, "To push").await;
    local.register_session("claude", "c-8").await;
    let path = format!("/api/artifacts/{aid}/push");
    let first = local.token_call(Method::POST, &path, json!({}), None).await;
    let id = pending(&local, &first);
    assert!(
        first.1["decision"]
            .as_str()
            .unwrap()
            .starts_with("push “To push” to http://localhost:"),
        "{}",
        first.1
    );
    local.confirm(&id, true).await;
    // The approved push, resent asking for standing push power, is another decision.
    let (s, v) = local
        .token_call(Method::POST, &path, json!({"auto": true}), Some(&id))
        .await;
    assert_eq!((s, code(&v)), (403, "confirmation_mismatch"), "{v}");
    let (s, v) = local
        .token_call(Method::POST, &path, json!({}), Some(&id))
        .await;
    assert_eq!((s, v["status"].as_str()), (200, Some("pushed")), "{v}");
}
