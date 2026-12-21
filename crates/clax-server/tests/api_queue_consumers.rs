//! A queue's consumers: an admin makes them, a person sends reports to
//! them, and each works the reports it is offered through its token or a
//! member's own credentials.

use clax_core::audit::AuditCtx;
use clax_core::queue::{ReportersSee, Role};
use clax_core::working::ManualClock;
use clax_store::queues::{ExternalScope, NewQueue, NewReport, ReporterToken};
use clax_testkit::{FAKE_PNG, TestServer, element_anchor, within};
use serde_json::{Value, json};
use std::sync::Arc;

struct Q {
    ts: TestServer,
    clock: Arc<ManualClock>,
    qid: String,
    tid: String,
}

async fn setup() -> Q {
    let clock = Arc::new(ManualClock::at("2026-10-27T12:00:00Z"));
    let ts = TestServer::spawn_on_with_clock("0.0.0.0".parse().unwrap(), clock.clone()).await;
    let qid = ts
        .store
        .create_queue(
            &AuditCtx::DAEMON,
            None,
            NewQueue {
                name: "App reports".into(),
                origins: vec!["https://app.example.com".into()],
                reporters_see: ReportersSee::Own,
            },
        )
        .unwrap()
        .id;
    let token = ReporterToken {
        queue_id: qid.clone(),
        service_grant_id: "g1".into(),
        reporter_id: "emp-1".into(),
        origin: "https://app.example.com".into(),
        public_key: String::new(),
        expires_at: "2099-01-01T00:00:00.000Z".into(),
        profile: None,
    };
    let (r, _) = ts
        .store
        .file_report_touched_async(
            &AuditCtx::DAEMON,
            &qid,
            Some(&token),
            ExternalScope::Instance,
            NewReport {
                external_id: Some("invoice:4821".into()),
                url: "https://app.example.com/invoices/4821".into(),
                title: "Invoice 4821".into(),
                anchor: serde_json::from_value(element_anchor()).unwrap(),
                body: "The total is wrong".into(),
                author_name: "emp-1".into(),
                metadata: json!({"build": "1"}),
                revision: None,
                clip: Some(FAKE_PNG.to_vec()),
                context: None,
                server: None,
                diagnostics: None,
            },
        )
        .await
        .unwrap();
    Q {
        ts,
        clock,
        qid,
        tid: r.id,
    }
}

fn code(v: &Value) -> &str {
    v["error"]["code"].as_str().unwrap_or("")
}

async fn answer(r: reqwest::Response) -> (u16, Value) {
    let s = r.status().as_u16();
    (s, r.json().await.unwrap_or(Value::Null))
}

impl Q {
    /// The owner by hand (the daemon token).
    async fn owner(&self, method: &str, path: &str, body: Value) -> (u16, Value) {
        let r = self
            .ts
            .authed(
                self.ts
                    .client
                    .request(method.parse().unwrap(), format!("{}{path}", self.ts.base)),
            )
            .json(&body)
            .send()
            .await
            .unwrap();
        answer(r).await
    }

    /// A consumer through its `token`, with `headers`.
    async fn with_token(
        &self,
        token: &str,
        method: &str,
        path: &str,
        body: Value,
        headers: &[(&str, &str)],
    ) -> (u16, Value) {
        let mut b = self
            .ts
            .client
            .request(method.parse().unwrap(), format!("{}{path}", self.ts.base))
            .bearer_auth(token)
            .json(&body);
        for (k, v) in headers {
            b = b.header(*k, *v);
        }
        answer(b.send().await.unwrap()).await
    }

    /// Makes consumer `name` in `mode` as the owner: its ID and token.
    async fn consumer(&self, name: &str, mode: &str) -> (String, String) {
        let (s, v) = self
            .owner(
                "POST",
                &format!("/api/queues/{}/consumers", self.qid),
                json!({"name": name, "mode": mode}),
            )
            .await;
        assert_eq!(s, 201, "{v}");
        (
            v["consumer"]["id"].as_str().unwrap().to_string(),
            v["token"].as_str().unwrap().to_string(),
        )
    }

