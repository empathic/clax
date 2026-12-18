//! Buying ClaxBot's credits (`clax_server::routes::bot::{purchase_start,
//! purchase_confirm}`), against the in-process provider: a purchase is
//! started for the caller, confirmed on return only once paid and only by
//! the person it was made for, recorded once however often it is
//! confirmed, and adds to the purchased balance.

use clax_http::payments::FakePayments;
use clax_server::core::Core;
use clax_testkit::TestServer;
use clax_testkit::remotes::json_of;
use serde_json::{Value, json};
use std::sync::Arc;
use tower::ServiceExt;

async fn post(ts: &TestServer, cookie: &str, path: &str, body: Value) -> (u16, Value) {
    let r = ts
        .client
        .post(format!("{}{path}", ts.base))
        .header("cookie", format!("clax_viewer={cookie}"))
        .json(&body);
    json_of(r.send().await.unwrap()).await
}

/// Turns on ClaxBot and buying its credits for `person`.
fn may_buy(ts: &TestServer, person: &str) {
    use clax_store::flags::Flag;
    ts.store
        .set_flags(
            &clax_core::audit::AuditCtx::DAEMON,
            person,
            &[(Flag::Claxbot, true), (Flag::ClaxbotBuy, true)],
        )
        .unwrap();
}

async fn get(ts: &TestServer, cookie: &str, path: &str) -> Value {
    let r = ts
        .client
        .get(format!("{}{path}", ts.base))
        .header("cookie", format!("clax_viewer={cookie}"));
    json_of(r.send().await.unwrap()).await.1
}

async fn shop(fake: Option<Arc<FakePayments>>) -> (TestServer, (String, String), (String, String)) {
    let ts = TestServer::spawn_with(move |s| {
        if let Some(f) = fake {
            Arc::get_mut(&mut s.bot).unwrap().payments = Some(f);
        }
    })
    .await;
    let ana = ts.person("Ana").await;
    let sam = ts.person("Sam").await;
    for p in [&ana, &sam] {
        may_buy(&ts, &p.public_id);
    }
    (ts, (ana.cookie, ana.public_id), (sam.cookie, sam.public_id))
}

/// A writer every clone of which appends to one buffer: the test's log.
#[derive(Clone, Default)]
struct Log(Arc<std::sync::Mutex<Vec<u8>>>);

