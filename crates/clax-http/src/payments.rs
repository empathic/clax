//! Payments for ClaxBot's credits: one interface to a payment provider
//! ([`PaymentProvider`]), Stripe behind it ([`Stripe`]) and an in-process
//! provider for tests and development ([`FakePayments`]).
//!
//! Clax never sees a card. A purchase is a **checkout** the provider hosts:
//! Clax asks for one ([`PaymentProvider::create_checkout`]), sends the
//! person's browser to its `url`, and afterwards reads it back
//! ([`PaymentProvider::checkout`]) to learn whether it was paid. What a
//! paid checkout grants is carried on the checkout itself (the order, the
//! person and the credits, set when it was made), so a confirmation needs
//! nothing the browser says; the caller records it once, against that
//! order, with [`clax_store::Store::record_paid_order`], under the
//! checkout's ID.
//!
//! [`Stripe`] speaks Stripe's Checkout Sessions API
//! (`POST /v1/checkout/sessions`, `GET /v1/checkout/sessions/<id>`) over
//! an [`HttpSend`], which each target supplies: [`ReqwestSend`] natively,
//! the Worker its own. It is made only for Stripe's test mode
//! ([`Stripe::test_mode`]): a key that is not a test key is refused, and so
//! is a session Stripe marks `livemode`.

use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::Mutex;

/// Stripe's API.
pub const STRIPE_API_BASE: &str = "https://api.stripe.com";

/// The Stripe API version every request names, so an account's default
/// version does not choose how a session is made or read: the version of
/// the published OpenAPI spec `payments/checkout.session.json` comes from.
pub const STRIPE_API_VERSION: &str = "2026-09-30.endive";

/// What Stripe replaces with the session's ID in a `success_url`.
pub const CHECKOUT_ID_TEMPLATE: &str = "{CHECKOUT_SESSION_ID}";

/// A checkout to make.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewCheckout {
    /// The person key of who is buying.
    pub person: String,
    /// The credits a paid checkout grants.
    pub credits_milli: i64,
    /// The price, in the currency's minor unit.
    pub amount_minor: i64,
    /// The ISO 4217 code, lowercase.
    pub currency: String,
    /// The line the provider's page shows for what is bought.
    pub label: String,
    /// Where the provider sends the browser once paid; a
    /// [`CHECKOUT_ID_TEMPLATE`] in it becomes the checkout's ID.
    pub success_url: String,
    /// Where it sends the browser when the person backs out.
    pub cancel_url: String,
    /// Clax's ID of the order it is for ([`clax_store::orders`]), which the
    /// checkout carries back ([`Checkout::order`]). It names this request
    /// to the provider, so one sent twice makes one checkout.
    pub order: String,
}

/// A checkout, as the provider reports it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Checkout {
    /// The provider's ID of it: the reference a purchase is recorded under.
    pub id: String,
    /// The provider's page for it, while it is open.
    pub url: Option<String>,
    /// The provider holds the payment.
    pub paid: bool,
    /// The order it was made for.
    pub order: Option<String>,
    /// The person it was made for.
    pub person: Option<String>,
    /// The credits it grants once paid.
    pub credits_milli: Option<i64>,
    /// The total, in the currency's minor unit, once the provider has one.
    pub amount_minor: Option<i64>,
    pub currency: Option<String>,
}

/// Why a provider call gave no checkout. No variant carries the key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PaymentError {
    /// The key is not one this build may use (not a test-mode key).
    Key(&'static str),
    /// The request cannot be made as asked.
    Invalid(String),
    /// No answer came.
    Transport(String),
    /// The provider answered with an error.
    Refused {
        status: u16,
        code: Option<String>,
        message: String,
        /// Names the call to the provider's support ([`HttpReply`]).
        request_id: Option<String>,
    },
    /// The provider's answer is not a checkout this build reads.
    Unreadable(String),
}

impl std::fmt::Display for PaymentError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PaymentError::Key(m) => write!(f, "the payment key is refused: {m}"),
            PaymentError::Invalid(m) => write!(f, "the checkout cannot be made: {m}"),
            PaymentError::Transport(m) => write!(f, "the payment provider did not answer: {m}"),
            PaymentError::Refused {
                status,
                message,
                request_id,
                ..
            } => {
                write!(f, "the payment provider answered {status}: {message}")?;
                match request_id {
                    Some(id) => write!(f, " (request {id})"),
                    None => Ok(()),
                }
            }
            PaymentError::Unreadable(m) => {
                write!(f, "the payment provider's answer is not a checkout: {m}")
            }
        }
    }
}

