//! The move of a home's versions from files into git
//! ([`crate::content_move`]).

use std::collections::BTreeMap;
use std::sync::Arc;

use base64::Engine;
use clax_core::publish::{PublishRequest, validate};
use clax_core::working::ManualClock;
use clax_core::{ArtifactId, Home};
use clax_git::versions::repo_name;
use clax_git::{Repo, RepoHost};
use serde_json::json;

use super::{MOVED_NOTE, MoveStep, Moved};
use crate::Store;
use crate::native_content::{Place, staging_name};
use crate::test_util::{DAEMON, session};

/// A home under `dir` whose `config.toml` keeps new artifacts in `store`.
fn home_in(dir: &std::path::Path, store: &str) -> Home {
    let home = Home::at(dir.join("ax"));
    home.ensure_dirs().unwrap();
    std::fs::write(
        home.root().join("config.toml"),
        format!("[content]\nstore = \"{store}\"\n"),
    )
    .unwrap();
    home
}

fn open(home: &Home, clock: &Arc<ManualClock>) -> Store {
    Store::open_with_clock(home, clock.clone()).unwrap()
}

fn request(v: serde_json::Value) -> clax_core::publish::ValidatedPublish {
    let req: PublishRequest = serde_json::from_value(v).unwrap();
    validate(req).unwrap()
}

fn utf8(s: &str) -> serde_json::Value {
    json!({"content": s, "encoding": "utf8"})
}

fn binary(bytes: &[u8]) -> serde_json::Value {
    json!({"content": base64::engine::general_purpose::STANDARD.encode(bytes), "encoding": "base64"})
}

/// Every file of every version of `id`, read through the store.
fn snapshot(st: &Store, id: &ArtifactId) -> BTreeMap<(u32, String), Vec<u8>> {
    let mut out = BTreeMap::new();
    for v in st.list_versions(id).unwrap() {
        for path in v.files.keys() {
            let (bytes, _) = st
                .read_file(id, v.n, path)
                .unwrap()
                .unwrap_or_else(|| panic!("version {} {path} of {id}", v.n));
            out.insert((v.n, path.clone()), bytes);
        }
    }
    out
}

/// The rows of `id`'s versions as the store answers them.
fn rows(st: &Store, id: &ArtifactId) -> serde_json::Value {
    serde_json::to_value(st.list_versions(id).unwrap()).unwrap()
}

/// What a home made by a build before git holds: an artifact with text and
/// binary files across four versions (a carried file, a removed one, an
/// agent's publish, a restore of version 1), a fork of its version 2 with a
/// version of its own, and a one-version artifact.
struct OldHome {
    page: ArtifactId,
    fork: ArtifactId,
    plain: ArtifactId,
}

fn old_home(st: &Store) -> OldHome {
    let dot: Vec<u8> = (0..=255u8).collect();
    let (a, _) = st
        .create_artifact(
            DAEMON,
            request(json!({
                "title": "Page",
                "note": "first",
                "files": {
                    "index.html": utf8("<h1>one</h1>"),
                    "css/site.css": utf8("h1{color:red}"),
                    "img/dot.png": binary(&dot),
                }
            })),
            None,
        )
        .unwrap();
    let page = ArtifactId::parse(&a.id).unwrap();
    let agent = session(st, "claude", "h-move");
    st.publish_version(
        DAEMON,
        &page,
        request(json!({
            "if_version": 1,
            "note": "second",
            "files": {"index.html": utf8("<h1>two</h1>")}
        })),
        Some(&agent),
    )
    .unwrap();
    st.publish_version(
        DAEMON,
        &page,
        request(json!({
            "if_version": 2,
            "files": {"index.html": utf8("<h1>three</h1>"), "css/site.css": null, "js/app.js": utf8("go()")}
        })),
        None,
    )
    .unwrap();
    st.restore_version(DAEMON, &page, 1, 3, None).unwrap();
    let (f, _) = st
        .fork_artifact(DAEMON, &page, Some(2), None, None)
        .unwrap();
    let fork = ArtifactId::parse(&f.id).unwrap();
    st.publish_version(
        DAEMON,
        &fork,
        request(json!({
            "if_version": 1,
            "note": "the fork's own",
            "files": {"index.html": utf8("<h1>forked</h1>")}
        })),
        None,
    )
    .unwrap();
    let (b, _) = st
        .create_artifact(
            DAEMON,
            request(json!({"title": "Plain", "files": {"index.html": utf8("<p>plain</p>")}})),
            None,
        )
        .unwrap();
    OldHome {
        page,
        fork,
        plain: ArtifactId::parse(&b.id).unwrap(),
    }
}