    fn at(&self, kid: &str, tail: &str) -> String {
        format!("/api/queues/{}/consumers/{kid}{tail}", self.qid)
    }

    fn report(&self, kid: &str, tail: &str) -> String {
        self.at(kid, &format!("/reports/{}{tail}", self.tid))
    }

    /// The actor of the first audit event of `kind`.
    fn actor_of(&self, kind: &str) -> Value {
        let db = rusqlite::Connection::open(self.ts.home.db_path()).unwrap();
        db.busy_timeout(std::time::Duration::from_secs(10)).unwrap();
        let actor: String = db
            .query_row(
                "SELECT actor FROM audit_events WHERE kind = ?1 ORDER BY seq LIMIT 1",
                [kind],
                |r| r.get(0),
            )
            .unwrap();
        serde_json::from_str(&actor).unwrap()
    }
}

#[tokio::test]
async fn an_admin_makes_consumers_and_a_member_lists_them() {
    let q = setup().await;
    let (kid, token) = q.consumer("ci", "auto").await;
    assert!(
        token.starts_with(&format!("cxk_{}.{kid}.", q.qid)),
        "{token}"
    );
    let (s, v) = q
        .owner(
            "POST",
            &format!("/api/queues/{}/consumers", q.qid),
            json!({"name": "ci"}),
        )
        .await;
    assert_eq!((s, code(&v)), (409, "name_taken"), "{v}");
    let (s, v) = q
        .owner(
            "PATCH",
            &format!("/api/queues/{}/consumers/{kid}", q.qid),
            json!({"mode": "manual"}),
        )
        .await;
    assert_eq!((s, &v["consumer"]["mode"]), (200, &json!("manual")), "{v}");

    // A triage member reads them, but does not make one.
    let ana = q.ts.person("Ana").await;
    q.ts.store
        .set_member(
            &AuditCtx::DAEMON,
            &q.qid,
            &ana.public_id,
            Some(Role::Triage),
        )
        .unwrap();
    let browser = |m: &str, path: String, body: Value| {
        q.ts.client
            .request(m.parse().unwrap(), format!("{}{path}", q.ts.base))
            .header("cookie", format!("clax_viewer={}", ana.cookie))
            .json(&body)
            .send()
    };
    let (s, v) = answer(
        browser(
            "GET",
            format!("/api/queues/{}/consumers", q.qid),
            json!(null),
        )
        .await
        .unwrap(),
    )
    .await;
    assert_eq!(
        (s, v["consumers"][0]["name"].as_str()),
        (200, Some("ci")),
        "{v}"
    );
    assert!(!v.to_string().contains(&token));
    let (s, v) = answer(
        browser(
            "POST",
            format!("/api/queues/{}/consumers", q.qid),
            json!({"name": "mine"}),
        )
        .await
        .unwrap(),
    )
    .await;
    assert_eq!((s, code(&v)), (403, "not_queue_admin"), "{v}");

    let (s, _) = q
        .owner(
            "DELETE",
            &format!("/api/queues/{}/consumers/{kid}", q.qid),
            json!(null),
        )
        .await;
    assert_eq!(s, 204);
    let (s, v) = q
        .with_token(&token, "GET", &q.at(&kid, "/next"), json!(null), &[])
        .await;
    assert_eq!((s, code(&v)), (401, "invalid_token"), "{v}");
}

