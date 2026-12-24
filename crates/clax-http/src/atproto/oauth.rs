//! The OAuth client: the client ID and its metadata, [`Atproto::start`]
//! (resolution, PAR) and [`Atproto::finish`] (callback checks, the code
//! exchange, the authority check, the profile).

use super::dpop::DpopKey;
use super::fetch::{Method, Request, Response};
use super::resolve::{DidDoc, HandleCheck, check_did, normalize_handle};
use super::{Atproto, AtprotoError, MAX_QUOTE, quoted, seal};
use clax_core::secret::{base64url, constant_time_eq, random_bytes};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use url::Url;

/// The callback's path on the public origin.
pub const CALLBACK_PATH: &str = "/auth/bluesky/callback";
/// Where the client metadata document is served on the public origin; its
/// URL is the client ID.
pub const CLIENT_METADATA_PATH: &str = "/oauth/client-metadata.json";
/// How long a sign-in may take between [`Atproto::start`] and
/// [`Atproto::finish`].
pub const FLOW_TTL_SECS: i64 = 600;
/// The longest `extra` [`Atproto::start`] carries through a flow, in
/// bytes, so the sealed flow state stays cookie-sized.
pub const MAX_EXTRA: usize = 1024;

/// The client a public origin signs in as.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Client {
    pub client_id: String,
    pub redirect_uri: String,
}

impl Client {
    /// The client of `public_origin`: on `https`, the client ID is the
    /// origin's [`CLIENT_METADATA_PATH`] and the redirect URI its
    /// [`CALLBACK_PATH`]. On `http://localhost`, `http://127.0.0.1` or
    /// `http://[::1]` (any port) it is atproto's loopback client,
    /// `http://localhost?redirect_uri=…&scope=atproto`, whose redirect URI
    /// is `http://127.0.0.1:<port>` and [`CALLBACK_PATH`] (a loopback
    /// redirect may not name `localhost`), so the browser comes back on
    /// `127.0.0.1`.
    ///
    /// # Errors
    /// [`AtprotoError::InvalidOrigin`] for any other origin.
    pub fn for_origin(public_origin: &str) -> Result<Client, AtprotoError> {
        let bad = || AtprotoError::InvalidOrigin(public_origin.to_string());
        let url = Url::parse(public_origin.trim()).map_err(|_| bad())?;
        let origin = super::resolve::origin(&url);
        match url.scheme() {
            "https" if url.host().is_some() => Ok(Client {
                client_id: format!("{origin}{CLIENT_METADATA_PATH}"),
                redirect_uri: format!("{origin}{CALLBACK_PATH}"),
            }),
            "http" if matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]")) => {
                let port = url.port().map(|p| format!(":{p}")).unwrap_or_default();
                let redirect_uri = format!("http://127.0.0.1{port}{CALLBACK_PATH}");
                let query = url::form_urlencoded::Serializer::new(String::new())
                    .append_pair("redirect_uri", &redirect_uri)
                    .append_pair("scope", "atproto")
                    .finish();
                Ok(Client {
                    client_id: format!("http://localhost?{query}"),
                    redirect_uri,
                })
            }
            _ => Err(bad()),
        }
    }
}

/// The client metadata document of the `https` origin `public_origin`
/// (served at [`CLIENT_METADATA_PATH`]): what AT Protocol OAuth requires
/// of a public client (`token_endpoint_auth_method` `none`) with
/// DPoP-bound tokens, the `atproto` scope, the `authorization_code` grant
/// and the `code` response, redirecting to [`CALLBACK_PATH`].
///
/// # Errors
/// [`AtprotoError::InvalidOrigin`] when `public_origin` is not `https`
/// (a loopback client has no document).
pub fn client_metadata(public_origin: &str) -> Result<Value, AtprotoError> {
    let client = Client::for_origin(public_origin)?;
    if !client.client_id.starts_with("https://") {
        return Err(AtprotoError::InvalidOrigin(public_origin.to_string()));
    }
    Ok(json!({
        "client_id": client.client_id,
        "redirect_uris": [client.redirect_uri],
        "scope": "atproto",
        "grant_types": ["authorization_code"],
        "response_types": ["code"],
        "token_endpoint_auth_method": "none",
        "dpop_bound_access_tokens": true,
    }))
}

