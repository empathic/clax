use super::fake::{self, hash_of};
use crate::Store;
use crate::test_util::{DAEMON, content_version_exists, store};
use clax_core::content::ContentStore;
use clax_core::packs::VersionPack;
use clax_core::publish::{PublishRequest, ValidatedPublish, validate};
use clax_core::{ArtifactId, CoreError, Home};
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

const BOARD: &str = r#"{"capabilities": {}, "contract": "clax@1.0", "packs": ["board"]}"#;
const PACK_JSON: &str = r#"{"clax_pack": "1.0"}"#;

/// A publish of `files` (`None` removes one) over version `if_version`.
fn publish(files: &[(&str, Option<&str>)], if_version: Option<u32>) -> ValidatedPublish {
    let files: serde_json::Map<String, serde_json::Value> = files
        .iter()
        .map(|(p, t)| {
            let v = t.map_or(
                serde_json::Value::Null,
                |t| json!({"content": t, "encoding": "utf8"}),
            );
            (p.to_string(), v)
        })
        .collect();
    // Every new version declares its root contract: in the `clax.json`
    // it writes, or as the publish's argument.
    let mut files = files;
    let written = match files.get_mut("clax.json") {
        Some(Value::Object(f)) => {
            let text = f["content"].as_str().unwrap_or_default();
            if let Ok(Value::Object(mut m)) = serde_json::from_str::<Value>(text)
                && !m.contains_key("contract")
            {
                m.insert("contract".into(), json!("clax@1.0"));
                f.insert("content".into(), json!(Value::Object(m).to_string()));
            }
            true
        }
        _ => false,
    };
    let contract = (!written).then_some("clax@1.0");
    let req: PublishRequest = serde_json::from_value(json!({
        "title": "Board", "files": files, "if_version": if_version, "contract": contract,
    }))
    .unwrap();
    validate(req).unwrap()
}

/// A first version listing the pack `board`, with its `pack.json`.
fn with_board() -> ValidatedPublish {
    publish(
        &[
            ("index.html", Some("<p>1")),
            ("clax.json", Some(BOARD)),
            ("packs/board/pack.json", Some(PACK_JSON)),
        ],
        None,
    )
}

fn create(st: &Store, p: ValidatedPublish) -> ArtifactId {
    let (a, _) = st.create_artifact(DAEMON, p, None).unwrap();
    ArtifactId::parse(&a.id).unwrap()
}

fn board_pack() -> VersionPack {
    VersionPack {
        name: "board".into(),
        hash: hash_of("board", PACK_JSON.as_bytes()),
        clax_pack: "1.0".into(),
        data: 1,
    }
}

#[test]
fn carried_files_are_given_as_the_version_below_holds_them() {
    let (_d, st) = store();
    let check = fake::accept(&st);
    let id = create(&st, with_board());
    // Only the page is sent: clax.json and the pack are carried.
    st.publish_version(
        DAEMON,
        &id,
        publish(&[("index.html", Some("<p>2"))], Some(1)),
        None,
    )
    .unwrap();
    let seen = check.seen();
    assert_eq!(seen.len(), 2);
    let two = &seen[1];
    assert_eq!((two.artifact.clone(), two.n), (id.clone(), 2));
    assert_eq!(two.packs, ["board"]);
    assert_eq!(
        two.paths,
        ["clax.json", "index.html", "packs/board/pack.json"]
    );
    assert_eq!(two.read["clax.json"], BOARD.as_bytes());
    assert_eq!(two.read["packs/board/pack.json"], PACK_JSON.as_bytes());
    // Recorded with each version.
    assert_eq!(st.version_packs(&id, 1).unwrap(), [board_pack()]);
    assert_eq!(st.version_packs(&id, 2).unwrap(), [board_pack()]);
    // A version that removes clax.json lists none: not asked, nothing
    // recorded.
    st.publish_version(
        DAEMON,
        &id,
        publish(
            &[("index.html", Some("<p>3")), ("clax.json", None)],
            Some(2),
        ),
        None,
    )
    .unwrap();
    assert_eq!(check.seen().len(), 2);
    assert_eq!(st.version_packs(&id, 3).unwrap(), []);
}

