# Clax verification

This document is the evidence that Clax at `main` = `f680986` does what its
two specs say, and a plain list of everything that evidence does not cover.
It is written for a reader who believes none of it. Every claim names the
command that produced it and its output, or a file and line.

Clax is a local daemon plus a web shell. Coding agents (Claude Code, Codex,
Pi, Grok Build) publish HTML artifacts to the daemon through an MCP shim or
the Pi extension; people open them in a browser, comment on elements, text
ranges or areas, and send the comments to the agent; the comments reach that
agent's session, and the agent replies and resolves.

## How this evidence was produced

- Commit under test: `git log -1 --format='%H %cd' main` →
  `f68098618b5ebf97e3e7e9d84e72681e4d505e62 Fri Oct 2 22:22:00 2026 -0400`.
- Every run happened in a detached scratch worktree, created with
  `git worktree add --detach $SCRATCH/verify-wt main`, and removed afterwards.
  `$SCRATCH` stands for the session scratch directory under
  `/private/tmp/claude-501/`; it is abbreviated in every quoted output below.
- Machine: macOS 26.6.2, arm64, 12 cores (`sw_vers -productVersion`,
  `uname -m`, `sysctl -n hw.ncpu`). Toolchain: `rustc 1.94.0`, `node v26.8.2`,
  `just 1.58.0`. The README asks for Node 22 (`README.md:7`); these gates ran
  on Node 26.
- Every daemon in this document ran in a scratch `CLAX_HOME` on a port the
  kernel picked (`--port 0`). Ports 7480, 7481 and 7490, `~/.clax` and
  `~/.clax-dev` were not used. No real harness CLI (`claude`, `codex`, `grok`,
  `pi`) was run; every harness in these runs is a fake or a scripted MCP
  client.
- Nothing in this document comes from an earlier report.

## 1. Quality gates on main

Command, in the scratch worktree:

```
cd $SCRATCH/verify-wt && (time bash scripts/quality_gates.sh); echo "exit=$?"
```

Full output (started 2026-10-03T02:22:41Z, ended 02:46:33Z):

```
justfile                    ok
plugin wrapper              ok
release scripts             ok
release installer           ok
tool hook gate              ok
dev scripts                 ok
plugins                     ok
web lint                    ok
web typecheck + unit        ok
web build                   ok
web bundle size             ok
cargo fmt --check           ok
cargo clippy                ok
cargo check (no test features)ok
cargo test                  ok
comment loop                ok
pi extension                ok
web e2e                     ok
time to usable              ok
all gates passed
bash scripts/quality_gates.sh  782.69s user 173.48s system 66% cpu 23:52.25 total
exit=0
```

**Exit status 0, every gate passed on the first run.** No parked flaky test
failed, so none needed a rerun. No gate was edited, skipped or loosened; the
worktree had no local changes before or after (`git status --short` printed
nothing).

The gate script prints only `ok` for a passing gate and hides the gate's own
output (`scripts/quality_gates.sh:28-39`), so a `SKIP` line inside a passing
gate does not show above. Two are known; see section 6.

What the gates contain, counted separately in the same worktree after the run:

| Suite | Command | Result |
|---|---|---|
| Rust (unit + integration, 55 test binaries) | `cargo test --workspace \| grep '^test result'`, summed | 871 passed, 0 failed, 0 ignored |
| Shell unit tests (Vitest) | `cd web && npx vitest run --reporter=dot` | 92 files, 797 tests passed |
| Pi extension | `cd plugins/pi && npx vitest run --reporter=dot` | 1 file, 48 tests passed |
| Playwright e2e | `cd web && npx playwright test --list` | 443 tests in 31 files, of which 48 are `shots.spec.ts` screenshot tests that skip unless `CLAX_SHOTS` is set (`web/e2e/shots.spec.ts:16`); 395 run |
| Comment loop | `scripts/smoke-comment-loop.sh` | section 2.1 |
| Time to usable | `cd web && npm run perf` | section 7 |

No Rust test carries `#[ignore]` (`grep -rn '#\[ignore' crates` prints
nothing), and no web or Pi test uses `.only`, `.fixme` or `.skip` outside
`shots.spec.ts` (`grep -rnE 'test\.(skip|fixme|fail)|it\.skip|describe\.skip|\.only\('`
over `web/e2e`, `web/shell/src`, `web/bridge` and `plugins/pi`).

## 2. The comment loop, end to end

Three runs, each against a scratch daemon. Together they cover publish, a
comment made in a real browser, its arrival in the publishing agent's
session, and the reply and resolve. **None of them uses a real model
session**; section 2.4 says what that leaves open.

### 2.1 `scripts/smoke-comment-loop.sh` (real stdio shim, HTTP as the browser)

The agent side is the real `clax mcp --agent claude` shim, driven over
stdio by a scripted MCP client exactly as Claude Code would drive it
(`scripts/smoke-comment-loop.sh:58-101`). The browser side is the same
multipart `POST /api/artifacts/<id>/threads` and `.../send` calls the shell
makes. Tier 5 uses a fake `codex` that records its arguments
(`scripts/smoke-comment-loop.sh:26-35`).

```
TMPDIR=$SCRATCH/tmp bash scripts/smoke-comment-loop.sh; echo "exit=$?"
```

```
smoke: building clax
PASS: published through the shim: http://localhost:55091/a/nh1xhqb0c6pd (v1)
PASS: browser thread 01M3ZTGSAVWKFSG1VHC0QJKA4W created with a clip and sent; waiting on stop_hook
---
[clax] 1 comment sent to you:
[clax] Comment sent to you on "Quarterly Review" (http://localhost:55091/a/nh1xhqb0c6pd), thread 01M3ZTGSAVWKFSG1VHC0QJKA4W
Anchored on: body > main > h2  «Quarterly goals»  (v1)
Clip: $SCRATCH/tmp/clax-loop.ZEwYg3/home/artifacts/nh1xhqb0c6pd/clips/01M3ZTGSAVWKFSG1VHC0QJKA4W.png
Viewer: "Make this a two-column layout and drop the third bullet."
Reply with comments_reply. Call comments_resolve only if all three are true: this comment asked you to change something, you made the whole change, and your reply asks the person nothing. If any is false or you are unsure, leave the thread open; that covers a question, a discussion, and a change you declined or only partly made.
PASS: tier 1: the next tool result carried the payload above, and the clip is a readable PNG
PASS: tier 1: delivered once
PASS: working: a record naming the thread appeared when the comment was delivered (key 01M3ZTGSAZCAJCJT8D90EQRAKT)
PASS: tier 2: the Stop hook blocked with thread 01M3ZTGSB2JT6R97DR64BA9GQP, then allowed the stop
PASS: working: cleared when the Stop hook allowed the stop (the turn ended)
PASS: comments_read returned the thread and acknowledged it (delivered via stop_hook -> acknowledged)
PASS: tier 4: wait_for_feedback returned 8 ms after the @agent comment was posted
PASS: working: wait_for_feedback returning a comment marked its thread
PASS: tier 4: an idle wait returns call_again after timeout_s
PASS: working tool: the top bar now reads 'claude: Two columns'
PASS: agent reply shown as 'claude', thread resolved, feedback acknowledged
PASS: working: the agent's reply to thread 1 took it out of the working record
PASS: a reply on a plain thread returns guidance and writes nothing
PASS: publish v2 carried its note and listed the named thread and the one it was working on, both still open
PASS: working: the publish cleared the session's working record
PASS: a thread on about.html (v2) reached the agent as 'Anchored on: about.html › body > main > h2  «Our team»  (v2)'
PASS: batch: three threads arrived in one delivery led by the note ([clax] 3 comments on "Quarterly Review", sent together by Viewer. Note: "Do these before the demo")
PASS: batch: every thread in it is marked working
PASS: batch: publish v3 listed all three threads as addressed
PASS: tier 5: the daemon ran `codex queue --thread cx-smoke --message <payload>` and marked the row delivered by queue
PASS: the shim exited when its stdin closed
PASS: no daemon left running (pid 81303 gone)
comment loop smoke passed
exit=0
```

### 2.2 Real browser and real shim in one run

Neither 2.1 nor the Playwright suite alone puts a real browser click and the
real stdio shim in the same loop: 2.1 plays the browser with HTTP, and
`web/e2e/comment-loop.spec.ts:41` plays the agent with
`GET /api/sessions/<id>/feedback?tier=piggyback`. So this run joined them.
A throwaway Node script (Appendix A; it is not in the repository) spawned
`target/debug/clax --port 0 mcp --agent claude` with
`CLAUDE_CODE_SESSION_ID=verify-loop-1` in a fresh scratch `CLAX_HOME`,
published through it, then drove Playwright's Chromium through the shell's
own controls: the People panel name field, **Comment**, a hover and click on
the page's `<h2>`, the composer, **Post comment** and **Send to claude**.
The agent side then made ordinary MCP tool calls.

```
cd $SCRATCH/verify-wt/web && node loop-verify.mjs $SCRATCH/verify-wt/target/debug/clax $SCRATCH/tmp; echo "exit=$?"
```

```
PASS: published through the stdio shim: http://localhost:55247/a/qre84y8xztw6 (v1); daemon port 55247, CLAX_HOME $SCRATCH/tmp/clax-verify-ioJByJ/home
PASS: status names the session: harness=claude
PASS: browser loaded the shell and the content frame at http://qre84y8xztw6.localhost:55247/v/1/
PASS: browser: picked the h2 in comment mode, posted with a clip, pressed "Send to claude"; card reads "sent, waiting for the agent · 0 s · waiting on the agent finishing its current work"
  | ---
  | [clax] 1 comment sent to you:
  | [clax] Comment sent to you on "Quarterly Review" (http://localhost:55247/a/qre84y8xztw6), thread 01M3ZTJSCCDS8C6M6035FN72QH
  | Anchored on: body > main > h2  «Quarterly goals»  (v1)
  | Clip: $SCRATCH/tmp/clax-verify-ioJByJ/home/artifacts/qre84y8xztw6/clips/01M3ZTJSCCDS8C6M6035FN72QH.png
  | Alex: "Make this a two-column layout and drop the third bullet."
  | Reply with comments_reply. Call comments_resolve only if all three are true: this comment asked you to change something, you made the whole change, and your reply asks the person nothing. If any is false or you are unsure, leave the thread open; that covers a question, a discussion, and a change you declined or only partly made.
PASS: agent session: the next tool result (list) carried thread 01M3ZTJSCCDS8C6M6035FN72QH with author Alex and a PNG clip from the browser's capture
PASS: browser: the card shows "claude is working on it
0:00"
PASS: comments_read returned the thread (1167 bytes)
PASS: browser: the agent's reply appeared live, authored "claude"
PASS: browser: the thread moved to Resolved; history reads "v1 claude addressed it · v1 Alex commented · claude replied · claude resolved"
PASS: daemon: thread status=resolved, feedback_state={"exhausted":false,"resends":0,"since":"2026-10-03T02:48:06.872Z","state":"acknowledged","thread_id":"01M3ZTJSCCDS8C6M6035FN72QH","tier":"piggyback"}
PASS: shim exited, daemon pid 82688 stopped
loop verify passed
exit=0
```

