//! Sign-in through a connection on a hosted daemon
//! ([`clax_http::connections`]): `GET /auth/{connection}[?next=<path>]`
//! ([`start`]), `POST /auth/{connection}` ([`start_by_form`]), for a
//! connection whose sign-in starts from a handle, and
//! `GET /auth/{connection}/callback` ([`callback`]),
//! dispatched through the daemon's registry
//! ([`clax_http::hosted::Hosted::connections`]); 404 for a connection it
//! does not offer. GitHub's are `/auth/github` and
//! `/auth/github/callback`, the OAuth App's registered callback URL.
//!
//! - The start keeps the flow in the connection's flow cookie
//!   ([`clax_http::connections::Flow`]: `HttpOnly`, `SameSite=Lax`, ten
//!   minutes, MACed with a key of the daemon token's): `next`, a path on
//!   the public origin ([`clax_http::site_access::safe_next`]: anything
//!   else is `/`, and so is a path that would start a sign-in,
//!   [`starts_sign_in`]) and the connection's own state; and redirects to the provider.
//! - A connection whose sign-in starts from a handle lets the caller name
//!   the account, and so its provider, which may approve at once with no
//!   one asked. The account is therefore named only by the sign-in page's
//!   own form: `POST /auth/{connection}` with the fields `hint` (trimmed
//!   and lowercased; a DID is kept as it is) and `next`, which the gate
//!   takes only from the public origin ([`clax_http::hosted::gate`]).
//!   Empty or absent, `hint` names no one, and the sign-in starts at the
//!   connection's own provider, where the person chooses their account; so
//!   does a `GET`. A `GET` with a `hint`, which any link can be, and a
//!   start by either method that a page of another site or origin began
//!   ([`clax_http::caller::Initiator::elsewhere`]) start no flow, set no
//!   cookie and fetch nothing, and go to `/signin?next=<next>`, where the
//!   person types the handle and presses the button. Otherwise a link or a
//!   page could sign the person's browser in as its author's account (login
//!   CSRF).
//! - Any other connection starts by `GET` alone (`POST` is 405) and
//!   ignores a `hint`.
//! - The callback opens the flow cookie, has the connection verify the
//!   callback ([`clax_http::connections::Connection::finish`]), and signs
//!   the browser in with the identity ([`clax_store::Store::sign_in_identity`]),
//!   under the daemon's owner designation: the owner's account when the
//!   identity is the designated owner's, its account when known, else a
//!   new member's account (sign-up is free through every connection).
//!   A sign-in ends the browser's session before, and the browser goes to `next` by a
//!   page of the daemon's own ([`hop_page`]); a `next` of the landing page
//!   ([`clax_http::hosted::LANDING`]) goes to the quickstart a new
//!   person's first sign-in made ([`crate::quickstart::sign_in`]), and to
//!   `/` for every other sign-in.
//!
//! A connection whose provider returns the browser to another origin
//! ([`clax_http::connections::Connection::callback_origin`]: atproto's
//! loopback client, `127.0.0.1` for a `localhost` public origin) still
//! starts and ends on the public origin, the only one whose changes the
//! gate takes. The callback, on the other origin, first redirects the
//! browser to the same path and query on the public origin, where the flow
//! cookie is read and the session cookie set; a start on any host but the
//! public one goes to the public origin's `/signin?next=<next>`.
//!
//! `GET /oauth/client-metadata.json` ([`client_metadata`]) serves the
//! Bluesky connection's client ID document.
//!
//! The callback is rate limited per client address ([`Attempt::SignIn`]),
//! and a new account's sign-up again ([`Attempt::SignUp`]); the start of
//! a connection that takes a handle draws on the same sign-in budget (it
//! resolves the handle: requests to hosts the caller names); any other start, which writes and fetches
//! nothing, is not limited. A failed sign-in is a browser navigation,
//! so it answers an HTML page naming the connection, with a link to try
//! again, not JSON.

