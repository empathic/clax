//! What a run's pack calls reach on the server
//! (`clax_bot::library::LibraryEnv`): the run's artifact's documents as
//! the run's person, at their level under the clax's db rules, and
//! whether that person still reaches the artifact. Every read of the
//! instance's store goes through its executor (`Store::call`), as
//! [`ServerHost`]'s do.
//!
//! A library's batch is written as ClaxBot's own `db.batch` is
//! ([`ServerHost`]'s `plan_write`), through
//! `clax_store::landed::app_write`, at the inner call's journal place:
//! a batch the artifact's store holds under the place's operation ID is
//! answered from that record before anything could refuse it; the guard
//! is the run's write right (`bot_guard`) and the pack's
//! (`clax_bot::library::PackGuard::unwritable_in`: for the library's pin
//! and the pin of each library above it in the call tree, a version of the
//! clax carries the hash and the stored shape has not moved past the
//! hash's `data`; for each pack it depends on, a version carries its
//! hash); the batch is made
//! under the operation ID, and its row journaled with no guard. Then the
//! documents' changes are announced. Its failure reaches the library host
//! as `app_write` answered it (`WriteFailed`): a failure once the batch
//! may have landed stops the library call (never a refusal it could
//! catch), and another batch held under the place's operation ID ends it
//! `replay_diverged`.
//!
//! The whole runs on a task of its own: a run cancelled while its library
//! waits on its batch drops the library call, and the write that lands
//! after still gets its row and its announcement.
//!
//! An eval's trial (`LibraryCallCx::fixture`) is no artifact's: its
//! documents are the trial's scratch store, the one the eval's start made
//! where the host keeps them (`AppState::trial_stores`), opened and never
//! made here, as its owner with no db rules; its batch goes through the same
//! `clax_store::landed::app_write`, its guard the gate (a version of
//! the clax carries the pinned hash), and lands there alone, announcing nothing to any page. The run has no artifact, so it reaches none
//! ([`LibraryEnv::reach`]); its pinned hash is the gate's.
//!
//! A change announced from the store's record is one the write did not
//! announce: a row is lost only when its journaling failed, before the
//! announcement. A crash after the announcement leaves the row, and the
//! call made again is answered from it. So a change is announced once in
//! every path the code takes; were it announced twice, the second event
//! would say the same version of the same document, which a page reads
//! again and finds unchanged.

use super::{ServerHost, announce, bot_guard, db_caller};
use clax_bot::library::{LibraryCallCx, LibraryEnv};
use clax_bot_sandbox::HostError;
use clax_core::db::Rules;
use clax_core::{ArtifactId, CoreError};
use clax_pack_run::{Gate, InnerWrite, LibraryDocs, gate_error as as_core};
use clax_store::app_data::{AppDataOp, AppDataReply, WireCaller, WriteCtx};
use clax_store::bot_runs::Run;
use clax_store::docs::{
    BatchWrite, Doc, DocPage, DocQuery, Filter, MAX_LIMIT, Written, batch_answer,
};
use clax_store::landed::{Landed, WriteFailed};
use serde_json::Value;
use std::sync::Arc;

/// The server's [`LibraryEnv`]: over its state, as its
/// [`ServerHost`] is.
pub struct ServerLibraryEnv {
    host: ServerHost,
}

