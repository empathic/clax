//! In-process broadcast of storage changes, fanned out to SSE clients by the server.

use serde::Serialize;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use tokio::sync::broadcast;

use crate::feedback::FeedbackState;

/// Whose reading an [`Event::Access`] at no artifact changed.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AccessOf {
    /// A person's or a guest's (their public ID): removed, their rights
    /// changed, or returned to a plain viewer.
    Person(String),
    /// A browser session's (its cookie's SHA-256): it ended, and the site
    /// sessions made from it with it.
    Browser(String),
}

#[derive(Clone, Debug, Serialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    /// A new version; `by_page` when the page published it through the
    /// `artifact` capability (open views then reload at once instead of
    /// offering a banner). Serialised only when true.
    Version {
        artifact_id: String,
        n: u32,
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        by_page: bool,
        /// The artifact's title after the publish, for `/api/stream` deltas;
        /// never serialised on `/api/events`.
        #[serde(skip)]
        title: Option<String>,
        /// When the version was created, for `/api/stream` deltas; never
        /// serialised on `/api/events`.
        #[serde(skip)]
        at: Option<String>,
    },
    ArtifactDeleted {
        artifact_id: String,
    },
    /// Artifact `artifact_id`'s title, description or icon changed
    /// (`PATCH /api/artifacts/<id>`). It carries none of them, which the
    /// visibility filter may withhold from a reader: clients refetch the
    /// artifact. Its topic and the `gallery` topic carry it; `/api/events`
    /// never does.
    ArtifactMeta {
        artifact_id: String,
    },
    /// Artifact `artifact_id`'s site was opened to the world (`world`) or
    /// made private: its room sockets of visitors close when it closes.
    /// No stream carries it.
    SiteAccess {
        artifact_id: String,
        world: bool,
    },
    /// What artifact `artifact_id`'s site reads changed in a way no other
    /// event says: its metadata, an asset uploaded or deleted, an app
    /// bundle or install recorded, a share added or changed, a live page
    /// re-keyed or merged away by a join. A clax's own server is sent its copy again on it
    /// (`clax_http::site_host::SiteSync`). No stream carries it.
    SiteRows {
        artifact_id: String,
    },
    /// Who may read changed: at artifact `artifact_id` (`Some`: a share
    /// removed, its link changed), or at any artifact (`None`: a person
    /// removed or their rights changed, a browser session ended, and with
    /// it the site sessions made from it). The room sockets of site holders
    /// check again that their holder still reads the artifact. No stream
    /// carries it.
    Access {
        artifact_id: Option<String>,
        /// At no artifact: whose reading changed ([`AccessOf`]); empty
        /// when no site holder's did (an agent's rights alone). Never
        /// serialised: a browser session is named by its cookie's hash.
        #[serde(skip)]
        of: Vec<AccessOf>,
    },
    /// What person `approver`'s agents may read of others' comments changed:
    /// an approval was made or revoked, on artifact `artifact_id` or one of
    /// its threads (`Some`), or everywhere (`None`). It names no author.
    /// No stream carries it: people's own reading is unchanged.
    AgentReading {
        artifact_id: Option<String>,
        /// The person whose agents they are (`None`: the owner); never
        /// serialized.
        #[serde(skip)]
        approver: Option<String>,
    },
    /// A thread was created or changed; `thread` is its full view (upsert).
    Thread {
        artifact_id: String,
        thread: serde_json::Value,
        /// It is a report queue's, which only its queue's routes read:
        /// the artifact's threads do not list it. Never serialized.
        #[serde(skip)]
        report: bool,
    },
    Comment {
        artifact_id: String,
        thread_id: String,
        comment: serde_json::Value,
    },
    ThreadResolved {
        artifact_id: String,
        thread_id: String,
        resolved_by: String,
        resolved_at: String,
    },
    /// A thread and its comments were deleted. `moved` when the thread
    /// moved to another live page instead: sent to the page's topics (not
    /// `site:`) beside `thread_moved`, for clients that know only this
    /// event; never serialised.
    ThreadDeleted {
        artifact_id: String,
        thread_id: String,
        #[serde(skip)]
        moved: bool,
    },
    /// A live page's thread left `artifact_id` for the live page
    /// `to_artifact_id` (a move or a merge); a `thread` event of that page
    /// carries it there.
    ThreadMoved {
        artifact_id: String,
        thread_id: String,
        to_artifact_id: String,
    },
    /// Thread `thread_id`'s delivery state changed for each reader in
    /// `views`, which holds each one's state as it reads it
    /// (`clax_store::Delivery::view`), by recipient key (empty: the owner; a
    /// connected person's public ID); `None` once the thread has no
    /// delivery rows left, for those who read one. Only the `artifact`
    /// stream topic carries it, each view to its reader's streams alone
    /// (spec 2026-10-08 §10, §18); `/api/events` never does.
    FeedbackState {
        artifact_id: String,
        thread_id: String,
        /// Never serialised.
        #[serde(skip)]
        views: Vec<(String, Option<FeedbackState>)>,
    },
    /// The artifact's working list changed; `working` is the whole list
    /// (spec §10 "Working"), never naming a session.
    Working {
        artifact_id: String,
        working: Vec<crate::working::WorkingView>,
    },
    /// The artifact's live drafts changed (spec
    /// 2026-10-11-clax-dev-hosted-design §16.4): `drafts` is the whole list,
    /// each with its revision's token. Only the `working:<id>` stream topic
    /// carries it, and the stream serves people only: no agent receives a
    /// draft. `/api/events` never does.
    Drafts {
        artifact_id: String,
        drafts: Vec<crate::drafts::DraftView>,
    },
    /// The artifact's presence changed; `people` is the whole list (spec §10
    /// "Presence"), never carrying a cookie.
    Presence {
        artifact_id: String,
        people: Vec<crate::presence::PresenceView>,
    },
    /// A joined site changed (spec 2026-10-05-chrome-overlay-design §7.2):
    /// an origin joined it or was split off, or a join re-keyed or merged
    /// away its pages. `site` is its key now,
    /// `origins` its origins (the most recently used first), and `left` the
    /// origins that are no longer of it. The `site:` topics of those
    /// origins and the gallery's (whose cards and Sites list reload on it)
    /// carry it, to this machine's owners only; it names no artifact.
    Site {
        site: String,
        origins: Vec<String>,
        left: Vec<String>,
    },
    /// A `db` document changed; `version` is `None` after a delete. The body
    /// is never carried (SSE needs no token). `private_to` names the viewer
    /// whose private subtree holds `path` (the event goes only to that viewer);
    /// otherwise it goes only to subscribers at `read_level` or above, and to
    /// the viewer named in `self_read` (the path is in their opened `{self}`
    /// subtree) at its level or above.
    Doc {
        artifact_id: String,
        path: String,
        version: Option<u64>,
        #[serde(skip)]
        private_to: Option<String>,
        #[serde(skip)]
        read_level: crate::db::Level,
        #[serde(skip)]
        self_read: Option<(String, crate::db::Level)>,
    },
    /// An agent question changed (spec 2026-10-06-agent-questions-and-inbox
    /// §6.3); `question` is its view for its person. Only the `questions`
    /// stream topic of `recipient` carries it; `/api/events` never does.
    Question {
        question: serde_json::Value,
        /// The person whose agent asked it (`None`: the owner); never
        /// serialised.
        #[serde(skip)]
        recipient: Option<String>,
    },
    /// An inbox item was made, or its read state or its source changed
    /// (spec 2026-10-06-agent-questions-and-inbox §8.2); `item` is its view
    /// and `unread` its recipient's unread count after the change. Only the
    /// `inbox` stream topic of `recipient` carries it; `/api/events` never
    /// does.
    InboxItem {
        item: serde_json::Value,
        unread: u32,
        /// The item's recipient (`None`: the owner); never serialised.
        #[serde(skip)]
        recipient: Option<String>,
    },
    /// Many items' read state changed at once (a transaction that changed
    /// more items than the inbox listener announces one by one): clients
    /// refetch what they show. `ids` is always `None` (serialised `null`,
    /// "refetch"); `read` is always `true`, even after a bulk unread mark;
    /// `unread` is the count after. Only the `inbox` topic carries it.
    InboxRead {
        ids: Option<Vec<String>>,
        read: bool,
        unread: u32,
        /// Whose items changed (`None`: the owner's); never serialised.
        #[serde(skip)]
        recipient: Option<String>,
    },
    /// An approval request was made, joined, decided or withdrawn (spec
    /// 2026-10-08-multi-agent-multi-person §9.2–§9.3): `request` is its
    /// view, never the withheld content. Only the `inbox` stream topic of
    /// its approver carries it; `/api/events` never does.
    ApprovalRequest {
        request: serde_json::Value,
        /// The approver (`None`: the owner); never serialised.
        #[serde(skip)]
        recipient: Option<String>,
        /// Its agent asked (`cause: ask`), so its change shows in the
        /// agent's state everyone may read (§13); never serialised.
        #[serde(skip)]
        public: bool,
    },
    /// People, invites or grants changed (spec 2026-10-08-multi-agent-
    /// multi-person §6.2–§6.4): `change` names what (`what`) with the
    /// invite's or grant's view, never a code or token. Only the owner-only
    /// `people` stream topic carries it; `/api/events` never does.
    People {
        change: serde_json::Value,
    },
    /// A browser confirmation was asked for or answered (a decision made
    /// with the daemon token while an agent session is live, which waits
    /// for a click in the owner's browser): `confirmation` is its view.
    /// Only the owner's `inbox` stream topic carries it; `/api/events`
    /// never does.
    Confirmation {
        confirmation: serde_json::Value,
    },
    /// An agent session started, ended or was renamed (spec 2026-10-08-
    /// multi-agent-multi-person §13): clients refetch `GET /api/agents`.
    /// It names no agent. Only the `agents` stream topic carries it (with
    /// the roster's other changes: working records, questions and approval
    /// requests), and artifact topics, whose Send menus follow live agents;
    /// `/api/events` never does.
    Agents {
        /// The artifacts the agent watched; never serialised.
        #[serde(skip)]
        artifacts: Vec<String>,
    },
    /// A committed write changed job `id` of `client`, whichever path made it (a
    /// job route, a question's close, a delete that cancels it): its
    /// `state`, `step` and `rev` after it. Only the owner-only `jobs`
    /// stream topic carries it; `/api/events` never does.
    Job {
        id: String,
        client: String,
        state: String,
        step: Option<String>,
        rev: i64,
    },
    /// `client`'s queue owner claimed it (`held`) or released it (spec
    /// §7.5). Only the `jobs` stream topic carries it; `/api/events` never
    /// does.
    JobsOwner {
        client: String,
        held: bool,
    },
    /// The artifact's Comments switch changed (spec
    /// 2026-10-21-app-push-pull D4a): `comments` is the switch after it, so
    /// open views turn their Comment button and composer on or off. Only
    /// the artifact's stream topic carries it; `/api/events` never does.
    Comments {
        artifact_id: String,
        comments: bool,
    },
    /// The artifact's approved declaration changed: an approval or a
    /// withdrawal (`PUT` or `DELETE /api/artifacts/<id>/capability-approval`),
    /// so open views refetch the artifact and its declaration in force. The
    /// artifact's stream topic and `/api/events` carry it.
    Permissions {
        artifact_id: String,
    },
    /// Report `report_id` of queue `queue_id` changed: filed, claimed,
    /// released, given a fix or a verdict, reopened, resolved or commented
    /// on; `state` is its state after (`crate::queue::State`). It carries
    /// IDs and the state alone: views refetch the report. Only the
    /// `queue:<queue_id>` stream topic carries it, to the streams of the
    /// queue's members at the change (`members`, by recipient key: empty
    /// for the owner, a connected person's public ID); `/api/events` never
    /// does.
    Report {
        queue_id: String,
        report_id: String,
        state: crate::queue::State,
        /// The recipient keys of the queue's members; never serialised.
        #[serde(skip)]
        members: Vec<String>,
    },
    /// Tags changed (`crate::tags`): the tags artifact `artifact_id` carries
    /// (`Some`), or the list itself (`None`: a tag made, renamed,
    /// recoloured or deleted, which every artifact carrying it shows).
    /// Clients refetch: `GET /api/tags`, and the gallery's artifacts or
    /// the one artifact. The `gallery` topic carries it, and the topic of
    /// the artifact it names or of each of `carriers`, there naming that
    /// artifact; `/api/events` never does.
    Tags {
        artifact_id: Option<String>,
        /// A list change's artifacts that carry (or carried) the tag; never
        /// serialised.
        #[serde(skip)]
        carriers: Vec<String>,
    },
}