The first attempt of this script failed after the resolve step, on the
script's own bug: it listed threads without `include_resolved=true`
(`crates/clax-server/src/routes/threads.rs:98`, `:117`), found no thread and
crashed before stopping the daemon. The daemon was stopped with
`CLAX_HOME=<that home> clax stop` → `clax daemon stopped`, the script was
corrected, and the run above is the second. The clip in this run is the
shell's own capture of the region (its first bytes are the PNG signature,
checked in the script), not a fixture.

This run covers the subdomain frame mode only. Both frame modes are covered by
`web/e2e/comment-loop.spec.ts:15`, which passed inside the gate run and again
alone (section 4.2).

### 2.3 `scripts/smoke-capabilities.sh` (runtime capabilities, room, sample)

```
TMPDIR=$SCRATCH/tmp bash scripts/smoke-capabilities.sh; echo "exit=$?"
```

Its `smoke:` lines and the Playwright summary (`grep -E '^smoke:|passed'`):

```
smoke: building clax
smoke: ok published the tracker page (yevsxyx95s7w)
smoke: ok db tools seed and read the tracker; unpinned writes, as_level, and data/users/me are refused
smoke: ok caller levels: unnamed view, named interact, token owner
smoke: ok private subtrees stay private over HTTP and SSE; doc events carry no bodies
smoke: ok PATCH capabilities replaces the declaration and the rules apply at once
smoke: ok a REST publish marked as the page's (X-Clax-Via: page) creates v2, and a stale one is a conflict naming v2
smoke: ok sample-status: available with the stub to the token, unavailable without it
smoke: ok sample-call: a streamed call ends with done "echo: hello"
smoke: ok sample-owner-only: no token is 401, no viewer cookie is 403 forbidden
smoke: ok sample-doctor: clax doctor's sample line names stub
smoke: ok room-socket: the second socket's first peers frame lists both, and it hears the first leave
smoke: running the claude.ai-page suite (web/e2e/contract.spec.ts), room.spec.ts and sample.spec.ts in both frame modes
  39 passed (42.5s)
smoke: ok the claude.ai sample pages, rooms and sample() run in both frame modes
smoke: all checks passed
exit=0
```

`sample()` ran only against the `stub` provider here. The Anthropic provider
is covered by `crates/clax-server/tests/sample_anthropic.rs` against a local
fake HTTP server, never against the real API.

### 2.4 What was not run: the loop through a real model session

**No agent has run the comment loop through a real Claude Code, Codex, Grok
Build or Pi model session.** Every run above uses a scripted MCP client, a
fake `codex`, or REST calls in place of the model. The scripts that do use a
real model and a real harness are the owner's to run. Each uses a scratch
home; the notes say what each touches.

```
# Claude Code: a real `claude -p` session publishes through the plugin
scripts/smoke-claude.sh --plugin-dir

# Claude Code tier 5: an idle interactive session wakes on a comment
#   (needs `just install` first, a logged-in claude, an interactive terminal)
scripts/smoke-claude-push.sh --channel
scripts/smoke-claude-push.sh --follow

# Codex: a real `codex exec` publishes; --hooks also checks the SessionStart
#   session ID (copies ~/.codex/auth.json into the scratch home, deletes it on exit)
scripts/smoke-codex.sh --hooks

# Grok Build: checks a, c, d, e, m and v of the live list (needs XAI_API_KEY or Grok's login)
scripts/smoke-grok.sh

# Pi: `pi -p` with only this extension loaded. It listens on the CLI's
#   default port, 7480, which must be free (scripts/smoke-pi.sh:16)
scripts/smoke-pi.sh

# clax init / uninit against the real claude, codex and pi CLIs (not grok)
scripts/verify-harnesses.sh

# Rooms and sample() by hand, in a scratch daemon; the stub provider unless
#   ANTHROPIC_API_KEY is set, in which case every call spends that key
just demo-room-sample          # runs scripts/demo-room-sample.sh
```

## 3. Install and run

From a clone (`README.md:9-47`, `justfile:75-79`):

```
just install          # npm ci + web build, cargo install --locked --root "${CARGO_HOME:-$HOME/.cargo}" --path crates/clax-cli,
                      # stops the agents' daemon if it runs that binary, then runs clax init
clax init             # register the plugins with each harness on PATH (claude, codex, pi, grok)
clax doctor --agent <claude|codex|pi|grok>
just uninstall        # clax uninit, stop that daemon, cargo uninstall clax-cli
```

Without a clone (`README.md:49-54`):

```
curl -fsSL https://github.com/empathic/clax/releases/latest/download/install.sh | bash
clax init
```

Working on Clax itself (`README.md:175-199`, `justfile:9-12`):

```
just dev claude       # also: just dev codex | just dev grok | just dev pi
just watch            # auto-reloading daemon and web UI on ~/.clax-dev, port 7481
```

What has and has not run:

| Step | Exercised by | Against |
|---|---|---|
| `just install` / `just uninstall` recipes | `scripts/test-dev.sh` (gate "dev scripts") | fake `cargo`, a fake clax and fake `claude`, `codex`, `grok`, `pi`, scratch `HOME` and `CARGO_HOME` (`scripts/test-dev.sh:2-6`) |
| `clax init` / `clax uninit` | `crates/clax-cli/tests/init.rs` (22 tests, for example `init_registers_each_harness_on_path_through_its_cli` at `:183`) | fake harness CLIs only |
| `scripts/verify-harnesses.sh` | `crates/clax-cli/tests/verify_harnesses.rs:351` `the_script_passes_against_fakes_and_never_touches_the_real_home` | fakes only; the script itself is meant for the real CLIs and has not run against them (`docs/follow-ups.md:17-20`) |
| `just dev <harness>` | `scripts/test-dev.sh` | fake harness commands only (`docs/follow-ups.md:14-16`) |
| `install.sh` | `scripts/test-install.sh` (gate "release installer") | a local fake release server on a kernel-picked port (`scripts/test-install.sh:2-3`); never against GitHub, and it returns 404 while the repository is private (`README.md:56-61`) |
| Release workflow | `scripts/test-release.sh` (version, bump, packaging) | never run on GitHub (`docs/follow-ups.md:31-39`) |
| The built binary, daemon, shell, shim, hooks | every gate in section 1, and section 2 | real, in scratch homes |

**Not one of `just install`, `clax init`, `just dev <harness>` or `install.sh`
has run against a real harness CLI or a real home in this verification, or
(per `docs/follow-ups.md:9-39`) by any agent before it.** This run did not
execute them at all, since each touches `~/.cargo/bin`, `~/.clax` or a real
harness's configuration.

## 4. Spec trace

Each row names the tests that pin a section. The specs were removed from the
tree after commit `472e8c948`; read one with `git show
472e8c948:docs/superpowers/specs/<file>`. Other paths are relative to the
repository root; `name` is the Rust function or the Playwright and Vitest
title, `:N` its line.

### 4.1 `472e8c948:docs/superpowers/specs/2026-09-28-clax-design.md`

