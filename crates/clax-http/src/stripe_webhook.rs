//! Stripe's signed webhook events: the check of the `Stripe-Signature`
//! header and the reading of a `checkout.session.completed` event into a
//! [`Checkout`].
//! It also reads a `charge.refunded` event into a [`Refund`].
//!
//! The scheme is Stripe's (docs.stripe.com/webhooks#verify-manually): the
//! header is `t=<unix seconds>,v1=<hex>[,v1=<hex>…]`; a `v1` is the
//! lowercase hex HMAC-SHA256, keyed by the endpoint's signing secret, of
//! `<t>.<raw body>`. An event is accepted only when one `v1` matches and
//! `t` is within [`TOLERANCE_SECS`] of the caller's clock, so a captured
//! request cannot be replayed later. The clock is a parameter: nothing
//! here reads one.

use crate::payments::{Checkout, HttpReply, PaymentError, read_stripe_session};
use serde_json::Value;
use sha2::{Digest, Sha256};

/// How far a header's timestamp may be from now, either way; Stripe's own
/// libraries default to five minutes.
// Stripe: https://docs.stripe.com/webhooks (timestamp tolerance, 5 min)
pub const TOLERANCE_SECS: i64 = 300;

/// Why a webhook is refused. None carries the secret or the signature.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WebhookError {
    /// No `Stripe-Signature` header, or one that does not parse.
    Header,
    /// No `v1` in the header matches the body under the secret.
    Signature,
    /// The timestamp is outside [`TOLERANCE_SECS`].
    Stale,
}

impl std::fmt::Display for WebhookError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            WebhookError::Header => "no usable Stripe-Signature header",
            WebhookError::Signature => "the signature does not match",
            WebhookError::Stale => "the signature's timestamp is out of tolerance",
        })
    }
}

impl std::error::Error for WebhookError {}

fn hmac_sha256(key: &[u8], msg: &[u8]) -> [u8; 32] {
    const BLOCK: usize = 64;
    let mut k = [0u8; BLOCK];
    if key.len() > BLOCK {
        k[..32].copy_from_slice(&Sha256::digest(key));
    } else {
        k[..key.len()].copy_from_slice(key);
    }
    let mut inner = Sha256::new();
    inner.update(k.map(|b| b ^ 0x36));
    inner.update(msg);
    let mut outer = Sha256::new();
    outer.update(k.map(|b| b ^ 0x5c));
    outer.update(inner.finalize());
    outer.finalize().into()
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes.iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

/// Equal without stopping at the first difference.
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |d, (x, y)| d | (x ^ y)) == 0
}

/// The `v1` signature Stripe sends for `body` at `timestamp`, as hex: what
/// a test signs its events with.
pub fn sign(secret: &str, timestamp: i64, body: &str) -> String {
    hex(&hmac_sha256(
        secret.as_bytes(),
        format!("{timestamp}.{body}").as_bytes(),
    ))
}

/// Checks `header` against the raw `body` under `secret`, at `now_secs`
/// (Unix seconds).
///
/// # Errors
/// See [`WebhookError`].
// Stripe: https://docs.stripe.com/webhooks (raw body; every v1 signature; constant-time compare)
pub fn verify(
    secret: &str,
    header: Option<&str>,
    body: &str,
    now_secs: i64,
) -> Result<(), WebhookError> {
    let header = header.ok_or(WebhookError::Header)?;
    let mut timestamp = None;
    let mut sigs = Vec::new();
    for part in header.split(',') {
        match part.trim().split_once('=') {
            Some(("t", v)) => timestamp = v.parse::<i64>().ok(),
            Some(("v1", v)) => sigs.push(v),
            _ => {}
        }
    }
    let t = timestamp.ok_or(WebhookError::Header)?;
    if sigs.is_empty() {
        return Err(WebhookError::Header);
    }
    let want = sign(secret, t, body);
    // Every candidate is compared, whether or not an earlier one matched.
    let ok = sigs
        .iter()
        .fold(false, |ok, s| same(s.as_bytes(), want.as_bytes()) | ok);
    if !ok {
        return Err(WebhookError::Signature);
    }
    if now_secs.abs_diff(t) > TOLERANCE_SECS.unsigned_abs() {
        return Err(WebhookError::Stale);
    }
    Ok(())
}

