# Plan: ClaxBot packs, step 8: the `bot` capability and the open-page answerer

Contract: `docs/superpowers/specs/2026-11-30-claxbot-packs-design.md` section 3 ("The open-page provider" and its "Checked against the code"), section 7 ("Authority") and section 8; build order row 8. Done when: the page starts an agent and answers `board.selection`.

Built on:
- step 3 plan: the pack binding (scope `{"pack": {...}}`), `LibraryProvider`, `ServerLibraryEnv::gate`, `pack_approvals`;
- step 4 plan: `claude.pack`, the site routes for a pack (`/_clax/api/packs/<name>`), the bridge's lazy parts pattern;
- step 7 plan: `resolve_agent`, `create_agent_run`, tiers and limits, the agent-run routes and their state shape, page and `@waits` operations answering `unavailable` (its T5), and the per-clax live-run count.

## 1. How a capability that reaches past the page is declared, approved and gated

- **Declared** in `clax.json`'s `capabilities` (`crates/clax-core/src/manifest.rs:10-45`). `validate` (`crates/clax-core/src/capabilities.rs:25-68`) checks known names and stores any other "as given" (`:20-21`).
- **Gated:** `GATED` (`capabilities.rs:128-135`: `net, sample, account, shell, notify, share, file, camera, location`). A gated name added over the approved declaration waits (`pending`, `:228-237`); the declaration in force is the current one less what waits (`in_force`, `:239-268`); `label` (`:156-171`) names it for people.
- **Approved** by the owner (local) or the maker (hosted), never an agent or a page: `may_approve`, `approver` (`crates/clax-server/src/routes/permissions.rs:84-118`), one row an artifact (`crates/clax-store/src/capability_approvals.rs:1-18, 281-339`). An owner's approval of `sample` also writes its grant (`:318-327`).
- **`sample` end to end, the model to follow:** the server refuses `not_declared`/`not_approved` (`crates/clax-server/src/routes/sample.rs:96-127`) and `not_granted` (`:225-238`), and calls need the owner's browser (`:203-240`). In the page, a name in `ORIGIN_CAPABILITIES` (`web/bridge/src/capabilities.ts:29-31`) is answered by the page's own origin part, gated on the declaration in force read from `/_clax/api/artifact` (`web/bridge/src/caps/origin.ts:34-69`); any other name by the framing shell (`web/bridge/src/bridge.ts:179-189`; `web/bridge/src/caps/resolve.ts:19-27`), whose `isAvailable` decides (`web/shell/src/caps/availability.ts:28-50`; `sample` is owner only, `:38`). Lazy parts of their own: `PART_CAPABILITIES` (`capabilities.ts:36-39`).
- **Typing:** `sample` is typed in `web/contract/0.3.0/sample.d.ts`, registering `ClaudeCapabilityMap.sample` (`:633-635`); `claude.d.ts` declares the map and `use` (`:45-56`). `web/contract/clax-extensions.d.ts` holds Clax's namespaces (`Net` `:467-514`, `Shell` `:551-577`) and does not add to the map; `web/bridge/test/capabilities.test.ts:45-58` checks method lists against it.

### The `bot` capability
- **Declared** as `"bot": {}`. Step 8 accepts only `{}`; `pays` (section 5) is a later member, refused until then (`invalid_capabilities`).
- **Gated:** `bot` joins `GATED`, label "ClaxBot agents". Approving it is the person's word that the page may start the pack's agents and answer the pack's page operations. It grants nothing on the pack itself: the pack's own approval (step 3) still decides what a run holds.
- **Served by the page's origin,** in `ORIGIN_CAPABILITIES` and `PART_CAPABILITIES` (a lazy part `bot`), because its routes are the artifact's site API, which already knows the artifact and the viewer. In the Clax app its `POST`s go through the shell's relay like `db` writes (section 6).
- **Available** when the declaration in force has `bot` and the site's caller is the owner (`whoami` `kind: "owner"`, `crates/clax-server/src/routes/site_api.rs:567-610`). For anyone else `use('bot')` resolves `null` in step 8 (section 5).

