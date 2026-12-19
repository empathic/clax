//! Tickets and passes: the signed credentials of a clax's access (the
//! access design of 2026-12-17, "Access lives with the clax").
//!
//! - A **ticket** is signed by the instance for one live sign-in session:
//!   [`TicketClaims`]. It lives [`TICKET_LIFE_S`] from its issue time, and
//!   never past its session's expiry.
//! - A **pass** is signed by a clax's shell object for that clax alone:
//!   [`PassClaims`]. It is held either by a sign-in session
//!   ([`Holder::Session`]: `proved` is the issue time of the ticket it was
//!   last proved with) or by whoever opened the clax by its link
//!   ([`Holder::Link`]: `proved` is when the shell object last found the
//!   link on). Every pass is served while `proved` is at most
//!   [`HARD_LIMIT_S`] old and its generation is current ([`serve`]); a
//!   session's pass also only while its session has neither ended nor
//!   expired, and it is renewed without a ticket while `proved` is at most
//!   [`REPROOF_S`] old ([`SessionPass::renew_without_ticket`]).
//!
//! Both are Ed25519 signatures ([`SigningKey`]): a signer holds the private
//! key, and whoever only verifies ([`VerifyingKey`]) cannot make one. Key
//! material comes from the caller as a 32-byte seed, and signing draws no
//! randomness. Every time is Unix seconds, and every check takes the current
//! time from the caller.
//!
//! # Encoding
//!
//! A credential is one string of unpadded base64url (at most
//! [`MAX_ENCODED_LEN`] characters) of these bytes:
//!
//! ```text
//! version (1 byte, VERSION) | kind (1 byte: 1 ticket, 2 pass)
//! | key ID (KEY_ID_LEN bytes, VerifyingKey::id) | claims | signature (64 bytes)
//! ```
//!
//! The signature is Ed25519 over [`SIGNING_CONTEXT`] followed by every byte
//! before it, so the version, the kind and the key ID are signed with the
//! claims. The claims are, in order (IDs as one length byte and 1 to
//! [`MAX_ID_LEN`] bytes of printable ASCII, integers big-endian):
//!
//! - ticket: session ID, person ID, the person's revision (u64), whether
//!   they have a display name (1 byte: 0 or 1), their rights (1 byte: 0
//!   once removed; else 1, then the length (u16) and the bytes of the
//!   rights' JSON access array, [`Rights::to_json`], at most
//!   [`MAX_RIGHTS_LEN`] bytes), issue time (i64), session expiry (i64);
//! - pass: clax ID, level (1 byte: 0 public, 1 view, 2 interact, 3 admin,
//!   4 owner), generation (u64), `proved` (i64), then the holder: `1`, person
//!   ID, session ID and session expiry (i64) for a session; `2` alone for
//!   the link.
//!
//! Nothing may follow the claims. Verification reads the version, the kind
//! and the key ID, checks the signature, and only then reads the claims.
//!
//! # Limits at their boundaries
//!
//! An age is `now - t`. A ticket of age [`TICKET_LIFE_S`] verifies and one a
//! second older does not; likewise a pass of `proved` age [`HARD_LIMIT_S`]
//! is served and of [`REPROOF_S`] is renewed without a ticket. A time up to
//! [`MAX_SKEW_S`] ahead of `now` is accepted, a second more is not. A
//! session's expiry is the first second it is expired: at `now ==
//! session_expires` nothing of it verifies, is served or is renewed.

pub mod app;
pub mod messages;

use crate::db::Level;
use crate::rights::Rights;
use base64::Engine as _;
use ring::signature::{ED25519, Ed25519KeyPair, KeyPair as _, UnparsedPublicKey};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fmt;

/// A ticket's life, in seconds.
pub const TICKET_LIFE_S: i64 = 5 * 60;
/// Re-proof: the age of `proved`, in seconds, past which a renewal needs a
/// ticket.
pub const REPROOF_S: i64 = 60 * 60;
/// Hard limit: the age of `proved`, in seconds, past which no pass is
/// served.
pub const HARD_LIMIT_S: i64 = 24 * 60 * 60;
/// How far, in seconds, a ticket's issue time or a pass's `proved` may be
/// ahead of the verifier's clock. Both are set by servers of one platform,
/// whose clocks agree to well within this.
pub const MAX_SKEW_S: i64 = 60;
/// The longest ID (session, person or clax) a credential carries, in bytes.
pub const MAX_ID_LEN: usize = 64;
/// The longest rights a ticket carries: the JSON of a person's rights, in
/// bytes. A client's rights array holds at most
/// [`crate::rights::MAX_ACCESS`] objects of at most
/// [`crate::rights::MAX_LOCATIONS`] locations of at most
/// [`crate::rights::MAX_LOCATION_BYTES`] bytes, which [`Rights::to_json`]
/// writes in under 19,000 bytes (merging only shortens them).
pub const MAX_RIGHTS_LEN: usize = 20 * 1024;
/// The longest credential string verification reads, in characters: it
/// holds a ticket with the longest IDs and rights. The longest pass is 295
/// bytes, 394 characters.
pub const MAX_ENCODED_LEN: usize = 28 * 1024;
/// The one version of the encoding.
pub const VERSION: u8 = 1;
/// The length of a key ID in bytes.
pub const KEY_ID_LEN: usize = 8;
/// What every signature signs before the credential's bytes, so that no
/// other Ed25519 message in Clax reads as a credential.
pub const SIGNING_CONTEXT: &[u8] = b"clax-access\0";

const SIG_LEN: usize = 64;
const HEADER_LEN: usize = 2 + KEY_ID_LEN;
const KIND_TICKET: u8 = 1;
const KIND_PASS: u8 = 2;
const HOLDER_SESSION: u8 = 1;
const HOLDER_LINK: u8 = 2;

/// Why a credential does not verify.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Refused {
    /// Not unpadded base64url, longer than [`MAX_ENCODED_LEN`], shorter
    /// than a header and a signature, of no known kind, or claims that do
    /// not read (under a good signature).
    #[error("the credential is malformed")]
    Malformed,
    /// A version other than [`VERSION`].
    #[error("the credential's version is unknown")]
    UnknownVersion,
    /// A pass where a ticket is asked for, or the reverse.
    #[error("the credential is of the other kind")]
    WrongKind,
    /// Signed under a key ID none of the given keys has.
    #[error("the credential's key is unknown")]
    UnknownKey,
    /// The signature does not verify.
    #[error("the credential's signature does not verify")]
    BadSignature,
    /// A pass for another clax.
    #[error("the pass is for another clax")]
    OtherClax,
    /// A ticket's issue time or a pass's `proved` more than [`MAX_SKEW_S`]
    /// ahead of now.
    #[error("the credential's time is ahead of the clock")]
    FromTheFuture,
    /// A ticket older than [`TICKET_LIFE_S`].
    #[error("the ticket has expired")]
    Expired,
    /// A ticket whose session has expired.
    #[error("the ticket's session has expired")]
    SessionExpired,
}

