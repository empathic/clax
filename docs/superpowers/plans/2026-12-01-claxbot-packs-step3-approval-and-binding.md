# Plan: ClaxBot packs, step 3: approval per pack and hash, the pack binding, thread runs

Contract: `docs/superpowers/specs/2026-11-30-claxbot-packs-design.md` section 5 ("Seven rules a pack keeps", rules 3 and 6; "Approval"; "How a pack reaches a run"; "A pack after its first day"); `docs/superpowers/specs/2026-11-30-claxbot-packs/pack-api.md` 9.1, 9.3, 9.4 and 10. Build order row 3. Done when: a comment to ClaxBot on a clax with an approved pack moves a card through the pack, and withdrawing the approval makes the next call `forbidden`.

Built on:
- step 1's `crates/clax-pack`: a validated `Pack` and `pack_hash`, assumed exposed as `clax_pack::check(tree) -> Result<Packs, Vec<Refusal>>`;
- step 2's `crates/clax-pack-run`: `call_library`, `LibraryDocs`, `InnerJournal`, `Gate`, `inner_seq`, `LINE_LIBRARY_COMPUTE`;
- work on other branches: document errors keep their codes, `clax.db.batch` on Clax's surface, `clax.error` and `ScriptError::code`.

## 1. Where a pack is found for a version

### `clax.json` today
- `clax_core::manifest::parse` (`crates/clax-core/src/manifest.rs:23-46`) refuses every key but `capabilities` and requires `capabilities`. `render` (`:50-55`) writes `{"capabilities": …}` alone.
- Its readers:
  - the publish's declaration, `crates/clax-core/src/publish.rs:636-676`;
  - a push's declaration, `crates/clax-store/src/pushes.rs:390-415`;
  - `manifest_owned`, `crates/clax-server/src/routes/artifacts.rs:1137-1170`;
  - a restore with a declaration, `crates/clax-store/src/artifacts.rs:1657-1669`;
  - the quickstart release reader (`crates/clax-core/src/quickstart.rs:79-94`), which is lenient already;
  - content hashes, which leave `clax.json` out (`crates/clax-core/src/audit/mod.rs:706-713`, `crates/clax-core/src/digest.rs:69`). The pack hash does not cover it either (reference 10).
- **Two writers lose a `bot` member.**
  - A publish that passes `capabilities` and no `clax.json` renders a new file over the old (`publish.rs:661-671`).
  - A restore with a declaration does the same (`artifacts.rs:1661-1669`).
  - Today this is harmless. With packs it would drop `bot.packs` without a word, so these writers must keep every member but `capabilities`.

### Reading a version's packs
- A version's files are `Version::files` (path → `FileMeta` with `sha256`). Bytes come from `ContentStore::read_file(id, n, path)` (`crates/clax-core/src/content/mod.rs:257-260`), natively and on the Worker (`crates/clax-content-git`) alike.
- `clax_core::publish::validate` sees only the files sent. Carried files are known only to the store, in `record_version_locked` (`crates/clax-store/src/artifacts.rs:1937-1990`). That is where `prev` and the put files meet, under the artifact's content lock and before the content and the version's transaction are written.

### Every way a version is made, and whether it reaches `record_version_locked`

| Way | Path | Reaches it |
|---|---|---|
| Publish route | `publish_version_then_async`, `artifacts.rs:1506-1545` → `write_version_then_async` | yes |
| ClaxBot `draft.publish` | `crates/clax-server/src/bot.rs:886-1014` → `publish_version_journaled`, `artifacts.rs:1740-1790` | yes |
| Create (version 1) | `artifacts.rs:1409` | yes |
| Restore | `restore_version_declaring_async`, `artifacts.rs:1627-1730` (`VersionStep::Restore`) | yes |
| Drafts | `crates/clax-store/src/drafts.rs:205` | yes |
| Live snapshots | `crates/clax-store/src/live.rs:759`, `:1186` | yes |
| Push | `record_push`, `crates/clax-store/src/pushes.rs:520-531` (`VersionStep::Adopt`) | yes |
| Fork | `fork_artifact_async`, `crates/clax-store/src/forks.rs:99-160`, copies with `content.fork` | **no**: it must call the check itself |

### The hook, designed once
The store may depend only on `clax-core` (`scripts/check-crate-layers.py`, `"clax-store": CORE`), so the hook is a trait in `clax-core`. The server installs it as it installs the pushed listener (`Store::set_pushed_listener`, `pushes.rs:114-119`; `crates/clax-http/src/pushes.rs:21-38`).

```rust
// crates/clax-core/src/packs.rs (new)
pub struct VersionTree<'a> {          // the version about to be written
    pub artifact: &'a ArtifactId,
    pub n: u32,
    pub packs: &'a [String],          // what clax.json lists, never empty
    pub files: &'a BTreeMap<String, FileMeta>, // every file, with its sha256 when known
    reader: &'a dyn TreeRead,         // put bytes, else the version below's
}
impl VersionTree<'_> { pub async fn read(&self, path: &str) -> Result<Option<Vec<u8>>>; }

pub struct VersionPack { pub name: String, pub hash: String, pub clax_pack: String, pub data: u32 }

#[async_trait]                         // ?Send on wasm32, as ContentStore
pub trait VersionCheck: Send + Sync {
    /// Static refusals and (step 6) tests; the packs the version carries.
    async fn check(&self, tree: &VersionTree<'_>) -> Result<Vec<VersionPack>>;
}

pub struct PackRefused { pub code: &'static str, pub message: String, pub detail: serde_json::Map<String, Value> }
// CoreError gains `PackRefused(Box<PackRefused>)`, as InvalidIcon carries its problem (error.rs:44-46).
```

- `Store::set_version_check(Arc<dyn VersionCheck>)`.
- `record_version_locked` calls it after `check_collisions` and before any content is written, with:
  - `paths` = carried ∪ put;
  - `read` = put bytes, else `content.read_file(id, expected, path)`.