impl ServerLibraryEnv {
    #[must_use]
    pub fn new(host: ServerHost) -> ServerLibraryEnv {
        ServerLibraryEnv { host }
    }
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl LibraryEnv for ServerLibraryEnv {
    async fn docs<'a>(&'a self, cx: LibraryCallCx<'a>) -> Box<dyn LibraryDocs + 'a> {
        if let Some(trial) = cx.fixture {
            return match self.scratch(trial) {
                Ok(docs) => Box::new(TrialDocs {
                    host: &self.host,
                    cx,
                    docs,
                }),
                Err(e) => Box::new(Unreachable(e.to_string())),
            };
        }
        let aid = cx.row.artifact_id.clone();
        let rules = self
            .host
            .state
            .store
            .call(move |st| {
                let caps = st.doc_capabilities(&ArtifactId::parse(&aid)?)?;
                let rules = Rules::from_capabilities(&caps)?;
                Ok((caps, rules))
            })
            .await;
        Box::new(RunDocs {
            host: &self.host,
            cx,
            rules,
        })
    }

    async fn reach(&self, row: &Run) -> Result<(), HostError> {
        // A run with no artifact (an eval's trial) reaches no artifact's
        // documents: its library's are its scratch store.
        if row.artifact().is_none() {
            return Ok(());
        }
        let me = self.host.me();
        let row = row.clone();
        self.host
            .on_store(move |st| me.artifact(st, &row).map(|_| ()))
            .await
    }

    async fn began(
        &self,
        row: &Run,
        fixture: Option<&str>,
        first: &str,
    ) -> Result<bool, HostError> {
        if let Some(trial) = fixture {
            return self
                .scratch(trial)
                .and_then(|docs| docs.began(first))
                .map_err(|e| {
                    HostError::new(
                        "unavailable",
                        format!("the trial's scratch store could not be read: {e}"),
                    )
                    .retryable()
                });
        }
        // The operation ID with no digest: a record under the ID with any
        // digest answers `key_reused`, which says a batch was made there.
        let op = clax_store::app_data::OpId {
            id: first.to_string(),
            digest: String::new(),
        };
        let id = ArtifactId::parse(&row.artifact_id).map_err(|e| clax_bot::host::host_error(&e))?;
        match self
            .host
            .state
            .app_data
            .call(&id, AppDataOp::Applied { op })
            .await
            .and_then(AppDataReply::into_applied::<Value>)
        {
            Ok(found) => Ok(found.is_some()),
            Err(CoreError::Invalid {
                code: "key_reused", ..
            }) => Ok(true),
            Err(e) => Err(HostError::new(
                "unavailable",
                format!("the artifact's store could not be read: {e}"),
            )
            .retryable()),
        }
    }

    async fn working(&self, row: &Run, agent: &str, on: bool) {
        super::show_agent_working(&self.host.state, row, agent, on);
    }
}

impl ServerLibraryEnv {
    /// The scratch store of the eval's trial `trial` (`<eval ID>/<n>`), as
    /// the eval's start made it where the host keeps them
    /// (`AppState::trial_stores`): `NotFound` when there is none, or for a
    /// trial that is not well formed.
    fn scratch(&self, trial: &str) -> clax_core::Result<Arc<clax_pack_run::ScratchDocs>> {
        let (eval, n) = clax_bot::library::Fixture::parts(trial).ok_or(CoreError::NotFound)?;
        self.host.state.trial_stores.open(eval, n)
    }
}

/// The documents of an eval's trial: its scratch store, read as
/// [`clax_pack_run::ScratchDocs`] reads it, its batch made through
/// [`clax_store::landed::app_write`] as every script write is: the
/// journal's answer for the inner call's place, the batch the store holds
/// under its operation ID, the gate (a version of the clax carries the
/// pinned hash), the batch under that ID, and the inner call's row with no
/// guard. A trial's write announces nothing. A call dropped between its
/// write and its row leaves the write to be answered from the store when
/// the call is made again.
struct TrialDocs<'a> {
    host: &'a ServerHost,
    cx: LibraryCallCx<'a>,
    docs: Arc<clax_pack_run::ScratchDocs>,
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl LibraryDocs for TrialDocs<'_> {
    fn rules(&self) -> &Rules {
        LibraryDocs::rules(&*self.docs)
    }

    async fn collections(&self) -> clax_core::Result<Vec<String>> {
        self.docs.collections().await
    }

    async fn list(
        &self,
        collection: &str,
        limit: Option<usize>,
        cursor: Option<String>,
    ) -> clax_core::Result<DocPage> {
        self.docs.list(collection, limit, cursor).await
    }

    async fn get(&self, collection: &str, id: &str) -> clax_core::Result<Option<Doc>> {
        self.docs.get(collection, id).await
    }

    async fn query(
        &self,
        collection: &str,
        filters: Vec<Filter>,
        cursor: Option<String>,
    ) -> clax_core::Result<DocPage> {
        self.docs.query(collection, filters, cursor).await
    }

    async fn batch(
        &self,
        call: &InnerWrite,
        writes: Vec<BatchWrite>,
        gate: &dyn Gate,
    ) -> Result<Vec<Written>, WriteFailed> {
        let failed = |e: HostError| WriteFailed::Refused(as_core(e));
        let place = self.cx.inner_place(call.index).map_err(failed)?;
        let entry = self
            .cx
            .claim
            .entry_hashed(&place, &call.op, &call.args_hash)
            .map_err(failed)?;
        let store = &self.host.state.store;
        let (docs, writes_ref) = (&self.docs, &writes);
        let e = entry.clone();
        let landed = clax_store::landed::app_write(
            store.call(move |st| st.journaled(&e)),
            async { docs.applied_batch(&entry.op_id()) },
            async { gate.check(true).await.map_err(as_core) },
            |()| async { docs.batch_under(Some(entry.op_id()), writes_ref.clone()) },
            |written: &Vec<Written>| {
                let answer = batch_answer(writes_ref, written);
                let e = entry.clone();
                async move { store.call(move |st| st.journal_app_write(&e, answer)).await }
            },
        )
        .await;
        written(landed)
    }
}

