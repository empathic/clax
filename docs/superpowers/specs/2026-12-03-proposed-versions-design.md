# Proposed versions: candidates and their checks

A version of a clax that carries packs is published only when its packs'
cases pass (the Pack API reference, 9.2). Today the publish holds the
request, the artifact's content lock and, inside a ClaxBot script, the
script's own isolate while the cases run, and a refused attempt leaves no
record. This design makes the attempt a thing of its own, a **candidate**,
checked in the open and kept: "realtime CI" for a clax.

## 1. What exists, and what forces the shape

**Versions are rows; bytes sit behind `ContentStore`.** A version is a
`versions` row naming its files with their hashes; a `ContentStore` keeps
only the bytes (`crates/clax-core/src/content/mod.rs:1-15`). Natively that
store is the home's filesystem (`fs::FsContent`), which has no git and
takes no pushes (`content/mod.rs:88-89`). On the hosted Worker it is
`clax-content-git`'s `GitContent`: artifact `<id>` is repository `a-<id>`,
version `n` is a commit on `main` tagged `v<n>` whose first parent is its
predecessor's commit (`crates/clax-content-git/src/lib.rs:7-27`), every
ref change is one compare-and-swap update (`lib.rs:37-70`), and a push to
`main` leaves commits above the newest version that the store adopts as
versions under the content lock, before every new version
(`lib.rs:71-90`; `crates/clax-store/src/pushes.rs:1-64`;
`crates/clax-store/src/artifacts.rs:1909-1929`). Git is therefore a byte
backend of the Worker, not the record: reads go through rows first, and a
commit no row names is never served.

**This design assumes git-backed content on every target.** The native
daemon is moving to `GitContent` over an on-disk `RepoHost` (separate
work), so there is one representation: one repository per artifact,
versions as tagged commits on `main`. Candidates are designed on it only.

**A candidate is a row, and a branch kept beside the artifact's
assets.** The candidate is a `candidates` row, exactly as a version is a
`versions` row (reads go through it), and its files are a **branch**: the
files it puts, kept by Clax under keys no asset row names, and the paths it
carries from its base version (`clax_core::content::branch`). A branch is
never in the artifact's git repository. On a hosted Clax that repository
is served over git to everyone holding one of its tokens (Cloudflare
Artifacts serves its own remotes, and Clax does not control what they
advertise or let a client fetch), and they may not all see a candidate's
proposer's work: a ref or an object there would be fetchable by any of
them. So a candidate's files are reached only through Clax's candidate
routes, which withhold them as a version's are (§12), and no git client
can list, fetch or write them. Accepting a candidate writes the next
version from its files, read from the branch and checked against the
sizes and hashes its row recorded at proposal (any other file refuses it
`candidate_changed`), as any publish writes one (one
compare-and-swap of `main` in git, which is the conflict rule); refusing it
writes nothing; pruning it drops the branch.

`ContentStore` gains the smallest operations that say this, one
implementation for every store over its asset methods:

| Operation | Kept |
|---|---|
| `write_branch(id, branch, base n, write)` | each put file as an asset `candidate-<branch>-<i>.bin`, then the record `candidate-<branch>.json` (base, carried paths, put paths); create-only |
| `read_branch_file(id, branch, path)` | a put file's asset, or a carried path read from version `base` |
| `drop_branch(id, branch)` | the record, then the put files |

The publish path never asks which store it has.

**The check is two parts already.** `PackCheck` runs the static Pack API
check (`crates/clax-server/src/packs.rs:171-197`, cached by file hashes)
and then `Tests::check` (`crates/clax-server/src/pack_tests.rs:600-700`),
which answers from kept results (`pack_test_results`, keyed by pack hash,
Pack API version and build) and runs only the packs that have none. A
candidate is needed only for that second part, and only when it would run
something.

## 2. The model