fn clock() -> Arc<ManualClock> {
    Arc::new(ManualClock::at("2026-11-01T09:00:00Z"))
}

#[test]
fn a_home_in_files_moves_into_git_and_reads_back_byte_for_byte() {
    let dir = tempfile::tempdir().unwrap();
    let clock = clock();
    let home = home_in(dir.path(), "files");
    let st = open(&home, &clock);
    let old = old_home(&st);
    let ids = [old.page.clone(), old.fork.clone(), old.plain.clone()];
    let before: Vec<_> = ids
        .iter()
        .map(|id| (snapshot(&st, id), rows(&st, id)))
        .collect();
    for id in &ids {
        assert!(home.version_dir(id, 1).join("index.html").is_file());
    }
    let page_rows = st.list_versions(&old.page).unwrap();
    drop(st);

    let home = home_in(dir.path(), "git");
    clock.advance(3600);
    let st = open(&home, &clock);
    let native = st.native_content().unwrap().clone();
    let mut to_move = st.content_to_move().unwrap();
    to_move.sort_by(|a, b| a.as_str().cmp(b.as_str()));
    let mut want = ids.to_vec();
    want.sort_by(|a, b| a.as_str().cmp(b.as_str()));
    assert_eq!(to_move, want);
    let moved: BTreeMap<String, Moved> = st
        .move_all_content()
        .unwrap()
        .into_iter()
        .map(|(id, m)| (id.as_str().to_string(), m))
        .collect();
    assert_eq!(moved[old.page.as_str()], Moved::Moved(4));
    assert_eq!(moved[old.fork.as_str()], Moved::Moved(2));
    assert_eq!(moved[old.plain.as_str()], Moved::Moved(1));

    for (id, (files, rows_before)) in ids.iter().zip(&before) {
        assert_eq!(native.place(id).unwrap(), Place::Git, "{id}");
        assert_eq!(&snapshot(&st, id), files, "{id} reads back byte for byte");
        assert_eq!(&rows(&st, id), rows_before, "{id}'s rows are as they were");
        // The old files stay, marked.
        assert!(home.version_dir(id, 1).join("index.html").is_file());
        assert!(
            home.artifact_dir(id)
                .join("versions")
                .join(MOVED_NOTE)
                .is_file()
        );
        assert!(!native.host().exists(&staging_name(id)).unwrap());
    }

    // The history: one commit per version, its note, publisher and agent,
    // at its publish time; the restore is a commit of version 1's files.
    let repo = clax_core::content::wait(native.host().open(&repo_name(old.page.as_str())))
        .unwrap()
        .unwrap();
    let refs = clax_core::content::wait(repo.refs()).unwrap();
    let commit = |n: u32| {
        let id = refs[&format!("refs/tags/v{n}")];
        clax_core::content::wait(repo.read_commit_meta(&id))
            .unwrap()
            .unwrap()
    };
    let (c1, c2, c3, c4) = (commit(1), commit(2), commit(3), commit(4));
    assert!(c1.message.starts_with("first"), "{}", c1.message);
    assert!(c2.message.starts_with("second"), "{}", c2.message);
    assert_eq!(c2.trailer("Clax-Agent"), Some("claude"));
    assert_eq!(c1.trailer("Clax-Version"), Some("1"));
    assert_eq!(c4.trailer("Clax-Version"), Some("4"));
    assert_eq!(c2.parents, vec![c1.commit]);
    assert_eq!(c4.parents, vec![c3.commit]);
    assert_eq!(c4.tree, c1.tree, "the restore holds version 1's files");
    for (c, v) in [&c1, &c2, &c3, &c4].into_iter().zip(&page_rows) {
        let at = chrono::DateTime::parse_from_rfc3339(&v.created_at).unwrap();
        assert_eq!(c.author.time, at.timestamp(), "version {}", v.n);
    }
    assert_eq!(refs[clax_git::MAIN], c4.commit);
    // The fork's history runs through its source's version 2.
    let fork_repo = clax_core::content::wait(native.host().open(&repo_name(old.fork.as_str())))
        .unwrap()
        .unwrap();
    let fork_refs = clax_core::content::wait(fork_repo.refs()).unwrap();
    let f1 = clax_core::content::wait(fork_repo.read_commit_meta(&fork_refs["refs/tags/v1"]))
        .unwrap()
        .unwrap();
    assert_eq!(f1.parents, vec![c2.commit]);
    assert_eq!(
        f1.trailer("Clax-Forked-From"),
        Some(format!("{}@v2", old.page).as_str())
    );
    assert!(!fork_refs.contains_key("refs/tags/v3"));

    let recorded = st.content_moves().unwrap();
    assert_eq!(recorded.len(), 3);
    assert!(
        recorded
            .iter()
            .all(|m| m.moved_at.is_some() && m.failure.is_none())
    );

    // Moving again does nothing.
    assert!(st.content_to_move().unwrap().is_empty());
    assert_eq!(st.move_content(&old.page).unwrap(), Moved::InGit);

    // A moved artifact publishes, forks, restores and deletes in git.
    st.publish_version(
        DAEMON,
        &old.page,
        request(json!({"if_version": 4, "files": {"index.html": utf8("<h1>five</h1>")}})),
        None,
    )
    .unwrap();
    assert!(!home.version_dir(&old.page, 5).exists());
    assert_eq!(
        st.read_file(&old.page, 5, "img/dot.png")
            .unwrap()
            .unwrap()
            .0,
        (0..=255u8).collect::<Vec<u8>>()
    );
    st.restore_version(DAEMON, &old.page, 2, 5, None).unwrap();
    assert_eq!(
        st.read_file(&old.page, 6, "index.html").unwrap().unwrap().0,
        b"<h1>two</h1>"
    );
    let (f2, _) = st
        .fork_artifact(DAEMON, &old.page, Some(6), None, None)
        .unwrap();
    let f2 = ArtifactId::parse(&f2.id).unwrap();
    assert_eq!(native.place(&f2).unwrap(), Place::Git);
    assert!(!native.has_files(&f2));
    assert_eq!(
        st.read_file(&f2, 1, "index.html").unwrap().unwrap().0,
        b"<h1>two</h1>"
    );

    // The old files go only when the person cleans up, after a check.
    let dry = st.cleanup_moved_content(true).unwrap();
    assert_eq!(dry.removed.len(), 3);
    assert!(home.version_dir(&old.plain, 1).exists());
    std::fs::write(
        home.version_dir(&old.plain, 1).join("index.html"),
        "<p>edited</p>",
    )
    .unwrap();
    let done = st.cleanup_moved_content(false).unwrap();
    assert_eq!(done.removed.len(), 2);
    assert_eq!(done.kept.len(), 1);
    assert_eq!(done.kept[0].0, old.plain.as_str());
    assert!(!home.artifact_dir(&old.page).join("versions").exists());
    assert!(home.artifact_dir(&old.plain).join("versions").exists());
    assert_eq!(snapshot(&st, &old.fork), before[1].0);
    assert_eq!(
        st.read_file(&old.page, 1, "css/site.css")
            .unwrap()
            .unwrap()
            .0,
        b"h1{color:red}"
    );

    st.delete_artifact(DAEMON, &old.page).unwrap();
    assert!(!native.in_git(&old.page).unwrap());
    assert!(!home.artifact_dir(&old.page).exists());
    // The forks keep their objects.
    assert_eq!(
        st.read_file(&f2, 1, "img/dot.png").unwrap().unwrap().0,
        (0..=255u8).collect::<Vec<u8>>()
    );
}

