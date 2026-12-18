//! Turn metadata on comment threads, `external_info` privacy-by-default toggle,
//! and bounded Toolpath turn snippets (`GET /api/artifacts/{aid}/threads/{tid}/toolpath`,
//! GitHub issue #8).

use clax_core::gitctx::{GitContext, GitField, encode_header as encode_git_header};
use clax_core::turn_meta::{TurnMeta, encode_turn_header};
use clax_core::working::ManualClock;
use clax_testkit::{TestServer, element_anchor, error_code as code};
use reqwest::Method;
use reqwest::header::{CACHE_CONTROL, COOKIE, HOST, ORIGIN, SET_COOKIE};
use serde_json::{Value, json};
use std::sync::Arc;

const SHA: &str = "0123456789abcdef0123456789abcdef01234567";
const SECRET: &str = "toolpath-threads-setup-secret";

fn u(ts: &TestServer, path: &str) -> String {
    format!("{}{}", ts.base, path)
}

fn github_git_header(
    repo_root: &str,
    remote_url: &str,
    branch: Option<&str>,
    dirty: bool,
) -> String {
    let ctx = GitContext {
        repo_root: repo_root.into(),
        remote: Some("origin".into()),
        remote_url: Some(remote_url.into()),
        branch: branch.map(str::to_string),
        head: Some(SHA.into()),
        dirty,
        diff_sha256: None,
        diff_bytes: None,
        diff_truncated: false,
        diff_unavailable: false,
        untracked: 0,
        captured_at: "2026-12-07T00:00:00Z".into(),
    };
    encode_git_header(&GitField::Ok(ctx)).expect("valid git header")
}