A **candidate** is a proposed version: the artifact, its base version, its
files (stored, immutable), the publish's declared fields (title, label,
note, capabilities, addresses, …), who proposed it and through what (a
session, a person, a ClaxBot run's call), and who pays.

| Candidate state | Entered when | Leaves to |
|---|---|---|
| `checking` | proposed (one transaction: row, files' record, `version.propose`, the static check's `check.result`, each due pack's `check.start`) | `published` or `refused` |
| `published` | every check passed and the base was still current: the version's own transaction marks it, names the version, and records `version.publish` with `candidate` | (final) |
| `refused` | a check failed or could not be decided (`tests_failed`, `tests_inconclusive`), the payer could not be charged, the base is no longer current (`conflict`), or the candidate's checks were cut short past their budget | (final) |

A **check** is one named piece of a candidate's CI, or of the current
version's re-test on a new build:

| Check | Name | Decided by |
|---|---|---|
| the static Pack API check | `packs` | at proposal, under the content lock (fast, cached); a refusal refuses the publish at once, with no candidate, as today |
| a pack's cases | `cases:<pack>` | the checker, which runs them as `Tests` does today and keeps the result in `pack_test_results` |

| Check state | Meaning |
|---|---|
| `running` | started, no result yet |
| `passed`, `failed`, `inconclusive` | as the pack's kept result says (`TestStatus`) |
| `skipped` | a carried pack's re-run that whoever answers for the clax cannot pay for: not run, refusing nothing (`pack_tests.rs`'s rule) |

A check belongs to a candidate (`candidate_id`) or to a version
(`artifact_id`, `version_n`: "checking on this build"). It records the
pack, its hash, the build, `passed`/`total`, the failing cases' names and
codes, the compute charged and the person (and run) charged.

**When there is nothing to check, there is no candidate.** A version that
lists no pack, or whose packs all have a decided result on this build
(kept `passed`; a kept `failed` refuses at once from its kept report, as
today), publishes in one step exactly as today: no row, no extra events,
no change to any golden or client. A version whose only due packs are
carried at the same hash (re-runs that never refuse) also publishes at
once, and those re-runs start as checks on the new version. Only a
version with a new or changed pack whose cases must run becomes a
candidate. (Recorded: one path for every publish, §13.)

**Only a passing candidate becomes a version.** Numbers stay gapless and
are given at acceptance; the current version keeps serving meanwhile.

**Two candidates on one clax.** Each is based on the version that was
current when it was proposed; the first to pass becomes the next version;
one whose base is no longer current at acceptance is refused `conflict`
with `current` (the existing 409 and `if_version` rule). A publish with
nothing to check on the same base publishes at once and so wins.

## 3. Storage (migration 77)

This branch's migrations 72-76 are unmerged, so this is 77, edited in
place until it lands; a dev home migrated by an earlier build of the
branch is reset (`rm -rf ~/.clax-dev-<worktree>` and `just dev`), not
upgraded.

```sql
CREATE TABLE candidates (
  id TEXT PRIMARY KEY,                 -- ULID
  artifact_id TEXT NOT NULL REFERENCES artifacts(id) ON DELETE CASCADE,
  base INTEGER NOT NULL,               -- the version it is based on
  state TEXT NOT NULL CHECK (state IN ('checking','published','refused')),
  version_n INTEGER,                   -- set when published
  reason TEXT,                         -- set when refused: a refusal code
  detail_json TEXT,                    -- the refusal's detail (packs: …), ≤ DETAIL_BYTES
  publish_json TEXT NOT NULL,          -- the publish's declared fields, no file bytes
  files_json TEXT NOT NULL,            -- every file of the candidate: {path: FileMeta}
  carried_json TEXT NOT NULL,          -- the paths carried unchanged from the base
  content_sha256 TEXT NOT NULL,
  person TEXT,                         -- who proposed (person key)
  session_id TEXT, bot_run TEXT, bot_step INTEGER, call_place_json TEXT,
  payer TEXT, payer_run TEXT, payer_step INTEGER,
  via TEXT NOT NULL,
  commit_id TEXT,                      -- reserved for a pushed commit proposed; not built, always NULL
  created_at TEXT NOT NULL, settled_at TEXT, files_dropped_at TEXT,
  seq INTEGER NOT NULL,                -- proposal order; listing and pruning follow it
  CHECK ((state = 'checking') = (settled_at IS NULL)),
  CHECK ((state = 'published') = (version_n IS NOT NULL)),
  CHECK ((state = 'refused') = (reason IS NOT NULL))
) WITHOUT ROWID;
CREATE INDEX candidates_by_artifact ON candidates(artifact_id, seq);
CREATE INDEX candidates_checking ON candidates(state) WHERE state = 'checking';
CREATE TABLE checks (
  id TEXT PRIMARY KEY,
  artifact_id TEXT NOT NULL REFERENCES artifacts(id) ON DELETE CASCADE,
  candidate_id TEXT REFERENCES candidates(id) ON DELETE CASCADE,
  version_n INTEGER,                   -- a version's re-test on a new build
  name TEXT NOT NULL, pack TEXT, hash TEXT, build TEXT NOT NULL,
  state TEXT NOT NULL CHECK (state IN ('running','passed','failed','inconclusive','skipped')),
  passed INTEGER, total INTEGER, failing_json TEXT,  -- [{name, code}]
  compute INTEGER, credits_milli INTEGER, charged TEXT, charged_run TEXT,
  started_at TEXT NOT NULL, ended_at TEXT,
  CHECK ((candidate_id IS NULL) <> (version_n IS NULL))
) WITHOUT ROWID;
```

The soft delete of an artifact removes its candidates and checks (a
trigger, as `pack_evals_on_delete` does); their events stay.

## 4. Every way a version is made

The store's entry `Store::propose_version` (and `propose_restore_async`,
which builds the restore's publish, every file of the restored version
put and none carried, and proposes it through the same path) runs
today's pre-lock checks, takes the content lock, reconciles pushes, runs
the static check and asks `VersionCheck::due` which packs' cases must run.
Nothing due: it records the version as `record_version_locked` does today
and answers `Proposed::Published`. Something due: it admits the payer
(`credits_exhausted` refuses at once, as today), writes the candidate's branch
writes the candidate's transaction, releases the lock, hands the
candidate to the checker and answers `Proposed::Checking`. Every other
internal path (a job's publish step, an app draft's publish, quickstart,
live snapshots, a fork, an import) keeps `record_version_locked`'s inline
check unchanged.

