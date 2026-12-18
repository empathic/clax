use clax_core::wrap::bridge_tag_for;
use clax_server::shell::bridge_version;
use clax_testkit::TestServer;

/// The bridge tag of version 1's page `file` of `id` as served: naming the
/// shell's origin, the daemon's public origin (`data-origin`), and the root
/// contract every new version declares, as these tests' pages do.
fn shell_tag(ts: &TestServer, id: &str, file: &str) -> String {
    bridge_tag_for(id, 1, "clax@1.0", file, &bridge_version(&*ts.web)).replace(
        "></script>",
        &format!(
            " data-origin=\"http://localhost:{}\"></script>",
            ts.addr.port()
        ),
    )
}

/// `html` without its content frame: the shell entry for every page of an
/// artifact, less the frame that opens the page itself.
fn without_frame(html: &[u8]) -> String {
    let html = String::from_utf8_lossy(html).into_owned();
    match (html.find("<iframe"), html.find("</iframe>")) {
        (Some(a), Some(b)) => format!("{}{}", &html[..a], &html[b + "</iframe>".len()..]),
        _ => html,
    }
}

/// The `data-contract` version `n` of `id`'s page is served with.
async fn served_contract(ts: &TestServer, id: &str, n: u32) -> String {
    let html = ts
        .site_get(id, &format!("/_clax/v/{n}/"))
        .await
        .text()
        .await
        .unwrap();
    let at = html.find("data-contract=\"").expect("a bridge tag") + "data-contract=\"".len();
    html[at..at + html[at..].find('"').unwrap()].to_string()
}

/// Publishes version `n` of `id` from `body`.
async fn publish_next(ts: &TestServer, id: &str, n: u32, mut body: serde_json::Value) {
    body["if_version"] = serde_json::json!(n - 1);
    let res = ts
        .post_json(&format!("/api/artifacts/{id}/versions"), body)
        .await;
    assert_eq!(res.status(), 201, "{}", res.text().await.unwrap());
}

/// Version `n` of `id`'s `clax.json`, parsed.
async fn served_manifest(ts: &TestServer, id: &str, n: u32) -> serde_json::Value {
    let res = ts.site_get(id, &format!("/_clax/v/{n}/clax.json")).await;
    assert_eq!(res.status(), 200, "v{n} has a clax.json");
    serde_json::from_slice(&res.bytes().await.unwrap()).unwrap()
}

/// The root contract artifact `id` stores.
fn stored_root(ts: &TestServer, id: &str) -> String {
    let id = clax_core::ArtifactId::parse(id).unwrap();
    ts.store
        .get_artifact(&id)
        .unwrap()
        .unwrap()
        .contract_version
}

/// A legacy artifact (v1 published before root contracts, no clax.json)
/// republished as `clax@1.0` (v2): its ID.
async fn upgraded(ts: &TestServer) -> String {
    let created = ts.publish("R", &[("index.html", "<p>1")]).await;
    let id = created["artifact"]["id"].as_str().unwrap().to_string();
    ts.store
        .make_legacy_for_test(&clax_core::ArtifactId::parse(&id).unwrap(), 1);
    publish_next(
        ts,
        &id,
        2,
        serde_json::json!({"files": {"index.html": {"content": "<p>2"},
                                     "clax.json": {"content": "{\"contract\": \"clax@1.0\", \"capabilities\": {}}"}}}),
    )
    .await;
    id
}

#[tokio::test]
async fn each_version_is_served_under_its_own_root_contract() {
    let ts = TestServer::spawn().await;
    let id = upgraded(&ts).await;
    // Publishing with no manifest carries the clax.json, and its root.
    publish_next(
        &ts,
        &id,
        3,
        serde_json::json!({"files": {"index.html": {"content": "<p>3"}}}),
    )
    .await;
    // A clax.json naming no contract carries the root too, written into it.
    let res = ts
        .post_json(
            &format!("/api/artifacts/{id}/versions"),
            serde_json::json!({"if_version": 3, "files": {"index.html": {"content": "<p>4"},
                                     "clax.json": {"content": "{\"capabilities\": {}}"}}}),
        )
        .await;
    assert_eq!(res.status(), 201, "{}", res.text().await.unwrap());
    for (n, root) in [
        (1, "0.3.0"),
        (2, "clax@1.0"),
        (3, "clax@1.0"),
        (4, "clax@1.0"),
    ] {
        assert_eq!(served_contract(&ts, &id, n).await, root, "v{n}");
    }
    assert_eq!(stored_root(&ts, &id), "clax@1.0");
}

