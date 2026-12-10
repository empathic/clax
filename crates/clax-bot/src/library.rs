//! A pack's library as a surface of a run (the Pack API reference,
//! sections 8 and 9.1; the packs design, section 3, "The library
//! provider").
//!
//! A run on a clax binds, when it is made, each pack of the clax's
//! current version by its hash ([`pack_binding`]): a binding of version 2
//! of the pack's surface, whose scope pins the artifact, the pack's name,
//! its hash, the version that carried it and its `data`
//! (`{"pack": {…}}`, [`PackPin`]), and whose operations, for a thread
//! run, are every operation its library defines. The daemon's
//! [`LibraryResolver`] answers the provider of such a binding: a
//! [`LibraryProvider`] over the pack's files recorded by hash
//! (`pack_texts`), never the
//! clax's current version, so a version published while the run goes on
//! does not change what the run executes.
//!
//! Each call of a pack operation is one call of the library
//! (`clax_pack_run::call_library_at`), invoked on the step's library
//! service ([`StepServices`]):
//!
//! 1. a call whose place holds a row is answered from it, and the
//!    library does not run;
//! 2. the gate ([`RunGate`]): the run's person still reaches the clax,
//!    and a version of the clax carried the pinned hash; a refusal is journaled as
//!    the call's outcome;
//! 3. the library runs with its inner calls journaled at their own
//!    places under the call's (`clax_pack_run::inner_seq`,
//!    [`StoreJournal`]), its documents the run's artifact's as the run's
//!    person ([`LibraryEnv::docs`]), its clock the step's and its seed
//!    the call's operation ID's;
//! 4. its outcome is journaled at the call's place with what it charged
//!    (`Store::spend_journaled`), on the pack's own library compute line
//!    (`clax_pack_run::LibraryUsage::metered`): its CPU, and that of every
//!    call of another pack's library it made, at the larger of its
//!    memory limit and peak.
//!
//! A step's library calls share the CPU limit of the step's own script
//! ([`StepCompute`], the attempt's, through its [`Claim`]): each runs
//! under the least of its own limit and what the step has left, and once
//! nothing is left a call is not run and settles `provider_error`, as a
//! library that runs out of CPU does (a call an earlier attempt began
//! still runs, under its own limit: its write may have landed). So one
//! step's library compute is bounded by the script's CPU limit, not by
//! its call limit times a library's; see the Pack API reference, 8.9.
//!
//! One execution of a step's script holds one library service for the
//! clax (or the eval trial) its pack bindings serve ([`StepServices`]):
//! every library their trees reach, loaded as ES modules into one
//! sandbox, started by the first library call and closed when the
//! script execution ends. A library's memory is a cache while it lives
//! (the reference, 8.9); a step made again starts a cold one. The
//! script's sandbox is given room for it ([`SurfaceProvider::serves`]).
//!
//! A call of an operation the pack's manifest gives the open page (`page`,
//! and every operation tagged `@waits`, reference 2.1) is no library
//! call: it goes to an open page of the clax through the resolver's page
//! broker ([`crate::page_calls`]), and is `unavailable` where there is
//! none. A run a page started (its binding's scope names the page's
//! registration, [`page_scope`]) tells that registration how it goes and
//! how it ended, through the same broker.
//!
//! A library's `clax.<dep>.<op>` call (section 8.10) invokes the
//! dependency's library on the same service, as a nested library call
//! under the same run, person and journal
//! (`clax_pack_run::call_library_at`): at the hash the version that
//! carried the dependent's hash recorded for it ([`LibraryResolver`]
//! reads the tree of a pin's dependencies from the versions that carried
//! each hash, never the clax's current version), its own gate
//! ([`RunGate`] over the dependency's pin: a version of the clax carried
//! that hash), its documents' write guard the dependency's, and its
//! inner calls at the places one level below the call that made it
//! (`inner_seq(outer, [.., i, j])`, [`RunLevel`]).
//!
//! A library call whose write reached the store and whose outcome could
//! not be recorded (`LibraryEnd::Interrupted`), or whose outcome could
//! not be journaled, answers [`Answer::abandoned`]: the script is told
//! nothing, the attempt is dropped and the step executed again, where
//! the call made again replays the library's inner calls from their rows
//! and its batch from the store's record of its operation ID, so nothing
//! is written twice. One made again that takes another path at a place
//! where its earlier attempt left an inner row or a batch
//! (`LibraryEnd::Diverged`) answers [`Answer::diverged`]: the replay ends
//! there, `replay_diverged`, and nothing is journaled at its place.

use crate::host::host_error;
use crate::page_calls::{PageCall, PageCalls};
use crate::registry::Resolver;
use crate::scripted_page::{PageAnswers, ScriptedPage};
use crate::surface::{
    Answer, BindingAsStored, Call, CallPlace, Claim, End, Fields, Progress, RunInfo, StepCompute,
    StepCx, StepEnd, StepParts, StepSession, SurfaceProvider, err_json, recorded,
};
use clax_bot_sandbox::{HostError, MaybeSendSync, Sandbox, Service};
use clax_core::ArtifactId;
use clax_core::audit::{AuditKind, AuditRecord};
use clax_pack::{Settings, ValidPack};
use clax_pack_run::{
    Deps, Gate, InnerJournal, InnerRow, Level, LibraryCall, LibraryDocs, LibraryEnd, LibraryLimits,
    Nest, PLACE_LEVELS, Tree, inner_seq, seed_of, trace_seq,
};
use clax_store::Store;
use clax_store::app_data::OpId;
use clax_store::bot_runs::{Run, StoredBinding};
use clax_store::bot_web::Spend;
use clax_surface::{Definition, Reserved};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

/// What a pack binding pins (its scope's `pack`): the clax, the pack's
/// name, the hash the run is bound to, the version that carried it when
/// the run was made, and the hash's `data` (reference 9.4).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackPin {
    pub artifact: String,
    pub name: String,
    pub hash: String,
    pub version: u32,
    pub data: u32,
}

impl PackPin {
    /// The binding scope that holds the pin: `{"pack": {"artifact",
    /// "name", "hash", "version", "data"}}`.
    #[must_use]
    pub fn scope(&self) -> Value {
        json!({"pack": {
            "artifact": self.artifact,
            "name": self.name,
            "hash": self.hash,
            "version": self.version,
            "data": self.data,
        }})
    }

    /// The pin a binding's scope holds, when it is a pack binding's.
    #[must_use]
    pub fn of(scope: &Value) -> Option<PackPin> {
        let p = scope.get("pack")?;
        let s = |k: &str| p.get(k).and_then(Value::as_str).map(str::to_string);
        let n = |k: &str| {
            p.get(k)
                .and_then(Value::as_u64)
                .and_then(|n| u32::try_from(n).ok())
        };
        Some(PackPin {
            artifact: s("artifact")?,
            name: s("name")?,
            hash: s("hash")?,
            version: n("version")?,
            data: n("data")?,
        })
    }
}

/// The binding of the pack `pin` names, with `operations` (the dotted
/// names the run holds; a thread run, every one its library defines): of
/// the pack's surface, by
/// its hash, served by no registration, its scope the pin.
#[must_use]
pub fn pack_binding(pin: &PackPin, operations: Vec<String>) -> StoredBinding {
    StoredBinding::bound(
        pin.name.clone(),
        Some(pin.hash.clone()),
        None,
        None,
        pin.scope(),
        operations,
    )
}

/// Where a library of a call tree keeps its inner calls under the
/// script's call: the indices of the dependency calls that lead to it
/// (none for the library the script called; section 8.10), at most
/// `PLACE_LEVELS - 1` of them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Path {
    at: [u8; PLACE_LEVELS],
    len: usize,
}

impl Path {
    /// The indices, outermost first.
    #[must_use]
    pub fn indices(&self) -> &[u8] {
        &self.at[..self.len]
    }

    /// The path of the dependency this library calls at its inner call
    /// `i`; `None` when its inner calls would have no place.
    #[must_use]
    pub fn below(&self, i: u8) -> Option<Path> {
        if i == 0 || self.len + 1 >= PLACE_LEVELS {
            return None;
        }
        let mut next = *self;
        next.at[self.len] = i;
        next.len += 1;
        Some(next)
    }

    fn with(&self, i: u8) -> Vec<u8> {
        let mut p = self.indices().to_vec();
        p.push(i);
        p
    }
}

/// What the pack binding of a run of one of the pack's agents adds to its
/// scope (`{"pack": {…}, "agent": {…}}`, beside [`PackPin`]): the agent's
/// name in the pack and the SHA-256 of its file at the pinned hash; the
/// base agent's operations (*B*: the pack's operations its kind and its
/// `allow` both match, which bound every variant of it), kept as it was
/// started (a run is declared those its binding holds);
/// its limits; and, for a variant, the variant's path, the document
/// version it was read at and the SHA-256 of the copy kept
/// (`bot_variant_texts`). A binding without it is a pack bound into a
/// thread run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentPin {
    pub name: String,
    pub sha256: String,
    pub declares: Vec<String>,
    pub limits: crate::surface::SurfaceLimits,
    /// The model tier the run was made on (`quick`, `default`,
    /// `complex`); `None` in a pin made before it was kept.
    pub tier: Option<String>,
    pub variant: Option<VariantPin>,
}

/// A variant's part of an [`AgentPin`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VariantPin {
    pub path: String,
    pub version: u64,
    pub sha256: String,
}

