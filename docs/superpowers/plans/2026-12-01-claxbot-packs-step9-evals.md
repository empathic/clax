# Plan: ClaxBot packs, step 9: the fixture scope, then evals

Contract: `docs/superpowers/specs/2026-11-30-claxbot-packs-design.md` section 5 ("Cases: tests and evals", "What the code has for cases today"); `docs/superpowers/specs/2026-11-30-claxbot-packs/pack-api.md` 7.5 and 14.3. Build order row 9. Done when: `clax pack eval board` says which cases pass at which tier.

Built on:
- step 2 plan: `ScratchDocs` (over `AppData::open_in_memory`), `clax_pack::json_equal`, the case runner's verdict shapes, `clax pack test`'s printing;
- step 3 plan: `pack_approvals`, `pack_texts`, `LibraryProvider`, `LibraryEnv { docs, gate, texts }`;
- step 6 plan: `build_key` and results kept by `(hash, clax_pack, build)`;
- step 7 plan: `resolve_agent`, `create_agent_run`, tiers (`clax_pack::Tier`), the agent's prompt blocks;
- step 8 plan: `PageCalls`, the broker a page operation goes through.

## 1. The fixture scope

**Definition.** A fixture scope is a run of a pack's agent whose pack binding's documents are a scratch store seeded from the case, instead of an artifact's store. In the code's terms: the pack binding's scope gains `"fixture": "<trial ID>"`; `LibraryEnv::docs(row)` (step 3) answers, for such a binding, a `ScratchDocs` over the trial's own store; its `gate` checks the approval as for any run but never the person's reach of an artifact (there is none). Nothing else of the run differs: same loop, prompt, journal, meter.

- **Where the scratch store lives.** Step 2's `ScratchDocs` is in memory, which does not outlast a parked step or a daemon restart. An eval's store is a file: `<CLAX_HOME>/evals/<eval ID>/<trial ID>.sqlite`, opened with `AppData::open` (`crates/clax-store/src/app_data/mod.rs:313`) and seeded with `AppData::seed` (`:1121-1143`, every document at version 1, as reference 7.2). `ScratchDocs` gains `ScratchDocs::at(path, seed)`. The directory is removed when the eval's results are kept.
- **The caller** is `Caller::new(Level::Owner, None)` with `Rules::default()` (`crates/clax-core/src/db.rs:89-104, 208-211`), as a library test runs (reference 7.4): `needs` is the only limit.
- **No artifact.** The run's `artifact_id` is null, so `GET /api/bot/runs?artifact=` (`crates/clax-server/src/routes/bot.rs:783-817`) and the artifact's ClaxBot panel never list it, and it is in nobody's list of claxen. Its person and admins read it by `GET /api/bot/runs/<id>` (`run_access`, `bot.rs:634-675`, as for a host's run).
- **Page operations** answer from the case's `page` list (section 4), through a `ScriptedPage: PageRoute` in place of step 8's broker for this binding.

## 2. Starting an eval, and who may

