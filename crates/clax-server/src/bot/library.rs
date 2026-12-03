//! What a run's pack calls reach on the daemon
//! (`clax_bot::library::LibraryEnv`): the run's artifact's documents as
//! the run's person, at their level under the clax's db rules, and
//! whether that person still reaches the artifact. Every read of the
//! instance's store goes through its executor (`Store::call`), as
//! [`ServerHost`]'s do.
//!
//! A library's batch is written as ClaxBot's own `db.batch` is
//! ([`ServerHost`]'s `plan_write`), through the store's journaled write
//! path, at the inner call's journal place:
//!
//! 1. a batch made before under the place's operation ID is answered
//!    from the artifact store's record (`AppDataOp::Applied`), before
//!    anything could refuse it; its row is journaled with no guard (the
//!    write stands) and its documents' changes are announced;
//! 2. `Store::app_write_begin` with the guard: the run's write right
//!    (`bot_guard`) and the pack's (`clax_bot::library::PackGuard::
//!    unwritable_in`: for the library's pin and the pin of each library
//!    above it in the call tree, approval not withdrawn and the stored
//!    shape not moved past the hash's `data`; for each pack it depends
//!    on, approval not withdrawn);
//! 3. the batch under the operation ID;
//! 4. its row, journaled with no guard that could refuse it: the write
//!    landed, and nothing answers a refusal for a write that landed. The
//!    changes are announced.
//!
//! Steps 3 and 4 run on a task of their own: a run cancelled while its
//! library waits on its batch drops the library call, and the write that
//! lands after still gets its row and its announcement.
//!
//! A change announced at 1 is one the write did not announce: a row is
//! lost only when step 4 failed, before its announcement. A crash after
//! step 4's announcement leaves the row, and the call made again is
//! answered from it. So a change is announced once in every path the
//! code takes; were it announced twice, the second event would say the
//! same version of the same document, which a page reads again and finds
//! unchanged.

use super::{ServerHost, bot_guard, db_caller};
use clax_bot::library::{LibraryCallCx, LibraryEnv};
use clax_bot_sandbox::HostError;
use clax_core::db::Rules;
use clax_core::{ArtifactId, CoreError};
use clax_pack_run::{Gate, InnerWrite, LibraryDocs, WriteError};
use clax_store::app_data::{AppDataOp, AppDataReply, WireCaller, WriteCtx};
use clax_store::bot_runs::Run;
use clax_store::docs::{
    BatchWrite, Doc, DocPage, DocQuery, Filter, MAX_LIMIT, Written, batch_answer,
};
use serde_json::Value;

/// The daemon's [`LibraryEnv`]: over the server's state, as its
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

/// A host error as the library host takes a store's: a refusal keeps
/// its code; anything else is a failure, which stops the library call.
fn as_core(e: HostError) -> CoreError {
    match e.code.as_str() {
        "forbidden" => CoreError::invalid("forbidden", e.message),
        "not_found" => CoreError::invalid("not_found", e.message),
        _ => CoreError::InvalidContext(e.message),
    }
}

#[async_trait::async_trait]
impl LibraryEnv for ServerLibraryEnv {
    async fn docs<'a>(&'a self, cx: LibraryCallCx<'a>) -> Box<dyn LibraryDocs + 'a> {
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
        let me = self.host.me();
        let row = row.clone();
        self.host
            .on_store(move |st| me.artifact(st, &row).map(|_| ()))
            .await
    }