impl AgentPin {
    /// The scope member `agent` holding the pin.
    #[must_use]
    pub fn value(&self) -> Value {
        let mut limits = serde_json::Map::new();
        if let Some(n) = self.limits.max_steps {
            limits.insert("max_steps".into(), json!(n));
        }
        if let Some(n) = self.limits.max_run_credits {
            limits.insert("max_run_credits".into(), json!(n));
        }
        if let Some(n) = self.limits.max_run_minutes {
            limits.insert("max_run_minutes".into(), json!(n));
        }
        let mut v = json!({
            "name": self.name,
            "sha256": self.sha256,
            "declares": self.declares,
            "limits": limits,
        });
        if let Some(tier) = &self.tier {
            v["tier"] = json!(tier);
        }
        if let Some(var) = &self.variant {
            v["variant"] = json!({"path": var.path, "version": var.version, "sha256": var.sha256});
        }
        v
    }

    /// The pin a pack binding's scope holds, when it is a run of an
    /// agent's.
    #[must_use]
    pub fn of(scope: &Value) -> Option<AgentPin> {
        let a = scope.get("agent")?;
        let s = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
        let l = |k: &str| {
            a.get("limits")
                .and_then(|l| l.get(k))
                .and_then(Value::as_u64)
        };
        let variant = match a.get("variant") {
            None => None,
            Some(v) => Some(VariantPin {
                path: s(v, "path")?,
                version: v.get("version").and_then(Value::as_u64)?,
                sha256: s(v, "sha256")?,
            }),
        };
        Some(AgentPin {
            name: s(a, "name")?,
            sha256: s(a, "sha256")?,
            declares: a
                .get("declares")?
                .as_array()?
                .iter()
                .map(|o| o.as_str().map(str::to_string))
                .collect::<Option<Vec<_>>>()?,
            limits: crate::surface::SurfaceLimits {
                max_effects: None,
                max_steps: l("max_steps").and_then(|n| u32::try_from(n).ok()),
                max_run_minutes: l("max_run_minutes").and_then(|n| u32::try_from(n).ok()),
                max_run_credits: l("max_run_credits"),
            },
            tier: s(a, "tier"),
            variant,
        })
    }
}

/// The binding of the pack `pin` names for a run of its agent `agent`,
/// holding `operations` (the agent's, narrowed by a variant and by the
/// starter: never more than [`AgentPin::declares`]).
#[must_use]
pub fn agent_binding(pin: &PackPin, agent: &AgentPin, operations: Vec<String>) -> StoredBinding {
    let mut scope = pin.scope();
    scope["agent"] = agent.value();
    StoredBinding::bound(
        pin.name.clone(),
        Some(pin.hash.clone()),
        None,
        None,
        scope,
        operations,
    )
}

/// What the pack binding of an eval's trial adds to its scope
/// (`{"pack": {…}, "agent": {…}, "fixture": {"trial", "page"}}`, the Pack
/// API reference 7.7): the trial whose scratch store is the run's
/// documents, instead of any artifact's, and the case's scripted answers
/// of the open page. A run bound so has no artifact
/// ([`clax_store::bot_runs::Run::artifact`] is `None`), and a binding
/// that names a fixture binds no run that has one ([`LibraryResolver`]).
#[derive(Clone, Debug, PartialEq)]
pub struct Fixture {
    /// The trial: `<eval ID>/<ordinal>`, an eval's ULID and its trial's
    /// number ([`Fixture::parts`]), by which the daemon finds its store.
    pub trial: String,
    /// The case's `page` (7.7), in its order.
    pub page: Vec<clax_pack::PageAnswer>,
}

impl Fixture {
    /// The scope member `fixture`.
    #[must_use]
    pub fn value(&self) -> Value {
        let page: Vec<Value> = self
            .page
            .iter()
            .map(|p| {
                let mut v = json!({"op": p.op});
                if let Some(args) = &p.args {
                    v["args"] = json!(args);
                }
                match &p.reply {
                    clax_pack::PageReply::Answer(a) => v["answer"] = a.clone(),
                    clax_pack::PageReply::Error(code) => v["error"] = json!(code),
                }
                v
            })
            .collect();
        json!({"trial": self.trial, "page": page})
    }

    /// The fixture a pack binding's scope names, when it names a whole
    /// one whose trial is well formed ([`Fixture::parts`]).
    #[must_use]
    pub fn of(scope: &Value) -> Option<Fixture> {
        let f = scope.get("fixture")?;
        let trial = f.get("trial")?.as_str()?.to_string();
        Fixture::parts(&trial)?;
        let page = f
            .get("page")?
            .as_array()?
            .iter()
            .map(|p| {
                let reply = match (p.get("answer"), p.get("error").and_then(Value::as_str)) {
                    (Some(a), None) => clax_pack::PageReply::Answer(a.clone()),
                    (None, Some(code)) => clax_pack::PageReply::Error(code.to_string()),
                    _ => return None,
                };
                Some(clax_pack::PageAnswer {
                    op: p.get("op")?.as_str()?.to_string(),
                    args: match p.get("args") {
                        None => None,
                        Some(a) => Some(a.as_array()?.clone()),
                    },
                    reply,
                })
            })
            .collect::<Option<Vec<_>>>()?;
        Some(Fixture { trial, page })
    }

    /// Whether a pack binding's scope names a fixture at all, well formed
    /// or not: such a binding never binds an artifact's run.
    #[must_use]
    pub fn named(scope: &Value) -> bool {
        scope.get("fixture").is_some()
    }

    /// The eval's ID and the trial's number of `trial`
    /// (`<eval ID>/<ordinal>`): an ID of 26 ASCII letters and digits (a
    /// ULID) and a number from 1 written without a leading zero; `None`
    /// for anything else, which names no store.
    #[must_use]
    pub fn parts(trial: &str) -> Option<(&str, u32)> {
        let (eval, n) = trial.split_once('/')?;
        let id_ok = eval.len() == 26 && eval.bytes().all(|b| b.is_ascii_alphanumeric());
        let n_ok = !n.is_empty() && !n.starts_with('0') && n.bytes().all(|b| b.is_ascii_digit());
        if !(id_ok && n_ok) {
            return None;
        }
        Some((eval, n.parse().ok().filter(|n| *n >= 1)?))
    }
}

/// The binding of the pack `pin` names for a trial of an eval: an agent's
/// ([`agent_binding`]) whose scope names `fixture`, holding `operations`.
#[must_use]
pub fn fixture_binding(
    pin: &PackPin,
    agent: &AgentPin,
    fixture: &Fixture,
    operations: Vec<String>,
) -> StoredBinding {
    let mut scope = pin.scope();
    scope["agent"] = agent.value();
    scope["fixture"] = fixture.value();
    StoredBinding::bound(
        pin.name.clone(),
        Some(pin.hash.clone()),
        None,
        None,
        scope,
        operations,
    )
}

/// `scope`, a pack binding's, naming the page registration that started
/// the run (`{"page": {"registration": …}}`): the run's events and end
/// are told to it ([`LibraryProvider`]).
pub fn page_scope(scope: &mut Value, registration: &str) {
    scope["page"] = json!({"registration": registration});
}

/// The page registration that started a run, as its pack binding's scope
/// names it ([`page_scope`]); `None` for a run no page started.
#[must_use]
pub fn started_by_page(scope: &Value) -> Option<String> {
    scope
        .get("page")?
        .get("registration")?
        .as_str()
        .map(str::to_string)
}

/// The SHA-256, in lowercase hex, of a pack surface's canonical manifest:
/// the hash a page's registration of the surface has
/// ([`crate::bot_surfaces::read_registration`]), and what a run's page
/// call is made and judged under.
#[must_use]
pub fn surface_hash(surface: &Definition) -> String {
    clax_core::audit::sha256_hex(clax_surface::canonical_manifest(surface).as_bytes())
}

/// One library call's context, for its documents
/// ([`LibraryEnv::docs`]): the run's row, the pin of the pack whose
/// library it is, what its batch's guard checks of the clax's versions
/// (`guard`: that pin, the pins of the libraries above it and of the
/// packs it depends on, section 8.10), the driver's claim, the script
/// call's place, and the library's path under it (a dependency's), under
/// which the library's batch is journaled at its inner place. For an
/// eval's trial, `fixture` names the trial whose scratch store the
/// documents are ([`Fixture::trial`]); `None` for every other run, whose
/// documents are its artifact's.
#[derive(Clone)]
pub struct LibraryCallCx<'a> {
    pub row: &'a Run,
    pub pin: &'a PackPin,
    pub guard: PackGuard,
    pub claim: Claim<'a>,
    pub outer: &'a CallPlace,
    pub path: Path,
    pub fixture: Option<&'a str>,
}

/// What a library's write and its calls are held to of the clax's
/// versions (reference 9.1, 9.4 and 8.10): each pin of `writers` (the
/// library's own, then each library's above it in the call tree, nearest
/// first) may write ([`pack_unwritable_in`](clax_store::pack_runs::pack_unwritable_in)),
/// and a version of the clax carried each of `callees` (the packs the
/// library depends on, at every depth) at its hash
/// ([`pack_callable_in`](clax_store::pack_runs::pack_callable_in)): one
/// keyed lookup each, none for a pack that depends on nothing.
/// The store's reason a pin (its name, hash and `data`) may not write.
pub type Unwritable<'a> = dyn FnMut(&str, &str, u32) -> clax_core::Result<Option<String>> + 'a;
/// Whether a version of the clax carried a pin (its name and hash).
pub type Callable<'a> = dyn FnMut(&str, &str) -> clax_core::Result<bool> + 'a;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackGuard {
    pub writers: Vec<PackPin>,
    pub callees: Vec<PackPin>,
}

impl PackGuard {
    /// The guard of the library of `pin` alone: no pack above it, none
    /// below.
    #[must_use]
    pub fn of(pin: &PackPin) -> PackGuard {
        PackGuard {
            writers: vec![pin.clone()],
            callees: Vec::new(),
        }
    }

