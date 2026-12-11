# Proposed versions: candidates and their checks

Every update of an artifact is a **proposal**: a new version offered off
the version it was based on, which checks decide before it becomes the
next version. Most proposals have nothing to check and are published at
once, in the request that made them. One that a check is due on is kept
as a **candidate**, checked in the open, and then published or refused:
"realtime CI" for a clax. This design makes that core independent of what
the checks are; a check is something registered with the store
(`clax_core::checks::Check`), and Clax on main registers none.

## 1. What exists, and what forces the shape

**Versions are rows; bytes sit behind `ContentStore`.** A version is a
`versions` row naming its files with their hashes; a `ContentStore` keeps
the bytes (`crates/clax-core/src/content/mod.rs`). Natively that store is
the home's files (`fs::FsContent`); on the hosted Worker it is
`clax-content-git`'s `GitContent`, one repository per artifact served
over git to whoever holds one of its tokens. Every version is written
under the artifact's content lock by one path
(`Store::write_version_step_async`, then `record_version_locked`).

**A candidate is a row, and a branch kept beside the artifact's assets.**
The candidate is a `candidates` row, as a version is a `versions` row
(reads go through it), and its files are a **branch**: the files it puts,
kept under asset keys no asset row names, and the paths it carries from
its base version (`clax_core::content::branch`). A branch is never in the
artifact's git repository: whoever may fetch that repository may not see
the proposer's work, and a ref or an object there would be fetchable by
all of them. A candidate's files are read only through Clax's candidate
routes, which withhold them as a version's are (§9). Accepting a candidate
writes the next version from its files, read from the branch and checked
against the sizes and hashes its row recorded at proposal (any other file
refuses it `candidate_changed`), through the same write path as any
publish; refusing it writes nothing; pruning it drops the branch.

`ContentStore` gains three operations with one implementation for every
store, over its asset methods:

| Operation | Kept |
|---|---|
| `write_branch(id, branch, base n, write)` | each put file as an asset `candidate-<branch>-<i>.bin`, then the record `candidate-<branch>.json` (base, carried paths, put paths); create-only |
| `read_branch_file(id, branch, path)` | a put file's asset, or a carried path read from version `base` |
| `drop_branch(id, branch)` | the record, then the put files |

So candidates stand on the content storage there is: they need no git on
the native daemon.

## 2. The check interface

`clax_core::checks` (`crates/clax-core/src/checks.rs`):

- `Check::registrant()`: who registered it, the first part of each of its
  checks' names.
- `Check::due(&Proposal) -> Vec<Due>`: its checks due on a proposal,
  running none; each `Due` is `what` it checks and an opaque `detail`. An
  error refuses the proposal as it stands.
- `Check::run(&Proposal, what, &detail, started) -> Decided`: runs one,
  outside the content lock; `Decided` is an `Outcome` (`passed`, `failed`,
  `inconclusive`), the implementer's new `detail`, and its cost (`Cost`
  lines: a cost line of the instance's prices and a quantity). `started` is
  when the proposal was made, on the store's clock: a check bounds its own
  run from it.
- `Proposal`: the artifact, the base version, every file of the proposed
  version with its hash, the carried paths, the person it is for, and a
  reader of its files (the publish's own bytes before it is kept, its
  branch after).

A check's name is `<registrant>:<what>`. Its detail is the implementer's
JSON: it is kept on the check's row and recorded with its decision, so an
implementer puts there no file contents and no document values. Checks
are registered with `Store::register_check`; one registered under the same
registrant replaces it.

## 3. The model

