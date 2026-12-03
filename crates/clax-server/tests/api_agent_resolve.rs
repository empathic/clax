//! Resolving an agent or a variant (`clax_server::agent_runs`, Pack API
//! reference 5.5, 6.5, 6.6 and 11.2): only against a pack in force, from
//! the files its approval kept.

use clax_core::ArtifactId;
use clax_core::db::{Caller, Level};
use clax_pack::approved::StartCode;
use clax_server::agent_runs::{StartRefusal, resolve_agent};
use clax_testkit::TestServer;
use clax_testkit::packs::{BOARD_HASH, board_files};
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

async fn approve(ts: &TestServer, aid: &str) {
    let (s, v) = send(
        authed(
            ts,
            Method::PUT,
            &format!("/api/artifacts/{aid}/pack-approvals/board"),
        )
        .json(&json!({"version": 1, "hash": BOARD_HASH})),
    )
    .await;
    assert_eq!(s, 200, "{v}");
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

fn code_of(r: StartRefusal) -> StartCode {
    match r {
        StartRefusal::Refused(r) => r.code,
        other => panic!("{other:?}"),
    }
}

/// An agent or a variant resolves only against a pack in force, from the
/// files its approval kept.
#[tokio::test]
async fn an_agent_and_a_variant_resolve_against_the_hash_in_force() {
    let ts = TestServer::spawn().await;
    let aid = board(&ts).await;
    let id = ArtifactId::parse(&aid).unwrap();
    let owner = Caller::new(Level::Owner, None);
    let resolve = |name: &'static str| {
        let (state, id, owner) = (&ts.state, id.clone(), owner.clone());
        async move { resolve_agent(state, &id, name, None, &owner).await }
    };
    // Waiting for approval: no agent of it resolves.
    assert_eq!(
        code_of(resolve("board/groomer").await.unwrap_err()),
        StartCode::UnknownAgent
    );
    approve(&ts, &aid).await;
    let g = resolve("board/groomer").await.unwrap();
    assert_eq!(
        (g.kind.as_str(), g.pack.hash.as_str()),
        ("board.task", BOARD_HASH)
    );
    assert_eq!(g.ops, ["board.cards", "board.move", "board.columns.list"]);
    assert_eq!(g.tier, clax_core::config::ModelTier::Quick);
    assert!(g.words.starts_with("You groom the board."), "{}", g.words);
    assert_eq!(g.words().holds, None, "the groomer holds all it declares");
    for name in [
        "board/nobody",
        "notes/groomer",
        "groomer",
        "clax:agents/triage-mine",
    ] {
        let r = resolve_agent(&ts.state, &id, name, None, &owner)
            .await
            .unwrap_err();
        assert_eq!(code_of(r), StartCode::UnknownAgent, "{name}");
    }

    // The reference's variant, written as any document is.
    let (s, v) = send(
        authed(
            &ts,
            Method::PUT,
            &format!("/api/artifacts/{aid}/docs/clax:agents/triage-mine"),
        )
        .json(&json!({"data": triage()})),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    let t = resolve("clax:agents/triage-mine").await.unwrap();
    assert_eq!(t.ops, ["board.cards", "board.move"]);
    assert_eq!(t.limits.max_steps, Some(4));
    let pinned = t.variant.as_ref().unwrap();
    assert_eq!(pinned.version, v["doc"]["version"].as_u64().unwrap());
    assert_eq!(
        serde_json::from_str::<Value>(&pinned.json).unwrap(),
        triage()
    );
    assert_eq!(
        pinned.sha256,
        clax_core::audit::sha256_hex(pinned.json.as_bytes())
    );
    assert_eq!(pinned.authors, ["*owner"], "who wrote the version resolved");

    // Pinned to the version its starter chose: that version resolves, and
    // once someone writes it again, the start is refused naming the new one.
    let chosen = pinned.version;
    let at = resolve_agent(
        &ts.state,
        &id,
        "clax:agents/triage-mine",
        Some(chosen),
        &owner,
    )
    .await
    .unwrap();
    assert_eq!(at.variant.as_ref().unwrap().sha256, pinned.sha256);
    let (s, w) = send(
        authed(
            &ts,
            Method::PATCH,
            &format!("/api/artifacts/{aid}/docs/clax:agents/triage-mine"),
        )
        .json(&json!({"data": {"words": "Move everything."}, "if_version": chosen})),
    )
    .await;
    assert_eq!(s, 200, "{w}");
    let now = w["doc"]["version"].as_u64().unwrap();
    match resolve_agent(
        &ts.state,
        &id,
        "clax:agents/triage-mine",
        Some(chosen),
        &owner,
    )
    .await
    {
        Err(StartRefusal::Stale { path, current }) => {
            assert_eq!((path.as_str(), current), ("clax:agents/triage-mine", now));
        }
        other => panic!("{other:?}"),
    }
    match resolve_agent(&ts.state, &id, "clax:agents/gone", Some(1), &owner).await {
        Err(StartRefusal::Refused(r)) => assert_eq!(r.code, StartCode::UnknownAgent),
        other => panic!("{other:?}"),
    }

    let words = t.words();
    assert_eq!(
        words.words, g.words,
        "the base's words, whatever the variant"
    );
    assert_eq!(
        words.holds,
        Some(vec!["board.cards".to_string(), "board.move".to_string()])
    );

    // A variant above its base is refused at start.
    let (s, v) = send(
        authed(
            &ts,
            Method::PUT,
            &format!("/api/artifacts/{aid}/docs/clax:agents/big"),
        )
        .json(&json!({"data": {"base": "board/groomer", "model": "complex"}})),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(
        code_of(resolve("clax:agents/big").await.unwrap_err()),
        StartCode::AgentWidens
    );

    // Withdrawn: nothing of it resolves.
    let (s, v) = send(authed(
        &ts,
        Method::DELETE,
        &format!("/api/artifacts/{aid}/pack-approvals/board"),
    ))
    .await;
    assert_eq!(s, 200, "{v}");
    for name in ["board/groomer", "clax:agents/triage-mine"] {
        let r = resolve_agent(&ts.state, &id, name, None, &owner)
            .await
            .unwrap_err();
        assert_eq!(code_of(r), StartCode::UnknownAgent, "{name}");
    }
}
