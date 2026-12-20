//! Each clax's own server: [`ClaxArtifactDo`], a SQLite-backed Durable
//! Object named by its artifact's ID (`CLAX_ARTIFACT_DO`,
//! `get_by_name(<artifact ID>)`), runs the same server as the instance
//! (`crate::instance::Instance::build` in its artifact role) over a database
//! of its own, and serves that artifact's site host alone
//! (`<artifact ID>.<site domain>`, which the Worker sends it). The
//! instance's store stays the system of record: [`WorkerSites`], the
//! instance's `SiteHost`, hands the object a copy of the rows its site
//! reads (`clax_http::site_host`), for every artifact, at its creation and
//! at each change, and for the artifacts made before in a pass from the
//! instance's alarm.
//!
//! # The shell object
//!
//! The clax's shell object (`crate::shell::ClaxShellDo`, named by the same
//! ID) runs the same server again, in the shell role, over a database of
//! its own beside its access store: [`WorkerSites`] sends it every copy
//! and erase it sends the artifact object, and it pulls its copy on a miss
//! as the artifact object does (Before a copy). It serves the app host's
//! requests of its clax that [`shell_route`] names (the reads of its
//! versions, files and assets; its presence, its live layers' socket, its
//! own stream) when they carry the instance's ticket for a browser's
//! session and no other credential: the Worker sends it those
//! (`crate::carries_ticket_alone`), and the instance every other. Its
//! server takes them by the ticket alone (`clax_http::shell_gate`): no
//! cookie reaches it, and a missing or bad ticket is 401. Anything else
//! it answers 404 `not_found`, as it does once its clax was deleted or
//! when the instance holds no such clax.
//!
//! # Before a copy
//!
//! An object that never took a copy builds no server over its storage and
//! writes nothing there but its app object's facts (`access_facts`, the
//! access design of 2026-12-17) and its clax's documents
//! (`crate::app_docs`): its shell object delivers the facts whether or
//! not a copy came, since rule 3 (the app object answers by the facts it
//! keeps) and rule 7 (an ended session stays refused) need them kept from
//! the first delivery, and the instance's document calls need no copy. At its first outside request (its site's health
//! aside, which says nothing of the artifact) it asks the instance once
//! for its copy ([`Host::pull_copy`], `POST /_internal/clax/pull`, below);
//! every request that comes meanwhile awaits that one call. The instance
//! sends the copy by the ordinary path, one at a time per artifact as every
//! copy is (`clax_http::site_host::pull`), so a pull never arrives after a
//! newer copy, and answers whether it held the artifact and whether a pass
//! has sent every artifact its copy; the object then serves the request
//! from its copy. When the instance holds no such artifact the object
//! keeps that refusal in memory alone, for its life, and answers that
//! request and every later one as the instance answered for an artifact it
//! does not hold (a sign-in redirect for a navigation, 401
//! `site_session_required` for anything else, its handshake's start and its
//! health), with the server over an empty database in memory
//! (`Instance::build_absent`, made at its first use), never its storage.
//! It answers so without asking at all once it knows every artifact has
//! its copy: from an answer of the instance's, or from the Worker, which
//! says so on each request (`x-clax-sync-complete`, `crate::SyncComplete`)
//! and hears it from the object's answers. An object whose artifact was
//! deleted while it held its copy (its storage erased) answers the same.
//!
//! So an anonymous caller naming site hosts of artifacts that do not exist
//! causes, before every artifact has its copy, one call to the instance per
//! such host per object life (the object's eviction forgets the refusal),
//! and one per Worker isolate, which asks where the copies stand; after,
//! none from any object, and at most one per Worker isolate that has not
//! learned it yet (its first such call, or, for one that asked before, the
//! first object's pull it routes after).
//!
//! # App host room
//!
//! The Worker sends the object its artifact's room on the app host too
//! (`GET /api/artifacts/<ID>/room`), so that the room is one hub, the
//! site's sockets and the app host's alike. The object cannot check that
//! request's credentials (a hosted session, the owner's token, a viewer
//! cookie): once it holds its copy (Before a copy), it asks the instance to
//! decide the caller, once per socket opened (`POST /_internal/clax/room`,
//! below). The instance runs the request through its own router as it
//! would have served it, refusing it as it would have; it answers an
//! admission with who the caller is (`clax_server::routes::room::RoomDecision`)
//! rather than open a socket, and the object opens the socket on its own
//! rooms for that caller, with the topics its copy declares. A socket
//! opened with a hosted session is checked again by the instance when the
//! object's server would check it (an artifact's version, a change to who
//! may read it: `POST /_internal/clax/session-reads`), never per message;
//! the instance admits that session's holder to the artifact's site as it
//! decides the socket (`clax_http::site_host::admit_room`), so a sign-out,
//! a change of the person's rights or their revocation is sent to the
//! object with that holder's rows. This socket is no socket of the clax's
//! own site and stays the instance's: it carries no pass;
//! one the object finds after it lost its server is decided again by the
//! credentials it was opened with (`POST /_internal/clax/room-again`).
//!
//! # Calls
//!
//! The object takes outside requests only for its own artifact's site host,
//! and its artifact's room on the app host: any other host is 404, as is every request once its storage was erased.
//! It answers internal calls only at the host [`CLAX_INTERNAL`], which the
//! instance's object makes and the Worker refuses from outside (it answers
//! any request for `/_internal/`, or naming that host, with 404):
//!
//! - `POST /_internal/clax/copy`: the body is a `SiteCopy` as JSON
//!   (`clax_http::site_host::take_in`): 204 once it is taken in, which
//!   calls nothing first (its room sockets check again what it changed
//!   after the answer: a check may call the instance, which awaits this
//!   answer; `clax_http::site_host`'s Who may wait on whom); 200
//!   `{"taken": n}` for a copy numbered at or below `n`, the last it took
//!   (`clax_http::site_host::SiteCopy::seq`), answered before anything of
//!   it is kept; 409 for
//!   another artifact's than the one the object holds, 400 for a body that
//!   is no copy, 500 for a copy that is not taken in. The copy carries its
//!   artifact's own visitor keys
//!   (`clax_http::site_access::VisitorKeys::of_clax`), never the owner's
//!   token nor the instance's keys: the object keeps them
//!   ([`VISITOR_KEYS_KEY`]), so a visitor cookie it mints is taken at its
//!   site alone, and serves with a token of its
//!   own ([`OWN_TOKEN_KEY`], made at its first copy, never sent anywhere),
//!   which is what its site API acts as the owner with for an owner's
//!   site session. Its site's handshake states are signed with a key the
//!   object makes and keeps alone ([`STATE_KEY_KEY`]), never one made from
//!   its visitor keys, which the instance makes too. A first copy, or one whose keys differ from those the
//!   server was built with, builds the server again over the same
//!   database.
//! - `POST /_internal/clax/access`: the body is `{artifact, messages}`,
//!   the messages of the clax's shell object
//!   (`clax_core::access::messages::ToApp`, as JSON, from
//!   `crate::shell::WorkerApps`), which the object's app object takes
//!   (`clax_core::access::app::AppObject`), its facts kept in its storage
//!   ([`ACCESS_FACTS_KEY`]) before it answers its own messages (200, a
//!   `ToShell` list). It calls nothing first, and needs no copy: the
//!   facts are the object's own, and its erase erases them, so the app
//!   object asks for the generation again (rule 3). 409 when the object
//!   holds a copy of another artifact.
//! - `POST /_internal/clax/app-data`: the body is `{artifact, op}`, an
//!   operation on the clax's documents (`clax_store::app_data::AppDataOp`,
//!   `crate::app_docs::DocsCall`), answered 200 with its
//!   `AppDataReply` (a failure is the reply's `Error`) once the documents
//!   moved here (`crate::app_docs`'s The move). It calls nothing but the
//!   documents' old object, during their move, and needs no copy. 409 when
//!   the object holds a copy of another artifact.
//! - `POST /_internal/clax/app-data-probe` `{path}`: where the documents
//!   are, read without a move (`crate::app_docs::ObjectDocs::probe`), for
//!   the instance's test route.
//! - `POST /_internal/clax/drafts`: the body is a `DraftsCopy` as
//!   `DraftsCopy::encode` makes it (`clax_http::site_host::push_drafts`):
//!   its artifact's live drafts whole, or what changed of them (an agent's
//!   new revision, an agent's end): a server that is built holds them in
//!   memory, a whole set in place of those it held (none when the list is
//!   empty), at most `clax_core::drafts::MAX_HELD_COPY_BYTES` of files
//!   (a draft past it is known by its token alone, and its requests are
//!   handed to the instance), and serves its drafts' files from them; one
//!   not built holds nothing (it asks for them at its first draft
//!   request). 204; 409 for another artifact's; 400 for a body that is
//!   none. A draft is never written to its storage: it lives
//!   until it is revised or ends at the instance (a send replaces or
//!   removes it), goes idle (`clax_core::drafts::DRAFT_IDLE_SECS` after
//!   its revision, by the object's own clock), or the server is built
//!   again or the object evicted.
//! - `POST /_internal/clax/erase` `{artifact}`: deletes everything the
//!   object keeps (`deleteAll`), for an artifact that was deleted, but that
//!   it was erased, so it stays erased after an eviction; its documents'
//!   old object is erased first while they had not moved, and a failure
//!   there answers 500 with nothing deleted. From then on it answers
//!   an erase 200, a copy 410 (which the instance takes as sent: the
//!   artifact is gone), and any other internal call 404.
//!
//! # Calls to the instance
//!
//! A clax's object calls the instance's object at
//! `crate::INSTANCE_INTERNAL`, under [`FROM_CLAX_PREFIX`], naming the
//! artifact it holds and nothing else (`clax_http::clax_link`, whose
//! module docs state what the instance trusts of them):
//!
//! - `POST /_internal/clax/docs` `{artifact, changes}`: after a site
//!   request whose page changed its documents, or a request that wrote its
//!   threads at the shell object, the document changes and thread events
//!   its own bus carried (`clax_http::clax_link::DocsHeard`), kept in the outbox before
//!   the answer leaves and sent once it has left, so the page's answer never
//!   waits for the instance nor fails with it; one send runs at a time, and
//!   the changes of the requests that come meanwhile go together in the
//!   next. The instance publishes them and makes up its audit copies of
//!   them (204).
//! - `POST /_internal/clax/views` `{artifact, batches}`: from its alarm,
//!   its page views' sums due, as named batches
//!   (`clax_http::analytics::view_batches`), at most
//!   `clax_http::clax_link::VIEW_BATCHES_PER_CALL` a call; the instance
//!   takes each well-formed one in once and names those it refused
//!   (`{taken, refused}`), which the object drops, logged.
//! - `POST /_internal/clax/engaged` `{artifact, changes}` (the shell
//!   object): its people's engagement on its page, each time it changed
//!   and once per `clax_http::engagement::RENEW` while it holds, never per
//!   presence report (`clax_http::engagement`), for the instance's
//!   suggestion of where to ask; a change that fails waits in memory for
//!   the next call (204).
//! - `<method> /_internal/clax/site/<site path>`: a site request it cannot
//!   answer from its copy, an asset uploaded or deleted, a draft's file or
//!   a holder's read of its artifact through the page runtime (a world
//!   visitor's is its own) (`clax_http::clax_link::handed`), with the
//!   request's headers and body,
//!   but its `Authorization` and the Worker's own `x-clax-` headers, and
//!   three of its own (`x-clax-handed-artifact`, `x-clax-handed-host`,
//!   `x-clax-handed-caller`: the caller its site's access check found);
//!   the instance answers it as its own site host would
//!   (`clax_server::routes::site::serve_handed`) and sends the clax its
//!   copy again before it answers, so the page's next request sees what
//!   it changed (unless a send of that clax's copy is in flight then: the
//!   request that sends it sends this change too, before it answers).
//! - `POST /_internal/clax/drafts-pull` `{artifact}`: once per server, at
//!   its first draft request unless the instance sent its drafts before:
//!   the instance sends them (`POST /_internal/clax/drafts`, above), then
//!   answers 204.
//! - `POST /_internal/clax/pull` `{artifact}`: from an object that holds
//!   no copy (Before a copy, above): the instance sends the copy, then
//!   answers `{found, complete}` (`clax_http::site_host::Pulled`).
//! - `POST /_internal/clax/room`, with an app host's room request's own
//!   headers and two of its own (`x-clax-handed-host`,
//!   `x-clax-handed-path`): the caller decided (App host room, above), or
//!   the refusal; `POST /_internal/clax/room-again` `{artifact, peer,
//!   creds}`: the same by a socket's kept credentials, or 404;
//!   `POST /_internal/clax/session-reads` `{session, artifact}`:
//!   `{reads}`.
//!
//! Each call is bounded ([`INSTANCE_CALL_TIMEOUT`]). The instance answers
//! each before it flushes what else is due (that flush runs after the
//! answer and never waits for another send of an artifact,
//! `clax_http::site_host::SiteSync::flush_for_clax`); a handed request's
//! own artifact's copy is sent before the answer
//! (`clax_http::site_host::SiteSync::flush_one`).
//!
//! These handed requests and the pulls are the only site requests that
//! reach the instance as requests; a document write tells it once, after the
//! request's answer left (writes that come while a send runs go together),
//! and page views reach it in batches from the alarm, never per view. What a call to the instance fails to deliver waits in the
//! object's storage (`outbox`, `clax_http::clax_link::ClaxOutbox`) and is
//! sent again by its next request's or its alarm's call (the alarm comes
//! soon while anything waits, later after each failure in a row, up to
//! `clax_http::clax_link::RETRY_MAX`); the page's own request never fails
//! for it. A batch of views sent again is taken in once.
//!
//! With `CLAX_TEST_ROUTES` = `1`, `GET /_worker/clax-storage[?needle=…]`
//! on its site host answers what the object keeps, read without a write
//! or a server: `{tables, built, holds, copy_taken, copy_stored, alarm}`,
//! its storage's tables, whether it built its server, whether its storage
//! as a whole (every value of every table, one after another, as one
//! string of bytes) holds `needle`, the last copy's number its storage
//! keeps (`COPY_TAKEN_KEY`) and the one its built server's store recorded
//! (each `null` when there is none), and whether its alarm is set;
//! `POST /_worker/clax-forget` there makes the object forget its
//! copy, its storage deleted, as an object made before any copy was sent
//! holds none (its documents and their move's mark are kept); `POST /_worker/clax-forget-access` there makes its app
//! object forget its facts, as one that never asked its shell object;
//! `POST /_worker/clax-alarm` there runs its alarm now; and `POST
//! /_worker/clax-renewals` there, its body `answered`, `unanswered` or
//! `refused`, sets how its server's renewals reach its shell object (as
//! that object answers them, not at all, or each refused), and `GET` there
//! answers `{held, held_sockets}`, how many it held back or refused and
//! how many of its room sockets are held for a renewal.
//!
//! In its artifact role the server runs no ClaxBot driver, no price catalog
//! refresh, no quickstart seeding, no session reaper or grant sweep and no
//! git remotes, and its alarm covers only what its own state needs
//! (`AppState::next_sweep_in`, read from memory) and what waits for the
//! instance: a plain `GET` makes no storage write, reads nothing beyond
//! what its route reads, and calls nothing.

