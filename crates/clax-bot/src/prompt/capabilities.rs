//! The prompt's section on what a page can do (`# What a page can do`
//! in `src/clax.prompt.md`) held to the capabilities Clax has: the
//! names `docs/contract.md`'s "Runtime capabilities" section lists and
//! those `clax_core::capabilities::GATED` gates. A capability with no
//! line, or a line with no capability, fails; so does a gated one not
//! marked approved, or a guide the section names that Clax does not
//! ship (`crate::skills::builtin`), or one it ships and does not name.

use super::*;
use std::collections::BTreeSet;

/// The capabilities no line is for, each with why: a page ClaxBot makes
/// does not use them.
const NOT_FOR_PAGES: &[(&str, &str)] = &[
    (
        "permissions",
        "needs no declaration: the consent state of the others",
    ),
    ("home", "the Clax app's home screen alone"),
    ("account", "reserved: no runtime serves it"),
    ("self", "an alias of `artifact`"),
];

/// The names between backticks in `text`.
fn ticked(text: &str) -> Vec<&str> {
    text.split('`').skip(1).step_by(2).collect()
}

/// The section's text, between its heading and the next.
fn section() -> &'static str {
    let start = SOURCE
        .find("\n# What a page can do\n")
        .expect("the section");
    let rest = &SOURCE[start + 1..];
    let end = rest[1..].find("\n# ").expect("a section after it") + 1;
    &rest[..end]
}

/// Each capability the section's lines are for, with its line: the
/// names between backticks before a `: ` in each `; `-separated part of
/// a line that starts `- `.
fn lines() -> Vec<(&'static str, &'static str)> {
    let mut out = Vec::new();
    for line in section().lines().filter(|l| l.starts_with("- ")) {
        for part in line[2..].split("; ") {
            if let Some((head, _)) = part.split_once(": ") {
                out.extend(ticked(head).into_iter().map(|name| (name, line)));
            }
        }
    }
    out
}

/// The capabilities `docs/contract.md` lists in "Runtime capabilities":
/// the names between backticks before the first `: ` of each of its
/// top-level bullets.
fn in_the_contract() -> BTreeSet<&'static str> {
    let start = CONTRACT
        .find("\n## Runtime capabilities\n")
        .expect("the section");
    let rest = &CONTRACT[start + 1..];
    let end = rest.find("\n## ").expect("a section after it");
    rest[..end]
        .lines()
        .filter(|l| l.starts_with("- `"))
        .filter_map(|l| l.split_once(": ").map(|(head, _)| head))
        .flat_map(ticked)
        .collect()
}

#[test]
fn every_capability_has_a_line_and_every_line_a_capability() {
    let code: BTreeSet<&str> = in_the_contract()
        .into_iter()
        .chain(clax_core::capabilities::GATED.iter().copied())
        .collect();
    for (name, _) in NOT_FOR_PAGES {
        assert!(code.contains(name), "{name} is no capability: drop it");
    }
    let wanted: BTreeSet<&str> = code
        .iter()
        .copied()
        .filter(|c| NOT_FOR_PAGES.iter().all(|(n, _)| n != c))
        .collect();
    let lines = lines();
    let lined: BTreeSet<&str> = lines.iter().map(|(name, _)| *name).collect();
    let missing: Vec<&&str> = wanted.difference(&lined).collect();
    let extra: Vec<&&str> = lined.difference(&wanted).collect();
    assert!(
        missing.is_empty(),
        "capabilities with no line in clax.prompt.md's \"What a page can do\": {missing:?}"
    );
    assert!(
        extra.is_empty(),
        "lines of \"What a page can do\" for no capability: {extra:?}"
    );
    // A gated capability's line says it waits for approval; no other's
    // does.
    for (name, line) in &lines {
        let gated = clax_core::capabilities::GATED.contains(name);
        assert_eq!(line.contains("(approved)"), gated, "{name}: {line}");
    }
}

/// The guides the section names are the guides Clax ships, each named.
#[test]
fn the_section_names_every_guide_clax_ships_and_no_other() {
    let named: BTreeSet<String> = ticked(section())
        .into_iter()
        .filter(|t| t.starts_with("clax/") && !t.contains('<'))
        .map(str::to_string)
        .collect();
    let shipped: BTreeSet<String> = crate::skills::builtin::GUIDES
        .iter()
        .map(|g| format!("clax/{}", g.name))
        .collect();
    assert_eq!(named, shipped);
}

/// The section opens with the line that says which Clax the run is on,
/// and the two Claxen's prompts differ in that line alone; the goldens
/// pin both (`src/prompt.system.thread.web-none.golden`,
/// `src/prompt.system.thread.hosted.golden`).
#[test]
fn the_section_says_where_the_run_is() {
    let own = system_prompt_at(RequestKind::Thread, WebShape::default(), Here::OWN);
    let hosted = system_prompt_at(RequestKind::Thread, WebShape::default(), Here::HOSTED);
    for (system, here) in [(&own, Here::OWN), (&hosted, Here::HOSTED)] {
        assert!(
            system.contains(&format!("\n# What a page can do\n\n{}\n\n", here.line())),
            "{system}"
        );
    }
    assert_eq!(own.replace(Here::OWN.line(), Here::HOSTED.line()), hosted);
    assert_eq!(own, system_prompt(RequestKind::Thread, WebShape::default()));
    crate::golden::golden(
        "the system prompt of a clax.thread run on a hosted Clax",
        "src/prompt.system.thread.hosted.golden",
        &hosted,
    );
}

/// The line says both facts: hosted or a person's own, and whether
/// `sample` is served; each of the four is its own line, and one that
/// serves none says not to build on it.
#[test]
fn the_line_says_whether_sample_is_served() {
    let all = [false, true].into_iter().flat_map(|hosted| {
        [false, true]
            .into_iter()
            .map(move |sample| Here { hosted, sample })
    });
    let lines: BTreeSet<&str> = all
        .clone()
        .map(|here| {
            let line = here.line();
            assert_eq!(line.contains("is hosted"), here.hosted, "{line}");
            assert_eq!(
                line.contains("It serves `sample` to pages"),
                here.sample,
                "{line}"
            );
            assert_eq!(
                line.contains("serves no `sample` to pages")
                    && line.contains("never build on `sample`"),
                !here.sample,
                "{line}"
            );
            line
        })
        .collect();
    assert_eq!(lines.len(), 4);
}

/// Where a run is comes from its store: hosted as the instance's
/// listeners set it, and `sample` served as the instance's sample
/// provider answers, now.
#[test]
fn where_a_run_is_comes_from_its_store() {
    let dir = tempfile::tempdir().unwrap();
    let store = clax_store::Store::open(&clax_core::Home::at(dir.path().join("ax"))).unwrap();
    assert_eq!(Here::of(&store), Here::OWN);
    store.set_hosted(true);
    assert_eq!(Here::of(&store), Here::HOSTED);
    let served = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
    let s = served.clone();
    store.set_sample_served(move || s.load(std::sync::atomic::Ordering::SeqCst));
    assert_eq!(
        Here::of(&store),
        Here {
            hosted: true,
            sample: true
        }
    );
    served.store(false, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(Here::of(&store), Here::HOSTED);
}
