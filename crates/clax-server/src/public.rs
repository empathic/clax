//! Publishing a local artifact to a public Clax (a hosted daemon or the
//! Worker): the remote's client, its device sign-in, and the push.
//!
//! A local daemon signs in to a remote by device code
//! ([`start_sign_in`], [`poll_sign_in`]): the remote hands it a user code
//! and an approval page, a person signed in there approves this machine,
//! and the next poll receives an agent token of theirs, which the store
//! keeps ([`clax_store::remotes`]). Every later request to the remote
//! carries that token, as any agent of theirs would, through the remote's
//! REST API.
//!
//! A push ([`push`]) publishes each local version the remote has not had,
//! in order, with its label, note and files (a path the version dropped is
//! removed there), under a remote session per local agent named as the
//! local agent is: the remote records its version's publisher as the
//! person and its agent under that name. A version the owner published by
//! hand (the CLI or the browser) goes under a session of the remote's
//! by-hand harness (`crate::routes::sessions::BY_HAND_HARNESS`), which the
//! remote records as the person's own publish, by no agent. The first push
//! creates the public artifact; the link remembers it, the last local
//! version pushed and the public version that push made. When the public
//! copy has moved since (someone published there), a push is refused
//! `remote_moved` rather than overwrite it: [`Mode::New`] pushes every
//! version as a new public artifact, and [`Mode::Fork`] forks the public
//! copy at the version this daemon last pushed and continues on the fork;
//! either moves the link. Comments on the public copy stay there.
//!
//! Every version is sent with an idempotency key (the local artifact, the
//! version and the public artifact it goes to, [`version_key`]), which the
//! remote keeps: a push whose answer was lost, sent again, is answered the
//! version it made, not refused as the public copy having moved.
//!
//! Assets: an asset of the artifact that a pushed version's text files
//! reference by an address this daemon gave it (`/_blob/<asset ID>` or
//! `/_clax/blob/<asset ID>`, alone or after an `http(s)://` origin) is uploaded to the public
//! artifact once, and those references are rewritten to the address the
//! remote gave it ([`rewrite_assets`]). Nothing else in a page changes;
//! an asset no pushed version references stays here. A public artifact
//! takes assets once it exists: a local version 1 cannot name its own
//! artifact's assets, so a new public artifact's first version has none
//! to rewrite; should one, it is made as it is, then published again
//! rewritten. Nothing here runs until a remote is added.

use axum::http::StatusCode;
use base64::Engine as _;
use clax_core::{ArtifactId, Secret};
use clax_http::error::ApiError;
use clax_http::state::AppState;
use clax_store::remotes::{PendingSignIn, Remote, RemoteLink, SignedInAs};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// The by-hand harness ([`crate::routes::sessions::BY_HAND_HARNESS`]).
const BY_HAND: &str = crate::routes::sessions::BY_HAND_HARNESS;

/// How long one request to a remote may take unless the client was given
/// a shorter deadline ([`Client::with_deadline`]): a push's version or
/// asset, a bundle, and the linked threads' sync, whose long polls wait
/// [`crate::linked::WAIT_S`] there. An agent's call waiting on a remote
/// takes [`clax_http::state::REMOTE_DEADLINE`] instead.
#[cfg(not(target_arch = "wasm32"))]
const REQUEST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(120);

/// How long a connection to a remote may take to open, within any
/// request's deadline: 5 s. A remote that drops the connection's packets
/// fails here rather than at the request's deadline; a reachable one,
/// even across an ocean, connects in well under a second.
#[cfg(not(target_arch = "wasm32"))]
const CONNECT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

/// How long a discovery request ([`Client::discovery`]) may take: an agent
/// waits on it to learn what a URL names.
#[cfg(not(target_arch = "wasm32"))]
const DISCOVERY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// How a push treats the public copy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Continue the linked public artifact (or create it on a first push);
    /// refused `remote_moved` when it moved.
    Update,
    /// Push every version as a new public artifact and link that one.
    New,
    /// Fork the public copy at the version last pushed and continue there.
    Fork,
    /// Publish local version `version` alone, its files as they are, as the
    /// linked public artifact's next version (or a new one's first, made
    /// with comments off); refused `remote_moved` when it moved, and
    /// `uses_assets` when a file names an asset's address here. The Clax
    /// app's publish (spec 2026-10-21-app-push-pull §5.3).
    App { version: u32 },
}

impl Mode {
    /// `update`, `new`, `fork`, or `app` with the local `version` it
    /// publishes.
    ///
    /// # Errors
    /// 400 `invalid_args` for anything else, `app` without a version, and
    /// a version with another mode.
    pub fn parse(s: Option<&str>, version: Option<u32>) -> Result<Mode, ApiError> {
        let mode = match s.unwrap_or("update") {
            "update" => Mode::Update,
            "new" => Mode::New,
            "fork" => Mode::Fork,
            "app" => match version {
                Some(v) => return Ok(Mode::App { version: v }),
                None => {
                    return Err(ApiError::bad_request(
                        "invalid_args",
                        "mode app names the local version it publishes",
                    ));
                }
            },
            _ => {
                return Err(ApiError::bad_request(
                    "invalid_args",
                    "mode is update, new, fork or app",
                ));
            }
        };
        if version.is_some() {
            return Err(ApiError::bad_request(
                "invalid_args",
                "version is mode app's",
            ));
        }
        Ok(mode)
    }
}

/// The remote's origin as `clax remote add` takes it: an `https` origin,
/// or `http` on localhost for development.
///
/// # Errors
/// 400 `invalid_args` otherwise.
pub fn origin_of(raw: &str) -> Result<String, ApiError> {
    let raw = raw.trim();
    let with_scheme = with_scheme(raw);
    clax_core::config::hosted_origin(with_scheme.trim_end_matches('/')).ok_or_else(|| {
        ApiError::bad_request(
            "invalid_args",
            format!("'{raw}' is not a public Clax: give its https:// origin"),
        )
    })
}

/// `raw` (trimmed) with `https://` before it when it names no scheme, as
/// an origin or URL a person or an agent typed is read.
pub fn with_scheme(raw: &str) -> String {
    if raw.contains("://") {
        raw.to_string()
    } else {
        format!("https://{raw}")
    }
}

/// A remote's default name: its origin's host (and port).
pub fn default_name(origin: &str) -> String {
    origin
        .split_once("://")
        .map(|(_, h)| h.to_string())
        .unwrap_or_else(|| origin.to_string())
}

/// What this machine calls itself on a remote's approval page: its host
/// name, as `clax connect` names it.
pub fn machine_name() -> String {
    #[cfg(unix)]
    let host = nix::unistd::gethostname()
        .ok()
        .and_then(|h| h.into_string().ok())
        .map(|h| h.trim_end_matches(".local").to_string())
        .filter(|h| !h.is_empty());
    #[cfg(not(unix))]
    let host: Option<String> = None;
    match host {
        Some(h) => format!("Clax on {h}"),
        None => "Clax on this machine".to_string(),
    }
}

/// The agent name the owner's own versions (published from the CLI or the
/// browser, by no agent) carry on a remote: this machine's host name as an
/// agent name (`alex-laptop`), else `local`.
pub fn own_agent_name() -> String {
    #[cfg(unix)]
    let host = nix::unistd::gethostname()
        .ok()
        .and_then(|h| h.into_string().ok())
        .map(|h| h.trim_end_matches(".local").to_string());
    #[cfg(not(unix))]
    let host: Option<String> = None;
    host.and_then(|h| clax_core::names::sanitize(&h))
        .filter(|n| !clax_core::names::RESERVED.contains(&n.as_str()))
        .unwrap_or_else(|| "local".to_string())
}

/// A refusal or failure of a remote's, as this daemon answers it: 502
/// `remote_unreachable` when it could not be reached, 502
/// `remote_signed_out` when it refused the token itself
/// ([`RemoteFail::token_refused`]), else 502 `remote_refused` naming the
/// remote's own code and message (`remote_code`, `remote_status`). What
/// the failure changes here is [`note_failure`]'s.
#[derive(Debug)]
pub struct RemoteFail {
    pub origin: String,
    /// `None`: not reached.
    pub status: Option<u16>,
    pub code: String,
    pub message: String,
    pub body: Value,
}

impl From<RemoteFail> for ApiError {
    fn from(f: RemoteFail) -> ApiError {
        let mut e = match f.status {
            None => ApiError::new(
                StatusCode::BAD_GATEWAY,
                "remote_unreachable",
                format!("cannot reach {}: {}", f.origin, f.message),
            ),
            Some(_) if f.token_refused() => signed_out(&f.origin),
            Some(_) => ApiError::new(
                StatusCode::BAD_GATEWAY,
                "remote_refused",
                format!("{} refused: {}: {}", f.origin, f.code, f.message),
            ),
        };
        e.extra.insert("remote_code".into(), json!(f.code));
        if let Some(s) = f.status {
            e.extra.insert("remote_status".into(), json!(s));
        }
        e
    }
}

/// 502 `remote_signed_out`: the remote at `origin` refused this Clax's
/// token itself, now or before ([`note_failure`] marked it signed out).
pub fn signed_out(origin: &str) -> ApiError {
    ApiError::new(
        StatusCode::BAD_GATEWAY,
        "remote_signed_out",
        format!(
            "{origin} refused this Clax's agent token (revoked there?): remove the remote and add it again"
        ),
    )
}

impl RemoteFail {
    /// Whether the remote refused the token itself (401 `invalid_token`,
    /// `grant_revoked` or `token_expired`: revoked, expired or unknown
    /// there), rather than one request (a session proof or a replay).
    pub fn token_refused(&self) -> bool {
        self.status == Some(401)
            && matches!(
                self.code.as_str(),
                "invalid_token" | "grant_revoked" | "token_expired"
            )
    }
}

/// What failure `f` of a request to remote `r` changes here, whoever made
/// the request (an agent's read or write, a push, the Clax app's routes or
/// the linked threads' sync): a remote not reached has its discovery
/// answer forgotten; one that refused the token itself
/// ([`RemoteFail::token_refused`]) is marked `signed_out`, its token
/// forgotten, its discovery answer too, and its linked threads' sync
/// stops until a new sign-in connects it again.
pub async fn note_failure(s: &AppState, r: &Remote, f: &RemoteFail) {
    if f.status.is_none() {
        s.discovery.forget(&r.origin);
    } else if f.token_refused() {
        sign_out(s, r).await;
    }
}

/// Marks remote `r` signed out, as [`note_failure`] does for a refused
/// token.
pub(crate) async fn sign_out(s: &AppState, r: &Remote) {
    let id = r.id.clone();
    if let Err(e) = s.store_call(move |st| st.sign_out_remote(&id)).await {
        tracing::warn!(error = %e.message, "marking a remote signed out failed");
    }
    s.discovery.forget(&r.origin);
    s.linked.links_changed();
}

/// 502 `remote_too_old`: the public Clax at `origin` runs a release from
/// before what this Clax asks of it (`to`, such as "sign in the Clax
/// app"): it refused a field it does not know, or lacks a route.
pub fn too_old(origin: &str, to: &str) -> ApiError {
    ApiError::new(
        StatusCode::BAD_GATEWAY,
        "remote_too_old",
        format!("{origin} needs an update before it can {to}"),
    )
}