use clax_core::{ArtifactId, CoreError};
use clax_http::clax_link::ClaxOutbox;
use clax_http::site_host::{SiteCopy, SiteHost};
use std::rc::Rc;
use worker::{DurableObject, Env, Request, Response, Result, State, durable_object};

use crate::instance::{Host, Instance, Role};

/// The Durable Object binding of the claxen's own servers (`wrangler.jsonc`).
pub const CLAX_BINDING: &str = "CLAX_ARTIFACT_DO";
/// The host of calls to a clax's object (see the module docs).
pub const CLAX_INTERNAL: &str = "clax.internal";
/// The path of a copy.
const COPY_PATH: &str = "/_internal/clax/copy";
/// The path of an erase.
pub(crate) const ERASE_PATH: &str = "/_internal/clax/erase";
/// The path of an operation on the clax's documents
/// (`crate::app_docs::AppDocs`).
pub(crate) const DOCS_CALL_PATH: &str = "/_internal/clax/app-data";
/// The path of the test route's read of where the clax's documents are.
pub(crate) const DOCS_PROBE_PATH: &str = "/_internal/clax/app-data-probe";
/// The object's storage key of where its documents' move stands.
const DOCS_MOVED_KEY: &str = crate::app_docs::DOCS_MOVED_KEY;
/// The path of a relay of the instance's events (the shell object's).
const RELAY_PATH: &str = "/_internal/clax/relay";
/// The path of the instance's question whether a claim may write (the
/// shell object's, which holds the live seats).
const MAY_WRITE_PATH: &str = "/_internal/clax/may-write";
/// The path of the instance's question for the shell object's live view
/// of its clax (`clax_http::site_host::LiveView`).
const LIVE_VIEW_PATH: &str = "/_internal/clax/live-view";

/// The instance's question for the live view ([`LIVE_VIEW_PATH`]).
#[derive(serde::Serialize, serde::Deserialize)]
struct LiveViewAsk {
    artifact: String,
    #[serde(default)]
    spectator: Option<String>,
}

/// The instance's question whether `claim` may write on the shell
/// object's clax ([`MAY_WRITE_PATH`]).
#[derive(serde::Serialize, serde::Deserialize)]
struct MayWrite {
    artifact: String,
    claim: clax_core::seats::Claim,
}
/// The path of the shell object's messages to the app object.
pub(crate) const ACCESS_PATH: &str = "/_internal/clax/access";
/// A shell object's messages to its app object (see the module docs).
#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) struct AccessCall {
    pub(crate) artifact: String,
    pub(crate) messages: Vec<clax_core::access::messages::ToApp>,
}

/// A clax's object's app object facts, kept in its own key-value rows
/// ([`ACCESS_FACTS_KEY`]): read without writing while it keeps none.
struct KvFacts(worker::send::SendWrapper<worker::SqlStorage>);

impl clax_http::app_access::FactsStore for KvFacts {
    fn load(&self, _aid: &clax_core::ArtifactId) -> clax_core::access::app::StoredFacts {
        crate::instance::kv_peek(&self.0.0, ACCESS_FACTS_KEY)
            .ok()
            .flatten()
            .and_then(|j| serde_json::from_str(&j).ok())
            .unwrap_or_default()
    }

    fn keep(
        &self,
        _aid: &clax_core::ArtifactId,
        facts: &clax_core::access::app::StoredFacts,
    ) -> clax_core::Result<()> {
        let json = serde_json::to_string(facts)
            .map_err(|e| clax_core::CoreError::invalid("facts", e.to_string()))?;
        crate::instance::kv_put(&self.0.0, ACCESS_FACTS_KEY, &json)
            .map_err(|e| clax_core::CoreError::invalid("storage", e.to_string()))
    }

    fn erase(&self, _aid: &clax_core::ArtifactId) -> clax_core::Result<()> {
        // The object's own erase deletes all its storage; this, its app
        // object's facts alone.
        crate::instance::kv_delete(&self.0.0, ACCESS_FACTS_KEY)
            .map_err(|e| clax_core::CoreError::invalid("storage", e.to_string()))
    }
}

/// The app object of the clax whose object is on `state`
/// ([`clax_http::app_access::AppSites`] over [`KvFacts`]).
pub(crate) fn object_apps(
    state: &worker::State,
) -> std::sync::Arc<clax_http::app_access::AppSites> {
    let facts = KvFacts(worker::send::SendWrapper(state.storage().sql()));
    let now: clax_http::app_access::Now =
        std::sync::Arc::new(|| (worker::Date::now().as_millis() / 1000) as i64);
    std::sync::Arc::new(clax_http::app_access::AppSites::new(
        std::sync::Arc::new(facts),
        now,
    ))
}
/// The object's storage key of its app object's facts
/// (`clax_core::access::app::StoredFacts`, as JSON).
pub(crate) const ACCESS_FACTS_KEY: &str = "access_facts";
/// The path of an artifact's live drafts sent to its object.
const DRAFTS_PATH: &str = "/_internal/clax/drafts";
/// The clax's documents in the object on `state` (`crate::app_docs`): the
/// file `docs-<object ID>.db` in its storage, moved there from its old
/// object (`crate::app_data`).
pub(crate) fn object_docs(state: &worker::State, env: &Env) -> crate::app_docs::ObjectDocs {
    crate::app_docs::ObjectDocs::new(
        format!("docs-{}.db", state.id()),
        crate::app_data::do_pages(state),
        crate::app_data::kv_mark(state, DOCS_MOVED_KEY),
        Box::new(crate::app_data::WorkerOldDocs::new(env.clone())),
    )
}

/// The object's storage key of the keys the instance's site visitors are
/// known by (`clax_http::site_access::VisitorKeys`, as JSON).
pub(crate) const VISITOR_KEYS_KEY: &str = "visitor_keys";
/// The object's storage key of the token its own server serves with: made
/// by the object at its first copy, never the owner's, never sent.
pub(crate) const OWN_TOKEN_KEY: &str = "own_token";
/// The object's storage key of the key its site's handshake states are
/// signed with (`clax_http::state::AppState::site_state_key`, 64 hex
/// digits): made by the object when it first builds a server, kept in its
/// storage alone and never sent, so no other server, the instance
/// included, makes or takes its states. An erase removes it; the next
/// server builds with a new one, and a state made before is refused (the
/// browser signs in again).
pub(crate) const STATE_KEY_KEY: &str = "state_key";
/// The object's storage key of the sequence of the last copy it took
/// (`Host::copy_taken`).
pub(crate) const COPY_TAKEN_KEY: &str = "copy_taken";
/// The object's storage key of its artifact's ID.
pub(crate) const ARTIFACT_KEY: &str = "artifact";
/// The object's storage key that it was erased, the one thing an erase
/// keeps.
pub(crate) const ERASED_KEY: &str = "erased";
/// Why an object has no server: it holds no copy.
pub(crate) const NO_COPY: &str = "no copy";
/// The site's health, which answers without a copy.
const HEALTH_PATH: &str = "/_clax/healthz";
/// The test route that makes the object forget its copy (see the module
/// docs).
const FORGET_PATH: &str = "/_worker/clax-forget";
/// The test route that runs the object's alarm now (see the module docs).
const ALARM_PATH: &str = "/_worker/clax-alarm";
/// The test route that gates the object's renewals (see the module docs).
const RENEWALS_PATH: &str = "/_worker/clax-renewals";
/// The test route that makes the object's app object forget its facts
/// (see the module docs).
const FORGET_ACCESS_PATH: &str = "/_worker/clax-forget-access";
/// The header the Worker sets, in place of the `Authorization` that
/// carried it, on a site request that presented the instance owner's token
/// (`crate::SyncComplete`): the object never sees that token.
pub(crate) const OWNER_HEADER: &str = "x-clax-owner";

/// `req`, a site request, as the owner's when the Worker marked it so
/// ([`OWNER_HEADER`]): it carries `token`, the token the server it goes to
/// serves with, as the instance's site host was presented the instance's,
/// and so is answered as that one was. The mark goes either way.
pub(crate) fn as_owner(req: &mut axum::http::Request<axum::body::Body>, token: &str) {
    let h = req.headers_mut();
    let owner = h.remove(OWNER_HEADER).is_some_and(|v| v == "1");
    if owner && let Ok(v) = axum::http::HeaderValue::from_str(&format!("Bearer {token}")) {
        h.insert(axum::http::header::AUTHORIZATION, v);
    }
}

/// `req`, a site request, with what the Worker told of its visitor cookie
/// ([`clax_http::clax_visitors::TOLD_HEADER`], which the Worker alone sets)
/// taken from its header into the request's extensions, where the site's
/// access check reads it. The header goes either way.
pub(crate) fn told_visitor(req: &mut axum::http::Request<axum::body::Body>) {
    let told = req
        .headers_mut()
        .remove(clax_http::clax_visitors::TOLD_HEADER)
        .and_then(|v| {
            v.to_str()
                .ok()
                .and_then(clax_http::clax_visitors::Told::parse)
        });
    if let Some(t) = told {
        req.extensions_mut().insert(t);
    }
}

/// The header the Worker sets on each request it sends a clax's object,
/// and the object on its answers, when every artifact has its copy
/// (`crate::SyncComplete`); the Worker removes any a request came with.
pub(crate) const SYNC_COMPLETE_HEADER: &str = "x-clax-sync-complete";

/// The instance's answer to an object asking for its copy
/// ([`Host::pull_copy`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Pull {
    /// Its copy was sent; whether every artifact has its copy.
    Found { complete: bool },
    /// The instance holds no such artifact; whether every artifact has
    /// its copy.
    Missing { complete: bool },
    /// The call failed: nothing is known.
    Failed,
}

/// The one call for a copy in flight ([`Host::pull_copy`]).
pub(crate) type Pulling =
    futures_util::future::Shared<futures_util::future::LocalBoxFuture<'static, Pull>>;

/// The longest a clax's object waits for the instance to answer one of its
/// calls (the module docs' Calls to the instance): then the call has
/// failed, as one to an unreachable instance does. The instance answers
/// each before it flushes what else is due, so the most it waits on other
/// objects before answering is one send of the caller's own artifact: a
/// pull, a room admission or a handed request's copy waits at most
/// `clax_http::site_host::SEND_TIMEOUT` (10 s) for its app data's move,
/// `clax_http::site_host::HOLD_TIMEOUT` (20 s) for another send of it,
/// then `SEND_TIMEOUT` again for its own: 40 s, and this leaves 20 s for
/// the call's own work.
pub(crate) const INSTANCE_CALL_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);

/// `call` to the instance, failed when it has not ended within
/// [`INSTANCE_CALL_TIMEOUT`].
async fn bounded<T>(what: &str, call: impl std::future::Future<Output = Result<T>>) -> Result<T> {
    match clax_rt::time::timeout(INSTANCE_CALL_TIMEOUT, call).await {
        Ok(out) => out,
        Err(_) => Err(worker::Error::RustError(format!(
            "{what}: the instance did not answer within {} s",
            INSTANCE_CALL_TIMEOUT.as_secs()
        ))),
    }
}

