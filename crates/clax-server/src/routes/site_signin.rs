//! The public host's half of the site handshake
//! ([`clax_http::site_access`]): it knows the browser, so it mints the
//! one-use code an artifact's site host redeems for a site session
//! (`crate::routes::site`, `/_clax/session`).
//!
//! - `POST /api/artifacts/<id>/site-code` (`{"next": "<path>",
//!   "partitioned": true, "state": "<state>"}`): the shell's frame, with
//!   the state its frame's `/_clax/session/start` handed it. Answers
//!   `{"src": "<site origin>/_clax/session?code=<code>&next=<path>"}`, 400
//!   without a state, 404 when the caller may not read the artifact. With
//!   `"hand_back": true` (a local daemon's framed sign-in tab,
//!   [`frame_relay_page`]) the code is partitioned and `src` is the site's
//!   `/_clax/session/hand-back`, and only an artifact whose active
//!   `frame.share` is not empty gets one (404 for any other, as for who may
//!   not read it).
//! - `GET /site-signin?host=<site host>&next=<path>&state=<state>`: a visit
//!   the site sent here with a state (400 without one). An unknown host is
//!   404; with no session and no link to the artifact, the sign-in page,
//!   which returns here; without the right, the artifact's page, which
//!   tells them; else a code and on to the site's `/_clax/session`. A frame
//!   is sent here too (`Sec-Fetch-Dest: iframe`: a partitioned code), a
//!   hosted Clax's fallback for a frame whose shell asked no code: its
//!   session cookie is `SameSite=Lax`, so a frame of the public origin's
//!   shell carries it; on a local daemon the shell's frame takes the
//!   shell's code. A top-level visit on a local daemon carries the owner
//!   cookie (`SameSite=Lax`, on every path of the daemon's host:
//!   `clax_http::local_trust::OWNER_COOKIE_PATHS`) but never the session's
//!   proof, and a cookie without its proof is no credential
//!   (`clax_http::local_trust::gate`), so the gate refuses it before it
//!   reaches this route: which is why a framed sign-in's tab there gets
//!   [`frame_relay_page`], which presents the proof itself.
//! - With `&frame=1` ([`clax_http::site_access::FRAME_SIGNIN_PARAM`]): the
//!   tab a framed sign-in page opened
//!   ([`clax_http::site_access::framed_signin_page`]), top-level, with the
//!   frame's state. Decided as above, and an artifact whose active
//!   `frame.share` is empty answers as one the browser may not read (the
//!   artifact's page); the code is partitioned and goes to
//!   the site's `/_clax/session/hand-back`, which posts it to the frame
//!   that opened the tab, which redeems it beside its own state cookie. On
//!   a local daemon the tab carries no session proof, so the gate refuses
//!   it and it gets [`frame_relay_page`], which asks `site-code` with the
//!   proof the browser keeps.
//!
//! Every code is bound to its state: `/_clax/session` redeems it only
//! beside the state cookie that names it. Where the artifact's site is
//! served by a store of its own (`AppState::site_host`), the code is handed
//! to that store with the rows its site reads and redeems there alone
//! (`clax_http::site_host::hand_off`); the instance keeps no copy of it.
//!
//! Both answer `no-store` and `Referrer-Policy: no-referrer`: the code is
//! in the address they hand out.

use axum::Json;
use axum::extract::rejection::{JsonRejection, PathRejection};
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use clax_core::{ArtifactId, CoreError};
use clax_http::agent::DeniedToGrants;
use clax_http::error::ApiError;
use clax_http::live_access::SeesLive;
use clax_http::site_access::{holder_reads, request_holder, safe_next, site_origin};
use clax_http::state::AppState;
use clax_store::site_sessions::Holder;
use serde::Deserialize;
use serde_json::json;

/// The site path that redeems a code.
const SESSION_PATH: &str = "/_clax/session";

/// `POST /api/artifacts/<id>/site-code`'s body.
#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct CodeBody {
    /// Where on the site the session starts (`/` without it).
    #[serde(default)]
    next: Option<String>,
    /// Whether the session's cookie is partitioned (the shell's frame).
    #[serde(default)]
    partitioned: bool,
    /// The handshake's state, from the frame's `/_clax/session/start`.
    #[serde(default)]
    state: Option<String>,
    /// For a framed sign-in page's tab ([`frame_relay_page`]): the code is
    /// partitioned and its `src` is the site's hand-back page
    /// ([`clax_http::site_access::HAND_BACK_PATH`]).
    #[serde(default)]
    hand_back: bool,
}