/// A started sign-in: where to send the browser, and the flow state to
/// keep in a cookie until the callback (sealed: opaque, ASCII, cookie-safe,
/// well under 3,500 bytes).
#[derive(Clone, PartialEq, Eq)]
pub struct Started {
    pub authorize_url: String,
    pub flow: String,
}

impl std::fmt::Debug for Started {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Started")
            .field("authorize_url", &self.authorize_url)
            .finish_non_exhaustive()
    }
}

/// The callback's query parameters. Its [`Debug`] shows `iss` and
/// `error`, and only whether `code` and `state` are there.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Callback {
    pub code: Option<String>,
    pub state: Option<String>,
    pub iss: Option<String>,
    pub error: Option<String>,
}

impl std::fmt::Debug for Callback {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Callback")
            .field("code", &self.code.as_ref().map(|_| "…"))
            .field("state", &self.state.as_ref().map(|_| "…"))
            .field("iss", &self.iss)
            .field("error", &self.error)
            .finish()
    }
}

/// An AT Protocol account the sign-in proved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedAtproto {
    /// The account's DID: the identity's subject.
    pub did: String,
    /// The handle, only when the DID document claims it and it resolves
    /// back to the DID.
    pub handle: Option<String>,
    /// Whether the handle the DID document claims could not be checked
    /// (DNS or its host did not answer in time). [`Self::handle`] is then
    /// `None` without meaning the account has none: a handle verified
    /// earlier still stands.
    pub handle_unchecked: bool,
    /// The authorization server that answered (its issuer).
    pub issuer: String,
    /// The account's PDS (an origin).
    pub pds: String,
    /// From the public profile, when it could be read.
    pub display_name: Option<String>,
    pub avatar_url: Option<String>,
    /// Whether the public profile could not be read. The two fields above
    /// are then `None` without meaning the profile has neither.
    pub profile_unchecked: bool,
    /// What the caller gave [`Atproto::start`] to carry through the flow.
    pub extra: String,
}

/// The flow state, sealed between start and finish (short keys keep the
/// cookie small).
#[derive(Serialize, Deserialize)]
struct Flow {
    #[serde(rename = "s")]
    state: String,
    #[serde(rename = "v")]
    verifier: String,
    /// The DPoP key's PKCS#8 document, base64url.
    #[serde(rename = "k")]
    key: String,
    /// The last DPoP nonce the authorization server gave.
    #[serde(rename = "n", default, skip_serializing_if = "Option::is_none")]
    nonce: Option<String>,
    #[serde(rename = "i")]
    issuer: String,
    #[serde(rename = "t")]
    token_endpoint: String,
    /// The DID the sign-in started for, when it named an account.
    #[serde(rename = "d", default, skip_serializing_if = "Option::is_none")]
    did: Option<String>,
    #[serde(rename = "c")]
    client_id: String,
    #[serde(rename = "r")]
    redirect_uri: String,
    /// Unix seconds.
    #[serde(rename = "e")]
    expires: i64,
    #[serde(rename = "x", default)]
    extra: String,
}

/// The PKCE S256 challenge of `verifier`.
pub(crate) fn challenge(verifier: &str) -> String {
    base64url(&Sha256::digest(verifier.as_bytes()))
}

/// Longest `error` code taken from a server, in bytes.
const MAX_ERROR_CODE: usize = 64;

/// Whether `code` is an OAuth `error` value (RFC 6749, section 5.2: ASCII
/// without control characters, `"` and `\`) of a length worth keeping.
fn is_error_code(code: &str) -> bool {
    (1..=MAX_ERROR_CODE).contains(&code.len())
        && code
            .bytes()
            .all(|b| matches!(b, 0x20..=0x21 | 0x23..=0x5b | 0x5d..=0x7e))
}

/// The `error` (and `error_description`) of an authorization server's
/// JSON answer: the code when it is one ([`is_error_code`]), else the HTTP
/// status, and the description on one line, cut to [`MAX_QUOTE`].
pub(super) fn oauth_error(res: &Response) -> (String, Option<String>) {
    let v: Value = serde_json::from_slice(&res.body).unwrap_or(Value::Null);
    (
        v["error"]
            .as_str()
            .filter(|e| is_error_code(e))
            .map_or_else(|| format!("HTTP {}", res.status), str::to_string),
        v["error_description"]
            .as_str()
            .map(|d| quoted(d, MAX_QUOTE)),
    )
}

