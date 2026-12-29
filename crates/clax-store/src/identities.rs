//! Accounts and the identities that sign them in (spec
//! 2026-12-10-identity-connections-design).
//!
//! An **account** is a viewer row: Clax's own. Rights, roles, shares,
//! sessions and audit name it. An **identity** is a row of `identities`
//! (migration 83), keyed by `(connection, subject)`: the connection is a
//! configured way to sign in (`github`, `bluesky`), the subject the opaque,
//! stable key its protocol gives (GitHub's numeric user ID, AT Protocol's
//! DID). Handles, names and avatars are display text, refreshed at each
//! sign-in. Each identity points at one account, and moves only to the
//! owner's (below).
//!
//! - **Only verified identities reach the store**: a connection turns a
//!   provider's callback into a [`VerifiedIdentity`], and
//!   [`Store::sign_in_identity`] accepts nothing else.
//! - **The decision is one pure function**, [`decide`], over what is known
//!   of the identity and the [`OwnerDesignation`];
//!   [`Store::sign_in_identity`] looks up, decides and applies the
//!   decision in one transaction.
//! - **The owner**: the identity the daemon designates as the owner's (a
//!   GitHub login, `owner_github`) attaches to the owner's row at its first
//!   sign-in (made with setup when there is none yet), moving it from any
//!   account that held it (a member's whose login the designation later
//!   names, blocked or not), and the owner is named after it at each
//!   sign-in. The account it moves from is folded into the owner's
//!   ([`Folded`]): the same person is both. An identity on the owner's row signs in as the owner whatever
//!   its handle. Once the owner has an identity on that connection, no
//!   other identity of it signs in as the owner, whatever its handle, so a
//!   login given up and taken by someone else does not inherit the
//!   instance.
//! - **A member**: any other identity's first sign-in, through any
//!   connection, makes an account named after it (made unique by the
//!   people's naming rules), whose rights are [`member_rights`].
//! - **Blocked**: revoking a person ([`Store::revoke_person`]) blocks their
//!   identities: none may sign in, nor sign up again, until the person is
//!   reinstated ([`Store::reinstate_person`]).
//!
//! A member's account is capped ([`MemberCaps`], set on the store with
//! [`Store::set_member_caps`]): the live artifacts they created. The owner
//! is never capped.
//!
//! GitHub's own rules belong to the one connection named [`GITHUB`], not
//! to every connection speaking [`Protocol::GitHub`]: the owner
//! designation by login, shares and queue invites bound by login, the
//! `github_*` refusal codes, `session.start`'s `github_login`, People's
//! GitHub link and the app bundles' login. Rust names it [`GITHUB`]; SQL
//! names it as the literal `connection = 'github'`. A second connection
//! speaking GitHub's protocol (GitHub Enterprise, say) would need those
//! rules keyed on the protocol first.

use super::Store;
use super::hosted::{SignInVia, SignedIn};
use clax_core::audit::{Actor, AuditCtx};
use clax_core::rights::Rights;
use clax_core::{CoreError, Result, new_public_id, new_ulid};
use rusqlite::{OptionalExtension, Transaction, params};
use serde::Serialize;
use serde_json::json;

pub use clax_core::config::DEFAULT_MAX_ARTIFACTS;

/// GitHub's connection ID, the one connection GitHub's own rules apply to
/// (see the module docs).
pub const GITHUB: &str = "github";

/// What one member may keep: at most `max_artifacts` live artifacts they
/// created.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MemberCaps {
    pub max_artifacts: u64,
}

impl Default for MemberCaps {
    fn default() -> Self {
        MemberCaps {
            max_artifacts: DEFAULT_MAX_ARTIFACTS,
        }
    }
}

/// The rights a member who signed up through any connection gets: create
/// artifacts, and every action on the artifacts they created (their
/// comments and their db included), and `clax-ask`, so their agents may
/// ask them: a question reaches only its asking agent's own person, as
/// every agent's does. Nothing at anyone else's artifact: what they see
/// beyond their own is what a page's link, or the owner, gives them.
pub fn member_rights() -> Rights {
    Rights::parse(&json!([
        {"type": "clax-artifacts", "actions": ["create"], "locations": ["*"]},
        {"type": "clax-artifacts", "actions": ["read", "update", "delete"], "locations": ["own"]},
        {"type": "clax-comments", "actions": clax_core::rights::COMMENT_ACTIONS, "locations": ["own"]},
        {"type": "clax-db", "actions": ["read", "write"], "level": "admin", "locations": ["own"]},
        {"type": "clax-ask", "actions": clax_core::rights::ASK_ACTIONS},
    ]))
    .expect("the member rights are well formed")
}