    async fn began(&self, row: &Run, first: &str) -> Result<bool, HostError> {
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
            .and_then(AppDataReply::into_applied)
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

    /// Announces the documents `written` changed.
    fn announce(&self, id: &ArtifactId, written: &[Written]) {
        announce(&self.host.state, id, written);
    }

    /// Journals `answer` as the inner call's row (see [`journal_landed`]).
    async fn journal_landed(
        &self,
        entry: clax_store::bot_runs::CallEntry,
        answer: Value,
    ) -> clax_core::Result<()> {
        journal_landed(&self.host.state, entry, answer).await
    }
}

/// Announces the documents `written` of `id` changed.
fn announce(state: &clax_http::state::AppState, id: &ArtifactId, written: &[Written]) {
    for c in written.iter().filter_map(|w| w.change.clone()) {
        state.events.publish(clax_core::Event::Doc {
            artifact_id: id.as_str().to_string(),
            path: c.path,
            version: c.version,
            private_to: c.private_to,
            read_level: c.read_level,
            self_read: c.self_read,
        });
    }
}

/// Journals `answer` as the inner call's row, with no guard that could
/// refuse it: the write it answers has landed.
async fn journal_landed(
    state: &clax_http::state::AppState,
    entry: clax_store::bot_runs::CallEntry,
    answer: Value,
) -> clax_core::Result<()> {
    state
        .store
        .call(move |st| {
            let none = |_: &clax_store::Tx<'_>| Ok(());
            st.journal_app_write(&entry, &none, answer).map(|_| ())
        })
        .await
}

/// Steps 3 and 4 of a library's batch (the module documentation): the
/// batch `op` of `id`, then its row and its changes' announcement. Run as
/// a task of its own, so a library call dropped at its cancellation while
/// it waits on them (the sandbox stops waiting on a host call once the
/// run is cancelled) still records and announces a write that landed.
async fn write_and_record(
    state: clax_http::state::AppState,
    id: ArtifactId,
    op: AppDataOp,
    entry: clax_store::bot_runs::CallEntry,
    writes: Vec<BatchWrite>,
) -> Result<Vec<Written>, WriteError> {
    let written = state
        .app_data
        .call(&id, op)
        .await
        .and_then(AppDataReply::into_batch)
        .map_err(WriteError::Store)?;
    // Its row, with no guard that could refuse a write that landed; a
    // failure leaves the call's outcome unrecorded, which stops the
    // library call (never a refusal it could catch).
    journal_landed(&state, entry, batch_answer(&writes, &written))
        .await
        .map_err(|e| {
            WriteError::Store(CoreError::InvalidContext(format!(
                "the library's batch was written and its journal row was not: {e}"
            )))
        })?;
    announce(&state, &id, &written);
    Ok(written)
}

#[async_trait::async_trait]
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
    ) -> Result<Vec<Written>, WriteError> {
        let store_err = WriteError::Store;
        let failed = |e: HostError| WriteError::Store(as_core(e));
        let place = self.cx.inner_place(call.index).map_err(failed)?;
        let entry = self
            .cx
            .claim
            .entry_hashed(&place, &call.op, &call.args_hash)
            .map_err(failed)?;
        let op_id = entry.op_id();
        let id = self.id().map_err(store_err)?;
        let app_data = &self.host.state.app_data;
        // 1. A batch made before under the place's operation ID.
        let applied = app_data
            .call(&id, AppDataOp::Applied { op: op_id.clone() })
            .await
            .and_then(AppDataReply::into_applied)
            .map_err(store_err)?;
        if let Some(written) = applied {
            if let Err(e) = self
                .journal_landed(entry, batch_answer(&writes, &written))
                .await
            {
                tracing::warn!(
                    "clax-server: the row of a library's batch made before (run {}, place {}): {e}",
                    self.cx.row.id,
                    place.seq
                );
            }
            self.announce(&id, &written);
            return Ok(written);
        }
        // 2. The guard, in the instance's transaction: the run's write
        // right and the pack's.
        let (row, packs) = (self.cx.row.clone(), self.cx.guard.clone());
        let begin = entry.clone();
        let begun = self
            .host
            .state
            .store
            .call(move |st| {
                let write_right = bot_guard(st, &row);
                let guard = |tx: &clax_store::Tx<'_>| -> clax_core::Result<()> {
                    write_right(tx)?;
                    match packs.unwritable_in(tx)? {
                        Some(why) => Err(CoreError::invalid("forbidden", why)),
                        None => Ok(()),
                    }
                };
                st.app_write_begin(&begin, &guard)
                    .map(|prev| prev.is_some())
            })
            .await;
        let refused = |e: CoreError| match e {
            CoreError::Invalid {
                code: "forbidden",
                message,
            } => WriteError::Gate(HostError::new("forbidden", message)),
            e => WriteError::Store(e),
        };
        if begun.map_err(refused)? {
            // The journal holds the inner call already: the library host
            // reads it on the call made again.
            return Err(WriteError::Store(CoreError::InvalidContext(
                "the journal holds this batch already".into(),
            )));
        }
        // 3. The batch, under the operation ID, as the run's person.
        let caller = self.caller("write").await.map_err(refused)?;
        let audit = clax_core::audit::AuditCtx {
            actor: clax_core::audit::Actor::Bot {
                on_behalf_of: self.cx.row.person.clone(),
            },
            ..clax_core::audit::AuditCtx::DAEMON
        };
        let op = AppDataOp::Batch {
            ctx: WriteCtx::of(&audit).with_op(op_id),
            caps: self.caps().map_err(store_err)?,
            writes: writes.clone(),
            lww: false,
            caller,
            view: None,
        };
        // 3 and 4. The batch, its row and its announcement, on a task of
        // their own: a cancel that drops this call does not drop them.
        let job = write_and_record(self.host.state.clone(), id, op, entry, writes);
        match tokio::spawn(job).await {
            Ok(done) => done,
            Err(e) => Err(WriteError::Store(CoreError::InvalidContext(format!(
                "the library's batch stopped before its outcome was recorded: {e}"
            )))),
        }
    }
}