/// Where on the site a code is handed, from which the site path, whether
/// its session is partitioned and whether the artifact must let another
/// clax frame it all follow.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Dest {
    /// `/_clax/session`, which redeems it: for the shell's frame, or a
    /// top-level visit; `partitioned` for a frame.
    Session { partitioned: bool },
    /// The framed sign-in page's hand-back
    /// ([`clax_http::site_access::HAND_BACK_PATH`]), which posts it to the
    /// frame that opened the tab: always partitioned, and minted only for
    /// an artifact whose active `frame.share` is not empty.
    HandBack,
}

impl Dest {
    /// The site path the code is handed to.
    fn path(self) -> &'static str {
        match self {
            Dest::Session { .. } => SESSION_PATH,
            Dest::HandBack => clax_http::site_access::HAND_BACK_PATH,
        }
    }

    /// Whether the session the code makes is partitioned.
    fn partitioned(self) -> bool {
        match self {
            Dest::Session { partitioned } => partitioned,
            Dest::HandBack => true,
        }
    }

    /// Whether a code is minted only for an artifact another clax may
    /// frame (its active `frame.share` is not empty).
    fn needs_frame_share(self) -> bool {
        matches!(self, Dest::HandBack)
    }
}

/// What a code is minted for: where it leads, the state it is bound to,
/// and where on the site it is handed ([`Dest`]).
struct Ask<'a> {
    next: &'a str,
    state: &'a str,
    dest: Dest,
}

/// The state a request names: 400 `invalid_args` without one.
fn state_of(state: Option<&str>) -> Result<&str, ApiError> {
    state
        .filter(|s| !s.is_empty() && s.len() <= 128)
        .ok_or_else(|| {
            ApiError::bad_request(
                "invalid_args",
                "a site code is bound to the browser's state: send the state its site handed out",
            )
        })
}

/// `no-store` and no referrer: the answer carries a code.
fn private(mut res: Response) -> Response {
    let h = res.headers_mut();
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    res
}

fn host_of(headers: &HeaderMap) -> &str {
    headers
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .unwrap_or("")
}

/// A code for `holder` (bound to `browser`) on `aid`, when they may read
/// it, and the address that redeems it for `next`; `None` when they may not
/// (or the artifact is a live page they may not see). A code for the framed
/// sign-in page ([`Dest::HandBack`]) is
/// minted only for an artifact a clax other than the shell may frame (its
/// active `frame.share` is not empty, never a draft artifact's): for any
/// other it is `None`, as for a caller who may not read it, so a clax that
/// shares to no one answers as one the caller cannot read.
async fn mint(
    s: &AppState,
    headers: &HeaderMap,
    sees: &SeesLive,
    aid: ArtifactId,
    (holder, browser): (Holder, Option<String>),
    ask: Ask<'_>,
) -> Result<Option<String>, ApiError> {
    let (next, state, dest) = (ask.next, ask.state.to_string(), ask.dest);
    let (partitioned, for_frame, to) = (dest.partitioned(), dest.needs_frame_share(), dest.path());
    if sees.check(&s.live_ids, aid.as_str()).is_err() {
        return Ok(None);
    }
    let (lookup, hosted) = (aid.clone(), s.hosted.is_some());
    // Served by the artifact's own store, the code is kept there alone.
    let here = s.site_host.served_here();
    let (who, bound) = (holder.clone(), browser.clone());
    let code = s
        .store_call(move |st| {
            st.get_artifact(&lookup)?.ok_or(CoreError::NotFound)?;
            if for_frame
                && clax_core::frame::frame_share(&st.site_policy(&lookup)?.capabilities)
                    == clax_core::frame::FrameShare::None
            {
                return Ok(None);
            }
            if !holder_reads(st, hosted, &holder, &lookup)? {
                return Ok(None);
            }
            if here {
                return st
                    .site_code_mint(&lookup, &holder, browser.as_deref(), partitioned, &state)
                    .map(|c| Some((c, None)));
            }
            let (code, row) =
                st.site_code_new(&lookup, &holder, browser.as_deref(), partitioned, &state);
            Ok(Some((code, Some(row))))
        })
        .await;
    let code = match code {
        Ok(c) => c,
        Err(e) if e.status == StatusCode::NOT_FOUND => None,
        Err(e) => return Err(e),
    };
    let code = match code {
        Some((code, Some(row))) => {
            match clax_http::site_host::hand_off(s, &aid, who, bound, row).await {
                Ok(()) => Some(code),
                Err(CoreError::NotFound) => None,
                Err(e) => return Err(e.into()),
            }
        }
        other => other.map(|(code, _)| code),
    };
    Ok(code.map(|c| {
        let q = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("code", &c)
            .append_pair("next", next)
            .finish();
        format!("{}{to}?{q}", site_origin(s, &aid, host_of(headers)))
    }))
}