/// The headers of a remote's answer [`Client::forward`] passes on: its
/// type, and a bundle's name and own headers.
const FORWARDED_HEADERS: [&str; 4] = [
    "content-type",
    "content-disposition",
    "clax-bundle-version",
    "clax-bundle-lineage",
];

/// A remote's answer as [`Client::forward`] read it.
#[derive(Debug)]
pub struct Forwarded {
    pub status: u16,
    /// Those of [`FORWARDED_HEADERS`] it named.
    pub headers: Vec<(reqwest::header::HeaderName, String)>,
    pub body: Vec<u8>,
}

/// Error code and message for non-2xx HTTP `status` and parsed JSON body `v`.
/// Preserves structured remote error fields when present, and maps non-JSON
/// HTTP 413 responses (for example, from an edge proxy or cut-off body) to
/// `body_too_large` instead of a generic status error.
fn refusal_of_status(status: u16, v: &Value, fallback_code: &str) -> (String, String) {
    let code = match v["error"]["code"].as_str() {
        Some(c) => c.to_string(),
        None if status == 413 => "body_too_large".to_string(),
        None => fallback_code.to_string(),
    };
    let message = match v["error"]["message"].as_str() {
        Some(m) => m.to_string(),
        None if status == 413 => "the request body is too large (HTTP 413)".to_string(),
        None => format!("HTTP {status}"),
    };
    (code, message)
}

impl Forwarded {
    /// This answer of the remote at `origin` as a refusal: its status and
    /// the error code and message its JSON body names.
    pub fn refusal(&self, origin: &str) -> RemoteFail {
        let v = serde_json::from_slice::<Value>(&self.body).unwrap_or_default();
        let (code, message) = refusal_of_status(self.status, &v, "refused");
        RemoteFail {
            origin: origin.to_string(),
            status: Some(self.status),
            code,
            message,
            body: Value::Null,
        }
    }
}

/// Header [`crate::routes::artifacts::IDEMPOTENCY_HEADER`] names on the
/// wire.
const IDEMPOTENCY: &str = "idempotency-key";

/// The most bytes of a remote's answer this daemon reads.
pub(crate) const MAX_ANSWER_BYTES: usize = 4 * 1024 * 1024;

/// One remote's REST API, as an agent of its person (or, before sign-in,
/// as no one).
#[derive(Clone)]
pub struct Client {
    origin: String,
    http: reqwest::Client,
    token: Option<Secret>,
    /// The remote session requests speak for: its ID and secret.
    session: Option<(String, Secret)>,
    /// How long each request may take ([`REQUEST_TIMEOUT`] unless given,
    /// [`Client::with_deadline`]); not applied on wasm32, where the
    /// Worker's own limits apply.
    deadline: std::time::Duration,
}

/// The body of `res` while it is at most `max` bytes; `None` as soon as
/// it passes `max`, read no further (an answer that names no length, or a
/// wrong one, is cut there rather than held whole).
async fn read_capped(
    res: reqwest::Response,
    max: usize,
) -> Result<Option<Vec<u8>>, reqwest::Error> {
    use futures::StreamExt;
    let mut out = Vec::new();
    let mut body = res.bytes_stream();
    while let Some(chunk) = body.next().await {
        let chunk = chunk?;
        if out.len() + chunk.len() > max {
            return Ok(None);
        }
        out.extend_from_slice(&chunk);
    }
    Ok(Some(out))
}

/// `r` with deadline `d` (none on wasm32).
fn timeout(r: reqwest::RequestBuilder, d: std::time::Duration) -> reqwest::RequestBuilder {
    #[cfg(not(target_arch = "wasm32"))]
    {
        r.timeout(d)
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = d;
        r
    }
}

impl Client {
    /// A client of `origin`, holding `token` when signed in, its
    /// connections opened within [`CONNECT_TIMEOUT`] and each request
    /// given [`REQUEST_TIMEOUT`].
    pub fn new(origin: &str, token: Option<Secret>) -> Client {
        #[cfg(not(target_arch = "wasm32"))]
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(CONNECT_TIMEOUT)
            .build()
            .unwrap_or_default();
        #[cfg(target_arch = "wasm32")]
        let http = reqwest::Client::new();
        #[cfg(not(target_arch = "wasm32"))]
        let deadline = REQUEST_TIMEOUT;
        #[cfg(target_arch = "wasm32")]
        let deadline = std::time::Duration::ZERO;
        Client {
            origin: origin.to_string(),
            http,
            token,
            session: None,
            deadline,
        }
    }

    /// A client of `origin` for an agent's call that waits on it: each
    /// request given `s`'s [`AppState::remote_deadline`], so a remote that
    /// never answers fails as unreachable before the agent's own call to
    /// this daemon times out.
    pub fn for_agent(s: &AppState, origin: &str, token: Option<Secret>) -> Client {
        Client::new(origin, token).with_deadline(s.remote_deadline)
    }

    /// This client, each of its requests given `d` from now on.
    #[must_use]
    pub fn with_deadline(mut self, d: std::time::Duration) -> Client {
        self.deadline = d;
        self
    }

