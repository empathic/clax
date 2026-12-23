//! A clax's packs on the routes that make a version and as its own page
//! loads them (`clax_server::packs`, `clax_server::routes::packs`; the
//! Pack API reference, sections 7.3 and 9): a version that lists packs is
//! checked before it is recorded, and refused `invalid_pack` naming each
//! refusal; a pack's descriptor and its library's page module are served
//! at a version, on the clax's site alone; and the collections the viewer
//! may read (`docs:collections`).

use clax_testkit::TestServer;
use clax_testkit::packs::{BOARD_HASH, board_file, board_files};
use reqwest::header::{CACHE_CONTROL, CONTENT_TYPE, COOKIE, HOST, ORIGIN, SET_COOKIE};
use serde_json::{Value, json};

/// A GET of site API path `path` on `aid`'s site, from its own origin,
/// with `cookie`: the status, the answer's headers and its body as text.
async fn get(
    ts: &TestServer,
    aid: &str,
    cookie: Option<&str>,
    path: &str,
) -> (u16, reqwest::header::HeaderMap, String) {
    let mut r = ts
        .client
        .get(format!("{}/_clax/api/{path}", ts.base))
        .header(HOST, ts.site_host(aid))
        .header(ORIGIN, format!("http://{}", ts.site_host(aid)));
    if let Some(c) = cookie {
        r = r.header(COOKIE, c);
    }
    let res = r.send().await.unwrap();
    let status = res.status().as_u16();
    let headers = res.headers().clone();
    (status, headers, res.text().await.unwrap())
}

async fn json_of(ts: &TestServer, aid: &str, cookie: Option<&str>, path: &str) -> (u16, Value) {
    let (s, _, body) = get(ts, aid, cookie, path).await;
    (s, serde_json::from_str(&body).unwrap_or(Value::Null))
}

/// A first version of `files`: the status and the answer.
async fn create(ts: &TestServer, files: Value) -> (u16, Value) {
    let res = ts
        .post_json("/api/artifacts", json!({"title": "Board", "files": files}))
        .await;
    (res.status().as_u16(), res.json().await.unwrap())
}

async fn publish(ts: &TestServer, files: Value) -> String {
    let (s, v) = create(ts, files).await;
    assert_eq!(s, 201, "{v}");
    v["artifact"]["id"].as_str().unwrap().to_string()
}

/// A version of `files` over `if_version`: the status and the answer.
async fn republish(ts: &TestServer, aid: &str, if_version: u32, files: Value) -> (u16, Value) {
    let res = ts
        .post_json(
            &format!("/api/artifacts/{aid}/versions"),
            json!({"if_version": if_version, "files": files}),
        )
        .await;
    (res.status().as_u16(), res.json().await.unwrap())
}

fn with_page(mut files: Value, page: &str) -> Value {
    files["index.html"] = json!({"content": page});
    files
}

#[tokio::test]
async fn a_version_whose_packs_are_refused_is_not_published() {
    let ts = TestServer::spawn().await;
    // A module that imports another pack's code.
    let docs = format!(
        "{}import {{ notes }} from \"../notes/lib.js\";\n",
        board_file("packs/board/docs.js")
    );
    let (s, v) = create(
        &ts,
        with_page(board_files(&[("packs/board/docs.js", Some(&docs))]), "<p>1"),
    )
    .await;
    assert_eq!(s, 400, "{v}");
    assert_eq!(v["error"]["code"], "invalid_pack");
    assert_eq!(
        v["error"]["refusals"][0],
        json!({"file": "packs/board/docs.js", "place": "line 23", "code": "import_outside",
               "message": v["error"]["refusals"][0]["message"]})
    );

    // The example passes; a later version that leaves a module unused is
    // refused, and the page stays at its version.
    let aid = publish(&ts, with_page(board_files(&[]), "<p>1")).await;
    let (s, v) = republish(
        &ts,
        &aid,
        1,
        json!({"index.html": {"content": "<p>2"},
               "packs/board/old.js": {"content": "export const old = 1;\n"}}),
    )
    .await;
    assert_eq!(s, 400, "{v}");
    assert_eq!(v["error"]["refusals"][0]["code"], "unused_module", "{v}");
    // A version that sends only its page carries the pack, checked again.
    let (s, v) = republish(&ts, &aid, 1, json!({"index.html": {"content": "<p>2"}})).await;
    assert_eq!(s, 201, "{v}");
    // A version that lists no pack: its packs/ files are the page's own.
    let (s, v) = republish(
        &ts,
        &aid,
        2,
        json!({"index.html": {"content": "<p>3"},
               "clax.json": {"content": "{\"contract\": \"clax@1.1\", \"capabilities\": {\"db\": {}}}"},
               "packs/board/old.txt": {"content": "anything"}}),
    )
    .await;
    assert_eq!(s, 201, "{v}");
}

