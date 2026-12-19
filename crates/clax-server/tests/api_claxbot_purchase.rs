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

/// A hosted daemon serving the bundled documents, with the purchase terms
/// on or off, its owner signed in and allowed to buy: the owner's
/// `POST /api/me/bot/purchase`.
async fn hosted_purchase(purchase_terms: bool) -> (u16, Value) {
    let (ts, buy, _) = hosted_owner(move |h| h.with_purchase_terms(purchase_terms)).await;
    let r = buy(&ts).await;
    drop(ts);
    r
}

/// A hosted daemon on the fake provider serving the bundled documents,
/// set by `adjust`, its owner signed in and allowed to buy; the owner's
/// `POST /api/me/bot/purchase`; and the daemon's clock.
async fn hosted_owner(
    adjust: impl FnOnce(clax_http::hosted::Hosted) -> clax_http::hosted::Hosted + Send + 'static,
) -> (
    TestServer,
    impl Fn(&TestServer) -> std::pin::Pin<Box<dyn std::future::Future<Output = (u16, Value)> + Send>>,
    Arc<clax_core::working::ManualClock>,
) {
    let clock = Arc::new(clax_core::working::ManualClock::at("2026-12-02T10:00:00Z"));
    let time = clock.clone();
    let fake = Arc::new(FakePayments::new());
    let ts = TestServer::spawn_hosted_with(clock, Some("setup-secret-for-tests"), |s| {
        Arc::get_mut(&mut s.bot).unwrap().payments = Some(fake);
        s.hosted = s.hosted.take().map(|h| {
            Arc::new(adjust(
                Arc::try_unwrap(h)
                    .expect("hosted is not shared yet")
                    .with_legal(Some(clax_core::config::Legal::Bundled)),
            ))
        });
    })
    .await;
    let host = format!("localhost:{}", ts.addr.port());
    let origin = format!("http://{host}");
    let res = ts
        .client
        .post(format!("{}/api/hosted/setup", ts.base))
        .header("host", &host)
        .header("origin", &origin)
        .json(&json!({"secret": "setup-secret-for-tests", "name": "Ada"}))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    let cookie = res.headers()["set-cookie"]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();
    // Setup signs in the owner, whose person key is `OWNER`.
    may_buy(&ts, clax_store::roles::OWNER);
    let buy = move |ts: &TestServer| {
        let r = ts
            .client
            .post(format!("{}/api/me/bot/purchase", ts.base))
            .header("host", &host)
            .header("origin", &origin)
            .header("cookie", &cookie)
            .json(&json!({}));
        Box::pin(async move { json_of(r.send().await.unwrap()).await })
            as std::pin::Pin<Box<dyn std::future::Future<Output = (u16, Value)> + Send>>
    };
    (ts, buy, time)
}

