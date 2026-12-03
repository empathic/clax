# Plan: ClaxBot packs, step 6: tests run in the publish

Contract: `docs/superpowers/specs/2026-11-30-claxbot-packs-design.md` section 5, "Cases: tests and evals" and "A pack after its first day" (the upgrade row); `docs/superpowers/specs/2026-11-30-claxbot-packs/pack-api.md` 9.2. Build order row 6. Done when: a publish with a failing test is refused with the failing cases, and the previous version stays current.

Built on:
- step 2's `clax_pack_run::run_cases(sandbox, pack, names) -> Vec<(String, Verdict, Observed)>`. It runs an inconclusive case (CPU, memory, unavailable) once more and judges by reference 7.4.
- step 3's version hook:
  - `clax_core::packs::VersionCheck`, called by `record_version_locked` (`crates/clax-store/src/artifacts.rs:1937-1990`) for publish, ClaxBot's `draft.publish`, create, restore, drafts, live snapshots and pushes, and by `fork_artifact_async` (`crates/clax-store/src/forks.rs:99-160`);
  - `CoreError::PackRefused`;
  - the server's `PackCheck { settings, tests: Option<Arc<dyn PackTests>> }`, whose `tests` this step fills;
  - the per-call `Gate`.
- step 4's dependency calls, when a pack's cases call another pack (a case of `sprints` that calls `board.move`).

## 1. Where the tests run

- `PackCheck::check(tree)` (step 3, T3) first runs step 1's static checks. Then, for each pack of the tree in dependency order (dependencies first), it asks the results table for `(hash, clax_pack, build)`:
  - `passed`, or `accepted` for this artifact: nothing to run;
  - `failed`: refuse at once with the kept report. The same pack on the same build fails the same way (reference 7.4 runs on a scratch store, clock `0`, seed `0`);
  - nothing kept, or `inconclusive`: run the suite (`PackTests::run`), keep the result, and decide.
- **Per-version vs per-pack.** The refusal names every pack that failed and every case. A version passes only when all its packs pass (9.2). A pack with no `cases/` passes with an empty report, kept like any other.
- **Where, under which lock.**
  - The suite runs inside `record_version_locked`, under the artifact's content lock, before any content or transaction is written.
  - A refused version therefore writes nothing, and the previous version stays current, page and pack together. That is the design's "(owner)" rule.
  - The store's worker pool grows while one holds a long check (`crates/clax-store/src/exec.rs:660-700`).
  - Two publishes of one artifact wait on each other, as they would conflict anyway.
- **A warm path.** The publish route (`crates/clax-server/src/routes/artifacts.rs:1569`) and `plan_publish` (`crates/clax-server/src/bot.rs:886-1014`) may call `PackTests::warm(tree)` before entering the store, outside its lock and pool. That fills the results table so the hook finds hits. This is an optimisation: the hook alone is correct.
- **Fork, restore, push.**
  - Fork and restore re-check a hash that was published before. Its result is kept (same hash, same build), so they cost a lookup.
  - On a new build they run the suite, as an upgrade does (section 6).

## 2. The refusal's shape, and how each channel reports it

`CoreError::PackRefused { code, message, detail }`; the HTTP mapping (step 3, T2) merges `detail` into the error object.

```json
{"error": {
  "code": "tests_failed",
  "message": "packs/board: 1 of 2 tests failed (move-to-doing)",
  "packs": [{
    "pack": "board", "hash": "sha256:…", "build": "0.7.1+lib.3+quickjs",
    "cases": [{
      "name": "move-to-doing", "test": "board.move", "status": "failed",
      "expected": {"result": {"id": "c1", "column": "Doing"}},
      "got": {"error": {"code": "wip_limit", "message": "…", "line": 31}},
      "documents": {"missing": [], "unexpected": [], "differ": [{"path": "cards/c1", "expected": {…}, "got": {…}}]},
      "logs": ["…"]
    }]
  }]
}}
```

- **`tests_failed`**, HTTP 400. At least one case failed. The cases that passed are not listed, only counted in `message`.
- **`tests_inconclusive`**, HTTP 409. No case failed and at least one stayed undecided after its second run.
  - Each such case has `status: "inconclusive"` and `why` ("ran out of CPU (2000 ms) twice", "the suite outlasted 60 s").
  - The error adds `accept: {method: "PUT", path: "/api/artifacts/<aid>/pack-tests/<hash>"}` (section 4).
  - 409 says "the state must change first", and it is what a publish of a stale version gets.