| § | Section | Tests that pin it |
|---|---|---|
| 1 | Purpose and success criteria | the loop in section 2; `web/e2e/comments.spec.ts:26` "element thread: pick, compose, pin, send, agent reply, resolve"; `:52` "range thread quotes the selected text"; `web/e2e/contract.spec.ts:230` "`${file} runs`" (sample pages on `clax@1.0`); `web/e2e/polyfill-claude.spec.ts` (claude.ai pages through the `window.claude` polyfill) |
| 5 | Storage and data model | `crates/clax-core/src/store/*.rs` unit tests (artifacts 19, docs 19, feedback 27, sessions 18, threads 18, assets 10, changelog 7, viewers 6, batches 4, watches 3, migrations 3); `crates/clax-server/tests/daemon.rs:8` `daemon_info_roundtrips_with_0600` |
| 6 | HTTP API | `crates/clax-server/tests/api_artifacts.rs:6` `publish_get_list_roundtrip`, `:35` `republish_requires_matching_if_version`, `:65` `validation_errors_are_400_with_codes`; `api_assets.rs:5` `upload_serve_list_delete`; `api_content.rs:7` `serves_wrapped_index_and_files_with_caching_headers`; `api_events.rs:68` `publish_emits_version_event_filtered_by_artifact` |
| 7 | Daemon discovery and lifecycle | `crates/clax-cli/tests/cli.rs:63` `serve_starts_a_background_daemon_and_stop_ends_it`, `:129` `concurrent_auto_starts_yield_one_daemon`; `switch.rs:109` `serve_replaces_an_older_daemon_on_its_port` |
| 8 | Shell UI and viewer | `web/e2e/viewer.spec.ts:16` "gallery shows an empty state then a card", `:25` "viewer renders content with the bridge, and offers Reload on republish", `:47` "fallback mode uses the sandboxed path-based frame"; `web/e2e/boot.spec.ts:15` "a second visit gets the frame in the HTML …"; `crates/clax-server/tests/shell_boot.rs:71` `embeds_what_the_api_answers_and_never_the_token` |
| 8 | Time to usable | the "time to usable" gate (`web/perf/usable.perf.ts`, budgets in `web/perf/budget.json`) and the "web bundle size" gate (`web/scripts/bundle-size.mjs`, `web/perf/bundle-budget.json`); numbers in section 7 |
| 9 | Runtime bridge and capabilities | `web/e2e/capabilities.spec.ts:33` "available answers asynchronously, true for declared names; every namespace is frozen, and claude.ai-only names are absent", `:48` "permissions.request shows one dialog …"; `web/e2e/db.spec.ts:30` "a write in one tab reaches the other tab's onSnapshot …"; `crates/clax-server/tests/api_docs.rs:43` `put_get_patch_delete_round_trip_with_pins`, `:115` `levels_follow_the_token_the_viewer_name_and_as_level`; `crates/clax-mcp/tests/db.rs:63` `set_get_update_delete_with_version_pins` |
| 9 | Anchors and clips | `crates/clax-core/src/anchor.rs:305` `validation_rejects_bad_anchors`, `:461` `area_anchors_validate_their_fractions_and_need_a_selector`; `web/e2e/area.spec.ts:70` "a drag over an image draws an area, clipped to exactly the rectangle …"; `web/e2e/comments.spec.ts:67` "republish re-anchors kept elements and detaches removed ones"; `crates/clax-server/tests/api_threads.rs:20` `create_stores_the_clip_and_serves_it_sandboxed` |
| 10 | Comments and the feedback loop; delivery tiers | `crates/clax-server/tests/api_feedback.rs:29` `long_poll_wakes_on_a_send_not_at_its_deadline`, `:102` `tiers_gate_by_arming_and_resends_can_be_excluded`; `crates/clax-mcp/tests/comments.rs:136` `every_result_carries_pending_feedback_once`, `:159` `comments_read_summarises_threads_and_acknowledges_them`, `:226` `reply_and_resolve_follow_the_sent_rule`; `crates/clax-hooks/tests/golden.rs:292` `claude_session_lifecycle`, `:297` `codex_session_lifecycle`; `scripts/smoke-comment-loop.sh` (tiers 1, 2, 4, 5) |
| 10 | Codex wake path (tier 5) | `crates/clax-server/tests/api_push.rs:109` `exit_0_delivers_by_queue_with_the_payload_and_codex_home` (fake `codex`) |
| 10 | Notices (Grok's monitor) | `crates/clax-server/tests/api_notices.rs:49` `a_notice_points_at_the_comment_once_and_delivers_nothing`, `:125` `grok_push_reports_whether_a_follower_is_connected`; `crates/clax-cli/tests/follow.rs:263` `it_prints_one_line_per_new_comment_and_nothing_else` |
| 10 | Working, changelog, batch, attention, presence | see 4.2 |
| 11 | Sessions and identity | `crates/clax-server/tests/api_sessions.rs:26` `register_heartbeat_end_roundtrip`, `:121` `join_by_parent_pid_meets_the_shim_in_either_order`; `crates/clax-mcp/tests/shim.rs:224` `serves_the_tools_and_registers_the_harness_session` |
| 12 | MCP tool surface | `crates/clax-server/tests/api_mcp.rs:70` `mcp_lists_the_twenty_three_tools`; `crates/clax-mcp/tests/tools.rs:51` `publish_then_read_round_trips_the_page_and_files` (22 tests in the file) |
| 13 | Plugins | `scripts/test-plugins.sh` and `scripts/test-ensure-clax.sh` (gates); `crates/clax-cli/tests/init.rs:183`; Grok: `crates/clax-cli/tests/grok_dedupe.rs:364` `both_copies_enabled_one_acts_in_either_discovery_order`, `crates/clax-hooks/tests/golden.rs:839` `grok_stop_blocks_once_at_the_end_of_a_turn`; Claude Code channel: `crates/clax-mcp/tests/channel.rs:379` `forwards_one_channel_event_per_comment_when_launched_with_the_channel`; Pi: `plugins/pi/test/clax.test.ts` (48 tests, against a real daemon) |
| 14 | Security model | `crates/clax-server/tests/api_auth.rs:15` `token_is_refused_to_non_loopback_peers`; `api_host.rs:30` `api_routes_refuse_a_host_that_is_not_this_machine`; `shell_boot.rs:212` `hostile_titles_and_comments_stay_data`; `api_content.rs:113` `main_origin_content_is_sandboxed_but_artifact_origin_is_not`; `web/e2e/gesture.spec.ts` (27 test declarations, many parameterised), for example `:133` "a page that pulls focus cannot send to the agent …"; `web/e2e/echo-chrome.spec.ts:398` "a viewer who Tabs out of the page sends only with a click: no key clears the trail" |
| 15 | Error handling | `crates/clax-server/tests/api_timeout.rs:5` `slow_api_requests_time_out_with_json_408`; `api_artifacts.rs:65` |
| 17 | Phase 5: room and sample | `crates/clax-server/tests/api_room.rs:135` `presence_and_messages_reach_every_peer_with_sender_fields`; `api_sample.rs:126` `streams_text_then_done_under_the_framing_and_the_tier_model`; `web/e2e/room.spec.ts:13`; `web/e2e/sample.spec.ts:29` "consent once, progressive text, and the call count", `:96` "use("sample") resolves null …"; section 2.3 |

### 4.2 `472e8c948:docs/superpowers/specs/2026-10-01-echo-design.md`

| § | Section | Tests that pin it |
|---|---|---|
| 2 | The look: type, theme, keys, comment mode | `web/shell/src/echo-theme.test.ts:12` "self-hosts exactly three faces …"; `web/shell/src/view/theme-model.test.ts:7` "follows the system until flipped, and flipping back to the system's scheme follows it again" (Q2); `web/e2e/echo-chrome.spec.ts:32` "the first paint already has the theme …", `:55` "keys pressed in the page are the page's, but for C outside its fields …" (Q6), `:82` "C and ? are the shell's only letter keys …"; `web/e2e/echo.spec.ts:9` "the top bar reads Echo, and comment mode shows the red-orange rule" |
| 2 | Easter eggs (Q9) | `web/e2e/echo.spec.ts:154` "the tenth version, viewed first in this browser, reads rally of 10 …" |
| 3 | Screens: top bar, thread cards, gallery, people panel | `web/shell/src/topbar.test.ts:7`; `web/shell/src/sidebar.test.ts:34` "leads with the threads the latest version addressed …"; `web/shell/src/gallery.test.ts:70` "renders cards led by the version numeral, with title and link, and no description" (Q1); `web/e2e/echo.spec.ts:30` phone layout |
| 3 | Participants and attention (Q3, Q4, Q7) | `crates/clax-server/tests/api_attention.rs:66` `an_address_after_your_last_look_needs_your_eyes_until_you_look`; `crates/clax-core/src/mentions.rs:48` `mentions_match_whole_names_in_any_case_at_a_boundary`; `web/e2e/attention.spec.ts:23` "attention across viewers: addressed, new version, a mention, and looking clears" |
| 4 | The agent working signal | `crates/clax-server/tests/api_working.rs:38` `setting_needs_the_token_and_reading_does_not`; `api_working_auto.rs:48` `each_delivering_tier_marks_the_session_working_on_the_thread`; `crates/clax-hooks/tests/golden.rs:886` `grok_working_through_a_turn`; `scripts/test-tool-hook.sh` (the once-a-minute `PostToolUse` stamp); `web/e2e/working.spec.ts:33` "the summary, roster, marker, pin and gallery chip follow the working record", `:61` "a record lapses 2 minutes after its last renewal"; `web/shell/src/caps/comments.test.ts:74` "working() names only this document's own threads, by handle" |
| 5 | The version changelog | `crates/clax-server/tests/api_changelog.rs:33` `a_publish_links_the_threads_the_session_was_working_on_then_clears`; `crates/clax-core/src/store/changelog.rs:303` `a_seen_mark_never_passes_the_latest_version`; `web/e2e/changelog.spec.ts:21`, `:45`, `:64` |
| 6 | Batch send | `crates/clax-server/tests/api_batch.rs:44` `a_batch_is_delivered_as_one_group_led_by_its_note_through_every_tier`; `web/e2e/batch.spec.ts:20` "tick a shift range, send with a note, and the agent gets one delivery" |
| 7 | Where a send goes | `web/e2e/batch.spec.ts:46` "with two live agents the caret picks one, and only that agent gets the rows", `:63` "with no live agent Send goes without to, and the comment waits for the next session"; `crates/clax-server/tests/api_watches.rs:88` `untargeted_feedback_goes_to_the_next_publisher_and_session_end_releases` |
| 8 | Presence (Q5) | `crates/clax-server/tests/api_presence.rs:9` `presence_is_reported_by_viewers_announced_and_lapses`; `web/e2e/presence.spec.ts:9` |

### 4.3 Spot checks, run alone after the gate run

Rust, in the worktree:

```
for t in "clax-server api_batch" "clax-server api_working_auto" "clax-server api_changelog" \
         "clax-server api_presence" "clax-hooks golden" "clax-mcp channel" "clax-cli grok_dedupe"; do
  set -- $t; cargo test -q -p $1 --test $2 | grep '^test result'; done
```

```
## cargo test -p clax-server --test api_batch
test result: ok. 8 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.14s
## cargo test -p clax-server --test api_working_auto
test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.14s
## cargo test -p clax-server --test api_changelog
test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.05s
## cargo test -p clax-server --test api_presence
test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.10s
## cargo test -p clax-hooks --test golden
test result: ok. 20 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 13.15s
## cargo test -p clax-mcp --test channel
test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 21.72s
## cargo test -p clax-cli --test grok_dedupe
test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 6.78s
```

These ran when each file in a crate's `tests/` was a test binary of its own.
The same tests now run as modules of the crate's one integration test binary:
`cargo test -q -p $1 --test integration $2::` (clax-hooks' `golden` is still
`--test golden`).

Playwright, in `web/`:

```
npx playwright test comment-loop.spec.ts working.spec.ts changelog.spec.ts \
  batch.spec.ts presence.spec.ts attention.spec.ts --reporter=line
```

```
  27 passed (51.8s)
exit=0
```

## 5. Unsigned commits

`git log --format=%G?` reports `N` for signed and unsigned commits alike here
(`git log -1 --format=%G? dcb105c` → `error: gpg.ssh.allowedSignersFile needs
to be configured …` then `N`, though `git cat-file commit dcb105c` carries a
`gpgsig` header), so signatures were read from the raw commit objects instead:

```
for c in $(git rev-list --reverse origin/main..main); do
  git cat-file commit $c | sed '/^$/q' | grep -q '^gpgsig' || echo $c; done
```

- `origin/main` is `3114d41`. `git rev-list --count origin/main..main` → `55`.
- **All 55 commits on `main` after `origin/main` have no `gpgsig` header.**
  The first is `32267c9` "Correct the Echo plan against the merged Svelte
  shell" (2026-10-01 19:23 -0400); the last is `f680986` "Security pass:
  pointer-only consequential actions, bounded tokenless state, quoted Grok
  monitor command" (2026-10-02 22:22 -0400). This includes 5 merge commits
  (`git rev-list --count --merges origin/main..main` → `5`).
- `origin/main` itself also carries unsigned commits. The same check over
  `git rev-list --reverse origin/main` (314 commits) gives runs of 242
  signed, 36 unsigned, 22 signed, 14 unsigned: `2e08cad` through `8fdf373`
  (36), and `95ed66a` through `3114d41` (14), the tip of `origin/main`.
  Signed copies of some commits in the first run exist beside them (for
  example `7595874` and `2e08cad` share a subject).
- In all, **105 of the 369 commits reachable from `main` are unsigned**
  (same check over `git rev-list main`). `docs/follow-ups.md:54-56` records
  only the first run.

## 6. Gaps, stated plainly

### 6.1 Verified only by fakes, or not at all

- **No real model session has run the comment loop**, in any harness
  (section 2.4). Every tier that needs a live harness is unproven live.
- **Grok Build: every CLI flag and behaviour is from Grok's source, checked
  only by a fake Grok** (`crates/clax-cli/tests/grok_dedupe.rs`, the Grok
  goldens in `crates/clax-hooks/tests/golden.rs:820-915`). Unproven live:
  `grok plugin install <dir> --trust` and `uninstall --confirm`,
  `plugin list --json`, `GROK_SESSION_ID` and the hook envelope, the Stop
  block and `stopHookActive`, two plugins' servers loading together,
  `/new` and `/resume`, the `SessionEnd` timeout, and the monitor wake
  (`docs/follow-ups.md:62-83`). Grok's tier 5 is marked "from source; not run
  live" (`docs/contract.md:1531`). `scripts/verify-harnesses.sh` does not
  cover Grok (`docs/follow-ups.md:106-108`). `grok` is not on this machine's
  `PATH` (`which grok` → `grok not found`).
- **Claude Code channels: tested only with a fake `claude`** that runs the
  shim over raw JSON-RPC (`crates/clax-mcp/tests/channel.rs`). That a channel
  event from `plugin:clax@clax` starts a turn, and that a background
  `clax feedback follow --once` exit wakes an idle session, are unverified
  (`docs/follow-ups.md:48-53`). Channels are a research preview and Clax is
  not on the allowlist (`docs/contract.md:2459-2468`).
- **The Pi model session has never run end to end**: no model provider key
  exists on the build machine (`docs/contract.md:2534-2536`,
  `docs/follow-ups.md:27-28`). Pi's tier 5 is "from source; not run live"
  (`docs/contract.md:1531`). Whether a real Pi resolves `typebox` from the
  installed copy, which has no `node_modules`, is unchecked
  (`docs/follow-ups.md:21-23`).
- **VoiceOver: never tried.** Whether VoiceOver's activation click has
  `detail` 1 (acts) or 0 (falls back to "Click to <verb>") decides whether a
  screen-reader viewer can Send, Resolve, Reply or Allow at all
  (`docs/follow-ups.md:40-47`).
- **Codex `PostToolUse` renewal of the working signal is not measured**
  (`docs/contract.md:1473`; `scripts/smoke-codex.sh --hooks` measures it).
- **The Codex plugin validator has never run.** `scripts/test-plugins.sh:398-406`
  prints `SKIP: …/validate_plugin.py not found; the Codex plugin validator was not run`
  on this machine (run alone: `bash scripts/test-plugins.sh | grep SKIP`), and
  the gate hides that line because the gate passed.
- **Install paths against real harnesses**: section 3.
- **The release workflow and `install.sh` from GitHub** have never run
  (`docs/follow-ups.md:31-39`); `actionlint` was not run (`docs/follow-ups.md:37`).
- **Anthropic `sample()` provider**: tested against a fake server only
  (section 2.3).
- **Spec §18 open items**: Safari's `*.localhost` behaviour (D5) and whether a
  later Codex delivers a held message to a re-attached `codex exec` thread
  (`472e8c948:docs/superpowers/specs/2026-09-28-clax-design.md:2206-2210`, `:2214-2218`).

### 6.2 Owner decisions still open

- **O1, sandbox the subdomain frame.** A subdomain-mode page has no
  `sandbox`, so with the viewer's activation it can navigate the whole window
  to another site or to a fresh Clax load (`docs/follow-ups.md:112-122`,
  `docs/contract.md:2491-2494`).
- **O2, a keyboard path for the pointer-only actions.** Keyboard-only and
  screen-reader viewers cannot Send, Resolve, Reply, batch send, Post in a
  page-opened composer, or Allow, because no key clears the tainted trail and
  every load starts tainted (`docs/follow-ups.md:123-128`,
  `docs/contract.md:2485-2490`). Together with the VoiceOver gap, this may
  leave screen-reader users with no way to send a comment at all.
- **O3, LAN write rate limits.** Anyone on the LAN who reaches a
  `--bind 0.0.0.0` daemon can create viewers, threads, comments, sends and
  `db` documents without limit; room sockets and event streams have no idle
  timeout or per-caller cap (`docs/follow-ups.md:129-131`,
  `docs/contract.md:2503-2507`).
- **A Grok tool-use renewal hook.** Grok has no `PostToolUse` hook, so a Grok
  session's working mark lapses after 2 minutes of tool calls that are not
  Clax calls (`472e8c948:docs/superpowers/specs/2026-09-28-clax-design.md:1826-1830`).
  The proposal is one hand-over for Claude Code and Grok together
  (`docs/follow-ups.md:101-106`, Q5).

### 6.3 Parked flaky tests

From `docs/follow-ups.md:200-226`. **Every one passed in this gate run**,
so none was rerun alone; one clean run is not evidence that they are fixed.

| Test | Cause recorded |
|---|---|
| `crates/clax-mcp/tests/open_status.rs:17` `opened_follows_the_openers_exit_status` | a 1.5 s wait for the fake browser opener |
| `web/e2e/gesture.spec.ts`, N14 sandbox closed-shadow-root `sendToClaude` | 120 s timeout under load; suspected fix `e5dfa42` awaits a loaded full gates run (this run was one, and it passed) |
| `crates/clax-cli/tests/cli.rs:1388` `a_daemon_started_without_port_uses_the_homes_serve_port` | reserves a port by binding 0 and releasing it, a real race |
| `web/shell/src/artifact.test.ts`, "says so when the page of an opened thread never greets" | a 50 ms wait raced against 120 ms sleeps |
| `web/e2e/subpages.spec.ts`, "sandbox: one link inside the frame is one history entry" | about 1 run in 120 under load |
| `crates/clax-hooks/tests/golden.rs:316` `no_daemon_prints_nothing_and_starts_none` | timing under load |
| `web/e2e/artifact.spec.ts`, "sandbox: a second viewer's vote 2 s after another viewer's vote reloaded it publishes" | reloaded frame missing within 30 s once |
| `web/e2e/echo-chrome.spec.ts:420`, "subdomain: the artifact deleted while the viewer types in it leaves the keyboard free …" | once took 6.2 min |

### 6.4 Skips

- 48 `web/e2e/shots.spec.ts` screenshot tests skip in every gate run by
  design (`web/e2e/shots.spec.ts:16`). The spec asks that every UI change be
  checked in screenshots, light and dark, desktop and phone
  (`472e8c948:docs/superpowers/specs/2026-09-28-clax-design.md:2095-2103`); that check
  is manual and was not repeated here.
- The Codex plugin validator (6.1).
- `scripts/test-install.sh:215` skips its `shasum` fallback where `shasum`
  exists, as on this machine; `scripts/test-dev.sh:310` skips its recipe
  cases without `just` (present here, so those ran).

### 6.5 Known issues and limitations

Open defects and limits recorded in `docs/follow-ups.md:110-198` and
`docs/contract.md:2420-2536`, none fixed by this run:

- The daemon compresses no response, which costs time to usable over a LAN
  (`docs/follow-ups.md:182-187`).
- The bridge says nothing while a page's scripts hold up the parse, and a
  lazy part that loads after failing stays failed until the page's next hello
  (`docs/follow-ups.md:188-198`).
- The daemon's own `/mcp` `status` does not report `upgrade_held`; one
  canonicalization in daemon replacement has no test; `clax doctor --agent`'s
  `binary` check probes differently from the wrapper, conflates four causes
  under "not a usable clax binary", can block in `version_line`, and
  shows a stale held-upgrade reason; wrapper probes plus daemon start can
  exceed Codex's MCP startup timeout; seven usability items in
  `scripts/verify-harnesses.sh` (`docs/follow-ups.md:133-180`).
- Comment mode cannot pick inside a nested `<iframe>`, which also renders
  blank in clips; CSS counters restart in region clips; a page shares its
  realm with the bridge, so in comment mode it can report a pick the viewer
  did not make (`docs/contract.md:2422-2426`, `:2500-2502`).
- What any viewer, including a tokenless LAN viewer, may read: every
  artifact, its threads, working lists with agent messages, presence and seen
  marks (`docs/contract.md:2508-2513`). Token holders are trusted with every
  working record (`:2514-2520`).
- A Grok sandbox profile blocks a daemon the shim starts; a Grok session's
  tier 5 needs the agent to start the monitor; `/new` and `/resume` in Grok are
  unmeasured (`docs/contract.md:2442-2458`).
- `just dev claude` sessions cannot use the channel and use the background
  fallback (`docs/contract.md:2472-2474`).

## 7. Bundle and performance numbers

Bundle sizes, from the gate run's build, printed by the bundle gate's own
script run again on that build (`cd web && node scripts/bundle-size.mjs`,
exit 0):

```
gzip bytes: gallery 26683, artifact 62854, eager bridge 5449, parts: comment 10773, clip 15004, caps 8144, room 3325, sample 3340; raw bytes: fonts 50144
```

Against `web/perf/bundle-budget.json`: gallery 26683 / 26748, artifact
62854 / 62854 (exactly at budget, no headroom), eager bridge 5449 / 5491,
comment 10773 / 11821, clip 15004 / 16504, caps 8144 / 8773, room 3325 /
3657, sample 3340 / 3674, fonts 50144 / 50144 (at budget).

Time to usable, from the gate run's `web/perf/results.json` (median of 9
samples, first attempt; no Playwright retry was needed), in milliseconds,
on `darwin-arm64` where budgets are enforced (`web/perf/budget.json`,
`"enforceTargets": true`):