impl std::io::Write for Log {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn a_failed_provider_call_logs_its_request_id_and_never_the_key() {
    use clax_http::payments::{ReqwestSend, Stripe};
    use tracing_subscriber::util::SubscriberInitExt;
    let log = Log::default();
    let writer = log.clone();
    let _logging = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .set_default();
    // A provider that answers every call with a 500.
    let app = axum::Router::new().fallback(|| async {
        (
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            [("request-id", "req_kept1")],
            r#"{"error": {"type": "api_error", "message": "try later"}}"#,
        )
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await });
    let key = ["rk", "test", "keptout"].join("_");
    let stripe = Arc::new(Stripe::test_mode_at(key, base, ReqwestSend::new()).unwrap());
    let ts = TestServer::spawn_with(move |s| {
        Arc::get_mut(&mut s.bot).unwrap().payments = Some(stripe);
    })
    .await;
    let ana = ts.person("Ana").await;
    may_buy(&ts, &ana.public_id);
    // A first call registers the log line; asking its interest again then
    // counts this subscriber in, whatever another test's thread, with no
    // subscriber, registered first.
    post(&ts, &ana.cookie, "/api/me/bot/purchase", json!({})).await;
    tracing::callsite::rebuild_interest_cache();
    let (st, v) = post(&ts, &ana.cookie, "/api/me/bot/purchase", json!({})).await;
    assert_eq!(
        (st, v["error"]["code"].as_str()),
        (502, Some("payment_provider_error"))
    );
    let text = String::from_utf8(log.0.lock().unwrap().clone()).unwrap();
    let line = text
        .lines()
        .find(|l| l.contains("payment provider call failed"))
        .expect("the failure is logged");
    assert!(line.contains("req_kept1"), "{line}");
    assert!(!text.contains("keptout"), "{line}");
}

/// The checkout's ID in the `url` the start gave (the fake's page is its
/// success URL): the browser comes back to the page that goes on to
/// Settings, Buy ClaxBot credits.
fn id_of(v: &Value) -> String {
    let (page, id) = v["url"].as_str().unwrap().split_once("?purchase=").unwrap();
    assert!(page.ends_with("/_clax/buy/return"), "{page}");
    assert_eq!(v["id"].as_str().unwrap(), id);
    id.to_string()
}

#[tokio::test]
async fn a_paid_purchase_adds_credits_once() {
    let fake = Arc::new(FakePayments::new());
    let (ts, ana, _) = shop(Some(fake.clone())).await;
    let before = get(&ts, &ana.0, "/api/me/bot").await;
    assert_eq!(before["purchase"]["available"], true);
    assert_eq!(before["week"]["purchased_milli"], 0);

    let (st, v) = post(&ts, &ana.0, "/api/me/bot/purchase", json!({})).await;
    assert_eq!(st, 200, "{v}");
    let id = id_of(&v);

    // Not paid yet: nothing is granted.
    let (st, v) = post(
        &ts,
        &ana.0,
        "/api/me/bot/purchase/confirm",
        json!({"id": id}),
    )
    .await;
    assert_eq!((st, v["error"]["code"].as_str()), (402, Some("not_paid")));
    assert_eq!(
        get(&ts, &ana.0, "/api/me/bot").await["week"]["purchased_milli"],
        0
    );

    assert!(fake.pay(&id));
    let (st, v) = post(
        &ts,
        &ana.0,
        "/api/me/bot/purchase/confirm",
        json!({"id": id}),
    )
    .await;
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["recorded"], true);
    assert_eq!(v["granted_milli"], 1_000_000);
    assert_eq!(v["week"]["purchased_milli"], 1_000_000);

    // Confirmed again (a reload of the return page): recorded once.
    let (st, v) = post(
        &ts,
        &ana.0,
        "/api/me/bot/purchase/confirm",
        json!({"id": id}),
    )
    .await;
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["recorded"], false);
    assert_eq!(v["week"]["purchased_milli"], 1_000_000);
}

/// The provider's page is another site's: the browser's load of the return
/// page needs no session, sets nothing and goes on to the buy page, whose
/// own load from this origin is the owner's. The buy page itself, loaded
/// from another site, is refused as ever: answered with the app's own page,
/// which sets nothing and holds nothing of the daemon's.
#[tokio::test]
async fn a_return_from_another_site_goes_on_to_the_buy_page() {
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = crate::common::cfg(dir.path(), clax_testkit::web_ui(), false);
    // The embedded app's rule, not a `clax serve` daemon's.
    cfg.require_credential = false;
    let core = Core::start(cfg, &mut |_| {}).await.unwrap();
    let st = core.state();
    let opened = st.owner_sessions.open(&st.store).unwrap();
    let cookie = format!(
        "{}={}",
        clax_http::identity::owner_cookie_name("localhost:7481"),
        opened.cookie.expose()
    );
    for q in ["?purchase=cs_test_1", "?cancelled"] {
        let res = load(&core, &format!("/settings/buy{q}"), "cross-site", &cookie).await;
        assert_eq!(res.status(), 200, "{q}");
        assert!(res.headers().get("set-cookie").is_none(), "{q}");
        // With no cookie too: a browser may not send it from another site.
        for cookie in [cookie.as_str(), ""] {
            let res = load(
                &core,
                &format!("/_clax/buy/return{q}"),
                "cross-site",
                cookie,
            )
            .await;
            assert_eq!(res.status(), 200, "{q}");
            assert!(res.headers().get("set-cookie").is_none(), "{q}");
            assert_eq!(res.headers()["x-frame-options"], "DENY", "{q}");
            assert_eq!(res.headers()["cache-control"], "no-store", "{q}");
            assert_eq!(res.headers()["referrer-policy"], "no-referrer", "{q}");
            let body = axum::body::to_bytes(res.into_body(), usize::MAX)
                .await
                .unwrap();
            let page = String::from_utf8(body.to_vec()).unwrap();
            assert!(
                page.contains(&format!("location.replace(\"/settings/buy{q}\")")),
                "{page}"
            );
        }
        let res = load(&core, &format!("/settings/buy{q}"), "same-origin", &cookie).await;
        assert_eq!(res.status(), 200, "{q}");
        let res = load(&core, &format!("/settings/buy{q}"), "same-origin", "").await;
        // Signed out too: the app's own page, whose requests are refused.
        assert_eq!(res.status(), 200, "{q}");
        assert!(res.headers().get("set-cookie").is_none(), "{q}");
    }
    core.stop().await;
}

