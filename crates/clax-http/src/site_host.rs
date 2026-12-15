//! Where each artifact's site is served: by this server's own store (the
//! daemon, and the Worker unless `CLAX_PER_CLAX` is `1`), or by a server of
//! the artifact's own over a store of its own (each clax's Durable Object
//! on the Worker), which the instance's store hands a copy of the rows its
//! site reads ([`clax_store::clax_rows`]) while it stays the system of
//! record. A [`SiteHost`] is that hand-off: [`LocalSites`] does nothing.
//!
//! The instance's half:
//!
//! - [`hand_off`], at each site code minted
//!   (`clax_server::routes::site_signin`): the artifact's app data is
//!   moved to its own store first (`AppDataHost`), the admission is
//!   recorded ([`clax_store::Store::clax_admit`]), and one call hands the
//!   artifact's rows, the holder's rows and the code's row to its server:
//!   the code redeems there, and the instance keeps no copy of it.
//! - [`SiteSync`] re-sends an admitted artifact's rows, with its admitted
//!   holders', when what its site reads changes: on the events of
//!   [`SiteSync::hear`], and on a request that may write under the
//!   artifact's API paths ([`SiteSync::request`]). The host calls
//!   [`SiteSync::flush`] after each request and before its answer leaves,
//!   so the next site request after a revocation's answer is refused.
//!
//! The clax's half is [`take_in`]: it imports a [`SiteCopy`], keeps its
//! code, and brings what its server holds in memory in step (the live
//! page set; the hidden set and the visibility generation move with the
//! import itself), then tells its own room sockets to check again.

use clax_core::{ArtifactId, CoreError, Event, Result};
use clax_store::clax_admissions::Admission;
use clax_store::clax_rows::ClaxRows;
use clax_store::site_sessions::{Holder, SiteCode};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::sync::Mutex;

/// One call to an artifact's own server: the rows it takes in, in order
/// ([`clax_store::Store::import_clax`]), the code it is to redeem, if any,
/// and the instance owner's token (`AppState::token`), which its server
/// serves with (the site's visitor IDs and the owner's bearer are the
/// instance's).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SiteCopy {
    pub artifact: String,
    pub token: String,
    pub rows: Vec<ClaxRows>,
    #[serde(default)]
    pub code: Option<SiteCode>,
}

/// Where artifacts' sites are served (see the module docs).
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
pub trait SiteHost: Send + Sync {
    /// Whether this server's own store serves every artifact's site: then
    /// nothing is handed off, and the other calls are never made.
    fn served_here(&self) -> bool;

    /// Hands `copy` to artifact `aid`'s own server, which has taken it in
    /// when this returns `Ok`.
    async fn send(&self, aid: &ArtifactId, copy: SiteCopy) -> Result<()>;

    /// Erases everything artifact `aid`'s own server keeps (it was
    /// deleted).
    async fn erase(&self, aid: &ArtifactId) -> Result<()>;
}

/// This server's own store serves every site: nothing is handed off.
pub struct LocalSites;

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl SiteHost for LocalSites {
    fn served_here(&self) -> bool {
        true
    }

    async fn send(&self, _aid: &ArtifactId, _copy: SiteCopy) -> Result<()> {
        Ok(())
    }

    async fn erase(&self, _aid: &ArtifactId) -> Result<()> {
        Ok(())
    }
}

/// Hands site code `code`, minted for `holder` bound to browser session
/// `browser` (its cookie's SHA-256), to artifact `aid`'s own server (see
/// the module docs): its app data moved first, the admission recorded,
/// then one [`SiteCopy`] of its rows, the holder's and the code's.
///
/// It runs on a task of its own: the hosts' calls are not `Send` on
/// wasm32, and once started it is seen through though its request gives
/// up.
///
/// # Errors
/// `NotFound` for a missing or deleted artifact; the stores', the app
/// data host's and the site host's. The code redeems nowhere then.
pub async fn hand_off(
    s: &crate::state::AppState,
    aid: &ArtifactId,
    holder: Holder,
    browser: Option<String>,
    code: SiteCode,
) -> Result<()> {
    let (s, aid) = (s.clone(), aid.clone());
    clax_rt::spawn(async move { send_code(&s, &aid, holder, browser, code).await })
        .await
        .map_err(|_| CoreError::TaskFailed)?
}

