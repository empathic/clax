//! What Clax relies on from a payment provider, and what the purchase
//! routes promise over one: one suite, run against [`FakePayments`] and
//! against [`Stripe`] over an in-memory stand-in ([`Canned`]). That Stripe
//! itself behaves as the stand-in does is not shown here.
//!
//! The rules proved elsewhere: what a signature must be
//! (`clax_http::stripe_webhook`, `api_claxbot_purchase`), that only a
//! test-mode key is taken (`clax_http::payments`).

use clax_http::bot::Payments;
use clax_http::payments::{
    CHECKOUT_ID_TEMPLATE, FakePayments, HttpReply, HttpRequest, HttpSend, NewCheckout,
    PaymentError, Stripe,
};
use clax_testkit::TestServer;
use clax_testkit::remotes::json_of;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};

/// A failure [`Canned`] gives instead of its next answer.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Fault {
    /// No answer, though the call took effect.
    NoAnswer,
    Status(u16),
    /// A session Stripe marks live.
    Live,
    /// A 200 that is no session.
    Garbled,
}

#[derive(Default)]
pub(crate) struct State {
    pub(crate) made: BTreeMap<String, Value>,
    /// The form and the session's ID, by idempotency key.
    pub(crate) kept: HashMap<String, (String, String)>,
    /// The key of each create asked for, answered or not.
    keys: Vec<String>,
    pub(crate) next: Option<Fault>,
}

/// Stripe's two Checkout Session routes, in memory.
#[derive(Clone, Default)]
pub(crate) struct Canned(pub(crate) Arc<Mutex<State>>);

#[async_trait::async_trait]
impl HttpSend for Canned {
    async fn send(&self, req: HttpRequest) -> Result<HttpReply, String> {
        let mut s = self.0.lock().unwrap();
        let fault = s.next.take();
        if let Some(h) = req.headers.iter().find(|h| h.0 == "idempotency-key") {
            s.keys.push(h.1.clone());
        }
        let reply = |status, v: Value| HttpReply {
            status,
            body: v.to_string(),
            request_id: None,
        };
        let refuse = |status, kind: &str| reply(status, json!({"error": {"type": kind}}));
        match fault {
            Some(Fault::Status(n)) => return Ok(refuse(n, "api_error")),
            Some(Fault::Garbled) => return Ok(reply(200, json!({"object": "payment_intent"}))),
            _ => {}
        }
        let mut session = match req.form {
            Some(form) => {
                let key = req.headers.iter().find(|h| h.0 == "idempotency-key");
                let key = key.expect("a create names its key").1.clone();
                let id = format!("cs_test_c{}", s.made.len() + 1);
                let (had, id) = s.kept.entry(key).or_insert((form.clone(), id)).clone();
                if had != form {
                    return Ok(refuse(400, "idempotency_error"));
                }
                let f: HashMap<String, String> = url::form_urlencoded::parse(form.as_bytes())
                    .into_owned()
                    .collect();
                let v = json!({
                    "id": id, "object": "checkout.session", "livemode": false,
                    "url": format!("https://pay.example/{id}"), "payment_status": "unpaid",
                    "client_reference_id": f["client_reference_id"],
                    "amount_total": f["line_items[0][price_data][unit_amount]"]
                        .parse::<i64>().unwrap(),
                    "currency": f["line_items[0][price_data][currency]"],
                    "metadata": {"person": f["metadata[person]"],
                        "credits_milli": f["metadata[credits_milli]"],
                        "order": f["metadata[order]"]},
                });
                s.made.entry(id).or_insert(v).clone()
            }
            None => match s.made.get(req.url.rsplit('/').next().unwrap()) {
                Some(v) => v.clone(),
                None => return Ok(refuse(404, "invalid_request_error")),
            },
        };
        match fault {
            Some(Fault::NoAnswer) => return Err("connection closed".into()),
            Some(Fault::Live) => session["livemode"] = true.into(),
            _ => {}
        }
        Ok(reply(200, session))
    }
}

