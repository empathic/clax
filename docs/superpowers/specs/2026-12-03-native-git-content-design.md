# Native git content: one representation of versions on every target

Decided by the owner on 2026-12-03: the native daemon stores an artifact's
versions the way the hosted Worker does, with `GitContent`
(`crates/clax-content-git`): one git repository per artifact, version `n`
one commit on `main` tagged `v<n>`. This document records what the home
holds today, the host chosen, the move of an existing home, and what
changes for a person.

## 1. What is there today

### `FsContent` (`crates/clax-core/src/content/fs.rs`)

Under `artifacts/<id>/`:

- `versions/<n>/index.html` and `versions/<n>/files/<path>`: every file of
  version `n`, a whole copy each time (a carried file is copied again into
  each new version's directory, so a file carried through 50 versions is on
  disk 50 times);
- `versions/.tmp-<ULID>/`: a version being written, renamed to
  `versions/<n>` once whole; `versions/<n>.step`: the job step mark;
- `assets/<id>.<ext>`, `clips/<thread>.png`; `data.sqlite` (app data,
  not content). Blobs (ClaxBot run content) under `<home>/blobs/`.

Guarantees: a version write is create-only and all or nothing by a
directory rename; nothing is synced to the disk (a power loss can leave a
renamed directory whose files are short); version files keep no publisher,
note or time (the rows in `clax.db` do); no pushes, no history.

### Readers of the home's version files that bypass `ContentStore`

`git grep` for `version_dir`, `artifact_dir`, `versions/`, `local_file`,
`local_clip` and `FsContent` outside the content module finds:

- `clax doctor`'s `version_files` check
  (`crates/clax-commands/src/commands/doctor.rs`) stats
  `versions/<current>/…` directly; its `stale_files` check and `--fix`
  scan and remove `versions/.tmp-*` and numbered directories above the
  current version (`Store::stray_version_dirs`,
  `crates/clax-store/src/artifacts.rs`).
- `ContentStore::local_file` / `local_clip`: the path of a file on disk
  handed to a local agent: a live page's `snapshot_path` in feedback
  deliveries (`crates/clax-store/src/feedback.rs`) and the thread view
  (`crates/clax-http/src/views/thread.rs`), and a clip's `clip_path`.
- Tests (`crates/clax-cli/tests/cli.rs`, `first_start.rs`,
  `crates/clax-server/tests/api_content.rs`, `api_live_site.rs`) that
  read or break a version's files on disk.

Everything else goes through the store: the static file server of
artifact sites, `/c/<id>/v/<n>/`, `clax read`, bundles and exports, the
Clax app (over HTTP), forks (`ContentStore::fork`), the re-filing copy
(`copy_version`), drafts and packs.

### The git push path natively

There is none. `crates/clax-http/src/git_remotes.rs`: the native daemon
installs no `GitRemotes`, so every git token route answers 501
`not_available` and the MCP `git_remote` tool is unavailable there.
`Store::reconcile_pushes_async` (`crates/clax-store/src/pushes.rs`) runs
before every write, but `FsContent::pushed_commits` lists none. So no
native row, ledger or audit event stores a commit hash of a version: the
`git` context in audit events (`crates/clax-core/src/gitctx.rs`) is the
agent's own working directory, not the artifact's repository. The Toolpath
journal and audit events name versions by number and `content_sha256`
(`crates/clax-core/src/audit/mod.rs`, `content_manifest_sha256`), which the
move leaves as they are.

### How a home newer than a build is refused

`clax.db`'s `user_version` (`crates/clax-store/src/lib.rs`,
`migrate_steps`): a build meeting a schema newer than its migrations
refuses with `CoreError::SchemaNewer` and changes nothing. Every build with
a new migration is therefore refused by every older build.

## 2. The host

