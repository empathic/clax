//! Agents of other machines (spec §6.6, §6.7, §7.5, M4, M7): what each
//! route needs of an agent ([`Need`], declared with `need!`), the
//! [`Agent`] extractor that checks it, and the two layers that
//! authenticate a `Clax-Grant` request before any handler runs.
//!
//! - [`authenticate`] runs in `lib.rs`'s `wrap`, after the host rewrite, so
//!   it sees every request the daemon serves. For an agent credential it
//!   checks, before any of the body is read: no `Origin` or cookie, the
//!   token in the [`crate::grant_auth::GrantIndex`], the `Clax-Signature`
//!   header's shape, `t` within the skew, and the nonce's absence (without
//!   recording it).
//! - [`verify_layer`] is a `route_layer` over every route, so it knows the
//!   route by method and `MatchedPath`. It passes every request without an
//!   agent credential through untouched. For one, it finds the route's
//!   `need!` (403 `forbidden` without one), reads the body (none, or at most
//!   the route's `LIMIT`) within the bounds of [`Gate`], verifies the
//!   signature, records the nonce (a second presence test, under the
//!   cache's lock), and hands the handler the buffered body.

use crate::auth::Caller;
use crate::error::ApiError;
use crate::grant_auth::{self, Refusal};
use crate::identity::Identity;
use crate::state::AppState;
use axum::body::{Body, Bytes};
use axum::extract::{FromRequestParts, MatchedPath, RawPathParams, Request, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use clax_core::rights::RightType;
use clax_core::sig::{self, SigError};
use clax_core::{ArtifactId, Secret, secret};
use futures::StreamExt;
use futures::future::BoxFuture;
use std::collections::HashMap;
use std::marker::PhantomData;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

/// What an agent may do with a route (spec §7.5).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    /// Every author field of the response goes through the visibility
    /// filter; until a route's filter is live ([`FILTERED_LIVE`]), a
    /// person's agent gets 503 `not_yet`.
    Filtered,
    /// Only the caller's own person's fields and Clax's own.
    Own,
    /// Refused to a person's agent.
    DeniedToGrants,
    /// The grant flow.
    GrantFlow,
}

/// A route's `need!` declaration, as a value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NeedInfo {
    pub name: &'static str,
    pub right: Option<(RightType, &'static str)>,
    pub class: Class,
    /// The most body an agent's request may carry, read and verified
    /// before the handler runs; the route's own body limit.
    pub limit: usize,
    /// A person's agent may use the route. False for a route that serves
    /// the owner's agents only (`GET /api/threads`: Filtered for them,
    /// Denied to a person's agent, which lists per artifact).
    pub grants: bool,
}

/// What an agent needs to use a route: the right checked at the artifact
/// its path names, its class, and its body limit (M7).
pub trait Need: Send + Sync + 'static {
    const NAME: &'static str;
    const RIGHT: Option<(RightType, &'static str)>;
    const CLASS: Class;
    const LIMIT: usize;
    /// A person's agent may use the route ([`NeedInfo::grants`]).
    const GRANTS: bool = true;
    const INFO: NeedInfo = NeedInfo {
        name: Self::NAME,
        right: Self::RIGHT,
        class: Self::CLASS,
        limit: Self::LIMIT,
        grants: Self::GRANTS,
    };
}