#[tokio::test]
async fn the_site_describes_a_pack_and_serves_its_library_as_a_module() {
    let ts = TestServer::spawn().await;
    let aid = publish(&ts, with_page(board_files(&[]), "<p>board")).await;
    let cookie = ts.site_cookie(&aid).await;
    let me = Some(cookie.as_str());

    let (s, v) = json_of(&ts, &aid, me, "packs/board?version=1").await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["name"], "board");
    assert_eq!(v["clax_pack"], "1.0");
    assert_eq!(v["hash"], BOARD_HASH);
    assert!(v.get("data").is_none(), "{v}");
    assert_eq!(
        v["needs"],
        json!({"db": {"read": ["cards", "columns"], "write": ["cards", "columns"]}, "packs": {}})
    );
    assert_eq!(v["library"], json!(["cards", "move", "columns.list"]));
    assert_eq!(v["self_prefixes"], json!(["data/users"]));
    assert_eq!(
        v["modules"],
        json!([
            {"path": "lib.js", "line": 1, "lines": 56},
            {"path": "docs.js", "line": 60, "lines": 22},
            {"path": "rules/wip.js", "line": 85, "lines": 14},
        ])
    );
    let module = v["module"].as_str().unwrap().to_string();
    let sha = module
        .strip_prefix("packs/board/lib.mjs?version=1&sha256=")
        .unwrap_or_else(|| panic!("{module}"))
        .to_string();
    assert_eq!(v["surface"]["name"], "board");

    let (s, h, text) = get(&ts, &aid, me, &module).await;
    assert_eq!(s, 200, "{text}");
    assert_eq!(h[CONTENT_TYPE], "text/javascript; charset=utf-8");
    assert_eq!(h[CACHE_CONTROL], "private, max-age=31536000, immutable");
    assert_eq!(h["x-content-type-options"], "nosniff");
    assert!(text.starts_with(clax_pack::MODULE_PREFIX), "{text}");
    assert!(text.contains("async function __claxModule2() { "), "{text}");
    // Line 1 of each module is where the descriptor says.
    let lines: Vec<&str> = text.lines().collect();
    assert!(lines[59].ends_with("// The board's documents as its operations read them."));
    // Its address names its text: another hash, or none, is not it.
    assert_eq!(sha, clax_core::audit::sha256_hex(text.as_bytes()));
    for other in [
        "packs/board/lib.mjs?version=1".to_string(),
        format!("packs/board/lib.mjs?version=1&sha256={}", "0".repeat(64)),
    ] {
        let (s, _, _) = get(&ts, &aid, me, &other).await;
        assert_eq!(s, 404, "{other}");
    }

    // No such pack, no such version, no version named.
    for path in [
        "packs/nope?version=1",
        "packs/nope/lib.mjs?version=1",
        "packs/board?version=9",
        "packs/board/other.js?version=1",
    ] {
        let (s, v) = json_of(&ts, &aid, me, path).await;
        assert_eq!(s, 404, "{path}: {v}");
    }
    for path in [
        "packs/board",
        "packs/board?version=x",
        "packs/board?version=0",
        "packs/board?version=1&version=2",
        "packs/board?version=01",
    ] {
        let (s, v) = json_of(&ts, &aid, me, path).await;
        assert_eq!(
            (s, v["error"]["code"].as_str()),
            (400, Some("invalid_argument")),
            "{path}: {v}"
        );
    }
    // The public host has no such route.
    let res = ts
        .get(&format!("/api/artifacts/{aid}/packs/board?version=1"))
        .await;
    assert_eq!(res.status(), 404);
}