/// The protocol a connection speaks, which chooses its identities'
/// subjects.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Protocol {
    /// GitHub OAuth: the subject is the numeric user ID.
    GitHub,
    /// AT Protocol OAuth: the subject is the DID.
    Atproto,
}

impl Protocol {
    pub fn as_str(self) -> &'static str {
        match self {
            Protocol::GitHub => "github",
            Protocol::Atproto => "atproto",
        }
    }
}

/// An identity a connection has verified: the only thing
/// [`Store::sign_in_identity`] accepts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VerifiedIdentity {
    connection: String,
    protocol: Protocol,
    subject: String,
    handle: Option<String>,
    display_name: Option<String>,
    avatar_url: Option<String>,
    handle_unchecked: bool,
    profile_unchecked: bool,
}

/// `s` trimmed, `None` when empty.
fn non_empty(s: &str) -> Option<String> {
    let t = s.trim();
    (!t.is_empty()).then(|| t.to_string())
}

impl VerifiedIdentity {
    /// The identity `subject` of connection `connection`, speaking
    /// `protocol`, as its provider has just verified it. Called only by a
    /// connection's `finish()`, once its protocol has verified that the
    /// subject is the person signing in (and by tests); never from what
    /// the store or a request holds.
    pub fn from_provider_verification(
        connection: &str,
        protocol: Protocol,
        subject: &str,
    ) -> VerifiedIdentity {
        VerifiedIdentity {
            connection: connection.to_string(),
            protocol,
            subject: subject.to_string(),
            handle: None,
            display_name: None,
            avatar_url: None,
            handle_unchecked: false,
            profile_unchecked: false,
        }
    }

    /// Its handle could not be checked at this sign-in (the provider did
    /// not answer): it carries none, and the handle its last sign-in left
    /// is kept. Without this, an identity with no handle has none, and a
    /// stored one is cleared.
    pub fn with_handle_unchecked(mut self) -> Self {
        self.handle = None;
        self.handle_unchecked = true;
        self
    }

    /// Its profile could not be read at this sign-in: it carries no name
    /// and no avatar, and those its last sign-in left are kept.
    pub fn with_profile_unchecked(mut self) -> Self {
        self.display_name = None;
        self.avatar_url = None;
        self.profile_unchecked = true;
        self
    }

    /// Its handle, as the provider cases it (trimmed, a leading `@`
    /// dropped); stored as it is, compared without case.
    pub fn with_handle(mut self, handle: &str) -> Self {
        let h = handle.trim();
        self.handle = non_empty(h.strip_prefix('@').unwrap_or(h));
        self
    }

    /// Its profile's name, when set.
    pub fn with_display_name(mut self, name: &str) -> Self {
        self.display_name = non_empty(name);
        self
    }

    /// Its avatar's URL.
    pub fn with_avatar_url(mut self, url: &str) -> Self {
        self.avatar_url = non_empty(url);
        self
    }

    pub fn connection(&self) -> &str {
        &self.connection
    }

    pub fn protocol(&self) -> Protocol {
        self.protocol
    }

    pub fn subject(&self) -> &str {
        &self.subject
    }

    /// Its handle as the provider cases it.
    pub fn handle(&self) -> Option<&str> {
        self.handle.as_deref()
    }

    pub fn display_name(&self) -> Option<&str> {
        self.display_name.as_deref()
    }

    pub fn avatar_url(&self) -> Option<&str> {
        self.avatar_url.as_deref()
    }
}

/// The identity the daemon designates as the owner's: connection
/// `connection`'s with handle `handle` (a GitHub login, `owner_github`),
/// compared without case.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OwnerDesignation {
    pub connection: String,
    pub handle: String,
}

impl OwnerDesignation {
    /// The GitHub account with login `login` (a leading `@` dropped).
    pub fn github(login: &str) -> OwnerDesignation {
        let l = login.trim();
        OwnerDesignation {
            connection: GITHUB.to_string(),
            handle: l.strip_prefix('@').unwrap_or(l).trim().to_string(),
        }
    }

    /// Whether `id` is the designated identity: of the same connection,
    /// with that handle.
    pub fn matches(&self, id: &VerifiedIdentity) -> bool {
        self.connection == id.connection
            && id
                .handle()
                .is_some_and(|h| h.eq_ignore_ascii_case(&self.handle))
    }
}