#[test]
fn every_way_of_making_a_version_asks_the_check_once() {
    let (_d, st) = store();
    let check = fake::accept(&st);
    let asked = |what: &str, before: usize| {
        assert_eq!(check.seen().len(), before + 1, "{what}");
        check.seen().last().unwrap().clone()
    };
    // Create.
    let id = create(&st, with_board());
    assert_eq!(asked("create", 0).n, 1);
    // Publish.
    st.publish_version(
        DAEMON,
        &id,
        publish(&[("index.html", Some("<p>2"))], Some(1)),
        None,
    )
    .unwrap();
    assert_eq!(asked("publish", 1).n, 2);
    // Restore.
    st.restore_version(DAEMON, &id, 1, 2, None).unwrap();
    let restored = asked("restore", 2);
    assert_eq!(restored.n, 3);
    assert_eq!(restored.read["packs/board/pack.json"], PACK_JSON.as_bytes());
    assert_eq!(st.version_packs(&id, 3).unwrap(), [board_pack()]);
    // A draft's first version.
    let draft = st.create_draft(DAEMON, Some(&id), with_board()).unwrap();
    assert_eq!(asked("draft", 3).n, 1);
    let draft_id = ArtifactId::parse(&draft.artifact.id).unwrap();
    assert_eq!(st.version_packs(&draft_id, 1).unwrap(), [board_pack()]);
    // A fork: the source version's tree, recorded as the fork's version 1.
    let (forked, _) = st.fork_artifact(DAEMON, &id, Some(2), None, None).unwrap();
    let fork = asked("fork", 4);
    let fork_id = ArtifactId::parse(&forked.id).unwrap();
    assert_eq!((fork.artifact.clone(), fork.n), (fork_id.clone(), 1));
    assert_eq!(fork.read["clax.json"], BOARD.as_bytes());
    assert_eq!(st.version_packs(&fork_id, 1).unwrap(), [board_pack()]);
    // A job's publish step publishes through the same path (crate::jobs);
    // a live page's snapshot is its page alone, which lists no pack.
}

#[test]
fn a_refused_version_writes_no_content_and_no_row() {
    let (_d, st) = store();
    let check = fake::accept(&st);
    let id = create(&st, with_board());
    check.refuse(true);
    let e = st
        .publish_version(
            DAEMON,
            &id,
            publish(&[("index.html", Some("<p>2"))], Some(1)),
            None,
        )
        .unwrap_err();
    let CoreError::PackRefused(r) = e else {
        panic!("{e:?}")
    };
    assert_eq!(r.code, "invalid_pack");
    assert_eq!(r.detail["refusals"][0]["place"], "/needs/db/read/2");
    assert_eq!(st.get_artifact(&id).unwrap().unwrap().current_version, 1);
    assert!(st.get_version(&id, 2).unwrap().is_none());
    assert!(!content_version_exists(&st, &id, 2), "no content written");
    assert_eq!(st.version_packs(&id, 2).unwrap(), []);
    // A refused first version leaves no artifact.
    let before = st.list_artifacts().unwrap().len();
    let e = st.create_artifact(DAEMON, with_board(), None).unwrap_err();
    assert!(matches!(e, CoreError::PackRefused(_)), "{e:?}");
    assert_eq!(st.list_artifacts().unwrap().len(), before);
    // A fork of a version whose packs are refused now is refused.
    let e = st.fork_artifact(DAEMON, &id, None, None, None).unwrap_err();
    assert!(matches!(e, CoreError::PackRefused(_)), "{e:?}");
    assert_eq!(st.list_artifacts().unwrap().len(), before);
}

