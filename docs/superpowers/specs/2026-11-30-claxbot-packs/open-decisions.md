# ClaxBot packs: decisions for the owner

Every open qualifier record tagged `status:needs-decision` that this
branch (`claxbot-packs`) wrote or answered, as of `cd32230c3`, with
records that ask one question merged into one entry. Each entry gives
the question, what the code does today, the options, a recommended
answer, and the record IDs (prefixes; `qualifier threads <ID>` shows
one). Answer each with the word in bold.

Entries are ranked by what a wrong default would cost: first those that
change a contract, a bill or who may act once people rely on them, then
those a later change can fix in code, then bounds and copy. Within a
tier they are grouped by topic.

The design, `../2026-11-30-claxbot-packs-design.md`, holds the decisions
already taken (section 9, "Settled"); the plans'
(`docs/superpowers/plans/2026-12-01-claxbot-packs-*.md`) "As built"
sections say where the code departs from them.

## Tier 1: decide before the branch merges

### Who may act, and where

1. **Hosted Clax and packs.** Does a hosted Clax refuse every version
   whose `clax.json` lists packs?
   - Decided by the owner, Alex, on 2026-12-02: no. A hosted Clax
     (clax.dev) is the primary target for packs, and on it the page's
     maker stands where the owner stands on a person's own Clax.
   - Built for a native daemon in hosted mode: it installs the version
     check with the packs' tests (`crates/clax-server/src/packs.rs`
     `install`), binds packs into runs and serves the skills provider
     (`crates/clax-server/src/bot.rs`), and mounts agent runs and evals
     (`crates/clax-server/src/router.rs`); the outside-host protocol stays
     a local daemon's. The page's `bot` capability, its page calls, a
     variant started without its version and evals are its maker's
     (`clax_http::agent::administers`; `crate::bot::pages::answers_for`).
     Tests: `api_pack_tests::a_hosted_daemon_tests_packs_and_their_maker_approves_them`,
     `api_bot_pages::on_a_hosted_clax_the_page_s_maker_alone_uses_its_bot`,
     `api_agent_runs::on_a_hosted_clax_the_maker_may_omit_a_variant_s_version_and_runs_stay_their_starter_s`,
     `api_pack_evals::on_a_hosted_clax_the_maker_alone_runs_a_pack_s_evals`,
     `api_site_packs::on_a_hosted_clax_the_maker_s_page_loads_its_packs`.
   - The hosted Worker checks, tests and records packs and serves their
     libraries to the page, and runs evals; binding them into thread runs,
     the page's `bot` capability and agent runs there are the Worker steps
     in progress.
   - Records: b3aa6f29, 83c0f26a, f767f0d3.

2. **Who may start a clax's agents.** May anyone who may send the
   clax's threads to ClaxBot start its agents, acting and paying as
   themselves, or only the owner and the owner's agents?
   - Today: whoever `people::may_send_at` admits (the owner, a connected
     person, their agents), the run acting for its starter under the
     clax's db rules and paid as their thread run
     (`crates/clax-server/src/routes/agent_runs.rs`). A run is its
     person's and an admin's alone to read.
   - Options: keep; owner and owner's agents only.
   - Recommend: **keep**: it is the thread-send right, no new one.
   - Records: 7ffdc0fc.

3. **Long-lived state's grant.** Which right lets a run start on, and
   use, a clax's long-lived state?
   - Today: option A, `clax-db` `write` at level `admin` on the clax,
     every state of it (`Store::check_kept_in`,
     `crates/clax-store/src/people.rs`); list and delete refuse agents.
   - Options: A; B, a right type of its own, `clax-kept`, which changes
     the rights vocabulary and needs existing rights rows migrated.
   - Recommend: **A**.
   - Records: 11eb38c7, b22c6dd0.

4. **A page-started run and long-lived state.** May a run a page starts
   (`bot.start`) name a long-lived state?
   - Today: no, `kept_not_for_pages`
     (`crates/clax-server/src/routes/bot_pages.rs`).
   - Options: refuse; states listed in the declaration
     (`capabilities.bot.kept`) and shown at approval; states of
     page-started runs only; any state on the owner's right.
   - Recommend: **refuse**, until the declaration names them.
   - Records: 6ff00c92.