/// What the store knows of an identity being signed in with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IdentityRow {
    /// Its ID.
    pub id: String,
    /// Its account (a viewer row ID).
    pub account: String,
    /// Blocked, or its account's person revoked; never for an identity
    /// on the owner's row.
    pub blocked: bool,
}

/// The owner's account, and the subject of its identity on the designated
/// connection, if it has one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OwnerState {
    pub account: String,
    pub subject: Option<String>,
}

/// Why a sign-in is refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    /// The identity is blocked, or its account's person revoked.
    Blocked,
    /// The designated owner's handle, but the owner has another identity
    /// on this connection.
    NotOwner,
}

impl Reason {
    /// Its error code, for an identity of connection `connection`:
    /// GitHub's are `github_blocked` and `github_not_owner`; any other's
    /// `identity_blocked` and `identity_not_owner` (which no connection
    /// reaches while only a GitHub login designates the owner).
    pub fn code(self, connection: &str) -> &'static str {
        match (self, connection == GITHUB) {
            (Reason::Blocked, true) => "github_blocked",
            (Reason::Blocked, false) => "identity_blocked",
            (Reason::NotOwner, true) => "github_not_owner",
            (Reason::NotOwner, false) => "identity_not_owner",
        }
    }

    fn message(self) -> &'static str {
        match self {
            Reason::Blocked => "this account may not sign in here",
            Reason::NotOwner => "another account is this Clax's owner's",
        }
    }

    /// The error a refused sign-in with an identity of `connection`
    /// answers.
    pub fn error(self, connection: &str) -> CoreError {
        CoreError::invalid(self.code(connection), self.message())
    }
}

/// What a sign-in does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decision {
    /// Signs in as the account (a viewer row ID) the identity belongs to.
    SignIn(String),
    /// Attaches the identity to the account (the owner's) and signs in as
    /// it. An account that held it until now is folded into the owner's
    /// ([`Folded`]).
    Attach(String),
    /// Makes a member's account for the new identity, with
    /// [`member_rights`], and signs in as it.
    Create,
    /// Refuses, changing nothing.
    Refuse(Reason),
}

/// A former account folded into the owner's, when a sign-in moved its
/// identity there. What the person made and held is the owner's from then
/// on (the artifacts, shares, comments, queues and memberships the fold in
/// `crate::viewers` moves), and the account is gone. Its credentials do not
/// become the owner's: its browser sessions and sign-in links are
/// forgotten, its agents' grants and unused invites revoked, and its live
/// ClaxBot runs asked to stop.
#[derive(Debug)]
pub struct Folded {
    /// The account's public ID, which names no one from now on.
    pub public_id: String,
    /// The live artifacts it had made, now the owner's.
    pub artifacts: Vec<String>,
    /// Its grants and invites that ended.
    pub ended: super::people::RevokedPerson,
    /// Its live ClaxBot runs, asked to stop.
    pub runs: Vec<String>,
    /// The connections whose identity of the account is linked to no
    /// account now, as the owner has another one there.
    pub unlinked: Vec<String>,
}

/// The sign-in decision for identity `id`, given what the store has of it
/// (`found`) and the owner's designation with the owner's state (passed
/// when it matches `id`; ignored when it does not). Pure: the table in the
/// spec's "`decide` rows".
///
/// - An identity designated the owner's, known or new: refused not-owner
///   when the owner has another identity on this connection; else it
///   signs in as the owner, attached (moved from any other account, even
///   a blocked one) when the owner has none there yet.
/// - Any other known identity: blocked (or its account revoked), refused;
///   else it signs in as its account.
/// - Any other new identity: a member's account is made for it.
pub fn decide(
    id: &VerifiedIdentity,
    found: Option<&IdentityRow>,
    owner: Option<(&OwnerDesignation, &OwnerState)>,
) -> Decision {
    // The owner's designated identity is the owner's.
    if let Some((designation, state)) = owner
        && designation.matches(id)
    {
        return match &state.subject {
            None => Decision::Attach(state.account.clone()),
            Some(s) if *s == id.subject => Decision::SignIn(state.account.clone()),
            Some(_) => Decision::Refuse(Reason::NotOwner),
        };
    }
    if let Some(row) = found {
        if row.blocked {
            return Decision::Refuse(Reason::Blocked);
        }
        return Decision::SignIn(row.account.clone());
    }
    Decision::Create
}

/// A GitHub account as its `/user` answers it: made only by the GitHub
/// connection from that answer (and by tests). What the store keeps of a
/// GitHub identity reads back as a [`GitHubProfile`], never as this.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitHubUser {
    /// The numeric user ID: the account's stable key.
    pub id: i64,
    pub login: String,
    /// The profile's name, when set.
    pub name: Option<String>,
    pub avatar_url: Option<String>,
}