    /// `method` `path` with `body`, answered as JSON; a 2xx answer's body,
    /// else the remote's refusal.
    pub(crate) async fn call(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Value, RemoteFail> {
        self.send(method, path, |r| match body {
            Some(b) => r.json(b),
            None => r,
        })
        .await
    }

    /// `method` `path`, its body and headers set by `with`, as
    /// [`Client::call`] answers.
    pub(crate) async fn send(
        &self,
        method: reqwest::Method,
        path: &str,
        with: impl FnOnce(reqwest::RequestBuilder) -> reqwest::RequestBuilder,
    ) -> Result<Value, RemoteFail> {
        let mut r = self
            .http
            .request(method, format!("{}{path}", self.origin))
            .header("accept", "application/json");
        if let Some(t) = &self.token {
            r = r.bearer_auth(t.expose());
        }
        if let Some((sid, secret)) = &self.session {
            r = r
                .header("x-clax-session", sid)
                .header(clax_core::remote::SESSION_SECRET_HEADER, secret.expose());
        }
        // The deadline first, so that `with` may narrow it.
        r = with(timeout(r, self.deadline));
        let fail = |status, code: &str, message: String, body| RemoteFail {
            origin: self.origin.clone(),
            status,
            code: code.to_string(),
            message,
            body,
        };
        let res = r
            .send()
            .await
            .map_err(|e| fail(None, "unreachable", e.to_string(), Value::Null))?;
        let status = res.status().as_u16();
        let ok = (200..300).contains(&status);
        let too_large = || {
            fail(
                Some(status),
                "too_large",
                "the answer is too large".into(),
                Value::Null,
            )
        };
        if res
            .content_length()
            .is_some_and(|n| n > MAX_ANSWER_BYTES as u64)
        {
            if ok {
                return Err(too_large());
            }
            return Err(fail(
                None,
                "unreachable",
                "the answer is too large".into(),
                Value::Null,
            ));
        }
        // A success is its whole body, JSON (or empty): one cut off or not
        // JSON is refused rather than read as empty.
        let v: Value = match read_capped(res, MAX_ANSWER_BYTES).await {
            Ok(Some(bytes)) if bytes.iter().all(u8::is_ascii_whitespace) => Value::Null,
            Ok(Some(bytes)) => match serde_json::from_slice(&bytes) {
                Ok(v) => v,
                Err(_) if ok => {
                    return Err(fail(
                        Some(status),
                        "bad_answer",
                        "the answer is not JSON".into(),
                        Value::Null,
                    ));
                }
                Err(_) => Value::Null,
            },
            Ok(None) if ok => return Err(too_large()),
            Err(e) if ok => {
                return Err(fail(None, "unreachable", e.to_string(), Value::Null));
            }
            Ok(None) | Err(_) => Value::Null,
        };
        if ok {
            return Ok(v);
        }
        let (code, message) = refusal_of_status(status, &v, "error");
        Err(fail(Some(status), &code, message, v))
    }

    pub(crate) async fn post(&self, path: &str, body: &Value) -> Result<Value, RemoteFail> {
        self.call(reqwest::Method::POST, path, Some(body)).await
    }

    /// POST `body` to `path` with idempotency key `key`.
    pub(crate) async fn post_keyed(
        &self,
        path: &str,
        body: &Value,
        key: &str,
    ) -> Result<Value, RemoteFail> {
        self.send(reqwest::Method::POST, path, |r| {
            r.header(IDEMPOTENCY, key).json(body)
        })
        .await
    }

    /// Uploads `bytes` (of `content_type`) as an asset of public artifact
    /// `aid`: the address the remote serves it at.
    async fn upload(
        &self,
        aid: &str,
        bytes: Vec<u8>,
        content_type: &str,
    ) -> Result<String, RemoteFail> {
        let bad = |message: &str, body| RemoteFail {
            origin: self.origin.clone(),
            status: Some(502),
            code: "bad_answer".into(),
            message: message.to_string(),
            body,
        };
        let part = reqwest::multipart::Part::bytes(bytes)
            .file_name("asset")
            .mime_str(content_type)
            .map_err(|_| bad("the asset's content type is not one", Value::Null))?;
        let form = reqwest::multipart::Form::new().part("file", part);
        let v = self
            .send(
                reqwest::Method::POST,
                &format!("/api/artifacts/{aid}/assets"),
                |r| r.multipart(form),
            )
            .await?;
        let url = v["url"].as_str().unwrap_or_default();
        let url = if url.starts_with('/') {
            format!("{}{url}", self.origin)
        } else {
            url.to_string()
        };
        if !(url.starts_with("https://") || url.starts_with("http://")) {
            return Err(bad("the asset upload answered no address", v));
        }
        Ok(url)
    }

    pub(crate) async fn get(&self, path: &str) -> Result<Value, RemoteFail> {
        self.call(reqwest::Method::GET, path, None).await
    }

    /// `GET /.well-known/clax` with no credential, within
    /// [`DISCOVERY_TIMEOUT`]: what this origin says it is
    /// ([`crate::resolve`]).
    pub(crate) async fn discovery(&self) -> Result<Value, RemoteFail> {
        self.send(reqwest::Method::GET, "/.well-known/clax", |r| {
            #[cfg(not(target_arch = "wasm32"))]
            {
                r.timeout(DISCOVERY_TIMEOUT)
            }
            #[cfg(target_arch = "wasm32")]
            {
                r
            }
        })
        .await
    }

    /// The address of `segs` at this remote, each segment percent-encoded
    /// (a `/`, `?`, `#` or `%` in one stays inside it), with `query`.
    fn url_of(&self, segs: &[&str], query: &[(&str, String)]) -> Result<url::Url, RemoteFail> {
        let bad = || RemoteFail {
            origin: self.origin.clone(),
            status: None,
            code: "unreachable".into(),
            message: "not an address of this remote".into(),
            body: Value::Null,
        };
        // The URL parser drops a `.` or `..` segment rather than encode it.
        if segs.iter().any(|s| s.is_empty() || *s == "." || *s == "..") {
            return Err(bad());
        }
        let mut u = url::Url::parse(&self.origin).map_err(|_| bad())?;
        u.path_segments_mut()
            .map_err(|_| bad())?
            .clear()
            .extend(segs);
        if !query.is_empty() {
            u.query_pairs_mut().extend_pairs(query);
        }
        Ok(u)
    }

    /// `method` `segs` (with `query`, `headers` and `body`) at this
    /// remote, with this client's token, whatever it answers: its status,
    /// its content type and a bundle's own headers, and its body, at most
    /// `max` bytes. Fails only when the remote is not reached
    /// (`unreachable`) or its successful answer passes `max` (`too_large`).
    pub(crate) async fn forward(
        &self,
        method: reqwest::Method,
        segs: &[&str],
        query: &[(&str, String)],
        headers: Vec<(&'static str, String)>,
        body: Option<Vec<u8>>,
        max: usize,
    ) -> Result<Forwarded, RemoteFail> {
        self.forward_with(method, segs, query, headers, max, |r| match body {
            Some(b) => r.body(b),
            None => r,
        })
        .await
    }

    /// POST multipart `form` to `segs` at this remote, answered as
    /// [`Client::forward`] answers.
    pub(crate) async fn forward_form(
        &self,
        segs: &[&str],
        form: reqwest::multipart::Form,
        max: usize,
    ) -> Result<Forwarded, RemoteFail> {
        self.forward_with(reqwest::Method::POST, segs, &[], Vec::new(), max, |r| {
            r.multipart(form)
        })
        .await
    }

    async fn forward_with(
        &self,
        method: reqwest::Method,
        segs: &[&str],
        query: &[(&str, String)],
        headers: Vec<(&'static str, String)>,
        max: usize,
        body: impl FnOnce(reqwest::RequestBuilder) -> reqwest::RequestBuilder,
    ) -> Result<Forwarded, RemoteFail> {
        let url = self.url_of(segs, query)?;
        let mut r = self.http.request(method, url);
        if let Some(t) = &self.token {
            r = r.bearer_auth(t.expose());
        }
        if let Some((sid, secret)) = &self.session {
            r = r
                .header("x-clax-session", sid)
                .header(clax_core::remote::SESSION_SECRET_HEADER, secret.expose());
        }
        for (k, v) in headers {
            r = r.header(k, v);
        }
        let r = body(r);
        let fail = |status, code: &str, message: String| RemoteFail {
            origin: self.origin.clone(),
            status,
            code: code.to_string(),
            message,
            body: Value::Null,
        };
        let res = timeout(r, self.deadline)
            .send()
            .await
            .map_err(|e| fail(None, "unreachable", e.to_string()))?;
        let status = res.status().as_u16();
        let ok = (200..300).contains(&status);
        // A refusal is read up to an answer's cap, whatever `max` is.
        let cap = if ok { max } else { max.min(MAX_ANSWER_BYTES) };
        let too_large = || {
            if ok {
                fail(Some(status), "too_large", "the answer is too large".into())
            } else {
                fail(None, "unreachable", "the answer is too large".into())
            }
        };
        if res.content_length().is_some_and(|n| n > cap as u64) {
            return Err(too_large());
        }
        let kept: Vec<(reqwest::header::HeaderName, String)> = FORWARDED_HEADERS
            .iter()
            .filter_map(|k| {
                res.headers()
                    .get(*k)
                    .and_then(|v| v.to_str().ok())
                    .map(|v| (reqwest::header::HeaderName::from_static(k), v.to_string()))
            })
            .collect();
        match read_capped(res, cap).await {
            Ok(Some(body)) => Ok(Forwarded {
                status,
                headers: kept,
                body,
            }),
            Ok(None) => Err(too_large()),
            Err(e) => Err(fail(None, "unreachable", e.to_string())),
        }
    }

    /// The session this client speaks for, if any: its ID and secret.
    pub(crate) fn session(&self) -> Option<&(String, Secret)> {
        self.session.as_ref()
    }

    /// The bytes `GET path` answers, at most `max` of them, with the
    /// answer's content type; else the remote's refusal.
    pub(crate) async fn get_bytes(
        &self,
        path: &str,
        max: usize,
    ) -> Result<(Vec<u8>, String), RemoteFail> {
        let mut r = self.http.get(format!("{}{path}", self.origin));
        if let Some(t) = &self.token {
            r = r.bearer_auth(t.expose());
        }
        let fail = |status, code: &str, message: String| RemoteFail {
            origin: self.origin.clone(),
            status,
            code: code.to_string(),
            message,
            body: Value::Null,
        };
        let res = timeout(r, self.deadline)
            .send()
            .await
            .map_err(|e| fail(None, "unreachable", e.to_string()))?;
        let status = res.status().as_u16();
        if !(200..300).contains(&status) {
            let v = if res
                .content_length()
                .is_none_or(|n| n <= MAX_ANSWER_BYTES as u64)
            {
                read_capped(res, MAX_ANSWER_BYTES)
                    .await
                    .ok()
                    .flatten()
                    .and_then(|b| serde_json::from_slice(&b).ok())
                    .unwrap_or(Value::Null)
            } else {
                Value::Null
            };
            let (code, message) = refusal_of_status(status, &v, "error");
            return Err(fail(Some(status), &code, message));
        }
        if res.content_length().is_some_and(|n| n > max as u64) {
            return Err(fail(
                Some(status),
                "too_large",
                "the answer is too large".into(),
            ));
        }
        let ct = res
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .to_string();
        match read_capped(res, max).await {
            Ok(Some(bytes)) => Ok((bytes, ct)),
            Ok(None) => Err(fail(
                Some(status),
                "too_large",
                "the answer is too large".into(),
            )),
            Err(e) => Err(fail(None, "unreachable", e.to_string())),
        }
    }

    /// POSTs multipart `form` to `path` with idempotency key `key`.
    pub(crate) async fn post_form_keyed(
        &self,
        path: &str,
        form: reqwest::multipart::Form,
        key: &str,
    ) -> Result<Value, RemoteFail> {
        self.send(reqwest::Method::POST, path, |r| {
            r.header(IDEMPOTENCY, key).multipart(form)
        })
        .await
    }

    /// Registers a remote session for the local agent `name` of `harness`
    /// and speaks for it from then on. The name is the agent's on the
    /// remote's versions; one the remote refuses (taken there) leaves the
    /// session the remote's own name. The by-hand harness, which a public
    /// Clax older than it refuses, falls back to `claude` there.
    pub(crate) async fn session_for(
        &mut self,
        harness: &str,
        name: &str,
    ) -> Result<(), RemoteFail> {
        self.end_session().await;
        let v = match self
            .post("/api/sessions", &json!({"harness": harness, "cwd": ""}))
            .await
        {
            Err(f) if harness == BY_HAND && f.status == Some(400) && f.code == "invalid_args" => {
                self.post("/api/sessions", &json!({"harness": "claude", "cwd": ""}))
                    .await?
            }
            v => v?,
        };
        // A session answered without its ID or secret is not one to speak
        // for: refused, rather than kept empty.
        let (Some(sid), Some(secret)) = (
            v["session"]["id"].as_str().filter(|x| !x.is_empty()),
            v["session_secret"].as_str().filter(|x| !x.is_empty()),
        ) else {
            return Err(RemoteFail {
                origin: self.origin.clone(),
                status: Some(502),
                code: "bad_answer".into(),
                message: "the remote's new session names no ID or secret".into(),
                body: v,
            });
        };
        let sid = sid.to_string();
        self.session = Some((sid.clone(), Secret::new(secret.to_string())));
        let _ = self
            .call(
                reqwest::Method::PATCH,
                &format!("/api/sessions/{sid}"),
                Some(&json!({"name": name})),
            )
            .await;
        Ok(())
    }

    /// Speaks in remote session `sid` (its secret `secret`) from now on:
    /// one another client registered, which ends it.
    pub(crate) fn speak_in(&mut self, sid: String, secret: Secret) {
        self.session = Some((sid, secret));
    }

    /// Speaks for the owner by hand from now on: a remote session of the
    /// by-hand harness, named for this machine ([`own_agent_name`]), as a
    /// change the person makes themselves.
    pub(crate) async fn by_hand(&mut self) -> Result<(), RemoteFail> {
        self.session_for(BY_HAND, &own_agent_name()).await
    }

    /// Ends the remote session this client speaks for, if any.
    pub(crate) async fn end_session(&mut self) {
        if let Some((sid, _)) = self.session.clone() {
            let _ = self
                .call(
                    reqwest::Method::PATCH,
                    &format!("/api/sessions/{sid}"),
                    Some(&json!({"ended": true})),
                )
                .await;
            self.session = None;
        }
    }
}

/// Starts a device sign-in at `origin` for this machine, named `name`, of
/// client kind `kind` when given (`clax-app`, the Clax app: the remote
/// marks the token it issues as the person's own device, which may manage
/// the sharing of their artifacts there), naming `return_to` when given (a
/// loopback page its approval page sends the person back to once they
/// decide), each request within `deadline`. Without a kind the body names
/// none, as a remote that knows no kinds expects. The sign-in, and whether the remote took `return_to`: a
/// remote that refuses it as a field it does not know is asked again
/// without it.
///
/// # Errors
/// The remote's ([`RemoteFail`]); 502 `remote_refused` with `not_found`
/// when `origin` is a Clax that is not public (no device sign-in); 502
/// `remote_too_old` ([`too_old`]) when a kind is given and the remote
/// refuses `client_kind` as a field it does not know.
pub async fn start_sign_in(
    origin: &str,
    name: &str,
    kind: Option<&str>,
    return_to: Option<&str>,
    deadline: std::time::Duration,
) -> Result<(PendingSignIn, bool), ApiError> {
    let c = Client::new(origin, None).with_deadline(deadline);
    let mut body = json!({"client_name": name});
    if let Some(k) = kind {
        body["client_kind"] = json!(k);
    }
    if let Some(to) = return_to {
        body["return_to"] = json!(to);
    }
    let unknown = |f: &RemoteFail, field: &str| {
        f.status == Some(400) && f.code == "invalid_json" && f.message.contains(field)
    };
    let mut kept = return_to.is_some();
    let mut out = c.post("/api/hosted/device/code", &body).await;
    // A public Clax from before return addresses refuses the field as
    // unknown: its approval page sends no one back.
    if kept && matches!(&out, Err(f) if unknown(f, "return_to")) {
        if let Some(o) = body.as_object_mut() {
            o.remove("return_to");
        }
        kept = false;
        out = c.post("/api/hosted/device/code", &body).await;
    }
    let v = match out {
        Ok(v) => v,
        // A public Clax from before client kinds refuses the field as
        // unknown.
        Err(f) if kind.is_some() && unknown(&f, "client_kind") => {
            return Err(too_old(origin, "sign in the Clax app"));
        }
        Err(f) => return Err(f.into()),
    };
    let field = |k: &str| v[k].as_str().unwrap_or_default().to_string();
    // The approval page this daemon opens must be the remote's own.
    let page = field("verification_uri_complete");
    if field("device_code").is_empty()
        || field("user_code").is_empty()
        || !page.starts_with(&format!("{origin}/"))
    {
        return Err(ApiError::new(
            StatusCode::BAD_GATEWAY,
            "remote_refused",
            format!("{origin} answered no device sign-in of its own"),
        ));
    }
    Ok((
        PendingSignIn {
            device_code: Secret::new(field("device_code")),
            user_code: field("user_code"),
            verification_url: field("verification_uri_complete"),
            expires_at: field("expires_at"),
            interval_s: v["interval"].as_i64().unwrap_or(5),
        },
        kept,
    ))
}

/// What one poll of a sign-in found.
pub enum SignIn {
    /// Still waiting (`authorization_pending` or `slow_down`).
    Waiting,
    /// Denied there, or expired: a remote that was signed out before is
    /// signed out again, with its links; a new one is forgotten
    /// ([`clax_store::Store::abandon_sign_in`]).
    Refused(&'static str),
    /// Approved: the remote is connected.
    Connected(Box<Remote>),
}

/// Polls remote `r`'s sign-in once, connecting it when approved and, when
/// denied or expired, leaving it signed out again (one that was before)
/// or forgetting it (a new one).
///
/// # Errors
/// The store's; the remote's for anything but the device flow's own
/// answers.
pub async fn poll_sign_in(s: &AppState, r: &Remote) -> Result<SignIn, ApiError> {
    let id = r.id.clone();
    let Some(code) = s.store_call(move |st| st.remote_device_code(&id)).await? else {
        return Err(ApiError::bad_request(
            "not_pending",
            "this remote is not waiting for a sign-in",
        ));
    };
    let c = Client::for_agent(s, &r.origin, None);
    let out = c
        .post(
            "/api/hosted/device/token",
            &json!({"device_code": code.expose()}),
        )
        .await;
    // A sign-in another poll finished meanwhile (the remote answers a used
    // code as expired) is that poll's: connected, not forgotten.
    let forget = |why: &'static str| async move {
        let id = r.id.clone();
        let now = s
            .store_call(move |st| Ok(st.abandon_sign_in(&id)?.filter(|x| x.status == "connected")))
            .await?;
        Ok::<_, ApiError>(match now {
            Some(x) => SignIn::Connected(Box::new(x)),
            None => SignIn::Refused(why),
        })
    };
    match out {
        Ok(v) => {
            let signed = SignedInAs {
                token: Secret::new(v["token"].as_str().unwrap_or_default().to_string()),
                person_public_id: v["person"]["public_id"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
                person_name: v["person"]["display_name"].as_str().map(str::to_string),
                grant_id: v["grant_id"].as_str().unwrap_or_default().to_string(),
            };
            finish_sign_in(s, r, signed).await
        }
        Err(f) if f.status == Some(400) => match f.code.as_str() {
            "authorization_pending" | "slow_down" => Ok(SignIn::Waiting),
            "access_denied" => forget("access_denied").await,
            "expired_token" => forget("expired_token").await,
            _ => Err(f.into()),
        },
        Err(f) => Err(f.into()),
    }
}

/// Connects remote `r` with the token its approved sign-in was given
/// (`signed`). A remote removed while the poll was out (no longer
/// pending here) leaves that token held by no one: it is revoked there
/// (a failure to is logged) and the answer is `not_found`.
///
/// # Errors
/// The store's; `not_found` when the remote is no longer pending.
pub async fn finish_sign_in(
    s: &AppState,
    r: &Remote,
    signed: SignedInAs,
) -> Result<SignIn, ApiError> {
    let (id, token) = (r.id.clone(), signed.token.clone());
    match s
        .store_call(move |st| st.connect_remote(&id, &signed))
        .await
    {
        Ok(r) => Ok(SignIn::Connected(Box::new(r))),
        Err(e) if e.code == "not_found" => {
            if let Err(why) = revoke(r, token).await {
                tracing::warn!(
                    remote = r.origin.as_str(),
                    error = why.message.as_str(),
                    "could not revoke the token of a sign-in whose remote was removed"
                );
            }
            Err(e)
        }
        Err(e) => Err(e),
    }
}

/// One local version as a push sends it.
struct Outgoing {
    n: u32,
    label: Option<String>,
    note: Option<String>,
    /// Each path's bytes and content type; `None`: the version dropped it.
    files: BTreeMap<String, Option<(Vec<u8>, String)>>,
    /// The local agent that published it: its harness and name.
    agent: (String, String),
}

/// Whether `path` in local version `curr_n` is identical to `prev_n`
/// (same content type, byte length, and SHA-256; falls back to reading bytes
/// when either version predates stored hashes).
fn file_unchanged(
    st: &clax_store::Store,
    aid: &ArtifactId,
    prev_n: u32,
    prev: &clax_core::model::FileMeta,
    curr_n: u32,
    curr: &clax_core::model::FileMeta,
    path: &str,
) -> clax_core::Result<bool> {
    if prev.content_type != curr.content_type || prev.size != curr.size {
        return Ok(false);
    }
    if let (Some(a), Some(b)) = (&prev.sha256, &curr.sha256) {
        return Ok(a == b);
    }
    let Some((a, _)) = st.read_file(aid, prev_n, path)? else {
        return Ok(false);
    };
    let Some((b, _)) = st.read_file(aid, curr_n, path)? else {
        return Ok(false);
    };
    Ok(a == b)
}

/// Local versions `from..=to` of `aid` as a push sends them, each naming
/// the paths the version before it (`from - 1`, when there is one) had
/// and it dropped (as `None`, which removes them there).
///
/// When `delta` is `true`, each version with a preceding version sends only
/// `index.html` (required by `clax_core::publish::validate`), newly added
/// files, modified files (different content type, size, or hash), and `None`
/// for removed paths — letting the remote carry forward unchanged files.
fn outgoing(
    st: &clax_store::Store,
    aid: &ArtifactId,
    from: u32,
    to: u32,
    delta: bool,
) -> clax_core::Result<Vec<Outgoing>> {
    let versions = st.list_versions(aid)?;
    let mut prev: Option<(u32, BTreeMap<String, clax_core::model::FileMeta>)> = versions
        .iter()
        .find(|v| from > 1 && v.n == from - 1)
        .map(|v| (v.n, v.files.clone()));
    let mut out = Vec::new();
    for v in versions.iter().filter(|v| v.n >= from && v.n <= to) {
        let mut files = BTreeMap::new();
        for (path, curr_meta) in &v.files {
            if delta
                && path != clax_core::publish::INDEX
                && let Some((prev_n, prev_files)) = &prev
                && let Some(prev_meta) = prev_files.get(path)
                && file_unchanged(st, aid, *prev_n, prev_meta, v.n, curr_meta, path)?
            {
                continue;
            }
            let (bytes, meta) = st
                .read_file(aid, v.n, path)?
                .ok_or(clax_core::CoreError::NotFound)?;
            files.insert(path.clone(), Some((bytes, meta.content_type)));
        }
        if let Some((_, prev_files)) = &prev {
            for gone in prev_files.keys() {
                if !v.files.contains_key(gone) {
                    files.insert(gone.clone(), None);
                }
            }
        }
        prev = Some((v.n, v.files.clone()));
        let session = match &v.session_id {
            Some(sid) => st.get_session(sid)?,
            None => None,
        };
        let agent = match session {
            Some(s) => {
                let name = s.name.clone().unwrap_or_else(|| s.harness.clone());
                (s.harness, name)
            }
            // The owner's own publish (the CLI or the browser): the
            // remote's by-hand harness, which records it as the person's.
            None => (BY_HAND.to_string(), own_agent_name()),
        };
        out.push(Outgoing {
            n: v.n,
            label: v.label.clone(),
            note: v.note.clone(),
            files,
            agent,
        });
    }
    Ok(out)
}

/// The paths this daemon serves asset bytes under: `/_blob/` (the public
/// host's, and a legacy artifact's site host's) and `/_clax/blob/` (an
/// artifact's site host's, `crate::routes::site`).
const BLOBS: [&str; 2] = ["/_blob/", "/_clax/blob/"];

/// Whether a file of `content_type` is text a page's asset references can
/// be in: HTML, CSS, JavaScript, JSON, SVG and other text.
fn textual(content_type: &str) -> bool {
    let t = content_type.split(';').next().unwrap_or("").trim();
    t.starts_with("text/") || t.ends_with("javascript") || t.ends_with("json") || t.ends_with("xml")
}

/// Each reference in `text` to an asset `ids` holds, in order: the byte
/// range it takes (with the `http(s)://<host>` before `/_blob/` or
/// `/_clax/blob/`, when there is one) and the asset's ID.
fn asset_refs<'a>(text: &'a str, ids: &BTreeSet<&str>) -> Vec<(std::ops::Range<usize>, &'a str)> {
    let mut out: Vec<_> = BLOBS
        .iter()
        .flat_map(|blob| asset_refs_under(text, ids, blob))
        .collect();
    out.sort_by_key(|(r, _)| r.start);
    out
}

/// [`asset_refs`] under the one path `blob`.
fn asset_refs_under<'a>(
    text: &'a str,
    ids: &BTreeSet<&str>,
    blob: &str,
) -> Vec<(std::ops::Range<usize>, &'a str)> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(at) = text[from..].find(blob).map(|i| from + i) {
        let id_at = at + blob.len();
        from = id_at;
        // Asset IDs are ULIDs: 26 ASCII letters and digits.
        let Some(id) = text.get(id_at..id_at + 26) else {
            continue;
        };
        let after = text.as_bytes().get(id_at + 26).copied();
        if !ids.contains(id) || after.is_some_and(|b| b.is_ascii_alphanumeric()) {
            continue;
        }
        // After a host or a path segment, only an `http(s)://` origin
        // makes it this daemon's address.
        let joined = at > 0 && {
            let c = text.as_bytes()[at - 1];
            c.is_ascii_alphanumeric() || b".-_~%:]".contains(&c)
        };
        let start = match origin_before(text, at) {
            Some(start) => start,
            None if joined => continue,
            None => at,
        };
        out.push((start..id_at + 26, id));
        from = id_at + 26;
    }
    out
}

/// Where the `http://` or `https://` origin that ends at `at` in `text`
/// starts, if one does.
fn origin_before(text: &str, at: usize) -> Option<usize> {
    let b = text.as_bytes();
    let mut i = at;
    while i > 0 && (b[i - 1].is_ascii_alphanumeric() || b".-:[]".contains(&b[i - 1])) {
        i -= 1;
    }
    let host = &text[i..at];
    if host.is_empty() || !text[..i].ends_with("//") {
        return None;
    }
    let scheme_end = i - 2;
    for scheme in ["https:", "http:"] {
        if text[..scheme_end].ends_with(scheme) {
            return Some(scheme_end - scheme.len());
        }
    }
    None
}

/// The IDs of the assets `ids` holds that text file `bytes` (of
/// `content_type`) references.
fn referenced<'a>(bytes: &[u8], content_type: &str, ids: &BTreeSet<&'a str>) -> BTreeSet<&'a str> {
    let mut out = BTreeSet::new();
    if !textual(content_type) {
        return out;
    }
    if let Ok(text) = std::str::from_utf8(bytes) {
        for (_, id) in asset_refs(text, ids) {
            if let Some(known) = ids.get(id) {
                out.insert(*known);
            }
        }
    }
    out
}