| Metric | subdomain | budget | sandbox | budget |
|---|---|---|---|---|
| firstPaint | 57.9 | 81 | 57.8 | 75 |
| commentReady | 73.4 | 86 | 72.9 | 86 |
| framePaint | 45.7 | 76 | 45.7 | 75 |
| readyLatency | 24.0 | 63 | 24.8 | 62 |
| coldLatency | 8.0 | 38 | 7.1 | 38 |
| control | 40 | (44) | 40 | (44) |

These are loopback numbers on one machine. No LAN measurement exists, and the
daemon does not compress responses (6.5).

## 8. Clax in Chrome

The Chrome overlay (spec `472e8c948:docs/superpowers/specs/2026-10-05-chrome-overlay-design.md`,
main spec D19), on branch `chrome-overlay`. Machine as above: macOS 26.6.2,
arm64, Node v26.8.2; Playwright 1.63.0 with its Chromium 153.0.8010.12
(`channel: "chromium"`, new headless).

### 8.1 How a person sets it up

```
clax init                       # writes ~/.clax/extension and the native host
                                # manifests for Chrome, Chromium, Brave and Edge
# chrome://extensions → Developer mode → Load unpacked → ~/.clax/extension
clax extension status --json    # extension_id, files, launcher, each browser's manifest
```

### 8.2 What the browser test ran

Command: `cd web && npm run build && npx playwright test e2e/chrome-overlay.spec.ts`
(it also runs inside the web e2e lane of `scripts/quality_gates.sh`). Each
test has its own daemon (scratch `CLAX_HOME`, port 0), its own Vite dev
server on a copy of `web/e2e/live-site/`, and its own Chromium profile.
`clax extension install` registers the native host into that profile's
`NativeMessagingHosts` (`CLAX_NATIVE_HOST_DIRS=chromium=<profile>/NativeMessagingHosts`),
the test build of the extension replaces the release files in
`<home>/extension`, and Chromium loads it from there. Chromium does read the
host manifest from a profile given as `--user-data-dir`, and runs the
installed `host/launch.sh` → `host/ensure-clax.sh` → `clax native-host`
(the `bin` setting names this run's binary): the fallback in the plan (pairing
through the test hook) was not needed. Ten tests, all passing (Clax on
per tab since 2026-10-06; the worker's hook does what the command does,
turning Clax on in its tab, and the side panel is opened for that tab):

1. **The whole loop.** Chromium's own ID for `<home>/extension` equals the
   daemon's (`GET /api/extension`) and the CLI's (`clax extension status
   --json`). An agent session watches the dev server URL. The worker's hook
   (standing in for the toolbar icon) turns comment mode on; a page script
   finds no shadow root; a click on the page's button opens the composer
   frame; the post stores the thread with its clip and a snapshot that has
   the button and no `<script>`, `onload`, password value or hidden input.
   Chrome's own side panel (opened by `chrome.sidePanel.open` under a real
   click in an extension page, then driven over CDP, as Playwright does not
   list it) shows the thread and sends it; the session's feedback carries
   `live page <url>` and `Snapshot:`. Editing `main.js` makes Vite hot-update
   the page: the pin follows the relabelled button, then the thread goes to
   Detached when the button is removed. The agent's `addressed: true` reply
   shows in the panel, and the overlay's quiet snapshot links it. The shell's
   gallery shows the Live chip, the shell's viewer is the extension's owner
   viewer, and the snapshot view shows the thread with Comment disabled.
   The Vite update is a hot one (a `window` marker set before the edit
   survives it). The comment's POST passes the gateway, which refuses a
   write without `Origin`, so Chrome sends `Origin` on it. Reported, not
   judged, on the implementer's runs: icon → comment mode on 9–33 ms; pick
   → composer 142–253 ms (a review run printed 42 ms and 354 ms).
