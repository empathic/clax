# Step 4: the page uses a pack, and packs depend on packs

Design: `docs/superpowers/specs/2026-11-30-claxbot-packs-design.md` §5 ("The page uses a pack", "A pack depends on a pack", build order row 4). Rules: `docs/superpowers/specs/2026-11-30-claxbot-packs/pack-api.md` §8.1–8.11.

Done when: the board's page moves a card through the pack; of two tabs moving one card, the second gets `conflict`; and a second pack calls `board.move`, in the page and in a run.

Prerequisites, which come from other steps:
- **Step 1, `clax-pack`:** the validator, the map from each operation to the local function it is bound to, and the 8.4 transform. `clax.json` must accept `bot.packs`; today `crates/clax-core/src/manifest.rs:33-37` refuses every key but `capabilities`.
- **Step 2, the library provider:** a fresh sandbox per call, `needs` enforced, `one_write`, the pinning rule, settlement under 8.8, and journal places for a library's own calls.
- **Step 3, approval:** needed for the "in force together" rule of 8.10.
- **`db.batch` on ClaxBot's own surface,** and document errors mapped to their codes. Today `host_error` turns them into `internal`; see pack-api §14.4.

## 1. How a capability reaches a page today

- **`window.claude`.** It is installed once, frozen, as `{use, assetUrl}` (`web/bridge/src/bridge.ts:209-218`). `use(name)` is memoised per name, never rejects, and resolves on a later microtask (`web/bridge/src/use.ts:9-22`).
- **Which side answers.** The page's own origin answers `db`, `assets`, `user` and `room` (`web/bridge/src/capabilities.ts:31`), through the lazy `origin` part. The framing shell answers the rest, through the `caps` part (`bridge.ts:179-183`).
- **Lazy parts.** Each loads on first need, never before the page has parsed, under a time limit and with retries (`bridge.ts:168-172`, `web/bridge/src/part-loader.ts:18-47`). A part is fetched by `import()` from `/_clax/bridge/<hashed name>` (`web/bridge/src/parts-url.ts:18-31`). The part list lives in `web/bridge/src/part-names.ts:7` and `web/bridge/src/parts/types.ts:11-20`. Unit tests use `web/bridge/src/parts-static.ts:23-34`.
- **Gating `db`.** `use("db")` resolves only when the artifact's declaration in force includes `db` (`web/bridge/src/caps/origin.ts:55-69`). The declaration is read once from `GET /_clax/api/artifact` (`origin.ts:34-45`).
- **What `db` does.** `web/bridge/src/caps/db.ts` holds refs, query builders and snapshots. `web/bridge/src/caps/origin-client.ts` turns calls into site requests:
  - every page write is last-writer-wins: `lww: true` on PUT, PATCH and DELETE (`origin-client.ts:229-235`);
  - no page write uses `if_version` or `docs:batch`;
  - errors are mapped to `db.d.ts` codes, so a conflict reads as `invalid_argument` (`origin-client.ts:55-67`);
  - queries fetch every page, 1000 at a time (`origin-client.ts:174-196`);
  - writes in the Clax app go through the shell (`relay`, `origin-client.ts:112-120, 141-142`).
- **Size budgets** (`web/perf/bundle-budget.json`, checked by `web/scripts/bundle-size.mjs`): the eager `bridge` is 7253 B gzip; `partOrigin` is 11136 and `partCaps` 9216.
- **Typing.**
  - `web/contract/0.3.0/claude.d.ts:1-56` declares `use` as "the one way to reach a capability" and says the contract "promises nothing on it but `use`" (`:22`).
  - Clax's additions are in `web/contract/clax-extensions.d.ts`. `interface Claude { assetUrl(id) }` (`:584-595`) is the precedent for a method on `claude` beside `use`.
  - `web/bridge/test/capabilities.test.ts` checks the method lists against the `.d.ts` files.
