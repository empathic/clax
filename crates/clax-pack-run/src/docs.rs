//! The documents a library reaches (the Pack API reference, sections 8.5
//! and 8.6), as the person its call acts for: [`LibraryDocs`], which a
//! run implements over the clax's artifact store, and [`ScratchDocs`], a
//! scratch store in memory, which a pack's test seeds (section 7.4), or
//! an eval's trial's, which its host keeps ([`crate::TrialStores`]).

use crate::host::Gate;
use clax_bot_sandbox::{HostError, MaybeSendSync};
use clax_core::db::{Caller, Level, Rules};
use clax_core::working::ManualClock;
use clax_core::{CoreError, Result};
use clax_pack::Store;
use clax_store::app_data::{AppData, ExportedDoc, OpId, WriteCtx};
use clax_store::docs::{BatchWrite, Doc, DocPage, DocQuery, Filter, MAX_LIMIT, Written};
use clax_store::landed::WriteFailed;
use serde_json::{Map, Value};
use std::sync::{Arc, Mutex};

/// The store operations behind a library's five `db` operations, made
/// as the person its call acts for, at that person's level under the
/// clax's own db rules ([`LibraryDocs::rules`]): the store's own checks
/// (section 8.5, check 6). The library host has made every other check
/// before it asks. Each error is the store's, which the host maps with
/// `clax_store::docs::script_failure`.
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
pub trait LibraryDocs: MaybeSendSync {
    /// The clax's own db rules, whose private paths no pattern of `needs`
    /// covers (section 3.2). `Rules::default()` for a clax that declares
    /// none: `data/users` alone is private.
    fn rules(&self) -> &Rules;

    /// The collections that hold a document the person may read, in name
    /// order.
    async fn collections(&self) -> Result<Vec<String>>;

    /// A page of `collection`'s documents, in ID order: at most `limit`
    /// (the store's default when `None`), after the ID `cursor`.
    async fn list(
        &self,
        collection: &str,
        limit: Option<usize>,
        cursor: Option<String>,
    ) -> Result<DocPage>;

    /// The document `id` of `collection`, or `None`.
    async fn get(&self, collection: &str, id: &str) -> Result<Option<Doc>>;

    /// A page of the documents of `collection` that match every filter,
    /// in ID order: at most `clax_store::docs::MAX_LIMIT`, after the ID
    /// `cursor`, with the cursor of the next page. The host pages through
    /// every match (section 8.5, `db.query`).
    async fn query(
        &self,
        collection: &str,
        filters: Vec<Filter>,
        cursor: Option<String>,
    ) -> Result<DocPage>;

    /// The library call's one batch, `writes`, made as the inner call
    /// `call` (section 8.6). This is the one place that, in this order:
    ///
    /// 1. answers a batch already made under `call`'s operation ID with
    ///    what the store answered it then, before any check that could
    ///    refuse it (a step run again after a crash between the write and
    ///    its journal row);
    /// 2. asks `gate` whether the call may write
    ///    ([`Gate::check`]`(true)`), inside the write's own transaction
    ///    where the store allows it, so a hash withdrawn before the
    ///    write lands writes nothing;
    /// 3. writes `writes` in one transaction, all or none, with no
    ///    last-writer-wins (an unpinned write of a document that exists is
    ///    refused), under `call`'s operation ID; and may journal the inner
    ///    call's row (`clax_store::docs::batch_answer` of what it wrote) in
    ///    the same transaction, in which case the journal's
    ///    [`InnerJournal::keep`](crate::InnerJournal::keep) of that index
    ///    finds it there and keeps it as it is.
    ///
    /// # Errors
    /// On which side of the write, as every write of a script's
    /// (`clax_store::landed`): [`WriteFailed::Refused`] with the gate's
    /// refusal ([`gate_error`]) or the store's, nothing written;
    /// [`WriteFailed::Diverged`] when the store holds another batch under
    /// `call`'s operation ID; [`WriteFailed::Unknown`] when the batch may
    /// have landed.
    async fn batch(
        &self,
        call: &InnerWrite,
        writes: Vec<BatchWrite>,
        gate: &dyn Gate,
    ) -> std::result::Result<Vec<Written>, WriteFailed>;
}

