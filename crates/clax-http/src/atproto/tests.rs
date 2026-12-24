//! AT Protocol sign-in against a fake network: a DNS-over-HTTPS API, the
//! PLC directory, PDSes, authorization servers (PAR, DPoP nonces, PKCE,
//! single-use codes) and the AppView, all in one [`Fake`] behind the
//! [`Fetch`] seam. No sockets, no sleeps; time is the fixed [`NOW`].

use super::*;
use crate::atproto::dpop::DpopKey;
use base64::Engine as _;
use ring::signature::{ECDSA_P256_SHA256_FIXED, UnparsedPublicKey};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use url::Url;

pub(crate) const NOW: i64 = 1_800_000_000;
pub(crate) const TOKEN: &str = "the-daemon-token";
pub(crate) const ALICE: &str = "did:plc:ewvi7nxzyoun6zhxrhs64oiz";
pub(crate) const MALLORY: &str = "did:plc:mallorymallorymallory234";
pub(crate) const AUTH: &str = "https://auth.example.com";
pub(crate) const AUTH2: &str = "https://auth2.example.com";
pub(crate) const PDS: &str = "https://pds.example.com";
pub(crate) const PDS2: &str = "https://pds2.example.com";
pub(crate) const ORIGIN: &str = "https://clax.example.org";
const SECRET_TOKENS: [&str; 2] = ["secret-access-token", "secret-refresh-token"];

fn b64(s: &str) -> Vec<u8> {
    base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(s)
        .expect("base64url")
}

pub(crate) fn doc(did: &str, handles: &[&str], pds: &str) -> Value {
    json!({
        "@context": ["https://www.w3.org/ns/did/v1"],
        "id": did,
        "alsoKnownAs": handles,
        "service": [{"id": "#atproto_pds", "type": "AtprotoPersonalDataServer", "serviceEndpoint": pds}],
    })
}

fn meta(issuer: &str) -> Value {
    json!({
        "issuer": issuer,
        "authorization_endpoint": format!("{issuer}/oauth/authorize"),
        "token_endpoint": format!("{issuer}/oauth/token"),
        "pushed_authorization_request_endpoint": format!("{issuer}/oauth/par"),
        "require_pushed_authorization_requests": true,
        "authorization_response_iss_parameter_supported": true,
        "client_id_metadata_document_supported": true,
        "dpop_signing_alg_values_supported": ["ES256"],
        "code_challenge_methods_supported": ["S256"],
        "response_types_supported": ["code"],
        "grant_types_supported": ["authorization_code", "refresh_token"],
        "scopes_supported": ["atproto", "transition:generic"],
        "token_endpoint_auth_methods_supported": ["none", "private_key_jwt"],
    })
}

pub(crate) fn prm(pds: &str, server: &str) -> Value {
    json!({"resource": pds, "authorization_servers": [server]})
}

pub(crate) type Form = HashMap<String, String>;
/// An edit to a server's JSON answer.
type Change = Box<dyn Fn(&mut Value) + Send>;

/// The fake network's state.
pub(crate) struct World {
    /// `_atproto.<handle>` → its TXT records' data, as DNS-over-HTTPS
    /// JSON quotes them.
    doh: HashMap<String, Vec<String>>,
    /// Host → the body of its `/.well-known/atproto-did`.
    well_known_did: HashMap<String, String>,
    /// URL → DID document.
    docs: HashMap<String, Value>,
    /// Origin → protected resource metadata.
    pub(crate) prm: HashMap<String, Value>,
    /// Origin → authorization server metadata.
    meta: HashMap<String, Value>,
    /// DID → AppView profile.
    profiles: HashMap<String, Value>,
    /// The nonce every authorization server currently wants.
    nonce: String,
    par_always_wants_nonce: bool,
    /// `request_uri` → the PAR's form and its DPoP key's thumbprint.
    pars: HashMap<String, (Form, String)>,
    codes: HashMap<String, (Form, String)>,
    /// The `sub` token answers carry.
    pub(crate) token_sub: String,
    /// An edit to every token answer.
    token_change: Option<Change>,
    /// Whether token answers lack their `DPoP-Nonce`.
    token_without_nonce: bool,
    /// The body of every DNS-over-HTTPS answer, in place of `doh`'s.
    dns_answer: Option<Value>,
    jtis: HashSet<String>,
    /// Every request: method and URL.
    log: Vec<(String, String)>,
    /// Each DPoP proof that failed verification, and why.
    bad_proofs: Vec<String>,
    issued: usize,
    /// Hosts that answer nothing: a fetch of one fails as a connection
    /// does.
    pub(crate) down: HashSet<String>,
    /// Hosts that take a request and never answer it.
    silent: HashSet<String>,
}

impl World {
    pub(crate) fn standard() -> World {
        let mut w = World {
            doh: HashMap::new(),
            well_known_did: HashMap::new(),
            docs: HashMap::new(),
            prm: HashMap::new(),
            meta: HashMap::new(),
            profiles: HashMap::new(),
            nonce: "nonce-1".into(),
            par_always_wants_nonce: false,
            pars: HashMap::new(),
            codes: HashMap::new(),
            down: HashSet::new(),
            silent: HashSet::new(),
            token_sub: ALICE.into(),
            token_change: None,
            token_without_nonce: false,
            dns_answer: None,
            jtis: HashSet::new(),
            log: Vec::new(),
            bad_proofs: Vec::new(),
            issued: 0,
        };
        w.doh.insert(
            "_atproto.alice.example.com".into(),
            vec![format!("\"did={ALICE}\"")],
        );
        w.docs.insert(
            format!("https://plc.directory/{ALICE}"),
            doc(ALICE, &["at://alice.example.com"], PDS),
        );
        w.docs.insert(
            format!("https://plc.directory/{MALLORY}"),
            doc(MALLORY, &["at://mallory.example.net"], PDS2),
        );
        w.doh.insert(
            "_atproto.mallory.example.net".into(),
            vec![format!("\"did={MALLORY}\"")],
        );
        w.prm.insert(PDS.into(), prm(PDS, AUTH));
        w.prm.insert(PDS2.into(), prm(PDS2, AUTH2));
        w.prm.insert(
            "https://bsky.social".into(),
            prm("https://bsky.social", AUTH),
        );
        w.meta.insert(AUTH.into(), meta(AUTH));
        w.meta.insert(AUTH2.into(), meta(AUTH2));
        w.profiles.insert(
            ALICE.into(),
            json!({"did": ALICE, "handle": "alice.example.com", "displayName": "Alice", "avatar": "https://cdn.example.com/alice.jpg"}),
        );
        w
    }