/// Asks the instance for artifact `aid`'s copy ([`PULL_PATH`]).
async fn pull_from_instance(env: &Env, aid: &str) -> Pull {
    let body = serde_json::json!({ "artifact": aid }).to_string();
    let asked = async {
        let mut init = worker::RequestInit::new();
        init.with_method(worker::Method::Post)
            .with_body(Some(wasm_bindgen::JsValue::from_str(&body)));
        let req = Request::new_with_init(
            &format!("http://{}{PULL_PATH}", crate::INSTANCE_INTERNAL),
            &init,
        )?;
        let mut res = crate::instance_stub(env)?.fetch_with_request(req).await?;
        if res.status_code() != 200 {
            return Err(worker::Error::RustError(format!(
                "the instance answered {}",
                res.status_code()
            )));
        }
        res.json::<clax_http::site_host::Pulled>().await
    };
    match bounded("a pull", asked).await {
        Ok(p) if p.found => Pull::Found {
            complete: p.complete,
        },
        Ok(p) => Pull::Missing {
            complete: p.complete,
        },
        Err(e) => {
            worker::console_warn!("{aid}'s copy was not asked for: {e}");
            Pull::Failed
        }
    }
}

/// The headers of an app host's room request the instance decides by
/// ([`decide_room`]): its own, but for those of the WebSocket's upgrade,
/// which this call is not, and the internal ones.
fn decided_by(h: &worker::Headers) -> Result<worker::Headers> {
    let out = worker::Headers::new();
    for (k, v) in h.entries() {
        let skip = matches!(k.as_str(), "upgrade" | "connection" | "host")
            || k.starts_with("sec-websocket-")
            || k.starts_with("x-clax-");
        if !skip {
            out.append(&k, &v)?;
        }
    }
    Ok(out)
}

/// Asks the instance who `req`, an app host's room request to `host`,
/// speaks for ([`ROOM_PATH`]): its answer, `200` with a
/// `clax_server::routes::room::RoomDecision`, or the refusal it gives such
/// a request.
async fn decide_room(env: &Env, req: &Request, url: &worker::Url, host: &str) -> Result<Response> {
    let headers = decided_by(req.headers())?;
    headers.set(HANDED_HOST, host)?;
    let pq = match url.query() {
        Some(q) => format!("{}?{q}", url.path()),
        None => url.path().to_string(),
    };
    headers.set(HANDED_PATH, &pq)?;
    let mut init = worker::RequestInit::new();
    init.with_method(worker::Method::Post).with_headers(headers);
    let call = Request::new_with_init(
        &format!("http://{}{ROOM_PATH}", crate::INSTANCE_INTERNAL),
        &init,
    )?;
    let stub = crate::instance_stub(env)?;
    bounded("a room decision", stub.fetch_with_request(call)).await
}

/// Asks the instance who a room socket the object held before it lost
/// its server speaks for now ([`ROOM_AGAIN_PATH`]): `None` when it may no
/// longer open, or the instance did not answer.
pub(crate) async fn room_again(
    env: &Env,
    aid: &str,
    peer: &str,
    creds: &clax_http::identity::SocketCredentials,
) -> Option<clax_server::routes::room::RoomDecision> {
    let body = serde_json::json!({"artifact": aid, "peer": peer, "creds": creds}).to_string();
    let mut init = worker::RequestInit::new();
    init.with_method(worker::Method::Post)
        .with_body(Some(wasm_bindgen::JsValue::from_str(&body)));
    let call = Request::new_with_init(
        &format!("http://{}{ROOM_AGAIN_PATH}", crate::INSTANCE_INTERNAL),
        &init,
    )
    .ok()?;
    let stub = crate::instance_stub(env).ok()?;
    let asked = async {
        let mut res = stub.fetch_with_request(call).await?;
        if res.status_code() != 200 {
            return Ok(None);
        }
        Ok(res.json().await.ok())
    };
    bounded("a room decided again", asked).await.ok().flatten()
}

/// 502 `instance_unreachable`: the instance did not answer a call this
/// request needed.
fn instance_unreachable() -> Result<Response> {
    use axum::response::IntoResponse;
    Response::try_from(
        clax_http::error::ApiError::new(
            axum::http::StatusCode::BAD_GATEWAY,
            "instance_unreachable",
            "the instance did not answer; try again shortly",
        )
        .into_response(),
    )
}
/// The test route of what the object keeps (see the module docs).
const STORAGE_PATH: &str = "/_worker/clax-storage";
/// One clax's own server (see the module docs).
#[durable_object]
pub struct ClaxArtifactDo {
    host: Host,
}

impl DurableObject for ClaxArtifactDo {
    fn new(state: State, env: Env) -> Self {
        ClaxArtifactDo {
            host: Host::new(Role::Artifact, state, env),
        }
    }

    async fn fetch(&self, req: Request) -> Result<Response> {
        self.host.fetch(req).await
    }

    async fn websocket_message(
        &self,
        ws: worker::WebSocket,
        message: worker::WebSocketIncomingMessage,
    ) -> Result<()> {
        self.host.websocket_message(ws, message).await
    }

    async fn websocket_close(
        &self,
        ws: worker::WebSocket,
        code: usize,
        reason: String,
        clean: bool,
    ) -> Result<()> {
        self.host.websocket_close(ws, code, reason, clean).await
    }

    async fn websocket_error(&self, ws: worker::WebSocket, error: worker::Error) -> Result<()> {
        self.host.websocket_error(ws, error).await
    }

    async fn alarm(&self) -> Result<Response> {
        self.host.alarm().await
    }
}

impl Host {
    /// A request to a clax's object (see the module docs).
    pub(crate) async fn serve_clax(&self, mut req: Request) -> Result<Response> {
        let url = req.url()?;
        if url.host_str() == Some(CLAX_INTERNAL) {
            if req.method() != worker::Method::Post {
                return Response::error("Not found", 404);
            }
            if self.erased.get() {
                return match erased_status(url.path()) {
                    200 => Response::ok("erased"),
                    status => Response::error("erased", status),
                };
            }
            return match url.path() {
                COPY_PATH => {
                    let copy: SiteCopy = match req.json().await {
                        Ok(c) => c,
                        Err(e) => return Response::error(format!("{e}"), 400),
                    };
                    self.take_copy(copy).await
                }
                ERASE_PATH => {
                    let text = req.text().await.unwrap_or_default();
                    let named = serde_json::from_str::<serde_json::Value>(&text)
                        .ok()
                        .and_then(|v| v["artifact"].as_str().map(str::to_string));
                    self.erase(named).await
                }
                DOCS_CALL_PATH => {
                    let text = req.text().await?;
                    let call: crate::app_docs::DocsCall = match serde_json::from_str(&text) {
                        Ok(c) => c,
                        Err(e) => return Response::error(format!("{e}"), 400),
                    };
                    self.docs_call(call).await
                }
                DOCS_PROBE_PATH => {
                    let v: serde_json::Value = match req.json().await {
                        Ok(v) => v,
                        Err(e) => return Response::error(format!("{e}"), 400),
                    };
                    self.docs_probe(&v)
                }
                LIVE_VIEW_PATH if self.role == Role::Shell => {
                    let ask: LiveViewAsk = match req.json().await {
                        Ok(a) => a,
                        Err(e) => return Response::error(format!("{e}"), 400),
                    };
                    let Some(inst) = self.held_server(&ask.artifact) else {
                        return Response::error("no copy", 404);
                    };
                    self.revive(&inst).await;
                    let view = clax_http::site_host::live_view_here(
                        &inst.app,
                        &ask.artifact,
                        ask.spectator.as_deref(),
                    );
                    self.schedule(&inst).await;
                    Response::from_json(&view)
                }
                MAY_WRITE_PATH if self.role == Role::Shell => {
                    let ask: MayWrite = match req.json().await {
                        Ok(a) => a,
                        Err(e) => return Response::error(format!("{e}"), 400),
                    };
                    let Some(inst) = self.held_server(&ask.artifact) else {
                        return Response::error("no copy", 404);
                    };
                    self.revive(&inst).await;
                    let may = inst.app.seats.may_write(&ask.artifact, &ask.claim);
                    self.schedule(&inst).await;
                    Response::from_json(&serde_json::json!({ "may": may }))
                }
                RELAY_PATH if self.role == Role::Shell => {
                    let batch: clax_realtime::relay::RelayBatch = match req.json().await {
                        Ok(b) => b,
                        Err(e) => return Response::error(format!("{e}"), 400),
                    };
                    self.take_relay(batch).await
                }
                ACCESS_PATH => {
                    // By serde_json: a u64 past 2^53 keeps every digit.
                    let text = req.text().await?;
                    let call: AccessCall = match serde_json::from_str(&text) {
                        Ok(m) => m,
                        Err(e) => return Response::error(format!("{e}"), 400),
                    };
                    self.take_access(call)
                }
                DRAFTS_PATH => {
                    let bytes = req.bytes().await?;
                    match clax_http::site_host::DraftsCopy::decode(&bytes) {
                        Ok(c) => self.take_drafts(c),
                        Err(e) => Response::error(format!("{e}"), 400),
                    }
                }
                _ => Response::error("Not found", 404),
            };
        }
        let test_routes = crate::instance::var(&self.env, "CLAX_TEST_ROUTES") == "1";
        if test_routes && url.path() == STORAGE_PATH {
            return self.storage_probe(&url).await;
        }
        if test_routes && url.path() == FORGET_PATH && req.method() == worker::Method::Post {
            return self.forget_copy().await;
        }
        if test_routes && url.path() == ALARM_PATH && req.method() == worker::Method::Post {
            return self.alarm().await;
        }
        if test_routes && url.path() == RENEWALS_PATH {
            let held = self.artifact.borrow().clone();
            let Some(aid) = held else {
                return Response::error("no artifact held", 404);
            };
            if req.method() == worker::Method::Post {
                let mode = match req.text().await?.trim() {
                    "answered" => crate::shell::Renewals::Answered,
                    "unanswered" => crate::shell::Renewals::Unanswered,
                    "refused" => crate::shell::Renewals::Refused,
                    other => return Response::error(format!("no such gate: {other}"), 400),
                };
                crate::shell::set_renewals(&aid, mode);
            }
            let sockets = self.instance().map_or(0, |i| i.held_count());
            return Response::from_json(&serde_json::json!({
                "held": crate::shell::renewals_held(&aid),
                "held_sockets": sockets,
            }));
        }
        if test_routes && url.path() == FORGET_ACCESS_PATH && req.method() == worker::Method::Post {
            let held = self.artifact.borrow().clone();
            let Some(aid) = held.and_then(|a| clax_core::ArtifactId::parse(&a).ok()) else {
                return Response::error("no artifact held", 404);
            };
            return match self.apps.erase(&aid) {
                Ok(()) => Response::ok("forgotten"),
                Err(e) => Response::error(format!("{e}"), 500),
            };
        }
        // The Worker alone sets it (`crate::SyncComplete`).
        if req.headers().get(SYNC_COMPLETE_HEADER)?.as_deref() == Some("1") {
            self.sync_complete.set(true);
        }
        let host = req.headers().get("host")?.unwrap_or_default();
        let sites = match crate::instance::site_hosts(&self.env) {
            Ok(s) => s.unwrap_or_else(clax_http::host::SiteHosts::local),
            Err(e) => return Response::error(format!("the clax could not start: {e}"), 500),
        };
        if self.role == Role::Shell {
            return self
                .serve_shell(req, &url, sites.target(&host).is_some())
                .await;
        }
        let Some(target) = sites.target(&host).map(|t| t.artifact) else {
            // The app host's room of its artifact (see the module docs).
            return match crate::app_room(url.path()) {
                Some(aid) => self.serve_app_room(req, &url, &host, aid).await,
                None => Response::error("Not found", 404),
            };
        };
        if self.erased.get() {
            return self.serve_absent(req).await;
        }
        if self.artifact.borrow().is_none() {
            // Its health says nothing of its artifact: never asked for.
            let ask = url.path() != HEALTH_PATH && !self.refused.get() && !self.sync_complete.get();
            if ask && self.pull_copy(&target).await == Pull::Failed {
                return instance_unreachable();
            }
            if self.artifact.borrow().is_none() {
                return self.serve_absent(req).await;
            }
        }
        // Outside requests: its own artifact's site host alone.
        if self.artifact.borrow().as_deref() != Some(target.as_str()) {
            return Response::error("Not found", 404);
        }
        self.serve_site(req).await
    }

    /// An outside request to a clax's shell object (see the module docs'
    /// The shell object): a shell route of its own clax on the app host
    /// ([`shell_route`]), its copy pulled on a miss as the artifact
    /// object's is; anything else, a site host's request among them, is
    /// 404 `not_found`. Its server takes the request by its ticket alone
    /// (`clax_http::shell_gate`).
    async fn serve_shell(
        &self,
        req: Request,
        url: &worker::Url,
        on_site: bool,
    ) -> Result<Response> {
        let Some(aid) =
            shell_route(&req.method(), url.path()).and_then(|a| ArtifactId::parse(a).ok())
        else {
            return not_found();
        };
        if on_site || self.erased.get() {
            return not_found();
        }
        if self.artifact.borrow().is_none() {
            let ask = !self.refused.get() && !self.sync_complete.get();
            if ask && self.pull_copy(&aid).await == Pull::Failed {
                return instance_unreachable();
            }
            if self.artifact.borrow().is_none() {
                return not_found();
            }
        }
        if self.artifact.borrow().as_deref() != Some(aid.as_str()) {
            return not_found();
        }
        self.serve_site(req).await
    }

