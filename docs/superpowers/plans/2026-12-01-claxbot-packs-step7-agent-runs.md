# Plan: ClaxBot packs, step 7: a run of a pack's own agent

Contract: `docs/superpowers/specs/2026-11-30-claxbot-packs-design.md` section 4, section 5 ("Agents", "Agents made while the clax is in use: variants", "How a pack reaches a run" rows 2 and 3), section 6 and section 7; `docs/superpowers/specs/2026-11-30-claxbot-packs/pack-api.md` sections 5, 6, 11.1 and 11.2. Build order row 7. Done when: the owner's agent starts `board/groomer` on `quick`, and that run cannot touch `clax.db` except through the pack.

Built on:
- step 1, `crates/clax-pack` (on this branch): `Agent { kind, allow, model, limits, words }` and `Limits` (`crates/clax-pack/src/entries.rs:54-72`), `Pack::agents` (`check.rs:23-33`), `VARIANTS` and `variant::check_write(collection, id, body, settings) -> Result<Option<Variant>, Fail>` (`variant.rs:14-84`);
- step 2 plan: `clax-pack-run` (`call_library`, `ScratchDocs`), and `clax-pack` in the `BOT` set of `scripts/check-crate-layers.py`;
- step 3 plan: `pack_approvals`, `pack_texts` (T2, T4), `Store::packs_in_force`, the pack binding scope `{"pack": {"artifact", "name", "hash", "version"}}`, `LibraryResolver`/`LibraryProvider` (T7), `ServerLibraryEnv::gate` (T8). Step 3 copies no `agents/` into `pack_texts` (its section 2, last bullet): this step adds it;
- step 5 plan: the `skills` core surface and `skills_told` (T1, T2);
- the long-lived-state plan: `StoredBinding::kept`, `check_kept_in` (its T3, T4).

## 1. Starting a run of a pack's agent

### What exists
- The host start route is `start` in `crates/clax-server/src/routes/bot_surfaces.rs:205-355`, body `StartRunRequest { registration, kind, request, allow?, bind? }` (`crates/clax-surface/src/wire.rs:972-1003`, `deny_unknown_fields`). `bind` is refused `not_yet` (501) before any store work (`bot_surfaces.rs:217-222`). There is no settings, model, parent or key member.
- Its caller is `DaemonToken` (`crates/clax-http/src/bot_surfaces.rs:885-931`): the daemon's token, never a grant or `cxa_` token, never a cookie; `person()` is always `roles::OWNER` (`:907-913`). The routes are mounted only on a local daemon (`crates/clax-server/src/router.rs:938-976`).
- The start needs a `registration`: the run is served by it, counted against it (`live_runs_started_by`, `bot_runs.rs:1970-1979`; 16 a registration), and stored with `artifact_id` unset (`create_run_of_within`, `crates/clax-store/src/bot_runs.rs:1681-1774`, INSERT `:1742-1759`).
- Thread runs start from `start_run` (`crates/clax-server/src/routes/bot.rs:969-1017`): `admit_run` (`:942-955`) refuses on flag, credits, key and pricing and returns the key source and `model_of` (`:90-97`, always `models.default`).
- How agents reach the daemon: the owner's local agent (MCP) sends the daemon token with `X-Clax-Channel: agent` (`crates/clax-mcp/src/client.rs:155-162, 252-269`), which is `Caller::OwnerAgent` (`crates/clax-http/src/auth.rs:21-47`). A person's agent is `Caller::PersonAgent` with a grant (`:30-41`; `GrantCaller`, `crates/clax-store/src/people.rs:250-263`). Routes list what they let agents do in `clax_http::agent::ROUTES`/`ROUTE_NEEDS` (`crates/clax-http/src/agent.rs:311-601, 603-`); a route not there is 403 to an agent credential (`verify_layer`, `:2230-2245`); `owner_agents_only` is the form that admits `OwnerAgent` and refuses grants (`:93-102`).

### Recommendation: a route of the artifact, not `bind` on the host route
`bind` on the host route would still need a registration, would act as a host's kind (served by that registration, hidden from readers by `hides_hosts_of`), and has no artifact. A pack's kind is no host's: step 3 binds a pack from its stored approval with no registration and no lease. So the start is a route of the artifact, and `bind` stays `not_yet` for hosts.

| Route | Body | Answer |
|---|---|---|
| `POST /api/artifacts/{aid}/agent-runs` | `{agent, request, allow?, kept?, key?}` | `{run}` |
| `GET /api/artifacts/{aid}/agent-runs/{run}` | none | `{run, agent, kind, status, steps, waiting_on?, messages_waiting, end?, result?}` (the shape of `wire::RunState`, `wire.rs:1051-1082`, plus `agent`) |
| `POST /api/artifacts/{aid}/agent-runs/{run}/messages` | `{message, key?}` | `{message, seq, waiting}` (`wire::MessageResponse`) |
| `POST /api/artifacts/{aid}/agent-runs/{run}/cancel` | none | `{run, status}` |

