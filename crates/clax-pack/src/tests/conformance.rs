//! The library runtime's conformance fixture (`conformance/page/*.json`),
//! whose calls the bridge's tests run through the page's runtime
//! (`web/bridge/test/pack-conformance.test.ts`), held to this crate:
//!
//! - `constants.json`: the numbers and codes the page's runtime repeats,
//!   those of this crate and of `clax_core` and `clax_surface` here (the
//!   store's and the sandbox's are held in `crates/clax-server`), and the
//!   declaration of a library's `clax` in the manifest notation, which
//!   the page checks inner calls' arguments against;
//! - every other file: packs (`needs`, `deps`, `surface.d.ts`, `lib.js`,
//!   and `modules`, the pack's other modules by path) that pass the
//!   checks, each with the canonical manifest of its surface and the page
//!   module of its library, and `lines` where it has other modules (the
//!   descriptor's `modules`), held equal here to what Clax makes.

use crate::runtime::{
    MAX_CALL_ARGS_BYTES, MAX_CALLS, MAX_RESULT_BYTES, MESSAGE_BYTES, library_definition,
};
use crate::{MAX_CHAIN, Settings};
use clax_surface::Reserved;
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

const FIXTURES: &[(&str, &str)] = &[
    ("deps", include_str!("../../conformance/page/deps.json")),
    ("engine", include_str!("../../conformance/page/engine.json")),
    (
        "modules",
        include_str!("../../conformance/page/modules.json"),
    ),
    ("needs", include_str!("../../conformance/page/needs.json")),
    (
        "one_write",
        include_str!("../../conformance/page/one_write.json"),
    ),
    ("pins", include_str!("../../conformance/page/pins.json")),
    ("settle", include_str!("../../conformance/page/settle.json")),
    ("values", include_str!("../../conformance/page/values.json")),
];

const CONSTANTS: &str = include_str!("../../conformance/page/constants.json");

fn parse(name: &str, text: &str) -> Value {
    serde_json::from_str(text).unwrap_or_else(|e| panic!("conformance/page/{name}.json: {e}"))
}

fn manifest_of(def: &clax_surface::Definition) -> Value {
    serde_json::from_str(&clax_surface::canonical_manifest(def)).unwrap()
}

#[test]
fn the_constants_are_the_crate_s() {
    let c = parse("constants", CONSTANTS);
    assert_eq!(c["max_calls"], json!(MAX_CALLS));
    assert_eq!(c["max_result_bytes"], json!(MAX_RESULT_BYTES));
    assert_eq!(c["max_call_args_bytes"], json!(MAX_CALL_ARGS_BYTES));
    assert_eq!(c["message_bytes"], json!(MESSAGE_BYTES));
    assert_eq!(c["max_path_bytes"], json!(clax_core::db::MAX_PATH_BYTES));
    assert_eq!(c["max_segments"], json!(clax_core::db::MAX_SEGMENTS));
    assert_eq!(
        c["max_segment_bytes"],
        json!(clax_core::db::MAX_SEGMENT_BYTES)
    );
    assert_eq!(
        c["value_depth"],
        json!(clax_surface::Limits::default().value_depth)
    );
    assert_eq!(c["core_codes"], json!(clax_surface::wire::CORE_CODES));
    assert_eq!(c["library"], manifest_of(library_definition()));
    assert_eq!(MAX_CHAIN, 4);
}

/// The files of a clax that carries every pack of `packs` (a fixture
/// file's), each as it gives its `needs` (and `deps`, its `needs.packs`),
/// `surface`, `lib` and `modules`.
fn clax_files(packs: &Map<String, Value>) -> BTreeMap<String, Vec<u8>> {
    let names: Vec<&String> = packs.keys().collect();
    let clax = json!({"capabilities": {"db": {}}, "packs": names});
    let mut files = BTreeMap::from([("clax.json".to_string(), clax.to_string().into_bytes())]);
    for (name, pack) in packs {
        let mut needs = json!({"db": pack["needs"]});
        if !pack["deps"].is_null() {
            needs["packs"] = pack["deps"].clone();
        }
        let manifest = json!({"clax_pack": "1.0", "needs": needs});
        let text = |k: &str| pack[k].as_str().unwrap_or_default().as_bytes().to_vec();
        files.insert(
            format!("packs/{name}/pack.json"),
            manifest.to_string().into_bytes(),
        );
        files.insert(format!("packs/{name}/surface.d.ts"), text("surface"));
        files.insert(format!("packs/{name}/lib.js"), text("lib"));
        for (path, module) in pack["modules"].as_object().into_iter().flatten() {
            files.insert(
                format!("packs/{name}/{path}"),
                module.as_str().unwrap_or_default().as_bytes().to_vec(),
            );
        }
    }
    files
}

#[test]
fn every_pack_is_valid_with_the_manifest_and_the_module_clax_makes() {
    let mut wrong = Vec::new();
    for (file, text) in FIXTURES {
        let fixture = parse(file, text);
        let report = crate::check(
            &clax_files(fixture["packs"].as_object().unwrap()),
            &Settings::default(),
            &Reserved::of(&[]),
        );
        assert!(report.ok(), "{file}: {:#?}", report.refusals);
        for (name, pack) in fixture["packs"].as_object().unwrap() {
            let valid = report.valid.iter().find(|p| p.name == *name).unwrap();
            let manifest = manifest_of(&valid.surface);
            if pack["manifest"] != manifest {
                wrong.push(format!(
                    "{file}: pack {name}: manifest should be:\n{manifest}"
                ));
            }
            let page = valid.page_module();
            let module = page.as_ref().map(|p| p.text.clone()).unwrap_or_default();
            if pack["module"] != json!(module) {
                wrong.push(format!(
                    "{file}: pack {name}: module should be:\n{}",
                    json!(module)
                ));
            }
            if !pack["modules"].is_null() {
                let lines: Vec<Value> = page
                    .iter()
                    .flat_map(|p| &p.modules)
                    .map(|l| json!({"path": l.path, "line": l.line, "lines": l.lines}))
                    .collect();
                if pack["lines"] != json!(lines) {
                    wrong.push(format!(
                        "{file}: pack {name}: lines should be:\n{}",
                        json!(lines)
                    ));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
}
