use clax_realtime::feedback::FeedbackWaiters;
use clax_store::sessions::RegisterSession;
use clax_testkit::{TestServer, within};
use serde_json::Value;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

async fn sent_thread(ts: &TestServer) -> (String, String, String) {
    let s = ts.register_session("claude", "h1").await;
    let sid = s["id"].as_str().unwrap().to_string();
    let a = ts.publish_as(&sid, "T", "<h2>x</h2>").await;
    let aid = a["artifact"]["id"].as_str().unwrap().to_string();
    let t = ts.thread(&aid, 1, "hello").await;
    (sid, aid, t["id"].as_str().unwrap().to_string())
}

async fn poll(ts: &TestServer, sid: &str, query: &str) -> Value {
    let res = ts
        .authed(
            ts.client
                .get(format!("{}/api/sessions/{sid}/feedback{query}", ts.base)),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    res.json().await.unwrap()
}

/// The poll waits 600 s, past the HANG guard: an answer at all is the
/// send waking it.
#[tokio::test]
async fn long_poll_wakes_on_a_send_not_at_its_deadline() {
    let ts = TestServer::spawn().await;
    let (sid, aid, tid) = sent_thread(&ts).await;
    let req = ts.authed(
        ts.client
            .get(format!("{}/api/sessions/{sid}/feedback?wait=600", ts.base)),
    );
    let waiter = tokio::spawn(async move {
        let body: Value = req.send().await.unwrap().json().await.unwrap();
        body
    });
    ts.wait_parked_feedback_polls(&sid, "wait", 1).await;
    ts.send_thread(&aid, &tid).await;
    let body = within("the woken poll's answer", waiter).await.unwrap();
    assert_eq!(body["feedback"].as_array().unwrap().len(), 1);
    assert!(
        body["text"]
            .as_str()
            .unwrap()
            .starts_with("[clax] 1 comment sent to you:\n[clax] Comment sent to you on \"T\"")
    );
    assert_eq!(body["feedback"][0]["thread_id"], tid);
    let again = poll(&ts, &sid, "?tier=piggyback").await;
    assert!(
        again["feedback"].as_array().unwrap().is_empty(),
        "the wait tier acknowledged it"
    );
}

#[tokio::test]
async fn a_wait_with_nothing_returns_empty_after_the_wait() {
    let ts = TestServer::spawn().await;
    let (sid, _aid, _tid) = sent_thread(&ts).await;
    let body = within(
        "the poll's answer at its deadline",
        poll(&ts, &sid, "?wait=1"),
    )
    .await;
    assert_eq!(body["feedback"], serde_json::json!([]));
    assert_eq!(body["text"], Value::Null);
    // The daemon's clock: at least the wait, more on a loaded machine.
    let waited = body["waited_s"].as_u64().unwrap();
    assert!(waited >= 1, "{body}");
}

/// A long-poll whose client goes away while it waits is dropped with its
/// connection and takes nothing, so the row stays for the next tier. The
/// poll waits 600 s, so only the drop ends it before the send. This
/// covers only a drop during the wait: a drop that lands after the wake, while
/// the take runs on the blocking pool, still marks the rows delivered (and, for
/// the in-band `wait` tier, acknowledged), and they are not resent.
#[tokio::test]
async fn abandoned_long_poll_marks_nothing() {
    let ts = TestServer::spawn().await;
    let (sid, aid, tid) = sent_thread(&ts).await;
    let req = ts.authed(
        ts.client
            .get(format!("{}/api/sessions/{sid}/feedback?wait=600", ts.base)),
    );
    let waiter = tokio::spawn(async move { req.send().await });
    ts.wait_parked_feedback_polls(&sid, "wait", 1).await;
    waiter.abort();
    ts.wait_feedback_waiters(&sid, 0).await;
    ts.send_thread(&aid, &tid).await;
    let body = poll(&ts, &sid, "?tier=piggyback").await;
    assert_eq!(
        body["feedback"].as_array().unwrap().len(),
        1,
        "the dropped request took nothing"
    );
    assert_eq!(body["feedback"][0]["resent"], false);
}

#[tokio::test]
async fn tiers_gate_by_arming_and_resends_can_be_excluded() {
    let ts = TestServer::spawn().await;
    let (sid, aid, tid) = sent_thread(&ts).await;
    let res = ts
        .authed(
            ts.client
                .put(format!("{}/api/sessions/{sid}/watches/{aid}", ts.base)),
        )
        .json(&serde_json::json!({"replies_armed": false}))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    ts.send_thread(&aid, &tid).await;
    assert!(
        poll(&ts, &sid, "?tier=stop_hook").await["feedback"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        poll(&ts, &sid, "?tier=prompt_hook&resends=false").await["feedback"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
async fn ack_acknowledges_threads() {
    let ts = TestServer::spawn().await;
    let (sid, aid, tid) = sent_thread(&ts).await;
    ts.send_thread(&aid, &tid).await;
    let res = ts
        .authed(
            ts.client
                .post(format!("{}/api/sessions/{sid}/feedback/ack", ts.base)),
        )
        .json(&serde_json::json!({"thread_ids": [tid]}))
        .send()
        .await
        .unwrap();
    assert_eq!(res.json::<Value>().await.unwrap()["acknowledged"], 1);
    assert!(
        poll(&ts, &sid, "?tier=piggyback").await["feedback"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn ack_takes_at_most_its_cap_of_ids_per_list() {
    let ts = TestServer::spawn().await;
    let (sid, aid, tid) = sent_thread(&ts).await;
    ts.send_thread(&aid, &tid).await;
    let max = clax_core::feedback::MAX_ACK_IDS;
    let ack = |body: Value| {
        ts.authed(
            ts.client
                .post(format!("{}/api/sessions/{sid}/feedback/ack", ts.base)),
        )
        .json(&body)
        .send()
    };
    let mut over = vec![tid.clone(); max];
    over.push("01J00000000000000000000000".into());
    for key in ["thread_ids", "comment_ids"] {
        let res = ack(serde_json::json!({ key: over })).await.unwrap();
        assert_eq!(res.status(), 400, "{key}");
        let v = res.json::<Value>().await.unwrap();
        assert_eq!(v["error"]["code"], "invalid_json", "{key}: {v}");
    }
    // The cap itself is taken, and the refused requests acknowledged
    // nothing: the thread is acknowledged now.
    let res = ack(serde_json::json!({"thread_ids": vec![tid.clone(); max]}))
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    assert_eq!(res.json::<Value>().await.unwrap()["acknowledged"], 1);
}

#[tokio::test]
async fn ack_by_comment_ids_leaves_later_comments_pending() {
    let ts = TestServer::spawn().await;
    let (sid, aid, tid) = sent_thread(&ts).await;
    ts.send_thread(&aid, &tid).await;
    let view: Value = ts
        .get(&format!("/api/artifacts/{aid}/threads/{tid}"))
        .await
        .json()
        .await
        .unwrap();
    let first = view["thread"]["comments"][0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let later = ts
        .client
        .post(format!(
            "{}/api/artifacts/{aid}/threads/{tid}/comments",
            ts.base
        ))
        .header("cookie", format!("clax_viewer={}", ts.local_browser()))
        .json(&serde_json::json!({"body": "and the footer"}))
        .send()
        .await
        .unwrap();
    assert_eq!(later.status(), 201);
    let ack = |body: Value| {
        ts.authed(
            ts.client
                .post(format!("{}/api/sessions/{sid}/feedback/ack", ts.base)),
        )
        .json(&body)
        .send()
    };
    let res = ack(serde_json::json!({"comment_ids": [first]}))
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    assert_eq!(res.json::<Value>().await.unwrap()["acknowledged"], 1);
    let left = poll(&ts, &sid, "?tier=piggyback").await;
    let bodies: Vec<&str> = left["feedback"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["body"].as_str().unwrap())
        .collect();
    assert_eq!(bodies, ["and the footer"]);
    let res = ack(serde_json::json!({})).await.unwrap();
    assert_eq!(res.status(), 400);
    assert_eq!(
        res.json::<Value>().await.unwrap()["error"]["code"],
        "invalid_json"
    );
}

#[tokio::test]
async fn feedback_route_errors() {
    let ts = TestServer::spawn().await;
    let (sid, _aid, _tid) = sent_thread(&ts).await;
    assert_eq!(
        ts.get(&format!("/api/sessions/{sid}/feedback"))
            .await
            .status(),
        401
    );
    let bad = ts
        .authed(ts.client.get(format!(
            "{}/api/sessions/{sid}/feedback?tier=pigeon",
            ts.base
        )))
        .send()
        .await
        .unwrap();
    assert_eq!(
        bad.json::<Value>().await.unwrap()["error"]["code"],
        "invalid_tier"
    );
    let missing = ts
        .authed(
            ts.client
                .get(format!("{}/api/sessions/nope/feedback", ts.base)),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(missing.status(), 404);
}

/// The feedback long-poll is outside the request timeout: it stays in
/// progress while a timed request made after it started is cut off by that
/// timeout (408), and answers 200 when it ends. The session is made in the
/// store, the poll is watched in-process and ended by the daemon's
/// shutdown, so the only timed request is the one meant to time out, and
/// the outcome does not depend on how loaded the machine is.
#[tokio::test]
async fn long_poll_is_exempt_from_the_request_timeout() {
    let (stop, stopping) = tokio::sync::watch::channel(false);
    let held = Arc::new(OnceLock::new());
    let keep = held.clone();
    let ts = TestServer::spawn_with(move |s| {
        s.request_timeout = Duration::from_millis(50);
        s.shutdown = stopping;
        let _ = keep.set(s.feedback_waiters.clone());
    })
    .await;
    let waiters: Arc<FeedbackWaiters> = held.get().unwrap().clone();
    let sid = ts
        .store
        .register_session(
            &clax_core::audit::AuditCtx::DAEMON,
            RegisterSession {
                harness: "claude".into(),
                harness_session_id: Some("h1".into()),
                cwd: "/tmp/p".into(),
                pid: None,
                parent_pid: None,
                ..Default::default()
            },
        )
        .unwrap()
        .id;
    let req = ts.authed(
        ts.client
            .get(format!("{}/api/sessions/{sid}/feedback?wait=600", ts.base)),
    );
    let poll = tokio::spawn(async move { req.send().await.unwrap() });
    let started = async {
        loop {
            let changed = waiters.changed().notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            if waiters.count(&sid) == 1 {
                return;
            }
            changed.await;
        }
    };
    within("the poll in progress", started).await;
    let cut = ts.get_authed("/api/_test/sleep/60000").await;
    assert_eq!(cut.status(), 408, "a timed request outliving the timeout");
    assert_eq!(waiters.count(&sid), 1, "the poll outlived it");
    stop.send(true).unwrap();
    let res = within("shutting down ends the poll", poll).await.unwrap();
    assert_eq!(res.status(), 200);
    let body: Value = res.json().await.unwrap();
    assert_eq!(body["feedback"], serde_json::json!([]));
}

#[tokio::test]
async fn an_ended_session_cannot_poll_or_ack() {
    let ts = TestServer::spawn().await;
    let (sid, _aid, tid) = sent_thread(&ts).await;
    ts.authed(ts.client.patch(format!("{}/api/sessions/{sid}", ts.base)))
        .json(&serde_json::json!({"ended": true}))
        .send()
        .await
        .unwrap();
    // Answered at once: a 600 s wait outlasts the HANG guard.
    let res = within(
        "the ended session's poll",
        ts.authed(
            ts.client
                .get(format!("{}/api/sessions/{sid}/feedback?wait=600", ts.base)),
        )
        .send(),
    )
    .await
    .unwrap();
    assert_eq!(res.status(), 400);
    assert_eq!(
        res.json::<Value>().await.unwrap()["error"]["code"],
        "unknown_session"
    );
    let res = ts
        .authed(
            ts.client
                .post(format!("{}/api/sessions/{sid}/feedback/ack", ts.base)),
        )
        .json(&serde_json::json!({"thread_ids": [tid]}))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 400);
    assert_eq!(
        res.json::<Value>().await.unwrap()["error"]["code"],
        "unknown_session"
    );
    let missing = ts
        .authed(
            ts.client
                .post(format!("{}/api/sessions/nope/feedback/ack", ts.base)),
        )
        .json(&serde_json::json!({"thread_ids": []}))
        .send()
        .await
        .unwrap();
    assert_eq!(missing.status(), 404);
}

/// A Pi session in `wait_for_feedback` with its injection loop also polling:
/// the wait poll gets the rows, and the inject poll yields at once (its
/// `waited_s: 0`, the yield's answer; every poll waits 600 s, past the HANG
/// guard, so none ends at its deadline).
#[tokio::test]
async fn an_inject_poll_yields_to_a_wait_poll_of_the_same_session() {
    let ts = TestServer::spawn().await;
    let s = ts.register_session("pi", "p1").await;
    let sid = s["id"].as_str().unwrap().to_string();
    let a = ts.publish_as(&sid, "T", "<h2>x</h2>").await;
    let aid = a["artifact"]["id"].as_str().unwrap().to_string();
    let url = |q: &str| format!("{}/api/sessions/{sid}/feedback{q}", ts.base);
    // An inject poll already waiting when the wait poll starts.
    let early_inject = ts.authed(ts.client.get(url("?tier=inject&wait=600")));
    let early = tokio::spawn(async move {
        let body: Value = early_inject.send().await.unwrap().json().await.unwrap();
        body
    });
    ts.wait_parked_feedback_polls(&sid, "inject", 1).await;
    let wait = ts.authed(ts.client.get(url("?tier=wait&wait=600")));
    let waiter = tokio::spawn(async move {
        let body: Value = wait.send().await.unwrap().json().await.unwrap();
        body
    });
    ts.wait_feedback_waiters(&sid, 1).await;
    // An inject poll that starts while the wait poll is in progress.
    let late = within(
        "the late inject poll",
        poll(&ts, &sid, "?tier=inject&wait=600"),
    )
    .await;
    assert_eq!(
        (
            late["feedback"].as_array().unwrap().len(),
            &late["text"],
            &late["waited_s"]
        ),
        (0, &Value::Null, &Value::from(0))
    );
    // The wait poll's start woke the early inject poll, which yielded.
    let early_body = within("the early inject poll", early).await.unwrap();
    assert_eq!(
        (
            early_body["feedback"].as_array().unwrap().len(),
            &early_body["waited_s"]
        ),
        (0, &Value::from(0))
    );
    let t = ts.thread(&aid, 1, "@agent first").await;
    let got = within("the wait poll's answer", waiter).await.unwrap();
    assert_eq!(got["feedback"][0]["thread_id"], t["id"]);
    // With no wait poll in progress, inject takes the next comment.
    let inject = ts.authed(ts.client.get(url("?tier=inject&wait=600")));
    let injector = tokio::spawn(async move {
        let body: Value = inject.send().await.unwrap().json().await.unwrap();
        body
    });
    ts.wait_parked_feedback_polls(&sid, "inject", 1).await;
    let t2 = ts.thread(&aid, 1, "@agent second").await;
    let got = within("the inject poll's answer", injector).await.unwrap();
    assert_eq!(got["feedback"][0]["thread_id"], t2["id"]);
    assert_eq!(got["feedback"].as_array().unwrap().len(), 1);
}

/// A Pi inject poll parked with nothing to take, when the agent then starts
/// `wait_for_feedback`: the wait's start wakes the inject poll, which answers
/// empty at once (well before its 600 s deadline), so the plugin sees the
/// wait instead of holding a poll the wait has made pointless.
#[tokio::test]
async fn starting_a_wait_wakes_a_parked_inject_poll() {
    let ts = TestServer::spawn().await;
    let s = ts.register_session("pi", "p1").await;
    let sid = s["id"].as_str().unwrap().to_string();
    let a = ts.publish_as(&sid, "T", "<h2>x</h2>").await;
    let aid = a["artifact"]["id"].as_str().unwrap().to_string();
    let url = |q: &str| format!("{}/api/sessions/{sid}/feedback{q}", ts.base);
    let inject = ts.authed(ts.client.get(url("?tier=inject&wait=600")));
    let inject = tokio::spawn(async move {
        let body: Value = inject.send().await.unwrap().json().await.unwrap();
        body
    });
    ts.wait_parked_feedback_polls(&sid, "inject", 1).await;
    let wait = ts.authed(ts.client.get(url("?tier=wait&wait=600")));
    let waiter = tokio::spawn(async move {
        let body: Value = wait.send().await.unwrap().json().await.unwrap();
        body
    });
    ts.wait_feedback_waiters(&sid, 1).await;
    let yielded = within("the wait's start wakes the parked inject poll", inject)
        .await
        .unwrap();
    assert_eq!(
        (
            yielded["feedback"].as_array().unwrap().len(),
            &yielded["text"],
            &yielded["waited_s"]
        ),
        (0, &Value::Null, &Value::from(0))
    );
    assert_eq!(
        ts.feedback_waiters(&sid).await,
        1,
        "the wait poll still waits"
    );
    let t = ts.thread(&aid, 1, "@agent hello").await;
    let got = within("the wait poll's answer", waiter).await.unwrap();
    assert_eq!(got["feedback"][0]["thread_id"], t["id"]);
}

#[tokio::test]
async fn refused_page_send_wakes_and_delivers_once_in_feedback() {
    use serde_json::json;
    let ts = TestServer::spawn().await;
    let s = ts.register_session("claude", "refused-1").await;
    let sid = s["id"].as_str().unwrap().to_string();
    let aid = ts.publish_as(&sid, "Interactive Page", "<h2>Hi</h2>").await["artifact"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    // Disarm watch so no armed session is listening, while still watching/owning.
    let disarm = ts
        .authed(
            ts.client
                .put(format!("{}/api/sessions/{sid}/watches/{aid}", ts.base)),
        )
        .json(&json!({"replies_armed": false}))
        .send()
        .await
        .unwrap();
    assert!(disarm.status().is_success());

    // Agent caller is refused 403 not_for_agents.
    let agent_post = ts
        .authed(
            ts.client
                .post(format!("{}/api/artifacts/{aid}/page-send-refused", ts.base))
                .header("x-clax-channel", "agent")
                .header("origin", &ts.base)
                .json(&json!({"reason": "no_session"})),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(agent_post.status(), 403);

    // Cross-origin request is refused (403 forbidden_origin for a local viewer; 401/403 for owner cookie).
    let cross_viewer = ts
        .client
        .post(format!("{}/api/artifacts/{aid}/page-send-refused", ts.base))
        .header("cookie", format!("clax_viewer={}", ts.local_browser()))
        .header("origin", "https://evil.example")
        .json(&json!({"reason": "no_session"}))
        .send()
        .await
        .unwrap();
    assert_eq!(cross_viewer.status(), 403);
    let cross_owner = ts
        .client
        .post(format!("{}/api/artifacts/{aid}/page-send-refused", ts.base))
        .header("cookie", ts.owner_cookie())
        .header("origin", "https://evil.example")
        .json(&json!({"reason": "no_session"}))
        .send()
        .await
        .unwrap();
    assert!(
        matches!(cross_owner.status().as_u16(), 401 | 403),
        "{}",
        cross_owner.status()
    );

    // Unknown reason is refused 400.
    let bad = ts
        .client
        .post(format!("{}/api/artifacts/{aid}/page-send-refused", ts.base))
        .header("cookie", ts.owner_cookie())
        .header("origin", &ts.base)
        .json(&json!({"reason": "arbitrary_untrusted_text"}))
        .send()
        .await
        .unwrap();
    assert_eq!(bad.status(), 400);

    // Park a wait poll; a same-origin viewer refusal wakes it and delivers once.
    let wait = ts.authed(ts.client.get(format!(
        "{}/api/sessions/{sid}/feedback?tier=wait&wait=600",
        ts.base
    )));
    let waiter =
        tokio::spawn(async move { wait.send().await.unwrap().json::<Value>().await.unwrap() });
    ts.wait_feedback_waiters(&sid, 1).await;

    let report = ts
        .client
        .post(format!("{}/api/artifacts/{aid}/page-send-refused", ts.base))
        .header("cookie", ts.owner_cookie())
        .header("origin", &ts.base)
        .json(&json!({"reason": "no_session"}))
        .send()
        .await
        .unwrap();
    assert_eq!(report.status(), 204);

    let got = within("refused page send wakes wait poll", waiter)
        .await
        .unwrap();
    assert_eq!(got["feedback"].as_array().unwrap().len(), 1, "{got}");
    assert_eq!(got["feedback"][0]["kind"], "page_send_refused");
    assert_eq!(got["feedback"][0]["artifact_id"], aid);
    assert_eq!(got["feedback"][0]["reason"], "no_session");
    assert_eq!(got["feedback"][0]["count"], 1);
    assert!(
        got["text"].as_str().is_some_and(
            |t| t.contains("comments.sendToClaude()") && t.contains("Interactive Page")
        ),
        "{got}"
    );

    // Consumed once: subsequent piggyback poll sees empty feedback.
    let empty: Value = ts
        .get_authed(&format!("/api/sessions/{sid}/feedback?tier=piggyback"))
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(empty["feedback"], json!([]));

    // Repeated refusals coalesce into a single count=2 item on next piggyback poll.
    for _ in 0..2 {
        let r = ts
            .client
            .post(format!("{}/api/artifacts/{aid}/page-send-refused", ts.base))
            .header("cookie", ts.owner_cookie())
            .header("origin", &ts.base)
            .json(&json!({"reason": "comments_off"}))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 204);
    }
    let coalesced: Value = ts
        .get_authed(&format!("/api/sessions/{sid}/feedback?tier=piggyback"))
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(coalesced["feedback"].as_array().unwrap().len(), 1);
    assert_eq!(coalesced["feedback"][0]["reason"], "comments_off");
    assert_eq!(coalesced["feedback"][0]["count"], 2);
}
