//! Serves published page content: every HTML page (the index and supporting
//! `text/html` files) wrapped with the bridge, other supporting files as stored.

use crate::routes::artifacts::path;
use crate::shell::bridge_version;
use axum::body::Body;
use axum::extract::rejection::PathRejection;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use clax_core::model::FileMeta;
use clax_core::publish::INDEX;
use clax_core::wrap::wrap_page_framed_by;
use clax_core::{ArtifactId, CoreError};
use clax_http::content_policy::{ContentPolicySet, PolicyFor, SiteFraming, site_policy};
use clax_http::error::ApiError;
use clax_http::headers::parse_id;
use clax_http::http_cache;
use clax_http::state::AppState;
use clax_store::site_sessions::{ContentSecurityPolicy, SitePolicyRow};
use std::sync::Arc;

/// Who frames the site a content request was made to, and where every
/// artifact's site is served (`clax_http::site_access::site_framing`).
fn framing(s: &AppState, req: &HeaderMap) -> SiteFraming {
    let host = req
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .unwrap_or("");
    clax_http::site_access::site_framing(s, host)
}

/// The `Content-Security-Policy` of content response `kind` on an
/// artifact's site host, after the artifact's `row` (its
/// `content_security_policy`, [`super::content_security_policy`], and its
/// active declaration's `frame`): `clax_http::content_policy::site_policy`.
///
/// The policy is a separate one: a page's own `<meta>` policy still applies
/// in full beside it, and cannot set `frame-ancestors` itself; on an
/// `unrestricted` site it is the only source restriction there is.
pub(crate) fn content_policy(
    s: &AppState,
    req: &HeaderMap,
    row: &SitePolicyRow,
    kind: PolicyFor,
) -> String {
    site_policy(
        &framing(s, req),
        &row.capabilities,
        row.content_security_policy,
        kind,
    )
}

/// A content policy as a header value.
fn header_of(policy: &str) -> HeaderValue {
    HeaderValue::from_str(policy)
        .unwrap_or_else(|_| HeaderValue::from_static("frame-ancestors 'self'; default-src 'none'"))
}

/// The policy `kind` would have if the artifact declared no `frame`: when
/// it differs from the one sent, the response's `ETag` names the one sent
/// ([`tagged_by_policy`]).
fn without_frame(s: &AppState, req: &HeaderMap, row: &SitePolicyRow, kind: PolicyFor) -> String {
    site_policy(
        &framing(s, req),
        &serde_json::Value::Null,
        row.content_security_policy,
        kind,
    )
}

/// The host and port in the daemon's browser base URL.
fn own_host(s: &AppState) -> String {
    s.browser_base
        .strip_prefix("http://")
        .unwrap_or(&s.browser_base)
        .trim_end_matches('/')
        .to_string()
}

/// The second policy on a live page's content (spec
/// 2026-10-05-chrome-overlay-design §8.4): of scripts, only Clax's own under
/// `/_clax/` on the request's host run, whatever the snapshot holds; no
/// plugins, base URL, form posts, frames, connections or workers. A `Host`
/// that is not a plain host and port (letters, digits, `.`, `-`, `:`, `[`,
/// `]`) is not trusted: `fallback` (the daemon's own host) is used instead.
/// `scheme` is the site's (`https` when the public origin is).
fn snapshot_policy(scheme: &str, req: &HeaderMap, fallback: &str) -> HeaderValue {
    let plain = |h: &str| {
        !h.is_empty()
            && h.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".-:[]".contains(&b))
    };
    let host = req
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .filter(|h| plain(h))
        .unwrap_or(fallback);
    HeaderValue::from_str(&format!(
        "script-src {scheme}://{host}/_clax/; object-src 'none'; base-uri 'none'; form-action 'none'; frame-src 'none'; connect-src 'none'; worker-src 'none'"
    ))
    .unwrap_or_else(|_| HeaderValue::from_static("script-src 'none'"))
}

