//! Each artifact's site host (`<id>.localhost:<port>` on a local daemon)
//! serves the current version at its root and Clax's own paths under
//! `/_clax/`; the public host serves no content.
use clax_testkit::TestServer;
use serde_json::{Value, json};

/// A new version of `id` from `index.html` alone; its number.
async fn republish(ts: &TestServer, id: &str, if_version: u32, files: Value) -> reqwest::Response {
    ts.post_json(
        &format!("/api/artifacts/{id}/versions"),
        json!({"if_version": if_version, "files": files}),
    )
    .await
}

/// Uploads a PNG asset to `id`; the upload's answer.
async fn upload(ts: &TestServer, id: &str) -> Value {
    let part = reqwest::multipart::Part::bytes(vec![137, 80, 78, 71])
        .file_name("logo.png")
        .mime_str("image/png")
        .unwrap();
    let res = ts
        .authed(
            ts.client
                .post(format!("{}/api/artifacts/{id}/assets", ts.base))
                .multipart(reqwest::multipart::Form::new().part("file", part)),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 201);
    res.json().await.unwrap()
}

/// Marks `id` as an artifact made before site hosts (migration 42's mark).
fn make_legacy(ts: &TestServer, id: &str) {
    rusqlite::Connection::open(ts.home.db_path())
        .unwrap()
        .execute("UPDATE artifacts SET legacy_paths = 1 WHERE id = ?1", [id])
        .unwrap();
}

fn id_of(created: &Value) -> String {
    created["artifact"]["id"].as_str().unwrap().to_string()
}

async fn assert_site_404(ts: &TestServer, id: &str, path: &str) {
    let res = ts.site_get(id, path).await;
    assert_eq!(res.status(), 404, "{path}");
    assert_eq!(res.headers()["referrer-policy"], "no-referrer", "{path}");
}

#[tokio::test]
async fn the_root_serves_the_current_version() {
    let ts = TestServer::spawn().await;
    let id = id_of(
        &ts.publish("S", &[("index.html", "<p>one"), ("a.css", "p{}")])
            .await,
    );
    let res = republish(
        &ts,
        &id,
        1,
        json!({"index.html": {"content": "<p>two", "encoding": "utf8"}, "a.css": {"content": "b{}", "encoding": "utf8"}}),
    )
    .await;
    assert_eq!(res.status(), 201);
    let res = ts.site_get(&id, "/").await;
    assert_eq!(res.status(), 200);
    assert_eq!(res.headers()["cache-control"], "private, no-cache");
    assert_eq!(res.headers()["referrer-policy"], "no-referrer");
    let etag = res.headers()["etag"].to_str().unwrap().to_string();
    let html = res.text().await.unwrap();
    assert!(html.contains("<p>two"), "{html}");
    assert!(html.contains("data-version=\"2\""), "{html}");
    // A supporting file of the current version is revalidated too: its
    // bytes change with the next version.
    let res = ts.site_get(&id, "/a.css").await;
    assert_eq!(res.status(), 200);
    assert_eq!(res.headers()["cache-control"], "private, no-cache");
    assert!(res.headers().contains_key("etag"));
    assert_eq!(res.text().await.unwrap(), "b{}");
    let res = ts
        .client
        .get(format!("{}/", ts.base))
        .header("host", ts.site_host(&id))
        .header("cookie", ts.site_cookie(&id).await)
        .header("if-none-match", &etag)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 304);
    assert_site_404(&ts, &id, "/missing.html").await;
}

#[tokio::test]
async fn an_older_version_is_served_under_clax_v() {
    let ts = TestServer::spawn().await;
    let id = id_of(
        &ts.publish("S", &[("index.html", "<p>one"), ("a.css", "p{}")])
            .await,
    );
    let res = republish(
        &ts,
        &id,
        1,
        json!({"index.html": {"content": "<p>two", "encoding": "utf8"}}),
    )
    .await;
    assert_eq!(res.status(), 201);
    let res = ts.site_get(&id, "/_clax/v/1/").await;
    assert_eq!(res.status(), 200);
    assert_eq!(res.headers()["referrer-policy"], "no-referrer");
    assert!(res.text().await.unwrap().contains("<p>one"));
    let res = ts.site_get(&id, "/_clax/v/1/a.css").await;
    assert_eq!(res.status(), 200);
    assert_eq!(
        res.headers()["cache-control"],
        "private, max-age=31536000, immutable"
    );
    assert_eq!(res.text().await.unwrap(), "p{}");
    assert!(
        ts.site_get(&id, "/_clax/v/2/")
            .await
            .text()
            .await
            .unwrap()
            .contains("<p>two")
    );
    assert_site_404(&ts, &id, "/_clax/v/3/").await;
}