5. **Variants.** Do private variants exist, and is a start without a
   pinned version refused?
   - Today: variants are shared documents under the clax's db rules; a
     person or a person's agent must give `version`
     (`version_required`), the owner and the owner's agents may leave it
     out; a stale pin is `stale_version`.
   - Options: as built; private variants under a per-viewer path; refuse
     every start with no version, the owner's included.
   - Recommend: **as built**.
   - Records: 0274d4c2.

### Writes and money

6. **A ClaxBot `db.*` write that landed and whose journal step failed.**
   Is it answered as abandoned (the step made again answers from the
   store), as `kept.commit` and library writes now are?
   - Today: the write's second guard or a store error after the write
     answers the script that the write failed though it stands; a script
     that retries writes twice under a new operation ID
     (`crates/clax-server/src/bot.rs`, the `db.*` plan:
     `app_write_begin`, the write, `journal_app_write` with the guard
     again). This is a defect more than a choice.
   - Options: abandon, as `kept`; leave.
   - Recommend: **abandon**.
   - Records: 3375b75d.

7. **Library compute in one step.** Is the CPU of all of a step's
   library calls bounded together, and is a call that ends cancelled,
   unavailable or interrupted charged?
   - Today: each call is bounded by the run's script CPU setting (2 s);
     a script may make its call limit (200) of them, each a tree of up to
     `PLACE_LEVELS` sandboxes, all charged on the pack's
     `library.compute.<pack>` line; the run's credit limit is checked
     between steps only. A call that ends so is not charged.
   - Options: bound the step's library CPU together (the script's CPU,
     or the run's credits left, checked before each call); accept the
     worst case. Separately: charge ended calls or not.
   - Recommend: **bound**, and charge ended calls.
   - Records: 75ba06e7 (with 1928c2b1).

8. **A clax frozen by a failing pack.** When a clax's current pack is
   decided failed on this build (after a Clax upgrade, say), may it take
   a version that leaves that pack unchanged?
   - Today: yes. A pack the clax's current version (for a fork, its
     source's) carries at the same hash is not judged again at a publish;
     failed on this build, it alone binds into no new run: new runs leave it
     out, and a start of its agents or a page's registration for it is
     refused `tests_failed` (`crates/clax-server/src/pack_tests.rs`
     `Tests::check`).
   - Options: as built; freeze the clax (refuse every version while the
     pack fails, as before).
   - Recommend: **yes**, as built.
   - Records: 71b10efd (the freeze alternative); 9b271be1 is closed.

9. **Approving an untested hash.** May a hash published with its
   undecided tests accepted be approved and come into force?
   - Decided by the owner, Alex, on 2026-12-02: moot: a pack is part of the clax's source, no different from its page's
     files: it needs no approval and has no states (the Pack API
     reference, 9.1).
     The rule below stands as the rule for binding: a new run binds the
     pack of the clax's current version only once its cases passed on this
     build (`clax_core::packs::Bindable`: 400 `tests_failed`, or 409
     `tests_inconclusive` while its suite runs in the background). "Publish
     anyway" still publishes the version; the hash binds once its tests
     pass. The approval route and its tests below are gone.
   - Decided earlier by the owner, Alex, on 2026-12-02: no. "A pack should never
     run that fails its tests": only a pack hash that has passed its tests
     on this build may be approved, come into force, or be bound into a
     run or a page.
   - Built: the approval route refuses a hash whose tests failed on this
     build 400 `tests_failed`, and one whose tests have not passed here
     (none run yet, or undecided, accepted or not) 409
     `tests_inconclusive`, starting its tests in the background so the same
     approval passes once they pass
     (`crates/clax-server/src/routes/pack_approvals.rs` `approvable`, over
     `Store::pack_bindable`); the approval read's `tests.refused` says
     which. "Publish anyway" still publishes the version (its page, its
     other packs); the hash waits until its tests pass.
     Tests: `api_pack_tests::a_hash_published_anyway_is_approved_only_once_its_tests_pass`,
     `api_pack_tests::a_hash_whose_tests_failed_here_is_not_approved`.
   - Records: 7714a16c.