#[test]
fn with_no_check_a_version_that_lists_packs_is_refused_and_any_other_is_not() {
    let (_d, st) = store();
    let unavailable = |e: CoreError| {
        assert!(
            matches!(
                e,
                CoreError::Invalid {
                    code: "packs_unavailable",
                    ..
                }
            ),
            "{e:?}"
        );
    };
    unavailable(st.create_artifact(DAEMON, with_board(), None).unwrap_err());
    // No bot, an empty packs, and a packs/ directory of the page's
    // own: ordinary files.
    for manifest in [
        r#"{"capabilities": {}}"#,
        r#"{"capabilities": {}, "contract": "clax@1.0", "packs": []}"#,
    ] {
        let id = create(
            &st,
            publish(
                &[
                    ("index.html", Some("<p>1")),
                    ("clax.json", Some(manifest)),
                    ("packs/board/pack.json", Some("not a pack")),
                ],
                None,
            ),
        );
        st.publish_version(
            DAEMON,
            &id,
            publish(&[("index.html", Some("<p>2"))], Some(1)),
            None,
        )
        .unwrap();
        assert_eq!(st.version_packs(&id, 2).unwrap(), []);
    }
    // A version a check accepted, then no check: its next version and its
    // fork are refused, not carried unchecked.
    fake::accept(&st);
    let id = create(&st, with_board());
    *st.version_check.write().unwrap() = None;
    unavailable(
        st.publish_version(
            DAEMON,
            &id,
            publish(&[("index.html", Some("<p>2"))], Some(1)),
            None,
        )
        .unwrap_err(),
    );
    unavailable(st.fork_artifact(DAEMON, &id, None, None, None).unwrap_err());
}

/// A content store in memory that counts the files read.
#[derive(Default)]
struct Counting {
    inner: clax_core::content::memory::MemContent,
    reads: AtomicUsize,
}

#[async_trait::async_trait]
impl ContentStore for Counting {
    async fn read_file(
        &self,
        id: &ArtifactId,
        n: u32,
        path: &str,
    ) -> clax_core::Result<Option<Vec<u8>>> {
        self.reads.fetch_add(1, Ordering::Relaxed);
        self.inner.read_file(id, n, path).await
    }
    async fn write_version(
        &self,
        id: &ArtifactId,
        n: u32,
        write: &clax_core::content::VersionWrite<'_>,
    ) -> clax_core::Result<()> {
        self.inner.write_version(id, n, write).await
    }
    async fn remove_version(&self, id: &ArtifactId, n: u32) -> clax_core::Result<()> {
        self.inner.remove_version(id, n).await
    }
    async fn delete_artifact(&self, id: &ArtifactId) -> clax_core::Result<()> {
        self.inner.delete_artifact(id).await
    }
    async fn put_asset(
        &self,
        key: &clax_core::content::AssetKey,
        bytes: &[u8],
    ) -> clax_core::Result<()> {
        self.inner.put_asset(key, bytes).await
    }
    async fn read_asset(
        &self,
        key: &clax_core::content::AssetKey,
    ) -> clax_core::Result<Option<Vec<u8>>> {
        self.inner.read_asset(key).await
    }
    async fn delete_asset(&self, key: &clax_core::content::AssetKey) -> clax_core::Result<()> {
        self.inner.delete_asset(key).await
    }
}