- **Contract version.** `CONTRACT_VERSION = "0.3.0"` (`crates/clax-core/src/model.rs:169`). `clax-extensions.d.ts` is unversioned and additive.

**Recommendation: `claude.pack(name)`.** Declare it on `interface Claude` in `clax-extensions.d.ts`, beside `assetUrl`.
- `use(name)` resolves a namespace that a `capabilities` declaration grants. A pack is declared in `bot.packs`, takes an argument, and is not a capability.
- No contract bump is needed.
- An older bridge has no `pack` member, so the page writes `await claude.pack?.("board") ?? null`. 8.11 should show this form.
- Behaviour: memoised per name, never rejects, and resolves on a later microtask, as `use` does.

## 2. What an artifact's site serves, and how the library is loaded

- **Files are served.** `/…` serves the current version's files and `/_clax/v/<n>/…` version `n`'s (`crates/clax-server/src/routes/site.rs:5-8, 57-67`). Any safe relative path is published, apart from `_clax/…` (`crates/clax-core/src/publish.rs:193-238`). So `packs/board/lib.js`, `pack.json` and `surface.d.ts` can be fetched as plain files today.
  - `.js` is served as `text/javascript` (`publish.rs:419-436`).
  - `.d.ts` gets whatever `mime_guess` gives `.ts`. Answers carry `nosniff`.
- **Content security policy.** The default `self` lockdown (`crates/clax-http/src/content_policy.rs:45-52`) allows `script-src 'self' 'unsafe-inline' 'unsafe-eval' data: blob:` and `connect-src 'self'`. So `new Function`, `import()` of a blob URL and same-origin module imports all work. A page's own `<meta>` policy, or an `unrestricted` site (`crates/clax-server/src/routes/content_security_policy.rs:1-24`), may forbid eval and blob; it rarely forbids `'self'`.

Options:
- **(a) Import `packs/<name>/lib.js` as a real module and call its exports.** Breaks the rules:
  - the module's top level runs once per page, not per call (8.9);
  - `clax` would have to be a global, so it is shared by concurrent calls and cannot carry the per-call one-write and pinning state;
  - the page could replace it.
- **(b) Fetch the text, transform it, and evaluate it with `new AsyncFunction("clax", body)`.**
  - The transform needs a module parser in the page; it is `oxc` in Rust.
  - It needs `'unsafe-eval'`.
  - It does give each call its own `clax`.
- **(c) Recommended: a site route that returns a prepared module.** `GET /_clax/api/packs/<name>/lib.mjs?version=<n>`, made by `clax-pack` from the same S′ as 8.4 (exports blanked to spaces):

  ```js
  export default async function (clax) { <S′ line 1>
  <S′ lines 2…>
  return await {"cards": cards, "move": move, "columns.list": listColumns}[arguments[1]](...arguments[2]);
  }
  ```

  - Each call runs the function anew, so the top level is fresh per call, as in a sandbox.
  - `clax` is a parameter, so there is no global to tamper with and each call has its own.
  - `arguments` cannot be rebound in strict code, so the call line introduces no name a library could shadow.
  - Line N of `lib.js` is line N of the module.
  - It needs only `script-src 'self'`, and the module is cached per version.
  - The page and the sandbox run the same function body. Only the first line's prefix and the call line differ, and a `clax-pack` test pins that.
  - In the page this is advice, not a wall: the library still sees the page's globals (8.11 already says so).
  - 8.3 must refuse a top-level binding named `clax`, as it refuses `JSON`. Otherwise it would collide with the parameter in the page while shadowing the global in a sandbox.

## 3. The data operations in the page

The site API's document routes are in `crates/clax-server/src/routes/site_api.rs:8-21, 93-131`, mapping to `crates/clax-server/src/routes/docs.rs`. The site decides who calls and at which level (`site_api.rs:24-36`).