#[tokio::test]
async fn latest_names_the_current_version_and_is_revalidated() {
    let ts = TestServer::spawn().await;
    let id = id_of(
        &ts.publish("S", &[("index.html", "<p>one"), ("a.css", "p{}")])
            .await,
    );
    let res = republish(
        &ts,
        &id,
        1,
        json!({"index.html": {"content": "<p>two", "encoding": "utf8"}, "a.css": {"content": "b{}", "encoding": "utf8"}}),
    )
    .await;
    assert_eq!(res.status(), 201);
    // The bare form gains its slash, so the page's relative paths resolve
    // under latest/.
    let res = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap()
        .get(format!("{}/_clax/v/latest", ts.base))
        .header("host", ts.site_host(&id))
        .header("cookie", ts.site_cookie(&id).await)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 308);
    assert_eq!(res.headers()["location"], "latest/");
    // The current version's page, as the root serves it.
    let res = ts.site_get(&id, "/_clax/v/latest/").await;
    assert_eq!(res.status(), 200);
    assert_eq!(res.headers()["cache-control"], "private, no-cache");
    let html = res.text().await.unwrap();
    assert!(html.contains("<p>two"), "{html}");
    assert!(html.contains("data-version=\"2\""), "{html}");
    // A relative file under latest/ is the current version's, revalidated
    // (it changes with the next version), never immutable.
    let res = ts.site_get(&id, "/_clax/v/latest/a.css").await;
    assert_eq!(res.status(), 200);
    assert_eq!(res.headers()["cache-control"], "private, no-cache");
    assert!(res.headers().contains_key("etag"));
    assert_eq!(res.text().await.unwrap(), "b{}");
    // A numbered version stays immutable.
    let res = ts.site_get(&id, "/_clax/v/2/a.css").await;
    assert_eq!(
        res.headers()["cache-control"],
        "private, max-age=31536000, immutable"
    );
    // The next version is what latest serves from then on.
    let res = republish(
        &ts,
        &id,
        2,
        json!({"index.html": {"content": "<p>three", "encoding": "utf8"}, "a.css": {"content": "c{}", "encoding": "utf8"}}),
    )
    .await;
    assert_eq!(res.status(), 201);
    let res = ts.site_get(&id, "/_clax/v/latest/a.css").await;
    assert_eq!(res.text().await.unwrap(), "c{}");
    assert_site_404(&ts, &id, "/_clax/v/latest/missing.css").await;
    // latest has one spelling.
    for path in [
        "/_clax/v/Latest/",
        "/_clax/v/LATEST/",
        "/_clax/v/latest%20/",
    ] {
        assert_site_404(&ts, &id, path).await;
    }
}

#[tokio::test]
async fn a_published_path_under_clax_is_refused() {
    let ts = TestServer::spawn().await;
    for path in ["_clax/x.js", "_clax"] {
        let res = ts
            .post_json(
                "/api/artifacts",
                json!({"contract": "clax@1.0", "title": "S", "files": {
                    "index.html": {"content": "<p>", "encoding": "utf8"},
                    path: {"content": "x", "encoding": "utf8"},
                }}),
            )
            .await;
        assert_eq!(res.status(), 400, "{path}");
        let e: Value = res.json().await.unwrap();
        assert_eq!(e["error"]["code"], "invalid_path", "{path}");
        assert!(
            e["error"]["message"]
                .as_str()
                .unwrap()
                .contains("'_clax/…' is reserved"),
            "{e}"
        );
    }
    let id = id_of(&ts.publish("S", &[("index.html", "<p>")]).await);
    let res = republish(
        &ts,
        &id,
        1,
        json!({"index.html": {"content": "<p>", "encoding": "utf8"}, "_clax/x.js": {"content": "x", "encoding": "utf8"}}),
    )
    .await;
    assert_eq!(res.status(), 400);
}

