//! A clax's packs as its own page loads them, on its site alone
//! (`clax_server::routes::packs`; the Pack API reference, 8.11): a pack's
//! descriptor and its library's page module at a version, and the
//! collections the viewer may read (`docs:collections`).

use clax_testkit::TestServer;
use clax_testkit::packs::{BOARD, BOARD_HASH, board_files};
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

async fn publish(ts: &TestServer, files: Value) -> String {
    let res = ts
        .post_json("/api/artifacts", json!({"title": "Board", "files": files}))
        .await;
    let v: Value = res.json().await.unwrap();
    v["artifact"]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("{v}"))
        .to_string()
}

async fn republish(ts: &TestServer, aid: &str, if_version: u32, files: Value) {
    let res = ts
        .post_json(
            &format!("/api/artifacts/{aid}/versions"),
            json!({"if_version": if_version, "files": files}),
        )
        .await;
    assert_eq!(res.status(), 201, "{}", res.text().await.unwrap());
}

/// The board's `lib.js` (the reference's section 12).
fn board_lib() -> &'static str {
    BOARD
        .iter()
        .find(|(p, _)| *p == "packs/board/lib.js")
        .unwrap()
        .1
}

#[tokio::test]
async fn the_site_describes_a_pack_and_serves_its_library_as_a_module() {
    let ts = TestServer::spawn().await;
    let mut files = board_files(&[]);
    files["index.html"] = json!({"content": "<p>board"});
    let aid = publish(&ts, files).await;
    let cookie = ts.site_cookie(&aid).await;
    let me = Some(cookie.as_str());

    let (s, v) = json_of(&ts, &aid, me, "packs/board?version=1").await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["name"], "board");
    assert_eq!(v["clax_pack"], "1.0");
    // The hash in force is this one, so no newer shape, and its library
    // may write (9.4).
    assert_eq!(
        (&v["hash"], &v["data"], &v["pack_data_changed"]),
        (&json!(BOARD_HASH), &json!(1), &Value::Null)
    );
    assert!(v.get("in_force").is_none(), "{v}");
    assert_eq!(
        v["needs"],
        json!({"db": {"read": ["cards", "columns"], "write": ["cards", "columns"]}, "packs": {}})
    );
    assert_eq!(v["library"], json!(["cards", "move", "columns.list"]));
    assert_eq!(v["self_prefixes"], json!(["data/users"]));
    let module = v["module"].as_str().unwrap().to_string();
    let sha = module
        .strip_prefix("packs/board/lib.mjs?version=1&sha256=")
        .unwrap_or_else(|| panic!("{module}"))
        .to_string();
    assert_eq!(v["surface"]["clax_surface"], 1);
    assert_eq!(v["surface"]["name"], "board");
    let ops: Vec<&str> = v["surface"]["operations"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|o| o["name"].as_str())
        .collect();
    assert_eq!(ops, ["cards", "move", "selection", "ask", "columns.list"]);

    let (s, h, text) = get(&ts, &aid, me, &module).await;
    assert_eq!(s, 200, "{text}");
    assert_eq!(h[CONTENT_TYPE], "text/javascript; charset=utf-8");
    assert_eq!(h[CACHE_CONTROL], "private, max-age=31536000, immutable");
    assert_eq!(h["x-content-type-options"], "nosniff");
    // S′ after the first line's prefix, then the call line.
    let lib = board_lib();
    let stripped = clax_pack::strip_exports(lib).unwrap();
    assert_eq!(
        text,
        format!(
            "{}{stripped}\nswitch (arguments[1]) {{ case \"cards\": return await cards(...arguments[2]); case \"columns.list\": return await listColumns(...arguments[2]); case \"move\": return await move(...arguments[2]); }}\nthrow new TypeError(\"no library operation \" + arguments[1]);\n}}\n",
            clax_pack::MODULE_PREFIX
        )
    );
    assert!(text.starts_with("export default async function (clax) { // The board's library"));
    // Its address names its text: another hash, or none, is not it.
    assert_eq!(sha, clax_core::audit::sha256_hex(text.as_bytes()));
    for other in [
        "packs/board/lib.mjs?version=1".to_string(),
        format!("packs/board/lib.mjs?version=1&sha256={}", "0".repeat(64)),
    ] {
        let (s, _, _) = get(&ts, &aid, me, &other).await;
        assert_eq!(s, 404, "{other}");
    }
}

