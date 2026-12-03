//! The contract between ClaxBot and a code-mode sandbox.
//!
//! A [`Sandbox`] runs one [`Script`] under [`Limits`], and the script's only
//! way out is the [`Host`]: the script sees one global, `clax`, whose
//! methods are generated from a list of dotted operation names
//! (`files.read` becomes `clax.files.read`; [`validate_ops`] says which
//! lists are allowed). The list is the script's own when it carries one
//! ([`Script::ops`]), else the one the sandbox was built with. Each method
//! returns a Promise that settles with the result of [`Host::call`] for
//! that operation. Everything the run did comes back as a
//! [`ScriptOutcome`]; a [`CancelToken`] stops it.
//!
//! Every run has a `clax` of its own: nothing one script did to its
//! `clax`, its globals or its operations is seen by a later script on the
//! same sandbox, whatever way the earlier one ended.
//!
//! The observable behaviour every implementation shares (the QuickJS
//! sandbox natively, a Worker Loader isolate on the hosted Worker) is
//! pinned by [`conformance`], whose cases any implementation is run
//! against, and much of it is the shared JavaScript of [`PRELUDE`].
//!
//! # What a script is
//!
//! [`Script::code`] is the body of an async function: it may `await`, and
//! the value it `return`s is the outcome's [`ScriptOutcome::value`],
//! serialised as `JSON.stringify` does (`undefined`, a function or a
//! symbol give no value). The code must parse as such a body on its own
//! ([`check_body`], which every sandbox runs first), so no text can close
//! the function and run beside it; it is then compiled as [`wrap`] writes
//! it, and line `N` of the code is line `N` in every error message (the
//! wrapper's own first line is subtracted). Before any of it runs, code generation from strings is turned
//! off: `eval`, `Function` and the async and generator function
//! constructors throw `EvalError`, as they do in a Worker. No stack hands
//! the script a function: `Error.prepareStackTrace` is fixed at
//! `undefined` (non-writable, non-configurable), so an error's `stack` is
//! always a string, never the engine's call-site objects, whose
//! `getFunction` would give the sandbox's own functions. There is no
//! `fetch`, no timer and no module loading: code that uses `import()` or
//! `import.meta` fails [`check_body`].
//!
//! Once the async body settles (returns or throws), the script is over:
//! queued jobs no longer run, host calls it made and did not await never
//! reach the host (their records say [`CODE_SCRIPT_FINISHED`]), and any
//! later call rejects with a host error of that code.
//!
//! # Host calls
//!
//! A call `clax.<op>(a, b, …)` sends `op` and the JSON array of its
//! arguments (`[a, b, …]`, serialised by the `JSON.stringify` the prelude
//! captured, so `undefined` becomes `null`) to [`Host::call`]. Arguments
//! whose JSON is not an array, does not parse back (deeper than 128
//! levels, say), or is over [`Limits::max_call_args_bytes`] are refused:
//! the call rejects with a `TypeError`, never reaches the host, and its
//! record says [`CODE_INVALID_ARGS`]. Calls reach the host one at a time,
//! in the order the script made them, and each settles its Promise:
//! resolved with the returned value, or rejected with an `Error` whose
//! `name` is `"HostError"`, whose `code` is [`HostError::code`], whose
//! `message` is [`HostError::message`] and whose `retryable` is
//! [`HostError::retryable`] (always a boolean). The script may catch it; a host
//! error it does not catch ends the run with [`ErrorKind::HostError`] and its
//! code in [`ScriptError::code`] (only the sandbox's own host errors count,
//! known by identity: a value made to look like one is a thrown value like
//! any other, and ends the run with [`ErrorKind::Thrown`] and no code).
//!
//! A script's `clax` has no `clax.error`: only a library's has it (the
//! library service's, "Each pack's own `clax`" below).
//!
//! What an operation did to which target (for Toolpath) is the host's to
//! record: the host knows each operation's meaning, the sandbox only its
//! name and arguments.
//!
//! # Long-lived state
//!
//! A script with [`Script::kept`] is given a snapshot of a long-lived
//! state: a JSON object whose members are the state's *parts*. It has the
//! global `kept`; a script without a snapshot has no global `kept` at all.
//! The snapshot is handed over as the JSON text of an object from each
//! part's name to the part's own JSON text, a string
//! (`{"seen":"[1,2]"}`; [`Script::kept`]); a part is parsed only when the
//! script first reads it, so a script that reads one small part of a large
//! state starts and runs whatever the rest weighs, and one that reads more
//! than its memory holds ends with [`ErrorKind::MemoryLimit`].
//!
//! **The snapshot.** `kept` is an object with no prototype holding each
//! part as an own, enumerable, non-configurable member, read through
//! `kept` (any name [`kept_part_ok`] passes,
//! `__proto__`, `constructor` and `toString` among them), and `update`, a
//! method that is neither enumerable nor writable. It and every array and
//! object inside it are read-only in sloppy-mode code (the mode a script's
//! code runs in) as in strict: each is reached only through a `Proxy`
//! whose traps throw a `TypeError` for an assignment to it, for a `delete`
//! of a member it has, and for a definition or a change of prototype that
//! freezing refuses; it reports itself frozen. An assignment to an object
//! that merely inherits from one (`Object.create(kept.x).q = 1`) goes as it
//! would past a frozen object: it defines `q` on that object, unless `q`
//! is a member of `kept.x`. Each is wrapped the first time the script
//! reaches it, so a script pays for the parts it reads, and keeps its
//! wrapper (`kept.x.y === kept.x.y`). Naming the parts (`Object.keys`,
//! `in`) parses none of them, nor does reading a part's property
//! descriptor, which does not carry the part (its `value` is `undefined`;
//! QuickJS reports it as a data member, so the rest of it is each
//! engine's), so
//! a copy made by descriptors (`Object.getOwnPropertyDescriptors(kept)`)
//! holds no part. Reading a part (`kept.x`) parses that part. A nested array or object keeps its
//! usual prototype. A script that wants a part to change copies it with
//! `JSON.parse(JSON.stringify(kept.x))` (`structuredClone` is not on every
//! engine, and refuses a `Proxy` on the others). Assigning
//! to the global `kept` (`kept = …`, `globalThis.kept = …`) throws a
//! `TypeError` too: it is a non-configurable accessor whose setter throws.
//! `delete kept`, of the binding itself, is the one write that cannot
//! throw: sloppy-mode `delete` of a non-configurable global answers
//! `false` (and strict-mode code cannot write it). The snapshot never
//! changes while the script runs.
//!
//! **`kept.update(parts, fn)`** returns a Promise. `parts` is one name, or
//! an array of one or more names, each once; each a name
//! [`kept_part_ok`] passes. `update` reads the parts with one host call,
//! calls `fn` with their values (for one name, its value, `undefined` for
//! a part that does not exist; for an array, an array of the values in
//! order), encodes what `fn` returned, and commits it with a second host
//! call pinned to the versions read. A commit that answers `conflict`
//! makes it begin again with a new read, so `fn` may be called several
//! times. It resolves with what it committed, as deep-frozen plain data:
//! the one value (`undefined` for a deleted part), or a frozen array of
//! them. The snapshot does not change.
//!
//! It never throws: every refusal rejects its Promise, and nothing is
//! committed.
//!
//! - With a `TypeError`, before any call: `parts` neither a string nor an
//!   array; an empty array; a name that is not a string, that
//!   [`kept_part_ok`] refuses (`update` and `then` among them), or that is
//!   named twice; `fn` not a function. After the read: `fn` returned a
//!   promise or another thenable (an object or function whose `then` is a
//!   function); for an array of names, `fn` returned no array, or an
//!   array of another length.
//! - With what `fn` threw, when it throws.
//! - With one of the sandbox's own host errors (known by identity, so an
//!   uncaught one ends the run with [`ErrorKind::HostError`] and its code
//!   in [`ScriptError::code`]), `retryable` false:
//!   - `invalid`, when a new value cannot be kept, its message naming the
//!     path (the part's name, then `.member` or `["member"]` and `[index]`)
//!     and why: a function, a symbol, a bigint, `undefined` in an array, a
//!     number JSON cannot hold (`NaN`, `Infinity`), a string or a member
//!     name with a lone surrogate, an object that contains itself (a
//!     cycle), an array or object nested deeper than [`MAX_KEPT_DEPTH`]
//!     levels, an object whose prototype is neither `Object.prototype` nor
//!     `null` (a `Date`, `Map`, `Set`, `RegExp`, error or class instance),
//!     an array whose prototype is not `Array.prototype` or that has
//!     members besides its elements, a member keyed by a symbol, a member
//!     named `$clax` at any depth, or a part whose JSON is over
//!     [`MAX_KEPT_PART_BYTES`] bytes. A member whose value is `undefined`
//!     is left out, as `JSON.stringify` leaves it out; `undefined` as a
//!     part's new value deletes the part. Also `invalid` when a host call's
//!     arguments are over [`Limits::max_call_args_bytes`] (so the new
//!     values of one commit, together, are bounded by one call's
//!     arguments): that call is made, counted and refused as any such call
//!     is (its record says [`CODE_INVALID_ARGS`]), and the update rejects
//!     with `invalid` and the refusal's message;
//!   - `conflict`, when the script's remaining host calls cannot cover
//!     another try: before each try, if fewer than two calls are left
//!     under [`Limits::max_calls`] (counting every call the script has
//!     made and the calls other updates under way have yet to make), the
//!     update rejects instead of making a call, as it does before a call
//!     when the script's own calls have used up the rest, so it never
//!     makes the call past the limit, which would end the script. There
//!     is no other count of tries;
//!   - whatever host error a read or a commit rejects with, but
//!     `conflict` from a commit (which begins a new try): the host's
//!     `invalid`, `forbidden`, `quota_exceeded`, `resource_exhausted`, …;
//!   - `internal`, when the host answers a read or a commit in a shape
//!     other than the one below;
//!   - `script_finished`, as for any call, when the script has ended.
//!
//! **The two host calls** are [`KEPT_READ`] and [`KEPT_COMMIT`]. They
//! reach [`Host::call`] (through [`Host::ask`]) and are recorded as any
//! call is, but no `clax` has them: only `update` can make them, through
//! the native call the prelude captured, and a list of operations that
//! names either is refused ([`Script::ops_or`]). Each counts against
//! [`Limits::max_calls`]: an update that commits at once is two calls.
//! Their arguments, as the JSON array the host gets:
//!
//! - `kept.read`: `[parts]`, where `parts` is the array of the names, in
//!   the order `update` was given them. The host answers an array of one
//!   object for each name, in the same order: `{"part": <name>,
//!   "version": <number>, "value": <JSON>}` for a part that exists, and
//!   `{"part": <name>, "version": null}` (no `value`) for one that does
//!   not. A version is any safe integer the host chooses (an integer of at
//!   most 2^53 - 1 in magnitude, which a JavaScript number holds exactly);
//!   the sandbox only hands it back. Any other version is an answer of
//!   another shape (`internal`).
//! - `kept.commit`: `[parts, versions, values, deletes]`, four arrays of
//!   the same length, index `i` of each about `parts[i]`: `versions[i]` is
//!   the version the read answered (`null` for a part that did not
//!   exist: the commit must find it still absent); `deletes[i]` is `true`
//!   to delete the part and `false` to set it; `values[i]` is the new
//!   value, any JSON value, `null` among them (so `null` with
//!   `deletes[i]` false sets the part to `null`), and is `null` when
//!   `deletes[i]` is true. The host writes every part or none, each pinned
//!   to its version, and answers an array of the new versions in order (a
//!   safe integer, or `null` for a deleted part); or it rejects with the code
//!   `conflict` when a part's version is no longer the one given (the
//!   update tries again), or with another code (the update rejects with
//!   it).
//!
//! The sandbox checks nothing of a commit against the store: how many
//! parts one commit may name, and the versions, are the host's to check.
//!
//! # Parking
//!
//! A sandbox asks the host each call through [`Host::ask`], whose
//! [`HostReply`] is either the call's answer or [`HostReply::Waiting`]:
//! the answer is not in yet. On `Waiting` the run ends at once, at that
//! call, with [`ErrorKind::Parked`]. The call's Promise is never settled,
//! so none of the script's `catch` or `finally` blocks and no later job
//! runs. The outcome carries what the run did, as a cancelled one does:
//! its logs, its calls (the waiting call last, recorded with `ok: false`
//! and the code [`CODE_WAITING`]), [`ScriptOutcome::cpu_us`] and its wall
//! time. Only the host's reply makes a park: a script cannot, whether by
//! awaiting a promise that never settles, throwing an error made to look
//! like one, or returning an object that does.
//!
//! Calls reach the host one at a time in the order the script made them,
//! so a waiting call holds back every call made after it, awaited or not:
//! none of them reaches the host. A run waits on one call at a time. A run
//! is resumed by running its script again (the host answering the calls it
//! answered before), not by the sandbox.
//!
//! # Logs
//!
//! `console.log(…)` writes one line: its arguments joined by a space, each
//! a string as it is and anything else as `JSON.stringify` writes it (or
//! `String(x)` where that gives nothing, as for `undefined`), with lone
//! surrogates replaced by U+FFFD. Lines are kept whole while their bytes
//! add up to at most [`Limits::max_log_bytes`]; the first line that does
//! not fit is replaced by [`LOGS_TRUNCATED`] and every later line is
//! dropped. Running out of log room is not an error.
//!
//! # Limits
//!
//! [`Limits::validate`] says which limits a sandbox accepts; others end the
//! run at once with [`ErrorKind::InvalidLimits`]. Exceeding the CPU,
//! memory or call limit ends the script at once with that limit's
//! [`ErrorKind`]; the script cannot catch it. The call that goes over
//! [`Limits::max_calls`] never reaches the host. A result over
//! [`Limits::max_result_bytes`] is not returned.
//!
//! # Cancellation and metering
//!
//! Cancelling the run's [`CancelToken`] ends it promptly with
//! [`ErrorKind::Cancelled`] and an outcome that still carries what the run
//! did and used (logs, calls, CPU and wall time), so it can be billed and
//! audited. Dropping the run's future stops the script too, but returns
//! nothing to bill: cancel instead.
//!
//! Billing charges the CPU the engine measured
//! ([`ScriptOutcome::cpu_us`]) and memory at the larger of
//! [`Limits::memory_bytes`] and [`ScriptOutcome::mem_peak_bytes`] for the
//! run. A sandbox that enforces the limit reports a peak at most the limit
//! (a sample, for information), so it charges the limit; one whose isolate
//! has a fixed memory limit of its own, over the configured one (the
//! Worker's 128 MiB), reports that limit as the peak, since the script
//! could hold that much. [`ScriptOutcome::busy_us`] is wall time, for
//! information.
//!
//! A sandbox bounds one run; how many runs one person (or one instance) has
//! at once is the driver's to limit, before it calls [`Sandbox::run`].
//!
//! # Library services
//!
//! A clax's pack libraries are not scripts: [`Sandbox::serve`] makes a
//! [`Service`], one sandbox (a QuickJS runtime natively, one dynamic
//! Worker on the Worker) holding every library of a [`ServiceSpec`] as an
//! ES module, `packs/<pack>/lib.js`, loaded the first time one of its
//! operations is invoked. It lives while its owner holds it (a step's
//! script execution), and answers [`Service::invoke`] calls one after
//! another; an invocation made from inside a host call of another (a
//! library calling another pack's library) is answered by the same
//! service while the first waits, and the two form a stack.
//!
//! - **One realm.** Every library of the service shares one global
//!   object. What a library keeps in its module, or anywhere else, is
//!   seen by its later calls while the service lives: a cache, never the
//!   record. The service may be started again cold between any two
//!   invocations (a stop that took it down, a new owner), so a library
//!   must answer the same whether or not it remembers earlier calls.
//! - **Each pack's own `clax`.** A module's first statement binds its
//!   `clax` ([`ServiceModule::text`]): the operations of
//!   [`ServiceModule::ops`] and `clax.error(code, message)`, which returns,
//!   and does not throw, one of the sandbox's own host errors: an `Error`
//!   whose `name` is `"HostError"`, whose `code` is `code`, whose `message`
//!   is `message` (or `code` when `message` is left out or not a string)
//!   and whose `retryable` is `false`; `code` is lowercase letters, digits
//!   and `_`, starting with a letter, at most 64 bytes, and any other makes
//!   `clax.error` throw a `TypeError`. Its calls belong to the
//!   invocation of that pack in progress, and reach the host given to
//!   that invocation, one at a time in the order made; with none in
//!   progress they reject `script_finished`. A pack's operation is never
//!   entered while one of its operations runs: such an invocation ends
//!   [`ErrorKind::Thrown`].
//! - **Each invocation's own determinism.** `Date`, `performance`, the
//!   formats of `Intl.DateTimeFormat` and `Math.random` are those of the
//!   invocation started last that is still in progress (its
//!   [`Determinism`]; the random sequence its own, from its seed).
//! - **Each invocation's own limits** on its host calls, logs, result and
//!   arguments, as a script's, and on its CPU: the time the engine runs
//!   while it is the innermost invocation in progress. Running past its
//!   CPU, its host calls or the service's memory, a watchdog stopping it,
//!   or its cancel token, takes the whole service down: every invocation
//!   in progress ends with that error, and the next invocation starts the
//!   service again, cold ([`Service::starts`]). A thrown error, a result
//!   refused or a body that never settles ends that invocation alone.
//! - **Metering.** An invocation's outcome carries the CPU and busy time
//!   it was charged with, as a script's; its memory peak is the
//!   service's.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};

