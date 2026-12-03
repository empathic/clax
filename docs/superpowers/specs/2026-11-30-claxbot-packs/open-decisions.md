# ClaxBot packs: decisions for the owner

What is still open on the branch `claxbot-packs`, as of `a72ff388a`: the
qualifier records tagged `status:needs-decision` that the branch wrote,
with records that ask one question merged into one entry. Each entry
gives the question, what the code does today (with the file that does
it), a recommendation where one was given or the code makes one plain,
and the record IDs (prefixes; `qualifier threads <ID>` shows one).
Entries are ranked by what a wrong default would cost once people rely
on it: who acts and who pays first, then data and contracts, then
bounds.

The design, `../2026-11-30-claxbot-packs-design.md`, records what the
owner decided (section 9, "Settled"); the plans'
(`docs/superpowers/plans/2026-12-01-claxbot-packs-*.md`) "As built"
sections say where the code departs from them.

## Open

### Who acts and who pays

1. **Who may start a clax's agents.** Decided and built: see "Decided"
   below.
   - Records: 7ffdc0fc, 4cca6dae.

2. **`bot` for viewers other than the owner, and who pays for them.**
   - Today: `bot` is served to whoever answers for the clax (the owner;
     on a hosted Clax, its maker); anyone else is 403 `owner_only`
     (`crates/clax-server/src/routes/bot_pages.rs:163`). `pays: "author"`
     is accepted and refused at start, `author_pays_unavailable`
     (`bot_pages.rs:98`). A version that changes `bot.pays` waits for the
     capability's approval again.
   - Recommend: owner only until a consent kept per viewer and artifact
     exists; author-paid later, with a daily cap per clax and per viewer;
     a change of payer waits for approval again.
   - A viewer who meets an agent's start level starts it through the API
     or `agent_start` (be68a336 says what the page path still needs).
   - Records: 77765faa, db674588, fe2cdf1d, be68a336.

3. **`sample` on a hosted Clax.** May a page's `sample()` there spend
   credits, and whose? And may a person approve `sample` on a daemon with
   no sample provider?
   - Today: the Worker builds `Sampler::disabled()`
     (`crates/clax-worker/src/instance.rs:925`), so `use("sample")` is
     `null`; a daemon without a provider still shows the approval, and
     `sample`'s key is a setting apart from ClaxBot's stored key.
   - Records: 5e7a9e6e, 7372aca3.

### Writes, results and compute

4. **A library call whose write landed and which then runs out.** It
   settles `provider_error`, a failure, though its batch is in the
   store; only a call made again after an earlier attempt settles
   `unknown_outcome` for the same stop.
   - Today: `judge`, `crates/clax-pack-run/src/settle.rs:113-129`, as
     the reference's table (8.8) says.
   - Options: as built; `unknown_outcome` whenever the call's batch
     landed in this attempt.
   - Records: 0cf28011.

