//! REST routes for artifacts and versions.

use axum::Json;
use axum::body::Bytes;
use axum::extract::rejection::PathRejection;
use axum::extract::rejection::{JsonRejection, MissingJsonContentType, QueryRejection};
use axum::extract::{FromRequest, Request};
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use clax_core::audit::AuditCtx;
use clax_core::live::KIND_LIVE;
use clax_core::model::{Artifact, Session};
use clax_core::publish::{PublishRequest, validate};
use clax_core::rights::RightType;
use clax_core::{ArtifactId, CoreError, Event};
use clax_http::agent::{Agent, ArtifactsList, TokenOrAgent, page_marker, person_agent_session};
use clax_http::error::ApiError;
use clax_http::headers::SESSION_HEADER;
use clax_http::headers::parse_id;
use clax_http::state::AppState;
use clax_http::views::artifact::LivePart;
use clax_http::views::artifact::live_part;
use clax_http::views::artifact::strip_sessions;
use clax_http::views::artifact::with_owner;
use clax_http::views::thread::VisFor;
use clax_store::candidates::Proposed;
use clax_store::live::LivePage;
use clax_store::{MetaPatch, Participants, Store};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use super::setting_change::{Admission, SettingChange};

/// The JSON body of a route with axum's default body limit; see [`body_within`].
pub(crate) fn body<T>(r: Result<Json<T>, JsonRejection>) -> Result<T, ApiError> {
    body_within(r, "the request body limit")
}

/// The JSON body, or 413 `body_too_large` naming `limit` (the route's own
/// cap, such as "the publish limit"), or 400 `invalid_json`.
pub(crate) fn body_within<T>(
    r: Result<Json<T>, JsonRejection>,
    limit: &str,
) -> Result<T, ApiError> {
    r.map(|Json(v)| v).map_err(|e| {
        if e.status() == StatusCode::PAYLOAD_TOO_LARGE {
            ApiError::new(
                StatusCode::PAYLOAD_TOO_LARGE,
                "body_too_large",
                format!("request body exceeds {limit}"),
            )
        } else {
            ApiError::bad_request("invalid_json", e.body_text())
        }
    })
}

/// Bodies up to this size are parsed on the runtime worker; larger ones on
/// the blocking pool (see [`parse_body`]).
pub(crate) const INLINE_PARSE_BYTES: usize = 64 * 1024;

/// The unparsed body of a JSON request: the `Content-Type` and the body
/// limit are checked as [`Json`] checks them, with the same rejections.
/// [`parse_body`] parses it.
pub struct JsonBytes(pub Bytes);

impl<S: Send + Sync> FromRequest<S> for JsonBytes {
    type Rejection = JsonRejection;

    async fn from_request(req: Request, state: &S) -> Result<Self, JsonRejection> {
        if !json_content_type(req.headers()) {
            return Err(MissingJsonContentType::default().into());
        }
        Ok(JsonBytes(Bytes::from_request(req, state).await?))
    }
}

/// Whether `headers` declare a JSON body (`application/json` or any
/// `application/*+json`), as [`Json`] requires.
fn json_content_type(headers: &HeaderMap) -> bool {
    headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<mime_guess::mime::Mime>().ok())
        .is_some_and(|m| {
            m.type_() == "application"
                && (m.subtype() == "json" || m.suffix().is_some_and(|s| s == "json"))
        })
}

/// Parses the body as `T`, with [`body_within`]'s errors, and applies `then`
/// to it. A body over [`INLINE_PARSE_BYTES`] is parsed (and `then` run) on
/// the blocking pool, so a large body never occupies a runtime worker.
pub(crate) async fn parse_body<T, R>(
    req: Result<JsonBytes, JsonRejection>,
    limit: &'static str,
    then: impl FnOnce(T) -> Result<R, ApiError> + Send + 'static,
) -> Result<R, ApiError>
where
    T: DeserializeOwned + Send + 'static,
    R: Send + 'static,
{
    let bytes = body_within(req.map(|JsonBytes(b)| Json(b)), limit)?;
    let large = bytes.len() > INLINE_PARSE_BYTES;
    let work = move || then(body_within(Json::<T>::from_bytes(&bytes), limit)?);
    if !large {
        return work();
    }
    clax_rt::spawn_blocking(work).await.map_err(|e| {
        tracing::error!(error = %e, "parsing a request body failed");
        ApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "parsing the request body failed",
        )
    })?
}

pub(crate) fn path<T>(r: Result<Path<T>, PathRejection>) -> Result<T, ApiError> {
    r.map(|Path(v)| v)
        .map_err(|e| ApiError::bad_request("invalid_path_param", e.body_text()))
}

/// The session named by `X-Clax-Session`, checked to exist, be live, and
/// be one of the caller's credential's: `grant` (`None` for the daemon
/// token, M4). A session of [`BY_HAND_HARNESS`](super::sessions::BY_HAND_HARNESS)
/// (another Clax publishing its person's own versions) is `None`: what it
/// writes is the person's by hand.
///
/// # Errors
/// `unknown_session` when the header names a session that does not exist
/// or has ended; `foreign_session` when it names another credential's.
pub(crate) fn publishing_session(
    st: &Store,
    header: &Option<String>,
    grant: Option<&str>,
) -> Result<Option<String>, CoreError> {
    let Some(id) = header else {
        return Ok(None);
    };
    match st.get_session(id)? {
        Some(sess) if sess.grant_id.as_deref() != grant => Err(CoreError::invalid(
            "foreign_session",
            "that session is not one of this credential's",
        )),
        Some(sess) if sess.ended_at.is_none() => {
            Ok((sess.harness != super::sessions::BY_HAND_HARNESS).then_some(sess.id))
        }
        _ => Err(CoreError::invalid(
            "unknown_session",
            "X-Clax-Session names no live session",
        )),
    }
}

/// Header an agent of another machine names a publish's idempotency key in
/// (another Clax's push: `crate::public`). A publish whose key the token
/// named before answers the version that publish made, whatever the
/// public copy holds now, and publishes nothing.
pub const IDEMPOTENCY_HEADER: &str = "idempotency-key";

/// The idempotency key of a publish by agent token `grant`: `None` without
/// one, and always for the daemon token (a local daemon's own publishes
/// are as before).
///
/// # Errors
/// 400 `invalid_args` for a key over
/// [`MAX_PUBLISH_KEY`](clax_store::remotes::MAX_PUBLISH_KEY) bytes or
/// with anything but printable ASCII.
pub(crate) fn publish_key(
    headers: &HeaderMap,
    grant: Option<&str>,
) -> Result<Option<String>, ApiError> {
    let (Some(_), Some(v)) = (grant, headers.get(IDEMPOTENCY_HEADER)) else {
        return Ok(None);
    };
    match v.to_str() {
        Ok(k)
            if !k.is_empty()
                && k.len() <= clax_store::remotes::MAX_PUBLISH_KEY
                && k.bytes().all(|b| b.is_ascii_graphic()) =>
        {
            Ok(Some(k.to_string()))
        }
        _ => Err(ApiError::bad_request(
            "invalid_args",
            format!(
                "Idempotency-Key is at most {} printable ASCII characters",
                clax_store::remotes::MAX_PUBLISH_KEY
            ),
        )),
    }
}

/// Holds the lock of agent token `grant`'s idempotency key `key`, when the
/// publish names one, until the publish's version is recorded with it: the
/// same publish sent again meanwhile waits, then replays.
async fn lock_key<'a>(
    st: &'a Store,
    grant: &Option<String>,
    key: &Option<String>,
) -> Option<clax_core::content::ArtifactLock<'a>> {
    match (grant, key) {
        (Some(g), Some(k)) => Some(st.lock_publish_key(g, k).await),
        _ => None,
    }
}

/// The idempotency key agent token `grant` named, for the store to record
/// with the version.
fn publish_key_of(
    grant: &Option<String>,
    key: &Option<String>,
) -> Option<clax_core::publish::PublishKey> {
    match (grant, key) {
        (Some(g), Some(k)) => Some(clax_core::publish::PublishKey {
            grant_id: g.clone(),
            key: k.clone(),
        }),
        _ => None,
    }
}

/// The version agent token `grant`'s publish keyed `key` made, as `vis`
/// shows it, when it made one (of artifact `of`, when given).
///
/// # Errors
/// 400 `invalid_args` for a key that made another artifact's version.
fn replayed(
    st: &Store,
    grant: Option<&str>,
    key: Option<&str>,
    of: Option<&ArtifactId>,
    vis: &clax_http::views::thread::Vis,
) -> clax_core::Result<Option<(Value, Value)>> {
    let (Some(g), Some(k)) = (grant, key) else {
        return Ok(None);
    };
    let Some((aid, n)) = st.publish_key(g, k)? else {
        return Ok(None);
    };
    if of.is_some_and(|o| o.as_str() != aid) {
        return Err(CoreError::invalid(
            "invalid_args",
            "this Idempotency-Key named a publish of another artifact",
        ));
    }
    let id = ArtifactId::parse(&aid)?;
    match (st.get_artifact(&id)?, st.get_version(&id, n)?) {
        (Some(a), Some(v)) => Ok(Some(vis.filter_published(st, &a, &v)?)),
        _ => Ok(None),
    }
}

/// The raw `X-Clax-Session` value; a value that is not UTF-8 is
/// `unknown_session`.
pub(crate) fn session_header(headers: &HeaderMap) -> Result<Option<String>, ApiError> {
    headers
        .get(SESSION_HEADER)
        .map(|v| {
            v.to_str().map(str::to_string).map_err(|_| {
                ApiError::bad_request("unknown_session", "X-Clax-Session is not valid text")
            })
        })
        .transpose()
}

#[derive(Deserialize)]
pub struct ListQuery {
    artifact: Option<String>,
}