#[tokio::test]
async fn a_consumer_works_a_report_through_its_token_alone() {
    let q = setup().await;
    let (kid, token) = q.consumer("ci", "auto").await;
    let call = |m: &'static str, path: String, body: Value| {
        let (q, token) = (&q, token.clone());
        async move { q.with_token(&token, m, &path, body, &[]).await }
    };
    let (s, v) = call("GET", q.at(&kid, "/next?wait=0"), json!(null)).await;
    assert_eq!((s, v["report"]["id"].as_str()), (200, Some(q.tid.as_str())));
    let (s, v) = call("POST", q.report(&kid, "/claim"), json!({})).await;
    assert_eq!(
        (s, &v["report"]["claim"]["holder_name"]),
        (200, &json!("ci")),
        "{v}"
    );
    let (s, _) = call("GET", q.report(&kid, "/clip"), json!(null)).await;
    assert_eq!(s, 200);
    let (s, v) = call("GET", q.report(&kid, "/diagnostics"), json!(null)).await;
    assert_eq!((s, &v["lines"]), (200, &json!([])), "{v}");
    let (s, v) = call(
        "POST",
        q.report(&kid, "/comments"),
        json!({"body": "Looking"}),
    )
    .await;
    assert_eq!(
        (s, &v["comment"]["author_name"]),
        (201, &json!("ci")),
        "{v}"
    );
    let (s, v) = call("POST", q.report(&kid, "/renew"), json!({})).await;
    assert_eq!(s, 200, "{v}");
    let (s, v) = call(
        "POST",
        q.report(&kid, "/fix"),
        json!({"summary": "Rounds the total", "url": "https://github.com/o/r/pull/1"}),
    )
    .await;
    assert_eq!(
        (s, &v["report"]["state"]),
        (200, &json!("fix_proposed")),
        "{v}"
    );
    assert_eq!(v["report"]["fixes"][0]["proposer_kind"], "consumer");
    assert_eq!(v["report"]["fixes"][0]["proposer_name"], "ci");
    let (_, v) = call("GET", q.at(&kid, "/next"), json!(null)).await;
    assert_eq!(v["report"], Value::Null, "nothing else is offered");

    assert_eq!(
        q.actor_of("queue.claim"),
        json!({"type": "consumer", "queue_id": q.qid, "consumer_id": kid})
    );
}

#[tokio::test]
async fn a_consumers_token_reaches_its_own_calls_alone() {
    let q = setup().await;
    let (kid, token) = q.consumer("ci", "manual").await;
    let (other, _) = q.consumer("other", "auto").await;
    let tok = |m: &'static str, path: String, headers: &'static [(&'static str, &'static str)]| {
        let (q, token) = (&q, token.clone());
        async move { q.with_token(&token, m, &path, json!({}), headers).await }
    };
    // A report not sent to it is not its to read or claim.
    let (s, v) = tok("GET", q.report(&kid, ""), &[]).await;
    assert_eq!((s, code(&v)), (404, "not_found"), "{v}");
    let (s, v) = tok("POST", q.report(&kid, "/claim"), &[]).await;
    assert_eq!((s, code(&v)), (404, "not_found"), "{v}");
    // Another consumer's calls, the triage routes, a send, a verify and the
    // queue's administration refuse it.
    for (m, path) in [
        ("GET", q.at(&other, "/next")),
        ("GET", format!("/api/queues/{}/reports", q.qid)),
        ("GET", format!("/api/queues/{}/reports/{}", q.qid, q.tid)),
        (
            "POST",
            format!("/api/queues/{}/reports/{}/send", q.qid, q.tid),
        ),
        (
            "POST",
            format!("/api/queues/{}/reports/{}/verify", q.qid, q.tid),
        ),
        ("POST", q.report(&kid, "/verify")),
        ("POST", q.report(&kid, "/reopen")),
        ("GET", format!("/api/queues/{}/consumers", q.qid)),
        ("DELETE", format!("/api/queues/{}/consumers/{kid}", q.qid)),
        ("GET", "/api/artifacts".to_string()),
    ] {
        let (s, v) = tok(m, path.clone(), &[]).await;
        assert_eq!((s, code(&v)), (401, "invalid_token"), "{m} {path}: {v}");
    }
    let (s, v) = tok(
        "GET",
        q.at(&kid, "/next"),
        &[("origin", "https://evil.example")],
    )
    .await;
    assert_eq!((s, code(&v)), (403, "forbidden_origin"), "{v}");
}

