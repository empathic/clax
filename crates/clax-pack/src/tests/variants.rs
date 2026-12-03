//! A write to `clax:agents` (sections 6.4 and 11.1): each refusal, with
//! its code and place.

use crate::variant::check_write;
use crate::{Code, Place, Settings, Step};
use serde_json::{Value, json};

/// A refusal as the table below writes it.
type Refused = (Step, Code, Place);

fn refused(collection: &str, id: &str, body: &Value, settings: &Settings) -> Refused {
    let f = check_write(collection, id, body, settings).expect_err(&body.to_string());
    assert!(
        f.to_string().starts_with(f.code.as_str()),
        "the message starts with the code: {f}"
    );
    (f.step, f.code, f.at)
}

fn at(p: &str) -> Place {
    Place::Pointer(p.to_string())
}

#[test]
fn each_refusal_of_a_variant_write() {
    let s = Settings::default();
    let long = "w".repeat(clax_surface::wire::PROMPT_BYTES + 1);
    let cases: Vec<(&str, &str, Value, Refused)> = vec![
        (
            "clax:agents/x/notes",
            "a",
            json!({"base": "board/groomer"}),
            (Step::V1, Code::InvalidPath, Place::Whole),
        ),
        (
            "clax:agents",
            "Triage",
            json!({"base": "board/groomer"}),
            (Step::V2, Code::InvalidName, Place::Whole),
        ),
        (
            "clax:agents",
            "a--b",
            json!({"base": "board/groomer"}),
            (Step::V2, Code::InvalidName, Place::Whole),
        ),
        (
            "clax:agents",
            "a",
            json!([]),
            (Step::V3, Code::InvalidField, at("")),
        ),
        (
            "clax:agents",
            "a",
            json!({"base": "groomer"}),
            (Step::V3, Code::InvalidField, at("/base")),
        ),
        (
            "clax:agents",
            "a",
            json!({"base": "board/groomer/x"}),
            (Step::V3, Code::InvalidField, at("/base")),
        ),
        (
            "clax:agents",
            "a",
            json!({"base": null}),
            (Step::V3, Code::InvalidField, at("/base")),
        ),
        (
            "clax:agents",
            "a",
            json!({"base": "board/groomer", "allow": "board.*"}),
            (Step::V3, Code::InvalidField, at("/allow")),
        ),
        (
            "clax:agents",
            "a",
            json!({"base": "board/groomer", "allow": [1]}),
            (Step::V3, Code::InvalidField, at("/allow/0")),
        ),
        (
            "clax:agents",
            "a",
            json!({"base": "board/groomer", "model": "Quick"}),
            (Step::V3, Code::InvalidField, at("/model")),
        ),
        (
            "clax:agents",
            "a",
            json!({"base": "board/groomer", "start": "everyone"}),
            (Step::V3, Code::InvalidField, at("/start")),
        ),
        (
            "clax:agents",
            "a",
            json!({"base": "board/groomer", "limits": {"max_steps": 0}}),
            (Step::V3, Code::InvalidField, at("/limits/max_steps")),
        ),
        (
            "clax:agents",
            "a",
            json!({"base": "board/groomer", "limits": {"max_steps": 4_294_967_296_u64}}),
            (Step::V3, Code::InvalidField, at("/limits/max_steps")),
        ),
        (
            "clax:agents",
            "a",
            json!({"base": "board/groomer", "words": {"file": "x.txt"}}),
            (Step::V3, Code::InvalidField, at("/words")),
        ),
        (
            "clax:agents",
            "a",
            json!({"base": "board/groomer", "words": ""}),
            (Step::V3, Code::InvalidField, at("/words")),
        ),
        // V3 comes before V4: a member of the wrong type is said first.
        (
            "clax:agents",
            "a",
            json!({"model": 1}),
            (Step::V3, Code::InvalidField, at("/model")),
        ),
        (
            "clax:agents",
            "a",
            json!({"allow": []}),
            (Step::V4, Code::MissingField, at("")),
        ),
        (
            "clax:agents",
            "a",
            json!({"base": "board/groomer", "kind": "task"}),
            (Step::V5, Code::UnknownField, at("/kind")),
        ),
        (
            "clax:agents",
            "a",
            json!({"base": "board/groomer", "limits": {"max_tokens": 5}}),
            (Step::V5, Code::UnknownField, at("/limits/max_tokens")),
        ),
        (
            "clax:agents",
            "a",
            json!({"base": "board/groomer", "allow": ["clax.files"]}),
            (Step::V6, Code::InvalidPattern, at("/allow/0")),
        ),
        (
            "clax:agents",
            "a",
            json!({"base": "board/groomer", "allow": ["board.*", "board.*"]}),
            (Step::V7, Code::DuplicateEntry, at("/allow/1")),
        ),
        (
            "clax:agents",
            "a",
            json!({"base": "board/groomer", "words": long}),
            (Step::V8, Code::TooLarge, at("/words")),
        ),
        (
            "clax:agents",
            "a",
            json!({"base": "board/groomer",
                   "allow": (0..129).map(|i| format!("board.op{i}")).collect::<Vec<_>>()}),
            (Step::V8, Code::TooLarge, at("/allow")),
        ),
        (
            "clax:agents",
            "a",
            json!({"base": "board/groomer", "words": "Look \u{202e} here"}),
            (Step::V9, Code::HiddenCharacter, at("/words")),
        ),
    ];
    for (collection, id, body, expected) in cases {
        assert_eq!(
            refused(collection, id, &body, &s),
            expected,
            "{collection} {id} {body}"
        );
    }
}

#[test]
fn a_write_elsewhere_is_not_a_variant_s() {
    let s = Settings::default();
    for collection in ["cards", "clax:agentsx", "clax:other"] {
        assert_eq!(
            check_write(collection, "a", &json!(5), &s),
            Ok(None),
            "{collection}"
        );
    }
    let v = check_write(
        "clax:agents",
        "a",
        &json!({"base": "board/groomer", "allow": []}),
        &s,
    )
    .unwrap()
    .unwrap();
    assert_eq!(v.allow, Some(Vec::new()));
    assert_eq!(v.words, None);
}

#[test]
fn the_store_s_check_covers_variants_alone_and_never_refuses_a_delete() {
    use crate::variant::WriteCheck;
    use clax_core::db::DocCheck;
    let c = WriteCheck::default();
    for (collection, covered) in [
        ("clax:agents", true),
        ("clax:agents/x/notes", true),
        ("clax:agentsx", false),
        ("clax:agent", false),
        ("cards", false),
        ("cards/c1/clax:agents", false),
    ] {
        assert_eq!(c.covers(collection), covered, "{collection}");
    }
    assert_eq!(
        c.check(
            "clax:agents",
            "triage-mine",
            Some(&json!({"base": "board/groomer"}))
        ),
        Ok(())
    );
    let refused = c
        .check(
            "clax:agents",
            "x",
            Some(&json!({"base": "board/groomer", "nope": 1})),
        )
        .unwrap_err();
    assert!(refused.starts_with("unknown_field: /nope: "), "{refused}");
    // A delete is never refused: not for content, not for an ID a write
    // would refuse, not below the collection.
    assert_eq!(c.check("clax:agents", "x", None), Ok(()));
    assert_eq!(c.check("clax:agents", "Not-A-Name", None), Ok(()));
    assert_eq!(c.check("clax:agents/x/notes", "n", None), Ok(()));
    let below = c
        .check("clax:agents/x/notes", "n", Some(&json!({"t": 1})))
        .unwrap_err();
    assert!(below.starts_with("invalid_path: "), "{below}");
}
