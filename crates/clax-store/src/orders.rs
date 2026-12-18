//! Orders of credits (migration 75): what a person asked to buy, written
//! before a payment provider is asked for a checkout, so that what is
//! granted is what this store agreed to sell. A payment is recorded only
//! against its order ([`Store::record_paid_order`]), which it must match in
//! person, provider, credits, amount and currency.
//!
//! An order is `new` until the provider answers, then `open` under the
//! provider's checkout ID or `refused`, and `paid` once its purchase is
//! recorded, which a late payment makes of any of them. Its ID is the
//! idempotency key of the request to the provider, so an order asked for
//! again makes one checkout.
//!
//! What a payment did is append-only (migration 76): the database refuses
//! to change, remove or replace a purchase or a provider's event
//! ([`Store::record_paid_event`]), and an order keeps its terms, its
//! checkout and its payment.

use super::Store;
use super::credits::NewPurchase;
use super::roles::check_live_person;
use chrono::Duration;
use clax_core::audit::AuditCtx;
use clax_core::ids::new_ulid;
use clax_core::time::stamp;
use clax_core::{CoreError, Result};
use rusqlite::{Connection, OptionalExtension, Row, Transaction, params};

/// How long an order not yet paid is given again to a person who asks for
/// the same one, in minutes: a second press, or another after the provider
/// gave no answer, makes one checkout. A provider need not keep an
/// idempotency key, or a checkout open, for longer than a day.
pub const REUSE_MINUTES: i64 = 10;

/// Where an order stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OrderState {
    /// The provider has given no answer yet.
    New,
    /// The provider holds a checkout for it.
    Open,
    /// The provider refused to make a checkout.
    Refused,
    /// Its purchase is recorded.
    Paid,
}

impl OrderState {
    fn of(s: &str) -> Option<OrderState> {
        Some(match s {
            "new" => OrderState::New,
            "open" => OrderState::Open,
            "refused" => OrderState::Refused,
            "paid" => OrderState::Paid,
            _ => return None,
        })
    }
}

/// What to order ([`Store::order_for`]).
#[derive(Clone, Copy, Debug)]
pub struct NewOrder<'a> {
    pub person: &'a str,
    /// The payment provider (`stripe`).
    pub provider: &'a str,
    pub credits_milli: i64,
    /// The price, in the currency's minor unit.
    pub amount_minor: i64,
    pub currency: &'a str,
    /// The line the provider's page shows.
    pub label: &'a str,
}

/// One order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Order {
    pub id: String,
    pub person: String,
    pub provider: String,
    pub credits_milli: i64,
    pub amount_minor: i64,
    pub currency: String,
    pub label: String,
    pub state: OrderState,
    /// The provider's checkout for it, once there is one.
    pub provider_ref: Option<String>,
    pub at: String,
}

const COLUMNS: &str =
    "id, person, provider, credits_milli, amount_minor, currency, label, state, provider_ref, at";

fn order_of(r: &Row<'_>) -> rusqlite::Result<Order> {
    let state: String = r.get(7)?;
    Ok(Order {
        id: r.get(0)?,
        person: r.get(1)?,
        provider: r.get(2)?,
        credits_milli: r.get(3)?,
        amount_minor: r.get(4)?,
        currency: r.get(5)?,
        label: r.get(6)?,
        state: OrderState::of(&state).ok_or_else(|| {
            rusqlite::Error::FromSqlConversionFailure(
                7,
                rusqlite::types::Type::Text,
                format!("no order state is {state}").into(),
            )
        })?,
        provider_ref: r.get(8)?,
        at: r.get(9)?,
    })
}

pub(crate) fn order_in(c: &Connection, id: &str) -> Result<Option<Order>> {
    Ok(c.prepare_cached(&format!(
        "SELECT {COLUMNS} FROM credit_orders WHERE id = ?1"
    ))?
    .query_row(params![id], order_of)
    .optional()?)
}