impl GitHubUser {
    /// This account as a verified identity of connection `github`, its
    /// handle the login. For the GitHub connection's `finish()`, once
    /// GitHub has answered `/user` for the browser's own token.
    pub fn verified(&self) -> VerifiedIdentity {
        let mut id = VerifiedIdentity::from_provider_verification(
            GITHUB,
            Protocol::GitHub,
            &self.id.to_string(),
        )
        .with_handle(&self.login);
        if let Some(n) = &self.name {
            id = id.with_display_name(n);
        }
        if let Some(a) = &self.avatar_url {
            id = id.with_avatar_url(a);
        }
        id
    }
}

/// A person's GitHub login and profile name, as its last sign-in left
/// them ([`Store::github_profile_of`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitHubProfile {
    pub login: String,
    /// The profile's name, when set.
    pub name: Option<String>,
}

/// An identity a person signs in with, as People shows it: its
/// connection, and its handle as its last sign-in left it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct IdentityLink {
    pub connection: String,
    pub handle: Option<String>,
    /// When the identity was blocked, if it is.
    pub blocked_at: Option<String>,
}

/// The GitHub account linked to a viewer row, as People shows it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct GitHubLink {
    pub id: i64,
    pub login: String,
    pub avatar_url: Option<String>,
    /// When the account was blocked, if it is.
    pub blocked_at: Option<String>,
}

/// The identity `(connection, subject)`, if any: its ID, account and
/// whether it is blocked (or its account's person revoked). An identity
/// on the owner's row is never blocked, whatever its `blocked_at`: a row
/// moved there by a build that kept the mark is cleared at its next
/// sign-in.
fn lookup(tx: &Transaction<'_>, connection: &str, subject: &str) -> Result<Option<IdentityRow>> {
    Ok(tx
        .query_row(
            "SELECT i.id, i.account_id,
                    (i.blocked_at IS NOT NULL OR COALESCE(v.person_revoked_at IS NOT NULL, 0))
                    AND NOT COALESCE(v.owner, 0)
               FROM identities i LEFT JOIN viewers v ON v.id = i.account_id
              WHERE i.connection = ?1 AND i.subject = ?2",
            params![connection, subject],
            |r| {
                Ok(IdentityRow {
                    id: r.get(0)?,
                    account: r.get(1)?,
                    blocked: r.get(2)?,
                })
            },
        )
        .optional()?)
}

/// `base` followed by `suffix`, `base` cut so that both fit
/// [`MAX_NAME_CHARS`](super::viewers::MAX_NAME_CHARS).
fn fitted(base: &str, suffix: &str) -> String {
    let room = super::viewers::MAX_NAME_CHARS.saturating_sub(suffix.chars().count());
    let head: String = base.chars().take(room).collect();
    format!("{}{suffix}", head.trim_end())
}

/// The names a new account for `id`, whose public ID is `public_id`, may
/// take, in order: the profile's name, the handle, both, and the handle
/// numbered, then followed by the start of `public_id` (the handle as the
/// provider cases it; with none, the profile's name, and `Member` with
/// neither); last, `Member` followed by the start of `public_id`, for an
/// identity whose own names hold characters no display name may. The
/// public ID makes the last two names no other account has. A name too
/// long is cut to fit, but for the profile's name and handle together,
/// which is then no valid name.
fn name_candidates(id: &VerifiedIdentity, public_id: &str) -> Vec<String> {
    let handle = id.handle();
    let first = id.display_name().or(handle).unwrap_or("Member");
    let mut out = vec![fitted(first, "")];
    if let Some(h) = handle
        && first != h
    {
        out.push(fitted(h, ""));
        out.push(format!("{first} ({h})"));
    }
    let base = handle.unwrap_or(first);
    out.extend((2..=9).map(|n| fitted(base, &format!(" {n}"))));
    let unique: String = public_id.trim_start_matches("u_").chars().take(8).collect();
    out.push(fitted(base, &format!(" {unique}")));
    out.push(format!("Member {unique}"));
    out
}

/// The names the owner may take after `id`, in order: the profile's
/// name, else the handle; then the handle.
fn owner_names(id: &VerifiedIdentity) -> Vec<String> {
    let mut out: Vec<String> = id
        .display_name()
        .or(id.handle())
        .map(str::to_string)
        .into_iter()
        .collect();
    if let Some(h) = id.handle()
        && !out.iter().any(|n| n == h)
    {
        out.push(h.to_string());
    }
    out
}