    /// Why a call of the library may not go on, a write when `write`:
    /// for a write, the first writer's reason not to; for a read, no
    /// version of the clax having carried the library's own hash; then the
    /// first callee no version carried at its hash. `unwritable(name, hash, data)` and `callable(name, hash)`
    /// are the store's, in or out of a transaction.
    ///
    /// # Errors
    /// The store's.
    pub fn refusal(
        &self,
        write: bool,
        unwritable: &mut Unwritable<'_>,
        callable: &mut Callable<'_>,
    ) -> clax_core::Result<Option<String>> {
        if write {
            for p in &self.writers {
                if let Some(why) = unwritable(&p.name, &p.hash, p.data)? {
                    return Ok(Some(why));
                }
            }
        } else if let Some(p) = self.writers.first()
            && !callable(&p.name, &p.hash)?
        {
            return Ok(Some(format!(
                "no version of this clax carries the pack {} at the hash this run started with",
                p.name
            )));
        }
        let own = self.writers.first().map_or("", |p| p.name.as_str());
        for p in &self.callees {
            if !callable(&p.name, &p.hash)? {
                return Ok(Some(format!(
                    "the pack {own} depends on the pack {}, and no version of this clax carries it at the hash this run started with",
                    p.name
                )));
            }
        }
        Ok(None)
    }

    /// [`PackGuard::refusal`] of a write inside the transaction `tx` (a
    /// batch's guard).
    ///
    /// # Errors
    /// The store's.
    pub fn unwritable_in(&self, tx: &clax_store::Tx<'_>) -> clax_core::Result<Option<String>> {
        use clax_store::pack_runs::{pack_callable_in, pack_unwritable_in};
        let artifact = self.writers.first().map_or("", |p| p.artifact.as_str());
        self.refusal(
            true,
            &mut |name, hash, data| pack_unwritable_in(tx, artifact, name, hash, data),
            &mut |name, hash| pack_callable_in(tx, artifact, name, hash),
        )
    }
}

impl LibraryCallCx<'_> {
    /// The place of the library's inner call `i` (from 1) under the
    /// script's call.
    ///
    /// # Errors
    /// `unavailable` for a script call past the places the inner calls'
    /// encoding takes (`clax_pack_run::MAX_OUTER_SEQ`).
    pub fn inner_place(&self, i: u8) -> Result<CallPlace, HostError> {
        inner_place(&self.claim, self.outer, &self.path.with(i))
    }
}

fn inner_place(claim: &Claim<'_>, outer: &CallPlace, path: &[u8]) -> Result<CallPlace, HostError> {
    let seq = inner_seq(outer.seq, path).ok_or_else(|| {
        HostError::new(
            "unavailable",
            format!(
                "call {} of the step has no journal places for a library's inner calls",
                outer.seq
            ),
        )
        .retryable()
    })?;
    Ok(CallPlace::new(
        claim.run_id(),
        outer.step,
        outer.attempt,
        seq,
    ))
}

/// What a run's library calls reach beyond the run loop's store: what
/// the daemon implements over its documents and its people.
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
pub trait LibraryEnv: MaybeSendSync {
    /// The documents of the run's artifact as the run's person, at their
    /// level under the clax's db rules, for one library call. Its batch
    /// ([`LibraryDocs::batch`]) goes through
    /// `clax_store::landed::app_write`: a batch made before under the
    /// inner call's operation ID answered from the artifact store's
    /// record, the run's write guard and the pack's
    /// (`clax_store::pack_runs::pack_unwritable_in`) in a journal
    /// transaction before the write, the write under that ID, and the
    /// inner call's row with no guard.
    ///
    /// For an eval's trial (`cx.fixture`), the documents are the trial's
    /// scratch store and nothing of any artifact's: reached as its owner
    /// with no db rules, a write landing there alone.
    async fn docs<'a>(&'a self, cx: LibraryCallCx<'a>) -> Box<dyn LibraryDocs + 'a>;

    /// Whether the run's person may still reach the run's artifact:
    /// `forbidden` when not, a retryable error when it cannot be told. A
    /// run with no artifact (an eval's trial) reaches none and is refused
    /// nothing here: whether a version carried its pack's hash is the
    /// gate's to check.
    async fn reach(&self, row: &Run) -> Result<(), HostError>;

    /// Whether the run's store holds a batch written under the operation
    /// ID `first` (with any digest): the ID of a library call's first
    /// inner place, where a library whose first inner call is its batch
    /// wrote, its row lost. The store is the artifact's, or for an eval's
    /// trial (`fixture`) the trial's scratch store.
    async fn began(&self, row: &Run, fixture: Option<&str>, first: &str)
    -> Result<bool, HostError>;

    /// Shows the run `row` of the agent `agent` (`<pack>/<agent>`, or a
    /// variant's path) at work on its artifact (`on`), renewed at each
    /// step, or no longer (`!on`, when the run has ended). Nothing is
    /// answered; an environment that shows nothing does nothing.
    async fn working(&self, _row: &Run, _agent: &str, _on: bool) {}
}

/// The gate of a run's library calls (reference 8.5, check 4): the run's
/// person still reaches the clax ([`LibraryEnv::reach`]), a version of
/// the clax carried the hash the run is pinned to and each hash it
/// depends on (8.10), and for a write, the hash may write (9.4), and
/// so may each library's above it in the call tree ([`PackGuard`]). Asked
/// before the library runs, by each read and before each dependency call;
/// a batch's documents ask its in-transaction twin
/// ([`PackGuard::unwritable_in`]).
pub struct RunGate<'a> {
    env: &'a dyn LibraryEnv,
    store: &'a Arc<Store>,
    row: &'a Run,
    guard: PackGuard,
}

impl<'a> RunGate<'a> {
    /// The gate of the library of `pin` alone ([`PackGuard::of`]).
    #[must_use]
    pub fn new(
        env: &'a dyn LibraryEnv,
        store: &'a Arc<Store>,
        row: &'a Run,
        pin: &PackPin,
    ) -> RunGate<'a> {
        RunGate::with(env, store, row, PackGuard::of(pin))
    }

    /// The gate of a library of a call tree, held to `guard`.
    #[must_use]
    pub fn with(
        env: &'a dyn LibraryEnv,
        store: &'a Arc<Store>,
        row: &'a Run,
        guard: PackGuard,
    ) -> RunGate<'a> {
        RunGate {
            env,
            store,
            row,
            guard,
        }
    }
}

fn unreadable(e: &clax_core::CoreError) -> HostError {
    HostError::new(
        "unavailable",
        format!("the versions that carry the pack could not be read: {e}"),
    )
    .retryable()
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl Gate for RunGate<'_> {
    async fn check(&self, write: bool) -> Result<(), HostError> {
        self.env.reach(self.row).await?;
        let guard = self.guard.clone();
        let artifact = guard.writers.first().map(|p| p.artifact.clone());
        let id = ArtifactId::parse(artifact.as_deref().unwrap_or_default())
            .map_err(|e| host_error(&e))?;
        let refusal = self
            .store
            .call(move |st| {
                guard.refusal(
                    write,
                    &mut |name, hash, data| st.pack_unwritable(&id, name, hash, data),
                    &mut |name, hash| st.pack_callable(&id, name, hash),
                )
            })
            .await
            .map_err(|e| unreadable(&e))?;
        match refusal {
            Some(why) => Err(HostError::new("forbidden", why)),
            None => Ok(()),
        }
    }
}

/// The journal of one library call's inner calls in the run's call
/// journal: inner call `i` at place
/// `clax_pack_run::inner_seq(outer, [.., i])` of the step (the library's
/// path, then `i`), each written with the driver's claim, a batch under
/// that place's operation ID.
pub struct StoreJournal<'a> {
    claim: Claim<'a>,
    outer: &'a CallPlace,
    path: Path,
    trace: &'a Trace,
}

impl<'a> StoreJournal<'a> {
    /// The journal of the library at `path` under the script's call, the
    /// short form of each inner call's arguments kept in `trace`.
    #[must_use]
    pub fn at(
        claim: Claim<'a>,
        outer: &'a CallPlace,
        path: Path,
        trace: &'a Trace,
    ) -> StoreJournal<'a> {
        StoreJournal {
            claim,
            outer,
            path,
            trace,
        }
    }
}

/// What a library call's tree saw of its inner calls' arguments, for the
/// call's trace ([`trace_seq`]): the short form [`shown_args`] makes of
/// each, by the inner call's path under the script's call (`[i]`, and
/// `[i, j]` for a dependency's), in path order. Made for one call.
#[derive(Default)]
pub struct Trace(Mutex<BTreeMap<Vec<u8>, Value>>);

impl Trace {
    fn see(&self, path: Vec<u8>, shown: Value) {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(path, shown);
    }

    /// Every short form seen, keyed by its path's indices joined by `.`
    /// (`"1"`, `"3.2"`).
    fn args(&self) -> serde_json::Map<String, Value> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .map(|(path, shown)| {
                let key: Vec<String> = path.iter().map(u8::to_string).collect();
                (key.join("."), shown.clone())
            })
            .collect()
    }
}

