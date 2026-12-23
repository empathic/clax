//! A queue's triage routes (spec 2026-10-27-clax-sdk-design §7.3, §7.4):
//! members and their agents list, claim, renew, release, reply to, resolve
//! and annotate reports; an agent writes only under its own live lease.

use clax_core::audit::AuditCtx;
use clax_core::queue::{LEASE_SECS, ReportersSee, Role};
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
    aid: String,
}

async fn setup() -> Q {
    setup_on(std::net::Ipv4Addr::LOCALHOST.into()).await
}

/// [`setup`] on a daemon bound to `bind` (every interface, to invite people).
async fn setup_on(bind: std::net::IpAddr) -> Q {
    let clock = Arc::new(ManualClock::at("2026-10-27T12:00:00Z"));
    let ts = TestServer::spawn_on_with_clock(bind, clock.clone()).await;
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
        aid: r.artifact.id,
    }
}

impl Q {
    async fn session(&self, hsid: &str) -> String {
        self.ts.register_session("claude", hsid).await["id"]
            .as_str()
            .unwrap()
            .to_string()
    }

    fn report(&self, tail: &str) -> String {
        format!("/api/queues/{}/reports/{}{tail}", self.qid, self.tid)
    }

    /// The owner's agent of session `sid` (none: the channel marker alone).
    async fn agent(
        &self,
        sid: Option<&str>,
        method: &str,
        path: &str,
        body: Value,
    ) -> (u16, Value) {
        let mut b = self.ts.authed(
            self.ts
                .client
                .request(method.parse().unwrap(), format!("{}{path}", self.ts.base)),
        );
        b = match sid {
            Some(s) => b.header("x-clax-session", s),
            None => b.header("x-clax-channel", "agent"),
        };
        let r = b.json(&body).send().await.unwrap();
        let s = r.status().as_u16();
        (s, r.json().await.unwrap_or(Value::Null))
    }

    /// A browser with `cookie`.
    async fn browser(&self, cookie: &str, method: &str, path: &str, body: Value) -> (u16, Value) {
        let r = self
            .ts
            .client
            .request(method.parse().unwrap(), format!("{}{path}", self.ts.base))
            .header("cookie", format!("clax_viewer={cookie}"))
            .json(&body)
            .send()
            .await
            .unwrap();
        let s = r.status().as_u16();
        (s, r.json().await.unwrap_or(Value::Null))
    }
}

fn code(v: &Value) -> &str {
    v["error"]["code"].as_str().unwrap_or("")
}

#[tokio::test]
async fn two_sessions_race_a_claim_and_one_wins() {
    let q = setup().await;
    let (a, b) = (q.session("a").await, q.session("b").await);
    let claim = q.report("/claim");
    let (ra, rb) = tokio::join!(
        q.agent(Some(&a), "POST", &claim, json!({})),
        q.agent(Some(&b), "POST", &claim, json!({})),
    );
    let mut codes = [ra.0, rb.0];
    codes.sort();
    assert_eq!(codes, [200, 409], "{ra:?} {rb:?}");
    let lost = if ra.0 == 409 { &ra.1 } else { &rb.1 };
    assert_eq!(code(lost), "thread_taken", "{lost}");
    let won = if ra.0 == 200 { &ra.1 } else { &rb.1 };
    assert_eq!(won["fence"], 1);
    assert_eq!(won["report"]["state"], "claimed");
    let (s, v) = q.agent(Some(&a), "GET", &q.report(""), json!(null)).await;
    assert_eq!((s, &v["report"]["state"]), (200, &json!("claimed")));
}

#[tokio::test]
async fn an_expired_lease_is_reclaimed_and_the_old_holders_reply_is_lease_lost() {
    let q = setup().await;
    let (a, b) = (q.session("a").await, q.session("b").await);
    let (s, _) = q
        .agent(Some(&a), "POST", &q.report("/claim"), json!({}))
        .await;
    assert_eq!(s, 200);
    let (s, v) = q
        .agent(
            Some(&a),
            "POST",
            &q.report("/comments"),
            json!({"body": "on it"}),
        )
        .await;
    assert_eq!(s, 201, "{v}");
    assert_eq!(v["comment"]["author_kind"], "agent");

    q.clock.advance(LEASE_SECS + 1);
    let (s, v) = q
        .agent(Some(&b), "POST", &q.report("/claim"), json!({}))
        .await;
    assert_eq!((s, v["fence"].as_u64()), (200, Some(2)), "{v}");
    for (path, body) in [
        ("/comments", json!({"body": "late"})),
        ("/resolve", json!({})),
        ("/renew", json!({})),
        ("", json!({"metadata": {"x": 1}, "if_version": 1})),
    ] {
        let method = if path.is_empty() { "PATCH" } else { "POST" };
        let (s, v) = q.agent(Some(&a), method, &q.report(path), body).await;
        assert_eq!((s, code(&v)), (409, "lease_lost"), "{path}: {v}");
    }
    let (_, v) = q.agent(Some(&b), "GET", &q.report(""), json!(null)).await;
    assert_eq!(v["report"]["comments"].as_array().unwrap().len(), 2, "{v}");
    assert_eq!(v["report"]["status"], "open");
    let (s, v) = q
        .agent(Some(&b), "POST", &q.report("/resolve"), json!({}))
        .await;
    assert_eq!((s, &v["report"]["state"]), (200, &json!("resolved")), "{v}");
}