| Client | What publish returns | How it learns the outcome |
|---|---|---|
| `POST /api/artifacts/<id>/versions` | by default, as today: the route waits on the candidate (outside the store and the lock) and answers 201 `{artifact, version, …}`, the version carrying `candidate`, or the refusal; with `Prefer: respond-async`, 202 `{candidate: {id, state, base, url}, url}` at once | waits; or the candidate's routes and `candidate` events |
| MCP `publish` | waits, as today; its result adds `candidate` and `checked` ("checked: N of N cases passed", summed from the candidate's case checks on the accepting build) when it came from a candidate | the result |
| `clax publish` | waits and prints the outcome as today, with the `checked` line; `--no-wait` (an update; a create has no candidate) sends `Prefer: respond-async` and prints the candidate, through the tool's `respond_async`, which is not a tool argument agents see | the result |
| Pi plugin | the HTTP route's default: unchanged | the result |
| `versions:restore` | as publish (waits; `Prefer: respond-async` too): a restore whose packs are undecided on this build is a candidate, accepted labelled and noted as the restore, its `version.publish` naming the candidate in place of `restored_from` | as publish |
| first version (`POST /api/artifacts`), fork, import, app-draft publish, job step, ClaxBot `artifacts.create` | unchanged: inline, as today (a create has no artifact for a candidate to stand on, §13) | the result |
| git push to `main` | as before candidates: each pushed commit is adopted in order and made a version with its packs checked inline (`record_version_locked`), refused (`version.push_refused`) when they fail. **Not built:** proposing a pushed commit whose cases are due as a candidate (`commit_id`, adoption stopping above it until it settles); `commit_id`, `Candidate::commit` and the `commit` member of `version.propose` and `version.refuse` are reserved for it and always empty | the version, or `version.push_refused` |
| git push to another branch | stored by git only: no candidate, nothing checked (§13) | — |
| ClaxBot `draft.publish` | a waiting call (§6) | the run resumes with the outcome |
| `clax pack test` / `check` | local, unchanged | — |

The route's wait is bounded: a candidate's checks run within today's suite
budget (`Tests::budget`, the publish's deadline less two attempts of the
longest case), measured from the proposal on the injected clock, so it
settles inside the router's publish deadline; past its budget a check is
undecided and the candidate refused `tests_inconclusive`. A client that
gave up still finds the outcome on the candidate.

The work a publish route does after a version (its `version` event, the
threads it addresses, the public twin, a narrowed approval) moves into the
acceptance, so it happens whoever waits; what belongs to the publishing
session (its draft and working records, `published_from`) is done by the
route when it still waits, and skipped otherwise.

## 5. The checker

One function, `checks::settle(app, candidate)`, for both targets:

1. read the candidate; for each due pack, run its cases with
   `Tests::run_within` against the candidate's files (a `TreeRead` over the
   branch, `read_branch_file`), charge the payer and keep the result
   in one transaction (`Tests::charge_and_keep`, through
   `charge_and_keep_pack_test_result`, as every suite a version check
   runs is charged), and write the check's `check.result` in the
   same transaction as its row's update;