10. **After an upgrade.** May the first run on a new Clax build call a
    library whose tests have not yet run on that build?
    - Decided by the owner, Alex, on 2026-12-02: no. Nothing binds until
      the hash's suite has passed on the new build.
    - Built: `Tests::bindable` answers `Bindable::Undecided` for a hash
      with no result (or an undecided one) on this build and starts its
      suite in the background (`decide_later`, once per hash and build at a
      time). Meanwhile a thread run leaves the pack out
      (`packs_left_out` `tests_inconclusive`), and a start of its agents
      or a page's registration for it is refused 409 `tests_inconclusive`,
      the same request passing once the suite passes; a failing suite
      keeps it out (`tests_failed`, 400).
      Tests: `api_pack_tests::after_a_new_build_a_pack_binds_only_once_its_suite_passes_there`,
      `api_pack_tests::on_a_new_build_a_pack_in_force_is_decided_once_and_left_out_when_it_fails`,
      `api_pack_tests::an_agent_s_start_follows_its_pack_s_tests_on_this_build`,
      `api_claxbot_packs::after_a_new_build_a_run_leaves_a_pack_out_until_its_tests_pass_there`,
      `api_bot_pages::after_a_new_build_a_page_registers_only_once_the_pack_s_tests_pass_there`.
    - Records: 8dfb08e3.

### The contract a script and a page see

11. **`draft.publish`'s test refusals.** Are `tests_failed` and
    `tests_inconclusive` declared codes of `draft.publish`?
    - Today: they come as `invalid`, the code first in the text
      (`crates/clax-bot/src/host.rs`).
    - Options: as built; declare them (`clax.d.ts` and the prompt
      goldens).
    - Recommend: **declare**: a script decides by code, and changing it
      later changes scripts' behaviour.
    - Decided (Alex, 2026-12-02): **declare**. Built: `draft.publish`
      declares `@throws tests_failed @throws tests_inconclusive` and
      answers a test refusal with its code (`host::host_error`);
      `invalid_pack` and `packs_unavailable` stay `invalid`.
    - Records: bfc5d2a1.

12. **Skill names.** Is a skill named bare (`wip-limits`) or
    `<pack>/<skill>`?
    - Today: bare; a name two bound packs share is listed for neither
      (`crates/clax-bot/src/skills.rs`).
    - Options: bare; qualified, which never collides.
    - Recommend: **qualified**: it reads as an agent's name does, and a
      later change breaks every script and pack that reads a skill.
    - Decided (Alex, 2026-12-02): **qualified**. Built: a skill is
      `<pack>/<skill>` in the run's listing, the prompt and
      `clax.skills.read`'s answer; a bare name is `not_found`, naming the
      qualified one; the collision rule is gone (`crates/clax-bot/src/skills.rs`).
    - Records: 015d3e79.

13. **"Serving".** Does `serving` mean an older approved hash that an
    unended run still pins?
    - Decided by the owner, Alex, on 2026-12-02: there are no pack states, `serving` among them. A run pins the
      pack hash it started with and keeps using it until it ends; a call
      of a pinned run asks only whether a version of the clax carried the
      hash (`pack_callable_in`, `crates/clax-store/src/pack_runs.rs`). The
      Inspect page counts the unended runs on each older hash
      (`Store::pinned_packs`, read by `GET /api/artifacts/<id>/packs`).
    - Today: every approved hash not withdrawn and not in force is
      `serving`, and its calls are allowed, whether or not a run pins it
      (`crates/clax-store/src/pack_approvals.rs`).
    - Options: as built; only a hash an unended run pins (and refuse a
      call from a run that does not pin it).
    - Recommend: **pinned**.
    - Records: b06c6c56.

14. **A deleted clax's runs.** Does deleting a clax cancel its unended
    runs?
    - Before: no, but for evals; its approvals went, so a pinned run's next
      pack call was `forbidden`, but queued runs may still spend model
      turns (`crates/clax-store/src/artifacts.rs`). The runs of the
      clax's evals are asked to stop in the delete's transaction
      (`pack_evals::stop_runs_of_artifact_in`).
    - Options: cancel in the delete's transaction (every artifact's
      runs); keep.
    - Recommend: **cancel**.
    - Decided (Alex, 2026-12-02): **cancel**. Built: the delete's
      transaction asks every unended ClaxBot run of the artifact to stop,
      its evals' trials among them (`Store::stop_runs_of_artifact_in`,
      `crates/clax-store/src/bot_runs.rs`), and the delete route tells
      their drivers.
    - Records: 9fd18d43.

## Tier 2: decide before the feature reaches more people

### Sandboxes and builds

15. **Deep scripts on the hosted Worker.** What happens to a script
    nested deep enough to overflow oxc's stack in the Worker's wasm
    instance?
    - Today: the trap fails the request or the run's alarm and resets
      the instance; a step that traps traps again on each attempt.
    - Options: catch the trap and end the script; check the syntax with
      V8 on the Worker; a parser with its own bound on recursion.
    - Recommend: **V8** (check the body with the engine that runs it).
    - Records: 9617e39b.