#[tokio::test]
async fn an_agent_that_never_claimed_or_released_is_claim_required() {
    let q = setup().await;
    let a = q.session("a").await;
    let writes = [
        ("POST", "/comments", json!({"body": "hi"})),
        ("POST", "/resolve", json!({})),
        ("PATCH", "", json!({"metadata": {"x": 1}, "if_version": 1})),
        (
            "PATCH",
            "/artifact",
            json!({"metadata": {"x": 1}, "if_version": 1}),
        ),
    ];
    for (m, path, body) in &writes {
        let (s, v) = q.agent(Some(&a), m, &q.report(path), body.clone()).await;
        assert_eq!((s, code(&v)), (409, "claim_required"), "{path}: {v}");
    }
    q.agent(Some(&a), "POST", &q.report("/claim"), json!({}))
        .await;
    let (s, v) = q
        .agent(Some(&a), "POST", &q.report("/release"), json!({}))
        .await;
    assert_eq!((s, &v["report"]["state"]), (200, &json!("open")), "{v}");
    let (s, v) = q
        .agent(
            Some(&a),
            "POST",
            &q.report("/comments"),
            json!({"body": "hi"}),
        )
        .await;
    assert_eq!((s, code(&v)), (409, "claim_required"), "{v}");
    let (_, v) = q.agent(Some(&a), "GET", &q.report(""), json!(null)).await;
    assert_eq!(v["report"]["comments"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn an_agent_without_a_session_is_no_session() {
    let q = setup().await;
    for (m, path, body) in [
        ("POST", "/claim", json!({})),
        ("POST", "/renew", json!({})),
        ("POST", "/release", json!({})),
        ("POST", "/comments", json!({"body": "hi"})),
        ("POST", "/resolve", json!({})),
    ] {
        let (s, v) = q.agent(None, m, &q.report(path), body).await;
        assert_eq!((s, code(&v)), (400, "no_session"), "{path}: {v}");
    }
}

#[tokio::test]
async fn a_person_replies_and_resolves_without_a_claim() {
    let q = setup().await;
    let ana = q.ts.person("Ana").await;
    q.ts.store
        .set_member(
            &AuditCtx::DAEMON,
            &q.qid,
            &ana.public_id,
            Some(Role::Triage),
        )
        .unwrap();
    let (s, v) = q
        .browser(
            &ana.cookie,
            "POST",
            &q.report("/comments"),
            json!({"body": "Looking"}),
        )
        .await;
    assert_eq!(s, 201, "{v}");
    assert_eq!(v["comment"]["author_kind"], "viewer");
    assert_eq!(v["comment"]["author_name"], "Ana");
    let (s, v) = q
        .browser(&ana.cookie, "POST", &q.report("/resolve"), json!({}))
        .await;
    assert_eq!((s, &v["report"]["state"]), (200, &json!("resolved")), "{v}");
    let (s, v) = q
        .browser(&ana.cookie, "GET", &q.report("/clip"), json!(null))
        .await;
    assert_eq!(s, 200, "{v}");
}

#[tokio::test]
async fn working_on_a_claimed_report_renews_its_lease() {
    let q = setup().await;
    let (a, b) = (q.session("a").await, q.session("b").await);
    q.agent(Some(&a), "POST", &q.report("/claim"), json!({}))
        .await;
    q.clock.advance(LEASE_SECS - 100);
    let (s, v) = q
        .agent(
            Some(&a),
            "PUT",
            &format!("/api/sessions/{a}/working/{}", q.aid),
            json!({"thread_ids": [q.tid]}),
        )
        .await;
    assert_eq!(s, 200, "{v}");
    q.clock.advance(200);
    let (s, v) = q
        .agent(Some(&b), "POST", &q.report("/claim"), json!({}))
        .await;
    assert_eq!((s, code(&v)), (409, "thread_taken"), "{v}");
    let (s, v) = q
        .agent(
            Some(&a),
            "POST",
            &q.report("/comments"),
            json!({"body": "still here"}),
        )
        .await;
    assert_eq!(s, 201, "{v}");
}

#[tokio::test]
async fn a_non_member_is_not_a_member() {
    let q = setup().await;
    let bob = q.ts.person("Bob").await;
    for path in [format!("/api/queues/{}/reports", q.qid), q.report("")] {
        let (s, v) = q.browser(&bob.cookie, "GET", &path, json!(null)).await;
        assert_eq!((s, code(&v)), (404, "not_a_member"), "{path}: {v}");
    }
    let (s, v) = q
        .browser(
            &bob.cookie,
            "POST",
            &q.report("/comments"),
            json!({"body": "x"}),
        )
        .await;
    assert_eq!((s, code(&v)), (404, "not_a_member"), "{v}");
    let a = q.session("a").await;
    let (s, v) = q
        .agent(
            Some(&a),
            "GET",
            "/api/queues/01J0000000000000000000000A/reports",
            json!(null),
        )
        .await;
    assert_eq!((s, code(&v)), (404, "not_a_member"), "{v}");
}

#[tokio::test]
async fn the_owners_agent_lists_reports_by_state() {
    let q = setup().await;
    let a = q.session("a").await;
    let list = |state: &str| format!("/api/queues/{}/reports?state={state}", q.qid);
    let (s, v) = q.agent(Some(&a), "GET", &list("open"), json!(null)).await;
    assert_eq!(
        (s, v["reports"].as_array().map(Vec::len)),
        (200, Some(1)),
        "{v}"
    );
    q.agent(Some(&a), "POST", &q.report("/claim"), json!({}))
        .await;
    let (_, v) = q.agent(Some(&a), "GET", &list("open"), json!(null)).await;
    assert_eq!(v["reports"].as_array().map(Vec::len), Some(0));
    let (_, v) = q
        .agent(Some(&a), "GET", &list("claimed"), json!(null))
        .await;
    assert_eq!(v["reports"][0]["id"], json!(q.tid));
    for bad in ["bogus", "Open", "active,open"] {
        let (s, v) = q.agent(Some(&a), "GET", &list(bad), json!(null)).await;
        assert_eq!((s, code(&v)), (400, "invalid_state"), "{bad}: {v}");
    }
}

#[tokio::test]
async fn reports_list_newest_first_on_asking() {
    let q = setup().await;
    q.clock.advance(5);
    let later = file_into(&q.ts, &q.qid, None).await;
    let list = |query: &str| format!("/api/queues/{}/reports{query}", q.qid);
    let ids = |v: &Value| -> Vec<String> {
        v["reports"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["id"].as_str().unwrap().to_string())
            .collect()
    };
    let a = q.session("a").await;
    let (s, v) = q.agent(Some(&a), "GET", &list(""), json!(null)).await;
    assert_eq!(s, 200, "{v}");
    let oldest = [q.tid.clone(), later.id.clone()];
    assert_eq!(ids(&v), oldest, "oldest first by default");
    let (_, v) = q
        .agent(
            Some(&a),
            "GET",
            &list("?order=newest&state=active"),
            json!(null),
        )
        .await;
    assert_eq!(ids(&v), [later.id.clone(), q.tid.clone()], "{v}");
    for same in ["?order=oldest", "?order="] {
        let (_, v) = q.agent(Some(&a), "GET", &list(same), json!(null)).await;
        assert_eq!(ids(&v), oldest, "{same}: {v}");
    }
    for bad in ["?order=Newest", "?order=latest"] {
        let (s, v) = q.agent(Some(&a), "GET", &list(bad), json!(null)).await;
        assert_eq!((s, code(&v)), (400, "invalid_query"), "{bad}: {v}");
    }
}

#[tokio::test]
async fn a_stale_if_version_is_a_conflict() {
    let q = setup().await;
    let a = q.session("a").await;
    q.agent(Some(&a), "POST", &q.report("/claim"), json!({}))
        .await;
    let body = json!({"metadata": {"ticket": "T-1"}, "if_version": 1});
    let (s, v) = q
        .agent(Some(&a), "PATCH", &q.report(""), body.clone())
        .await;
    assert_eq!((s, v["metadata_version"].as_u64()), (200, Some(2)), "{v}");
    assert_eq!(v["report"]["metadata"], json!({"ticket": "T-1"}));
    let stale = json!({"metadata": {"ticket": "T-2"}, "if_version": 1});
    let (s, v) = q
        .agent(Some(&a), "PATCH", &q.report(""), stale.clone())
        .await;
    assert_eq!((s, code(&v)), (409, "conflict"), "{v}");
    let (s, v) = q
        .agent(Some(&a), "PATCH", &q.report("/artifact"), body)
        .await;
    assert_eq!((s, v["metadata_version"].as_u64()), (200, Some(2)), "{v}");
    let (s, v) = q
        .agent(Some(&a), "PATCH", &q.report("/artifact"), stale)
        .await;
    assert_eq!((s, code(&v)), (409, "conflict"), "{v}");
}

#[tokio::test]
async fn the_generic_thread_routes_refuse_a_report_and_leave_it_out_of_listings() {
    let q = setup().await;
    let a = q.session("a").await;
    let thread = |tail: &str| format!("/api/artifacts/{}/threads/{}{tail}", q.aid, q.tid);
    for (m, path, body) in [
        (
            "POST",
            thread("/comments"),
            json!({"body": "on it", "author_kind": "agent"}),
        ),
        ("POST", thread("/resolve"), json!({"as": "agent"})),
        ("GET", thread(""), json!(null)),
        ("GET", thread("/clip"), json!(null)),
        ("DELETE", thread("?as=agent"), json!(null)),
    ] {
        let (s, v) = q.agent(Some(&a), m, &path, body).await;
        assert_eq!((s, code(&v)), (409, "queue_report"), "{m} {path}: {v}");
        assert_eq!(v["error"]["queue_id"], json!(q.qid), "{v}");
        assert_eq!(
            v["error"]["message"],
            "this thread is a queue report: use the queue routes (queue_reply, queue_resolve)"
        );
    }
    // Claimed, it is still the queue's alone.
    let (s, _) = q
        .agent(Some(&a), "POST", &q.report("/claim"), json!({}))
        .await;
    assert_eq!(s, 200);
    let (s, v) = q
        .agent(
            Some(&a),
            "POST",
            &thread("/comments"),
            json!({"body": "on it", "author_kind": "agent"}),
        )
        .await;
    assert_eq!((s, code(&v)), (409, "queue_report"), "{v}");
    let (_, v) = q.agent(Some(&a), "GET", &q.report(""), json!(null)).await;
    assert_eq!(v["report"]["comments"].as_array().unwrap().len(), 1, "{v}");
    assert_eq!(v["report"]["status"], "open");

    let (s, v) = q
        .agent(
            Some(&a),
            "GET",
            &format!("/api/artifacts/{}/threads?include_resolved=true", q.aid),
            json!(null),
        )
        .await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["threads"], json!([]), "{v}");
    let (s, v) = q
        .agent(
            Some(&a),
            "GET",
            "/api/threads?include_resolved=true",
            json!(null),
        )
        .await;
    assert_eq!(s, 200, "{v}");
    assert!(
        !v.to_string().contains(&q.tid),
        "the report is in no listing: {v}"
    );
}

/// An ordinary thread on the report's page; its ID.
async fn plain_thread(q: &Q) -> String {
    let aid = clax_core::ArtifactId::parse(&q.aid).unwrap();
    let report = q.ts.store.get_thread(&q.tid).unwrap().unwrap();
    let plain = clax_store::threads::NewThread {
        version_n: report.version_n,
        // About the whole page, which any version holds.
        anchor: serde_json::from_value(json!({"kind": "artifact"})).unwrap(),
        author_name: "Alex".into(),
        author_public_id: None,
        body: "An ordinary comment".into(),
        clip: None,
        via_page: false,
    };
    q.ts.store
        .create_thread_async(&AuditCtx::DAEMON, &aid, plain)
        .await
        .unwrap()
        .id
}

fn open_db(q: &Q) -> rusqlite::Connection {
    let db = rusqlite::Connection::open(q.ts.home.db_path()).unwrap();
    db.busy_timeout(std::time::Duration::from_secs(10)).unwrap();
    db
}

/// A thread's owner, its sent mark and how many feedback rows it has.
type Sent = (Option<String>, bool, i64);

/// What a send writes: [`Sent`] of each of `tids`, and how many batches
/// there are.
fn sent(db: &rusqlite::Connection, tids: [&str; 2]) -> ([Sent; 2], i64) {
    let threads = tids.map(|tid| {
        db.query_row(
            "SELECT target_session_id, sent_to_agent,
                (SELECT COUNT(*) FROM feedback WHERE thread_id = threads.id)
             FROM threads WHERE id = ?1",
            [tid],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap()
    });
    let batches = db
        .query_row("SELECT COUNT(*) FROM send_batches", [], |r| r.get(0))
        .unwrap();
    (threads, batches)
}

/// Sends one batch, `ids` of an ordinary thread and the report, to one agent
/// (`named`) or to every agent of the page. It is refused whole, before
/// anything is written.
async fn a_batch_is_refused(ids: fn(String, String) -> Vec<String>, named: bool) {
    let q = setup().await;
    let (a, w) = (q.session("a").await, q.session("w").await);
    let aid = clax_core::ArtifactId::parse(&q.aid).unwrap();
    q.ts.store
        .ensure_watch(&AuditCtx::DAEMON, &w, &aid)
        .unwrap();
    let plain = plain_thread(&q).await;

    let db = open_db(&q);
    // The report has an owner.
    db.execute(
        "UPDATE threads SET target_session_id = ?2 WHERE id = ?1",
        [&q.tid, &a],
    )
    .unwrap();
    let handle: String = db
        .query_row(
            "SELECT agent_handle FROM sessions WHERE id = ?1",
            [&w],
            |r| r.get(0),
        )
        .unwrap();
    let before = sent(&db, [&q.tid, &plain]);
    assert_eq!(before.0[0].0.as_deref(), Some(a.as_str()));

    let browser = q.ts.local_browser();
    let path = format!("/api/artifacts/{}/threads:send", q.aid);
    let mut body = json!({"thread_ids": ids(plain.clone(), q.tid.clone())});
    if named {
        body["to"] = json!(handle);
    }
    let (s, v) = q.browser(&browser, "POST", &path, body).await;
    assert_eq!((s, code(&v)), (409, "queue_report"), "{v}");
    assert_eq!(v["error"]["queue_id"], json!(q.qid), "{v}");
    assert_eq!(sent(&db, [&q.tid, &plain]), before);

    // The queue's own routes and an ordinary send still work.
    let (s, v) = q
        .agent(Some(&a), "POST", &q.report("/claim"), json!({}))
        .await;
    assert_eq!(s, 200, "{v}");
    let alone = json!({"thread_ids": [plain], "to": handle});
    let (s, v) = q.browser(&browser, "POST", &path, alone).await;
    assert_eq!(s, 200, "{v}");
    let after = sent(&db, [&q.tid, &plain]);
    assert_eq!(after.0[1].0.as_deref(), Some(w.as_str()));
}

#[tokio::test]
async fn a_report_alone_in_a_batch_to_one_agent_writes_nothing() {
    a_batch_is_refused(|_, report| vec![report], true).await;
}

#[tokio::test]
async fn a_report_alone_in_a_batch_to_every_agent_writes_nothing() {
    a_batch_is_refused(|_, report| vec![report], false).await;
}

#[tokio::test]
async fn a_report_last_in_a_batch_to_one_agent_writes_nothing() {
    a_batch_is_refused(|plain, report| vec![plain, report], true).await;
}

#[tokio::test]
async fn a_report_last_in_a_batch_to_every_agent_writes_nothing() {
    a_batch_is_refused(|plain, report| vec![plain, report], false).await;
}

#[tokio::test]
async fn a_report_first_in_a_batch_to_one_agent_writes_nothing() {
    a_batch_is_refused(|plain, report| vec![report, plain], true).await;
}

#[tokio::test]
async fn a_report_first_in_a_batch_to_every_agent_writes_nothing() {
    a_batch_is_refused(|plain, report| vec![report, plain], false).await;
}

/// A ClaxBot run does not take a queue's report.
#[tokio::test]
async fn a_claxbot_run_refuses_a_report() {
    let q = setup().await;
    let r =
        q.ts.authed(q.ts.client.post(format!("{}/api/bot/runs", q.ts.base)))
            .json(&json!({"thread_ids": [q.tid], "artifact_id": q.aid}))
            .send()
            .await
            .unwrap();
    let s = r.status().as_u16();
    let v: Value = r.json().await.unwrap();
    assert_eq!((s, code(&v)), (409, "queue_report"), "{v}");
    assert_eq!(v["error"]["queue_id"], json!(q.qid), "{v}");
}

/// Gives the daemon a provider key, so that a send to ClaxBot starts a run.
async fn set_provider_key(q: &Q) {
    let url = format!("{}/api/admin/provider/key", q.ts.base);
    let r =
        q.ts.authed(q.ts.client.put(url))
            .json(&json!({"key": "sk-ant-fake-key-for-tests"}))
            .send()
            .await
            .unwrap();
    assert_eq!(r.status().as_u16(), 200);
}

/// A send of a report to ClaxBot is refused and starts no run.
#[tokio::test]
async fn a_report_sent_to_claxbot_leaves_no_run() {
    let q = setup().await;
    set_provider_key(&q).await;
    let send_path = format!("/api/artifacts/{}/threads/{}/send", q.aid, q.tid);
    let (s, v) = q
        .agent(None, "POST", &send_path, json!({"to": "claxbot"}))
        .await;
    assert_eq!((s, code(&v)), (409, "queue_report"), "{v}");
    let runs = q.ts.store.runs_for_thread(&q.tid, 10).unwrap();
    assert!(runs.is_empty(), "{runs:?}");
}

/// A batch to ClaxBot with a report in it is refused whole: no run starts,
/// for the ordinary thread either.
#[tokio::test]
async fn a_batch_to_claxbot_with_a_report_in_it_leaves_no_run() {
    let q = setup().await;
    set_provider_key(&q).await;
    let plain = plain_thread(&q).await;
    let db = open_db(&q);
    let before = sent(&db, [&q.tid, &plain]);
    let path = format!("/api/artifacts/{}/threads:send", q.aid);
    let body = json!({"thread_ids": [plain, q.tid], "to": "claxbot"});
    let browser = q.ts.local_browser();
    let (s, v) = q.browser(&browser, "POST", &path, body).await;
    assert_eq!((s, code(&v)), (409, "queue_report"), "{v}");
    assert_eq!(v["error"]["queue_id"], json!(q.qid), "{v}");
    assert_eq!(sent(&db, [&q.tid, &plain]), before);
    for tid in [&plain, &q.tid] {
        let runs = q.ts.store.runs_for_thread(tid, 10).unwrap();
        assert!(runs.is_empty(), "{runs:?}");
    }
}

#[tokio::test]
async fn a_persons_agent_triages_as_its_person_and_loses_its_lease_with_its_membership() {
    let q = setup_on("0.0.0.0".parse().unwrap()).await;
    let sam = q.ts.connect_person("Sam", "clax:collaborator").await;
    let public_id =
        q.ts.store
            .viewer_of_grant(&sam.grant_id())
            .unwrap()
            .public_id;
    let sid = sam.register("claude", "sam-h1").await["id"]
        .as_str()
        .unwrap()
        .to_string();
    let call = |m: &'static str, path: String, body: Option<Value>| {
        let sam = &sam;
        let sid = sid.clone();
        async move {
            let r = sam.agent(m, &path, Some(&sid), body).await;
            let s = r.status().as_u16();
            (s, r.json::<Value>().await.unwrap_or(Value::Null))
        }
    };
    // Not a member: the queue is not there.
    let (s, v) = call("GET", format!("/api/queues/{}/reports", q.qid), None).await;
    assert_eq!((s, code(&v)), (404, "not_a_member"), "{v}");
    let (s, v) = call("POST", q.report("/claim"), Some(json!({}))).await;
    assert_eq!((s, code(&v)), (404, "not_a_member"), "{v}");

    // A triage member's agent claims and replies.
    q.ts.store
        .set_member(&AuditCtx::DAEMON, &q.qid, &public_id, Some(Role::Triage))
        .unwrap();
    let (s, v) = call("GET", format!("/api/queues/{}/reports", q.qid), None).await;
    assert_eq!(
        (s, v["reports"].as_array().map(Vec::len)),
        (200, Some(1)),
        "{v}"
    );
    let (s, v) = call("POST", q.report("/claim"), Some(json!({}))).await;
    assert_eq!((s, &v["report"]["state"]), (200, &json!("claimed")), "{v}");
    // The claim names the agent's session and the person it acts for.
    assert_eq!(v["report"]["claim"]["holder_name"], "claude", "{v}");
    assert_eq!(v["report"]["claim"]["person_name"], "Sam", "{v}");
    let (_, v) = q.agent(None, "GET", &q.report(""), json!(null)).await;
    assert_eq!(v["report"]["claim"]["person_name"], "Sam", "{v}");
    // A reporter's read of it does not say whose agent it is.
    let mine =
        q.ts.store
            .report(
                &q.qid,
                &q.tid,
                clax_store::queues::Visibility::Reporter("emp-1"),
            )
            .unwrap()
            .unwrap();
    let claim = mine.claim.expect("claimed");
    assert_eq!(
        (claim.holder_name.as_str(), claim.person_name),
        ("claude", None)
    );
    let (s, v) = call(
        "POST",
        q.report("/comments"),
        Some(json!({"body": "Looking"})),
    )
    .await;
    assert_eq!(s, 201, "{v}");

    // Removed, it is a stranger again, and its lease is gone.
    q.ts.store
        .set_member(&AuditCtx::DAEMON, &q.qid, &public_id, None)
        .unwrap();
    for (m, path, body) in [
        ("GET", q.report(""), None),
        ("POST", q.report("/comments"), Some(json!({"body": "late"}))),
        ("POST", q.report("/renew"), Some(json!({}))),
    ] {
        let (s, v) = call(m, path.clone(), body).await;
        assert_eq!((s, code(&v)), (404, "not_a_member"), "{path}: {v}");
    }
    let r =
        q.ts.store
            .report(&q.qid, &q.tid, clax_store::queues::Visibility::All)
            .unwrap()
            .unwrap();
    assert_eq!(r.state, clax_core::queue::State::Open);
    assert!(q.ts.store.thread_owner(&q.tid).unwrap().is_none());
}

#[tokio::test]
async fn the_queue_tools_list_claim_reply_and_resolve_against_a_daemon() {
    let q = setup().await;
    let sid = q.session("mcp-1").await;
    let log = tempfile::tempdir().unwrap();
    let tools = clax_mcp::tools::ClaxTools::new(
        clax_mcp::client::DaemonClient::new(q.ts.base.clone(), q.ts.token.clone(), Some(sid)),
        q.ts.base.clone(),
        None,
        log.path().join("mcp.log"),
    );
    let call = |name: &'static str, args: Value| {
        let tools = tools.clone();
        async move {
            let r = tools
                .call_direct(
                    rmcp::model::CallToolRequestParams::new(name)
                        .with_arguments(args.as_object().unwrap().clone()),
                )
                .await
                .unwrap();
            let rmcp::model::CallToolResponse::Complete(r) = r else {
                panic!("{name} completes")
            };
            let r = serde_json::to_value(r).unwrap();
            assert_eq!(r["isError"], false, "{name}: {r}");
            let text = r["content"][0]["text"].as_str().unwrap().to_string();
            serde_json::from_str::<Value>(&text).unwrap()
        }
    };
    let v = call("queue_list", json!({})).await;
    assert_eq!(v["queues"][0]["id"], json!(q.qid), "{v}");
    let v = call("queue_list", json!({"queue": q.qid, "state": "open"})).await;
    assert_eq!(v["reports"][0]["id"], json!(q.tid), "{v}");
    let v = call("queue_claim", json!({"queue": q.qid, "report_id": q.tid})).await;
    assert_eq!(v["report"]["state"], "claimed", "{v}");
    let v = call(
        "queue_reply",
        json!({"queue": q.qid, "report_id": q.tid, "body": "Fixed in 4.2"}),
    )
    .await;
    assert_eq!(v["comment"]["body"], "Fixed in 4.2", "{v}");
    let v = call("queue_resolve", json!({"queue": q.qid, "report_id": q.tid})).await;
    assert_eq!(v["report"]["state"], "resolved", "{v}");
}

#[tokio::test]
async fn an_agent_files_a_report_as_its_person() {
    let q = setup().await;
    let sid = q.session("a").await;
    let path = format!("/api/queues/{}/reports", q.qid);
    let (s, v) = q
        .agent(
            Some(&sid),
            "POST",
            &path,
            json!({"title": "Settings page split", "body": "553db32, not pushed",
                "metadata": {"commit": "553db32"}}),
        )
        .await;
    assert_eq!(s, 201, "{v}");
    let r = &v["report"];
    let tid = r["id"].as_str().unwrap().to_string();
    assert_eq!(r["state"], "open", "{v}");
    let page = v["url"].as_str().unwrap();
    assert!(
        page.ends_with(&format!("/queues/{}/{tid}", q.qid)),
        "{page}"
    );

    // The reporter is the owner's account ID, never an email, and the
    // report reads whole to whoever works the queue.
    let owner = q.ts.store.owner_public_id().unwrap();
    let (s, v) = q
        .agent(Some(&sid), "GET", &format!("{path}/{tid}"), json!(null))
        .await;
    assert_eq!(s, 200, "{v}");
    let r = &v["report"];
    assert_eq!(r["reporter_id"], json!(owner), "{v}");
    assert!(!r["reporter_id"].as_str().unwrap().contains('@'), "{v}");
    assert_eq!(r["artifact"]["title"], "Settings page split", "{v}");
    assert_eq!(r["metadata"]["commit"], "553db32", "{v}");
    assert_eq!(r["comments"][0]["body"], "553db32, not pushed", "{v}");

    // The comment is the session's: an agent wrote it, not the person.
    let t = q.ts.store.get_thread(&tid).unwrap().unwrap();
    let c = serde_json::to_value(&t.comments[0]).unwrap();
    assert_eq!(c["author_kind"], "agent", "{c}");
    assert_eq!(c["via_harness"], "claude", "{c}");
    assert_eq!(c["agent"]["person_name"], "The owner", "{c}");

    // A second report keeps its own title.
    let (s, v) = q
        .agent(
            Some(&sid),
            "POST",
            &path,
            json!({"title": "Another", "body": "b"}),
        )
        .await;
    assert_eq!(s, 201, "{v}");
    assert_eq!(v["report"]["artifact"]["title"], "Another", "{v}");

    // No one was given a grant for it.
    assert!(q.ts.store.service_grants(&q.qid).unwrap().is_empty());
}

#[tokio::test]
async fn filing_needs_an_agent_session_a_title_and_a_body() {
    let q = setup().await;
    let path = format!("/api/queues/{}/reports", q.qid);
    let good = json!({"title": "t", "body": "b"});
    let (s, v) = q.agent(None, "POST", &path, good.clone()).await;
    assert_eq!((s, code(&v)), (400, "no_session"), "{v}");
    let sid = q.session("a").await;
    for (bad, why) in [
        (json!({"title": " ", "body": "b"}), "invalid_args"),
        (json!({"title": "t", "body": ""}), "invalid_args"),
        (json!({"title": "t"}), "invalid_json"),
        // An agent files as its person and no one else.
        (
            json!({"title": "t", "body": "b", "reporter_id": "someone-else"}),
            "invalid_json",
        ),
    ] {
        let (s, v) = q.agent(Some(&sid), "POST", &path, bad.clone()).await;
        assert_eq!((s, code(&v)), (400, why), "{bad}: {v}");
    }
    let (s, v) = q
        .agent(
            Some(&sid),
            "POST",
            "/api/queues/01J0000000000000000000000A/reports",
            good,
        )
        .await;
    assert_eq!((s, code(&v)), (404, "not_a_member"), "{v}");
    let (_, v) = q.agent(Some(&sid), "GET", &path, json!(null)).await;
    assert_eq!(v["reports"].as_array().map(Vec::len), Some(1), "{v}");
}

#[tokio::test]
async fn a_persons_agent_files_only_as_a_member_or_an_earlier_reporter() {
    let q = setup_on("0.0.0.0".parse().unwrap()).await;
    let sam = q.ts.connect_person("Sam", "clax:collaborator").await;
    let public_id =
        q.ts.store
            .viewer_of_grant(&sam.grant_id())
            .unwrap()
            .public_id;
    let sid = sam.register("claude", "sam-h1").await["id"]
        .as_str()
        .unwrap()
        .to_string();
    let path = format!("/api/queues/{}/reports", q.qid);
    let file = |title: &'static str| {
        let (sam, sid, path) = (&sam, sid.clone(), path.clone());
        async move {
            let r = sam
                .agent(
                    "POST",
                    &path,
                    Some(&sid),
                    Some(json!({"title": title, "body": "b"})),
                )
                .await;
            let s = r.status().as_u16();
            (s, r.json::<Value>().await.unwrap_or(Value::Null))
        }
    };
    let (s, v) = file("outsider").await;
    assert_eq!((s, code(&v)), (404, "not_a_member"), "{v}");

    q.ts.store
        .set_member(&AuditCtx::DAEMON, &q.qid, &public_id, Some(Role::Triage))
        .unwrap();
    let (s, v) = file("member").await;
    assert_eq!(s, 201, "{v}");
    let tid = v["report"]["id"].as_str().unwrap();
    let r =
        q.ts.store
            .report(&q.qid, tid, clax_store::queues::Visibility::All)
            .unwrap()
            .unwrap();
    let r = serde_json::to_value(&r).unwrap();
    assert_eq!(r["reporter_id"], json!(public_id), "{r}");

    // No longer a member, but a reporter here.
    q.ts.store
        .set_member(&AuditCtx::DAEMON, &q.qid, &public_id, None)
        .unwrap();
    let (s, v) = file("reporter").await;
    assert_eq!(s, 201, "{v}");
}

