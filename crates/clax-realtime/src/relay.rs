//! The instance's events about a clax, relayed to the clax's own hub.
//!
//! On the Worker a clax's stream topics ([`crate::stream::Topic::clax`])
//! are carried by its shell object's hub, while most of what they report
//! happens at the instance (a version published, a thread changed, an
//! agent's working record, a document written). The instance relays each
//! such event to the clax it is about, as [`Relayed`] (the event with the
//! fields the hub reads that its own serialization leaves out), in
//! numbered batches ([`RelayBatch`]): one sequence per clax, starting at 1
//! in each epoch (a new instance's server starts a new epoch). The clax's
//! server takes a batch in through [`RelayOrder`], which drops what it
//! took already and says when events were lost on the way (a gap, a new
//! epoch, or a first batch that does not start at 1): its hub then tells
//! every stream to refetch (`Hub::resync_every_topic`).
//!
//! A presence change is never relayed: presence is the clax's own.

use clax_core::Event;
use clax_core::db::Level;
use clax_core::drafts::DraftView;
use clax_core::feedback::FeedbackState;
use clax_core::working::WorkingView;
use serde::{Deserialize, Serialize};

/// One event about a clax as it crosses to the clax's server: the fields
/// of its [`Event`] the hub reads, its artifact left out (the batch names
/// it). An event that names several claxen (a tag list's change, an agent
/// that watched several) is relayed to each as the event of that one.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Relayed {
    Version {
        n: u32,
        #[serde(default)]
        by_page: bool,
        #[serde(default)]
        title: Option<String>,
        #[serde(default)]
        at: Option<String>,
    },
    ArtifactDeleted,
    Thread {
        thread: serde_json::Value,
    },
    ThreadDeleted {
        thread_id: String,
        #[serde(default)]
        moved: bool,
    },
    ThreadMoved {
        thread_id: String,
        to_artifact_id: String,
    },
    FeedbackState {
        thread_id: String,
        views: Vec<(String, Option<FeedbackState>)>,
    },
    Working {
        working: Vec<WorkingView>,
    },
    Drafts {
        drafts: Vec<DraftView>,
    },
    Doc {
        path: String,
        version: Option<u64>,
        #[serde(default)]
        private_to: Option<String>,
        read_level: Level,
        #[serde(default)]
        self_read: Option<(String, Level)>,
    },
    Comments {
        comments: bool,
    },
    Permissions,
    Tags,
    Agents,
}

/// What the instance relays of `ev`: for each clax a topic of whose
/// carries it ([`crate::stream::clax_of`]), the event as that clax's hub
/// dispatches it. Nothing for a presence change (the clax's own) or an
/// event no clax's topic carries.
pub fn relayed(ev: &Event) -> Vec<(String, Relayed)> {
    if matches!(ev, Event::Presence { .. }) {
        return Vec::new();
    }
    crate::stream::clax_of(ev)
        .into_iter()
        .filter_map(|aid| one(ev).map(|r| (aid, r)))
        .collect()
}

/// `ev` as [`Relayed`], whichever of its claxen it goes to.
fn one(ev: &Event) -> Option<Relayed> {
    Some(match ev.clone() {
        Event::Version {
            n,
            by_page,
            title,
            at,
            ..
        } => Relayed::Version {
            n,
            by_page,
            title,
            at,
        },
        Event::ArtifactDeleted { .. } => Relayed::ArtifactDeleted,
        Event::Thread { thread, .. } => Relayed::Thread { thread },
        Event::ThreadDeleted {
            thread_id, moved, ..
        } => Relayed::ThreadDeleted { thread_id, moved },
        Event::ThreadMoved {
            thread_id,
            to_artifact_id,
            ..
        } => Relayed::ThreadMoved {
            thread_id,
            to_artifact_id,
        },
        Event::FeedbackState {
            thread_id, views, ..
        } => Relayed::FeedbackState { thread_id, views },
        Event::Working { working, .. } => Relayed::Working { working },
        Event::Drafts { drafts, .. } => Relayed::Drafts { drafts },
        Event::Doc {
            path,
            version,
            private_to,
            read_level,
            self_read,
            ..
        } => Relayed::Doc {
            path,
            version,
            private_to,
            read_level,
            self_read,
        },
        Event::Comments { comments, .. } => Relayed::Comments { comments },
        Event::Permissions { .. } => Relayed::Permissions,
        Event::Tags { .. } => Relayed::Tags,
        Event::Agents { .. } => Relayed::Agents,
        _ => return None,
    })
}

