//! An agent and its variants resolved against the files recorded
//! (reference 5.5, 6.5 and 11.2), on the reference's `board` pack and its
//! variant `triage-mine`.

use super::{board, replaced};
use crate::pack_agents::{Environment, StartCode, agent_of_hash, resolve};
use crate::variant::check_write;
use crate::{Limits, Settings, Variant};
use clax_core::config::ModelTier;
use clax_surface::Reserved;
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// The board pack's files as the store records them: by path from its
/// directory, as text, with `edits` (a path and its new text).
fn kept(edits: &[(&str, String)]) -> BTreeMap<String, String> {
    let mut files: BTreeMap<String, String> = board()
        .into_iter()
        .filter_map(|(p, b)| {
            let rel = p.strip_prefix("packs/board/")?.to_string();
            Some((rel, String::from_utf8(b).unwrap()))
        })
        .collect();
    for (path, text) in edits {
        files.insert((*path).to_string(), text.clone());
    }
    files
}

fn env() -> Environment {
    Environment {
        tiers: ModelTier::ALL.to_vec(),
        max_steps: 40,
        max_run_credits: 200,
        max_run_minutes: 30,
    }
}

fn variant(body: Value) -> Variant {
    check_write("clax:agents", "triage-mine", &body, &Settings::default())
        .unwrap()
        .unwrap()
}

/// The groomer, from `files`.
fn groomer(files: &BTreeMap<String, String>) -> crate::pack_agents::ApprovedAgent {
    agent_of_hash(
        "board",
        "groomer",
        files,
        &Reserved::of(&[]),
        &Settings::default(),
    )
    .unwrap()
    .unwrap()
}

const TRIAGE: &str = "clax:agents/triage-mine";

#[test]
fn the_groomer_holds_what_its_kind_and_its_allow_both_match() {
    let files = kept(&[]);
    let g = groomer(&files);
    assert!(g.words.starts_with("You groom the board."), "{}", g.words);
    assert_eq!(
        g.sha256,
        clax_core::audit::sha256_hex(files["agents/groomer.json"].as_bytes())
    );
    let r = resolve("board/groomer", &g, None, &env()).unwrap();
    assert_eq!(r.kind, "task");
    let b = ["board.cards", "board.move", "board.columns.list"];
    assert_eq!(r.base_ops, b);
    assert_eq!(r.ops, b);
    assert_eq!(r.tier, ModelTier::Quick);
    assert_eq!(r.limits.max_steps, Some(8));
}

/// The words are read from the file the agent names: an edit of that
/// file changes them though the agent file's own hash stays.
#[test]
fn words_written_in_a_file_are_that_file_s() {
    let edited = "You groom nothing.\n".to_string();
    let g = groomer(&kept(&[("agents/groomer.txt", edited.clone())]));
    assert_eq!(g.words, edited);
    assert_eq!(g.sha256, groomer(&kept(&[])).sha256);
}

#[test]
fn no_such_agent_file_is_none() {
    let none = agent_of_hash(
        "board",
        "nobody",
        &kept(&[]),
        &Reserved::of(&[]),
        &Settings::default(),
    )
    .unwrap();
    assert!(none.is_none());
}

#[test]
fn a_base_pattern_the_kind_does_not_cover_adds_nothing() {
    // The kind allows `board.cards` and `board.move` alone; the groomer
    // asks for `board.columns.list` too, which the kind does not cover.
    let surface = replaced(
        "packs/board/surface.d.ts",
        "@allow board.*",
        "@allow board.cards board.move",
    );
    let files = kept(&[("surface.d.ts", surface)]);
    let r = resolve("board/groomer", &groomer(&files), None, &env()).unwrap();
    assert_eq!(r.base_ops, ["board.cards", "board.move"]);
    // A variant that names it is stale: it matches nothing of B.
    let v = variant(json!({"base": "board/groomer", "allow": ["board.columns.*"]}));
    let e = resolve(
        "board/groomer",
        &groomer(&files),
        Some((TRIAGE, &v)),
        &env(),
    )
    .unwrap_err();
    assert_eq!(e.code, StartCode::AgentStale);
    assert!(e.message.contains("`board.columns.*`"), "{e}");
}