#[tokio::test]
async fn the_queue_file_tool_files_against_a_daemon() {
    let q = setup().await;
    let sid = q.session("mcp-1").await;
    let log = tempfile::tempdir().unwrap();
    let tools = clax_mcp::tools::ClaxTools::new(
        clax_mcp::client::DaemonClient::new(q.ts.base.clone(), q.ts.token.clone(), Some(sid)),
        q.ts.base.clone(),
        None,
        log.path().join("mcp.log"),
    );
    let call = |args: Value| {
        let tools = tools.clone();
        async move {
            let r = tools
                .call_direct(
                    rmcp::model::CallToolRequestParams::new("queue_file")
                        .with_arguments(args.as_object().unwrap().clone()),
                )
                .await
                .unwrap();
            let rmcp::model::CallToolResponse::Complete(r) = r else {
                panic!("queue_file completes")
            };
            serde_json::to_value(r).unwrap()
        }
    };
    let r = call(json!({"queue": q.qid, "title": "T", "body": "B"})).await;
    assert_eq!(r["isError"], false, "{r}");
    let v: Value = serde_json::from_str(r["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(v["report"]["artifact"]["title"], "T", "{v}");
    let r = call(json!({"queue": q.qid, "title": " ", "body": "B"})).await;
    assert_eq!(r["isError"], true, "{r}");
}

/// Files another report on queue `qid` as reporter `emp-1`, with
/// `diagnostics`.
async fn file_into(
    ts: &TestServer,
    qid: &str,
    diagnostics: Option<Vec<clax_core::report::DiagLine>>,
) -> clax_core::queue::Report {
    let token = ReporterToken {
        queue_id: qid.to_string(),
        service_grant_id: "g1".into(),
        reporter_id: "emp-1".into(),
        origin: "https://app.example.com".into(),
        public_key: String::new(),
        expires_at: "2099-01-01T00:00:00.000Z".into(),
        profile: None,
    };
    ts.store
        .file_report_touched_async(
            &AuditCtx::DAEMON,
            qid,
            Some(&token),
            ExternalScope::Instance,
            NewReport {
                external_id: None,
                url: "https://app.example.com/invoices/9".into(),
                title: "Invoice 9".into(),
                anchor: serde_json::from_value(element_anchor()).unwrap(),
                body: "Another".into(),
                author_name: "emp-1".into(),
                metadata: Value::Null,
                revision: None,
                clip: None,
                context: None,
                server: None,
                diagnostics,
            },
        )
        .await
        .unwrap()
        .0
}

impl Q {
    /// The owner by hand: the daemon token, no session, no agent marker.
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
        let s = r.status().as_u16();
        (s, r.json().await.unwrap_or(Value::Null))
    }

    /// A connected person `name`, a triage member of the queue.
    async fn triager(&self, name: &str) -> clax_testkit::TestViewer {
        let p = self.ts.person(name).await;
        self.ts
            .store
            .set_member(
                &AuditCtx::DAEMON,
                &self.qid,
                &p.public_id,
                Some(Role::Triage),
            )
            .unwrap();
        p
    }

    fn kinds(&self) -> Vec<(String, Value)> {
        self.ts
            .store
            .events_after(0, 10_000)
            .unwrap()
            .into_iter()
            .map(|e| (e.kind.clone(), serde_json::from_str(&e.body).unwrap()))
            .collect()
    }
}

fn fix_body() -> Value {
    json!({"summary": "Rounded the total", "url": "https://github.com/acme/app/pull/12",
           "commit": "abc123", "release": "0.6.1", "verify_url": "https://app.example.com/invoices/4821",
           "verify_after": "release:0.6.1"})
}

#[tokio::test]
async fn fix_by_lease_holder_proposes_and_releases() {
    let q = setup().await;
    let a = q.session("a").await;
    let (s, v) = q
        .agent(Some(&a), "POST", &q.report("/claim"), json!({}))
        .await;
    assert_eq!(s, 200, "{v}");
    let fence = v["fence"].as_u64().unwrap();
    let mut body = fix_body();
    body["fence"] = json!(fence);
    let (s, v) = q.agent(Some(&a), "POST", &q.report("/fix"), body).await;
    assert_eq!(s, 200, "{v}");
    let r = &v["report"];
    assert_eq!(r["state"], "fix_proposed", "{v}");
    assert_eq!(r["status"], "open");
    assert_eq!(r["claim"], Value::Null, "{v}");
    let fix = &r["fixes"][0];
    assert_eq!(
        (fix["n"].as_u64(), &fix["outcome"]),
        (Some(1), &json!("pending"))
    );
    assert_eq!(fix["url"], "https://github.com/acme/app/pull/12");
    assert_eq!(fix["verify_after"], "release:0.6.1");
    let last = r["comments"].as_array().unwrap().last().unwrap();
    assert_eq!(last["body"], "Rounded the total");
    assert_eq!(last["author_kind"], "agent");

    let kinds = q.kinds();
    let release = kinds
        .iter()
        .find(|(k, _)| k == "queue.release")
        .expect("a queue.release");
    assert_eq!(release.1["reason"], "fix_proposed", "{kinds:?}");
    let fixed = kinds
        .iter()
        .find(|(k, _)| k == "queue.fix")
        .expect("a queue.fix");
    assert_eq!(fixed.1["n"], 1);
    assert_eq!(fixed.1["commit"], "abc123");
    // Its lease is gone: it replies while its fix waits, but resolves
    // nothing until it claims the report again.
    let (s, v) = q
        .agent(
            Some(&a),
            "POST",
            &q.report("/resolve"),
            json!({"reason": "fixed"}),
        )
        .await;
    assert_eq!((s, code(&v)), (409, "claim_required"), "{v}");
    // Nor claims it while the fix waits for its verdict.
    let (s, v) = q
        .agent(Some(&a), "POST", &q.report("/claim"), json!({}))
        .await;
    assert_eq!((s, code(&v)), (409, "not_claimable"), "{v}");
}

/// The agent that proposed the waiting fix replies to the reporter with no
/// lease; another agent, or the proposer once the fix is verified, is
/// refused as before.
#[tokio::test]
async fn the_proposer_replies_while_its_fix_waits() {
    let q = setup().await;
    let (a, b) = (q.session("a").await, q.session("b").await);
    let (s, _) = q
        .agent(Some(&a), "POST", &q.report("/claim"), json!({}))
        .await;
    assert_eq!(s, 200);
    let (s, v) = q
        .agent(Some(&a), "POST", &q.report("/fix"), fix_body())
        .await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["report"]["fixes"][0]["proposer_kind"], "agent", "{v}");
    let reply = json!({"body": "Check it on 0.6.1"});
    let (s, v) = q
        .agent(Some(&a), "POST", &q.report("/comments"), reply.clone())
        .await;
    assert_eq!(s, 201, "{v}");
    assert_eq!(v["comment"]["author_kind"], "agent", "{v}");
    assert_eq!(v["report"]["state"], "fix_proposed", "{v}");
    let seen =
        q.ts.store
            .report(
                &q.qid,
                &q.tid,
                clax_store::queues::Visibility::Reporter("emp-1"),
            )
            .unwrap()
            .unwrap();
    assert_eq!(seen.comments.last().unwrap().body, "Check it on 0.6.1");
    // Another agent needs a live claim, as before.
    let (s, v) = q
        .agent(Some(&b), "POST", &q.report("/comments"), reply.clone())
        .await;
    assert_eq!((s, code(&v)), (409, "claim_required"), "{v}");
    // Verified, the fix waits no more: the proposer's reply is refused.
    let ana = q.triager("Ana").await;
    let (s, v) = q
        .browser(&ana.cookie, "POST", &q.report("/verify"), json!({}))
        .await;
    assert_eq!(s, 200, "{v}");
    let (s, v) = q
        .agent(Some(&a), "POST", &q.report("/comments"), reply)
        .await;
    assert_eq!((s, code(&v)), (409, "claim_required"), "{v}");
}