impl Event {
    pub fn artifact_id(&self) -> &str {
        match self {
            Event::Version { artifact_id, .. }
            | Event::ArtifactDeleted { artifact_id }
            | Event::ArtifactMeta { artifact_id }
            | Event::SiteAccess { artifact_id, .. }
            | Event::SiteRows { artifact_id }
            | Event::Thread { artifact_id, .. }
            | Event::Comment { artifact_id, .. }
            | Event::ThreadResolved { artifact_id, .. }
            | Event::ThreadDeleted { artifact_id, .. }
            | Event::ThreadMoved { artifact_id, .. }
            | Event::FeedbackState { artifact_id, .. }
            | Event::Working { artifact_id, .. }
            | Event::Drafts { artifact_id, .. }
            | Event::Presence { artifact_id, .. }
            | Event::Comments { artifact_id, .. }
            | Event::Permissions { artifact_id }
            | Event::Doc { artifact_id, .. } => artifact_id,
            Event::Site { .. } => "",
            // Owner-only; it belongs to no artifact's routing.
            Event::Question { .. }
            | Event::InboxItem { .. }
            | Event::InboxRead { .. }
            | Event::ApprovalRequest { .. }
            | Event::People { .. }
            | Event::Confirmation { .. }
            | Event::Agents { .. }
            | Event::Job { .. }
            | Event::JobsOwner { .. } => "",
            // A report's artifact is its queue maker's: the event goes to
            // the queue's topic alone.
            Event::Report { .. } => "",
            // A change to the list itself belongs to no artifact.
            Event::Tags { artifact_id, .. } => artifact_id.as_deref().unwrap_or(""),
            // A change at every artifact belongs to none.
            Event::Access { artifact_id, .. } | Event::AgentReading { artifact_id, .. } => {
                artifact_id.as_deref().unwrap_or("")
            }
        }
    }