/// [`hand_off`]'s work, on its task.
async fn send_code(
    s: &crate::state::AppState,
    aid: &ArtifactId,
    holder: Holder,
    browser: Option<String>,
    code: SiteCode,
) -> Result<()> {
    let id = aid.clone();
    let moved = s.store.call(move |st| st.app_data_state(&id)).await?.moved;
    if !moved {
        // The move runs here, at the instance, which holds the rows: the
        // clax's own server never runs one (its app data host refuses an
        // import, `app_data_host::NoImport`).
        s.app_data
            .call(aid, clax_store::app_data::AppDataOp::FoldMark)
            .await?;
    }
    let id = aid.clone();
    let rows = s
        .store
        .call(move |st| {
            st.clax_admit(&id, &holder, browser.as_deref())?;
            Ok(vec![
                st.export_clax(&id)?,
                st.export_holder(&holder, browser.as_deref())?,
            ])
        })
        .await?;
    let copy = SiteCopy {
        artifact: aid.as_str().to_string(),
        token: s.token.clone(),
        rows,
        code: Some(code),
    };
    s.site_host.send(aid, copy).await
}

/// What a [`SiteSync`] has to do: re-send these artifacts (or every
/// admitted one), and erase those deleted.
#[derive(Default, Debug, PartialEq, Eq)]
pub struct Due {
    pub all: bool,
    pub artifacts: BTreeSet<String>,
    pub deleted: BTreeSet<String>,
}

impl Due {
    fn is_empty(&self) -> bool {
        !self.all && self.artifacts.is_empty() && self.deleted.is_empty()
    }

    fn merge(&mut self, other: Due) {
        self.all |= other.all;
        self.artifacts.extend(other.artifacts);
        self.deleted.extend(other.deleted);
    }
}

/// The paths under `/api/artifacts/<ID>` whose writes change rows its
/// site reads ([`clax_store::clax_rows::CLAX_TABLES`]), whether or not they
/// publish an event ([`SiteSync::request`]).
pub const SITE_ROW_PATHS: &[&str] = &[
    "assets",
    "installs",
    "capability-approval",
    "permissions",
    "tags",
    "head",
    "versions",
    "versions:restore",
];

/// Keeps admitted artifacts' own servers in step with the instance (see
/// the module docs). It hears the instance's events from when it is made.
pub struct SiteSync {
    rx: Mutex<tokio::sync::broadcast::Receiver<clax_core::events::Stamped>>,
    /// What is due and not yet sent: heard from requests, and what a
    /// failed send left.
    due: Mutex<Due>,
}

impl SiteSync {
    /// A sync of `s`'s artifacts, hearing its events from now.
    pub fn new(s: &crate::state::AppState) -> SiteSync {
        SiteSync {
            rx: Mutex::new(s.events.subscribe()),
            due: Mutex::new(Due::default()),
        }
    }

    /// What event `e` makes due: a new version, the artifact deleted, its
    /// site opened or closed, who may read it (`Access` naming it; naming
    /// none, a person removed, their rights changed or a browser session
    /// ended, every admitted artifact), its approved declaration, its tags
    /// (a tag of the list changed: the artifacts carrying it), its Comments
    /// switch. These are what the site routes and the page runtime read of
    /// the copy, and what a site room socket checks again on.
    pub fn hear(e: &Event, due: &mut Due) {
        match e {
            Event::ArtifactDeleted { artifact_id } => {
                due.deleted.insert(artifact_id.clone());
            }
            Event::Version { artifact_id, .. }
            | Event::SiteAccess { artifact_id, .. }
            | Event::Permissions { artifact_id }
            | Event::Comments { artifact_id, .. }
            | Event::Access {
                artifact_id: Some(artifact_id),
            } => {
                due.artifacts.insert(artifact_id.clone());
            }
            Event::Access { artifact_id: None } => due.all = true,
            Event::Tags {
                artifact_id,
                carriers,
            } => {
                due.artifacts.extend(artifact_id.iter().cloned());
                due.artifacts.extend(carriers.iter().cloned());
            }
            _ => {}
        }
    }

