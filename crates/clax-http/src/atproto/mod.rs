//! Sign-in with an AT Protocol (Bluesky) account: a public OAuth client
//! that proves a DID and keeps no tokens (<https://atproto.com/specs/oauth>).
//!
//! - [`Atproto::start`] resolves what the person typed (a handle, a DID, or
//!   nothing for the [`Config::entryway`]) to its authorization server,
//!   pushes the authorization request (PAR, PKCE S256, DPoP with a fresh
//!   ES256 key) and answers the URL to send the browser to, with the flow
//!   state sealed for a cookie ([`Started`]).
//! - [`Atproto::finish`] opens that flow state, checks the callback's
//!   `state` and `iss`, exchanges the code (DPoP), and verifies authority:
//!   the token's `sub` is the DID the flow started for (when it started
//!   for one), and resolving `sub` afresh leads to a PDS whose
//!   authorization server is the issuer that answered. Only then does it
//!   answer a [`VerifiedAtproto`]; its handle is the DID document's, and
//!   only when that handle resolves back to the DID. The tokens are
//!   dropped there, never returned or logged.
//! - [`client_metadata`] is the document served at
//!   [`CLIENT_METADATA_PATH`], whose URL is the client ID;
//!   [`Client::for_origin`] picks that or, for an `http://localhost`
//!   origin, atproto's loopback client ID.
//!
//! Every request goes through one guard ([`fetch`]): `https` only (unless
//! [`Config::allow_insecure`]), no credentials in URLs, no `localhost`, no
//! literal loopback, private, link-local or unique-local address, a
//! timeout and a size cap, read no further than the cap, and no redirects
//! (a [`Fetch`] never follows one, and a 3xx is an error). A whole
//! [`Atproto::start`], and what [`Atproto::finish`] needs to prove who
//! signed in, have a deadline of their own ([`Config::step_timeout`]),
//! however many requests they make. The transport is
//! a [`Fetch`]: natively [`default_fetch`], [`NetFetch`] (which also
//! refuses host names resolving to non-public addresses, and pins the
//! connection to the vetted ones); on the Worker its own, over the global
//! `fetch` with `redirect: "manual"` (`crates/clax-worker/src/atproto_fetch.rs`).

mod dpop;
mod fetch;
mod oauth;
mod resolve;
mod seal;
#[cfg(test)]
#[warn(clippy::disallowed_methods)]
pub(crate) mod tests;

pub use fetch::{Fetch, FetchError, Method, Request, Response};
#[cfg(not(target_arch = "wasm32"))]
pub use fetch::{NetFetch, ReqwestFetch, default_fetch};
pub use oauth::{
    CALLBACK_PATH, CLIENT_METADATA_PATH, Callback, Client, FLOW_TTL_SECS, MAX_EXTRA, Started,
    VerifiedAtproto, client_metadata,
};

use std::sync::Arc;
use std::time::Duration;

/// The DNS-over-HTTPS JSON API handles' `_atproto` TXT records are read
/// through (the Worker has no DNS).
pub const DNS_BASE: &str = "https://cloudflare-dns.com/dns-query";
/// The `did:plc` directory.
pub const PLC_BASE: &str = "https://plc.directory";
/// The AppView public profiles are read from.
pub const APPVIEW_BASE: &str = "https://public.api.bsky.app";
/// Where a sign-in that names no account starts.
pub const ENTRYWAY: &str = "https://bsky.social";
/// Longest body any one request may answer, in bytes.
pub const MAX_BODY: usize = 256 * 1024;
/// Longest any one request may take.
pub const TIMEOUT: Duration = Duration::from_secs(10);
/// Longest a start may take, or a finish until the account is proved,
/// whatever hosts it asks.
pub const STEP_TIMEOUT: Duration = Duration::from_secs(30);
/// Longest a finish then waits for what is only shown: the handle's check
/// and the public profile, read side by side.
pub const DISPLAY_TIMEOUT: Duration = Duration::from_secs(5);