/// Sets content policy `policy` on `res`; for a live page's content
/// (`live`: the daemon's host, the policy's fallback; `policy` then its
/// framing alone, [`PolicyFor::Snapshot`]) with [`snapshot_policy`] beside
/// it, both applying, so a snapshot still loads styles, images and fonts
/// from its site, whatever the artifact's setting says: a snapshot is
/// Clax's rendering of another site. Marked [`ContentPolicySet`], so the
/// site layer adds no lockdown of its own. A `304` takes it as a `200`
/// does.
fn framed_by_shell(
    s: &AppState,
    mut res: Response,
    req: &HeaderMap,
    live: Option<&str>,
    policy: &str,
) -> Response {
    res.extensions_mut().insert(ContentPolicySet);
    res.headers_mut()
        .insert(header::CONTENT_SECURITY_POLICY, header_of(policy));
    if let Some(fallback) = live {
        let scheme = if clax_http::site_access::secure(s) {
            "https"
        } else {
            "http"
        };
        res.headers_mut().append(
            header::CONTENT_SECURITY_POLICY,
            snapshot_policy(scheme, req, fallback),
        );
    }
    res
}

/// Whether a stored content type is `text/html` (parameters ignored).
fn is_html(content_type: &str) -> bool {
    content_type
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .eq_ignore_ascii_case("text/html")
}

/// A file of a version as it is served.
enum Served {
    /// An HTML page wrapped with the bridge ([`wrap_page_framed_by`]).
    Page(Arc<String>),
    /// Any other file, or an HTML file that is not UTF-8: served as stored.
    Raw(Vec<u8>, FileMeta),
    /// No such file (or version) of the artifact.
    Missing,
}

/// `file` of version `n`, in one store call, its bytes read from the store's
/// content store. It is wrapped when `always_wrap` is set or its stored
/// content type is `text/html`, through the wrap cache, which also remembers
/// a file that is not UTF-8 (served raw); a page the cache holds is not
/// read again. `NotFound` when the artifact is gone; a file the version
/// lacks (or a version it lacks) is [`Served::Missing`].
/// Beside it, what its content policy is made of (its
/// `content_security_policy` and active declaration, in the same read:
/// `clax_store::Store::site_policy`), and whether
/// its page views are counted: `counting` (a hosted Clax's own page, not a
/// live page's snapshot nor the Clax app's) and its analytics setting on
/// (`clax_store::Store::analytics_on`, never for a draft).
async fn lookup(
    s: &AppState,
    id: ArtifactId,
    n: u32,
    file: String,
    always_wrap: bool,
    counting: bool,
) -> Result<(Served, SitePolicyRow, bool), ApiError> {
    let cache = s.wrap_cache.clone();
    let bridge = bridge_version(&*s.web);
    // A page wrapped concurrently with a debug rebuild may keep the old
    // `?v=`; a debug build serves every bridge URL revalidated, current bytes.
    cache.follow_bridge(&bridge);
    // The bridge talks to the shell at the public origin alone (a local
    // daemon's bridge takes its loopback names at that port), or in the
    // Clax app at the app's shell origin.
    let shell = clax_http::site_access::bridge_shell(s);
    // In the Clax app a page's site API writes go by its shell.
    let relay = s.embed.is_some();
    s.store_call_async(move |st| async move {
        // A deleted artifact's versions stay behind its row, and its files
        // until its content is removed: neither is served once it is gone.
        st.get_artifact(&id)?.ok_or(CoreError::NotFound)?;
        let csp = st.site_policy(&id)?;
        let Some(meta) = st.file_meta(&id, n, &file)? else {
            return Ok((Served::Missing, csp, false));
        };
        if !always_wrap && !is_html(&meta.content_type) {
            return Ok((
                Served::Raw(read_bytes(&st, &id, n, &file).await?, meta),
                csp,
                false,
            ));
        }
        let count = counting && st.analytics_on(&id)?;
        // Each version's page carries its own root contract, the one its
        // `clax.json` names, which never changes: a cached page's stamp is
        // it, and is not read again.
        let contract = match cache.stamp_of(id.as_str(), n, &file) {
            Some(stamp) => stamp,
            None => clax_core::contract::stamp(st.version_root(&id, n).await?),
        };
        let contract = contract.as_str();
        // Read ahead of the cache, which wraps synchronously; a page it
        // holds is not read. One evicted between the check and the wrap is
        // read on the next pass.
        let mut bytes = None;
        loop {
            if bytes.is_none() && !cache.holds(id.as_str(), n, &file, contract) {
                bytes = Some(read_bytes(&st, &id, n, &file).await?);
            }
            let mut unwrapped = None;
            let wrapped = cache.get_or_wrap(id.as_str(), n, &file, contract, || {
                let Some(bytes) = bytes.take() else {
                    return Err(std::io::Error::other(EVICTED));
                };
                Ok(match String::from_utf8(bytes) {
                    Ok(page) => Some(wrap_page_framed_by(
                        &page,
                        id.as_str(),
                        n,
                        contract,
                        &file,
                        &bridge,
                        Some(&shell),
                        relay,
                    )),
                    Err(e) => {
                        unwrapped = Some(e.into_bytes());
                        None
                    }
                })
            });
            return match wrapped {
                Ok(Some(html)) => Ok((Served::Page(html), csp, count)),
                Ok(None) => Ok((
                    Served::Raw(
                        match unwrapped.or(bytes) {
                            Some(bytes) => bytes,
                            None => read_bytes(&st, &id, n, &file).await?,
                        },
                        meta,
                    ),
                    csp,
                    false,
                )),
                Err(e) if e.to_string() == EVICTED => continue,
                Err(e) => Err(CoreError::Io(e)),
            };
        }
    })
    .await
}