pub mod conformance;
pub mod service_conformance;

/// `Send + Sync` natively, where a run is a `Send` future driven on any
/// thread; nothing on wasm32, where the Worker has one thread and its
/// JavaScript values are not `Send`.
#[cfg(not(target_arch = "wasm32"))]
pub trait MaybeSendSync: Send + Sync {}
#[cfg(not(target_arch = "wasm32"))]
impl<T: Send + Sync + ?Sized> MaybeSendSync for T {}
/// `Send + Sync` natively; nothing on wasm32 (see the native definition).
#[cfg(target_arch = "wasm32")]
pub trait MaybeSendSync {}
#[cfg(target_arch = "wasm32")]
impl<T: ?Sized> MaybeSendSync for T {}

/// One script: a title (used as its file name in stack traces), the
/// body of the async function it runs as, and, when given, what makes its
/// run repeatable and the operations its `clax` has.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Script {
    pub title: String,
    pub code: String,
    #[serde(default)]
    pub determinism: Option<Determinism>,
    /// The dotted names of the operations this script's `clax` has, in
    /// place of the sandbox's own (those it was built with); `None` for
    /// the sandbox's own. A sandbox checks the list with [`validate_ops`]
    /// before any of the script runs, and a list it refuses ends the run
    /// with [`ErrorKind::InvalidOps`] ([`Script::ops_or`]). Left out of
    /// the JSON when `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ops: Option<Vec<String>>,
    /// The snapshot of the long-lived state this script was given, as the
    /// JSON text of an object from each part's name to that part's value,
    /// as it was last committed, written as JSON text in a string:
    /// `{"seen": "[1,2]", "owner": "{\"id\":\"a\"}"}` gives the parts
    /// `seen`, `[1, 2]`, and `owner`, `{"id": "a"}`. A part's text is
    /// parsed only when the script first reads that part, so a large
    /// state costs a script only what it reads. With it the script has the global `kept`
    /// and its sandbox takes the host calls [`KEPT_READ`] and
    /// [`KEPT_COMMIT`] (the crate docs, "Long-lived state"); without it
    /// the script has no `kept`. A snapshot that is not the JSON text of an
    /// object, or one with a member whose name [`kept_part_ok`] refuses or
    /// whose value is not a string of JSON text, ends the run with [`ErrorKind::InvalidOps`] ([`Script::ops_or`]).
    /// Left out of the JSON when `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kept: Option<String>,
    /// Whether this script's host calls may start a library service
    /// ([`Sandbox::serve`]): a script of a run that binds a clax's packs,
    /// whose first library call starts the clax's one service. A sandbox
    /// that bounds the isolates it has in flight at once (the Worker's)
    /// reserves room for the script and that service before the script
    /// starts; one that bounds none ignores it. Left out of the JSON when
    /// false.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub serves: bool,
    /// Whether this script's host calls may publish a version (its
    /// `clax` has `draft.publish`), whose packs' cases the publish runs
    /// inside that host call, one library service at a time. A sandbox
    /// that bounds the isolates it has in flight reserves room for one
    /// case beside the script and its service; one that bounds none
    /// ignores it. Left out of the JSON when false.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub publishes: bool,
    /// The person the script runs for, by their person key: whose share
    /// of a bounded sandbox's isolates it draws on. `None`: no one's,
    /// drawing on one share kept for every such load. Left out of the
    /// JSON when `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub person: Option<String>,
}