- **Bounds.** Each `expected`, `got` and document body is cut to 4 KiB, and at most 16 cases a pack are listed (`"more": n`). The whole `detail` stays under 64 KiB.

| Channel | How the refusal reaches whoever published |
|---|---|
| Publish route, `PUT /api/artifacts/<id>` and create | The error object above; `crates/clax-http/src/error.rs` maps `PackRefused` |
| MCP `publish` tool (`crates/clax-mcp/src/tools.rs:2161-2168`) | `render::client_error` passes the API's error object through `error_object` unchanged (`crates/clax-mcp/src/render.rs:224`). The agent reads `code`, `packs[].cases[]` |
| ClaxBot `draft.publish` (`crates/clax-server/src/bot.rs:938-1000`) | `HostError(code, text)`. The text is one line per failing case: `board/move-to-doing: expected result {…}, got error wip_limit (lib.js line 31); differs cards/c1`. Cut to 4 KiB. The model's script catches it by `e.code` and fixes the draft |
| Git push (`crates/clax-store/src/pushes.rs:198-235`) | The commit is refused as one whose `clax.json` is invalid is: `version.push_refused` with `reason` `tests_failed` or `tests_inconclusive` and the `detail` (cut to 16 KiB) in the record. The next publish gets `push_refused` naming the commit. The pusher's `git push` itself succeeds, as it does for every refusal today |
| Restore, fork, drafts | Their routes answer the same error object |

**`draft.publish`'s declared codes.**
- `crates/clax-bot/src/clax.d.ts:137` declares `conflict`, `already_published`, `forbidden` and `invalid`. A code a surface does not declare still reaches the script.
- The model learns codes from the declaration, so add `@throws tests_failed @throws tests_inconclusive` (Q2). That changes `src/api.d.ts.golden`, `src/api.web.d.ts.golden` and every `src/prompt.system.*.golden`. One rewrite with `CLAX_UPDATE_GOLDEN=1`, reviewed.

## 3. The time budget

- A publish request has `publish_timeout` = 120 s (`crates/clax-http/src/state.rs:195`, `:520`), which is not a setting.
- **Per case:** step 2's library limits, 2 s of CPU by default (`crates/clax-bot-sandbox/src/lib.rs:248-288`). Running out is inconclusive, never failed.
- **Per suite:** an environment setting, `pack_tests_ms`, defaulting to 60,000 and capped at `publish_timeout − 30 s`. It is checked between cases on the server's injected clock (`AppState`'s `Clock`, `crates/clax-core/src/working.rs`).
  - The cases not started when it is spent are inconclusive ("the suite outlasted 60 s"). They run again first at the next publish; the results of cases that did run are kept per case.
  - So a busy machine delays a publish and never fails a pack (9.2).
- **Tests of the rule** use a `ManualClock` that a fake `Sandbox` advances per case. No sleep and no wall-clock assertion (AGENTS.md, timing rules).
- **ClaxBot's `draft.publish`** runs under the step's own limits, not `publish_timeout`. The same `pack_tests_ms` applies, so one rule decides both.

## 4. Results by pack hash, Pack API version and Clax build, and "publish anyway"

- **The build.** `crates/clax-server/src/lib.rs:143` has `VERSION = env!("CARGO_PKG_VERSION")` (`0.7.1`, `Cargo.toml:67`). No commit hash is built in. A library's behaviour depends on the sandbox's prelude, the settlement rules and the engine, which change between builds that share a version. So:

  ```rust
  // crates/clax-pack-run/src/build.rs
  /// Raised by hand with any change to what a library observes: the prelude's library
  /// options, settlement, the five db operations' checks. A test pins the SHA-256 of
  /// prelude.js and library.d.ts, so a change to either fails until this is raised.
  pub const LIBRARY_RUNTIME: u32 = 1;
  pub fn build_key(engine: &str) -> String  // "0.7.1+lib.1+quickjs", "+worker" on the Worker
  ```

