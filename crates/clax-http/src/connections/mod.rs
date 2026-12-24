//! Connections: the configured ways to sign in with an outside identity
//! (spec 2026-12-10-identity-connections-design, "Connections"). Each is a
//! [`Connection`]: a stable ID (`github`, `bluesky`, later an instance's
//! own), the [`Protocol`] it speaks, the name a person knows it by, and a
//! two-step flow: [`Connection::start`] answers where to send the browser
//! and the connection's own flow state, and [`Connection::finish`] turns
//! the provider's callback into a [`VerifiedIdentity`], only once the
//! protocol has verified who signed in. Nothing else makes one.
//!
//! The daemon holds its connections in a [`Connections`] registry, in the
//! order sign-in offers them; `clax-server` routes `GET /auth/{connection}`
//! and `GET /auth/{connection}/callback` through it.
//!
//! **The flow cookie** ([`Flow`]) carries the flow between the two steps:
//! the connection's ID, when it expires, where the sign-in returns to
//! (`next`), and the connection's own flow state, which is opaque here (GitHub's
//! `state` and PKCE verifier; an AT Protocol flow sealed by
//! [`crate::atproto`]). The whole is MACed with a key of the daemon
//! token's, so nothing in it can be changed or moved to another
//! connection. A connection whose state holds key material seals it
//! itself (as [`crate::atproto`] does) before it reaches the cookie. Each
//! connection has a cookie of its own ([`flow_cookie_name`]), so flows
//! with two connections in two tabs do not undo each other.

pub mod bluesky;
pub mod github;

use base64::Engine as _;
use clax_store::identities::{Protocol, VerifiedIdentity};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::Arc;

/// How long a sign-in may take between its start and its callback.
pub const FLOW_TTL_SECS: i64 = 600;
/// The longest flow cookie value [`seal_flow`] makes, in bytes: under a
/// browser's 4,096-byte cookie, with room for its name and attributes.
pub const MAX_FLOW_COOKIE: usize = 3_900;

/// What [`Connection::start`] is given.
#[derive(Clone, Copy, Debug)]
pub struct StartRequest<'a> {
    /// Where the provider sends the browser back to: the public origin and
    /// the connection's callback path ([`callback_path`]).
    pub redirect_uri: &'a str,
    /// The account the person named, for a connection that
    /// [`Connection::needs_handle`]: a handle (trimmed, without a leading
    /// `@`, lowercased) or a DID (as typed); `None` when none was given.
    pub hint: Option<&'a str>,
    /// The daemon token, the key a connection seals its flow state with.
    pub token: &'a str,
    /// The store's clock, in Unix seconds.
    pub now: i64,
}

/// A started sign-in.
#[derive(Clone, PartialEq, Eq)]
pub struct Started {
    /// Where to send the browser.
    pub redirect: String,
    /// The connection's own flow state, kept in the flow cookie until the
    /// callback and handed back to [`Connection::finish`]: printable ASCII
    /// with no space, `"`, `,`, `;` or `\` (a cookie value's characters).
    pub flow: String,
}

impl std::fmt::Debug for Started {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Started")
            .field("redirect", &self.redirect)
            .finish_non_exhaustive()
    }
}

/// What [`Connection::finish`] is given.
#[derive(Clone, Copy, Debug)]
pub struct FinishRequest<'a> {
    /// What [`Started::flow`] held, from a flow cookie this daemon MACed
    /// for this connection, not expired.
    pub flow: &'a str,
    /// The callback's query parameters.
    pub query: &'a BTreeMap<String, String>,
    /// The redirect URI the flow started with.
    pub redirect_uri: &'a str,
    /// The daemon token.
    pub token: &'a str,
    /// The store's clock, in Unix seconds.
    pub now: i64,
}

/// Why a connection's step failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConnectionError {
    /// The person, or the provider, declined (the callback's `error`).
    Denied,
    /// The hint names no account this connection can start from: what to
    /// tell the person.
    BadHint(String),
    /// The callback does not belong to the flow (its `state` does not
    /// match, or the flow state is not this daemon's).
    Flow,
    /// The callback carries no code.
    NoCode,
    /// The provider could not confirm who signed in (unreachable, refused
    /// the exchange, answered something else): logged, never shown.
    Upstream(String),
}