/// What a script's clock and random numbers are, so a script run again
/// (a step resumed after a crash) sees what it saw before: `Date.now()`
/// and `new Date()` with no arguments give `now_ms` (milliseconds since
/// the epoch) throughout the run, and `Math.random()` is the sequence of
/// [`seeded_random`] from `seed`. There is no other clock: `performance`
/// is a frozen object of `timeOrigin`, `now_ms`, and `now()`, always 0
/// (nothing else of the engine's `performance`), an `Intl.DateTimeFormat`
/// given no date formats `now_ms`, and the Worker's `crypto` (random bytes
/// no seed makes) is `undefined`, as QuickJS has none.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Determinism {
    pub now_ms: i64,
    pub seed: u32,
}

impl Script {
    pub fn new(title: impl Into<String>, code: impl Into<String>) -> Self {
        Script {
            title: title.into(),
            code: code.into(),
            determinism: None,
            ops: None,
            kept: None,
            serves: false,
            publishes: false,
            person: None,
        }
    }

    /// The same script, its host calls able to start a library service
    /// ([`Script::serves`]).
    #[must_use]
    pub fn with_service(self) -> Self {
        Script {
            serves: true,
            ..self
        }
    }

    /// The same script, its host calls able to publish a version
    /// ([`Script::publishes`]).
    #[must_use]
    pub fn with_publish(self) -> Self {
        Script {
            publishes: true,
            ..self
        }
    }

    /// The same script, run for `person` ([`Script::person`]).
    #[must_use]
    pub fn for_person(self, person: impl Into<String>) -> Self {
        Script {
            person: Some(person.into()),
            ..self
        }
    }

    /// The same script, its `clax` made of `ops` (dotted names) instead
    /// of the sandbox's own operations ([`Script::ops`]).
    #[must_use]
    pub fn with_ops<I, S>(self, ops: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Script {
            ops: Some(ops.into_iter().map(Into::into).collect()),
            ..self
        }
    }

    /// The same script, given `snapshot`, the JSON text of a snapshot of a
    /// long-lived state ([`Script::kept`]).
    #[must_use]
    pub fn with_kept(self, snapshot: impl Into<String>) -> Self {
        Script {
            kept: Some(snapshot.into()),
            ..self
        }
    }

    /// The host calls this script's sandbox takes beside its `clax`
    /// operations: [`KEPT_READ`] and [`KEPT_COMMIT`] for a script with
    /// [`Script::kept`], made only by `kept.update`; none otherwise. A
    /// sandbox adds them to the operations it accepts calls of, never to
    /// the list it builds `clax` from.
    #[must_use]
    pub fn host_ops(&self) -> &'static [&'static str] {
        if self.kept.is_some() {
            &[KEPT_READ, KEPT_COMMIT]
        } else {
            &[]
        }
    }

    /// The operations this script's `clax` has on a sandbox whose own are
    /// `own` (already checked, when the sandbox was built): the script's
    /// own list once [`validate_ops`] passes it, else `own`.
    ///
    /// # Errors
    /// The [`ErrorKind::InvalidOps`] error the run ends with, nothing of
    /// it run, when the script's own list fails [`validate_ops`]; when the
    /// list names [`KEPT_READ`] or
    /// [`KEPT_COMMIT`], which no `clax` has; or when the script's
    /// [`Script::kept`] is not a usable snapshot.
    pub fn ops_or<'a>(&'a self, own: &'a [String]) -> Result<&'a [String], ScriptError> {
        let ops = match &self.ops {
            None => own,
            Some(ops) => match validate_ops(ops) {
                Ok(()) => ops,
                Err(e) => {
                    return Err(ScriptError::new(
                        ErrorKind::InvalidOps,
                        format!("the script's operations are not usable: {e}"),
                    ));
                }
            },
        };
        if let Some(op) = ops.iter().find(|op| *op == KEPT_READ || *op == KEPT_COMMIT) {
            return Err(ScriptError::new(
                ErrorKind::InvalidOps,
                format!(
                    "the script's operations are not usable: {op} is reached only through kept.update"
                ),
            ));
        }
        if let Some(snapshot) = &self.kept {
            check_snapshot(snapshot).map_err(|e| {
                ScriptError::new(
                    ErrorKind::InvalidOps,
                    format!("the script's snapshot is not usable: {e}"),
                )
            })?;
        }
        Ok(ops)
    }

    /// The same script, its clock frozen at `now_ms` and its random
    /// numbers seeded from `seed` ([`Determinism`]).
    #[must_use]
    pub fn with_determinism(self, now_ms: i64, seed: u32) -> Self {
        Script {
            determinism: Some(Determinism { now_ms, seed }),
            ..self
        }
    }
}

/// The host call `kept.update` reads parts with (the crate docs,
/// "Long-lived state").
pub const KEPT_READ: &str = "kept.read";
/// The host call `kept.update` commits parts with (the crate docs,
/// "Long-lived state").
pub const KEPT_COMMIT: &str = "kept.commit";
/// The most bytes of JSON (UTF-8) one part's new value may take when
/// `kept.update` commits it: 64 KiB.
pub const MAX_KEPT_PART_BYTES: usize = 64 << 10;
/// The deepest a part's new value may nest arrays and objects when
/// `kept.update` commits it, the part's own value being level 1.
pub const MAX_KEPT_DEPTH: usize = 64;
/// The most bytes one segment of the store's grammar, and so one part's
/// name, may take.
pub const MAX_KEPT_PART_NAME_BYTES: usize = 200;

/// Whether `name` may name a part of a long-lived state: one segment of
/// the store's grammar (1 to [`MAX_KEPT_PART_NAME_BYTES`] bytes of ASCII
/// letters, digits and `_ - . ~ : @ +`, not `.` or `..`, as the segments
/// of `clax_core::db`'s paths are), and neither `update`, the method's
/// name, nor `then`, which would make `kept` a thenable.
#[must_use]
pub fn kept_part_ok(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_KEPT_PART_NAME_BYTES
        && name != "."
        && name != ".."
        && name != "update"
        && name != "then"
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-.~:@+".contains(&b))
}

/// Why `snapshot` is not usable as [`Script::kept`], if it is not: it must
/// be the JSON text of an object, each member named as [`kept_part_ok`]
/// says and each a string holding one JSON value's text.
fn check_snapshot(snapshot: &str) -> Result<(), String> {
    let parts: serde_json::Map<String, Value> = serde_json::from_str(snapshot)
        .map_err(|e| format!("it is not the JSON text of an object: {e}"))?;
    for (name, text) in &parts {
        if !kept_part_ok(name) {
            return Err(format!("{} is not a part's name", shown(name)));
        }
        let Value::String(text) = text else {
            return Err(format!(
                "the part {} is not given as JSON text",
                shown(name)
            ));
        };
        if let Err(e) = serde_json::from_str::<serde::de::IgnoredAny>(text) {
            return Err(format!("the part {} is not JSON text: {e}", shown(name)));
        }
    }
    Ok(())
}

/// The first `n` numbers `Math.random()` gives a script seeded with `seed`
/// (mulberry32, as the prelude computes it), for implementations' tests.
#[must_use]
pub fn seeded_random(seed: u32, n: usize) -> Vec<f64> {
    let mut state = seed;
    (0..n)
        .map(|_| {
            state = state.wrapping_add(0x6D2B_79F5);
            let mut t = state;
            t = (t ^ (t >> 15)).wrapping_mul(t | 1);
            t ^= t.wrapping_add((t ^ (t >> 7)).wrapping_mul(t | 61));
            f64::from(t ^ (t >> 14)) / 4_294_967_296.0
        })
        .collect()
}

/// What one script may use. Every limit ends the script when exceeded.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Limits {
    /// CPU time the script's own execution may take, in milliseconds
    /// (measured with the thread's CPU clock where there is one, else wall
    /// time while the script runs; time waiting on the host never counts).
    pub cpu_ms: u64,
    /// Memory the script's JavaScript heap may hold, in bytes.
    pub memory_bytes: u64,
    /// Host calls the script may make.
    pub max_calls: u32,
    /// Bytes of `console.log` output kept (see the crate docs, "Logs").
    pub max_log_bytes: u64,
    /// Bytes the JSON of the returned value may take.
    pub max_result_bytes: u64,
    /// Bytes the JSON of one host call's arguments may take.
    pub max_call_args_bytes: u64,
}

/// The least [`Limits::memory_bytes`] a sandbox accepts: below it an
/// engine cannot set up the script's context.
pub const MIN_MEMORY_BYTES: u64 = 1 << 20;
/// The most [`Limits::cpu_ms`] a sandbox accepts (an hour).
pub const MAX_CPU_MS: u64 = 3_600_000;
/// The least each byte limit on logs, results and arguments may be.
pub const MIN_IO_BYTES: u64 = 64;

impl Default for Limits {
    /// CPU 2 s, memory 64 MiB, 200 host calls, logs 32 KiB, result 64 KiB,
    /// arguments 256 KiB a call.
    fn default() -> Self {
        Limits {
            cpu_ms: 2_000,
            memory_bytes: 64 << 20,
            max_calls: 200,
            max_log_bytes: 32 << 10,
            max_result_bytes: 64 << 10,
            max_call_args_bytes: 256 << 10,
        }
    }
}

