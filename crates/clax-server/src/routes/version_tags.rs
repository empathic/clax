//! Per-artifact version tags ([`clax_core::version_tags`],
//! [`clax_store::version_tags`]): lightweight freeform labels pinned to
//! specific versions of an artifact.
//!
//! - `POST /api/artifacts/<aid>/versions/<n>/tags {tag}` idempotently adds one
//!   tag.
//! - `PUT /api/artifacts/<aid>/versions/<n>/tags {tags}` replaces the
//!   version's tags (`[]` clears).
//! - `PATCH /api/artifacts/<aid>/versions/<n>/tags {add?, remove?}` atomically
//!   adds then removes tags.
//! - `DELETE /api/artifacts/<aid>/versions/<n>/tags/<tag>` idempotently removes
//!   one tag (case-insensitive match).
//!
//! Write permission matches editing/publishing the artifact: `(Artifacts,
//! "update")` for agents (`Agent<VersionTags*>` + live session for person
//! agents), and [`browser_edits`] for browser callers (owner and editors).
//! Because version tags are freeform text authored by editors and agents, every
//! route is `Class::Filtered`: returned `tags` and `changed` are filtered
//! through [`Vis::filter_version_tags`], so an agent never sees or probes for
//! tags authored by someone its person has not approved.

use super::artifacts::{body, browser_edits, path};
use axum::Json;
use axum::extract::rejection::{JsonRejection, PathRejection};
use axum::extract::{Path, State};
use clax_core::audit::AuditCtx;
use clax_core::{ArtifactId, CoreError, Event};
use clax_http::agent::{Agent, person_agent_session};
use clax_http::auth::Caller;
use clax_http::error::ApiError;
use clax_http::headers::parse_id;
use clax_http::hosted::MemberRights;
use clax_http::state::AppState;
use clax_http::views::thread::{Vis, VisFor};
use clax_store::version_tags::{VersionTagEdit, VersionTagsEditResult};
use serde::Deserialize;
use serde_json::{Value, json};

/// `POST /api/artifacts/<aid>/versions/<n>/tags` body.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PostVersionTagBody {
    tag: String,
}

/// `PUT /api/artifacts/<aid>/versions/<n>/tags` body.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PutVersionTagsBody {
    tags: Vec<String>,
}

/// `PATCH /api/artifacts/<aid>/versions/<n>/tags` body.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PatchVersionTagsBody {
    #[serde(default)]
    add: Vec<String>,
    #[serde(default)]
    remove: Vec<String>,
}

/// Who wrote a version tag: `None` for the owner and the owner's agents, else
/// the connected person's public ID.
fn tag_author(c: &Caller) -> Option<String> {
    match c {
        Caller::PersonAgent { person, .. } => person.clone(),
        Caller::Person { viewer } => Some(viewer.public_id.clone()),
        _ => None,
    }
}

/// Checks permissions, applies `edit` to version `n` of `aid`, publishes
/// [`Event::VersionTags`] when the stored tag set changed, and returns the
/// edit outcome together with the caller's [`Vis`] for filtering.
async fn run_edit(
    s: &AppState,
    caller: &Caller,
    member: Option<MemberRights>,
    aid: &ArtifactId,
    n: u32,
    audit: AuditCtx,
    edit: VersionTagEdit,
) -> Result<(VersionTagsEditResult, Vis), ApiError> {
    person_agent_session(caller)?;
    if matches!(caller, Caller::Anonymous) {
        return Err(ApiError::unauthorized());
    }
    let c = caller.clone();
    let aid = aid.clone();
    let hosted = s.hosted.is_some();
    let author = tag_author(caller);
    let vf = VisFor::of(caller, s);
    let events = s.events.clone();
    let out = s
        .store_call(move |st| {
            if st.get_artifact(&aid)?.is_none() {
                return Err(CoreError::NotFound);
            }
            // Agent<VersionTags*> already checked (Artifacts, "update") for
            // Caller::PersonAgent; browser callers and hosted members must
            // pass browser_edits explicitly because member_gate only checks
            // Artifacts::read on /api/artifacts/{aid}/... paths.
            if !matches!(c, Caller::PersonAgent { .. })
                && !browser_edits(st, &c, member.as_ref(), hosted, aid.as_str())?
            {
                return Ok(None);
            }
            let res = st.edit_version_tags(&audit, &aid, n, author.as_deref(), &edit)?;
            if res.changed {
                events.publish(Event::VersionTags {
                    artifact_id: aid.as_str().to_string(),
                    n,
                });
            }
            let vis = vf.build(st)?;
            Ok(Some((res, vis)))
        })
        .await?;
    out.ok_or_else(|| {
        ApiError::forbidden(
            "not_permitted",
            "your rights here do not let you tag versions of this artifact",
        )
    })
}

