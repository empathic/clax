//! The rules every [`ContentStore`] keeps, as checks any implementation can
//! run: `content::contract::run(&store).await` panics on the first rule it
//! breaks. Each check uses artifacts of its own, so they share one store.
//! Built in every build, so other crates' tests run it without turning on a
//! feature of this crate.

use super::{AssetKey, ContentStore, NewFile, VersionMeta, VersionWrite};
use crate::ArtifactId;

/// Runs every check against `c`.
pub async fn run(c: &dyn ContentStore) {
    absent_content_reads_as_none(c).await;
    a_version_reads_back_file_by_file(c).await;
    carried_files_keep_their_bytes_and_versions_never_change(c).await;
    a_present_version_is_never_replaced(c).await;
    a_failed_write_leaves_nothing(c).await;
    an_unrecorded_version_can_be_removed_and_written_again(c).await;
    a_version_keeps_the_step_mark_it_was_written_with(c).await;
    versions_are_written_in_order_and_only_the_newest_is_removed(c).await;
    a_copy_holds_the_source_files(c).await;
    a_fork_makes_version_one_of_a_new_artifact(c).await;
    deleting_an_artifact_removes_only_its_content(c).await;
    assets_are_stored_read_and_deleted(c).await;
    clips_are_stored_replaced_read_and_deleted(c).await;
    blobs_are_kept_by_their_hash(c).await;
    a_branch_is_kept_beside_the_versions_and_never_becomes_one(c).await;
    a_branch_goes_with_its_artifact(c).await;
}

fn file<'a>(path: &'a str, bytes: &'a [u8]) -> NewFile<'a> {
    NewFile {
        path,
        bytes,
        content_type: "application/octet-stream",
    }
}

fn puts<'a>(files: &[(&'a str, &'a [u8])]) -> VersionWrite<'a> {
    VersionWrite {
        carry: Vec::new(),
        put: files.iter().map(|(p, b)| file(p, b)).collect(),
        ..Default::default()
    }
}

fn asset(id: &ArtifactId, ext: &str) -> AssetKey {
    AssetKey {
        artifact: id.clone(),
        id: crate::new_ulid(),
        ext: ext.into(),
    }
}

async fn read(c: &dyn ContentStore, id: &ArtifactId, n: u32, path: &str) -> Option<Vec<u8>> {
    c.read_file(id, n, path).await.expect("read_file")
}

pub async fn absent_content_reads_as_none(c: &dyn ContentStore) {
    let id = ArtifactId::generate();
    assert_eq!(read(c, &id, 1, "index.html").await, None);
    c.write_version(&id, 1, &puts(&[("index.html", b"<p>1")]))
        .await
        .unwrap();
    assert_eq!(read(c, &id, 1, "missing.js").await, None);
    assert_eq!(read(c, &id, 1, "index.html/x").await, None);
    assert_eq!(read(c, &id, 2, "index.html").await, None);
    assert_eq!(c.read_asset(&asset(&id, "png")).await.unwrap(), None);
}

pub async fn a_version_reads_back_file_by_file(c: &dyn ContentStore) {
    let id = ArtifactId::generate();
    let binary: Vec<u8> = (0..=255).collect();
    c.write_version(
        &id,
        1,
        &puts(&[
            ("index.html", b"<p>1"),
            ("a/b/deep.js", b"deep()"),
            ("empty.txt", b""),
            ("bin.dat", &binary),
        ]),
    )
    .await
    .unwrap();
    assert_eq!(read(c, &id, 1, "index.html").await.unwrap(), b"<p>1");
    assert_eq!(read(c, &id, 1, "a/b/deep.js").await.unwrap(), b"deep()");
    assert_eq!(read(c, &id, 1, "empty.txt").await.unwrap(), b"");
    assert_eq!(read(c, &id, 1, "bin.dat").await.unwrap(), binary);
}

