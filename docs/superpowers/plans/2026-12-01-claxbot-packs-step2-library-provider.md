# Plan: ClaxBot packs, step 2: the library provider and `clax pack test`

Contract: `docs/superpowers/specs/2026-11-30-claxbot-packs/pack-api.md` sections 7 (cases), 8.1 to 8.9 (the library runtime) and the rules of 9.2 that need no publish; `docs/superpowers/specs/2026-11-30-claxbot-packs-design.md`, "The library provider" and "Build order", row 2. Done when: the board pack's library tests (reference section 12, `cases/move-archived.json` and `cases/move-to-doing.json`) pass from the command line, and a library that reads a collection outside `needs` is refused.

This step builds on step 1's crate `crates/clax-pack`, assumed to give a validated `Pack`. It holds:
- the manifest: `needs.db` patterns and their matching function (reference 3.2), `needs.packs`, `page` and `data`;
- the surface (a `clax_surface::Definition`);
- the operations the library answers, each with the local function its export is bound to;
- the 8.4 transform (`lib.js` plus one call gives the body the sandbox runs);
- the parsed cases;
- the pack hash.

Below, `Pack::library_body(op, args)` stands for the transform and `Pack::needs()` for the patterns; use whatever names step 1 gave them.

## 1. How a script runs today

### The contract (crates/clax-bot-sandbox/src/lib.rs)
- `Script` (`:150-164`) holds a `title`, a `code`, an optional `determinism` and optional `ops`. `Script::with_ops` (`:190-199`) gives a script its own `clax` operations, and `Script::ops_or` (`:208-219`) checks that list with `validate_ops` (`:376-429`).
- `Determinism { now_ms, seed }` (`:171-175`) freezes the clock and seeds `Math.random` through mulberry32, mirrored in Rust by `seeded_random` (`:235-246`).
- `Limits` (`:248-288`) defaults to 2 s of CPU, 64 MiB, 200 host calls, 32 KiB of logs, 64 KiB of result and 256 KiB of arguments per call. `Limits::validate` is at `:296-330`.
- `HostError { code, message, retryable }` (`:449-488`).
- The `Host` trait (`:572-587`): `call(op, args_json_array)` and `ask`, whose `HostReply::Waiting` parks the script.
- The `Sandbox` trait (`:601-616`) has one method, `run(script, host, limits, cancel) -> ScriptOutcome`.
- `ScriptOutcome` (`:692-721`) holds `value`, `logs`, `calls`, `error`, `cpu_us`, `busy_us`, `mem_peak_bytes` and `wall_us`. A return that `JSON.stringify` cannot write (`undefined`, a function) gives `value: None` with no error.
- `ErrorKind` (`:637-672`) and `ScriptError { kind, message }` (`:674-690`). **ScriptError keeps no code.**

### The body rule
`check_body` (`:834-906`) parses `wrap(code)` = `"(async function () {\n" + code + "\n})"` (`:787-802`) as a sloppy-mode script whose only statement is that function. `import()` and `import.meta` are refused.

### The prelude (crates/clax-bot-sandbox/src/prelude.js), called as `prelude(ops, call, log, done, options)`
- `hostError` (`:63-73`) makes an `Error` named `HostError` and records it in a `WeakMap`. That record is identity: `describe` (`:166-191`) reports `host: true` and the `code` only for an error found in the map.
- The `clax` object (`:120-140`) has null-prototype namespaces with one function per operation. It is installed as a non-writable global that is not frozen.
- `lockdown` (`:197-239`) turns code generation off and installs the frozen `Date` and the seeded `Math.random` when `options.nowMs` and `options.seed` are given.
- `start` (`:241-268`) calls the compiled function with `this` undefined and reports `done(ok, json)`.
- `settle` (`:270-280`) resolves a call's promise, or rejects it with `hostError(code, message, retryable)`.

### How a call leaves and returns
- Natively (crates/clax-bot-js/src/lib.rs): the prelude is evaluated and its `options` object is built from `Limits` and `Determinism` (`:877-894`). The code is compiled by `eval_with_options(wrap(code))` with `strict = false` (`:645-650`, `:914-917`).
- The script's queued calls are sent to `Host::ask` one at a time. Each answer goes back through `settle`.
- A failed `done` is parsed as `Thrown` and turned into a `ScriptError` (`:975-984`).

### On the Worker (crates/clax-worker/src/sandbox/)
- `job_json` (`mod.rs:383-405`) carries `ops`, the limits, `nowMs` and `seed`.
- `driver.js:329-334` builds the same `options` and calls the same prelude.
- Calls cross as JSON messages (`driver.js:8-22`).
- `ended` (`mod.rs:744-757`) parses `Thrown` and calls `into_error`.
- So both engines lose an uncaught host error's code at one place: `Thrown::into_error` (`lib.rs:929-949`). `Thrown` has the code (`:910-927`).

### What must change
- **(a) A script made by the 8.4 transform.** Nothing in the contract changes.
  - The body starts with `"use strict"; `, which is a directive inside the wrapped function, so the body runs strict.
  - It has no parameters, so the directive is legal. `this` is undefined because `start` calls `fn()`.
  - Line N of `lib.js` is line N of the code, because `lineOf` subtracts the wrapper's line (`prelude.js:161-162`).
  - Give the script `title` `<pack>/lib.js`, its `ops` (below) and its `determinism`.