/// A two-version artifact in files, the home then set to git.
fn one_to_move(dir: &std::path::Path) -> (Store, ArtifactId, BTreeMap<(u32, String), Vec<u8>>) {
    let (st, id, files) = one_to_move_in_files(dir);
    drop(st);
    let home = home_in(dir, "git");
    (open(&home, &clock()), id, files)
}

/// [`one_to_move`]'s artifact, on its home still set to files.
fn one_to_move_in_files(
    dir: &std::path::Path,
) -> (Store, ArtifactId, BTreeMap<(u32, String), Vec<u8>>) {
    let clock = clock();
    let home = home_in(dir, "files");
    let st = open(&home, &clock);
    let (a, _) = st
        .create_artifact(
            DAEMON,
            request(json!({"title": "T", "files": {"index.html": utf8("<p>1</p>"), "a.css": utf8("a{}")}})),
            None,
        )
        .unwrap();
    let id = ArtifactId::parse(&a.id).unwrap();
    st.publish_version(
        DAEMON,
        &id,
        request(json!({"if_version": 1, "files": {"index.html": utf8("<p>2</p>")}})),
        None,
    )
    .unwrap();
    let files = snapshot(&st, &id);
    (st, id, files)
}

#[test]
fn a_candidates_branch_stays_beside_the_assets_through_the_move_and_the_cleanup() {
    use crate::candidates::NewCandidate;
    use clax_core::content::{NewFile, VersionWrite};
    let dir = tempfile::tempdir().unwrap();
    let (st, id, files) = one_to_move_in_files(dir.path());
    let (page, pack) = (b"<p>c</p>".as_slice(), b"{}".as_slice());
    let meta = |bytes: &[u8]| clax_core::model::FileMeta {
        content_type: "text/plain".into(),
        size: bytes.len() as u64,
        sha256: Some(clax_core::audit::sha256_hex(bytes)),
    };
    let write = VersionWrite {
        carry: Vec::new(),
        put: vec![
            NewFile {
                path: "index.html",
                bytes: page,
                content_type: "text/html",
            },
            NewFile {
                path: "packs/board/pack.json",
                bytes: pack,
                content_type: "application/json",
            },
        ],
        ..Default::default()
    };
    clax_core::content::wait(st.content().write_branch(&id, "c1", 2, &write)).unwrap();
    st.propose_candidate(
        DAEMON,
        NewCandidate {
            id: "c1".into(),
            artifact: id.clone(),
            base: 2,
            publish: json!({}),
            files: BTreeMap::from([
                ("index.html".to_string(), meta(page)),
                ("packs/board/pack.json".to_string(), meta(pack)),
            ]),
            carried: Vec::new(),
            person: None,
            session_id: None,
            bot: None,
            call: None,
            payer: None,
            commit: None,
            checks: Vec::new(),
        },
    )
    .unwrap();
    drop(st);
    let home = home_in(dir.path(), "git");
    let st = Store::open(&home).unwrap();
    assert_eq!(st.move_content(&id).unwrap(), Moved::Moved(2));
    let native = st.native_content().unwrap().clone();
    let refs = clax_core::content::wait(
        native
            .host()
            .repo(&clax_git::versions::repo_name(id.as_str()))
            .unwrap()
            .unwrap()
            .refs(),
    )
    .unwrap();
    assert!(
        !refs.keys().any(|r| r.contains("candidates")),
        "the repository holds no branch: {refs:?}"
    );
    let read = |path: &str| {
        clax_core::content::wait(st.content().read_branch_file(&id, "c1", path))
            .unwrap()
            .unwrap()
    };
    assert_eq!(read("packs/board/pack.json"), pack);
    assert_eq!(snapshot(&st, &id), files);
    let done = st.cleanup_moved_content(false).unwrap();
    assert!(done.kept.is_empty(), "{:?}", done.kept);
    assert_eq!(done.removed.len(), 1, "{:?}", done.removed);
    assert_eq!(read("index.html"), page);
}

