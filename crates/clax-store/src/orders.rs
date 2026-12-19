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

/// The note of an alert whose PaymentIntent no paid order had kept when
/// it came: [`Store::recent_payment_alerts`] finds its order once one has.
const NO_ORDER_KEPT_ITS_INTENT: &str = "no paid order here has its PaymentIntent";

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
        self.order_for_within(o, None)
            .map(|r| r.expect("no limit refuses").0)
    }

    /// [`Store::order_for`], making a new order only while `within` allows
    /// it: fewer than `per_person` of the person's orders and fewer than
    /// `overall` of all orders made in the last hour. A reused order is
    /// not counted. `Ok(Ok((order, made)))`, `made` when the order is new;
    /// `Ok(Err(_))` names the limit reached; nothing is
    /// written then. The orders table is what is counted, so the count
    /// holds across restarts and every server of the store.
    ///
    /// # Errors
    /// As [`Store::order_for`].
    pub fn order_for_within(
        &self,
        o: NewOrder<'_>,
        within: Option<clax_core::config::CheckoutLimits>,
    ) -> Result<std::result::Result<(Order, bool), OrderLimit>> {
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
                return Ok(Ok((had, false)));
            }
            if let Some(l) = within {
                let hour = stamp(now - Duration::hours(1));
                let all: u32 = tx.query_row(
                    "SELECT COUNT(*) FROM credit_orders WHERE at >= ?1",
                    params![hour],
                    |r| r.get(0),
                )?;
                if all >= l.overall {
                    return Ok(Err(OrderLimit::Overall { started: all }));
                }
                let (mine, oldest): (u32, Option<String>) = tx.query_row(
                    "SELECT COUNT(*), MIN(at) FROM credit_orders WHERE person = ?1 AND at >= ?2",
                    params![o.person, hour],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )?;
                if mine >= l.per_person {
                    let back = oldest
                        .and_then(|t| chrono::DateTime::parse_from_rfc3339(&t).ok())
                        .map_or(3600, |t| {
                            (t.with_timezone(&chrono::Utc) + Duration::hours(1) - now)
                                .num_seconds()
                                .max(1)
                        });
                    return Ok(Err(OrderLimit::Person {
                        retry_after_s: back as u64,
                    }));
                }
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
            Ok(Ok((order, true)))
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

    /// Records that the provider's event `event` told of the payment `p`
    /// for order `id`, which [`Store::record_paid_event`] refused with
    /// `code`: paid, and nothing granted, for the owner to settle by hand.
    /// Returns whether it was new; the same event again is skipped.
    ///
    /// # Errors
    /// The store's.
    pub fn record_payment_refusal(
        &self,
        id: &str,
        p: NewPurchase<'_>,
        event: PaymentEvent<'_>,
        code: &str,
    ) -> Result<bool> {
        self.with_tx(|tx| {
            let n = tx.execute(
                "INSERT INTO payment_refusals (provider, event_id, kind, provider_ref,
                     order_id, code, person, credits_milli, amount_minor, currency, at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                params![
                    p.provider,
                    event.id,
                    event.kind,
                    p.provider_ref,
                    id,
                    code,
                    p.person,
                    p.credits_milli,
                    p.amount_minor,
                    p.currency,
                    stamp(self.now_utc())
                ],
            )?;
            Ok(n == 1)
        })
    }

    /// The most recent [`Store::record_payment_refusal`] rows, newest first.
    ///
    /// # Errors
    /// The store's.
    pub fn recent_payment_refusals(&self, limit: usize) -> Result<Vec<PaymentRefusal>> {
        self.with_read(|c| {
            Ok(c.prepare_cached(
                "SELECT provider, event_id, kind, provider_ref, order_id, code, person,
                        credits_milli, amount_minor, currency, at
                 FROM payment_refusals
                 ORDER BY at DESC, provider DESC, event_id DESC LIMIT ?1",
            )?
            .query_map(params![i64::try_from(limit).unwrap_or(i64::MAX)], |r| {
                Ok(PaymentRefusal {
                    provider: r.get(0)?,
                    event_id: r.get(1)?,
                    kind: r.get(2)?,
                    provider_ref: r.get(3)?,
                    order_id: r.get(4)?,
                    code: r.get(5)?,
                    person: r.get(6)?,
                    credits_milli: r.get(7)?,
                    amount_minor: r.get(8)?,
                    currency: r.get(9)?,
                    at: r.get(10)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?)
        })
    }

    /// Records the provider's warning `a` about a payment (a dispute or an
    /// early fraud warning) for the owner, against the paid order that
    /// kept its PaymentIntent, else the order it names when that one is
    /// here and kept no other: the order's person is kept with it. Returns
    /// whether it was new; the same event again is skipped. Moves no
    /// credits.
    ///
    /// # Errors
    /// The store's.
    pub fn record_payment_alert(&self, a: &NewPaymentAlert<'_>) -> Result<bool> {
        let at = stamp(self.now_utc());
        self.with_tx(|tx| {
            // The paid order that kept the alert's PaymentIntent
            // ([`Store::keep_order_payment_intent`]) comes first, since
            // the provider set it; an order the event names in its
            // metadata is used only when it agrees, and else when no
            // order kept the PaymentIntent and the named one kept no
            // other. When they disagree, or no order is here, the row is
            // kept without one and says why.
            let by_intent: Option<String> = match a.payment_intent {
                Some(pi) => tx
                    .prepare_cached("SELECT id FROM credit_orders WHERE payment_intent = ?1")?
                    .query_row(params![pi], |r| r.get(0))
                    .optional()?,
                None => None,
            };
            let (order, note) = match (a.order, by_intent) {
                (Some(named), Some(kept)) if named != kept => (
                    None,
                    Some(format!(
                        "it names order {named}, but its PaymentIntent is order {kept}'s"
                    )),
                ),
                (_, Some(kept)) => match order_in(tx, &kept)? {
                    Some(o) => (Some(o), None),
                    None => (None, Some(format!("order {kept} is not here"))),
                },
                (Some(named), None) => {
                    let other: Option<String> = match a.payment_intent {
                        Some(_) => tx
                            .prepare_cached(
                                "SELECT payment_intent FROM credit_orders WHERE id = ?1",
                            )?
                            .query_row(params![named], |r| r.get::<_, Option<String>>(0))
                            .optional()?
                            .flatten(),
                        None => None,
                    };
                    match (order_in(tx, named)?, other) {
                        (Some(_), Some(_)) => (
                            None,
                            Some(format!(
                                "it names order {named}, which kept another PaymentIntent"
                            )),
                        ),
                        (Some(o), None) => (Some(o), None),
                        (None, _) => (None, Some(format!("order {named} is not here"))),
                    }
                }
                (None, None) if a.payment_intent.is_some() => {
                    (None, Some(NO_ORDER_KEPT_ITS_INTENT.into()))
                }
                (None, None) => (None, Some("it names no order or PaymentIntent".into())),
            };
            let n = tx.execute(
                "INSERT INTO payment_alerts (provider, event_id, kind, charge, payment_intent,
                     order_id, person, amount_minor, currency, reason, due_by, order_note, at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
                params![
                    a.provider,
                    a.event_id,
                    a.kind,
                    a.charge,
                    a.payment_intent,
                    order.as_ref().map(|o| o.id.as_str()),
                    order.as_ref().map(|o| o.person.as_str()),
                    a.amount_minor,
                    a.currency,
                    a.reason,
                    a.due_by,
                    note,
                    at,
                ],
            )?;
            Ok(n == 1)
        })
    }

    /// Whether a payment for order `id` was refused and kept for the owner
    /// ([`Store::record_payment_refusal`]): paid at the provider, nothing
    /// granted, the order left as it was.
    ///
    /// # Errors
    /// The store's.
    pub fn order_has_refusal(&self, id: &str) -> Result<bool> {
        self.with_read(|c| {
            Ok(
                c.prepare_cached("SELECT 1 FROM payment_refusals WHERE order_id = ?1 LIMIT 1")?
                    .exists(params![id])?,
            )
        })
    }

    /// The `limit` newest payment alerts, newest first
    /// ([`Store::record_payment_alert`]). An alert kept without an order
    /// because no order had kept its PaymentIntent yet (it came before its
    /// checkout was recorded, or before orders kept one) is shown against
    /// the order that keeps it now. Alerts are never changed, so this is
    /// found when they are read. One kept without an order for another
    /// reason, such as naming a different order, stays without.
    ///
    /// # Errors
    /// The store's.
    pub fn recent_payment_alerts(&self, limit: usize) -> Result<Vec<PaymentAlert>> {
        self.with_read(|c| {
            Ok(c.prepare_cached(
                "SELECT a.provider, a.event_id, a.kind, a.charge, a.payment_intent,
                        COALESCE(a.order_id, o.id), COALESCE(a.person, o.person),
                        a.amount_minor, a.currency, a.reason, a.due_by,
                        CASE WHEN o.id IS NULL THEN a.order_note END, a.at
                 FROM payment_alerts a
                 LEFT JOIN credit_orders o
                   ON a.order_id IS NULL AND o.payment_intent = a.payment_intent
                  AND (a.order_note IS NULL OR a.order_note = ?2)
                 ORDER BY a.at DESC, a.provider DESC, a.event_id DESC LIMIT ?1",
            )?
            .query_map(
                params![
                    i64::try_from(limit).unwrap_or(i64::MAX),
                    NO_ORDER_KEPT_ITS_INTENT
                ],
                |r| {
                    Ok(PaymentAlert {
                        provider: r.get(0)?,
                        event_id: r.get(1)?,
                        kind: r.get(2)?,
                        charge: r.get(3)?,
                        payment_intent: r.get(4)?,
                        order_id: r.get(5)?,
                        person: r.get(6)?,
                        amount_minor: r.get(7)?,
                        currency: r.get(8)?,
                        reason: r.get(9)?,
                        due_by: r.get(10)?,
                        order_note: r.get(11)?,
                        at: r.get(12)?,
                    })
                },
            )?
            .collect::<rusqlite::Result<_>>()?)
        })
    }

    // Stripe: https://docs.stripe.com/checkout/fulfillment (one fulfil function for the webhook and the return page)
    /// Keeps `payment_intent` as paid order `id`'s PaymentIntent, which a
    /// dispute or an early fraud warning names in place of the order
    /// ([`Store::record_payment_alert`]). Returns whether it was kept now:
    /// an order not paid, or one that already has one, is left as it is.
    ///
    /// # Errors
    /// The store's, and the order's refusal of a PaymentIntent another
    /// order already has.
    pub fn keep_order_payment_intent(&self, id: &str, payment_intent: &str) -> Result<bool> {
        if payment_intent.is_empty() {
            return Ok(false);
        }
        self.with_tx(|tx| {
            let n = tx.execute(
                "UPDATE credit_orders SET payment_intent = ?2
                 WHERE id = ?1 AND state = 'paid' AND payment_intent IS NULL",
                params![id, payment_intent],
            )?;
            Ok(n == 1)
        })
    }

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

/// A payment the provider told of that was refused, as
/// [`Store::record_payment_refusal`] recorded it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PaymentRefusal {
    pub provider: String,
    pub event_id: String,
    pub kind: String,
    pub provider_ref: String,
    /// The order the checkout named.
    pub order_id: String,
    /// Why it was refused: `order_mismatch`.
    pub code: String,
    pub person: String,
    pub credits_milli: i64,
    pub amount_minor: i64,
    pub currency: String,
    pub at: String,
}

/// Why [`Store::order_for_within`] made no order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OrderLimit {
    /// The person made their hourly number; the next is in this long.
    Person { retry_after_s: u64 },
    /// All people together made the hourly ceiling (`started` orders).
    Overall { started: u32 },
}

/// A provider's warning about a payment, to record
/// ([`Store::record_payment_alert`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewPaymentAlert<'a> {
    pub provider: &'a str,
    pub event_id: &'a str,
    /// `charge.dispute.created` or `radar.early_fraud_warning.created`.
    pub kind: &'a str,
    pub charge: &'a str,
    pub payment_intent: Option<&'a str>,
    /// The order the event names, if any; kept only when it is here and
    /// agrees with the order that kept `payment_intent`.
    pub order: Option<&'a str>,
    pub amount_minor: Option<i64>,
    pub currency: Option<&'a str>,
    /// The dispute's reason or the warning's fraud type.
    pub reason: Option<&'a str>,
    /// The deadline to answer a dispute by, RFC 3339.
    pub due_by: Option<&'a str>,
}

/// A recorded warning about a payment ([`Store::recent_payment_alerts`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PaymentAlert {
    pub provider: String,
    pub event_id: String,
    pub kind: String,
    pub charge: String,
    pub payment_intent: Option<String>,
    pub order_id: Option<String>,
    pub person: Option<String>,
    pub amount_minor: Option<i64>,
    pub currency: Option<String>,
    pub reason: Option<String>,
    pub due_by: Option<String>,
    /// Why no order is kept, when none is.
    pub order_note: Option<String>,
    pub at: String,
}

fn mismatch(id: &str) -> CoreError {
    CoreError::invalid(
        "order_mismatch",
        format!("the checkout is not the one order {id} is for"),
    )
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
    fn new_orders_are_limited_by_person_and_in_all_over_the_last_hour() {
        let clock = Arc::new(ManualClock::at("2026-12-03T10:00:00Z"));
        let (_d, st) = store_with_clock(clock.clone());
        let sam = person(&st, "Sam", 1);
        let kim = person(&st, "Kim", 2);
        let ana = person(&st, "Ana", 3);
        let within = Some(clax_core::config::CheckoutLimits {
            per_person: 2,
            per_address: 100,
            overall: 4,
        });
        let start = |p: &str| st.order_for_within(pack(p), within).unwrap();
        // Made, then reused (not counted again).
        let (first, made) = start(&sam).unwrap();
        assert!(made);
        assert_eq!(start(&sam).unwrap(), (first, false));
        clock.advance(11 * 60);
        assert!(start(&sam).unwrap().1);
        clock.advance(11 * 60);
        // Sam's two are 22 and 11 minutes old: the next frees in 38.
        assert_eq!(
            start(&sam),
            Err(OrderLimit::Person {
                retry_after_s: 38 * 60
            })
        );
        assert!(start(&kim).unwrap().1);
        clock.advance(11 * 60);
        assert!(start(&kim).unwrap().1);
        clock.advance(11 * 60);
        // Four in the hour: nobody starts one, Ana included.
        assert_eq!(start(&ana), Err(OrderLimit::Overall { started: 4 }));
        assert_eq!(st.recent_orders(100).unwrap().len(), 4);
        // An hour after the first, Sam's first is out of every count.
        clock.advance(17 * 60);
        assert!(start(&ana).unwrap().1);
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

    /// A dispute is kept once, against its order and person when the order
    /// is here, named by the event or found by the PaymentIntent it kept
    /// when paid; one with no order here is kept without, saying why;
    /// neither moves credits, and a row is not changed or removed.
    #[test]
    fn a_payment_alert_is_kept_once_against_its_order_when_here() {
        let (_d, st) = store();
        let sam = person(&st, "Sam", 1);
        let o = st.order_for(pack(&sam)).unwrap();
        // An order keeps its PaymentIntent once paid, and only one.
        assert!(!st.keep_order_payment_intent(&o.id, "pi_1").unwrap());
        assert!(
            st.record_paid_order(DAEMON, &o.id, paid(&sam, "cs_1"))
                .unwrap()
        );
        assert!(st.keep_order_payment_intent(&o.id, "pi_1").unwrap());
        assert!(!st.keep_order_payment_intent(&o.id, "pi_1").unwrap());
        assert!(!st.keep_order_payment_intent(&o.id, "pi_2").unwrap());
        assert!(
            st.with_tx(|tx| Ok(tx.execute(
                "UPDATE credit_orders SET payment_intent = 'pi_2' WHERE id = ?1",
                params![o.id]
            )?))
            .is_err()
        );
        let granted = st.week_usage_now(&sam).unwrap().purchased_milli;
        let dispute = NewPaymentAlert {
            provider: "stripe",
            event_id: "evt_dp1",
            kind: "charge.dispute.created",
            charge: "ch_1",
            payment_intent: Some("pi_1"),
            order: Some(&o.id),
            amount_minor: Some(250),
            currency: Some("usd"),
            reason: Some("fraudulent"),
            due_by: Some("2026-12-30T00:00:00Z"),
        };
        assert!(st.record_payment_alert(&dispute).unwrap());
        assert!(!st.record_payment_alert(&dispute).unwrap());
        let warning = NewPaymentAlert {
            event_id: "evt_efw1",
            kind: "radar.early_fraud_warning.created",
            order: Some("ord_elsewhere"),
            due_by: None,
            ..dispute.clone()
        };
        assert!(st.record_payment_alert(&warning).unwrap());
        let by_intent = NewPaymentAlert {
            event_id: "evt_efw2",
            order: None,
            ..warning.clone()
        };
        assert!(st.record_payment_alert(&by_intent).unwrap());
        let unknown = NewPaymentAlert {
            event_id: "evt_efw3",
            payment_intent: Some("pi_elsewhere"),
            ..by_intent.clone()
        };
        assert!(st.record_payment_alert(&unknown).unwrap());
        let bare = NewPaymentAlert {
            event_id: "evt_efw4",
            payment_intent: None,
            ..by_intent.clone()
        };
        assert!(st.record_payment_alert(&bare).unwrap());
        let rows = st.recent_payment_alerts(10).unwrap();
        assert_eq!(rows.len(), 5);
        let kept = rows.iter().find(|r| r.event_id == "evt_dp1").unwrap();
        assert_eq!(
            (
                kept.order_id.as_deref(),
                kept.person.as_deref(),
                kept.due_by.as_deref()
            ),
            (
                Some(o.id.as_str()),
                Some(sam.as_str()),
                Some("2026-12-30T00:00:00Z")
            )
        );
        let other = rows.iter().find(|r| r.event_id == "evt_efw1").unwrap();
        assert_eq!(
            (
                other.order_id.as_deref(),
                other.person.as_deref(),
                other.order_note.as_deref()
            ),
            (
                None,
                None,
                Some(format!(
                    "it names order ord_elsewhere, but its PaymentIntent is order {}'s",
                    o.id
                ))
            )
        );
        let note = |id: &str| {
            let r = rows.iter().find(|r| r.event_id == id).unwrap();
            (r.order_id.clone(), r.person.clone(), r.order_note.clone())
        };
        assert_eq!(
            note("evt_efw2"),
            (Some(o.id.clone()), Some(sam.clone()), None)
        );
        assert_eq!(
            note("evt_efw3"),
            (
                None,
                None,
                Some("no paid order here has its PaymentIntent".into())
            )
        );
        assert_eq!(
            note("evt_efw4"),
            (
                None,
                None,
                Some("it names no order or PaymentIntent".into())
            )
        );
        assert_eq!(kept.order_note, None);
        assert_eq!(st.week_usage_now(&sam).unwrap().purchased_milli, granted);
        assert!(
            st.with_tx(|tx| Ok(tx.execute("DELETE FROM payment_alerts", [])?))
                .is_err()
        );
    }

    /// A stale order in an alert's metadata does not move it to another
    /// person's order: the order that kept its PaymentIntent wins, and
    /// when the two disagree the alert is kept without an order.
    #[test]
    fn a_payment_alert_goes_by_its_payment_intent_over_a_stale_order() {
        let (_d, st) = store();
        let sam = person(&st, "Sam", 1);
        let ana = person(&st, "Ana", 2);
        let a = st.order_for(pack(&sam)).unwrap();
        let b = st.order_for(pack(&ana)).unwrap();
        assert!(
            st.record_paid_order(DAEMON, &a.id, paid(&sam, "cs_a"))
                .unwrap()
        );
        assert!(
            st.record_paid_order(DAEMON, &b.id, paid(&ana, "cs_b"))
                .unwrap()
        );
        assert!(st.keep_order_payment_intent(&a.id, "pi_a").unwrap());
        assert!(st.keep_order_payment_intent(&b.id, "pi_b").unwrap());
        fn alert<'a>(
            event_id: &'a str,
            payment_intent: Option<&'a str>,
            order: Option<&'a str>,
        ) -> NewPaymentAlert<'a> {
            NewPaymentAlert {
                provider: "stripe",
                event_id,
                kind: "charge.dispute.created",
                charge: "ch_a",
                payment_intent,
                order,
                amount_minor: Some(250),
                currency: Some("usd"),
                reason: Some("fraudulent"),
                due_by: None,
            }
        }
        // A's PaymentIntent with B named: kept without an order.
        assert!(
            st.record_payment_alert(&alert("evt_ab", Some("pi_a"), Some(&b.id)))
                .unwrap()
        );
        // A's PaymentIntent, A named: A's.
        assert!(
            st.record_payment_alert(&alert("evt_aa", Some("pi_a"), Some(&a.id)))
                .unwrap()
        );
        // An unknown PaymentIntent naming B, which kept another: none.
        assert!(
            st.record_payment_alert(&alert("evt_xb", Some("pi_x"), Some(&b.id)))
                .unwrap()
        );
        // No PaymentIntent, B named: B's.
        assert!(
            st.record_payment_alert(&alert("evt_nb", None, Some(&b.id)))
                .unwrap()
        );
        let rows = st.recent_payment_alerts(10).unwrap();
        let got = |id: &str| {
            let r = rows.iter().find(|r| r.event_id == id).unwrap();
            (r.order_id.clone(), r.person.clone(), r.order_note.clone())
        };
        assert_eq!(
            got("evt_ab"),
            (
                None,
                None,
                Some(format!(
                    "it names order {}, but its PaymentIntent is order {}'s",
                    b.id, a.id
                ))
            )
        );
        assert_eq!(got("evt_aa"), (Some(a.id.clone()), Some(sam.clone()), None));
        assert_eq!(
            got("evt_xb"),
            (
                None,
                None,
                Some(format!(
                    "it names order {}, which kept another PaymentIntent",
                    b.id
                ))
            )
        );
        assert_eq!(got("evt_nb"), (Some(b.id.clone()), Some(ana.clone()), None));
    }

    /// An alert that came before its order kept its PaymentIntent, or
    /// before orders kept one at all, is shown against that order once it
    /// does; the row itself is not changed.
    #[test]
    fn a_payment_alert_kept_before_its_order_is_shown_against_it_later() {
        let (_d, st) = store();
        let sam = person(&st, "Sam", 1);
        let o = st.order_for(pack(&sam)).unwrap();
        assert!(
            st.record_paid_order(DAEMON, &o.id, paid(&sam, "cs_1"))
                .unwrap()
        );
        let early = NewPaymentAlert {
            provider: "stripe",
            event_id: "evt_early",
            kind: "radar.early_fraud_warning.created",
            charge: "ch_1",
            payment_intent: Some("pi_late"),
            order: None,
            amount_minor: None,
            currency: None,
            reason: Some("card_never_received"),
            due_by: None,
        };
        assert!(st.record_payment_alert(&early).unwrap());
        // As kept before migration 81: no order and no note.
        st.with_tx(|tx| {
            Ok(tx.execute(
                "INSERT INTO payment_alerts (provider, event_id, kind, charge, payment_intent,
                     at) VALUES ('stripe', 'evt_old', 'charge.dispute.created', 'ch_1',
                     'pi_late', '2026-12-01T00:00:00Z')",
                [],
            )?)
        })
        .unwrap();
        let shown = |st: &Store, id: &str| {
            let rows = st.recent_payment_alerts(10).unwrap();
            let r = rows.into_iter().find(|r| r.event_id == id).unwrap();
            (r.order_id, r.person, r.order_note)
        };
        assert_eq!(
            shown(&st, "evt_early"),
            (None, None, Some(NO_ORDER_KEPT_ITS_INTENT.into()))
        );
        assert_eq!(shown(&st, "evt_old"), (None, None, None));
        assert!(st.keep_order_payment_intent(&o.id, "pi_late").unwrap());
        for id in ["evt_early", "evt_old"] {
            assert_eq!(
                shown(&st, id),
                (Some(o.id.clone()), Some(sam.clone()), None)
            );
        }
        // The rows themselves still have no order.
        let stored: i64 = st
            .with_read(|c| {
                Ok(c.query_row(
                    "SELECT COUNT(*) FROM payment_alerts WHERE order_id IS NULL",
                    [],
                    |r| r.get(0),
                )?)
            })
            .unwrap();
        assert_eq!(stored, 2);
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

    /// A refused payment is kept for the owner, once per event, and grants
    /// nothing.
    #[test]
    fn a_refused_payment_is_kept_once_and_grants_nothing() {
        let (_d, st) = store();
        let sam = person(&st, "Sam", 1);
        let o = st.order_for(pack(&sam)).unwrap();
        let wrong = NewPurchase {
            amount_minor: 1,
            ..paid(&sam, "cs_1")
        };
        let done = PaymentEvent {
            id: "evt_1",
            kind: "checkout.session.completed",
        };
        assert_eq!(
            code(st.record_paid_event(DAEMON, &o.id, wrong, done)),
            "order_mismatch"
        );
        assert!(st.recent_payment_refusals(10).unwrap().is_empty());
        assert!(
            st.record_payment_refusal(&o.id, wrong, done, "order_mismatch")
                .unwrap()
        );
        assert!(
            !st.record_payment_refusal(&o.id, wrong, done, "order_mismatch")
                .unwrap()
        );
        let rows = st.recent_payment_refusals(10).unwrap();
        assert_eq!(rows.len(), 1);
        let r = &rows[0];
        assert_eq!(
            (r.event_id.as_str(), r.order_id.as_str(), r.code.as_str()),
            ("evt_1", o.id.as_str(), "order_mismatch")
        );
        assert_eq!((r.provider_ref.as_str(), r.amount_minor), ("cs_1", 1));
        assert_eq!(r.person, sam);
        assert!(events(&st).is_empty());
        assert_eq!(st.week_usage_now(&sam).unwrap().purchased_milli, 0);
        assert_eq!(st.order(&o.id).unwrap().unwrap().state, OrderState::New);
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
        let refusal = PaymentEvent {
            id: "evt_r",
            ..done
        };
        st.record_payment_refusal(&o.id, paid(&sam, "cs_r"), refusal, "order_mismatch")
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
            "DELETE FROM payment_refusals".into(),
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
        for col in [
            "provider",
            "event_id",
            "kind",
            "provider_ref",
            "order_id",
            "code",
            "at",
        ] {
            refused.push(format!("UPDATE payment_refusals SET {col} = 'x'"));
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
        // A refusal written again is skipped, not replaced.
        let kept = st.recent_payment_refusals(10).unwrap();
        st.with_tx(|tx| {
            Ok(tx.execute(
                "INSERT OR REPLACE INTO payment_refusals SELECT provider, event_id, kind, 'cs_9', order_id, code, person, 9, 9, currency, at FROM payment_refusals",
                [],
            )?)
        })
        .unwrap();
        assert_eq!(st.recent_payment_refusals(10).unwrap(), kept);
        assert_eq!(kept.len(), 1);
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