/// Claims that cannot be signed: an ID that is empty, longer than
/// [`MAX_ID_LEN`] or not printable ASCII, or rights longer than
/// [`MAX_RIGHTS_LEN`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the credential cannot carry this {field}")]
pub struct InvalidClaims {
    /// `session`, `person`, `clax` or `rights`.
    pub field: &'static str,
}

/// A level's byte in a credential.
fn level_byte(level: Level) -> u8 {
    match level {
        Level::Public => 0,
        Level::View => 1,
        Level::Interact => 2,
        Level::Admin => 3,
        Level::Owner => 4,
    }
}

fn level_from_byte(b: u8) -> Option<Level> {
    match b {
        0 => Some(Level::Public),
        1 => Some(Level::View),
        2 => Some(Level::Interact),
        3 => Some(Level::Admin),
        4 => Some(Level::Owner),
        _ => None,
    }
}

/// What the instance says of a person at one revision (a larger one is
/// newer): their rights as set on the instance, without their shares
/// (`None` once they are removed), and whether they have a display name,
/// without which a site reads them at `view` rather than `interact`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersonRights {
    pub revision: u64,
    pub rights: Option<Rights>,
    pub named: bool,
}

/// What a ticket says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TicketClaims {
    pub session: String,
    pub person: String,
    pub person_rights: PersonRights,
    /// Unix seconds.
    pub issued: i64,
    /// The first second the session is expired, Unix seconds.
    pub session_expires: i64,
}

/// What a pass says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PassClaims {
    pub clax: String,
    pub level: Level,
    /// The clax's generation when the pass was issued.
    pub generation: u64,
    /// For a session's pass, the issue time of the ticket it was last
    /// proved with; for a link pass, when the shell object last found the
    /// link on. Unix seconds.
    pub proved: i64,
    pub holder: Holder,
}

/// Who holds a pass: one sign-in session, or whoever has the clax's link.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Holder {
    Session(SessionHolder),
    /// Someone who opened the clax by its link, with no session.
    Link,
}

/// The sign-in session a pass is held by.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionHolder {
    pub person: String,
    pub session: String,
    /// The first second the session is expired, Unix seconds.
    pub session_expires: i64,
}

/// Claims whose credential verified. Only [`verify_ticket`] and
/// [`verify_pass`] make one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verified<T>(T);

impl<T> Verified<T> {
    /// The verified claims.
    pub fn claims(&self) -> &T {
        &self.0
    }

    /// The verified claims, owned.
    pub fn into_claims(self) -> T {
        self.0
    }
}

/// A signed ticket. Its `Debug` prints `SignedTicket(…)`.
#[derive(Clone, PartialEq, Eq)]
pub struct SignedTicket(String);

/// A signed pass. Its `Debug` prints `SignedPass(…)`.
#[derive(Clone, PartialEq, Eq)]
pub struct SignedPass(String);

impl SignedTicket {
    /// The credential string, to hand to its holder.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl SignedPass {
    /// The credential string, to hand to its holder.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for SignedTicket {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SignedTicket(…)")
    }
}

impl fmt::Debug for SignedPass {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SignedPass(…)")
    }
}

/// The first [`KEY_ID_LEN`] bytes of the SHA-256 of a public key: which key
/// signed a credential, so a verifier holding several (while keys rotate)
/// tries only that one.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct KeyId([u8; KEY_ID_LEN]);

impl KeyId {
    pub fn as_bytes(&self) -> &[u8; KEY_ID_LEN] {
        &self.0
    }
}

impl fmt::Debug for KeyId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "KeyId({})", crate::secret::hex(&self.0))
    }
}

/// An Ed25519 private key that signs tickets or passes. Its `Debug` prints
/// only its [`KeyId`].
pub struct SigningKey {
    pair: Ed25519KeyPair,
    public: VerifyingKey,
}

impl fmt::Debug for SigningKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "SigningKey({:?})", self.public.id)
    }
}

/// An Ed25519 public key that verifies tickets or passes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VerifyingKey {
    bytes: [u8; 32],
    id: KeyId,
}

impl VerifyingKey {
    /// The public key of these 32 bytes. Bytes that are no Ed25519 point
    /// verify nothing.
    pub fn from_bytes(bytes: [u8; 32]) -> VerifyingKey {
        let digest = Sha256::digest(bytes);
        let mut id = [0; KEY_ID_LEN];
        id.copy_from_slice(&digest[..KEY_ID_LEN]);
        VerifyingKey {
            bytes,
            id: KeyId(id),
        }
    }

    pub fn to_bytes(&self) -> [u8; 32] {
        self.bytes
    }

    pub fn id(&self) -> KeyId {
        self.id
    }
}

impl SigningKey {
    /// The key of this 32-byte seed. The seed is the private key: the caller
    /// draws it from a secure random source and keeps it secret.
    pub fn from_seed(seed: &[u8; 32]) -> SigningKey {
        let pair =
            Ed25519KeyPair::from_seed_unchecked(seed).expect("every 32 bytes are an Ed25519 seed");
        let public = VerifyingKey::from_bytes(
            pair.public_key()
                .as_ref()
                .try_into()
                .expect("an Ed25519 public key is 32 bytes"),
        );
        SigningKey { pair, public }
    }

    /// The public key, for verifiers.
    pub fn verifying_key(&self) -> VerifyingKey {
        self.public
    }

    /// Signs a ticket.
    ///
    /// # Errors
    /// [`InvalidClaims`] for an ID or rights it cannot carry.
    pub fn sign_ticket(&self, claims: &TicketClaims) -> Result<SignedTicket, InvalidClaims> {
        let mut w = Vec::new();
        put_id(&mut w, &claims.session, "session")?;
        put_id(&mut w, &claims.person, "person")?;
        let person = &claims.person_rights;
        w.extend_from_slice(&person.revision.to_be_bytes());
        w.push(u8::from(person.named));
        match &person.rights {
            None => w.push(0),
            Some(rights) => {
                let json = serde_json::to_vec(&rights.to_json())
                    .map_err(|_| InvalidClaims { field: "rights" })?;
                let len = u16::try_from(json.len())
                    .ok()
                    .filter(|n| usize::from(*n) <= MAX_RIGHTS_LEN)
                    .ok_or(InvalidClaims { field: "rights" })?;
                w.push(1);
                w.extend_from_slice(&len.to_be_bytes());
                w.extend_from_slice(&json);
            }
        }
        w.extend_from_slice(&claims.issued.to_be_bytes());
        w.extend_from_slice(&claims.session_expires.to_be_bytes());
        Ok(SignedTicket(self.seal(KIND_TICKET, &w)))
    }

    /// Signs a pass.
    ///
    /// # Errors
    /// [`InvalidClaims`] for an ID it cannot carry.
    pub fn sign_pass(&self, claims: &PassClaims) -> Result<SignedPass, InvalidClaims> {
        let mut w = Vec::new();
        put_id(&mut w, &claims.clax, "clax")?;
        w.push(level_byte(claims.level));
        w.extend_from_slice(&claims.generation.to_be_bytes());
        w.extend_from_slice(&claims.proved.to_be_bytes());
        match &claims.holder {
            Holder::Session(s) => {
                w.push(HOLDER_SESSION);
                put_id(&mut w, &s.person, "person")?;
                put_id(&mut w, &s.session, "session")?;
                w.extend_from_slice(&s.session_expires.to_be_bytes());
            }
            Holder::Link => w.push(HOLDER_LINK),
        }
        Ok(SignedPass(self.seal(KIND_PASS, &w)))
    }