/// The short form of an inner call's arguments that the run's view shows,
/// as it shows a script's own `db.*` call: `{target}`, the `collection/id`
/// or `collection` the call names ([`crate::api::target`]); for a
/// `db.batch`, which names none, `{writes}`, how many writes of each kind
/// (`set`, `update`, `delete`, else `other`) it holds. Never a document's
/// value, a query's filter or a dependency call's arguments: `None` for
/// those, and for a call that names nothing.
#[must_use]
pub fn shown_args(op: &str, args: &Value) -> Option<Value> {
    if op == "db.batch" {
        let mut kinds: BTreeMap<&str, u64> = BTreeMap::new();
        for w in args.get(0).and_then(Value::as_array).into_iter().flatten() {
            let kind = w
                .get("op")
                .and_then(Value::as_str)
                .filter(|k| matches!(*k, "set" | "update" | "delete"))
                .unwrap_or("other");
            *kinds.entry(kind).or_default() += 1;
        }
        return Some(json!({ "writes": kinds }));
    }
    if !op.starts_with("db.") {
        return None;
    }
    let list = args.as_array().map_or(&[][..], Vec::as_slice);
    crate::api::target(op, list, "").map(|t| json!({ "target": t }))
}

fn journal_error(e: &clax_core::CoreError) -> HostError {
    HostError::new(
        "unavailable",
        format!("the run's journal could not be reached: {e}"),
    )
    .retryable()
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl InnerJournal for StoreJournal<'_> {
    async fn row(&self, i: u8) -> Result<Option<InnerRow>, HostError> {
        let place = inner_place(&self.claim, self.outer, &self.path.with(i))?;
        let entry = self
            .claim
            .store()
            .bot_call(self.claim.run_id(), place.step, place.seq)
            .map_err(|e| journal_error(&e))?;
        Ok(entry.map(|e| InnerRow {
            op: e.op().to_string(),
            args_hash: e.args_hash().to_string(),
            ok: e.ok(),
            result: e.result().clone(),
        }))
    }

    async fn keep(&self, i: u8, row: &InnerRow) -> Result<(), HostError> {
        let place = inner_place(&self.claim, self.outer, &self.path.with(i))?;
        let entry = self
            .claim
            .entry_hashed(&place, &row.op, &row.args_hash)
            .map_err(|e| HostError {
                retryable: true,
                ..e
            })?
            .answered(row.ok, row.result.clone());
        self.claim
            .store()
            .record_bot_call(&entry)
            .map(|_| ())
            .map_err(|e| journal_error(&e))
    }

    fn saw(&self, i: u8, op: &str, args: &Value) {
        if let Some(shown) = shown_args(op, args) {
            self.trace.see(self.path.with(i), shown);
        }
    }

    fn op_id(&self, i: u8, op: &str, args_hash: &str) -> Option<OpId> {
        let place = inner_place(&self.claim, self.outer, &self.path.with(i)).ok()?;
        self.claim
            .entry_hashed(&place, op, args_hash)
            .ok()
            .map(|e| e.op_id())
    }
}

/// One library's level of a run's call tree (section 8.10): its journal
/// at its path under the script's call, its documents as the run's
/// person under its write guard, its gate, both held to its
/// [`PackGuard`] (its own pin, the pins of the libraries above it, `above`,
/// nearest first, and of the packs it depends on), and the level of each
/// dependency it calls, at the hash the version that carried its
/// dependent recorded (`tree`'s pins).
pub struct RunLevel<'a> {
    env: &'a dyn LibraryEnv,
    store: &'a Arc<Store>,
    row: &'a Run,
    tree: &'a PackTree,
    pin: &'a PackPin,
    above: Vec<PackPin>,
    claim: Claim<'a>,
    outer: &'a CallPlace,
    path: Path,
    fixture: Option<&'a str>,
    journal: StoreJournal<'a>,
    docs: Box<dyn LibraryDocs + 'a>,
    gate: RunGate<'a>,
}

impl<'a> RunLevel<'a> {
    /// The level of the library of the pack `pin` pins at `path` under
    /// the script's call `outer`, below the libraries whose pins are
    /// `above` (nearest first); its documents an eval's trial's scratch
    /// store when `fixture` names the trial ([`LibraryCallCx::fixture`]);
    /// the short form of its inner calls' arguments kept in `trace`.
    #[allow(clippy::too_many_arguments)]
    pub async fn new(
        env: &'a dyn LibraryEnv,
        store: &'a Arc<Store>,
        row: &'a Run,
        tree: &'a PackTree,
        pin: &'a PackPin,
        above: Vec<PackPin>,
        claim: Claim<'a>,
        outer: &'a CallPlace,
        path: Path,
        fixture: Option<&'a str>,
        trace: &'a Trace,
    ) -> RunLevel<'a> {
        let guard = tree.guard(pin, &above);
        let docs = env
            .docs(LibraryCallCx {
                row,
                pin,
                guard: guard.clone(),
                claim,
                outer,
                path,
                fixture,
            })
            .await;
        RunLevel {
            env,
            store,
            row,
            tree,
            pin,
            above,
            claim,
            outer,
            path,
            fixture,
            journal: StoreJournal::at(claim, outer, path, trace),
            docs,
            gate: RunGate::with(env, store, row, guard),
        }
    }
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl Level for RunLevel<'_> {
    fn journal(&self) -> &dyn InnerJournal {
        &self.journal
    }
    fn docs(&self) -> &dyn LibraryDocs {
        &*self.docs
    }
    fn gate(&self) -> &dyn Gate {
        &self.gate
    }
    async fn below(
        &self,
        i: u8,
        pack: &ValidPack,
    ) -> Result<Option<Box<dyn Level + '_>>, HostError> {
        let Some(path) = self.path.below(i) else {
            return Ok(None);
        };
        let Some(pin) = self.tree.pins.get(&pack.name) else {
            return Err(HostError::new(
                "unavailable",
                format!(
                    "the pack {} this library depends on is not pinned",
                    pack.name
                ),
            )
            .retryable());
        };
        let mut above = vec![self.pin.clone()];
        above.extend(self.above.iter().cloned());
        Ok(Some(Box::new(
            RunLevel::new(
                self.env,
                self.store,
                self.row,
                self.tree,
                pin,
                above,
                self.claim,
                self.outer,
                path,
                self.fixture,
                self.journal.trace,
            )
            .await,
        )))
    }
}

/// A pack and the packs its library calls, transitively (section 8.10),
/// each at the hash the version that carried its dependent recorded:
/// what a pack binding serves.
pub struct PackTree {
    /// Every pack of the tree, the bound one among them.
    pub packs: Vec<ValidPack>,
    /// The pin of each, by name.
    pub pins: BTreeMap<String, PackPin>,
}

impl PackTree {
    /// The pack named `name`.
    #[must_use]
    pub fn pack(&self, name: &str) -> Option<&ValidPack> {
        self.packs.iter().find(|p| p.name == name)
    }

    /// The pins of the packs `name` depends on, at every depth, in name
    /// order.
    #[must_use]
    pub fn callees(&self, name: &str) -> Vec<PackPin> {
        let mut seen: std::collections::BTreeSet<&str> = std::collections::BTreeSet::new();
        let mut todo = vec![name];
        while let Some(n) = todo.pop() {
            for dep in self
                .pack(n)
                .into_iter()
                .flat_map(|p| p.manifest.packs.keys())
            {
                if seen.insert(dep.as_str()) {
                    todo.push(dep);
                }
            }
        }
        seen.iter()
            .filter_map(|n| self.pins.get(*n).cloned())
            .collect()
    }

    /// The guard of the library of `pin` below the libraries whose pins
    /// are `above`, nearest first.
    #[must_use]
    pub fn guard(&self, pin: &PackPin, above: &[PackPin]) -> PackGuard {
        let mut writers = vec![pin.clone()];
        writers.extend(above.iter().cloned());
        PackGuard {
            writers,
            callees: self.callees(&pin.name),
        }
    }
}

/// The library service of one execution of a step's script (the Pack API
/// reference, 8.4): for each clax (or eval trial) its pack bindings
/// serve, one service holding every library their trees reach, by pack
/// name, started by the first library call and closed when the script
/// execution ends ([`StepServices::close`]). A pack two trees pin at two
/// hashes is held by no service: a call that would reach it answers
/// `unavailable`.
#[derive(Default)]
pub struct StepServices {
    held: Mutex<Vec<Held>>,
}

/// One service of a [`StepServices`].
struct Held {
    /// The clax's artifact ID, or `trial:<trial>` for an eval's trial.
    key: String,
    /// Each pack it holds, with the hash it is pinned to.
    packs: Vec<(ValidPack, String)>,
    /// The packs two trees pin at two hashes.
    split: Vec<String>,
    /// The service, once started, and the names of the packs it holds.
    service: Option<(Arc<dyn Service>, Vec<String>)>,
}

impl StepServices {
    fn held(&self) -> std::sync::MutexGuard<'_, Vec<Held>> {
        self.held.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Notes the packs of `tree` among those the service of `key` holds:
    /// each provider's session notes its tree as it begins, so the
    /// service, started by the first call, holds every one.
    pub(crate) fn register(&self, key: &str, tree: &PackTree) {
        let mut held = self.held();
        let at = match held.iter().position(|h| h.key == key) {
            Some(at) => at,
            None => {
                held.push(Held {
                    key: key.to_string(),
                    packs: Vec::new(),
                    split: Vec::new(),
                    service: None,
                });
                held.len() - 1
            }
        };
        let h = &mut held[at];
        for pack in &tree.packs {
            let hash = tree
                .pins
                .get(&pack.name)
                .map(|p| p.hash.clone())
                .unwrap_or_default();
            match h.packs.iter().find(|(p, _)| p.name == pack.name) {
                Some((_, kept)) if *kept != hash => h.split.push(pack.name.clone()),
                Some(_) => {}
                None => h.packs.push((pack.clone(), hash)),
            }
        }
    }