16. **Inline page scripts' size.** Is an inline page script that
    `draft.check` parses held to a byte limit of its own?
    - Today: no limit but a page file's 16 MiB; one parse may commit
      about 15 GiB of stack, one at a time; one the system will not
      reserve is reported `script_unchecked`.
    - Options: a byte limit (the most a model writes in a turn); check
      lazily at publish; accept.
    - Recommend: **limit**.
    - Records: dcdae409.

17. **Builds without a sandbox** (Android, iOS, `native-sandbox` off).
    How do they treat a version whose pack has a case?
    - Today: every case is undecided, so the version is refused
      `tests_inconclusive` until the person accepts the hash on that
      build.
    - Options: as built; static checks only; refuse packs, as a hosted
      Clax does.
    - Recommend: **refuse**, as hosted: such a build runs no library.
    - Records: d837b08d.

### The `bot` capability and pages

18. **Viewers.** Is `bot` served to viewers other than the owner, and
    with what consent?
    - Today: the owner alone (`owner_only` for anyone else).
    - Options: owner only until a consent kept per viewer and artifact
      exists; serve people with a person row now.
    - Recommend: **owner** only, for now.
    - Records: 77765faa.

19. **Who pays.** Is an author-paid page run built, and under what
    meter?
    - Today: `pays: "author"` is accepted and refused at start,
      `author_pays_unavailable`.
    - Options: build a daily cap per clax and per viewer first; drop
      author-paid.
    - Recommend: **later**, with the meter.
    - Records: db674588.

20. **A change of payer.** Does a version that changes `bot.pays` wait
    for approval again?
    - Today: yes.
    - Recommend: **yes**.
    - Records: fe2cdf1d.