/// What a verified event is to Clax.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// A checkout the person completed. It may still be unpaid (a delayed
    /// payment method): the caller records only a [`Checkout::paid`] one.
    CheckoutCompleted(Checkout),
    /// A charge refunded in part or in full (`charge.refunded`).
    Refunded(Refund),
    /// A dispute opened or an early fraud warning
    /// (`charge.dispute.created`, `radar.early_fraud_warning.created`):
    /// kept and shown to the owner, nothing moved.
    Alert(Alert),
    /// An event type Clax does not act on; acknowledged and ignored.
    Other(String),
}

/// A refunded charge, read from a `charge.refunded` event.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refund {
    /// Stripe's ID for the charge.
    pub charge: String,
    /// The order the charge paid for, from the charge's metadata, which
    /// Stripe copies from the checkout's PaymentIntent; `None` for a
    /// charge that names none (another instance's, or a Payment Link's).
    pub order: Option<String>,
    /// The person the order is for, from the same metadata.
    pub person: Option<String>,
    /// Whether the charge is refunded in full: Stripe sets `refunded` only
    /// once the whole amount is refunded, and sends `charge.refunded` for
    /// each partial refund too.
    pub full: bool,
    /// What has been refunded of the charge so far, in all, and the
    /// charge's amount, in minor units: `amount_refunded` and `amount`.
    /// Each event carries the running total, so a later one covers an
    /// earlier one.
    pub refunded: Option<(i64, i64)>,
}

/// A warning about a payment, read from a `charge.dispute.created` or
/// `radar.early_fraud_warning.created` event. Neither object carries the
/// charge's metadata, so the order is named only when its own metadata
/// does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Alert {
    /// The event's type.
    pub kind: String,
    /// Stripe's ID for the disputed or warned charge.
    pub charge: String,
    pub payment_intent: Option<String>,
    pub order: Option<String>,
    /// The disputed amount, in the currency's minor unit (a warning has
    /// none).
    pub amount_minor: Option<i64>,
    pub currency: Option<String>,
    /// The dispute's `reason`, or the warning's `fraud_type`.
    pub reason: Option<String>,
    /// The deadline to submit evidence by (`evidence_details.due_by`),
    /// RFC 3339.
    pub due_by: Option<String>,
}

/// The two event types read as an [`Alert`].
pub const ALERT_KINDS: [&str; 2] = [
    "charge.dispute.created",
    "radar.early_fraud_warning.created",
];

/// Reads a dispute's or early fraud warning's object.
// Stripe: https://docs.stripe.com/api/disputes/object
// Stripe: https://docs.stripe.com/api/radar/early_fraud_warnings/object
fn read_alert(kind: &str, v: &Value) -> Result<Alert, PaymentError> {
    let want = if kind == "charge.dispute.created" {
        "dispute"
    } else {
        "radar.early_fraud_warning"
    };
    if v["object"] != want {
        return Err(PaymentError::Unreadable(format!("not a {want}")));
    }
    if v["livemode"] != false {
        return Err(PaymentError::Unreadable(
            "a live-mode payment, where only test mode is taken".into(),
        ));
    }
    let text = |v: &Value| v.as_str().filter(|s| !s.is_empty()).map(str::to_string);
    // `charge` and `payment_intent` are IDs, or objects when expanded.
    let id = |v: &Value| text(v).or_else(|| text(&v["id"]));
    let Some(charge) = id(&v["charge"]) else {
        return Err(PaymentError::Unreadable("no charge".into()));
    };
    Ok(Alert {
        kind: kind.to_string(),
        charge,
        payment_intent: id(&v["payment_intent"]),
        order: text(&v["metadata"]["order"]),
        amount_minor: v["amount"].as_i64(),
        currency: text(&v["currency"]),
        reason: text(&v["reason"]).or_else(|| text(&v["fraud_type"])),
        due_by: v["evidence_details"]["due_by"]
            .as_i64()
            .and_then(|t| chrono::DateTime::from_timestamp(t, 0))
            .map(|t| t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)),
    })
}

/// Reads a `charge.refunded` event's charge.
// Stripe: https://docs.stripe.com/api/charges/object#charge_object-refunded
fn read_refund(v: &Value) -> Result<Refund, PaymentError> {
    if v["object"] != "charge" {
        return Err(PaymentError::Unreadable("not a charge".into()));
    }
    let charge = match v["id"].as_str() {
        Some(id) if !id.is_empty() => id.to_string(),
        _ => return Err(PaymentError::Unreadable("no id".into())),
    };
    if v["livemode"] != false {
        return Err(PaymentError::Unreadable(
            "a live-mode charge, where only test mode is taken".into(),
        ));
    }
    let text = |v: &Value| v.as_str().filter(|s| !s.is_empty()).map(str::to_string);
    Ok(Refund {
        charge,
        order: text(&v["metadata"]["order"]),
        person: text(&v["metadata"]["person"]),
        full: v["refunded"] == true,
        // Stripe: https://docs.stripe.com/api/charges/object#charge_object-amount_refunded
        refunded: v["amount_refunded"].as_i64().zip(v["amount"].as_i64()),
    })
}