/// `POST /api/artifacts/<aid>/versions/<n>/tags {tag}` → 200
/// `{artifact_id, version, tags, changed}`: idempotently adds one version tag.
pub async fn post_version_tag(
    State(s): State<AppState>,
    a: Agent<clax_http::agent::VersionTagsAdd>,
    _o: clax_http::viewer::SameOrigin,
    audit: AuditCtx,
    params: Result<Path<(String, u32)>, PathRejection>,
    req: Result<Json<PostVersionTagBody>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let (raw_aid, n) = path(params)?;
    let aid = parse_id(&raw_aid)?;
    let b = body(req)?;
    let (res, vis) = run_edit(
        &s,
        &a.caller,
        a.member().cloned(),
        &aid,
        n,
        audit,
        VersionTagEdit::Change {
            add: vec![b.tag],
            remove: Vec::new(),
        },
    )
    .await?;
    let before_vis = vis.filter_version_tags(aid.as_str(), &res.before);
    let after_vis = vis.filter_version_tags(aid.as_str(), &res.after);
    let changed = before_vis != after_vis;
    Ok(Json(json!({
        "artifact_id": aid.as_str(),
        "version": n,
        "tags": after_vis,
        "changed": changed,
    })))
}

/// `PUT /api/artifacts/<aid>/versions/<n>/tags {tags}` → 200
/// `{artifact_id, version, tags, changed}`: replaces the version's tags (`[]`
/// clears).
pub async fn put_version_tags(
    State(s): State<AppState>,
    a: Agent<clax_http::agent::VersionTagsPut>,
    _o: clax_http::viewer::SameOrigin,
    audit: AuditCtx,
    params: Result<Path<(String, u32)>, PathRejection>,
    req: Result<Json<PutVersionTagsBody>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let (raw_aid, n) = path(params)?;
    let aid = parse_id(&raw_aid)?;
    let b = body(req)?;
    let (res, vis) = run_edit(
        &s,
        &a.caller,
        a.member().cloned(),
        &aid,
        n,
        audit,
        VersionTagEdit::Replace(b.tags),
    )
    .await?;
    let before_vis = vis.filter_version_tags(aid.as_str(), &res.before);
    let after_vis = vis.filter_version_tags(aid.as_str(), &res.after);
    let changed = before_vis != after_vis;
    Ok(Json(json!({
        "artifact_id": aid.as_str(),
        "version": n,
        "tags": after_vis,
        "changed": changed,
    })))
}

/// `PATCH /api/artifacts/<aid>/versions/<n>/tags {add?, remove?}` → 200
/// `{artifact_id, version, tags, changed}`: atomically adds then removes tags.
pub async fn patch_version_tags(
    State(s): State<AppState>,
    a: Agent<clax_http::agent::VersionTagsPatch>,
    _o: clax_http::viewer::SameOrigin,
    audit: AuditCtx,
    params: Result<Path<(String, u32)>, PathRejection>,
    req: Result<Json<PatchVersionTagsBody>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let (raw_aid, n) = path(params)?;
    let aid = parse_id(&raw_aid)?;
    let b = body(req)?;
    let (res, vis) = run_edit(
        &s,
        &a.caller,
        a.member().cloned(),
        &aid,
        n,
        audit,
        VersionTagEdit::Change {
            add: b.add,
            remove: b.remove,
        },
    )
    .await?;
    let before_vis = vis.filter_version_tags(aid.as_str(), &res.before);
    let after_vis = vis.filter_version_tags(aid.as_str(), &res.after);
    let changed = before_vis != after_vis;
    Ok(Json(json!({
        "artifact_id": aid.as_str(),
        "version": n,
        "tags": after_vis,
        "changed": changed,
    })))
}

/// `DELETE /api/artifacts/<aid>/versions/<n>/tags/<tag>` → 200
/// `{artifact_id, version, tags, changed}`: idempotently removes one tag
/// matching `<tag>` case-insensitively.
pub async fn delete_version_tag(
    State(s): State<AppState>,
    a: Agent<clax_http::agent::VersionTagsRemove>,
    _o: clax_http::viewer::SameOrigin,
    audit: AuditCtx,
    params: Result<Path<(String, u32, String)>, PathRejection>,
) -> Result<Json<Value>, ApiError> {
    let (raw_aid, n, tag) = path(params)?;
    let aid = parse_id(&raw_aid)?;
    let (res, vis) = run_edit(
        &s,
        &a.caller,
        a.member().cloned(),
        &aid,
        n,
        audit,
        VersionTagEdit::Change {
            add: Vec::new(),
            remove: vec![tag],
        },
    )
    .await?;
    let before_vis = vis.filter_version_tags(aid.as_str(), &res.before);
    let after_vis = vis.filter_version_tags(aid.as_str(), &res.after);
    let changed = before_vis != after_vis;
    Ok(Json(json!({
        "artifact_id": aid.as_str(),
        "version": n,
        "tags": after_vis,
        "changed": changed,
    })))
}
