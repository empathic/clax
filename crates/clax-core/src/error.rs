//! Error type shared by every core operation.

use thiserror::Error;

#[derive(Debug, Error)]
pub enum CoreError {
    #[error("not found")]
    NotFound,
    #[error("version conflict: current version is {current}")]
    Conflict { current: u32 },
    /// An approval of an artifact's declaration that names a version or
    /// a declaration no longer current: `current` is the current version.
    #[error("the declaration to approve changed: the current version is {current}")]
    StaleVersion { current: u32 },
    /// A document write pinned to a version the document no longer has (or,
    /// with `current: None`, pinned to a document that does not exist).
    #[error("document {path} changed: current version is {current:?}")]
    DocConflict { path: String, current: Option<u64> },
    /// A document that is missing, that the caller may not read, or that the
    /// caller may not write: the three are indistinguishable by design. A
    /// missing artifact is [`CoreError::NotFound`] instead.
    #[error("document {path} not found")]
    DocNotFound { path: String },
    /// A write whose outcome depends on the content of a document the
    /// caller's reader may not see (`str_replace`): refused before
    /// anything is evaluated, naming the `authors` withheld (spec §8.3).
    #[error("document {path} is withheld until your person approves its authors")]
    DocWithheld {
        path: String,
        authors: Vec<crate::visibility::Author>,
    },
    /// A document body over `max` bytes as JSON. The HTTP routes answer it
    /// as an `invalid_argument`, as every other body problem; a script is
    /// thrown `too_large`.
    #[error("a document is at most {max} bytes as JSON")]
    DocTooLarge { max: usize },
    /// A write to an existing document without `if_version` and without `lww`.
    #[error("document {path} exists at version {current}; read it and pass if_version")]
    DocPinRequired { path: String, current: u64 },
    /// Write `op` (0-based) of a batch, addressing `path`, failed with
    /// `error`; nothing in the batch landed.
    #[error("batch write {op} ({path}): {error}")]
    InBatch {
        op: usize,
        path: String,
        error: Box<CoreError>,
    },
    #[error("{message}")]
    Invalid { code: &'static str, message: String },
    /// A publish whose `icon.svg` breaks a rule of the icon subset
    /// ([`crate::icon::problem`]).
    #[error("{0}")]
    InvalidIcon(crate::icon::IconProblem),
    /// A version refused for the packs its `clax.json` lists
    /// ([`crate::packs`]): its code, sentence and the members its error
    /// object carries (`refusals`, …).
    #[error("{}", .0.message)]
    PackRefused(Box<crate::packs::PackRefused>),
    /// An agent's reply, resolve or handoff on a thread another live agent
    /// owns (spec 2026-10-08 §12, M24): `name` is the owner's agent name
    /// (its harness when it has none).
    #[error(
        "this thread is taken by {name}; only its owner agent may reply to, resolve or hand it off"
    )]
    ThreadTaken { name: String },
    /// An agent's write as a report's claimant (reply, resolve, metadata)
    /// after its lease on the report expired or another lease superseded
    /// it (spec 2026-10-27-clax-sdk-design §7.4).
    #[error("your claim on this report has lapsed; claim it again to act on it")]
    LeaseLost,
    /// An agent's write to a report (reply, resolve, metadata) from a
    /// session that holds no lease on it: it never claimed the report, or
    /// released its claim (spec 2026-10-27-clax-sdk-design §7.4).
    #[error("claim this report before you act on it")]
    ClaimRequired,
    /// A report context that is too large, of the wrong shape or of an
    /// unknown version (spec 2026-10-29-feedback-loop-design §5.1).
    #[error("invalid report context: {0}")]
    InvalidContext(String),
    /// A diagnostics part that is too large or holds a line of the wrong
    /// shape (spec 2026-10-29-feedback-loop-design §5.2).
    #[error("invalid diagnostics: {0}")]
    InvalidDiagnostics(String),
    /// A reporter profile with a field too long or an avatar URL that is
    /// not `https:` or `http:` (spec 2026-10-29-feedback-loop-design §5.4).
    #[error("invalid reporter profile: {0}")]
    InvalidProfile(String),
    /// A verdict (verify, reopen from a fix) on a report with no fix
    /// waiting for one (spec 2026-10-29-feedback-loop-design §6.3).
    #[error("this report has no fix waiting for a verdict")]
    NotFixProposed,
    /// A claim of a report whose fix waits for a verdict, or a fix proposed
    /// on a closed report (spec 2026-10-29-feedback-loop-design §6.2).
    #[error("this report cannot be claimed or fixed now: reopen it first")]
    NotClaimable,
    /// A content-only operation (publish, fork, a git remote, a version's
    /// files) on an external artifact, whose content Clax never stores
    /// (spec 2026-10-27-clax-sdk-design §6.2).
    #[error("this is an external artifact: Clax keeps no content of it")]
    ExternalArtifact,
    /// A reporter token minted for, or used from, an origin the queue does
    /// not list or the token was not minted for (§5.3).
    #[error("this origin may not file reports to this queue")]
    WrongOrigin,
    /// A reporter token past its expiry (§5.3).
    #[error("the reporter token has expired; ask the app for a new one")]
    TokenExpired,
    /// A generic thread route's read or write of a queue's report, which is
    /// read and written through its queue's routes alone (spec
    /// 2026-10-27-clax-sdk-design §7.3).
    #[error("this thread is a queue report: use the queue routes (queue_reply, queue_resolve)")]
    QueueReport { queue_id: String },
    /// A queue that does not exist, or of which the caller is not a member:
    /// the two are indistinguishable by design.
    #[error("no such queue")]
    NotAMember,
    /// The artifact's current declaration does not include `capability`, which
    /// the request needs.
    #[error("this artifact does not declare the {capability} capability")]
    NotDeclared { capability: &'static str },
    /// A stored JSON column of `artifact_id` (and, for version columns, of
    /// version `version`) does not parse.
    #[error("corrupt {column} for artifact {artifact_id}{}", version.map(|n| format!(" version {n}")).unwrap_or_default())]
    Corrupt {
        artifact_id: String,
        column: &'static str,
        version: Option<u32>,
    },
    /// A read ran longer than the store's read limit
    /// (`clax_store::exec::READ_LIMIT` by default) and was interrupted.
    #[error("a database read ran too long and was stopped")]
    ReadTimeout,
    /// A store job panicked, or the thread that would run it stopped.
    #[error("storage task failed")]
    TaskFailed,
    /// On a store on one connection (`clax_store::Store::open_on`), a job
    /// started inside another job on the same thread (`outer` and `inner`
    /// are `read` or `write`): the connection is busy with the outer one.
    /// The pool runs a read inside a read and a write inside a read; this
    /// fails the one call instead of panicking, which on `wasm32` would
    /// abort the instance.
    #[error("a store {inner} job started inside a {outer} job on the one connection")]
    NestedJob {
        outer: &'static str,
        inner: &'static str,
    },
    /// A synchronous store method on one connection would have had to wait:
    /// for an artifact's content lock, which another task holds across an
    /// await, or for content I/O that is not ready when polled. One thread
    /// cannot wait for either, so the method fails at once; its `async`
    /// twin waits (see the `store` module's Content).
    #[error("the store is busy with {what}; retry, or await the async method")]
    WouldBlock { what: &'static str },
    /// The database's schema (`found`) is newer than this binary knows
    /// (`known`): a newer clax migrated it. Opening it would serve it under
    /// rules that predate it, so the store refuses.
    #[error(
        "this database's schema is version {found}, newer than this clax knows (version {known}); upgrade clax"
    )]
    SchemaNewer { found: u32, known: u32 },
    /// Bringing the database's schema up to date failed at schema version
    /// `at`, or the copy taken before it ([`crate::store::backup`]) could
    /// not be made. The migration that failed was rolled back: the database
    /// is left at `at`, and opening it again fails the same way, so a
    /// supervisor stops restarting on it.
    #[error("could not upgrade the database from schema version {at}: {detail}")]
    MigrationFailed { at: u32, detail: String },
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Db(#[from] rusqlite::Error),
}

impl CoreError {
    pub fn invalid(code: &'static str, message: impl Into<String>) -> Self {
        CoreError::Invalid {
            code,
            message: message.into(),
        }
    }
}

pub type Result<T> = std::result::Result<T, CoreError>;