## 2. The page's API

In `web/contract/clax-extensions.d.ts`, a `namespace Bot`, and a `ClaudeCapabilityMap` entry `bot: ClaxExtensions.Bot.Bot` (the first Clax extension in the map; the comment at `claude.d.ts:58-60` invites it):

```ts
declare namespace ClaxExtensions.Bot {
  type Handler = (...args: unknown[]) => unknown | Promise<unknown>;
  interface Serving {
    /** The operations this page answers: the pack's `page` list and its `@waits` operations it gave handlers for. */
    readonly operations: string[];
    /** Stops answering; calls in flight are answered `unavailable` by Clax. */
    stop(): Promise<void>;
  }
  type Event =
    | { type: "step"; step: number; kind: "turn" | "script" }
    | { type: "parked"; step: number; waiting_on: { surface: string; op: string } }
    | { type: "resumed"; step: number };
  interface Run {
    readonly id: string;
    on(event: "step" | "parked" | "resumed", f: (e: Event) => void): () => void;
    /** The kind's result, checked; rejects with an Error whose `code` is how the run ended (`gave_up`, `stopped`, `failed`, `cancelled`). */
    readonly done: Promise<unknown>;
    send(message: unknown, key?: string): Promise<{ seq: number; waiting: boolean }>;
    cancel(): Promise<void>;
  }
  interface StartOptions { allow?: string[]; key?: string; kept?: string }
  interface Bot {
    /** Answers this clax's page operations for runs of this viewer. Keys are dotted names (`board.selection`). One serving a page. */
    serve(handlers: Record<string, Handler>): Promise<Serving>;
    /** Starts an agent (`board/groomer`) or a variant (`clax:agents/triage-mine`) of this clax, as the viewer. */
    start(agent: string, request: unknown, options?: StartOptions): Promise<Run>;
  }
}
```

- A handler's thrown `Error` with a `code` it declares (`@throws`) settles as that code; anything else settles `provider_error`, as an outside host's undeclared code settles `invalid_result` (`judge`, `crates/clax-bot/src/bot_surfaces.rs:1725-1789`; the page's answer goes through the same judge).
- A rejected `start` is an `Error` with `code`: step 7's start codes (`unknown_agent`, `agent_stale`, `agent_widens`, `invalid_settings`, `credits_exhausted`, `too_many_runs`, `not_yet`) and `forbidden`.
- `CAPABILITY_METHODS.bot = ["serve", "start"]` and a row in `capabilities.test.ts`.

## 3. Page-scoped routes and registrations

### What a host registration is today
- The hub is pure logic (`crates/clax-bot/src/bot_surfaces.rs:1-205`): connected while a `serve` is open and for `connected_ms` (15 s) after (`:179-189`); dropped after `lease_ms` (300 s) unconnected; a new registration past the limits evicts the oldest unconnected (`oldest_unconnected`, `:2315`; `register_parsed`, `:2439-2449`). `HubLimits` defaults: 32 registrations, 8 of a name, 16 runs, 256 calls, 4 serves (`:945-975`).
- A stored registration holds `id, name, def_hash, prompt, settings, registered_by, …` and no artifact (`crates/clax-store/src/bot_surfaces.rs:62-115`). `registered_by` is always the owner (`DaemonToken::person`, `crates/clax-http/src/bot_surfaces.rs:907-913`).
- A call goes only to the registration its binding names (`outside.rs:5-8`); a registration that is not connected takes no call: `unavailable` (`bot_surfaces.rs:1229-1251`).
- `serve` is a long-poll of at most 12 s (`wire.rs:509-520`; `crates/clax-http/src/bot_surfaces.rs:719-790`) within the 30 s request deadline.

### Design: a page hub, apart from the hosts'
- A second instance of the hub (`PageHub`), with its own `HubLimits`: per `(artifact, viewer)` 8 registrations and 16 unended runs, 256 in all; eviction only among the same `(artifact, viewer)`'s unconnected ones. A page can never evict ClaxShell's host, nor another viewer's tab.
- A page registration's name is the pack's (one per pack the page serves), its definition the pack's surface at the in-force hash, and it records `artifact_id`, `viewer` and `pack_hash`. The store's `bot_registrations` gains nullable `artifact_id`, `viewer` (migration: the next free number on main), so a page registration survives a daemon restart the way a host's does not need to (it is re-made by the page's next `serve`).
- **What it may answer:** only operations the pack's manifest gives the page (`page`, plus every `@waits` operation, reference 2.1). A handler for anything else is refused at registration, 400 `not_page_operation`; an operation it does not handle is not offered to it.

