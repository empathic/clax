//! Packs to publish in tests: the Pack API reference's example clax
//! (`crates/clax-pack/fixtures/board`), as the files of a publish.

use serde_json::{Map, Value, json};

macro_rules! fixture {
    ($($path:literal),* $(,)?) => {
        &[$(($path, include_str!(concat!("../../clax-pack/fixtures/board/", $path)))),*]
    };
}

/// The example clax's files, by path from its root: `clax.json`
/// (declaring the root contract `clax@1.1` and the `db` capability, and
/// listing `board`) and the board pack.
pub const BOARD: &[(&str, &str)] = fixture![
    "clax.json",
    "packs/board/pack.json",
    "packs/board/surface.d.ts",
    "packs/board/lib.js",
    "packs/board/docs.js",
    "packs/board/rules/wip.js",
];

/// The board pack's hash (the reference's section 10).
pub const BOARD_HASH: &str =
    "sha256:4807e783ba664ab146624035a99f57050999483df65ac94e19a0803de8298bb7";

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

/// The text of the example clax's file `path`.
///
/// # Panics
/// When it has no such file.
#[must_use]
pub fn board_file(path: &str) -> &'static str {
    BOARD.iter().find(|(p, _)| *p == path).unwrap().1
}

/// The example clax's files with `edits` made, as a publish body's
/// `files` member: a path and its new text, or `None` to leave the file
/// out.
#[must_use]
pub fn board_files(edits: &[(&str, Option<&str>)]) -> Value {
    let mut files: Vec<(&str, &str)> = BOARD.to_vec();
    for (path, text) in edits {
        files.retain(|(p, _)| p != path);
        if let Some(text) = text {
            files.push((path, text));
        }
    }
    publish_files(files)
}