/// `POST /api/artifacts/<id>/site-code` (see the module docs).
pub async fn site_code(
    State(s): State<AppState>,
    d: DeniedToGrants,
    sees: SeesLive,
    headers: HeaderMap,
    extensions: axum::http::Extensions,
    p: Result<Path<String>, PathRejection>,
    body: Result<Json<CodeBody>, JsonRejection>,
) -> Result<Response, ApiError> {
    d.refuse_agents()?;
    let aid = clax_http::headers::parse_id(&super::artifacts::path(p)?)?;
    let body = match body {
        Ok(Json(b)) => b,
        Err(e) => return Err(ApiError::bad_request("invalid_json", e.body_text())),
    };
    let next = safe_next(body.next.as_deref().unwrap_or("/"));
    let Some(holder) = request_holder(&s, &headers, &extensions) else {
        return Err(ApiError::not_found());
    };
    let state = state_of(body.state.as_deref())?;
    let ask = Ask {
        next: &next,
        state,
        dest: if body.hand_back {
            Dest::HandBack
        } else {
            Dest::Session {
                partitioned: body.partitioned,
            }
        },
    };
    match mint(&s, &headers, &sees, aid, holder, ask).await? {
        Some(src) => Ok(private(Json(json!({"src": src})).into_response())),
        None => Err(ApiError::not_found()),
    }
}

/// `GET /site-signin`'s query.
#[derive(Deserialize)]
pub struct SigninQuery {
    host: Option<String>,
    next: Option<String>,
    state: Option<String>,
    /// `1`: the code is for a framed sign-in page
    /// ([`clax_http::site_access::FRAME_SIGNIN_PARAM`]).
    frame: Option<String>,
}

fn found(to: &str) -> Response {
    private((StatusCode::FOUND, [(header::LOCATION, to.to_string())]).into_response())
}

/// `GET /site-signin?host=<site host>&next=<path>&state=<state>` (see the
/// module docs).
pub async fn page(
    State(s): State<AppState>,
    d: DeniedToGrants,
    sees: SeesLive,
    headers: HeaderMap,
    extensions: axum::http::Extensions,
    uri: axum::http::Uri,
    q: Result<Query<SigninQuery>, axum::extract::rejection::QueryRejection>,
) -> Result<Response, ApiError> {
    d.refuse_agents()?;
    let Ok(Query(q)) = q else {
        return Err(ApiError::not_found());
    };
    let Some(target) = q.host.as_deref().and_then(|h| s.sites().target(h)) else {
        return Err(ApiError::not_found());
    };
    let aid = target.artifact;
    sees.check(&s.live_ids, aid.as_str())?;
    let next = safe_next(q.next.as_deref().unwrap_or("/"));
    state_of(q.state.as_deref())?;
    let holder = request_holder(&s, &headers, &extensions);
    let signed_in = !matches!(holder, None | Some((Holder::Link, _)));
    if !signed_in && s.hosted.is_some() {
        let lookup = aid.as_str().to_string();
        let shared = s.store_call(move |st| st.link_access(&lookup)).await?;
        if shared.is_none() {
            let here = uri
                .path_and_query()
                .map_or("/site-signin", |p| p.as_str())
                .to_string();
            let q = url::form_urlencoded::Serializer::new(String::new())
                .append_pair("next", &here)
                .finish();
            return Ok(found(&format!("/signin?{q}")));
        }
    }
    let src = match holder {
        Some(h) => {
            // For a frame's sign-in page, opened top-level in a tab: the
            // code is the frame's (partitioned, bound to its state) and is
            // handed back to it by a page of the site's own origin.
            let for_frame = q.frame.as_deref() == Some("1");
            let ask = Ask {
                next: &next,
                state: state_of(q.state.as_deref())?,
                dest: if for_frame {
                    Dest::HandBack
                } else {
                    Dest::Session {
                        partitioned: clax_http::site_access::framed(&headers),
                    }
                },
            };
            mint(&s, &headers, &sees, aid.clone(), h, ask).await?
        }
        None => None,
    };
    match src {
        Some(src) => Ok(found(&src)),
        // The artifact's own page says it is not theirs to read.
        None => Ok(found(&format!("/a/{aid}"))),
    }
}

