//! How a case's outcome is judged (the Pack API reference, section 7.4):
//! exact JSON equality, the documents' difference, and the verdict of
//! one case. Pure: what a case's call did is its caller's to observe.

use crate::entries::{Documents, LibraryTest, Outcome, Store};
use serde_json::{Map, Value};
use std::collections::BTreeMap;

/// Whether `a` and `b` are equal as section 7.4 says: the same JSON
/// type, and two numbers equal as IEEE 754 doubles (`1` equals `1.0`),
/// two strings with the same code points, two arrays of the same length
/// equal element by element, two objects with the same set of keys and
/// equal values under each, in any order. A key whose value is `null`
/// is not the same as a key left out.
#[must_use]
pub fn json_equal(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Null, Value::Null) => true,
        (Value::Bool(x), Value::Bool(y)) => x == y,
        (Value::Number(x), Value::Number(y)) => x.as_f64() == y.as_f64(),
        (Value::String(x), Value::String(y)) => x == y,
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(x, y)| json_equal(x, y))
        }
        (Value::Object(x), Value::Object(y)) => objects_equal(x, y),
        _ => false,
    }
}

fn objects_equal(x: &Map<String, Value>, y: &Map<String, Value>) -> bool {
    x.len() == y.len()
        && x.iter()
            .all(|(k, v)| y.get(k).is_some_and(|w| json_equal(v, w)))
}

/// A document whose body differs between what a case expects and what
/// the store holds.
#[derive(Clone, Debug, PartialEq)]
pub struct Differ {
    /// `<collection>/<id>`.
    pub path: String,
    pub expected: Map<String, Value>,
    pub got: Map<String, Value>,
}

/// The difference between the store a case expects and the one its call
/// left, each list in path order. Empty when they are equal.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DocsDiff {
    /// The paths of documents expected and not held.
    pub missing: Vec<String>,
    /// The paths of documents held and not expected.
    pub unexpected: Vec<String>,
    /// The documents held under another body.
    pub differ: Vec<Differ>,
}

impl DocsDiff {
    /// Whether the two stores are equal.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.missing.is_empty() && self.unexpected.is_empty() && self.differ.is_empty()
    }
}

/// Each document of `store` by its path, `<collection>/<id>`: a
/// collection that holds no document is left out.
fn by_path(store: &Store) -> BTreeMap<String, &Map<String, Value>> {
    store
        .iter()
        .flat_map(|(c, docs)| {
            docs.iter()
                .map(move |(id, body)| (format!("{c}/{id}"), body))
        })
        .collect()
}

/// How the store `got` differs from `expected` (section 7.4): by
/// document path, bodies compared by [`json_equal`], versions not at
/// all, and a collection that holds no document the same as one left
/// out.
#[must_use]
pub fn documents_diff(expected: &Store, got: &Store) -> DocsDiff {
    let (want, have) = (by_path(expected), by_path(got));
    let mut diff = DocsDiff::default();
    for (path, body) in &want {
        match have.get(path) {
            None => diff.missing.push(path.clone()),
            Some(held) if !objects_equal(body, held) => diff.differ.push(Differ {
                path: path.clone(),
                expected: (*body).clone(),
                got: (*held).clone(),
            }),
            Some(_) => {}
        }
    }
    diff.unexpected = have
        .keys()
        .filter(|p| !want.contains_key(*p))
        .cloned()
        .collect();
    diff
}

/// What a case's call was observed to do, on its scratch store.
#[derive(Clone, Debug, PartialEq)]
pub struct Observed {
    /// The value the call answered, or the code and message it failed
    /// with.
    pub outcome: Result<Value, (String, String)>,
    /// The whole store after the call (section 7.4's reading of it).
    pub documents: Store,
    /// The library's `console.log` lines.
    pub logs: Vec<String>,
    /// Why the case could not be decided, when it could not: it ran out
    /// of CPU or memory (twice), or could not be run (section 9.2).
    pub inconclusive: Option<String>,
}

/// A case's verdict.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Passed,
    /// An assertion did not hold.
    Failed,
    /// The case could not be decided; it is never a failure (section 9.2).
    Inconclusive,
}

/// A case judged (section 7.4).
#[derive(Clone, Debug, PartialEq)]
pub struct Verdict {
    pub status: Status,
    /// What the case expects the call to end with.
    pub expected: Outcome,
    /// What the call ended with.
    pub got: Result<Value, (String, String)>,
    /// How the store differs from what the case expects; empty when the
    /// case does not check the store, or when it is as expected.
    pub documents: DocsDiff,
    /// For a case that did not pass, why, in one sentence.
    pub why: Option<String>,
}

/// Judges `case` by what its call did (section 7.4): it passes when the
/// call's outcome is the expected result, by [`json_equal`], or the
/// expected error code (its message not compared), and, when the case
/// checks the store, the store is the expected one (the seed for
/// `"unchanged"`). An observation that is inconclusive is never judged.
#[must_use]
pub fn judge_case(case: &LibraryTest, observed: &Observed) -> Verdict {
    let mut verdict = Verdict {
        status: Status::Passed,
        expected: case.outcome.clone(),
        got: observed.outcome.clone(),
        documents: DocsDiff::default(),
        why: None,
    };
    if let Some(why) = &observed.inconclusive {
        verdict.status = Status::Inconclusive;
        verdict.why = Some(why.clone());
        return verdict;
    }
    let outcome_holds = match (&case.outcome, &observed.outcome) {
        (Outcome::Result(want), Ok(got)) => json_equal(want, got),
        (Outcome::Error(want), Err((got, _))) => want == got,
        _ => false,
    };
    verdict.documents = match &case.after {
        None => DocsDiff::default(),
        Some(Documents::Unchanged) => documents_diff(&case.documents, &observed.documents),
        Some(Documents::Store(want)) => documents_diff(want, &observed.documents),
    };
    if !outcome_holds {
        let expected = match &case.outcome {
            Outcome::Result(v) => format!("result {v}"),
            Outcome::Error(code) => format!("error {code}"),
        };
        let got = match &observed.outcome {
            Ok(v) => format!("result {v}"),
            Err((code, message)) => format!("error {code}: {message}"),
        };
        verdict.why = Some(format!("expected {expected}, got {got}"));
    } else if !verdict.documents.is_empty() {
        verdict.why = Some("the documents differ from those expected".to_string());
    }
    if verdict.why.is_some() {
        verdict.status = Status::Failed;
    }
    verdict
}