#[test]
fn a_version_that_lists_no_packs_reads_no_file_for_the_check() {
    let dir = tempfile::tempdir().unwrap();
    let content = Arc::new(Counting::default());
    let st = Store::open(&Home::at(dir.path().join("ax")))
        .unwrap()
        .with_content(content.clone());
    let check = fake::accept(&st);
    let reads = || content.reads.load(Ordering::Relaxed);
    let page = |n: u32| format!("<p>{}", n + 1);
    // A declaration and no packs/ path, carried by each publish: no file
    // read for the check (each publish reads the carried clax.json once,
    // for its root contract).
    let id = create(
        &st,
        publish(
            &[
                ("index.html", Some("<p>1")),
                ("clax.json", Some(r#"{"capabilities": {"db": {}}}"#)),
            ],
            None,
        ),
    );
    let before = reads();
    for n in 1..4 {
        st.publish_version(
            DAEMON,
            &id,
            publish(&[("index.html", Some(&page(n)))], Some(n)),
            None,
        )
        .unwrap();
    }
    assert_eq!(reads(), before + 3, "the root's read alone");
    // A packs/ directory of the page's own, listed by no packs: the
    // carried clax.json is read, one file a publish, and says there are
    // no packs; the check is not asked.
    st.publish_version(
        DAEMON,
        &id,
        publish(
            &[
                ("index.html", Some("<p>5")),
                ("packs/board/pack.json", Some(PACK_JSON)),
            ],
            Some(4),
        ),
        None,
    )
    .unwrap();
    let before = reads();
    st.publish_version(
        DAEMON,
        &id,
        publish(&[("index.html", Some("<p>6"))], Some(5)),
        None,
    )
    .unwrap();
    assert_eq!(
        reads(),
        before + 2,
        "clax.json, for the root and the listing"
    );
    assert!(check.seen().is_empty(), "the check is not asked");
    // Once it lists a pack, every version is checked.
    st.publish_version(
        DAEMON,
        &id,
        publish(
            &[("index.html", Some("<p>7")), ("clax.json", Some(BOARD))],
            Some(6),
        ),
        None,
    )
    .unwrap();
    st.publish_version(
        DAEMON,
        &id,
        publish(&[("index.html", Some("<p>8"))], Some(7)),
        None,
    )
    .unwrap();
    assert_eq!(check.seen().len(), 2);
}

/// A version that lists packs is checked whether or not the version below
/// recorded rows: with v1's rows gone, a carried broken pack is still
/// refused, and so is a fork of v1.
/// A version that carries a `clax.json` listing packs and removes every
/// file under `packs/` still lists them: the check is asked, and refuses
/// it as the real one refuses a missing pack.
#[test]
fn removing_every_pack_file_under_a_carried_listing_is_checked() {
    let (_d, st) = store();
    let check = fake::accept(&st);
    let id = create(&st, with_board());
    check.refuse(true);
    let e = st
        .publish_version(
            DAEMON,
            &id,
            publish(
                &[
                    ("index.html", Some("<p>2")),
                    ("packs/board/pack.json", None),
                ],
                Some(1),
            ),
            None,
        )
        .unwrap_err();
    assert!(matches!(e, CoreError::PackRefused(_)), "{e:?}");
    let seen = check.seen();
    assert_eq!(seen.len(), 2);
    assert_eq!(seen[1].packs, ["board"]);
    assert_eq!(seen[1].paths, ["clax.json", "index.html"]);
}

#[test]
fn a_version_that_lists_packs_is_checked_whatever_the_rows_below() {
    let (_d, st) = store();
    let check = fake::accept(&st);
    let id = create(&st, with_board());
    st.with_write(|c| {
        c.execute(
            "DELETE FROM pack_versions WHERE artifact_id = ?1",
            [id.as_str()],
        )?;
        Ok(())
    })
    .unwrap();
    check.refuse(true);
    let e = st
        .publish_version(
            DAEMON,
            &id,
            publish(&[("index.html", Some("<p>2"))], Some(1)),
            None,
        )
        .unwrap_err();
    assert!(matches!(e, CoreError::PackRefused(_)), "{e:?}");
    let e = st.fork_artifact(DAEMON, &id, None, None, None).unwrap_err();
    assert!(matches!(e, CoreError::PackRefused(_)), "{e:?}");
    assert_eq!(check.seen().len(), 3);
}

/// An answer that does not name each listed pack once, or whose hash the
/// store does not keep, refuses the version before anything is written.
#[test]
fn a_wrong_answer_from_the_check_writes_nothing() {
    let (_d, st) = store();
    let check = fake::accept(&st);
    let id = create(&st, with_board());
    let good = board_pack();
    for answer in [
        vec![],
        vec![good.clone(), good.clone()],
        vec![VersionPack {
            name: "notes".into(),
            ..good.clone()
        }],
        vec![VersionPack {
            hash: "sha256:XY".into(),
            ..good.clone()
        }],
    ] {
        *check.answer.lock().unwrap() = Some(answer.clone());
        let e = st
            .publish_version(
                DAEMON,
                &id,
                publish(&[("index.html", Some("<p>2"))], Some(1)),
                None,
            )
            .unwrap_err();
        assert!(
            matches!(
                &e,
                CoreError::Invalid {
                    code: "internal",
                    ..
                }
            ),
            "{answer:?}: {e:?}"
        );
        assert!(st.get_version(&id, 2).unwrap().is_none());
        assert!(
            !content_version_exists(&st, &id, 2),
            "{answer:?}: no content written"
        );
    }
    // A move of a thread between live pages never copies a version that
    // lists packs (`crate::site`): checked by `refuse_listed_packs`.
    let v1 = st.get_version(&id, 1).unwrap().unwrap();
    let e = st
        .block_on(st.refuse_listed_packs(&id, 1, &v1.files))
        .unwrap_err();
    assert!(
        matches!(
            e,
            CoreError::Invalid {
                code: "invalid_argument",
                ..
            }
        ),
        "{e:?}"
    );
}