/// The documents of a trial whose scratch store could not be opened:
/// every call fails with why, and nothing is reached.
struct Unreachable(String);

impl Unreachable {
    fn error(&self) -> CoreError {
        CoreError::InvalidContext(format!(
            "the trial's scratch store could not be opened: {}",
            self.0
        ))
    }
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl LibraryDocs for Unreachable {
    fn rules(&self) -> &Rules {
        static NONE: std::sync::LazyLock<Rules> = std::sync::LazyLock::new(Rules::default);
        &NONE
    }
    async fn collections(&self) -> clax_core::Result<Vec<String>> {
        Err(self.error())
    }
    async fn list(
        &self,
        _collection: &str,
        _limit: Option<usize>,
        _cursor: Option<String>,
    ) -> clax_core::Result<DocPage> {
        Err(self.error())
    }
    async fn get(&self, _collection: &str, _id: &str) -> clax_core::Result<Option<Doc>> {
        Err(self.error())
    }
    async fn query(
        &self,
        _collection: &str,
        _filters: Vec<Filter>,
        _cursor: Option<String>,
    ) -> clax_core::Result<DocPage> {
        Err(self.error())
    }
    async fn batch(
        &self,
        _call: &InnerWrite,
        _writes: Vec<BatchWrite>,
        _gate: &dyn Gate,
    ) -> Result<Vec<Written>, WriteFailed> {
        Err(WriteFailed::Refused(self.error()))
    }
}

/// The documents of one library call (the module documentation).
struct RunDocs<'a> {
    host: &'a ServerHost,
    cx: LibraryCallCx<'a>,
    /// The clax's declared capabilities and their db rules, read when the
    /// call began.
    rules: clax_core::Result<(Value, Rules)>,
}

impl RunDocs<'_> {
    fn caps(&self) -> clax_core::Result<Value> {
        match &self.rules {
            Ok((caps, _)) => Ok(caps.clone()),
            Err(e) => Err(CoreError::InvalidContext(format!(
                "the clax's db rules could not be read: {e}"
            ))),
        }
    }

    fn id(&self) -> clax_core::Result<ArtifactId> {
        ArtifactId::parse(&self.cx.row.artifact_id)
    }

    /// The run's person as a document caller for `action`.
    async fn caller(&self, action: &'static str) -> clax_core::Result<WireCaller> {
        let hosted = self.host.state.hosted.is_some();
        let row = self.cx.row.clone();
        self.host
            .state
            .store
            .call(move |st| Ok(db_caller(st, hosted, &row, action)))
            .await?
            .map(|c| WireCaller::from(&c))
            .map_err(as_core)
    }

    async fn query_page(&self, query: DocQuery) -> clax_core::Result<DocPage> {
        let op = AppDataOp::Query {
            caps: self.caps()?,
            query,
            caller: self.caller("read").await?,
            view: None,
        };
        self.host
            .state
            .app_data
            .call(&self.id()?, op)
            .await?
            .into_page()
    }
}

/// A library's batch (the module documentation): `writes` of artifact
/// `id` as `row`'s person, journaled as `entry`, through
/// [`clax_store::landed::app_write`], its guard the run's write right and
/// the packs' (`packs`), and its changes announced. Run as a task of its
/// own, so a library call dropped at its cancellation while it waits on it
/// (the sandbox stops waiting on a host call once the run is cancelled)
/// still records and announces a write that landed.
async fn write_and_record(
    host: ServerHost,
    row: Run,
    packs: clax_bot::library::PackGuard,
    id: ArtifactId,
    caps: Value,
    entry: clax_store::bot_runs::CallEntry,
    writes: Vec<BatchWrite>,
) -> Result<Vec<Written>, WriteFailed> {
    let state = &host.state;
    let (data, id_ref, writes_ref, hosted) =
        (&state.app_data, &id, &writes, state.hosted.is_some());
    let op_id = entry.op_id();
    let (e, person) = (entry.clone(), row.person.clone());
    let landed = clax_store::landed::app_write(
        state.store.call(move |st| st.journaled(&e)),
        async {
            data.call(id_ref, AppDataOp::Applied { op: entry.op_id() })
                .await?
                .into_applied::<Vec<Written>>()
        },
        state.store.call(move |st| {
            let write_right = bot_guard(st, &row);
            st.app_write_guard(&|tx: &clax_store::Tx<'_>| {
                write_right(tx)?;
                match packs.unwritable_in(tx)? {
                    Some(why) => Err(CoreError::invalid("forbidden", why)),
                    None => Ok(()),
                }
            })?;
            db_caller(st, hosted, &row, "write").map_err(as_core)
        }),
        move |caller| async move {
            let audit = clax_core::audit::AuditCtx {
                actor: clax_core::audit::Actor::Bot {
                    on_behalf_of: person,
                },
                ..clax_core::audit::AuditCtx::DAEMON
            };
            let op = AppDataOp::Batch {
                ctx: WriteCtx::of(&audit).with_op(op_id),
                caps,
                writes: writes_ref.clone(),
                lww: false,
                caller: WireCaller::from(&caller),
                view: None,
            };
            data.call(id_ref, op).await?.into_batch()
        },
        |written: &Vec<Written>| {
            let answer = batch_answer(writes_ref, written);
            let (store, e) = (state.store.clone(), entry.clone());
            async move { store.call(move |st| st.journal_app_write(&e, answer)).await }
        },
    )
    .await;
    let written = written(landed)?;
    announce(state, &id, &written);
    Ok(written)
}

