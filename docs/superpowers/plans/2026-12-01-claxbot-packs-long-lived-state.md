# Long-lived state (`kept`): implementation plan

Design: `docs/superpowers/specs/2026-11-30-claxbot-packs-design.md`, section 5, "What a run is bound to" (lines 654-745). Exact rules: `docs/superpowers/specs/2026-11-30-claxbot-packs/pack-api.md`, section 13 (lines 2001-2210), with 14.1 items 32 to 36 and 14.2. The owner has decided: build it as designed, with the names `state` and `kept`. Run state (`state`) is defined by section 17 of `docs/superpowers/specs/2026-11-19-claxbot-browser-design.md`, which is only on the branch `claxbot-browser-run` (pull request 144, not merged). This milestone does not depend on it: `kept` holds JSON values only, and section 8 says what to add when pull request 144 lands.

## 1. Globals and host calls, as the code has them

- **The prelude.** `crates/clax-bot-sandbox/src/prelude.js:5` is one function, `prelude(ops, call, log, done, options)`.
  - It builds `clax` from `ops` (lines 120-140): one null-prototype namespace per segment and one function per operation, each calling the native `call(op, json)` (lines 77-95).
  - `options` carries only `maxCallArgsBytes`, `nowMs` and `seed` (line 35, lines 214-238; the contract is at `crates/clax-bot-sandbox/src/lib.rs:743-785`).
  - `lockdown`, `start` and `settle` are returned at lines 282-287.
