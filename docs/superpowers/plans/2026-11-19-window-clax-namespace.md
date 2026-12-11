# `window.clax`: Clax's own page runtime and its declared contract — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Pages reach Clax's runtime through a structural `window.clax` under Clax's own versioned contract, with each capability versioned on its own, both declared in `clax.json`; a polyfill keeps `window.claude` working for pages written to claude.ai's contract.

**Architecture:** `clax.json` gains a root `"contract": "clax@<major>.<minor>"` and an optional `"version": "<major>.<minor>"` in each capability's config; publish validates both against what the daemon serves and stores them (the root in the existing `artifacts.contract_version` column, capability versions inside the stored declaration). Serving stamps the root into the bridge tag's `data-contract`; each capability's version reaches the bridge with its grant, and the bridge builds that version's namespace. A page declaring no root contract (every page today) also gets the `window.claude` polyfill, implemented over `window.clax`.

**Tech Stack:** TypeScript (bridge, contract `.d.ts`, e2e), Rust (`clax-core` manifest and publish, `clax-server` serving), Dart/JS (Clax app kit and prompts), Bazel via `just`.

**Spec:** this document's "Design" section (no separate spec).

## Design

Today `window.claude.use(name)` (`web/bridge/src/use.ts`, installed at `web/bridge/src/bridge.ts:205-212`) is claude.ai's contract 0.2.61, which Clax extended as 0.3.0 (`web/contract/0.3.0/`, `web/contract/clax-extensions.d.ts`). Every page is stamped with the constant `CONTRACT_VERSION = "0.3.0"` (`crates/clax-core/src/model.rs:169`, used at `crates/clax-server/src/routes/content.rs:181`), and the bridge reads it without acting on it (`web/bridge/src/meta.ts:15`). Clax will diverge from claude.ai, so it gets its own root, and a page says which contract it was written against.

### The runtime follows ClaxBot's script API

So a page and a ClaxBot script (`crates/clax-bot/src/api.d.ts.golden`) see one Clax:

- **One global, `clax`, structural.** `clax.db`, `clax.user`, `clax.room`, … are present from the first synchronous run, typed straight from the contract. No string lookup.
- **Every capability exists; an unavailable one refuses when called.** ClaxBot's sandbox knows every op whatever the run's shape and refuses an undeclared one at call time (`crates/clax-bot/src/api.rs:596-600`, `:828-833`). Likewise every `clax.<cap>` exists on every view, and its async members reject when this view cannot run the capability.
- **One error model.** A refusal rejects an `Error` whose `name` is `"HostError"`, with `code` and `retryable`, the shape `crates/clax-bot-sandbox/src/prelude.js:63-67` builds. `not_granted` (`retryable: false`) means this view cannot run the capability; transport and daemon failures keep their own codes.
- **Availability is asked, not looked up.** `clax.<cap>.available: Promise<boolean>` answers what `use()` answers today, *can this view run the capability's code*; permission still arrives on the calls. `clax.<cap>.onAvailable(cb)` reports changes while the page is open (an approval landing, a revocation).
- **Lazy.** A namespace does nothing until a member is called or `available` is read.
- **claude.ai-only names stay out of `clax`.** `files`, `mcp` and the `self` alias exist only in the polyfill.

### The manifest declares the contract, and each capability's version