#[tokio::test]
async fn a_pack_is_read_at_the_version_the_page_is() {
    let ts = TestServer::spawn().await;
    let mut files = board_files(&[]);
    files["index.html"] = json!({"content": "<p>1"});
    let aid = publish(&ts, files).await;
    let cookie = ts.site_cookie(&aid).await;
    let me = Some(cookie.as_str());
    // Version 2 changes the library and the shape of what it stores.
    let lib2 = board_lib().replace("// The board's library", "// The board's library, again");
    let manifest = BOARD
        .iter()
        .find(|(p, _)| *p == "packs/board/pack.json")
        .unwrap()
        .1
        .replace("\"data\": 1", "\"data\": 2");
    republish(
        &ts,
        &aid,
        1,
        json!({"index.html": {"content": "<p>2"},
            "packs/board/lib.js": {"content": lib2},
            "packs/board/pack.json": {"content": manifest}}),
    )
    .await;
    // Version 2's hash approved: in force, with a greater data, so the
    // 9.4 rule (clax_store::pack_approvals::data_changed) keeps version
    // 1's library from writing, and version 2's writes.
    let (_, v2) = json_of(&ts, &aid, me, "packs/board?version=2").await;
    let res = ts
        .authed(ts.client.put(format!(
            "{}/api/artifacts/{aid}/pack-approvals/board",
            ts.base
        )))
        .json(&json!({"version": 2, "hash": v2["hash"]}))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200, "{}", res.text().await.unwrap());
    let (s, v) = json_of(&ts, &aid, me, "packs/board?version=1").await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["data"], json!(1));
    let why = v["pack_data_changed"].as_str().unwrap_or_default();
    assert!(why.starts_with("pack_data_changed"), "{v}");
    let (_, v2) = json_of(&ts, &aid, me, "packs/board?version=2").await;
    assert_eq!(v2["pack_data_changed"], Value::Null, "{v2}");
    let module_of = |v: &Value| v["module"].as_str().unwrap().to_string();
    let (_, _, old) = get(&ts, &aid, me, &module_of(&v)).await;
    let (_, _, new) = get(&ts, &aid, me, &module_of(&v2)).await;
    assert!(old.contains("// The board's library: one call"), "{old}");
    assert!(new.contains("// The board's library, again"), "{new}");

    // Version 3 lists no pack: its packs/ files are the page's own.
    republish(
        &ts,
        &aid,
        2,
        json!({"index.html": {"content": "<p>3"},
            "clax.json": {"content": "{\"capabilities\": {\"db\": {}}}"}}),
    )
    .await;
    let (s, v) = json_of(&ts, &aid, me, "packs/board?version=3").await;
    assert_eq!(s, 404, "{v}");
    // The current version carries no such pack: none is in force, and
    // version 1's library may write again.
    let (s, v) = json_of(&ts, &aid, me, "packs/board?version=1").await;
    assert_eq!((s, &v["pack_data_changed"]), (200, &Value::Null), "{v}");

    // No such pack, no such version, no version named.
    for path in [
        "packs/nope?version=1",
        "packs/nope/lib.mjs?version=1",
        "packs/board?version=9",
        "packs/board/lib.mjs?version=9",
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
        "packs/board?version=+1",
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

/// A visitor's cookie on `aid`'s world-open site.
async fn visitor(ts: &TestServer, aid: &str) -> String {
    ts.store
        .set_site_open_to_world(&clax_core::ArtifactId::parse(aid).unwrap(), true)
        .unwrap();
    let mut r = ts
        .client
        .get(format!("{}/_clax/api/whoami", ts.base))
        .header(HOST, ts.site_host(aid));
    r = r.header(ORIGIN, format!("http://{}", ts.site_host(aid)));
    let res = r.send().await.unwrap();
    assert_eq!(res.status(), 200);
    let set = res.headers()[SET_COOKIE].to_str().unwrap().to_string();
    set.split(';').next().unwrap().to_string()
}

#[tokio::test]
async fn the_viewer_lists_the_collections_they_may_read_and_the_same_pack() {
    let ts = TestServer::spawn().await;
    let clax_json = r#"{"capabilities": {"db": {"rules": [
        {"path": "data/guestbook", "read": "public", "write": "public"},
        {"path": "notes/{self}", "read": "public", "write": "public"},
        {"path": "notes", "read": "public", "write": "public"}
    ]}}, "bot": {"packs": ["board"]}}"#;
    let mut files = board_files(&[("clax.json", Some(clax_json))]);
    files["index.html"] = json!({"content": "<p>board"});
    let aid = publish(&ts, files).await;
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
            json!({"title": "Plain", "files": {"index.html": {"content": "<p>x"}}}),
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
    let (s, v) = post(
        &ts,
        &aid,
        &me,
        "docs:batch",
        json!({"writes": [{"op": "set", "path": "cards/c1", "data": {}}]}),
    )
    .await;
    assert_eq!(
        (s, v["error"]["code"].as_str()),
        (403, Some("not_declared")),
        "{v}"
    );
}