/// A provider the suite runs against, and how a checkout of it is paid.
pub(crate) struct Under {
    pub(crate) provider: Payments,
    pay: Box<dyn Fn(&str) + Send + Sync>,
}

pub(crate) fn stripe() -> (Under, Canned) {
    let http = Canned::default();
    let key = ["rk", "test", "contract"].join("_");
    let provider = Arc::new(Stripe::test_mode(key, http.clone()).unwrap());
    let at = http.clone();
    let pay = Box::new(move |id: &str| {
        at.0.lock().unwrap().made.get_mut(id).unwrap()["payment_status"] = "paid".into();
    });
    (Under { provider, pay }, http)
}

fn fake() -> Under {
    let provider = Arc::new(FakePayments::new());
    let at = provider.clone();
    let pay = Box::new(move |id: &str| assert!(at.pay(id)));
    Under { provider, pay }
}

fn new_checkout(key: &str) -> NewCheckout {
    NewCheckout {
        person: "u_contract".into(),
        credits_milli: 5_000,
        amount_minor: 250,
        currency: "usd".into(),
        label: "5 credits".into(),
        success_url: format!("https://clax.example/?purchase={CHECKOUT_ID_TEMPLATE}"),
        cancel_url: "https://clax.example/".into(),
        order: key.into(),
    }
}

/// What the adapter alone promises.
async fn a_provider_keeps_its_checkouts(u: Under) {
    let p = &u.provider;
    let new = new_checkout("k1");
    let c = p.create_checkout(&new).await.unwrap();
    assert!(!c.paid && c.url.is_some());
    let carried = |c: &clax_http::payments::Checkout| {
        (
            c.person.clone(),
            c.credits_milli,
            c.amount_minor,
            c.currency.clone(),
        )
    };
    let asked = (
        Some("u_contract".to_string()),
        Some(5_000),
        Some(250),
        Some("usd".to_string()),
    );
    assert_eq!(carried(&c), asked);

    // The same key and request: the same checkout and the same answer.
    assert_eq!(p.create_checkout(&new).await.unwrap(), c);
    // The same key for another amount or person: refused.
    let mut other = new.clone();
    other.amount_minor = 251;
    let e = p.create_checkout(&other).await;
    assert!(matches!(e, Err(PaymentError::Refused { .. })), "{e:?}");
    let mut other = new.clone();
    other.person = "u_another".into();
    let e = p.create_checkout(&other).await;
    assert!(matches!(e, Err(PaymentError::Refused { .. })), "{e:?}");
    // Another key: another checkout.
    let d = p.create_checkout(&new_checkout("k2")).await.unwrap();
    assert_ne!(d.id, c.id);

    // Paid is what the provider says on reading back, for that one only.
    assert!(!p.checkout(&c.id).await.unwrap().paid);
    (u.pay)(&c.id);
    let read = p.checkout(&c.id).await.unwrap();
    assert!(read.paid);
    assert_eq!(carried(&read), asked);
    assert!(!p.checkout(&d.id).await.unwrap().paid);
    let e = p.checkout("cs_test_unknown").await;
    assert!(
        matches!(e, Err(PaymentError::Refused { status: 404, .. })),
        "{e:?}"
    );
}

#[tokio::test]
async fn the_fake_keeps_the_adapters_contract() {
    a_provider_keeps_its_checkouts(fake()).await;
}

#[tokio::test]
async fn stripe_keeps_the_adapters_contract() {
    a_provider_keeps_its_checkouts(stripe().0).await;
}

/// An instance selling through a provider, and two people it sells to.
struct Shop {
    ts: TestServer,
    ana: (String, String),
    sam: (String, String),
}

fn whsec() -> String {
    ["whsec", "for", "contract"].join("_")
}

