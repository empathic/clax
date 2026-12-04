//! ClaxBot for the person (spec
//! `docs/superpowers/specs/2026-10-21-claxbot-design.md` §6.4, §7, §10):
//! their own ClaxBot state, key and usage, and runs.
//!
//! - `GET /api/me/bot` → the caller's state ([`me_view`]); `PUT
//!   /api/me/bot {use_own}`, `PUT /api/me/bot/key {key}` and `DELETE
//!   /api/me/bot/key` change their own key and answer the same. A key is
//!   write-only: no answer carries it.
//! - `GET /api/me/flags` → `{flags: {claxbot, claxbot_unenforced}}`:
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
use clax_core::config::ModelTier;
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

/// The model a new run on `tier` takes under the instance settings
/// `settings`: `models.<tier>` ([`clax_bot::RunSettings::model`]).
///
/// # Errors
/// 400 `invalid_settings` for a tier that names no model, never another
/// tier's in its place. No input reaches it today (no stored or
/// configured model is empty); it holds the invariant.
pub fn model_for(settings: &clax_bot::RunSettings, tier: ModelTier) -> clax_core::Result<String> {
    settings
        .model(tier)
        .map(str::to_string)
        .map_err(|m| CoreError::invalid(clax_surface::wire::CODE_INVALID_SETTINGS, m))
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
    });
    if let Some(code) = refused {
        v["unavailable_reason"] = json!(unavailable(code));
    }
    Ok(v)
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

/// The label and unit of usage line `line` by `labels` (from
/// [`line_labels`]): its cost line's; for a pack's library compute line
/// without one, `Library compute (<pack>)`, and for its tests line `Tests
/// compute (<pack>)`, in the unit of the line it is priced as
/// ([`clax_store::credits::fallback_line`]); else the line's ID and no
/// unit.
fn line_label(labels: &BTreeMap<String, (String, Unit)>, line: &str) -> (String, Option<Unit>) {
    use clax_store::credits::{fallback_line, library_pack, tests_pack};
    if let Some((l, u)) = labels.get(line) {
        return (l.clone(), Some(*u));
    }
    let label = match (library_pack(line), tests_pack(line)) {
        (Some(pack), _) => format!("Library compute ({pack})"),
        (None, Some(pack)) => format!("Tests compute ({pack})"),
        (None, None) => return (line.to_string(), None),
    };
    let mut at = line;
    let unit = loop {
        match fallback_line(at) {
            Some(next) => match labels.get(next) {
                Some((_, u)) => break Some(*u),
                None => at = next,
            },
            None => break None,
        }
    };
    (label, unit)
}

/// A line total `{line, label, unit, qty, credits_milli}` (with `extra`'s
/// fields).
pub fn line_total(
    labels: &BTreeMap<String, (String, Unit)>,
    line: &str,
    t: &clax_store::credits::Totals,
) -> Value {
    let (label, unit) = line_label(labels, line);
    let unit = unit.map(Unit::as_str);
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
/// A run of one of a clax's own agents (`super::agent_runs`) has no
/// readers: it is its person's and an admin's alone, as its contract
/// says, since its request and result were made under its person's db
/// rules. Where a thread run's access would be [`RunAccess::Reader`] it
/// is 404; where [`RunAccess::AdminReader`], [`RunAccess::Overseer`]
/// (its artifact, steps, events and result hidden).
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
    let access = thread_run_access(st, s_hosted, live, caller, run)?;
    if !matches!(access, RunAccess::Reader | RunAccess::AdminReader) || !is_agent_run(st, run)? {
        return Ok(access);
    }
    match access {
        RunAccess::AdminReader => Ok(RunAccess::Overseer),
        _ => Err(CoreError::NotFound),
    }
}

/// Whether `run` is a run of one of a clax's own agents: started by
/// `agent:<artifact ID>` (`clax_store::bot_runs::agent_started_by`).
///
/// # Errors
/// The store's.
pub fn is_agent_run(st: &Store, run: &Run) -> clax_core::Result<bool> {
    Ok(st
        .run_origin(&run.id)?
        .and_then(|(started_by, _)| started_by)
        .is_some_and(|s| s == clax_store::bot_runs::agent_started_by(&run.artifact_id)))
}