/// A person's fix after an agent's released claim is the person's: that
/// agent replies only under a claim, and the fix names a person.
#[tokio::test]
async fn an_earlier_agent_does_not_answer_for_a_persons_fix() {
    let q = setup().await;
    let a = q.session("a").await;
    q.agent(Some(&a), "POST", &q.report("/claim"), json!({}))
        .await;
    q.agent(Some(&a), "POST", &q.report("/release"), json!({}))
        .await;
    let ana = q.triager("Ana").await;
    let (s, v) = q
        .browser(&ana.cookie, "POST", &q.report("/fix"), fix_body())
        .await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["report"]["fixes"][0]["proposer_kind"], "person", "{v}");
    let (s, v) = q
        .agent(
            Some(&a),
            "POST",
            &q.report("/comments"),
            json!({"body": "x"}),
        )
        .await;
    assert_eq!((s, code(&v)), (409, "claim_required"), "{v}");
}

#[tokio::test]
async fn fix_after_lease_lost_is_refused() {
    let q = setup().await;
    let (a, b) = (q.session("a").await, q.session("b").await);
    let (s, _) = q
        .agent(Some(&a), "POST", &q.report("/claim"), json!({}))
        .await;
    assert_eq!(s, 200);
    q.clock.advance(LEASE_SECS + 1);
    // Lapsed, and nobody claimed it since.
    let (s, v) = q
        .agent(Some(&a), "POST", &q.report("/fix"), fix_body())
        .await;
    assert_eq!((s, code(&v)), (409, "lease_lost"), "{v}");
    let (s, _) = q
        .agent(Some(&b), "POST", &q.report("/claim"), json!({}))
        .await;
    assert_eq!(s, 200);
    let (s, v) = q
        .agent(Some(&a), "POST", &q.report("/fix"), fix_body())
        .await;
    assert_eq!((s, code(&v)), (409, "lease_lost"), "{v}");
    let (_, v) = q.agent(Some(&b), "GET", &q.report(""), json!(null)).await;
    assert_eq!(v["report"]["state"], "claimed", "{v}");
    assert!(v["report"].get("fixes").is_none(), "{v}");
    // Without a claim at all.
    let c = q.session("c").await;
    let (s, v) = q
        .agent(Some(&c), "POST", &q.report("/fix"), fix_body())
        .await;
    assert_eq!((s, code(&v)), (409, "thread_taken"), "{v}");
    let (s, v) = q.agent(None, "POST", &q.report("/fix"), fix_body()).await;
    assert_eq!((s, code(&v)), (400, "no_session"), "{v}");
}

