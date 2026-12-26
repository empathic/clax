//! Pulling a page from a remote: a watch of a public artifact the signed-in
//! person may edit brings its current version down as a local artifact
//! linked to it ([`pull`]), whose new versions are pushed there without
//! asking (`crate::public::after_publish`). A publish to it first takes the
//! versions published there since its link's base ([`catch_up`]), so a
//! publish that did not see them meets the ordinary `conflict`. Its shared
//! data and assets stay there: the routes that would write or read them
//! here answer `not_on_remote` ([`refuse_pulled`]).

use crate::public::{self, Client, RemoteFail};
use base64::Engine as _;
use clax_core::model::{Artifact, Version, Watch};
use clax_core::publish::{Encoding, FileInput, PublishRequest, ValidatedPublish};
use clax_core::{ArtifactId, Event, Secret};
use clax_http::audit::DeferredAudit;
use clax_http::error::ApiError;
use clax_http::state::AppState;
use clax_store::remotes::Remote;
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// Whether public artifact `there` (the remote's `GET
/// /api/artifacts/<raid>` answer to this daemon's token) is one to pull: a
/// page, not a live one, whose threads the token's person may resolve
/// (`may_resolve`: its maker, its editors and the remote's owner hold it,
/// its viewers and commenters do not; the answer names no right to publish
/// for an agent token), every file of its current version theirs to read.
pub fn pullable(there: &Value) -> bool {
    let a = &there["artifact"];
    let n = a["current_version"].as_u64();
    a["may_resolve"] == true
        && a["kind"].as_str().unwrap_or("html") == "html"
        && n.is_some_and(|n| {
            version_entry(there, n).is_some_and(|v| v["files_withheld"].as_u64().unwrap_or(0) == 0)
        })
}

/// Version `n`'s entry in `there`'s versions.
fn version_entry(there: &Value, n: u64) -> Option<&Value> {
    there["versions"]
        .as_array()?
        .iter()
        .find(|v| v["n"].as_u64() == Some(n))
}

/// A failure to read a public version that is no refusal of the remote's.
fn bad(origin: &str, message: String) -> RemoteFail {
    RemoteFail {
        origin: origin.to_string(),
        status: Some(502),
        code: "bad_answer".into(),
        message,
        body: Value::Null,
    }
}

/// Public version `n` of `raid` (listed in `there`) as a publish of it
/// here, its files read with `c`: their bytes, the version's label and
/// note, the artifact's title, description and icon, and the legacy root
/// for a version whose `clax.json` names no root contract (or that has
/// none), as a push declares one ([`crate::public`]). On local version
/// `base`, whose paths are `prev`, it names those it lacks as removed.
async fn version_of(
    c: &Client,
    origin: &str,
    there: &Value,
    raid: &str,
    n: u32,
    base: Option<(u32, Vec<String>)>,
) -> Result<ValidatedPublish, RemoteFail> {
    let v = version_entry(there, n.into())
        .ok_or_else(|| bad(origin, format!("version {n} is not listed")))?;
    if v["files_withheld"].as_u64().unwrap_or(0) > 0 {
        return Err(bad(origin, format!("version {n} has files withheld")));
    }
    let meta = v["files"]
        .as_object()
        .ok_or_else(|| bad(origin, format!("version {n} lists no files")))?;
    let b64 = base64::engine::general_purpose::STANDARD;
    let nn = n.to_string();
    let mut files = BTreeMap::new();
    let mut root_named = false;
    for (path, m) in meta {
        let segs = crate::routes::remote_apps::file_segments(path)
            .map_err(|_| bad(origin, format!("'{path}' is not a file's path")))?;
        let mut at = vec!["api", "artifacts", raid, "versions", nn.as_str(), "files"];
        at.extend(segs.iter().map(String::as_str));
        let max = clax_core::publish::MAX_FILE_BYTES as usize;
        let f = c
            .forward(reqwest::Method::GET, &at, &[], Vec::new(), None, max)
            .await?;
        if !(200..300).contains(&f.status) {
            return Err(f.refusal(origin));
        }
        if path == clax_core::manifest::MANIFEST_PATH {
            root_named = clax_core::manifest::root_of(&f.body).is_some();
        }
        files.insert(
            path.clone(),
            Some(FileInput {
                content: b64.encode(&f.body),
                encoding: Encoding::Base64,
                content_type: m["content_type"].as_str().map(str::to_string),
            }),
        );
    }
    let if_version = base.as_ref().map(|(b, _)| *b);
    for gone in base.into_iter().flat_map(|(_, prev)| prev) {
        files.entry(gone).or_insert(None);
    }
    let a = &there["artifact"];
    let text = |v: &Value| v.as_str().map(str::to_string);
    clax_core::publish::validate(PublishRequest {
        title: text(&a["title"]),
        description: text(&a["description"]),
        icon: text(&a["icon"]),
        label: text(&v["label"]),
        note: text(&v["note"]),
        if_version,
        contract: (!root_named).then(|| clax_core::contract::LEGACY_ROOT.to_string()),
        files,
        ..Default::default()
    })
    .map_err(|e| {
        bad(
            origin,
            format!("version {n} is not one to publish here: {e}"),
        )
    })
}

