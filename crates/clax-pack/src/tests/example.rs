//! The reference's example pack (section 12): it reads, and its hash is
//! the one the reference lists.

use super::{REFERENCE, blocks, board, check, section_12};
use crate::variant::check_write;
use crate::{
    Documents, Outcome, Settings, Text, Version, collection::CollectionPattern, pack_hash,
};
use std::collections::BTreeMap;

#[test]
fn the_example_pack_reads_whole() {
    let report = check(&board(), &Settings::default());
    assert_eq!(report.refusals, vec![], "{:#?}", report.refusals);
    assert_eq!(report.unread, 0);
    assert!(report.ok());
    let [pack] = report.packs.as_slice() else {
        panic!("one pack: {:?}", report.packs)
    };
    assert_eq!(pack.name, "board");
    assert_eq!(pack.files.len(), 9);

    let m = pack.manifest.as_ref().expect("the manifest reads");
    assert_eq!(m.version, Version::V1_0);
    let patterns = |names: &[&str]| {
        names
            .iter()
            .map(|n| CollectionPattern::parse(n).unwrap())
            .collect::<Vec<_>>()
    };
    assert_eq!(m.read, patterns(&["cards", "columns"]));
    assert_eq!(m.write, patterns(&["cards", "columns"]));
    assert_eq!(m.data, 1);
    assert_eq!(m.page, vec!["selection".to_string()]);
    assert!(m.packs.is_empty());

    let skill = &pack.skills["wip-limits"];
    assert_eq!(
        skill.description,
        "How to move cards without breaking a column's work-in-progress limit."
    );
    let about: Vec<String> = skill.about.iter().map(ToString::to_string).collect();
    assert_eq!(about, ["board.move", "board.cards"]);
    assert_eq!(
        skill.text,
        Text::File {
            reference: "wip-limits.md".into(),
            path: "skills/wip-limits.md".into()
        }
    );
    assert!(
        pack.text(&skill.text)
            .unwrap()
            .starts_with("# Work-in-progress limits\n")
    );

    let agent = &pack.agents["groomer"];
    assert_eq!(agent.kind, "task");
    assert_eq!(agent.allow.len(), 3);
    assert_eq!(agent.model.as_deref(), Some("quick"));
    assert_eq!(agent.limits.max_steps, Some(8));
    assert_eq!(agent.limits.max_run_credits, None);
    assert!(
        pack.text(&agent.words)
            .unwrap()
            .starts_with("You groom the board.")
    );

    let archived = pack.cases["move-archived"].test().expect("a library test");
    assert_eq!(archived.test, "board.move");
    assert_eq!(
        archived.args,
        vec![serde_json::json!("c1"), serde_json::json!("Doing")]
    );
    assert_eq!(archived.outcome, Outcome::Error("not_found".into()));
    assert_eq!(archived.after, Some(Documents::Unchanged));
    assert_eq!(archived.documents["columns"].len(), 2);
    let to_doing = pack.cases["move-to-doing"].test().expect("a library test");
    assert_eq!(
        to_doing.outcome,
        Outcome::Result(
            serde_json::json!({"id": "c1", "title": "Write the spec", "column": "Doing"})
        )
    );
    let Some(Documents::Store(after)) = &to_doing.after else {
        panic!("a whole store")
    };
    assert_eq!(
        serde_json::Value::Object(after["columns"]["Doing"].clone()),
        serde_json::json!({"position": 1, "wip_limit": 2, "revision": 1})
    );
}

/// The listing and the hash of section 12, byte for byte, from the files
/// of section 12, each ending with one line feed.
#[test]
fn the_example_pack_hashes_as_the_reference_says() {
    let listing = blocks()
        .into_iter()
        .find(|(h, _)| h == "The pack hash")
        .map(|(_, text)| text)
        .expect("the listing");
    let section = section_12();
    let start = section.find("`sha256:").expect("the hash") + 1;
    let end = section[start..].find('`').expect("its end") + start;
    let expected = &section[start..end];

    let report = check(&board(), &Settings::default());
    let hash = &report.valid[0].hash;
    assert_eq!(hash.listing, listing);
    assert_eq!(hash.to_string(), expected);
    assert_eq!(
        expected,
        "sha256:cf89c818baf895c740d247276018525cf23ffcdab0980aa8d245df974d017771"
    );
    assert!(REFERENCE.contains(expected));
}

