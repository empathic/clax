//! A clax's packs (`clax_server::routes::pack_approvals`): each pack the
//! current version carries is in force with it, asking nobody; the read
//! of them, the routes kept for their clients (an approval pinned by
//! version and hash, a withdrawal that changes no state), and who may
//! call them.

use clax_core::ArtifactId;
use clax_testkit::TestServer;
use clax_testkit::packs::{BOARD_HASH, board_files};
use reqwest::Method;
use reqwest::header::{COOKIE, ORIGIN};
use serde_json::{Value, json};

async fn send(r: reqwest::RequestBuilder) -> (u16, Value) {
    let res = r.send().await.unwrap();
    let status = res.status().as_u16();
    (status, res.json().await.unwrap_or(Value::Null))
}

fn authed(ts: &TestServer, m: Method, path: &str) -> reqwest::RequestBuilder {
    ts.authed(ts.client.request(m, format!("{}{path}", ts.base)))
}

fn code(v: &Value) -> &str {
    v["error"]["code"].as_str().unwrap_or_default()
}

/// The board clax, its page `page`, `edits` made: created, or published
/// over `if_version`. Its ID.
async fn board(
    ts: &TestServer,
    aid: Option<&str>,
    if_version: u32,
    page: &str,
    edits: &[(&str, Option<&str>)],
) -> String {
    let mut files = board_files(edits);
    files["index.html"] = json!({ "content": page });
    let (path, body) = match aid {
        None => (
            "/api/artifacts".to_string(),
            json!({"title": "Board", "files": files}),
        ),
        Some(a) => (
            format!("/api/artifacts/{a}/versions"),
            json!({"if_version": if_version, "files": files}),
        ),
    };
    let (s, v) = send(authed(ts, Method::POST, &path).json(&body)).await;
    assert!(s == 201 || s == 200, "{s}: {v}");
    assert_eq!(
        v["pending_packs"],
        json!([]),
        "nothing waits for a pack: {v}"
    );
    aid.map_or_else(
        || v["artifact"]["id"].as_str().unwrap().to_string(),
        str::to_string,
    )
}

async fn packs(ts: &TestServer, aid: &str) -> Value {
    let (s, v) = send(authed(
        ts,
        Method::GET,
        &format!("/api/artifacts/{aid}/pack-approvals"),
    ))
    .await;
    assert_eq!(s, 200, "{v}");
    v
}

async fn approve(ts: &TestServer, aid: &str, body: Value) -> (u16, Value) {
    send(
        authed(
            ts,
            Method::PUT,
            &format!("/api/artifacts/{aid}/pack-approvals/board"),
        )
        .json(&body),
    )
    .await
}