/// The `User-Agent` every request carries.
pub const USER_AGENT: &str = concat!(
    "Clax/",
    env!("CARGO_PKG_VERSION"),
    " (+https://github.com/empathic/clax)"
);

/// Where the resolver and the client reach, and how far.
#[derive(Debug, Clone)]
pub struct Config {
    /// [`DNS_BASE`], or another DNS-over-HTTPS JSON API's.
    pub dns_base: String,
    /// [`PLC_BASE`], or another `did:plc` directory's.
    pub plc_base: String,
    /// [`APPVIEW_BASE`], or another AppView's.
    pub appview_base: String,
    /// [`ENTRYWAY`], or another server a sign-in without a hint starts at
    /// (a PDS or an authorization server).
    pub entryway: String,
    /// Lets requests go to `http` URLs, `localhost` and non-public
    /// addresses: for a development PDS only, never in production.
    pub allow_insecure: bool,
    /// Each request's deadline ([`TIMEOUT`]).
    pub timeout: Duration,
    /// A start's deadline, and a finish's to prove the account
    /// ([`STEP_TIMEOUT`]).
    pub step_timeout: Duration,
    /// A finish's deadline for the handle and the profile, once the
    /// account is proved ([`DISPLAY_TIMEOUT`]).
    pub display_timeout: Duration,
    /// Each request's body cap ([`MAX_BODY`]).
    pub max_body: usize,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            dns_base: DNS_BASE.into(),
            plc_base: PLC_BASE.into(),
            appview_base: APPVIEW_BASE.into(),
            entryway: ENTRYWAY.into(),
            allow_insecure: false,
            timeout: TIMEOUT,
            step_timeout: STEP_TIMEOUT,
            display_timeout: DISPLAY_TIMEOUT,
            max_body: MAX_BODY,
        }
    }
}

/// The AT Protocol sign-in client: a [`Config`] and the [`Fetch`] it
/// reaches the network through.
#[derive(Clone)]
pub struct Atproto {
    pub config: Config,
    pub fetch: Arc<dyn Fetch>,
}

impl std::fmt::Debug for Atproto {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Atproto")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

impl Atproto {
    #[must_use]
    pub fn new(config: Config, fetch: Arc<dyn Fetch>) -> Atproto {
        Atproto { config, fetch }
    }

    pub(crate) fn resolver(&self) -> resolve::Resolver<'_> {
        resolve::Resolver {
            cfg: &self.config,
            fetch: self.fetch.as_ref(),
        }
    }
}

/// Why a sign-in step failed. [`AtprotoError::code`] is a stable code for
/// logs and pages; the text says what happened, never holds a token, and
/// is one line of bounded length whatever a remote server sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AtprotoError {
    /// What the person typed is neither a handle nor a supported DID.
    InvalidIdentifier(String),
    /// The public origin cannot be a client (not `https`, nor a loopback
    /// `http` origin).
    InvalidOrigin(String),
    /// A URL the guard refuses as written (scheme, credentials, host,
    /// literal address), before any request.
    Refused { url: String, why: String },
    /// A request failed, or answered something unusable. A host name that
    /// resolves to a non-public address fails so too, as one that does not
    /// resolve: which internal names exist is for the log's `why` alone.
    Fetch { url: String, why: String },
    /// The step named took longer than [`Config::step_timeout`].
    TimedOut(&'static str),
    /// A handle or DID did not resolve.
    Resolve(String),
    /// A server's metadata breaks the specification.
    Metadata(String),
    /// The authorization server refused a request (`error`, and its
    /// `error_description` when it gave one).
    OAuth {
        step: &'static str,
        error: String,
        description: Option<String>,
    },
    /// The callback carried an error: the person declined, or the server
    /// failed.
    Denied(String),
    /// The caller's `extra` is over [`MAX_EXTRA`] bytes.
    ExtraTooLong,
    /// The flow state is not one this daemon sealed (tampered, another
    /// daemon token, or malformed).
    FlowInvalid,
    /// The flow state is past its expiry.
    FlowExpired,
    /// The callback's `state` is not the flow's, or it has none.
    StateMismatch,
    /// The callback's `iss` is not the flow's issuer, or it has none.
    IssuerMismatch,
    /// The token's subject is not the account the flow started for, or its
    /// DID does not lead back to the issuer that answered.
    Authority(String),
}