#[tokio::test]
async fn a_restore_or_fork_takes_the_source_versions_root() {
    let ts = TestServer::spawn().await;
    let id = upgraded(&ts).await;
    assert_eq!(
        served_contract(&ts, &id, 1).await,
        "0.3.0",
        "v1 stays legacy"
    );
    assert_eq!(served_contract(&ts, &id, 2).await, "clax@1.0");
    // A fork of v1, which names no root, is served as v1 is: legacy.
    let res = ts
        .post_json(
            &format!("/api/artifacts/{id}/fork"),
            serde_json::json!({"version": 1}),
        )
        .await;
    assert_eq!(res.status(), 201, "{}", res.text().await.unwrap());
    let fork: serde_json::Value = res.json().await.unwrap();
    let fid = fork["artifact"]["id"].as_str().unwrap();
    assert_eq!(served_contract(&ts, fid, 1).await, "0.3.0");
    assert_eq!(stored_root(&ts, fid), "0.3.0");
    // A fork of v2 takes its root, clax@1.0.
    let res = ts
        .post_json(
            &format!("/api/artifacts/{id}/fork"),
            serde_json::json!({"version": 2}),
        )
        .await;
    assert_eq!(res.status(), 201, "{}", res.text().await.unwrap());
    let fork: serde_json::Value = res.json().await.unwrap();
    let fid = fork["artifact"]["id"].as_str().unwrap();
    assert_eq!(served_contract(&ts, fid, 1).await, "clax@1.0");
    assert_eq!(stored_root(&ts, fid), "clax@1.0");
    // A restore re-serves v1 as it was: v3 is legacy, served 0.3.0 (under
    // which the bridge gives the page window.claude), and the artifact
    // stores legacy after it.
    let res = ts
        .post_json(
            &format!("/api/artifacts/{id}/versions:restore"),
            serde_json::json!({"version": 1, "if_version": 2}),
        )
        .await;
    assert_eq!(res.status(), 201, "{}", res.text().await.unwrap());
    assert_eq!(served_contract(&ts, &id, 3).await, "0.3.0");
    assert_eq!(stored_root(&ts, &id), "0.3.0");
    // So a publish that declares nothing stays on the legacy root, which
    // its clax.json names.
    let res = ts
        .post_json(
            &format!("/api/artifacts/{id}/versions"),
            serde_json::json!({"if_version": 3, "files": {"index.html": {"content": "<p>4"}}}),
        )
        .await;
    assert_eq!(res.status(), 201, "{}", res.text().await.unwrap());
    assert_eq!(served_contract(&ts, &id, 4).await, "0.3.0");
    assert_eq!(stored_root(&ts, &id), "0.3.0");
    assert_eq!(served_manifest(&ts, &id, 4).await["contract"], "claude@0.3");
    // A restore's capabilities are written with the restored version's
    // root: over legacy v1, none, so a capability version is refused.
    let res = ts
        .post_json(
            &format!("/api/artifacts/{id}/versions:restore"),
            serde_json::json!({"version": 1, "if_version": 4,
                               "capabilities": {"db": {"version": "1.0"}}}),
        )
        .await;
    assert_eq!(res.status(), 400);
    let v: serde_json::Value = res.json().await.unwrap();
    assert_eq!(v["error"]["code"], "invalid_manifest", "{v}");
    // A restore of v2 brings back its root.
    let res = ts
        .post_json(
            &format!("/api/artifacts/{id}/versions:restore"),
            serde_json::json!({"version": 2, "if_version": 4}),
        )
        .await;
    assert_eq!(res.status(), 201, "{}", res.text().await.unwrap());
    assert_eq!(served_contract(&ts, &id, 5).await, "clax@1.0");
    assert_eq!(stored_root(&ts, &id), "clax@1.0");
}

#[tokio::test]
async fn every_clax_json_the_daemon_writes_names_the_root_in_force() {
    let ts = TestServer::spawn().await;
    let id = upgraded(&ts).await;
    // A capabilities argument alone, on a clax@1.0 artifact: its clax.json
    // names the previous version's root.
    publish_next(
        &ts,
        &id,
        3,
        serde_json::json!({"files": {"index.html": {"content": "<p>3"}},
                           "capabilities": {"db": {"version": "1.0"}}}),
    )
    .await;
    assert_eq!(
        served_manifest(&ts, &id, 3).await,
        serde_json::json!({"contract": "clax@1.0", "capabilities": {"db": {"version": "1.0"}}})
    );
    assert_eq!(served_contract(&ts, &id, 3).await, "clax@1.0");
    // A contract argument alone, on a legacy artifact with no clax.json:
    // the new version's clax.json declares it, with the capabilities.
    let created = ts.publish("L", &[("index.html", "<p>1")]).await;
    let legacy = created["artifact"]["id"].as_str().unwrap().to_string();
    ts.store
        .make_legacy_for_test(&clax_core::ArtifactId::parse(&legacy).unwrap(), 1);
    publish_next(
        &ts,
        &legacy,
        2,
        serde_json::json!({"files": {"index.html": {"content": "<p>2"}},
                           "contract": "clax@1.0"}),
    )
    .await;
    assert_eq!(
        served_manifest(&ts, &legacy, 2).await,
        serde_json::json!({"contract": "clax@1.0", "capabilities": {}})
    );
    assert_eq!(served_contract(&ts, &legacy, 2).await, "clax@1.0");
    // And over a carried clax.json naming none (one published before root
    // contracts, its bytes put in the version's place), keeping its
    // capabilities.
    let created = ts
        .publish(
            "C",
            &[
                ("index.html", "<p>1"),
                (
                    "clax.json",
                    "{\"contract\": \"clax@1.0\", \"capabilities\": {\"db\": {}}}",
                ),
            ],
        )
        .await;
    let carried = created["artifact"]["id"].as_str().unwrap().to_string();
    ts.store
        .rewrite_manifest_for_test(
            &clax_core::ArtifactId::parse(&carried).unwrap(),
            1,
            b"{\"capabilities\": {\"db\": {}}}",
        )
        .await;
    assert_eq!(served_contract(&ts, &carried, 1).await, "0.3.0");
    publish_next(
        &ts,
        &carried,
        2,
        serde_json::json!({"files": {"index.html": {"content": "<p>2"}},
                           "contract": "clax@1.0"}),
    )
    .await;
    assert_eq!(
        served_manifest(&ts, &carried, 2).await,
        serde_json::json!({"contract": "clax@1.0", "capabilities": {"db": {}}})
    );
    assert_eq!(served_contract(&ts, &carried, 2).await, "clax@1.0");
}

#[tokio::test]
async fn serves_wrapped_index_and_files_with_caching_headers() {
    let ts = TestServer::spawn().await;
    let created = ts
        .publish(
            "R",
            &[
                ("index.html", "<title>R</title><p>hi</p>"),
                ("css/a.css", "p{color:red}"),
            ],
        )
        .await;
    let id = created["artifact"]["id"].as_str().unwrap();
    let res = ts.site_get(id, "/_clax/v/1/").await;
    assert_eq!(res.status(), 200);
    assert_eq!(res.headers()["content-type"], "text/html; charset=utf-8");
    assert_eq!(res.headers()["cache-control"], "private, no-cache");
    let html = res.text().await.unwrap();
    assert!(html.starts_with("<!doctype html>"));
    assert!(html.contains(&format!(
        "data-artifact=\"{id}\" data-version=\"1\" data-contract=\"clax@1.0\""
    )));
    let res = ts.site_get(id, "/_clax/v/1/css/a.css").await;
    assert_eq!(res.headers()["content-type"], "text/css");
    assert_eq!(
        res.headers()["cache-control"],
        "private, max-age=31536000, immutable"
    );
    assert_eq!(res.headers()["x-content-type-options"], "nosniff");
    assert!(
        res.headers().get("access-control-allow-origin").is_none(),
        "a site answer is its own origin's"
    );
    assert_eq!(res.text().await.unwrap(), "p{color:red}");
    assert_eq!(ts.site_get(id, "/_clax/v/1/missing.js").await.status(), 404);
    assert_eq!(ts.site_get(id, "/_clax/v/9/").await.status(), 404);
    let res = no_redirect_client()
        .get(format!("{}/_clax/v/1", ts.base))
        .header("host", ts.site_host(id))
        .header("cookie", ts.site_cookie(id).await)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 308);
    assert_eq!(
        res.headers()["location"],
        "1/",
        "redirected to trailing slash"
    );
}