impl Store {
    /// The order a checkout is asked for: the same person's of the same
    /// terms, made in the last [`REUSE_MINUTES`] and neither paid nor
    /// refused, else a new one.
    ///
    /// # Errors
    /// `invalid_order` for credits outside 1 to 1,000,000,000,000
    /// milli-credits, an amount below 1, or an empty provider, currency or
    /// label; `NotFound` for no live person; the store's.
    pub fn order_for(&self, o: NewOrder<'_>) -> Result<Order> {
        if !(1..=1_000_000_000_000).contains(&o.credits_milli)
            || o.amount_minor < 1
            || [o.provider, o.currency, o.label]
                .iter()
                .any(|s| s.is_empty())
        {
            return Err(CoreError::invalid(
                "invalid_order",
                "an order names its provider, credits and price above 0, a currency and a label",
            ));
        }
        self.with_tx(|tx| {
            check_live_person(tx, o.person)?;
            let now = self.now_utc();
            let since = stamp(now - Duration::minutes(REUSE_MINUTES));
            let had = tx
                .prepare_cached(&format!(
                    "SELECT {COLUMNS} FROM credit_orders
                     WHERE person = ?1 AND provider = ?2 AND credits_milli = ?3
                       AND amount_minor = ?4 AND currency = ?5 AND label = ?6
                       AND state IN ('new', 'open') AND at >= ?7
                     ORDER BY at DESC, id DESC LIMIT 1"
                ))?
                .query_row(
                    params![
                        o.person,
                        o.provider,
                        o.credits_milli,
                        o.amount_minor,
                        o.currency,
                        o.label,
                        since
                    ],
                    order_of,
                )
                .optional()?;
            if let Some(had) = had {
                return Ok(had);
            }
            let order = Order {
                id: format!("ord_{}", new_ulid()),
                person: o.person.into(),
                provider: o.provider.into(),
                credits_milli: o.credits_milli,
                amount_minor: o.amount_minor,
                currency: o.currency.into(),
                label: o.label.into(),
                state: OrderState::New,
                provider_ref: None,
                at: stamp(now),
            };
            tx.execute(
                "INSERT INTO credit_orders (id, person, provider, credits_milli, amount_minor,
                    currency, label, state, at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'new', ?8)",
                params![
                    order.id,
                    order.person,
                    order.provider,
                    order.credits_milli,
                    order.amount_minor,
                    order.currency,
                    order.label,
                    order.at
                ],
            )?;
            Ok(order)
        })
    }

    /// Order `id`.
    ///
    /// # Errors
    /// The store's.
    pub fn order(&self, id: &str) -> Result<Option<Order>> {
        self.with_read(|c| order_in(c, id))
    }

    /// The provider made checkout `provider_ref` for order `id`. An order
    /// already under that checkout is left as it is.
    ///
    /// # Errors
    /// `NotFound` for no such order; `order_mismatch` for one under another
    /// checkout; the store's.
    pub fn order_opened(&self, id: &str, provider_ref: &str) -> Result<()> {
        self.with_tx(|tx| {
            let o = order_in(tx, id)?.ok_or(CoreError::NotFound)?;
            match o.provider_ref.as_deref() {
                Some(r) if r == provider_ref => return Ok(()),
                Some(_) => return Err(mismatch(id)),
                None => {}
            }
            tx.execute(
                "UPDATE credit_orders SET state = 'open', provider_ref = ?2 WHERE id = ?1",
                params![id, provider_ref],
            )?;
            Ok(())
        })
    }

    /// The provider refused to make a checkout for order `id`: the next
    /// order is another. One that has a checkout is left as it is.
    ///
    /// # Errors
    /// The store's.
    pub fn order_refused(&self, id: &str) -> Result<()> {
        self.with_tx(|tx| {
            tx.execute(
                "UPDATE credit_orders SET state = 'refused' WHERE id = ?1 AND state = 'new'",
                params![id],
            )?;
            Ok(())
        })
    }

    /// Records purchase `p`, which its provider confirmed as paid, for
    /// order `id`, adding its credits to the person's purchased balance.
    /// Returns whether it was recorded now: one already recorded for this
    /// order is left as it is.
    ///
    /// # Errors
    /// `unknown_order` for no such order; `order_mismatch` when `p` differs
    /// from the order in person, provider, credits, amount or currency, or
    /// the order is under another checkout; those of
    /// [`Store::record_purchase_in`].
    pub fn record_paid_order(&self, ctx: &AuditCtx, id: &str, p: NewPurchase<'_>) -> Result<bool> {
        self.with_tx(|tx| self.record_paid_in(tx, ctx, id, p))
    }

    /// [`Store::record_paid_order`], told by the provider's event `event`,
    /// which is recorded with the purchase or not at all. The event adds a
    /// check and replaces none: a provider may tell of one payment in two
    /// events, and the purchase is recorded once for both.
    ///
    /// # Errors
    /// Those of [`Store::record_paid_order`]; `event_mismatch` for an event
    /// already recorded about another checkout or of another kind. After
    /// any of them the event is not recorded, so it is read anew when the
    /// provider sends it again.
    // Stripe: https://docs.stripe.com/webhooks (handle duplicate events: dedupe by event id)
    pub fn record_paid_event(
        &self,
        ctx: &AuditCtx,
        id: &str,
        p: NewPurchase<'_>,
        event: PaymentEvent<'_>,
    ) -> Result<bool> {
        self.with_tx(|tx| {
            let recorded = self.record_paid_in(tx, ctx, id, p)?;
            let had: Option<(String, String)> = tx
                .prepare_cached(
                    "SELECT kind, provider_ref FROM payment_events
                     WHERE provider = ?1 AND event_id = ?2",
                )?
                .query_row(params![p.provider, event.id], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })
                .optional()?;
            match had {
                Some((kind, about)) if kind == event.kind && about == p.provider_ref => {}
                Some(_) => {
                    return Err(CoreError::invalid(
                        "event_mismatch",
                        "this event was about another checkout",
                    ));
                }
                None => {
                    tx.execute(
                        "INSERT INTO payment_events (provider, event_id, kind, provider_ref, at)
                         VALUES (?1, ?2, ?3, ?4, ?5)",
                        params![
                            p.provider,
                            event.id,
                            event.kind,
                            p.provider_ref,
                            stamp(self.now_utc())
                        ],
                    )?;
                }
            }
            Ok(recorded)
        })
    }

    // Stripe: https://docs.stripe.com/checkout/fulfillment (one fulfil function for the webhook and the return page)
    fn record_paid_in(
        &self,
        tx: &Transaction<'_>,
        ctx: &AuditCtx,
        id: &str,
        p: NewPurchase<'_>,
    ) -> Result<bool> {
        let o = order_in(tx, id)?.ok_or_else(|| {
            CoreError::invalid("unknown_order", "no order here is the checkout's")
        })?;
        let same = o.person == p.person
            && o.provider == p.provider
            && o.credits_milli == p.credits_milli
            && o.amount_minor == p.amount_minor
            && o.currency == p.currency
            && o.provider_ref
                .as_deref()
                .is_none_or(|r| r == p.provider_ref);
        if !same {
            return Err(mismatch(id));
        }
        let recorded = self.record_purchase_in(tx, ctx, p)?;
        tx.execute(
            "UPDATE credit_orders SET state = 'paid', provider_ref = ?2 WHERE id = ?1",
            params![id, p.provider_ref],
        )?;
        Ok(recorded)
    }
}