    /// Marks the artifact a request names due, when it may write (not
    /// `GET` or `HEAD`) the rows its site reads: `/api/artifacts/<ID>`
    /// itself (a metadata edit, a delete) or one of [`SITE_ROW_PATHS`]
    /// under it (an asset uploaded or deleted, an install, which publish no
    /// event), or anything under `/api/hosted/artifacts/<ID>` (its sharing).
    /// Its documents, threads, site codes and the rest are not the site's
    /// rows: they make nothing due.
    pub fn request(&self, method: &str, path: &str) {
        if matches!(method, "GET" | "HEAD") {
            return;
        }
        let id = if let Some(rest) = path.strip_prefix("/api/hosted/artifacts/") {
            rest.split('/').next()
        } else if let Some(rest) = path.strip_prefix("/api/artifacts/") {
            let mut segs = rest.split('/');
            let id = segs.next();
            match segs.next() {
                None => id,
                Some(seg) if SITE_ROW_PATHS.contains(&seg) => id,
                Some(_) => None,
            }
        } else {
            None
        };
        if let Some(id) = id.filter(|id| ArtifactId::parse(id).is_ok()) {
            self.lock_due().artifacts.insert(id.to_string());
        }
    }

    fn lock_due(&self) -> std::sync::MutexGuard<'_, Due> {
        self.due.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Whether a send failed and is still due: the host comes back soon.
    pub fn behind(&self) -> bool {
        !self.lock_due().is_empty()
    }

    /// What the events heard since the last flush, and the requests, made
    /// due; a receiver that fell behind makes every admitted artifact due.
    fn take(&self) -> Due {
        use tokio::sync::broadcast::error::TryRecvError;
        let mut due = std::mem::take(&mut *self.lock_due());
        let mut rx = self.rx.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            match rx.try_recv() {
                Ok(e) => Self::hear(&e.event, &mut due),
                Err(TryRecvError::Lagged(_)) => due.all = true,
                Err(TryRecvError::Empty | TryRecvError::Closed) => break,
            }
        }
        due
    }

    /// Sends what is due to the admitted artifacts' own servers and erases
    /// the deleted ones'; what fails stays due for the next flush
    /// ([`SiteSync::behind`]). Nothing is read or sent for an artifact no
    /// one was admitted to.
    pub async fn flush(&self, s: &crate::state::AppState) {
        if !s.site_host.served_here() {
            let due = self.take();
            if !due.is_empty() {
                let left = send_due(s, due).await;
                self.lock_due().merge(left);
            }
        } else {
            // Nothing is handed off: what is heard is dropped.
            drop(self.take());
        }
    }
}

