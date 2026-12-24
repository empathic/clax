//! Who learns of a committed event without polling for it.
//!
//! Every committed change is published on the [`EventBus`]. A subscriber
//! here has three things to manage, and no others:
//!
//! 1. **One subscription** ([`Subscribers::subscribe`]): its kind, its
//!    person, which artifacts it may hear of, and its wake. It is kept
//!    between two polls of the same subscriber, so an event published while
//!    none is waiting is still there for the next
//!    ([`Subscribers::unsubscribe`] ends it).
//! 2. **One visibility decision** ([`learns`]): what a subscriber may learn
//!    of an event ([`Learns`]). It is the only place that decides it, for
//!    every kind of subscriber and of event; whatever it does not name, a
//!    subscriber does not learn.
//! 3. **One wake**: the `Notify` it subscribed with. A wake says only that
//!    [`Subscribers::take`] may have something: the subscriber registers
//!    for it before it takes, and waits after.
//!
//! What is taken names artifacts, never what happened there. A subscriber
//! reads that where it always did, with its own rights. Several events on
//! one artifact between two takes are one entry, so a slow subscriber
//! holds at most an ID per artifact it may hear of, and never falls behind.
//!
//! The decision is made on the publishing thread, in the event's own
//! order ([`EventBus::set_tap`]), and no task is spawned: it works the same
//! in a daemon and in a Durable Object, whose requests share one server.
//!
//! The subscribers today are feedback long-polls that mirror artifacts
//! ([`Kind::Mirror`]). The other deliveries (the stream hub, the feedback
//! rows' wake, `codex queue`, question polls) do not subscribe here.

use clax_core::{Event, EventBus};
use clax_store::Store;
use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex, MutexGuard};
use tokio::sync::Notify;

/// What a subscriber is, which with the event decides what it learns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// An agent's session. A comment stays between people unless it is
    /// sent to an agent, and one that is reaches it as a delivery of its
    /// own (`clax_store::feedback`), so it learns nothing of an event.
    Agent,
    /// Another Clax's sync, which keeps a copy of the threads of the
    /// artifacts it watches and reads them all with the same credentials.
    Mirror,
}

/// What a subscriber may learn of an event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Learns {
    /// The event itself. No kind does yet; a take names the artifact all
    /// the same, until the first that does needs more.
    Everything,
    /// That something changed at its artifact: the ID, and nothing of what
    /// changed, who changed it or when.
    Notice,
    /// Nothing, not even that there was an event.
    Nothing,
}

/// What a subscriber of `kind`, acting for `person` (`None`: the owner),
/// may learn of `ev`. `reads` says whether it may read the threads of the
/// artifact the event names (of any, when it names none); it is asked only
/// of an event the kind learns of.
///
/// A thread's every change publishes `thread` or `thread_deleted`; the
/// `comment`, `thread_resolved` and `thread_moved` published beside them
/// are not learned of, so one change is one notice.
pub fn learns(
    kind: Kind,
    person: Option<&str>,
    reads: impl FnOnce() -> bool,
    ev: &Event,
) -> Learns {
    let learns = match (kind, ev) {
        // A report is its queue's: no artifact's threads list it.
        (Kind::Mirror, Event::Thread { report: true, .. }) => Learns::Nothing,
        (Kind::Mirror, Event::Thread { .. } | Event::ThreadDeleted { .. }) => Learns::Notice,
        (Kind::Mirror, Event::AgentReading { approver, .. }) if approver.as_deref() == person => {
            Learns::Notice
        }
        (Kind::Mirror | Kind::Agent, _) => Learns::Nothing,
    };
    if learns != Learns::Nothing && !reads() {
        return Learns::Nothing;
    }
    learns
}

/// The artifacts a subscriber asked to hear of and may read the threads of
/// now: that artifact when it is one of them (`Some`), or all of them.
pub type Reads = Arc<dyn Fn(&Store, Option<&str>) -> Vec<String> + Send + Sync>;