/// Declares a route's [`Need`]: `need!(Name, Type, "action", Class,
/// LIMIT)`, or `need!(Name, None, Class, LIMIT)` for a route that checks no
/// right; a trailing `owner_agents_only` keeps a person's agent off it.
macro_rules! need {
    ($name:ident, $ty:ident, $action:literal, $class:ident, $limit:expr, owner_agents_only) => {
        pub struct $name;
        impl Need for $name {
            const NAME: &'static str = stringify!($name);
            const RIGHT: Option<(RightType, &'static str)> = Some((RightType::$ty, $action));
            const CLASS: Class = Class::$class;
            const LIMIT: usize = $limit;
            const GRANTS: bool = false;
        }
    };
    ($name:ident, None, $class:ident, $limit:expr) => {
        pub struct $name;
        impl Need for $name {
            const NAME: &'static str = stringify!($name);
            const RIGHT: Option<(RightType, &'static str)> = None;
            const CLASS: Class = Class::$class;
            const LIMIT: usize = $limit;
        }
    };
    ($name:ident, $ty:ident, $action:literal, $class:ident, $limit:expr) => {
        pub struct $name;
        impl Need for $name {
            const NAME: &'static str = stringify!($name);
            const RIGHT: Option<(RightType, &'static str)> = Some((RightType::$ty, $action));
            const CLASS: Class = Class::$class;
            const LIMIT: usize = $limit;
        }
    };
}

/// One [`ROUTE_NEEDS`] entry: a handler and its need's right and class.
macro_rules! route_need {
    ($handler:literal, $need:ident) => {
        ($handler, <$need as Need>::RIGHT, <$need as Need>::CLASS)
    };
}

/// axum's default body limit, which routes without a layer of their own
/// keep.
pub const DEFAULT_LIMIT: usize = 2 * 1024 * 1024;

need!(SessionsList, None, Own, DEFAULT_LIMIT);
need!(SessionsRegister, None, Own, DEFAULT_LIMIT);
need!(SessionsJoin, None, Own, DEFAULT_LIMIT);
need!(SessionsGet, None, Own, DEFAULT_LIMIT);
need!(SessionsPatch, None, Own, DEFAULT_LIMIT);
need!(ArtifactsList, Artifacts, "read", Filtered, DEFAULT_LIMIT);
need!(
    ArtifactsCreate,
    Artifacts,
    "create",
    Filtered,
    crate::limits::PUBLISH_BODY_LIMIT
);
need!(ArtifactsGet, Artifacts, "read", Filtered, DEFAULT_LIMIT);
// Forking also needs `create` (no location), which the handler checks
// (`routes::artifacts::fork_refusal`).
need!(ArtifactsFork, Artifacts, "read", Filtered, DEFAULT_LIMIT);
need!(ArtifactsPatch, Artifacts, "update", Filtered, DEFAULT_LIMIT);
need!(ArtifactsDelete, Artifacts, "delete", Own, DEFAULT_LIMIT);
need!(VersionsList, Artifacts, "read", Filtered, DEFAULT_LIMIT);
need!(VersionGet, Artifacts, "read", Filtered, DEFAULT_LIMIT);
need!(
    Publish,
    Artifacts,
    "update",
    Filtered,
    crate::limits::PUBLISH_BODY_LIMIT
);
need!(FilesList, Artifacts, "read", Filtered, DEFAULT_LIMIT);
need!(ArtifactHead, Artifacts, "read", Filtered, DEFAULT_LIMIT);
need!(BundleGet, Artifacts, "read", Filtered, DEFAULT_LIMIT);
need!(
    BundlePut,
    Artifacts,
    "update",
    Own,
    crate::limits::BUNDLE_BODY_LIMIT
);
need!(InstallsRecord, Artifacts, "read", Own, DEFAULT_LIMIT);
// Tags are the owner's names, no person's text: `Own`. Making and changing
// them is the owner's and the owner's agents' (the handlers check); applying
// them is the artifact's administrators' (`administers`), as its pin.
need!(TagsList, Artifacts, "read", Own, DEFAULT_LIMIT);
need!(TagsCreate, Artifacts, "update", Own, DEFAULT_LIMIT);
need!(TagsUpdate, Artifacts, "update", Own, DEFAULT_LIMIT);
need!(TagsDelete, Artifacts, "update", Own, DEFAULT_LIMIT);
need!(ArtifactTagsPut, Artifacts, "update", Own, DEFAULT_LIMIT);
need!(ArtifactTagsPatch, Artifacts, "update", Own, DEFAULT_LIMIT);
need!(FileContent, Artifacts, "read", Filtered, DEFAULT_LIMIT);
need!(AssetsList, Artifacts, "read", Filtered, DEFAULT_LIMIT);
need!(
    AssetsUpload,
    Artifacts,
    "update",
    Filtered,
    crate::limits::UPLOAD_BODY_LIMIT
);
need!(AssetsDelete, Artifacts, "delete", Own, DEFAULT_LIMIT);
need!(Presence, Artifacts, "read", Own, DEFAULT_LIMIT);
need!(
    WorkingForArtifact,
    Comments,
    "watch",
    Filtered,
    DEFAULT_LIMIT
);
need!(WorkingRoster, Comments, "watch", Filtered, DEFAULT_LIMIT);
need!(
    ThreadsAll,
    Comments,
    "read",
    Filtered,
    DEFAULT_LIMIT,
    owner_agents_only
);
need!(ThreadsList, Comments, "read", Filtered, DEFAULT_LIMIT);
need!(ThreadGet, Comments, "read", Filtered, DEFAULT_LIMIT);
need!(ThreadClip, Comments, "read", Filtered, DEFAULT_LIMIT);
need!(
    ThreadsCreate,
    Comments,
    "write",
    Filtered,
    crate::limits::THREAD_BODY_LIMIT
);
need!(ThreadComment, Comments, "reply", Filtered, DEFAULT_LIMIT);
need!(ThreadResolve, Comments, "resolve", Filtered, DEFAULT_LIMIT);
need!(ThreadReopen, Comments, "resolve", Filtered, DEFAULT_LIMIT);
need!(ThreadDelete, Comments, "resolve", Own, DEFAULT_LIMIT);
need!(ThreadSend, Comments, "send", Filtered, DEFAULT_LIMIT);
need!(ThreadsSendBatch, Comments, "send", Filtered, DEFAULT_LIMIT);
need!(ThreadHandoff, Comments, "reply", Filtered, DEFAULT_LIMIT);
need!(DocsGet, Db, "read", Filtered, DEFAULT_LIMIT);
need!(DocsList, Db, "read", Filtered, DEFAULT_LIMIT);
need!(DocsPut, Db, "write", Filtered, DEFAULT_LIMIT);
need!(DocsPatch, Db, "write", Filtered, DEFAULT_LIMIT);
need!(DocsDelete, Db, "write", Filtered, DEFAULT_LIMIT);
need!(
    DocsBatch,
    Db,
    "write",
    Filtered,
    crate::limits::DOCS_BATCH_LIMIT
);
need!(DocsStrReplace, Db, "write", Filtered, DEFAULT_LIMIT);
need!(DocsAcquire, Db, "write", Filtered, DEFAULT_LIMIT);
need!(FeedbackPoll, Comments, "watch", Filtered, DEFAULT_LIMIT);
need!(FeedbackNotices, Comments, "watch", Filtered, DEFAULT_LIMIT);
need!(FeedbackAck, Comments, "watch", Own, DEFAULT_LIMIT);
need!(WorkingForSession, Comments, "watch", Own, DEFAULT_LIMIT);
need!(WorkingRenew, Comments, "watch", Own, DEFAULT_LIMIT);
need!(WorkingEnd, Comments, "watch", Own, DEFAULT_LIMIT);
need!(WorkingPut, Comments, "watch", Own, DEFAULT_LIMIT);
need!(WorkingDelete, Comments, "watch", Own, DEFAULT_LIMIT);
need!(
    DraftPut,
    Artifacts,
    "update",
    Own,
    crate::limits::DRAFT_BODY_LIMIT
);
need!(DraftDelete, Artifacts, "update", Own, DEFAULT_LIMIT);
need!(GitTokenMint, Artifacts, "read", Own, DEFAULT_LIMIT);
need!(WatchesList, Comments, "watch", Own, DEFAULT_LIMIT);
need!(WatchesPut, Comments, "watch", Own, DEFAULT_LIMIT);
need!(WatchesDelete, Comments, "watch", Own, DEFAULT_LIMIT);
need!(
    QuestionsCreate,
    Ask,
    "ask",
    Own,
    crate::limits::ASK_BODY_LIMIT
);
need!(QuestionsPoll, Ask, "ask", Own, DEFAULT_LIMIT);
need!(QuestionsWithdraw, Ask, "ask", Own, DEFAULT_LIMIT);
need!(QuestionsRelease, Ask, "ask", Own, DEFAULT_LIMIT);
need!(QuestionsTerminal, Ask, "ask", Own, DEFAULT_LIMIT);
need!(SessionWhereToAsk, Ask, "ask", Own, DEFAULT_LIMIT);
need!(SessionTerminal, None, Own, DEFAULT_LIMIT);
need!(ApprovalsAsk, Ask, "ask", Own, DEFAULT_LIMIT);
need!(ApprovalsPoll, Ask, "ask", Own, DEFAULT_LIMIT);
need!(ApprovalsList, None, Own, DEFAULT_LIMIT);
need!(ApprovalRequestsList, None, Own, DEFAULT_LIMIT);
need!(AgentsList, None, Own, DEFAULT_LIMIT);
// What a URL names (`clax_server::resolve`): a local artifact or a page
// for a person's agent; remote answers only for the owner's.
need!(UrlResolve, None, Own, DEFAULT_LIMIT);
need!(ToolCallReport, None, Own, DEFAULT_LIMIT);
need!(ToolCallIdReport, None, Own, DEFAULT_LIMIT);
// Report queues (spec 2026-10-27-clax-sdk-design §7): the queue's own
// rights decide each (its triage members and their agents); the right
// below is held somewhere, as a path without an artifact asks.
need!(QueuesList, None, Own, DEFAULT_LIMIT);
// Queue requests (`clax_store::queue_requests`): any agent may ask its
// person for a queue and read its own request's answer; no right is
// checked, as none makes a queue.
need!(QueueRequestAsk, None, Own, DEFAULT_LIMIT);
need!(QueueRequestGet, None, Own, DEFAULT_LIMIT);
need!(QueueRequestTake, None, Own, DEFAULT_LIMIT);
need!(QueueReportsList, Comments, "read", Own, DEFAULT_LIMIT);
need!(QueueWatch, Comments, "watch", Own, DEFAULT_LIMIT);
need!(QueueUnwatch, Comments, "watch", Own, DEFAULT_LIMIT);
need!(QueueReportGet, Comments, "read", Own, DEFAULT_LIMIT);
need!(QueueClip, Comments, "read", Own, DEFAULT_LIMIT);
need!(QueueClaim, Comments, "reply", Own, DEFAULT_LIMIT);
need!(QueueRenew, Comments, "reply", Own, DEFAULT_LIMIT);
need!(QueueRelease, Comments, "reply", Own, DEFAULT_LIMIT);
need!(QueueReply, Comments, "reply", Own, DEFAULT_LIMIT);
need!(QueueResolve, Comments, "resolve", Own, DEFAULT_LIMIT);
need!(QueueReportPatch, Comments, "reply", Own, DEFAULT_LIMIT);
need!(QueueArtifactPatch, Artifacts, "update", Own, DEFAULT_LIMIT);
need!(QueueFix, Comments, "reply", Own, DEFAULT_LIMIT);
need!(QueueDiagnostics, Comments, "read", Own, DEFAULT_LIMIT);
need!(QueueCommentClip, Comments, "read", Own, DEFAULT_LIMIT);
// A queue's consumers, run under a member's own credentials (the
// consumer's token is checked by its own extractor, in front of these).
need!(ConsumersList, Comments, "read", Own, DEFAULT_LIMIT);
need!(ConsumerNext, Comments, "read", Own, DEFAULT_LIMIT);
need!(ConsumerReportGet, Comments, "read", Own, DEFAULT_LIMIT);
need!(ConsumerClip, Comments, "read", Own, DEFAULT_LIMIT);
need!(ConsumerCommentClip, Comments, "read", Own, DEFAULT_LIMIT);
need!(ConsumerDiagnostics, Comments, "read", Own, DEFAULT_LIMIT);
need!(ConsumerClaim, Comments, "reply", Own, DEFAULT_LIMIT);
need!(ConsumerRenew, Comments, "reply", Own, DEFAULT_LIMIT);
need!(ConsumerRelease, Comments, "reply", Own, DEFAULT_LIMIT);
need!(ConsumerReply, Comments, "reply", Own, DEFAULT_LIMIT);
need!(ConsumerFix, Comments, "reply", Own, DEFAULT_LIMIT);
need!(ConsumerResolve, Comments, "resolve", Own, DEFAULT_LIMIT);

/// Every route an agent of another machine may reach, by method and the
/// path it is routed at (`MatchedPath`), with its need: [`verify_layer`]
/// refuses every other route to an agent credential before reading
/// anything. A guard test in `routes` checks each entry against the
/// handler routed there, which takes `Agent<Name>`.
pub const ROUTES: &[(&str, &str, NeedInfo)] = &[
    ("GET", "/api/sessions", SessionsList::INFO),
    ("POST", "/api/sessions", SessionsRegister::INFO),
    ("POST", "/api/sessions/join", SessionsJoin::INFO),
    ("GET", "/api/sessions/{id}", SessionsGet::INFO),
    ("PATCH", "/api/sessions/{id}", SessionsPatch::INFO),
    ("GET", "/api/artifacts", ArtifactsList::INFO),
    ("POST", "/api/artifacts", ArtifactsCreate::INFO),
    ("GET", "/api/artifacts/{aid}", ArtifactsGet::INFO),
    ("PATCH", "/api/artifacts/{aid}", ArtifactsPatch::INFO),
    ("DELETE", "/api/artifacts/{aid}", ArtifactsDelete::INFO),
    ("GET", "/api/artifacts/{aid}/versions", VersionsList::INFO),
    ("GET", "/api/artifacts/{aid}/versions/{n}", VersionGet::INFO),
    ("POST", "/api/artifacts/{aid}/versions", Publish::INFO),
    ("POST", "/api/artifacts/{aid}/fork", ArtifactsFork::INFO),
    ("GET", "/api/artifacts/{aid}/files", FilesList::INFO),
    ("GET", "/api/artifacts/{aid}/head", ArtifactHead::INFO),
    (
        "GET",
        "/api/artifacts/{aid}/versions/{n}/bundle",
        BundleGet::INFO,
    ),
    (
        "PUT",
        "/api/artifacts/{aid}/versions/{n}/bundle",
        BundlePut::INFO,
    ),
    (
        "POST",
        "/api/artifacts/{aid}/installs",
        InstallsRecord::INFO,
    ),
    ("GET", "/api/tags", TagsList::INFO),
    ("POST", "/api/tags", TagsCreate::INFO),
    ("PATCH", "/api/tags/{tag_id}", TagsUpdate::INFO),
    ("DELETE", "/api/tags/{tag_id}", TagsDelete::INFO),
    ("PUT", "/api/artifacts/{aid}/tags", ArtifactTagsPut::INFO),
    (
        "PATCH",
        "/api/artifacts/{aid}/tags",
        ArtifactTagsPatch::INFO,
    ),
    (
        "GET",
        "/api/artifacts/{aid}/versions/{n}/files/{*path}",
        FileContent::INFO,
    ),
    ("GET", "/api/artifacts/{aid}/assets", AssetsList::INFO),
    ("POST", "/api/artifacts/{aid}/assets", AssetsUpload::INFO),
    (
        "DELETE",
        "/api/artifacts/{aid}/assets/{asset_id}",
        AssetsDelete::INFO,
    ),
    ("GET", "/api/artifacts/{aid}/presence", Presence::INFO),
    (
        "GET",
        "/api/artifacts/{aid}/working",
        WorkingForArtifact::INFO,
    ),
    ("GET", "/api/working", WorkingRoster::INFO),
    ("GET", "/api/threads", ThreadsAll::INFO),
    ("GET", "/api/artifacts/{aid}/threads", ThreadsList::INFO),
    ("POST", "/api/artifacts/{aid}/threads", ThreadsCreate::INFO),
    ("GET", "/api/artifacts/{aid}/threads/{tid}", ThreadGet::INFO),
    (
        "DELETE",
        "/api/artifacts/{aid}/threads/{tid}",
        ThreadDelete::INFO,
    ),
    (
        "GET",
        "/api/artifacts/{aid}/threads/{tid}/clip",
        ThreadClip::INFO,
    ),
    (
        "POST",
        "/api/artifacts/{aid}/threads/{tid}/comments",
        ThreadComment::INFO,
    ),
    (
        "POST",
        "/api/artifacts/{aid}/threads/{tid}/resolve",
        ThreadResolve::INFO,
    ),
    (
        "POST",
        "/api/artifacts/{aid}/threads/{tid}/reopen",
        ThreadReopen::INFO,
    ),
    (
        "POST",
        "/api/artifacts/{aid}/threads/{tid}/send",
        ThreadSend::INFO,
    ),
    (
        "POST",
        "/api/artifacts/{aid}/threads:send",
        ThreadsSendBatch::INFO,
    ),
    ("GET", "/api/artifacts/{aid}/docs", DocsList::INFO),
    ("GET", "/api/artifacts/{aid}/docs/{*path}", DocsGet::INFO),
    ("PUT", "/api/artifacts/{aid}/docs/{*path}", DocsPut::INFO),
    (
        "PATCH",
        "/api/artifacts/{aid}/docs/{*path}",
        DocsPatch::INFO,
    ),
    (
        "DELETE",
        "/api/artifacts/{aid}/docs/{*path}",
        DocsDelete::INFO,
    ),
    ("POST", "/api/artifacts/{aid}/docs:batch", DocsBatch::INFO),
    (
        "POST",
        "/api/artifacts/{aid}/docs:str_replace",
        DocsStrReplace::INFO,
    ),
    (
        "POST",
        "/api/artifacts/{aid}/docs:acquire",
        DocsAcquire::INFO,
    ),
    ("GET", "/api/sessions/{id}/feedback", FeedbackPoll::INFO),
    ("GET", "/api/sessions/{id}/notices", FeedbackNotices::INFO),
    ("POST", "/api/sessions/{id}/feedback/ack", FeedbackAck::INFO),
    ("GET", "/api/sessions/{id}/working", WorkingForSession::INFO),
    (
        "POST",
        "/api/sessions/{id}/working/renew",
        WorkingRenew::INFO,
    ),
    ("POST", "/api/sessions/{id}/working/end", WorkingEnd::INFO),
    ("PUT", "/api/sessions/{id}/working/{aid}", WorkingPut::INFO),
    (
        "DELETE",
        "/api/sessions/{id}/working/{aid}",
        WorkingDelete::INFO,
    ),
    ("PUT", "/api/sessions/{id}/drafts/{aid}", DraftPut::INFO),
    (
        "DELETE",
        "/api/sessions/{id}/drafts/{aid}",
        DraftDelete::INFO,
    ),
    (
        "POST",
        "/api/sessions/{id}/git-token/{aid}",
        GitTokenMint::INFO,
    ),
    ("GET", "/api/sessions/{id}/watches", WatchesList::INFO),
    ("PUT", "/api/sessions/{id}/watches/{aid}", WatchesPut::INFO),
    (
        "DELETE",
        "/api/sessions/{id}/watches/{aid}",
        WatchesDelete::INFO,
    ),
    (
        "POST",
        "/api/sessions/{id}/questions",
        QuestionsCreate::INFO,
    ),
    (
        "GET",
        "/api/sessions/{id}/questions/{qid}",
        QuestionsPoll::INFO,
    ),
    (
        "POST",
        "/api/sessions/{id}/questions/{qid}/withdraw",
        QuestionsWithdraw::INFO,
    ),
    (
        "POST",
        "/api/sessions/{id}/questions/{qid}/release",
        QuestionsRelease::INFO,
    ),
    (
        "POST",
        "/api/sessions/{id}/questions:terminal",
        QuestionsTerminal::INFO,
    ),
    ("POST", "/api/sessions/{id}/approvals", ApprovalsAsk::INFO),
    (
        "GET",
        "/api/sessions/{id}/approvals/{rid}",
        ApprovalsPoll::INFO,
    ),
    (
        "POST",
        "/api/sessions/{id}/threads/{tid}/handoff",
        ThreadHandoff::INFO,
    ),
    ("GET", "/api/approvals", ApprovalsList::INFO),
    ("GET", "/api/approvals/requests", ApprovalRequestsList::INFO),
    ("GET", "/api/agents", AgentsList::INFO),
    ("GET", "/api/resolve", UrlResolve::INFO),
    (
        "POST",
        "/api/sessions/{id}/tool-calls",
        ToolCallReport::INFO,
    ),
    (
        "POST",
        "/api/sessions/{id}/tool-call-ids",
        ToolCallIdReport::INFO,
    ),
    (
        "GET",
        "/api/sessions/{id}/where-to-ask",
        SessionWhereToAsk::INFO,
    ),
    ("POST", "/api/sessions/{id}/terminal", SessionTerminal::INFO),
    ("GET", "/api/queues", QueuesList::INFO),
    ("POST", "/api/queue-requests", QueueRequestAsk::INFO),
    ("GET", "/api/queue-requests/{id}", QueueRequestGet::INFO),
    (
        "POST",
        "/api/queue-requests/{id}/take",
        QueueRequestTake::INFO,
    ),
    ("GET", "/api/queues/{qid}/reports", QueueReportsList::INFO),
    ("POST", "/api/queues/{qid}/watch", QueueWatch::INFO),
    ("DELETE", "/api/queues/{qid}/watch", QueueUnwatch::INFO),
    (
        "GET",
        "/api/queues/{qid}/reports/{tid}",
        QueueReportGet::INFO,
    ),
    (
        "PATCH",
        "/api/queues/{qid}/reports/{tid}",
        QueueReportPatch::INFO,
    ),
    (
        "GET",
        "/api/queues/{qid}/reports/{tid}/clip",
        QueueClip::INFO,
    ),
    (
        "POST",
        "/api/queues/{qid}/reports/{tid}/claim",
        QueueClaim::INFO,
    ),
    (
        "POST",
        "/api/queues/{qid}/reports/{tid}/renew",
        QueueRenew::INFO,
    ),
    (
        "POST",
        "/api/queues/{qid}/reports/{tid}/release",
        QueueRelease::INFO,
    ),
    (
        "POST",
        "/api/queues/{qid}/reports/{tid}/comments",
        QueueReply::INFO,
    ),
    (
        "POST",
        "/api/queues/{qid}/reports/{tid}/resolve",
        QueueResolve::INFO,
    ),
    (
        "PATCH",
        "/api/queues/{qid}/reports/{tid}/artifact",
        QueueArtifactPatch::INFO,
    ),
    (
        "POST",
        "/api/queues/{qid}/reports/{tid}/fix",
        QueueFix::INFO,
    ),
    (
        "GET",
        "/api/queues/{qid}/reports/{tid}/diagnostics",
        QueueDiagnostics::INFO,
    ),
    (
        "GET",
        "/api/queues/{qid}/reports/{tid}/comments/{cid}/clip",
        QueueCommentClip::INFO,
    ),
    ("GET", "/api/queues/{qid}/consumers", ConsumersList::INFO),
    (
        "GET",
        "/api/queues/{qid}/consumers/{kid}/next",
        ConsumerNext::INFO,
    ),
    (
        "GET",
        "/api/queues/{qid}/consumers/{kid}/reports/{tid}",
        ConsumerReportGet::INFO,
    ),
    (
        "GET",
        "/api/queues/{qid}/consumers/{kid}/reports/{tid}/clip",
        ConsumerClip::INFO,
    ),
    (
        "GET",
        "/api/queues/{qid}/consumers/{kid}/reports/{tid}/comments/{cid}/clip",
        ConsumerCommentClip::INFO,
    ),
    (
        "GET",
        "/api/queues/{qid}/consumers/{kid}/reports/{tid}/diagnostics",
        ConsumerDiagnostics::INFO,
    ),
    (
        "POST",
        "/api/queues/{qid}/consumers/{kid}/reports/{tid}/claim",
        ConsumerClaim::INFO,
    ),
    (
        "POST",
        "/api/queues/{qid}/consumers/{kid}/reports/{tid}/renew",
        ConsumerRenew::INFO,
    ),
    (
        "POST",
        "/api/queues/{qid}/consumers/{kid}/reports/{tid}/release",
        ConsumerRelease::INFO,
    ),
    (
        "POST",
        "/api/queues/{qid}/consumers/{kid}/reports/{tid}/comments",
        ConsumerReply::INFO,
    ),
    (
        "POST",
        "/api/queues/{qid}/consumers/{kid}/reports/{tid}/fix",
        ConsumerFix::INFO,
    ),
    (
        "POST",
        "/api/queues/{qid}/consumers/{kid}/reports/{tid}/resolve",
        ConsumerResolve::INFO,
    ),
];

/// A [`ROUTE_NEEDS`] entry: handler, right (type and action), class.
pub type RouteNeed = (&'static str, Option<(RightType, &'static str)>, Class);

/// Each handler an agent may reach, by `module::function`, with the right
/// and class its `need!` declares: the spec's route table (§7.5) as the
/// handlers declare it, for the contract and the canary sweep. A guard test
/// in `routes` checks each handler's `Agent<N>` against its entry, and that
/// every entry is a routed handler's.
pub const ROUTE_NEEDS: &[RouteNeed] = &[
    route_need!("sessions::list", SessionsList),
    route_need!("sessions::register", SessionsRegister),
    route_need!("sessions::join", SessionsJoin),
    route_need!("sessions::get", SessionsGet),
    route_need!("sessions::patch", SessionsPatch),
    route_need!("artifacts::list", ArtifactsList),
    route_need!("artifacts::create", ArtifactsCreate),
    route_need!("artifacts::get", ArtifactsGet),
    route_need!("artifacts::fork", ArtifactsFork),
    route_need!("artifacts::patch", ArtifactsPatch),
    route_need!("artifacts::delete", ArtifactsDelete),
    route_need!("artifacts::list_versions", VersionsList),
    route_need!("artifacts::get_version", VersionGet),
    route_need!("artifacts::publish", Publish),
    route_need!("artifacts::files", FilesList),
    route_need!("app_bundles::head", ArtifactHead),
    route_need!("app_bundles::get_bundle", BundleGet),
    route_need!("app_bundles::put_bundle", BundlePut),
    route_need!("app_bundles::record_install", InstallsRecord),
    route_need!("tags::list", TagsList),
    route_need!("tags::create", TagsCreate),
    route_need!("tags::update", TagsUpdate),
    route_need!("tags::delete", TagsDelete),
    route_need!("tags::put_artifact", ArtifactTagsPut),
    route_need!("tags::patch_artifact", ArtifactTagsPatch),
    route_need!("content::raw_file", FileContent),
    route_need!("assets::list", AssetsList),
    route_need!("assets::upload", AssetsUpload),
    route_need!("assets::delete", AssetsDelete),
    route_need!("artifacts::presence", Presence),
    route_need!("working::for_artifact", WorkingForArtifact),
    route_need!("working::roster", WorkingRoster),
    route_need!("threads::list_all", ThreadsAll),
    route_need!("threads::list", ThreadsList),
    route_need!("threads::create", ThreadsCreate),
    route_need!("threads::get", ThreadGet),
    route_need!("threads::delete", ThreadDelete),
    route_need!("threads::clip", ThreadClip),
    route_need!("threads::comment", ThreadComment),
    route_need!("threads::resolve", ThreadResolve),
    route_need!("threads::reopen", ThreadReopen),
    route_need!("threads::send", ThreadSend),
    route_need!("threads::send_batch", ThreadsSendBatch),
    route_need!("threads::handoff", ThreadHandoff),
    route_need!("docs::list", DocsList),
    route_need!("docs::get", DocsGet),
    route_need!("docs::put", DocsPut),
    route_need!("docs::patch", DocsPatch),
    route_need!("docs::delete", DocsDelete),
    route_need!("docs::batch", DocsBatch),
    route_need!("docs::str_replace", DocsStrReplace),
    route_need!("docs::acquire", DocsAcquire),
    route_need!("feedback::poll", FeedbackPoll),
    route_need!("feedback::notices", FeedbackNotices),
    route_need!("feedback::ack", FeedbackAck),
    route_need!("working::for_session", WorkingForSession),
    route_need!("working::renew", WorkingRenew),
    route_need!("working::end", WorkingEnd),
    route_need!("working::put", WorkingPut),
    route_need!("working::delete", WorkingDelete),
    route_need!("drafts::put", DraftPut),
    route_need!("drafts::delete", DraftDelete),
    route_need!("git_token::session_mint", GitTokenMint),
    route_need!("watches::list", WatchesList),
    route_need!("watches::put", WatchesPut),
    route_need!("watches::delete", WatchesDelete),
    route_need!("questions::create", QuestionsCreate),
    route_need!("questions::poll", QuestionsPoll),
    route_need!("questions::withdraw", QuestionsWithdraw),
    route_need!("questions::release", QuestionsRelease),
    route_need!("questions::terminal", QuestionsTerminal),
    route_need!("approvals::ask", ApprovalsAsk),
    route_need!("approvals::poll", ApprovalsPoll),
    route_need!("approvals::list", ApprovalsList),
    route_need!("approvals::requests", ApprovalRequestsList),
    route_need!("people::list_agents", AgentsList),
    route_need!("resolve::get", UrlResolve),
    route_need!("toolpath::session_tool_call", ToolCallReport),
    route_need!("sessions::tool_call_ids", ToolCallIdReport),
    route_need!("surface::where_to_ask", SessionWhereToAsk),
    route_need!("surface::terminal", SessionTerminal),
    route_need!("queues::list", QueuesList),
    route_need!("queue_requests::ask", QueueRequestAsk),
    route_need!("queue_requests::get", QueueRequestGet),
    route_need!("queue_requests::take", QueueRequestTake),
    route_need!("queue_agent::list", QueueReportsList),
    route_need!("queue_agent::watch", QueueWatch),
    route_need!("queue_agent::unwatch", QueueUnwatch),
    route_need!("queue_agent::get", QueueReportGet),
    route_need!("queue_agent::clip", QueueClip),
    route_need!("queue_agent::claim", QueueClaim),
    route_need!("queue_agent::renew", QueueRenew),
    route_need!("queue_agent::release", QueueRelease),
    route_need!("queue_agent::reply", QueueReply),
    route_need!("queue_agent::resolve", QueueResolve),
    route_need!("queue_agent::patch", QueueReportPatch),
    route_need!("queue_agent::patch_artifact", QueueArtifactPatch),
    route_need!("queue_agent::fix", QueueFix),
    route_need!("queue_agent::diagnostics", QueueDiagnostics),
    route_need!("queue_agent::comment_clip", QueueCommentClip),
    route_need!("queue_consumers::list", ConsumersList),
    route_need!("queue_consumers::next", ConsumerNext),
    route_need!("queue_consumers::get_one", ConsumerReportGet),
    route_need!("queue_consumers::clip", ConsumerClip),
    route_need!("queue_consumers::comment_clip", ConsumerCommentClip),
    route_need!("queue_consumers::diagnostics", ConsumerDiagnostics),
    route_need!("queue_consumers::claim", ConsumerClaim),
    route_need!("queue_consumers::renew", ConsumerRenew),
    route_need!("queue_consumers::release", ConsumerRelease),
    route_need!("queue_consumers::reply", ConsumerReply),
    route_need!("queue_consumers::fix", ConsumerFix),
    route_need!("queue_consumers::resolve", ConsumerResolve),
];

/// The `Filtered` needs whose filter is live: a person's agent reaches
/// them. Tasks 9–12 add to it as they filter each route.
pub const FILTERED_LIVE: &[&str] = &[
    // Threads, comments and clips (Task 9).
    "ThreadsAll",
    "ThreadsList",
    "ThreadGet",
    "ThreadClip",
    "ThreadsCreate",
    "ThreadComment",
    "ThreadResolve",
    "ThreadReopen",
    "ThreadSend",
    "ThreadsSendBatch",
    // Thread handoff (Task 15).
    "ThreadHandoff",
    // Artifacts, versions, files, assets and working records (Task 10).
    "ArtifactsList",
    "ArtifactsCreate",
    "ArtifactsGet",
    "ArtifactsFork",
    "ArtifactsPatch",
    "VersionsList",
    "VersionGet",
    "Publish",
    "FilesList",
    "FileContent",
    "AssetsList",
    "AssetsUpload",
    "WorkingForArtifact",
    "WorkingRoster",
    // An app's head and bundles.
    "ArtifactHead",
    "BundleGet",
    // Documents (Task 11).
    "DocsGet",
    "DocsList",
    "DocsPut",
    "DocsPatch",
    "DocsDelete",
    "DocsBatch",
    "DocsStrReplace",
    "DocsAcquire",
    // Feedback and notices (Task 12).
    "FeedbackPoll",
    "FeedbackNotices",
];

/// The need of the route `matched` serves for `method` (`HEAD` as `GET`).
pub fn need_of(method: &Method, matched: &str) -> Option<NeedInfo> {
    let m = if method == Method::HEAD {
        "GET"
    } else {
        method.as_str()
    };
    ROUTES
        .iter()
        .find(|(rm, rp, _)| *rm == m && *rp == matched)
        .map(|(_, _, n)| *n)
}

/// Whether a route routed at `matched` names a session in its path
/// (`{id}` under `/api/sessions/`).
fn names_a_session(matched: &str) -> bool {
    ["/api/sessions/{id}", "/api/_test/sessions/{id}"]
        .iter()
        .any(|p| matched == *p || matched.starts_with(&format!("{p}/")))
}

/// The session `parts`' route names in its path, decoded as its handler
/// reads it.
async fn path_session(parts: &mut Parts, s: &AppState) -> Option<String> {
    let matched = parts.extensions.get::<MatchedPath>()?.as_str().to_string();
    if !names_a_session(&matched) {
        return None;
    }
    let params = RawPathParams::from_request_parts(parts, s).await.ok()?;
    params
        .iter()
        .find(|(k, _)| *k == "id")
        .map(|(_, v)| v.to_string())
}

/// The caller of a request, its store reads (if any) on the blocking
/// pool. `path_session` is the session its route's path names.
pub async fn resolve(
    s: &AppState,
    id: Identity,
    path_session: Option<String>,
) -> Result<Caller, ApiError> {
    if let Some(c) = id.quick_caller(path_session.as_deref()) {
        return Ok(c);
    }
    s.store
        .call(move |st| Ok(id.caller(st, path_session.as_deref())))
        .await
        .map_err(ApiError::from)?
}

/// What [`resolve_allowed`] read beside a person's agent: whether its
/// rights allow the route's right at the path's artifact ([`grant_at`]'s
/// answer, when asked), and on a hosted daemon its person's share rights.
#[derive(Default)]
struct GrantRead {
    allowed: Option<Option<bool>>,
    shared: Option<Arc<clax_core::rights::Rights>>,
}

/// [`resolve`], and for a person's agent whether its rights allow `right`
/// at that artifact (`own`: one its person created) and, on a hosted
/// daemon, its person's share rights, read in the same store call.
async fn resolve_allowed(
    s: &AppState,
    id: Identity,
    path_session: Option<String>,
    right: Option<((RightType, &'static str), ArtifactId)>,
) -> Result<(Caller, GrantRead), ApiError> {
    if let Some(c) = id.quick_caller(path_session.as_deref()) {
        return Ok((c, GrantRead::default()));
    }
    let hosted = s.hosted.is_some();
    s.store
        .call(move |st| {
            let c = match id.caller(st, path_session.as_deref()) {
                Ok(c) => c,
                Err(e) => return Ok(Err(e)),
            };
            let read = match &c {
                Caller::PersonAgent { person, rights, .. } => GrantRead {
                    allowed: match &right {
                        Some((r, aid)) => Some(grant_at(
                            st,
                            hosted,
                            rights,
                            person.as_deref(),
                            *r,
                            aid.as_str(),
                        )?),
                        None => None,
                    },
                    shared: match hosted {
                        true => Some(Arc::new(crate::hosted::shares_of(st, person.as_deref())?)),
                        false => None,
                    },
                },
                _ => GrantRead::default(),
            };
            Ok(Ok((c, read)))
        })
        .await
        .map_err(ApiError::from)?
}

impl FromRequestParts<AppState> for Caller {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, s: &AppState) -> Result<Self, ApiError> {
        let id = Identity::from_parts(&parts.headers, &parts.extensions, &s.token);
        let ps = path_session(parts, s).await;
        resolve(s, id, ps).await
    }
}

/// A route's caller, checked against the route's [`Need`] (M7): for a
/// person's agent, 403 `forbidden` on a route that serves the owner's
/// agents only, 404 when the route's path names a live page (`{aid}`), the
/// right `N::RIGHT` at the artifact the path names (403 `not_permitted`),
/// and for a `Filtered` route whose filter is not live, 503 `not_yet`. The
/// sessions the request names (path and `X-Clax-Session`) are the caller's
/// ([`Identity::caller`]). Every other caller passes as it is: the handler
/// decides what it may do.
///
/// A handler reaches an artifact only through [`Agent::artifact`] (its
/// path's `{aid}`) or [`Agent::named_artifact`] (one its query or body
/// names), which keep live pages and artifacts outside the agent's rights
/// from a person's agent.
pub struct Agent<N: Need> {
    pub caller: Caller,
    /// The `{aid}` the route's path names, as sent.
    raw_artifact: Option<String>,
    /// The request carried the daemon token.
    token: bool,
    /// A hosted daemon's scoped caller (a person's browser, the owner's,
    /// the daemon token): their reach, which limits them as a person's
    /// agent's rights limit it ([`crate::hosted::MemberRights`]).
    member: Option<crate::hosted::MemberRights>,
    /// On a hosted daemon, a person's agent's person's share rights: all
    /// that reaches an artifact another person made ([`grant_at`]).
    shared: Option<Arc<clax_core::rights::Rights>>,
    _n: PhantomData<N>,
}

impl<N: Need> Agent<N> {
    /// 401 `unauthorized` unless the request carried the daemon token or is
    /// an agent's: the gate of the routes that took only the token before
    /// agents of other machines could reach them.
    pub fn require_credential(&self) -> Result<(), ApiError> {
        if self.token || self.caller.is_agent() {
            Ok(())
        } else {
            Err(ApiError::unauthorized())
        }
    }

    /// The request carried the daemon token (the owner by hand or the
    /// owner's agent): what the daemon shows only to them, such as session
    /// IDs and clip paths. An owner browser's cookie alone does not count.
    pub fn holds_token(&self) -> bool {
        self.token
    }

    /// The grant of a person's agent; `None` for every other caller.
    pub fn grant(&self) -> Option<&str> {
        match &self.caller {
            Caller::PersonAgent { grant, .. } => Some(grant),
            _ => None,
        }
    }

    /// The artifact the route's path names (`{aid}`): 400 for a malformed
    /// ID, as the routes have always answered. For a person's agent the
    /// extractor has already checked it (live pages, rights).
    ///
    /// # Errors
    /// 400 for a malformed or missing ID.
    pub fn artifact(&self) -> Result<ArtifactId, ApiError> {
        crate::headers::parse_id(self.raw_artifact.as_deref().unwrap_or_default())
    }

    /// An artifact the request names outside its path (its query or body):
    /// 404 for one out of a scoped caller's reach; for a person's agent, 404
    /// for a live page, one that does not exist or one out of its reach,
    /// and 403 `not_permitted` unless its rights allow reading it; for any
    /// other caller, just the parse.
    ///
    /// # Errors
    /// As above, and 400 for a malformed ID.
    pub async fn named_artifact(&self, s: &AppState, raw: &str) -> Result<ArtifactId, ApiError> {
        let id = crate::headers::parse_id(raw)?;
        if let Some(m) = &self.member
            && !m
                .allows(s, (RightType::Artifacts, "read"), id.as_str())
                .await?
        {
            return Err(ApiError::not_found());
        }
        if let Caller::PersonAgent { person, rights, .. } = &self.caller {
            if s.live_ids.contains(id.as_str()) {
                return Err(ApiError::not_found());
            }
            let right = (RightType::Artifacts, "read");
            match allowed_at(s, rights, person, right, &id).await? {
                Some(true) => {}
                Some(false) => return Err(not_permitted(right)),
                None => return Err(ApiError::not_found()),
            }
        }
        Ok(id)
    }

    /// A hosted daemon's scoped caller's granted rights, which limit this
    /// request as a person's agent's limit it; `None` for any other caller.
    pub fn member_rights(&self) -> Option<Arc<clax_core::rights::Rights>> {
        self.member.as_ref().map(|m| m.rights.clone())
    }

    /// A hosted daemon's scoped caller (a person's browser, the owner's,
    /// the daemon token), with their reach; `None` for any other caller.
    pub fn member(&self) -> Option<&crate::hosted::MemberRights> {
        self.member.as_ref()
    }

    /// Which artifacts the caller may read, for a listing to leave out the
    /// others (spec §7.5: listing under location-limited rights).
    pub fn read_rights(&self) -> ReadRights {
        match (&self.caller, &self.member) {
            (
                Caller::PersonAgent {
                    person,
                    rights,
                    generation,
                    ..
                },
                _,
            ) => ReadRights {
                rights: Some((rights.clone(), person.clone())),
                shared: self.shared.clone(),
                agent: true,
                generation: *generation,
            },
            (_, Some(m)) => ReadRights {
                rights: Some((m.rights.clone(), m.person.clone())),
                shared: Some(m.shared.clone()),
                agent: false,
                generation: 0,
            },
            _ => ReadRights {
                rights: None,
                shared: None,
                agent: false,
                generation: 0,
            },
        }
    }

    /// For a person's agent, that its rights allow `right` at artifact `id`
    /// as well (a route whose right depends on what the request does).
    ///
    /// # Errors
    /// 403 `not_permitted` naming `right`; 404 for an artifact out of a
    /// person's agent's reach.
    pub async fn also_needs(
        &self,
        s: &AppState,
        right: (RightType, &'static str),
        id: &ArtifactId,
    ) -> Result<(), ApiError> {
        if let Caller::PersonAgent { person, rights, .. } = &self.caller {
            match allowed_at(s, rights, person, right, id).await? {
                Some(true) => {}
                Some(false) => return Err(not_permitted(right)),
                None => return Err(ApiError::not_found()),
            }
        }
        if let Some(m) = &self.member
            && !m.allows(s, right, id.as_str()).await?
        {
            return Err(member_not_permitted(right));
        }
        Ok(())
    }
}

/// Which artifacts a caller may read ([`Agent::read_rights`]): a person's
/// agent's rights and person, with the visibility generation read before
/// they were, or a hosted daemon's scoped caller's
/// ([`crate::hosted::MemberRights`]); every other caller reads every
/// artifact. On a hosted daemon the reach rule applies: the rights reach
/// only artifacts the owner or the person made, and the share rights
/// another person's.
#[derive(Clone)]
pub struct ReadRights {
    rights: Option<(Arc<clax_core::rights::Rights>, Option<String>)>,
    /// On a hosted daemon, the person's share rights: what reaches an
    /// artifact another person made.
    shared: Option<Arc<clax_core::rights::Rights>>,
    /// The rights are a person's agent's.
    agent: bool,
    /// The visibility generation the rights were read at (`0`: as the
    /// request's caller carried them).
    generation: u64,
}

impl ReadRights {
    /// Whether the caller may read artifact `a` (`own`: one its person
    /// created); on a hosted daemon, one another person made only when its
    /// share with the caller's person reads it too.
    pub fn allows(&self, a: &clax_core::model::Artifact) -> bool {
        let read = |r: &clax_core::rights::Rights, own: &dyn Fn(&str) -> bool| {
            r.allows(RightType::Artifacts, "read", Some(&a.id), own)
        };
        match &self.rights {
            None => true,
            Some((rights, person)) => {
                let maker = a.authors.maker();
                let theirs = maker.is_none() || maker == person.as_deref();
                match &self.shared {
                    Some(shared) if !theirs => read(shared, &|_| false) && read(rights, &|_| false),
                    _ => read(rights, &|x| x == a.id && maker == person.as_deref()),
                }
            }
        }
    }

    /// Whether the caller may read a report queue's reports, as the triage
    /// routes ask of a member's agent: its rights hold Comments `read`
    /// somewhere (every other caller may).
    pub fn reads_reports(&self) -> bool {
        match &self.rights {
            None => true,
            Some((rights, _)) => rights.allows_somewhere(RightType::Comments, "read"),
        }
    }

    /// Whether it is a person's agent's.
    pub fn is_person_agent(&self) -> bool {
        self.agent
    }

    /// Whether it leaves anything out: a person's agent's, or a hosted
    /// daemon's signed-in person's.
    pub fn filters(&self) -> bool {
        self.rights.is_some()
    }

    /// A person's agent's rights as of visibility generation `seen` (read
    /// before calling), for grant `grant`'s session `session`, and a hosted
    /// daemon's scoped caller's (the owner's agents included): these when
    /// they were read at `seen`, else read again from the store (rights and
    /// shares follow the visibility generation, M17); every other caller's
    /// as they are. So a request reads them once unless the generation
    /// moves, and a share that ends during a long poll applies at its next
    /// take.
    ///
    /// # Errors
    /// `grant_revoked` once the grant has ended; the store's.
    pub fn current(
        &self,
        st: &clax_store::Store,
        grant: Option<&str>,
        session: &str,
        seen: u64,
    ) -> clax_core::Result<ReadRights> {
        match grant {
            Some(g) if self.is_person_agent() && self.generation != seen => {
                let gc = st.grant_caller(g, Some(session))?;
                let shared = match self.shared {
                    Some(_) => Some(Arc::new(crate::hosted::shares_of(
                        st,
                        gc.person.as_deref(),
                    )?)),
                    None => None,
                };
                Ok(ReadRights {
                    rights: Some((Arc::new(gc.rights), gc.person)),
                    shared,
                    agent: true,
                    generation: seen,
                })
            }
            None if !self.agent && self.shared.is_some() && self.generation != seen => {
                let m = match self.rights.as_ref().and_then(|(_, p)| p.as_deref()) {
                    Some(p) => crate::hosted::MemberRights::of_person(st, p)?,
                    None => crate::hosted::MemberRights::owner(st)?,
                };
                Ok(ReadRights {
                    rights: Some((m.rights, m.person)),
                    shared: Some(m.shared),
                    agent: false,
                    generation: seen,
                })
            }
            _ => Ok(self.clone()),
        }
    }
}

/// A person's agent writes content (artifacts, versions, assets,
/// comments, threads) and deletes artifacts, assets and threads only from a
/// session (400
/// `no_session`, spec §6.7): its person writes in a browser. Other callers
/// pass.
///
/// # Errors
/// As above.
pub fn person_agent_session(c: &Caller) -> Result<(), ApiError> {
    if let Caller::PersonAgent { session: None, .. } = c {
        return Err(ApiError::bad_request(
            "no_session",
            "an agent of another machine writes from a session: send X-Clax-Session",
        ));
    }
    Ok(())
}

/// Whether `c` administers artifact `aid`: may change who may do what
/// there, its pinned flag, capabilities and root contract included. A
/// person and that person's agents do at an artifact the person made; the
/// owner and the owner's agents at every artifact on a local daemon, and
/// on a `hosted` one at the artifacts the owner made alone. Another
/// person's update right (an editor's, the owner's by a share included)
/// changes contents alone.
///
/// # Errors
/// The store's.
pub fn administers(
    st: &clax_store::Store,
    c: &Caller,
    aid: &str,
    hosted: bool,
) -> clax_core::Result<bool> {
    match c {
        Caller::Owner { .. }
        | Caller::OwnerAgent { .. }
        | Caller::PersonAgent { person: None, .. } => {
            if hosted {
                st.artifact_created_by(aid, None)
            } else {
                Ok(true)
            }
        }
        Caller::PersonAgent {
            person: Some(p), ..
        } => st.artifact_created_by(aid, Some(p)),
        Caller::Person { viewer } => st.artifact_created_by(aid, Some(&viewer.public_id)),
        Caller::Viewer { .. } | Caller::Anonymous => Ok(false),
    }
}

/// 403 `admin_only`: a change to an artifact's pinned flag, capabilities or
/// root contract from a caller that does not administer it
/// ([`administers`]).
pub fn admin_only() -> ApiError {
    ApiError::forbidden(
        "admin_only",
        "only the page's maker (on a local Clax, the owner too) changes its pin or capabilities, or moves it to another root contract",
    )
}

/// 400 `invalid_via_page`: the page marker (`x-clax-via: page`, or a
/// comment's `via_page`) from a person's agent. Only a page running in a
/// browser writes as a page; a grant's request never does.
pub fn invalid_via_page() -> ApiError {
    ApiError::bad_request(
        "invalid_via_page",
        "only a page running in a browser writes as a page; an agent of another machine never does",
    )
}

/// Whether `headers` carry the page marker (`x-clax-via: page`, which the
/// shell's capabilities send for a page's writes): refused from a person's
/// agent ([`invalid_via_page`]).
///
/// # Errors
/// As above.
pub fn page_marker(c: &Caller, headers: &HeaderMap) -> Result<bool, ApiError> {
    let page = headers
        .get(crate::headers::VIA_HEADER)
        .and_then(|v| v.to_str().ok())
        == Some("page");
    if page && matches!(c, Caller::PersonAgent { .. }) {
        return Err(invalid_via_page());
    }
    Ok(page)
}

/// Whether a grant's `rights` (its person `person`, `None` the owner's
/// row) allow `(kind, action)` at artifact `aid`, `own` meaning created by
/// `person`. On a hosted daemon (`hosted`) the reach rule applies: `None`
/// for an artifact out of reach (gone, or another person's not shared with
/// `person`), which the caller answers as one that does not exist; at
/// another person's artifact shared with `person`, the rights and the
/// share's must both allow it.
///
/// # Errors
/// The store's.
pub fn grant_at(
    st: &clax_store::Store,
    hosted: bool,
    rights: &clax_core::rights::Rights,
    person: Option<&str>,
    (kind, action): (RightType, &str),
    aid: &str,
) -> clax_core::Result<Option<bool>> {
    use clax_store::reach::Reach;
    let own = |x: &str| st.artifact_created_by(x, person).unwrap_or(false);
    if !hosted {
        return Ok(Some(rights.allows(kind, action, Some(aid), &own)));
    }
    let none = |_: &str| false;
    match st.reach(aid, person)? {
        Reach::Gone => Ok(None),
        Reach::Within => Ok(Some(rights.allows(kind, action, Some(aid), &own))),
        Reach::Beyond => {
            let shared = crate::hosted::shares_of(st, person)?;
            if !shared.allows(RightType::Artifacts, "read", Some(aid), &none) {
                return Ok(None);
            }
            Ok(Some(
                rights.allows(kind, action, Some(aid), &none)
                    && shared.allows(kind, action, Some(aid), &none),
            ))
        }
    }
}

/// [`grant_at`] on the blocking pool, on this daemon.
async fn allowed_at(
    s: &AppState,
    rights: &Arc<clax_core::rights::Rights>,
    person: &Option<String>,
    right: (RightType, &'static str),
    id: &ArtifactId,
) -> Result<Option<bool>, ApiError> {
    let (rights, person, aid) = (rights.clone(), person.clone(), id.as_str().to_string());
    let hosted = s.hosted.is_some();
    s.store_call(move |st| grant_at(st, hosted, &rights, person.as_deref(), right, &aid))
        .await
}

/// A route that refuses a person's agent (spec §7.5, `Denied`): 403
/// `forbidden` for a `Clax-Grant` request. A token request whose path names
/// a session is checked as [`Identity::caller`] does, so the token never
/// names another credential's session (M4). The handler calls
/// [`DeniedToGrants::refuse_agents`] when it builds a view of others'
/// content or streams events: those serve people, not agents.
pub struct DeniedToGrants {
    who: Identity,
    path_session: Option<String>,
}

impl DeniedToGrants {
    /// 403 `not_for_agents` for the owner's agents (the token with a session
    /// in its path or `X-Clax-Session`, or the agent-channel marker).
    ///
    /// # Errors
    /// As above.
    pub fn refuse_agents(&self) -> Result<(), ApiError> {
        let agent = self.who.token
            && (self.who.agent_marker
                || self.who.header_session.is_some()
                || self.path_session.is_some());
        if agent {
            Err(crate::auth::not_for_agents())
        } else {
            Ok(())
        }
    }

    /// The request carried the daemon token (the owner by hand or the
    /// owner's agent): what the daemon shows only to them.
    pub fn holds_token(&self) -> bool {
        self.who.token
    }

    /// The request's caller, resolved in full (a store read for some).
    ///
    /// # Errors
    /// [`Identity::caller`]'s.
    pub async fn caller(&self, s: &AppState) -> Result<Caller, ApiError> {
        resolve(s, self.who.clone(), self.path_session.clone()).await
    }
}

impl FromRequestParts<AppState> for DeniedToGrants {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, s: &AppState) -> Result<Self, ApiError> {
        if crate::auth::is_grant_request(&parts.headers) {
            return Err(crate::auth::grants_refused());
        }
        let who = Identity::from_parts(&parts.headers, &parts.extensions, &s.token);
        let path_session = path_session(parts, s).await;
        let d = DeniedToGrants { who, path_session };
        if d.who.token && d.path_session.is_some() {
            // M4: the path's session must be the token's.
            d.caller(s).await?;
        }
        Ok(d)
    }
}

/// A route of the grant flow (spec §6.3, §7.5 `Grant`): its handler checks
/// the GNAP credentials and signature itself.
pub struct GrantFlow;

impl FromRequestParts<AppState> for GrantFlow {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(_: &mut Parts, _: &AppState) -> Result<Self, Self::Rejection> {
        Ok(GrantFlow)
    }
}

/// [`Agent`] on a route that took only the daemon token before agents of
/// other machines could reach it: every other caller is 401
/// `unauthorized` before anything else is extracted, as before.
pub struct TokenOrAgent<N: Need>(pub Agent<N>);

impl<N: Need> FromRequestParts<AppState> for TokenOrAgent<N> {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, s: &AppState) -> Result<Self, ApiError> {
        if !crate::auth::is_grant_request(&parts.headers)
            && !crate::auth::has_token(&parts.headers, &s.token)
        {
            return Err(ApiError::unauthorized());
        }
        let a = Agent::<N>::from_request_parts(parts, s).await?;
        a.require_credential()?;
        Ok(TokenOrAgent(a))
    }
}

/// 403 `not_permitted`: a hosted daemon's signed-in person's rights lack
/// `right`.
pub(crate) fn member_not_permitted((kind, action): (RightType, &'static str)) -> ApiError {
    let mut e = ApiError::forbidden(
        "not_permitted",
        format!(
            "your rights here do not let you {action} ({})",
            kind.as_str()
        ),
    );
    e.extra.insert(
        "right".into(),
        serde_json::json!({"type": kind.as_str(), "action": action}),
    );
    e
}

/// 403 `not_permitted`: the caller's rights lack `right`.
fn not_permitted((kind, action): (RightType, &'static str)) -> ApiError {
    let mut e = ApiError::forbidden(
        "not_permitted",
        format!("this agent may not {action} ({}) here", kind.as_str()),
    );
    e.extra.insert(
        "right".into(),
        serde_json::json!({"type": kind.as_str(), "action": action}),
    );
    e
}

impl<N: Need> FromRequestParts<AppState> for Agent<N> {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, s: &AppState) -> Result<Self, ApiError> {
        let id = Identity::from_parts(&parts.headers, &parts.extensions, &s.token);
        let token = id.token;
        let ps = path_session(parts, s).await;
        let raw_artifact = RawPathParams::from_request_parts(parts, s)
            .await
            .ok()
            .and_then(|p| {
                p.iter()
                    .find(|(k, _)| *k == "aid")
                    .map(|(_, v)| v.to_string())
            });
        // The right at the path's artifact is read with the caller.
        let right = N::RIGHT.zip(
            raw_artifact
                .as_deref()
                .and_then(|a| ArtifactId::parse(a).ok()),
        );
        let (caller, read) = resolve_allowed(s, id, ps, right).await?;
        if let Caller::PersonAgent { person, rights, .. } = &caller {
            if !N::GRANTS {
                return Err(crate::auth::grants_refused());
            }
            let artifact = raw_artifact
                .as_deref()
                .map(|a| ArtifactId::parse(a).map_err(|_| ApiError::not_found()))
                .transpose()?;
            // Live pages are the owner's own browsing: never an agent's of
            // another machine (spec §7.5, chrome-overlay L10).
            if artifact
                .as_ref()
                .is_some_and(|a| s.live_ids.contains(a.as_str()))
            {
                return Err(ApiError::not_found());
            }
            if let Some((kind, action)) = N::RIGHT {
                let allowed = match &artifact {
                    Some(a) => match read.allowed {
                        Some(b) => b,
                        None => allowed_at(s, rights, person, (kind, action), a).await?,
                    },
                    None if action == "create" => {
                        Some(rights.allows(kind, action, None, &|_| false))
                    }
                    None => Some(rights.allows_somewhere(kind, action)),
                };
                match allowed {
                    Some(true) => {}
                    Some(false) => return Err(not_permitted((kind, action))),
                    // Out of its reach: as one that does not exist.
                    None => return Err(ApiError::not_found()),
                }
            }
            if N::CLASS == Class::Filtered && !FILTERED_LIVE.contains(&N::NAME) {
                return Err(not_yet());
            }
        }
        // A hosted daemon's scoped caller (a person's browser, the owner's,
        // the daemon token, a person's own device or the owner's): their
        // reach limits them as a person's agent's rights limit it. A
        // person's agent carries its own (above).
        let member = match (&caller, parts.extensions.get::<PersonDevice>()) {
            (Caller::PersonAgent { .. }, _) => None,
            (_, Some(d)) => {
                let who = d.who.clone();
                s.store_call(move |st| crate::hosted::MemberRights::of_session(st, &who))
                    .await?
            }
            _ => parts
                .extensions
                .get::<crate::hosted::HostedRequest>()
                .and_then(|h| h.member.clone()),
        };
        if let (Some(m), Some((kind, action))) = (&member, N::RIGHT) {
            let artifact = raw_artifact
                .as_deref()
                .map(|a| ArtifactId::parse(a).map_err(|_| ApiError::not_found()))
                .transpose()?;
            let allowed = match &artifact {
                Some(a) => m.allows(s, (kind, action), a.as_str()).await?,
                None if action == "create" => m.rights.allows(kind, action, None, &|_| false),
                None => m.rights.allows_somewhere(kind, action),
            };
            if !allowed {
                // Out of reach (a path outside `/api/artifacts/<aid>`,
                // which the gate has not checked): as one that does not
                // exist.
                if let Some(a) = &artifact
                    && !m
                        .allows(s, (RightType::Artifacts, "read"), a.as_str())
                        .await?
                {
                    return Err(ApiError::not_found());
                }
                return Err(member_not_permitted((kind, action)));
            }
        }
        Ok(Agent {
            caller,
            raw_artifact,
            token,
            member,
            shared: read.shared,
            _n: PhantomData,
        })
    }
}

/// The grant a request's signature was verified for, set by
/// [`verify_layer`] for [`Identity`].
#[derive(Clone, Debug)]
pub struct VerifiedGrant {
    pub grant_id: String,
}

/// What [`authenticate`] found in a `Clax-Grant` request's headers, for
/// [`verify_layer`].
#[derive(Clone)]
struct GrantHead {
    grant_id: String,
    key: [u8; 32],
    token: Secret,
    head: grant_auth::Head,
}

/// A body over this is read for one request of a key at a time.
pub const LARGE_BODY: usize = 1024 * 1024;
/// Requests of one key that may wait for its permit.
pub const KEY_QUEUE: usize = 4;
/// The longest wait for a key's permit or for budget.
pub const WAIT: Duration = Duration::from_secs(30);
/// Unverified bytes in flight, overall.
pub const BUDGET: usize = 128 * 1024 * 1024;
/// How long an unverified body may take before its rate counts.
pub const GRACE: Duration = Duration::from_secs(10);
/// The slowest an unverified body may arrive on average after [`GRACE`],
/// in bytes a second.
pub const MIN_RATE: u64 = 64 * 1024;
/// Unverified bytes of bodies of at most [`LARGE_BODY`] one key may have
/// in flight at once.
pub const SMALL_PER_KEY: usize = 8 * 1024 * 1024;

/// The longest an unverified body of `n` bytes (its declared length, or
/// for a chunked one the route's limit) may take to arrive in full:
/// [`GRACE`] and one second per MiB.
pub fn read_deadline(n: usize) -> Duration {
    GRACE + Duration::from_secs_f64(n as f64 / (1024.0 * 1024.0))
}

/// The clock of [`Gate`]'s waits and rates: Tokio's in the daemon, one the
/// test drives in tests.
pub trait Timer: Send + Sync {
    /// The time since some fixed start.
    fn now(&self) -> Duration;
    /// Completes once [`Timer::now`] reaches `at`.
    fn sleep_until(&self, at: Duration) -> BoxFuture<'static, ()>;
}

/// [`Timer`] on Tokio's clock.
pub struct TokioTimer(clax_rt::time::Instant);

impl Default for TokioTimer {
    fn default() -> Self {
        TokioTimer(clax_rt::time::Instant::now())
    }
}

impl Timer for TokioTimer {
    fn now(&self) -> Duration {
        self.0.elapsed()
    }
    fn sleep_until(&self, at: Duration) -> BoxFuture<'static, ()> {
        Box::pin(clax_rt::time::sleep_until(self.0 + at))
    }
}

struct Slot {
    sem: Arc<Semaphore>,
    waiting: usize,
}

/// The bounds on unverified bodies (spec §6.6): one large body per key at a
/// time with a short queue, a budget of bytes overall, and a minimum rate.
pub struct Gate {
    budget: Arc<Semaphore>,
    budget_total: usize,
    keys: Mutex<HashMap<[u8; 32], Slot>>,
    /// Unverified bytes of small bodies in flight, by key.
    small: Mutex<HashMap<[u8; 32], usize>>,
    timer: Arc<dyn Timer>,
    /// Unverified bytes read, ever.
    read: AtomicU64,
    /// Requests waiting for budget.
    budget_waiting: std::sync::atomic::AtomicUsize,
    /// Woken whenever bytes are read or a request joins or leaves a queue
    /// or takes a permit (for tests that wait on the gate).
    changed: tokio::sync::Notify,
}

/// What a [`Gate`] holds now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub struct GateState {
    /// Bytes of budget reserved.
    pub reserved: usize,
    /// Keys whose permit is held.
    pub held: usize,
    /// Requests waiting for a key's permit.
    pub queued: usize,
    /// Requests waiting for budget.
    pub budget_waiting: usize,
    /// Unverified bytes of small bodies in flight, every key's.
    pub small: usize,
    /// Unverified bytes read since the daemon started.
    pub read: u64,
}

impl Gate {
    pub fn new(timer: Arc<dyn Timer>) -> Gate {
        Gate::with_budget(timer, BUDGET)
    }

    /// A gate whose overall budget is `budget` bytes (tests).
    pub fn with_budget(timer: Arc<dyn Timer>, budget: usize) -> Gate {
        Gate {
            budget: Arc::new(Semaphore::new(budget)),
            budget_total: budget,
            keys: Mutex::new(HashMap::new()),
            small: Mutex::new(HashMap::new()),
            timer,
            read: AtomicU64::new(0),
            budget_waiting: Default::default(),
            changed: tokio::sync::Notify::new(),
        }
    }

    /// Returns once `f` holds of the gate's state; `None` after `limit`
    /// of real time.
    pub async fn wait_until(
        &self,
        f: impl Fn(GateState) -> bool,
        limit: Duration,
    ) -> Option<GateState> {
        let deadline = clax_rt::time::Instant::now() + limit;
        loop {
            let changed = self.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            let now = self.state();
            if f(now) {
                return Some(now);
            }
            if clax_rt::time::timeout_at(deadline, changed).await.is_err() {
                return None;
            }
        }
    }

    pub fn state(&self) -> GateState {
        let keys = grant_auth::lock(&self.keys);
        GateState {
            reserved: self.budget_total - self.budget.available_permits(),
            held: keys
                .values()
                .filter(|s| s.sem.available_permits() == 0)
                .count(),
            queued: keys.values().map(|s| s.waiting).sum(),
            budget_waiting: self.budget_waiting.load(Ordering::SeqCst),
            small: grant_auth::lock(&self.small).values().sum(),
            read: self.read.load(Ordering::SeqCst),
        }
    }

    /// Forgets `key`'s slot when nothing holds or waits for it.
    fn tidy(&self, key: &[u8; 32]) {
        let mut keys = grant_auth::lock(&self.keys);
        if keys
            .get(key)
            .is_some_and(|s| s.waiting == 0 && s.sem.available_permits() == 1)
        {
            keys.remove(key);
        }
        drop(keys);
        self.changed.notify_waiters();
    }

    /// `key`'s permit to read a large body: at once, or after waiting in
    /// its queue (at most [`KEY_QUEUE`], at most [`WAIT`]).
    ///
    /// # Errors
    /// 429 `limit_reached` when the queue is full or the wait ends.
    async fn key_permit(self: &Arc<Self>, key: [u8; 32]) -> Result<KeyPermit, ApiError> {
        let sem = {
            let mut keys = grant_auth::lock(&self.keys);
            let slot = keys.entry(key).or_insert_with(|| Slot {
                sem: Arc::new(Semaphore::new(1)),
                waiting: 0,
            });
            if let Ok(p) = slot.sem.clone().try_acquire_owned() {
                self.changed.notify_waiters();
                return Ok(KeyPermit {
                    gate: self.clone(),
                    key,
                    permit: Some(p),
                });
            }
            if slot.waiting >= KEY_QUEUE {
                return Err(limit_reached());
            }
            slot.waiting += 1;
            slot.sem.clone()
        };
        self.changed.notify_waiters();
        let waiting = Waiting {
            gate: self.clone(),
            key,
        };
        let deadline = self.timer.sleep_until(self.timer.now() + WAIT);
        let got = tokio::select! {
            p = sem.acquire_owned() => p.ok(),
            () = deadline => None,
        };
        drop(waiting);
        match got {
            Some(p) => Ok(KeyPermit {
                gate: self.clone(),
                key,
                permit: Some(p),
            }),
            None => Err(limit_reached()),
        }
    }

    /// Reserves `n` bytes of the budget, waiting at most [`WAIT`].
    ///
    /// # Errors
    /// 503 `busy` when they cannot be reserved in time, or ever.
    async fn reserve(&self, n: usize) -> Result<Option<OwnedSemaphorePermit>, ApiError> {
        if n == 0 {
            return Ok(None);
        }
        let Ok(count) = u32::try_from(n) else {
            return Err(busy());
        };
        if n > self.budget_total {
            return Err(busy());
        }
        if let Ok(p) = self.budget.clone().try_acquire_many_owned(count) {
            self.changed.notify_waiters();
            return Ok(Some(p));
        }
        let _waiting = BudgetWaiting::new(self);
        let deadline = self.timer.sleep_until(self.timer.now() + WAIT);
        tokio::select! {
            p = self.budget.clone().acquire_many_owned(count) => p.map(Some).map_err(|_| busy()),
            () = deadline => Err(busy()),
        }
    }
}

/// A request's share of its key's small-body allowance
/// ([`SMALL_PER_KEY`]); returned when dropped.
struct Small {
    gate: Arc<Gate>,
    key: [u8; 32],
    n: usize,
}

impl Small {
    fn new(gate: &Arc<Gate>, key: [u8; 32]) -> Small {
        Small {
            gate: gate.clone(),
            key,
            n: 0,
        }
    }

    /// Takes `n` more bytes of the key's allowance.
    ///
    /// # Errors
    /// 429 `limit_reached` when the key would pass [`SMALL_PER_KEY`].
    fn add(&mut self, n: usize) -> Result<(), ApiError> {
        let mut small = grant_auth::lock(&self.gate.small);
        let used = small.entry(self.key).or_default();
        if *used + n > SMALL_PER_KEY {
            return Err(limit_reached());
        }
        *used += n;
        self.n += n;
        drop(small);
        self.gate.changed.notify_waiters();
        Ok(())
    }
}

impl Drop for Small {
    fn drop(&mut self) {
        let mut small = grant_auth::lock(&self.gate.small);
        if let Some(used) = small.get_mut(&self.key) {
            *used -= self.n;
            if *used == 0 {
                small.remove(&self.key);
            }
        }
        drop(small);
        self.gate.changed.notify_waiters();
    }
}

/// A request waiting for budget; counted until dropped.
struct BudgetWaiting<'a>(&'a Gate);

impl<'a> BudgetWaiting<'a> {
    fn new(gate: &'a Gate) -> Self {
        gate.budget_waiting.fetch_add(1, Ordering::SeqCst);
        gate.changed.notify_waiters();
        BudgetWaiting(gate)
    }
}

impl Drop for BudgetWaiting<'_> {
    fn drop(&mut self) {
        self.0.budget_waiting.fetch_sub(1, Ordering::SeqCst);
        self.0.changed.notify_waiters();
    }
}

