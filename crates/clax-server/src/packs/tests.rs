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
    "packs/board/skills/wip-limits.json",
    "packs/board/skills/wip-limits.md",
    "packs/board/agents/groomer.json",
    "packs/board/agents/groomer.txt",
    "packs/board/cases/move-archived.json",
    "packs/board/cases/move-to-doing.json",
];

/// The board pack's hash (the reference's section 12).
const BOARD_HASH: &str = "sha256:cf89c818baf895c740d247276018525cf23ffcdab0980aa8d245df974d017771";

/// A pack `name` that needs nothing: one operation, the page's.
fn plain(name: &str) -> Vec<(String, String)> {
    vec![
        (
            format!("packs/{name}/pack.json"),
            "{\"clax_pack\": \"1.0\", \"page\": [\"ping\"]}\n".to_string(),
        ),
        (
            format!("packs/{name}/surface.d.ts"),
            format!(
                "/** A pack for tests. */\ndeclare const {name}: {{\n  /** Answers. @read */\n  ping(): Promise<string>;\n}};\n"
            ),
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

async fn check_of(check: &PackCheck, files: &Files) -> Result<Vec<VersionPack>> {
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
async fn the_example_pack_passes_with_its_hash_and_reads_only_clax_json_and_packs() {
    let check = PackCheck::for_daemon();
    let files = board_with(&[("index.html", "<p>board"), ("data/cards.json", "[]")]);
    let packs = check_of(&check, &files).await.unwrap();
    assert_eq!(
        packs,
        [VersionPack {
            name: "board".into(),
            hash: BOARD_HASH.into(),
            clax_pack: "1.0".into(),
            data: 1,
        }]
    );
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
  },
  "data": 1,
  "page": ["selection"]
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
    // one (B2), a line for a text rule (B5).
    let files = board_with(&[("packs/board/agents/groomer.txt", "You groom the board.\r\n")]);
    let mut files = files;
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
            (
                "packs/board/agents/groomer.txt",
                &json!("line 1"),
                "not_text"
            ),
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
async fn the_same_pack_files_are_answered_again_without_a_read() {
    let check = PackCheck::for_daemon();
    let files = board_with(&[("index.html", "<p>1")]);
    let first = check_of(&check, &files).await.unwrap();
    assert_eq!(files.reads.load(Ordering::Relaxed), BOARD.len());
    // Another page, the same packs: nothing read.
    let again = board_with(&[("index.html", "<p>2")]);
    assert_eq!(check_of(&check, &again).await.unwrap(), first);
    assert_eq!(again.reads.load(Ordering::Relaxed), 0);
    // A pack file changed: read and checked again.
    let changed = board_with(&[(
        "packs/board/skills/wip-limits.md",
        "# Work-in-progress limits\n\nKeep them.\n",
    )]);
    let packs = check_of(&check, &changed).await.unwrap();
    assert_ne!(packs[0].hash, first[0].hash);
    assert_eq!(changed.reads.load(Ordering::Relaxed), BOARD.len());
    // A file whose hash is not known is read, not taken from the cache.
    let unknown = board_with(&[]);
    let id = ArtifactId::generate();
    let mut metas = unknown.metas();
    metas.get_mut("packs/board/lib.js").unwrap().sha256 = None;
    let listed = vec!["board".to_string()];
    let packs = check
        .check(&VersionTree::new(&id, 3, &listed, &metas, &unknown))
        .await
        .unwrap();
    assert_eq!(packs, first);
    assert_eq!(unknown.reads.load(Ordering::Relaxed), BOARD.len());
}

#[tokio::test]
async fn a_plain_pack_needs_no_capability_and_a_pack_may_not_take_claxs_names() {
    let check = PackCheck::for_daemon();
    let mut files: Vec<(String, String)> = plain("notes");
    files.push((CLAX_JSON.into(), r#"{"bot": {"packs": ["notes"]}}"#.into()));
    let files = Files::of(files.iter().map(|(p, t)| (p.as_str(), t.as_str())));
    let packs = check_of(&check, &files).await.unwrap();
    assert_eq!(packs.len(), 1);
    assert_eq!((packs[0].name.as_str(), packs[0].data), ("notes", 0));

    let mut files: Vec<(String, String)> = plain("draft");
    files.push((CLAX_JSON.into(), r#"{"bot": {"packs": ["draft"]}}"#.into()));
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
