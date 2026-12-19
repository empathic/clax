//! ClaxBot for the person (spec
//! `docs/superpowers/specs/2026-10-21-claxbot-design.md` §6.4, §7, §10):
//! their own ClaxBot state, key and usage, and runs.
//!
//! - `GET /api/me/bot` → the caller's state ([`me_view`]); `PUT
//!   /api/me/bot {use_own}`, `PUT /api/me/bot/key {key}` and `DELETE
//!   /api/me/bot/key` change their own key and answer the same. A key is
//!   write-only: no answer carries it.
//! - `GET /api/me/flags` → `{flags: {claxbot, claxbot_unenforced, claxbot_buy}}`:
//!   the caller's own flags, each person's defaults filled in (spec
//!   2026-10-29-feedback-loop-design §10.3).
//! - `GET /api/me/usage?week=<time>` → their runs and line totals of the
//!   week the time falls in (this week without it); on a hosted daemon a
//!   run's `artifact_title` only while its artifact is in their reach.
//! - `POST /api/bot/runs {thread_ids, artifact_id}` → `{run}`: a run of
//!   threads of an artifact, acting for the caller. Refused before any
//!   model call with 403 `no_flag`, `credits_exhausted`,
//!   `not_configured` or `model_not_priced`, recorded as `bot.refused`.
//! - `GET /api/bot/runs?artifact=<id>` → `{runs}` (no steps), `GET
//!   /api/bot/runs/<id>` → the run with its steps, `POST
//!   /api/bot/runs/<id>/cancel` → `{run}`, `GET /api/bot/runs/<id>/draft/…`
//!   → a stopped run's unpublished draft, read-only.
//!
//! Who may: the `/api/me` routes are the caller's own (the owner or a
//! connected person; agents 403 `not_for_agents`). A run is seen by the
//! person it acts for, by admins, and by anyone who may read its artifact
//! (read-only); stopped by the person it acts for and by admins; its draft
//! read by the person it acts for and by admins. On a hosted daemon an
//! admin whose own reach does not hold a run's artifact oversees it alone
//! ([`RunAccess::Overseer`]): its status, cost, person and times, and
//! stopping it. Each view is recorded
//! (`view.usage`, `view.run`) at most once in five minutes per viewer and
//! subject ([`clax_http::bot::ViewLimiter`]).

use super::artifacts::{body, path};
use axum::Json;
use axum::extract::rejection::{JsonRejection, PathRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use clax_bot::web::WebAccess;
use clax_core::ArtifactId;
use clax_core::CoreError;
use clax_core::audit::{AuditCtx, AuditKind};
use clax_http::agent::DeniedToGrants;
use clax_http::audit::DeferredAudit;
use clax_http::auth::Caller;
use clax_http::bot::{Bot, Names, may_use, person_of, record_view, role_of};
use clax_http::error::ApiError;
use clax_http::identity::Identity;
use clax_http::state::AppState;
use clax_http::viewer::SameOrigin;
use clax_store::Store;
use clax_store::bot_runs::{RequestKind, Run, RunStatus};
use clax_store::bot_settings::Setting;
use clax_store::credits::{KeySource, Unit};
use clax_store::roles::OWNER;
use clax_store::secrets::SecretSlot;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// The typical credits of one run when there are no finished runs to
/// take it from: 5 to 25 credits, in milli-credits.
pub const DEFAULT_ESTIMATE_MILLI: (i64, i64) = (5_000, 25_000);
/// How many finished runs an estimate is taken from.
const ESTIMATE_RUNS: u32 = 20;

/// Why ClaxBot may not start a run for a person now, or `None` when it
/// may: the instance runs it, the person's flag is on, they have credits
/// left (or are unenforced), a model key is set (theirs in use, the
/// environment's, or the instance's) and the model is priced. The code is
/// the one `bot.refused` and a refused send carry; a disabled instance is
/// `not_configured`.
///
/// # Errors
/// The store's.
pub fn refusal(st: &Store, bot: &Bot, person: &str) -> clax_core::Result<Option<&'static str>> {
    bot.refusal(st, person)
}

/// What `GET /api/me/bot`'s `unavailable_reason` says for refusal `code`.
fn unavailable(code: &str) -> &str {
    match code {
        "credits_exhausted" => "no_credits",
        other => other,
    }
}

/// The model a new run takes: `models.default` in effect.
fn model_of(st: &Store) -> clax_core::Result<String> {
    Ok(st
        .bot_setting(Setting::ModelDefault)?
        .as_str()
        .unwrap_or_default()
        .to_string())
}

/// The key `person`'s next run would run on, or `None` when none is set:
/// their own while set and in use (with a key-encryption key to open it),
/// else the instance's (the environment's, else the stored one).
///
/// # Errors
/// The store's.
pub fn key_source(st: &Store, bot: &Bot, person: &str) -> clax_core::Result<Option<KeySource>> {
    if bot.kek.is_some()
        && st
            .secret_meta(&SecretSlot::Own(person.into()))?
            .is_some_and(|m| m.use_own)
    {
        return Ok(Some(KeySource::Own));
    }
    if bot.env_key_for(st)?.is_some()
        || (bot.kek.is_some() && st.secret_meta(&SecretSlot::Instance)?.is_some())
    {
        return Ok(Some(KeySource::Instance));
    }
    Ok(None)
}

/// The 25th and 75th percentiles of `credits` (nearest rank), or `None`
/// for none.
fn quartiles(mut credits: Vec<i64>) -> Option<(i64, i64)> {
    if credits.is_empty() {
        return None;
    }
    credits.sort_unstable();
    let at = |p: usize| credits[((credits.len() - 1) * p).div_ceil(100)];
    Some((at(25), at(75)))
}

/// The typical credits of one run for `person`: from their last finished
/// runs, else the instance's, else [`DEFAULT_ESTIMATE_MILLI`].
fn estimate(st: &Store, person: &str) -> clax_core::Result<(i64, i64)> {
    if let Some(q) = quartiles(st.finished_run_credits(Some(person), ESTIMATE_RUNS)?) {
        return Ok(q);
    }
    Ok(quartiles(st.finished_run_credits(None, ESTIMATE_RUNS)?).unwrap_or(DEFAULT_ESTIMATE_MILLI))
}

/// Whether `caller` may export the Toolpath history (`GET
/// /api/toolpath/export`): the owner, and admins.
pub fn can_export(st: &Store, who: &Identity, caller: &Caller) -> clax_core::Result<bool> {
    Ok(super::toolpath::reads_history(who) || role_of(st, caller)?.is_admin())
}

/// `GET /api/me/bot`'s `web`: `on` is the person's own choice; `offered`
/// when the admin turned on an operation the host's source can perform,
/// and `operations {search, fetch}` which;
/// `why_off` names why web use is off for them now (`admin_off`,
/// `person_off`, `not_configured`) or is null. `prices` is what one search
/// (on the active provider's line) and one fetch cost them, in
/// milli-credits at their key source; null for a line that does not exist.
fn web_view(st: &Store, bot: &Bot, person: &str) -> clax_core::Result<Value> {
    let on =
        |s: Setting| -> clax_core::Result<bool> { Ok(st.bot_setting(s)?.as_bool() == Some(true)) };
    let configured = crate::bot::web_configured(st, bot)?;
    let operations = clax_bot::web::WebShape {
        search: on(Setting::WebSearchEnabled)? && configured.search,
        fetch: on(Setting::WebFetchEnabled)? && configured.fetch,
    };
    let why_off = match clax_bot::web::WebAccess::now(st, person, configured)? {
        clax_bot::web::WebAccess::Off(why) => json!(why.as_str()),
        clax_bot::web::WebAccess::On(_) => Value::Null,
    };
    let source = key_source(st, bot, person)?.unwrap_or(KeySource::Instance);
    let price = |line: String| -> clax_core::Result<Value> {
        if st.cost_line(&line)?.is_none() {
            return Ok(Value::Null);
        }
        Ok(json!(st.one_request_milli(&line, source)?))
    };
    let provider = st.bot_setting(Setting::WebSearchProvider)?;
    let search = price(format!(
        "web.search.{}",
        provider.as_str().unwrap_or("ceramic")
    ))?;
    Ok(json!({
        "on": st.web_choice(person)?,
        "offered": operations.any(),
        "operations": {"search": operations.search, "fetch": operations.fetch},
        "why_off": why_off,
        "prices": {"search_milli": search, "fetch_milli": price("web.fetch".into())?},
    }))
}

/// `GET /api/me/bot`'s answer for `person`.
///
/// # Errors
/// The store's.
pub fn me_view(
    st: &Store,
    bot: &Bot,
    who: &Identity,
    caller: &Caller,
    person: &str,
) -> clax_core::Result<Value> {
    let flags = st.flags_of(person)?;
    let refused = refusal(st, bot, person)?;
    let own = st.secret_meta(&SecretSlot::Own(person.into()))?;
    let base_url = st
        .bot_setting(clax_store::bot_settings::Setting::BaseUrl)?
        .as_str()
        .unwrap_or_default()
        .to_string();
    let mut names = Names::new(st);
    let (low, high) = estimate(st, person)?;
    let mut v = json!({
        "enabled": flags.claxbot,
        "unenforced": flags.claxbot_unenforced,
        "available": refused.is_none(),
        "role": role_of(st, caller)?.as_str(),
        "can_export": can_export(st, who, caller)?,
        "estimate_milli": {"low": low, "high": high},
        // The origin a key set now is bound to, and is only ever sent to.
        "provider_host": clax_core::config::key_host(&base_url),
        "key": {
            "own": match &own {
                Some(m) => clax_http::bot::key_info(&mut names, Some(m), &base_url, "your key")?,
                None => Value::Null,
            },
            "use_own": own.as_ref().is_some_and(|m| m.use_own),
        },
        "week": st.week_usage_now(person)?,
        "web": web_view(st, bot, person)?,
        "purchase": purchase_view(st, bot, flags.claxbot_buy)?,
    });
    if let Some(code) = refused {
        v["unavailable_reason"] = json!(unavailable(code));
    }
    Ok(v)
}

/// What the instance sells: `packs`, in order, each `{id, credits_milli,
/// amount_minor, currency, label}`; the first pack's fields are repeated
/// at the top for a page that knows one pack. `available` while the
/// instance sells and `may_buy` (the person's `claxbot_buy` flag).
fn purchase_view(
    _st: &Store,
    bot: &clax_http::bot::Bot,
    may_buy: bool,
) -> clax_core::Result<Value> {
    let pack = |p: &clax_http::bot::Pack| {
        json!({
            "id": p.id,
            "credits_milli": p.credits_milli,
            "amount_minor": p.amount_minor,
            "currency": p.currency,
            "label": p.label,
        })
    };
    let packs = clax_http::bot::sellable_packs(&bot.packs);
    let first = packs.first().cloned().unwrap_or_default();
    Ok(json!({
        "available": bot.payments.is_some() && may_buy,
        "provider": bot.payments.as_ref().map(|p| p.name()),
        "credits_milli": first.credits_milli,
        "amount_minor": first.amount_minor,
        "currency": first.currency,
        "label": first.label,
        "packs": packs.iter().map(pack).collect::<Vec<_>>(),
    }))
}

/// The caller's person key on a `/api/me` route.
async fn me(s: &AppState, d: &DeniedToGrants) -> Result<(Caller, String), ApiError> {
    d.refuse_agents()?;
    let caller = d.caller(s).await?;
    let person = may_use(&caller)?;
    Ok((caller, person))
}

/// `GET /api/me/bot` (see the module documentation).
pub async fn me_get(
    State(s): State<AppState>,
    d: DeniedToGrants,
    who: Identity,
) -> Result<Json<Value>, ApiError> {
    d.refuse_agents()?;
    let (caller, person) = me(&s, &d).await?;
    let bot = s.bot.clone();
    let v = s
        .store_call(move |st| me_view(st, &bot, &who, &caller, &person))
        .await?;
    Ok(Json(v))
}

