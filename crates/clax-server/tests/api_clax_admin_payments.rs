//! `GET /api/admin/payments` (`clax_server::routes::admin::payments`): the
//! owner reads recent orders, payment events, purchases and balances;
//! agents and the anonymous are refused.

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
    for k in ["orders", "events", "purchases", "balances"] {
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
}