impl Shop {
    async fn new(provider: Payments) -> Shop {
        let ts = TestServer::spawn_with(move |s| {
            let bot = Arc::get_mut(&mut s.bot).unwrap();
            bot.payments = Some(provider);
            bot.webhook_secret = Some(whsec());
        })
        .await;
        let mut people = Vec::new();
        for name in ["Ana", "Sam"] {
            let p = ts.person(name).await;
            use clax_store::flags::Flag;
            ts.store
                .set_flags(
                    &clax_core::audit::AuditCtx::DAEMON,
                    &p.public_id,
                    &[(Flag::Claxbot, true), (Flag::ClaxbotBuy, true)],
                )
                .unwrap();
            people.push((p.cookie, p.public_id));
        }
        let sam = people.pop().unwrap();
        let ana = people.pop().unwrap();
        Shop { ts, ana, sam }
    }

    async fn post(&self, cookie: &str, path: &str, body: Value) -> (u16, Value) {
        let r = self.ts.client.post(format!("{}{path}", self.ts.base));
        let r = r.header("cookie", format!("clax_viewer={cookie}"));
        json_of(r.json(&body).send().await.unwrap()).await
    }

    async fn start(&self) -> (u16, Value) {
        self.post(&self.ana.0, "/api/me/bot/purchase", json!({}))
            .await
    }

    async fn confirm(&self, cookie: &str, id: &str) -> (u16, Value) {
        let path = "/api/me/bot/purchase/confirm";
        self.post(cookie, path, json!({"id": id})).await
    }

    /// The signed event that says session `v` was paid.
    async fn event(&self, v: &Value) -> (u16, Value) {
        let id = v["id"].as_str().unwrap_or("none");
        let body = json!({"id": format!("evt_{id}"), "object": "event",
            "type": "checkout.session.completed", "data": {"object": v}})
        .to_string();
        let t = self.ts.store.now_utc().timestamp();
        let sig = clax_http::stripe_webhook::sign(&whsec(), t, &body);
        let r = self
            .ts
            .client
            .post(format!("{}/_clax/stripe/webhook", self.ts.base))
            .header("stripe-signature", format!("t={t},v1={sig}"))
            .body(body);
        json_of(r.send().await.unwrap()).await
    }

    async fn bought(&self, who: &(String, String)) -> i64 {
        let r = self.ts.client.get(format!("{}/api/me/bot", self.ts.base));
        let r = r.header("cookie", format!("clax_viewer={}", who.0));
        let (_, v) = json_of(r.send().await.unwrap()).await;
        v["week"]["purchased_milli"].as_i64().unwrap()
    }
}

fn code((st, v): &(u16, Value)) -> (u16, Option<&str>) {
    (*st, v["error"]["code"].as_str())
}

/// What the routes promise over any provider.
async fn a_paid_checkout_credits_its_buyer_once(u: Under) {
    let shop = Shop::new(u.provider.clone()).await;
    let (st, v) = shop.start().await;
    assert_eq!(st, 200, "{v}");
    let id = v["id"].as_str().unwrap();
    let r = shop.confirm(&shop.ana.0, id).await;
    assert_eq!(code(&r), (402, Some("not_paid")));
    let r = shop.confirm(&shop.ana.0, "cs_test_unknown").await;
    assert_eq!(code(&r), (502, Some("payment_provider_error")));
    (u.pay)(id);
    let r = shop.confirm(&shop.sam.0, id).await;
    assert_eq!(code(&r), (403, Some("not_yours")));
    assert_eq!(shop.bought(&shop.ana).await, 0);
    for recorded in [true, false] {
        let (st, v) = shop.confirm(&shop.ana.0, id).await;
        assert_eq!((st, &v["recorded"]), (200, &json!(recorded)), "{v}");
        assert_eq!(shop.bought(&shop.ana).await, 1_000_000);
    }
    assert_eq!(shop.bought(&shop.sam).await, 0);
}

#[tokio::test]
async fn over_the_fake_a_paid_checkout_credits_its_buyer_once() {
    a_paid_checkout_credits_its_buyer_once(fake()).await;
}