    /// The SSE event name, equal to the serialised `type`.
    pub fn name(&self) -> &'static str {
        match self {
            Event::Version { .. } => "version",
            Event::ArtifactDeleted { .. } => "artifact_deleted",
            Event::ArtifactMeta { .. } => "artifact_meta",
            Event::SiteAccess { .. } => "site_access",
            Event::SiteRows { .. } => "site_rows",
            Event::Access { .. } => "access",
            Event::AgentReading { .. } => "agent_reading",
            Event::Thread { .. } => "thread",
            Event::Comment { .. } => "comment",
            Event::ThreadResolved { .. } => "thread_resolved",
            Event::ThreadDeleted { .. } => "thread_deleted",
            Event::ThreadMoved { .. } => "thread_moved",
            Event::FeedbackState { .. } => "feedback_state",
            Event::Working { .. } => "working",
            Event::Drafts { .. } => "drafts",
            Event::Presence { .. } => "presence",
            Event::Doc { .. } => "doc",
            Event::Site { .. } => "site",
            Event::Question { .. } => "question",
            Event::InboxItem { .. } => "inbox_item",
            Event::InboxRead { .. } => "inbox_read",
            Event::ApprovalRequest { .. } => "approval_request",
            Event::People { .. } => "people",
            Event::Confirmation { .. } => "confirmation",
            Event::Agents { .. } => "agents",
            Event::Job { .. } => "job",
            Event::JobsOwner { .. } => "jobs_owner",
            Event::Report { .. } => "report",
            Event::Comments { .. } => "comments",
            Event::Permissions { .. } => "permissions",
            Event::Tags { .. } => "tags",
        }
    }
}