/// Each live artifact, with the owner fields of [`with_owner`]. Without the
/// token, no session ID is included. With `?artifact=<aid>`, that artifact
/// alone, or none when it is not live (400 for a malformed ID). Live pages
/// are left out for a caller that may not see them
/// ([`clax_http::live_access::sees_live_pages`]), and for a person's agent every
/// artifact its rights do not let it read, answered as if it did not
/// exist. An agent channel's fields are filtered for its reader (spec
/// §8.3, O9). Drafts are left out for every caller. With `?tag=<id or
/// name>` (repeatable), only the artifacts carrying every tag named (match
/// all); a name no tag has matches none.
pub async fn list(
    State(s): State<AppState>,
    a: Agent<ArtifactsList>,
    extensions: axum::http::Extensions,
    headers: HeaderMap,
    axum::extract::RawQuery(raw): axum::extract::RawQuery,
    q: Result<Query<ListQuery>, QueryRejection>,
) -> Result<Json<Value>, ApiError> {
    let Query(q) = q.map_err(|e| ApiError::bad_request("invalid_query", e.body_text()))?;
    let tags = super::tags::tag_params(raw.as_deref());
    let local = clax_http::live_access::sees_live_pages(&headers, &extensions, &s.token);
    let reads = a.read_rights();
    let vf = VisFor::of(&a.caller, &s);
    let artifacts = match q.artifact.as_deref().map(parse_id).transpose()? {
        Some(id) => {
            let working = s.working.for_artifact(id.as_str());
            let wakes = super::sessions::Wakes::for_caller(&s, &a.caller);
            s.store_call(move |st| {
                let Some(a) = st.get_artifact(&id)? else {
                    return Ok(vec![]);
                };
                if st.is_hidden(&a.id) {
                    return Ok(vec![]);
                }
                if (!local && a.kind == KIND_LIVE) || !reads.allows(&a) {
                    return Ok(vec![]);
                }
                let owner = match &a.owner_session_id {
                    Some(sid) => st.get_session(sid)?,
                    None => None,
                };
                let mut participants = st.participants(&id)?;
                super::sessions::Wakes::mark_with(wakes.as_ref(), &mut participants);
                let mut view = with_owner(
                    &a,
                    owner.as_ref(),
                    &working,
                    &participants,
                    live_part(st, &a)?.as_ref(),
                );
                let vis = vf.build(st)?;
                vis.filter_artifact(st, &a, &working, &mut view)?;
                Ok(vec![view])
            })
            .await?
        }
        None => {
            let all = s.working.all();
            let wakes = super::sessions::Wakes::for_caller(&s, &a.caller);
            // The whole listing costs what the home does: the bulk lane.
            s.store_call_bulk(move |st| {
                let artifacts = st.list_artifacts()?;
                let owners: std::collections::HashMap<String, Session> = st
                    .list_sessions(false)?
                    .into_iter()
                    .map(|s| (s.id.clone(), s))
                    .collect();
                let mut participants = st.participants_all()?;
                for p in participants.values_mut() {
                    super::sessions::Wakes::mark_with(wakes.as_ref(), p);
                }
                // Pages a join merged away are kept, out of the listing
                // while the page they were merged into exists; released
                // ones are listed again (spec §7.2).
                let mut merged = std::collections::HashSet::new();
                let mut released = Vec::new();
                for m in st.merged_live_pages()? {
                    if m.merged_into.is_some() {
                        merged.insert(m.artifact_id);
                    } else {
                        released.push(m);
                    }
                }
                let mut sites: std::collections::HashMap<String, Vec<(String, String)>> =
                    std::collections::HashMap::new();
                for (origin, key, used) in st.site_memberships()? {
                    sites.entry(key).or_default().push((used, origin));
                }
                let pages: std::collections::HashMap<String, LivePart> = st
                    .live_pages()?
                    .into_iter()
                    .map(|p| {
                        let mut list = sites.get(&p.origin).cloned().unwrap_or_default();
                        list.sort_by(|a, b| b.cmp(a));
                        let mut origins: Vec<String> = list.into_iter().map(|x| x.1).collect();
                        if origins.is_empty() {
                            origins.push(p.origin.clone());
                        }
                        (
                            p.artifact_id.clone(),
                            LivePart {
                                page: p,
                                origins,
                                merged_into: None,
                            },
                        )
                    })
                    .chain(released.into_iter().map(|m| {
                        let page = LivePage {
                            artifact_id: m.artifact_id.clone(),
                            origin: m.origin.clone(),
                            path: m.path,
                        };
                        (
                            m.artifact_id,
                            LivePart {
                                page,
                                origins: vec![m.origin],
                                merged_into: None,
                            },
                        )
                    }))
                    .collect();
                let none = Participants::default();
                let vis = vf.build(st)?;
                artifacts
                    .iter()
                    .filter(|a| local || a.kind != KIND_LIVE)
                    .filter(|a| !merged.contains(&a.id))
                    .filter(|a| reads.allows(a))
                    .map(|a| {
                        let owner = a.owner_session_id.as_ref().and_then(|sid| owners.get(sid));
                        let working = all.get(&a.id).map(Vec::as_slice).unwrap_or(&[]);
                        let people = participants.get(&a.id).unwrap_or(&none);
                        let mut view = with_owner(a, owner, working, people, pages.get(&a.id));
                        vis.filter_artifact(st, a, working, &mut view)?;
                        Ok(view)
                    })
                    .collect::<clax_core::Result<Vec<_>>>()
            })
            .await?
        }
    };
    let mut artifacts = artifacts;
    if !tags.is_empty() {
        artifacts.retain(|v| {
            let carried: Vec<clax_core::tags::TagRef> =
                serde_json::from_value(v["tags"].clone()).unwrap_or_default();
            clax_store::tags::carries_all(&carried, &tags)
        });
    }
    if !a.caller.is_agent() {
        mark_brief(&s, &mut artifacts).await?;
    }
    let mut v = json!({"artifacts": artifacts});
    if !a.holds_token() {
        strip_sessions(&mut v);
    }
    Ok(Json(v))
}

/// Creates an artifact. Without a non-blank `title` it is untitled and
/// shows its page's `<title>`, else `Untitled` ([`clax_core::model::Artifact::untitled`]).
/// On a hosted daemon the body may carry `comments: false` to make it with its Comments
/// switch off in the transaction that writes version 1 (on when absent);
/// the answer's `artifact.comments` is the switch. A local daemon refuses
/// `comments` 400 `invalid_args`: it has no route to turn the switch back
/// on (`PUT /api/hosted/artifacts/<aid>/comments` is a hosted daemon's). A person's agent creates from a
/// session, as its person (spec §6.7, §8.2); the answer is filtered for an
/// agent channel's reader. Its `pending_capabilities` says what the
/// declaration holds that waits for approval in Clax (`say_pending`), and
/// its `warnings`, present when there is one, the lines of page text that
/// call the legacy runtime (`window.claude`) the version is not served
/// ([`legacy_warnings`]): a warning never refuses the publish.
pub async fn create(
    State(s): State<AppState>,
    TokenOrAgent(a): TokenOrAgent<clax_http::agent::ArtifactsCreate>,
    audit: AuditCtx,
    headers: HeaderMap,
    req: Result<JsonBytes, JsonRejection>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    person_agent_session(&a.caller)?;
    let (mut p, comments, forked_from) =
        parse_body(req, "the publish limit", |r: PublishRequest| {
            let (comments, forked_from) = (r.comments, r.forked_from.clone());
            Ok((validate(r)?, comments, forked_from))
        })
        .await?;
    if comments.is_some() && s.hosted.is_none() {
        return Err(ApiError::bad_request(
            "invalid_args",
            "comments is a hosted Clax's switch: a local Clax keeps comments on",
        ));
    }
    if forked_from.is_some() && s.hosted.is_none() {
        return Err(ApiError::bad_request(
            "invalid_args",
            "forked_from is a hosted Clax's lineage: a local Clax forks with POST /api/artifacts/<id>/fork",
        ));
    }
    let forked_from = forked_from.as_deref().map(parse_id).transpose()?;
    if let Some(from) = &forked_from {
        // The source is one the caller may read: a lineage names nothing
        // its maker could not open.
        a.also_needs(&s, (RightType::Artifacts, "read"), from)
            .await?;
    }
    let reader = SourceReader::new(a.caller.clone(), a.member().cloned(), s.hosted.is_some());
    let comments = comments.unwrap_or(true);
    p.person = publisher(&a.caller);
    let truncated = p.note_truncated;
    let session = session_header(&headers)?;
    let grant = a.grant().map(str::to_string);
    let key = publish_key(&headers, grant.as_deref())?;
    let events = s.events.clone();
    let ctx = s.feedback_ctx();
    let vf = VisFor::of(&a.caller, &s);
    let drafts = s.drafts.clone();
    let scan = LegacyScan::of(&p);
    let (artifact, version, warnings) = s
        .store_call_async(move |st| async move {
            let st = &*st;
            let session = publishing_session(st, &session, grant.as_deref())?;
            let _keyed = lock_key(st, &grant, &key).await;
            if let Some((a, v)) =
                replayed(st, grant.as_deref(), key.as_deref(), None, &vf.build(st)?)?
            {
                return Ok((a, v, Vec::new()));
            }
            p.publish_key = publish_key_of(&grant, &key);
            let (artifact, version) = st
                .create_artifact_forked_from_async(
                    &audit,
                    p,
                    session.as_deref(),
                    comments,
                    forked_from.as_ref(),
                )
                .await?;
            if let Some(sid) = &session {
                published_from(st, &audit, &ctx, &drafts, sid, &artifact, true)?;
            }
            events.publish(Event::Version {
                artifact_id: artifact.id.clone(),
                n: version.n,
                by_page: false,
                title: Some(artifact.title.clone()),
                at: Some(version.created_at.clone()),
            });
            let vis = vf.build(st)?;
            let lineage = match &forked_from {
                Some(_) => match st.get_artifact(&ArtifactId::parse(&artifact.id)?)? {
                    Some(made) => forked_from_view(st, &made, &reader, Some(&vis))?,
                    None => None,
                },
                None => None,
            };
            let warnings = legacy_warnings(st, scan, &artifact, &version).await?;
            let (mut a, v) = vis.filter_published(st, &artifact, &version)?;
            if lineage.is_some() {
                a["forked_from"] = json!(lineage);
            }
            Ok((a, v, warnings))
        })
        .await?;
    let mut artifact = artifact;
    if let Some(id) = artifact["id"]
        .as_str()
        .and_then(|i| ArtifactId::parse(i).ok())
    {
        // A replay answers the switch the artifact has.
        artifact["comments"] = json!(s.store_call(move |st| st.comments_on(&id)).await?);
    }
    let url = format!("/a/{}", artifact["id"].as_str().unwrap_or_default());
    let mut v =
        json!({"artifact": artifact, "version": version, "url": url, "note_truncated": truncated});
    if !warnings.is_empty() {
        v["warnings"] = json!(warnings);
    }
    say_pending(&s, &mut v).await?;
    if !a.holds_token() {
        strip_sessions(&mut v);
    }
    Ok((StatusCode::CREATED, Json(v)))
}

/// What a version of `artifact` that session `sid` published does for the
/// session once it lands, for every path that publishes from a session
/// (`POST /api/artifacts`, its versions, a job's publish step): the
/// session watches the artifact; its working records on it end (`End::Publish`)
/// but for their background threads, the other threads they named having
/// been linked to the version by the publish
/// (`ValidatedPublish::working_threads`, from [`working_threads_of`]); its
/// draft on it ends; and, when `retarget`, the artifact's untargeted
/// feedback is targeted to it.
pub(crate) fn published_from(
    st: &Store,
    audit: &AuditCtx,
    ctx: &clax_realtime::feedback::FeedbackCtx,
    drafts: &std::sync::Arc<clax_core::drafts::Drafts>,
    sid: &str,
    artifact: &Artifact,
    retarget: bool,
) -> clax_core::Result<()> {
    let aid = ArtifactId::parse(&artifact.id)?;
    st.ensure_watch(audit, sid, &aid)?;
    let (changed, _) = ctx.working.clear(
        sid,
        artifact.id.as_str(),
        None,
        clax_core::working::End::Publish,
    );
    clax_realtime::working::settle(st, audit, &ctx.events, &ctx.working, &changed);
    // The version lands: the session's draft on it ends.
    clax_realtime::drafts::end(&ctx.events, drafts, sid, artifact.id.as_str());
    if retarget {
        let touched = st.retarget_untargeted(&aid, sid)?;
        clax_realtime::feedback::apply(ctx, st, &touched);
    }
    Ok(())
}

/// The threads session `sid` is working on in artifact `aid`, background
/// threads aside, which a publish from it links to its version: read
/// before [`published_from`] clears them.
pub(crate) fn working_threads_of(
    ctx: &clax_realtime::feedback::FeedbackCtx,
    sid: &str,
    aid: &str,
) -> Vec<String> {
    ctx.working.foreground_threads_of(sid, aid)
}

/// `POST /api/artifacts:new` body.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BriefBody {
    /// Absent or blank: the artifact has no title of its own.
    #[serde(default)]
    title: String,
    /// What the person wants built: the artifact's first thread.
    brief: String,
    /// `claxbot`: ClaxBot builds it now (spec 2026-10-21-claxbot-design
    /// §6.4), from a run of the brief acting for the person.
    #[serde(default)]
    build: Option<String>,
}

/// Why `caller` may not start an artifact from a brief, or `None` when it
/// may: the owner (in a browser or by hand) always; a connected person
/// (`Caller::Person`, on a local daemon or signed in to a hosted one) when
/// their rights create artifacts and would let them read the new one and
/// comment on it (an artifact they made is their own, `own`); a guest (a
/// viewer who is no connected person) never (403 `not_permitted`), and no
/// credential 401. Agents are refused before this (they publish).
pub(crate) fn brief_refusal(
    st: &Store,
    caller: &clax_http::auth::Caller,
) -> clax_core::Result<Option<ApiError>> {
    use clax_http::auth::Caller;
    let no_create = || {
        Some(ApiError::forbidden(
            "not_permitted",
            "your rights here do not let you create artifacts (clax-artifacts)",
        ))
    };
    Ok(match caller {
        Caller::Owner { .. } => None,
        Caller::Person { viewer } => {
            let rights = st.person_rights(&viewer.public_id)?;
            // The new artifact matches no artifact a right names by ID, and
            // is the person's own.
            const NEW: &str = "new";
            let own = |_: &str| true;
            let ok = rights.allows(RightType::Artifacts, "create", None, &|_| false)
                && rights.allows(RightType::Artifacts, "read", Some(NEW), &own)
                && rights.allows(RightType::Comments, "write", Some(NEW), &own);
            if ok { None } else { no_create() }
        }
        Caller::Viewer { .. } => Some(ApiError::forbidden(
            "not_permitted",
            "a guest cannot create artifacts: sign in as a person of this Clax first",
        )),
        Caller::Anonymous => Some(ApiError::unauthorized()),
        Caller::OwnerAgent { .. } | Caller::PersonAgent { .. } => {
            Some(clax_http::auth::not_for_agents())
        }
    })
}