#[test]
fn a_move_stopped_after_each_step_leaves_the_artifact_readable_and_resumes() {
    for step in [
        MoveStep::Cleared,
        MoveStep::Wrote(1),
        MoveStep::Wrote(2),
        MoveStep::Verified,
        MoveStep::Switched,
    ] {
        let dir = tempfile::tempdir().unwrap();
        let (st, id, files) = one_to_move(dir.path());
        let native = st.native_content().unwrap().clone();
        let e = st.move_content_stopping(&id, Some(step)).unwrap_err();
        assert!(e.to_string().contains("stopped"), "{step:?}: {e}");
        let switched = step == MoveStep::Switched;
        assert_eq!(native.in_git(&id).unwrap(), switched, "{step:?}");
        assert_eq!(snapshot(&st, &id), files, "{step:?}: readable");
        // A store opened again (a restarted daemon) moves it.
        let home = st.home().clone();
        drop(st);
        let st = Store::open(&home).unwrap();
        let again = st.move_all_content().unwrap();
        // Cut short after its switch, the move is finished: recorded, and
        // its old files marked.
        let want = if switched {
            Moved::InGit
        } else {
            Moved::Moved(2)
        };
        assert_eq!(again, vec![(id.clone(), want)], "{step:?}");
        assert!(st.move_all_content().unwrap().is_empty(), "{step:?}: done");
        let native = st.native_content().unwrap().clone();
        assert!(native.in_git(&id).unwrap(), "{step:?}");
        assert!(!native.host().exists(&staging_name(&id)).unwrap());
        assert_eq!(snapshot(&st, &id), files, "{step:?}: read back from git");
        let recorded = st.content_moves().unwrap();
        assert_eq!(recorded.len(), 1, "{step:?}");
        assert_eq!(recorded[0].versions, Some(2), "{step:?}");
        assert!(
            home.artifact_dir(&id)
                .join("versions")
                .join(MOVED_NOTE)
                .is_file(),
            "{step:?}"
        );
    }
}

