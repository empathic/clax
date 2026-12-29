//! What more than one of the integration test modules uses: in every test
//! target (`bazel/cargo.bzl`).
#![allow(
    dead_code,
    unused_imports,
    reason = "a test target holds some of the modules that use it"
)]

use clax_http::state::AppState;
use serde_json::Value;
use tower::ServiceExt;

pub(crate) use crate::core_start::cfg;

/// A browser on this machine, asking a router in process: the owner's,
/// signed in, or one signed in as nobody.
#[derive(Clone)]
pub(crate) struct Browser {
    router: axum::Router,
    /// The session's cookie and its proof.
    session: Option<(String, String)>,
}

/// A request's `Sec-Fetch-Site` and whether it loads a page.
const SAME: &str = "same-origin";

impl Browser {
    /// Signed in as the owner of `state`.
    pub(crate) fn owner(state: &AppState) -> Browser {
        let opened = state.owner_sessions.open(&state.store).unwrap();
        Browser {
            router: clax_server::router::build_router(state.clone()),
            session: Some((
                opened.cookie.expose().to_string(),
                opened.proof.expose().to_string(),
            )),
        }
    }

    /// The same, signed in as nobody.
    pub(crate) fn signed_out(&self) -> Browser {
        Browser {
            session: None,
            ..self.clone()
        }
    }

    async fn send(
        &self,
        req: axum::http::request::Builder,
        body: String,
    ) -> (axum::http::StatusCode, String) {
        let mut req = req.header("host", "localhost:7481");
        if let Some((cookie, _)) = &self.session {
            let name = clax_http::identity::owner_cookie_name("localhost:7481");
            req = req.header("cookie", format!("{name}={cookie}"));
        }
        let req = req
            .extension(axum::extract::ConnectInfo(clax_http::auth::Conn {
                peer: std::net::SocketAddr::from(([127, 0, 0, 1], 40000)),
                local: std::net::SocketAddr::from(([127, 0, 0, 1], 7481)),
            }))
            .body(axum::body::Body::from(body))
            .unwrap();
        let res = self.router.clone().oneshot(req).await.unwrap();
        let status = res.status();
        let body = axum::body::to_bytes(res.into_body(), usize::MAX)
            .await
            .unwrap();
        (status, String::from_utf8(body.to_vec()).unwrap())
    }

    /// Asks the API: the status and the JSON answered.
    pub(crate) async fn api(&self, method: &str, path: &str, body: Option<Value>) -> (u16, Value) {
        let mut req = axum::http::Request::builder()
            .method(method)
            .uri(path)
            .header("origin", "http://localhost:7481")
            .header("sec-fetch-site", SAME);
        if let Some((_, proof)) = &self.session {
            req = req.header("x-clax-owner-proof", proof);
        }
        if body.is_some() {
            req = req.header("content-type", "application/json");
        }
        let body = body.map_or(String::new(), |b| b.to_string());
        let (status, text) = self.send(req, body).await;
        let v = serde_json::from_str(&text).unwrap_or(Value::Null);
        (status.as_u16(), v)
    }

    /// Loads the page at `path`, as a link on `site` does.
    pub(crate) async fn load(&self, path: &str, site: &str) -> (u16, String) {
        let req = axum::http::Request::get(path)
            .header("accept", "text/html")
            .header("sec-fetch-site", site)
            .header("sec-fetch-mode", "navigate")
            .header("sec-fetch-dest", "document");
        let (status, text) = self.send(req, String::new()).await;
        (status.as_u16(), text)
    }

    /// A provider's signed call, which holds no session.
    pub(crate) async fn hook(&self, path: &str, signature: &str, body: &str) -> (u16, Value) {
        let req = axum::http::Request::post(path).header("stripe-signature", signature);
        let (status, text) = self.signed_out().send(req, body.to_string()).await;
        let v = serde_json::from_str(&text).unwrap_or(Value::Null);
        (status.as_u16(), v)
    }
}