/// A request waiting in a key's queue; leaves it when dropped.
struct Waiting {
    gate: Arc<Gate>,
    key: [u8; 32],
}

impl Drop for Waiting {
    fn drop(&mut self) {
        if let Some(s) = grant_auth::lock(&self.gate.keys).get_mut(&self.key) {
            s.waiting -= 1;
        }
        self.gate.tidy(&self.key);
    }
}

/// A key's permit to read a large unverified body; released when dropped.
struct KeyPermit {
    gate: Arc<Gate>,
    key: [u8; 32],
    permit: Option<OwnedSemaphorePermit>,
}

impl Drop for KeyPermit {
    fn drop(&mut self) {
        drop(self.permit.take());
        self.gate.tidy(&self.key);
    }
}

/// 503 `not_yet`: a `Filtered` route whose filter is not live.
fn not_yet() -> ApiError {
    ApiError::new(
        StatusCode::SERVICE_UNAVAILABLE,
        "not_yet",
        "this route is not yet available to agents of another machine",
    )
}

fn limit_reached() -> ApiError {
    ApiError::new(
        StatusCode::TOO_MANY_REQUESTS,
        "limit_reached",
        "this machine is already sending large requests: retry shortly",
    )
}

fn busy() -> ApiError {
    ApiError::new(
        StatusCode::SERVICE_UNAVAILABLE,
        "busy",
        "the daemon is reading too much at once: retry shortly",
    )
}

