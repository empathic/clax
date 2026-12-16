//! What a clax's own server (each artifact's object serving its site,
//! [`crate::site_host`]) tells or hands the instance, and what the
//! instance does with it. The instance stays the system of record; the
//! clax's server serves its site from a copy of its rows, and three things
//! cross back:
//!
//! - **Documents changed** ([`DocsChanged`]): after a site request whose
//!   page changed its artifact's documents, before its answer leaves, the
//!   clax's server sends the changes it heard on its own bus
//!   ([`DocsHeard`]): each one's path, version and who may hear of it
//!   ([`clax_store::docs::DocChange`]), never a document's content. The
//!   instance ([`docs_changed`]) publishes each as `Event::Doc` of that
//!   artifact on its own bus, so the shell and other views hear of it, and
//!   makes up its history's copies of the audit records the artifact's
//!   own store kept of those changes
//!   ([`crate::app_data_host::AppDataHost::catch_up_audit`]): the clax's
//!   server keeps none of its own
//!   ([`crate::app_data_host::MovingAppData::without_audit`]).
//! - **Page views** ([`crate::analytics::ViewBatch`]): counted in the
//!   clax's server, handed to the instance in batches from its alarm, each
//!   batch named so the instance adds it once however often it is sent
//!   ([`crate::analytics::take_views`]).
//! - **Site requests it cannot answer** ([`InstanceLink`]): an asset
//!   uploaded or deleted by a page, whose quota and record are the
//!   instance's, an agent's draft revision, which only the instance
//!   holds in memory, and the page runtime's read of its artifact
//!   (`/_clax/api/artifact`), whose answer reads rows a copy does not carry
//!   (its threads' participants and attention, its versions' agents, a
//!   fork's source and count, a maker's card, a join's fields) ([`handed`]). The clax's server decides who calls
//!   (its site's access check) and hands the request over with that
//!   caller ([`WireSiteCaller`]); the instance serves it as its own site
//!   host would for that caller (`HandedCaller`, checked again there).
//!   These are the only site requests that reach the instance per request;
//!   the rest are the clax's alone.
//!
//! What is sent and fails is kept ([`ClaxOutbox`]) and sent again from the
//! clax's alarm; a failure never fails the page's own request.
//!
//! # Trust
//!
//! Only objects of the same deployment reach these calls (the Worker
//! refuses its internal hosts from outside). Each call names one artifact,
//! the one the clax's server holds, and nothing it carries reaches past
//! that artifact: a document change carries no artifact of its own and is
//! published as the call's; a view batch's sums are recorded as the call's
//! artifact's; a handed request is served on the call's artifact's site
//! host alone (one naming another's site is refused), as a caller who
//! reads that artifact now by the instance's own rows (a holder who does
//! not, or a visitor of a site closed to the world, is refused). What a
//! clax's server says can change, at most, its own artifact's documents'
//! notifications, view counts and assets, as its site's callers could.

use crate::site_access::SiteCaller;
use clax_core::{ArtifactId, Event, Result};
use clax_store::docs::DocChange;
use clax_store::site_sessions::Holder;
use serde::{Deserialize, Serialize};
use std::sync::Mutex;

/// A clax's server's message that its page changed its artifact's
/// documents (see the module docs).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DocsChanged {
    pub changes: Vec<DocChange>,
}

/// What a clax's server has to send the instance and has not yet: the
/// document changes and the view batches of its artifact. It survives a
/// failed send, and the host keeps it across a restart.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ClaxOutbox {
    #[serde(default)]
    pub docs: Vec<DocChange>,
    #[serde(default)]
    pub views: Vec<crate::analytics::ViewBatch>,
}

impl ClaxOutbox {
    /// Whether nothing waits.
    pub fn is_empty(&self) -> bool {
        self.docs.is_empty() && self.views.is_empty()
    }
}

/// The document changes of one artifact a clax's server publishes on its
/// own bus, heard from when it is made (see the module docs).
pub struct DocsHeard {
    aid: String,
    rx: Mutex<tokio::sync::broadcast::Receiver<clax_core::events::Stamped>>,
}

impl DocsHeard {
    /// Hears `events` from now for artifact `aid`'s document changes.
    pub fn new(events: &clax_core::EventBus, aid: &str) -> DocsHeard {
        DocsHeard {
            aid: aid.to_string(),
            rx: Mutex::new(events.subscribe()),
        }
    }

