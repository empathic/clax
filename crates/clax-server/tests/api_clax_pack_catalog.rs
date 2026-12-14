//! The admin pack catalog (`clax_server::routes::admin::{packs,
//! save_packs_draft, discard_packs_draft, publish_packs}`): a draft never
//! changes what `GET /api/me/bot` sells; publishing does; a published
//! version never changes a past order's own price; and the guard rails
//! (`below_floor`, `invalid_pack`, `duplicate_pack_id`,
//! `confirm_large_change`) are each refused.

use clax_store::orders::NewOrder;
use clax_testkit::TestServer;
use clax_testkit::remotes::json_of;
use serde_json::{Value, json};

fn pack(id: &str, credits_milli: i64, amount_minor: i64, label: &str) -> Value {
    json!({"id": id, "credits_milli": credits_milli, "amount_minor": amount_minor, "currency": "usd", "label": label, "enabled": true})
}

async fn draft(ts: &TestServer, packs: Value) -> (u16, Value) {
    let url = format!("{}/api/admin/packs/draft", ts.base);
    json_of(
        ts.authed(ts.client.put(&url))
            .json(&json!({"packs": packs}))
            .send()
            .await
            .unwrap(),
    )
    .await
}

async fn publish(ts: &TestServer, version: i64, confirm_large: bool) -> (u16, Value) {
    let url = format!("{}/api/admin/packs/publish", ts.base);
    json_of(
        ts.authed(ts.client.post(&url))
            .json(&json!({"version": version, "confirm_large": confirm_large}))
            .send()
            .await
            .unwrap(),
    )
    .await
}

async fn me_packs(ts: &TestServer) -> Vec<Value> {
    let url = format!("{}/api/me/bot", ts.base);
    let (s, v) = json_of(ts.authed(ts.client.get(&url)).send().await.unwrap()).await;
    assert_eq!(s, 200, "{v}");
    v["purchase"]["packs"].as_array().unwrap().clone()
}

#[tokio::test]
async fn config_packs_are_sold_when_no_catalog_has_been_published() {
    let ts = TestServer::spawn().await;
    let packs = me_packs(&ts).await;
    assert_eq!(packs.len(), 1, "{packs:?}");
    assert_eq!(packs[0]["id"], "1000", "{packs:?}");

    let url = format!("{}/api/admin/packs", ts.base);
    let (s, v) = json_of(ts.authed(ts.client.get(&url)).send().await.unwrap()).await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["published"], Value::Null, "{v}");
}

#[tokio::test]
async fn a_draft_does_not_change_what_is_sold_until_published() {
    let ts = TestServer::spawn().await;
    let (s, v) = draft(&ts, json!([pack("a", 5_000, 500, "Five")])).await;
    assert_eq!(s, 200, "{v}");
    let version = v["version"].as_i64().unwrap();

    // The draft alone changes nothing for a buyer.
    let packs = me_packs(&ts).await;
    assert_eq!(packs[0]["id"], "1000", "{packs:?}");

    let (s, v) = publish(&ts, version, false).await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["published"], true, "{v}");

    let packs = me_packs(&ts).await;
    assert_eq!(packs.len(), 1, "{packs:?}");
    assert_eq!(packs[0]["id"], "a", "{packs:?}");
    assert_eq!(packs[0]["amount_minor"], 500, "{packs:?}");
}

#[tokio::test]
async fn an_order_opened_before_a_publish_is_paid_at_its_own_price() {
    let ts = TestServer::spawn().await;
    let order = ts
        .store
        .order_for(NewOrder {
            person: clax_store::roles::OWNER,
            provider: "stripe",
            credits_milli: 1_000_000,
            amount_minor: 1_000,
            currency: "usd",
            label: "1,000 ClaxBot tokens",
        })
        .unwrap();

    let (s, v) = draft(&ts, json!([pack("a", 5_000, 500, "Five")])).await;
    assert_eq!(s, 200, "{v}");
    let (s, v) = publish(&ts, v["version"].as_i64().unwrap(), false).await;
    assert_eq!(s, 200, "{v}");

    let after = ts.store.order(&order.id).unwrap().unwrap();
    assert_eq!(after.amount_minor, order.amount_minor);
    assert_eq!(after.credits_milli, order.credits_milli);
    assert_eq!(after.currency, order.currency);
}