/// `POST /api/artifacts:new {title?, brief}` → 201 `{artifact, version, url,
/// thread}`: a person starts an artifact from a brief in their browser
/// (the gallery's New). Without a title (absent or blank) the artifact is
/// untitled. Version 1 is a placeholder page naming the title, `Untitled`
/// for none ([`clax_core::brief::placeholder_html`]); the brief is its first thread,
/// on the whole artifact, authored by the person and sent to no agent (a
/// send naming an agent, `POST …/threads/<tid>/send {to}`, gives that agent
/// its watch). The artifact is the person's (`person`; the owner's has
/// none) and no session's. Who may ([`brief_refusal`]): the owner, and a
/// connected person whose rights create artifacts; a guest is 403
/// `not_permitted`, no credential 401, agents 403 (`forbidden` for a
/// person's, `not_for_agents` for the owner's: agents publish). A foreign
/// `Origin` is refused. 400 `invalid_title` (over
/// [`clax_core::brief::MAX_TITLE_CHARS`] characters, or holding a control
/// or format character) and `invalid_brief` (blank, or longer than a
/// comment may be). An `Idempotency-Key` (1 to
/// [`clax_store::briefs::MAX_BRIEF_KEY`] printable ASCII characters, else
/// 400 `invalid_args`) makes a repeat by the same person answer 200 with
/// the artifact, version 1 and brief thread the first request made, while
/// that artifact exists ([`clax_store::briefs`]); the same request sent
/// while the first is running waits for it. A member's artifact cap
/// (`quota_exceeded`) is counted in the transaction that inserts the
/// artifact, as for a publish.
pub async fn create_from_brief(
    State(s): State<AppState>,
    d: clax_http::agent::DeniedToGrants,
    _o: clax_http::viewer::SameOrigin,
    who: clax_http::identity::Identity,
    audit: clax_http::audit::DeferredAudit,
    headers: HeaderMap,
    req: Result<Json<BriefBody>, JsonRejection>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    use clax_http::auth::Caller;
    d.refuse_agents()?;
    let caller = d.caller(&s).await?;
    let c = caller.clone();
    s.store_call(move |st| brief_refusal(st, &c))
        .await?
        .map_or(Ok(()), Err)?;
    let key = match headers.get(IDEMPOTENCY_HEADER) {
        None => None,
        Some(v) => match v.to_str() {
            Ok(k)
                if !k.is_empty()
                    && k.len() <= clax_store::briefs::MAX_BRIEF_KEY
                    && k.bytes().all(|b| b.is_ascii_graphic()) =>
            {
                Some(k.to_string())
            }
            _ => {
                return Err(ApiError::bad_request(
                    "invalid_args",
                    format!(
                        "Idempotency-Key is at most {} printable ASCII characters",
                        clax_store::briefs::MAX_BRIEF_KEY
                    ),
                ));
            }
        },
    };
    let b = body(req)?;
    let b_build = b.build.is_some();
    let title = clax_core::brief::check_title(&b.title)?;
    let brief = clax_core::brief::check_brief(&b.brief)?;
    if brief.chars().count() > clax_store::threads::MAX_BODY_CHARS {
        return Err(ApiError::bad_request(
            "invalid_brief",
            format!(
                "a brief is at most {} characters",
                clax_store::threads::MAX_BODY_CHARS
            ),
        ));
    }
    let person = match &caller {
        Caller::Person { viewer } => Some(viewer.public_id.clone()),
        _ => None,
    };
    let build = match b.build.as_deref() {
        None => None,
        Some(clax_http::bot::HANDLE) => {
            Some(super::bot::acting_for(&caller).ok_or_else(|| {
                ApiError::forbidden("forbidden", "ClaxBot builds only for a person")
            })?)
        }
        Some(other) => {
            return Err(ApiError::bad_request(
                "invalid_build",
                format!("build is claxbot, not '{other}'"),
            ));
        }
    };
    if let Some(bp) = build.clone() {
        // Refused before anything is made (and recorded as bot.refused).
        let bot = s.bot.clone();
        let c = caller.clone();
        s.store_call(move |st| {
            if let Some(code) = super::bot::refusal(st, &bot, &bp)? {
                let ctx = clax_http::bot::caller_ctx(st, &c)?;
                st.record_refused(&ctx, &bp, code, None)?;
                return Err(super::bot::refused_error(st, &bp, code)?);
            }
            Ok(())
        })
        .await?;
    }
    let bot = s.bot.clone();
    let starter = person
        .clone()
        .unwrap_or_else(|| clax_store::briefs::OWNER_STARTER.to_string());
    let html = clax_core::brief::placeholder_html(
        title.as_deref().unwrap_or(clax_core::publish::UNTITLED),
    );
    let mut files = std::collections::BTreeMap::new();
    files.insert(
        clax_core::publish::INDEX.to_string(),
        Some(clax_core::publish::FileInput {
            content: html,
            encoding: clax_core::publish::Encoding::Utf8,
            content_type: None,
        }),
    );
    // The placeholder is the daemon's own page, under the root it serves;
    // ClaxBot's draft starts from it, carrying that clax.json.
    let root = clax_core::contract::Served::get().latest_root();
    let mut p = validate(PublishRequest {
        title,
        contract: Some(clax_core::contract::root_wire(root)),
        files,
        ..Default::default()
    })?;
    p.person = person;
    let ctx = s.feedback_ctx();
    let with_path = d.holds_token();
    let vf = VisFor::of(&caller, &s);
    let (artifact, version, thread, again, run) = s
        .store_call_async(move |st| async move {
            let st = &*st;
            // Held until the key is recorded: the same request sent again
            // meanwhile waits, then answers what this one made.
            let _keyed = match &key {
                Some(k) => Some(st.lock_brief_key(&starter, k).await),
                None => None,
            };
            if let Some(k) = &key
                && let Some(aid) = st.brief_by_key(&starter, k)?
            {
                let id = ArtifactId::parse(&aid)?;
                // A key whose artifact is gone makes a new one
                // (`record_brief` takes it over); a live one is answered.
                if let Some(a) = st.get_artifact(&id)? {
                    let v = st.get_version(&id, 1)?;
                    let threads = st.list_threads(&id, true, None, 1)?.0;
                    let (Some(v), Some(t)) = (v, threads.first()) else {
                        return Err(CoreError::invalid(
                            "invalid_args",
                            "this Idempotency-Key named an artifact whose brief is gone",
                        ));
                    };
                    let vis = vf.build(st)?;
                    let (a, v) = vis.filter_published(st, &a, &v)?;
                    let run = match &build {
                        Some(_) => st
                            .runs_for_thread(&t.id, 1)?
                            .first()
                            .map(|r| json!({"id": r.id})),
                        None => None,
                    };
                    let t = vis.filter_thread(st, t, ctx.codex_push(), with_path)?;
                    return Ok((a, v, t, true, run));
                }
            }
            let audit = audit.resolve(st)?;
            let (author_name, author_public_id) = clax_http::viewer::author(st, &who)?;
            let (artifact, version) = st.create_artifact_async(&audit, p, None).await?;
            let aid = ArtifactId::parse(&artifact.id)?;
            ctx.events.publish(Event::Version {
                artifact_id: artifact.id.clone(),
                n: version.n,
                by_page: false,
                title: Some(artifact.title.clone()),
                at: Some(version.created_at.clone()),
            });
            let anchor = clax_core::Anchor {
                kind: clax_core::anchor::AnchorKind::Artifact,
                selector: None,
                quote: None,
                prefix: None,
                suffix: None,
                html_hash: None,
                rect: None,
                custom_name: None,
                area: None,
                file: clax_core::anchor::WHOLE_FILE.to_string(),
                route: None,
                label: None,
                name: None,
            };
            let made = st
                .create_thread_hiding_async(
                    &audit,
                    &aid,
                    clax_store::threads::NewThread {
                        version_n: version.n,
                        anchor,
                        author_name,
                        author_public_id,
                        body: brief,
                        clip: None,
                        via_page: false,
                    },
                    &[],
                )
                .await;
            // A brief that cannot be written leaves no artifact behind.
            let thread = match made {
                Ok(t) => t,
                Err(e) => {
                    let _ = st.delete_artifact_async(&audit, &aid).await;
                    return Err(e);
                }
            };
            // The key's lock serialises this process's requests; one key
            // recorded by another process first leaves no artifact here.
            let recorded = match st.record_brief(&artifact.id, &starter, key.as_deref()) {
                Ok(true) => Ok(()),
                Ok(false) => Err(CoreError::invalid(
                    "invalid_args",
                    "this Idempotency-Key named another request, which made an artifact first",
                )),
                Err(e) => Err(e),
            };
            if let Err(e) = recorded {
                let _ = st.delete_artifact_async(&audit, &aid).await;
                return Err(e);
            }
            // The brief goes to no agent: `@` in it sends nothing.
            let (thread, _) =
                super::threads::announce_new_thread(st, &ctx, &audit, thread, false, None, false)?;
            let vis = vf.build(st)?;
            let (a, v) = vis.filter_published(st, &artifact, &version)?;
            let t = vis.filter_thread(st, &thread, ctx.codex_push(), with_path)?;
            let run = match &build {
                Some(bp) => {
                    let sender = super::bot::Sender {
                        person: bp.clone(),
                        agent_grant: None,
                    };
                    let r = super::bot::start_run(
                        st,
                        &bot,
                        &audit,
                        &sender,
                        &aid,
                        clax_store::bot_runs::RequestKind::Brief,
                        vec![thread.id.clone()],
                    );
                    match r {
                        Ok(r) => {
                            bot.runs.started(&r.id);
                            Some(json!({"id": r.id}))
                        }
                        // Refused since the check above (and recorded): the
                        // artifact and its brief stand, for an agent to build.
                        Err(CoreError::Invalid { .. }) => None,
                        Err(e) => return Err(e),
                    }
                }
                None => None,
            };
            Ok((a, v, t, false, run))
        })
        .await?;
    let url = format!("/a/{}", artifact["id"].as_str().unwrap_or_default());
    let mut v = json!({"artifact": artifact, "version": version, "url": url, "thread": thread});
    if b_build {
        v["run"] = json!(run);
    }
    if let Some(a) = v.get_mut("artifact") {
        mark_brief(&s, std::slice::from_mut(a)).await?;
    }
    if !d.holds_token() {
        strip_sessions(&mut v);
    }
    let status = if again {
        StatusCode::OK
    } else {
        StatusCode::CREATED
    };
    Ok((status, Json(v)))
}

/// Adds `brief: {by}` to each of `views` (artifact views) started from a
/// brief in a person's browser: who started it, by their display name now
/// (`Viewer` without one, as their comments are signed). For people's views only: agents' leave it out.
///
/// # Errors
/// The store's.
pub(crate) async fn mark_brief(s: &AppState, views: &mut [Value]) -> Result<(), ApiError> {
    let ids: Vec<String> = views
        .iter()
        .filter_map(|v| v["id"].as_str().map(str::to_string))
        .collect();
    if ids.is_empty() {
        return Ok(());
    }
    let starters = s
        .store_call(move |st| {
            let refs: Vec<&str> = ids.iter().map(String::as_str).collect();
            st.brief_starters(&refs)
        })
        .await?;
    for v in views.iter_mut() {
        if let Some(by) = v["id"].as_str().and_then(|id| starters.get(id)) {
            v["brief"] =
                json!({"by": clax_core::feedback::display_name(by.as_deref().unwrap_or(""))});
        }
    }
    Ok(())
}