### Routes, on the site API only
Mounted in `site_api.rs`'s `inner` (`:90-128`, beside `docs`) and therefore only for a caller the site admitted (`crates/clax-http/src/site_access.rs`), with the page marker `x-clax-via: page` the site sets (`site_api.rs:333-345`). The artifact is the site's, never a parameter.

| Route (`/_clax/api/…`) | Body | Answer | Refusals |
|---|---|---|---|
| `POST bot/pages` | `{registration?, operations: [dotted]}` | `{registration, operations, pack_hash}` | 403 `not_declared`, `not_approved` (as sample), `owner_only`; 400 `not_page_operation`; 404 `unknown_pack`; 429 `too_many_registrations` |
| `POST bot/pages/{reg}/serve` | `{wait_ms, answers?}` (`wire::ServeRequest` less `registration`) | `wire::ServeResponse` | 404 `unknown_registration` (another viewer's or artifact's included) |
| `DELETE bot/pages/{reg}` | none | `{}` | as serve |
| `POST bot/runs` | `{agent, request, allow?, key?, kept?, registration}` | `{run}` | step 7's start refusals |
| `GET bot/runs/{run}` | none | step 7's state | 404 `unknown_run` for a run the viewer did not start from this artifact |
| `POST bot/runs/{run}/messages`, `POST bot/runs/{run}/cancel` | as step 7 | as step 7 | as `GET` |

- The site adds the daemon's token for the owner (`site_api.rs:351-356`), so the inner handlers run as the owner, as `docs` does. The handlers accept only requests carrying the page marker and refuse every other caller of their `/api/artifacts/{aid}/bot/…` twin with 403 `pages_only`, so the owner's agents use step 7's routes and pages use these.
- `start` passes `registration`: a run a page starts sends its events to that registration's `serve` (host semantics, `docs/contract.md` "Messages to a run, and how it is going"), which is how `run.on('step')` is fed. Its `started_by` is `page:<aid>`, counted with step 7's `agent:<aid>` against the per-clax live runs.
- **Reload:** the part keeps `{registration}` per pack in `sessionStorage` (wrapped in try/catch) and registers again with it; within 15 s of the last `serve` it is still connected and keeps its calls.

## 4. Routing a page operation to an open page

- Step 7's `LibraryProvider` answers page and `@waits` operations `unavailable`. Step 8 gives it a `PageCalls` broker (an `outside::Broker`-like object over `PageHub`, `crates/clax-bot/src/outside.rs`), chosen per call:
  1. Among the connected page registrations with the run's `artifact_id`, the run's person and this pack's name, the one that served most recently. Its definition hash must equal the run's pinned pack hash; a tab on an older or newer pack is passed over (it may hold another surface).
  2. **None connected:** a `@waits` call is held by the broker with its long deadline and the run parks (`outside.rs:82-92`, `Answer::waiting_until`). When a matching page registers, the held call is offered to it. A read answers `unavailable`, retryable within its short deadline (`Delivery`, `crates/clax-bot/src/policy.rs:604-630`).
  3. **Several tabs:** the call goes to one. If that tab drops before answering or accepting, the call is offered to the next; once a tab answers `accepted` (`wire::Outcome::Accepted`, `wire.rs:529-553`), it is that tab's, and its drop settles a read `expired` and a write `unknown_outcome`, as for a host.
