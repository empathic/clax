//! The page-side conformance fixture, `conformance/page/*.json`, held
//! against this runtime: the bridge's tests run the same fixture through
//! the page's own runtime (`web/bridge/test/pack-conformance.test.ts`), so
//! a library called by the clax's page behaves as it does called by a
//! run (the Pack API reference, 8.11).
//!
//! - `constants.json`: the numbers and codes the page's runtime repeats
//!   (each the constant of this workspace it names), and the declaration
//!   of a library's `clax` in the manifest notation, which the page
//!   checks inner calls' arguments against.
//! - Every other file: packs (`needs`, `surface.d.ts`, `lib.js`, with the
//!   canonical manifest of the surface and the page module of the library
//!   the site serves for them, held equal here to what Clax makes) and
//!   cases. A case is one call of a library operation on a store seeded
//!   with `documents` (each at version 1), under the clax's db rules
//!   `rules` (whose private prefixes are `self_prefixes`): the outer
//!   arguments are checked against the surface (`invalid_args`), then the
//!   library runs in a library service of its own, as a run's call does. `expect` is
//!   what it settles as, `{value}` or `{code}` (or `{nested: n}`, the
//!   value `{"n": …}` nested `n` objects deep, which a JSON reader
//!   bounded at 128 levels could not read from the fixture itself; and
//!   with `message_bytes`, the length in bytes of the message it rejects
//!   with);
//!   `inner` each inner call
//!   that reached the host, in order: its operation, and for a refusal
//!   its code and, for a batch entry, the entry's `index` and `path`;
//!   `after`, when given, the documents after the call. A case may name
//!   `data_changed`, the packs whose hash may not write under 9.4 (the
//!   site's `pack_data_changed`, a run's gate), and `fail`, the inner
//!   operation (`db.get` or `db.batch`) the documents do not answer, for
//!   every library of the call: a failure, not a refusal. `expect.entry`,
//!   the batch entry a page's rejection names (`null` for none), is the
//!   page's alone: a run's settled error carries none.

use crate::common::sandbox;
use clax_bot_sandbox::HostError;
use clax_bot_sandbox::Sandbox;
use clax_core::db::Rules;
use clax_core::{CoreError, Result};
use clax_pack::ValidPack;
use clax_pack_run::{
    Deps, Gate, InnerJournal, InnerWrite, Level, LibraryCall, LibraryDocs, LibraryLimits,
    MemoryJournal, Nest, ScratchDocs, Tree, call_library_at, service_spec,
};
use clax_store::docs::{BatchWrite, Doc, DocPage, Filter, Written};
use clax_store::landed::WriteFailed;
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

/// The gate of a library of a case's tree: a write is `forbidden`
/// (`pack_data_changed`) when the library's pack, or a pack above it
/// (`writers`, its own first), is one of the case's `data_changed`.
struct HeldGate {
    writers: Vec<String>,
    held: Vec<String>,
}

#[async_trait::async_trait]
impl Gate for HeldGate {
    async fn check(&self, write: bool) -> std::result::Result<(), HostError> {
        match self.writers.iter().find(|w| write && self.held.contains(w)) {
            Some(p) => Err(HostError::new(
                "forbidden",
                format!(
                    "pack_data_changed: the current version's pack {p} writes a newer data version"
                ),
            )),
            None => Ok(()),
        }
    }
}

/// A level of a case's call tree: one store, one [`MemoryJournal`], and
/// the case's [`HeldGate`].
struct CaseLevel<'a> {
    journal: MemoryJournal,
    docs: &'a dyn LibraryDocs,
    gate: HeldGate,
}

#[async_trait::async_trait]
impl Level for CaseLevel<'_> {
    fn journal(&self) -> &dyn InnerJournal {
        &self.journal
    }
    fn docs(&self) -> &dyn LibraryDocs {
        self.docs
    }
    fn gate(&self) -> &dyn Gate {
        &self.gate
    }
    async fn below(
        &self,
        i: u8,
        pack: &ValidPack,
    ) -> std::result::Result<Option<Box<dyn Level + '_>>, HostError> {
        let mut writers = vec![pack.name.clone()];
        writers.extend(self.gate.writers.iter().cloned());
        Ok(self.journal.nested(i).map(|journal| {
            Box::new(CaseLevel {
                journal,
                docs: self.docs,
                gate: HeldGate {
                    writers,
                    held: self.gate.held.clone(),
                },
            }) as Box<dyn Level + '_>
        }))
    }
}

/// A case's documents: the scratch store, but for the operation `fail`,
/// which they do not answer.
struct CaseDocs<'a> {
    docs: &'a ScratchDocs,
    fail: Option<&'a str>,
}

impl CaseDocs<'_> {
    fn fails(&self, op: &str) -> Result<()> {
        if self.fail == Some(op) {
            return Err(CoreError::InvalidContext(
                "the documents could not be reached".into(),
            ));
        }
        Ok(())
    }
}

