//! Several packs sold side by side: the buy page names one, the checkout
//! charges that pack's price, and confirming grants that pack's credits,
//! taken from the order, never from the client. Asked in process, over the
//! in-memory stand-in for Stripe.

use crate::api_claxbot_pay_states::instance;
use crate::api_claxbot_payment_contract::stripe;
use crate::common::Browser;
use clax_http::bot::{Bot, Pack};
use clax_store::roles::OWNER;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::Arc;

fn pack(credits: i64, label: &str) -> Pack {
    Pack {
        id: credits.to_string(),
        credits_milli: credits * 1000,
        amount_minor: credits,
        currency: "usd".into(),
        label: label.into(),
    }
}

fn three() -> Vec<Pack> {
    vec![
        pack(1000, "1,000 ClaxBot credits"),
        pack(5000, "5,000 ClaxBot credits"),
        pack(10000, "10,000 ClaxBot credits"),
    ]
}

async fn buy(owner: &Browser, body: Value) -> (u16, Value) {
    owner.api("POST", "/api/me/bot/purchase", Some(body)).await
}

#[tokio::test]
async fn the_chosen_pack_is_charged_and_granted() {
    let (_home, core, st, clock, mut state) = instance().await;
    let (under, http) = stripe();
    state.bot = Arc::new(Bot {
        payments: Some(under.provider.clone()),
        packs: three(),
        ..Default::default()
    });
    let owner = Browser::owner(&state);

    // The page is told every pack, in order, with its id.
    let (status, me) = owner.api("GET", "/api/me/bot", None).await;
    assert_eq!(status, 200);
    let listed: Vec<(String, i64, i64, String)> = me["purchase"]["packs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| {
            (
                p["id"].as_str().unwrap().into(),
                p["credits_milli"].as_i64().unwrap(),
                p["amount_minor"].as_i64().unwrap(),
                p["label"].as_str().unwrap().into(),
            )
        })
        .collect();
    assert_eq!(
        listed,
        [
            (
                "1000".into(),
                1_000_000,
                1000,
                "1,000 ClaxBot credits".into()
            ),
            (
                "5000".into(),
                5_000_000,
                5000,
                "5,000 ClaxBot credits".into()
            ),
            (
                "10000".into(),
                10_000_000,
                10000,
                "10,000 ClaxBot credits".into()
            ),
        ]
    );
    assert!(
        me["purchase"]["packs"]
            .as_array()
            .unwrap()
            .iter()
            .all(|p| p["currency"] == "usd")
    );

    // Choose the 5,000 pack: the checkout charges 50.00, by card only.
    let (status, made) = buy(&owner, json!({"pack": "5000"})).await;
    assert_eq!(status, 200, "{made}");
    let id = made["id"].as_str().unwrap().to_string();
    let form: HashMap<String, String> = {
        let s = http.0.lock().unwrap();
        let (form, _) = s.kept.values().find(|(_, at)| *at == id).unwrap().clone();
        url::form_urlencoded::parse(form.as_bytes())
            .into_owned()
            .collect()
    };
    assert_eq!(form["line_items[0][price_data][unit_amount]"], "5000");
    assert_eq!(form["line_items[0][price_data][currency]"], "usd");
    assert_eq!(
        form["line_items[0][price_data][product_data][name]"],
        "5,000 ClaxBot credits"
    );
    assert_eq!(form["metadata[credits_milli]"], "5000000");
    assert_eq!(form["allowed_payment_method_types[0]"], "card");
    assert!(
        !form
            .keys()
            .any(|k| k.starts_with("allowed_payment_method_types[1"))
    );
    let order = st.order(&form["metadata[order]"]).unwrap().unwrap();
    assert_eq!((order.credits_milli, order.amount_minor), (5_000_000, 5000));

    // Paid and confirmed: 5,000 credits, once.
    http.0.lock().unwrap().made.get_mut(&id).unwrap()["payment_status"] = "paid".into();
    let confirm = |id: String| {
        let owner = owner.clone();
        async move {
            owner
                .api(
                    "POST",
                    "/api/me/bot/purchase/confirm",
                    Some(json!({"id": id})),
                )
                .await
        }
    };
    let (status, v) = confirm(id.clone()).await;
    assert_eq!(status, 200, "{v}");
    assert_eq!(
        (v["recorded"].clone(), v["granted_milli"].clone()),
        (json!(true), json!(5_000_000))
    );
    assert_eq!(st.week_usage_now(OWNER).unwrap().purchased_milli, 5_000_000);
    let (_, v) = confirm(id.clone()).await;
    assert_eq!(
        (v["recorded"].clone(), v["granted_milli"].clone()),
        (json!(false), json!(5_000_000))
    );
    assert_eq!(st.week_usage_now(OWNER).unwrap().purchased_milli, 5_000_000);

    // Then the 10,000 pack: its own checkout at 100.00, adding 10,000.
    clock.advance(1);
    let (status, made) = buy(&owner, json!({"pack": "10000"})).await;
    assert_eq!(status, 200, "{made}");
    let id2 = made["id"].as_str().unwrap().to_string();
    assert_ne!(id2, id);
    assert_eq!(http.0.lock().unwrap().made[&id2]["amount_total"], 10000);
    http.0.lock().unwrap().made.get_mut(&id2).unwrap()["payment_status"] = "paid".into();
    let (_, v) = confirm(id2).await;
    assert_eq!(v["granted_milli"], 10_000_000);
    assert_eq!(
        st.week_usage_now(OWNER).unwrap().purchased_milli,
        15_000_000
    );
    core.stop().await;
}

