//! `GET /api/admin/payments` (`clax_server::routes::admin::payments`): the
//! owner reads recent orders, payment events, purchases and balances,
//! and each read is audited; agents, members and the anonymous are refused.

use clax_core::audit::AuditCtx;
use clax_store::credits::NewPurchase;
use clax_store::orders::{NewOrder, PaymentEvent};
use clax_store::roles::OWNER;
use clax_testkit::TestServer;
use clax_testkit::remotes::json_of;

#[tokio::test]
async fn the_owner_reads_payments_and_agents_and_strangers_are_refused() {
    let ts = TestServer::spawn().await;
    let url = format!("{}/api/admin/payments", ts.base);

    let (s, v) = json_of(ts.authed(ts.client.get(&url)).send().await.unwrap()).await;
    assert_eq!(s, 200, "{v}");
    for k in ["orders", "events", "refused", "purchases", "balances"] {
        assert_eq!(v[k].as_array().map(Vec::len), Some(0), "{k}: {v}");
    }

    let order = ts
        .store
        .order_for(NewOrder {
            person: OWNER,
            provider: "stripe",
            credits_milli: 5_000,
            amount_minor: 250,
            currency: "usd",
            label: "5 credits",
        })
        .unwrap();
    assert!(
        ts.store
            .record_paid_event(
                &AuditCtx::DAEMON,
                &order.id,
                NewPurchase {
                    person: OWNER,
                    provider: "stripe",
                    provider_ref: "cs_test_1",
                    credits_milli: 5_000,
                    amount_minor: 250,
                    currency: "usd",
                },
                PaymentEvent {
                    id: "evt_1",
                    kind: "checkout.session.completed",
                },
            )
            .unwrap()
    );
    let (s, v) = json_of(ts.authed(ts.client.get(&url)).send().await.unwrap()).await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["orders"][0]["id"], order.id.as_str(), "{v}");
    assert_eq!(v["orders"][0]["state"], "paid", "{v}");
    assert_eq!(v["events"][0]["event_id"], "evt_1", "{v}");
    assert_eq!(v["purchases"][0]["provider_ref"], "cs_test_1", "{v}");
    assert_eq!(v["balances"][0]["balance_milli"], 5_000, "{v}");
    assert_eq!(v["refused"].as_array().map(Vec::len), Some(0), "{v}");

    // A payment refused for not matching its order is shown, apart.
    let refused = NewPurchase {
        person: OWNER,
        provider: "stripe",
        provider_ref: "cs_test_2",
        credits_milli: 5_000,
        amount_minor: 1,
        currency: "usd",
    };
    let told = PaymentEvent {
        id: "evt_2",
        kind: "checkout.session.completed",
    };
    assert!(
        ts.store
            .record_payment_refusal(&order.id, refused, told, "order_mismatch")
            .unwrap()
    );
    let (s, v) = json_of(ts.authed(ts.client.get(&url)).send().await.unwrap()).await;
    assert_eq!(s, 200, "{v}");
    let r = &v["refused"][0];
    assert_eq!(
        (&r["event_id"], &r["order"], &r["code"], &r["amount_minor"]),
        (
            &serde_json::json!("evt_2"),
            &serde_json::json!(order.id),
            &serde_json::json!("order_mismatch"),
            &serde_json::json!(1)
        ),
        "{v}"
    );
    assert_eq!(v["purchases"].as_array().map(Vec::len), Some(1), "{v}");

    let agent = ts
        .authed(ts.client.get(&url))
        .header("x-clax-channel", "agent");
    let (s, v) = json_of(agent.send().await.unwrap()).await;
    assert_eq!(
        (s, v["error"]["code"].as_str()),
        (403, Some("not_for_agents")),
        "{v}"
    );
    let (s, v) = json_of(ts.client.get(&url).send().await.unwrap()).await;
    assert_eq!(
        (s, v["error"]["code"].as_str()),
        (401, Some("no_credential")),
        "{v}"
    );

    // A signed-in member who is not an admin is refused too.
    let sam = ts.person("Sam").await;
    let member = ts
        .client
        .get(&url)
        .header("cookie", format!("clax_viewer={}", sam.cookie));
    let (s, v) = json_of(member.send().await.unwrap()).await;
    assert_eq!(s, 403, "{v}");

    // Every read is audited: the owner's reads above are a `view.admin`
    // of the payments page.
    let pages: Vec<String> = ts
        .store
        .events_after(0, 10_000)
        .unwrap()
        .into_iter()
        .filter(|e| e.kind == "view.admin")
        .map(|e| serde_json::from_str::<serde_json::Value>(&e.body).unwrap()["page"].to_string())
        .collect();
    assert!(pages.iter().any(|p| p == "\"payments\""), "{pages:?}");
}
