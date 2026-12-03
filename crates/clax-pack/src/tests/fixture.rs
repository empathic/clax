//! The example clax as files (`crates/clax-pack/fixtures/board`), which
//! other crates' tests check and run: byte for byte the text of the
//! reference's section 12, and valid, with the hash it lists.

use super::{board, check};
use crate::Settings;
use std::collections::BTreeMap;
use std::path::Path;

/// Every file under `dir`, by path from it, `/` between segments.
fn files_under(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut out = BTreeMap::new();
    let mut todo = vec![dir.to_path_buf()];
    while let Some(d) = todo.pop() {
        for entry in std::fs::read_dir(&d).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                todo.push(path);
            } else {
                let rel = path.strip_prefix(dir).unwrap();
                let rel: Vec<String> = rel
                    .components()
                    .map(|c| c.as_os_str().to_string_lossy().into_owned())
                    .collect();
                out.insert(rel.join("/"), std::fs::read(&path).unwrap());
            }
        }
    }
    out
}

#[test]
fn the_fixture_is_the_reference_s_example_byte_for_byte() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/board");
    let fixture = files_under(&dir);
    let reference = board();
    assert_eq!(
        fixture.keys().collect::<Vec<_>>(),
        reference.keys().collect::<Vec<_>>()
    );
    for (path, bytes) in &reference {
        assert!(
            fixture[path] == *bytes,
            "{path} differs from the reference's section 12"
        );
    }
    let report = check(&fixture, &Settings::default());
    assert!(report.ok(), "{:#?}", report.refusals);
    assert_eq!(
        report.valid[0].hash.to_string(),
        "sha256:cf89c818baf895c740d247276018525cf23ffcdab0980aa8d245df974d017771"
    );
}