#[tokio::test]
async fn a_new_artifact_owns_blob_paths() {
    let ts = TestServer::spawn().await;
    let id = id_of(
        &ts.publish("S", &[("index.html", "<p>"), ("_blob/a.txt", "mine")])
            .await,
    );
    let res = ts.site_get(&id, "/_blob/a.txt").await;
    assert_eq!(res.status(), 200);
    assert_eq!(res.text().await.unwrap(), "mine");
    // Its assets are under /_clax/blob/, which its upload answers.
    let up = upload(&ts, &id).await;
    let url = up["url"].as_str().unwrap();
    assert_eq!(
        url,
        format!("/_clax/blob/{}", up["asset"]["id"].as_str().unwrap())
    );
    let res = ts.site_get(&id, url).await;
    assert_eq!(res.status(), 200);
    assert_eq!(res.bytes().await.unwrap().to_vec(), vec![137, 80, 78, 71]);
}

#[tokio::test]
async fn a_legacy_artifact_keeps_blob_reserved() {
    let ts = TestServer::spawn().await;
    let id = id_of(&ts.publish("S", &[("index.html", "<p>")]).await);
    make_legacy(&ts, &id);
    let up = upload(&ts, &id).await;
    let asset = up["asset"]["id"].as_str().unwrap();
    assert_eq!(up["url"], format!("/_blob/{asset}"));
    let res = ts.site_get(&id, &format!("/_blob/{asset}")).await;
    assert_eq!(res.status(), 200);
    assert_eq!(res.headers()["content-type"], "image/png");
    assert_eq!(res.headers()["referrer-policy"], "no-referrer");
    let res = ts.site_get(&id, &format!("/_clax/blob/{asset}")).await;
    assert_eq!(res.status(), 200);
    let res = republish(
        &ts,
        &id,
        1,
        json!({"index.html": {"content": "<p>", "encoding": "utf8"}, "_blob/a.txt": {"content": "x", "encoding": "utf8"}}),
    )
    .await;
    assert_eq!(res.status(), 400);
    let e: Value = res.json().await.unwrap();
    assert_eq!(e["error"]["code"], "invalid_path");
    assert!(
        e["error"]["message"]
            .as_str()
            .unwrap()
            .contains("'_blob/…' is reserved"),
        "{e}"
    );
}

#[tokio::test]
async fn an_asset_is_served_only_on_its_own_artifacts_host() {
    let ts = TestServer::spawn().await;
    let a = id_of(&ts.publish("A", &[("index.html", "<p>a")]).await);
    let b = id_of(&ts.publish("B", &[("index.html", "<p>b")]).await);
    let up = upload(&ts, &b).await;
    let blob = format!("/_clax/blob/{}", up["asset"]["id"].as_str().unwrap());
    assert_site_404(&ts, &a, &blob).await;
    assert_eq!(ts.site_get(&b, &blob).await.status(), 200);
    // A legacy host's `/_blob/` is its own assets' too.
    make_legacy(&ts, &a);
    let legacy = format!("/_blob/{}", up["asset"]["id"].as_str().unwrap());
    assert_site_404(&ts, &a, &legacy).await;
}

#[tokio::test]
async fn an_unknown_clax_path_is_404() {
    let ts = TestServer::spawn().await;
    let id = id_of(&ts.publish("S", &[("index.html", "<p>")]).await);
    for path in [
        "/_clax/nope",
        "/_clax/v/x/",
        "/_clax/api/nope",
        "/_clax/api/threads",
        "/_clax/blob/",
        "/_clax/draft/a/b/",
    ] {
        assert_site_404(&ts, &id, path).await;
    }
    // The bridge and the UI's files are served there, as on the public host.
    let res = ts.site_get(&id, "/_clax/bridge.js").await;
    assert_eq!(res.status(), 200);
    // An unknown artifact's host serves nothing, and says no more of it
    // than of a private one's.
    let res = ts.site_get("abcdefghjkmn", "/").await;
    assert_eq!(res.status(), 401);
    assert_eq!(res.headers()["referrer-policy"], "no-referrer");
}