    /// The server over the object's copy, when it holds `aid`'s.
    fn held_server(&self, aid: &str) -> Option<Rc<Instance>> {
        let held = self.artifact.borrow().clone();
        held.filter(|a| a == aid).and_then(|_| self.instance().ok())
    }

    /// Takes `batch`, the instance's events of the shell object's clax, in
    /// (see the module docs' Calls): its sockets revived first, so a
    /// stream reopened after a wake has its `ready` before them. 404 for
    /// an object that holds no copy (no stream of it exists).
    async fn take_relay(&self, batch: clax_realtime::relay::RelayBatch) -> Result<Response> {
        let Some(aid) = self.artifact.borrow().clone() else {
            return Response::error("no copy", 404);
        };
        let Ok(inst) = self.instance() else {
            return Response::error("no copy", 404);
        };
        self.revive(&inst).await;
        let taken = {
            let mut order = inst.relayed.borrow_mut();
            clax_http::site_host::relay_in(&inst.app, &mut order, &aid, batch)
        };
        inst.settle().await;
        self.schedule(&inst).await;
        match taken {
            Ok(()) => Ok(Response::empty()?.with_status(204)),
            Err(e) => Response::error(format!("{e}"), 400),
        }
    }

    /// Asks the instance once for its copy, for artifact `aid` (see the
    /// module docs' Before a copy): a request that comes while the call is
    /// in flight awaits the same call. The copy itself arrives by the
    /// ordinary path ([`COPY_PATH`]) before the instance answers.
    async fn pull_copy(&self, aid: &ArtifactId) -> Pull {
        let call = self.pulling.borrow().clone();
        let call = match call {
            Some(c) => c,
            None => {
                let (env, aid) = (self.env.clone(), aid.as_str().to_string());
                let c: Pulling = futures_util::FutureExt::shared(Box::pin(async move {
                    pull_from_instance(&env, &aid).await
                })
                    as futures_util::future::LocalBoxFuture<'static, Pull>);
                *self.pulling.borrow_mut() = Some(c.clone());
                c
            }
        };
        let out = call.clone().await;
        // Only the call this request awaited is let go: a newer one, made
        // after it ended, stays for those that await it.
        let ours = self
            .pulling
            .borrow()
            .as_ref()
            .is_some_and(|c| futures_util::future::Shared::ptr_eq(c, &call));
        if ours {
            *self.pulling.borrow_mut() = None;
        }
        match out {
            Pull::Found { complete } => {
                self.sync_complete.set(complete || self.sync_complete.get())
            }
            Pull::Missing { complete } => {
                self.refused.set(true);
                self.sync_complete.set(complete || self.sync_complete.get());
            }
            Pull::Failed => {}
        }
        out
    }

    /// `GET /api/artifacts/<aid>/room` on the app host, which the Worker
    /// sends here (see the module docs' App host room): the copy asked for
    /// when the object holds none, then the caller decided by the instance
    /// ([`ROOM_PATH`]), whose refusal is the answer as it gave it; the
    /// socket opened on this object's own rooms for whoever it decided.
    async fn serve_app_room(
        &self,
        req: Request,
        url: &worker::Url,
        host: &str,
        aid: ArtifactId,
    ) -> Result<Response> {
        if self.erased.get() {
            return Response::error("Not found", 404);
        }
        let held = self.artifact.borrow().clone();
        if held.as_deref().is_some_and(|a| a != aid.as_str()) {
            return Response::error("Not found", 404);
        }
        // A room is opened on the object's own copy alone: one that holds
        // none asks for it first, whatever it knows of the others' copies.
        if held.is_none() && self.pull_copy(&aid).await == Pull::Failed {
            return instance_unreachable();
        }
        let mut res = match decide_room(&self.env, &req, url, host).await {
            Ok(r) => r,
            Err(e) => {
                worker::console_warn!("{aid}'s room caller was not decided: {e}");
                return instance_unreachable();
            }
        };
        if res.status_code() != 200 {
            return Ok(res);
        }
        let decision: clax_server::routes::room::RoomDecision = res.json().await?;
        // Admitted while the object holds no copy (it came after the pull,
        // or the pull found none): asked for again, and never opened on
        // the server over an empty database.
        if self.artifact.borrow().is_none() && self.pull_copy(&aid).await == Pull::Failed {
            return instance_unreachable();
        }
        if self.artifact.borrow().as_deref() != Some(aid.as_str()) {
            return Response::error("Not found", 404);
        }
        let inst = self.instance().map_err(worker::Error::RustError)?;
        self.open_decided_room(&inst, aid.as_str(), decision, true)
            .await
    }

    /// The server over an empty database in memory
    /// ([`Instance::build_absent`]), made at its first use.
    fn absent_instance(&self) -> Result<Rc<Instance>> {
        let made = self.absent.borrow().clone();
        match made {
            Some(i) => Ok(i),
            None => {
                let i = Instance::build_absent(
                    &self.state,
                    &self.env,
                    &self.content,
                    &self.apps,
                    self.docs.as_ref(),
                )?;
                *self.absent.borrow_mut() = Some(i.clone());
                Ok(i)
            }
        }
    }

    /// `req` answered by the server over an empty database in memory
    /// ([`Instance::build_absent`], made at its first use): what the
    /// instance answered for an artifact it does not hold. Nothing of the
    /// object's storage is read or written, and no alarm set.
    async fn serve_absent(&self, req: Request) -> Result<Response> {
        let inst = match self.absent_instance() {
            Ok(i) => i,
            Err(e) => return Response::error(format!("the clax could not start: {e}"), 500),
        };
        let mut hold = self.bodies.hold();
        let mut req = match crate::instance::http_request(req, &mut hold).await? {
            Ok(r) => r,
            Err(refused) => return Ok(refused),
        };
        as_owner(&mut req, &inst.app.token);
        use tower_service::Service;
        let res = inst
            .router
            .clone()
            .call(req)
            .await
            .map_err(|e| worker::Error::RustError(format!("{e}")))?;
        Response::try_from(res)
    }

    /// `POST /_worker/clax-forget` (the test routes alone): the object
    /// forgets its copy, its storage deleted, as one made before any copy
    /// was sent is.
    async fn forget_copy(&self) -> Result<Response> {
        if let Ok(old) = self.inner.replace(Err(NO_COPY.into())) {
            old.let_go_of_sockets();
        }
        *self.artifact.borrow_mut() = None;
        self.outbox.forget();
        self.refused.set(false);
        // Its documents are kept: they are no part of its copy.
        let docs = self.docs.as_ref().map(|d| d.kept()).transpose();
        let docs = docs.map_err(|e| worker::Error::RustError(e.to_string()))?;
        self.state.storage().delete_all().await?;
        if let (Some(d), Some(kept)) = (self.docs.as_ref(), docs) {
            d.restore(kept)
                .map_err(|e| worker::Error::RustError(e.to_string()))?;
        }
        Response::ok("forgotten")
    }

    /// Takes `copy` in, building the server anew first when the copy is
    /// the first or carries another token. A first copy that is not taken
    /// in leaves the object holding none, as before it came: its next
    /// request asks for its copy again, and the instance sends it again.
    async fn take_copy(&self, copy: SiteCopy) -> Result<Response> {
        let first = self.artifact.borrow().is_none();
        let out = self.take_copy_in(copy).await;
        let taken = out.as_ref().is_ok_and(|r| r.status_code() == 204);
        if first && !taken && self.artifact.borrow().is_some() {
            self.hold_none();
        }
        out
    }

    /// Takes `copy`, its artifact's live drafts or what changed of them,
    /// into the built server's memory (see the module docs); nothing when
    /// no server is built.
    fn take_drafts(&self, copy: clax_http::site_host::DraftsCopy) -> Result<Response> {
        let held = self.artifact.borrow().clone();
        if held.as_deref().is_some_and(|a| a != copy.artifact) {
            return Response::error("another artifact's drafts", 409);
        }
        let built = self.inner.borrow().as_ref().ok().cloned();
        if let Some(inst) = built
            && held.is_some()
        {
            let whole = copy.whole;
            copy.hold_in(&inst.app.drafts);
            if whole {
                inst.app.draft_pulls.taken();
            }
        }
        Ok(Response::empty()?.with_status(204))
    }

    /// Forgets a first copy that was not taken in: no server, no artifact,
    /// in memory or storage.
    fn hold_none(&self) {
        if let Ok(old) = self.inner.replace(Err(NO_COPY.into())) {
            old.let_go_of_sockets();
        }
        *self.artifact.borrow_mut() = None;
        if let Err(e) = crate::instance::kv_delete(&self.state, ARTIFACT_KEY) {
            worker::console_warn!("a first copy not taken in left its artifact's key: {e}");
        }
    }

    /// [`Host::take_copy`]'s work.
    async fn take_copy_in(&self, copy: SiteCopy) -> Result<Response> {
        let held = self.artifact.borrow().clone();
        if held.as_deref().is_some_and(|a| a != copy.artifact) {
            return Response::error("another artifact's copy", 409);
        }
        if ArtifactId::parse(&copy.artifact).is_err() {
            return Response::error("not an artifact ID", 400);
        }
        // A first copy carries the artifact's own row, or it is not taken
        // (and the instance sends it again): holders' rows alone never make
        // an object hold its artifact.
        if held.is_none() && !clax_http::site_host::carries_artifact(&copy) {
            return Response::error("a first copy carries no row of its artifact", 409);
        }
        // A copy numbered at or below the last one taken changes nothing,
        // its keys and the server included: answered at once.
        if let Some(last) = self.older_than_taken(&copy) {
            return refused_as_older(last);
        }
        let seq = copy.seq;
        let keys = serde_json::to_string(&copy.keys).map_err(worker::Error::from)?;
        if crate::instance::kv_get(&self.state, OWN_TOKEN_KEY)?.is_none() {
            let own = crate::instance::random_hex(32)?;
            crate::instance::kv_put(&self.state, OWN_TOKEN_KEY, &own)?;
        }
        if held.is_none() {
            crate::instance::kv_put(&self.state, ARTIFACT_KEY, &copy.artifact)?;
            *self.artifact.borrow_mut() = Some(copy.artifact.clone());
        }
        let built_with = self
            .inner
            .borrow()
            .as_ref()
            .ok()
            .map(|i| i.app.site_keys.as_ref() == Some(&copy.keys));
        if built_with != Some(true) {
            self.carry_over().await;
            // Checked again with no wait before the keys are written: a
            // newer copy may have been taken while the old server's state
            // was kept.
            if let Some(last) = self.older_than_taken(&copy) {
                return refused_as_older(last);
            }
            crate::instance::kv_put(&self.state, VISITOR_KEYS_KEY, &keys)?;
            self.rebuild().map_err(worker::Error::RustError)?;
        }
        let inst = self.instance().map_err(worker::Error::RustError)?;
        let taken = clax_http::site_host::take_in(&inst.app, copy).await;
        // The server's own room sockets check again what the copy changed,
        // after the answer: a check may call the instance, which awaits
        // this answer (`clax_http::site_host`'s Who may wait on whom).
        let settling = inst.clone();
        self.state
            .wait_until(async move { settling.settle().await });
        self.schedule(&inst).await;
        if taken.is_ok() {
            // The server over an empty database answers for no artifact
            // once the object holds its own.
            *self.absent.borrow_mut() = None;
        }
        // Kept beside the store's own record, to be read with no server.
        if matches!(taken, Ok(None))
            && let Some(keep) = copy_taken_to_keep(seq, self.copy_taken_kept())
            && let Err(e) = crate::instance::kv_put(&self.state, COPY_TAKEN_KEY, &keep.to_string())
        {
            worker::console_warn!("the last copy taken was not kept: {e}");
        }
        match taken {
            Ok(None) => Ok(Response::empty()?.with_status(204)),
            Ok(Some(last)) => refused_as_older(last),
            Err(e) => Response::error(format!("the copy was not taken in: {e}"), 500),
        }
    }

    /// The sequence of the last copy the object took
    /// (`clax_http::site_host::SiteCopy::seq`), read with no wait and no
    /// server built: what its storage keeps ([`COPY_TAKEN_KEY`]), or its
    /// server's store's own record when that is greater and the server is
    /// built. 0 before any.
    fn copy_taken(&self) -> u64 {
        let kept = self.copy_taken_kept();
        let stored = self
            .inner
            .borrow()
            .as_ref()
            .ok()
            .and_then(|i| i.app.store.clax_copy_taken().ok())
            .unwrap_or(0);
        kept.max(stored)
    }

    /// The sequence of the last copy taken as the object's storage alone
    /// keeps it ([`COPY_TAKEN_KEY`]); 0 before any.
    fn copy_taken_kept(&self) -> u64 {
        crate::instance::kv_get(&self.state, COPY_TAKEN_KEY)
            .ok()
            .flatten()
            .and_then(|v| v.parse().ok())
            .unwrap_or(0)
    }

    /// The last copy taken, when `copy` is numbered at or below it and the
    /// object holds its artifact: `copy` changes nothing.
    fn older_than_taken(&self, copy: &SiteCopy) -> Option<u64> {
        if copy.seq == 0 || self.artifact.borrow().is_none() {
            return None;
        }
        let last = self.copy_taken();
        (copy.seq <= last).then_some(last)
    }

    /// What the server about to be built again holds in memory, kept first:
    /// its views not yet written (written now, their sums kept for the
    /// instance with their seen rows) and the document changes its bus
    /// carried (added to what waits for the instance).
    async fn carry_over(&self) {
        let Ok(old) = self.inner.borrow().clone() else {
            return;
        };
        let a = old.app.analytics.clone();
        if let Err(e) = old.app.store.call(move |st| a.write_now(st)).await {
            worker::console_warn!("the views not yet written were not written: {e}");
        }
        if old.app.analytics.take_handed_out() {
            self.outbox.views_added();
        }
        if let Some(h) = &old.heard {
            self.outbox
                .add_docs(&KeptOutbox::new(&self.state, &old.app), h.take());
        }
    }

    /// Builds the server again over the same database: what a wake does,
    /// keeping the sockets (none before a first copy).
    fn rebuild(&self) -> std::result::Result<(), String> {
        let old = self.inner.replace(Err("rebuilding".into()));
        if let Ok(old) = old {
            old.let_go_of_sockets();
        }
        let fresh = Instance::build(
            self.role,
            &self.state,
            &self.env,
            &self.content,
            &self.apps,
            self.docs.as_ref(),
        )
        .map_err(|e| e.to_string())?;
        let _ = self.inner.replace(Ok(fresh));
        self.revived.set(false);
        Ok(())
    }

    /// `GET /_worker/clax-storage` (see the module docs), read with no
    /// write: the storage's tables (the platform's own aside, and the
    /// local emulator's, which keeps the name an object was reached by
    /// under `wrangler dev`), whether the server was built, and whether
    /// the storage as a whole holds the `needle` query parameter: every
    /// value of every table, in order, as one string of bytes, so a needle
    /// split across two of the database's pages is found too.
    async fn storage_probe(&self, url: &worker::Url) -> Result<Response> {
        let needle = url
            .query_pairs()
            .find(|(k, _)| k == "needle")
            .map(|(_, v)| v.into_owned())
            .filter(|n| !n.is_empty());
        let sql = self.state.storage().sql();
        let mut tables = Vec::new();
        for row in sql
            .exec_raw(
                "SELECT name FROM sqlite_master WHERE type = 'table'
                   AND name NOT LIKE '\\_cf\\_%' ESCAPE '\\'
                   AND name NOT LIKE '\\_\\_miniflare\\_%' ESCAPE '\\'
                 ORDER BY name",
                vec![],
            )?
            .raw()
        {
            if let [worker::SqlStorageValue::String(t)] = row?.as_slice() {
                tables.push(t.clone());
            }
        }
        let mut holds = false;
        if let Some(n) = &needle {
            let mut whole: Vec<u8> = Vec::new();
            for t in &tables {
                let q = format!("SELECT * FROM \"{}\"", t.replace('"', "\"\""));
                for row in sql.exec_raw(&q, vec![])?.raw() {
                    for v in row? {
                        match v {
                            worker::SqlStorageValue::String(s) => {
                                whole.extend_from_slice(s.as_bytes())
                            }
                            worker::SqlStorageValue::Blob(b) => whole.extend_from_slice(&b),
                            _ => {}
                        }
                    }
                }
            }
            holds = whole.windows(n.len()).any(|w| w == n.as_bytes());
        }
        let copy_taken = crate::instance::kv_peek(&self.state, COPY_TAKEN_KEY)?
            .and_then(|v| v.parse::<u64>().ok());
        let copy_stored = self
            .inner
            .borrow()
            .as_ref()
            .ok()
            .and_then(|i| i.app.store.clax_copy_taken().ok());
        Response::from_json(&serde_json::json!({
            "tables": tables,
            "built": self.inner.borrow().is_ok(),
            "holds": holds,
            "copy_taken": copy_taken,
            "copy_stored": copy_stored,
            "alarm": self.state.storage().get_alarm().await?.is_some(),
        }))
    }

    /// Deletes everything the object keeps but that it was erased
    /// ([`ERASED_KEY`]), so it stays erased after an eviction: from then on
    /// it answers internal calls as [`erased_status`] says.
    /// The app object takes the shell object's `msgs` (see the module
    /// docs), its facts kept before it answers what it says back.
    fn take_access(&self, call: AccessCall) -> Result<Response> {
        let held = self.artifact.borrow().clone();
        if held.is_some_and(|a| a != call.artifact) {
            return Response::error("another artifact's", 409);
        }
        let aid = clax_core::ArtifactId::parse(&call.artifact)
            .map_err(|_| worker::Error::RustError("not an artifact ID".into()))?;
        let send = self
            .apps
            .with(&aid, |obj, now| {
                clax_http::app_access::take_all::<()>(obj, call.messages, &[], now).send
            })
            .map_err(|e| worker::Error::RustError(e.to_string()))?;
        Response::from_json(&send)
    }

    /// An operation on the clax's documents, from the instance
    /// (`crate::app_docs::AppDocs`): 409 for another artifact's than the
    /// one the object holds, else 200 with the reply.
    async fn docs_call(&self, call: crate::app_docs::DocsCall) -> Result<Response> {
        let held = self.artifact.borrow().clone();
        if held.is_some_and(|a| a != call.artifact) {
            return Response::error("another artifact's", 409);
        }
        let Ok(aid) = ArtifactId::parse(&call.artifact) else {
            return Response::error("not an artifact ID", 400);
        };
        let Some(docs) = self.docs.clone() else {
            return Response::error("Not found", 404);
        };
        Response::from_json(&docs.call(&aid, call.op).await)
    }

    /// Where the clax's documents are, read without a move or a write (the
    /// instance's test route `GET /_worker/app-data`): `{moved, store,
    /// doc}`, `moved` one of `owed`, `imported` and `moved`, and the
    /// document at the body's `path` once they are here, read as the owner.
    fn docs_probe(&self, v: &serde_json::Value) -> Result<Response> {
        let Some(docs) = self.docs.clone() else {
            return Response::error("Not found", 404);
        };
        let path = v["path"].as_str().unwrap_or_default().to_string();
        let out = docs
            .probe(&path)
            .map_err(|e| worker::Error::RustError(e.to_string()))?;
        Response::from_json(&out)
    }

    async fn erase(&self, named: Option<String>) -> Result<Response> {
        // Its documents' old object first, while they have not moved: an
        // erase that fails there is asked again, and nothing is gone yet.
        let held = self.artifact.borrow().clone();
        let aid = named.or(held).and_then(|a| ArtifactId::parse(&a).ok());
        if let (Some(docs), Some(aid)) = (self.docs.as_ref(), aid.as_ref())
            && let Err(e) = docs.before_erase(aid).await
        {
            return Response::error(
                format!("its documents' old object was not erased: {e}"),
                500,
            );
        }
        self.erased.set(true);
        // Its sockets close as one of a deleted artifact's closes: their
        // clients do not wait on a server that is gone.
        crate::instance::close_deleted(&self.state);
        self.apps.forget_memory();
        // The server and its connection go before the storage does.
        let _ = self.inner.replace(Err("erased".into()));
        self.state.storage().delete_all().await?;
        crate::instance::kv_put(&self.state, ERASED_KEY, "1")?;
        Response::ok("erased")
    }
}

/// The answer to a copy numbered at or below `last`, the last one the
/// object took in: 200 `{"taken": last}`, nothing taken
/// (`clax_http::site_host::SiteHost::send`).
fn refused_as_older(last: u64) -> Result<Response> {
    Response::from_json(&serde_json::json!({ "taken": last }))
}

/// What the object's storage keeps as the last copy taken
/// ([`COPY_TAKEN_KEY`]) once copy `seq` was taken in, given what it kept
/// before (`kept`): `seq` when numbered and above `kept`, else nothing to
/// write. Compared with the storage's own value alone: by then the store
/// has recorded `seq` itself.
fn copy_taken_to_keep(seq: u64, kept: u64) -> Option<u64> {
    (seq != 0 && seq > kept).then_some(seq)
}

/// The clax an app host request `method` `path` is of that its shell
/// object answers (see the module docs' The shell object), the ID well
/// formed:
///
/// - the reads of its versions, files and assets: `GET
///   /api/artifacts/<ID>/versions`, `/versions/<n>`, `/files` and
///   `/assets`, which read only rows its copy carries
///   (`clax_store::clax_rows::CLAX_TABLES`);
/// - its realtime: `GET` and `PUT /api/artifacts/<ID>/presence`, `GET
///   /api/artifacts/<ID>/live` (the live layers' socket), `GET
///   /api/artifacts/<ID>/stream` (its own stream's socket) and `POST
///   /api/artifacts/<ID>/stream/<stream ID>`;
/// - the reads and writes of its threads ([`thread_route`]), which the Worker sends
///   it only while [`threads_at_shell`] says so.
pub(crate) fn shell_route<'a>(method: &worker::Method, path: &'a str) -> Option<&'a str> {
    use worker::Method::{Get, Post, Put};
    if let Some(aid) = thread_route(method, path) {
        return Some(aid);
    }
    let segs: Vec<&str> = path.split('/').collect();
    let aid = match (method, segs.as_slice()) {
        (Get, ["", "api", "artifacts", aid, "versions" | "files" | "assets"]) => *aid,
        (Get, ["", "api", "artifacts", aid, "versions", n])
            if !n.is_empty() && n.len() <= 9 && n.bytes().all(|b| b.is_ascii_digit()) =>
        {
            *aid
        }
        (Get | Put, ["", "api", "artifacts", aid, "presence"])
        | (Get, ["", "api", "artifacts", aid, "live" | "stream"]) => *aid,
        (Post, ["", "api", "artifacts", aid, "stream", sid]) if !sid.is_empty() => *aid,
        _ => return None,
    };
    ArtifactId::parse(aid).is_ok().then_some(aid)
}