#[tokio::test]
async fn a_pack_is_in_force_at_publish_and_a_changed_one_with_its_version() {
    let ts = TestServer::spawn().await;
    let aid = board(&ts, None, 0, "<p>1", &[]).await;
    let id = ArtifactId::parse(&aid).unwrap();
    let v = packs(&ts, &aid).await;
    assert_eq!(v["version"], 1);
    // What this Clax allows a run of any agent, which the dialog holds
    // each agent's tier and limits to.
    let settings = clax_bot::RunSettings::from_store(&ts.store).unwrap();
    assert_eq!(
        v["environment"],
        json!({
            "tiers": ["quick", "default", "complex"],
            "max_steps": settings.max_steps,
            "max_run_credits": settings.max_run_credits,
            "max_run_minutes": settings.max_run_minutes,
        }),
        "{v}"
    );
    // In force with its version: nobody was asked.
    let p = &v["packs"][0];
    assert_eq!(
        (p["name"].as_str(), p["hash"].as_str(), p["state"].as_str()),
        (Some("board"), Some(BOARD_HASH), Some("in_force")),
        "{v}"
    );
    assert_eq!(p["in_force"], BOARD_HASH);
    assert_eq!(p["needs"]["db"]["write"], json!(["cards", "columns"]));
    assert_eq!(
        p["thread_default"],
        json!(["board.cards", "board.columns.list"])
    );
    assert!(
        p["texts"]["lib.js"].as_str().unwrap().contains("export"),
        "{p}"
    );
    assert!(
        p["texts"].get("cases/move-to-doing.json").is_none(),
        "cases are not kept"
    );
    assert_eq!(p["changes"]["since"], Value::Null);
    assert!(
        p["operations"]
            .as_array()
            .unwrap()
            .iter()
            .any(|o| o["name"] == "board.selection" && o["answered_by"] == "page")
    );
    // What a new run binds: the library's reads that do not wait, as the
    // check read them, and the files kept by hash.
    let bound = ts.store.packs_in_force(&id).unwrap();
    assert_eq!(
        (bound[0].hash.as_str(), bound[0].thread_ops.clone()),
        (
            BOARD_HASH,
            vec!["board.cards".to_string(), "board.columns.list".to_string()]
        )
    );
    assert!(ts.store.pack_text(BOARD_HASH).unwrap().is_some());

    // Refused: fields missing, a stale version, another hash, an
    // operation the library does not answer.
    let (s, b) = approve(&ts, &aid, json!({"version": 1})).await;
    assert_eq!((s, code(&b)), (400, "invalid_args"), "{b}");
    let (s, b) = approve(&ts, &aid, json!({"version": 0, "hash": BOARD_HASH})).await;
    assert_eq!(
        (s, code(&b), b["error"]["current"].as_u64()),
        (409, "stale_version", Some(1)),
        "{b}"
    );
    let other = format!("sha256:{}", "0".repeat(64));
    let (s, b) = approve(&ts, &aid, json!({"version": 1, "hash": other})).await;
    assert_eq!((s, code(&b)), (409, "stale_version"), "{b}");
    let (s, b) = approve(
        &ts,
        &aid,
        json!({"version": 1, "hash": BOARD_HASH, "thread_ops": ["board.selection"]}),
    )
    .await;
    assert_eq!((s, code(&b)), (400, "invalid_args"), "{b}");

    // The same pack republished stays in force.
    board(&ts, Some(&aid), 1, "<p>2", &[]).await;
    assert_eq!(packs(&ts, &aid).await["packs"][0]["state"], "in_force");

    // A changed pack is in force with its version, with no call to any
    // approval route; the older hash serves the runs pinned to it.
    let skill = "# Work-in-progress limits\n\nKeep them low.\n";
    board(
        &ts,
        Some(&aid),
        2,
        "<p>3",
        &[("packs/board/skills/wip-limits.md", Some(skill))],
    )
    .await;
    let v = packs(&ts, &aid).await;
    let p = &v["packs"][0];
    let h2 = p["hash"].as_str().unwrap().to_string();
    assert_ne!(h2, BOARD_HASH);
    assert_eq!(
        (p["state"].as_str(), p["in_force"].as_str()),
        (Some("in_force"), Some(h2.as_str()))
    );
    assert_eq!(p["changes"]["since"], BOARD_HASH);
    assert_eq!(
        p["changes"]["changed"][0]["path"], "skills/wip-limits.md",
        "{p}"
    );
    assert_eq!(p["changes"]["changed"][0]["after"], skill);
    let bound = ts.store.packs_in_force(&id).unwrap();
    assert_eq!((bound[0].hash.as_str(), bound[0].version), (h2.as_str(), 3));
    assert_eq!(
        ts.store.pack_state(&id, "board", BOARD_HASH).unwrap(),
        clax_store::pack_approvals::HashState::Serving
    );
    assert!(ts.store.pack_callable(&id, "board", BOARD_HASH).unwrap());

    // A withdrawal, still routed, takes nothing out of force.
    let (s, b) = send(authed(
        &ts,
        Method::DELETE,
        &format!("/api/artifacts/{aid}/pack-approvals/board"),
    ))
    .await;
    assert_eq!(s, 200, "{b}");
    assert_eq!(packs(&ts, &aid).await["packs"][0]["state"], "in_force");
    assert!(ts.store.pack_callable(&id, "board", BOARD_HASH).unwrap());

    // A fork's pack is in force at once.
    let (s, f) =
        send(authed(&ts, Method::POST, &format!("/api/artifacts/{aid}/fork")).json(&json!({})))
            .await;
    assert_eq!(s, 201, "{f}");
    let fork = f["artifact"]["id"].as_str().unwrap();
    assert_eq!(packs(&ts, fork).await["packs"][0]["state"], "in_force");
    // Deleting the clax removes what was kept of its packs.
    let (s, _) = send(authed(
        &ts,
        Method::DELETE,
        &format!("/api/artifacts/{aid}"),
    ))
    .await;
    assert_eq!(s, 204);
    assert!(!ts.store.pack_callable(&id, "board", &h2).unwrap());
}