#[tokio::test]
async fn the_public_host_serves_no_content() {
    let ts = TestServer::spawn().await;
    let id = id_of(&ts.publish("S", &[("index.html", "<p>")]).await);
    for path in [
        format!("/c/{id}/v/1/"),
        format!("/c/{id}/v/1/index.html"),
        format!("/c/{id}/v/1"),
    ] {
        assert_eq!(ts.get(&path).await.status(), 404, "{path}");
    }
    // On any other name of this machine, a DNS-rebinding one among them,
    // neither: content is on its site alone.
    for host in [
        format!("[::1]:{}", ts.addr.port()),
        format!("192.168.1.5:{}", ts.addr.port()),
        format!("rebind.example:{}", ts.addr.port()),
    ] {
        let res = ts
            .client
            .get(format!("{}/c/{id}/v/1/", ts.base))
            .header("host", &host)
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), 404, "{host}");
    }
    // Nor do the old site paths reach a version: `/v/1/` is the site's own.
    assert_site_404(&ts, &id, "/v/1/").await;
}

#[tokio::test]
async fn clax_healthz_answers_on_any_site_host() {
    let ts = TestServer::spawn().await;
    let want: Value = ts.get("/healthz").await.json().await.unwrap();
    // A well-formed ID no artifact has: the same answer, nothing of it.
    let res = ts.site_get("abcdefghjkmn", "/_clax/healthz").await;
    assert_eq!(res.status(), 200);
    assert_eq!(res.headers()["referrer-policy"], "no-referrer");
    let got: Value = res.json().await.unwrap();
    assert!(got["version"].is_string(), "{got}");
    assert_eq!(got["version"], want["version"]);
    // The shell probes it from its own origin.
    let res = ts
        .client
        .get(format!("{}/_clax/healthz", ts.base))
        .header("host", ts.site_host("abcdefghjkmn"))
        .header("origin", ts.base.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(res.headers()["access-control-allow-origin"], "*");
    let id = id_of(&ts.publish("S", &[("index.html", "<p>")]).await);
    let known: Value = ts
        .site_get(&id, "/_clax/healthz")
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(
        known.as_object().unwrap().keys().collect::<Vec<_>>(),
        got.as_object().unwrap().keys().collect::<Vec<_>>()
    );
    // A malformed host is no site host: `/_clax/healthz` is the public
    // host's UI path there, as before.
    let res = ts
        .client
        .get(format!("{}/_clax/healthz", ts.base))
        .header("host", format!("ABCDEFGHJKMN.localhost:{}", ts.addr.port()))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 404);
    assert!(res.headers().get("referrer-policy").is_none());
}

/// The status of `GET <path>` sent as written (no client normalizes its dot
/// segments or escapes) to the daemon with `Host: host` and `cookie`.
async fn raw_status(ts: &TestServer, host: &str, path: &str, cookie: &str) -> u16 {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut s = tokio::net::TcpStream::connect(ts.addr).await.unwrap();
    let req = format!(
        "GET {path} HTTP/1.1\r\nHost: {host}\r\nCookie: {cookie}\r\nConnection: close\r\n\r\n"
    );
    s.write_all(req.as_bytes()).await.unwrap();
    let mut out = Vec::new();
    s.read_to_end(&mut out).await.unwrap();
    let head = String::from_utf8_lossy(&out);
    head.split(' ').nth(1).unwrap().parse().unwrap()
}

