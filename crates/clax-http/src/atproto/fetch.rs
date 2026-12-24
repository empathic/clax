//! The transport AT Protocol sign-in reaches the network through, and the
//! guard every URL passes before it is asked.

use super::AtprotoError;
#[cfg(not(target_arch = "wasm32"))]
use std::sync::Arc;
use url::{Host, Url};

/// The two methods sign-in uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    Get,
    Post,
}

impl Method {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Method::Get => "GET",
            Method::Post => "POST",
        }
    }
}

/// One request, already through the guard. Its [`Debug`] shows the
/// method, URL and header names, never a header's value (a DPoP proof) or
/// the body (a code and its PKCE verifier): only the body's length.
#[derive(Clone)]
pub struct Request {
    pub method: Method,
    pub url: Url,
    /// Lowercase names.
    pub headers: Vec<(String, String)>,
    pub body: Option<Vec<u8>>,
}

impl std::fmt::Debug for Request {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let names: Vec<&str> = self.headers.iter().map(|(k, _)| k.as_str()).collect();
        f.debug_struct("Request")
            .field("method", &self.method)
            .field("url", &self.url.as_str())
            .field("headers", &names)
            .field("body_len", &self.body.as_ref().map(Vec::len))
            .finish()
    }
}

/// A request's answer.
#[derive(Debug, Clone, Default)]
pub struct Response {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Response {
    /// The first value of the header `name` (compared without case).
    #[must_use]
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

/// Why a [`Fetch`] produced no answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FetchError {
    /// The host may not be reached (it resolves to a non-public address, or
    /// is not `https`).
    Blocked(String),
    /// The body is over the cap the caller gave.
    TooLarge,
    /// The request took too long.
    Timeout,
    /// Anything else: resolution, connection, TLS.
    Upstream(String),
}

impl std::fmt::Display for FetchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FetchError::Blocked(m) => write!(f, "blocked: {m}"),
            FetchError::TooLarge => f.write_str("the answer is too large"),
            FetchError::Timeout => f.write_str("timed out"),
            FetchError::Upstream(m) => f.write_str(m),
        }
    }
}

/// Sends one request and reads its answer.
///
/// An implementation sends the request as given (adding a `User-Agent` is
/// fine), never follows a redirect (it answers the 3xx itself, which the
/// caller refuses), and answers [`FetchError::TooLarge`] as soon as a body
/// passes `max_body` bytes, without reading the rest. The caller has
/// already put the URL through the guard, and applies its own deadline
/// around the call. The daemon's is [`NetFetch`] ([`default_fetch`]); the
/// Worker's is its own, over its global `fetch` with `redirect: "manual"`
/// (`crates/clax-worker/src/atproto_fetch.rs`).
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
pub trait Fetch: Send + Sync {
    async fn fetch(&self, req: Request, max_body: usize) -> Result<Response, FetchError>;
}

/// The transport the native daemon uses: [`NetFetch`]. There is none on
/// `wasm32`: the Worker passes its own.
#[cfg(not(target_arch = "wasm32"))]
#[must_use]
pub fn default_fetch() -> Arc<dyn Fetch> {
    Arc::new(NetFetch::default())
}

/// `url` when the guard lets a request go to it: `https` (or `http` when
/// `insecure`), no user name or password, a host that is neither
/// `localhost` (nor under it), nor a name without a dot, nor a literal
/// address that is not public ([`crate::ip::public_ip`]); `insecure`
/// lifts the host rules too.
pub(crate) fn check_url(url: &Url, insecure: bool) -> Result<(), AtprotoError> {
    let refuse = |why: &str| {
        Err(AtprotoError::Refused {
            url: url.to_string(),
            why: why.to_string(),
        })
    };
    match url.scheme() {
        "https" => {}
        "http" if insecure => {}
        _ => return refuse("not an https URL"),
    }
    if !url.username().is_empty() || url.password().is_some() {
        return refuse("the URL carries credentials");
    }
    let Some(host) = url.host() else {
        return refuse("the URL names no host");
    };
    if insecure {
        return Ok(());
    }
    match host {
        Host::Domain(d) => {
            let d = d.trim_end_matches('.').to_ascii_lowercase();
            if d == "localhost" || d.ends_with(".localhost") {
                return refuse("localhost");
            }
            if !d.contains('.') {
                return refuse("a host name without a domain");
            }
        }
        Host::Ipv4(ip) => {
            if !crate::ip::public_ip(ip.into()) {
                return refuse("not a public address");
            }
        }
        Host::Ipv6(ip) => {
            if !crate::ip::public_ip(ip.into()) {
                return refuse("not a public address");
            }
        }
    }
    Ok(())
}