#[tokio::test]
async fn over_stripe_a_paid_checkout_credits_its_buyer_once() {
    a_paid_checkout_credits_its_buyer_once(stripe().0).await;
}

#[tokio::test]
async fn no_answer_or_one_not_understood_grants_nothing() {
    let (u, http) = stripe();
    let shop = Shop::new(u.provider.clone()).await;
    let (_, v) = shop.start().await;
    let id = v["id"].as_str().unwrap();
    (u.pay)(id);
    for fault in [
        Fault::NoAnswer,
        Fault::Status(401),
        Fault::Status(402),
        Fault::Status(429),
        Fault::Status(500),
        Fault::Live,
        Fault::Garbled,
    ] {
        http.0.lock().unwrap().next = Some(fault);
        let r = shop.start().await;
        assert_eq!(
            code(&r),
            (502, Some("payment_provider_error")),
            "{fault:?}, starting"
        );
        http.0.lock().unwrap().next = Some(fault);
        let r = shop.confirm(&shop.ana.0, id).await;
        assert_eq!(
            code(&r),
            (502, Some("payment_provider_error")),
            "{fault:?}, confirming"
        );
        assert_eq!(shop.bought(&shop.ana).await, 0, "{fault:?}");
    }
    // Once the provider answers, the payment is not lost.
    let (st, v) = shop.confirm(&shop.ana.0, id).await;
    assert_eq!((st, &v["recorded"]), (200, &json!(true)), "{v}");
}

#[tokio::test]
async fn confirmed_and_told_by_webhook_in_either_order_it_credits_once() {
    for webhook_first in [true, false] {
        let (u, http) = stripe();
        let shop = Shop::new(u.provider.clone()).await;
        let (_, v) = shop.start().await;
        let id = v["id"].as_str().unwrap();
        (u.pay)(id);
        let session = http.0.lock().unwrap().made[id].clone();
        let mut recorded = Vec::new();
        for webhook in [webhook_first, !webhook_first, webhook_first, !webhook_first] {
            let (st, v) = if webhook {
                shop.event(&session).await
            } else {
                shop.confirm(&shop.ana.0, id).await
            };
            assert_eq!(st, 200, "{v}");
            recorded.push(v["recorded"] == true);
        }
        assert_eq!(recorded, [true, false, false, false], "{webhook_first}");
        assert_eq!(shop.bought(&shop.ana).await, 1_000_000);
    }
}

#[tokio::test]
async fn a_recorded_checkout_is_not_anothers_nor_for_other_credits() {
    let (u, http) = stripe();
    let shop = Shop::new(u.provider.clone()).await;
    let (_, v) = shop.start().await;
    let id = v["id"].as_str().unwrap();
    (u.pay)(id);
    let session = http.0.lock().unwrap().made[id].clone();
    assert_eq!(shop.event(&session).await.0, 200);
    let mut sams = session.clone();
    sams["client_reference_id"] = shop.sam.1.clone().into();
    let mut more = session.clone();
    more["metadata"]["credits_milli"] = "9000000".into();
    for v in [sams, more] {
        let r = shop.event(&v).await;
        // The webhook acknowledges a mismatch: Stripe's retry cannot change it.
        assert_eq!(
            (r.0, r.1["refused"].as_str()),
            (200, Some("order_mismatch")),
            "{r:?}"
        );
    }
    assert_eq!(shop.bought(&shop.ana).await, 1_000_000);
    assert_eq!(shop.bought(&shop.sam).await, 0);
}

