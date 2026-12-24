//! Identity and server resolution: handle → DID (DNS-over-HTTPS TXT, else
//! `https://<handle>/.well-known/atproto-did`), DID → document (`did:plc`
//! through the PLC directory, `did:web` through `/.well-known/did.json`),
//! the document's PDS and handle, and PDS → protected resource metadata →
//! authorization server metadata, each checked against the specification.

use super::fetch::{Method, Request, Response, check_url};
use super::{AtprotoError, Config, Fetch, MAX_QUOTE, quoted};
use serde_json::Value;
use url::Url;

/// Top-level domains a handle may not use
/// (<https://atproto.com/specs/handle>).
const RESERVED_TLDS: &[&str] = &[
    "alt",
    "arpa",
    "example",
    "internal",
    "invalid",
    "local",
    "localhost",
    "onion",
];

/// `raw` as a handle: trimmed, without a leading `@` or `at://`,
/// lowercased, and of the handle syntax (two or more labels of ASCII
/// letters, digits and inner hyphens, at most 253 characters, a top-level
/// domain that starts with a letter and is not reserved; `.test` only when
/// `insecure`).
pub(crate) fn normalize_handle(raw: &str, insecure: bool) -> Result<String, AtprotoError> {
    let h = raw.trim();
    let h = h.strip_prefix("at://").unwrap_or(h);
    let h = h.strip_prefix('@').unwrap_or(h).to_ascii_lowercase();
    let bad = || AtprotoError::InvalidIdentifier(raw.trim().to_string());
    if h.is_empty() || h.len() > 253 {
        return Err(bad());
    }
    let labels: Vec<&str> = h.split('.').collect();
    if labels.len() < 2 {
        return Err(bad());
    }
    for l in &labels {
        if l.is_empty()
            || l.len() > 63
            || l.starts_with('-')
            || l.ends_with('-')
            || !l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            return Err(bad());
        }
    }
    let tld = labels[labels.len() - 1];
    if !tld.as_bytes()[0].is_ascii_alphabetic()
        || RESERVED_TLDS.contains(&tld)
        || (tld == "test" && !insecure)
    {
        return Err(bad());
    }
    Ok(h)
}

/// `raw` (trimmed) when it is a DID of a supported method: `did:plc:` and
/// 24 base32 characters, or `did:web:` and a host name (no port or path).
pub(crate) fn check_did(raw: &str) -> Result<String, AtprotoError> {
    let d = raw.trim();
    let bad = || AtprotoError::InvalidIdentifier(d.to_string());
    if let Some(id) = d.strip_prefix("did:plc:") {
        if id.len() == 24 && id.bytes().all(|b| matches!(b, b'a'..=b'z' | b'2'..=b'7')) {
            return Ok(d.to_string());
        }
        return Err(bad());
    }
    if let Some(host) = d.strip_prefix("did:web:") {
        let ok = !host.is_empty()
            && host.len() <= 253
            && host
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'.');
        return if ok { Ok(d.to_string()) } else { Err(bad()) };
    }
    Err(bad())
}

/// The JSON `res`, the answer to a `GET` of `url`, carries with status
/// 200.
fn json_of(url: &Url, res: &Response) -> Result<Value, AtprotoError> {
    if res.status != 200 {
        return Err(AtprotoError::Fetch {
            url: url.to_string(),
            why: format!("answered {}", res.status),
        });
    }
    serde_json::from_slice(&res.body).map_err(|_| AtprotoError::Fetch {
        url: url.to_string(),
        why: "the answer is not JSON".into(),
    })
}

/// `url`'s origin, `scheme://host[:port]` without a default port or a
/// trailing slash.
pub(crate) fn origin(url: &Url) -> String {
    url.origin().ascii_serialization()
}

/// `raw` as a bare origin URL (no credentials, path, query or fragment),
/// or why not.
fn origin_url(raw: &str, what: &str) -> Result<Url, AtprotoError> {
    let shown = quoted(raw, MAX_QUOTE);
    let url = Url::parse(raw)
        .map_err(|_| AtprotoError::Metadata(format!("{what} {shown:?} is not a URL")))?;
    let bare = url.username().is_empty()
        && url.password().is_none()
        && matches!(url.path(), "" | "/")
        && url.query().is_none()
        && url.fragment().is_none()
        && url.host().is_some();
    if !bare {
        return Err(AtprotoError::Metadata(format!(
            "{what} {shown:?} is not a bare origin"
        )));
    }
    Ok(url)
}