/// The clax a read or write of its threads is of, the ID well formed:
/// `GET /api/artifacts/<ID>/threads` and `/threads/<thread ID>`; `POST`
/// of a new thread, a comment, a resolve and a reopen; `DELETE` of a
/// thread. Its shell object answers them from the thread store it holds
/// (`crate::shell`'s The clax's threads).
pub(crate) fn thread_route<'a>(method: &worker::Method, path: &'a str) -> Option<&'a str> {
    use worker::Method::{Delete, Get, Post};
    let segs: Vec<&str> = path.split('/').collect();
    let aid = match (method, segs.as_slice()) {
        (Get | Post, ["", "api", "artifacts", aid, "threads"]) => *aid,
        (Get | Delete, ["", "api", "artifacts", aid, "threads", tid]) if !tid.is_empty() => *aid,
        (
            Post,
            [
                "",
                "api",
                "artifacts",
                aid,
                "threads",
                tid,
                "comments" | "resolve" | "reopen",
            ],
        ) if !tid.is_empty() => *aid,
        _ => return None,
    };
    ArtifactId::parse(aid).is_ok().then_some(aid)
}

/// Whether the Worker sends a ticketed request of a clax's threads
/// ([`thread_route`]) to its shell object: once claxen's threads move
/// (`clax_store::thread_rows::UNMOVED` lists nothing), or with the test
/// routes on, where a test moves one clax's threads (`POST
/// /_worker/threads`, `crate::instance`). Otherwise the instance answers
/// it, as every thread request.
pub(crate) fn threads_at_shell(env: &Env) -> bool {
    clax_store::thread_rows::UNMOVED.is_empty()
        || crate::instance::var(env, "CLAX_TEST_ROUTES") == "1"
}

/// 404 `not_found` as JSON, as the instance answers an artifact that is
/// not there: what a shell object answers a request it does not take, or
/// once its clax was deleted.
fn not_found() -> Result<Response> {
    use axum::response::IntoResponse;
    Response::try_from(clax_http::error::ApiError::not_found().into_response())
}

/// What an erased object answers an internal call at `path`: an erase is
/// done already (200); a copy is refused as gone (410), which the instance
/// takes as sent ([`taken`]), so a copy that left before the erase is never
/// sent again; anything else is 404.
fn erased_status(path: &str) -> u16 {
    match path {
        ERASE_PATH => 200,
        COPY_PATH | DRAFTS_PATH => 410,
        _ => 404,
    }
}

/// Whether a clax's object that answered `status` to a call at `path` is
/// done with it: any 2xx, and for a copy or drafts an erased object's 410
/// ([`erased_status`]): its artifact was deleted, and nothing is left to
/// send it.
fn taken(path: &str, status: u16) -> bool {
    (200..300).contains(&status) || (matches!(path, COPY_PATH | DRAFTS_PATH) && status == 410)
}

/// The Worker's claxen's own servers: each artifact's [`ClaxArtifactDo`]
/// and its shell object (`crate::shell::ClaxShellDo`), both reached from
/// the instance's object by `get_by_name(<artifact ID>)`. Each copy and
/// each erase goes to both, one after the other.
pub struct WorkerSites {
    env: worker::send::SendWrapper<Env>,
}

impl WorkerSites {
    pub fn new(env: Env) -> WorkerSites {
        WorkerSites {
            env: worker::send::SendWrapper(env),
        }
    }