use axum::extract::rejection::{FormRejection, QueryRejection};
use axum::extract::{Form, Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use clax_http::connections::{
    ConnectionError, FLOW_TTL_SECS, FinishRequest, Flow, Registered, StartRequest,
    flow_cookie_name, open_flow, seal_flow_fitting,
};
use clax_http::hosted::{Attempt, Hosted};
use clax_http::state::AppState;
use clax_store::identities::Decision;
use std::collections::BTreeMap;
use std::sync::Arc;

/// Whether `next`, a path a sign-in may return to, is one of the routes
/// that start or finish a sign-in (`/auth/…`), as a browser resolves it
/// and a proxy may normalize it (dot segments, repeated slashes, percent
/// escapes). No sign-in returns to one: a sign-in ends on a page, never in
/// another sign-in, whoever wrote `next`.
pub(crate) fn starts_sign_in(next: &str) -> bool {
    let Ok(url) = url::Url::parse("http://localhost").and_then(|u| u.join(next)) else {
        return false;
    };
    let path = url.path();
    let path = clax_http::live_access::percent_decoded(path).unwrap_or_else(|| path.to_string());
    path.split('/').find(|s| !s.is_empty()) == Some("auth")
}

/// The connection `id` the daemon offers, with its hosted mode.
fn connection_of(s: &AppState, id: &str) -> Option<(Arc<Hosted>, Registered)> {
    let h = s.hosted.clone()?;
    let r = h.connections.get(id)?.clone();
    Some((h, r))
}

fn flow_cookie(h: &Hosted, id: &str, value: &str, max_age: i64) -> HeaderValue {
    let secure = if h.secure { "; Secure" } else { "" };
    HeaderValue::from_str(&format!(
        "{}={value}; Path=/; Max-Age={max_age}; HttpOnly{secure}; SameSite=Lax",
        flow_cookie_name(id, h.secure)
    ))
    .expect("flow cookies are header-safe")
}

/// Where a sign-in returns to: `next` when it is a path on the public
/// origin ([`clax_http::site_access::safe_next`]) a `Location` holds as
/// it is (ASCII) and starts no sign-in ([`starts_sign_in`]), else `/`.
fn return_path(next: &str) -> String {
    let next = clax_http::site_access::safe_next(next);
    if next.is_ascii() && !starts_sign_in(&next) {
        next
    } else {
        "/".into()
    }
}

/// `?next=<next>` for a link that returns to `next`; nothing for `/`,
/// where a sign-in returns without one.
fn next_query(next: &str) -> String {
    if next == "/" {
        return String::new();
    }
    let q = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("next", next)
        .finish();
    format!("?{q}")
}

/// Whether connection `c`'s provider returns the browser to an origin
/// other than the public one and this request is not at the public host.
fn off_public_host(
    h: &Hosted,
    c: &dyn clax_http::connections::Connection,
    headers: &HeaderMap,
) -> bool {
    c.callback_origin(&h.origin) != h.origin
        && !headers
            .get(header::HOST)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|host| host.eq_ignore_ascii_case(&h.host))
}

/// 303 to `to`, never cached.
fn see_other(to: String) -> Response {
    let mut res = (StatusCode::SEE_OTHER, [(header::LOCATION, to)]).into_response();
    res.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    res
}

/// The answer to a start of connection `c` that may not begin here, if it
/// may not (see the module docs): on a host that is not the public one,
/// where the flow cookie does not belong, the public origin's sign-in page;
/// begun by a page of another site or origin, for a connection that takes a
/// handle, the sign-in page.
fn turned_away(
    h: &Hosted,
    c: &dyn clax_http::connections::Connection,
    headers: &HeaderMap,
    next: &str,
) -> Option<Response> {
    if off_public_host(h, c, headers) {
        return Some(see_other(format!(
            "{}/signin{}",
            h.origin,
            next_query(next)
        )));
    }
    (c.needs_handle() && clax_http::caller::Initiator::of(headers).elsewhere())
        .then(|| see_other(format!("/signin{}", next_query(next))))
}

