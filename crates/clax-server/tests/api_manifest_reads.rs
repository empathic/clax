//! What deciding who may change an artifact's `clax.json` costs: its
//! administrator's publish reads no stored `clax.json` for it.

use clax_core::ArtifactId;
use clax_testkit::TestServer;
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

/// A content store in memory that counts the reads of `clax.json`.
#[derive(Default)]
struct CountsManifest {
    inner: clax_core::content::memory::MemContent,
    reads: AtomicUsize,
}

#[async_trait::async_trait]
impl clax_core::content::ContentStore for CountsManifest {
    async fn read_file(
        &self,
        id: &ArtifactId,
        n: u32,
        path: &str,
    ) -> clax_core::Result<Option<Vec<u8>>> {
        if path == "clax.json" {
            self.reads.fetch_add(1, Ordering::Relaxed);
        }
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

async fn post(ts: &TestServer, path: &str, body: Value) -> (u16, Value) {
    let res = ts.post_json(path, body).await;
    (res.status().as_u16(), res.json().await.unwrap())
}

/// The owner's publish of a new `clax.json`, and of its removal, to a clax
/// without packs reads no `clax.json`.
#[tokio::test]
async fn a_publish_of_clax_json_by_its_administrator_reads_no_manifest() {
    let content = Arc::new(CountsManifest::default());
    let ts = TestServer::spawn_on_pool_with_content(content.clone()).await;
    let (s, v) = post(
        &ts,
        "/api/artifacts",
        json!({"title": "T", "files": {"index.html": {"content": "<p>1"},
            "clax.json": {"content": r#"{"capabilities": {}}"#}}}),
    )
    .await;
    assert_eq!(s, 201, "{v}");
    let aid = v["artifact"]["id"].as_str().unwrap().to_string();
    let reads = || content.reads.load(Ordering::Relaxed);
    let before = reads();
    for (n, files) in [
        (
            1,
            json!({"index.html": {"content": "<p>2"},
                   "clax.json": {"content": r#"{"capabilities": {"db": {}}}"#}}),
        ),
        (
            2,
            json!({"index.html": {"content": "<p>3"}, "clax.json": null}),
        ),
    ] {
        let (s, v) = post(
            &ts,
            &format!("/api/artifacts/{aid}/versions"),
            json!({"if_version": n, "files": files}),
        )
        .await;
        assert_eq!(s, 201, "{v}");
    }
    assert_eq!(reads(), before, "no clax.json read");
}