/// Text file `bytes` (of `content_type`) with each reference to an asset
/// `urls` holds (by ID) rewritten to its address there; `None` when it has
/// none. A reference's own query (`?…`) is kept after the address's.
pub fn rewrite_assets(
    bytes: &[u8],
    content_type: &str,
    urls: &HashMap<String, String>,
) -> Option<Vec<u8>> {
    if !textual(content_type) || urls.is_empty() {
        return None;
    }
    let text = std::str::from_utf8(bytes).ok()?;
    let ids: BTreeSet<&str> = urls.keys().map(String::as_str).collect();
    let refs = asset_refs(text, &ids);
    if refs.is_empty() {
        return None;
    }
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for (range, id) in refs {
        out.push_str(&text[last..range.start]);
        let url = &urls[id];
        out.push_str(url);
        last = range.end;
        if url.contains('?') && text[last..].starts_with('?') {
            out.push('&');
            last += 1;
        }
    }
    out.push_str(&text[last..]);
    Some(out.into_bytes())
}

/// The idempotency key of local version `n` of `aid` published onto
/// `target`: a public artifact's ID, or for a new public artifact `new:`
/// and the artifact the link moves from (for a push with no link,
/// [`new_key_target`]), so a push sent again names the same key and a push
/// as new again (`mode: new`) a fresh one.
pub fn version_key(aid: &str, n: u32, target: &str) -> String {
    format!("clax-push:{aid}:{n}:{target}")
}