/// An artifact made with `forked_from` but files of its own (a page its
/// maker wrote, at the source's paths) moves holding its own bytes: the
/// source's history is taken only for a version 1 that holds the source's.
#[test]
fn a_forked_from_artifact_with_files_of_its_own_moves_with_them() {
    let dir = tempfile::tempdir().unwrap();
    let home = home_in(dir.path(), "files");
    let st = open(&home, &clock());
    let (s, _) = st
        .create_artifact(
            DAEMON,
            request(json!({"title": "S", "files": {"index.html": utf8("<p>source</p>")}})),
            None,
        )
        .unwrap();
    let source = ArtifactId::parse(&s.id).unwrap();
    let (f, _) = st
        .block_on(st.create_artifact_forked_from_async(
            DAEMON,
            request(json!({"title": "F", "files": {"index.html": utf8("<p>its own</p>")}})),
            None,
            false,
            Some(&source),
        ))
        .unwrap();
    let fork = ArtifactId::parse(&f.id).unwrap();
    let files = snapshot(&st, &fork);
    drop(st);
    let home = home_in(dir.path(), "git");
    let st = Store::open(&home).unwrap();
    let moved = st.move_all_content().unwrap();
    assert_eq!(
        moved,
        vec![
            (source.clone(), Moved::Moved(1)),
            (fork.clone(), Moved::Moved(1))
        ]
    );
    assert_eq!(snapshot(&st, &fork), files);
    assert!(st.move_all_content().unwrap().is_empty(), "nothing is left");
}