impl Limits {
    /// Whether a sandbox can run under these limits: CPU from 1 ms to
    /// [`MAX_CPU_MS`], memory at least [`MIN_MEMORY_BYTES`], at least one
    /// host call, and at least [`MIN_IO_BYTES`] for logs, the result and
    /// each call's arguments. No limit means "unlimited": a zero is
    /// refused, not read as no limit.
    pub fn validate(&self) -> Result<(), String> {
        let mut problems = Vec::new();
        if self.cpu_ms == 0 || self.cpu_ms > MAX_CPU_MS {
            problems.push(format!(
                "cpu_ms is {}; it must be 1 to {MAX_CPU_MS}",
                self.cpu_ms
            ));
        }
        if self.memory_bytes < MIN_MEMORY_BYTES {
            problems.push(format!(
                "memory_bytes is {}; it must be at least {MIN_MEMORY_BYTES}",
                self.memory_bytes
            ));
        }
        if self.max_calls == 0 {
            problems.push("max_calls is 0; it must be at least 1".to_string());
        }
        for (name, value) in [
            ("max_log_bytes", self.max_log_bytes),
            ("max_result_bytes", self.max_result_bytes),
            ("max_call_args_bytes", self.max_call_args_bytes),
        ] {
            if value < MIN_IO_BYTES {
                problems.push(format!(
                    "{name} is {value}; it must be at least {MIN_IO_BYTES}"
                ));
            }
        }
        if problems.is_empty() {
            Ok(())
        } else {
            Err(problems.join("; "))
        }
    }
}

/// The most operations one list may name ([`validate_ops`]).
pub const MAX_OPS: usize = 4096;
/// The most bytes one operation's dotted name may take.
pub const MAX_OP_BYTES: usize = 4096;
/// The most bytes the names of one list may take together.
pub const MAX_OPS_BYTES: usize = 256 << 10;

/// The segments no operation name may have: the names every object has
/// already (`__proto__`, `constructor`, `prototype`); `then`, which
/// would make the namespace that holds it a thenable that `await` calls;
/// `toJSON`, which `JSON.stringify` calls when a script logs or returns
/// a namespace; and the other methods of `Object.prototype`, which
/// JavaScript calls by itself (`toString` and `valueOf` when a namespace
/// is made a string). A namespace has no prototype, so an operation of
/// such a name would be called by a script that never wrote the call.
/// The same list as `clax_surface::RESERVED_CALLABLE`, which a test of
/// `clax-bot` holds; the prelude (`src/prelude.js`) refuses each too.
pub const RESERVED_SEGMENTS: &[&str] = &[
    "__proto__",
    "constructor",
    "prototype",
    "then",
    "toJSON",
    "toString",
    "toLocaleString",
    "valueOf",
    "hasOwnProperty",
    "isPrototypeOf",
    "propertyIsEnumerable",
    "__defineGetter__",
    "__defineSetter__",
    "__lookupGetter__",
    "__lookupSetter__",
];

/// Why a list of operation names is not usable (the list a sandbox is
/// built with, or a script's own, [`Script::ops`]), if it is not: at most
/// [`MAX_OPS`] names, each at most [`MAX_OP_BYTES`] bytes and all of them
/// at most [`MAX_OPS_BYTES`] together; each name one or more segments
/// joined by `.`, each segment an identifier (`[A-Za-z_$][A-Za-z0-9_$]*`,
/// so never empty) other than the [`RESERVED_SEGMENTS`]; no name listed
/// twice, and none also the namespace of another (`files` beside
/// `files.read`). An empty list is usable: its `clax` has nothing. The
/// check takes time in the order of `n log n` for `n` names.
pub fn validate_ops<S: AsRef<str>>(ops: &[S]) -> Result<(), String> {
    use std::ops::Bound;
    if ops.len() > MAX_OPS {
        return Err(format!(
            "{} operations are listed; at most {MAX_OPS} may be",
            ops.len()
        ));
    }
    let mut seen = std::collections::BTreeSet::new();
    let mut bytes = 0usize;
    for op in ops {
        let op = op.as_ref();
        if op.len() > MAX_OP_BYTES {
            return Err(format!(
                "{} is {} bytes; an operation name is at most {MAX_OP_BYTES}",
                shown(op),
                op.len()
            ));
        }
        bytes += op.len();
        if bytes > MAX_OPS_BYTES {
            return Err(format!(
                "the operation names take more than {MAX_OPS_BYTES} bytes together"
            ));
        }
        for segment in op.split('.') {
            let mut chars = segment.chars();
            let first = chars.next();
            let ident = first.is_some_and(|c| c.is_ascii_alphabetic() || c == '_' || c == '$')
                && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$');
            if !ident || RESERVED_SEGMENTS.contains(&segment) {
                return Err(format!("{} is not a usable operation name", shown(op)));
            }
        }
        if !seen.insert(op) {
            return Err(format!("{} is listed twice", shown(op)));
        }
    }
    // The names under `op.` sort together, from the first at or after it.
    for op in &seen {
        let prefix = format!("{op}.");
        let under = seen
            .range::<str, _>((Bound::Included(prefix.as_str()), Bound::Unbounded))
            .next()
            .is_some_and(|other| other.starts_with(&prefix));
        if under {
            return Err(format!(
                "{} is both an operation and a namespace",
                shown(op)
            ));
        }
    }
    Ok(())
}

/// An operation name as an error shows it: quoted and escaped, and cut
/// short past 64 characters.
fn shown(op: &str) -> String {
    const MAX: usize = 64;
    let mut cut: String = op.chars().take(MAX).collect();
    let more = cut.len() < op.len();
    cut = format!("{cut:?}");
    if more {
        cut.push('…');
    }
    cut
}

/// A host call that failed, as the script sees it: a stable machine code
/// (`not_found`, `forbidden`, …), a message for the model, and whether the
/// same call may succeed if made again (`retryable`). The script's thrown
/// error carries all three (`e.code`, `e.message`, `e.retryable`, false
/// unless the host said otherwise).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostError {
    pub code: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub retryable: bool,
}

impl HostError {
    /// A failure that making the call again would not change.
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        HostError {
            code: code.into(),
            message: message.into(),
            retryable: false,
        }
    }

    /// This failure, marked as one the same call may get past if made
    /// again.
    #[must_use]
    pub fn retryable(self) -> Self {
        HostError {
            retryable: true,
            ..self
        }
    }

    /// The JSON the prelude's `settle` takes for a failed call:
    /// `{code, message, retryable}`.
    #[must_use]
    pub fn reply_json(&self) -> String {
        serde_json::json!({
            "code": self.code,
            "message": self.message,
            "retryable": self.retryable,
        })
        .to_string()
    }
}

impl std::fmt::Display for HostError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for HostError {}

/// The code of a call the sandbox refused for its arguments.
pub const CODE_INVALID_ARGS: &str = "invalid_args";
/// The code of a call made after (or not awaited before) the script's end.
pub const CODE_SCRIPT_FINISHED: &str = "script_finished";
/// The code of the host call a cancellation interrupted.
pub const CODE_CANCELLED: &str = "cancelled";

/// Stops a run. Cheap to clone; every clone is the same token. Works on
/// every target (no runtime needed): [`CancelToken::cancelled`] is a plain
/// future woken by [`CancelToken::cancel`].
#[derive(Clone, Debug, Default)]
pub struct CancelToken(Arc<CancelState>);

#[derive(Debug, Default)]
struct CancelState {
    cancelled: AtomicBool,
    wakers: Mutex<Vec<Waker>>,
}

impl CancelToken {
    #[must_use]
    pub fn new() -> Self {
        CancelToken::default()
    }

    /// Cancels: every run given this token (or a clone) ends.
    pub fn cancel(&self) {
        if !self.0.cancelled.swap(true, Ordering::SeqCst) {
            let wakers =
                std::mem::take(&mut *self.0.wakers.lock().unwrap_or_else(|e| e.into_inner()));
            for waker in wakers {
                waker.wake();
            }
        }
    }

    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.0.cancelled.load(Ordering::SeqCst)
    }

    /// Resolves once the token is cancelled.
    #[must_use]
    pub fn cancelled(&self) -> Cancelled<'_> {
        Cancelled(self)
    }
}

/// The future of [`CancelToken::cancelled`].
#[derive(Debug)]
pub struct Cancelled<'a>(&'a CancelToken);

impl Future for Cancelled<'_> {
    type Output = ();

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        if self.0.is_cancelled() {
            return Poll::Ready(());
        }
        {
            let mut wakers = self.0.0.wakers.lock().unwrap_or_else(|e| e.into_inner());
            if !wakers.iter().any(|w| w.will_wake(cx.waker())) {
                wakers.push(cx.waker().clone());
            }
        }
        if self.0.is_cancelled() {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    }
}

/// What a script can reach: the operations behind `clax`.
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
pub trait Host: MaybeSendSync {
    /// Performs `op` (one of the dotted names of the script's `clax`: its
    /// own list, or the sandbox's) on `args`, the JSON array of the
    /// script's arguments.
    async fn call(&self, op: &str, args: Value) -> Result<Value, HostError>;

    /// What every sandbox asks for a call: [`Host::call`]'s answer, or
    /// [`HostReply::Waiting`] when the answer is not in yet, which ends
    /// the run with [`ErrorKind::Parked`] (the crate docs, "Parking"). A
    /// host that never waits leaves it as it is.
    async fn ask(&self, op: &str, args: Value) -> HostReply {
        HostReply::Answer(self.call(op, args).await)
    }
}

/// What a host answers a call ([`Host::ask`]).
#[derive(Clone, Debug, PartialEq)]
pub enum HostReply {
    /// The call's result: the script's Promise settles with it.
    Answer(Result<Value, HostError>),
    /// No answer yet: the run ends with [`ErrorKind::Parked`].
    Waiting,
}

/// The [`CallRecord::code`] of the call a run parked on.
pub const CODE_WAITING: &str = "waiting";

/// Runs scripts.
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
pub trait Sandbox: MaybeSendSync {
    /// Runs `script` to its end under `limits`, its host calls through
    /// `host`, until it ends or `cancel` is cancelled. Never panics on
    /// anything the script does: every failure is in the outcome's
    /// [`ScriptOutcome::error`].
    async fn run(
        &self,
        script: &Script,
        host: &dyn Host,
        limits: &Limits,
        cancel: &CancelToken,
    ) -> ScriptOutcome;

    /// A library service over `spec`'s modules (the crate docs, "Library
    /// services"). Nothing starts until its first invocation. A sandbox
    /// that serves no libraries answers every invocation
    /// [`ErrorKind::Unavailable`], as this default does.
    fn serve(&self, spec: ServiceSpec) -> Box<dyn Service> {
        let _ = spec;
        Box::new(NoService)
    }

