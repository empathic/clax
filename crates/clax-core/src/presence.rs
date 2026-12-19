//! Presence (spec §10 "Presence"): which viewers have an artifact open now,
//! whether they are here or away, and, when they share it, where they look.
//! Reports live in memory only: a daemon restart starts with none, and a
//! report lapses [`PRESENCE_TTL_SECS`] after it was made.

use crate::working::{Clock, clean_line};
use chrono::{DateTime, Duration, SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};

/// Seconds after the last report that a viewer reads as gone.
pub const PRESENCE_TTL_SECS: i64 = 90;
/// Seconds a gone viewer stays listed before the entry is dropped.
pub const GONE_KEEP_SECS: i64 = 600;
/// Longest location, in characters, after cleaning.
pub const MAX_WHERE_CHARS: usize = 80;
/// Most viewers one artifact lists. Anyone who reaches the daemon can make
/// viewers, so the list, and each `presence` event, which carries it whole,
/// stays bounded.
pub const MAX_PEOPLE: usize = 64;

/// A viewer's presence. `Gone` is never reported: it is a report that lapsed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Here,
    Away,
    Gone,
}

/// One viewer's presence as anyone may read it: never the cookie. It reads
/// back from its own serialization (a clax's shell object's answer).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PresenceView {
    pub public_id: String,
    pub display_name: Option<String>,
    pub state: State,
    /// Where the viewer looks; only while `Here`, and only when shared.
    pub r#where: Option<String>,
    /// The last report.
    pub since: String,
}

/// One tab's live report as [`Presence::kept`] gives it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct KeptPresence {
    #[serde(rename = "a")]
    pub artifact: String,
    #[serde(rename = "p")]
    pub public_id: String,
    #[serde(rename = "n", default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(rename = "b", default, skip_serializing_if = "String::is_empty")]
    pub tab: String,
    #[serde(rename = "s")]
    pub state: State,
    #[serde(rename = "w", default, skip_serializing_if = "Option::is_none")]
    pub r#where: Option<String>,
    /// The report's time, in ms.
    #[serde(rename = "t")]
    pub at_ms: i64,
    /// The tab had focus at its report.
    #[serde(rename = "f", default, skip_serializing_if = "std::ops::Not::not")]
    pub focused: bool,
    /// The person's last input on the tab, in ms.
    #[serde(rename = "i", default, skip_serializing_if = "Option::is_none")]
    pub input_ms: Option<i64>,
}

/// Most tabs one viewer keeps on one artifact; past it the tab whose last
/// report is oldest is dropped.
pub const MAX_TABS: usize = 16;

/// One tab's (or window's, or browser's) latest report.
struct Tab {
    state: State,
    where_: Option<String>,
    last_report: DateTime<Utc>,
    /// Focused at its last report. Never shown: see [`Presence::engaged_at`].
    focused: bool,
    /// The person's last input on it, by this registry's clock.
    input_at: Option<DateTime<Utc>>,
}

/// One viewer on one artifact. A viewer may have the artifact open in several
/// tabs, in several browsers (the owner's browsers are one viewer): it is
/// here when any live tab is, else away while any tab is live, else gone.
struct Entry {
    display_name: Option<String>,
    tabs: BTreeMap<String, Tab>,
    /// What [`Presence::sweep`] or the latest report last showed.
    shown: (State, Option<String>),
}

type Key = (String, String);

/// The registry, keyed by (artifact ID, viewer public ID). Every method takes
/// the lock once; none blocks on I/O.
pub struct Presence {
    clock: Arc<dyn Clock>,
    entries: Mutex<BTreeMap<Key, Entry>>,
}

fn lapsed(t: &Tab, now: DateTime<Utc>) -> bool {
    now > t.last_report + Duration::seconds(PRESENCE_TTL_SECS)
}

/// The latest report of any of the entry's tabs.
fn last_report(e: &Entry) -> DateTime<Utc> {
    e.tabs
        .values()
        .map(|t| t.last_report)
        .max()
        .unwrap_or(DateTime::<Utc>::MIN_UTC)
}