#[tokio::test]
async fn a_person_sends_a_report_and_agents_may_not() {
    let q = setup().await;
    let (kid, token) = q.consumer("ci", "manual").await;
    let send = format!("/api/queues/{}/reports/{}/send", q.qid, q.tid);
    // The owner's agent is refused: a send is a person's.
    let r =
        q.ts.authed(q.ts.client.post(format!("{}{send}", q.ts.base)))
            .header("x-clax-channel", "agent")
            .json(&json!({"consumer": kid}))
            .send()
            .await
            .unwrap();
    let (s, v) = answer(r).await;
    assert_eq!((s, code(&v)), (403, "not_for_agents"), "{v}");
    let (s, v) = q.owner("POST", &send, json!({"consumer": "nope"})).await;
    assert_eq!((s, code(&v)), (404, "not_found"), "{v}");

    // An agent's session holds it; the owner's send ends that lease.
    let sid = q.ts.register_session("claude", "h1").await["id"]
        .as_str()
        .unwrap()
        .to_string();
    let r =
        q.ts.authed(q.ts.client.post(format!(
            "{}/api/queues/{}/reports/{}/claim",
            q.ts.base, q.qid, q.tid
        )))
        .header("x-clax-session", &sid)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let (s, v) = q.owner("POST", &send, json!({"consumer": kid})).await;
    assert_eq!((s, &v["report"]["state"]), (200, &json!("open")), "{v}");
    assert_eq!(v["report"]["consumer"], json!({"id": kid, "name": "ci"}));
    let (s, v) = q
        .with_token(&token, "GET", &q.at(&kid, "/next"), json!(null), &[])
        .await;
    assert_eq!((s, v["report"]["id"].as_str()), (200, Some(q.tid.as_str())));

    let (s, v) = q.owner("POST", &send, json!({"consumer": null})).await;
    assert_eq!(s, 200, "{v}");
    assert!(v["report"].get("consumer").is_none(), "{v}");
}

#[tokio::test]
async fn a_member_runs_a_consumer_under_their_own_credentials() {
    let q = setup().await;
    let (kid, _) = q.consumer("ci", "auto").await;
    let sam = q.ts.connect_person("Sam", "clax:collaborator").await;
    let public_id =
        q.ts.store
            .viewer_of_grant(&sam.grant_id())
            .unwrap()
            .public_id;
    let call = |m: &'static str, path: String, body: Option<Value>| {
        let sam = &sam;
        async move { answer(sam.agent(m, &path, None, body).await).await }
    };
    let (s, v) = call("GET", q.at(&kid, "/next"), None).await;
    assert_eq!((s, code(&v)), (404, "not_a_member"), "{v}");

    q.ts.store
        .set_member(&AuditCtx::DAEMON, &q.qid, &public_id, Some(Role::Triage))
        .unwrap();
    let (s, v) = call("GET", format!("/api/queues/{}/consumers", q.qid), None).await;
    assert_eq!(
        (s, v["consumers"][0]["id"].as_str()),
        (200, Some(kid.as_str())),
        "{v}"
    );
    let (s, v) = call("GET", q.at(&kid, "/next"), None).await;
    assert_eq!(
        (s, v["report"]["id"].as_str()),
        (200, Some(q.tid.as_str())),
        "{v}"
    );
    let (s, v) = call("POST", q.report(&kid, "/claim"), Some(json!({}))).await;
    assert_eq!((s, &v["report"]["state"]), (200, &json!("claimed")), "{v}");
    q.clock.advance(1);
    let (s, v) = call(
        "POST",
        q.report(&kid, "/release"),
        Some(json!({"note": "Cannot reproduce on main"})),
    )
    .await;
    assert_eq!((s, &v["report"]["state"]), (200, &json!("open")), "{v}");
    let (_, v) = call("GET", q.at(&kid, "/next"), None).await;
    assert_eq!(v["report"], Value::Null, "released: not offered again");

    assert_eq!(
        q.actor_of("queue.release"),
        json!({"type": "consumer", "queue_id": q.qid, "consumer_id": kid, "person": public_id})
    );
    // The owner's own credentials run it too.
    let (s, v) = q.owner("GET", &q.report(&kid, ""), json!(null)).await;
    assert_eq!((s, &v["report"]["state"]), (200, &json!("open")), "{v}");
}