    /// The service of `key`, started on `sandbox` under `limits` when it
    /// is not yet, holding `tree`'s packs among the others noted.
    ///
    /// # Errors
    /// `unavailable` for a tree a pack of which is pinned at two hashes,
    /// or which was not noted before the service started.
    pub(crate) fn service(
        &self,
        key: &str,
        tree: &PackTree,
        sandbox: &dyn Sandbox,
        limits: LibraryLimits,
    ) -> Result<Arc<dyn Service>, HostError> {
        self.register(key, tree);
        let mut held = self.held();
        let Some(h) = held.iter_mut().find(|h| h.key == key) else {
            return Err(HostError::new("unavailable", "no library service was noted").retryable());
        };
        if let Some(split) = tree.packs.iter().find(|p| h.split.contains(&p.name)) {
            return Err(HostError::new(
                "unavailable",
                format!(
                    "the run's packs pin two versions of the pack {}, and one library service holds one",
                    split.name
                ),
            ));
        }
        if let Some((service, holds)) = &h.service {
            if let Some(late) = tree.packs.iter().find(|p| !holds.contains(&p.name)) {
                return Err(HostError::new(
                    "unavailable",
                    format!(
                        "the pack {} was bound after the step's library service started, which holds no library of it",
                        late.name
                    ),
                )
                .retryable());
            }
            return Ok(service.clone());
        }
        let packs: Vec<ValidPack> = h.packs.iter().map(|(p, _)| p.clone()).collect();
        let service: Arc<dyn Service> =
            Arc::from(sandbox.serve(clax_pack_run::service_spec(&packs, limits)));
        let holds = packs.iter().map(|p| p.name.clone()).collect();
        h.service = Some((service.clone(), holds));
        Ok(service)
    }

    /// Ends every service: the script execution that held them has
    /// ended.
    pub fn close(&self) {
        let closed: Vec<Arc<dyn Service>> = self
            .held()
            .iter_mut()
            .filter_map(|h| h.service.take().map(|(service, _)| service))
            .collect();
        drop(closed);
    }
}

/// Answers the provider of each pack binding ([`PackPin`] in its scope,
/// no registration): a [`LibraryProvider`] over the pack's files as the
/// store keeps them by hash, read with one point read of the store and parsed
/// once, then held, under the binding's whole pin (its clax among it),
/// while it is among the most recently bound packs (as
/// many as a run binds surfaces beside Clax's own,
/// `crate::joins::MAX_JOINED`). A pack whose files are no longer kept,
/// or no longer read as a valid pack, is served by no provider: its
/// calls are answered `unavailable`.
pub struct LibraryResolver {
    store: Arc<Store>,
    env: Arc<dyn LibraryEnv>,
    sandbox: Arc<dyn Sandbox>,
    held: Mutex<Vec<(PackPin, Arc<PackTree>)>>,
    /// Where page operations go; `None`: they answer `unavailable`.
    pages: Option<Arc<PageCalls>>,
}

impl LibraryResolver {
    #[must_use]
    pub fn new(
        store: Arc<Store>,
        env: Arc<dyn LibraryEnv>,
        sandbox: Arc<dyn Sandbox>,
    ) -> LibraryResolver {
        LibraryResolver {
            store,
            env,
            sandbox,
            held: Mutex::new(Vec::new()),
            pages: None,
        }
    }

    /// This resolver, sending the pack operations the open page answers
    /// through `pages`.
    #[must_use]
    pub fn with_pages(mut self, pages: Arc<PageCalls>) -> LibraryResolver {
        self.pages = Some(pages);
        self
    }

    /// The pack kept for `pin` and its dependencies, read and checked
    /// when they are not held. A tree is held under the whole pin it was
    /// read for: its pins name that pin's clax, whose versions gate and
    /// guard every library of the tree, and a hash alone does not name a
    /// clax (a fork carries its source's packs at their hashes).
    fn pack(&self, pin: &PackPin) -> Option<Arc<PackTree>> {
        {
            let mut held = self.held.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(at) = held.iter().position(|(kept, _)| kept == pin) {
                let hit = held.remove(at);
                let pack = hit.1.clone();
                held.push(hit);
                return Some(pack);
            }
        }
        let pack = match self.read(pin) {
            Ok(pack) => Arc::new(pack),
            Err(why) => {
                tracing::warn!(
                    "clax-bot: the pack {} at {} is not served: {why}",
                    pin.name,
                    pin.hash
                );
                return None;
            }
        };
        let mut held = self.held.lock().unwrap_or_else(|e| e.into_inner());
        held.push((pin.clone(), pack.clone()));
        if held.len() > crate::joins::MAX_JOINED {
            held.remove(0);
        }
        Some(pack)
    }

    fn read(&self, pin: &PackPin) -> Result<PackTree, String> {
        read_tree(&self.store, pin)
    }
}

/// The tree of `pin` (what its provider serves, to a thread run or an
/// agent run): its pack and, by the hashes the version that carried each
/// recorded of its dependencies, theirs, their files as the store keeps
/// them (by hash: the store keys a hash's kept texts by it); read together as the packs of
/// a clax holding them alone.
///
/// # Errors
/// Why the tree is not served, in words.
pub fn read_tree(store: &Store, pin: &PackPin) -> Result<PackTree, String> {
    {
        let id = ArtifactId::parse(&pin.artifact).map_err(|e| e.to_string())?;
        let mut pins: BTreeMap<String, PackPin> = BTreeMap::new();
        let mut files: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
        let mut todo = vec![(pin.name.clone(), pin.hash.clone())];
        while let Some((name, hash)) = todo.pop() {
            if let Some(seen) = pins.get(&name) {
                if seen.hash != hash {
                    return Err(format!("it depends on two hashes of the pack {name}"));
                }
                continue;
            }
            let texts = store
                .pack_text(&hash)
                .map_err(|e| format!("the kept files of {name} could not be read: {e}"))?
                .ok_or_else(|| format!("the files of {name} at its hash are no longer kept"))?;
            if texts.name != name {
                return Err(format!(
                    "the files kept under {name}'s hash are {}'s",
                    texts.name
                ));
            }
            let carried = store
                .pack_at(&id, &name, &hash)
                .map_err(|e| format!("the versions of {name} could not be read: {e}"))?
                .ok_or_else(|| format!("no version of the clax carries {name} at its hash"))?;
            todo.extend(
                carried
                    .deps
                    .iter()
                    .map(|d| (d.name.clone(), d.hash.clone())),
            );
            // A dependency's pin carries the newest version that carried
            // that hash.
            let version = if name == pin.name {
                pin.version
            } else {
                carried.version
            };
            pins.insert(
                name.clone(),
                PackPin {
                    artifact: pin.artifact.clone(),
                    name: name.clone(),
                    hash,
                    version,
                    data: carried.data,
                },
            );
            files.insert(name, texts.files);
        }
        let packs = packs_of(&files)?;
        Ok(PackTree { packs, pins })
    }
}

/// The pack `pin` names, read with the packs it depends on ([`read_tree`]):
/// how every reader with a pin at hand reads a pack (its skills, its page
/// operations, its surface), a pack that depends on another among them.
///
/// # Errors
/// Why the tree is not served, in words.
pub fn read_pack(store: &Store, pin: &PackPin) -> Result<ValidPack, String> {
    read_tree(store, pin)?
        .packs
        .into_iter()
        .find(|p| p.name == pin.name)
        .ok_or_else(|| format!("its kept files do not read as the pack {}", pin.name))
}

/// The pack `name` whose kept files (by path from its directory) are
/// `files`, as a clax holding it alone with the `db` capability reads it:
/// for a pack known to depend on no other ([`read_pack`] reads one that
/// may, by its pin).
///
/// # Errors
/// The refusals of the check (a pack that depends on another is refused
/// read alone: [`packs_of`] reads it with its dependencies).
pub fn pack_of(name: &str, files: &BTreeMap<String, String>) -> Result<ValidPack, String> {
    packs_of(&BTreeMap::from([(name.to_string(), files.clone())]))?
        .into_iter()
        .find(|p| p.name == name)
        .ok_or_else(|| format!("its kept files do not read as the pack {name}"))
}

/// The packs whose kept files (by name, then by path from the pack's
/// directory) are `files`, as a clax holding them alone with the `db`
/// capability reads them: every one valid, or the first refusals.
///
/// # Errors
/// The refusals of the check.
pub fn packs_of(
    files: &BTreeMap<String, BTreeMap<String, String>>,
) -> Result<Vec<ValidPack>, String> {
    let mut tree: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    for (name, texts) in files {
        for (path, text) in texts {
            tree.insert(format!("packs/{name}/{path}"), text.clone().into_bytes());
        }
    }
    tree.insert(
        clax_pack::CLAX_JSON.to_string(),
        json!({"capabilities": {"db": {}}, "bot": {"packs": files.keys().collect::<Vec<_>>()}})
            .to_string()
            .into_bytes(),
    );
    let reserved = Reserved::of(&[crate::api::definition()]);
    let report = clax_pack::check(&tree, &Settings::default(), &reserved);
    if report.ok() && report.valid.len() == files.len() {
        return Ok(report.valid);
    }
    Err({
        let why: Vec<String> = report
            .refusals
            .iter()
            .take(3)
            .map(|r| format!("{} {}: {}", r.file, r.code, r.message))
            .collect();
        format!("its kept files do not read as a pack: {}", why.join("; "))
    })
}

