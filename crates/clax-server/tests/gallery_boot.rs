//! The gallery pages with their bootstrap block (`clax_server::shell::gallery`),
//! from a local and a hosted test daemon serving a scratch web UI: each
//! field is what its route answers the same browser, and nothing more.
#![cfg(debug_assertions)]

use clax_core::working::ManualClock;
use clax_testkit::TestServer;
use reqwest::header::{COOKIE, HOST, ORIGIN, SET_COOKIE};
use serde_json::{Value, json};
use std::sync::Arc;

const OPEN: &str = r#"<script type="application/json" id="clax-boot">"#;
const MARK: &str = "<!--clax:boot-->";
const ENTRY: &str = "<!doctype html><head><title>Clax</title><!--clax:boot--></head><body><div id=\"app\"></div></body>";
const SECRET: &str = "the setup secret";

/// A scratch web UI: the gallery entry with its marker, and the artifact entry.
fn dist() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("index.html"), ENTRY).unwrap();
    std::fs::write(
        dir.path().join("artifact.html"),
        include_str!("../../../web/shell/artifact.html"),
    )
    .unwrap();
    dir
}

fn web(dist: &tempfile::TempDir) -> Arc<dyn clax_core::embedded::FileTree> {
    Arc::new(clax_core::embedded::DiskTree::new(dist.path()))
}

/// The block in `html`, parsed; `None` when there is none. Panics on a
/// second block.
fn block(html: &str) -> Option<Value> {
    let start = html.find(OPEN)? + OPEN.len();
    let end = start + html[start..].find("</script>").unwrap();
    assert_eq!(html.matches(OPEN).count(), 1, "one block: {html}");
    let text = &html[start..end];
    for bad in ['<', '>', '&'] {
        assert!(!text.contains(bad), "escaped: {text}");
    }
    Some(serde_json::from_str(text).unwrap())
}

/// `GET path` with `cookie` (and the default client's headers) from the
/// local daemon's own host.
async fn local(ts: &TestServer, path: &str, cookie: &str) -> reqwest::Response {
    ts.client
        .get(format!("{}{path}", ts.base))
        .header("accept", "text/html")
        .header(COOKIE, cookie)
        .send()
        .await
        .unwrap()
}

/// `path`'s JSON body as the shell's own fetch gets it with `cookie`.
async fn fetched(ts: &TestServer, path: &str, cookie: &str) -> (u16, Value) {
    let r = ts
        .client
        .get(format!("{}{path}", ts.base))
        .header(COOKIE, cookie)
        .send()
        .await
        .unwrap();
    let status = r.status().as_u16();
    (status, r.json().await.unwrap_or(Value::Null))
}

/// Each field of `b` equals the route's answer to `cookie`'s fetch.
async fn assert_fields_are_the_routes(ts: &TestServer, b: &Value, cookie: &str, list: bool) {
    assert_page_fields(ts, b, cookie, list, false).await;
}

/// As [`assert_fields_are_the_routes`], with the Tags page's `tags` (`tags`).
async fn assert_page_fields(ts: &TestServer, b: &Value, cookie: &str, list: bool, tags: bool) {
    let mut fields = vec![
        ("viewer", "/api/viewers/me"),
        ("hosted", "/api/hosted/me"),
        ("feedback", "/_app/feedback/config"),
        ("bot", "/api/me/bot"),
        ("summary", "/api/inbox/summary"),
    ];
    if list {
        fields.extend(LIST_FIELDS);
    }
    if tags {
        fields.push(("tags", "/api/tags"));
    } else {
        assert!(b.get("tags").is_none(), "tags: {b}");
    }
    for (name, path) in fields {
        let (status, body) = fetched(ts, path, cookie).await;
        assert_eq!(b["status"][name], json!(status), "{name}: {b}");
        let want = if status == 200 { body } else { Value::Null };
        assert_eq!(b[name], want, "{name}");
    }
    if !list {
        for (name, _) in LIST_FIELDS {
            assert!(b.get(name).is_none(), "{name}: {b}");
            assert!(b["status"].get(name).is_none(), "{name}: {b}");
        }
    }
}

/// The fields `/` alone carries, with their routes.
const LIST_FIELDS: [(&str, &str); 3] = [
    ("artifacts", "/api/artifacts"),
    ("attention", "/api/viewers/me/attention"),
    ("questions", "/api/questions?status=open&limit=200"),
];