/// A DID document, as sign-in reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DidDoc {
    pub did: String,
    /// The first handle of the handle syntax its `alsoKnownAs` claims
    /// (`at://<handle>`).
    pub handle: Option<String>,
    /// Its `#atproto_pds` service's endpoint.
    pub pds: Url,
}

/// What looking a handle up came to.
enum Lookup {
    /// It names this DID.
    Did(String),
    /// It names none, or its records contradict each other: the
    /// [`AtprotoError::Resolve`] that says so.
    Nothing(AtprotoError),
    /// DNS has no record for it, and its HTTPS host did not answer.
    HostSilent,
    /// It could not be looked up.
    Failed(AtprotoError),
}

/// What checking the handle a DID document claims came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum HandleCheck {
    /// It resolves back to the DID.
    Verified(String),
    /// The document claims none, or it resolves to nothing or elsewhere.
    Refuted,
    /// DNS, or the handle's host, did not answer.
    Unchecked,
}

/// An authorization server's metadata, checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AuthServer {
    pub issuer: String,
    pub authorization_endpoint: Url,
    pub token_endpoint: Url,
    pub par_endpoint: Url,
}

pub(crate) struct Resolver<'a> {
    pub cfg: &'a Config,
    pub fetch: &'a dyn Fetch,
}