impl Resolver for LibraryResolver {
    fn resolve(
        &self,
        row: &Run,
        _kind: &str,
        binding: &BindingAsStored,
    ) -> Option<Arc<dyn SurfaceProvider>> {
        if binding.registration.is_some() {
            return None;
        }
        let pin = PackPin::of(&binding.scope)?;
        if pin.name != binding.surface {
            return None;
        }
        // An eval's trial's binding binds only a run with no artifact, and
        // that run binds no other pack: its documents are the trial's
        // scratch store, never the pinned clax's (`LibraryEnv::docs`).
        let fixture = if Fixture::named(&binding.scope) {
            if row.artifact().is_some() {
                return None;
            }
            Some(Fixture::of(&binding.scope)?)
        } else {
            if pin.artifact != row.artifact_id {
                return None;
            }
            None
        };
        let tree = self.pack(&pin)?;
        let definition = surface_hash(&tree.pack(&pin.name)?.surface);
        let page: Option<Arc<dyn PageAnswers>> = fixture
            .as_ref()
            .map(|f| Arc::new(ScriptedPage::new(f.page.clone())) as Arc<dyn PageAnswers>);
        Some(Arc::new(LibraryProvider {
            agent: AgentPin::of(&binding.scope),
            started_by: started_by_page(&binding.scope),
            definition,
            pages: self.pages.clone(),
            pin,
            tree,
            operations: binding.operations.clone(),
            fixture: fixture.map(|f| f.trial),
            page,
            store: self.store.clone(),
            env: self.env.clone(),
            sandbox: self.sandbox.clone(),
        }))
    }
}

/// The provider of one pack binding for one tick of one run (the module
/// documentation).
pub struct LibraryProvider {
    pin: PackPin,
    /// The pack and its dependencies; the pack is among them.
    tree: Arc<PackTree>,
    /// The operations the binding has (`None`: every one of the surface).
    operations: Option<Vec<String>>,
    /// The agent the run is of, when it is a run of one of the pack's
    /// agents.
    agent: Option<AgentPin>,
    /// For an eval's trial, the trial whose scratch store the library's
    /// documents are ([`Fixture::trial`]).
    fixture: Option<String>,
    /// Who answers the run's calls of the operations the open page
    /// answers, when anyone here does: for an eval's trial, the case's
    /// script ([`ScriptedPage`]). `None`: such a call goes to an open page
    /// of the clax ([`LibrarySession::page_call`]).
    page: Option<Arc<dyn PageAnswers>>,
    /// The page registration that started the run, when a page did.
    started_by: Option<String>,
    /// [`surface_hash`] of the pack's surface.
    definition: String,
    /// Where page operations go.
    pages: Option<Arc<PageCalls>>,
    store: Arc<Store>,
    env: Arc<dyn LibraryEnv>,
    sandbox: Arc<dyn Sandbox>,
}

impl LibraryProvider {
    /// The agent the provider's run is of, as the run is shown at work:
    /// `<pack>/<agent>`, or the variant's path. `None` for a pack bound
    /// into a thread run, and for a run of another surface's kind.
    fn shown_agent(&self, run: &RunInfo) -> Option<String> {
        let agent = self.agent.as_ref()?;
        if run.kind_surface() != self.pin.name {
            return None;
        }
        Some(match &agent.variant {
            Some(v) => v.path.clone(),
            None => format!("{}/{}", self.pin.name, agent.name),
        })
    }

    /// Shows run `run` of the provider's agent at work (`on`) or no
    /// longer, through the environment; a run whose row does not read is
    /// logged and not shown.
    async fn show_working(&self, run: &RunInfo, on: bool) {
        let Some(agent) = self.shown_agent(run) else {
            return;
        };
        let id = run.id.clone();
        match self.store.call(move |st| st.run(&id)).await {
            Ok(Some(row)) => self.env.working(&row, &agent, on).await,
            Ok(None) => {}
            Err(e) => tracing::warn!("clax-bot: showing run {} at work: {e}", run.id),
        }
    }

    /// The pin the provider serves.
    #[must_use]
    pub fn pin(&self) -> &PackPin {
        &self.pin
    }

    /// The service its calls run in, among a step's ([`StepServices`]):
    /// the clax's, or the eval trial's.
    fn service_key(&self) -> String {
        match &self.fixture {
            Some(trial) => format!("trial:{trial}"),
            None => self.pin.artifact.clone(),
        }
    }

    /// The pack the provider serves.
    fn pack(&self) -> &ValidPack {
        // The resolver makes a provider only of a tree that holds it.
        self.tree
            .pack(&self.pin.name)
            .unwrap_or(&self.tree.packs[0])
    }

    /// A provider of `pin` over `tree`, with the binding's
    /// `operations`: a resolver's, or a test's over its own environment.
    #[must_use]
    pub fn new(
        pin: PackPin,
        tree: Arc<PackTree>,
        operations: Option<Vec<String>>,
        store: Arc<Store>,
        env: Arc<dyn LibraryEnv>,
        sandbox: Arc<dyn Sandbox>,
    ) -> Option<LibraryProvider> {
        let definition = surface_hash(&tree.pack(&pin.name)?.surface);
        Some(LibraryProvider {
            pin,
            tree,
            operations,
            agent: None,
            fixture: None,
            page: None,
            started_by: None,
            definition,
            pages: None,
            store,
            env,
            sandbox,
        })
    }
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl SurfaceProvider for LibraryProvider {
    fn definition(&self) -> &Definition {
        &self.pack().surface
    }

    /// A run of one of the pack's agents is bounded by the agent's limits
    /// (a variant's where it gives one), within its policy's.
    fn limits(&self) -> crate::surface::SurfaceLimits {
        self.agent.as_ref().map(|a| a.limits).unwrap_or_default()
    }

    /// A call of the pack starts the step's library service when its
    /// tree has a library.
    fn serves(&self) -> bool {
        self.tree.packs.iter().any(|p| p.library.is_some())
    }

    /// The agent a run of one of the pack's agents is of
    /// ([`crate::prompt::AgentWords`]): its words from the files kept for
    /// the pinned hash, a variant's from the copy kept when the run was
    /// started (`bot_variant_texts`). `Ok(None)` for a pack bound into a
    /// thread run.
    ///
    /// # Errors
    /// `prompt_gone` (not retryable) when the agent's file or the
    /// variant's copy is no longer kept; a store error, retryable.
    fn agent(&self, _run: &RunInfo) -> Result<Option<crate::prompt::AgentWords>, HostError> {
        let Some(agent) = &self.agent else {
            return Ok(None);
        };
        let gone = |what: String| HostError::new(crate::registry::CODE_PROMPT_GONE, what);
        let words = self
            .pack()
            .agents
            .get(&agent.name)
            .and_then(|a| self.pack().text(&a.words))
            .ok_or_else(|| {
                gone(format!(
                    "the agent {}/{} is not in the pack's files at {}",
                    self.pin.name, agent.name, self.pin.hash
                ))
            })?
            .to_string();
        let variant = match &agent.variant {
            None => None,
            Some(v) => {
                let kept = self
                    .store
                    .variant_text(&v.sha256)
                    .map_err(|e| HostError {
                        retryable: true,
                        ..host_error(&e)
                    })?
                    .ok_or_else(|| gone(format!("the copy of {} is no longer kept", v.path)))?;
                let words = serde_json::from_str::<Value>(&kept.json)
                    .ok()
                    .and_then(|d| d.get("words").and_then(Value::as_str).map(str::to_string));
                Some(crate::prompt::VariantWords {
                    path: v.path.clone(),
                    sha256: v.sha256.clone(),
                    words,
                })
            }
        };
        Ok(Some(crate::prompt::AgentWords {
            name: format!("{}/{}", self.pin.name, agent.name),
            words,
            variant,
        }))
    }

    async fn begin<'s>(&'s self, cx: StepCx<'s>) -> clax_core::Result<Box<dyn StepSession + 's>> {
        // The library's clock is the step's, as the model's script's is:
        // the time its first attempt began.
        let (run, step) = (cx.run.id.clone(), cx.step);
        // The step's run's row: the run the session's calls are journaled,
        // guarded and charged under, whichever run this provider was made
        // for.
        let (started, now, script_cpu_ms, row) = self
            .store
            .call(move |st| {
                let started = st
                    .open_step(&run)?
                    .filter(|s| s.n == step)
                    .map(|s| s.started_at);
                let cpu = crate::run::RunSettings::from_store(st)?.script_cpu_ms;
                let row = st.run(&run)?.ok_or(clax_core::CoreError::NotFound)?;
                Ok((started, st.now_utc(), cpu, row))
            })
            .await?;
        let now_ms = started
            .and_then(|at| chrono::DateTime::parse_from_rfc3339(&at).ok())
            .map_or_else(|| now.timestamp_millis(), |t| t.timestamp_millis());
        let mut limits = LibraryLimits::default();
        limits.0.cpu_ms = limits.0.cpu_ms.min(script_cpu_ms.max(1));
        if let Some(services) = cx.claim.services() {
            services.register(&self.service_key(), &self.tree);
        }
        Ok(Box::new(LibrarySession {
            row,
            provider: self,
            cx,
            now_ms,
            limits,
            own: StepServices::default(),
        }))
    }

    async fn ending(
        &self,
        _cx: StepCx<'_>,
        _end: &End,
        _result: Option<&Value>,
    ) -> clax_core::Result<Fields> {
        Ok(Fields::new())
    }

    /// A run of one of the pack's agents is shown at work on its clax,
    /// as the agent ([`LibraryEnv::working`]), renewed at each step.
    async fn working(&self, run: &RunInfo) {
        self.show_working(run, true).await;
    }

    /// Tells the page registration that started the run how it goes
    /// (as an outside provider tells its host, `crate::outside`). Lossy,
    /// as a host's events are.
    fn progress(&self, run: &RunInfo, progress: &Progress<'_>) {
        let (Some(registration), Some(pages)) = (&self.started_by, &self.pages) else {
            return;
        };
        if run.kind_surface() != self.pin.name {
            return;
        }
        if let Some(event) = crate::outside::progress_event(&run.id, &self.pin.name, progress) {
            pages.broker().progress(registration, &run.id, event);
        }
    }

    /// Shows a run of one of the pack's agents no longer at work, and
    /// records the run's end for the page registration that started it,
    /// delivered with each of its `serve`s until it acknowledges: what the
    /// page's `run.done` settles on. A failure is logged: the page can
    /// read the run's state.
    async fn ended(
        &self,
        run: &RunInfo,
        end: &End,
        result: Option<&Value>,
    ) -> Result<(), HostError> {
        self.show_working(run, false).await;
        let (Some(registration), Some(pages)) = (&self.started_by, &self.pages) else {
            return Ok(());
        };
        if let Err(why) = pages.broker().ended(
            registration,
            &run.id,
            crate::outside::as_told(end, true),
            result.cloned(),
        ) {
            tracing::warn!(
                "clax-bot: the end of run {} was not kept for its page {registration}: {why}",
                run.id
            );
        }
        Ok(())
    }
}

/// A [`LibraryProvider`]'s session: one step's calls.
struct LibrarySession<'s> {
    provider: &'s LibraryProvider,
    /// The row of the step's run.
    row: Run,
    cx: StepCx<'s>,
    /// The step's frozen clock, in milliseconds since the epoch.
    now_ms: i64,
    /// What each library call runs under: the sandbox's limits, its CPU
    /// no more than the run's own script may take (`RunSettings::
    /// script_cpu_ms`, the admin's setting).
    limits: LibraryLimits,
    /// The session's own library service, for a claim that holds none
    /// for the step ([`crate::surface::Claim::services`]).
    own: StepServices,
}