5. **Charging a library call that ends cancelled, unavailable or
   interrupted.** Its compute is not charged: the charge is written with
   the call's outer row, which such an ending does not write
   (`crates/clax-bot/src/library.rs`, `LibraryProvider`). A step's
   library calls share the script's CPU limit, so the step's library
   compute is bounded (`StepCompute`, `crates/clax-bot/src/surface.rs`).
   - Recommend: charge ended calls (the file's earlier recommendation);
     it needs the attempt's usage handed to the step's commit, as the run
     loop's own dropped attempts are.
   - Records: 1928c2b1, 75ba06e7 (its first half is decided: f4f5209f).

6. **A clax with a failing pack.** When the clax's current pack fails on
   this build (after an upgrade), may the clax take versions that leave
   that pack unchanged?
   - Today: yes; the failing pack alone binds into no new run
     (`crates/clax-server/src/pack_tests.rs` `Tests::check`; test
     `api_pack_tests::a_pack_failed_on_a_new_build_binds_nothing_and_the_clax_still_publishes`).
   - Options: as built; freeze the clax while the pack fails.
   - Recommend: as built.
   - Records: 71b10efd.

### Long-lived state

7. **The right to use a long-lived state, and deleting one.**
    - Today: option A, `clax-db` `write` at level `admin` on the clax,
      every state of it (`Store::check_kept_in`,
      `crates/clax-store/src/people.rs:2111`); list and delete refuse
      agents. A delete neither refuses nor waits for the runs on the
      state: their next read finds the parts gone, with no audit record.
      A page-started run may not name a state, `kept_not_for_pages`
      (`crates/clax-server/src/routes/bot_pages.rs:477`).
    - Options: A; B, a right type of its own (`clax-kept`), which changes
      the rights vocabulary and needs existing rights rows migrated.
    - Recommend: A; deletes as built, with an audit record; refuse page
      runs until the declaration names their states.
    - Records: 11eb38c7, b22c6dd0, 9f385080, 6ff00c92.

8. **A state's size.** Every open script step of a run on a state
    copies the whole state into the instance store
    (`bot_steps.kept_json`, `crates/clax-store/src/bot_runs.rs`), up to
    32 MiB; a snapshot at least the script's memory limit ends the run
    `kept_too_large` (`crates/clax-bot/src/kept.rs:185`).
    - Recommend: keep 32 MiB.
    - Records: 441c8466.

### Agents, variants and pages

9. **Variants.** Do private variants exist, and is a start without a
    pinned version refused?
    - Today: variants are shared documents under the clax's db rules; a
      person or a person's agent must give `version`
      (`version_required`, `crates/clax-server/src/routes/agent_runs.rs:271`),
      the owner (on hosted, the maker) and their agents may leave it out;
      a stale pin is `stale_version`. A narrowing variant is told of the
      skills for the operations it holds, where the reference gives it
      its base agent's listing.
    - Recommend: as built.
    - Records: 0274d4c2, 344c998c.

10. **The page's side of `bot`.**
    - A page handler's error with no declared code is settled
      `invalid_result`, through the hub's one judge (recommend: keep).
      e5b6a608.
    - `bot.start` of a variant finds its pack through the one pack the
      page registered, `invalid_argument` with none or several
      (recommend: `bot/runs` answers the run's pack). 2df614dc.
    - The pages' hub keeps its registrations in memory only. 8526d76f.
      With no bound in all, its memory grows with the people viewing
      pages (8 registrations each, decided below). See the record on
      `HubLimits::pages`.
    - A page's library keeps a run's limits on calls, arguments and
      results, and no CPU, memory or wait limit (recommend: say in 8.11
      that those limits are a run's only). 0b8be88b.
    - A page reads its pack's `data` once per page load; whether it reads
      it again before each batch is open (its first half is decided,
      8f3ba3b9). c72f6928, 8baf3a80.

11. **Runs and hosts.**
    - A host's `runs.max_run_credits`, `max_steps` and
      `max_run_minutes` above the instance's are taken as the lesser
      (recommend: lesser). c7918e55.
    - A delete below `clax:agents` is let through (recommend: yes).
      a60128e5.
    - Every run, thread runs included, writes its prompt's pieces at its
      first turn (recommend: every run). e6a3c0f9.
    - Live agent runs are capped at the hub's `runs_per_registration`
      (16, `crates/clax-bot/src/bot_surfaces.rs:1016`), not a per-clax
      setting (recommend: keep). 6b7f50d8.

### Sandboxes and builds

12. **Scripts too deep or too large to check.**
    - An inline page script `draft.check` parses has no byte limit of
      its own; one the system will not reserve stack for is
      `script_unchecked` (recommend: a byte limit). dcdae409.
    - A step's compute fits the Worker's alarm only while
      `script.cpu_ms` is at most about 27 s, and the setting has no upper
      bound. 74becbcc.
    - On the Worker a fixture near the 16 MiB file limit may not seed:
      one VFS transaction holds at most 16 MiB of pages. ba144e7d.
    - A build without a sandbox (Android, iOS, `native-sandbox` off)
      decides no case, so with "publish anyway" deleted it refuses every
      version whose pack has a library test `tests_inconclusive`, every
      time: it publishes packs with no library test only (recommend:
      refuse packs outright there, or check them statically). d837b08d.

### Evals

13. **Eval plans and judging.**
    - A start's `trials` replace each case's, `pass` becoming at most it;
      its `tiers` select among each case's (recommend: keep). d0029c2c.
    - A trial stopped `run_cap` is judged the agent's even when the cap
      was the instance's (recommend: record whose limit it was).
      8437d765.
    - `trials` has no bound of its own beyond the live runs a person may
      have and each run's `max_run_credits` (recommend: credits alone).
      22a52c22, 1eea82f3.
    - The eval lane, `eval_concurrency` 1 to 64 beside `concurrency`
      (recommend: keep). da0c16ca, a129bd8b.
    - A pack keeps its newest 32 evals not running, where the plan said
      20. 07af4907.

### Borrowed bounds

14. Each of these bounds borrows a figure Clax already holds for
    another quantity, or has none to borrow; each asks keep or change:
    skills (32) and agents (1,024) in a pack, 0f7ce862; path segments
    below a pack (64 bytes, 8 deep), f91316ba; the call journal's place
    layout (4 levels, 255 inner calls, 2^20 places), 5dd9b8bd; the stack
    charge's `MARGIN` 4 and `FLOOR` 1 MiB (`crates/clax-stack/src/lib.rs:68`,
    `:72`), 1da3d5d4; a library test's `ATTEMPTS` 2
    (`crates/clax-pack-run/src/case.rs:17`), 6d76e88b; a test refusal's
    `DETAIL_BYTES` 64 KiB and the newest `KEPT_UNCARRIED` 32 results
    (`crates/clax-server/src/pack_tests.rs:78`, `:86`), 52dded65,
    6e01c012; a push refusal record's 16 KiB of detail, e005831d; a
    long-lived state's part bounds (64 KiB, 64 levels), 87d417af;
    `runs.max_run_credits`'s ceiling (1,000,000), 8507721b; a run's skill
    listing (no byte limit), cc5da5c0; the suite's budget (derived from
    the publish's 120 s; no case count), ae26589a; the build key (no
    build identifier), 33a9b2c2; a publish's cases are not cancelled when
    its caller leaves, f9a6c6ca.

## Proposed closes

These records are open but no longer ask anything; closing each is the
owner's.

- ee1ef601: the names `state` and `kept` are the owner's (the design,
  section 9, "Settled").
