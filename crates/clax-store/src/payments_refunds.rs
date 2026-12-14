//! Admin refunds of paid orders and manual credit adjustments.
//!
//! Neither needs a schema change: both are recorded as audit events
//! (`admin.refund`, `admin.credits_adjust`) and read back through
//! `json_extract` over `audit_events.body`, same as `audit_query.rs` and
//! `artifacts.rs` already do elsewhere. `credits::purchased_in` folds
//! both into the purchased balance it already computes, so a refunded or
//! clawed-back balance is never spendable.

use super::Store;
use super::credits::purchased_in;
use super::orders::{Order, OrderState};
use super::roles::check_live_person;
use clax_core::audit::{AuditCtx, AuditKind, AuditRecord};
use clax_core::{CoreError, Result};
use rusqlite::{OptionalExtension, Transaction, params};

/// What refunding an order did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refunded {
    /// Credits clawed back from the person's purchased balance: the
    /// order's credits, or what was left of the balance, whichever is
    /// less.
    pub clawed_back_milli: i64,
    /// The order's credits above what was clawed back: already spent
    /// elsewhere, and not recovered by this refund.
    pub shortfall_milli: i64,
}

fn order_for_refund(tx: &Transaction<'_>, id: &str) -> Result<Order> {
    let o = super::orders::order_in(tx, id)?
        .ok_or_else(|| CoreError::invalid("unknown_order", "no order here is the checkout's"))?;
    if o.state != OrderState::Paid {
        return Err(CoreError::invalid(
            "not_paid",
            "only a paid order can be refunded",
        ));
    }
    Ok(o)
}

fn already_refunded(tx: &Transaction<'_>, order: &str) -> Result<bool> {
    Ok(tx
        .prepare_cached(
            "SELECT 1 FROM audit_events
             WHERE kind = 'admin.refund' AND json_extract(body, '$.order') = ?1",
        )?
        .query_row(params![order], |r| r.get::<_, i64>(0))
        .optional()?
        .is_some())
}

impl Store {
    /// Refunds paid order `id` through `refund_id` (the provider's id of
    /// the refund, recorded as a `payment_events` row so a retried call
    /// is a no-op, same as a provider's own idempotency), clawing back
    /// its credits from the person's purchased balance, never below
    /// zero, and recording `admin.refund {order, person,
    /// clawed_back_milli, shortfall_milli, refund_id}` under `ctx`.
    ///
    /// # Errors
    /// `unknown_order` for no such order; `not_paid` for one not paid;
    /// `already_refunded` for one already refunded here; the store's.
    pub fn admin_refund_order(
        &self,
        ctx: &AuditCtx,
        id: &str,
        refund_id: &str,
    ) -> Result<Refunded> {
        self.with_tx(|tx| {
            let o = order_for_refund(tx, id)?;
            if already_refunded(tx, id)? {
                return Err(CoreError::invalid(
                    "already_refunded",
                    "this order was already refunded",
                ));
            }
            let now = self.now();
            tx.execute(
                "INSERT INTO payment_events (provider, event_id, kind, provider_ref, at)
                 VALUES (?1, ?2, 'refund', ?3, ?4)",
                params![o.provider, refund_id, o.id, now],
            )?;
            let balance = purchased_in(tx, &o.person)?;
            let clawed_back = o.credits_milli.min(balance).max(0);
            let shortfall = o.credits_milli - clawed_back;
            let rec = AuditRecord::new(AuditKind::AdminRefund, now)
                .with("order", o.id.clone())
                .with("person", o.person.clone())
                .with("clawed_back_milli", clawed_back)
                .with("shortfall_milli", shortfall)
                .with("refund_id", refund_id);
            self.record_audit(tx, ctx, rec)?;
            Ok(Refunded {
                clawed_back_milli: clawed_back,
                shortfall_milli: shortfall,
            })
        })
    }

    /// Adjusts `person`'s credit balance by `delta_milli` (signed), for
    /// `reason` (required), recording `admin.credits_adjust {person,
    /// delta_milli, reason, balance_after_milli}` under `ctx`. Returns
    /// the balance after.
    ///
    /// # Errors
    /// `invalid_reason` for an empty or over-500-character reason;
    /// `invalid_adjustment` for a delta that would take the balance
    /// below zero; `NotFound` for no live person; the store's.
    pub fn admin_adjust_credits(
        &self,
        ctx: &AuditCtx,
        person: &str,
        delta_milli: i64,
        reason: &str,
    ) -> Result<i64> {
        let reason = reason.trim();
        if reason.is_empty() || reason.chars().count() > 500 {
            return Err(CoreError::invalid(
                "invalid_reason",
                "a credit adjustment names a reason, at most 500 characters",
            ));
        }
        self.with_tx(|tx| {
            check_live_person(tx, person)?;
            let before = purchased_in(tx, person)?;
            let after = before + delta_milli;
            if after < 0 {
                return Err(CoreError::invalid(
                    "invalid_adjustment",
                    "this would take the balance below zero",
                ));
            }
            let now = self.now();
            let rec = AuditRecord::new(AuditKind::AdminCreditsAdjust, now)
                .with("person", person)
                .with("delta_milli", delta_milli)
                .with("reason", reason)
                .with("balance_after_milli", after);
            self.record_audit(tx, ctx, rec)?;
            Ok(after)
        })
    }
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;
    use crate::credits::{KeySource, LINE_HARNESS_FEE, Metered, NewPurchase};
    use crate::orders::{NewOrder, PaymentEvent};
    use crate::roles::tests::person;
    use crate::test_util::{DAEMON, store_with_clock};
    use clax_core::working::ManualClock;
    use std::sync::Arc;