- **(b) `clax.error` as a host error known by identity.**
  - Add a field `Script::clax_error: bool`, with `#[serde(default, skip_serializing_if = "Not::not")]` so stored and sent scripts serialise as before.
  - The prelude takes it as `options.claxError`. When true, after building `clax`, it defines `clax.error = (code, message) => …`:
    - it checks `code` against `^[a-z][a-z0-9_]{0,63}$` and throws `TypeError` otherwise;
    - it takes `message` when it is a string, else `code`;
    - it returns `hostError(code, message, false)`, so the error is known by identity.
  - The 4 KiB cut is made when the call settles, in Rust (see Q2 in section 7).
  - Pass the option in `clax-bot-js` (`options.set("claxError", true)` beside `:884-890`), in Worker `job_json` (a new argument, or pass the `Script`) and in `driver.js:330-333`.
- **(c) Carry an uncaught host error's code out of the sandbox.**
  - Add `#[serde(default, skip_serializing_if = "Option::is_none")] pub code: Option<String>` to `ScriptError`. Set it in `Thrown::into_error` when `host` is true.
  - The step payload builds its own `{kind, message}` (crates/clax-bot/src/script.rs:330), so the run goldens do not change.
- **(d) A `clax` that holds only five `db` operations.** This already works: `Script::with_ops(["db.collections", "db.list", "db.get", "db.query", "db.batch"])`. `clax.db.set` is then `undefined`, and calling it is a `TypeError`.

## 2. How a provider answers today, and where a library provider plugs in

- `crates/clax-bot/src/surface.rs` is the seam.
  - A `SurfaceProvider` (`:2307`) yields its definition and opens a `StepSession` per step through `begin(StepCx)` (`:2474`).
  - The session's `call(Call)` (`:2124-2183`) gets the place, the operation, the checked args, the raw args and the replay entry. `Call` is at `:1046-1067`.
  - It answers with an `Answer` whose constructor says who journals (`:1201-1290`; the table at `:94-128`).
  - `dispatch` (`:1599`) routes, checks the arguments against the binding's definition and hands the call on.
- The registry (`crates/clax-bot/src/registry.rs:79-160`, `Providers::register`, `Resolver`) maps a surface name to its provider.
- `judge` (`crates/clax-bot/src/bot_surfaces.rs:1725-1789`) settles an outside host's answer. It accepts:
  - a result that passes `check_result` and the size limit;
  - `unavailable`, as retryable;
  - a code in `CORE_CODES` (crates/clax-surface/src/wire.rs:170-189) settles `invalid_result`;
  - a declared code passes through;
  - any other code settles `invalid_result`.
  `judge` is private to clax-bot.
- The fakes: `FakeSurfaceProvider` (`surface.rs:2745`), with the cases every provider passes (`crates/clax-bot/src/provider_conformance.rs`).

**Smallest seam reused unchanged in step 3.** One async function in `clax-pack-run`:

```rust
pub async fn call_library(
    sandbox: &dyn Sandbox,
    call: &LibraryCall<'_>,     // pack, op, checked args, now_ms, seed, limits
    docs: &dyn LibraryDocs,     // the five db ops, as the person the call acts for
    journal: &dyn InnerJournal, // inner calls' rows
    gate: &dyn Gate,            // 8.5 check 4 (in force, may write); AllowAll in tests
    cancel: &CancelToken,
) -> LibraryOutcome;           // settled: Result<Value, HostError>, end, logs, inner calls, usage
```

Step 3 writes a `LibraryProvider: SurfaceProvider` in clax-bot. It holds an `Arc<dyn Sandbox>` from the server and an `Arc<Pack>`, and is registered for the pack's surface name. Its session's `call`:
- answers a replayed outer call from `call.replay` without running the library;
- otherwise runs `call_library` with:
  - a `StoreJournal` over `Claim` (places below);
  - a `RunDocs` over the server's app-data host, as the run's person;
  - a `Gate` over approval;
- answers `Answer::of(outcome.settled)`, so the core journals the outer value at the outer place and a replayed step never runs the library again.

Step 3 must also make three run-loop changes:
- `script.rs:420-425` adds every journal row's operation to the model script's operations. Inner rows must be excluded there (`seq < NOTICE_SEQ`), or `clax.db.get` leaks into the model's `clax`.
- `run.rs:1713-1719` and `script.rs:733` already filter on `seq < NOTICE_SEQ`.
- `Store::bot_calls_counted` (crates/clax-store/src/bot_runs.rs:2704-2735) counts rows by operation over all places. That is harmless while library inner operations are not `@effect` operations of Clax's surface, but it should filter on places.

## 3. The journal, and what "inner calls under the outer call" requires

### The table and how it is used
- `bot_calls` (crates/clax-store/src/migrations.rs:1599-1610) has columns `(run_id, step_n, seq, attempt, op, args_hash, ok, result_json, at)` and primary key `(run_id, step_n, seq)`.
- `Store::call_entry` (`bot_runs.rs:2759-2781`) makes an entry only for the driver that holds the run. `record_bot_call` (`:2788-2810`) keeps the first row for a place.
- `CallEntry::op_id` (`:3373-3378`) is `bot:<run>:<step>:<seq>`, with digest `op:args_hash`. The artifact store keeps it in `applied_ops`, so a write repeated under it answers what it answered and writes nothing (crates/clax-store/src/app_data/mod.rs:144-157, `with_write_tx`). A failed write records nothing.
- Divergence: a replayed script whose call differs from the row at its place gets `replay_diverged` (`script.rs`, `StepHost::call`; surface.rs module docs, row 3).

