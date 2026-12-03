//! How a trial of an eval is judged (Pack API reference, section 7.7,
//! "How a trial is judged"), a tier's trials counted, and the cheapest
//! tier found. Pure, as [`crate::judge_case`] is: running a trial and
//! observing what it did is its caller's, and no check asks a model's
//! opinion (the design's section 5, "Cases: tests and evals").

use crate::entries::Store;
use crate::eval_case::{EvalCase, Matcher};
use crate::verdict::{Status, json_equal};
use clax_core::config::ModelTier;
use serde_json::{Map, Value};
use std::fmt;

/// How a trial's run ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum End {
    /// It finished, with the result [`EvalObserved::result`] holds.
    Finished,
    /// It ended without finishing, for a reason of the agent's: it
    /// failed, or stopped at the agent's own limits. The reason, as the
    /// run gives it.
    Unfinished(String),
    /// It ended for a reason that says nothing of the agent: it ran out
    /// of the person's credits or the instance's caps, was cancelled, or
    /// could not be run. The trial is inconclusive, and says why.
    Inconclusive(String),
}

/// What a trial's run was observed to do.
#[derive(Clone, Debug, PartialEq)]
pub struct EvalObserved {
    pub end: End,
    /// The result it finished with, when it finished.
    pub result: Option<Value>,
    /// The whole scratch store after the run (section 7.4's reading of
    /// it).
    pub documents: Store,
    /// The dotted name of each call the run made, in order: `board.move`,
    /// or `db.query` for one of Clax's own surface.
    pub calls: Vec<String>,
    /// The steps the run committed.
    pub steps: u32,
}

/// One assertion of an eval that did not hold in a trial.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    /// Which, as the case writes it: `expect.result`,
    /// `expect.documents[0]`, `expect.calls.never[1]`,
    /// `expect.calls.always[0]`, `expect.cost.steps.max`.
    pub assertion: String,
    /// What it expects, in words and JSON:
    /// `cards where {"column":"Backlog"}: count 7`.
    pub expected: String,
    /// What the trial did instead: `9`.
    pub got: String,
}

impl fmt::Display for Failure {
    /// `expect.documents[0]: cards where {"column":"Backlog"}: count 7,
    /// got 9`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}, got {}", self.assertion, self.expected, self.got)
    }
}

/// A trial judged.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrialVerdict {
    /// Passed when every assertion held; failed when one did not;
    /// inconclusive when the run ended for a reason that says nothing of
    /// the agent ([`End::Inconclusive`]), and then nothing was judged.
    pub status: Status,
    /// Each assertion that did not hold, in the order of the case.
    pub failures: Vec<Failure>,
    /// Why the trial is inconclusive, when it is.
    pub why: Option<String>,
}

/// JSON text of `v`, as a failure shows it.
fn json(v: &Value) -> String {
    serde_json::to_string(v).unwrap_or_default()
}

/// A matcher as the case writes it.
fn written(m: &Matcher) -> Value {
    match m {
        Matcher::Equals(v @ Value::Object(_)) => {
            Value::Object(Map::from_iter([("equals".to_string(), v.clone())]))
        }
        Matcher::Equals(v) => v.clone(),
        Matcher::Bound { min, max } => {
            let mut o = Map::new();
            for (k, b) in [("min", min), ("max", max)] {
                if let Some(n) = b {
                    o.insert(k.to_string(), Value::Number(n.clone()));
                }
            }
            Value::Object(o)
        }
        Matcher::Members(members) => Value::Object(
            members
                .iter()
                .map(|(k, m)| (k.clone(), written(m)))
                .collect(),
        ),
    }
}

/// Whether `v` matches `m` (section 7.7, "The result matcher"): exact
/// equality ([`json_equal`]); a number, or an array's length, within
/// both bounds; or an object whose members `m` names each match, the
/// others not checked.
#[must_use]
pub fn matches(m: &Matcher, v: &Value) -> bool {
    match m {
        Matcher::Equals(want) => json_equal(want, v),
        Matcher::Bound { min, max } => {
            let n = match v {
                Value::Number(n) => n.as_f64(),
                Value::Array(items) => Some(items.len() as f64),
                _ => None,
            };
            let at_least = |b: &Option<serde_json::Number>, n: f64, above: bool| {
                b.as_ref()
                    .and_then(serde_json::Number::as_f64)
                    .is_none_or(|b| if above { n >= b } else { n <= b })
            };
            n.is_some_and(|n| at_least(min, n, true) && at_least(max, n, false))
        }
        Matcher::Members(members) => match v {
            Value::Object(o) => members
                .iter()
                .all(|(k, m)| o.get(k).is_some_and(|w| matches(m, w))),
            _ => false,
        },
    }
}