/// What identifies a library's batch ([`LibraryDocs::batch`]): its
/// inner call's number, from 1, its operation and the SHA-256 of its
/// arguments (`args_hash`), and the operation ID the journal gives its
/// place ([`InnerJournal::op_id`](crate::InnerJournal::op_id)), from which
/// the store answers it made again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InnerWrite {
    pub index: u8,
    pub op: String,
    pub args_hash: String,
    pub op_id: Option<OpId>,
}

/// A [`Gate`]'s error as a store's, which [`WriteFailed::Refused`]
/// carries: its refusal (`forbidden`, `not_found`) keeps its code; a
/// failure to decide is a failure, which stops the library call.
#[must_use]
pub fn gate_error(e: HostError) -> CoreError {
    match e.code.as_str() {
        "forbidden" => CoreError::invalid("forbidden", e.message),
        "not_found" => CoreError::invalid("not_found", e.message),
        _ => CoreError::InvalidContext(e.message),
    }
}

/// A scratch store's clock: stopped at the epoch.
fn epoch() -> Arc<ManualClock> {
    Arc::new(ManualClock::at("1970-01-01T00:00:00Z"))
}

/// The documents of `seed` as a store takes a copy of them.
fn exported(seed: &Store) -> Vec<ExportedDoc> {
    seed.iter()
        .flat_map(|(collection, docs)| {
            docs.iter().map(move |(id, body)| ExportedDoc {
                path: format!("{collection}/{id}"),
                collection: collection.clone(),
                json: Value::Object(body.clone()).to_string(),
                version: 1,
                updated_at: String::new(),
            })
        })
        .collect()
}

/// A scratch document store, as a pack's test has it in memory (section
/// 7.4) and an eval's trial in a file of its own (7.7): seeded from a
/// case, each document at version 1, reached as its owner with no db
/// rules, its clock stopped at the epoch.
pub struct ScratchDocs {
    data: Mutex<AppData>,
    rules: Rules,
    caller: Caller,
    /// What keeps the store's file open where its host keeps it
    /// ([`ScratchDocs::on_host`]): dropped after `data`, its connection.
    _held: Option<Box<dyn std::any::Any + Send + Sync>>,
}

impl ScratchDocs {
    /// A scratch store holding `seed`: each collection path, each
    /// document ID in it and each body, at version 1.
    ///
    /// # Errors
    /// The store could not be made or seeded.
    pub fn new(seed: &Store) -> Result<ScratchDocs> {
        // A library's write of a variant is checked as a clax's store
        // checks it (Pack API reference 6.4).
        let docs = ScratchDocs::on(AppData::open_in_memory(epoch())?);
        docs.data().seed(&exported(seed))?;
        Ok(docs)
    }

    /// A scratch store in the file at `path`, as an eval's trial has it
    /// (section 7.7): made when it is missing (with its directory) and
    /// seeded from `seed`, each document at version 1, reached as its owner
    /// with no db rules, its clock stopped at the epoch. A store that was
    /// written since it was made (its document sequence moved) is opened
    /// as it is and not seeded again, so a trial that is resumed finds the
    /// documents it left.
    ///
    /// # Errors
    /// The file could not be made, opened or seeded.
    pub fn at(path: &std::path::Path, seed: &Store) -> Result<ScratchDocs> {
        let docs = ScratchDocs::on(AppData::open(path, epoch())?);
        docs.seed_once(seed)?;
        Ok(docs)
    }