/// Whether `res` asks for (another) DPoP nonce.
fn wants_nonce(res: &Response) -> bool {
    matches!(res.status, 400 | 401)
        && (oauth_error(res).0 == "use_dpop_nonce"
            || res
                .header("www-authenticate")
                .is_some_and(|w| w.contains("use_dpop_nonce")))
}

impl Atproto {
    /// Posts `form` to `url` with a DPoP proof made by `key` at `now`,
    /// carrying `nonce` when known; when the server asks for a nonce it
    /// gives, posts once more with that one. Answers the response (which
    /// must carry a `DPoP-Nonce`) and the nonce it gave.
    async fn dpop_post(
        &self,
        step: &'static str,
        key: &DpopKey,
        url: &Url,
        form: &[(&str, &str)],
        mut nonce: Option<String>,
        now: i64,
    ) -> Result<(Response, String), AtprotoError> {
        let body = url::form_urlencoded::Serializer::new(String::new())
            .extend_pairs(form)
            .finish()
            .into_bytes();
        let mut retried = false;
        loop {
            let proof = key.proof("POST", url, now, nonce.as_deref())?;
            let res = self
                .resolver()
                .send(Request {
                    method: Method::Post,
                    url: url.clone(),
                    headers: vec![
                        (
                            "content-type".into(),
                            "application/x-www-form-urlencoded".into(),
                        ),
                        ("accept".into(), "application/json".into()),
                        ("dpop".into(), proof),
                    ],
                    body: Some(body.clone()),
                })
                .await?;
            let given = res.header("dpop-nonce").map(str::to_string);
            if wants_nonce(&res) {
                match given {
                    Some(n) if !retried && nonce.as_deref() != Some(n.as_str()) => {
                        nonce = Some(n);
                        retried = true;
                        continue;
                    }
                    _ => {
                        return Err(AtprotoError::OAuth {
                            step,
                            error: "use_dpop_nonce".into(),
                            description: Some("the server asked for a DPoP nonce again".into()),
                        });
                    }
                }
            }
            if !(200..300).contains(&res.status) {
                let (error, description) = oauth_error(&res);
                return Err(AtprotoError::OAuth {
                    step,
                    error,
                    description,
                });
            }
            let Some(given) = given else {
                return Err(AtprotoError::OAuth {
                    step,
                    error: "no_dpop_nonce".into(),
                    description: Some("the answer carries no DPoP-Nonce".into()),
                });
            };
            return Ok((res, given));
        }
    }

    /// Starts a sign-in as `client` for the account `hint` names (a handle,
    /// with or without `@`, or a DID), or at [`super::Config::entryway`]
    /// when there is none: resolves it to its authorization server, pushes
    /// the authorization request (PKCE S256, `state`, `login_hint`, DPoP
    /// with a fresh key, one nonce retry), and seals the flow (with
    /// `extra`, which [`Atproto::finish`] gives back) under the daemon
    /// token `token`, to expire [`FLOW_TTL_SECS`] after `now` (Unix
    /// seconds, which also dates the DPoP proofs). All of it takes at most
    /// [`super::Config::step_timeout`].
    ///
    /// # Errors
    /// [`AtprotoError::ExtraTooLong`] for an `extra` over [`MAX_EXTRA`]
    /// bytes; [`AtprotoError::TimedOut`] past the deadline; else an [`AtprotoError`] naming the step that failed.
    pub async fn start(
        &self,
        client: &Client,
        hint: Option<&str>,
        token: &str,
        now: i64,
        extra: &str,
    ) -> Result<Started, AtprotoError> {
        if extra.len() > MAX_EXTRA {
            return Err(AtprotoError::ExtraTooLong);
        }
        clax_rt::time::timeout(
            self.config.step_timeout,
            self.push(client, hint, token, now, extra),
        )
        .await
        .map_err(|_| AtprotoError::TimedOut("start"))?
    }

