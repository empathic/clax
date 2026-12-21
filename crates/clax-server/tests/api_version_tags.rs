//! Version tags: per-version freeform labels via `POST`/`PUT`/`PATCH`/`DELETE
//! /api/artifacts/{aid}/versions/{n}/tags`, atomic publish-time `version_tags`,
//! `GET /api/artifacts/{aid}/versions?tag=` filtering, authorization matrix
//! (local + hosted), multi-person visibility isolation, and `version_tags`
//! stream event routing.

use clax_core::working::ManualClock;
use clax_testkit::TestServer;
use clax_testkit::people::World;
use reqwest::header::{COOKIE, HOST, ORIGIN, SET_COOKIE};
use serde_json::{Value, json};
use std::sync::Arc;

async fn json_of(r: reqwest::Response) -> (u16, Value) {
    let s = r.status().as_u16();
    let text = r.text().await.unwrap();
    (s, serde_json::from_str(&text).unwrap_or(json!(text)))
}

fn code(v: &Value) -> &str {
    v["error"]["code"].as_str().unwrap_or_default()
}

async fn owner(ts: &TestServer, method: &str, path: &str, body: Option<Value>) -> (u16, Value) {
    let mut r = ts.authed(ts.client.request(
        reqwest::Method::from_bytes(method.as_bytes()).unwrap(),
        format!("{}{path}", ts.base),
    ));
    if let Some(b) = body {
        r = r.json(&b);
    }
    json_of(r.send().await.unwrap()).await
}

async fn browser(
    ts: &TestServer,
    cookie: &str,
    origin: Option<&str>,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let mut r = ts
        .client
        .request(
            reqwest::Method::from_bytes(method.as_bytes()).unwrap(),
            format!("{}{path}", ts.base),
        )
        .header("cookie", cookie);
    if let Some(o) = origin {
        r = r.header("origin", o);
    }
    if let Some(b) = body {
        r = r.json(&b);
    }
    json_of(r.send().await.unwrap()).await
}

async fn new_artifact(ts: &TestServer, title: &str) -> String {
    ts.publish(title, &[("index.html", "<p>v1</p>")]).await["artifact"]["id"]
        .as_str()
        .unwrap()
        .to_string()
}