/// A candidate's branch dropped while a move is under way (here, between
/// a move cut short and the one that finishes it) leaves the move to
/// finish and nothing of the branch behind: the move never reads, copies
/// or keeps branches, which are beside the assets.
#[test]
fn a_branch_dropped_during_a_move_neither_fails_it_nor_stays_in_git() {
    use clax_core::content::{NewFile, VersionWrite};
    let dir = tempfile::tempdir().unwrap();
    let (st, id, files) = one_to_move_in_files(dir.path());
    let write = VersionWrite {
        carry: vec!["a.css"],
        put: vec![NewFile {
            path: "index.html",
            bytes: b"<p>c</p>",
            content_type: "text/html",
        }],
        ..Default::default()
    };
    clax_core::content::wait(st.content().write_branch(&id, "c1", 2, &write)).unwrap();
    drop(st);
    let home = home_in(dir.path(), "git");
    let st = Store::open(&home).unwrap();
    for step in [MoveStep::Cleared, MoveStep::Wrote(2)] {
        assert!(st.move_content_stopping(&id, Some(step)).is_err());
        assert_eq!(
            clax_core::content::wait(st.content().read_branch_file(&id, "c1", "a.css"))
                .unwrap()
                .unwrap(),
            b"a{}",
            "{step:?}"
        );
    }
    clax_core::content::wait(st.content().drop_branch(&id, "c1")).unwrap();
    assert_eq!(st.move_content(&id).unwrap(), Moved::Moved(2));
    assert_eq!(snapshot(&st, &id), files);
    let native = st.native_content().unwrap().clone();
    let refs = clax_core::content::wait(
        native
            .host()
            .repo(&repo_name(id.as_str()))
            .unwrap()
            .unwrap()
            .refs(),
    )
    .unwrap();
    assert!(!refs.keys().any(|r| r.contains("candidates")), "{refs:?}");
    assert_eq!(
        clax_core::content::wait(st.content().read_branch_file(&id, "c1", "index.html")).unwrap(),
        None
    );
}

#[test]
fn a_version_that_does_not_verify_leaves_the_artifact_in_files_and_says_why() {
    let dir = tempfile::tempdir().unwrap();
    let (st, id, _) = one_to_move(dir.path());
    let home = st.home().clone();
    // The same length, other bytes: what a file edited by hand holds.
    std::fs::write(home.version_dir(&id, 1).join("index.html"), "<p>X</p>").unwrap();
    let Moved::Failed(why) = st.move_content(&id).unwrap() else {
        panic!("the move verified");
    };
    assert!(why.contains("version 1's index.html has SHA-256"), "{why}");
    let native = st.native_content().unwrap().clone();
    assert!(!native.in_git(&id).unwrap());
    assert!(!native.host().exists(&staging_name(&id)).unwrap());
    let recorded = st.content_moves().unwrap();
    assert_eq!(recorded[0].failure.as_deref(), Some(why.as_str()));
    assert_eq!(recorded[0].moved_at, None);
    // It keeps working in files.
    st.publish_version(
        DAEMON,
        &id,
        request(json!({"if_version": 2, "files": {"index.html": utf8("<p>3</p>")}})),
        None,
    )
    .unwrap();
    assert!(home.version_dir(&id, 3).join("index.html").is_file());
    assert_eq!(
        st.read_file(&id, 2, "index.html").unwrap().unwrap().0,
        b"<p>2</p>"
    );
    // Repaired, it moves.
    std::fs::write(home.version_dir(&id, 1).join("index.html"), "<p>1</p>").unwrap();
    assert_eq!(st.move_content(&id).unwrap(), Moved::Moved(3));
    let recorded = st.content_moves().unwrap();
    assert_eq!(recorded[0].failure, None);
    assert_eq!(recorded[0].versions, Some(3));
}