#[tokio::test]
async fn no_pack_or_an_unknown_one_buys_nothing() {
    let (_home, core, _st, _clock, mut state) = instance().await;
    let (under, http) = stripe();
    state.bot = Arc::new(Bot {
        payments: Some(under.provider.clone()),
        packs: three(),
        ..Default::default()
    });
    let owner = Browser::owner(&state);
    for (body, code) in [
        (json!({}), "pack_required"),
        (json!({"pack": "7"}), "unknown_pack"),
        (json!({"pack": "5,000"}), "unknown_pack"),
        (json!({"pack": ""}), "unknown_pack"),
    ] {
        let (status, v) = buy(&owner, body.clone()).await;
        assert_eq!(
            (status, v["error"]["code"].as_str()),
            (400, Some(code)),
            "{body}"
        );
    }
    // A client cannot name its own credits or price.
    for body in [
        json!({"pack": "1000", "credits_milli": 99_000_000}),
        json!({"pack": "1000", "amount_minor": 1}),
        json!({"pack": 1000}),
    ] {
        let (status, _) = buy(&owner, body.clone()).await;
        assert_eq!(status, 400, "{body}");
    }
    assert!(http.0.lock().unwrap().made.is_empty());
    core.stop().await;
}

#[tokio::test]
async fn one_pack_may_be_bought_without_naming_it() {
    let (_home, core, st, _clock, mut state) = instance().await;
    let (under, http) = stripe();
    state.bot = Arc::new(Bot {
        payments: Some(under.provider.clone()),
        ..Default::default()
    });
    let owner = Browser::owner(&state);
    let (_, me) = owner.api("GET", "/api/me/bot", None).await;
    assert_eq!(me["purchase"]["packs"].as_array().unwrap().len(), 1);
    assert_eq!(me["purchase"]["packs"][0]["id"], "1000");
    assert_eq!(me["purchase"]["credits_milli"], 1_000_000);
    let (status, _) = buy(&owner, json!({})).await;
    assert_eq!(status, 200);
    let (status, v) = buy(&owner, json!({"pack": "5000"})).await;
    assert_eq!(
        (status, v["error"]["code"].as_str()),
        (400, Some("unknown_pack"))
    );
    let made = http.0.lock().unwrap().made.clone();
    assert_eq!(made.len(), 1);
    assert_eq!(made.values().next().unwrap()["amount_total"], 1000);
    assert_eq!(st.week_usage_now(OWNER).unwrap().purchased_milli, 0);
    core.stop().await;
}

/// A checkout made through the test-mode Stripe adapter is settled by its
/// signed event, and a repeated delivery cannot grant the credits twice.
#[tokio::test]
async fn test_checkout_webhook_grants_credits_once() {
    let (_home, core, st, _clock, mut state) = instance().await;
    let (under, http) = stripe();
    let secret = "whsec_demo_only";
    state.bot = Arc::new(Bot {
        payments: Some(under.provider),
        webhook_secret: Some(secret.into()),
        packs: vec![pack(1000, "1,000 ClaxBot credits")],
        ..Default::default()
    });
    let browser = Browser::owner(&state);
    assert_eq!(st.week_usage_now(OWNER).unwrap().purchased_milli, 0);
    let (status, checkout) = buy(&browser, json!({})).await;
    assert_eq!(status, 200, "{checkout}");
    let id = checkout["id"].as_str().unwrap();
    let session = {
        let mut canned = http.0.lock().unwrap();
        let session = canned.made.get_mut(id).unwrap();
        session["payment_status"] = "paid".into();
        session.clone()
    };
    let body = json!({"id": "evt_demo_checkout", "object": "event", "type": "checkout.session.completed", "data": {"object": session}}).to_string();
    let timestamp = st.now_utc().timestamp();
    let signature = format!(
        "t={timestamp},v1={}",
        clax_http::stripe_webhook::sign(secret, timestamp, &body)
    );
    let (status, received) = browser
        .hook("/_clax/stripe/webhook", &signature, &body)
        .await;
    assert_eq!(
        (status, &received["recorded"]),
        (200, &json!(true)),
        "{received}"
    );
    assert_eq!(st.week_usage_now(OWNER).unwrap().purchased_milli, 1_000_000);
    let (status, repeated) = browser
        .hook("/_clax/stripe/webhook", &signature, &body)
        .await;
    assert_eq!(
        (status, &repeated["recorded"]),
        (200, &json!(false)),
        "{repeated}"
    );
    assert_eq!(st.week_usage_now(OWNER).unwrap().purchased_milli, 1_000_000);
    let (status, report) = browser.api("GET", "/api/admin/payments", None).await;
    assert_eq!(status, 200, "{report}");
    assert_eq!(report["orders"][0]["provider_ref"], id);
    assert_eq!(report["orders"][0]["state"], "paid");
    assert_eq!(report["events"][0]["event_id"], "evt_demo_checkout");
    assert_eq!(report["balances"][0]["balance_milli"], 1_000_000);
    let (status, _) = browser
        .signed_out()
        .api("GET", "/api/admin/payments", None)
        .await;
    assert_eq!(status, 401);
    println!(
        "test checkout {id}: signed webhook recorded once; purchased balance 0 -> 1000000 milli-credits; duplicate added 0"
    );
    core.stop().await;
}
