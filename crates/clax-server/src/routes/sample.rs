//! The `sample` capability's routes (spec §6 "Sample"; `docs/contract.md`
//! "Sample protocol"). All three refuse a foreign `Origin`: pages reach them
//! only through the shell, which asks the viewer's consent first. Only the
//! owner's browser spends the key: the call and tool-result routes need the
//! bearer token (401 `unauthorized`) and a browser: the owner cookie, or a
//! viewer cookie not yet claimed for the owner (403 `forbidden`:
//! an agent or a script holding the token is not a browser), and the status
//! route answers `available: false` to a caller without the token. The call
//! route streams `start`, `text`, `tool_call`, and one `done` or `error` over
//! SSE; closing the stream cancels the call.
//!
//! An app calls only once the owner approved its declaration of `sample`
//! (403 `not_approved` until then, whatever grant is kept), with the owner's
//! grant, kept per artifact until revoked
//! (`/api/artifacts/{aid}/sample-grant`; 403 `not_granted` without it), and
//! within its daily cost cap (`[sample] daily_cost_cap_usd`, priced from each
//! round's usage; 429 `rate_limited` once the day's spend reaches it).
//!
//! The key a call spends ([`provider_now`]): the `[sample]` sampler's when
//! it has one (its `api_key_env` variable's, or a host app's slot), else,
//! on a daemon that is not hosted, the key ClaxBot's runs take for the
//! owner, read on every call.

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::http::StatusCode;
#[cfg(not(target_arch = "wasm32"))]
use axum::response::sse::KeepAlive;
use axum::response::sse::{Event as SseEvent, Sse};
use axum::response::{IntoResponse, Response};
use chrono::NaiveDate;
use clax_core::audit::AuditCtx;
use clax_http::agent::DeniedToGrants;
use clax_http::auth::RequireToken;
use clax_http::error::ApiError;
use clax_http::headers::parse_id;
use clax_http::identity::Identity;
use clax_http::state::AppState;
use clax_http::viewer::SameOrigin;
use clax_rt::wall::Instant;
use clax_sample::cache::AnswerCache;
use clax_sample::flight::Done;
use clax_sample::flight::{self, Flight, Out};
use clax_sample::pricing;
use clax_sample::provider::SampleProvider;
use clax_sample::request::CachePolicy;
use clax_sample::request::{self, MAX_TOOL_RESULT_BYTES, SampleBody};
use clax_sample::{Deliver, ToolOutput};
use futures::{Stream, StreamExt};
use serde::Deserialize;
use serde_json::{Value, json};
use std::convert::Infallible;
use std::sync::Arc;

/// Body limit of the call route: five downsized images, base64, with room to spare.
pub const SAMPLE_BODY_LIMIT: usize = 48 * 1024 * 1024;

/// What a call does with its answer when it ends (`None`: it failed or was aborted).
type OnFinish = Box<dyn FnOnce(Option<&Done>) + Send>;

/// The daemon's local date, for the daily cap.
pub fn today() -> NaiveDate {
    chrono::Local::now().date_naive()
}

/// The daily spend's key: the local date as `YYYY-MM-DD`.
fn day() -> String {
    today().format("%Y-%m-%d").to_string()
}

/// Micro-USD as dollars, for JSON.
fn usd(micro: u64) -> f64 {
    micro as f64 / 1_000_000.0
}

/// The owner's grant and today's spend for `aid`, as the status and grant
/// routes report them.
async fn grant_json(s: &AppState, aid: &str) -> Result<Value, ApiError> {
    let id = parse_id(aid)?;
    let (granted_at, spent) = s
        .store_call(move |st| {
            let g = st.sample_grant(&id)?;
            Ok((g, st.sample_spent(&id, &day())?))
        })
        .await?;
    Ok(json!({
        "granted": granted_at.is_some(),
        "granted_at": granted_at,
        "spent_today_usd": usd(spent),
        "daily_cost_cap_usd": s.sample.settings.daily_cost_cap.map(usd),
    }))
}

fn rate_limited(message: impl Into<String>) -> ApiError {
    ApiError::new(StatusCode::TOO_MANY_REQUESTS, "rate_limited", message)
}

fn start_json(call_id: &str, cached: bool, calls_today: u32, cap: Option<u32>) -> Value {
    json!({"call_id": call_id, "cached": cached, "calls_today": calls_today, "daily_call_cap": cap})
}