    /// [`Atproto::start`], without its deadline.
    async fn push(
        &self,
        client: &Client,
        hint: Option<&str>,
        token: &str,
        now: i64,
        extra: &str,
    ) -> Result<Started, AtprotoError> {
        let r = self.resolver();
        let hint = hint.map(str::trim).filter(|h| !h.is_empty());
        let (did, login_hint, server) = match hint {
            Some(h) => {
                let (did, login_hint) = if h.starts_with("did:") {
                    let did = check_did(h)?;
                    (did.clone(), did)
                } else {
                    let handle = normalize_handle(h, self.config.allow_insecure)?;
                    (r.resolve_handle(&handle).await?, handle)
                };
                let doc = r.did_document(&did).await?;
                let server = r.authorization_server(&doc.pds).await?;
                (Some(did), Some(login_hint), server)
            }
            None => (None, None, r.entryway().await?),
        };
        let key = DpopKey::generate()?;
        let state = base64url(&random_bytes::<16>());
        let verifier = base64url(&random_bytes::<32>());
        let challenge = challenge(&verifier);
        let mut form = vec![
            ("client_id", client.client_id.as_str()),
            ("response_type", "code"),
            ("code_challenge", challenge.as_str()),
            ("code_challenge_method", "S256"),
            ("state", state.as_str()),
            ("redirect_uri", client.redirect_uri.as_str()),
            ("scope", "atproto"),
        ];
        if let Some(h) = &login_hint {
            form.push(("login_hint", h.as_str()));
        }
        let (res, nonce) = self
            .dpop_post("PAR", &key, &server.par_endpoint, &form, None, now)
            .await?;
        let v: Value = serde_json::from_slice(&res.body).unwrap_or(Value::Null);
        let request_uri = v["request_uri"]
            .as_str()
            .filter(|u| !u.is_empty())
            .ok_or_else(|| AtprotoError::OAuth {
                step: "PAR",
                error: "no_request_uri".into(),
                description: None,
            })?;
        let mut authorize = server.authorization_endpoint.clone();
        authorize
            .query_pairs_mut()
            .append_pair("client_id", &client.client_id)
            .append_pair("request_uri", request_uri);
        let flow = Flow {
            state,
            verifier,
            key: base64url(key.pkcs8()),
            nonce: Some(nonce),
            issuer: server.issuer,
            token_endpoint: server.token_endpoint.to_string(),
            did,
            client_id: client.client_id.clone(),
            redirect_uri: client.redirect_uri.clone(),
            expires: now + FLOW_TTL_SECS,
            extra: extra.to_string(),
        };
        let plain = serde_json::to_vec(&flow).map_err(|_| AtprotoError::FlowInvalid)?;
        Ok(Started {
            authorize_url: authorize.to_string(),
            flow: seal::seal(token, &plain)?,
        })
    }

    /// Finishes the sign-in whose sealed flow state is `flow` with the
    /// callback `cb`, at `now` (Unix seconds): opens the flow under the
    /// daemon token `token` (not expired), checks `state` and `iss`
    /// against it, exchanges the code (PKCE verifier, DPoP, one nonce
    /// retry), and verifies authority (see the module docs) before
    /// answering the account. The tokens are dropped here. Proving the
    /// account takes at most [`super::Config::step_timeout`]; its handle
    /// and profile, which prove nothing, are then read side by side for at
    /// most [`super::Config::display_timeout`], and one that does not come
    /// is answered as unchecked.
    ///
    /// The flow state is not single-use by itself: the caller clears its
    /// cookie, and the authorization server refuses a code twice.
    ///
    /// # Errors
    /// An [`AtprotoError`] naming the check or step that failed.
    pub async fn finish(
        &self,
        flow: &str,
        token: &str,
        now: i64,
        cb: &Callback,
    ) -> Result<VerifiedAtproto, AtprotoError> {
        let (flow, doc) =
            clax_rt::time::timeout(self.config.step_timeout, self.prove(flow, token, now, cb))
                .await
                .map_err(|_| AtprotoError::TimedOut("finish"))??;
        let r = self.resolver();
        let limit = self.config.display_timeout;
        let (handle, profile) = futures::future::join(
            clax_rt::time::timeout(limit, r.verified_handle(&doc)),
            clax_rt::time::timeout(limit, r.profile(&doc.did)),
        )
        .await;
        let (handle, handle_unchecked) = match handle {
            Ok(HandleCheck::Verified(h)) => (Some(h), false),
            Ok(HandleCheck::Refuted) => (None, false),
            Ok(HandleCheck::Unchecked) | Err(_) => (None, true),
        };
        let profile = profile.ok().flatten();
        let profile_unchecked = profile.is_none();
        let (display_name, avatar_url) = profile.unwrap_or_default();
        Ok(VerifiedAtproto {
            did: doc.did,
            handle,
            handle_unchecked,
            issuer: flow.issuer,
            pds: super::resolve::origin(&doc.pds),
            display_name,
            avatar_url,
            profile_unchecked,
            extra: flow.extra,
        })
    }