/// A POST of `body` to site API path `path` on `aid`'s site, from its own
/// origin, with `cookie`.
async fn post(ts: &TestServer, aid: &str, cookie: &str, path: &str, body: Value) -> (u16, Value) {
    let res = ts
        .client
        .post(format!("{}/_clax/api/{path}", ts.base))
        .header(HOST, ts.site_host(aid))
        .header(ORIGIN, format!("http://{}", ts.site_host(aid)))
        .header(COOKIE, cookie)
        .json(&body)
        .send()
        .await
        .unwrap();
    (
        res.status().as_u16(),
        res.json().await.unwrap_or(Value::Null),
    )
}

/// `e`'s error: its status, code, entry index, path and current version.
fn refusal(s: u16, v: &Value) -> (u16, Value, Value, Value, Value) {
    let e = &v["error"];
    (
        s,
        e["code"].clone(),
        e["op"].clone(),
        e["path"].clone(),
        e["current"].clone(),
    )
}

/// The answers a pack's library meets on the site, as the bridge's tests'
/// fake site gives them (`web/bridge/test/fake-site.ts`) and the page reads
/// them (`web/bridge/src/pack/docs.ts`): a batch without last-writer-wins,
/// each refusal naming its entry.
#[tokio::test]
async fn the_site_answers_a_library_s_requests_as_the_page_reads_them() {
    let ts = TestServer::spawn().await;
    let clax_json = r#"{"capabilities": {"db": {"rules": [
        {"path": "data/guestbook", "read": "public", "write": "public"}
    ]}}, "bot": {"packs": ["board"]}}"#;
    let mut files = board_files(&[("clax.json", Some(clax_json))]);
    files["index.html"] = json!({"content": "<p>board"});
    let aid = publish(&ts, files).await;
    let owner = ts.site_cookie(&aid).await;
    let set = |id: &str, pin: Option<u64>| {
        let mut w = json!({"op": "set", "path": format!("cards/{id}"), "data": {"t": 1}});
        if let Some(p) = pin {
            w["if_version"] = json!(p);
        }
        w
    };
    let batch = |writes: Value| json!({ "writes": writes });
    let (s, v) = post(
        &ts,
        &aid,
        &owner,
        "docs:batch",
        batch(json!([set("c1", None), set("c2", None)])),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    let (c1, c2) = (
        v["results"][0]["version"].clone(),
        v["results"][1]["version"].clone(),
    );
    assert!(c1.is_u64() && c2.as_u64() > c1.as_u64(), "{v}");
    // An unpinned set of a document that exists.
    let (s, v) = post(
        &ts,
        &aid,
        &owner,
        "docs:batch",
        batch(json!([set("c9", None), set("c1", None)])),
    )
    .await;
    assert_eq!(
        refusal(s, &v),
        (
            400,
            json!("if_version_required"),
            json!(1),
            json!("cards/c1"),
            c1.clone()
        ),
        "{v}"
    );
    // A pin that differs, and a pin on a missing document.
    let (s, v) = post(
        &ts,
        &aid,
        &owner,
        "docs:batch",
        batch(json!([set("c1", Some(7_000))])),
    )
    .await;
    assert_eq!(
        refusal(s, &v),
        (
            409,
            json!("conflict"),
            json!(0),
            json!("cards/c1"),
            c1.clone()
        ),
        "{v}"
    );
    let (s, v) = post(
        &ts,
        &aid,
        &owner,
        "docs:batch",
        batch(json!([set("c8", Some(1))])),
    )
    .await;
    assert_eq!(
        refusal(s, &v),
        (
            409,
            json!("conflict"),
            json!(0),
            json!("cards/c8"),
            Value::Null
        ),
        "{v}"
    );
    // A delete answers no version.
    let (s, v) = post(
        &ts,
        &aid,
        &owner,
        "docs:batch",
        batch(json!([{"op": "delete", "path": "cards/c2", "if_version": c2}])),
    )
    .await;
    assert_eq!((s, &v["results"][0]["version"]), (200, &Value::Null), "{v}");
    // A document too large is invalid_argument, naming it.
    let big = "x".repeat(clax_core::db::MAX_DOC_BYTES);
    let (s, v) = post(
        &ts,
        &aid,
        &owner,
        "docs:batch",
        batch(json!([{"op": "set", "path": "cards/big", "data": {"s": big}}])),
    )
    .await;
    assert_eq!(
        (s, &v["error"]["code"], &v["error"]["op"]),
        (400, &json!("invalid_argument"), &json!(0)),
        "{v}"
    );
    // A query's page and its cursor (the last ID), and a missing document.
    let (s, v) = json_of(&ts, &aid, Some(&owner), "docs?collection=cards&limit=1").await;
    assert_eq!(
        (s, &v["docs"][0]["id"], &v["next_cursor"]),
        (200, &json!("c1"), &Value::Null),
        "{v}"
    );
    let (s, v) = json_of(&ts, &aid, Some(&owner), "docs/cards/nope").await;
    assert_eq!((s, &v["error"]["code"]), (404, &json!("not_found")), "{v}");
    // A write the clax's rules refuse the viewer is not_found, naming the entry.
    let me = visitor(&ts, &aid).await;
    let w =
        json!([{"op": "set", "path": "data/guestbook/entries/g1", "data": {}}, set("c5", None)]);
    let (s, v) = post(&ts, &aid, &me, "docs:batch", batch(w)).await;
    assert_eq!(
        refusal(s, &v),
        (
            404,
            json!("not_found"),
            json!(1),
            json!("cards/c5"),
            Value::Null
        ),
        "{v}"
    );
}