/// `aid` canonical, once its declaration in force
/// ([`clax_store::Store::capabilities_in_force`]) has `sample`: 404 for an
/// unknown artifact, 403 `not_declared` when the current version does not
/// declare it, `not_approved` when it does but the declaration waits for
/// approval in Clax (a grant made before stays unused until then).
async fn declared(s: &AppState, aid: &str) -> Result<String, ApiError> {
    let id = parse_id(aid)?;
    let canonical = id.as_str().to_string();
    let (artifact, in_force) = s
        .store_call(move |st| {
            let Some(a) = st.get_artifact(&id)? else {
                return Ok(None);
            };
            Ok(Some((a, st.capabilities_in_force(&id)?)))
        })
        .await?
        .ok_or_else(ApiError::not_found)?;
    if artifact.capabilities.get("sample").is_none() {
        return Err(ApiError::forbidden(
            "not_declared",
            "this artifact does not declare sample",
        ));
    }
    if in_force.get("sample").is_none() {
        return Err(ApiError::forbidden(
            "not_approved",
            "sample waits for approval in Clax",
        ));
    }
    Ok(canonical)
}

/// The key of the owner's browser making a call (the owner's browsers are one
/// person, so they share one key; a browser not yet claimed for the owner is
/// its viewer cookie); 403 `forbidden` from no browser.
fn owner_browser(who: Identity) -> Result<String, ApiError> {
    if who.owner_browser() {
        return Ok("owner".to_string());
    }
    let hosted = who.hosted_viewer.map(|v| v.id);
    who.cookie.or(hosted).ok_or_else(|| {
        ApiError::forbidden(
            "forbidden",
            "sample() is spent from the owner's browser only",
        )
    })
}

/// The provider a call from the owner's browser goes to now: the
/// sampler's when it has one (the stub, the key in `[sample]
/// api_key_env`'s variable, a host app's slot), which comes first so a
/// `[sample]` set up before keeps its key and `base_url`. Else, on a daemon
/// that is not hosted whose sampler lacks only a key (`no_key`), the key
/// ClaxBot's next run for the owner would take ([`owner_bot_key`]), sent to
/// ClaxBot's base URL with `[sample]`'s models and limits. Read on every
/// call, so a key stored or removed in Settings counts at once. `None`:
/// sampling is off.
async fn provider_now(s: &AppState) -> Result<Option<Arc<dyn SampleProvider>>, ApiError> {
    if let Some(p) = s.sample.provider() {
        return Ok(Some(p.clone()));
    }
    let (sample, hosted, bot) = (s.sample.clone(), s.hosted.is_some(), s.bot.clone());
    s.store_call(move |st| provider_in(st, &sample, hosted, &bot))
        .await
}

/// [`provider_now`] in a store call: the same answer, on `st`, for a
/// daemon with `sample`'s sampler and `bot`, `hosted` or not.
///
/// # Errors
/// The store's.
fn provider_in(
    st: &clax_store::Store,
    sample: &clax_sample::Sampler,
    hosted: bool,
    bot: &clax_http::bot::Bot,
) -> clax_core::Result<Option<Arc<dyn SampleProvider>>> {
    if let Some(p) = sample.provider() {
        return Ok(Some(p.clone()));
    }
    if hosted || sample.reason() != Some(clax_sample::OffReason::NoKey) {
        return Ok(None);
    }
    Ok(owner_bot_key(st, bot)?.map(|(base_url, key)| {
        Arc::new(clax_sample::anthropic::AnthropicProvider::with_api_key(
            base_url, &key,
        )) as Arc<dyn SampleProvider>
    }))
}

/// Tells `s`'s store whether pages are served `sample` now, which ClaxBot
/// tells a run (`clax_bot::prompt::Here`): whether [`provider_now`] would
/// find a provider, so the owner's ClaxBot key counts as the route counts
/// it. Asked each time a run's prompt is made.
pub fn tell_store(s: &AppState) {
    let (sample, hosted, bot) = (s.sample.clone(), s.hosted.is_some(), s.bot.clone());
    let store = Arc::downgrade(&s.store);
    s.store.set_sample_served(move || {
        store
            .upgrade()
            .is_some_and(|st| matches!(provider_in(&st, &sample, hosted, &bot), Ok(Some(_))))
    });
}