    /// The credential of `kind` over `claims`, as the module docs lay out.
    fn seal(&self, kind: u8, claims: &[u8]) -> String {
        let mut b = Vec::with_capacity(HEADER_LEN + claims.len() + SIG_LEN);
        b.push(VERSION);
        b.push(kind);
        b.extend_from_slice(&self.public.id.0);
        b.extend_from_slice(claims);
        let sig = self.pair.sign(&signed_message(&b));
        b.extend_from_slice(sig.as_ref());
        crate::secret::base64url(&b)
    }
}

fn signed_message(body: &[u8]) -> Vec<u8> {
    let mut msg = Vec::with_capacity(SIGNING_CONTEXT.len() + body.len());
    msg.extend_from_slice(SIGNING_CONTEXT);
    msg.extend_from_slice(body);
    msg
}

fn is_id(s: &str) -> bool {
    (1..=MAX_ID_LEN).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_graphic())
}

fn put_id(w: &mut Vec<u8>, s: &str, field: &'static str) -> Result<(), InvalidClaims> {
    if !is_id(s) {
        return Err(InvalidClaims { field });
    }
    w.push(s.len() as u8);
    w.extend_from_slice(s.as_bytes());
    Ok(())
}

/// Reads claims front to back; every failure is [`Refused::Malformed`].
struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], Refused> {
        if self.0.len() < n {
            return Err(Refused::Malformed);
        }
        let (head, rest) = self.0.split_at(n);
        self.0 = rest;
        Ok(head)
    }

    fn byte(&mut self) -> Result<u8, Refused> {
        Ok(self.take(1)?[0])
    }

    fn eight(&mut self) -> Result<[u8; 8], Refused> {
        Ok(self.take(8)?.try_into().expect("eight bytes"))
    }

    fn u64(&mut self) -> Result<u64, Refused> {
        Ok(u64::from_be_bytes(self.eight()?))
    }

    fn i64(&mut self) -> Result<i64, Refused> {
        Ok(i64::from_be_bytes(self.eight()?))
    }

    fn u16(&mut self) -> Result<u16, Refused> {
        let b = self.take(2)?;
        Ok(u16::from_be_bytes([b[0], b[1]]))
    }

    fn flag(&mut self) -> Result<bool, Refused> {
        match self.byte()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(Refused::Malformed),
        }
    }

    /// Rights as [`SigningKey::sign_ticket`] writes them.
    fn rights(&mut self) -> Result<Option<Rights>, Refused> {
        if !self.flag()? {
            return Ok(None);
        }
        let n = usize::from(self.u16()?);
        if n > MAX_RIGHTS_LEN {
            return Err(Refused::Malformed);
        }
        let json: serde_json::Value =
            serde_json::from_slice(self.take(n)?).map_err(|_| Refused::Malformed)?;
        Rights::parse_internal(&json)
            .map(Some)
            .map_err(|_| Refused::Malformed)
    }

    fn level(&mut self) -> Result<Level, Refused> {
        level_from_byte(self.byte()?).ok_or(Refused::Malformed)
    }

    fn id(&mut self) -> Result<String, Refused> {
        let n = self.byte()? as usize;
        let s = std::str::from_utf8(self.take(n)?).map_err(|_| Refused::Malformed)?;
        if !is_id(s) {
            return Err(Refused::Malformed);
        }
        Ok(s.to_owned())
    }

    fn end(&self) -> Result<(), Refused> {
        if self.0.is_empty() {
            Ok(())
        } else {
            Err(Refused::Malformed)
        }
    }
}

/// The claims bytes of `credential` of `kind`, once its signature verifies
/// under the one of `keys` its key ID names.
fn open(credential: &str, kind: u8, keys: &[VerifyingKey]) -> Result<Vec<u8>, Refused> {
    if credential.len() > MAX_ENCODED_LEN {
        return Err(Refused::Malformed);
    }
    let mut bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(credential)
        .map_err(|_| Refused::Malformed)?;
    if bytes.len() < HEADER_LEN + SIG_LEN {
        return Err(Refused::Malformed);
    }
    if bytes[0] != VERSION {
        return Err(Refused::UnknownVersion);
    }
    match bytes[1] {
        k if k == kind => {}
        KIND_TICKET | KIND_PASS => return Err(Refused::WrongKind),
        _ => return Err(Refused::Malformed),
    }
    let key = keys
        .iter()
        .find(|k| k.id.0[..] == bytes[2..HEADER_LEN])
        .ok_or(Refused::UnknownKey)?;
    let sig = bytes.split_off(bytes.len() - SIG_LEN);
    UnparsedPublicKey::new(&ED25519, key.bytes)
        .verify(&signed_message(&bytes), &sig)
        .map_err(|_| Refused::BadSignature)?;
    Ok(bytes.split_off(HEADER_LEN))
}

/// Whether `t` is more than [`MAX_SKEW_S`] ahead of `now`.
fn ahead(t: i64, now: i64) -> bool {
    t.saturating_sub(now) > MAX_SKEW_S
}

/// Whether `t` is more than `limit` seconds before `now`.
fn older_than(t: i64, now: i64, limit: i64) -> bool {
    now.saturating_sub(t) > limit
}

/// The claims of `ticket` if one of `keys` signed it, it is no more than
/// [`TICKET_LIFE_S`] old and no more than [`MAX_SKEW_S`] ahead at `now`, and
/// its session has not expired.
///
/// # Errors
/// The [`Refused`] reason: the first found reading the credential from the
/// front, then the times in the order the enum lists them.
pub fn verify_ticket(
    ticket: &str,
    keys: &[VerifyingKey],
    now: i64,
) -> Result<Verified<TicketClaims>, Refused> {
    let bytes = open(ticket, KIND_TICKET, keys)?;
    let mut r = Reader(&bytes);
    let session = r.id()?;
    let person = r.id()?;
    let revision = r.u64()?;
    let named = r.flag()?;
    let rights = r.rights()?;
    let issued = r.i64()?;
    let session_expires = r.i64()?;
    r.end()?;
    if ahead(issued, now) {
        return Err(Refused::FromTheFuture);
    }
    if older_than(issued, now, TICKET_LIFE_S) {
        return Err(Refused::Expired);
    }
    if now >= session_expires {
        return Err(Refused::SessionExpired);
    }
    Ok(Verified(TicketClaims {
        session,
        person,
        person_rights: PersonRights {
            revision,
            rights,
            named,
        },
        issued,
        session_expires,
    }))
}