fn too_large(limit: usize) -> ApiError {
    ApiError::new(
        StatusCode::PAYLOAD_TOO_LARGE,
        "body_too_large",
        format!("this route's request body holds at most {limit} bytes"),
    )
}

fn timeout() -> ApiError {
    ApiError::new(
        StatusCode::REQUEST_TIMEOUT,
        "timeout",
        "the request body arrived too slowly",
    )
}

/// The one `Authorization` value of a grant request, or the refusal of a
/// request with several (a credential never falls back to another).
fn grant_token(headers: &HeaderMap) -> Result<Secret, Refusal> {
    let mut all = headers.get_all(header::AUTHORIZATION).iter();
    let (Some(v), None) = (all.next(), all.next()) else {
        return Err(grant_auth::invalid_token());
    };
    let v = v.to_str().map_err(|_| grant_auth::invalid_token())?;
    let (scheme, token) = v.split_once(' ').ok_or_else(grant_auth::invalid_token)?;
    let token = token.trim_matches(' ');
    if !scheme.eq_ignore_ascii_case(crate::auth::GRANT_SCHEME) || token.is_empty() {
        return Err(grant_auth::invalid_token());
    }
    Ok(Secret::new(token.to_string()))
}

/// Middleware: the header checks of a `Clax-Grant` request, before any of
/// its body is read (spec §6.6): no `Origin` or cookie (403
/// `forbidden_origin`), one `Authorization` naming an access token the
/// index knows (401 `invalid_token`; `grant_revoked` for an ended grant's),
/// a well-formed `Clax-Signature` (401 `invalid_signature`), `t` within the
/// skew (401 `stale_request`, with the daemon's `Date`), and a nonce not
/// yet spent (401 `replayed_request`; 429 `limit_reached` when the key has
/// spent its share); the nonce is not recorded here. Every other request
/// passes untouched.
pub async fn authenticate(State(s): State<AppState>, req: Request, next: Next) -> Response {
    if !crate::auth::is_grant_request(req.headers()) {
        return next.run(req).await;
    }
    if crate::auth::is_bearer_grant_request(req.headers()) {
        return match bearer_head(&s, req.headers()).await {
            Ok(b) => {
                let mut req = req;
                req.extensions_mut().insert(b);
                next.run(req).await
            }
            Err(r) => r.into_response(),
        };
    }
    let (mut parts, body) = req.into_parts();
    match check_head(&s, &parts) {
        Ok(g) => {
            parts.extensions.insert(g);
            next.run(Request::from_parts(parts, body)).await
        }
        Err(r) => r.into_response(),
    }
}