/// ClaxBot's base URL and the key its next run for the owner would send
/// there ([`clax_bot::run::choose_key`]: the owner's own key stored in
/// Settings while in use, else the instance key from `[bot] api_key_env`'s
/// variable while the base URL is the owner's, else the stored instance
/// key); `None` without one, or when ClaxBot's model API is not Anthropic's
/// Messages API or its base URL is refused.
///
/// # Errors
/// The store's.
fn owner_bot_key(
    st: &clax_store::Store,
    bot: &clax_http::bot::Bot,
) -> clax_core::Result<Option<(String, clax_sample::messages::ApiKey)>> {
    let settings = clax_bot::RunSettings::from_store(st)?;
    if settings.api != clax_core::config::ModelApi::Anthropic
        || !st.base_url_policy().allows(&settings.base_url)
    {
        return Ok(None);
    }
    let owner = clax_store::roles::OWNER;
    let chosen = clax_bot::run::choose_key(st, &bot.keys(), owner, &settings.base_url)?;
    Ok(chosen.map(|(key, _, _)| (settings.base_url, key)))
}

/// `GET /api/artifacts/{aid}/sample`: whether this daemon can sample for the
/// caller, and the view's limits. Without the token: never available.
pub async fn status(
    State(s): State<AppState>,
    d: DeniedToGrants,
    Path(aid): Path<String>,
    _o: SameOrigin,
) -> Result<Json<Value>, ApiError> {
    let id = parse_id(&aid)?;
    let canonical = id.as_str().to_string();
    s.store_call(move |st| st.get_artifact(&id))
        .await?
        .ok_or_else(ApiError::not_found)?;
    if !d.holds_token() {
        return Ok(Json(
            json!({"available": false, "provider": null, "limits": request::limits_json(false), "calls_today": 0, "daily_call_cap": null}),
        ));
    }
    let provider = provider_now(&s).await?;
    let images = provider.as_ref().is_some_and(|p| p.supports_images());
    let grant = grant_json(&s, &canonical).await?;
    Ok(Json(json!({
        "available": provider.is_some(),
        "provider": provider.as_ref().map(|p| p.name()),
        "limits": request::limits_json(images),
        "calls_today": s.sample.counts.today(&canonical, today()),
        "daily_call_cap": s.sample.settings.daily_call_cap,
        "granted": grant["granted"],
        "spent_today_usd": grant["spent_today_usd"],
        "daily_cost_cap_usd": grant["daily_cost_cap_usd"],
    })))
}

/// The SSE response: `start`, then the flight's frames.
#[cfg_attr(target_arch = "wasm32", allow(unused_variables))]
pub(crate) fn stream_response(
    s: &AppState,
    start: Value,
    frames: impl Stream<Item = Out> + Send + 'static,
) -> Response {
    let first = futures::stream::once(async move {
        Ok::<_, Infallible>(SseEvent::default().event("start").data(start.to_string()))
    });
    let rest = frames.map(|o| {
        let (name, data) = o.sse();
        Ok::<_, Infallible>(SseEvent::default().event(name).data(data.to_string()))
    });
    let sse = Sse::new(first.chain(rest));
    // axum's keep-alive sleeps on tokio's timer; a Worker's sample stream
    // lasts one generation and sends none.
    #[cfg(not(target_arch = "wasm32"))]
    let sse = sse.keep_alive(
        KeepAlive::new()
            .interval(s.sse_keep_alive)
            .text("keep-alive"),
    );
    sse.into_response()
}

