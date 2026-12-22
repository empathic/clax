//! The decisions that matter, confirmed in the owner's browser while an
//! agent is live.
//!
//! An agent running as the owner's OS user can read the daemon token
//! (`<home>/daemon.json`) and call as the owner by hand. So while an agent
//! of the owner's on this machine is live, or ended less than
//! [`CONFIRMATION_TTL_SECS`] ago (so ending every session with the token
//! does not turn this off; [`clax_store::Store::agent_session_live`]), a
//! short list of decisions ([`Decision`]) made without a browser the owner
//! trusts waits for a click in that browser before it takes effect:
//!
//! 1. answering a question an agent asked;
//! 2. pushing an artifact to a remote;
//! 3. connecting a remote, and answering an agent's connection request;
//! 4. widening who may open a page (its site to the world, its site
//!    served without Clax's Content Security Policy, its public
//!    copy's link access, a share of it with a person, its comments
//!    turned on);
//! 5. approving a machine's connection, setting a person's rights, and
//!    revoking a person;
//! 6. pairing the Clax extension (minting its credential), which then
//!    acts as the owner's browser;
//! 7. deleting an artifact, a comment thread or a tag, and granting a page
//!    network hosts, sampling, or another page's documents.
//!
//! **An agent's own calls** of kind 7 always wait
//! ([`Decision::holds_agents`]): one of the owner's agents or a person's,
//! named by its session or its agent-channel marker, whether or not any
//! session is live, and in the Clax app's in-process core too. The
//! confirmation records who asked (`asked_by`), so it lets only that agent
//! make that call. An agent never answers one (`refuse_agents`, and
//! [`Confirming::may_answer`]). Any browser of the owner's makes these at
//! once, passkeys or not. A hosted daemon has no confirmations, so there an
//! agent's rights alone decide.
//!
//! An agent of another machine (a session with a grant) never holds the
//! token, so its being live makes no one else's call wait. A session an open job names is never
//! reaped, so it counts for as long as the job is open: its harness may
//! still be running.
//!
//! A route calls [`require_confirmation`] first, before it changes
//! anything. For a caller that needs one, its first call answers 202
//! `{status: "confirmation_pending", confirmation_id, confirm_url,
//! decision}` and changes nothing; the owner confirms or declines it in
//! their browser (`POST /api/confirmations/<id>`), and the same call made
//! again with the confirmation's ID in [`CONFIRMATION_HEADER`] goes ahead
//! once it is approved: 403 `declined` once declined, 410
//! `confirmation_expired` after [`CONFIRMATION_TTL_SECS`]. A confirmation
//! lets its own decision through once, and no other.
//!
//! Who needs one ([`Confirming`], read from
//! [`crate::identity::Browser`]): the owner (`Caller::Owner`) calling with
//! the token and no browser credential. Any owner browser session, the in-process app's
//! frame (the Clax app's shell, relayed through `clax_embed_call`) and a
//! paired extension decide at once, and any owner browser session or the
//! in-process frame may answer a confirmation. Every other caller (the
//! owner's agents, outside kind 7, and people and their agents) is left to
//! the route: this adds no power to anyone. A hosted daemon, whose token no
//! local agent reads, asks for none.
//!
//! **External drivers only.** Confirmation guards the drivers outside the
//! Clax app: the localhost daemon's token (`<home>/daemon.json`, read by
//! the CLI, the plugins and agents) and the extension's minted credential.
//! The Clax app keeps its own trust: its core runs in the app's process
//! with no listener and no `daemon.json` (`clax-embed`), so no external
//! driver reaches it, and every request it serves ([`AppState::embed`]) is
//! the app's own code or its WebViews'. It asks for none, whatever sessions
//! are live there, but for an agent's own calls of kind 7, the app's own
//! agent's included. On a localhost daemon a
//! session named `app` counts like any other: only a holder of the token,
//! an external driver, can register one there.
//!
//! **Passkeys** (opt-in, [`clax_store::passkeys`]): the owner may require
//! a passkey to confirm (WebAuthn with user verification,
//! [`clax_core::webauthn`]). While that is on and a passkey
//! is registered ([`clax_store::Store::passkeys_required`]), approving a
//! confirmation from a browser session also takes an assertion over a
//! challenge bound to that confirmation ([`check_assertion`]), and a
//! browser session's or the extension's own decisions wait for a
//! confirmation too, since an agent holding the token can open a browser
//! session of its own. The in-process frame stays exempt: no agent reaches
//! it. Registering a passkey is itself confirmed from any browser while an
//! agent is live ([`Decision::RegisterPasskey`]). Passkeys work only where
//! the daemon's browser address is a secure context and a valid RP ID
//! (`localhost`, [`passkey_rp`]); elsewhere none can be registered, and
//! confirming stays as by default.

