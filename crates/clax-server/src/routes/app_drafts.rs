//! Draft artifacts, all
//! behind the token: `POST /api/drafts` makes one, `GET /api/drafts` lists
//! them, `DELETE /api/drafts/<id>` removes one for good. A draft is
//! published (`POST /api/artifacts/<id>/versions`, with no session),
//! rendered and read like any artifact, and hidden from every listing.

use super::artifacts::{JsonBytes, parse_body, path};
use axum::Json;
use axum::extract::rejection::{JsonRejection, PathRejection};
use axum::extract::{Extension, Path, State};
use axum::http::StatusCode;
use clax_core::CoreError;
use clax_core::audit::AuditCtx;
use clax_core::publish::{FileInput, PublishRequest, validate};
use clax_core::rights::RightType;
use clax_http::auth::RequireToken;
use clax_http::error::ApiError;
use clax_http::headers::parse_id;
use clax_http::hosted::HostedRequest;
use clax_http::state::AppState;
use clax_store::Store;
use clax_store::drafts::{DRAFT_MAX_AGE, DraftDocs};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// One file of a draft: its text, or a publish's file object.
#[derive(Deserialize)]
#[serde(untagged)]
enum DraftFile {
    Text(String),
    File(FileInput),
}

/// The body of `POST /api/drafts`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateBody {
    /// The app the draft changes; absent or null for a new app.
    #[serde(default)]
    of: Option<String>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    capabilities: Option<Value>,
    /// The root contract the draft's version 1 declares,
    /// `clax@<major>.<minor>`, as a publish's `contract`.
    #[serde(default)]
    contract: Option<String>,
    #[serde(default)]
    files: BTreeMap<String, DraftFile>,
    /// Whether the draft's fetches use `of`'s network grants (default
    /// true); false keeps it offline.
    #[serde(default)]
    inherit_net: Option<bool>,
}

/// `POST /api/drafts` `{of, title, capabilities, contract, files,
/// inherit_net?}`: a draft of the app `of` (or of a new app) whose version
/// 1 holds `files` (each a string, or a publish's `{content, encoding,
/// content_type}`) and declares `contract` (or the `clax.json` among
/// `files` does; else it is given one, as any new artifact is),
/// with a copy of `of`'s documents (on a hosted daemon, at an app another
/// person made, those the caller's level there reads, and none without
/// `clax-db` `read` there). Its fetches use `of`'s network grants
/// unless `inherit_net` is false. 201 `{draft: {id, of, version, docs_copied,
/// docs_truncated}}`; 404 when `of` is missing (or, on a hosted daemon, out
/// of the caller's reach), 400 `invalid_args` when it is a draft, and a
/// publish's validation errors.
pub async fn create(
    State(s): State<AppState>,
    _d: clax_http::agent::DeniedToGrants,
    _t: RequireToken,
    hosted: Option<Extension<HostedRequest>>,
    who: clax_http::identity::Identity,
    audit: AuditCtx,
    req: Result<JsonBytes, JsonRejection>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let (of, p, inherit_net) = parse_body(req, "the publish limit", |b: CreateBody| {
        let of = b.of.as_deref().map(parse_id).transpose()?;
        let inherit_net = b.inherit_net.unwrap_or(true);
        let files = b
            .files
            .into_iter()
            .map(|(k, f)| {
                let f = match f {
                    DraftFile::Text(content) => FileInput {
                        content,
                        encoding: Default::default(),
                        content_type: None,
                    },
                    DraftFile::File(f) => f,
                };
                (k, Some(f))
            })
            .collect();
        let mut p = validate(PublishRequest {
            title: b.title,
            capabilities: b.capabilities,
            contract: b.contract,
            files,
            ..PublishRequest::default()
        })?;
        // Only the daemon token makes drafts (`RequireToken`): the owner's.
        p.author = Some(clax_core::attribution::Attribution::Owner);
        Ok((of, p, inherit_net))
    })
    .await?;
    if let Some(of) = &of {
        clax_http::hosted::require_reach(&s, hosted.as_deref(), of.as_str()).await?;
    }
    // On hosted, the copy of `of`'s documents is what the caller reads
    // there: every one the owner reads at an app the owner made; at one
    // shared with the owner or open by its link, those the caller's level
    // there reads, and none without `clax-db` `read`.
    let member = hosted.and_then(|h| h.0.member);
    let on = s.hosted.is_some();
    let docs = {
        let of = of.clone();
        s.store_call(move |st| {
            Ok(match (&of, on) {
                (Some(of), true)
                    if !clax_http::db_caller::token_at(st, true, true, of.as_str())? =>
                {
                    let reads = member.as_ref().is_some_and(|m| {
                        m.allows_at(st, (RightType::Db, "read"), of.as_str())
                            .unwrap_or(false)
                    });
                    if reads {
                        DraftDocs::As(clax_http::db_caller::base_caller_at(
                            st,
                            true,
                            true,
                            &who,
                            of.as_str(),
                        )?)
                    } else {
                        DraftDocs::None
                    }
                }
                _ => DraftDocs::Owner,
            })
        })
        .await?
    };
    let ctx = audit.clone();
    let mut d = {
        let of = of.clone();
        s.store_call(move |st| st.create_draft_with(&ctx, of.as_ref(), p, inherit_net))
            .await?
    };
    // The app's documents go into the draft's own store once it exists; a
    // copy that fails takes the draft with it.
    if let Some(of) = &of {
        let did = parse_id(&d.artifact.id)?;
        // On its own task, as every call of the stores' host is
        // (`AppState::app_data_call`): the Worker's host is not `Send`.
        let (host, store, from, to) =
            (s.app_data.clone(), s.store.clone(), of.clone(), did.clone());
        let copied = clax_rt::spawn(async move {
            clax_http::app_data_host::copy_app_docs(&*host, &store, &from, &to, &docs).await
        })
        .await
        .map_err(|_| clax_core::CoreError::TaskFailed)
        .and_then(|r| r);
        match copied {
            Ok((copied, truncated)) => (d.docs_copied, d.docs_truncated) = (copied, truncated),
            Err(e) => {
                let gone = s.store_call(move |st| st.delete_draft(&audit, &did)).await;
                if let Err(g) = gone {
                    tracing::warn!(error = %g.message, "a draft whose copy failed was not deleted");
                }
                return Err(e.into());
            }
        }
    }
    Ok((
        StatusCode::CREATED,
        Json(json!({"draft": {
            "id": d.artifact.id,
            "of": d.of,
            "version": d.version.n,
            "docs_copied": d.docs_copied,
            "docs_truncated": d.docs_truncated,
        }})),
    ))
}

