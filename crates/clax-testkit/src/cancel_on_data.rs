//! An artifact-store host that cancels a ClaxBot run the first time it is
//! sent an operation a test names, then sends it on: a cancel while a
//! write is in the artifact's store ([`CancelOnData`]).

use clax_bot::Driver;
use clax_core::{ArtifactId, Result};
use clax_http::app_data_host::AppDataHost;
use clax_http::state::AppState;
use clax_store::app_data::{AppDataOp, AppDataReply};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// Wraps a daemon's [`AppState::app_data`]: once armed with a driver and
/// a run ([`CancelOnData::arm`]), the first operation `matches` takes
/// cancels that run, then goes to the store as any other.
pub struct CancelOnData {
    inner: Arc<dyn AppDataHost>,
    matches: fn(&AppDataOp) -> bool,
    target: Mutex<Option<(Arc<Driver>, String)>>,
    fired: AtomicBool,
    /// Set once the operation sent on its own task is answered.
    sent: tokio::sync::watch::Sender<bool>,
}

impl CancelOnData {
    /// Puts a [`CancelOnData`] over `state`'s artifact stores, before a
    /// driver is made from `state`; the handle to arm it.
    pub fn wrap(state: &mut AppState, matches: fn(&AppDataOp) -> bool) -> Arc<CancelOnData> {
        let me = Arc::new(CancelOnData {
            inner: state.app_data.clone(),
            matches,
            target: Mutex::new(None),
            fired: AtomicBool::new(false),
            sent: tokio::sync::watch::channel(false).0,
        });
        state.app_data = me.clone();
        me
    }

    /// Cancels run `rid` of `driver` at the first matching operation.
    pub fn arm(&self, driver: Arc<Driver>, rid: &str) {
        *self.target.lock().unwrap() = Some((driver, rid.to_string()));
    }

    /// Whether the cancel was made.
    pub fn fired(&self) -> bool {
        self.fired.load(Ordering::SeqCst)
    }

    /// Waits until the operation the cancel was made at has been
    /// answered by the store: its caller may have stopped waiting for it.
    pub async fn settled(&self) {
        let mut rx = self.sent.subscribe();
        let _ = rx.wait_for(|done| *done).await;
    }
}

#[async_trait::async_trait]
impl AppDataHost for CancelOnData {
    async fn call(&self, aid: &ArtifactId, op: AppDataOp) -> Result<AppDataReply> {
        let target = self.target.lock().unwrap().clone();
        let Some((driver, rid)) = target.filter(|_| (self.matches)(&op)) else {
            return self.inner.call(aid, op).await;
        };
        if self.fired.swap(true, Ordering::SeqCst) {
            return self.inner.call(aid, op).await;
        }
        // The operation goes to the store first, on a task of its own as a
        // store's blocking work does, so it goes on when its caller stops
        // waiting; then the run is cancelled while it is in the store.
        let (inner, id, done) = (self.inner.clone(), aid.clone(), self.sent.clone());
        let sent = tokio::spawn(async move {
            let reply = inner.call(&id, op).await;
            done.send_replace(true);
            reply
        });
        driver.cancel(&rid);
        sent.await
            .unwrap_or_else(|e| Err(clax_core::CoreError::InvalidContext(e.to_string())))
    }

    async fn erase(&self, aid: &ArtifactId) -> Result<()> {
        self.inner.erase(aid).await
    }
}