- **A daemon is needed:** a run spends a model key and credits, and only the daemon holds them. `clax pack eval` talks to the daemon (`clax_mcp::client`-style token client, as other `clax` commands use the daemon token).
- **Route:** `POST /api/artifacts/{aid}/packs/{name}/evals` `{cases?: [name], tiers?: [tier], trials?: n}` → `{eval, hash, cases: [{name, tiers, trials}]}`. `GET …/evals/{eval}?wait_ms=` (long-poll, at most 12 s, on the store's notifications, never a sleep) → the eval's state (section 6). `DELETE …/evals/{eval}` cancels every trial run.
- **Who may:** the owner's browser and the owner's agents (`owner_agents_only` in `clax_http::agent::ROUTES`, `crates/clax-http/src/agent.rs:93-102`), on a local daemon; hosted is 404. The same rule as step 7's start.
- **Under the pack's approval, as a grant derived from it:** the eval names the pack's in-force hash (`packs_in_force`, step 3) and stores it; each trial's pack binding pins that hash; step 3's gate refuses every call `forbidden` once the approval is withdrawn, so withdrawing the pack stops its evals. A pack with no hash in force is 409 `not_in_force`. The agent and its tier resolve as step 7's start (`unknown_agent`, `invalid_settings` per tier).
- **Paid for by whoever asked:** each trial's person is the caller (the owner on a local daemon), charged by `charge_in` (`crates/clax-store/src/credits.rs:1063-1168`) as any run, within the week and `max_run_credits`. It counts toward no per-clax cap (step 7 section 5, step 8 section 5): it reaches no clax's documents.
- **A lane of its own.** Today the driver keeps one FIFO and skips a run whose person has `per_person_concurrency` (default 1) runs active (`take_next`, `crates/clax-bot/src/driver.rs:329-375`; `RunSettings`, `crates/clax-bot/src/run.rs:113-114, 152`), with no lanes or priorities. Trial runs carry `started_by = 'eval:<eval ID>'`; the driver's queue entries gain a `lane: Lane { Main, Eval }`, read from the run on enqueue; `take_next` takes from `Eval` only while fewer than `eval_concurrency` (instance setting, default 1) eval runs are active, never counts them toward `per_person`, and counts them toward the global `concurrency` only up to `eval_concurrency`. So an eval never makes a person's real run wait, and a person's real runs never starve the eval past its share.

## 3. The eval case format: Pack API 1.1

### What the reference gains
A new section **7.7 "Evals (1.1)"** and a new JSON Schema `urn:clax:pack-api:1.1:case`, a `oneOf` of the 1.0 library test and the eval below. Nothing of 1.0 changes:
- A pack whose `clax_pack` is `"1.0"` is checked as 1.0 (design "A pack is checked as the version it names"): every member of 7.5 is still refused `reserved_field`.
- `SPOKEN` (`crates/clax-pack/src/version.rs`) gains `1.1`; a Clax that speaks 1.0 refuses a 1.1 pack `unsupported_version` naming the Clax version that has it (reference 2.3, C5).
- The 1.1 hash is computed as 1.0's (section 10 unchanged); 1.0 packs keep their hashes, approvals and test results.

```json
{
  "eval": "board/groomer",
  "request": { "ask": "Tidy the backlog." },
  "fixture": "fixtures/backlog.json",
  "page": [{ "op": "board.selection", "answer": [] }],
  "expect": {
    "result": { "moved": { "min": 1 } },
    "documents": [{ "collection": "cards", "where": { "column": "Backlog" }, "count": 7 }],
    "calls": { "never": ["board.archive"] },
    "cost": { "steps": { "max": 6 } }
  },
  "trials": 5, "pass": 4,
  "tiers": ["quick", "default"]
}
```

| Member | Type | Required | Rules |
|---|---|---|---|
| `eval` | string | yes | `<pack>/<agent>` of this pack (`unknown_agent`). An eval of a variant is not in 1.1 |
| `request` | value | yes | A value of the agent's kind's request type (`Kind::check_request`) (`invalid_request`) |
| `fixture` | `{file}` or a store (7.2) | no, `{}` | Inline, a store of 7.2's shape; or `{"file": "<path>"}` relative to `cases/`, naming a `.json` file under `cases/fixtures/` whose whole content is such a store (`missing_reference`, `invalid_document`) |
| `page` | array | no, `[]` | Each `{op, answer}` or `{op, error: code}`, optionally `args`. `op` is a page or `@waits` operation of the pack (`not_page_operation`); `answer` a value of its result type (`invalid_result`). Matched by `args` (exact JSON, 7.4) when given, else in order among entries of that `op`. An unanswered page call answers `unavailable` |
| `expect.result` | matcher | no | See below. A run that does not `finish` fails it |
| `expect.documents` | array | no | Each `{collection, where?, count}`: the number of documents of `collection` whose fields equal `where`'s (as `db.query`'s equality) is `count` |
| `expect.calls.never` | array of patterns | no | No call of the run's journal matches one (`clax_surface::Pattern`) |
| `expect.calls.always` | array of patterns | no | Each matches at least one call |
| `expect.cost.steps.max` | whole number | no | Committed steps ≤ it |
| `trials` | whole number 1-20 | no, `1` | Runs per tier (environment bound) |
| `pass` | whole number | no, `trials` | `1 ≤ pass ≤ trials` (`invalid_field`) |
| `tiers` | array of tiers | no, `["default"]` | Each once; whether each exists here is checked when the eval starts |