use crate::auth::Caller;
use crate::error::ApiError;
use crate::identity::{Browser, Identity};
use crate::state::AppState;
use axum::extract::FromRequestParts;
use axum::http::StatusCode;
use axum::http::request::Parts;
use clax_store::Store;
use clax_store::confirmations::{Confirmation, Use};
use serde::Serialize;
use serde_json::{Value, json};

pub use clax_store::confirmations::CONFIRMATION_TTL_SECS;

pub use clax_core::confirm::{CONFIRMATION_HEADER, MAX_WAIT_SECS, PENDING};

/// A decision that waits on the owner's browser while an agent is live,
/// with what binds a confirmation to it: approving one of these approves
/// no other.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    /// Pushing `artifact_id` to remote `remote_id` (its ID) in `mode`,
    /// with the push's `auto` (letting agents push new versions without
    /// asking), `forked_from` and `title` as sent.
    Push {
        artifact_id: String,
        remote_id: String,
        mode: String,
        auto: Option<bool>,
        forked_from: Option<String>,
        title: Option<String>,
    },
    /// Answering connection request `request_id` with `answer`
    /// (`connect`, `not_now` or `never`): a Connect connects this Clax.
    AnswerConnection { request_id: String, answer: String },
    /// Connecting this Clax to the Clax at `origin`, named `name`, as
    /// machine `machine` (each as sent).
    Connect {
        origin: String,
        name: Option<String>,
        machine: Option<String>,
    },
    /// Minting a credential for the Clax extension `extension_id`: the
    /// extension then acts as the owner's browser, so pairing it while an
    /// agent is live is itself confirmed.
    ExtensionMint { extension_id: String },
    /// Widening who may open `artifact_id`, or what its site may do: `to`
    /// is `world` (its site), `unrestricted` (its site served without
    /// Clax's Content Security Policy), or,
    /// on remote `remote_id` with the change `body` as sent, the public
    /// copy's link access (`link`, `public`), a share with a person
    /// (`person`), or its comments turned on (`comments`).
    Widen {
        artifact_id: String,
        to: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        remote_id: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        body: Option<Value>,
    },
    /// Approving queue request `request_id`: a queue is made, and the
    /// agent that asked receives its service grant.
    ApproveQueueRequest { request_id: String },
    /// Approving machine request `grant_id` as a new person named `name`
    /// with `rights`.
    ApproveGrant {
        grant_id: String,
        name: String,
        rights: Value,
    },
    /// Setting person `person`'s rights to `rights`.
    SetRights { person: String, rights: Value },
    /// Revoking person `person`.
    RevokePerson { person: String },
    /// Registering passkey `credential_id` for confirmations: asked from
    /// any browser but the in-process frame while an agent is live, since
    /// a passkey becomes the authority on every confirmation. It holds the
    /// registration as checked (`public_key` as sent, base64url SPKI), so
    /// approving it adds that key and no other ([`held_registration`]).
    RegisterPasskey {
        credential_id: String,
        public_key: String,
        alg: i64,
        sign_count: u32,
    },
    /// Deleting `artifact_id` with all its versions.
    DeleteArtifact { artifact_id: String },
    /// Deleting comment thread `thread_id` of `artifact_id`.
    DeleteThread {
        artifact_id: String,
        thread_id: String,
    },
    /// Deleting tag `tag_id`, from every artifact that carries it.
    DeleteTag { tag_id: String },
    /// Letting `artifact_id` fetch from `hosts`: those of the hosts asked
    /// for that it declares, sorted, each once.
    GrantNet {
        artifact_id: String,
        hosts: Vec<String>,
    },
    /// Letting `artifact_id` call `sample()`.
    GrantSample { artifact_id: String },
    /// Letting `artifact_id` read the documents of `source_id`.
    GrantRead {
        artifact_id: String,
        source_id: String,
    },
}