fn check_head(s: &AppState, parts: &Parts) -> Result<GrantHead, Refusal> {
    let st = &s.store;
    grant_auth::no_browser(&parts.headers)?;
    let token = grant_token(&parts.headers)?;
    let found = s
        .grant_auth
        .index
        .lookup(&secret::sha256(token.expose()))
        .filter(|g| g.kind == clax_store::people::CredentialKind::Access)
        .ok_or_else(grant_auth::invalid_token)?;
    if found.revoked {
        return Err(ApiError::new(
            StatusCode::UNAUTHORIZED,
            "grant_revoked",
            "this machine's grant was revoked: connect again",
        )
        .into());
    }
    let head = grant_auth::head(parts, st)?;
    let now = st.now_utc().timestamp();
    if head.header.t.abs_diff(now) > sig::MAX_SKEW_S.unsigned_abs() {
        return Err(grant_auth::refuse(SigError::Stale, st));
    }
    s.grant_auth
        .check_nonce(&found.key, &head.header.nonce, head.header.t, now)
        .map_err(|e| grant_auth::refuse(e, st))?;
    Ok(GrantHead {
        grant_id: found.grant_id,
        key: found.key,
        token,
        head,
    })
}

/// What [`authenticate`] found for an agent token (`Authorization: Bearer
/// cxa_…`): the bearer grant it holds, for [`verify_layer`] on the API and
/// for the remote MCP endpoint (`clax_server::routes::mcp_http`).
#[derive(Clone, Debug)]
pub struct BearerGrant {
    pub grant_id: String,
    /// The grant's scope ([`clax_store::queue_requests::QUEUE_REQUEST_SCOPE`]),
    /// for a grant that may reach [`SCOPED_ROUTES`] alone.
    pub scope: Option<String>,
}