    /// The thumbprint-like key of a valid DPoP proof for a `POST` to
    /// `url`, and its nonce; `Err` says why it is not valid.
    fn check_proof(&mut self, proof: &str, url: &Url) -> Result<(String, Option<String>), String> {
        let parts: Vec<&str> = proof.split('.').collect();
        let [h, p, s] = parts.as_slice() else {
            return Err("not a JWS".into());
        };
        let header: Value = serde_json::from_slice(&b64(h)).map_err(|e| e.to_string())?;
        let claims: Value = serde_json::from_slice(&b64(p)).map_err(|e| e.to_string())?;
        if header["typ"] != "dpop+jwt" || header["alg"] != "ES256" {
            return Err(format!("header {header}"));
        }
        let jwk = &header["jwk"];
        if jwk["kty"] != "EC" || jwk["crv"] != "P-256" || jwk.get("d").is_some() {
            return Err(format!("jwk {jwk}"));
        }
        let mut point = vec![4u8];
        point.extend(b64(jwk["x"].as_str().unwrap_or_default()));
        point.extend(b64(jwk["y"].as_str().unwrap_or_default()));
        UnparsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, &point)
            .verify(format!("{h}.{p}").as_bytes(), &b64(s))
            .map_err(|_| "the signature does not verify".to_string())?;
        let mut htu = url.clone();
        htu.set_query(None);
        if claims["htm"] != "POST" || claims["htu"] != htu.as_str() || claims["iat"] != NOW {
            return Err(format!("claims {claims}"));
        }
        let jti = claims["jti"].as_str().unwrap_or_default().to_string();
        if jti.len() < 16 || !self.jtis.insert(jti) {
            return Err("a missing or replayed jti".into());
        }
        Ok((
            format!("{}.{}", jwk["x"], jwk["y"]),
            claims["nonce"].as_str().map(str::to_string),
        ))
    }

    fn json(status: u16, v: &Value) -> Response {
        Response {
            status,
            headers: vec![("content-type".into(), "application/json".into())],
            body: v.to_string().into_bytes(),
        }
    }

    fn with_nonce(&self, mut r: Response) -> Response {
        r.headers.push(("dpop-nonce".into(), self.nonce.clone()));
        r
    }

    fn route(&mut self, req: &Request) -> Response {
        let url = &req.url;
        self.log.push((req.method.as_str().into(), url.to_string()));
        let origin = url.origin().ascii_serialization();
        let host = url.host_str().unwrap_or_default().to_string();
        let query: Form = url.query_pairs().into_owned().collect();
        let not_found = Response {
            status: 404,
            ..Response::default()
        };
        match (req.method, host.as_str(), url.path()) {
            (Method::Get, "cloudflare-dns.com", "/dns-query") => {
                if let Some(v) = &self.dns_answer {
                    return Self::json(200, v);
                }
                let name = query.get("name").cloned().unwrap_or_default();
                match self.doh.get(&name) {
                    Some(records) => {
                        let answer: Vec<Value> = records
                            .iter()
                            .map(|d| json!({"name": name, "type": 16, "TTL": 300, "data": d}))
                            .collect();
                        Self::json(200, &json!({"Status": 0, "Answer": answer}))
                    }
                    None => Self::json(200, &json!({"Status": 3})),
                }
            }
            (Method::Get, _, "/.well-known/atproto-did") => match self.well_known_did.get(&host) {
                Some(b) => Response {
                    status: 200,
                    headers: vec![],
                    body: b.clone().into_bytes(),
                },
                None => not_found,
            },
            (Method::Get, _, "/.well-known/oauth-protected-resource") => self
                .prm
                .get(&origin)
                .map_or(not_found, |v| Self::json(200, v)),
            (Method::Get, _, "/.well-known/oauth-authorization-server") => self
                .meta
                .get(&origin)
                .map_or(not_found, |v| Self::json(200, v)),
            (Method::Get, "public.api.bsky.app", "/xrpc/app.bsky.actor.getProfile") => {
                let actor = query.get("actor").cloned().unwrap_or_default();
                self.profiles
                    .get(&actor)
                    .map_or(not_found, |v| Self::json(200, v))
            }
            (Method::Post, _, "/oauth/par" | "/oauth/token") if self.meta.contains_key(&origin) => {
                self.authorization_server(req, url.path() == "/oauth/par")
            }
            (Method::Get, _, _) => self
                .docs
                .get(url.as_str())
                .map_or(not_found, |v| Self::json(200, v)),
            _ => not_found,
        }
    }

    fn authorization_server(&mut self, req: &Request, par: bool) -> Response {
        let proof = req
            .headers
            .iter()
            .find(|(k, _)| k == "dpop")
            .map(|(_, v)| v.clone())
            .unwrap_or_default();
        let (jkt, nonce) = match self.check_proof(&proof, &req.url) {
            Ok(x) => x,
            Err(why) => {
                self.bad_proofs.push(why);
                return Self::json(400, &json!({"error": "invalid_dpop_proof"}));
            }
        };
        if (par && self.par_always_wants_nonce) || nonce.as_deref() != Some(self.nonce.as_str()) {
            let r = Self::json(400, &json!({"error": "use_dpop_nonce"}));
            return self.with_nonce(r);
        }
        let form: Form = url::form_urlencoded::parse(req.body.as_deref().unwrap_or_default())
            .into_owned()
            .collect();
        let f = |k: &str| form.get(k).map(String::as_str).unwrap_or_default();
        self.issued += 1;
        if par {
            let ok = f("response_type") == "code"
                && f("code_challenge_method") == "S256"
                && f("scope") == "atproto"
                && !f("state").is_empty()
                && !f("code_challenge").is_empty()
                && !f("client_id").is_empty()
                && !f("redirect_uri").is_empty();
            if !ok {
                return Self::json(400, &json!({"error": "invalid_request"}));
            }
            let uri = format!("urn:ietf:params:oauth:request_uri:req-{}", self.issued);
            self.pars.insert(uri.clone(), (form, jkt));
            let r = Self::json(201, &json!({"request_uri": uri, "expires_in": 60}));
            return self.with_nonce(r);
        }
        let Some((par_form, par_jkt)) = self.codes.remove(f("code")) else {
            return self.with_nonce(Self::json(400, &json!({"error": "invalid_grant"})));
        };
        let pf = |k: &str| par_form.get(k).map(String::as_str).unwrap_or_default();
        if f("grant_type") != "authorization_code"
            || oauth::challenge(f("code_verifier")) != pf("code_challenge")
            || f("redirect_uri") != pf("redirect_uri")
            || f("client_id") != pf("client_id")
        {
            return self.with_nonce(Self::json(400, &json!({"error": "invalid_grant"})));
        }
        if jkt != par_jkt {
            return self.with_nonce(Self::json(400, &json!({"error": "invalid_dpop_proof"})));
        }
        let mut answer = json!({
            "access_token": SECRET_TOKENS[0],
            "refresh_token": SECRET_TOKENS[1],
            "token_type": "DPoP",
            "scope": "atproto",
            "expires_in": 3600,
            "sub": self.token_sub,
        });
        if let Some(change) = &self.token_change {
            change(&mut answer);
        }
        let r = Self::json(200, &answer);
        if self.token_without_nonce {
            return r;
        }
        self.with_nonce(r)
    }

    /// The person approves the pushed request `request_uri`: its code.
    pub(crate) fn approve(&mut self, request_uri: &str) -> (String, Form) {
        let (form, jkt) = self.pars.remove(request_uri).expect("a pushed request");
        self.issued += 1;
        let code = format!("code-{}", self.issued);
        self.codes.insert(code.clone(), (form.clone(), jkt));
        (code, form)
    }

    fn count(&self, path: &str) -> usize {
        self.log.iter().filter(|(_, u)| u.contains(path)).count()
    }
}

