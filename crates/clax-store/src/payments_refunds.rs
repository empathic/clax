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

/// The credits of `order` its refunds have reversed so far: clawed back
/// and shortfall alike, since both are the refunded share of its credits.
fn reversed(tx: &Transaction<'_>, order: &str) -> Result<i64> {
    Ok(tx
        .prepare_cached(
            "SELECT COALESCE(SUM(json_extract(body, '$.clawed_back_milli')
                               + json_extract(body, '$.shortfall_milli')), 0)
             FROM audit_events
             WHERE kind = 'admin.refund' AND json_extract(body, '$.order') = ?1",
        )?
        .query_row(params![order], |r| r.get::<_, i64>(0))
        .optional()?
        .unwrap_or(0))
}

/// What a refund of an order should have reversed in all.
enum Due {
    /// The order's credits.
    All,
    /// The share (amount refunded so far, amount charged) of them.
    Share(i64, i64),
    /// These credits more, by hand.
    Credits(i64),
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
        self.refund_order_share(ctx, id, refund_id, None)
    }

    /// Refunds the share of paid order `id` that its charge's provider
    /// has refunded so far, `refunded` = (cumulative amount refunded,
    /// the charge's amount), both in minor units; `None` is the whole
    /// order. What the order's earlier refunds reversed is not taken
    /// again: a partial refund then a full one, two partials, or the
    /// same event twice each take the order's credits at most once in
    /// all. Otherwise as [`Store::admin_refund_order`].
    ///
    /// # Errors
    /// As [`Store::admin_refund_order`]; `already_refunded` when this
    /// share was already reversed; `invalid_refund` for amounts that are
    /// not a share (below 1, or more refunded than charged).
    pub fn refund_order_share(
        &self,
        ctx: &AuditCtx,
        id: &str,
        refund_id: &str,
        refunded: Option<(i64, i64)>,
    ) -> Result<Refunded> {
        if let Some((done, of)) = refunded
            && (of < 1 || done < 1 || done > of)
        {
            return Err(CoreError::invalid(
                "invalid_refund",
                "a refund names an amount refunded from 1 up to what was charged",
            ));
        }
        self.refund_order(
            ctx,
            id,
            refund_id,
            refunded.map_or(Due::All, |(done, of)| Due::Share(done, of)),
        )
    }

    /// Takes back `credits_milli` more of paid order `id`'s credits by
    /// hand, for a refund whose amounts the provider's event did not
    /// carry: the owner's fix, recorded against the order as an
    /// `admin.refund` through `refund_id` like any other. A later refund
    /// of the order counts it, so a full refund after it takes only the
    /// rest. Never more than the order's credits in all.
    ///
    /// # Errors
    /// As [`Store::admin_refund_order`]; `invalid_refund` for credits
    /// below 1.
    pub fn refund_order_credits(
        &self,
        ctx: &AuditCtx,
        id: &str,
        refund_id: &str,
        credits_milli: i64,
    ) -> Result<Refunded> {
        if credits_milli < 1 {
            return Err(CoreError::invalid(
                "invalid_refund",
                "a refund by hand takes back at least 1 credit",
            ));
        }
        self.refund_order(ctx, id, refund_id, Due::Credits(credits_milli))
    }

    fn refund_order(
        &self,
        ctx: &AuditCtx,
        id: &str,
        refund_id: &str,
        due: Due,
    ) -> Result<Refunded> {
        self.with_tx(|tx| {
            let o = order_for_refund(tx, id)?;
            let before = reversed(tx, id)?;
            // What the order's refunds should have reversed in all once
            // this one is done: a share rounded down, so a partial refund
            // never takes more than its share.
            let due = match due {
                Due::All => o.credits_milli,
                Due::Share(done, of) => {
                    i64::try_from(i128::from(o.credits_milli) * i128::from(done) / i128::from(of))
                        .unwrap_or(o.credits_milli)
                }
                Due::Credits(c) => before.saturating_add(c).min(o.credits_milli),
            };
            let owed = due - before;
            if owed <= 0 {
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
            let clawed_back = owed.min(balance).max(0);
            let shortfall = owed - clawed_back;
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
    fn a_refund_by_hand_counts_toward_a_later_full_refund() {
        let clock = Arc::new(ManualClock::at("2026-12-15T10:00:00Z"));
        let (_d, st) = store_with_clock(clock);
        let sam = person(&st, "Sam", 1);
        let order = paid_order(&st, &sam, 10_000);

        // A partial refund whose amounts the event did not carry: the
        // owner takes back 3 credits by hand, against the order.
        let r = st
            .refund_order_credits(DAEMON, &order.id, "hand_re_1", 3_000)
            .unwrap();
        assert_eq!((r.clawed_back_milli, r.shortfall_milli), (3_000, 0));
        // The full refund that follows takes only the rest.
        let r = st
            .refund_order_share(DAEMON, &order.id, "evt_full", Some((100, 100)))
            .unwrap();
        assert_eq!((r.clawed_back_milli, r.shortfall_milli), (7_000, 0));
        assert_eq!(st.with_read(|c| purchased_in(c, &sam)).unwrap(), 0);
        // Nothing is left to take, by hand or otherwise.
        assert_eq!(
            refused(st.refund_order_credits(DAEMON, &order.id, "hand_re_2", 1_000)),
            "already_refunded"
        );
        assert_eq!(
            refused(st.refund_order_credits(DAEMON, &order.id, "hand_re_3", 0)),
            "invalid_refund"
        );
    }

    #[test]
    fn a_refund_by_hand_never_takes_more_than_the_order() {
        let clock = Arc::new(ManualClock::at("2026-12-15T10:00:00Z"));
        let (_d, st) = store_with_clock(clock);
        let sam = person(&st, "Sam", 1);
        let order = paid_order(&st, &sam, 5_000);
        let r = st
            .refund_order_share(DAEMON, &order.id, "evt_half", Some((50, 100)))
            .unwrap();
        assert_eq!(r.clawed_back_milli, 2_500);
        let r = st
            .refund_order_credits(DAEMON, &order.id, "hand_re_1", 9_000)
            .unwrap();
        assert_eq!((r.clawed_back_milli, r.shortfall_milli), (2_500, 0));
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
        // No weekly allowance, so the charge draws on the purchased balance.
        st.set_bot_settings(
            DAEMON,
            &[(
                crate::bot_settings::Setting::FreeWeeklyMilli,
                Some(serde_json::json!(0)),
            )],
        )
        .unwrap();
        st.charge(
            &sam,
            None,
            &[Metered::new(LINE_HARNESS_FEE, 1, KeySource::Instance)],
        )
        .unwrap();
        let left = st.with_read(|c| purchased_in(c, &sam)).unwrap();
        assert!(left > 0 && left < 5_000, "{left}");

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

    fn refused(r: Result<Refunded>) -> &'static str {
        match r {
            Err(CoreError::Invalid { code, .. }) => code,
            other => panic!("{other:?}"),
        }
    }

    /// Partial then full, two partials, and a replayed event: the order's
    /// credits are taken back at most once in all, each refund its share.
    #[test]
    fn refunds_take_the_cumulative_share_once() {
        let clock = Arc::new(ManualClock::at("2026-12-15T10:00:00Z"));
        let (_d, st) = store_with_clock(clock);
        let bal = |p: &str| st.with_read(|c| purchased_in(c, p)).unwrap();

        // Partial (30 of 100), then full.
        let sam = person(&st, "Sam", 1);
        let a = paid_order(&st, &sam, 5_000);
        let r = st
            .refund_order_share(DAEMON, &a.id, "evt_r1", Some((30, 100)))
            .unwrap();
        assert_eq!((r.clawed_back_milli, r.shortfall_milli), (1_500, 0));
        assert_eq!(bal(&sam), 3_500);
        // The same event again takes nothing.
        assert_eq!(
            refused(st.refund_order_share(DAEMON, &a.id, "evt_r1", Some((30, 100)))),
            "already_refunded"
        );
        let r = st
            .refund_order_share(DAEMON, &a.id, "evt_r2", Some((100, 100)))
            .unwrap();
        assert_eq!((r.clawed_back_milli, r.shortfall_milli), (3_500, 0));
        assert_eq!(bal(&sam), 0);
        // A full refund replayed, and the admin's own, take nothing more.
        assert_eq!(
            refused(st.refund_order_share(DAEMON, &a.id, "evt_r2", Some((100, 100)))),
            "already_refunded"
        );
        assert_eq!(
            refused(st.admin_refund_order(DAEMON, &a.id, "re_admin")),
            "already_refunded"
        );
    }

    /// Two partials (25, then 60 cumulative), each its own share; an older
    /// event arriving late takes nothing.
    #[test]
    fn two_partial_refunds_take_their_shares() {
        let clock = Arc::new(ManualClock::at("2026-12-15T10:00:00Z"));
        let (_d, st) = store_with_clock(clock);
        let bal = |p: &str| st.with_read(|c| purchased_in(c, p)).unwrap();
        let kim = person(&st, "Kim", 2);
        let b = paid_order(&st, &kim, 4_000);
        st.refund_order_share(DAEMON, &b.id, "evt_r3", Some((25, 100)))
            .unwrap();
        assert_eq!(bal(&kim), 3_000);
        let r = st
            .refund_order_share(DAEMON, &b.id, "evt_r4", Some((60, 100)))
            .unwrap();
        assert_eq!(r.clawed_back_milli, 1_400);
        assert_eq!(bal(&kim), 1_600);
        assert_eq!(
            refused(st.refund_order_share(DAEMON, &b.id, "evt_r3b", Some((25, 100)))),
            "already_refunded"
        );
        assert_eq!(
            refused(st.refund_order_share(DAEMON, &b.id, "evt_r5", Some((101, 100)))),
            "invalid_refund"
        );
        assert_eq!(bal(&kim), 1_600);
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