/// A failed move of an artifact since deleted is no longer reported: the
/// delete clears its row, and a row a home kept from before is not
/// listed (`clax doctor` and `clax content status` read the list).
#[test]
fn a_failed_move_of_a_deleted_artifact_is_not_reported() {
    let dir = tempfile::tempdir().unwrap();
    let (st, id, _) = one_to_move(dir.path());
    let home = st.home().clone();
    std::fs::write(home.version_dir(&id, 1).join("index.html"), "<p>X</p>").unwrap();
    assert!(matches!(st.move_content(&id).unwrap(), Moved::Failed(_)));
    assert_eq!(st.content_moves().unwrap().len(), 1);
    st.delete_artifact(DAEMON, &id).unwrap();
    assert_eq!(st.content_moves().unwrap(), []);
    let db = rusqlite::Connection::open(home.db_path()).unwrap();
    let rows: i64 = db
        .query_row("SELECT count(*) FROM content_moves", [], |r| r.get(0))
        .unwrap();
    assert_eq!(rows, 0, "the delete cleared its row");
    // A row left from before the delete cleared it.
    db.execute(
        "INSERT INTO content_moves (artifact_id, tried_at, failure) VALUES (?1, 'x', 'why')",
        [id.as_str()],
    )
    .unwrap();
    assert_eq!(st.content_moves().unwrap(), []);
}

/// A move that errs (a version file that cannot be read), rather than
/// one that fails verification, records its error as the failure, and a
/// later move that succeeds clears it.
#[test]
fn a_move_that_errs_records_why() {
    let dir = tempfile::tempdir().unwrap();
    let (st, id, _) = one_to_move(dir.path());
    let home = st.home().clone();
    let css = clax_core::content::fs::file_path(&home, &id, 1, "a.css");
    std::fs::remove_file(&css).unwrap();
    std::fs::create_dir(&css).unwrap();
    assert!(st.move_content(&id).is_err(), "reading a directory errs");
    let moved = st.move_all_content().unwrap();
    let [(moved_id, Moved::Failed(why))] = &moved[..] else {
        panic!("{moved:?}");
    };
    assert_eq!(moved_id, &id);
    let recorded = st.content_moves().unwrap();
    assert_eq!(recorded.len(), 1);
    assert_eq!(recorded[0].failure.as_deref(), Some(why.as_str()));
    assert_eq!(recorded[0].moved_at, None);
    assert!(!st.native_content().unwrap().in_git(&id).unwrap());
    std::fs::remove_dir(&css).unwrap();
    std::fs::write(&css, "a{}").unwrap();
    assert_eq!(
        st.move_all_content().unwrap(),
        [(id.clone(), Moved::Moved(2))]
    );
    assert_eq!(st.content_moves().unwrap()[0].failure, None);
}

/// The manifest hash of `files` counting every file, a root `clax.json`
/// included: a version's `content_sha256` as builds before content
/// hashes left `clax.json` out wrote it.
fn hash_counting_every_file(files: &BTreeMap<String, clax_core::model::FileMeta>) -> String {
    let mut manifest = Vec::new();
    for (path, meta) in files {
        let sha = meta.sha256.as_deref().unwrap();
        manifest.extend_from_slice(format!("{path}\0{sha}\0{}\n", meta.size).as_bytes());
    }
    format!("sha256:{}", clax_core::audit::sha256_hex(&manifest))
}