pub(crate) struct Fake(pub(crate) Mutex<World>);

#[async_trait::async_trait]
impl Fetch for Fake {
    async fn fetch(&self, req: Request, max_body: usize) -> Result<Response, FetchError> {
        let host = req.url.host_str().unwrap_or_default().to_string();
        if self.0.lock().unwrap().silent.contains(&host) {
            return std::future::pending().await;
        }
        let mut w = self.0.lock().unwrap();
        if w.down.contains(&host) {
            return Err(FetchError::Upstream("no answer".into()));
        }
        let res = w.route(&req);
        if res.body.len() > max_body {
            return Err(FetchError::TooLarge);
        }
        Ok(res)
    }
}

pub(crate) fn setup(w: World) -> (Atproto, Arc<Fake>) {
    let fake = Arc::new(Fake(Mutex::new(w)));
    (Atproto::new(Config::default(), fake.clone()), fake)
}

fn client() -> Client {
    Client::for_origin(ORIGIN).unwrap()
}

/// Starts a sign-in for `hint`, has the person approve it, and answers
/// the flow and the callback the browser brings back.
async fn approved(at: &Atproto, fake: &Fake, hint: Option<&str>) -> (Started, Callback, Form) {
    let started = at
        .start(&client(), hint, TOKEN, NOW, "next=/gallery")
        .await
        .expect("started");
    let url = Url::parse(&started.authorize_url).unwrap();
    let q: Form = url.query_pairs().into_owned().collect();
    let issuer = url.origin().ascii_serialization();
    let (code, form) = fake.0.lock().unwrap().approve(&q["request_uri"]);
    let cb = Callback {
        code: Some(code),
        state: form.get("state").cloned(),
        iss: Some(issuer),
        error: None,
    };
    (started, cb, form)
}

#[tokio::test]
async fn a_handle_signs_in_end_to_end() {
    let (at, fake) = setup(World::standard());
    let (started, cb, par) = approved(&at, &fake, Some("@Alice.Example.com")).await;

    let url = Url::parse(&started.authorize_url).unwrap();
    assert_eq!(
        url.as_str().split('?').next().unwrap(),
        "https://auth.example.com/oauth/authorize"
    );
    let q: Form = url.query_pairs().into_owned().collect();
    assert_eq!(
        q["client_id"],
        "https://clax.example.org/oauth/client-metadata.json"
    );
    assert_eq!(q.len(), 2, "only client_id and request_uri: {q:?}");
    assert_eq!(par["login_hint"], "alice.example.com");
    assert_eq!(
        par["redirect_uri"],
        "https://clax.example.org/auth/bluesky/callback"
    );
    assert!(
        started.flow.len() < 3500,
        "the flow cookie is {} bytes",
        started.flow.len()
    );
    assert!(
        started
            .flow
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
    );

    let v = at
        .finish(&started.flow, TOKEN, NOW, &cb)
        .await
        .expect("signed in");
    assert_eq!(
        v,
        VerifiedAtproto {
            did: ALICE.into(),
            handle: Some("alice.example.com".into()),
            handle_unchecked: false,
            issuer: AUTH.into(),
            pds: PDS.into(),
            display_name: Some("Alice".into()),
            avatar_url: Some("https://cdn.example.com/alice.jpg".into()),
            profile_unchecked: false,
            extra: "next=/gallery".into(),
        }
    );
    let w = fake.0.lock().unwrap();
    assert!(w.bad_proofs.is_empty(), "{:?}", w.bad_proofs);
    // The first PAR had no nonce and was asked for one: one retry. The
    // token request carried the nonce the PAR's answer gave.
    assert_eq!(w.count("/oauth/par"), 2);
    assert_eq!(w.count("/oauth/token"), 1);
    // Nothing the answer holds keeps a token.
    let shown = format!("{v:?} {started:?}");
    for t in SECRET_TOKENS {
        assert!(!shown.contains(t));
    }
    assert!(!format!("{started:?}").contains(&started.flow));
}

#[tokio::test]
async fn a_did_and_no_hint_sign_in_too() {
    let (at, fake) = setup(World::standard());
    let (started, cb, par) = approved(&at, &fake, Some(ALICE)).await;
    assert_eq!(par["login_hint"], ALICE);
    let v = at.finish(&started.flow, TOKEN, NOW, &cb).await.unwrap();
    assert_eq!(v.did, ALICE);

    // No hint: the entryway (bsky.social) names the authorization server,
    // and any account it signs in is fine once its DID leads back there.
    let (started, cb, par) = approved(&at, &fake, None).await;
    assert!(!par.contains_key("login_hint"));
    let v = at.finish(&started.flow, TOKEN, NOW, &cb).await.unwrap();
    assert_eq!((v.did.as_str(), v.issuer.as_str()), (ALICE, AUTH));
}

#[tokio::test]
async fn the_dns_txt_record_falls_back_to_https_and_must_be_single() {
    let mut w = World::standard();
    w.doh.remove("_atproto.alice.example.com");
    w.well_known_did
        .insert("alice.example.com".into(), format!("{ALICE}\n"));
    let (at, fake) = setup(w);
    let (started, cb, _) = approved(&at, &fake, Some("alice.example.com")).await;
    let v = at.finish(&started.flow, TOKEN, NOW, &cb).await.unwrap();
    assert_eq!(v.handle.as_deref(), Some("alice.example.com"));

    let mut w = World::standard();
    w.doh.insert(
        "_atproto.alice.example.com".into(),
        vec![format!("\"did={ALICE}\""), format!("\"did={MALLORY}\"")],
    );
    let (at, _) = setup(w);
    let e = at
        .start(&client(), Some("alice.example.com"), TOKEN, NOW, "")
        .await
        .unwrap_err();
    assert_eq!(e.code(), "resolve_failed", "{e}");
}

#[tokio::test]
async fn an_iss_that_is_not_the_dids_authorization_server_is_refused() {
    // The callback names another issuer than the flow's.
    let (at, fake) = setup(World::standard());
    let (started, mut cb, _) = approved(&at, &fake, Some("alice.example.com")).await;
    cb.iss = Some(AUTH2.into());
    let e = at.finish(&started.flow, TOKEN, NOW, &cb).await.unwrap_err();
    assert_eq!(e, AtprotoError::IssuerMismatch);
    cb.iss = None;
    let e = at.finish(&started.flow, TOKEN, NOW, &cb).await.unwrap_err();
    assert_eq!(e, AtprotoError::IssuerMismatch);

    // An entryway's server signs in a DID whose PDS trusts another
    // authorization server: it has no authority over that DID.
    let mut w = World::standard();
    w.token_sub = MALLORY.into();
    let (at, fake) = setup(w);
    let (started, cb, _) = approved(&at, &fake, None).await;
    let e = at.finish(&started.flow, TOKEN, NOW, &cb).await.unwrap_err();
    assert_eq!(e.code(), "authority_failed", "{e}");

    // The account moved its PDS to another server between start and
    // finish: the issuer that answered no longer has authority.
    let (at, fake) = setup(World::standard());
    let (started, cb, _) = approved(&at, &fake, Some("alice.example.com")).await;
    fake.0
        .lock()
        .unwrap()
        .prm
        .insert(PDS.into(), prm(PDS, AUTH2));
    let e = at.finish(&started.flow, TOKEN, NOW, &cb).await.unwrap_err();
    assert_eq!(e.code(), "authority_failed", "{e}");
}