#[tokio::test]
async fn next_waits_until_a_report_is_offered() {
    let q = setup().await;
    let (kid, token) = q.consumer("ci", "manual").await;
    let next = q.at(&kid, "/next?wait=50");
    let waiting = q.with_token(&token, "GET", &next, json!(null), &[]);
    let send = async {
        let (s, v) = q
            .owner(
                "POST",
                &format!("/api/queues/{}/reports/{}/send", q.qid, q.tid),
                json!({"consumer": kid}),
            )
            .await;
        assert_eq!(s, 200, "{v}");
    };
    let ((s, v), ()) = within("the offered report", async { tokio::join!(waiting, send) }).await;
    assert_eq!(
        (s, v["report"]["id"].as_str()),
        (200, Some(q.tid.as_str())),
        "{v}"
    );
}

#[tokio::test]
async fn a_consumer_deleted_while_it_waits_is_refused_not_offered() {
    let q = setup().await;
    let (kid, token) = q.consumer("ci", "auto").await;
    let sid = q.ts.register_session("claude", "h1").await["id"]
        .as_str()
        .unwrap()
        .to_string();
    let agent = |tail: &'static str| {
        q.ts.authed(q.ts.client.post(format!(
            "{}/api/queues/{}/reports/{}/{tail}",
            q.ts.base, q.qid, q.tid
        )))
        .header("x-clax-session", &sid)
        .send()
    };
    assert_eq!(agent("claim").await.unwrap().status(), 200);
    let next = q.at(&kid, "/next?wait=50");
    let before = q.ts.state.events.subscribers();
    let waiting = q.with_token(&token, "GET", &next, json!(null), &[]);
    let delete_then_release = async {
        // The long poll is waiting before the consumer goes.
        clax_testkit::until("the poll waits", || async {
            (q.ts.state.events.subscribers() > before).then_some(())
        })
        .await;
        let (s, _) = q
            .owner(
                "DELETE",
                &format!("/api/queues/{}/consumers/{kid}", q.qid),
                json!(null),
            )
            .await;
        assert_eq!(s, 204);
        assert_eq!(agent("release").await.unwrap().status(), 200);
    };
    let ((s, v), ()) = within("the refused poll", async {
        tokio::join!(waiting, delete_then_release)
    })
    .await;
    assert_eq!((s, code(&v)), (401, "invalid_token"), "{v}");
}

/// A consumer's `next?wait=<wait>` on a queue with nothing to offer it,
/// joined with `gone`, which runs once the poll is waiting.
async fn poll_while<F: std::future::Future<Output = ()>>(
    q: &Q,
    kid: &str,
    token: &str,
    wait: u64,
    gone: F,
) -> (u16, Value) {
    let sid = q.ts.register_session("claude", "h1").await["id"]
        .as_str()
        .unwrap()
        .to_string();
    let claim =
        q.ts.authed(q.ts.client.post(format!(
            "{}/api/queues/{}/reports/{}/claim",
            q.ts.base, q.qid, q.tid
        )))
        .header("x-clax-session", &sid)
        .send()
        .await
        .unwrap();
    assert_eq!(claim.status(), 200);
    let next = q.at(kid, &format!("/next?wait={wait}"));
    let before = q.ts.state.events.subscribers();
    let waiting = q.with_token(token, "GET", &next, json!(null), &[]);
    let then = async {
        clax_testkit::until("the poll waits", || async {
            (q.ts.state.events.subscribers() > before).then_some(())
        })
        .await;
        gone.await;
    };
    let (answer, ()) = within("the poll's answer", async { tokio::join!(waiting, then) }).await;
    answer
}