pub async fn carried_files_keep_their_bytes_and_versions_never_change(c: &dyn ContentStore) {
    let id = ArtifactId::generate();
    c.write_version(
        &id,
        1,
        &puts(&[
            ("index.html", b"<p>1"),
            ("app.js", b"one"),
            ("gone.css", b"x"),
        ]),
    )
    .await
    .unwrap();
    let w = VersionWrite {
        carry: vec!["app.js"],
        put: vec![file("index.html", b"<p>2"), file("new.js", b"two")],
        ..Default::default()
    };
    c.write_version(&id, 2, &w).await.unwrap();
    assert_eq!(read(c, &id, 2, "index.html").await.unwrap(), b"<p>2");
    assert_eq!(read(c, &id, 2, "app.js").await.unwrap(), b"one");
    assert_eq!(read(c, &id, 2, "new.js").await.unwrap(), b"two");
    assert_eq!(read(c, &id, 2, "gone.css").await, None, "not carried");
    // Version 1 is as it was written.
    assert_eq!(read(c, &id, 1, "index.html").await.unwrap(), b"<p>1");
    assert_eq!(read(c, &id, 1, "gone.css").await.unwrap(), b"x");
    assert_eq!(read(c, &id, 1, "new.js").await, None);
}

pub async fn a_present_version_is_never_replaced(c: &dyn ContentStore) {
    let id = ArtifactId::generate();
    c.write_version(&id, 1, &puts(&[("index.html", b"first")]))
        .await
        .unwrap();
    let again = c
        .write_version(&id, 1, &puts(&[("index.html", b"second"), ("x.js", b"x")]))
        .await;
    assert!(again.is_err(), "a second write of version 1 succeeded");
    assert_eq!(read(c, &id, 1, "index.html").await.unwrap(), b"first");
    assert_eq!(read(c, &id, 1, "x.js").await, None);
    let to = ArtifactId::generate();
    c.write_version(&to, 1, &puts(&[("index.html", b"kept")]))
        .await
        .unwrap();
    assert!(
        c.copy_version(&id, 1, &["index.html"], &to, 1)
            .await
            .is_err(),
        "a copy replaced a present version"
    );
    assert_eq!(read(c, &to, 1, "index.html").await.unwrap(), b"kept");
}

pub async fn a_failed_write_leaves_nothing(c: &dyn ContentStore) {
    let id = ArtifactId::generate();
    c.write_version(&id, 1, &puts(&[("index.html", b"<p>1")]))
        .await
        .unwrap();
    let w = VersionWrite {
        carry: vec!["not-there.js"],
        put: vec![file("index.html", b"<p>2")],
        ..Default::default()
    };
    assert!(c.write_version(&id, 2, &w).await.is_err());
    assert_eq!(read(c, &id, 2, "index.html").await, None);
    let to = ArtifactId::generate();
    assert!(
        c.copy_version(&id, 1, &["index.html", "not-there.js"], &to, 1)
            .await
            .is_err()
    );
    assert_eq!(read(c, &to, 1, "index.html").await, None);
    // Nothing left behind blocks the next write of either version.
    c.write_version(&id, 2, &puts(&[("index.html", b"<p>2")]))
        .await
        .unwrap();
    c.copy_version(&id, 1, &["index.html"], &to, 1)
        .await
        .unwrap();
    assert_eq!(read(c, &id, 2, "index.html").await.unwrap(), b"<p>2");
    assert_eq!(read(c, &to, 1, "index.html").await.unwrap(), b"<p>1");
}

pub async fn an_unrecorded_version_can_be_removed_and_written_again(c: &dyn ContentStore) {
    let id = ArtifactId::generate();
    c.write_version(&id, 1, &puts(&[("index.html", b"<p>1")]))
        .await
        .unwrap();
    c.write_version(&id, 2, &puts(&[("index.html", b"lost"), ("f.js", b"f")]))
        .await
        .unwrap();
    c.remove_version(&id, 2).await.unwrap();
    assert_eq!(read(c, &id, 2, "index.html").await, None);
    assert_eq!(read(c, &id, 2, "f.js").await, None);
    c.remove_version(&id, 2).await.unwrap();
    c.remove_version(&ArtifactId::generate(), 1).await.unwrap();
    assert_eq!(read(c, &id, 1, "index.html").await.unwrap(), b"<p>1");
    let w = VersionWrite {
        carry: vec!["index.html"],
        put: Vec::new(),
        ..Default::default()
    };
    c.write_version(&id, 2, &w).await.unwrap();
    assert_eq!(read(c, &id, 2, "index.html").await.unwrap(), b"<p>1");
    assert_eq!(read(c, &id, 2, "f.js").await, None);
}