/// Names the owner's row `owner_id` `name` in `tx`, when it is valid and
/// free; otherwise leaves the owner's name as it was.
///
/// # Errors
/// The database's (a name taken or invalid is no error).
fn rename_owner(tx: &Transaction<'_>, owner_id: &str, name: &str) -> Result<()> {
    let n = match super::viewers::checked_name(name) {
        Ok(Some(n)) => n,
        Ok(None)
        | Err(CoreError::Invalid {
            code: "invalid_name",
            ..
        }) => return Ok(()),
        Err(e) => return Err(e),
    };
    match super::viewers::name_owner_in(tx, owner_id, Some(n)) {
        Ok(_)
        | Err(CoreError::Invalid {
            code: "name_taken" | "invalid_name",
            ..
        }) => Ok(()),
        Err(e) => Err(e),
    }
}

/// Binds what waits for identity `id` to account `account` (a viewer row
/// ID) in `tx`, the account a queue member as `member`
/// ([`super::queues::member_key`]): for a GitHub identity, the shares
/// waiting for its login ([`super::shares::bind_github_shares`]) and the
/// queue invites waiting for it ([`Store::bind_queue_invites`]). The
/// caller binds only for an unblocked identity of an unrevoked account.
/// Returns how many shares were waiting.
fn bind_waiting(
    st: &Store,
    tx: &Transaction<'_>,
    ctx: &AuditCtx,
    id: &VerifiedIdentity,
    account: &str,
    member: &str,
) -> Result<usize> {
    let (GITHUB, Some(login)) = (id.connection(), id.handle()) else {
        return Ok(0);
    };
    let bound = super::shares::bind_github_shares(tx, login, account)?;
    st.bind_queue_invites(tx, ctx, login, member)?;
    Ok(bound)
}

impl Store {
    /// Caps every member's account at `caps`; `None` (a local daemon's,
    /// and the default) caps no one.
    pub fn set_member_caps(&self, caps: Option<MemberCaps>) {
        *self.member_caps.write().unwrap_or_else(|e| e.into_inner()) = caps;
    }

    fn member_caps(&self) -> Option<MemberCaps> {
        *self.member_caps.read().unwrap_or_else(|e| e.into_inner())
    }

    /// Whether identity `(connection, subject)` is linked to an account.
    pub fn identity_known(&self, connection: &str, subject: &str) -> Result<bool> {
        self.with_read(|c| {
            Ok(c.query_row(
                "SELECT EXISTS (SELECT 1 FROM identities WHERE connection = ?1 AND subject = ?2)",
                params![connection, subject],
                |r| r.get(0),
            )?)
        })
    }

    /// Signs a browser in with verified identity `id` (see the module
    /// docs), in one transaction: looks the identity up, [`decide`]s
    /// under the owner designation `owner`, and applies the decision.
    /// Every sign-in refreshes the identity's handle, name, avatar and
    /// `last_used_at`, and binds what waits for it ([`bind_waiting`]). A
    /// sign-in as the owner names the owner after the identity (doing
    /// setup when it is still open); a name that is taken or invalid
    /// leaves the owner's as it was. Records `session.start` with `how`
    /// the connection's ID and `connection`, and for GitHub `github_login`
    /// (any other connection: `handle`).
    ///
    /// An account whose identity moves to the owner's is folded into it in
    /// the same transaction ([`Folded`], given in [`SignedIn::folded`]),
    /// recorded as `viewer.claim`; its other identities move with it, but
    /// for one of a connection the owner has an identity on, which is
    /// unlinked. That `session.start` also carries `folded_account`, the
    /// account's public ID, and `unlinked_connections` when there are any.
    ///
    /// Returns the session and the decision applied (never
    /// [`Decision::Refuse`]).
    ///
    /// # Errors
    /// The refusal's code ([`Reason::code`]), changing nothing;
    /// `name_taken` when no name for a new account (or for the owner at
    /// setup) is free.
    pub fn sign_in_identity(
        &self,
        ctx: &AuditCtx,
        id: &VerifiedIdentity,
        owner: Option<&OwnerDesignation>,
    ) -> Result<(SignedIn, Decision)> {
        self.with_tx(|tx| {
            let (account, decision, folded) = self.admit(tx, ctx, id, owner)?;
            let named = if id.connection == GITHUB {
                "github_login"
            } else {
                "handle"
            };
            let mut extra = vec![
                ("connection", json!(id.connection)),
                (named, json!(id.handle())),
            ];
            if let Some(f) = &folded {
                extra.push(("folded_account", json!(f.public_id)));
                if !f.unlinked.is_empty() {
                    extra.push(("unlinked_connections", json!(f.unlinked)));
                }
            }
            let mut signed = self.signed_in(
                tx,
                ctx,
                &account,
                SignInVia::Connection(id.connection.clone()),
                &extra,
            )?;
            signed.folded = folded;
            Ok((signed, decision))
        })
    }

