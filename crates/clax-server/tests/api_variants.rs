//! The packs' variants as documents (Pack API reference 6.4, 11.1): every
//! write to `clax:agents` is checked, whoever writes it and however.

use clax_core::ArtifactId;
use clax_core::db::{Caller, Level};
use clax_store::app_data::{AppDataOp, WireCaller, WriteCtx};
use clax_store::docs::{BatchOp, BatchWrite};
use clax_testkit::TestServer;
use clax_testkit::packs::board_files;
use reqwest::Method;
use serde_json::{Value, json};

async fn send(r: reqwest::RequestBuilder) -> (u16, Value) {
    let res = r.send().await.unwrap();
    let status = res.status().as_u16();
    (status, res.json().await.unwrap_or(Value::Null))
}

fn authed(ts: &TestServer, m: Method, path: &str) -> reqwest::RequestBuilder {
    ts.authed(ts.client.request(m, format!("{}{path}", ts.base)))
}

/// The status, the error's code and the start of its message.
fn refused(s: u16, v: &Value) -> (u16, &str, &str) {
    (
        s,
        v["error"]["code"].as_str().unwrap_or_default(),
        v["error"]["message"].as_str().unwrap_or_default(),
    )
}

/// The board clax: created with its page; its ID.
async fn board(ts: &TestServer) -> String {
    let mut files = board_files(&[]);
    files["index.html"] = json!({"content": "<p>board"});
    let (s, v) = send(
        authed(ts, Method::POST, "/api/artifacts").json(&json!({"title": "Board", "files": files})),
    )
    .await;
    assert_eq!(s, 201, "{v}");
    v["artifact"]["id"].as_str().unwrap().to_string()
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

/// Every route that writes a document, on `clax:agents`: an invalid body
/// is 400 `invalid_argument` whose message starts with the refusal's code,
/// and stores nothing; a collection below is `invalid_path`; a variant is
/// stored. The MCP `db_*` tools and the shell write through these routes.
#[tokio::test]
async fn every_document_route_checks_a_write_to_clax_agents() {
    let ts = TestServer::spawn().await;
    let aid = board(&ts).await;
    let doc = |id: &str| format!("/api/artifacts/{aid}/docs/clax:agents/{id}");

    let (s, v) = send(
        authed(&ts, Method::PUT, &doc("x"))
            .json(&json!({"data": {"base": "board/groomer", "kind": "task"}})),
    )
    .await;
    let (s, code, message) = refused(s, &v);
    assert_eq!((s, code), (400, "invalid_argument"), "{v}");
    assert!(message.starts_with("unknown_field: /kind: "), "{v}");
    let (s, _) = send(authed(&ts, Method::GET, &doc("x"))).await;
    assert_eq!(s, 404, "nothing stored");

    let (s, v) =
        send(authed(&ts, Method::PUT, &doc("Triage")).json(&json!({"data": triage()}))).await;
    assert!(refused(s, &v).2.starts_with("invalid_name: "), "{v}");
    let (s, v) = send(
        authed(
            &ts,
            Method::PUT,
            &format!("/api/artifacts/{aid}/docs/clax:agents/x/notes/n"),
        )
        .json(&json!({"data": {"t": 1}})),
    )
    .await;
    let (s, code, message) = refused(s, &v);
    assert_eq!((s, code), (400, "invalid_argument"), "{v}");
    assert!(message.starts_with("invalid_path: "), "{v}");
    let (s, v) = send(authed(
        &ts,
        Method::DELETE,
        &format!("/api/artifacts/{aid}/docs/clax:agents/x/notes/n"),
    ))
    .await;
    assert_eq!(
        s, 200,
        "a delete is never refused, below the collection too: {v}"
    );

    // Stored, then each other path refused on what it would leave.
    let (s, v) =
        send(authed(&ts, Method::PUT, &doc("triage-mine")).json(&json!({"data": triage()}))).await;
    assert_eq!(s, 200, "{v}");
    let (s, v) = send(
        authed(&ts, Method::PATCH, &doc("triage-mine"))
            .json(&json!({"data": {"limits": {"max_tokens": 5}}, "if_version": 1})),
    )
    .await;
    assert!(
        refused(s, &v)
            .2
            .starts_with("unknown_field: /limits/max_tokens: "),
        "an update is checked merged: {v}"
    );
    let (s, v) = send(
        authed(
            &ts,
            Method::POST,
            &format!("/api/artifacts/{aid}/docs:str_replace"),
        )
        .json(&json!({"path": "clax:agents/triage-mine", "field": "words",
                       "old_str": "Backlog", "new_str": "Back\u{202e}log", "if_version": 1})),
    )
    .await;
    assert!(
        refused(s, &v).2.starts_with("hidden_character: /words: "),
        "a str_replace is checked replaced: {v}"
    );
    let (s, v) = send(
        authed(
            &ts,
            Method::POST,
            &format!("/api/artifacts/{aid}/docs:acquire"),
        )
        .json(&json!({"path": "clax:agents/triage-mine", "holder": "h", "data": {"base": 7}})),
    )
    .await;
    assert!(
        refused(s, &v).2.starts_with("invalid_field: /base: "),
        "an acquire is checked merged: {v}"
    );
    let (s, v) = send(
        authed(&ts, Method::POST, &format!("/api/artifacts/{aid}/docs:batch")).json(&json!({
            "writes": [
                {"op": "set", "path": "cards/c1", "data": {"title": "One"}},
                {"op": "set", "path": "clax:agents/other", "data": {"base": "board/groomer", "allow": ["*", "*"]}},
            ]
        })),
    )
    .await;
    let (s, code, message) = refused(s, &v);
    assert_eq!(
        (s, code, v["error"]["op"].as_u64()),
        (400, "invalid_argument", Some(1)),
        "{v}"
    );
    assert!(
        message.starts_with("batch write 1 (clax:agents/other): duplicate_entry: /allow/1: "),
        "{v}"
    );
    let (s, _) = send(authed(
        &ts,
        Method::GET,
        &format!("/api/artifacts/{aid}/docs/cards/c1"),
    ))
    .await;
    assert_eq!(s, 404, "a batch is refused whole");

    let (s, v) = send(authed(&ts, Method::GET, &doc("triage-mine"))).await;
    assert_eq!((s, &v["doc"]["data"]), (200, &triage()), "{v}");
    let (s, v) = send(authed(
        &ts,
        Method::DELETE,
        &format!("{}?if_version=1", doc("triage-mine")),
    ))
    .await;
    assert_eq!(
        s, 200,
        "a variant's delete is never refused for its content: {v}"
    );
}

/// What ClaxBot's `clax.db.*` and a job's publish step send (an
/// `AppDataOp` through the daemon's host of artifact stores) is checked
/// too, and a run's script is told `invalid`, which `db.set` declares.
#[tokio::test]
async fn a_write_through_the_host_is_checked_and_a_run_is_told_invalid() {
    let ts = TestServer::spawn().await;
    let aid = board(&ts).await;
    let id = ArtifactId::parse(&aid).unwrap();
    let caps = ts.store.doc_capabilities(&id).unwrap();
    let owner = Caller::new(Level::Owner, None);
    let op = AppDataOp::Batch {
        ctx: WriteCtx::of(&clax_core::audit::AuditCtx::DAEMON),
        caps,
        writes: vec![BatchWrite {
            path: "clax:agents/x".into(),
            op: BatchOp::Set(json!({"base": "nope"})),
            if_version: None,
        }],
        lww: true,
        caller: WireCaller::from(&owner),
        view: None,
    };
    let e = ts
        .state
        .app_data
        .call(&id, op)
        .await
        .and_then(|r| r.into_batch())
        .unwrap_err();
    let h = clax_bot::host::host_error(&e);
    assert_eq!(h.code, "invalid", "{e:?}");
    assert!(
        h.message
            .starts_with("batch write 0 (clax:agents/x): invalid_field: /base: "),
        "{}",
        h.message
    );
}