#[tokio::test]
async fn probed_paths_reach_no_other_artifact_and_no_file_outside_the_version() {
    let ts = TestServer::spawn().await;
    let a = id_of(
        &ts.publish("A", &[("index.html", "<p>a"), ("a.css", "p{}")])
            .await,
    );
    let b = id_of(&ts.publish("B", &[("index.html", "<p>b")]).await);
    let b_asset = upload(&ts, &b).await["asset"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    // B's draft, and its token.
    let sid = ts.register_session("claude", "h1").await["id"]
        .as_str()
        .unwrap()
        .to_string();
    let r = ts
        .authed(
            ts.client
                .put(format!("{}/api/sessions/{sid}/drafts/{b}", ts.base)),
        )
        .json(&json!({"files": {"index.html": {"content": "<p>draft", "encoding": "utf8"}}}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200, "{}", r.text().await.unwrap());
    let drafts: Value = ts
        .client
        .get(format!("{}/api/artifacts/{b}/drafts", ts.base))
        .header("cookie", ts.owner_cookie())
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let d = &drafts["drafts"][0];
    let b_draft = format!(
        "/_clax/draft/{}/{}/",
        d["agent"].as_str().unwrap(),
        d["token"].as_str().unwrap()
    );
    assert_eq!(ts.site_get(&b, &b_draft).await.status(), 200, "on B's host");
    let host = ts.site_host(&a);
    let cookie = ts.site_cookie(&a).await;
    assert_eq!(raw_status(&ts, &host, "/a.css", &cookie).await, 200);
    for legacy in [false, true] {
        if legacy {
            make_legacy(&ts, &a);
        }
        for path in [
            "/..",
            "/../",
            "/../index.html",
            "/_clax/v/1/../../index.html",
            "/_clax/v/1/%2e%2e/%2e%2e/a.css",
            "/%2e%2e/",
            "/_clax/v/1/..%2Fa.css",
            "/_clax/v/1/%2Fa.css",
            "/%2Fa.css",
            "//",
            "//a.css",
            "//index.html",
            "/_clax",
            "/_clax/",
            "/_CLAX/v/1/",
            "/_Clax/v/1/a.css",
            "/%5Fclax/v/1/",
            "/%5fclax/v/1/a.css",
            "/_clax/v/0/",
            "/_clax/v/4294967296/",
            "/_clax/v/99999999999999999999999/",
            "/_clax/v/+1/",
            "/_clax/v/01/",
            "/_clax/v/1%2F/",
            "/_clax/v/-1/",
            "/_clax/v/+1",
            "/_clax/v/01/a.css",
            &b_draft,
            &format!("{b_draft}index.html"),
            &format!("/_clax/blob/{b_asset}"),
            &format!("/_blob/{b_asset}"),
            &format!("/_clax/%62lob/{b_asset}"),
            &format!("/_clax/blob/{b_asset}/"),
            &format!("/_clax/blob/../blob/{b_asset}"),
        ] {
            let got = raw_status(&ts, &host, path, &cookie).await;
            assert_eq!(got, 404, "{path} (legacy {legacy})");
        }
    }
}

#[tokio::test]
async fn a_version_has_one_spelling() {
    let ts = TestServer::spawn().await;
    let id = id_of(&ts.publish("S", &[("index.html", "<p>one")]).await);
    assert_eq!(ts.site_get(&id, "/_clax/v/1/").await.status(), 200);
    for path in [
        "/_clax/v/+1/",
        "/_clax/v/01/",
        "/_clax/v/01",
        "/_clax/v/+1/index.html",
    ] {
        assert_site_404(&ts, &id, path).await;
    }
}

#[tokio::test]
async fn a_draft_refuses_a_path_its_site_serves_itself() {
    let ts = TestServer::spawn().await;
    let sid = ts.register_session("claude", "h1").await["id"]
        .as_str()
        .unwrap()
        .to_string();
    let id = id_of(&ts.publish("S", &[("index.html", "<p>one")]).await);
    let put = |path: &'static str| {
        let req = ts
            .authed(
                ts.client
                    .put(format!("{}/api/sessions/{sid}/drafts/{id}", ts.base)),
            )
            .json(&json!({"files": {path: {"content": "x", "encoding": "utf8"}}}));
        async move { req.send().await.unwrap() }
    };
    let r = put("_clax/x.js").await;
    assert_eq!(r.status(), 400);
    assert_eq!(
        r.json::<Value>().await.unwrap()["error"]["code"],
        "invalid_path"
    );
    // A new artifact owns `_blob/`; a legacy one's site serves it itself.
    assert_eq!(put("_blob/a.txt").await.status(), 200);
    make_legacy(&ts, &id);
    let r = put("_blob/a.txt").await;
    assert_eq!(r.status(), 400);
    assert_eq!(
        r.json::<Value>().await.unwrap()["error"]["code"],
        "invalid_path"
    );
}

/// The isolation headers `res` must carry: no referrer, no sniffing, a
/// resource policy of `corp`, and on an HTML page the shell-only
/// `frame-ancestors`.
fn assert_isolated(res: &reqwest::Response, corp: &str, page: bool, what: &str) {
    let h = res.headers();
    assert_eq!(h["referrer-policy"], "no-referrer", "{what}");
    assert_eq!(h["x-content-type-options"], "nosniff", "{what}");
    assert_eq!(h["cross-origin-resource-policy"], corp, "{what}");
    assert!(h.get("strict-transport-security").is_none(), "{what}: http");
    if page {
        let csp = h["content-security-policy"].to_str().unwrap();
        assert!(
            csp.starts_with("frame-ancestors 'self' http://localhost:"),
            "{what}: {csp}"
        );
    }
}

#[tokio::test]
async fn site_responses_carry_the_isolation_headers() {
    let ts = TestServer::spawn().await;
    let id = id_of(
        &ts.publish("S", &[("index.html", "<p>one"), ("a.css", "p{}")])
            .await,
    );
    let up = upload(&ts, &id).await;
    let blob = format!("/_clax/blob/{}", up["asset"]["id"].as_str().unwrap());
    // Private: same-origin, and never readable by another origin.
    for (path, page) in [
        ("/", true),
        ("/_clax/v/1/", true),
        ("/a.css", false),
        (blob.as_str(), false),
    ] {
        let res = ts.site_get(&id, path).await;
        assert_eq!(res.status(), 200, "{path}");
        assert_isolated(&res, "same-origin", page, path);
        assert!(
            res.headers().get("access-control-allow-origin").is_none(),
            "{path}"
        );
    }
    // A 404 on the site host, and a refusal without a session, too.
    let res = ts.site_get(&id, "/nope.html").await;
    assert_eq!(res.status(), 404);
    assert_isolated(&res, "same-origin", false, "404");
    let res = ts
        .client
        .get(format!("{}/a.css", ts.base))
        .header("host", ts.site_host(&id))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 401);
    assert_isolated(&res, "same-origin", false, "401");
    // Open to the world: its files may be embedded anywhere.
    ts.store
        .set_site_open_to_world(&clax_core::ArtifactId::parse(&id).unwrap(), true)
        .unwrap();
    for (path, page) in [("/", true), ("/a.css", false), (blob.as_str(), false)] {
        let res = ts
            .client
            .get(format!("{}{path}", ts.base))
            .header("host", ts.site_host(&id))
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), 200, "{path}");
        assert_isolated(&res, "cross-origin", page, path);
    }
}