#[tokio::test]
async fn a_consumer_deleted_on_a_quiet_queue_is_refused_while_it_waits() {
    let q = setup().await;
    let (kid, token) = q.consumer("ci", "auto").await;
    let (s, v) = poll_while(&q, &kid, &token, 60, async {
        let (s, _) = q
            .owner(
                "DELETE",
                &format!("/api/queues/{}/consumers/{kid}", q.qid),
                json!(null),
            )
            .await;
        assert_eq!(s, 204);
    })
    .await;
    assert_eq!((s, code(&v)), (401, "invalid_token"), "{v}");
}

#[tokio::test]
async fn a_consumer_gone_unannounced_is_refused_when_its_wait_ends() {
    let q = setup().await;
    let (kid, token) = q.consumer("ci", "auto").await;
    let (s, v) = poll_while(&q, &kid, &token, 1, async {
        q.ts.store
            .delete_consumer(&AuditCtx::DAEMON, &q.qid, &kid)
            .unwrap();
    })
    .await;
    assert_eq!((s, code(&v)), (401, "invalid_token"), "{v}");
}

#[tokio::test]
async fn a_send_names_its_consumer_or_null() {
    let q = setup().await;
    let (kid, _) = q.consumer("ci", "manual").await;
    let send = format!("/api/queues/{}/reports/{}/send", q.qid, q.tid);
    let (s, _) = q.owner("POST", &send, json!({"consumer": kid})).await;
    assert_eq!(s, 200);
    let (s, v) = q.owner("POST", &send, json!({})).await;
    assert_eq!((s, code(&v)), (400, "invalid_args"), "{v}");
    let (_, v) = q.owner("GET", &q.report(&kid, ""), json!(null)).await;
    assert_eq!(
        v["report"]["consumer"]["id"],
        kid.as_str(),
        "unchanged: {v}"
    );
}

#[tokio::test]
async fn a_consumers_write_names_its_lease_by_fence() {
    let q = setup().await;
    let (kid, token) = q.consumer("ci", "auto").await;
    let call = |m: &'static str, path: String, body: Value| {
        let (q, token) = (&q, token.clone());
        async move { q.with_token(&token, m, &path, body, &[]).await }
    };
    let (s, v) = call("POST", q.report(&kid, "/claim"), json!({})).await;
    assert_eq!(s, 200, "{v}");
    let fence = v["fence"].as_u64().unwrap();
    let (s, v) = call("POST", q.report(&kid, "/claim"), json!({})).await;
    assert_eq!((s, code(&v)), (409, "thread_taken"), "{v}");
    let (s, v) = call(
        "POST",
        q.report(&kid, "/comments"),
        json!({"body": "late", "fence": fence + 1}),
    )
    .await;
    assert_eq!((s, code(&v)), (409, "lease_lost"), "{v}");
    let (s, v) = call("POST", q.report(&kid, "/renew"), json!({"fence": fence})).await;
    assert_eq!(s, 200, "{v}");
    let (s, v) = call("POST", q.report(&kid, "/release"), json!({"fence": fence})).await;
    assert_eq!((s, &v["report"]["state"]), (200, &json!("open")), "{v}");
}

#[tokio::test]
async fn a_request_with_a_consumer_token_among_other_credentials_is_refused() {
    let q = setup().await;
    let (kid, token) = q.consumer("ci", "auto").await;
    let r =
        q.ts.client
            .get(format!("{}{}", q.ts.base, q.at(&kid, "/next")))
            .header("authorization", format!("Bearer {}", q.ts.token))
            .header("authorization", format!("Bearer {token}"))
            .send()
            .await
            .unwrap();
    let (s, v) = answer(r).await;
    assert_eq!((s, code(&v)), (401, "invalid_token"), "{v}");
}