#[tokio::test]
async fn a_deleted_artifacts_files_are_not_served_while_its_content_remains() {
    let ts = TestServer::spawn().await;
    let created = ts
        .publish(
            "R",
            &[("index.html", "<p>hi</p>"), ("css/a.css", "p{color:red}")],
        )
        .await;
    let id = created["artifact"]["id"].as_str().unwrap();
    let site = ["/_clax/v/1/css/a.css", "/css/a.css", "/"];
    let paths = [format!("/api/artifacts/{id}/versions/1/files/css/a.css")];
    for p in &paths {
        assert_eq!(ts.get(p).await.status(), 200, "{p}");
    }
    for p in site {
        assert_eq!(ts.site_get(id, p).await.status(), 200, "{p}");
    }
    // What a delete whose content removal failed leaves: the row marked
    // deleted, the versions and the files in place.
    rusqlite::Connection::open(ts.home.db_path())
        .unwrap()
        .execute(
            "UPDATE artifacts SET deleted_at = '2026-10-19T00:00:00Z' WHERE id = ?1",
            [id],
        )
        .unwrap();
    for p in &paths {
        assert_eq!(ts.get(p).await.status(), 404, "{p}");
    }
    // Nor on its site: its app object, told nothing by a row changed
    // underneath it, still serves the pass, and the site finds no files.
    for p in site {
        assert_eq!(ts.site_get(id, p).await.status(), 404, "{p}");
    }
}

#[tokio::test]
async fn artifact_host_routes_to_content_and_nothing_else() {
    let ts = TestServer::spawn().await;
    let created = ts.publish("R", &[("index.html", "<p>hi</p>")]).await;
    let id = created["artifact"]["id"].as_str().unwrap();
    let host = format!("{id}.localhost");
    let res = ts
        .client
        .get(format!("{}/_clax/v/1/", ts.base))
        .header("host", &host)
        .header("cookie", ts.site_cookie(id).await)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    assert!(res.text().await.unwrap().contains("<p>hi</p>"));
    let res = ts
        .client
        .get(format!("{}/_clax/healthz", ts.base))
        .header("host", &host)
        .header("cookie", ts.site_cookie(id).await)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    let res = ts
        .client
        .get(format!("{}/api/artifacts", ts.base))
        .header("host", &host)
        .header("cookie", ts.site_cookie(id).await)
        .send()
        .await
        .unwrap();
    assert_eq!(
        res.status(),
        404,
        "API is not reachable on an artifact origin: /api/ is its own path"
    );
    let res = ts
        .client
        .get(format!("{}/_clax/v/1/", ts.base))
        .header("host", format!("{id}.localhost.attacker.com"))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 404);
}

/// The first directive of a content response's policy (its framing part).
fn framing(res: &reqwest::Response) -> String {
    let csp = res.headers()["content-security-policy"].to_str().unwrap();
    csp.split("; ").next().unwrap().to_string()
}

fn no_redirect_client() -> reqwest::Client {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap()
}

#[tokio::test]
async fn the_main_origin_serves_no_content_and_the_artifact_origin_is_not_sandboxed() {
    let ts = TestServer::spawn().await;
    let created = ts
        .publish("R", &[("index.html", "<p>hi</p>"), ("a.css", "p{}")])
        .await;
    let id = created["artifact"]["id"].as_str().unwrap();
    for path in [format!("/c/{id}/v/1/"), format!("/c/{id}/v/1/a.css")] {
        assert_eq!(ts.get(&path).await.status(), 404, "{path}");
    }
    let host = format!("{id}.localhost");
    for path in ["/_clax/v/1/", "/_clax/v/1/a.css", "/", "/a.css"] {
        let res = ts
            .client
            .get(format!("{}{path}", ts.base))
            .header("host", &host)
            .header("cookie", ts.site_cookie(id).await)
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), 200);
        let csp = res.headers()["content-security-policy"].to_str().unwrap();
        assert!(!csp.contains("sandbox"), "{path}: {csp}");
    }
}

#[tokio::test]
async fn only_the_shell_and_the_artifact_frame_content_on_an_artifact_origin() {
    let ts = TestServer::spawn().await;
    let created = ts
        .publish(
            "R",
            &[("index.html", "<p>hi</p>"), ("about.html", "<p>a</p>")],
        )
        .await;
    let id = created["artifact"]["id"].as_str().unwrap();
    // On an artifact origin the shell is at localhost or 127.0.0.1 on the
    // same port; the artifact's own pages may frame each other.
    for (host, port) in [
        (format!("{id}.localhost:4321"), ":4321"),
        (format!("{id}.localhost"), ""),
    ] {
        for path in ["/_clax/v/1/", "/_clax/v/1/about.html", "/", "/about.html"] {
            let res = ts
                .client
                .get(format!("{}{path}", ts.base))
                .header("host", &host)
                .header("cookie", ts.site_cookie(id).await)
                .send()
                .await
                .unwrap();
            assert_eq!(res.status(), 200);
            assert_eq!(
                framing(&res),
                format!("frame-ancestors 'self' http://localhost{port} http://127.0.0.1{port}"),
                "{host}{path}"
            );
        }
    }
    // A revalidation keeps the policy.
    let host = format!("{id}.localhost:4321");
    let cookie = ts.site_cookie(id).await;
    let get = |etag: Option<String>| {
        let mut req = ts
            .client
            .get(format!("{}/_clax/v/1/", ts.base))
            .header("host", &host)
            .header("cookie", &cookie);
        if let Some(e) = etag {
            req = req.header("if-none-match", e);
        }
        req.send()
    };
    let first = get(None).await.unwrap();
    let etag = first.headers()["etag"].to_str().unwrap().to_string();
    let again = get(Some(etag)).await.unwrap();
    assert_eq!(again.status(), 304);
    assert_eq!(
        framing(&again),
        "frame-ancestors 'self' http://localhost:4321 http://127.0.0.1:4321"
    );
    assert!(
        again.headers()["content-security-policy"]
            .to_str()
            .unwrap()
            .contains("connect-src 'self';")
    );
}