2. **Daemon restarted on another port.** The pairing names the old port; the
   panel shows `daemon_unreachable` with Retry; Retry pairs again with the new
   daemon and the error clears.
3. **Per tab.** Clax turned on in one tab of the dev server (its panel
   open and enabled for it): a second tab of the same origin, opened and
   reloaded after, has no overlay host, no worker record and its side panel
   disabled (`chrome.sidePanel.getOptions({tabId})`), while a pick in the
   first tab opens its composer. A reload of the first tab brings the
   overlay back (comment mode off, panel still enabled); a navigation to the
   same server under `127.0.0.1` (another origin) turns Clax off there, its
   panel disabled; Back to `localhost` shows no overlay, and Clax stays off.
   Playwright runs Chromium with its back/forward cache off (turned on,
   Back closed the page under Playwright), so the page loads again; a page
   restored from the cache, whose overlay the worker's refusal stops, is
   held by the unit tests and checked by hand (below).
4. With only the dev server's origin held (the release build's state once a
   person allows a site; the test build with `host_permissions` narrowed):
   a `history.pushState` route change keeps the overlay and comment mode
   (Chrome reports it to `tabs.onUpdated` as `loading`, then `complete`); a
   page's MutationObserver sees the host hide for the screenshot and show
   again; the composer takes focus (the page sees `blur` and
   `document.activeElement` = `CLAX-OVERLAY`, and typed keys reach the
   composer); `window.frames.length` is 0; the post has no clip
   (`captureVisibleTab` needs `activeTab` or `<all_urls>`, spec L8); and the
   page's own iframe of `chrome-extension://<ID>/composer.html` is refused
   (`chrome-error://`).
5. With only the dev server's origin held: the panel's "Turn off in this
   tab" stops the overlay in place (no reload) and disables the tab's
   panel; turned on again, a reload keeps it on; a navigation to
   `127.0.0.1`, whose URL the extension may not read, turns it off.
6. A composer frame loaded a second time (a navigation over CDP: the page
   cannot reach the frame) is closed, its pick cancelled, nothing posted,
   and comment mode stays on.
7. Two toggles at once (the worker's hook called twice concurrently) leave
   one pins host in the page: the isolated world's flag starts the overlay
   once, whether one injection or both ran `overlay.js` (which of the two
   happened is not observed).
8. Under a page's modal `<dialog>`, a pick inside the dialog opens the
   composer, which has focus and takes the keys, and its submit shortcut
   posts; the dialog's backdrop is on top at the composer's centre
   (`elementFromPoint` → `DIALOG`), so its buttons cannot be clicked while
   the dialog is open (spec §10.4).

9. **The whole site.** Three live pages of the dev server (`/`,
   `/users/1.html`, `/users/2.html`), a thread each, made through the
   daemon. With Clax on at `/`, the panel lists `/`'s thread above
   "Elsewhere on this site" and both user pages' threads under their paths;
   `/users/1.html`'s thread, whose anchor is also on `/`, resolves there
   ("Pinned here"). Clicking it takes the tab to `/users/1.html`, where it is
   selected and found. "Move…" on `/`'s thread re-files it under
   `/users/1.html` (its card leaves the other pages). "Merge pages" with
   `/users/:id` previews both user pages, asks to confirm ("Merge 2 pages
   (3 threads)"), merges the three threads onto the
   canonical page, and the tab's page becomes it (three threads);
   "Un-merge", confirmed, deletes the rule and each thread goes back to the page of the
   path it was made at, the tab's page then holding two.
10. **Joined sites** (spec §7.2, owner decisions 2026-10-06). A second
    Vite dev server serves the same app on another port. Two threads are
    made through the daemon on the first port (`/` and `/users/1.html`),
    and an agent session's scope watch is put on the second port (the
    token API, as `watch` does). With Clax on at the second port's `/`, the
    panel says "Looks like localhost:<first port> — same app?"; the site is
    not joined until Join is clicked; then it is, the panel says so, both
    old threads list in the panel (`/`'s as this page's, `/users/1.html`'s
    elsewhere), and the pin made on the first port resolves on the second.
    A comment then made on the first port and sent to the agent reaches the
    session watching the second. After a lookup makes the first port the
    most recently used, clicking `/users/1.html`'s thread takes the tab to
    the first port, where Clax stays on (for that origin, panel enabled)
    and the thread is selected and found. With the first server stopped,
    clicking `/`'s thread opens it on the second port, the next address
    that answers, and Clax stays on there. (The panel's clicks run with a
    user gesture, which Join needs to ask Chrome for the other origin.)

Found by this test and fixed, each with a regression test:

- Chrome sends no `Origin` on the worker's GETs when the extension holds a
  host permission for the daemon's origin (`<all_urls>`, or "On all sites"),
  marking them `Sec-Fetch-Site: none`; the gateway refused them all with
  `forbidden_origin`, so no page could be looked up. The gateway now counts
  a GET with the credential, no `Origin` and `Sec-Fetch-Site: none` as the
  extension's (provisional, pending the owner's confirmation; writes
  without `Origin` stay refused) (`crates/clax-server/tests/api_gateway.rs`,
  `a_credential_without_origin_is_the_extensions_only_when_the_browser_says_none`).
- Registered loaders were gone after the browser restart (Chromium dropped
  the registered content script across a restart with `--load-extension`;
  whether Chrome does the same on an update or reload was not checked),
  while the origin record stayed; the worker now registers them again at
  each start
  (`web/extension/src/sw/origins.test.ts`). Superseded on 2026-10-06: Clax
  is on per tab and registers no loader; the worker unregisters any an
  earlier build left.
- Retry after `daemon_unreachable` did not pair again, so within 10 s of the
  last pairing a daemon restart could not be recovered from the panel;
  Retry now pairs again for it (`web/extension/src/sw/panel.test.ts`, and
  test 2 above).

### 8.3 Not exercised; only a person can check

- The toolbar icon, its permission prompt and the per-origin grant (the
  test build holds `<all_urls>` or a fixed origin; the worker's test hook
  stands in for the click). Chrome keeping `activeTab` through a
  same-origin reload, and withdrawing it at another origin, is exercised
  with a real action click (CDP's `Extensions.triggerAction`) in
  `web/e2e/chrome-overlay.spec.ts`.
- The side panel opened by the icon in that tab (the test opens Chrome's
  real side panel, but through `chrome.sidePanel.open({tabId})` from an
  extension page), and the icon's second click turning Clax off in the tab
  (its panel closing, the pins going without a reload).
- Clax per tab by hand: with Clax on in one tab of the dev server, open a
  second tab of it and a new tab: no pins, no panel, and the icon there
  turns Clax on in that tab alone. Switch between the tabs: the panel hides
  on a tab Clax is off in and shows again on the way back. A reload of the
  on tab keeps the pins (comment mode off); a link to another site turns it
  off, and Back shows the page without pins (Chrome restores it from the
  back/forward cache: its overlay must stop at once). Quit and start Chrome: no tab
  has Clax on.
- The first click on a new origin: the panel opens **and** Chrome's
  permission prompt appears, from the one gesture (the unit test asserts
  only the order of the calls: `sidePanel.setOptions`, `sidePanel.open`,
  `permissions.request`, all before any `await`).
- Declining the permission: Clax stays on in the tab through a reload
  (Chrome keeps the gesture's `activeTab` within the origin, so the worker
  reads the tab and injects the overlay again); check by hand that the
  pins come back and the panel's Comment works.
- Discard a tab Clax is on (chrome://discards), restore it, press Comment
  in the panel and pick: record whether the composer has a screenshot. If
  Chrome dropped the grant, the composer says how to get one and the
  panel's next Comment names the command.
- An on tab dragged into another window: its panel goes with it, shows
  that tab's threads, and "Turn off in this tab" turns off that tab (the
  panel is pinned to its tab, `?tab=`; unit tests hold the pinning and the
  presence window).
- Prerender activation and same-origin back/forward restore in an on tab:
  a link Chrome prerendered (for example from the omnibox), and Back/Forward
  between two pages of the dev server. The pins should be there after
  each; the worker injects again on a URL change whose document lacks the
  overlay, in case Chrome reports no load for it.
- An icon click right after Chrome stopped the worker, in a tab Clax is on
  in: the panel may show for a moment, then close as Clax turns off (the
  worker cannot read its tabs back before the click's gesture ends).
- The site's threads by hand, light and dark, at the panel's narrowest
  width: long paths end in an ellipsis with the whole path on hover; a
  pin of another page's thread is outlined and its tooltip says "from
  <path>"; the filter and the collapsed groups come back after closing
  and reopening the panel, per site; a merge of more than 200 threads
  shows its progress across batches; an agent's reply on another page
  appears in its card without a reload.
- Joined sites by hand (spec §7.2): run a dev server on one port, comment,
  stop it and start it on another port, then turn Clax on there. The
  suggestion appears once (not for a site already joined, nor after Not now
  within a day, nor ever after Never for that pair); Join shows Chrome's
  permission prompt for the other port in the release build (the test
  build holds every origin), and declining it joins nothing and says why.
  Under Addresses: both ports are listed, "Split off" splits one (its next
  comment starts a page of its own; the site keeps what it had), and "Same
  app as…" lists the other sites. In the gallery, after first paint: one
  Sites entry per site, a joined one named after the port used last with
  "also <other port>", and its ⋯ menu joins and splits (light and dark, and
  at phone width the menu stays on screen). A live page card's address is
  the port used last. An agent in a real session watching one port gets the
  comments of the other, and its `watch` result lists both origins.
  A join made in the gallery asks Chrome nothing (a page cannot): the first
  thread opened from the panel on the other port asks for it, and a tab
  that goes there without it turns Clax off, its button saying why. A join
  stopped midway (close the panel during a join of more than 200 threads):
  the panel says how many threads are left with Continue joining, the
  gallery with Finish joining, and another join or a split waits for it.
  A page merged away by a join keeps its `/a/<id>` link and snapshots and
  is gone from the gallery.
- The panel's Sites tab (the owner's, beside Page and Inbox) by hand: on a
  tab Clax is off in, and on one showing neither dev server, it lists
  every site Clax has live pages of, the most recently active first, each
  with its addresses and its page and thread counts. "Split off" on an
  address of a joined site splits it off; "Join with…" and Join join the
  picked site into that one, showing Chrome's permission prompt for every
  origin of the site the join makes (release build), in batches while
  threads remain; a join stopped midway shows Continue joining. The list
  is read again after each change, and a tab on the changed site reloads
  its site's listing.
- Alt+Shift+C and the page's context menu entry (each turns Clax on in its
  tab, the panel enabled but not opened; where Clax is on, each flips
  comment mode).
- Chrome stable, Brave and Edge: host registration on macOS and Linux, and
  Load unpacked of `~/.clax/extension` by a person (only Playwright's
  Chromium ran, on macOS).
- An agent in a real Claude Code or Codex session watching a dev server
  through the MCP `watch` tool (the test registers the session and its watch
  over HTTP).
- The self-reload after `clax init` installs a newer extension, and the
  overlay's re-injection beside an orphaned one after an extension reload:
  in Playwright's Chromium, `chrome.runtime.reload()` of an extension loaded
  with `--load-extension` unloads it (its pages answer
  `ERR_BLOCKED_BY_CLIENT` and no worker starts), with or without
  `--disable-extensions-except`, and with `Extensions.loadUnpacked` the
  worker never started; so neither was run.