#[tokio::test]
async fn a_pack_is_read_at_the_version_the_page_is() {
    let ts = TestServer::spawn().await;
    let aid = publish(&ts, with_page(board_files(&[]), "<p>1")).await;
    let cookie = ts.site_cookie(&aid).await;
    let me = Some(cookie.as_str());
    let docs2 = board_file("packs/board/docs.js").replace(
        "// The board's documents as its operations read them.",
        "// The board's documents, again.",
    );
    let (s, v) = republish(
        &ts,
        &aid,
        1,
        json!({"index.html": {"content": "<p>2"},
               "packs/board/docs.js": {"content": docs2}}),
    )
    .await;
    assert_eq!(s, 201, "{v}");
    let module_of = |v: &Value| v["module"].as_str().unwrap().to_string();
    let (_, v1) = json_of(&ts, &aid, me, "packs/board?version=1").await;
    let (_, v2) = json_of(&ts, &aid, me, "packs/board?version=2").await;
    assert_ne!(v1["hash"], v2["hash"]);
    let (_, _, old) = get(&ts, &aid, me, &module_of(&v1)).await;
    let (_, _, new) = get(&ts, &aid, me, &module_of(&v2)).await;
    assert!(old.contains("as its operations read them"), "{old}");
    assert!(new.contains("// The board's documents, again."), "{new}");
}

/// The file the store keeps `aid`'s packs' description in: the one asset
/// of its named `packs-<key>.json`.
fn description_file(ts: &TestServer, aid: &str) -> std::path::PathBuf {
    let id = clax_core::ArtifactId::parse(aid).unwrap();
    let mut kept: Vec<_> = std::fs::read_dir(ts.home.assets_dir(&id))
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| {
            let name = p.file_name().unwrap().to_string_lossy().to_string();
            name.starts_with("packs-") && name.ends_with(".json")
        })
        .collect();
    assert_eq!(kept.len(), 1, "{kept:?}");
    kept.remove(0)
}

/// The board with a comment of its own in `docs.js`, so that no other
/// test's packs are the same files.
fn board_of(mark: &str) -> Value {
    let docs = board_file("packs/board/docs.js").replace(
        "// The board's documents as its operations read them.",
        &format!("// The board's documents, {mark}."),
    );
    with_page(
        board_files(&[("packs/board/docs.js", Some(&docs))]),
        "<p>board",
    )
}

#[tokio::test]
async fn a_pack_is_served_from_the_description_kept_when_its_version_was_checked() {
    let ts = TestServer::spawn().await;
    let aid = publish(&ts, board_of("kept at publish")).await;
    let cookie = ts.site_cookie(&aid).await;
    let me = Some(cookie.as_str());
    // The publish kept the description; what the page is served is what
    // that file says, so serving it read and checked no pack file.
    let file = description_file(&ts, &aid);
    let mut kept: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(kept["format"], 1);
    assert_eq!(kept["packs"][0]["name"], "board");
    kept["packs"][0]["library"] = json!(["only.this"]);
    std::fs::write(&file, serde_json::to_vec(&kept).unwrap()).unwrap();
    let (s, v) = json_of(&ts, &aid, me, "packs/board?version=1").await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["library"], json!(["only.this"]));
}

#[tokio::test]
async fn a_pack_with_no_description_in_this_format_is_described_once_and_kept() {
    let ts = TestServer::spawn().await;
    let aid = publish(&ts, board_of("described at the first load")).await;
    let cookie = ts.site_cookie(&aid).await;
    let me = Some(cookie.as_str());
    let file = description_file(&ts, &aid);
    std::fs::write(&file, br#"{"format": 0, "packs": []}"#).unwrap();
    let (s, v) = json_of(&ts, &aid, me, "packs/board?version=1").await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["library"], json!(["cards", "move", "columns.list"]));
    let kept: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(kept["format"], 1);
    assert_eq!(kept["packs"][0]["name"], "board");
}

