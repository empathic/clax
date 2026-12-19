use clax_testkit::TestServer;
use serde_json::{Value, json};

async fn register(ts: &TestServer, body: Value) -> Value {
    let res = ts.post_json("/api/sessions", body).await;
    assert_eq!(res.status(), 201, "{}", res.text().await.unwrap());
    res.json::<Value>().await.unwrap()["session"].clone()
}

async fn publish_as(ts: &TestServer, session: Option<&str>) -> reqwest::Response {
    let mut req =
        ts.client
            .post(format!("{}/api/artifacts", ts.base))
            .json(&json!({"contract": "clax@1.0",
                "title": "T",
                "files": {"index.html": {"content": "<p>", "encoding": "utf8"}}
            }));
    if let Some(s) = session {
        req = req.header("X-Clax-Session", s);
    }
    ts.authed(req).send().await.unwrap()
}

#[tokio::test]
async fn register_heartbeat_end_roundtrip() {
    let ts = TestServer::spawn().await;
    let s = register(
        &ts,
        json!({"harness": "claude", "harness_session_id": "h1", "cwd": "/w", "pid": 10, "parent_pid": 5}),
    )
    .await;
    let id = s["id"].as_str().unwrap().to_string();
    assert_eq!(s["harness"], "claude");
    assert_eq!(s["ended_at"], Value::Null);
    // Registering the same harness session again returns the same row.
    let again = register(
        &ts,
        json!({"harness": "claude", "harness_session_id": "h1", "cwd": "/w", "pid": 11}),
    )
    .await;
    assert_eq!(again["id"], id);
    assert_eq!(again["pid"], 11);

    let res = ts
        .authed(ts.client.patch(format!("{}/api/sessions/{id}", ts.base)))
        .json(&json!({"heartbeat": true}))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    let beat: Value = res.json().await.unwrap();
    assert!(beat["session"]["last_seen_at"].as_str() >= s["last_seen_at"].as_str());

    let live: Value = ts
        .get_authed("/api/sessions?live=true")
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(live["sessions"].as_array().unwrap().len(), 1);

    let res = ts
        .authed(ts.client.patch(format!("{}/api/sessions/{id}", ts.base)))
        .json(&json!({"ended": true}))
        .send()
        .await
        .unwrap();
    assert!(res.json::<Value>().await.unwrap()["session"]["ended_at"].is_string());
    let live: Value = ts
        .get_authed("/api/sessions?live=true")
        .await
        .json()
        .await
        .unwrap();
    assert!(live["sessions"].as_array().unwrap().is_empty());
    let all: Value = ts.get_authed("/api/sessions").await.json().await.unwrap();
    assert_eq!(all["sessions"].as_array().unwrap().len(), 1);
    let one: Value = ts
        .get_authed(&format!("/api/sessions/{id}"))
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(one["session"]["id"], id);
}

#[tokio::test]
async fn write_routes_need_the_token_and_bad_input_is_json_400() {
    let ts = TestServer::spawn().await;
    let res = ts
        .client
        .post(format!("{}/api/sessions", ts.base))
        .json(&json!({"harness": "codex", "cwd": "/"}))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 401);
    let res = ts.post_json("/api/sessions", json!({"cwd": "/"})).await;
    assert_eq!(res.status(), 400);
    assert_eq!(
        res.json::<Value>().await.unwrap()["error"]["code"],
        "invalid_json"
    );
    let s = register(&ts, json!({"harness": "codex", "cwd": "/"})).await;
    let res = ts
        .authed(ts.client.patch(format!(
            "{}/api/sessions/{}",
            ts.base,
            s["id"].as_str().unwrap()
        )))
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 400);
    assert_eq!(ts.get_authed("/api/sessions/nope").await.status(), 404);
}