impl Relayed {
    /// The event of clax `aid` this stands for, as its hub dispatches it.
    pub fn into_event(self, aid: &str) -> Event {
        let artifact_id = aid.to_string();
        match self {
            Relayed::Version {
                n,
                by_page,
                title,
                at,
            } => Event::Version {
                artifact_id,
                n,
                by_page,
                title,
                at,
            },
            Relayed::ArtifactDeleted => Event::ArtifactDeleted { artifact_id },
            Relayed::Thread { thread } => Event::Thread {
                artifact_id,
                thread,
            },
            Relayed::ThreadDeleted { thread_id, moved } => Event::ThreadDeleted {
                artifact_id,
                thread_id,
                moved,
            },
            Relayed::ThreadMoved {
                thread_id,
                to_artifact_id,
            } => Event::ThreadMoved {
                artifact_id,
                thread_id,
                to_artifact_id,
            },
            Relayed::FeedbackState { thread_id, views } => Event::FeedbackState {
                artifact_id,
                thread_id,
                views,
            },
            Relayed::Working { working } => Event::Working {
                artifact_id,
                working,
            },
            Relayed::Drafts { drafts } => Event::Drafts {
                artifact_id,
                drafts,
            },
            Relayed::Doc {
                path,
                version,
                private_to,
                read_level,
                self_read,
            } => Event::Doc {
                artifact_id,
                path,
                version,
                private_to,
                read_level,
                self_read,
            },
            Relayed::Comments { comments } => Event::Comments {
                artifact_id,
                comments,
            },
            Relayed::Permissions => Event::Permissions { artifact_id },
            Relayed::Tags => Event::Tags {
                artifact_id: Some(artifact_id),
                carriers: Vec::new(),
            },
            Relayed::Agents => Event::Agents {
                artifacts: vec![artifact_id],
            },
        }
    }
}

/// One call relaying a clax's events: the epoch of the instance's server
/// that numbered them, the sequence of the first, and the events in the
/// order the instance published them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RelayBatch {
    pub artifact: String,
    pub epoch: String,
    pub from: u64,
    pub events: Vec<Relayed>,
}

/// A clax's server's place in the instance's sequence of its events: the
/// epoch and the last sequence it took, none before its first batch.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RelayOrder {
    held: Option<(String, u64)>,
}

/// What [`RelayOrder::take`] makes of a batch: the events not taken
/// before, in order, and whether some were lost before it (the hub's
/// streams are to refetch).
#[derive(Debug, PartialEq)]
pub struct Taken {
    pub events: Vec<Relayed>,
    pub gap: bool,
}

impl RelayOrder {
    /// Takes `batch` in. A batch of the epoch held that starts past the
    /// next sequence is a gap, as is a batch of another epoch and a first
    /// batch that does not start at 1 (this server was built after earlier
    /// ones). Events at or below the last sequence taken (a batch sent
    /// again after its answer was lost) are dropped.
    pub fn take(&mut self, batch: RelayBatch) -> Taken {
        let n = batch.events.len() as u64;
        if n == 0 {
            return Taken {
                events: Vec::new(),
                gap: false,
            };
        }
        let last = batch.from + n - 1;
        let (gap, skip) = match &self.held {
            Some((epoch, held)) if *epoch == batch.epoch => {
                if batch.from > held + 1 {
                    (true, 0)
                } else {
                    (false, (held + 1 - batch.from).min(n))
                }
            }
            Some(_) => (true, 0),
            None => (batch.from != 1, 0),
        };
        let top = match &self.held {
            Some((epoch, held)) if *epoch == batch.epoch => last.max(*held),
            _ => last,
        };
        self.held = Some((batch.epoch, top));
        Taken {
            events: batch.events.into_iter().skip(skip as usize).collect(),
            gap,
        }
    }
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;

    const A: &str = "7q3k9mzx2b4t";
    const B: &str = "8r4m0nzy3c5v";

    fn v(n: u32) -> Relayed {
        Relayed::Version {
            n,
            by_page: false,
            title: None,
            at: None,
        }
    }