`RepoHost` implementations: `MemoryHost` (`clax-git`, in memory), the
Worker's `DoHost` and `ArtifactsHost` (Durable Object and Cloudflare
Artifacts), and the Worker's `LocalHost` (`crates/clax-worker/src/repos/
local.rs`) over the SQLite tables of `repos/db.rs`: `git_repos`,
`git_objects` (content-addressed, whole objects, stored once), `git_held`
(which repository holds which object, so a fork copies rows, not bytes),
`git_refs`, and an `apply` that writes objects and compare-and-swaps refs
in one transaction.

Chosen: **a SQLite host natively, the same tables in a database of its
own, `<home>/repos.db`**, in `clax-store` (`src/repos.rs`, `SqliteHost`).

- `LocalHost` cannot be used from the native daemon: the daemon may not
  depend on `clax-worker`, and `LocalHost`'s module also holds the Worker's
  token ledger and its 12 MiB write cap (a Durable Object's transaction
  limit, which has no reason natively). The repository tables and `apply`
  are copied into `clax-store` with the same schema, so a native
  `repos.db` and the Worker's `RepoDO` hold repositories alike; the Worker
  can move onto `clax_store::repos` later (recorded).
- Crash safety: one SQLite transaction writes a version's objects and
  moves `main` and creates `v<n>` together; WAL with `synchronous=FULL`,
  so a committed version survives a power loss (today's files are not
  synced at all). A torn write leaves nothing.
- No `git` binary, no `unsafe`, no hard links: rusqlite is already the
  store's.
- Size: objects are stored once per home, so a carried file costs nothing
  per version (today it is copied into every version), and a fork shares
  its source's objects. Objects are stored uncompressed, as the Worker
  stores them; a 16 MiB file is one 16 MiB row.
- Why not a bare git repository on disk (loose objects, refs files):
  hand-openable with `git`, but a multi-ref update (`main` and `v<n>`) is
  atomic only by rewriting `packed-refs`, every object is a file of its own
  (more files than today), and the zlib code paths would be new. Recorded
  as an alternative.
- Why not objects in `clax.db`: every schema migration copies `clax.db`
  first (`crates/clax-store/src/backup.rs`); content in it would make each
  copy as large as every version ever published.
- Assets, clips and blobs stay files under the home, as on the Worker
  (assets go to an `AssetStore`, never git): `GitContent`'s asset store
  natively is the home's `FsContent`.

## 3. The native content store

`NativeContent` (`crates/clax-store/src/native_content.rs`) is the
`ContentStore` the native store opens (`Store::open_with`). Per artifact:

- in git when `repos.db` holds its repository `a-<id>`
  (`GitContent<SqliteHost, FsContent>`);
- else on files when `artifacts/<id>/versions/` exists (`FsContent`,
  unchanged, read and write: an artifact not yet moved, or one whose move
  failed verification, keeps working exactly as before);
- else new, in the home's store for new artifacts: git, or files when
  `[content] store = "files"` in `config.toml` (or
  `CLAX_CONTENT__STORE=files`).

Assets, clips and blobs are always `FsContent`'s. `local_file` of a file in
git checks it out once into `<home>/checkouts/<id>/<n>/<path>` (written
whole, renamed into place) and answers that path, so a local agent's
`snapshot_path` keeps working; a removed version and a deleted artifact
drop their checkouts. `ContentStore`'s methods and `GitContent`'s
behaviour are unchanged.

## 4. Moving an existing home

When: the daemon (`clax serve`), once its store is open, moves each
artifact still on files in the background, oldest artifact first (a fork's
source before the fork), one at a time, each under the artifact's content
lock, so no publish interleaves. Nothing runs at `Store::open`, so CLI
commands and a daemon start are not delayed. `[content] store = "files"`
turns the move off.

Per artifact:

1. Delete any staging repository `m-<id>` a crash left.
2. Read every version row. For each version present on disk, check each
   row file: its bytes' size and SHA-256 against the row, and the row's
   `content_sha256` against the manifest hash of its files. A version
   whose directory is absent (content lost before) stays absent.
3. Write each present version, ascending, into `m-<id>` through
   `GitContent` (a staging view of the host that maps `a-<id>` to
   `m-<id>`), committed as a publish of that version would be: the
   row's note, the publisher and agent (`Store::publisher_meta` of the
   row's person and session), its step mark when `versions/<n>.step`
   exists, at the row's `created_at`. A fork whose source is already in
   git, and whose version 1 holds the source's bytes at each of its
   paths, is made by `GitContent::fork` from the source's version (its
   history up to the forked version, `Clax-Forked-From`); otherwise (an
   artifact made with `forked_from` and files of its own) its version 1
   is a first commit of its own files. Labels, rows and authors stay in
   `clax.db`, unchanged.
4. Verify: every version's tag exists exactly for the versions present on
   disk, and every row file read back from `m-<id>` equals the bytes on
   disk. Any mismatch in 2 or 4 stops here: the artifact stays on files,
   `m-<id>` is deleted, and `content_moves` records the failure, which
   `clax doctor` reports. The next daemon start tries again.
5. Switch: one `repos.db` transaction renames `m-<id>` to `a-<id>`. From
   that commit on the artifact is in git; before it, wholly on files.
   A candidate's branch (a proposed version's files) is never in git: it
   is kept beside the home's assets whatever the store of versions
   (`clax_core::content::branch`), so the move neither reads nor copies
   it, and a branch dropped, settled or proposed meanwhile is the same
   before and after. A carried file of a branch is read from its base
   version, wherever that version is at the moment. A candidate left
   checking is resumed at start (`crates/clax-server/src/candidates.rs`)
   in either order with the move, and its acceptance takes the content
   lock the move holds.
6. Record `content_moves(artifact_id, moved_at, versions)` in `clax.db`
   and write `artifacts/<id>/versions/MOVED` (a note that these files are
   the old copies). Both are repeated by a resume that finds `a-<id>` and
   no record: the next daemon start lists such an artifact (in git, its
   old files there, no record) among those to move, and its move does
   only this.

A crash anywhere leaves each artifact wholly in one store: before step 5
on files (with a staging repository the next attempt deletes), after it
in git. Running the move again on a moved artifact does nothing.

Old files are never deleted by the move. `clax content cleanup` removes
`artifacts/<id>/versions/` of each artifact in git after checking each
version's files in git against them again (a mismatch keeps them and is
reported); `--dry-run` lists what it would remove. Meanwhile a home needs
the old files plus `repos.db`, which is at most the size of the distinct
file contents (each carried file once): at most twice today's
`artifacts/*/versions` while both exist, usually far less.

`clax doctor` reports each artifact's store (`content_store`: how many in
git, on files, and the ones whose move failed with the reason), checks the
current version's files through `ContentStore` whatever the store, and
leaves a moved artifact's old `versions/` to `clax content cleanup`.

### Downgrade

The move adds migration 78 (`content_moves`), so a build before this
change refuses the home (`SchemaNewer`: "upgrade clax") instead of serving
artifacts whose versions it cannot find. `repos.db` carries its own
`user_version`; a build meeting a newer one refuses to open it. To go back
to an older build a person restores the home from a backup taken before
the upgrade (the old files are still there until cleanup, but `clax.db` is
migrated).

### Tests and dev homes

Dev homes and test homes take the same path. The content conformance
suite (`clax_core::content::contract`) runs on `NativeContent` in git, on
files, and on `SqliteHost` through `GitContent`. Tests that inspect
`versions/` on disk build their artifacts with `[content] store =
"files"` or read through `ContentStore`.

## 5. What changes for a person

- The files of a version are no longer plain files under
  `artifacts/<id>/versions/`; they are in `repos.db`. `clax read`, the
  site and the API read them as before. Opening them by hand needs a
  SQLite reader (`git_objects` holds each object whole) until a native
  git remote is served (not part of this change).
- A backup by copying the home while the daemon is stopped is complete;
  while it runs, copy `repos.db` with SQLite's backup (`sqlite3 repos.db
  ".backup …"`), as for `clax.db`.
- After upgrading, old version files stay until `clax content cleanup`.
- An older build refuses the home.

## 6. Performance

Measured by `content_move::tests::bench_read_file` (prints numbers,
asserts none; run with `--ignored`). Section 7 holds the numbers.

## 7. Measurements

`content_move::tests::bench_read_file` on the author's machine (Apple
silicon, loaded by other builds; one release-less test build, so read
the ratios rather than the absolute numbers): a file of version 1 of an
artifact of 42 files, read through `Store::content()`, per read:

| file   | files    | git      |
|--------|----------|----------|
| 1 KiB  | 17.9 µs  | 38.0 µs  |
| 64 KiB | 18.5 µs  | 40.1 µs  |
| 4 MiB  | 112 µs   | 503 µs   |

A read in git is a lookup of the repository, its refs, the commit, one
tree per directory level and the blob: about 20 µs more than opening a
file, and for a large blob the copy out of SQLite. Every figure is far
under the daemon's latency budgets (`scripts/perf-daemon-budget.json`,
p95 50 ms), and the server's wrapped-page cache (`wrap_cache`) already
serves repeat reads of a page from memory, so no read-through cache of
checked-out versions is kept for serving; the only checkout is
`local_file`'s, for agents.