/// The directives of a policy, by name.
fn directives(csp: &str) -> std::collections::HashMap<String, Vec<String>> {
    csp.split(';')
        .filter_map(|d| {
            let mut words = d.split_whitespace().map(str::to_string);
            Some((words.next()?, words.collect()))
        })
        .collect()
}

#[tokio::test]
async fn an_artifacts_content_loads_only_its_own_site_and_connects_nowhere_else() {
    let ts = TestServer::spawn().await;
    let created = ts
        .publish(
            "R",
            &[
                ("index.html", "<p>hi</p>"),
                ("about.html", "<p>a</p>"),
                ("a.css", "p{}"),
                ("data.json", "{}"),
                ("app.js", "export {}"),
            ],
        )
        .await;
    let id = created["artifact"]["id"].as_str().unwrap();
    let port = ts.addr.port();
    let cookie = ts.site_cookie(id).await;
    for host in [format!("{id}.localhost:{port}"), format!("{id}.localhost")] {
        for p in [
            "/",
            "/about.html",
            "/a.css",
            "/data.json",
            "/app.js",
            "/_clax/v/1/",
            "/_clax/v/1/app.js",
        ] {
            let res = ts
                .client
                .get(format!("{}{p}", ts.base))
                .header("host", &host)
                .header("cookie", &cookie)
                .send()
                .await
                .unwrap();
            assert_eq!(res.status(), 200, "{host}{p}");
            let policies: Vec<&str> = res
                .headers()
                .get_all("content-security-policy")
                .iter()
                .map(|v| v.to_str().unwrap())
                .collect();
            assert_eq!(
                policies.len(),
                1,
                "the content route's one policy: {policies:?}"
            );
            let csp = policies[0];
            assert!(csp.starts_with("frame-ancestors 'self' "), "{csp}");
            let d = directives(csp);
            assert_eq!(d["default-src"], ["'self'", "data:", "blob:"], "{csp}");
            assert_eq!(
                d["script-src"][..3],
                ["'self'", "'unsafe-inline'", "'unsafe-eval'"],
                "{csp}"
            );
            assert_eq!(d["connect-src"], ["'self'"], "{csp}");
            assert_eq!(d["object-src"], ["'none'"]);
            assert_eq!(d["base-uri"], ["'none'"]);
            assert_eq!(d["form-action"], ["'none'"]);
            assert!(!csp.contains("sandbox") && !csp.contains('*'), "{csp}");
        }
    }
}

/// Every response a page could frame or open on its site host holds it to
/// the artifact's policy: errors, `/_clax/healthz`, `/_clax/...`, assets
/// and redirects included.
#[tokio::test]
async fn every_response_on_a_site_host_carries_its_policy() {
    let ts = TestServer::spawn().await;
    let created = ts.publish("R", &[("index.html", "<p>hi</p>")]).await;
    let id = created["artifact"]["id"].as_str().unwrap();
    let host = format!("{id}.localhost:{}", ts.addr.port());
    let cookie = ts.site_cookie(id).await;
    let client = no_redirect_client();
    for (path, with_cookie) in [
        ("/_clax/healthz", false),
        ("/nope", true),
        ("/nope", false),
        ("/_clax/v/1/missing.txt", true),
        ("/_clax/v/9/", true),
        ("/_clax/v/1", true),
        ("/_clax/bridge.js", false),
        ("/_clax/nothing-here", true),
        ("/_clax/blob/01K6AB7D2E3F4G5H6J7K8M9N0P", true),
        ("/_clax/api/whoami", false),
    ] {
        let mut req = client
            .get(format!("{}{path}", ts.base))
            .header("host", &host);
        if with_cookie {
            req = req.header("cookie", &cookie);
        }
        let res = req.send().await.unwrap();
        let policies: Vec<String> = res
            .headers()
            .get_all("content-security-policy")
            .iter()
            .map(|v| v.to_str().unwrap().to_string())
            .collect();
        assert!(
            policies.iter().any(|p| p.contains("connect-src 'self';")
                && p.contains("default-src ")
                && p.starts_with("frame-ancestors 'self' ")
                && !p.contains('*')),
            "{path} ({}): {policies:?}",
            res.status()
        );
        assert_eq!(res.headers()["referrer-policy"], "no-referrer", "{path}");
    }
}

/// A service worker script asked for on a site host is Clax's, which
/// removes itself: a page's own worker never runs there.
#[tokio::test]
async fn a_service_worker_script_on_a_site_host_is_one_that_unregisters_itself() {
    let ts = TestServer::spawn().await;
    let created = ts
        .publish(
            "R",
            &[
                ("index.html", "<p>hi</p>"),
                ("sw.js", "self.onfetch = () => {};"),
            ],
        )
        .await;
    let id = created["artifact"]["id"].as_str().unwrap();
    let host = format!("{id}.localhost:{}", ts.addr.port());
    for path in [
        "/sw.js",
        "/_clax/v/1/sw.js",
        "/_clax/healthz",
        "/elsewhere.js",
    ] {
        let res = ts
            .client
            .get(format!("{}{path}", ts.base))
            .header("host", &host)
            .header("service-worker", "script")
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), 200, "{path}");
        assert_eq!(res.headers()["content-type"], "text/javascript");
        assert!(
            res.headers()["content-security-policy"]
                .to_str()
                .unwrap()
                .contains("connect-src 'self'")
        );
        let body = res.text().await.unwrap();
        assert_eq!(
            body,
            clax_http::content_policy::SERVICE_WORKER_KILL_SWITCH,
            "{path}"
        );
    }
    // Without the header the file is served as stored.
    let res = ts.site_get(id, "/sw.js").await;
    assert_eq!(res.text().await.unwrap(), "self.onfetch = () => {};");
}