/// Reads a verified event's body.
///
/// # Errors
/// [`PaymentError::Unreadable`] for a body that is not an event, or whose
/// session is not a test-mode `checkout.session`.
/// Also for a refunded charge that is not a test-mode `charge` with an ID.
pub fn read_event(body: &str) -> Result<Event, PaymentError> {
    let v: Value = serde_json::from_str(body)
        .map_err(|_| PaymentError::Unreadable("the event is not JSON".into()))?;
    let Some(kind) = v["type"].as_str() else {
        return Err(PaymentError::Unreadable("the event has no type".into()));
    };
    // Stripe: https://docs.stripe.com/api/events/types#event_types-charge.refunded
    if kind == "charge.refunded" {
        return read_refund(&v["data"]["object"]).map(Event::Refunded);
    }
    if ALERT_KINDS.contains(&kind) {
        return read_alert(kind, &v["data"]["object"]).map(Event::Alert);
    }
    // Stripe: https://docs.stripe.com/checkout/fulfillment (completed and async_payment_succeeded)
    if kind != "checkout.session.completed" && kind != "checkout.session.async_payment_succeeded" {
        return Ok(Event::Other(kind.to_string()));
    }
    let object = v["data"]["object"].to_string();
    read_stripe_session(&HttpReply {
        status: 200,
        body: object,
        request_id: None,
    })
    .map(Event::CheckoutCompleted)
}

/// Which event a verified body is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EventRef {
    /// Stripe's ID for it: the same on every delivery of it.
    pub id: String,
    /// Its type.
    pub kind: String,
}