2. accept: under the content lock, the version written from the
   candidate's files (read from its branch, each checked against the size
   and hash its row recorded) and the version's
   transaction (the version check answers each pack the candidate
   brings from what the candidate's own checks decided on this build,
   else from a decided result kept on it, and runs no case: the checks
   are the evidence, whatever was pruned since), which decides the proposer's
   right to publish again (the landed-write rule, `clax_store::landed`:
   at one point, before the write; a pusher's rule,
   `pushes::standing_in`, or for a ClaxBot run its guard's rule and the
   run not cancelled), marks the candidate `published` and records
   `version.publish` with `candidate`; a lost right refuses it
   `forbidden`, a cancelled run withdraws it (`run_cancelled`), and both
   are checked before each check runs too, so nothing more is charged; or
   refuse:
   one transaction marking it `refused` with reason and detail and
   recording `version.refuse`.

Before accepting, a candidate whose checks were decided on another
build (a daemon restarted on a new one) is checked again on this build:
each pack due on it that no check of the candidate decided on it is a
new check of the candidate, run as step 1 runs one (outside the lock,
charged once for its hash and build, within what is left of the budget
from its proposal). A candidate one of whose checks refuses it is not
checked again. A result a check of a candidate still `checking` names
is never pruned from `pack_test_results`, which otherwise keeps only the
results versions reference and the newest of the rest.

Natively it runs on the daemon's runtime (spawned at proposal, and at start
for every candidate left `checking`); on the Worker it runs from the
alarm, as `pack_evals::settle_due` does, until none is due (§7). A
process-local set holds the candidates being checked, so one is checked
once per process. Results already kept are reused, since cases are keyed
by pack hash and build: a candidate picked up again after a restart runs
only what is left, within what is left of its budget, and a candidate
always settles.

Metering keeps today's rules: the payer is the person a publish acts for
(an agent's person), the ClaxBot run for `draft.publish` (charged on its
step), and whoever answers for the clax for a carried pack's re-run (not
run, `skipped`, when they cannot be charged). Each check records what it
cost and whom it charged.

## 6. ClaxBot's `draft.publish`

The provider proposes. `Proposed::Published` answers `{version}` as today.
`Proposed::Checking` answers `Answer::waiting_until(created + publish
deadline)` ("Calls that wait", `crates/clax-bot/src/surface.rs:370-400`):
the script attempt ends as a crashed one does, nothing is committed or
charged for it, the run parks holding no driver, no sandbox and no charge,
and the candidate keeps the call's place. Settlement journals the call's
answer at that place in its own transaction (`{version}`; or the declared
`tests_failed`, `tests_inconclusive`, `conflict`, `credits_exhausted`
outcome with the same detail as today) and wakes the run, whose step runs
again and reads it.