/// Who publishes for `caller` (spec §8.2): a person's agent's person (none
/// for a grant of the owner's row); `None` otherwise, which takes the
/// publishing session's person.
fn publisher(caller: &clax_http::auth::Caller) -> Option<String> {
    match caller {
        clax_http::auth::Caller::PersonAgent { person, .. } => person.clone(),
        _ => None,
    }
}

/// The artifact (with the owner fields of [`with_owner`]) and its versions,
/// filtered for an agent channel's reader, with `comments`, `forks` and
/// `app` ([`super::app_bundles::stamp_app_fields`]). Without the token, no
/// session ID is included. From a browser with a viewer
/// (the owner for the owner cookie, else the viewer cookie's or a hosted
/// session's; see [`clax_http::identity`]), also that viewer's `attention`,
/// and the response is private to the cookie. `site` names the site hosts
/// the shell frames it on (`crate::shell::boot::site_of`).
pub async fn get(
    State(s): State<AppState>,
    a: Agent<clax_http::agent::ArtifactsGet>,
    extensions: axum::http::Extensions,
    headers: HeaderMap,
    aid: Result<Path<String>, PathRejection>,
) -> Result<Response, ApiError> {
    let id = parse_id(&path(aid)?)?;
    let who = clax_http::identity::Identity::from_parts(&headers, &extensions, &s.token);
    let working = s.working.for_artifact(id.as_str());
    let has_viewer = who.owner_browser() || who.names_viewer();
    let vf = VisFor::of(&a.caller, &s);
    let hosted = s.hosted.is_some();
    let reader = SourceReader::new(a.caller.clone(), a.member().cloned(), hosted);
    let (caller, member) = (a.caller.clone(), a.member_rights());
    let browser_member = a.member().cloned();
    // Whose browser asks: an agent's request shares nothing.
    let hosted_req = (!a.caller.is_agent())
        .then(|| {
            extensions
                .get::<clax_http::hosted::HostedRequest>()
                .cloned()
        })
        .flatten();
    let wakes = super::sessions::Wakes::for_caller(&s, &a.caller);
    let may_resolve = super::threads::resolves(&a, &s, &id).await?;
    let mut v = s
        .store_call(move |st| {
            let a = st.get_artifact(&id)?.ok_or(CoreError::NotFound)?;
            let versions = st.list_versions(&id)?;
            let owner = match &a.owner_session_id {
                Some(sid) => st.get_session(sid)?,
                None => None,
            };
            let vis = vf.build(st)?;
            // Whether each live agent is woken by a comment while idle,
            // which the page shows beside it.
            let mut participants = st.participants(&id)?;
            super::sessions::Wakes::mark_with(wakes.as_ref(), &mut participants);
            let mut artifact = with_owner(
                &a,
                owner.as_ref(),
                &working,
                &participants,
                live_part(st, &a)?.as_ref(),
            );
            vis.filter_artifact(st, &a, &working, &mut artifact)?;
            if let Some(lineage) = forked_from_view(st, &a, &reader, Some(&vis))? {
                artifact["forked_from"] = lineage;
            }
            // Whether the caller may fork it (the shell's Fork button).
            artifact["may_fork"] = json!(
                a.kind != KIND_LIVE
                    && fork_refusal(st, &caller, member.as_deref(), &a.id)?.is_none()
            );
            // Whether the caller may change its tags (the shell's tag
            // editor): those who administer it, as for its pin.
            let administers = clax_http::agent::administers(st, &caller, a.id.as_str(), hosted)?;
            artifact["may_tag"] = json!(administers);
            // Whether the caller may resolve its threads, so also send them
            // while its Comments switch is off (the shell's Send).
            artifact["may_resolve"] = json!(may_resolve);
            // The Content-Security-Policy Clax sends on its own content.
            artifact["content_security_policy"] =
                json!(super::content_security_policy::of(st, &id)?);
            // Whether a hosted Clax counts visits to its site, for who
            // administers it (the shell's Analytics panel).
            if let Some(on) = super::analytics::field(st, &caller, &id, hosted)? {
                artifact["analytics"] = json!(on);
            }
            // Whether the caller may edit it (the shell's Edit control).
            artifact["may_edit"] = json!(browser_edits(
                st,
                &caller,
                browser_member.as_ref(),
                hosted,
                a.id.as_str()
            )?);
            // Whether this browser may share it on a hosted Clax (the
            // shell's Share), as its sharing routes answer it.
            artifact["may_share"] = json!(crate::hosted::browser_may_share(
                st,
                hosted_req.as_ref(),
                a.id.as_str()
            )?);
            // Its Comments switch, forks and app (an artifact carrying a
            // bundle).
            super::app_bundles::stamp_app_fields(st, &a, &mut artifact)?;
            // The declaration in force, and for who may approve it what
            // waits.
            super::app_bundles::stamp_capabilities(
                st,
                &a,
                super::permissions::may_approve(&caller, administers, hosted),
                &mut artifact,
            )?;
            let mut v = json!({
                "artifact": artifact,
                "versions": vis.filter_versions(&versions),
            });
            if let Some(viewer) = who.browser_viewer(st)? {
                v["attention"] = json!(st.attention(&viewer.id, &id)?);
            }
            Ok(v)
        })
        .await?;
    if !a.caller.is_agent()
        && let Some(art) = v.get_mut("artifact")
    {
        mark_brief(&s, std::slice::from_mut(art)).await?;
    }
    if !a.holds_token() {
        strip_sessions(&mut v);
    }
    // Where the shell frames it (the bootstrap's `site`).
    v["site"] = crate::shell::boot::site_of(&s, &headers);
    if has_viewer {
        Ok((
            [
                (header::CACHE_CONTROL, "private, no-cache"),
                (header::VARY, "Cookie"),
            ],
            Json(v),
        )
            .into_response())
    } else {
        Ok(Json(v).into_response())
    }
}

/// 403 `admin_only` when `pinned`, `capabilities` or the root contract
/// (`contract`, [`clax_core::contract::changes_root`]) would change
/// artifact `id`'s and `caller` does not administer it
/// ([`clax_http::agent::administers`]): an editor changes contents alone. A
/// value equal to the stored one is no change, so an editor's publish that
/// sends the page's capabilities and root as they are passes; so is a
/// legacy artifact's first `clax@` root, or a restore of a legacy version
/// (only a move between `clax@` roots changes the root).
pub(crate) async fn admin_change(
    s: &AppState,
    caller: &clax_http::auth::Caller,
    id: &ArtifactId,
    pinned: Option<bool>,
    capabilities: Option<Value>,
    contract: Option<clax_core::contract::Version>,
) -> Result<(), ApiError> {
    if pinned.is_none() && capabilities.is_none() && contract.is_none() {
        return Ok(());
    }
    let (caller, id) = (caller.clone(), id.clone());
    let hosted = s.hosted.is_some();
    let allowed = s
        .store_call(move |st| {
            // No such artifact is the edit's own answer.
            let Some(cur) = st.get_artifact(&id)? else {
                return Ok(true);
            };
            let same = pinned.is_none_or(|p| p == cur.pinned)
                && capabilities.as_ref().is_none_or(|c| *c == cur.capabilities)
                && !clax_core::contract::changes_root(contract, &cur.contract_version);
            Ok(same || clax_http::agent::administers(st, &caller, id.as_str(), hosted)?)
        })
        .await?;
    if allowed {
        Ok(())
    } else {
        Err(clax_http::agent::admin_only())
    }
}

/// 400 `manifest_owned` when `capabilities` would change artifact `id`'s
/// declaration and its current version holds a `clax.json`
/// ([`clax_core::manifest::MANIFEST_PATH`]) that parses as a manifest: the
/// file declares it, and only a version that changes the file changes it.
/// An artifact without one, or whose `clax.json` is not a manifest, takes
/// the change as before.
async fn manifest_owned(
    s: &AppState,
    id: &ArtifactId,
    capabilities: Value,
) -> Result<(), ApiError> {
    let id = id.clone();
    let owned = s
        .store_call_async(move |st| async move {
            // No such artifact is the edit's own answer.
            let Some(cur) = st.get_artifact(&id)? else {
                return Ok(false);
            };
            if capabilities == cur.capabilities {
                return Ok(false);
            }
            let path = clax_core::manifest::MANIFEST_PATH;
            // A clax.json that is no manifest (a file of the page's own,
            // from before manifests) declares nothing.
            Ok(st
                .read_file_async(&id, cur.current_version, path)
                .await?
                .is_some_and(|(bytes, _)| clax_core::manifest::parse(&bytes).is_ok()))
        })
        .await?;
    if owned {
        Err(ApiError::bad_request(
            "manifest_owned",
            "this artifact declares its capabilities in clax.json: publish a new version that changes it",
        ))
    } else {
        Ok(())
    }
}

/// Metadata edits. `capabilities` replaces the whole declaration (omitted
/// keeps, `{}` clears); it and the text fields are validated like a
/// publish's.
#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct PatchBody {
    title: Option<String>,
    description: Option<String>,
    icon: Option<String>,
    pinned: Option<bool>,
    capabilities: Option<Value>,
    /// `private` or `world` ([`super::world`]).
    site_access: Option<String>,
    /// `self` or `unrestricted` ([`super::content_security_policy`]).
    content_security_policy: Option<String>,
    /// `on` or `off` ([`super::analytics`]).
    analytics: Option<String>,
    /// The approval question an agent's earlier `site_access: "world"` or
    /// `content_security_policy: "unrestricted"` returned.
    question_id: Option<String>,
}

impl PatchBody {
    /// It changes the title alone, which a browser whose viewer may update
    /// the artifact may do without the token (the shell's rename).
    fn title_only(&self) -> bool {
        self.title.is_some()
            && self.site_access.is_none()
            && self.content_security_policy.is_none()
            && self.analytics.is_none()
            && self.description.is_none()
            && self.icon.is_none()
            && self.pinned.is_none()
            && self.capabilities.is_none()
            && self.question_id.is_none()
    }

    /// It changes the site's access, its Content Security Policy or its
    /// analytics alone, which the owner's or the page's maker's browser
    /// may do without the token.
    fn site_only(&self) -> bool {
        (self.site_access.is_some()
            || self.content_security_policy.is_some()
            || self.analytics.is_some())
            && self.title.is_none()
            && self.description.is_none()
            && self.icon.is_none()
            && self.pinned.is_none()
            && self.capabilities.is_none()
    }
}

/// `GET /api/artifacts/<aid>/presence` (no token): `{people, viewing}`, the
/// viewers here, away or recently gone (spec §10, "Presence"), never a
/// cookie, and how many are viewing: the people seated and the spectators
/// seen in the last 15 s (spec 2026-10-11-clax-dev-hosted-design §16.3). An
/// agent reads a viewer who is not connected as `<name> (not connected)`
/// (spec 2026-10-08 §9.6).
pub async fn presence(
    State(s): State<AppState>,
    a: Agent<clax_http::agent::Presence>,
    p: Result<Path<String>, PathRejection>,
) -> Result<Json<Value>, ApiError> {
    let id = parse_id(&path(p)?)?;
    let aid = id.as_str().to_string();
    let reg = s.presence.clone();
    let vf = clax_http::views::thread::VisFor::of(&a.caller, &s);
    let people = s
        .store_call(move |st| {
            st.get_artifact(&id)?.ok_or(CoreError::NotFound)?;
            let mut people = json!(reg.for_artifact(id.as_str()));
            vf.build(st)?.mark_viewers(&mut people, "public_id");
            Ok(people)
        })
        .await?;
    let viewing = s.seats.counts(&aid).viewing;
    Ok(Json(json!({"people": people, "viewing": viewing})))
}