- **`Script` and `Determinism`** (`lib.rs:150-230`): a title, the code, an optional `Determinism { now_ms, seed }`, and `ops: Option<Vec<String>>` (the operations the script's `clax` has, checked by `validate_ops`, `lib.rs:376-430`).
- **QuickJS** (`crates/clax-bot-js/src/lib.rs:870-910`) evaluates `PRELUDE` and passes it the options. Its native `call` (lines 1037-1130) refuses an operation not in `op_set` ("no operation"), and counts `calls_made` against `max_calls`. The call past the limit stops the script uncatchably (`Stop::Calls`, lines 1066-1072; the contract is at `lib.rs:97-100`).
- **The Worker** does the same in `crates/clax-worker/src/sandbox/driver.js`:
  - `opSet` is built from `job.ops` (lines 146-147); `call` refuses an operation outside it (line 190) and counts against `job.maxCalls` (lines 192-199).
  - The prelude's options are built at lines 329-333.
  - The job is written by `job_json` (`crates/clax-worker/src/sandbox/mod.rs:385-405`), which already carries `maxCalls`.
- **The run loop** (`crates/clax-bot/src/script.rs:396-490`):
  - It builds `ops` from `RunSurfaces::operations` (`crates/clax-bot/src/registry.rs:436-449`: every operation of every binding's definition), plus every operation the step's journal holds (`script.rs:420-428`).
  - It makes `Script::new(..).with_ops(..).with_determinism(..)` (`script.rs:484-486`).
  - `StepHost::ask` (`script.rs:214-310`) numbers each call, compares it with the journal entry at its place (`replay_diverged`, lines 240-252) and hands it to `dispatch` (`crates/clax-bot/src/surface.rs:1599-1645`).
  - `dispatch` routes by the first segment to the binding of that surface, else to `clax` (`route`, `surface.rs:650-664`), checks the arguments against that surface's definition, and performs and journals the call (`perform`; `Claim::record`, `surface.rs:865-900`).

**So host calls are restricted to declared operations,** twice over. The sandbox refuses a name outside its operation set, and the run loop refuses an operation no binding's definition has.

**Recommendation: a core surface named `kept`.** It is neither an operation of Clax's own surface nor `runs` or `content`.
- **The surface and its provider.** Add `"kept"` to `CORE_SURFACES` (`crates/clax-surface/src/check.rs:21`) so no host may register it. Its definition, by `Author::Clax`, declares `kept.read(parts)` and `kept.commit(parts, versions, values)`. Its provider lives in `clax-bot`, and a run started on a state has one binding of it, with scope `{"artifact": <ID>, "name": <state name>}`.
- **What it gets from the existing machinery, unchanged:** argument checks, journaling, replay, the binding stored on the run ("a run records the state it was started on"), and a `kept` field in the step's payload (surfaces other than `clax` add fields under their own name; see `STEP_FIELDS`, `check.rs:41-64`).
- **Why not Clax's surface:** its operations would become `clax.kept.read` and `clax.kept.commit`, which every run would see and could call without `fn`, and which `clax.d.ts` would declare to the model.
- **The two operations do not appear on `clax`.**
  - The run loop leaves the `kept` binding's operations out of `Script::ops`, and out of the journal's names at `script.rs:420-428`.
  - `Script` gains `kept: Option<String>`, the snapshot's JSON text. When it is set, each sandbox adds the constants `KEPT_READ = "kept.read"` and `KEPT_COMMIT = "kept.commit"` to its operation set (QuickJS `op_set`, the Worker's `opSet`) and passes `options.kept` and `options.maxCalls`.
  - The prelude, given `options.kept`, defines the frozen global `kept` and its `update`, which reaches the host through the captured `call`.
- **What it means for the prompt.** The `kept` binding is left out of `declare const clax` (`declaration_of`, `crates/clax-bot/src/prompt.rs:596-626`; `render_clax`, line 726 on; `render_other`, line 525). A run with the binding gets a fixed piece instead: `declare const kept: { readonly [part: string]: unknown; update<T>(part: string, fn: (value: unknown) => T): Promise<T>; update<T extends unknown[]>(parts: string[], fn: (values: unknown[]) => T): Promise<T>; }`, plus a rules paragraph. Runs without the binding read exactly what they read today, and their goldens do not change.

## 2. Journal and replay

- **The journal.** `bot_calls` (`crates/clax-store/src/migrations.rs:1599-1610`) keys a call by `(run_id, step_n, seq)` and holds `op`, `args_hash`, `ok` and `result_json`.
  - `CallEntry::op_id()` (`crates/clax-store/src/bot_runs.rs:3373-3378`) is `bot:<run>:<step>:<seq>`, with the digest `<op>:<args_hash>`.
  - A write to the artifact's store runs as `app_write_begin` (the journal's answer, or the guard), then the write under the operation ID, then `journal_app_write` (the guard again, then the entry) (`bot_runs.rs:2836-2880`; the use at `crates/clax-server/src/bot.rs:745-824`).
  - The artifact store's `with_write_tx` (`crates/clax-store/src/app_data/mod.rs:367-416`) answers a repeated operation ID from `applied_ops`, and answers `key_reused` when the same ID comes with another digest.
- **The loop is replay-safe on one condition:** a `kept.read` answer reaches the script only once it is journaled.
  - In a step executed again, each read is answered from the journal, so `fn` gets the same values, the commit has the same arguments, and its entry (or `applied_ops`) answers as before. A new try after a conflict is a new pair of places.
  - The failure case: `Claim::record` only logs a failed journal write (`surface.rs:885-899`). Then attempt 2 reads fresh values, `fn` returns other values, and the commit at the same place, whose write may already have landed under that operation ID, answers `key_reused`.
  - **The fix:** `kept.read` journals itself (`Journal::Written`: it makes its entry with `Claim::entry` and writes it with `Store::record_bot_call`), and answers `internal` without values if the entry cannot be written.
- **The call limit.** Each try is two calls, both counted by the native `call`. The prelude does not know the limit today, and the call past it is uncatchable, so the check must come before the call.
  - Add `options.maxCalls` (QuickJS: `self.limits.max_calls`; the Worker: `job.maxCalls`).
  - The prelude counts every call it passes to `call`. The two counts agree: both natives count before checking the arguments, and the prelude only makes calls whose names are in the set.
  - Before each try, `if (maxCalls - made < 2)` the update rejects with the host error `conflict`.