So the cases never run inside a script's host call: record 8d3f026b (cases
admitted as nested loads of the script's chain) has no cause left, and a
person's own publish no longer holds the content lock while cases run, so
the wait cycle of record 3f4ac663 (publish waits on the person's share
held by their run; the run's `draft.publish` waits on the publish's lock)
cannot form. `budget.rs`'s publish slot (`room(_, publishes)`,
`Script::with_publish`) becomes unnecessary; this design does not change
`budget.rs`'s rules.

## 7. The Worker, restarts and evictions

The Worker's checker is driven by the instance alarm (`instance.rs`,
beside `pack_evals::settle_due`): a proposal sets the alarm; each alarm
settles due candidates and re-test checks within its budget and asks for
the alarm again while any is `checking`. An eviction mid-check loses only
the work in flight; the next alarm finds the candidate `checking` and
re-runs what has no kept result. Natively, the daemon's start resumes every
`checking` candidate, and its pruner hands each still `checking` to the
checker again on every pass (`Store::resume_checking_candidates`), so one
whose settling failed settles then rather than at the next start. Cases run as outermost loads of the payer's share
(never inside a script chain).

## 8. Concurrency and the content lock

The lock is held at proposal (static check, storing the candidate, its
transaction) and at acceptance (re-check the base, adopt pushes, write the
version, the version's transaction), never while cases run. A git store's
write is one compare-and-swap of `main` from the base's commit, so a
concurrent push or publish makes it fail, and the candidate is refused
`conflict`.

## 9. Retention

Rows and events are kept for ever (the journal's rule). A refused
candidate's branch and its `detail_json` are kept for `BOT_DRAFT_KEEP`
(thirty days) after it is refused, the retention an unpublished ClaxBot
draft already has (`crates/clax-store/src/bot_runs.rs`, `BOT_DRAFT_KEEP`),
and dropped by the same sweep (`Store::prune_ended_runs_while`, native and
Worker). A published candidate's branch is dropped once its version is
written (the version holds its files now). Nothing of a candidate is ever
in the repository, so nothing of it stays in its packs.

## 10. Toolpath

**What Toolpath is** (`toolpath` 0.7.1, `src/types.rs:81-114`): a `Path` is
a DAG of steps; `path.head` names the tip of the active branch; steps not
on the head's ancestry are dead ends, kept for provenance. Clax's artifact
path today is a linear audit trail: every step's only parent is the
previous one (`crates/clax-store/src/toolpath/project.rs:566-599`), the
head is the last step, and so it has no dead ends. The journal is the same,
streamed in segments.

**Kinds** (each in the transaction of the store change it records; hashes,
names, counts and outcomes, never file contents or document values):

| Kind | Body |
|---|---|
| `version.propose` | `candidate, base, files{path:{sha256,size,content_type}}, content_sha256, person, session?, run?, commit?` (`commit`: reserved for a pushed commit proposed, not built, never present) |
| `check.start` | `check, candidate?` or `n?` (a version's re-test), `name, pack, hash, build` |
| `check.result` | `check, candidate?` or `n?`, `name, pack, hash, build, outcome (passed\|failed\|inconclusive\|skipped), passed, total, failing[{name, code}], compute, credits_milli, charged?, charged_run?` |
| `version.refuse` | `candidate, base, reason, failed[check names], current?` (a conflict's) |
| `version.publish` | gains `candidate` when it came from one |

**Attribution.** Each of a candidate's records after its
`version.propose` is made under the context that one was (its actor,
channel, git state and tool call: `Store::candidate_ctx`), so a version
published through a candidate is attributed exactly as the same publish
with no case to run, and its acceptance's payer is the one its proposal
recorded.

**Mapping.** In the artifacts shape (and a single artifact's JSONL), a
candidate's steps branch: `version.propose`'s parent is the step of its
base version's `version.publish` (else the trunk's previous step when that
step is not in the selection), its checks chain under it, a `version.refuse`
ends the branch, which is then a dead end with its reason; a `version.publish`
with `candidate` has two parents, the trunk's previous step and the
candidate's last, so acceptance continues the path from it. Every other
step stays on the trunk, chained as today. The path's head is the trunk's
last step. The journal (and `--shape journal`) stays linear: it is the
install's log in commit order, and branching it would need state across
segments. Both remain pure projections of `audit_events`.

`version.push_refused` stays for a commit refused before it could be a
candidate (its pusher's rights, size, manifest, a static pack refusal):
those are never proposals, and its consumers (`pushes.rs` once per commit;
`forks.rs`, which reads refused commits up a fork's chain) keep working.
Pushed commits are not proposed as candidates (§4, not built), so every
refused pushed commit is `version.push_refused`; were they, one refused as
a candidate would be `version.refuse` with `commit`, and the "main ends in
refused commits" rule would count both.

## 11. What the person sees

- **Timeline / version menu** (`web/shell/src/view/timeline-model.ts`,
  `ui/VersionMenu.svelte`, `VersionPanel.svelte`): above the current
  version, a checking candidate ("Proposed by Ada · checking, 3 of 5
  cases"), updated by `candidate` events on the stream; a refused one with
  its reason and first failing case while its files are kept; each links
  to Inspect.
- **Inspect** (`web/shell/src/inspect/`): a Checks view for a version and
  for a candidate (each check, its state, result and cost); a candidate's
  files and its diff against its base with the existing compare. Where the
  store is git the UI says "branch".
- A version's re-test on a new build shows as its checks.
- A model module with unit tests and thin components, lazy-loaded with
  Inspect.

## 12. Who sees what

Whoever may list the clax's versions sees that a candidate exists and its
state, base, proposer and check states. Its files follow a version's file
rules (`VisFor`, the visibility filter); its refusal detail and the checks'
failing cases follow the pack-detail rules the publish refusal and Inspect's
Packs view already apply. A hosted Clax uses the same helpers its
neighbours use (never `Caller::Owner` alone).

Routes: `GET /api/artifacts/<id>/candidates` (a page of candidates,
newest first, `limit` the thread list's default, `cursor`, and `kept=true`
for those checking or refused with their files kept, which is what the
version menu asks for; the page's checks and bases read in one query
each), `GET /api/artifacts/<id>/candidates/<cid>` (with checks and
files), `GET /api/artifacts/<id>/candidates/<cid>/files/<path>`,
`GET /api/artifacts/<id>/versions/<n>/checks`; event `candidate`
`{artifact_id, candidate_id, state, checks_done, checks_total}`.

## 13. Left out, on purpose

- **One path for every publish** (a candidate proposed and published in
  one transaction when nothing is due): it doubles every publish's events
  and changes every client's answer for nothing a person sees.
- **Candidates for a first version, a fork, an import, a job step**: a
  create has no artifact for the candidate to stand on; a fork runs no
  cases; the others are Clax's own paths. They keep the inline check.
- **Pushes to branches other than `main`**: kept by git, not checked; a
  later "propose this branch" route is the way to make one a candidate.
- **A fresh budget per resume**: a candidate whose process died runs what
  is left of its first budget, so a case that kills its process cannot
  loop for ever.

## 14. Build steps

(a) migration 77, the store's candidate and check model, the Toolpath
kinds, redaction classes and the branching projection; (b) the native
publish path: `propose_version`, the checker, acceptance and refusal, the
HTTP route, MCP, CLI, restore, restart; (c) the Worker: alarm driving and
the candidate's branch beside the assets (pushes as candidates: not built,
§4); (d) ClaxBot's waiting
`draft.publish`; (e) read routes and `candidate` events; (f) the shell and
Inspect; (g) docs: `docs/contract.md`, `docs/usage.md`, the Pack API
reference, the `clax/packs` guide.
