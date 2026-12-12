//! The canonical origin (`[serve] canonical_origin`): a browser that opens
//! this daemon on a loopback name (`http://localhost:7480/a/<id>`) is sent
//! on to the same path on the origin the owner reaches it by from other
//! devices. Only a page navigation is sent; the CLI, the MCP server, hooks,
//! the extension and probes keep talking to the loopback address.

use crate::state::AppState;
use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::Response;

/// Whether `host` (a `Host` header) is a loopback name with an optional
/// port: `localhost`, `127.0.0.1` or `[::1]`. A site host
/// (`<id>.localhost`) is not one.
fn loopback_host(host: &str) -> bool {
    let name = match host.rsplit_once(':') {
        Some((name, port)) if !name.ends_with(':') && port.bytes().all(|b| b.is_ascii_digit()) => {
            name
        }
        _ => host,
    };
    name.eq_ignore_ascii_case("localhost") || name == "127.0.0.1" || name == "[::1]"
}

/// Whether `uri` is a passkey confirmation link: `/inbox` with a `confirm`
/// query parameter ([`crate::confirm::confirm_url`]). Its passkey's relying
/// party is the loopback name it was minted on, so it must open there.
fn passkey_confirmation(path: &str, uri: &str) -> bool {
    if path != "/inbox" {
        return false;
    }
    let query = uri
        .split('#')
        .next()
        .unwrap_or(uri)
        .split_once('?')
        .map_or("", |(_, q)| q);
    query
        .split('&')
        .any(|pair| pair.split('=').next() == Some("confirm"))
}

fn header_is(headers: &HeaderMap, name: &str, want: &str) -> bool {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case(want))
}

/// Where a request goes on `canonical` (an origin without a trailing
/// slash, as [`clax_core::config::HomeConfig::serve_canonical_origin`]
/// gives it), or `None` when it stays here. It goes when it is a browser
/// opening a page (`GET` or `HEAD` with `Sec-Fetch-Mode: navigate` and
/// `Sec-Fetch-Dest: document`, no `Upgrade`) on a loopback `Host`, for a
/// path that is not one of the sign-in and discovery paths
/// ([`crate::local_trust::open_to_anyone`]: a login link's code is for this
/// machine's origin), a passkey confirmation link (`/inbox?confirm=…`: its
/// passkey belongs to this origin) or the API. A request that arrived on any other
/// host, the canonical one through a proxy among them, stays.
#[must_use]
pub fn target(canonical: &str, method: &Method, headers: &HeaderMap, uri: &str) -> Option<String> {
    if !matches!(*method, Method::GET | Method::HEAD)
        || !header_is(headers, "sec-fetch-mode", "navigate")
        || !header_is(headers, "sec-fetch-dest", "document")
        || headers.contains_key(header::UPGRADE)
    {
        return None;
    }
    let host = headers.get(header::HOST)?.to_str().ok()?;
    if !loopback_host(host) {
        return None;
    }
    let path = uri.split(['?', '#']).next().unwrap_or(uri);
    if !path.starts_with('/')
        || path.starts_with("//")
        || path == "/api"
        || path.starts_with("/api/")
        || crate::local_trust::open_to_anyone(path)
        || passkey_confirmation(path, uri)
    {
        return None;
    }
    Some(format!("{canonical}{uri}"))
}

