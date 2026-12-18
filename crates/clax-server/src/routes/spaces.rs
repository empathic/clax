//! Shared Spaces routes (`/api/spaces…`).
//!
//! - `GET /api/spaces` (`Agent<SpacesList>`): list spaces the caller belongs to.
//! - `POST /api/spaces` (`DeniedToGrants`, browser/owner-by-hand only): create a space.
//! - `GET /api/spaces/{sid}` (`Agent<SpacesGet>`): space metadata, caller's role,
//!   active members, and live artifact IDs (no filtered content views here; fetch
//!   full artifact views via `GET /api/artifacts?space={sid}`).
//! - `PATCH /api/spaces/{sid}` (`DeniedToGrants`): rename / update description (space `admin`).
//! - `DELETE /api/spaces/{sid}` (`DeniedToGrants`): delete space without deleting its artifacts (space `admin`).
//! - `POST /api/spaces/{sid}/members` (`DeniedToGrants`): add or change a member's access (space `admin`).
//! - `DELETE /api/spaces/{sid}/members/{pid}` (`DeniedToGrants`): remove a member or leave (space `admin` or self).
//! - `POST /api/spaces/{sid}/artifacts` (`Agent<SpaceArtifactsAdd>`): add an artifact to the space
//!   (requires space `editor`/`admin`, administering the artifact, and agent `update` right).
//! - `DELETE /api/spaces/{sid}/artifacts/{aid}` (`Agent<SpaceArtifactsRemove>`): remove an artifact
//!   from the space (space `admin`, or space `editor` who administers or added the artifact).

use super::artifacts::{body, path};
use axum::Json;
use axum::extract::rejection::{JsonRejection, PathRejection};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use clax_core::CoreError;
use clax_core::rights::RightType;
use clax_http::agent::{
    Agent, DeniedToGrants, SpaceArtifactsAdd, SpaceArtifactsRemove, SpacesGet, SpacesList,
    admin_only, administers,
};
use clax_http::audit::DeferredAudit;
use clax_http::auth::Caller;
use clax_http::error::ApiError;
use clax_http::state::AppState;
use clax_http::viewer::SameOrigin;
use clax_store::shares::ShareAccess;
use clax_store::spaces::{SpaceTarget, member_key};
use serde::Deserialize;
use serde_json::{Value, json};

fn person_of_caller(c: &Caller) -> Result<Option<String>, ApiError> {
    match c {
        Caller::Owner { .. }
        | Caller::OwnerAgent { .. }
        | Caller::PersonAgent { person: None, .. } => Ok(None),
        Caller::Person { viewer } => Ok(Some(viewer.public_id.clone())),
        Caller::PersonAgent {
            person: Some(p), ..
        } => Ok(Some(p.clone())),
        Caller::Anonymous => Err(ApiError::unauthorized()),
        Caller::Viewer { .. } => Err(ApiError::forbidden(
            "not_a_person",
            "only the owner and connected people use spaces",
        )),
    }
}

async fn admin_person(s: &AppState, d: &DeniedToGrants) -> Result<Option<String>, ApiError> {
    match d.caller(s).await? {
        Caller::Owner { .. } => Ok(None),
        Caller::Person { viewer } => Ok(Some(viewer.public_id)),
        Caller::Anonymous => Err(ApiError::unauthorized()),
        Caller::OwnerAgent { .. } | Caller::PersonAgent { .. } => {
            Err(clax_http::auth::not_for_agents())
        }
        Caller::Viewer { .. } => Err(ApiError::forbidden(
            "not_a_person",
            "only the owner and connected people administer spaces",
        )),
    }
}

fn forbidden_code(e: ApiError) -> ApiError {
    match e.code {
        "forbidden" => ApiError::forbidden("forbidden", e.message),
        "admin_only" => admin_only(),
        _ => e,
    }
}

async fn recheck_git(s: &AppState) {
    if clax_http::git_remotes::recheck(s, None).await.is_err() {
        s.git_remotes.recheck_soon();
    }
}

