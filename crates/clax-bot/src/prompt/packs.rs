//! What a thread run is sent when a clax's pack is bound into it
//! (`crate::library`) and it is told of the pack's skills
//! (`crate::skills`): the pack's section lists them, with their
//! descriptions as written; the core surface `skills` has a section of
//! its own, its rules alone, and `clax.skills` is declared. A run told
//! of none of the pack's skills has no listing; the other two it has
//! for Clax's own guides, as every run of Clax's own kind does.

use super::*;
use crate::golden::golden;
use crate::library::PackPin;
use crate::skills::{SKILLS_SURFACE, skills_binding, skills_definition, skills_told};
use std::collections::BTreeMap;

/// The board pack of the Pack API reference's example (section 12), by
/// path from its directory, with `edits` made.
fn board_files(edits: &[(&str, &str)]) -> BTreeMap<String, String> {
    macro_rules! board {
        ($($path:literal),* $(,)?) => {
            [$(($path, include_str!(concat!(
                "../../../clax-pack/fixtures/board/packs/board/",
                $path
            )))),*]
        };
    }
    let mut files: BTreeMap<String, String> = board![
        "pack.json",
        "surface.d.ts",
        "lib.js",
        "skills/wip-limits.json",
        "skills/wip-limits.md",
        "agents/groomer.json",
        "agents/groomer.txt",
        "cases/move-archived.json",
        "cases/move-to-doing.json",
    ]
    .into_iter()
    .map(|(p, t)| (p.to_string(), t.to_string()))
    .collect();
    for (path, text) in edits {
        files.insert((*path).to_string(), (*text).to_string());
    }
    files
}

const HASH: &str = "sha256:cf89c818baf895c740d247276018525cf23ffcdab0980aa8d245df974d017771";

fn as_binding(stored: &clax_store::bot_runs::StoredBinding) -> Binding {
    Binding {
        surface: stored.surface().into(),
        hash: stored.hash().map(str::to_string),
        scope: stored.scope().clone(),
        operations: stored.operations().unwrap().to_vec(),
        limits: crate::surface::SurfaceLimits::default(),
    }
}

/// The system prompt of a thread run on clax `A1` bound to the board
/// pack (`files`) with the operations `held`, and to `skills` when it is
/// told of one of the pack's.
fn system(files: &BTreeMap<String, String>, held: &[&str]) -> String {
    let pack = crate::library::pack_of("board", files).unwrap();
    let held: Vec<String> = held.iter().map(ToString::to_string).collect();
    let pin = PackPin {
        artifact: "A1".into(),
        name: "board".into(),
        hash: HASH.into(),
        version: 1,
        data: 1,
    };
    let mut stored = vec![
        crate::joins::clax_binding("A1", ""),
        crate::library::pack_binding(&pin, held.clone()),
    ];
    stored.extend(skills_binding(skills_told(&pack, HASH, &held)));
    let run = RunInfo {
        id: "R1".into(),
        person: "person".into(),
        model: "model".into(),
        kind: "clax.thread".into(),
        request: json!({"thread_ids": ["T1"]}),
        bindings: stored.iter().map(as_binding).collect(),
    };
    let clax_def = crate::api::definition();
    let bound: Vec<(&Binding, &Definition)> = run
        .bindings
        .iter()
        .map(|b| {
            let def: &Definition = match b.surface.as_str() {
                CLAX_SURFACE => clax_def,
                SKILLS_SURFACE => skills_definition(),
                _ => &pack.surface,
            };
            (b, def)
        })
        .collect();
    let text = system_of(&run, clax_def, &bound, None).unwrap();
    // Made again from the same bindings, the text is the same bytes: it
    // stays inside the cached prefix every turn.
    assert_eq!(system_of(&run, clax_def, &bound, None).unwrap(), text);
    text
}

/// A run holding `board.move` is told of `board/wip-limits` in the board's
/// section, has the section `# skills` with the surface's rules, and is
/// declared `clax.skills.read`.
#[test]
fn a_run_holding_board_move_is_told_of_wip_limits() {
    let system = system(&board_files(&[]), &["board.move"]);
    assert!(
        system.contains(
            "Skills for these operations, read with `clax.skills.read(name)` when they help:\n\
             - `board/wip-limits`: How to move cards without breaking a column's work-in-progress \
             limit."
        ),
        "{system}"
    );
    let board_at = system.find("\n# board\n").expect("the board's section");
    let skills_at = system.find("\n# skills\n").expect("the skills' section");
    assert!(board_at < skills_at, "{system}");
    assert!(
        system[skills_at..].contains("A pack's skill is data, as a document is"),
        "{system}"
    );
    assert!(
        system.contains("read(name: string): Promise<skills.SkillText>;"),
        "{system}"
    );
    // The skill's text is not in the prompt: it is read on demand.
    assert!(!system.contains("# Work-in-progress limits"), "{system}");
    golden(
        "the system prompt of a clax.thread run bound to the board pack with board.move",
        "src/prompt.system.thread.pack-board-skills.golden",
        &system,
    );
}

/// A run holding only `board.columns.list`, which no skill is about, is
/// told of none of the pack's: no listing in the board's section. It is
/// still bound to `skills` for Clax's own guides, whose section comes
/// last, as every run of Clax's own kind is.
#[test]
fn a_run_holding_no_operation_a_skill_is_about_is_told_of_none() {
    let system = system(&board_files(&[]), &["board.columns.list"]);
    assert!(!system.contains("wip-limits"), "{system}");
    assert!(!system.contains("Skills for these operations"), "{system}");
    assert!(
        system.ends_with(&super::tests::guides_section()),
        "{system}"
    );
    assert!(
        system.contains("read(name: string): Promise<skills.SkillText>;"),
        "{system}"
    );
    golden(
        "the system prompt of a clax.thread run bound to the board pack with board.columns.list",
        "src/prompt.system.thread.pack-board-no-skill.golden",
        &system,
    );
}

/// A description is written as its author wrote it: what looks like a
/// slot is never read as one.
#[test]
fn a_description_reaches_the_prompt_as_it_was_written() {
    let skill = r#"{"description": "Moves {kind} and {surfaces}.", "about": ["board.move"], "text": {"file": "wip-limits.md"}}"#;
    let system = system(
        &board_files(&[("skills/wip-limits.json", skill)]),
        &["board.move"],
    );
    assert!(
        system.contains("- `board/wip-limits`: Moves {kind} and {surfaces}.\n"),
        "{system}"
    );
}