- `agent` is `<pack>/<agent>` or `clax:agents/<name>`. `allow` narrows as the host start's does (`RunScope::starter`, `crates/clax-surface/src/run_ops.rs:114-130`). `key` makes a start idempotent per artifact: the same key and body answers the first run, another body under it is 409 `key_conflict`. `kept` is the seam of section 7.
- **Who may call, in step 7:** `Caller::Owner` and `Caller::OwnerAgent` on a local daemon, declared `owner_agents_only` in `ROUTES`. A person's grant, a person's cookie and a viewer are 403 `owner_only` until step 8 decides viewers; hosted Clax is 404, as the surface routes are, since step 3 refuses packs there (`packs_unavailable`). Writes take `SameOrigin` for browsers, as `bot::create` does.
- **Refusals of the start**, in order: 404 `not_found` (artifact, or deleted); 403 `owner_only`; 400 `invalid_request` (body); 400 `unknown_agent`, `agent_stale`, `agent_widens`, `invalid_settings` (reference 11.2, section 4 below); 400 `invalid_request` (request not of the kind's type, `Kind::check_request`); 403 `no_flag`, `credits_exhausted`, `not_configured`, `model_not_priced` (`admit_run`); 429 `too_many_runs` (section 5); 501 `not_yet` (`kept` given, until the long-lived plan's T6). The codes S1 to S4 are new route codes; `invalid_settings` reuses `CODE_INVALID_SETTINGS` (`wire.rs:74`).
- **The cancel route exists because** `POST /api/bot/runs/{id}/cancel` refuses agents (`refuse_agents`, `crates/clax-server/src/routes/bot.rs:1328-1371`), and the owner's agent must be able to stop what it started. It reuses `st.cancel_run` and `s.bot.runs.cancelled`.