#[tokio::test]
async fn join_by_parent_pid_meets_the_shim_in_either_order() {
    let ts = TestServer::spawn().await;
    let shim = register(
        &ts,
        json!({"harness": "claude", "cwd": "/w", "pid": 10, "parent_pid": 5}),
    )
    .await;
    let res = ts
        .post_json(
            "/api/sessions/join",
            json!({"harness": "claude", "parent_pid": 5, "harness_session_id": "h1"}),
        )
        .await;
    assert_eq!(res.status(), 200);
    let joined = res.json::<Value>().await.unwrap()["session"].clone();
    assert_eq!(joined["id"], shim["id"]);
    assert_eq!(joined["harness_session_id"], "h1");

    let hook = ts
        .post_json(
            "/api/sessions/join",
            json!({"harness": "codex", "parent_pid": 6, "harness_session_id": "c1"}),
        )
        .await
        .json::<Value>()
        .await
        .unwrap()["session"]
        .clone();
    let adopted = register(
        &ts,
        json!({"harness": "codex", "cwd": "/w", "pid": 20, "parent_pid": 6}),
    )
    .await;
    assert_eq!(adopted["id"], hook["id"]);
    assert_eq!(adopted["pid"], 20);
    assert_eq!(
        adopted["cwd"], "/w",
        "the shim's cwd fills the hook-only row"
    );

    let res = ts
        .post_json(
            "/api/sessions/join",
            json!({"harness": "pi", "parent_pid": 9, "harness_session_id": "p1", "cwd": "/hook"}),
        )
        .await;
    assert_eq!(res.status(), 200);
    assert_eq!(
        res.json::<Value>().await.unwrap()["session"]["cwd"],
        "/hook"
    );
}

#[tokio::test]
async fn publish_with_session_header_attributes_owner_and_versions() {
    let ts = TestServer::spawn().await;
    let s = register(&ts, json!({"harness": "claude", "cwd": "/w"})).await;
    let sid = s["id"].as_str().unwrap();
    let res = publish_as(&ts, Some(sid)).await;
    assert_eq!(res.status(), 201);
    let created: Value = res.json().await.unwrap();
    let aid = created["artifact"]["id"].as_str().unwrap().to_string();
    assert_eq!(created["artifact"]["owner_session_id"], sid);
    assert_eq!(created["version"]["session_id"], sid);

    // A second session publishing v2 is recorded on the version, not as owner.
    let other = register(&ts, json!({"harness": "codex", "cwd": "/w"})).await;
    let oid = other["id"].as_str().unwrap();
    let res = ts
        .authed(ts.client.post(format!("{}/api/artifacts/{aid}/versions", ts.base)))
        .header("X-Clax-Session", oid)
        .json(&json!({"if_version": 1, "files": {"index.html": {"content": "<p>2", "encoding": "utf8"}}}))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 201);
    let v2: Value = res.json().await.unwrap();
    assert_eq!(v2["version"]["session_id"], oid);
    assert_eq!(v2["artifact"]["owner_session_id"], sid);

    let got: Value = ts
        .get_authed(&format!("/api/artifacts/{aid}"))
        .await
        .json()
        .await
        .unwrap();
    assert!(got.get("owner_session").is_none(), "{got}");
    assert_eq!(got["artifact"]["owner_session_id"], sid);
    assert_eq!(got["artifact"]["owner_live"], true);
    assert_eq!(got["artifact"]["owner_harness"], "claude");
    // The owner session's agent name (spec 2026-10-08 §11), where the shell showed the harness.
    assert!(got["artifact"]["owner_name"].is_string(), "{got}");
    let list: Value = ts.get("/api/artifacts").await.json().await.unwrap();
    assert_eq!(list["artifacts"][0]["owner_live"], true);
    assert_eq!(list["artifacts"][0]["owner_harness"], "claude");

    ts.authed(ts.client.patch(format!("{}/api/sessions/{sid}", ts.base)))
        .json(&json!({"ended": true}))
        .send()
        .await
        .unwrap();
    let list: Value = ts.get("/api/artifacts").await.json().await.unwrap();
    assert_eq!(list["artifacts"][0]["owner_live"], false);
    let got: Value = ts
        .get(&format!("/api/artifacts/{aid}"))
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(got["artifact"]["owner_live"], false);
    assert_eq!(got["artifact"]["owner_harness"], "claude");
}