    /// [`Sandbox::serve`], for a service no script's host call starts (a
    /// pack's publish-time case) run for `person`, by their person key
    /// (`None`: no one): whose share of a bounded sandbox's isolates its
    /// load draws on, as [`Script::person`]'s. A service a script's host
    /// call starts is in the script's room, and `person` is not read. A
    /// sandbox that bounds no isolates per person ignores it, as this
    /// default does.
    fn serve_for(&self, spec: ServiceSpec, person: Option<&str>) -> Box<dyn Service> {
        let _ = person;
        self.serve(spec)
    }
}

std::thread_local! {
    /// Whether the future being polled on this thread is inside [`at_once`].
    static AT_ONCE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// `future`, every load it starts in a bounded sandbox taken at once or not
/// at all: a load started outside a script's host call (a pack's
/// publish-time case, [`Sandbox::serve_for`]) whose room is not free now
/// ends [`ErrorKind::Unavailable`] instead of waiting its turn. For work
/// that holds what a waiting run could need, as a publish holds its clax's
/// content lock while its cases run. A load inside a script's host call
/// never waits anyway. Read by the sandbox through [`loads_at_once`] on a
/// load's first poll.
pub fn at_once<F: Future>(future: F) -> AtOnce<F> {
    AtOnce {
        future: Box::pin(future),
    }
}

/// Whether a load started now is inside [`at_once`].
#[must_use]
pub fn loads_at_once() -> bool {
    AT_ONCE.with(std::cell::Cell::get)
}

/// The future of [`at_once`].
pub struct AtOnce<F> {
    future: Pin<Box<F>>,
}

impl<F: Future> Future for AtOnce<F> {
    type Output = F::Output;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<F::Output> {
        let outer = AT_ONCE.with(|c| c.replace(true));
        let polled = self.future.as_mut().poll(cx);
        AT_ONCE.with(|c| c.set(outer));
        polled
    }
}

/// One pack's library in a [`ServiceSpec`]: the module
/// `packs/<pack>/lib.js` ([`ServiceModule::path`]), `source` its text
/// (`clax_pack_run` makes it from `lib.js`: the library with its export
/// syntax blanked and, after it, a default export mapping each
/// operation's name below the surface to its function), and the dotted
/// operations of its `clax` (its five `db` operations and its
/// dependencies'), beside which it has `clax.error`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServiceModule {
    pub pack: String,
    pub source: String,
    pub ops: Vec<String>,
}

impl ServiceModule {
    /// The module's path in the clax: `packs/<pack>/lib.js`.
    #[must_use]
    pub fn path(&self) -> String {
        format!("packs/{}/lib.js", self.pack)
    }

    /// The text an engine loads: [`ServiceModule::source`] with, before
    /// its first line and on it, the statement that binds the module's
    /// `clax`, `const clax = __claxPack(<pack>, <token>); `, so line `N`
    /// of the module is line `N` of `lib.js`. `token` is the engine's own
    /// for this pack in this start of the service: [`SERVICE`]'s global
    /// `__claxPack`, which no code can replace, gives a pack's `clax` only
    /// for it, and no other module's text holds it.
    #[must_use]
    pub fn text(&self, token: &str) -> String {
        format!(
            "const clax = __claxPack({}, {}); {}",
            Value::String(self.pack.clone()),
            Value::String(token.to_string()),
            self.source
        )
    }
}

/// What a library service holds: the modules of a clax's pack libraries,
/// and the limits of the service as a whole: its memory
/// ([`Limits::memory_bytes`], the most its one heap holds) and the most
/// CPU any one invocation may be given ([`Limits::cpu_ms`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServiceSpec {
    pub modules: Vec<ServiceModule>,
    pub limits: Limits,
}

impl ServiceSpec {
    /// Why the spec cannot be served, if it cannot: a pack named twice, a
    /// name that is not a pack's, or an operation list [`validate_ops`]
    /// refuses (or one naming `error`, which `clax.error` takes).
    ///
    /// # Errors
    /// What is wrong with it.
    pub fn validate(&self) -> Result<(), String> {
        self.limits.validate()?;
        let mut seen = std::collections::BTreeSet::new();
        for m in &self.modules {
            let ok = !m.pack.is_empty()
                && m.pack.bytes().all(|b| {
                    b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_'
                });
            if !ok || !seen.insert(m.pack.as_str()) {
                return Err(format!(
                    "{} is not a pack the service can hold",
                    shown(&m.pack)
                ));
            }
            validate_ops(&m.ops)?;
            if let Some(op) = m
                .ops
                .iter()
                .find(|op| op.split('.').next() == Some("error"))
            {
                return Err(format!("{op} takes the place of clax.error"));
            }
        }
        Ok(())
    }
}

/// One call of a library operation a [`Service`] answers: operation `op`
/// (its name below the surface) of `pack` on `args` (the JSON array of its
/// arguments), its clock and random numbers `determinism`'s.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Invocation {
    pub pack: String,
    pub op: String,
    pub args: Value,
    pub determinism: Determinism,
}

/// A library service: one sandbox holding a clax's pack libraries, which
/// answers their operations while it lives (the crate docs, "Library
/// services"). Dropped, it is torn down, and nothing it queued runs.
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
pub trait Service: MaybeSendSync {
    /// Runs `call` to its end under `limits` (the call's own: its CPU, its
    /// host calls, its logs, its result and each call's arguments; not its
    /// memory, which is the service's), its host calls through `host`,
    /// until it ends or `cancel` is cancelled; starting the service cold
    /// when it is not running. Made from inside a host call of another
    /// invocation of the same service, it is a dependency's call, answered
    /// by the same service while the other waits. Never panics on anything
    /// the library does: every failure is in the outcome's
    /// [`ScriptOutcome::error`].
    async fn invoke(
        &self,
        call: &Invocation,
        host: &dyn Host,
        limits: &Limits,
        cancel: &CancelToken,
    ) -> ScriptOutcome;

    /// How many times the service has been started, cold: once at its
    /// first invocation, and once more after each stop that took it down.
    fn starts(&self) -> u32;
}

/// The [`Service`] of a sandbox that serves no libraries.
struct NoService;

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl Service for NoService {
    async fn invoke(
        &self,
        _call: &Invocation,
        _host: &dyn Host,
        _limits: &Limits,
        _cancel: &CancelToken,
    ) -> ScriptOutcome {
        ScriptOutcome::failed(ErrorKind::Unavailable, "this sandbox serves no libraries")
    }

    fn starts(&self) -> u32 {
        0
    }
}

/// The JavaScript every engine runs once in a library service, before any
/// library's code: one function expression, called as
/// `service(natives, packs)` (the comment at the top of `src/service.js`
/// says what it takes and returns).
pub const SERVICE: &str = include_str!("service.js");

/// One host call the script made, in order.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CallRecord {
    pub op: String,
    /// Whether the host returned a value. False for a host error, and for
    /// a call that never reached the host.
    pub ok: bool,
    /// The [`HostError::code`] of a failed call: the host's, or the
    /// sandbox's own ([`CODE_INVALID_ARGS`], [`CODE_SCRIPT_FINISHED`],
    /// [`CODE_CANCELLED`], [`CODE_WAITING`]) for a call the host never
    /// answered.
    pub code: Option<String>,
    /// Bytes of the call's arguments as JSON.
    pub args_bytes: u64,
    /// Wall time the host took, in microseconds (0 when it was not
    /// reached).
    pub us: u64,
}

/// Why a script ended without a value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorKind {
    /// The code does not compile as an async function body.
    Syntax,
    /// The script threw (or returned a rejected promise, or awaited one
    /// that can never settle) and did not catch it.
    Thrown,
    /// [`Limits::cpu_ms`] ran out.
    CpuLimit,
    /// [`Limits::memory_bytes`] ran out.
    MemoryLimit,
    /// The script tried more than [`Limits::max_calls`] host calls.
    CallLimit,
    /// The returned value's JSON is over [`Limits::max_result_bytes`].
    ResultTooLarge,
    /// A host call failed and the script did not catch it.
    HostError,
    /// The limits fail [`Limits::validate`]; nothing ran.
    InvalidLimits,
    /// The script's own operations ([`Script::ops`]) fail
    /// [`validate_ops`], or its snapshot ([`Script::kept`]) is not usable
    /// ([`Script::ops_or`] says when); nothing ran. The host's mistake,
    /// not the script's.
    InvalidOps,
    /// The run's [`CancelToken`] was cancelled.
    Cancelled,
    /// The host answered a call [`HostReply::Waiting`]: the script was
    /// stopped at that call, neither ended nor failed (the crate docs,
    /// "Parking"). Only a host's reply makes it; nothing a script does
    /// can.
    Parked,
    /// The sandbox could not take the script (out of threads, or too many
    /// earlier runs it had to abandon still running); nothing ran.
    Unavailable,
}

/// The error a script ended with, for the model to read.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScriptError {
    pub kind: ErrorKind,
    /// What happened, with the script's line number where there is one
    /// (`… (line 3)`).
    pub message: String,
    /// The [`HostError::code`] of the host error the script did not catch
    /// ([`ErrorKind::HostError`]): one of the sandbox's own, known by
    /// identity, whether a host call rejected with it or `clax.error` made
    /// it. `None` for every other error. Left out of the JSON when `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
}

impl ScriptError {
    /// An error with no code.
    pub fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        ScriptError {
            kind,
            message: message.into(),
            code: None,
        }
    }
}

/// Everything one run did.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct ScriptOutcome {
    /// The returned value, when the script returned one and ended without
    /// an error.
    pub value: Option<Value>,
    /// Its `console.log` lines (see the crate docs, "Logs").
    pub logs: Vec<String>,
    /// The host calls it made, in order.
    pub calls: Vec<CallRecord>,
    pub error: Option<ScriptError>,
    /// CPU time the engine measured for the script's execution, in
    /// microseconds: what is billed. For a run the sandbox had to stop from
    /// outside (cancelled, or past its CPU budget without the engine
    /// noticing) it is the last figure the engine reported, and
    /// [`ScriptOutcome::busy_us`] says how long it was busy.
    pub cpu_us: u64,
    /// Wall time the engine was busy (running the script, not waiting on
    /// the host), in microseconds: what a watchdog bounds. Not billed.
    #[serde(default)]
    pub busy_us: u64,
    /// The most memory its heap (and its arguments in flight) held at the
    /// points the sandbox sampled it, in bytes, or a fixed limit of the
    /// isolate's own that is over the configured one. Billing charges the
    /// larger of this and [`Limits::memory_bytes`] (the crate docs,
    /// "Cancellation and metering").
    pub mem_peak_bytes: u64,
    /// Wall time of the whole run, host calls included, in microseconds.
    pub wall_us: u64,
}