impl Decision {
    /// Whether it waits for a confirmation whatever browser makes it.
    fn asks_any_browser(&self) -> bool {
        matches!(self, Decision::RegisterPasskey { .. })
    }

    /// Whether an agent's own call of it waits for a confirmation, always,
    /// and any browser of the owner's makes it at once (kind 7 of the
    /// module docs).
    pub fn holds_agents(&self) -> bool {
        matches!(
            self,
            Decision::DeleteArtifact { .. }
                | Decision::DeleteThread { .. }
                | Decision::DeleteTag { .. }
                | Decision::GrantNet { .. }
                | Decision::GrantSample { .. }
                | Decision::GrantRead { .. }
        )
    }
}

/// The agent `who` is, as a held decision records it (`asked_by`): its
/// session, and a person's agent's grant and person. `None` for a caller
/// that is not an agent.
fn asker(who: &Caller) -> Option<Value> {
    match who {
        Caller::OwnerAgent { session } => Some(json!({"session": session})),
        Caller::PersonAgent {
            person,
            grant,
            session,
            ..
        } => Some(json!({"session": session, "grant": grant, "person": person})),
        _ => None,
    }
}

/// Proof that a route's decision may go ahead ([`require_confirmation`]).
#[derive(Debug)]
pub struct Confirmed(());

/// What a request brings to [`require_confirmation`]: its browser
/// credential, as [`crate::identity::Identity`] decides it, and the
/// confirmation it presents ([`CONFIRMATION_HEADER`]).
#[derive(Clone, Debug)]
pub struct Confirming {
    browser: Browser,
    presented: Option<String>,
}

impl Confirming {
    /// Whether `caller`, making this request, may answer a confirmation:
    /// the owner ([`Caller::owner_browser`]) at an owner browser session or
    /// the in-process app's frame ([`Browser::may_answer`]).
    pub fn may_answer(&self, caller: &Caller) -> bool {
        caller.owner_browser() && self.browser.may_answer()
    }

    /// Whether answering takes a passkey's assertion when passkeys are
    /// required: a browser session's does; the in-process frame's does not.
    pub fn answers_with_passkey(&self) -> bool {
        self.browser == Browser::Session
    }
}

impl FromRequestParts<AppState> for Confirming {
    type Rejection = std::convert::Infallible;
    async fn from_request_parts(
        parts: &mut Parts,
        s: &AppState,
    ) -> Result<Self, std::convert::Infallible> {
        Ok(Confirming {
            browser: Identity::from_parts(&parts.headers, &parts.extensions, &s.token).browser,
            presented: parts
                .headers
                .get(CONFIRMATION_HEADER)
                .and_then(|v| v.to_str().ok())
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty()),
        })
    }
}