/// Sends `due` (see [`SiteSync::flush`]); what is left due.
async fn send_due(s: &crate::state::AppState, due: Due) -> Due {
    let mut left = Due::default();
    for aid in &due.deleted {
        let Ok(id) = ArtifactId::parse(aid) else {
            continue;
        };
        let forget = aid.clone();
        let erased = match s.site_host.erase(&id).await {
            Ok(()) => s.store.call(move |st| st.clax_forget(&forget)).await,
            Err(e) => Err(e),
        };
        if let Err(e) = erased {
            tracing::warn!(artifact = aid.as_str(), error = %e, "a deleted artifact's own site was not erased");
            left.deleted.insert(aid.clone());
        }
    }
    let wanted: Option<Vec<String>> = (!due.all).then(|| {
        due.artifacts
            .iter()
            .filter(|a| !due.deleted.contains(*a))
            .cloned()
            .collect()
    });
    if wanted.as_ref().is_some_and(Vec::is_empty) {
        return left;
    }
    let admissions = match s
        .store
        .call(move |st| st.clax_admissions(wanted.as_deref()))
        .await
    {
        Ok(a) => a,
        Err(e) => {
            tracing::warn!(error = %e, "the admitted artifacts were not read");
            left.merge(Due {
                all: due.all,
                artifacts: due.artifacts,
                deleted: BTreeSet::new(),
            });
            return left;
        }
    };
    let mut by_artifact: Vec<(String, Vec<Admission>)> = Vec::new();
    for a in admissions {
        match by_artifact.last_mut() {
            Some((aid, list)) if *aid == a.artifact_id => list.push(a),
            _ => by_artifact.push((a.artifact_id.clone(), vec![a])),
        }
    }
    for (aid, list) in by_artifact {
        if let Err(e) = resend(s, &aid, list).await {
            tracing::warn!(artifact = aid.as_str(), error = %e, "an artifact's own site was not brought up to date");
            left.artifacts.insert(aid);
        }
    }
    left
}

/// Sends artifact `aid`'s rows and those of its admitted holders `list`
/// to its own server, then forgets each admission whose browser session
/// the instance no longer holds (its holder's site sessions ended with it
/// there too). An artifact the instance no longer holds at all (purged)
/// is erased there.
async fn resend(s: &crate::state::AppState, aid: &str, list: Vec<Admission>) -> Result<()> {
    let id = ArtifactId::parse(aid).map_err(|_| CoreError::NotFound)?;
    let lookup = id.clone();
    let read = s
        .store
        .call(move |st| {
            let mut rows = vec![st.export_clax(&lookup)?];
            let mut ended = Vec::new();
            let mut seen = BTreeSet::new();
            for a in list {
                let key = (format!("{:?}", a.holder), a.browser_session.clone());
                if !seen.insert(key) {
                    continue;
                }
                let held = st.export_holder(&a.holder, a.browser_session.as_deref())?;
                let gone = a.browser_session.is_some()
                    && held
                        .tables
                        .iter()
                        .any(|t| t.table == "browser_sessions" && t.rows.is_empty());
                if gone {
                    ended.push(a);
                }
                rows.push(held);
            }
            Ok((rows, ended))
        })
        .await;
    let (rows, ended) = match read {
        Ok(r) => r,
        Err(CoreError::NotFound) => {
            s.site_host.erase(&id).await?;
            let forget = aid.to_string();
            return s.store.call(move |st| st.clax_forget(&forget)).await;
        }
        Err(e) => return Err(e),
    };
    let copy = SiteCopy {
        artifact: aid.to_string(),
        token: s.token.clone(),
        rows,
        code: None,
    };
    s.site_host.send(&id, copy).await?;
    if !ended.is_empty() {
        s.store
            .call(move |st| {
                for a in &ended {
                    st.clax_forget_admission(a)?;
                }
                Ok(())
            })
            .await?;
    }
    Ok(())
}