impl std::fmt::Display for ConnectionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ConnectionError::Denied => f.write_str("declined"),
            ConnectionError::BadHint(why) => write!(f, "bad hint: {why}"),
            ConnectionError::Flow => f.write_str("the callback is not this flow's"),
            ConnectionError::NoCode => f.write_str("no code"),
            ConnectionError::Upstream(why) => f.write_str(why),
        }
    }
}

/// A way to sign in with an outside identity (see the module docs).
///
/// Its futures are `Send` natively and not on the Worker (wasm32), where
/// the caller wraps them with [`clax_rt::sendable`].
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
pub trait Connection: Send + Sync + std::fmt::Debug {
    /// Its stable ID: the path segment of `/auth/{id}`, and the
    /// `connection` its identities, sessions and audit record name. 1 to
    /// 64 lowercase ASCII letters, digits and hyphens
    /// ([`clax_core::config::connection_id_ok`]).
    fn id(&self) -> &str;

    /// The protocol it speaks.
    fn protocol(&self) -> Protocol;

    /// The name a person knows it by ("GitHub", "Bluesky").
    fn label(&self) -> &str;

    /// Whether its sign-in starts from a handle the person types (the
    /// `hint` of the sign-in page's form, `POST /auth/{id}`).
    fn needs_handle(&self) -> bool {
        false
    }

    /// The origin its provider sends the browser back to when the public
    /// origin is `origin` (normalized): `origin` itself, unless the
    /// protocol returns elsewhere (atproto's loopback client returns to
    /// `http://127.0.0.1:<port>` for `http://localhost:<port>`). A sign-in
    /// starts on the public origin, where its flow cookie is set, and a
    /// callback that arrives on another origin is sent back there.
    fn callback_origin(&self, origin: &str) -> String {
        origin.to_string()
    }

    /// Starts a sign-in: where to send the browser, and the flow state to
    /// keep until the callback.
    ///
    /// # Errors
    /// [`ConnectionError::BadHint`] for a hint it cannot start from;
    /// [`ConnectionError::Upstream`] when the provider could not be
    /// reached.
    async fn start(&self, req: StartRequest<'_>) -> Result<Started, ConnectionError>;

    /// Finishes a sign-in from its callback: the identity, once the
    /// protocol verified it (the callback is the flow's, the code was
    /// exchanged, the provider named the subject with authority to).
    ///
    /// # Errors
    /// [`ConnectionError::Flow`], [`ConnectionError::Denied`],
    /// [`ConnectionError::NoCode`] or [`ConnectionError::Upstream`].
    async fn finish(&self, req: FinishRequest<'_>) -> Result<VerifiedIdentity, ConnectionError>;
}

impl dyn Connection + '_ {
    /// Where its callback is: [`callback_path`] of its ID, the only one
    /// the daemon serves, so not a connection's to choose.
    pub fn callback_path(&self) -> String {
        callback_path(self.id())
    }
}

/// A connection the daemon offers.
#[derive(Clone, Debug)]
pub struct Registered {
    pub connection: Arc<dyn Connection>,
}

/// A connection as `GET /api/hosted/me` lists it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ConnectionView {
    pub id: String,
    pub protocol: Protocol,
    pub label: String,
    pub needs_handle: bool,
}

/// The connections a daemon offers, in the order sign-in offers them, by
/// ID.
#[derive(Clone, Debug, Default)]
pub struct Connections(Vec<Registered>);

impl Connections {
    /// These connections with `connection` too: last, or in place of the
    /// one with its ID.
    #[must_use]
    pub fn with(mut self, connection: Arc<dyn Connection>) -> Connections {
        let r = Registered { connection };
        match self
            .0
            .iter_mut()
            .find(|x| x.connection.id() == r.connection.id())
        {
            Some(x) => *x = r,
            None => self.0.push(r),
        }
        self
    }