- `clax.json` is `{"contract": "clax@1.0", "capabilities": {"db": {"version": "1.2"}, "room": {}}}`.
- **Two levels, versioned independently.** The root `contract` versions what every page shares: the `clax` global, `HostError`, the `Capability` members (`available`, `onAvailable`, `version`), `assetUrl`, and the manifest's own rules. A capability's `version` versions that capability's namespace alone, so `db` can go to 2.0 while `room` stays at 1.0 and the root stays at 1.0.
- **Version semantics,** for both: `<major>.<minor>` means "written against this major, needing at least this minor". Minors only add; a major may break. The daemon serves one latest minor of each major it supports, and may serve several majors of a capability at once.
- **Omitting a capability's `version` means `1.0`,** that capability's first version, never "latest": a page that never declares one keeps the API it was written against when the capability gains a major. Declaring is required only to opt into a later version.
- `version` is a reserved key in every capability's config: `crates/clax-core/src/capabilities.rs` `validate` checks it generically (string, `^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$`) before the per-capability rules, and no capability may use the key for anything else.
- **Approval follows the major.** For an approval-gated capability (`GATED`: `net`, `sample`, `shell`, `notify`, `share`, `file`, `camera`, `location`), a declaration whose major differs from the approved one is pending, exactly as a newly declared name is (`crates/clax-core/src/capabilities.rs:210-250`, and its mirror `addedCapabilities` in `apps/clax_app/lib/bundle/updater.dart`); until approved, that version's `use`/`available` answers as for any pending capability. A minor change needs no approval.
- `contract` is optional; with no root contract, capability versions are refused (`invalid_manifest`: they belong to contract 1.0), and the page is legacy.
- Publish refuses a declaration the daemon cannot satisfy: `400 contract_unsupported` naming what was asked and what the daemon serves, for the root or for any capability (a major it does not serve, or a minor above its own). A malformed value is `invalid_manifest` (root) or `invalid_capabilities` (a capability's `version`).
- It follows `capabilities`' rules (`crates/clax-core/src/publish.rs:639-649`): `publish` also takes a `contract` argument; a `contract` argument that differs from the `clax.json` sent with it is `manifest_mismatch`; omitting both keeps the stored one. A new artifact with no declaration stores `0.3.0`, the legacy value.
- The root goes in `artifacts.contract_version` (no migration: the column exists, `crates/clax-store/src/migrations.rs:39`) and is stamped as the bridge tag's `data-contract` for every version served. Capability versions live in the stored declaration, which already carries each capability's config.

### What the bridge installs

| `data-contract` | `window.clax` | `window.claude` |
|---|---|---|
| `clax@1.x` | root contract 1.x; each capability at its declared version (1.0 when undeclared) | absent |
| `0.3.0`, `0.2.61`, empty (every page published before this change, and pages that declare nothing) | root contract 1.x; every capability at 1.0 | the polyfill, contract 0.3.0 semantics |

A capability's version reaches the bridge with its grant: the answer the shell (`resolveUse`) or the page's origin (`originUse`) gives to a capability request carries the in-force `version`, and the bridge builds that major's namespace from a `NAMESPACES` table keyed by `(name, major)`. `clax.<cap>.version` exposes the version in force (`"1.2"`), or `null` until `available` resolves.

### Type definitions

Laid out per level and version, served at the same paths under `/_clax/contract/`:

- `web/contract/clax/1.0/clax.d.ts` — the root.
- `web/contract/<cap>/<major>.<minor>/<cap>.d.ts` — one per capability version, registering on `ClaxCapabilityMap`.
- `web/contract/0.2.61/`, `web/contract/0.3.0/`, `web/contract/clax-extensions.d.ts` stay where they are and stay served.

The polyfill is `{ use, assetUrl }` over `window.clax`: `use(name)` resolves `clax[name]` when `await clax[name].available`, else `null`, through one `TRANSLATE` table where later divergences between 1.x and 0.3.0 go. Its object must exist before any page script, so its install is eager and small; translations that grow large move into a lazy part (`web/bridge/src/parts/`), loaded on the first `use()`.

## Scope measurement

`git grep -lE 'window\.claude|claude\.use|claude\.assetUrl' -- ':!*.qual'` at `1ec6e7676`: **110 files, 272 occurrences.**

| Area | Files | Treatment |
|---|---:|---|
| `web/e2e` | 35 | move to `clax` with `contract: clax@1.0`; one polyfill spec stays on `window.claude` |
| `web/contract/0.2.61` | 13 | untouched (claude.ai's contract, the polyfill's type target) |
| `web/contract/0.3.0` + `clax-extensions.d.ts` | 14 | stay served for legacy pages; 1.0 is new |
| `apps/clax_app` (kit, home, prompts, Dart tests, `kit_tool.dart`) | 16 | move to `clax`, pages declare `clax@1.0` |
| `web/bridge` (src + tests) | 13 | install `clax`; polyfill over it; branch on `data-contract` |
| `web/reel` (seeds, fixtures, vignettes) | 8 | move to `clax` |
| `plugins/*/skills/clax/SKILL.md` | 4 | teach `clax` and the `contract` field |
| `web/quickstart`, `web/scripts` | 3 | move to `clax` |
| `docs/contract.md` (14 mentions), `crates/clax-core/src/wrap.rs` (comment) | 2 | rewrite |
| `docs/superpowers/plans/2026-10-26-*` | 2 | historical, untouched |

Plus the manifest and versioning path, which no grep for `window.claude` finds: `crates/clax-core/src/{manifest,publish,model,capabilities}.rs`, `apps/clax_app/lib/bundle/updater.dart` (`addedCapabilities`), `crates/clax-server/src/routes/content.rs:181`, the store's writes of `contract_version` (`crates/clax-store/src/artifacts.rs:902`, `:1404`, `crates/clax-store/src/drafts.rs:197`), the grant answers in `web/bridge/src/parts/{caps,origin}.ts`, and the MCP `publish` tool's arguments.

## Global Constraints

- Root contract identifier `clax@1.0`; capability versions `<major>.<minor>`, every capability starting at `1.0`. Type definitions served at `/_clax/contract/clax/1.0/clax.d.ts` and `/_clax/contract/<cap>/<major>.<minor>/<cap>.d.ts`. `/_clax/contract/0.3.0/` stays served unchanged.
- Manifest field `"contract"` matching `^clax@(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$`; capability config key `"version"` matching `^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$`, reserved in every capability; an undeclared capability version is `1.0`; refusal code `contract_unsupported`; legacy stored root `0.3.0`.
- A major change of a `GATED` capability waits for approval; a minor change does not. Rust (`capabilities.rs`) and Dart (`updater.dart`) agree, pinned by the same cases in both test suites.
- Error shape: `name === "HostError"`, `code: string`, `retryable: boolean`; code `not_granted` for an unavailable capability.
- For a legacy page, `window.claude` behaves exactly as today: every existing `web/bridge/test/bridge.test.ts` and `bridge-degraded.test.ts` test passes without edits.
- Bundle budgets (`web/scripts/bundle-size.mjs`) gate the eager bridge, already over budget per thread `1014d9d7`. A raise follows that thread's rule (measured + at least 32, rounded up to 64), is its own commit, and is replied on `1014d9d7`.
- No sleeps or wall-clock budgets in tests; the 10 s "host never answers" rule is tested with the injected clock the `use()` tests use today.
- No migration. "ID" in prose. Conventional commit subjects. Commit with `git -c commit.gpgsign=false commit`; no attribution lines.

## Review Focus

1. **Sync members before availability is known.** `db.collection(...).onSnapshot(cb)` and `room.on(...)` run synchronously at load. Expected: they return their handle or unsubscribe at once; if the capability is unavailable, the subscription's error callback (where its signature has one) gets `HostError{not_granted}`, otherwise nothing is delivered and nothing throws. Test in Task 3.
2. **A page that already defines `window.clax`.** Expected: the page's definition wins and the bridge warns, as with `window.claude` today; a legacy page still gets the polyfill. Test in Task 3.
3. **Upgrading an artifact.** A legacy artifact republished with `clax.json` declaring `clax@1.0`, then republished with no manifest. Expected: the second version is served `clax@1.0` (omitting keeps it) and has no `window.claude`; republishing with `{"contract": …}` removed from a `clax.json` that is still sent also keeps it. Test in Task 2.
4. **Revocation and the polyfill.** Expected: `onAvailable(false)` fires, the next call rejects `not_granted`, a `claude.use(name)` after it resolves `null`, and `await claude.use("db") === clax.db` while available. Test in Task 4.
5. **Names only one contract has.** Expected: `clax.files`/`clax.mcp` are `undefined`; `claude.use("files")`, `use("mcp")`, `use("nope")` resolve `null`; `use("self") === clax.artifact`. Test in Task 4.
6. **A gated capability's major bump on an approved artifact.** `net` approved at 1.0, republished declaring `net` at `2.0` (when a test daemon serves a 2.x). Expected: the new version's `net` is pending, `clax.net.available` is `false` there until approved; the earlier version keeps `net` 1.0; `db` going 1.0 → 1.3 needs no approval. Test in Task 2 (Rust and Dart).
7. **Two capabilities on different majors in one page.** `db` at 2.0 and `room` at 1.0 under `clax@1.0`. Expected: each namespace is its own major's; `clax.db.version === "2.0"`, `clax.room.version === "1.0"`. Test in Task 3, with a test-only `db` 2.0 entry in `NAMESPACES`.

---

### Task 1: Root and capability type definitions, served

Reply on thread `86cca0fe` (the 0.3.0 numbering) with this task's commit; its close stays the owner's.

**Files:**
- Create: `web/contract/clax/1.0/clax.d.ts`; `web/contract/<cap>/1.0/<cap>.d.ts` for `artifact assets comments db downloads permissions room sample user`, copied from `0.3.0/<cap>.d.ts` with `claude.use("x")` prose rewritten to `clax.x`, each registered on `ClaxCapabilityMap`; `web/contract/<cap>/1.0/<cap>.d.ts` for `net shell home notify share file camera location`, split from `clax-extensions.d.ts`; `web/contract/versions.json`, the one list of what the daemon serves: `{"clax": ["1.0"], "db": ["1.0"], …}` (latest minor of each served major)
- Modify: `crates/clax-server/src/shell/mod.rs:358-420` (serve every file `versions.json` names, beside `0.3.0/`), `web/bridge/src/capabilities.ts:1-4` (lists checked against the `1.0` files), `web/bridge/test/capabilities.test.ts`
- Test: the contract-route test in `crates/clax-server` beside the `0.3.0` one; `web/bridge/test/capabilities.test.ts`

**Interfaces:**
- Produces, in `web/contract/clax/1.0/clax.d.ts`:
  ```ts
  interface HostError extends Error { name: "HostError"; code: string; retryable: boolean }
  interface Capability {
    readonly available: Promise<boolean>;
    onAvailable(cb: (available: boolean) => void): () => void;
    readonly version: string | null;        // "<major>.<minor>" in force, null until available resolves
  }
  interface ClaxCapabilityMap {}            // each <cap>.d.ts merges `<cap>: <Ns> & Capability`
  interface Clax extends Readonly<ClaxCapabilityMap> { readonly contract: string; assetUrl(id: string): string }
  declare const clax: Clax;
  interface Window { readonly clax: Clax }
  ```
- Produces: `web/contract/versions.json`, read by Rust (`include_str!`, Task 2) and the bridge build (Task 3); a test asserts every listed version has its `.d.ts` and every `.d.ts` is listed.

- [ ] **Step 1:** Server test: `GET /_clax/contract/clax/1.0/clax.d.ts` and `/_clax/contract/db/1.0/db.d.ts` return 200 with the file's bytes; `/_clax/contract/0.3.0/claude.d.ts` still does; `/_clax/contract/db/9.0/db.d.ts` is 404. `capabilities.test.ts`: `CAPABILITY_METHODS` and `PART_CAPABILITIES` match the `1.0` files; `files`, `mcp`, `self` have none; `versions.json` and the files agree.
- [ ] **Step 2:** `just test-affected` — FAIL (404; missing directory).
- [ ] **Step 3:** Write the files and serve them. `HostError` codes are documented once in `clax.d.ts`.
- [ ] **Step 4:** `just test-affected` — PASS.
- [ ] **Step 5:** Commit `feat(contract): add Clax's root and per-capability contracts, versioned apart`.

### Task 2: `clax.json` declares the root contract and capability versions

**Files:**
- Create: `crates/clax-core/src/contract.rs` (`Version`, `Served`, `check`)
- Modify: `crates/clax-core/src/manifest.rs` (parse and render `contract`), `crates/clax-core/src/capabilities.rs` (`version` key in `validate`; `added`/`pending`/`in_force` treat a `GATED` major change as added), `apps/clax_app/lib/bundle/updater.dart` (`addedCapabilities`, same rule), `crates/clax-core/src/publish.rs:639-680` (check against `Served`, mismatch, keep-on-omit), `crates/clax-core/src/model.rs:169` (`CONTRACT_VERSION` becomes `LEGACY_CONTRACT = "0.3.0"`), `crates/clax-store/src/artifacts.rs:902,1404` and `crates/clax-store/src/drafts.rs:197` (write the declared root), `crates/clax-server/src/routes/content.rs:181` (stamp the artifact's root), the MCP `publish` tool's argument schema, `docs/contract.md`'s `publish` section (`contract` argument, capability `version`, `contract_unsupported`)
- Test: unit tests in `contract.rs`, `manifest.rs`, `capabilities.rs`; `apps/clax_app/test/bundle/updater_test.dart`; publish tests beside the existing `manifest_mismatch` ones; a serving test that reads `data-contract`

**Interfaces:**
- Produces, in `contract.rs`: `pub struct Version { pub major: u32, pub minor: u32 }` (`FromStr`/`Display` as `<major>.<minor>`); `pub struct Served` loaded from `web/contract/versions.json` (`Served::get() -> &'static Served`, `fn satisfies(&self, name: &str, want: Version) -> Option<Version>`, returning the served minor of `want.major` when it is `>= want.minor`); `pub fn check(root: Option<Version>, caps: &Value, served: &Served) -> Result<()>` failing `contract_unsupported` with the name, the version asked and the versions served.
- Produces, in `manifest.rs`: `pub struct Manifest { pub contract: Option<Version>, pub capabilities: Value }`, `pub fn parse(bytes: &[u8]) -> Result<Manifest>`, `pub fn render(m: &Manifest) -> Vec<u8>` (omits `contract` when `None`); the root's wire form is `clax@` + `Version`.
- Produces, in `capabilities.rs`: `pub fn version_of(cfg: &Value) -> Version` (`1.0` when absent).
- Consumes (Task 3): the bridge tag's `data-contract` is `clax@<v>` or a legacy value; the in-force declaration (with each `version`) is what the grant answers read.

- [ ] **Step 1:** Tests:
  - `parse(br#"{"contract":"clax@1.0","capabilities":{}}"#)` gives `Some(1.0)`; `{"capabilities":{}}` gives `None`; `"clax@1"`, `"clax@01.0"`, `"claude@0.2.61"`, `7` are `invalid_manifest`; an unknown key is still `invalid_manifest`
  - `validate`: `{"db":{"version":"1.2"}}` passes; `"version": 1`, `"1"`, `"v1.0"` are `invalid_capabilities`; `version_of(&json!({}))` is `1.0`
  - publish: root `clax@2.0` → `contract_unsupported`; `db` `2.0` → `contract_unsupported` naming `db`; `db` `1.1` while `1.0` is served → `contract_unsupported`; capability `version` with no root contract → `invalid_manifest`; argument `clax@1.0` with a `clax.json` of no contract → `manifest_mismatch`
  - Review Focus 3: legacy artifact → publish `clax@1.0` → publish with no manifest → publish `clax.json` `{"capabilities":{}}`: all three serve `data-contract="clax@1.0"`
  - Review Focus 6, in `capabilities.rs` and `updater_test.dart` with the same cases: `pending(approved: net 1.0, next: net 2.0)` lists `net`; `pending(net 1.0, net 1.3)` is empty; `pending(db 1.0, db 2.0)` is empty (`db` is not gated); `in_force` drops a pending major as it drops a pending name
  - a new artifact with no declaration serves `data-contract="0.3.0"`, as today
- [ ] **Step 2:** `just test-affected` — FAIL.
- [ ] **Step 3:** Implement. The `contract` argument and the `clax.json` field each resolve to `Option<Version>`; `capabilities`' existing three-way rule extends to the pair. For Review Focus 6's 2.x cases, `Served` takes an override in tests (`Served::from_json`), so no fake 2.0 `.d.ts` ships.
- [ ] **Step 4:** `just test-affected` — PASS, including every existing `data-contract`, manifest and approval test.
- [ ] **Step 5:** Commit `feat(manifest): declare the root contract and each capability's version in clax.json`.

### Task 3: The bridge installs `window.clax`

**Files:**
- Create: `web/bridge/src/clax.ts`; `web/bridge/test/clax.test.ts`
- Modify: `web/bridge/src/bridge.ts:178-212` (install `clax`; install the polyfill only for a legacy `data-contract`, via Task 4's export, `window.claude` as today until then), `web/bridge/src/meta.ts` (parse `data-contract` into `{ family: "clax", major, minor } | { family: "legacy" }`), `web/bridge/src/capabilities.ts` (`CAPABILITY_METHODS`, `SYNC_MEMBERS` keyed by name and major), `web/bridge/src/protocol.ts:90` (a capability answer carries `version`), `web/bridge/src/parts/{caps,origin}.ts` (`resolveUse`/`originUse` answer `{ ns, version }`, the version read from the in-force declaration, `1.0` for a legacy page), comments in `parts/{room,sample}.ts`, `caps/{room,sample}.ts`

**Interfaces:**
- Consumes: the bridge's existing `resolve` (`originUse` / `resolveUse`) and its 10 s no-answer rule; the in-force declaration from Task 2.
- Produces: `type Grant = { ns: unknown; version: string } | null`; `makeClax(resolve: (name: string) => Grant | Promise<Grant>, onChange: (listener: (name: string, available: boolean) => void) => void, contract: string): Clax` in `clax.ts`; in `capabilities.ts`, `CAPABILITY_METHODS` and `SYNC_MEMBERS: Readonly<Record<UsableName, Readonly<Record<number, readonly string[]>>>>` keyed by name then major (today every entry is major `1`), each `SYNC_MEMBERS` list naming the members whose signature does not return a promise (builders such as `db.doc`/`db.collection`, subscriptions such as `onSnapshot`, `room.on`, `comments.onWorking`), checked against `web/contract/<cap>/<major>.<minor>/` by `capabilities.test.ts`. A grant whose major has no entry resolves as unavailable (the daemon refused that declaration at publish, so this is a stale bridge).

- [ ] **Step 1:** In `clax.test.ts`, with the injected clock:
  - `clax.db` is a frozen object during the first synchronous run; `Object.isFrozen(clax)`; `clax.contract === "clax@1.0"`; `clax.db.version === null`
  - granted: `await clax.db.available === true`; `clax.db.version === "1.0"`; `clax.db.collection("t").get()` resolves through the resolved namespace
  - Review Focus 7: grants `db` `2.0` (test-only `NAMESPACES` entry) and `room` `1.0`; each namespace has its own major's members; versions read `"2.0"` and `"1.0"`
  - a grant at a major the bridge has no entry for: `available` resolves `false`
  - refused: `await clax.net.available === false`; `clax.net.fetch("x")` rejects `{name:"HostError", code:"not_granted", retryable:false}`
  - host never answers: `available` resolves `false` after 10 s injected
  - Review Focus 1 and 2 as written above
  - `clax.files === undefined`, `clax.mcp === undefined`
  - `data-contract="clax@1.0"` → `"claude" in window === false`; `data-contract="0.3.0"` or absent → `typeof window.claude.use === "function"`
- [ ] **Step 2:** `just test-affected` — FAIL.
- [ ] **Step 3:** Implement `makeClax`: one frozen namespace per capability, built once; `available` memoises `resolve(name)` as `makeUse` does (never in the first synchronous run, never rejects) and sets `version` from the grant; an async member awaits it, then calls the granted major's member or rejects `not_granted`; a member that major's `SYNC_MEMBERS` lists returns a handle whose async terminals do the same and whose subscriptions attach once availability resolves. The page-facing object carries the union of members across served majors; a member the granted major lacks rejects `HostError{code:"not_in_version"}`.
- [ ] **Step 4:** `just test-affected` — PASS, every existing `bridge.test.ts` test unedited. `scripts/build-web.sh` then `node web/scripts/bundle-size.mjs`; over budget → raise per the Global Constraint.
- [ ] **Step 5:** Commit `feat(bridge): install window.clax and choose the runtime by the declared contract`.

### Task 4: The `window.claude` polyfill over `window.clax`

**Files:**
- Create: `web/bridge/src/polyfill-claude.ts`; `web/bridge/test/polyfill-claude.test.ts`; `web/bridge/test/polyfill-claude.types.ts` (compile-only)
- Modify: `web/bridge/src/use.ts` (removed: its memoisation lives in `clax.ts`), `web/bridge/src/bridge.ts` (legacy pages install the polyfill), `web/bridge/src/capabilities.ts` (`ALIASES` moves into the polyfill)

**Interfaces:**
- Consumes: `Clax` (Task 3).
- Produces: `installClaudePolyfill(clax: Clax, target: Window): void` and `TRANSLATE: Readonly<Record<string, (clax: Clax) => unknown>>` (today: `self → clax.artifact`, `files`/`mcp` → `null`). A legacy page's capabilities are all granted at `1.0` (Task 3), so 0.3.0 semantics map onto each capability's 1.0; when a capability's 1.x diverges from 0.3.0, its entry in `TRANSLATE` wraps `clax.<cap>` back to 0.3.0's shape.

- [ ] **Step 1:** Tests: Review Focus 4 and 5 as written above; `use()` never rejects and never resolves during the first synchronous run; memoised per name until `onAvailable` reports a change. `polyfill-claude.types.ts`: the polyfill's `window.claude` is assignable to `Window["claude"]` from `web/contract/0.2.61/claude.d.ts` and `0.3.0/claude.d.ts`, checked by the bridge's `tsc` run.
- [ ] **Step 2:** `just test-affected` — FAIL.
- [ ] **Step 3:** Implement: `use(name)` → `TRANSLATE[name]` if present, else `(await clax[name]?.available) ? clax[name] : null`. Install with the same non-configurable `defineProperty` and warn-on-conflict as `bridge.ts:205-212`.
- [ ] **Step 4:** `just test-affected` — PASS; `bridge.test.ts` and `bridge-degraded.test.ts` unedited.
- [ ] **Step 5:** Commit `feat(bridge): window.claude is a polyfill over window.clax for legacy pages`.

### Task 5: First-party pages, kit and prompts move to `window.clax`

Every "move to `clax`" row of the scope table outside `web/e2e` and `docs/contract.md`. Pattern: `const x = await window.claude.use("x"); if (x) …` → `if (await clax.x.available) …` using `clax.x`; `claude.assetUrl` → `clax.assetUrl`; each page that does this declares `"contract": "clax@1.0"` in its `clax.json` (or the publish call that creates it).

**Files:**
- Modify: `apps/clax_app/assets/kit/{kit,map,fake-home}.js`, `apps/clax_app/home/home.js`, `apps/clax_app/assets/prompt/{system,single-call,page-contract,runtime-capabilities}.md`, `apps/clax_app/assets/prompt/{db,clax-extensions}.d.ts` (replace with the 1.0 files the prompt needs; if a script copies them from `web/contract`, change the script), `apps/clax_app/lib/agent/tools/kit_tool.dart:189`, `apps/clax_app/test/agent/tools/kit_tool_test.dart`, `apps/clax_app/integration_test/{bundle_test,ios_rig,script,tool_script}.dart`, `plugins/{clax,claude-code,clax-grok,pi}/skills/clax/SKILL.md`, `web/reel/**`, `web/quickstart/{index,ideas}.html`, `web/scripts/quickstart-page.test.ts`, `web/bridge/src/{harness,parts/test}.ts`, `crates/clax-core/src/wrap.rs:5`

- [ ] **Step 1:** Change call sites, manifests and prose. `runtime-capabilities.md` and the four SKILL.md files teach: declare `"contract": "clax@1.0"`; a capability's `version` (omitted means `1.0`; a gated capability's new major waits for approval); the `/_clax/contract/clax/1.0/` and `/_clax/contract/<cap>/<version>/` URLs; `available`/`onAvailable`/`version`; the `HostError` shape; and one line that pages declaring no contract still get `window.claude`.
- [ ] **Step 2:** `git grep -nE 'window\.claude|claude\.use|claude\.assetUrl' -- apps plugins web/reel web/quickstart web/scripts web/bridge/src crates` lists only `web/bridge/src/polyfill-claude.ts` and the SKILL.md compat line.
- [ ] **Step 3:** `just test-affected` — PASS. The Dart integration tests run on a device rig; report whether they ran.
- [ ] **Step 4:** Commit `refactor: first-party pages, kit and prompts use window.clax under contract 1.0`.

### Task 6: e2e on `window.clax`, one polyfill spec, and the contract doc

**Files:**
- Create: `web/e2e/polyfill-claude.spec.ts`: one legacy page (no `contract`) per capability family, `db`, `room`, `comments`, `assets`, `user`, written only against `window.claude.use`, working end to end in the viewer; plus one `clax@1.0` page asserting `window.claude` is absent
- Modify: the 35 `web/e2e` files; `docs/contract.md` (line 2467 "`window.claude` exists before any page script", the other 13 mentions, the manifest description, and a "Compatibility with claude.ai" subsection: the install table, `TRANSLATE`, 0.3.0 still served)

- [ ] **Step 1:** Write `polyfill-claude.spec.ts`; `just web-test` — PASS.
- [ ] **Step 2:** Move the 35 files to `clax`, declaring `clax@1.0`.
- [ ] **Step 3:** `just web-test` — PASS; `git grep -lE 'window\.claude|claude\.use' -- web/e2e` lists only `polyfill-claude.spec.ts`.
- [ ] **Step 4:** Rewrite `docs/contract.md`.
- [ ] **Step 5:** Commits `test(e2e): drive pages through window.clax; keep the claude.ai polyfill spec` and `docs(contract): window.clax, the declared contract and the claude.ai polyfill`.

### Finish

- [ ] `just check` once; a lane failing in untouched code is rerun alone and both results reported.
- [ ] `qualifier diff main`.

## Not in this plan

- **Generating the page contract from one source,** as `crates/clax-bot/src/api.rs` generates ClaxBot's declaration, argument checks and schemas. The page contract stays hand-written `.d.ts` checked by `capabilities.test.ts`. Revisit when 1.x first changes a member's signature.
- **Unifying page and script namespaces** (`clax.db` on a page has `doc`/`collection`/`onSnapshot`; in ClaxBot it has `get`/`set`/`if_version`). Shared root and error model only.
- **A second served major of any capability.** This plan ships every capability at `1.0` and builds the machinery (`versions.json`, `Served`, `NAMESPACES` by major, approval on a major change), exercised by test-only 2.0 entries.
- **A reverse polyfill** (`window.clax` over claude.ai's `window.claude`, for a Clax page opened as a claude.ai Artifact).
- **Retiring contract 0.3.0** and the legacy branch.

---

## Amendment: owner decisions (2026-11-20)

The owner reviewed the open decisions and rulings. These override the Design where they differ.

- **Every new write declares a contract.** A version can be created only with a `clax.json` naming a root contract (`clax@<major>.<minor>`), whether it is written directly or the daemon renders it from a `contract` argument or carries it forward from the previous version. A write that would produce a version without one is refused `400 contract_required`. This covers publish, create, a page's `artifact.publish`, push, app drafts and bundles, restore and fork. Existing versions are untouched and stay served legacy with the `window.claude` polyfill; nothing new can opt into legacy. This replaces keep-on-omit for the root and the "a new artifact with no declaration stores `0.3.0`" rule.
- **Apps use the same scheme.** App bundles, `set_meta` and the app's publish declare the root contract and capability versions in the same format as `clax.json`.
- **A root-contract change is gated by `admin_only`**, as a capability change is (qualifier ea7c333a).
- **`onAvailable` is live.** Approvals and revocations reach an open page as `onAvailable` events; approving a capability no longer reloads the frame. No reload across a permissions request boundary.
- **Bundle size:** accepted for this branch; a follow-up moves legacy-only code out of the eager bridge.
- Kept as built: both `Clax` (overlay) and `clax` (runtime) globals; every other ruling.

### Task 7: Every new write declares a contract

**Files:** `crates/clax-core/src/{publish,manifest,contract}.rs`, `crates/clax-store/src/{artifacts,drafts,pushes,forks}.rs`, the MCP publish tool and `plugins/pi` publish (errors), `docs/contract.md` (publish, push, restore, fork, error codes), the four SKILL.md files and synced app prompt, `crates/clax-server/tests/*`, `crates/clax-store` tests, `web/e2e` fixtures and specs that publish without a contract (they must now declare one, except the polyfill spec, whose legacy pages are made as existing versions through a test-only path).

- [ ] Tests: a create, publish, push (a commit whose tree has no `clax.json` or one without `contract`), draft, restore of a legacy version, and fork of a legacy version are each refused `contract_required`; a publish that sends no `clax.json` to a `clax@1.0` artifact carries the previous `clax.json` forward and succeeds; a sent `clax.json` without `contract` is refused (`contract_required`), never rewritten; an existing legacy version is still served `0.3.0` with `window.claude`.
- [ ] Implement; the refusal message names how to declare (`"contract": "clax@1.0"` in `clax.json`, or the `contract` argument).
- [ ] Commit `feat(publish): every new version declares a contract; refuse contract_required`.

### Task 8: Apps declare the contract in the same format

**Files:** `apps/clax_app/lib/bundle/{manifest,updater,installer}.dart`, `apps/clax_app/lib/agent/{edit_schema,tools/file_tools}.dart` (`set_meta`), `apps/clax_app/lib/clax/http_api.dart` (the app's publish), `apps/clax_app/home/manifest.json` and the kit, the app prompt (`system.md`, replacing the "declare no contract" paragraph), their tests; closes the need behind qualifier 69e435dd (owner's to close).

- [ ] Tests: a bundle manifest with `contract` and capability `version`s parses, installs and publishes them; an older manifest without `contract` is refused at install with the same `contract_required` meaning; `set_meta` takes `contract`; the home app and a kit-made app are served `clax@1.0` without `window.claude`.
- [ ] Delete Task 7's temporary exemption (`contract_exempt` in `crates/clax-store/src/artifacts.rs`: the `hidden` draft and `APP_HARNESS` clauses) and add the draft-refusal test Task 7 deferred: an app draft or app-harness artifact version without a contract is refused `contract_required`. Resolve qualifier e35cd290 with that commit.
- [ ] Tell agents up front: the MCP `publish` and `fork` tool descriptions and `INSTRUCTIONS` (`crates/clax-mcp/src/tools.rs`) say a new page declares `"contract": "clax@1.0"` (and that a legacy version cannot be forked); fix stale "a page that declares no contract" wording in the four SKILL.md files and `docs/contract.md`; one sentence in `crates/clax-bot/src/{standard,clax}.prompt.md` that a draft on a page whose `clax.json` names no contract must write one (qualifier 09562823).
- [ ] Commit `feat(app): bundles and set_meta declare the root contract and capability versions`.

### Task 9: A root-contract change is gated by admin_only

**Files:** wherever `admin_only` compares capabilities and the pin on publish and push (qualifier ea7c333a names it); tests beside the existing `admin_only` ones.

- [ ] Tests: on a hosted Clax with `admin_only`, a non-admin publish or push that changes only the root contract is refused as a capability change is; the same contract is allowed.
- [ ] Commit `fix(server): a root-contract change needs the rights a capability change does`.

### Task 10: onAvailable is live; approving does not reload

**Files:** `web/shell/src/view/artifact-controller.ts` (approve, revoke), the shell's capability host (`web/shell/src/caps/`), the bridge's grant path (`web/bridge/src/bridge.ts` `onChange`, `clax.ts`, `polyfill-claude.ts` memo), protocol messages, docs (`docs/contract.md`, `web/contract/clax/1.0/clax.d.ts` `onAvailable`, SKILL.md, prompt) replacing "reserved; a change reloads the page", qualifiers 9fc88075/17cfab96 (reply).

- [ ] Tests: approving a pending `net` while a `clax@1.0` page is open fires `clax.net.onAvailable(true)`, `available` re-resolves `true`, and the frame is not reloaded; revoking fires `onAvailable(false)` and the next call rejects `not_granted`; on a legacy page, `claude.use("net")` after the approval resolves the namespace without a reload; the e2e lane covers approve-without-reload.
- [ ] Commit `feat(bridge): deliver capability approvals and revocations to open pages as onAvailable`.

## Amendment 2: owner decisions, round 2 (2026-11-20)

These override Amendment 1 where they differ.

- **Restore may keep a legacy root** (qualifier 2975b211). A restore re-serves a prior version's exact files and declaration, so restoring a version with no root contract makes a new version served legacy (`0.3.0`, with `window.claude`). Only restore is excepted: publish, create, push, fork and drafts still need a contract.
- **A public copy starts at the first rooted version** (qualifier 1167b129). `publish_public` sends only versions whose `clax.json` names a root; legacy history stays local. A page with no rooted version is refused with a message to publish it with a contract first.
- **An editor may make the first move to `clax@`** (qualifier b2e0346d). Under `admin_only`, only a change from one `clax@` root to another needs the administrator; legacy → `clax@<v>` is an editor's to make.
- **Live pages stay exempt** from `contract_required`: recorded as a waiver on `contract_exempt` (`crates/clax-store/src/artifacts.rs`), beside alternative 2d7c67d8.
- **App bundle format 2** (qualifier e43793e2). Bundles carry `contract` under `format: 2`, so an older Clax answers "update Clax" (`too_new`) instead of "damaged".

### Task 11: Restore keeps the restored version's root

**Files:** `crates/clax-store/src/artifacts.rs` (`record_version_locked`, `VersionStep::Restore`), `crates/clax-core/src/contract.rs` (`changes_root`), `crates/clax-server/src/routes/artifacts.rs` (restore refusal text ~2115), the app's rollback/undo paths only if they special-case the refusal (`apps/clax_app/lib/{clax/api,bundle/updater,home/home_recovery,agent/tools/finish}.dart`), `docs/contract.md` (restore), tests beside `an_app_and_its_drafts_are_held_to_the_root_contract`.

- [ ] Tests: restoring a legacy version succeeds and the new version is served `0.3.0` with `window.claude`; the stored contract then reads legacy, so the next publish without a contract is refused `contract_required`; fork of a legacy version is still refused; under `admin_only`, an editor's restore is not treated as a root change (it brings back a declaration the artifact already had); the app's `_rollBackVersion` over a legacy version reports `restored: true`.
- [ ] Resolve 2975b211 with the commit, with evidence.
- [ ] Commit `feat(store): a restore keeps the restored version's root, legacy included`.

### Task 12: publish_public skips legacy history

**Files:** `crates/clax-server/src/public.rs` (`send`, ~1526-1599), its tests, `docs/contract.md` (publishing public), the four SKILL.md `publish_public` lines if they describe history.

- [ ] Tests: a page with v1–v2 legacy and v3 rooted publishes publicly as one remote version carrying v3's files (then v4 as the next); a page whose versions are all legacy is refused before any remote call, with a message to publish it with `"contract": "clax@1.0"` first; a later sync after more rooted versions sends only the new ones.
- [ ] Resolve 1167b129 with the commit, with evidence.
- [ ] Commit `fix(public): a public copy starts at the page's first rooted version`.

### Task 13: An editor may make the first move to clax@

**Files:** `crates/clax-core/src/contract.rs` (`changes_root` or its callers: `admin_change` in `crates/clax-server/src/routes/artifacts.rs` ~1099-1129, `Store::pushed_declaration` in `crates/clax-store/src/pushes.rs`), `crates/clax-server/tests/api_hosted.rs` (`an_editors_change_of_the_root_contract_alone_is_admin_only`), the ClaxBot editor message (`crates/clax-server/src/bot.rs`), `docs/contract.md` admin_only paragraphs.

- [ ] Tests: on a hosted Clax with `admin_only`, an editor's publish and push moving a legacy artifact to `clax@1.0` (with no capability change) succeed; an editor's move from `clax@1.0` to another `clax@` root is still `403 admin_only`; a capability change still needs the administrator.
- [ ] Resolve b2e0346d with the commit, with evidence.
- [ ] Commit `feat(server): an editor may move a legacy artifact to its first clax@ root`.

### Task 14: App bundle format 2

**Files:** `apps/clax_app/lib/bundle/{manifest,writer,installer}.dart` (format constant, reader), the kept-bundle readers (`exporter.dart`, `remote/merge.dart`), `docs/contract.md` ("Reading a bundle"), tests.

- [ ] Tests: `BundleWriter` writes `format: 2` with `contract`; the reader takes format 2, and format 1 without `contract` (refused at install as `contract_required`, as today) and refuses `contract` inside format 1 as `bad_manifest`; a format-3 bundle reads `too_new`.
- [ ] Supersede alternative e43793e2 with a resolve citing the commit.
- [ ] Commit `feat(app): bundles that carry a contract are format 2`.

### Task 15: Residuals from the amendment review

**Files:** `crates/clax-server/src/routes/artifacts.rs` (`LegacyScan`/`legacy_warnings` ~1729-1795), `web/shell/src/caps/artifact.ts:40`, `docs/contract.md` (publish-result warnings).

- [ ] Test: a publish that sends only a `contract` argument (no files) to a legacy artifact whose carried `index.html` calls `window.claude.use(` returns the legacy-call warning. Scan carried files whenever `manifest_put` or a `contract` argument is given, or the stored root was legacy.
- [ ] `SHELL_RECENT` spacing; docs say the warning reaches MCP and HTTP publish results, not ClaxBot draft publishes.
- [ ] Commit `fix(server): a contract-argument move warns about carried window.claude calls`.
