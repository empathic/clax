//! Packs to publish in tests: the Pack API reference's example clax
//! (`crates/clax-pack/fixtures/board`) and a pack of any name that needs
//! nothing, each as the files of a publish.

use serde_json::{Map, Value, json};

macro_rules! fixture {
    ($($path:literal),* $(,)?) => {
        &[$(($path, include_str!(concat!("../../clax-pack/fixtures/board/", $path)))),*]
    };
}

/// The example clax's files, by path from its root: `clax.json` (declaring
/// the `db` capability and listing `board`) and the board pack.
pub const BOARD: &[(&str, &str)] = fixture![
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
pub const BOARD_HASH: &str =
    "sha256:cf89c818baf895c740d247276018525cf23ffcdab0980aa8d245df974d017771";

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

/// The example clax's files ([`BOARD`]) with `edits` made, as a publish
/// body's `files` member: a path and its new text, or `None` to leave the
/// file out.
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

/// The board pack of Pack API 1.1 with evals (the reference's 7.7), as a
/// publish body's `files` member: [`BOARD`] naming `1.1`, an agent
/// `picker` that holds every operation of the pack (the page's among them),
/// the fixture `cases/fixtures/backlog.json` ([`BACKLOG`]), and the eval
/// cases `evals` (name, JSON), each under `cases/`.
#[must_use]
pub fn board_evals_files(evals: &[(&str, &str)]) -> Value {
    let mut files: Vec<(String, String)> = BOARD
        .iter()
        .map(|(p, t)| {
            let text = if *p == "packs/board/pack.json" {
                t.replace("\"1.0\"", "\"1.1\"")
            } else {
                (*t).to_string()
            };
            ((*p).to_string(), text)
        })
        .collect();
    files.push((
        "packs/board/agents/picker.json".into(),
        "{\n  \"kind\": \"task\",\n  \"allow\": [\"board.*\"],\n  \"model\": \"quick\",\n  \"words\": { \"file\": \"groomer.txt\" }\n}\n".into(),
    ));
    files.push((
        "packs/board/cases/fixtures/backlog.json".into(),
        BACKLOG.into(),
    ));
    for (name, text) in evals {
        files.push((
            format!("packs/board/cases/{name}.json"),
            (*text).to_string(),
        ));
    }
    publish_files(files.iter().map(|(p, t)| (p.as_str(), t.as_str())))
}

/// The fixture [`board_evals_files`] carries: three cards in the Backlog,
/// `c1` and `c3` titled `Done:`, and the three columns.
pub const BACKLOG: &str = r#"{
  "cards": {
    "c1": { "title": "Done: write the spec", "column": "Backlog" },
    "c2": { "title": "Plan the launch", "column": "Backlog" },
    "c3": { "title": "Done: pick a name", "column": "Backlog" }
  },
  "columns": {
    "Backlog": { "position": 0 },
    "Doing": { "position": 1, "wip_limit": 2 },
    "Done": { "position": 2 }
  }
}
"#;

/// An eval of the board's groomer on the [`BACKLOG`] fixture, `trials`
/// trials at each of `tiers`: it must finish having moved a card, leave
/// one card in the Backlog, never archive, in at most six steps.
#[must_use]
pub fn groom_eval(trials: u32, tiers: &[&str]) -> String {
    json!({
        "eval": "board/groomer",
        "request": { "ask": "Tidy the backlog." },
        "fixture": { "file": "fixtures/backlog.json" },
        "expect": {
            "result": { "moved": { "min": 1 } },
            "documents": [{ "collection": "cards", "where": { "column": "Backlog" }, "count": 1 }],
            "calls": { "never": ["board.archive"] },
            "cost": { "steps": { "max": 6 } }
        },
        "trials": trials,
        "tiers": tiers,
    })
    .to_string()
}