- It writes the answered packs into `pack_versions` in the version's own transaction, beside `then`.
- `fork_artifact_async` calls it on the source version's tree before `content.fork`, and records the fork's version 1 the same way.
- **With no check installed:** a tree whose `clax.json` lists a pack (`bot.packs` not empty) is refused `packs_unavailable` (400), and any other tree yields no packs. A store nobody configured, and the Worker, never take an unchecked pack. Every native daemon (hosted or not) installs `PackCheck`.
- A tree whose `clax.json` lists no pack (no `bot`, or `bot.packs: []`) has no packs and is not looked at (Q2), so today's claxen, a `packs/` directory of their own included, publish as before. A carried `clax.json` is read only when the version below carries packs (`pack_versions`), so such a publish reads no file for the check.
- **Step 6** adds its tests inside the server's implementation (`PackCheck`, task T3). The trait and the call sites do not change.
- **Cost.** The check runs inside a store worker's `block_on` (`crates/clax-store/src/exec.rs:953-967`). The pool grows on demand (`exec.rs:660-700`), so a slow check holds one worker and the artifact's content lock, never the write lane: no transaction is open.

## 2. Approval storage and states

Today, `capability_approvals` (migration 58, `crates/clax-store/src/migrations.rs:1735-1759`; `crates/clax-store/src/capability_approvals.rs:1-18`) is one row an artifact, removed by trigger on the soft delete, and never approves a hidden draft.

### New migration: the next free number on main (72 today)
The step 2 plan's compute line and the long-lived-state plan also aim at 72. Whichever lands later renumbers. T2 made migration 72 (`PACK_VERSIONS_MIGRATION`) with `pack_versions`, its index and its soft-delete trigger, marked `Mark::Table("pack_versions")`; T4 adds `pack_approvals` and `pack_texts` to it in place while it is unmerged, or takes the next number.

```sql
CREATE TABLE pack_versions (              -- which pack, at which hash, each version carries
  artifact_id TEXT NOT NULL REFERENCES artifacts(id) ON DELETE CASCADE,
  version_n INTEGER NOT NULL, name TEXT NOT NULL,
  hash TEXT NOT NULL CHECK (hash GLOB 'sha256:*' AND length(hash) = 71),
  clax_pack TEXT NOT NULL, data INTEGER NOT NULL,
  PRIMARY KEY (artifact_id, version_n, name)) WITHOUT ROWID;
CREATE INDEX pack_versions_by_hash ON pack_versions(artifact_id, name, hash, version_n);
CREATE TABLE pack_approvals (             -- one approval is one pack at one hash
  artifact_id TEXT NOT NULL REFERENCES artifacts(id) ON DELETE CASCADE,
  name TEXT NOT NULL, hash TEXT NOT NULL,
  version_n INTEGER NOT NULL,             -- the version whose files the approver was shown
  needs_json TEXT NOT NULL,               -- pack.json's needs, as approved
  deps_json TEXT NOT NULL,                -- [{"name","hash"}] in name order (reference 10, the @ lines)
  thread_ops_json TEXT NOT NULL,          -- library operations brought to thread runs
  data INTEGER NOT NULL,
  approved_at TEXT NOT NULL, by TEXT NOT NULL,        -- owner | person:<ID>
  withdrawn_at TEXT, withdrawn_by TEXT,
  PRIMARY KEY (artifact_id, name, hash)) WITHOUT ROWID;
CREATE TABLE pack_texts (                 -- a hash's run-time files, kept as bot_surface_defs keeps a definition
  hash TEXT PRIMARY KEY, name TEXT NOT NULL,
  files_json TEXT NOT NULL,               -- {path: text}: pack.json, surface.d.ts, lib.js, skills/**
  kept_at TEXT NOT NULL) WITHOUT ROWID;
-- trigger on artifacts.deleted_at: delete the artifact's pack_versions and pack_approvals,
-- then pack_texts no approval names (as capability_approvals_on_delete, migrations.rs:1751-1755).
```

### States, computed and never stored
For `(artifact, name)`:
- **Withdrawn:** `withdrawn_at IS NOT NULL`.
- **In force:** all of:
  - not withdrawn;
  - `name` is in the current version's `pack_versions`;
  - among the name's approved, not-withdrawn hashes, this one has the greatest `version_n` in `pack_versions`;
  - every `deps_json` entry is approved, not withdrawn, and in force;
  - (step 6) not failed on this build.
- **Serving:** approved, not withdrawn, not in force, and some unended run's binding pins it. This is shown on the screen only.
- **Per-call gate:** the row of the run's pinned `(artifact, name, hash)` exists and is not withdrawn, and so is every pinned dependency. "Serving" needs no storage, because a call comes only from a run that pins the hash.
- **Withdrawing** sets `withdrawn_at` on every hash of the name (9.1).
- **Approving again** clears `withdrawn_at` on that one row only.

### How a hash maps to files, and what pins them
- `pack_versions` maps a hash to every version that carries it. Versions are immutable and kept while the artifact lives.
- At approval the route reads `packs/<name>/` from the newest such version and checks its hash again. It then copies the run-time files into `pack_texts`.
- Runs read only `pack_texts`, which outlives the version being current. That is the design's "kept in the run's content, as a surface's text is": `bot_surface_defs`, `migrations.rs:2278-2283`.
- A `pack_texts` row lives while any `pack_approvals` row names its hash, and so until the artifact is deleted. The trigger removes it then, after T4 has cancelled the artifact's runs.
- `agents/` and `cases/` are not copied: step 7 adds `agents/` to the copy when it binds agents.

## 3. Who approves, and the routes

- Capability approval refuses agents and pages in `crates/clax-server/src/routes/permissions.rs`: module doc `:1-23`, `approver` `:91-118`, `may_approve` `:84-90`.
  - `refuse_agents` gives 403 `not_for_agents`, or `forbidden` for a person's agent.
  - `page_marker` gives `not_for_pages`.
  - `may_approve` gives `admin_only`: locally the owner alone; when hosted, the maker.
  - `SameOrigin` gives `forbidden_origin` on writes.
- Pack approval reuses all four, so it never accepts an agent and never accepts publishing.
- The paths must not collide with step 4's `GET /api/artifacts/{aid}/packs/{name}` descriptor, so they mirror `capability-approval`.