#[tokio::test]
async fn fix_with_a_stale_fence_is_lease_lost() {
    let q = setup().await;
    let a = q.session("a").await;
    let (_, v) = q
        .agent(Some(&a), "POST", &q.report("/claim"), json!({}))
        .await;
    let first = v["fence"].as_u64().unwrap();
    q.agent(Some(&a), "POST", &q.report("/release"), json!({}))
        .await;
    let (_, v) = q
        .agent(Some(&a), "POST", &q.report("/claim"), json!({}))
        .await;
    let second = v["fence"].as_u64().unwrap();
    assert!(second > first, "{v}");
    let mut body = fix_body();
    body["fence"] = json!(first);
    let (s, v) = q
        .agent(Some(&a), "POST", &q.report("/fix"), body.clone())
        .await;
    assert_eq!((s, code(&v)), (409, "lease_lost"), "{v}");
    let (_, v) = q.agent(Some(&a), "GET", &q.report(""), json!(null)).await;
    assert_eq!(v["report"]["state"], "claimed", "{v}");
    body["fence"] = json!(second);
    let (s, v) = q.agent(Some(&a), "POST", &q.report("/fix"), body).await;
    assert_eq!(
        (s, &v["report"]["state"]),
        (200, &json!("fix_proposed")),
        "{v}"
    );
}

#[tokio::test]
async fn claim_of_fix_proposed_is_not_claimable() {
    let q = setup().await;
    let ana = q.triager("Ana").await;
    let (s, v) = q
        .browser(
            &ana.cookie,
            "POST",
            &q.report("/fix"),
            json!({"summary": " "}),
        )
        .await;
    assert_eq!((s, code(&v)), (400, "invalid_fix"), "{v}");
    let (s, v) = q
        .browser(
            &ana.cookie,
            "POST",
            &q.report("/fix"),
            json!({"summary": "x", "bogus": 1}),
        )
        .await;
    assert_eq!((s, code(&v)), (400, "invalid_json"), "{v}");
    let (s, v) = q
        .browser(&ana.cookie, "POST", &q.report("/fix"), fix_body())
        .await;
    assert_eq!(
        (s, &v["report"]["state"]),
        (200, &json!("fix_proposed")),
        "{v}"
    );
    assert_eq!(v["report"]["fixes"][0]["proposer_name"], "Ana");
    let a = q.session("a").await;
    let (s, v) = q
        .agent(Some(&a), "POST", &q.report("/claim"), json!({}))
        .await;
    assert_eq!((s, code(&v)), (409, "not_claimable"), "{v}");
    // A person's next fix supersedes the one waiting.
    let (s, v) = q
        .browser(
            &ana.cookie,
            "POST",
            &q.report("/fix"),
            json!({"summary": "Second go"}),
        )
        .await;
    assert_eq!(s, 200, "{v}");
    let fixes = v["report"]["fixes"].as_array().unwrap();
    assert_eq!(fixes[0]["outcome"], "superseded", "{v}");
    assert_eq!(
        (fixes[1]["n"].as_u64(), &fixes[1]["outcome"]),
        (Some(2), &json!("pending"))
    );
}

#[tokio::test]
async fn agent_cannot_verify_or_reopen() {
    let q = setup().await;
    let ana = q.triager("Ana").await;
    q.browser(&ana.cookie, "POST", &q.report("/fix"), fix_body())
        .await;
    let a = q.session("a").await;
    for sid in [Some(a.as_str()), None] {
        for (path, body) in [
            ("/verify", json!({})),
            ("/reopen", json!({"body": "still broken"})),
        ] {
            let (s, v) = q.agent(sid, "POST", &q.report(path), body).await;
            assert_eq!((s, code(&v)), (403, "not_for_agents"), "{path}: {v}");
        }
    }
    let (_, v) = q.owner("GET", &q.report(""), json!(null)).await;
    assert_eq!(v["report"]["state"], "fix_proposed", "{v}");
    assert_eq!(v["report"]["fixes"][0]["outcome"], "pending", "{v}");
}

#[tokio::test]
async fn person_verifies_on_reporters_behalf() {
    let q = setup().await;
    let ana = q.triager("Ana").await;
    let bob = q.ts.person("Bob").await;
    let (s, v) = q
        .browser(&ana.cookie, "POST", &q.report("/verify"), json!({}))
        .await;
    assert_eq!((s, code(&v)), (409, "not_fix_proposed"), "{v}");
    q.browser(&ana.cookie, "POST", &q.report("/fix"), fix_body())
        .await;
    let (s, v) = q
        .browser(&bob.cookie, "POST", &q.report("/verify"), json!({}))
        .await;
    assert_eq!((s, code(&v)), (404, "not_a_member"), "{v}");
    let (s, v) = q
        .browser(
            &ana.cookie,
            "POST",
            &q.report("/verify"),
            json!({"note": "Checked with emp-1 on a call"}),
        )
        .await;
    assert_eq!(s, 200, "{v}");
    let r = &v["report"];
    assert_eq!(r["state"], "verified", "{v}");
    assert_eq!(r["status"], "resolved");
    assert_eq!(r["resolve_reason"], "fixed");
    assert_eq!(r["fixes"][0]["outcome"], "verified");
    assert_eq!(
        r["fixes"][0]["verdict_note"],
        "Checked with emp-1 on a call"
    );
    let t = q.ts.store.get_thread(&q.tid).unwrap().unwrap();
    assert_eq!(
        t.resolved_by.as_deref(),
        Some(format!("viewer:{}", ana.public_id).as_str())
    );
    let (s, v) = q
        .browser(&ana.cookie, "POST", &q.report("/verify"), json!({}))
        .await;
    assert_eq!((s, code(&v)), (409, "not_fix_proposed"), "{v}");

    // Still broken after all: reopened on the reporter's behalf.
    let (s, v) = q
        .browser(&ana.cookie, "POST", &q.report("/reopen"), json!({}))
        .await;
    assert_eq!((s, code(&v)), (400, "invalid_json"), "{v}");
    let (s, v) = q
        .browser(
            &ana.cookie,
            "POST",
            &q.report("/reopen"),
            json!({"body": "emp-1 sees it again"}),
        )
        .await;
    assert_eq!(s, 200, "{v}");
    let r = &v["report"];
    assert_eq!(r["state"], "open", "{v}");
    assert_eq!(r["reopen_count"], 1);
    assert!(r.get("resolve_reason").is_none(), "{v}");
    let last = r["comments"].as_array().unwrap().last().unwrap();
    assert_eq!(last["author_name"], "Ana");
    assert_eq!(last["capture"], 1);
    let kinds: Vec<String> = q.kinds().into_iter().map(|(k, _)| k).collect();
    for k in ["queue.fix", "queue.verify", "queue.reopen", "thread.reopen"] {
        assert!(kinds.iter().any(|x| x == k), "{k}: {kinds:?}");
    }
}

#[tokio::test]
async fn list_active_filters() {
    let q = setup().await;
    let claimed = file_into(&q.ts, &q.qid, None).await.id;
    let proposed = file_into(&q.ts, &q.qid, None).await.id;
    let verified = file_into(&q.ts, &q.qid, None).await.id;
    let resolved = file_into(&q.ts, &q.qid, None).await.id;
    let a = q.session("a").await;
    let at = |tid: &str, tail: &str| format!("/api/queues/{}/reports/{tid}{tail}", q.qid);
    q.agent(Some(&a), "POST", &at(&claimed, "/claim"), json!({}))
        .await;
    for tid in [&proposed, &verified] {
        let (s, v) = q.owner("POST", &at(tid, "/fix"), fix_body()).await;
        assert_eq!(s, 200, "{v}");
    }
    let (s, v) = q.owner("POST", &at(&verified, "/verify"), json!({})).await;
    assert_eq!(s, 200, "{v}");
    let (s, v) = q
        .owner(
            "POST",
            &at(&resolved, "/resolve"),
            json!({"reason": "wontfix"}),
        )
        .await;
    assert_eq!(s, 200, "{v}");

    let list = |state: &str| format!("/api/queues/{}/reports?state={state}", q.qid);
    let ids = |v: &Value| -> Vec<String> {
        v["reports"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["id"].as_str().unwrap().to_string())
            .collect()
    };
    for (state, want) in [
        ("active", vec![q.tid.clone(), claimed.clone()]),
        ("open", vec![q.tid.clone()]),
        ("claimed", vec![claimed.clone()]),
        ("fix_proposed", vec![proposed.clone()]),
        ("verified", vec![verified.clone()]),
        ("resolved", vec![resolved.clone()]),
    ] {
        let (s, v) = q.agent(Some(&a), "GET", &list(state), json!(null)).await;
        assert_eq!(s, 200, "{state}: {v}");
        assert_eq!(ids(&v), want, "{state}: {v}");
    }
    let (_, v) = q
        .agent(
            Some(&a),
            "GET",
            &format!("/api/queues/{}/reports", q.qid),
            json!(null),
        )
        .await;
    assert_eq!(ids(&v).len(), 5, "{v}");
}

#[tokio::test]
async fn resolve_takes_a_reason() {
    let q = setup().await;
    let other = file_into(&q.ts, &q.qid, None).await.id;
    let ana = q.triager("Ana").await;
    let (s, v) = q
        .browser(
            &ana.cookie,
            "POST",
            &q.report("/resolve"),
            json!({"reason": "bogus"}),
        )
        .await;
    assert_eq!((s, code(&v)), (400, "invalid_args"), "{v}");
    let (s, v) = q
        .browser(
            &ana.cookie,
            "POST",
            &q.report("/resolve"),
            json!({"reason": "duplicate"}),
        )
        .await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["report"]["state"], "resolved");
    assert_eq!(v["report"]["resolve_reason"], "duplicate", "{v}");
    let resolve = q
        .kinds()
        .into_iter()
        .find(|(k, _)| k == "thread.resolve")
        .expect("a thread.resolve");
    assert_eq!(resolve.1["reason"], "duplicate", "{resolve:?}");
    // No reason: other.
    let (s, v) = q
        .browser(
            &ana.cookie,
            "POST",
            &format!("/api/queues/{}/reports/{other}/resolve", q.qid),
            json!({}),
        )
        .await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["report"]["resolve_reason"], "other", "{v}");
}

#[tokio::test]
async fn diagnostics_of_another_queue_is_not_a_member() {
    let q = setup().await;
    let ana = q.triager("Ana").await;
    let diag = clax_core::report::parse_diagnostics(
        br#"{"at":"2026-10-27T11:59:00Z","level":"error","kind":"error","text":"boom"}"#,
        "2026-10-27T11:59:01Z",
    )
    .unwrap();
    let mine = file_into(&q.ts, &q.qid, Some(diag.clone())).await.id;
    let (s, v) = q
        .browser(
            &ana.cookie,
            "GET",
            &format!("/api/queues/{}/reports/{mine}/diagnostics", q.qid),
            json!(null),
        )
        .await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["lines"][0]["text"], "boom", "{v}");
    // The setup's report was filed with none.
    let (_, v) = q
        .browser(&ana.cookie, "GET", &q.report("/diagnostics"), json!(null))
        .await;
    assert_eq!(v["lines"], json!([]), "{v}");

    let q2 =
        q.ts.store
            .create_queue(
                &AuditCtx::DAEMON,
                None,
                NewQueue {
                    name: "Other".into(),
                    origins: vec!["https://app.example.com".into()],
                    reporters_see: ReportersSee::Own,
                },
            )
            .unwrap()
            .id;
    let theirs = file_into(&q.ts, &q2, Some(diag)).await.id;
    for path in [
        format!("/api/queues/{q2}/reports/{theirs}/diagnostics"),
        format!("/api/queues/{q2}/reports/{theirs}/comments/c1/clip"),
    ] {
        let (s, v) = q.browser(&ana.cookie, "GET", &path, json!(null)).await;
        assert_eq!((s, code(&v)), (404, "not_a_member"), "{path}: {v}");
    }
    // Another queue's report through Ana's own queue is none of it.
    let (s, v) = q
        .browser(
            &ana.cookie,
            "GET",
            &format!("/api/queues/{}/reports/{theirs}/diagnostics", q.qid),
            json!(null),
        )
        .await;
    assert_eq!((s, code(&v)), (404, "not_found"), "{v}");
}