/// Lets `what` go ahead for `who`, or answers why not yet (see the module
/// docs). A route calls it first, before it changes anything.
///
/// # Errors
/// 202 [`PENDING`] while the owner has not confirmed (a new confirmation,
/// or the one presented); 403 `declined` for one the owner declined; 410
/// `confirmation_expired` for one past its time; 409 `confirmation_used`
/// for one spent already; 403 `confirmation_mismatch` for one bound to
/// another decision; 404 `unknown_confirmation` for an ID none has; the
/// store's.
pub async fn require_confirmation(
    s: &AppState,
    who: &Caller,
    by: &Confirming,
    what: Decision,
) -> Result<Confirmed, ApiError> {
    // Who may ask at all, before any store read: the owner, outside the
    // in-process frame, on a local daemon that external drivers reach (not
    // a hosted one, nor the Clax app's in-process core); and an agent
    // whose own call of `what` waits, wherever confirmations are answered.
    let holds_agents = what.holds_agents();
    let asked_by = if holds_agents { asker(who) } else { None };
    if s.hosted.is_some()
        || (asked_by.is_none()
            && (s.embed.is_some()
                || !matches!(who, Caller::Owner { .. })
                || by.browser == Browser::InProcess))
    {
        return Ok(Confirmed(()));
    }
    let browser = by.browser;
    let always = what.asks_any_browser();
    let mut decision = json!(what);
    let by_agent = asked_by.is_some();
    if let Some(a) = asked_by {
        decision["asked_by"] = a;
    }
    let presented = by.presented.clone();
    let (st, base) = (s.clone(), s.browser_base.clone());
    let (outcome, announce) = s
        .store_call(move |db| {
            let needs = by_agent
                || match browser {
                    Browser::None => true,
                    Browser::Session
                    | Browser::Extension
                    | Browser::HostedOwner
                    | Browser::TailnetOwner => {
                        always || (!holds_agents && db.passkeys_required()?)
                    }
                    Browser::InProcess => false,
                };
            if !needs || (!by_agent && !db.agent_session_live()?) {
                return Ok((Ok(()), None));
            }
            let c = match presented {
                Some(id) => match db.use_confirmation(&id, &decision)? {
                    Use::Approved => return Ok((Ok(()), None)),
                    Use::Pending(c) => c,
                    Use::Declined => return Ok((Err(declined()), None)),
                    Use::Expired => return Ok((Err(expired()), None)),
                    Use::Used => return Ok((Err(used()), None)),
                    Use::Mismatch => return Ok((Err(mismatch()), None)),
                    Use::Unknown => return Ok((Err(unknown()), None)),
                },
                None => db.open_confirmation(&decision)?,
            };
            let v = view(&st, db, &c)?;
            let said = if by_agent {
                words_for_agent(db, &c.decision)?
            } else {
                words(db, &c.decision)?
            };
            Ok((Err(pending(&base, &c, &said)), Some(v)))
        })
        .await?;
    if let Some(v) = announce {
        s.events
            .publish(clax_core::Event::Confirmation { confirmation: v });
    }
    outcome.map(|()| Confirmed(()))
}

/// The 202 for confirmation `c`, whose decision `said` words for the caller.
fn pending(base: &str, c: &Confirmation, said: &str) -> ApiError {
    let mut f = serde_json::Map::new();
    f.insert("confirmation_id".into(), json!(c.id));
    f.insert("confirm_url".into(), json!(confirm_url(base, &c.id)));
    f.insert("decision".into(), json!(said));
    f.insert("expires_at".into(), json!(c.expires_at));
    ApiError::accepted(PENDING, f)
}

/// Where the owner confirms `id`: the inbox, on the daemon's browser
/// address `base`, focused on its card.
pub fn confirm_url(base: &str, id: &str) -> String {
    format!("{base}/inbox?confirm={id}")
}

fn declined() -> ApiError {
    ApiError::forbidden("declined", "the owner declined this in their browser")
}

fn expired() -> ApiError {
    ApiError::new(
        StatusCode::GONE,
        "confirmation_expired",
        "this confirmation has expired: make the call again, without it, for a new one",
    )
}

fn used() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "confirmation_used",
        "this confirmation was used already: make the call again, without it, for a new one",
    )
}

fn mismatch() -> ApiError {
    ApiError::forbidden(
        "confirmation_mismatch",
        "this confirmation is for another decision",
    )
}

fn unknown() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "unknown_confirmation",
        "no confirmation has this ID",
    )
}

/// Confirmation `c` as the owner's browser and the token see it: its ID,
/// status and times, the decision as recorded and in words, the agent that
/// asked (`asked_by`: `{name, harness, handle, cwd}`, null when none did),
/// its
/// `confirm_url`, and the agent sessions that make it wait (`agents`: the
/// owner's agents on this machine live now or ended within
/// [`CONFIRMATION_TTL_SECS`], each one's name, harness, handle, start and
/// end), which the owner checks before confirming.
///
/// # Errors
/// The store's.
pub fn view(s: &AppState, st: &Store, c: &Confirmation) -> clax_core::Result<Value> {
    let agents: Vec<Value> = st
        .live_agent_sessions()?
        .iter()
        .map(|a| {
            json!({
                "name": a.name,
                "harness": a.harness,
                "handle": a.agent_handle,
                "cwd": a.cwd,
                "started_at": a.started_at,
                "ended_at": a.ended_at,
            })
        })
        .collect();
    let by = asked_by(st, &c.decision)?;
    Ok(json!({
        "id": c.id,
        "status": c.status,
        "created_at": c.created_at,
        "expires_at": c.expires_at,
        "answered_at": c.answered_at,
        "used_at": c.used_at,
        "decision": c.decision,
        "asked_by": by,
        "words": words(st, &c.decision)?,
        "confirm_url": confirm_url(&s.browser_base, &c.id),
        "agents": agents,
    }))
}