- The shell and the side panel sharing the owner's marks by hand (read a
  thread in one; it is not new in the other).
- Pins found by hit testing, and the cursor, as spec §10.4 says a page can
  observe them (not measured).
- Stacking under a page's popover or non-modal top-layer element opened
  after the overlay (only a modal dialog was tried).
- Two injections racing for certain: test 7 shows one overlay after two
  concurrent toggles, but not that both injections reached the page.
- Neither signing script has run against a real 1Password: only the
  test's fake `op` has served a key. No zip has been uploaded to the Chrome
  Web Store, so neither the first upload with `key.pem` nor the store's
  handling of a later release has been seen.

### 8.4 The owner's steps outside Clax

Signing is local, owner-run and approval-gated (spec L15, §6.7). The private
key lives only in the owner's 1Password; Clax, its agents, its builds and CI
never read it, and both scripts refuse to run when `CI` is set. Only the
owner does these steps.

1. Create the key in 1Password without writing it to disk, for example
   `openssl genpkey -algorithm RSA -pkeyopt rsa_keygen_bits:2048 | op document create - --title "Clax extension key" --file-name key.pem`
   (or generate it in the 1Password app).
2. Set `CLAX_EXTENSION_KEY_REF` to its full secret reference (1Password's
   Copy Secret Reference on the key gives it, for example
   `op://<vault>/<item>/key.pem`), in the owner's shell only; no vault or
   item name goes into the repository. `op read "$CLAX_EXTENSION_KEY_REF"`
   must print the PEM key.
3. Run `scripts/extension-pubkey.sh`. It reads the key once (with the
   1Password app's CLI integration, the app asks for approval; a
   service-account token does not ask), writes its public half to
   `web/extension/key/key.pub.b64` and prints the extension ID. Commit that
   file. The key is built into the binary, so rebuild and reinstall clax
   (`just install`). The extension's ID then becomes the key's, once: run
   `clax init`, which writes the new native-host registration, and each
   person loads `~/.clax/extension` unpacked again.
4. For the Chrome Web Store listing's first upload only, run
   `scripts/pack-extension.sh --first-upload`. It builds the release
   extension and writes a zip holding the build, with `key` removed from
   its `manifest.json` (the store refuses a manifest with `key`), and the
   private key at its root as `key.pem`, which fixes the listed ID to the
   committed key's. That zip goes to a new owner-only directory under
   `$TMPDIR`, outside the repository; delete it once uploaded. Every later
   release is `scripts/pack-extension.sh`, which writes
   `dist/clax-extension-<version>.zip`, also without `key` in its manifest
   and without `key.pem` (the Web Store re-signs each release itself).
   `--crx` also writes a signed `dist/clax-extension-<version>.crx` with
   Chromium (`CLAX_CHROMIUM` names the binary); its manifest keeps `key`.
5. Upload the zip by hand in the Chrome Web Store developer dashboard.

`scripts/pack-extension.sh` refuses a build whose manifest `key` is not the
1Password key's public half, so a zip never carries a key other than the
committed one. The key passes through a pipe (`extension-pubkey.sh`) or a
mode-0600 temporary file removed on exit, interrupt or termination
(`pack-extension.sh`).

`scripts/test-extension-signing.sh` (scripts lane of
`scripts/quality_gates.sh`) tests both scripts with a fake `op` serving a
throwaway key: the public key and the ID it prints (checked against the rule
`crates/clax-core/src/extension.rs` pins), exit 2 without
`CLAX_EXTENSION_KEY_REF` or under `CI` with no `op` call, the zip without
and with `key.pem` and its manifest without `key`, a mismatched manifest
key, no copy of the key left in the repository or `$TMPDIR` (also after
SIGINT mid-run, and after SIGINT once `key.pem` is in an unfinished
`--first-upload` zip) and none printed,
and a `.crx` signed with the key when a Chromium is found (skipped under
`CI`). No gate calls 1Password.

### 8.5 Releasing it

- Release notes: "This release adds a schema guard: a newer database is
  refused by this and later binaries. Older binaries cannot be fixed: do
  not run an older clax after this one (check plugin pins); run `clax stop`
  after any downgrade."
- The plugin pins for this release must be at or above it, so no plugin
  starts an older daemon on the migrated database (spec §16, known
  limitations).

## 9. Agent questions and the inbox