/// A pack that depends on another lists that pack's hash first, under
/// `@` and its name, in the byte order of the names.
#[test]
fn a_dependency_s_hash_is_listed_before_the_files() {
    let files: BTreeMap<String, Vec<u8>> = [("pack.json".to_string(), b"{}\n".to_vec())].into();
    let alone = pack_hash(&files, &BTreeMap::new());
    assert_eq!(
        alone.listing,
        format!("{}  pack.json\n", clax_core::audit::sha256_hex(b"{}\n"))
    );
    let deps = [
        ("zeta".to_string(), alone.clone()),
        ("alpha".to_string(), alone.clone()),
    ]
    .into();
    let with = pack_hash(&files, &deps);
    assert_eq!(
        with.listing,
        format!("{h}  @alpha\n{h}  @zeta\n{}", alone.listing, h = alone.hex)
    );
    assert_ne!(with.hex, alone.hex);
}

/// A pack of one library operation, `tasks.move`.
pub(super) const TASKS_SURFACE: &str = "/** Tasks. */\ndeclare const tasks: {\n  /** Moves a task. @write */\n  move(id: string): Promise<string>;\n};\n";

/// The two packs of a clax, one depending on the other, are hashed so:
/// the one depended on alone, the other over it.
#[test]
fn a_clax_s_packs_are_hashed_over_their_dependencies() {
    let mut files = board();
    files.insert(
        "clax.json".into(),
        br#"{"capabilities": {"db": {}}, "bot": {"packs": ["board", "tasks"]}}"#.to_vec(),
    );
    let manifest = String::from_utf8(files["packs/board/pack.json"].clone())
        .unwrap()
        .replace(
            "\"needs\": {\n",
            "\"needs\": {\n    \"packs\": { \"tasks\": [\"move\"] },\n",
        );
    files.insert("packs/board/pack.json".into(), manifest.into_bytes());
    files.insert(
        "packs/tasks/pack.json".into(),
        b"{\"clax_pack\": \"1.0\"}\n".to_vec(),
    );
    files.insert(
        "packs/tasks/surface.d.ts".into(),
        TASKS_SURFACE.as_bytes().to_vec(),
    );
    files.insert(
        "packs/tasks/lib.js".into(),
        b"export async function move(id) {\n  return id;\n}\n".to_vec(),
    );
    let report = check(&files, &Settings::default());
    assert_eq!(report.refusals, vec![]);
    assert_eq!(report.valid.len(), 2);
    let tasks = report.valid[1].hash.clone();
    let board = report.valid[0].hash.clone();
    assert_eq!(
        report.packs[0].manifest.as_ref().unwrap().packs["tasks"],
        vec!["move".to_string()]
    );
    assert!(
        board
            .listing
            .starts_with(&format!("{}  @tasks\n", tasks.hex))
    );
}

#[test]
fn the_example_variant_is_written() {
    let text = blocks()
        .into_iter()
        .find(|(h, _)| h.starts_with("The variant"))
        .map(|(_, text)| text)
        .expect("the variant");
    let body: serde_json::Value = serde_json::from_str(&text).unwrap();
    let v = check_write("clax:agents", "triage-mine", &body, &Settings::default())
        .unwrap()
        .expect("a variant");
    assert_eq!((v.pack.as_str(), v.agent.as_str()), ("board", "groomer"));
    assert_eq!(v.allow.as_ref().map(Vec::len), Some(2));
    assert_eq!(v.model.as_deref(), Some("quick"));
    assert_eq!(v.limits.max_steps, Some(4));
    assert_eq!(v.words.as_deref().map(str::len), Some(62));
}