/// The native transport, over [`crate::net::Net::fetch_once`]: each
/// request is one hop (a redirect is answered as itself), to addresses
/// that resolved public, pinned so a second DNS answer cannot rebind it,
/// its body read only up to `max_body`, within [`super::TIMEOUT`], and
/// `https` only (so it cannot reach a development PDS
/// [`super::Config::allow_insecure`] admits; use [`ReqwestFetch`] there).
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Default)]
pub struct NetFetch {
    net: crate::net::Net,
}

#[cfg(not(target_arch = "wasm32"))]
impl NetFetch {
    /// Over `net`: its resolver and transport (tests give fakes).
    #[must_use]
    pub fn new(net: crate::net::Net) -> NetFetch {
        NetFetch { net }
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[async_trait::async_trait]
impl Fetch for NetFetch {
    async fn fetch(&self, req: Request, max_body: usize) -> Result<Response, FetchError> {
        use crate::net::{FetchRequest, NetError};
        let host = req.url.host_str().unwrap_or_default().to_string();
        let allows = move |h: &str| h.eq_ignore_ascii_case(&host);
        let res = self
            .net
            .fetch_once(
                &allows,
                FetchRequest {
                    url: req.url.to_string(),
                    method: req.method.as_str().into(),
                    headers: req.headers,
                    body: req.body,
                },
                max_body,
                super::TIMEOUT,
            )
            .await
            .map_err(|e| match e {
                NetError::Blocked { host, ip } => {
                    FetchError::Blocked(format!("{host} resolves to {ip}"))
                }
                NetError::Invalid(why) if req.url.scheme() != "https" => FetchError::Blocked(why),
                NetError::TooLarge => FetchError::TooLarge,
                NetError::Timeout => FetchError::Timeout,
                other => FetchError::Upstream(other.to_string()),
            })?;
        if res.body.len() > max_body {
            return Err(FetchError::TooLarge);
        }
        Ok(Response {
            status: res.status,
            headers: res.headers.into_iter().collect(),
            body: res.body,
        })
    }
}

/// reqwest, without redirects or a proxy, its body read up to the cap,
/// but with the system's DNS, unchecked: for a test's fake network on
/// loopback `http` (with [`super::Config::allow_insecure`]); the daemon
/// uses [`NetFetch`]. Native only.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone)]
pub struct ReqwestFetch {
    client: reqwest::Client,
}

#[cfg(not(target_arch = "wasm32"))]
impl Default for ReqwestFetch {
    fn default() -> Self {
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .connect_timeout(std::time::Duration::from_secs(10))
            .timeout(super::TIMEOUT)
            .build()
            .unwrap_or_default();
        ReqwestFetch { client }
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[async_trait::async_trait]
impl Fetch for ReqwestFetch {
    async fn fetch(&self, req: Request, max_body: usize) -> Result<Response, FetchError> {
        let method = match req.method {
            Method::Get => reqwest::Method::GET,
            Method::Post => reqwest::Method::POST,
        };
        let mut r = self.client.request(method, req.url.clone());
        for (k, v) in &req.headers {
            r = r.header(k, v);
        }
        if !req.headers.iter().any(|(k, _)| k == "user-agent") {
            r = r.header("user-agent", super::USER_AGENT);
        }
        if let Some(b) = req.body {
            r = r.body(b);
        }
        let res = r.send().await.map_err(reqwest_error)?;
        if res.content_length().is_some_and(|n| n > max_body as u64) {
            return Err(FetchError::TooLarge);
        }
        let status = res.status().as_u16();
        let headers = res
            .headers()
            .iter()
            .filter_map(|(k, v)| Some((k.as_str().to_string(), v.to_str().ok()?.to_string())))
            .collect();
        let body = read_capped(res, max_body).await?;
        Ok(Response {
            status,
            headers,
            body,
        })
    }
}

#[cfg(not(target_arch = "wasm32"))]
async fn read_capped(mut res: reqwest::Response, max: usize) -> Result<Vec<u8>, FetchError> {
    let mut body = Vec::new();
    while let Some(chunk) = res.chunk().await.map_err(reqwest_error)? {
        if body.len() + chunk.len() > max {
            return Err(FetchError::TooLarge);
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

#[cfg(not(target_arch = "wasm32"))]
fn reqwest_error(e: reqwest::Error) -> FetchError {
    if e.is_timeout() {
        FetchError::Timeout
    } else {
        FetchError::Upstream(e.to_string())
    }
}