#[test]
fn triage_mine_narrows_its_base() {
    let files = kept(&[]);
    let v = variant(json!({
        "base": "board/groomer",
        "allow": ["board.cards", "board.move"],
        "model": "quick",
        "limits": { "max_steps": 4 },
        "words": "Only look at the Backlog column. Never move cards out of Done."
    }));
    let r = resolve(
        "board/groomer",
        &groomer(&files),
        Some((TRIAGE, &v)),
        &env(),
    )
    .unwrap();
    assert_eq!(
        r.base_ops,
        ["board.cards", "board.move", "board.columns.list"]
    );
    assert_eq!(r.ops, ["board.cards", "board.move"]);
    assert_eq!((r.tier, r.limits.max_steps), (ModelTier::Quick, Some(4)));
}

/// The groomer with `start` set to `level` in its file (left out for
/// `None`).
fn groomer_starting_at(level: Option<&str>) -> crate::pack_agents::ApprovedAgent {
    let mut file: Value = serde_json::from_str(&kept(&[])["agents/groomer.json"]).unwrap();
    match level {
        Some(l) => file["start"] = json!(l),
        None => {
            file.as_object_mut().unwrap().remove("start");
        }
    }
    groomer(&kept(&[("agents/groomer.json", file.to_string())]))
}

#[test]
fn an_agent_s_start_level_is_its_file_s_and_owner_when_left_out() {
    use clax_core::db::Level;
    assert_eq!(groomer_starting_at(None).agent.start, Level::Owner);
    let r = resolve("board/groomer", &groomer_starting_at(None), None, &env()).unwrap();
    assert_eq!(r.start, Level::Owner);
    for (name, level) in [
        ("public", Level::Public),
        ("view", Level::View),
        ("interact", Level::Interact),
        ("admin", Level::Admin),
        ("owner", Level::Owner),
    ] {
        let g = groomer_starting_at(Some(name));
        assert_eq!(g.agent.start, level, "{name}");
        assert_eq!(
            resolve("board/groomer", &g, None, &env()).unwrap().start,
            level
        );
    }
}

/// A variant may raise the level that starts it and never lower it: a
/// variant's `start` at or above its base's is the run's; below it,
/// `agent_widens`; left out, the base's.
#[test]
fn a_variant_may_raise_its_start_level_and_never_lower_it() {
    use clax_core::db::Level;
    let g = groomer_starting_at(Some("interact"));
    let start = |body: Value| resolve("board/groomer", &g, Some((TRIAGE, &variant(body))), &env());
    assert_eq!(
        start(json!({"base": "board/groomer"})).unwrap().start,
        Level::Interact
    );
    for (raised, level) in [
        ("interact", Level::Interact),
        ("admin", Level::Admin),
        ("owner", Level::Owner),
    ] {
        let r = start(json!({"base": "board/groomer", "start": raised})).unwrap();
        assert_eq!(r.start, level, "{raised}");
    }
    for lowered in ["view", "public"] {
        let e = start(json!({"base": "board/groomer", "start": lowered})).unwrap_err();
        assert_eq!(e.code, StartCode::AgentWidens, "{lowered}");
        assert_eq!(
            e.message,
            format!(
                "{TRIAGE}: /start: `{lowered}` is below its base's level, `interact`; a variant may raise who starts it, never lower it"
            )
        );
    }
    // A base left at its default, `owner`: no variant lowers it.
    let owner_only = groomer_starting_at(None);
    let e = resolve(
        "board/groomer",
        &owner_only,
        Some((
            TRIAGE,
            &variant(json!({"base": "board/groomer", "start": "admin"})),
        )),
        &env(),
    )
    .unwrap_err();
    assert_eq!(e.code, StartCode::AgentWidens);
}