/// A hosted daemon has no return page: its checkouts come back to the buy
/// page itself.
#[tokio::test]
async fn a_hosted_daemon_has_no_return_page() {
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = crate::common::cfg(dir.path(), clax_testkit::web_ui(), false);
    cfg.hosted = clax_http::hosted::Hosted::new("http://localhost:7481", Some("the setup secret"))
        .map(Arc::new);
    assert!(cfg.hosted.is_some());
    cfg.require_credential = false;
    let core = Core::start(cfg, &mut |_| {}).await.unwrap();
    let res = load(&core, "/_clax/buy/return?cancelled", "cross-site", "").await;
    assert_eq!(res.status(), 404);
    core.stop().await;
}

/// A browser's load of the page at `path`, made by `site`
/// (`Sec-Fetch-Site`), over loopback.
async fn load(core: &Core, path: &str, site: &str, cookie: &str) -> axum::response::Response {
    let at = std::net::SocketAddr::from(([127, 0, 0, 1], 7481));
    let req = axum::http::Request::get(path)
        .header("host", "localhost:7481")
        .header("accept", "text/html")
        .header("cookie", cookie)
        .header("sec-fetch-site", site)
        .header("sec-fetch-mode", "navigate")
        .header("sec-fetch-dest", "document")
        .extension(axum::extract::ConnectInfo(clax_http::auth::Conn {
            peer: std::net::SocketAddr::from(([127, 0, 0, 1], 40000)),
            local: at,
        }))
        .body(axum::body::Body::empty())
        .unwrap();
    core.router().oneshot(req).await.unwrap()
}

#[tokio::test]
async fn another_person_cannot_confirm_a_checkout() {
    let fake = Arc::new(FakePayments::paying());
    let (ts, ana, sam) = shop(Some(fake)).await;
    let (_, v) = post(&ts, &ana.0, "/api/me/bot/purchase", json!({})).await;
    let id = id_of(&v);
    let (st, v) = post(
        &ts,
        &sam.0,
        "/api/me/bot/purchase/confirm",
        json!({"id": id}),
    )
    .await;
    assert_eq!((st, v["error"]["code"].as_str()), (403, Some("not_yours")));
    assert_eq!(
        get(&ts, &sam.0, "/api/me/bot").await["week"]["purchased_milli"],
        0
    );
    assert_eq!(
        get(&ts, &ana.0, "/api/me/bot").await["week"]["purchased_milli"],
        0
    );
}

#[tokio::test]
async fn an_unknown_checkout_grants_nothing() {
    let (ts, ana, _) = shop(Some(Arc::new(FakePayments::paying()))).await;
    let (st, v) = post(
        &ts,
        &ana.0,
        "/api/me/bot/purchase/confirm",
        json!({"id": "cs_test_made_up"}),
    )
    .await;
    assert_eq!(
        (st, v["error"]["code"].as_str()),
        (502, Some("payment_provider_error"))
    );
    assert_eq!(
        get(&ts, &ana.0, "/api/me/bot").await["week"]["purchased_milli"],
        0
    );
}