/// An event of a payment provider's that says an order was paid
/// ([`Store::record_paid_event`]).
#[derive(Clone, Copy, Debug)]
pub struct PaymentEvent<'a> {
    /// The provider's own ID for the event.
    pub id: &'a str,
    /// The provider's name for what happened.
    pub kind: &'a str,
}

fn mismatch(id: &str) -> CoreError {
    CoreError::invalid(
        "order_mismatch",
        format!("the checkout is not the one order {id} is for"),
    )
}

impl Store {
    /// A bounded page of payment records for an administrator. Events are
    /// those acted on, not every delivery the provider attempted.
    ///
    /// # Errors
    /// The store's.
    pub fn payment_report(&self, offset: u32) -> Result<serde_json::Value> {
        self.with_read(|c| {
            let mut orders = c.prepare("SELECT id, person, provider, credits_milli, amount_minor, currency, state, provider_ref, at FROM credit_orders ORDER BY at DESC, id DESC LIMIT 51 OFFSET ?1")?;
            let mut order_rows = orders.query_map([offset], |r| Ok(serde_json::json!({
                "id": r.get::<_, String>(0)?, "person": r.get::<_, String>(1)?,
                "provider": r.get::<_, String>(2)?, "credits_milli": r.get::<_, i64>(3)?,
                "amount_minor": r.get::<_, i64>(4)?, "currency": r.get::<_, String>(5)?,
                "state": r.get::<_, String>(6)?, "provider_ref": r.get::<_, Option<String>>(7)?,
                "at": r.get::<_, String>(8)?,
            })))?.collect::<rusqlite::Result<Vec<_>>>()?;
            let mut events = c.prepare("SELECT provider, event_id, kind, provider_ref, at FROM payment_events ORDER BY at DESC, provider DESC, event_id DESC LIMIT 51 OFFSET ?1")?;
            let mut event_rows = events.query_map([offset], |r| Ok(serde_json::json!({
                "provider": r.get::<_, String>(0)?, "id": r.get::<_, String>(1)?,
                "kind": r.get::<_, String>(2)?, "provider_ref": r.get::<_, String>(3)?,
                "at": r.get::<_, String>(4)?,
            })))?.collect::<rusqlite::Result<Vec<_>>>()?;
            let mut balances = c.prepare("SELECT p.person, SUM(p.credits_milli), COALESCE((SELECT SUM(u.purchased_milli) FROM usage_rows u WHERE u.person = p.person), 0) FROM credit_purchases p GROUP BY p.person ORDER BY p.person LIMIT 51 OFFSET ?1")?;
            let mut balance_rows = balances.query_map([offset], |r| {
                let granted: i64 = r.get(1)?;
                let spent: i64 = r.get(2)?;
                Ok(serde_json::json!({"person": r.get::<_, String>(0)?, "granted_milli": granted, "spent_milli": spent, "balance_milli": granted - spent}))
            })?.collect::<rusqlite::Result<Vec<_>>>()?;
            let more = order_rows.len() > 50 || event_rows.len() > 50 || balance_rows.len() > 50;
            order_rows.truncate(50);
            event_rows.truncate(50);
            balance_rows.truncate(50);
            Ok(serde_json::json!({"orders": order_rows, "events": event_rows, "balances": balance_rows, "more": more}))
        })
    }
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;
    use crate::roles::tests::person;
    use crate::test_util::{DAEMON, store, store_with_clock};
    use clax_core::working::ManualClock;
    use std::sync::Arc;