/// Reads a verified event's ID and type.
///
/// # Errors
/// [`PaymentError::Unreadable`] for a body that is not an event, or lacks
/// either.
pub fn read_event_ref(body: &str) -> Result<EventRef, PaymentError> {
    let v: Value = serde_json::from_str(body)
        .map_err(|_| PaymentError::Unreadable("the event is not JSON".into()))?;
    let named = |k: &str| match v[k].as_str() {
        Some(s) if !s.is_empty() => Ok(s.to_string()),
        _ => Err(PaymentError::Unreadable(format!("the event has no {k}"))),
    };
    Ok(EventRef {
        id: named("id")?,
        kind: named("type")?,
    })
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;
    use crate::payments::STRIPE_API_VERSION;

    // Not a real secret: Stripe's documentation names signing secrets
    // `whsec_…`; this one is built here and signs only these tests.
    fn secret() -> String {
        ["whsec", "for", "tests"].join("_")
    }

    const SESSION: &str = include_str!("payments/checkout.session.json");

    fn event(kind: &str, paid: bool) -> String {
        let mut s: Value = serde_json::from_str(SESSION).unwrap();
        s["id"] = "cs_test_a1".into();
        s["livemode"] = false.into();
        s["client_reference_id"] = "p_1".into();
        s["payment_status"] = if paid { "paid" } else { "unpaid" }.into();
        s["amount_total"] = 1000.into();
        s["currency"] = "usd".into();
        // Not converted: Stripe sends `currency_conversion: null` then, while
        // the published example fills it in with placeholder numbers.
        s["currency_conversion"] = Value::Null;
        s["metadata"] = serde_json::json!({"credits_milli": "1000000"});
        serde_json::json!({"id": "evt_1", "object": "event", "type": kind,
            "data": {"object": s}})
        .to_string()
    }

    #[test]
    fn hmac_matches_rfc_4231_case_2() {
        assert_eq!(
            hex(&hmac_sha256(b"Jefe", b"what do ya want for nothing?")),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
    }

    #[test]
    fn a_signed_event_in_tolerance_is_accepted() {
        let body = event("checkout.session.completed", true);
        let h = format!("t=1000,v1={}", sign(&secret(), 1000, &body));
        assert_eq!(verify(&secret(), Some(&h), &body, 1000 + 299), Ok(()));
        assert_eq!(verify(&secret(), Some(&h), &body, 1000 - 299), Ok(()));
    }

    #[test]
    fn an_unsigned_wrong_or_malformed_header_is_refused() {
        let body = event("checkout.session.completed", true);
        let good = sign(&secret(), 1000, &body);
        assert_eq!(
            verify(&secret(), None, &body, 1000),
            Err(WebhookError::Header)
        );
        for h in ["", "v1=abc", "t=1000", "t=x,v1=abc"] {
            assert_eq!(
                verify(&secret(), Some(h), &body, 1000),
                Err(WebhookError::Header),
                "{h}"
            );
        }
        let wrong = format!("t=1000,v1={}", sign("another", 1000, &body));
        assert_eq!(
            verify(&secret(), Some(&wrong), &body, 1000),
            Err(WebhookError::Signature)
        );
        let h = format!("t=1000,v1={good}");
        assert_eq!(
            verify(&secret(), Some(&h), "{}", 1000),
            Err(WebhookError::Signature)
        );
        // A different timestamp under the same signature.
        let h = format!("t=1001,v1={good}");
        assert_eq!(
            verify(&secret(), Some(&h), &body, 1001),
            Err(WebhookError::Signature)
        );
    }

    #[test]
    fn a_replay_outside_the_tolerance_is_refused_either_way() {
        let body = event("checkout.session.completed", true);
        let h = format!("t=1000,v1={}", sign(&secret(), 1000, &body));
        assert_eq!(
            verify(&secret(), Some(&h), &body, 1301),
            Err(WebhookError::Stale)
        );
        assert_eq!(
            verify(&secret(), Some(&h), &body, 699),
            Err(WebhookError::Stale)
        );
    }

    #[test]
    fn any_one_of_several_v1_signatures_will_do() {
        let body = event("checkout.session.completed", true);
        let h = format!("t=5,v1=00,v1={}", sign(&secret(), 5, &body));
        assert_eq!(verify(&secret(), Some(&h), &body, 5), Ok(()));
    }

    #[test]
    fn a_completed_checkout_reads_as_a_paid_checkout_for_a_person() {
        let Ok(Event::CheckoutCompleted(c)) =
            read_event(&event("checkout.session.completed", true))
        else {
            panic!("not a completed checkout");
        };
        assert!(c.paid);
        assert_eq!(c.id, "cs_test_a1");
        assert_eq!(c.person.as_deref(), Some("p_1"));
        assert_eq!(c.credits_milli, Some(1_000_000));
        assert_eq!(c.amount_minor, Some(1000));
        let Ok(Event::CheckoutCompleted(c)) =
            read_event(&event("checkout.session.completed", false))
        else {
            panic!();
        };
        assert!(!c.paid);
    }

    /// An event rendered at another API version is read by its fields, as
    /// one at [`STRIPE_API_VERSION`] is; one that lacks them is refused or
    /// grants nothing.
    #[test]
    fn an_events_api_version_is_not_checked_only_its_fields() {
        let mut v: Value =
            serde_json::from_str(&event("checkout.session.completed", true)).unwrap();
        let want = read_event(&v.to_string()).unwrap();
        for version in [STRIPE_API_VERSION, "2020-08-27", "2027-01-01.later"] {
            v["api_version"] = version.into();
            assert_eq!(read_event(&v.to_string()), Ok(want.clone()), "{version}");
        }
        v["data"]["object"]["payment_status"] = Value::Null;
        let Ok(Event::CheckoutCompleted(c)) = read_event(&v.to_string()) else {
            panic!("not a completed checkout");
        };
        assert!(!c.paid);
    }

    #[test]
    fn an_event_is_named_by_its_id_and_type() {
        let mut v: Value =
            serde_json::from_str(&event("checkout.session.completed", true)).unwrap();
        assert_eq!(
            read_event_ref(&v.to_string()),
            Ok(EventRef {
                id: "evt_1".into(),
                kind: "checkout.session.completed".into()
            })
        );
        for (key, had) in [("id", v["id"].clone()), ("type", v["type"].clone())] {
            for bad in [Value::Null, "".into(), 7.into()] {
                v[key] = bad;
                assert!(read_event_ref(&v.to_string()).is_err(), "{key}");
            }
            v[key] = had;
        }
        assert!(read_event_ref("not json").is_err());
    }

    fn refund_event(refunded: bool, metadata: Value) -> Value {
        serde_json::json!({"id": "evt_r1", "object": "event", "type": "charge.refunded",
            "data": {"object": {"id": "ch_test_1", "object": "charge", "livemode": false,
                "refunded": refunded, "amount": 1000, "amount_refunded": 1000,
                "metadata": metadata}}})
    }

    #[test]
    fn a_full_refund_names_its_charge_and_order() {
        let v = refund_event(
            true,
            serde_json::json!({"order": "ord_k1", "person": "p_1"}),
        );
        assert_eq!(
            read_event(&v.to_string()),
            Ok(Event::Refunded(Refund {
                charge: "ch_test_1".into(),
                order: Some("ord_k1".into()),
                person: Some("p_1".into()),
                full: true,
                refunded: Some((1000, 1000)),
            }))
        );
    }

    #[test]
    fn a_partial_refund_reads_as_not_full() {
        let mut v = refund_event(false, serde_json::json!({"order": "ord_k1"}));
        v["data"]["object"]["amount_refunded"] = 400.into();
        let Ok(Event::Refunded(r)) = read_event(&v.to_string()) else {
            panic!("not a refund");
        };
        assert!(!r.full);
        assert_eq!(r.refunded, Some((400, 1000)));
        assert_eq!(r.order.as_deref(), Some("ord_k1"));
        assert_eq!(r.person, None);
    }

    #[test]
    fn a_refund_without_metadata_names_no_order() {
        let mut v = refund_event(true, serde_json::json!({}));
        let Ok(Event::Refunded(r)) = read_event(&v.to_string()) else {
            panic!("not a refund");
        };
        assert_eq!((r.order, r.person), (None, None));
        v["data"]["object"]["metadata"] = Value::Null;
        let Ok(Event::Refunded(r)) = read_event(&v.to_string()) else {
            panic!("not a refund");
        };
        assert_eq!(r.order, None);
    }

    #[test]
    fn a_live_or_unnamed_refunded_charge_is_unreadable() {
        let good = refund_event(true, serde_json::json!({"order": "ord_k1"}));
        for (key, bad) in [
            ("livemode", Value::from(true)),
            ("livemode", Value::Null),
            ("id", Value::from("")),
            ("id", Value::Null),
            ("object", Value::from("refund")),
        ] {
            let mut v = good.clone();
            v["data"]["object"][key] = bad;
            assert!(read_event(&v.to_string()).is_err(), "{key}");
        }
    }

    /// Stripe's dispute and early fraud warning, in the shape its API
    /// reference gives them, read as alerts; a live one is refused.
    #[test]
    fn disputes_and_early_fraud_warnings_read_as_alerts() {
        use serde_json::json;
        let dispute = json!({"id": "evt_dp", "object": "event", "type": "charge.dispute.created",
            "data": {"object": {"id": "dp_1", "object": "dispute", "livemode": false,
            "amount": 1000, "currency": "usd", "charge": "ch_1", "payment_intent": "pi_1",
            "reason": "fraudulent", "status": "needs_response", "metadata": {},
            "evidence_details": {"due_by": 1767225600, "has_evidence": false}}}});
        assert_eq!(
            read_event(&dispute.to_string()),
            Ok(Event::Alert(Alert {
                kind: "charge.dispute.created".into(),
                charge: "ch_1".into(),
                payment_intent: Some("pi_1".into()),
                order: None,
                amount_minor: Some(1000),
                currency: Some("usd".into()),
                reason: Some("fraudulent".into()),
                due_by: Some("2026-01-01T00:00:00Z".into()),
            }))
        );
        let warning = json!({"id": "evt_efw", "object": "event",
            "type": "radar.early_fraud_warning.created",
            "data": {"object": {"id": "issfr_1", "object": "radar.early_fraud_warning",
            "livemode": false, "actionable": true, "charge": "ch_2",
            "payment_intent": "pi_2", "fraud_type": "made_with_stolen_card", "created": 1}}});
        let Ok(Event::Alert(a)) = read_event(&warning.to_string()) else {
            panic!("an alert");
        };
        assert_eq!(
            (
                a.charge.as_str(),
                a.reason.as_deref(),
                a.amount_minor,
                a.due_by
            ),
            ("ch_2", Some("made_with_stolen_card"), None, None)
        );
        let mut live = dispute.clone();
        live["data"]["object"]["livemode"] = json!(true);
        assert!(read_event(&live.to_string()).is_err());
        let mut no_charge = dispute;
        no_charge["data"]["object"]["charge"] = Value::Null;
        assert!(read_event(&no_charge.to_string()).is_err());
    }

    #[test]
    fn other_events_are_ignored_and_a_live_one_is_refused() {
        assert_eq!(
            read_event(&event("charge.updated", true)),
            Ok(Event::Other("charge.updated".into()))
        );
        let live = event("checkout.session.completed", true)
            .replace("\"livemode\":false", "\"livemode\":true");
        assert!(read_event(&live).is_err());
        assert!(read_event("not json").is_err());
    }
}