/// `POST /api/artifacts/{aid}/sample`.
pub async fn sample(
    State(s): State<AppState>,
    d: DeniedToGrants,
    Path(aid): Path<String>,
    _o: SameOrigin,
    _t: RequireToken,
    who: Identity,
    body: Result<Json<SampleBody>, JsonRejection>,
) -> Result<Response, ApiError> {
    // A page's sampling streams to the person's browser, never an agent.
    d.refuse_agents()?;
    // `Some` from here on: the per-viewer APIs below take the cookie as an option.
    let cookie = Some(owner_browser(who)?);
    let aid = declared(&s, &aid).await?;
    let Some(provider) = provider_now(&s).await? else {
        return Err(ApiError::forbidden(
            "sampling_disabled",
            "no sample provider is configured on this machine",
        ));
    };
    let Json(body) = body.map_err(|e| ApiError::bad_request("invalid_request", e.body_text()))?;
    let id = parse_id(&aid)?;
    let (granted, spent) = s
        .store_call(move |st| {
            Ok((
                st.sample_grant(&id)?.is_some(),
                st.sample_spent(&id, &day())?,
            ))
        })
        .await?;
    if !granted {
        return Err(ApiError::forbidden(
            "not_granted",
            "the owner has not allowed this app to use Claude",
        ));
    }
    let prepared = request::prepare(body, &s.sample.settings, provider.supports_images())?;
    let cap = s.sample.settings.daily_call_cap;
    let key = AnswerCache::key(&aid, cookie.as_deref(), &prepared.input_key);
    if let CachePolicy::Window { gc, refresh: false } = prepared.cache {
        if let Some(done) = s.sample.cache.get(&key, gc, Instant::now()) {
            let start = start_json(
                &clax_core::new_ulid(),
                true,
                s.sample.counts.today(&aid, today()),
                cap,
            );
            return Ok(stream_response(
                &s,
                start,
                futures::stream::iter([Out::Done(done)]),
            ));
        }
        if let Some(f) = s.sample.cache.flight(&key) {
            let start = start_json(
                &clax_core::new_ulid(),
                true,
                s.sample.counts.today(&aid, today()),
                cap,
            );
            return Ok(stream_response(&s, start, f.reader()));
        }
    }
    let permit = s
        .sample
        .queues
        .enter(cookie.as_deref().unwrap_or("anonymous"))
        .await
        .ok_or_else(|| {
            rate_limited("too many calls from this viewer at once; try again when one has finished")
        })?;
    if let Some(c) = s.sample.settings.daily_cost_cap
        && spent >= c
    {
        return Err(rate_limited(format!(
            "this app reached its daily cost cap of ${:.2}; it resets tomorrow",
            usd(c)
        )));
    }
    let calls_today =
        s.sample.counts.try_take(&aid, today(), cap).map_err(|n| {
            rate_limited(format!("this artifact reached its daily cap of {n} calls"))
        })?;
    let call_id = clax_core::new_ulid();
    let f = Flight::new();
    s.sample.open_call(&call_id, cookie);
    let on_finish: OnFinish = match prepared.cache {
        CachePolicy::Window { gc, .. } => {
            s.sample.cache.begin(key.clone(), f.clone());
            let (sampler, flight) = (s.sample.clone(), f.clone());
            Box::new(move |done: Option<&Done>| {
                if let Some(d) = done {
                    sampler
                        .cache
                        .put(key.clone(), d.clone(), gc, Instant::now());
                }
                sampler.cache.end(&key, &flight);
            })
        }
        CachePolicy::Off => Box::new(|_: Option<&Done>| {}),
    };
    let on_usage = {
        let (st, aid) = (s.clone(), aid.clone());
        move |model: &str, usage| {
            let micro = pricing::cost_micro_usd(model, usage);
            let (st, aid) = (st.clone(), aid.clone());
            Box::pin(async move {
                if micro == 0 {
                    return;
                }
                let Ok(id) = parse_id(&aid) else { return };
                if let Err(e) = st
                    .store_call(move |db| db.add_sample_spend(&id, &day(), micro))
                    .await
                {
                    tracing::warn!(artifact = %aid, error = ?e, "sample spend not recorded");
                }
            }) as futures::future::BoxFuture<'static, ()>
        }
    };
    let (sampler, id, flight) = (s.sample.clone(), call_id.clone(), f.clone());
    let task = clax_rt::spawn(async move {
        let _running = permit;
        flight::drive(sampler, provider, id, prepared, flight, on_usage, on_finish).await;
    });
    f.set_abort(task.abort_handle());
    Ok(stream_response(
        &s,
        start_json(&call_id, false, calls_today, cap),
        f.reader(),
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolResultBody {
    id: String,
    content: String,
    #[serde(default)]
    is_error: bool,
}

/// `POST /api/artifacts/{aid}/sample/{call}/tool_result`: a page tool's answer.
pub async fn tool_result(
    State(s): State<AppState>,
    _d: DeniedToGrants,
    Path((aid, call)): Path<(String, String)>,
    _o: SameOrigin,
    _t: RequireToken,
    who: Identity,
    body: Result<Json<ToolResultBody>, JsonRejection>,
) -> Result<StatusCode, ApiError> {
    let cookie = Some(owner_browser(who)?);
    parse_id(&aid)?;
    let Json(b) = body.map_err(|e| ApiError::bad_request("invalid_request", e.body_text()))?;
    if b.content.len() > MAX_TOOL_RESULT_BYTES {
        return Err(ApiError::bad_request(
            "invalid_request",
            format!("a tool result is at most {MAX_TOOL_RESULT_BYTES} bytes"),
        ));
    }
    match s.sample.deliver(
        &call,
        cookie.as_deref(),
        &b.id,
        ToolOutput {
            content: b.content,
            is_error: b.is_error,
        },
    ) {
        Ok(()) => Ok(StatusCode::NO_CONTENT),
        Err(Deliver::NotFound) => Err(ApiError::not_found()),
        Err(Deliver::Forbidden) => Err(ApiError::forbidden(
            "forbidden",
            "this call belongs to another viewer",
        )),
    }
}

/// `GET /api/sample` (token): whether this daemon samples now
/// ([`provider_now`]), and why not. Names the key variable, never its
/// value. `clax doctor` reads it.
pub async fn daemon(
    State(s): State<AppState>,
    _d: DeniedToGrants,
    _t: RequireToken,
) -> Result<Json<Value>, ApiError> {
    use clax_sample::OffReason;
    let provider = provider_now(&s).await?;
    let (reason, detail) = match s.sample.reason() {
        _ if provider.is_some() => (None, None),
        None => (None, None),
        Some(OffReason::NoKey) => (Some("no_key"), None),
        Some(OffReason::BadConfig(m)) => (Some("bad_config"), Some(m)),
        Some(OffReason::Disabled) => (Some("disabled"), None),
    };
    Ok(Json(json!({
        "available": provider.is_some(),
        "provider": provider.as_ref().map(|p| p.name()),
        "reason": reason,
        "detail": detail,
        "key_env": s.sample.key_env(),
        "daily_call_cap": s.sample.settings.daily_call_cap,
    })))
}

/// `PUT /api/sample/key` (token): sets the key a host app's daemon samples
/// with (`{"key": "<key>"}`), or clears it (`{"key": null}`), in memory
/// only; 204. 404 `not_found` when the sampler takes its key from the
/// environment (it has no [`clax_sample::KeySlot`]); 400 `bad_request` for
/// any other body. The key is never logged or echoed: a refused body is
/// answered with a fixed message, never the parser's (which quotes it).
pub async fn put_key(
    State(s): State<AppState>,
    _d: DeniedToGrants,
    _t: RequireToken,
    body: axum::body::Bytes,
) -> Result<StatusCode, ApiError> {
    let Some(slot) = s.sample.key_slot() else {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "not_found",
            "this daemon takes its key from its environment",
        ));
    };
    let bad = || ApiError::bad_request("bad_request", r#"the body is {"key": <string or null>}"#);
    let key = match serde_json::from_slice::<Value>(&body).map_err(|_| bad())? {
        Value::Object(mut o) if o.len() == 1 => match o.remove("key") {
            Some(Value::String(k)) => Some(k),
            Some(Value::Null) => None,
            _ => return Err(bad()),
        },
        _ => return Err(bad()),
    };
    slot.set(key);
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /api/artifacts/{aid}/sample-grant` (token): the owner's grant to the
/// app and today's spend: `{granted, granted_at, spent_today_usd,
/// daily_cost_cap_usd}`. 404 for an unknown artifact.
pub async fn grant_status(
    State(s): State<AppState>,
    _d: clax_http::agent::DeniedToGrants,
    _t: RequireToken,
    Path(aid): Path<String>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(grant_json(&s, &aid).await?))
}

/// `PUT /api/artifacts/{aid}/sample-grant` (token): lets the app call
/// `sample()` until the grant is revoked; answers as [`grant_status`]. The
/// artifact must declare `sample` (403 `not_declared`) and its declaration
/// be approved (403 `not_approved`).
pub async fn grant(
    State(s): State<AppState>,
    _d: clax_http::agent::DeniedToGrants,
    _t: RequireToken,
    audit: AuditCtx,
    Path(aid): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let canonical = declared(&s, &aid).await?;
    let id = parse_id(&canonical)?;
    s.store_call(move |st| st.grant_sample(&audit, &id)).await?;
    Ok(Json(grant_json(&s, &canonical).await?))
}

/// `DELETE /api/artifacts/{aid}/sample-grant` (token): revokes the owner's
/// grant: `{revoked}` (`false` when there was none). The day's spend stays.
pub async fn revoke(
    State(s): State<AppState>,
    _d: clax_http::agent::DeniedToGrants,
    _t: RequireToken,
    audit: AuditCtx,
    Path(aid): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let id = parse_id(&aid)?;
    let revoked = s
        .store_call(move |st| st.revoke_sample(&audit, &id))
        .await?;
    Ok(Json(json!({"revoked": revoked})))
}