/// The claims of `pass` if one of `keys` signed it, it is for `clax`, and
/// its `proved` is no more than [`MAX_SKEW_S`] ahead at `now`. Whether it
/// is served is [`serve`]'s to decide.
///
/// # Errors
/// The [`Refused`] reason: the first found reading the credential from the
/// front, then [`Refused::OtherClax`], then [`Refused::FromTheFuture`].
pub fn verify_pass(
    pass: &str,
    keys: &[VerifyingKey],
    clax: &str,
    now: i64,
) -> Result<Verified<PassClaims>, Refused> {
    let bytes = open(pass, KIND_PASS, keys)?;
    let mut r = Reader(&bytes);
    let pass_clax = r.id()?;
    let level = r.level()?;
    let generation = r.u64()?;
    let proved = r.i64()?;
    let holder = match r.byte()? {
        HOLDER_SESSION => Holder::Session(SessionHolder {
            person: r.id()?,
            session: r.id()?,
            session_expires: r.i64()?,
        }),
        HOLDER_LINK => Holder::Link,
        _ => return Err(Refused::Malformed),
    };
    r.end()?;
    if pass_clax != clax {
        return Err(Refused::OtherClax);
    }
    if ahead(proved, now) {
        return Err(Refused::FromTheFuture);
    }
    Ok(Verified(PassClaims {
        clax: pass_clax,
        level,
        generation,
        proved,
        holder,
    }))
}

/// What a clax's app object knows of access when it decides a request.
#[derive(Debug, Clone, Copy)]
pub struct AppFacts<'a> {
    /// The largest generation it has kept; `None` when it has none in
    /// storage, and then serves nothing.
    pub generation: Option<u64>,
    /// The sessions it was told ended and still keeps.
    pub ended_sessions: &'a HashSet<String>,
}

/// Why a verified pass is not served.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum NotServed {
    /// The app object has no generation in storage.
    #[error("the site has no generation yet")]
    NoGeneration,
    /// The pass's generation is smaller than the largest the app object
    /// has kept.
    #[error("the pass is older than the site's access")]
    OldGeneration,
    /// The pass's session ended.
    #[error("the pass's session ended")]
    SessionEnded,
    /// The pass's session expired.
    #[error("the pass's session expired")]
    SessionExpired,
    /// `proved` is more than [`HARD_LIMIT_S`] old.
    #[error("the pass was proved too long ago")]
    ProvedTooLongAgo,
}

/// Whether the app object serves a request with `pass` at `now`: `Ok` when
/// it has a generation and the pass's is no smaller, the pass's `proved` is
/// no more than [`HARD_LIMIT_S`] old, and, for a session's pass, its session
/// is not among those ended and has not expired. The limits are the same
/// for every pass, whatever its level or holder.
///
/// # Errors
/// The first [`NotServed`] reason in the order the enum lists them.
pub fn serve(pass: &Verified<PassClaims>, app: &AppFacts<'_>, now: i64) -> Result<(), NotServed> {
    let pass = &pass.0;
    let Some(generation) = app.generation else {
        return Err(NotServed::NoGeneration);
    };
    if pass.generation < generation {
        return Err(NotServed::OldGeneration);
    }
    if let Holder::Session(s) = &pass.holder {
        if app.ended_sessions.contains(&s.session) {
            return Err(NotServed::SessionEnded);
        }
        if now >= s.session_expires {
            return Err(NotServed::SessionExpired);
        }
    }
    if older_than(pass.proved, now, HARD_LIMIT_S) {
        return Err(NotServed::ProvedTooLongAgo);
    }
    Ok(())
}

/// Why a session's pass is not renewed without a ticket.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum RenewRefused {
    /// The pass's session expired: no renewal at all.
    #[error("the pass's session expired")]
    SessionExpired,
    /// `proved` is more than [`REPROOF_S`] old: a renewal needs a fresh
    /// ticket.
    #[error("the pass needs a fresh ticket")]
    NeedsTicket,
}

impl PassClaims {
    /// A pass for `clax` at `level` and `generation`, proved by `ticket`:
    /// its person and session, `proved` its issue time, and its session's
    /// expiry.
    pub fn proved_by(
        ticket: &Verified<TicketClaims>,
        clax: &str,
        level: Level,
        generation: u64,
    ) -> PassClaims {
        let t = &ticket.0;
        PassClaims {
            clax: clax.to_owned(),
            level,
            generation,
            proved: t.issued,
            holder: Holder::Session(SessionHolder {
                person: t.person.clone(),
                session: t.session.clone(),
                session_expires: t.session_expires,
            }),
        }
    }

    /// A link pass for `clax` at `level` and `generation`, the shell object
    /// having found the link on at `found_on`. A link pass is issued and
    /// renewed only so: never by a ticket.
    pub fn link(clax: &str, level: Level, generation: u64, found_on: i64) -> PassClaims {
        PassClaims {
            clax: clax.to_owned(),
            level,
            generation,
            proved: found_on,
            holder: Holder::Link,
        }
    }
}

/// A verified pass held by a session: what may be renewed without a
/// ticket. A link pass has none ([`Verified::session_pass`]).
#[derive(Debug, Clone, Copy)]
pub struct SessionPass<'a> {
    pass: &'a PassClaims,
    holder: &'a SessionHolder,
}

impl Verified<PassClaims> {
    /// The pass as a session's, `None` for a link pass.
    pub fn session_pass(&self) -> Option<SessionPass<'_>> {
        match &self.0.holder {
            Holder::Session(holder) => Some(SessionPass {
                pass: &self.0,
                holder,
            }),
            Holder::Link => None,
        }
    }
}