#[async_trait::async_trait]
impl LibraryDocs for CaseDocs<'_> {
    fn rules(&self) -> &Rules {
        self.docs.rules()
    }
    async fn collections(&self) -> Result<Vec<String>> {
        self.fails("db.collections")?;
        self.docs.collections().await
    }
    async fn list(
        &self,
        collection: &str,
        limit: Option<usize>,
        cursor: Option<String>,
    ) -> Result<DocPage> {
        self.fails("db.list")?;
        self.docs.list(collection, limit, cursor).await
    }
    async fn get(&self, collection: &str, id: &str) -> Result<Option<Doc>> {
        self.fails("db.get")?;
        self.docs.get(collection, id).await
    }
    async fn query(
        &self,
        collection: &str,
        filters: Vec<Filter>,
        cursor: Option<String>,
    ) -> Result<DocPage> {
        self.fails("db.query")?;
        self.docs.query(collection, filters, cursor).await
    }
    async fn batch(
        &self,
        call: &InnerWrite,
        writes: Vec<BatchWrite>,
        gate: &dyn Gate,
    ) -> std::result::Result<Vec<Written>, WriteFailed> {
        self.fails("db.batch").map_err(WriteFailed::Refused)?;
        self.docs.batch(call, writes, gate).await
    }
}

const FIXTURES: [(&str, &str); 7] = [
    ("deps", include_str!("../conformance/page/deps.json")),
    ("engine", include_str!("../conformance/page/engine.json")),
    ("needs", include_str!("../conformance/page/needs.json")),
    (
        "one_write",
        include_str!("../conformance/page/one_write.json"),
    ),
    ("pins", include_str!("../conformance/page/pins.json")),
    ("settle", include_str!("../conformance/page/settle.json")),
    ("values", include_str!("../conformance/page/values.json")),
];

const CONSTANTS: &str = include_str!("../conformance/page/constants.json");

fn parse(name: &str, text: &str) -> Value {
    serde_json::from_str(text).unwrap_or_else(|e| panic!("conformance/page/{name}.json: {e}"))
}

#[test]
fn the_constants_are_the_workspace_s() {
    let c = parse("constants", CONSTANTS);
    let limits = clax_bot_sandbox::Limits::default();
    let want = json!({
        "max_calls": limits.max_calls,
        "max_result_bytes": limits.max_result_bytes,
        "max_call_args_bytes": limits.max_call_args_bytes,
        "message_bytes": clax_pack_run::MESSAGE_BYTES,
        "max_batch": clax_store::docs::MAX_BATCH,
        "max_query_page": clax_store::docs::MAX_LIMIT,
        "max_unlimited_query_bytes": clax_store::docs::MAX_UNLIMITED_QUERY_BYTES,
        "max_doc_bytes": clax_core::db::MAX_DOC_BYTES,
        "max_doc_depth": clax_core::db::MAX_DOC_DEPTH,
        "max_path_bytes": clax_core::db::MAX_PATH_BYTES,
        "max_segments": clax_core::db::MAX_SEGMENTS,
        "max_segment_bytes": clax_core::db::MAX_SEGMENT_BYTES,
        "value_depth": clax_surface::Limits::default().value_depth,
        "core_codes": clax_surface::wire::CORE_CODES,
        "library": manifest_of(clax_pack_run::library_definition()),
    });
    assert_eq!(
        c, want,
        "conformance/page/constants.json should be:\n{want:#}"
    );
}

fn manifest_of(def: &clax_surface::Definition) -> Value {
    serde_json::from_str(&clax_surface::canonical_manifest(def)).unwrap()
}

/// The files of a clax that carries every pack of `packs` (a fixture
/// file's), each as it gives its `needs` (and `deps`, its `needs.packs`),
/// `surface` and `lib`.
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
    }
    files
}

