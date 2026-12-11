//! What the integration tests share: the reference's example clax as
//! files, small packs of their own, and the native sandbox.

use clax_bot_js::QuickJs;
use clax_bot_sandbox::{CancelToken, Sandbox};
use clax_pack::{Settings, ValidPack};
use clax_pack_run::{
    AllowAll, LibraryCall, LibraryLimits, LibraryOutcome, MemoryJournal, ScratchDocs, call_library,
};
use clax_surface::Reserved;
use serde_json::Value;
use std::collections::BTreeMap;

pub type Files = BTreeMap<String, Vec<u8>>;

/// The reference's example clax as files (`crates/clax-pack/fixtures/board`).
pub fn board_files() -> Files {
    macro_rules! file {
        ($p:literal) => {
            (
                $p.to_string(),
                include_bytes!(concat!("../../clax-pack/fixtures/board/", $p)).to_vec(),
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
        file!("packs/board/cases/move-archived.json"),
        file!("packs/board/cases/move-to-doing.json"),
    ])
}

/// `files` with the text `from` of the file `path` replaced by `to`, once.
pub fn edited(mut files: Files, path: &str, from: &str, to: &str) -> Files {
    let text = String::from_utf8(files[path].clone()).unwrap();
    assert!(text.contains(from), "{path} holds {from}");
    files.insert(path.to_string(), text.replacen(from, to, 1).into_bytes());
    files
}

/// The one pack of `files`, which must pass every check.
pub fn valid(files: &Files) -> ValidPack {
    let report = clax_pack::check(files, &Settings::default(), &Reserved::of(&[]));
    assert!(report.ok(), "{:#?}", report.refusals);
    report.valid.into_iter().next().unwrap()
}

/// The reference's board pack.
pub fn board() -> ValidPack {
    valid(&board_files())
}

/// The surface of the test pack `t`: `any` takes and answers any value
/// and declares `mine`; `count` answers a whole number, declares nothing
/// and may write; `maybe` answers a whole number or null.
const SURFACE: &str = r#"/** A pack for tests of the library runtime. */
declare const t: {
  /** Any value. @write @throws mine */
  any(x?: unknown): Promise<unknown>;
  /** A whole number. @write */
  count(): Promise<Int>;
  /** A whole number, or null. @read */
  maybe(): Promise<Int | null>;
};
"#;

/// The pack `t` whose `lib.js` is `lib`, reading and writing `cards`.
pub fn tiny(lib: &str) -> ValidPack {
    tiny_needing(&["cards"], lib)
}

/// The pack `t` whose `lib.js` is `lib`, reading and writing the
/// collections `needs` covers.
pub fn tiny_needing(needs: &[&str], lib: &str) -> ValidPack {
    let needs = serde_json::to_string(needs).unwrap();
    valid(&BTreeMap::from([
        (
            "clax.json".to_string(),
            br#"{"capabilities": {"db": {}}, "packs": ["t"]}"#.to_vec(),
        ),
        (
            "packs/t/pack.json".to_string(),
            format!(
                r#"{{"clax_pack": "1.0", "needs": {{"db": {{"read": {needs}, "write": {needs}}}}}}}"#
            )
            .into_bytes(),
        ),
        (
            "packs/t/surface.d.ts".to_string(),
            SURFACE.as_bytes().to_vec(),
        ),
        ("packs/t/lib.js".to_string(), lib.as_bytes().to_vec()),
    ]))
}

/// A `lib.js` for `t` whose `any` has the body `any`, `count` the body
/// `count` and `maybe` the body `maybe`, each on lines of its own: `any`'s
/// body starts at line 2.
pub fn lib(any: &str, count: &str, maybe: &str) -> String {
    format!(
        "export async function any(x) {{\n{any}\n}}\nexport async function count() {{\n{count}\n}}\nexport async function maybe() {{\n{maybe}\n}}\n"
    )
}

/// The native sandbox, whose `clax` is each script's own.
pub fn sandbox() -> QuickJs {
    QuickJs::new(Vec::<String>::new())
}

/// One call of `op` of `pack` on `args` with the clock at 0 and the seed
/// 0, as a test makes it, over `docs` and `journal`.
pub async fn call_on(
    sandbox: &dyn Sandbox,
    pack: &ValidPack,
    op: &str,
    args: Vec<Value>,
    docs: &dyn clax_pack_run::LibraryDocs,
    journal: &MemoryJournal,
    limits: LibraryLimits,
) -> LibraryOutcome {
    let call = LibraryCall {
        pack,
        op,
        args,
        now_ms: 0,
        seed: 0,
        limits,
    };
    call_library(
        sandbox,
        &call,
        docs,
        journal,
        &AllowAll,
        &CancelToken::new(),
    )
    .await
}

/// A sandbox that runs everything in the native one and counts the
/// library services it makes.
pub struct Counting {
    pub inner: QuickJs,
    services: std::sync::atomic::AtomicU32,
    /// The person each service made by `serve_for` was run for, in order.
    served_for: std::sync::Mutex<Vec<Option<String>>>,
}

impl Counting {
    /// Over the native sandbox.
    pub fn new() -> Counting {
        Counting::over(sandbox())
    }

    /// Over `inner`.
    pub fn over(inner: QuickJs) -> Counting {
        Counting {
            inner,
            services: std::sync::atomic::AtomicU32::new(0),
            served_for: std::sync::Mutex::new(Vec::new()),
        }
    }

    /// How many services it made.
    pub fn services(&self) -> u32 {
        self.services.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// The person each service made by `serve_for` was run for, in order.
    pub fn served_for(&self) -> Vec<Option<String>> {
        self.served_for.lock().unwrap().clone()
    }
}

#[async_trait::async_trait]
impl Sandbox for Counting {
    async fn run(
        &self,
        script: &clax_bot_sandbox::Script,
        host: &dyn clax_bot_sandbox::Host,
        limits: &clax_bot_sandbox::Limits,
        cancel: &CancelToken,
    ) -> clax_bot_sandbox::ScriptOutcome {
        self.inner.run(script, host, limits, cancel).await
    }

    fn serve(&self, spec: clax_bot_sandbox::ServiceSpec) -> Box<dyn clax_bot_sandbox::Service> {
        self.services
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.inner.serve(spec)
    }

    fn serve_for(
        &self,
        spec: clax_bot_sandbox::ServiceSpec,
        person: Option<&str>,
    ) -> Box<dyn clax_bot_sandbox::Service> {
        self.served_for
            .lock()
            .unwrap()
            .push(person.map(str::to_string));
        self.serve(spec)
    }
}

/// One call of `op` of `pack` on `args` on the native sandbox, over a
/// store seeded with `seed`, under the default limits.
pub async fn call(pack: &ValidPack, op: &str, args: Vec<Value>, seed: Value) -> LibraryOutcome {
    let docs = ScratchDocs::new(&serde_json::from_value(seed).unwrap()).unwrap();
    call_on(
        &sandbox(),
        pack,
        op,
        args,
        &docs,
        &MemoryJournal::new(),
        LibraryLimits::default(),
    )
    .await
}