#[tokio::test]
async fn a_price_under_the_floor_is_refused() {
    let ts = TestServer::spawn_with(|s| {
        s.bot = std::sync::Arc::new(clax_http::bot::Bot {
            min_minor_per_credit: 1,
            ..Default::default()
        });
    })
    .await;
    // 500 minor for 5,000 milli-credits (5 credits) is 100 per credit: under the floor of 1,000 per credit.
    let (s, v) = draft(&ts, json!([pack("a", 5_000, 500, "Five")])).await;
    assert_eq!(
        (s, v["error"]["code"].as_str()),
        (400, Some("below_floor")),
        "{v}"
    );
}

#[tokio::test]
async fn a_non_positive_amount_is_refused() {
    let ts = TestServer::spawn().await;
    let (s, v) = draft(&ts, json!([pack("a", 5_000, 0, "Five")])).await;
    assert_eq!(
        (s, v["error"]["code"].as_str()),
        (400, Some("invalid_pack")),
        "{v}"
    );
}

#[tokio::test]
async fn duplicate_pack_ids_are_refused() {
    let ts = TestServer::spawn().await;
    let (s, v) = draft(
        &ts,
        json!([pack("a", 5_000, 500, "Five"), pack("a", 1_000, 100, "One")]),
    )
    .await;
    assert_eq!(
        (s, v["error"]["code"].as_str()),
        (400, Some("duplicate_pack_id")),
        "{v}"
    );
}

#[tokio::test]
async fn a_large_price_change_needs_confirm_large_then_publishes() {
    let ts = TestServer::spawn().await;
    let (s, v) = draft(&ts, json!([pack("a", 5_000, 500, "Five")])).await;
    assert_eq!(s, 200, "{v}");
    let (s, v) = publish(&ts, v["version"].as_i64().unwrap(), false).await;
    assert_eq!(s, 200, "{v}");

    // Same credits, under half the published price: a large change.
    let (s, v) = draft(&ts, json!([pack("a", 5_000, 200, "Five")])).await;
    assert_eq!(s, 200, "{v}");
    let version = v["version"].as_i64().unwrap();

    let (s, v) = publish(&ts, version, false).await;
    assert_eq!(
        (s, v["error"]["code"].as_str()),
        (409, Some("confirm_large_change")),
        "{v}"
    );
    let changes = v["changes"].as_array().unwrap();
    assert_eq!(changes[0]["pack_id"], "a", "{v}");
    assert_eq!(changes[0]["reason"], "price_moved", "{v}");

    let (s, v) = publish(&ts, version, true).await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["published"], true, "{v}");

    let packs = me_packs(&ts).await;
    assert_eq!(packs[0]["amount_minor"], 200, "{packs:?}");
}

#[tokio::test]
async fn discard_drops_the_open_draft_and_is_idempotent() {
    let ts = TestServer::spawn().await;
    let (s, _) = draft(&ts, json!([pack("a", 5_000, 500, "Five")])).await;
    assert_eq!(s, 200);

    let url = format!("{}/api/admin/packs", ts.base);
    let (s, v) = json_of(ts.authed(ts.client.get(&url)).send().await.unwrap()).await;
    assert_eq!(s, 200, "{v}");
    assert!(v["draft"].is_object(), "{v}");

    let del = format!("{}/api/admin/packs/draft", ts.base);
    let (s, v) = json_of(ts.authed(ts.client.delete(&del)).send().await.unwrap()).await;
    assert_eq!(s, 200, "{v}");
    // Idempotent: discarding again is not an error.
    let (s, v) = json_of(ts.authed(ts.client.delete(&del)).send().await.unwrap()).await;
    assert_eq!(s, 200, "{v}");

    let (s, v) = json_of(ts.authed(ts.client.get(&url)).send().await.unwrap()).await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["draft"], Value::Null, "{v}");

    // Nothing was ever published, so config packs are still sold.
    let packs = me_packs(&ts).await;
    assert_eq!(packs[0]["id"], "1000", "{packs:?}");
}