/// `GET /api/drafts`: `{drafts: [{id, of, created_at}]}`, oldest first; on
/// a hosted daemon those in the caller's reach alone.
pub async fn list(
    State(s): State<AppState>,
    _d: clax_http::agent::DeniedToGrants,
    _t: RequireToken,
    hosted: Option<Extension<HostedRequest>>,
) -> Result<Json<Value>, ApiError> {
    // On a hosted daemon, the drafts in the caller's reach alone.
    let scope = s.hosted.as_ref().map(|_| hosted.and_then(|h| h.0.member));
    let drafts = s
        .store_call(move |st| {
            let mut drafts = st.list_drafts()?;
            if let Some(scope) = scope {
                drafts.retain(|d| scope.as_ref().is_some_and(|m| m.lists(st, &d.id)));
            }
            Ok(drafts)
        })
        .await?;
    Ok(Json(json!({ "drafts": drafts })))
}

/// `DELETE /api/drafts/<id>`: removes the draft, its versions' files and
/// its documents for good. `{deleted: true}`; 404 when `id` is no draft.
pub async fn delete(
    State(s): State<AppState>,
    _d: clax_http::agent::DeniedToGrants,
    _t: RequireToken,
    hosted: Option<Extension<HostedRequest>>,
    audit: AuditCtx,
    p: Result<Path<String>, PathRejection>,
) -> Result<Json<Value>, ApiError> {
    let id = parse_id(&path(p)?)?;
    clax_http::hosted::require_reach(&s, hosted.as_deref(), id.as_str()).await?;
    let cache = s.wrap_cache.clone();
    s.store_call(move |st| {
        if !st.delete_draft(&audit, &id)? {
            return Err(CoreError::NotFound);
        }
        cache.remove_artifact(id.as_str());
        Ok(())
    })
    .await?;
    Ok(Json(json!({"deleted": true})))
}

/// The body of `POST /api/drafts/<id>/renders`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RenderBody {
    digest: String,
    errors: Vec<Value>,
    failed_tests: u32,
}

/// `POST /api/drafts/<id>/renders` `{digest, errors, failed_tests}`:
/// records the app's render of the draft's files whose digest is `digest`
/// (`clax_core::digest::files_digest`: the files but `icon.svg`), clean
/// when `errors` is empty and `failed_tests` is 0; a later render of the
/// same digest replaces it. A job's publish step naming the draft is
/// refused 409 `not_rendered_clean` without a clean one. `{render: {draft_id,
/// digest, clean}}`; 404 when `id` is no draft; 400 `invalid_args` for a digest
/// that is not `sha256:` and 64 lower-case hex digits.
pub async fn render(
    State(s): State<AppState>,
    d: clax_http::agent::DeniedToGrants,
    _t: RequireToken,
    hosted: Option<Extension<HostedRequest>>,
    p: Result<Path<String>, PathRejection>,
    req: Result<JsonBytes, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    d.refuse_agents()?;
    let id = parse_id(&path(p)?)?;
    clax_http::hosted::require_reach(&s, hosted.as_deref(), id.as_str()).await?;
    let (digest, clean) = parse_body(req, "the request body limit", |b: RenderBody| {
        let hex = b.digest.strip_prefix("sha256:").unwrap_or_default();
        if hex.len() != 64 || !hex.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f')) {
            return Err(ApiError::bad_request(
                "invalid_args",
                "digest is sha256: and 64 lower-case hex digits",
            ));
        }
        Ok((b.digest, b.errors.is_empty() && b.failed_tests == 0))
    })
    .await?;
    let draft_id = id.as_str().to_string();
    let answer = json!({"render": {"draft_id": draft_id, "digest": digest, "clean": clean}});
    s.store_call(move |st| st.record_render(&id, &digest, clean))
        .await?;
    Ok(Json(answer))
}

/// Deletes the drafts older than [`DRAFT_MAX_AGE`] at `now`, and their
/// wrapped pages from `cache`; how many it deleted.
///
/// # Errors
/// The store's.
pub fn sweep(
    st: &Store,
    cache: &clax_http::wrap_cache::WrapCache,
    now: chrono::DateTime<chrono::Utc>,
) -> clax_core::Result<usize> {
    let gone = st.sweep_drafts(&AuditCtx::DAEMON, now, DRAFT_MAX_AGE)?;
    for id in &gone {
        cache.remove_artifact(id);
    }
    Ok(gone.len())
}

/// 403 `draft`: what a draft refuses (threads, sessions, watches).
pub(crate) fn refused(what: &str) -> ApiError {
    ApiError::forbidden("draft", format!("a draft takes no {what}"))
}