/// The routes an agent token of a scoped grant reaches, by method and
/// route pattern, beside the remote MCP endpoint (whose tools' requests
/// come back through this layer, each checked here) and
/// [`crate::hosted::SELF_REVOKE_PATH`]: asking for a queue, reading
/// that request and taking its answer, and the session routes the MCP endpoint registers and
/// keeps its session by. Every other route refuses it 403 `forbidden`.
pub const SCOPED_ROUTES: &[(&str, &str)] = &[
    ("POST", "/api/queue-requests"),
    ("GET", "/api/queue-requests/{id}"),
    ("POST", "/api/queue-requests/{id}/take"),
    ("POST", "/api/sessions"),
    ("GET", "/api/sessions/{id}"),
    ("PATCH", "/api/sessions/{id}"),
];

/// Whether `method` at route pattern `matched` is one of
/// [`SCOPED_ROUTES`] (`HEAD` as `GET`).
pub fn scoped_route(method: &Method, matched: &str) -> bool {
    let m = if method == Method::HEAD {
        "GET"
    } else {
        method.as_str()
    };
    SCOPED_ROUTES
        .iter()
        .any(|(rm, rp)| *rm == m && *rp == matched)
}

/// The routes a person's own device reaches with its agent token, by
/// method and route pattern: an artifact's sharing (its people, its
/// general access, its Comments switch), the person's apps library
/// (`clax_server::hosted`), and an artifact's head, versions, bundles,
/// files and comment threads, which it reads as its person's browser does
/// ([`crate::identity::Identity::caller`]: no agent channel's filter). A device is an agent token that the Clax app's
/// device sign-in received ([`clax_store::Store::person_device_viewer`]);
/// every other agent token, and every other route, is refused as before.
pub const PERSON_DEVICE_ROUTES: &[(&str, &str)] = &[
    ("GET", "/api/hosted/artifacts/{aid}/sharing"),
    ("PUT", "/api/hosted/artifacts/{aid}/link"),
    ("PUT", "/api/hosted/artifacts/{aid}/shares"),
    ("DELETE", "/api/hosted/artifacts/{aid}/shares/{sid}"),
    ("PUT", "/api/hosted/artifacts/{aid}/comments"),
    ("GET", "/api/hosted/apps"),
    ("GET", "/api/artifacts/{aid}/head"),
    ("GET", "/api/artifacts/{aid}/versions/{n}"),
    ("GET", "/api/artifacts/{aid}/versions/{n}/bundle"),
    ("GET", "/api/artifacts/{aid}/versions/{n}/files/{*path}"),
    ("GET", "/api/artifacts/{aid}/threads"),
    ("GET", "/api/artifacts/{aid}/threads/{tid}"),
    ("GET", "/api/artifacts/{aid}/threads/{tid}/clip"),
];

