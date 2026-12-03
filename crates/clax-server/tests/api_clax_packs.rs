//! A clax's packs as Inspect reads them (`clax_server::routes::clax_packs`,
//! `GET /api/artifacts/<id>/packs`): each pack of the current version,
//! read from its files, bound by a new run from its publish on; each
//! older pack an unended run started with, and how many runs use it; and
//! who may read it.

use clax_core::ArtifactId;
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
    assert!(
        v.get("pending_packs").is_none(),
        "a pack waits for nobody: {v}"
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
        &format!("/api/artifacts/{aid}/packs"),
    ))
    .await;
    assert_eq!(s, 200, "{v}");
    v
}

#[tokio::test]
async fn the_read_says_each_current_pack_from_its_files() {
    let ts = TestServer::spawn().await;
    let aid = board(&ts, None, 0, "<p>1", &[]).await;
    let v = packs(&ts, &aid).await;
    assert_eq!(v["version"], 1);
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
    let p = &v["packs"][0];
    assert_eq!(
        (
            &p["name"],
            &p["hash"],
            &p["version"],
            &p["current"],
            &p["runs"]
        ),
        (
            &json!("board"),
            &json!(BOARD_HASH),
            &json!(1),
            &json!(true),
            &json!(0)
        ),
        "{v}"
    );
    assert_eq!(p["needs"]["db"]["write"], json!(["cards", "columns"]));
    assert!(
        p["operations"]
            .as_array()
            .unwrap()
            .iter()
            .any(|o| o["name"] == "board.selection" && o["answered_by"] == "page"),
        "{p}"
    );
    assert_eq!(p["depends_on"], json!([]));
    assert!(
        p["files"]["lib.js"].as_str().unwrap().contains("export"),
        "{p}"
    );
    assert!(p["files"].get("cases/move-to-doing.json").is_none(), "{p}");
    // Whether a new run binds it is its tests' result on this build.
    let t = &p["tests"];
    let passed = t["status"] == "passed";
    assert_eq!(t["binds"], json!(passed), "{t}");
    assert_eq!(t["why"].is_null(), passed, "{t}");
    assert_eq!(v["packs"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn a_new_version_binds_its_own_pack_and_every_library_operation() {
    let ts = TestServer::spawn().await;
    let aid = board(&ts, None, 0, "<p>1", &[]).await;
    let id = ArtifactId::parse(&aid).unwrap();
    let current = ts.store.current_packs(&id).unwrap();
    assert_eq!(current[0].hash, BOARD_HASH);
    assert_eq!(
        current[0].operations,
        ["board.cards", "board.move", "board.columns.list"],
        "a thread run holds every operation the library defines"
    );
    assert!(ts.store.pack_text(BOARD_HASH).unwrap().is_some());
    // A changed pack is the current one with its version, with no other
    // call; the older hash stays callable by a run that started with it.
    let skill = "# Work-in-progress limits\n\nKeep them low.\n";
    board(
        &ts,
        Some(&aid),
        1,
        "<p>2",
        &[("packs/board/skills/wip-limits.md", Some(skill))],
    )
    .await;
    let current = ts.store.current_packs(&id).unwrap();
    assert_ne!(current[0].hash, BOARD_HASH);
    assert_eq!(current[0].version, 2);
    assert!(ts.store.pack_callable(&id, "board", BOARD_HASH).unwrap());
    let v = packs(&ts, &aid).await;
    assert_eq!(v["packs"][0]["hash"], json!(current[0].hash));
    assert_eq!(v["packs"][0]["files"]["skills/wip-limits.md"], skill);
    assert_eq!(
        v["packs"].as_array().unwrap().len(),
        1,
        "no run uses the older one"
    );
}

#[tokio::test]
async fn an_older_pack_an_unended_run_started_with_is_listed_with_its_runs() {
    let ts = TestServer::spawn().await;
    let aid = board(&ts, None, 0, "<p>1", &[]).await;
    board(
        &ts,
        Some(&aid),
        1,
        "<p>2",
        &[("packs/board/skills/wip-limits.md", Some("# Limits\n"))],
    )
    .await;
    // Two unended runs and one ended, each started with the first hash.
    let pin = json!([{"surface": "board", "scope": {"pack": {
        "artifact": aid, "name": "board", "hash": BOARD_HASH, "version": 1, "data": 1,
    }}}])
    .to_string();
    let db = rusqlite::Connection::open(ts.home.db_path()).unwrap();
    for (rid, status) in [("r1", "running"), ("r2", "queued"), ("r3", "finished")] {
        db.execute(
            "INSERT INTO bot_runs (id, artifact_id, person, request, thread_ids_json, status,
                model, key_source, base_version, created_at, updated_at, bindings_json)
             VALUES (?1, ?2, '*owner', 'thread', '[]', ?3, 'm', 'instance', 1,
                '2026-12-02T00:00:00Z', '2026-12-02T00:00:00Z', ?4)",
            rusqlite::params![rid, aid, status, pin],
        )
        .unwrap();
    }
    let v = packs(&ts, &aid).await;
    let all = v["packs"].as_array().unwrap();
    assert_eq!(all.len(), 2, "{v}");
    assert_eq!(all[0]["current"], true);
    assert_eq!(
        (
            &all[1]["hash"],
            &all[1]["version"],
            &all[1]["current"],
            &all[1]["runs"]
        ),
        (&json!(BOARD_HASH), &json!(1), &json!(false), &json!(2)),
        "{v}"
    );
    assert!(all[1]["files"]["lib.js"].is_string(), "{v}");
}

#[tokio::test]
async fn an_agent_gets_no_packs_and_an_unknown_clax_is_404() {
    let ts = TestServer::spawn().await;
    let aid = board(&ts, None, 0, "<p>1", &[]).await;
    let session = ts.register_session("claude", "packs-h1").await["id"]
        .as_str()
        .unwrap()
        .to_string();
    let (s, b) = send(
        authed(&ts, Method::GET, &format!("/api/artifacts/{aid}/packs"))
            .header("x-clax-session", &session),
    )
    .await;
    assert_eq!((s, code(&b)), (403, "not_for_agents"), "{b}");
    let (s, _) = send(authed(
        &ts,
        Method::GET,
        "/api/artifacts/zzzzzzzzzzzz/packs",
    ))
    .await;
    assert_eq!(s, 404);
    let (s, _) = send(
        ts.client
            .get(format!("{}/api/artifacts/{aid}/packs", ts.base)),
    )
    .await;
    assert_eq!(s, 401, "no credential");
}