/// [`run_access`] as a thread run is read: before a clax's own agents'
/// rule.
fn thread_run_access(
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
/// ([`super::bot_joins::run_for_reader_of_hosts`]). A run stopped
/// `run_cap`, and no other, has `limit`: the cap it reached, with its
/// value (`6 steps`, `50 credits`, `30 minutes`), when its stopped step
/// keeps it. `artifact_id` is the run's artifact, and `null` for a run
/// that has none (one of a host's kind, whose `request` is `other`).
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
    // The cap a run stopped at (`run_cap`) reached, as its stopped step
    // keeps it (`6 steps`): a member no other run has.
    if run.status == RunStatus::Stopped
        && run.reason.as_deref() == Some("run_cap")
        && let Some(limit) = stopped_at_limit(st, &run.id)?
    {
        v["limit"] = json!(limit);
    }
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

/// The cap run `id`'s stopped step says the run reached (`limit`), when
/// it keeps one: a step committed before stops kept it has none.
fn stopped_at_limit(st: &Store, id: &str) -> clax_core::Result<Option<String>> {
    let Some((_, steps)) = st.run_with_steps(id)? else {
        return Ok(None);
    };
    Ok(steps
        .iter()
        .rev()
        .find(|s| s.kind == clax_store::bot_runs::StepKind::Stopped)
        .and_then(|s| s.payload.as_ref())
        .and_then(|p| p["limit"].as_str())
        .map(str::to_string))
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
/// reason, draft and event position are `null`, and it has no
/// `waiting_on` or `limit`.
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
        members.remove("limit");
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
                // A run of the clax's own agents is listed only to whoever
                // may see it ([`run_access`]), and to an overseer as one.
                .filter_map(|r| match is_agent_run(st, r) {
                    Ok(false) => Some(Ok((r, None))),
                    Ok(true) => match run_access(st, hosted, live, &caller, r) {
                        Ok(a) => Some(Ok((r, Some(a)))),
                        Err(CoreError::NotFound) => None,
                        Err(e) => Some(Err(e)),
                    },
                    Err(e) => Some(Err(e)),
                })
                .map(|found| {
                    let (r, agent_access) = found?;
                    let mut v = run_view(st, r)?;
                    if agent_access == Some(RunAccess::Overseer) {
                        for_overseer(&mut v);
                    }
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
    /// The artifact's long-lived state to start the run on, by name
    /// ([`start_run`]); none when left out.
    #[serde(default)]
    kept: Option<String>,
}

/// The long-lived state a run is started on ([`start_run`]): its name,
/// and whether the daemon is hosted, where its start is held to the
/// artifact's share as its host's later checks are.
#[derive(Clone, Copy, Debug)]
pub struct KeptStart<'a> {
    pub name: &'a str,
    pub hosted: bool,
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
/// `tier` names a model ([`model_for`], an invariant no input breaks
/// today), then that ClaxBot may start a run for `person` on it
/// now ([`Bot::refusal_on`], the model's price included); else the
/// refusal's error (403 class), recorded as `bot.refused {person, reason,
/// artifact}` under `ctx`, with `artifact` for a run on one (and recorded
/// nowhere with no `ctx`: a question, which starts nothing). Answers the
/// key the run will run on and the model it takes.
///
/// # Errors
/// As above; the store's.
pub fn admit_run(
    st: &Store,
    bot: &Bot,
    ctx: Option<&AuditCtx>,
    person: &str,
    artifact: Option<&str>,
    tier: ModelTier,
) -> clax_core::Result<(KeySource, String)> {
    let settings = clax_bot::RunSettings::from_store(st)?;
    let model = model_for(&settings, tier)?;
    if let Some(code) = bot.refusal_on(st, person, settings, &model)? {
        if let Some(ctx) = ctx {
            st.record_refused(ctx, person, code, artifact)?;
        }
        return Err(refused_error(st, person, code)?);
    }
    let key_source = key_source(st, bot, person)?.unwrap_or(KeySource::Instance);
    Ok((key_source, model))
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
/// With `kept`, the run is started on the artifact's long-lived state of
/// that name, which it records in its bindings
/// ([`clax_bot::kept::bindings`]): refused `invalid_name` for a name that
/// is not a state's (one or more path segments of the store's grammar),
/// and `forbidden` unless the sender may be on it
/// ([`crate::bot::kept_allowed`], the check the run's host makes at each
/// read and commit, asked of the sender's person and grant, which a run
/// made for them, and any child of it, acts under).
///
/// # Errors
/// As above; `NotFound` for no such artifact; the store's.
#[allow(clippy::too_many_arguments)]
pub fn start_run(
    st: &Store,
    bot: &Bot,
    ctx: &AuditCtx,
    sender: &Sender,
    aid: &ArtifactId,
    request: RequestKind,
    thread_ids: Vec<String>,
    kept: Option<KeptStart<'_>>,
) -> clax_core::Result<Run> {
    let hosted = kept.is_some_and(|k| k.hosted);
    let kept = kept.map(|k| k.name);
    let person = sender.person.as_str();
    let art = st.get_artifact(aid)?.ok_or(CoreError::NotFound)?;
    if let Some(active) = st.active_run_on(&thread_ids)? {
        return Err(run_active(&active.id));
    }
    if let Some(name) = kept {
        clax_store::app_data::kept::check_state_name(name).map_err(|e| match e {
            CoreError::Invalid { message, .. } => CoreError::invalid("invalid_name", message),
            other => other,
        })?;
    }
    let (key_source, model) = admit_run(
        st,
        bot,
        Some(ctx),
        person,
        Some(aid.as_str()),
        ModelTier::Default,
    )?;
    if kept.is_some() {
        crate::bot::kept_allowed(
            st,
            hosted,
            person,
            sender.agent_grant.as_deref(),
            aid.as_str(),
        )?;
    }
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
    // The packs of the clax's current version bind too, by hash, into
    // every thread run on it (`clax_bot::library`); one whose tests have
    // not passed on this build is named among those left out.
    let joined = if bot.packs {
        let (packs, left_out, skills) = pack_bindings(st, aid)?;
        if packs.is_empty() && left_out.is_empty() {
            joined
        } else {
            let hosts: Vec<clax_store::bot_runs::StoredBinding> = joined
                .as_ref()
                .map(|b| {
                    b.all()
                        .iter()
                        .filter(|b| b.surface() != clax_store::bot_runs::CLAX_SURFACE)
                        .cloned()
                        .collect()
                })
                .unwrap_or_default();
            clax_bot::joins::bindings_of(aid.as_str(), &new.web, hosts, packs, &left_out, skills)
        }
    } else {
        joined
    };
    let bindings = match (joined, kept) {
        (joined, None) => joined,
        // The joins' and the packs' bindings, `clax`'s first (with the
        // packs left out), then the state's.
        (Some(joined), Some(name)) => {
            let mut all = joined.all().to_vec();
            all.push(clax_store::bot_runs::StoredBinding::kept(
                aid.as_str(),
                name,
            ));
            Some(clax_store::bot_runs::Bindings::bound(all).map_err(CoreError::from)?)
        }
        (None, Some(name)) => Some(
            clax_bot::kept::bindings(aid.as_str(), &new.web, name, Vec::new())
                .map_err(CoreError::from)?,
        ),
    };
    match bindings {
        None => st.create_run_exclusive(ctx, new)?,
        Some(bindings) => st.create_run_exclusive_bound(ctx, new, &bindings)?,
    }
    .map_err(|active| run_active(&active.id))
}

/// Whether `p`, a pack of `aid`'s current version, binds into a new run
/// on this build, of whatever kind: only when its tests passed here;
/// decided failed, kept inconclusive, or with no result here (then its
/// tests are started in the background, once), it does not
/// (`clax_store::Store::pack_bindable`, the installed check's answer). The
/// one place a new run asks it.
///
/// # Errors
/// The store's; the check's.
pub fn pack_binds(
    st: &Store,
    aid: &ArtifactId,
    p: &clax_store::pack_runs::RunPack,
) -> clax_core::Result<clax_core::packs::Bindable> {
    let pack = st
        .version_packs(aid, p.version)?
        .into_iter()
        .find(|v| v.name == p.name && v.hash == p.hash);
    match &pack {
        Some(pack) => st.pack_bindable(aid, p.version, pack),
        None => Ok(clax_core::packs::Bindable::Binds),
    }
}

/// The bindings of the packs of `aid`'s current version, each pinned to
/// its hash with every operation its library defines, in name order; and
/// the packs left out of the run because their tests have not passed on
/// this build, with why. A pack whose library defines no operation binds
/// nothing and is not left out. Last, the skills of the packs bound that a
/// run holding their operations is told of
/// (`clax_bot::skills::skills_told`), read from the texts of each hash.
///
/// # Errors
/// The store's.
fn pack_bindings(
    st: &Store,
    aid: &ArtifactId,
) -> clax_core::Result<(
    Vec<clax_store::bot_runs::StoredBinding>,
    Vec<clax_bot::joins::PackLeftOut>,
    Vec<clax_bot::skills::Listed>,
)> {
    let current = st.current_packs(aid)?;
    if current.is_empty() {
        return Ok((Vec::new(), Vec::new(), Vec::new()));
    }
    // A pack whose tests have not passed on this build is left out of new
    // runs (`clax_server::pack_tests::Tests::bindable`): `tests_failed`
    // when they failed here, `tests_inconclusive` while they are not yet
    // decided passed (with no result here, decided once in the background
    // meanwhile).
    let mut left_out = Vec::new();
    // A pack that calls another pack's library (reference 8.10) is bound
    // as any other: its provider runs its dependencies at the hashes the
    // version records.
    let mut bound = Vec::new();
    for p in current {
        match pack_binds(st, aid, &p)?.code() {
            None => bound.push(p),
            Some(why) => left_out.push(clax_bot::joins::PackLeftOut {
                name: p.name.clone(),
                why: why.into(),
            }),
        }
    }
    let mut skills = Vec::new();
    let pins = bound
        .iter()
        .filter(|p| !p.operations.is_empty())
        .map(|p| {
            let pin = clax_bot::library::PackPin {
                artifact: aid.as_str().to_string(),
                name: p.name.clone(),
                hash: p.hash.clone(),
                version: p.version,
                data: p.data,
            };
            (pin, p)
        })
        .collect::<Vec<_>>();
    let packs = pins
        .iter()
        .map(|(pin, p)| clax_bot::library::pack_binding(pin, p.operations.clone()))
        .collect::<Vec<_>>();
    for (pin, p) in &pins {
        let Some(texts) = st.pack_text(&p.hash)? else {
            continue;
        };
        // A pack with no skill file is read no further.
        if !texts.files.keys().any(|path| path.starts_with("skills/")) {
            continue;
        }
        // Read with the packs it depends on, as its run's provider reads it.
        match clax_bot::library::read_pack(st, pin) {
            Ok(pack) => skills.extend(clax_bot::skills::skills_told(&pack, &p.hash, &p.operations)),
            Err(why) => tracing::warn!(
                "a run on {aid} is told of no skill of the pack {} at {}: {why}",
                p.name,
                p.hash
            ),
        }
    }
    Ok((packs, left_out, skills))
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
            None,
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
            None,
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
                b.kept.as_deref().map(|name| KeptStart { name, hosted }),
            )?;
            run_view(st, &run)
        })
        .await?;
    if let Some(rid) = run["id"].as_str() {
        s.bot.runs.started(rid);
    }
    Ok((StatusCode::CREATED, Json(json!({"run": run}))).into_response())
}

/// That `caller`, who asks on artifact `aid` (live or not), may see and
/// change its long-lived states: the artifact is there and they read it
/// (else `NotFound`), and they hold what starting a run on a state takes
/// ([`crate::bot::kept_allowed`], asked of them as a send's sender).
fn may_keep(
    st: &Store,
    hosted: bool,
    caller: &Caller,
    person: &str,
    aid: &ArtifactId,
    live: bool,
) -> clax_core::Result<()> {
    st.get_artifact(aid)?.ok_or(CoreError::NotFound)?;
    if !reads_artifact(st, hosted, caller, aid.as_str(), live)? {
        return Err(CoreError::NotFound);
    }
    crate::bot::kept_allowed(st, hosted, person, None, aid.as_str())
}

/// `GET /api/artifacts/<id>/kept`: the artifact's long-lived states, each
/// `{name, parts, bytes, updated_at}` with its `parts`, each `{part,
/// version, bytes, updated_at}`, in name order; never a part's value.
/// Only to whoever may start a run on them ([`may_keep`]); a state with
/// no part is not listed.
pub async fn kept_list(
    State(s): State<AppState>,
    d: DeniedToGrants,
    p: Result<Path<String>, PathRejection>,
) -> Result<Json<Value>, ApiError> {
    d.refuse_agents()?;
    let caller = d.caller(&s).await?;
    let person = may_use(&caller)?;
    let id = ArtifactId::parse(&path(p)?).map_err(|_| ApiError::not_found())?;
    let (hosted, live) = (s.hosted.is_some(), s.live_ids.contains(id.as_str()));
    let i = id.clone();
    s.store_call(move |st| may_keep(st, hosted, &caller, &person, &i, live))
        .await?;
    let parts = s
        .app_data_call(&id, clax_store::app_data::AppDataOp::KeptIndex, |r| {
            r?.into_kept_index()
        })
        .await?;
    let mut states: Vec<Value> = Vec::new();
    for p in parts {
        let part = json!({"part": p.part, "version": p.version, "bytes": p.bytes,
                          "updated_at": p.updated_at});
        match states.last_mut().filter(|s| s["name"] == p.name.as_str()) {
            Some(state) => {
                if let Some(a) = state["parts"].as_array_mut() {
                    a.push(part);
                }
                state["bytes"] = json!(state["bytes"].as_u64().unwrap_or(0) + p.bytes);
                if state["updated_at"].as_str() < Some(p.updated_at.as_str()) {
                    state["updated_at"] = json!(p.updated_at);
                }
            }
            None => states.push(json!({"name": p.name, "bytes": p.bytes,
                                       "updated_at": p.updated_at, "parts": [part]})),
        }
    }
    Ok(Json(json!({"states": states})))
}

/// `DELETE /api/artifacts/<id>/kept/<name>`: removes every part of the
/// state `name` (`invalid_name` for a name that is not a state's), and
/// answers `{name, parts}`, how many there were. Only to whoever may start
/// a run on it ([`may_keep`]). Runs on it are not refused or stopped: the
/// parts go in one transaction of the artifact's store, a run's next
/// `kept.read` finds them absent, and a commit pinned to a version it read
/// meets `conflict`. That transaction records `kept.delete` `{name,
/// parts}` under the caller's audit context, when there were parts.
pub async fn kept_delete(
    State(s): State<AppState>,
    d: DeniedToGrants,
    _o: SameOrigin,
    audit: AuditCtx,
    p: Result<Path<(String, String)>, PathRejection>,
) -> Result<Json<Value>, ApiError> {
    d.refuse_agents()?;
    let caller = d.caller(&s).await?;
    let person = may_use(&caller)?;
    let (aid, name) = path(p)?;
    let id = ArtifactId::parse(&aid).map_err(|_| ApiError::not_found())?;
    clax_store::app_data::kept::check_state_name(&name)
        .map_err(|e| ApiError::bad_request("invalid_name", e.to_string()))?;
    let (hosted, live) = (s.hosted.is_some(), s.live_ids.contains(id.as_str()));
    let i = id.clone();
    s.store_call(move |st| may_keep(st, hosted, &caller, &person, &i, live))
        .await?;
    let op = clax_store::app_data::AppDataOp::KeptDelete {
        name: name.clone(),
        audit: clax_store::app_data::AuditEnv::of(&audit),
    };
    let parts = s.app_data_call(&id, op, |r| r?.into_kept_deleted()).await?;
    Ok(Json(json!({"name": name, "parts": parts})))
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
/// What a script step of a run started on a long-lived state did with it,
/// from the step's payload (`clax_bot::kept`): the state's name and the
/// parts the step began with, read and committed, each `{part, version}`,
/// never a value. `None` for a step that touched no state.
fn kept_record(k: &Value) -> Option<Value> {
    let name = k.get("name")?.as_str()?;
    let refs = |key: &str| -> Vec<Value> {
        k.get(key)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|r| {
                Some(json!({"part": r.get("part")?.as_str()?, "version": r.get("version")?.as_u64()?}))
            })
            .collect()
    };
    Some(json!({
        "name": name,
        "began": refs("began"),
        "read": refs("read"),
        "committed": refs("committed"),
    }))
}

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
            if let Some(kept) = kept_record(&p["kept"]) {
                set("kept", kept);
            }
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
            set("limit", p["limit"].clone());
            set("error_detail", p["error_detail"].clone());
        }
    }
    v
}