#[tokio::test]
async fn a_person_without_the_buy_flag_is_offered_nothing_and_refused() {
    let (ts, ana, _) = shop(Some(Arc::new(FakePayments::paying()))).await;
    ts.store
        .set_flag(
            &clax_core::audit::AuditCtx::DAEMON,
            &ana.1,
            "claxbot_buy",
            false,
        )
        .unwrap();
    assert_eq!(
        get(&ts, &ana.0, "/api/me/bot").await["purchase"]["available"],
        false
    );
    let (st, v) = post(&ts, &ana.0, "/api/me/bot/purchase", json!({})).await;
    assert_eq!((st, v["error"]["code"].as_str()), (403, Some("no_flag")));
    // Turned on, the same person is offered a purchase and may start one.
    may_buy(&ts, &ana.1);
    assert_eq!(
        get(&ts, &ana.0, "/api/me/bot").await["purchase"]["available"],
        true
    );
    let (st, v) = post(&ts, &ana.0, "/api/me/bot/purchase", json!({})).await;
    assert_eq!(st, 200, "{v}");
}

#[tokio::test]
async fn an_instance_without_a_provider_sells_nothing() {
    let (ts, ana, _) = shop(None).await;
    assert_eq!(
        get(&ts, &ana.0, "/api/me/bot").await["purchase"]["available"],
        false
    );
    for (path, body) in [
        ("/api/me/bot/purchase", json!({})),
        ("/api/me/bot/purchase/confirm", json!({"id": "x"})),
    ] {
        let (st, v) = post(&ts, &ana.0, path, body).await;
        assert_eq!(
            (st, v["error"]["code"].as_str()),
            (503, Some("payments_not_configured"))
        );
    }
}

// The provider's signed webhook (`clax_server::routes::bot::stripe_webhook`).

fn whsec() -> String {
    ["whsec", "for", "tests"].join("_")
}

/// The event for checkout `id`, of an order `person` has here.
fn event(ts: &TestServer, person: &str, id: &str, paid: bool, kind: &str) -> String {
    let order = ts.store.order_for(clax_store::orders::NewOrder {
        person,
        provider: "stripe",
        credits_milli: 1_000_000,
        amount_minor: 1000,
        currency: "usd",
        label: id,
    });
    let order = order.unwrap().id;
    json!({"id": format!("evt_{id}"), "object": "event", "type": kind, "data": {"object": {
        "id": id, "object": "checkout.session", "livemode": false,
        "client_reference_id": person,
        "payment_status": if paid { "paid" } else { "unpaid" },
        "amount_total": 1000, "currency": "usd",
        "metadata": {"credits_milli": "1000000", "order": order}}}})
    .to_string()
}

async fn hook(ts: &TestServer, header: Option<String>, body: &str) -> (u16, Value) {
    let mut r = ts
        .client
        .post(format!("{}/_clax/stripe/webhook", ts.base))
        .body(body.to_string());
    if let Some(h) = header {
        r = r.header("stripe-signature", h);
    }
    json_of(r.send().await.unwrap()).await
}

fn signed(ts: &TestServer, at_offset: i64, body: &str) -> String {
    let t = ts.store.now_utc().timestamp() + at_offset;
    format!(
        "t={t},v1={}",
        clax_http::stripe_webhook::sign(&whsec(), t, body)
    )
}

async fn webhook_shop() -> (TestServer, (String, String)) {
    let ts = TestServer::spawn_with(|s| {
        Arc::get_mut(&mut s.bot).unwrap().webhook_secret = Some(whsec());
    })
    .await;
    let ana = ts.person("Ana").await;
    may_buy(&ts, &ana.public_id);
    (ts, (ana.cookie, ana.public_id))
}

#[tokio::test]
async fn a_signed_paid_event_records_the_purchase_once() {
    let (ts, ana) = webhook_shop().await;
    let body = event(
        &ts,
        &ana.1,
        "cs_test_w1",
        true,
        "checkout.session.completed",
    );
    let (st, v) = hook(&ts, Some(signed(&ts, 0, &body)), &body).await;
    assert_eq!((st, &v["recorded"]), (200, &json!(true)), "{v}");
    // Stripe delivers again: nothing more is granted.
    let (st, v) = hook(&ts, Some(signed(&ts, 1, &body)), &body).await;
    assert_eq!((st, &v["recorded"]), (200, &json!(false)), "{v}");
    assert_eq!(
        get(&ts, &ana.0, "/api/me/bot").await["week"]["purchased_milli"],
        1_000_000
    );
}