#[tokio::test]
async fn a_sub_other_than_the_resolved_did_is_refused() {
    let mut w = World::standard();
    w.token_sub = MALLORY.into();
    // Even if Mallory's PDS trusted the same server.
    w.prm.insert(PDS2.into(), prm(PDS2, AUTH));
    let (at, fake) = setup(w);
    let (started, cb, _) = approved(&at, &fake, Some("alice.example.com")).await;
    let e = at.finish(&started.flow, TOKEN, NOW, &cb).await.unwrap_err();
    assert_eq!(
        e,
        AtprotoError::Authority(format!("signed in as {MALLORY}, not {ALICE}"))
    );
}

#[tokio::test]
async fn a_handle_the_did_document_does_not_claim_is_not_shown() {
    // The document claims no handle.
    let mut w = World::standard();
    w.docs.insert(
        format!("https://plc.directory/{ALICE}"),
        doc(ALICE, &[], PDS),
    );
    let (at, fake) = setup(w);
    let (started, cb, _) = approved(&at, &fake, Some("alice.example.com")).await;
    let v = at.finish(&started.flow, TOKEN, NOW, &cb).await.unwrap();
    assert!(!v.handle_unchecked);
    assert_eq!((v.did.as_str(), v.handle), (ALICE, None));

    // The document claims a handle that resolves to another DID.
    let mut w = World::standard();
    w.docs.insert(
        format!("https://plc.directory/{ALICE}"),
        doc(ALICE, &["at://mallory.example.net"], PDS),
    );
    let (at, fake) = setup(w);
    let (started, cb, _) = approved(&at, &fake, Some("alice.example.com")).await;
    let v = at.finish(&started.flow, TOKEN, NOW, &cb).await.unwrap();
    assert!(!v.handle_unchecked);
    assert_eq!((v.did.as_str(), v.handle), (ALICE, None));
}

#[tokio::test]
async fn a_tampered_foreign_expired_or_replayed_flow_is_refused() {
    let (at, fake) = setup(World::standard());
    let (started, cb, _) = approved(&at, &fake, Some("alice.example.com")).await;

    // Tampered: each byte of the sealed value matters.
    let mut bytes = started.flow.clone().into_bytes();
    let i = bytes.len() / 2;
    bytes[i] = if bytes[i] == b'A' { b'B' } else { b'A' };
    let tampered = String::from_utf8(bytes).unwrap();
    for bad in [
        tampered.as_str(),
        "",
        "v1.",
        "v2.abc",
        &started.flow[..started.flow.len() - 4],
    ] {
        let e = at.finish(bad, TOKEN, NOW, &cb).await.unwrap_err();
        assert_eq!(e, AtprotoError::FlowInvalid, "{bad}");
    }
    // Sealed under another daemon token.
    let e = at
        .finish(&started.flow, "another-token", NOW, &cb)
        .await
        .unwrap_err();
    assert_eq!(e, AtprotoError::FlowInvalid);
    // Expired.
    let e = at
        .finish(&started.flow, TOKEN, NOW + FLOW_TTL_SECS, &cb)
        .await
        .unwrap_err();
    assert_eq!(e, AtprotoError::FlowExpired);
    // Another flow's state, or none.
    let (other, other_cb, _) = approved(&at, &fake, Some("alice.example.com")).await;
    let e = at.finish(&other.flow, TOKEN, NOW, &cb).await.unwrap_err();
    assert_eq!(e, AtprotoError::StateMismatch);
    let mut no_state = cb.clone();
    no_state.state = None;
    let e = at
        .finish(&started.flow, TOKEN, NOW, &no_state)
        .await
        .unwrap_err();
    assert_eq!(e, AtprotoError::StateMismatch);
    // A declined sign-in.
    let mut declined = other_cb.clone();
    declined.error = Some("access_denied".into());
    declined.code = None;
    let e = at
        .finish(&other.flow, TOKEN, NOW, &declined)
        .await
        .unwrap_err();
    assert_eq!(e, AtprotoError::Denied("access_denied".into()));

    // The real callback works once; replayed, the code is spent.
    at.finish(&started.flow, TOKEN, NOW, &cb).await.unwrap();
    let e = at.finish(&started.flow, TOKEN, NOW, &cb).await.unwrap_err();
    assert!(
        matches!(&e, AtprotoError::OAuth { step: "token", error, .. } if error == "invalid_grant"),
        "{e:?}"
    );
}

#[tokio::test]
async fn one_nonce_retry_is_made_and_a_second_demand_fails() {
    // The token endpoint rotated its nonce since the PAR: one retry.
    let (at, fake) = setup(World::standard());
    let (started, cb, _) = approved(&at, &fake, Some("alice.example.com")).await;
    fake.0.lock().unwrap().nonce = "nonce-2".into();
    at.finish(&started.flow, TOKEN, NOW, &cb).await.unwrap();
    assert_eq!(fake.0.lock().unwrap().count("/oauth/token"), 2);

    // A server that asks for a nonce again after the retry fails the step.
    let mut w = World::standard();
    w.par_always_wants_nonce = true;
    let (at, fake) = setup(w);
    let e = at
        .start(&client(), Some("alice.example.com"), TOKEN, NOW, "")
        .await
        .unwrap_err();
    assert!(
        matches!(&e, AtprotoError::OAuth { step: "PAR", error, .. } if error == "use_dpop_nonce"),
        "{e:?}"
    );
    let w = fake.0.lock().unwrap();
    assert_eq!(w.count("/oauth/par"), 2);
    assert!(w.bad_proofs.is_empty(), "{:?}", w.bad_proofs);
}

#[tokio::test]
async fn private_and_local_hosts_are_refused() {
    let (at, fake) = setup(World::standard());
    for hint in [
        "did:web:192.168.1.10",
        "did:web:127.0.0.1",
        "did:web:localhost",
        "did:web:intranet",
    ] {
        let e = at
            .start(&client(), Some(hint), TOKEN, NOW, "")
            .await
            .unwrap_err();
        assert_eq!(e.code(), "refused_host", "{hint}: {e}");
    }
    for hint in [
        "foo.localhost",
        "alice.local",
        "10.0.0.1",
        "localhost",
        "a..b",
    ] {
        let e = at
            .start(&client(), Some(hint), TOKEN, NOW, "")
            .await
            .unwrap_err();
        assert_eq!(e.code(), "invalid_identifier", "{hint}: {e}");
    }
    // A DID document whose PDS, or a PDS whose authorization server, is a
    // private address.
    for (pds, server) in [("https://10.1.2.3", AUTH), (PDS, "https://[fd00::1]")] {
        let mut w = World::standard();
        w.docs.insert(
            format!("https://plc.directory/{ALICE}"),
            doc(ALICE, &["at://alice.example.com"], pds),
        );
        w.prm.insert(PDS.into(), prm(PDS, server));
        let (at, _) = setup(w);
        let e = at
            .start(&client(), Some(ALICE), TOKEN, NOW, "")
            .await
            .unwrap_err();
        assert_eq!(e.code(), "refused_host", "{pds} {server}: {e}");
    }
    // None of these reached the network at a refused host.
    let w = fake.0.lock().unwrap();
    assert!(
        w.log
            .iter()
            .all(|(_, u)| !u.contains("192.168") && !u.contains("127.0.0.1")),
        "{:?}",
        w.log
    );
}