/// The target [`version_key`] names for a new public artifact made by a
/// push with no link, after `made` public copies of the artifact on the
/// remote ([`clax_store::Store::remote_copies`]): `new:-` for the first, so
/// keys made before the count was named stay the same, and `new:-:<made>`
/// after. A push after an unlink then makes a new public copy rather than
/// replaying the first one, while a push sent again before its answer was
/// recorded counts the same copies and replays its own.
pub fn new_key_target(made: u32) -> String {
    match made {
        0 => "new:-".to_string(),
        n => format!("new:-:{n}"),
    }
}

/// The idempotency key of local version `n` of `aid` published in app mode
/// ([`Mode::App`]) onto `target` (as [`version_key`] names it) as the next
/// version after public version `on` (0 for a new public artifact): sent
/// again before its answer is recorded it is the same key, and a version
/// published again later, on a later public version, is a new one.
pub fn app_version_key(aid: &str, n: u32, target: &str, on: u32) -> String {
    format!("{}:on:{on}", version_key(aid, n, target))
}

/// Whether text file `bytes` (of `content_type`) names an address this
/// daemon serves assets under ([`BLOBS`]) and a letter or digit.
fn names_blob(bytes: &[u8], content_type: &str) -> bool {
    if !textual(content_type) {
        return false;
    }
    let Ok(text) = std::str::from_utf8(bytes) else {
        return false;
    };
    BLOBS.iter().any(|blob| {
        text.match_indices(blob).any(|(at, _)| {
            text.as_bytes()
                .get(at + blob.len())
                .is_some_and(u8::is_ascii_alphanumeric)
        })
    })
}

type PushLocks = std::sync::Mutex<
    std::collections::HashMap<(String, String), std::sync::Arc<tokio::sync::Mutex<()>>>,
>;

/// The lock of pushes of `aid` to remote `rid`. Unheld locks are dropped
/// as others are taken.
fn push_lock(aid: &str, rid: &str) -> std::sync::Arc<tokio::sync::Mutex<()>> {
    static LOCKS: std::sync::LazyLock<PushLocks> = std::sync::LazyLock::new(Default::default);
    let mut m = LOCKS.lock().unwrap_or_else(|e| e.into_inner());
    m.retain(|_, l| std::sync::Arc::strong_count(l) > 1);
    m.entry((aid.to_string(), rid.to_string()))
        .or_default()
        .clone()
}

/// What a push did.
#[derive(Debug)]
pub struct Pushed {
    pub link: RemoteLink,
    /// Each local version pushed and the public version it made.
    pub versions: Vec<(u32, u32)>,
    /// How many of the artifact's assets no pushed version references:
    /// they stayed here.
    pub assets_not_pushed: usize,
}

/// 409 `remote_moved`: the public copy has versions this daemon did not
/// push.
fn moved(link: &RemoteLink, current: u32) -> ApiError {
    let mut e = ApiError::new(
        StatusCode::CONFLICT,
        "remote_moved",
        format!(
            "the public copy is at version {current}, past version {} this Clax pushed last: someone published there since. Push as a new public artifact (mode new) or onto a fork of it (mode fork)",
            link.remote_n
        ),
    );
    e.extra.insert("remote_version".into(), json!(current));
    e.extra
        .insert("pushed_version".into(), json!(link.remote_n));
    e.extra.insert("url".into(), json!(link.url));
    e
}

/// A public artifact ID as a remote answered it: letters and digits only,
/// as every Clax artifact ID is, so it is safe in a path and an address.
fn remote_id(v: &Value, origin: &str) -> Result<String, ApiError> {
    let id = v["artifact"]["id"].as_str().unwrap_or_default();
    if id.is_empty() || id.len() > 64 || !id.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return Err(ApiError::new(
            StatusCode::BAD_GATEWAY,
            "remote_refused",
            format!("{origin} answered no artifact ID"),
        ));
    }
    Ok(id.to_string())
}

/// The push's state as it goes: the remote's client and session, the public
/// artifact and version it has reached, and the link as last recorded.
struct Run<'a> {
    s: &'a AppState,
    aid: &'a ArtifactId,
    remote: &'a Remote,
    c: Client,
    agent: Option<(String, String)>,
    target: Option<String>,
    at: u32,
    last: Option<RemoteLink>,
    auto: Option<bool>,
    /// The artifact's assets: each one's content type.
    assets: HashMap<String, String>,
    /// The assets uploaded to `target`: each one's address there.
    uploaded: HashMap<String, String>,
    /// An app-mode push ([`Mode::App`]): every publish names the key it is
    /// given, and a new public artifact is made with comments off.
    app: bool,
    /// The public artifact a new public copy is made from, sent as its
    /// `forked_from` when this run creates one.
    forked_from: Option<String>,
    /// The name a new public copy this run creates takes, in place of the
    /// local artifact's.
    title: Option<String>,
}

impl Run<'_> {
    /// Speaks as `agent` from now on.
    async fn as_agent(&mut self, agent: &(String, String)) -> Result<(), ApiError> {
        if self.agent.as_ref() != Some(agent) {
            self.c.session_for(&agent.0, &agent.1).await?;
            self.agent = Some(agent.clone());
        }
        Ok(())
    }

    /// Records that local version `local_n` made public version `n` of
    /// public artifact `tid`, and that `n` is `local_n`'s twin
    /// ([`clax_store::linked`]) unless it is a stand-in (`twin`
    /// false: a new public artifact's first version, made before its
    /// assets could be).
    async fn record(
        &mut self,
        tid: &str,
        local_n: u32,
        n: u32,
        twin: bool,
    ) -> Result<(), ApiError> {
        if twin {
            let (r2, a2, t2) = (
                self.remote.id.clone(),
                self.aid.as_str().to_string(),
                tid.to_string(),
            );
            self.s
                .store_call(move |st| st.record_remote_twin(&r2, &a2, &t2, local_n, n))
                .await?;
        }
        let url = format!("{}/a/{tid}", self.remote.origin);
        let (a2, r2, t2, auto) = (
            self.aid.as_str().to_string(),
            self.remote.id.clone(),
            tid.to_string(),
            self.auto,
        );
        let l = self
            .s
            .store_call(move |st| st.record_remote_push(&a2, &r2, &t2, &url, (local_n, n), auto))
            .await?;
        if self.target.as_deref() != Some(tid) {
            self.uploaded = self.uploaded_to(tid).await?;
        }
        self.last = Some(l);
        self.target = Some(tid.to_string());
        self.at = n;
        Ok(())
    }

    /// The assets of this artifact uploaded to public artifact `tid` before.
    async fn uploaded_to(&self, tid: &str) -> Result<HashMap<String, String>, ApiError> {
        let (rid, t2, ids): (String, String, Vec<String>) = (
            self.remote.id.clone(),
            tid.to_string(),
            self.assets.keys().cloned().collect(),
        );
        self.s
            .store_call(move |st| {
                let mut m = HashMap::new();
                for id in ids {
                    if let Some(u) = st.remote_asset(&rid, &t2, &id)? {
                        m.insert(id, u);
                    }
                }
                Ok(m)
            })
            .await
    }

    /// Uploads to the public artifact the assets in `ids` it lacks.
    async fn upload(&mut self, ids: &BTreeSet<String>) -> Result<(), ApiError> {
        let Some(tid) = self.target.clone() else {
            return Ok(());
        };
        let missing: Vec<String> = ids
            .iter()
            .filter(|id| !self.uploaded.contains_key(*id))
            .cloned()
            .collect();
        for id in &missing {
            let (a2, i2) = (self.aid.clone(), id.clone());
            let Some((asset, bytes)) = self.s.store_call(move |st| st.read_asset(&a2, &i2)).await?
            else {
                continue;
            };
            let url = self.c.upload(&tid, bytes, &asset.content_type).await?;
            let (rid, t2, i3, u2) = (self.remote.id.clone(), tid.clone(), id.clone(), url.clone());
            self.s
                .store_call(move |st| st.record_remote_asset(&rid, &t2, &i3, &u2))
                .await?;
            self.uploaded.insert(id.clone(), url);
        }
        Ok(())
    }

    /// The asset IDs version `v`'s text files reference.
    fn refs_of(&self, v: &Outgoing) -> BTreeSet<String> {
        let ids: BTreeSet<&str> = self.assets.keys().map(String::as_str).collect();
        let mut out = BTreeSet::new();
        for (bytes, ct) in v.files.values().flatten() {
            out.extend(referenced(bytes, ct, &ids).into_iter().map(str::to_string));
        }
        out
    }

    /// Version `v`'s files as the publish API takes them, asset references
    /// rewritten to the public artifact's addresses when `rewrite`.
    fn files_of(&self, v: &Outgoing, rewrite: bool) -> BTreeMap<String, Value> {
        let b64 = base64::engine::general_purpose::STANDARD;
        v.files
            .iter()
            .map(|(path, f)| {
                let file = match f {
                    None => Value::Null,
                    Some((bytes, ct)) => {
                        let rewritten = if rewrite {
                            rewrite_assets(bytes, ct, &self.uploaded)
                        } else {
                            None
                        };
                        let bytes: &[u8] = rewritten.as_deref().unwrap_or(bytes);
                        json!({"content": b64.encode(bytes), "encoding": "base64", "content_type": ct})
                    }
                };
                (path.clone(), file)
            })
            .collect()
    }

    /// Publishes `v` (rewritten when `rewrite`): onto the public artifact,
    /// or as a new one (`new_key`: its key) with `meta`. In app mode
    /// `new_key` is the key of either. The public artifact's ID and the
    /// version made.
    async fn send(
        &mut self,
        v: &Outgoing,
        rewrite: bool,
        meta: &Value,
        new_key: &str,
    ) -> Result<(String, u32), ApiError> {
        let mut body = json!({
            "files": self.files_of(v, rewrite),
            "title": meta["title"],
            "label": v.label,
            "note": v.note,
        });
        let res = match &self.target {
            None => {
                for k in ["description", "icon", "capabilities"] {
                    if !meta[k].is_null() {
                        body[k] = meta[k].clone();
                    }
                }
                if self.app {
                    body["comments"] = json!(false);
                }
                if let Some(f) = &self.forked_from {
                    body["forked_from"] = json!(f);
                }
                if let Some(t) = &self.title {
                    body["title"] = json!(t);
                }
                self.c.post_keyed("/api/artifacts", &body, new_key).await
            }
            Some(t) => {
                body["if_version"] = json!(self.at);
                let key = if self.app {
                    new_key.to_string()
                } else {
                    version_key(self.aid.as_str(), v.n, t)
                };
                self.c
                    .post_keyed(&format!("/api/artifacts/{t}/versions"), &body, &key)
                    .await
            }
        };
        let res = match res {
            Ok(r) => r,
            Err(f) if f.status == Some(409) && f.code == "conflict" && self.last.is_some() => {
                let there = f.body["error"]["current"].as_u64().unwrap_or(0) as u32;
                let l = self.last.clone().expect("checked");
                if there > 0 {
                    self.s
                        .linked
                        .set_remote_version(self.aid.as_str(), &self.remote.id, there);
                }
                return Err(moved(&l, there));
            }
            Err(f) => return Err(f.into()),
        };
        let tid = remote_id(&res, &self.remote.origin)?;
        // A public Clax that knows the Comments switch answers it on every
        // create; one from before it made the copy with comments on and no
        // lineage, ignoring both: the copy is taken back.
        if self.app && self.target.is_none() && !res["artifact"]["comments"].is_boolean() {
            let _ = self
                .c
                .call(
                    reqwest::Method::DELETE,
                    &format!("/api/artifacts/{tid}"),
                    None,
                )
                .await;
            return Err(too_old(&self.remote.origin, "publish an app"));
        }
        let n = res["version"]["n"].as_u64().unwrap_or(0) as u32;
        Ok((tid, n))
    }
}