#[tokio::test]
async fn watch_then_file_delivers_through_wait_for_feedback() {
    let q = setup().await;
    let watch = format!("/api/queues/{}/watch", q.qid);
    let (s, v) = q.agent(None, "POST", &watch, json!(null)).await;
    assert_eq!((s, code(&v)), (400, "no_session"), "{v}");
    let w = q.session("w").await;
    let (s, v) = q
        .agent(Some(&w), "POST", "/api/queues/nope/watch", json!(null))
        .await;
    assert_eq!((s, code(&v)), (404, "not_a_member"), "{v}");
    // A queue the caller is no member of: another person made it.
    let theirs =
        q.ts.store
            .create_queue(
                &AuditCtx::DAEMON,
                Some("u_maker"),
                NewQueue {
                    name: "Theirs".into(),
                    origins: vec!["https://app.example.com".into()],
                    reporters_see: ReportersSee::Own,
                },
            )
            .unwrap()
            .id;
    let (s, v) = q
        .agent(
            Some(&w),
            "POST",
            &format!("/api/queues/{theirs}/watch"),
            json!(null),
        )
        .await;
    assert_eq!((s, code(&v)), (404, "not_a_member"), "{v}");
    assert!(q.ts.store.queue_watchers(&theirs).unwrap().is_empty());
    // Unwatching removes only the caller's own watch, member or not.
    let (s, v) = q
        .agent(
            Some(&w),
            "DELETE",
            &format!("/api/queues/{theirs}/watch"),
            json!(null),
        )
        .await;
    assert_eq!(s, 204, "{v}");
    let (s, v) = q.agent(Some(&w), "POST", &watch, json!(null)).await;
    assert_eq!(s, 204, "{v}");
    assert_eq!(q.ts.store.queue_watchers(&q.qid).unwrap(), [w.as_str()]);

    // The filing reaches the watcher's wait (the reporter route's wake is
    // api_queue_reporter's watch_then_file_wakes_a_waiting_watcher).
    let filed = file_into(&q.ts, &q.qid, None).await.id;
    let (s, v) = q
        .agent(
            Some(&w),
            "GET",
            &format!("/api/sessions/{w}/feedback?tier=wait"),
            json!(null),
        )
        .await;
    assert_eq!(s, 200, "{v}");
    let items = v["feedback"].as_array().unwrap();
    assert_eq!(items.len(), 1, "{v}");
    assert_eq!(
        (&items[0]["queue_event"], &items[0]["thread_id"]),
        (&json!("filed"), &json!(filed)),
        "{v}"
    );
    let text = v["text"].as_str().unwrap();
    assert!(
        text.contains(&format!(
            "This is a new report in queue {q}: call queue_get with queue \"{q}\" and report_id \"{filed}\", then queue_claim",
            q = q.qid
        )),
        "{text}"
    );

    // The fixer proposes a fix, then waits; the reporter (by triage) says
    // it is still broken, which wakes the fixer and the watcher.
    let f = q.session("f").await;
    let (s, v) = q
        .agent(Some(&f), "POST", &q.report("/claim"), json!(null))
        .await;
    assert_eq!(s, 200, "{v}");
    let (s, v) = q
        .agent(Some(&f), "POST", &q.report("/fix"), fix_body())
        .await;
    assert_eq!(s, 200, "{v}");
    let url = format!("{}/api/sessions/{f}/feedback?tier=wait&wait=600", q.ts.base);
    let wait = q.ts.authed(q.ts.client.get(url));
    let waiter = tokio::spawn(async move {
        let body: Value = wait.send().await.unwrap().json().await.unwrap();
        body
    });
    q.ts.wait_feedback_waiters(&f, 1).await;
    let (s, v) = q
        .owner(
            "POST",
            &q.report("/reopen"),
            json!({"body": "emp-1 sees it again"}),
        )
        .await;
    assert_eq!(s, 200, "{v}");
    let got = within("the reopen's wake of the proposer's wait", waiter)
        .await
        .unwrap();
    let items = got["feedback"].as_array().unwrap();
    assert_eq!(items.len(), 1, "{got}");
    assert_eq!(items[0]["queue_event"], "reopened", "{got}");
    assert_eq!(items[0]["queue_id"], q.qid.as_str(), "{got}");
    let text = got["text"].as_str().unwrap();
    assert!(
        text.contains(&format!(
            "Report {} in queue {} was reopened by ",
            q.tid, q.qid
        )) && text.contains(" for its reporter: call queue_get"),
        "{text}"
    );
    assert!(items[0]["reopened_by"].is_string(), "{got}");
    let (s, v) = q
        .agent(
            Some(&w),
            "GET",
            &format!("/api/sessions/{w}/feedback?tier=wait"),
            json!(null),
        )
        .await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["feedback"][0]["queue_event"], "reopened", "{v}");

    let (s, v) = q.agent(Some(&w), "DELETE", &watch, json!(null)).await;
    assert_eq!(s, 204, "{v}");
    assert!(q.ts.store.queue_watchers(&q.qid).unwrap().is_empty());
}

/// The MCP tools `queue_watch`, `queue_get`, `queue_fix` and `queue_resolve`
/// with a reason, and `queue_list`'s `active` filter and context summary,
/// against a daemon (spec 2026-10-29-feedback-loop-design §7.1).
#[tokio::test]
async fn mcp_get_fix_and_watch_round_trip() {
    let q = setup().await;
    let sid = q.session("mcp-get").await;
    let log = tempfile::tempdir().unwrap();
    let tools = clax_mcp::tools::ClaxTools::new(
        clax_mcp::client::DaemonClient::new(
            q.ts.base.clone(),
            q.ts.token.clone(),
            Some(sid.clone()),
        ),
        q.ts.base.clone(),
        None,
        log.path().join("mcp.log"),
    );
    // A tool's JSON result and its content blocks.
    let call = |name: &'static str, args: Value| {
        let tools = tools.clone();
        async move {
            let r = tools
                .call_direct(
                    rmcp::model::CallToolRequestParams::new(name)
                        .with_arguments(args.as_object().unwrap().clone()),
                )
                .await
                .unwrap();
            let rmcp::model::CallToolResponse::Complete(r) = r else {
                panic!("{name} completes")
            };
            let r = serde_json::to_value(r).unwrap();
            assert_eq!(r["isError"], false, "{name}: {r}");
            let text = r["content"][0]["text"].as_str().unwrap().to_string();
            (
                serde_json::from_str::<Value>(&text).unwrap(),
                r["content"].as_array().unwrap().clone(),
            )
        }
    };
    let (v, _) = call("queue_watch", json!({"queue": q.qid})).await;
    assert_eq!(v["watching"], true, "{v}");
    assert!(v["wake"].is_object(), "{v}");
    assert_eq!(q.ts.store.queue_watchers(&q.qid).unwrap(), [sid.as_str()]);

    let token = ReporterToken {
        queue_id: q.qid.clone(),
        service_grant_id: "g1".into(),
        reporter_id: "emp-1".into(),
        origin: "https://app.example.com".into(),
        public_key: String::new(),
        expires_at: "2099-01-01T00:00:00.000Z".into(),
        profile: None,
    };
    let diag = |text: &str| {
        clax_core::report::parse_diagnostics(
            format!(
                r#"{{"at":"2026-10-27T11:59:00Z","level":"error","kind":"error","text":"{text}"}}"#
            )
            .as_bytes(),
            "2026-10-27T11:59:01Z",
        )
        .unwrap()
    };
    let (r, _) =
        q.ts.store
            .file_report_touched_async(
                &AuditCtx::DAEMON,
                &q.qid,
                Some(&token),
                ExternalScope::Instance,
                NewReport {
                    external_id: None,
                    url: "https://app.example.com/invoices/7".into(),
                    title: "Invoice 7".into(),
                    anchor: serde_json::from_value(element_anchor()).unwrap(),
                    body: "The chart is blank".into(),
                    author_name: "emp-1".into(),
                    metadata: Value::Null,
                    revision: None,
                    clip: Some(FAKE_PNG.to_vec()),
                    context: Some(
                        serde_json::from_value(json!({
                            "v": 1, "captured_at": "2026-10-27T11:58:00Z",
                            "release": {"version": "0.6.0", "commit": "f7e862ab"},
                            "environment": {"url": "https://app.example.com/invoices/7"},
                            "capture": {"mode": "screen", "method": "dom"},
                        }))
                        .unwrap(),
                    ),
                    server: None,
                    diagnostics: Some(diag("boom")),
                },
            )
            .await
            .unwrap();
    let tid = r.id;

    // The listing's items carry the context's summary, not the context.
    let (v, _) = call("queue_list", json!({"queue": q.qid, "state": "active"})).await;
    let items = v["reports"].as_array().unwrap();
    assert_eq!(items.len(), 2, "{v}");
    let item = items.iter().find(|i| i["id"] == json!(tid)).unwrap();
    assert!(item.get("context").is_none(), "{item}");
    assert_eq!(
        item["context_summary"],
        json!({"release": {"version": "0.6.0", "commit": "f7e862ab"},
               "captured_at": "2026-10-27T11:58:00Z", "mode": "screen"}),
        "{item}"
    );
    let first = items.iter().find(|i| i["id"] == json!(q.tid)).unwrap();
    assert_eq!(first["context_summary"], Value::Null, "{first}");
    for state in ["fix_proposed", "verified"] {
        let (v, _) = call("queue_list", json!({"queue": q.qid, "state": state})).await;
        assert_eq!(v["reports"], json!([]), "{state}: {v}");
    }
    // A report filed with no diagnostics names no filing diagnostics.
    let (v, _) = call("queue_get", json!({"queue": q.qid, "report_id": q.tid})).await;
    assert_eq!(v["report"]["diagnostics_url"], Value::Null, "{v}");
    assert_eq!(
        v["diagnostics"],
        json!({"capture": null, "lines": []}),
        "{v}"
    );

    // One report whole: its context, diagnostics inline, its clip attached.
    let base = format!("{}/api/queues/{}/reports/{tid}", q.ts.base, q.qid);
    let (v, content) = call("queue_get", json!({"queue": q.qid, "report_id": tid})).await;
    let rep = &v["report"];
    assert_eq!(rep["id"], json!(tid), "{v}");
    assert_eq!(rep["context"]["release"]["version"], "0.6.0", "{v}");
    assert_eq!(rep["clip_url"], json!(format!("{base}/clip")), "{v}");
    assert_eq!(
        rep["diagnostics_url"],
        json!(format!("{base}/diagnostics?capture=0")),
        "{v}"
    );
    assert_eq!(v["diagnostics"]["capture"], 0, "{v}");
    assert_eq!(v["diagnostics"]["lines"][0]["text"], "boom", "{v}");
    assert_eq!(v["clip"]["capture"], 0, "{v}");
    assert!(v["note"].as_str().unwrap().contains("data"), "{v}");
    assert!(
        content.iter().any(|b| b["type"] == "image"),
        "the clip is attached: {content:?}"
    );

    // A fix under the session's lease: no fence passed.
    let (v, _) = call("queue_claim", json!({"queue": q.qid, "report_id": tid})).await;
    assert_eq!(v["report"]["state"], "claimed", "{v}");
    let (v, _) = call(
        "queue_fix",
        json!({"queue": q.qid, "report_id": tid, "summary": "Drew the axis again",
               "url": "https://github.com/acme/app/pull/7", "commit": "abc123",
               "release": "0.6.1", "verify_url": "https://app.example.com/invoices/7",
               "verify_after": "release:0.6.1"}),
    )
    .await;
    assert_eq!(v["report"]["state"], "fix_proposed", "{v}");
    let fix = &v["report"]["fixes"][0];
    assert_eq!(fix["summary"], "Drew the axis again", "{v}");
    assert_eq!(fix["url"], "https://github.com/acme/app/pull/7", "{v}");
    assert_eq!(fix["verify_after"], "release:0.6.1", "{v}");
    assert_eq!(fix["outcome"], "pending", "{v}");
    let (v, _) = call(
        "queue_list",
        json!({"queue": q.qid, "state": "fix_proposed"}),
    )
    .await;
    assert_eq!(v["reports"][0]["id"], json!(tid), "{v}");
    // Without a state the listing is the active reports; `all` is every one.
    let ids = |v: &Value| -> Vec<Value> {
        v["reports"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["id"].clone())
            .collect()
    };
    let (v, _) = call("queue_list", json!({"queue": q.qid})).await;
    assert_eq!(ids(&v), [json!(q.tid)], "{v}");
    let (v, _) = call("queue_list", json!({"queue": q.qid, "state": "all"})).await;
    assert_eq!(ids(&v), [json!(q.tid), json!(tid)], "{v}");

    // The reporter says it is still broken, with a new capture: the next
    // read names that capture's clip and diagnostics, and inlines them. Its
    // clip is 5000 pixels wide, too wide to attach.
    let mut wide = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
    wide.extend(5000u32.to_be_bytes());
    wide.extend(10u32.to_be_bytes());
    wide.extend([8, 6, 0, 0, 0]);
    q.ts.store
        .reopen_report_async(
            &AuditCtx::DAEMON,
            &q.qid,
            &tid,
            clax_store::queues::Verdict::Reporter("emp-1"),
            "Still blank".into(),
            Some(wide),
            Some(diag("again")),
            None,
        )
        .await
        .unwrap();
    let (v, content) = call("queue_get", json!({"queue": q.qid, "report_id": tid})).await;
    let reopen = v["report"]["comments"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["capture"] == 1)
        .unwrap_or_else(|| panic!("a capture 1 comment: {v}"))
        .clone();
    let cid = reopen["id"].as_str().unwrap();
    assert_eq!(
        reopen["clip_url"],
        json!(format!("{base}/comments/{cid}/clip")),
        "{v}"
    );
    assert_eq!(
        reopen["diagnostics_url"],
        json!(format!("{base}/diagnostics?capture=1")),
        "{v}"
    );
    assert_eq!(v["diagnostics"]["capture"], 1, "{v}");
    assert_eq!(v["diagnostics"]["lines"][0]["text"], "again", "{v}");
    assert_eq!(v["clip"]["capture"], 1, "{v}");
    let note = v["clip"]["note"].as_str().unwrap();
    assert!(note.contains("not attached (5000x10 pixels"), "{note}");
    assert!(
        !content.iter().any(|b| b["type"] == "image"),
        "too wide to attach: {content:?}"
    );
    // The filing's diagnostics are still named, read to tell.
    assert_eq!(
        v["report"]["diagnostics_url"],
        json!(format!("{base}/diagnostics?capture=0")),
        "{v}"
    );
    assert_eq!(v["report"]["fixes"][0]["outcome"], "rejected", "{v}");
    // A comment that carries no capture names no capture URLs.
    let filing = &v["report"]["comments"][0];
    assert!(filing.get("clip_url").is_none(), "{filing}");

    // A resolve with a reason.
    call("queue_claim", json!({"queue": q.qid, "report_id": q.tid})).await;
    let (v, _) = call(
        "queue_resolve",
        json!({"queue": q.qid, "report_id": q.tid, "reason": "duplicate"}),
    )
    .await;
    assert_eq!(v["report"]["resolve_reason"], "duplicate", "{v}");

    let (v, _) = call("queue_watch", json!({"queue": q.qid, "stop": true})).await;
    assert_eq!(v["watching"], false, "{v}");
    assert!(q.ts.store.queue_watchers(&q.qid).unwrap().is_empty());
}