    /// The scratch store [`ScratchDocs::at`] made at `path`, which a
    /// trial's library calls and its observation open: `NotFound` when
    /// there is none, and none is made.
    ///
    /// # Errors
    /// `NotFound`; the store's.
    pub fn existing(path: &std::path::Path) -> Result<ScratchDocs> {
        Ok(ScratchDocs::on(AppData::open_existing(path, epoch())?))
    }

    /// The clock a scratch store's [`AppData`] runs on: stopped at the
    /// epoch. A host that opens the store's database itself
    /// ([`ScratchDocs::on_host`]) opens its `AppData` on it.
    #[must_use]
    pub fn clock() -> Arc<dyn clax_core::working::Clock> {
        epoch()
    }

    /// The scratch store over `data`, a store its host opened on a
    /// database of its own keeping (on the clock [`ScratchDocs::clock`]),
    /// holding `held` (what keeps that database open) for as long as the
    /// store lives and dropping it after the store's connection. Not
    /// seeded: [`ScratchDocs::seed_once`] seeds it.
    #[must_use]
    pub fn on_host(data: AppData, held: Box<dyn std::any::Any + Send + Sync>) -> ScratchDocs {
        ScratchDocs {
            _held: Some(held),
            ..ScratchDocs::on(data)
        }
    }

    /// Seeds the store from `seed`, each document at version 1, unless it
    /// was written since it was made (its document sequence moved), as
    /// [`ScratchDocs::at`] does: a trial that is resumed finds the
    /// documents it left.
    ///
    /// # Errors
    /// The store could not be read or seeded.
    pub fn seed_once(&self, seed: &Store) -> Result<()> {
        if self.doc_seq()? == 0 {
            self.data().seed(&exported(seed))?;
        }
        Ok(())
    }

    fn on(data: AppData) -> ScratchDocs {
        ScratchDocs {
            data: Mutex::new(data.with_check(Arc::new(clax_pack::variant::WriteCheck::default()))),
            rules: Rules::default(),
            caller: Caller::new(Level::Owner, None),
            _held: None,
        }
    }

    /// The same store under the clax's own db rules `rules`, whose private
    /// paths no pattern of `needs` covers (section 3.2). Its owner still
    /// reaches every document.
    #[must_use]
    pub fn with_rules(mut self, rules: Rules) -> ScratchDocs {
        self.rules = rules;
        self
    }

    /// Whether a batch was written under the operation ID `id`, with any
    /// digest: what a run's `LibraryEnv::began` asks of its store.
    ///
    /// # Errors
    /// The store's.
    pub fn began(&self, id: &str) -> Result<bool> {
        let op = OpId {
            id: id.to_string(),
            digest: String::new(),
        };
        match self.data().applied::<serde_json::Value>(&op) {
            Ok(found) => Ok(found.is_some()),
            Err(CoreError::Invalid {
                code: "key_reused", ..
            }) => Ok(true),
            Err(e) => Err(e),
        }
    }

    fn data(&self) -> std::sync::MutexGuard<'_, AppData> {
        self.data.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The whole store, read as section 7.4 compares it: collection,
    /// then document ID, then body, leaving out collections that hold no
    /// document. Versions are left out.
    ///
    /// # Errors
    /// The store could not be read, or holds a body that is not an
    /// object.
    pub fn documents(&self) -> Result<Store> {
        let (docs, _) = self
            .data()
            .copy_out(&self.rules, &self.caller, usize::MAX, usize::MAX)?;
        let mut out = Store::new();
        for d in docs {
            let id = d.path.rsplit('/').next().unwrap_or_default().to_string();
            let body: Map<String, Value> =
                serde_json::from_str(&d.json).map_err(|_| CoreError::Corrupt {
                    artifact_id: String::new(),
                    column: "docs.json",
                    version: None,
                })?;
            out.entry(d.collection).or_default().insert(id, body);
        }
        Ok(out)
    }

    /// The store's document sequence: it moves on with every change, so
    /// a test reads with it that nothing was written.
    ///
    /// # Errors
    /// The store could not be read.
    pub fn doc_seq(&self) -> Result<i64> {
        self.data().doc_seq()
    }