/// A run's steps as `GET /api/bot/runs/<id>` shows them ([`step_view`],
/// each call a pack's library answered with what the library did,
/// [`with_library`]).
///
/// # Errors
/// The store's.
pub fn steps_view(
    st: &Store,
    run: &str,
    steps: &[clax_store::bot_runs::Step],
) -> clax_core::Result<Vec<Value>> {
    let credits = credits_by_step(st, run)?;
    steps
        .iter()
        .map(|s| {
            let mut v = step_view(s, credits.get(&s.n).copied().unwrap_or(0));
            with_library(st, run, s, &mut v)?;
            Ok(v)
        })
        .collect()
}

/// Adds to each call of script step view `v` ([`step_view`]) of step `s`
/// of run `run` that a pack's library answered what the library did:
/// `library: {calls, logs?, compute?}`, read from the step's journal (the
/// inner calls' rows and the call's trace, `clax_pack_run::trace_seq`), so
/// a step executed again shows what its first execution journaled.
///
/// - `calls`: the library's inner calls in the order it made them, each
///   `{op, ok, error?, target?, writes?, calls?}`: its operation (`db.get`,
///   `db.batch`, `<pack>.<op>` for a dependency's), whether it succeeded,
///   a failure's code, what it named as a script's own `db.*` call shows
///   it (`target`, `collection/id` or `collection`), for a `db.batch` how
///   many writes of each kind (`writes`, `{set?, update?, delete?,
///   other?}`), and for a dependency call the inner calls its library made
///   (`calls`). Never an argument's or a result's content.
/// - `logs`: the library's console lines for the call, its dependencies'
///   after its own, within the call's log limit.
/// - `compute`: what the call was charged on its pack's line, `{line,
///   mib_ms, cpu_ms}`; absent for a call that ran nothing.
///
/// A step committed before calls kept their places, and a call no library
/// answered, get none. Readers see less ([`for_reader`]).
///
/// # Errors
/// The store's.
pub fn with_library(
    st: &Store,
    run: &str,
    s: &clax_store::bot_runs::Step,
    v: &mut Value,
) -> clax_core::Result<()> {
    let Some(stored) = s.payload.as_ref().and_then(|p| p["calls"].as_array()) else {
        return Ok(());
    };
    if s.kind != clax_store::bot_runs::StepKind::Script || !stored.iter().any(|c| c["seq"].is_i64())
    {
        return Ok(());
    }
    let rows = st.bot_inner_rows(run, s.n)?;
    if rows.is_empty() {
        return Ok(());
    }
    if let Some(Value::Array(calls)) = v.get_mut("calls") {
        for (c, kept) in calls.iter_mut().zip(stored) {
            if let Some(library) = kept["seq"]
                .as_i64()
                .and_then(|seq| library_view(&rows, seq))
            {
                c["library"] = library;
            }
        }
    }
    Ok(())
}

