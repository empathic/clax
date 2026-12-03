//! A version that lists packs, on the routes that make one: the daemon's
//! version check (`clax_server::packs`) passes the board pack and records
//! its hash, and refuses a broken one `invalid_pack` (400), naming each
//! refusal; a version that lists none is not checked.

use clax_core::ArtifactId;
use clax_testkit::TestServer;
use clax_testkit::packs::{BOARD_HASH, board_files, plain};
use serde_json::{Value, json};

async fn post(ts: &TestServer, path: &str, body: Value) -> (u16, Value) {
    let res = ts.post_json(path, body).await;
    (res.status().as_u16(), res.json().await.unwrap())
}

fn hashes(ts: &TestServer, aid: &str, n: u32) -> Vec<(String, String)> {
    ts.store
        .version_packs(&ArtifactId::parse(aid).unwrap(), n)
        .unwrap()
        .into_iter()
        .map(|p| (p.name, p.hash))
        .collect()
}

fn board() -> Vec<(String, String)> {
    vec![("board".to_string(), BOARD_HASH.to_string())]
}

/// `pack.json` of the board pack with a pattern `needs.db.read` refuses.
const BROKEN_MANIFEST: &str = r#"{
  "clax_pack": "1.0",
  "needs": { "db": { "read": ["cards", "columns", "a//b"], "write": ["cards"] } },
  "data": 1
}
"#;

#[tokio::test]
async fn a_publish_of_the_board_pack_records_its_hash_and_a_broken_one_is_refused() {
    let ts = TestServer::spawn().await;
    let mut files = board_files(&[]);
    files["index.html"] = json!({"content": "<p>board"});
    let (s, v) = post(
        &ts,
        "/api/artifacts",
        json!({"title": "Board", "files": files}),
    )
    .await;
    assert_eq!(s, 201, "{v}");
    let aid = v["artifact"]["id"].as_str().unwrap().to_string();
    assert_eq!(hashes(&ts, &aid, 1), board());
    // A page alone carries the pack, checked again (by its files' hashes)
    // and recorded with the version.
    let (s, v) = post(
        &ts,
        &format!("/api/artifacts/{aid}/versions"),
        json!({"if_version": 1, "files": {"index.html": {"content": "<p>2"}}}),
    )
    .await;
    assert_eq!(s, 201, "{v}");
    assert_eq!(hashes(&ts, &aid, 2), board());
    // A broken pack.json: 400, naming the file, the place and the code.
    let (s, v) = post(
        &ts,
        &format!("/api/artifacts/{aid}/versions"),
        json!({"if_version": 2, "files": {"index.html": {"content": "<p>3"},
            "packs/board/pack.json": {"content": BROKEN_MANIFEST}}}),
    )
    .await;
    assert_eq!(s, 400, "{v}");
    let e = &v["error"];
    assert_eq!(e["code"], "invalid_pack", "{v}");
    let refusals = e["refusals"].as_array().unwrap();
    assert_eq!(refusals.len(), 1, "{v}");
    assert_eq!(refusals[0]["file"], "packs/board/pack.json");
    assert_eq!(refusals[0]["place"], "/needs/db/read/2");
    assert_eq!(refusals[0]["code"], "invalid_path");
    assert_eq!(
        e["message"].as_str().unwrap(),
        format!(
            "a pack of this clax is refused: packs/board/pack.json: /needs/db/read/2: invalid_path: {}",
            refusals[0]["message"].as_str().unwrap()
        )
    );
    assert!(e.get("unread").is_none(), "{v}");
    let id = ArtifactId::parse(&aid).unwrap();
    assert_eq!(
        ts.store.list_versions(&id).unwrap().len(),
        2,
        "nothing published"
    );
}