/// `GET /api/me/flags` (see the module documentation).
pub async fn me_flags(
    State(s): State<AppState>,
    d: DeniedToGrants,
) -> Result<Json<Value>, ApiError> {
    d.refuse_agents()?;
    let (_, person) = me(&s, &d).await?;
    let flags = s.store_call(move |st| st.flags_of(&person)).await?;
    Ok(Json(json!({ "flags": flags })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MeBody {
    #[serde(default)]
    use_own: Option<bool>,
    #[serde(default)]
    web: Option<bool>,
}

/// `PUT /api/me/bot {use_own?, web?}`, at least one (else 400
/// `empty_request`): whether the caller's runs use their own key (404 when
/// they have none) and whether they allow ClaxBot the web tools.
pub async fn me_put(
    State(s): State<AppState>,
    d: DeniedToGrants,
    who: Identity,
    _o: SameOrigin,
    audit: DeferredAudit,
    req: Result<Json<MeBody>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    d.refuse_agents()?;
    let (caller, person) = me(&s, &d).await?;
    let b = body(req)?;
    if b.use_own.is_none() && b.web.is_none() {
        return Err(ApiError::bad_request(
            "empty_request",
            "give use_own, web or both",
        ));
    }
    let bot = s.bot.clone();
    let v = s
        .store_call(move |st| {
            let ctx = audit.resolve(st)?;
            // Everything that can refuse is checked before anything is
            // written, so a refused request changes nothing.
            if b.use_own.is_some() && st.secret_meta(&SecretSlot::Own(person.clone()))?.is_none() {
                return Err(CoreError::NotFound);
            }
            if let Some(on) = b.use_own {
                st.set_use_own(&ctx, &person, on)?;
            }
            if let Some(on) = b.web {
                st.set_web_choice(&ctx, &person, on)?;
            }
            me_view(st, &bot, &who, &caller, &person)
        })
        .await?;
    Ok(Json(v))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KeyBody {
    key: String,
}

impl KeyBody {
    /// The key given.
    pub(crate) fn key(&self) -> &str {
        &self.key
    }
}

/// `PUT /api/me/bot/key {key}`: seals the caller's own model key, in use
/// from now on.
pub async fn key_put(
    State(s): State<AppState>,
    d: DeniedToGrants,
    who: Identity,
    _o: SameOrigin,
    audit: DeferredAudit,
    req: Result<Json<KeyBody>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    d.refuse_agents()?;
    let (caller, person) = me(&s, &d).await?;
    let b = body(req)?;
    let bot = s.bot.clone();
    bot.kek()?;
    let v = s
        .store_call(move |st| {
            let ctx = audit.resolve(st)?;
            let kek = bot.kek.as_ref().ok_or(CoreError::NotFound)?;
            st.set_secret(&ctx, kek, &SecretSlot::Own(person.clone()), &b.key)?;
            me_view(st, &bot, &who, &caller, &person)
        })
        .await?;
    Ok(Json(v))
}

/// The provider this instance sells through, or 503
/// `payments_not_configured`.
fn payments(bot: &clax_http::bot::Bot) -> Result<clax_http::bot::Payments, ApiError> {
    bot.payments.clone().ok_or_else(|| {
        ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "payments_not_configured",
            "this instance does not sell ClaxBot credits",
        )
    })
}

fn payment_failed(e: clax_http::payments::PaymentError) -> ApiError {
    tracing::warn!(error = %e, "payment provider call failed");
    ApiError::new(
        StatusCode::BAD_GATEWAY,
        "payment_provider_error",
        "the payment provider did not give a checkout",
    )
}

/// `POST /api/me/bot/purchase {pack}` body: `pack` is the chosen pack's
/// id ([`clax_http::bot::Pack::id`]), and may be left out only where one
/// pack is sold.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PurchaseBody {
    #[serde(default)]
    pack: Option<String>,
}

/// The pack `id` names among `packs`, or the only one when `id` is `None`:
/// 400 `pack_required` when several are sold and none is named, 400
/// `unknown_pack` for an id none has. What is bought and granted is that
/// pack's, never a number the client sent.
fn chosen_pack<'a>(
    packs: &'a [clax_http::bot::Pack],
    id: Option<&str>,
) -> clax_core::Result<&'a clax_http::bot::Pack> {
    match (id, packs) {
        (None, [only]) => Ok(only),
        (None, _) => Err(CoreError::invalid(
            "pack_required",
            "choose which pack to buy",
        )),
        (Some(id), _) => packs
            .iter()
            .find(|p| p.id == id)
            .ok_or_else(|| CoreError::invalid("unknown_pack", "this instance sells no such pack")),
    }
}

/// `POST /api/me/bot/purchase {pack}`: writes an order of the chosen pack for the caller
/// ([`Store::order_for`]), makes a checkout for it and answers `{id, url}`; the browser goes to `url`, and comes
/// back to Settings, Buy ClaxBot credits with `?purchase=<id>`, which it
/// confirms, or with `?cancelled` when the person left without paying
/// (on a local daemon by way of [`super::buy_return`]).
pub async fn purchase_start(
    State(s): State<AppState>,
    d: DeniedToGrants,
    _o: SameOrigin,
    headers: axum::http::HeaderMap,
    extensions: axum::http::Extensions,
    req: Result<Json<PurchaseBody>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    d.refuse_agents()?;
    let (_caller, person) = me(&s, &d).await?;
    let b = body(req)?;
    let provider = payments(&s.bot)?;
    let who = person.clone();
    if !s.store_call(move |st| st.flags_of(&who)).await?.claxbot_buy {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "no_flag",
            "buying ClaxBot credits is not turned on for you",
        ));
    }
    if let Some(h) = &s.hosted
        && !h.serves_purchase_terms()
    {
        return Err(ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "purchase_terms_off",
            "buying ClaxBot credits is off until the purchase terms are published",
        ));
    }
    // Card testing runs through checkout creation: a hosted instance
    // limits new orders' checkouts by address (in memory) and by person
    // and in all (the store's orders of the last hour, which hold across
    // restarts), before any order is written or the provider asked. A
    // reused order is not counted: it makes no new checkout.
    let address = match &s.hosted {
        Some(h) => Some(h.checkout_gate(&headers, &extensions)?),
        None => None,
    };
    let within = s.hosted.as_ref().map(|h| h.checkout_limits());
    let (success_url, cancel_url) =
        super::buy_return::addresses(&s.browser_base, s.hosted.is_some());
    let name = provider.name();
    let bot = s.bot.clone();
    let order = s
        .store_call(move |st| {
            let packs = clax_http::bot::sellable_packs(&bot.packs);
            let terms = chosen_pack(&packs, b.pack.as_deref())?.clone();
            st.order_for_within(
                clax_store::orders::NewOrder {
                    person: &person,
                    provider: name,
                    credits_milli: terms.credits_milli,
                    amount_minor: terms.amount_minor,
                    currency: &terms.currency,
                    label: &terms.label,
                },
                within,
            )
        })
        .await?;
    let order = match (order, &s.hosted) {
        (Ok((order, made)), h) => {
            if let (true, Some(h), Some(a)) = (made, h, address) {
                h.checkout_started(a);
            }
            order
        }
        (Err(clax_store::orders::OrderLimit::Person { retry_after_s }), Some(h)) => {
            return Err(h.checkout_person_limited(retry_after_s));
        }
        (Err(clax_store::orders::OrderLimit::Overall { started }), Some(h)) => {
            return Err(h.checkout_ceiling(started));
        }
        (Err(_), None) => unreachable!("only a hosted daemon limits orders"),
    };
    let new = clax_http::payments::NewCheckout {
        person: order.person,
        credits_milli: order.credits_milli,
        amount_minor: order.amount_minor,
        currency: order.currency,
        label: order.label,
        success_url,
        cancel_url,
        order: order.id.clone(),
    };
    let made = clax_rt::sendable(provider.create_checkout(&new)).await;
    use clax_http::payments::PaymentError as E;
    // No answer leaves the order as it is, to be asked for again under the
    // same key, as do a 409 (another request under it is in progress) and
    // a 429 (too many requests: this one was not taken).
    let refused = match &made {
        Err(
            E::Transport(_)
            | E::Refused {
                status: 409 | 429, ..
            },
        )
        | Ok(_) => false,
        Err(_) => true,
    };
    let (id, at) = (order.id, made.as_ref().ok().map(|c| c.id.clone()));
    s.store_call(move |st| match at {
        Some(at) => st.order_opened(&id, &at),
        None if refused => st.order_refused(&id),
        None => Ok(()),
    })
    .await?;
    let c = made.map_err(payment_failed)?;
    let url = c.url.ok_or_else(|| {
        ApiError::new(
            StatusCode::BAD_GATEWAY,
            "payment_provider_error",
            "the payment provider gave no page for the checkout",
        )
    })?;
    Ok(Json(json!({"id": c.id, "url": url})))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConfirmBody {
    id: String,
}

/// `POST /api/me/bot/purchase/confirm {id}`: reads checkout `id` back
/// from the provider and, if it is paid and was made for the caller,
/// records the purchase against its order (once, however often this is
/// called). Answers the
/// `me` view with `recorded` (whether this call recorded it). 402
/// `not_paid` while the provider holds no payment; 403 `not_yours` for
/// another person's checkout; 400 `unknown_order` or `order_mismatch` for
/// one that is not the order's. What is granted is what was ordered, never
/// what the request says.
pub async fn purchase_confirm(
    State(s): State<AppState>,
    d: DeniedToGrants,
    who: Identity,
    _o: SameOrigin,
    audit: DeferredAudit,
    req: Result<Json<ConfirmBody>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    d.refuse_agents()?;
    let (caller, person) = me(&s, &d).await?;
    let b = body(req)?;
    let provider = payments(&s.bot)?;
    // Stripe: https://docs.stripe.com/checkout/fulfillment (the return page re-reads the session)
    let c = clax_rt::sendable(provider.checkout(&b.id))
        .await
        .map_err(payment_failed)?;
    if c.person.as_deref() != Some(person.as_str()) {
        return Err(ApiError::forbidden(
            "not_yours",
            "this checkout was not made for you",
        ));
    }
    if !c.paid {
        return Err(ApiError::new(
            StatusCode::PAYMENT_REQUIRED,
            "not_paid",
            "the payment is not complete",
        ));
    }
    let unreadable = || {
        ApiError::new(
            StatusCode::BAD_GATEWAY,
            "payment_provider_error",
            "the paid checkout does not say what it grants",
        )
    };
    let order = c.order.clone().ok_or_else(unreadable)?;
    let credits_milli = c.credits_milli.ok_or_else(unreadable)?;
    let amount_minor = c.amount_minor.ok_or_else(unreadable)?;
    let currency = c.currency.clone().ok_or_else(unreadable)?;
    let (name, bot) = (provider.name(), s.bot.clone());
    let v = s
        .store_call(move |st| {
            let ctx = audit.resolve(st)?;
            let recorded = st.record_paid_order(
                &ctx,
                &order,
                clax_store::credits::NewPurchase {
                    person: &person,
                    provider: name,
                    provider_ref: &c.id,
                    credits_milli,
                    amount_minor,
                    currency: &currency,
                },
            )?;
            let mut v = me_view(st, &bot, &who, &caller, &person)?;
            v["recorded"] = json!(recorded);
            v["granted_milli"] = json!(credits_milli);
            Ok(v)
        })
        .await?;
    Ok(Json(v))
}