/// What [`with_library`] shows of the library call the script made at
/// place `outer`, from its step's inner rows `rows`; `None` when the
/// journal holds nothing of it.
fn library_view(rows: &[clax_store::bot_runs::InnerCallRow], outer: i64) -> Option<Value> {
    /// An inner call and those made below it, by its index at its level.
    struct Node {
        i: u8,
        call: Value,
        calls: Vec<Node>,
    }
    fn place(nodes: &mut Vec<Node>, path: &[u8], call: Value) {
        if let [first, rest @ ..] = path {
            match nodes.iter_mut().rfind(|n| n.i == *first) {
                Some(n) if !rest.is_empty() => place(&mut n.calls, rest, call),
                // A call whose caller's row is missing is shown at the
                // caller's level.
                _ => nodes.push(Node {
                    i: path[path.len() - 1],
                    call,
                    calls: Vec::new(),
                }),
            }
        }
    }
    fn json_of(nodes: Vec<Node>) -> Value {
        Value::Array(
            nodes
                .into_iter()
                .map(|n| {
                    let mut call = n.call;
                    if !n.calls.is_empty() {
                        call["calls"] = json_of(n.calls);
                    }
                    call
                })
                .collect(),
        )
    }
    let base = clax_pack_run::trace_seq(outer)?;
    let mut trace: Option<Value> = None;
    let mut nodes = Vec::new();
    for r in rows
        .iter()
        .filter(|r| r.seq >= base && r.seq - base < 1 << 32)
    {
        let low = r.seq - base;
        if low == 0 {
            trace = r.trace.clone();
            continue;
        }
        let mut path: Vec<u8> = (0..4)
            .map(|d| u8::try_from((low >> (8 * (3 - d))) & 0xff).unwrap_or(0))
            .collect();
        while path.last() == Some(&0) {
            path.pop();
        }
        let key: Vec<String> = path.iter().map(u8::to_string).collect();
        let mut call = json!({"op": r.op, "ok": r.ok});
        if !r.ok {
            call["error"] = json!(r.code);
        }
        let shown = trace.as_ref().and_then(|t| t["args"].get(key.join(".")));
        for k in ["target", "writes"] {
            if let Some(x) = shown.and_then(|s| s.get(k)).filter(|x| !x.is_null()) {
                call[k] = x.clone();
            }
        }
        place(&mut nodes, &path, call);
    }
    if nodes.is_empty() && trace.is_none() {
        return None;
    }
    let mut library = json!({"calls": json_of(nodes)});
    if let Some(t) = &trace {
        if t["logs"].as_array().is_some_and(|l| !l.is_empty()) {
            library["logs"] = t["logs"].clone();
        }
        if t["compute"].is_object() {
            library["compute"] = t["compute"].clone();
        }
    }
    Some(library)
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
/// credits, a script's title and its calls' ops and outcomes (a pack
/// call's `library` its inner calls' ops and outcomes alone), a finish's
/// summary or an end's reason; never what was read with the acting
/// person's rights: narration, code, values, logs, errors, what a provider
/// answered a failed model call (`error_detail`), a call's target or its
/// web query or URL (`web`), nor a library's logs, compute or what its
/// inner calls named (`target`, `writes`) or failed with (`error`). A finish's `sources` stay: they are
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
                    if let Some(lib) = c.get_mut("library").and_then(Value::as_object_mut) {
                        lib.remove("logs");
                        lib.remove("compute");
                        if let Some(inner) = lib.get_mut("calls") {
                            inner_for_reader(inner);
                        }
                    }
                }
            }
        }
    }
}