pub async fn a_version_keeps_the_step_mark_it_was_written_with(c: &dyn ContentStore) {
    let id = ArtifactId::generate();
    let marked = |n: u32, step: Option<&str>| VersionWrite {
        carry: Vec::new(),
        put: vec![file("index.html", b"<p>")],
        meta: VersionMeta {
            step: step.map(str::to_string),
            note: Some(format!("version {n}")),
            ..Default::default()
        },
    };
    assert_eq!(c.unrecorded_step(&id, 1).await.unwrap(), None, "no version");
    c.write_version(&id, 1, &marked(1, None)).await.unwrap();
    assert_eq!(c.unrecorded_step(&id, 1).await.unwrap(), None, "no mark");
    c.write_version(&id, 2, &marked(2, Some(r#"["j1","publish:1"]"#)))
        .await
        .unwrap();
    assert_eq!(
        c.unrecorded_step(&id, 2).await.unwrap().as_deref(),
        Some(r#"["j1","publish:1"]"#)
    );
    assert_eq!(c.unrecorded_step(&id, 1).await.unwrap(), None);
    // The mark goes with the version, and a write without one has none.
    c.remove_version(&id, 2).await.unwrap();
    assert_eq!(c.unrecorded_step(&id, 2).await.unwrap(), None);
    c.write_version(&id, 2, &marked(2, None)).await.unwrap();
    assert_eq!(c.unrecorded_step(&id, 2).await.unwrap(), None);
    c.remove_version(&id, 2).await.unwrap();
    c.write_version(&id, 2, &marked(2, Some("other")))
        .await
        .unwrap();
    assert_eq!(
        c.unrecorded_step(&id, 2).await.unwrap().as_deref(),
        Some("other")
    );
    // A version built on it makes it no step's to replace.
    c.write_version(&id, 3, &marked(3, None)).await.unwrap();
    assert_eq!(c.unrecorded_step(&id, 2).await.unwrap(), None, "built on");
    c.delete_artifact(&id).await.unwrap();
    assert_eq!(c.unrecorded_step(&id, 2).await.unwrap(), None);
}

pub async fn versions_are_written_in_order_and_only_the_newest_is_removed(c: &dyn ContentStore) {
    let id = ArtifactId::generate();
    // A first version may be any number: nothing is below it.
    c.write_version(&id, 2, &puts(&[("index.html", b"<p>2")]))
        .await
        .unwrap();
    // A gap: version 4 follows version 2, the newest present below it.
    c.write_version(&id, 4, &puts(&[("index.html", b"<p>4"), ("a.js", b"a")]))
        .await
        .unwrap();
    assert_eq!(read(c, &id, 4, "index.html").await.unwrap(), b"<p>4");
    assert_eq!(read(c, &id, 2, "index.html").await.unwrap(), b"<p>2");
    assert_eq!(read(c, &id, 3, "index.html").await, None);
    // Carrying needs n - 1 itself.
    let carry = |path| VersionWrite {
        carry: vec![path],
        put: Vec::new(),
        ..Default::default()
    };
    assert!(c.write_version(&id, 6, &carry("a.js")).await.is_err());
    assert_eq!(read(c, &id, 6, "a.js").await, None);
    // Nothing is written below a present version, nor removed under one.
    assert!(
        c.write_version(&id, 3, &puts(&[("index.html", b"<p>3")]))
            .await
            .is_err()
    );
    assert_eq!(read(c, &id, 3, "index.html").await, None);
    let from = ArtifactId::generate();
    c.write_version(&from, 1, &puts(&[("index.html", b"<p>src")]))
        .await
        .unwrap();
    assert!(
        c.copy_version(&from, 1, &["index.html"], &id, 1)
            .await
            .is_err()
    );
    assert_eq!(read(c, &id, 1, "index.html").await, None);
    assert!(c.remove_version(&id, 2).await.is_err());
    assert_eq!(read(c, &id, 2, "index.html").await.unwrap(), b"<p>2");
    assert_eq!(read(c, &id, 4, "a.js").await.unwrap(), b"a");
    // Newest first, each removal works; an absent version is no obstacle.
    c.remove_version(&id, 3).await.unwrap();
    c.remove_version(&id, 4).await.unwrap();
    c.remove_version(&id, 2).await.unwrap();
    assert_eq!(read(c, &id, 2, "index.html").await, None);
    c.write_version(&id, 1, &puts(&[("index.html", b"<p>1")]))
        .await
        .unwrap();
    c.write_version(&id, 2, &carry("index.html")).await.unwrap();
    assert_eq!(read(c, &id, 2, "index.html").await.unwrap(), b"<p>1");
}

pub async fn a_fork_makes_version_one_of_a_new_artifact(c: &dyn ContentStore) {
    let from = ArtifactId::generate();
    c.write_version(&from, 1, &puts(&[("index.html", b"<p>1"), ("a.js", b"a")]))
        .await
        .unwrap();
    c.write_version(
        &from,
        2,
        &puts(&[("index.html", b"<p>2"), ("a.js", b"a2"), ("left.css", b"l")]),
    )
    .await
    .unwrap();
    let to = ArtifactId::generate();
    c.fork(
        &from,
        1,
        &["index.html", "a.js"],
        &to,
        &VersionMeta::default(),
    )
    .await
    .unwrap();
    assert_eq!(read(c, &to, 1, "index.html").await.unwrap(), b"<p>1");
    assert_eq!(read(c, &to, 1, "a.js").await.unwrap(), b"a");
    assert_eq!(
        read(c, &to, 2, "index.html").await,
        None,
        "no source version"
    );
    // The fork goes on from its version 1; the source is as it was.
    let w = VersionWrite {
        carry: vec!["a.js"],
        put: vec![file("index.html", b"<p>fork 2")],
        ..Default::default()
    };
    c.write_version(&to, 2, &w).await.unwrap();
    assert_eq!(read(c, &to, 2, "a.js").await.unwrap(), b"a");
    assert_eq!(read(c, &from, 2, "a.js").await.unwrap(), b"a2");
    assert_eq!(read(c, &from, 2, "index.html").await.unwrap(), b"<p>2");
    // Only the named files.
    let named = ArtifactId::generate();
    c.fork(&from, 2, &["index.html"], &named, &VersionMeta::default())
        .await
        .unwrap();
    assert_eq!(read(c, &named, 1, "index.html").await.unwrap(), b"<p>2");
    assert_eq!(read(c, &named, 1, "left.css").await, None);
    // A target with a version, or a path the source lacks, changes nothing.
    assert!(
        c.fork(&from, 2, &["index.html"], &to, &VersionMeta::default())
            .await
            .is_err()
    );
    assert_eq!(read(c, &to, 1, "index.html").await.unwrap(), b"<p>1");
    assert_eq!(read(c, &to, 2, "index.html").await.unwrap(), b"<p>fork 2");
    let failed = ArtifactId::generate();
    assert!(
        c.fork(
            &from,
            2,
            &["index.html", "nope.js"],
            &failed,
            &VersionMeta::default()
        )
        .await
        .is_err()
    );
    assert_eq!(read(c, &failed, 1, "index.html").await, None);
    // And leaves nothing that blocks a retry.
    c.fork(&from, 2, &["index.html"], &failed, &VersionMeta::default())
        .await
        .unwrap();
    assert_eq!(read(c, &failed, 1, "index.html").await.unwrap(), b"<p>2");
}

pub async fn a_copy_holds_the_source_files(c: &dyn ContentStore) {
    let from = ArtifactId::generate();
    let to = ArtifactId::generate();
    c.write_version(
        &from,
        1,
        &puts(&[
            ("index.html", b"<p>src"),
            ("d/a.js", b"a"),
            ("left.css", b"l"),
        ]),
    )
    .await
    .unwrap();
    c.write_version(&to, 1, &puts(&[("index.html", b"<p>own")]))
        .await
        .unwrap();
    c.copy_version(&from, 1, &["index.html", "d/a.js"], &to, 2)
        .await
        .unwrap();
    assert_eq!(read(c, &to, 2, "index.html").await.unwrap(), b"<p>src");
    assert_eq!(read(c, &to, 2, "d/a.js").await.unwrap(), b"a");
    assert_eq!(read(c, &to, 2, "left.css").await, None, "not named");
    assert_eq!(read(c, &to, 1, "index.html").await.unwrap(), b"<p>own");
    assert_eq!(read(c, &from, 1, "left.css").await.unwrap(), b"l");
    // Copying within one artifact works the same way.
    c.copy_version(&to, 1, &["index.html"], &to, 3)
        .await
        .unwrap();
    assert_eq!(read(c, &to, 3, "index.html").await.unwrap(), b"<p>own");
}

pub async fn deleting_an_artifact_removes_only_its_content(c: &dyn ContentStore) {
    let gone = ArtifactId::generate();
    let kept = ArtifactId::generate();
    for id in [&gone, &kept] {
        c.write_version(id, 1, &puts(&[("index.html", b"<p>1"), ("a.js", b"a")]))
            .await
            .unwrap();
        c.write_version(id, 2, &puts(&[("index.html", b"<p>2")]))
            .await
            .unwrap();
    }
    let gone_asset = asset(&gone, "png");
    let kept_asset = asset(&kept, "png");
    c.put_asset(&gone_asset, b"g").await.unwrap();
    c.put_asset(&kept_asset, b"k").await.unwrap();
    c.delete_artifact(&gone).await.unwrap();
    for n in [1, 2] {
        assert_eq!(read(c, &gone, n, "index.html").await, None);
    }
    assert_eq!(read(c, &gone, 1, "a.js").await, None);
    assert_eq!(c.read_asset(&gone_asset).await.unwrap(), None);
    assert_eq!(read(c, &kept, 1, "a.js").await.unwrap(), b"a");
    assert_eq!(read(c, &kept, 2, "index.html").await.unwrap(), b"<p>2");
    assert_eq!(c.read_asset(&kept_asset).await.unwrap().unwrap(), b"k");
    c.delete_artifact(&gone).await.unwrap();
    c.delete_artifact(&ArtifactId::generate()).await.unwrap();
}

pub async fn assets_are_stored_read_and_deleted(c: &dyn ContentStore) {
    let id = ArtifactId::generate();
    let png = asset(&id, "png");
    let other = asset(&id, "woff2");
    let big: Vec<u8> = (0..100_000u32).map(|i| (i % 251) as u8).collect();
    c.put_asset(&png, &big).await.unwrap();
    c.put_asset(&other, b"").await.unwrap();
    assert_eq!(c.read_asset(&png).await.unwrap().unwrap(), big);
    assert_eq!(c.read_asset(&other).await.unwrap().unwrap(), b"");
    let same_id_other_ext = AssetKey {
        ext: "jpg".into(),
        ..png.clone()
    };
    assert_eq!(c.read_asset(&same_id_other_ext).await.unwrap(), None);
    c.delete_asset(&png).await.unwrap();
    assert_eq!(c.read_asset(&png).await.unwrap(), None);
    assert_eq!(c.read_asset(&other).await.unwrap().unwrap(), b"");
    c.delete_asset(&png).await.unwrap();
    // Assets are not part of any version.
    c.write_version(&id, 1, &puts(&[("index.html", b"<p>1")]))
        .await
        .unwrap();
    assert_eq!(read(c, &id, 1, &format!("{}.woff2", other.id)).await, None);
}

pub async fn clips_are_stored_replaced_read_and_deleted(c: &dyn ContentStore) {
    let id = ArtifactId::generate();
    let other = ArtifactId::generate();
    let tid = crate::new_ulid();
    assert_eq!(c.read_clip(&id, &tid).await.unwrap(), None);
    c.put_clip(&id, &tid, b"png1").await.unwrap();
    assert_eq!(c.read_clip(&id, &tid).await.unwrap().unwrap(), b"png1");
    assert_eq!(
        c.read_clip(&other, &tid).await.unwrap(),
        None,
        "per artifact"
    );
    c.put_clip(&id, &tid, b"png2").await.unwrap();
    assert_eq!(c.read_clip(&id, &tid).await.unwrap().unwrap(), b"png2");
    c.delete_clip(&id, &tid).await.unwrap();
    assert_eq!(c.read_clip(&id, &tid).await.unwrap(), None);
    c.delete_clip(&id, &tid).await.unwrap();
    // A clip goes with its artifact, and is in no version.
    c.put_clip(&id, &tid, b"png3").await.unwrap();
    c.write_version(&id, 1, &puts(&[("index.html", b"<p>1")]))
        .await
        .unwrap();
    assert_eq!(read(c, &id, 1, &format!("{tid}.png")).await, None);
    c.delete_artifact(&id).await.unwrap();
    assert_eq!(c.read_clip(&id, &tid).await.unwrap(), None);
}

/// A store that keeps blobs ([`ContentStore::keeps_blobs`]) stores, reads
/// and removes each by its SHA-256, refuses a name that is not one or is
/// not the hash of the bytes given with it, and
/// reads a name it was never given as `None`; one that keeps none refuses
/// to store any and reads none.
pub async fn blobs_are_kept_by_their_hash(c: &dyn ContentStore) {
    let bytes = b"a blob";
    let name = crate::audit::sha256_hex(bytes);
    let other = crate::audit::sha256_hex(b"another blob");
    if !c.keeps_blobs() {
        assert!(c.put_blob(&name, bytes).await.is_err());
        assert_eq!(c.read_blob(&name).await.unwrap(), None);
        return;
    }
    assert_eq!(c.read_blob(&name).await.unwrap(), None);
    c.put_blob(&name, bytes).await.unwrap();
    // Stored again, it is unchanged.
    c.put_blob(&name, bytes).await.unwrap();
    c.put_blob(&other, b"another blob").await.unwrap();
    assert_eq!(c.read_blob(&name).await.unwrap().unwrap(), bytes);
    // A name that is not the hash of the bytes is refused, and nothing is
    // stored under it.
    let unwritten = crate::audit::sha256_hex(b"never written");
    assert!(c.put_blob(&unwritten, bytes).await.is_err());
    assert_eq!(c.read_blob(&unwritten).await.unwrap(), None);
    assert!(c.put_blob(&name, b"a blub").await.is_err());
    assert_eq!(c.read_blob(&name).await.unwrap().unwrap(), bytes);
    for bad in ["", "../x", &name.to_uppercase(), &name[..63]] {
        assert!(c.put_blob(bad, bytes).await.is_err(), "{bad}");
        assert_eq!(c.read_blob(bad).await.unwrap(), None, "{bad}");
        c.delete_blob(bad).await.unwrap();
    }
    c.delete_blob(&name).await.unwrap();
    assert_eq!(c.read_blob(&name).await.unwrap(), None);
    c.delete_blob(&name).await.unwrap();
    assert_eq!(c.read_blob(&other).await.unwrap().unwrap(), b"another blob");
    c.delete_blob(&other).await.unwrap();
}

pub async fn a_branch_is_kept_beside_the_versions_and_never_becomes_one(c: &dyn ContentStore) {
    let id = ArtifactId::generate();
    c.write_version(
        &id,
        1,
        &puts(&[("index.html", b"<p>1"), ("app.js", b"one")]),
    )
    .await
    .unwrap();
    let w = VersionWrite {
        carry: vec!["app.js"],
        put: vec![
            file("index.html", b"<p>2"),
            file("packs/a/pack.json", b"{}"),
        ],
        ..Default::default()
    };
    c.write_branch(&id, "c1", 1, &w).await.unwrap();
    assert_eq!(
        c.read_branch_file(&id, "c1", "index.html")
            .await
            .unwrap()
            .unwrap(),
        b"<p>2"
    );
    assert_eq!(
        c.read_branch_file(&id, "c1", "app.js")
            .await
            .unwrap()
            .unwrap(),
        b"one",
        "carried from its base"
    );
    assert_eq!(
        c.read_branch_file(&id, "c1", "packs/a/pack.json")
            .await
            .unwrap()
            .unwrap(),
        b"{}"
    );
    assert_eq!(
        c.read_branch_file(&id, "c1", "missing").await.unwrap(),
        None
    );
    // Version 1 is untouched, and no version 2 exists: a branch is never
    // one, and the next version is written whatever branches there are.
    assert_eq!(read(c, &id, 1, "index.html").await.unwrap(), b"<p>1");
    assert_eq!(read(c, &id, 2, "index.html").await, None);
    // Create-only, and a name outside [A-Za-z0-9_-] is refused.
    assert!(c.write_branch(&id, "c1", 1, &w).await.is_err());
    assert!(c.write_branch(&id, "../x", 1, &w).await.is_err());
    assert_eq!(
        c.read_branch_file(&id, "c1", "index.html")
            .await
            .unwrap()
            .unwrap(),
        b"<p>2"
    );
    c.write_version(&id, 2, &puts(&[("index.html", b"<p>other")]))
        .await
        .unwrap();
    assert_eq!(
        c.read_branch_file(&id, "c1", "app.js")
            .await
            .unwrap()
            .unwrap(),
        b"one",
        "still read from its base"
    );
    // Dropping it leaves the versions; dropping it again succeeds.
    c.drop_branch(&id, "c1").await.unwrap();
    c.drop_branch(&id, "c1").await.unwrap();
    assert_eq!(
        c.read_branch_file(&id, "c1", "index.html").await.unwrap(),
        None
    );
    assert_eq!(read(c, &id, 2, "index.html").await.unwrap(), b"<p>other");
}

pub async fn a_branch_goes_with_its_artifact(c: &dyn ContentStore) {
    let id = ArtifactId::generate();
    c.write_version(&id, 1, &puts(&[("index.html", b"<p>1")]))
        .await
        .unwrap();
    c.write_branch(&id, "kept", 1, &puts(&[("index.html", b"kept")]))
        .await
        .unwrap();
    c.delete_artifact(&id).await.unwrap();
    assert_eq!(
        c.read_branch_file(&id, "kept", "index.html").await.unwrap(),
        None
    );
}
