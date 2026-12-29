//! Read-only payment records for the ClaxBot admin pages.

use super::Store;
use super::credits::Purchase;
use super::orders::Order;
use clax_core::Result;
use rusqlite::{Connection, params};

/// One payment-provider event, as recorded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PaymentEventRow {
    pub provider: String,
    pub event_id: String,
    pub kind: String,
    pub provider_ref: String,
    pub at: String,
}

impl Store {
    /// The most recent credit orders, newest first.
    ///
    /// # Errors
    /// The store's.
    pub fn recent_orders(&self, limit: usize) -> Result<Vec<Order>> {
        const SQL: &str = "SELECT id FROM credit_orders ORDER BY at DESC, id DESC LIMIT ?1";
        let ids: Vec<String> = self.with_read(|c| {
            let mut q = c.prepare_cached(SQL)?;
            let rows = q.query_map(params![limit_of(limit)], |r| r.get(0))?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })?;
        // Each through `Store::order`, so an order reads one way everywhere.
        let mut orders = Vec::with_capacity(ids.len());
        for id in ids {
            orders.extend(self.order(&id)?);
        }
        Ok(orders)
    }

    /// The most recent payment-provider events, newest first.
    ///
    /// # Errors
    /// The store's.
    pub fn recent_payment_events(&self, limit: usize) -> Result<Vec<PaymentEventRow>> {
        self.with_read(|c| {
            Ok(c.prepare_cached(
                "SELECT provider, event_id, kind, provider_ref, at FROM payment_events
                 ORDER BY at DESC, provider DESC, event_id DESC LIMIT ?1",
            )?
            .query_map(params![limit_of(limit)], |r| {
                Ok(PaymentEventRow {
                    provider: r.get(0)?,
                    event_id: r.get(1)?,
                    kind: r.get(2)?,
                    provider_ref: r.get(3)?,
                    at: r.get(4)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?)
        })
    }

    /// The most recent credit purchases, newest first.
    ///
    /// # Errors
    /// The store's.
    pub fn recent_purchases(&self, limit: usize) -> Result<Vec<Purchase>> {
        self.with_read(|c| {
            Ok(c.prepare_cached(
                "SELECT provider, provider_ref, person, credits_milli, amount_minor, currency, at
                 FROM credit_purchases ORDER BY at DESC, provider DESC, provider_ref DESC LIMIT ?1",
            )?
            .query_map(params![limit_of(limit)], purchase_of)?
            .collect::<rusqlite::Result<_>>()?)
        })
    }

    /// Each person's bought credits, what usage spent, and what remains.
    ///
    /// # Errors
    /// The store's.
    pub fn purchased_balances(&self) -> Result<Vec<(String, i64, i64, i64)>> {
        self.with_read(|c| {
            let people = c
                .prepare_cached(
                    "SELECT person FROM credit_purchases
                     UNION SELECT person FROM usage_rows WHERE purchased_milli > 0
                     ORDER BY person",
                )?
                .query_map([], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            people
                .into_iter()
                .map(|person| purchased_balance_in(c, person))
                .collect()
        })
    }
}

fn purchase_of(r: &rusqlite::Row<'_>) -> rusqlite::Result<Purchase> {
    Ok(Purchase {
        provider: r.get(0)?,
        provider_ref: r.get(1)?,
        person: r.get(2)?,
        credits_milli: r.get(3)?,
        amount_minor: r.get(4)?,
        currency: r.get(5)?,
        at: r.get(6)?,
    })
}

/// `limit` as SQLite's `LIMIT` takes it.
fn limit_of(limit: usize) -> i64 {
    i64::try_from(limit).unwrap_or(i64::MAX)
}

fn purchased_balance_in(c: &Connection, person: String) -> Result<(String, i64, i64, i64)> {
    let purchased_milli: i64 = c
        .prepare_cached(
            "SELECT COALESCE(SUM(credits_milli), 0) FROM credit_purchases WHERE person = ?1",
        )?
        .query_row(params![person], |r| r.get(0))?;
    let used_milli: i64 = c
        .prepare_cached(
            "SELECT COALESCE(SUM(purchased_milli), 0) FROM usage_rows WHERE person = ?1",
        )?
        .query_row(params![person], |r| r.get(0))?;
    // `credits::purchased_in` reckons the same balance, refunds and
    // adjustments included; called here rather than duplicated.
    let balance_milli = super::credits::purchased_in(c, &person)?;
    Ok((person, purchased_milli, used_milli, balance_milli))
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use crate::credits::NewPurchase;
    use crate::orders::{NewOrder, PaymentEvent};
    use crate::roles::tests::person;
    use crate::test_util::{DAEMON, store_with_clock};
    use clax_core::working::ManualClock;
    use std::sync::Arc;

    #[test]
    fn reads_paid_orders_events_purchases_and_balances() {
        let clock = Arc::new(ManualClock::at("2026-12-03T10:00:00Z"));
        let (_d, st) = store_with_clock(clock);
        let sam = person(&st, "Sam", 1);
        let order = st
            .order_for(NewOrder {
                person: &sam,
                provider: "stripe",
                credits_milli: 5_000,
                amount_minor: 250,
                currency: "usd",
                label: "5 credits",
            })
            .unwrap();
        assert!(
            st.record_paid_event(
                DAEMON,
                &order.id,
                NewPurchase {
                    person: &sam,
                    provider: "stripe",
                    provider_ref: "cs_1",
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

        assert_eq!(st.recent_orders(1).unwrap()[0].id, order.id);
        assert_eq!(st.recent_payment_events(1).unwrap()[0].event_id, "evt_1");
        assert_eq!(st.recent_purchases(1).unwrap()[0].provider_ref, "cs_1");
        assert_eq!(st.purchased_balances().unwrap(), [(sam, 5_000, 0, 5_000)]);
    }
}