/// Each delivery is one event, of one checkout. One refused is not kept:
/// sent again once its order is here, it records its purchase.
#[tokio::test]
async fn an_event_is_one_checkouts_and_a_refused_one_may_come_again() {
    let (ts, ana) = webhook_shop().await;
    let of = |id: &str| -> Value {
        let body = event(&ts, &ana.1, id, true, "checkout.session.completed");
        serde_json::from_str(&body).unwrap()
    };
    let send = async |v: &Value| {
        let body = v.to_string();
        let (st, v) = hook(&ts, Some(signed(&ts, 0, &body)), &body).await;
        (
            st,
            v["recorded"].as_bool(),
            v["error"]["code"].as_str().map(String::from),
        )
    };
    let refused = |code: &str| (400, None, Some(code.to_string()));
    let first = of("cs_test_e1");

    // Without an ID, or with an empty one, it is no event.
    for id in [Value::Null, json!("")] {
        let mut v = first.clone();
        v["id"] = id;
        assert_eq!(send(&v).await, refused("bad_event"));
    }
    // Refused, and not kept: the same event is then taken.
    let mut wrong = first.clone();
    wrong["data"]["object"]["amount_total"] = json!(1);
    assert_eq!(send(&wrong).await, refused("order_mismatch"));
    assert_eq!(send(&first).await, (200, Some(true), None));
    // Another event of the same payment grants nothing more.
    let mut again = first.clone();
    again["id"] = json!("evt_other");
    assert_eq!(send(&again).await, (200, Some(false), None));
    // An event recorded for one checkout is not another's.
    let mut other = of("cs_test_e2");
    other["id"] = first["id"].clone();
    assert_eq!(send(&other).await, refused("event_mismatch"));
    assert_eq!(
        get(&ts, &ana.0, "/api/me/bot").await["week"]["purchased_milli"],
        1_000_000
    );
}

/// A hosted instance refuses a browser's write from elsewhere; the
/// provider's carries no `Origin` and no session.
#[tokio::test]
async fn a_hosted_instance_takes_the_signed_event_without_an_origin() {
    let clock = Arc::new(clax_core::working::ManualClock::at("2026-12-02T10:00:00Z"));
    let ts = TestServer::spawn_hosted_with(clock, Some("setup-secret-for-tests"), |s| {
        Arc::get_mut(&mut s.bot).unwrap().webhook_secret = Some(whsec());
    })
    .await;
    // `person` names the viewer through the gate, which wants an origin.
    let ana = ts.viewer(None).await;
    rusqlite::Connection::open(ts.home.db_path())
        .unwrap()
        .execute(
            "UPDATE viewers SET person = 1, display_name = 'Ana' WHERE public_id = ?1",
            [&ana.public_id],
        )
        .unwrap();
    let body = event(
        &ts,
        &ana.public_id,
        "cs_test_h1",
        true,
        "checkout.session.completed",
    );
    let (st, v) = hook(&ts, None, &body).await;
    assert_eq!(
        (st, v["error"]["code"].as_str()),
        (400, Some("bad_signature"))
    );
    let (st, v) = hook(&ts, Some(signed(&ts, 0, &body)), &body).await;
    assert_eq!((st, &v["recorded"]), (200, &json!(true)), "{v}");
}