    /// The connection with ID `id`, if it is offered.
    pub fn get(&self, id: &str) -> Option<&Registered> {
        self.0.iter().find(|r| r.connection.id() == id)
    }

    pub fn iter(&self) -> impl Iterator<Item = &Registered> {
        self.0.iter()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Each connection as `GET /api/hosted/me` lists it, in order.
    pub fn views(&self) -> Vec<ConnectionView> {
        self.0
            .iter()
            .map(|r| ConnectionView {
                id: r.connection.id().to_string(),
                protocol: r.connection.protocol(),
                label: r.connection.label().to_string(),
                needs_handle: r.connection.needs_handle(),
            })
            .collect()
    }
}

/// A flow between [`Connection::start`] and [`Connection::finish`], as its
/// cookie keeps it (see the module docs).
#[derive(Clone, PartialEq, Eq)]
pub struct Flow {
    /// The connection's ID.
    pub connection: String,
    /// When it expires, in Unix seconds.
    pub expires: i64,
    /// Where the sign-in returns to: a path on the public origin.
    pub next: String,
    /// The connection's own flow state ([`Started::flow`]).
    pub state: String,
}

impl std::fmt::Debug for Flow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Flow")
            .field("connection", &self.connection)
            .field("expires", &self.expires)
            .field("next", &self.next)
            .finish_non_exhaustive()
    }
}

/// The flow cookie's fields but the connection's state.
#[derive(Serialize, Deserialize)]
struct FlowMeta {
    #[serde(rename = "c")]
    connection: String,
    #[serde(rename = "e")]
    expires: i64,
    #[serde(rename = "n")]
    next: String,
}

/// The name of connection `id`'s flow cookie: `clax_flow_<id>`, or
/// `__Host-clax_flow_<id>` on an `https` origin (`secure`).
pub fn flow_cookie_name(id: &str, secure: bool) -> String {
    if secure {
        format!("__Host-clax_flow_{id}")
    } else {
        format!("clax_flow_{id}")
    }
}

/// Whether `s` holds only a cookie value's characters (printable ASCII
/// but space, `"`, `,`, `;` and `\`).
fn cookie_safe(s: &str) -> bool {
    s.bytes()
        .all(|b| b.is_ascii_graphic() && !matches!(b, b'"' | b',' | b';' | b'\\'))
}

fn flow_mac(token: &str, body: &str) -> String {
    crate::hosted::keyed_mac(token, "clax connection flow", body)
}

/// `flow` as its cookie's value, MACed under the daemon token `token`:
/// `<meta>.<state>.<mac>`, the meta base64url JSON. `None` when the
/// connection's state is not cookie-safe or the whole would pass
/// [`MAX_FLOW_COOKIE`].
pub fn seal_flow(token: &str, flow: &Flow) -> Option<String> {
    if !cookie_safe(&flow.state) {
        return None;
    }
    let meta = serde_json::to_vec(&FlowMeta {
        connection: flow.connection.clone(),
        expires: flow.expires,
        next: flow.next.clone(),
    })
    .ok()?;
    let body = format!(
        "{}.{}",
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(meta),
        flow.state
    );
    let value = format!("{body}.{}", flow_mac(token, &body));
    (value.len() <= MAX_FLOW_COOKIE).then_some(value)
}

/// `flow` sealed as [`seal_flow`] does, its `next` given up for `/` when
/// only that keeps it within [`MAX_FLOW_COOKIE`] (a `next` the sign-in
/// may return to can be long, and its JSON escapes longer): the cookie's
/// value and the flow it holds. `None` when even that does not fit, or the
/// connection's state is not cookie-safe.
pub fn seal_flow_fitting(token: &str, flow: Flow) -> Option<(String, Flow)> {
    if let Some(v) = seal_flow(token, &flow) {
        return Some((v, flow));
    }
    let home = Flow {
        next: "/".into(),
        ..flow
    };
    seal_flow(token, &home).map(|v| (v, home))
}