/// The page a local daemon answers a framed sign-in's tab with
/// (`GET /site-signin?host=&next=&state=&frame=1` refused for want of the
/// owner browser session's proof, which a navigation never carries:
/// `crate::shell::bare_page`); `None` for any other query, and when `host`
/// names no site ([`clax_http::host::SiteHosts::target`]), so the refusal
/// stands. The same page for everyone, read from no store: it names the
/// site's `POST /api/artifacts/<id>/site-code`, and its script reads
/// `next` and the state from its own address, presents the proofs the
/// browser keeps (`clax_http::local_trust::proofs_kept_js`, as the login's
/// page does) to that route with `hand_back`, and goes on to the `src`
/// answered, the site's hand-back page; refused, it says how to open Clax.
/// It runs only its own script and style (a nonce), reaches only this
/// origin, is `no-store` and `Referrer-Policy: no-referrer`, and nothing
/// may frame it.
pub fn frame_relay_page(s: &AppState, query: Option<&str>) -> Option<Response> {
    use clax_http::local_trust::{MAX_PROOFS, PROOF_HEADER, proofs_kept_js};
    let mut frame = false;
    let mut host = None;
    for (k, v) in url::form_urlencoded::parse(query.unwrap_or("").as_bytes()) {
        if k == clax_http::site_access::FRAME_SIGNIN_PARAM && v == "1" {
            frame = true;
        } else if k == "host" && host.is_none() {
            host = Some(v.into_owned());
        }
    }
    if !frame {
        return None;
    }
    let target = s.sites().target(&host?)?;
    let nonce = clax_core::secret::token("").expose().to_string();
    // Inside a script element: no `<` may close it.
    let script = |v: &str| {
        serde_json::to_string(v)
            .expect("a string serialises")
            .replace('<', "\\u003c")
    };
    let api = script(&format!("/api/artifacts/{}/site-code", target.artifact));
    let header = script(PROOF_HEADER);
    let html = format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
<meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>Signing in</title>\
<style nonce=\"{nonce}\">:root{{color-scheme:light dark}}body{{font:16px/1.5 system-ui,sans-serif;margin:0;padding:2rem 16px;background:Canvas;color:CanvasText}}</style>\
</head><body><p id=\"w\">Signing in…</p>\
<p id=\"m\" hidden>Open Clax through your agent or terminal (<code>clax open</code>), then sign in from the page again.</p>\
<script nonce=\"{nonce}\">(function(){{var q=new URLSearchParams(location.search),\
P={kept},ps=[],h={{\"content-type\":\"application/json\"}};\
function no(){{document.getElementById(\"w\").hidden=true;document.getElementById(\"m\").hidden=false}}\
try{{ps=P(localStorage,null,{max}).map(function(x){{return x[1]}})}}catch(e){{}}\
h[{header}]=ps.join(\",\");\
fetch({api},{{method:\"POST\",credentials:\"same-origin\",cache:\"no-store\",headers:h,\
body:JSON.stringify({{next:q.get(\"next\")||\"/\",partitioned:true,state:q.get(\"state\")||\"\",hand_back:true}})}})\
.then(function(r){{return r.ok?r.json():null}}).then(function(a){{if(a&&typeof a.src===\"string\")location.replace(a.src);else no()}},no)}})()</script>\
</body></html>",
        kept = proofs_kept_js(),
        max = MAX_PROOFS,
    );
    let mut res = axum::response::Html(html).into_response();
    let h = res.headers_mut();
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    if let Ok(v) = HeaderValue::from_str(&format!(
        "default-src 'none'; script-src 'nonce-{nonce}'; connect-src 'self'; style-src 'nonce-{nonce}'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'"
    )) {
        h.insert(header::CONTENT_SECURITY_POLICY, v);
    }
    Some(res)
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::{Dest, SESSION_PATH};

    #[test]
    fn a_hand_back_code_is_partitioned_and_needs_a_frame_share() {
        assert_eq!(
            (
                Dest::HandBack.path(),
                Dest::HandBack.partitioned(),
                Dest::HandBack.needs_frame_share()
            ),
            (clax_http::site_access::HAND_BACK_PATH, true, true)
        );
        for partitioned in [false, true] {
            let d = Dest::Session { partitioned };
            assert_eq!(
                (d.path(), d.partitioned(), d.needs_frame_share()),
                (SESSION_PATH, partitioned, false)
            );
        }
    }
}