/// The most bytes a person's device's request body on
/// [`PERSON_DEVICE_ROUTES`] may hold: each takes a small JSON object.
pub const PERSON_DEVICE_BODY_LIMIT: usize = 64 * 1024;

/// Whether `method` at route pattern `matched` is one of
/// [`PERSON_DEVICE_ROUTES`] (`HEAD` as `GET`).
pub fn person_device_route(method: &Method, matched: &str) -> bool {
    let m = if method == Method::HEAD {
        "GET"
    } else {
        method.as_str()
    };
    PERSON_DEVICE_ROUTES
        .iter()
        .any(|(rm, rp)| *rm == m && *rp == matched)
}

/// A person's own device on one of [`PERSON_DEVICE_ROUTES`], set by
/// [`verify_layer`]: its grant, and the person it speaks for, a member
/// here when the request was verified. The route acts for that person as
/// their browser's session would.
#[derive(Clone, Debug)]
pub struct PersonDevice {
    pub grant_id: String,
    pub who: clax_store::hosted::SessionViewer,
}

/// The header checks of an agent token's request: no `Origin` or cookie
/// (403 `forbidden_origin`), a hosted daemon (a local one takes no agent
/// token: 401 `invalid_token`), one `Authorization`, naming a live token of
/// an approved bearer grant (401 `invalid_token`). TLS carries the token;
/// no key signs the request, so there is no signature, skew or nonce.
async fn bearer_head(s: &AppState, headers: &HeaderMap) -> Result<BearerGrant, Refusal> {
    grant_auth::no_browser(headers)?;
    let token = crate::auth::bearer_agent_token(headers)
        .filter(|_| s.hosted.is_some())
        .ok_or_else(grant_auth::invalid_token)?
        .to_string();
    let found = s
        .store_call(move |st| st.bearer_grant_scoped(&token))
        .await?;
    let (grant_id, scope) = found.ok_or_else(grant_auth::invalid_token)?;
    Ok(BearerGrant { grant_id, scope })
}

/// Whether a request has no body: no or a zero `Content-Length`, and no
/// `Transfer-Encoding`.
pub(crate) fn bodyless(headers: &HeaderMap) -> bool {
    !headers.contains_key(header::TRANSFER_ENCODING)
        && headers
            .get(header::CONTENT_LENGTH)
            .is_none_or(|v| v.as_bytes() == b"0")
}

/// Reads an unverified body of at most `limit` bytes within the gate's
/// bounds: a key's permit for a large one and its small-body allowance for
/// a small one, the budget for every byte, the minimum rate after the
/// grace, and the absolute deadline ([`read_deadline`]). Permit, allowance
/// and budget are released when it returns.
pub(crate) async fn read_unverified(
    gate: &Arc<Gate>,
    key: [u8; 32],
    headers: &HeaderMap,
    body: Body,
    limit: usize,
) -> Result<Bytes, ApiError> {
    let declared = match headers.get(header::CONTENT_LENGTH) {
        Some(v) if !headers.contains_key(header::TRANSFER_ENCODING) => Some(
            v.to_str()
                .ok()
                .and_then(|v| v.parse::<usize>().ok())
                .ok_or_else(|| {
                    ApiError::bad_request("invalid_request", "a malformed Content-Length")
                })?,
        ),
        _ => None,
    };
    if declared.is_some_and(|n| n > limit) {
        return Err(too_large(limit));
    }
    let mut small = Some(Small::new(gate, key));
    let mut permit = match declared {
        Some(n) if n > LARGE_BODY => {
            small = None;
            Some(gate.key_permit(key).await?)
        }
        Some(n) => {
            if let Some(s) = small.as_mut() {
                s.add(n)?;
            }
            None
        }
        None => None,
    };
    let mut reserved = match declared {
        Some(n) => gate.reserve(n).await?,
        None => None,
    };
    let start = gate.timer.now();
    let whole = start + read_deadline(declared.unwrap_or(limit));
    let mut buf = Vec::with_capacity(declared.unwrap_or(0));
    let mut stream = body.into_data_stream();
    loop {
        // Past the deadline nothing more is taken, even a chunk that is
        // ready (a wait below may have lasted to it).
        if gate.timer.now() >= whole {
            return Err(timeout());
        }
        let allowed = Duration::from_secs_f64(buf.len() as f64 / MIN_RATE as f64);
        let deadline = gate
            .timer
            .sleep_until((start + allowed.max(GRACE)).min(whole));
        let chunk = tokio::select! {
            biased;
            c = stream.next() => c,
            () = deadline => return Err(timeout()),
        };
        let Some(chunk) = chunk else { break };
        let chunk = chunk.map_err(|_| {
            ApiError::bad_request("invalid_request", "the request body could not be read")
        })?;
        if buf.len() + chunk.len() > limit {
            return Err(too_large(limit));
        }
        if declared.is_none() {
            // Each wait ends at the deadline too.
            if let Some(more) = by(gate, whole, gate.reserve(chunk.len())).await? {
                match reserved.as_mut() {
                    Some(r) => r.merge(more),
                    None => reserved = Some(more),
                }
            }
            if buf.len() + chunk.len() > LARGE_BODY {
                if permit.is_none() {
                    small = None;
                    permit = Some(by(gate, whole, gate.key_permit(key)).await?);
                }
            } else if let Some(s) = small.as_mut() {
                s.add(chunk.len())?;
            }
        }
        gate.read.fetch_add(chunk.len() as u64, Ordering::SeqCst);
        gate.changed.notify_waiters();
        buf.extend_from_slice(&chunk);
    }
    drop((permit, reserved, small));
    Ok(Bytes::from(buf))
}

/// `wait`, or 408 `timeout` once the gate's clock reaches `deadline`.
async fn by<T>(
    gate: &Gate,
    deadline: Duration,
    wait: impl std::future::Future<Output = Result<T, ApiError>>,
) -> Result<T, ApiError> {
    tokio::select! {
        r = wait => r,
        () = gate.timer.sleep_until(deadline) => Err(timeout()),
    }
}

/// Route layer: verifies a `Clax-Grant` request's signature before its
/// handler runs, on every method (spec §6.6, M5), over the agent-side
/// headers ([`clax_core::sig::AGENT_HEADERS`]) of the very request it hands
/// on (one given twice is 401 `invalid_signature`, before the body is
/// read); reads an agent token's body within the same bounds
/// ([`verify_bearer`]); passes every other request through untouched, its
/// body unread. A route without a `need!` ([`ROUTES`]) is 403 `forbidden`
/// to an agent credential before anything is read.
pub async fn verify_layer(State(s): State<AppState>, mut req: Request, next: Next) -> Response {
    if let Some(b) = req.extensions_mut().remove::<BearerGrant>() {
        return verify_bearer(&s, b, req, next).await;
    }
    let Some(g) = req.extensions_mut().remove::<GrantHead>() else {
        if crate::auth::is_grant_request(req.headers()) {
            // Not authenticated: never reaches a handler.
            return grant_auth::invalid_token().into_response();
        }
        return next.run(req).await;
    };
    let need = req
        .extensions()
        .get::<MatchedPath>()
        .and_then(|m| need_of(req.method(), m.as_str()));
    let Some(need) = need.filter(|n| n.grants) else {
        return crate::auth::grants_refused().into_response();
    };
    if need.class == Class::Filtered && !FILTERED_LIVE.contains(&need.name) {
        // Closed to every agent of another machine: nothing to read.
        return not_yet().into_response();
    }
    let (mut parts, body) = req.into_parts();
    let st = &s.store;
    // The agent headers of the request handed on below, read once.
    let agent = match grant_auth::agent_headers(&parts.headers, st) {
        Ok(a) => a,
        Err(r) => return r.into_response(),
    };
    let body = if bodyless(&parts.headers) {
        Bytes::new()
    } else {
        match read_unverified(&s.agent_gate, g.key, &parts.headers, body, need.limit).await {
            Ok(b) => b,
            Err(e) => return e.into_response(),
        }
    };
    let started = std::time::Instant::now();
    let verified = sig::verify(
        &g.key,
        &grant_auth::input(&g.head, &body, Some(g.token.expose()), agent),
        &g.head.header.sig,
    );
    s.verify_times.record(started.elapsed());
    if !verified {
        return grant_auth::refuse(SigError::Bad, st).into_response();
    }
    let now = st.now_utc().timestamp();
    if let Err(e) = s
        .grant_auth
        .record_nonce(&g.key, &g.head.header.nonce, g.head.header.t, now)
    {
        return grant_auth::refuse(e, st).into_response();
    }
    if s.grant_auth.use_due(&g.grant_id, now) {
        let (store, gid) = (s.store.clone(), g.grant_id.clone());
        clax_rt::spawn(async move {
            if let Err(e) = store.call(move |st| st.note_grant_use(&gid)).await {
                tracing::warn!(error = %e, "noting a grant's use failed");
            }
        });
    }
    parts.extensions.insert(VerifiedGrant {
        grant_id: g.grant_id,
    });
    next.run(Request::from_parts(parts, Body::from(body))).await
}

/// The [`Gate`] key of bearer grant `grant_id`: every body of its agent
/// token shares one key's permit and small-body allowance, apart from every
/// signing key's (a hash with its own prefix, never a public key).
fn bearer_key(grant_id: &str) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    Sha256::new()
        .chain_update(b"clax bearer grant body\0")
        .chain_update(grant_id.as_bytes())
        .finalize()
        .into()
}

/// [`verify_layer`] for an agent token: the route must be one a grant may
/// reach, as for a signed request; with nothing to verify, the bearer grant
/// is the request's ([`VerifiedGrant`]). Its body is read before it is
/// handed on as a signed request's is ([`read_unverified`], keyed by the
/// grant), within the route's limit. The remote MCP endpoint
/// (`clax_server::routes::mcp_http`), which serves agent tokens, is handed the
/// [`BearerGrant`] instead, its body read the same way within the publish
/// limit. `DELETE` [`crate::hosted::SELF_REVOKE_PATH`], where the token
/// revokes itself, is handed the [`BearerGrant`] too, its body unread (the
/// handler reads none). On [`PERSON_DEVICE_ROUTES`], the token of a
/// person's own device is handed [`PersonDevice`] beside its
/// [`VerifiedGrant`] (which its audit rows name), its body read within
/// [`PERSON_DEVICE_BODY_LIMIT`];
/// any other token is refused there as on every route outside a grant's.
/// A scoped grant's token reaches [`SCOPED_ROUTES`] alone beside those two.
async fn verify_bearer(s: &AppState, b: BearerGrant, mut req: Request, next: Next) -> Response {
    let matched = req.extensions().get::<MatchedPath>().map(|m| m.as_str());
    let self_revoke =
        matched == Some(crate::hosted::SELF_REVOKE_PATH) && req.method() == Method::DELETE;
    if matched == Some(crate::headers::MCP_JSON_PATH) {
        let limit = crate::limits::PUBLISH_BODY_LIMIT;
        let mut req = match gated(s, &b, req, limit).await {
            Ok(r) => r,
            Err(e) => return e.into_response(),
        };
        req.extensions_mut().insert(b);
        return next.run(req).await;
    }
    if self_revoke {
        // The handler reads no body.
        req.extensions_mut().insert(b);
        return next.run(req).await;
    }
    if b.scope.is_some() && !matched.is_some_and(|m| scoped_route(req.method(), m)) {
        return crate::auth::grants_refused().into_response();
    }
    if matched.is_some_and(|m| person_device_route(req.method(), m)) {
        let gid = b.grant_id.clone();
        let who = match s.store_call(move |st| st.person_device_viewer(&gid)).await {
            Ok(w) => w,
            Err(e) => return e.into_response(),
        };
        if let Some(who) = who {
            req = match gated(s, &b, req, PERSON_DEVICE_BODY_LIMIT).await {
                Ok(r) => r,
                Err(e) => return e.into_response(),
            };
            note_use(s, &b.grant_id);
            req.extensions_mut().insert(VerifiedGrant {
                grant_id: b.grant_id.clone(),
            });
            req.extensions_mut().insert(PersonDevice {
                grant_id: b.grant_id,
                who,
            });
            return next.run(req).await;
        }
    }
    let need = req
        .extensions()
        .get::<MatchedPath>()
        .and_then(|m| need_of(req.method(), m.as_str()));
    let Some(need) = need.filter(|n| n.grants) else {
        return crate::auth::grants_refused().into_response();
    };
    if need.class == Class::Filtered && !FILTERED_LIVE.contains(&need.name) {
        return not_yet().into_response();
    }
    req = match gated(s, &b, req, need.limit).await {
        Ok(r) => r,
        Err(e) => return e.into_response(),
    };
    note_use(s, &b.grant_id);
    req.extensions_mut().insert(VerifiedGrant {
        grant_id: b.grant_id,
    });
    next.run(req).await
}

