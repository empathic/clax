//! The crate's tests: the reference's example pack and its hash, each
//! refusal of each rule, `needs.db`'s patterns, the modules and their
//! imports, the page module, and the library runtime's fixture.

use crate::{Place, Refusal, Report, Settings};
use clax_surface::Reserved;
use std::collections::BTreeMap;

mod collections;
mod conformance;
mod example;
mod fixture;
mod hardening;
mod modules;
mod page;
mod refusals;
mod runtime;
mod surface;

/// The Pack API reference, which holds the example pack.
const REFERENCE: &str =
    include_str!("../../../../docs/superpowers/specs/2026-12-14-packs-v0/pack-api.md");

/// Section 10 of the reference, the last.
fn section_10() -> &'static str {
    let start = REFERENCE
        .find("## 10. A complete example")
        .expect("section 10");
    let rest = &REFERENCE[start..];
    let end = rest[1..].find("\n## ").map_or(rest.len(), |e| e + 1);
    &rest[..end]
}

/// The fenced blocks of section 10, each under the heading before it:
/// the heading's text between its first pair of backticks, or the
/// heading itself, and the block's text with the one line feed it ends
/// with.
fn blocks() -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut heading = String::new();
    let mut lines = section_10().lines();
    while let Some(line) = lines.next() {
        if let Some(h) = line.strip_prefix("### ") {
            heading = match h.split('`').nth(1) {
                Some(name) if h.starts_with('`') => name.to_string(),
                _ => h.to_string(),
            };
        } else if line.starts_with("```") {
            let mut text = String::new();
            for inner in lines.by_ref() {
                if inner == "```" {
                    break;
                }
                text.push_str(inner);
                text.push('\n');
            }
            out.push((heading.clone(), text));
        }
    }
    out
}

/// The example clax's files: `clax.json` and the `board` pack, by path
/// from the clax's root.
fn board() -> BTreeMap<String, Vec<u8>> {
    blocks()
        .into_iter()
        .filter(|(h, _)| h == "clax.json" || h.starts_with("packs/board/"))
        .map(|(h, text)| (h, text.into_bytes()))
        .collect()
}

/// The example clax with each of `edits` made: a path and its new text,
/// or `None` to remove the file.
fn edited(edits: &[(&str, Option<&str>)]) -> BTreeMap<String, Vec<u8>> {
    let mut files = board();
    for (path, text) in edits {
        match text {
            Some(t) => files.insert((*path).to_string(), t.as_bytes().to_vec()),
            None => files.remove(*path),
        };
    }
    files
}

/// The example's `pack.json` with `from` replaced by `to`, once.
fn manifest_with(from: &str, to: &str) -> String {
    replaced("packs/board/pack.json", from, to)
}

/// The example's file `path` with `from` replaced by `to`, once.
fn replaced(path: &str, from: &str, to: &str) -> String {
    let text = String::from_utf8(board()[path].clone()).expect("UTF-8");
    assert!(text.contains(from), "{path} holds {from}");
    text.replacen(from, to, 1)
}

/// The check of a clax's packs, beside a Clax whose own surface has no
/// namespace: `clax`, `runs` and `content` are reserved.
fn check(files: &BTreeMap<String, Vec<u8>>, settings: &Settings) -> Report {
    crate::check(files, settings, &Reserved::of(&[]))
}

/// What a check under `settings` refuses, as `(code, file, place)`.
fn found(files: &BTreeMap<String, Vec<u8>>, settings: &Settings) -> Vec<(String, String, Place)> {
    check(files, settings)
        .refusals
        .into_iter()
        .map(|r: Refusal| (r.code.as_str().to_string(), r.file, r.at))
        .collect()
}

fn pointer(p: &str) -> Place {
    Place::Pointer(p.to_string())
}

/// The report of the example clax with `edits`, under the defaults.
fn report(edits: &[(&str, Option<&str>)]) -> Report {
    check(&edited(edits), &Settings::default())
}