Spec `472e8c948:docs/superpowers/specs/2026-10-06-agent-questions-and-inbox-design.md`,
branch `agent-questions`. Commit under test: `0924bca` (the tests and smoke
script; this record is the commit after it). Run on 2026-10-08, machine as
above (macOS 26.6.2, arm64, Node v26.8.2), Playwright 1.63.0, Claude Code
2.1.293 (`claude --version`), `clax 0.3.0` (`target/debug/clax --version`,
this branch's build), tmux 3.7c. The machine was shared with other runs
(load average 20 to 52 during these runs); the failures this caused are
listed with their reruns.

### 9.1 Chromium end to end

Command: `cd web && npx playwright test e2e/questions.spec.ts e2e/inbox.spec.ts e2e/chrome-overlay.spec.ts`.
Each question and inbox test has a daemon of its own (scratch `CLAX_HOME`,
port 0). Result: 18 passed (16.3 s), first attempt. The question and inbox
specs also ran 4 times each (`--repeat-each 4`): 32 passed.

- `questions.spec.ts`
  - an `ask` with two questions (options with previews, then free text),
    answered on the gallery's card: the title carries the count, the
    focused option's preview shows, and the session's long poll returns
    `answered` via `shell` with `[{selected: ["One"], text: null},
    {selected: [], text: "keep it light"}]`;
  - a question about an artifact shows in its sidebar above its threads;
  - a LAN viewer (`/api/token` answered 403, as the other LAN tests do) sees
    no question card and no Inbox link, on the artifact view and the
    gallery, and makes no request to `/api/questions*` or `/api/inbox*`;
  - with a fake `Notification` and no Clax tab focused, a new question
    shows exactly one notification, "claude asks: Pick" (the test asks
    once the feeds have subscribed: an item that arrives before then is
    fetched and shown, not announced);
  - the three Task 10 tests (focus while Skip is pending, focus on close,
    `/inbox` search in the URL).
- `inbox.spec.ts`: an owner thread (owner cookie) and an agent reply
  arrive unread (count 2: the publication and the reply); opening the row
  goes to the artifact and the look marks the reply read; `/inbox?search=blue`
  then shows no unread match and the reply under **Show N read items**; a
  second reply arrives live and **Mark all read** hides the count.
- `chrome-overlay.spec.ts`: the Task 11 case ("the panel shows the live
  page's questions above its threads, answers one, and reads the inbox")
  already covers the panel's question block (answered there, recorded as
  `extension`) and the Inbox tab's count and items; it is unchanged.

### 9.2 The real Claude Code hook

Command: `scripts/smoke-claude-ask.sh <scratch>` (manual, not a gate; about
25 s). It runs an interactive `claude` (no `-p`) in a detached tmux session
with `--plugin-dir plugins/claude-code`, `CLAUDE_CONFIG_DIR=<scratch>/claude`
(first-run settings pre-written there; `~/.claude` is neither read nor
written), `ANTHROPIC_BASE_URL` pointing at `scripts/fake-anthropic.py` and
`ANTHROPIC_API_KEY=sk-ant-fake`: no login, no model call. The fake's first
answer calls `AskUserQuestion` ("Which layout?": "Two columns" / "One
column"); its second echoes the tool result it was sent, which it logs in
`requests.jsonl`. The daemon ran in a scratch `CLAX_HOME` on a free port.

Output (scratch path abbreviated; full run, panes and the hook log lines in
`.superpowers/sdd/2026-10-06-agent-questions-and-inbox/evidence/smoke-claude-ask/`
in the worktree, which git ignores):

```
smoke: 2.1.293 (Claude Code), clax 0.3.0
smoke: PASS: 4 no surface: dialog 0.5 s after the tool call; question 01M4CXSS0ZHXBP4BT1QGR81MRZ answered via terminal; tool result: Your questions have been answered: "Which layout?"="One column". You can now continue with these answers in mind.
smoke: owner stream 3df7a4503a6ed6ebcd3c01bac715bb55 holds inbox (curl PID 71740)
smoke: PASS: 1 answered in Clax: question 01M4CXSVG9FNM36FGNTM8QF9HT answered via cli, no dialog, inbox item read; tool result: Your questions have been answered: "Which layout?"="One column". You can now continue with these answers in mind.
smoke: PASS: 2 skipped: question 01M4CXSX6BT975CNNG9NJRCPSG declined, no dialog; tool result (is_error): PreToolUse:AskUserQuestion hook error: The person chose not to answer this question in Clax. Continue without the answer, or ask again differently.
smoke: PASS: 3 moved to the terminal: dialog after release, question 01M4CXT3NJSW0PHVYCXBM74MR0 answered via terminal; tool result: Your questions have been answered: "Which layout?"="One column". You can now continue with these answers in mind.
smoke: channel: AskUserQuestion offered: yes; the call reached the hook (mirrored into Clax); Claude Code said: --dangerously-load-development-channels ignored (plugin:clax@clax), Channels are not currently available
smoke: PASS (panes in $SCRATCH/smoke-ask2/panes, requests in $SCRATCH/smoke-ask2/requests.jsonl)
```

`hooks.log` for the same run (`bin=` removed):

```
event=ask ... ask mode=terminal outcome=terminal waited_s=0     (4)
event=asked ...
event=ask duration_ms=399 ... ask mode=wait outcome=answered waited_s=0   (1)
event=asked ...
event=ask duration_ms=411 ... ask mode=wait outcome=declined waited_s=0   (2)
event=ask duration_ms=2119 ... ask mode=wait outcome=released waited_s=2  (3)
event=asked ...
event=ask duration_ms=1810 ... ask mode=wait outcome=error waited_s=1     (channel run, its session killed while the hook waited)
```

What Claude Code did, scenario by scenario:

1. **Answered in Clax.** Claude Code applied the hook's `updatedInput`: no
   dialog was drawn, the transcript reads "User answered Claude's
   questions: · Which layout? → One column", and the model's tool result
   is the answer. The question's inbox item is read. Through the token from
   curl, `answered_via` is `cli` even with the shell's `Origin` (§6.2: the
   token from no browser).
2. **Skipped.** The deny reached the model as an error tool result,
   prefixed by Claude Code with "PreToolUse:AskUserQuestion hook error: ";
   the transcript shows "Tool result: ERROR PreToolUse:AskUserQuestion hook
   error: …".
3. **Moved to the terminal.** The hook exited silently and Claude Code drew
   its own dialog; `2` chose "One column"; `PostToolUse` recorded the
   answer, `answered` via `terminal`.
4. **No surface.** The daemon chose `terminal`; the dialog appeared 0.5 s
   (first run: 0.3 s) after the fake answered with the call.

**The channel.** With API-key authentication Claude Code 2.1.293 does not
load development channels at all ("Channels are not currently available"),
so the session was an ordinary one: `AskUserQuestion` was offered and
mirrored. Whether a session whose Clax channel is active (a claude.ai login)
is offered `AskUserQuestion` was not checked: the owner's login was not
used. Spec §4.2 records this.

The fake differs from the plan's description in one point, recorded in its
docstring: Claude Code 2.1.293 can end the request's `messages` with a
`system` message (the SessionStart hook's context) after the person's
prompt, so the fake judges a turn by the messages after the last assistant
message, not by the last message.

### 9.3 Gates and performance

`scripts/quality_gates.sh` on `0924bca`, run three times under the shared
load; every lane but **plugins** passed in at least one run, and each
other failure passed when run alone:

- **plugins** failed in every run: "the plugins pin 'nothing', but the
  newest release tag is v0.3.1". `v0.3.1` (`978fc2f`, 2026-10-07) is a tag
  on main that this branch does not contain; it clears when the branch is
  rebased onto main and the pin is moved, which is not this task's.
- **web unit** (`snapshot.test.ts` "linear time", 5 s timeout) once:
  40/40 alone. **pi extension** (two 20 s timeouts) once: passed alone.
  **web e2e** once: `streams.spec.ts:89` ("open Stream one (0) took 1209 ms")
  and `chrome-overlay.spec.ts:120`: both passed alone. **plugin wrapper**
  (a slow first-run download case) once: `scripts/test-ensure-clax.sh`
  passed alone.
- The perf gates do not run after a lane fails, so they ran alone:
  `scripts/perf-daemon.sh --quick` and `scripts/perf-clients.sh --quick`
  within budget; `CLAX_PERF_QUICK=1 npm run perf` passed, its subdomain
  sample within budget on the retry (comment ready 101 ms against a
  94 ms limit on the first, under load average 21).

The inbox rows of `scripts/perf-daemon.sh --quick` (seed: 6,000 items over
64 threads, 1,280 versions, 20 questions; limit 53 ms after the idle
scale):

```
inbox tab      GET /healthz                   147       5.3       6.7  ok
inbox tab      GET /a/<id>                    136       6.5      17.9  ok
inbox tab      GET /c/<id>/v/1/               146       5.7      13.8  ok
inbox tab      GET /api/artifacts/<id>        136       5.8      17.2  ok
inbox alone    GET /api/inbox?read=unread      21       2.3            ok
inbox alone    GET /api/inbox?q=header         21       3.8            ok
inbox alone    GET /api/inbox/summary          21       1.7            ok
```

### 9.4 Not covered

- Codex's `request_user_input` and Grok Build's `ask_user_question`: not
  mirrored by design (§4.5); nothing was run.
- A real model choosing `ask` or `AskUserQuestion`: every model turn here is
  scripted.
- A Claude Code session with an active development channel (above).
- The Answer in the terminal timer (`terminal_after_s`) and Esc while the
  hook waits were not driven in the real `claude`; they are covered by the
  hook's tests against a fake and a real daemon (Task 6).

## 10. Toolpath audit

Spec `472e8c948:docs/superpowers/specs/2026-10-06-toolpath-audit-design.md`, branch
`toolpath-audit`; the contract is "Toolpath journal and export" in
`docs/contract.md`. Build under test: `d436b13`, the commit before this
record (`clax version --verbose`: `clax 0.4.0`, `commit
d436b131bd2763381dfd6bac6b45166cf751c2d5`). Run on 2026-10-09, macOS 26.6.2,
arm64, Node v26.8.2, Claude Code 2.1.294. The machine was shared with other
runs.

### 10.1 Manual check: a Claude Code publish, a LAN reply, an export

What ran, exactly:

- **Claude Code:** the real `claude` 2.1.294, non-interactive (`claude -p`),
  with this branch's plugin (`--plugin-dir plugins/claude-code`), so the
  plugin wrapper, the MCP shim and every hook ran. Its model was a scripted
  Messages API on 127.0.0.1, a variant of `scripts/fake-anthropic.py` whose
  first turn calls the publish tool Claude Code offers
  (`mcp__plugin_clax_clax__publish`) with a fixed `html`, `title` and
  `note`. No model was called, and no login was used: `CLAUDE_CONFIG_DIR`
  was a scratch directory with the first-run settings `smoke-claude-ask.sh`
  writes, and every `CLAUDE*` variable of the calling session was unset.
- **Clax:** `CLAX_BIN` was this branch's debug build, through
  `scripts/stable-bin.sh target/debug/clax target/clax-bin/debug`. Its
  daemon ran in a scratch `CLAX_HOME` on a free port the kernel picked
  (`config.toml` `[serve] port`), and was stopped by `clax stop` and checked
  gone by its recorded PID. `~/.clax`, `~/.clax-dev` and `~/.claude` were
  not touched.
- **The repository:** a scratch git repository with one commit, the remote
  `origin` = `https://github.com/empathic/toolpath-check.git`, a modified
  tracked file and one untracked file (`git status --porcelain`:
  ` M README.md`, `?? untracked.txt`).
- **The LAN viewer:** the HTTP sequence of `TestServer::viewer`,
  `thread_as` and `reply_as` (`crates/clax-server/src/testing.rs`), with
  curl: the `clax_viewer` cookie alone, no token and no owner cookie.

The commands, in order (`$R` is the scratch run directory, `$BIN` the
stable copy of the debug build):

```
clax serve                                   # CLAX_HOME=$R/home, CLAX_NO_OPEN=1
cd $R/repo && env -u CLAUDECODE -u CLAUDE_CODE_ENTRYPOINT -u CLAUDE_CODE_SESSION_ID … \
    CLAUDE_CONFIG_DIR=$R/claude ANTHROPIC_BASE_URL=$FAKE ANTHROPIC_API_KEY=sk-ant-fake-… \
    CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1 DISABLE_AUTOUPDATER=1 CLAX_BIN=$BIN \
    claude -p "PUBLISH-T16: publish the page." --max-turns 3 \
      --plugin-dir plugins/claude-code --allowedTools mcp__plugin_clax_clax__publish </dev/null
curl -D - $BASE/api/viewers/me                                   # -> clax_viewer cookie
curl -X PUT -H "cookie: clax_viewer=$CK" -d '{"display_name":"Sam"}' $BASE/api/viewers/me
curl -H "cookie: clax_viewer=$CK" -F "anchor=<element_anchor()>" \
     -F "body=Could the heading say Q4?" -F version=1 $BASE/api/artifacts/$AID/threads
curl -H "cookie: clax_viewer=$CK" -d '{"body":"Also: a second paragraph, please."}' \
     $BASE/api/artifacts/$AID/threads/$TID/comments
clax toolpath export --artifact $AID -o $R/a.path.json
clax toolpath status
cd web && node validate.mjs $R/a.path.json   # Ajv2020 {strict, strictRequired: false} + ajv-formats,
                                             # the settings of web/scripts/toolpath-schema.test.ts,
                                             # against crates/clax-core/tests/toolpath/schema/
```

The export went to the scratch directory rather than `/tmp/a.path.json`.
Output (scratch paths abbreviated to `$R`):

```
+ repo $R/repo: head 354700201c5ea9b7861bbc7f3934ba0935972a9c, status:  M README.md ?? untracked.txt
+ claude exit=0 output: Tool result: { … "artifact_id": "gzatefywjgw0", … "title": "Toolpath check",
  "url": "http://localhost:50787/a/gzatefywjgw0", "version": 1 }
+ LAN viewer u_c401a33d59ac62e78c3979 Sam
+ viewer thread 01M4HPCWTV4VZ2S5F3CHKP04ZE
+ viewer reply HTTP 201
wrote $R/a.path.json (16381 bytes)
  exit=0
journal     on
directory   $R/home/toolpath/journal
segment     clax-87c34aff-20261010-001.path.jsonl
cursor      11 of newest event 11
lag         0 ms
last error  -
schema valid: true
path clax-artifact-gzatefywjgw0 head e000000000011 steps 8
  e000000000003 artifact.create agent:claude-code/443beecd-5074-46d6-8f20-599d6451dadd refs: session,agent-session,transcript,tool-call,at-revision,view
  e000000000004 version.publish agent:claude-code/443beecd-5074-46d6-8f20-599d6451dadd refs: artifact,session,agent-session,transcript,tool-call,at-revision,view
  e000000000005 watch.start agent:claude-code/443beecd-5074-46d6-8f20-599d6451dadd refs: artifact,agent-session,transcript,tool-call,at-revision,view
  e000000000006 tool.call agent:claude-code/443beecd-5074-46d6-8f20-599d6451dadd refs: artifact,session,produced,produced,produced,agent-session,transcript,view
  e000000000007 tool.call_id agent:claude-code/443beecd-5074-46d6-8f20-599d6451dadd refs: artifact,session,agent-session,tool-use,transcript,view
  e000000000009 thread.open human:clax-viewer/u_c401a33d59ac62e78c3979 refs: artifact,version,view
  e000000000010 comment.add human:clax-viewer/u_c401a33d59ac62e78c3979 refs: artifact,thread,replies-to,view
  e000000000011 comment.add human:clax-viewer/u_c401a33d59ac62e78c3979 refs: artifact,thread,replies-to,view
```

The publish's refs, as exported (install `87c34afffb4f8d8a495d53851aab54dd`
shortened to `<i>`):

```
e000000000004 version.publish
  at-revision   git:github:empathic/toolpath-check@354700201c5ea9b7861bbc7f3934ba0935972a9c
  agent-session agent://claude-code/443beecd-5074-46d6-8f20-599d6451dadd
  transcript    file://$R/claude/projects/<cwd>/443beecd-5074-46d6-8f20-599d6451dadd.jsonl
  tool-call     clax://<i>/s/01M4HPCVPTEN5PPMAY6PA9V286/call/01M4HPCVVFMRCKQ4XE3R7FBR7X
  git           {"branch":"main","dirty":true,"diff_bytes":203,"diff_sha256":"sha256:c1a24709…",
                 "head":"354700201c5e…","remote":"origin",
                 "remote_url":"https://github.com/empathic/toolpath-check.git","untracked":1, …}
  call          {"tool":"publish","call_id":"01M4HPCVVFMRCKQ4XE3R7FBR7X",
                 "args_sha256":"sha256:2a6839ba2aeb3e0d7475f3928f44c4ef58567ca46d087c05cde068ef50084b08"}
e000000000006 tool.call     produced [3, 4, 5], outcome ok
e000000000007 tool.call_id  call_id 01M4HPCVVFMRCKQ4XE3R7FBR7X, harness_call_id toolu_t16publish1,
                            harness_tool mcp__plugin_clax_clax__publish
  tool-use      agent://claude-code/443beecd-5074-46d6-8f20-599d6451dadd/tool/toolu_t16publish1
```

All five refs are there for the publish. Four of them (`at-revision`,
`agent-session`, `transcript`, `tool-call`) are on the `version.publish`
step. `tool-use` is on the call's `tool.call_id` step, which the PostToolUse
hook recorded and matched to the call: by the spec (§10.4), `tool-use` goes
only on `tool.call` and `tool.call_id` steps that carry a harness call ID.
The transcript file exists, and its `tool_use` block
(`toolu_t16publish1`, `mcp__plugin_clax_clax__publish`) hashes, by §12.2,
to the recorded `args_sha256`. So a reader can join this step to its
transcript call by exact ID and also by hash. `hooks.log` shows the hooks
that ran: `session-start` 107 ms, `prompt`, `call-id` 5 ms, `tool`, `stop`
89 ms, `session-end`, each `exit=0`.

### 10.2 Performance against main

`just perf`'s three stages, for main at `b263bbf` (a detached worktree
with its own web build and release build) and for this branch at
`d436b13`, each with its own scripts and its unchanged budget files. The
runs were interleaved stage by stage (daemon main, daemon branch, clients
main, clients branch, time to usable main, time to usable branch) between
21:21 and 21:27 on 2026-10-09, under a load average of 7 to 26 from other
work. Every stage passed on both.