/// The owner, an admin and a member each buy for themselves, recorded as
/// `credits.purchase`; an agent, a stranger and no one at all do not.
#[tokio::test]
async fn people_buy_for_themselves_and_nobody_else_buys() {
    let (ts, ana, sam) = shop(Some(Arc::new(FakePayments::paying()))).await;
    ts.store
        .set_admin(&clax_core::audit::AuditCtx::DAEMON, &ana.1, true)
        .unwrap();
    let send = |path: &str, body: Value| {
        ts.client
            .post(format!("{}/api/me/bot/purchase{path}", ts.base))
            .json(&body)
    };
    for path in ["", "/confirm"] {
        let body = || json!({"id": "x"});
        let (st, v) = json_of(
            ts.authed(send(path, body()))
                .header("x-clax-channel", "agent")
                .send()
                .await
                .unwrap(),
        )
        .await;
        assert_eq!(
            (st, v["error"]["code"].as_str()),
            (403, Some("not_for_agents")),
            "{path}"
        );
        for cookie in [None, Some("clax_viewer=no-such-viewer")] {
            let mut r = send(path, body());
            if let Some(c) = cookie {
                r = r.header("cookie", c);
            }
            let st = r.send().await.unwrap().status().as_u16();
            assert!(st == 401 || st == 403, "{path} {cookie:?}: {st}");
        }
    }
    let buyers = [
        ts.owner_cookie(),
        format!("clax_viewer={}", ana.0),
        format!("clax_viewer={}", sam.0),
    ];
    for cookie in &buyers {
        let r = send("", json!({})).header("cookie", cookie);
        let (st, v) = json_of(r.send().await.unwrap()).await;
        assert_eq!(st, 200, "{v}");
        let r = send("/confirm", json!({"id": id_of(&v)})).header("cookie", cookie);
        let (st, v) = json_of(r.send().await.unwrap()).await;
        assert_eq!(
            (st, &v["week"]["purchased_milli"]),
            (200, &json!(1_000_000)),
            "{v}"
        );
    }
    let recorded: Vec<Value> = ts
        .store
        .events_after(0, 10_000)
        .unwrap()
        .into_iter()
        .filter(|e| e.kind == "credits.purchase")
        .map(|e| serde_json::from_str(&e.body).unwrap())
        .collect();
    assert_eq!(recorded.len(), buyers.len(), "{recorded:?}");
    assert!(recorded.iter().any(|b| b["person"] == json!(ana.1)
        && b["credits_milli"] == 1_000_000
        && b["provider"] == "fake"));
}

#[tokio::test]
async fn an_unsigned_wrongly_signed_or_replayed_event_grants_nothing() {
    let (ts, ana) = webhook_shop().await;
    let body = event(
        &ts,
        &ana.1,
        "cs_test_w2",
        true,
        "checkout.session.completed",
    );
    let other = event(
        &ts,
        &ana.1,
        "cs_test_w3",
        true,
        "checkout.session.completed",
    );
    let cases = [
        None,
        Some("t=1,v1=00".to_string()),
        // A signature for another body.
        Some(signed(&ts, 0, &other)),
        // Correctly signed, but five minutes and a second old.
        Some(signed(&ts, -301, &body)),
        Some(signed(&ts, 301, &body)),
    ];
    for h in cases {
        let (st, v) = hook(&ts, h.clone(), &body).await;
        assert_eq!(
            (st, v["error"]["code"].as_str()),
            (400, Some("bad_signature")),
            "{h:?}"
        );
    }
    assert_eq!(
        get(&ts, &ana.0, "/api/me/bot").await["week"]["purchased_milli"],
        0
    );
}

#[tokio::test]
async fn an_unpaid_or_unrelated_signed_event_is_acknowledged_and_grants_nothing() {
    let (ts, ana) = webhook_shop().await;
    for body in [
        event(
            &ts,
            &ana.1,
            "cs_test_w4",
            false,
            "checkout.session.completed",
        ),
        event(&ts, &ana.1, "cs_test_w5", true, "charge.refunded"),
    ] {
        let (st, v) = hook(&ts, Some(signed(&ts, 0, &body)), &body).await;
        assert_eq!((st, &v["recorded"]), (200, &json!(false)), "{v}");
    }
    assert_eq!(
        get(&ts, &ana.0, "/api/me/bot").await["week"]["purchased_milli"],
        0
    );
}

#[tokio::test]
async fn without_a_webhook_secret_the_endpoint_is_not_configured() {
    let (ts, ana, _) = shop(None).await;
    let body = event(
        &ts,
        &ana.1,
        "cs_test_w6",
        true,
        "checkout.session.completed",
    );
    let (st, v) = hook(&ts, Some(signed(&ts, 0, &body)), &body).await;
    assert_eq!(
        (st, v["error"]["code"].as_str()),
        (503, Some("payments_not_configured"))
    );
}