/// Notes bearer grant `grant_id`'s use, when one is due, off the request.
fn note_use(s: &AppState, grant_id: &str) {
    let now = s.store.now_utc().timestamp();
    if s.grant_auth.use_due(grant_id, now) {
        let (store, gid) = (s.store.clone(), grant_id.to_string());
        clax_rt::spawn(async move {
            if let Err(e) = store.call(move |st| st.note_grant_use(&gid)).await {
                tracing::warn!(error = %e, "noting a grant's use failed");
            }
        });
    }
}

/// `req` with its body (at most `limit` bytes) read through the agent gate
/// under `b`'s key ([`read_unverified`]); a request whose body is known to
/// be empty as it is. Its body's own length decides, not its headers: an
/// in-process request (the MCP adapter's tools, through
/// `clax_server::loopback`) carries a body with no `Content-Length`.
async fn gated(
    s: &AppState,
    b: &BearerGrant,
    req: Request,
    limit: usize,
) -> Result<Request, ApiError> {
    use axum::body::HttpBody as _;
    if req.body().size_hint().exact() == Some(0) {
        return Ok(req);
    }
    let (parts, body) = req.into_parts();
    let key = bearer_key(&b.grant_id);
    let body = read_unverified(&s.agent_gate, key, &parts.headers, body, limit).await?;
    Ok(Request::from_parts(parts, Body::from(body)))
}

/// `GET /api/_test/agent/gate` (debug builds): what the gate holds.
#[cfg(debug_assertions)]
pub async fn test_gate(
    State(s): State<AppState>,
    _d: DeniedToGrants,
    _t: crate::auth::RequireToken,
) -> axum::Json<GateState> {
    axum::Json(s.agent_gate.state())
}

/// `GET /api/_test/caller` and `GET /api/_test/sessions/{id}/caller`
/// (debug builds): the caller the request resolves to.
#[cfg(debug_assertions)]
pub async fn test_caller(_d: DeniedToGrants, caller: Caller) -> axum::Json<serde_json::Value> {
    use serde_json::json;
    axum::Json(match &caller {
        Caller::Owner { browser } => json!({"caller": "owner", "browser": browser}),
        Caller::OwnerAgent { session } => json!({"caller": "owner_agent", "session": session}),
        Caller::PersonAgent {
            person,
            grant,
            session,
            ..
        } => {
            json!({"caller": "person_agent", "person": person, "grant": grant, "session": session})
        }
        Caller::Person { viewer } => json!({"caller": "person", "viewer": viewer.public_id}),
        Caller::Viewer { viewer } => json!({"caller": "viewer", "viewer": viewer.public_id}),
        Caller::Anonymous => json!({"caller": "anonymous"}),
    })
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;

    #[test]
    fn needs_are_found_by_method_and_matched_path_only() {
        assert_eq!(
            need_of(&Method::GET, "/api/sessions").map(|n| n.name),
            Some("SessionsList")
        );
        assert_eq!(
            need_of(&Method::HEAD, "/api/sessions").map(|n| n.name),
            Some("SessionsList")
        );
        assert_eq!(
            need_of(&Method::POST, "/api/sessions").map(|n| n.name),
            Some("SessionsRegister")
        );
        assert!(need_of(&Method::DELETE, "/api/sessions").is_none());
        assert!(need_of(&Method::GET, "/api/sessions/x").is_none());
        assert!(need_of(&Method::GET, "/api/inbox").is_none());
        let p = need_of(&Method::POST, "/api/artifacts/{aid}/versions").unwrap();
        assert_eq!(p.limit, crate::limits::PUBLISH_BODY_LIMIT);
        assert_eq!(p.right, Some((RightType::Artifacts, "update")));
        assert_eq!(p.class, Class::Filtered);
    }

    /// `DEFAULT_LIMIT` is axum's own default, which the routes without a
    /// layer of their own keep.
    #[tokio::test]
    async fn the_default_limit_is_axums() {
        use tower::ServiceExt;
        let app = axum::Router::new().route(
            "/",
            axum::routing::post(|b: Bytes| async move { b.len().to_string() }),
        );
        for (n, want) in [(DEFAULT_LIMIT, 200), (DEFAULT_LIMIT + 1, 413)] {
            let req = Request::post("/")
                .header(header::CONTENT_LENGTH, n)
                .body(Body::from(vec![0u8; n]))
                .unwrap();
            let res = app.clone().oneshot(req).await.unwrap();
            assert_eq!(res.status().as_u16(), want, "{n}");
        }
    }

    /// A [`Timer`] whose time moves only by [`Stepped::advance`].
    #[derive(Default)]
    struct Stepped(Mutex<SteppedState>);

    /// The time a [`Stepped`] reads, and each pending sleep's deadline.
    type SteppedState = (Duration, Vec<(Duration, tokio::sync::oneshot::Sender<()>)>);

    impl Timer for Stepped {
        fn now(&self) -> Duration {
            self.0.lock().unwrap().0
        }
        fn sleep_until(&self, at: Duration) -> BoxFuture<'static, ()> {
            let (tx, rx) = tokio::sync::oneshot::channel();
            self.0.lock().unwrap().1.push((at, tx));
            Box::pin(async move {
                if rx.await.is_err() {
                    std::future::pending::<()>().await;
                }
            })
        }
    }

    impl Stepped {
        fn advance(&self, d: Duration) {
            let mut st = self.0.lock().unwrap();
            st.0 += d;
            let now = st.0;
            for (at, tx) in std::mem::take(&mut st.1) {
                if at <= now {
                    let _ = tx.send(());
                } else {
                    st.1.push((at, tx));
                }
            }
        }
    }

    #[tokio::test]
    async fn a_queued_body_and_a_budget_wait_end_after_thirty_seconds() {
        let timer = Arc::new(Stepped::default());
        let gate = Arc::new(Gate::with_budget(timer.clone(), 4));
        let key = [1u8; 32];
        let held = gate.key_permit(key).await.unwrap();
        let reserved = gate.reserve(4).await.unwrap();
        let (g, k) = (gate.clone(), key);
        let queued = tokio::spawn(async move { g.key_permit(k).await.err().map(|e| e.code) });
        let g = gate.clone();
        let waiting = tokio::spawn(async move { g.reserve(1).await.err().map(|e| e.code) });
        gate.wait_until(
            |s| s.queued == 1 && s.budget_waiting == 1,
            crate::test_util::HANG,
        )
        .await
        .expect("both waiting");
        timer.advance(WAIT - Duration::from_secs(1));
        tokio::task::yield_now().await;
        assert!(!queued.is_finished() && !waiting.is_finished());
        timer.advance(Duration::from_secs(1));
        assert_eq!(queued.await.unwrap(), Some("limit_reached"));
        assert_eq!(waiting.await.unwrap(), Some("busy"));
        drop((held, reserved));
        assert_eq!(gate.state(), GateState::default());
    }

    /// A body of `first` (sent at once), then nothing until `rest` fires,
    /// then `then`.
    fn trickle(first: Vec<u8>, rest: tokio::sync::oneshot::Receiver<()>, then: Vec<u8>) -> Body {
        let s = futures::stream::once(async move { Ok::<_, std::io::Error>(Bytes::from(first)) })
            .chain(futures::stream::once(async move {
                let _ = rest.await;
                Ok::<_, std::io::Error>(Bytes::from(then))
            }));
        Body::from_stream(s)
    }

    /// A chunked body that crosses 1 MiB waits for its key's permit at most
    /// until its read's deadline, not the 30 s a queue allows.
    #[tokio::test]
    async fn the_waits_within_a_chunked_read_end_at_its_deadline() {
        let timer = Arc::new(Stepped::default());
        let gate = Arc::new(Gate::new(timer.clone()));
        let key = [2u8; 32];
        let held = gate.key_permit(key).await.unwrap();
        let (_tx, rx) = tokio::sync::oneshot::channel();
        let body = trickle(vec![0u8; LARGE_BODY + 1], rx, vec![]);
        let limit = 2 * LARGE_BODY;
        let g = gate.clone();
        let read = tokio::spawn(async move {
            read_unverified(&g, key, &HeaderMap::new(), body, limit)
                .await
                .err()
                .map(|e| e.code)
        });
        gate.wait_until(|s| s.queued == 1, crate::test_util::HANG)
            .await
            .expect("queued for the key's permit");
        timer.advance(read_deadline(limit) - Duration::from_secs(1));
        tokio::task::yield_now().await;
        assert!(!read.is_finished());
        timer.advance(Duration::from_secs(1));
        let got = crate::test_util::within(
            "the read's end at its deadline, not after the queue's 30 s",
            read,
        )
        .await;
        assert_eq!(got.unwrap(), Some("timeout"));
        drop(held);
        gate.wait_until(
            |s| {
                s == GateState {
                    read: s.read,
                    ..GateState::default()
                }
            },
            crate::test_util::HANG,
        )
        .await
        .expect("everything released");
    }

    /// A clock that reads its start once, then far past any deadline; it
    /// never wakes a sleep.
    struct Leaps(std::sync::atomic::AtomicBool);

    impl Timer for Leaps {
        fn now(&self) -> Duration {
            if self.0.swap(true, Ordering::SeqCst) {
                Duration::from_secs(3600)
            } else {
                Duration::ZERO
            }
        }
        fn sleep_until(&self, _: Duration) -> BoxFuture<'static, ()> {
            Box::pin(std::future::pending())
        }
    }

    /// Past the deadline a chunk that is ready is not taken.
    #[tokio::test]
    async fn a_ready_chunk_past_the_deadline_is_refused() {
        let gate = Arc::new(Gate::new(Arc::new(Leaps(Default::default()))));
        let (tx, rx) = tokio::sync::oneshot::channel();
        tx.send(()).unwrap();
        let body = trickle(b"ready".to_vec(), rx, b"and more".to_vec());
        let got = read_unverified(&gate, [3u8; 32], &HeaderMap::new(), body, 1024).await;
        assert_eq!(got.err().map(|e| e.code), Some("timeout"));
        assert_eq!(gate.state().read, 0);
    }

    #[test]
    fn the_whole_read_has_an_absolute_deadline() {
        assert_eq!(read_deadline(0), GRACE);
        assert_eq!(read_deadline(96 * 1024 * 1024), Duration::from_secs(106));
    }

    #[test]
    fn session_paths_are_those_under_a_session() {
        assert!(names_a_session("/api/sessions/{id}"));
        assert!(names_a_session("/api/sessions/{id}/feedback"));
        assert!(!names_a_session("/api/sessions"));
        assert!(!names_a_session("/api/sessions/join"));
        assert!(!names_a_session("/api/sessions/{idx}"));
        assert!(!names_a_session("/api/inbox/{id}"));
    }

    #[test]
    fn a_body_is_absent_without_a_length_or_an_encoding() {
        let h = |pairs: &[(&str, &str)]| {
            let mut m = HeaderMap::new();
            for (k, v) in pairs {
                m.insert(
                    axum::http::HeaderName::from_bytes(k.as_bytes()).unwrap(),
                    v.parse().unwrap(),
                );
            }
            m
        };
        assert!(bodyless(&h(&[])));
        assert!(bodyless(&h(&[("content-length", "0")])));
        assert!(!bodyless(&h(&[("content-length", "1")])));
        assert!(!bodyless(&h(&[("transfer-encoding", "chunked")])));
        assert!(!bodyless(&h(&[
            ("content-length", "0"),
            ("transfer-encoding", "chunked")
        ])));
    }

    #[test]
    fn one_grant_credential_or_none() {
        let mut m = HeaderMap::new();
        m.append(header::AUTHORIZATION, "Clax-Grant cxg_a".parse().unwrap());
        assert_eq!(grant_token(&m).unwrap().expose(), "cxg_a");
        m.append(header::AUTHORIZATION, "Bearer test-token".parse().unwrap());
        assert!(grant_token(&m).is_err(), "two credentials are refused");
        let mut m = HeaderMap::new();
        m.append(header::AUTHORIZATION, "clax-grant  ".parse().unwrap());
        assert!(grant_token(&m).is_err());
    }
}
