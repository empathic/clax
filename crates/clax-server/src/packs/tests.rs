use super::*;
use clax_core::ArtifactId;
use clax_core::packs::TreeRead;
use std::sync::atomic::{AtomicUsize, Ordering};

macro_rules! fixture {
    ($($path:literal),* $(,)?) => {
        &[$(($path, include_str!(concat!("../../../clax-pack/fixtures/board/", $path)))),*]
    };
}

/// The Pack API reference's example clax, by path from its root.
const BOARD: &[(&str, &str)] = fixture![
    "clax.json",
    "packs/board/pack.json",
    "packs/board/surface.d.ts",
    "packs/board/lib.js",
    "packs/board/docs.js",
    "packs/board/rules/wip.js",
];

/// A pack `name` that needs nothing: one operation, its library's.
fn plain(name: &str) -> Vec<(String, String)> {
    vec![
        (
            format!("packs/{name}/pack.json"),
            "{\"clax_pack\": \"1.0\"}\n".to_string(),
        ),
        (
            format!("packs/{name}/surface.d.ts"),
            format!(
                "/** A pack for tests. */\ndeclare const {name}: {{\n  /** Answers. @read */\n  ping(): Promise<string>;\n}};\n"
            ),
        ),
        (
            format!("packs/{name}/lib.js"),
            "export async function ping() {\n  return \"pong\";\n}\n".to_string(),
        ),
    ]
}

/// A version's files in memory, counting what is read and remembering
/// which paths.
#[derive(Default)]
struct Files {
    bytes: BTreeMap<String, Vec<u8>>,
    reads: AtomicUsize,
    read: Mutex<Vec<String>>,
}

impl Files {
    fn of<'a>(files: impl IntoIterator<Item = (&'a str, &'a str)>) -> Files {
        Files {
            bytes: files
                .into_iter()
                .map(|(p, t)| (p.to_string(), t.as_bytes().to_vec()))
                .collect(),
            ..Files::default()
        }
    }

    fn metas(&self) -> BTreeMap<String, FileMeta> {
        self.bytes
            .iter()
            .map(|(p, b)| {
                let meta = FileMeta {
                    content_type: "text/plain".into(),
                    size: b.len() as u64,
                    sha256: Some(clax_core::audit::sha256_hex(b)),
                };
                (p.clone(), meta)
            })
            .collect()
    }
}

#[async_trait::async_trait]
impl TreeRead for Files {
    async fn read(&self, path: &str) -> Result<Option<Vec<u8>>> {
        self.reads.fetch_add(1, Ordering::Relaxed);
        self.read.lock().unwrap().push(path.to_string());
        Ok(self.bytes.get(path).cloned())
    }
}

async fn check_of(check: &PackCheck, files: &Files) -> Result<Option<Described>> {
    let id = ArtifactId::generate();
    let metas = files.metas();
    let manifest = files.bytes.get(CLAX_JSON).cloned().unwrap_or_default();
    let packs = clax_core::packs::listed(&manifest).unwrap();
    check
        .check(&VersionTree::new(&id, 2, &packs, &metas, files))
        .await
}

fn board_with(edits: &[(&str, &str)]) -> Files {
    let mut files: Vec<(&str, &str)> = BOARD.to_vec();
    for (path, text) in edits {
        files.retain(|(p, _)| p != path);
        files.push((path, text));
    }
    Files::of(files)
}

#[tokio::test]
async fn the_example_pack_passes_and_reads_only_clax_json_and_packs() {
    let check = PackCheck::for_daemon();
    let files = board_with(&[("index.html", "<p>board"), ("data/cards.json", "[]")]);
    check_of(&check, &files).await.unwrap();
    let read = files.read.lock().unwrap().clone();
    assert_eq!(read.len(), BOARD.len(), "{read:?}");
    assert!(
        read.iter()
            .all(|p| p == CLAX_JSON || p.starts_with("packs/")),
        "{read:?}"
    );
}