### Places
- A script's calls use `0..NOTICE_SEQ`, with `NOTICE_SEQ = 1_000_000` (crates/clax-bot/src/host.rs:127; `CallPlace::in_script`, surface.rs:708-712).
- `ending` notices use `NOTICE_SEQ + k * NOTICE_STRIDE` per binding (surface.rs:940, `:1004-1008`). A run has at most 8 bindings, so notices stay below 9_000_000.

**Inner places (reserved range, no migration):**

```
inner_seq(outer_seq, path) = 2^52 + outer_seq * 2^32 + Σ path[d] << (8 * (3 - d))
```

- `outer_seq < 2^20`.
- `path` holds 1 to 4 one-based indices of at most 255 each: level 0 is the library's own inner calls, and levels 1 to 3 are for 8.10 later.
- Every inner place lies in `[2^52, 2^53)`: above every notice place, and exact as a JSON number in JavaScript.
- This bounds a library's `max_calls` at 255. Check it in `LibraryLimits::validate`; the default is 200.
- The outer call's own seed (8.9) is SHA-256 of its op ID `bot:<run>:<step>:<outer_seq>`, the first 4 bytes read big-endian.

### The injected journal (step 2 writes it, step 3 implements it over the store)

```rust
#[async_trait]
pub trait InnerJournal: MaybeSendSync {
    /// The row an earlier attempt left at inner call `i` (1-based), if any.
    async fn row(&self, i: u8) -> Result<Option<InnerRow>, HostError>;
    /// Keeps call `i`'s row. A row already there is kept as it is.
    async fn keep(&self, i: u8, row: &InnerRow) -> Result<(), HostError>;
    /// The operation ID the batch at `i` is written under; None for no journal.
    fn op_id(&self, i: u8, op: &str, args_hash: &str) -> Option<OpId>;
}
pub struct InnerRow { pub op: String, pub args_hash: String, pub ok: bool, pub result: Value }
pub struct MemoryJournal(Mutex<BTreeMap<u8, InnerRow>>);
```

For each inner call that reaches the library host:
1. The host takes the call's index `i`.
2. If `row(i)` holds a row with another operation or another `args_hash` (`clax_bot::host::args_hash` moves to the runtime crate, or to clax-store, so both use one), the call ends the library `replay_diverged`. That outcome is final whatever the library catches.
3. If the row matches, the call is answered from it with no check and no store. A replayed `db.batch` still counts as the call's one write.
4. Otherwise the 8.5 checks run, then the store. The outcome is kept with `keep(i)`, refusals included.
5. A batch is written under `op_id(i)`. A crash between the write and `keep` replays to the same write, which `applied_ops` answers without writing again.

For `clax pack test`, each case gets a fresh `MemoryJournal`. A replay test runs a call twice over one `MemoryJournal` while a document changes in between, and requires the same outcome. A test with a different call at the same place requires `replay_diverged`.

## 4. The document store, and a scratch store from the command line

- Operations live in `crates/clax-store/src/app_data/mod.rs`:
  - `AppData::doc_get` (`:450`);
  - `doc_query_visible` (`:636-743`; `db.list` is a query with no filter, a `limit` and a `cursor`; `db.query` is equality filters, as `crates/clax-server/src/bot.rs:342-385` builds them);
  - `doc_collections` (`:1047-1076`, in name order);
  - `check_batch` (`:269-300`) and `doc_batch_visible` (`:768-830`): all or nothing, with errors wrapped in `InBatch { op, path, error }`.
- Pins: `check_pin` (`:1256-1272`).
  - A pinned version that is not current gives `DocConflict { current: Some }`.
  - A pin on a document that does not exist gives `DocConflict { current: None }`.
  - An unpinned write to an existing document without `lww` gives `DocPinRequired`.
  - The server always sends `lww: false` (`bot.rs:580-587`).
- The errors are defined in `crates/clax-core/src/error.rs:14-43`. The HTTP mapping is in `crates/clax-http/src/error.rs:119-158`. The wire form is `WireError` (`app_data/wire.rs:268-312`).
- `crates/clax-http/src/app_data_host.rs` (`AppDataHost`) is the daemon's and the Worker's way to an artifact's store. clax-pack-run may not reach clax-http, and does not need to: a scratch store is a plain `AppData`.
- Scratch store:
  - `AppData::open_on(conn, clock)` (`:343-346`) migrates any connection, and the migration inserts the one `doc_seq` row (`app_data/migrations.rs:31-37`).
  - Add `AppData::open_in_memory(clock) -> Result<AppData>` (`rusqlite::Connection::open_in_memory`), so no crate above clax-store needs rusqlite.
  - `AppData::seed` (`:1121-1144`) puts each document at version 1, which is exactly 7.2. `AppData::copy_out` (`:1082-1116`) reads the whole store back for 7.4.
  - Caller: `Caller::new(Level::Owner, None)`, `Rules::default()` (crates/clax-core/src/db.rs:89-104, `:208-211`; owner, no db rules). Audit: `WriteCtx::of(&AuditCtx::DAEMON)`. Clock: `ManualClock` at the epoch (crates/clax-core/src/working.rs:49).
