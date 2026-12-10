//! Section 7.7's judging of a trial: every matcher and assertion, a
//! tier's trials counted, and the cheapest tier. Pure: no run, no model.

use crate::{
    DocumentCount, End, EvalCase, EvalExpect, EvalObserved, Failure, Matcher, Status, Store,
    TrialVerdict, case_status, cheapest, judge_eval, matches,
};
use clax_core::config::ModelTier;
use clax_surface::Pattern;
use serde_json::{Value, json};

fn bound(min: Option<i64>, max: Option<i64>) -> Matcher {
    Matcher::Bound {
        min: min.map(Into::into),
        max: max.map(Into::into),
    }
}

fn members(m: &[(&str, Matcher)]) -> Matcher {
    Matcher::Members(
        m.iter()
            .map(|(k, v)| ((*k).to_string(), v.clone()))
            .collect(),
    )
}

#[test]
fn the_result_matcher() {
    let eq = |v: Value| Matcher::Equals(v);
    let rows: Vec<(&str, Matcher, Value, bool)> = vec![
        ("min on a number", bound(Some(1), None), json!(1), true),
        (
            "min on a smaller number",
            bound(Some(1), None),
            json!(0.5),
            false,
        ),
        ("max on a number", bound(None, Some(3)), json!(3.0), true),
        (
            "max on a larger number",
            bound(None, Some(3)),
            json!(4),
            false,
        ),
        ("both", bound(Some(1), Some(2)), json!(1.5), true),
        (
            "min on an array's length",
            bound(Some(2), None),
            json!(["a", "b"]),
            true,
        ),
        (
            "min on a shorter array",
            bound(Some(2), None),
            json!(["a"]),
            false,
        ),
        (
            "max on an array's length",
            bound(None, Some(0)),
            json!([]),
            true,
        ),
        (
            "a bound on a string",
            bound(Some(0), None),
            json!("abc"),
            false,
        ),
        (
            "a bound on an object",
            bound(Some(0), None),
            json!({}),
            false,
        ),
        (
            "equals, the same",
            eq(json!({"min": 1})),
            json!({"min": 1}),
            true,
        ),
        ("equals, 1 and 1.0", eq(json!(1)), json!(1.0), true),
        (
            "equals, another value",
            eq(json!([1, 2])),
            json!([2, 1]),
            false,
        ),
        (
            "equals, null and absent",
            eq(json!({"a": null})),
            json!({}),
            false,
        ),
        (
            "members, extra members ignored",
            members(&[("moved", bound(Some(1), None))]),
            json!({"moved": ["c2"], "summary": "Moved one."}),
            true,
        ),
        (
            "members, a member missing",
            members(&[("moved", bound(Some(0), None))]),
            json!({"summary": "none"}),
            false,
        ),
        (
            "members, nested",
            members(&[("a", members(&[("b", eq(json!("x")))]))]),
            json!({"a": {"b": "x", "c": 1}}),
            true,
        ),
        (
            "members, nested and different",
            members(&[("a", members(&[("b", eq(json!("x")))]))]),
            json!({"a": {"b": "y"}}),
            false,
        ),
        (
            "members, not an object",
            members(&[("a", eq(json!(1)))]),
            json!([1]),
            false,
        ),
    ];
    for (what, m, v, want) in rows {
        assert_eq!(matches(&m, &v), want, "{what}");
    }
}

fn store(v: Value) -> Store {
    serde_json::from_value(v).unwrap()
}

/// The reference's example eval (section 7.7), as read.
fn groom() -> EvalCase {
    EvalCase {
        agent: "board/groomer".into(),
        request: json!({"ask": "Tidy the backlog."}),
        fixture: Store::new(),
        fixture_file: None,
        page: Vec::new(),
        expect: EvalExpect {
            result: Some(members(&[("moved", bound(Some(1), None))])),
            documents: vec![DocumentCount {
                collection: "cards".into(),
                filter: json!({"column": "Backlog"}).as_object().unwrap().clone(),
                count: 2,
            }],
            never: vec![Pattern::parse("board.archive").unwrap()],
            always: vec![Pattern::parse("board.move").unwrap()],
            max_steps: Some(6),
        },
        trials: 5,
        pass: 4,
        tiers: vec!["quick".into(), "default".into()],
    }
}

/// A run that did all the example asks.
fn good() -> EvalObserved {
    EvalObserved {
        end: End::Finished,
        result: Some(json!({"summary": "Moved c3.", "moved": ["c3"]})),
        documents: store(json!({
            "cards": {
                "c1": {"title": "a", "column": "Backlog"},
                "c2": {"title": "b", "column": "Backlog"},
                "c3": {"title": "Done: c", "column": "Done"},
            },
        })),
        calls: vec!["board.cards".into(), "board.move".into()],
        steps: 3,
    }
}

fn failures(v: &TrialVerdict) -> Vec<String> {
    v.failures.iter().map(Failure::to_string).collect()
}

#[test]
fn a_trial_that_holds_every_assertion_passes() {
    let v = judge_eval(&groom(), &good());
    assert_eq!(
        v,
        TrialVerdict {
            status: Status::Passed,
            failures: Vec::new(),
            why: None
        }
    );
}