/// The error a wrap answers when the page it expected cached has gone.
const EVICTED: &str = "evicted while being read";

/// The bytes of `file` in version `n` of `id`, from the store's content
/// store; `NotFound` when they are missing.
async fn read_bytes(
    st: &clax_store::Store,
    id: &ArtifactId,
    n: u32,
    file: &str,
) -> clax_core::Result<Vec<u8>> {
    st.content()
        .read_file(id, n, file)
        .await?
        .ok_or(CoreError::NotFound)
}

/// The `ETag` source of a content response: `source`, with the policy
/// named after it when the response carries an `unrestricted` site's
/// (`unrestricted`), and the whole policy sent (`frame`) when the
/// artifact's `frame` makes it other than it would be without
/// ([`without_frame`]). A copy a browser keeps from while the site was
/// `unrestricted`, or while a share or an approved site stood, so never
/// matches the tag once they are gone: a `304` would keep the stored
/// policy, as Chromium does not update `Content-Security-Policy` from one.
/// Any other response's source is `source` unchanged.
fn tagged_by_policy(source: &[u8], unrestricted: bool, frame: Option<&str>) -> Vec<u8> {
    let mut v = source.to_vec();
    if unrestricted {
        v.extend_from_slice(b"\0content_security_policy=unrestricted");
    }
    if let Some(policy) = frame {
        v.extend_from_slice(b"\0content-security-policy=");
        v.extend_from_slice(policy.as_bytes());
    }
    v
}