impl AtprotoError {
    /// The error's stable code.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            AtprotoError::InvalidIdentifier(_) => "invalid_identifier",
            AtprotoError::InvalidOrigin(_) => "invalid_origin",
            AtprotoError::Refused { .. } => "refused_host",
            AtprotoError::Fetch { .. } => "fetch_failed",
            AtprotoError::TimedOut(_) => "timed_out",
            AtprotoError::Resolve(_) => "resolve_failed",
            AtprotoError::Metadata(_) => "bad_metadata",
            AtprotoError::OAuth { .. } => "oauth_error",
            AtprotoError::Denied(_) => "denied",
            AtprotoError::ExtraTooLong => "extra_too_long",
            AtprotoError::FlowInvalid => "flow_invalid",
            AtprotoError::FlowExpired => "flow_expired",
            AtprotoError::StateMismatch => "state_mismatch",
            AtprotoError::IssuerMismatch => "issuer_mismatch",
            AtprotoError::Authority(_) => "authority_failed",
        }
    }
}

/// Longest quotation of a remote server's text or URL in an error, in
/// characters.
const MAX_QUOTE: usize = 200;
/// Longest message of our own around such quotations, in characters.
const MAX_MESSAGE: usize = 600;

/// `text` as an error may quote it: on one line (each control character
/// and line separator is U+FFFD), cut to `max` characters and an ellipsis.
fn quoted(text: &str, max: usize) -> String {
    let mut chars = text.chars().map(|c| {
        if c.is_control() || matches!(c, '\u{2028}' | '\u{2029}') {
            char::REPLACEMENT_CHARACTER
        } else {
            c
        }
    });
    let mut out: String = chars.by_ref().take(max).collect();
    if chars.next().is_some() {
        out.push('…');
    }
    out
}

impl std::fmt::Display for AtprotoError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let quote = |t: &str| quoted(t, MAX_QUOTE);
        match self {
            AtprotoError::InvalidIdentifier(m) => {
                write!(f, "not a handle or DID: {}", quote(m))
            }
            AtprotoError::InvalidOrigin(m) => write!(f, "not a client origin: {m}"),
            AtprotoError::Refused { url, why } => {
                write!(f, "refused {}: {}", quote(url), quote(why))
            }
            AtprotoError::Fetch { url, why } => {
                write!(f, "fetching {}: {}", quote(url), quote(why))
            }
            AtprotoError::TimedOut(step) => write!(f, "the {step} took too long"),
            AtprotoError::Resolve(m) | AtprotoError::Metadata(m) | AtprotoError::Authority(m) => {
                f.write_str(&quoted(m, MAX_MESSAGE))
            }
            AtprotoError::OAuth {
                step,
                error,
                description,
            } => {
                write!(f, "{step} refused: {}", quote(error))?;
                if let Some(d) = description {
                    write!(f, " ({})", quote(d))?;
                }
                Ok(())
            }
            AtprotoError::Denied(e) => {
                write!(f, "the authorization server answered {}", quote(e))
            }
            AtprotoError::ExtraTooLong => {
                write!(f, "the flow's extra is over {MAX_EXTRA} bytes")
            }
            AtprotoError::FlowInvalid => f.write_str("the sign-in's flow state is not valid"),
            AtprotoError::FlowExpired => f.write_str("the sign-in expired"),
            AtprotoError::StateMismatch => f.write_str("the callback's state is not the flow's"),
            AtprotoError::IssuerMismatch => f.write_str("the callback's issuer is not the flow's"),
        }
    }
}

impl std::error::Error for AtprotoError {}