    /// Looks identity `id` up, [`decide`]s and applies the decision in
    /// `tx`, opening no session (see [`Store::sign_in_identity`]): the
    /// account signed in as, the decision, and the account it folded into
    /// the owner's, if any.
    fn admit(
        &self,
        tx: &Transaction<'_>,
        ctx: &AuditCtx,
        id: &VerifiedIdentity,
        owner: Option<&OwnerDesignation>,
    ) -> Result<(String, Decision, Option<Folded>)> {
        let now = self.now();
        let found = lookup(tx, &id.connection, &id.subject)?;
        let designated = owner.filter(|d| d.matches(id));
        let owner_state = match designated {
            Some(d) => {
                let account = self.owner_viewer_in(tx, true)?.id;
                let subject: Option<String> = tx
                    .query_row(
                        "SELECT subject FROM identities WHERE account_id = ?1 AND connection = ?2",
                        params![account, d.connection],
                        |r| r.get(0),
                    )
                    .optional()?;
                Some(OwnerState { account, subject })
            }
            None => None,
        };
        let decision = decide(id, found.as_ref(), owner.zip(owner_state.as_ref()));
        let (account, made) = match &decision {
            Decision::Refuse(r) => return Err(r.error(&id.connection)),
            Decision::SignIn(a) | Decision::Attach(a) => (a.clone(), false),
            Decision::Create => (self.create_account(tx, id)?, true),
        };
        // Before the identity's own row is written: the fold leaves no row
        // naming the former account.
        let folded = match (&decision, &found) {
            (Decision::Attach(owner), Some(row)) if row.account != *owner => {
                self.fold_account(tx, ctx, &row.account, owner)?
            }
            _ => None,
        };
        // The lookup and this write share the transaction: a known identity
        // is refreshed on the account the decision names, which is the one
        // it already names unless it is new to the owner's (Attach). A
        // blocked identity was refused above unless it is the owner's now,
        // so the write clears the block its former account left on it. A
        // handle or a profile the provider could not be asked for keeps
        // what the last sign-in left; one it was asked for replaces it,
        // with nothing when there is none.
        tx.execute(
            "INSERT INTO identities (id, account_id, connection, protocol, subject,
                 handle, display_name, avatar_url, created_at, last_used_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?9)
             ON CONFLICT (connection, subject) DO UPDATE SET account_id = excluded.account_id,
                 handle = CASE WHEN ?10 THEN identities.handle ELSE excluded.handle END,
                 display_name = CASE WHEN ?11 THEN identities.display_name
                                     ELSE excluded.display_name END,
                 avatar_url = CASE WHEN ?11 THEN identities.avatar_url
                                   ELSE excluded.avatar_url END,
                 last_used_at = excluded.last_used_at,
                 blocked_at = NULL",
            params![
                new_ulid(),
                account,
                id.connection,
                id.protocol.as_str(),
                id.subject,
                id.handle,
                id.display_name,
                id.avatar_url,
                now,
                id.handle_unchecked,
                id.profile_unchecked,
            ],
        )?;
        let (owner_row, public_id): (bool, String) = tx.query_row(
            "SELECT owner, public_id FROM viewers WHERE id = ?1",
            params![account],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        if owner_row {
            let names = owner_names(id);
            if Store::needs_setup_in(tx)? {
                self.setup_in(tx, &account, &names)?;
            } else if let Some(name) = names.first() {
                // The owner's name follows the identity's, when it is free.
                rename_owner(tx, &account, name)?;
            }
        }
        let member = if owner_row {
            super::queues::OWNER_MEMBER
        } else {
            public_id.as_str()
        };
        let bound = bind_waiting(self, tx, ctx, id, &account, member)?;
        if made || bound > 0 || folded.is_some() {
            // A new person is not `*unconnected` (multi-person M14,
            // M17); shares given to the login before it signed in;
            // authorship a fold moved.
            self.visibility_changed();
        }
        Ok((account, decision, folded))
    }