    /// The batch this store holds under the operation ID `op`, as it was
    /// answered then; `None` when none was made under it.
    ///
    /// # Errors
    /// The store's (`key_reused` for one made under the ID with another
    /// digest).
    pub fn applied_batch(&self, op: &OpId) -> Result<Option<Vec<Written>>> {
        self.data().applied::<Vec<Written>>(op)
    }

    /// Writes `writes` in one transaction under the operation ID `op`,
    /// with no last-writer-wins, as the store's owner: a library call's
    /// batch once its gate passed.
    ///
    /// # Errors
    /// The store's.
    pub fn batch_under(&self, op: Option<OpId>, writes: Vec<BatchWrite>) -> Result<Vec<Written>> {
        let mut w = WriteCtx::of(&clax_core::audit::AuditCtx::DAEMON);
        if let Some(op) = op {
            w = w.with_op(op);
        }
        self.data()
            .doc_batch(&w, &self.rules, writes, false, &self.caller)
    }

    /// Writes `writes` as another writer would, outside any library call:
    /// a test's change between two calls.
    ///
    /// # Errors
    /// The store's.
    pub fn write(&self, writes: Vec<BatchWrite>) -> Result<Vec<Written>> {
        let w = WriteCtx::of(&clax_core::audit::AuditCtx::DAEMON);
        self.data()
            .doc_batch(&w, &self.rules, writes, false, &self.caller)
    }
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl LibraryDocs for ScratchDocs {
    fn rules(&self) -> &Rules {
        &self.rules
    }

    async fn collections(&self) -> Result<Vec<String>> {
        Ok(self
            .data()
            .doc_collections(&self.rules, Some(&self.caller))?
            .into_iter()
            .map(|(c, _)| c)
            .collect())
    }

    async fn list(
        &self,
        collection: &str,
        limit: Option<usize>,
        cursor: Option<String>,
    ) -> Result<DocPage> {
        let q = DocQuery {
            collection: collection.to_string(),
            limit,
            cursor,
            ..DocQuery::default()
        };
        self.data()
            .doc_query_visible(&self.rules, &q, &self.caller, None)
    }

    async fn get(&self, collection: &str, id: &str) -> Result<Option<Doc>> {
        self.data()
            .doc_get(&self.rules, &format!("{collection}/{id}"), &self.caller)
    }

    async fn query(
        &self,
        collection: &str,
        filters: Vec<Filter>,
        cursor: Option<String>,
    ) -> Result<DocPage> {
        let q = DocQuery {
            collection: collection.to_string(),
            filters,
            limit: Some(MAX_LIMIT),
            cursor,
            ..DocQuery::default()
        };
        self.data()
            .doc_query_visible(&self.rules, &q, &self.caller, None)
    }

    async fn batch(
        &self,
        call: &InnerWrite,
        writes: Vec<BatchWrite>,
        gate: &dyn Gate,
    ) -> std::result::Result<Vec<Written>, WriteFailed> {
        // 1. A batch made again answers what it answered; another batch
        // under the operation ID is a divergence.
        if let Some(op) = &call.op_id {
            match self.applied_batch(op) {
                Ok(Some(written)) => return Ok(written),
                Ok(None) => {}
                Err(
                    e @ CoreError::Invalid {
                        code: "key_reused", ..
                    },
                ) => return Err(WriteFailed::Diverged(e)),
                Err(e) => return Err(WriteFailed::Refused(e)),
            }
        }
        // 2. The gate. A scratch store has one writer, so nothing lands
        // between the gate and the write.
        gate.check(true)
            .await
            .map_err(|e| WriteFailed::Refused(gate_error(e)))?;
        // 3. The write, under the call's operation ID: all or none, in
        // the process's own store, so its failure wrote nothing.
        self.batch_under(call.op_id.clone(), writes)
            .map_err(WriteFailed::Refused)
    }
}