/// Pulls public artifact `raid` of `remote` (`there`, [`pullable`]), read
/// with `token`, and has session `sid` watch it (`replies_armed`, recorded
/// under `audit`): its current version becomes version 1 of a local
/// artifact, its mirror when it has one ([`clax_store::Store::pull_remote`]).
/// The artifact, its version and the watch.
///
/// # Errors
/// The remote's ([`crate::routes::remote_artifacts::failed`]); the store's.
#[allow(clippy::too_many_arguments)]
pub async fn pull(
    s: &AppState,
    remote: &Remote,
    token: Secret,
    raid: &str,
    there: &Value,
    sid: String,
    audit: DeferredAudit,
    replies_armed: bool,
) -> Result<(Artifact, Version, Watch), ApiError> {
    let n = there["artifact"]["current_version"].as_u64().unwrap_or(0) as u32;
    let c = Client::for_agent(s, &remote.origin, Some(token));
    let p = match clax_rt::sendable(version_of(&c, &remote.origin, there, raid, n, None)).await {
        // The owner's agent pulled it (the watch route is the owner's
        // alone): the copy here is the owner's write.
        Ok(p) => p.by(clax_core::attribution::Attribution::Owner),
        Err(f) => return Err(crate::routes::remote_artifacts::failed(s, remote, f).await),
    };
    let url = format!("{}/a/{raid}", remote.origin);
    let (rid, raid) = (remote.id.clone(), raid.to_string());
    let (a, v, w) = s
        .store_call_async(move |st| async move {
            let audit = audit.for_session(&st, &sid)?;
            st.pull_remote(&audit, &sid, (&rid, &raid), &url, n, p, replies_armed)
                .await
        })
        .await?;
    announce(s, &a, &v);
    s.events.publish(Event::Agents {
        artifacts: vec![a.id.clone()],
    });
    s.linked.links_changed();
    s.linked
        .kick(Some(&remote.id), crate::linked::Reads::Artifact(&a.id));
    Ok((a, v, w))
}

fn announce(s: &AppState, a: &Artifact, v: &Version) {
    s.events.publish(Event::Version {
        artifact_id: a.id.clone(),
        n: v.n,
        by_page: false,
        title: Some(a.title.clone()),
        at: Some(v.created_at.clone()),
    });
}