/// Pins or edits an artifact's metadata, opens its site to the world or
/// closes it (`site_access`, [`super::world`]), or sets the
/// `Content-Security-Policy` Clax sends on its own content
/// (`content_security_policy`, [`super::content_security_policy`]), or
/// turns the counting of its site's visits on a hosted Clax on or off
/// (`analytics`, [`super::analytics`]; 400 `invalid_argument` on a local
/// Clax): a browser of the owner's or of the page's maker may change each
/// alone without the token, one of them per request, and never a page (403
/// `not_for_pages`). A person's agent edits from a session, never as a
/// page (spec §6.7); the answer is filtered for an agent channel's reader,
/// and carries `site_access` and `content_security_policy`, and
/// `analytics` as `GET /api/artifacts/<id>` does. An agent's
/// opening to the world or `unrestricted` that waits on its person answers
/// 202 `{status: "approval_pending", question_id, inbox_url}` and changes
/// nothing. The owner's opening to the world or `unrestricted` made with
/// the token alone while an agent session is live waits for a click in
/// their browser: 202 `confirmation_pending` ([`clax_http::confirm`]), and
/// changes nothing.
/// A blank `title` makes the artifact untitled: it shows its page's
/// `<title>`, else `Untitled`. A patch of the title alone may come from a
/// browser without the token, from the shell's own origin, when its viewer
/// may update the artifact ([`browser_edits`]); else 401. A change to the
/// title, description or icon is told to the artifact's and the gallery's
/// streams (`artifact_meta`).
#[allow(clippy::too_many_arguments)]
pub async fn patch(
    State(s): State<AppState>,
    a: Agent<clax_http::agent::ArtifactsPatch>,
    same_origin: Result<clax_http::viewer::SameOrigin, ApiError>,
    confirming: clax_http::confirm::Confirming,
    headers: HeaderMap,
    audit: AuditCtx,
    deferred: clax_http::audit::DeferredAudit,
    aid: Result<Path<String>, PathRejection>,
    req: Result<Json<PatchBody>, JsonRejection>,
) -> Result<Response, ApiError> {
    let id = parse_id(&path(aid)?)?;
    let mut b = body(req)?;
    if b.title_only() && a.require_credential().is_err() {
        // A rename in the shell, from the browser of someone who may
        // update the artifact.
        same_origin?;
        let (caller, member, i2) = (a.caller.clone(), a.member().cloned(), id.clone());
        let hosted = s.hosted.is_some();
        let may = s
            .store_call(move |st| browser_edits(st, &caller, member.as_ref(), hosted, i2.as_str()))
            .await?;
        if !may {
            return Err(ApiError::unauthorized());
        }
    } else if !b.site_only() {
        a.require_credential()?;
    }
    person_agent_session(&a.caller)?;
    // Every field is checked before any is applied.
    let world = b
        .site_access
        .take()
        .map(|v| super::world::parse(&v))
        .transpose()?;
    let csp = b
        .content_security_policy
        .take()
        .map(|v| super::content_security_policy::parse(&v))
        .transpose()?;
    let analytics = b
        .analytics
        .take()
        .map(|v| super::analytics::parse(&v))
        .transpose()?;
    // At most one setting's change per request.
    let change = match (world, csp, analytics) {
        (Some(a), None, None) => Some(SettingChange::SiteAccess(a)),
        (None, Some(p), None) => Some(SettingChange::ContentSecurityPolicy(p)),
        (None, None, Some(on)) => Some(SettingChange::Analytics(on)),
        (None, None, None) => None,
        _ => {
            return Err(ApiError::bad_request(
                "invalid_args",
                "site_access, content_security_policy and analytics are changed one at a time",
            ));
        }
    };
    let qid = b.question_id.take();
    if change.is_none() && qid.is_some() {
        return Err(ApiError::bad_request(
            "invalid_args",
            "question_id goes with site_access or content_security_policy",
        ));
    }
    // Who sets the text fields (spec §8.2): a person's agent's person, else
    // the owner; a page's patch also carries its page's authors.
    let by = match &a.caller {
        clax_http::auth::Caller::PersonAgent { person, .. } => {
            clax_core::visibility::Author::of_token(person.as_deref())
        }
        clax_http::auth::Caller::Person { viewer } => {
            clax_core::visibility::Author::Person(viewer.public_id.clone())
        }
        _ => clax_core::visibility::Author::Owner,
    };
    let via_page = page_marker(&a.caller, &headers)?;
    if via_page && change.is_some() {
        return Err(ApiError::forbidden(
            "not_for_pages",
            "who may open a page's site, its Content Security Policy and its analytics are set in Clax, never by the page",
        ));
    }
    if matches!(change, Some(SettingChange::Analytics(_))) && s.hosted.is_none() {
        return Err(super::analytics::local());
    }
    if matches!(change, Some(SettingChange::ContentSecurityPolicy(_)))
        && s.store.is_hidden(id.as_str())
    {
        // A draft follows its live app's setting
        // (`Store::content_security_policy`), so it takes none of its own.
        return Err(crate::routes::app_drafts::refused(
            "Content Security Policy",
        ));
    }
    if matches!(change, Some(SettingChange::Analytics(_))) && s.store.is_hidden(id.as_str()) {
        // A draft is never counted, so it takes no setting of its own.
        return Err(crate::routes::app_drafts::refused("analytics"));
    }
    if let Some(c) = &b.capabilities {
        clax_core::capabilities::validate(c)?;
    }
    clax_core::publish::check_meta_text(
        b.title.as_deref(),
        b.description.as_deref(),
        b.icon.as_deref(),
    )?;
    // A blank title: the artifact is untitled, and shows its page's. Line
    // breaks and tabs are refused in it as in any title.
    let untitled = b.title.as_deref().is_some_and(|t| t.trim().is_empty());
    if untitled
        && b.title
            .as_deref()
            .is_some_and(|t| t.chars().any(char::is_control))
    {
        return Err(ApiError::bad_request(
            "invalid_args",
            "title holds a control character",
        ));
    }
    // A change that needs approval is a confirmed decision.
    if let Some(change) = change {
        super::setting_change::confirm(&s, &a.caller, &confirming, &id, change).await?;
    }
    if let Some(caps) = b.capabilities.clone() {
        manifest_owned(&s, &id, caps).await?;
    }
    admin_change(&s, &a.caller, &id, b.pinned, b.capabilities.clone(), None).await?;
    if let Some(change) = change {
        match super::setting_change::admit(&s, &a.caller, deferred, &id, change, qid).await? {
            // Waiting on the person: nothing of the patch is applied.
            Admission::Pending(body) => {
                return Ok((StatusCode::ACCEPTED, Json(body)).into_response());
            }
            Admission::Admitted(admitted) => {
                super::setting_change::apply(&s, audit.clone(), admitted).await?;
            }
        }
    }
    let vf = VisFor::of(&a.caller, &s);
    let host = headers
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .unwrap_or_default();
    let site_url = format!("{}/", clax_http::site_access::site_origin(&s, &id, host));
    let events = s.events.clone();
    let (caller, hosted) = (a.caller.clone(), s.hosted.is_some());
    let title = match untitled {
        true => {
            let i2 = id.clone();
            Some(
                s.store_call_async(move |st| async move { st.page_title_async(&i2).await })
                    .await?,
            )
        }
        false => b.title,
    };
    let text_changed = title.is_some() || b.description.is_some() || b.icon.is_some();
    let artifact = s
        .store_call(move |st| {
            let approved = st.capability_approval(&id)?;
            let a = st.update_meta(
                &audit,
                &id,
                MetaPatch {
                    title,
                    untitled,
                    description: b.description,
                    icon: b.icon,
                    pinned: b.pinned,
                    capabilities: b.capabilities,
                    by: Some(by),
                    via_page,
                },
            )?;
            super::permissions::tell_if_narrowed(st, &events, &id, approved.as_ref())?;
            // Its title, description, declaration and settings are what its
            // site reads: a clax's own server takes them again.
            events.publish(clax_core::Event::SiteRows {
                artifact_id: id.as_str().to_string(),
            });
            if text_changed {
                events.publish(clax_core::Event::ArtifactMeta {
                    artifact_id: id.as_str().to_string(),
                });
            }
            let mut view = json!(a);
            let vis = vf.build(st)?;
            vis.filter_artifact(st, &a, &[], &mut view)?;
            view["site_access"] = json!(site_access_of(st, &id)?);
            view["content_security_policy"] = json!(super::content_security_policy::of(st, &id)?);
            if let Some(on) = super::analytics::field(st, &caller, &id, hosted)? {
                view["analytics"] = json!(on);
            }
            Ok(view)
        })
        .await?;
    let mut v = json!({"artifact": artifact, "site_url": site_url});
    if !a.holds_token() {
        strip_sessions(&mut v);
    }
    Ok(Json(v).into_response())
}

/// Artifact `id`'s `site_access`: `world` or `private`.
pub fn site_access_of(st: &Store, id: &ArtifactId) -> clax_core::Result<&'static str> {
    Ok(if st.site_open_to_world(id)? {
        "world"
    } else {
        "private"
    })
}