/// What a page may fetch on its site host outside `/_clax/api/` takes only
/// GET and HEAD: nothing there accepts a write.
#[tokio::test]
async fn a_site_hosts_files_refuse_every_write() {
    let ts = TestServer::spawn().await;
    let created = ts.publish("R", &[("index.html", "<p>hi</p>")]).await;
    let id = created["artifact"]["id"].as_str().unwrap();
    let host = format!("{id}.localhost:{}", ts.addr.port());
    let cookie = ts.site_cookie(id).await;
    for path in [
        "/".to_string(),
        "/index.html".to_string(),
        "/_clax/v/1/".to_string(),
        "/_clax/bridge.js".to_string(),
        "/_clax/blob/01K6AB7D2E3F4G5H6J7K8M9N0P".to_string(),
        "/_clax/healthz".to_string(),
        "/api/artifacts".to_string(),
        format!("/api/artifacts/{id}/docs/a/b"),
    ] {
        for method in [
            reqwest::Method::POST,
            reqwest::Method::PUT,
            reqwest::Method::PATCH,
            reqwest::Method::DELETE,
        ] {
            let status = ts
                .client
                .request(method.clone(), format!("{}{path}", ts.base))
                .header("host", &host)
                .header("cookie", &cookie)
                .header("origin", format!("http://{host}"))
                .body("{}")
                .send()
                .await
                .unwrap()
                .status()
                .as_u16();
            assert!(status == 404 || status == 405, "{method} {path}: {status}");
        }
    }
}

#[tokio::test]
async fn redirects_are_relative() {
    let ts = TestServer::spawn().await;
    let created = ts.publish("R", &[("index.html", "<p>hi</p>")]).await;
    let id = created["artifact"]["id"].as_str().unwrap();
    let c = no_redirect_client();
    let res = c
        .get(format!("{}/_clax/v/1", ts.base))
        .header("host", format!("{id}.localhost"))
        .header("cookie", ts.site_cookie(id).await)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 308);
    assert_eq!(res.headers()["location"], "1/");
    let res = c
        .get(format!("{}/index.html", ts.base))
        .header("host", format!("{id}.localhost"))
        .header("cookie", ts.site_cookie(id).await)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 308);
    assert_eq!(res.headers()["location"], "./");
    let res = c
        .get(format!("{}/_clax/v/1/index.html", ts.base))
        .header("host", format!("{id}.localhost"))
        .header("cookie", ts.site_cookie(id).await)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 308);
    assert_eq!(res.headers()["location"], "./");
}

#[tokio::test]
async fn artifact_host_passes_blob_and_bridge_paths_to_router() {
    let ts = TestServer::spawn().await;
    let created = ts.publish("R", &[("index.html", "<p>hi</p>")]).await;
    let id = created["artifact"]["id"].as_str().unwrap();
    let host = format!("{id}.localhost");
    for path in ["/_blob/does-not-exist", "/_clax/x.js"] {
        let res = ts
            .client
            .get(format!("{}{path}", ts.base))
            .header("host", &host)
            .header("cookie", ts.site_cookie(id).await)
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), 404, "{path}");
        let v: serde_json::Value = res.json().await.expect(path);
        assert_eq!(v["error"]["code"], "not_found", "{path}");
    }
}

#[tokio::test]
async fn shell_routes_serve_ui_or_explain_missing_build() {
    let ts = TestServer::spawn().await;
    for path in ["/", "/a/7q3k9mzx2b4t", "/a/7q3k9mzx2b4t/v/2"] {
        let res = ts.get(path).await;
        let status = res.status().as_u16();
        assert!(status == 200 || status == 503, "{path} -> {status}");
        if status == 200 {
            assert!(
                res.headers()["content-type"]
                    .to_str()
                    .unwrap()
                    .starts_with("text/html")
            );
            // Both entries carry one viewer's data: no shared cache.
            assert_eq!(
                res.headers()["cache-control"],
                "private, no-cache",
                "{path}"
            );
        } else {
            assert_eq!(
                res.json::<serde_json::Value>().await.unwrap()["error"]["code"],
                "ui_not_built"
            );
        }
    }
    assert_eq!(ts.get("/_clax/does-not-exist.js").await.status(), 404);
}

#[tokio::test]
async fn every_page_path_under_an_artifact_serves_the_artifact_entry() {
    let ts = TestServer::spawn().await;
    let created = ts
        .publish(
            "R",
            &[("index.html", "<p>i</p>"), ("docs/about.html", "<p>a</p>")],
        )
        .await;
    let id = created["artifact"]["id"].as_str().unwrap();
    let shell = ts.get(&format!("/a/{id}")).await;
    let (status, body) = (shell.status(), shell.bytes().await.unwrap());
    for path in [
        format!("/a/{id}/about.html"),
        format!("/a/{id}/docs/about.html"),
        format!("/a/{id}/v/1/docs/about.html"),
        format!("/a/{id}/v/1/"),
        format!("/a/{id}/v/x.html"),
    ] {
        let res = ts.get(&path).await;
        assert_eq!(res.status(), status, "{path}");
        assert_eq!(
            without_frame(&res.bytes().await.unwrap()),
            without_frame(&body),
            "{path} is the artifact entry"
        );
    }
    // Content, the API, and the shell's own assets keep their routes.
    let res = ts.site_get(id, "/_clax/v/1/docs/about.html").await;
    assert!(
        res.text()
            .await
            .unwrap()
            .contains("data-file=\"docs/about.html\"")
    );
    assert_eq!(ts.get(&format!("/api/artifacts/{id}")).await.status(), 200);
    assert_eq!(ts.get("/_clax/does-not-exist.js").await.status(), 404);
    // An artifact origin serves content only.
    let res = ts
        .client
        .get(format!("{}/a/{id}/about.html", ts.base))
        .header("host", format!("{id}.localhost"))
        .header("cookie", ts.site_cookie(id).await)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 404);
}

const ABOUT: &str = "<!doctype html><html><head><title>About</title></head><body><h2>About</h2><a href=\"index.html\">back</a></body></html>";

