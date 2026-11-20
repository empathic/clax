use clax_testkit::{TestServer, within};

/// How long the tests here hold a request they mean to time out: the test
/// routes' longest sleep, far past every timeout they set, so only the
/// route group's timeout ends the request, however slow the machine.
const HOLD_MS: u64 = 60_000;

#[tokio::test]
async fn slow_api_requests_time_out_with_json_408() {
    let ts = TestServer::spawn_with(|state| {
        state.request_timeout = std::time::Duration::from_millis(200);
    })
    .await;
    let res = ts.get_authed(&format!("/api/_test/sleep/{HOLD_MS}")).await;
    assert_eq!(res.status(), 408);
    let body: serde_json::Value = res.json().await.unwrap();
    assert_eq!(body["error"]["code"], "timeout");
}

/// The stream opens before a timed request that the timeout cuts: it has
/// outlived the timeout when the publish comes.
#[tokio::test]
async fn events_stream_is_exempt_from_the_timeout() {
    let ts = TestServer::spawn_with(|state| {
        state.request_timeout = std::time::Duration::from_millis(200);
    })
    .await;
    let res = ts.get("/api/events").await;
    assert_eq!(res.status(), 200);
    let mut stream = res.bytes_stream();
    assert!(saw_event(&mut stream, "event: ready").await);
    let cut = ts.get_authed(&format!("/api/_test/sleep/{HOLD_MS}")).await;
    assert_eq!(cut.status(), 408, "a timed request outliving the timeout");
    ts.publish("late", &[("index.html", "<p>")]).await;
    assert!(
        saw_event(&mut stream, "event: version").await,
        "version event must arrive on the still-open stream"
    );
}

/// Reads the stream until `needle` appears (true), or the stream ends
/// (false).
async fn saw_event(
    stream: &mut (impl futures::Stream<Item = reqwest::Result<bytes::Bytes>> + Unpin),
    needle: &str,
) -> bool {
    use futures::StreamExt;
    let mut seen = String::new();
    let read = async {
        while let Some(Ok(chunk)) = stream.next().await {
            seen.push_str(&String::from_utf8_lossy(&chunk));
            if seen.contains(needle) {
                return true;
            }
        }
        false
    };
    within(&format!("{needle} on the stream"), read).await
}

#[tokio::test]
async fn write_side_effects_survive_a_handler_timeout() {
    let ts = TestServer::spawn_with(|state| {
        state.request_timeout = std::time::Duration::from_millis(100);
    })
    .await;
    let events = ts.get("/api/events").await;
    let mut stream = events.bytes_stream();
    assert!(saw_event(&mut stream, "event: ready").await);
    // The store call publishes only once the timeout has dropped its
    // handler, so the 408 comes first on any machine.
    let res = ts
        .authed(ts.client.post(format!(
            "{}/api/_test/slow_publish/{HOLD_MS}?after_drop=true",
            ts.base
        )))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 408);
    assert!(
        saw_event(&mut stream, "event: version").await,
        "version event still published after the 408"
    );
    // Read from the store: `GET /api/artifacts` runs under the same 100 ms
    // timeout.
    assert_eq!(ts.store.list_artifacts().unwrap().len(), 1);
}

#[tokio::test]
async fn concurrent_publishes_all_succeed() {
    let ts = TestServer::spawn().await;
    let futs: Vec<_> = (0..16)
        .map(|i| {
            let ts = &ts;
            async move { ts.publish(&format!("A{i}"), &[("index.html", "<p>")]).await }
        })
        .collect();
    let all = futures::future::join_all(futs).await;
    assert_eq!(all.len(), 16);
    let list: serde_json::Value = ts.get("/api/artifacts").await.json().await.unwrap();
    assert_eq!(list["artifacts"].as_array().unwrap().len(), 16);
}

/// Test builds delay a request by this many milliseconds, inside its route
/// group's timeout.
const DELAY: &str = "x-clax-test-delay-ms";

/// Asserts `res` is the 408 of a route group whose timeout is `limit`, as
/// its message names it.
async fn timed_out_after(res: reqwest::Response, limit: &str, what: &str) {
    assert_eq!(res.status(), 408, "{what}");
    let body: serde_json::Value = res.json().await.unwrap();
    assert_eq!(
        body["error"]["message"],
        format!("request exceeded {limit}"),
        "{what}"
    );
}