#[tokio::test]
async fn a_pack_with_a_refusal_is_refused_naming_each_file_place_and_code() {
    let check = PackCheck::for_daemon();
    let manifest = r#"{
  "clax_pack": "1.0",
  "needs": {
    "db": { "read": ["cards", "columns", "a//b"], "write": ["cards", "columns"] }
  }
}
"#;
    let files = board_with(&[("packs/board/pack.json", manifest)]);
    let Err(CoreError::PackRefused(r)) = check_of(&check, &files).await else {
        panic!("refused");
    };
    assert_eq!(r.code, "invalid_pack");
    let refusals = r.detail["refusals"].as_array().unwrap();
    assert_eq!(refusals.len(), 1, "{refusals:?}");
    assert_eq!(refusals[0]["file"], "packs/board/pack.json");
    assert_eq!(refusals[0]["place"], "/needs/db/read/2");
    assert_eq!(refusals[0]["code"], "invalid_path");
    assert!(
        r.message.starts_with("a pack of this clax is refused: packs/board/pack.json: /needs/db/read/2: invalid_path: "),
        "{}",
        r.message
    );
    assert!(r.detail.get("unread").is_none());

    // Two refusals of two files, by step: the whole file for a missing
    // one (B2), then a module's import that leaves the pack, at its line
    // (E5).
    let mut files = board_with(&[(
        "packs/board/docs.js",
        "// The board's documents.\nimport { x } from \"../../other/x.js\";\nexport const live = (d) => d;\nexport const allDocs = async () => [];\nexport const asCard = (d) => d;\n",
    )]);
    files.bytes.remove("packs/board/surface.d.ts");
    let Err(CoreError::PackRefused(r)) = check_of(&check, &files).await else {
        panic!("refused");
    };
    let refusals = r.detail["refusals"].as_array().unwrap();
    let named: Vec<(&str, &Value, &str)> = refusals
        .iter()
        .map(|f| {
            (
                f["file"].as_str().unwrap(),
                &f["place"],
                f["code"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        named,
        [
            ("packs/board/surface.d.ts", &Value::Null, "missing_file"),
            ("packs/board/docs.js", &json!("line 2"), "import_outside"),
        ],
        "{refusals:?}"
    );
    assert!(
        r.message
            .starts_with("2 refusals in the packs of this clax; the first: "),
        "{}",
        r.message
    );
}

#[tokio::test]
async fn the_same_pack_files_are_passed_again_without_a_read() {
    let check = PackCheck::for_daemon();
    let files = board_with(&[("index.html", "<p>1")]);
    let first = check_of(&check, &files).await.unwrap().unwrap();
    assert_eq!(files.reads.load(Ordering::Relaxed), BOARD.len());
    // What it passed is described: the board as the page loads it.
    let packs = described(&first.bytes).unwrap();
    assert_eq!(packs.len(), 1);
    assert_eq!(packs[0].name, "board");
    assert_eq!(packs[0].library, ["cards", "move", "columns.list"]);
    assert!(packs[0].module.is_some());
    assert_eq!(
        described(br#"{"format": 0, "packs": []}"#).map(|p| p.len()),
        None
    );
    // Another page, the same packs: nothing read, the same description.
    let again = board_with(&[("index.html", "<p>2")]);
    assert_eq!(check_of(&check, &again).await.unwrap(), Some(first));
    assert_eq!(again.reads.load(Ordering::Relaxed), 0);
    // A module changed: read and checked again.
    let changed = board_with(&[(
        "packs/board/rules/wip.js",
        &BOARD[5].1.replace("may hold", "holds"),
    )]);
    check_of(&check, &changed).await.unwrap();
    assert_eq!(changed.reads.load(Ordering::Relaxed), BOARD.len());
    // A file whose hash is not known is read, not taken from the cache.
    let unknown = board_with(&[]);
    let id = ArtifactId::generate();
    let mut metas = unknown.metas();
    metas.get_mut("packs/board/lib.js").unwrap().sha256 = None;
    let listed = vec!["board".to_string()];
    let none = check
        .check(&VersionTree::new(&id, 3, &listed, &metas, &unknown))
        .await
        .unwrap();
    assert_eq!(unknown.reads.load(Ordering::Relaxed), BOARD.len());
    // Files with no name of their own have no description to keep.
    assert_eq!(none, None);
}

#[tokio::test]
async fn a_plain_pack_needs_no_capability_and_a_pack_may_not_take_claxs_names() {
    let check = PackCheck::for_daemon();
    let mut files: Vec<(String, String)> = plain("notes");
    files.push((CLAX_JSON.into(), r#"{"packs": ["notes"]}"#.into()));
    let files = Files::of(files.iter().map(|(p, t)| (p.as_str(), t.as_str())));
    check_of(&check, &files).await.unwrap();

    let mut files: Vec<(String, String)> = plain("draft");
    files.push((CLAX_JSON.into(), r#"{"packs": ["draft"]}"#.into()));
    let files = Files::of(files.iter().map(|(p, t)| (p.as_str(), t.as_str())));
    let Err(CoreError::PackRefused(r)) = check_of(&check, &files).await else {
        panic!("refused");
    };
    assert_eq!(r.detail["refusals"][0]["code"], "reserved_name", "{r:?}");
}

#[tokio::test]
async fn a_file_over_its_limit_is_refused_by_its_recorded_size_unread() {
    let check = PackCheck::for_daemon();
    let files = board_with(&[]);
    let id = ArtifactId::generate();
    let mut metas = files.metas();
    let max = usize::try_from(clax_core::publish::MAX_FILE_BYTES).unwrap();
    metas.get_mut("packs/board/lib.js").unwrap().size = (max + 1) as u64;
    let listed = vec!["board".to_string()];
    let Err(CoreError::PackRefused(r)) = check
        .check(&VersionTree::new(&id, 2, &listed, &metas, &files))
        .await
    else {
        panic!("refused");
    };
    assert_eq!(files.reads.load(Ordering::Relaxed), 0, "nothing read");
    assert_eq!(
        r.detail["refusals"],
        json!([{"file": "packs/board/lib.js", "place": null, "code": "too_large",
                "message": format!("the file is {} bytes, and the limit is {max}", max + 1)}])
    );
}

/// The constants the library runtime's conformance fixture repeats
/// (`crates/clax-pack/conformance/page/constants.json`) that are the
/// store's and the sandbox's, beside clax-pack's own: the page's runtime
/// holds a library call to the bounds Clax's sandbox holds a script call
/// to, and sends its batch to the store under the store's bounds.
#[test]
fn the_conformance_constants_are_the_store_s_and_the_sandbox_s() {
    let c: Value = serde_json::from_str(include_str!(
        "../../../clax-pack/conformance/page/constants.json"
    ))
    .unwrap();
    let limits = clax_bot_sandbox::Limits::default();
    assert_eq!(c["max_calls"], json!(limits.max_calls));
    assert_eq!(c["max_result_bytes"], json!(limits.max_result_bytes));
    assert_eq!(c["max_call_args_bytes"], json!(limits.max_call_args_bytes));
    assert_eq!(c["max_batch"], json!(clax_store::docs::MAX_BATCH));
    assert_eq!(c["max_query_page"], json!(clax_store::docs::MAX_LIMIT));
    assert_eq!(
        c["max_unlimited_query_bytes"],
        json!(clax_store::docs::MAX_UNLIMITED_QUERY_BYTES)
    );
    assert_eq!(c["max_doc_bytes"], json!(clax_store::docs::MAX_DOC_BYTES));
    assert_eq!(c["max_doc_depth"], json!(clax_store::docs::MAX_DEPTH));
}
