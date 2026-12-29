# Antithesis workloads

Workloads that run Clax in [Antithesis](https://antithesis.com), which
injects faults (killed, stopped and partitioned containers, clock jumps,
paused threads) while a driver uses the system and checks what it answers.
Each needs `snouty`, Docker with Compose and `jq`; `snouty doctor` checks
them.

## clax-fleet

**What it tests.** `clax-fleet` as `deploy/k8s` runs it: two shards
(`clax-0`, `clax-1`), one hosted instance on each (`alpha`, `beta`), every
request sent to either pod, so half are forwarded to the owning shard.

**The deployment** (`clax-fleet/config`). The two pods run the release
binary built with Antithesis coverage instrumentation
(`clax-fleet/sut/Dockerfile`) and with `clax-fleet`'s `antithesis` Cargo
feature, which no other build turns on: the instrumentation's runtime and
three assertions in `crates/clax-fleet/src/fleet.rs`. The web UI is left
out of the image.

**The driver** (`clax-fleet/driver`) is one Rust program, a
[hegel](https://hegel.dev) concurrent state machine. At start it sets up
each instance's owner with the setup secret, mints two agent tokens for
each and publishes through both pods. Then its rules, on several threads:

| rule | what it sends |
|---|---|
| `publish`, `replay_publish` | a new version pinned by `if_version` (sometimes stale); a publish with an unknown outcome again, by its `Idempotency-Key` |
| `read_version`, `get_artifact`, `list_versions` | reads of versions and of the artifact |
| `write_doc`, `read_doc` | document writes pinned by `if_version` (sometimes stale or unpinned) and reads |
| `open_thread`, `comment`, `list_threads` | comment threads as the owner's browser |
| `room` | a round of a room: two to four tabs of the owner's browser open sockets on a new named room through either pod, each sets presence and sends messages at once, then one closes |
| `create_artifact`, `delete_artifact` | up to four live artifacts for each instance; a rare delete |
| `health`, `isolation` | an instance's health through a pod; requests no tenant should have answered |
| `eventually_rule` | rarely: stops faults, waits for the fleet, checks recovery, ends the timeline |

Every page and document carries a token only one request wrote, so a read
names the write it returns. A request that timed out, lost its connection
or got a 5xx is kept as unknown: it may have taken effect.

**The properties it checks.**

- Versions: a publish pinned to version N is acknowledged as N+1; a
  version number is acknowledged to one publish only; a version holds the
  content of a publish pinned to the version before it, and keeps the
  content it was acknowledged with; a refused publish makes no version; a
  replay refused as a conflict is never acknowledged later; the version
  list has no gap and holds every acknowledged version; the current
  version never goes back.
- Documents: a version is acknowledged to one write only; no two writes
  pinned to one version both succeed; a read's version is at or past the
  newest acknowledged write and holds the write acknowledged with it.
- Threads: the list holds every acknowledged thread and comment.
- Rooms, for a round whose last messages reached every tab: every tab got
  every acknowledged message once, in one order; every tab holds the same
  peers, each with the presence it set last; a tab that closed leaves the
  room for the others. In any round: no message twice, none from another
  room, each sender's in the order sent, only frames the protocol allows.
- Tenants: a host no instance names gets 404; an instance does not serve
  another tenant's artifact; a browser write from another origin and a
  publish with no credential are refused.
- Errors: no request is answered 500; no publish is refused with
  `version_present`; no instance fails to start on its own shard; a host
  is answered by the instance whose origin it is.
- Once faults stop: every pod is ready and serves every instance; every
  acknowledged version is served with its content; every artifact takes a
  publish pinned to its current version; a deleted artifact stays deleted;
  a room round opens, reaches every tab and reports the tab that closed.

Not covered yet: catalog changes (pause, move, reload), event streams
(what a page's `onSnapshot` reads), rooms with more than one viewer or on
a site's host, report queues, sharing and invites, drafts, assets, ClaxBot.

**Build, run locally, launch** (from the repository root):

```sh
antithesis/clax-fleet/scripts/build.sh              # both images, for linux/amd64
antithesis/clax-fleet/scripts/local.sh 180          # no faults, 180 s of workload, coverage builds
antithesis/clax-fleet/scripts/local.sh 180 60       # the same, with the eventually after 60 s
antithesis/clax-fleet/scripts/launch.sh 12          # build, validate, launch with 12 compute hours
```

`local.sh` leaves each run's logs, assertions and coverage counters in
`target/antithesis/local-<time>` and prints the assertions that would fail
in a run; without faults, only those that need faults should be listed.
`launch.sh` launches `basic_test` with
`--fault-tolerance high_availability --fault-exclusions '^driver$'`.

The fleet image's build compiles each crate as one codegen unit, which
needs several GB: `--build-arg JOBS=<n>` (3 by default) bounds how many
compile at once.

**Findings** are qualifier records on the code they concern
(`qualifier threads --tag antithesis`). Each known one has an assertion of
its own in the driver, which fails in every run until the code is fixed,
so that a new kind of failure is not lost among them:

| assertion | finding |
|---|---|
| `no publish that races its artifact's delete is answered 500` | a publish re-checks the version, not the deletion, under the content lock (`crates/clax-store/src/artifacts.rs`); also fails in `local.sh` |
| `no request to an instance that is stopping is answered 500` | a request in flight when the store shuts gets `storage task failed` (`crates/clax-store/src/exec.rs`) |
| `no request is answered 500` | one more kind is known: a document call that races its artifact's delete gets `database error` (`crates/clax-store/src/app_data/mod.rs`) |
| `a publish is refused because a version's directory holds content no version records` | a process killed between a publish's content write and its row leaves the artifact refusing every publish (`crates/clax-store/src/artifacts.rs`) |

## clax-worker

**What it tests.** The hosted Worker, where each clax's site
(`<ID>.<site domain>`) is served by a Durable Object of its own that holds
a copy of what the instance records (`crates/clax-worker/src/clax.rs`),
and who may read it is decided by the passes of
`docs/superpowers/specs/2026-12-17-clax-access-passes-design.md`: the
clax's shell object keeps its access record and issues passes, and the
site's cookie is a pass.

**The deployment** (`clax-worker/config`). One container runs the bundle
`//crates/clax-worker:bundle` builds, with the wrangler the repository's
tests use (`wrangler dev --local`: miniflare and workerd), its objects'
storage on a volume, so a killed Worker comes back with what it had
written. The Worker is wasm, which Antithesis does not instrument: a run
is guided by the driver's coverage alone. Nothing here is Cloudflare's
own platform: its eviction, its storage and its scheduling of an object's
requests are miniflare's.

**The driver** (`clax-fleet/driver/src/bin/worker.rs`, in the fleet
driver's image) writes through the app host and reads through each clax's
site host:

| rule | what it sends |
|---|---|
| `publish` | a new version, as the owner |
| `link` | the clax's link turned on, and a viewer signed in to its site as a tab of its own (the site's `/_clax/session` sets its state and sends the viewer to the app host's `/site-signin`, which sends them back with a code for a link pass); or the link turned off |
| `read_site`, `read_site_as_nobody`, `read_site_version` | the site's page as a link viewer and as a visitor nobody admitted; one version from the site |
| `view`, `views` | a page view reported on the site; the views its instance counts |
| `room` | a round of a room on the app host, which the clax's object serves; half the timelines, by a draw at their start, open no room socket at all, and the link change after faults is checked under a name for each half |
| `share` | a clax shared with a person (invited and joined with a session of their own), who then signs in to its site through the frame handshake (the site's `/_clax/session/start` hands out its state's hash, the person's `POST /api/artifacts/<ID>/pass` gets a code bound to it, the site redeems the code beside its state cookie); or the share removed, then a site request with the person's old site cookie |
| `read_shared` | the site's page with a site cookie a person was given |
| `world` | the site opened to the world, or closed, then a request nobody admitted |
| `sign_out` | a person signs out, then a site request with each site cookie they were given |
| `create_artifact`, `delete_artifact`, `absent_sites` | up to six live claxen, about one in three shared with people alone (no link, opened and closed to the world); a rare delete; the sites of deleted and unknown IDs |
| `eventually_rule` | rarely: stops faults, waits for the Worker, checks that each site agrees with its instance, ends the timeline |

**The properties it checks.**

- The copy: a site serves only what was published to its clax, no version
  older than one acknowledged before the request, and never an older one
  than it served before; a version is served with the content it was
  acknowledged with.
- Access: a private site is not served to a visitor nobody admitted; a
  link's viewer is refused once the link is off, and served when signed in
  since it was turned on; a deleted clax's site and the site of an unknown
  ID are not served.
- Access to a clax shared with people, named after the design's
  invariants: once a share's removal is answered as confirmed, the
  person's old site cookie is refused (invariant 1); once closing a site
  to the world is answered as confirmed, a visitor nobody admitted is
  refused (invariant 1); once a sign-out is answered, the session's old
  site cookie is refused (named for invariant 2, though stronger than it:
  the design bounds a signed-out session by its notice or the 24-hour
  limit, not by the sign-out's answer, so under faults this assertion
  finds a notice not yet taken); a shared person, and a visitor to a site
  open to the world, is served (invariant 5, sometimes). Each is judged
  only while no change of that share or of the world in flight could
  explain the answer. A change that takes access away (a share removed,
  the link turned off, a site closed to the world) answered with
  `confirmed: false` is kept and sent again until the site takes it
  (rule 4): its immediate refusal is not asserted, only that the site
  comes to refuse once faults stop; both answers are expected sometimes.
- Views: the instance counts no more views than the site was sent.
- Rooms: as for clax-fleet, on the object that now holds the room.
- Once faults stop, with nothing new written: each site comes to serve
  its instance's current version to a viewer of a link that is on, and
  refuses the viewers of a link that is off and of a deleted clax. Then a
  link turned on anew admits a viewer to the current version, and turned
  off is answered as confirmed and refuses that viewer's next request. For a clax shared with people
  (invariant 5): a site open to the world serves a visitor nobody
  admitted; closed, each person's newest site cookie is served the
  current version while their share is on and their session live, and
  refused once their share is removed or they signed out.

Not covered: a person with two sessions, a person's rights lowered or
removed on the instance, a share's level lowered, sockets on the site
host, invariants 3 and 4 (not observable from outside), documents and
assets through the site, drafts, the pass that sends
existing artifacts their copy after an upgrade, more than one instance.

```sh
antithesis/clax-worker/scripts/build.sh        # the bundle (Bazel), then both images
antithesis/clax-worker/scripts/local.sh 180    # no faults, 180 s of workload
antithesis/clax-worker/scripts/launch.sh 24    # build, validate, launch with 24 compute hours
```

## access-model

**What it is.** Not a workload: a pure Rust model of the access protocol
in `docs/superpowers/specs/2026-12-17-clax-access-passes-design.md` (the
instance, each clax's shell and app objects, browsers handed their passes by
codes bound to a state secret), with an injected clock, a network that drops, delays, duplicates and reorders every
message, crashes that lose memory and keep storage, and an app object's
storage erased. It has no dependencies and a workspace of its own; no
product crate depends on it.

**What it checks.** The spec's five invariants, and promises it makes
outside them: check 6, that a sign-out affects only the session that
signed out; check 7, that once an app object has taken a session's end it
serves no pass of that session again; check 8 (rule 11), that once faults
stop, a person admitted with a live session, or a link visitor while the
link is on, who loads a page is served; check 9 (rule 12), that an open
socket takes no older pass, no other session's and none of a session its
app object knows ended; check 10, that no pass is served at or after its
session's expiry; check 11 (rule 11), that a pass renewed in place is
served only if its shell's record admitted its holder and its session was
neither known ended, expired nor past re-proof; check 12 (rule 11), that
once faults stop a person still admitted whose pass was proved within
the re-proof limit has a request served by that pass with no re-proof,
and a write too at Edit, a level raised since included; check 14 (the
replica section), that once faults stop the instance's replica equals the
shell object's record; check 15 (rule 10), that once faults stop no
socket still waits for its pass's renewal, whatever was lost, crashed or
hibernated in between; check 16 (rule 10), that no socket of a person
still admitted, within the re-proof limit, is closed by another's
change; check 17 (rule 2), that once faults stop a pass the record no
longer admits on an open site is served as an anonymous visitor's, never
by the pass; check 18 (rule 10), that no socket of a person the record
admits is closed by a refusal answering an ask made at an older
generation; check 19 (the hand-off), that a code's pass lands only in the
browser whose hand-off it was, though every browser reads every code's
address; check 20, that no code's pass is set twice or past its life;
check 21 (rule 10), that once an app object's alarm rings no socket is held
for the give-up limit; check 22 (rules 10 and 11), that once faults stop an
admitted framed page whose socket closed 1013 or 4401 has one again after
its shell's next background hand-off. A visitor is credited to no one, so invariants 1 and 7 (no
request credited to a removed person after the confirmed change, or to a
session its app object knows ended) judge only what a pass serves; a
visitor's socket after closing the site is confirmed breaks invariant 1.
A socket waiting for its renewal carries nothing, judged by
invariant 1. Rule 13 is judged by invariants 1 and 5, with a
maker's removal taking the clax down. Each after every step and, for
invariant 5 and checks 8, 12, 14, 15, 17 and 22, from every state reached
once the faults stop (`World::heal`). `Rules::default()` is the design as
written; its other fields break one rule on purpose or undo one the
search showed is needed, earlier wordings of the spec among them, and
two that put back what was built where it breaks a rule
(`break_socket_time_only_at_alarm`, `break_room_ends_after_one_reconnect`).
The replica's
messages are modelled only in the scenarios that study it (`World::replica`).

| tests | what they show |
|---|---|
| `tests/holes.rs` | each breach of the spec's first draft, with its shortest schedule, and that each rule added since is needed; that a sign-out raising the generation cuts off other sessions; readings of rules 7 and 13 that break invariant 5; and the breaches of earlier wordings, each with its shortest schedule: rule 11's single ask, rule 10's closed sockets, rule 13's reinstatement, and the replica's ordering and lost answers; an earlier rule 10 closing a socket on a late refusal (check 18); and two breaches of what was built: a late alarm letting a socket outlive its session (check 10), a framed page's room ended after one refused reconnect (check 22) |
| `tests/teeth.rs` | each check catches a rule broken on purpose |
| `tests/hold.rs` | the design as written: no schedule within the bounds breaks a check, each scenario breadth first (expiry, links, sockets, renewals in place, sockets renewed in place across hibernation, a maker taken down, the replica, a refused pass served as a visitor with a level raised, the hand-off with every code read by everyone, and held sockets with 4401 and the background re-proof among them), and seeded random walks |
| `tests/lost_notices.rs` | what a sign-out costs when every notice is lost, for a framed page and a tab of its own; that a sign-out costs every other session nothing; how long the app object keeps an ended session; what a change to someone else's access costs a tab of its own, within and past the re-proof limit |

**Run** (in a container; nothing is built in the checkout; four searches
at once, `RUST_TEST_THREADS` to change it):

```sh
antithesis/access-model/scripts/test.sh                    # fmt, clippy, tests
antithesis/access-model/scripts/test.sh -- --nocapture     # with each search's bounds and counts
DEPTH=9 WALKS=100000 antithesis/access-model/scripts/test.sh --test hold
```