| Route | Answers | Refusals |
|---|---|---|
| `GET /api/artifacts/{aid}/pack-approvals` | `{version, packs: [PackView]}` | 403 `not_for_agents`, `forbidden`, `not_for_pages`, `admin_only`; 404 |
| `PUT /api/artifacts/{aid}/pack-approvals/{name}` `{version, hash, thread_ops?}` | `{approval, state}` | as GET, and: 403 `forbidden_origin`; 400 `invalid_args` (a field missing, or `thread_ops` naming an operation the pack's library does not answer); 409 `stale_version` `{current}` (the version is not current, or does not carry `name` at `hash`); 403 `draft` |
| `DELETE /api/artifacts/{aid}/pack-approvals/{name}` | `{withdrawn: <hashes>}` | as PUT |

- **`PackView`**, which is what the screen needs:
  - `name`, `hash`, `state`, `clax_pack`, `data`;
  - `description`: the surface's `declare const` doc comment;
  - `needs`;
  - `operations`: `[{name, access, waits, answered_by: "library"|"page"}]`, from which writes and effects are read;
  - `thread_default`: the library's `@read` operations that do not wait;
  - `agents`: `[{name, kind, operations, model}]`;
  - `depends_on`: `[{name, hash, operations, state}]`;
  - `shared_writes`: `[{pattern, packs}]`, for two packs' `needs.db.write` patterns that overlap (same segment count, each segment equal or `*`);
  - `last_approved`: `{hash, version, by, approved_at, thread_ops} | null`;
  - `changes`, since `last_approved`: `{added, removed, changed: [{path, before, after}]}`, each text cut to 64 KiB. The client renders the line diff; there is no diff library in the workspace;
  - `serving`: `[{hash, runs}]`.
- **Hooks into existing views.** Each also needs `Event::Permissions` after a change, as `approve` publishes it (`permissions.rs:190-193`).
  - The shell's artifact view adds `pending_packs: [{name, hash, version}]` beside `pending_capabilities`, for a viewer who may approve (`crates/clax-server/src/routes/app_bundles.rs:444-467`).
  - Publish answers add the same beside `pending_capabilities` (`routes/artifacts.rs:1724-1761`).
  - The MCP `publish` result's `waiting` line covers packs (`crates/clax-mcp/src/tools.rs:947-970`, `:2186`).
- **Route table.** Add the three routes to `clax_http::agent::ROUTES`/`ROUTE_NEEDS` (`crates/clax-http/src/agent.rs:611`) as Denied. Regenerate the table in `docs/contract.md` (`:6848-6849` neighbourhood) with `CLAX_UPDATE_GOLDEN=1` (`crates/clax-server/src/routes/guards.rs:2205-2352`). Document the routes beside `docs/contract.md:8340-8351`.
- **The web shell.**
  - Capability approval shows as `web/shell/src/ui/ApprovalBar.svelte`, in `StageIsland.svelte:27`.
  - `ApprovalDialog.svelte` approves.
  - `caps/approval.ts` holds the copy and the PUT.
  - `PermissionsPanel.svelte` (from the more menu, `ui/more-menu.svelte.ts:111`) lists and withdraws.
  - There is no inbox card for capability approvals; `people/ApprovalCard.svelte` is the agent-reach approval. Packs follow the bar, the dialog and the panel (T6).

## 4. The pack binding and the library provider

### How a host's surface binds today
- `start_run` (`crates/clax-server/src/routes/bot.rs:969-1013`) asks `bot_joins::joined_bindings` (`routes/bot_joins.rs:99-141`).
  - That is used only for the sender's own runs: no agent grant, threads holding only the sender's words.
  - `clax_bot::joins::bindings_with` (`crates/clax-bot/src/joins.rs:145-176`) puts `clax_binding` first, then at most `MAX_JOINED = 7` (`:30-33`).
  - `create_run_exclusive_bound` (`crates/clax-store/src/bot_runs.rs:1437`) stores bindings of version 2 (`:371-520`).
- Each tick, `Providers::bind` (`crates/clax-bot/src/registry.rs:233-311`) makes a provider per binding: a registered one, else the `Resolver` (`:73-87`), else `Unavailable`.
  - The daemon's resolver is `outside::Registrations` (`crates/clax-bot/src/outside.rs:208-222`), set in `driver_with_web` (`crates/clax-server/src/bot.rs:1182-1222`).
  - `SurfaceProvider::definition` is synchronous (`crates/clax-bot/src/surface.rs:2307-2320`).

### A pack's stored binding: a version 2 binding, no schema change
- The binding is `StoredBinding::bound(name, Some(<definition hash>), None, None, scope, thread_ops)`.
- The scope is `{"pack": {"artifact": "<ID>", "name": "board", "hash": "sha256:…", "version": n}}`.
- No registration, so `hides_hosts_of` (`bot_joins.rs:246-266`) does not hide the run.
- No settings, so `outside::kept_settings` (`registry.rs:254-266`) has nothing to refuse.
- A build that predates packs resolves no provider for it and binds it to `Unavailable`: its calls answer `unavailable`.

### At run start (all runs on the clax, Q6)
1. `Store::packs_in_force(aid) -> Vec<BindablePack>` gives, in name order, each in-force pack with its hash, version, definition hash and `thread_ops`. These are read from `pack_approvals`, `pack_versions` and `pack_texts`, so nothing is parsed at start.
2. A pack whose name equals a host join's is dropped; the host's binding stays. It is logged.
3. `bindings_with(aid, web, joined, packs)` puts `clax`, then the joins, then the packs, and keeps 7 in all (Q5). A run with packs and no join is made with version 2 bindings.
4. An empty `thread_ops` binds nothing.
5. `Bot` gains `packs: bool` (`crates/clax-http/src/bot.rs:125` neighbourhood). It is false on the Worker (`crates/clax-worker/src/instance.rs:750`), where nothing binds.

### `LibraryResolver` (clax-bot, `src/library.rs`)
- It is installed by the daemon in place of `Registrations` as a chain: library bindings first, then registrations.
- It holds an `Arc<dyn PackTexts>` and an in-memory cache of parsed packs by hash (32 entries).
- `resolve(row, kind, binding)`:
  - is `None` unless `binding.scope.pack` is present and `registration` is absent;
  - on a cache miss it reads one `pack_texts` row synchronously and parses it with `clax-pack`;
  - answers `LibraryProvider::for_run(row, pack)`.
- This breaks the trait's "it reads no store" (`registry.rs:76-79`); amend that sentence. The alternative is an async `Providers::prepare` before `bind` at `run.rs:1190` and `ending.rs:380`, which is more change for one point read.

### `LibraryProvider: SurfaceProvider`
- `definition()` is the pack's surface.
- `standing(op)` is false: a run has only what its binding lists.
- `audit_subject` is the artifact.
- `begin(cx)` opens a `LibrarySession { cx, provider }`. `call(Call)` goes:
  1. **Replay.** `call.replay` is `Some`: answer `recorded(entry)` (`surface.rs:910-925`). The library is not run.
  2. **Gate before the run.** `env.gate(run, pack, write: false)` (below). On a refusal, `Answer::outcome(Err(forbidden))`: journaled as the call's outcome (9.1).
  3. **The library.** `call_library(sandbox, &LibraryCall{pack, op, args, now_ms, seed, limits}, docs, journal, gate, cx.cancel)`, with:
     - `now_ms` the step's frozen clock, as the model's script has;
     - `seed` = `seed_of("bot:<run>:<step>:<seq>")` (step 2 plan, section 3);
     - `docs = env.docs(row)`;
     - `journal = StoreJournal { claim: cx.claim, outer: call.place }`;
     - `gate = env.gate_for(row, pack)`, asked on every inner call with `write`.
  4. **Journal with its charge.** `store.spend_journaled(row, driver, Spend { entry: claim.entry(place, op, raw)?.answered(..), usage: Some(outcome.usage.metered(ks)), page: None, audit: bot.library record })` (`crates/clax-store/src/bot_web.rs:51-63`, `:209`). Answer `Answer::written(outcome.settled)` with a `library` note (section 5).
- **`StoreJournal: InnerJournal`.**
  - `row(i)` reads `bot_calls` at `(run, step, inner_seq(outer.seq, [i]))`.
  - `keep(i)` is `claim.entry(place_i, op, args)?.answered(..)` then `store.record_bot_call`.
  - `op_id(i)` is that entry's `op_id()`.
- **Cancellation.** `cx.cancel` stops the sandbox. The outer call is not journaled, and the step is begun again. Inner rows already kept answer the replay.
- **`LibraryEnv`** is a trait in clax-bot, implemented in clax-server (`src/bot_library.rs`):
  - `docs(row) -> Box<dyn LibraryDocs>`: `RunDocs`, over `state.app_data.call` with `db_caller(st, hosted, run, "read"|"write")` (`crates/clax-server/src/bot.rs:143-200`). Writes go under `bot_guard` (`:95-109`) and the journal's operation ID, as `plan_write` writes (`:740-830`). So the library acts as the run's person, at that person's level (rule 4).
  - `gate(row, pack, write) -> Result<(), HostError>`, in order:
    1. the person still reaches the clax: `ServerHost::artifact` (`bot.rs:234-254`), else `forbidden`;
    2. the pinned hash and its pinned dependencies are approved and not withdrawn, else `forbidden` "the pack's approval was withdrawn";
    3. for a write, the 9.4 rule: if this hash is not in force and the in-force hash of the name has a greater `data`, `forbidden` with reason `pack_data_changed`;
    4. (step 6) not failed on this build.
- **The three run-loop changes the step 2 plan lists** (its section 2):
  1. `crates/clax-bot/src/script.rs:415-425` adds journal operations to the model's `clax` only for `seq < NOTICE_SEQ`.
  2. `crates/clax-bot/src/run.rs:1713-1719` and `script.rs:733` already filter. Add a test that inner rows (`seq >= 2^52`) are never in a step's `calls` or the model's tool result.
  3. `Store::bot_calls_counted` (`bot_runs.rs:2704-2735`) counts only `seq < 1_000_000`, so a library's inner `db.batch` is never counted as one of the run's effects.
- **Usage.** `library.compute` (step 2, T7) is charged per outer call through `spend_journaled`. A replayed call charges nothing (`Spent` 0).

## 5. What readers and authors see
- A reader of the artifact gets `for_reader` (`routes/bot.rs:1674-1700`): no code, logs, values, targets or errors. Each call keeps `op` and `ok`: the pack operation's name and outcome.
- A pack binding names no registration, so `hides_hosts` stays false. Readers see what they see of any thread run, not the bare view of `bot_joins.rs:269-298`.
- Inner calls never reach a step's `calls`: their places are outside the script range (section 4, change 2).
- **The run's own person**, the pack's author in their own runs, gets each library call's details:
  - `Answer::showing("library", {calls: [{op, ok, code}], logs, line?})` as a `CallNote` extra (`surface.rs:1104-1153`);
  - `step_view` (`routes/bot.rs:1544-1553`) copies `library` into each call;
  - `for_reader` and `event_for_reader` (`:1705-1720`) remove it, as they remove `target` and `web`.
- Arguments are already in the script's `code`, which only the run's person sees.

## 6. ClaxBot's words for a pack
- `render_clax` (`crates/clax-bot/src/prompt.rs:713-785`) gives every other binding `joined_note` (`:787-811`). That note says the surface acts on the person's machine outside Clax and reads private data.
- It branches on `binding.scope["pack"]`: a pack gets `pack_note(name)`; a host keeps `joined_note`.
- Replacement paragraph:

> The operations on `clax.{pack}` are this clax's own pack: its author's code, run by Clax as the person you act for, over this artifact's documents, with no reach beyond what you already have through `clax.db`. Prefer them to writing the same documents with `clax.db`: they keep the rules the documents depend on, and refuse a change that would break one. An error a pack operation throws is the pack's answer about the documents: read its code and message, and do not repeat the call unchanged. Its operations act only on this clax, so the request of anyone whose comment you are answering is reason enough to call them, within these rules.

- Goldens:
  - `src/prompt.system.thread.joined-desk.golden` is unchanged; a host keeps its note.
  - New: `src/prompt.system.thread.pack-board.golden` (the board pack bound with `board.cards` and `board.move`) and `src/prompt.system.thread.joined-desk-and-pack.golden`, driven like `prompt/joined.rs:139-141`.
  - `api.d.ts.golden` and the other `prompt.system.*` goldens are unchanged: no Clax operation changes.
  - `docs/contract.md:11700` (the joined-surface paragraph) gains the pack paragraph.

## 7. The Worker
- The Worker shares `clax-store` (and so the migration), `ServerHost`, and the routes. It has its own `Deps::new` (`crates/clax-worker/src/bot.rs:441`) with no resolver, `joins: None` (`instance.rs:750`), and content in git through the same `ContentStore`.
- **Minimum (Q4):**
  - no `VersionCheck` is installed, so a version with `bot` in `clax.json` is refused `packs_unavailable`;
  - `Bot::packs` is false;
  - with nothing to approve, the pack-approval routes answer GET `{packs: []}` and PUT 409 `stale_version`;
  - the migration's empty tables cost nothing against the 4,096-chunk transaction (the note at `migrations.rs:2189-2201`).
- `just worker-test` must stay green.

## 8. A deleted clax cancels its runs
- Today `delete_artifact_async` (`crates/clax-store/src/artifacts.rs:475-540`) leaves its runs, and reference 14.2 lists this as unbuilt.
- The per-call gate already makes a deleted clax's pack calls `forbidden`, because the trigger deletes the approvals. Cancelling is the rest.
- In the delete's transaction, run `cancel_run`'s statements (`bot_runs.rs:2579-2610`) for every unended run with `artifact_id = id`, recorded `bot.cancel {by: "*system"}`.
- The route (`crates/clax-server/src/routes/artifacts.rs:1422-1450`) then calls `s.bot.runs.cancelled(run)` for each, so drivers stop them.
- It belongs here because packs are what make a run's later call act on the clax. It is small and independent: T4.

## 9. Tasks

### T1: `clax.json` gains `bot`, and no writer drops it
- **Goal:** `clax.json` may hold `bot` (and lack `capabilities`, Q3), and the writers that render `clax.json` keep its other members.
- **Files:** `crates/clax-core/src/manifest.rs`, `crates/clax-core/src/publish.rs`, `crates/clax-store/src/artifacts.rs` (restore), `crates/clax-store/src/pushes.rs`.
- **Interfaces:**
  - `pub struct Manifest { pub capabilities: Value, pub bot: Option<Value> }`;
  - `pub fn read(bytes) -> Result<Manifest>`: `bot` must be an object; deeper checks are clax-pack's A1-A6. `parse` stays, as `read(..)?.capabilities`;
  - `pub fn render_over(caps, previous: Option<&[u8]>) -> Vec<u8>` keeps every member of `previous` but `capabilities`;
  - `ValidatedPublish` gains `manifest_rendered: bool`. When it is set, `record_version_locked` renders over the previous version's file.
- **Tests:** manifest unit tests for `bot`, `bot` that is not an object, and no `capabilities`; a publish with only `capabilities` keeps `bot`; a restore with a declaration keeps `bot`; a push of `{"bot":…}` is accepted. Run with `just test-affected`.
- **Depends on:** nothing.
- **Risk:** low-medium. Today's refusal tests at `manifest.rs:72-97` and `crates/clax-content-git/tests/pushes.rs:1224` assert `"x"` is refused; that stays.

### T2: the store's pack tables and the version hook
- **Goal:** every way a version is made passes through one `VersionCheck` and records the packs it carries.
- **Files:**
  - new `crates/clax-core/src/packs.rs`;
  - `crates/clax-core/src/error.rs` (`PackRefused`);
  - `crates/clax-http/src/error.rs` (400 with `detail` merged into the error object, as at `:119-158`);
  - `crates/clax-store/src/{migrations.rs, artifacts.rs, forks.rs, pushes.rs}`;
  - new `crates/clax-store/src/packs.rs` (`pack_versions` reads).
- **Interfaces:** section 1's trait; `Store::set_version_check`; `Store::version_packs(id, n) -> Vec<VersionPack>`. The push refusal list (`pushes.rs:207-214`) gains `packs_unavailable` and every `PackRefused` code (`invalid_pack` now, `tests_failed` and `tests_inconclusive` in step 6), its `detail` kept in the `version.push_refused` record (cut to 16 KiB).
- **Tests:** store tests with a fake `VersionCheck` that records the trees it sees:
  - carried files are read from `expected`;
  - publish, journaled publish, restore, draft, push and fork each call it once;
  - a refusal writes no content and no row;
  - no check plus `bot` gives `packs_unavailable`;
  - `pack_versions` rows commit with the version;
  - migration tests as at `migrations.rs:5950`.
  Run `just test-affected`.
- **Depends on:** T1.
- **Risk:** high. It sits on every version path, under the content lock. Fork needs its own call, and pushes refuse by code.

### T3: the server's `PackCheck`, and how each channel reports a refusal
- **Goal:** a version whose packs step 1's validator refuses is refused on every channel with every refusal named, and a valid one records its packs.
- **Files:**
  - new `crates/clax-server/src/packs.rs` (`PackCheck`, installed by the native daemon, `clax_server::core`, and the test daemon, `clax-testkit`; not by `clax_server::start_listeners`, which the Worker calls too);
  - `crates/clax-bot/src/host.rs` `host_error` (every journaled write, `draft.publish` among them, maps `PackRefused` and `packs_unavailable` to `HostError("invalid", "<code>: <message>" then the refusals, one a line, cut to 4 KiB)`, `invalid` being already in `draft.publish`'s `@throws`, `crates/clax-bot/src/clax.d.ts:137`);
  - `crates/clax-mcp/src/render.rs` (no change: `error_object` passes `detail` through, `:224`; add a test);
  - `scripts/check-crate-layers.py` (`clax-server` may depend on `clax-pack`; a native-only dependency, so the Worker's wasm build does not carry it).
- **Interfaces:**
  - `PackCheck { settings: clax_pack::Settings, tests: Option<Arc<dyn PackTests>> }`. `tests` is `None` until step 6.
  - Refusal: 400 `invalid_pack`, `{message: "<n> refusals in packs/…", refusals: [{file, place, code, message}]}`.
- **Tests:**
  - route tests: publish `{"bot":{"packs":["board"]}}` with the board pack succeeds and records its hash; a broken `pack.json` gives 400 `invalid_pack` naming `/needs/db/read/2`;
  - a carried broken pack is refused when only `index.html` is sent;
  - a ClaxBot scenario: draft.publish of a broken pack gets `invalid`;
  - an MCP publish error carries `refusals`.
  Run `just test-affected`.
- **Depends on:** T2, step 1.
- **Risk:** medium. Reading every carried pack file on each publish costs. Cache `check` results by pack hash (from `FileMeta.sha256`, no reads) in a small LRU.

### T4: approval in the store, and a deleted clax's runs
- **As built:** `crates/clax-store/src/pack_approvals.rs`, tables in migration 72. Texts keep every file but `cases/` (record 62d48f5d). Cancelling a deleted clax's runs is not built: it changes every artifact's deletion (record 9fd18d43); the soft-delete trigger already makes a pinned run's pack calls refused.
- **Goal:** approvals, withdrawals, states and the bindable packs, kept as section 2 says. Deleting a clax cancels its runs.
- **Files:** new `crates/clax-store/src/pack_approvals.rs`; `crates/clax-store/src/artifacts.rs` (delete); `crates/clax-store/src/bot_runs.rs` (a `cancel_runs_on_in(tx, aid)` shared with `cancel_run`).
- **Interfaces:**
  - `approve_pack(audit, aid, name, version, hash, thread_ops, by, texts: BTreeMap<String,String>) -> Result<PackApproval>` (`StaleVersion`, `draft`);
  - `withdraw_pack(audit, aid, name) -> Result<Vec<String>>`;
  - `pack_states(aid) -> Vec<PackState>`;
  - `packs_in_force(aid) -> Vec<BindablePack>`;
  - `pack_callable(aid, name, hash) -> Result<bool>`;
  - `in_force_data(aid, name) -> Option<u32>`;
  - `pack_text(hash) -> Option<PackTexts>`;
  - audit `artifact.update {pack_approval: {name, hash, …}}`, as `approval_record` does.
- **Tests:**
  - first approval in force;
  - an unapproved newer hash leaves the older in force (Q1);
  - approving the newer moves the older to serving while a run pins it;
  - withdraw clears every hash;
  - a dependency not in force keeps its dependent out;
  - a version without the pack: nothing in force, approvals kept;
  - delete removes rows and texts and stops the runs, recording `bot.cancel`.
  Run `just test-affected`.
- **Depends on:** T2. It can run in parallel with T3 (different files).
- **Risk:** medium. The state rules are subtle; table-test them.

### T5: the approval routes and views
- **As built:** `crates/clax-server/src/routes/pack_approvals.rs`. The view has no `agents`, `depends_on`, `shared_writes` or `serving` yet (record 7fc495bb); `pending_packs` in the shell's and publish's answers and the MCP `waiting` line are not added.
- **Goal:** the owner (hosted: the maker) reads what a pack asks for and approves or withdraws it, and agents and pages cannot.
- **Files:** new `crates/clax-server/src/routes/pack_approvals.rs`; `router.rs:435-442` neighbourhood; `crates/clax-http/src/agent.rs` (`ROUTES`/`ROUTE_NEEDS`); `routes/app_bundles.rs:444-467`; `routes/artifacts.rs:1724-1761`; `crates/clax-mcp/src/tools.rs:947-970`; `docs/contract.md`.
- **Interfaces:** section 3. The PUT re-reads `packs/<name>/` of the newest version carrying `hash`, re-hashes it, refuses `stale_version` on a mismatch, and stores the run-time texts.
- **Tests:**
  - route tests as `crates/clax-server/tests/api_permissions.rs` is written: agent 403 `not_for_agents`, page 403 `not_for_pages`, person 403 `admin_only`, cross-origin 403, stale version 409;
  - a `changes` diff after a second publish;
  - `shared_writes` for two packs writing `cards`;
  - the regenerated route table (`the_contract_route_table_is_the_declared_one`).
  Run `just test-affected`.
- **Depends on:** T3, T4.
- **Risk:** medium. A large view, and the route table golden.

### T6: the approval screen in the web shell
- **Goal:** the bar names packs that wait; a dialog shows the diff, needs, writing operations, agents and shared collections, with thread-run ticks; the panel withdraws.
- **Files:** `web/shell/src/api.ts` (`PendingPack`, `PackView`); `caps/approval.ts` (`barText` with packs, `approvePack`, `withdrawPack`); new `ui/PackApprovalDialog.svelte` and `ui/line-diff.ts`; `ui/ApprovalBar.svelte`; `ui/StageIsland.svelte`; `ui/PermissionsPanel.svelte`; `ui/permissions-model.ts`.
- **Tests:** vitest beside `caps/approval.test.ts`, `ui/approval-dialog.test.ts`, `ui/permissions-panel.test.ts`; a line-diff unit test; one `web/e2e` spec approving the board pack. Run with `just web-test` and `just web-e2e`.
- **Depends on:** T5. It can run in parallel with T7, T8 and T9.
- **Risk:** medium. Bundle budgets (`web/perf/bundle-budget.json`), and the dialog's focus and inert rules (`ApprovalDialog.svelte:1-20`).

### T7: `LibraryProvider`, `LibraryResolver` and the run-loop changes
- **Goal:** a binding with `scope.pack` is served by a fresh library call per outer call, journaled with its inner places and charged on `library.compute`.
- **Files:** new `crates/clax-bot/src/library.rs`; `src/lib.rs`; `src/registry.rs` (resolver doc, a `ChainResolver`); `src/script.rs:415-425`; `crates/clax-store/src/bot_runs.rs:2704-2735`; `crates/clax-bot/Cargo.toml` (`clax-pack`, `clax-pack-run`); `scripts/check-crate-layers.py` (`"clax-bot": … | {"clax-pack", "clax-pack-run"}`); then `just bazel-sync`.
- **Interfaces:** `trait LibraryEnv { fn docs(&self, row: &Run) -> Box<dyn LibraryDocs>; fn gate(&self, row: &Run, pack: &PackPin, write: bool) -> Result<(), HostError>; fn texts(&self, hash: &str) -> Result<Option<PackTexts>>; }`; `LibraryResolver::new(env, sandbox)`; `LibraryProvider`; `StoreJournal`.
- **Tests:** in clax-bot with `clax_bot_js::QuickJs` (dev) and a fake `LibraryEnv` over a scratch store:
  - the provider conformance suite (`src/provider_conformance.rs`);
  - a replayed outer call does not run the library;
  - a crash after an inner batch replays to the same write;
  - a gate refusal is journaled as an outcome;
  - inner rows are not in `calls` or the model's ops;
  - effects are not double counted;
  - usage is charged once.
  Run `just test-affected`.
- **Depends on:** step 2. Its `PackTexts` read is a trait, so it can start beside T1-T5.
- **Risk:** high. Journal places, replay and charging meet here.

### T8: binding packs into thread runs, end to end
- **Goal:** a thread run on a clax with an approved pack holds its approved operations, and the done-when holds.
- **Files:**
  - `crates/clax-server/src/routes/bot.rs:969-1013`;
  - `crates/clax-bot/src/joins.rs` (`bindings_with` takes packs, name meets drop, the 7 cap);
  - new `crates/clax-server/src/bot_library.rs` (`ServerLibraryEnv`);
  - `crates/clax-server/src/bot.rs:1182-1222` (install the chain resolver);
  - `crates/clax-http/src/bot.rs` (`Bot::packs`);
  - `routes/bot.rs:1544-1553`, `:1674-1720` (`library` for the person, removed for readers);
  - new `crates/clax-server/tests/api_claxbot_packs.rs`, listed in `tests/integration.rs`.
- **Tests:** with `clax_testkit::fake_messages` scripting the model (as `crates/clax-server/tests/api_claxbot_run.rs:1-40`):
  - publish the board pack, approve with `thread_ops: ["board.cards","board.move"]`, comment to ClaxBot; the scripted script calls `clax.board.move("c1","Doing")` and the card's document moves;
  - withdraw, then a second scripted call answers `forbidden` in the step's calls;
  - a reader's view shows `board.move` and `ok` and no `library`;
  - a host join named `board` drops the pack;
  - 9.4: a serving hash with lower `data` gets `forbidden` `pack_data_changed` on write.
  Run `just test-affected`, then `just worker-test` for the Worker's unchanged runs.
- **Depends on:** T4, T5, T7.
- **Risk:** high. The first path through every part.

### T9: ClaxBot's words for a pack
- **Goal:** a pack binding is introduced by the paragraph of section 6, and a host keeps its own.
- **Files:** `crates/clax-bot/src/prompt.rs:713-811`; `src/prompt/joined.rs`; two new goldens; `docs/contract.md:11700`.
- **Tests:** goldens written with `CLAX_UPDATE_GOLDEN=1 bazel run //crates/clax-bot:clax_bot_lib_test` and reviewed; existing goldens byte for byte. Run `just test-affected`.
- **Depends on:** T7 (the scope's shape only). It can run in parallel with T8.
- **Risk:** low.

### Parallel work
- T1 → T2 → {T3 ∥ T4} → T5 → T6.
- T7 runs beside T1 to T5.
- T8 needs T4, T5 and T7.
- T9 ∥ T8 ∥ T6 (no shared files).

## 10. Where the design or the reference cannot be built as written

1. **Reference 12, `clax.json`.** `{"bot": {"packs": ["board"]}}` is refused today: "clax.json must hold capabilities" (`manifest.rs:41-44`). Either make `capabilities` optional (T1, Q3) or write `{"capabilities": {}, "bot": {"packs": ["board"]}}` in the example.
2. **Reference 1.1 and A5, "every directory directly under `packs/` is listed".** Applied to every clax, this refuses the next publish of an existing page that has a `packs/` directory of its own. Proposed wording: "When `clax.json` has a `bot` member, every directory directly under `packs/` is listed. Without one, `packs/` is ordinary files."
3. **Design, "How a pack reaches a run": "binds as a host's surface binds".** A host's join binds only into the sender's own runs, with no agent grant and no one else's words (`bot_joins.rs:107-134`), because it acts outside Clax. Add: "A pack binds into every thread run on its clax, whoever's comments it answers, since it reaches nothing the run's `clax.db` does not."
4. **Design, "Packs count toward the surfaces a run may hold".** Hosts' joins share those 7 (`joins.rs:30-33`). Add: "Joined hosts come first, then packs in name order, up to the seven a run may join; any past that are left out and logged."
5. **Design, "Approval": "In force: the newest published hash that is approved".** A later unapproved hash then leaves the older one in force while the page runs the newer library. State it ("…so a version whose pack waits for approval leaves ClaxBot's runs on the hash approved before it"), or choose otherwise (Q1).
6. **Design, "Keeping an older hash in force is new … Clax keeps that hash's files reachable".** Say how: "Approving a hash copies its run-time files (manifest, surface, library, skills) into Clax's store by hash, where they stay while the clax does."
7. **Registry contract** "It reads no store and waits for nothing" (`registry.rs:76-79`). The library resolver reads one kept row by hash; amend the doc comment.
8. **The design's hosted exclusion** ("Not in a pack": "the hosted Clax … wait") says nothing of publishing. Add: "A hosted Clax refuses a version whose `clax.json` lists packs (`packs_unavailable`) until packs are built there."
9. **9.1 "Deleting the clax cancels its unended runs".** Not built (`artifacts.rs:475-540`; reference 14.2). This step builds it (section 8); strike the 14.2 item once merged.
10. **`draft.publish`'s refusal code.** The design asks for a refusal the model can act on. `clax.d.ts:137` declares `invalid`; this step uses it, with the refusals in the message, so no declaration or golden changes.

## 11. Questions for the owner

- **Q1. An unapproved newer hash: does the older approved one stay in force?** Recommend yes, as 9.1 reads. Every edit would otherwise take the pack away from ClaxBot until approved. The cost: the page and ClaxBot may run different libraries until then.
- **Q2. Is a `packs/` directory without `bot` in `clax.json` ordinary files?** Recommend yes (item 2), so no existing page stops publishing.
- **Q3. May `clax.json` omit `capabilities`?** Recommend yes, absent meaning `{}`, so the reference's example is valid as written.
- **Q4. On the hosted Clax, refuse versions that list packs (`packs_unavailable`), or accept them checked statically and never bind them?** Recommend refusing. A version is published only when its packs pass, and the Worker runs no tests yet.
- **Q5. When joined hosts and packs together pass 7, which are left out?** Recommend packs, by name order. That keeps today's runs as they are.
- **Q6. Do packs bind into runs started by an agent's grant, and runs whose threads hold others' comments?** Recommend yes (item 3). The library acts as the run's person, under the grant's narrowed rights (`db_caller`), so it widens nothing.
- **Q7. Is the hosted maker the approver, as for capabilities (`permissions.rs:84-90`)?** Recommend yes. With Q4 it does not arise yet.
- **Q8. Does cancelling a deleted clax's runs belong to this step?** Recommend yes. It is one transaction and a wake, and the gate needs the approvals gone in any case.

## 12. As built

T1 to T9 are built, but for section 8. Where the code departs from sections 1 to 11:

- **Since 07aee21c7 there is no pack approval and no states.** A pack is part of the clax's source: a new run binds the pack of the clax's current version, only once its cases passed on this build (400 `tests_failed`, 409 `tests_inconclusive`), and pins that hash until it ends (`clax_store::pack_runs`, which replaced `pack_approvals`; migration 72, edited in place, has no `pack_approvals` table). T4 to T6 below, as built, were removed by that change.

- **T1** as planned, `capabilities` optional (Q3), `bot.packs` checked for shape in `clax_core::manifest` (lowercase words, each once). Not in the plan: a change of `bot` (a name added, removed or reordered, or `bot` dropped) needs what a change of the declaration needs, `admin_only` for anyone else, on every channel (4f72e2d3d); an administrator's publish reads no `clax.json` to decide it (1ac867a44).
- **T2** as planned, in migration 72 (`PACK_VERSIONS_MIGRATION`); since 07aee21c7 `pack_versions` also records what a run needs of each pack and `pack_texts` its files by hash. Whether a version lists packs is read from its `clax.json` whenever it holds a `packs/` path, not inferred from the version below; a draft carries its app's `packs/` files; a thread move between live pages refuses to copy a version that lists packs, since that copy records no rows (cc5cbb174).
- **T3** as planned, with a cache of the answers for the last `clax_server::packs::cached()` checked sets of pack files. A file over its size limit is refused by the size the store recorded before any file is read. Since 15b403fa5 a hosted native daemon checks, tests and records packs as a local one does, and the Worker installs the check with its sandbox's tests (`install_pack_check`, `crates/clax-worker/src/instance.rs`); only a store with no check installed refuses a version that lists packs, `packs_unavailable`.
- **T4.** States as section 2 says, but **serving** was every approved hash not withdrawn and not in force (record b06c6c56). Since 07aee21c7 there are no states: a run's call asks only whether a version of the clax carried its pinned hash (`pack_callable_in`). `pack_texts` keeps every file of a hash but `cases/`, `agents/` included, until no version carries the hash. Since d893e6e61 deleting a clax stops all its runs (section 8).
- **T5.** The routes were built as section 3 says. Since 07aee21c7 they, `approvable`, `tests.refused` and `pending_packs` are gone; `GET /api/artifacts/<id>/packs` (`routes/clax_packs.rs`), for whoever may read the clax, lists the current version's packs (tests with whether they bind and why, needs, operations, `depends_on`, files) and the older hashes unended runs still use.
- **T6** was built as planned. Since bf70d88a1 and 07aee21c7 the shell's approval bar, dialog, review and permissions rows are gone, and a thread run holds every operation its pack's library defines (`library_operations`), so there are no ticks.
- **T7.** The library provider as planned, with `Answer::interrupted` (later `Answer::abandoned`) for a call stopped after its write reached the store: the script is told nothing and the step made again replays the call, writing nothing twice. A library call is gated before it runs only when no earlier attempt began it (db0185488), and a landed batch's row is journaled with no guard that can refuse it. The gate is the run's person still reaching the clax and a version of the clax having carried the pinned hash. A library call is an audit record (`bot.script`, with `library`); since 0c2ddcc1f the step view gives each pack call `library: {calls, logs?, compute?}` from its journaled trace, logs and compute to the run's person and admins alone. Library compute was charged on `script.compute` until step 2's T7. Since 7254d0826 calls are invoked on the step's library service (`StepServices`), not a sandbox per call.
- **T8** as planned. Packs past the seven a run joins, and packs whose name a join takes, are left out at start with why (`limit`, `name_taken`) (db0185488), beside `tests_failed` and `tests_inconclusive` for a pack whose tests have not passed on this build (`waiting` and `withdrawn` went with approval, 07aee21c7). Packs with dependencies were left out `unsupported` until step 4's T5 bound them. `Bot::packs` is true on every native daemon, local or hosted (15b403fa5), and on the Worker (5c4ff80d7).
- **T9** as planned (`pack_note`), and the packs a run was made without are named in a section of their own with why, so the model can say so when a request needs one (83bedfc65). The goldens are `prompt.system.thread.pack-board-skills.golden` and `prompt.system.thread.pack-board-no-skill.golden` (step 5).
- **Left out:** nothing now: section 8 was built in d893e6e61, and the approval view T5 lists is gone.