    fn pack(person: &str) -> NewOrder<'_> {
        NewOrder {
            person,
            provider: "stripe",
            credits_milli: 5_000,
            amount_minor: 250,
            currency: "usd",
            label: "5 credits",
        }
    }

    fn paid<'a>(person: &'a str, provider_ref: &'a str) -> NewPurchase<'a> {
        NewPurchase {
            person,
            provider: "stripe",
            provider_ref,
            credits_milli: 5_000,
            amount_minor: 250,
            currency: "usd",
        }
    }

    fn code<T: std::fmt::Debug>(r: Result<T>) -> &'static str {
        match r {
            Err(CoreError::Invalid { code, .. }) => code,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn an_order_asked_for_again_is_the_same_until_it_is_paid_refused_or_old() {
        let clock = Arc::new(ManualClock::at("2026-12-03T10:00:00Z"));
        let (_d, st) = store_with_clock(clock.clone());
        let sam = person(&st, "Sam", 1);
        let kim = person(&st, "Kim", 2);
        let first = st.order_for(pack(&sam)).unwrap();
        assert_eq!((first.state, &first.provider_ref), (OrderState::New, &None));
        // No answer came, or a second press: the same, open or not.
        assert_eq!(st.order_for(pack(&sam)).unwrap(), first);
        st.order_opened(&first.id, "cs_1").unwrap();
        let again = st.order_for(pack(&sam)).unwrap();
        assert_eq!((&again.id, again.state), (&first.id, OrderState::Open));
        // Another person's, or other terms', is another.
        let mut ids = vec![first.id.clone()];
        for o in [
            pack(&kim),
            NewOrder {
                provider: "fake",
                ..pack(&sam)
            },
            NewOrder {
                credits_milli: 6_000,
                ..pack(&sam)
            },
            NewOrder {
                amount_minor: 251,
                ..pack(&sam)
            },
            NewOrder {
                currency: "eur",
                ..pack(&sam)
            },
            NewOrder {
                label: "five",
                ..pack(&sam)
            },
        ] {
            let id = st.order_for(o).unwrap().id;
            assert!(!ids.contains(&id), "{o:?}");
            ids.push(id);
        }
        // Paid: the next purchase is another order.
        assert!(
            st.record_paid_order(DAEMON, &first.id, paid(&sam, "cs_1"))
                .unwrap()
        );
        let second = st.order_for(pack(&sam)).unwrap();
        assert_ne!(second.id, first.id);
        // Refused: the same.
        st.order_refused(&second.id).unwrap();
        let third = st.order_for(pack(&sam)).unwrap();
        assert_ne!(third.id, second.id);
        // Old: the same.
        clock.advance_millis(REUSE_MINUTES * 60_000 + 1);
        assert_ne!(st.order_for(pack(&sam)).unwrap().id, third.id);
    }

    #[test]
    fn an_order_without_its_terms_or_for_nobody_is_not_made() {
        let (_d, st) = store();
        let sam = person(&st, "Sam", 1);
        for o in [
            NewOrder {
                credits_milli: 0,
                ..pack(&sam)
            },
            NewOrder {
                amount_minor: 0,
                ..pack(&sam)
            },
            NewOrder {
                provider: "",
                ..pack(&sam)
            },
            NewOrder {
                currency: "",
                ..pack(&sam)
            },
            NewOrder {
                label: "",
                ..pack(&sam)
            },
        ] {
            assert_eq!(code(st.order_for(o)), "invalid_order", "{o:?}");
        }
        assert!(matches!(
            st.order_for(pack("nobody")),
            Err(CoreError::NotFound)
        ));
    }

    #[test]
    fn a_payment_that_is_not_the_orders_is_refused_and_grants_nothing() {
        let (_d, st) = store();
        let sam = person(&st, "Sam", 1);
        let kim = person(&st, "Kim", 2);
        let o = st.order_for(pack(&sam)).unwrap();
        let p = paid(&sam, "cs_1");
        assert_eq!(
            code(st.record_paid_order(DAEMON, "ord_none", p)),
            "unknown_order"
        );
        st.order_opened(&o.id, "cs_1").unwrap();
        for bad in [
            NewPurchase { person: &kim, ..p },
            NewPurchase {
                provider: "fake",
                ..p
            },
            NewPurchase {
                provider_ref: "cs_2",
                ..p
            },
            NewPurchase {
                credits_milli: 5_001,
                ..p
            },
            NewPurchase {
                amount_minor: 1,
                ..p
            },
            NewPurchase {
                currency: "eur",
                ..p
            },
        ] {
            assert_eq!(
                code(st.record_paid_order(DAEMON, &o.id, bad)),
                "order_mismatch",
                "{bad:?}"
            );
        }
        assert_eq!(
            code(st.order_opened(&o.id, "cs_2").map(|()| 0)),
            "order_mismatch"
        );
        assert_eq!(st.week_usage_now(&sam).unwrap().purchased_milli, 0);
        assert_eq!(st.order(&o.id).unwrap().unwrap().state, OrderState::Open);
        // One checkout pays one order.
        assert!(st.record_paid_order(DAEMON, &o.id, p).unwrap());
        let other = st.order_for(pack(&sam)).unwrap();
        assert!(st.record_paid_order(DAEMON, &other.id, p).is_err());
        assert_eq!(st.week_usage_now(&sam).unwrap().purchased_milli, 5_000);
        assert_eq!(st.purchases_of(&sam).unwrap().len(), 1);
    }

    fn events(st: &Store) -> Vec<(String, String)> {
        st.with_read(|c| {
            Ok(
                c.prepare("SELECT event_id, provider_ref FROM payment_events ORDER BY event_id")?
                    .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                    .collect::<rusqlite::Result<_>>()?,
            )
        })
        .unwrap()
    }

    #[test]
    fn an_event_is_recorded_with_its_purchase_or_not_at_all() {
        let (_d, st) = store();
        let sam = person(&st, "Sam", 1);
        let o = st.order_for(pack(&sam)).unwrap();
        let p = paid(&sam, "cs_1");
        let done = PaymentEvent {
            id: "evt_1",
            kind: "checkout.session.completed",
        };
        // Refused: no event is left, so the same one may come again.
        let wrong = NewPurchase {
            amount_minor: 1,
            ..p
        };
        assert_eq!(
            code(st.record_paid_event(DAEMON, &o.id, wrong, done)),
            "order_mismatch"
        );
        assert_eq!(
            code(st.record_paid_event(DAEMON, "ord_none", p, done)),
            "unknown_order"
        );
        assert!(events(&st).is_empty());
        assert!(st.record_paid_event(DAEMON, &o.id, p, done).unwrap());
        // Delivered again, and told of in another event: granted once.
        assert!(!st.record_paid_event(DAEMON, &o.id, p, done).unwrap());
        let also = PaymentEvent {
            id: "evt_2",
            ..done
        };
        assert!(!st.record_paid_event(DAEMON, &o.id, p, also).unwrap());
        // The same event about another checkout, or of another kind, is
        // refused, and takes its purchase back with it.
        let other = st.order_for(pack(&sam)).unwrap();
        let q = paid(&sam, "cs_2");
        assert_eq!(
            code(st.record_paid_event(DAEMON, &other.id, q, done)),
            "event_mismatch"
        );
        assert_eq!(
            code(st.record_paid_event(
                DAEMON,
                &o.id,
                p,
                PaymentEvent {
                    kind: "checkout.session.async_payment_succeeded",
                    ..done
                }
            )),
            "event_mismatch"
        );
        assert_eq!(st.order(&other.id).unwrap().unwrap().state, OrderState::New);
        assert_eq!(st.purchases_of(&sam).unwrap().len(), 1);
        assert_eq!(st.week_usage_now(&sam).unwrap().purchased_milli, 5_000);
        // An event without a name is not one.
        for nameless in [
            PaymentEvent { id: "", ..done },
            PaymentEvent {
                kind: "",
                id: "evt_3",
            },
        ] {
            assert!(
                st.record_paid_event(DAEMON, &other.id, q, nameless)
                    .is_err()
            );
        }
        let want = [("evt_1", "cs_1"), ("evt_2", "cs_1")];
        assert_eq!(events(&st), want.map(|(e, r)| (e.into(), r.into())));
        assert_eq!(st.purchases_of(&sam).unwrap().len(), 1);
    }

    /// The browser's confirmation and the event, in either order.
    #[test]
    fn a_purchase_the_browser_confirmed_takes_its_event_too() {
        let (_d, st) = store();
        let sam = person(&st, "Sam", 1);
        let o = st.order_for(pack(&sam)).unwrap();
        let p = paid(&sam, "cs_1");
        let done = PaymentEvent {
            id: "evt_1",
            kind: "checkout.session.completed",
        };
        assert!(st.record_paid_order(DAEMON, &o.id, p).unwrap());
        assert!(!st.record_paid_event(DAEMON, &o.id, p, done).unwrap());
        assert!(!st.record_paid_order(DAEMON, &o.id, p).unwrap());
        assert_eq!(events(&st), [("evt_1".into(), "cs_1".into())]);
        assert_eq!(st.week_usage_now(&sam).unwrap().purchased_milli, 5_000);
    }

    /// Not by any statement: the database refuses to change, remove or
    /// replace what a payment did.
    #[test]
    fn what_a_payment_did_stays_as_it_was_written() {
        let (_d, st) = store();
        let sam = person(&st, "Sam", 1);
        let o = st.order_for(pack(&sam)).unwrap();
        let done = PaymentEvent {
            id: "evt_1",
            kind: "checkout.session.completed",
        };
        st.record_paid_event(DAEMON, &o.id, paid(&sam, "cs_1"), done)
            .unwrap();
        let open = st.order_for(pack(&sam)).unwrap();
        st.order_opened(&open.id, "cs_2").unwrap();
        let fresh = st
            .order_for(NewOrder {
                label: "five",
                ..pack(&sam)
            })
            .unwrap();
        let order = |id: &str| format!("WHERE id = '{id}'");
        let (paid_o, open_o, new_o) = (order(&o.id), order(&open.id), order(&fresh.id));
        let mut refused = vec![
            "DELETE FROM payment_events".to_string(),
            "DELETE FROM credit_purchases".into(),
            "DELETE FROM credit_orders".into(),
            format!("DELETE FROM credit_orders {new_o}"),
            "INSERT OR REPLACE INTO payment_events SELECT provider, event_id, kind, 'cs_9', at FROM payment_events".into(),
            "INSERT OR REPLACE INTO credit_purchases SELECT provider, provider_ref, person, 9, 0, currency, at FROM credit_purchases".into(),
            format!("INSERT OR REPLACE INTO credit_orders SELECT id, person, provider, 9, amount_minor, currency, label, state, provider_ref, at FROM credit_orders {new_o}"),
            // Another ID, with the checkout of one there is.
            format!("INSERT OR REPLACE INTO credit_orders SELECT 'ord_x', person, provider, credits_milli, amount_minor, currency, label, state, provider_ref, at FROM credit_orders {open_o}"),
            format!("UPDATE OR REPLACE credit_orders SET state = 'open', provider_ref = 'cs_1' {new_o}"),
            // A paid order stays paid.
            format!("UPDATE credit_orders SET state = 'open' {paid_o}"),
            format!("UPDATE credit_orders SET state = 'refused' {paid_o}"),
            // A checkout stays the order's.
            format!("UPDATE credit_orders SET provider_ref = 'cs_9' {open_o}"),
            format!("UPDATE credit_orders SET state = 'new', provider_ref = NULL {open_o}"),
        ];
        for col in ["provider", "event_id", "kind", "provider_ref", "at"] {
            refused.push(format!("UPDATE payment_events SET {col} = 'x'"));
        }
        for col in ["provider", "provider_ref", "person", "currency", "at"] {
            refused.push(format!("UPDATE credit_purchases SET {col} = 'x'"));
        }
        for col in ["credits_milli", "amount_minor"] {
            refused.push(format!("UPDATE credit_purchases SET {col} = 9"));
            refused.push(format!("UPDATE credit_orders SET {col} = 9 {new_o}"));
        }
        for col in ["id", "person", "provider", "currency", "label", "at"] {
            refused.push(format!("UPDATE credit_orders SET {col} = 'x' {new_o}"));
        }
        for sql in refused {
            let r = st.with_tx(|tx| Ok(tx.execute(&sql, [])?));
            let why = format!("{:?}", r.expect_err(&sql));
            let mine = [
                "is recorded once",
                "is not changed",
                "is not removed",
                "is made once",
                "keeps its terms",
            ];
            assert!(mine.iter().any(|m| why.contains(m)), "{sql}: {why}");
        }
        assert_eq!(events(&st), [("evt_1".into(), "cs_1".into())]);
        assert_eq!(st.purchases_of(&sam).unwrap().len(), 1);
        let state = |id: &str| st.order(id).unwrap().unwrap().state;
        assert_eq!(state(&o.id), OrderState::Paid);
        assert_eq!(state(&open.id), OrderState::Open);
        assert_eq!(st.order(&fresh.id).unwrap().unwrap(), fresh);
    }

    /// Every order of four steps, each of which may come late, twice or
    /// never: the purchase is recorded once, by the first right payment,
    /// and the balance, the purchases and the order agree after each step.
    #[test]
    fn whatever_order_the_steps_come_in_an_order_grants_once() {
        let (_d, st) = store();
        let sam = person(&st, "Sam", 1);
        let mut due = 0;
        for n in 0..5usize.pow(4) {
            let label = format!("pack {n}");
            let o = st
                .order_for(NewOrder {
                    label: &label,
                    ..pack(&sam)
                })
                .unwrap();
            let cs = format!("cs_{n}");
            let right = paid(&sam, &cs);
            let (mut granted, mut others) = (false, false);
            for step in (0..4).map(|i| n / 5usize.pow(i) % 5) {
                match step {
                    0 => st.order_opened(&o.id, &cs).unwrap(),
                    1 => st.order_refused(&o.id).unwrap(),
                    2 => {
                        let first = st.record_paid_order(DAEMON, &o.id, right).unwrap();
                        assert_eq!(first, !granted, "{n}");
                        if first {
                            due += 5_000;
                        }
                        granted = true;
                    }
                    3 => {
                        let wrong = NewPurchase {
                            amount_minor: 1,
                            ..right
                        };
                        assert_eq!(
                            code(st.record_paid_order(DAEMON, &o.id, wrong)),
                            "order_mismatch"
                        );
                    }
                    // Asked for again: never a second order of one unpaid.
                    _ => {
                        let before = st.order(&o.id).unwrap().unwrap();
                        let again = st
                            .order_for(NewOrder {
                                label: &label,
                                ..pack(&sam)
                            })
                            .unwrap();
                        let live = matches!(before.state, OrderState::New | OrderState::Open);
                        // One made since it was refused is the newer.
                        assert_eq!(again.id == o.id, live && !others, "{n}");
                        others |= again.id != o.id;
                    }
                }
                let now = st.order(&o.id).unwrap().unwrap();
                assert_eq!(now.state == OrderState::Paid, granted, "{n}");
                assert_eq!(st.week_usage_now(&sam).unwrap().purchased_milli, due, "{n}");
            }
        }
        let sum: i64 = st
            .purchases_of(&sam)
            .unwrap()
            .iter()
            .map(|p| p.credits_milli)
            .sum();
        assert_eq!(sum, due);
    }
}