- 04648f1b: the owner chose a byte budget for `sample`'s tools, built on
  the branch `sample-tool-bytes`, not merged here.
- 23e8e3e1: an agent's run holds the pack's page operations since step 8
  (reply 63bf75f3).
- 9617e39b: on the Worker a deep script no longer overflows the
  instance's stack: authors', models' and pages' JavaScript is parsed in
  `clax-checker`, a wasm module of its own whose instance is replaced
  after a trap (afe2944c0, reply 8d114159).
- 036eb5c9, f8ee0a26: Inspect's `TEXT_MAX` now borrows the largest file
  a version holds and `DOCS_PAGE` is gone (replies 2f44bfed, 6c7b2ec5,
  a6f714b07).

## Decided

The owner's decisions on this branch's questions, each built. All on
2026-12-02; the ID is the record carrying the decision.

- **No pack approval and no pack states:** a pack is part of the clax's
  source; a new run binds the current version's pack; a run keeps its
  hash until it ends (0062784c, 3bfbe995; 07aee21c7). Moot with it:
  approving an untested hash (f85a50c6), skill reads gated by an
  approval (d83f0805), which files an approval keeps (6fe6cd94), approval
  ticks and `thread_default` (e1999149).
- **A thread run holds every operation the pack's library defines**
  (21897867).
- **Only a hash that passed its tests on this build binds**, else 400
  `tests_failed` or 409 `tests_inconclusive` (809b61dd); **after an
  upgrade** nothing binds until the suite has passed on the new build
  (81731f38; `api_pack_tests::after_a_new_build_a_pack_binds_only_once_its_suite_passes_there`).
- **Publish anyway stays as built** (6044d832), since undone: see
  2026-12-03 below.
- **One library service per execution of a step's script**, its memory
  a cache; library compute held and charged per call (f4f5209f,
  23a7708e; 7254d0826).