/// Opens `/api/stream` as the browser holding `cookie` (a `Cookie` header)
/// and asks for `topics`: the reader, and the subscription's status and
/// answer.
async fn stream_with(
    ts: &TestServer,
    cookie: &str,
    topics: &[&str],
) -> (clax_testkit::EventReader, u16, Value) {
    let res = ts
        .client
        .get(format!("{}/api/stream", ts.base))
        .header("cookie", cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    let mut events = clax_testkit::EventReader::from_response(res);
    let id = events.next_named("ready").await["stream"]
        .as_str()
        .unwrap()
        .to_string();
    let res = ts
        .client
        .post(format!("{}/api/stream/{id}", ts.base))
        .header("cookie", cookie)
        .json(&json!({ "subscribe": topics }))
        .send()
        .await
        .unwrap();
    let status = res.status().as_u16();
    (events, status, res.json().await.unwrap_or(Value::Null))
}

/// The next `report` event `r` carries: its report ID and state; panics
/// past the hang guard (keep-alives never end `EventReader::next`'s wait).
async fn next_report(r: &mut clax_testkit::EventReader) -> (String, String) {
    within("a report event", next_report_unbounded(r)).await
}

async fn next_report_unbounded(r: &mut clax_testkit::EventReader) -> (String, String) {
    loop {
        let (name, data) = r.next().await;
        if name == "report" {
            assert_eq!(
                data.as_object().unwrap().keys().collect::<Vec<_>>(),
                ["queue_id", "report_id", "state", "topic"],
                "IDs and the state alone: {data}"
            );
            return (
                data["report_id"].as_str().unwrap().to_string(),
                data["state"].as_str().unwrap().to_string(),
            );
        }
    }
}

#[tokio::test]
async fn a_queues_topic_tells_its_members_of_each_change_and_refuses_anyone_else() {
    let q = setup().await;
    let ana = q.triager("Ana").await;
    let bob = q.ts.person("Bob").await;
    let topic = format!("queue:{}", q.qid);
    let (_, s, v) = stream_with(&q.ts, &format!("clax_viewer={}", bob.cookie), &[&topic]).await;
    assert_eq!((s, code(&v)), (404, "not_a_member"), "{v}");
    let (_, s, v) = stream_with(
        &q.ts,
        &format!("clax_viewer={}", ana.cookie),
        &["queue:nope"],
    )
    .await;
    assert_eq!((s, code(&v)), (400, "invalid_topic"), "{v}");
    let mut owner = q.ts.stream_as_owner(&[&topic]).await;
    let (mut theirs, s, v) =
        stream_with(&q.ts, &format!("clax_viewer={}", ana.cookie), &[&topic]).await;
    assert_eq!(s, 200, "{v}");

    let a = q.session("a").await;
    let changes: [(&str, &str, Value, &str); 4] = [
        ("POST", "/claim", json!({}), "claimed"),
        ("POST", "/comments", json!({"body": "On it"}), "claimed"),
        ("POST", "/fix", fix_body(), "fix_proposed"),
        ("POST", "/resolve", json!({"reason": "fixed"}), "resolved"),
    ];
    for (method, tail, body, state) in changes {
        let (s, v) = q.agent(Some(&a), method, &q.report(tail), body).await;
        assert!(s < 300, "{tail}: {v}");
        if tail == "/fix" {
            // A fix ends the lease: the resolve is a person's.
            let (s, v) = q
                .owner("POST", &q.report("/reopen"), json!({"body": "Still wrong"}))
                .await;
            assert_eq!(s, 200, "{v}");
            for r in [&mut owner, &mut theirs] {
                assert_eq!(next_report(r).await, (q.tid.clone(), "fix_proposed".into()));
                assert_eq!(next_report(r).await, (q.tid.clone(), "open".into()));
            }
            let (s, v) = q
                .agent(Some(&a), "POST", &q.report("/claim"), json!({}))
                .await;
            assert_eq!(s, 200, "{v}");
            for r in [&mut owner, &mut theirs] {
                assert_eq!(next_report(r).await, (q.tid.clone(), "claimed".into()));
            }
            continue;
        }
        for r in [&mut owner, &mut theirs] {
            assert_eq!(
                next_report(r).await,
                (q.tid.clone(), state.to_string()),
                "{tail}"
            );
        }
    }
    // The agent lets its claim go: the report stays resolved.
    let (s, v) = q
        .agent(Some(&a), "POST", &q.report("/release"), json!({}))
        .await;
    assert_eq!(s, 200, "{v}");
    for r in [&mut owner, &mut theirs] {
        assert_eq!(next_report(r).await, (q.tid.clone(), "resolved".into()));
    }
    // A member removed hears nothing more, though its stream holds the topic.
    q.ts.store
        .set_member(&AuditCtx::DAEMON, &q.qid, &ana.public_id, None)
        .unwrap();
    let (s, v) = q
        .owner("POST", &q.report("/reopen"), json!({"body": "Again"}))
        .await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(
        next_report(&mut owner).await,
        (q.tid.clone(), "open".into())
    );
    let (s, v) = q
        .owner("POST", &q.report("/comments"), json!({"body": "Marker"}))
        .await;
    assert_eq!(s, 201, "{v}");
    assert_eq!(
        next_report(&mut owner).await,
        (q.tid.clone(), "open".into())
    );
    // Back on the queue, her stream carries the next change: the two she
    // missed while she was not a member never reached it.
    q.ts.store
        .set_member(
            &AuditCtx::DAEMON,
            &q.qid,
            &ana.public_id,
            Some(Role::Triage),
        )
        .unwrap();
    let (s, v) = q
        .agent(Some(&a), "POST", &q.report("/claim"), json!({}))
        .await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(
        next_report(&mut theirs).await,
        (q.tid.clone(), "claimed".into())
    );
}

/// A renewal and each metadata write change what an open view shows (the
/// claim's expiry, the metadata), so each tells the queue's topic too.
#[tokio::test]
async fn a_renewal_and_metadata_writes_tell_the_queues_topic() {
    let q = setup().await;
    let topic = format!("queue:{}", q.qid);
    let mut owner = q.ts.stream_as_owner(&[&topic]).await;
    let a = q.session("a").await;
    let changes = [
        ("POST", "/claim", json!({})),
        ("POST", "/renew", json!({})),
        (
            "PATCH",
            "",
            json!({"metadata": {"ticket": "T-1"}, "if_version": 1}),
        ),
        (
            "PATCH",
            "/artifact",
            json!({"metadata": {"ticket": "T-1"}, "if_version": 1}),
        ),
    ];
    for (method, tail, body) in changes {
        let (s, v) = q.agent(Some(&a), method, &q.report(tail), body).await;
        assert_eq!(s, 200, "{tail}: {v}");
    }
    let (s, v) = q
        .owner("POST", &q.report("/resolve"), json!({"reason": "fixed"}))
        .await;
    assert_eq!(s, 200, "{v}");
    for (tail, state) in [
        ("/claim", "claimed"),
        ("/renew", "claimed"),
        ("metadata", "claimed"),
        ("/artifact", "claimed"),
        ("/resolve", "resolved"),
    ] {
        assert_eq!(
            next_report(&mut owner).await,
            (q.tid.clone(), state.to_string()),
            "{tail}"
        );
    }
}

#[tokio::test]
async fn a_member_releases_a_stale_claim_and_its_holder_is_told() {
    let q = setup().await;
    let ana = q.triager("Ana").await;
    let bob = q.ts.person("Bob").await;
    let a = q.session("a").await;
    let (s, lease) = q
        .agent(Some(&a), "POST", &q.report("/claim"), json!({}))
        .await;
    assert_eq!(s, 200, "{lease}");
    let (s, v) = q
        .browser(&bob.cookie, "POST", &q.report("/release"), json!({}))
        .await;
    assert_eq!((s, code(&v)), (404, "not_a_member"), "{v}");
    let (s, v) = q
        .browser(
            &ana.cookie,
            "POST",
            &q.report("/release"),
            json!({"note": "Stuck since Monday"}),
        )
        .await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["report"]["state"], "open", "{v}");
    assert_eq!(v["released"], true, "{v}");
    assert!(v["report"]["claim"].is_null(), "{v}");
    let note = v["report"]["comments"]
        .as_array()
        .unwrap()
        .last()
        .unwrap()
        .clone();
    assert_eq!(
        (&note["author_name"], &note["body"], &note["triage_only"]),
        (&json!("Ana"), &json!("Stuck since Monday"), &json!(true)),
        "{v}"
    );
    // The holder's next renew, reply and fix are lease_lost.
    for (tail, body) in [
        ("/renew", json!({})),
        ("/comments", json!({"body": "done"})),
        ("/fix", {
            let mut b = fix_body();
            b["fence"] = lease["fence"].clone();
            b
        }),
    ] {
        let (s, v) = q.agent(Some(&a), "POST", &q.report(tail), body).await;
        assert_eq!((s, code(&v)), (409, "lease_lost"), "{tail}: {v}");
    }
    // It is told, by name, with the person's note.
    let (s, v) = q
        .agent(
            Some(&a),
            "GET",
            &format!("/api/sessions/{a}/feedback?tier=wait"),
            json!(null),
        )
        .await;
    assert_eq!(s, 200, "{v}");
    let items = v["feedback"].as_array().unwrap();
    assert_eq!(items.len(), 1, "{v}");
    assert_eq!(
        (
            &items[0]["queue_event"],
            &items[0]["released_by"],
            &items[0]["body"]
        ),
        (
            &json!("released"),
            &json!("Ana"),
            &json!("Stuck since Monday")
        ),
        "{v}"
    );
    let text = v["text"].as_str().unwrap();
    assert!(
        text.contains(&format!(
            "Your claim on report {} in queue {} was released by Ana: stop working on it",
            q.tid, q.qid
        )),
        "{text}"
    );
    let releases: Vec<Value> = q
        .kinds()
        .into_iter()
        .filter(|(k, _)| k == "queue.release")
        .map(|(_, b)| b)
        .collect();
    assert_eq!(releases.len(), 1, "{releases:?}");
    assert_eq!(releases[0]["reason"], "person", "{releases:?}");
    assert_eq!(releases[0]["session"], a.as_str(), "{releases:?}");
    // Nothing to release: the report as it is, nothing written.
    let (s, v) = q.owner("POST", &q.report("/release"), json!({})).await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["released"], false, "{v}");
    assert_eq!(v["report"]["comments"].as_array().unwrap().len(), 2, "{v}");
    assert_eq!(
        q.kinds()
            .iter()
            .filter(|(k, _)| k == "queue.release")
            .count(),
        1
    );
    // The holder claims it again under a larger fence.
    let (s, again) = q
        .agent(Some(&a), "POST", &q.report("/claim"), json!({}))
        .await;
    assert_eq!(s, 200, "{again}");
    assert_eq!(again["fence"], lease["fence"].as_u64().unwrap() + 1);
    // A claim that lapsed is not released again: the answer says so, and
    // nothing is written or woken.
    q.clock.advance(LEASE_SECS + 1);
    let (s, v) = q
        .browser(&ana.cookie, "POST", &q.report("/release"), json!({}))
        .await;
    assert_eq!((s, &v["released"]), (200, &json!(false)), "{v}");
    assert_eq!(v["report"]["comments"].as_array().unwrap().len(), 2, "{v}");
    assert_eq!(
        q.kinds()
            .iter()
            .filter(|(k, _)| k == "queue.release")
            .count(),
        1
    );
    let (_, v) = q
        .agent(
            Some(&a),
            "GET",
            &format!("/api/sessions/{a}/feedback?tier=wait"),
            json!(null),
        )
        .await;
    assert_eq!(v["feedback"].as_array().map(Vec::len), Some(0), "{v}");
}