#[tokio::test]
async fn an_https_sites_responses_carry_strict_transport_security() {
    let clock = std::sync::Arc::new(clax_core::working::ManualClock::at("2026-10-22T10:00:00Z"));
    let ts = TestServer::spawn_hosted_with(clock, None, |s| {
        s.hosted = clax_http::hosted::Hosted::new(&format!("https://localhost:{}", s.port), None)
            .map(std::sync::Arc::new);
    })
    .await;
    let id = id_of(&ts.publish("S", &[("index.html", "<p>one")]).await);
    for path in ["/", "/_clax/healthz", "/nope.html"] {
        let res = ts
            .client
            .get(format!("{}{path}", ts.base))
            .header("host", ts.site_host(&id))
            .send()
            .await
            .unwrap();
        assert_eq!(
            res.headers()["strict-transport-security"],
            "max-age=31536000; includeSubDomains",
            "{path}"
        );
        assert_eq!(res.headers()["x-content-type-options"], "nosniff", "{path}");
    }
}

/// A request of `method` for `path` on `id`'s site as the owner's browser,
/// with `headers`.
async fn site_request(
    ts: &TestServer,
    method: reqwest::Method,
    id: &str,
    path: &str,
    headers: &[(&str, &str)],
) -> reqwest::Response {
    let mut req = ts
        .client
        .request(method, format!("{}{path}", ts.base))
        .header("host", ts.site_host(id))
        .header("cookie", ts.site_cookie(id).await);
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    req.send().await.unwrap()
}