| Library operation (8.5) | Request | Answer to the library |
|---|---|---|
| `collections()` | **None exists.** `docs:collections` takes the token only and ignores read rules (`docs.rs:628-662`); the site API does not mount it. Add `GET /_clax/api/docs:collections`, run as the viewer: `AppDataOp::Collections` with a caller, as runs do (`crates/clax-server/src/bot.rs:325-332`) | Paths, filtered by `needs` (3.4) in the page |
| `list(c, {limit, cursor})` | `GET docs?collection=c[&limit][&cursor]` (`docs.rs:354-410`). With no limit the store answers 100 (`crates/clax-store/src/app_data/mod.rs:656-661`; `crates/clax-store/src/docs.rs:28-30`), the same as a run (`bot.rs:361-370`) | `{docs: [{id, version, data}], next_cursor}` |
| `get(c, id)` | `GET docs/<c>/<id>`; 404 means `null`. A document the viewer may not read is also a 404 (`docs.rs:6-8`) | `{id, version, data}` or `null` |
| `query(c, {k: v})` | `GET docs?collection=c&where=[[k,"==",v],…]`: the same triples a run builds (`bot.rs:343-353`) | `[{id, version, data}]`, every match: as a run's library host does since `18bf89ab6`, the page pages through with `limit=1000` (`MAX_LIMIT`) and a cursor, counting the documents' JSON, and refuses `too_large` past `MAX_UNLIMITED_QUERY_BYTES` (`origin-client.ts` `db.lib_query`) |
| `batch(writes)` | `POST docs:batch` `{writes: [{op, path: c+"/"+id, data?, if_version?}]}` (`docs.rs:414-505`), **without `lww`**. A run's library writes with `lww` off (`clax_pack_run::LibraryDocs::batch`; reference 8.6 as merged): an unpinned `set` creates its document, and one that exists when the batch lands is `conflict`, naming the entry. With `lww` off the site refuses that entry 400 `if_version_required` with its `op` and `path`, which the page reads as `conflict` (as `clax_store::docs::script_failure` maps `DocPinRequired`). A pinned entry is checked either way (`app_data/mod.rs` `check_pin`) | `results[i] → {id, version}`. The site answers `version: null` for a delete (`crates/clax-http/src/views/thread.rs:979`); the page fills in the pinned version, as 8.6 says |

A batch failure comes back as `{error: {code, message, op: <entry index>, path, current?}}` (`crates/clax-http/src/error.rs:151-157, 412-416`). The codes that matter:
- `conflict` (409, `error.rs:119-133`);
- `not_found` (404, `:98-102`), which is also how the site answers a write the rules refuse;
- `if_version_required` (400, `:139-149`): an unpinned `set` of a document that exists, read as `conflict`;
- `invalid_argument`, `withheld`, `spectator`, `not_declared`, 413 and 429.

A new `libraryError` maps these to the library's codes: `conflict`, `not_found`, `forbidden` (from `not_declared` and `withheld`), `invalid`, `too_large`, and `unavailable` (no answer, 429, `spectator`). The existing `dbError` cannot be reused: it maps to `db.d.ts` codes.

The page-side `clax.db` must itself apply:
1. **`needs` (3.2).** Same number of segments, `*` matches exactly one segment, never under `data/users` or a `{self}` prefix. The prefixes come from the pack descriptor (T1), computed on the server by `clax_core::db` (`crates/clax-core/src/db.rs:308-326`).
2. **One write a call.** A second batch, or a non-`@read` dependency call after a write, rejects `one_write`.
3. **Pinning (8.6).** Every update and delete is pinned; a set of a document this call read and found is pinned; every pin equals the version read. Otherwise the batch rejects `invalid` with the entry's index.
4. **Settlement (8.8).**