#[tokio::test]
async fn supporting_html_files_are_wrapped_like_the_index_and_others_are_not() {
    let ts = TestServer::spawn().await;
    let created = ts
        .publish(
            "R",
            &[
                ("index.html", "<a href=\"about.html\">about</a>"),
                ("about.html", ABOUT),
                ("docs/part.htm", "<p>part</p>"),
                ("a.css", "p{}"),
                ("data.json", "{\"x\":1}"),
            ],
        )
        .await;
    let id = created["artifact"]["id"].as_str().unwrap();
    let index = ts.site_get(id, "/_clax/v/1/").await.text().await.unwrap();
    assert!(index.contains("data-file=\"index.html\""), "{index}");

    let res = ts.site_get(id, "/_clax/v/1/about.html").await;
    assert_eq!(res.status(), 200);
    assert_eq!(res.headers()["content-type"], "text/html; charset=utf-8");
    assert_eq!(res.headers()["cache-control"], "private, no-cache");
    let html = res.text().await.unwrap();
    assert_eq!(html.matches("/_clax/bridge.js").count(), 1, "{html}");
    // The bridge goes right after the doctype, before any page script.
    let tag = shell_tag(&ts, id, "about.html");
    assert!(
        html.starts_with(&format!(
            "<!doctype html>{tag}<html><head><title>About</title>"
        )),
        "{html}"
    );

    let part = ts
        .site_get(id, "/_clax/v/1/docs/part.htm")
        .await
        .text()
        .await
        .unwrap();
    // A fragment gets the skeleton, with the bridge first in its <head>.
    let tag = shell_tag(&ts, id, "docs/part.htm");
    assert!(
        part.starts_with(&format!(
            "<!doctype html><html><head>{tag}<meta charset=utf8>"
        )),
        "{part}"
    );
    assert!(part.contains("<body><p>part</p></body>"), "{part}");

    for (path, ct, body) in [
        ("a.css", "text/css", "p{}"),
        ("data.json", "application/json", "{\"x\":1}"),
    ] {
        let res = ts.site_get(id, &format!("/_clax/v/1/{path}")).await;
        assert_eq!(res.headers()["content-type"], ct, "{path}");
        assert_eq!(
            res.headers()["cache-control"],
            "private, max-age=31536000, immutable"
        );
        assert_eq!(res.text().await.unwrap(), body, "{path} untouched");
    }

    let host = format!("{id}.localhost");
    let res = ts
        .client
        .get(format!("{}/_clax/v/1/about.html", ts.base))
        .header("host", &host)
        .header("cookie", ts.site_cookie(id).await)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    assert_eq!(
        framing(&res),
        "frame-ancestors 'self' http://localhost http://127.0.0.1"
    );
    let html = res.text().await.unwrap();
    assert_eq!(html.matches("/_clax/bridge.js").count(), 1);
    assert!(html.contains("data-file=\"about.html\""));

    let raw = ts
        .get_authed(&format!("/api/artifacts/{id}/versions/1/files/about.html"))
        .await;
    assert_eq!(raw.status(), 200);
    assert_eq!(raw.text().await.unwrap(), ABOUT, "raw bytes stay unwrapped");
}

#[tokio::test]
async fn a_supporting_page_carrying_a_bridge_tag_is_served_with_one() {
    let ts = TestServer::spawn().await;
    let stale = "<!doctype html><html><body><script src=\"/_clax/bridge.js\" data-artifact=\"7q3k9mzx2b4t\" data-version=\"1\" data-contract=\"0.2.61\" data-file=\"about.html\"></script><p>x</p></body></html>";
    let created = ts
        .publish("R", &[("index.html", "<p>i</p>"), ("about.html", stale)])
        .await;
    let id = created["artifact"]["id"].as_str().unwrap();
    let html = ts
        .site_get(id, "/_clax/v/1/about.html")
        .await
        .text()
        .await
        .unwrap();
    assert_eq!(html.matches("/_clax/bridge.js").count(), 1, "{html}");
    assert!(html.contains(&format!("data-artifact=\"{id}\"")));
}

/// `GET path`, on `host` when given (a site host's with the owner's site
/// session), with `If-None-Match: etag` when given.
async fn get_on(
    ts: &TestServer,
    host: Option<&str>,
    path: &str,
    etag: Option<&str>,
) -> reqwest::Response {
    let mut req = ts.client.get(format!("{}{path}", ts.base));
    match host {
        Some(h) => {
            req = req.header("host", h);
            // A site host's: with a site session of the owner's.
            if let Some((id, _)) = h.split_once(".localhost") {
                req = req.header("cookie", ts.site_cookie(id).await);
            }
        }
        // The instance's: a browser of this machine's with no name.
        None => req = req.header("cookie", format!("clax_viewer={}", ts.local_browser())),
    }
    if let Some(e) = etag {
        req = req.header("if-none-match", e);
    }
    req.send().await.unwrap()
}

#[tokio::test]
async fn every_html_page_is_revalidated_and_answers_not_modified() {
    let ts = TestServer::spawn().await;
    let created = ts
        .publish(
            "R",
            &[
                ("index.html", "<p>i</p>"),
                ("about.html", "<!doctype html><body><p>a</p></body>"),
                ("a.css", "p{}"),
            ],
        )
        .await;
    let id = created["artifact"]["id"].as_str().unwrap();
    let host = format!("{id}.localhost");
    for (on, path) in [
        (Some(host.as_str()), "/".to_string()),
        (Some(host.as_str()), "/about.html".to_string()),
        (Some(host.as_str()), "/_clax/v/1/".to_string()),
        (Some(host.as_str()), "/_clax/v/1/about.html".to_string()),
    ] {
        let res = get_on(&ts, on, &path, None).await;
        assert_eq!(res.status(), 200, "{path}");
        assert_eq!(
            res.headers()["cache-control"],
            "private, no-cache",
            "{path}"
        );
        let etag = res.headers()["etag"].to_str().unwrap().to_string();
        assert!(etag.starts_with('"') && etag.ends_with('"'), "{etag}");
        let again = get_on(&ts, on, &path, Some(&etag)).await;
        assert_eq!(again.status(), 304, "{path}");
        assert_eq!(
            again.headers()["cache-control"],
            "private, no-cache",
            "{path}"
        );
        assert_eq!(again.headers()["etag"], etag.as_str(), "{path}");
        assert!(again.bytes().await.unwrap().is_empty());
        let other = get_on(&ts, on, &path, Some("\"elsewhere\"")).await;
        assert_eq!(other.status(), 200, "{path}");
    }
    let css = get_on(&ts, Some(host.as_str()), "/_clax/v/1/a.css", None).await;
    assert_eq!(
        css.headers()["cache-control"],
        "private, max-age=31536000, immutable"
    );
    let shell = ts.get("/").await;
    if shell.status() == 200 {
        assert_eq!(shell.headers()["cache-control"], "private, no-cache");
        let etag = shell.headers()["etag"].to_str().unwrap().to_string();
        assert_eq!(get_on(&ts, None, "/", Some(&etag)).await.status(), 304);
    }
}