    /// POSTs `body` (text, or bytes as they are) to `path` on both of
    /// `aid`'s objects; `Ok` when each is done with it ([`taken`]), with
    /// the greater copy either holds instead when one answers a copy 200
    /// `{"taken": n}` ([`refused_as_older`]).
    async fn post(
        &self,
        aid: &ArtifactId,
        path: &str,
        body: std::result::Result<String, Vec<u8>>,
    ) -> Result<Option<u64>> {
        let artifact = self.post_to(CLAX_BINDING, aid, path, body.clone()).await?;
        let shell = self
            .post_to(crate::shell::CLAX_SHELL_BINDING, aid, path, body)
            .await?;
        Ok(artifact.max(shell))
    }

    /// POSTs `body` to `path` on `aid`'s shell object: its answer, whatever
    /// its status.
    async fn ask_shell(&self, aid: &ArtifactId, path: &str, body: String) -> Result<Response> {
        let stub = self
            .env
            .0
            .durable_object(crate::shell::CLAX_SHELL_BINDING)?
            .get_by_name(aid.as_str())?;
        let mut init = worker::RequestInit::new();
        init.with_method(worker::Method::Post)
            .with_body(Some(wasm_bindgen::JsValue::from_str(&body)));
        let req = Request::new_with_init(&format!("http://{CLAX_INTERNAL}{path}"), &init)?;
        stub.fetch_with_request(req).await
    }

    /// POSTs `body` to `path` on `aid`'s object of `binding`, as
    /// [`WorkerSites::post`] answers for one.
    async fn post_to(
        &self,
        binding: &str,
        aid: &ArtifactId,
        path: &str,
        body: std::result::Result<String, Vec<u8>>,
    ) -> Result<Option<u64>> {
        let stub = self
            .env
            .0
            .durable_object(binding)?
            .get_by_name(aid.as_str())?;
        let body: wasm_bindgen::JsValue = match body {
            Ok(text) => wasm_bindgen::JsValue::from_str(&text),
            Err(bytes) => js_sys::Uint8Array::from(bytes.as_slice()).into(),
        };
        let mut init = worker::RequestInit::new();
        init.with_method(worker::Method::Post).with_body(Some(body));
        let req = Request::new_with_init(&format!("http://{CLAX_INTERNAL}{path}"), &init)?;
        let mut res = stub.fetch_with_request(req).await?;
        if !taken(path, res.status_code()) {
            let text = res.text().await.unwrap_or_default();
            return Err(worker::Error::RustError(format!(
                "the own server of {aid} answered {}: {text}",
                res.status_code()
            )));
        }
        if path == COPY_PATH && res.status_code() == 200 {
            let v: serde_json::Value = res.json().await?;
            return Ok(v["taken"].as_u64());
        }
        Ok(None)
    }
}

fn io(e: impl std::fmt::Display) -> CoreError {
    CoreError::Io(std::io::Error::other(e.to_string()))
}

/// The calls hold the runtime's objects, which are not `Send`; a Worker
/// runs on one thread, so [`worker::send::SendFuture`] meets the trait's
/// bound natively (for the crate's native build) as on wasm32.
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl SiteHost for WorkerSites {
    fn served_here(&self) -> bool {
        false
    }

    async fn send(&self, aid: &ArtifactId, copy: SiteCopy) -> clax_core::Result<Option<u64>> {
        let body = serde_json::to_string(&copy).map_err(io)?;
        worker::send::SendFuture::new(async move {
            self.post(aid, COPY_PATH, Ok(body)).await.map_err(io)
        })
        .await
    }

    /// Asks `aid`'s shell object, which holds its live seats and presence,
    /// for its live view; `None` when it holds no copy or did not answer.
    async fn live_view(
        &self,
        aid: &ArtifactId,
        spectator: Option<String>,
    ) -> Option<clax_http::site_host::LiveView> {
        let body = serde_json::to_string(&LiveViewAsk {
            artifact: aid.as_str().to_string(),
            spectator,
        })
        .ok()?;
        worker::send::SendFuture::new(async move {
            let asked = async {
                let mut res = self.ask_shell(aid, LIVE_VIEW_PATH, body).await?;
                if res.status_code() != 200 {
                    return Ok(None);
                }
                Ok::<_, worker::Error>(Some(res.json().await?))
            };
            match asked.await {
                Ok(v) => v,
                Err(e) => {
                    worker::console_warn!("{aid}'s shell object was not asked its live view: {e}");
                    None
                }
            }
        })
        .await
    }

    /// Asks `aid`'s shell object, which holds its live seats, whether
    /// `claim` may write; `None` when it holds no copy (404), and so no
    /// seat of it. An error when it did not answer.
    async fn may_write(
        &self,
        aid: &ArtifactId,
        claim: &clax_core::seats::Claim,
    ) -> clax_core::Result<Option<bool>> {
        let body = serde_json::to_string(&MayWrite {
            artifact: aid.as_str().to_string(),
            claim: claim.clone(),
        })
        .map_err(io)?;
        worker::send::SendFuture::new(async move {
            let asked = async {
                let mut res = self.ask_shell(aid, MAY_WRITE_PATH, body).await?;
                match res.status_code() {
                    200 => {}
                    404 => return Ok(None),
                    s => return Err(worker::Error::RustError(format!("answered {s}"))),
                }
                let v: serde_json::Value = res.json().await?;
                match v["may"].as_bool() {
                    Some(may) => Ok(Some(may)),
                    None => Err(worker::Error::RustError("answered no `may`".into())),
                }
            };
            asked.await.map_err(|e| {
                worker::console_warn!("{aid}'s shell object was not asked about a write: {e}");
                io(e)
            })
        })
        .await
    }

    /// POSTs `batch` to `aid`'s shell object; one that answers 404 (it
    /// holds no copy, or was erased) carries no stream of it, and the
    /// batch is done with.
    async fn relay(
        &self,
        aid: &ArtifactId,
        batch: clax_realtime::relay::RelayBatch,
    ) -> clax_core::Result<()> {
        let body = serde_json::to_string(&batch).map_err(io)?;
        worker::send::SendFuture::new(async move {
            match self
                .post_to(crate::shell::CLAX_SHELL_BINDING, aid, RELAY_PATH, Ok(body))
                .await
            {
                Ok(_) => Ok(()),
                Err(worker::Error::RustError(e)) if e.contains(" answered 404:") => Ok(()),
                Err(e) => Err(io(e)),
            }
        })
        .await
    }

    async fn erase(&self, aid: &ArtifactId) -> clax_core::Result<()> {
        let body = serde_json::json!({ "artifact": aid.as_str() }).to_string();
        worker::send::SendFuture::new(async move {
            self.post(aid, ERASE_PATH, Ok(body))
                .await
                .map(drop)
                .map_err(io)
        })
        .await
    }

    async fn send_drafts(
        &self,
        aid: &ArtifactId,
        drafts: clax_http::site_host::DraftsCopy,
    ) -> clax_core::Result<()> {
        let body = drafts.encode();
        // The drafts are served on the clax's site, by its artifact's
        // object alone: its shell object serves none.
        worker::send::SendFuture::new(async move {
            self.post_to(CLAX_BINDING, aid, DRAFTS_PATH, Err(body))
                .await
                .map(drop)
                .map_err(io)
        })
        .await
    }
}

/// Where the calls of claxen's own servers to the instance go, at
/// [`crate::INSTANCE_INTERNAL`] (see the module docs' Calls to the
/// instance).
pub(crate) const FROM_CLAX_PREFIX: &str = "/_internal/clax/";
/// The instance's call for a clax's documents' changes.
const DOCS_PATH: &str = "/_internal/clax/docs";
/// The instance's call for a clax's view batches.
const VIEWS_PATH: &str = "/_internal/clax/views";
/// The instance's call for a clax's people's engagement.
const ENGAGED_PATH: &str = "/_internal/clax/engaged";
/// The instance's call for a clax's copy, from an object that holds none.
const PULL_PATH: &str = "/_internal/clax/pull";
/// The instance's call for a clax's live drafts.
const DRAFTS_PULL_PATH: &str = "/_internal/clax/drafts-pull";
/// The instance's call to decide an app host's room caller.
const ROOM_PATH: &str = "/_internal/clax/room";
/// The instance's call to decide again a room socket's caller, by the
/// credentials it was opened with.
const ROOM_AGAIN_PATH: &str = "/_internal/clax/room-again";
/// The instance's call for whether a hosted browser session still reads
/// an artifact.
const SESSION_READS_PATH: &str = "/_internal/clax/session-reads";
/// The instance's call to move a clax's access record to its shell
/// object now (`AccessHost::ensure_moved`), from a clax's server whose
/// shell object holds none yet (`crate::shell::ClaxAccess`).
pub(crate) const MOVE_PATH: &str = "/_internal/clax/move";
/// The header naming the path and query an app host's room request came
/// to.
pub(crate) const HANDED_PATH: &str = "x-clax-handed-path";
/// The instance's prefix of a site request a clax handed over, before the
/// request's own path.
const SITE_PATH: &str = "/_internal/clax/site";
/// The header naming the artifact a handed request is of.
pub(crate) const HANDED_ARTIFACT: &str = "x-clax-handed-artifact";
/// The header naming the site host a handed request came to.
pub(crate) const HANDED_HOST: &str = "x-clax-handed-host";
/// The header carrying a handed request's caller
/// (`clax_http::clax_link::WireSiteCaller`, as JSON).
pub(crate) const HANDED_CALLER: &str = "x-clax-handed-caller";
/// The object's storage key of what waits for the instance.
const OUTBOX_KEY: &str = "outbox";
/// The most bytes of a handed request's body or of the instance's answer
/// to it: a page's upload's limit, with room.
const HANDED_BODY_MAX: usize = clax_http::limits::UPLOAD_BODY_LIMIT + (64 << 10);

/// A call that names an artifact and carries what changed of it.
#[derive(serde::Serialize, serde::Deserialize)]
struct FromClax<T> {
    artifact: String,
    #[serde(flatten)]
    body: T,
}

/// [`FromClax`]'s view batches.
#[derive(serde::Serialize, serde::Deserialize)]
struct Views {
    batches: Vec<clax_http::analytics::ViewBatch>,
}

/// POSTs `body` as JSON to `path` on the instance's object; its answer
/// when it is 2xx.
async fn to_instance(env: &Env, path: &str, body: String) -> Result<Response> {
    let mut init = worker::RequestInit::new();
    init.with_method(worker::Method::Post)
        .with_body(Some(wasm_bindgen::JsValue::from_str(&body)));
    let req = Request::new_with_init(&format!("http://{}{path}", crate::INSTANCE_INTERNAL), &init)?;
    let stub = crate::instance_stub(env)?;
    let asked = async {
        let mut res = stub.fetch_with_request(req).await?;
        if !(200..300).contains(&res.status_code()) {
            let text = res.text().await.unwrap_or_default();
            return Err(worker::Error::RustError(format!(
                "the instance answered {path} with {}: {text}",
                res.status_code()
            )));
        }
        Ok(res)
    };
    bounded(path, asked).await
}

/// The object's storage of what waits for the instance: its document
/// changes at [`OUTBOX_KEY`], its view batches in its server's store
/// (`clax_http::analytics::views_out`).
struct KeptOutbox(State, clax_http::state::AppState);

impl KeptOutbox {
    fn new(state: &State, app: &clax_http::state::AppState) -> KeptOutbox {
        use wasm_bindgen::JsCast;
        let raw: &wasm_bindgen::JsValue = state.as_raw().as_ref();
        let raw = raw
            .clone()
            .unchecked_into::<worker::worker_sys::DurableObjectState>();
        KeptOutbox(State::from(raw), app.clone())
    }

    fn read(&self) -> ClaxOutbox {
        crate::instance::kv_get(&self.0, OUTBOX_KEY)
            .ok()
            .flatten()
            .and_then(|j| serde_json::from_str(&j).ok())
            .unwrap_or_default()
    }

    fn write(&self, o: &ClaxOutbox) {
        let json = serde_json::to_string(o).unwrap_or_default();
        if let Err(e) = crate::instance::kv_put(&self.0, OUTBOX_KEY, &json) {
            worker::console_warn!("what waits for the instance was not kept: {e}");
        }
    }
}

impl clax_http::clax_link::OutboxKeep for KeptOutbox {
    fn load_docs(&self) -> Vec<clax_http::clax_link::Heard> {
        self.read().docs
    }

    fn keep_docs(&self, docs: &[clax_http::clax_link::Heard]) {
        let mut o = self.read();
        if o.docs != docs {
            o.docs = docs.to_vec();
            self.write(&o);
        }
    }

    async fn views_out(&self, limit: usize) -> Vec<clax_http::analytics::ViewBatch> {
        let read = self
            .1
            .store
            .call(move |st| clax_http::analytics::views_out(st, limit))
            .await;
        read.unwrap_or_else(|e| {
            worker::console_warn!("the view batches kept for the instance were not read: {e}");
            Vec::new()
        })
    }

    async fn views_done(&self, names: &[String]) {
        let names = names.to_vec();
        let done = self
            .1
            .store
            .call(move |st| clax_http::analytics::views_done(st, &names))
            .await;
        if let Err(e) = done {
            worker::console_warn!("the view batches the instance answered were not forgotten: {e}");
        }
    }
}