These are small, pure rules. No WebAssembly is in the bridge (`grep wasm web/bridge` finds nothing). `clax-surface` already builds for wasm32 through `clax-worker` (`crates/clax-worker/Cargo.toml:21-23`), but shipping it to browsers needs a wasm-bindgen pipeline and roughly 100 KB gzip, against parts budgeted at about 10 KB. **Recommendation:**
- the pure rules live in `clax-pack` as functions step 2 calls;
- TypeScript reimplements them;
- one JSON conformance fixture, `crates/clax-pack-run/conformance/page/*.json` (beside the runtime that runs it: `clax-pack` cannot depend on `clax-pack-run`), is held against the library runtime itself by a Rust test (`crates/clax-pack-run/tests/conformance.rs`: whole library calls in the native sandbox) and run by vitest through a Bazel filegroup added to `web/BUILD.bazel`'s `UNIT_DATA`;
- the two must agree on code, entry index and path; message text may differ.

## 4. Checking arguments and results in the page

- `Operation::check_args` and `check_result` (`crates/clax-surface/src/value.rs:175-188, 250-264`) walk a plan built from the definition.
- The manifest notation (`crates/clax-surface/src/lib.rs:215-330`; `canonical_manifest`, `crates/clax-surface/src/manifest.rs:1981`) is plain JSON. It carries everything a value check needs:
  - parameters, their optionality and access;
  - `string`, `number`, `integer`, `boolean`, `null`, `unknown`;
  - `clax:Instruction` (a string to a value check, `value.rs:1031`), `Content` and `Image`;
  - literals, arrays, records, inline objects, `$ref` interfaces with `extends`, and unions (`crates/clax-surface/src/model.rs:13-47`).
- `clax bot surface convert` (`crates/clax-commands/src/commands/bot.rs:538`) writes the same notation.

Options:
- **(a) Recommended:** the pack descriptor carries the canonical manifest, and a TypeScript checker of about 300 lines walks it. It normalises arguments the way `check_args` does (optional left out becomes `null`, trailing `null`s dropped) and bounds depth by `value_depth` (128, `crates/clax-surface/src/limits.rs:157`). Its cases join the conformance fixture.
- **(b) wasm:** see §3.
- **(c) Skip the checks:** the page would accept results a run would settle `invalid_result`, which breaks "the same function for the bot and a click".

## 5. Dependencies (8.10)

**In the page.** `clax.<dep>.<op>` loads the dependency's descriptor and module the same way and runs them with a fresh `clax` built from the dependency's own `needs`. The call:
- checks arguments and results against the dependency's manifest;
- counts toward the caller's one write when the operation's `access` is not `read`;
- carries a depth counter, and a fifth level rejects `provider_error`;
- only exposes operations listed in the caller's `needs.packs[dep]`.

Approval does not apply in the page, so neither does "in force together".

**On the server.** Today:
- a script's calls are journaled by `(run_id, step_n, seq)` (`crates/clax-store/src/bot_runs.rs:3350-3378`), with `seq` in `[0, NOTICE_SEQ = 1_000_000)` for scripts (`crates/clax-bot/src/host.rs:127`, `crates/clax-bot/src/surface.rs:672-708`);
- writes carry the operation ID `bot:<run>:<step>:<seq>` (`bot_runs.rs:3373-3378`);
- each QuickJS run has a thread of its own (`crates/clax-bot-js/src/lib.rs:6-8`), so a sandbox waiting on a host call can start a nested one without deadlock. The abandon cap still applies (`:30-33`).

A nested call needs:
1. a journal place outside the script's range, numbered deterministically across the whole call tree. The simplest is one counter per outer call in call order (calls never overlap: `surface.rs:2135-2142`), so place = `LIB_BASE + outer_seq × MAX_TREE_CALLS + n`;
2. an argument check against the dependency's surface;
3. one-write accounting shared with `db.batch`;
4. a depth count;
5. the dependency's own `needs` and pinned hash;
6. settlement under 8.8, rethrown to the caller as a host error.

**Recommendation:** step 2 reserves the nested place scheme and makes the provider's call path re-entrant (both are its own `db` journaling problem anyway). Step 4 builds dependency calls on both sides, since 8.10's "in force together" needs step 3's approval.