/// Events a subscriber may fall behind by before it lags and older events are
/// dropped; also how many recent events the bus keeps for resuming streams.
pub const EVENT_BUS_CAPACITY: usize = 256;

/// A function every published event is handed to, synchronously, before the
/// broadcast (see [`EventBus::set_tap`]).
pub type Tap = Arc<dyn Fn(&Event) + Send + Sync>;

/// A bus's taps by name, in the order they were set.
type Taps = Vec<(&'static str, Tap)>;

/// An event with its place on the bus: `id` grows by one per event published
/// on this bus, starting at 1.
#[derive(Clone, Debug)]
pub struct Stamped {
    pub id: u64,
    pub event: Event,
}

/// What a subscriber resuming after event `after` gets: the retained events
/// published since then (`replay`, oldest first) and a receiver for the ones
/// after those. `resumed` is false when `after` is not a point this bus can
/// resume from (it is older than every retained event, or ahead of the bus),
/// and `replay` is then empty.
pub struct Resume {
    /// The ID of the latest event published when the receiver subscribed.
    pub last: u64,
    pub replay: Vec<Stamped>,
    pub rx: broadcast::Receiver<Stamped>,
    pub resumed: bool,
}

struct Ring {
    /// The ID of the latest event published; 0 before the first.
    last: u64,
    /// The latest `EVENT_BUS_CAPACITY` events, oldest first.
    recent: VecDeque<Stamped>,
}

/// The daemon's event bus. Each bus has a random `epoch`, so a resume point
/// taken from another bus (another daemon run) is never mistaken for one of
/// its own.
#[derive(Clone)]
pub struct EventBus {
    tx: broadcast::Sender<Stamped>,
    ring: Arc<Mutex<Ring>>,
    epoch: Arc<str>,
    taps: Arc<std::sync::RwLock<Arc<Taps>>>,
}

impl EventBus {
    pub fn new() -> Self {
        EventBus {
            tx: broadcast::channel(EVENT_BUS_CAPACITY).0,
            ring: Arc::new(Mutex::new(Ring {
                last: 0,
                recent: VecDeque::with_capacity(EVENT_BUS_CAPACITY),
            })),
            epoch: format!("{:016x}", rand::random::<u64>()).into(),
            taps: Default::default(),
        }
    }

    /// This bus's epoch: 16 lowercase hex digits.
    pub fn epoch(&self) -> &str {
        &self.epoch
    }

    fn ring(&self) -> std::sync::MutexGuard<'_, Ring> {
        // The ring is only ever left consistent: a poisoned lock still holds it.
        self.ring.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn publish(&self, event: Event) {
        // Held by its own count, so a tap may publish or set another.
        let taps = self.taps.read().unwrap_or_else(|e| e.into_inner()).clone();
        for (_, tap) in taps.iter() {
            tap(&event);
        }
        let mut ring = self.ring();
        ring.last += 1;
        let stamped = Stamped {
            id: ring.last,
            event,
        };
        if ring.recent.len() == EVENT_BUS_CAPACITY {
            ring.recent.pop_front();
        }
        ring.recent.push_back(stamped.clone());
        // Sent under the lock, so a `resume` sees each event either in its
        // replay or on its receiver, never both and never neither.
        let _ = self.tx.send(stamped);
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Stamped> {
        self.tx.subscribe()
    }

    /// The ID of the latest event published (0 before the first).
    pub fn last_id(&self) -> u64 {
        self.ring().last
    }

    /// Subscribes from just after event `after` (see [`Resume`]); `None`
    /// subscribes from now, with `resumed` false.
    pub fn resume(&self, after: Option<u64>) -> Resume {
        let ring = self.ring();
        let rx = self.tx.subscribe();
        let Some(after) = after else {
            return Resume {
                last: ring.last,
                replay: Vec::new(),
                rx,
                resumed: false,
            };
        };
        let oldest = ring.recent.front().map_or(ring.last + 1, |s| s.id);
        if after > ring.last || after + 1 < oldest {
            return Resume {
                last: ring.last,
                replay: Vec::new(),
                rx,
                resumed: false,
            };
        }
        Resume {
            last: ring.last,
            replay: ring
                .recent
                .iter()
                .filter(|s| s.id > after)
                .cloned()
                .collect(),
            rx,
            resumed: true,
        }
    }

    /// Hands every event published from now on, on this bus and its clones,
    /// to `tap` on the publishing thread, before it is numbered and
    /// broadcast, after the taps set before it. The tap must not block. A
    /// bus has at most one tap of each `name`: returns `false`, leaving the
    /// first in place, when one is already set.
    pub fn set_tap(&self, name: &'static str, tap: Tap) -> bool {
        let mut taps = self.taps.write().unwrap_or_else(|e| e.into_inner());
        if taps.iter().any(|(n, _)| *n == name) {
            return false;
        }
        Arc::make_mut(&mut taps).push((name, tap));
        true
    }
}

impl Default for EventBus {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;
    use crate::feedback::{FeedbackPhase, Tier};

    #[tokio::test]
    async fn subscribers_receive_published_events_as_json() {
        let bus = EventBus::new();
        let mut rx = bus.subscribe();
        bus.publish(Event::Version {
            artifact_id: "7q3k9mzx2b4t".into(),
            n: 2,
            by_page: false,
            title: Some("T".into()),
            at: None,
        });
        let ev = rx.recv().await.unwrap();
        assert_eq!(ev.id, 1);
        let ev = ev.event;
        assert_eq!(ev.artifact_id(), "7q3k9mzx2b4t");
        assert_eq!(
            serde_json::to_value(&ev).unwrap(),
            serde_json::json!({"type": "version", "artifact_id": "7q3k9mzx2b4t", "n": 2})
        );
    }

    #[test]
    fn each_tap_sees_each_event_before_subscribers_and_is_set_once() {
        let bus = EventBus::new();
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let tap = |name: &'static str| -> Tap {
            let seen = seen.clone();
            Arc::new(move |e: &Event| {
                seen.lock()
                    .unwrap()
                    .push((name, e.artifact_id().to_string()))
            })
        };
        assert!(bus.clone().set_tap("one", tap("one")));
        assert!(!bus.set_tap("one", tap("again")));
        assert!(bus.set_tap("two", tap("two")));
        bus.publish(Event::ArtifactDeleted {
            artifact_id: "a".into(),
        });
        assert_eq!(
            *seen.lock().unwrap(),
            [("one", "a".to_string()), ("two", "a".to_string())]
        );
    }

    #[test]
    fn names_match_the_serialised_type() {
        let s = crate::feedback::FeedbackState {
            thread_id: "t".into(),
            state: FeedbackPhase::Sent,
            tier: Some(Tier::Wait),
            since: "s".into(),
            resends: 0,
            exhausted: false,
            approver: None,
            mine: false,
            no_access: false,
        };
        for ev in [
            Event::Thread {
                artifact_id: "a".into(),
                thread: serde_json::json!({}),
                report: false,
            },
            Event::Comment {
                artifact_id: "a".into(),
                thread_id: "t".into(),
                comment: serde_json::json!({}),
            },
            Event::ThreadResolved {
                artifact_id: "a".into(),
                thread_id: "t".into(),
                resolved_by: "viewer:x".into(),
                resolved_at: "r".into(),
            },
            Event::ThreadDeleted {
                artifact_id: "a".into(),
                thread_id: "t".into(),
                moved: false,
            },
            Event::FeedbackState {
                artifact_id: "a".into(),
                thread_id: "t".into(),
                views: vec![(String::new(), Some(s))],
            },
            Event::Working {
                artifact_id: "a".into(),
                working: vec![],
            },
            Event::Drafts {
                artifact_id: "a".into(),
                drafts: vec![],
            },
            Event::Presence {
                artifact_id: "a".into(),
                people: vec![],
            },
            Event::Doc {
                artifact_id: "a".into(),
                path: "t/1".into(),
                version: Some(1),
                private_to: Some("u_x".into()),
                read_level: crate::db::Level::View,
                self_read: None,
            },
            Event::Question {
                question: serde_json::json!({"id": "q"}),
                recipient: None,
            },
            Event::InboxItem {
                item: serde_json::json!({"id": "i"}),
                unread: 1,
                recipient: None,
            },
            Event::InboxRead {
                ids: None,
                read: true,
                unread: 0,
                recipient: None,
            },
            Event::ApprovalRequest {
                request: serde_json::json!({"id": "r"}),
                recipient: None,
                public: false,
            },
            Event::People {
                change: serde_json::json!({"what": "grant_requested"}),
            },
            Event::Confirmation {
                confirmation: serde_json::json!({"id": "cf_x"}),
            },
            Event::Tags {
                artifact_id: None,
                carriers: vec![],
            },
            Event::Comments {
                artifact_id: "a".into(),
                comments: false,
            },
            Event::Permissions {
                artifact_id: "a".into(),
            },
            Event::ArtifactMeta {
                artifact_id: "a".into(),
            },
            Event::AgentReading {
                artifact_id: None,
                approver: None,
            },
        ] {
            assert_eq!(serde_json::to_value(&ev).unwrap()["type"], ev.name());
        }
    }

    #[test]
    fn doc_events_never_serialise_their_private_owner() {
        let ev = Event::Doc {
            artifact_id: "a".into(),
            path: "data/users/u_x/p".into(),
            version: None,
            private_to: Some("u_x".into()),
            read_level: crate::db::Level::Admin,
            self_read: Some(("u_x".into(), crate::db::Level::View)),
        };
        assert_eq!(
            serde_json::to_value(&ev).unwrap(),
            serde_json::json!({"type": "doc", "artifact_id": "a", "path": "data/users/u_x/p", "version": null})
        );
    }

    #[test]
    fn publish_without_subscribers_does_not_panic() {
        EventBus::new().publish(Event::ArtifactDeleted {
            artifact_id: "x".into(),
        });
    }

    fn deleted(n: u32) -> Event {
        Event::ArtifactDeleted {
            artifact_id: format!("a{n}"),
        }
    }

    #[tokio::test]
    async fn resume_replays_what_was_missed_then_continues_live() {
        let bus = EventBus::new();
        for n in 1..=3 {
            bus.publish(deleted(n));
        }
        assert_eq!(bus.last_id(), 3);
        let mut r = bus.resume(Some(1));
        assert!(r.resumed);
        assert_eq!(r.replay.iter().map(|s| s.id).collect::<Vec<_>>(), [2, 3]);
        bus.publish(deleted(4));
        assert_eq!(r.rx.recv().await.unwrap().id, 4);
        // Caught up: nothing to replay.
        let up = bus.resume(Some(4));
        assert!(up.resumed && up.replay.is_empty());
        assert!(!bus.resume(None).resumed);
    }

    #[test]
    fn resume_refuses_points_it_no_longer_holds_or_never_had() {
        let bus = EventBus::new();
        for n in 0..(EVENT_BUS_CAPACITY as u32 + 10) {
            bus.publish(deleted(n));
        }
        // The oldest retained event is 11: resuming after 10 is complete, after 9 is not.
        assert!(bus.resume(Some(10)).resumed);
        assert_eq!(bus.resume(Some(10)).replay.len(), EVENT_BUS_CAPACITY);
        let gap = bus.resume(Some(9));
        assert!(!gap.resumed && gap.replay.is_empty());
        assert!(!bus.resume(Some(bus.last_id() + 1)).resumed);
        assert_eq!(bus.epoch().len(), 16);
        assert_ne!(bus.epoch(), EventBus::new().epoch());
    }
}