impl ScriptOutcome {
    /// An outcome with only an error: nothing ran.
    #[must_use]
    pub fn failed(kind: ErrorKind, message: impl Into<String>) -> Self {
        ScriptOutcome {
            error: Some(ScriptError::new(kind, message)),
            ..ScriptOutcome::default()
        }
    }
}

/// The line that stands for every log line dropped once
/// [`Limits::max_log_bytes`] is reached.
pub const LOGS_TRUNCATED: &str = "[logs truncated]";

/// The JavaScript every sandbox runs before the script, so that `clax`,
/// `console.log`, arguments, errors and the body rule behave identically
/// everywhere.
///
/// It is one function expression, called once as
/// `prelude(ops, call, log, done, options)` with:
///
/// - `ops`: the array of dotted operation names, which the sandbox has
///   checked with [`validate_ops`] (the prelude throws a `TypeError` for a
///   name whose form, or whose place beside another, that refuses; it
///   does not count or measure the list);
/// - `call(op, args)`: the implementation's native function that takes one
///   host call and returns its call ID (an integer), or throws (a
///   `TypeError` for arguments it refuses). `args` is the arguments' JSON
///   text; or, when that is longer than `options.maxCallArgsBytes`
///   characters, its length (a number); or `undefined` when they have no
///   JSON (`JSON.stringify` threw or gave nothing);
/// - `log(line)`: the native function that keeps one log line;
/// - `done(ok, payload)`: the native function told how the script ended:
///   `done(true, json)` with the returned value's JSON (or `undefined`
///   when there is none), or `done(false, errorJson)` with the JSON of
///   [`Thrown`] for what it threw;
/// - `options`: `{maxCallArgsBytes, maxCalls}`, from [`Limits`]
///   ([`Limits::max_call_args_bytes`], [`Limits::max_calls`]); `nowMs`
///   and `seed` from the script's [`Determinism`] when it has one (else
///   left out: the engine's own clock and random numbers); and `kept`, the snapshot's JSON text, when the script
///   has [`Script::kept`] (else left out: no global `kept`). The prelude
///   that takes `kept` is [`prelude_for`]'s, and needs `maxCalls`.
///
/// This text has no `kept`: a script with [`Script::kept`] runs
/// [`prelude_for`]'s, which is this with [`KEPT_PRELUDE`] in place of its
/// marker line, so a script without a snapshot runs none of that code.
///
/// It defines the globals `clax` and `console` (and, given `kept`, the
/// global `kept`) and returns an object of
/// four functions, which capture every built-in they use before the
/// script runs:
///
/// - `check(code)` throws the `SyntaxError` of code that does not compile
///   as an async function body on its own, as `new AsyncFunction(code)`
///   compiles it. That is the rule only in an engine whose `Function`
///   constructors parse the body on its own, as the specification says and
///   V8 does: stock QuickJS does not (it parses, and runs, the concatenated
///   source), which is why `clax-bot-js` builds a patched QuickJS. A
///   sandbox runs [`check_body`] first in any case;
/// - `lockdown()` turns off code generation from strings (`eval`,
///   `Function` and the async and generator function constructors throw
///   `EvalError`) and removes QuickJS's `InternalError` global; run it
///   after compiling the script and before starting it;
/// - `start(fn, file)` runs the script's compiled async function
///   (compiled under the file name `file`, which it looks for in stack
///   traces to find the line) and reports its end through `done`;
/// - `settle(id, ok, json)` settles a host call: `ok` true with the
///   result's JSON, false with a [`HostError`]'s
///   [`HostError::reply_json`], `{code, message, retryable}`.
pub const PRELUDE: &str = include_str!("prelude.js");

/// The code that defines the global `kept` (the crate docs, "Long-lived
/// state"): statements, not a function, which [`prelude_for`] puts in
/// [`PRELUDE`] in place of [`KEPT_MARKER`], so they run inside the
/// prelude's function and use what it captured.
pub const KEPT_PRELUDE: &str = include_str!("kept.js");

/// The line of [`PRELUDE`] that [`prelude_for`] replaces with
/// [`KEPT_PRELUDE`]: once in it, after `clax` is defined.
pub const KEPT_MARKER: &str = "  // kept.js: spliced in here for a script given a snapshot (clax_bot_sandbox::prelude_for).\n";

/// The prelude every sandbox runs before `script`: [`PRELUDE`] itself,
/// or, for a script with [`Script::kept`], [`PRELUDE`] with
/// [`KEPT_PRELUDE`] in place of [`KEPT_MARKER`]. Every engine loads the
/// prelude through this function.
#[must_use]
pub fn prelude_for(script: &Script) -> std::borrow::Cow<'static, str> {
    if script.kept.is_some() {
        std::borrow::Cow::Owned(PRELUDE.replacen(KEPT_MARKER, KEPT_PRELUDE, 1))
    } else {
        std::borrow::Cow::Borrowed(PRELUDE)
    }
}

/// What [`wrap`] puts before the code: its own line, as the `Function`
/// constructors' source does, so a first line that opens with `-->` (an
/// HTML-like comment there) reads the same in [`check_body`], the
/// prelude's `check` and the compiled script.
pub const WRAP_PREFIX: &str = "(async function () {\n";
/// What [`wrap`] puts after the code.
pub const WRAP_SUFFIX: &str = "\n})";

/// The source an implementation compiles for `code` once [`check_body`]
/// (and the prelude's `check`) have passed it: an async function expression
/// whose body is `code`. Line `N` of `code` is line `N + 1` of this source;
/// error messages give `N`.
#[must_use]
pub fn wrap(code: &str) -> String {
    format!("{WRAP_PREFIX}{code}{WRAP_SUFFIX}")
}

/// Why [`check_body`] refused code.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BodyError {
    /// [`ErrorKind::Syntax`] for code that does not parse;
    /// [`ErrorKind::Unavailable`] for code that could not be checked: the
    /// system refused the stack its parse needs, or on wasm32 the parse
    /// ran out of stack in the checker module ([`check_body`]).
    pub kind: ErrorKind,
    pub message: String,
    /// The code's line the parser stopped at, when it names one.
    pub line: Option<u64>,
}

impl BodyError {
    /// The [`ScriptError`] a run ends with: of [`ErrorKind::Syntax`], or
    /// of [`ErrorKind::Unavailable`] for code that could not be checked.
    #[must_use]
    pub fn into_error(self) -> ScriptError {
        if self.kind != ErrorKind::Syntax {
            return ScriptError::new(self.kind, self.message);
        }
        let mut message = format!("SyntaxError: {}", self.message);
        if let Some(line) = self.line {
            message.push_str(&format!(" (line {line})"));
        }
        ScriptError::new(ErrorKind::Syntax, message)
    }
}

/// Whether `code` parses as the body of an async function on its own, by a
/// parser that is no engine's (oxc's, pure Rust, on every target), so every
/// sandbox applies the same rule whatever its engine's `Function`
/// constructor does: [`wrap`]`(code)` must parse as a script (sloppy mode,
/// HTML-like comments allowed, as the engines' scripts) whose only
/// statement is the parenthesised async function, spanning the whole source
/// but its parentheses. Code that closes the function and goes on fails,
/// whatever it closes it with, as does code that loads a module (`import()`,
/// `import.meta`). The parser leaves some early errors to later
/// analysis; the engine still refuses those when it compiles.
///
/// oxc's parser recurses once for each level of nesting, with no bound of
/// its own, so natively the parse runs on a thread whose stack is sized
/// from the code ([`clax_stack::javascript`]) and cannot overflow; code
/// whose stack the system will not reserve is refused
/// [`ErrorKind::Unavailable`], and never parsed on the caller's stack. On
/// wasm32 (the hosted Worker), which has no threads, the parse runs in the
/// checker module, in an instance of its own ([`clax_stack::apart`]):
/// code too deep for it is refused [`ErrorKind::Unavailable`] the same
/// way, and the Worker's own module never parses it.
pub fn check_body(code: &str) -> Result<(), BodyError> {
    #[cfg(not(target_arch = "wasm32"))]
    let answer = clax_stack::on_stack(body_stack(code), || check_body_here(code));
    #[cfg(target_arch = "wasm32")]
    let answer = clax_stack::apart("check_body", code).map(|json| body_answer_from_json(&json));
    answer.unwrap_or_else(|refused| Err(unchecked(&refused)))
}

/// The refusal of code whose parse was refused, or ended without an
/// answer ([`clax_stack::Refused`]).
fn unchecked(refused: &clax_stack::Refused) -> BodyError {
    BodyError {
        kind: ErrorKind::Unavailable,
        message: format!("the script could not be checked: {refused}"),
        line: None,
    }
}

/// [`check_body`]'s answer for `code` as JSON, parsed on the stack it is
/// called on: the checker module's export (crates/clax-checker), which
/// the Worker runs in an instance of its own.
#[must_use]
pub fn check_body_json(code: &str) -> String {
    serde_json::to_string(&check_body_here(code)).unwrap_or_default()
}

/// The answer [`check_body_json`] wrote; text that is not one is the
/// refusal of code that could not be checked.
pub fn body_answer_from_json(json: &str) -> Result<(), BodyError> {
    serde_json::from_str(json).unwrap_or_else(|e| {
        Err(unchecked(&clax_stack::Refused {
            stack: 0,
            message: format!("the checker's answer does not read: {e}"),
        }))
    })
}

#[cfg(not(target_arch = "wasm32"))]
/// The stack [`check_body`] may need for `code`: [`clax_stack::javascript`]
/// of [`wrap`]`(code)`, the source it parses.
fn body_stack(code: &str) -> usize {
    clax_stack::javascript(code)
        .saturating_add(clax_stack::charge(WRAP_PREFIX))
        .saturating_add(clax_stack::charge(WRAP_SUFFIX))
}

