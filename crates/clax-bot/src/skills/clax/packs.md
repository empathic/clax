# Packs: a clax with its own agent

A pack gives a clax its own ClaxBot agent: a model that works with tools
over the clax's documents, which the page starts and whose answer it
shows. It is the way to put a model in a page. When a person asks for
an AI, an assistant, a chat or an agent in their clax, build a pack with
an agent and start it from the page with `bot`:

- it works on every Clax: the hosted Worker serves no `sample` to pages,
  and a Clax with no `sample` key set up serves none either;
- an agent's runs are kept with their steps and calls, shown to the
  person and metered on ClaxBot credits, where a `sample` call keeps
  nothing but the day's spend;
- an agent reads and writes the clax's documents through its library,
  under the rules the library keeps.

Use `sample` (guide `clax/sample`) only when the person asks for it by
name, or for a one-shot rewrite of text the page holds, with no tools
and no documents, and only where your prompt says this Clax serves it.

## Where it works

On a person's own Clax and on a hosted one. Whoever answers for the
clax approves `bot`, and it is served to them alone: on
a person's own Clax its owner, on a hosted Clax the page's maker. A run
the page starts acts as whoever starts it and is paid from their
ClaxBot credits. The line under "What a page can do" in your prompt says
which Clax this is.

## The files

A pack is a directory `packs/<name>/` of the clax, listed in
`clax.json`. `<name>` is one lowercase word (`^[a-z][a-z0-9]*$`), not a
reserved name (`clax`, `db`, `files`, `draft`, `threads`, `web`,
`skills`, ...).

- `pack.json`: the Pack API version, the collections the library reads
  and writes (`needs.db`), the shape version of what it stores (`data`),
  and the operations the open page answers (`page`).
- `surface.d.ts`: the pack's tools, as typed operations, and its kinds
  (`interface Kinds`: what a run of an agent is asked and answers). Each
  operation has a doc comment ending in exactly one of `@read`, `@write`,
  `@effect`, and one `@throws <code>` for each error it may throw.
- `lib.js`: the library, one `export async function` for each operation
  the page does not answer, named as the operation (a namespaced one by
  `export { f as "ns.op" }`).
- `agents/<agent>.json`, with its words in a `.txt` or `.md` file beside
  it: the agent's kind, the operations it may use (`allow`), a model tier
  (`quick`, `default`, `complex`), limits, its words, and who may start
  it (`start`, optional).
- `skills/<skill>.json` (optional): know-how for runs that hold the
  operations it is `about`.
- `cases/<case>.json`: library tests. Each calls one library operation
  on a store seeded from `documents` and says what it must answer
  (`result` or `error`) and what the store must hold after (`documents`,
  or `"unchanged"`).

## A complete pack

A bartender that recommends drinks from the clax's own menu. Every file
below is needed; together they pass Clax's checks and their cases.

#### `clax.json`

```json
{"capabilities": {"db": {}, "bot": {}}, "bot": {"packs": ["bar"]}}
```

#### `packs/bar/pack.json`

```json
{
  "clax_pack": "1.0",
  "needs": { "db": { "read": ["drinks"], "write": ["drinks"] } },
  "data": 1
}
```

#### `packs/bar/surface.d.ts`

```ts
/** A bar's menu. A drink's ID is a short lowercase name. */
declare const bar: {
  /** Every drink on the menu. @read */
  menu(): Promise<Drink[]>;
  /** Adds a drink to the menu. @write @throws exists @throws conflict */
  add(id: string, name: string, recipe: string): Promise<Drink>;
};
interface Drink {
  id: string;
  name: string;
  recipe: string;
}
interface Kinds {
  /**
   * A guest's order or question, in their words.
   * @allow bar.*
   */
  order(request: Order): Reply;
}
interface Order {
  ask: Instruction;
}
interface Reply {
  reply: string;
}
```

#### `packs/bar/lib.js`

```js
// Every document of a collection, following the pages of db.list.
async function allDocs(collection) {
  const docs = [];
  let cursor = null;
  do {
    const page = await clax.db.list(collection, cursor === null ? {} : { cursor });
    docs.push(...page.docs);
    cursor = page.next_cursor ?? null;
  } while (cursor !== null);
  return docs;
}

export async function menu() {
  const docs = await allDocs("drinks");
  return docs.map((d) => ({ id: d.id, name: d.data.name, recipe: d.data.recipe }));
}

export async function add(id, name, recipe) {
  if ((await clax.db.get("drinks", id)) !== null) {
    throw clax.error("exists", `there is already a drink ${id}`);
  }
  // The call's one write: a set of a document that is not there yet.
  await clax.db.batch([{ op: "set", collection: "drinks", id, data: { name, recipe } }]);
  return { id, name, recipe };
}
```

#### `packs/bar/agents/bartender.json`

```json
{
  "kind": "order",
  "allow": ["bar.menu"],
  "model": "quick",
  "limits": { "max_steps": 6 },
  "words": { "file": "bartender.txt" }
}
```