/// `POST /_clax/stripe/webhook`: the payment provider's signed event. Its
/// signature is its only credential (it is open to the hosted gate like
/// the other `/_clax/` paths), checked over the raw body against the
/// secret in [`Bot::webhook_secret`] and the instance's clock. A paid
/// `checkout.session.completed` records its purchase once, for the person
/// and credits its order names, with the event's ID
/// ([`Store::record_paid_event`]), so an event delivered again, or after
/// the browser's own confirmation, grants nothing more. Any other event is
/// acknowledged and ignored, and so is a paid checkout that is no order
/// here (200 `ignored`); one that does not match its order is 200
/// `refused`, logged as an error and kept in `payment_refusals` for the
/// owner, since a retry cannot change it. A correctly signed event that
/// cannot be read (including a live-mode session) is 200 `refused: bad_event`,
/// with `recorded: false` and an error log naming the event ID if known.
/// A retry cannot change the event; a 400 would make Stripe retry for about
/// three days and then disable the endpoint.
///
/// A `charge.refunded` event is handled by [`charge_refunded`]. A refund
/// of a paid order here takes back the order's share of the charge's
/// running refunded total, less what its earlier refunds took
/// ([`Store::refund_order_share`], under the event's ID, so the event
/// delivered again, an older one arriving late, or a full refund after
/// partials takes the order's credits at most once in all), when
/// take-back is on: always on a local daemon, and
/// on a hosted Clax only with `[hosted] refund_take_back`. Credits already
/// spent are not recovered and the balance never goes below zero; the
/// part not taken back is kept as `shortfall_milli` in the `admin.refund`
/// audit record for the owner. With take-back off a full refund moves no
/// credits (200 `take_back: "off"`, logged for the owner to adjust by
/// hand). A partial refund without readable amounts takes back nothing:
/// the owner adjusts credits by hand ([`Store::admin_adjust_credits`])
/// (200 `partial`). A refund that names no order here is 200 `ignored`; one
/// whose order is for another person is 200 `refused: order_mismatch`,
/// or that names the order without its person, 200 `refused:
/// order_mismatch`, and one whose checkout was refused 200 `refused:
/// not_paid`, both logged
/// as errors. A full refund of an order not yet paid (new or open) is 409
/// `refund_before_payment`, so Stripe retries it once the payment's own
/// event, which may arrive later, is recorded.
///
/// An unsigned, mis-signed or stale event is 400 `bad_signature`, allowing
/// retries to land once the signing secret is corrected; no secret set is
/// 503 `payments_not_configured`. Store errors propagate so that transient
/// failures can be retried.
pub async fn stripe_webhook(
    State(s): State<AppState>,
    _d: DeniedToGrants,
    headers: axum::http::HeaderMap,
    body: String,
) -> Result<Json<Value>, ApiError> {
    use clax_http::stripe_webhook::{Event, read_event, read_event_ref, verify};
    let Some(secret) = s.bot.webhook_secret.clone() else {
        return Err(ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "payments_not_configured",
            "this instance does not sell ClaxBot credits",
        ));
    };
    let header = headers
        .get("stripe-signature")
        .and_then(|v| v.to_str().ok());
    let now = s.store_call(|st| Ok(st.now_utc().timestamp())).await?;
    // Stripe: https://docs.stripe.com/webhooks (raw body verified before any parse)
    verify(&secret, header, &body, now).map_err(|e| {
        tracing::warn!(error = %e, "payment webhook refused");
        ApiError::new(
            StatusCode::BAD_REQUEST,
            "bad_signature",
            "the webhook's signature is not valid",
        )
    })?;
    let bad = |why: &str| {
        let event = serde_json::from_str::<Value>(&body).ok().and_then(|v| {
            v["id"]
                .as_str()
                .filter(|id| !id.is_empty())
                .map(str::to_string)
        });
        tracing::error!(event = ?event, why, "payment webhook: unreadable signed event");
        Ok(Json(json!({"recorded": false, "refused": "bad_event"})))
    };
    let c = match read_event(&body) {
        Ok(Event::CheckoutCompleted(c)) => c,
        Ok(Event::Refunded(r)) => {
            let event = match read_event_ref(&body) {
                Ok(event) => event,
                Err(e) => return bad(&e.to_string()),
            };
            return charge_refunded(&s, r, event.id).await;
        }
        Ok(Event::Alert(a)) => {
            let event = match read_event_ref(&body) {
                Ok(event) => event,
                Err(e) => return bad(&e.to_string()),
            };
            return payment_alert(&s, a, event.id).await;
        }
        Ok(Event::Other(_)) => return Ok(Json(json!({"recorded": false, "ignored": true}))),
        Err(e) => return bad(&e.to_string()),
    };
    // Stripe: https://docs.stripe.com/checkout/fulfillment (unpaid is acknowledged, not granted)
    if !c.paid {
        // A delayed payment method: Stripe sends the event again once paid.
        return Ok(Json(json!({"recorded": false, "ignored": true})));
    }
    let event = match read_event_ref(&body) {
        Ok(event) => event,
        Err(e) => return bad(&e.to_string()),
    };
    // Stripe sends every checkout on the account to every endpoint, so a
    // paid checkout that is not one of this instance's orders (another
    // instance's, a Payment Link's) is acknowledged with 200: Stripe would
    // retry anything else for days and then disable the endpoint.
    let event_id = event.id.clone();
    let not_ours = |why: &str| -> Result<Json<Value>, ApiError> {
        tracing::info!(event = %event_id, why, "payment webhook: not this instance's checkout");
        Ok(Json(json!({"recorded": false, "ignored": true})))
    };
    let (Some(order), Some(person), Some(credits_milli), Some(amount_minor), Some(currency)) = (
        c.order.clone(),
        c.person.clone(),
        c.credits_milli,
        c.amount_minor,
        c.currency.clone(),
    ) else {
        return not_ours("the paid checkout names no order");
    };
    let order_id = order.clone();
    let outcome = s
        .store_call(move |st| {
            let paid = clax_store::credits::NewPurchase {
                person: &person,
                provider: clax_http::payments::STRIPE,
                provider_ref: &c.id,
                credits_milli,
                amount_minor,
                currency: &currency,
            };
            let told = clax_store::orders::PaymentEvent {
                id: &event.id,
                kind: &event.kind,
            };
            let r = st.record_paid_event(
                &AuditCtx::system(clax_core::audit::SystemReason::Daemon),
                &order,
                paid,
                told,
            );
            match r {
                Ok(recorded) => Ok(Ok(recorded)),
                Err(CoreError::Invalid {
                    code: "unknown_order",
                    ..
                }) => Ok(Err("unknown_order")),
                // Kept for the owner, apart from the refused change.
                Err(CoreError::Invalid {
                    code: code @ "order_mismatch",
                    ..
                }) => {
                    st.record_payment_refusal(&order, paid, told, code)?;
                    Ok(Err(code))
                }
                Err(e) => Err(e),
            }
        })
        .await?;
    match outcome {
        Ok(recorded) => Ok(Json(json!({"recorded": recorded}))),
        Err("unknown_order") => not_ours("no order here is the checkout's"),
        // Paid, but not as its order says: a retry cannot change that, so
        // it is acknowledged, logged, and kept in `payment_refusals` for
        // the owner to settle by hand.
        Err(code) => {
            tracing::error!(event = %event_id, order = %order_id, code, "payment webhook: a paid checkout does not match its order; nothing was granted");
            Ok(Json(json!({"recorded": false, "refused": code})))
        }
    }
}

/// What a full refund of an order did ([`charge_refunded`]).
enum RefundOutcome {
    /// Its credits were taken back, as far as the balance allowed.
    TookBack(clax_store::payments_refunds::Refunded),
    /// Take-back is off: nothing moved.
    Off,
    /// Nothing moved, for this reason.
    Not(&'static str),
    /// The order is not paid yet: its payment's event may still be on its
    /// way, so the refund is answered with an error for Stripe to retry.
    Early,
}

/// A `charge.refunded` event's refund `r`, told by event `event_id`
/// ([`stripe_webhook`]). When take-back is on, it takes back the order's
/// share of what the charge has had refunded so far, less what earlier
/// refunds took, never below zero, under `event_id` so the event
/// delivered again changes nothing.
/// Keeps a dispute or early fraud warning for the owner
/// ([`Store::record_payment_alert`]), logged as a warning and listed on
/// the admin payments screen; moves no credits. 200 `recorded` once, and
/// `ignored` for the same event again. One whose charge is not for an
/// order here is kept too, without an order: the account's other charges
/// are the owner's to know of as well.
async fn payment_alert(
    s: &AppState,
    a: clax_http::stripe_webhook::Alert,
    event_id: String,
) -> Result<Json<Value>, ApiError> {
    // A dispute or warning names its charge and PaymentIntent, not the
    // order: the PaymentIntent's metadata does (`create_request`), so read
    // it from the provider. The grant path is not touched; what cannot be
    // read is kept as the reason no order is linked.
    let mut a = a;
    let mut note: Option<String> = None;
    if a.order.is_none() {
        match (&a.payment_intent, payments(&s.bot)) {
            (None, _) => note = Some("the event names no PaymentIntent".into()),
            (Some(_), Err(_)) => {
                note = Some("no payment provider to read its PaymentIntent".into())
            }
            (Some(pi), Ok(provider)) => {
                match clax_rt::sendable(provider.payment_intent_order(pi)).await {
                    Ok(Some(order)) => a.order = Some(order),
                    Ok(None) => note = Some("its PaymentIntent names no order".into()),
                    Err(e) => {
                        tracing::warn!(payment_intent = %pi, error = %e, "payment webhook: the alert's PaymentIntent could not be read");
                        note = Some("its PaymentIntent could not be read".into());
                    }
                }
            }
        }
    }
    let (kept, ev) = (a.clone(), event_id.clone());
    let new = s
        .store_call(move |st| {
            st.record_payment_alert(&clax_store::orders::NewPaymentAlert {
                provider: "stripe",
                event_id: &ev,
                kind: &kept.kind,
                charge: &kept.charge,
                payment_intent: kept.payment_intent.as_deref(),
                order: kept.order.as_deref(),
                amount_minor: kept.amount_minor,
                currency: kept.currency.as_deref(),
                reason: kept.reason.as_deref(),
                due_by: kept.due_by.as_deref(),
                order_note: note.as_deref(),
            })
        })
        .await?;
    if !new {
        return Ok(Json(json!({"recorded": false, "ignored": true})));
    }
    tracing::warn!(
        kind = %a.kind, charge = %a.charge, payment_intent = ?a.payment_intent,
        amount_minor = ?a.amount_minor, reason = ?a.reason, due_by = ?a.due_by,
        event = %event_id,
        "payment webhook: a dispute or early fraud warning; answer it in the Stripe dashboard"
    );
    Ok(Json(json!({"recorded": true, "alert": a.kind})))
}

async fn charge_refunded(
    s: &AppState,
    r: clax_http::stripe_webhook::Refund,
    event_id: String,
) -> Result<Json<Value>, ApiError> {
    // Each `charge.refunded` carries the charge's running refunded total:
    // the order's share of it is taken back, less what its earlier
    // refunds took, so partials, a full refund after them and replays
    // take its credits at most once in all.
    // Stripe: https://docs.stripe.com/api/charges/object#charge_object-refunded (true only once fully refunded)
    let share = match (r.refunded, r.full) {
        (Some((done, of)), _) if of > 0 && (1..=of).contains(&done) => Some((done, of)),
        (_, true) => None,
        _ => {
            tracing::warn!(charge = %r.charge, order = ?r.order, "payment webhook: a partial refund without readable amounts takes back nothing; the owner adjusts credits by hand");
            return Ok(Json(
                json!({"recorded": false, "ignored": true, "partial": true}),
            ));
        }
    };
    // Stripe sends every charge on the account to every endpoint: one that
    // names no order is another instance's or a Payment Link's.
    let Some(order) = r.order.clone() else {
        tracing::info!(charge = %r.charge, event = %event_id, "payment webhook: the refunded charge names no order");
        return Ok(Json(json!({"recorded": false, "ignored": true})));
    };
    // A local daemon's owner runs it, so it takes back; a hosted Clax only
    // when `[hosted] refund_take_back` is on.
    let take_back = s.hosted.as_ref().is_none_or(|h| h.refund_take_back());
    let (id, person, refund_id) = (order.clone(), r.person.clone(), event_id.clone());
    let outcome = s
        .store_call(move |st| {
            let Some(o) = st.order(&id)? else {
                return Ok(RefundOutcome::Not("unknown_order"));
            };
            // Every checkout's PaymentIntent names its person; a charge
            // naming the order without that person is not this order's.
            if person.as_deref() != Some(o.person.as_str()) {
                return Ok(RefundOutcome::Not("order_mismatch"));
            }
            // Stripe does not promise event order: a refund can arrive
            // while the payment's own event is still being retried.
            if matches!(
                o.state,
                clax_store::orders::OrderState::New | clax_store::orders::OrderState::Open
            ) {
                // A payment refused for not matching its order leaves the
                // order as it was; the owner settles it by refunding, and
                // no later event will pay the order, so a retry is no use.
                if st.order_has_refusal(&id)? {
                    return Ok(RefundOutcome::Not("not_paid"));
                }
                return Ok(RefundOutcome::Early);
            }
            if !take_back {
                return Ok(if o.state == clax_store::orders::OrderState::Paid {
                    RefundOutcome::Off
                } else {
                    RefundOutcome::Not("not_paid")
                });
            }
            match st.refund_order_share(
                &AuditCtx::system(clax_core::audit::SystemReason::Daemon),
                &id,
                &refund_id,
                share,
            ) {
                Ok(done) => Ok(RefundOutcome::TookBack(done)),
                Err(CoreError::Invalid {
                    code: code @ ("unknown_order" | "not_paid" | "already_refunded"),
                    ..
                }) => Ok(RefundOutcome::Not(code)),
                Err(e) => Err(e),
            }
        })
        .await?;
    match outcome {
        RefundOutcome::TookBack(done) => {
            if done.shortfall_milli > 0 {
                // Credits already spent are not recovered, and the balance
                // stops at zero; the shortfall is kept in the
                // `admin.refund` audit record for the owner.
                tracing::warn!(order = %order, shortfall_milli = done.shortfall_milli, "payment webhook: a refunded order's credits were partly spent; the shortfall was not taken back");
            }
            Ok(Json(json!({
                "recorded": true,
                "refunded": {
                    "clawed_back_milli": done.clawed_back_milli,
                    "shortfall_milli": done.shortfall_milli,
                },
            })))
        }
        RefundOutcome::Off => {
            tracing::warn!(order = %order, charge = %r.charge, event = %event_id, "payment webhook: refund take-back is off; no credits moved, the owner adjusts them by hand");
            Ok(Json(
                json!({"recorded": false, "ignored": true, "take_back": "off"}),
            ))
        }
        RefundOutcome::Early => {
            tracing::warn!(order = %order, charge = %r.charge, event = %event_id, "payment webhook: a refund arrived before its order was paid; answered 409 so Stripe retries");
            Err(ApiError::new(
                StatusCode::CONFLICT,
                "refund_before_payment",
                "the refunded order is not paid yet; retry once its payment is recorded",
            ))
        }
        RefundOutcome::Not(why @ ("already_refunded" | "unknown_order")) => {
            tracing::info!(order = %order, event = %event_id, why, "payment webhook: refund changes nothing");
            Ok(Json(json!({"recorded": false, "ignored": true})))
        }
        RefundOutcome::Not(code) => {
            tracing::error!(order = %order, charge = %r.charge, event = %event_id, code, "payment webhook: a refund does not match its order; no credits moved");
            Ok(Json(json!({"recorded": false, "refused": code})))
        }
    }
}

/// `DELETE /api/me/bot/key`: clears the caller's own model key.
pub async fn key_delete(
    State(s): State<AppState>,
    d: DeniedToGrants,
    who: Identity,
    _o: SameOrigin,
    audit: DeferredAudit,
) -> Result<Json<Value>, ApiError> {
    d.refuse_agents()?;
    let (caller, person) = me(&s, &d).await?;
    let bot = s.bot.clone();
    let v = s
        .store_call(move |st| {
            let ctx = audit.resolve(st)?;
            st.clear_secret(&ctx, &SecretSlot::Own(person.clone()))?;
            me_view(st, &bot, &who, &caller, &person)
        })
        .await?;
    Ok(Json(v))
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct WeekQuery {
    /// Any time in the week (RFC 3339, or `YYYY-MM-DD`); this week without.
    #[serde(default)]
    week: Option<String>,
}

impl WeekQuery {
    /// The time asked for, as given.
    pub(crate) fn week(&self) -> Option<&str> {
        self.week.as_deref()
    }
}

/// The time `q` names, else now by the store's clock.
///
/// # Errors
/// 400 `invalid_week` for a time that does not parse.
pub fn week_at(st: &Store, q: Option<&str>) -> Result<chrono::DateTime<chrono::Utc>, ApiError> {
    let Some(raw) = q.map(str::trim).filter(|w| !w.is_empty()) else {
        return Ok(st.now_utc());
    };
    if let Ok(t) = chrono::DateTime::parse_from_rfc3339(raw) {
        return Ok(t.with_timezone(&chrono::Utc));
    }
    chrono::NaiveDate::parse_from_str(raw, "%Y-%m-%d")
        .ok()
        .and_then(|d| d.and_hms_opt(0, 0, 0))
        .map(|t| t.and_utc())
        .ok_or_else(|| {
            ApiError::bad_request(
                "invalid_week",
                "week is an RFC 3339 time or a YYYY-MM-DD date",
            )
        })
}

/// The week `at` falls in, `{start, end}`.
pub fn week_of(at: chrono::DateTime<chrono::Utc>) -> Value {
    let start = clax_store::credits::week_start(at);
    let fmt = |t: chrono::DateTime<chrono::Utc>| t.format("%Y-%m-%dT00:00:00Z").to_string();
    json!({"start": fmt(start), "end": fmt(clax_store::credits::week_end(start))})
}

/// The label and unit of each cost line, by ID.
pub fn line_labels(st: &Store) -> clax_core::Result<BTreeMap<String, (String, Unit)>> {
    Ok(st
        .cost_lines()?
        .into_iter()
        .map(|l| (l.id, (l.label, l.unit)))
        .collect())
}

/// A line total `{line, label, unit, qty, credits_milli}` (with `extra`'s
/// fields).
pub fn line_total(
    labels: &BTreeMap<String, (String, Unit)>,
    line: &str,
    t: &clax_store::credits::Totals,
) -> Value {
    let (label, unit) = labels.get(line).map_or((line.to_string(), None), |(l, u)| {
        (l.clone(), Some(u.as_str()))
    });
    json!({"line": line, "label": label, "unit": unit, "qty": t.qty, "credits_milli": t.credits_milli,
           "cost_micro_usd": t.cost_micro_usd})
}

/// `GET /api/me/usage?week=` (see the module documentation).
pub async fn usage(
    State(s): State<AppState>,
    d: DeniedToGrants,
    who: Identity,
    q: Result<Query<WeekQuery>, QueryRejection>,
) -> Result<Json<Value>, ApiError> {
    d.refuse_agents()?;
    let (caller, person) = me(&s, &d).await?;
    let q = q
        .map(|Query(q)| q)
        .map_err(|e| ApiError::bad_request("invalid_query", e.body_text()))?;
    let (bot, hosted) = (s.bot.clone(), s.hosted.is_some());
    let v = s
        .store_call(move |st| {
            let at = week_at(st, q.week.as_deref()).map_err(api_to_core)?;
            let scope = if hosted { scope_of(st, &caller)? } else { None };
            let labels = line_labels(st)?;
            let mut totals: BTreeMap<String, clax_store::credits::Totals> = BTreeMap::new();
            let mut runs = Vec::new();
            for u in st.usage_by_run(&person, at)? {
                for (line, t) in &u.lines {
                    let e = totals.entry(line.clone()).or_default();
                    e.qty += t.qty;
                    e.cost_micro_usd += t.cost_micro_usd;
                    e.credits_milli += t.credits_milli;
                    e.free_milli += t.free_milli;
                }
                let Some(rid) = &u.run_id else { continue };
                // A step whose row does not read is left out, logged: one
                // damaged row fails no page.
                let Some((run, steps, _)) = st.run_with_readable_steps(rid)? else {
                    continue;
                };
                // A run of a host's kind has no artifact, and so no title.
                let title = match run.artifact() {
                    Some(aid) => st
                        .get_artifact(&ArtifactId::parse(aid)?)?
                        .filter(|_| scope.as_ref().is_none_or(|m| m.lists(st, aid)))
                        .map(|a| a.title),
                    None => None,
                };
                let tokens: i64 = u
                    .lines
                    .iter()
                    .filter(|(l, _)| labels.get(*l).is_some_and(|(_, unit)| unit.is_tokens()))
                    .map(|(_, t)| t.qty)
                    .sum();
                let compute = u
                    .lines
                    .get(clax_store::credits::LINE_SCRIPT_COMPUTE)
                    .map_or(0, |t| t.qty);
                runs.push(json!({
                    "id": run.id, "artifact_id": run.artifact(), "artifact_title": title,
                    "started_at": run.created_at, "status": run.status.as_str(),
                    "scripts": steps.iter().filter(|s| s.kind.as_str() == "script").count(),
                    "cpu_gb_s": compute as f64 / Unit::CpuGbS.base() as f64,
                    "tokens": tokens, "key_source": run.key_source.as_str(),
                    "credits_milli": u.total.credits_milli,
                    "lines": u.lines.iter().map(|(l, t)| line_total(&labels, l, t)).collect::<Vec<_>>(),
                }));
            }
            let v = json!({
                "week": week_of(at),
                "runs": runs,
                "totals": totals.iter().map(|(l, t)| line_total(&labels, l, t)).collect::<Vec<_>>(),
            });
            let week = clax_store::credits::week_key(at);
            let rec = clax_http::bot::view(st, AuditKind::ViewUsage)
                .with("subject_person", person.as_str())
                .with("week", week.as_str());
            record_view(st, &bot, &who, &caller, &format!("{person}/{week}"), rec)?;
            Ok(v)
        })
        .await?;
    Ok(Json(v))
}

/// The hosted scope of `caller`: the owner's, or a connected person's;
/// `None` for anyone else.
///
/// # Errors
/// The store's.
pub fn scope_of(
    st: &Store,
    caller: &Caller,
) -> clax_core::Result<Option<clax_http::hosted::MemberRights>> {
    use clax_http::hosted::MemberRights;
    Ok(match caller {
        Caller::Owner { .. } => Some(MemberRights::owner(st)?),
        Caller::Person { viewer } => Some(MemberRights::of_person(st, &viewer.public_id)?),
        _ => None,
    })
}

/// An [`ApiError`] carried through a store job, as a `CoreError`.
fn api_to_core(e: ApiError) -> CoreError {
    CoreError::invalid(e.code, e.message)
}

// ---------------------------------------------------------------------------
// Runs
// ---------------------------------------------------------------------------

/// Who run access is being decided for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunAccess {
    /// The person it acts for: may stop it and read its draft.
    Acting,
    /// An admin on a local daemon, or on a hosted one the maker of its
    /// artifact: the same.
    Admin,
    /// An admin on a hosted daemon who reads its artifact but did not make
    /// it (through a share, a link, or granted rights at the owner's): sees
    /// it as a [`RunAccess::Reader`] does, and may stop it.
    AdminReader,
    /// An admin on a hosted daemon whose own reach does not hold its
    /// artifact: may stop it and see what it cost, who it acts for and
    /// when, never its artifact, steps, events or draft ([`for_overseer`]).
    Overseer,
    /// Someone who may read its artifact: may follow it, read-only.
    Reader,
}

impl RunAccess {
    /// Whether this access may stop the run.
    pub fn controls(self) -> bool {
        matches!(
            self,
            RunAccess::Acting | RunAccess::Admin | RunAccess::AdminReader | RunAccess::Overseer
        )
    }