/// A library's inner calls (`library.calls`, [`with_library`]) as a reader
/// sees them ([`for_reader`]): each one's op, outcome and the calls below
/// it, never what it named or the code it failed with.
fn inner_for_reader(calls: &mut Value) {
    for c in calls.as_array_mut().into_iter().flatten() {
        if let Some(c) = c.as_object_mut() {
            c.remove("target");
            c.remove("writes");
            c.remove("error");
            if let Some(below) = c.get_mut("calls") {
                inner_for_reader(below);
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
            let step = match steps.iter().find(|s| s.n == n) {
                Some(s) => {
                    let mut v = step_view(s, credits.get(&s.n).copied().unwrap_or(0));
                    with_library(st, run_id, s, &mut v)?;
                    v
                }
                None => json!({"n": n, "kind": d["kind"], "status": "done",
                               "credits_milli": d["credits_milli"]}),
            };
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

    #[test]
    fn a_new_runs_model_is_the_one_its_tier_names() {
        use clax_core::config::ModelTier;
        use clax_store::bot_settings::Setting;
        let dir = tempfile::tempdir().unwrap();
        let st = clax_store::Store::open(&clax_core::Home::at(dir.path().join("c"))).unwrap();
        st.set_bot_settings(
            &clax_core::audit::AuditCtx::DAEMON,
            &[(Setting::ModelComplex, Some(json!("acme-complex-1")))],
        )
        .unwrap();
        let settings = clax_bot::RunSettings::from_store(&st).unwrap();
        let models: Vec<String> = ModelTier::ALL
            .into_iter()
            .map(|t| super::model_for(&settings, t).unwrap())
            .collect();
        assert_eq!(
            models,
            ["claude-haiku-5-5", "claude-sonnet-5-5", "acme-complex-1"]
        );
    }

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