impl LibrarySession<'_> {
    /// A call of an operation the open page answers
    /// ([`crate::page_calls`]): `unavailable` where no page broker is
    /// given.
    async fn page_call(&self, gate: &RunGate<'_>, call: Call<'_>) -> Answer {
        let p = self.provider;
        let Some(pages) = &p.pages else {
            return Answer::refused(
                HostError::new(
                    "unavailable",
                    format!(
                        "clax.{}: no open page answers this clax's page operations here. \
                         Nothing happened",
                        call.op
                    ),
                )
                .retryable(),
            );
        };
        let waits = p
            .pack()
            .surface
            .operation(call.op)
            .is_some_and(|o| o.op.waits);
        let page = PageCall {
            row: &self.row,
            pack: &p.pin.name,
            pack_hash: &p.pin.hash,
            definition: &p.definition,
            waits,
            step_started_ms: self.now_ms,
            gate,
        };
        pages.call(&self.cx, &page, &call).await
    }

    /// Whether an earlier attempt began the library call at `outer`: a
    /// row of the journal at one of its inner places, at any level of its
    /// call tree, or a batch the artifact's store holds under the
    /// operation ID of a first inner place (`[1]`, `[1, 1]`, …: a library
    /// whose first inner call is its batch, or a call of a dependency
    /// whose first is, its rows lost). Any other batch has a row before
    /// it: the inner call that preceded it at its own level, or the
    /// dependency call that made it.
    async fn began(&self, outer: &CallPlace) -> Result<bool, HostError> {
        let first = inner_place(&self.cx.claim, outer, &[1])?;
        let last = inner_place(&self.cx.claim, outer, &[u8::MAX; PLACE_LEVELS])?;
        let (run, step) = (self.cx.claim.run_id().to_string(), outer.step);
        let (lo, hi) = (first.seq, last.seq);
        let rows = self
            .provider
            .store
            .call(move |st| st.has_bot_call_in(&run, step, lo, hi))
            .await
            .map_err(|e| journal_error(&e))?;
        if rows {
            return Ok(true);
        }
        // A first inner place at each depth the tree can reach: a pack
        // that depends on nothing has one level.
        let depths = if self.provider.tree.packs.len() > 1 {
            PLACE_LEVELS
        } else {
            1
        };
        for depth in 1..=depths {
            let place = inner_place(&self.cx.claim, outer, &[1; PLACE_LEVELS][..depth])?;
            let id = self
                .cx
                .claim
                .entry_hashed(&place, "", "")
                .map_err(|e| HostError {
                    retryable: true,
                    ..e
                })?
                .op_id()
                .id;
            let fixture = self.provider.fixture.as_deref();
            if self.provider.env.began(&self.row, fixture, &id).await? {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl StepSession for LibrarySession<'_> {
    async fn call(&self, call: Call<'_>) -> Answer {
        // A call the journal holds: its outcome, and the library does not
        // run again.
        if let Some(entry) = call.replay {
            return Answer::of(recorded(entry));
        }
        let p = self.provider;
        let pin = &p.pin;
        // An operation the binding does not have: the core refuses it
        // before any session sees it, and the session refuses it too.
        if p.operations
            .as_ref()
            .is_some_and(|ops| !ops.iter().any(|o| o == call.op))
        {
            return Answer::refused(HostError::new(
                "unknown_op",
                format!("clax.{} is no operation this run has", call.op),
            ));
        }
        let gate = RunGate::with(&*p.env, &p.store, &self.row, p.tree.guard(pin, &[]));
        let prefix = format!("{}.", pin.name);
        let below = call.op.strip_prefix(&prefix).unwrap_or(call.op);
        // An operation the open page answers is no library call: an eval's
        // trial's script answers it, else an open page of the clax.
        if p.pack().answerers.page.contains(below) {
            if let Some(page) = &p.page {
                return page.answer(&self.cx, &call, &gate).await;
            }
            return self.page_call(&gate, call).await;
        }
        // The gate before the library runs, unless an earlier attempt
        // began this call: its write may have landed, and nothing answers
        // a refusal for a write that landed (the library host answers
        // the call from its rows and the store's record).
        let begun = match self.began(call.place).await {
            Ok(begun) => begun,
            Err(e) => return Answer::unwritten(e),
        };
        if !begun && let Err(e) = gate.check(false).await {
            return if e.retryable {
                Answer::unwritten(e)
            } else {
                Answer::refused(e)
            };
        }
        let op = below;
        let place = call.place;
        let seed = seed_of(&format!(
            "bot:{}:{}:{}",
            self.cx.claim.run_id(),
            place.step,
            place.seq
        ));
        // The step's library calls share the script's CPU limit
        // (`StepCompute`): a call runs under what its step has left, and
        // with none left is refused as one that ran out of CPU, without
        // running. A call an earlier attempt began runs under its own
        // limit (its write may have landed, and only running it answers
        // it); what it uses is spent all the same.
        let meter = self.cx.claim.compute();
        let left = meter.filter(|_| !begun).map(StepCompute::left_ms);
        let trace = Trace::default();
        let out = if let (Some(0), Some(meter)) = (left, meter) {
            step_spent(&format!("{}.{op}", pin.name), meter.budget_ms())
        } else {
            let mut limits = self.limits;
            if let Some(left) = left {
                limits.0.cpu_ms = limits.0.cpu_ms.min(left);
            }
            let library = LibraryCall {
                pack: p.pack(),
                op,
                args: call.args.to_vec(),
                now_ms: self.now_ms,
                seed,
                limits,
            };
            let level = RunLevel::new(
                &*p.env,
                &p.store,
                &self.row,
                &p.tree,
                pin,
                Vec::new(),
                self.cx.claim,
                place,
                Path::default(),
                p.fixture.as_deref(),
                &trace,
            )
            .await;
            let tree = Tree::new(limits);
            if begun {
                tree.began();
            }
            let services = self.cx.claim.services().unwrap_or(&self.own);
            let service =
                match services.service(&p.service_key(), &p.tree, &*p.sandbox, self.limits) {
                    Ok(service) => service,
                    Err(e) => return Answer::unwritten(e),
                };
            let deps = Deps {
                packs: &p.tree.packs,
                service: &*service,
                cancel: self.cx.cancel,
            };
            clax_pack_run::call_library_at(
                &library,
                Nest::new(deps, &level, self.now_ms, seed, &tree),
            )
            .await
        };
        if let Some(meter) = meter {
            meter.spend(out.usage.cpu_us);
        }
        match out.end {
            LibraryEnd::Interrupted => {
                let e = out.settled.err().unwrap_or_else(|| {
                    HostError::new("unknown_outcome", "the library call was interrupted")
                });
                return Answer::abandoned(e);
            }
            // Nothing was written: the step run again makes the call again.
            LibraryEnd::Unavailable | LibraryEnd::Cancelled => {
                let e = out.settled.err().unwrap_or_else(|| {
                    HostError::new("unavailable", "the library call was not run").retryable()
                });
                return Answer::unwritten(e);
            }
            // The call made again took another path at a place where its
            // earlier attempt left a row or a batch: the replay ends here,
            // journaled by no one.
            LibraryEnd::Diverged => {
                let e = out.settled.err().unwrap_or_else(|| {
                    HostError::new(
                        crate::api::CODE_REPLAY_DIVERGED,
                        "the library call diverged",
                    )
                });
                return Answer::diverged(e);
            }
            _ => {}
        }
        // The call's outcome, journaled at its place with its compute.
        let entry = match self.cx.claim.entry(place, call.op, call.raw) {
            Ok(entry) => entry,
            Err(e) => return Answer::abandoned(e),
        };
        let entry = match &out.settled {
            Ok(v) => entry.answered(true, v.clone()),
            Err(e) => entry.answered(false, err_json(e)),
        };
        // The call's trace, journaled with it at its own place
        // (`trace_seq`): the library's logs, the compute charged and the
        // short form of what its inner calls named.
        let traced = match trace_seq(place.seq) {
            Some(seq) => {
                let at = CallPlace::new(self.cx.claim.run_id(), place.step, place.attempt, seq);
                match self
                    .cx
                    .claim
                    .entry_hashed(&at, "library.trace", entry.args_hash())
                {
                    Ok(e) => Some(e),
                    Err(e) => return Answer::abandoned(e),
                }
            }
            None => None,
        };
        let (logs, args) = (out.logs.clone(), trace.args());
        let cpu_ms = i64::try_from(out.usage.cpu_us.div_ceil(1000)).unwrap_or(i64::MAX);
        let audit = AuditRecord::new(AuditKind::BotScript, String::new())
            .with("title", format!("{}/lib.js", pin.name))
            .with(
                "library",
                json!({"pack": pin.name, "hash": pin.hash, "op": call.op}),
            )
            .with(
                "calls",
                json!(out.calls.iter().map(|c| c.op.clone()).collect::<Vec<_>>()),
            )
            .with(
                "cpu_ms",
                i64::try_from(out.usage.cpu_us.div_ceil(1000)).unwrap_or(i64::MAX),
            )
            .with("ok", out.settled.is_ok());
        let (row, driver) = (self.row.clone(), self.cx.claim.driver().clone());
        // A call refused for its step's spent compute ran no sandbox:
        // nothing to charge.
        let ran = !matches!((left, meter), (Some(0), Some(_)));
        let (usage, pack) = (out.usage, pin.name.clone());
        let spent = p
            .store
            .call(move |st| {
                let key_source = st.key_source_of(&row.person).unwrap_or(row.key_source);
                let usage = ran.then(|| usage.metered(&pack, key_source));
                let compute = usage
                    .as_ref()
                    .map(|m| json!({"line": m.line, "mib_ms": m.qty, "cpu_ms": cpu_ms}));
                let trace = traced
                    .filter(|_| !logs.is_empty() || !args.is_empty() || compute.is_some())
                    .map(|e| {
                        let mut t = json!({"logs": logs, "args": args});
                        if let Some(c) = compute {
                            t["compute"] = c;
                        }
                        e.answered(true, t)
                    });
                let mut audit = audit;
                audit.at = st.now();
                st.spend_journaled(
                    &row,
                    &driver,
                    Spend {
                        entry,
                        usage,
                        page: None,
                        trace,
                        audit,
                    },
                )
            })
            .await;
        match spent {
            Ok(spent) => Answer::written(out.settled).charged(spent.credits_milli),
            // The outcome is known and its row could not be written: the
            // step run again replays the library's inner calls from their
            // rows and makes the same call, writing nothing twice.
            Err(e) => Answer::abandoned(host_error(&e)),
        }
    }

    fn finish(self: Box<Self>, _end: StepEnd) -> StepParts {
        StepParts::default()
    }
}

/// The outcome of a call of `dotted` (`<pack>.<op>`) made once its step's
/// library calls used all of their `budget_ms` of CPU ([`StepCompute`]):
/// as a library that runs out of CPU ends, `provider_error`, and nothing
/// ran or was written.
fn step_spent(dotted: &str, budget_ms: u64) -> clax_pack_run::LibraryOutcome {
    clax_pack_run::LibraryOutcome {
        settled: Err(HostError::new(
            clax_pack_run::CODE_PROVIDER_ERROR,
            format!(
                "{dotted} was not run: this step's library calls used all of their {budget_ms} ms of CPU (the script's own CPU limit, which they share)"
            ),
        )),
        end: LibraryEnd::OutOfCompute(clax_bot_sandbox::ErrorKind::CpuLimit),
        logs: Vec::new(),
        calls: Vec::new(),
        usage: clax_pack_run::LibraryUsage::default(),
        landed: false,
    }
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;

    fn pin() -> PackPin {
        PackPin {
            artifact: "a1".into(),
            name: "t".into(),
            hash: format!("sha256:{}", "0".repeat(64)),
            version: 3,
            data: 2,
        }
    }

    /// The files of a pack `t` with one library operation, `n`, whose
    /// body is `body`.
    fn files(body: &str) -> BTreeMap<String, String> {
        BTreeMap::from([
            (
                "pack.json".to_string(),
                r#"{"clax_pack": "1.0", "needs": {"db": {"read": ["cards"], "write": []}}}"#
                    .to_string(),
            ),
            (
                "surface.d.ts".to_string(),
                "/** Tests. */\ndeclare const t: {\n  /** A count. @read */\n  n(): Promise<Int>;\n};\n"
                    .to_string(),
            ),
            (
                "lib.js".to_string(),
                format!("export async function n() {{\n{body}\n}}\n"),
            ),
        ])
    }

    #[test]
    fn a_pin_is_kept_in_its_binding_s_scope() {
        let pin = pin();
        assert_eq!(PackPin::of(&pin.scope()), Some(pin.clone()));
        let b = pack_binding(&pin, vec!["t.n".into()]);
        assert_eq!(
            (b.surface(), b.hash(), b.registration(), b.scope()),
            ("t", Some(pin.hash.as_str()), None, &pin.scope())
        );
        assert_eq!(b.operations(), Some(&["t.n".to_string()][..]));
        // A scope without a whole pin is no pack's.
        assert_eq!(PackPin::of(&json!({"artifact": "a1"})), None);
        assert_eq!(PackPin::of(&json!({"pack": {"name": "t"}})), None);
    }

    #[test]
    fn kept_files_read_as_the_pack_they_were() {
        let pack = pack_of("t", &files("return 1;")).unwrap();
        assert_eq!(pack.name, "t");
        assert_eq!(pack.library_functions(), [("n", "n")]);
        assert!(pack.surface.operation("t.n").is_some());
        // Files that no longer read as a pack serve no provider.
        let mut broken = files("return 1;");
        broken.insert("lib.js".into(), "export async function m() {}\n".into());
        let why = pack_of("t", &broken).unwrap_err();
        assert!(why.contains("do not read as a pack"), "{why}");
    }

    fn pin_of(name: &str) -> PackPin {
        PackPin {
            name: name.into(),
            hash: format!("sha256:{name}"),
            ..pin()
        }
    }

    /// A tree of one pack, `name`, with [`files`]' library.
    fn tree_of(name: &str) -> PackTree {
        let mut f = files("return 1;");
        f.insert(
            "surface.d.ts".into(),
            format!("/** Tests. */\ndeclare const {name}: {{\n  /** A count. @read */\n  n(): Promise<Int>;\n}};\n"),
        );
        PackTree {
            packs: vec![pack_of(name, &f).unwrap()],
            pins: BTreeMap::from([(name.to_string(), pin_of(name))]),
        }
    }

    /// A tree whose pack was not noted when the step's service started is
    /// refused `unavailable`, retryable, never handed the running service,
    /// which holds no library of it; a noted tree is handed it.
    #[test]
    fn a_tree_noted_after_the_service_started_is_unavailable() {
        let sandbox = clax_bot_js::QuickJs::new(Vec::<String>::new());
        let services = StepServices::default();
        let (t, u) = (tree_of("t"), tree_of("u"));
        services
            .service("a1", &t, &sandbox, LibraryLimits::default())
            .unwrap();
        services
            .service("a1", &t, &sandbox, LibraryLimits::default())
            .unwrap();
        let Err(e) = services.service("a1", &u, &sandbox, LibraryLimits::default()) else {
            panic!("the late tree was handed the running service");
        };
        assert_eq!(e.code, "unavailable");
        assert!(e.retryable, "{e:?}");
        assert!(e.message.contains("the pack u"), "{}", e.message);
    }

    /// The guard of `d` below `t`, depending on `e`, over versions in
    /// which `unwritable` may not write and no version carries `uncarried`
    /// at its hash: the refusal of a write, of a read, and the lookups
    /// each made.
    fn guarded(unwritable: &[&str], uncarried: &[&str]) -> (Option<String>, Option<String>, usize) {
        let guard = PackGuard {
            writers: vec![pin_of("d"), pin_of("t")],
            callees: vec![pin_of("e")],
        };
        let lookups = std::cell::Cell::new(0);
        let look = |write: bool| {
            guard
                .refusal(
                    write,
                    &mut |name, _, _| {
                        lookups.set(lookups.get() + 1);
                        Ok(unwritable
                            .contains(&name)
                            .then(|| format!("{name} may not write")))
                    },
                    &mut |name, _| {
                        lookups.set(lookups.get() + 1);
                        Ok(!uncarried.contains(&name))
                    },
                )
                .unwrap()
        };
        let (w, r) = (look(true), look(false));
        (w, r, lookups.get())
    }

    #[test]
    fn a_dependency_s_write_is_held_to_every_pin_above_it_and_its_callees() {
        // Nothing held: a write looks up each writer and each callee, a
        // read its own hash and each callee.
        assert_eq!(guarded(&[], &[]), (None, None, 5));
        // The caller above may not write: the dependency's write is
        // refused; its read is not.
        let (w, r, _) = guarded(&["t"], &[]);
        assert_eq!((w.as_deref(), r), (Some("t may not write"), None));
        // A pack it depends on at a hash no version carries: neither goes
        // on (8.10).
        let (w, r, _) = guarded(&[], &["e"]);
        assert!(w.unwrap().contains("depends on the pack e"));
        assert!(r.unwrap().contains("depends on the pack e"));
        // Its own hash carried by no version: a read is refused.
        let (_, r, _) = guarded(&[], &["d"]);
        assert!(r.unwrap().contains("carries the pack d at the hash"));
        // A pack that depends on nothing makes one lookup.
        let alone = PackGuard::of(&pin());
        let mut lookups = 0;
        let refusal = alone
            .refusal(false, &mut |_, _, _| Ok(None), &mut |_, _| {
                lookups += 1;
                Ok(true)
            })
            .unwrap();
        assert_eq!((refusal, lookups), (None, 1));
    }
}