/// The bytes of a stand-in video, each its offset mod 251.
fn video() -> Vec<u8> {
    (0..1000u32).map(|i| (i % 251) as u8).collect()
}

#[tokio::test]
async fn a_version_file_answers_a_byte_range() {
    use base64::Engine;
    let ts = TestServer::spawn().await;
    let bytes = video();
    let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
    let res = ts
        .post_json(
            "/api/artifacts",
            json!({"contract": "clax@1.0", "title": "V", "files": {
                "index.html": {"content": "<video src=clip.mp4>", "encoding": "utf8"},
                "clip.mp4": {"content": b64, "encoding": "base64"},
            }}),
        )
        .await;
    assert_eq!(res.status(), 201);
    let id = id_of(&res.json().await.unwrap());
    let get = || reqwest::Method::GET;
    let file = "/clip.mp4";

    // The whole file says it takes ranges.
    let res = site_request(&ts, get(), &id, file, &[]).await;
    assert_eq!(res.status(), 200);
    assert_eq!(res.headers()["accept-ranges"], "bytes");
    assert_eq!(res.headers()["content-length"], "1000");
    let etag = res.headers()["etag"].to_str().unwrap().to_string();
    let policy = res.headers()["content-security-policy"].clone();
    assert_eq!(res.bytes().await.unwrap(), bytes);

    // One range: 206 of that slice, with the same caching and policy.
    for (range, start, end) in [
        ("bytes=0-99", 0, 99),
        ("bytes=900-", 900, 999),
        ("bytes=-10", 990, 999),
        ("bytes=990-5000", 990, 999),
    ] {
        let res = site_request(&ts, get(), &id, file, &[("range", range)]).await;
        assert_eq!(res.status(), 206, "{range}");
        let h = res.headers();
        let want = format!("bytes {start}-{end}/1000");
        assert_eq!(h["content-range"], want.as_str(), "{range}");
        let len = (end - start + 1).to_string();
        assert_eq!(h["content-length"], len.as_str(), "{range}");
        assert_eq!(h["content-type"], "video/mp4");
        assert_eq!(h["etag"], etag.as_str());
        assert_eq!(h["cache-control"], "private, no-cache");
        assert_eq!(h["accept-ranges"], "bytes");
        assert_eq!(h["content-security-policy"], policy);
        assert_eq!(h["x-content-type-options"], "nosniff");
        assert_eq!(res.bytes().await.unwrap(), bytes[start..=end], "{range}");
    }

    // Past the end: 416 naming the size.
    let res = site_request(&ts, get(), &id, file, &[("range", "bytes=1000-")]).await;
    assert_eq!(res.status(), 416);
    assert_eq!(res.headers()["content-range"], "bytes */1000");
    assert!(res.bytes().await.unwrap().is_empty());

    // Several ranges: the whole file.
    let res = site_request(&ts, get(), &id, file, &[("range", "bytes=0-1,5-6")]).await;
    assert_eq!(res.status(), 200);
    assert_eq!(res.bytes().await.unwrap(), bytes);

    // If-Range: the current tag honours the range, another serves it all.
    let tag = etag.as_str();
    let res = site_request(
        &ts,
        get(),
        &id,
        file,
        &[("range", "bytes=10-19"), ("if-range", tag)],
    )
    .await;
    assert_eq!(res.status(), 206);
    assert_eq!(res.bytes().await.unwrap(), bytes[10..20]);
    let res = site_request(
        &ts,
        get(),
        &id,
        file,
        &[("range", "bytes=10-19"), ("if-range", "\"stale\"")],
    )
    .await;
    assert_eq!(res.status(), 200);
    assert_eq!(res.headers()["etag"], etag.as_str());
    assert_eq!(res.bytes().await.unwrap(), bytes);

    // If-None-Match still answers 304, before any range.
    let res = site_request(
        &ts,
        get(),
        &id,
        file,
        &[("range", "bytes=0-9"), ("if-none-match", tag)],
    )
    .await;
    assert_eq!(res.status(), 304);
    assert_eq!(res.headers()["etag"], etag.as_str());
    assert!(res.bytes().await.unwrap().is_empty());

    // HEAD answers as GET, without the body.
    let res = site_request(&ts, reqwest::Method::HEAD, &id, file, &[]).await;
    assert_eq!(res.status(), 200);
    assert_eq!(res.headers()["accept-ranges"], "bytes");
    assert_eq!(res.headers()["content-length"], "1000");
    assert_eq!(res.headers()["etag"], etag.as_str());
    let res = site_request(
        &ts,
        reqwest::Method::HEAD,
        &id,
        file,
        &[("range", "bytes=-10")],
    )
    .await;
    assert_eq!(res.status(), 206);
    assert_eq!(res.headers()["content-range"], "bytes 990-999/1000");
    assert_eq!(res.headers()["content-length"], "10");
    assert!(res.bytes().await.unwrap().is_empty());

    // An older version's file, immutable and untagged, takes ranges too.
    let res = site_request(
        &ts,
        get(),
        &id,
        "/_clax/v/1/clip.mp4",
        &[("range", "bytes=100-199")],
    )
    .await;
    assert_eq!(res.status(), 206);
    assert_eq!(res.headers()["content-range"], "bytes 100-199/1000");
    assert_eq!(
        res.headers()["cache-control"],
        "private, max-age=31536000, immutable"
    );
    assert!(!res.headers().contains_key("etag"));
    assert_eq!(res.bytes().await.unwrap(), bytes[100..200]);

    // A page is no stored file: it takes no range.
    let res = site_request(&ts, get(), &id, "/", &[("range", "bytes=0-3")]).await;
    assert_eq!(res.status(), 200);
    assert!(!res.headers().contains_key("accept-ranges"));
}