/// The flow `value` (a flow cookie's) holds, when it is this daemon's
/// (its MAC under `token`), made for connection `connection`, and not
/// expired at `now` (Unix seconds).
pub fn open_flow(token: &str, connection: &str, value: &str, now: i64) -> Option<Flow> {
    let (body, mac) = value.rsplit_once('.')?;
    if !clax_core::secret::constant_time_eq(mac.as_bytes(), flow_mac(token, body).as_bytes()) {
        return None;
    }
    let (meta, state) = body.split_once('.')?;
    let meta = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(meta)
        .ok()?;
    let meta: FlowMeta = serde_json::from_slice(&meta).ok()?;
    (meta.connection == connection && now < meta.expires).then(|| Flow {
        connection: meta.connection,
        expires: meta.expires,
        next: meta.next,
        state: state.to_string(),
    })
}

/// Where the callback of the connection with ID `id` is:
/// `/auth/<id>/callback`.
pub fn callback_path(id: &str) -> String {
    format!("/auth/{id}/callback")
}

/// Whether `path` is a connection's route: `/auth/<id>` or
/// `/auth/<id>/callback`, `<id>` a connection ID's shape
/// ([`clax_core::config::connection_id_ok`]).
pub fn auth_route(path: &str) -> bool {
    let Some(rest) = path.strip_prefix("/auth/") else {
        return false;
    };
    let id = rest.strip_suffix("/callback").unwrap_or(rest);
    clax_core::config::connection_id_ok(id)
}

/// Whether `c` is an invisible format character that text copied from a
/// page can carry: a zero-width character, a direction mark, embedding or
/// isolate, a word joiner or a byte order mark. No handle or DID has one.
fn invisible(c: char) -> bool {
    matches!(
        c,
        '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'
            | '\u{2066}'..='\u{2069}'
            | '\u{FEFF}'
    )
}

