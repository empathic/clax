//! The connection `bluesky`: sign-in with an AT Protocol account (Bluesky
//! or any PDS) as a public OAuth client ([`crate::atproto`]). Off unless
//! `[hosted.bluesky]` enables it (the Worker's `BLUESKY`); it needs no
//! secret.
//!
//! - [`Connection::start`] starts from the handle or DID the person typed
//!   (the sign-in form's `hint`), or from the entryway when they typed none, as the client
//!   of the public origin ([`Client::for_origin`]); the atproto flow,
//!   sealed (AES-GCM under a key of the daemon token's, since it holds the
//!   flow's DPoP key), is the flow cookie's state.
//! - [`Connection::finish`] has [`Atproto::finish`] check the callback
//!   (`state`, then `iss`), exchange the code and verify authority; the
//!   DID is the identity's subject, and its handle only one that resolves
//!   back to the DID.
//!
//! The client ID is the public origin's [`CLIENT_METADATA_PATH`], served
//! by the daemon; on `http://localhost` it is atproto's loopback client,
//! which returns the browser to `127.0.0.1`
//! ([`Connection::callback_origin`]).

use super::{Connection, ConnectionError, FinishRequest, StartRequest, Started};
use crate::atproto::{Atproto, AtprotoError, CALLBACK_PATH, Callback, Client};
use clax_store::identities::{Protocol, VerifiedIdentity};
use std::sync::Arc;

pub use crate::atproto::CLIENT_METADATA_PATH;

/// The connection's ID.
pub const BLUESKY: &str = "bluesky";

/// The Bluesky connection, over an AT Protocol client.
#[derive(Debug, Clone)]
pub struct Bluesky {
    atproto: Atproto,
}

impl Bluesky {
    #[must_use]
    pub fn new(atproto: Atproto) -> Bluesky {
        Bluesky { atproto }
    }

    /// Bluesky over atproto's public services
    /// ([`crate::atproto::Config::default`]: `https` and public hosts
    /// only), reaching the network through `fetch`, a transport that
    /// follows no redirect (the Worker passes its own).
    #[must_use]
    pub fn over(fetch: Arc<dyn crate::atproto::Fetch>) -> Bluesky {
        Bluesky::new(Atproto::new(crate::atproto::Config::default(), fetch))
    }

    /// [`Bluesky::over`] the native daemon's transport,
    /// [`crate::atproto::default_fetch`].
    #[cfg(not(target_arch = "wasm32"))]
    #[must_use]
    pub fn native() -> Bluesky {
        Bluesky::over(crate::atproto::default_fetch())
    }
}

/// What a start tells the person when what they typed names no account
/// it can reach.
const NO_ACCOUNT: &str = "No Bluesky account answers to that handle.";

/// What a failed start tells the person (a [`ConnectionError::BadHint`])
/// or logs (a [`ConnectionError::Upstream`]): what they typed is no
/// account this connection can start from, or the network failed.
fn start_error(e: &AtprotoError, hinted: bool) -> ConnectionError {
    match e {
        AtprotoError::InvalidIdentifier(_) => {
            ConnectionError::BadHint("That is not a Bluesky handle or DID.".into())
        }
        // A handle that resolves to no account and one whose URL the
        // fetch guard refuses as written answer alike. A host name that
        // resolves to a private address is a fetch that failed, as one
        // that does not resolve is (`Upstream`), so a start tells no one
        // which internal names exist.
        AtprotoError::Resolve(_) | AtprotoError::Refused { .. } if hinted => {
            ConnectionError::BadHint(NO_ACCOUNT.into())
        }
        other => ConnectionError::Upstream(format!("{}: {other}", other.code())),
    }
}

/// What a failed finish is: a callback that is not the flow's (its state,
/// its issuer, or the flow state itself), a refusal, an account this
/// daemon does not take, or a provider that could not confirm who signed
/// in (logged with its code).
fn finish_error(e: AtprotoError, cb: &Callback) -> ConnectionError {
    match e {
        AtprotoError::FlowInvalid
        | AtprotoError::FlowExpired
        | AtprotoError::StateMismatch
        | AtprotoError::IssuerMismatch => ConnectionError::Flow,
        AtprotoError::Denied(_) if cb.error.is_none() && cb.code.is_none() => {
            ConnectionError::NoCode
        }
        AtprotoError::Denied(_) => ConnectionError::Denied,
        other => ConnectionError::Upstream(format!("{}: {other}", other.code())),
    }
}