/// File `rel` of version `n` of `id`. `index.html`, and any other
/// `text/html` file in UTF-8, is a page: wrapped with the bridge
/// (`data-file` naming its path), revalidated by the browser on every
/// load, cached by the daemon per file. Any other file is served as
/// stored: immutable, unless `current` (the version a site's root serves,
/// whose files change with its next version: then revalidated, with an
/// `ETag` of its artifact, version, path and size); an HTML file that is
/// not UTF-8 is revalidated like every page. A file served as stored
/// answers a byte range ([`http_cache::stored_file`]); a page does not.
///
/// Its policy is the live root's when `current` ([`PolicyFor::LiveRoot`]:
/// the site root's own paths), a live page's snapshot's on a live page,
/// and otherwise a version's (`/_clax/v/<n>/`), [`PolicyFor::Immutable`]
/// for a file served immutable. A file the current version lacks is 404
/// framed as the live root ([`PolicyFor::RootMissing`]), so a framed
/// page's link to a page it does not have shows the 404 rather than a
/// refused frame; anywhere else it is 404 as an error is.
///
/// While the artifact's `content_security_policy` is `unrestricted` and
/// the response carries that policy (not a live page's snapshot), every
/// file is revalidated, never immutable, and its `ETag` names the policy
/// ([`tagged_by_policy`]): returning the site to `self` then holds from
/// the browser's next use of any file it keeps, which is answered `200`
/// with the lockdown. A `self` site's files are cached as above; one a
/// browser keeps immutable from while `self` keeps the lockdown until it
/// expires, after a change to `unrestricted` too. Likewise, a revalidated
/// response whose policy the artifact's `frame` changes names that policy
/// in its `ETag`, so a share or an approved site withdrawn holds from the
/// browser's next revalidation, which is answered `200` with the policy
/// now current.
///
/// A page whose views are counted (a hosted Clax's, its analytics setting
/// on: [`lookup`]) is served with its bridge tag marked
/// ([`clax_core::wrap::with_count`]) after the wrap cache, whose entries
/// stay the same for both; its `ETag` is of the bytes sent, mark included,
/// so a page a browser revalidates after the setting changes is answered
/// `200` with the right tag, never `304`.
pub(crate) async fn serve_version(
    s: &AppState,
    id: ArtifactId,
    n: u32,
    rel: String,
    current: bool,
    req: &HeaderMap,
) -> Result<Response, ApiError> {
    let tag_source = format!("{}/{n}/{rel}", id.as_str());
    let own = own_host(s);
    let live = s.live_ids.contains(id.as_str()).then_some(own.as_str());
    let index = rel == INDEX;
    let counting = s.hosted.is_some() && s.embed.is_none() && live.is_none();
    let (served, row, count) = lookup(s, id, n, rel, index, counting).await?;
    let served = match served {
        Served::Page(html) if count => Served::Page(Arc::new(clax_core::wrap::with_count(&html))),
        other => other,
    };
    let kind = match (live, current) {
        (Some(_), _) => PolicyFor::Snapshot,
        (None, true) => PolicyFor::LiveRoot,
        (None, false) => PolicyFor::Content,
    };
    let policy = content_policy(s, req, &row, kind);
    // The policy sent, when the artifact's `frame` makes it what it is.
    let frame = (policy != without_frame(s, req, &row, kind)).then_some(policy.as_str());
    // Whether the response carries an `unrestricted` site's policy, not the
    // lockdown.
    let unrestricted =
        row.content_security_policy == ContentSecurityPolicy::Unrestricted && live.is_none();
    let (bytes, meta) = match served {
        Served::Missing if kind == PolicyFor::LiveRoot => {
            let res = ApiError::not_found().into_response();
            let policy = content_policy(s, req, &row, PolicyFor::RootMissing);
            return Ok(framed_by_shell(s, res, req, live, &policy));
        }
        Served::Missing => return Err(ApiError::not_found()),
        Served::Page(html) if unrestricted || frame.is_some() => {
            let etag = http_cache::etag_of(&tagged_by_policy(html.as_bytes(), unrestricted, frame));
            let res = http_cache::tagged_as(req, etag, http_cache::REVALIDATE, || {
                axum::response::Html(html.to_string()).into_response()
            });
            return Ok(framed_by_shell(s, res, req, live, &policy));
        }
        Served::Page(html) => {
            return Ok(framed_by_shell(
                s,
                http_cache::html(req, &html),
                req,
                live,
                &policy,
            ));
        }
        Served::Raw(..) if index => {
            return Err(ApiError::from(CoreError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "index.html is not UTF-8",
            ))));
        }
        Served::Raw(bytes, meta) => (bytes, meta),
    };
    // A version's files never change, so its artifact, version, path and
    // size identify its bytes: the tag of a file that is revalidated. One
    // served immutable has none, and no policy the artifact's `frame`
    // widens. While the site is `unrestricted`, every file is revalidated
    // and its tag names the policy ([`tagged_by_policy`]).
    let (etag, cache_control, policy) = if is_html(&meta.content_type) || current || unrestricted {
        let tag = http_cache::etag_of(&tagged_by_policy(
            format!("{tag_source}\0{}", meta.size).as_bytes(),
            unrestricted,
            frame,
        ));
        (Some(tag), http_cache::REVALIDATE, policy)
    } else {
        let kept = match kind {
            PolicyFor::Content => content_policy(s, req, &row, PolicyFor::Immutable),
            _ => policy,
        };
        (None, http_cache::IMMUTABLE, kept)
    };
    let ct = meta.content_type;
    let res = http_cache::stored_file(req, bytes, etag, cache_control, move |status, body| {
        (
            status,
            [
                (header::CONTENT_TYPE, ct),
                (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_string()),
            ],
            body,
        )
            .into_response()
    });
    Ok(framed_by_shell(s, res, req, live, &policy))
}