#[tokio::test]
async fn a_carried_pack_is_checked_once_clax_json_lists_it() {
    let ts = TestServer::spawn().await;
    // A packs/ directory clax.json lists nothing of is the page's own
    // files: not checked, however broken.
    let mut files = board_files(&[
        ("clax.json", Some(r#"{"capabilities": {"db": {}}}"#)),
        ("packs/board/pack.json", Some(BROKEN_MANIFEST)),
    ]);
    files["index.html"] = json!({"content": "<p>1"});
    let (s, v) = post(
        &ts,
        "/api/artifacts",
        json!({"title": "Board", "files": files}),
    )
    .await;
    assert_eq!(s, 201, "{v}");
    let aid = v["artifact"]["id"].as_str().unwrap().to_string();
    assert!(hashes(&ts, &aid, 1).is_empty());
    // Listing it, sending only clax.json and the page: the carried pack is
    // read and refused.
    let lists = r#"{"capabilities": {"db": {}}, "bot": {"packs": ["board"]}}"#;
    let (s, v) = post(
        &ts,
        &format!("/api/artifacts/{aid}/versions"),
        json!({"if_version": 1, "files": {"index.html": {"content": "<p>2"},
            "clax.json": {"content": lists}}}),
    )
    .await;
    assert_eq!(
        (s, v["error"]["code"].as_str()),
        (400, Some("invalid_pack")),
        "{v}"
    );
    assert_eq!(
        v["error"]["refusals"][0]["place"], "/needs/db/read/2",
        "{v}"
    );
}

#[tokio::test]
async fn a_restore_and_a_fork_check_the_version_again_and_record_its_packs() {
    let ts = TestServer::spawn().await;
    let mut files = board_files(&[]);
    files["index.html"] = json!({"content": "<p>1"});
    let (s, v) = post(
        &ts,
        "/api/artifacts",
        json!({"title": "Board", "files": files}),
    )
    .await;
    assert_eq!(s, 201, "{v}");
    let aid = v["artifact"]["id"].as_str().unwrap().to_string();
    // Version 2 lists no pack.
    let (s, v) = post(
        &ts,
        &format!("/api/artifacts/{aid}/versions"),
        json!({"if_version": 1, "files": {"index.html": {"content": "<p>2"},
            "clax.json": {"content": r#"{"capabilities": {"db": {}}}"#}}}),
    )
    .await;
    assert_eq!(s, 201, "{v}");
    assert!(hashes(&ts, &aid, 2).is_empty());
    // Restoring version 1 brings the pack back, checked.
    let (s, v) = post(
        &ts,
        &format!("/api/artifacts/{aid}/versions:restore"),
        json!({"version": 1, "if_version": 2}),
    )
    .await;
    assert_eq!(s, 201, "{v}");
    assert_eq!(hashes(&ts, &aid, 3), board());
    // A fork of it carries the pack as its own version 1's.
    let (s, v) = post(&ts, &format!("/api/artifacts/{aid}/fork"), json!({})).await;
    assert_eq!(s, 201, "{v}");
    let fork = v["artifact"]["id"].as_str().unwrap().to_string();
    assert_eq!(hashes(&ts, &fork, 1), board());
}

#[tokio::test]
async fn a_plain_pack_needs_no_capability() {
    let ts = TestServer::spawn().await;
    let mut files = json!({"index.html": {"content": "<p>1"},
        "clax.json": {"content": r#"{"bot": {"packs": ["notes"]}}"#}});
    for (path, text) in plain("notes") {
        files[path] = json!({ "content": text });
    }
    let (s, v) = post(
        &ts,
        "/api/artifacts",
        json!({"title": "Notes", "files": files}),
    )
    .await;
    assert_eq!(s, 201, "{v}");
    let aid = v["artifact"]["id"].as_str().unwrap();
    let packs = hashes(&ts, aid, 1);
    assert_eq!(packs.len(), 1);
    assert_eq!(packs[0].0, "notes");
}

/// A draft of an app with packs holds the packs its `clax.json` lists, as
/// the app's next version would: whether its `clax.json` is written from
/// `capabilities`, sent, or left out; and publishing its files back to the
/// app keeps the app's packs.
#[tokio::test]
async fn a_draft_of_an_app_with_packs_holds_them_and_publishing_back_keeps_them() {
    let ts = TestServer::spawn().await;
    let mut files = board_files(&[]);
    files["index.html"] = json!({"content": "<p>1"});
    let (s, v) = post(
        &ts,
        "/api/artifacts",
        json!({"title": "Board", "files": files}),
    )
    .await;
    assert_eq!(s, 201, "{v}");
    let app = v["artifact"]["id"].as_str().unwrap().to_string();
    let mut sent_packs = board_files(&[]);
    sent_packs["index.html"] = json!({"content": "<p>sent"});
    let cases = [
        // capabilities alone: the app's clax.json, with its bot, and its
        // packs carried in.
        (
            json!({"capabilities": {"db": {}}, "files": {"index.html": {"content": "<p>caps"}}}),
            board(),
        ),
        // neither: the draft has no clax.json, so no packs.
        (
            json!({"files": {"index.html": {"content": "<p>none"}}}),
            vec![],
        ),
        // the pack's files sent with clax.json.
        (json!({ "files": sent_packs }), board()),
    ];
    let mut version = 1;
    for (body, draft_packs) in cases {
        let mut draft = body.clone();
        draft["of"] = json!(app);
        draft["title"] = json!("Board");
        let (s, v) = post(&ts, "/api/drafts", draft).await;
        assert_eq!(s, 201, "{body}: {v}");
        let id = v["draft"]["id"].as_str().unwrap().to_string();
        assert_eq!(hashes(&ts, &id, 1), draft_packs, "{body}");
        // The same files published back to the app.
        let mut back = body.clone();
        back["if_version"] = json!(version);
        let (s, v) = post(&ts, &format!("/api/artifacts/{app}/versions"), back).await;
        assert_eq!(s, 201, "{body}: {v}");
        version += 1;
    }
    for n in 1..=version {
        assert_eq!(hashes(&ts, &app, n), board(), "the app's version {n}");
    }
}