#[tokio::test]
async fn a_local_viewer_gets_what_each_route_answers_it() {
    let dist = dist();
    let ts = TestServer::spawn_with_web(dist.path()).await;
    let id = ts.publish("Report", &[("index.html", "<p>x</p>")]).await["artifact"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    ts.thread(&id, 1, "first").await;
    let cookie = format!("clax_viewer={}", ts.local_browser());
    let res = local(&ts, "/", &cookie).await;
    assert_eq!(res.status(), 200);
    assert_eq!(res.headers()["cache-control"], "private, no-cache");
    assert_eq!(res.headers()["vary"], "Cookie");
    assert_eq!(res.headers()["x-frame-options"], "DENY");
    assert!(res.headers().get(SET_COOKIE).is_none(), "no viewer is made");
    let html = res.text().await.unwrap();
    assert!(!html.contains(MARK));
    let b = block(&html).expect("a block");
    assert_eq!(b["v"], 1);
    assert_eq!(b["kind"], "gallery");
    assert_fields_are_the_routes(&ts, &b, &cookie, true).await;
    assert_eq!(b["status"]["hosted"], 404, "a local daemon is not hosted");
    assert_eq!(b["hosted"], Value::Null);
    assert_eq!(b["artifacts"]["artifacts"][0]["id"], json!(id));
    assert!(
        !b["attention"]["artifacts"][&id]["open_in"]
            .as_array()
            .unwrap()
            .is_empty(),
        "its own thread: {b}"
    );
    assert_eq!(
        b["inbox"], false,
        "a viewer who is no person, not the owner"
    );
    for name in ["summary", "questions"] {
        let status = b["status"][name].as_u64().unwrap();
        assert!(
            status == 401 || status == 403,
            "the inbox is refused to a browser without one: {name} {b}"
        );
        assert_eq!(b[name], Value::Null, "{name}");
    }
    assert!(!html.contains(&ts.token));
    assert!(!html.contains(&ts.local_browser()), "never the cookie");
}

#[tokio::test]
async fn the_pages_beside_the_gallery_get_the_headers_fields_and_the_tags_page_its_tags() {
    let dist = dist();
    let ts = TestServer::spawn_with_web(dist.path()).await;
    let cookie = format!("clax_viewer={}", ts.local_browser());
    for path in [
        "/inbox",
        "/tags",
        "/queues",
        "/queues/q1",
        "/queues/q1/t1",
        "/settings",
        "/settings/you",
    ] {
        let res = local(&ts, path, &cookie).await;
        assert_eq!(res.status(), 200, "{path}");
        assert_eq!(
            res.headers()["cache-control"],
            "private, no-cache",
            "{path}"
        );
        let b = block(&res.text().await.unwrap()).expect(path);
        assert_page_fields(&ts, &b, &cookie, false, path == "/tags").await;
    }
}

/// Each of the Inspect page's fields `names` in `b` equals what its route
/// (`paths`, in order) answers `cookie`'s fetch, and the page carries no
/// other Inspect field.
async fn assert_inspect_fields(
    ts: &TestServer,
    b: &Value,
    cookie: &str,
    fields: &[(&str, String)],
) {
    for (name, path) in fields {
        let (status, body) = fetched(ts, path, cookie).await;
        assert_eq!(b["status"][*name], json!(status), "{name}: {b}");
        let want = if status == 200 { body } else { Value::Null };
        assert_eq!(b[*name], want, "{name}");
    }
    for name in [
        "artifact",
        "permissions",
        "collections",
        "docs",
        "runs",
        "run",
    ] {
        if !fields.iter().any(|(n, _)| *n == name) {
            assert!(b.get(name).is_none(), "{name}: {b}");
        }
    }
}

#[tokio::test]
async fn the_inspect_page_carries_what_its_views_routes_answer_this_browser() {
    let dist = dist();
    let ts = TestServer::spawn_with_web(dist.path()).await;
    let id = ts.publish("Totals", &[("index.html", "<p>x</p>")]).await["artifact"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let put = ts
        .authed(
            ts.client
                .put(format!("{}/api/artifacts/{id}/docs/notes/a", ts.base))
                .json(&json!({"data": {"n": 1}, "lww": true})),
        )
        .send()
        .await
        .unwrap();
    assert!(put.status().is_success(), "{}", put.status());
    let a = |p: &str| p.replace("{id}", &id);
    let views: [(&str, Vec<(&str, String)>); 5] = [
        ("", vec![("artifact", a("/api/artifacts/{id}"))]),
        (
            "?tab=declares",
            vec![
                ("artifact", a("/api/artifacts/{id}")),
                ("permissions", a("/api/artifacts/{id}/permissions")),
            ],
        ),
        (
            "?tab=data&c=notes",
            vec![
                ("artifact", a("/api/artifacts/{id}")),
                ("collections", a("/api/artifacts/{id}/docs:collections")),
                (
                    "docs",
                    a("/api/artifacts/{id}/docs?collection=notes&limit=25"),
                ),
            ],
        ),
        (
            "?tab=runs",
            vec![
                ("artifact", a("/api/artifacts/{id}")),
                ("runs", a("/api/bot/runs?artifact={id}")),
            ],
        ),
        (
            "?file=index.html",
            vec![("artifact", a("/api/artifacts/{id}"))],
        ),
    ];
    // The owner's proven load reads every part; another viewer's, what
    // its own routes give it (the owner's parts refused).
    let bea = ts.viewer(Some("Bea")).await;
    for cookie in [ts.owner_cookie(), format!("clax_viewer={}", bea.cookie)] {
        for (q, fields) in &views {
            let path = format!("/inspect/{id}{q}");
            let res = local(&ts, &path, &cookie).await;
            assert_eq!(res.status(), 200, "{path}");
            assert_eq!(res.headers()["cache-control"], "private, no-cache");
            let b = block(&res.text().await.unwrap()).expect(&path);
            assert_page_fields(&ts, &b, &cookie, false, false).await;
            assert_inspect_fields(&ts, &b, &cookie, fields).await;
        }
    }
    // The owner's browser session reads the clax itself; a part whose route
    // wants the shell's token (the documents) is refused to the load, and
    // the page asks it again with its token (`Seeds` in
    // web/shell/src/inspect/api.ts takes only answers that read).
    let owner = block(
        &local(
            &ts,
            &format!("/inspect/{id}?tab=data&c=notes"),
            &ts.owner_cookie(),
        )
        .await
        .text()
        .await
        .unwrap(),
    )
    .unwrap();
    assert_eq!(owner["artifact"]["artifact"]["title"], "Totals", "{owner}");
    let viewer = block(
        &local(
            &ts,
            &format!("/inspect/{id}?tab=data"),
            &format!("clax_viewer={}", bea.cookie),
        )
        .await
        .text()
        .await
        .unwrap(),
    )
    .unwrap();
    assert!(
        matches!(
            viewer["status"]["collections"].as_u64(),
            Some(401 | 403 | 404)
        ),
        "refused to a viewer: {viewer}"
    );
    // A clax that is not there: its refusal, and nothing more of it.
    let gone = "0000000000zz";
    let b = block(
        &local(&ts, &format!("/inspect/{gone}"), &ts.owner_cookie())
            .await
            .text()
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(b["status"]["artifact"], 404, "{b}");
    assert_eq!(b["artifact"], Value::Null);
    // An address that names no clax asks nothing of one.
    let b = block(
        &local(&ts, "/inspect/nope", &ts.owner_cookie())
            .await
            .text()
            .await
            .unwrap(),
    )
    .unwrap();
    assert_inspect_fields(&ts, &b, &ts.owner_cookie(), &[]).await;
}

#[tokio::test]
async fn another_viewer_gets_its_own_answers_and_none_of_the_firsts() {
    let dist = dist();
    let ts = TestServer::spawn_with_web(dist.path()).await;
    let id = ts.publish("Report", &[("index.html", "<p>x</p>")]).await["artifact"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    // The local browser's thread: its attention, not Bea's.
    ts.thread(&id, 1, "first").await;
    let bea = ts.viewer(Some("Bea")).await;
    let cookie = format!("clax_viewer={}", bea.cookie);
    let html = local(&ts, "/", &cookie).await.text().await.unwrap();
    let b = block(&html).unwrap();
    assert_fields_are_the_routes(&ts, &b, &cookie, true).await;
    assert_eq!(b["viewer"]["viewer"]["display_name"], "Bea");
    assert_eq!(b["viewer"]["viewer"]["public_id"], json!(bea.public_id));
    let opened = &b["attention"]["artifacts"][&id]["open_in"];
    assert!(
        opened.is_null() || opened.as_array().unwrap().is_empty(),
        "another viewer's open thread: {b}"
    );
    assert_eq!(b["feedback"]["enabled"], false, "a viewer files no reports");
    assert!(b["feedback"].get("user").is_none());
    assert_eq!(b["inbox"], false);
}

#[tokio::test]
async fn a_connected_persons_browser_has_an_inbox_and_a_revoked_ones_has_none() {
    let dist = dist();
    let ts = TestServer::spawn_with_web(dist.path()).await;
    let p = ts.person("Cy").await;
    let cookie = format!("clax_viewer={}", p.cookie);
    let b = block(&local(&ts, "/inbox", &cookie).await.text().await.unwrap()).unwrap();
    assert_eq!(b["viewer"]["viewer"]["person"], true, "{b}");
    assert_eq!(b["inbox"], true);
    let conn = rusqlite::Connection::open(ts.home.db_path()).unwrap();
    conn.execute(
        "UPDATE viewers SET person_revoked_at = '2026-01-01T00:00:00Z' WHERE public_id = ?1",
        [&p.public_id],
    )
    .unwrap();
    let res = local(&ts, "/inbox", &cookie).await;
    assert_eq!(res.status(), 200);
    let b = block(&res.text().await.unwrap()).unwrap();
    assert_eq!(b["inbox"], false, "{b}");
}

#[tokio::test]
async fn a_local_owners_navigation_gets_no_block_and_a_proven_load_never_the_token() {
    let dist = dist();
    let ts = TestServer::spawn_with_web(dist.path()).await;
    ts.publish("Secret plans", &[("index.html", "<p>x</p>")])
        .await;
    // A navigation: the owner cookie without its proof.
    let res = reqwest::Client::new()
        .get(format!("{}/", ts.base))
        .header("accept", "text/html")
        .header(COOKIE, ts.owner_cookie())
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    assert_eq!(res.headers()["cache-control"], "private, no-cache");
    let html = res.text().await.unwrap();
    assert!(block(&html).is_none(), "no block: {html}");
    assert!(!html.contains(MARK) && !html.contains("Secret plans"));
    // Pre-warm `/_app/feedback/config` before the gallery block is built: on a
    // local daemon's first request it creates `clax-feedback`, which races
    // `GET /api/viewers/me`'s `queues.member` count inside `gallery::assemble`.
    let (status, cfg) = fetched(&ts, "/_app/feedback/config", &ts.owner_cookie()).await;
    assert_eq!((status, &cfg["enabled"]), (200, &json!(true)), "{cfg}");
    // A load that names the proof (the in-process app's, or a test's).
    let html = local(&ts, "/", &ts.owner_cookie())
        .await
        .text()
        .await
        .unwrap();
    let b = block(&html).unwrap();
    assert_eq!(b["viewer"]["viewer"]["owner"], true, "{b}");
    assert_eq!(b["feedback"]["enabled"], true, "{b}");
    assert_eq!(b["inbox"], true, "the owner's browser");
    assert_eq!(b["artifacts"]["artifacts"][0]["title"], "Secret plans");
    assert_fields_are_the_routes(&ts, &b, &ts.owner_cookie(), true).await;
    assert!(!html.contains(&ts.token), "the token never enters the page");
    assert!(b.get("token").is_none());
}

#[tokio::test]
async fn the_owners_pages_carry_the_inbox_summary_and_the_gallery_its_open_questions() {
    let dist = dist();
    let ts = TestServer::spawn_with_web(dist.path()).await;
    let sid = ts.register_session("claude", "h1").await["id"]
        .as_str()
        .unwrap()
        .to_string();
    let asked = ts
        .authed(
            ts.client
                .post(format!("{}/api/sessions/{sid}/questions", ts.base))
                .json(
                    &json!({"source": "ask", "questions": [{"question": "Which?",
                    "header": "Pick", "options": [{"label": "A"}, {"label": "B"}]}]}),
                ),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(asked.status(), 201);
    let qid = asked.json::<Value>().await.unwrap()["question"]["id"].clone();
    let cookie = ts.owner_cookie();
    let (status, cfg) = fetched(&ts, "/_app/feedback/config", &cookie).await;
    assert_eq!((status, &cfg["enabled"]), (200, &json!(true)), "{cfg}");
    let b = block(&local(&ts, "/", &cookie).await.text().await.unwrap()).unwrap();
    assert_eq!(b["feedback"]["enabled"], true, "{b}");
    assert_fields_are_the_routes(&ts, &b, &cookie, true).await;
    assert_eq!(b["summary"]["unread"], 1, "{b}");
    assert_eq!(b["summary"]["questions"][0]["id"], qid);
    assert_eq!(b["questions"]["questions"][0]["id"], qid);
    assert_eq!(b["questions"]["open"], 1);
    // The pages beside the gallery carry the summary (Inbox's count) alone.
    let b = block(&local(&ts, "/inbox", &cookie).await.text().await.unwrap()).unwrap();
    assert_fields_are_the_routes(&ts, &b, &cookie, false).await;
    assert_eq!(b["summary"]["unread"], 1, "{b}");
}

#[tokio::test]
async fn a_host_the_api_refuses_or_another_sites_load_gets_no_block() {
    let dist = dist();
    let ts = TestServer::spawn_with_web(dist.path()).await;
    ts.publish("Secret plans", &[("index.html", "<p>x</p>")])
        .await;
    let v = ts.viewer(Some("Ada")).await;
    let cookie = format!("clax_viewer={}", v.cookie);
    let port = ts.addr.port();
    for host in [
        format!("evil.example:{port}"),
        format!("localhost.evil.example:{port}"),
    ] {
        let res = ts
            .client
            .get(format!("{}/", ts.base))
            .header(HOST, &host)
            .header(COOKIE, &cookie)
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), 200, "{host}");
        let html = res.text().await.unwrap();
        assert!(block(&html).is_none(), "{host}");
        assert!(
            !html.contains("Ada") && !html.contains("Secret plans"),
            "{host}"
        );
    }
    for site in ["cross-site", "same-site"] {
        let res = ts
            .client
            .get(format!("{}/", ts.base))
            .header(COOKIE, &cookie)
            .header("sec-fetch-site", site)
            .header("sec-fetch-mode", "navigate")
            .send()
            .await
            .unwrap();
        let html = res.text().await.unwrap();
        assert!(block(&html).is_none(), "{site}");
        assert!(!html.contains("Ada"), "{site}");
    }
    // A load the user started (typed, bookmarked) or one of the shell's links.
    for site in ["none", "same-origin"] {
        let res = ts
            .client
            .get(format!("{}/", ts.base))
            .header(COOKIE, &cookie)
            .header("sec-fetch-site", site)
            .header("sec-fetch-mode", "navigate")
            .header("sec-fetch-dest", "document")
            .send()
            .await
            .unwrap();
        let b = block(&res.text().await.unwrap()).expect(site);
        assert_eq!(b["viewer"]["viewer"]["display_name"], "Ada", "{site}");
        assert_eq!(b["status"]["viewer"], 200, "{site}");
    }
}

/// A link to a page of Clax's opens it wherever the link was: a tab another
/// site's page opened keeps that site as its initiator through every
/// reload, so it would be refused for as long as it lived.
#[tokio::test]
async fn a_page_another_sites_link_opens_is_the_page_a_typed_address_opens() {
    let dist = dist();
    let ts = TestServer::spawn_with_web(dist.path()).await;
    let made = ts
        .publish("Secret plans", &[("index.html", "<p>x</p>")])
        .await;
    let page = format!("/a/{}", made["artifact"]["id"].as_str().unwrap());
    let cookie = ts.owner_cookie();
    let load = async |path: &str, method: reqwest::Method, site: &str, dest: &str| {
        ts.client
            .request(method, format!("{}{path}", ts.base))
            .header("accept", "text/html")
            .header(COOKIE, &cookie)
            .header("sec-fetch-site", site)
            .header("sec-fetch-mode", "navigate")
            .header("sec-fetch-dest", dest)
            .send()
            .await
            .unwrap()
    };
    let get = reqwest::Method::GET;
    let typed = load(&page, get.clone(), "none", "document").await;
    assert_eq!(typed.status(), 200);
    for path in ["/", page.as_str()] {
        for site in ["cross-site", "same-site"] {
            let res = load(path, get.clone(), site, "document").await;
            assert_eq!(res.status(), 200, "{path} from {site}");
            let html = res.text().await.unwrap();
            // The app's own page: what it shows, its own requests fetch.
            assert!(!html.contains("Secret plans"), "{path} from {site}: {html}");
            assert!(
                block(&html).is_none(),
                "{path} from {site}: {:?}",
                block(&html)
            );
        }
    }
    // The session is no credential for any of these: each answer is the
    // app's own page, the same for everyone, with nothing of the owner's.
    // A frame's load gets it too, and cannot show it (`X-Frame-Options`).
    let framed = load(&page, get.clone(), "cross-site", "iframe").await;
    assert_eq!(framed.status(), 200);
    assert_eq!(framed.headers()["x-frame-options"], "DENY");
    assert!(block(&framed.text().await.unwrap()).is_none());
    // A request that names another origin is no session's, whatever
    // cookie it carries: the API refuses it.
    let res = ts
        .client
        .get(format!("{}/api/artifacts", ts.base))
        .header(COOKIE, &cookie)
        .header("origin", "http://evil.example")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 401);
    // With no cookie at all the answer is the same page: it is anyone's,
    // and holds nothing. The API still refuses.
    let none = |path: &str| {
        ts.client
            .get(format!("{}{path}", ts.base))
            .header("accept", "text/html")
            .header("sec-fetch-site", "cross-site")
            .header("sec-fetch-mode", "navigate")
            .header("sec-fetch-dest", "document")
            .send()
    };
    let res = none(&page).await.unwrap();
    assert_eq!(res.status(), 200);
    let html = res.text().await.unwrap();
    assert!(
        !html.contains("Secret plans") && block(&html).is_none(),
        "{html}"
    );
    assert_eq!(none("/api/artifacts").await.unwrap().status(), 401);
    // An address that is no page of the shell's has no page to give.
    assert_eq!(none("/no/such/page").await.unwrap().status(), 401);
}

#[tokio::test]
async fn hostile_titles_stay_data_and_the_etag_covers_the_block() {
    let dist = dist();
    let ts = TestServer::spawn_with_web(dist.path()).await;
    let title = "</script><!--clax:boot--><script>alert(1)</script>&amp;\u{2028}";
    ts.publish(title, &[("index.html", "<p>x</p>")]).await;
    let cookie = format!("clax_viewer={}", ts.local_browser());
    let res = local(&ts, "/", &cookie).await;
    let tag = res.headers()["etag"].to_str().unwrap().to_string();
    let html = res.text().await.unwrap();
    assert_eq!(html.matches("<script").count(), 1, "{html}");
    assert!(!html.contains(MARK));
    let b = block(&html).unwrap();
    assert_eq!(b["artifacts"]["artifacts"][0]["title"], title);
    let again = ts
        .client
        .get(format!("{}/", ts.base))
        .header(COOKIE, &cookie)
        .header("if-none-match", &tag)
        .send()
        .await
        .unwrap();
    assert_eq!(again.status(), 304);
    assert_eq!(again.headers()["cache-control"], "private, no-cache");
    assert_eq!(again.headers()["vary"], "Cookie");
    // Another viewer's page is other bytes: never a 304 for these.
    let other = ts.viewer(None).await;
    let res = ts
        .client
        .get(format!("{}/", ts.base))
        .header(COOKIE, format!("clax_viewer={}", other.cookie))
        .header("if-none-match", &tag)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    // A change to what a route answers is a change to the page.
    ts.publish("Another", &[("index.html", "<p>y</p>")]).await;
    let after = ts
        .client
        .get(format!("{}/", ts.base))
        .header(COOKIE, &cookie)
        .header("if-none-match", &tag)
        .send()
        .await
        .unwrap();
    assert_eq!(after.status(), 200);
}

#[tokio::test]
async fn a_slow_route_leaves_its_field_to_the_shell() {
    let dist = dist();
    let web = web(&dist);
    let ts = TestServer::spawn_with(move |s| {
        s.web = web;
        s.request_timeout = std::time::Duration::from_millis(200);
    })
    .await;
    let cookie = format!("clax_viewer={}", ts.local_browser());
    // Every route the page asks holds its answer past the API's timeout
    // (the test daemon's delay header goes with the page's own headers).
    let res = ts
        .client
        .get(format!("{}/", ts.base))
        .header(COOKIE, &cookie)
        .header("x-clax-test-delay-ms", "60000")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    let b = block(&res.text().await.unwrap()).unwrap();
    for f in ["viewer", "feedback", "artifacts", "attention"] {
        assert_eq!(b[f], Value::Null, "{f}: {b}");
        assert!(b["status"].get(f).is_none(), "{f}: {b}");
    }
    assert_eq!(b["inbox"], Value::Null, "not known");
}

#[tokio::test]
async fn a_route_slower_than_the_pages_budget_leaves_only_its_field_to_the_shell() {
    let dist = dist();
    let web = web(&dist);
    // The API's own timeout is longer than the slow routes' delay: only the
    // page's budget leaves their fields out.
    let ts = TestServer::spawn_with(move |s| {
        s.web = web;
        s.request_timeout = std::time::Duration::from_secs(120);
        s.gallery_boot_budget = std::time::Duration::from_millis(200);
    })
    .await;
    let cookie = format!("clax_viewer={}", ts.local_browser());
    // The gallery's list and the token route hold their answers; the
    // test daemon's delay headers go with the page's own headers.
    let res = ts
        .client
        .get(format!("{}/", ts.base))
        .header(COOKIE, &cookie)
        .header("x-clax-test-delay-ms", "60000")
        .header("x-clax-test-delay-path", "/api/artifacts")
        .header("x-clax-test-delay-path", "/api/token")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    let b = block(&res.text().await.unwrap()).unwrap();
    assert_eq!(b["artifacts"], Value::Null, "{b}");
    assert!(b["status"].get("artifacts").is_none(), "{b}");
    assert_eq!(
        b["inbox"],
        Value::Null,
        "the token route did not answer, and the viewer is no person: {b}"
    );
    // Whether the other routes answered within 200 ms depends on the
    // machine's load (the unit tests in `shell::gallery` pin that on paused
    // time); each one that did is its route's answer.
    let mut fields = vec![
        ("viewer", "/api/viewers/me"),
        ("hosted", "/api/hosted/me"),
        ("feedback", "/_app/feedback/config"),
        ("bot", "/api/me/bot"),
        ("summary", "/api/inbox/summary"),
    ];
    fields.extend(&LIST_FIELDS[1..]);
    for (name, path) in fields {
        if b["status"].get(name).is_none() {
            assert_eq!(b[name], Value::Null, "{name}: {b}");
            continue;
        }
        let (status, body) = fetched(&ts, path, &cookie).await;
        assert_eq!(b["status"][name], json!(status), "{name}: {b}");
        assert_eq!(
            b[name],
            if status == 200 { body } else { Value::Null },
            "{name}"
        );
    }
}

/// A hosted daemon on a stopped clock serving `dist`.
async fn hosted(dist: &tempfile::TempDir) -> TestServer {
    let clock = Arc::new(ManualClock::at("2026-10-12T10:00:00Z"));
    let web = web(dist);
    TestServer::spawn_hosted_with(clock, Some(SECRET), move |s| s.web = web).await
}

/// A request to the hosted daemon from the browser holding `session`,
/// at the public host.
fn at(
    ts: &TestServer,
    method: reqwest::Method,
    path: &str,
    session: Option<&str>,
) -> reqwest::RequestBuilder {
    let mut r = ts
        .client
        .request(method.clone(), format!("{}{path}", ts.base))
        .header(HOST, format!("localhost:{}", ts.addr.port()));
    if method != reqwest::Method::GET {
        r = r.header(ORIGIN, format!("http://localhost:{}", ts.addr.port()));
    }
    if let Some(c) = session {
        r = r.header(COOKIE, format!("clax_session={c}"));
    }
    r
}

/// The session cookie a sign-in route's answer sets.
async fn signed_in(res: reqwest::Response) -> String {
    assert_eq!(res.status(), 200);
    let c = res.headers()[SET_COOKIE].to_str().unwrap().to_string();
    c.strip_prefix("clax_session=")
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string()
}

/// The owner's session, through setup, and a member's (their own space
/// alone), through an invite.
async fn owner_and_member(ts: &TestServer) -> (String, String) {
    let owner = signed_in(
        at(ts, reqwest::Method::POST, "/api/hosted/setup", None)
            .json(&json!({"secret": SECRET, "name": "Ada"}))
            .send()
            .await
            .unwrap(),
    )
    .await;
    let invite: Value = at(
        ts,
        reqwest::Method::POST,
        "/api/people/invites",
        Some(&owner),
    )
    .json(&json!({"name": "Mia"}))
    .send()
    .await
    .unwrap()
    .json()
    .await
    .unwrap();
    let code = invite["invite"]["url"]
        .as_str()
        .unwrap()
        .rsplit('/')
        .next()
        .unwrap()
        .to_string();
    let member = signed_in(
        at(
            ts,
            reqwest::Method::POST,
            &format!("/api/hosted/invites/{code}/accept"),
            None,
        )
        .json(&json!({}))
        .send()
        .await
        .unwrap(),
    )
    .await;
    (owner, member)
}

/// `path`'s block for the browser holding `session`, and the answers its
/// routes give that browser's own fetches, field by field.
async fn hosted_block(ts: &TestServer, path: &str, session: &str) -> (Value, String) {
    let res = at(ts, reqwest::Method::GET, path, Some(session))
        .header("accept", "text/html")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200, "{path}");
    assert_eq!(res.headers()["cache-control"], "private, no-cache");
    assert_eq!(res.headers()["vary"], "Cookie");
    let html = res.text().await.unwrap();
    (block(&html).expect("a block"), html)
}

async fn hosted_fields(ts: &TestServer, b: &Value, session: &str) {
    for (name, path) in [
        ("viewer", "/api/viewers/me"),
        ("hosted", "/api/hosted/me"),
        ("feedback", "/_app/feedback/config"),
        ("bot", "/api/me/bot"),
        ("artifacts", "/api/artifacts"),
        ("attention", "/api/viewers/me/attention"),
        ("summary", "/api/inbox/summary"),
        ("questions", "/api/questions?status=open&limit=200"),
    ] {
        let r = at(ts, reqwest::Method::GET, path, Some(session))
            .send()
            .await
            .unwrap();
        let status = r.status().as_u16();
        let body: Value = r.json().await.unwrap_or(Value::Null);
        assert_eq!(b["status"][name], json!(status), "{name}: {b}");
        assert_eq!(
            b[name],
            if status == 200 { body } else { Value::Null },
            "{name}"
        );
    }
}

#[tokio::test]
async fn a_hosted_member_gets_their_reach_and_the_owner_theirs() {
    let dist = dist();
    let ts = hosted(&dist).await;
    let (owner, member) = owner_and_member(&ts).await;
    let id = ts
        .publish("The owner's plans", &[("index.html", "<p>x</p>")])
        .await["artifact"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    // The feedback config makes the owner's own feedback queue on its first
    // ask, which `GET /api/viewers/me` counts in `queues.member`: asked
    // first, the block and the route after it count the same queues.
    at(
        &ts,
        reqwest::Method::GET,
        "/_app/feedback/config",
        Some(&owner),
    )
    .send()
    .await
    .unwrap();

    let (b, html) = hosted_block(&ts, "/", &owner).await;
    hosted_fields(&ts, &b, &owner).await;
    assert_eq!(b["hosted"]["signed_in"], true);
    assert_eq!(b["status"]["hosted"], 200);
    assert_eq!(b["inbox"], true, "the owner's browser");
    assert_eq!(b["artifacts"]["artifacts"][0]["id"], json!(id));
    assert!(!html.contains(&ts.token) && !html.contains(&owner));
    assert!(!html.contains("cxo_"), "no shell token");

    let (b, html) = hosted_block(&ts, "/", &member).await;
    hosted_fields(&ts, &b, &member).await;
    assert_eq!(b["hosted"]["signed_in"], true, "{b}");
    assert_eq!(b["viewer"]["viewer"]["display_name"], "Mia", "{b}");
    assert!(
        b["artifacts"]["artifacts"].as_array().unwrap().is_empty(),
        "the owner's artifact is out of a member's reach: {b}"
    );
    assert!(!html.contains("The owner's plans") && !html.contains(&id));
    assert!(!html.contains(&member), "never the session cookie");
    assert_eq!(b["inbox"], true, "a connected person's browser");

    let (b, _) = hosted_block(&ts, "/settings/you", &member).await;
    assert!(b.get("artifacts").is_none());
}

#[tokio::test]
async fn a_hosted_visitor_with_no_session_is_sent_to_sign_in_with_no_gallery_block() {
    let dist = dist();
    let ts = hosted(&dist).await;
    owner_and_member(&ts).await;
    let unfollowed = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let res = unfollowed
        .get(format!("{}/", ts.base))
        .header(HOST, format!("localhost:{}", ts.addr.port()))
        .header("accept", "text/html")
        .send()
        .await
        .unwrap();
    assert!(res.status().is_redirection(), "{}", res.status());
    assert!(!res.text().await.unwrap().contains(OPEN));
    // The sign-in page carries its own block (`shell::signin`), no gallery's.
    let res = at(&ts, reqwest::Method::GET, "/signin", None)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    let html = res.text().await.unwrap();
    assert!(!html.contains(MARK));
    assert_eq!(block(&html).expect("the sign-in block")["kind"], "signin");
}

/// Each of the artifact page's `deciders` (`clax_server::shell::boot::deciders`)
/// equals its route's answer to `fetch` (the browser's own request).
async fn assert_deciders_are_the_routes<F, Fut>(d: &Value, id: &str, fetch: F)
where
    F: Fn(String) -> Fut,
    Fut: std::future::Future<Output = (u16, Value)>,
{
    for (name, path) in [
        ("feedback", "/_app/feedback/config".to_string()),
        ("bot", "/api/me/bot".to_string()),
        ("hosted", "/api/hosted/me".to_string()),
        ("summary", "/api/inbox/summary".to_string()),
        (
            "questions",
            "/api/questions?status=open&limit=200".to_string(),
        ),
        ("clone", format!("/api/artifacts/{id}/git-token")),
        ("runs", format!("/api/bot/runs?artifact={id}")),
    ] {
        let (status, body) = fetch(path).await;
        assert_eq!(d["status"][name], json!(status), "{name}: {d}");
        assert_eq!(
            d[name],
            if status == 200 { body } else { Value::Null },
            "{name}"
        );
    }
}

#[tokio::test]
async fn the_artifact_page_carries_what_decides_its_controls_as_their_routes_answer() {
    let dist = dist();
    let ts = TestServer::spawn_with_web(dist.path()).await;
    let id = ts.publish("Report", &[("index.html", "<p>x</p>")]).await["artifact"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let cookie = format!("clax_viewer={}", ts.local_browser());
    let res = local(&ts, &format!("/a/{id}"), &cookie).await;
    assert_eq!(res.status(), 200);
    let b = block(&res.text().await.unwrap()).expect("a block");
    let d = &b["deciders"];
    let (ts_, cookie_) = (&ts, &cookie);
    assert_deciders_are_the_routes(d, &id, |p| async move { fetched(ts_, &p, cookie_).await })
        .await;
    assert_eq!(d["status"]["hosted"], 404, "a local daemon is not hosted");
    assert_eq!(d["inbox"], false, "a LAN viewer has no inbox");
    assert_eq!(d["owner"], false, "nor the owner's token");
    // A local daemon shares nothing: its Share is a hosted Clax's.
    assert_eq!(b["artifact"]["artifact"]["may_share"], false);
    let (_, api) = fetched(&ts, &format!("/api/artifacts/{id}"), &cookie).await;
    assert_eq!(api["artifact"]["may_share"], false);

    // Another site's load gets no block: neither the store's data nor the
    // routes' answers (`shell::gallery::answers_as_shell`).
    let res = ts
        .client
        .get(format!("{}/a/{id}", ts.base))
        .header("accept", "text/html")
        .header(COOKIE, &cookie)
        .header("sec-fetch-site", "cross-site")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    let html = res.text().await.unwrap();
    assert!(block(&html).is_none(), "{html}");
}

#[tokio::test]
async fn a_hosted_artifact_page_says_who_may_share_it_and_carries_its_deciders() {
    let dist = dist();
    let ts = hosted(&dist).await;
    let (owner, member) = owner_and_member(&ts).await;
    let id = ts
        .publish("The owner's plans", &[("index.html", "<p>x</p>")])
        .await["artifact"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let get = |session: String| {
        let ts = &ts;
        move |p: String| {
            let s = session.clone();
            async move {
                let r = at(ts, reqwest::Method::GET, &p, Some(&s))
                    .send()
                    .await
                    .unwrap();
                let status = r.status().as_u16();
                (status, r.json().await.unwrap_or(Value::Null))
            }
        }
    };
    let (b, html) = hosted_block(&ts, &format!("/a/{id}"), &owner).await;
    let d = &b["deciders"];
    assert_deciders_are_the_routes(d, &id, get(owner.clone())).await;
    assert_eq!(d["inbox"], true, "the owner's browser");
    assert_eq!(d["owner"], true, "it holds the owner's token");
    assert!(!html.contains("cxo_"), "no shell token");
    // The owner may share it, as its sharing route says.
    let (status, sharing) = get(owner.clone())(format!("/api/hosted/artifacts/{id}/sharing")).await;
    assert_eq!((status, &sharing["can_share"]), (200, &json!(true)));
    assert_eq!(b["artifact"]["artifact"]["may_share"], true);
    let (_, api) = get(owner.clone())(format!("/api/artifacts/{id}")).await;
    assert_eq!(api["artifact"]["may_share"], true);

    // A member it is shared with may read it but not share it.
    let shared = at(
        &ts,
        reqwest::Method::PUT,
        &format!("/api/hosted/artifacts/{id}/shares"),
        Some(&owner),
    )
    .json(&json!({"person": member_id(&ts, &member).await, "access": "viewer"}))
    .send()
    .await
    .unwrap();
    assert!(shared.status().is_success(), "{}", shared.status());
    let (b, _) = hosted_block(&ts, &format!("/a/{id}"), &member).await;
    let d = &b["deciders"];
    assert_deciders_are_the_routes(d, &id, get(member.clone())).await;
    assert_eq!(d["owner"], false, "a member's browser holds no token");
    assert_eq!(d["inbox"], true, "a connected person's browser");
    let (_, sharing) = get(member.clone())(format!("/api/hosted/artifacts/{id}/sharing")).await;
    assert_eq!(sharing["can_share"], false);
    assert_eq!(b["artifact"]["artifact"]["may_share"], false);
    let (_, api) = get(member.clone())(format!("/api/artifacts/{id}")).await;
    assert_eq!(api["artifact"]["may_share"], false);
    // The daemon's token speaks for no browser: it shares nothing here.
    let api: Value = ts
        .client
        .get(format!("{}/api/artifacts/{id}", ts.base))
        .header(HOST, format!("localhost:{}", ts.addr.port()))
        .bearer_auth(&ts.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(api["artifact"]["may_share"], false, "{api}");
}

/// The public ID of the person signed in as `session`.
async fn member_id(ts: &TestServer, session: &str) -> String {
    let me: Value = at(ts, reqwest::Method::GET, "/api/viewers/me", Some(session))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    me["viewer"]["public_id"].as_str().unwrap().to_string()
}

#[tokio::test]
async fn the_pages_that_moved_into_settings_are_sent_there_before_any_shell() {
    let ts = TestServer::spawn().await;
    let cookie = format!("clax_viewer={}", ts.local_browser());
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    for (from, to) in [
        ("/people", "/settings/people"),
        ("/people?invite", "/settings/people?invite="),
        ("/admin", "/settings/roles"),
        ("/admin?tab=pricing", "/settings/pricing"),
        ("/me", "/settings/claxbot"),
        ("/audit", "/settings/audit"),
    ] {
        let res = client
            .get(format!("{}{from}", ts.base))
            .header("accept", "text/html")
            .header(COOKIE, &cookie)
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), 308, "{from}");
        assert_eq!(res.headers()["location"], to, "{from}");
        // A load with no credential (a local owner's navigation, before the
        // shell adds its proof) is sent there too, in place of the app's page.
        let res = client
            .get(format!("{}{from}", ts.base))
            .header("accept", "text/html")
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), 308, "{from} with no credential");
        assert_eq!(res.headers()["location"], to, "{from} with no credential");
    }
}