/// `GET /api/artifacts/<id>/versions/<n>/files/<path>`: a file's stored bytes,
/// `index.html` included and never wrapped. Served with `Content-Security-Policy:
/// sandbox` because it shares the API's origin. A file an agent channel's
/// reader may not see answers 403 `withheld` with its authors; while the
/// version withholds any file, so does a path it lacks
/// ([`clax_http::views::thread::Vis::filter_file_content`]).
pub async fn raw_file(
    State(s): State<AppState>,
    a: clax_http::agent::Agent<clax_http::agent::FileContent>,
    p: Result<Path<(String, u32, String)>, PathRejection>,
) -> Result<Response, ApiError> {
    let (aid, n, rel) = path(p)?;
    let id = parse_id(&aid)?;
    let vf = clax_http::views::thread::VisFor::of(&a.caller, &s);
    let found = s
        .store_call_async(move |st| async move {
            let st = &*st;
            st.get_artifact(&id)?.ok_or(CoreError::NotFound)?;
            let vis = vf.build(st)?;
            if vis.filters() {
                let v = st.get_version(&id, n)?.ok_or(CoreError::NotFound)?;
                if let Some(authors) = vis.filter_file_content(st, &v, &rel)? {
                    return Ok(Err(authors));
                }
            }
            Ok(Ok(st
                .read_file_async(&id, n, &rel)
                .await?
                .ok_or(CoreError::NotFound)?))
        })
        .await?;
    let (bytes, meta) = match found {
        Ok(f) => f,
        Err(authors) => {
            let mut e = ApiError::forbidden(
                "withheld",
                "this file is withheld until your person approves its authors",
            );
            e.extra.insert("authors".into(), serde_json::json!(authors));
            return Err(e);
        }
    };
    let body = Body::from(bytes);
    Ok((
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, meta.content_type.as_str()),
            (header::CACHE_CONTROL, "no-store"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            (header::CONTENT_SECURITY_POLICY, "sandbox"),
        ],
        body,
    )
        .into_response())
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;

    #[test]
    fn the_snapshot_policy_names_a_plain_host_and_never_a_crafted_one() {
        let mut h = HeaderMap::new();
        h.insert(header::HOST, HeaderValue::from_static("127.0.0.1:7480"));
        let p = snapshot_policy("http", &h, "localhost:7480");
        assert!(
            p.to_str()
                .unwrap()
                .starts_with("script-src http://127.0.0.1:7480/_clax/;")
        );
        h.insert(
            header::HOST,
            HeaderValue::from_static("a 'strict-dynamic' b"),
        );
        let p = snapshot_policy("http", &h, "localhost:7480");
        let p = p.to_str().unwrap();
        assert!(
            p.starts_with("script-src http://localhost:7480/_clax/;"),
            "{p}"
        );
        assert!(!p.contains("strict-dynamic"));
        h.insert(header::HOST, HeaderValue::from_static("x;script-src *"));
        assert!(
            !snapshot_policy("http", &h, "localhost:7480")
                .to_str()
                .unwrap()
                .contains('*')
        );
        assert!(
            snapshot_policy("http", &HeaderMap::new(), "localhost:7480")
                .to_str()
                .unwrap()
                .contains("http://localhost:7480/_clax/")
        );
    }
}