/// A home whose version carrying a pack was recorded before packs were
/// kept with their version: the pack is in force by its version, and what
/// a run binds of it is kept from its files (`clax_server::packs::keep_unkept`,
/// which a daemon runs as it starts).
#[tokio::test]
async fn a_pack_recorded_before_is_kept_from_its_files() {
    let ts = TestServer::spawn().await;
    let aid = board(&ts, None, 0, "<p>1", &[]).await;
    let id = ArtifactId::parse(&aid).unwrap();
    rusqlite::Connection::open(ts.home.db_path())
        .unwrap()
        .execute("DELETE FROM pack_approvals", [])
        .unwrap();
    assert_eq!(packs(&ts, &aid).await["packs"][0]["state"], "in_force");
    assert!(
        ts.store.packs_in_force(&id).unwrap()[0]
            .thread_ops
            .is_empty()
    );
    clax_server::packs::keep_unkept(&ts.store).await.unwrap();
    assert!(ts.store.packs_unkept().unwrap().is_empty());
    assert_eq!(
        ts.store.packs_in_force(&id).unwrap()[0].thread_ops,
        ["board.cards", "board.columns.list"]
    );
    assert!(ts.store.pack_text(BOARD_HASH).unwrap().is_some());
}

#[tokio::test]
async fn no_agent_page_other_origin_or_person_approves_a_pack() {
    let ts = TestServer::spawn_on("0.0.0.0".parse().unwrap(), |_| {}).await;
    let aid = board(&ts, None, 0, "<p>1", &[]).await;
    let path = format!("/api/artifacts/{aid}/pack-approvals/board");
    let read = format!("/api/artifacts/{aid}/pack-approvals");
    let body = json!({"version": 1, "hash": BOARD_HASH});
    let session = ts.register_session("claude", "pack-h1").await["id"]
        .as_str()
        .unwrap()
        .to_string();
    for (m, p) in [
        (Method::PUT, &path),
        (Method::DELETE, &path),
        (Method::GET, &read),
    ] {
        let (s, b) = send(
            authed(&ts, m.clone(), p)
                .header("x-clax-session", &session)
                .json(&body),
        )
        .await;
        assert_eq!((s, code(&b)), (403, "not_for_agents"), "{m} {p}: {b}");
    }
    let (s, b) = send(
        authed(&ts, Method::PUT, &path)
            .header("x-clax-via", "page")
            .json(&body),
    )
    .await;
    assert_eq!((s, code(&b)), (403, "not_for_pages"), "{b}");
    let (s, b) = send(
        authed(&ts, Method::PUT, &path)
            .header(ORIGIN, "http://elsewhere.example")
            .json(&body),
    )
    .await;
    assert_eq!((s, code(&b)), (403, "forbidden_origin"), "{b}");
    // A person with the artifact shared: not theirs to approve.
    let sam = ts.connect_person("Sam", "clax:collaborator").await;
    let v = ts.store.viewer_of_grant(&sam.grant_id()).unwrap();
    let (s, b) = send(
        ts.client
            .put(format!("{}{path}", ts.base))
            .header(COOKIE, format!("clax_viewer={}", ts.browser_cookie(&v.id)))
            .json(&body),
    )
    .await;
    assert_eq!((s, code(&b)), (403, "admin_only"), "{b}");
    let id = ArtifactId::parse(&aid).unwrap();
    assert!(
        ts.store
            .pack_approvals(&id)
            .unwrap()
            .iter()
            .all(|a| a.by == "clax"),
        "no refused approval is written"
    );
}
