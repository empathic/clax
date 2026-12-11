//! `GET /_clax/buy/return` on a local daemon: where the payment provider's
//! page sends the browser back to. The browser marks that page load as made
//! by another site, so the gate takes no owner session for it
//! ([`clax_http::local_trust::session_counts`]). This page needs none, as
//! every `/_clax/` path: it reads nothing, changes nothing, holds nothing of
//! anyone's, and goes on to Settings, Buy ClaxBot credits, a page load this
//! origin makes and the gate decides as any other. A hosted daemon answers
//! 404: its checkouts come back to the buy page itself.

use axum::extract::{RawQuery, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use clax_http::agent::DeniedToGrants;
use clax_http::error::ApiError;
use clax_http::local_trust::login_page_csp;
use clax_http::payments::CHECKOUT_ID_TEMPLATE;
use clax_http::state::AppState;

/// The path [`get`] answers at.
const PATH: &str = "/_clax/buy/return";

/// Settings, Buy ClaxBot credits.
const BUY: &str = "/settings/buy";

/// The addresses a checkout made on `base` comes back to, paid and left
/// without paying: [`get`]'s on a local daemon, the buy page on a hosted one.
pub fn addresses(base: &str, hosted: bool) -> (String, String) {
    let path = if hosted { BUY } else { PATH };
    let back = format!("{}{path}", base.trim_end_matches('/'));
    (
        format!("{back}?purchase={CHECKOUT_ID_TEMPLATE}"),
        format!("{back}?cancelled"),
    )
}

/// Whether `v` is a checkout's ID: `cs_`, then letters, digits and `_`, at
/// most 200 bytes in all.
fn checkout_id(v: &str) -> bool {
    v.len() <= 200
        && v.strip_prefix("cs_").is_some_and(|rest| {
            !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        })
}

/// Where the browser goes on to: the buy page, with the one checkout's ID
/// ([`checkout_id`]) or `cancelled` the address carried, and nothing else of
/// it. The buy page alone for neither, for both, or for more than one.
fn next(query: &str) -> String {
    let told: Vec<_> = url::form_urlencoded::parse(query.as_bytes())
        .filter(|(k, _)| k == "purchase" || k == "cancelled")
        .collect();
    match told.as_slice() {
        [(k, id)] if k == "purchase" && checkout_id(id) => format!("{BUY}?purchase={id}"),
        [(k, v)] if k == "cancelled" && v.is_empty() => format!("{BUY}?cancelled"),
        _ => BUY.to_string(),
    }
}

/// The page: its script replaces it with `next` ([`next`]'s, which needs
/// no escaping), a page load of this origin's own; its link is for where
/// scripts do not run. A redirect would not do: the browser would still mark
/// the load it leads to as made by the other site.
fn page(next: &str, nonce: &str) -> String {
    format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
         <title>Back to Clax</title>\
         <style>:root{{color-scheme:light dark}}\
         body{{font:16px/1.5 system-ui,sans-serif;margin:0;padding:2rem 16px;background:Canvas;color:CanvasText}}</style>\
         <script nonce=\"{nonce}\">location.replace(\"{next}\")</script>\
         </head><body><main><h1>Back to Clax</h1>\
         <p><a href=\"{next}\">Continue to Buy ClaxBot credits</a></p></main></body></html>"
    )
}

/// `GET /_clax/buy/return?purchase=<id>` or `?cancelled`: the page above, the
/// same for anyone. Needs no credential, sets no cookie, and is never cached
/// or framed. 404 on a hosted daemon.
pub async fn get(State(s): State<AppState>, _d: DeniedToGrants, RawQuery(q): RawQuery) -> Response {
    if s.hosted.is_some() {
        return ApiError::not_found().into_response();
    }
    let nonce = clax_core::secret::token("").expose().to_string();
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "text/html; charset=utf-8".to_string()),
            (header::CACHE_CONTROL, "no-store".to_string()),
            (header::REFERRER_POLICY, "no-referrer".to_string()),
            (header::X_FRAME_OPTIONS, "DENY".to_string()),
            (header::CONTENT_SECURITY_POLICY, login_page_csp(&nonce)),
        ],
        page(&next(q.as_deref().unwrap_or("")), &nonce),
    )
        .into_response()
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::{addresses, next, page};

    #[test]
    fn a_local_checkout_comes_back_by_way_of_this_page_and_a_hosted_one_does_not() {
        assert_eq!(
            addresses("http://localhost:7480/", false),
            (
                "http://localhost:7480/_clax/buy/return?purchase={CHECKOUT_SESSION_ID}".into(),
                "http://localhost:7480/_clax/buy/return?cancelled".into()
            )
        );
        assert_eq!(
            addresses("https://clax.example", true),
            (
                "https://clax.example/settings/buy?purchase={CHECKOUT_SESSION_ID}".into(),
                "https://clax.example/settings/buy?cancelled".into()
            )
        );
    }

    #[test]
    fn it_goes_on_to_the_buy_page_alone() {
        for (q, want) in [
            ("purchase=cs_test_a1", "/settings/buy?purchase=cs_test_a1"),
            (
                "x=1&purchase=cs_1&next=//e.example",
                "/settings/buy?purchase=cs_1",
            ),
            ("cancelled", "/settings/buy?cancelled"),
            ("cancelled=", "/settings/buy?cancelled"),
            // Missing.
            ("", "/settings/buy"),
            ("purchase=", "/settings/buy"),
            ("purchase=cs_", "/settings/buy"),
            // Foreign.
            ("next=https://e.example/", "/settings/buy"),
            ("purchase=https://e.example/", "/settings/buy"),
            ("purchase=//e.example", "/settings/buy"),
            ("purchase=pi_123", "/settings/buy"),
            ("purchase={CHECKOUT_SESSION_ID}", "/settings/buy"),
            // Bad.
            ("purchase=cs_%22%29%3Balert(1)", "/settings/buy"),
            ("purchase=cs_%3C%2Fscript%3E", "/settings/buy"),
            ("purchase=cs_1%26x=2", "/settings/buy"),
            ("purchase=cs_%C3%A9", "/settings/buy"),
            ("cancelled=cs_1", "/settings/buy"),
            // Repeated, or both.
            ("purchase=cs_1&purchase=cs_1", "/settings/buy"),
            ("purchase=cs_1&purchase=cs_2", "/settings/buy"),
            ("cancelled&cancelled", "/settings/buy"),
            ("purchase=cs_1&cancelled", "/settings/buy"),
        ] {
            assert_eq!(next(q), want, "{q}");
        }
        let long = |n: usize| format!("purchase=cs_{}", "a".repeat(n - 3));
        assert_ne!(next(&long(200)), "/settings/buy");
        assert_eq!(next(&long(201)), "/settings/buy");
    }

    #[test]
    fn its_script_and_its_link_name_the_same_page_under_a_heading() {
        let p = page("/settings/buy?purchase=cs_1", "n0nce");
        assert!(p.contains(
            "<script nonce=\"n0nce\">location.replace(\"/settings/buy?purchase=cs_1\")</script>"
        ));
        assert!(p.contains(
            "<h1>Back to Clax</h1><p><a href=\"/settings/buy?purchase=cs_1\">\
             Continue to Buy ClaxBot credits</a></p>"
        ));
    }
}