/// Answers open confirmation `id` (approve or decline) under `ctx`, the
/// audit record also carrying `how`: the confirmation's [`view`] after. The
/// one way every path answers one (the owner's browser,
/// `POST /api/confirmations/<id>`, and a chitin item approved or declined
/// with the owner's passkey), so a confirmation is answered once whichever
/// comes first ([`Store::answer_confirmation_with`]). The caller publishes
/// [`clax_core::Event::Confirmation`] with the view.
///
/// # Errors
/// The store's: `NotFound`, `confirmation_expired`,
/// `confirmation_answered`.
pub fn answer(
    s: &AppState,
    st: &Store,
    ctx: &clax_core::audit::AuditCtx,
    id: &str,
    approve: bool,
    how: &[(&str, Value)],
) -> clax_core::Result<Value> {
    let c = st.answer_confirmation_with(ctx, id, approve, how)?;
    view(s, st, &c)
}

/// What binds a confirmation outside Clax (a chitin item for the owner's
/// passkey): the first 16 hex of the SHA-256 of
/// `clax-confirm.v1\n<id>\n<decision as recorded>`. An answer naming this
/// binding answers confirmation `id` for that decision and no other.
pub fn binding(id: &str, decision: &Value) -> String {
    let mut h = clax_core::secret::sha256_hex(&format!("clax-confirm.v1\n{id}\n{decision}"));
    h.truncate(16);
    h
}

/// The decision recorded as `d`, in words: what the card asks to confirm
/// ("Confirm: <words>").
///
/// # Errors
/// The store's.
pub fn words(st: &Store, d: &Value) -> clax_core::Result<String> {
    say(st, d, true)
}

/// [`words`] for the agent that asked: pages and threads by their IDs
/// alone. It may ask about a page or a thread whose title or text its person
/// has not approved it to read, so its answer quotes neither. A tag's name is
/// the owner's, which every agent may read.
///
/// # Errors
/// The store's.
fn words_for_agent(st: &Store, d: &Value) -> clax_core::Result<String> {
    say(st, d, false)
}

