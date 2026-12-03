# ClaxBot for claxen: packs

A design for `crates/clax-bot`, `crates/clax-surface`, the page bridge and
the store under them, by which a clax carries its own agents.

Status: every step of the build order (1 to 9), the library service,
the library's own compute line and long-lived state (`kept`) are built
on the branch `claxbot-packs`, not yet on main; each plan
(`docs/superpowers/plans/2026-12-01-claxbot-packs-*.md`) says, in its
"As built" section, where the code departs from it. Not built: run state
(`state`, pull request 144), child runs, viewers other than the owner
(on a hosted Clax, the clax's maker) and author-paid runs (section 7).
Packs run on a hosted Clax as on a person's own: a native daemon in
hosted mode and the hosted Worker both check, test and record a
version's packs, serve their libraries to the page, bind them into
runs, serve the page's `bot` capability and run agent runs and evals,
the clax's maker standing where the owner stands. The approval of packs
that step 3's plan
(`2026-12-01-claxbot-packs-step3-approval-and-binding.md`) built is
gone: a pack is part of the clax's source ("A pack is part of the
clax's source", section 5). What is still open is listed in
`2026-11-30-claxbot-packs/open-decisions.md`.

The exact formats are in the Pack API reference beside this file,
`2026-11-30-claxbot-packs/pack-api.md`, which is kept to the code; where
the two differ, the reference holds, and this document gives the
reasons. Where the owner's later decisions depart from the design as
first written, the text says so with the date and the qualifier record
that holds the decision. It builds on the surfaces design
(`2026-11-10-claxbot-surfaces-design.md`) and, for run state, on the browser
design of pull request 144
(`docs/superpowers/specs/2026-11-19-claxbot-browser-design.md` on its branch),
which is not merged.

What is marked **(owner)** is the owner's decision. Everything else is the
design's.

## Intent

A clax ships three things beside its page: a **surface file** saying what its
own API is, a folder of **agent files** saying who may use it and how, and
**handlers** that answer the calls. They travel together as a **pack**, with
the skills for using them and the cases that test them (section 5). ClaxBot
brings the loop, the journal and the meter. The clax never runs a model loop
of its own.

Three questions the design answers:

1. **How do tools surface?** As they do for a host today: typed operations in
   a `.d.ts` surface, reached by the model's scripts as `clax.<name>.*`. Code
   mode stays the only tool protocol.
2. **What is the clax-based provider?** One of two new ways to answer a
   surface's calls: the **open page** (the clax's own page, running in
   someone's browser right now, answering with its own functions) or a
   **library**: a JavaScript file the clax ships, which ClaxBot runs in a
   sandbox of that clax's own, apart from the model's script, with access to
   that clax's documents and nothing else. The library needs no open page and
   no process.
3. **Hundreds of agents, cheaply?** Make an agent a **file**, not a
   registration: a kind gives the shape, an agent file gives the words, the
   allow list and the model tier. A pack defines a few agents; the clax then
   makes as many **variants** of them as it likes, each a small document
   that can only narrow its base, needing no publish and sharing its base's
   cached prompt (section 5). An idle one costs nothing.

## 1. Where we stand

Surfaces shipped (`9cac7bcc2`; `2026-11-10-claxbot-surfaces-design.md`, "the
surfaces design" below): a host process registers a definition, long-polls
`serve` for its calls, and starts runs of its kinds. The design named this
exact request and deferred it. The two tables below are what was true when
this design was written, before any step was built.

| Already true | Where |
|---|---|
| A surface is typed operations plus kinds, in `.d.ts` or a JSON manifest; the manifest exists because "a page's script has JSON, not a TypeScript file" | surfaces design, "Two notations" |
| A run is served by the registration that bound it; many registrations of one name may be live (the design's words: "a tab each, a page each") | "Registration and authority" |
| A page's runs act as the viewer, with a spending cap per app, join nothing, after the artifact declares it and its answerer approves | same table, "a later project" |
| "The messages are the protocol… a page or a hosted tab would carry the same messages another way" | "A host's surface on a daemon" |
| A parked run holds no driver, no sandbox and no charge | "Calls that wait" |

| In the way today | Value |
|---|---|
| Who may register or start | The daemon's token only, from the machine itself; a browser cookie is 401 |
| Hosted Clax and the Worker | None of the surface routes (404) |
| Kinds in one definition | 64 (`clax-surface/src/limits.rs`); the file 64 KiB |
| Registrations held | 32 in all, 8 of a name; 16 unended runs each |
| Binding `clax` into a host's run | `bind` is refused `not_yet` |
| Model, limits and prompt file | Per registration or instance, never per kind |

## 2. The shape

The examples in this document all imagine one clax: a kanban board. Its
surface is named `board`, so its files here are a pack, `packs/board/`
(section 5), holding `surface.d.ts` (the surface), `lib.js` (the library) and
its agents. The names are the example's; a clax chooses its own.

```text
 The clax (one version)              ClaxBot (daemon or Worker)             Model
+------------------------------+    +----------------------------------+   +----------------------+
| packs/board/surface.d.ts     |--->| Run: person, kind, bindings,     |   | reads the declaration,|
|   operations and kinds       |    |   budget; each piece pinned      |   | the agent's words and |
| packs/board/agents/*.json    |--->|   by hash                        |<->| the request; writes   |
|   words, allow, tier         |    | Sandbox: the model's script      |   | scripts               |
| packs/board/lib.js           |--->|   await clax.board.move(id, to)  |   +----------------------+
|   handlers over db           |    | The clax's library service: one  |
| index.html, open in a browser|<-->|   sandbox runs every lib.js; each|
|   bot.serve({...}): handlers |    |   pack only the db it needs      |
|   bot.start('board/groomer') |    | Checks, journal, meter, park     |
+------------------------------+    +----------------------------------+
```

Everything on the left is files of one version of the clax. Nothing on the
left is a process.

## 3. Tools: the clax's API as a surface

The clax writes its internal API once, as a surface file among its own files.
It is versioned with the page, reviewable in a diff, and a run pins it by hash
as runs already do.

```ts
// packs/board/surface.d.ts
/** A kanban board. Cards have exactly one column. Never delete a card: archive it. */
declare const board: {
  /** Every card that is not archived. @read */
  cards(): Promise<Card[]>;
  /** Moves a card to a column, within the column's work-in-progress limit. @write @throws not_found @throws wip_limit @throws conflict */
  move(id: string, to: string): Promise<Card>;
  /** The IDs of the cards the viewer has selected now. @read */
  selection(): Promise<string[]>;
  /** Asks the viewer in the page. @read @waits @throws declined */
  ask(question: string, choices?: string[]): Promise<Instruction>;
  columns: {
    /** Every column, in order. @read */
    list(): Promise<Column[]>;
  };
};
interface Kinds {
  /** @allow board.* */
  task(request: Task, message?: Followup): Outcome;
}
interface Card { id: string; title: string; column: string }
interface Column { name: string; wip_limit?: Int }
interface Task { ask: Instruction; cards?: string[] }
interface Followup { ask: Instruction }
interface Outcome { summary: string; moved: string[] }
```

The model reads this as part of the one `declare const clax` and writes `await
clax.board.move(id, "done")`. Tags, checks, keys, effect limits and `@waits`
parking are what they are for a host. The format needs no change.

### Who answers a call: three providers

| Provider | The handler is | Good for | When nobody is there | Status |
|---|---|---|---|---|
| **Host** | A process holding the daemon's token | ClaxShell, Changeling | `unavailable`, or waits | built |
| **Open page** | A JavaScript function of the clax's page, in the browser of whoever has it open | What only the page knows: selection, canvas, what is on screen, asking the viewer | The run waits until that person opens the page again | built (step 8) |
| **Library** | A JavaScript file of the clax, run in the clax's library service, a sandbox apart from the model's script, calling `clax.db.*` | The clax's data rules: "move a card", "close a sprint" | Always there: it is a file | built (step 2) |

### The open-page provider

A **viewer** is whoever has the clax open; the **open page** is the clax's own
page running in their browser or Clax app. This provider answers a call with a
JavaScript function of that page. It is for what only the running page knows,
and it works only while someone has the page open.

```js
const bot = await claude.use('bot');     // null until declared and approved
bot?.serve({
  'board.selection': () => ui.selectedIds(),
  'board.ask': (q, choices) => ui.ask(q, choices),          // resolves when the viewer answers
});

button.onclick = async () => {
  const run = await bot.start('board/groomer', { ask: input.value });  // an agent, by name
  run.on('step', render);
  const outcome = await run.done;           // checked against the kind's result
};
```

The bridge carries the existing wire messages
(`crates/clax-surface/src/wire.rs`) over the artifact's own site, as it
carries `room` and `db`. Each open page is one registration, leased while it
is open, which the protocol already allows. A page that is closed mid-run is a
host that went away: reads answer `unavailable`, a `@waits` call parks the
run.

**Checked against the code before it was built** (what was built is in
`2026-12-01-claxbot-packs-step8-bot-capability.md`, "As built": a pages'
hub of its own beside the hosts', held in memory, with the site's `bot/*`
routes scoped to the artifact):

- The transport exists. The artifact's site API already acts as the owner's
  shell and adds the daemon's token for the owner
  (`crates/clax-server/src/routes/site_api.rs`), so the hub's long-poll
  `serve` works through it unchanged. Long-poll is much less change than a
  WebSocket.
- The work is identity. A registration records no registrant and no artifact,
  and the hub knows only "the token, so the owner". Passing a page's requests
  straight to `/api/bot/surfaces` would hand it joins into the owner's other
  artifacts' runs, the list of every registration, and any registration whose
  ID it learned. A page needs routes of its own, scoped to its artifact, and
  registrations need an artifact column.
- Pages need limits of their own. The 32 registrations and 8 of a name are
  shared with hosts and the oldest unconnected one is evicted, so a page that
  registered `shell`, or one clax open many times over, could push ClaxShell's
  host out.
- A reload fits: a registration stays connected for 15 s, and the bridge can
  keep its ID in `sessionStorage`.
- `sample` is the model for the approval gate and the grant, but not for the
  cap: ClaxBot's runs spend ClaxBot's key and credits per step, and a surface
  kind's run has no artifact to count against. A per-clax cap is a new meter,
  not `sample`'s.

### The library provider

```js
// packs/board/lib.js: runs in the clax's library service, never in a browser
export async function move(id, to) {
  const card = await clax.db.get('cards', id);
  if (!card || card.data.archived) throw clax.error('not_found');
  await clax.db.batch([
    { op: 'update', collection: 'cards', id, data: { column: to }, if_version: card.version },
  ]);
  return { id, title: card.data.title, column: to };
}
```

Shortened. The whole library, with the column's work-in-progress limit, is in
the Pack API reference, section 12.

**A clax's libraries run as a service the model's script calls: one sandbox,
the clax's library service, never the one running the model's script.**
Within one execution of a step's script, the first library call starts it,
holding every library of the clax the run binds, each loaded once as the ES
module `packs/<name>/lib.js`; every later call of any of them is served by it,
and it ends with the script execution. To the model's script,
`clax.board.move` is an ordinary host call that leaves its sandbox, as a call
to a host process does. The core checks the arguments against the surface
file and invokes the function in the service, where each pack's module has
its own `clax`, holding only what its `needs` binds (here, `db` on
this one artifact, as the viewer, at the viewer's level), and the host knows
which pack each call is of. **(owner, 2026-12-02)** This departs from
the design as first written, a fresh sandbox for every call, which
started an isolate for every call and every dependency call (record
f4f5209f; built in 7254d0826).

A library's memory is a cache, never the record: what it keeps in its module
is seen by its later calls while the service lives, and the service may start
again cold between any two calls (a step executed again, a new script
execution, a stop that took it down). What must last goes through `db`, and a
library gives the same answer whether or not it remembers earlier calls
(Pack API reference, 8.9).

| Isolation | Holds because |
|---|---|
| The library cannot call the run's other surfaces or see the model's globals | Its service was built with its packs' binds and nothing else |
| The model's script cannot tamper with the library, or reach `clax.db` through it when its agent's allow list leaves `db` out | They share no realm; the only way across is a checked call |
| No library reaches another clax's | A service holds one clax's libraries, for one run's person |
| One pack's `clax` is not another's | Each module is given its own; the host enforces each pack's `needs` on its calls. The packs of one clax share one realm, as one author's code: `needs` are a correctness aid between them, not a security boundary |
| A replayed step never runs the library again for a journaled call | The outer call's answer is journaled |

It needs no transport and no connected provider, so it is the form that works
on the hosted Worker. Its costs are a second sandbox per script execution and
a key scheme for the library's inner calls under the outer one.

**As built:**

- It is one more provider. The service is the sandbox contract's `Service`
  seam (`Sandbox::serve`, `crates/clax-bot-sandbox/src/lib.rs` and
  `src/service.js`), served by QuickJS on a thread of its own
  (`crates/clax-bot-js/src/service.rs`) and on the Worker by one dynamic
  Worker (`LoaderService`); a step holds one per clax (`StepServices`,
  `crates/clax-bot/src/library.rs`). A CPU, call or memory stop, a cancel
  or a watchdog takes it down, and the next call starts it cold. A
  publish-time case runs in a fresh service.
- The service is apart from the model's script: the prelude's `clax`
  namespaces are not frozen, so a model's script could tamper with a
  library loaded beside it.
- Replay holds. The outer call is journaled with its value, so after a park or
  a crash it is answered from the journal and the library does not run again.
  The library's inner calls have journal places outside the model's range.
  A crash partway through runs the library again, each inner call answered
  from its own row, which needs the library deterministic and pinned by
  hash.
- A library's results are checked against the surface, and its compute is
  charged on a line of its own pack's (`library.compute.<pack>`); a step's
  library calls run within what the step's script CPU limit has left.
- On the Worker the service is a second isolate, loaded from inside the
  script's host call. A step's chain is so at most two isolates: the
  script and its service. `LoaderSandbox` admits each load by a budget of
  the platform's ten dynamic Workers in flight
  (`crates/clax-worker/src/sandbox/budget.rs`), so that scripts cannot take
  every slot and wait on a service that cannot load; the Worker's own
  cases (`worker_a_script_and_its_library_service_take_two_isolates`,
  `worker_scripts_past_the_budget_wait_and_every_service_loads`,
  `crates/clax-worker/src/sandbox/checks.rs`) and the service conformance
  suite run through `LoaderSandbox`.
- A run of the clax's own kind binds its pack with the artifact taken from
  the binding's scope (step 7); thread runs on the clax's own artifact
  came first (step 3).
- A shim over the page's `db` would not do for a page that uses the library:
  the `db` capability shows no document version but
  `acquire`'s, has no batch, and writes with `lww: true`
  (`web/bridge/src/caps/origin-client.ts`), where `clax.db` pins `if_version`.
  The site API under it (`/_clax/api/docs…`) does return versions and take
  `if_version` and `docs:batch`, outside the contract. So the page is given the library's own data operations
  (section 5, "The page uses a pack").

The clax's own page may import the same file and call its functions, so a
function the page and the bot both need is written once, in a pack (section 5,
"The page uses a pack").

## 4. Agents: a kind is a shape, an agent is a file

Today a persona is a kind's doc comment, and a definition holds 64 kinds. A
hundred agents that all take "a task" and return "an outcome" do not need a
hundred shapes. Split the two:

|  | Kind | Agent file |
|---|---|---|
| Says | Request, message and result types | Words, allow list, model tier, limits |
| Lives in | The surface file | `packs/<pack>/agents/<name>.json`, one each: a JSON value checked against one schema |
| How many | A few | Hundreds; about 1 KB each |
| Changing one | Changes the surface's hash | Changes the pack's hash, never the surface's |
| In a run | What `finish` is checked against | A system block of its own after Clax's, recorded with the run's prompt pieces by name and hash |

```jsonc
// packs/board/agents/groomer.json
{
  "kind": "task",
  "allow": ["board.cards", "board.move", "board.columns.list"],
  "model": "quick",
  "limits": { "max_steps": 8 },
  "words": { "file": "groomer.txt" }
}
```

- **A structured value, not a document.** Every field is typed and an unknown
  field is refused. A publish with a bad agent file is refused, naming the
  field, so nothing invalid is stored. A run's start checks the model tier and
  the limits against this Clax's settings.
- **Words inline, or in a file of the pack.** `words` is the agent's paragraph
  of the prompt: text, or a relative path inside the agent's pack, never a
  URL, another pack or another clax. The validator resolves it, so a missing
  file fails the publish.
- **No code and no skills of its own.** An agent has its pack's operations,
  narrowed by `allow`; the code behind an operation is its pack's library.
  Skills follow the operations a run holds, and their text is data (section
  5).
- **It narrows and never widens.** Its `allow` joins the existing intersection
  (pack ∩ starter ∩ kind ∩ agent), and its limits sit within this Clax's.
- **It is published with its pack.** An agent file is part of the pack's
  hash. Agents made while the clax is in use, without a publish, are
  **variants**: documents that narrow a pack's agent (section 5).
- **Delegation is not built.** Agents would delegate with the fan-out the
  surfaces design describes, an operation that starts a child run and
  `clax.runs.wait`.

## 5. Packs: the unit of functionality

A **pack** is one directory of a clax that holds everything about one piece of
functionality: the operations, the code that answers them, the know-how for
using them, the agents built on them and the cases that prove them. A clax's
agents are made of packs and nothing else.

```text
packs/board/
  pack.json            // the manifest: the pack API version, what the pack needs, the page's operations
  surface.d.ts         // the operations, kinds and rules (section 3)
  lib.js               // the library: answers operations, in the clax's library service
  skills/
    wip-limits.json    // one skill: what it is about, and its text
    wip-limits.md
  agents/
    groomer.json       // one agent (section 4)
  cases/
    move-archived.json // a library test
    groom-dupes.json   // an eval
```

### Seven rules a pack keeps

| Rule | Held by |
|---|---|
| **1. Data, apart from one file.** Everything in a pack is a typed value, or plain text a typed value names, checked when written. The only code is `lib.js` | The validator; unknown fields are refused |
| **2. A pack starts with nothing.** Its library reaches only the collections its manifest's `needs` names | The library's host checks every call's collection against `needs`; it has no other operation |
| **3. A pack is part of the clax's source.** It needs no approval: a new run binds the pack of the clax's current version once its cases pass on this build | "A pack is part of the clax's source", below |
| **4. A pack widens no one's rights.** What it reaches, it reaches as the run's person, at that person's level | Its calls are Clax's own checked `db` operations |
| **5. Packs share no code.** A library sees neither the model's script nor another clax. A pack uses another pack only by a declared, checked call. The packs of one clax run in one realm, the clax's library service, as one author's code; each has its own `clax`. Packs may share collections, and the Inspect page shows which | The service is the clax's alone, apart from the model's script; the only way from one pack's operations to another's is a checked call |
| **6. A run keeps the pack it started with.** The pack is pinned by hash and its files are kept with the run | The run's binding and content |
| **7. One way to say each thing.** Operations and rules only in the surface, reach only in `needs`, an agent's words only in the agent, know-how only in skills | The layout is fixed; the manifest repeats nothing the layout or the surface says |

### The manifest

```jsonc
// packs/board/pack.json
{
  "clax_pack": "1.0",
  "needs": {
    "db": { "read": ["cards", "columns"], "write": ["cards", "columns"] }
  },
  "page": ["selection"]
}
```

| Field | Means |
|---|---|
| `clax_pack` | Required. The version of the pack API this pack is written against, as `major.minor` (below) |
| `needs.db` | The collections of this clax's documents the library may read and may write: exact paths, or a path with `*` for one whole segment. A name never implies what is below it, and never a viewer's private documents. Left out, the library can only compute |
| `data` | Optional whole number, raised by the author when the library changes the shape of what it stores ("A pack after its first day") |
| `page` | Operations the open page answers. An operation tagged `@waits` is the page's without being listed. Every other operation is the library's |
| `needs.packs` | The packs of this clax that the library may call, and which of their operations: `{"core": ["move"]}`. Left out, the library calls no other pack ("A pack depends on a pack", below) |

The manifest has no name and no description. The pack's name is its
directory's, which must be the surface's (`declare const board`); its
description is that constant's doc comment. The clax lists its packs once, in
`clax.json`: `{"bot": {"packs": ["board"]}}`.

### The pack API and its version

Every pack has a manifest, and every manifest says which version of the **pack
API** it is written against. The pack API is everything a pack's author relies
on Clax for:

- the layout of the directory and the shape of the manifest;
- the shapes of a skill, an agent and a case;
- what a library is given at run time: the `clax` object in its sandbox, its
  operations and their errors, and how its exports are called;
- the rules of this section that a pack can observe, such as what `needs`
  covers.

| Part | Changes when | A Clax that speaks 1.4 and meets it |
|---|---|---|
| **Major** (`2.0.0`) | A pack that was valid may stop being valid or behave differently: a field removed or given a new meaning, a library operation changed | Refuses a major it does not speak, naming those it does. It goes on serving every major it has shipped. A major is retired only when no unended run pins it; a run left on a retired major ends `failed`, `pack_api_retired` |
| **Minor** (`1.5.0`) | Something is added and nothing else changes: a new optional field, a new library operation, a new assertion in cases | Accepts 1.0 to 1.4 as they are. Refuses 1.5, since that pack may use what this Clax lacks, and says which Clax has it |
| **Patch** (`1.4.1`) | The words of the specification are corrected; no pack changes validity or behaviour | Not written in a manifest at all. A manifest names `major.minor`, so a correction to the specification never changes a pack's hash |

- **A pack is checked as the version it names,** not as the newest: a field
  added in 1.3 is an unknown field, and refused, in a pack that says 1.2. An
  author raises the version to use what is new.
- **The version is part of the pack's hash,** so a run pins it with the rest,
  and a library goes on being given the API it was written against for as long
  as that run lasts.
- **A Clax says what it speaks** where a host already asks what it can do: the
  versions of the pack API, beside `clax_surface`. `clax pack check` prints
  them.
- **This is not a version of the pack's own contents.** A pack's identity is
  its hash, which is what runs and test results name. A release number an author
  gives their own pack, to tell people which copy they have, would be a
  second, optional field with no meaning to Clax; it is left out until sharing
  packs needs it.

### Who answers an operation

| Answered by | For | Runs where | When nobody has the page open |
|---|---|---|---|
| The library | The pack's rules over its data | The clax's library service, the pack's own `clax` holding only `db.*` on the collections in `needs` | Works |
| The open page | What only the running page knows; asking the person | The browser of whoever has the clax open | The run waits, or the call answers `unavailable` |

- **One answerer each.** The library's static exports must equal the
  operations it answers; a pack whose code and surface have drifted does not
  publish. The library is written as a module and Clax turns it into the
  function body the sandbox runs.
- **A library's memory is a cache, never the record,** so a journaled
  answer never hides state: what must last goes through `db`. A library's
  own calls are journaled under the call that caused them, and a replayed
  step never runs the library twice (section 3).
- **`db.collections()` lists only what `needs` names.**
- **A library call makes at most one write, and that write is
  all-or-nothing.** The library reads what it needs, then sends one
  `clax.db.batch` of sets, updates and deletes, each pinned to the version it
  read. Either every one lands or none does, so a failure can never leave half
  a change. Two runs moving the same card cannot both win: the second gets
  `conflict`, which the library passes on as its own error and the model's
  script may try again. The library never retries by itself. The journal
  records the batch as one entry, so a replay cannot apply part of it. The
  store's batch works this way and is safe to repeat under one operation
  ID, which the daemon assigns (a ClaxBot call's is
  `bot:<run>:<step>:<seq>`, `crates/clax-store/src/bot_runs.rs`); no
  outside caller can supply one.
- **A batch guards only the documents it writes.** A document the call read
  and did not write may change before the batch lands. A rule over several
  documents, such as a column's limit over its cards, therefore holds only
  when every call that could break it writes one document they all share,
  pinned. The example's `move` writes the target column for this reason (Pack
  API reference, section 12). The store has no pin on a document a batch does
  not write, and none on a collection; both are work for later.
- **Fifty writes is the ceiling.** A change to more than 50 documents, such as
  closing a large sprint, cannot be one call: the model's script makes
  several, and each is all-or-nothing by itself.
- **In the owner's own runs the clax's document rules do not narrow the
  library,** since the owner meets every level. There, `needs` is the only
  limit, which is why a person can read it on the Inspect page.

### The page uses a pack

A pack is not only for runs. An application that wants a function for itself
and for the bot moves it into a pack, and its page calls the pack's library
directly. **(owner)**

```js
const board = await claude.pack('board');      // null where packs are not available
card.ondrop = async () => {
  try { render(await board.move(card.id, column.id)); }
  catch (e) { if (e.code === 'conflict') reload(); else show(e.message); }
};
```

- **It is the same file.** `claude.pack('board')` loads `packs/board/lib.js`
  from the version the page is, and gives back its operations as functions. No
  copy of the function lives in the page.
- **It has the same data operations.** In the page the library's `clax` holds
  what it holds in a run: the four reads, which carry versions, and one
  pinned, all-or-nothing `db.batch`. So a rule the function keeps for the bot,
  it keeps for a person's click. The store and the artifact's own site already
  serve such batches (`docs:batch`); the page's `db` type does not expose
  them, and this does.
- **It runs as the viewer, in the page.** No sandbox, no journal and no run:
  it is the page's own code, with the viewer's rights under the clax's
  document rules, as any script of the page is.
- **The page keeps its `db`** for reading and live updates.
- **The pack is advice to the page, not a wall.** A page can still write a
  pack's collections with its own `db`, last writer wins. An author keeps a
  rule by sending every write through the pack.

### A pack depends on a pack

A pack may use other packs of the same clax, so a small pack can hold the
application's core functions and others build on it.

```js
// packs/sprints/pack.json
{
  "clax_pack": "1.0",
  "needs": {
    "db": { "read": ["sprints"], "write": ["sprints"] },
    "packs": { "board": ["cards", "move"] }
  }
}

// packs/sprints/lib.js
export async function start(id) {
  const cards = await clax.board.cards();        // a checked call to the other pack
  …
}
```

- **A dependency is a call, not an import.** `clax.board.cards()` is the call
  a model's script would make: checked against `board`'s surface, answered by
  `board`'s library in the same library service, reaching only what
  `board`'s `needs` names. Packs still share no code.
- **It is declared, and reads like an allow list:** which packs, and which of
  their operations. Only operations a library answers; a library never waits
  on a page.
- **No cycles,** and one chain of calls passes through at most four
  libraries, the levels the call journal's places hold (`PLACE_LEVELS`, `crates/clax-pack/src/manifest.rs`;
  deeper is refused at publish, `dependency_too_deep`). A dependency's call
  is served by the same library service and loads nothing more.
- **One write a call still holds.** A call to another pack's operation that
  writes is the calling library's one write.
- **An agent still has its own pack's operations only.** A dependency widens
  what a library may call, never what an agent may.

### A pack is part of the clax's source

A pack is part of the source of the clax, no different from its page's
`lib.js` or `app.js`: it needs no approval, and nothing treats a version
whose only changes are under `packs/` differently from any other version.
There are no pack states. **(owner, 2026-12-02)** This departs from the
design as first written, where a person approved each new pack hash
before it came into force (records 0062784c, 3bfbe995; built in
07aee21c7). Two facts remain, and both are plain:

- **The pack in the clax's current version.** A new run (a thread run, a
  run of a pack's agent, a page's registration, an eval) binds it, and only
  once its cases have passed on this build of Clax: failed here, the start
  is refused `tests_failed`; not yet passed here, `tests_inconclusive`:
  while its suite, started once in the background when no result is kept
  here, runs, or, once kept inconclusive, until its cases are fixed and the
  pack published again ("Cases", below). This rule is the
  owner's **(owner, 2026-12-02;** record 809b61dd**)**. A version whose
  pack fails its tests is never published at all.
- **An older version's pack that an unended run started with.** A run pins
  the pack hash it started with and keeps using it until it ends, so
  publishing never kills a run parked on the old pack. A run on an older
  hash whose `data` is lower than the current version's pack's may read and
  may not write (Pack API reference, 9.4).

- **What a run holds.** A thread run holds every operation the pack's
  library defines; a pack's own agents hold what their `allow` names; page
  operations are answered by the page. **(owner, 2026-12-02;** record
  21897867**)**
- **What the store records at publish,** per version and pack, is what
  binding needs, derived from the version's files: the library's
  operations, the hashes of the packs it depends on, and the pack's file
  texts by hash (`cases/` excluded).
- **Checked on every call:** may the run's person still reach the clax?
  Narrow their share of it, and the next call of a run in flight, parked or
  not, answers `forbidden`. Answers already journaled stay: they are what
  happened.
- **What a person can read.** The Inspect page lists each pack of the
  current version (its hash, its cases' result on this build and whether
  it binds, its needs, operations, dependencies and files, and the agents
  and skills its files define) and each older pack unended runs still use;
  its Files part compares any file between two versions, so a pack's change
  is read as an ordinary file diff (`GET /api/artifacts/<id>/packs`,
  `docs/contract.md`).
- **An older hash stays reachable.** What a page serves is always the
  current version; for a run on an older hash the store keeps that hash's
  recorded files (`pack_texts`) until no version carries the hash.

### Skills

```jsonc
// packs/board/skills/wip-limits.json
{
  "description": "How to move cards without breaking a column's work-in-progress limit.",
  "about": ["board.move", "board.cards"],
  "text": { "file": "wip-limits.md" }
}
```

- **A skill is about operations.** A run that holds one of them has the
  skill's name and description in its prompt, fixed when the run is made. A
  run without them never hears of it. Giving an agent `board.move` gives it
  the know-how for `board.move`.
- **It is named by its pack and its file,** `board/wip-limits`, as an
  agent is, so two packs' skills never collide. **(owner, 2026-12-02;**
  record 6c8f5f28**)**