/// The entry's state and location now: here with the newest here tab's
/// location, else away, else gone.
fn combined(e: &Entry, now: DateTime<Utc>) -> (State, Option<String>) {
    let live = e.tabs.values().filter(|t| !lapsed(t, now));
    let mut best: Option<&Tab> = None;
    for t in live {
        best = match best {
            None => Some(t),
            Some(b)
                if (t.state, std::cmp::Reverse(t.last_report))
                    < (b.state, std::cmp::Reverse(b.last_report)) =>
            {
                Some(t)
            }
            keep => keep,
        };
    }
    match best {
        Some(t) => (t.state, t.where_.clone()),
        None => (State::Gone, None),
    }
}

fn view(public_id: &str, e: &Entry, now: DateTime<Utc>) -> PresenceView {
    let (state, where_) = combined(e, now);
    PresenceView {
        public_id: public_id.to_string(),
        display_name: e.display_name.clone(),
        state,
        r#where: where_,
        since: last_report(e).to_rfc3339_opts(SecondsFormat::Millis, true),
    }
}

/// What a viewer sees of an entry, apart from the time of the report.
fn visible(v: &PresenceView) -> (Option<&str>, State, Option<&str>) {
    (v.display_name.as_deref(), v.state, v.r#where.as_deref())
}

impl Presence {
    pub fn new(clock: Arc<dyn Clock>) -> Presence {
        Presence {
            clock,
            entries: Mutex::new(BTreeMap::new()),
        }
    }

    /// [`Presence::report_tab`] for a viewer's only tab.
    pub fn report(
        &self,
        aid: &str,
        public_id: &str,
        display_name: Option<&str>,
        state: State,
        where_: Option<&str>,
    ) -> Option<bool> {
        self.report_tab(aid, public_id, display_name, state, where_, "")
    }

    /// Records a report from tab `tab` of `public_id` on `aid` (any string
    /// naming one of the viewer's open views; reports from different tabs
    /// combine, see [`Entry`]). `where_` is cleaned to one line of at most
    /// [`MAX_WHERE_CHARS`] and kept only while `Here`. Returns whether the
    /// view anyone sees changed; `None` when `aid` already lists
    /// [`MAX_PEOPLE`] others, none of them gone (a newcomer otherwise takes
    /// the place of the gone one whose last report is oldest).
    pub fn report_tab(
        &self,
        aid: &str,
        public_id: &str,
        display_name: Option<&str>,
        state: State,
        where_: Option<&str>,
        tab: &str,
    ) -> Option<bool> {
        self.report_engaged(
            aid,
            public_id,
            display_name,
            state,
            where_,
            tab,
            false,
            None,
        )
    }

    /// [`Presence::report_tab`], with whether the tab has focus and how long
    /// before this report the person last pressed, typed, pointed or
    /// scrolled in it (`idle_ms`, read against this registry's clock, so no
    /// browser's clock enters it; one reaching before any representable time
    /// is no input). Neither is part of what anyone sees ([`PresenceView`]):
    /// they serve the person's own agents' suggestion of where to ask
    /// ([`Presence::engaged_at`]).
    #[allow(clippy::too_many_arguments)]
    pub fn report_engaged(
        &self,
        aid: &str,
        public_id: &str,
        display_name: Option<&str>,
        state: State,
        where_: Option<&str>,
        tab: &str,
        focused: bool,
        idle_ms: Option<u64>,
    ) -> Option<bool> {
        let now = self.clock.now();
        let input_at = idle_ms
            .and_then(|ms| i64::try_from(ms).ok())
            .and_then(Duration::try_milliseconds)
            .and_then(|idle| now.checked_sub_signed(idle));
        let state = if state == State::Gone {
            State::Away
        } else {
            state
        };
        let where_ = match state {
            State::Here => where_.and_then(|w| clean_line(w, MAX_WHERE_CHARS).0),
            _ => None,
        };
        let key = (aid.to_string(), public_id.to_string());
        let mut map = self.entries.lock().unwrap();
        let mut evicted = false;
        if !map.contains_key(&key) {
            let mut count = 0;
            let mut oldest_gone: Option<(Key, DateTime<Utc>)> = None;
            for (k, e) in map
                .range((aid.to_string(), String::new())..)
                .take_while(|((a, _), _)| a == aid)
            {
                count += 1;
                let at = last_report(e);
                if combined(e, now).0 == State::Gone
                    && oldest_gone.as_ref().is_none_or(|(_, o)| at < *o)
                {
                    oldest_gone = Some((k.clone(), at));
                }
            }
            if count >= MAX_PEOPLE {
                map.remove(&oldest_gone?.0);
                evicted = true;
            }
        }
        let before = map.get(&key).map(|e| view(public_id, e, now));
        let entry = map.entry(key).or_insert_with(|| Entry {
            display_name: None,
            tabs: BTreeMap::new(),
            shown: (State::Gone, None),
        });
        entry.display_name = display_name.map(str::to_string);
        entry.tabs.insert(
            tab.chars().take(64).collect(),
            Tab {
                state,
                where_,
                last_report: now,
                focused,
                input_at,
            },
        );
        // Lapsed tabs go; past MAX_TABS, the oldest.
        entry.tabs.retain(|_, t| !lapsed(t, now));
        while entry.tabs.len() > MAX_TABS {
            let oldest = entry
                .tabs
                .iter()
                .min_by_key(|(_, t)| t.last_report)
                .map(|(k, _)| k.clone())
                .expect("more than MAX_TABS tabs");
            entry.tabs.remove(&oldest);
        }
        entry.shown = combined(entry, now);
        let after = view(public_id, entry, now);
        Some(evicted || before.as_ref().map(visible) != Some(visible(&after)))
    }

    /// Sets the name shown for `public_id` everywhere it is listed; returns
    /// the artifacts whose view changed.
    pub fn rename(&self, public_id: &str, display_name: Option<&str>) -> Vec<String> {
        let mut map = self.entries.lock().unwrap();
        let mut changed = Vec::new();
        for ((aid, pid), e) in map.iter_mut() {
            if pid == public_id && e.display_name.as_deref() != display_name {
                e.display_name = display_name.map(str::to_string);
                changed.push(aid.clone());
            }
        }
        changed
    }

    /// Drops `public_id` from `aid` (a viewer who is not to be listed there:
    /// a spectator, beyond its live seats); returns whether it was listed.
    pub fn leave(&self, aid: &str, public_id: &str) -> bool {
        let mut map = self.entries.lock().unwrap();
        map.remove(&(aid.to_string(), public_id.to_string()))
            .is_some()
    }

    /// Drops `public_id` from every artifact (a viewer that no longer exists:
    /// it was folded into the owner); returns the artifacts it was on.
    pub fn forget(&self, public_id: &str) -> Vec<String> {
        let mut map = self.entries.lock().unwrap();
        let mut gone = Vec::new();
        map.retain(|(aid, pid), _| {
            let keep = pid != public_id;
            if !keep {
                gone.push(aid.clone());
            }
            keep
        });
        gone
    }

    /// Notes lapsed reports (a viewer whose every tab lapsed is `Gone`),
    /// drops viewers gone past [`GONE_KEEP_SECS`], and returns the artifacts
    /// whose view changed.
    pub fn sweep(&self) -> Vec<String> {
        let now = self.clock.now();
        let drop_after = Duration::seconds(PRESENCE_TTL_SECS + GONE_KEEP_SECS);
        let mut changed = BTreeSet::new();
        let mut map = self.entries.lock().unwrap();
        map.retain(|(aid, _), e| {
            if now > last_report(e) + drop_after {
                changed.insert(aid.clone());
                return false;
            }
            let shown = combined(e, now);
            if shown != e.shown {
                e.shown = shown;
                changed.insert(aid.clone());
            }
            true
        });
        changed.into_iter().collect()
    }

    /// When [`Presence::sweep`] next has something to do: the first moment a
    /// live tab's report has lapsed, or an entry has been gone long enough
    /// to drop; `None` with no entries. A host that sweeps on a timer of its
    /// own choosing sets it for then.
    pub fn next_change(&self) -> Option<DateTime<Utc>> {
        let now = self.clock.now();
        // Both rules compare with `>`: the change is due a millisecond after.
        let tick = Duration::milliseconds(1);
        let ttl = Duration::seconds(PRESENCE_TTL_SECS);
        let drop_after = Duration::seconds(PRESENCE_TTL_SECS + GONE_KEEP_SECS);
        let map = self.entries.lock().unwrap();
        map.values()
            .flat_map(|e| {
                let lapses = e
                    .tabs
                    .values()
                    .filter(|t| !lapsed(t, now))
                    .map(move |t| t.last_report + ttl + tick);
                lapses.chain(std::iter::once(last_report(e) + drop_after + tick))
            })
            .min()
    }
    /// Every live report (tabs whose report has not lapsed), for a host to
    /// keep across a restart of the process that holds them (a Durable
    /// Object woken from hibernation), in a stable order. Viewers listed
    /// only as gone are not kept.
    pub fn kept(&self) -> Vec<KeptPresence> {
        let now = self.clock.now();
        let map = self.entries.lock().unwrap();
        let mut out = Vec::new();
        for ((aid, pid), e) in map.iter() {
            for (tab, t) in &e.tabs {
                if lapsed(t, now) {
                    continue;
                }
                out.push(KeptPresence {
                    artifact: aid.clone(),
                    public_id: pid.clone(),
                    display_name: e.display_name.clone(),
                    tab: tab.clone(),
                    state: t.state,
                    r#where: t.where_.clone(),
                    at_ms: t.last_report.timestamp_millis(),
                    focused: t.focused,
                    input_ms: t.input_at.map(|i| i.timestamp_millis()),
                });
            }
        }
        out
    }

    /// Takes `kept` back as the reports they were (each at its own time),
    /// leaving a report already held for the same tab as it is; lapsed
    /// ones are dropped by the next sweep as any.
    pub fn restore(&self, kept: &[KeptPresence]) {
        let mut map = self.entries.lock().unwrap();
        for k in kept {
            let Some(at) = DateTime::from_timestamp_millis(k.at_ms) else {
                continue;
            };
            let key = (k.artifact.clone(), k.public_id.clone());
            let entry = map.entry(key).or_insert_with(|| Entry {
                display_name: k.display_name.clone(),
                tabs: BTreeMap::new(),
                shown: (State::Gone, None),
            });
            entry.tabs.entry(k.tab.clone()).or_insert(Tab {
                state: k.state,
                where_: k.r#where.clone(),
                last_report: at,
                focused: k.focused,
                input_at: k.input_ms.and_then(DateTime::from_timestamp_millis),
            });
            entry.shown = combined(entry, self.clock.now());
        }
    }

    /// The artifact's viewers: here, then away, then gone, each by name.
    pub fn for_artifact(&self, aid: &str) -> Vec<PresenceView> {
        let now = self.clock.now();
        let map = self.entries.lock().unwrap();
        let mut out: Vec<PresenceView> = map
            .range((aid.to_string(), String::new())..)
            .take_while(|((a, _), _)| a == aid)
            .map(|((_, pid), e)| view(pid, e, now))
            .collect();
        out.sort_by(|a, b| {
            (
                a.state,
                a.display_name.as_deref().map(str::to_lowercase),
                &a.public_id,
            )
                .cmp(&(
                    b.state,
                    b.display_name.as_deref().map(str::to_lowercase),
                    &b.public_id,
                ))
        });
        out
    }

    /// Whether a tab of `public_id`'s on `aid` whose report has not lapsed
    /// was focused at its report, and the latest input on any such tab;
    /// `None` with no such tab. What [`Presence::engaged_at`] answers from.
    pub fn engagement(&self, aid: &str, public_id: &str) -> Option<(bool, Option<DateTime<Utc>>)> {
        let now = self.clock.now();
        let map = self.entries.lock().unwrap();
        let e = map.get(&(aid.to_string(), public_id.to_string()))?;
        let live: Vec<&Tab> = e.tabs.values().filter(|t| !lapsed(t, now)).collect();
        if live.is_empty() {
            return None;
        }
        Some((
            live.iter().any(|t| t.focused),
            live.iter().filter_map(|t| t.input_at).max(),
        ))
    }

    /// When `public_id` last engaged with `aid`, on a tab whose report has
    /// not lapsed: the newest of its tabs' last input and, for a tab focused
    /// at its last report, that report. `None` with no such tab. A hidden
    /// or unfocused tab without input is no engagement.
    pub fn engaged_at(&self, aid: &str, public_id: &str) -> Option<DateTime<Utc>> {
        let now = self.clock.now();
        let map = self.entries.lock().unwrap();
        let e = map.get(&(aid.to_string(), public_id.to_string()))?;
        e.tabs
            .values()
            .filter(|t| !lapsed(t, now))
            .flat_map(|t| [t.input_at, t.focused.then_some(t.last_report)])
            .flatten()
            .max()
    }
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;
    use crate::working::ManualClock;
    use std::sync::Arc;

    fn reg() -> (Arc<ManualClock>, Presence) {
        let c = Arc::new(ManualClock::at("2026-09-30T10:00:00Z"));
        (c.clone(), Presence::new(c))
    }

    fn utc(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
    }

    #[test]
    fn focus_and_input_are_kept_for_the_suggestion_and_never_shown() {
        let (c, p) = reg();
        p.report_engaged(
            "a",
            "v1",
            Some("Ann"),
            State::Here,
            None,
            "t1",
            true,
            Some(2_000),
        );
        assert_eq!(
            p.engaged_at("a", "v1"),
            Some(utc("2026-09-30T10:00:00Z")),
            "focused at its report"
        );
        c.advance(10);
        p.report_engaged(
            "a",
            "v1",
            Some("Ann"),
            State::Here,
            None,
            "t1",
            false,
            Some(4_000),
        );
        assert_eq!(
            p.engaged_at("a", "v1"),
            Some(utc("2026-09-30T10:00:06Z")),
            "unfocused: its last input"
        );
        let shown = serde_json::to_string(&p.for_artifact("a")).unwrap();
        assert!(
            !shown.contains("focus") && !shown.contains("input"),
            "{shown}"
        );
        assert_eq!(p.engaged_at("b", "v1"), None);
        p.report_tab("c", "v1", None, State::Here, None, "t2");
        assert_eq!(
            p.engaged_at("c", "v1"),
            None,
            "a tab with neither is no engagement"
        );
        c.advance(PRESENCE_TTL_SECS + 1);
        assert_eq!(
            p.engaged_at("a", "v1"),
            None,
            "a lapsed tab is no engagement"
        );
    }

    #[test]
    fn kept_reports_keep_focus_and_input_across_a_wake() {
        let (c, p) = reg();
        p.report_engaged("a", "v1", None, State::Here, None, "t1", true, Some(1_000));
        // An unfocused tab counts only by its last input, so a lost input
        // time would show.
        p.report_engaged("a", "v3", None, State::Here, None, "t3", false, Some(1_000));
        let kept = p.kept();
        assert!(kept.iter().any(|k| k.focused && k.input_ms.is_some()));
        let back = Presence::new(c.clone());
        back.restore(
            &serde_json::from_str::<Vec<KeptPresence>>(&serde_json::to_string(&kept).unwrap())
                .unwrap(),
        );
        assert_eq!(back.engaged_at("a", "v1"), p.engaged_at("a", "v1"));
        assert_eq!(
            back.engaged_at("a", "v3"),
            Some(utc("2026-09-30T09:59:59Z"))
        );
        // A report kept before focus and input were (no `f`, no `i`) restores unfocused.
        let old: Vec<KeptPresence> =
            serde_json::from_str(r#"[{"a":"a","p":"v2","s":"here","t":1790762400000}]"#).unwrap();
        back.restore(&old);
        assert_eq!(
            back.for_artifact("a").len(),
            3,
            "the old report is restored"
        );
        assert_eq!(back.engaged_at("a", "v2"), None);
    }

    #[test]
    fn an_idle_time_past_any_date_is_no_input_and_never_panics() {
        let (_c, p) = reg();
        p.report_engaged(
            "a",
            "v1",
            None,
            State::Here,
            None,
            "t1",
            false,
            Some(u64::MAX),
        );
        assert_eq!(p.engaged_at("a", "v1"), None);
        p.report_engaged(
            "a",
            "v1",
            None,
            State::Here,
            None,
            "t1",
            true,
            Some(u64::MAX),
        );
        assert_eq!(
            p.engaged_at("a", "v1"),
            Some(utc("2026-09-30T10:00:00Z")),
            "focus still counts"
        );
        p.report_engaged(
            "a",
            "v1",
            None,
            State::Here,
            None,
            "t1",
            false,
            Some(i64::MAX.unsigned_abs()),
        );
        assert_eq!(p.engaged_at("a", "v1"), None);
        assert_eq!(p.kept()[0].input_ms, None);
    }

    #[test]
    fn kept_reports_come_back_as_they_were_and_lapse_on_time() {
        let (c, p) = reg();
        p.report_tab("a", "v1", Some("Ann"), State::Here, Some("intro"), "t1");
        p.report_tab("a", "v2", None, State::Away, None, "");
        let kept = p.kept();
        let json = serde_json::to_string(&kept).unwrap();
        let back: Vec<KeptPresence> = serde_json::from_str(&json).unwrap();
        let woken = Presence::new(c.clone());
        woken.restore(&back);
        assert_eq!(woken.for_artifact("a"), p.for_artifact("a"));
        c.advance(PRESENCE_TTL_SECS + 1);
        assert!(woken.kept().is_empty(), "lapsed reports are not kept");
        assert_eq!(woken.sweep(), vec!["a".to_string()]);
    }

    #[test]
    fn a_report_is_here_until_it_lapses_then_gone_then_dropped() {
        let (c, p) = reg();
        p.report(
            "a1",
            "u_a",
            Some("Alex"),
            State::Here,
            Some("«Quarterly goals»"),
        );
        assert_eq!(p.for_artifact("a1")[0].state, State::Here);
        assert_eq!(
            p.for_artifact("a1")[0].r#where.as_deref(),
            Some("«Quarterly goals»")
        );
        c.advance(91);
        assert_eq!(p.sweep(), vec!["a1".to_string()]);
        let v = &p.for_artifact("a1")[0];
        assert_eq!(
            (v.state, v.r#where.is_none()),
            (State::Gone, true),
            "a lapsed report keeps no location"
        );
        c.advance(600);
        p.sweep();
        assert!(p.for_artifact("a1").is_empty());
    }

    #[test]
    fn the_next_change_is_when_a_report_lapses_then_when_its_entry_drops() {
        let (c, p) = reg();
        assert_eq!(p.next_change(), None);
        let t = c.now();
        let ms = Duration::milliseconds;
        p.report("a1", "u_a", Some("Alex"), State::Here, None);
        let lapse = t + Duration::seconds(PRESENCE_TTL_SECS) + ms(1);
        assert_eq!(p.next_change(), Some(lapse));
        c.advance(PRESENCE_TTL_SECS);
        assert!(p.sweep().is_empty(), "not lapsed at the TTL itself");
        c.advance(1);
        assert_eq!(p.sweep(), vec!["a1".to_string()]);
        let gone = t + Duration::seconds(PRESENCE_TTL_SECS + GONE_KEEP_SECS) + ms(1);
        assert_eq!(p.next_change(), Some(gone), "lapsed: next, its drop");
        c.advance(GONE_KEEP_SECS);
        p.sweep();
        assert_eq!(p.next_change(), None);
    }

    #[test]
    fn leave_drops_a_viewer_from_one_artifact_only() {
        let (_, p) = reg();
        p.report("a1", "u_a", Some("Alex"), State::Here, None);
        p.report("a2", "u_a", Some("Alex"), State::Here, None);
        assert!(p.leave("a1", "u_a"));
        assert!(!p.leave("a1", "u_a"), "listed no more");
        assert!(p.for_artifact("a1").is_empty());
        assert_eq!(p.for_artifact("a2").len(), 1);
    }

    #[test]
    fn where_is_cleaned_and_bounded_and_away_keeps_no_location() {
        let (_c, p) = reg();
        p.report(
            "a1",
            "u_a",
            None,
            State::Here,
            Some(&format!("  {}\n", "x".repeat(100))),
        );
        assert_eq!(
            p.for_artifact("a1")[0]
                .r#where
                .as_ref()
                .unwrap()
                .chars()
                .count(),
            80
        );
        p.report("a1", "u_a", None, State::Away, Some("chart"));
        assert!(p.for_artifact("a1")[0].r#where.is_none());
    }

    #[test]
    fn a_repeated_report_changes_nothing_and_artifacts_stay_apart() {
        let (_c, p) = reg();
        assert_eq!(
            p.report("a1", "u_a", Some("Alex"), State::Here, None),
            Some(true)
        );
        assert_eq!(
            p.report("a1", "u_a", Some("Alex"), State::Here, None),
            Some(false)
        );
        assert_eq!(
            p.report("a1", "u_b", Some("Bea"), State::Away, None),
            Some(true)
        );
        assert_eq!(
            p.report("a2", "u_a", Some("Alex"), State::Here, None),
            Some(true)
        );
        let names: Vec<_> = p
            .for_artifact("a1")
            .into_iter()
            .map(|v| v.public_id)
            .collect();
        assert_eq!(names, ["u_a", "u_b"]);
        assert_eq!(p.for_artifact("a2").len(), 1);
    }

    #[test]
    fn an_artifact_lists_at_most_max_people_and_a_newcomer_takes_the_oldest_gone_place() {
        let (c, p) = reg();
        for i in 0..MAX_PEOPLE {
            assert_eq!(
                p.report("a1", &format!("u_{i}"), None, State::Here, None),
                Some(true)
            );
        }
        assert_eq!(
            p.report("a1", "u_new", None, State::Here, None),
            None,
            "full"
        );
        assert_eq!(p.for_artifact("a1").len(), MAX_PEOPLE);
        // Those already listed still report; another artifact is apart.
        assert_eq!(p.report("a1", "u_3", None, State::Away, None), Some(true));
        assert_eq!(p.report("a2", "u_new", None, State::Here, None), Some(true));
        // Once some lapse, a newcomer takes the place of the oldest of them.
        c.advance(60);
        for i in 1..MAX_PEOPLE {
            p.report("a1", &format!("u_{i}"), None, State::Here, None);
        }
        c.advance(40);
        assert_eq!(p.report("a1", "u_new", None, State::Here, None), Some(true));
        let ids: Vec<_> = p
            .for_artifact("a1")
            .into_iter()
            .map(|v| v.public_id)
            .collect();
        assert_eq!(ids.len(), MAX_PEOPLE);
        assert!(ids.contains(&"u_new".to_string()) && !ids.contains(&"u_0".to_string()));
    }

    #[test]
    fn tabs_of_one_viewer_combine_into_one_entry() {
        let (c, p) = reg();
        assert_eq!(
            p.report_tab(
                "a1",
                "u_o",
                Some("Alex"),
                State::Here,
                Some("chart"),
                "chrome"
            ),
            Some(true)
        );
        // Another browser of the same viewer, in the background: still here.
        assert_eq!(
            p.report_tab("a1", "u_o", Some("Alex"), State::Away, None, "safari"),
            Some(false)
        );
        let all = p.for_artifact("a1");
        assert_eq!(all.len(), 1, "one entry per viewer");
        assert_eq!(
            (all[0].state, all[0].r#where.as_deref()),
            (State::Here, Some("chart"))
        );
        // The here tab lapses while the other keeps reporting: away.
        c.advance(60);
        p.report_tab("a1", "u_o", Some("Alex"), State::Away, None, "safari");
        c.advance(40);
        assert_eq!(p.sweep(), vec!["a1".to_string()]);
        assert_eq!(p.for_artifact("a1")[0].state, State::Away);
        assert!(p.sweep().is_empty(), "no change, no announcement");
        // The page left in one tab, back in the other.
        p.report_tab("a1", "u_o", Some("Alex"), State::Here, None, "chrome");
        assert_eq!(p.for_artifact("a1")[0].state, State::Here);
    }

    #[test]
    fn a_rename_reaches_every_artifact_the_viewer_is_on() {
        let (_c, p) = reg();
        p.report("a1", "u_o", Some("Alex"), State::Here, None);
        p.report("a2", "u_o", Some("Alex"), State::Away, None);
        p.report("a2", "u_b", Some("Bea"), State::Here, None);
        assert_eq!(p.rename("u_o", Some("Alex K")), ["a1", "a2"]);
        assert!(p.rename("u_o", Some("Alex K")).is_empty());
        assert_eq!(
            p.for_artifact("a2")[1].display_name.as_deref(),
            Some("Alex K")
        );
    }
}