- Private paths (3.2): a path is never covered when `Rules::private_to(path).is_some()` (db.rs:353). That covers `data/users` and every `{self}` prefix.
- **Crate and ALLOWED.** A new crate, `crates/clax-pack-run`. Changes to `scripts/check-crate-layers.py`:
  - `"clax-pack-run": STORE | {"clax-pack", "clax-bot-sandbox", "clax-surface"}`;
  - add `"clax-pack"` and `"clax-pack-run"` to the `BOT` set, so clax-cli (SERVER ⊇ BOT) may depend on them now and clax-bot in step 3 (`"clax-bot": … | {"clax-pack", "clax-pack-run"}`, then);
  - step 1 gives `clax-commands` `clax-pack`.
  - Update the layering prose in `docs/usage.md:604-620`, add `BUILD.bazel` (`cargo_package()`), add the workspace member and run `just bazel-sync`. Dev-dependency: `clax-bot-js`, to run real scripts in tests.

## 5. Document errors reaching a script as `internal`

`host_error` (crates/clax-bot/src/host.rs:58-70) maps only `Invalid`, `NotFound` and the artifact's `Conflict`. Add one mapping in clax-store and use it from both clax-bot and clax-pack-run:

```rust
/// crates/clax-store/src/docs.rs
pub fn script_failure(e: &CoreError) -> Option<(&'static str, String)>
```

| CoreError | code | message |
|---|---|---|
| `DocConflict { current: Some(n) }` | `conflict` | `document <path> is at version <n>; read it again and redo the write` |
| `DocConflict { current: None }` | `conflict` | `document <path> does not exist` |
| `DocPinRequired { current }` | `conflict` (Q1) | `document <path> exists at version <n>; read it and pass its version as if_version` |
| `DocNotFound` | `not_found` | its `Display` |
| `DocWithheld` | `forbidden` | its `Display` |
| `InBatch { op, path, error }` | the inner error's code | `batch write <op> (<path>): <inner message>` |

`host_error` tries `script_failure` first. The library runtime keeps `{code, message, op, path}` in a batch's journal row (8.6), reading `op` and `path` from the `InBatch` itself.

Golden scenarios that change: `crates/clax-bot/tests/scenarios/script.writes-the-host-refuses.json` and `script.the-driver-dies-after-three-refused-writes-were-journaled.json`. Their `clax.db.update("notes", "missing", {x: 1}, {if_version: 7})` (crates/clax-bot/src/script_scenarios.rs:967, `:1377`) hits `DocConflict { current: None }`, so `internal` becomes `conflict` with the new message: in the call events, the journal row, the step's `calls` and the tool result. Rewrite them with `CLAX_UPDATE_GOLDEN=1 bazel run //crates/clax-bot:clax_bot_lib_test` (script_scenarios.rs:37-39) and review the diff. No other fixture or test holds `internal` for a document error: `crates/clax-server/tests/api_bot_messages.rs:638` is a different `internal`.

## 6. Printing and exit status for `clax pack test`

Follow `clax bot surface check` (crates/clax-commands/src/commands/bot.rs):
- a doc comment per subcommand that says the output;
- `super::print(cli, json, text)` for success;
- on failure, `error: …` lines on stderr, or with `--json` one object on stdout and nothing on stderr;
- exit 1 (`:565-583`).

### Proposed behaviour
- **Arguments.** The same as `clax pack check` (step 1), plus `--case <name>` (repeatable). The pack is checked first; a pack that `check` refuses is reported as `check` reports it, and the command exits 1.
- **Text, one line a case:**
  - `ok board/move-archived`
  - `FAIL board/move-to-doing: expected result {…}, got error not_found: there is no card c1 (line 26)`
  - `INCONCLUSIVE board/x: ran out of CPU (2000 ms) twice`
  - A failure adds indented lines for the documents' difference: `missing columns/Doing`, `unexpected cards/c9`, `differs cards/c1: expected {…}, got {…}`.
  - A case's `console.log` lines are printed indented under it, prefixed `log: `.
  - The last line is `2 passed, 0 failed, 0 inconclusive`.
- **`--json`:**

  ```json
  {"pack", "hash", "cases": [{"name", "test", "status": "passed"|"failed"|"inconclusive",
    "expected": {…}, "got": {"result"} | {"error": {"code", "message"}},
    "documents": {"missing", "unexpected", "differ"}, "logs", "why"?}],
   "passed", "failed", "inconclusive"}
  ```

- **Exit status.** 0 when every case passed, otherwise 1 (Q5).
- **Inconclusive cases.** A case that ends `CpuLimit`, `MemoryLimit` or `Unavailable` is run once more (9.2). If it is still undecided, it is inconclusive.
- **Tests:** a new `crates/clax-cli/tests/pack_test.rs`, listed in `crates/clax-cli/tests/integration.rs`, written like `crates/clax-cli/tests/bot_surface.rs:15-73` (`env_clear`, a temp directory of files, the `printed` and `refused` helpers). Run them with `just test-affected`. The tests compare statuses and texts, never times.

## 7. Where sections 7 and 8 cannot be built as written, or the code says otherwise

1. **8.6 and 14.1 item 8: an unpinned `set`.**
   - The text says "Such a set replaces whatever is there when the batch lands" and "a create-only set … would need the store to offer one".
   - The store already is create-only. Without `lww`, an unpinned write to an existing document is refused with `DocPinRequired` (app_data/mod.rs:1266-1269), and Clax always sends `lww: false` (server bot.rs:580-587).
   - Proposed wording: "A `set` of a document this call did not read, or read as absent, carries no pin and creates the document: if it exists when the batch lands, the batch rejects with `conflict`, naming the entry." Strike the clause in 14.1 item 8.