/// Before a publish to `aid`: when it is pulled and its current version
/// is its link's base, takes the versions published on its public copy
/// since, in order, as its next local versions by no session, so a publish
/// that did not see them meets the ordinary `conflict`. Anything that
/// fails (the remote not reached, a version withheld from the token's
/// agents) takes nothing more: the publish goes on, and its automatic
/// push is refused `remote_moved`, as when both sides moved.
pub async fn catch_up(s: &AppState, aid: &ArtifactId) {
    if s.hosted.is_some() {
        return;
    }
    let a2 = aid.as_str().to_string();
    let link = s
        .store_call(move |st| Ok(st.remote_links(&a2)?.into_iter().find(|l| l.pulled)))
        .await;
    let Ok(Some(link)) = link else {
        return;
    };
    // An automatic push of the version before holds it: its version
    // there is this daemon's, not one to take.
    let lock = public::push_lock(aid.as_str(), &link.remote_id);
    let _held = lock.lock().await;
    let (id, rid) = (aid.clone(), link.remote_id.clone());
    let read = s
        .store_call(move |st| {
            let link = st.remote_link(id.as_str(), &rid)?;
            let current = st.get_artifact(&id)?;
            let prev = match &current {
                Some(a) => st.get_version(&id, a.current_version)?,
                None => None,
            };
            Ok((st.find_remote(&rid)?, st.remote_token(&rid)?, link, prev))
        })
        .await;
    let Ok((Some(remote), Some(token), Some(link), Some(prev))) = read else {
        return;
    };
    if prev.n != link.pushed_n {
        return;
    }
    let c = Client::for_agent(s, &remote.origin, Some(token));
    let raid = link.remote_artifact_id.clone();
    let there = match clax_rt::sendable(c.get(&format!("/api/artifacts/{raid}"))).await {
        Ok(v) => v,
        Err(f) => {
            public::note_failure(s, &remote, &f).await;
            return;
        }
    };
    let head = there["artifact"]["current_version"].as_u64().unwrap_or(0) as u32;
    let mut base = (prev.n, prev.files.keys().cloned().collect::<Vec<_>>());
    for n in link.remote_n + 1..=head {
        let p = clax_rt::sendable(version_of(
            &c,
            &remote.origin,
            &there,
            &raid,
            n,
            Some(base.clone()),
        ))
        .await;
        let p = match p {
            // As the pull that made the copy: the owner's write here.
            Ok(p) => p.by(clax_core::attribution::Attribution::Owner),
            Err(f) => {
                tracing::warn!(artifact = aid.as_str(), version = n, error = %f.message, "a public version was not taken");
                public::note_failure(s, &remote, &f).await;
                return;
            }
        };
        let (id, rid, r2) = (aid.clone(), remote.id.clone(), raid.clone());
        let taken = s
            .store_call_async(move |st| async move {
                st.take_remote_version(&clax_core::audit::AuditCtx::DAEMON, &id, (&rid, &r2), n, p)
                    .await
            })
            .await;
        match taken {
            Ok((a, v)) => {
                announce(s, &a, &v);
                base = (v.n, v.files.keys().cloned().collect());
            }
            Err(e) => {
                tracing::warn!(
                    artifact = aid.as_str(),
                    version = n,
                    code = e.code,
                    "a public version was not taken"
                );
                return;
            }
        }
    }
}

/// 400 `not_on_remote` `{origin, name, url}` for an artifact pulled from a
/// remote ([`clax_store::remotes::RemoteLink::pulled`]): its shared data
/// and assets are its public copy's, which this Clax does not reach yet.
///
/// # Errors
/// That, or the store's.
pub async fn refuse_pulled(s: &AppState, id: &ArtifactId) -> Result<(), ApiError> {
    if s.hosted.is_some() {
        return Ok(());
    }
    let a = id.as_str().to_string();
    let found = s
        .store_call(move |st| {
            let Some(l) = st.remote_links(&a)?.into_iter().find(|l| l.pulled) else {
                return Ok(None);
            };
            let r = st.find_remote(&l.remote_id)?;
            Ok(Some((l.url, r)))
        })
        .await?;
    let Some((url, r)) = found else {
        return Ok(());
    };
    let (name, origin) = r.map(|r| (r.name, r.origin)).unwrap_or_default();
    let mut e = ApiError::bad_request(
        "not_on_remote",
        format!(
            "this page is pulled from {url} on {name} ({origin}): its shared data and assets are there, which this Clax does not change"
        ),
    );
    e.extra.insert("origin".into(), json!(origin));
    e.extra.insert("name".into(), json!(name));
    e.extra.insert("url".into(), json!(url));
    Err(e)
}