/// `GET /auth/{connection}[?next=<path>]`: starts a sign-in with that
/// connection (see the module docs); 404 for one the daemon does not offer.
/// With a `hint`, for a connection that takes a handle, it starts nothing
/// and goes to the sign-in page.
pub async fn start(
    State(s): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    extensions: axum::http::Extensions,
    q: Result<Query<BTreeMap<String, String>>, QueryRejection>,
) -> Response {
    let Some((h, r)) = connection_of(&s, &id) else {
        return clax_http::error::ApiError::not_found().into_response();
    };
    let c = r.connection;
    let q = q.map(|Query(q)| q).unwrap_or_default();
    let next = return_path(q.get("next").map_or("/", String::as_str));
    if let Some(res) = turned_away(&h, c.as_ref(), &headers, &next) {
        return res;
    }
    // A link can name an account; only the sign-in page's form may (login
    // CSRF; see the module docs).
    if c.needs_handle() && q.get("hint").is_some_and(|raw| !raw.trim().is_empty()) {
        return see_other(format!("/signin{}", next_query(&next)));
    }
    set_out(&s, &h, c.as_ref(), None, next, &headers, &extensions).await
}

/// `POST /auth/{connection}`, a form of `hint` and `next`, each optional:
/// starts a sign-in with a connection that takes a handle, as the account
/// `hint` names (see the module docs); 404 for a connection the daemon does
/// not offer, 405 for one that takes no handle.
pub async fn start_by_form(
    State(s): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    extensions: axum::http::Extensions,
    form: Result<Form<BTreeMap<String, String>>, FormRejection>,
) -> Response {
    let Some((h, r)) = connection_of(&s, &id) else {
        return clax_http::error::ApiError::not_found().into_response();
    };
    let c = r.connection;
    if !c.needs_handle() {
        return (
            StatusCode::METHOD_NOT_ALLOWED,
            [(header::ALLOW, "GET,HEAD")],
        )
            .into_response();
    }
    let form = match form {
        Ok(Form(f)) => f,
        Err(e) => return e.into_response(),
    };
    let next = return_path(form.get("next").map_or("/", String::as_str));
    if let Some(res) = turned_away(&h, c.as_ref(), &headers, &next) {
        return res;
    }
    let hint = match form.get("hint").map(|raw| raw.trim()) {
        None | Some("") => None,
        Some(raw) => match clax_http::connections::hint(raw) {
            Some(hint) => Some(hint),
            None => {
                return failed(
                    &h,
                    c.as_ref(),
                    Some(&next),
                    StatusCode::BAD_REQUEST,
                    &format!("That is not a {} handle.", c.label()),
                );
            }
        },
    };
    let hint = hint.as_deref();
    set_out(&s, &h, c.as_ref(), hint, next, &headers, &extensions).await
}

/// Starts connection `c`'s sign-in from `hint` toward `next`, both taken by
/// the caller: the redirect to the provider with the flow cookie, or the
/// failure page.
async fn set_out(
    s: &AppState,
    h: &Hosted,
    c: &dyn clax_http::connections::Connection,
    hint: Option<&str>,
    next: String,
    headers: &HeaderMap,
    extensions: &axum::http::Extensions,
) -> Response {
    // A connection that takes a handle resolves it at the start: requests
    // to hosts the caller names, so its starts draw on the client's
    // sign-in budget ([`Attempt::SignIn`]), as callbacks do.
    if c.needs_handle() && h.attempt(Attempt::SignIn, headers, extensions).is_err() {
        return failed(
            h,
            c,
            Some(&next),
            StatusCode::TOO_MANY_REQUESTS,
            "Too many sign-ins from this address. Wait a minute, then try again.",
        );
    }
    match begin(s, h, c, hint, next.clone()).await {
        Ok(begun) => {
            let mut res = see_other(begun.redirect);
            res.headers_mut().append(header::SET_COOKIE, begun.cookie);
            res
        }
        Err(BeginError::BadHint(why)) => failed(h, c, Some(&next), StatusCode::BAD_REQUEST, &why),
        Err(BeginError::Upstream) => failed(
            h,
            c,
            Some(&next),
            StatusCode::BAD_GATEWAY,
            &format!("{} could not be reached. Try again.", c.label()),
        ),
        Err(BeginError::TooLarge) => failed(
            h,
            c,
            Some(&next),
            StatusCode::INTERNAL_SERVER_ERROR,
            "This sign-in could not start. Try again.",
        ),
    }
}

/// A flow [`begin`] started: where to send the browser, and the flow
/// cookie to set.
struct Begun {
    pub redirect: String,
    pub cookie: HeaderValue,
}