- **Its text is read on demand** with one core operation,
  `clax.skills.read(name)`, and it is **data**, as a document is. A skill
  informs; it does not command. What a run may do is already fixed by the
  operations it holds, so the text needs no standing, and no new kind of
  instruction is added to ClaxBot.
- **Rules that must bind** go where they bind today: the surface's doc
  comments, which are in the prompt from the start.
- **A pack has a bounded number of skills** (the environment's limit, not
  ClaxBot's), so the listing is bounded for every run, thread runs included.

### Agents

An agent file (section 4) belongs to one pack and is named through it:
`board/groomer`. It has that pack's operations, narrowed by `allow`, and its
`kind` is one of the pack's kinds, so its result has a type. It is part of the
pack's hash, so a new or changed agent is a new version of the pack, tested
as any is. In the first version an
agent uses its own pack only; an agent that composes several is a later
addition.

### Agents made while the clax is in use: variants

The first thing asked for was a clax that creates its own agents. A pack's
agents change only with a published version, so an agent written while the
clax is in use needs a lane that needs no publish and widens nothing. A
**variant** is that lane: a document that names a pack's agent and can only
**narrow** it.

```jsonc
// the document clax:agents/triage-mine
{
  "base": "board/groomer",
  "allow": ["board.cards"],
  "model": "quick",
  "limits": { "max_steps": 4 },
  "words": "Only look at the Backlog column. Never move cards out of Done."
}
```

| Field | Rule |
|---|---|
| `base` | An agent of a pack. Never another variant, so variants do not chain |
| `allow` | The run has the base's operations that these patterns also name. A pattern that matches nothing of the base refuses the start |
| `model`, `limits` | No higher than the base's |
| `words` | Text of a bounded size, never a reference to a file |
| Anything else | Refused. A variant cannot add an operation, a skill, a kind or code |

- **It needs no publish,** because it can only do less than its base, which
  the clax's published source defines. It needs no tests, and changes no
  hash.
- **It lives in one reserved collection,** `clax:agents`, where Clax validates
  every write from any writer and stores nothing invalid. Who may write there
  is the clax's own document rules.
- **Its words are never in the system prompt.** They go in the request
  message, before the request, as data; the system prompt is Clax's block
  and the base agent's words. A run is declared exactly the operations it
  holds (2185a5013), so every variant of one agent that holds what its
  base holds, on one model tier, shares one cached prompt, which the agent
  files of section 4 cannot; a variant that narrows its operations has a
  declaration, and so a cached prefix, of its own
  (`crates/clax-bot/src/prompt.rs`, `System`). This departs from the
  design as first written, which declared the base's operations to every
  variant and answered a call to one it did not hold `forbidden`. Which
  skills a narrowing variant is told of is open (`open-decisions.md`).
- **Its words are data, in every run.** They are shown to the model as a
  description someone wrote, and can steer a run only within its base,
  since the run holds only the base's operations, narrowed. No
  writer's words are an instruction, the run's own person's included, so Clax
  needs no record of who wrote a variant.
- **A run pins a variant by copying it:** its bytes and their hash are kept
  with the run when it starts, so a later edit never reaches a run in flight.
  If the base has changed so that the variant no longer fits it, the start is
  refused; a variant is never narrowed further in silence.
- **An agent may make agents.** A run that may write to `clax:agents` may
  write a variant, and, once starting a child run is built, start it. The
  child acts as the same person with at most the parent's operations, and its
  words are data, so a run cannot turn its own text into an instruction by
  writing it down and starting it. Runs that start runs stop at depth and
  breadth limits the environment sets.

### What a run is bound to

Clax does not define a long-lived agent. It gives the levels of state such an
agent is built from, and a person or a pack composes them. The names are the
owner's (section 9).

| Level | Lives for | Written by | Written how | Status |
|---|---|---|---|---|
| **A script's own variables** | One script | That script | Ordinary JavaScript | built |
| **Run state**, the global `state` | One run, from script to script | The run | Plain assignment, committed with each step | Pull request 144 (`docs/superpowers/specs/2026-11-19-claxbot-browser-design.md`, section 17, on its branch), not merged |
| **Long-lived state**, with a name | From run to run, until it is deleted | Any number of runs at once | Transactions over parts of it | new |
| **Documents** | Until they are deleted | Any number of runs, and the page | Pinned batches, through a pack | Section 5 |

```js
// the page starts a run on the long-lived state named "triage"
const run = await bot.start('board/groomer', { ask }, { kept: 'triage' });

// in the model's script
state.page = await clax.browser.open();          // run state: gone when the run ends

const seen = kept.seen ?? [];                    // long-lived: read as it was when this script began

await kept.update('seen', seen => [...(seen ?? []), card.id]);     // one part

// several parts, all or nothing: claim the next card from a queue other runs share
const [, claims] = await kept.update(['queue', 'claims'], ([queue, claims]) => {
  const [next, ...rest] = queue;
  return [rest, { ...claims, [next]: me }];
});
```

#### Long-lived state

- **It is the kind of object run state is.** What it may hold, the report of
  anything that could not be kept, and how it is shown are as pull request 144
  defines them for `state`. A run started on a named state reads it; a run
  started on none has no long-lived level.
- **Its parts are its top-level members,** each with a version of its own. A
  deeper change is a change to the member that holds it.
- **A script reads a snapshot.** `kept.seen` is the value committed when the
  script began. What other runs commit meanwhile shows in the next script, or
  in what `update` answers.
- **It is written only by transactions.** `kept.update(parts, fn)` gives `fn`
  the committed values of the parts named and replaces them with what it
  returns, together or not at all. Plain assignment to `kept` throws: a second
  way to write is where lost updates come back.
- **A conflict is retried, never reported and never lost.** If another run
  committed one of those parts in between, `fn` runs again on the fresh
  values. It can, because it must be synchronous: it cannot make a call or
  wait on anything. It has no count of tries of its own: each try is two
  calls, and when the script's own call limit cannot cover another, the update
  rejects `conflict`.
- **A transaction commits at the call,** not at the end of the step, and is
  journaled as any call is. A step executed again gets the recorded answer,
  and the write does not happen twice.
- **Any number of runs may be on one state at once.** Runs that touch
  different parts never meet. Runs that touch the same part take turns, and so
  can coordinate: the queue above hands each card to exactly one run.
- **It has no limits of its own.** A part is as large as run state may be (64
  KiB), a transaction takes as many parts as one batch of the store, each
  part counts as a document against the clax's quota, and a state's parts
  together hold no more than one whole read of the store returns (32 MiB).
- **It needs no new storage.** A part with a version is a row, and a
  transaction over several is the store's pinned batch, which is already
  all-or-nothing and safe to repeat under one operation ID.

#### Both levels

- **A run has both.** Run state is for what should not outlive the run, such
  as a browser page; long-lived state is for what later runs, or other runs
  now, need.
- **Neither is a document, and the page reads neither.** They are ClaxBot's,
  shown to people with handles redacted. A builder who wants the page to show
  something has a pack write a document.
- **Either may hold a capability, and holding one gives nothing.** A handle
  carries its own conditions, checked at every call; a browser page's names
  the run that opened it, so another run that finds it is refused. Authority
  passes between runs by a grant, never by being stored.
- **Starting a run on a named state takes a right.** A run starts with
  none, as with everything else. As built, the right is `clax-db` `write`
  at level `admin` on the clax, every state of it (`Store::check_kept_in`,
  `crates/clax-store/src/people.rs`); whether it becomes a right of its
  own is open (section 9, "Open"). A child run, once built, may be started
  on a state only if its parent could be.
- **A run records the state it was started on,** beside its artifact, version
  and packs.
- **A pack's library has neither level.** Its module's memory is a cache
  while its library service lives, never the record (section 3).

The Pack API reference, section 13, has the exact rules: names, limits, the
transaction's steps and its refusals.

**A long-lived agent, built from these:** a name for a long-lived state, an
agent file or variant that says what it does, and the documents its pack
keeps. One per card is one name per card. Agents that work together share a
state, or parts of one. None of this is a kind of object Clax has to know.

### Cases: tests and evals

| Tier | A case is | Model | Runs | In the first version |
|---|---|---|---|---|
| **1. Library test** | An operation, its arguments and the documents before; the result or error, and the documents after | None | `clax pack test`, and in every publish that carries the pack | Yes |
| **2. Eval** | An agent, a request and fixture documents; what must be true at the end | Yes: it spends | On demand | No; built since, on fixture scopes (step 9) |
| **3. Replay** | A script recorded from a run on purpose | None | When the surface or library changes | No |

```jsonc
// packs/board/cases/move-archived.json   (a library test)
{
  "test": "board.move",
  "documents": { "cards": { "c1": { "title": "Old", "column": "Done", "archived": true } } },
  "args": ["c1", "Doing"],
  "expect": { "error": "not_found", "documents": "unchanged" }
}
```

- **A version is published only when its packs pass.** A publish that carries
  a pack runs that pack's library tests. If one fails, the publish is refused,
  naming each failing case with what was expected and what came back, and
  whoever published, ClaxBot or any other agent, fixes the pack and publishes
  again. Until then the previous version stays current, page and pack
  together, so the clax keeps working and its page never runs against a pack
  from another version. **(owner)**
- **Where the tests run.** A publish request has 120 s (`publish_timeout`,
  `crates/clax-http/src/state.rs`), which is not a setting. `clax_core::publish::validate`
  sees only the files sent and can reach no sandbox, so the tests run in
  `clax-server`, around every way a version is made (the publish route,
  ClaxBot's `draft.publish`, restore, fork, drafts and push), over the whole
  tree with carried files included.
- **A test that runs out of compute is inconclusive, never failed.** Only an
  assertion that does not hold is a failure. An inconclusive test is run once
  more; if it still cannot be decided the publish is refused as inconclusive
  and says why, and the person may publish it anyway. So a busy machine can
  delay a publish and can never fail a pack. The compute limit, and how long a
  publish may spend on tests, are the environment's.
- **Results are kept by pack hash, pack API version and Clax build,** since a
  library's behaviour depends on all three. A hash that returns finds its
  results again.
- **A test runs on a scratch document store** seeded from the case, never on
  the clax's documents.

**Evals** rest on a **fixture scope**, a run whose pack is bound over a
scratch store instead of an artifact. An eval
run binds the pack of the clax's current version as any new run does; it runs in a lane of its own, so it never queues with the
person's real runs; it is never listed among their claxen; and it is paid for
by whoever asked for it.

```jsonc
// packs/board/cases/groom-dupes.json     (an eval)
{
  "eval": "board/groomer",
  "request": { "ask": "Tidy the backlog." },
  "fixture": "fixtures/backlog.json",
  "page": [{ "op": "board.selection", "answer": [] }],
  "expect": {
    "result": { "moved": { "min": 1 } },
    "documents": [{ "collection": "cards", "where": { "column": "Backlog" }, "count": 7 }],
    "calls": { "never": ["board.archive"] },
    "cost": { "steps": { "max": 6 } }
  },
  "trials": 5, "pass": 4,
  "tiers": ["quick", "default"]
}
```

Page answers are a list matched in order, or by arguments. A model's run is a
sample, so a case says how many trials and how many must pass. Its checks are
exact and none asks a model's opinion. Cost is asserted in steps, which do not
move when prices do; run at each tier, a case says the cheapest tier at which
an agent still passes.

### What is checked when a pack is written

A publish that carries a pack is refused, naming the file and the field,
unless all of this holds. Each is decidable from the files alone.

| Of | Checked |
|---|---|
| The manifest | It is there; `clax_pack` is a `major.minor` this Clax speaks; no field unknown to that version; each `needs` path is well formed; each pack in `needs.packs` is a pack of this clax, each operation named is one its library answers, and the dependencies form no cycle |
| The surface | Reads as a surface; its name is the directory's, is not reserved, and is not another pack's |
| The answerers | Each operation is the library's or the page's, never both, never neither; the library parses, and its static exports equal its operations |
| Skills | Each names operations that exist; its text is there and within its size; the pack is within its skill count |
| Agents | The kind exists; each `allow` pattern matches an operation of the pack |
| Cases | Arguments and requests are of the surface's types; fixtures read |

| Not knowable from the files | Checked |
|---|---|
| The tests pass | By the publish, which runs them before it accepts the version |
| The pack's cases passed on this build | When a new run binds it |
| The person may reach its collections | On every call |
| The agent's model tier exists here, and its limits sit within this Clax's | When a run starts: they are this instance's settings, not the file's |
| There are credits | At every step, as today |

### How a pack reaches a run

A pack **binds as a host's surface binds**: a binding with a scope,
settings and an allow list, served by a provider, which here is the library.
It is not a registration in the hub that hosts use. That hub holds 32
registrations in memory, 8 of a name and 16 unended runs each, and frees room
only by dropping one that is not connected; packs that never disconnect would
fill it and lock ClaxShell out. A pack's binding is resolved from what the
store recorded for the version at publish and the pinned files, has no lease, and is limited per clax by the
environment.

| The run is | It gets | Built in |
|---|---|---|
| ClaxBot's own thread run on the clax, started by a comment | Every operation the pack's library defines, and their skills, beside `clax.files` and `clax.db` **(owner)** | Step 3: the pack binding and the library provider |
| A run of a pack's agent, started through the API (`POST /api/artifacts/<id>/agent-runs`) | The agent's operations and nothing of Clax's own | Step 7: a run of a pack's kind on its clax's artifact |
| The same, started by the open page | The same | Step 8: the `bot` capability and its page-scoped routes (section 3) |

- **In a thread run the pack is advice, not a wall.** The model's script
  already holds `clax.db` on the same clax and can go around the library. The
  pack gives ClaxBot the right way to do a thing and the know-how; it does not
  stop the wrong way. The isolation in rule 5 starts to matter with runs that
  do not hold `db`, which is every run of a pack's own agent.
- **A pack in a thread run has words of its own in ClaxBot's prompt,** a
  section apart from a joined host's surface, which is described as acting
  outside Clax on the person's private data: that would be false for a
  library that writes the clax's own documents.
- **A name that meets a host's** (a pack `shell` on a clax ClaxShell joins)
  drops the pack's binding alone, never the host's. Packs count toward the
  surfaces a run may hold, and a clax with more packs than that does not
  publish.
- **A run records the artifact, the version and each pack's hash,** and the
  pack's files are kept in the run's content, as a surface's text is, so a
  parked run resumes after the clax is republished.
- **What a reader of the run sees is Clax's own view,** not a host's: each
  pack operation's name and outcome and, under it, what the library did:
  its inner calls (each one's arguments in short, a collection or path,
  never a value), its logs and its compute. A reader of the clax sees the
  inner calls' operations and outcomes alone, and the library's logs
  follow the step's own logs (0c2ddcc1f). A host's binding
  hides a run from its readers entirely, which would be less than thread
  runs show.
- **Which packs bind is fixed by name order,** never by the order anything was
  read.
- **This changes one row of the surfaces design,** which says a surface a page
  declares joins no other run. A pack joins its own clax's thread runs, as
  part of the clax's source. This design amends that row.

### A pack after its first day

| When | What happens |
|---|---|
| A version is published without a pack, while runs of it are parked | Those runs keep the hash they started with and finish on it. No new run binds it |
| The clax is deleted | Its unended runs are stopped in the delete's transaction, its evals' runs among them **(owner, 2026-12-02;** record d5595141, built in d893e6e61**)** |
| A new library changes the shape of the documents | The manifest carries a number, `data`, that the author raises when the stored shape changes. Hashes with an older number may then read and may no longer write, so a run parked on the old library cannot write the old shape over the new. Such a run fails its next write and cannot finish |
| A pack's hash changes, or returns to an earlier one | Test results are kept per hash; a hash that comes back finds its own |
| Clax itself is upgraded | Results are kept per build, since a library's behaviour depends on it, so nothing binds a pack until its suite has passed on the new build: the first start that needs it starts the suite in the background and is refused `tests_inconclusive` meanwhile. A pack that fails on the new build binds into no new run until a passing version is published, and the clax's other packs bind as before **(owner, 2026-12-02;** record 81731f38**)**. This departs from the design as first written, where a new build ran every pack's tests before it served anything |

**What a pack's author sees.** In their own runs: each library call with its
arguments, its inner calls, anything the library logged and, on an error, the
failing line of `lib.js`. For a failing library test: the case, what was
expected, what came back, and the documents' difference. A reader of someone
else's run sees operation names and outcomes only, the library's inner
calls' among them.

### Sharing packs between claxen

A pack is a directory, so it is copied, never linked. The copy is this clax's
own, part of its source like any file copied into it, and is published and
tested here at its own hash. Where a copy came from is recorded by Clax when it
copies, outside the pack's files, where the pack cannot claim an origin it
does not have. Nothing a run needs lives in another clax. `clax pack add` is a
convenience for later; copying the directory by hand is the same thing.

### Not in a pack

- **Hooks and commands.** A pack cannot change what Clax or ClaxBot does
  around a run.
- **A dependency on another clax,** or on a pack of one. A pack depends only
  on packs of its own clax.
- **Imports.** A library imports nothing, from the application or from another
  pack.
- **Reaching the web.** A library has no prior context to fetch from, and
  fetching spends.
- **Text read during a run that counts as instruction.**
- **A model judging an eval.**
- **Viewers other than the owner** (on a hosted Clax, the clax's maker).
  They wait on what section 7 says they wait on. A hosted Clax is not
  among these: it runs packs as a person's own Clax does, the clax's maker
  in the owner's place **(owner, 2026-12-02;** record 89f286ee**)**, which
  departs from the design as first written, where hosted waited.

### Build order

|  | Step | Done when | Size |
|---|---|---|---|
| 1 | The format and its static validator; `clax pack check` (a new crate `clax-pack` over `clax-core` and `clax-surface`, taking `oxc_parser` directly, since `clax-commands` may not depend on `clax-bot-sandbox`) | The board pack of the Pack API reference reads, and thirty broken ones are each refused with their reason | Medium |
| 2 | The library provider: the clax's library service, `needs` enforced, results checked, its own compute line; `clax pack test` | The board pack's library tests pass from the command line, and a library that reads a collection outside `needs` is refused | Large |
| 3 | The pack binding: a new run binds the current version's pack; thread runs on the clax hold its operations; ClaxBot's words for a pack | A comment to ClaxBot on a clax with a pack moves a card through the pack; narrowing the person's share of the clax makes the next call `forbidden` | Large |
| 4 | The page uses a pack: `claude.pack`, with the library's data operations in the page; dependencies between packs | The board's page moves a card through the pack, and of two tabs moving one card the second gets `conflict`; a second pack calls `board.move` | Large |
| 5 | Skills: listed by operation in the prompt, read as data | A run with `board.move` is told of `wip-limits`; a run without it is not | Medium |
| 6 | Tests in the publish: a version is accepted only when its packs pass | A publish with a failing test is refused with the failing cases, and the previous version stays current | Medium |
| 7 | A run of a pack's kind on its clax's artifact (`bind`); agents by name with a model tier and limits per run; a run started on a long-lived state | The owner's agent starts `board/groomer` on `quick`, and that run cannot touch `clax.db` except through the pack | Large |
| 8 | The `bot` capability and the open-page answerer | The page starts an agent and answers `board.selection` | Large |
| 9 | The fixture scope, then evals | `clax pack eval board` says which cases pass at which tier | Large |

Every step is built; each step's plan says, in its "As built" section,
how the code departs from this table. Steps 1 to 5 are a first version
that is useful by itself: the owner's clax
carries a pack, its page and ClaxBot both use it, and its library is tested.
Replays, `clax pack add` and agents over several packs come after step 9, if
at all.

**Before step 1, an experiment that needs no change to Clax:** a sidecar. A
100-line process with the daemon's token registers `board`, serves it, and
relays calls to the page through documents the page watches. It proves the
page-side API on one real clax. It was never built, and steps 1 to 8
made it unneeded. What limited it: the run
has no artifact and so no `clax.db`; it acts as the owner on the owner's key;
the page must be open, with 30 s for a call's round trip; a document holds 256
KiB where a result may be 1 MiB; nothing makes the relay exactly-once.

### What the code had for cases before step 1

Steps 2, 6 and 9 built the library tests' and the evals' missing parts;
replays are not built.

| For | Already in the product | Missing |
|---|---|---|
| Library tests | The fake provider and host, the conformance suites, argument checks and the deterministic sandbox are public, not test-only. `clax bot surface check` and `convert` exist | A provider that runs JavaScript: none does today. A case format and a runner. There is no in-memory document store, so a test needs a real scratch store |
| Evals | The typed `finish` result; prompt pieces computed and never stored | A fixture scope, a runner and a results store |
| Replays | Each script's code is stored with its step; the clock and random seed are fixed; answers are journaled | A call's arguments (only their hash is kept), the documents as they were, and the journal itself after 24 hours |

## 6. What makes hundreds cheap

| Cost | Why it is near zero | Status |
|---|---|---|
| **Defining an agent** | A variant is a 1 KB document: no registration, no process, no publish. An agent file is as small, and is published with its pack | Built (step 7) |
| **An agent that exists and is idle** | Nothing runs. A waiting run is a parked row: no driver, no sandbox, no charge | Built before this design |
| **Starting one (input tokens)** | A small saving, not the main one. Agents with the same kind result, operations, model and limits can share a cached prefix of about 1,500 tokens for a 10-operation surface: roughly $0.10 against $0.44 for a hundred starts | Built: an agent's run sends Clax's block, then the agent's words in a second block, each with a breakpoint (`crates/clax-bot/src/prompt.rs`, `System`) |
| **Each turn** | Code mode: one script makes many calls, and the model reads only what the script returns. A hundred operations cost a declaration once, not a schema per tool per turn | Built before this design |
| **The model** | Most of a hundred agents are small. `model: quick` per agent, as `sample`'s `model_tier` has | Built: model and limits per run from the agent file |
| **Answering calls** | One library service per script execution answers every library call of it; an open-page call is one message each way | Built (steps 2 and 8) |
| **Many at once** | Kinds of agent and live runs are different numbers. A clax may have 300 agent files and three runs | Not built: live agent runs are capped at the hub's 16 per registration, not a per-clax cap in `clax.json` |

**Checked against the code before step 1:**

- The smallest way in is an optional `agent` part of the start message, beside
  the starter's `allow`. It needs no new registration and no new surface hash.
  A model per run, the `quick`, `default` and `complex` settings and caps in
  each run's binding exist already.
- A toolset alone does not give a shared prefix. The `finish` tool carries the
  kind's result schema and comes first in the cache order, and caches are per
  model, so three tiers split it three ways.
- The case for agent files is therefore not tokens. It is the 64-kind and 64
  KiB limits, a new surface hash for every new persona, and a model and limits
  per agent.
- A run did not record its prompt pieces by name and hash. Every run now
  writes them at its first turn (`Store::set_run_pieces`,
  `crates/clax-bot/src/run.rs`).
- Words sent with each start are a new trust path: today a prompt's words are
  fixed when the host registers. A variant's words are therefore data (section
  5). The same question applies to files as well as documents once a page is
  the starter.

## 7. Authority: a run starts with nothing

Under the zero-capability rule a page-started run has no ability until a grant
gives it one. As built, `bot` is served to the clax's owner alone (on a
hosted Clax, its maker; anyone else is refused `owner_only`), a page's run
spends its starter's credits, and a clax whose author would pay is
refused at start, `author_pays_unavailable`; the table is the design for
other viewers.

| Ability | Granted by | Note |
|---|---|---|
| The clax's own open-page operations | Nothing more than serving them | They are the page calling itself in that viewer's browser. They widen nothing |
| `clax.db` on this clax | Each pack's own `needs`, at the hash the run binds, for the collections it names (section 5); at the viewer's level, by the clax's own db rules | The library's only way to data |
| `clax.web` | Declared and approved, like `net` | Spends |
| Spending on a model | The clax's author decides who pays, and declares it: the author's own budget for the clax's viewers, or each viewer's own credits. A viewer is told that a run will spend their credits, and consents, before any are spent: once per app, as `sample` asks it, under a cap. Either way a daily cap per clax applies, which is a new meter (ClaxBot's runs spend ClaxBot's own key and credits, not `sample`'s) | Both are grants. When the author pays, the author's budget stands behind strangers' requests, so it needs a cap per viewer as well |
| The clax's files, draft and threads | Never, from a page-started run | A clax is edited through ClaxBot's thread runs, started by a comment, never by a run its page starts |
| Joining other runs; other claxen | Never | As the design says: "It may join other runs: none" |

The clax declares its packs and limits in `clax.json`; each pack's reach is
its manifest's `needs` (section 5).

## 8. Why not `sample` with tools?

A clax can already build an agent in the open page: `sample` takes up to 16
tools (`MAX_TOOLS`, `crates/clax-sample/src/request.rs`) and the page runs the
loop. That is the baseline, and for a one-shot helper it is enough.

|  | `sample` + tools, loop in the open page | `bot`, loop in ClaxBot |
|---|---|---|
| Survives the page being closed | No | Yes: parks, or runs on with a library |
| Calls per model turn | One tool call each | A script of many |
| Tool results | All go to the model | Stay in the sandbox unless returned |
| Writes applied once | The page's problem | A key per call, journaled |
| Typed result, steps, audit, stop | The page's problem | The run's record |
| Waiting a day for a person | No | `@waits` |
| Viewers other than the owner | No | By design, with a grant |

## 9. Decisions

### Settled

Each of these had one answer that the rest of the design depends on, or that
costs nothing in safety. Those marked **(owner)** are the owner's; the others
are the design's and are written above as if so.

| Question | Answer | Because |
|---|---|---|
| Is an agent a kind, or a file over a kind? | A file | A kind per persona makes every new persona a new surface hash, and runs into the 64-kind limit |
| May Clax run a clax's own JavaScript server-side? | Yes, in a sandbox apart from the model's script **(owner)**: one library service for the clax's libraries, which the step's script calls as it would a service, started by its first library call and ended with the script execution; a library's memory is a cache, never the record **(owner, 2026-12-02)** | ClaxBot already runs scripts a model wrote, in the same sandbox with more operations. A library has only `db` on the collections its `needs` names. It is also the only provider that needs no one connected. A sandbox per call, which this answer first read the decision as, started an isolate for every call and every dependency call; one service per script execution starts at most one (record f4f5209f) |
| Does a pack need approval? | No. A pack is part of the clax's source, no different from its page's files, and a version whose only changes are under `packs/` is a version like any other. There are no pack states: a new run binds the pack of the clax's current version, and a run keeps the hash it started with until it ends **(owner, 2026-12-02;** records 0062784c, 3bfbe995**)** | Approving what the clax's own source says, apart from the rest of that source, protected nothing the publish does not, and made every pack change wait for a click. The design as first written had an approval and states; step 3 built them and 07aee21c7 removed them |
| When does a new run bind a pack? | When its cases have passed on this build of Clax: else `tests_failed`, or `tests_inconclusive` while its suite runs or once it is kept inconclusive **(owner, 2026-12-02;** record 809b61dd**)** | A library whose behaviour on this build is unknown runs no model's calls |
| What happens after a Clax upgrade? | Nothing binds a pack until its suite has passed on the new build; the suite starts in the background when a start needs it **(owner, 2026-12-02;** record 81731f38**)** | The same rule as any new build: a library's behaviour depends on it |
| Do packs run on a hosted Clax? | Yes: a hosted Clax is the primary target, and on it the clax's maker stands where the owner stands on a person's own Clax **(owner, 2026-12-02;** record 89f286ee**)** | The design as first written left hosted for later; a native daemon in hosted mode and the Worker both run packs |
| Are a variant's words ever the person's own instruction? | No. Always data | It loses nothing in safety, and needs no record of who wrote what, which Clax does not keep |
| How do the page and the pack share functions? | Packs stay pure; the page and other packs depend on them | A pack imports nothing. The page calls a pack's library directly, with the library's data operations, and a pack calls other packs of its clax by declared, checked calls. **(owner)** |
| Who pays when the viewer is not the owner? | The author decides | The author declares whether their own budget or the viewer's credits pay. A viewer is told before their credits are spent. **(owner)** |
| May a clax's agent edit the clax itself? | No | A run the page starts reaches the clax's data and never its files, so it cannot change the clax's source. Edits keep one path, a comment to ClaxBot. **(owner)** |
| What are the levels of state called, and how does a script reach them? | Two globals: `state` for the run, `kept` for the long-lived, and a start option `kept` | The two levels are written differently, by assignment and by transactions, so two names also say which rules apply; pull request 144's `state` stays as it is **(owner)** |
| Are packs the unit, and is "pack" the name? | Yes, and yes | One directory gives one thing to validate, pin on a run, copy and test. The name: **(owner)** |
| Must a pack's library tests pass? | Yes: a version is published only when its packs pass | A failing publish is refused and whoever published fixes it; the previous version stays current, page and pack together. After a Clax upgrade a pack that fails binds into no new run until fixed. **(owner)** |
| May a clax's packs join ClaxBot's own thread runs on that clax? | Yes, with every operation the pack's library defines **(owner, 2026-12-02;** record 21897867**)** | It is the first use and needs no page code. It amends the surfaces design, which says a surface a page declares joins nothing |
| How is a skill named? | By its pack and its file: `board/wip-limits` **(owner, 2026-12-02;** record 6c8f5f28**)** | It reads as an agent's name does and never collides |
| Are `draft.publish`'s test refusals codes a script can read? | Yes: it declares `@throws tests_failed @throws tests_inconclusive` **(owner, 2026-12-02;** record e439166a**)** | A script decides by code |
| Does deleting a clax stop its runs? | Yes, every unended run of it, in the delete's transaction **(owner, 2026-12-02;** record d5595141**)** | A run that outlives its clax would find no documents and still spend |
| Which pack does an eval run? | The pack of the clax's current version, bound as any new run binds it (`no_pack` when there is none) **(owner, 2026-12-02;** record 5971a225**)** | There is no other hash to evaluate once packs have no approval |
| Are packs shared by copying? | Yes, with no live link between claxen | A copy is published and tested here at its own hash and cannot change under a run. A fix upstream reaches no one until they take it |
| Does a pack carry a version of its own contents? | Not yet | Its identity is its hash. A release number can be added as an optional field when sharing needs it |
| Are run-time agents variants? | Yes | It is the only form found that needs no publish and widens nothing. A clax that wants an agent with new operations asks for a new pack version |
| Is a library held to one all-or-nothing write a call? | Yes, enforced | Half a change becomes impossible and replay stays simple. A lint would let a careless library corrupt its own data |
| Is a batch that guards only what it writes enough? | Yes, for the first version | A rule over several documents is kept by writing one shared document, pinned. Pins on unwritten documents and on collections are store work that can follow |
| May a raised `data` number stop writes from runs pinned to an older library? | Yes | A parked run that cannot finish is better than an old shape written over a new one |

### Open

**The right that lets a run be started on a long-lived state.** As built,
it is the existing `clax-db` `write` at level `admin` on the clax, every
state of it at once (`Store::check_kept_in`,
`crates/clax-store/src/people.rs`); a right of its own, naming the state,
would change the rights vocabulary. Who may delete a state, and what a
delete does to the runs on it, are open too. These and the rest of what
is open are in `2026-11-30-claxbot-packs/open-decisions.md`.

### Related, outside this design

`sample` refused a call that offered more than 16 tools (`MAX_TOOLS`,
`crates/clax-sample/src/request.rs`), a number with no rule behind it. The
owner decided to bound what a tool costs instead **(owner)**: every tool's
definition together (its name, its description and its input schema as sent)
is at most the limit the input already has (`MAX_PROMPT_BYTES`, 64 KiB), and
the contract's `limits().tools.maxCount` is derived from that budget. It is a
change to `sample`, not to packs, made on a branch of its own
(`sample-tool-bytes`), not merged into this one, where `MAX_TOOLS` is
still 16.

## 10. What is missing

|  | Missing | Why it matters | Next |
|---|---|---|---|
| 1 | **A rule over several documents is the author's to keep.** A batch guards only what it writes (section 5) | A pack exists to keep its data's rules, and a library that forgets the shared write keeps them only when nothing else runs | Accepted for the first version; pins on unwritten documents are store work for later |
| 2 | **The pack is advice to the page.** A page can still write a pack's collections with its own `db`, last writer wins | A rule holds for a person's click only where the author sent the write through the pack | Accepted for the first version |
| 3 | **An agent cannot be held to one object.** `allow` narrows by operation, so a run for one card may still move any card | "One agent per thing" is safe only if each can touch only its thing | Not designed |
| 4 | **Long-lived state borrows run state's rules,** which are pull request 144's and not merged: its part bounds (64 KiB, 64 levels) are run state's figures | If run state changes before it lands, the long-lived level's bounds change with it | Follow that pull request |

Two rows of the first version of this table are gone: the reference was
untried (step 1's validator now reads it, `clax pack check`), and the
later parts had not been checked against the code (every step is now
built, and each plan's "As built" section says where the code departs).

## Sources

Read for this design:
`docs/superpowers/specs/2026-11-10-claxbot-surfaces-design.md`;
`docs/contract.md` ("ClaxBot surfaces", "Sample protocol", "Approving
capabilities", "Room protocol"); `crates/clax-bot/src/clax.d.ts` and
`clax.prompt.md`; `crates/clax-bot-sandbox/src/lib.rs`;
`crates/clax-surface/src/limits.rs`; and, for run state, section 17 of
`docs/superpowers/specs/2026-11-19-claxbot-browser-design.md` on the branch
of pull request 144. The `bot` capability, `claude.pack`, agent files,
variants, the open-page and library providers and long-lived state were
proposals when this design was written; they are built on this branch,
and the reference gives their exact form.