#[tokio::test]
async fn local_agent_reply_and_resolve_surface_sanitized_turn_meta_and_snippet() {
    let ts = TestServer::spawn().await;
    let c = reqwest::Client::new();

    // Register a session with a real fake `.git` directory for cwd fallback testing.
    let work = tempfile::tempdir().unwrap();
    let repo_dir = work.path().join("fallback-repo");
    std::fs::create_dir_all(repo_dir.join(".git/refs/heads")).unwrap();
    std::fs::write(repo_dir.join(".git/HEAD"), "ref: refs/heads/cwd-branch\n").unwrap();
    std::fs::write(
        repo_dir.join(".git/refs/heads/cwd-branch"),
        format!("{SHA}\n"),
    )
    .unwrap();
    std::fs::write(
        repo_dir.join(".git/config"),
        "[remote \"origin\"]\n\turl = git@github.com:empathic/fallback.git\n",
    )
    .unwrap();

    let sess: Value = ts
        .authed(c.post(u(&ts, "/api/sessions")))
        .json(&json!({"harness": "claude", "cwd": repo_dir.display().to_string()}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let sid = sess["session"]["id"].as_str().unwrap().to_string();

    let pub_v = ts
        .publish("Turn Meta Plan", &[("index.html", "<h1>Turn Meta</h1>")])
        .await;
    let aid = pub_v["artifact"]["id"].as_str().unwrap().to_string();

    // Local daemon defaults `external_info` to true.
    let got: Value = ts
        .authed(c.get(u(&ts, &format!("/api/artifacts/{aid}"))))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(got["artifact"]["external_info"], json!(true));

    // Create and send a thread so the agent can reply and resolve.
    let th = ts.thread(&aid, 1, "Please check this").await;
    let tid = th["id"].as_str().unwrap().to_string();
    ts.send_thread(&aid, &tid).await;

    // Subscribe to the event bus to check SSE Event::Comment and Event::Thread.
    let mut rx = ts.state.events.subscribe();

    // 1. Agent reply carrying `x-clax-git` with a GitHub remote and sensitive `repo_root`.
    let gh_header = github_git_header(
        "/Users/alice/private/clax",
        "https://github.com/empathic/clax.git",
        Some("fix/ws-11"),
        true,
    );
    let r1: Value = ts
        .authed(c.post(u(
            &ts,
            &format!("/api/artifacts/{aid}/threads/{tid}/comments"),
        )))
        .header("x-clax-session", &sid)
        .header("x-clax-git", &gh_header)
        .json(&json!({"body": "Fixed via x-clax-git", "author_kind": "agent"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let cid1 = r1["comment"]["id"].as_str().unwrap().to_string();
    assert_eq!(r1["comment"]["turn"]["repo"], json!("empathic/clax"));
    assert_eq!(r1["comment"]["turn"]["branch"], json!("fix/ws-11"));
    assert_eq!(r1["comment"]["turn"]["commit"], json!(SHA));
    assert_eq!(
        r1["comment"]["turn"]["repo_url"],
        json!("https://github.com/empathic/clax")
    );
    assert_eq!(
        r1["comment"]["turn"]["commit_url"],
        json!(format!("https://github.com/empathic/clax/commit/{SHA}"))
    );
    assert_eq!(r1["comment"]["turn"]["dirty"], json!(true));
    assert_eq!(r1["comment"]["turn"]["has_trace"], json!(true));
    assert!(
        !r1.to_string().contains("/Users/alice"),
        "repo_root must never leak"
    );

    // Verify SSE Event::Comment carried turn metadata when external_info is visible.
    let mut saw_comment_turn = false;
    while let Ok(ev) = rx.try_recv() {
        if let clax_core::Event::Comment { comment, .. } = ev.event
            && comment["id"] == cid1
        {
            assert_eq!(comment["turn"]["repo"], json!("empathic/clax"));
            assert_eq!(comment["turn"]["has_trace"], json!(true));
            saw_comment_turn = true;
        }
    }
    assert!(saw_comment_turn, "expected Event::Comment with turn");

    // 2. Agent reply carrying `x-clax-turn` fallback (no `x-clax-git`).
    let turn_hdr = encode_turn_header(&TurnMeta {
        repo: Some("empathic/other".into()),
        branch: Some("dev".into()),
        commit: Some(SHA.into()),
        repo_url: Some("https://github.com/empathic/other".into()),
        commit_url: Some(format!("https://github.com/empathic/other/commit/{SHA}")),
        dirty: Some(false),
        has_trace: false,
    })
    .unwrap();
    let r2: Value = ts
        .authed(c.post(u(
            &ts,
            &format!("/api/artifacts/{aid}/threads/{tid}/comments"),
        )))
        .header("x-clax-session", &sid)
        .header("x-clax-turn", &turn_hdr)
        .json(&json!({"body": "Fixed via x-clax-turn", "author_kind": "agent"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(r2["comment"]["turn"]["repo"], json!("empathic/other"));
    assert_eq!(r2["comment"]["turn"]["branch"], json!("dev"));
    assert_eq!(r2["comment"]["turn"]["has_trace"], json!(true));

    // 3. Agent reply with NO git/turn headers falls back to session `cwd` `.git` reader.
    let r3: Value = ts
        .authed(c.post(u(
            &ts,
            &format!("/api/artifacts/{aid}/threads/{tid}/comments"),
        )))
        .header("x-clax-session", &sid)
        .json(&json!({"body": "Fixed via cwd fallback", "author_kind": "agent"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(r3["comment"]["turn"]["repo"], json!("empathic/fallback"));
    assert_eq!(r3["comment"]["turn"]["branch"], json!("cwd-branch"));
    assert_eq!(r3["comment"]["turn"]["commit"], json!(SHA));
    assert_eq!(r3["comment"]["turn"]["has_trace"], json!(true));

    // 4. Non-GitHub remote never emits `repo_url`, `commit_url`, or internal host.
    let corp_header = github_git_header(
        "/Users/alice/code/secret-app",
        "https://git.corp.internal/team/secret-app.git",
        Some("main"),
        false,
    );
    let r4: Value = ts
        .authed(c.post(u(
            &ts,
            &format!("/api/artifacts/{aid}/threads/{tid}/comments"),
        )))
        .header("x-clax-session", &sid)
        .header("x-clax-git", &corp_header)
        .json(&json!({"body": "Corp reply", "author_kind": "agent"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(r4["comment"]["turn"]["repo"], json!("secret-app"));
    assert!(r4["comment"]["turn"].get("repo_url").is_none());
    assert!(r4["comment"]["turn"].get("commit_url").is_none());
    assert!(!r4.to_string().contains("corp.internal"));

    // 5. Agent resolve captures `resolved_turn`; reopen clears it completely.
    let resolved: Value = ts
        .authed(c.post(u(
            &ts,
            &format!("/api/artifacts/{aid}/threads/{tid}/resolve"),
        )))
        .header("x-clax-session", &sid)
        .header("x-clax-git", &gh_header)
        .json(&json!({"as": "agent"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        resolved["thread"]["resolved_turn"]["repo"],
        json!("empathic/clax")
    );
    assert_eq!(
        resolved["thread"]["resolved_turn"]["has_trace"],
        json!(true)
    );

    // Fetch bounded Toolpath snippet.
    let snip_res = ts
        .authed(c.get(u(
            &ts,
            &format!("/api/artifacts/{aid}/threads/{tid}/toolpath?comment_id={cid1}&limit=20"),
        )))
        .send()
        .await
        .unwrap();
    assert_eq!(snip_res.status(), 200);
    assert_eq!(
        snip_res.headers()[CACHE_CONTROL].to_str().unwrap(),
        "private, no-store"
    );
    let snip: Value = snip_res.json().await.unwrap();
    assert_eq!(snip["thread_id"], json!(tid));
    assert_eq!(snip["comment_id"], json!(cid1));
    assert!(!snip["steps"].as_array().unwrap().is_empty());
    let snip_str = snip.to_string();
    assert!(!snip_str.contains(&sid), "session ID must never leak");
    assert!(
        !snip_str.contains("/Users/alice"),
        "repo_root must never leak"
    );
    assert!(
        !snip_str.contains("Fixed via x-clax-git"),
        "raw comment body must never leak"
    );

    // Invalid bounds and parameters return 400 invalid_args.
    for bad_q in ["limit=0", "limit=51", "comment_id=not-a-ulid"] {
        let r = ts
            .authed(c.get(u(
                &ts,
                &format!("/api/artifacts/{aid}/threads/{tid}/toolpath?{bad_q}"),
            )))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 400, "{bad_q}");
        let body: Value = r.json().await.unwrap();
        assert_eq!(code(&body), "invalid_args", "{bad_q}: {body}");
    }

    // Reopen clears `resolved_turn`.
    let reopened: Value = ts
        .authed(c.post(u(
            &ts,
            &format!("/api/artifacts/{aid}/threads/{tid}/reopen"),
        )))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(reopened["thread"].get("resolved_turn").is_none());

    // Turning `external_info` off locally strips turn metadata and 404s `/toolpath`.
    let patched: Value = ts
        .authed(c.patch(u(&ts, &format!("/api/artifacts/{aid}"))))
        .json(&json!({"external_info": false}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(patched["artifact"]["external_info"], json!(false));

    let hidden_thread: Value = ts
        .authed(c.get(u(&ts, &format!("/api/artifacts/{aid}/threads/{tid}"))))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    for cm in hidden_thread["thread"]["comments"].as_array().unwrap() {
        assert!(cm.get("turn").is_none(), "turn must be stripped when off");
    }

    let hidden_snip = ts
        .authed(c.get(u(
            &ts,
            &format!("/api/artifacts/{aid}/threads/{tid}/toolpath"),
        )))
        .send()
        .await
        .unwrap();
    assert_eq!(hidden_snip.status(), 404);
}

#[tokio::test]
async fn hosted_privacy_by_default_strips_every_surface_and_evicts_snapshot_on_toggle() {
    let clock = Arc::new(ManualClock::at("2026-12-07T10:00:00Z"));
    let ts = TestServer::spawn_hosted(clock, Some(SECRET)).await;
    let raw = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let host = format!("localhost:{}", ts.addr.port());
    let origin = format!("http://{host}");

    // Sign in owner on hosted instance.
    let setup_res = raw
        .post(u(&ts, "/api/hosted/setup"))
        .header(HOST, &host)
        .header(ORIGIN, &origin)
        .json(&json!({"secret": SECRET, "name": "Ada"}))
        .send()
        .await
        .unwrap();
    assert_eq!(setup_res.status(), 200);
    let owner_cookie = setup_res.headers()[SET_COOKIE]
        .to_str()
        .unwrap()
        .strip_prefix("clax_session=")
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();

    // Invite a second member who does not administer the owner's artifact.
    let inv: Value = raw
        .post(u(&ts, "/api/people/invites"))
        .header(HOST, &host)
        .header(ORIGIN, &origin)
        .header(COOKIE, format!("clax_session={owner_cookie}"))
        .json(&json!({"name": "Sam"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let invite_code = inv["invite"]["url"]
        .as_str()
        .unwrap()
        .rsplit('/')
        .next()
        .unwrap();
    let sam_res = raw
        .post(u(&ts, &format!("/api/hosted/invites/{invite_code}/accept")))
        .header(HOST, &host)
        .header(ORIGIN, &origin)
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(sam_res.status(), 200);
    let sam_cookie = sam_res.headers()[SET_COOKIE]
        .to_str()
        .unwrap()
        .strip_prefix("clax_session=")
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();

    // Create artifact, session, thread, and agent reply with turn metadata.
    let pub_v = ts
        .publish("Hosted Plan", &[("index.html", "<h1>Hosted</h1>")])
        .await;
    let aid = pub_v["artifact"]["id"].as_str().unwrap().to_string();

    let sess: Value = ts
        .authed(raw.post(u(&ts, "/api/sessions")))
        .json(&json!({"harness": "claude", "cwd": ""}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let sid = sess["session"]["id"].as_str().unwrap().to_string();

    // Hosted defaults `external_info` to false on both GET artifact and GET sharing.
    let art: Value = raw
        .get(u(&ts, &format!("/api/artifacts/{aid}")))
        .header(HOST, &host)
        .header(COOKIE, format!("clax_session={owner_cookie}"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(art["artifact"]["external_info"], json!(false));

    let sharing: Value = raw
        .get(u(&ts, &format!("/api/hosted/artifacts/{aid}/sharing")))
        .header(HOST, &host)
        .header(COOKIE, format!("clax_session={owner_cookie}"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(sharing["external_info"], json!(false));

    // Create thread as hosted owner and send it to agent.
    let form = reqwest::multipart::Form::new()
        .text("anchor", element_anchor().to_string())
        .text("body", "Review me")
        .text("version", "1");
    let th_res = raw
        .post(u(&ts, &format!("/api/artifacts/{aid}/threads")))
        .header(HOST, &host)
        .header(ORIGIN, &origin)
        .header(COOKIE, format!("clax_session={owner_cookie}"))
        .multipart(form)
        .send()
        .await
        .unwrap();
    assert_eq!(th_res.status(), 201);
    let th: Value = th_res.json().await.unwrap();
    let tid = th["thread"]["id"].as_str().unwrap().to_string();

    let send_res = raw
        .post(u(&ts, &format!("/api/artifacts/{aid}/threads/{tid}/send")))
        .header(HOST, &host)
        .header(ORIGIN, &origin)
        .header(COOKIE, format!("clax_session={owner_cookie}"))
        .send()
        .await
        .unwrap();
    assert_eq!(send_res.status(), 200);

    let mut rx = ts.state.events.subscribe();
    let gh_header = github_git_header(
        "/Users/bob/secret/clax",
        "https://github.com/empathic/clax.git",
        Some("main"),
        false,
    );
    let reply_res: Value = ts
        .authed(raw.post(u(
            &ts,
            &format!("/api/artifacts/{aid}/threads/{tid}/comments"),
        )))
        .header("x-clax-session", &sid)
        .header("x-clax-git", &gh_header)
        .json(&json!({"body": "Hosted reply", "author_kind": "agent"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let cid = reply_res["comment"]["id"].as_str().unwrap().to_string();
    // While hosted `external_info` is default (hidden), response + SSE strip `turn`!
    assert!(reply_res["comment"].get("turn").is_none());
    while let Ok(ev) = rx.try_recv() {
        match ev.event {
            clax_core::Event::Comment { comment, .. } => {
                assert!(
                    comment.get("turn").is_none(),
                    "SSE Event::Comment must strip turn when hosted default is off"
                );
            }
            clax_core::Event::Thread { thread, .. } => {
                assert!(thread.get("resolved_turn").is_none());
                for cm in thread["comments"].as_array().unwrap() {
                    assert!(cm.get("turn").is_none());
                }
            }
            _ => {}
        }
    }

    // Spectator snapshot caches the hidden view (external_info: false, no turn).
    let snap1_res = raw
        .get(u(&ts, &format!("/api/artifacts/{aid}/snapshot?tab=tab1")))
        .header(HOST, &host)
        .header(COOKIE, format!("clax_session={owner_cookie}"))
        .send()
        .await
        .unwrap();
    assert_eq!(snap1_res.status(), 200);
    assert_eq!(snap1_res.headers()["x-clax-cache"], "miss");
    let snap1: Value = snap1_res.json().await.unwrap();
    assert_eq!(snap1["artifact"]["external_info"], json!(false));
    assert!(snap1["threads"][0]["comments"][1].get("turn").is_none());

    // Second snapshot poll hits the cache before toggle.
    let snap1_hit = raw
        .get(u(&ts, &format!("/api/artifacts/{aid}/snapshot?tab=tab1")))
        .header(HOST, &host)
        .header(COOKIE, format!("clax_session={owner_cookie}"))
        .send()
        .await
        .unwrap();
    assert_eq!(snap1_hit.status(), 200);
    assert_eq!(snap1_hit.headers()["x-clax-cache"], "hit");

    // Snippet endpoint returns 404 while hidden.
    let snip_hidden = raw
        .get(u(
            &ts,
            &format!("/api/artifacts/{aid}/threads/{tid}/toolpath?comment_id={cid}"),
        ))
        .header(HOST, &host)
        .header(COOKIE, format!("clax_session={owner_cookie}"))
        .send()
        .await
        .unwrap();
    assert_eq!(snip_hidden.status(), 404);

    // Unshared member (Sam) gets 404 (never leaks existence).
    let sam_unshared = raw
        .request(Method::PATCH, u(&ts, &format!("/api/artifacts/{aid}")))
        .header(HOST, &host)
        .header(ORIGIN, &origin)
        .header(COOKIE, format!("clax_session={sam_cookie}"))
        .json(&json!({"external_info": true}))
        .send()
        .await
        .unwrap();
    assert_eq!(sam_unshared.status(), 404);

    // Even when shared as a viewer, non-admin Sam gets 403 trying to toggle `external_info`.
    let sam_me: Value = raw
        .get(u(&ts, "/api/hosted/me"))
        .header(HOST, &host)
        .header(COOKIE, format!("clax_session={sam_cookie}"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let sam_pid = sam_me["person"]["public_id"].as_str().unwrap();
    let share_res = raw
        .put(u(&ts, &format!("/api/hosted/artifacts/{aid}/shares")))
        .header(HOST, &host)
        .header(ORIGIN, &origin)
        .header(COOKIE, format!("clax_session={owner_cookie}"))
        .json(&json!({"person": sam_pid, "access": "viewer"}))
        .send()
        .await
        .unwrap();
    assert_eq!(share_res.status(), 200);
    let sam_patch = raw
        .request(Method::PATCH, u(&ts, &format!("/api/artifacts/{aid}")))
        .header(HOST, &host)
        .header(ORIGIN, &origin)
        .header(COOKIE, format!("clax_session={sam_cookie}"))
        .json(&json!({"external_info": true}))
        .send()
        .await
        .unwrap();
    assert_eq!(sam_patch.status(), 403);

    // Page marker cannot toggle `external_info`.
    let page_patch = ts
        .authed(raw.request(Method::PATCH, u(&ts, &format!("/api/artifacts/{aid}"))))
        .header("x-clax-via", "page")
        .json(&json!({"external_info": true}))
        .send()
        .await
        .unwrap();
    assert_eq!(page_patch.status(), 403);

    // Owner toggles `external_info: true` from the browser (no daemon token needed!).
    let toggle_res = raw
        .request(Method::PATCH, u(&ts, &format!("/api/artifacts/{aid}")))
        .header(HOST, &host)
        .header(ORIGIN, &origin)
        .header(COOKIE, format!("clax_session={owner_cookie}"))
        .json(&json!({"external_info": true}))
        .send()
        .await
        .unwrap();
    assert_eq!(toggle_res.status(), 200);
    let toggle_body: Value = toggle_res.json().await.unwrap();
    assert_eq!(toggle_body["artifact"]["external_info"], json!(true));

    // Cached snapshot was evicted immediately (`x-clax-cache: miss`) and now shows `turn`!
    let snap2_res = raw
        .get(u(&ts, &format!("/api/artifacts/{aid}/snapshot?tab=tab1")))
        .header(HOST, &host)
        .header(COOKIE, format!("clax_session={owner_cookie}"))
        .send()
        .await
        .unwrap();
    assert_eq!(snap2_res.status(), 200);
    assert_eq!(snap2_res.headers()["x-clax-cache"], "miss");
    let snap2: Value = snap2_res.json().await.unwrap();
    assert_eq!(snap2["artifact"]["external_info"], json!(true));
    assert_eq!(
        snap2["threads"][0]["comments"][1]["turn"]["repo"],
        json!("empathic/clax")
    );
    assert_eq!(
        snap2["threads"][0]["comments"][1]["turn"]["has_trace"],
        json!(true)
    );

    // Snippet endpoint now succeeds with 200 and `Cache-Control: private, no-store`.
    let snip_ok = raw
        .get(u(
            &ts,
            &format!("/api/artifacts/{aid}/threads/{tid}/toolpath?comment_id={cid}"),
        ))
        .header(HOST, &host)
        .header(COOKIE, format!("clax_session={owner_cookie}"))
        .send()
        .await
        .unwrap();
    assert_eq!(snip_ok.status(), 200);
    assert_eq!(
        snip_ok.headers()[CACHE_CONTROL].to_str().unwrap(),
        "private, no-store"
    );
    let snip_body: Value = snip_ok.json().await.unwrap();
    assert!(!snip_body["steps"].as_array().unwrap().is_empty());
}
