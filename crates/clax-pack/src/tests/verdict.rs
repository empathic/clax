//! Section 7.4's comparison: exact JSON equality, the documents'
//! difference and a case's verdict.

use crate::{
    Differ, DocsDiff, Documents, LibraryTest, Observed, Outcome, Status, Store, documents_diff,
    json_equal, judge_case,
};
use serde_json::{Value, json};

fn store(v: Value) -> Store {
    serde_json::from_value(v).unwrap()
}

#[test]
fn numbers_are_equal_as_doubles() {
    assert!(json_equal(&json!(1), &json!(1.0)));
    assert!(json_equal(&json!(-0.0), &json!(0)));
    assert!(!json_equal(&json!(1), &json!(1.5)));
    assert!(!json_equal(&json!(1), &json!("1")));
    assert!(!json_equal(&json!(0), &json!(false)));
}

#[test]
fn objects_compare_by_key_set_in_any_order() {
    let a: Value = serde_json::from_str(r#"{"a": 1, "b": [1, {"c": 2.0}]}"#).unwrap();
    let b: Value = serde_json::from_str(r#"{"b": [1.0, {"c": 2}], "a": 1}"#).unwrap();
    assert!(json_equal(&a, &b));
    assert!(!json_equal(&json!({"a": 1}), &json!({"a": 1, "b": 2})));
    assert!(!json_equal(&json!([1, 2]), &json!([2, 1])));
    assert!(!json_equal(&json!([1]), &json!([1, 1])));
}

#[test]
fn null_is_not_missing() {
    assert!(!json_equal(&json!({"a": null}), &json!({})));
    assert!(json_equal(&json!({"a": null}), &json!({"a": null})));
    assert!(json_equal(&json!(null), &json!(null)));
}

#[test]
fn the_difference_names_missing_unexpected_and_differing_documents() {
    let expected = store(json!({
        "cards": {"c1": {"t": 1}, "c2": {"t": 2}},
        "columns": {"Doing": {"p": 1}}
    }));
    let got = store(json!({
        "cards": {"c1": {"t": 1.0}, "c2": {"t": 3}, "c9": {}},
        "notes": {}
    }));
    assert_eq!(
        documents_diff(&expected, &got),
        DocsDiff {
            missing: vec!["columns/Doing".into()],
            unexpected: vec!["cards/c9".into()],
            differ: vec![Differ {
                path: "cards/c2".into(),
                expected: serde_json::from_value(json!({"t": 2})).unwrap(),
                got: serde_json::from_value(json!({"t": 3})).unwrap(),
            }],
        }
    );
    // An empty collection is a collection left out.
    assert!(documents_diff(&store(json!({"a": {}})), &store(json!({}))).is_empty());
}

fn case(outcome: Outcome, after: Option<Documents>) -> LibraryTest {
    LibraryTest {
        test: "board.move".into(),
        documents: store(json!({"cards": {"c1": {"t": 1}}})),
        args: vec![],
        outcome,
        after,
    }
}

fn observed(outcome: Result<Value, (&str, &str)>, documents: Value) -> Observed {
    Observed {
        outcome: outcome.map_err(|(c, m)| (c.to_string(), m.to_string())),
        documents: store(documents),
        logs: vec![],
        inconclusive: None,
    }
}

#[test]
fn a_case_passes_on_its_result_and_its_documents() {
    let c = case(
        Outcome::Result(json!({"n": 1})),
        Some(Documents::Store(store(json!({"cards": {"c1": {"t": 2}}})))),
    );
    let v = judge_case(
        &c,
        &observed(Ok(json!({"n": 1.0})), json!({"cards": {"c1": {"t": 2}}})),
    );
    assert_eq!(v.status, Status::Passed);
    assert_eq!(v.why, None);
    let v = judge_case(
        &c,
        &observed(Ok(json!({"n": 2})), json!({"cards": {"c1": {"t": 2}}})),
    );
    assert_eq!(v.status, Status::Failed);
    assert_eq!(
        v.why.as_deref(),
        Some(r#"expected result {"n":1}, got result {"n":2}"#)
    );
    let v = judge_case(
        &c,
        &observed(Ok(json!({"n": 1})), json!({"cards": {"c1": {"t": 1}}})),
    );
    assert_eq!(v.status, Status::Failed);
    assert_eq!(v.documents.differ.len(), 1);
}

#[test]
fn an_error_case_compares_the_code_only() {
    let c = case(
        Outcome::Error("not_found".into()),
        Some(Documents::Unchanged),
    );
    let v = judge_case(
        &c,
        &observed(
            Err(("not_found", "any words")),
            json!({"cards": {"c1": {"t": 1}}}),
        ),
    );
    assert_eq!(v.status, Status::Passed);
    let v = judge_case(
        &c,
        &observed(
            Err(("forbidden", "outside")),
            json!({"cards": {"c1": {"t": 1}}}),
        ),
    );
    assert_eq!(v.status, Status::Failed);
    assert_eq!(
        v.why.as_deref(),
        Some("expected error not_found, got error forbidden: outside")
    );
    // "unchanged" is the seed.
    let v = judge_case(&c, &observed(Err(("not_found", "")), json!({})));
    assert_eq!(v.status, Status::Failed);
    assert_eq!(v.documents.missing, vec!["cards/c1".to_string()]);
}

#[test]
fn a_case_without_documents_does_not_check_the_store() {
    let c = case(Outcome::Result(json!(null)), None);
    let v = judge_case(&c, &observed(Ok(json!(null)), json!({"x": {"y": {}}})));
    assert_eq!(v.status, Status::Passed);
}

#[test]
fn an_inconclusive_observation_is_never_judged() {
    let c = case(Outcome::Error("provider_error".into()), None);
    let mut o = observed(Err(("provider_error", "out of CPU")), json!({}));
    o.inconclusive = Some("ran out of CPU twice".into());
    let v = judge_case(&c, &o);
    assert_eq!(v.status, Status::Inconclusive);
    assert_eq!(v.why.as_deref(), Some("ran out of CPU twice"));
}