#[tokio::test]
async fn a_handle_resolving_to_a_private_address_is_refused_natively() {
    use crate::net::{Hop, HopResponse, Net, NetError, Resolver, Transport};
    use futures::future::BoxFuture;
    use std::net::SocketAddr;

    struct Private;
    impl Resolver for Private {
        fn resolve<'a>(
            &'a self,
            _host: &'a str,
            port: u16,
        ) -> BoxFuture<'a, std::io::Result<Vec<SocketAddr>>> {
            Box::pin(async move { Ok(vec![SocketAddr::from(([10, 0, 0, 7], port))]) })
        }
    }
    struct Never(Mutex<usize>);
    impl Transport for Never {
        fn send(&self, _hop: Hop) -> BoxFuture<'_, Result<HopResponse, NetError>> {
            *self.0.lock().unwrap() += 1;
            Box::pin(async { Err(NetError::Upstream("sent".into())) })
        }
    }
    let transport = Arc::new(Never(Mutex::new(0)));
    let fetch = NetFetch::new(Net::new(Arc::new(Private), transport.clone()));
    let at = Atproto::new(Config::default(), Arc::new(fetch));
    let e = at
        .start(&client(), Some("alice.example.com"), TOKEN, NOW, "")
        .await
        .unwrap_err();
    assert_eq!(e.code(), "fetch_failed", "{e}");
    assert_eq!(*transport.0.lock().unwrap(), 0, "nothing was sent");
}

/// The native transport follows no redirect, not even one within the
/// request's host: a handle whose `/.well-known/atproto-did` redirects
/// does not resolve, after one request, as on the Worker.
#[tokio::test]
async fn the_native_transport_follows_no_redirect() {
    use crate::net::{Hop, HopResponse, Net, NetError, Resolver, Transport};
    use futures::future::BoxFuture;
    use std::net::SocketAddr;

    struct Public;
    impl Resolver for Public {
        fn resolve<'a>(
            &'a self,
            _host: &'a str,
            port: u16,
        ) -> BoxFuture<'a, std::io::Result<Vec<SocketAddr>>> {
            Box::pin(async move { Ok(vec![SocketAddr::from(([93, 184, 216, 34], port))]) })
        }
    }
    /// Answers the DNS-over-HTTPS query with no record, and every other
    /// request with a redirect within its own host.
    struct Redirects(Mutex<Vec<String>>);
    impl Transport for Redirects {
        fn send(&self, hop: Hop) -> BoxFuture<'_, Result<HopResponse, NetError>> {
            self.0.lock().unwrap().push(hop.url.to_string());
            let res = if hop.url.path() == "/dns-query" {
                HopResponse {
                    status: 200,
                    headers: vec![("content-type".into(), "application/dns-json".into())],
                    body: br#"{"Status":0}"#.to_vec(),
                }
            } else {
                HopResponse {
                    status: 302,
                    headers: vec![("location".into(), "/elsewhere".into())],
                    body: Vec::new(),
                }
            };
            Box::pin(async move { Ok(res) })
        }
    }
    let transport = Arc::new(Redirects(Mutex::new(Vec::new())));
    let fetch = NetFetch::new(Net::new(Arc::new(Public), transport.clone()));
    let at = Atproto::new(Config::default(), Arc::new(fetch));
    at.start(&client(), Some("alice.example.com"), TOKEN, NOW, "")
        .await
        .unwrap_err();
    let sent = transport.0.lock().unwrap();
    let well_known: Vec<&String> = sent
        .iter()
        .filter(|u| u.starts_with("https://alice.example.com/"))
        .collect();
    assert_eq!(
        well_known,
        ["https://alice.example.com/.well-known/atproto-did"],
        "one request, the redirect not followed: {sent:?}"
    );
}

#[tokio::test]
async fn server_metadata_that_breaks_the_specification_is_refused() {
    let cases: Vec<(&str, Change)> = vec![
        (
            "another issuer",
            Box::new(|m| m["issuer"] = json!("https://evil.example.com")),
        ),
        (
            "a trailing slash",
            Box::new(|m| m["issuer"] = json!(format!("{AUTH}/"))),
        ),
        (
            "PAR optional",
            Box::new(|m| m["require_pushed_authorization_requests"] = json!(false)),
        ),
        (
            "no ES256",
            Box::new(|m| m["dpop_signing_alg_values_supported"] = json!(["RS256"])),
        ),
        (
            "no iss",
            Box::new(|m| m["authorization_response_iss_parameter_supported"] = json!(false)),
        ),
        (
            "no public clients",
            Box::new(|m| m["token_endpoint_auth_methods_supported"] = json!(["private_key_jwt"])),
        ),
        (
            "no client ID metadata documents",
            Box::new(|m| m["client_id_metadata_document_supported"] = json!(false)),
        ),
        (
            "no PKCE S256",
            Box::new(|m| m["code_challenge_methods_supported"] = json!(["plain"])),
        ),
        (
            "no code response",
            Box::new(|m| m["response_types_supported"] = json!(["token"])),
        ),
        (
            "no authorization_code grant",
            Box::new(|m| m["grant_types_supported"] = json!(["refresh_token"])),
        ),
        (
            "no atproto scope",
            Box::new(|m| m["scopes_supported"] = json!(["transition:generic"])),
        ),
        (
            "no PAR endpoint",
            Box::new(|m| {
                m.as_object_mut()
                    .unwrap()
                    .remove("pushed_authorization_request_endpoint");
            }),
        ),
    ];
    for (what, change) in cases {
        let mut w = World::standard();
        change(w.meta.get_mut(AUTH).unwrap());
        let (at, _) = setup(w);
        let e = at
            .start(&client(), Some("alice.example.com"), TOKEN, NOW, "")
            .await
            .unwrap_err();
        assert_eq!(e.code(), "bad_metadata", "{what}: {e}");
    }
    // A PDS's own metadata: two authorization servers, and a `resource`
    // that is not the PDS's origin exactly, or missing.
    for (what, v) in [
        (
            "two servers",
            json!({"resource": PDS, "authorization_servers": [AUTH, AUTH2]}),
        ),
        ("another resource", prm(PDS2, AUTH)),
        ("a trailing slash", prm(&format!("{PDS}/"), AUTH)),
        ("no resource", json!({"authorization_servers": [AUTH]})),
    ] {
        let mut w = World::standard();
        w.prm.insert(PDS.into(), v);
        let (at, _) = setup(w);
        let e = at
            .start(&client(), Some(ALICE), TOKEN, NOW, "")
            .await
            .unwrap_err();
        assert_eq!(e.code(), "bad_metadata", "{what}: {e}");
    }
}