/// Pushes local artifact `aid` to connected remote `remote` in `mode`, its
/// versions up to `upto` (all of them when `None`). `auto` sets whether
/// agents may push it again without asking (`None` keeps the link's).
///
/// # Errors
/// 404 for no such artifact; 400 `live_page` for a live page; 409
/// `remote_moved` (above); 400 `no_link` for [`Mode::Fork`] of an artifact
/// never pushed; the remote's ([`RemoteFail`]); the store's.
pub async fn push(
    s: &AppState,
    aid: &ArtifactId,
    remote: &Remote,
    mode: Mode,
    auto: Option<bool>,
    upto: Option<u32>,
) -> Result<Pushed, ApiError> {
    push_from(s, aid, remote, mode, auto, upto, NewCopy::default()).await
}

/// What an app-mode push ([`Mode::App`]) that makes a new public copy
/// gives it: the public artifact there it is made from, and its name.
#[derive(Clone, Debug, Default)]
pub struct NewCopy {
    pub forked_from: Option<ArtifactId>,
    pub title: Option<String>,
}

/// [`push`], whose app-mode push ([`Mode::App`]) that makes a new public
/// copy records it as made from public artifact `new.forked_from` there
/// and names it `new.title`. 400 `invalid_args` for either with another
/// mode, or for an app already linked to a public copy there. A remote
/// that refuses the token (502 `remote_signed_out`) is marked signed out,
/// as [`note_failure`] says.
pub async fn push_from(
    s: &AppState,
    aid: &ArtifactId,
    remote: &Remote,
    mode: Mode,
    auto: Option<bool>,
    upto: Option<u32>,
    new: NewCopy,
) -> Result<Pushed, ApiError> {
    let out = push_once(s, aid, remote, mode, auto, upto, new).await;
    // A refusal converted by `From<RemoteFail>` (its `?`s) keeps the
    // remote's status: `remote_signed_out` with `remote_status` 401 is a
    // RemoteFail that `token_refused`, never `signed_out`'s own answer for
    // a remote signed out before, which carries no `remote_status`.
    if let Err(e) = &out
        && e.code == "remote_signed_out"
        && e.extra.get("remote_status") == Some(&json!(401))
    {
        sign_out(s, remote).await;
    }
    out
}

/// [`push_from`]'s push, its refusals as they come.
async fn push_once(
    s: &AppState,
    aid: &ArtifactId,
    remote: &Remote,
    mode: Mode,
    auto: Option<bool>,
    upto: Option<u32>,
    new: NewCopy,
) -> Result<Pushed, ApiError> {
    if (new.forked_from.is_some() || new.title.is_some()) && !matches!(mode, Mode::App { .. }) {
        return Err(ApiError::bad_request(
            "invalid_args",
            "forked_from and title name a new app's public copy: mode app alone takes them",
        ));
    }
    let rid = remote.id.clone();
    // One push of an artifact to a remote at a time: two would each see
    // the other's version as the public copy moving.
    let lock = push_lock(aid.as_str(), &rid);
    let _held = lock.lock().await;
    let (id, r2) = (aid.clone(), rid.clone());
    let (artifact, link, token, now, assets) = s
        .store_call(move |st| {
            let a = st
                .get_artifact(&id)?
                .ok_or(clax_core::CoreError::NotFound)?;
            let link = st.remote_link(id.as_str(), &r2)?;
            let token = st.remote_token(&r2)?;
            let now = st.find_remote(&r2)?;
            let assets: HashMap<String, String> = st
                .list_assets(&id)?
                .into_iter()
                .map(|a| (a.id, a.content_type))
                .collect();
            Ok((a, link, token, now, assets))
        })
        .await?;
    if artifact.kind != "html" {
        return Err(ApiError::bad_request(
            "live_page",
            "a live page is not pushed: it has no versions to publish",
        ));
    }
    // The remote may have been signed out since the caller read it: the
    // linked task (`crate::linked`) meets a revoked token too.
    if now.is_some_and(|r| r.status == "signed_out") {
        return Err(signed_out(&remote.origin));
    }
    let Some(token) = token else {
        return Err(ApiError::bad_request(
            "not_connected",
            format!(
                "this Clax is not signed in to {} yet: finish its sign-in first",
                remote.origin
            ),
        ));
    };
    let end = upto.map_or(artifact.current_version, |u| {
        u.min(artifact.current_version)
    });
    let mut run = Run {
        s,
        aid,
        remote,
        c: Client::new(&remote.origin, Some(token)),
        agent: None,
        target: None,
        at: 0,
        last: link.clone(),
        auto,
        assets,
        uploaded: HashMap::new(),
        app: false,
        forked_from: new.forked_from.map(|f| f.as_str().to_string()),
        title: new.title,
    };
    if let Mode::App { version } = mode {
        run.app = true;
        return push_app(run, &artifact, link, version).await;
    }
    // Where the push starts: the public artifact (none: make one), its
    // version, and the first local version to send.
    let from = match (mode, &link) {
        (Mode::New, _) | (Mode::Update, None) => {
            run.last = None;
            1
        }
        (Mode::App { .. }, _) => unreachable!("pushed above"),
        (Mode::Fork, None) => {
            return Err(ApiError::bad_request(
                "no_link",
                "this artifact was never pushed here: push it first",
            ));
        }
        (Mode::Update, Some(l)) => {
            run.target = Some(l.remote_artifact_id.clone());
            run.at = l.remote_n;
            run.uploaded = run.uploaded_to(&l.remote_artifact_id).await?;
            if l.pushed_n >= end {
                // Nothing to send: still refused when the public copy moved.
                let v = run
                    .c
                    .get(&format!("/api/artifacts/{}", l.remote_artifact_id))
                    .await?;
                let there = v["artifact"]["current_version"].as_u64().unwrap_or(0) as u32;
                if there > 0 {
                    s.linked.set_remote_version(aid.as_str(), &rid, there);
                }
                if there != l.remote_n {
                    return Err(moved(l, there));
                }
            }
            l.pushed_n + 1
        }
        (Mode::Fork, Some(l)) => {
            // A fork's version 1 is the public copy's version this daemon
            // made last: local version `pushed_n`, as it was sent.
            run.as_agent(&(BY_HAND.to_string(), own_agent_name()))
                .await?;
            let v = run
                .c
                .post(
                    &format!("/api/artifacts/{}/fork", l.remote_artifact_id),
                    &json!({"version": l.remote_n}),
                )
                .await?;
            let fid = remote_id(&v, &remote.origin)?;
            run.record(&fid, l.pushed_n, 1, true).await?;
            l.pushed_n + 1
        }
    };
    // A new public artifact's key names the one the link moves from, or
    // with no link the public copies made before it ([`new_key_target`]).
    let new_target = match (mode, &link) {
        (Mode::New, Some(l)) => format!("new:{}", l.remote_artifact_id),
        _ => {
            let (rid, a2) = (rid.clone(), aid.as_str().to_string());
            let made = s.store_call(move |st| st.remote_copies(&rid, &a2)).await?;
            new_key_target(made)
        }
    };
    let (id, last_n) = (aid.clone(), end);
    let versions = if from <= last_n {
        s.store_call(move |st| outgoing(st, &id, from, last_n, true))
            .await?
    } else {
        Vec::new()
    };
    let meta = outgoing_meta(&artifact);
    let mut pushed = Vec::new();
    let mut referenced_any: BTreeSet<String> = BTreeSet::new();
    let out = async {
        for v in &versions {
            run.as_agent(&v.agent).await?;
            let refs = run.refs_of(v);
            referenced_any.extend(refs.iter().cloned());
            if run.target.is_none() && !refs.is_empty() {
                // A new public artifact takes assets once it exists: made
                // from this version as it is, then published again with
                // its assets' addresses. Recorded one version back until
                // then, so a push cut short sends it again.
                let key = version_key(aid.as_str(), v.n, &new_target);
                let (tid, n) = run.send(v, false, &meta, &key).await?;
                run.record(&tid, v.n - 1, n, false).await?;
            }
            run.upload(&refs).await?;
            let key = version_key(aid.as_str(), v.n, &new_target);
            let (tid, n) = run.send(v, true, &meta, &key).await?;
            run.record(&tid, v.n, n, true).await?;
            pushed.push((v.n, n));
        }
        Ok::<_, ApiError>(())
    }
    .await;
    run.c.end_session().await;
    out?;
    let assets_not_pushed = run
        .assets
        .keys()
        .filter(|id| !referenced_any.contains(*id) && !run.uploaded.contains_key(*id))
        .count();
    let link = match run.last {
        Some(l) => {
            // Nothing to push still records the owner's choice.
            if pushed.is_empty()
                && let Some(auto) = auto
                && auto != l.auto
            {
                let (a2, r3) = (aid.as_str().to_string(), rid.clone());
                s.store_call(move |st| st.set_link_auto(&a2, &r3, auto))
                    .await?;
                RemoteLink { auto, ..l }
            } else {
                l
            }
        }
        None => {
            let (a2, r3) = (aid.as_str().to_string(), rid.clone());
            s.store_call(move |st| st.remote_link(&a2, &r3))
                .await?
                .ok_or_else(ApiError::not_found)?
        }
    };
    // The link's threads follow: a new link starts its sync, and a thread
    // held for a version pushed now goes up. Request a full reconciliation so
    // the cached remote version and thread state stay current.
    s.linked
        .set_remote_version(aid.as_str(), &rid, link.remote_n);
    s.linked.links_changed();
    s.linked.kick_full(Some(&rid));
    Ok(Pushed {
        link,
        versions: pushed,
        assets_not_pushed,
    })
}