    /// Checks the callback `cb` against the sealed `flow`, exchanges the
    /// code and verifies authority ([`Atproto::finish`]): the flow, and
    /// the DID document of the account it proved.
    async fn prove(
        &self,
        flow: &str,
        token: &str,
        now: i64,
        cb: &Callback,
    ) -> Result<(Flow, DidDoc), AtprotoError> {
        let plain = seal::open(token, flow)?;
        let flow: Flow = serde_json::from_slice(&plain).map_err(|_| AtprotoError::FlowInvalid)?;
        if now >= flow.expires {
            return Err(AtprotoError::FlowExpired);
        }
        let state = cb.state.as_deref().unwrap_or_default();
        if state.is_empty() || !constant_time_eq(state.as_bytes(), flow.state.as_bytes()) {
            return Err(AtprotoError::StateMismatch);
        }
        // RFC 9207: an error response carries `iss` too, and is the flow's
        // only once its `iss` is.
        if cb.iss.as_deref() != Some(flow.issuer.as_str()) {
            return Err(AtprotoError::IssuerMismatch);
        }
        if let Some(e) = &cb.error {
            return Err(AtprotoError::Denied(e.clone()));
        }
        let code = cb
            .code
            .as_deref()
            .filter(|c| !c.is_empty())
            .ok_or_else(|| AtprotoError::Denied("no code".into()))?;
        let key = DpopKey::from_pkcs8(
            &base64::Engine::decode(&base64::engine::general_purpose::URL_SAFE_NO_PAD, &flow.key)
                .map_err(|_| AtprotoError::FlowInvalid)?,
        )?;
        let token_endpoint =
            Url::parse(&flow.token_endpoint).map_err(|_| AtprotoError::FlowInvalid)?;
        let form = [
            ("grant_type", "authorization_code"),
            ("code", code),
            ("redirect_uri", flow.redirect_uri.as_str()),
            ("code_verifier", flow.verifier.as_str()),
            ("client_id", flow.client_id.as_str()),
        ];
        let (res, _) = self
            .dpop_post(
                "token",
                &key,
                &token_endpoint,
                &form,
                flow.nonce.clone(),
                now,
            )
            .await?;
        let sub = {
            // The answer holds the tokens: only `sub`, `scope` and
            // `token_type` leave this block.
            let v: Value = serde_json::from_slice(&res.body).unwrap_or(Value::Null);
            let bad = |why: &str| AtprotoError::OAuth {
                step: "token",
                error: "invalid_token_response".into(),
                description: Some(why.into()),
            };
            if !v["token_type"]
                .as_str()
                .is_some_and(|t| t.eq_ignore_ascii_case("DPoP"))
            {
                return Err(bad("the token is not DPoP-bound"));
            }
            if !v["scope"]
                .as_str()
                .is_some_and(|s| s.split(' ').any(|s| s == "atproto"))
            {
                return Err(bad("the scope lacks atproto"));
            }
            let sub = v["sub"].as_str().ok_or_else(|| bad("no sub"))?;
            check_did(sub).map_err(|_| bad("the sub is not a supported DID"))?
        };
        drop(res);
        if let Some(want) = &flow.did
            && *want != sub
        {
            return Err(AtprotoError::Authority(format!(
                "signed in as {sub}, not {want}"
            )));
        }
        let r = self.resolver();
        let doc = r.did_document(&sub).await?;
        let server = r.authorization_server(&doc.pds).await?;
        if server.issuer != flow.issuer {
            return Err(AtprotoError::Authority(format!(
                "{sub}'s authorization server is {}, not {}",
                server.issuer, flow.issuer
            )));
        }
        Ok((flow, doc))
    }
}
