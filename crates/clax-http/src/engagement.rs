//! A person's engagement on a clax's page, for their agents' suggestion of
//! where to ask (`crate::surface`), when the clax's presence is not the
//! instance's: on the Worker a clax's shell object keeps the clax's
//! presence (its tabs' focus and input), and the instance answers where to
//! ask. The shell object tells the instance only when a person's
//! engagement there changes ([`Told::note`]), never per report: one call
//! when a tab gains or loses focus, when the latest input of an unfocused
//! tab moves by more than [`TOLERANCE`], when no live tab is engaged any
//! more (a tab closed, hidden, or its report lapsed), and once per
//! [`RENEW`] while it stays engaged and reports. The instance keeps the
//! latest it was told per person per clax ([`Heard`]), for at most
//! [`KEEP`] after it was told, and answers from it as the clax's
//! presence would (`clax_core::presence::Presence::engaged_at`), with one
//! difference: while a tab is focused the answer is the time of the
//! question, where the presence answers that tab's last report (at most
//! one heartbeat, 30 s, earlier).

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;

/// How far an unfocused tab's latest input may move before the instance
/// is told again.
pub const TOLERANCE: Duration = Duration::seconds(5);
/// How long an engagement told stays unrenewed while it holds: the next
/// report after it tells the instance again.
pub const RENEW: Duration = Duration::seconds(600);
/// How long the instance keeps an engagement it was told, unrenewed: a
/// clax's object that stops telling (gone) leaves no person engaged for
/// longer than this.
pub const KEEP: Duration = Duration::seconds(1200);

/// A person's engagement on a clax's page as the clax's presence has it:
/// a live tab focused, or the latest input on one, else none.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind", content = "at")]
pub enum Engagement {
    Focused,
    Input(DateTime<Utc>),
}

impl Engagement {
    /// Whether `self`, told before, still says `now` well enough.
    fn same(self, now: Engagement) -> bool {
        match (self, now) {
            (Engagement::Focused, Engagement::Focused) => true,
            (Engagement::Input(a), Engagement::Input(b)) => (a - b).abs() <= TOLERANCE,
            _ => false,
        }
    }
}

/// One change a clax's server tells the instance: `person`'s engagement
/// there now (`None`: none).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Engaged {
    pub person: String,
    pub engagement: Option<Engagement>,
}

/// What a clax's object posts the instance: its changes, in order.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EngagedChanges {
    pub changes: Vec<Engaged>,
}

/// On a clax's server: what it last told the instance of each person's
/// engagement on its artifact, and the changes waiting to be told.
#[derive(Default)]
pub struct Told {
    inner: Mutex<ToldInner>,
}

/// An artifact's ID and a person's public ID.
type Key = (String, String);

#[derive(Default)]
struct ToldInner {
    /// Per artifact and person, what was told and when.
    told: HashMap<Key, (Engagement, DateTime<Utc>)>,
    /// Per artifact and person, the latest change not yet sent.
    waiting: BTreeMap<Key, Option<Engagement>>,
}

impl Told {
    fn lock(&self) -> std::sync::MutexGuard<'_, ToldInner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Notes the engagement of each person of `aid`'s presence `p` at
    /// `now`, and of each told before, as the presence has it; queues what
    /// changed since it was told ([`Told::take`]).
    pub fn note(&self, p: &clax_core::presence::Presence, aid: &str, now: DateTime<Utc>) {
        let mut people: Vec<String> = p
            .for_artifact(aid)
            .into_iter()
            .map(|v| v.public_id)
            .collect();
        let mut g = self.lock();
        people.extend(g.told.keys().filter(|k| k.0 == aid).map(|k| k.1.clone()));
        people.sort_unstable();
        people.dedup();
        for pid in people {
            let current = engagement(p, aid, &pid);
            let key = (aid.to_string(), pid);
            let due = match (g.told.get(&key), current) {
                (None, None) => false,
                (Some(_), None) | (None, Some(_)) => true,
                (Some((was, at)), Some(cur)) => !was.same(cur) || now - *at >= RENEW,
            };
            if !due {
                continue;
            }
            match current {
                Some(e) => {
                    g.told.insert(key.clone(), (e, now));
                }
                None => {
                    g.told.remove(&key);
                }
            }
            g.waiting.insert(key, current);
        }
    }

    /// [`Told::note`] of every artifact it told the instance of: what a
    /// sweep of the presence (a report lapsed) may have changed.
    pub fn note_told(&self, p: &clax_core::presence::Presence, now: DateTime<Utc>) {
        let mut aids: Vec<String> = self.lock().told.keys().map(|k| k.0.clone()).collect();
        aids.sort_unstable();
        aids.dedup();
        for aid in aids {
            self.note(p, &aid, now);
        }
    }

    /// The changes of artifact `aid` waiting, taken.
    pub fn take(&self, aid: &str) -> Vec<Engaged> {
        let mut g = self.lock();
        let keys: Vec<Key> = g.waiting.keys().filter(|k| k.0 == aid).cloned().collect();
        keys.into_iter()
            .filter_map(|k| {
                let e = g.waiting.remove(&k)?;
                Some(Engaged {
                    person: k.1,
                    engagement: e,
                })
            })
            .collect()
    }

    /// Puts back `changes` of artifact `aid` a send failed to deliver,
    /// under any newer one.
    pub fn put_back(&self, aid: &str, changes: Vec<Engaged>) {
        let mut g = self.lock();
        for c in changes {
            g.waiting
                .entry((aid.to_string(), c.person))
                .or_insert(c.engagement);
        }
    }
}