#[tokio::test]
async fn a_fork_keeps_the_description_of_the_packs_it_carries() {
    let ts = TestServer::spawn().await;
    let aid = publish(&ts, board_of("carried by a fork")).await;
    let res = ts
        .post_json(&format!("/api/artifacts/{aid}/fork"), json!({}))
        .await;
    let status = res.status().as_u16();
    let v: Value = res.json().await.unwrap();
    assert_eq!(status, 201, "{v}");
    let fork = v["artifact"]["id"].as_str().unwrap();
    assert_eq!(
        std::fs::read(description_file(&ts, fork)).unwrap(),
        std::fs::read(description_file(&ts, &aid)).unwrap()
    );
}

/// A visitor's cookie on `aid`'s world-open site.
async fn visitor(ts: &TestServer, aid: &str) -> String {
    ts.store
        .set_site_open_to_world(&clax_core::ArtifactId::parse(aid).unwrap(), true)
        .unwrap();
    let res = ts
        .client
        .get(format!("{}/_clax/api/whoami", ts.base))
        .header(HOST, ts.site_host(aid))
        .header(ORIGIN, format!("http://{}", ts.site_host(aid)))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    let set = res.headers()[SET_COOKIE].to_str().unwrap().to_string();
    set.split(';').next().unwrap().to_string()
}

#[tokio::test]
async fn the_viewer_lists_the_collections_they_may_read_and_the_same_pack() {
    let ts = TestServer::spawn().await;
    let clax_json = r#"{"contract": "clax@1.1", "capabilities": {"db": {"rules": [
        {"path": "data/guestbook", "read": "public", "write": "public"},
        {"path": "notes/{self}", "read": "public", "write": "public"},
        {"path": "notes", "read": "public", "write": "public"}
    ]}}, "packs": ["board"]}"#;
    let aid = publish(
        &ts,
        with_page(board_files(&[("clax.json", Some(clax_json))]), "<p>board"),
    )
    .await;
    for path in ["cards/c1", "data/guestbook/entries/g1"] {
        let res = ts
            .authed(
                ts.client
                    .put(format!("{}/api/artifacts/{aid}/docs/{path}", ts.base)),
            )
            .json(&json!({"data": {"n": 1}}))
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), 200, "{path}");
    }
    let owner = ts.site_cookie(&aid).await;
    let (s, v) = json_of(&ts, &aid, Some(&owner), "docs:collections").await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(
        v,
        json!({"collections": ["cards", "data/guestbook/entries"]})
    );
    // A visitor reads none of the cards: they are not listed.
    let me = visitor(&ts, &aid).await;
    let (s, v) = json_of(&ts, &aid, Some(&me), "docs:collections").await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v, json!({"collections": ["data/guestbook/entries"]}));
    // The pack a visitor loads is the owner's, with the rules' private
    // prefixes.
    let (s, mine) = json_of(&ts, &aid, Some(&me), "packs/board?version=1").await;
    let (_, owners) = json_of(&ts, &aid, Some(&owner), "packs/board?version=1").await;
    assert_eq!(s, 200, "{mine}");
    assert_eq!(mine, owners);
    assert_eq!(mine["self_prefixes"], json!(["data/users", "notes"]));
    let (s, _, text) = get(&ts, &aid, Some(&me), mine["module"].as_str().unwrap()).await;
    assert_eq!(s, 200);
    assert!(text.starts_with(clax_pack::MODULE_PREFIX));
}

#[tokio::test]
async fn the_collections_need_the_db_capability() {
    let ts = TestServer::spawn().await;
    let res = ts
        .post_json(
            "/api/artifacts",
            json!({"contract": "clax@1.1", "title": "Plain", "files": {"index.html": {"content": "<p>x"}}}),
        )
        .await;
    let v: Value = res.json().await.unwrap();
    let aid = v["artifact"]["id"].as_str().unwrap().to_string();
    let me = visitor(&ts, &aid).await;
    let (s, v) = json_of(&ts, &aid, Some(&me), "docs:collections").await;
    assert_eq!(
        (s, v["error"]["code"].as_str()),
        (403, Some("not_declared")),
        "{v}"
    );
}
