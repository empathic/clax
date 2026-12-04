//! Tool calls made straight to a hosted Clax this machine is signed in to
//! (`clax_mcp::hosted`): the artifact's address decides the server, and
//! nothing of the call passes through the local daemon.

use clax_core::remote::SessionKey;
use clax_mcp::hosted::Hosted;
use clax_mcp::tools::{ClaxTools, Opener};
use clax_mcp::{ClientError, DaemonClient};
use clax_testkit::TestServer;
use clax_testkit::remotes::{Public, connect};
use reqwest::Method;
use rmcp::model::{CallToolRequestParams, CallToolResponse};
use serde_json::{Value, json};

fn registration(hsid: &str) -> clax_core::RegisterSession {
    clax_core::RegisterSession {
        harness: "claude".into(),
        harness_session_id: Some(hsid.into()),
        cwd: "/work".into(),
        pid: Some(4_000_000_000),
        parent_pid: Some(4_000_000_001),
        repo: Some("web".into()),
        branch: Some("fix/axis".into()),
        ..Default::default()
    }
}

/// A shim's tools on `local`, reaching the hosted Clax instances its home
/// is signed in to.
pub fn tools(local: &TestServer, hsid: &str) -> ClaxTools {
    let endpoint = clax_mcp::client::Endpoint {
        base: local.base.clone(),
        browser_base: format!("http://localhost:{}", local.addr.port()),
        token: local.token.clone(),
    };
    let find: clax_mcp::client::Refresh = std::sync::Arc::new(move || Ok(endpoint.clone()));
    let client = DaemonClient::managed(find.clone(), find, registration(hsid));
    ClaxTools::new(client, String::new(), None, local.home.log_path())
        .with_opener(Opener::Off)
        .with_hosted(Hosted::new(local.home.clone()))
}

/// The result of tool `name` called with `args`, and whether it is an
/// error.
pub async fn call(t: &ClaxTools, name: &'static str, args: Value) -> (Value, bool) {
    let r = t
        .call_direct(
            CallToolRequestParams::new(name).with_arguments(args.as_object().unwrap().clone()),
        )
        .await
        .unwrap();
    let CallToolResponse::Complete(r) = r else {
        panic!("{name} completes")
    };
    let v = serde_json::from_str(&r.content[0].as_text().unwrap().text).unwrap();
    (v, r.is_error == Some(true))
}

async fn ok(t: &ClaxTools, name: &'static str, args: Value) -> Value {
    let (v, failed) = call(t, name, args).await;
    assert!(!failed, "{name}: {v}");
    v
}