/// A subscription ([`Subscribers::subscribe`]).
#[derive(Clone)]
pub struct Subscription {
    pub kind: Kind,
    /// Whom it acts for; `None`: the owner.
    pub person: Option<String>,
    pub reads: Reads,
    pub wake: Arc<Notify>,
}

struct Entry {
    sub: Subscription,
    /// The artifacts it has a notice of and has not taken.
    heard: BTreeSet<String>,
}

/// The bus's subscribers, by an ID of the host's choosing (a session's).
#[derive(Default)]
pub struct Subscribers {
    entries: Mutex<HashMap<String, Entry>>,
}

impl Subscribers {
    /// Hears every event published on `bus` from now on. What a subscriber
    /// reads is asked of `store`.
    pub fn listen(self: &Arc<Self>, bus: &EventBus, store: &Arc<Store>) {
        let (subs, store) = (self.clone(), store.clone());
        if !bus.set_tap("subscribers", Arc::new(move |e| subs.dispatch(&store, e))) {
            tracing::warn!("the event bus already feeds subscribers");
        }
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<String, Entry>> {
        self.entries.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Subscribes `id`, or replaces its subscription, keeping what it has
    /// not taken.
    pub fn subscribe(&self, id: &str, sub: Subscription) {
        let mut entries = self.lock();
        match entries.get_mut(id) {
            Some(e) => e.sub = sub,
            None => {
                let heard = BTreeSet::new();
                entries.insert(id.to_string(), Entry { sub, heard });
            }
        }
    }

    /// Ends `id`'s subscription; what it had not taken is dropped.
    pub fn unsubscribe(&self, id: &str) {
        self.lock().remove(id);
    }

    /// The artifacts `id` has notices of, each handed over once: those it
    /// may still read, by ID.
    pub fn take(&self, st: &Store, id: &str) -> Vec<String> {
        let (heard, reads) = match self.lock().get_mut(id) {
            Some(e) => (std::mem::take(&mut e.heard), e.sub.reads.clone()),
            None => return Vec::new(),
        };
        heard
            .into_iter()
            .filter(|aid| !reads(st, Some(aid)).is_empty())
            .collect()
    }

    fn dispatch(&self, st: &Store, ev: &Event) {
        // Out of the lock: a subscriber's reads ask the store.
        let subs: Vec<(String, Subscription)> = self
            .lock()
            .iter()
            .filter(|(_, Entry { sub, .. })| {
                learns(sub.kind, sub.person.as_deref(), || true, ev) != Learns::Nothing
            })
            .map(|(id, e)| (id.clone(), e.sub.clone()))
            .collect();
        let about = Some(ev.artifact_id()).filter(|a| !a.is_empty());
        for (id, sub) in subs {
            let mut at = Vec::new();
            let reads = || {
                at = (sub.reads)(st, about);
                !at.is_empty()
            };
            if learns(sub.kind, sub.person.as_deref(), reads, ev) == Learns::Nothing {
                continue;
            }
            if let Some(e) = self.lock().get_mut(&id) {
                e.heard.extend(at);
            }
            sub.wake.notify_waiters();
        }
    }
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;
    use clax_core::Home;
    use serde_json::json;

    /// One of each kind of event about artifact `a`, or about none, with
    /// what a mirror acting for the owner learns of it when it reads the
    /// artifact's threads.
    fn table() -> Vec<(Event, Learns)> {
        use Learns::{Nothing, Notice};
        let a = || "a".to_string();
        let t = || "t".to_string();
        vec![
            (
                Event::Thread {
                    artifact_id: a(),
                    thread: json!({}),
                    report: false,
                },
                Notice,
            ),
            (
                Event::Thread {
                    artifact_id: a(),
                    thread: json!({}),
                    report: true,
                },
                Nothing,
            ),
            (
                Event::ThreadDeleted {
                    artifact_id: a(),
                    thread_id: t(),
                    moved: false,
                },
                Notice,
            ),
            (
                Event::AgentReading {
                    artifact_id: Some(a()),
                    approver: None,
                },
                Notice,
            ),
            (
                Event::AgentReading {
                    artifact_id: None,
                    approver: None,
                },
                Notice,
            ),
            // Another person's agents' reading.
            (
                Event::AgentReading {
                    artifact_id: None,
                    approver: Some("u_sam".into()),
                },
                Nothing,
            ),
            // Each beside a `thread` or `thread_deleted` of its own.
            (
                Event::Comment {
                    artifact_id: a(),
                    thread_id: t(),
                    comment: json!({}),
                },
                Nothing,
            ),
            (
                Event::ThreadResolved {
                    artifact_id: a(),
                    thread_id: t(),
                    resolved_by: "viewer".into(),
                    resolved_at: "r".into(),
                },
                Nothing,
            ),
            (
                Event::ThreadMoved {
                    artifact_id: a(),
                    thread_id: t(),
                    to_artifact_id: "b".into(),
                },
                Nothing,
            ),
            // No thread's change.
            (
                Event::FeedbackState {
                    artifact_id: a(),
                    thread_id: t(),
                    views: vec![(String::new(), None)],
                },
                Nothing,
            ),
            (
                Event::Version {
                    artifact_id: a(),
                    n: 2,
                    by_page: false,
                    title: None,
                    at: None,
                },
                Nothing,
            ),
            (Event::ArtifactDeleted { artifact_id: a() }, Nothing),
            (Event::ArtifactMeta { artifact_id: a() }, Nothing),
            (Event::Permissions { artifact_id: a() }, Nothing),
            (Event::SiteRows { artifact_id: a() }, Nothing),
            (
                Event::SiteAccess {
                    artifact_id: a(),
                    world: true,
                },
                Nothing,
            ),
            (
                Event::Access {
                    artifact_id: Some(a()),
                    of: vec![],
                },
                Nothing,
            ),
            (
                Event::Comments {
                    artifact_id: a(),
                    comments: true,
                },
                Nothing,
            ),
            (
                Event::Working {
                    artifact_id: a(),
                    working: vec![],
                },
                Nothing,
            ),
            (
                Event::Drafts {
                    artifact_id: a(),
                    drafts: vec![],
                },
                Nothing,
            ),
            (
                Event::Presence {
                    artifact_id: a(),
                    people: vec![],
                },
                Nothing,
            ),
            (
                Event::Doc {
                    artifact_id: a(),
                    path: "t/1".into(),
                    version: Some(1),
                    private_to: None,
                    read_level: clax_core::db::Level::View,
                    self_read: None,
                },
                Nothing,
            ),
            (
                Event::Tags {
                    artifact_id: Some(a()),
                    carriers: vec![],
                },
                Nothing,
            ),
            (
                Event::Site {
                    site: "s".into(),
                    origins: vec![],
                    left: vec![],
                },
                Nothing,
            ),
            (
                Event::Question {
                    question: json!({}),
                    recipient: None,
                },
                Nothing,
            ),
            (
                Event::InboxItem {
                    item: json!({}),
                    unread: 1,
                    recipient: None,
                },
                Nothing,
            ),
            (
                Event::InboxRead {
                    ids: None,
                    read: true,
                    unread: 0,
                    recipient: None,
                },
                Nothing,
            ),
            (
                Event::ApprovalRequest {
                    request: json!({}),
                    recipient: None,
                    public: true,
                },
                Nothing,
            ),
            (Event::People { change: json!({}) }, Nothing),
            (
                Event::Confirmation {
                    confirmation: json!({}),
                },
                Nothing,
            ),
            (
                Event::Agents {
                    artifacts: vec![a()],
                },
                Nothing,
            ),
            (
                Event::Job {
                    id: "j".into(),
                    client: "c".into(),
                    state: "queued".into(),
                    step: None,
                    rev: 1,
                },
                Nothing,
            ),
            (
                Event::JobsOwner {
                    client: "c".into(),
                    held: true,
                },
                Nothing,
            ),
            (
                Event::Report {
                    queue_id: "q".into(),
                    report_id: "r".into(),
                    state: clax_core::queue::State::Open,
                    members: vec![String::new()],
                },
                Nothing,
            ),
        ]
    }

    #[test]
    fn each_kind_learns_of_each_event_what_the_table_says() {
        for (ev, mirror) in table() {
            let of = |kind, reads: bool| learns(kind, None, || reads, &ev);
            assert_eq!(of(Kind::Mirror, true), mirror, "a mirror, {ev:?}");
            // What it may not read, it does not hear of.
            assert_eq!(of(Kind::Mirror, false), Learns::Nothing, "{ev:?}");
            // A comment stays between people unless it is sent to an agent.
            assert_eq!(of(Kind::Agent, true), Learns::Nothing, "an agent, {ev:?}");
        }
        // The approver's own agents, for a person as for the owner.
        let sams = Event::AgentReading {
            artifact_id: None,
            approver: Some("u_sam".into()),
        };
        let learned = learns(Kind::Mirror, Some("u_sam"), || true, &sams);
        assert_eq!(learned, Learns::Notice);
    }

    /// A subscription of `kind` that reads `artifacts`.
    fn sub(kind: Kind, artifacts: &[&str]) -> Subscription {
        let mine: Vec<String> = artifacts.iter().map(|a| a.to_string()).collect();
        Subscription {
            kind,
            person: None,
            reads: Arc::new(move |_, about| {
                let named = |a: &&String| about.is_none_or(|b| b == a.as_str());
                mine.iter().filter(named).cloned().collect()
            }),
            wake: Arc::default(),
        }
    }

    fn thread(aid: &str) -> Event {
        Event::Thread {
            artifact_id: aid.into(),
            thread: json!({"id": "t"}),
            report: false,
        }
    }

    #[tokio::test]
    async fn a_change_wakes_who_reads_it_and_waits_to_be_taken_once() {
        let dir = tempfile::tempdir().unwrap();
        let st = Arc::new(Store::open(&Home::at(dir.path().join("ax"))).unwrap());
        let (bus, subs) = (EventBus::new(), Arc::new(Subscribers::default()));
        subs.listen(&bus, &st);
        let (ab, c) = (sub(Kind::Mirror, &["a", "b"]), sub(Kind::Mirror, &["c"]));
        let agent = sub(Kind::Agent, &["a", "b", "c"]);
        let wakes = [ab.wake.clone(), c.wake.clone(), agent.wake.clone()];
        subs.subscribe("ab", ab);
        subs.subscribe("c", c);
        subs.subscribe("agent", agent);
        let woken = wakes[0].notified();
        let others = [wakes[1].notified(), wakes[2].notified()];
        for _ in 0..2 {
            bus.publish(thread("a"));
        }
        woken.await;
        for o in others {
            assert!(futures::FutureExt::now_or_never(o).is_none(), "not woken");
        }
        // Subscribing again (the next poll) keeps what was not taken.
        subs.subscribe("ab", sub(Kind::Mirror, &["a", "b"]));
        assert_eq!(subs.take(&st, "ab"), ["a"], "two changes, one notice");
        assert!(subs.take(&st, "ab").is_empty(), "handed over once");
        assert!(subs.take(&st, "c").is_empty() && subs.take(&st, "agent").is_empty());
        // An event at no artifact in particular names each it reads.
        bus.publish(Event::AgentReading {
            artifact_id: None,
            approver: None,
        });
        assert_eq!(subs.take(&st, "ab"), ["a", "b"]);
        // What it may no longer read at the take is not handed over.
        bus.publish(thread("a"));
        bus.publish(thread("b"));
        subs.subscribe("ab", sub(Kind::Mirror, &["b"]));
        assert_eq!(subs.take(&st, "ab"), ["b"]);
        subs.unsubscribe("ab");
        bus.publish(thread("b"));
        assert!(subs.take(&st, "ab").is_empty());
    }
}