#[tokio::test]
async fn publish_without_header_has_no_owner() {
    let ts = TestServer::spawn().await;
    let created = ts.publish("Plain", &[("index.html", "<p>")]).await;
    assert_eq!(created["artifact"]["owner_session_id"], Value::Null);
    let aid = created["artifact"]["id"].as_str().unwrap();
    let got: Value = ts
        .get_authed(&format!("/api/artifacts/{aid}"))
        .await
        .json()
        .await
        .unwrap();
    assert!(got.get("owner_session").is_none(), "{got}");
    assert_eq!(got["artifact"]["owner_live"], false);
    assert_eq!(got["artifact"]["owner_harness"], Value::Null);
    assert_eq!(got["artifact"]["owner_name"], Value::Null);
    let list: Value = ts.get("/api/artifacts").await.json().await.unwrap();
    assert_eq!(list["artifacts"][0]["owner_live"], false);
}

#[tokio::test]
async fn unknown_or_ended_session_header_is_400_on_both_publish_routes() {
    let ts = TestServer::spawn().await;
    let res = publish_as(&ts, Some("nosuchsession")).await;
    assert_eq!(res.status(), 400);
    assert_eq!(
        res.json::<Value>().await.unwrap()["error"]["code"],
        "unknown_session"
    );
    assert!(
        ts.get("/api/artifacts")
            .await
            .json::<Value>()
            .await
            .unwrap()["artifacts"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    let s = register(&ts, json!({"harness": "codex", "cwd": "/"})).await;
    let sid = s["id"].as_str().unwrap();
    let created = ts.publish("A", &[("index.html", "<p>")]).await;
    let aid = created["artifact"]["id"].as_str().unwrap();
    ts.authed(ts.client.patch(format!("{}/api/sessions/{sid}", ts.base)))
        .json(&json!({"ended": true}))
        .send()
        .await
        .unwrap();
    let res = ts
        .authed(ts.client.post(format!("{}/api/artifacts/{aid}/versions", ts.base)))
        .header("X-Clax-Session", sid)
        .json(&json!({"if_version": 1, "files": {"index.html": {"content": "<p>2", "encoding": "utf8"}}}))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 400);
    assert_eq!(
        res.json::<Value>().await.unwrap()["error"]["code"],
        "unknown_session"
    );
    let got: Value = ts
        .get(&format!("/api/artifacts/{aid}"))
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(got["versions"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn non_utf8_session_header_is_400_unknown_session() {
    let ts = TestServer::spawn().await;
    let req = ts
        .authed(ts.client.post(format!("{}/api/artifacts", ts.base)))
        .header(
            "X-Clax-Session",
            reqwest::header::HeaderValue::from_bytes(&[0xff, 0xfe]).unwrap(),
        )
        .json(
            &json!({"contract": "clax@1.0", "title": "T", "files": {"index.html": {"content": "<p>", "encoding": "utf8"}}}),
        );
    let res = req.send().await.unwrap();
    assert_eq!(res.status(), 400);
    assert_eq!(
        res.json::<Value>().await.unwrap()["error"]["code"],
        "unknown_session"
    );
}

#[tokio::test]
async fn session_reads_need_the_token() {
    let ts = TestServer::spawn().await;
    let s = register(&ts, json!({"harness": "claude", "cwd": "/home/me/secret"})).await;
    let id = s["id"].as_str().unwrap();
    for path in [
        "/api/sessions".to_string(),
        "/api/sessions?live=true".to_string(),
        format!("/api/sessions/{id}"),
    ] {
        let res = ts.get(&path).await;
        assert_eq!(res.status(), 401, "{path}");
        let body: Value = res.json().await.unwrap();
        assert_eq!(body["error"]["code"], "unauthorized", "{path}");
        let res = ts
            .client
            .get(format!("{}{path}", ts.base))
            .bearer_auth("wrong")
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), 401, "{path}");
        assert_eq!(ts.get_authed(&path).await.status(), 200, "{path}");
    }
}

#[tokio::test]
async fn register_accepts_only_known_harnesses() {
    let ts = TestServer::spawn().await;
    for harness in ["claude-code", "", " ", "Claude"] {
        let res = ts
            .post_json("/api/sessions", json!({"harness": harness, "cwd": "/"}))
            .await;
        assert_eq!(res.status(), 400, "{harness:?}");
        let body: Value = res.json().await.unwrap();
        assert_eq!(body["error"]["code"], "invalid_args", "{harness:?}");
        assert_eq!(
            body["error"]["message"],
            "harness must be one of claude, codex, grok, antigravity, opencode, pi, app"
        );
    }
    for harness in [
        "claude",
        "codex",
        "grok",
        "antigravity",
        "opencode",
        "pi",
        "app",
    ] {
        register(&ts, json!({"harness": harness, "cwd": "/"})).await;
    }
}

#[tokio::test]
async fn a_grok_session_without_a_follower_has_no_push() {
    let ts = TestServer::spawn().await;
    let s = register(
        &ts,
        json!({"harness": "grok", "harness_session_id": "019a-grok", "cwd": "/w", "pid": 10, "parent_pid": 5}),
    )
    .await;
    assert_eq!(s["harness_session_id"], "019a-grok");
    let sess: Value = ts
        .get_authed(&format!("/api/sessions/{}", s["id"].as_str().unwrap()))
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(sess["push"]["tier"], "monitor");
    assert_eq!(sess["push"]["available"], false);
    assert!(
        sess["push"]["reason"]
            .as_str()
            .unwrap()
            .starts_with("no clax feedback follow is running"),
        "{sess}"
    );
}

#[tokio::test]
async fn an_empty_harness_session_id_is_no_id() {
    let ts = TestServer::spawn().await;
    let a = register(
        &ts,
        json!({"harness": "claude", "harness_session_id": "", "cwd": "/", "parent_pid": 1001}),
    )
    .await;
    let b = register(
        &ts,
        json!({"harness": "claude", "harness_session_id": "", "cwd": "/", "parent_pid": 1002}),
    )
    .await;
    assert_eq!(a["harness_session_id"], Value::Null);
    assert_eq!(b["harness_session_id"], Value::Null);
    assert_ne!(a["id"], b["id"], "two harness processes are two sessions");
}

async fn patch(ts: &TestServer, id: &str, body: Value) -> (u16, Value) {
    let res = ts
        .authed(ts.client.patch(format!("{}/api/sessions/{id}", ts.base)))
        .json(&body)
        .send()
        .await
        .unwrap();
    (res.status().as_u16(), res.json().await.unwrap())
}

/// `PUT /api/agents/<handle>` `{name}` with `with` adding the credential.
async fn rename(
    ts: &TestServer,
    handle: &str,
    name: &str,
    with: impl FnOnce(reqwest::RequestBuilder) -> reqwest::RequestBuilder,
) -> (u16, Value) {
    let res = with(ts.client.put(format!("{}/api/agents/{handle}", ts.base)))
        .json(&json!({"name": name}))
        .send()
        .await
        .unwrap();
    let status = res.status().as_u16();
    (status, res.json().await.unwrap_or(Value::Null))
}

#[tokio::test]
async fn registration_returns_a_name() {
    let ts = TestServer::spawn().await;
    let s = register(
        &ts,
        json!({"harness": "claude", "harness_session_id": "h1", "cwd": "/w/web",
               "repo": "web", "branch": "feature/Chart Axis"}),
    )
    .await;
    assert_eq!(
        (&s["name"], &s["name_source"]),
        (&json!("web-chart-axis"), &json!("derived"))
    );
    let main = register(
        &ts,
        json!({"harness": "codex", "harness_session_id": "h2", "cwd": "/w", "repo": "web", "branch": "main"}),
    )
    .await;
    assert_eq!(main["name"], "web");
    let again = register(
        &ts,
        json!({"harness": "pi", "harness_session_id": "h3", "cwd": "/w", "repo": "web"}),
    )
    .await;
    assert_eq!(again["name"], "web-pi");
    let bare = register(
        &ts,
        json!({"harness": "grok", "harness_session_id": "h4", "cwd": "/w"}),
    )
    .await;
    assert_eq!(bare["name"], "grok");
    let listed: Value = ts
        .get_authed("/api/sessions?live=true")
        .await
        .json()
        .await
        .unwrap();
    let mut names: Vec<&str> = listed["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["name"].as_str().unwrap())
        .collect();
    names.sort();
    assert_eq!(names, ["grok", "web", "web-chart-axis", "web-pi"]);
}

#[tokio::test]
async fn patch_sets_the_agents_own_name() {
    // On the LAN, so a person can be invited.
    let ts = TestServer::spawn_on("0.0.0.0".parse().unwrap(), |_| {}).await;
    let a = ts.register_session("claude", "h1").await;
    let b = ts.register_session("codex", "h2").await;
    let (aid, bid) = (a["id"].as_str().unwrap(), b["id"].as_str().unwrap());
    let (st, v) = patch(&ts, aid, json!({"name": "Fix-Chart-Axis"})).await;
    assert_eq!(st, 200, "{v}");
    assert_eq!(
        (&v["session"]["name"], &v["session"]["name_source"]),
        (&json!("fix-chart-axis"), &json!("agent"))
    );
    assert_eq!(
        v["session"]["ended_at"],
        Value::Null,
        "naming does not end it"
    );
    let (st, v) = patch(&ts, bid, json!({"name": "FIX-chart-axis"})).await;
    assert_eq!(
        (st, v["error"]["code"].as_str()),
        (409, Some("name_taken")),
        "{v}"
    );
    for bad in [
        "fix chart",
        "-x",
        "ünï",
        "",
        "agent",
        "Everyone",
        &"x".repeat(33),
    ] {
        let (st, v) = patch(&ts, bid, json!({"name": bad})).await;
        assert_eq!(
            (st, v["error"]["code"].as_str()),
            (400, Some("invalid_name")),
            "{bad:?}: {v}"
        );
    }
    let (st, v) = patch(&ts, bid, json!({"name": 7})).await;
    assert_eq!(st, 400, "{v}");
    // Its person renames it: the agent can no longer.
    let handle = a["agent_handle"].as_str().unwrap();
    let (st, v) = rename(&ts, handle, "axis", |r| ts.authed(r)).await;
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["agent"]["name"], "axis");
    let (st, v) = patch(&ts, aid, json!({"name": "mine"})).await;
    assert_eq!(
        (st, v["error"]["code"].as_str()),
        (409, Some("name_locked")),
        "{v}"
    );
    // A name and an end in one request: named, then ended.
    let (st, v) = patch(&ts, bid, json!({"name": "late", "ended": true})).await;
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["session"]["name"], "late");
    assert!(v["session"]["ended_at"].is_string());
    let (st, v) = patch(&ts, bid, json!({"name": "later"})).await;
    assert_eq!(
        (st, v["error"]["code"].as_str()),
        (400, Some("unknown_session")),
        "{v}"
    );
    // Another credential's session is not the caller's to name.
    let sam = ts.connect_person("Sam", "clax:collaborator").await;
    let s = sam.register("claude", "hs").await;
    let res = sam
        .agent(
            "PATCH",
            &format!("/api/sessions/{aid}"),
            s["id"].as_str(),
            Some(json!({"name": "stolen"})),
        )
        .await;
    assert_eq!(res.status(), 403);
    let res = sam
        .agent(
            "PATCH",
            &format!("/api/sessions/{}", s["id"].as_str().unwrap()),
            s["id"].as_str(),
            Some(json!({"name": "sams-agent"})),
        )
        .await;
    let v: Value = res.json().await.unwrap();
    assert_eq!(v["session"]["name"], "sams-agent", "{v}");
    // Sam is a person: no agent takes Sam's name.
    let c = ts.register_session("pi", "h3").await;
    let (st, v) = patch(&ts, c["id"].as_str().unwrap(), json!({"name": "SAM"})).await;
    assert_eq!(
        (st, v["error"]["code"].as_str()),
        (409, Some("name_taken")),
        "{v}"
    );
}

#[tokio::test]
async fn renaming_an_agent_is_its_persons_or_the_owners_from_a_browser_or_the_cli() {
    let ts = TestServer::spawn_on("0.0.0.0".parse().unwrap(), |_| {}).await;
    let mine = ts.register_session("claude", "h1").await;
    let handle = mine["agent_handle"].as_str().unwrap().to_string();
    let code = |v: &Value| v["error"]["code"].as_str().map(str::to_string);
    // The owner's browser and the CLI by hand.
    let (st, v) = rename(&ts, &handle, "by-browser", |r| {
        r.header("cookie", ts.owner_cookie())
    })
    .await;
    assert_eq!(
        (st, &v["agent"]["name"]),
        (200, &json!("by-browser")),
        "{v}"
    );
    let (st, v) = rename(&ts, &handle, "by-cli", |r| ts.authed(r)).await;
    assert_eq!((st, &v["agent"]["name"]), (200, &json!("by-cli")), "{v}");
    assert_eq!(v["agent"]["handle"], handle.as_str());
    assert!(
        v["agent"].get("cwd").is_none() && v["agent"].get("id").is_none(),
        "{v}"
    );
    // The owner's agents, LAN viewers, nobody, another origin, a grant.
    let (st, v) = rename(&ts, &handle, "x1", |r| {
        ts.authed(r).header("x-clax-channel", "agent")
    })
    .await;
    assert_eq!(
        (st, code(&v).as_deref()),
        (403, Some("not_for_agents")),
        "{v}"
    );
    let sid = mine["id"].as_str().unwrap();
    let (st, v) = rename(&ts, &handle, "x2", |r| {
        ts.authed(r).header("x-clax-session", sid)
    })
    .await;
    assert_eq!(
        (st, code(&v).as_deref()),
        (403, Some("not_for_agents")),
        "{v}"
    );
    let lan = ts.viewer(Some("Lan")).await;
    let (st, _) = rename(&ts, &handle, "x3", |r| {
        r.header("cookie", format!("clax_viewer={}", lan.cookie))
    })
    .await;
    assert_eq!(st, 403);
    let (st, _) = rename(&ts, &handle, "x4", |r| r).await;
    assert_eq!(st, 401);
    let (st, v) = rename(&ts, &handle, "x5", |r| {
        r.header("cookie", ts.owner_cookie())
            .header("origin", "http://evil.example")
    })
    .await;
    // The owner's session with another origin is no credential at all
    // (`local_trust::session_counts`): the gate refuses it before any route.
    assert_eq!(
        (st, code(&v).as_deref()),
        (401, Some("no_credential")),
        "{v}"
    );
    let sam = ts.connect_person("Sam", "clax:collaborator").await;
    let theirs = sam.register("codex", "hs").await;
    let res = sam
        .agent(
            "PUT",
            &format!("/api/agents/{handle}"),
            theirs["id"].as_str(),
            Some(json!({"name": "x6"})),
        )
        .await;
    assert_eq!(res.status(), 403);
    assert_eq!(
        ts.store.get_session(sid).unwrap().unwrap().name.as_deref(),
        Some("by-cli"),
        "no refused request renamed it"
    );
    // Sam's browser renames Sam's agent, never the owner's.
    let sam_public = ts.store.grant(&sam.grant_id()).unwrap().person.unwrap();
    let sam_cookie = ts.browser_cookie(
        &ts.store
            .viewer_by_public_id(&sam_public)
            .unwrap()
            .unwrap()
            .id,
    );
    let as_sam =
        |r: reqwest::RequestBuilder| r.header("cookie", format!("clax_viewer={sam_cookie}"));
    let th = theirs["agent_handle"].as_str().unwrap();
    let (st, v) = rename(&ts, th, "sams-axis", as_sam).await;
    assert_eq!((st, &v["agent"]["name"]), (200, &json!("sams-axis")), "{v}");
    let (st, _) = rename(&ts, &handle, "taken-over", as_sam).await;
    assert_eq!(st, 404, "another person's agent is not found");
    // The owner renames any agent; names stay unique and reserved.
    let (st, v) = rename(&ts, th, "by-cli", |r| ts.authed(r)).await;
    assert_eq!((st, code(&v).as_deref()), (409, Some("name_taken")), "{v}");
    let (st, v) = rename(&ts, th, "owner", |r| ts.authed(r)).await;
    assert_eq!(
        (st, code(&v).as_deref()),
        (400, Some("invalid_name")),
        "{v}"
    );
    let (st, v) = rename(&ts, th, "renamed", |r| ts.authed(r)).await;
    assert_eq!((st, &v["agent"]["name"]), (200, &json!("renamed")), "{v}");
    let res = sam
        .agent(
            "PATCH",
            &format!("/api/sessions/{}", theirs["id"].as_str().unwrap()),
            theirs["id"].as_str(),
            Some(json!({"name": "back"})),
        )
        .await;
    assert_eq!(
        res.status(),
        409,
        "locked once its person or the owner named it"
    );
    let (st, _) = rename(&ts, "a_0000000000000000000000", "x", |r| ts.authed(r)).await;
    assert_eq!(st, 404);
    let (st, _) = rename(&ts, "not-a-handle", "x", |r| ts.authed(r)).await;
    assert_eq!(st, 404);
    ts.end_session(sid).await;
    let (st, _) = rename(&ts, &handle, "ended", |r| ts.authed(r)).await;
    assert_eq!(st, 404, "an ended agent is not renamed");
}

/// Spec §16: an agent reading its own session learns who it acts for and
/// with which rights, as the `status` tool reports them: the owner's
/// agents act for the owner with full rights, a person's agent for that
/// person with the person's rights.
#[tokio::test]
async fn a_session_names_its_person_and_rights() {
    use clax_core::rights::Rights;
    let ts = TestServer::spawn_on("0.0.0.0".parse().unwrap(), |_| {}).await;
    let mine = ts.register_session("claude", "h1").await;
    let v: Value = ts
        .get_authed(&format!("/api/sessions/{}", mine["id"].as_str().unwrap()))
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(v["person"]["owner"], true, "{v}");
    assert_eq!(v["person"]["name"], "The owner", "{v}");
    assert_eq!(v["rights"], Rights::full().to_json(), "{v}");
    let sam = ts.connect_person("Sam", "clax:reader").await;
    let s = sam.register("claude", "sam-1").await;
    let sid = s["id"].as_str().unwrap();
    let v: Value = sam
        .get(Some(sid), &format!("/api/sessions/{sid}"))
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(v["person"]["owner"], false, "{v}");
    assert_eq!(v["person"]["name"], "Sam", "{v}");
    assert_eq!(v["person"]["public_id"], s["person"], "{v}");
    assert_eq!(
        v["rights"],
        Rights::preset(clax_core::rights::PRESET_READER)
            .unwrap()
            .union(&clax_store::grant_raises::queue_request_access().unwrap())
            .to_json(),
        "{v}"
    );
}