/// Decision `d` in words, quoting titles and comments when `quote`, and
/// naming pages and threads by ID otherwise.
fn say(st: &Store, d: &Value, quote: bool) -> clax_core::Result<String> {
    let s = |k: &str| d[k].as_str().unwrap_or_default().to_string();
    let title = |aid: &str| -> clax_core::Result<String> {
        if !quote {
            return Ok(aid.to_string());
        }
        Ok(match clax_core::ArtifactId::parse(aid) {
            Ok(id) => st
                .get_artifact(&id)?
                .map(|a| format!("“{}”", a.title))
                .unwrap_or_else(|| aid.to_string()),
            Err(_) => aid.to_string(),
        })
    };
    let remote = |rid: &str| -> clax_core::Result<String> {
        Ok(st
            .find_remote(rid)?
            .map(|r| r.origin)
            .unwrap_or_else(|| rid.to_string()))
    };
    Ok(match d["kind"].as_str().unwrap_or_default() {
        "push" => format!(
            "push {} to {}",
            title(&s("artifact_id"))?,
            remote(&s("remote_id"))?
        ),
        "connect" => format!("connect this Clax to {}", s("origin")),
        "answer_connection" => {
            let origin = st
                .remote_request(&s("request_id"))
                .map(|r| r.origin)
                .unwrap_or_else(|_| "a Clax instance".into());
            match s("answer").as_str() {
                "connect" => format!("connect this Clax to {origin}, as an agent asked"),
                "never" => format!("never connect this Clax to {origin}"),
                _ => format!("put off connecting this Clax to {origin}"),
            }
        }
        "widen" => match d["remote_id"].as_str() {
            Some(rid) if d["to"] == "comments" => format!(
                "let readers comment on the public copy {} on {}",
                s("artifact_id"),
                remote(rid)?
            ),
            Some(rid) if d["to"] == "person" => format!(
                "share the public copy {} on {} with someone",
                s("artifact_id"),
                remote(rid)?
            ),
            Some(rid) => format!(
                "change who may open the public copy {} on {}",
                s("artifact_id"),
                remote(rid)?
            ),
            None if d["to"] == "unrestricted" => format!(
                "serve {} without Clax's Content Security Policy, loading code from and sending what it reads to any site",
                title(&s("artifact_id"))?
            ),
            None => format!("open {}'s site to the world", title(&s("artifact_id"))?),
        },
        "approve_grant" => format!("connect a new machine as {}", s("name")),
        "approve_queue_request" => {
            let name = st
                .queue_request(&s("request_id"))
                .ok()
                .flatten()
                .map(|r| format!("“{}”", r.name))
                .unwrap_or_else(|| "a report queue".into());
            format!(
                "make the report queue {name} an agent asked for, and give it the queue's service grant"
            )
        }
        "extension_mint" => "pair the Clax extension, which then acts as your browser".to_string(),
        "register_passkey" => "add a passkey that confirms these decisions from now on".to_string(),
        "set_rights" => "change a person's rights".to_string(),
        "revoke_person" => "revoke a person".to_string(),
        "delete_artifact" => format!(
            "delete {} and all its versions{}",
            title(&s("artifact_id"))?,
            as_asked(st, d)?
        ),
        "delete_thread" if !quote => format!(
            "delete the comment thread {} on {}{}",
            s("thread_id"),
            s("artifact_id"),
            as_asked(st, d)?
        ),
        "delete_thread" => {
            let said = st
                .get_thread(&s("thread_id"))?
                .and_then(|t| t.comments.first().map(|c| snippet(&c.body)))
                .filter(|b| !b.is_empty())
                .map(|b| format!(" “{b}”"))
                .unwrap_or_default();
            format!(
                "delete the comment thread{said} on {}{}",
                title(&s("artifact_id"))?,
                as_asked(st, d)?
            )
        }
        "delete_tag" => {
            let id = s("tag_id");
            let name = st.get_tag(&id)?.map(|t| t.name).unwrap_or(id);
            format!(
                "delete the tag “{name}” from every page{}",
                as_asked(st, d)?
            )
        }
        "grant_net" => {
            let hosts: Vec<&str> = d["hosts"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            format!(
                "let {} exchange data with {}{}",
                title(&s("artifact_id"))?,
                hosts.join(", "),
                as_asked(st, d)?
            )
        }
        "grant_sample" => format!(
            "let {} ask a model, at your cost{}",
            title(&s("artifact_id"))?,
            as_asked(st, d)?
        ),
        "grant_read" => format!(
            "let {} read the documents of {}{}",
            title(&s("artifact_id"))?,
            title(&s("source_id"))?,
            as_asked(st, d)?
        ),
        _ => "make a decision".to_string(),
    })
}

/// How much of a comment a decision's words quote, in characters.
const SNIPPET_CHARS: usize = 60;

/// The start of comment `body` on one line, without control or format
/// characters, `…` where it is cut.
fn snippet(body: &str) -> String {
    let line = body
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .replace(
            |c: char| c.is_control() || clax_core::text::is_format_char(c),
            "",
        );
    if line.chars().count() <= SNIPPET_CHARS {
        return line;
    }
    let mut cut: String = line.chars().take(SNIPPET_CHARS).collect();
    cut.push('…');
    cut
}

/// The agent that asked for decision `d`: its session's `{name, harness,
/// handle, cwd}`, each null where no session names it; `None` for a decision
/// no agent asked for.
fn asked_by(st: &Store, d: &Value) -> clax_core::Result<Option<Value>> {
    let Some(by) = d.get("asked_by") else {
        return Ok(None);
    };
    let sess = match by["session"].as_str() {
        Some(id) => st.get_session(id)?,
        None => None,
    };
    let a = sess.as_ref();
    Ok(Some(json!({
        "name": a.and_then(|a| a.name.as_deref()),
        "harness": a.map(|a| a.harness.as_str()),
        "handle": a.map(|a| a.agent_handle.as_str()),
        "cwd": a.map(|a| a.cwd.as_str()),
    })))
}

/// `, as <agent> asked` for a decision an agent asked for; empty otherwise.
fn as_asked(st: &Store, d: &Value) -> clax_core::Result<String> {
    Ok(match asked_by(st, d)? {
        Some(a) => {
            let who = a["name"].as_str().or(a["harness"].as_str());
            format!(", as {} asked", who.unwrap_or("an agent"))
        }
        None => String::new(),
    })
}

/// The RP ID and origin passkeys are registered and asserted for: the
/// daemon's browser address (`http://localhost:<port>`), when it is a
/// secure context with a valid RP ID (a `localhost` host). `None`
/// elsewhere (a LAN address, an IP literal): no passkey can be used there.
pub fn passkey_rp(s: &AppState) -> Option<(String, String)> {
    let origin = s.browser_base.trim_end_matches('/').to_string();
    let host = origin
        .strip_prefix("http://")
        .or_else(|| origin.strip_prefix("https://"))?;
    let rp = host.rsplit_once(':').map_or(host, |(h, _)| h).to_string();
    (rp == "localhost" || rp.ends_with(".localhost")).then_some((rp, origin))
}

/// The checked registration a recorded [`Decision::RegisterPasskey`]
/// holds: what approving it adds. `None` for any other decision.
pub fn held_registration(d: &Value) -> Option<clax_core::webauthn::Registered> {
    if d["kind"] != "register_passkey" {
        return None;
    }
    Some(clax_core::webauthn::Registered {
        credential_id: d["credential_id"].as_str()?.to_string(),
        public_key: clax_core::webauthn::from_b64url(d["public_key"].as_str()?).ok()?,
        alg: d["alg"].as_i64()?,
        sign_count: u32::try_from(d["sign_count"].as_u64()?).ok()?,
    })
}

/// A passkey's assertion, as the browser hands it over (each field
/// base64url).
#[derive(Clone, Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Assertion {
    pub credential_id: String,
    pub authenticator_data: String,
    pub client_data_json: String,
    pub signature: String,
}