/// `pid`'s engagement on `aid` in presence `p` now: a live tab focused,
/// else the latest input on a live tab, else none.
pub fn engagement(p: &clax_core::presence::Presence, aid: &str, pid: &str) -> Option<Engagement> {
    let (focused, input) = p.engagement(aid, pid)?;
    Some(if focused {
        Engagement::Focused
    } else {
        Engagement::Input(input?)
    })
}

/// The instance's half of a clax's [`EngagedChanges`]: takes `changes`
/// of artifact `aid` (acts on `aid` alone) into `s`'s [`Heard`].
pub fn engaged(s: &crate::state::AppState, aid: &clax_core::ArtifactId, changes: Vec<Engaged>) {
    s.engagement_heard
        .take_in(aid.as_str(), changes, s.store.now_utc());
}

/// On the instance: each person's engagement on each clax as its server
/// told it, with when.
#[derive(Default)]
pub struct Heard(Mutex<HashMap<Key, (Engagement, DateTime<Utc>)>>);

impl Heard {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<Key, (Engagement, DateTime<Utc>)>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Takes clax `aid`'s `changes`, told at `now`.
    pub fn take_in(&self, aid: &str, changes: Vec<Engaged>, now: DateTime<Utc>) {
        let mut g = self.lock();
        g.retain(|_, (_, at)| now - *at < KEEP);
        for c in changes {
            let key = (aid.to_string(), c.person);
            match c.engagement {
                Some(e) => {
                    g.insert(key, (e, now));
                }
                None => {
                    g.remove(&key);
                }
            }
        }
    }

    /// When `pid` last engaged with `aid` as its server told it, at `now`:
    /// `now` while a tab is focused, else the latest input; `None` with
    /// none, or told longer than [`KEEP`] ago.
    pub fn engaged_at(&self, aid: &str, pid: &str, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
        let g = self.lock();
        let (e, at) = g.get(&(aid.to_string(), pid.to_string()))?;
        if now - *at >= KEEP {
            return None;
        }
        Some(match e {
            Engagement::Focused => now,
            Engagement::Input(t) => *t,
        })
    }
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;
    use clax_core::presence::{Presence, State};
    use clax_core::working::{Clock as _, ManualClock};
    use std::sync::Arc;

    fn report(p: &Presence, tab: &str, focused: bool, idle_ms: Option<u64>) {
        p.report_engaged(
            "a",
            "u_ann",
            Some("Ann"),
            State::Here,
            None,
            tab,
            focused,
            idle_ms,
        )
        .unwrap();
    }

    /// The instance hears a change once, and nothing for reports that
    /// change nothing; it answers as the presence does (now while focused).
    #[test]
    fn only_changes_are_told_and_the_instance_answers_as_the_presence() {
        let clock = Arc::new(ManualClock::at("2026-10-22T10:00:00Z"));
        let p = Presence::new(clock.clone());
        let (told, heard) = (Told::default(), Heard::default());
        let step = |secs: i64| clock.advance(secs);
        let tell = || {
            let c = told.take("a");
            let n = c.len();
            heard.take_in("a", c, clock.now());
            n
        };
        // A hidden tab with no input: no engagement, nothing told.
        report(&p, "t1", false, None);
        told.note(&p, "a", clock.now());
        assert_eq!(tell(), 0);
        assert_eq!(heard.engaged_at("a", "u_ann", clock.now()), None);
        // Focused: told once; heartbeats tell nothing.
        report(&p, "t1", true, Some(0));
        told.note(&p, "a", clock.now());
        assert_eq!(tell(), 1);
        for _ in 0..10 {
            step(30);
            report(&p, "t1", true, Some(1_000));
            told.note(&p, "a", clock.now());
            assert_eq!(tell(), 0, "a heartbeat");
            assert_eq!(
                heard.engaged_at("a", "u_ann", clock.now()),
                Some(clock.now())
            );
            assert_eq!(
                p.engaged_at("a", "u_ann"),
                Some(clock.now()),
                "the presence's"
            );
        }
        // Hidden: told once, with the last input; heartbeats with the same
        // input (within the tolerance) tell nothing.
        step(30);
        report(&p, "t1", false, Some(2_000));
        told.note(&p, "a", clock.now());
        assert_eq!(tell(), 1);
        let input = p.engaged_at("a", "u_ann");
        assert_eq!(heard.engaged_at("a", "u_ann", clock.now()), input);
        step(30);
        report(&p, "t1", false, Some(32_000));
        told.note(&p, "a", clock.now());
        assert_eq!(tell(), 0, "the same input");
        // Closed (its report lapsed): told once, nothing left.
        step(clax_core::presence::PRESENCE_TTL_SECS + 1);
        p.sweep();
        told.note_told(&p, clock.now());
        assert_eq!(tell(), 1);
        assert_eq!(heard.engaged_at("a", "u_ann", clock.now()), None);
        assert_eq!(p.engaged_at("a", "u_ann"), None);
    }

    /// Engaged without a change, it is told again once per [`RENEW`]; the
    /// instance forgets what was not renewed within [`KEEP`].
    #[test]
    fn a_lasting_engagement_is_renewed_and_an_unrenewed_one_lapses() {
        let clock = Arc::new(ManualClock::at("2026-10-22T10:00:00Z"));
        let p = Presence::new(clock.clone());
        let (told, heard) = (Told::default(), Heard::default());
        report(&p, "t1", true, Some(0));
        told.note(&p, "a", clock.now());
        heard.take_in("a", told.take("a"), clock.now());
        let mut calls = 0;
        for _ in 0..(RENEW.num_seconds() / 30) {
            clock.advance(30);
            report(&p, "t1", true, Some(0));
            told.note(&p, "a", clock.now());
            calls += told.take("a").len();
        }
        assert_eq!(calls, 1, "once in a renewal's time");
        clock.advance(KEEP.num_seconds());
        assert_eq!(heard.engaged_at("a", "u_ann", clock.now()), None);
    }
}
