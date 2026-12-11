//! Packs to publish in tests: the Pack API reference's example clax
//! (`crates/clax-pack/fixtures/board`) and a pack of any name that needs
//! nothing, each as the files of a publish.

use serde_json::{Map, Value, json};

macro_rules! fixture {
    ($($path:literal),* $(,)?) => {
        &[$(($path, include_str!(concat!("../../clax-pack/fixtures/board/", $path)))),*]
    };
}

/// The example clax's files, by path from its root: the board pack, and
/// [`CLAX_JSON`] (declaring the `db` capability and listing `board`).
pub const BOARD: &[(&str, &str)] = fixture![
    "packs/board/pack.json",
    "packs/board/surface.d.ts",
    "packs/board/lib.js",
    "packs/board/skills/wip-limits.json",
    "packs/board/skills/wip-limits.md",
    "packs/board/cases/move-archived.json",
    "packs/board/cases/move-to-doing.json",
];

/// The example clax's `clax.json`, with the root contract every new
/// version declares.
pub const CLAX_JSON: &str =
    r#"{"contract": "clax@1.0", "capabilities": {"db": {}}, "packs": ["board"]}"#;

/// The board pack's hash (the reference's section 12).
pub const BOARD_HASH: &str =
    "sha256:14efbda1e219e8c3ac60d44e075164e597d7a8c485c87b4274da66fc88d69981";

/// The files of a pack `name` that needs nothing: one operation, which the
/// page answers, so no library and no capability. Its paths are from the
/// clax's root.
#[must_use]
pub fn plain(name: &str) -> Vec<(String, String)> {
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

/// `files` as a publish body's `files` member: each path with its text,
/// `utf8`.
#[must_use]
pub fn publish_files<'a>(files: impl IntoIterator<Item = (&'a str, &'a str)>) -> Value {
    let map: Map<String, Value> = files
        .into_iter()
        .map(|(path, text)| {
            (
                path.to_string(),
                json!({"content": text, "encoding": "utf8"}),
            )
        })
        .collect();
    Value::Object(map)
}

/// The text of the example clax's file `path` ([`BOARD`], or
/// `clax.json`).
///
/// # Panics
/// When it has no such file.
#[must_use]
pub fn board_file(path: &str) -> &'static str {
    if path == "clax.json" {
        return CLAX_JSON;
    }
    BOARD.iter().find(|(p, _)| *p == path).unwrap().1
}

/// The example clax's files ([`BOARD`] and [`CLAX_JSON`]) with `edits`
/// made, as a publish body's `files` member: a path and its new text, or
/// `None` to leave the file out.
#[must_use]
pub fn board_files(edits: &[(&str, Option<&str>)]) -> Value {
    let mut files: Vec<(&str, &str)> = BOARD.to_vec();
    files.push(("clax.json", CLAX_JSON));
    for (path, text) in edits {
        files.retain(|(p, _)| p != path);
        if let Some(text) = text {
            files.push((path, text));
        }
    }
    publish_files(files)
}