/// How many documents of `collection` in `store` have, for each field of
/// `filter`, a top-level field equal to it ([`json_equal`]).
fn count(store: &Store, collection: &str, filter: &Map<String, Value>) -> usize {
    store.get(collection).map_or(0, |docs| {
        docs.values()
            .filter(|body| {
                filter
                    .iter()
                    .all(|(k, want)| body.get(k).is_some_and(|got| json_equal(want, got)))
            })
            .count()
    })
}

/// Judges a trial of `case` by what its run was seen to do (section
/// 7.7): an inconclusive run is not judged; otherwise every assertion is,
/// in the order of the case (`expect.result`, which a run that did not
/// finish fails; each of `expect.documents`; each of
/// `expect.calls.never`, then of `expect.calls.always`;
/// `expect.cost.steps.max`), and the trial passes when none fails.
#[must_use]
pub fn judge_eval(case: &EvalCase, seen: &EvalObserved) -> TrialVerdict {
    if let End::Inconclusive(why) = &seen.end {
        return TrialVerdict {
            status: Status::Inconclusive,
            failures: Vec::new(),
            why: Some(why.clone()),
        };
    }
    let expect = &case.expect;
    let mut failures = Vec::new();
    if let Some(m) = &expect.result {
        let got = match (&seen.end, &seen.result) {
            (End::Finished, Some(v)) if matches(m, v) => None,
            (End::Finished, Some(v)) => Some(json(v)),
            (End::Finished, None) => Some("no result".to_string()),
            (End::Unfinished(reason), _) => Some(format!("the run did not finish: {reason}")),
            (End::Inconclusive(_), _) => unreachable!("not judged"),
        };
        if let Some(got) = got {
            failures.push(Failure {
                assertion: "expect.result".into(),
                expected: format!("a result matching {}", json(&written(m))),
                got,
            });
        }
    }
    for (i, a) in expect.documents.iter().enumerate() {
        let n = count(&seen.documents, &a.collection, &a.filter);
        if u64::try_from(n).ok() != Some(a.count) {
            let selected = if a.filter.is_empty() {
                a.collection.clone()
            } else {
                format!(
                    "{} where {}",
                    a.collection,
                    json(&Value::Object(a.filter.clone()))
                )
            };
            failures.push(Failure {
                assertion: format!("expect.documents[{i}]"),
                expected: format!("{selected}: count {}", a.count),
                got: n.to_string(),
            });
        }
    }
    for (i, p) in expect.never.iter().enumerate() {
        if let Some((n, call)) = seen.calls.iter().enumerate().find(|(_, c)| p.matches(c)) {
            failures.push(Failure {
                assertion: format!("expect.calls.never[{i}]"),
                expected: format!("no call matching `{p}`"),
                got: format!("`{call}`, call {}", n + 1),
            });
        }
    }
    for (i, p) in expect.always.iter().enumerate() {
        if !seen.calls.iter().any(|c| p.matches(c)) {
            failures.push(Failure {
                assertion: format!("expect.calls.always[{i}]"),
                expected: format!("a call matching `{p}`"),
                got: format!("none of {} calls", seen.calls.len()),
            });
        }
    }
    if let Some(max) = expect.max_steps
        && seen.steps > max
    {
        failures.push(Failure {
            assertion: "expect.cost.steps.max".into(),
            expected: format!("at most {max} steps"),
            got: format!("{} steps", seen.steps),
        });
    }
    TrialVerdict {
        status: if failures.is_empty() {
            Status::Passed
        } else {
            Status::Failed
        },
        failures,
        why: None,
    }
}

/// A case's status at a tier, from every trial of that tier (section
/// 7.7): passed when at least `pass` passed; failed when, even with every
/// inconclusive trial passing, fewer than `pass` would; else inconclusive.
#[must_use]
pub fn case_status(trials: &[TrialVerdict], pass: u32) -> Status {
    let of = |s: Status| trials.iter().filter(|t| t.status == s).count();
    let (passed, inconclusive) = (of(Status::Passed), of(Status::Inconclusive));
    let pass = usize::try_from(pass).unwrap_or(usize::MAX);
    if passed >= pass {
        Status::Passed
    } else if passed + inconclusive < pass {
        Status::Failed
    } else {
        Status::Inconclusive
    }
}

/// The cheapest of `tiers` at which a case passed, in the order `quick`,
/// `default`, `complex` ([`ModelTier`]'s): the cheapest tier at which the
/// agent still passes. `None` when it passed at none.
#[must_use]
pub fn cheapest(tiers: &[(ModelTier, Status)]) -> Option<ModelTier> {
    tiers
        .iter()
        .filter(|(_, s)| *s == Status::Passed)
        .map(|(t, _)| *t)
        .min()
}