Left out, `start` is `"owner"`: only whoever answers for the clax (and
their agents) starts the agent. `"start": "interact"` lets anyone the
clax's db rules put at `interact` or above start it as themselves, on
their own credits; the levels are a db rule's: `public`, `view`,
`interact`, `admin`, `owner`. The page's `bot` is still served only to
whoever answers for the clax: others start it through Clax's API or
their agents.

#### `packs/bar/agents/bartender.txt`

```text
You are Mo, the bartender. Read the menu with bar.menu() and answer the
guest's order in a sentence or two: recommend drinks from the menu only,
and say plainly when nothing on it fits.
```

#### `packs/bar/cases/menu.json`

```json
{
  "test": "bar.menu",
  "documents": { "drinks": { "negroni": { "name": "Negroni", "recipe": "Gin, Campari, vermouth" } } },
  "expect": { "result": [{ "id": "negroni", "name": "Negroni", "recipe": "Gin, Campari, vermouth" }] }
}
```

#### `packs/bar/cases/add-new.json`

```json
{
  "test": "bar.add",
  "args": ["mojito", "Mojito", "Rum, lime, mint, soda"],
  "expect": {
    "result": { "id": "mojito", "name": "Mojito", "recipe": "Rum, lime, mint, soda" },
    "documents": { "drinks": { "mojito": { "name": "Mojito", "recipe": "Rum, lime, mint, soda" } } }
  }
}
```

#### `packs/bar/cases/add-existing.json`

```json
{
  "test": "bar.add",
  "documents": { "drinks": { "mojito": { "name": "Mojito", "recipe": "Rum" } } },
  "args": ["mojito", "Mojito", "Rum, lime"],
  "expect": { "error": "exists", "documents": "unchanged" }
}
```

## The page

`index.html` starts the agent and shows its answer. The page must work
when `bot` is `null` (not yet approved, or a viewer it is not served
to): say why instead of failing.

```js
const bot = await window.claude?.use("bot");
askButton.onclick = async () => {
  if (!bot) { out.textContent = "The bartender is off until ClaxBot agents are approved for this clax in Clax."; return; }
  out.textContent = "Mixing an answer...";
  try {
    const run = await bot.start("bar/bartender", { ask: question.value });
    const { reply } = await run.done;
    out.textContent = reply;
  } catch (e) {
    out.textContent = `The bartender could not answer (${e.code}).`;
  }
};
```

- `bot.start("<pack>/<agent>", request)` starts a run as the viewer;
  `request` is the kind's request type (`Order` above). `run.done`
  resolves the kind's result (`Reply`) or rejects with `code` `gave_up`,
  `stopped`, `cancelled` or `failed`; `run.on("step", f)` reports progress.
- `bot.serve({"bar.op": handler})` answers the operations `pack.json`
  lists in `page` (and every `@waits` one) for the viewer's runs: call it
  before `start` when the agent uses one.
- `await claude.pack?.("bar")` gives the page the library itself
  (`await bar.menu()`, `await bar["ns.op"]()`), as the viewer, with no
  model and no approval. Use it to show and edit the data; it needs `db`
  declared.

## The rules a library keeps

- Pure: it computes from its arguments and `clax.db`. No `import` (a
  library loads nothing), no `fetch`, no timers, no DOM; `Date` is frozen
  and `Math.random` seeded in a run.
- It keeps nothing between calls that it needs: the clax's libraries run
  as one service while a step's script runs, so what a module keeps may be
  there at the next call, or gone (the service starts again cold at any
  call). Treat it as a cache: what must last goes through `clax.db`, and a
  call answers the same whether or not the library remembers earlier
  ones.
- It reads only the collections `needs.db.read` names and writes only
  those `needs.db.write` names, with at most one `clax.db.batch` a call.
  An update or delete in the batch pins the `if_version` it read; another
  write first makes it `conflict`.
- It fails with `throw clax.error(code, message)`, `code` one of the
  operation's `@throws`.
- Exports are exactly the library's operations, each an
  `export async function` (no `export default`, no `export const`).

## Checking the work

`clax.draft.check()` checks the page, not the pack: the pack is checked
when the draft is published. `clax.draft.publish()` then runs every
case of a new or changed pack before the version is made: the call waits
until they have run (it may take long; the script goes on when it is
answered), then answers `{version}`, or is refused with:

- `invalid`: a file breaks the Pack API; the message names the file, the
  place and the code (`invalid_name`, `library_module` for an `import`,
  `missing_export`, `unexpected_file`, ...). Fix that file first.
- `tests_failed`: a case failed; the message names each case with what
  was expected and what came back. Fix the library or the case.
- `tests_inconclusive`: a case could not be decided here: it ran out of
  CPU or memory twice, or the suite ran out of time before it started.
  Nothing accepts it: the version is not published. Fix the case or the
  library so the case passes quickly, and publish again.

The pack is part of the clax: it takes effect with the version that
carries it, once its cases pass, and that version publishes only when
they pass. What
the page declares, `bot` among it, waits for the person to approve it in
Clax: after the publish, tell them to approve it. A run the page starts
is paid from the credits of whoever starts it; `{"bot": {"pays":
"author"}}` is refused at start.