#[tokio::test]
async fn the_bridge_is_named_by_version_and_only_the_versioned_url_is_immutable_in_release() {
    let ts = TestServer::spawn().await;
    let created = ts.publish("R", &[("index.html", "<p>i</p>")]).await;
    let id = created["artifact"]["id"].as_str().unwrap();
    let v = bridge_version(&*ts.web);
    let v = v.as_str();
    let html = ts.site_get(id, "/_clax/v/1/").await.text().await.unwrap();
    assert!(html.contains(&shell_tag(&ts, id, "index.html")), "{html}");
    let bare = ts.get("/_clax/bridge.js").await;
    if bare.status() == 404 {
        assert!(v.is_empty(), "no bridge built, no version");
        assert!(html.contains("<script src=\"/_clax/bridge.js\" "));
        return;
    }
    assert_eq!(v.len(), 12, "{v}");
    assert!(html.contains(&format!("<script src=\"/_clax/bridge.js?v={v}\" ")));
    assert_eq!(bare.headers()["cache-control"], "no-cache");
    let host = format!("{id}.localhost");
    for on in [None, Some(host.as_str())] {
        let res = get_on(&ts, on, &format!("/_clax/bridge.js?v={v}"), None).await;
        assert_eq!(res.status(), 200);
        // A debug build reads the bridge from disk, where it can change under
        // the same daemon: it is never immutable there.
        let expected = if cfg!(debug_assertions) {
            "no-cache"
        } else {
            "public, max-age=31536000, immutable"
        };
        assert_eq!(res.headers()["cache-control"], expected);
        assert!(res.headers().contains_key("etag"));
        assert_eq!(res.headers()["content-type"], "text/javascript");
        let stale = get_on(&ts, on, "/_clax/bridge.js?v=000000000000", None).await;
        assert_eq!(
            stale.headers()["cache-control"],
            "no-cache",
            "another version's URL"
        );
    }
}

#[tokio::test]
async fn wrapped_pages_are_cached_per_file_until_the_artifact_is_deleted() {
    let cache = std::sync::Arc::new(std::sync::Mutex::new(None));
    let slot = cache.clone();
    let ts = TestServer::spawn_with(move |s| {
        *slot.lock().unwrap() = Some(s.wrap_cache.clone());
    })
    .await;
    let cache = cache.lock().unwrap().clone().unwrap();
    let created = ts
        .publish(
            "R",
            &[
                ("index.html", "<p>index</p>"),
                ("about.html", "<p>about</p>"),
            ],
        )
        .await;
    let id = created["artifact"]["id"].as_str().unwrap();
    let get = |p: &'static str| {
        let url = format!("/_clax/v/1/{p}");
        let ts = &ts;
        async move { ts.site_get(id, &url).await.text().await.unwrap() }
    };
    assert!(get("").await.contains("<p>index</p>"));
    assert!(!cache.contains(id, 1, "about.html"));
    assert!(get("about.html").await.contains("<p>about</p>"));
    assert!(cache.contains(id, 1, "index.html") && cache.contains(id, 1, "about.html"));
    // Versions are immutable: a second serve comes from the cache, not the disk.
    let aid = clax_core::ArtifactId::parse(id).unwrap();
    let disk = ts
        .home
        .version_dir(&aid, 1)
        .join("files")
        .join("about.html");
    std::fs::write(&disk, "<p>changed</p>").unwrap();
    let again = get("about.html").await;
    assert!(again.contains("<p>about</p>") && !again.contains("changed"));
    assert!(
        get("").await.contains("<p>index</p>"),
        "each file keeps its own wrap"
    );
    let res = ts
        .authed(ts.client.delete(format!("{}/api/artifacts/{id}", ts.base)))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 204);
    assert!(!cache.contains(id, 1, "index.html") && !cache.contains(id, 1, "about.html"));
    assert_eq!(ts.site_get(id, "/_clax/v/1/about.html").await.status(), 401);
}