/// Each refusal of a start, in the reference's rules' order.
#[test]
fn each_refusal_of_a_start() {
    let files = kept(&[]);
    let g = groomer(&files);
    let cases: Vec<(Value, StartCode, &str)> = vec![
        // Rule 2: a pattern that matches nothing the base holds, here an
        // operation of the surface the base does not allow.
        (
            json!({"base": "board/groomer", "allow": ["board.selection"]}),
            StartCode::AgentStale,
            "`board.selection`",
        ),
        // Rule 3: `complex` over the base's `quick`.
        (
            json!({"base": "board/groomer", "model": "complex"}),
            StartCode::AgentWidens,
            "/model",
        ),
        // A tier no Clax has.
        (
            json!({"base": "board/groomer", "model": "fast"}),
            StartCode::InvalidSettings,
            "no model tier `fast`",
        ),
        // Rule 4: above the base's own limit.
        (
            json!({"base": "board/groomer", "limits": {"max_steps": 9}}),
            StartCode::AgentWidens,
            "/limits/max_steps",
        ),
        // Where the base gives none, this Clax's is the bound.
        (
            json!({"base": "board/groomer", "limits": {"max_run_minutes": 31}}),
            StartCode::InvalidSettings,
            "/limits/max_run_minutes: 31 is above this Clax's, 30",
        ),
    ];
    for (body, code, says) in cases {
        let v = variant(body.clone());
        let e = resolve("board/groomer", &g, Some((TRIAGE, &v)), &env()).unwrap_err();
        assert_eq!(e.code, code, "{body}: {e}");
        assert!(e.message.starts_with(TRIAGE), "{e}");
        assert!(e.message.contains(says), "{body}: {e}");
    }
}

#[test]
fn a_base_without_a_limit_lets_a_variant_reach_this_clax_s_and_no_further() {
    let files = kept(&[]);
    let g = groomer(&files);
    let at = variant(json!({"base": "board/groomer", "limits": {"max_run_minutes": 30}}));
    let r = resolve("board/groomer", &g, Some((TRIAGE, &at)), &env()).unwrap();
    assert_eq!(
        r.limits,
        Limits {
            max_steps: Some(8),
            max_run_credits: None,
            max_run_minutes: Some(30),
        }
    );
    let over = variant(json!({"base": "board/groomer", "limits": {"max_run_minutes": 31}}));
    assert_eq!(
        resolve("board/groomer", &g, Some((TRIAGE, &over)), &env())
            .unwrap_err()
            .code,
        StartCode::InvalidSettings
    );
}

#[test]
fn the_base_s_own_tier_and_limits_are_held_to_this_clax() {
    let files = kept(&[]);
    let g = groomer(&files);
    let no_quick = Environment {
        tiers: vec![ModelTier::Default, ModelTier::Complex],
        ..env()
    };
    let e = resolve("board/groomer", &g, None, &no_quick).unwrap_err();
    assert_eq!(e.code, StartCode::InvalidSettings);
    assert!(
        e.message
            .starts_with("board/groomer: /model: this Clax has no model tier `quick`"),
        "{e}"
    );
    let few = Environment {
        max_steps: 5,
        ..env()
    };
    let e = resolve("board/groomer", &g, None, &few).unwrap_err();
    assert_eq!(e.code, StartCode::InvalidSettings);
    assert!(
        e.message
            .contains("/limits/max_steps: 8 is above this Clax's, 5"),
        "{e}"
    );
    // A variant within its base is refused for its base.
    let v = variant(json!({"base": "board/groomer", "limits": {"max_steps": 4}}));
    let e = resolve("board/groomer", &g, Some((TRIAGE, &v)), &few).unwrap_err();
    assert!(e.message.starts_with("board/groomer: "), "{e}");
}

#[test]
fn the_codes_are_the_reference_s() {
    let codes: Vec<&str> = [
        StartCode::UnknownAgent,
        StartCode::AgentStale,
        StartCode::AgentWidens,
        StartCode::InvalidSettings,
    ]
    .iter()
    .map(|c| c.as_str())
    .collect();
    assert_eq!(
        codes,
        [
            "unknown_agent",
            "agent_stale",
            "agent_widens",
            "invalid_settings"
        ]
    );
}