impl std::error::Error for PaymentError {}

/// Stripe's name as purchases are recorded under it, by its checkouts and
/// by its signed events alike ([`PaymentProvider::name`]).
pub const STRIPE: &str = "stripe";

/// A payment provider.
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
pub trait PaymentProvider {
    /// The provider's name, as purchases are recorded under it (`stripe`).
    fn name(&self) -> &'static str;

    /// Makes a checkout for `new`.
    async fn create_checkout(&self, new: &NewCheckout) -> Result<Checkout, PaymentError>;

    /// Reads checkout `id` back.
    async fn checkout(&self, id: &str) -> Result<Checkout, PaymentError>;

    /// The order PaymentIntent `id` names in its metadata, read from the
    /// provider: `None` when it names none. A dispute or an early fraud
    /// warning names its charge and PaymentIntent, not the order.
    async fn payment_intent_order(&self, id: &str) -> Result<Option<String>, PaymentError>;
}

/// One HTTP request to a provider. `form` is an
/// `application/x-www-form-urlencoded` body.
#[derive(Clone, PartialEq, Eq)]
pub struct HttpRequest {
    pub method: &'static str,
    pub url: String,
    pub headers: Vec<(&'static str, String)>,
    pub form: Option<String>,
}

impl std::fmt::Debug for HttpRequest {
    /// Without the headers' values: one is the key.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let names: Vec<&str> = self.headers.iter().map(|h| h.0).collect();
        f.debug_struct("HttpRequest")
            .field("method", &self.method)
            .field("url", &self.url)
            .field("headers", &names)
            .field("form", &self.form)
            .finish()
    }
}

/// The answer to an [`HttpRequest`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HttpReply {
    pub status: u16,
    pub body: String,
    /// The answer's `Request-Id`, as [`request_id`] reads it.
    pub request_id: Option<String>,
}

/// A `Request-Id` header's value as it may be logged: up to 100 letters,
/// digits, `_` and `-`, else none.
pub fn request_id(header: Option<&str>) -> Option<String> {
    let id = header?;
    let plain = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b == b'-';
    (!id.is_empty() && id.len() <= 100 && id.bytes().all(plain)).then(|| id.to_string())
}

/// Sends an [`HttpRequest`], never following a redirect. `Err` when no
/// answer came; the message never holds a header.
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
pub trait HttpSend {
    async fn send(&self, req: HttpRequest) -> Result<HttpReply, String>;
}

/// [`HttpSend`] over reqwest: no redirects, ten seconds to connect, thirty
/// for the whole answer.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone)]
pub struct ReqwestSend {
    client: reqwest::Client,
}