## 6. Testing

- **Rust.** Unit and route tests in `clax-pack` and `clax-server`, and library-provider tests in `clax-bot`. Recipes: `just test`, and `just test-affected` while working. A new `#[cfg(test)]` module carries `#[warn(clippy::disallowed_methods)]` (AGENTS.md).
- **Bridge unit tests.** vitest under `web/bridge/test`, with parts from source (`parts-static.ts`). Recipe: `just web-test`, which also runs the lint, the typecheck and the bundle gate (`//web:bundle_size`).
- **End to end.** Playwright under `web/e2e` (`web/playwright.config.ts:1-60`), against a real daemon per worker (`web/e2e/fixtures.ts`). Recipe: `just web-e2e`.
  - `publish(base, token, title, files)` (`fixtures.ts:475`) takes any files, so `clax.json` and `packs/board/*` can be included.
  - Two tabs are opened the way `web/e2e/db.spec.ts:34-40` does it.
  - For a conflict with no sleeps: `page.route("**/_clax/api/docs:batch")` holds tab B's batch until tab A's has answered, then lets it through, and B rejects `conflict`.
- **Timing rules.** `web/lint/timing.json` (oxlint `clax-timing`) and `scripts/check-test-timing.sh` forbid sleeps and wall-clock budgets in tests.
- **Plugins.** `just plugin-test` runs `scripts/test-plugins.sh`, whose `same_section "Runtime capabilities"` (`:556-562`) demands one text in docs/contract.md and five SKILL.md copies. `scripts/sync-app-prompt.sh --check` keeps the app's copies.

## 7. Documentation that must change

- **`docs/contract.md`.**
  - "Runtime capabilities" (`:7848-7965`): `claude.pack`, and the `db` bullet "page writes are last-writer-wins", which now has an exception through packs. Copy it word for word into `plugins/{claude-code,clax,pi,clax-grok,clax-antigravity}/skills/clax/SKILL.md` (and `plugins/clax-antigravity/skills/clax/references/runtime-capabilities.md`), then run `scripts/sync-app-prompt.sh`.
  - "Runtime capabilities in detail" (`:8016-8082`): the pack's errors, the version it loads, and that it is not a wall.
- **The site API tables.** The `site_api.rs` module doc (`:8-21`) and wherever contract.md lists `/_clax/api/` routes: `packs/<name>`, `packs/<name>/lib.mjs` and `docs:collections`.
- **`web/contract/clax-extensions.d.ts`.** `Claude.pack`, `ClaxExtensions.Pack`, and the pack error codes.
- **`scripts/sync-skill-tools.py`.** Concerns MCP tools only; nothing changes there unless a tool is added.
- **`docs/usage.md`, "Developing Clax".** The conformance fixture and who runs it.
- **pack-api.md §8.3, 8.10, 8.11 and §14** (§8 below).

## 8. Where 8.10 and 8.11 do not match the code