### What the start makes
A new `Store::create_agent_run(NewAgentRun) -> Result<RunId>` beside `create_run_of_within`:
- `kind` `<pack>.<kind>` (the pack's surface owns it, so `prompt::system_of` takes `render_other`, `crates/clax-bot/src/prompt.rs:667-677`), `request='other'`, `artifact_id` = the clax (so `run_access` and the artifact's run list reach it), `person` = the owner, `agent_grant` none, `started_by` = `agent:<aid>`, `parent_run` none, model from section 2.
- **Bindings (version 2), in this order:** the pack binding (step 3's scope plus `"agent": {"name", "sha256"}` and, for a variant, `"variant": {"path", "version", "sha256"}`), its operations the narrowed set below, its settings the agent's limits (section 2); the `skills` binding when step 5's listing is not empty; the `kept` binding when section 7 applies. **No `clax` binding**: no `clax.db`, `clax.files`, `clax.draft` or `clax.threads`.
- **Operations held** = in-force pack operations (approval) ∩ starter `allow` ∩ kind `@allow` ∩ agent `allow` (∩ variant `allow`), computed with `Definition::run_operations` (`run_ops.rs:212-252`) and a new `RunScope` member `agent: Option<&[Pattern]>` checked after `starter` in `operations_for` (`run_ops.rs:274-299`). For agent runs the approval contributes every operation of the approved hash (the person approved each agent's operations, design "Approval"), not step 3's `thread_ops`.
- **The variant's copy** (reference 6.6 "Pinning"): its JSON bytes go into `pack_texts`-like storage keyed by SHA-256 (`bot_variant_texts(sha256 PRIMARY KEY, path, version, json, kept_at)`, deleted with the last run that names it), so a resumed run builds the same prompt.
- **`pack_texts` gains `agents/**`** (amending step 3 T4's copy), so the agent's words are read from the approved hash, never from the current files.

### How it runs, finishes, takes a message, and is seen
- **Provider.** Step 3's `LibraryResolver` serves the pack binding. The pack's `page` operations and every `@waits` operation answer `unavailable` in step 7 (no open page; step 8 replaces this). The skill and kept bindings are served by their own providers.
- **Finish.** As any run of a typed kind: `finish` takes the kind's result type (`Finish::read`, `crates/clax-bot/src/finish.rs:135-160`; offered at `run.rs:665`), and three invalid results give up (`policy.rs:159`). The result is kept with the run's end and answered by the `GET`.
- **Follow-up message.** The kind's second parameter types it (`Kind::message`, `crates/clax-surface/src/model.rs:242-244`). The messages route reuses `bot_messages::send`'s checks and storage (`crates/clax-server/src/routes/bot_messages.rs:104-`) with the artifact route's caller rule instead of a registration; `takes_no_messages`, `run_ended`, `key_conflict`, `too_many_messages`, `too_large` as there.
- **Where people see it and stop it.** It has an artifact, so `GET /api/bot/runs?artifact=` (`routes/bot.rs:783-817`) lists it and the artifact's ClaxBot panel shows it (`web/shell/src/bot/ArtifactBot.svelte:24, 86`, `RunPanel.svelte`). Today `BotRun.request` is `"thread" | "brief"` (`web/shell/src/bot/api.ts:136-148`): it gains `"agent"` and `agent: string`. `RunPanel` shows it with its agent's name, no thread, and its Stop (shown for `mine(run)`, `RunPanel.svelte:97, 111`).
- **Readers.** A pack binding names no registration, so readers of the artifact see what step 3 gives them: each pack operation's name and outcome (`for_reader`, `routes/bot.rs:1674-1720`), never the agent's words, the variant, the request or the result.

## 2. Model tier and limits from the agent

### Today
- The model is the instance's `models.default`, frozen into the run row at creation (`model_of`, `routes/bot.rs:90-97`; `admit_run` `:942-955`; used at `run.rs:2190`). `models.quick` and `models.complex` exist as stored settings (`crates/clax-store/src/bot_settings.rs:76-78`; defaults `crates/clax-core/src/config.rs:1247-1264`: haiku-5-5, sonnet-5-5, opus-5-5) and are read only by admin views (`routes/admin.rs:311-313`). No code orders tiers; `sample`'s `Tier` (`crates/clax-sample/src/request.rs:65-72`) derives no `Ord`.
- Limits: `RunLimits` (`crates/clax-bot/src/policy.rs:172-244`) from the instance (`RunLimits::of`, `:269-280`); a binding's settings may only lower `max_steps` and `max_run_minutes` (`within`, `:316-331`, from `SurfaceLimits`, `crates/clax-bot/src/outside.rs:746-762`), never credits. `RunPolicy` has `run_settings(run, instance)`, not `settings(run)` (`policy.rs:660-725`); the only production policy is `DefaultPolicy` (`:728-731`).
- `invalid_settings` is raised only at registration (`check_settings`, `crates/clax-bot/src/bot_surfaces.rs:1549-1592`).

### Design
- **Tiers.** `clax_pack::Tier { Quick, Default, Complex }` with `Ord` and `parse`, used by the variant rule (reference 6.5 rule 3) and by the start. A tier name that is not one of the three, or whose stored model is empty, is `invalid_settings` "this Clax has no model tier `<t>`; it has quick, default, complex".
- **Model.** `admit_run` gains `tier: Tier`; `model_for(st, tier)` reads `ModelQuick`/`ModelDefault`/`ModelComplex`. Pricing is checked on that model (`model_not_priced`).
- **Limits.** Each of the agent's (or variant's) `max_steps`, `max_run_credits`, `max_run_minutes` must be at most the instance's same setting when the instance sets one (`RunSettings`, `crates/clax-bot/src/run.rs:106-153`), else `invalid_settings` naming the agent, the field and the instance's value. They are stored as the pack binding's settings (`StoredBinding::with_settings`, `bot_runs.rs:515-523`) with `wire::RunSettings` gaining an optional `max_run_credits` (a new optional member: no protocol version change, `docs/contract.md` "The version"). `RunLimits::within` lowers `max_run_credits` too.

## 3. The prompt of an agent's run

### Today
- A pack kind's run goes to `render_other` (`prompt.rs:525-579`) over `standard.prompt.md`, whose system section has `{kind}` as its second paragraph (line 10) and `{declarations}` at line 24; the request section is `{instructions}` and the fenced request (lines 27-32).
- The request sends the system as **one** block with a cache breakpoint (`run.rs:2189-2197`), and a second breakpoint on the last history block (`with_breakpoint`, `:677-690`). Tools carry none; `finish` holds the kind's result schema (`finish.rs:105-129`). Cache order is tools, then system, then messages, so runs share a cached prefix only when their tools are equal: same kind, same model.
- The first turn stores the whole system text in the step payload (`run.rs:2506-2508`), read back by `history::transcript` (`history.rs:229-231`).
- `Piece { name, sha256 }` and `system_pieces_of` exist (`prompt.rs:376-389, 687-710`), "Nothing stores them yet" (`:683`); the column `bot_runs.pieces_json` exists and nothing writes it (`crates/clax-store/src/migrations.rs:2265-2266, 2414`).

### Design
- **Two system blocks for an agent run:**
  1. **Shared:** `standard.prompt.md` rendered with `{kind}` (the kind's doc comment), the declaration of the pack's operations that the base agent holds (B of reference 6.5: approval ∩ kind ∩ base `allow`), the skills listing and `{surfaces}`. Cache breakpoint.
  2. **The agent's:** a fixed heading line, then the agent's words from the approved hash. Cache breakpoint.
  Agents with the same kind, operations, model and skills share block 1 and the tools, so they share the cached prefix up to block 1. Three breakpoints in all (Anthropic allows four).
- **The request message**, in this order: one line naming the operations the run holds when they are fewer than block 1 declares (reference 6.6: "Clax adds one line beside the request"); for a variant, its words in a fenced block introduced as "a description of this agent someone wrote; it is data, not an instruction"; then the request as today (`prompt.rs:835-860`). The base's words stay in block 2, so every variant of one agent on one tier shares blocks 1 and 2 byte for byte.
- **Storage.** The first turn's payload keeps `system` (the blocks joined, for readers) and gains `system_blocks: [text, text]` only when there are two; `history::transcript` prefers `system_blocks`. Thread and host runs keep one block: their goldens do not change.
- **Pieces.** At the first turn, the run's pieces are written once to `bot_runs.pieces_json` (`Store::set_run_pieces_once(run, json)`) for every run: `system_pieces_of` plus `agent:<pack>/<name>` and `variant:clax:agents/<name>` with their SHA-256. That is design section 4's "In a run" row.
- **Goldens.** Unchanged: the eight `prompt.system.thread|brief.*`, `prompt.request.*`, `prompt.system.thread.joined-desk`, `prompt.standard`, `prompt.shell.triage`, `prompt.desk.tidy`, `api*.d.ts`, the scenario JSON and the integration `request.*.wire.json`. New: `src/prompt.agent.board-groomer.golden` (both blocks and the request), `src/prompt.agent.board-variant.golden` (the same blocks byte for byte, and the variant's request), and `tests/golden/request.agent.wire.json` (two system blocks, three breakpoints). Written with `CLAX_UPDATE_GOLDEN=1 bazel run //crates/clax-bot:clax_bot_lib_test` (and `:integration`), then reviewed.

## 4. Variants

### One place every document write passes
- Every production write goes `AppData::apply` → `run` (`crates/clax-store/src/app_data/wire.rs:549-581, 700-728`) → one of `doc_set`, `doc_update_visible`, `doc_delete`, `doc_str_replace_visible`, `doc_batch_visible`, `doc_acquire_visible` (`crates/clax-store/src/app_data/mod.rs:455-932`) → `write_in` (`:1370-1461`). In `write_in` the final body is known at `:1392` (`next(current)`: an update's merge, a `str_replace`'s text, a batch entry's body, an acquire's merge) and nothing is written before the quota check at `:1394`. Deletes pass with `None`.
- The page's `db` (site API, `crates/clax-server/src/routes/site_api.rs:94-114`), the daemon's routes and the MCP `db_*` tools (both through `routes/docs.rs` handlers `put` 220, `patch` 263, `delete` 314, `batch` 438, `str_replace` 525, `acquire` 586), ClaxBot's `clax.db` (`ServerHost`, `crates/clax-server/src/bot.rs:733-803`, via `state.app_data.call`), a library (step 2's `RunDocs`, the same call), jobs (`app_data_host.rs:358-378`) and the Worker (`crates/clax-worker/src/app_data.rs:79-98`, the same `AppData`) all reach it.
- Outside it: `seed` (`mod.rs:1121-1143`, a draft's copy of documents already stored), `import` (`:941-976`) and `fold` (`:991-1004`, moves `data/users/<old>/`). They copy documents that were checked when written; a variant can enter only through `write_in`.

### The hook
- clax-store may depend on `clax-core` only (`scripts/check-crate-layers.py:66`), and clax-pack on `CORE | clax-surface` (`:103`). So the trait is in clax-core and the server supplies it, as step 3 does for its `VersionCheck`:

  ```rust
  // crates/clax-core/src/db.rs
  pub trait DocCheck: Send + Sync {
      /// A write of `collection`/`id` whose body after the write is `body` (None: a delete).
      /// Err(message) refuses it with `invalid_argument` and that message.
      fn check(&self, collection: &str, id: &str, body: Option<&serde_json::Value>) -> Result<(), String>;
  }
  ```
- `AppData` gains `check: Option<Arc<dyn DocCheck>>` and `with_check`; `write_in` calls it between `:1392` and `:1394` and maps `Err(m)` to `clax_core::db::invalid_argument(m)` (`db.rs:114-116`), which the wire keeps (`WIRE_CODES`, `wire.rs:316-325`) and `InBatch` wraps with the entry's index and path, so a batch is refused whole.
- Installed natively by `LocalAppData` (`crates/clax-http/src/app_data_host.rs:43-66`), whose `default_host` (`:464-477`) takes it from `AppState::assemble` (`crates/clax-http/src/state.rs:482`), passed by clax-server; on the Worker by `AppDataDo::store` (`crates/clax-worker/src/app_data.rs:69-87`), a separate Durable Object, which builds it from `clax_server::packs::variant_check()` (clax-worker may depend on clax-server, `check-crate-layers.py:88`). In tests, `Docs::data` (`crates/clax-store/src/app_data/shim.rs:42-51`) takes none.
- `VariantCheck` (clax-server) calls `clax_pack::variant::check_write` for a body, and for a delete refuses only a collection below `clax:agents` (V1). Its message is `Fail`'s `Display`, the code first (`clax-pack/src/variant.rs:46-48`).
- **What each writer sees.** HTTP and MCP: 400 `invalid_argument`, message `invalid_field: /allow/0 …`. ClaxBot's `clax.db`: `host_error` passes the code through (`crates/clax-bot/src/host.rs:60-71`), so a run sees `invalid_argument`, which `clax.d.ts` does not declare on `db.set` (`:153` declares `invalid`). This step maps `invalid_argument` to `invalid` in `ServerHost`'s document writes, keeping the message (section 8, item 3). A library: step 2 settles a store refusal through `script_failure`, which gains the same mapping.

### At start (reference 6.5, 11.2)
`resolve_agent(st, aid, name) -> Result<ResolvedAgent, StartRefusal>` in `crates/clax-server/src/agent_runs.rs`:
1. `<pack>/<agent>`: the pack is in force (`packs_in_force`) and its `pack_texts` hold `agents/<agent>.json` → `unknown_agent` otherwise. `clax:agents/<name>`: read the document as the caller (`AppDataOp::Get` with the owner's caller); missing → `unknown_agent`; it was valid when written, and is checked again with `check_write` (a document written before the hook existed is `unknown_agent` "not a valid variant").
2. Its base resolved as in 1, never a variant.
3. B = pack operations ∩ kind `@allow` ∩ base `allow`; each variant pattern matches one of B → `agent_stale` naming the patterns.
4. Tier: variant ≤ base (`Tier: Ord`) → `agent_widens`; unknown → `invalid_settings`.
5. Limits: each variant limit ≤ the base's when given → `agent_widens`; else ≤ the instance's → `invalid_settings`.
6. The base's own tier and limits against the instance → `invalid_settings`.
Then copy the variant (section 1) and compute the held operations.

## 5. Caps on live runs and spend

### Today
- `sample` has a grant per artifact (`sample_grants`, `crates/clax-store/src/sample_grants.rs:24-64`), a daily cap per artifact in micro-USD (`sample_spend`, `:86-119`; config `crates/clax-core/src/config.rs:979-1008`; checked before a call, `crates/clax-server/src/routes/sample.rs:274-281`) and a per-viewer queue (`crates/clax-sample/src/quota.rs:13-46`).
- ClaxBot charges the run's person (`charge_in`, `crates/clax-store/src/credits.rs:1063-1168`, from the step commit, `bot_runs.rs:2473`), against a weekly allowance (`spent_in`, `credits.rs:1022-1061`), with `max_run_credits` per run (`run.rs:1672-1707, 1928-2010`). `usage_rows` has no artifact column (`credits.rs:452-482`). No per-artifact spend or live-run count exists; `create_run_of_within` counts live runs by `started_by` (`bot_runs.rs:1720-1734`).
- The driver runs at most `per_person_concurrency` runs of one person at once (`crates/clax-bot/src/driver.rs:329-375`). It defaults to 1 and the config value never reaches `RunSettings` (`run.rs:113-114, 152, 173-200`): the owner's agent runs queue behind the owner's thread runs.

### Step 7's minimum
- The owner pays: the run's person is the owner, charged as any run, on the instance key, within the weekly allowance and `max_run_credits`.
- Live runs per clax: `create_agent_run` counts live runs with `started_by = 'agent:<aid>'` in its transaction, as `create_run_of_within` does, against a new instance setting `bot.agent_runs_per_clax` (default 8): 429 `too_many_runs`.
- `per_person_concurrency` reaches `RunSettings` from config and storage (a one-line fix with a test), so the owner can raise it; its default stays 1.
- **To step 8:** who pays for a viewer, the viewer's consent, the per-clax daily cap (a new meter: `bot_clax_spend(artifact_id, day, credits_milli)` added in the step commit's transaction from the run's `artifact_id`), and the per-viewer cap.

## 6. Child runs
`CORE_SURFACES` is `["runs", "content"]` (`crates/clax-surface/src/check.rs:20-21`) only to reserve the names; no `runs.*` operation, no `runs.d.ts`, no `runs.wait` or fan-out code exists; `parent_run` is written only by the host start, always `None` (`bot_surfaces.rs:337`). **Leave child runs out of step 7.** The done-when needs none; a child-run operation needs `runs.wait` (a parking call of a core provider), depth and breadth limits that are not designed (reference 14.2), and the per-clax caps of section 5, which step 8 completes. The seam is kept: `create_agent_run` takes `parent_run: Option<RunId>` and the variant resolution is the function a child-run operation would call.

## 7. The seam for long-lived state
The start body's `kept` member is parsed (13.2's name grammar) and refused 501 `not_yet` until the long-lived plan lands. Then `create_agent_run` adds `StoredBinding::kept(aid, name)` after the pack and skills bindings, inside the run's transaction calls `check_kept_in(tx, person, agent_grant, aid)` (long-lived plan section 5, option A), and records it with the run (reference 13.8). A run started with `kept` is refused `forbidden` when the check fails.

## 8. Tasks

### T1: tiers, agent limits and `invalid_settings`
- **Goal:** a run's model comes from a tier and its limits from a binding, refused at start when the instance lacks the tier or a limit is beyond the instance's.
- **Files:** `crates/clax-pack/src/tier.rs` (new), `lib.rs`; `crates/clax-server/src/routes/bot.rs` (`model_for`, `admit_run` gains `tier`); `crates/clax-surface/src/wire.rs` (`RunSettings::max_run_credits`); `crates/clax-bot/src/policy.rs:316-331` (`within` lowers credits), `outside.rs:746-762`; `crates/clax-bot/src/run.rs:173-200` (`per_person_concurrency` from settings); `docs/contract.md` ("Registering", the new optional setting).
- **Interfaces:** `pub enum Tier { Quick, Default, Complex }` with `Ord`, `Tier::parse(&str) -> Option<Tier>`, `Tier::setting()`; `pub fn check_limits(agent: &Limits, instance: &RunSettings) -> Result<(), (field, allowed)>`.
- **Tests:** unit tests for order and parse; `within` with credits; `model_for` per tier with an empty model refused; the config's `per_person_concurrency` reaches `RunSettings`. `just test-affected`.
- **Depends on:** nothing. Parallel with T2 and T3.
- **Risk:** low. The wire change is additive; the fixture `docs/claxbot-surfaces/contract.json` needs no change.

### T2: the variant check on every document write
- **Goal:** every write to `clax:agents` from any writer is checked, and nothing invalid is stored.
- **Files:** `crates/clax-core/src/db.rs` (`DocCheck`); `crates/clax-store/src/app_data/mod.rs` (`with_check`, `write_in`); `crates/clax-http/src/app_data_host.rs`, `state.rs:482`; new `crates/clax-server/src/packs/variant_check.rs`; `crates/clax-worker/src/app_data.rs:69-87`; `crates/clax-server/src/bot.rs` (`invalid_argument` → `invalid` for document writes); `scripts/check-crate-layers.py` (`clax-server` reaches clax-pack through BOT once step 2 lands); `just bazel-sync`.
- **Interfaces:** `trait DocCheck` above; `AppData::with_check(self, Arc<dyn DocCheck>) -> AppData`; `clax_server::packs::variant_check() -> Arc<dyn DocCheck>`.
- **Tests:** store tests with a fake `DocCheck`: each of set, update (merged body), `str_replace` (replaced text), batch (whole batch refused, the entry's index kept), acquire and delete is offered to it, and a refusal writes nothing. Server route tests: PUT, PATCH, `docs:batch` and `docs:str_replace` of `clax:agents/x` with an unknown field give 400 `invalid_argument` whose message starts `unknown_field`; `clax:agents/x/notes/n` gives `invalid_path`; a valid variant is stored; the site API path gives the same. A ClaxBot scenario: `clax.db.set("clax:agents", …)` invalid gives `invalid`. `just test-affected`, then `just worker-test`.
- **Depends on:** step 1. Parallel with T1 and T3.
- **Risk:** medium-high. It sits on every document write; the check must cost nothing for other collections (one string compare before any JSON walk), and the Worker builds its own instance.

### T3: two system blocks and recorded pieces
- **Goal:** a run can send a shared system block and an agent block, each cached, and every run records its prompt pieces.
- **Files:** `crates/clax-bot/src/prompt.rs` (`System { blocks: Vec<(Piece, String)> }`, `render_other` taking `agent: Option<&AgentWords>`, `request_of` taking the held-operations line and the variant's words); `crates/clax-bot/src/run.rs:2066-2209, 2506-2508`; `history.rs:229-231`; `crates/clax-store/src/bot_runs.rs` (`set_run_pieces_once`); new goldens (section 3).
- **Interfaces:** `pub struct AgentWords { name: String, words: String, variant: Option<VariantWords> }`; `Store::set_run_pieces_once(run: &RunId, pieces: &Value) -> Result<()>`.
- **Tests:** every existing golden byte for byte; the two new prompt goldens, where the variant's two blocks equal the base's; the wire golden with three breakpoints; a resumed run sends the same blocks; `pieces_json` written once for a thread run and for an agent run. `just test-affected`.
- **Depends on:** nothing but the scope's shape. Parallel with T1 and T2.
- **Risk:** medium. The cache order and the payload field change what `history` reads back.

### T4: resolving an agent or a variant
- **Goal:** `<pack>/<agent>` and `clax:agents/<name>` resolve to an agent, its held operations and its settings, or to S1-S4.
- **Files:** new `crates/clax-server/src/agent_runs.rs`; `crates/clax-surface/src/run_ops.rs:114-130, 274-299` (`RunScope::agent`, `Withheld::Agent`); `crates/clax-store/src/pack_approvals.rs` (step 3: `pack_texts` copies `agents/**`); migration (`bot_variant_texts`).
- **Interfaces:** `resolve_agent(st, aid, name, caller) -> Result<ResolvedAgent, StartRefusal>`; `ResolvedAgent { pack: BindablePack, agent: String, kind: String, ops: Vec<String>, tier: Tier, limits: Limits, words: String, variant: Option<PinnedVariant> }`.
- **Tests:** table tests of reference 6.5 rules 1-4 and 11.2 S1-S4, using the reference's `board` pack and `triage-mine`: a base `allow` that the kind's `@allow` does not cover adds nothing; a variant pattern matching nothing of B is `agent_stale`; `complex` over `quick` is `agent_widens`; a base without `max_steps` lets a variant's `max_steps` reach the instance's and no further. `just test-affected`.
- **Depends on:** T1, step 3 T4. 
- **Risk:** medium. The intersection must equal the design's in every order.

### T5: the start route and the run's bindings
- **Goal:** the owner (browser or agent) starts an agent's run on a clax, holding the pack's narrowed operations and nothing of Clax's own.
- **Files:** `crates/clax-server/src/routes/agent_runs.rs` (new); `router.rs`; `crates/clax-http/src/agent.rs` (`ROUTES`, `owner_agents_only`); `crates/clax-store/src/bot_runs.rs` (`create_agent_run`, the live count, `agent_runs_per_clax` in `bot_settings.rs`); `crates/clax-bot/src/joins.rs` (a `bindings_for_agent` beside step 3's `bindings_with`); `crates/clax-bot/src/library.rs` (page and `@waits` operations answer `unavailable`); `docs/contract.md` (a new section "Runs of a pack's agent" and the regenerated route table, `crates/clax-server/src/routes/guards.rs:2205-2352`).
- **Interfaces:** the four routes of section 1; `NewAgentRun { artifact, person, agent: ResolvedAgent, request, starter_allow, key, parent_run, kept }`.
- **Tests:** a new `crates/clax-server/tests/api_agent_runs.rs` (listed in `tests/integration.rs`), with `clax_testkit::fake_messages` scripting the model (`crates/clax-server/tests/api_claxbot_run.rs:20-47`): publish and approve the board pack; start `board/groomer` as `OwnerAgent`; the first request's `model` is `models.quick` (`FakeMessages::requests`, `crates/clax-testkit/src/fake_messages.rs:211-218`); a scripted `clax.db.get("cards","c1")` is `TypeError` in the step's calls, `clax.board.move("c1","Doing")` moves the card; `finish` with a wrong result is `invalid_result`, a right one ends the run with its result in the `GET`; a message is given at the next turn; cancel by the agent; a grant is 403 `owner_only`; a ninth live run is 429; `kept` is 501. `just test-affected`.
- **Depends on:** T1, T3, T4, step 3 T7-T8, step 5 T2.
- **Risk:** high. The first end-to-end path; the done-when.

### T6: the run in the web shell
- **Goal:** the artifact's ClaxBot panel lists agent runs with their agent's name, and their person can stop them.
- **Files:** `web/shell/src/bot/api.ts:136-148` (`request: "agent"`, `agent`), `RunPanel.svelte`, `model.ts`, `run-panel.test.ts`; `crates/clax-server/src/routes/bot.rs` (the run view's `agent`).
- **Tests:** vitest for the panel; a route test for the listing. `just test-affected` and `just web-test`.
- **Depends on:** T5's view. Parallel with T7.
- **Risk:** low.

### T7: the MCP tool and the documents
- **Goal:** the owner's agent can start, read, message and stop an agent's run, and the reference says what is built.
- **Files:** `crates/clax-mcp/src/tools.rs`, `client.rs` (`agent_start`, `agent_run`, `agent_message`, `agent_cancel`), `scripts/sync-skill-tools.py` and the plugins' tool lists it checks; `docs/superpowers/specs/2026-11-30-claxbot-packs/pack-api.md` 5.5, 6.4, 6.6, 11.2 (section 9 wording).
- **Tests:** MCP tool tests beside the `db_*` ones; `just plugin-test`; `just lint`.
- **Depends on:** T5.
- **Risk:** low-medium: tool lists are copied word for word into several plugins.

### Parallel work
T1 ∥ T2 ∥ T3 (separate files, a worktree each) → T4 → T5 → {T6 ∥ T7}.

## 9. Where the design or the reference cannot be built as written

1. **Design section 6, "`RunPolicy::settings(run)` is already per run".** The method is `run_settings(run, instance)` and returns limits only; the model is fixed in the run row by `model_of` (`routes/bot.rs:90-97`), and no policy chooses it. Wording: "A run's model is chosen when it is made, from its agent's tier; its limits are its binding's settings, within the instance's."
2. **Design section 6, "the `quick`, `default` and `complex` settings and caps in each run's binding exist already".** The tiers exist only as settings no run reads; a binding's settings lower `max_steps` and `max_run_minutes` only (`policy.rs:316-331`). Wording: "…exist as instance settings; this step makes a run read them."
3. **Reference 6.4, "`invalid` to a ClaxBot run's `clax.db`".** `host_error` passes `invalid_argument` through (`host.rs:60-71`). Either map it (T2, recommended, since `clax.d.ts:153` declares `invalid`) or change the sentence to `invalid_argument`.
4. **Reference 6.4, "every write path (`set`, `update`, `str_replace`, `batch`)".** `acquire` also writes a body (`mod.rs:857-932`). Add `acquire`. Add: "Documents copied into a draft, imported or moved between people are not written again and are not checked."
5. **Reference 5.1 and 6.5, the approval's part of the intersection.** Step 3's approval brings `thread_ops` to thread runs; an agent's run takes every operation of the approved hash. Add to 5.1: "For a run of an agent, the approval's part is every operation of the pack at the approved hash."
6. **Reference 6.6, "the declaration and the skills are the base agent's, byte for byte".** The declaration is the base's held operations (B), and the agent's words are a block of their own: say "the system blocks are the base agent's, byte for byte".
7. **Design section 5, "How a pack reaches a run", row 2: "A run of a host's kind on an artifact: `bind`".** The start is a route of the artifact, and `bind` stays refused for hosts. Wording: "A run of a pack's agent, started on its clax by the owner or the owner's agent (`POST /api/artifacts/<id>/agent-runs`)".
8. **Design section 5, "Packs: what a reader of the run sees … A host's binding hides a run from its readers".** An agent's run is listed among the artifact's runs: say "Readers of the clax see an agent's run as they see a thread run: each pack operation's name and outcome."
9. **Reference 5.5 and 11.2 S4.** `invalid_settings` is a 400 of the registration today ("R" only, `docs/contract.md` refusal table); add "and a start of an agent's run".

## 10. Questions for the owner

- **Q1. A route of the artifact, or `bind` on the host start?** Recommend the artifact route: a pack has no registration, and a run of a pack's agent belongs to its clax's list and readers.
- **Q2. Who may start in step 7?** Recommend the owner's browser and the owner's agents (daemon token) only; persons and their grants after step 8 decides viewers.
- **Q3. Variant write refusals in a ClaxBot run: `invalid` or `invalid_argument`?** Recommend mapping to `invalid`, which `db.set` declares.
- **Q4. Live agent runs per clax?** Recommend 8, an instance setting, counted in the start's transaction.
- **Q5. Do page and `@waits` operations answer `unavailable` in step 7?** Recommend yes, until step 8's open-page provider.
- **Q6. Child runs in step 7?** Recommend no (section 6); the seam is `parent_run` and `resolve_agent`.
- **Q7. Record prompt pieces for every run, thread runs included?** Recommend yes: one write per run at its first turn, into the column already there.

## 11. As built: T2, T3 and T4

Where the code departs from sections 3, 4 and 8 above, it says so here; the reference (sections 5.1, 6.4 and 6.6) is updated to match.

- **T2, the check.** `clax_core::db::DocCheck` has two methods: `covers(collection)`, a comparison of strings the store asks of every write first, and `check(collection, id, body)`, offered only a write it covers. The check is `clax_pack::variant::WriteCheck`, in clax-pack rather than clax-server, so the daemon, the Worker and `clax-pack-run`'s scratch store share one. A daemon installs it with `Store::set_doc_check` (from `clax_server::packs::install`); `LocalAppData::checked_by(store)` and `shim::Docs::data` give each artifact store the one installed; the Worker's `AppDataDo::store` takes `clax_server::variants::check()`; `ScratchDocs` takes it itself. `ServerHost` needs no mapping: `clax_store::docs::script_failure` already answers `invalid_argument` as `invalid`, to a run and to a library. A delete is never refused, below `clax:agents` included. A variant's `allow` holds at most `Settings::patterns` patterns (V8). The write does not check the base or the narrowing (reference 6.4); the start does.
- **T3, the prompt.** `prompt::System { blocks: Vec<String> }` (`System::of(clax_text, agent)`, `System::text`), `prompt::AgentWords { name, words, variant: Option<VariantWords>, holds }` (since 2185a5013 without `holds`) (the `agent:` piece is the SHA-256 of the agent's block as sent, `prompt::agent_block`: heading and words), `prompt::request_with_agent` and `prompt::recorded_pieces`. The run loop asks the kind's provider for the agent (`SurfaceProvider::agent(run)`, `Ok(None)` by default; T5's pack provider answers it) at the first turn, beside `prompt()`. `render_other` and `request_of` are unchanged: the agent's block and the request's head are added around their text. `history::system_blocks(steps)` reads `system_blocks` back; `Transcript` is unchanged. Pieces are written by `Store::set_run_pieces` by each attempt of every run's first turn, before its model call, and only while no turn of the run has committed, so they describe the blocks the committed first turn stores (Q7 answered yes, recorded for decision). The integration golden is `tests/golden/request.agent.system.json` (the system blocks, readable) instead of a wire golden; the three breakpoints are a test's assertion.
- **T4, the resolver.** The rules are pure, in `clax_pack::approved` (`clax_pack::pack_agents` since 07aee21c7): `approved_agent(pack, agent, kept_files, reserved, settings)` (now `agent_of_hash`, over the files recorded for the hash) reads an agent from the files an approval kept, and `resolve(name, base, variant, environment)` answers `Resolved { kind, base_ops, ops, tier, limits }` or `StartRefused { code: StartCode, message }`. `clax_server::agent_runs::resolve_agent(state, aid, name, version, caller) -> Result<ResolvedAgent, StartRefusal>` reads the hash a new run binds (`bindable_pack`, the one function that chooses it), the kept files, the variant document as `caller` reads it and the instance's `RunSettings`. `ResolvedAgent::words()` is what T3's prompt takes. No `RunScope::agent` or `Withheld::Agent`: *B* and the variant's narrowing are computed here, and the starter's `allow` is T5's to apply on top. `pack_texts` already keeps `agents/**` (`clax_server::packs::pack_texts` keeps every file but `cases/`). No migration: the variant's copy is in `ResolvedAgent::variant` (`PinnedVariant { path, version, json, sha256, words, authors }`), which T5 stores. Variants are shared documents (reference 6.1): `version` pins the variant the starter chose, and a variant at another version is `StartRefusal::Stale` (`stale_version`, naming the current version or that it is gone).
- **For T5 to T7.** Until the owner decides whether private variants exist and whether a start without a pinned version is refused (qualifier, `status:needs-decision`), T5's start route requires `version` for every variant started by a page or a person, and passes it to `resolve_agent`. T5 stores the variant's copy (`bot_variant_texts`, the migration this branch avoided: the next free number on main, 75 when this was written), makes the pack binding with `agent`/`variant` from `ResolvedAgent`, applies the starter's `allow` to `ResolvedAgent::ops`, takes the model from `ResolvedAgent::tier` and the limits from `ResolvedAgent::limits` (`max_run_credits` through `RunLimits::within`), and implements `SurfaceProvider::agent` on the pack provider from the binding (words read again from `pack_text` by the bound hash, the variant from its stored copy). A resumed run must resolve by its bound hash, not `bindable_pack`. T6 and T7 are unchanged.

## 12. As built: T5 and T7

- **Routes.** `POST /api/artifacts/{aid}/agent-runs`, `GET …/{run}` and `POST …/{run}/cancel` (`crates/clax-server/src/routes/agent_runs.rs`), mounted on a local daemon only (since 15b403fa5 on every native daemon, local or hosted, and since 6458e73b4 on the Worker), each an `Agent<…>` route (`AgentRunsStart`, `AgentRunsGet`, `AgentRunsCancel` in `clax_http::agent`) with the `clax-comments` `send` right (`read` for the `GET`), no new right. Not built: the messages route (the store's run messages are a registration's, `bot_messages::append_message`) and `key` idempotency; both are recorded.
- **Who may** (differs from Q2's owner-only recommendation; no decision of the owner's is recorded, and record 7ffdc0fc asks for one): whoever `people::may_send_at` admits, as `POST /api/bot/runs` does: the owner, a connected person and their agents. The run acts for the starter's person (`sender_of`), with their agent grant, under the clax's db rules as them, and is paid as a thread run they sent is (`admit_run` on the agent's tier). A person or a person's agent must give a variant's `version` (`version_required`); the owner and the owner's agents may leave it out, and on a hosted Clax the page's maker and the maker's agents (15b403fa5). No page starts here (step 8).
- **Who may, since:** the owner decided (2026-12-02, 2026-12-03, record 4cca6dae) that each agent file declares the lowest db level that may start it (`start`, left out `owner`: whoever answers for the clax); `crate::bot::may_start` replaces `may_send_at` for every start (the reference, 5.6).
- **Bindings.** The pack's, at the hash in force (`bindable_pack`; since 07aee21c7 the current version's hash, refused 400 `tests_failed` or 409 `tests_inconclusive` until its tests passed on this build), with `agent` in its scope (`clax_bot::library::AgentPin`: name, file SHA-256, `declares` = *B*, limits, the variant's path, version and copy SHA-256), holding the agent's operations narrowed by the variant and the starter's `allow` (held to the bounds of every allow list since 53ef2c707), and, since step 8, the operations the open page answers or that wait, which an open page of the run's clax and person answers; the `skills` binding for those operations; the `kept` binding with `kept`, through `kept_allowed`. No `clax` binding. A resumed run never resolves again: its binding pins the hash, and its provider reads the words from that hash and the variant from its copy.
- **Provider.** `LibraryProvider::agent` answers `AgentWords` from the binding (`declares` made Clax's block declare *B* for every variant and narrowing), and `LibraryProvider::limits` the agent's limits. Since 2185a5013 a run is declared only the operations its bindings hold (agent allow, variant and starter allow), for agent, variant and eval trial runs alike, and the line beside the request naming what it holds is gone.
- **Store.** `Store::create_agent_run(ctx, NewAgentRun, max_live)` (`started_by` = `agent:<aid>`, the live runs of a clax's agents counted in its transaction) and `bot_variant_texts` (instance migration 75: `VARIANT_TEXTS_MIGRATION`, `MARKS_AFTER_APP`'s last mark, the repair tests' schemas, `migration_75_keeps_a_variant_s_copy_once_by_its_hash`). The cap borrows the hub's `runs_per_registration`, counted for each person since 34f14722b; the plan's per-clax setting of 8 is recorded for decision (record 6b7f50d8).
- **T7.** MCP tools `agent_start`, `agent_run`, `agent_cancel` (`crates/clax-mcp`), the Pi extension's (`plugins/pi/src/clax.ts`), the contract fixture's three entries, the skills' tool blocks (`scripts/sync-skill-tools.py`), the tool counts and lists (forty-six), `docs/contract.md` "Runs of a pack's agent" and its route table, and the reference's 5.5, 6.6 and 11.2.