/// On a hosted Clax a page loads its packs from its own site as on a
/// person's own: Mia's board, which the hosted daemon tested and
/// recorded, describes its pack and serves its library's module to her
/// page; a person she did not share it with opens no session on its site.
#[tokio::test]
async fn on_a_hosted_clax_the_maker_s_page_loads_its_packs() {
    let h = clax_testkit::hosted::Hosted::new("2026-12-01T10:00:00Z", |_| {}).await;
    let admin = h.owner().await;
    let mia = h.person(&admin, "Mia", None).await;
    let bo = h.person(&admin, "Bo", None).await;
    let mut files = board_files(&[]);
    files["index.html"] = json!({"content": "<p>board"});
    let aid = h.made_by(&mia, "Board", files).await.unwrap();
    let cookie = h.site_cookie(&mia, &aid).await.expect("Mia's site session");
    let (s, v) = h
        .site(
            &aid,
            &cookie,
            reqwest::Method::GET,
            "packs/board?version=1",
            None,
        )
        .await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(
        (&v["name"], &v["hash"]),
        (&json!("board"), &json!(BOARD_HASH))
    );
    let module = v["module"].as_str().unwrap().to_string();
    let (s, _, text) = get(&h.ts, &aid, Some(&cookie), &module).await;
    assert_eq!(s, 200, "{text}");
    assert!(
        text.starts_with("export default async function (clax) {"),
        "{text}"
    );
    assert!(h.site_cookie(&bo, &aid).await.is_none());
}