- **The new migration** (the next free number on main; step 3's migration lands first):

```sql
CREATE TABLE pack_test_results (
  hash TEXT NOT NULL, clax_pack TEXT NOT NULL, build TEXT NOT NULL,
  status TEXT NOT NULL CHECK (status IN ('passed', 'failed', 'inconclusive')),
  report_json TEXT NOT NULL,             -- the cases' verdicts, as section 2 shows them
  ran_at TEXT NOT NULL,
  PRIMARY KEY (hash, clax_pack, build)) WITHOUT ROWID;
CREATE TABLE pack_test_acceptances (     -- "publish it anyway", by the person who answers for the clax
  artifact_id TEXT NOT NULL REFERENCES artifacts(id) ON DELETE CASCADE,
  hash TEXT NOT NULL, build TEXT NOT NULL,
  by TEXT NOT NULL, accepted_at TEXT NOT NULL,
  PRIMARY KEY (artifact_id, hash, build)) WITHOUT ROWID;
```

- **Results** are not per artifact: a hash's result depends only on its files and the build. A pack copied to another clax finds its result.
- **A failed result is kept, not retried.** A test with the same files on the same build is deterministic.
- **Inconclusive results are retried** at every publish until decided.
- **Results are never pruned in this step:** a row is about 1 KiB to 64 KiB, one per hash and build.
- **"The person may publish it anyway"** (9.2) is a decision about one hash on one build for one clax, taken by whoever approves packs there. It is not an argument any publisher passes.
  - `PUT /api/artifacts/{aid}/pack-tests/{hash}` with an empty body records an acceptance.
  - It is refused for agents (403 `not_for_agents`), pages (`not_for_pages`) and non-approvers (`admin_only`), and from another origin (`forbidden_origin`), exactly as step 3's approval routes are, reusing `approver` (`crates/clax-server/src/routes/permissions.rs:91-118`).
  - It answers 409 `not_inconclusive` when the kept result for this build is `passed` or `failed`.
  - It is recorded in the audit as `artifact.update {pack_tests: {hash, build, accept: true}}`.
  - After it, the next publish of that hash on that build passes the hook, whoever publishes. It is added to `clax_http::agent::ROUTES` and the contract's route table (`crates/clax-server/src/routes/guards.rs:2205-2352`).
- The web shell shows it in step 3's pack dialog, as "Tests could not be decided: publish anyway", when the latest publish answered `tests_inconclusive`.

## 5. Approval and tests

- Every published hash has passed, or was accepted as inconclusive, on the build that published it. So approval (step 3) never needs to run tests.
- The approval screen shows the kept result for the hash on this build beside its needs.

## 6. A new build

The design: "a new build runs [the tests] before it serves anything … A pack that still fails on a build already serving has no earlier version to fall back on, and is out of force until a passing version is published." With no startup stall and no wall-clock test, the smallest correct version is **on demand, at the gate**:

- **The gate** (step 3, `ServerLibraryEnv::gate`) gains a fourth check for the pinned hash on this build's key:
  - `passed`, `accepted` or `inconclusive`: the call goes on. Inconclusive never fails a pack.
  - `failed`: `forbidden` "this pack's tests fail on this build of Clax; publish a version whose tests pass", reason `pack_tests_failed`. It is journaled as the call's outcome, as a withdrawal is.
  - Nothing kept: run the suite now, single-flight per `(hash, build)` (a map of in-flight suites in `ServerLibraryEnv`), keep the result, then decide as above.
    - The first call after an upgrade pays for the suite once. The pack's library has not served anything on the new build before its tests have run.
    - The suite needs no store lock: it runs on scratch stores.
- **Binding** (step 3, `Store::packs_in_force`) leaves out a hash whose result on this build is `failed`, so new runs do not bind it ("out of force").
- **Warm-up, optional and cuttable.** At driver start (`crates/clax-server/src/bot.rs:1321`, `start_driver`), a background task runs, one at a time, the suites of every in-force hash with nothing kept for this build. It runs at low priority after the driver has queued its runs. It only makes first calls cheaper, so the step is correct without it.
- **"On a person's own Clax before the upgrade is taken; on a hosted Clax by the operator before a deploy"** needs an upgrade command or a deploy gate that runs the new build's tests against the old home. Neither exists (`clax update` does not run tests), so it is left out of this step (section 7, item 3).
- **Tests of section 6:**
  - a store seeded with a `passed` result under build `A`, opened as build `B` with a fake runner answering `failed`: the gate answers `forbidden` `pack_tests_failed`, and the pack is not bound;
  - the same with `passed`: the call goes on and the result is kept once, with two concurrent first calls running one suite.
  - The build key is injected; nothing sleeps.

## 7. Where the design or the reference cannot be built as written

1. **9.2, "it is run once more, and if it still cannot be decided the publish is refused … and the person may publish the version anyway".**
   - A publish by an agent, by ClaxBot or by a push has no person present to decide. The decision is about the pack's hash, not one request.
   - Proposed wording: "…the person who answers for the clax may accept the undecided result for that hash on this build; after that, a publish of the hash passes."
2. **9.2, "Kept by hash, API version and Clax build".**
   - The hash already covers `pack.json`, so the API version is redundant in the key. It stays, as the design asks.
   - "Clax build" is not identified anywhere in the code, and `CARGO_PKG_VERSION` is shared by builds whose libraries behave differently. Proposed: "…the Clax build: its version and the revision of its library runtime, which a change to what a library observes raises."
3. **Design, "A pack after its first day", the upgrade row: "a new build runs them before it serves anything: on a person's own Clax before the upgrade is taken".**
   - No upgrade path runs anything before the new build starts.
   - Proposed: "A new build runs a pack's tests before its library answers a call on that build: at the pack's first call, or earlier in the background. A pack that fails is out of force on that build until a passing version is published. Running the tests before an upgrade is taken is later work."
4. **9.2, "a suite that outlasts the time a publish may spend on tests (environment)".**
   - `publish_timeout` is 120 s and not a setting (`state.rs:520`), and an HTTP publish that outlasts it is answered as a timeout while the store goes on.
   - Proposed: add "…at most 30 s less than the publish's own deadline".
5. **Design, "Cases": "A version is published only when its packs pass" against drafts.**
   - A draft's version is a version (`crates/clax-store/src/drafts.rs:205`), so a failing test refuses an agent's draft too.
   - That is consistent, and it is how an agent sees the failure before it publishes. Say so: "Drafts are versions: their packs' tests run too."
6. **Reference 9.2 and the hosted Clax.**
   - The Worker runs library scripts in its own engine. With step 3's recommendation it refuses versions that list packs (`packs_unavailable`), so no test runs there.
   - When it is built, its results carry the `+worker` build key and are never shared with the native engine's.
7. **The Pack API reference names no error object for a refused publish.**
   - Add section 2's `tests_failed` and `tests_inconclusive` shapes to 9.2.
   - Add `tests_failed`, `tests_inconclusive` and `pack_tests_failed` to 11.3's list.

## 8. Tasks

### T1: the results tables and the build key
- **Goal:** results are kept by `(hash, clax_pack, build)`, and acceptances by artifact, hash and build.
- **Files:** `crates/clax-store/src/migrations.rs` (one migration, `Mark::Table("pack_test_results")`); new `crates/clax-store/src/pack_tests.rs`; new `crates/clax-pack-run/src/build.rs`.
- **Interfaces:**
  - `Store::pack_test_result(hash, api, build) -> Option<TestResult>`;
  - `Store::keep_pack_test_result(&TestResult)`, which replaces only `inconclusive`;
  - `Store::accept_pack_tests(audit, aid, hash, build, by) -> Result<()>` (`not_inconclusive`);
  - `Store::pack_tests_accepted(aid, hash, build) -> bool`;
  - `clax_pack_run::{LIBRARY_RUNTIME, build_key}`.
- **Tests:**
  - migration tests;
  - `failed` is never overwritten, `inconclusive` is;
  - an acceptance needs an `inconclusive` row;
  - deleting the artifact removes its acceptances;
  - the prelude and `library.d.ts` digest test pins `LIBRARY_RUNTIME`.
  Run `just test-affected`.
- **Depends on:** step 3, T2 (migration order), step 2.
- **Risk:** low. The only risk is the migration number racing another branch.

### T2: the tests in the version check, and every channel's refusal
- **Goal:** a version whose pack fails a test is refused on every channel with its failing cases, and the previous version stays current.
- **Files:**
  - new `crates/clax-server/src/pack_tests.rs` (`ServerPackTests: PackTests`, over `crate::bot::sandbox()` and `run_cases`, the budget and the clock);
  - `crates/clax-server/src/packs.rs` (step 3's `PackCheck` calls it);
  - `crates/clax-server/src/bot.rs:938-1000` (draft.publish's text);
  - `crates/clax-bot/src/clax.d.ts:137` and the goldens (Q2);
  - `crates/clax-store/src/pushes.rs:207-214` (already listing the codes, step 3);
  - `crates/clax-mcp/src/render.rs` (a test only).
- **Interfaces:**
  - `#[async_trait] pub trait PackTests: Send + Sync { async fn run(&self, pack: &Pack, deps: &[&Pack]) -> TestResult; async fn warm(&self, tree: &VersionTree<'_>); }`;
  - `TestResult { hash, api, build, status, report: Value }`.
- **Tests:**
  - route tests in a new `crates/clax-server/tests/api_pack_tests.rs` (listed in `tests/integration.rs`): the board pack with `move-to-doing` broken (its `expect` changed) is refused 400 `tests_failed`; `GET` of the artifact still shows the previous version; the error names the case, `expected`, `got` and `documents.differ`;
  - a second publish of the same hash runs no suite (a counting fake runner);
  - only `index.html` sent with the pack carried still runs the check;
  - a ClaxBot scenario: `draft.publish` of the failing pack gets `tests_failed`, and the script reads `e.code`;
  - an MCP publish error carries `packs`;
  - a push of the failing pack records `version.push_refused` `tests_failed`;
  - a fake sandbox that runs out of CPU twice gives 409 `tests_inconclusive` with `accept`;
  - a `ManualClock` budget leaves the cases not started inconclusive.
  Run `just test-affected`.
- **Depends on:** T1, step 2 T5 (`run_cases`).
- **Risk:** medium-high. The refusal must leave nothing written on every path, and the goldens churn (Q2).

### T3: publish anyway
- **Goal:** the person who answers for the clax accepts an undecided suite for a hash, and the next publish of it passes.
- **Files:** new `crates/clax-server/src/routes/pack_tests.rs`; `crates/clax-server/src/router.rs`; `crates/clax-http/src/agent.rs` (`ROUTES`); `docs/contract.md` (route and table, regenerated with `CLAX_UPDATE_GOLDEN=1`); `web/shell/src/caps/approval.ts` and step 3's `ui/PackApprovalDialog.svelte` (the button).
- **Interfaces:** `PUT /api/artifacts/{aid}/pack-tests/{hash}`, as section 4 says, answering `{accepted: {hash, build, by, accepted_at}}`.
- **Tests:**
  - route tests: agent 403 `not_for_agents`, page 403 `not_for_pages`, person 403 `admin_only`, cross-origin 403, 409 `not_inconclusive` after a pass;
  - an accepted hash publishes;
  - a vitest for the button.
  Run `just test-affected` and `just web-test`.
- **Depends on:** T2. It can run in parallel with T4 (different files).
- **Risk:** low.

### T4: a new build
- **Goal:** on a build with no result for an in-force hash, the hash's suite runs before its library answers on that build, and a failing hash is out of force.
- **Files:**
  - `crates/clax-server/src/bot_library.rs` (step 3's gate: the result check and the single-flight run);
  - `crates/clax-store/src/pack_approvals.rs` (`packs_in_force` leaves out failed);
  - `crates/clax-server/src/bot.rs:1321` (the optional warm-up task).
- **Interfaces:** `ServerLibraryEnv::with_build(key)`, so tests inject a build key; `forbidden` with reason `pack_tests_failed`.
- **Tests:**
  - section 6's two cases with a counting fake runner;
  - a failing hash is not bound by a new run;
  - two concurrent first calls run one suite (a barrier in the fake runner, never a sleep).
  Run `just test-affected`.
- **Depends on:** T2, step 3 T8.
- **Risk:** medium. The single-flight map and its error paths.

### T5: the documents
- **Goal:** the reference and the contract say what is built.
- **Files:** `docs/superpowers/specs/2026-11-30-claxbot-packs/pack-api.md` 9.2, 11.3, 14.2 (section 7's wording); `docs/contract.md` (the publish errors, the push refusal reasons).
- **Tests:** `just lint`.
- **Depends on:** T2 to T4.
- **Risk:** low.

### Parallel work
T1 → T2 → {T3 ∥ T4} → T5.

## 9. Questions for the owner

- **Q1. Who may "publish anyway", and how?** Recommend: the person who approves packs there accepts the undecided result for one hash on one build (section 4). The next publish by anyone then passes. The alternative, a flag on the publish request, would let any agent pass a suite nobody looked at.
- **Q2. Do `tests_failed` and `tests_inconclusive` become declared codes of `draft.publish`?** Recommend yes. The model decides by code, and the cost is one reviewed rewrite of the declaration and prompt goldens. The alternative is `invalid` with the code at the start of the message, as the reference does for variant writes (14.1 item 19), with no golden churn.
- **Q3. How is "Clax build" identified?** Recommend `CARGO_PKG_VERSION`, a hand-raised `LIBRARY_RUNTIME` pinned by a digest test of the prelude and the library declaration, and the engine's name. A commit hash would retest every pack on every build.
- **Q4. Is the upgrade case on demand at the first call (section 6) enough for this step?** Recommend yes, with the warm-up task, and with running tests before an upgrade is taken left for when an upgrade command exists.
- **Q5. Do drafts run tests?** Recommend yes (section 7, item 5).
- **Q6. The suite budget's default?** Recommend 60 s of the 120 s publish deadline, as an environment setting, capped at the deadline less 30 s.

## 10. As built

T1 to T5 are built. Where the code departs from sections 1 to 9:

- **T1.** The tables are migration 74 (`PACK_TESTS_MIGRATION`), with a column `seq`, the order results were kept in, by which unreferenced results are pruned (e5142e707: ordering by the wall-clock `ran_at` left ties). Results are pruned, where the plan kept them all: those no version references on the current build are cut to the newest `clax_server::packs::cached()` (72e6ce642; record 6e01c012, for decision). The build key is `<version>+lib.<LIBRARY_RUNTIME>+<engine>` (Q3 as recommended); `LIBRARY_RUNTIME` is 6 (7254d0826), raised with each change a library can observe.
- **T2.** The suite's budget is derived, not a setting (Q6 not built: it would add a number nobody decided): the publish's deadline, `publish_timeout`, less two attempts of the longest one case may take (the sandbox's watchdog factor times the CPU limit), 104 s today. Cases not started by then are inconclusive, so the publish answers in time (records ae26589a, 6ee51099). `draft.publish` got `invalid`, the code first in its text (record bfc5d2a1); since dd81ce371 it declares `tests_failed` and `tests_inconclusive` (Q2), and a version refused for its tests reaches a script with the refusal's own code. Since 15b403fa5 a hosted native daemon installs the check with the tests, and the Worker installs it with its sandbox's (`install_pack_check`, `crates/clax-worker/src/instance.rs`). A build with no sandbox decides no case, so every version whose pack has a case is refused `tests_inconclusive` there until accepted (record d837b08d, for decision). A pushed commit refused before for its tests is answered from the kept results on a reconcile, running nothing.
- **T3** as planned (`PUT /api/artifacts/<id>/pack-tests/<hash>`), and an acceptance is carried, with its accepter, to a fork of a version that carries the hash and between an app and its drafts (72e6ce642), where the plan keyed it to one artifact; a new clax's refusal names no `accept` and says how to go on (record ea9eea33, for decision). The shell offers it on a fork refused `tests_inconclusive` (dba890b72). An acceptance lets the version be published; since ee5930104 and 901164015 the hash still binds into no new run until its tests pass on this build (a kept inconclusive result is `Bindable::Inconclusive`, accepted or not).
- **T4** differs (dba890b72; record 8dfb08e3). No call is gated and no `pack_tests_failed` reason exists. As first built, a pack with no result on this build still bound into new runs while its suite ran in the background. Since ee5930104 (the owner's decision, record 81731f38) a hash binds only once its tests passed on this build (`clax_core::packs::Bindable`, `Tests::bindable`): with no result, its suite starts once in the background and a thread run leaves the pack out `tests_inconclusive`, while a start of its agents or a page's registration is refused 409 `tests_inconclusive`; failed, `tests_failed` (400 for a start); a kept inconclusive result is not run again by requests, only by a publish that runs the hash's tests (901164015). So after an upgrade nothing binds until the suite passes on the new build. The warm-up task is not built. Runs already bound keep their hash.
- **Section 5.** Since 07aee21c7 there is no approval; a hash binds only once its tests passed on this build (T4). Since ab495879a a version that carries the current version's pack at the same hash is not judged again at publish: a pack failed on a new build goes out of force alone, and the clax's page, its other packs and its publishing go on.
- **T5** as planned (fa44221f9).
- **Left out:** the warm-up task, a cancel of the cases when the publish's caller leaves (record f9a6c6ca), and running tests before an upgrade is taken.