/// Before every layer of a local daemon with a canonical origin
/// ([`AppState::canonical_origin`]): a page navigation on a loopback name
/// is answered `307` to [`target`], never cached. Everything else passes.
pub async fn layer(State(s): State<AppState>, req: Request<Body>, next: Next) -> Response {
    let to = s.canonical_origin.as_deref().and_then(|c| {
        let uri = req.uri().path_and_query().map_or("/", |p| p.as_str());
        target(c, req.method(), req.headers(), uri)
    });
    match to {
        Some(to) => Response::builder()
            .status(StatusCode::TEMPORARY_REDIRECT)
            .header(header::LOCATION, to)
            .header(header::CACHE_CONTROL, "no-store")
            .body(Body::empty())
            .unwrap_or_default(),
        None => next.run(req).await,
    }
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;

    const C: &str = "https://clax.example";

    fn nav(host: &str) -> HeaderMap {
        let mut h = HeaderMap::new();
        h.insert(header::HOST, host.parse().unwrap());
        h.insert("sec-fetch-mode", "navigate".parse().unwrap());
        h.insert("sec-fetch-dest", "document".parse().unwrap());
        h
    }

    #[test]
    fn a_page_navigation_on_a_loopback_name_keeps_its_path_and_query() {
        for host in [
            "localhost:7480",
            "localhost",
            "127.0.0.1:7480",
            "[::1]:7480",
            "LocalHost:1",
        ] {
            assert_eq!(
                target(C, &Method::GET, &nav(host), "/a/abc?x=1&y=%2F").as_deref(),
                Some("https://clax.example/a/abc?x=1&y=%2F"),
                "{host}"
            );
        }
        assert_eq!(
            target(C, &Method::HEAD, &nav("localhost:7480"), "/").as_deref(),
            Some("https://clax.example/")
        );
    }

    #[test]
    fn nothing_but_a_get_navigation_is_sent() {
        let h = nav("localhost:7480");
        assert_eq!(target(C, &Method::POST, &h, "/a/abc"), None);
        assert_eq!(target(C, &Method::PUT, &h, "/a/abc"), None);
        // A fetch, an image, a frame, a script client with no fetch metadata.
        for (k, v) in [("sec-fetch-mode", "cors"), ("sec-fetch-dest", "iframe")] {
            let mut h = nav("localhost:7480");
            h.insert(k, v.parse().unwrap());
            assert_eq!(target(C, &Method::GET, &h, "/a/abc"), None, "{k}={v}");
        }
        for k in ["sec-fetch-mode", "sec-fetch-dest"] {
            let mut h = nav("localhost:7480");
            h.remove(k);
            assert_eq!(target(C, &Method::GET, &h, "/a/abc"), None, "no {k}");
        }
        let mut h = nav("localhost:7480");
        h.insert(header::UPGRADE, "websocket".parse().unwrap());
        assert_eq!(target(C, &Method::GET, &h, "/a/abc"), None);
        let mut h = nav("localhost:7480");
        h.insert(header::ACCEPT, "application/json".parse().unwrap());
        h.remove("sec-fetch-mode");
        assert_eq!(target(C, &Method::GET, &h, "/a/abc"), None);
    }

    #[test]
    fn other_hosts_stay_so_the_canonical_one_never_loops() {
        for host in [
            "clax.example",
            "clax.example:443",
            "abcdefghijkl.localhost:7480",
            "localhost.evil.example",
            "127.0.0.1.evil.example",
            "192.168.1.5:7480",
        ] {
            assert_eq!(
                target(C, &Method::GET, &nav(host), "/a/abc"),
                None,
                "{host}"
            );
        }
        let mut h = nav("localhost:7480");
        h.remove(header::HOST);
        assert_eq!(target(C, &Method::GET, &h, "/a/abc"), None);
    }

    #[test]
    fn sign_in_discovery_and_api_paths_stay_on_the_loopback_name() {
        let h = nav("localhost:7480");
        for uri in [
            "/login?code=cxi_x&next=/",
            "/connect/b/abc",
            "/join/abc",
            "/healthz",
            "/.well-known/clax",
            "/api/list",
            "/api",
            "//evil.example/a",
        ] {
            assert_eq!(target(C, &Method::GET, &h, uri), None, "{uri}");
        }
    }

    #[test]
    fn a_passkey_confirmation_link_stays_on_the_loopback_name() {
        let h = nav("localhost:7480");
        for uri in [
            "/inbox?confirm=cf_ab12",
            "/inbox?x=1&confirm=cf_ab12",
            "/inbox?confirm=cf_ab12#card",
            "/inbox?confirm",
        ] {
            assert_eq!(target(C, &Method::GET, &h, uri), None, "{uri}");
        }
        assert_eq!(
            target(
                C,
                &Method::GET,
                &h,
                &crate::confirm::confirm_url("", "cf_ab12")
            ),
            None
        );
    }

    #[test]
    fn the_inbox_without_a_confirmation_is_still_sent() {
        let h = nav("localhost:7480");
        for uri in [
            "/inbox",
            "/inbox?",
            "/inbox?confirmed=1",
            "/inbox?x=confirm",
            "/inbox#confirm=cf_ab12",
            "/inboxes?confirm=cf_ab12",
            "/a/abc?confirm=cf_ab12",
        ] {
            assert_eq!(
                target(C, &Method::GET, &h, uri).as_deref(),
                Some(format!("{C}{uri}").as_str()),
                "{uri}"
            );
        }
    }
}
