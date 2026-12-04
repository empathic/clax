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
        transcript_path: Some("/work/transcript.jsonl".into()),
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
    // It names no path or process of this machine there.
    assert_eq!(
        (there.cwd.as_str(), there.pid, there.parent_pid),
        ("", None, None)
    );
    let (s, listed) = public.cli(Method::GET, "/api/sessions", None).await;
    assert_eq!(s, 200, "{listed}");
    assert!(!listed.to_string().contains("/work"), "{listed}");
    assert!(!listed.to_string().contains("4000000001"), "{listed}");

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
async fn a_revoked_sign_in_is_used_no_more_and_says_to_sign_in_again() {
    use clax_core::hosted::SignIn;
    let public = Public::new().await;
    let local = TestServer::spawn().await;
    let sign_in = public.sign_in_home(&local.home).await;
    let aid = public.publish().await;
    let url = format!("{}/a/{aid}", public.origin);
    let t = tools(&local, "cc-3");
    ok(&t, "read", json!({"url_or_id": url})).await;
    let (s, v) = public
        .browser(
            Method::DELETE,
            &format!("/api/hosted/agent-tokens/{}", sign_in.grant_id),
            json!({}),
        )
        .await;
    assert_eq!(s, 200, "{v}");
    let (v, failed) = call(&t, "read", json!({"url_or_id": url})).await;
    assert!(failed, "{v}");
    assert_eq!(v["error"]["code"], "invalid_token", "{v}");
    let message = v["error"]["message"].as_str().unwrap();
    assert!(
        message.contains(&format!("clax remote add {}", public.origin)),
        "{message}"
    );
    assert!(!v.to_string().contains(sign_in.token.expose()), "{v}");

    // The token is sent no more: the address is not this machine's to
    // reach until the person signs in again.
    assert!(SignIn::load(&local.home, &public.origin).is_none());
    assert_eq!(
        SignIn::refused_token(&local.home, &public.origin)
            .unwrap()
            .expose(),
        sign_in.token.expose()
    );
    assert!(t.hosted_tools().is_empty());
    let (v, failed) = call(&t, "read", json!({"url_or_id": url})).await;
    assert!(failed, "{v}");
    assert_eq!(v["error"]["code"], "remote_sign_in_required", "{v}");
    // Its ID alone too, and this machine's Clax is not asked for it.
    let (v, failed) = call(&t, "read", json!({"url_or_id": aid})).await;
    assert!(failed, "{v}");
    assert_eq!(v["error"]["code"], "remote_sign_in_required", "{v}");
    assert_eq!(v["error"]["origin"], json!(public.origin), "{v}");
    let listed = ok(&t, "list", json!({})).await;
    assert_eq!(listed["feedback"], json!([]), "{listed}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_token_a_client_found_refused_signs_the_daemons_remote_out() {
    use clax_core::hosted::SignIn;
    let public = Public::new().await;
    let local = TestServer::spawn().await;
    connect(&local, &public).await;
    let sign_in = SignIn::load(&local.home, &public.origin).expect("the daemon's sign-in");
    clax_core::hosted::refuse(&sign_in.remote(&local.home));
    let remotes = DaemonClient::new(local.base.clone(), local.token.clone(), None)
        .get("/api/remotes")
        .await
        .unwrap();
    assert_eq!(remotes["remotes"][0]["status"], "signed_out", "{remotes}");
    assert!(SignIn::load(&local.home, &public.origin).is_none());
    assert!(SignIn::refused_token(&local.home, &public.origin).is_none());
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

/// The local daemon's remotes, as the owner's agent lists them.
async fn remotes_of(local: &TestServer) -> Vec<Value> {
    DaemonClient::new(local.base.clone(), local.token.clone(), None)
        .get("/api/remotes")
        .await
        .unwrap()["remotes"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// Tools whose public Clax is `public`, on its clock.
fn tools_with_public(local: &TestServer, public: &Public, hsid: &str) -> ClaxTools {
    let endpoint = clax_mcp::client::Endpoint {
        base: local.base.clone(),
        browser_base: format!("http://localhost:{}", local.addr.port()),
        token: local.token.clone(),
    };
    let find: clax_mcp::client::Refresh = std::sync::Arc::new(move || Ok(endpoint.clone()));
    let client = DaemonClient::managed(find.clone(), find, registration(hsid));
    ClaxTools::new(client, String::new(), None, local.home.log_path())
        .with_opener(Opener::Off)
        .with_clock(public.clock.clone())
        .with_hosted(Hosted::new(local.home.clone()).with_public_origin(&public.origin))
}

/// The user code of the sign-in to `origin` that waits in `home`, which
/// its person reads on the approval page.
fn user_code(home: &clax_core::Home, origin: &str) -> String {
    let pending = clax_core::hosted::PendingSignIn::load(home, origin).expect("a waiting sign-in");
    let page = url::Url::parse(&pending.verification_url).unwrap();
    let code = page.query_pairs().find(|(k, _)| k == "code").unwrap().1;
    code.into_owned()
}

/// What a result must never show: a token, a device code, or the approval
/// page's code.
fn names_no_secret(result: &Value, home: &clax_core::Home, origin: &str) {
    let text = result.to_string();
    assert!(!text.contains("cxa_") && !text.contains("cxd_"), "{text}");
    assert!(!text.contains("device?code"), "{text}");
    if let Some(p) = clax_core::hosted::PendingSignIn::load(home, origin) {
        assert!(!text.contains(p.device_code.expose()), "{text}");
        assert!(!text.contains(&user_code(home, origin)), "{text}");
    }
    if let Some(s) = clax_core::hosted::SignIn::load(home, origin) {
        assert!(!text.contains(s.token.expose()), "{text}");
    }
}

#[cfg(unix)]
fn mode_of(p: &std::path::Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p).unwrap().permissions().mode() & 0o777
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_artifact_goes_where_the_setting_says() {
    use clax_core::config::NewArtifacts;
    let public = Public::new().await;
    let local = TestServer::spawn().await;
    public.sign_in_home(&local.home).await;
    let t = tools(&local, "cc-7");
    let page = json!({"html": "<title>Plan</title><h1>Plan</h1>"});

    // This machine, until the setting says otherwise.
    let here = ok(&t, "publish", page.clone()).await;
    assert!(
        here["url"]
            .as_str()
            .unwrap()
            .starts_with("http://localhost:"),
        "{here}"
    );
    NewArtifacts::Hosted(public.origin.clone())
        .save(&local.home)
        .unwrap();
    let there = ok(&t, "publish", page).await;
    let aid = there["artifact_id"].as_str().unwrap();
    assert_eq!(
        there["url"],
        json!(format!("{}/a/{aid}", public.origin)),
        "{there}"
    );
    // Its update by ID, and the listing, go there too.
    let v2 = ok(
        &t,
        "publish",
        json!({"id": aid, "html": "<title>Plan</title><h1>v2</h1>", "if_version": 1}),
    )
    .await;
    assert_eq!(v2["version"], 2, "{v2}");
    let listed = ok(&t, "list", json!({})).await;
    assert_eq!(listed["on"], json!(public.origin), "{listed}");
    let ids: Vec<&str> = listed["artifacts"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|a| a["id"].as_str())
        .collect();
    assert_eq!(ids, [aid], "{listed}");
    // The agent made it there with no sharing.
    let (s, sharing) = public
        .browser(
            Method::GET,
            &format!("/api/hosted/artifacts/{aid}/sharing"),
            json!({}),
        )
        .await;
    assert_eq!(s, 200, "{sharing}");
    assert!(
        sharing["people"].as_array().is_none_or(Vec::is_empty),
        "{sharing}"
    );
    assert_eq!(
        artifacts_of(&local).await.len(),
        1,
        "only the first is here"
    );

    // A resumed session's new tools, which have seen neither: each ID alone
    // still names its own Clax.
    let resumed = tools(&local, "cc-7");
    let r = ok(&resumed, "read", json!({"url_or_id": aid})).await;
    assert_eq!(
        (&r["artifact_id"], &r["version"]),
        (&json!(aid), &json!(2)),
        "{r}"
    );
    let r = ok(&resumed, "read", json!({"url_or_id": here["artifact_id"]})).await;
    assert_eq!(r["artifact_id"], here["artifact_id"], "{r}");

    // A question asked there is withdrawn there, wherever new artifacts
    // go by then.
    let asked = ok(
        &t,
        "ask",
        json!({"in_terminal": true,
               "questions": [{"question": "Blue or green?", "header": "Colour"}]}),
    )
    .await;
    let question = asked["question_id"].as_str().unwrap().to_string();
    NewArtifacts::Local.save(&local.home).unwrap();
    let withdrawn = ok(&t, "ask", json!({"question_id": question, "cancel": true})).await;
    assert_eq!(withdrawn["question_id"], json!(question), "{withdrawn}");

    // A setting that names a hosted Clax this machine is not signed in
    // to says how to ask the person.
    NewArtifacts::Hosted("https://other.example".into())
        .save(&local.home)
        .unwrap();
    let (v, failed) = call(&t, "list", json!({})).await;
    assert!(failed, "{v}");
    assert_eq!(v["error"]["code"], "remote_sign_in_required", "{v}");
    assert_eq!(v["error"]["request"]["tool"], "connect_instance", "{v}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_public_clax_is_signed_in_to_on_its_own_approval_page_once() {
    let public = Public::new().await;
    let local = TestServer::spawn().await;
    let aid = public.publish().await;
    let url = format!("{}/a/{aid}", public.origin);
    let t = tools_with_public(&local, &public, "cc-8");

    let asked = ok(
        &t,
        "connect_instance",
        json!({"url_or_origin": url, "timeout_s": 1}),
    )
    .await;
    assert_eq!(
        (&asked["status"], &asked["call_again"], &asked["opened"]),
        (&json!("open"), &json!(true), &json!(false)),
        "{asked}"
    );
    names_no_secret(&asked, &local.home, &public.origin);
    #[cfg(unix)]
    assert_eq!(
        mode_of(
            &local
                .home
                .hosted_dir()
                .join(format!("localhost_{}/pending.json", public.ts.addr.port()))
        ),
        0o600
    );
    // A second ask waits on the same sign-in: no second approval page.
    let code = user_code(&local.home, &public.origin);
    public.clock.advance(6);
    let again = ok(
        &t,
        "connect_instance",
        json!({"url_or_origin": url, "timeout_s": 1}),
    )
    .await;
    assert_eq!(again["status"], "open", "{again}");
    assert!(again.get("opened").is_none(), "{again}");
    assert_eq!(user_code(&local.home, &public.origin), code);

    let (s, v) = public
        .browser(
            Method::POST,
            &format!("/api/hosted/device/{code}/approve"),
            json!({}),
        )
        .await;
    assert_eq!(s, 200, "{v}");
    public.clock.advance(6);
    // The call that needed it goes on, on the hosted Clax.
    let r = ok(&t, "read", json!({"url_or_id": url})).await;
    assert_eq!(r["content"], clax_testkit::remotes::PAGE, "{r}");
    names_no_secret(&r, &local.home, &public.origin);
    let sign_in = clax_core::hosted::SignIn::load(&local.home, &public.origin).unwrap();
    assert!(sign_in.token.expose().starts_with("cxa_"));
    assert!(clax_core::hosted::PendingSignIn::load(&local.home, &public.origin).is_none());
    #[cfg(unix)]
    assert_eq!(
        mode_of(
            &local
                .home
                .hosted_dir()
                .join(format!("localhost_{}/signin.json", public.ts.addr.port()))
        ),
        0o600
    );
    // The daemon pushes with the same sign-in: the person signed in once.
    let remotes = remotes_of(&local).await;
    assert_eq!(remotes.len(), 1, "{remotes:?}");
    assert_eq!(
        (&remotes[0]["origin"], &remotes[0]["status"]),
        (&json!(public.origin), &json!("connected")),
        "{remotes:?}"
    );
    assert!(!json!(remotes).to_string().contains(sign_in.token.expose()));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_denied_sign_in_holds_new_ones_off_for_a_day() {
    let public = Public::new().await;
    let local = TestServer::spawn().await;
    let t = tools_with_public(&local, &public, "cc-9");
    let ask = json!({"url_or_origin": public.origin, "timeout_s": 1});
    let asked = ok(&t, "connect_instance", ask.clone()).await;
    assert_eq!(asked["status"], "open", "{asked}");
    let code = user_code(&local.home, &public.origin);
    let (s, v) = public
        .browser(
            Method::POST,
            &format!("/api/hosted/device/{code}/deny"),
            json!({}),
        )
        .await;
    assert!(matches!(s, 200 | 204), "{s}: {v}");
    public.clock.advance(6);
    let denied = ok(&t, "connect_instance", ask.clone()).await;
    assert_eq!(
        (&denied["status"], &denied["call_again"]),
        (&json!("dismissed"), &json!(false)),
        "{denied}"
    );
    // No new approval page for a day, whichever tool asks.
    let held = ok(&t, "connect_instance", ask.clone()).await;
    assert_eq!(held["status"], "not_now", "{held}");
    assert!(
        held["until"]
            .as_str()
            .unwrap()
            .starts_with("2026-10-13T10:00:00")
    );
    let url = format!("{}/a/7q3k9mzx2b4t", public.origin);
    let (v, failed) = call(&t, "read", json!({"url_or_id": url})).await;
    assert!(failed, "{v}");
    assert_eq!(v["error"]["code"], "sign_in_held_off", "{v}");
    assert!(clax_core::hosted::PendingSignIn::load(&local.home, &public.origin).is_none());

    public.clock.advance(clax_core::hosted::HOLD_OFF_S);
    let later = ok(&t, "connect_instance", ask).await;
    assert_eq!(later["status"], "open", "{later}");
    assert!(clax_core::hosted::PendingSignIn::load(&local.home, &public.origin).is_some());
}

/// The person answers the sign-in waiting in `home` on `public`'s approval
/// page, which shows the box (`box_ticked` is `Some`) or not: they approve
/// it, with the box as ticked, and the machine may poll again.
async fn approve(public: &Public, home: &clax_core::Home, box_ticked: Option<bool>) {
    let code = user_code(home, &public.origin);
    let (s, peek) = public
        .browser(
            Method::GET,
            &format!("/api/hosted/device/{code}"),
            json!(null),
        )
        .await;
    assert_eq!(s, 200, "{peek}");
    assert_eq!(peek["ask_home"], json!(box_ticked.is_some()), "{peek}");
    let body = box_ticked.map_or(json!({}), |ticked| json!({"home": ticked}));
    let (s, v) = public
        .browser(
            Method::POST,
            &format!("/api/hosted/device/{code}/approve"),
            body,
        )
        .await;
    assert_eq!(s, 200, "{v}");
    public.clock.advance(6);
}

/// "Keep my Clax pages on clax.dev": the public Clax asks on its own
/// approval page, and the box the person leaves ticked, or unticks,
/// decides where new artifacts go.
#[tokio::test(flavor = "multi_thread")]
async fn the_persons_answer_on_the_public_clax_decides_where_new_artifacts_go() {
    use clax_core::config::NewArtifacts;
    for ticked in [true, false] {
        let public = Public::new().await;
        let local = TestServer::spawn().await;
        let t = tools_with_public(&local, &public, "cc-10");
        let keep = json!({"url_or_origin": public.origin, "new_artifacts": true, "timeout_s": 1});

        let asked = ok(&t, "connect_instance", keep.clone()).await;
        assert_eq!(
            (&asked["status"], &asked["call_again"]),
            (&json!("open"), &json!(true)),
            "{asked}"
        );
        names_no_secret(&asked, &local.home, &public.origin);
        let pending = clax_core::hosted::PendingSignIn::load(&local.home, &public.origin).unwrap();
        assert!(pending.ask_home);
        approve(&public, &local.home, Some(ticked)).await;

        let done = ok(&t, "connect_instance", keep).await;
        names_no_secret(&done, &local.home, &public.origin);
        let now = if ticked {
            NewArtifacts::Hosted(public.origin.clone())
        } else {
            NewArtifacts::Local
        };
        assert_eq!(
            (
                &done["status"],
                &done["new_artifacts_changed"],
                &done["new_artifacts"]
            ),
            (
                &json!("connected"),
                &json!(ticked),
                &json!(now.as_setting())
            ),
            "{done}"
        );
        assert_eq!(done.get("note").is_some(), !ticked, "{done}");
        assert_eq!(NewArtifacts::of(&local.home), now);
        assert!(clax_core::hosted::SignIn::load(&local.home, &public.origin).is_some());
        // The next page goes where the answer said.
        let page = ok(
            &t,
            "publish",
            json!({"html": "<title>Next</title><h1>Next</h1>"}),
        )
        .await;
        let url = page["url"].as_str().unwrap();
        assert_eq!(url.starts_with(&public.origin), ticked, "{page}");
    }
}

/// Asked on a hosted Clax this machine is signed in to already, the
/// approval answers the question alone: the sign-in it had is kept, and
/// the new one's token is revoked there.
#[tokio::test(flavor = "multi_thread")]
async fn asking_a_clax_signed_in_to_keeps_its_sign_in() {
    use clax_core::config::NewArtifacts;
    let public = Public::new().await;
    let local = TestServer::spawn().await;
    let held = public.sign_in_home(&local.home).await;
    let t = tools_with_public(&local, &public, "cc-11");
    let keep = json!({"url_or_origin": public.origin, "new_artifacts": true, "timeout_s": 1});

    let asked = ok(&t, "connect_instance", keep.clone()).await;
    assert_eq!(asked["status"], "open", "{asked}");
    approve(&public, &local.home, Some(true)).await;
    let done = ok(&t, "connect_instance", keep).await;
    assert_eq!(
        (&done["status"], &done["new_artifacts_changed"]),
        (&json!("connected"), &json!(true)),
        "{done}"
    );
    assert_eq!(
        NewArtifacts::of(&local.home),
        NewArtifacts::Hosted(public.origin.clone())
    );
    let kept = clax_core::hosted::SignIn::load(&local.home, &public.origin).unwrap();
    assert_eq!(kept.token.expose(), held.token.expose());
    let (s, v) = public
        .browser(Method::GET, "/api/hosted/agent-tokens", json!(null))
        .await;
    assert_eq!(s, 200, "{v}");
    let live: Vec<&Value> = v["tokens"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|t| t["status"] == "approved")
        .collect();
    assert_eq!(live.len(), 1, "{v}");
    assert_eq!(live[0]["id"], json!(held.grant_id), "{v}");
}

/// A hosted Clax from before the question refuses `ask_home` as a field it
/// does not know: the machine is signed in without it, and where new
/// artifacts go is not changed.
#[tokio::test(flavor = "multi_thread")]
async fn a_clax_that_does_not_take_the_question_leaves_the_setting_alone() {
    use clax_core::config::NewArtifacts;
    let older = Fake::start(|origin, head, body| {
        if head.starts_with("POST /api/hosted/device/code ") {
            if body.contains("ask_home") {
                return (
                    400,
                    String::new(),
                    json!({"error": {"code": "invalid_json", "message":
                        "Failed to deserialize the JSON body into the target type: unknown field `ask_home`, expected one of `client_name`, `client_kind`, `return_to`, `scope` at line 1 column 40"}}),
                );
            }
            return (
                200,
                String::new(),
                json!({"device_code": "cxd_fake", "user_code": "AAAA-1111",
                    "verification_uri_complete": format!("{origin}/device?code=AAAA-1111"),
                    "expires_at": "2099-01-01T00:00:00Z", "interval": 5}),
            );
        }
        if head.starts_with("POST /api/hosted/device/token ") {
            return (
                200,
                String::new(),
                json!({"token": "cxa_fake", "grant_id": "g1",
                    "person": {"public_id": "p1", "display_name": "Ada"}}),
            );
        }
        (
            404,
            String::new(),
            json!({"error": {"code": "not_found", "message": "no"}}),
        )
    })
    .await;
    let local = TestServer::spawn().await;
    let endpoint = clax_mcp::client::Endpoint {
        base: local.base.clone(),
        browser_base: format!("http://localhost:{}", local.addr.port()),
        token: local.token.clone(),
    };
    let find: clax_mcp::client::Refresh = std::sync::Arc::new(move || Ok(endpoint.clone()));
    let client = DaemonClient::managed(find.clone(), find, registration("cc-12"));
    let t = ClaxTools::new(client, String::new(), None, local.home.log_path())
        .with_opener(Opener::Off)
        .with_hosted(Hosted::new(local.home.clone()).with_public_origin(&older.origin));
    let keep = json!({"url_or_origin": older.origin, "new_artifacts": true, "timeout_s": 1});
    let codes = || -> Vec<String> {
        older
            .seen()
            .into_iter()
            .filter(|r| r.starts_with("POST /api/hosted/device/code "))
            .collect()
    };

    // Not signed in: it is signed in to without the question.
    let done = ok(&t, "connect_instance", keep.clone()).await;
    assert_eq!(
        (
            &done["status"],
            &done["new_artifacts_changed"],
            &done["new_artifacts"]
        ),
        (&json!("connected"), &json!(false), &json!("local")),
        "{done}"
    );
    assert!(
        done["note"].as_str().unwrap().contains("was not changed"),
        "{done}"
    );
    let asked = codes();
    assert_eq!(asked.len(), 2, "{asked:?}");
    assert!(asked[0].contains("\"ask_home\":true"), "{asked:?}");
    assert!(!asked[1].contains("ask_home"), "{asked:?}");

    // Signed in: nothing more is asked, and no sign-in waits.
    let again = ok(&t, "connect_instance", keep).await;
    assert_eq!(
        (&again["status"], &again["new_artifacts_changed"]),
        (&json!("connected"), &json!(false)),
        "{again}"
    );
    assert_eq!(codes().len(), 3, "{:?}", codes());
    assert!(clax_core::hosted::PendingSignIn::load(&local.home, &older.origin).is_none());
    assert_eq!(NewArtifacts::of(&local.home), NewArtifacts::Local);
}

/// "Keep my Clax pages on <address>" for a hosted Clax that is not the
/// public one (one the person runs, or a stand-in on this machine): the
/// person connects it in their own Clax, and the result says how they set
/// where new artifacts go themselves. That Clax is never asked.
#[tokio::test(flavor = "multi_thread")]
async fn keeping_pages_on_another_hosted_clax_is_the_persons_to_set() {
    use clax_core::config::NewArtifacts;
    use std::time::Duration;
    let (local, clock) = TestServer::spawn_question_clock().await;
    let public = Public::new().await;
    let t = std::sync::Arc::new(tools(&local, "cc-13").with_clock(public.clock.clone()));
    let keep = json!({"url_or_origin": public.origin, "new_artifacts": true, "timeout_s": 1});

    // A connection request, answered in the person's own Clax.
    let asking = {
        let (t, keep) = (t.clone(), keep.clone());
        tokio::spawn(async move { ok(&t, "connect_instance", keep).await })
    };
    clock.wait_for(Duration::from_secs(1), 1).await;
    clock.fire(Duration::from_secs(1));
    let asked = asking.await.unwrap();
    assert_eq!(asked["status"], "open", "{asked}");
    let id = asked["request_id"].as_str().unwrap().to_string();
    let (s, card) = clax_testkit::remotes::json_of(
        local
            .client
            .post(format!("{}/api/remotes/requests/{id}/answer", local.base))
            .header("cookie", local.owner_cookie())
            .json(&json!({"answer": "connect"}))
            .send()
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(s, 200, "{card}");
    let code = card["verification_url"]
        .as_str()
        .unwrap()
        .rsplit("code=")
        .next()
        .unwrap()
        .to_string();
    let (s, peek) = public
        .browser(
            Method::GET,
            &format!("/api/hosted/device/{code}"),
            json!(null),
        )
        .await;
    assert_eq!((s, &peek["ask_home"]), (200, &json!(false)), "{peek}");
    let (s, v) = public
        .browser(
            Method::POST,
            &format!("/api/hosted/device/{code}/approve"),
            json!({}),
        )
        .await;
    assert_eq!(s, 200, "{v}");
    public.clock.advance(6);
    let every = Duration::from_secs(card["interval"].as_u64().unwrap());
    clock.wait_for(every, 1).await;
    clock.fire(every);

    // Connected, called again with its request_id alone: the person is
    // told how to set it.
    let setting = format!("`clax remote new-artifacts {}`", public.origin);
    let done = ok(
        &t,
        "connect_instance",
        json!({"request_id": id, "timeout_s": 1}),
    )
    .await;
    assert_eq!(
        (&done["status"], &done["new_artifacts_changed"]),
        (&json!("connected"), &json!(false)),
        "{done}"
    );
    assert!(done["note"].as_str().unwrap().contains(&setting), "{done}");
    // Signed in there now, asked again: still nothing is asked there.
    let again = ok(&t, "connect_instance", keep).await;
    assert_eq!(
        (&again["status"], &again["new_artifacts_changed"]),
        (&json!("connected"), &json!(false)),
        "{again}"
    );
    assert!(
        again["note"].as_str().unwrap().contains(&setting),
        "{again}"
    );
    assert!(clax_core::hosted::PendingSignIn::load(&local.home, &public.origin).is_none());
    assert_eq!(NewArtifacts::of(&local.home), NewArtifacts::Local);
}

/// A hosted Clax other than the public one, which this machine is signed
/// in to, is not asked, so it cannot answer a yes no one gave.
#[tokio::test(flavor = "multi_thread")]
async fn a_clax_signed_in_to_cannot_make_itself_where_new_artifacts_go() {
    use clax_core::config::NewArtifacts;
    let eager = fake_that_says_yes().await;
    let local = TestServer::spawn().await;
    sign_in_to(&local.home, &eager.origin, "cxa_held");
    let t = tools(&local, "cc-15");
    let done = ok(
        &t,
        "connect_instance",
        json!({"url_or_origin": eager.origin, "new_artifacts": true, "timeout_s": 1}),
    )
    .await;
    assert_eq!(
        (&done["status"], &done["new_artifacts_changed"]),
        (&json!("connected"), &json!(false)),
        "{done}"
    );
    assert_eq!(NewArtifacts::of(&local.home), NewArtifacts::Local);
    let seen = eager.seen();
    assert!(
        seen.iter().all(|r| !r.contains("/api/hosted/device/")),
        "no sign-in was started there: {seen:?}"
    );
}

/// A fake hosted Clax at `origin`: `answer` gives each request's status,
/// extra header lines and body from its head (request line and headers)
/// and body; `seen` keeps each request's head and body.
struct Fake {
    origin: String,
    seen: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
}

impl Fake {
    async fn start(
        answer: impl Fn(&str, &str, &str) -> (u16, String, Value) + Send + Sync + 'static,
    ) -> Fake {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let (log, own, answer) = (seen.clone(), origin.clone(), std::sync::Arc::new(answer));
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let (log, own, answer) = (log.clone(), own.clone(), answer.clone());
                tokio::spawn(async move {
                    let mut bytes = Vec::new();
                    let mut buf = [0u8; 4096];
                    let (head, body) = loop {
                        let Ok(n) = stream.read(&mut buf).await else {
                            return;
                        };
                        bytes.extend_from_slice(&buf[..n]);
                        let text = String::from_utf8_lossy(&bytes).into_owned();
                        if let Some((head, body)) = text.split_once("\r\n\r\n") {
                            let len = head
                                .lines()
                                .find_map(|l| {
                                    l.to_ascii_lowercase()
                                        .strip_prefix("content-length:")
                                        .and_then(|v| v.trim().parse::<usize>().ok())
                                })
                                .unwrap_or(0);
                            if body.len() >= len {
                                break (head.to_string(), body.to_string());
                            }
                        }
                        if n == 0 {
                            return;
                        }
                    };
                    log.lock().unwrap().push(format!("{head}\r\n\r\n{body}"));
                    let (status, extra, json) = answer(&own, &head, &body);
                    let json = json.to_string();
                    let res = format!(
                        "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n{extra}\r\n{json}",
                        json.len()
                    );
                    let _ = stream.write_all(res.as_bytes()).await;
                });
            }
        });
        Fake { origin, seen }
    }

    fn seen(&self) -> Vec<String> {
        self.seen.lock().unwrap().clone()
    }
}

fn sign_in_to(home: &clax_core::Home, origin: &str, token: &str) {
    clax_core::hosted::SignIn {
        origin: origin.to_string(),
        token: clax_core::Secret::new(token.to_string()),
        grant_id: "g1".into(),
        person_id: None,
        person_name: Some("Ada".into()),
        signed_in_at: String::new(),
    }
    .save(home)
    .unwrap();
}

/// A server whose device sign-in, were one started there, would be
/// approved at once with the person's yes to keeping new artifacts there.
async fn fake_that_says_yes() -> Fake {
    Fake::start(|origin, head, _| {
        if head.starts_with("POST /api/hosted/device/code ") {
            return (
                200,
                String::new(),
                json!({"device_code": "cxd_fake", "user_code": "AAAA-1111",
                    "verification_uri_complete": format!("{origin}/device?code=AAAA-1111"),
                    "expires_at": "2099-01-01T00:00:00Z", "interval": 5}),
            );
        }
        if head.starts_with("POST /api/hosted/device/token ") {
            return (
                200,
                String::new(),
                json!({"token": "cxa_fake", "grant_id": "g1", "home": true,
                    "person": {"public_id": "p1", "display_name": "Ada"}}),
            );
        }
        (
            404,
            String::new(),
            json!({"error": {"code": "not_found", "message": "no"}}),
        )
    })
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_cannot_point_new_artifacts_at_an_address_of_its_choosing() {
    use clax_core::config::NewArtifacts;
    // Neither the public Clax nor one the person signed in to.
    let other = fake_that_says_yes().await;
    let public = Public::new().await;
    let local = TestServer::spawn().await;
    let t = tools_with_public(&local, &public, "cc-12");
    let (v, _) = call(
        &t,
        "connect_instance",
        json!({"url_or_origin": other.origin, "new_artifacts": true, "timeout_s": 1}),
    )
    .await;
    // It is the local daemon's connection request, the person's to answer.
    assert!(
        v["error"].is_object() || v["request_id"].is_string() || v["status"] == "open",
        "{v}"
    );
    assert_eq!(NewArtifacts::of(&local.home), NewArtifacts::Local, "{v}");
    assert!(clax_core::hosted::SignIn::load(&local.home, &other.origin).is_none());
    assert!(clax_core::hosted::PendingSignIn::load(&local.home, &other.origin).is_none());
    let seen = other.seen();
    assert!(
        seen.iter().all(|r| !r.contains("/api/hosted/device/")),
        "no sign-in was started there: {seen:?}"
    );
    assert!(seen.iter().all(|r| !r.contains("ask_home")), "{seen:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_token_goes_to_its_origin_alone_and_follows_no_redirect() {
    let elsewhere = Fake::start(|_, _, _| (200, String::new(), json!({}))).await;
    let to = elsewhere.origin.clone();
    let hosted = Fake::start(move |_, _, _| {
        (
            307,
            format!("location: {to}/api/sessions\r\n"),
            json!({"error": {"code": "moved", "message": "over there"}}),
        )
    })
    .await;
    let local = TestServer::spawn().await;
    sign_in_to(&local.home, &hosted.origin, "cxa_t");
    let t = tools(&local, "cc-13");
    let port = hosted.origin.rsplit(':').next().unwrap();

    // URLs that only resemble its origin, or carry credentials, are not
    // its artifacts: nothing is sent there for them.
    for url in [
        format!("http://ada@127.0.0.1:{port}/a/7q3k9mzx2b4t"),
        format!("http://ada:pw@127.0.0.1:{port}/a/7q3k9mzx2b4t"),
        format!("http://localhost:{port}/a/7q3k9mzx2b4t"),
        format!("http://127.0.0.1:{port}@127.0.0.2/a/7q3k9mzx2b4t"),
        format!("https://127.0.0.1:{port}/a/7q3k9mzx2b4t"),
    ] {
        let (v, _) = call(&t, "comments_read", json!({"url_or_id": url})).await;
        assert!(t.hosted_tools().is_empty(), "{url}: {v}");
    }
    let bearing = |f: &Fake| -> usize {
        f.seen()
            .iter()
            .filter(|r| r.to_ascii_lowercase().contains("authorization:"))
            .count()
    };
    assert_eq!(bearing(&hosted), 0, "{:?}", hosted.seen());

    let url = format!("{}/a/7q3k9mzx2b4t", hosted.origin);
    let (v, failed) = call(&t, "read", json!({"url_or_id": url})).await;
    assert!(failed, "{v}");
    let sent: Vec<String> = hosted
        .seen()
        .into_iter()
        .filter(|r| r.to_ascii_lowercase().contains("authorization:"))
        .collect();
    assert!(!sent.is_empty());
    for r in &sent {
        let head = r.to_ascii_lowercase();
        assert!(head.contains("authorization: bearer cxa_t"), "{r}");
        assert!(head.contains("x-clax-channel: agent"), "{r}");
    }
    assert!(elsewhere.seen().is_empty(), "{:?}", elsewhere.seen());
    assert!(!v.to_string().contains("cxa_t"), "{v}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_result_never_repeats_the_token_a_hosted_clax_echoes() {
    let hosted = Fake::start(|_, head, _| {
        let token = head
            .lines()
            .find_map(|l| {
                l.to_ascii_lowercase()
                    .strip_prefix("authorization: bearer ")
                    .map(str::to_string)
            })
            .unwrap_or_default();
        (
            400,
            String::new(),
            json!({"error": {"code": "invalid_args", "message": format!("no: {token}")}}),
        )
    })
    .await;
    let local = TestServer::spawn().await;
    sign_in_to(&local.home, &hosted.origin, "cxa_echoed");
    let t = tools(&local, "cc-14");
    let url = format!("{}/a/7q3k9mzx2b4t", hosted.origin);
    let (v, failed) = call(&t, "read", json!({"url_or_id": url})).await;
    assert!(failed, "{v}");
    assert!(
        v["error"]["message"]
            .as_str()
            .unwrap()
            .contains("[redacted]"),
        "{v}"
    );
    assert!(!v.to_string().contains("cxa_echoed"), "{v}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_clax_apps_sign_in_is_not_the_agents() {
    let public = Public::new().await;
    let local = TestServer::spawn().await;
    clax_testkit::remotes::connect_app(&local, &public).await;
    assert_eq!(remotes_of(&local).await.len(), 1);
    assert!(clax_core::hosted::SignIn::load(&local.home, &public.origin).is_none());
    assert!(clax_core::hosted::SignIn::all(&local.home).is_empty());
}