#[tokio::test]
async fn an_html_file_that_is_not_utf8_is_served_as_stored_and_remembered() {
    let cache = std::sync::Arc::new(std::sync::Mutex::new(None));
    let slot = cache.clone();
    let ts = TestServer::spawn_with(move |s| {
        *slot.lock().unwrap() = Some(s.wrap_cache.clone());
    })
    .await;
    let cache = cache.lock().unwrap().clone().unwrap();
    let res = ts
        .post_json(
            "/api/artifacts",
            serde_json::json!({"contract": "clax@1.0", "title": "L", "files": {
                "index.html": {"content": "<p>i</p>", "encoding": "utf8"},
                "latin1.html": {"content": "PHA+Y2Fm6TwvcD4=", "encoding": "base64"}
            }}),
        )
        .await;
    assert_eq!(res.status(), 201);
    let id = res.json::<serde_json::Value>().await.unwrap()["artifact"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    for _ in 0..2 {
        let res = ts.site_get(&id, "/_clax/v/1/latin1.html").await;
        assert_eq!(res.status(), 200);
        assert_eq!(
            res.headers()["cache-control"],
            "private, no-cache",
            "HTML is revalidated, wrapped or not"
        );
        let etag = res.headers()["etag"].to_str().unwrap().to_string();
        let again = ts
            .client
            .get(format!("{}/_clax/v/1/latin1.html", ts.base))
            .header("host", ts.site_host(&id))
            .header("cookie", ts.site_cookie(&id).await)
            .header("if-none-match", &etag)
            .send()
            .await
            .unwrap();
        assert_eq!(again.status(), 304);
        assert_eq!(again.headers()["cache-control"], "private, no-cache");
        assert_eq!(res.bytes().await.unwrap().as_ref(), b"<p>caf\xe9</p>");
        assert!(
            cache.contains(&id, 1, "latin1.html"),
            "the result is remembered, so the file is not read to find out again"
        );
    }
}

#[tokio::test]
async fn the_runtime_contract_type_definitions_are_served_as_text() {
    let ts = TestServer::spawn().await;
    let res = ts.get("/_clax/contract/0.2.61/db.d.ts").await;
    assert_eq!(res.status(), 200);
    assert_eq!(res.headers()["content-type"], "text/plain; charset=utf-8");
    let text = res.text().await.unwrap();
    assert_eq!(text, include_str!("../../../web/contract/0.2.61/db.d.ts"));
    // Clax's own contract version, with a level for a world site's visitors.
    let res = ts.get("/_clax/contract/0.3.0/db.d.ts").await;
    assert_eq!(res.status(), 200);
    let text = res.text().await.unwrap();
    assert_eq!(text, include_str!("../../../web/contract/0.3.0/db.d.ts"));
    assert!(text.contains("PUBLIC.") && !text.contains("organization-internal"));
    assert_eq!(
        ts.get("/_clax/contract/0.3.0/nope.d.ts").await.status(),
        404
    );
    // Clax's additions sit beside the unchanged files.
    let res = ts.get("/_clax/contract/clax-extensions.d.ts").await;
    assert_eq!(res.status(), 200);
    assert_eq!(res.headers()["content-type"], "text/plain; charset=utf-8");
    assert_eq!(
        res.text().await.unwrap(),
        include_str!("../../../web/contract/clax-extensions.d.ts")
    );
    for missing in [
        "/_clax/contract/0.2.61/clax-extensions.d.ts",
        "/_clax/contract/clax-extensions",
        "/_clax/contract/0.2.61/nope.d.ts",
        "/_clax/contract/0.2.61/",
        "/_clax/contract/0.2.60/db.d.ts",
    ] {
        assert_eq!(ts.get(missing).await.status(), 404, "{missing}");
    }
    // An artifact's own origin reaches it too, like the other `/_clax` assets.
    let created = ts.publish("R", &[("index.html", "<p>hi</p>")]).await;
    let id = created["artifact"]["id"].as_str().unwrap();
    let res = get_on(
        &ts,
        Some(&format!("{id}.localhost")),
        "/_clax/contract/0.2.61/user.d.ts",
        None,
    )
    .await;
    assert_eq!(res.status(), 200);
}

/// Clax's own contract, the root and each capability versioned apart, is
/// served at `/_clax/contract/<name>/<major>.<minor>/<name>.d.ts` for each
/// version `web/contract/versions.json` names, beside the 0.3.0 files.
#[tokio::test]
async fn the_versioned_clax_contracts_are_served_as_text() {
    let ts = TestServer::spawn().await;
    for (path, want) in [
        (
            "/_clax/contract/clax/1.0/clax.d.ts",
            include_str!("../../../web/contract/clax/1.0/clax.d.ts"),
        ),
        (
            "/_clax/contract/db/1.0/db.d.ts",
            include_str!("../../../web/contract/db/1.0/db.d.ts"),
        ),
        (
            "/_clax/contract/net/1.0/net.d.ts",
            include_str!("../../../web/contract/net/1.0/net.d.ts"),
        ),
        (
            "/_clax/contract/0.3.0/claude.d.ts",
            include_str!("../../../web/contract/0.3.0/claude.d.ts"),
        ),
    ] {
        let res = ts.get(path).await;
        assert_eq!(res.status(), 200, "{path}");
        assert_eq!(res.headers()["content-type"], "text/plain; charset=utf-8");
        assert_eq!(res.text().await.unwrap(), want, "{path}");
    }
    for missing in [
        "/_clax/contract/db/9.0/db.d.ts",
        "/_clax/contract/db/1.0/room.d.ts",
        "/_clax/contract/files/1.0/files.d.ts",
        "/_clax/contract/clax/1.0/",
        "/_clax/contract/versions.json",
    ] {
        assert_eq!(ts.get(missing).await.status(), 404, "{missing}");
    }
}

/// A local daemon serves this machine alone: a browser of another machine
/// that is no connected person's reads nothing, not the shell's page, not
/// the API, not an artifact's site (`clax_http::identity::local_peers`).
#[tokio::test]
async fn a_lan_viewer_is_refused() {
    let ts = TestServer::spawn().await;
    let id = ts.publish("R", &[("index.html", "<p>hi</p>")]).await["artifact"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let (lan, base) = ts.lan();
    let site = ts.site_host(&id);
    let paths: [(&str, String, Option<&str>); 5] = [
        ("shell page", format!("/a/{id}"), None),
        ("artifact", format!("/api/artifacts/{id}"), None),
        ("threads", format!("/api/artifacts/{id}/threads"), None),
        ("site root", "/".to_string(), Some(site.as_str())),
        (
            "handshake",
            "/_clax/session/start?next=%2F".to_string(),
            Some(site.as_str()),
        ),
    ];
    for peer in [None, Some("192.168.1.2")] {
        for (what, path, host) in &paths {
            let mut req = lan.get(format!("{base}{path}"));
            if let Some(h) = host {
                req = req.header("host", *h);
            }
            if let Some(p) = peer {
                req = req.header(clax_testkit::PEER_HEADER, p);
            }
            let res = req.send().await.unwrap();
            assert_eq!(res.status(), 403, "{what} from {peer:?}");
            let v: serde_json::Value = res.json().await.unwrap();
            assert_eq!(v["error"]["code"], "forbidden_host", "{what} from {peer:?}");
        }
    }
    // The same from this machine.
    for (what, path, host) in &paths {
        let res = match host {
            Some(_) if path == "/" => ts.site_get(&id, path).await,
            Some(h) => ts
                .client
                .get(format!("{}{path}", ts.base))
                .header("host", *h)
                .send()
                .await
                .unwrap(),
            None => ts.get(path).await,
        };
        assert!(res.status().is_success(), "{what}: {}", res.status());
    }
}