#[tokio::test]
async fn a_missing_profile_does_not_fail_the_sign_in() {
    let mut w = World::standard();
    w.profiles.clear();
    let (at, fake) = setup(w);
    let (started, cb, _) = approved(&at, &fake, Some("alice.example.com")).await;
    let v = at.finish(&started.flow, TOKEN, NOW, &cb).await.unwrap();
    assert_eq!((v.display_name, v.avatar_url), (None, None));
    assert!(
        !v.profile_unchecked,
        "the AppView answered that there is none"
    );
    assert_eq!(v.handle.as_deref(), Some("alice.example.com"));
}

#[test]
fn a_dpop_proof_verifies_and_carries_its_claims() {
    let key = DpopKey::generate().unwrap();
    let url = Url::parse("https://auth.example.com/oauth/par?x=1#f").unwrap();
    let proof = key.proof("POST", &url, NOW, Some("n-1")).unwrap();
    let mut w = World::standard();
    let (_, nonce) = w
        .check_proof(
            &proof,
            &Url::parse("https://auth.example.com/oauth/par").unwrap(),
        )
        .unwrap();
    assert_eq!(nonce.as_deref(), Some("n-1"));
    // The same key, read back from its PKCS#8 document, signs the same.
    let again = DpopKey::from_pkcs8(key.pkcs8()).unwrap();
    assert_eq!(again.jwk(), key.jwk());
    // A forged signature does not verify.
    let (input, _) = proof.rsplit_once('.').unwrap();
    let other = DpopKey::generate()
        .unwrap()
        .proof("POST", &url, NOW, None)
        .unwrap();
    let forged = format!("{input}.{}", other.rsplit_once('.').unwrap().1);
    assert!(w.check_proof(&forged, &url).is_err());
}

#[test]
fn sealing_round_trips_and_hides_its_contents() {
    let sealed = seal::seal(TOKEN, b"the private key").unwrap();
    assert!(!sealed.contains("private"));
    assert_eq!(seal::open(TOKEN, &sealed).unwrap(), b"the private key");
    assert_ne!(seal::seal(TOKEN, b"the private key").unwrap(), sealed);
    assert_eq!(seal::open("other", &sealed), Err(AtprotoError::FlowInvalid));
}

#[test]
fn the_client_is_the_metadata_url_or_the_loopback_client() {
    assert_eq!(
        Client::for_origin("https://clax.example.org/").unwrap(),
        Client {
            client_id: "https://clax.example.org/oauth/client-metadata.json".into(),
            redirect_uri: "https://clax.example.org/auth/bluesky/callback".into(),
        }
    );
    let local = Client::for_origin("http://localhost:7480").unwrap();
    assert_eq!(
        local.redirect_uri,
        "http://127.0.0.1:7480/auth/bluesky/callback"
    );
    assert_eq!(
        local.client_id,
        "http://localhost?redirect_uri=http%3A%2F%2F127.0.0.1%3A7480%2Fauth%2Fbluesky%2Fcallback&scope=atproto"
    );
    assert_eq!(
        Client::for_origin("http://127.0.0.1:9000")
            .unwrap()
            .redirect_uri,
        "http://127.0.0.1:9000/auth/bluesky/callback"
    );
    for bad in ["http://clax.example.org", "ftp://x.example", "not a url"] {
        assert_eq!(
            Client::for_origin(bad).unwrap_err().code(),
            "invalid_origin",
            "{bad}"
        );
    }
}

#[test]
fn the_client_metadata_is_a_public_web_client() {
    let m = client_metadata(ORIGIN).unwrap();
    assert_eq!(
        m,
        json!({
            "client_id": "https://clax.example.org/oauth/client-metadata.json",
            "redirect_uris": ["https://clax.example.org/auth/bluesky/callback"],
            "scope": "atproto",
            "grant_types": ["authorization_code"],
            "response_types": ["code"],
            "token_endpoint_auth_method": "none",
            "dpop_bound_access_tokens": true,
        })
    );
    assert!(client_metadata("http://localhost:7480").is_err());
}

#[test]
fn handles_and_dids_are_checked() {
    use resolve::{check_did, normalize_handle};
    assert_eq!(
        normalize_handle(" @Alice.Bsky.Social ", false).unwrap(),
        "alice.bsky.social"
    );
    assert_eq!(
        normalize_handle("at://a.example.com", false).unwrap(),
        "a.example.com"
    );
    for bad in [
        "alice", "-a.com", "a-.com", "a.1com", "a.onion", "a.test", "a_b.com", "",
    ] {
        assert!(normalize_handle(bad, false).is_err(), "{bad}");
    }
    assert!(normalize_handle("a.test", true).is_ok());
    assert!(check_did(ALICE).is_ok());
    assert!(check_did("did:web:example.com").is_ok());
    for bad in [
        "did:plc:short",
        "did:plc:EWVI7NXZYOUN6ZHXRHS64OIZ",
        "did:web:example.com:8080",
        "did:web:example.com:path",
        "did:key:z6Mk",
    ] {
        assert!(check_did(bad).is_err(), "{bad}");
    }
}

#[tokio::test]
async fn the_same_did_in_several_txt_records_counts_once() {
    let mut w = World::standard();
    w.doh.insert(
        "_atproto.alice.example.com".into(),
        vec![format!("\"did={ALICE}\""), format!("\"did={ALICE}\"")],
    );
    let (at, fake) = setup(w);
    let (started, cb, _) = approved(&at, &fake, Some("alice.example.com")).await;
    let v = at.finish(&started.flow, TOKEN, NOW, &cb).await.unwrap();
    assert_eq!(
        (v.did.as_str(), v.handle.as_deref()),
        (ALICE, Some("alice.example.com"))
    );
}

#[tokio::test]
async fn the_well_known_did_is_read_trimmed() {
    let mut w = World::standard();
    w.doh.remove("_atproto.alice.example.com");
    w.well_known_did
        .insert("alice.example.com".into(), format!("\r\n  {ALICE} \r\n"));
    let (at, fake) = setup(w);
    let (started, cb, _) = approved(&at, &fake, Some("alice.example.com")).await;
    let v = at.finish(&started.flow, TOKEN, NOW, &cb).await.unwrap();
    assert_eq!(v.did, ALICE);

    // A second line is not a DID.
    let mut w = World::standard();
    w.doh.remove("_atproto.alice.example.com");
    w.well_known_did
        .insert("alice.example.com".into(), format!("{ALICE}\n{MALLORY}\n"));
    let (at, _) = setup(w);
    let e = at
        .start(&client(), Some("alice.example.com"), TOKEN, NOW, "")
        .await
        .unwrap_err();
    assert_eq!(e.code(), "resolve_failed", "{e}");
}

#[tokio::test]
async fn the_first_valid_handle_of_also_known_as_is_the_one_shown() {
    let mut w = World::standard();
    w.docs.insert(
        format!("https://plc.directory/{ALICE}"),
        doc(
            ALICE,
            &[
                "https://alice.example.com",
                "at://not a handle",
                "at://alice.example.com",
            ],
            PDS,
        ),
    );
    let (at, fake) = setup(w);
    let (started, cb, _) = approved(&at, &fake, Some(ALICE)).await;
    let v = at.finish(&started.flow, TOKEN, NOW, &cb).await.unwrap();
    assert_eq!(v.handle.as_deref(), Some("alice.example.com"));
}