#[tokio::test]
async fn a_live_event_or_one_without_its_amount_grants_nothing() {
    let (u, http) = stripe();
    let shop = Shop::new(u.provider.clone()).await;
    let (_, v) = shop.start().await;
    let id = v["id"].as_str().unwrap();
    (u.pay)(id);
    let session = http.0.lock().unwrap().made[id].clone();
    for (field, value) in [
        ("livemode", json!(true)),
        ("amount_total", Value::Null),
        ("amount_total", json!(10.5)),
        ("currency", Value::Null),
        ("client_reference_id", json!("u_nobody")),
        ("payment_status", json!("unpaid")),
        ("metadata", json!({"credits_milli": "1000000"})),
        (
            "metadata",
            json!({"credits_milli": "1000000", "order": "ord_none"}),
        ),
    ] {
        let mut v = session.clone();
        v[field] = value;
        let r = shop.event(&v).await;
        assert_eq!(shop.bought(&shop.ana).await, 0, "{field}: {r:?}");
    }
}

#[tokio::test]
async fn a_purchase_posted_twice_makes_one_checkout() {
    let (u, http) = stripe();
    let shop = Shop::new(u.provider.clone()).await;
    shop.start().await;
    shop.start().await;
    assert_eq!(http.0.lock().unwrap().made.len(), 1);
}

#[tokio::test]
async fn another_amount_or_currency_for_a_recorded_checkout_is_refused() {
    let (u, http) = stripe();
    let shop = Shop::new(u.provider.clone()).await;
    let (_, v) = shop.start().await;
    let id = v["id"].as_str().unwrap();
    (u.pay)(id);
    let mut session = http.0.lock().unwrap().made[id].clone();
    assert_eq!(shop.event(&session).await.0, 200);
    session["amount_total"] = 1.into();
    let r = shop.event(&session).await;
    // The webhook acknowledges a mismatch: Stripe's retry cannot change it.
    assert_eq!(
        (r.0, r.1["refused"].as_str()),
        (200, Some("order_mismatch")),
        "{r:?}"
    );
}

#[tokio::test]
async fn an_amount_other_than_the_one_asked_is_refused() {
    let (u, http) = stripe();
    let shop = Shop::new(u.provider.clone()).await;
    let (_, v) = shop.start().await;
    let id = v["id"].as_str().unwrap();
    (u.pay)(id);
    http.0.lock().unwrap().made.get_mut(id).unwrap()["amount_total"] = 1.into();
    let r = shop.confirm(&shop.ana.0, id).await;
    assert_eq!(shop.bought(&shop.ana).await, 0, "{r:?}");
}

#[tokio::test]
async fn after_no_answer_the_same_checkout_is_asked_for_and_after_a_refusal_another() {
    let (u, http) = stripe();
    let shop = Shop::new(u.provider.clone()).await;
    let made = || http.0.lock().unwrap().made.len();
    // The call took effect, but its answer was lost: one checkout.
    http.0.lock().unwrap().next = Some(Fault::NoAnswer);
    assert_eq!(shop.start().await.0, 502);
    let (_, first) = shop.start().await;
    assert_eq!((made(), first["id"].as_str()), (1, Some("cs_test_c1")));
    // Paid and recorded, the next purchase is another; refused, another.
    (u.pay)("cs_test_c1");
    assert_eq!(shop.confirm(&shop.ana.0, "cs_test_c1").await.0, 200);
    http.0.lock().unwrap().next = Some(Fault::Status(500));
    assert_eq!(shop.start().await.0, 502);
    let refused = http.0.lock().unwrap().kept.len();
    let (_, second) = shop.start().await;
    assert_eq!((made(), second["id"].as_str()), (2, Some("cs_test_c2")));
    assert_eq!(http.0.lock().unwrap().kept.len(), refused + 1);
}

/// A rate limit and a request in progress are no answer to the order: it is
/// asked for again under its own key.
#[tokio::test]
async fn after_a_429_or_a_409_the_same_key_is_used() {
    for status in [429, 409] {
        let (u, http) = stripe();
        let shop = Shop::new(u.provider.clone()).await;
        http.0.lock().unwrap().next = Some(Fault::Status(status));
        assert_eq!(shop.start().await.0, 502);
        assert_eq!(shop.start().await.0, 200);
        let keys = http.0.lock().unwrap().keys.clone();
        assert!(keys.len() == 2 && keys[0] == keys[1], "{status}: {keys:?}");
    }
}
