//! A fake AT Protocol network over HTTP on a loopback port, for driving
//! Bluesky sign-in ([`clax_http::connections::bluesky`]) end to end: one
//! server is the DNS-over-HTTPS API (`/dns-query`), the PLC directory
//! (`/plc/<did>`), the PDS of every account, its authorization server
//! (metadata, PAR, the authorize page, the token endpoint) and the AppView
//! (`/xrpc/app.bsky.actor.getProfile`). Its issuer is its origin.
//!
//! The authorize page approves at once: it signs in the account the
//! pushed request's `login_hint` names (a handle or a DID), else
//! [`FakeAtproto::sign_in_as`]'s, and redirects to the request's
//! `redirect_uri` with `code`, `state` and `iss`. The token endpoint
//! checks the code, PKCE, the redirect URI and the client ID, and that a
//! DPoP proof came; it answers DPoP-bound tokens naming the account as
//! `sub`, with a `DPoP-Nonce` on every answer. The daemon reaches it only
//! through the connection [`FakeAtproto::bluesky`] builds, whose resolver
//! may reach `http` and loopback hosts, which no configuration sets.

use axum::extract::{Form, Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

type Params = HashMap<String, String>;

#[derive(Default)]
struct World {
    /// Handle → DID.
    handles: HashMap<String, String>,
    /// DID → (handle, display name).
    accounts: HashMap<String, (String, Option<String>)>,
    /// `request_uri` → the pushed request's form.
    pars: HashMap<String, Params>,
    /// Code → the pushed request's form and the account it signs in.
    codes: HashMap<String, (Params, String)>,
    /// The account an authorization without a hint signs in.
    default: Option<String>,
    issued: usize,
    /// Requests to the token endpoint, answered or refused.
    token_requests: usize,
}

/// The fake network (see the module docs). Serves until dropped with the
/// test's runtime.
#[derive(Clone)]
pub struct FakeAtproto {
    /// Its origin, `http://127.0.0.1:<port>`: every service's base and
    /// the authorization server's issuer.
    pub base: String,
    world: Arc<Mutex<World>>,
}

#[derive(Clone)]
struct Fake {
    base: String,
    world: Arc<Mutex<World>>,
}

impl FakeAtproto {
    /// The network, serving on a fresh loopback port.
    pub async fn start() -> FakeAtproto {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let world = Arc::new(Mutex::new(World::default()));
        let app = axum::Router::new()
            .route("/dns-query", get(dns))
            .route("/plc/{did}", get(plc))
            .route("/.well-known/oauth-protected-resource", get(protected))
            .route("/.well-known/oauth-authorization-server", get(metadata))
            .route("/oauth/par", post(par))
            .route("/oauth/authorize", get(authorize))
            .route("/oauth/token", post(token))
            .route("/xrpc/app.bsky.actor.getProfile", get(profile))
            .with_state(Fake {
                base: base.clone(),
                world: world.clone(),
            });
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        FakeAtproto { base, world }
    }

    /// Adds the account `did` (a `did:plc`) with `handle` (under `.test`,
    /// which only an insecure resolver takes) and display name `name`.
    pub fn account(&self, did: &str, handle: &str, name: Option<&str>) {
        let mut w = self.world.lock().unwrap();
        w.handles.insert(handle.to_string(), did.to_string());
        w.accounts.insert(
            did.to_string(),
            (handle.to_string(), name.map(str::to_string)),
        );
    }

    /// Has an authorization without a `login_hint` sign in `did`.
    pub fn sign_in_as(&self, did: &str) {
        self.world.lock().unwrap().default = Some(did.to_string());
    }

    /// How many requests reached the token endpoint, answered or refused.
    pub fn token_requests(&self) -> usize {
        self.world.lock().unwrap().token_requests
    }

    /// The connection `bluesky` signing in through this network: its
    /// services as the resolver's bases, `allow_insecure` (no
    /// configuration file or Worker variable sets it), over reqwest
    /// without redirects (the daemon's transport reaches only `https` and
    /// public addresses, which this network is not). Register it with
    /// [`clax_http::hosted::Hosted::with_connection`].
    pub fn bluesky(&self) -> clax_http::connections::bluesky::Bluesky {
        use clax_http::atproto::{Atproto, Config, ReqwestFetch};
        let config = Config {
            dns_base: format!("{}/dns-query", self.base),
            plc_base: format!("{}/plc", self.base),
            appview_base: self.base.clone(),
            entryway: self.base.clone(),
            allow_insecure: true,
            ..Config::default()
        };
        clax_http::connections::bluesky::Bluesky::new(Atproto::new(
            config,
            Arc::new(ReqwestFetch::default()),
        ))
    }
}

fn nonce(r: impl IntoResponse) -> Response {
    let mut r = r.into_response();
    r.headers_mut()
        .insert("dpop-nonce", header::HeaderValue::from_static("fake-nonce"));
    r
}

fn oauth_error(error: &str) -> Response {
    nonce((StatusCode::BAD_REQUEST, axum::Json(json!({"error": error}))))
}

/// Whether `headers` carry something shaped as a DPoP proof (a compact
/// JWS).
fn has_proof(headers: &HeaderMap) -> bool {
    headers
        .get("dpop")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|p| p.split('.').count() == 3)
}