    fn batch(epoch: &str, from: u64, ns: &[u32]) -> RelayBatch {
        RelayBatch {
            artifact: A.into(),
            epoch: epoch.into(),
            from,
            events: ns.iter().map(|n| v(*n)).collect(),
        }
    }

    #[test]
    fn batches_in_order_are_taken_whole_and_without_a_gap() {
        let mut o = RelayOrder::default();
        let t = o.take(batch("e1", 1, &[1, 2]));
        assert_eq!((t.events, t.gap), (vec![v(1), v(2)], false));
        let t = o.take(batch("e1", 3, &[3]));
        assert_eq!((t.events, t.gap), (vec![v(3)], false));
    }

    #[test]
    fn a_batch_sent_again_drops_what_was_taken_and_keeps_the_rest() {
        let mut o = RelayOrder::default();
        o.take(batch("e1", 1, &[1, 2]));
        let t = o.take(batch("e1", 1, &[1, 2]));
        assert_eq!((t.events, t.gap), (vec![], false), "the same batch again");
        let t = o.take(batch("e1", 2, &[2, 3, 4]));
        assert_eq!((t.events, t.gap), (vec![v(3), v(4)], false), "overlapping");
        let t = o.take(batch("e1", 5, &[5]));
        assert!(!t.gap, "the sequence went on from the overlap's last");
    }

    #[test]
    fn a_skipped_sequence_a_new_epoch_or_a_late_first_batch_is_a_gap() {
        let mut o = RelayOrder::default();
        o.take(batch("e1", 1, &[1]));
        let t = o.take(batch("e1", 3, &[3]));
        assert_eq!((t.events, t.gap), (vec![v(3)], true), "2 was lost");
        let t = o.take(batch("e2", 1, &[1]));
        assert!(
            t.gap,
            "a new instance's server: what the old one held may be lost"
        );
        let t = o.take(batch("e2", 2, &[2]));
        assert!(!t.gap);
        let mut fresh = RelayOrder::default();
        assert!(!fresh.take(batch("e1", 1, &[1])).gap, "the first of all");
        let mut fresh = RelayOrder::default();
        assert!(
            fresh.take(batch("e1", 9, &[9])).gap,
            "a server built after earlier batches cannot know what they carried"
        );
        assert!(
            !RelayOrder::default().take(batch("e1", 9, &[])).gap,
            "nothing"
        );
    }

    #[test]
    fn what_reaches_a_claxs_topics_is_relayed_to_that_clax_and_reads_back_whole() {
        let doc = Event::Doc {
            artifact_id: A.into(),
            path: "notes/1".into(),
            version: Some(3),
            private_to: None,
            read_level: Level::Interact,
            self_read: Some(("v_x".into(), Level::View)),
        };
        let version = Event::Version {
            artifact_id: A.into(),
            n: 4,
            by_page: true,
            title: Some("T".into()),
            at: Some("2026-01-01T00:00:00Z".into()),
        };
        let working = Event::Working {
            artifact_id: A.into(),
            working: vec![],
        };
        for ev in [doc, version, working] {
            let out = relayed(&ev);
            assert_eq!(out.len(), 1, "{ev:?}");
            let (aid, r) = out.into_iter().next().unwrap();
            assert_eq!(aid, A);
            let wire = serde_json::to_string(&r).unwrap();
            let back: Relayed = serde_json::from_str(&wire).unwrap();
            assert_eq!(back.into_event(A), ev, "{wire}");
        }
        // A tag list's change goes to each carrier as that one's.
        let tags = Event::Tags {
            artifact_id: None,
            carriers: vec![A.into(), B.into()],
        };
        let out: Vec<String> = relayed(&tags).into_iter().map(|(a, _)| a).collect();
        assert_eq!(out, [A, B]);
        assert_eq!(
            Relayed::Tags.into_event(B),
            Event::Tags {
                artifact_id: Some(B.into()),
                carriers: vec![]
            }
        );
        // Presence is the clax's own; a person's events are no clax's.
        let presence = Event::Presence {
            artifact_id: A.into(),
            people: vec![],
        };
        assert!(relayed(&presence).is_empty());
        let inbox = Event::InboxRead {
            ids: None,
            read: true,
            unread: 0,
            recipient: None,
        };
        assert!(relayed(&inbox).is_empty());
        assert!(
            relayed(&Event::SiteRows {
                artifact_id: A.into()
            })
            .is_empty()
        );
    }
}