- **Other replay inputs.** `fn` is synchronous. `Date` and `Math.random` are fixed for the step (`prelude.js:214-238`; the seed comes from `seed_of`, `script.rs:383-387`). So a step executed again calls `fn` as many times, with the same values.

## 3. Where long-lived state is stored

| | (a) Documents in a reserved collection | (b) New table in the artifact's own store (recommended) | (c) Main store beside `bot_runs` |
|---|---|---|---|
| Quota | Automatic: `write_in` counts `docs` (`app_data/mod.rs:1394-1404`, `MAX_DOCS` at `crates/clax-store/src/docs.rs:22`) | Change the count to docs plus parts, in the same transaction | Cross-store: the document count is in the artifact's store, so a check in one transaction is impossible and the two can race |
| Reachable by the page or the daemon's token | Yes, unless every read path filters a prefix: get, list, query, `doc_collections`, `copy_out`, export, `doc.write` audit records and `Event::Doc` | No: every `db` route reads `docs` only | No |
| Body rules | Bodies must be objects and at most 32 levels deep (`docs.rs:20`, `check_body` at `docs.rs:357`), against run state's 64 | Its own encoding | Its own |
| Artifact deleted | Removed with the store | Removed with the store (`LocalAppData` removes it; `AppDataHost::erase`, `crates/clax-http/src/app_data_host.rs:29-36`) | `delete_artifact_async` (`crates/clax-store/src/artifacts.rs:475-560`) must delete it |
| Fork, restore, draft copy | A draft's copy (`copy_out`, `app_data/mod.rs:1082-1116`) would copy it | Not copied (forks copy no data, `crates/clax-store/src/forks.rs:27-28`), untouched by a restore | Not copied |
| Hosted Worker | Nothing new | Nothing new: new `AppDataOp` variants reach the Durable Object through `AppData::apply` (`crates/clax-worker/src/app_data.rs:91-95`); the migration runs on open | The instance object grows with every clax's state |
| Commit and journal | Two stores | Two stores (as `db.set` is today) | One transaction |

Recommend **(b)**: artifact-store migration 3 (`crates/clax-store/src/app_data/migrations.rs`, a list of its own, currently 2 entries):

```sql
CREATE TABLE kept_parts (
    name TEXT NOT NULL,      -- the state's name (13.2)
    part TEXT NOT NULL,      -- one segment (13.4)
    json TEXT NOT NULL,      -- {"value": …}; room for "handles" later
    version INTEGER NOT NULL,-- from doc_seq, as documents' are
    updated_at TEXT NOT NULL,
    PRIMARY KEY (name, part)
);
```

## 4. A step's snapshot