/// Pushes local version `version` of `run`'s artifact alone, as the
/// linked public artifact's next version, built on the public version the
/// link names (its paths that `version` lacks are removed there), or as a
/// new public artifact with comments off. Its files go as they are; one
/// that names an asset's address here refuses the push.
///
/// # Errors
/// 404 for no such version; 400 `uses_assets`; 409 `remote_moved` when the
/// public copy is past the link's version; the remote's; the store's.
async fn push_app(
    mut run: Run<'_>,
    artifact: &clax_core::model::Artifact,
    link: Option<RemoteLink>,
    version: u32,
) -> Result<Pushed, ApiError> {
    let (s, aid) = (run.s, run.aid);
    if version == 0 || version > artifact.current_version {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "not_found",
            format!("this app has no version {version}"),
        ));
    }
    let id = aid.clone();
    let mut v = s
        .store_call(move |st| outgoing(st, &id, version, version, false))
        .await?
        .pop()
        .ok_or_else(ApiError::not_found)?;
    // Its own files alone: what it dropped from the version before it here
    // is not what the public copy holds.
    v.files.retain(|_, f| f.is_some());
    if v.files.values().flatten().any(|(b, ct)| names_blob(b, ct)) {
        return Err(ApiError::bad_request(
            "uses_assets",
            "This app uses files Clax can't share yet: a file names an address of this Clax's assets (/_blob/), which a public copy cannot carry",
        ));
    }
    if link.is_some() && (run.forked_from.is_some() || run.title.is_some()) {
        return Err(ApiError::bad_request(
            "invalid_args",
            "forked_from and title name a new public copy; this app has one there already",
        ));
    }
    if let Some(l) = &link {
        run.target = Some(l.remote_artifact_id.clone());
        run.at = l.remote_n;
        let there = run
            .c
            .get(&format!(
                "/api/artifacts/{}/versions/{}",
                l.remote_artifact_id, l.remote_n
            ))
            .await?;
        if let Some(files) = there["version"]["files"].as_object() {
            for path in files.keys() {
                v.files.entry(path.clone()).or_insert(None);
            }
        }
    }
    // A new public copy's key counts the copies made before it: one
    // made and then unlinked is not what the next new copy replays.
    let target = match run.target.clone() {
        Some(t) => t,
        None => {
            let (rid, a2) = (run.remote.id.clone(), aid.as_str().to_string());
            let made = s.store_call(move |st| st.remote_copies(&rid, &a2)).await?;
            format!("new:{made}")
        }
    };
    let key = app_version_key(aid.as_str(), version, &target, run.at);
    let meta = outgoing_meta(artifact);
    let sent = async {
        run.as_agent(&v.agent).await?;
        run.send(&v, false, &meta, &key).await
    }
    .await;
    run.c.end_session().await;
    let (tid, n) = sent?;
    run.record(&tid, version, n, true).await?;
    let link = run.last.take().ok_or_else(ApiError::not_found)?;
    s.linked
        .set_remote_version(aid.as_str(), &run.remote.id, link.remote_n);
    s.linked.links_changed();
    s.linked.kick_full(Some(&run.remote.id));
    Ok(Pushed {
        link,
        versions: vec![(version, n)],
        assets_not_pushed: 0,
    })
}

/// After local artifact `aid` has a new version: pushes it to every remote
/// whose link lets agents push without asking ([`RemoteLink::auto`]), in
/// the background. A refusal (the public copy moved, the remote down, the
/// token revoked there) is left in the owner's inbox (a `push` item) for a
/// push by hand.
pub fn after_publish(s: &AppState, aid: &ArtifactId) {
    if s.hosted.is_some() {
        return;
    }
    let (s, aid) = (s.clone(), aid.clone());
    clax_rt::spawn(async move {
        let a2 = aid.as_str().to_string();
        let links = match s.store_call(move |st| st.auto_links(&a2)).await {
            Ok(l) => l,
            Err(_) => return,
        };
        for l in links {
            let rid = l.remote_id.clone();
            let remote = match s.store_call(move |st| st.find_remote(&rid)).await {
                Ok(Some(r)) => r,
                _ => continue,
            };
            if let Err(e) = push(&s, &aid, &remote, Mode::Update, None, None).await {
                tracing::warn!(
                    artifact = aid.as_str(),
                    remote = remote.name.as_str(),
                    code = e.code,
                    "automatic push refused"
                );
                refused(&s, &aid, &remote, &l, &e).await;
            }
        }
    });
}

/// Leaves automatic push refusal `e` of `aid` to `remote` in the owner's
/// inbox, once per local version.
async fn refused(s: &AppState, aid: &ArtifactId, remote: &Remote, l: &RemoteLink, e: &ApiError) {
    let (id, a2) = (aid.clone(), aid.as_str().to_string());
    let rid = remote.id.clone();
    let detail = json!({
        "remote": remote.name,
        "origin": remote.origin,
        "code": e.code,
        "message": e.message,
        "url": l.url,
    });
    let text = format!("{} {} {}", remote.name, remote.origin, e.message);
    let _ = s
        .store_call(move |st| {
            let n = st.get_artifact(&id)?.map_or(0, |a| a.current_version);
            st.note_push_refused(&a2, &rid, n, detail, &text)
        })
        .await;
}

/// Revokes the agent token this daemon holds on `remote` there (`DELETE
/// /api/hosted/agent-token`).
///
/// # Errors
/// The remote's ([`RemoteFail`]).
pub async fn revoke(remote: &Remote, token: Secret) -> Result<(), ApiError> {
    let c = Client::new(&remote.origin, Some(token));
    c.call(reqwest::Method::DELETE, "/api/hosted/agent-token", None)
        .await?;
    Ok(())
}