/// A change's live update is best-effort: when the read that builds the
/// queue topic's `report` event fails after the write committed, the
/// route still answers the write it made, so its client does not retry it.
#[tokio::test]
async fn a_failed_live_update_read_does_not_fail_a_committed_write() {
    let q = setup().await;
    let a = q.session("a").await;
    let (s, _) = q
        .agent(Some(&a), "POST", &q.report("/claim"), json!({}))
        .await;
    assert_eq!(s, 200);
    // `report_change` reads the queue's members to address the event; an
    // owner's session never reads that table to write.
    let db = rusqlite::Connection::open(q.ts.home.db_path()).unwrap();
    db.busy_timeout(std::time::Duration::from_secs(10)).unwrap();
    db.execute_batch("DROP TABLE queue_members").unwrap();
    let (s, v) = q
        .agent(
            Some(&a),
            "POST",
            &q.report("/comments"),
            json!({"body": "on it"}),
        )
        .await;
    assert_eq!(s, 201, "{v}");
    assert_eq!(v["comment"]["body"], "on it", "{v}");
    let t = q.ts.store.get_thread(&q.tid).unwrap().unwrap();
    assert_eq!(t.comments.last().unwrap().body, "on it");
}

/// How many `queues` pings `rx` holds now.
fn pings(rx: &mut tokio::sync::broadcast::Receiver<clax_core::Stamped>) -> usize {
    let mut n = 0;
    while let Ok(st) = rx.try_recv() {
        n += usize::from(matches!(st.event, clax_core::Event::Queues));
    }
    n
}

#[tokio::test]
async fn every_change_to_a_report_pings_the_queues_topic_and_a_renew_does_not() {
    let q = setup().await;
    let a = q.session("a").await;
    let mut rx = q.ts.events.subscribe();
    for (tail, want) in [
        ("/claim", 1),
        ("/renew", 0),
        ("/release", 1),
        ("/claim", 1),
        ("/comments", 1),
        ("/resolve", 1),
    ] {
        let body = if tail == "/comments" {
            json!({"body": "On it"})
        } else {
            json!({})
        };
        let (s, v) = q.agent(Some(&a), "POST", &q.report(tail), body).await;
        assert!(s < 300, "{tail}: {s} {v}");
        assert_eq!(pings(&mut rx), want, "{tail}");
    }
    // A refused change pings no one.
    let b = q.session("b").await;
    let (s, v) = q
        .agent(Some(&b), "POST", &q.report("/release"), json!({}))
        .await;
    assert_eq!((s, code(&v)), (409, "thread_taken"), "{v}");
    assert_eq!(pings(&mut rx), 0);
}

/// A lease that runs out with no write is announced on the queue's topic
/// by the sweep: an open triage view learns the report is open again.
#[tokio::test]
async fn a_lapsed_lease_publishes_the_reports_state() {
    let q = setup().await;
    let a = q.session("a").await;
    let (s, _) = q
        .agent(Some(&a), "POST", &q.report("/claim"), json!({}))
        .await;
    assert_eq!(s, 200);
    let mut rx = q.ts.events.subscribe();
    q.clock.advance(LEASE_SECS + 1);
    q.ts.state.sweep().await;
    let state = within("the lapse's report event", async {
        loop {
            if let clax_core::Event::Report {
                queue_id,
                report_id,
                state,
                ..
            } = rx.recv().await.unwrap().event
                && (queue_id.as_str(), report_id.as_str()) == (q.qid.as_str(), q.tid.as_str())
            {
                return state;
            }
        }
    })
    .await;
    assert_eq!(state, clax_core::queue::State::Open);
    // Announced once: a later sweep publishes nothing for it.
    q.ts.state.sweep().await;
    while let Ok(e) = rx.try_recv() {
        assert!(
            !matches!(e.event, clax_core::Event::Report { .. }),
            "{:?}",
            e.event
        );
    }
}

/// ClaxBot's writes on a run that names a report: the reply, the resolve
/// and the publish are each refused, and the report stays as it was.
#[tokio::test]
async fn a_claxbot_run_does_not_change_a_report() {
    use clax_bot::BotHost;
    use clax_store::bot_runs::{DriverId, NewRun, RequestKind};
    let q = setup().await;
    let st = q.ts.store.clone();
    let owner = clax_store::roles::OWNER;
    let audit = clax_bot::run::bot_ctx(owner);
    let run = st
        .create_run(
            &audit,
            NewRun {
                artifact_id: q.aid.clone(),
                person: owner.into(),
                request: RequestKind::Thread,
                thread_ids: vec![q.tid.clone()],
                model: "claude-sonnet-5-5".into(),
                key_source: clax_store::credits::KeySource::Instance,
                base_version: 1,
                agent_grant: None,
                web: String::new(),
            },
        )
        .unwrap();
    let driver = DriverId::mint();
    st.claim_run(&run.id, &driver, 60).unwrap().unwrap();
    let host = clax_server::bot::ServerHost::new(q.ts.state.clone());
    let cx = clax_bot::OpCtx::new(&run, &audit, 1, 1, 0);
    let before = st.get_thread(&q.tid).unwrap().unwrap();

    let plan = host.plan_reply(&cx, &q.tid, "Done.").await.ok().unwrap();
    let entry = st
        .call_entry(&run.id, &driver, 1, 1, 0, "threads.reply", "h0")
        .unwrap();
    let e = clax_bot::host::run_plan(plan, entry).await.unwrap_err();
    assert_eq!(e.code, "queue_report", "{}", e.message);

    let plan = host
        .plan_write(&cx, "threads.resolve", &[json!(q.tid)])
        .await
        .ok()
        .unwrap();
    let entry = st
        .call_entry(&run.id, &driver, 1, 1, 1, "threads.resolve", "h1")
        .unwrap();
    let e = clax_bot::host::run_plan(plan, entry).await.unwrap_err();
    assert_eq!(e.code, "queue_report", "{}", e.message);

    let draft = clax_bot::host::PublishDraft {
        files: vec![clax_bot::host::PublishFile {
            path: "index.html".into(),
            content: b"<p>new</p>".to_vec(),
            content_type: "text/html".into(),
        }],
        if_version: 1,
        note: None,
        addresses: vec![q.tid.clone()],
    };
    let e = host.plan_publish(&cx, draft).await.err().unwrap();
    assert_eq!(e.code, "external_artifact", "{}", e.message);

    let after = st.get_thread(&q.tid).unwrap().unwrap();
    assert_eq!(after.comments.len(), before.comments.len());
    assert_eq!(after.status, before.status);
    assert!(st.addressed_in(&q.tid).unwrap().is_empty());
    assert!(st.bot_calls(&run.id, 1).unwrap().is_empty());
}