/// What a library's batch answers the library host for what
/// [`clax_store::landed::app_write`] answered: what it wrote, or its
/// failure as it is. A call the journal answered already is an outcome
/// not known here: the library host reads the row on the call made again.
fn written(landed: Result<Landed<Vec<Written>>, WriteFailed>) -> Result<Vec<Written>, WriteFailed> {
    match landed?.written {
        Some(written) => Ok(written),
        None => Err(WriteFailed::Unknown(CoreError::InvalidContext(
            "the journal holds this batch already".into(),
        ))),
    }
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl LibraryDocs for RunDocs<'_> {
    fn rules(&self) -> &Rules {
        static NONE: std::sync::LazyLock<Rules> = std::sync::LazyLock::new(Rules::default);
        match &self.rules {
            Ok((_, rules)) => rules,
            // The calls fail on the caps they cannot read; the rules
            // that check them are none, which keep `data/users` private.
            Err(_) => &NONE,
        }
    }

    async fn collections(&self) -> clax_core::Result<Vec<String>> {
        let op = AppDataOp::Collections {
            caps: self.caps()?,
            caller: Some(self.caller("read").await?),
        };
        Ok(self
            .host
            .state
            .app_data
            .call(&self.id()?, op)
            .await?
            .into_collections()?
            .into_iter()
            .map(|(c, _)| c)
            .collect())
    }

    async fn list(
        &self,
        collection: &str,
        limit: Option<usize>,
        cursor: Option<String>,
    ) -> clax_core::Result<DocPage> {
        self.query_page(DocQuery {
            collection: collection.to_string(),
            limit,
            cursor,
            ..DocQuery::default()
        })
        .await
    }

    async fn get(&self, collection: &str, id: &str) -> clax_core::Result<Option<Doc>> {
        let op = AppDataOp::Get {
            caps: self.caps()?,
            path: format!("{collection}/{id}"),
            caller: self.caller("read").await?,
        };
        Ok(self
            .host
            .state
            .app_data
            .call(&self.id()?, op)
            .await?
            .into_doc()?
            .map(|(d, _)| d))
    }

    async fn query(
        &self,
        collection: &str,
        filters: Vec<Filter>,
        cursor: Option<String>,
    ) -> clax_core::Result<DocPage> {
        self.query_page(DocQuery {
            collection: collection.to_string(),
            filters,
            limit: Some(MAX_LIMIT),
            cursor,
            ..DocQuery::default()
        })
        .await
    }

    async fn batch(
        &self,
        call: &InnerWrite,
        writes: Vec<BatchWrite>,
        _gate: &dyn Gate,
    ) -> Result<Vec<Written>, WriteFailed> {
        let failed = |e: HostError| WriteFailed::Refused(as_core(e));
        let place = self.cx.inner_place(call.index).map_err(failed)?;
        let entry = self
            .cx
            .claim
            .entry_hashed(&place, &call.op, &call.args_hash)
            .map_err(failed)?;
        let id = self.id().map_err(WriteFailed::Refused)?;
        let caps = self.caps().map_err(WriteFailed::Refused)?;
        // On a task of its own: a cancel that drops this call does not drop
        // the write, its row or its announcement.
        let job = write_and_record(
            self.host.me(),
            self.cx.row.clone(),
            self.cx.guard.clone(),
            id,
            caps,
            entry,
            writes,
        );
        super::on_own_task("the library's batch", job).await
    }
}