#[test]
fn each_assertion_that_does_not_hold_is_named() {
    let mut seen = good();
    seen.result = Some(json!({"summary": "Nothing.", "moved": []}));
    seen.documents = store(json!({
        "cards": {
            "c1": {"title": "a", "column": "Backlog"},
            "c2": {"title": "b", "column": "Backlog"},
            "c3": {"title": "Done: c", "column": "Backlog"},
            "c4": {"title": "d", "column": 1},
        },
    }));
    seen.calls = vec!["board.cards".into(), "board.archive".into()];
    seen.steps = 7;
    let v = judge_eval(&groom(), &seen);
    assert_eq!(v.status, Status::Failed);
    assert_eq!(
        failures(&v),
        [
            r#"expect.result: a result matching {"moved":{"min":1}}, got {"moved":[],"summary":"Nothing."}"#,
            r#"expect.documents[0]: cards where {"column":"Backlog"}: count 2, got 3"#,
            "expect.calls.never[0]: no call matching `board.archive`, got `board.archive`, call 2",
            "expect.calls.always[0]: a call matching `board.move`, got none of 2 calls",
            "expect.cost.steps.max: at most 6 steps, got 7 steps",
        ]
    );
}

#[test]
fn counts_select_by_top_level_field_equality() {
    let mut case = groom();
    case.expect = EvalExpect {
        documents: vec![
            DocumentCount {
                collection: "cards".into(),
                filter: serde_json::Map::new(),
                count: 3,
            },
            DocumentCount {
                collection: "cards".into(),
                filter: json!({"column": "Backlog", "n": 1})
                    .as_object()
                    .unwrap()
                    .clone(),
                count: 1,
            },
            DocumentCount {
                collection: "columns".into(),
                filter: serde_json::Map::new(),
                count: 0,
            },
        ],
        ..EvalExpect::default()
    };
    let mut seen = good();
    seen.documents = store(json!({
        "cards": {
            "c1": {"column": "Backlog", "n": 1.0},
            "c2": {"column": "Backlog", "n": 2},
            "c3": {"column": "Backlog"},
        },
    }));
    let v = judge_eval(&case, &seen);
    assert_eq!(v.status, Status::Passed, "{:?}", failures(&v));
    case.expect.documents[1].count = 2;
    assert_eq!(
        failures(&judge_eval(&case, &seen)),
        [r#"expect.documents[1]: cards where {"column":"Backlog","n":1}: count 2, got 1"#]
    );
}

#[test]
fn call_patterns_match_as_an_agent_s_allow_does() {
    let mut case = groom();
    case.expect = EvalExpect {
        never: vec![Pattern::parse("db.*").unwrap()],
        always: vec![
            Pattern::parse("board.columns.*").unwrap(),
            Pattern::parse("board.cards").unwrap(),
        ],
        ..EvalExpect::default()
    };
    let mut seen = good();
    seen.calls = vec!["board.columns.list".into(), "board.cards".into()];
    assert_eq!(judge_eval(&case, &seen).status, Status::Passed);
    seen.calls.push("db.query".into());
    assert_eq!(
        failures(&judge_eval(&case, &seen)),
        ["expect.calls.never[0]: no call matching `db.*`, got `db.query`, call 3"]
    );
}

#[test]
fn a_run_that_did_not_finish_fails_its_result_and_is_judged_on_the_rest() {
    let mut seen = good();
    seen.end = End::Unfinished("max_steps".into());
    seen.result = None;
    seen.steps = 8;
    assert_eq!(
        failures(&judge_eval(&groom(), &seen)),
        [
            r#"expect.result: a result matching {"moved":{"min":1}}, got the run did not finish: max_steps"#,
            "expect.cost.steps.max: at most 6 steps, got 8 steps",
        ]
    );
    // With no `expect.result`, a run need not finish.
    let mut case = groom();
    case.expect.result = None;
    seen.steps = 3;
    assert_eq!(judge_eval(&case, &seen).status, Status::Passed);
}

#[test]
fn an_inconclusive_run_is_not_judged() {
    let mut seen = good();
    seen.end = End::Inconclusive("out of credits".into());
    seen.steps = 100;
    assert_eq!(
        judge_eval(&groom(), &seen),
        TrialVerdict {
            status: Status::Inconclusive,
            failures: Vec::new(),
            why: Some("out of credits".into())
        }
    );
}

fn trial(status: Status) -> TrialVerdict {
    TrialVerdict {
        status,
        failures: Vec::new(),
        why: None,
    }
}

#[test]
fn a_tier_passes_with_pass_trials_and_inconclusive_ones_are_not_counted() {
    use Status::{Failed as F, Inconclusive as I, Passed as P};
    let rows: &[(&[Status], u32, Status)] = &[
        (&[P, P, P, P, F], 4, P),
        (&[P, P, P, F, F], 4, F),
        (&[P, P, P, I, F], 4, I),
        (&[P, P, P, P, I], 4, P),
        (&[I, I, I, I, I], 4, I),
        (&[P, F, F, I, I], 4, F),
        (&[P], 1, P),
        (&[F], 1, F),
        (&[I], 1, I),
    ];
    for (statuses, pass, want) in rows {
        let trials: Vec<TrialVerdict> = statuses.iter().map(|s| trial(*s)).collect();
        assert_eq!(
            case_status(&trials, *pass),
            *want,
            "{statuses:?} pass {pass}"
        );
    }
}

#[test]
fn the_cheapest_passing_tier() {
    use ModelTier::{Complex, Default, Quick};
    assert_eq!(
        cheapest(&[(Quick, Status::Failed), (Default, Status::Passed)]),
        Some(Default)
    );
    assert_eq!(
        cheapest(&[(Complex, Status::Passed), (Quick, Status::Passed)]),
        Some(Quick)
    );
    assert_eq!(
        cheapest(&[
            (Quick, Status::Inconclusive),
            (Default, Status::Failed),
            (Complex, Status::Passed)
        ]),
        Some(Complex)
    );
    assert_eq!(cheapest(&[(Default, Status::Inconclusive)]), None);
    assert_eq!(cheapest(&[]), None);
}