/// [`check_body`] for an async caller: it waits for its turn at the
/// stack ([`clax_stack::on_stack_async`]: a large script waits while
/// another large parse runs) without blocking its thread, and dropped
/// while it waits, takes nothing. A sandbox runs this one; [`check_body`]
/// blocks its caller. On wasm32 it is [`check_body`], which waits for
/// nothing.
pub async fn check_body_async(code: String) -> Result<(), BodyError> {
    #[cfg(target_arch = "wasm32")]
    return check_body(&code);
    #[cfg(not(target_arch = "wasm32"))]
    clax_stack::on_stack_async(body_stack(&code), move || check_body_here(&code))
        .await
        .unwrap_or_else(|refused| Err(unchecked(&refused)))
}

/// [`check_body`], on the stack it is called on.
fn check_body_here(code: &str) -> Result<(), BodyError> {
    use oxc_ast::ast::{Expression, Statement};
    let source = wrap(code);
    let allocator = oxc_allocator::Allocator::default();
    let options = oxc_parser::ParseOptions {
        allow_return_outside_function: false,
        preserve_parens: true,
        ..oxc_parser::ParseOptions::default()
    };
    let parsed = oxc_parser::Parser::new(&allocator, &source, oxc_span::SourceType::script())
        .with_options(options)
        .parse();
    let line_of = |offset: usize| {
        let line = source[..offset.min(source.len())].matches('\n').count() as u64;
        (line >= 1).then_some(line)
    };
    if let Some(diagnostic) = parsed.diagnostics.first() {
        let offset = diagnostic
            .labels
            .first()
            .map(|label| label.offset() as usize);
        return Err(BodyError {
            kind: ErrorKind::Syntax,
            message: diagnostic.message.to_string(),
            line: offset.and_then(line_of),
        });
    }
    if parsed.panicked {
        return Err(BodyError {
            kind: ErrorKind::Syntax,
            message: "the code does not parse".into(),
            line: None,
        });
    }
    // A script loads no module: an engine with a module loader of its own
    // (a Worker's built-in modules) would hand it what `clax` does not.
    let module_use = parsed
        .module_record
        .dynamic_imports
        .first()
        .map(|i| i.span.start)
        .or_else(|| parsed.module_record.import_metas.first().map(|s| s.start));
    if let Some(offset) = module_use {
        return Err(BodyError {
            kind: ErrorKind::Syntax,
            message: "import() and import.meta are not allowed: a script loads no module".into(),
            line: line_of(offset as usize),
        });
    }
    let program = &parsed.program;
    let whole = program.directives.is_empty()
        && program.body.len() == 1
        && match &program.body[0] {
            Statement::ExpressionStatement(statement) => match &statement.expression {
                Expression::ParenthesizedExpression(parens) => match &parens.expression {
                    Expression::FunctionExpression(function) => {
                        function.r#async
                            && !function.generator
                            && function.span.start == 1
                            && function.span.end as usize == source.len() - 1
                    }
                    _ => false,
                },
                _ => false,
            },
            _ => false,
        };
    if whole {
        Ok(())
    } else {
        Err(BodyError {
            kind: ErrorKind::Syntax,
            message: "the code closes the function it is the body of".into(),
            line: None,
        })
    }
}

/// What the prelude reports a script threw, through `done(false, …)`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Default)]
pub struct Thrown {
    /// The error's `name` (`Error`, `TypeError`, `HostError`, …), empty for
    /// a thrown value that is not an `Error`.
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub message: String,
    /// A [`HostError::code`], for a host error.
    #[serde(default)]
    pub code: Option<String>,
    /// The script line it was thrown at, when known.
    #[serde(default)]
    pub line: Option<u64>,
    /// Whether it is one of the sandbox's own host errors (known by
    /// identity, not by its properties).
    #[serde(default)]
    pub host: bool,
}

impl Thrown {
    /// The [`ScriptError`] the run ends with: for one of the sandbox's own
    /// host errors, [`ErrorKind::HostError`] with its code in
    /// [`ScriptError::code`]; for anything else, [`ErrorKind::Thrown`] and
    /// no code.
    #[must_use]
    pub fn into_error(self) -> ScriptError {
        let (kind, code) = if self.host {
            (ErrorKind::HostError, self.code.clone())
        } else {
            (ErrorKind::Thrown, None)
        };
        let mut message = match (self.name.as_str(), &self.code) {
            ("", _) => self.message,
            (name, Some(code)) => format!("{name} {code}: {}", self.message),
            (name, None) if self.message.is_empty() => name.to_string(),
            (name, None) => format!("{name}: {}", self.message),
        };
        if let Some(line) = self.line {
            message.push_str(&format!(" (line {line})"));
        }
        ScriptError {
            code,
            ..ScriptError::new(kind, message)
        }
    }
}

/// Keeps log lines under [`Limits::max_log_bytes`] by the rule of the crate
/// docs ("Logs"), for implementations to share.
#[derive(Debug, Default, Clone)]
pub struct LogBuffer {
    lines: Vec<String>,
    bytes: u64,
    cap: u64,
    full: bool,
}

impl LogBuffer {
    #[must_use]
    pub fn new(cap: u64) -> Self {
        LogBuffer {
            cap,
            ..LogBuffer::default()
        }
    }

    /// Keeps `line` if it fits; the first that does not becomes
    /// [`LOGS_TRUNCATED`], and later ones are dropped.
    pub fn push(&mut self, line: String) {
        if self.full {
            return;
        }
        let len = line.len() as u64;
        if self.bytes + len > self.cap {
            self.full = true;
            self.lines.push(LOGS_TRUNCATED.to_string());
            return;
        }
        self.bytes += len;
        self.lines.push(line);
    }

    #[must_use]
    pub fn lines(&self) -> &[String] {
        &self.lines
    }

    #[must_use]
    pub fn into_lines(self) -> Vec<String> {
        self.lines
    }
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod deep;

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;

    #[test]
    fn logs_keep_whole_lines_until_one_does_not_fit() {
        let mut logs = LogBuffer::new(10);
        logs.push("12345".into());
        logs.push("12345".into());
        logs.push("1".into());
        logs.push("".into());
        assert_eq!(logs.into_lines(), vec!["12345", "12345", LOGS_TRUNCATED]);
    }

    #[test]
    fn wrapping_puts_the_code_on_lines_of_its_own() {
        assert_eq!(wrap("return 1"), "(async function () {\nreturn 1\n})");
    }

    #[test]
    fn a_body_that_closes_its_function_is_refused() {
        for (_, code) in conformance::BREAKOUTS {
            assert!(check_body(code).is_err(), "{code:?}");
        }
        for code in conformance::BODIES {
            assert_eq!(check_body(code), Ok(()), "{code:?}");
        }
    }

    #[test]
    fn a_body_that_loads_a_module_is_refused() {
        for (code, line) in [
            ("return import('x')", Some(1)),
            ("const a = 1;\nawait import(`node:${'fs'}`)", Some(2)),
            ("return import.meta", Some(1)),
            ("return import.source('x')", Some(1)),
        ] {
            let err = check_body(code).unwrap_err();
            assert_eq!(err.line, line, "{code:?}: {err:?}");
        }
        assert_eq!(
            check_body("const o = { import: 1 }; return o.import"),
            Ok(())
        );
        assert_eq!(check_body("return 'import(\"x\")'"), Ok(()));
    }

    #[test]
    fn a_syntax_error_names_the_code_line() {
        let err = check_body("const a = 1;\nconst = 2;").unwrap_err();
        assert_eq!(err.line, Some(2), "{err:?}");
        assert!(err.into_error().message.starts_with("SyntaxError: "));
    }

    #[test]
    fn a_thrown_value_reads_as_its_name_message_and_line() {
        let host = Thrown {
            name: "HostError".into(),
            message: "no such file".into(),
            code: Some("not_found".into()),
            line: Some(2),
            host: true,
        };
        assert_eq!(
            host.clone().into_error(),
            ScriptError {
                code: Some("not_found".into()),
                ..ScriptError::new(
                    ErrorKind::HostError,
                    "HostError not_found: no such file (line 2)"
                )
            }
        );
        let look_alike = Thrown {
            host: false,
            line: None,
            ..host
        };
        assert_eq!(
            look_alike.into_error(),
            ScriptError::new(ErrorKind::Thrown, "HostError not_found: no such file")
        );
        let plain = Thrown {
            message: "oops".into(),
            ..Thrown::default()
        };
        assert_eq!(
            plain.into_error(),
            ScriptError::new(ErrorKind::Thrown, "oops")
        );
    }

    #[test]
    fn a_script_error_has_a_code_in_its_json_only_when_it_has_one() {
        let plain = ScriptError::new(ErrorKind::Thrown, "oops");
        let json = serde_json::to_value(&plain).unwrap();
        assert_eq!(
            json,
            serde_json::json!({"kind": "thrown", "message": "oops"})
        );
        assert_eq!(serde_json::from_value::<ScriptError>(json).unwrap(), plain);
        let coded = ScriptError {
            code: Some("wip_limit".into()),
            ..ScriptError::new(ErrorKind::HostError, "HostError wip_limit: full")
        };
        let json = serde_json::to_value(&coded).unwrap();
        assert_eq!(json["code"], "wip_limit");
        assert_eq!(serde_json::from_value::<ScriptError>(json).unwrap(), coded);
    }

    #[test]
    fn default_limits_are_valid_and_zeros_are_not() {
        assert_eq!(Limits::default().validate(), Ok(()));
        let zero = Limits {
            cpu_ms: 0,
            memory_bytes: 0,
            max_calls: 0,
            max_log_bytes: 0,
            max_result_bytes: 0,
            max_call_args_bytes: 0,
        };
        let err = zero.validate().unwrap_err();
        for field in [
            "cpu_ms",
            "memory_bytes",
            "max_calls",
            "max_log_bytes",
            "max_result_bytes",
            "max_call_args_bytes",
        ] {
            assert!(err.contains(field), "{err}");
        }
        let tiny = Limits {
            memory_bytes: 50_000,
            ..Limits::default()
        };
        assert!(tiny.validate().unwrap_err().contains("memory_bytes"));
        let long = Limits {
            cpu_ms: MAX_CPU_MS + 1,
            ..Limits::default()
        };
        assert!(long.validate().unwrap_err().contains("cpu_ms"));
        let least = Limits {
            cpu_ms: 1,
            memory_bytes: MIN_MEMORY_BYTES,
            max_calls: 1,
            max_log_bytes: MIN_IO_BYTES,
            max_result_bytes: MIN_IO_BYTES,
            max_call_args_bytes: MIN_IO_BYTES,
        };
        assert_eq!(least.validate(), Ok(()));
    }