- The document store keeps only a document's current version.
- A step's payload is written only at commit (`commit_bot_step_on`, `bot_runs.rs:2451-2500`), and an open step's row holds only `observed_json` (`observe_step`, `bot_runs.rs:2616-2648`). No limit caps a payload's size. On the Worker it is charged by size (`step_usage`, `crates/clax-bot/src/run.rs:1054-1071`).
- **Recommendation: copy the values.** Add the column `bot_steps.kept_json` (instance migration 73, after the pack tables' 72; renumber if another branch lands first).
  - At a script step's begin, the run loop takes the snapshot the row holds, or reads one, checks it, and writes it once with `Store::set_step_kept_once` (the first writer wins).
  - The commit sets the column to NULL, and the step's payload keeps only the parts' names and versions.
  - A crash between the read and the write leaves no call made, so the next attempt reads again with nothing to diverge from.
- **Keeping old versions was rejected.** It needs pins across two stores: rows in the artifact's store naming steps of the instance's, removed when the step commits or the run ends. On the Worker that means two Durable Objects, plus garbage collection after crashes.

## 5. Authority

**On main:**
- A run records `person` and `agent_grant` (`crates/clax-store/src/bot_runs.rs:208-250`).
- Every write is guarded inside its transaction by `check_bot_write_in` (`crates/clax-store/src/people.rs:2052-2087`): the person is live and has ClaxBot, and `bot_rights_in` (`people.rs:2674-2691`, the person's rights narrowed by the grant) allows the right type and action at the artifact.
- The right types are `clax-artifacts`, `clax-comments`, `clax-db` and `clax-ask` (`crates/clax-core/src/rights.rs:64-73`; actions at lines 37-41). `clax-db` carries a level (`Rights::db_level`, lines 584-599; `Level`, `crates/clax-core/src/db.rs:32-38`).
- `GrantCaller` (`people.rs:253-266`) is an agent's grant.

**Not on main:** `bot_cap_grants`, `runs_of:<key>` selector grants, `bot_runs.caps`, and the revoke that stops a run. All of these are in pull request 144's design, sections 4.3 and 4.4 and 11.2 (lines 264-375 and 1474-1529 there), and only on its branch. The zero-capability design it cites is on neither main nor that branch.

**Option A (recommended): reuse `clax-db` at `admin`.**
- **Who may start on a state:** someone whose run's rights give `clax-db` `write` at level `admin` or above on the artifact. The owner's own run, with no rights row, qualifies. `admin` because kept state lies outside the artifact's `db` rules, which only `admin` bypasses.
- **What is checked:** one check, `Store::check_kept_in(tx, person, agent_grant, aid)`, is what `check_bot_write_in` does plus that level test, made in four places:
  - the start, in the run's transaction;
  - the snapshot read;
  - the guard of `kept.read`;
  - both guards of `kept.commit`.
- **A child run** acts for the same person and grant, so the same check holds ("only if its parent could be"). No child-run operation exists yet.
- **Revocation** reaches a run in flight at its next call (`forbidden`), and what was committed stands. One write can land between the two guards, as the record on `crates/clax-server/src/bot.rs:745-824` already says of `db.*`.
- **Delete** takes the same right.
- **Cost:** it is coarse. Every state of the clax goes to whoever has `admin`, and a state cannot be granted by name.

**Option B: a new right type, `clax-kept`, with the actions `start` and `delete`.**
- Its locations are artifacts; state names could become locations later.
- It is in `clax:full`, not in `clax:collaborator` or `clax:reader`.
- It is checked by the same function.
- **Cost:** it changes the rights vocabulary everywhere (presets, the merge count of 86 in `rights.rs:20-21`, the rights shown to people, `invalid_rights` checks), and existing rights rows lack it.

**Recommendation: A,** with one function, `check_kept_in`, to replace with a gnap grant later. This goes to the owner before it is built.

## 6. Starting a run on a state

- **Thread runs** come from comments and sends: `start_run` (`crates/clax-server/src/routes/bot.rs:969-1014`) makes `Bindings::clax` plus any joined surfaces (`create_run_exclusive_bound`). There is no start message.
- **Surface-host runs** (`StartRunRequest`, `crates/clax-surface/src/wire.rs:972-1003`; the route at `crates/clax-server/src/routes/bot_surfaces.rs:205-350`) have no artifact, and `bind` is refused `not_yet` (lines 217-222). There is no artifact store to hold a state, and `parent_run` is set to `None`.
- **Dependency, stated plainly:** as designed, a run reaches long-lived state only through a start that names `kept`. That is build step 7 (a pack's agent on its clax, with `bind`) or step 8 (the page's `bot.start`). Neither exists on main.
- **What can be done on main:** build the whole mechanism and test it through the run loop, with runs made in tests with a `kept` binding.
- **Optional entry before step 7, for the owner to decide:** an instance setting (`crates/clax-store/src/bot_settings.rs`), off by default, that starts each thread run on the state `thread/<thread ID>`, only when its person passes the check. Follow-up runs on a thread would then share it.

## 7. What people are shown

- **The server.** `step_view` (`crates/clax-server/src/routes/bot.rs:1497-1578`) shows a script step's calls, logs, value and error. `for_reader` (line 1674) trims what readers see.
  - Add `kept: {name, began: [{part, version}], read: [{part, version}], committed: [{part, version, value}]}`, taken from the payload field the `kept` session writes.
  - Bound the committed values by `RunLimits::tool_result_bytes`, marked when trimmed.
- **The web.** `web/shell/src/bot/api.ts:108-114` (`BotStep`), `RunPanel.svelte`, `model.ts`, `run-panel.test.ts`.

## 8. Where section 13 of the reference cannot be built as written

1. **13.4, "a whole number from 1 that every commit of the part raises".** Versions come from the artifact's one sequence (`app_data/mod.rs:20-26`).
   - Proposed: "a whole number, above every version the clax issued before, that every commit raises".
2. **13.4, "A version a step still names is kept until that step is committed or its run ends".** The store keeps one version.
   - Proposed: "A step keeps the values it began with, with the step, until the step is committed".
3. **13.3 and 13.5: 50 parts of 64 KiB each.** A commit's values are one host call's arguments, bounded by `Limits::max_call_args_bytes` (256 KiB by default, `lib.rs:276-287`). Four full parts already exceed it.
   - Proposed: "the new values of one transaction, together, are at most one call's arguments (256 KiB by default)". The prelude checks this before calling and rejects with `invalid`.
4. **13.4, a snapshot of every part, with no bound.** That can be up to 5,000 × 64 KiB, about 320 MiB, beyond the script's memory (64 MiB by default; the Worker's isolate is 128 MiB).
   - Proposed: the bound is borrowed from `MAX_UNLIMITED_QUERY_BYTES` (32 MiB, `docs.rs:36`), and a step whose snapshot exceeds it fails `resource_exhausted` before its script runs.
5. **13.5, `conflict` when the calls cannot cover a try.** This needs `options.maxCalls`, which no sandbox passes today (`lib.rs:760-762`).
6. **13.5, "answered from the journal in the same order".** This holds only if `kept.read` is journaled before it answers (section 2).
   - Add: "`kept.read` answers only once its answer is kept".
7. **13.8, "checked at every call".** The snapshot read is not a call.
   - Add: "and when a script's snapshot is read".
8. **13.4, part names.** `__proto__` and `then` are valid segments. The snapshot must be built with `defineProperty` on a null-prototype object. A part named `then` makes `kept` a thenable.
   - Proposed: reserve `then` beside `update`.
9. **13.7, "people who may read a run see the parts".** Readers of the artifact see steps (`for_reader`), but they may not hold the right to the state.
   - Proposed: readers see names and versions; values go to those who pass `check_kept_in`.
10. **13.5, refusals.** `host_error` (`crates/clax-bot/src/host.rs:60-70`) passes through only `Invalid` codes. The store's kept errors must therefore be `Invalid` with the codes `conflict`, `invalid`, `quota_exceeded` and `forbidden`.

## 9. Tasks

**T1. The prelude's `kept` (both sandboxes).** Parallel with T2 and T3.
- **Goal:** a script given a snapshot has a frozen global `kept` whose `update` runs read, `fn`, encode and commit, with retries, inside the call limit.
- **Files:**
  - `crates/clax-bot-sandbox/src/prelude.js`, or a new `kept.js` spliced in at a marker line for scripts with a snapshot, the pattern pull request 144's section 17.5 uses (which also keeps within its 24 KiB budget for the prelude);
  - `crates/clax-bot-sandbox/src/lib.rs`: `Script::kept: Option<String>`, `Script::with_kept`, `KEPT_READ`, `KEPT_COMMIT`, and the documentation of `options.kept` and `options.maxCalls`;
  - `crates/clax-bot-js/src/lib.rs` (the options, and `op_set` plus the two names);
  - `crates/clax-worker/src/sandbox/{mod.rs,driver.js}` (`job_json` gains `kept`; `opSet`);
  - `crates/clax-bot-sandbox/src/conformance.rs`.
- **The prelude's rules:**
  - The frozen tree, deep-frozen.
  - `update` validates the part names (segment grammar; not `update` or `then`; each once; at most 50).
  - The check `maxCalls - made < 2` gives `conflict`.
  - `fn` returning a thenable is a `TypeError`.
  - The encoder walks the value and refuses with `invalid` and the path: a function, symbol, `bigint`, number JSON cannot hold, cycle, non-plain object, `$clax` member, depth over 64, or part over 64 KiB, and the total over the argument limit.
  - `undefined` deletes the part.
  - The answer is the values committed.
- **Tests:** conformance cases on both engines with a scripted host: success in two calls; one conflict then success (`fn` called twice); the call limit giving `conflict`; each refusal; the frozen snapshot; `__proto__` as a part name; no `kept` without a snapshot; `clax` without `kept.*`. Run `just test-affected`.
- **Depends on:** nothing.
- **Risk:** high. This is security-sensitive code that QuickJS and V8 must run identically, and it is a new encoder.

**T2. The artifact store's `kept_parts`.** Parallel with T1 and T3.
- **Goal:** reads and pinned, idempotent commits of parts, counted against the document quota, reachable by no `db` route.
- **Files:** `crates/clax-store/src/app_data/{migrations.rs (3), mod.rs, wire.rs, tests.rs}`.
- **Interfaces:**
  - `AppData::kept_read(name, parts: Option<&[String]>) -> Result<Vec<KeptPart { part, version: u64, json: String }>>`
  - `AppData::kept_commit(w: &WriteCtx, name, writes: Vec<KeptWrite { part, if_version: u64 /* 0 = absent */, value: Option<String> }>) -> Result<Vec<KeptPart>>` (through `with_write_tx`, versions from `next_version`, `conflict` if any pin fails, nothing written)
  - `AppData::kept_states() -> Result<Vec<KeptState { name, parts, bytes, updated_at }>>`
  - `AppData::kept_delete(name) -> Result<u64>`
  - `AppDataOp::{KeptRead, KeptCommit, KeptStates, KeptDelete}` and their replies
  - The quota counts `docs` plus `kept_parts` in `write_in` (`mod.rs:1394`) and in `kept_commit`.
- **Tests:** all or nothing; the same operation ID answered again; `key_reused`; the quota shared with documents; `doc_collections`, `copy_out` and list unchanged; the wire round trip. Run `just test-affected`.
- **Depends on:** nothing.
- **Risk:** low to medium (the quota count changes in `write_in`).

**T3. The step's snapshot, the binding, and the authority check.** Parallel with T1 and T2.
- **Files:**
  - `crates/clax-store/src/migrations.rs` (73: `ALTER TABLE bot_steps ADD COLUMN kept_json TEXT`);
  - `crates/clax-store/src/bot_runs.rs`: `KEPT_SURFACE = "kept"`; `StoredBinding::kept(aid, name)`; `Store::step_kept(run, n)`; `Store::set_step_kept_once(run, driver, n, json) -> String`; the commit and pruning clear the column;
  - `crates/clax-store/src/people.rs`: `Store::check_kept_in(tx, person, agent_grant, aid) -> Result<()>` (option A).
- **Tests:** store unit tests, including a revoked person or grant giving `forbidden`, and the migration tests. Run `just test-affected`.
- **Depends on:** the owner's answer on the grant.
- **Risk:** medium (a migration, and the commit path).

**T4. The `kept` surface in the run loop.** After T1, T2 and T3.
- **Goal:** the two host calls go through the journal, and the snapshot is taken at script start.
- **Files:**
  - a new `crates/clax-bot/src/kept.rs` (provider, definition, session; read with `Journal::Written`; commit by `WritePlan`; the payload's `kept` field);
  - `crates/clax-bot/src/host.rs`: `BotHost::kept_read`, `BotHost::plan_kept_commit`, with `FakeBotHost` implementing both;
  - `crates/clax-bot/src/script.rs`: the snapshot, `with_kept`, and leaving the kept operations out of `Script::ops` and the journal's names;
  - `crates/clax-surface/src/check.rs:21` (adds `kept`);
  - `crates/clax-server/src/bot.rs`: `ServerHost`, the guards using `check_kept_in`, and registering the provider in `driver()`, which the Worker shares.
- **Tests** (in `script_scenarios.rs`): two runs share a queue and each gets a different item; with `set_journal_fault` and `set_record_fault`, a step executed again writes once and calls `fn` as often; a revoked right gives `forbidden`; the snapshot is stable across attempts. Run `just test-affected`.
- **Risk:** high (replay across two stores).

**T5. The model's declaration and rules.** Alongside T4, once T3's binding constant exists.
- **Files:** `crates/clax-bot/src/prompt.rs` and its `standard` module; a new golden, `prompt.system.thread.kept.golden`; the reserved-names test at `crates/clax-bot/src/api.rs:504-520`.
- **Tests:** the existing goldens unchanged, and the new one. Run `just test-affected`.
- **Risk:** low to medium.

**T6. Starting on a state, and managing states.** After T4.
- **Files:**
  - `crates/clax-server/src/routes/bot.rs` (`start_run` binds `kept` when the owner's chosen entry applies and `check_kept_in` passes);
  - new routes `GET /api/artifacts/<ID>/kept` (names, parts, bytes) and `DELETE /api/artifacts/<ID>/kept/<name>`;
  - tests in `crates/clax-server/tests`.
- **Tests:** run with `just test-affected`.
- **Risk:** medium (authority).

**T7. The run panel.** Alongside T6.
- **Files:** `step_view` and `for_reader` (`crates/clax-server/src/routes/bot.rs:1497`, `:1674`); `web/shell/src/bot/{api.ts,RunPanel.svelte,model.ts,run-panel.test.ts}`.
- **Tests:** `just test-affected` and `just web-test`.
- **Risk:** low.

**When pull request 144 lands:**
- The kept encoder becomes its walker in "refuse" mode.
- Parts store `{"value", "handles"}`.
- The snapshot and `update` answers restore handles live.
- `step_view` redacts handles as `"<browser page>"`.
- Handles held in `kept` do not keep a session alive (its section 17.4).
- Its migration takes the next number.

## 10. T3 and T4 as built

Where the code departs from sections 1 to 9:

- **Authority is option A,** the owner's choice still open (question 1): `Store::check_kept_in` and `Store::check_kept` (`crates/clax-store/src/people.rs`), with a `status:needs-decision` record on them. The server adds, on a hosted daemon, that the run's document level there (`db_caller`, which holds an artifact beyond its person's reach to its share) is `admin`: one function, `clax_server::bot::kept_allowed`, asked at a run's start and by the host before each read and commit.
- **A commit's right is decided before its write.** Its journal row is written with no second check, and a failure once the write may have landed abandons the attempt (`Answer::abandoned`): the script is not answered, the tick fails, and the step made again is answered from the artifact's `applied_ops`. Since 2bccf57f5 the commit goes through `clax_store::landed::app_write`, the one path of every script write to an artifact's store, and `kept::CODE_UNJOURNALED` is gone.
- **A snapshot read that fails for a while** (a transient store error, `host::transient`, now answered `retryable`) fails the tick; only `forbidden`, `not_found`, a state or snapshot not as written, and `kept_too_large` end the run (`kept::ends_the_run`). `kept_too_large` is a snapshot at least the script's memory limit (`Limits::memory_bytes`), the one bound an existing limit yields.
- **`BotHost::kept_read(run, name, parts)` takes the run's row,** not an `OpCtx`: the snapshot read has no place. `BotHost::plan_kept_commit(cx, name, writes)` is as planned, its plan journaling `kept::committed_answer`.
- **The snapshot is the session's,** asked of every session by the script step (`StepSession::kept`, default `None`), not read by `script.rs` itself, which still names no surface. A snapshot the host refuses (not retryable) ends the run `failed` with its code (`forbidden`) before the script runs; a retryable failure fails the tick.
- **`bot_steps.kept_json`** holds the parts with their versions and JSON text (`[{part, version, json}]`), and the step's payload, under `kept`, holds `name`, `began`, `read` and `committed` as names and versions, no value (section 7's `committed` values are left to the owner's question 5).
- **No new bound.** The snapshot is bounded by the store, which keeps a state's parts within `MAX_UNLIMITED_QUERY_BYTES` together at each commit (`resource_exhausted`), so section 8 item 4 needs no check of the run loop's.
- **The registry** leaves the `kept` binding out of `RunSurfaces::operations` and `RunSurfaces::definitions`, so the prompt and its goldens are unchanged until T5 adds the declaration.
- **The start option** is `kept` on `POST /api/bot/runs` (`StartBody`, `routes::bot::start_run`): `invalid_name` for a name that is not a state's, `forbidden` for a sender the rule refuses, and the run made with bindings of version 2 (`clax`'s, the joins', then `StoredBinding::kept`). Every other send path passes none. On the hosted Worker the artifact store's kept operations exist (`AppDataOp::KeptRead`, `KeptCommit` reach the artifact's Durable Object through `AppData::apply`), so the option is not refused there.
- **A child run** has no operation yet; the rule is asked of the person and grant a child acts under, so it holds for a child exactly when it holds for its parent.

T5 and T6 as built:

- **T5:** a run with a `kept` binding reads, after the rest of its system prompt, the piece `src/kept.prompt.md` (`kept::prompt`, its bounds filled from `MAX_KEPT_PART_BYTES` and `MAX_BATCH`), and its pieces have one more, `kept` (`prompt::system_of`, `system_pieces_of`). A run without one is sent `system_prompt`'s text byte for byte (`prompt::kept` tests against every kind and web shape; the existing goldens are unchanged); the new golden is `prompt.system.thread.kept.golden`. The piece goes after the prompt rather than into `{declarations}`, so the prompt file and its slots are untouched.
- **T6:** `GET /api/artifacts/<id>/kept` (states with parts' names, versions and sizes, from `AppData::kept_index`; no value) and `DELETE /api/artifacts/<id>/kept/<name>`, both behind `clax_server::bot::kept_allowed`. A delete does not refuse runs on the state (the parts and the runs are in two stores, so no refusal could be atomic): their next read finds the parts gone. The instance setting for thread runs (section 6, question 2) is not built: the plan makes it the owner's to decide.

- **T7** (453082fab): a script step of a run on a long-lived state names the parts it began with, read and committed by version, and the run panel lists the clax's states (parts' names, versions and sizes) to whoever the kept route answers, with Delete behind a confirmation.

Left: the thread-run setting (question 2), and what section 9 lists for when pull request 144 lands.

## 11. Questions for the owner

1. The grant: A, `clax-db` at `admin`, or B, a new type `clax-kept`? Recommend A.
2. Should thread runs start on `thread/<thread ID>`, behind an instance setting that is off by default, before step 7? Recommend yes.
3. Bound the snapshot at 32 MiB, borrowed? Recommend yes.
4. Bound a transaction's values by one call's arguments (256 KiB)? Recommend yes.
5. Should readers of a run see part values? Recommend names and versions only.
6. Who deletes a state: those who pass the same check; no expiry for now?
7. Reserve `then` as a part name? Recommend yes.
