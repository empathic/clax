//! The reference's example pack (section 10): it reads, and its hash is
//! the one the reference lists.

use super::{REFERENCE, blocks, board, check, section_10};
use crate::{Settings, Version, collection::CollectionPattern, pack_hash};
use std::collections::BTreeMap;

/// The hash section 10 lists for the example pack.
pub(super) const BOARD_HASH: &str =
    "sha256:4807e783ba664ab146624035a99f57050999483df65ac94e19a0803de8298bb7";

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
    assert_eq!(
        pack.files.keys().collect::<Vec<_>>(),
        [
            "docs.js",
            "lib.js",
            "pack.json",
            "rules/wip.js",
            "surface.d.ts"
        ]
    );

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
    assert!(m.packs.is_empty());

    let valid = &report.valid[0];
    assert_eq!(valid.operations(), ["cards", "move", "columns.list"]);
    assert_eq!(
        valid.library_functions(),
        [
            ("cards", "cards"),
            ("move", "move"),
            ("columns.list", "listColumns")
        ]
    );
    let library = valid.library.as_ref().expect("a library");
    assert_eq!(library.order(), ["docs.js", "rules/wip.js", "lib.js"]);
    assert_eq!(library.imports_of("lib.js"), ["docs.js", "rules/wip.js"]);
    assert_eq!(library.imports_of("rules/wip.js"), ["docs.js"]);
    assert_eq!(library.imports_of("docs.js"), [] as [String; 0]);
    let docs = &library.modules()["docs.js"];
    assert_eq!(
        docs.exports().keys().collect::<Vec<_>>(),
        ["allDocs", "asCard", "live"]
    );
}

/// The listing and the hash of section 10, byte for byte, from the files
/// of section 10, each ending with one line feed.
#[test]
fn the_example_pack_hashes_as_the_reference_says() {
    let listing = blocks()
        .into_iter()
        .find(|(h, _)| h == "The pack hash")
        .map(|(_, text)| text)
        .expect("the listing");
    let section = section_10();
    let start = section.find("`sha256:").expect("the hash") + 1;
    let end = section[start..].find('`').expect("its end") + start;
    let expected = &section[start..end];

    let report = check(&board(), &Settings::default());
    let hash = &report.valid[0].hash;
    assert_eq!(hash.listing, listing);
    assert_eq!(hash.to_string(), expected);
    assert_eq!(expected, BOARD_HASH);
    assert!(REFERENCE.contains(expected));
}

/// Where each module is in the page module, as section 10 says it.
#[test]
fn the_example_s_modules_are_where_the_reference_says() {
    let report = check(&board(), &Settings::default());
    let page = report.valid[0].page_module().expect("a library");
    let at: Vec<(&str, usize, usize)> = page
        .modules
        .iter()
        .map(|m| (m.path.as_str(), m.line, m.lines))
        .collect();
    assert_eq!(
        at,
        [
            ("lib.js", 1, 56),
            ("docs.js", 60, 22),
            ("rules/wip.js", 85, 14)
        ]
    );
    let words = section_10()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    for said in [
        "`lib.js` is lines 1 to 56",
        "`docs.js` starts on line 60",
        "`rules/wip.js` on line 85",
    ] {
        assert!(words.contains(said), "{said}");
    }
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

/// A pack of one operation, `tasks.move`.
pub(super) const TASKS_SURFACE: &str = "/** Tasks. */\ndeclare const tasks: {\n  /** Moves a task. @write */\n  move(id: string): Promise<string>;\n};\n";

/// The two packs of a clax, one depending on the other, are hashed so:
/// the one depended on alone, the other over it.
#[test]
fn a_clax_s_packs_are_hashed_over_their_dependencies() {
    let mut files = board();
    files.insert(
        "clax.json".into(),
        br#"{"capabilities": {"db": {}}, "packs": ["board", "tasks"]}"#.to_vec(),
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