    /// Whether this access sees the run as a reader of its artifact does
    /// ([`for_reader`]).
    pub fn reads_as_reader(self) -> bool {
        matches!(self, RunAccess::Reader | RunAccess::AdminReader)
    }

    /// Whether this access may read the run's draft.
    pub fn reads_draft(self) -> bool {
        matches!(self, RunAccess::Acting | RunAccess::Admin)
    }
}

/// Whether `caller` may read artifact `aid` (`live`: a live page, the
/// owner's alone): the owner always on a local daemon, by the owner's
/// scope on a hosted one ([`clax_http::hosted::MemberRights::owner`]); a
/// connected person by their rights (on a hosted daemon, or at an artifact
/// shared with them by link, the link's too); a LAN viewer on the local
/// daemon; a hosted guest while the page is shared by link.
///
/// # Errors
/// The store's.
pub fn reads_artifact(
    st: &Store,
    hosted: bool,
    caller: &Caller,
    aid: &str,
    live: bool,
) -> clax_core::Result<bool> {
    match caller {
        Caller::Owner { .. } if hosted => clax_http::hosted::MemberRights::owner(st)?.allows_at(
            st,
            (clax_core::rights::RightType::Artifacts, "read"),
            aid,
        ),
        Caller::Owner { .. } => Ok(true),
        _ if live => Ok(false),
        Caller::Person { viewer } => {
            let m = clax_http::hosted::MemberRights::of_person(st, &viewer.public_id)?;
            m.allows_at(st, (clax_core::rights::RightType::Artifacts, "read"), aid)
        }
        Caller::Viewer { .. } if hosted => Ok(st.link_access(aid)?.is_some()),
        Caller::Viewer { .. } => Ok(true),
        _ => Ok(false),
    }
}

/// What `caller` may do with `run`, or 404 when they may not see it (a
/// run is not known to exist to someone who may not). A run with no
/// artifact (one of a host's kind, [`Run::artifact`]) is its person's and
/// an admin's, and no one else's. On a hosted daemon
/// an admin is [`RunAccess::Admin`] only at an artifact they made, else
/// [`RunAccess::AdminReader`] where they read it ([`reads_artifact`]),
/// else [`RunAccess::Overseer`].
///
/// # Errors
/// As above; the store's.
pub fn run_access(
    st: &Store,
    s_hosted: bool,
    live: bool,
    caller: &Caller,
    run: &Run,
) -> clax_core::Result<RunAccess> {
    if person_of(caller).as_deref() == Some(run.person.as_str()) {
        return Ok(RunAccess::Acting);
    }
    let Some(aid) = run.artifact() else {
        // A run with no artifact has no readers: its person, and an admin
        // (who oversees it where admins act within their own reach).
        return match role_of(st, caller)?.is_admin() {
            true if s_hosted => Ok(RunAccess::Overseer),
            true => Ok(RunAccess::Admin),
            false => Err(CoreError::NotFound),
        };
    };
    if role_of(st, caller)?.is_admin() {
        if !s_hosted {
            return Ok(RunAccess::Admin);
        }
        let maker = match caller {
            Caller::Person { viewer } => Some(viewer.public_id.as_str()),
            _ => None,
        };
        if st.artifact_created_by(aid, maker)? {
            return Ok(RunAccess::Admin);
        }
        if reads_artifact(st, s_hosted, caller, aid, live)? {
            return Ok(RunAccess::AdminReader);
        }
        return Ok(RunAccess::Overseer);
    }
    if reads_artifact(st, s_hosted, caller, aid, live)? {
        return Ok(RunAccess::Reader);
    }
    Err(CoreError::NotFound)
}

/// The caller of a run route: not an agent, not anonymous.
async fn run_caller(s: &AppState, d: &DeniedToGrants) -> Result<Caller, ApiError> {
    d.refuse_agents()?;
    let caller = d.caller(s).await?;
    if caller.is_agent() {
        return Err(clax_http::auth::not_for_agents());
    }
    if matches!(caller, Caller::Anonymous) {
        return Err(ApiError::unauthorized());
    }
    Ok(caller)
}

/// Where a run's unpublished draft is read.
pub fn draft_url(run: &str) -> String {
    format!("/api/bot/runs/{run}/draft/")
}

/// Run `run` as the routes show it, without its steps. A parked run, and
/// no other, has `waiting_on: {surface, op, since, deadline}`: the call
/// it waits on, since when, and when the call is settled if nothing
/// answers it (`null` for no deadline); a reader of a run a host's
/// surface is bound into is shown it without `surface` and `op`
/// ([`super::bot_joins::run_for_reader_of_hosts`]). `artifact_id` is
/// the run's artifact, and `null` for a run that has none (one of a
/// host's kind, whose `request` is `other`).
///
/// # Errors
/// The store's.
pub fn run_view(st: &Store, run: &Run) -> clax_core::Result<Value> {
    let (mut input, mut cached, mut output) = (0i64, 0i64, 0i64);
    for r in st.usage_of_run(&run.id)? {
        match r.unit {
            Unit::MtokInput | Unit::MtokCacheWrite => input += r.qty,
            Unit::MtokCachedInput => cached += r.qty,
            Unit::MtokOutput => output += r.qty,
            _ => {}
        }
    }
    let draft = (matches!(run.status, RunStatus::Stopped | RunStatus::GaveUp)
        && !st.draft_files(&run.id)?.is_empty())
    .then(|| json!({"url": draft_url(&run.id)}));
    let mut names = Names::new(st);
    let mut v = json!({
        "id": run.id, "artifact_id": run.artifact(), "thread_ids": run.thread_ids,
        "request": run.request.as_str(), "status": run.status.as_str(), "reason": run.reason,
        "model": run.model, "key_source": run.key_source.as_str(),
        "acting_for": names.person(&run.person)?,
        "started_at": run.created_at, "ended_at": run.ended_at,
        "credits_milli": run.credits_milli,
        "tokens": {"input": input, "cached": cached, "output": output},
        "draft": draft,
        "last_event_id": last_event_id(st, run)?,
    });
    // What a parked run waits on: a member no other run has.
    if run.status == RunStatus::Parked
        && let Some(parking) = readable_parking(st, &run.id)?
        && let Some(on) = parking.waiting_on
    {
        v["waiting_on"] = json!({
            "surface": on["surface"], "op": on["op"],
            "since": parking.parked_at, "deadline": on["deadline"],
        });
    }
    Ok(v)
}

/// Run `id`'s parking ([`Store::run_parking`]), `None` when its row does
/// not read (logged): the run ends `failed` for it, and a view of it
/// fails no listing.
fn readable_parking(
    st: &Store,
    id: &str,
) -> clax_core::Result<Option<clax_store::bot_runs::Parking>> {
    match st.run_parking(id) {
        Err(e) if clax_store::bot_runs::is_unreadable(&e) => {
            tracing::warn!("the parking of run {id} does not read: {e}");
            Ok(None)
        }
        other => other,
    }
}

/// What of run view `v` ([`run_view`]) an overseer
/// ([`RunAccess::Overseer`]) sees: its status, request kind, model, key,
/// cost, tokens, who it acts for and its times; its artifact, threads,
/// reason, draft and event position are `null`.
pub fn for_overseer(v: &mut Value) {
    for k in [
        "artifact_id",
        "thread_ids",
        "reason",
        "draft",
        "last_event_id",
    ] {
        v[k] = Value::Null;
    }
    if let Some(members) = v.as_object_mut() {
        members.remove("waiting_on");
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunsQuery {
    artifact: String,
}

/// The most runs `GET /api/bot/runs` lists.
const RUNS_LISTED: u32 = 50;

/// `GET /api/bot/runs?artifact=` (see the module documentation): the
/// runs on an artifact the caller may read, newest first. An admin lists
/// any artifact's on a local daemon; on a hosted one only those they read,
/// as anyone (404 for any other, as for none). A run that a reader of the
/// artifact alone sees bare in `GET /api/bot/runs/<id>`
/// ([`super::bot_joins::hides_hosts`]) is listed as that reader sees it
/// there.
pub async fn list(
    State(s): State<AppState>,
    d: DeniedToGrants,
    q: Result<Query<RunsQuery>, QueryRejection>,
) -> Result<Json<Value>, ApiError> {
    d.refuse_agents()?;
    let caller = run_caller(&s, &d).await?;
    let q = q
        .map(|Query(q)| q)
        .map_err(|e| ApiError::bad_request("invalid_query", e.body_text()))?;
    let id = ArtifactId::parse(&q.artifact)
        .map_err(|_| ApiError::bad_request("invalid_artifact", "not an artifact ID"))?;
    let live = s.live_ids.contains(id.as_str());
    let hosted = s.hosted.is_some();
    let binds = super::bot_joins::hosts_bind(&s.bot, hosted);
    let v = s
        .store_call(move |st| {
            st.get_artifact(&id)?.ok_or(CoreError::NotFound)?;
            let sees_failures = sees_instance_failures(st, &caller)?;
            let admin = !hosted && sees_failures;
            if !admin && !reads_artifact(st, hosted, &caller, id.as_str(), live)? {
                return Err(CoreError::NotFound);
            }
            let runs = st
                .runs_for_artifact(id.as_str(), RUNS_LISTED)?
                .iter()
                .map(|r| {
                    let mut v = run_view(st, r)?;
                    if !sees_failures {
                        run_without_instance_failure(&mut v, r.key_source == KeySource::Instance);
                    }
                    // A reader of the artifact sees a run a host's
                    // surface is bound into as `get` shows it them; who
                    // reads it is asked only of such a run.
                    if super::bot_joins::hides_hosts(st, binds, &r.id)?
                        && run_access(st, hosted, live, &caller, r)
                            .map_or(true, RunAccess::reads_as_reader)
                    {
                        super::bot_joins::run_for_reader_of_hosts(&mut v);
                    }
                    Ok(v)
                })
                .collect::<clax_core::Result<Vec<_>>>()?;
            Ok(json!({"runs": runs}))
        })
        .await?;
    Ok(Json(v))
}

/// `GET /api/bot/runs/<id>` (see the module documentation).
pub async fn get(
    State(s): State<AppState>,
    d: DeniedToGrants,
    who: Identity,
    p: Result<Path<String>, PathRejection>,
) -> Result<Json<Value>, ApiError> {
    d.refuse_agents()?;
    let caller = run_caller(&s, &d).await?;
    let rid = path(p)?;
    let (hosted, live_ids, bot) = (s.hosted.is_some(), s.live_ids.clone(), s.bot.clone());
    let v = s
        .store_call(move |st| {
            let (run, steps, _) = st
                .run_with_readable_steps(&rid)?
                .ok_or(CoreError::NotFound)?;
            let live = live_ids.contains(&run.artifact_id);
            let access = run_access(st, hosted, live, &caller, &run)?;
            let mut v = run_view(st, &run)?;
            if access == RunAccess::Overseer {
                for_overseer(&mut v);
            } else {
                let mut steps = steps_view(st, &run.id, &steps)?;
                if access.reads_as_reader() {
                    steps.iter_mut().for_each(for_reader);
                    if super::bot_joins::hides_hosts(
                        st,
                        super::bot_joins::hosts_bind(&bot, hosted),
                        &run.id,
                    )? {
                        steps
                            .iter_mut()
                            .for_each(super::bot_joins::for_reader_of_hosts);
                        super::bot_joins::run_for_reader_of_hosts(&mut v);
                    }
                }
                v["steps"] = json!(steps);
            }
            if !sees_instance_failures(st, &caller)? {
                run_without_instance_failure(&mut v, run.key_source == KeySource::Instance);
            }
            let mut rec = clax_http::bot::view(st, AuditKind::ViewRun).with("run", run.id.as_str());
            // On a hosted daemon the view names its run's artifact, so only
            // admins who reach it read it.
            if hosted {
                rec.ids.artifact = run.artifact().map(str::to_string);
            }
            record_view(st, &bot, &who, &caller, &run.id, rec)?;
            Ok(v)
        })
        .await?;
    Ok(Json(v))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StartBody {
    thread_ids: Vec<String>,
    artifact_id: String,
}

/// Who asks for a run: the person it acts for (a person key), and, when
/// an agent of another machine asked (a grant's agent, an agent token),
/// that agent's grant, whose rights bound the run's ([`Run::agent_grant`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sender {
    pub person: String,
    pub agent_grant: Option<String>,
}

/// The sender `caller` is: the owner for the owner and the owner's agents
/// on this machine (which hold the owner's rights already), a connected
/// person for them, a person's agent of another machine as its person
/// with its grant; `None` for anyone else.
pub fn sender_of(caller: &Caller) -> Option<Sender> {
    let person = acting_for(caller)?;
    let agent_grant = match caller {
        Caller::PersonAgent { grant, .. } => Some(grant.clone()),
        _ => None,
    };
    Some(Sender {
        person,
        agent_grant,
    })
}

/// The `run_active` refusal of a send while run `id` works on one of its
/// threads: 409 with `run: {id}` (`clax_http::error`).
pub fn run_active(id: &str) -> CoreError {
    CoreError::invalid("run_active", id.to_string())
}

/// What every run is held to before it is made, of whatever kind: that
/// ClaxBot may start a run for `person` now ([`refusal`]); else the
/// refusal's error (403 class), recorded as `bot.refused {person, reason,
/// artifact}` under `ctx`, with `artifact` for a run on one. Answers the
/// key the run will run on and the model it takes.
///
/// # Errors
/// As above; the store's.
pub fn admit_run(
    st: &Store,
    bot: &Bot,
    ctx: &AuditCtx,
    person: &str,
    artifact: Option<&str>,
) -> clax_core::Result<(KeySource, String)> {
    if let Some(code) = refusal(st, bot, person)? {
        st.record_refused(ctx, person, code, artifact)?;
        return Err(refused_error(st, person, code)?);
    }
    let key_source = key_source(st, bot, person)?.unwrap_or(KeySource::Instance);
    Ok((key_source, model_of(st)?))
}

/// Starts a run of `request` on artifact `aid` for `sender`, as `ctx`:
/// 409 `run_active` (with its ID) while a run that has not ended names
/// one of `thread_ids`, so one thread has one active run and a second send
/// charges nothing; refused before any model call with the refusal's code
/// (403 class, recorded as `bot.refused {person, reason, artifact}` under
/// `ctx`); else made queued at the artifact's current version, with the
/// surfaces bound that joins on the artifact bind now
/// ([`super::bot_joins::joined_bindings`]). The caller tells the driver
/// ([`clax_http::bot::Runs::started`]) once it returns.
///
/// # Errors
/// As above; `NotFound` for no such artifact; the store's.
pub fn start_run(
    st: &Store,
    bot: &Bot,
    ctx: &AuditCtx,
    sender: &Sender,
    aid: &ArtifactId,
    request: RequestKind,
    thread_ids: Vec<String>,
) -> clax_core::Result<Run> {
    let person = sender.person.as_str();
    let art = st.get_artifact(aid)?.ok_or(CoreError::NotFound)?;
    if let Some(active) = st.active_run_on(&thread_ids)? {
        return Err(run_active(&active.id));
    }
    let (key_source, model) = admit_run(st, bot, ctx, person, Some(aid.as_str()))?;
    let new = clax_store::bot_runs::NewRun {
        artifact_id: aid.as_str().to_string(),
        person: person.to_string(),
        request,
        thread_ids,
        model,
        key_source,
        base_version: art.current_version,
        agent_grant: sender.agent_grant.clone(),
        web: WebAccess::now(st, person, crate::bot::web_configured(st, bot)?)?
            .shape()
            .as_str()
            .to_string(),
    };
    // The surfaces whose hosts joined the artifact and are connected now
    // are bound too (`super::bot_joins`); with none, the run is made as
    // it always was.
    let joined = super::bot_joins::joined_bindings(
        st,
        bot,
        sender,
        aid.as_str(),
        &new.web,
        &new.thread_ids,
    )?;
    match joined {
        None => st.create_run_exclusive(ctx, new)?,
        Some(bindings) => st.create_run_exclusive_bound(ctx, new, &bindings)?,
    }
    .map_err(|active| run_active(&active.id))
}

/// What a person's comment on a thread ClaxBot answered does (spec
/// §6.4).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FollowUp {
    /// A follow-up run of the thread, acting for the commenter.
    Started(String),
    /// A run works on the thread now (its ID): the commenter is queued
    /// (`Store::queue_follow_up_if_active`) for a run of their own once it ends
    /// ([`after_run`]).
    Queued(String),
}

/// The follow-up a comment by `caller` (the owner or a connected person
/// in a browser or by hand, never an agent) on thread `tid` of `aid`
/// starts (spec §6.4): when ClaxBot answered the thread (a run named it)
/// and the commenter may send the artifact's threads
/// ([`super::people::may_send_at`]), the commenter is queued for the
/// thread, once, behind those queued before, in the transaction that finds
/// a run working on it ([`FollowUp::Queued`]); with none, a new run of the
/// thread acting for them, on their credits and rights. A refusal is
/// recorded (`bot.refused`) and starts nothing; the comment stands either
/// way.
///
/// # Errors
/// The store's.
pub fn follow_up(
    st: &Store,
    bot: &Bot,
    ctx: &AuditCtx,
    caller: &Caller,
    aid: &ArtifactId,
    tid: &str,
) -> clax_core::Result<Option<FollowUp>> {
    if !matches!(caller, Caller::Owner { .. } | Caller::Person { .. }) {
        return Ok(None);
    }
    let Some(sender) = sender_of(caller) else {
        return Ok(None);
    };
    if st.runs_for_thread(tid, 1)?.is_empty() || !super::people::may_send_at(st, caller, aid)? {
        return Ok(None);
    }
    // Queued while a run works on the thread, else a run now; a run that
    // starts or ends between the two is seen at the next try.
    for _ in 0..3 {
        if let Some(active) = st.queue_follow_up_if_active(tid, &sender.person)? {
            return Ok(Some(FollowUp::Queued(active.id)));
        }
        match start_run(
            st,
            bot,
            ctx,
            &sender,
            aid,
            RequestKind::Thread,
            vec![tid.to_string()],
        ) {
            Ok(run) => return Ok(Some(FollowUp::Started(run.id))),
            Err(CoreError::Invalid {
                code: "run_active", ..
            }) => {}
            Err(e) if is_refusal(&e) => return Ok(None),
            Err(e) => return Err(e),
        }
    }
    Ok(None)
}

/// Whether `e` is a refusal [`start_run`] recorded as `bot.refused`.
fn is_refusal(e: &CoreError) -> bool {
    matches!(
        e,
        CoreError::Invalid {
            code: "no_flag" | "credits_exhausted" | "not_configured" | "model_not_priced",
            ..
        }
    )
}

/// What a run's end starts (called once it has ended, on a store
/// thread): [`start_next_follow_up`] on each of its threads. Returns the
/// runs started.
///
/// # Errors
/// The store's.
pub fn after_run(st: &Store, bot: &Bot, run: &Run) -> clax_core::Result<Vec<String>> {
    let mut started = Vec::new();
    if !run.status.is_terminal() {
        return Ok(started);
    }
    for tid in &run.thread_ids {
        started.extend(start_next_follow_up(st, bot, tid)?);
    }
    Ok(started)
}

/// The follow-ups a driver starts when it starts: [`start_next_follow_up`]
/// on every thread with people queued and no run working on it (a run
/// whose end was committed but whose follow-ups were not started, as a
/// crash between the two leaves it). Returns the runs started.
///
/// # Errors
/// The store's.
pub fn drain_follow_ups(st: &Store, bot: &Bot) -> clax_core::Result<Vec<String>> {
    let mut started = Vec::new();
    for tid in st.waiting_follow_up_threads()? {
        started.extend(start_next_follow_up(st, bot, &tid)?);
    }
    Ok(started)
}

/// Starts the follow-up of thread `tid` when no run works on it: the
/// first person queued ([`follow_up`]) who may still send and is not
/// refused gets a run of the thread acting for them alone, on their
/// credits and rights (only their comments are `from_sender`); the rest
/// stay queued, each answered when the run before ends. A person who may
/// no longer send is dropped; a refusal is recorded (`bot.refused`) and
/// the next person tried. A thread that can no longer be sent (deleted,
/// resolved, of a deleted artifact: [`check_threads`]) has its queue
/// dropped. A person stays queued until their run is made, so a run that
/// takes the thread meanwhile finds them at its end.
///
/// # Errors
/// The store's.
pub fn start_next_follow_up(st: &Store, bot: &Bot, tid: &str) -> clax_core::Result<Option<String>> {
    let Some(thread) = st.get_thread(tid)? else {
        st.drop_follow_ups(tid)?;
        return Ok(None);
    };
    let aid = ArtifactId::parse(&thread.artifact_id)?;
    if check_threads(st, &aid, &[tid.to_string()]).is_err() {
        st.drop_follow_ups(tid)?;
        return Ok(None);
    }
    while let Some((seq, person)) = st.next_follow_up(tid)? {
        if st.active_run_on(&[tid.to_string()])?.is_some() {
            return Ok(None);
        }
        let caller = crate::bot::person_caller(st, &person)?;
        let sender = caller.as_ref().and_then(sender_of);
        let (Some(caller), Some(sender)) = (caller, sender) else {
            st.remove_follow_up(seq)?;
            continue;
        };
        if !super::people::may_send_at(st, &caller, &aid)? {
            st.remove_follow_up(seq)?;
            continue;
        }
        let ctx = clax_http::bot::caller_ctx(st, &caller)?;
        match start_run(
            st,
            bot,
            &ctx,
            &sender,
            &aid,
            RequestKind::Thread,
            vec![tid.to_string()],
        ) {
            Ok(r) => {
                st.remove_follow_up(seq)?;
                return Ok(Some(r.id));
            }
            // Another run took the thread meanwhile: its end answers them.
            Err(CoreError::Invalid {
                code: "run_active", ..
            }) => return Ok(None),
            Err(e) if is_refusal(&e) => st.remove_follow_up(seq)?,
            Err(CoreError::NotFound) => {
                st.drop_follow_ups(tid)?;
                return Ok(None);
            }
            Err(e) => return Err(e),
        }
    }
    Ok(None)
}

/// ClaxBot as `GET /api/agents` lists it for `person` (spec §6.4): the
/// built-in agent, `live` when a run for them may start now, else with
/// why not (`unavailable`: `no_flag`, `no_credits`, `not_configured`,
/// `model_not_priced`). The fields every agent has are there, as an idle
/// agent's.
///
/// # Errors
/// The store's.
pub fn roster_entry(st: &Store, bot: &Bot, person: &str) -> clax_core::Result<Value> {
    let refused = refusal(st, bot, person)?;
    Ok(json!({
        "handle": clax_http::bot::HANDLE, "name": clax_http::bot::NAME,
        "harness": clax_http::bot::HANDLE, "builtin": true, "person": null, "project": null,
        "live": refused.is_none(), "unavailable": refused.map(unavailable),
        "state": "idle", "since": null, "blocked": null, "threads_owned": null,
        "working": [], "unread": null,
    }))
}

/// The error a refusal `code` for `person` answers (403 class, the code
/// its own).
///
/// # Errors
/// The store's.
pub fn refused_error(st: &Store, person: &str, code: &'static str) -> clax_core::Result<CoreError> {
    let message = match code {
        "no_flag" => "ClaxBot is not turned on for you: an admin can turn it on".to_string(),
        "credits_exhausted" => {
            let w = st.week_usage_now(person)?;
            format!("this week's credits are used up; they reset at {}", w.end)
        }
        "model_not_priced" => {
            "ClaxBot's model has no price yet: an admin sets one under Pricing".to_string()
        }
        _ => "ClaxBot is not set up on this Clax: no model key".to_string(),
    };
    Ok(CoreError::invalid(code, message))
}

/// The person a run `caller` asks for acts for: the owner for the owner
/// and the owner's agents (a grant of the owner's row included), a
/// connected person for them and their agents; `None` for anyone else.
pub fn acting_for(caller: &Caller) -> Option<String> {
    match caller {
        Caller::Owner { .. } | Caller::OwnerAgent { .. } => Some(OWNER.into()),
        Caller::PersonAgent { person, .. } => {
            Some(person.clone().unwrap_or_else(|| OWNER.to_string()))
        }
        Caller::Person { viewer } => Some(viewer.public_id.clone()),
        Caller::Viewer { .. } | Caller::Anonymous => None,
    }
}

/// That every one of `thread_ids` is an open thread of artifact `aid`.
///
/// # Errors
/// 400 `invalid_args` for none; `NotFound` for a thread of another
/// artifact or none; `thread_resolved` for a resolved one.
pub fn check_threads(st: &Store, aid: &ArtifactId, thread_ids: &[String]) -> clax_core::Result<()> {
    if thread_ids.is_empty() || thread_ids.len() > 50 {
        return Err(CoreError::invalid(
            "invalid_args",
            "a run takes 1 to 50 threads of its artifact",
        ));
    }
    for tid in thread_ids {
        match st.get_thread(tid)? {
            Some(t) if t.artifact_id == aid.as_str() => {
                if t.status == "resolved" {
                    return Err(CoreError::invalid(
                        "thread_resolved",
                        "a resolved thread cannot be sent; add a comment to reopen it",
                    ));
                }
            }
            _ => return Err(CoreError::NotFound),
        }
    }
    Ok(())
}

/// `POST /api/bot/runs {thread_ids, artifact_id}` (see the module
/// documentation): the browser's send to ClaxBot.
pub async fn create(
    State(s): State<AppState>,
    d: DeniedToGrants,
    _o: SameOrigin,
    audit: DeferredAudit,
    req: Result<Json<StartBody>, JsonRejection>,
) -> Result<Response, ApiError> {
    d.refuse_agents()?;
    let caller = d.caller(&s).await?;
    let person = may_use(&caller)?;
    let b = body(req)?;
    let id = ArtifactId::parse(&b.artifact_id)
        .map_err(|_| ApiError::bad_request("invalid_artifact", "not an artifact ID"))?;
    let live = s.live_ids.contains(id.as_str());
    clax_http::seats::require_seat(&s, &caller, &id).await?;
    let (hosted, bot) = (s.hosted.is_some(), s.bot.clone());
    let run = s
        .store_call(move |st| {
            st.get_artifact(&id)?.ok_or(CoreError::NotFound)?;
            if !reads_artifact(st, hosted, &caller, id.as_str(), live)? {
                return Err(CoreError::NotFound);
            }
            if !super::people::may_send_at(st, &caller, &id)? {
                return Err(CoreError::invalid(
                    "not_permitted",
                    "you may not send this artifact's threads",
                ));
            }
            check_threads(st, &id, &b.thread_ids)?;
            let ctx = audit.resolve(st)?;
            let sender = Sender {
                person,
                agent_grant: None,
            };
            let run = start_run(
                st,
                &bot,
                &ctx,
                &sender,
                &id,
                RequestKind::Thread,
                b.thread_ids,
            )?;
            run_view(st, &run)
        })
        .await?;
    if let Some(rid) = run["id"].as_str() {
        s.bot.runs.started(rid);
    }
    Ok((StatusCode::CREATED, Json(json!({"run": run}))).into_response())
}

/// `POST /api/bot/runs/<id>/cancel` (see the module documentation).
pub async fn cancel(
    State(s): State<AppState>,
    d: DeniedToGrants,
    _o: SameOrigin,
    audit: DeferredAudit,
    p: Result<Path<String>, PathRejection>,
) -> Result<Json<Value>, ApiError> {
    d.refuse_agents()?;
    let caller = run_caller(&s, &d).await?;
    let rid = path(p)?;
    let (hosted, live_ids) = (s.hosted.is_some(), s.live_ids.clone());
    let v = s
        .store_call(move |st| {
            let run = st.run(&rid)?.ok_or(CoreError::NotFound)?;
            let live = live_ids.contains(&run.artifact_id);
            let access = run_access(st, hosted, live, &caller, &run)?;
            if !access.controls() {
                return Err(CoreError::invalid(
                    "not_permitted",
                    "only the person this run acts for, or an admin, stops it",
                ));
            }
            let ctx = audit.resolve(st)?;
            let run = st.cancel_run(&ctx, &run.id)?;
            let mut v = run_view(st, &run)?;
            if access == RunAccess::Overseer {
                for_overseer(&mut v);
            }
            if !sees_instance_failures(st, &caller)? {
                run_without_instance_failure(&mut v, run.key_source == KeySource::Instance);
            }
            Ok(v)
        })
        .await?;
    if let Some(rid) = v["id"].as_str() {
        s.bot.runs.cancelled(rid);
    }
    Ok(Json(json!({"run": v})))
}

/// The content security policy of a draft's files: they run sandboxed,
/// never same-origin with the API.
const DRAFT_POLICY: &str = "sandbox allow-scripts allow-forms allow-modals allow-popups";

/// `GET /api/bot/runs/<id>/draft/` and `…/draft/<path>`: a run's draft
/// (its writes over the version it was based on), read-only, for the
/// person it acts for and admins who read its artifact
/// ([`RunAccess::reads_draft`]; 404 for anyone else); served sandboxed,
/// as page content on the main origin is.
pub async fn draft_index(
    s: State<AppState>,
    d: DeniedToGrants,
    p: Result<Path<String>, PathRejection>,
) -> Result<Response, ApiError> {
    let rid = path(p)?;
    serve_draft(s, d, rid, clax_core::publish::INDEX.to_string()).await
}

/// See [`draft_index`].
pub async fn draft_file(
    s: State<AppState>,
    d: DeniedToGrants,
    p: Result<Path<(String, String)>, PathRejection>,
) -> Result<Response, ApiError> {
    let (rid, file) = path(p)?;
    serve_draft(s, d, rid, file).await
}

async fn serve_draft(
    State(s): State<AppState>,
    d: DeniedToGrants,
    rid: String,
    file: String,
) -> Result<Response, ApiError> {
    d.refuse_agents()?;
    let caller = run_caller(&s, &d).await?;
    let (hosted, live_ids) = (s.hosted.is_some(), s.live_ids.clone());
    let found = s
        .store_call_async(move |st| async move {
            let run = st.run(&rid)?.ok_or(CoreError::NotFound)?;
            let live = live_ids.contains(&run.artifact_id);
            if !run_access(&st, hosted, live, &caller, &run)?.reads_draft() {
                return Err(CoreError::NotFound);
            }
            if let Some(f) = st
                .draft_files(&run.id)?
                .into_iter()
                .find(|f| f.path == file)
            {
                return Ok(f.content.map(|c| {
                    let ct = f
                        .content_type
                        .unwrap_or_else(|| clax_core::publish::content_type_for(&file));
                    (c, ct)
                }));
            }
            // A run with no artifact has no version under its draft.
            let Some(aid) = run.artifact() else {
                return Ok(None);
            };
            let id = ArtifactId::parse(aid)?;
            Ok(st
                .read_file_async(&id, run.base_version, &file)
                .await?
                .map(|(b, m)| (b, m.content_type)))
        })
        .await?;
    let (bytes, content_type) = found.ok_or_else(ApiError::not_found)?;
    Ok((
        [
            (header::CONTENT_TYPE, content_type),
            (header::CONTENT_SECURITY_POLICY, DRAFT_POLICY.to_string()),
            (header::CACHE_CONTROL, "no-store".to_string()),
            (
                header::HeaderName::from_static("x-content-type-options"),
                "nosniff".to_string(),
            ),
        ],
        bytes,
    )
        .into_response())
}

/// The ID of the newest event a run's committed steps hold, as its
/// event stream numbers them (`<step>.<attempt>:<seq>`): the last
/// committed step's `step_done`, or the run's `run_end` once it ended;
/// `None` before any step is committed.
///
/// # Errors
/// The store's.
pub fn last_event_id(st: &Store, run: &Run) -> clax_core::Result<Option<String>> {
    use clax_bot::events::DONE_SEQ;
    let Some((run, steps, _)) = st.run_with_readable_steps(&run.id)? else {
        return Ok(None);
    };
    Ok(steps
        .iter()
        .rev()
        .find(|s| s.committed_at.is_some())
        .map(|s| {
            let ended = s.kind.ends_as().is_some() && run.status.is_terminal();
            let seq = if ended { DONE_SEQ + 1 } else { DONE_SEQ };
            format!("{}.{}:{seq}", s.n, s.attempt)
        }))
}

/// Run `run`'s credits by step, from its usage rows.
fn credits_by_step(st: &Store, run: &str) -> clax_core::Result<BTreeMap<i64, i64>> {
    let mut out = BTreeMap::new();
    for r in st.usage_of_run(run)? {
        if let Some(n) = r.step_n {
            *out.entry(n).or_insert(0) += r.credits_milli;
        }
    }
    Ok(out)
}

/// One step as the run routes show it (spec §10): `{n, kind, status,
/// started_at, ended_at, credits_milli}` and, once committed, what its kind
/// did: a turn's narration (`text`), model, tokens and key; a script's
/// title, code, calls, logs, value, error and CPU time; a finish's
/// summary; a give-up's or a stop's reason and, for one a failed model
/// call ended, `error_detail`: what the provider answered (`{class, status,
/// type, message, request_id}`, `clax_sample`'s `ErrorDetail::to_json`,
/// plain text, bounded, never the key; with `key_source`, the key the call
/// ran on), absent for a step stored without it. Readers of the artifact
/// never see it ([`for_reader`]), nor does anyone but an admin of a call
/// on the instance's key ([`without_instance_failure`]).
pub fn step_view(s: &clax_store::bot_runs::Step, credits_milli: i64) -> Value {
    use clax_store::bot_runs::StepKind;
    let mut v = json!({
        "n": s.n, "kind": s.kind.as_str(),
        "status": if s.committed_at.is_some() { "done" } else { "running" },
        "started_at": s.started_at, "ended_at": s.committed_at, "credits_milli": credits_milli,
    });
    let Some(p) = &s.payload else {
        return v;
    };
    let o = v.as_object_mut().expect("an object");
    let mut set = |k: &str, x: Value| {
        if !x.is_null() {
            o.insert(k.to_string(), x);
        }
    };
    match s.kind {
        StepKind::Turn => {
            let text: Vec<&str> = p["assistant"]
                .as_array()
                .map(|bs| {
                    bs.iter()
                        .filter(|b| b["type"] == "text")
                        .filter_map(|b| b["text"].as_str())
                        .collect()
                })
                .unwrap_or_default();
            let u = &p["usage"];
            let n = |k: &str| u[k].as_i64().unwrap_or(0);
            set("text", json!(text.join("\n\n")));
            set("model", p["model"].clone());
            set("key_source", p["key_source"].clone());
            set(
                "input_tokens",
                json!(n("input_tokens") + n("cache_creation_input_tokens")),
            );
            set("cached_tokens", json!(n("cache_read_input_tokens")));
            set("output_tokens", json!(n("output_tokens")));
        }
        StepKind::Script => {
            let out = &p["outcome"];
            set("title", p["title"].clone());
            set("code", p["code"].clone());
            let calls: Vec<Value> = p["calls"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|c| {
                    let mut v = json!({"op": c["op"], "target": c["target"], "ok": c["ok"].as_bool().unwrap_or(false),
                           "ms": c["ms"].as_u64().unwrap_or(0), "error": c["code"]});
                    clax_bot::events::with_web_fields(&mut v, c["cost_milli"].as_i64(), c.get("web"));
                    v
                })
                .collect();
            set("calls", json!(calls));
            set("logs", out["logs"].clone());
            set("value", out["value"].clone());
            set("error", out["error"]["message"].clone());
            set("cpu_ms", json!(out["cpu_us"].as_u64().unwrap_or(0) / 1000));
        }
        StepKind::Finish => {
            set("summary", p["summary"].clone());
            // The pages the run read, as the run panel lists them.
            if p["sources"].as_array().is_some_and(|a| !a.is_empty()) {
                set("sources", p["sources"].clone());
            }
        }
        _ => {
            let reason = if p["reason"].is_null() {
                p["code"].clone()
            } else {
                p["reason"].clone()
            };
            set("reason", reason);
            set("error_detail", p["error_detail"].clone());
        }
    }
    v
}

/// A run's steps as `GET /api/bot/runs/<id>` shows them ([`step_view`]).
///
/// # Errors
/// The store's.
pub fn steps_view(
    st: &Store,
    run: &str,
    steps: &[clax_store::bot_runs::Step],
) -> clax_core::Result<Vec<Value>> {
    let credits = credits_by_step(st, run)?;
    Ok(steps
        .iter()
        .map(|s| step_view(s, credits.get(&s.n).copied().unwrap_or(0)))
        .collect())
}

/// Whether `caller` is shown what the provider said of `run`'s failed
/// model calls on the instance's key: an admin is (the provider failure
/// log holds the same, `GET /api/admin/provider/failures`); no one else
/// is, the run's own person included. A failure on the person's own key
/// is shown them, and to whoever else sees the run's steps as today.
///
/// # Errors
/// The store's.
pub fn sees_instance_failures(st: &Store, caller: &Caller) -> clax_core::Result<bool> {
    Ok(role_of(st, caller)?.is_admin())
}

/// The stop reasons of a failed model call, which say what about the
/// provider or the key failed.
const PROVIDER_STOPS: [&str; 2] = ["key_rejected", "model_error"];

/// Step view `step` ([`step_view`]) as one who does not see the
/// instance's failures ([`sees_instance_failures`]) is shown it, of a run
/// on the instance's key (`on_instance`) or whose failed call was on it
/// (its `error_detail.key_source`): a stop for a failed model call
/// without `error_detail`, its `reason` `model_error` (a stored
/// `key_rejected` included: the stored code is kept), and with
/// `instance_problem: {busy}`, whether the provider was limiting or
/// overloaded, which Clax tells them in its own words. Whether it was
/// such a stop.
pub fn without_instance_failure(step: &mut Value, on_instance: bool) -> bool {
    let stop = step["kind"] == "stopped"
        && step["reason"]
            .as_str()
            .is_some_and(|r| PROVIDER_STOPS.contains(&r));
    let instance = on_instance || step["error_detail"]["key_source"] == "instance";
    if !stop || !instance {
        return false;
    }
    let busy = matches!(
        step["error_detail"]["class"].as_str(),
        Some("rate_limited" | "overloaded")
    );
    if let Some(o) = step.as_object_mut() {
        o.remove("error_detail");
        o.insert("reason".into(), json!("model_error"));
        o.insert("instance_problem".into(), json!({"busy": busy}));
    }
    true
}

/// Run view `run` ([`run_view`]) as [`without_instance_failure`] says,
/// with its `steps` when it has them: its `reason` `model_error` for a
/// stored `key_rejected`, when it ran on the instance's key or a step's
/// failed call did.
pub fn run_without_instance_failure(run: &mut Value, on_instance: bool) {
    let mut hid = false;
    if let Some(Value::Array(steps)) = run.get_mut("steps") {
        for s in steps {
            hid |= without_instance_failure(s, on_instance);
        }
    }
    if (on_instance || hid) && run["reason"] == "key_rejected" {
        run["reason"] = json!("model_error");
    }
}

/// Event `data` of `event` ([`panel_event`]) as [`without_instance_failure`]
/// says.
fn event_without_instance_failure(mut data: Value, on_instance: bool) -> Value {
    let hid =
        data.get("step").is_some() && without_instance_failure(&mut data["step"], on_instance);
    if data.get("run").is_some() {
        run_without_instance_failure(&mut data["run"], on_instance || hid);
    }
    data
}

/// What of a step someone who only reads the run's artifact sees (neither
/// the person it acts for nor an admin): its place, kind, state, times,
/// credits, a script's title and its calls' ops and outcomes, a finish's
/// summary or an end's reason; never what was read with the acting
/// person's rights: narration, code, values, logs, errors, what a provider
/// answered a failed model call (`error_detail`), a call's target or its
/// web query or URL (`web`). A finish's `sources` stay: they are
/// part of the reply ClaxBot posts, which readers of the artifact see.
pub fn for_reader(step: &mut Value) {
    if let Some(o) = step.as_object_mut() {
        for k in [
            "text",
            "code",
            "value",
            "logs",
            "error",
            "error_detail",
            "input_tokens",
            "cached_tokens",
            "output_tokens",
            "key_source",
            "cpu_ms",
        ] {
            o.remove(k);
        }
        if let Some(Value::Array(calls)) = o.get_mut("calls") {
            for c in calls {
                if let Some(c) = c.as_object_mut() {
                    c.remove("target");
                    c.remove("error");
                    c.remove("web");
                }
            }
        }
    }
}

/// Event `data` of `event` as a reader ([`for_reader`]) sees it, or `None`
/// for one they do not see (narration as it streams).
fn event_for_reader(event: &str, mut data: Value) -> Option<Value> {
    match event {
        "turn_delta" => None,
        "script" => Some(json!({"step": data["step"], "title": data["title"]})),
        "call" => {
            if let Some(c) = data["call"].as_object_mut() {
                c.remove("target");
                c.remove("error");
                c.remove("web");
            }
            Some(data)
        }
        "step_started" | "step_done" => {
            for_reader(&mut data["step"]);
            Some(data)
        }
        _ => Some(data),
    }
}

/// How often an event stream that sends nothing checks its reader may
/// still see the run; every step's end checks it too.
const RECHECK_EVERY: std::time::Duration = std::time::Duration::from_secs(180);

/// Run event `ev` as the events route sends it (spec §10), its data in
/// the shape the run panel reads: `step_started {step}`, `turn_delta
/// {step, text}` (narration only), `script {step, title, code}`, `call
/// {step, call}`, `step_done {step, run}` and `run_end {run}`, the steps
/// and the run read from the store as committed. `None` for an event the
/// panel does not show (a thinking or tool-input delta).
///
/// # Errors
/// The store's.
pub fn panel_event(
    st: &Store,
    run_id: &str,
    ev: &clax_bot::RunEvent,
) -> clax_core::Result<Option<Value>> {
    let d = &ev.data;
    let n = ev.id.step;
    Ok(Some(match ev.event {
        "step_started" => {
            let step = st
                .run_with_readable_steps(run_id)?
                .and_then(|(_, steps, _)| steps.into_iter().find(|s| s.n == n))
                .map_or_else(
                    || json!({"n": n, "kind": d["kind"], "status": "running", "started_at": st.now(),
                              "credits_milli": 0}),
                    |s| {
                        // Begun (again, or replayed from its start): its
                        // content follows in the step's later events.
                        let mut v = step_view(&s, 0);
                        v["status"] = json!("running");
                        v["ended_at"] = Value::Null;
                        if let Some(o) = v.as_object_mut() {
                            for k in ["text", "calls", "logs", "value", "error", "error_detail", "instance_problem", "summary", "sources", "reason"] {
                                o.remove(k);
                            }
                        }
                        v
                    },
                );
            json!({"step": step})
        }
        "turn_delta" => {
            if d["type"] != "text" {
                return Ok(None);
            }
            json!({"step": n, "text": d["text"]})
        }
        "script" => json!({"step": n, "title": d["title"], "code": d["code"]}),
        "call" => {
            let mut call = json!({"op": d["op"], "target": d["target"], "ok": d["ok"],
                                  "ms": d["ms"].as_u64().unwrap_or(0), "error": d["code"]});
            clax_bot::events::with_web_fields(&mut call, d["cost_milli"].as_i64(), d.get("web"));
            json!({"step": n, "call": call})
        }
        "step_done" => {
            let Some((run, steps, _)) = st.run_with_readable_steps(run_id)? else {
                return Ok(None);
            };
            let credits = credits_by_step(st, run_id)?;
            let step = steps
                .iter()
                .find(|s| s.n == n)
                .map(|s| step_view(s, credits.get(&s.n).copied().unwrap_or(0)))
                .unwrap_or_else(|| {
                    json!({"n": n, "kind": d["kind"], "status": "done",
                                         "credits_milli": d["credits_milli"]})
                });
            json!({"step": step, "run": run_view(st, &run)?})
        }
        "run_end" => {
            let Some(run) = st.run(run_id)? else {
                return Ok(None);
            };
            json!({"run": run_view(st, &run)?})
        }
        _ => return Ok(None),
    }))
}

/// `GET /api/bot/runs/<id>/events` (spec §10): the run's events as SSE,
/// each with its ID `<step>.<attempt>:<seq>`. With `Last-Event-ID`, every
/// event after it, then the live ones; without, from the run's first.
/// The stream ends after `run_end`, when the reader falls too far behind
/// (it reconnects with the last ID it applied), and when the daemon stops.
/// Who may: as `GET /api/bot/runs/<id>`, but never an overseer
/// ([`RunAccess::Overseer`], 404), and a reader of the artifact
/// alone sees what [`for_reader`] leaves; access is checked again at
/// every step's end and every [`RECHECK_EVERY`] of quiet, and the stream
/// ends once it is gone. A stream opened with an owner browser session
/// ends when that session does (`clax logout`,
/// [`clax_http::local_trust::session_ended`]), as the event streams
/// and sockets do. Opening it records `view.run` (at most once in five
/// minutes per viewer and run).
pub async fn events(
    State(s): State<AppState>,
    d: DeniedToGrants,
    who: Identity,
    headers: axum::http::HeaderMap,
    extensions: axum::http::Extensions,
    p: Result<Path<String>, PathRejection>,
) -> Result<Response, ApiError> {
    d.refuse_agents()?;
    let caller = run_caller(&s, &d).await?;
    let rid = path(p)?;
    let after = headers
        .get("last-event-id")
        .and_then(|v| v.to_str().ok())
        .and_then(clax_bot::EventId::parse);
    let (hosted, live_ids, bot) = (s.hosted.is_some(), s.live_ids.clone(), s.bot.clone());
    let (r, c) = (rid.clone(), caller.clone());
    let (access, bare, hide, sub) = s
        .store_call(move |st| {
            let run = st.run(&r)?.ok_or(CoreError::NotFound)?;
            let live = live_ids.contains(&run.artifact_id);
            let access = run_access(st, hosted, live, &c, &run)?;
            if access == RunAccess::Overseer {
                return Err(CoreError::NotFound);
            }
            let bare = access.reads_as_reader()
                && super::bot_joins::hides_hosts(
                    st,
                    super::bot_joins::hosts_bind(&bot, hosted),
                    &run.id,
                )?;
            let mut rec = clax_http::bot::view(st, AuditKind::ViewRun).with("run", run.id.as_str());
            if hosted {
                rec.ids.artifact = run.artifact().map(str::to_string);
            }
            record_view(st, &bot, &who, &c, &run.id, rec)?;
            // Who is not shown the instance's failures: whether the run is
            // on its key.
            let hide =
                (!sees_instance_failures(st, &c)?).then_some(run.key_source == KeySource::Instance);
            Ok((
                access,
                bare,
                hide,
                bot.events.subscribe(st, &run.id, after)?,
            ))
        })
        .await?;
    struct Feed {
        s: AppState,
        sub: clax_bot::Subscription,
        rid: String,
        caller: Caller,
        reader: bool,
        /// A reader of a run a host's surface is bound into, who sees
        /// its steps bare ([`super::bot_joins::for_reader_of_hosts`]).
        bare: bool,
        /// For one not shown the instance's failures
        /// ([`event_without_instance_failure`]): whether the run is on the
        /// instance's key.
        hide: Option<bool>,
        checked: clax_rt::time::Instant,
        done: bool,
    }
    /// Whether `f`'s caller may still see its run.
    async fn still(f: &Feed) -> bool {
        let (rid, caller, hosted, live_ids) = (
            f.rid.clone(),
            f.caller.clone(),
            f.s.hosted.is_some(),
            f.s.live_ids.clone(),
        );
        f.s.store_call(move |st| {
            let Some(run) = st.run(&rid)? else {
                return Ok(false);
            };
            let live = live_ids.contains(&run.artifact_id);
            Ok(run_access(st, hosted, live, &caller, &run).is_ok_and(|a| a != RunAccess::Overseer))
        })
        .await
        .unwrap_or(false)
    }
    let feed = Feed {
        s: s.clone(),
        sub,
        rid,
        caller,
        reader: access.reads_as_reader(),
        bare,
        hide,
        checked: clax_rt::time::Instant::now(),
        done: false,
    };
    let chunks = futures::stream::unfold(feed, |mut f| async move {
        loop {
            if f.done || *f.s.shutdown.borrow() {
                return None;
            }
            let keep = f.s.sse_keep_alive;
            let next = match clax_rt::time::timeout(keep, f.sub.next()).await {
                Err(_) => {
                    if f.checked.elapsed() >= RECHECK_EVERY {
                        if !still(&f).await {
                            return None;
                        }
                        f.checked = clax_rt::time::Instant::now();
                    }
                    return Some((
                        Ok::<_, std::convert::Infallible>(": keep-alive\n\n".to_string()),
                        f,
                    ));
                }
                Ok(Ok(Some(ev))) => ev,
                Ok(Ok(None)) | Ok(Err(_)) => return None,
            };
            // At a step's end, whoever reads must still be allowed to.
            if matches!(next.event, "step_done" | "run_end") {
                if !still(&f).await {
                    return None;
                }
                f.checked = clax_rt::time::Instant::now();
            }
            if next.event == "run_end" {
                f.done = true;
            }
            let (rid, ev) = (f.rid.clone(), next.clone());
            let data =
                f.s.store_call(move |st| panel_event(st, &rid, &ev))
                    .await
                    .ok()
                    .flatten();
            let data = match (data, f.hide) {
                (Some(d), Some(on_instance)) => {
                    Some(event_without_instance_failure(d, on_instance))
                }
                (d, _) => d,
            };
            let data = match data {
                Some(d) if f.reader => event_for_reader(next.event, d),
                d => d,
            };
            let data = match data {
                Some(d) if f.bare => super::bot_joins::event_for_reader_of_hosts(next.event, d),
                d => d,
            };
            if let Some(data) = data {
                let frame = format!("id: {}\nevent: {}\ndata: {}\n\n", next.id, next.event, data);
                return Some((Ok(frame), f));
            }
        }
    });
    let ended = clax_http::local_trust::session_ended(&s.owner_sessions, &extensions);
    let chunks = futures::StreamExt::take_until(chunks, ended);
    let mut res = axum::body::Body::from_stream(chunks).into_response();
    let h = res.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        axum::http::HeaderValue::from_static("text/event-stream"),
    );
    h.insert(
        header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-cache"),
    );
    h.insert(
        "x-accel-buffering",
        axum::http::HeaderValue::from_static("no"),
    );
    Ok(res)
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::{
        event_for_reader, event_without_instance_failure, for_reader, panel_event, quartiles,
        run_without_instance_failure, step_view, without_instance_failure,
    };
    use serde_json::{Value, json};

    /// A web call as the run loop records it in a step's `calls` and on a
    /// live `call` event.
    fn web_call() -> Value {
        json!({"op": "web.fetch", "target": null, "ok": true, "code": null, "ms": 3,
               "cost_milli": 1, "web": {"url": "https://example.com/a", "source": "comment"}})
    }

    #[test]
    fn a_web_calls_cost_and_source_reach_the_step_view_and_the_call_event() {
        let step = clax_store::bot_runs::Step {
            run_id: "r1".into(),
            n: 2,
            kind: clax_store::bot_runs::StepKind::Script,
            started_at: "2026-11-03T10:00:00Z".into(),
            attempt: 1,
            committed_at: Some("2026-11-03T10:00:01Z".into()),
            payload: Some(json!({"title": "Read", "code": "…", "calls": [web_call(),
                {"op": "files.list", "target": null, "ok": true, "code": null, "ms": 0}]})),
            observed: Vec::new(),
            failures: 0,
        };
        let mut v = step_view(&step, 1);
        let calls = &v["calls"];
        assert_eq!(calls[0]["cost_milli"], 1, "{v}");
        assert_eq!(calls[0]["web"]["source"], "comment", "{v}");
        assert!(calls[1].get("cost_milli").is_none() && calls[1].get("web").is_none());
        for_reader(&mut v);
        assert!(v["calls"][0].get("web").is_none(), "{v}");
        assert_eq!(v["calls"][0]["cost_milli"], 1);

        let dir = tempfile::tempdir().unwrap();
        let st = clax_store::Store::open(&clax_core::Home::at(dir.path().join("ax"))).unwrap();
        let ev = clax_bot::RunEvent {
            id: clax_bot::EventId {
                step: 2,
                attempt: 1,
                seq: 1,
            },
            event: "call",
            data: web_call(),
        };
        let out = panel_event(&st, "r1", &ev).unwrap().unwrap();
        assert_eq!(out["call"]["cost_milli"], 1, "{out}");
        assert_eq!(out["call"]["web"]["url"], "https://example.com/a", "{out}");
        let read = event_for_reader("call", out).unwrap();
        assert!(read["call"].get("web").is_none(), "{read}");
    }

    #[test]
    fn a_finish_steps_sources_reach_the_step_view_and_survive_for_reader() {
        let finish = |payload: Value| clax_store::bot_runs::Step {
            run_id: "r1".into(),
            n: 3,
            kind: clax_store::bot_runs::StepKind::Finish,
            started_at: "2026-11-03T10:00:00Z".into(),
            attempt: 1,
            committed_at: Some("2026-11-03T10:00:01Z".into()),
            payload: Some(payload),
            observed: Vec::new(),
            failures: 0,
        };
        let sources = json!([{"title": "Runes", "url": "https://docs.example.com/runes"}]);
        let mut v = step_view(&finish(json!({"summary": "Done.", "sources": sources})), 0);
        assert_eq!(v["sources"], sources, "{v}");
        for_reader(&mut v);
        assert_eq!(v["sources"], sources, "{v}");
        assert_eq!(v["summary"], "Done.");
        // A run that read no page has none to list.
        let v = step_view(&finish(json!({"summary": "Done.", "sources": []})), 0);
        assert!(v.get("sources").is_none(), "{v}");
        let v = step_view(&finish(json!({"summary": "Done."})), 0);
        assert!(v.get("sources").is_none(), "{v}");
    }

    #[test]
    fn a_stopped_steps_error_detail_reaches_the_step_view_and_never_a_reader() {
        let stopped = |payload: Value| clax_store::bot_runs::Step {
            run_id: "r1".into(),
            n: 2,
            kind: clax_store::bot_runs::StepKind::Stopped,
            started_at: "2026-11-03T10:00:00Z".into(),
            attempt: 1,
            committed_at: Some("2026-11-03T10:00:01Z".into()),
            payload: Some(payload),
            observed: Vec::new(),
            failures: 0,
        };
        let detail = json!({"class": "invalid_request", "status": 400,
                            "type": "invalid_request_error", "message": "max_tokens: too large",
                            "request_id": "req_011"});
        let mut v = step_view(
            &stopped(
                json!({"reason": "model_error", "error": "the provider refused the request (HTTP 400)",
                            "error_detail": detail}),
            ),
            0,
        );
        assert_eq!(v["reason"], "model_error", "{v}");
        assert_eq!(v["error_detail"], detail, "{v}");
        let mut event = json!({"step": v.clone()});
        for_reader(&mut v);
        assert!(v.get("error_detail").is_none(), "{v}");
        assert_eq!(v["reason"], "model_error");
        let read = event_for_reader("step_done", std::mem::take(&mut event)).unwrap();
        assert!(read["step"].get("error_detail").is_none(), "{read}");

        // A step stored before `error_detail` was kept reads as it did.
        let old = step_view(
            &stopped(json!({"reason": "model_error", "error": "invalid request: bad request"})),
            0,
        );
        assert_eq!(
            old,
            json!({"n": 2, "kind": "stopped", "status": "done",
                   "started_at": "2026-11-03T10:00:00Z", "ended_at": "2026-11-03T10:00:01Z",
                   "credits_milli": 0, "reason": "model_error"})
        );
    }

    #[test]
    fn an_instance_keys_failure_reads_in_claxs_words_to_one_not_shown_it() {
        let stop = |reason: &str, detail: Value| {
            let mut v = json!({"n": 2, "kind": "stopped", "status": "done", "reason": reason});
            if !detail.is_null() {
                v["error_detail"] = detail;
            }
            v
        };
        let said = json!({"class": "auth", "status": 401, "type": "authentication_error",
                          "message": "zq7 revoked", "request_id": "req_zq7",
                          "key_source": "instance"});
        // A run on the instance's key: no detail, `model_error`, a problem.
        let mut run = json!({"reason": "key_rejected", "steps": [
            {"n": 1, "kind": "turn"}, stop("key_rejected", said.clone())]});
        run_without_instance_failure(&mut run, true);
        assert_eq!(
            run,
            json!({"reason": "model_error", "steps": [{"n": 1, "kind": "turn"},
                   {"n": 2, "kind": "stopped", "status": "done", "reason": "model_error",
                    "instance_problem": {"busy": false}}]})
        );
        for k in ["zq7", "401", "authentication_error", "key_rejected"] {
            assert!(!run.to_string().contains(k), "{k}: {run}");
        }
        // A stop stored before its detail was kept reads the same.
        let mut old = stop("model_error", Value::Null);
        assert!(without_instance_failure(&mut old, true));
        assert_eq!(old["instance_problem"], json!({"busy": false}));
        // A limiting or overloaded provider is said to be busy.
        let mut busy = stop(
            "model_error",
            json!({"class": "overloaded", "key_source": "instance"}),
        );
        assert!(without_instance_failure(&mut busy, true));
        assert_eq!(busy["instance_problem"], json!({"busy": true}));
        // A run recorded on an own key whose call ran on the instance's.
        let mut switched = stop("key_rejected", said);
        assert!(without_instance_failure(&mut switched, false));
        assert!(switched.get("error_detail").is_none());
        // An own key's failure, and any other stop, are left as they are.
        let own = stop(
            "key_rejected",
            json!({"class": "auth", "key_source": "own"}),
        );
        let mut kept = own.clone();
        assert!(!without_instance_failure(&mut kept, false));
        assert_eq!(kept, own);
        let mut capped = stop("run_cap", Value::Null);
        assert!(!without_instance_failure(&mut capped, true));
        assert_eq!(capped, stop("run_cap", Value::Null));
        let mut own_run = json!({"reason": "key_rejected"});
        run_without_instance_failure(&mut own_run, false);
        assert_eq!(own_run["reason"], "key_rejected");
        // An event's step and run alike.
        let ev = event_without_instance_failure(
            json!({"step": stop("key_rejected", json!({"class": "auth", "key_source": "instance"})),
                   "run": {"reason": "key_rejected"}}),
            false,
        );
        assert_eq!(ev["run"]["reason"], "model_error", "{ev}");
        assert!(ev["step"].get("error_detail").is_none(), "{ev}");
    }

    #[test]
    fn estimates_are_the_middle_half_of_recent_runs() {
        assert_eq!(quartiles(vec![]), None);
        assert_eq!(quartiles(vec![7]), Some((7, 7)));
        assert_eq!(quartiles(vec![40, 10, 30, 20, 50]), Some((20, 40)));
    }
}