1. **8.11, "through the transform of 8.4".** The page has no parser and the sandbox body cannot be imported. Proposed: "Clax serves the library to the page as a module whose default export runs one call: S′ of 8.4 inside an async function whose parameter is `clax`, and a call line that takes the operation and its arguments from that function's `arguments`."
2. **8.3.** Add "a top-level binding named `clax`" to the refusals beside `JSON`.
3. **8.11, `db.collections()`.** No site route answers it for a viewer (`docs.rs:628-662`; `site_api.rs:93-131`). Add: "In the page it lists the collections the viewer may read that `needs` covers."
4. **8.11 and 8.8, the codes.** The site answers a write the viewer may not make as `not_found` (`docs.rs:6-8`), never `forbidden`. Add: "In the page a document the viewer may not read or write is absent: a read answers `null` or leaves it out, and a batch entry on it fails `not_found`."
5. **8.8 in the page, network failures.** Add a row: "In the page, a request the site does not answer rejects `unavailable`, retryable, whatever the operation declares."
6. **8.5, `query`.** A run's `db.query` returns at most 100 documents (`bot.rs:342-383`; `app_data/mod.rs:656-661`). Either say "at most 100 documents" or make both page through every match (recommended).
7. **8.11 and 9.4, `data`.** A tab still on an older version, whose pack has a lower `data`, keeps writing the old shape. Add: "In the page a batch from a pack whose `data` is lower than the current version's rejects `forbidden`, `pack_data_changed`."
8. **8.11, null.** "`claude.pack` is absent on a Clax without packs: write `claude.pack?.(name)`." Also: "A pack whose library answers nothing gives an object with no functions."
9. **8.10, "in force together".** Add: "Approval is not checked in the page (8.11), for a dependency either."
10. **8.6, a document read twice at two versions.** The pin must equal "the last version this call read of it".
11. **8.6, the delete's version.** The site answers `version: null` for a delete (`thread.rs:979`); the page supplies the pinned version.
12. **8.11, "the version the page is" in a draft.** Undefined. Either "In a draft preview `claude.pack` resolves `null`", or a draft parameter on the routes (question 2).

## The plan

### T1. Site routes for a pack

**Goal:** the artifact's site describes a pack of a given version, serves its library as a module, and lists collections for the viewer.

**Files:**
- `crates/clax-pack`: `page_module(text, bindings) -> String`, beside the 8.4 transform and sharing S′.
- New `crates/clax-server/src/routes/packs.rs`; `crates/clax-server/src/routes/site_api.rs` (mount it and add the `docs:collections` route for the caller); `crates/clax-server/src/routes/docs.rs`. Built without a public twin in `router.rs`: the three routes are the site's alone (the page is their only reader; the public host's per-route agent rules would need a need of their own), and under `site_access_layer` a link viewer gets what the page gets.

**Interfaces:**
- `GET /_clax/api/packs/<name>?version=<n>` answers `{name, clax_pack, data, current_data, needs, surface: <canonical manifest>, library: [op], self_prefixes: [..], module}`, or 404 when the name is not in that version's `bot.packs` or the pack is invalid.
- `GET …/packs/<name>/lib.mjs?version=<n>` answers `text/javascript`, cached immutable.
- `GET /_clax/api/docs:collections` answers `{collections: [path]}` as the viewer.

**Tests:** route tests (an unknown pack, an old version, a viewer with no read, a module equal to S′ with the expected first and last lines) and a `clax-pack` test that the module and the sandbox body agree. Recipe `just test`.

**Depends on:** step 1.

**Risk:** medium. Validating per version must be cached; and the routes sit under `site_access_layer`, so a link viewer must get the same answers as the page.

### T2. Conformance fixture of the page-side rules (Rust side)

**Goal:** one fixture defines `needs` matching, one-write, pinning, settlement and value checks, and the Rust rules pass it.

**Files:** `crates/clax-pack-run/conformance/page/{constants,needs,one_write,pins,settle,values}.json`; `crates/clax-pack-run/tests/conformance.rs`, which runs each case as a whole library call through the runtime (`call_library` over a `ScratchDocs`) and checks each pack's canonical manifest and page module and `constants.json` against Clax's; a `BUILD.bazel` filegroup visible to `//web`. Built without a `rules.rs`: checking the runtime itself, not a copy of its rules, is what keeps the two from drifting.

**Interfaces:** each case is `{given, calls: [...], expect: [{code?, index?, path?, value?}]}`.

**Tests:** `just test`.

**Depends on:** steps 1 and 2.

**Risk:** medium. Step 2 must keep these rules as pure functions, not inside the provider.

**Can run alongside:** T1, which touches different files of `clax-pack`.

### T3. The same rules in TypeScript

**Goal:** the bridge holds the page-side rules and a value checker over the manifest notation, and passes the same fixture.

