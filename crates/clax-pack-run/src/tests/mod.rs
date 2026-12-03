//! The crate's unit tests: a library's declaration, the journal's places
//! and the library host, driven call by call with no engine.

use clax_pack::{Settings, ValidPack};
use clax_surface::Reserved;
use serde_json::Value;
use std::collections::BTreeMap;

mod build;
mod declaration;
mod host;
mod journal;
mod trials;

/// The reference's example clax as files (`crates/clax-pack/fixtures/board`).
fn board_files() -> BTreeMap<String, Vec<u8>> {
    macro_rules! file {
        ($p:literal) => {
            (
                $p.to_string(),
                include_bytes!(concat!("../../../clax-pack/fixtures/board/", $p)).to_vec(),
            )
        };
    }
    BTreeMap::from([
        file!("clax.json"),
        file!("packs/board/pack.json"),
        file!("packs/board/surface.d.ts"),
        file!("packs/board/lib.js"),
        file!("packs/board/skills/wip-limits.json"),
        file!("packs/board/skills/wip-limits.md"),
        file!("packs/board/agents/groomer.json"),
        file!("packs/board/agents/groomer.txt"),
        file!("packs/board/cases/move-archived.json"),
        file!("packs/board/cases/move-to-doing.json"),
    ])
}

/// The board pack with its `needs.db` read and write patterns `read` and
/// `write`, checked.
fn board_needing(read: &[&str], write: &[&str]) -> ValidPack {
    let mut files = board_files();
    let manifest = String::from_utf8(files["packs/board/pack.json"].clone()).unwrap();
    let from = r#""read": ["cards", "columns"], "write": ["cards", "columns"]"#;
    assert!(manifest.contains(from));
    let to = format!(
        r#""read": {}, "write": {}"#,
        serde_json::to_string(read).unwrap(),
        serde_json::to_string(write).unwrap()
    );
    files.insert(
        "packs/board/pack.json".into(),
        manifest.replacen(from, &to, 1).into_bytes(),
    );
    let report = clax_pack::check(&files, &Settings::default(), &Reserved::of(&[]));
    assert!(report.ok(), "{:#?}", report.refusals);
    report.valid.into_iter().next().unwrap()
}

/// A seed (section 7.2) from its JSON.
fn seed(v: Value) -> clax_pack::Store {
    serde_json::from_value(v).unwrap()
}