impl Resolver<'_> {
    /// Sends `req` once its URL passes the guard, within the deadline and
    /// the size cap; a redirect is an error. A host the transport blocks
    /// (its name resolves to a non-public address) is
    /// [`AtprotoError::Fetch`], as one that cannot be reached.
    pub(crate) async fn send(&self, req: Request) -> Result<Response, AtprotoError> {
        check_url(&req.url, self.cfg.allow_insecure)?;
        let url = req.url.to_string();
        let res =
            clax_rt::time::timeout(self.cfg.timeout, self.fetch.fetch(req, self.cfg.max_body))
                .await
                .map_err(|_| AtprotoError::Fetch {
                    url: url.clone(),
                    why: "timed out".into(),
                })?
                .map_err(|e| AtprotoError::Fetch {
                    url: url.clone(),
                    why: e.to_string(),
                })?;
        if res.body.len() > self.cfg.max_body {
            return Err(AtprotoError::Fetch {
                url,
                why: "the answer is too large".into(),
            });
        }
        if (300..400).contains(&res.status) {
            return Err(AtprotoError::Fetch {
                url,
                why: format!("redirected ({}), which is not followed", res.status),
            });
        }
        Ok(res)
    }

    async fn get(&self, url: Url, accept: &str) -> Result<Response, AtprotoError> {
        self.send(Request {
            method: Method::Get,
            url,
            headers: vec![("accept".into(), accept.into())],
            body: None,
        })
        .await
    }

    /// The JSON a `GET` of `url` answers with status 200.
    pub(crate) async fn get_json(&self, url: Url) -> Result<Value, AtprotoError> {
        let res = self.get(url.clone(), "application/json").await?;
        json_of(&url, &res)
    }

    fn base(&self, base: &str, what: &str) -> Result<Url, AtprotoError> {
        Url::parse(base)
            .map_err(|_| AtprotoError::Metadata(format!("the {what} {base:?} is not a URL")))
    }

    /// The DID `handle` (already normalized) resolves to: its
    /// `_atproto.<handle>` TXT record's `did=` value, else the body of
    /// `https://<handle>/.well-known/atproto-did` (trimmed). `did=` records
    /// naming different DIDs are an error, as is a value that is not a
    /// supported DID. Once DNS has answered that there is no record, a
    /// handle whose HTTPS host cannot be reached does not resolve; with no
    /// DNS answer, a handle HTTPS names no DID for is the fetch's failure.
    pub(crate) async fn resolve_handle(&self, handle: &str) -> Result<String, AtprotoError> {
        match self.look_up(handle).await {
            Lookup::Did(did) => Ok(did),
            Lookup::HostSilent => Err(unresolved(handle)),
            Lookup::Nothing(e) | Lookup::Failed(e) => Err(e),
        }
    }

    /// What `handle` (already normalized) resolves to, telling a handle
    /// that names no DID from one that could not be checked.
    async fn look_up(&self, handle: &str) -> Lookup {
        let dns = match self.dns_txt(handle).await {
            Ok(Some(did)) => {
                return match check_did(&did) {
                    Ok(did) => Lookup::Did(did),
                    Err(_) => Lookup::Nothing(unresolved(handle)),
                };
            }
            Ok(None) => Ok(()),
            Err(e @ AtprotoError::Resolve(_)) => return Lookup::Nothing(e),
            // DNS-over-HTTPS failing is not an answer: try HTTPS.
            Err(e) => Err(e),
        };
        match (self.well_known_did(handle).await, dns) {
            (Ok(did), _) => Lookup::Did(did),
            // A record DNS did not answer for may still name one.
            (Err(AtprotoError::Resolve(_)), Err(e)) => Lookup::Failed(e),
            (Err(e @ AtprotoError::Resolve(_)), Ok(())) => Lookup::Nothing(e),
            (Err(AtprotoError::Fetch { .. }), Ok(())) => Lookup::HostSilent,
            (Err(e), _) => Lookup::Failed(e),
        }
    }

    /// The DID `https://<handle>/.well-known/atproto-did` names (trimmed);
    /// [`AtprotoError::Resolve`] when the host answers without one, and
    /// the fetch's error when it does not answer or fails (5xx).
    async fn well_known_did(&self, handle: &str) -> Result<String, AtprotoError> {
        let scheme = if self.cfg.allow_insecure && handle.ends_with(".test") {
            "http"
        } else {
            "https"
        };
        let url = Url::parse(&format!("{scheme}://{handle}/.well-known/atproto-did"))
            .map_err(|_| unresolved(handle))?;
        let res = self.get(url.clone(), "text/plain").await?;
        if res.status >= 500 {
            return Err(AtprotoError::Fetch {
                url: url.to_string(),
                why: format!("answered {}", res.status),
            });
        }
        if res.status != 200 {
            return Err(unresolved(handle));
        }
        let text = String::from_utf8(res.body).map_err(|_| unresolved(handle))?;
        check_did(text.trim()).map_err(|_| unresolved(handle))
    }

    /// The `did=` value of `_atproto.<handle>`'s TXT records, `None` when
    /// there is none; `Err(Resolve)` when they name different DIDs (the
    /// same DID in several records counts once). Only the DNS response
    /// codes NOERROR and NXDOMAIN (`Status`) are an answer: the service
    /// gives HTTP 200 for a lookup that failed too.
    async fn dns_txt(&self, handle: &str) -> Result<Option<String>, AtprotoError> {
        let mut url = self.base(&self.cfg.dns_base, "DNS-over-HTTPS base")?;
        url.query_pairs_mut()
            .append_pair("name", &format!("_atproto.{handle}"))
            .append_pair("type", "TXT");
        let res = self.get(url.clone(), "application/dns-json").await?;
        if res.status != 200 {
            return Err(AtprotoError::Fetch {
                url: url.to_string(),
                why: format!("answered {}", res.status),
            });
        }
        let v: Value = serde_json::from_slice(&res.body).map_err(|_| AtprotoError::Fetch {
            url: url.to_string(),
            why: "the answer is not JSON".into(),
        })?;
        match v["Status"].as_u64() {
            Some(0 | 3) => {}
            status => {
                let why = status.map_or_else(
                    || "the answer has no DNS status".to_string(),
                    |s| format!("the DNS lookup failed (status {s})"),
                );
                return Err(AtprotoError::Fetch {
                    url: url.to_string(),
                    why,
                });
            }
        }
        let mut dids: Vec<String> = v["Answer"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|a| a["type"].as_u64() == Some(16))
            .filter_map(|a| a["data"].as_str())
            .map(txt_text)
            .filter_map(|t| t.strip_prefix("did=").map(str::to_string))
            .collect();
        dids.sort();
        dids.dedup();
        match dids.len() {
            0 => Ok(None),
            1 => Ok(dids.into_iter().next()),
            _ => Err(AtprotoError::Resolve(format!(
                "{handle}'s _atproto records name different DIDs"
            ))),
        }
    }

    /// `did`'s document, checked: its `id` is `did`, and it names a PDS. A
    /// directory or `did:web` host answering 404 or 410 (no such DID, or a
    /// tombstoned one) is [`AtprotoError::Resolve`]; any other failure is
    /// the fetch's.
    pub(crate) async fn did_document(&self, did: &str) -> Result<DidDoc, AtprotoError> {
        let did = check_did(did)?;
        let url = if did.starts_with("did:plc:") {
            let base = self.cfg.plc_base.trim_end_matches('/');
            Url::parse(&format!("{base}/{did}")).map_err(|_| {
                AtprotoError::Metadata(format!("the PLC base {base:?} is not a URL"))
            })?
        } else {
            let host = &did["did:web:".len()..];
            Url::parse(&format!("https://{host}/.well-known/did.json"))
                .map_err(|_| AtprotoError::InvalidIdentifier(did.clone()))?
        };
        let res = self.get(url.clone(), "application/json").await?;
        if matches!(res.status, 404 | 410) {
            return Err(AtprotoError::Resolve(format!("{did} has no DID document")));
        }
        let v = json_of(&url, &res)?;
        if v["id"].as_str() != Some(did.as_str()) {
            return Err(AtprotoError::Resolve(format!(
                "the DID document of {did} names another DID"
            )));
        }
        let handle = v["alsoKnownAs"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter_map(|a| a.strip_prefix("at://"))
            .find_map(|h| normalize_handle(h, self.cfg.allow_insecure).ok());
        let endpoint = v["service"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|s| {
                s["id"]
                    .as_str()
                    .is_some_and(|id| id == "#atproto_pds" || id == format!("{did}#atproto_pds"))
                    && s["type"].as_str() == Some("AtprotoPersonalDataServer")
            })
            .and_then(|s| s["serviceEndpoint"].as_str())
            .ok_or_else(|| {
                AtprotoError::Resolve(format!("the DID document of {did} names no PDS"))
            })?;
        let pds = origin_url(endpoint, "the PDS endpoint")?;
        check_url(&pds, self.cfg.allow_insecure)?;
        Ok(DidDoc { did, handle, pds })
    }

    /// Whether the handle `doc` claims resolves back to its DID.
    pub(crate) async fn verified_handle(&self, doc: &DidDoc) -> HandleCheck {
        let Some(h) = doc.handle.as_deref() else {
            return HandleCheck::Refuted;
        };
        match self.look_up(h).await {
            Lookup::Did(did) if did == doc.did => HandleCheck::Verified(h.to_string()),
            Lookup::Did(_) | Lookup::Nothing(_) => HandleCheck::Refuted,
            Lookup::HostSilent | Lookup::Failed(_) => HandleCheck::Unchecked,
        }
    }

    /// The authorization server of the PDS `pds`: the single entry of its
    /// protected resource metadata's `authorization_servers`, whose
    /// metadata is then read and checked. The metadata's `resource` must be
    /// the PDS's origin exactly (RFC 9728, section 3.3).
    pub(crate) async fn authorization_server(&self, pds: &Url) -> Result<AuthServer, AtprotoError> {
        let url = pds
            .join("/.well-known/oauth-protected-resource")
            .map_err(|_| AtprotoError::Metadata(format!("{pds} is not a base URL")))?;
        let v = self.get_json(url).await?;
        if v["resource"].as_str() != Some(origin(pds).as_str()) {
            return Err(AtprotoError::Metadata(format!(
                "{}: its metadata names another resource",
                origin(pds)
            )));
        }
        let servers = v["authorization_servers"].as_array().ok_or_else(|| {
            AtprotoError::Metadata(format!("{} names no authorization server", origin(pds)))
        })?;
        let [server] = servers.as_slice() else {
            return Err(AtprotoError::Metadata(format!(
                "{} does not name exactly one authorization server",
                origin(pds)
            )));
        };
        let server = server
            .as_str()
            .ok_or_else(|| AtprotoError::Metadata("an authorization server is not a URL".into()))?;
        let server = origin_url(server, "the authorization server")?;
        self.server_metadata(&server).await
    }

    /// The authorization server a sign-in without a hint starts at: the
    /// entryway's protected resource's, else the entryway itself.
    pub(crate) async fn entryway(&self) -> Result<AuthServer, AtprotoError> {
        let url = origin_url(&self.cfg.entryway, "the entryway")?;
        match self.authorization_server(&url).await {
            Ok(a) => Ok(a),
            Err(AtprotoError::Refused { url, why }) => Err(AtprotoError::Refused { url, why }),
            Err(_) => self.server_metadata(&url).await,
        }
    }

    /// The metadata of the authorization server at `server` (a bare
    /// origin), checked: its `issuer` is that origin exactly; it requires
    /// PAR, supports PKCE S256, the `code` response, `authorization_code`,
    /// the `atproto` scope, `iss` in the authorization response, client ID
    /// metadata documents, ES256 DPoP and public clients (token endpoint
    /// auth method `none`); and its endpoints pass the guard.
    pub(crate) async fn server_metadata(&self, server: &Url) -> Result<AuthServer, AtprotoError> {
        check_url(server, self.cfg.allow_insecure)?;
        let want = origin(server);
        let url = server
            .join("/.well-known/oauth-authorization-server")
            .map_err(|_| AtprotoError::Metadata(format!("{want} is not a base URL")))?;
        let v = self.get_json(url).await?;
        let bad = |why: &str| Err(AtprotoError::Metadata(format!("{want}: {why}")));
        if v["issuer"].as_str() != Some(want.as_str()) {
            return bad("its metadata names another issuer");
        }
        let has = |key: &str, val: &str| {
            v[key]
                .as_array()
                .is_some_and(|a| a.iter().any(|x| x.as_str() == Some(val)))
        };
        if v["require_pushed_authorization_requests"] != Value::Bool(true) {
            return bad("it does not require pushed authorization requests");
        }
        if v["authorization_response_iss_parameter_supported"] != Value::Bool(true) {
            return bad("it does not send iss in its authorization responses");
        }
        if v["client_id_metadata_document_supported"] != Value::Bool(true) {
            return bad("it does not support client ID metadata documents");
        }
        if !has("dpop_signing_alg_values_supported", "ES256") {
            return bad("it does not support ES256 DPoP proofs");
        }
        if !has("code_challenge_methods_supported", "S256") {
            return bad("it does not support PKCE S256");
        }
        if !has("response_types_supported", "code") {
            return bad("it does not support the code response type");
        }
        if !has("grant_types_supported", "authorization_code") {
            return bad("it does not support the authorization_code grant");
        }
        if !has("scopes_supported", "atproto") {
            return bad("it does not support the atproto scope");
        }
        if !has("token_endpoint_auth_methods_supported", "none") {
            return bad("it does not accept public clients");
        }
        let endpoint = |key: &str| -> Result<Url, AtprotoError> {
            let raw = v[key]
                .as_str()
                .ok_or_else(|| AtprotoError::Metadata(format!("{want}: no {key}")))?;
            let u = Url::parse(raw)
                .map_err(|_| AtprotoError::Metadata(format!("{want}: {key} is not a URL")))?;
            check_url(&u, self.cfg.allow_insecure)?;
            Ok(u)
        };
        Ok(AuthServer {
            issuer: want.clone(),
            authorization_endpoint: endpoint("authorization_endpoint")?,
            token_endpoint: endpoint("token_endpoint")?,
            par_endpoint: endpoint("pushed_authorization_request_endpoint")?,
        })
    }

    /// The AppView's public profile of `did`: its display name and avatar
    /// URL (`https` only), each when present (neither when the AppView
    /// answers 400 or 404: it knows no such profile); `None` when the
    /// profile could not be read.
    pub(crate) async fn profile(&self, did: &str) -> Option<(Option<String>, Option<String>)> {
        let base = self.cfg.appview_base.trim_end_matches('/');
        let mut url = Url::parse(&format!("{base}/xrpc/app.bsky.actor.getProfile")).ok()?;
        url.query_pairs_mut().append_pair("actor", did);
        let res = self.get(url.clone(), "application/json").await.ok()?;
        if matches!(res.status, 400 | 404) {
            return Some((None, None));
        }
        let v = json_of(&url, &res).ok()?;
        if v["did"].as_str().is_some_and(|d| d != did) {
            return None;
        }
        let name = v["displayName"]
            .as_str()
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .map(|n| n.chars().take(640).collect());
        let avatar = v["avatar"]
            .as_str()
            .filter(|a| Url::parse(a).is_ok_and(|u| u.scheme() == "https"))
            .map(str::to_string);
        Some((name, avatar))
    }
}

fn unresolved(handle: &str) -> AtprotoError {
    AtprotoError::Resolve(format!("{handle} does not resolve to a DID"))
}

/// A TXT record's text as DNS-over-HTTPS JSON gives it: each quoted
/// string unquoted and joined (`"a" "b"` is `ab`), or the data as it is
/// when unquoted.
fn txt_text(data: &str) -> String {
    let d = data.trim();
    if !d.starts_with('"') {
        return d.to_string();
    }
    let mut out = String::new();
    let mut inside = false;
    let mut chars = d.chars();
    while let Some(c) = chars.next() {
        match (c, inside) {
            ('"', _) => inside = !inside,
            ('\\', true) => {
                if let Some(n) = chars.next() {
                    out.push(n);
                }
            }
            (c, true) => out.push(c),
            _ => {}
        }
    }
    out
}