#[tokio::test]
async fn a_members_browser_writes_as_a_consumer_from_the_shells_origin_alone() {
    let q = setup().await;
    let (kid, _) = q.consumer("ci", "auto").await;
    let ana = q.ts.person("Ana").await;
    q.ts.store
        .set_member(
            &AuditCtx::DAEMON,
            &q.qid,
            &ana.public_id,
            Some(Role::Triage),
        )
        .unwrap();
    let r =
        q.ts.client
            .post(format!("{}{}", q.ts.base, q.report(&kid, "/claim")))
            .header("cookie", format!("clax_viewer={}", ana.cookie))
            .header("origin", "https://evil.example")
            .send()
            .await
            .unwrap();
    let (s, v) = answer(r).await;
    assert_eq!((s, code(&v)), (403, "forbidden_origin"), "{v}");
    let r =
        q.ts.client
            .post(format!("{}{}", q.ts.base, q.report(&kid, "/claim")))
            .header("cookie", format!("clax_viewer={}", ana.cookie))
            .send()
            .await
            .unwrap();
    assert_eq!(r.status(), 200);
}

/// A claim made for an agent session tells it: the session's wait for
/// feedback wakes with the `claimed` wake, though it watches nothing.
#[tokio::test]
async fn a_claim_for_a_session_tells_it_and_wakes_its_wait() {
    let q = setup().await;
    let (kid, token) = q.consumer("ci", "auto").await;
    let sid = q.ts.register_session("claude", "w1").await["id"]
        .as_str()
        .unwrap()
        .to_string();
    let wait = q.ts.authed(q.ts.client.get(format!(
        "{}/api/sessions/{sid}/feedback?tier=wait&wait=600",
        q.ts.base
    )));
    let waiter = tokio::spawn(async move {
        let body: Value = wait.send().await.unwrap().json().await.unwrap();
        body
    });
    q.ts.wait_feedback_waiters(&sid, 1).await;
    let (s, v) = q
        .with_token(
            &token,
            "POST",
            &q.report(&kid, "/claim"),
            json!({"session": sid}),
            &[],
        )
        .await;
    assert_eq!((s, &v["told"]), (200, &json!(true)), "{v}");
    assert_eq!(v["report"]["claim"]["holder_name"], "ci", "{v}");
    assert!(v["fence"].as_u64().is_some(), "{v}");
    let got = within("the claim's wake of the session's wait", waiter)
        .await
        .unwrap();
    let items = got["feedback"].as_array().unwrap();
    assert_eq!(items.len(), 1, "{got}");
    assert_eq!(items[0]["queue_event"], "claimed", "{got}");
    assert_eq!(items[0]["claimed_by"], "ci", "{got}");
    assert_eq!(items[0]["thread_id"], q.tid.as_str(), "{got}");
    assert!(
        got["text"]
            .as_str()
            .unwrap()
            .contains(&format!("call queue_consume with queue \"{}\"", q.qid)),
        "{got}"
    );
}

/// A claim for a session that may not be told, or for none, tells no one
/// and is made as any other.
#[tokio::test]
async fn a_claim_tells_no_unknown_or_ended_session_and_none_without_one() {
    let q = setup().await;
    let (kid, token) = q.consumer("ci", "auto").await;
    let ended = q.ts.register_session("claude", "gone").await["id"]
        .as_str()
        .unwrap()
        .to_string();
    q.ts.end_session(&ended).await;
    for body in [
        json!({"session": "01J0000000000000000000000Z"}),
        json!({"session": ended}),
        json!({}),
    ] {
        let (s, v) = q
            .with_token(&token, "POST", &q.report(&kid, "/claim"), body.clone(), &[])
            .await;
        assert_eq!((s, &v["told"]), (200, &json!(false)), "{body}: {v}");
        assert_eq!(v["report"]["state"], "claimed", "{body}: {v}");
        let fence = v["fence"].clone();
        let (s, v) = q
            .with_token(
                &token,
                "POST",
                &q.report(&kid, "/release"),
                json!({"retry": true, "fence": fence}),
                &[],
            )
            .await;
        assert_eq!(s, 200, "{v}");
    }
    let rows = q.ts.store.feedback_rows(&q.tid).unwrap();
    assert!(rows.is_empty(), "{rows:?}");
    let (s, v) = q
        .with_token(
            &token,
            "POST",
            &q.report(&kid, "/claim"),
            json!({"session": 7}),
            &[],
        )
        .await;
    assert_eq!((s, code(&v)), (400, "invalid_args"), "{v}");
}