/// Takes `copy` in on an artifact's own server `s` (see the module docs):
/// its rows imported in order and its code kept, then the live page set
/// brought in step and the server's own room sockets told to check again
/// (`Access` naming the artifact, and `SiteAccess` with whether its site
/// is open to the world, which closes visitors' sockets of a site closed).
///
/// # Errors
/// `invalid` for a code of another artifact than the copy's; the store's.
pub async fn take_in(s: &crate::state::AppState, copy: SiteCopy) -> Result<()> {
    let aid = ArtifactId::parse(&copy.artifact)
        .map_err(|_| CoreError::invalid("clax_rows", "not an artifact ID"))?;
    if copy
        .code
        .as_ref()
        .is_some_and(|c| c.artifact_id != copy.artifact)
    {
        return Err(CoreError::invalid(
            "clax_rows",
            "a site code of another artifact",
        ));
    }
    let id = aid.clone();
    let (live, world) = s
        .store
        .call(move |st| {
            for rows in &copy.rows {
                st.import_clax(rows)?;
            }
            if let Some(code) = &copy.code {
                st.site_code_put(code)?;
            }
            Ok((st.live_page_of(&id)?, st.site_open_to_world(&id)?))
        })
        .await?;
    match live {
        Some(p) => s.live_ids.insert(aid.as_str(), &p.origin),
        None => s.live_ids.remove(aid.as_str()),
    }
    s.events.publish(Event::Access {
        artifact_id: Some(aid.as_str().to_string()),
    });
    s.events.publish(Event::SiteAccess {
        artifact_id: aid.as_str().to_string(),
        world,
    });
    Ok(())
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;

    fn due_of(events: &[Event]) -> Due {
        let mut due = Due::default();
        for e in events {
            SiteSync::hear(e, &mut due);
        }
        due
    }

    #[test]
    fn a_write_to_the_rows_a_site_reads_makes_its_artifact_due() {
        let (tx, _) = tokio::sync::broadcast::channel(1);
        let sync = SiteSync {
            rx: Mutex::new(tx.subscribe()),
            due: Mutex::new(Due::default()),
        };
        let a = "abcdefghjkmn";
        for (method, path) in [
            ("PATCH", format!("/api/artifacts/{a}")),
            ("POST", format!("/api/artifacts/{a}/assets")),
            ("DELETE", format!("/api/artifacts/{a}/assets/x")),
            ("PUT", format!("/api/hosted/artifacts/{a}/link")),
        ] {
            sync.request(method, &path);
            assert_eq!(
                std::mem::take(&mut *sync.lock_due()).artifacts.len(),
                1,
                "{method} {path}"
            );
        }
        for (method, path) in [
            ("GET", format!("/api/artifacts/{a}")),
            ("PUT", format!("/api/artifacts/{a}/docs/notes/1")),
            ("POST", format!("/api/artifacts/{a}/site-code")),
            ("POST", format!("/api/artifacts/{a}/threads")),
            ("POST", "/api/artifacts/not-an-id".to_string()),
        ] {
            sync.request(method, &path);
            assert!(!sync.behind(), "{method} {path}");
        }
    }

    #[test]
    fn what_the_site_reads_makes_its_artifact_due() {
        let a = "abcdefghjkmn".to_string();
        let due = due_of(&[
            Event::Version {
                artifact_id: a.clone(),
                n: 2,
                by_page: false,
                title: None,
                at: None,
            },
            Event::SiteAccess {
                artifact_id: "bcdefghjkmnp".into(),
                world: true,
            },
            Event::Permissions {
                artifact_id: "cdefghjkmnpq".into(),
            },
            Event::Comments {
                artifact_id: "defghjkmnpqr".into(),
                comments: false,
            },
            Event::Access {
                artifact_id: Some("efghjkmnpqrs".into()),
            },
            Event::Tags {
                artifact_id: None,
                carriers: vec!["fghjkmnpqrst".into()],
            },
            Event::ArtifactDeleted {
                artifact_id: "ghjkmnpqrstv".into(),
            },
            Event::Agents { artifacts: vec![a] },
        ]);
        assert!(!due.all);
        assert_eq!(
            due.artifacts.into_iter().collect::<Vec<_>>(),
            [
                "abcdefghjkmn",
                "bcdefghjkmnp",
                "cdefghjkmnpq",
                "defghjkmnpqr",
                "efghjkmnpqrs",
                "fghjkmnpqrst"
            ]
        );
        assert_eq!(
            due.deleted.into_iter().collect::<Vec<_>>(),
            ["ghjkmnpqrstv"]
        );
        assert!(due_of(&[Event::Access { artifact_id: None }]).all);
    }
}