#[tokio::test]
async fn version_tags_crud_validation_publish_and_filtering() {
    let ts = TestServer::spawn().await;
    // Publish v1 atomically with version_tags.
    let (s, created) = owner(
        &ts,
        "POST",
        "/api/artifacts",
        Some(json!({
            "title": "Release notes",
            "contract": "clax@1.0",
            "files": {"index.html": {"content": "<p>v1</p>", "encoding": "utf8"}},
            "version_tags": ["  v1.0  ", "Client-Demo", "V1.0"]
        })),
    )
    .await;
    assert_eq!(s, 201, "{created}");
    let aid = created["artifact"]["id"].as_str().unwrap().to_string();
    assert_eq!(created["version"]["tags"], json!(["Client-Demo", "v1.0"]));

    // Invalid version_tags reject upfront before writing any version.
    let (s, bad) = owner(
        &ts,
        "POST",
        &format!("/api/artifacts/{aid}/versions"),
        Some(json!({
            "files": {"index.html": {"content": "<p>v2</p>", "encoding": "utf8"}},
            "version_tags": ["ok", "bad/slash"]
        })),
    )
    .await;
    assert_eq!((s, code(&bad)), (400, "invalid_tag"), "{bad}");
    let (_, after_bad) = owner(&ts, "GET", &format!("/api/artifacts/{aid}"), None).await;
    assert_eq!(after_bad["artifact"]["current_version"], 1);

    // Publish v2 with a tag.
    let (s, v2) = owner(
        &ts,
        "POST",
        &format!("/api/artifacts/{aid}/versions"),
        Some(json!({
            "if_version": 1,
            "files": {"index.html": {"content": "<p>v2</p>", "encoding": "utf8"}},
            "version_tags": ["v2.0-rc.1"]
        })),
    )
    .await;
    assert_eq!(s, 201, "{v2}");
    assert_eq!(v2["version"]["n"], 2);
    assert_eq!(v2["version"]["tags"], json!(["v2.0-rc.1"]));

    // POST adds a tag (with spaces) and is idempotent case-insensitively.
    let (s, r) = owner(
        &ts,
        "POST",
        &format!("/api/artifacts/{aid}/versions/2/tags"),
        Some(json!({"tag": "ready for review"})),
    )
    .await;
    assert_eq!(s, 200, "{r}");
    assert_eq!(r["changed"], true);
    assert_eq!(r["tags"], json!(["ready for review", "v2.0-rc.1"]));

    let (s, r) = owner(
        &ts,
        "POST",
        &format!("/api/artifacts/{aid}/versions/2/tags"),
        Some(json!({"tag": "READY FOR REVIEW"})),
    )
    .await;
    assert_eq!(s, 200, "{r}");
    assert_eq!(r["changed"], false);
    assert_eq!(r["tags"], json!(["ready for review", "v2.0-rc.1"]));

    // DELETE handles percent-encoded spaces and dots, and is idempotent when absent.
    let (s, r) = owner(
        &ts,
        "DELETE",
        &format!("/api/artifacts/{aid}/versions/2/tags/ready%20for%20review"),
        None,
    )
    .await;
    assert_eq!(s, 200, "{r}");
    assert_eq!(r["changed"], true);
    assert_eq!(r["tags"], json!(["v2.0-rc.1"]));

    let (s, r) = owner(
        &ts,
        "DELETE",
        &format!("/api/artifacts/{aid}/versions/2/tags/ready%20for%20review"),
        None,
    )
    .await;
    assert_eq!(s, 200, "{r}");
    assert_eq!(r["changed"], false);

    // PATCH adds and removes in one transaction.
    let (s, r) = owner(
        &ts,
        "PATCH",
        &format!("/api/artifacts/{aid}/versions/2/tags"),
        Some(json!({"add": ["demo", "Client-Demo"], "remove": ["V2.0-RC.1"]})),
    )
    .await;
    assert_eq!(s, 200, "{r}");
    assert_eq!(r["changed"], true);
    assert_eq!(r["tags"], json!(["Client-Demo", "demo"]));

    // GET /versions?tag= filters case-insensitively with repeatable AND semantics.
    let (s, list) = owner(
        &ts,
        "GET",
        &format!("/api/artifacts/{aid}/versions?tag=client-demo"),
        None,
    )
    .await;
    assert_eq!(s, 200, "{list}");
    let ns: Vec<u64> = list["versions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["n"].as_u64().unwrap())
        .collect();
    assert_eq!(ns, vec![1, 2]);

    let (s, list) = owner(
        &ts,
        "GET",
        &format!("/api/artifacts/{aid}/versions?tag=client-demo&tag=DEMO"),
        None,
    )
    .await;
    assert_eq!(s, 200, "{list}");
    let ns: Vec<u64> = list["versions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["n"].as_u64().unwrap())
        .collect();
    assert_eq!(ns, vec![2]);

    // PUT replaces all tags; [] clears them.
    let (s, r) = owner(
        &ts,
        "PUT",
        &format!("/api/artifacts/{aid}/versions/2/tags"),
        Some(json!({"tags": ["shipped"]})),
    )
    .await;
    assert_eq!(s, 200, "{r}");
    assert_eq!(r["tags"], json!(["shipped"]));

    let (s, r) = owner(
        &ts,
        "PUT",
        &format!("/api/artifacts/{aid}/versions/2/tags"),
        Some(json!({"tags": []})),
    )
    .await;
    assert_eq!(s, 200, "{r}");
    assert_eq!(r["tags"], json!([]));
    assert_eq!(r["changed"], true);

    // Validation & 404 cases.
    for (method, path, body, want_status, want_code) in [
        (
            "POST",
            format!("/api/artifacts/{aid}/versions/1/tags"),
            Some(json!({"tag": "   "})),
            400,
            "invalid_tag",
        ),
        (
            "POST",
            format!("/api/artifacts/{aid}/versions/1/tags"),
            Some(json!({"tag": "a\u{200b}b"})),
            400,
            "invalid_tag",
        ),
        (
            "POST",
            format!("/api/artifacts/{aid}/versions/1/tags"),
            Some(json!({"tag": "x".repeat(65)})),
            400,
            "invalid_tag",
        ),
        (
            "PUT",
            format!("/api/artifacts/{aid}/versions/1/tags"),
            Some(json!({"tags": (0..21).map(|i| format!("t{i}")).collect::<Vec<_>>()})),
            400,
            "too_many_tags",
        ),
        (
            "POST",
            format!("/api/artifacts/{aid}/versions/99/tags"),
            Some(json!({"tag": "ok"})),
            404,
            "not_found",
        ),
        (
            "POST",
            "/api/artifacts/zzzzzzzzzzzz/versions/1/tags".to_string(),
            Some(json!({"tag": "ok"})),
            404,
            "not_found",
        ),
        (
            "POST",
            format!("/api/artifacts/{aid}/versions/1/tags"),
            Some(json!({"tag": "ok", "extra": 1})),
            400,
            "invalid_json",
        ),
    ] {
        let (s, v) = owner(&ts, method, &path, body).await;
        assert_eq!(
            (s, code(&v)),
            (want_status, want_code),
            "{method} {path}: {v}"
        );
    }
}

#[tokio::test]
async fn auth_matrix_local_csrf_agents_and_hosted_members() {
    // 1. Local daemon: owner, owner browser (same-origin vs cross-origin),
    // anonymous, viewer, editor agent (with/without session), reader agent.
    let w = World::two_people().await;
    let ts = &w.ts;
    let aid = new_artifact(ts, "Auth test").await;
    let path = format!("/api/artifacts/{aid}/versions/1/tags");

    // Anonymous -> 401.
    let (s, _) = json_of(
        ts.client
            .post(format!("{}{path}", ts.base))
            .json(&json!({"tag": "anon"}))
            .send()
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(s, 401);

    // Cross-origin request is refused (403 forbidden_origin); same-origin owner browser allowed.
    let (s, v) = json_of(
        ts.authed(ts.client.post(format!("{}{path}", ts.base)))
            .header("origin", "https://evil.example")
            .json(&json!({"tag": "csrf"}))
            .send()
            .await
            .unwrap(),
    )
    .await;
    assert_eq!((s, code(&v)), (403, "forbidden_origin"), "{v}");

    let owner_cookie = ts.owner_cookie();
    let (s, v) = browser(
        ts,
        &owner_cookie,
        Some(&ts.base),
        "POST",
        &path,
        Some(json!({"tag": "owner-browser"})),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["tags"], json!(["owner-browser"]));

    // Guest viewer -> 403 not_permitted.
    let gil = ts.viewer(Some("Gil")).await;
    let (s, v) = browser(
        ts,
        &format!("clax_viewer={}", gil.cookie),
        Some(&ts.base),
        "POST",
        &path,
        Some(json!({"tag": "guest"})),
    )
    .await;
    assert_eq!((s, code(&v)), (403, "not_permitted"), "{v}");

    // Collaborator person agent cannot edit owner's artifact (403 not_permitted),
    // but can edit its own artifact with a session (and gets 400 no_session without one).
    let (s, v) = json_of(
        w.sam
            .agent(
                "POST",
                &path,
                Some(&w.sam_session),
                Some(json!({"tag": "sam-on-owner"})),
            )
            .await,
    )
    .await;
    assert_eq!((s, code(&v)), (403, "not_permitted"), "{v}");

    let (s, created_sam) = json_of(
        w.sam
            .agent(
                "POST",
                "/api/artifacts",
                Some(&w.sam_session),
                Some(json!({
                    "title": "Sam's",
                    "contract": "clax@1.0",
                    "files": {"index.html": {"content": "<p>s</p>", "encoding": "utf8"}}
                })),
            )
            .await,
    )
    .await;
    assert_eq!(s, 201, "{created_sam}");
    let sam_aid = created_sam["artifact"]["id"].as_str().unwrap().to_string();
    let sam_path = format!("/api/artifacts/{sam_aid}/versions/1/tags");

    let (s, v) = json_of(
        w.sam
            .agent("POST", &sam_path, None, Some(json!({"tag": "nosess"})))
            .await,
    )
    .await;
    assert_eq!((s, code(&v)), (400, "no_session"), "{v}");

    let (s, v) = json_of(
        w.sam
            .agent(
                "POST",
                &sam_path,
                Some(&w.sam_session),
                Some(json!({"tag": "sam-agent"})),
            )
            .await,
    )
    .await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["tags"], json!(["sam-agent"]));

    // Read-only agent -> 403 not_permitted.
    let rae = ts.connect_person("Rae", "clax:reader").await;
    let rae_sess = rae.register("claude", "rae-1").await["id"]
        .as_str()
        .unwrap()
        .to_string();
    let (s, v) = json_of(
        rae.agent(
            "POST",
            &path,
            Some(&rae_sess),
            Some(json!({"tag": "rae-agent"})),
        )
        .await,
    )
    .await;
    assert_eq!((s, code(&v)), (403, "not_permitted"), "{v}");

    // 2. Hosted mode: owner, editor share member, commenter share member, guest.
    const SECRET: &str = "hosted-secret";
    let clock = Arc::new(ManualClock::at("2026-10-12T10:00:00Z"));
    let hts = TestServer::spawn_hosted(clock, Some(SECRET)).await;
    let origin = format!("http://localhost:{}", hts.addr.port());
    let host = format!("localhost:{}", hts.addr.port());

    let h_req = |cookie: Option<&str>, method: reqwest::Method, p: &str| {
        let mut r = hts
            .client
            .request(method.clone(), format!("{}{p}", hts.base))
            .header(HOST, &host);
        if method != reqwest::Method::GET {
            r = r.header(ORIGIN, &origin);
        }
        if let Some(c) = cookie {
            r = r.header(COOKIE, format!("clax_session={c}"));
        }
        r
    };
    let sign_in = |res: reqwest::Response| async move {
        let cookie = res
            .headers()
            .get(SET_COOKIE)
            .unwrap()
            .to_str()
            .unwrap()
            .strip_prefix("clax_session=")
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_string();
        let (s, v) = json_of(res).await;
        assert_eq!(s, 200, "{v}");
        cookie
    };

    // Owner setup.
    let owner_c = sign_in(
        h_req(None, reqwest::Method::POST, "/api/hosted/setup")
            .json(&json!({"secret": SECRET, "name": "Ada"}))
            .send()
            .await
            .unwrap(),
    )
    .await;

    // Invite two members (default rights: own space only).
    let mut member_cookies = Vec::new();
    let mut member_ids = Vec::new();
    for name in ["EditorMember", "CommenterMember"] {
        let (s, inv) = json_of(
            h_req(Some(&owner_c), reqwest::Method::POST, "/api/people/invites")
                .json(&json!({"name": name}))
                .send()
                .await
                .unwrap(),
        )
        .await;
        assert_eq!(s, 201, "{inv}");
        let inv_code = inv["invite"]["url"]
            .as_str()
            .unwrap()
            .rsplit('/')
            .next()
            .unwrap();
        let c = sign_in(
            h_req(
                None,
                reqwest::Method::POST,
                &format!("/api/hosted/invites/{inv_code}/accept"),
            )
            .json(&json!({}))
            .send()
            .await
            .unwrap(),
        )
        .await;
        let (s, me) = json_of(
            h_req(Some(&c), reqwest::Method::GET, "/api/viewers/me")
                .send()
                .await
                .unwrap(),
        )
        .await;
        assert_eq!(s, 200, "{me}");
        member_ids.push(me["viewer"]["public_id"].as_str().unwrap().to_string());
        member_cookies.push(c);
    }

    // Owner publishes an artifact.
    let haid = hts.publish("Hosted", &[("index.html", "<p>h</p>")]).await["artifact"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let hpath = format!("/api/artifacts/{haid}/versions/1/tags");

    // Share with EditorMember as editor, CommenterMember as commenter.
    for (pid, access) in [(&member_ids[0], "editor"), (&member_ids[1], "commenter")] {
        let (s, v) = json_of(
            h_req(
                Some(&owner_c),
                reqwest::Method::PUT,
                &format!("/api/hosted/artifacts/{haid}/shares"),
            )
            .json(&json!({"person": pid, "access": access}))
            .send()
            .await
            .unwrap(),
        )
        .await;
        assert_eq!(s, 200, "{v}");
    }

    // Editor member CAN tag versions.
    let (s, v) = json_of(
        h_req(Some(&member_cookies[0]), reqwest::Method::POST, &hpath)
            .json(&json!({"tag": "from-editor"}))
            .send()
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["tags"], json!(["from-editor"]));

    // Commenter member CANNOT tag versions (403 not_permitted, NOT bypassed by member_need!).
    let (s, v) = json_of(
        h_req(Some(&member_cookies[1]), reqwest::Method::POST, &hpath)
            .json(&json!({"tag": "from-commenter"}))
            .send()
            .await
            .unwrap(),
    )
    .await;
    assert_eq!((s, code(&v)), (403, "not_permitted"), "{v}");

    // Guest viewer CANNOT tag versions.
    let (s, _) = json_of(
        h_req(None, reqwest::Method::POST, &hpath)
            .json(&json!({"tag": "from-guest"}))
            .send()
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(s, 401);
}

#[tokio::test]
async fn unapproved_persons_version_tags_are_hidden_from_other_agents() {
    let w = World::two_people().await;
    let ts = &w.ts;
    // Mia's own artifact: Mia can edit it, and the owner can edit it.
    let aid = w.scratch.artifact.clone();

    // Owner adds "owner-tag"; Mia (unapproved by Alex) adds "mia-secret".
    let (s, _) = owner(
        ts,
        "POST",
        &format!("/api/artifacts/{aid}/versions/1/tags"),
        Some(json!({"tag": "owner-tag"})),
    )
    .await;
    assert_eq!(s, 200);
    let (s, v) = json_of(
        w.mia
            .agent(
                "POST",
                &format!("/api/artifacts/{aid}/versions/1/tags"),
                Some(&w.mia_session),
                Some(json!({"tag": "mia-secret"})),
            )
            .await,
    )
    .await;
    assert_eq!(s, 200, "{v}");

    // Owner sees both tags.
    let (_, ov) = owner(ts, "GET", &format!("/api/artifacts/{aid}/versions/1"), None).await;
    assert_eq!(ov["version"]["tags"], json!(["mia-secret", "owner-tag"]));

    // Connect Dana with clax:full (read+update everywhere) who approves the owner
    // (so owner-tag is visible) but has NOT approved Mia.
    let alex = ts.connect_person("Dana", "clax:full").await;
    let alex_sess = alex.register("claude", "alex-1").await["id"]
        .as_str()
        .unwrap()
        .to_string();
    let alex_pid = ts
        .store
        .viewer_of_grant(&alex.grant_id())
        .unwrap()
        .public_id;
    let st = ts.store.clone();
    tokio::task::spawn_blocking(move || {
        let owner_pid = st.owner_viewer(false).unwrap().public_id;
        st.approve(
            &clax_core::audit::AuditCtx::DAEMON,
            Some(&alex_pid),
            &owner_pid,
            clax_store::approvals::Scope::Everywhere,
            clax_store::approvals::Via::Shell,
        )
        .unwrap();
    })
    .await
    .unwrap();

    // Alex's agent sees ONLY "owner-tag" on GET /artifacts/{aid}, /versions, /versions/1.
    let (s, art) = json_of(
        alex.get(Some(&alex_sess), &format!("/api/artifacts/{aid}"))
            .await,
    )
    .await;
    assert_eq!(s, 200, "{art}");
    let v1 = art["versions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["n"] == 1)
        .unwrap();
    assert_eq!(v1["tags"], json!(["owner-tag"]));

    let (s, vers) = json_of(
        alex.get(Some(&alex_sess), &format!("/api/artifacts/{aid}/versions"))
            .await,
    )
    .await;
    assert_eq!(s, 200, "{vers}");
    let v1 = vers["versions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["n"] == 1)
        .unwrap();
    assert_eq!(v1["tags"], json!(["owner-tag"]));

    let (s, one) = json_of(
        alex.get(
            Some(&alex_sess),
            &format!("/api/artifacts/{aid}/versions/1"),
        )
        .await,
    )
    .await;
    assert_eq!(s, 200, "{one}");
    assert_eq!(one["version"]["tags"], json!(["owner-tag"]));

    // ?tag=mia-secret returns NO versions to Alex (filter applies AFTER Vis!).
    let (s, filtered) = json_of(
        alex.get(
            Some(&alex_sess),
            &format!("/api/artifacts/{aid}/versions?tag=mia-secret"),
        )
        .await,
    )
    .await;
    assert_eq!(s, 200, "{filtered}");
    assert_eq!(filtered["versions"], json!([]));

    // Deleting a tag Alex cannot see must report changed: false (no existence oracle).
    let (s, del) = json_of(
        alex.agent(
            "DELETE",
            &format!("/api/artifacts/{aid}/versions/1/tags/mia-secret"),
            Some(&alex_sess),
            None,
        )
        .await,
    )
    .await;
    assert_eq!(s, 200, "{del}");
    assert_eq!(del["changed"], false);
    assert_eq!(del["tags"], json!(["owner-tag"]));
}

#[tokio::test]
async fn version_tags_stream_routes_only_to_artifact_and_carries_no_tag_text() {
    let ts = TestServer::spawn().await;
    let aid = new_artifact(&ts, "Stream test").await;
    let mut page = ts.stream_as_owner(&[&format!("artifact:{aid}")]).await;
    let mut gallery = ts.stream_as_owner(&["gallery"]).await;

    // Adding a tag emits `version_tags` on `artifact:{aid}` with no tag text.
    let (s, r) = owner(
        &ts,
        "POST",
        &format!("/api/artifacts/{aid}/versions/1/tags"),
        Some(json!({"tag": "secret-label"})),
    )
    .await;
    assert_eq!(s, 200, "{r}");
    let ev = page.next_named("version_tags").await;
    assert_eq!(ev["artifact_id"], json!(aid), "{ev}");
    assert_eq!(ev["version"], json!(1), "{ev}");
    assert!(
        !ev.to_string().contains("secret-label"),
        "stream event must not carry tag text: {ev}"
    );

    // No-op mutation emits nothing, and gallery never sees `version_tags`:
    // publish v2 as a deterministic sentinel and assert gallery's very next
    // event is `version` (not `version_tags`).
    let (s, r) = owner(
        &ts,
        "POST",
        &format!("/api/artifacts/{aid}/versions/1/tags"),
        Some(json!({"tag": "SECRET-LABEL"})),
    )
    .await;
    assert_eq!((s, r["changed"].as_bool()), (200, Some(false)));

    let (s, _) = owner(
        &ts,
        "POST",
        &format!("/api/artifacts/{aid}/versions"),
        Some(json!({
            "if_version": 1,
            "files": {"index.html": {"content": "<p>v2</p>", "encoding": "utf8"}}
        })),
    )
    .await;
    assert_eq!(s, 201);

    let (g_name, g_data) = gallery.next().await;
    assert_eq!(
        g_name, "version",
        "gallery must not see version_tags: {g_data}"
    );
    let (p_name, p_data) = page.next().await;
    assert_eq!(
        p_name, "version",
        "no-op tag add must not emit version_tags: {p_data}"
    );
}