- **Packs run on a hosted Clax**, the clax's maker in the owner's place
  (89f286ee, d0568fef, a58bb5ce;
  `api_pack_tests::a_hosted_daemon_tests_packs_and_a_new_run_binds_them`,
  `api_bot_pages::on_a_hosted_clax_the_page_s_maker_alone_uses_its_bot`,
  `api_pack_evals::on_a_hosted_clax_the_maker_alone_runs_a_pack_s_evals`,
  `api_site_packs::on_a_hosted_clax_the_maker_s_page_loads_its_packs`).
- **`draft.publish` declares `tests_failed` and `tests_inconclusive`**
  (e439166a).
- **Skills are named `<pack>/<skill>`** (6c8f5f28; 196a42758).
- **Deleting a clax stops every unended run of it** (d5595141;
  `api_claxbot_run::deleting_an_artifact_stops_its_runs_and_tells_their_driver`).
- **An eval runs the current version's pack**, `no_pack` when there is
  none (5971a225).
- **A page's batch is compared with the current version's pack's
  `data`** (8f3ba3b9).
- **The packs of one clax share one realm**, as one author's code
  (3bfbe995).
- **Who may start a clax's agents** (2026-12-02 and 2026-12-03): the
  app's own permission, apart from the Clax shell's comment threads.
  Each agent file declares the lowest level that may start it, `start`,
  in the db rules' levels (`public`, `view`, `interact`, `admin`,
  `owner`), left out `owner`: whoever answers for the clax and their
  agents. A variant may raise it, never lower it (`agent_widens`). One
  rule, `crate::bot::may_start` (`crates/clax-server/src/bot.rs`),
  replaces `may_send_at` for every start: anyone not answering for the
  clax meets a level at the level their run writes the clax's documents
  at (on a hosted Clax capped by the clax's share); below it 403
  `not_permitted`. The agent-run routes need `clax-artifacts` `read`. The
  page's `bot` still serves whoever answers for the clax alone (entry 4,
  be68a336) (4cca6dae;
  `api_agent_runs::each_start_level_admits_exactly_the_callers_at_that_level_or_above`,
  `api_agent_runs::on_a_hosted_clax_a_share_caps_the_level_a_member_starts_at`).

On 2026-12-03:

- **Test compute is metered** ("Everything is metered"): a pack's
  cases' compute is charged on `tests.compute.<pack>` to the publisher
  (an agent's person; a ClaxBot run's `draft.publish`, the run on its
  step), and for Clax's own versions and a new build's background suite
  to whoever answers for the clax; a payer out of credits is refused
  `credits_exhausted` before any case runs; `clax pack test` charges no
  one (3242d049;
  `api_pack_tests::a_publish_s_suite_is_charged_to_its_publisher_once`,
  `api_pack_tests::a_publisher_who_cannot_pay_is_refused_before_any_case_runs`).
- **Each person gets a share of a hosted Clax's shared pools:** of the
  Worker's 10 isolates in flight, `per_person_concurrency` times the
  largest room (3: a script, its library service and a publish's case),
  a script that may publish reserving a third slot for its cases; of
  the pages' hub, 8 registrations a person across their artifacts, with
  no bound in all (f9dee440, 8d3f026b, 9a934cd5, 3b20b95c).
- **"Publish anyway" is deleted:** an undecided suite refuses the
  publish (`tests_inconclusive`); the accept route, the shell's offer,
  the acceptances and their carry are gone (1588f0c3, ea9eea33;
  `api_pack_tests::an_undecided_suite_refuses_the_publish_and_nothing_accepts_it`).
- **Whoever starts an agent is told who last wrote its words**
  (`words_by`, a ClaxBot run's version told apart by `versions.bot_run`),
  in the packs read, a start's answer and Inspect; the start is not held
  (`api_agent_runs::whoever_starts_an_agent_is_told_who_last_wrote_its_words`).

## Older questions on files this branch changed

About a hundred more `status:needs-decision` threads sit on files this
branch changed, all opened before it (on the hub, the run loop, the
bundle budgets, licences and the like). None is about packs, and the
branch does not change their answer; `qualifier threads --status
needs-decision <path>` lists them.