impl SessionPass<'_> {
    /// The pass renewed without a ticket at `level` and `generation`: the
    /// same clax and session, the old `proved`. Whether the clax's record
    /// still admits the person, and whether the session is known to have
    /// ended, are the shell object's to check.
    ///
    /// # Errors
    /// [`RenewRefused::SessionExpired`] once the session expired, then
    /// [`RenewRefused::NeedsTicket`] when `proved` is more than
    /// [`REPROOF_S`] old.
    pub fn renew_without_ticket(
        &self,
        level: Level,
        generation: u64,
        now: i64,
    ) -> Result<PassClaims, RenewRefused> {
        if now >= self.holder.session_expires {
            return Err(RenewRefused::SessionExpired);
        }
        if older_than(self.pass.proved, now, REPROOF_S) {
            return Err(RenewRefused::NeedsTicket);
        }
        Ok(PassClaims {
            clax: self.pass.clax.clone(),
            level,
            generation,
            proved: self.pass.proved,
            holder: Holder::Session(self.holder.clone()),
        })
    }
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000;
    const CLAX: &str = "01JCLAXAAAAAAAAAAAAAAAAAAA";

    fn instance() -> SigningKey {
        SigningKey::from_seed(&[1; 32])
    }

    fn shell() -> SigningKey {
        SigningKey::from_seed(&[2; 32])
    }

    fn ticket_claims() -> TicketClaims {
        TicketClaims {
            session: "ses_1".into(),
            person: "per_1".into(),
            person_rights: PersonRights {
                revision: 7,
                rights: Rights::preset(crate::rights::PRESET_COLLABORATOR),
                named: true,
            },
            issued: NOW,
            session_expires: NOW + 30 * 86_400,
        }
    }

    fn session_holder() -> SessionHolder {
        SessionHolder {
            person: "per_1".into(),
            session: "ses_1".into(),
            session_expires: NOW + 30 * 86_400,
        }
    }

    fn pass_claims() -> PassClaims {
        PassClaims {
            clax: CLAX.into(),
            level: Level::Interact,
            generation: 4,
            proved: NOW,
            holder: Holder::Session(session_holder()),
        }
    }

    fn link_claims() -> PassClaims {
        PassClaims::link(CLAX, Level::View, 4, NOW)
    }

    fn ticket() -> String {
        instance()
            .sign_ticket(&ticket_claims())
            .unwrap()
            .expose()
            .to_owned()
    }

    fn pass() -> String {
        shell()
            .sign_pass(&pass_claims())
            .unwrap()
            .expose()
            .to_owned()
    }

    fn check_ticket(t: &str, now: i64) -> Result<TicketClaims, Refused> {
        verify_ticket(t, &[instance().verifying_key()], now).map(Verified::into_claims)
    }

    fn check_pass(p: &str, now: i64) -> Result<PassClaims, Refused> {
        verify_pass(p, &[shell().verifying_key()], CLAX, now).map(Verified::into_claims)
    }

    fn decode(s: &str) -> Vec<u8> {
        base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(s)
            .unwrap()
    }

    fn encode(b: &[u8]) -> String {
        crate::secret::base64url(b)
    }

    /// A credential of any version, kind and claims bytes, properly signed.
    fn seal(key: &SigningKey, version: u8, kind: u8, claims: &[u8]) -> String {
        let mut b = vec![version, kind];
        b.extend_from_slice(key.public.id.as_bytes());
        b.extend_from_slice(claims);
        let sig = key.pair.sign(&signed_message(&b));
        b.extend_from_slice(sig.as_ref());
        encode(&b)
    }

    /// The claims bytes of a signed credential.
    fn claims_bytes(s: &str) -> Vec<u8> {
        let b = decode(s);
        b[HEADER_LEN..b.len() - SIG_LEN].to_vec()
    }

    fn verified_pass(c: PassClaims) -> Verified<PassClaims> {
        let p = shell().sign_pass(&c).unwrap();
        verify_pass(p.expose(), &[shell().verifying_key()], &c.clax, c.proved).unwrap()
    }

    #[test]
    fn a_ticket_verifies_to_its_claims() {
        assert_eq!(check_ticket(&ticket(), NOW), Ok(ticket_claims()));
    }

    #[test]
    fn a_pass_verifies_to_its_claims() {
        assert_eq!(check_pass(&pass(), NOW), Ok(pass_claims()));
    }

    #[test]
    fn a_link_pass_verifies_to_its_claims() {
        let p = shell().sign_pass(&link_claims()).unwrap();
        assert_eq!(check_pass(p.expose(), NOW), Ok(link_claims()));
    }

    #[test]
    fn signing_is_deterministic_and_the_longest_pass_fits() {
        assert_eq!(pass(), pass());
        let long = "x".repeat(MAX_ID_LEN);
        let c = PassClaims {
            clax: long.clone(),
            holder: Holder::Session(SessionHolder {
                person: long.clone(),
                session: long.clone(),
                ..session_holder()
            }),
            ..pass_claims()
        };
        let p = shell().sign_pass(&c).unwrap();
        assert_eq!(p.expose().len(), 394);
        assert!(p.expose().len() <= MAX_ENCODED_LEN);
        let at = verify_pass(p.expose(), &[shell().verifying_key()], &long, NOW);
        assert_eq!(at.map(Verified::into_claims), Ok(c));
    }

    /// The largest rights array a client may set: every object as long as
    /// the limits let it be, none merging with another (distinct action
    /// sets and locations).
    fn longest_rights() -> Rights {
        use crate::rights::{COMMENT_ACTIONS, MAX_ACCESS, MAX_LOCATION_BYTES, MAX_LOCATIONS};
        let mut sets: Vec<Vec<&str>> = vec![COMMENT_ACTIONS.to_vec()];
        for skip in 0..COMMENT_ACTIONS.len() {
            let mut five = COMMENT_ACTIONS.to_vec();
            five.remove(skip);
            sets.push(five);
        }
        'pairs: for a in 0..COMMENT_ACTIONS.len() {
            for b in a + 1..COMMENT_ACTIONS.len() {
                if sets.len() == MAX_ACCESS {
                    break 'pairs;
                }
                let four: Vec<&str> = (COMMENT_ACTIONS.iter().enumerate())
                    .filter(|(i, _)| *i != a && *i != b)
                    .map(|(_, x)| *x)
                    .collect();
                sets.push(four);
            }
        }
        let objects: Vec<serde_json::Value> = (sets.iter().enumerate())
            .map(|(i, actions)| {
                let locations: Vec<String> = (0..MAX_LOCATIONS)
                    .map(|l| format!("{i:02}{l:02}{}", "x".repeat(MAX_LOCATION_BYTES - 4)))
                    .collect();
                serde_json::json!({
                    "type": "clax-comments",
                    "actions": actions,
                    "locations": locations,
                })
            })
            .collect();
        assert_eq!(objects.len(), MAX_ACCESS);
        Rights::parse(&serde_json::Value::Array(objects)).unwrap()
    }

    #[test]
    fn rights_and_the_display_name_round_trip() {
        use crate::rights::{PRESET_FULL, PRESET_READER};
        let one_clax = Rights::parse(&serde_json::json!([
            {"type": "clax-artifacts", "actions": ["read"], "locations": [CLAX]},
            {"type": "clax-db", "actions": ["read", "write"], "locations": ["own"], "level": "admin"},
        ]))
        .unwrap();
        for (rights, named) in [
            (None, false),
            (Rights::preset(PRESET_READER), true),
            (Rights::preset(PRESET_FULL), false),
            (Some(Rights::default()), true),
            (Some(one_clax), true),
            (Some(longest_rights()), true),
        ] {
            let c = TicketClaims {
                person_rights: PersonRights {
                    revision: u64::MAX,
                    rights,
                    named,
                },
                ..ticket_claims()
            };
            let t = instance().sign_ticket(&c).unwrap();
            assert_eq!(check_ticket(t.expose(), NOW), Ok(c));
        }
    }

    #[test]
    fn the_longest_ticket_fits() {
        let rights = longest_rights();
        let json = serde_json::to_vec(&rights.to_json()).unwrap();
        assert!(json.len() < 19_000, "{} bytes", json.len());
        let long = "x".repeat(MAX_ID_LEN);
        let c = TicketClaims {
            session: long.clone(),
            person: long,
            person_rights: PersonRights {
                revision: 1,
                rights: Some(rights),
                named: true,
            },
            ..ticket_claims()
        };
        let t = instance().sign_ticket(&c).unwrap();
        assert!(t.expose().len() <= MAX_ENCODED_LEN, "{}", t.expose().len());
        assert_eq!(check_ticket(t.expose(), NOW), Ok(c));
    }

    #[test]
    fn a_key_it_was_not_signed_with_is_unknown() {
        assert_eq!(
            verify_ticket(&ticket(), &[shell().verifying_key()], NOW),
            Err(Refused::UnknownKey)
        );
        assert_eq!(
            verify_pass(&pass(), &[instance().verifying_key()], CLAX, NOW),
            Err(Refused::UnknownKey)
        );
        assert_eq!(
            verify_pass(&pass(), &[], CLAX, NOW),
            Err(Refused::UnknownKey)
        );
    }

    #[test]
    fn the_right_key_among_several_verifies() {
        let keys = [instance().verifying_key(), shell().verifying_key()];
        assert!(verify_ticket(&ticket(), &keys, NOW).is_ok());
        assert!(verify_pass(&pass(), &keys, CLAX, NOW).is_ok());
    }

    #[test]
    fn another_key_s_id_on_a_credential_breaks_its_signature() {
        let mut b = decode(&pass());
        b[2..HEADER_LEN].copy_from_slice(instance().public.id.as_bytes());
        let keys = [instance().verifying_key(), shell().verifying_key()];
        assert_eq!(
            verify_pass(&encode(&b), &keys, CLAX, NOW),
            Err(Refused::BadSignature)
        );
    }

    #[test]
    fn a_public_key_that_is_no_point_verifies_nothing() {
        let mut bogus = VerifyingKey::from_bytes([0xff; 32]);
        bogus.id = shell().public.id;
        assert_eq!(
            verify_pass(&pass(), &[bogus], CLAX, NOW),
            Err(Refused::BadSignature)
        );
    }

    #[test]
    fn every_changed_byte_is_refused() {
        let link = shell().sign_pass(&link_claims()).unwrap();
        for (good, is_pass) in [
            (ticket(), false),
            (pass(), true),
            (link.expose().to_owned(), true),
        ] {
            let bytes = decode(&good);
            for i in 0..bytes.len() {
                let mut b = bytes.clone();
                b[i] ^= 0x01;
                let s = encode(&b);
                let got = if is_pass {
                    check_pass(&s, NOW).map(|_| ())
                } else {
                    check_ticket(&s, NOW).map(|_| ())
                };
                let want = match i {
                    0 => Refused::UnknownVersion,
                    1 => Refused::Malformed,
                    2..HEADER_LEN => Refused::UnknownKey,
                    _ => Refused::BadSignature,
                };
                assert_eq!(got, Err(want), "byte {i} of {good}");
            }
        }
    }

    #[test]
    fn a_changed_character_is_refused() {
        let good = pass();
        for i in 0..good.len() {
            let mut s = good.clone().into_bytes();
            s[i] = if s[i] == b'A' { b'B' } else { b'A' };
            let s = String::from_utf8(s).unwrap();
            assert!(check_pass(&s, NOW).is_err(), "character {i}");
        }
        assert_eq!(
            check_pass(&format!("{good}="), NOW),
            Err(Refused::Malformed)
        );
        assert_eq!(
            check_pass(&format!("{good}.x"), NOW),
            Err(Refused::Malformed)
        );
        assert_eq!(
            check_pass(&format!(" {good}"), NOW),
            Err(Refused::Malformed)
        );
    }

    #[test]
    fn truncated_credentials_are_refused() {
        assert_eq!(check_pass("", NOW), Err(Refused::Malformed));
        let b = decode(&pass());
        assert_eq!(
            check_pass(&encode(&b[..HEADER_LEN + SIG_LEN - 1]), NOW),
            Err(Refused::Malformed)
        );
        assert_eq!(
            check_pass(&encode(&b[..b.len() - 1]), NOW),
            Err(Refused::BadSignature)
        );
        // Claims cut short under a good signature.
        let c = claims_bytes(&pass());
        for n in 0..c.len() {
            let cut = seal(&shell(), VERSION, KIND_PASS, &c[..n]);
            assert_eq!(check_pass(&cut, NOW), Err(Refused::Malformed), "{n} bytes");
        }
        let c = claims_bytes(&ticket());
        for n in 0..c.len() {
            let cut = seal(&instance(), VERSION, KIND_TICKET, &c[..n]);
            assert_eq!(
                check_ticket(&cut, NOW),
                Err(Refused::Malformed),
                "{n} bytes"
            );
        }
    }

    #[test]
    fn oversized_credentials_are_refused() {
        assert_eq!(
            check_pass(&"A".repeat(MAX_ENCODED_LEN + 1), NOW),
            Err(Refused::Malformed)
        );
        let mut b = decode(&pass());
        b.push(0);
        assert_eq!(check_pass(&encode(&b), NOW), Err(Refused::BadSignature));
        // A byte after the claims under a good signature.
        for good in [pass(), shell().sign_pass(&link_claims()).unwrap().0] {
            let mut c = claims_bytes(&good);
            c.push(0);
            let longer = seal(&shell(), VERSION, KIND_PASS, &c);
            assert_eq!(check_pass(&longer, NOW), Err(Refused::Malformed));
        }
        let mut c = claims_bytes(&ticket());
        c.push(0);
        let longer = seal(&instance(), VERSION, KIND_TICKET, &c);
        assert_eq!(check_ticket(&longer, NOW), Err(Refused::Malformed));
    }

    #[test]
    fn claims_that_do_not_read_are_malformed_even_signed() {
        let c = claims_bytes(&pass());
        // The level byte follows the clax ID.
        let at = 1 + CLAX.len();
        for bad in [5, 6, 0xff] {
            let mut c = c.clone();
            c[at] = bad;
            let p = seal(&shell(), VERSION, KIND_PASS, &c);
            assert_eq!(check_pass(&p, NOW), Err(Refused::Malformed));
        }
        // An empty ID, and one with a control character.
        let mut empty = c.clone();
        empty[0] = 0;
        empty.drain(1..1 + CLAX.len());
        assert_eq!(
            check_pass(&seal(&shell(), VERSION, KIND_PASS, &empty), NOW),
            Err(Refused::Malformed)
        );
        let mut control = c.clone();
        control[1] = b'\n';
        assert_eq!(
            check_pass(&seal(&shell(), VERSION, KIND_PASS, &control), NOW),
            Err(Refused::Malformed)
        );
        // A ticket's display-name and rights flags other than 0 or 1; a
        // rights length past the bytes there, or past the limit; rights that
        // are no JSON, or no rights.
        let t = claims_bytes(&ticket());
        let named_at = 1 + "ses_1".len() + 1 + "per_1".len() + 8;
        let sealed = |t: &[u8]| check_ticket(&seal(&instance(), VERSION, KIND_TICKET, t), NOW);
        for at in [named_at, named_at + 1] {
            let mut t = t.clone();
            t[at] = 2;
            assert_eq!(sealed(&t), Err(Refused::Malformed));
        }
        let len_at = named_at + 2;
        for len in [u16::MAX, (MAX_RIGHTS_LEN + 1) as u16] {
            let mut t = t.clone();
            t[len_at..len_at + 2].copy_from_slice(&len.to_be_bytes());
            assert_eq!(sealed(&t), Err(Refused::Malformed));
        }
        for json in [
            &b"[{"[..],
            &b"[{\"type\":\"clax-nothing\"}]"[..],
            &b"{}"[..],
        ] {
            let mut bad = t[..len_at].to_vec();
            bad.extend_from_slice(&(json.len() as u16).to_be_bytes());
            bad.extend_from_slice(json);
            bad.extend_from_slice(&NOW.to_be_bytes());
            bad.extend_from_slice(&(NOW + 30 * 86_400).to_be_bytes());
            assert_eq!(sealed(&bad), Err(Refused::Malformed));
        }
    }

    #[test]
    fn a_pass_is_held_by_a_session_or_the_link_never_neither_nor_both() {
        // clax, level, generation, proved: the holder tag follows.
        let tag_at = 1 + CLAX.len() + 1 + 8 + 8;
        let session = claims_bytes(&pass());
        let link = claims_bytes(shell().sign_pass(&link_claims()).unwrap().expose());
        assert_eq!(session[tag_at], HOLDER_SESSION);
        assert_eq!(link[tag_at], HOLDER_LINK);
        assert_eq!(link.len(), tag_at + 1);
        let sealed = |c: &[u8]| check_pass(&seal(&shell(), VERSION, KIND_PASS, c), NOW);
        // Neither: no tag, or a tag of no holder.
        assert_eq!(sealed(&session[..tag_at]), Err(Refused::Malformed));
        for bad in [0, 3, 0xff] {
            let mut c = link.clone();
            c[tag_at] = bad;
            assert_eq!(sealed(&c), Err(Refused::Malformed));
            let mut c = session.clone();
            c[tag_at] = bad;
            assert_eq!(sealed(&c), Err(Refused::Malformed));
        }
        // Both: the link's tag with a session after it.
        let mut both = session.clone();
        both[tag_at] = HOLDER_LINK;
        assert_eq!(sealed(&both), Err(Refused::Malformed));
        // A session's tag with no session.
        let mut bare = link.clone();
        bare[tag_at] = HOLDER_SESSION;
        assert_eq!(sealed(&bare), Err(Refused::Malformed));
    }

    #[test]
    fn an_unknown_version_is_refused_even_signed() {
        let c = claims_bytes(&pass());
        for v in [0, 2, 0xff] {
            let p = seal(&shell(), v, KIND_PASS, &c);
            assert_eq!(check_pass(&p, NOW), Err(Refused::UnknownVersion));
        }
        let p = seal(&shell(), VERSION, 3, &c);
        assert_eq!(check_pass(&p, NOW), Err(Refused::Malformed));
    }

    #[test]
    fn a_ticket_is_never_a_pass_nor_the_reverse() {
        // Signed under one key, so only the kind tells them apart.
        let key = shell();
        let keys = [key.verifying_key()];
        let t = key.sign_ticket(&ticket_claims()).unwrap();
        let p = key.sign_pass(&pass_claims()).unwrap();
        let l = key.sign_pass(&link_claims()).unwrap();
        assert_eq!(
            verify_pass(t.expose(), &keys, CLAX, NOW),
            Err(Refused::WrongKind)
        );
        assert_eq!(
            verify_ticket(p.expose(), &keys, NOW),
            Err(Refused::WrongKind)
        );
        assert_eq!(
            verify_ticket(l.expose(), &keys, NOW),
            Err(Refused::WrongKind)
        );
    }

    #[test]
    fn a_pass_for_one_clax_is_refused_at_another() {
        let keys = [shell().verifying_key()];
        let link = shell().sign_pass(&link_claims()).unwrap();
        for p in [pass(), link.expose().to_owned()] {
            assert_eq!(
                verify_pass(&p, &keys, "01JOTHERAAAAAAAAAAAAAAAAAA", NOW),
                Err(Refused::OtherClax)
            );
            // A prefix of the clax ID is another clax.
            assert_eq!(
                verify_pass(&p, &keys, &CLAX[..CLAX.len() - 1], NOW),
                Err(Refused::OtherClax)
            );
        }
    }

    #[test]
    fn a_ticket_lives_five_minutes() {
        let t = ticket();
        assert!(check_ticket(&t, NOW + TICKET_LIFE_S).is_ok());
        assert_eq!(
            check_ticket(&t, NOW + TICKET_LIFE_S + 1),
            Err(Refused::Expired)
        );
        assert_eq!(check_ticket(&t, i64::MAX), Err(Refused::Expired));
    }

    #[test]
    fn a_time_ahead_of_the_clock_is_accepted_only_within_the_skew() {
        assert!(check_ticket(&ticket(), NOW - MAX_SKEW_S).is_ok());
        assert_eq!(
            check_ticket(&ticket(), NOW - MAX_SKEW_S - 1),
            Err(Refused::FromTheFuture)
        );
        let link = shell().sign_pass(&link_claims()).unwrap();
        for p in [pass(), link.expose().to_owned()] {
            assert!(check_pass(&p, NOW - MAX_SKEW_S).is_ok());
            assert_eq!(
                check_pass(&p, NOW - MAX_SKEW_S - 1),
                Err(Refused::FromTheFuture)
            );
            assert_eq!(check_pass(&p, i64::MIN), Err(Refused::FromTheFuture));
        }
    }

    #[test]
    fn a_ticket_of_an_expired_session_is_refused() {
        let c = TicketClaims {
            session_expires: NOW + 60,
            ..ticket_claims()
        };
        let t = instance().sign_ticket(&c).unwrap();
        assert!(check_ticket(t.expose(), NOW + 59).is_ok());
        assert_eq!(
            check_ticket(t.expose(), NOW + 60),
            Err(Refused::SessionExpired)
        );
    }

    #[test]
    fn ids_a_credential_cannot_carry_are_not_signed() {
        for bad in [
            String::new(),
            "x".repeat(MAX_ID_LEN + 1),
            "a b".into(),
            "a\nb".into(),
            "é".into(),
        ] {
            let t = TicketClaims {
                session: bad.clone(),
                ..ticket_claims()
            };
            assert_eq!(
                instance().sign_ticket(&t),
                Err(InvalidClaims { field: "session" })
            );
            let t = TicketClaims {
                person: bad.clone(),
                ..ticket_claims()
            };
            assert_eq!(
                instance().sign_ticket(&t),
                Err(InvalidClaims { field: "person" })
            );
            let p = PassClaims {
                clax: bad.clone(),
                ..pass_claims()
            };
            assert_eq!(shell().sign_pass(&p), Err(InvalidClaims { field: "clax" }));
            let p = PassClaims {
                holder: Holder::Session(SessionHolder {
                    person: bad.clone(),
                    ..session_holder()
                }),
                ..pass_claims()
            };
            assert_eq!(
                shell().sign_pass(&p),
                Err(InvalidClaims { field: "person" })
            );
            let p = PassClaims {
                holder: Holder::Session(SessionHolder {
                    session: bad,
                    ..session_holder()
                }),
                ..pass_claims()
            };
            assert_eq!(
                shell().sign_pass(&p),
                Err(InvalidClaims { field: "session" })
            );
        }
    }

    #[test]
    fn debug_shows_no_key_or_credential() {
        let key = SigningKey::from_seed(&[0x5a; 32]);
        let t = key.sign_ticket(&ticket_claims()).unwrap();
        let p = key.sign_pass(&pass_claims()).unwrap();
        assert_eq!(format!("{t:?}"), "SignedTicket(…)");
        assert_eq!(format!("{p:?}"), "SignedPass(…)");
        let id = key.verifying_key().id();
        assert_eq!(format!("{key:?}"), format!("SigningKey({id:?})"));
        assert_eq!(
            format!("{id:?}"),
            format!("KeyId({})", crate::secret::hex(id.as_bytes()))
        );
    }

    fn facts(ended: &HashSet<String>) -> AppFacts<'_> {
        AppFacts {
            generation: Some(4),
            ended_sessions: ended,
        }
    }

    #[test]
    fn a_pass_is_served_and_each_rule_refuses() {
        let none = HashSet::new();
        let link = verified_pass(link_claims());
        for p in [verified_pass(pass_claims()), link] {
            assert_eq!(serve(&p, &facts(&none), NOW), Ok(()));
            let empty = AppFacts {
                generation: None,
                ..facts(&none)
            };
            assert_eq!(serve(&p, &empty, NOW), Err(NotServed::NoGeneration));
            let newer = AppFacts {
                generation: Some(5),
                ..facts(&none)
            };
            assert_eq!(serve(&p, &newer, NOW), Err(NotServed::OldGeneration));
            let older = AppFacts {
                generation: Some(3),
                ..facts(&none)
            };
            assert_eq!(serve(&p, &older, NOW), Ok(()));
        }
    }

    #[test]
    fn a_session_s_pass_is_refused_once_its_session_ended() {
        let p = verified_pass(pass_claims());
        let ended: HashSet<String> = ["ses_0".to_owned(), "ses_1".to_owned()].into();
        assert_eq!(serve(&p, &facts(&ended), NOW), Err(NotServed::SessionEnded));
        let others: HashSet<String> = ["ses_0".to_owned(), "ses_10".to_owned()].into();
        assert_eq!(serve(&p, &facts(&others), NOW), Ok(()));
    }

    #[test]
    fn a_link_pass_has_no_session_to_end_or_expire() {
        let p = verified_pass(link_claims());
        let ended: HashSet<String> = ["ses_1".to_owned()].into();
        assert_eq!(serve(&p, &facts(&ended), NOW + HARD_LIMIT_S), Ok(()));
        assert!(p.session_pass().is_none());
    }

    #[test]
    fn a_pass_is_served_until_its_session_expires() {
        let none = HashSet::new();
        let p = verified_pass(PassClaims {
            holder: Holder::Session(SessionHolder {
                session_expires: NOW + 600,
                ..session_holder()
            }),
            ..pass_claims()
        });
        assert_eq!(serve(&p, &facts(&none), NOW + 599), Ok(()));
        assert_eq!(
            serve(&p, &facts(&none), NOW + 600),
            Err(NotServed::SessionExpired)
        );
    }

    #[test]
    fn every_pass_is_refused_past_the_hard_limit() {
        let none = HashSet::new();
        for level in [Level::View, Level::Interact, Level::Admin, Level::Owner] {
            for holder in [Holder::Session(session_holder()), Holder::Link] {
                let p = verified_pass(PassClaims {
                    level,
                    holder,
                    ..pass_claims()
                });
                assert_eq!(serve(&p, &facts(&none), NOW + HARD_LIMIT_S), Ok(()));
                assert_eq!(
                    serve(&p, &facts(&none), NOW + HARD_LIMIT_S + 1),
                    Err(NotServed::ProvedTooLongAgo)
                );
                assert_eq!(
                    serve(&p, &facts(&none), i64::MAX),
                    Err(if p.session_pass().is_some() {
                        NotServed::SessionExpired
                    } else {
                        NotServed::ProvedTooLongAgo
                    })
                );
            }
        }
    }

    #[test]
    fn serving_reports_the_first_reason_in_order() {
        let ended: HashSet<String> = ["ses_1".to_owned()].into();
        let p = verified_pass(PassClaims {
            holder: Holder::Session(SessionHolder {
                session_expires: NOW + 1,
                ..session_holder()
            }),
            ..pass_claims()
        });
        let late = NOW + HARD_LIMIT_S + 1;
        let at = |generation| AppFacts {
            generation,
            ended_sessions: &ended,
        };
        assert_eq!(serve(&p, &at(None), late), Err(NotServed::NoGeneration));
        assert_eq!(serve(&p, &at(Some(9)), late), Err(NotServed::OldGeneration));
        assert_eq!(serve(&p, &at(Some(4)), late), Err(NotServed::SessionEnded));
        let none = HashSet::new();
        assert_eq!(
            serve(&p, &facts(&none), late),
            Err(NotServed::SessionExpired)
        );
    }

    #[test]
    fn a_pass_proved_within_the_hour_renews_without_a_ticket() {
        let p = verified_pass(pass_claims());
        let s = p.session_pass().unwrap();
        let renewed = s
            .renew_without_ticket(Level::View, 9, NOW + REPROOF_S)
            .unwrap();
        assert_eq!(
            renewed,
            PassClaims {
                level: Level::View,
                generation: 9,
                ..pass_claims()
            }
        );
        assert_eq!(
            s.renew_without_ticket(Level::View, 9, NOW + REPROOF_S + 1),
            Err(RenewRefused::NeedsTicket)
        );
    }

    #[test]
    fn no_pass_renews_once_its_session_expired() {
        let p = verified_pass(PassClaims {
            holder: Holder::Session(SessionHolder {
                session_expires: NOW + 10,
                ..session_holder()
            }),
            ..pass_claims()
        });
        let s = p.session_pass().unwrap();
        assert!(s.renew_without_ticket(Level::View, 4, NOW + 9).is_ok());
        assert_eq!(
            s.renew_without_ticket(Level::View, 4, NOW + 10),
            Err(RenewRefused::SessionExpired)
        );
    }

    #[test]
    fn a_pass_proved_by_a_ticket_takes_its_session_and_issue_time() {
        let t = verify_ticket(&ticket(), &[instance().verifying_key()], NOW + 30).unwrap();
        let p = PassClaims::proved_by(&t, CLAX, Level::Admin, 11);
        assert_eq!(
            p,
            PassClaims {
                level: Level::Admin,
                generation: 11,
                ..pass_claims()
            }
        );
    }

    /// A pass carries every level, `public` (a link holder's, a guest's)
    /// among them.
    #[test]
    fn a_pass_carries_every_level() {
        for level in [
            Level::Public,
            Level::View,
            Level::Interact,
            Level::Admin,
            Level::Owner,
        ] {
            let c = PassClaims::link(CLAX, level, 4, NOW);
            assert_eq!(verified_pass(c.clone()).into_claims(), c);
        }
    }
}