#[tokio::test]
async fn an_error_response_from_another_issuer_is_an_issuer_mismatch() {
    let (at, fake) = setup(World::standard());
    let (started, mut cb, _) = approved(&at, &fake, Some("alice.example.com")).await;
    cb.code = None;
    cb.error = Some("access_denied".into());
    cb.iss = Some(AUTH2.into());
    let e = at.finish(&started.flow, TOKEN, NOW, &cb).await.unwrap_err();
    assert_eq!(e, AtprotoError::IssuerMismatch);
    cb.iss = None;
    let e = at.finish(&started.flow, TOKEN, NOW, &cb).await.unwrap_err();
    assert_eq!(e, AtprotoError::IssuerMismatch);
}

#[tokio::test]
async fn extra_is_capped() {
    let (at, fake) = setup(World::standard());
    let long = "x".repeat(MAX_EXTRA + 1);
    let e = at
        .start(&client(), Some(ALICE), TOKEN, NOW, &long)
        .await
        .unwrap_err();
    assert_eq!(e.code(), "extra_too_long");
    assert!(fake.0.lock().unwrap().log.is_empty(), "nothing was sent");
    let at_cap = "x".repeat(MAX_EXTRA);
    let started = at
        .start(&client(), Some(ALICE), TOKEN, NOW, &at_cap)
        .await
        .unwrap();
    assert!(started.flow.len() < 3500, "{}", started.flow.len());
}

#[test]
fn a_callback_and_a_request_hide_their_secrets_when_debugged() {
    let cb = Callback {
        code: Some("the-secret-code".into()),
        state: Some("the-secret-state".into()),
        iss: Some(AUTH.into()),
        error: Some("access_denied".into()),
    };
    let shown = format!("{cb:?}");
    assert!(!shown.contains("the-secret"), "{shown}");
    assert!(
        shown.contains(AUTH) && shown.contains("access_denied"),
        "{shown}"
    );
    let req = Request {
        method: Method::Post,
        url: Url::parse("https://auth.example.com/oauth/token").unwrap(),
        headers: vec![("dpop".into(), "the-secret-proof".into())],
        body: Some(b"code=the-secret-code&code_verifier=the-secret-verifier".to_vec()),
    };
    let shown = format!("{req:?}");
    assert!(!shown.contains("the-secret"), "{shown}");
    assert!(
        shown.contains("dpop") && shown.contains("/oauth/token"),
        "{shown}"
    );
}

/// A handle DNS has no record for, whose host does not answer, resolves
/// to nothing; while DNS itself does not answer either, the failure is the
/// fetch's, not an answer.
#[tokio::test]
async fn a_handle_with_no_record_and_no_host_does_not_resolve() {
    let mut w = World::standard();
    w.down.insert("nobody.example.com".into());
    let (at, fake) = setup(w);
    assert!(matches!(
        at.resolver().resolve_handle("nobody.example.com").await,
        Err(AtprotoError::Resolve(_))
    ));
    fake.0
        .lock()
        .unwrap()
        .down
        .insert("cloudflare-dns.com".into());
    assert!(matches!(
        at.resolver().resolve_handle("nobody.example.com").await,
        Err(AtprotoError::Fetch { .. })
    ));
}

/// DNS-over-HTTPS answers HTTP 200 for a lookup that failed (SERVFAIL,
/// REFUSED): no answer about the handle, so HTTPS decides when it names a
/// DID, and else the failure is the fetch's.
#[tokio::test]
async fn a_failed_dns_lookup_is_not_a_missing_record() {
    for answer in [json!({"Status": 2}), json!({"Status": 5}), json!({})] {
        let mut w = World::standard();
        w.dns_answer = Some(answer.clone());
        // The first host answers 404, the second not at all.
        w.down.insert("nobody.example.com".into());
        w.well_known_did
            .insert("web.example.com".into(), ALICE.into());
        let (at, _) = setup(w);
        let r = at.resolver();
        for handle in ["alice.example.com", "nobody.example.com"] {
            let got = r.resolve_handle(handle).await;
            assert!(
                matches!(got, Err(AtprotoError::Fetch { .. })),
                "{answer} {handle}: {got:?}"
            );
        }
        assert_eq!(
            r.resolve_handle("web.example.com").await.as_deref(),
            Ok(ALICE),
            "{answer}"
        );
    }
}

/// Each token answer the specification rules out fails the token step,
/// before any account is answered.
#[tokio::test]
async fn a_token_answer_that_breaks_the_specification_is_refused() {
    let remove = |key: &'static str| -> Change {
        Box::new(move |v| {
            v.as_object_mut().unwrap().remove(key);
        })
    };
    let not_bound = "the token is not DPoP-bound";
    let no_scope = "the scope lacks atproto";
    let bad_sub = "the sub is not a supported DID";
    let cases: Vec<(&str, Change)> = vec![
        (not_bound, Box::new(|v| v["token_type"] = json!("Bearer"))),
        (not_bound, remove("token_type")),
        (
            no_scope,
            Box::new(|v| v["scope"] = json!("transition:generic atproto2")),
        ),
        (no_scope, remove("scope")),
        ("no sub", remove("sub")),
        (bad_sub, Box::new(|v| v["sub"] = json!("did:key:z6Mk"))),
        (bad_sub, Box::new(|v| v["sub"] = json!("alice.example.com"))),
    ];
    for (why, change) in cases {
        let mut w = World::standard();
        w.token_change = Some(change);
        let (at, fake) = setup(w);
        // Without a hint: no DID to compare the sub with.
        let (started, cb, _) = approved(&at, &fake, None).await;
        let e = at.finish(&started.flow, TOKEN, NOW, &cb).await.unwrap_err();
        assert_eq!(
            e,
            AtprotoError::OAuth {
                step: "token",
                error: "invalid_token_response".into(),
                description: Some(why.into()),
            }
        );
    }

    let mut w = World::standard();
    w.token_without_nonce = true;
    let (at, fake) = setup(w);
    let (started, cb, _) = approved(&at, &fake, None).await;
    let e = at.finish(&started.flow, TOKEN, NOW, &cb).await.unwrap_err();
    assert!(
        matches!(&e, AtprotoError::OAuth { step: "token", error, .. } if error == "no_dpop_nonce"),
        "{e:?}"
    );
}