#[cfg(not(target_arch = "wasm32"))]
impl ReqwestSend {
    /// # Panics
    /// When reqwest cannot build a client with its default TLS.
    pub fn new() -> ReqwestSend {
        ReqwestSend {
            client: reqwest::Client::builder()
                .connect_timeout(std::time::Duration::from_secs(10))
                .timeout(std::time::Duration::from_secs(30))
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .expect("a reqwest client with default TLS"),
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Default for ReqwestSend {
    fn default() -> ReqwestSend {
        ReqwestSend::new()
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[async_trait::async_trait]
impl HttpSend for ReqwestSend {
    async fn send(&self, req: HttpRequest) -> Result<HttpReply, String> {
        let method =
            reqwest::Method::from_bytes(req.method.as_bytes()).map_err(|e| e.to_string())?;
        let mut rb = self.client.request(method, &req.url);
        for (k, v) in &req.headers {
            rb = rb.header(*k, v);
        }
        if let Some(form) = req.form {
            rb = rb
                .header("content-type", "application/x-www-form-urlencoded")
                .body(form);
        }
        // reqwest's errors name the URL, never a header.
        let res = rb.send().await.map_err(|e| e.to_string())?;
        let status = res.status().as_u16();
        let id = res.headers().get("request-id");
        let request_id = request_id(id.and_then(|v| v.to_str().ok()));
        let body = res.text().await.map_err(|e| e.to_string())?;
        Ok(HttpReply {
            status,
            body,
            request_id,
        })
    }
}

/// Stripe, in test mode.
#[derive(Clone)]
pub struct Stripe<H> {
    key: String,
    base: String,
    http: H,
}

impl<H> std::fmt::Debug for Stripe<H> {
    /// Without the key.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Stripe").field("base", &self.base).finish()
    }
}

/// Whether `key` is a Stripe test-mode key: a secret or restricted key
/// whose prefix says so.
fn test_key(key: &str) -> bool {
    ["sk_test_", "rk_test_"]
        .iter()
        .any(|p| key.len() > p.len() && key.starts_with(p))
}

impl<H> Stripe<H> {
    /// Stripe at [`STRIPE_API_BASE`] with test-mode key `key`.
    ///
    /// # Errors
    /// [`PaymentError::Key`] for a key that is not a test-mode key.
    pub fn test_mode(key: String, http: H) -> Result<Stripe<H>, PaymentError> {
        Stripe::test_mode_at(key, STRIPE_API_BASE.to_string(), http)
    }

    /// [`Stripe::test_mode`] at another base URL (a local stand-in).
    ///
    /// # Errors
    /// [`PaymentError::Key`] for a key that is not a test-mode key.
    pub fn test_mode_at(key: String, base: String, http: H) -> Result<Stripe<H>, PaymentError> {
        if !test_key(&key) {
            return Err(PaymentError::Key("only a Stripe test-mode key is taken"));
        }
        Ok(Stripe {
            key,
            base: base.trim_end_matches('/').to_string(),
            http,
        })
    }

    fn auth(&self) -> (&'static str, String) {
        ("authorization", format!("Bearer {}", self.key))
    }

    fn version() -> (&'static str, String) {
        ("stripe-version", STRIPE_API_VERSION.to_string())
    }

    /// The request that makes a checkout for `new`: one payment of one
    /// line, the person as `client_reference_id`, and the person, the
    /// credits and the order in `metadata`, the order also its
    /// idempotency key.
    /// The order and the person are also in the PaymentIntent's
    /// `metadata`, so a refund of its charge names them.
    ///
    /// # Errors
    /// [`PaymentError::Invalid`] for credits or an amount below 1, or an
    /// empty person, currency, label, URL or order.
    pub fn create_request(&self, new: &NewCheckout) -> Result<HttpRequest, PaymentError> {
        let named = [
            &new.person,
            &new.currency,
            &new.label,
            &new.success_url,
            &new.cancel_url,
            &new.order,
        ];
        if new.credits_milli < 1 || new.amount_minor < 1 || named.iter().any(|s| s.is_empty()) {
            return Err(PaymentError::Invalid(
                "a checkout names its person, credits and price above 0, a currency, a label, \
                 where to return and an order"
                    .into(),
            ));
        }
        let form = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("mode", "payment")
            // Card only. From 2026-09-30.endive Checkout takes
            // `allowed_payment_method_types`, not `payment_method_types`
            // (https://docs.stripe.com/payments/payment-methods/integration-options).
            // It filters the methods Checkout computes but does not turn Link
            // off (https://docs.stripe.com/payments/link/checkout-link), whose
            // bank and Klarna rows the sandbox page still showed, so Link is
            // hidden for this session too.
            //
            // What this request controls: the card filter and Link's display.
            // What it cannot: Apple Pay and Google Pay. No Checkout Session
            // parameter turns them off; they follow the account's payment
            // method settings in the Stripe dashboard, or a
            // payment_method_configuration
            // (https://docs.stripe.com/payments/payment-method-configurations).
            // Neither needs a phone number.
            .append_pair("allowed_payment_method_types[0]", "card")
            .append_pair("wallet_options[link][display]", "never")
            // The buyer pays in the order's currency: with Adaptive Pricing
            // on for the account, Checkout would charge in the buyer's local
            // currency, and the session's total would no longer be the
            // order's (https://docs.stripe.com/payments/checkout/adaptive-pricing).
            // [`read_stripe_session`] also reads a converted session's
            // source amounts, should one come anyway.
            .append_pair("adaptive_pricing[enabled]", "false")
            .append_pair("success_url", &new.success_url)
            .append_pair("cancel_url", &new.cancel_url)
            .append_pair("client_reference_id", &new.person)
            .append_pair("line_items[0][quantity]", "1")
            .append_pair("line_items[0][price_data][currency]", &new.currency)
            .append_pair(
                "line_items[0][price_data][unit_amount]",
                &new.amount_minor.to_string(),
            )
            .append_pair("line_items[0][price_data][product_data][name]", &new.label)
            .append_pair("metadata[person]", &new.person)
            .append_pair("metadata[credits_milli]", &new.credits_milli.to_string())
            .append_pair("metadata[order]", &new.order)
            // The PaymentIntent carries the order and the person too, and
            // the Charge it creates copies them, so a `charge.refunded`
            // event names the order it refunds.
            // Stripe: https://docs.stripe.com/api/checkout/sessions/create#create_checkout_session-payment_intent_data-metadata
            // Stripe: https://docs.stripe.com/api/charges/object#charge_object-metadata
            .append_pair("payment_intent_data[metadata][order]", &new.order)
            .append_pair("payment_intent_data[metadata][person]", &new.person)
            .finish();
        Ok(HttpRequest {
            method: "POST",
            url: format!("{}/v1/checkout/sessions", self.base),
            headers: vec![
                self.auth(),
                Self::version(),
                // Stripe: https://docs.stripe.com/api/idempotent_requests (idempotency key)
                ("idempotency-key", new.order.clone()),
            ],
            form: Some(form),
        })
    }

    /// The request that reads checkout `id` back.
    ///
    /// # Errors
    /// [`PaymentError::Invalid`] for an ID that is not letters, digits and
    /// `_` (Stripe's are), so it names one path segment.
    pub fn read_request(&self, id: &str) -> Result<HttpRequest, PaymentError> {
        self.get("checkout/sessions", id, "not a checkout's ID")
    }

    /// The request that reads PaymentIntent `id`.
    ///
    /// # Errors
    /// As [`Stripe::read_request`].
    pub fn payment_intent_request(&self, id: &str) -> Result<HttpRequest, PaymentError> {
        // Stripe: https://docs.stripe.com/api/payment_intents/retrieve
        self.get("payment_intents", id, "not a PaymentIntent's ID")
    }

    fn get(&self, what: &str, id: &str, bad: &str) -> Result<HttpRequest, PaymentError> {
        if id.is_empty()
            || id.len() > 200
            || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        {
            return Err(PaymentError::Invalid(bad.into()));
        }
        Ok(HttpRequest {
            method: "GET",
            url: format!("{}/v1/{what}/{id}", self.base),
            headers: vec![self.auth(), Self::version()],
            form: None,
        })
    }
}

/// Reads Stripe's answer to a checkout request: a Checkout Session, or
/// Stripe's error object.
///
/// # Errors
/// [`PaymentError::Refused`] for a status outside 2xx, with Stripe's
/// `error.code` and `error.message` when it gave them;
/// [`PaymentError::Unreadable`] for a body that is not a
/// `checkout.session` with an ID, or one Stripe marks `livemode`.
pub fn read_stripe_session(reply: &HttpReply) -> Result<Checkout, PaymentError> {
    let v: Option<Value> = serde_json::from_str(&reply.body).ok();
    if !(200..300).contains(&reply.status) {
        let e = v.as_ref().map(|v| &v["error"]);
        let text = |k: &str| e.and_then(|e| e[k].as_str()).map(str::to_string);
        return Err(PaymentError::Refused {
            status: reply.status,
            code: text("code").or_else(|| text("type")),
            message: text("message").unwrap_or_else(|| "no message".into()),
            request_id: reply.request_id.clone(),
        });
    }
    let v = v.ok_or_else(|| PaymentError::Unreadable("not JSON".into()))?;
    if v["object"] != "checkout.session" {
        return Err(PaymentError::Unreadable("not a checkout.session".into()));
    }
    let Some(id) = v["id"].as_str() else {
        return Err(PaymentError::Unreadable("no id".into()));
    };
    if v["livemode"] != false {
        return Err(PaymentError::Unreadable(
            "a live-mode session, where only test mode is taken".into(),
        ));
    }
    let text = |v: &Value| v.as_str().map(str::to_string);
    // Adaptive Pricing: a converted session's `amount_total` and `currency`
    // are what the buyer paid in their own currency; `currency_conversion`
    // keeps the amount in the currency the session was made in, which is
    // what its order was priced in. A session that was not converted has none.
    let conv = &v["currency_conversion"];
    let (amount_minor, currency) = if conv.is_object() {
        (
            conv["amount_total"].as_i64(),
            text(&conv["source_currency"]),
        )
    } else {
        (v["amount_total"].as_i64(), text(&v["currency"]))
    };
    Ok(Checkout {
        id: id.to_string(),
        url: text(&v["url"]),
        // Stripe: https://docs.stripe.com/checkout/fulfillment (grant only when payment_status is paid)
        paid: v["payment_status"] == "paid",
        order: text(&v["metadata"]["order"]),
        person: text(&v["client_reference_id"]).or_else(|| text(&v["metadata"]["person"])),
        // Stripe's metadata values are strings.
        credits_milli: v["metadata"]["credits_milli"]
            .as_str()
            .and_then(|s| s.parse().ok()),
        amount_minor,
        currency,
    })
}

/// Reads Stripe's answer to a PaymentIntent read: the order its
/// `metadata` names, if any.
///
/// # Errors
/// As [`read_stripe_session`], for a body that is not a `payment_intent`.
pub fn read_stripe_payment_intent_order(reply: &HttpReply) -> Result<Option<String>, PaymentError> {
    let v: Option<Value> = serde_json::from_str(&reply.body).ok();
    if !(200..300).contains(&reply.status) {
        let e = v.as_ref().map(|v| &v["error"]);
        let text = |k: &str| e.and_then(|e| e[k].as_str()).map(str::to_string);
        return Err(PaymentError::Refused {
            status: reply.status,
            code: text("code").or_else(|| text("type")),
            message: text("message").unwrap_or_else(|| "no message".into()),
            request_id: reply.request_id.clone(),
        });
    }
    let v = v.ok_or_else(|| PaymentError::Unreadable("not JSON".into()))?;
    if v["object"] != "payment_intent" {
        return Err(PaymentError::Unreadable("not a payment_intent".into()));
    }
    if v["livemode"] != false {
        return Err(PaymentError::Unreadable(
            "a live-mode PaymentIntent, where only test mode is taken".into(),
        ));
    }
    Ok(v["metadata"]["order"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_string))
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl<H: HttpSend + Send + Sync> PaymentProvider for Stripe<H> {
    fn name(&self) -> &'static str {
        STRIPE
    }

    async fn create_checkout(&self, new: &NewCheckout) -> Result<Checkout, PaymentError> {
        let req = self.create_request(new)?;
        let reply = self.http.send(req).await.map_err(PaymentError::Transport)?;
        read_stripe_session(&reply)
    }

    async fn checkout(&self, id: &str) -> Result<Checkout, PaymentError> {
        let req = self.read_request(id)?;
        let reply = self.http.send(req).await.map_err(PaymentError::Transport)?;
        read_stripe_session(&reply)
    }

    async fn payment_intent_order(&self, id: &str) -> Result<Option<String>, PaymentError> {
        let req = self.payment_intent_request(id)?;
        let reply = self.http.send(req).await.map_err(PaymentError::Transport)?;
        read_stripe_payment_intent_order(&reply)
    }
}

/// A payment provider in this process, for tests and development: it
/// keeps the checkouts it made, and one is paid when [`FakePayments::pay`]
/// says so, or at once when made by [`FakePayments::paying`]. A checkout's
/// `url` is its `success_url`, the ID filled in: the browser comes
/// straight back.
#[derive(Debug, Default)]
pub struct FakePayments {
    pay_at_once: bool,
    made: Mutex<BTreeMap<String, Checkout>>,
    intents: Mutex<BTreeMap<String, Option<String>>>,
}

impl FakePayments {
    /// One whose checkouts stay unpaid until [`FakePayments::pay`].
    pub fn new() -> FakePayments {
        FakePayments::default()
    }

    /// One whose checkouts are paid as they are made.
    pub fn paying() -> FakePayments {
        FakePayments {
            pay_at_once: true,
            ..FakePayments::default()
        }
    }

    /// Makes PaymentIntent `id`, naming `order` (or none) in its metadata.
    pub fn intent(&self, id: &str, order: Option<&str>) {
        self.intents
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id.into(), order.map(str::to_string));
    }

    fn made(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, Checkout>> {
        self.made.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Marks checkout `id` paid. Returns whether there is one.
    pub fn pay(&self, id: &str) -> bool {
        self.made().get_mut(id).map(|c| c.paid = true).is_some()
    }
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl PaymentProvider for FakePayments {
    fn name(&self) -> &'static str {
        "fake"
    }

    async fn create_checkout(&self, new: &NewCheckout) -> Result<Checkout, PaymentError> {
        let mut made = self.made();
        let id = format!("cs_test_fake_{}", new.order);
        let had = made.get(&id);
        let c = Checkout {
            url: Some(new.success_url.replace(CHECKOUT_ID_TEMPLATE, &id)),
            id: id.clone(),
            paid: had.map_or(self.pay_at_once, |c| c.paid),
            order: Some(new.order.clone()),
            person: Some(new.person.clone()),
            credits_milli: Some(new.credits_milli),
            amount_minor: Some(new.amount_minor),
            currency: Some(new.currency.clone()),
        };
        // The same request makes the same checkout, as an idempotency key
        // does at a provider, and the same key for another is refused.
        if had.is_some_and(|had| *had != c) {
            return Err(PaymentError::Refused {
                status: 400,
                code: Some("idempotency_error".into()),
                message: "the key was used for another checkout".into(),
                request_id: None,
            });
        }
        made.insert(id, c.clone());
        Ok(c)
    }

    async fn checkout(&self, id: &str) -> Result<Checkout, PaymentError> {
        self.made()
            .get(id)
            .cloned()
            .ok_or_else(|| PaymentError::Refused {
                status: 404,
                code: Some("resource_missing".into()),
                message: format!("No such checkout.session: {id}"),
                request_id: None,
            })
    }

    async fn payment_intent_order(&self, id: &str) -> Result<Option<String>, PaymentError> {
        self.intents
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(id)
            .cloned()
            .ok_or_else(|| PaymentError::Refused {
                status: 404,
                code: Some("resource_missing".into()),
                message: format!("No such payment_intent: {id}"),
                request_id: None,
            })
    }
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Stripe's own example of a Checkout Session: the `checkout.session`
    /// resource of `openapi/fixtures3.json` in github.com/stripe/openapi
    /// (master at 3ecf9b6dc639, read 2026-12-01), keys sorted. It is an
    /// open, unpaid session in test mode.
    const SESSION: &str = include_str!("payments/checkout.session.json");

    /// [`SESSION`] as Stripe returns it once paid, for the checkout
    /// [`new_checkout`] asks for: the fields a payment and the request set,
    /// changed on the published example, the rest as it is.
    fn paid_session() -> Value {
        let mut v: Value = serde_json::from_str(SESSION).unwrap();
        v["payment_status"] = json!("paid");
        v["status"] = json!("complete");
        v["url"] = Value::Null;
        v["amount_total"] = json!(1000);
        v["currency"] = json!("usd");
        // Not converted: Stripe sends `currency_conversion: null` then, while
        // the published example fills it in with placeholder numbers.
        v["currency_conversion"] = Value::Null;
        v["client_reference_id"] = json!("u_77c0zz");
        v["metadata"] =
            json!({"person": "u_77c0zz", "credits_milli": "1000000", "order": "ord_k1"});
        v
    }

    fn new_checkout() -> NewCheckout {
        NewCheckout {
            person: "u_77c0zz".into(),
            credits_milli: 1_000_000,
            amount_minor: 1000,
            currency: "usd".into(),
            label: "1,000 ClaxBot credits".into(),
            success_url: format!("https://clax.example/me?paid={CHECKOUT_ID_TEMPLATE}"),
            cancel_url: "https://clax.example/me".into(),
            order: "ord_k1".into(),
        }
    }

    /// Answers every request with `reply`, keeping what was asked.
    struct Canned {
        reply: Result<HttpReply, String>,
        asked: Mutex<Vec<HttpRequest>>,
    }

    impl Canned {
        fn new(status: u16, body: &str) -> Canned {
            Canned {
                reply: Ok(HttpReply {
                    status,
                    body: body.to_string(),
                    request_id: Some("req_1".into()),
                }),
                asked: Mutex::default(),
            }
        }
    }

    #[async_trait::async_trait]
    impl HttpSend for &Canned {
        async fn send(&self, req: HttpRequest) -> Result<HttpReply, String> {
            self.asked.lock().unwrap().push(req);
            self.reply.clone()
        }
    }

    fn stripe(http: &Canned) -> Stripe<&Canned> {
        Stripe::test_mode("sk_test_x".into(), http).unwrap()
    }

    #[test]
    fn only_a_test_mode_key_is_taken_and_no_debug_shows_it() {
        let http = Canned::new(200, "{}");
        for key in ["sk_live_x", "rk_live_x", "pk_test_x", "sk_test_", ""] {
            assert_eq!(
                Stripe::test_mode(key.into(), &http).err(),
                Some(PaymentError::Key("only a Stripe test-mode key is taken")),
                "{key}"
            );
        }
        let key = ["rk", "test", "secretpart"].join("_");
        let s = Stripe::test_mode(key.clone(), &http).unwrap();
        assert!(!format!("{s:?}").contains("secretpart"));
        let req = s.read_request("cs_test_a1").unwrap();
        assert!(!format!("{req:?}").contains("secretpart"));
        assert_eq!(req.headers[0].1, format!("Bearer {key}"));
    }

    #[test]
    fn the_create_request_is_one_payment_carrying_the_person_and_the_credits() {
        let http = Canned::new(200, "{}");
        let req = stripe(&http).create_request(&new_checkout()).unwrap();
        assert_eq!(
            (req.method, req.url.as_str()),
            ("POST", "https://api.stripe.com/v1/checkout/sessions")
        );
        assert_eq!(
            req.headers,
            [
                ("authorization", "Bearer sk_test_x".to_string()),
                ("stripe-version", "2026-09-30.endive".to_string()),
                ("idempotency-key", "ord_k1".to_string())
            ]
        );
        let form: Vec<(String, String)> =
            url::form_urlencoded::parse(req.form.as_deref().unwrap().as_bytes())
                .into_owned()
                .collect();
        let want = [
            ("mode", "payment"),
            ("allowed_payment_method_types[0]", "card"),
            ("wallet_options[link][display]", "never"),
            ("adaptive_pricing[enabled]", "false"),
            (
                "success_url",
                "https://clax.example/me?paid={CHECKOUT_SESSION_ID}",
            ),
            ("cancel_url", "https://clax.example/me"),
            ("client_reference_id", "u_77c0zz"),
            ("line_items[0][quantity]", "1"),
            ("line_items[0][price_data][currency]", "usd"),
            ("line_items[0][price_data][unit_amount]", "1000"),
            (
                "line_items[0][price_data][product_data][name]",
                "1,000 ClaxBot credits",
            ),
            ("metadata[person]", "u_77c0zz"),
            ("metadata[credits_milli]", "1000000"),
            ("metadata[order]", "ord_k1"),
            ("payment_intent_data[metadata][order]", "ord_k1"),
            ("payment_intent_data[metadata][person]", "u_77c0zz"),
        ];
        let want: Vec<(String, String)> = want
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        assert_eq!(form, want);

        // Nothing to grant, nothing to pay, or nowhere to return.
        for bad in [
            NewCheckout {
                credits_milli: 0,
                ..new_checkout()
            },
            NewCheckout {
                amount_minor: 0,
                ..new_checkout()
            },
            NewCheckout {
                success_url: String::new(),
                ..new_checkout()
            },
        ] {
            assert!(matches!(
                stripe(&http).create_request(&bad),
                Err(PaymentError::Invalid(_))
            ));
        }
    }

    #[test]
    fn a_checkout_id_names_one_path_segment() {
        let http = Canned::new(200, "{}");
        let s = stripe(&http);
        let id = "cs_test_a1YS1URlnyQCN5fUUduORoQ7Pw41PJqDWkIVQCpJPqkfIhd6tVY8XB1OLY";
        assert_eq!(
            s.read_request(id).unwrap().url,
            format!("https://api.stripe.com/v1/checkout/sessions/{id}")
        );
        assert_eq!(
            s.read_request(id).unwrap().headers,
            [
                ("authorization", "Bearer sk_test_x".to_string()),
                ("stripe-version", "2026-09-30.endive".to_string()),
            ]
        );
        for bad in ["", "cs_test/../x", "cs_test?x=1", "cs test", "cs_test#a"] {
            assert!(
                matches!(s.read_request(bad), Err(PaymentError::Invalid(_))),
                "{bad}"
            );
        }
    }

    #[test]
    fn stripes_example_session_reads_as_an_open_unpaid_checkout() {
        let c = read_stripe_session(&HttpReply {
            status: 200,
            body: SESSION.into(),
            request_id: None,
        })
        .unwrap();
        assert_eq!(
            c,
            Checkout {
                id: "cs_test_a1YS1URlnyQCN5fUUduORoQ7Pw41PJqDWkIVQCpJPqkfIhd6tVY8XB1OLY".into(),
                url: Some(
                    "https://checkout.stripe.com/pay/c/cs_test_a1YS1URlnyQCN5fUUduORoQ7Pw41PJqDWkIVQCpJPqkfIhd6tVY8XB1OLY"
                        .into()
                ),
                paid: false,
                order: None,
                person: None,
                credits_milli: None,
                // The published example carries a `currency_conversion`
                // (placeholder numbers), so its source amount is what is read.
                amount_minor: Some(1117121693),
                currency: Some("usd".into()),
            }
        );
    }

    #[tokio::test]
    async fn a_paid_session_reads_as_paid_with_what_it_grants() {
        let http = Canned::new(200, &paid_session().to_string());
        let s = stripe(&http);
        let made = s.create_checkout(&new_checkout()).await.unwrap();
        let read = s.checkout(&made.id).await.unwrap();
        assert_eq!(made, read);
        assert!(read.paid && read.url.is_none());
        assert_eq!(read.order.as_deref(), Some("ord_k1"));
        assert_eq!(read.person.as_deref(), Some("u_77c0zz"));
        assert_eq!(
            (
                read.credits_milli,
                read.amount_minor,
                read.currency.as_deref()
            ),
            (Some(1_000_000), Some(1000), Some("usd"))
        );
        let asked = http.asked.lock().unwrap();
        assert_eq!(
            (asked[0].method, asked[1].method, asked[1].form.as_ref()),
            ("POST", "GET", None)
        );
    }

    #[test]
    fn a_converted_paid_session_reads_in_the_orders_currency() {
        let mut v = paid_session();
        v["currency"] = json!("eur");
        v["amount_total"] = json!(930);
        v["currency_conversion"] = json!({
            "amount_subtotal": 1000,
            "amount_total": 1000,
            "fx_rate": "0.93",
            "source_currency": "usd"
        });
        let c = read_stripe_session(&HttpReply {
            status: 200,
            body: v.to_string(),
            request_id: None,
        })
        .unwrap();
        assert!(c.paid);
        assert_eq!(
            (c.amount_minor, c.currency.as_deref()),
            (Some(1000), Some("usd"))
        );
    }

    #[tokio::test]
    async fn an_error_a_live_session_and_no_answer_give_no_checkout() {
        // Stripe's error object, as its API reference shows one.
        let refused = json!({"error": {"type": "invalid_request_error", "code": "resource_missing",
            "message": "No such checkout.session: cs_test_gone", "param": "session"}});
        let http = Canned::new(404, &refused.to_string());
        assert_eq!(
            stripe(&http).checkout("cs_test_gone").await,
            Err(PaymentError::Refused {
                status: 404,
                code: Some("resource_missing".into()),
                message: "No such checkout.session: cs_test_gone".into(),
                request_id: Some("req_1".into()),
            })
        );
        // Only a plain Request-Id is kept, for the log.
        assert_eq!(request_id(Some("req_aB-1")).as_deref(), Some("req_aB-1"));
        let long = "r".repeat(101);
        for id in [None, Some(""), Some("req 1\nWARN"), Some(long.as_str())] {
            assert_eq!(request_id(id), None, "{id:?}");
        }
        // A body that is no JSON, on an error status and on success.
        let http = Canned::new(502, "Bad Gateway");
        assert!(matches!(
            stripe(&http).checkout("cs_test_a1").await,
            Err(PaymentError::Refused {
                status: 502,
                code: None,
                ..
            })
        ));
        let http = Canned::new(200, "ok");
        assert!(matches!(
            stripe(&http).checkout("cs_test_a1").await,
            Err(PaymentError::Unreadable(_))
        ));
        // Another object, and a live-mode session.
        let http = Canned::new(200, r#"{"object": "payment_intent", "id": "pi_1"}"#);
        assert!(matches!(
            stripe(&http).checkout("cs_test_a1").await,
            Err(PaymentError::Unreadable(_))
        ));
        let mut live = paid_session();
        live["livemode"] = json!(true);
        let http = Canned::new(200, &live.to_string());
        assert!(matches!(
            stripe(&http).checkout("cs_test_a1").await,
            Err(PaymentError::Unreadable(_))
        ));
        // No answer.
        let http = Canned {
            reply: Err("connection refused".into()),
            asked: Mutex::default(),
        };
        assert_eq!(
            stripe(&http).checkout("cs_test_a1").await,
            Err(PaymentError::Transport("connection refused".into()))
        );
    }

    #[tokio::test]
    async fn the_fake_keeps_its_checkouts_and_pays_when_told() {
        let fake = FakePayments::new();
        let c = fake.create_checkout(&new_checkout()).await.unwrap();
        assert_eq!(c.id, "cs_test_fake_ord_k1");
        assert_eq!(
            c.url.as_deref(),
            Some("https://clax.example/me?paid=cs_test_fake_ord_k1")
        );
        assert!(!c.paid);
        // The same request makes the same checkout.
        assert_eq!(fake.create_checkout(&new_checkout()).await.unwrap(), c);
        assert!(fake.pay(&c.id) && !fake.pay("cs_test_fake_none"));
        let read = fake.checkout(&c.id).await.unwrap();
        assert!(read.paid);
        assert_eq!(
            (read.person.as_deref(), read.credits_milli),
            (Some("u_77c0zz"), Some(1_000_000))
        );
        assert!(matches!(
            fake.checkout("cs_test_fake_none").await,
            Err(PaymentError::Refused { status: 404, .. })
        ));
        // One that pays as it makes.
        let paying = FakePayments::paying();
        assert!(paying.create_checkout(&new_checkout()).await.unwrap().paid);
    }
}