#[tokio::test]
async fn an_asset_answers_a_byte_range() {
    let ts = TestServer::spawn().await;
    let id = id_of(&ts.publish("A", &[("index.html", "<p>")]).await);
    let bytes = video();
    let up = ts
        .upload_asset(&id, "clip.mp4", "video/mp4", bytes.clone())
        .await;
    let url = up["url"].as_str().unwrap().to_string();
    let get = || reqwest::Method::GET;
    let res = site_request(&ts, get(), &id, &url, &[]).await;
    assert_eq!(res.status(), 200);
    assert_eq!(res.headers()["accept-ranges"], "bytes");
    assert_eq!(res.headers()["content-length"], "1000");
    assert_eq!(res.bytes().await.unwrap(), bytes);
    let res = site_request(&ts, get(), &id, &url, &[("range", "bytes=500-509")]).await;
    assert_eq!(res.status(), 206);
    let h = res.headers();
    assert_eq!(h["content-range"], "bytes 500-509/1000");
    assert_eq!(h["content-length"], "10");
    assert_eq!(h["content-type"], "video/mp4");
    assert_eq!(h["cache-control"], "private, max-age=31536000, immutable");
    assert_eq!(h["referrer-policy"], "no-referrer");
    assert!(
        h.get_all("content-security-policy")
            .iter()
            .any(|v| v == "sandbox")
    );
    assert_eq!(res.bytes().await.unwrap(), bytes[500..510]);
    let res = site_request(&ts, get(), &id, &url, &[("range", "bytes=-1")]).await;
    assert_eq!(res.status(), 206);
    assert_eq!(res.bytes().await.unwrap(), bytes[999..]);
    let res = site_request(&ts, get(), &id, &url, &[("range", "bytes=2000-2001")]).await;
    assert_eq!(res.status(), 416);
    assert_eq!(res.headers()["content-range"], "bytes */1000");
    // An asset has no tag, so any If-Range serves it all.
    let res = site_request(
        &ts,
        get(),
        &id,
        &url,
        &[("range", "bytes=0-0"), ("if-range", "\"x\"")],
    )
    .await;
    assert_eq!(res.status(), 200);
    assert_eq!(res.bytes().await.unwrap(), bytes);
    let res = site_request(
        &ts,
        reqwest::Method::HEAD,
        &id,
        &url,
        &[("range", "bytes=0-0")],
    )
    .await;
    assert_eq!(res.status(), 206);
    assert_eq!(res.headers()["content-length"], "1");
}