/// The metadata a push sends: the artifact's, its text fit to the checks
/// the public daemon makes (`clax_core::publish::fit_meta_text`), so that
/// metadata stored before those checks does not refuse the push.
fn outgoing_meta(artifact: &clax_core::model::Artifact) -> Value {
    use clax_core::publish::{
        MAX_DESCRIPTION_CHARS, MAX_ICON_CHARS, MAX_TITLE_CHARS, fit_meta_text,
    };
    let fit = |t: Option<&str>, max| t.and_then(|t| fit_meta_text(t, max));
    // Nothing left of a legacy title: named as a new artifact without one
    // is, so a push that creates the public copy has a title.
    let title = fit(Some(&artifact.title), MAX_TITLE_CHARS).unwrap_or_else(|| "Untitled".into());
    json!({
        "title": title,
        "description": fit(artifact.description.as_deref(), MAX_DESCRIPTION_CHARS),
        "icon": fit(artifact.icon.as_deref(), MAX_ICON_CHARS),
        "capabilities": artifact
            .capabilities
            .as_object()
            .filter(|m| !m.is_empty())
            .map(|_| artifact.capabilities.clone()),
    })
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;

    #[test]
    fn outgoing_metadata_is_fit_to_the_public_daemons_checks() {
        let mut a: clax_core::model::Artifact = serde_json::from_value(json!({
            "id": A, "title": "x", "created_at": "t", "updated_at": "t",
            "current_version": 1, "pinned": false, "capabilities": {},
            "contract_version": "0.2.61",
        }))
        .unwrap();
        a.title = format!("Old\ttitle {}", "t".repeat(300));
        a.description = Some("two\nlines\u{202E}".into());
        a.icon = Some("\u{200B}".into());
        let m = outgoing_meta(&a);
        let (title, description) = (
            m["title"].as_str().unwrap(),
            m["description"].as_str().unwrap(),
        );
        assert!(title.starts_with("Old title "), "{title}");
        assert_eq!(description, "two lines");
        assert_eq!(m["icon"], Value::Null);
        clax_core::publish::check_meta_text(Some(title), Some(description), None).unwrap();
        clax_core::publish::validate(
            serde_json::from_value(json!({
                "title": m["title"], "description": m["description"], "icon": m["icon"],
                "files": {"index.html": {"content": "<p>"}},
            }))
            .unwrap(),
        )
        .unwrap();
        for blank in ["", " \n", "\u{200B}\u{FEFF}"] {
            a.title = blank.into();
            let m = outgoing_meta(&a);
            assert_eq!(m["title"], "Untitled", "{blank:?}");
            clax_core::publish::require_title(m["title"].as_str()).unwrap();
        }
    }

    /// A remote at a local port that answers every request 200 with a
    /// chunked body of `n` bytes of `fill` and then never ends it.
    async fn endless(fill: u8, n: usize) -> String {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", l.local_addr().unwrap());
        tokio::spawn(async move {
            loop {
                let Ok((mut c, _)) = l.accept().await else {
                    return;
                };
                tokio::spawn(async move {
                    let mut req = [0u8; 4096];
                    let _ = c.read(&mut req).await;
                    let _ = c
                        .write_all(b"HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ntransfer-encoding: chunked\r\n\r\n")
                        .await;
                    for _ in 0..n.div_ceil(1024) {
                        let mut chunk = b"400\r\n".to_vec();
                        chunk.extend(std::iter::repeat_n(fill, 1024));
                        chunk.extend_from_slice(b"\r\n");
                        if c.write_all(&chunk).await.is_err() {
                            return;
                        }
                    }
                    // Never the last chunk: held open until the client goes.
                    let _ = c.read(&mut req).await;
                });
            }
        });
        origin
    }

    #[tokio::test]
    async fn an_answer_past_its_cap_is_cut_there_and_never_held_whole() {
        let c = Client::new(&endless(b'x', 8 * 1024).await, None);
        let f = c.get_bytes("/clip", 4 * 1024).await.unwrap_err();
        assert_eq!(f.code, "too_large", "{}", f.message);
        // A success cut off at the cap is refused, never read as empty.
        let c = Client::new(&endless(b' ', MAX_ANSWER_BYTES + 1024).await, None);
        let f = c.get("/api/x").await.unwrap_err();
        assert_eq!((f.status, f.code.as_str()), (Some(200), "too_large"));
    }

    /// A remote at a local port that answers every request 200 with `body`.
    async fn answering(body: &'static str) -> String {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", l.local_addr().unwrap());
        tokio::spawn(async move {
            loop {
                let Ok((mut c, _)) = l.accept().await else {
                    return;
                };
                tokio::spawn(async move {
                    let mut req = [0u8; 4096];
                    let _ = c.read(&mut req).await;
                    let head = format!(
                        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = c.write_all(head.as_bytes()).await;
                    let _ = c.write_all(body.as_bytes()).await;
                });
            }
        });
        origin
    }

    #[tokio::test]
    async fn a_success_that_is_not_json_is_refused_and_an_empty_one_is_null() {
        let c = Client::new(&answering("<html>gateway</html>").await, None);
        let f = c.get("/api/x").await.unwrap_err();
        assert_eq!((f.status, f.code.as_str()), (Some(200), "bad_answer"));
        let c = Client::new(&answering("").await, None);
        assert_eq!(c.get("/api/x").await.unwrap(), Value::Null);
        let c = Client::new(&answering("{\"a\": 1}").await, None);
        assert_eq!(c.get("/api/x").await.unwrap(), json!({"a": 1}));
    }

    const A: &str = "01K6AB7D2E3F4G5H6J7K8M9N0P";
    const B: &str = "01K6AB7D2E3F4G5H6J7K8M9N0Q";

    fn urls() -> HashMap<String, String> {
        HashMap::from([(A.to_string(), "https://c.example/_blob/X?k=1".to_string())])
    }

    #[test]
    fn a_site_hosts_asset_references_are_rewritten_too() {
        let page = format!(
            "<img src=\"/_clax/blob/{A}\"><img src=\"http://abcdefghjkmn.localhost:7480/_clax/blob/{A}?w=2\">\
             <img src=\"/_blob/{A}\"><p>x/_clax/blob/{A}</p>"
        );
        let out = String::from_utf8(rewrite_assets(page.as_bytes(), "text/html", &urls()).unwrap())
            .unwrap();
        assert_eq!(
            out,
            format!(
                "<img src=\"https://c.example/_blob/X?k=1\"><img src=\"https://c.example/_blob/X?k=1&w=2\">\
                 <img src=\"https://c.example/_blob/X?k=1\"><p>x/_clax/blob/{A}</p>"
            )
        );
    }

    #[test]
    fn asset_references_this_daemon_gave_are_rewritten_and_nothing_else() {
        let page = format!(
            "<img src=\"http://localhost:7480/_blob/{A}\"><img src='/_blob/{A}?w=2'>\
             <img src=\"http://alex-mbp.local:7480/_blob/{A}\">\
             <a href=\"/_blob/{B}\">b</a><p>/_blob/{A}X</p><p>ftp://h/_blob/{A}</p>"
        );
        let out = String::from_utf8(rewrite_assets(page.as_bytes(), "text/html", &urls()).unwrap())
            .unwrap();
        assert_eq!(
            out,
            format!(
                "<img src=\"https://c.example/_blob/X?k=1\"><img src='https://c.example/_blob/X?k=1&w=2'>\
                 <img src=\"https://c.example/_blob/X?k=1\">\
                 <a href=\"/_blob/{B}\">b</a><p>/_blob/{A}X</p><p>ftp://h/_blob/{A}</p>"
            )
        );
        // Not text, or nothing to rewrite: left as it is.
        assert!(rewrite_assets(page.as_bytes(), "image/png", &urls()).is_none());
        assert!(rewrite_assets(b"<p>none</p>", "text/html", &urls()).is_none());
        assert!(rewrite_assets(page.as_bytes(), "text/css; charset=utf-8", &urls()).is_some());
        // A path segment before it is someone else's address.
        let other = format!("<img src=\"files/_blob/{A}\">");
        assert!(rewrite_assets(other.as_bytes(), "text/html", &urls()).is_none());
    }

    #[test]
    fn an_app_version_key_names_the_public_version_it_follows() {
        let k = app_version_key("a1", 3, "t1", 1);
        assert_eq!(k, "clax-push:a1:3:t1:on:1");
        assert_ne!(k, app_version_key("a1", 3, "t1", 3));
        assert_ne!(k, version_key("a1", 3, "t1"));
        assert_eq!(
            app_version_key("a1", 2, "new:-", 0),
            "clax-push:a1:2:new:-:on:0"
        );
    }

    #[test]
    fn an_asset_address_is_blob_and_an_id() {
        let html = "text/html";
        assert!(names_blob(
            b"<img src=\"/_blob/01ARZ3NDEKTSV4RRFFQ69G5FAV\">",
            html
        ));
        assert!(names_blob(
            b"fetch('http://h:1/_blob/x')",
            "text/javascript"
        ));
        assert!(!names_blob(b"<p>/_blob/ is where</p>", html));
        assert!(!names_blob(
            b"/_blob/01ARZ3NDEKTSV4RRFFQ69G5FAV",
            "image/png"
        ));
    }

    #[test]
    fn a_forwarded_path_keeps_each_segment_inside_itself() {
        let c = Client::new("https://clax.example", None);
        let u = c
            .url_of(&["api", "artifacts", "../x", "files", "a b?c#d%2F/e"], &[])
            .unwrap();
        assert_eq!(
            u.as_str(),
            "https://clax.example/api/artifacts/..%2Fx/files/a%20b%3Fc%23d%252F%2Fe"
        );
        assert_eq!(u.host_str(), Some("clax.example"));
        for bad in [&["api", ".."][..], &["api", "."], &["api", ""]] {
            assert!(c.url_of(bad, &[]).is_err(), "{bad:?}");
        }
        let u = c.url_of(&["api"], &[("remote_n", "2".into())]).unwrap();
        assert_eq!(u.as_str(), "https://clax.example/api?remote_n=2");
    }

    #[test]
    fn a_version_key_names_its_artifact_version_and_target() {
        assert_eq!(version_key("a1", 3, "b2"), "clax-push:a1:3:b2");
        assert_ne!(
            version_key("a1", 1, "new:-"),
            version_key("a1", 1, "new:b2")
        );
    }

    /// A remote at a local port answering every request with `status`,
    /// `content_type`, and `body`.
    async fn answering_status(
        status: u16,
        content_type: &'static str,
        body: &'static str,
    ) -> String {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", l.local_addr().unwrap());
        tokio::spawn(async move {
            loop {
                let Ok((mut c, _)) = l.accept().await else {
                    return;
                };
                tokio::spawn(async move {
                    let mut req = [0u8; 4096];
                    let _ = c.read(&mut req).await;
                    let head = format!(
                        "HTTP/1.1 {status} Status\r\ncontent-type: {content_type}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = c.write_all(head.as_bytes()).await;
                    let _ = c.write_all(body.as_bytes()).await;
                });
            }
        });
        origin
    }

    #[tokio::test]
    async fn http_413_maps_to_body_too_large_for_json_and_non_json_bodies() {
        // Structured JSON 413 preserves code and exact remote limit message.
        let json_413 = r#"{"error":{"code":"body_too_large","message":"the request body is too large (limit: 16 MiB)"}}"#;
        let c = Client::new(
            &answering_status(413, "application/json", json_413).await,
            None,
        );
        let f = c.post("/api/artifacts", &json!({})).await.unwrap_err();
        assert_eq!(f.status, Some(413));
        assert_eq!(f.code, "body_too_large");
        assert!(f.message.contains("16 MiB"), "{}", f.message);

        // Non-JSON HTML 413 (e.g. edge proxy) maps to body_too_large with a clear message.
        let c = Client::new(
            &answering_status(413, "text/html", "<html>413 Payload Too Large</html>").await,
            None,
        );
        let f = c.post("/api/artifacts", &json!({})).await.unwrap_err();
        assert_eq!(f.status, Some(413));
        assert_eq!(f.code, "body_too_large");
        assert!(f.message.contains("413"), "{}", f.message);

        // Forwarded::refusal maps non-JSON 413 identically.
        let fwd = Forwarded {
            status: 413,
            headers: Vec::new(),
            body: b"<html>too large</html>".to_vec(),
        };
        let f = fwd.refusal("https://clax.example");
        assert_eq!(f.code, "body_too_large");
        assert!(f.message.contains("413"), "{}", f.message);
    }

    #[test]
    fn outgoing_delta_sends_only_changed_added_removed_and_index() {
        use clax_core::audit::AuditCtx;
        let dir = tempfile::tempdir().unwrap();
        let st = clax_store::Store::open(&clax_core::Home::at(dir.path().join("ax"))).unwrap();
        let req = |files: Value, if_version: Option<u32>| {
            let mut body = json!({"title": "Delta", "files": files});
            if let Some(n) = if_version {
                body["if_version"] = json!(n);
            }
            clax_core::publish::validate(serde_json::from_value(body).unwrap()).unwrap()
        };
        // v1: index.html + keep.bin + drop.txt + retype.dat + same_len.txt
        let (a, v1) = st
            .create_artifact(
                &AuditCtx::DAEMON,
                req(
                    json!({
                        "index.html": {"content": "<h1>v1</h1>", "encoding": "utf8"},
                        "keep.bin": {"content": "aGVsbG8=", "encoding": "base64", "content_type": "application/octet-stream"},
                        "drop.txt": {"content": "bye", "encoding": "utf8", "content_type": "text/plain"},
                        "retype.dat": {"content": "abc", "encoding": "utf8", "content_type": "text/plain"},
                        "same_len.txt": {"content": "aaa", "encoding": "utf8", "content_type": "text/plain"}
                    }),
                    None,
                ),
                None,
            )
            .unwrap();
        let aid = ArtifactId::parse(&a.id).unwrap();
        // v2: carries keep.bin unchanged, adds added.txt, removes drop.txt, changes retype.dat content_type, changes same_len.txt bytes
        let (_, v2) = st
            .publish_version(
                &AuditCtx::DAEMON,
                &aid,
                req(
                    json!({
                        "index.html": {"content": "<h1>v2</h1>", "encoding": "utf8"},
                        "added.txt": {"content": "new", "encoding": "utf8"},
                        "drop.txt": null,
                        "retype.dat": {"content": "abc", "encoding": "utf8", "content_type": "application/octet-stream"},
                        "same_len.txt": {"content": "bbb", "encoding": "utf8", "content_type": "text/plain"}
                    }),
                    Some(1),
                ),
                None,
            )
            .unwrap();
        // v3: only index.html changes (even identical bytes for index.html must still be sent)
        st.publish_version(
            &AuditCtx::DAEMON,
            &aid,
            req(
                json!({
                    "index.html": {"content": "<h1>v2</h1>", "encoding": "utf8"}
                }),
                Some(2),
            ),
            None,
        )
        .unwrap();

        // Full initial batch 1..=3 with delta=true: v1 has all files, v2 & v3 are deltas.
        let batch = outgoing(&st, &aid, 1, 3, true).unwrap();
        assert_eq!(batch.len(), 3);
        assert!(batch[0].files.contains_key("index.html"));
        assert!(batch[0].files.contains_key("keep.bin"));
        assert!(batch[0].files.contains_key("drop.txt"));
        assert!(batch[0].files.contains_key("retype.dat"));
        assert!(batch[0].files.contains_key("same_len.txt"));

        assert!(batch[1].files.contains_key("index.html"));
        assert!(
            !batch[1].files.contains_key("keep.bin"),
            "unchanged file omitted"
        );
        assert!(batch[1].files.get("added.txt").is_some_and(Option::is_some));
        assert_eq!(
            batch[1].files.get("drop.txt"),
            Some(&None),
            "removed file sends null"
        );
        assert!(
            batch[1]
                .files
                .get("retype.dat")
                .is_some_and(Option::is_some),
            "content-type change included"
        );
        assert!(
            batch[1]
                .files
                .get("same_len.txt")
                .is_some_and(Option::is_some),
            "same-length modified file included"
        );

        assert_eq!(batch[2].files.len(), 1, "v3 sends only index.html");
        assert!(batch[2].files.contains_key("index.html"));

        // Update push starting at v2 compares against v1.
        let upd = outgoing(&st, &aid, 2, 2, true).unwrap();
        assert_eq!(upd.len(), 1);
        assert!(!upd[0].files.contains_key("keep.bin"));
        assert!(upd[0].files.contains_key("added.txt"));
        assert_eq!(upd[0].files.get("drop.txt"), Some(&None));
        assert!(upd[0].files.contains_key("retype.dat"));
        assert!(upd[0].files.contains_key("same_len.txt"));

        // Non-delta mode (app push) sends every file in the version.
        let full = outgoing(&st, &aid, 2, 2, false).unwrap();
        assert!(full[0].files.contains_key("keep.bin"));

        // Legacy fallback when sha256 is absent in FileMeta: compares stored bytes.
        let mut keep1 = v1.files["keep.bin"].clone();
        let mut keep2 = v2.files["keep.bin"].clone();
        keep1.sha256 = None;
        keep2.sha256 = None;
        assert!(
            file_unchanged(&st, &aid, 1, &keep1, 2, &keep2, "keep.bin").unwrap(),
            "byte fallback detects identical content"
        );
        let mut diff1 = v1.files["same_len.txt"].clone();
        let mut diff2 = v2.files["same_len.txt"].clone();
        diff1.sha256 = None;
        diff2.sha256 = None;
        assert!(
            !file_unchanged(&st, &aid, 1, &diff1, 2, &diff2, "same_len.txt").unwrap(),
            "byte fallback detects changed bytes of same length"
        );
    }
}