/// Why [`begin`] could not start a flow.
enum BeginError {
    /// The hint names no account the connection can start from: what to
    /// tell the person.
    BadHint(String),
    /// The provider could not be reached (logged).
    Upstream,
    /// The connection's flow state does not fit its cookie (logged).
    TooLarge,
}

/// Starts connection `c`'s flow from `hint` (already taken
/// by [`clax_http::connections::hint`]), returning to `next` (a path the
/// caller made safe): the provider's address, and the flow cookie that
/// keeps the flow until the callback.
async fn begin(
    s: &AppState,
    h: &Hosted,
    c: &dyn clax_http::connections::Connection,
    hint: Option<&str>,
    next: String,
) -> Result<Begun, BeginError> {
    let now = s.store.now_utc().timestamp();
    let back = c.callback_origin(&h.origin);
    let redirect_uri = format!("{back}{}", c.callback_path());
    let started = clax_rt::sendable(c.start(StartRequest {
        redirect_uri: &redirect_uri,
        hint,
        token: &s.token,
        now,
    }))
    .await;
    let started = match started {
        Ok(x) => x,
        Err(ConnectionError::BadHint(why)) => return Err(BeginError::BadHint(why)),
        Err(e) => {
            tracing::warn!(connection = %c.id(), error = %e, "a sign-in could not start");
            return Err(BeginError::Upstream);
        }
    };
    let flow = Flow {
        connection: c.id().to_string(),
        expires: now + FLOW_TTL_SECS,
        next,
        state: started.flow,
    };
    let Some((value, _)) = seal_flow_fitting(&s.token, flow) else {
        tracing::warn!(connection = %c.id(), "a connection's flow state does not fit its cookie");
        return Err(BeginError::TooLarge);
    };
    Ok(Begun {
        redirect: started.redirect,
        cookie: flow_cookie(h, c.id(), &value, FLOW_TTL_SECS),
    })
}