A **candidate** is a proposed version: the artifact, its base version, its
files (stored, immutable), the publish's declared fields (title, label,
note, capabilities, addresses, …), and who proposed it and through what (a
session, a person, a ClaxBot run's call).

| Candidate state | Entered when | Leaves to |
|---|---|---|
| `checking` | proposed (one transaction: row, `version.propose`, each due check's `check.start`) | `published` or `refused` |
| `published` | every check passed and the base was still current: the version's own transaction marks it, names the version, and records `version.publish` with `candidate` | (final) |
| `refused` | a check did not pass, its proposer could not pay for the next check, the base is no longer current, its files changed, or its proposer lost the right to publish | (final) |

A **check** is one named part of a candidate's checks:

| Check state | Meaning |
|---|---|
| `pending` | due, not started |
| `running` | started, no decision yet |
| `passed`, `failed`, `inconclusive` | its decision |

A check a refused candidate never ran keeps the state it had.

**When nothing is due, there is no candidate.** The version is made in the
proposal's own call under the content lock, exactly as a publish was before
candidates: no row, no extra events, no change to any client's answer.
With no check registered (Clax on main) every proposal is this, and the
proposal paths call the publish paths they replaced unchanged. (Recorded:
a candidate row for every update, §11.)

**Only a passing candidate becomes a version.** Numbers stay gapless and
are given at acceptance; the current version keeps serving meanwhile.

**Two candidates on one clax.** Each is based on the version current when
it was proposed; the first to pass becomes the next version; one whose base
is no longer current at acceptance is refused `conflict` with `current`.
An update with nothing to check on the same base publishes at once and so
wins.

## 4. Storage (migration 73)

```sql
CREATE TABLE candidates (
  id TEXT PRIMARY KEY,                 -- ULID
  artifact_id TEXT NOT NULL REFERENCES artifacts(id) ON DELETE CASCADE,
  base INTEGER NOT NULL,               -- the version it is based on
  state TEXT NOT NULL,                 -- checking | published | refused
  version_n INTEGER,                   -- set when published
  reason TEXT, detail_json TEXT,       -- set when refused
  publish_json TEXT NOT NULL,          -- the publish's declared fields, no file bytes
  files_json TEXT NOT NULL,            -- every file of the candidate: {path: FileMeta}
  carried_json TEXT NOT NULL,          -- the paths carried unchanged from the base
  content_sha256 TEXT,
  person TEXT, session_id TEXT,        -- who proposed (person key), and from where
  bot_run TEXT, bot_step INTEGER, call_json TEXT,
  created_at TEXT NOT NULL, settled_at TEXT, files_dropped_at TEXT,
  seq INTEGER NOT NULL UNIQUE          -- proposal order
);
CREATE TABLE checks (
  id TEXT PRIMARY KEY,
  artifact_id TEXT NOT NULL REFERENCES artifacts(id) ON DELETE CASCADE,
  candidate_id TEXT NOT NULL REFERENCES candidates(id) ON DELETE CASCADE,
  name TEXT NOT NULL,                  -- <registrant>:<what>
  state TEXT NOT NULL,                 -- pending | running | passed | failed | inconclusive
  detail_json TEXT NOT NULL,           -- the implementer's
  cost_json TEXT,                      -- {lines: [{line, qty}], credits_milli, charged?, run?}
  created_at TEXT NOT NULL, started_at TEXT, ended_at TEXT,
  seq INTEGER NOT NULL UNIQUE
);
```

The soft delete of an artifact removes its candidates and checks (a
trigger); their events stay.

## 5. Every way a version is made

| Path | What it does |
|---|---|
| `POST /api/artifacts/<id>/versions` (`clax publish`, MCP `publish`, the Pi plugin, a page's `artifact.publish`) | proposes (`Store::propose_version_async`). Nothing due: 201 as before. Checks due: the route waits on the candidate (outside the store and the lock) and answers 201 `{artifact, version, …, candidate}` or the refusal; with `Prefer: respond-async`, 202 `{candidate: {id, state, base, url}, url}` at once. A publish sent again with its `Idempotency-Key` while the candidate checks names that candidate. `clax publish --no-wait` sends `Prefer: respond-async` |
| `POST /api/artifacts/<id>/versions:restore` | proposes the restore (`Store::propose_restore_async`), waited on as a publish; a candidate's `version.publish` names the candidate instead of `restored_from` |
| ClaxBot `draft.publish` | proposes (`Store::propose_version_journaled`); with checks due the call waits on its candidate (§6) |
| first version (`POST /api/artifacts`), fork, import | a creation, not an update: made directly |
| a pushed commit adopted as a version, a job's publish step, an app draft's publish, a live page's snapshot, the quickstart | made directly, as before: **not yet proposals** (§11) |

The route's wait is bounded by the router's publish deadline; a client that
gave up still finds the outcome on the candidate.

The work a publish route does after a version (its `version` event, the
threads it addresses, the public twin, a narrowed approval) happens at the
acceptance, whoever waits; what belongs to the publishing session (its
draft and working records) is done by the route when it still waits.

## 6. Settling

`Store::settle_candidate_async(ctx, candidate)`, for both targets:

1. for each check not decided, in order: refuse `conflict` if the base
   moved, refuse if the proposer may no longer publish (`forbidden`, or
   `run_cancelled` for a ClaxBot run that ended), refuse
   `credits_exhausted` if the person it is for has no credits left this
   week; mark it `running`; find its registrant among the checks
   registered (`check_unavailable` when none); run it against the branch;
   charge its cost and record its decision (`check.result`) in one
   transaction. The first that does not pass refuses the candidate,
   `check_failed` or `check_inconclusive`, naming it.
2. accept: under the content lock, the version written from the
   candidate's files (each checked against its row) through the publish
   path, which decides the proposer's right again in the version's
   transaction, marks the candidate `published` and records
   `version.publish` with `candidate`.

Natively a checker (`clax_server::candidates::Checker`) settles each
candidate on the daemon's runtime from its proposal, every candidate a
previous process left `checking` at start, and any left by a failed
settle at each pruner pass. On the Worker the same checker settles it in a
task of the instance, and the instance alarm settles those still
`checking` after a growing back-off, so a candidate an eviction cut short
settles in the next incarnation, running only the checks it has not
decided. A store with no checker installed settles a candidate in the call
that proposed it.

**ClaxBot's `draft.publish`.** `Publishing::Waiting`: the call waits on
its candidate (`Answer::waiting_until` the publish's deadline; the
operation is tagged `@waits`), the run parks holding no driver and no
sandbox, and the candidate keeps the call's place. Settlement journals the
call's answer at that place in the transaction that publishes or refuses
the candidate (`{version}`, or the refusal) and wakes the run, whose step
runs again and reads it. A call the run loop answered first refuses the
candidate `call_answered`.

**Metering.** A check's cost (its `Cost` lines) is charged with the
instance's metering (`credits::charge_in`, the instance's key) to the
person the proposal is for (a ClaxBot run's person, on its step), in the
transaction that records the check's decision; the check's row keeps the
lines, the credits and whom they were charged to. A proposal no person
made is charged to no one, its cost still recorded.

## 7. Retention

Rows and events are kept for ever (the journal's rule). A refused
candidate's branch and its `detail_json` are kept for `BOT_DRAFT_KEEP`
(thirty days) after it is refused, then dropped by the daemon's pruner and
the Worker's prune. A published candidate's branch is dropped once its
version is written.

## 8. Toolpath

| Kind | Body |
|---|---|
| `version.propose` | `candidate, base, files{path:{sha256,size,content_type}}, content_sha256, person, session?, run?` |
| `check.start` | `check, candidate, name, detail` |
| `check.result` | `check, candidate, name, outcome, detail, cost` |
| `version.refuse` | `candidate, base, reason, failed[check names], current?` |
| `version.publish` | gains `candidate` when it came from one |

A check's `detail` is redacted as text (hashed under `no-text`).

**Mapping.** In an artifact's path, a candidate's steps branch:
`version.propose`'s parent is the step of its base version's
`version.publish` (else the trunk's previous step), its checks chain under
it, a `version.refuse` ends the branch, which is then a dead end, and a
`version.publish` with `candidate` has two parents, the trunk's previous
step and the candidate's last. The journal shape stays linear.

## 9. Who sees what

Whoever may list the clax's versions sees that a candidate exists and its
state, base, proposer and its checks' names and states. Its files follow a
version's file rules (`VisFor`); its checks' details and costs and its
refusal's detail are withheld when the reader may not see the proposer.

Routes: `GET /api/artifacts/<id>/candidates` (a page newest first,
`limit`, `cursor`, `kept=true` for those checking or refused with their
files kept, which the version menu asks for),
`GET /api/artifacts/<id>/candidates/<cid>` (with checks and files),
`GET /api/artifacts/<id>/candidates/<cid>/files/<path>`; event `candidate`
`{artifact_id, candidate_id, state, checks_done, checks_total}`.

The artifact view's version menu shows, above the current version, a
checking candidate ("Proposed by Ada · checking, 1 of 2 checks"), updated
by `candidate` events, and a refused one with its reason and the check
that refused it while its files are kept.

## 10. Producers

Clax on main registers no check, so no update is ever a candidate there:
every proposal is published at once, and the core is exercised by its
tests through a check registered for them (`clax_testkit::checks::FakeCheck`,
and the store's own test check). A pack's tests are one intended
implementer: they would register as a check, say a pack's cases are due
when it brings a new or changed pack, run them in `run`, and keep their
pack, hash, build and cases in the check's detail.

## 11. Left out, on purpose

- **A candidate row for every update** (proposed and published in one
  transaction when nothing is due): it doubles every update's events and
  changes every client's answer and every golden for nothing a person
  sees.
- **Pushed commits as candidates**: adoption makes versions of pushed
  commits in order, under other writes' locks; proposing one whose checks
  are due needs adoption to stop above it until it settles. Not built: a
  pushed commit is adopted as before whatever checks are registered.
- **Job steps, app drafts, live snapshots, the quickstart**: Clax's own
  paths, which cannot wait on a candidate; made directly, unchecked.
- **Re-checking a version on a new build**: a check that needs it records
  it in its own detail, or proposes again.