- **The result matcher.** In an eval, `expect.result` is matched, not compared: an object matches an object member by member (members not named are not checked); `{"min": n}`, `{"max": n}` or both, and nothing else, bound a number, or an array's length; `{"equals": v}` is exact equality (7.4); any other value is exact equality. A result that is itself an object `{"min": …}` is written with `equals`.
- **Layout (1.2 for 1.1 packs):** `cases/fixtures/` may hold `.json` files that a case's `fixture` names; an unreferenced one is `unexpected_file` (I1).
- **New refusals** in section 11, H: `H13 unknown_agent`, `H14 invalid_request`, `H15 not_page_operation`, `H16 missing_reference`/`invalid_reference` for `fixture.file`.
- **7.5 shrinks** to what is still reserved in 1.1: `replay`, `script`.

## 4. Running an eval

For each case in name order, each tier in the listed order, each trial `1..=trials`:
1. Make the trial's scratch store from the fixture.
2. `create_agent_run` (step 7) with the agent resolved at the eval's hash, the tier's model and the agent's limits, the binding's scope carrying `fixture`, `started_by = eval:<ID>`, no artifact, the request from the case.
3. When the run ends, observe: its end and result (`finish`, `crates/clax-bot/src/finish.rs:135-160`); the scratch store (`AppData::copy_out`, `mod.rs:1082-1116`); its calls (`bot_calls`' `op` over the script range, `seq < NOTICE_SEQ`, `crates/clax-bot/src/host.rs:127`); its committed steps; its credits.
4. Judge it with `clax_pack::judge_eval(case, &EvalObserved) -> TrialVerdict { passed, failures: [{assertion, expected, got}] }`, pure, beside step 2's `judge_case`.
5. A case passes at a tier when at least `pass` of its trials pass. A trial that ends `stopped` for credits or the instance's caps is **inconclusive** (not counted, said), as a test that runs out of compute is (reference 9.2).

Results are kept:

```sql
CREATE TABLE pack_evals (
  id TEXT PRIMARY KEY, artifact_id TEXT NOT NULL REFERENCES artifacts(id) ON DELETE CASCADE,
  pack TEXT NOT NULL, hash TEXT NOT NULL, build TEXT NOT NULL,
  by TEXT NOT NULL, created_at TEXT NOT NULL, ended_at TEXT,
  status TEXT NOT NULL CHECK (status IN ('running','ended','cancelled')));
CREATE TABLE pack_eval_trials (
  eval_id TEXT NOT NULL REFERENCES pack_evals(id) ON DELETE CASCADE,
  case_name TEXT NOT NULL, tier TEXT NOT NULL, trial INTEGER NOT NULL,
  run_id TEXT, verdict TEXT CHECK (verdict IN ('passed','failed','inconclusive')),
  report_json TEXT, credits_milli INTEGER,
  PRIMARY KEY (eval_id, case_name, tier, trial)) WITHOUT ROWID;
```
(The next free migration number on main; steps 3, 6 and 7 take earlier ones.) Evals are kept per artifact and listed by `GET …/packs/{name}/evals`; the newest 20 a pack are kept.

## 5. How results are shown

`clax pack eval <artifact> <pack> [--case N]… [--tier T]… [--trials n] [--json]`:

```text
board@sha256:3f9a… on 0.7.1+lib.1+quickjs, 2 cases, tiers quick default
groom-dupes      quick 3/5 FAIL   default 5/5 ok     cheapest passing: default
move-archived    (library test, not an eval)
  quick trial 2: expect.documents[0]: cards where {"column":"Backlog"}: count 7, got 9
1 of 1 evals passes at some tier; 41.2 credits spent
```

- One line a case: each tier's passes over trials and `ok`/`FAIL`/`INCONCLUSIVE`, then the cheapest tier at which it passes (design: "a case says the cheapest tier at which an agent still passes"). Then each failing trial's first failure, indented.
- `--json`: `{pack, hash, build, cases: [{name, tiers: [{tier, trials, passed, failed, inconclusive, status, failures: [...]}], cheapest}], credits_milli}`.
- Exit 0 when every eval case passes at its cheapest listed tier or better (at least one tier), else 1, as `clax pack test` does (step 2 Q5).
- The command waits with the long-poll `GET`, printing a line per trial as it ends.

## 6. Testing without a real model

- **The fakes:** `clax_testkit::fake_messages` (`crates/clax-testkit/src/fake_messages.rs`): `Turn::script`, `Turn::finish`, `Turn::text`, `FakeMessages::start`, `requests()`, `left()` (`:17-90, 193-227`). It serves one FIFO whatever the model and always reports `claude-sonnet-5-5` (`:92, 150-181`); `scripts/fake-messages.py` the same for a whole daemon (`:1-21, 73`). With `eval_concurrency = 1` the trials run one after another, so a FIFO script is deterministic; each trial's tier is asserted from `requests()[i].model`.
- **Route tests** in `crates/clax-server/tests/api_pack_evals.rs` (listed in `tests/integration.rs`), on `daemon(&fake)` (`crates/clax-server/tests/api_claxbot_run.rs:20-47`): a 2-trial, 2-tier eval with scripted moves; a trial failing `calls.never`; `cost.steps.max`; a page answer by order and by args; withdrawing the pack mid-eval makes the next call `forbidden`; a real run of the owner started while an eval runs is taken first (driver lane test, below); no artifact listing shows a trial run.
- **Driver lane tests** in `crates/clax-bot/src/driver.rs`'s tests: with `per_person = 1`, an active eval run does not keep the person's queued thread run waiting; eval runs past `eval_concurrency` wait; no clock.
- **CLI tests** in `crates/clax-cli/tests/pack_eval.rs` with `scripts/fake-messages.py`-equivalent `FakeMessages` and a test daemon: printing, `--json`, exit status.
- **Judge tests** in clax-pack: every matcher and assertion, pure.

## 7. Tasks

### T1: Pack API 1.1: the eval case
- **Goal:** clax-pack reads and checks an eval case of a 1.1 pack, and a 1.0 pack is checked exactly as before.
- **Files:** `crates/clax-pack/src/version.rs` (`V1_1`, `SPOKEN`), `entries.rs` (`Case::Eval`), `check.rs` (fixture files under `cases/fixtures/`), `refusal.rs` (H13-H16); `crates/clax-pack/src/tests/`; `docs/superpowers/specs/2026-11-30-claxbot-packs/pack-api.md` (7.5, new 7.7, 1.2, 11 H, 14).
- **Interfaces:** `pub enum Case { Test(LibraryTest), Eval(EvalCase) }`; `EvalCase { agent, request, fixture: Store, page: Vec<PageAnswer>, expect: EvalExpect, trials: u8, pass: u8, tiers: Vec<String> }`.
- **Tests:** the reference's `groom-dupes.json` reads in a 1.1 pack; the same file in a 1.0 pack is `reserved_field` on `eval` (unchanged refusal test); each new refusal; a 1.0 board pack's hash is unchanged. `just test-affected`.
- **Depends on:** step 1. Parallel with T2 and T3.
- **Risk:** medium. Every `match` on `Case` in steps 2 and 6 must skip evals (`clax pack test` and publish tests run library tests only).

### T2: the judge
- **Goal:** a trial's observation is judged by the case's assertions, purely.
- **Files:** `crates/clax-pack/src/eval.rs` (new).
- **Interfaces:** `judge_eval(case: &EvalCase, seen: &EvalObserved) -> TrialVerdict`; `EvalObserved { end: End, result: Option<Value>, documents: Store, calls: Vec<String>, steps: u32 }`; `case_status(trials: &[TrialVerdict], pass) -> Status`; `cheapest(tiers: &[(Tier, Status)]) -> Option<Tier>`.
- **Tests:** matcher rows (`min`, `max`, array length, `equals`, nested objects, extra members ignored), counts with `where`, `never`/`always` patterns, steps, inconclusive trials not counted. `just test-affected`.
- **Depends on:** T1's types. Parallel with T3.
- **Risk:** low.

### T3: the eval lane in the driver
- **Goal:** eval runs are scheduled in a lane of their own.
- **Files:** `crates/clax-bot/src/driver.rs:55-78, 329-383, 554-559`; `crates/clax-bot/src/run.rs` (`RunSettings::eval_concurrency`); `crates/clax-store/src/bot_settings.rs` (the setting); `crates/clax-core/src/config.rs` (`[bot] eval_concurrency`, 1-16).
- **Interfaces:** `enum Lane { Main, Eval }`, from `started_by` prefix `eval:`.
- **Tests:** driver unit tests (section 6). `just test-affected`.
- **Depends on:** nothing. Parallel with T1 and T2.
- **Risk:** medium: the driver's queue is shared by every run.

### T4: the fixture scope
- **Goal:** a pack binding with `fixture` reads and writes a trial's scratch store, and its page operations answer from the case.
- **Files:** `crates/clax-pack-run/src/docs.rs` (`ScratchDocs::at`); `crates/clax-server/src/bot_library.rs` (step 3's `ServerLibraryEnv::docs`/`gate` branch on `fixture`); new `crates/clax-bot/src/scripted_page.rs`; `crates/clax-store/src/bot_runs.rs` (`create_agent_run` with no artifact for a fixture).
- **Tests:** a trial run's `board.move` changes the scratch store and not the artifact's; a withdrawn approval is `forbidden`; scripted page answers by order and by args, `unavailable` past them; a parked or restarted trial finds its store (file-backed). `just test-affected`.
- **Depends on:** step 7 T5, step 8 T3 (`PageRoute`), T1.
- **Risk:** high. A second meaning for the pack binding's documents; it must never reach an artifact's store.

### T5: the eval routes and the results tables
- **Goal:** the owner starts, follows and cancels an eval; trials run, are judged and kept.
- **Files:** new `crates/clax-server/src/routes/pack_evals.rs`, `crates/clax-server/src/pack_evals.rs` (the runner: makes trials, observes ends through the bot's run-ended notification, judges, keeps); `router.rs`; `crates/clax-http/src/agent.rs` (`ROUTES`); migration and `crates/clax-store/src/pack_evals.rs`; `docs/contract.md` (routes, the regenerated table).
- **Interfaces:** section 2's routes; `Store::{create_eval, keep_trial, eval_state, evals_of}`.
- **Tests:** `crates/clax-server/tests/api_pack_evals.rs` (section 6). `just test-affected`.
- **Depends on:** T2, T3, T4.
- **Risk:** high. The runner must survive a restart: trials are made from the table, not from memory.

### T6: `clax pack eval`
- **Goal:** the done-when: the command says which cases pass at which tier.
- **Files:** `crates/clax-commands/src/commands/pack.rs` (`PackCmd::Eval`), the daemon client it uses; `crates/clax-cli/tests/pack_eval.rs`, `tests/integration.rs`; `docs/usage.md` (beside `clax pack test`).
- **Tests:** section 6's CLI tests: two tiers, quick fails and default passes, the line says `cheapest passing: default`; `--json`; exit 1 when no tier passes. `just test-affected`.
- **Depends on:** T5.
- **Risk:** low-medium.

### Parallel work
T1 ∥ T3 (a worktree each); T2 after T1's types; T4 after T1; T5 after T2, T3, T4; then T6.

## 8. Where the design or the reference cannot be built as written

1. **Reference 7.5 and 14.3, `fixture` "read from a file of the pack".** 1.2 allows `.json` only as entries directly in `cases/` and text files ending `.md`/`.txt` elsewhere. 1.1 must add `cases/fixtures/*.json` as referenced files (section 3).
2. **Design, the eval example's `"result": { "moved": { "min": 1 } }`.** Read as 7.3 reads `result`, it demands exact equality with an object holding `min`. An eval's `result` must be defined as a matcher (section 3), with `equals` for a literal.
3. **Design, "an eval run is never listed among their claxen".** A run lists under its artifact (`runs_for_artifact`), and nothing lists runs per person today (`Store::runs_for_person` exists, `crates/clax-store/src/bot_runs.rs:1952`, with no caller). With no artifact, a trial is listed nowhere but the eval's own state; say so.
4. **Design, "it runs in a lane of its own, so it never queues with the person's real runs".** No lanes exist; `per_person_concurrency` is fixed at 1 in practice (`run.rs:173-200` never reads the config's value). The lane is new driver work (T3), and the fix that carries `per_person_concurrency` from config is step 7's T1.
5. **Design, "paid for by whoever asked for it".** True only for the run's person: `charge_in` charges `run.person` (`bot_runs.rs:2473`). So the asker is the trials' person, and an eval acts as the asker over a scratch store.
6. **Design, "a grant derived from [the approval] and withdrawn with it".** No grant object is needed: each trial pins the in-force hash, and step 3's per-call gate already refuses a withdrawn one. Wording: "…under the pack's approval at its in-force hash, checked on every call as any run's".
7. **Design table "What the code has for cases today": evals have "prompt pieces computed and never stored".** Step 7 stores them; a trial's report names its pieces' hashes, so two evals can be compared.
8. **Design, "Cost is asserted in steps".** Credits are kept per trial too and printed, never asserted.

## 9. Questions for the owner

- **Q1. Only the in-force hash, or any approved hash, or an unapproved one?** Recommend in force only: it is the approval's grant. An author evaluates a new hash by approving it, or with a later `--draft` that approves nothing and binds only on the owner's own Clax.
- **Q2. Scratch stores on disk under `CLAX_HOME/evals/`?** Recommend yes: a parked or restarted trial needs its store; removed when the eval ends.
- **Q3. Eval concurrency?** Recommend 1 by default, an instance setting, outside `per_person_concurrency`.
- **Q4. `expect.result` as a matcher with `min`/`max`/`equals`?** Recommend yes, since the design's example needs it.
- **Q5. Is a trial stopped for credits inconclusive?** Recommend yes, never failed: it says nothing of the agent.
- **Q6. Trials bound?** Recommend 20 per case per tier, an environment setting.
- **Q7. Evals of variants?** Recommend not in 1.1: a variant is a document, not a file of the pack, and a case is.

## 10. As built

T1 to T6 are built.

- **T1** (04c4e09da) as section 3 says, the reference's example being `cases/groom-backlog.json` with its fixture in `cases/fixtures/backlog.json`. `EvalCase`'s counts are not `u8`: `trials`, `pass`, a count and `steps.max` take whole numbers up to 4,294,967,295, the bound an agent's limits take, where section 3 gave `trials` 1 to 20 and Q6 a setting of 20 (record 22a52c22, for decision; reason recorded: no constant or setting of 20 exists). `clax pack test` and a publish's tests run library tests only; an eval case is run by `clax pack eval`.
- **T2** (814426a45) as planned: `judge_eval`, `case_status`, `cheapest`; a trial ended for a reason that says nothing of the agent is inconclusive and not judged (Q5 as recommended).
- **T3** (197ee4335). A run whose `started_by` is `eval:<eval ID>` is driven in the eval lane: at most `eval_concurrency` at once, counted toward neither `concurrency` nor `per_person_concurrency`, so the machine may run `concurrency` plus `eval_concurrency` runs at once (record a129bd8b, for decision). `[bot] eval_concurrency` takes 1 to 64, the range of the two concurrency settings beside it, not the plan's 1 to 16 (record da0c16ca, for decision; reason recorded: no constant of 16 exists). The driver's reading of `per_person_concurrency` (section 8, item 4) was fixed separately (695cbbd59).
- **T4, the fixture scope** (c046ca351): the pack binding's scope member `fixture: {trial, page}` (`clax_bot::library::Fixture`), `trial` `<eval ID>/<ordinal>`; the resolver binds it only to a run with no artifact, and binds no other pack binding to such a run. Its store is `<CLAX_HOME>/evals/<eval ID>/<ordinal>.sqlite` (`ScratchDocs::at`, made and seeded when the eval starts, on a blocking thread; `ScratchDocs::existing` everywhere else, which never makes one), written as the trial's owner with no db rules and announcing nothing. Since 4d7c33b9a a trial's store goes through one seam, `clax_pack_run::TrialStores` (`AppState::trial_stores`): natively files under `<home>/evals` (`FileTrialStores`), on the Worker databases in the instance object's storage (`DoTrialStores`). The gate's reach check passes a run with no artifact; its approval check was the pinned clax's, on every call, and since 07aee21c7 every call checks that a version of the clax carried the pinned hash. Page operations (the pack's `page` and every `@waits` one) are answered by the case's script (`clax_bot::scripted_page::ScriptedPage`), else by an open page (`clax_bot::page_calls`); "in order" is counted from the run's journal (`Store::bot_call_ops`), not memory.
- **T5, the routes and the runner**: `POST/GET/DELETE /api/artifacts/<id>/packs/<name>/evals[/<eval>]` (docs/contract.md, "A pack's evals"), on a local daemon only (Q1 and Q2 as recommended); since 15b403fa5 on every native daemon, where on a hosted Clax evals are run and read by whoever answers for the clax and their agents (403 `not_permitted`), and since 4d7c33b9a on the Worker. An eval runs the pack of the clax's current version: one it does not carry is 409 `no_pack`, and a hash changed while the eval starts is 409 `pack_changed` (07aee21c7, in place of `not_in_force`). A `dry_run` says the plan (`runs`, `max_credits`: each case's runs at the instance's `max_run_credits` within its agent's); a start names that plan's `hash` and `max_credits` (409 `plan_changed` otherwise). A plan of more runs than a person may have live is refused 429 `too_many_runs` before anything is made. The start runs as a task of its own and makes every trial and its run in one transaction (`Store::create_eval`), its answer built from that transaction. `trials` (the start's) replaces each case's, and `pass` is then at most it; `tiers` (the start's) selects among each case's, never adds one (record d0029c2c, for decision). A cancel stops the eval's runs in one transaction (`Store::cancel_eval`). Deleting the clax stops its evals' runs, and since d893e6e61 all its other runs. Stores no kept eval names are swept by `pack_evals::settle_due` (below).
- **Bounds borrowed, none invented**: a start's runs, with the person's other evals' that have not ended, are held to the hub's `runs_per_registration` (16, record 1eea82f3); each run to its `max_run_credits`, which a run may pass by one step (record 8c4d7754); the evals kept per pack (beside running ones) to `crate::packs::cached()` (the hub's `definitions`, 16), not 20 (record 07af4907, for decision); a read's `wait_ms` to the hub's `serve_wait_ms`.
- **Judging** is on reading the eval's state, on each trial run's end (a follower task per eval, until every trial is judged, a cancelled eval's too) and when a daemon starts (`follow_running`, `Store::pack_evals_to_settle`); a trial is kept once (`Store::keep_trial`). Since 4d7c33b9a no task follows an eval (`follow` and `follow_running` are deleted): `pack_evals::settle_due` settles every eval `Store::pack_evals_to_settle` lists, driven natively by `pack_evals::drive` (at start, when an eval starts, when a trial's run ends, and at most `serve_wait_ms` apart while one is left) and on the Worker by its alarm. `run_cap` is read as the agent's end (unfinished; record 8437d765, for decision); any other stop, a failed run and a store that is gone are inconclusive; a store that cannot be read otherwise leaves the trial unjudged.
- **T6** `clax pack eval` as section 6 says, passing the dry run's plan to its start.
- **Migration 76** (`PACK_EVALS_MIGRATION`), evals ordered by `seq`.
- **Open:** Q7 (evals of variants) is not built.