/// `GET /api/spaces` → `{spaces}`.
pub async fn list(
    State(s): State<AppState>,
    a: Agent<SpacesList>,
) -> Result<Json<Value>, ApiError> {
    let person = person_of_caller(&a.caller)?;
    let spaces = s
        .store_call(move |st| st.list_spaces_for(person.as_deref()))
        .await?;
    Ok(Json(json!({"spaces": spaces})))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateSpaceBody {
    name: String,
    #[serde(default)]
    description: Option<String>,
}

/// `POST /api/spaces {name, description?}` → 201 `{space}`.
pub async fn create(
    State(s): State<AppState>,
    d: DeniedToGrants,
    _origin: SameOrigin,
    audit: DeferredAudit,
    req: Result<Json<CreateSpaceBody>, JsonRejection>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    d.refuse_agents()?;
    let person = admin_person(&s, &d).await?;
    let b = body(req)?;
    let desc = b.description.unwrap_or_default();
    let space = s
        .store_call(move |st| {
            st.create_space(&audit.resolve(st)?, &b.name, &desc, person.as_deref())
        })
        .await?;
    Ok((StatusCode::CREATED, Json(json!({"space": space}))))
}

/// `GET /api/spaces/{sid}` → `{space, role, members, artifact_ids}`.
pub async fn get(
    State(s): State<AppState>,
    a: Agent<SpacesGet>,
    sid: Result<Path<String>, PathRejection>,
) -> Result<Json<Value>, ApiError> {
    let sid = path(sid)?;
    let person = person_of_caller(&a.caller)?;
    let v = s
        .store_call(move |st| {
            let Some(role) = st.space_role(&sid, person.as_deref())? else {
                return Err(CoreError::NotFound);
            };
            let space = st.get_space(&sid)?.ok_or(CoreError::NotFound)?;
            let members = st.space_members(&sid)?;
            let artifact_ids = st.space_artifact_ids(&sid)?;
            Ok(json!({
                "space": space,
                "role": role.as_str(),
                "members": members,
                "artifact_ids": artifact_ids,
            }))
        })
        .await?;
    Ok(Json(v))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateSpaceBody {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    description: Option<String>,
}

/// `PATCH /api/spaces/{sid} {name?, description?}` → 200 `{space}`.
pub async fn update(
    State(s): State<AppState>,
    d: DeniedToGrants,
    _origin: SameOrigin,
    audit: DeferredAudit,
    sid: Result<Path<String>, PathRejection>,
    req: Result<Json<UpdateSpaceBody>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    d.refuse_agents()?;
    let person = admin_person(&s, &d).await?;
    let sid = path(sid)?;
    let b = body(req)?;
    let space = s
        .store_call(move |st| {
            match st.space_role(&sid, person.as_deref())? {
                Some(ShareAccess::Admin) => {}
                Some(_) => {
                    return Err(CoreError::invalid(
                        "forbidden",
                        "only a space admin can update the space",
                    ));
                }
                None => return Err(CoreError::NotFound),
            }
            st.update_space(
                &audit.resolve(st)?,
                &sid,
                b.name.as_deref(),
                b.description.as_deref(),
            )
        })
        .await
        .map_err(forbidden_code)?;
    Ok(Json(json!({"space": space})))
}

/// `DELETE /api/spaces/{sid}` → 204.
pub async fn delete(
    State(s): State<AppState>,
    d: DeniedToGrants,
    _origin: SameOrigin,
    audit: DeferredAudit,
    sid: Result<Path<String>, PathRejection>,
) -> Result<StatusCode, ApiError> {
    d.refuse_agents()?;
    let person = admin_person(&s, &d).await?;
    let sid = path(sid)?;
    let affected = s
        .store_call(move |st| {
            match st.space_role(&sid, person.as_deref())? {
                Some(ShareAccess::Admin) => {}
                Some(_) => {
                    return Err(CoreError::invalid(
                        "forbidden",
                        "only a space admin can delete the space",
                    ));
                }
                None => return Err(CoreError::NotFound),
            }
            st.delete_space(&audit.resolve(st)?, &sid)
        })
        .await
        .map_err(forbidden_code)?;
    for aid in &affected {
        crate::hosted::access_changed(&s, aid);
    }
    recheck_git(&s).await;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetMemberBody {
    #[serde(default)]
    person: Option<String>,
    #[serde(default)]
    github_login: Option<String>,
    access: String,
}

/// `POST /api/spaces/{sid}/members {person | github_login, access}` → 200 `{member}`.
pub async fn set_member(
    State(s): State<AppState>,
    d: DeniedToGrants,
    _origin: SameOrigin,
    audit: DeferredAudit,
    sid: Result<Path<String>, PathRejection>,
    req: Result<Json<SetMemberBody>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    d.refuse_agents()?;
    let person = admin_person(&s, &d).await?;
    let sid = path(sid)?;
    let b = body(req)?;
    let access = ShareAccess::parse(&b.access).ok_or_else(|| {
        ApiError::bad_request(
            "invalid_args",
            "access is viewer, commenter, editor or admin",
        )
    })?;
    let target = match (b.person, b.github_login) {
        (Some(p), None) => SpaceTarget::Person(p),
        (None, Some(l)) => SpaceTarget::GitHub(l),
        _ => {
            return Err(ApiError::bad_request(
                "invalid_args",
                "name exactly one of person or github_login",
            ));
        }
    };
    let (member, affected) = s
        .store_call(move |st| {
            match st.space_role(&sid, person.as_deref())? {
                Some(ShareAccess::Admin) => {}
                Some(_) => {
                    return Err(CoreError::invalid(
                        "forbidden",
                        "only a space admin can manage members",
                    ));
                }
                None => return Err(CoreError::NotFound),
            }
            st.set_space_member(
                &audit.resolve(st)?,
                &sid,
                &target,
                access,
                person.as_deref(),
            )
        })
        .await
        .map_err(forbidden_code)?;
    for aid in &affected {
        crate::hosted::access_changed(&s, aid);
    }
    recheck_git(&s).await;
    Ok(Json(json!({"member": member})))
}

/// `DELETE /api/spaces/{sid}/members/{pid}` → 204.
pub async fn remove_member(
    State(s): State<AppState>,
    d: DeniedToGrants,
    _origin: SameOrigin,
    audit: DeferredAudit,
    ids: Result<Path<(String, String)>, PathRejection>,
) -> Result<StatusCode, ApiError> {
    d.refuse_agents()?;
    let person = admin_person(&s, &d).await?;
    let (sid, pid) = path(ids)?;
    let affected = s
        .store_call(move |st| {
            let Some(role) = st.space_role(&sid, person.as_deref())? else {
                return Err(CoreError::NotFound);
            };
            let target_key = st.resolve_space_member_key(&pid)?;
            let self_remove = target_key == member_key(person.as_deref());
            if role != ShareAccess::Admin && !self_remove {
                return Err(CoreError::invalid(
                    "forbidden",
                    "only a space admin can remove other members",
                ));
            }
            st.remove_space_member(&audit.resolve(st)?, &sid, &pid)
        })
        .await
        .map_err(forbidden_code)?;
    for aid in &affected {
        crate::hosted::access_changed(&s, aid);
    }
    recheck_git(&s).await;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AddArtifactBody {
    artifact_id: String,
}

/// `POST /api/spaces/{sid}/artifacts {artifact_id}` → 200 `{space_id, artifact_id}`.
pub async fn add_artifact(
    State(s): State<AppState>,
    a: Agent<SpaceArtifactsAdd>,
    _origin: SameOrigin,
    audit: DeferredAudit,
    sid: Result<Path<String>, PathRejection>,
    req: Result<Json<AddArtifactBody>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let sid = path(sid)?;
    let b = body(req)?;
    let person = person_of_caller(&a.caller)?;
    // Check space membership and role first so non-members get 404 without
    // leaking space existence.
    let (sid_check, person_check) = (sid.clone(), person.clone());
    s.store_call(
        move |st| match st.space_role(&sid_check, person_check.as_deref())? {
            Some(ShareAccess::Editor | ShareAccess::Admin) => Ok(()),
            Some(_) => Err(CoreError::invalid(
                "forbidden",
                "only space editors and admins can add artifacts",
            )),
            None => Err(CoreError::NotFound),
        },
    )
    .await
    .map_err(forbidden_code)?;
    // Reach the artifact only through Agent::named_artifact (checks live pages,
    // read reach, and parses the ID).
    let aid = a.named_artifact(&s, &b.artifact_id).await?;
    // Anti-privilege-escalation invariant: adding an existing artifact to a
    // space requires administering that artifact (creator or effective Admin),
    // so a Viewer or Editor cannot place someone else's artifact in their own
    // space to escalate to Admin.
    let (aid_check, caller, hosted) = (aid.clone(), a.caller.clone(), s.hosted.is_some());
    let may_admin = s
        .store_call(move |st| administers(st, &caller, aid_check.as_str(), hosted))
        .await?;
    if !may_admin {
        return Err(admin_only());
    }
    a.also_needs(&s, (RightType::Artifacts, "update"), &aid)
        .await?;
    let (sid_add, aid_add) = (sid.clone(), aid.clone());
    s.store_call(move |st| {
        st.add_space_artifact(&audit.resolve(st)?, &sid_add, &aid_add, person.as_deref())?;
        Ok(())
    })
    .await?;
    crate::hosted::access_changed(&s, aid.as_str());
    recheck_git(&s).await;
    Ok(Json(json!({
        "space_id": sid,
        "artifact_id": aid.as_str(),
    })))
}

/// `DELETE /api/spaces/{sid}/artifacts/{aid}` → 204.
pub async fn remove_artifact(
    State(s): State<AppState>,
    a: Agent<SpaceArtifactsRemove>,
    _origin: SameOrigin,
    audit: DeferredAudit,
    ids: Result<Path<(String, String)>, PathRejection>,
) -> Result<StatusCode, ApiError> {
    let (sid, _) = path(ids)?;
    let aid = a.artifact()?;
    let person = person_of_caller(&a.caller)?;
    let (caller, hosted) = (a.caller.clone(), s.hosted.is_some());
    let aid_rm = aid.clone();
    s.store_call(move |st| {
        let Some(role) = st.space_role(&sid, person.as_deref())? else {
            return Err(CoreError::NotFound);
        };
        let Some(added_by) = st.space_artifact_added_by(&sid, aid_rm.as_str())? else {
            return Err(CoreError::NotFound);
        };
        let allowed = match role {
            ShareAccess::Admin => true,
            ShareAccess::Editor => {
                administers(st, &caller, aid_rm.as_str(), hosted)?
                    || added_by.as_deref() == person.as_deref()
            }
            ShareAccess::Viewer | ShareAccess::Commenter => false,
        };
        if !allowed {
            return Err(CoreError::invalid(
                "forbidden",
                "only a space admin, the artifact's admin, or whoever added it can remove it from this space",
            ));
        }
        st.remove_space_artifact(&audit.resolve(st)?, &sid, &aid_rm)?;
        Ok(())
    })
    .await
    .map_err(forbidden_code)?;
    crate::hosted::access_changed(&s, aid.as_str());
    recheck_git(&s).await;
    Ok(StatusCode::NO_CONTENT)
}