/// What a server sends reaches an error's text cut short and on one line.
#[tokio::test]
async fn a_servers_text_is_bounded_and_on_one_line_in_an_error() {
    let long = format!(
        "no\r\n\u{1b}[31mERROR forged\u{2028}{}",
        "x".repeat(100_000)
    );
    let answer = |error: &str| {
        World::json(
            400,
            &json!({"error": error, "error_description": long.as_str()}),
        )
    };
    let (error, description) = oauth::oauth_error(&answer("invalid_grant"));
    assert_eq!(error, "invalid_grant");
    let description = description.unwrap();
    assert_eq!(description.chars().count(), MAX_QUOTE + 1);
    assert!(description.starts_with("no\u{fffd}\u{fffd}\u{fffd}[31mERROR forged\u{fffd}x"));
    for bad in ["", "two\nlines", "a\"quote", "é", &"e".repeat(65)] {
        assert_eq!(oauth::oauth_error(&answer(bad)).0, "HTTP 400", "{bad:?}");
    }

    // The URLs a DID document and a PDS name.
    let url = format!(
        "https://pds.example.com/{}\nERROR forged",
        "x".repeat(100_000)
    );
    for (pds, server) in [(url.as_str(), AUTH), (PDS, url.as_str())] {
        let mut w = World::standard();
        w.docs.insert(
            format!("https://plc.directory/{ALICE}"),
            doc(ALICE, &[], pds),
        );
        w.prm.insert(PDS.into(), prm(PDS, server));
        let (at, _) = setup(w);
        let e = at
            .start(&client(), Some(ALICE), TOKEN, NOW, "")
            .await
            .unwrap_err();
        let shown = e.to_string();
        assert_eq!(e.code(), "bad_metadata", "{shown}");
        assert!(shown.ends_with("is not a bare origin"), "{shown}");
    }
    let shown = AtprotoError::Fetch {
        url: url.clone(),
        why: long.clone(),
    }
    .to_string();
    assert!(shown.chars().count() < 3 * MAX_QUOTE, "{shown}");
    assert!(!shown.contains(char::is_control), "{shown:?}");
}

/// While DNS, the handle's host or the AppView does not answer, the
/// account still signs in, and what could not be read says so rather than
/// reading as absent.
#[tokio::test]
async fn an_outage_leaves_the_handle_and_the_profile_unchecked() {
    let (at, fake) = setup(World::standard());
    for host in ["cloudflare-dns.com", "public.api.bsky.app"] {
        fake.0.lock().unwrap().down.insert(host.into());
    }
    let (started, cb, _) = approved(&at, &fake, Some(ALICE)).await;
    let v = at.finish(&started.flow, TOKEN, NOW, &cb).await.unwrap();
    assert_eq!((v.did.as_str(), v.handle), (ALICE, None));
    assert_eq!((v.display_name, v.avatar_url), (None, None));
    assert!(v.handle_unchecked && v.profile_unchecked);

    // A handle that only its HTTPS host vouches for, while that is down.
    let mut w = World::standard();
    w.doh.clear();
    w.down.insert("alice.example.com".into());
    let (at, fake) = setup(w);
    let (started, cb, _) = approved(&at, &fake, Some(ALICE)).await;
    let v = at.finish(&started.flow, TOKEN, NOW, &cb).await.unwrap();
    assert_eq!((v.handle, v.handle_unchecked), (None, true));
    assert_eq!(v.display_name.as_deref(), Some("Alice"));
    assert!(!v.profile_unchecked);
}

/// Each step has a deadline over all its requests. The deadline under test
/// is zero, which passes at the first request that does not answer at
/// once; each request's own is far off.
#[tokio::test]
async fn a_step_ends_at_its_deadline_whatever_host_is_silent() {
    let zero = |f: fn(&mut Config)| {
        let (mut at, fake) = setup(World::standard());
        f(&mut at.config);
        (at, fake)
    };
    let silence = |fake: &Fake, host: &str| {
        fake.0.lock().unwrap().silent.insert(host.into());
    };

    let (at, fake) = zero(|c| c.step_timeout = Duration::ZERO);
    let (started, cb, _) = approved(&at, &fake, Some(ALICE)).await;
    silence(&fake, "pds.example.com");
    let e = at
        .start(&client(), Some(ALICE), TOKEN, NOW, "")
        .await
        .unwrap_err();
    assert_eq!(e, AtprotoError::TimedOut("start"));
    let e = at.finish(&started.flow, TOKEN, NOW, &cb).await.unwrap_err();
    assert_eq!(e, AtprotoError::TimedOut("finish"));

    // The profile's service is silent: the sign-in goes on without it, and
    // keeps the handle read beside it.
    let (at, fake) = zero(|c| c.display_timeout = Duration::ZERO);
    let (started, cb, _) = approved(&at, &fake, Some(ALICE)).await;
    silence(&fake, "public.api.bsky.app");
    let v = at.finish(&started.flow, TOKEN, NOW, &cb).await.unwrap();
    assert_eq!(v.handle.as_deref(), Some("alice.example.com"));
    assert!(!v.handle_unchecked && v.profile_unchecked);

    // So is DNS: the handle is unchecked.
    let (at, fake) = zero(|c| c.display_timeout = Duration::ZERO);
    let (started, cb, _) = approved(&at, &fake, Some(ALICE)).await;
    silence(&fake, "cloudflare-dns.com");
    let v = at.finish(&started.flow, TOKEN, NOW, &cb).await.unwrap();
    assert_eq!((v.handle, v.handle_unchecked), (None, true));
    assert_eq!(v.display_name.as_deref(), Some("Alice"));
}

/// A host name that resolves to a private address and one that does not
/// resolve fail a start with the same code, wherever the caller names it:
/// in a handle, a `did:web`, or a DID document's PDS.
#[tokio::test]
async fn an_internal_host_name_answers_as_one_that_does_not_exist() {
    use crate::net::{Hop, HopResponse, Net, NetError, Resolver, Transport};
    use futures::future::BoxFuture;
    use std::net::SocketAddr;

    /// `internal.*` is private, `absent.*` does not resolve, and any other
    /// name is public.
    struct SplitHorizon;
    impl Resolver for SplitHorizon {
        fn resolve<'a>(
            &'a self,
            host: &'a str,
            port: u16,
        ) -> BoxFuture<'a, std::io::Result<Vec<SocketAddr>>> {
            Box::pin(async move {
                if host.starts_with("absent.") {
                    return Err(std::io::Error::other("no such host"));
                }
                let ip = if host.starts_with("internal.") {
                    [10, 0, 0, 7]
                } else {
                    [93, 184, 216, 34]
                };
                Ok(vec![SocketAddr::from((ip, port))])
            })
        }
    }
    /// DNS-over-HTTPS without records, and a DID document for each
    /// `<name>-pds.example.net`, whose PDS is `<name>.corp.example.com`.
    struct Public;
    impl Transport for Public {
        fn send(&self, hop: Hop) -> BoxFuture<'_, Result<HopResponse, NetError>> {
            let host = hop.url.host_str().unwrap_or_default().to_string();
            let body = match host.strip_suffix("-pds.example.net") {
                Some(name) => doc(
                    &format!("did:web:{host}"),
                    &[],
                    &format!("https://{name}.corp.example.com"),
                ),
                None => json!({"Status": 3}),
            };
            Box::pin(async move {
                Ok(HopResponse {
                    status: 200,
                    headers: Vec::new(),
                    body: body.to_string().into_bytes(),
                })
            })
        }
    }
    let fetch = NetFetch::new(Net::new(Arc::new(SplitHorizon), Arc::new(Public)));
    let at = Atproto::new(Config::default(), Arc::new(fetch));
    for (hint, code) in [
        ("NAME.corp.example.com", "resolve_failed"),
        ("did:web:NAME.corp.example.com", "fetch_failed"),
        ("did:web:NAME-pds.example.net", "fetch_failed"),
    ] {
        for name in ["internal", "absent"] {
            let hint = hint.replace("NAME", name);
            let e = at
                .start(&client(), Some(&hint), TOKEN, NOW, "")
                .await
                .unwrap_err();
            assert_eq!(e.code(), code, "{hint}: {e}");
        }
    }
}