/// Each route group's 408 names its own limit, so holding every request
/// past both limits shows which group a route is in, however slow the
/// machine.
#[tokio::test]
async fn publish_routes_run_under_the_publish_timeout() {
    let ts = TestServer::spawn_with(|state| {
        state.request_timeout = std::time::Duration::from_millis(100);
        state.publish_timeout = std::time::Duration::from_millis(200);
    })
    .await;
    let hold = HOLD_MS.to_string();
    // Made in the store: a publish over HTTP would run under the timeout.
    let (artifact, _) = ts
        .store
        .create_artifact(
            &clax_core::audit::AuditCtx::DAEMON,
            clax_core::publish::validate(
                serde_json::from_value(serde_json::json!({"contract": "clax@1.0",
                    "title": "slow",
                    "files": {"index.html": {"content": "<p>1", "encoding": "utf8"}}
                }))
                .unwrap(),
            )
            .unwrap()
            .by(clax_core::attribution::Attribution::Owner),
            None,
        )
        .unwrap();
    let id = artifact.id.as_str();

    let res = ts
        .client
        .get(format!("{}/api/artifacts", ts.base))
        .header("cookie", format!("clax_viewer={}", ts.local_browser()))
        .header(DELAY, &hold)
        .send()
        .await
        .unwrap();
    timed_out_after(res, "100ms", "the listing, in the fast group").await;

    let res = ts
        .authed(ts.client.post(format!("{}/api/artifacts", ts.base)))
        .header(DELAY, &hold)
        .json(&serde_json::json!({"contract": "clax@1.0",
            "title": "slow",
            "files": {"index.html": {"content": "<p>1"}}
        }))
        .send()
        .await
        .unwrap();
    timed_out_after(res, "200ms", "a create").await;

    let res = ts
        .authed(
            ts.client
                .post(format!("{}/api/artifacts/{id}/versions", ts.base)),
        )
        .header(DELAY, &hold)
        .json(&serde_json::json!({
            "if_version": 1,
            "files": {"index.html": {"content": "<p>2"}}
        }))
        .send()
        .await
        .unwrap();
    timed_out_after(res, "200ms", "a publish").await;

    let part = reqwest::multipart::Part::bytes(vec![1u8, 2, 3])
        .file_name("a.png")
        .mime_str("image/png")
        .unwrap();
    let res = ts
        .authed(
            ts.client
                .post(format!("{}/api/artifacts/{id}/assets", ts.base)),
        )
        .header(DELAY, &hold)
        .multipart(reqwest::multipart::Form::new().part("file", part))
        .send()
        .await
        .unwrap();
    timed_out_after(res, "200ms", "an asset upload").await;
}

#[tokio::test]
async fn mcp_is_outside_the_request_timeout() {
    // Shorter than the delay under both groups' timeouts, so /mcp under either fails.
    let ts = TestServer::spawn_with(|state| {
        state.request_timeout = std::time::Duration::from_millis(100);
        state.publish_timeout = std::time::Duration::from_millis(200);
    })
    .await;
    let res = ts
        .authed(ts.client.post(format!("{}/mcp", ts.base)))
        .header("accept", "application/json, text/event-stream")
        .header(DELAY, "300")
        .json(&serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": {"name": "api-timeout-test", "version": "0"}
            }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    let text = res.text().await.unwrap();
    assert!(text.contains("\"serverInfo\""), "{text}");
}

/// The test routes that hold a request or a store worker take the owner's
/// token and a bounded sleep; the audit context is served by the testkit's
/// daemon alone, never by one `serve` starts.
#[tokio::test]
async fn the_test_routes_refuse_callers_without_the_token() {
    let ts = TestServer::spawn().await;
    let sleep = ts.get("/api/_test/sleep/1").await;
    assert_eq!(sleep.status(), 401, "sleep without the token");
    let publish = ts
        .client
        .post(format!("{}/api/_test/slow_publish/1", ts.base))
        .send()
        .await
        .unwrap();
    assert_eq!(publish.status(), 401, "slow_publish without the token");
    let list: serde_json::Value = ts.get_authed("/api/artifacts").await.json().await.unwrap();
    assert_eq!(
        list["artifacts"].as_array().unwrap().len(),
        0,
        "nothing made"
    );

    for (method, path) in [
        (reqwest::Method::GET, "/api/_test/sleep/60001"),
        (reqwest::Method::POST, "/api/_test/slow_publish/60001"),
    ] {
        let res = ts
            .authed(ts.client.request(method, format!("{}{path}", ts.base)))
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), 400, "{path}: over the cap");
    }

    let served = TestServer::spawn_with(|s| s.test_daemon = false).await;
    let ctx = served.get_authed("/api/_test/audit/ctx").await;
    assert_eq!(ctx.status(), 404, "audit ctx outside the testkit's daemon");
    assert_eq!(ts.get_authed("/api/_test/audit/ctx").await.status(), 200);
}