**Files:** `web/bridge/src/pack/rules.ts`, `web/bridge/src/pack/values.ts`, `web/bridge/test/pack-conformance.test.ts`; `web/BUILD.bazel` (`UNIT_DATA` gains the fixture).

**Tests:** `just web-test`.

**Depends on:** T2.

**Risk:** medium. Unions, `integer` against `number`, and the depth limit must be matched exactly.

### T4. `claude.pack` and the `pack` part

**Goal:** `claude.pack(name)` resolves an object with one async function per library operation, each call running the module with its own `clax`.

**Files:**
- `web/bridge/src/bridge.ts` (add `pack` to the frozen `window.claude`).
- New `web/bridge/src/parts/pack.ts`, plus `part-names.ts`, `parts/types.ts`, `parts-static.ts`, `web/vite.bridge-parts.config.ts`.
- `web/bridge/src/caps/origin-client.ts`: `pack.describe` and `db.lib_{get,list,query,batch,collections}`, with `libraryError` and the relay.
- `web/bridge/src/caps/origin.ts`: expose the page's `Site` client.
- `web/perf/bundle-budget.json` (`partPack`).
- `web/contract/clax-extensions.d.ts`, `web/bridge/test/capabilities.test.ts`.

**Interfaces:** `pack(name: string): Promise<ClaxExtensions.Pack | null>`. A rejection is an `Error` with `code` and, for a batch, `op` and `path`.

**Tests:** vitest with a fake site covering descriptor and module, per-call state, `one_write`, the codes, and `null` for an unknown pack. Recipe `just web-test`.

**Depends on:** T1 and T3.

**Risk:** medium-high. The eager bridge has a 7253 B budget, and the Clax app's relay must carry the batch.

### T5. Dependencies on the server

**Goal:** a library's `clax.<dep>.<op>` runs the dependency's library in a fresh sandbox, checked, journaled at a nested place, counted toward the caller's one write, at most 4 deep, and only while every dependency is in force.

**Files:** step 2's library provider in `crates/clax-bot` (its session's call path), `crates/clax-bot/src/surface.rs` (nested places), and `crates/clax-store/src/bot_runs.rs` if the place range needs a guard.

**Tests:** provider tests (a nested read, a nested write followed by a batch giving `one_write`, depth 5, a replay answered from the journal, a dependency out of force giving `forbidden`) and a `clax pack test` case `sprints/cases/start.json` that calls `board.move`. Recipe `just test`.

**Depends on:** steps 2 and 3.

**Risk:** high. The place numbering must be identical on replay, and the inner call limits interact.

**Can run alongside:** T1 to T4, since it touches `clax-bot` only.

### T6. Dependencies in the page, and the end-to-end test

**Goal:** `clax.<dep>.<op>` works in the page, and the three "done when" conditions are shown in a browser.

**Files:** `web/bridge/src/parts/pack.ts` (dependencies), new `web/e2e/packs.spec.ts`, and e2e fixture files for `board` and `sprints`.

**Tests:**
- one tab moves a card;
- two tabs, with B's `docs:batch` held by `page.route` until A's has answered, so B rejects `conflict`;
- `sprints.start` calls `board.move` in the page.

Recipe `just web-e2e`.

**Depends on:** T4, plus step 1's publish of `packs/`.

**Risk:** medium. Every wait must be on an event, never on time.

### T7. Documentation and spec wording

**Goal:** the contract, the skills and the reference say what is built.

**Files:** `docs/contract.md`, the five `SKILL.md` copies and the Antigravity reference, `apps/clax_app/assets/prompt/*` (through `scripts/sync-app-prompt.sh`), `docs/usage.md`, and pack-api.md §8.3, 8.5, 8.6, 8.10, 8.11 and §14 (the wording in §8 above).

**Tests:** `just plugin-test`, `scripts/sync-app-prompt.sh --check`, `just lint`.

**Depends on:** T4 and T6.

**Risk:** low, though the six copies must stay word for word the same.

## Questions for the owner