2. **8.6 "every pin equals the version this call read".** This is undefined for a document read twice at different versions, and for an `update` or `delete` of a document the call did not read. Proposed wording: "…equals the version of this call's last read of that document. An `update` or `delete` of a document this call did not read keeps the pin it carries (taken from the arguments, say)." That is Q4.
3. **8.5 and 8.9: replay and the checks.** The text does not say that a replayed inner call skips the checks, nor that refusals get rows. Add to 8.9: "Every inner call that reaches Clax has a journal row, a refusal included. A call whose place holds a row is answered from it, before any check of 8.5; a replayed `db.batch` still counts as the call's one write."
4. **8.5 check 1: "Its arguments against the declaration above".** That declaration includes `clax.error`, which is no operation and whose `Error` return is no surface type. Wording: "against the declarations of the five `db` operations".
5. **8.7: the message is cut to 4 KiB.** The prelude cannot cut by UTF-8 bytes without encoding. Wording: "The message the operation settles with is cut to 4 KiB." Also make the citation `lib.rs, "The checks"` precise: `crates/clax-surface/src/lib.rs:641`.
6. **8.4: "`Script::ops` set to the five `db.*` operations".** Add "and `Script::clax_error` set, which gives its `clax` the function `error` (14.1 item 4)". The design's "The sandbox contract, QuickJS and the Worker's loader need no change" (design, "The library provider", "Checked against the code") contradicts 14.1 item 4 and should say a prelude option and `ScriptError::code` are needed.
7. **8.8: returning a function or a symbol.** The sandbox gives no value for these, so they settle as `null` like `undefined`. Wording: "A return of `undefined`, a function or a symbol (no JSON), or no `return`, is `null`."
8. **7.3 and 7.4: CPU and memory against `provider_error`.** 8.8 makes running out of CPU or memory `provider_error`, while 7.4 makes such a test inconclusive. So `expect.error: "provider_error"` can only pass for another cause. Add to 7.3: "`provider_error` is matched only for a cause other than running out of CPU or memory, which leaves the test inconclusive."
9. **8.9 limits.** With the place numbers of section 3, a library's call limit is at most 255. Add "(at most 255)" to the call limit.
10. **8.3: shadowing `JSON`.** 8.3 refuses a top-level binding named `JSON`, but `JSON = …` without a binding is legal in strict code. It is harmless (the call line only feeds the library's own function), but the stated reason is weak. Wording: "(the call line of 8.4 uses `JSON`; a library that replaces it only changes its own arguments)".
11. **Not wrong, but needed by 8.5:** check 3's private-path rule uses `Rules::private_to` (crates/clax-core/src/db.rs:353), and in tests `Rules::default()` makes only `data/users` private.

## 8. Tasks

### T1: the sandbox gets `clax.error` and keeps an uncaught host error's code
- **Goal:** a script can be given `clax.error` (a host error known by identity), and an uncaught host error's code leaves the sandbox in `ScriptError::code`, on both engines.
- **Files:**
  - `crates/clax-bot-sandbox/src/lib.rs`: `Script::clax_error`, `with_clax_error()`, `ScriptError::code`, `Thrown::into_error`, the crate docs for "Host calls" and the prelude options;
  - `src/prelude.js`;
  - `src/conformance.rs`: `Case::script` (`:103-110`) and `Expect` with an optional code;
  - `crates/clax-bot-js/src/lib.rs` (`:883-890`);
  - `crates/clax-worker/src/sandbox/mod.rs` (`job_json`), `loader.rs:134`, `driver.js:329-334` and `tests.rs:274-293`.
- **Interfaces:**
  - `pub clax_error: bool` on `Script`;
  - `pub fn with_clax_error(self) -> Script`;
  - `pub code: Option<String>` on `ScriptError`;
  - prelude option `claxError`.
- **Tests:**
  - new conformance cases:
    - `clax_error_is_a_host_error_by_identity` (thrown uncaught: kind `HostError`, code `wip_limit`);
    - `clax_error_caught_has_code_message_retryable_false`;
    - `clax_error_message_defaults_to_code`;
    - `clax_error_with_a_bad_code_throws_type_error`;
    - `a_look_alike_of_clax_error_is_a_thrown_value`;
    - `clax_has_no_error_unless_asked`;
  - a unit test of `Thrown::into_error`'s code.
  - Run: `just test-affected` (clax-bot-js `the_conformance_suite_passes`) and `just worker-test` for the Worker.
- **Depends on:** nothing.
- **Risk:** medium. It touches both engines and the Worker's e2e lane, and the serde forms must stay the same for scripts without the flag (covered by `a_script_without_ops_serialises_as_before`, `lib.rs:1199`).

### T2: document errors keep their codes
- **Goal:** a document conflict, a missing document and a batch's inner error reach a script with their own codes, through one mapping.
- **Files:**
  - `crates/clax-store/src/docs.rs` (`script_failure`);
  - `crates/clax-bot/src/host.rs:58-70`;
  - the two fixtures in `crates/clax-bot/tests/scenarios/` (section 5).
- **Interface:** `pub fn script_failure(e: &CoreError) -> Option<(&'static str, String)>`.
- **Tests:** unit tests in clax-store for each row of the table in section 5, including an `InBatch` around a `DocConflict`; the scenarios rewritten with `CLAX_UPDATE_GOLDEN=1` and reviewed. Run `just test-affected`.
- **Depends on:** nothing. It can run in parallel with T1 and T7.
- **Risk:** low. A narrow change, but its golden churn must be read line by line.

### T3: the library host in a new crate `clax-pack-run`
- **Goal:** the host a library script calls: the five operations checked as 8.5 says, then answered from the journal or the documents.
- **Files:**
  - new `crates/clax-pack-run/{Cargo.toml, BUILD.bazel, src/lib.rs, src/host.rs, src/docs.rs, src/journal.rs, src/library.d.ts}`;
  - `Cargo.toml` (workspace member);
  - `scripts/check-crate-layers.py`;
  - `docs/usage.md` (layering);
  - `crates/clax-store/src/app_data/mod.rs` (`AppData::open_in_memory`);
  - `just bazel-sync`.
- **Interfaces:**
  - `trait LibraryDocs` (async):
    - `collections() -> Vec<String>`;
    - `list(collection, limit, cursor) -> DocPage`;
    - `get(collection, id) -> Option<Doc>`;
    - `query(collection, filters) -> Vec<Doc>`;
    - `batch(writes, op_id: Option<OpId>) -> Vec<Written>`.
    Each returns `Result<_, CoreError>`.
  - `struct ScratchDocs`, over an in-memory `AppData` as the owner with no db rules: `new(seed) -> Result<_>` and `documents() -> Store`.
  - `trait InnerJournal`, `InnerRow`, `MemoryJournal` (section 3).
  - `trait Gate { fn check(&self, write: bool) -> Result<(), HostError> }` and `AllowAll`.
  - `struct LibraryHost<'a>`, implementing `clax_bot_sandbox::Host`. It carries the call's read map (path → version read or absent) and whether the one write was made.
  - `const INNER_SEQ: i64 = 1 << 52`, `fn inner_seq(outer_seq: i64, path: &[u8]) -> Option<i64>` and `fn seed_of(op_id: &str) -> u32`.
  - `library.d.ts`: the five operations exactly as reference 8.5 declares them, without `error`, read as Clax's own with clax-surface. A test holds its four reads equal to `crates/clax-bot/src/clax.d.ts:144-152`.
- **Checks, in 8.5's order:**
  1. arguments (`invalid_args`);
  2. `one_write`;
  3. `needs`, with `Rules::private_to` (`forbidden`);
  4. the gate;
  5. pins (`invalid`, naming the entry);
  6. the store, mapped by T2's `script_failure`, with `op` and `path` of an `InBatch` kept in the row.
  `db.collections` is filtered, not checked.
- **Tests:** in `crates/clax-pack-run/src/host.rs` (`#[warn(clippy::disallowed_methods)]`), driving `Host::call` directly with no engine:
  - the 3.3 table as calls;
  - `data/users` is never covered;
  - a second batch gives `one_write`, after a first that succeeded and after one that failed;
  - every pinning case;
  - a replayed row answers without the store;
  - a different call at a place gives `replay_diverged`;
  - a batch made again under one `OpId` writes once;
  - `inner_seq` bounds.
  Run `just test-affected`.
- **Depends on:** step 1 (`needs` patterns), T2 (`script_failure`). It can start in parallel with T1.
- **Risk:** high. A new crate, the layering, Bazel, and the core of the contract's rules.

### T4: one library call, start to end
- **Goal:** `call_library` runs one call in a fresh sandbox and settles it exactly as 8.8 says.
- **Files:** `crates/clax-pack-run/src/call.rs` and `src/settle.rs`.
- **Interfaces:**
  - `call_library(…)` (section 2);
  - `struct LibraryCall<'a> { pack: &'a Pack, op: &'a str, args: Vec<Value>, now_ms: i64, seed: u32, limits: LibraryLimits }`;
  - `struct LibraryLimits(Limits)` with `validate()` (`max_calls <= 255`);
  - `struct LibraryOutcome { settled: Result<Value, HostError>, end: LibraryEnd, logs: Vec<String>, calls: Vec<CallRecord>, usage: LibraryUsage }`;
  - `enum LibraryEnd { Returned, Threw, Refused, OutOfCompute(ErrorKind), Unavailable, Diverged }`;
  - `struct LibraryUsage { cpu_us, busy_us, mem_peak_bytes, memory_bytes, wall_us }`.
- **What it does:**
  1. Builds the script: `Pack::library_body`, title `<pack>/lib.js`, `with_ops` of the five operations, `with_clax_error`, `with_determinism(now_ms, seed)`.
  2. Runs it on `sandbox`, with the T3 host.
  3. Settles:
     - a value passes `Operation::check_result`; no value with no error is `null`;
     - `ResultTooLarge` or a value `check_result` refuses is `invalid_result`;
     - a `HostError` code of `conflict` or `forbidden` passes through;
     - a code the operation declares passes through, not retryable;
     - a code it does not declare, a code in `CORE_CODES`, or `unavailable` is `invalid_result`, the message naming the code;
     - `Thrown`, `Syntax`, `CpuLimit`, `MemoryLimit`, `CallLimit` or `InvalidOps` is `provider_error`, the message keeping `(line N)`;
     - `Unavailable` is `unavailable`, retryable;
     - a divergence is `replay_diverged` whatever the script did.
     Messages are cut to 4 KiB.
- **Tests:** `crates/clax-pack-run/tests/call.rs` with `clax_bot_js::QuickJs` (a dev-dependency) and small `lib.js` texts, one test per row of the 8.8 table:
  - calling `clax.db.set` is a `TypeError`, settling `provider_error`;
  - an object made to look like a host error settles `provider_error`;
  - a `BigInt` return settles `provider_error`;
  - `while (true) {}` under a 1 ms CPU limit ends `OutOfCompute`;
  - the error line points into `lib.js`;
  - the clock is `0` and the seed `0`, with `Math.random()` equal to `seeded_random(0, 1)`.
  Run `just test-affected`.
- **Depends on:** T1, T3, and step 1's transform.
- **Risk:** medium. Each row of the settlement table needs its own test.

### T5: the case runner and the 7.4 comparison
- **Goal:** a case is run on a fresh scratch store seeded from it and judged by 7.4's exact equality; the board cases pass.
- **Files:**
  - `crates/clax-pack/src/verdict.rs` (pure: `json_equal`, `documents_diff`, `judge_case`);
  - `crates/clax-pack-run/src/case.rs`.
- **Interfaces:**
  - `clax_pack::json_equal(a: &Value, b: &Value) -> bool`: numbers as `f64`, objects key-set equal, `null` is not missing;
  - `clax_pack::Verdict { status: Passed | Failed | Inconclusive, expected, got, documents: DocsDiff, why }`;
  - `clax_pack::judge_case(case, observed: &Observed) -> Verdict`;
  - `clax_pack::Observed { outcome: Result<Value, (String, String)>, documents: Store, logs, inconclusive: Option<String> }`;
  - `clax_pack_run::run_case(sandbox, pack, case, limits) -> Observed`, which runs an inconclusive case once more;
  - `clax_pack_run::run_cases(sandbox, pack, names) -> Vec<(String, Verdict, Observed)>`.
- **Tests:**
  - in clax-pack: equality rules (`1 == 1.0`, key order, `null` against missing) and diff shapes;
  - in `crates/clax-pack-run/tests/board.rs`: the reference's board pack (step 1's fixture) passes both cases;
  - a copy whose `needs.db.read` lacks `columns` fails `move-to-doing` with `got error forbidden`, and passes a case written with `expect.error: "forbidden"`;
  - a case whose expected documents differ reports the difference;
  - `documents: "unchanged"` holds after a refused call.
  Run `just test-affected`.