    #[test]
    fn op_names_are_identifiers_without_prototype_segments() {
        assert_eq!(
            validate_ops(&["echo", "files.read", "db.get", "$a._b1"]),
            Ok(())
        );
        for bad in [
            "",
            "files.",
            ".read",
            "__proto__.x",
            "a.constructor",
            "prototype",
            "1a",
            "a-b",
            "a b",
        ] {
            assert!(validate_ops(&[bad]).is_err(), "{bad:?}");
        }
        assert!(validate_ops(&["a", "a"]).is_err());
        assert!(validate_ops(&["files", "files.read"]).is_err());
        assert!(validate_ops(&["files.read", "files"]).is_err());
        assert!(validate_ops(&["files$", "files.read", "files"]).is_err());
        assert_eq!(
            validate_ops(&["files", "files$.read", "filesx.read"]),
            Ok(())
        );
        for segment in RESERVED_SEGMENTS {
            assert!(
                validate_ops(&[format!("shell.{segment}")]).is_err(),
                "{segment}"
            );
            assert!(
                validate_ops(&[format!("{segment}.x")]).is_err(),
                "{segment}"
            );
            // The prelude refuses it too, by name.
            assert!(
                PRELUDE.contains(&format!("      case \"{segment}\":\n")),
                "src/prelude.js does not refuse `{segment}`"
            );
        }
        assert_eq!(validate_ops::<&str>(&[]), Ok(()));
    }

    #[test]
    fn op_lists_are_bounded_in_count_and_bytes() {
        let many: Vec<String> = (0..MAX_OPS).map(|i| format!("o{i}")).collect();
        assert_eq!(validate_ops(&many), Ok(()));
        let more: Vec<String> = (0..=MAX_OPS).map(|i| format!("o{i}")).collect();
        assert!(
            validate_ops(&more)
                .unwrap_err()
                .contains("operations are listed")
        );
        let longest = "x".repeat(MAX_OP_BYTES);
        assert_eq!(validate_ops(&[longest.as_str()]), Ok(()));
        let err = validate_ops(&[format!("{longest}y")]).unwrap_err();
        assert!(err.contains("bytes") && err.len() < 200, "{err}");
        let heavy: Vec<String> = (0..MAX_OPS_BYTES / MAX_OP_BYTES + 1)
            .map(|i| format!("b{i:03}{}", "x".repeat(MAX_OP_BYTES - 4)))
            .collect();
        assert!(validate_ops(&heavy[1..]).is_ok());
        assert!(validate_ops(&heavy).unwrap_err().contains("together"));
    }

    #[test]
    fn a_scripts_own_ops_are_checked_and_otherwise_the_sandboxs_are_used() {
        let own = vec!["echo".to_string()];
        let script = Script::new("t", "return 1");
        assert_eq!(script.ops_or(&own), Ok(own.as_slice()));
        let script = script.with_ops(["shell.windows"]);
        assert_eq!(script.ops_or(&own), Ok(&["shell.windows".to_string()][..]));
        let bad = Script::new("t", "return 1").with_ops(["a", "a.b"]);
        assert_eq!(bad.ops_or(&own).unwrap_err().kind, ErrorKind::InvalidOps);
    }

    #[test]
    fn a_script_without_ops_serialises_as_before() {
        let script = Script::new("t", "return 1").with_determinism(5, 7);
        let json = serde_json::to_value(&script).unwrap();
        assert_eq!(
            json,
            serde_json::json!({"title": "t", "code": "return 1", "determinism": {"now_ms": 5, "seed": 7}})
        );
        let with = script.clone().with_ops(["echo"]);
        let back: Script = serde_json::from_value(serde_json::to_value(&with).unwrap()).unwrap();
        assert_eq!(back, with);
        let old: Script = serde_json::from_value(json).unwrap();
        assert_eq!(old, script);
        let given = script.with_kept(r#"{"seen":[1]}"#);
        let json = serde_json::to_value(&given).unwrap();
        assert_eq!(json["kept"], r#"{"seen":[1]}"#);
        let back: Script = serde_json::from_value(json).unwrap();
        assert_eq!(back, given);
    }

    #[test]
    fn part_names_are_segments_of_the_store_but_update_and_then() {
        let longest = "x".repeat(MAX_KEPT_PART_NAME_BYTES);
        let longer = format!("{longest}x");
        for good in [
            "a",
            "seen",
            "Z9_-.~:@+",
            "...",
            "__proto__",
            "constructor",
            "toString",
            "0",
            longest.as_str(),
        ] {
            assert!(kept_part_ok(good), "{good:?}");
        }
        for bad in [
            "",
            ".",
            "..",
            "update",
            "then",
            "a/b",
            "a b",
            "$clax",
            "é",
            longer.as_str(),
        ] {
            assert!(!kept_part_ok(bad), "{bad:?}");
        }
    }

    #[test]
    fn a_snapshot_is_an_object_of_usable_part_names() {
        let script = Script::new("t", "return 1");
        assert!(script.host_ops().is_empty());
        let given = script
            .clone()
            .with_kept(r#"{"a": "1", "__proto__": "{\"b\": 2}", "n": "null"}"#);
        assert_eq!(given.host_ops(), &[KEPT_READ, KEPT_COMMIT]);
        assert!(given.ops_or(&[]).is_ok());
        for bad in [
            "[]",
            "1",
            "null",
            "{",
            r#"{"update": "1"}"#,
            r#"{"then": "1"}"#,
            r#"{"a/b": "1"}"#,
            r#"{"a": 1}"#,
            r#"{"a": null}"#,
            r#"{"a": "{"}"#,
            r#"{"a": ""}"#,
        ] {
            let err = script.clone().with_kept(bad).ops_or(&[]).unwrap_err();
            assert_eq!(err.kind, ErrorKind::InvalidOps, "{bad}");
            assert!(err.message.contains("snapshot"), "{bad}: {}", err.message);
        }
    }

    #[test]
    fn no_clax_has_the_kept_host_calls() {
        for op in [KEPT_READ, KEPT_COMMIT] {
            let own = vec![op.to_string()];
            for script in [
                Script::new("t", "return 1"),
                Script::new("t", "return 1").with_kept("{}"),
            ] {
                assert_eq!(script.ops_or(&own).unwrap_err().kind, ErrorKind::InvalidOps);
                let listed = script.with_ops(["echo", op]);
                assert_eq!(listed.ops_or(&[]).unwrap_err().kind, ErrorKind::InvalidOps);
            }
        }
        let other = Script::new("t", "return 1").with_ops(["kept.list"]);
        assert!(other.ops_or(&[]).is_ok());
    }

    #[test]
    fn the_kept_prelude_is_spliced_in_only_for_a_script_with_a_snapshot() {
        assert_eq!(PRELUDE.matches(KEPT_MARKER).count(), 1);
        let plain = Script::new("t", "return 1");
        assert_eq!(prelude_for(&plain), PRELUDE);
        let given = prelude_for(&plain.with_kept("{}"));
        assert!(!given.contains(KEPT_MARKER));
        assert!(given.contains(KEPT_PRELUDE));
        assert_eq!(
            given.len(),
            PRELUDE.len() - KEPT_MARKER.len() + KEPT_PRELUDE.len()
        );
        // The constants kept.js writes as numbers and names.
        for line in [
            format!("const MAX_PART_BYTES = {MAX_KEPT_PART_BYTES};"),
            format!("const MAX_DEPTH = {MAX_KEPT_DEPTH};"),
            format!("const READ = {KEPT_READ:?};"),
            format!("const COMMIT = {KEPT_COMMIT:?};"),
            format!("s.length > {MAX_KEPT_PART_NAME_BYTES}"),
        ] {
            assert!(KEPT_PRELUDE.contains(&line), "src/kept.js lacks {line}");
        }
    }

    #[test]
    fn a_cancel_token_wakes_its_waiters_once_cancelled() {
        use std::sync::atomic::AtomicUsize;
        use std::task::Wake;
        struct Count(AtomicUsize);
        impl Wake for Count {
            fn wake(self: Arc<Self>) {
                self.0.fetch_add(1, Ordering::SeqCst);
            }
        }
        let count = Arc::new(Count(AtomicUsize::new(0)));
        let waker = Waker::from(count.clone());
        let mut cx = Context::from_waker(&waker);
        let token = CancelToken::new();
        let clone = token.clone();
        let mut fut = Box::pin(clone.cancelled());
        assert_eq!(fut.as_mut().poll(&mut cx), Poll::Pending);
        assert_eq!(fut.as_mut().poll(&mut cx), Poll::Pending);
        token.cancel();
        assert_eq!(count.0.load(Ordering::SeqCst), 1);
        assert_eq!(fut.as_mut().poll(&mut cx), Poll::Ready(()));
        assert!(clone.is_cancelled());
        token.cancel();
        assert_eq!(count.0.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn an_outcome_round_trips_through_json() {
        let outcome = ScriptOutcome {
            value: Some(serde_json::json!({"a": 1})),
            logs: vec!["hi".into()],
            calls: vec![CallRecord {
                op: "files.read".into(),
                ok: false,
                code: Some("not_found".into()),
                args_bytes: 9,
                us: 3,
            }],
            error: Some(ScriptError::new(ErrorKind::InvalidLimits, "x")),
            cpu_us: 1,
            busy_us: 5,
            mem_peak_bytes: 2,
            wall_us: 4,
        };
        let json = serde_json::to_value(&outcome).unwrap();
        assert_eq!(json["error"]["kind"], "invalid_limits");
        assert_eq!(
            serde_json::to_value(ErrorKind::Parked).unwrap(),
            serde_json::json!("parked")
        );
        assert_eq!(
            serde_json::from_value::<ScriptOutcome>(json).unwrap(),
            outcome
        );
    }
}