/// A version whose `content_sha256` counts its root `clax.json`, as one
/// written before content hashes left that file out does, moves; a
/// `content_sha256` neither way gives still fails the move.
#[test]
fn a_version_hashed_with_its_clax_json_counted_moves() {
    let dir = tempfile::tempdir().unwrap();
    let home = home_in(dir.path(), "files");
    let st = open(&home, &clock());
    let (a, _) = st
        .create_artifact(
            DAEMON,
            request(json!({"title": "T", "files": {
                "index.html": utf8("<p>1</p>"),
                "clax.json": utf8(r#"{"capabilities": {"db": {}}}"#),
            }})),
            None,
        )
        .unwrap();
    let id = ArtifactId::parse(&a.id).unwrap();
    let v = st.list_versions(&id).unwrap().remove(0);
    assert!(v.files.contains_key("clax.json"), "{:?}", v.files.keys());
    let old = hash_counting_every_file(&v.files);
    assert_ne!(Some(old.as_str()), v.content_sha256.as_deref());
    drop(st);
    let st = open(&home_in(dir.path(), "git"), &clock());
    let db = rusqlite::Connection::open(home.db_path()).unwrap();
    let set = |hash: &str| {
        db.execute(
            "UPDATE versions SET content_sha256 = ?2 WHERE artifact_id = ?1 AND n = 1",
            [id.as_str(), hash],
        )
        .unwrap();
    };
    set(&format!("sha256:{}", "0".repeat(64)));
    let Moved::Failed(why) = st.move_content(&id).unwrap() else {
        panic!("a content_sha256 of no files moved");
    };
    assert!(why.contains("content_sha256"), "{why}");
    set(&old);
    assert_eq!(st.move_content(&id).unwrap(), Moved::Moved(1));
    assert_eq!(st.content_moves().unwrap()[0].failure, None);
}

#[test]
fn a_home_that_keeps_new_artifacts_in_files_moves_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let clock = clock();
    let home = home_in(dir.path(), "files");
    let st = open(&home, &clock);
    let id = crate::test_util::artifact(&st, None);
    assert!(st.move_all_content().unwrap().is_empty());
    assert_eq!(
        st.native_content().unwrap().place(&id).unwrap(),
        Place::Files
    );
    assert!(home.version_dir(&id, 1).join("index.html").is_file());
}

#[test]
fn a_store_refuses_a_repository_database_newer_than_itself() {
    let dir = tempfile::tempdir().unwrap();
    let clock = clock();
    let home = home_in(dir.path(), "git");
    drop(open(&home, &clock));
    rusqlite::Connection::open(crate::repos::repos_path(&home))
        .unwrap()
        .execute_batch(&format!(
            "PRAGMA user_version={}",
            crate::repos::SCHEMA_VERSION + 1
        ))
        .unwrap();
    let Err(e) = Store::open_with_clock(&home, clock) else {
        panic!("a repos.db newer than this build was opened");
    };
    assert!(e.to_string().contains("upgrade clax"), "{e}");
}

/// Reads of a file in git and in files, timed: what serving one file of a
/// version costs in each store. Prints the numbers and asserts nothing
/// about them; run on demand with `--ignored`.
#[test]
#[ignore = "a measurement, run on demand"]
#[expect(
    clippy::disallowed_methods,
    reason = "a benchmark measures real time and judges nothing by it"
)]
fn bench_read_file() {
    for (label, size) in [
        ("1 KiB", 1usize << 10),
        ("64 KiB", 64 << 10),
        ("4 MiB", 4 << 20),
    ] {
        let bytes: Vec<u8> = (0..size).map(|i| (i % 251) as u8).collect();
        let mut line = format!("{label}:");
        for store in ["files", "git"] {
            let dir = tempfile::tempdir().unwrap();
            let home = home_in(dir.path(), store);
            let st = Store::open(&home).unwrap();
            let mut files = serde_json::Map::new();
            files.insert("index.html".into(), utf8("<p>i</p>"));
            for k in 0..40 {
                files.insert(
                    format!("assets/f{k}.bin"),
                    binary(&bytes[..size.min(1 << 10)]),
                );
            }
            files.insert("big.bin".into(), binary(&bytes));
            let (a, _) = st
                .create_artifact(DAEMON, request(json!({"title": "B", "files": files})), None)
                .unwrap();
            let id = ArtifactId::parse(&a.id).unwrap();
            let content = st.content().clone();
            let reads = if size > 1 << 20 { 50 } else { 2000 };
            let start = std::time::Instant::now();
            for _ in 0..reads {
                let got = clax_core::content::wait(content.read_file(&id, 1, "big.bin")).unwrap();
                assert_eq!(got.map(|b| b.len()), Some(size));
            }
            let per = start.elapsed() / reads;
            line.push_str(&format!(" {store} {per:?}/read"));
        }
        println!("{line}");
    }
}