    /// Folds account `from` into the owner's, `owner` (viewer row IDs), in
    /// `tx`, as [`Folded`] says, recorded as the owner's acts through
    /// `ctx`'s channel. `None` when `from` has no viewer row.
    fn fold_account(
        &self,
        tx: &Transaction<'_>,
        ctx: &AuditCtx,
        from: &str,
        owner: &str,
    ) -> Result<Option<Folded>> {
        let Some(former) = super::viewers::viewer_in(tx, from)? else {
            return Ok(None);
        };
        let owner = super::viewers::viewer_in(tx, owner)?.ok_or(CoreError::NotFound)?;
        let ctx = &AuditCtx {
            actor: Actor::Owner {
                public_id: owner.public_id.clone(),
            },
            ..ctx.clone()
        };
        let list = |sql: &str, arg: &str| -> Result<Vec<String>> {
            let mut stmt = tx.prepare(sql)?;
            let rows = stmt.query_map(params![arg], |r| r.get(0))?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        };
        let ended = super::people::end_access_in(self, tx, ctx, from, &self.now())?;
        let runs = list(
            "SELECT id FROM bot_runs WHERE person = ?1 AND status IN ('queued', 'running', 'parked')
              ORDER BY created_at, id",
            &former.public_id,
        )?;
        for run in &runs {
            self.cancel_run_in(tx, ctx, run)?;
        }
        let artifacts = list(
            "SELECT id FROM artifacts WHERE person = ?1 AND deleted_at IS NULL ORDER BY id",
            &former.public_id,
        )?;
        tx.execute(
            "UPDATE identities SET account_id = ?2, blocked_at = NULL WHERE account_id = ?1
               AND connection NOT IN (SELECT connection FROM identities WHERE account_id = ?2)",
            params![from, owner.id],
        )?;
        // The fold unlinks what is left.
        let unlinked = list(
            "SELECT connection FROM identities WHERE account_id = ?1 ORDER BY connection",
            from,
        )?;
        super::viewers::fold_into_owner(self, ctx, tx, &former, &owner)?;
        Ok(Some(Folded {
            public_id: former.public_id,
            artifacts,
            ended,
            runs,
            unlinked,
        }))
    }

    /// Makes an account for `id` in `tx`, named after it (the first of
    /// [`name_candidates`] that is free): a person with [`member_rights`].
    /// Returns its viewer row ID.
    fn create_account(&self, tx: &Transaction<'_>, id: &VerifiedIdentity) -> Result<String> {
        let public_id = new_public_id();
        let mut name = None;
        for candidate in name_candidates(id, &public_id) {
            match super::people::check_person_name(tx, &candidate, None) {
                Ok(n) => {
                    name = Some(n);
                    break;
                }
                Err(CoreError::Invalid {
                    code: "name_taken" | "invalid_name",
                    ..
                }) => {}
                Err(e) => return Err(e),
            }
        }
        let Some(name) = name else {
            return Err(CoreError::invalid(
                "name_taken",
                format!(
                    "no name for {} is free here",
                    id.handle().or(id.display_name()).unwrap_or(&id.subject)
                ),
            ));
        };
        let account = new_ulid();
        let now = self.now();
        tx.execute(
            "INSERT INTO viewers (id, public_id, display_name, created_at, person, rights_json)
             VALUES (?1, ?2, ?3, ?4, 1, ?5)",
            params![
                account,
                public_id,
                name,
                now,
                super::people::write_rights(&member_rights()),
            ],
        )?;
        Ok(account)
    }