- The answer is checked against the operation's result type (`check_result`), journaled as any outside call, and a replayed step never asks the page again.
- **What the page is told.** A delivery carries `op`, `args`, `run` and `id`; never the run's request, words or other calls.

## 5. Viewers, payment and caps

### The minimum for step 8
- The owner only: `bot` is available to the site's owner caller; the run's person is the owner, paid as step 7 says. That meets the done-when.
- Per-clax live runs (step 7) count page-started runs too.

### What waits (step 8b, planned separately)
- **Viewers.** A run acting as the viewer needs the viewer's rights at the artifact (`clax-db` level, `crates/clax-core/src/rights.rs:63-73`), `check_bot_write_in` for a person (`crates/clax-store/src/people.rs:2052-2089`), and a person row: a link viewer or world visitor has none and cannot be a run's person.
- **Who pays.** `capabilities.bot.pays: "author" | "viewer"`. Viewer: a consent dialog in the shell before the first run, as `sample`'s grant prompt (`web/shell/src/caps/sample.ts:38-60`, `grants.ts:26-42`), kept per viewer and app. Author: the run's spend charged to the author, which `charge_in` cannot do today (it charges the run's person, `crates/clax-store/src/credits.rs:1063-1168`).
- **A daily cap per clax**, a new meter: `bot_clax_spend(artifact_id, day, credits_milli)` added in the step commit's transaction (`bot_runs.rs:2473`) from the run's `artifact_id`, checked before each turn as `affordable` checks the week (`crates/clax-bot/src/run.rs:1928-2010`), and a cap per viewer under it.

## 6. The Clax app's relay
- In the app, the bridge sends every non-`GET` site request through the shell (`relayed`, `web/bridge/src/caps/origin-client.ts:112-142`; `web/shell/src/caps/site.ts:27-60`), which the app hands to its embedded core (`apps/clax_app/lib/core/channel_relay.dart:166-185`; `crates/clax-embed/src/core.rs:745-751, 805-835`). Each hop buffers the whole answer, so a `serve` held up to 12 s completes; the room's socket is the only site route refused there (`core.rs:745-751`).
- Not verified: a timeout on the relay's path (none was found in `rpc.ts`, `ChannelRelay` or `CoreCalls.call`, `core_client.dart:97-112`). The `serve` route is a `POST`, so it takes the relay; a hold of at most 12 s is within any timeout found elsewhere in the app (none under 30 s). T6 tests it in the app lane.

## 7. Testing
- Rust: route tests in `crates/clax-server/tests/api_bot_pages.rs` (listed in `tests/integration.rs`) through the site API, with `clax_testkit::fake_messages` scripting the model.
- Bridge: vitest under `web/bridge/test` with a fake site (`parts-static.ts`).
- End to end: a new `web/e2e/bot-page.spec.ts` on `botDaemon` (`web/e2e/claxbot-daemon.spec.ts:1-19`, config `[bot] base_url` to `web/e2e/fake-messages.ts`), publishing the board pack (`publish`, `web/e2e/fixtures.ts:475-481`), approving the pack (step 3's route) and `bot` (`approve`, `:544-549`). The fake's turns: a script calling `clax.board.selection()` and returning it; a `finish` with an `Outcome`. The page serves `board.selection` from a selected card and renders `run.done`. Every wait is `expect(locator).toHaveText` or `expect.poll` on the run's state, never a timeout (`web/lint/timing.json`, `scripts/check-test-timing.sh`).
- No-tab and two-tab cases: start a run whose script calls `board.ask` (`@waits`) with no tab serving, assert the run's state is `parked` by polling the `GET`; then open the page, which answers, and assert `done`. Two tabs: tab A's `serve` is held by `page.route` until tab B has served, so B is the most recent; assert B answered.

## 8. Tasks

### T1: the `bot` capability in the core and the shell's approval
- **Goal:** `bot` is a declarable, gated capability that the owner approves like `sample`.
- **Files:** `crates/clax-core/src/capabilities.rs` (`GATED`, `label`, `validate`: `{}` only); `web/shell/src/caps/availability.ts` (owner only); `web/shell/src/caps/approval.ts` (copy); `docs/contract.md` ("Approving capabilities", "Runtime capabilities") and its five `SKILL.md` copies through `scripts/sync-app-prompt.sh`.
- **Tests:** core unit tests (pending, in force, narrow); `crates/clax-server/tests/api_permissions.rs` approves `bot`; shell vitest. `just test-affected`, `just web-test`, `just plugin-test`.
- **Depends on:** nothing. Parallel with T2 and T3.
- **Risk:** low.

### T2: the page hub and page registrations
- **Goal:** a page registration is tied to its artifact, viewer and pack, under limits apart from hosts'.
- **Files:** `crates/clax-bot/src/bot_surfaces.rs` (hub keyed by an owner key `(artifact, viewer)`, eviction within it; `HubLimits::pages()`); `crates/clax-store/src/bot_surfaces.rs` and a migration (`artifact_id`, `viewer`); `crates/clax-http/src/bot_surfaces.rs` (`PageHub` in state).
- **Interfaces:** `Hub::register_for(owner: OwnerKey, …)`, `HubLimits::pages() -> HubLimits`, `Store::page_registrations(aid, viewer)`.
- **Tests:** hub unit tests: a ninth registration of one `(artifact, viewer)` evicts only its own oldest unconnected; another viewer's are untouched; a host is never evicted by a page; reconnect within 15 s keeps calls (injected clock). `just test-affected`.
- **Depends on:** nothing. Parallel with T1 and T3.
- **Risk:** medium-high. The hub's rules are dense and its fixture (`docs/claxbot-surfaces/contract.json`) must stay byte for byte for hosts.

### T3: the `PageCalls` broker in the library provider
- **Goal:** a pack's page and `@waits` operations go to an open page of the run's person, park when none is open, and answer `unavailable` for reads.
- **Files:** new `crates/clax-bot/src/page_calls.rs`; `crates/clax-bot/src/library.rs` (step 3's provider delegates page operations); `outside.rs` (shared delivery code factored out, no behaviour change).
- **Interfaces:** `trait PageRoute { fn pick(&self, run: &RunInfo, pack: &str, hash: &str, op: &str) -> Option<RegistrationId>; }`; `PageCalls::call(cx, call) -> Answer`.
- **Tests:** with a fake `PageRoute` and a scripted hub: answered read; `@waits` parks with no page, resumes when one registers; read with no page is `unavailable`; the newest tab is chosen; a drop before `accepted` re-offers; after `accepted` a drop settles `unknown_outcome`; a tab on another hash is passed over; replay never re-asks. `just test-affected`.
- **Depends on:** step 3 T7. Parallel with T1 and T2 (its hub is a trait).
- **Risk:** high. Parking, re-offer and replay meet here.

### T4: the site routes
- **Goal:** a page registers, serves, starts, reads, messages and cancels runs through its own artifact's site, and nothing else can.
- **Files:** new `crates/clax-server/src/routes/bot_pages.rs`; `site_api.rs` (module doc table `:8-19`, `inner`); `router.rs` (the `/api` twins refusing `pages_only`); `crates/clax-http/src/agent.rs` (`ROUTES`, denied to agents); `docs/contract.md` (site API table, a section "The `bot` capability"; route table regenerated, `crates/clax-server/src/routes/guards.rs:2205-2352`).
- **Interfaces:** section 3's table; `started_by = "page:<aid>"`.
- **Tests:** `crates/clax-server/tests/api_bot_pages.rs`: a page registration is refused an operation not in `page` and not `@waits`; `serve` of another artifact's registration is 404; a non-owner site caller gets `owner_only`; a start's events reach the page's `serve`; the done-when through HTTP with the fake model. `just test-affected`.
- **Depends on:** T1, T2, T3, step 7 T5.
- **Risk:** high. Identity is the whole point: every lookup is by `(artifact, viewer)` from the site, never from the body.

### T5: the `bot` part in the bridge
- **Goal:** `claude.use('bot')` gives `serve` and `start` as typed.
- **Files:** `web/bridge/src/capabilities.ts` (`ORIGIN_CAPABILITIES`, `PART_CAPABILITIES`, `CAPABILITY_METHODS`); new `web/bridge/src/parts/bot.ts` (the serve loop: one `serve` in flight a registration, answers sent with the next, backoff on `unavailable` by the server's `retry_after`, never by a timer of its own); `part-names.ts`, `parts/types.ts`, `parts-static.ts`, `web/vite.bridge-parts.config.ts`; `web/bridge/src/caps/origin-client.ts` (routes, relay); `web/perf/bundle-budget.json` (`partBot`); `web/contract/clax-extensions.d.ts`; `web/bridge/test/capabilities.test.ts`.
- **Tests:** vitest with a fake site: handler results and thrown codes, a handler not given, `done` resolves and rejects with codes, `on('step')`, `sessionStorage` failing (private mode) still works, `null` when undeclared or not owner. `just web-test`.
- **Depends on:** T4's wire shapes (can start from them before T4 lands).
- **Risk:** medium: bundle budgets, and a loop that must stop on `pagehide`.

### T6: end to end
- **Goal:** the done-when in a browser, and the no-tab and two-tab rules.
- **Files:** new `web/e2e/bot-page.spec.ts`, fixture files for the board pack and a page; `web/e2e/app-site.spec.ts`'s pattern for one run in the Clax app lane if that lane runs the relay.
- **Tests:** section 7. `just web-e2e`.
- **Depends on:** T4, T5.
- **Risk:** medium. Every wait must be on state, never on time.

### Parallel work
T1 ∥ T2 ∥ T3 (a worktree each) → T4 → T5 (may start beside T4) → T6.

## 9. Where the design cannot be built as written

1. **Design section 3, "the hub's long-poll `serve` works through it unchanged".** It works as transport, but a page's requests cannot reach `/api/bot/surfaces` at all: those routes take only `DaemonToken` (`crates/clax-http/src/bot_surfaces.rs:885-931`), and the site API mounts only its own table (`site_api.rs:8-22`). Wording: "…the hub's messages work unchanged over routes of the site's own, scoped to its artifact."
2. **Design section 3, "Each open page is one registration".** A page serves each pack it answers; with several packs that is one registration a pack. Wording: "one registration for each pack whose page operations it answers".
3. **Surfaces design, "Registration and authority", the page row: "Its runs act as the viewer".** In step 8 they act as the owner, the only viewer `bot` is available to. Add to the packs design, section 7: "Until viewers other than the owner are built, `bot` is available to the owner alone."
4. **Design section 7, "Spending on a model … once per app, as `sample` asks it".** `sample`'s grant is per artifact, not per viewer (`sample_grants`, `crates/clax-store/src/sample_grants.rs:24-45`), and `sample` is owner only. A viewer's consent is new storage, per viewer and artifact.
5. **Design section 3, "A page that is closed mid-run is a host that went away: reads answer `unavailable`".** Add the several-tabs rule: "A call goes to the open page of the run's person that served last; if it closes before taking the call, the next one is asked."
6. **Design section 2's picture: `bot.start('board/groomer')` resolves an outcome.** `start` resolves a run handle whose `done` resolves the outcome, as section 3's example writes; make the picture match.

## 10. Questions for the owner

- **Q1. Is `bot` served by the page's origin (the site API) or by the shell?** Recommend the origin: the site already knows the artifact and the viewer, and the shell cannot hold a long-poll for the page without new relay work.
- **Q2. Is `bot` gated (approved like `sample`)?** Recommend yes: it lets the page spend and start runs.
- **Q3. Step 8 for the owner only?** Recommend yes; viewers, payment, consent and the per-clax daily cap as step 8b.
- **Q4. Which tab answers?** Recommend the one that served most recently, re-offered on a drop before it accepts.
- **Q5. Limits for pages?** Recommend 8 registrations and 16 unended runs per artifact and viewer, 256 page registrations an instance, all settings.
- **Q6. Do page registrations need storage, or only memory?** Recommend the columns on `bot_registrations`, so a run parked on a `@waits` call finds its viewer's page again after a daemon restart without a host's re-registration rules.

## 11. As built: T3 to T6

Where the build departs from sections 2 to 4 above:

- **Routes.** The `bot` routes are mounted in the site API's own router and in no other (`crates/clax-server/src/routes/site_api.rs`, `routes/bot_pages.rs`), so no `/api/artifacts/{aid}/bot/…` twin exists and none needs refusing `pages_only`; a request without the site's page marker is refused `pages_only` all the same. Since 6458e73b4 the same routes and the pages' hub serve the Worker, whose alarm drives the hub's timer. A registration binds the pack of the clax's current version, refused when it has none or while its tests have not passed on this build (`tests_failed`, `tests_inconclusive`; 07aee21c7). `POST bot/pages` takes `pack` (a page that only starts runs registers with no operation), and there is no `DELETE`: the hub has no way to drop a registration, so `Serving.stop()` registers again with no operation and a call already sent is answered `unavailable`.
- **Hash.** A page's registration is kept with the pack hash its page registered at and the operations it named (`clax_http::bot_surfaces::PageTag`, in memory); a call goes only to one whose surface definition hash and pack hash are the run's.
- **No page.** A call that waits, made while no page is open, opens no call: the run parks until the step's start plus the wait limit, and a page's registration wakes it (`Store::runs_waiting_for_page`); a page's `serve` and registration offer it calls a closed page of the same viewer had not accepted (`Store::reoffer_page_calls`: never sent, or a read).
- **Who pays** is `capabilities.bot.pays`, built: `"viewer"` (the default) is the only payer served; `"author"` is refused at start, `author_pays_unavailable`. Another payer than the approved one waits for approval again.
- **Not built:** `run.send` (agent runs have no messages route), `StartOptions.key`; a handler's undeclared error is sent as `provider_error`, which the hub settles `invalid_result`.

## 12. As built: T1 and T2

Where the build departs from sections 1, 3 and 5 above:

- **T1** as planned (894792bb0): `bot` is gated, labelled "ClaxBot agents", approved by the owner as `sample` is, served to the owner's view alone; since 15b403fa5, to whoever answers for the clax (`clax_server::bot::pages::answers_for`): the owner on a person's own Clax, the page's maker on a hosted one; anyone else is `owner_only`. `{}` was its only form at first; T4 added `pays` (9ffbe10e6): `"viewer"`, the default, and `"author"`, accepted and waiting for approval but refused at start, `author_pays_unavailable`, until a meter bounds it (record db674588, for decision). A version that changes the payer waits for approval again, though it adds no capability name (record fe2cdf1d, for decision). The approval's copy says what one approval allows: starting the packs' agents at any time without asking again, each on its agent's model up to the per-run credit limit, kept by later versions declaring it the same way (c8ba8740a).
- **T2** (f326eaa94). The hub keys a page's registration by its owner, `(artifact, viewer)` (`OwnerKey`, `Hub::register_for`), makes room only among that owner's own registrations and never drops a host's or another viewer's. `HubLimits::pages()` is the daemon's figures, not the plan's: `registrations_per_owner` is `registrations_per_name`'s, and the hub holds `registrations` in all, the hosts' figure, where Q5 proposed 256 (record 9a934cd5, for decision). No migration: a page's registration is kept in the hub's memory only, with no `artifact_id` or `viewer` column, and `Hub::owned` stands in for `Store::page_registrations` (record 8526d76f, for decision; its stated reason, that migration 73 was taken, no longer holds: this branch's migrations are 72 to 75). After a restart a page registers anew; T3's broker moves a closed page's calls to the viewer's next registration (`Store::reoffer_page_calls`).
- **Left out:** viewers other than the owner, or on a hosted Clax the page's maker (record 77765faa), a viewer's consent, and the per-clax daily meter (section 5, step 8b).