/// `raw` as a sign-in hint: its invisible format characters dropped,
/// trimmed, a leading `@` dropped; a DID otherwise kept as it is, a handle
/// lowercased; `None` when nothing is left, or for one of more than 2,048
/// bytes or with a space or control character.
pub fn hint(raw: &str) -> Option<String> {
    let visible: String = raw.chars().filter(|c| !invisible(*c)).collect();
    let h = visible.trim();
    let h = h.strip_prefix('@').unwrap_or(h).trim();
    if h.is_empty() || h.len() > 2048 || h.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return None;
    }
    Some(if h.starts_with("did:") {
        h.to_string()
    } else {
        h.to_lowercase()
    })
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;

    fn flow() -> Flow {
        Flow {
            connection: "github".into(),
            expires: 1_000,
            next: "/a/x?y=1".into(),
            state: "st4te.v3rifier_-".into(),
        }
    }

    #[test]
    fn a_flow_opens_only_under_its_token_for_its_connection_before_it_expires() {
        let f = flow();
        let v = seal_flow("tok", &f).unwrap();
        assert!(cookie_safe(&v), "{v}");
        assert_eq!(open_flow("tok", "github", &v, 999), Some(f.clone()));
        assert_eq!(open_flow("tok", "github", &v, 1_000), None, "expired");
        assert_eq!(open_flow("other", "github", &v, 999), None, "another token");
        assert_eq!(
            open_flow("tok", "bluesky", &v, 999),
            None,
            "another connection"
        );
        let (body, mac) = v.rsplit_once('.').unwrap();
        let tampered = format!("{}x.{mac}", body);
        assert_eq!(open_flow("tok", "github", &tampered, 999), None);
    }

    #[test]
    fn a_state_that_is_no_cookie_value_or_too_long_is_refused() {
        for bad in ["a b", "a;b", "a,b", "a\"b", "a\\b", "é"] {
            let f = Flow {
                state: bad.into(),
                ..flow()
            };
            assert_eq!(seal_flow("tok", &f), None, "{bad:?}");
        }
        let long = Flow {
            state: "x".repeat(MAX_FLOW_COOKIE),
            ..flow()
        };
        assert_eq!(seal_flow("tok", &long), None);
    }

    #[test]
    fn a_next_too_long_for_the_cookie_is_given_up_for_home() {
        // 2,048 quotes: JSON escapes each, base64 grows the whole by a third.
        let long = Flow {
            next: format!("/{}", "\"".repeat(2_047)),
            ..flow()
        };
        assert_eq!(seal_flow("tok", &long), None);
        let (v, sealed) = seal_flow_fitting("tok", long.clone()).unwrap();
        assert_eq!(sealed.next, "/");
        assert_eq!(open_flow("tok", "github", &v, 999), Some(sealed));
        let short = flow();
        let (_, kept) = seal_flow_fitting("tok", short.clone()).unwrap();
        assert_eq!(kept, short, "a next that fits is kept");
        let bad = Flow {
            state: "a b".into(),
            ..long
        };
        assert_eq!(seal_flow_fitting("tok", bad), None);
    }

    #[test]
    fn a_flow_cookie_is_named_after_its_connection() {
        assert_eq!(flow_cookie_name("github", false), "clax_flow_github");
        assert_eq!(
            flow_cookie_name("bluesky", true),
            "__Host-clax_flow_bluesky"
        );
    }

    #[test]
    fn a_callback_path_is_the_route_served_for_its_connection() {
        use clax_store::identities::GITHUB;
        assert_eq!(callback_path(GITHUB), github::CALLBACK_PATH);
        assert_eq!(
            callback_path(bluesky::BLUESKY),
            crate::atproto::CALLBACK_PATH
        );
        assert!(auth_route(&callback_path("acme")));
    }

    #[test]
    fn hints_are_lowercased_handles_or_dids_as_typed() {
        assert_eq!(
            hint(" @Alice.BSKY.social ").as_deref(),
            Some("alice.bsky.social")
        );
        assert_eq!(hint("did:plc:AbC").as_deref(), Some("did:plc:AbC"));
        assert_eq!(hint("@did:web:Ex.com").as_deref(), Some("did:web:Ex.com"));
        for pasted in [
            "\u{2068}@alice.bsky.social\u{2069}",
            "\u{202A} @alice.bsky.social\u{202C} ",
            "@\u{200E}alice.\u{200B}bsky.social\u{2060}",
            "\u{FEFF}alice.bsky.social",
        ] {
            assert_eq!(
                hint(pasted).as_deref(),
                Some("alice.bsky.social"),
                "{pasted:?}"
            );
        }
        assert_eq!(
            hint("\u{2066}did:plc:AbC\u{2069}").as_deref(),
            Some("did:plc:AbC")
        );
        for none in ["", " ", "@", "a b", "a\u{7}", "\u{200E}"] {
            assert_eq!(hint(none), None, "{none:?}");
        }
    }

    #[test]
    fn the_registry_keeps_its_order_and_one_connection_per_id() {
        #[derive(Debug)]
        struct Named(&'static str);
        #[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
        #[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
        impl Connection for Named {
            fn id(&self) -> &str {
                self.0
            }
            fn protocol(&self) -> Protocol {
                Protocol::GitHub
            }
            fn label(&self) -> &str {
                self.0
            }
            async fn start(&self, _: StartRequest<'_>) -> Result<Started, ConnectionError> {
                Err(ConnectionError::Denied)
            }
            async fn finish(
                &self,
                _: FinishRequest<'_>,
            ) -> Result<VerifiedIdentity, ConnectionError> {
                Err(ConnectionError::Denied)
            }
        }
        let gh = |id: &'static str| -> Arc<dyn Connection> { Arc::new(Named(id)) };
        let last = gh("github");
        let c = Connections::default()
            .with(gh("github"))
            .with(gh("acme"))
            .with(last.clone());
        let ids: Vec<_> = c.views().into_iter().map(|v| v.id).collect();
        assert_eq!(ids, ["github", "acme"]);
        assert!(Arc::ptr_eq(&c.get("github").unwrap().connection, &last));
        assert!(c.get("bluesky").is_none());
        assert!(Connections::default().is_empty());
    }
}