/// 403 `passkey_required`: confirming takes a passkey's assertion now.
pub fn passkey_required() -> ApiError {
    ApiError::forbidden(
        "passkey_required",
        "confirming needs your passkey: confirm in Clax's inbox",
    )
}

/// Checks assertion `a` for `purpose` (`confirm:<id>`, `disable`,
/// `remove:<credential ID>`): its challenge was issued for that purpose and
/// is spent now, and the passkey's signature, user verification and
/// counter check ([`clax_core::webauthn::verify_assertion`]). Runs on a
/// store thread.
///
/// # Errors
/// 403 `passkey_refused` with the reason, `passkey_required` where
/// passkeys cannot be used; the store's.
pub fn check_assertion(
    s: &AppState,
    st: &Store,
    purpose: &str,
    a: &Assertion,
) -> clax_core::Result<()> {
    use clax_core::webauthn::{Expect, challenge_of, from_b64url, verify_assertion};
    let refused = |why: &str| clax_core::CoreError::invalid("passkey_refused", why.to_string());
    let Some((rp_id, origin)) = passkey_rp(s) else {
        return Err(refused("passkeys work only at http://localhost"));
    };
    let decode = |v: &str| from_b64url(v).map_err(refused);
    let (ad, cdj, sig) = (
        decode(&a.authenticator_data)?,
        decode(&a.client_data_json)?,
        decode(&a.signature)?,
    );
    let challenge = challenge_of(&cdj).map_err(refused)?;
    if !st.take_passkey_challenge(&challenge, purpose)? {
        return Err(refused(
            "the challenge is not this one's, or was used or expired",
        ));
    }
    let e = Expect {
        origin: &origin,
        rp_id: &rp_id,
        challenge: &challenge,
    };
    st.use_passkey(&a.credential_id, |key, alg, n| {
        verify_assertion(&e, key, alg, n, &ad, &cdj, &sig)
    })
    .map_err(|err| match err {
        clax_core::CoreError::NotFound => refused("no passkey of this Clax has that ID"),
        other => other,
    })
}

/// The status a passkey refusal answers: 403.
pub fn passkey_error(e: ApiError) -> ApiError {
    match e.code {
        "passkey_refused" | "passkey_required" => ApiError::forbidden(e.code, e.message),
        "passkey_exists" => ApiError::new(StatusCode::CONFLICT, e.code, e.message),
        _ => e,
    }
}