| Measure | main `b263bbf` | branch `d436b13` |
|---|---|---|
| `perf-daemon.sh`: verdict | every probe within budget | every probe within budget |
| idle p95 `/healthz`, `/a/<id>` (ms) | 0.6, 1.9 | 1.9, 3.8 |
| 10 galleries p95 `/healthz`, `/a/<id>` (ms) | 2.9, 5.2 | 4.6, 8.6 |
| big publish p95 `/healthz`, `/a/<id>`; slowest publish per round (ms) | 0.5, 1.5; 91, 67, 854 | 2.5, 5.3; 264, 141, 82 |
| gallery alone `/api/artifacts` ratio (budget) | x2.11 (x3.57) | x2.86 (x3.67) |
| inbox alone p95 unread, search, summary (ms) | 1.5, 1.8, 0.6 | 3.7, 5.6, 2.0 |
| session probes join refresh, heartbeat, join change p50/p99 (ms) | (not on main) | 0.9/6.1, 0.6/1.2, 1.0/3.8 |
| `perf-clients.sh`: delivery p95 / max (ms) | 5.9 / 25.3 | 6.7 / 14.2 |
| cheap p95 (ms), RSS per client (KB), idle CPU | 1.6, 31.5, 0.1 % | 1.3, 30.9, 0.1 % |
| time to usable, subdomain: first paint, comment ready (ms; limits 81, 86) | 60, 81 | 60, 86 |
| time to usable, sandbox: first paint, comment ready (ms) | 60, 80 (limits 82, 94) | 60, 86 (limits 89, 102) |

The branch's daemon run met a load average of 14 to 26 against main's 7 to
14, and its idle quiet check read p95 2.8 ms against main's 1.3 ms, so its daemon numbers
are higher across the board, the idle rows included. Its subdomain comment
ready (86 ms) sat exactly on the limit, which the gate allows. The
branch's perf scripts are the ones it was rebased with: main has since
changed `scripts/perf-daemon.py` and `scripts/perf-clients.py` (the
calibration read inside the daemon, `b263bbf`; the delivery p95 over at
least 40 writes, `02350e8`), so main's run reports calibrations inside
the daemon and an "enough writes for p95" line that the branch's does not.

### 10.3 Gates

`just check` (`cargo fmt --all`, then `scripts/quality_gates.sh`) on the
branch with this record's documentation changes, in the background under
`caffeinate -i`, 21:27 to 21:32, total 294.9 s of wall clock. Every lane
passed but **time to usable** (`CLAX_PERF_QUICK=1 npm run perf`): its
subdomain sample's comment ready read 101, 98 and 100 ms against a limit
of 94 ms (scale 1.09) on the first try and both retries, under a load
average near 29. The sandbox sample passed.

That lane runs code this record did not touch, so it ran again alone,
three times, interleaved with main's build of the same lane
(`CLAX_TEST_BIN` the stable copy of each debug build), 21:32 to 21:33,
load average 16 to 30:

| Run | branch subdomain comment ready (limit 86) | main subdomain comment ready (limit 86) |
|---|---|---|
| 1 | 81 ms, passed | 83 ms, passed |
| 2 | 97 ms, then 81 ms on its retry: passed | 82 ms, passed |
| 3 | 83 ms, passed | 80 ms, passed |

Every rerun passed on both builds. The branch's subdomain comment ready
went over its limit in four of its eight samples in this record (the
gate run's three and rerun 2's first try; the others read 86, 81, 81 and
83 ms), and main's in none of its four (81, 83, 82 and 80 ms). The record for this
is a qualifier concern on spec §13.

## Appendix A: the browser-and-shim loop script

The script behind section 2.2, kept here so the run can be repeated. Save it
as `web/loop-verify.mjs` in a scratch checkout (it imports `@playwright/test`
from `web/node_modules`), build with `cargo build -p clax-cli` and the web UI
with `just web`, then run
`node loop-verify.mjs <checkout>/target/debug/clax <scratch-dir>`. It never
touches `~/.clax` and binds an ephemeral port.

```js
import { spawn, execFileSync } from "node:child_process";
import { readFileSync, existsSync, mkdtempSync } from "node:fs";
import { createInterface } from "node:readline";
import { join } from "node:path";
import { chromium } from "@playwright/test";

const BIN = process.argv[2];
const scratch = mkdtempSync(join(process.argv[3], "clax-verify-"));
const HOME = join(scratch, "home");
const env = { ...process.env, CLAX_HOME: HOME, CLAX_NO_OPEN: "1", CLAX_CODEX_BIN: "", CLAUDE_CODE_SESSION_ID: "verify-loop-1", RUST_LOG: "error" };
delete env.CLAUDE_PROJECT_DIR; delete env.CLAX_SESSION_ID;
const ok = (m) => console.log(`PASS: ${m}`);
const die = (m) => { console.log(`FAIL: ${m}`); cleanup(); process.exit(1); };

const shim = spawn(BIN, ["--port", "0", "mcp", "--agent", "claude"], { env, cwd: scratch, stdio: ["pipe", "pipe", "ignore"] });
const lines = createInterface({ input: shim.stdout });
const waiters = new Map();
lines.on("line", (l) => { const m = JSON.parse(l); if (m.id && waiters.has(m.id)) { waiters.get(m.id)(m); waiters.delete(m.id); } });
let n = 0;
const rpc = (method, params) => new Promise((res) => { const id = ++n; waiters.set(id, res); shim.stdin.write(JSON.stringify({ jsonrpc: "2.0", id, method, params }) + "\n"); });
async function call(name, args) {
  const m = await rpc("tools/call", { name, arguments: args });
  if (m.error || m.result.isError) die(`${name}: ${JSON.stringify(m.error ?? m.result)}`);
  const t = m.result.content.filter((c) => c.type === "text").map((c) => c.text);
  return [JSON.parse(t[0]), t[1] ?? null];
}
function cleanup() { try { shim.stdin.end(); } catch {} try { execFileSync(BIN, ["stop"], { env }); } catch {} }

await rpc("initialize", { protocolVersion: "2025-06-18", capabilities: {}, clientInfo: { name: "verify", version: "0" } });
shim.stdin.write(JSON.stringify({ jsonrpc: "2.0", method: "notifications/initialized" }) + "\n");

const [pub] = await call("publish", { html: "<title>Quarterly Review</title><main><h2>Quarterly goals</h2><ul><li>Ship</li><li>Grow</li><li>Drop this</li></ul></main>" });
const info = JSON.parse(readFileSync(join(HOME, "daemon.json"), "utf8"));
ok(`published through the stdio shim: ${pub.url} (v${pub.version}); daemon port ${info.port}, CLAX_HOME ${HOME}`);
const [st] = await call("status", {});
ok(`status names the session: harness=${st.session?.harness ?? JSON.stringify(st.session)}`);

const browser = await chromium.launch();
const page = await browser.newPage();
await page.goto(pub.url);
await page.getByRole("button", { name: "People and agents" }).click();
const field = page.getByRole("dialog", { name: "People and agents" }).getByLabel("Your name");
await field.fill("Alex"); await field.press("Enter"); await page.keyboard.press("Escape");
const re = new RegExp(`(${pub.artifact_id}\\.localhost:\\d+/v/1/|/c/${pub.artifact_id}/v/1/)$`);
for (let i = 0; i < 100 && !page.frame({ url: re }); i++) await page.waitForTimeout(100);
const frame = page.frame({ url: re }) ?? die("content frame never loaded");
ok(`browser loaded the shell and the content frame at ${frame.url()}`);
await page.getByRole("button", { name: "Comment", exact: true }).click();
await frame.locator("h2").hover();
await frame.locator("clax-overlay .o").waitFor({ state: "visible" });
await frame.locator("h2").click();
const composer = page.locator(".composer");
await composer.locator("img.clip").waitFor({ state: "visible" });
await composer.locator("textarea").fill("Make this a two-column layout and drop the third bullet.");
await composer.getByRole("button", { name: "Post comment" }).click();
const card = page.locator(".section-open .thread-card").first();
const sendBtn = card.getByRole("button", { name: /^Send to / });
const sendLabel = await sendBtn.innerText();
await sendBtn.click();
await card.locator(".waiting").waitFor({ state: "visible" });
const tid = await card.getAttribute("data-thread");
ok(`browser: picked the h2 in comment mode, posted with a clip, pressed "${sendLabel.trim()}"; card reads "${(await card.locator(".waiting").innerText()).trim()}"`);

const [listed, trailing] = await call("list", {});
if (!trailing || listed.feedback?.length !== 1 || listed.feedback[0].thread_id !== tid) die(`no piggyback: ${JSON.stringify(listed.feedback)} ${trailing}`);
console.log(trailing.split("\n").map((l) => "  | " + l).join("\n"));
const clip = listed.feedback[0].clip_path;
if (!existsSync(clip) || readFileSync(clip).subarray(0, 4).toString("hex") !== "89504e47") die(`clip ${clip}`);
ok(`agent session: the next tool result (list) carried thread ${tid} with author Alex and a PNG clip from the browser's capture`);
await card.locator(".st.ag").filter({ hasText: "is working on it" }).waitFor({ timeout: 20000 });
ok(`browser: the card shows "${(await card.locator(".st.ag").innerText()).trim()}"`);

const [read] = await call("comments_read", { url_or_id: pub.artifact_id, thread_id: tid });
ok(`comments_read returned the thread (${JSON.stringify(read).length} bytes)`);
await call("comments_reply", { url_or_id: pub.artifact_id, thread_id: tid, text: "Done: two columns, third bullet removed." });
await card.locator(".msg.agent").filter({ hasText: "Done: two columns" }).waitFor({ timeout: 20000 });
ok(`browser: the agent's reply appeared live, authored "${(await card.locator(".msg.agent .author").first().innerText()).trim()}"`);
await call("comments_resolve", { url_or_id: pub.artifact_id, thread_id: tid });
const done = page.locator(".section-resolved .thread-card");
await done.filter({ hasText: "Done: two columns" }).waitFor({ timeout: 20000 });
ok(`browser: the thread moved to Resolved; history reads "${(await done.locator(".hist").innerText()).trim().replace(/\s+/g, " ")}"`);
const t = await (await fetch(`http://127.0.0.1:${info.port}/api/artifacts/${pub.artifact_id}/threads?include_resolved=true`)).json();
const th = (t.threads ?? t).find((x) => x.id === tid);
ok(`daemon: thread status=${th.status}, feedback_state=${JSON.stringify(th.feedback_state)}`);

await browser.close();
cleanup();
await new Promise((r) => shim.on("exit", r));
let alive = true; try { process.kill(info.pid, 0); } catch { alive = false; }
for (let i = 0; i < 50 && alive; i++) { await new Promise((r) => setTimeout(r, 100)); try { process.kill(info.pid, 0); } catch { alive = false; } }
if (alive) die(`daemon pid ${info.pid} still running`);
ok(`shim exited, daemon pid ${info.pid} stopped`);
console.log("loop verify passed");
```