/// `GET /auth/{connection}/callback`: signs the browser in (see the module
/// docs); 404 for a connection the daemon does not offer.
pub async fn callback(
    State(s): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    extensions: axum::http::Extensions,
    audit: clax_http::audit::DeferredAudit,
    uri: axum::http::Uri,
    q: Result<Query<BTreeMap<String, String>>, QueryRejection>,
) -> Response {
    let Some((h, r)) = connection_of(&s, &id) else {
        return clax_http::error::ApiError::not_found().into_response();
    };
    let c = r.connection;
    let label = c.label().to_string();
    // Back on the public origin first, whose cookies and changes count
    // (see the module docs).
    if off_public_host(&h, c.as_ref(), &headers) {
        let path = uri.path_and_query().map_or("/", |p| p.as_str());
        return see_other(format!("{}{path}", h.origin));
    }
    if h.attempt(Attempt::SignIn, &headers, &extensions).is_err() {
        return failed(
            &h,
            c.as_ref(),
            None,
            StatusCode::TOO_MANY_REQUESTS,
            "Too many sign-ins from this address. Wait a minute, then try again.",
        );
    }
    let query = q.map(|Query(q)| q).unwrap_or_default();
    let now = s.store.now_utc().timestamp();
    let flow = clax_http::hosted::cookie_value(&headers, &flow_cookie_name(c.id(), h.secure))
        .and_then(|v| open_flow(&s.token, c.id(), &v, now));
    let Some(flow) = flow else {
        return failed(
            &h,
            c.as_ref(),
            None,
            StatusCode::BAD_REQUEST,
            "This sign-in expired or was started in another browser.",
        );
    };
    let next = return_path(&flow.next);
    let fail = |status: StatusCode, why: &str| failed(&h, c.as_ref(), Some(&next), status, why);
    // The store failed for a reason that is not this account's.
    let broke = |e: &clax_http::error::ApiError| {
        tracing::warn!(connection = %id, code = e.code, error = %e.message, "a sign-in could not finish");
        fail(e.status, "This sign-in could not finish. Try again.")
    };
    let redirect_uri = format!("{}{}", c.callback_origin(&h.origin), c.callback_path());
    let finished = clax_rt::sendable(c.finish(FinishRequest {
        flow: &flow.state,
        query: &query,
        redirect_uri: &redirect_uri,
        token: &s.token,
        now,
    }))
    .await;
    let identity = match finished {
        Ok(i) => i,
        Err(ConnectionError::Denied) => {
            return fail(
                StatusCode::FORBIDDEN,
                &format!("{label} did not sign you in."),
            );
        }
        Err(ConnectionError::NoCode) => {
            return fail(
                StatusCode::BAD_REQUEST,
                &format!("{label} sent no sign-in code."),
            );
        }
        Err(ConnectionError::Flow | ConnectionError::BadHint(_)) => {
            return fail(
                StatusCode::BAD_REQUEST,
                "This sign-in expired or was started in another browser.",
            );
        }
        Err(ConnectionError::Upstream(why)) => {
            tracing::warn!(connection = %id, error = %why, "a sign-in failed");
            return fail(
                StatusCode::BAD_GATEWAY,
                &format!("{label} could not confirm who you are."),
            );
        }
    };
    let session = clax_http::hosted::cookie_value(&headers, h.cookie_name());
    let owner = h.owner.clone();
    let designated = owner.as_ref().is_some_and(|o| o.matches(&identity));
    if !designated {
        let (conn, subject) = (
            identity.connection().to_string(),
            identity.subject().to_string(),
        );
        let known = match s
            .store_call(move |st| st.identity_known(&conn, &subject))
            .await
        {
            Ok(k) => k,
            Err(e) => return broke(&e),
        };
        if !known && h.attempt(Attempt::SignUp, &headers, &extensions).is_err() {
            return fail(
                StatusCode::TOO_MANY_REQUESTS,
                "Too many new accounts from this address. Try again later.",
            );
        }
    }
    let old = session;
    let ended: Vec<_> = old
        .as_deref()
        .map(crate::hosted::browser_of)
        .into_iter()
        .collect();
    let legal = h.legal.as_ref().map(|l| l.version().to_string());
    let (state, feedback) = (s.clone(), s.feedback_ctx());
    let signed = s
        .store_call(move |st| {
            let ctx = audit.resolve(st)?;
            let signed = st.sign_in_identity(&ctx, &identity, owner.as_ref())?;
            if let Some(f) = &signed.0.folded {
                // The folded account's agents' grants ended with it.
                crate::routes::grants::announce_ended(
                    &state,
                    &feedback,
                    st,
                    &f.ended.grants,
                    "owner",
                );
            }
            crate::hosted::agree_at_sign_in(st, &signed.0, legal.as_deref())?;
            if let Some(t) = old {
                st.end_browser_session(&ctx, &t, "replaced")?;
            }
            Ok(signed)
        })
        .await;
    let (signed, decision) = match signed {
        Ok(x) => x,
        Err(e) => {
            let why = match e.code {
                "github_blocked" | "identity_blocked" => {
                    format!("This {label} account may not sign in here.")
                }
                "github_not_owner" | "identity_not_owner" => {
                    format!("Another {label} account owns this Clax.")
                }
                "name_taken" => {
                    return fail(
                        e.status,
                        &format!("Every name this {label} account could take here is in use."),
                    );
                }
                _ => return broke(&e),
            };
            return fail(StatusCode::FORBIDDEN, &why);
        }
    };
    if !ended.is_empty() {
        // The session it replaced ended, and its site sessions with it.
        crate::hosted::access_changed_of(&s, ended);
    }
    if let Some(f) = &signed.folded {
        folded(&s, f).await;
    }
    if decision == Decision::Create {
        crate::routes::grants::announce(
            &s,
            serde_json::json!({"what": "person_joined", "person": signed.who.viewer.public_id}),
        );
    }
    // A person's quickstart: made at their first sign-in, moved to a newer
    // release at each later one (a seed that failed is retried, and is a
    // no-op otherwise). Awaited before the redirect so the first page load
    // sees it; errors are logged only, never failing the sign-in.
    let made = crate::quickstart::sign_in(&s, &signed.who).await;
    let next = if next == clax_http::hosted::LANDING {
        made.unwrap_or_else(|| "/".into())
    } else {
        next
    };
    let mut res = (
        [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
        hop_page(&next),
    )
        .into_response();
    let hs = res.headers_mut();
    hs.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    hs.append(header::SET_COOKIE, h.session_cookie(&signed.session));
    hs.append(header::SET_COOKIE, flow_cookie(&h, c.id(), "", 0));
    hs.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    hs.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    res
}

/// Tells the rest of the daemon that a sign-in folded a former account
/// into the owner's ([`clax_store::identities::Folded`]): the account's site
/// sockets check again, each clax it made takes its rows again (its maker
/// is the owner now), its stopped ClaxBot runs are told, its repository
/// tokens and its agents' are revoked, and `person_folded` goes out on the
/// `people` topic. A repository host that fails is logged; the sign-in
/// stands.
async fn folded(s: &AppState, f: &clax_store::identities::Folded) {
    crate::hosted::access_changed_of(
        s,
        vec![clax_core::events::AccessOf::Person(f.public_id.clone())],
    );
    for artifact_id in &f.artifacts {
        s.events.publish(clax_core::Event::SiteRows {
            artifact_id: artifact_id.clone(),
        });
    }
    for run in &f.runs {
        s.bot.runs.cancelled(run);
    }
    if let Err(e) = clax_http::git_remotes::rights_changed(s, &f.public_id, None, None).await {
        tracing::warn!(code = e.code, error = %e.message, "a folded account's repository tokens could not be revoked");
    }
    crate::routes::grants::announce(
        s,
        serde_json::json!({"what": "person_folded", "person": f.public_id}),
    );
}

/// The page a successful sign-in answers in place of a redirect to `next`
/// (a path [`callback`] has checked): it goes on to `next` at once
/// (`location.replace`, so the callback stays out of history; a
/// `<meta refresh>` without script), painted in the theme's background
/// meanwhile. A redirect would end the chain the provider started, so the
/// load of `next` would carry `Sec-Fetch-Site: cross-site` and get no
/// bootstrap block (`crate::shell::gallery::answers_as_shell`); this page's
/// own navigation is same-origin, as a link followed on the daemon's page
/// is, and nothing about it is trusted that such a link would not be: the
/// session cookie is the one this response sets. `next` is in `data-next`
/// too.
pub fn hop_page(next: &str) -> String {
    use crate::shell::boot::{html_escape, script_json};
    let attr = html_escape(next);
    format!(
        "<!doctype html><html lang=\"en\" data-next=\"{attr}\"><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width, initial-scale=1\"><meta name=\"color-scheme\" content=\"light dark\"><title>Clax</title>\
<style>html{{background:#f7f7f5}}@media (prefers-color-scheme:dark){{html{{background:#141413}}}}html[data-theme=light]{{background:#f7f7f5}}html[data-theme=dark]{{background:#141413}}</style>\
<script>try{{var t=localStorage.getItem(\"clax.theme\");if(t===\"light\"||t===\"dark\")document.documentElement.dataset.theme=t}}catch(e){{}}location.replace({})</script>\
<noscript><meta http-equiv=\"refresh\" content=\"0;url={attr}\"></noscript>",
        script_json(&serde_json::json!(next))
    )
}

/// `GET /oauth/client-metadata.json`: the AT Protocol client metadata
/// document of the public origin ([`clax_http::atproto::client_metadata`]),
/// whose URL is the Bluesky connection's client ID: only the fields AT
/// Protocol OAuth requires. `application/json`, cacheable for five
/// minutes. 404 unless Bluesky sign-in is offered on an `https` origin (a
/// loopback origin's client has no document).
pub async fn client_metadata(State(s): State<AppState>) -> Response {
    let Some((h, _)) = connection_of(&s, clax_http::connections::bluesky::BLUESKY) else {
        return clax_http::error::ApiError::not_found().into_response();
    };
    match clax_http::atproto::client_metadata(&h.origin) {
        Ok(doc) => (
            [
                (header::CONTENT_TYPE, "application/json"),
                (header::CACHE_CONTROL, "public, max-age=300"),
            ],
            doc.to_string(),
        )
            .into_response(),
        Err(_) => clax_http::error::ApiError::not_found().into_response(),
    }
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// The page a failed sign-in with connection `c` answers: `why`, a link
/// to try again with `c` (returning to `next`, when the flow named one),
/// one to the other ways to sign in, the instance's Terms of Service and
/// Privacy Policy when it shows them, and Clax's source on GitHub. The
/// flow cookie is cleared.
fn failed(
    h: &Hosted,
    c: &dyn clax_http::connections::Connection,
    next: Option<&str>,
    status: StatusCode,
    why: &str,
) -> Response {
    let legal = h.legal.as_ref().map_or(String::new(), |l| {
        format!(
            "<a href=\"{}\">Terms of Service</a> · <a href=\"{}\">Privacy Policy</a> · ",
            escape(l.terms_url()),
            escape(l.privacy_url())
        )
    });
    let footer = format!(
        "<footer>{legal}<a href=\"https://github.com/empathic/clax\" target=\"_blank\" rel=\"noopener\">Source on GitHub</a></footer>"
    );
    // Both links return to `next`, when the flow named one.
    let query = next.map_or(String::new(), next_query);
    let signin = format!("/signin{query}");
    // A connection whose sign-in starts from a handle starts again from
    // the sign-in page, where the handle is typed.
    let again = if c.needs_handle() {
        signin.clone()
    } else {
        format!("/auth/{}{query}", c.id())
    };
    let html = format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width, initial-scale=1\"><title>Sign in · Clax</title>\
<style>:root{{color-scheme:light dark;--bg:#fafaf9;--fg:#1c1917;--muted:#57534e;--card:#fff;--border:#e7e5e4}}\
@media (prefers-color-scheme:dark){{:root{{--bg:#1c1917;--fg:#f5f5f4;--muted:#a8a29e;--card:#292524;--border:#44403c}}}}\
body{{margin:0;background:var(--bg);color:var(--fg);font:15px/1.5 system-ui,sans-serif}}\
main{{max-width:480px;margin:0 auto;padding:48px 16px}}section{{background:var(--card);border:1px solid var(--border);border-radius:12px;padding:22px 24px}}\
h1{{margin:0 0 10px;font-size:22px}}p{{margin:0 0 12px}}a{{color:var(--fg)}}\
footer{{margin-top:16px;text-align:center;font-size:12.5px;color:var(--muted)}}footer a{{color:inherit}}</style></head>\
<body><main><section><h1>Sign-in failed</h1><p>{}</p><p><a href=\"{}\">Sign in again with {}</a> · <a href=\"{}\">Other ways to sign in</a></p></section>{}</main></body></html>",
        escape(why),
        escape(&again),
        escape(c.label()),
        escape(&signin),
        footer
    );
    let mut res = (
        status,
        [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
        html,
    )
        .into_response();
    res.headers_mut()
        .append(header::SET_COOKIE, flow_cookie(h, c.id(), "", 0));
    res.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    res
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;

    #[test]
    fn a_sign_in_returns_to_no_route_that_starts_one() {
        for next in [
            "/auth/github",
            "/auth/bluesky?hint=did:plc:x",
            "/auth/blue%73ky?hint=x",
            "/%61uth/bluesky?hint=x",
            "/a/../auth/bluesky?hint=x",
            "/a/%2e%2e/auth/bluesky",
            "/.//auth/bluesky",
            "/auth/bluesky/callback?code=c",
        ] {
            assert!(starts_sign_in(next), "{next}");
            assert_eq!(return_path(next), "/", "{next}");
        }
        for next in ["/", "/a/x?q=/auth/github", "/authors", "/start/", "/a/auth"] {
            assert!(!starts_sign_in(next), "{next}");
            assert_eq!(return_path(next), next);
        }
    }

    #[test]
    fn the_hop_page_goes_on_to_its_path_in_the_themes_background() {
        let theme = include_str!("../../../web/shell/src/theme.css");
        for bg in ["--bg: #f7f7f5;", "--bg: #141413;"] {
            assert!(theme.contains(bg), "theme.css's {bg}: hop_page paints it");
        }
        let page = hop_page("/a/x?q=1&t=</script>\"'");
        assert!(
            page.contains(r#"location.replace("/a/x?q=1\u0026t=\u003c/script\u003e\"'")"#),
            "{page}"
        );
        assert!(
            page.contains(r#"data-next="/a/x?q=1&amp;t=&lt;/script&gt;&quot;&#39;""#),
            "{page}"
        );
        assert_eq!(page.matches("</script>").count(), 1);
    }
}