    fn paid_order(st: &Store, person: &str, credits_milli: i64) -> Order {
        let order = st
            .order_for(NewOrder {
                person,
                provider: "fake",
                credits_milli,
                amount_minor: 100,
                currency: "usd",
                label: "credits",
            })
            .unwrap();
        st.record_paid_event(
            DAEMON,
            &order.id,
            NewPurchase {
                person,
                provider: "fake",
                provider_ref: &order.id,
                credits_milli,
                amount_minor: 100,
                currency: "usd",
            },
            PaymentEvent {
                id: "evt_1",
                kind: "checkout.session.completed",
            },
        )
        .unwrap();
        st.order(&order.id).unwrap().unwrap()
    }

    #[test]
    fn refunds_unspent_credits_in_full() {
        let clock = Arc::new(ManualClock::at("2026-12-15T10:00:00Z"));
        let (_d, st) = store_with_clock(clock);
        let sam = person(&st, "Sam", 1);
        let order = paid_order(&st, &sam, 5_000);

        let r = st
            .admin_refund_order(DAEMON, &order.id, "re_test_fake_1")
            .unwrap();
        assert_eq!(r.clawed_back_milli, 5_000);
        assert_eq!(r.shortfall_milli, 0);
        assert_eq!(st.with_read(|c| purchased_in(c, &sam)).unwrap(), 0);
    }

    #[test]
    fn refund_reports_a_shortfall_for_spent_credits() {
        let clock = Arc::new(ManualClock::at("2026-12-15T10:00:00Z"));
        let (_d, st) = store_with_clock(clock);
        let sam = person(&st, "Sam", 1);
        let order = paid_order(&st, &sam, 5_000);
        st.charge(
            &sam,
            None,
            &[Metered::new(LINE_HARNESS_FEE, 1, KeySource::Instance)],
        )
        .unwrap();
        let left = st.with_read(|c| purchased_in(c, &sam)).unwrap();
        assert!(left > 0 && left < 5_000);

        let r = st
            .admin_refund_order(DAEMON, &order.id, "re_test_fake_1")
            .unwrap();
        assert_eq!(r.clawed_back_milli, left);
        assert_eq!(r.shortfall_milli, 5_000 - left);
    }

    #[test]
    fn refund_is_refused_twice() {
        let clock = Arc::new(ManualClock::at("2026-12-15T10:00:00Z"));
        let (_d, st) = store_with_clock(clock);
        let sam = person(&st, "Sam", 1);
        let order = paid_order(&st, &sam, 5_000);
        st.admin_refund_order(DAEMON, &order.id, "re_test_fake_1")
            .unwrap();
        let e = st
            .admin_refund_order(DAEMON, &order.id, "re_test_fake_1")
            .unwrap_err();
        assert!(matches!(
            e,
            CoreError::Invalid {
                code: "already_refunded",
                ..
            }
        ));
    }

    #[test]
    fn adjusts_credits_by_a_signed_delta() {
        let clock = Arc::new(ManualClock::at("2026-12-15T10:00:00Z"));
        let (_d, st) = store_with_clock(clock);
        let sam = person(&st, "Sam", 1);
        paid_order(&st, &sam, 5_000);

        let after = st
            .admin_adjust_credits(DAEMON, &sam, -2_000, "goodwill credit")
            .unwrap();
        assert_eq!(after, 3_000);
        let after = st
            .admin_adjust_credits(DAEMON, &sam, 1_000, "correction")
            .unwrap();
        assert_eq!(after, 4_000);
    }

    #[test]
    fn adjustment_is_refused_without_a_reason() {
        let clock = Arc::new(ManualClock::at("2026-12-15T10:00:00Z"));
        let (_d, st) = store_with_clock(clock);
        let sam = person(&st, "Sam", 1);
        let e = st
            .admin_adjust_credits(DAEMON, &sam, 100, "  ")
            .unwrap_err();
        assert!(matches!(
            e,
            CoreError::Invalid {
                code: "invalid_reason",
                ..
            }
        ));
    }

    #[test]
    fn adjustment_is_refused_past_zero() {
        let clock = Arc::new(ManualClock::at("2026-12-15T10:00:00Z"));
        let (_d, st) = store_with_clock(clock);
        let sam = person(&st, "Sam", 1);
        paid_order(&st, &sam, 1_000);
        let e = st
            .admin_adjust_credits(DAEMON, &sam, -2_000, "too much")
            .unwrap_err();
        assert!(matches!(
            e,
            CoreError::Invalid {
                code: "invalid_adjustment",
                ..
            }
        ));
    }
}