    /// The GitHub account linked to each person, by their public ID: the
    /// most recently used GitHub identity of each.
    pub fn github_links(&self) -> Result<std::collections::HashMap<String, GitHubLink>> {
        self.with_read(|c| {
            let mut stmt = c.prepare(
                "SELECT v.public_id, i.subject, i.handle, i.avatar_url, i.blocked_at
                   FROM identities i JOIN viewers v ON v.id = i.account_id
                  WHERE i.connection = 'github'
                  ORDER BY i.last_used_at",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, Option<String>>(4)?,
                ))
            })?;
            let mut out = std::collections::HashMap::new();
            for row in rows {
                let (pid, subject, login, avatar_url, blocked_at) = row?;
                let Ok(id) = subject.parse() else { continue };
                // Later rows (more recently used) replace earlier ones.
                out.insert(
                    pid,
                    GitHubLink {
                        id,
                        login: login.unwrap_or_default(),
                        avatar_url,
                        blocked_at,
                    },
                );
            }
            Ok(out)
        })
    }

    /// Every identity of each account, by its public ID: GitHub's first,
    /// then by connection.
    pub fn identity_links(&self) -> Result<std::collections::HashMap<String, Vec<IdentityLink>>> {
        self.with_read(|c| {
            let mut stmt = c.prepare(
                "SELECT v.public_id, i.connection, i.handle, i.blocked_at
                   FROM identities i JOIN viewers v ON v.id = i.account_id
                  ORDER BY i.connection <> 'github', i.connection",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    IdentityLink {
                        connection: r.get(1)?,
                        handle: r.get(2)?,
                        blocked_at: r.get(3)?,
                    },
                ))
            })?;
            let mut out: std::collections::HashMap<String, Vec<IdentityLink>> =
                std::collections::HashMap::new();
            for row in rows {
                let (pid, link) = row?;
                out.entry(pid).or_default().push(link);
            }
            Ok(out)
        })
    }

    /// The GitHub login and profile name of the person whose public ID is
    /// `public_id` (the owner's included), as their GitHub identity's last
    /// sign-in left them; `None` when they have none.
    ///
    /// # Errors
    /// The database's.
    pub fn github_profile_of(&self, public_id: &str) -> Result<Option<GitHubProfile>> {
        self.with_read(|c| {
            Ok(c.query_row(
                "SELECT i.handle, i.display_name
                   FROM identities i JOIN viewers v ON v.id = i.account_id
                  WHERE v.public_id = ?1 AND i.connection = 'github'",
                params![public_id],
                |r| {
                    Ok(GitHubProfile {
                        login: r.get::<_, Option<String>>(0)?.unwrap_or_default(),
                        name: r.get(1)?,
                    })
                },
            )
            .optional()?)
        })
    }

    /// Refuses one more artifact for person `person` (a public ID) when it
    /// would take their account past its cap. The quickstart seeded for
    /// them is not counted. Only a member with an identity is capped, and
    /// only while the store has caps. A read before the work of making the
    /// artifact starts; the transaction that inserts it checks again
    /// ([`Store::check_quota_in`]).
    ///
    /// # Errors
    /// `quota_exceeded`, naming the cap.
    pub(super) fn check_quota(&self, person: Option<&str>) -> Result<()> {
        if self.member_caps().is_none() || person.is_none() {
            return Ok(());
        }
        self.with_read(|c| self.check_quota_in(c, person))
    }

    /// [`Store::check_quota`] on `c`: in the transaction that inserts the
    /// artifact, so the count and the insert are one write and concurrent
    /// creates never take an account past its cap.
    ///
    /// # Errors
    /// `quota_exceeded`, naming the cap.
    pub(super) fn check_quota_in(
        &self,
        c: &rusqlite::Connection,
        person: Option<&str>,
    ) -> Result<()> {
        let (Some(caps), Some(person)) = (self.member_caps(), person) else {
            return Ok(());
        };
        let capped: bool = c.query_row(
            "SELECT EXISTS (SELECT 1 FROM identities i JOIN viewers v ON v.id = i.account_id
                             WHERE v.public_id = ?1 AND v.owner = 0)",
            params![person],
            |r| r.get(0),
        )?;
        if !capped {
            return Ok(());
        }
        let made: i64 = c.query_row(
            "SELECT COUNT(*) FROM artifacts WHERE person = ?1 AND deleted_at IS NULL
               AND current_version > 0
               AND id NOT IN (SELECT artifact_id FROM quickstarts
                               WHERE person = ?1 AND artifact_id IS NOT NULL)",
            params![person],
            |r| r.get(0),
        )?;
        if made as u64 >= caps.max_artifacts {
            return Err(CoreError::invalid(
                "quota_exceeded",
                format!(
                    "an account here keeps at most {} artifacts: delete one first",
                    caps.max_artifacts
                ),
            ));
        }
        Ok(())
    }
}

/// Blocks the identities of account `account` (a viewer row ID), in `tx`
/// (its person is being revoked).
pub(super) fn block_in(tx: &Transaction<'_>, account: &str, now: &str) -> Result<()> {
    tx.execute(
        "UPDATE identities SET blocked_at = ?2 WHERE account_id = ?1 AND blocked_at IS NULL",
        params![account, now],
    )?;
    Ok(())
}

/// Unblocks the identities of account `account`, in `tx` (its person is
/// being reinstated).
pub(super) fn unblock_in(tx: &Transaction<'_>, account: &str) -> Result<()> {
    tx.execute(
        "UPDATE identities SET blocked_at = NULL WHERE account_id = ?1",
        params![account],
    )?;
    Ok(())
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests;