21. **A page's undeclared error.** Is a page handler's error with no
    declared code settled `invalid_result` (as a host's is) or
    `provider_error`?
    - Today: `invalid_result`, through the hub's one judge.
    - Recommend: **invalid_result**.
    - Records: e5b6a608.

22. **Starting a variant from a page.** How does `bot.start` of a
    variant find its pack?
    - Today: through the one pack the page has registered;
      `invalid_argument` with none or several.
    - Options: `bot/runs` takes no registration for a variant and answers
      the run's pack; an option naming the pack.
    - Recommend: **answer** the pack.
    - Records: 2df614dc.

23. **The pages' hub's size.** How many page registrations may the hub
    hold?
    - Today: 32 in all, 8 an owner, the hosts' figures.
    - Options: keep; 256 (the plan's); a setting.
    - Recommend: **keep**, until viewers other than the owner are
      served.
    - Records: 9a934cd5.

24. **Page registrations after a restart.** Are they stored?
    - Today: in the hub's memory only; calls are moved to the viewer's
      next registration.
    - Options: an `artifact_id` column (a migration); memory only.
    - Recommend: **memory** only, until viewers.
    - Records: 8526d76f.

25. **A page's library limits.** Does the page run a library under CPU,
    memory, log and wait limits?
    - Today: call, argument and result limits only; a library awaiting a
      page global that never settles hangs its call.
    - Options: a dedicated Worker with a time limit; say in 8.11 that
      those limits are a run's only.
    - Recommend: **say** so (the page's own code is unbounded anyway).
    - Records: 0b8be88b.

26. **A page's `pack_data_changed`.** Which `data` is a page's batch
    compared with, and is it read again before each batch?
    - Today: the store's 9.4 rule against the hash in force, read once
      per page load.
    - Options: as built; the current version's `data`; read again before
      each batch (one request more a write).
    - Recommend: **as built**.
    - Decided by the owner, Alex, on 2026-12-02: in part: the batch is compared with the `data` of the pack in
      the clax's current version (there is no hash in force), as a run's
      write is (the Pack API reference, 8.11 and 9.4). Whether the page
      reads it again before each batch, rather than once per page load,
      stays open.
    - Records: c72f6928 (reopens 7508ff92), 8baf3a80.

### Tests in the publish

27. **Acceptances.** Does an acceptance of undecided tests follow the
    hash to every clax of the person?
    - Today: per artifact, carried to a fork and between an app and its
      drafts; a new clax refused `tests_inconclusive` cannot accept.
    - Options: as built; per person, hash and build.
    - Recommend: **as built**.
    - Decided by the owner, Alex, on 2026-12-02: "publish anyway" stays as built
      (`PUT /api/artifacts/<id>/pack-tests/<hash>`, per artifact, carried
      to a fork and between an app and its drafts). An accepted hash is
      published and binds into no run until its tests pass on this build;
      there is no approval for it to wait on.
    - Records: ea9eea33.

28. **Approval keeps `cases/`?**
    - Decided by the owner, Alex, on 2026-12-02: moot: there is no approval. At publish the store records, per
      version and pack, what binding needs, the pack's file texts by hash
      among it, `cases/` left out (`crates/clax-store/src/pack_runs.rs`).
    - Before: an approval kept every file of the hash but `cases/`.
    - Options: leave out; keep, with a count limit.
    - Recommend: **leave** out.
    - Records: 62d48f5d.

### Long-lived state

29. **Deleting a state runs are on.** Does a delete refuse or wait for
    live runs?
    - Today: neither: their next read finds the parts gone; no audit
      record.
    - Options: as built; refuse while bound (racy); stop the runs first.
    - Recommend: **as built**, with an audit record.
    - Records: 9f385080.

30. **A state's size.** Keep 32 MiB (`MAX_UNLIMITED_QUERY_BYTES`) when
    every script step copies the whole state into the instance store?
    - Today: 32 MiB; a snapshot at least the script's memory limit ends
      the run `kept_too_large`.
    - Options: keep; a smaller limit of its own.
    - Recommend: **keep**.
    - Records: 441c8466.

### Agent runs and hosts

31. **A host's run limits above the instance's.** Are they taken as the
    lesser, or refused at start?
    - Today: the lesser, for credits, steps and minutes alike.
    - Options: lesser; refuse all three; refuse credits only.
    - Recommend: **lesser**.
    - Records: c7918e55 (reopens 4b052522).

32. **Deletes below `clax:agents`.** Is a delete of a document below
    `clax:agents` let through?
    - Today: yes; every delete passes, so a document written there before
      writes were checked can be removed.
    - Recommend: **yes**.
    - Records: a60128e5 (reopens 1e7e0b8b).

33. **Prompt pieces of thread runs.** Do thread runs record the pieces
    their prompt was made of?
    - Today: every run writes them at its first turn, outside the step's
      commit.
    - Options: every run; agent runs only.
    - Recommend: **every** run.
    - Records: e6a3c0f9.

## Tier 3: bounds and copy, which a later change fixes in code

34. **Live agent runs per person and clax.** Keep the hub's
    `runs_per_registration` (16), or a setting of its own?
    Recommend: **keep**. Records: 6b7f50d8.
35. **The suite's budget and a pack's case count.** The budget is
    derived (104 s of the 120 s publish); no case count. Smaller budget
    or a count? Recommend: **neither**. Records: ae26589a.
36. **A test refusal's detail bound.** Keep `DETAIL_BYTES` (64 KiB), now
    a constant of its own (the approval view and its `CHANGE_BYTES` are
    gone)? No existing bound governs it. Recommend:
    **keep**. Records: 52dded65.
37. **Retention of unreferenced test results.** Keep the newest
    `KEPT_UNCARRIED` (32), now a constant of its own? Recommend:
    **keep**. Records: 6e01c012.
38. **The build key.** Add a build identifier (retests every pack on
    every build)? Recommend: **no**. Records: 33a9b2c2.
39. **Cancel a publish's cases when its caller leaves?** Needs a cancel
    through the store's jobs. Recommend: **later**. Records: f9a6c6ca.
40. **Skill reads and the approval gate.** Keep `forbidden` for a
    skill read once the approval is withdrawn? Recommend: **keep**.
    Decided by the owner, Alex, on 2026-12-02: moot: there is no approval to withdraw. A skill
    read is `forbidden` only once the run's person no longer reaches the
    clax (the Pack API reference, 4.4). Records: dd81389c.
41. **A run's skill listing.** A byte limit of its own (about 57 KiB at
    most today)? Recommend: **none**. Records: cc5da5c0.
42. **Approval ticks after a change.** Start from the last approval's
    ticks, or `thread_default`? Recommend: **last** ticks.
    Decided by the owner, Alex, on 2026-12-02: moot: there are no ticks and no
    `thread_default`. A thread run holds every operation the pack's library
    defines; a pack's own agents hold what their `allow` names. Records:
    2633ac36, 5c7b4ec0.
43. **Eval trials.** A `Settings` bound on `trials`, or credits alone?
    Today a start whose runs pass the live runs a person may have (the
    hub's `runs_per_registration`, 16) is refused `too_many_runs` before
    anything is made, a dry run too, and each run is held to its
    `max_run_credits`. Recommend: **credits**. Records: 22a52c22,
    1eea82f3.
44. **The eval lane.** Keep `eval_concurrency` at 1 to 64, outside
    `concurrency`? Recommend: **keep**. Records: da0c16ca, a129bd8b.

The pack limits section 1.5 of the reference lists now borrow the bound
Clax already holds the same quantity to (`crates/clax-pack/src/settings.rs`;
a chain of dependencies deeper than `PLACE_LEVELS` is refused at publish,
`dependency_too_deep`). What has no bound to borrow is named and asks:

45. **Skills (32) and agents (1,024) in a pack.** Keep, make them
    instance settings, or bound them by the prompt's size? Records:
    0f7ce862.
46. **Path segments below a pack.** 64 bytes (a pack name's) and 8 deep:
    keep, drop for the version's path rules alone, or the document
    grammar's 200 bytes and 16 segments? Records: f91316ba.
47. **The call journal's place layout.** 4 levels of dependencies, 255
    inner calls a library call, 2^20 outer places: keep the split?
    Records: 5dd9b8bd.
48. **The stack charge's margin and floor.** `MARGIN` 4 and `FLOOR` 1 MiB
    in `clax-stack`: keep, or derive from a kept measurement? Records:
    1da3d5d4 (with dcdae409).
49. **A library test's attempts.** `ATTEMPTS` 2, as the reference says:
    keep? Records: 6d76e88b.
50. **A push refusal record's detail.** Keep its 16 KiB cut, or keep the
    detail whole (already bounded upstream)? Records: e005831d.
51. **Long-lived state's part bounds.** 64 KiB and 64 levels, or the
    document bounds (256 KiB, 32)? Records: 87d417af.
52. **An owner's page registrations** (8, borrowed from one host name's).
    Records: 3b20b95c.
53. **`runs.max_run_credits`'s ceiling** (1,000,000, borrowed from steps).
    Records: 8507721b.

Running evals:

54. **Evaluate a hash before approving it?** Today an eval runs only the
    pack's hash in force (409 `not_in_force` otherwise). Options: in
    force only; any approved hash; an unapproved one on the owner's own
    Clax. Recommend: **in force only** for 1.1.
    Decided by the owner, Alex, on 2026-12-02: there is no approval to evaluate
    before. An eval runs the pack of the clax's current version, binding it
    as any new run does (only once its cases passed on this build); 409
    `no_pack` ("this clax's current version has no pack `x`") when there is
    none, and 409 `pack_changed` when its hash changed while the eval
    started. Records: 259406c7.
55. **A start's `trials` and `tiers`.** Today a start's `trials`
    replaces each case's, `pass` becoming at most it; its `tiers`
    select among each case's, never add one. Options: keep; scale
    `pass`; refuse `trials` below `pass`. Recommend: **keep**. Records:
    d0029c2c.
56. **A trial stopped at its run caps.** Today `run_cap` is read as the
    agent's end (unfinished), even when the instance's cap was the one
    reached. Options: keep; record whose limit it was in the stop; read
    `run_cap` as inconclusive when the agent pinned no limit. Recommend:
    **record whose limit**. Records: 8437d765.
57. **Evals kept per pack** (16 beside those running, borrowed from the
    daemon's cache of checked packs, `HubLimits::definitions`; the plan
    said 20). Records: 07af4907.

## Answered elsewhere: proposed closes

These records are open but no longer ask anything; closing each is the
owner's.

- ee1ef601: the names `state` and `kept` are the owner's (the design,
  section 9, "Settled").
- 04648f1b: the owner chose a byte budget for `sample`'s tools (the
  design, "Related, outside this design").
- 23e8e3e1: an agent's run holds the pack's page operations since step 8
  (reply 63bf75f3).
- f24fb033 (not tagged for decision): a library call is charged on its
  pack's own line since af4a59d11.

## Older questions on files this branch changed

103 more `status:needs-decision` threads sit on files this branch
changed, all opened before it (on the hub, the run loop, the bundle
budgets, licences and the like). None is about packs, and the branch
does not change their answer; `qualifier threads --status
needs-decision <path>` lists them.