/// A clax's object's calls to the instance for its outbox, naming its
/// artifact.
struct ToInstance {
    env: Env,
    aid: String,
}

impl ToInstance {
    async fn post<T: serde::Serialize>(
        &self,
        path: &str,
        body: T,
    ) -> std::result::Result<(), String> {
        let call = FromClax {
            artifact: self.aid.to_string(),
            body,
        };
        let body = serde_json::to_string(&call).map_err(|e| e.to_string())?;
        to_instance(&self.env, path, body)
            .await
            .map(drop)
            .map_err(|e| e.to_string())
    }
}

impl clax_http::clax_link::OutboxLink for ToInstance {
    async fn docs(
        &self,
        changes: &[clax_http::clax_link::Heard],
    ) -> std::result::Result<(), String> {
        self.post(
            DOCS_PATH,
            clax_http::clax_link::DocsChanged {
                changes: changes.to_vec(),
            },
        )
        .await
    }

    async fn views(
        &self,
        batches: &[clax_http::analytics::ViewBatch],
    ) -> std::result::Result<clax_http::clax_link::ViewsTaken, String> {
        let call = FromClax {
            artifact: self.aid.to_string(),
            body: Views {
                batches: batches.to_vec(),
            },
        };
        let body = serde_json::to_string(&call).map_err(|e| e.to_string())?;
        let mut res = to_instance(&self.env, VIEWS_PATH, body)
            .await
            .map_err(|e| e.to_string())?;
        res.json().await.map_err(|e| e.to_string())
    }
}

impl Host {
    /// Whether something waits for the instance that the alarm is to send
    /// (`clax_http::clax_link::Outbox::due`): not what a send under way
    /// carries.
    pub(crate) fn outbox_due(&self) -> bool {
        self.outbox.due()
    }

    /// Tells the instance what a clax's server has for it (see the module
    /// docs' Calls to the instance): the document changes its own bus
    /// carried since the last time, and, `with_views` (from its alarm),
    /// its views' sums due, as named batches. One send runs at a time
    /// (`clax_http::clax_link::Outbox`); what is not taken stays, kept in
    /// storage, for the next time; a failure fails nothing else.
    pub(crate) async fn tell_instance(&self, inst: &Instance, with_views: bool) {
        let Some(aid) = self.artifact.borrow().clone() else {
            return;
        };
        let keep = KeptOutbox::new(&self.state, &inst.app);
        let heard = inst.heard.as_ref().map(|h| h.take()).unwrap_or_default();
        if inst.app.analytics.take_handed_out() {
            self.outbox.views_added();
        }
        let link = ToInstance {
            env: self.env.clone(),
            aid,
        };
        self.outbox.tell(&link, &keep, heard, with_views).await;
        self.tell_engagement(inst).await;
    }

    /// Tells the instance its people's engagement on the clax's page, when
    /// it changed (`clax_http::engagement`); what is not taken is put back
    /// for the next time. After a request it is told before the answer
    /// leaves, as the presence report that changed it expects.
    pub(crate) async fn tell_engagement(&self, inst: &Instance) {
        let Some(aid) = self.artifact.borrow().clone() else {
            return;
        };
        let changes = inst.app.engagement_told.take(&aid);
        if changes.is_empty() {
            return;
        }
        let link = ToInstance {
            env: self.env.clone(),
            aid: aid.clone(),
        };
        let call = clax_http::engagement::EngagedChanges {
            changes: changes.clone(),
        };
        if let Err(e) = link.post(ENGAGED_PATH, call).await {
            worker::console_warn!("the instance was not told of {aid}'s engagement: {e}");
            inst.app.engagement_told.put_back(&aid, changes);
        }
    }

    /// After a site request: the document changes its server's bus carried
    /// are kept in the outbox now, and, when any wait, sent to the instance
    /// on a task of their own, so the request's answer neither waits for
    /// the instance nor fails with it. One send runs at a time
    /// (`clax_http::clax_link::Outbox`): the changes of requests that come
    /// while one runs go together in the next. No alarm is set for what
    /// that task sends: one that went through leaves none; what fails stays
    /// kept, and the task sets the alarm for it, which sends it again.
    pub(crate) fn tell_instance_soon(&self, inst: &Instance) {
        let Some(aid) = self.artifact.borrow().clone() else {
            return;
        };
        let keep = KeptOutbox::new(&self.state, &inst.app);
        if inst.app.analytics.take_handed_out() {
            self.outbox.views_added();
        }
        let heard = inst.heard.as_ref().map(|h| h.take()).unwrap_or_default();
        if heard.is_empty() {
            return;
        }
        self.outbox.add_docs(&keep, heard);
        self.outbox.sending();
        let outbox = self.outbox.clone();
        let alarm = self.alarm_known();
        let link = ToInstance {
            env: self.env.clone(),
            aid,
        };
        self.state.wait_until(async move {
            outbox.tell(&link, &keep, Vec::new(), false).await;
            outbox.sent();
            if outbox.due() {
                let wait = outbox
                    .retry_in()
                    .unwrap_or(clax_http::clax_link::RETRY_FIRST);
                crate::instance::alarm_within(&keep.0, wait, &alarm).await;
            }
        });
    }

    /// A call of a clax's own server to the instance (see the module docs'
    /// Calls to the instance); the instance's own changes are flushed to
    /// the claxen before it answers.
    pub(crate) async fn answer_clax(
        &self,
        inst: &Rc<Instance>,
        url: &worker::Url,
        mut req: Request,
    ) -> Result<Response> {
        let path = url.path();
        let count = |i: usize| {
            let mut c = self.from_claxen.get();
            c[i] += 1;
            self.from_claxen.set(c);
        };
        let out = if path == DOCS_PATH && req.method() == worker::Method::Post {
            count(1);
            let call: FromClax<clax_http::clax_link::DocsChanged> = match req.json().await {
                Ok(c) => c,
                Err(e) => return Response::error(format!("{e}"), 400),
            };
            let Ok(aid) = ArtifactId::parse(&call.artifact) else {
                return Response::error("not an artifact ID", 400);
            };
            match clax_http::clax_link::docs_changed(&inst.app, &aid, call.body.changes).await {
                Ok(()) => Response::empty().map(|r| r.with_status(204)),
                // Published already: the audit copies are made up later.
                Err(e) => {
                    worker::console_warn!("{aid}'s audit records were not made up: {e}");
                    Response::empty().map(|r| r.with_status(204))
                }
            }
        } else if path == ENGAGED_PATH && req.method() == worker::Method::Post {
            count(8);
            let call: FromClax<clax_http::engagement::EngagedChanges> = match req.json().await {
                Ok(c) => c,
                Err(e) => return Response::error(format!("{e}"), 400),
            };
            let Ok(aid) = ArtifactId::parse(&call.artifact) else {
                return Response::error("not an artifact ID", 400);
            };
            clax_http::engagement::engaged(&inst.app, &aid, call.body.changes);
            Response::empty().map(|r| r.with_status(204))
        } else if path == VIEWS_PATH && req.method() == worker::Method::Post {
            count(2);
            let call: FromClax<Views> = match req.json().await {
                Ok(c) => c,
                Err(e) => return Response::error(format!("{e}"), 400),
            };
            let Ok(aid) = ArtifactId::parse(&call.artifact) else {
                return Response::error("not an artifact ID", 400);
            };
            let batches = call.body.batches;
            let taken = inst
                .app
                .store
                .call(move |st| clax_http::analytics::take_views(st, &aid, &batches))
                .await;
            match taken {
                Ok(answer) => Response::from_json(&answer),
                Err(e) => Response::error(format!("{e}"), 503),
            }
        } else if path == PULL_PATH && req.method() == worker::Method::Post {
            count(3);
            #[derive(serde::Deserialize)]
            struct Asked {
                artifact: String,
            }
            let asked: Asked = match req.json().await {
                Ok(c) => c,
                Err(e) => return Response::error(format!("{e}"), 400),
            };
            let Ok(aid) = ArtifactId::parse(&asked.artifact) else {
                return Response::error("not an artifact ID", 400);
            };
            match clax_http::site_host::pull(&inst.app, &aid).await {
                Ok(p) => Response::from_json(&p),
                Err(e) => Response::error(format!("{e}"), 503),
            }
        } else if path == DRAFTS_PULL_PATH && req.method() == worker::Method::Post {
            count(7);
            #[derive(serde::Deserialize)]
            struct Asked {
                artifact: String,
            }
            let asked: Asked = match req.json().await {
                Ok(c) => c,
                Err(e) => return Response::error(format!("{e}"), 400),
            };
            let Ok(aid) = ArtifactId::parse(&asked.artifact) else {
                return Response::error("not an artifact ID", 400);
            };
            match clax_http::site_host::push_drafts(&inst.app, &aid, true).await {
                Ok(()) => Response::empty().map(|r| r.with_status(204)),
                Err(e) => Response::error(format!("{e}"), 503),
            }
        } else if path == ROOM_PATH && req.method() == worker::Method::Post {
            count(4);
            self.decide_room_here(inst, req).await
        } else if path == ROOM_AGAIN_PATH && req.method() == worker::Method::Post {
            count(4);
            #[derive(serde::Deserialize)]
            struct Again {
                artifact: String,
                peer: String,
                creds: clax_http::identity::SocketCredentials,
            }
            let again: Again = match req.json().await {
                Ok(c) => c,
                Err(e) => return Response::error(format!("{e}"), 400),
            };
            let creds = again.creds.clone();
            match clax_server::routes::room::readmit(
                &inst.app,
                &again.artifact,
                &again.peer,
                &again.creds,
                None,
            )
            .await
            {
                Some(a) => {
                    Response::from_json(&clax_server::routes::room::RoomDecision::of(a, creds))
                }
                None => Response::error("Not found", 404),
            }
        } else if path == MOVE_PATH && req.method() == worker::Method::Post {
            count(6);
            #[derive(serde::Deserialize)]
            struct Move {
                artifact: String,
            }
            let asked: Move = match req.json().await {
                Ok(c) => c,
                Err(e) => return Response::error(format!("{e}"), 400),
            };
            let Ok(aid) = ArtifactId::parse(&asked.artifact) else {
                return Response::error("Not found", 404);
            };
            match inst.app.access.ensure_moved(&aid).await {
                Ok(()) => Response::ok("moved"),
                Err(clax_core::CoreError::NotFound) => Response::error("Not found", 404),
                Err(e) => Response::error(format!("{e}"), 503),
            }
        } else if path == SESSION_READS_PATH && req.method() == worker::Method::Post {
            count(5);
            #[derive(serde::Deserialize)]
            struct Reads {
                session: String,
                artifact: String,
            }
            let asked: Reads = match req.json().await {
                Ok(c) => c,
                Err(e) => return Response::error(format!("{e}"), 400),
            };
            let reads = inst
                .app
                .store
                .call(move |st| {
                    clax_http::clax_link::session_reads(st, &asked.session, &asked.artifact)
                })
                .await;
            match reads {
                Ok(r) => Response::from_json(&serde_json::json!({ "reads": r })),
                Err(e) => Response::error(format!("{e}"), 503),
            }
        } else if let Some(site_path) = path.strip_prefix(SITE_PATH) {
            count(0);
            // A write (an asset uploaded or deleted): what it changed is
            // its artifact's server's before the answer, so the page's next
            // request sees it (`clax_http::site_host::SiteSync::flush_one`).
            let wrote = !matches!(req.method(), worker::Method::Get | worker::Method::Head);
            let handed = req.headers().get(HANDED_ARTIFACT).ok().flatten();
            let res = self.serve_handed(inst, url, site_path, req).await;
            if let (true, Some(sync), Some(aid)) = (wrote, &inst.sync, handed) {
                sync.flush_one(&inst.app, &aid).await;
            }
            res
        } else {
            Response::error("Not found", 404)
        };
        // The rest of what is due goes after the answer, never waiting for
        // a send of an artifact (`clax_http::site_host`'s Who may wait on
        // whom); the alarm is set while it is due (`SiteSync::behind`).
        // What it leaves due (a send failed or timed out) has the alarm
        // set, whatever the schedule below saw while it ran.
        let flushing = inst.clone();
        let storage = self.state.storage();
        let cached = self.alarm.clone();
        self.state.wait_until(async move {
            if let Some(sync) = &flushing.sync {
                sync.flush_for_clax(&flushing.app).await;
                if sync.behind() {
                    crate::instance::alarm_soon(&storage, &cached).await;
                }
            }
        });
        inst.settle().await;
        self.schedule(inst).await;
        out
    }