/// Deletes an artifact. A person's agent deletes from a session (400
/// `no_session`), as it writes.
pub async fn delete(
    State(s): State<AppState>,
    a: TokenOrAgent<clax_http::agent::ArtifactsDelete>,
    audit: AuditCtx,
    aid: Result<Path<String>, PathRejection>,
) -> Result<StatusCode, ApiError> {
    person_agent_session(&a.0.caller)?;
    let id = parse_id(&path(aid)?)?;
    let events = s.events.clone();
    let cache = s.wrap_cache.clone();
    let working = s.working.clone();
    let live_ids = s.live_ids.clone();
    let drafts = s.drafts.clone();
    s.store_call_async(move |st| async move {
        let st = &*st;
        st.delete_artifact_async(&audit, &id).await?;
        // Its drafts go with it; `artifact_deleted` tells the people.
        drafts.end_artifact(id.as_str());
        let gone = working.artifact_gone(id.as_str());
        clax_realtime::working::settle(st, &audit, &events, &working, &gone);
        cache.remove_artifact(id.as_str());
        events.publish(Event::ArtifactDeleted {
            artifact_id: id.as_str().to_string(),
        });
        // After the event, so a live page's deletion reaches only the
        // streams that saw the page.
        live_ids.remove(id.as_str());
        Ok(())
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Every version of the artifact, filtered for an agent channel's reader;
/// without the token, no session ID.
pub async fn list_versions(
    State(s): State<AppState>,
    a: Agent<clax_http::agent::VersionsList>,
    aid: Result<Path<String>, PathRejection>,
) -> Result<Json<Value>, ApiError> {
    let id = parse_id(&path(aid)?)?;
    let vf = VisFor::of(&a.caller, &s);
    let versions = s
        .store_call(move |st| {
            st.get_artifact(&id)?.ok_or(CoreError::NotFound)?;
            let vis = vf.build(st)?;
            Ok(vis.filter_versions(&st.list_versions(&id)?))
        })
        .await?;
    let mut v = json!({"versions": versions});
    if !a.holds_token() {
        strip_sessions(&mut v);
    }
    Ok(Json(v))
}

/// Publishes the next version. A person's agent publishes from a session,
/// as its person and never as a page (spec §6.7, §8.2); the answer is
/// filtered for an agent channel's reader, so a file carried forward from
/// someone it has not approved stays withheld. A body naming `comments` is
/// 400 `invalid_args`: the switch is set at creation and by its own route.
/// The answer carries `pending_capabilities` and `warnings`, as a
/// create's does. A page pulled from a remote first takes the versions
/// published there since its link's base ([`crate::pull::catch_up`]).
///
/// The version is proposed ([`Store::propose_version_async`]): with no
/// check due it is made at once and the answer is as it always was. With
/// checks due it is a candidate: the route waits for it to settle and
/// answers 201 with the version and the candidate's brief (`candidate`),
/// or the candidate's refusal; with `Prefer: respond-async` it answers 202
/// `{candidate, url}` at once. A publish sent again with the agent
/// token's key while its candidate checks names that candidate.
pub async fn publish(
    State(s): State<AppState>,
    TokenOrAgent(a): TokenOrAgent<clax_http::agent::Publish>,
    audit: AuditCtx,
    headers: HeaderMap,
    aid: Result<Path<String>, PathRejection>,
    req: Result<JsonBytes, JsonRejection>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let id = parse_id(&path(aid)?)?;
    if s.live_ids.contains(id.as_str()) {
        return Err(ApiError::bad_request(
            "live_page",
            "a live page takes snapshots from the Clax extension; it cannot be published",
        ));
    }
    person_agent_session(&a.caller)?;
    let by_page = page_marker(&a.caller, &headers)?;
    let mut p = parse_body(req, "the publish limit", |r: PublishRequest| {
        if r.comments.is_some() {
            return Err(ApiError::bad_request(
                "invalid_args",
                "comments is set when an artifact is made; PUT /api/hosted/artifacts/<id>/comments changes it",
            ));
        }
        if r.forked_from.is_some() {
            return Err(ApiError::bad_request(
                "invalid_args",
                "forked_from is set when an artifact is made",
            ));
        }
        Ok(validate(r)?)
    })
    .await?;
    clax_core::publish::check_update_title(p.title.as_deref())?;
    let truncated = p.note_truncated;
    let session = session_header(&headers)?;
    let grant = a.grant().map(str::to_string);
    let key = publish_key(&headers, grant.as_deref())?;
    if session.is_some() && s.store.is_hidden(id.as_str()) {
        // A draft is the app's own work in progress: no session owns or watches it.
        return Err(crate::routes::app_drafts::refused("session"));
    }
    p.by_page = by_page;
    p.person = publisher(&a.caller);
    admin_change(&s, &a.caller, &id, None, p.capabilities.clone(), p.contract).await?;
    // A pulled page's versions published there since come down first.
    crate::pull::catch_up(&s, &id).await;
    // A person's agent's publish leaves the owner's agents' untargeted
    // feedback where it is: it is not the person's agent's to take.
    let retarget = grant.is_none();
    let events = s.events.clone();
    let ctx = s.feedback_ctx();
    let vf = VisFor::of(&a.caller, &s);
    let drafts = s.drafts.clone();
    let mut scan = LegacyScan::of(&p);
    // Subscribed before the publish, so a candidate's settling is never
    // missed between its proposal and the wait below.
    let mut settled_rx = s.events.subscribe();
    let respond_async = prefers_async(&headers);
    let after = (
        events.clone(),
        ctx.clone(),
        vf.clone(),
        drafts.clone(),
        audit.clone(),
    );
    let outcome = s
        .store_call_async(move |st| async move {
            let st = &*st;
            let session = publishing_session(st, &session, grant.as_deref())?;
            let _keyed = lock_key(st, &grant, &key).await;
            // A publish sent again whose first answer was lost: what it made.
            if let Some((a, v)) = replayed(
                st,
                grant.as_deref(),
                key.as_deref(),
                Some(&id),
                &vf.build(st)?,
            )? {
                return Ok(Published::Done(a, v, None, Vec::new()));
            }
            // Sent again while the candidate its first sending proposed
            // checks (or once it was refused): the same candidate, never
            // a second one.
            if let (Some(g), Some(k)) = (grant.as_deref(), key.as_deref())
                && let Some(cand) = st.candidate_of_key(&id, g, k)?
            {
                match cand.state {
                    clax_store::candidates::CandidateState::Refused => {
                        return Err(clax_store::candidates::refusal_error(&cand));
                    }
                    _ => {
                        scan.note_stored_root(st, &id)?;
                        return Ok(Published::Checking {
                            approved: st.capability_approval(&id)?,
                            candidate: Box::new(cand),
                            session,
                            scan,
                        });
                    }
                }
            }
            // Read before the clear below: the threads this session was
            // working on are linked to the new version.
            if let Some(sid) = &session {
                p.working_threads = working_threads_of(&ctx, sid, id.as_str());
            }
            // The previous version's files the reader may not see never
            // constrain the publish (spec §21.7).
            let vis = vf.build(st)?;
            if vis.filters()
                && let Some(n) = p.if_version
                && let Some(prev) = st.get_version(&id, n)?
            {
                p.hidden = vis.filter_hidden_files(&prev);
            }
            p.publish_key = publish_key_of(&grant, &key);
            let approved = st.capability_approval(&id)?;
            scan.note_stored_root(st, &id)?;
            let (artifact, version) = match st
                .propose_version_async(&audit, &id, p, session.as_deref())
                .await?
            {
                Proposed::Published(a, v) => (*a, v),
                Proposed::Checking(cand, _) => {
                    events.publish(crate::candidates::event_of(st, &cand));
                    return Ok(Published::Checking {
                        candidate: Box::new(cand),
                        approved,
                        session,
                        scan,
                    });
                }
            };
            super::permissions::tell_if_narrowed(st, &events, &id, approved.as_ref())?;
            if let Some(sid) = &session {
                published_from(st, &audit, &ctx, &drafts, sid, &artifact, retarget)?;
            }
            events.publish(Event::Version {
                artifact_id: artifact.id.clone(),
                n: version.n,
                by_page,
                title: Some(artifact.title.clone()),
                at: Some(version.created_at.clone()),
            });
            for tid in &version.addresses {
                if let Some(t) = st.get_thread(tid)? {
                    crate::routes::threads::publish_thread(&ctx, st, &t);
                }
            }
            let warnings = legacy_warnings(st, scan, &artifact, &version).await?;
            vis.filter_published(st, &artifact, &version)
                .map(|(a, v)| Published::Done(a, v, None, warnings))
        })
        .await?;
    let (artifact, version, candidate, warnings) = match outcome {
        Published::Done(a, v, c, w) => (a, v, c, w),
        Published::Checking {
            candidate,
            approved,
            session,
            scan,
        } => {
            let url = format!("/a/{}", candidate.artifact_id);
            if respond_async {
                let v = json!({"candidate": candidate_brief(&candidate), "url": url,
                               "note_truncated": truncated});
                return Ok((StatusCode::ACCEPTED, Json(v)));
            }
            wait_settled(&s, &mut settled_rx, &candidate.id).await?;
            let (events, ctx, vf, drafts, audit) = after;
            let cid = candidate.id.clone();
            s.store_call_async(move |st| async move {
                let st = &*st;
                let cand = st.candidate(&cid)?.ok_or(CoreError::NotFound)?;
                let Some(n) = cand.version_n else {
                    return Err(clax_store::candidates::refusal_error(&cand));
                };
                let id = clax_core::ArtifactId::parse(&cand.artifact_id)?;
                let artifact = st.get_artifact(&id)?.ok_or(CoreError::NotFound)?;
                let version = st.get_version(&id, n)?.ok_or(CoreError::NotFound)?;
                super::permissions::tell_if_narrowed(st, &events, &id, approved.as_ref())?;
                if let Some(sid) = &session {
                    published_from(st, &audit, &ctx, &drafts, sid, &artifact, retarget)?;
                }
                let warnings = legacy_warnings(st, scan, &artifact, &version).await?;
                let (a, v) = vf.build(st)?.filter_published(st, &artifact, &version)?;
                Ok((a, v, Some(candidate_brief(&cand)), warnings))
            })
            .await?
        }
    };
    // A public twin that follows new versions gets this one.
    if let Ok(id) = clax_core::ArtifactId::parse(artifact["id"].as_str().unwrap_or_default()) {
        crate::public::after_publish(&s, &id);
    }
    let url = format!("/a/{}", artifact["id"].as_str().unwrap_or_default());
    let mut v =
        json!({"artifact": artifact, "version": version, "url": url, "note_truncated": truncated});
    if !warnings.is_empty() {
        v["warnings"] = json!(warnings);
    }
    if let Some(c) = candidate {
        v["candidate"] = c;
    }
    say_pending(&s, &mut v).await?;
    if !a.holds_token() {
        strip_sessions(&mut v);
    }
    Ok((StatusCode::CREATED, Json(v)))
}

/// What a publish's store call came to: the version made (filtered for
/// its reader, with its candidate's brief when it came from one), or a
/// candidate checking.
enum Published {
    /// The version and artifact, the candidate's brief, and the answer's
    /// `warnings` ([`legacy_warnings`]).
    Done(Value, Value, Option<Value>, Vec<String>),
    Checking {
        candidate: Box<clax_store::candidates::Candidate>,
        approved: Option<clax_store::capability_approvals::Approval>,
        session: Option<String>,
        /// What the publish's files were read for, to warn of once the
        /// candidate is a version.
        scan: LegacyScan,
    },
}

/// Whether the request asks for an answer before its work is done
/// (`Prefer: respond-async`, RFC 7240): a publish proposed as a candidate
/// (checks are due on it) then answers 202 with its candidate.
fn prefers_async(headers: &HeaderMap) -> bool {
    headers
        .get_all("prefer")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .any(|p| p.trim().eq_ignore_ascii_case("respond-async"))
}

/// A candidate as a publish's answer names it: `{id, state, base, url}`.
fn candidate_brief(c: &clax_store::candidates::Candidate) -> Value {
    json!({
        "id": c.id, "state": c.state, "base": c.base,
        "url": format!("/api/artifacts/{}/candidates/{}", c.artifact_id, c.id),
    })
}

/// Waits until candidate `id` is no longer checking: read from the store
/// first, then on each `candidate` event naming it (and again whenever
/// `rx`, subscribed before the candidate was proposed, fell behind).
async fn wait_settled(
    s: &AppState,
    rx: &mut tokio::sync::broadcast::Receiver<clax_core::events::Stamped>,
    id: &str,
) -> Result<(), ApiError> {
    use tokio::sync::broadcast::error::RecvError;
    loop {
        let cid = id.to_string();
        let checking = s
            .store_call(move |st| {
                Ok(st
                    .candidate(&cid)?
                    .is_some_and(|c| c.state == clax_store::candidates::CandidateState::Checking))
            })
            .await?;
        if !checking {
            return Ok(());
        }
        loop {
            match rx.recv().await {
                Ok(e) => {
                    if let Event::Candidate {
                        candidate_id,
                        state,
                        ..
                    } = &e.event
                        && candidate_id == id
                        && state != "checking"
                    {
                        break;
                    }
                }
                Err(RecvError::Lagged(_)) => break,
                Err(RecvError::Closed) => {
                    return Err(ApiError::from(CoreError::TaskFailed));
                }
            }
        }
    }
}

#[derive(Deserialize)]
pub struct RestoreBody {
    version: Option<u32>,
    if_version: Option<u32>,
    #[serde(flatten)]
    declaration: clax_core::publish::RestoreDeclaration,
    /// Every other field, which the route refuses by name (serde's
    /// `deny_unknown_fields` does not work beside `flatten`).
    #[serde(flatten)]
    other: serde_json::Map<String, Value>,
}

/// `POST /api/artifacts/<aid>/versions:restore` `{version, if_version}`:
/// republishes version `version`'s files as a new version, in one store
/// transaction ([`Store::propose_restore_async`]), without a publish's
/// path checks on them (they are history); documents are untouched. It is
/// proposed as a publish is: a restore that checks are due on is a
/// candidate, waited on as a publish waits (its answer then carries
/// `candidate`, or the candidate's refusal), or answered 202 `{candidate,
/// url}` at once with `Prefer: respond-async`. Optional `title`,
/// `icon`, `capabilities`, `label` and `note` are set in the same version
/// as a publish sets them (checked as a publish's: 400
/// `invalid_capabilities`, `label_too_long`); without them the declaration
/// is untouched. The answer is publish's (201 `{artifact, version, url,
/// note_truncated, pending_capabilities}`), and a `version` event follows. 409
/// `conflict` with `current` when `if_version` is not the current version,
/// 404 `not_found` for an unknown artifact or version, 400 `invalid_args`
/// when a field is missing or one it does not take is sent (naming it),
/// 400 `live_page` for a live page. An
/// `X-Clax-Session` must name a live session, which the version records.
/// On a hosted daemon the token restores only where the owner's scope
/// updates the artifact ([`clax_http::hosted::require_right`]: 403
/// `not_permitted` at one shared with the owner as a viewer or open by its
/// link), and changes its capabilities only where the owner administers
/// it (403 `admin_only`, [`admin_change`]). Version `n` is restored under
/// its own root, a legacy one (none) included, and that is no change of
/// the root: an editor's to make.
pub async fn restore(
    State(s): State<AppState>,
    d: clax_http::agent::DeniedToGrants,
    _t: clax_http::auth::RequireToken,
    hosted: Option<axum::Extension<clax_http::hosted::HostedRequest>>,
    audit: AuditCtx,
    headers: HeaderMap,
    aid: Result<Path<String>, PathRejection>,
    req: Result<Json<RestoreBody>, JsonRejection>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let id = parse_id(&path(aid)?)?;
    // On hosted the token writes a version only where the owner's scope
    // updates, as a publish does.
    let right = (RightType::Artifacts, "update");
    clax_http::hosted::require_right(&s, hosted.as_deref(), right, id.as_str()).await?;
    if s.live_ids.contains(id.as_str()) {
        return Err(ApiError::bad_request(
            "live_page",
            "a live page takes snapshots from the Clax extension; it cannot be restored",
        ));
    }
    let b = body(req)?;
    if let Some(field) = b.other.keys().next() {
        return Err(ApiError::bad_request(
            "invalid_args",
            format!("versions:restore does not take `{field}`"),
        ));
    }
    let (Some(n), Some(if_version)) = (b.version, b.if_version) else {
        return Err(ApiError::bad_request(
            "invalid_args",
            "version and if_version are required",
        ));
    };
    let (declaration, truncated) = b.declaration.validated()?;
    // A restore that declares none takes the restored version's: that is a
    // change of capabilities when it differs from the current one. The
    // restored version is served under its own root, legacy included,
    // which becomes the stored one: a change of the root for `admin_only`
    // only from one `clax@` root to another
    // ([`clax_core::contract::changes_root`]).
    let (declared, aid) = (declaration.capabilities.clone(), id.clone());
    let found = s
        .store_call_async(move |st| async move {
            let capabilities = match declared {
                Some(c) => c,
                None => match st.version_capabilities(aid.as_str(), n) {
                    Ok(c) => c,
                    // The restore itself answers an unknown artifact or
                    // version.
                    Err(clax_core::CoreError::NotFound) => return Ok(None),
                    Err(e) => return Err(e),
                },
            };
            Ok(Some((capabilities, st.version_root(&aid, n).await?)))
        })
        .await?;
    if let Some((capabilities, root)) = found {
        let caller = d.caller(&s).await?;
        // A restore of a legacy version, named or not, is no change of
        // the root.
        let root = clax_core::contract::clax_root(root);
        admin_change(&s, &caller, &id, None, Some(capabilities), root).await?;
    }
    let session = session_header(&headers)?;
    let events = s.events.clone();
    // Subscribed before the restore, as a publish's wait is.
    let mut settled_rx = s.events.subscribe();
    let respond_async = prefers_async(&headers);
    let outcome = s
        .store_call_async(move |st| async move {
            let st = &*st;
            let session = publishing_session(st, &session, None)?;
            let approved = st.capability_approval(&id)?;
            let (artifact, version) = match st
                .propose_restore_async(&audit, &id, n, if_version, session.as_deref(), declaration)
                .await?
            {
                Proposed::Published(a, v) => (*a, v),
                Proposed::Checking(cand, _) => {
                    events.publish(crate::candidates::event_of(st, &cand));
                    return Ok(Restored::Checking(Box::new(cand), approved));
                }
            };
            super::permissions::tell_if_narrowed(st, &events, &id, approved.as_ref())?;
            events.publish(Event::Version {
                artifact_id: artifact.id.clone(),
                n: version.n,
                by_page: false,
                title: Some(artifact.title.clone()),
                at: Some(version.created_at.clone()),
            });
            Ok(Restored::Done(Box::new((artifact, version))))
        })
        .await?;
    let (artifact, version, candidate) = match outcome {
        Restored::Done(made) => (made.0, made.1, None),
        Restored::Checking(candidate, approved) => {
            if respond_async {
                let url = format!("/a/{}", candidate.artifact_id);
                let v = json!({"candidate": candidate_brief(&candidate), "url": url,
                               "note_truncated": truncated});
                return Ok((StatusCode::ACCEPTED, Json(v)));
            }
            // The version and its event come with the candidate's
            // acceptance (`crate::candidates`).
            wait_settled(&s, &mut settled_rx, &candidate.id).await?;
            let (events, cid) = (s.events.clone(), candidate.id.clone());
            s.store_call(move |st| {
                let cand = st.candidate(&cid)?.ok_or(CoreError::NotFound)?;
                let Some(n) = cand.version_n else {
                    return Err(clax_store::candidates::refusal_error(&cand));
                };
                let id = clax_core::ArtifactId::parse(&cand.artifact_id)?;
                let artifact = st.get_artifact(&id)?.ok_or(CoreError::NotFound)?;
                let version = st.get_version(&id, n)?.ok_or(CoreError::NotFound)?;
                super::permissions::tell_if_narrowed(st, &events, &id, approved.as_ref())?;
                Ok((artifact, version, Some(candidate_brief(&cand))))
            })
            .await?
        }
    };
    let url = format!("/a/{}", artifact.id);
    let mut v =
        json!({"artifact": artifact, "version": version, "url": url, "note_truncated": truncated});
    if let Some(c) = candidate {
        v["candidate"] = c;
    }
    say_pending(&s, &mut v).await?;
    Ok((StatusCode::CREATED, Json(v)))
}

/// What a restore's store call came to: the version made, or a candidate
/// checking and the capability approval held before it.
enum Restored {
    Done(Box<(clax_core::model::Artifact, clax_core::model::Version)>),
    Checking(
        Box<clax_store::candidates::Candidate>,
        Option<clax_store::capability_approvals::Approval>,
    ),
}

/// Sets `answer`'s `pending_capabilities` (a publish answer's): what its
/// artifact's current version declares that waits for approval in Clax
/// ([`clax_store::Store::pending_capabilities`]), `null` when nothing does,
/// and `null` too when the current version is no longer the answer's
/// `version` (another publish landed after this one; [`pending_of`]).
/// Publishing never approves, whoever publishes. An answer that withholds
/// the declaration from its reader (`artifact.capabilities` null, as the
/// visibility filter leaves it) says nothing of it either.
async fn say_pending(s: &AppState, answer: &mut Value) -> Result<(), ApiError> {
    if answer["artifact"]
        .get("capabilities")
        .is_some_and(Value::is_null)
    {
        return Ok(());
    }
    let Some(id) = answer["artifact"]["id"]
        .as_str()
        .and_then(|i| ArtifactId::parse(i).ok())
    else {
        return Ok(());
    };
    let pending = s.store_call(move |st| st.pending_capabilities(&id)).await?;
    answer["pending_capabilities"] = pending_of(&answer["version"], pending);
    Ok(())
}

/// `pending` as the `pending_capabilities` of an answer whose version is
/// `version`: read after the publish's transaction, it is of a later
/// version when another publish landed meanwhile, and then says nothing of
/// this one (`null`).
fn pending_of(
    version: &Value,
    pending: Option<clax_store::capability_approvals::Pending>,
) -> Value {
    match pending {
        Some(p) if version["n"].as_u64() == Some(u64::from(p.version)) => json!(p),
        _ => Value::Null,
    }
}

/// What a publish's files are read for before the store takes them, so
/// its answer can warn of calls into the legacy runtime
/// ([`legacy_warnings`]): the lines of the page text it puts that call
/// `window.claude`, the paths it puts, and whether the files it carries
/// from the previous version are read too.
struct LegacyScan {
    calls: Vec<String>,
    put: std::collections::BTreeSet<String>,
    /// The publish puts `clax.json` or declares a root (by the `contract`
    /// argument or that `clax.json`), or the artifact's stored root is
    /// legacy ([`LegacyScan::note_stored_root`]): each may move a page off the
    /// legacy runtime with files it does not send.
    carried: bool,
    /// The publish declares no root, by the `contract` argument or a
    /// `clax.json`: an artifact's first version is then given one.
    undeclared: bool,
    /// What the publish's own check has to tell the publisher
    /// (`ValidatedPublish::warnings`).
    said: Vec<String>,
}

impl LegacyScan {
    fn of(p: &clax_core::publish::ValidatedPublish) -> LegacyScan {
        use clax_core::publish::FileChange;
        LegacyScan {
            calls: clax_core::contract::legacy_calls_in(&p.files),
            put: p
                .files
                .iter()
                .filter(|(_, c)| matches!(c, FileChange::Put(_)))
                .map(|(path, _)| path.clone())
                .collect(),
            carried: p.contract.is_some()
                || matches!(
                    p.files.get(clax_core::manifest::MANIFEST_PATH),
                    Some(FileChange::Put(_))
                ),
            undeclared: p.contract.is_none(),
            said: p.warnings.clone(),
        }
    }

    /// Reads the carried files too when `id`'s stored root, before the
    /// publish, is legacy.
    fn note_stored_root(&mut self, st: &Store, id: &ArtifactId) -> clax_core::Result<()> {
        if let Some(a) = st.get_artifact(id)?
            && clax_core::contract::parse_root(&a.contract_version).is_none()
        {
            self.carried = true;
        }
        Ok(())
    }
}

/// The publish answer's `warnings` for `version` of `artifact`, which the
/// publish `scan` read made: when the version is served under a `clax@`
/// root, one naming each `path:line` of its page text that calls the
/// legacy runtime it is not served ([`clax_core::contract::legacy_warning`]).
/// The files the publish put are read from it; the files carried from the
/// previous version are read too when the publish put `clax.json`, passed
/// the `contract` argument, or found the stored root legacy (a page moving
/// off the legacy runtime does one of these), and otherwise were read when
/// the version that last declared the root was. Before it, what the
/// publish's own check said (an argument it did not follow), and, for an
/// artifact's first version whose publish declared no root, the root it
/// was given and how to choose another
/// ([`clax_core::contract::inferred_notice`]). Empty when there is
/// nothing to say; a warning never refuses the publish.
async fn legacy_warnings(
    st: &Store,
    scan: LegacyScan,
    artifact: &Artifact,
    version: &clax_core::model::Version,
) -> clax_core::Result<Vec<String>> {
    let id = ArtifactId::parse(&artifact.id)?;
    let mut out = scan.said;
    if scan.undeclared
        && version.n == 1
        && let Some(root) = st.version_root(&id, 1).await?
    {
        out.push(clax_core::contract::inferred_notice(root));
    }
    if clax_core::contract::parse_root(&artifact.contract_version).is_none() {
        return Ok(out);
    }
    let mut calls = scan.calls;
    if scan.carried {
        for (path, meta) in &version.files {
            if scan.put.contains(path) || !clax_core::contract::page_text(&meta.content_type) {
                continue;
            }
            if let Some(bytes) = st.content().read_file(&id, version.n, path).await?
                && let Ok(text) = std::str::from_utf8(&bytes)
            {
                calls.extend(clax_core::contract::legacy_calls(path, text));
            }
        }
    }
    // By path, each path's lines in order.
    calls.sort_by(|a, b| {
        let path = |s: &str| s.rsplit_once(':').map_or(s, |(p, _)| p).to_string();
        path(a).cmp(&path(b))
    });
    out.extend(clax_core::contract::legacy_warning(&calls));
    Ok(out)
}

/// Version `n`, filtered for an agent channel's reader; without the token,
/// no session ID.
pub async fn get_version(
    State(s): State<AppState>,
    a: Agent<clax_http::agent::VersionGet>,
    params: Result<Path<(String, u32)>, PathRejection>,
) -> Result<Json<Value>, ApiError> {
    let (aid, n) = path(params)?;
    let id = parse_id(&aid)?;
    let vf = VisFor::of(&a.caller, &s);
    let v = s
        .store_call(move |st| {
            st.get_artifact(&id)?.ok_or(CoreError::NotFound)?;
            let v = st.get_version(&id, n)?.ok_or(CoreError::NotFound)?;
            let mut view = json!(v);
            let vis = vf.build(st)?;
            vis.filter_version(&v, &mut view);
            Ok(view)
        })
        .await?;
    let mut v = json!({"version": v});
    if !a.holds_token() {
        strip_sessions(&mut v);
    }
    Ok(Json(v))
}

/// The current version's files: `{files, version}`, each file an agent
/// channel's reader may not see left out (`files_withheld`).
pub async fn files(
    State(s): State<AppState>,
    a: Agent<clax_http::agent::FilesList>,
    aid: Result<Path<String>, PathRejection>,
) -> Result<Json<Value>, ApiError> {
    let id = parse_id(&path(aid)?)?;
    let vf = VisFor::of(&a.caller, &s);
    let v = s
        .store_call(move |st| {
            let a = st.get_artifact(&id)?.ok_or(CoreError::NotFound)?;
            let v = st
                .get_version(&id, a.current_version)?
                .ok_or(CoreError::NotFound)?;
            let mut view = json!({"files": v.files, "version": v.n});
            let vis = vf.build(st)?;
            vis.filter_files(&v, &mut view);
            Ok(view)
        })
        .await?;
    Ok(Json(v))
}

/// Who reads a fork's lineage ([`forked_from_view`]): whether they may
/// read its source decides whether its title is named.
#[derive(Clone)]
pub(crate) struct SourceReader {
    caller: clax_http::auth::Caller,
    member: Option<clax_http::hosted::MemberRights>,
    hosted: bool,
}

impl SourceReader {
    /// `caller`, a hosted daemon's signed-in person `member` (`None`: no
    /// member), on a hosted daemon when `hosted`.
    pub(crate) fn new(
        caller: clax_http::auth::Caller,
        member: Option<clax_http::hosted::MemberRights>,
        hosted: bool,
    ) -> SourceReader {
        SourceReader {
            caller,
            member,
            hosted,
        }
    }

    /// Whether they may read artifact `src`: a hosted daemon's scoped
    /// caller by their reach (also by `src`'s link); the owner and the
    /// owner's agents of a local daemon always; a person's agent by its
    /// rights (on a hosted daemon within its reach); a local
    /// daemon's connected person by their person rights; on a hosted daemon
    /// a guest or no session only when `src` is shared by link, and on a
    /// local daemon, whose browsers read every artifact, always.
    fn may_read(&self, st: &Store, src: &Artifact) -> clax_core::Result<bool> {
        use clax_http::auth::Caller;
        let read = (RightType::Artifacts, "read");
        if let Some(m) = &self.member {
            return m.allows_at(st, read, &src.id);
        }
        Ok(match &self.caller {
            Caller::Owner { .. } | Caller::OwnerAgent { .. } => true,
            Caller::PersonAgent { person, rights, .. } if self.hosted => {
                clax_http::agent::grant_at(st, true, rights, person.as_deref(), read, &src.id)?
                    .unwrap_or(false)
            }
            Caller::PersonAgent { person, rights, .. } => {
                rights.allows(RightType::Artifacts, "read", Some(&src.id), &|x| {
                    x == src.id && src.authors.creator == *person
                })
            }
            Caller::Person { viewer } => {
                let pid = viewer.public_id.as_str();
                let own = |x: &str| st.artifact_created_by(x, Some(pid)).unwrap_or(false);
                st.person_rights(pid)?
                    .allows(RightType::Artifacts, "read", Some(&src.id), &own)
            }
            Caller::Viewer { .. } | Caller::Anonymous if self.hosted => {
                st.link_access(&src.id)?.is_some()
            }
            Caller::Viewer { .. } | Caller::Anonymous => true,
        })
    }
}

/// `a`'s lineage as `reader` sees it: `{artifact_id, version, title}`, the
/// title the source's (as `vis` filters it for an agent) when it still
/// exists and `reader` may read it, else null; `None` when `a` is no fork.
///
/// # Errors
/// The store's.
pub(crate) fn forked_from_view(
    st: &Store,
    a: &Artifact,
    reader: &SourceReader,
    vis: Option<&clax_http::views::thread::Vis>,
) -> clax_core::Result<Option<Value>> {
    let Some(f) = &a.forked_from else {
        return Ok(None);
    };
    let source = match ArtifactId::parse(&f.artifact_id) {
        Ok(id) => st.get_artifact(&id)?,
        Err(_) => None,
    };
    let title = match source {
        Some(s) if reader.may_read(st, &s)? => {
            let mut view = json!(s);
            if let Some(vis) = vis {
                vis.filter_artifact(st, &s, &[], &mut view)?;
            }
            view["title"].clone()
        }
        _ => Value::Null,
    };
    Ok(Some(
        json!({"artifact_id": f.artifact_id, "version": f.version, "title": title}),
    ))
}

/// Why `caller` may not fork artifact `aid` (one they may read, as the
/// route's extractor checked for an agent and a hosted daemon's signed-in
/// person, `member`), or `None` when they may: a person's agent and
/// `member` need `create` in their rights; a local daemon's connected
/// person needs read on `aid` (404 without) and `create` in their own
/// person rights; a guest is refused 403 `not_permitted`, no credential
/// 401; the owner and the owner's agents may. A live page is never forked.
///
/// # Errors
/// The store's.
pub(crate) fn fork_refusal(
    st: &Store,
    caller: &clax_http::auth::Caller,
    member: Option<&clax_core::rights::Rights>,
    aid: &str,
) -> clax_core::Result<Option<ApiError>> {
    use clax_http::auth::Caller;
    let create =
        |r: &clax_core::rights::Rights| r.allows(RightType::Artifacts, "create", None, &|_| false);
    let no_create = || {
        Some(ApiError::forbidden(
            "not_permitted",
            "your rights here do not let you create (clax-artifacts)",
        ))
    };
    if member.is_some_and(|m| !create(m)) {
        return Ok(no_create());
    }
    Ok(match caller {
        Caller::Owner { .. } | Caller::OwnerAgent { .. } => None,
        Caller::PersonAgent { rights, .. } => (!create(rights)).then(no_create).flatten(),
        Caller::Person { .. } if member.is_some() => None,
        Caller::Person { viewer } => {
            let pid = viewer.public_id.as_str();
            let rights = st.person_rights(pid)?;
            let own = |x: &str| st.artifact_created_by(x, Some(pid)).unwrap_or(false);
            if !rights.allows(RightType::Artifacts, "read", Some(aid), &own) {
                Some(ApiError::not_found())
            } else if !create(&rights) {
                no_create()
            } else {
                None
            }
        }
        Caller::Viewer { .. } => Some(ApiError::forbidden(
            "not_permitted",
            "a guest cannot fork: sign in as a person of this Clax first",
        )),
        Caller::Anonymous => Some(ApiError::unauthorized()),
    })
}

/// Whether a browser's `caller` may edit artifact `aid`, as `whoami`'s
/// `can_edit` says (never a person's agent): the owner, and the owner's
/// agents, on a daemon with no hosted people, else when the owner's rights
/// `update` it; a signed-in person (`member`) whose rights `update` it;
/// no one else.
///
/// # Errors
/// The store's.
pub(crate) fn browser_edits(
    st: &Store,
    caller: &clax_http::auth::Caller,
    member: Option<&clax_http::hosted::MemberRights>,
    hosted: bool,
    aid: &str,
) -> clax_core::Result<bool> {
    use clax_http::auth::Caller;
    let update = (RightType::Artifacts, "update");
    match (caller, member) {
        (Caller::Owner { .. } | Caller::OwnerAgent { .. }, _) => Ok(
            !hosted || clax_http::hosted::MemberRights::owner(st)?.allows_at(st, update, aid)?
        ),
        (_, Some(m)) => m.allows_at(st, update, aid),
        _ => Ok(false),
    }
}

/// `POST /api/artifacts/<aid>/fork` body.
#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct ForkBody {
    /// The version to fork; the current version when absent.
    version: Option<u32>,
}

/// Forks version `version` (default the current one) of the artifact into
/// a new artifact of the caller's (spec 2026-10-11-clax-dev-hosted-design
/// H11; [`clax_store::forks`]): `{artifact, version, url}` with
/// `artifact.forked_from`, 201. It needs read on the source and `create`
/// (multi-person rights): a person's agent's, a hosted daemon's signed-in
/// person's, or a local daemon's connected person's own rights; the owner
/// and the owner's agents hold both. A guest (a named viewer who is no
/// connected person) is refused 403 `not_permitted`, no credential 401;
/// a person beyond the live seats forks as one within them. A person's agent
/// forks from a session, as its person; the fork is the forking person's,
/// and the session, when one is named, watches it.
pub async fn fork(
    State(s): State<AppState>,
    a: Agent<clax_http::agent::ArtifactsFork>,
    _o: clax_http::viewer::SameOrigin,
    audit: AuditCtx,
    req: Result<Json<ForkBody>, JsonRejection>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    use clax_http::auth::Caller;
    let id = a.artifact()?;
    let b = body(req)?;
    if s.live_ids.contains(id.as_str()) {
        return Err(ApiError::bad_request(
            "live_page",
            "a live page cannot be forked: its versions are snapshots of a page elsewhere",
        ));
    }
    person_agent_session(&a.caller)?;
    let (c, m, aid) = (a.caller.clone(), a.member_rights(), id.as_str().to_string());
    s.store_call(move |st| fork_refusal(st, &c, m.as_deref(), &aid))
        .await?
        .map_or(Ok(()), Err)?;
    // Who forks: the owner (no person), a person's agent's person, or a
    // connected person in their browser.
    let person: Option<String> = match &a.caller {
        Caller::PersonAgent { person, .. } => person.clone(),
        Caller::Person { viewer } => Some(viewer.public_id.clone()),
        _ => None,
    };
    // A spectator forks too: a fork writes nothing of the source's (spec
    // 2026-10-11-clax-dev-hosted-design §7: beyond the seats one reads and
    // forks).
    // The session the verified caller speaks for: an agent's alone. A
    // browser's X-Clax-Session names no session of its own.
    let session = a.caller.session().map(str::to_string);
    let grant = a.grant().map(str::to_string);
    let events = s.events.clone();
    let vf = VisFor::of(&a.caller, &s);
    let reader = SourceReader::new(a.caller.clone(), a.member().cloned(), s.hosted.is_some());
    let (mut artifact, version, lineage) = s
        .store_call_async(move |st| async move {
            let st = &*st;
            let session = publishing_session(st, &session, grant.as_deref())?;
            let (artifact, version) = st
                .fork_artifact_async(
                    &audit,
                    &id,
                    b.version,
                    person.as_deref(),
                    session.as_deref(),
                )
                .await?;
            if let Some(sid) = &session {
                st.ensure_watch(&audit, sid, &ArtifactId::parse(&artifact.id)?)?;
            }
            events.publish(Event::Version {
                artifact_id: artifact.id.clone(),
                n: version.n,
                by_page: false,
                title: Some(artifact.title.clone()),
                at: Some(version.created_at.clone()),
            });
            let vis = vf.build(st)?;
            let lineage = forked_from_view(st, &artifact, &reader, Some(&vis))?;
            let (a, v) = vis.filter_published(st, &artifact, &version)?;
            Ok((a, v, lineage))
        })
        .await?;
    artifact["forked_from"] = json!(lineage);
    let url = format!("/a/{}", artifact["id"].as_str().unwrap_or_default());
    let mut v = json!({"artifact": artifact, "version": version, "url": url});
    if !a.holds_token() {
        strip_sessions(&mut v);
    }
    Ok((StatusCode::CREATED, Json(v)))
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::pending_of;
    use clax_core::capabilities::Added;
    use clax_store::capability_approvals::Pending;
    use serde_json::{Value, json};

    fn pending_at(version: u32) -> Pending {
        Pending {
            version,
            declaration_sha256: "sha".into(),
            added: Added {
                capabilities: vec!["shell".into()],
                hosts: Vec::new(),
            },
        }
    }

    #[test]
    fn a_publish_answer_says_only_its_own_versions_pending() {
        let mine = json!({"n": 3});
        assert_eq!(
            pending_of(&mine, Some(pending_at(3)))["capabilities"],
            json!(["shell"])
        );
        // Another publish landed before the read: it is not this answer's.
        assert_eq!(pending_of(&mine, Some(pending_at(4))), Value::Null);
        assert_eq!(pending_of(&mine, None), Value::Null);
        assert_eq!(pending_of(&Value::Null, Some(pending_at(3))), Value::Null);
    }
}