/// `redirect_uri` without [`CALLBACK_PATH`]: the origin a sign-in started
/// on.
fn origin_of(redirect_uri: &str) -> Result<&str, ConnectionError> {
    redirect_uri
        .strip_suffix(CALLBACK_PATH)
        .ok_or_else(|| ConnectionError::Upstream(format!("not a callback URL: {redirect_uri}")))
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl Connection for Bluesky {
    fn id(&self) -> &str {
        BLUESKY
    }

    fn protocol(&self) -> Protocol {
        Protocol::Atproto
    }

    fn label(&self) -> &str {
        "Bluesky"
    }

    fn needs_handle(&self) -> bool {
        true
    }

    /// `origin`, but `http://127.0.0.1:<port>` for `http://localhost:<port>`
    /// (and `http://[::1]:<port>`): atproto's loopback client returns there
    /// ([`Client::for_origin`]).
    fn callback_origin(&self, origin: &str) -> String {
        match Client::for_origin(origin) {
            Ok(c) => c
                .redirect_uri
                .strip_suffix(CALLBACK_PATH)
                .unwrap_or(origin)
                .to_string(),
            Err(_) => origin.to_string(),
        }
    }

    async fn start(&self, req: StartRequest<'_>) -> Result<Started, ConnectionError> {
        let client = Client::for_origin(origin_of(req.redirect_uri)?)
            .map_err(|e| ConnectionError::Upstream(format!("{}: {e}", e.code())))?;
        let started = self
            .atproto
            .start(&client, req.hint, req.token, req.now, "")
            .await
            .map_err(|e| start_error(&e, req.hint.is_some()))?;
        Ok(Started {
            redirect: started.authorize_url,
            flow: started.flow,
        })
    }

    async fn finish(&self, req: FinishRequest<'_>) -> Result<VerifiedIdentity, ConnectionError> {
        let q = |k: &str| req.query.get(k).cloned();
        let cb = Callback {
            code: q("code"),
            state: q("state"),
            iss: q("iss"),
            error: q("error"),
        };
        let v = self
            .atproto
            .finish(req.flow, req.token, req.now, &cb)
            .await
            .map_err(|e| finish_error(e, &cb))?;
        let mut identity =
            VerifiedIdentity::from_provider_verification(BLUESKY, Protocol::Atproto, &v.did);
        // What could not be checked (an outage) keeps what the last
        // sign-in left; what was checked replaces it.
        if v.handle_unchecked {
            identity = identity.with_handle_unchecked();
        } else if let Some(h) = &v.handle {
            identity = identity.with_handle(h);
        }
        if v.profile_unchecked {
            identity = identity.with_profile_unchecked();
        } else {
            if let Some(n) = &v.display_name {
                identity = identity.with_display_name(n);
            }
            if let Some(a) = &v.avatar_url {
                identity = identity.with_avatar_url(a);
            }
        }
        Ok(identity)
    }
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;
    use crate::atproto::tests::{ALICE, AUTH2, Fake, MALLORY, NOW, ORIGIN, TOKEN, World, setup};
    use crate::connections::{Flow, MAX_FLOW_COOKIE, seal_flow};
    use std::collections::BTreeMap;

    fn redirect_uri() -> String {
        format!("{ORIGIN}{CALLBACK_PATH}")
    }

    /// Starts a sign-in through the connection for `hint` and has the
    /// person approve it: the flow state and the callback's query.
    async fn approved(
        b: &Bluesky,
        fake: &Fake,
        hint: Option<&str>,
    ) -> (String, BTreeMap<String, String>) {
        let started = b
            .start(StartRequest {
                redirect_uri: &redirect_uri(),
                hint,
                token: TOKEN,
                now: NOW,
            })
            .await
            .expect("started");
        let url = url::Url::parse(&started.redirect).unwrap();
        let q: BTreeMap<_, _> = url.query_pairs().into_owned().collect();
        let (code, form) = fake.0.lock().unwrap().approve(&q["request_uri"]);
        let mut cb = BTreeMap::new();
        cb.insert("code".to_string(), code);
        cb.insert("state".to_string(), form["state"].clone());
        cb.insert("iss".to_string(), url.origin().ascii_serialization());
        (started.flow, cb)
    }

    async fn finish(
        b: &Bluesky,
        flow: &str,
        query: &BTreeMap<String, String>,
    ) -> Result<VerifiedIdentity, ConnectionError> {
        b.finish(FinishRequest {
            flow,
            query,
            redirect_uri: &redirect_uri(),
            token: TOKEN,
            now: NOW,
        })
        .await
    }

    fn bluesky(w: World) -> (Bluesky, Arc<Fake>) {
        let (at, fake) = setup(w);
        (Bluesky::new(at), fake)
    }

    #[test]
    fn bluesky_is_an_atproto_connection_that_asks_for_a_handle() {
        let (b, _) = bluesky(World::standard());
        assert_eq!(
            (b.id(), b.protocol(), b.label(), b.needs_handle()),
            ("bluesky", Protocol::Atproto, "Bluesky", true)
        );
        assert_eq!(b.callback_origin(ORIGIN), ORIGIN);
        assert_eq!(
            b.callback_origin("http://localhost:7490"),
            "http://127.0.0.1:7490"
        );
        assert_eq!(
            b.callback_origin("http://127.0.0.1:7490"),
            "http://127.0.0.1:7490"
        );
    }

    #[tokio::test]
    async fn a_handle_signs_in_as_its_did_with_its_verified_handle() {
        let (b, fake) = bluesky(World::standard());
        let (flow, cb) = approved(&b, &fake, Some("alice.example.com")).await;
        let id = finish(&b, &flow, &cb).await.unwrap();
        assert_eq!(
            (
                id.connection(),
                id.protocol(),
                id.subject(),
                id.handle(),
                id.display_name()
            ),
            (
                "bluesky",
                Protocol::Atproto,
                ALICE,
                Some("alice.example.com"),
                Some("Alice")
            )
        );
    }

    #[tokio::test]
    async fn the_flow_fits_its_cookie_with_room_to_spare() {
        let (b, fake) = bluesky(World::standard());
        let (state, _) = approved(&b, &fake, Some(ALICE)).await;
        // A flow returning to a long path.
        let flow = Flow {
            connection: BLUESKY.into(),
            expires: NOW + 600,
            next: format!("/a/{}", "x".repeat(1000)),
            state,
        };
        let value = seal_flow(TOKEN, &flow).expect("fits");
        assert!(
            value.len() + 1500 < MAX_FLOW_COOKIE,
            "the cookie is {} bytes",
            value.len()
        );
    }

    #[tokio::test]
    async fn atproto_failures_map_to_what_the_person_is_told() {
        let (b, fake) = bluesky(World::standard());
        let start = |hint: &'static str| {
            let b = b.clone();
            async move {
                b.start(StartRequest {
                    redirect_uri: &redirect_uri(),
                    hint: Some(hint),
                    token: TOKEN,
                    now: NOW,
                })
                .await
                .unwrap_err()
            }
        };
        assert!(matches!(
            start("not a handle").await,
            ConnectionError::BadHint(_)
        ));
        assert_eq!(
            start("nobody.example.com").await,
            ConnectionError::BadHint(NO_ACCOUNT.into())
        );
        // A DID with no document (unknown to the directory, or a did:web
        // host that has none) names no account either.
        for did in [
            "did:plc:aaaaaaaaaaaaaaaaaaaaaaaa",
            "did:web:nobody.example.com",
        ] {
            assert_eq!(
                start(did).await,
                ConnectionError::BadHint(NO_ACCOUNT.into()),
                "{did}"
            );
        }
        // A handle on a host the fetch guard refuses (a private address)
        // answers as one that names no account.
        assert_eq!(
            start_error(
                &AtprotoError::Refused {
                    url: "https://internal.example/.well-known/atproto-did".into(),
                    why: "a private address".into(),
                },
                true
            ),
            ConnectionError::BadHint(NO_ACCOUNT.into())
        );

        // The callback names another issuer: not this flow's.
        let (flow, mut cb) = approved(&b, &fake, Some("alice.example.com")).await;
        cb.insert("iss".into(), AUTH2.into());
        assert_eq!(finish(&b, &flow, &cb).await, Err(ConnectionError::Flow));
        // Another state.
        let (flow, mut cb) = approved(&b, &fake, Some("alice.example.com")).await;
        cb.insert("state".into(), "forged".into());
        assert_eq!(finish(&b, &flow, &cb).await, Err(ConnectionError::Flow));
        // Declined, and no code.
        let (flow, mut cb) = approved(&b, &fake, Some("alice.example.com")).await;
        cb.remove("code");
        assert_eq!(finish(&b, &flow, &cb).await, Err(ConnectionError::NoCode));
        cb.insert("error".into(), "access_denied".into());
        assert_eq!(finish(&b, &flow, &cb).await, Err(ConnectionError::Denied));

        // The entryway's server signs in an account it has no authority
        // over: logged, never shown.
        let mut w = World::standard();
        w.token_sub = MALLORY.into();
        let (b, fake) = bluesky(w);
        let (flow, cb) = approved(&b, &fake, None).await;
        let e = finish(&b, &flow, &cb).await.unwrap_err();
        assert!(
            matches!(&e, ConnectionError::Upstream(m) if m.starts_with("authority_failed")),
            "{e:?}"
        );
    }
}