async fn artifacts_of(ts: &TestServer) -> Vec<Value> {
    let c = DaemonClient::new(ts.base.clone(), ts.token.clone(), None);
    c.list().await.unwrap()["artifacts"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_that_names_a_hosted_artifact_is_made_to_that_clax() {
    let public = Public::new().await;
    let local = TestServer::spawn().await;
    public.sign_in_home(&local.home).await;
    let aid = public.publish().await;
    let url = format!("{}/a/{aid}", public.origin);
    let t = tools(&local, "cc-1");

    let r = ok(&t, "read", json!({"url_or_id": url})).await;
    assert_eq!(r["content"], clax_testkit::remotes::PAGE, "{r}");
    assert_eq!(r["artifact_id"], json!(aid), "{r}");

    // The session there is this agent session's, kept for the hooks.
    let sessions = clax_core::hosted::sessions(&local.home, &public.origin);
    let key = SessionKey::Harness {
        harness: "claude",
        id: "cc-1",
    };
    let kept = sessions.read(&key).unwrap().expect("a credential file");
    let there = t.hosted_tools()[0].client().session().unwrap();
    assert_eq!(there.id, kept.session);
    assert_eq!(
        (there.harness.as_str(), there.harness_session_id.as_deref()),
        ("claude", Some("cc-1"))
    );
    assert_eq!(there.cwd, "/work");

    let r = ok(
        &t,
        "publish",
        json!({"url": url, "html": "<title>Plan</title><h1>v2</h1>", "if_version": 1,
               "capabilities": {"db": {}}}),
    )
    .await;
    assert_eq!((&r["version"], &r["url"]), (&json!(2), &json!(url)), "{r}");
    // Its ID alone names the hosted Clax from here on.
    let r = ok(&t, "read", json!({"url_or_id": aid})).await;
    assert_eq!(r["version"], 2, "{r}");

    let files = tempfile::tempdir().unwrap();
    let note = files.path().join("note.txt");
    std::fs::write(&note, "asset bytes").unwrap();
    let r = ok(
        &t,
        "asset_upload",
        json!({"url_or_id": url, "file_path": note}),
    )
    .await;
    assert_eq!(r["assets"].as_array().map(Vec::len), Some(1), "{r}");

    let r = ok(
        &t,
        "db_set",
        json!({"url_or_id": url, "collection": "notes", "doc_id": "n1", "data": {"text": "hi"}}),
    )
    .await;
    assert_eq!(r["artifact_id"], json!(aid), "{r}");
    let r = ok(
        &t,
        "db_get",
        json!({"url_or_id": aid, "collection": "notes", "doc_id": "n1"}),
    )
    .await;
    assert_eq!(r["doc"]["data"]["text"], "hi", "{r}");

    let tid = public
        .browser_thread(
            &aid,
            &public.cookie,
            json!({"kind": "artifact"}),
            "@agent tighten the intro",
        )
        .await["id"]
        .as_str()
        .unwrap()
        .to_string();
    let r = ok(&t, "watch", json!({"url_or_id": url})).await;
    assert_eq!(r["artifact_id"], json!(aid), "{r}");
    let r = ok(&t, "comments_read", json!({"url_or_id": url})).await;
    assert_eq!(r["threads"][0]["thread_id"], json!(tid), "{r}");
    let r = ok(
        &t,
        "comments_reply",
        json!({"url_or_id": url, "thread_id": tid, "text": "Done."}),
    )
    .await;
    assert_eq!(r["replied"], true, "{r}");
    let r = ok(
        &t,
        "comments_resolve",
        json!({"url_or_id": aid, "thread_id": tid}),
    )
    .await;
    assert_eq!(r["resolved"], true, "{r}");

    let (v, failed) = call(&t, "publish_public", json!({"url_or_id": url})).await;
    assert!(failed, "{v}");
    assert_eq!(v["error"]["code"], "on_hosted", "{v}");

    // Nothing was copied here, and no stand-in session or mirror was made.
    assert!(artifacts_of(&local).await.is_empty());
    let local_sessions = DaemonClient::new(local.base.clone(), local.token.clone(), None)
        .get("/api/sessions?live=true")
        .await
        .unwrap();
    assert!(
        local_sessions["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .all(|s| s["harness_session_id"] == "cc-1"),
        "{local_sessions}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pushed_copys_address_is_still_the_local_artifact() {
    let public = Public::new().await;
    let local = TestServer::spawn().await;
    connect(&local, &public).await;
    assert!(
        clax_core::hosted::SignIn::load(&local.home, &public.origin).is_some(),
        "the daemon's sign-in is the clients' too"
    );
    let t = tools(&local, "cc-2");
    let made = ok(
        &t,
        "publish",
        json!({"html": "<title>Mine</title><h1>Mine</h1>"}),
    )
    .await;
    let id = made["artifact_id"].as_str().unwrap();
    let (s, pushed) = clax_testkit::remotes::owner_post(
        &local,
        &format!("/api/artifacts/{id}/push"),
        json!({"remote": public.origin}),
    )
    .await;
    assert_eq!(s, 200, "{pushed}");
    let public_url = pushed["url"].as_str().unwrap();

    let r = ok(&t, "read", json!({"url_or_id": public_url})).await;
    assert_eq!(r["artifact_id"], json!(id), "{r}");
    assert!(t.hosted_tools().is_empty(), "no session was made there");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_revoked_sign_in_says_to_sign_in_again() {
    let public = Public::new().await;
    let local = TestServer::spawn().await;
    let sign_in = public.sign_in_home(&local.home).await;
    let aid = public.publish().await;
    let url = format!("{}/a/{aid}", public.origin);
    let (s, v) = public
        .browser(
            Method::DELETE,
            &format!("/api/hosted/agent-tokens/{}", sign_in.grant_id),
            json!({}),
        )
        .await;
    assert_eq!(s, 200, "{v}");
    let (v, failed) = call(&tools(&local, "cc-3"), "read", json!({"url_or_id": url})).await;
    assert!(failed, "{v}");
    assert_eq!(v["error"]["code"], "invalid_token", "{v}");
    let message = v["error"]["message"].as_str().unwrap();
    assert!(
        message.contains(&format!("clax remote add {}", public.origin)),
        "{message}"
    );
    assert!(!message.contains(sign_in.token.expose()), "{message}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_token_that_is_not_an_agent_token_is_refused() {
    let public = Public::new().await;
    let home = tempfile::tempdir().unwrap();
    let home = clax_core::Home::at(home.path().join("ax"));
    let sign_in = clax_core::hosted::SignIn {
        origin: public.origin.clone(),
        token: clax_core::Secret::new("cxa_not-a-token".into()),
        grant_id: "01J0000000000000000000000X".into(),
        person_id: None,
        person_name: None,
        signed_in_at: String::new(),
    };
    let client = DaemonClient::managed_remote(
        std::sync::Arc::new(sign_in.remote(&home)),
        registration("cc-4"),
    );
    assert!(client.is_hosted());
    let e = client.ensure_session().await.unwrap_err();
    let ClientError::Api { error, .. } = &e else {
        panic!("{e}");
    };
    assert_eq!(error["code"], "invalid_token", "{e}");
}

/// A thread on `aid` there, sent to the agent: its ID.
async fn send_thread(public: &Public, aid: &str, text: &str) -> String {
    let tid = public
        .browser_thread(aid, &public.cookie, clax_testkit::element_anchor(), text)
        .await["id"]
        .as_str()
        .unwrap()
        .to_string();
    let (s, v) = public
        .browser(
            Method::POST,
            &format!("/api/artifacts/{aid}/threads/{tid}/send"),
            json!({}),
        )
        .await;
    assert_eq!(s, 200, "{v}");
    tid
}

fn threads_in(result: &Value) -> Vec<&str> {
    result["feedback"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|i| i["thread_id"].as_str())
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_comment_sent_on_a_hosted_clax_reaches_the_session() {
    let public = Public::new().await;
    let local = TestServer::spawn().await;
    public.sign_in_home(&local.home).await;
    let aid = public.publish().await;
    let url = format!("{}/a/{aid}", public.origin);
    let t = tools(&local, "cc-5").with_others_wait(std::time::Duration::from_secs(60));
    ok(&t, "watch", json!({"url_or_id": url})).await;

    // With the result of a call made to the local Clax.
    let first = send_thread(&public, &aid, "Tighten the intro").await;
    let listed = ok(&t, "list", json!({})).await;
    assert_eq!(threads_in(&listed), [first.as_str()], "{listed}");
    assert!(
        listed["artifacts"].as_array().unwrap().is_empty(),
        "{listed}"
    );

    // And from a wait that names no artifact.
    let second = send_thread(&public, &aid, "And the outro").await;
    let waited = ok(&t, "wait_for_feedback", json!({"timeout_s": 30})).await;
    assert_eq!(threads_in(&waited), [second.as_str()], "{waited}");
    assert_eq!(waited["call_again"], false, "{waited}");
    // Its artifact's ID alone names the hosted Clax.
    let r = ok(
        &t,
        "comments_reply",
        json!({"url_or_id": aid, "thread_id": second, "text": "Done."}),
    )
    .await;
    assert_eq!(r["replied"], true, "{r}");
}

/// A TCP proxy in front of `upstream` that passes requests through, but
/// holds each feedback request (`/feedback?`) unanswered while `hold` is
/// set, forwarding it once `release` is notified.
async fn feedback_holding_proxy(
    upstream: String,
    hold: std::sync::Arc<std::sync::atomic::AtomicBool>,
    release: std::sync::Arc<tokio::sync::Notify>,
) -> u16 {
    use std::sync::atomic::Ordering;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((down, _)) = listener.accept().await {
            let (upstream, hold, release) = (upstream.clone(), hold.clone(), release.clone());
            tokio::spawn(async move {
                let Ok(up) = tokio::net::TcpStream::connect(&upstream).await else {
                    return;
                };
                let (mut down_r, mut down_w) = down.into_split();
                let (mut up_r, mut up_w) = up.into_split();
                tokio::spawn(async move {
                    let _ = tokio::io::copy(&mut up_r, &mut down_w).await;
                });
                let mut buf = vec![0u8; 16384];
                loop {
                    let Ok(n) = down_r.read(&mut buf).await else {
                        return;
                    };
                    if n == 0 {
                        return;
                    }
                    if String::from_utf8_lossy(&buf[..n]).contains("/feedback?") {
                        let released = release.notified();
                        if hold.load(Ordering::SeqCst) {
                            released.await;
                        }
                    }
                    if up_w.write_all(&buf[..n]).await.is_err() {
                        return;
                    }
                }
            });
        }
    });
    port
}

#[tokio::test(flavor = "multi_thread")]
async fn a_hosted_clax_that_does_not_answer_holds_no_result_up() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let public = Public::new().await;
    let local = TestServer::spawn().await;
    let (hold, release) = (
        std::sync::Arc::new(AtomicBool::new(false)),
        std::sync::Arc::new(tokio::sync::Notify::new()),
    );
    let port = feedback_holding_proxy(
        format!("127.0.0.1:{}", public.ts.addr.port()),
        hold.clone(),
        release.clone(),
    )
    .await;
    // The hosted Clax as this machine reaches it: through the proxy.
    let (token, grant_id) = public.sign_in_machine("test-machine").await;
    let origin = format!("http://127.0.0.1:{port}");
    clax_core::hosted::SignIn {
        origin: origin.clone(),
        token: clax_core::Secret::new(token),
        grant_id,
        person_id: None,
        person_name: None,
        signed_in_at: String::new(),
    }
    .save(&local.home)
    .unwrap();
    let aid = public.publish().await;
    let t = tools(&local, "cc-6").with_others_wait(std::time::Duration::ZERO);
    ok(
        &t,
        "watch",
        json!({"url_or_id": format!("{origin}/a/{aid}")}),
    )
    .await;

    hold.store(true, Ordering::SeqCst);
    let tid = send_thread(&public, &aid, "Tighten the intro").await;
    let listed = ok(&t, "list", json!({})).await;
    assert!(threads_in(&listed).is_empty(), "{listed}");

    // Its answer, once it comes, is kept for a later result.
    hold.store(false, Ordering::SeqCst);
    release.notify_waiters();
    loop {
        let listed = ok(&t, "list", json!({})).await;
        if threads_in(&listed) == [tid.as_str()] {
            break;
        }
        assert!(threads_in(&listed).is_empty(), "{listed}");
        tokio::task::yield_now().await;
    }
}