    /// The changes of the artifact's documents heard since the last take,
    /// in order; every other event is passed over. A receiver that fell
    /// behind loses what it missed (it is logged).
    pub fn take(&self) -> Vec<DocChange> {
        use tokio::sync::broadcast::error::TryRecvError;
        let mut rx = self.rx.lock().unwrap_or_else(|e| e.into_inner());
        let mut out = Vec::new();
        loop {
            match rx.try_recv() {
                Ok(s) => {
                    if let Event::Doc {
                        artifact_id,
                        path,
                        version,
                        private_to,
                        read_level,
                        self_read,
                    } = s.event
                        && artifact_id == self.aid
                    {
                        out.push(DocChange {
                            path,
                            version,
                            private_to,
                            read_level,
                            self_read,
                        });
                    }
                }
                Err(TryRecvError::Lagged(n)) => {
                    tracing::warn!(
                        artifact = self.aid.as_str(),
                        missed = n,
                        "a clax's server fell behind its own events: document changes are not told"
                    );
                }
                Err(TryRecvError::Empty | TryRecvError::Closed) => return out,
            }
        }
    }
}

/// The instance's half of [`DocsChanged`]: publishes each change as
/// `Event::Doc` of artifact `aid` on `s`'s bus, then makes up the
/// instance's copies of the audit records `aid`'s own store kept
/// ([`crate::app_data_host::AppDataHost::catch_up_audit`]). Acts on `aid`
/// alone (see the module docs' Trust).
///
/// # Errors
/// The app data host's, after every change was published.
pub async fn docs_changed(
    s: &crate::state::AppState,
    aid: &ArtifactId,
    changes: Vec<DocChange>,
) -> Result<()> {
    for c in changes {
        s.events.publish(Event::Doc {
            artifact_id: aid.as_str().to_string(),
            path: c.path,
            version: c.version,
            private_to: c.private_to,
            read_level: c.read_level,
            self_read: c.self_read,
        });
    }
    s.app_data.catch_up_audit(aid).await
}

/// A site caller as it crosses to the instance: `kind` `owner`, `person`,
/// `guest`, `link` or `visitor`, and `id` the person's or guest's public
/// ID or the visitor's ID.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WireSiteCaller {
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
}

impl From<&SiteCaller> for WireSiteCaller {
    fn from(c: &SiteCaller) -> Self {
        let (kind, id) = match c {
            SiteCaller::Holder(Holder::Owner) => ("owner", None),
            SiteCaller::Holder(Holder::Person(p)) => ("person", Some(p.clone())),
            SiteCaller::Holder(Holder::Guest(p)) => ("guest", Some(p.clone())),
            SiteCaller::Holder(Holder::Link) => ("link", None),
            SiteCaller::Visitor(v) => ("visitor", Some(v.clone())),
        };
        WireSiteCaller {
            kind: kind.to_string(),
            id,
        }
    }
}

impl WireSiteCaller {
    /// The caller it names; `None` for a kind it does not know or an ID
    /// missing where one is needed.
    pub fn caller(&self) -> Option<SiteCaller> {
        Some(match (self.kind.as_str(), self.id.clone()) {
            ("owner", None) => SiteCaller::Holder(Holder::Owner),
            ("person", Some(p)) => SiteCaller::Holder(Holder::Person(p)),
            ("guest", Some(p)) => SiteCaller::Holder(Holder::Guest(p)),
            ("link", None) => SiteCaller::Holder(Holder::Link),
            ("visitor", Some(v)) => SiteCaller::Visitor(v),
            _ => return None,
        })
    }
}

/// Whether a site request of `method` for `path` is one a clax's server
/// hands the instance (see the module docs): `POST /_clax/api/assets`,
/// `DELETE /_clax/api/assets/<asset ID>`, `GET` or `HEAD` of
/// `/_clax/api/artifact`, and `GET` or `HEAD` of a draft's file,
/// `/_clax/draft/<agent>/<token>/…` (its root without the slash is a
/// redirect the clax answers).
pub fn handed(method: &str, path: &str) -> bool {
    match method {
        "POST" => path == "/_clax/api/assets",
        "DELETE" => path
            .strip_prefix("/_clax/api/assets/")
            .is_some_and(|id| !id.is_empty() && !id.contains('/')),
        "GET" | "HEAD" if path == "/_clax/api/artifact" => true,
        "GET" | "HEAD" => path.strip_prefix("/_clax/draft/").is_some_and(|rest| {
            let mut segs = rest.splitn(3, '/');
            matches!(
                (segs.next(), segs.next(), segs.next()),
                (Some(a), Some(t), Some(_)) if !a.is_empty() && !t.is_empty()
            )
        }),
        _ => false,
    }
}

/// A clax's server's way to the instance: it hands over the site requests
/// it cannot answer ([`handed`]), with the caller its site's access check
/// found, and answers with the instance's answer.
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
pub trait InstanceLink: Send + Sync {
    /// Hands `req`, a site request of artifact `aid`'s site host that
    /// `caller` was let in for, to the instance: its answer.
    async fn hand(
        &self,
        aid: &ArtifactId,
        caller: &SiteCaller,
        req: axum::http::Request<axum::body::Body>,
    ) -> axum::http::Response<axum::body::Body>;