    /// An app host's room request a clax's object asks the instance to
    /// decide (see the module docs' App host room): the instance's own
    /// router admits it as it admits its own, with
    /// `clax_server::routes::room::RoomDecideOnly`, so a refusal is the one
    /// it gives, and an admission is answered with its decision once a
    /// hosted session's holder was admitted to the artifact's own site
    /// (`clax_http::site_host::admit_room`; 404 when that session stopped
    /// reading it meanwhile). The socket stays the instance's to decide:
    /// it is no socket of the clax's own site, and carries no pass.
    async fn decide_room_here(&self, inst: &Rc<Instance>, req: Request) -> Result<Response> {
        let header = |n: &str| req.headers().get(n).ok().flatten().unwrap_or_default();
        let (host, pq) = (header(HANDED_HOST), header(HANDED_PATH));
        let mut hold = self.bodies.hold();
        let mut req = match crate::instance::http_request(req, &mut hold).await? {
            Ok(r) => r,
            Err(refused) => return Ok(refused),
        };
        *req.method_mut() = axum::http::Method::GET;
        *req.uri_mut() = pq
            .parse()
            .map_err(|e| worker::Error::RustError(format!("{e}")))?;
        let h = req.headers_mut();
        for n in [HANDED_HOST, HANDED_PATH] {
            h.remove(n);
        }
        match axum::http::HeaderValue::from_str(&host) {
            Ok(v) => {
                h.insert(axum::http::header::HOST, v);
            }
            Err(_) => return Response::error("no host", 400),
        }
        h.insert(
            axum::http::header::UPGRADE,
            axum::http::HeaderValue::from_static("websocket"),
        );
        req.extensions_mut()
            .insert(clax_server::routes::room::RoomDecideOnly);
        use tower_service::Service;
        let res = inst
            .router
            .clone()
            .call(req)
            .await
            .map_err(|e| worker::Error::RustError(format!("{e}")))?;
        if res.status() != axum::http::StatusCode::OK {
            return Response::try_from(res);
        }
        let body = axum::body::to_bytes(res.into_body(), 1 << 20)
            .await
            .map_err(|e| worker::Error::RustError(format!("{e}")))?;
        let decision: clax_server::routes::room::RoomDecision = serde_json::from_slice(&body)?;
        // A hosted session's holder is admitted to the artifact's own site,
        // so a change to whose reading reaches the object that holds the
        // socket, and its room recheck closes it.
        let aid = crate::app_room(pq.split('?').next().unwrap_or_default());
        if let (Some(session), Some(aid)) = (&decision.session, aid) {
            use axum::response::IntoResponse;
            match clax_http::site_host::admit_room(&inst.app, &aid, session).await {
                Ok(()) => {}
                Err(CoreError::NotFound) => {
                    return Response::try_from(
                        clax_http::error::ApiError::not_found().into_response(),
                    );
                }
                Err(e) => {
                    worker::console_warn!("{aid}'s room session was not admitted: {e}");
                    return instance_unreachable();
                }
            }
        }
        Response::from_json(&decision)
    }

    /// A site request a clax's server handed over (see the module docs):
    /// served by the instance's own router for the caller it names, on the
    /// artifact it names (`clax_server::routes::site::serve_handed`).
    async fn serve_handed(
        &self,
        inst: &Rc<Instance>,
        url: &worker::Url,
        site_path: &str,
        req: Request,
    ) -> Result<Response> {
        let header = |n: &str| req.headers().get(n).ok().flatten().unwrap_or_default();
        let Ok(aid) = ArtifactId::parse(&header(HANDED_ARTIFACT)) else {
            return Response::error("not an artifact ID", 400);
        };
        let host = header(HANDED_HOST);
        let Some(caller) =
            serde_json::from_str::<clax_http::clax_link::WireSiteCaller>(&header(HANDED_CALLER))
                .ok()
                .and_then(|w| w.caller())
        else {
            return Response::error("no caller", 400);
        };
        let mut hold = self.bodies.hold();
        let mut req = match crate::instance::http_request(req, &mut hold).await? {
            Ok(r) => r,
            Err(refused) => return Ok(refused),
        };
        let query = url.query().map(|q| format!("?{q}")).unwrap_or_default();
        *req.uri_mut() = format!("{site_path}{query}")
            .parse()
            .map_err(|e| worker::Error::RustError(format!("{e}")))?;
        let h = req.headers_mut();
        for n in [HANDED_ARTIFACT, HANDED_HOST, HANDED_CALLER] {
            h.remove(n);
        }
        match axum::http::HeaderValue::from_str(&host) {
            Ok(v) => {
                h.insert(axum::http::header::HOST, v);
            }
            Err(_) => return Response::error("no site host", 400),
        }
        let res =
            clax_server::routes::site::serve_handed(&inst.router, &inst.app, &aid, caller, req)
                .await;
        Response::try_from(res)
    }
}

/// Whether a site request's header `name` goes with it when the object
/// hands it to the instance: neither its `Authorization` (for the owner's,
/// the object's own token, which [`as_owner`] put there and the instance's
/// gate does not know) nor any of the Worker's own `x-clax-` headers; the
/// handed ones are set after, and the caller travels in [`HANDED_CALLER`]
/// alone.
fn handed_header(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name != "authorization" && !name.starts_with("x-clax-")
}

/// A clax's server's way to the instance (`clax_http::clax_link`): each
/// site request it hands over goes to the instance's object at
/// [`crate::INSTANCE_INTERNAL`], under [`SITE_PATH`], naming its artifact,
/// its site host and its caller in headers of its own, with the request's
/// own headers and body.
pub struct WorkerInstanceLink {
    env: worker::send::SendWrapper<Env>,
    /// The artifact the server is of.
    aid: String,
}

impl WorkerInstanceLink {
    pub fn new(env: Env, aid: String) -> WorkerInstanceLink {
        WorkerInstanceLink {
            env: worker::send::SendWrapper(env),
            aid,
        }
    }

    async fn handed(
        &self,
        aid: &ArtifactId,
        caller: &clax_http::site_access::SiteCaller,
        req: axum::http::Request<axum::body::Body>,
    ) -> Result<axum::http::Response<axum::body::Body>> {
        let (parts, body) = req.into_parts();
        let bytes = axum::body::to_bytes(body, HANDED_BODY_MAX)
            .await
            .map_err(|e| worker::Error::RustError(format!("{e}")))?;
        let headers = worker::Headers::new();
        for (k, v) in &parts.headers {
            if !handed_header(k.as_str()) {
                continue;
            }
            if let Ok(v) = v.to_str() {
                headers.append(k.as_str(), v)?;
            }
        }
        let host = parts
            .headers
            .get(axum::http::header::HOST)
            .and_then(|h| h.to_str().ok())
            .unwrap_or_default()
            .to_string();
        headers.set(HANDED_ARTIFACT, aid.as_str())?;
        headers.set(HANDED_HOST, &host)?;
        headers.set(
            HANDED_CALLER,
            &serde_json::to_string(&clax_http::clax_link::WireSiteCaller::from(caller))
                .map_err(worker::Error::from)?,
        )?;
        let method = worker::Method::from(parts.method.as_str().to_string());
        let mut init = worker::RequestInit::new();
        init.with_method(method).with_headers(headers);
        if !bytes.is_empty() {
            init.with_body(Some(js_sys::Uint8Array::from(bytes.as_ref()).into()));
        }
        let pq = parts
            .uri
            .path_and_query()
            .map_or("/", |p| p.as_str())
            .to_string();
        let req = Request::new_with_init(
            &format!("http://{}{SITE_PATH}{pq}", crate::INSTANCE_INTERNAL),
            &init,
        )?;
        let mut res = crate::instance_stub(&self.env.0)?
            .fetch_with_request(req)
            .await?;
        let mut out = axum::http::Response::builder().status(res.status_code());
        for (k, v) in res.headers().entries() {
            out = out.header(k, v);
        }
        let body = res.bytes().await?;
        out.body(axum::body::Body::from(body))
            .map_err(|e| worker::Error::RustError(format!("{e}")))
    }
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl clax_http::clax_link::InstanceLink for WorkerInstanceLink {
    async fn drafts(&self, aid: &ArtifactId) -> bool {
        if aid.as_str() != self.aid {
            return false;
        }
        let env = self.env.0.clone();
        let body = serde_json::json!({ "artifact": aid.as_str() }).to_string();
        let asked = worker::send::SendFuture::new(async move {
            to_instance(&env, DRAFTS_PULL_PATH, body).await.map(drop)
        })
        .await;
        match asked {
            Ok(()) => true,
            Err(e) => {
                worker::console_warn!("{aid}'s live drafts were not asked for: {e}");
                false
            }
        }
    }

    async fn session_reads(&self, session: &str, aid: &str) -> bool {
        let body = serde_json::json!({"session": session, "artifact": aid}).to_string();
        let env = self.env.0.clone();
        worker::send::SendFuture::new(async move {
            let asked = async {
                let mut init = worker::RequestInit::new();
                init.with_method(worker::Method::Post)
                    .with_body(Some(wasm_bindgen::JsValue::from_str(&body)));
                let call = Request::new_with_init(
                    &format!("http://{}{SESSION_READS_PATH}", crate::INSTANCE_INTERNAL),
                    &init,
                )?;
                let mut res = crate::instance_stub(&env)?.fetch_with_request(call).await?;
                let v: serde_json::Value = res.json().await?;
                Ok::<bool, worker::Error>(v["reads"].as_bool().unwrap_or(false))
            };
            bounded("whether a session reads", asked)
                .await
                .unwrap_or_else(|e| {
                    worker::console_warn!(
                        "whether a session reads its artifact was not asked: {e}"
                    );
                    false
                })
        })
        .await
    }

    async fn hand(
        &self,
        aid: &ArtifactId,
        caller: &clax_http::site_access::SiteCaller,
        req: axum::http::Request<axum::body::Body>,
    ) -> axum::http::Response<axum::body::Body> {
        use axum::response::IntoResponse;
        let res = worker::send::SendFuture::new(bounded(
            "a handed site request",
            self.handed(aid, caller, req),
        ))
        .await;
        match res {
            Ok(r) => r,
            Err(e) => {
                worker::console_error!(
                    "a site request of {aid} was not handed to the instance: {e}"
                );
                clax_http::error::ApiError::new(
                    axum::http::StatusCode::BAD_GATEWAY,
                    "instance_unreachable",
                    "the instance did not answer; try again shortly",
                )
                .into_response()
            }
        }
    }

    async fn first_pass(
        &self,
        call: clax_http::access_notices::FirstPass,
    ) -> clax_core::Result<clax_http::access_notices::WireRecorded> {
        let body = serde_json::to_string(&call).map_err(io)?;
        let env = self.env.0.clone();
        worker::send::SendFuture::new(async move {
            let asked = async {
                let mut init = worker::RequestInit::new();
                init.with_method(worker::Method::Post)
                    .with_body(Some(wasm_bindgen::JsValue::from_str(&body)));
                let call = Request::new_with_init(
                    &format!(
                        "http://{}{}",
                        crate::INSTANCE_INTERNAL,
                        crate::shell::FIRST_PASS_PATH
                    ),
                    &init,
                )?;
                let mut res = crate::instance_stub(&env)?.fetch_with_request(call).await?;
                match res.status_code() {
                    200 => Ok(Ok(res.json().await?)),
                    404 => Ok(Err(CoreError::NotFound)),
                    status => {
                        let text = res.text().await.unwrap_or_default();
                        Ok(Err(io(format!("the instance answered {status}: {text}"))))
                    }
                }
            };
            bounded("a first pass", asked).await.map_err(io)?
        })
        .await
    }
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::{
        COPY_PATH, DRAFTS_PATH, ERASE_PATH, copy_taken_to_keep, erased_status, handed_header, taken,
    };

    /// A handed request carries none of the object's own credentials and
    /// none of the Worker's headers: the instance knows its caller by the
    /// handed caller alone.
    #[test]
    fn a_handed_request_carries_no_authorization_and_no_worker_header() {
        for name in [
            "authorization",
            "Authorization",
            "x-clax-owner",
            "x-clax-sync-complete",
            "x-clax-earlier-visitor",
            "X-Clax-Handed-Caller",
            "x-clax-served-by",
        ] {
            assert!(!handed_header(name), "{name}");
        }
        for name in [
            "cookie",
            "content-type",
            "origin",
            "host",
            "range",
            "x-requested-with",
        ] {
            assert!(handed_header(name), "{name}");
        }
    }

    /// Every numbered copy taken above what the storage keeps is kept, the
    /// first included: the store has already recorded it when this is
    /// asked, so only the storage's own value is compared.
    #[test]
    fn every_numbered_copy_taken_above_the_storages_is_kept() {
        assert_eq!(copy_taken_to_keep(1, 0), Some(1));
        assert_eq!(copy_taken_to_keep(7, 3), Some(7));
        assert_eq!(copy_taken_to_keep(7, 7), None, "kept already");
        assert_eq!(copy_taken_to_keep(3, 7), None, "never lowered");
        assert_eq!(copy_taken_to_keep(0, 0), None, "an unnumbered copy");
    }

    #[test]
    fn an_erased_object_takes_a_late_copy_as_done_and_an_erase_again() {
        assert_eq!(erased_status(ERASE_PATH), 200);
        assert_eq!(erased_status(COPY_PATH), 410);
        assert_eq!(erased_status(DRAFTS_PATH), 410);
        assert_eq!(erased_status("/_internal/clax/other"), 404);
        for path in [COPY_PATH, DRAFTS_PATH, ERASE_PATH] {
            let answer = erased_status(path);
            assert!(taken(path, answer), "{path}: never sent again");
        }
        assert!(taken(COPY_PATH, 204));
        assert!(!taken(ERASE_PATH, 410), "an erase is done by a 2xx alone");
        for status in [404, 409, 500, 502] {
            assert!(!taken(COPY_PATH, status), "{status}");
        }
    }
}
