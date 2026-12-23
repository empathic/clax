//! `needs.db`'s collection patterns: the grammar and the examples of
//! section 3.

use crate::collection::{CollectionPattern, PatternError, covered, private};
use clax_core::db::Rules;

/// Section 3.3's table, each row as written there.
#[test]
fn the_examples_of_section_3_3() {
    let rules = Rules::default();
    for (pattern, path, covers) in [
        ("cards", "cards", true),
        ("cards", "cards/c1/notes", false),
        ("cards", "card", false),
        ("cards/*/notes", "cards/c1/notes", true),
        ("cards/*/notes", "cards/c1/notes/n1/replies", false),
        ("cards/*/notes", "cards/notes", false),
        ("boards/*/columns", "boards/b1/columns", true),
        ("boards/*/columns", "boards/b1/cards", false),
        ("*", "cards", true),
        ("*", "boards/b1/columns", false),
        ("*/*/notes", "cards/c1/notes", true),
        ("*/*/*", "data/users/v_0123456789abcdef012345", false),
        ("Cards", "cards", false),
    ] {
        let p = CollectionPattern::parse(pattern).unwrap();
        assert_eq!(covered(&[p], path, &rules), covers, "{pattern} over {path}");
    }
    // `*/*/*` matches that path as a pattern; the viewer's private
    // documents are what keep it out.
    assert!(
        CollectionPattern::parse("*/*/*")
            .unwrap()
            .matches("data/users/v_0123456789abcdef012345")
    );
    for (pattern, private_path) in [
        ("data/users/*", true),
        ("card*", false),
        ("cards/c1", false),
    ] {
        match CollectionPattern::parse(pattern) {
            Err(PatternError::Private(_)) => assert!(private_path, "{pattern}"),
            Err(PatternError::Invalid(_)) => assert!(!private_path, "{pattern}"),
            Ok(_) => panic!("{pattern} is refused"),
        }
    }
}

#[test]
fn the_grammar_of_section_3_1() {
    for ok in [
        "cards",
        "a/b/c",
        "x~y:z@w+v-u_t.s",
        "*/*/*/*/*/*/*/*/*/*/*/*/*/*/*",
        "data/*/x",
        "*/users/x",
    ] {
        assert!(CollectionPattern::parse(ok).is_ok(), "{ok}");
    }
    let long = "a".repeat(201);
    let huge = vec!["a".repeat(200); 5].join("/") + "/b";
    for bad in [
        "",
        "/cards",
        "cards/",
        "a//b",
        ".",
        "..",
        "a/./b",
        "**",
        "*s",
        "a b",
        "cards/c1",
        "*/*/*/*/*/*/*/*/*/*/*/*/*/*/*/*/*",
        long.as_str(),
        huge.as_str(),
    ] {
        assert!(
            matches!(CollectionPattern::parse(bad), Err(PatternError::Invalid(_))),
            "{bad}"
        );
    }
}

/// A clax's `{self}` rule keeps a library out of the collection at its
/// prefix and of everything below it, as `data/users` is kept.
#[test]
fn a_self_rule_s_prefix_is_never_covered() {
    let caps = serde_json::json!({"db": {"rules": [
        {"path": "notes/{self}", "read": "owner", "write": "owner"},
    ]}});
    let rules = Rules::from_capabilities(&caps).unwrap();
    let all = CollectionPattern::parse("*").unwrap();
    let deep = CollectionPattern::parse("*/*/*").unwrap();
    assert!(private("notes", &rules));
    assert!(private("notes/v1/items", &rules));
    assert!(private("data/users/v1", &rules));
    assert!(!private("cards", &rules));
    assert!(!private("data", &rules));
    assert!(!covered(std::slice::from_ref(&all), "notes", &rules));
    assert!(!covered(
        std::slice::from_ref(&deep),
        "notes/v1/items",
        &rules
    ));
    assert!(covered(
        std::slice::from_ref(&all),
        "notes",
        &Rules::default()
    ));
    assert!(covered(std::slice::from_ref(&all), "cards", &rules));
}