/// What a case's call came to: `expect`, `inner` and `after` as the
/// fixture writes them.
async fn run_case(pack: &ValidPack, packs: &[ValidPack], case: &Value) -> (Value, Value, Value) {
    let rules = if case["rules"].is_null() {
        Rules::default()
    } else {
        Rules::from_capabilities(&json!({"db": {"rules": case["rules"]}})).unwrap()
    };
    let seed: clax_pack::Store = serde_json::from_value(case["documents"].clone()).unwrap();
    let docs = ScratchDocs::new(&seed).unwrap().with_rules(rules);
    let journal = MemoryJournal::new();
    let op = case["call"]["op"].as_str().unwrap();
    let args = case["call"]["args"].as_array().cloned().unwrap_or_default();
    let operation = pack
        .surface
        .operation(&format!("{}.{op}", pack.name))
        .unwrap_or_else(|| panic!("no operation {op}"));
    let settled = match operation.check_args(&args) {
        Err(e) => Err(clax_bot_sandbox::HostError::new(
            clax_bot_sandbox::CODE_INVALID_ARGS,
            e.message,
        )),
        Ok(args) => {
            let call = LibraryCall {
                pack,
                op,
                args,
                now_ms: 0,
                seed: 0,
                limits: LibraryLimits::default(),
            };
            let sandbox = sandbox();
            let cancel = clax_bot_sandbox::CancelToken::new();
            let failing = CaseDocs {
                docs: &docs,
                fail: case["fail"].as_str(),
            };
            let held: Vec<String> = case["data_changed"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|p| p.as_str().map(str::to_string))
                .collect();
            let level = CaseLevel {
                journal: journal.clone(),
                docs: &failing,
                gate: HeldGate {
                    writers: vec![pack.name.clone()],
                    held,
                },
            };
            let tree = Tree::new(LibraryLimits::default());
            let service = sandbox.serve(service_spec(packs, LibraryLimits::default()));
            let deps = Deps {
                packs,
                service: &*service,
                cancel: &cancel,
            };
            let nest = Nest::new(deps, &level, 0, 0, &tree);
            call_library_at(&call, nest).await.settled
        }
    };
    let expect = match settled {
        Ok(v) => json!({"value": v}),
        Err(e) => json!({"code": e.code, "message_bytes": e.message.len()}),
    };
    // Every row, by its place: a dependency's below the call that made it
    // (`at`, its path, for those below the first level).
    let inner: Vec<Value> = journal
        .all()
        .iter()
        .map(|(at, row)| {
            let mut o = json!({"op": row.op});
            if at.len() > 1 {
                o["at"] = json!(at);
            }
            if !row.ok {
                o["code"] = row.result["code"].clone();
                if let Some(i) = row.result.get("op") {
                    o["index"] = i.clone();
                    o["path"] = row.result["path"].clone();
                }
            }
            o
        })
        .collect();
    let after = serde_json::to_value(docs.documents().unwrap()).unwrap();
    (expect, Value::Array(inner), after)
}

/// `{"n": …}` nested `n` objects deep.
fn nested(n: u64) -> Value {
    let mut v = json!({});
    for _ in 1..n {
        v = json!({ "n": v });
    }
    v
}

#[tokio::test]
async fn every_case_settles_as_the_fixture_says() {
    let mut wrong = Vec::new();
    for (file, text) in FIXTURES {
        let fixture = parse(file, text);
        let report = clax_pack::check(
            &clax_files(fixture["packs"].as_object().unwrap()),
            &clax_pack::Settings::default(),
            &clax_surface::Reserved::of(&[]),
        );
        assert!(report.ok(), "{file}: {:#?}", report.refusals);
        let all = report.valid;
        let mut packs = BTreeMap::new();
        for (name, pack) in fixture["packs"].as_object().unwrap() {
            let valid = all.iter().find(|p| p.name == *name).unwrap().clone();
            let manifest = manifest_of(&valid.surface);
            if pack["manifest"] != manifest {
                wrong.push(format!(
                    "{file}: pack {name}: manifest should be:\n{manifest}"
                ));
            }
            let module = valid.page_module().unwrap_or_default();
            if pack["module"] != json!(module) {
                wrong.push(format!(
                    "{file}: pack {name}: module should be:\n{}",
                    json!(module)
                ));
            }
            packs.insert(name.clone(), valid);
        }
        for case in fixture["cases"].as_array().unwrap() {
            let name = case["name"].as_str().unwrap();
            let pack = &packs[case["pack"].as_str().unwrap()];
            if !case["rules"].is_null() {
                let rules =
                    Rules::from_capabilities(&json!({"db": {"rules": case["rules"]}})).unwrap();
                let prefixes: Vec<String> =
                    rules.self_prefixes().iter().map(|p| p.join("/")).collect();
                if case["self_prefixes"] != json!(prefixes) {
                    wrong.push(format!("{file}: {name}: self_prefixes are {prefixes:?}"));
                }
            }
            let (expect, inner, after) = run_case(pack, &all, case).await;
            let want = match case["expect"]["nested"].as_u64() {
                Some(n) => json!({"value": nested(n)}),
                None => case["expect"].clone(),
            };
            let mut expect = expect;
            let mut want = want;
            if let Some(o) = want.as_object_mut() {
                o.remove("entry");
            }
            if want.get("message_bytes").is_none()
                && let Some(o) = expect.as_object_mut()
            {
                o.remove("message_bytes");
            }
            if want != expect {
                wrong.push(format!("{file}: {name}: expect is {expect}"));
            }
            if case["inner"] != inner {
                wrong.push(format!("{file}: {name}: inner is {inner}"));
            }
            let want_after = if case["after"].is_null() {
                &case["documents"]
            } else {
                &case["after"]
            };
            // A store holding no document compares as the empty seed.
            let empty_as = |v: &Value| {
                v.as_object()
                    .map(|m| {
                        m.iter()
                            .filter(|(_, d)| d.as_object().is_some_and(|d| !d.is_empty()))
                            .map(|(k, d)| (k.clone(), d.clone()))
                            .collect::<Map<_, _>>()
                    })
                    .unwrap_or_default()
            };
            if empty_as(want_after) != empty_as(&after) {
                wrong.push(format!("{file}: {name}: after is {after}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
}