1. **A library that reaches documents in a clax that does not declare `db`.** The site refuses it `not_declared`. Recommended: the step 1 validator refuses a pack whose `needs.db` is not empty unless `capabilities.db` is declared.
2. **Packs in draft previews.** Recommended: `claude.pack` resolves `null` in a draft for this step, and a draft parameter on the routes comes later.
3. **A page whose own content security policy refuses `'self'` scripts.** Recommended: resolve `null` and log a console warning, as a part that cannot load does.
4. **A run's `db.query` stops at 100 documents without saying so.** Recommended: page through every match in both places, under `MAX_UNLIMITED_QUERY_BYTES`, and say so in 8.5.
5. **The order of steps.** Recommended: step 2 reserves the nested journal places and keeps its rules pure, so that steps 2 and 4 can be built without rework.

## As built

T1 to T7 are built. Where the code departs from the plan:

- **T1.** The descriptor is `{name, clax_pack, hash, data, pack_data_changed, needs, surface, library, self_prefixes, module}`: it names the pack's hash, and in place of `current_data` it carries `pack_data_changed`, the store's 9.4 rule already applied (dee416cce, caa2d6199). Since 07aee21c7 the rule is `clax_store::pack_runs::data_changed`: a hash other than the current version's, when the current version's has a greater `data`, may not write; `null` when the current version carries no such pack. The module's address carries the SHA-256 of its text, which a request must give, so its year-long cache is keyed by what Clax made (18dd68c89); `version` takes a canonical decimal only. The three routes are the site API's alone, as planned.
- **T2.** The fixture is `crates/clax-pack-run/conformance/page/{constants,deps,engine,needs,one_write,pins,settle,values}.json`, run through the library runtime itself rather than a copy of its rules. `engine.json` was added (bf23548ea): calls are counted and their arguments measured in UTF-8 when made, sent one at a time once the library waits and never once its body settled.
- **T3** as planned, in `web/bridge/src/pack/{rules,values,run}.ts`; the library's site calls are the pack part's own (`pack/docs.ts`), over the site client's `send`, so a page using `db` alone loads none of them (6078f4555).
- **T4** as planned. `claude.pack` resolves `null` for a draft preview (it has no bridge), and for a module the page cannot load, saying so on the console (Q2 and Q3 as recommended), and for a pack one of whose dependencies cannot be loaded.
- **T5.** Dependencies in a run (e3b9c8b56), then one tree (caa2d6199): once a write of the tree landed no level asks its gate; the caller's gate is asked before each dependency call; nothing is written below an operation tagged `@read`; the outer call's limits are the tree's (one call limit, the CPU left, one log limit), at most `clax_pack_run::PLACE_LEVELS` deep. A dependency's `provider_error` the caller does not catch settles the caller `provider_error` (3a4a39876). Since a0734f2b7 the depth is checked at publish: step C13 refuses a chain of `needs.packs` deeper than `clax_pack::PLACE_LEVELS` (4), `dependency_too_deep`. Since 7254d0826 a run's dependency calls are invoked on the same library service as their caller's, not a nested sandbox.
- **T6** as planned (`web/e2e/packs.spec.ts`): one tab moves a card, a second tab gets `conflict`, and `sprints.start` calls `board.move` in the page.
- **T7** as planned (91afe5695).
- **Section 8, item 7.** The page applies the store's 9.4 rule, not a comparison with the current version's `data` (dee416cce; records 7508ff92 and 8baf3a80, for decision). Since 07aee21c7 that rule is against the current version's pack, there being no hash in force. It reads the rule once per page load: `claude.pack` is memoised.
- **Q1** is the validator's C16, `missing_capability` (dff7f7cf2). **Q4** is built in the library runtime and the page: a library's `db.query` pages through every match. ClaxBot's own `db.query` for a model's script still answers one page.
- **Left out:** CPU, memory and log limits for a library in the page, and a limit on a call that waits on something other than an inner call (record 0b8be88b).