    /// Whether the hosted browser session whose cookie's SHA-256 is
    /// `session` is live and still reads artifact `aid`, as the instance
    /// answers ([`session_reads`]): what an app host's room socket the
    /// instance decided is checked again by on a clax's server, which holds
    /// no hosted session. `false` when the instance did not answer.
    async fn session_reads(&self, session: &str, aid: &str) -> bool;
}

/// What the instance answers [`InstanceLink::session_reads`] from its own
/// store `st`.
///
/// # Errors
/// The store's.
pub fn session_reads(st: &clax_store::Store, session: &str, aid: &str) -> clax_core::Result<bool> {
    match st.browser_session_of_hash(session)? {
        Some(sv) => crate::hosted::session_reads(st, &sv, aid),
        None => Ok(false),
    }
}

/// Request extension: the caller a clax's server decided for a site
/// request it handed over ([`InstanceLink`]). The site's access check
/// takes it in place of the request's cookies, once it finds the caller
/// still reads the artifact (`crate::site_access::site_access_layer`). It
/// is only ever inserted in process: no header makes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HandedCaller(pub SiteCaller);

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;
    use clax_core::db::Level;

    #[test]
    fn only_asset_writes_draft_files_and_the_artifact_are_handed() {
        for (m, p) in [
            ("GET", "/_clax/api/artifact"),
            ("HEAD", "/_clax/api/artifact"),
            ("POST", "/_clax/api/assets"),
            ("DELETE", "/_clax/api/assets/01J0000000000000000000000A"),
            ("GET", "/_clax/draft/a_x/tok/"),
            ("GET", "/_clax/draft/a_x/tok/style.css"),
            ("HEAD", "/_clax/draft/a_x/tok/index.html"),
        ] {
            assert!(handed(m, p), "{m} {p}");
        }
        for (m, p) in [
            ("GET", "/_clax/api/assets"),
            ("PUT", "/_clax/api/assets"),
            ("DELETE", "/_clax/api/assets/"),
            ("DELETE", "/_clax/api/assets/a/b"),
            ("PUT", "/_clax/api/docs/notes/1"),
            ("POST", "/_clax/api/analytics"),
            ("GET", "/_clax/api/whoami"),
            ("GET", "/_clax/api/artifact/x"),
            ("POST", "/_clax/api/artifact"),
            ("GET", "/_clax/draft/a_x/tok"),
            ("GET", "/_clax/draft//tok/"),
            ("POST", "/_clax/draft/a_x/tok/"),
            ("GET", "/"),
        ] {
            assert!(!handed(m, p), "{m} {p}");
        }
    }

    #[test]
    fn a_caller_crosses_as_itself() {
        for c in [
            SiteCaller::Holder(Holder::Owner),
            SiteCaller::Holder(Holder::Person("u_a".into())),
            SiteCaller::Holder(Holder::Guest("u_g".into())),
            SiteCaller::Holder(Holder::Link),
            SiteCaller::Visitor("v1".into()),
        ] {
            let wire: WireSiteCaller =
                serde_json::from_str(&serde_json::to_string(&WireSiteCaller::from(&c)).unwrap())
                    .unwrap();
            assert_eq!(wire.caller(), Some(c));
        }
        for (kind, id) in [("owner", Some("x")), ("person", None), ("admin", None)] {
            let w = WireSiteCaller {
                kind: kind.into(),
                id: id.map(String::from),
            };
            assert_eq!(w.caller(), None, "{kind}");
        }
    }

    #[test]
    fn a_clax_hears_its_own_artifacts_document_changes_alone() {
        let bus = clax_core::EventBus::new();
        let heard = DocsHeard::new(&bus, "abcdefghjkmn");
        let doc = |aid: &str, path: &str| Event::Doc {
            artifact_id: aid.into(),
            path: path.into(),
            version: Some(2),
            private_to: Some("u_x".into()),
            read_level: Level::Interact,
            self_read: None,
        };
        bus.publish(doc("abcdefghjkmn", "notes/1"));
        bus.publish(doc("bcdefghjkmnp", "notes/2"));
        bus.publish(Event::SiteRows {
            artifact_id: "abcdefghjkmn".into(),
        });
        bus.publish(doc("abcdefghjkmn", "notes/3"));
        let got = heard.take();
        assert_eq!(
            got.iter().map(|c| c.path.as_str()).collect::<Vec<_>>(),
            ["notes/1", "notes/3"]
        );
        assert_eq!(got[0].private_to.as_deref(), Some("u_x"));
        assert_eq!(got[0].read_level, Level::Interact);
        assert!(heard.take().is_empty(), "each once");
    }
}