- **Depends on:** T4.
- **Risk:** medium. The fixture comes from step 1, and the comparison must match 7.4 to the letter.

### T6: `clax pack test`
- **Goal:** the command runs a pack's cases and reports them as section 6 says.
- **Files:**
  - `crates/clax-commands/src/lib.rs` (`Env.pack_test`);
  - `crates/clax-commands/src/commands/pack.rs` (step 1's file: `PackCmd::Test`);
  - `crates/clax-cli/src/main.rs` and a small `crates/clax-cli/src/pack_test.rs` that builds a current-thread tokio runtime with timers and calls `run_cases` with `clax_server::bot::sandbox()`;
  - `crates/clax-cli/Cargo.toml` (`clax-pack-run`);
  - `crates/clax-cli/tests/pack_test.rs` and `tests/integration.rs`;
  - `docs/usage.md` (beside `clax bot surface`, `:225`).
- **Interface:** `pub pack_test: fn(&clax_pack::Pack, &[String]) -> Vec<(String, clax_pack::Verdict, clax_pack::Observed)>` on `Env`.
- **Tests:** CLI tests over the board fixture in a temp directory:
  - both pass (exit 0, last line `2 passed, 0 failed, 0 inconclusive`);
  - the needs-narrowed copy fails (exit 1, `FAIL`, `forbidden` named);
  - `--json` shape;
  - `--case` selects;
  - a pack `check` refuses is reported as `check` reports it;
  - no home is read or made (as `bot_surface.rs:664`).
  Run `just test-affected`.
- **Depends on:** T5 and step 1's `pack` command.
- **Risk:** low-medium. The new parts are a seam in `Env` and an async runtime inside a command.

### T7: the library's own compute line
- **Goal:** a library call's usage becomes a usage row on a line of its own.
- **Files:**
  - `crates/clax-store/src/credits.rs` (`LINE_LIBRARY_COMPUTE = "library.compute"`, and `compute_qty` moved here from `crates/clax-bot/src/run.rs:1044-1050`, re-exported there);
  - `crates/clax-store/src/migrations.rs` (the next free number, seeding the line at `script.compute`'s price and margin, `INSERT OR IGNORE`);
  - `crates/clax-bot/src/script.rs:583-590` (import);
  - `crates/clax-pack-run/src/call.rs` (`LibraryUsage::metered(ks) -> Metered`).
- **Tests:** the migration seeds the line, `compute_qty` is unchanged, and `metered` charges memory at `max(memory_bytes, mem_peak_bytes)`. Run `just test-affected`. The usage row is written by step 3's provider.
- **Depends on:** nothing for the line. `metered` comes after T4.
- **Risk:** low. The one risk is the migration number racing another branch.

### What may be done at the same time
- T1, T2 and T7 (its line and migration) share no file.
- T3 may start once T2's function exists, alongside T1.
- T4, T5 and T6 are in sequence.

## 9. Questions for the owner

- **Q1. Which code does `DocPinRequired` reach a script with?** I recommend `conflict`. `db.set` declares it (crates/clax-bot/src/clax.d.ts:153); HTTP's `if_version_required` is declared nowhere on ClaxBot's surface; and for a library it means another writer created the document first. The alternative is `invalid`.
- **Q2. Does the compute line land with step 2 (T7) or with step 3, where a run first bills it?** I recommend step 2, since the design lists it in step 2's row and the cost is small.
- **Q3. 8.6: should an unpinned `set` be create-only?** I recommend making the reference say so (section 7, item 1). The store already behaves this way, and it is the safer rule.
- **Q4. Is a pin taken from the arguments allowed?** That is an `update` or `delete` of a document the call did not read. I recommend yes (section 7, item 2). The alternative is to refuse it `invalid`.
- **Q5. Should `clax pack test` exit 1 when a case is only inconclusive?** I recommend yes, with the JSON telling the two apart. The alternative is a distinct exit status, which no other clax command uses.

## 10. As built

All seven tasks are built. Where the code departs from sections 1 to 9:

- **T1** as planned (`Script::clax_error`, `with_clax_error`, `ScriptError::code`, the prelude's `claxError`), on both engines. Since a78380b3e a script's `clax` has no `clax.error` and `Script::clax_error`, `with_clax_error` and the prelude's `claxError` are gone: a library's `clax.error` is the library service's (`crates/clax-bot-sandbox/src/service.js`).
- **T2** as planned: `clax_store::docs::script_failure` is the one mapping, `DocPinRequired` reaches a script as `conflict` (Q1 as recommended). A body over the size limit became its own error, `CoreError::DocTooLarge`, so the mapping matches it by variant rather than by message, and the fake host refuses an unpinned `db.set` of an existing document as the daemon does.
- **T3.** `args_hash`, `batch_writes` and `batch_answer` moved from clax-bot into clax-store, so a model's `db.batch` and a library's hash and check their writes through one code. `LibraryDocs::batch` takes the inner call's identity (`InnerWrite`) and the gate, and is the one place that answers a batch already applied under its operation ID before anything could refuse it, and asks the gate inside the write's transaction. Since 2bccf57f5 it goes through `clax_store::landed::app_write`, and the store's record is `AppData::applied`, which replaced `applied_batch`.
- **T4.** `LibraryEnd` gained `Interrupted`: a failure of the documents, the journal or the gate after a call's batch reached the store settles `unknown_outcome`, not retryable, and the caller runs the same call again over the same journal; before the write it stays `unavailable`, retryable (18bf89ab6: the earlier `unavailable` let a caller re-read and write twice). A cancel after a write of the call's tree reached the store, or a call made again that runs out before the write its earlier attempt may have landed, is also interrupted (3a4a39876). A library call's CPU is bounded by the run's script CPU setting where that is lower (db0185488); since 5c4ff80d7 one step's library calls share the CPU limit of the step's own script (`StepCompute`), and a call made with nothing left settles `provider_error` unrun. Calls of other packs' libraries (`call_library_at`, step 4's T5) share the outer call's limits.
- **T5** as planned. `db.query` pages through every match up to `MAX_UNLIMITED_QUERY_BYTES` and refuses `too_large` past it (Q4 of step 4's plan), so the example's work-in-progress limit holds past one page; a negative `if_version` or list `limit` is `invalid_args`.
- **T6** as planned; an inconclusive case exits 1 (Q5 as recommended). The case's logs are printed under it. Since 7254d0826 each case runs in a fresh library service. A run kept no library log; since 0c2ddcc1f a call's trace (`clax_pack_run::trace_seq`) keeps the library's console lines, its compute and the short form of its inner calls, which the step view shows the run's person and the clax's admins (readers see the inner calls' operations and outcomes alone).
- **T7** built after the rest (af4a59d11), differently: each pack has its own line, `library.compute.<pack>`, priced by its own cost line, else `library.compute`'s, else `script.compute`'s (`clax_store::credits::fallback_line`). No migration seeds a line, so with none made a run costs what it did. A call of another pack's library is charged on the outer pack's line. Why a line per pack rather than the plan's one: reason not recorded.
- **Not in the plan.** A script's parse runs on a thread whose stack is sized from its text (crate `clax-stack`, 83761b3d6), since oxc recurses once per level of nesting with no bound and a deep script aborted the process. A first scan that bounded nesting (`clax-js-nesting`) was removed: it refused scripts oxc takes and let others overflow. Parses over `clax_stack::SMALL` run one at a time (3494a27a2). On wasm32 the parse ran where it was (record 9617e39b); since afe2944c0 the Worker parses in a wasm module apart (`crates/clax-checker`), and a text too deep for it is refused instead of trapping the Worker. Under determinism the sandbox's `performance` is frozen and the Worker's `crypto` is removed (d51186858). `LIBRARY_RUNTIME` is 6 since 7254d0826.
- **Since 7254d0826** a library runs in the clax's library service, one per execution of a step's script (`clax_bot::library::StepServices`; `Sandbox::serve`, `crates/clax-bot-sandbox/src/service.js`; QuickJS `crates/clax-bot-js/src/service.rs`; the Worker's `LoaderService`): the first library call starts it, every library the run binds is loaded once as an ES module with its own `clax`, later calls (dependencies' included) are invoked on it, and it is closed when the script ends. Its memory is a cache, never the record. There is no sandbox per call; `Script::nests` and `Script::body_checked` are gone, and `Script::serves` marks a script that may start a service. On the Worker a chain is at most two isolates, the script and its service, and a script's room is 1, or 2 when it may start one (`crates/clax-worker/src/sandbox/budget.rs`).
- **Left out:** nothing of the plan. A library's `console.log` lines were not kept by a run until 0c2ddcc1f (T6 above).