async fn dns(State(f): State<Fake>, Query(q): Query<Params>) -> axum::Json<Value> {
    let name = q.get("name").cloned().unwrap_or_default();
    let w = f.world.lock().unwrap();
    match name
        .strip_prefix("_atproto.")
        .and_then(|h| w.handles.get(h))
    {
        Some(did) => axum::Json(json!({
            "Status": 0,
            "Answer": [{"name": name, "type": 16, "TTL": 300, "data": format!("\"did={did}\"")}],
        })),
        None => axum::Json(json!({"Status": 3})),
    }
}

async fn plc(State(f): State<Fake>, Path(did): Path<String>) -> Response {
    let w = f.world.lock().unwrap();
    match w.accounts.get(&did) {
        Some((handle, _)) => axum::Json(json!({
            "id": did,
            "alsoKnownAs": [format!("at://{handle}")],
            "service": [{"id": "#atproto_pds", "type": "AtprotoPersonalDataServer", "serviceEndpoint": f.base}],
        }))
        .into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn protected(State(f): State<Fake>) -> axum::Json<Value> {
    axum::Json(json!({"resource": f.base, "authorization_servers": [f.base]}))
}

async fn metadata(State(f): State<Fake>) -> axum::Json<Value> {
    let b = &f.base;
    axum::Json(json!({
        "issuer": b,
        "authorization_endpoint": format!("{b}/oauth/authorize"),
        "token_endpoint": format!("{b}/oauth/token"),
        "pushed_authorization_request_endpoint": format!("{b}/oauth/par"),
        "require_pushed_authorization_requests": true,
        "authorization_response_iss_parameter_supported": true,
        "client_id_metadata_document_supported": true,
        "dpop_signing_alg_values_supported": ["ES256"],
        "code_challenge_methods_supported": ["S256"],
        "response_types_supported": ["code"],
        "grant_types_supported": ["authorization_code"],
        "scopes_supported": ["atproto"],
        "token_endpoint_auth_methods_supported": ["none"],
    }))
}

async fn par(State(f): State<Fake>, headers: HeaderMap, Form(form): Form<Params>) -> Response {
    if !has_proof(&headers) {
        return oauth_error("invalid_dpop_proof");
    }
    let g = |k: &str| form.get(k).map(String::as_str).unwrap_or_default();
    let ok = g("response_type") == "code"
        && g("code_challenge_method") == "S256"
        && g("scope") == "atproto"
        && !g("state").is_empty()
        && !g("code_challenge").is_empty()
        && !g("client_id").is_empty()
        && !g("redirect_uri").is_empty();
    if !ok {
        return oauth_error("invalid_request");
    }
    let mut w = f.world.lock().unwrap();
    w.issued += 1;
    let uri = format!("urn:ietf:params:oauth:request_uri:req-{}", w.issued);
    w.pars.insert(uri.clone(), form);
    nonce((
        StatusCode::CREATED,
        axum::Json(json!({"request_uri": uri, "expires_in": 60})),
    ))
}

async fn authorize(State(f): State<Fake>, Query(q): Query<Params>) -> Response {
    let mut w = f.world.lock().unwrap();
    let Some(form) = q.get("request_uri").and_then(|u| w.pars.remove(u)) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    if q.get("client_id") != form.get("client_id") {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let hint = form.get("login_hint").cloned();
    let did = match hint {
        Some(h) if h.starts_with("did:") => Some(h),
        Some(h) => w.handles.get(&h).cloned(),
        None => w.default.clone(),
    };
    let Some(did) = did else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    w.issued += 1;
    let code = format!("code-{}", w.issued);
    let mut to = reqwest::Url::parse(&form["redirect_uri"]).unwrap();
    to.query_pairs_mut()
        .append_pair("code", &code)
        .append_pair("state", &form["state"])
        .append_pair("iss", &f.base);
    w.codes.insert(code, (form, did));
    (StatusCode::SEE_OTHER, [(header::LOCATION, to.to_string())]).into_response()
}

async fn token(State(f): State<Fake>, headers: HeaderMap, Form(form): Form<Params>) -> Response {
    f.world.lock().unwrap().token_requests += 1;
    if !has_proof(&headers) {
        return oauth_error("invalid_dpop_proof");
    }
    let g = |k: &str| form.get(k).map(String::as_str).unwrap_or_default();
    let Some((par, did)) = f.world.lock().unwrap().codes.remove(g("code")) else {
        return oauth_error("invalid_grant");
    };
    let p = |k: &str| par.get(k).map(String::as_str).unwrap_or_default();
    let challenge = clax_core::secret::base64url(&Sha256::digest(g("code_verifier").as_bytes()));
    if g("grant_type") != "authorization_code"
        || challenge != p("code_challenge")
        || g("redirect_uri") != p("redirect_uri")
        || g("client_id") != p("client_id")
    {
        return oauth_error("invalid_grant");
    }
    nonce(axum::Json(json!({
        "access_token": "fake-access-token",
        "token_type": "DPoP",
        "scope": "atproto",
        "expires_in": 3600,
        "sub": did,
    })))
}

async fn profile(State(f): State<Fake>, Query(q): Query<Params>) -> Response {
    let actor = q.get("actor").cloned().unwrap_or_default();
    let w = f.world.lock().unwrap();
    match w.accounts.get(&actor) {
        Some((handle, name)) => {
            axum::Json(json!({"did": actor, "handle": handle, "displayName": name})).into_response()
        }
        None => StatusCode::NOT_FOUND.into_response(),
    }
}
