# Packs: a clax's own operations

A pack gives a clax typed operations over its documents, with a library
that keeps the rules those documents depend on (a limit, a count, a
state a card may not leave). Every ClaxBot run on the clax holds every
operation its packs' libraries define, on `clax.<pack>`, and calls them
as you call `clax.db`: as the person the run acts for, over this
artifact's documents. Build a pack when a clax's data has rules that
more than one writer must keep, or when the same change is made again
and again and should be made the same way each time.

## The files

A pack is a directory `packs/<name>/` of the clax, listed in
`clax.json`'s top-level `packs`. `<name>` is one lowercase word
(`^[a-z][a-z0-9]*$`), not a reserved name (`clax`, `db`, `files`,
`draft`, `threads`, `web`, `skills`, ...).

- `pack.json`: the Pack API version, the collections the library reads
  and writes (`needs.db`), the shape version of what it stores (`data`),
  and the operations the open page answers (`page`).
- `surface.d.ts`: the pack's operations, typed. Each has a doc comment
  ending in exactly one of `@read`, `@write`, `@effect`, and one
  `@throws <code>` for each error it may throw.
- `lib.js`: the library, one `export async function` for each operation
  the page does not answer, named as the operation (a namespaced one by
  `export { f as "ns.op" }`).
- `skills/<skill>.json` (optional): know-how for runs that hold the
  operations it is `about`, read with `clax.skills.read("<pack>/<skill>")`.
- `cases/<case>.json`: library tests. Each calls one library operation
  on a store seeded from `documents` and says what it must answer
  (`result` or `error`) and what the store must hold after (`documents`,
  or `"unchanged"`).

## A complete pack

A bar's menu, whose drinks are never added twice. Every file below is
needed; together they pass Clax's checks and their cases.

#### `clax.json`

```json
{"contract": "clax@1.0", "capabilities": {"db": {}}, "packs": ["bar"]}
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

## In a run

Once a version carrying the pack is published and its cases have passed
on this Clax, every new ClaxBot run on the clax holds its operations:
`await clax.bar.add("mojito", "Mojito", "Rum, lime")`. A run binds the
pack at the hash its version carried, so a version published while it
goes on changes nothing it calls. A pack whose cases have not passed here
is left out of new runs, and the run's prompt names it with why. An
operation the pack's manifest gives the open page (`page`) is
`unavailable` to a run.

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
- Its compute is charged to the person the run acts for, on the pack's
  own line (`library.compute.<pack>`).

## Checking the work

`clax.draft.check()` checks the page, not the pack: the pack is checked
when the draft is published. `clax.draft.publish()` then runs every
case of a new or changed pack before the version is made: the call waits
until they have run (it may take long; the script goes on when it is
answered), then answers `{version}`, or is refused with:

- `invalid`: a file breaks the Pack API; the message names the file, the
  place and the code (`invalid_name`, `library_module` for an `import`,
  `missing_export`, `unexpected_file`, ...). Fix that file first.
- `check_failed`: a case failed; the message names the pack's check
  (`packs:<pack>`). Run the cases again in your head against the
  library, then fix the library or the case.
- `check_inconclusive`: a case could not be decided here: it ran out of
  CPU or memory twice, or the suite ran out of time before it started.
  Nothing accepts it: the version is not published. Fix the case or the
  library so the case passes quickly, and publish again.

The pack is part of the clax: it takes effect with the version that
carries it, and that version publishes only when its cases pass. It
needs no approval.