/// Each click's outcome, as (status, error code or "started"), counted.
async fn clicks(
    ts: &TestServer,
    buy: &impl Fn(
        &TestServer,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = (u16, Value)> + Send>>,
    n: u32,
    between: impl Fn(),
) -> Vec<((u16, String), u32)> {
    let mut seen = std::collections::BTreeMap::<(u16, String), u32>::new();
    for _ in 0..n {
        let (st, v) = buy(ts).await;
        let code = v["error"]["code"].as_str().unwrap_or("started").to_string();
        *seen.entry((st, code)).or_default() += 1;
        between();
    }
    seen.into_iter().collect()
}

/// 100 clicks in a row by one person on a hosted daemon are one checkout:
/// the order is reused, nothing new is counted. New orders, 11 minutes
/// apart, start 3 in the hour; the rest are refused 429
/// `checkout_limited` before any order is written. Paused, none starts
/// (503 `checkout_paused`).
#[tokio::test]
async fn a_hosted_daemon_limits_checkouts_and_its_kill_switch_refuses_them() {
    let (ts, buy, _) = hosted_owner(|h| h.with_purchase_terms(true)).await;
    assert_eq!(
        clicks(&ts, &buy, 100, || ()).await,
        vec![((200, "started".to_string()), 100)]
    );
    assert_eq!(ts.store.recent_orders(1000).unwrap().len(), 1);
    drop(ts);

    let (ts, buy, clock) = hosted_owner(|h| h.with_purchase_terms(true)).await;
    assert_eq!(
        clicks(&ts, &buy, 5, || clock.advance(11 * 60)).await,
        vec![
            ((200, "started".to_string()), 3),
            ((429, "checkout_limited".to_string()), 2)
        ]
    );
    assert_eq!(ts.store.recent_orders(1000).unwrap().len(), 3);
    drop(ts);

    let (ts, buy, _) =
        hosted_owner(|h| h.with_purchase_terms(true).with_checkout_paused(true)).await;
    let (st, v) = buy(&ts).await;
    assert_eq!(
        (st, v["error"]["code"].as_str()),
        (503, Some("checkout_paused")),
        "{v}"
    );
    assert_eq!(ts.store.recent_orders(1000).unwrap().len(), 0);
}

/// The overall ceiling counts the store's orders of the last hour: at it,
/// the kill switch trips and every new checkout is refused 503, also after
/// the hour has passed, until the daemon restarts.
#[tokio::test]
async fn a_hosted_daemon_at_its_ceiling_trips_the_kill_switch() {
    let limits = clax_core::config::CheckoutLimits {
        per_person: 100,
        per_address: 100,
        overall: 5,
    };
    let (ts, buy, clock) =
        hosted_owner(move |h| h.with_purchase_terms(true).with_checkout_limits(limits)).await;
    assert_eq!(
        clicks(&ts, &buy, 7, || clock.advance(11 * 60)).await,
        vec![
            ((200, "started".to_string()), 5),
            ((503, "checkout_paused".to_string()), 2)
        ]
    );
    clock.advance(2 * 3600);
    let (st, v) = buy(&ts).await;
    assert_eq!(
        (st, v["error"]["code"].as_str()),
        (503, Some("checkout_paused")),
        "{v}"
    );
    assert_eq!(ts.store.recent_orders(1000).unwrap().len(), 5);
}

/// A hosted daemon sells nothing until it publishes its purchase terms;
/// with them published, the checkout starts.
#[tokio::test]
async fn a_hosted_daemon_sells_only_with_its_purchase_terms_published() {
    let (st, v) = hosted_purchase(false).await;
    assert_eq!(
        (st, v["error"]["code"].as_str()),
        (503, Some("purchase_terms_off")),
        "{v}"
    );
    let (st, v) = hosted_purchase(true).await;
    assert_eq!(st, 200, "{v}");
    assert!(v["url"].is_string(), "{v}");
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

#[tokio::test]
async fn a_signed_live_mode_event_is_refused_and_grants_nothing() {
    let (ts, ana) = webhook_shop().await;
    let mut v: Value = serde_json::from_str(&event(
        &ts,
        &ana.1,
        "cs_test_live",
        true,
        "checkout.session.completed",
    ))
    .unwrap();
    v["data"]["object"]["livemode"] = json!(true);
    let body = v.to_string();
    let (st, r) = hook(&ts, Some(signed(&ts, 0, &body)), &body).await;
    assert_eq!(
        (st, r),
        (200, json!({"recorded": false, "refused": "bad_event"}))
    );
    assert_eq!(
        get(&ts, &ana.0, "/api/me/bot").await["week"]["purchased_milli"],
        0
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
        let body = v.to_string();
        let (st, r) = hook(&ts, Some(signed(&ts, 0, &body)), &body).await;
        assert_eq!(
            (st, r),
            (200, json!({"recorded": false, "refused": "bad_event"}))
        );
    }
    // Refused, and not kept: the same event is then taken. A mismatch is
    // acknowledged with 200, since Stripe's retry cannot change it, and
    // kept as a refusal for the owner, once however often it comes.
    let mut wrong = first.clone();
    wrong["data"]["object"]["amount_total"] = json!(1);
    assert_eq!(send(&wrong).await, (200, Some(false), None));
    assert_eq!(send(&wrong).await, (200, Some(false), None));
    let kept = ts.store.recent_payment_refusals(10).unwrap();
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].event_id, first["id"].as_str().unwrap());
    assert_eq!(
        (kept[0].code.as_str(), kept[0].amount_minor),
        ("order_mismatch", 1)
    );
    assert_eq!(kept[0].person, ana.1);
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

/// Stripe sends every checkout on its account to every endpoint: a paid
/// one that is not an order here (another instance's, a Payment Link's)
/// is acknowledged with 200 and grants nothing, so Stripe neither retries
/// it nor disables the endpoint.
#[tokio::test]
async fn a_paid_checkout_that_is_not_an_order_here_is_acknowledged() {
    let (ts, ana) = webhook_shop().await;
    let first: Value = serde_json::from_str(&event(
        &ts,
        &ana.1,
        "cs_test_n1",
        true,
        "checkout.session.completed",
    ))
    .unwrap();
    let mut unknown = first.clone();
    unknown["data"]["object"]["metadata"]["order"] = json!("ord_of_another_instance");
    let mut no_order = first.clone();
    no_order["data"]["object"]["metadata"] = json!({});
    let mut no_metadata = first.clone();
    no_metadata["data"]["object"]
        .as_object_mut()
        .unwrap()
        .remove("metadata");
    for v in [unknown, no_order, no_metadata] {
        let body = v.to_string();
        let (st, r) = hook(&ts, Some(signed(&ts, 0, &body)), &body).await;
        assert_eq!(
            (st, &r),
            (200, &json!({"recorded": false, "ignored": true})),
            "{v}"
        );
    }
    // Not this instance's: nothing is kept for its owner.
    assert!(ts.store.recent_payment_refusals(10).unwrap().is_empty());
    let mut mismatch = first.clone();
    mismatch["data"]["object"]["currency"] = json!("eur");
    let body = mismatch.to_string();
    let (st, r) = hook(&ts, Some(signed(&ts, 0, &body)), &body).await;
    assert_eq!(
        (st, &r),
        (
            200,
            &json!({"recorded": false, "refused": "order_mismatch"})
        )
    );
    assert_eq!(
        get(&ts, &ana.0, "/api/me/bot").await["week"]["purchased_milli"],
        0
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
        event(&ts, &ana.1, "cs_test_w5", true, "charge.dispute.created"),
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

/// A hosted daemon whose webhook takes back a refunded order's credits
/// only with `take_back` (`[hosted] refund_take_back`), and Ana's order
/// on it, paid through a signed event: the server, Ana and the order.
async fn refund_shop(take_back: bool) -> (TestServer, String, String) {
    refund_shop_with(take_back, None).await
}

/// [`refund_shop`], with `provider` to read PaymentIntents from.
async fn refund_shop_with(
    take_back: bool,
    provider: Option<Arc<FakePayments>>,
) -> (TestServer, String, String) {
    let clock = Arc::new(clax_core::working::ManualClock::at("2026-12-02T10:00:00Z"));
    let ts = TestServer::spawn_hosted_with(clock, Some("setup-secret-for-tests"), move |s| {
        Arc::get_mut(&mut s.bot).unwrap().webhook_secret = Some(whsec());
        if let Some(p) = provider {
            Arc::get_mut(&mut s.bot).unwrap().payments = Some(p);
        }
        s.hosted = s.hosted.take().map(|h| {
            Arc::new(
                Arc::try_unwrap(h)
                    .expect("hosted is not shared yet")
                    .with_refund_take_back(take_back),
            )
        });
    })
    .await;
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
        "cs_test_r1",
        true,
        "checkout.session.completed",
    );
    let (st, v) = hook(&ts, Some(signed(&ts, 0, &body)), &body).await;
    assert_eq!((st, &v["recorded"]), (200, &json!(true)), "{v}");
    let paid: Value = serde_json::from_str(&body).unwrap();
    let order = paid["data"]["object"]["metadata"]["order"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(bought(&ts, &ana.public_id), 1_000_000);
    (ts, ana.public_id, order)
}

/// What is left of `person`'s purchased credits, refunds included.
fn bought(ts: &TestServer, person: &str) -> i64 {
    ts.store.week_usage_now(person).unwrap().purchased_milli
}

/// Event `id`, a `charge.refunded` of the charge for `order`, refunded in
/// full or in part, its metadata naming the order and `person` as the
/// checkout's PaymentIntent does.
fn refund(id: &str, order: Option<&str>, person: &str, full: bool) -> String {
    refund_of(id, order, person, if full { 1000 } else { 400 })
}

/// [`refund`], `refunded` of the charge's 1000 refunded so far in all.
fn refund_of(id: &str, order: Option<&str>, person: &str, refunded: i64) -> String {
    let full = refunded == 1000;
    let metadata = match order {
        Some(o) => json!({"order": o, "person": person}),
        None => json!({}),
    };
    json!({"id": id, "object": "event", "type": "charge.refunded", "data": {"object": {
        "id": "ch_test_r1", "object": "charge", "livemode": false,
        "refunded": full, "amount": 1000, "amount_refunded": refunded,
        "metadata": metadata}}})
    .to_string()
}

async fn send(ts: &TestServer, body: &str) -> (u16, Value) {
    hook(ts, Some(signed(ts, 0, body)), body).await
}

/// A full refund takes back the order's credits, once: the event
/// delivered again, or another event for the same order, changes nothing.
#[tokio::test]
async fn a_full_refund_takes_back_the_orders_credits_once() {
    let (ts, ana, order) = refund_shop(true).await;
    let body = refund("evt_re1", Some(&order), &ana, true);
    assert_eq!(
        send(&ts, &body).await,
        (
            200,
            json!({"recorded": true, "refunded": {"clawed_back_milli": 1_000_000, "shortfall_milli": 0}})
        )
    );
    assert_eq!(bought(&ts, &ana), 0);
    let ignored = (200, json!({"recorded": false, "ignored": true}));
    assert_eq!(send(&ts, &body).await, ignored);
    assert_eq!(
        send(&ts, &refund("evt_re2", Some(&order), &ana, true)).await,
        ignored
    );
    assert_eq!(bought(&ts, &ana), 0);
}

/// Credits spent before the refund are not recovered: the refund takes
/// back what is left, the balance stops at zero, and the spent part is
/// the shortfall.
#[tokio::test]
async fn a_refund_takes_back_only_what_is_left_of_spent_credits() {
    let (ts, ana, order) = refund_shop(true).await;
    // Charging usage is the store's own; an adjustment draws the purchased
    // balance down the same way.
    ts.store
        .admin_adjust_credits(&clax_core::audit::AuditCtx::DAEMON, &ana, -400_000, "spent")
        .unwrap();
    assert_eq!(bought(&ts, &ana), 600_000);
    let body = refund("evt_re3", Some(&order), &ana, true);
    assert_eq!(
        send(&ts, &body).await,
        (
            200,
            json!({"recorded": true, "refunded": {"clawed_back_milli": 600_000, "shortfall_milli": 400_000}})
        )
    );
    assert_eq!(bought(&ts, &ana), 0);
}

/// A partial refund takes back its share; a full refund after it takes
/// the rest, not the whole order again; replays take nothing.
#[tokio::test]
async fn a_partial_then_full_refund_takes_the_orders_credits_once() {
    let (ts, ana, order) = refund_shop(true).await;
    let took = |m: i64| {
        (
            200,
            json!({"recorded": true, "refunded": {"clawed_back_milli": m, "shortfall_milli": 0}}),
        )
    };
    let ignored = (200, json!({"recorded": false, "ignored": true}));
    let partial = refund_of("evt_re4", Some(&order), &ana, 400);
    assert_eq!(send(&ts, &partial).await, took(400_000));
    assert_eq!(bought(&ts, &ana), 600_000);
    assert_eq!(send(&ts, &partial).await, ignored);
    let full = refund_of("evt_re5", Some(&order), &ana, 1000);
    assert_eq!(send(&ts, &full).await, took(600_000));
    assert_eq!(send(&ts, &full).await, ignored);
    assert_eq!(bought(&ts, &ana), 0);
}

/// Two partial refunds take their shares; the earlier event delivered
/// after the later one takes nothing.
#[tokio::test]
async fn two_partial_refunds_take_their_shares_once() {
    let (ts, ana, order) = refund_shop(true).await;
    let first = refund_of("evt_re6", Some(&order), &ana, 250);
    let second = refund_of("evt_re7", Some(&order), &ana, 600);
    assert_eq!(send(&ts, &first).await.1["recorded"], true);
    assert_eq!(bought(&ts, &ana), 750_000);
    assert_eq!(send(&ts, &second).await.1["recorded"], true);
    assert_eq!(bought(&ts, &ana), 400_000);
    assert_eq!(
        send(&ts, &first).await,
        (200, json!({"recorded": false, "ignored": true}))
    );
    assert_eq!(bought(&ts, &ana), 400_000);
}

/// A refunded charge that names no order here (another instance's, a
/// Payment Link's) is ignored; one whose order is another person's is
/// refused. Neither moves credits.
#[tokio::test]
async fn a_refund_of_no_order_here_is_ignored() {
    let (ts, ana, order) = refund_shop(true).await;
    let ignored = (200, json!({"recorded": false, "ignored": true}));
    assert_eq!(
        send(&ts, &refund("evt_re5", None, &ana, true)).await,
        ignored
    );
    assert_eq!(
        send(
            &ts,
            &refund("evt_re6", Some("ord_of_another_instance"), &ana, true)
        )
        .await,
        ignored
    );
    assert_eq!(
        send(
            &ts,
            &refund("evt_re7", Some(&order), "p_someone_else", true)
        )
        .await,
        (200, json!({"recorded": false, "refused": "order_mismatch"}))
    );
    assert_eq!(bought(&ts, &ana), 1_000_000);
}

/// A refund that arrives before its order's payment is recorded (Stripe
/// does not promise event order) is answered 409 so Stripe retries it, and
/// the retry after the payment takes the credits back.
#[tokio::test]
async fn a_refund_before_its_payment_is_retried_not_lost() {
    let (ts, ana, _) = refund_shop(true).await;
    let paid = event(&ts, &ana, "cs_test_r2", true, "checkout.session.completed");
    let order =
        serde_json::from_str::<Value>(&paid).unwrap()["data"]["object"]["metadata"]["order"]
            .as_str()
            .unwrap()
            .to_string();
    let early = refund("evt_re_early", Some(&order), &ana, true);
    let (st, v) = send(&ts, &early).await;
    assert_eq!(
        (st, v["error"]["code"].as_str()),
        (409, Some("refund_before_payment")),
        "{v}"
    );
    assert_eq!(bought(&ts, &ana), 1_000_000);
    let (st, v) = hook(&ts, Some(signed(&ts, 0, &paid)), &paid).await;
    assert_eq!((st, &v["recorded"]), (200, &json!(true)), "{v}");
    assert_eq!(bought(&ts, &ana), 2_000_000);
    assert_eq!(
        send(&ts, &early).await,
        (
            200,
            json!({"recorded": true, "refunded": {"clawed_back_milli": 1_000_000, "shortfall_milli": 0}})
        )
    );
    assert_eq!(bought(&ts, &ana), 1_000_000);
}

/// The owner settles a payment refused for not matching its order by
/// refunding it: that refund is answered 200 (no retry can change it) and
/// moves nothing, though the order was never paid.
#[tokio::test]
async fn a_refund_of_a_refused_payment_is_acknowledged_not_retried() {
    let (ts, ana, _) = refund_shop(true).await;
    let paid = event(&ts, &ana, "cs_test_r3", true, "checkout.session.completed");
    let mut wrong: Value = serde_json::from_str(&paid).unwrap();
    wrong["data"]["object"]["amount_total"] = json!(1);
    let wrong = wrong.to_string();
    let (st, v) = hook(&ts, Some(signed(&ts, 0, &wrong)), &wrong).await;
    assert_eq!((st, &v["recorded"]), (200, &json!(false)), "{v}");
    assert_eq!(ts.store.recent_payment_refusals(10).unwrap().len(), 1);
    let order =
        serde_json::from_str::<Value>(&paid).unwrap()["data"]["object"]["metadata"]["order"]
            .as_str()
            .unwrap()
            .to_string();
    assert_eq!(
        send(&ts, &refund("evt_re_settle", Some(&order), &ana, true)).await,
        (200, json!({"recorded": false, "refused": "not_paid"}))
    );
    assert_eq!(bought(&ts, &ana), 1_000_000);
}

/// A refunded charge that names an order here but not its person is
/// refused: every checkout's PaymentIntent names both.
#[tokio::test]
async fn a_refund_naming_the_order_without_its_person_is_refused() {
    let (ts, ana, order) = refund_shop(true).await;
    let body = json!({"id": "evt_re_noperson", "object": "event", "type": "charge.refunded",
        "data": {"object": {"id": "ch_test_r1", "object": "charge", "livemode": false,
        "refunded": true, "amount": 1000, "amount_refunded": 1000,
        "metadata": {"order": order}}}})
    .to_string();
    assert_eq!(
        send(&ts, &body).await,
        (200, json!({"recorded": false, "refused": "order_mismatch"}))
    );
    assert_eq!(bought(&ts, &ana), 1_000_000);
}

/// A dispute and an early fraud warning are kept once each, against the
/// order when the event names one here, and listed for the owner; neither
/// moves credits.
#[tokio::test]
async fn disputes_and_early_fraud_warnings_are_kept_and_move_no_credits() {
    let fake = Arc::new(FakePayments::new());
    let (ts, ana, order) = refund_shop_with(true, Some(fake.clone())).await;
    // As Stripe sends it: the dispute names its PaymentIntent, whose
    // metadata names the order; the dispute's own metadata is empty.
    fake.intent("pi_1", Some(&order));
    fake.intent("pi_bare", None);
    let dispute = json!({"id": "evt_dp1", "object": "event", "type": "charge.dispute.created",
        "data": {"object": {"id": "dp_1", "object": "dispute", "livemode": false,
        "amount": 1000, "currency": "usd", "charge": "ch_test_r1", "payment_intent": "pi_1",
        "reason": "fraudulent", "status": "needs_response", "metadata": {},
        "evidence_details": {"due_by": 1767225600}}}})
    .to_string();
    assert_eq!(
        send(&ts, &dispute).await,
        (
            200,
            json!({"recorded": true, "alert": "charge.dispute.created"})
        )
    );
    assert_eq!(
        send(&ts, &dispute).await,
        (200, json!({"recorded": false, "ignored": true}))
    );
    let warning = json!({"id": "evt_efw1", "object": "event",
        "type": "radar.early_fraud_warning.created",
        "data": {"object": {"id": "issfr_1", "object": "radar.early_fraud_warning",
        "livemode": false, "actionable": true, "charge": "ch_elsewhere",
        "fraud_type": "made_with_stolen_card", "created": 1}}})
    .to_string();
    assert_eq!(
        send(&ts, &warning).await,
        (
            200,
            json!({"recorded": true, "alert": "radar.early_fraud_warning.created"})
        )
    );
    for (id, pi) in [("evt_efw2", "pi_bare"), ("evt_efw3", "pi_gone")] {
        let w = json!({"id": id, "object": "event",
            "type": "radar.early_fraud_warning.created",
            "data": {"object": {"id": format!("issfr_{id}"), "object": "radar.early_fraud_warning",
            "livemode": false, "actionable": true, "charge": "ch_other", "payment_intent": pi,
            "fraud_type": "made_with_stolen_card", "created": 1}}})
        .to_string();
        assert_eq!(send(&ts, &w).await.0, 200);
    }
    let kept = ts.store.recent_payment_alerts(10).unwrap();
    assert_eq!(kept.len(), 4);
    let note = |id: &str| {
        let a = kept.iter().find(|a| a.event_id == id).unwrap();
        (a.order_id.clone(), a.order_note.clone())
    };
    assert_eq!(
        note("evt_efw1"),
        (None, Some("the event names no PaymentIntent".into()))
    );
    assert_eq!(
        note("evt_efw2"),
        (None, Some("its PaymentIntent names no order".into()))
    );
    assert_eq!(
        note("evt_efw3"),
        (None, Some("its PaymentIntent could not be read".into()))
    );
    let d = kept.iter().find(|a| a.event_id == "evt_dp1").unwrap();
    assert_eq!(
        (
            d.order_id.as_deref(),
            d.person.as_deref(),
            d.due_by.as_deref()
        ),
        (
            Some(order.as_str()),
            Some(ana.as_str()),
            Some("2026-01-01T00:00:00Z")
        )
    );
    assert_eq!(bought(&ts, &ana), 1_000_000);
}

/// With take-back off, the hosted default, a full refund of a paid order
/// moves no credits; the owner adjusts them by hand.
#[tokio::test]
async fn with_take_back_off_a_full_refund_moves_no_credits() {
    let (ts, ana, order) = refund_shop(false).await;
    let body = refund("evt_re8", Some(&order), &ana, true);
    let off = (
        200,
        json!({"recorded": false, "ignored": true, "take_back": "off"}),
    );
    assert_eq!(send(&ts, &body).await, off);
    assert_eq!(send(&ts, &body).await, off);
    assert_eq!(bought(&ts, &ana), 1_000_000);
}
