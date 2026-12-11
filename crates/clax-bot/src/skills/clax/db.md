# db: what a page keeps

`db` is the clax's own store of JSON documents at slash-separated paths
(`drinks/negroni`, `data/users/<id>/notes/n1`), shared by every viewer
and live: a page that listens sees other viewers' writes as they land.
Choose it for anything the page must remember: lists people add to,
votes, settings, a game's state. Browser storage is no substitute: it is
one browser's, and may be gone.

## Declare it

```json
{"contract": "clax@1.0", "capabilities": {"db": {}}}
```

in `clax.json`. It needs no approval. Your own `clax.db.*` operations
reach the same documents, so you can seed them while you build (they
take effect at once and are not undone with the draft).

## A minimal page

```js
const db = (await clax.db.available) ? clax.db : null;
if (!db) {
  list.textContent = "Saving is off here.";
} else {
  const drinks = db.collection("drinks");
  drinks.orderBy("name").onSnapshot((snap) => {
    list.replaceChildren(...snap.docs.map((d) => {
      const li = document.createElement("li");
      li.textContent = d.data().name;
      return li;
    }));
  });
  addButton.onclick = () => drinks.add({ name: nameInput.value });
}
```

- `db.collection(path)`: `add(data)`, `doc(id)`, `where(field, op,
  value)`, `orderBy(field, dir)`, `limit(n)`, `get()`, `onSnapshot(f)`.
- `db.doc(path)`: `get()`, `set(data)` (the whole document), `update(data)`
  (the fields given), `delete()`, `onSnapshot(f)`.
- A page's writes are last-writer-wins. Where two viewers may change the
  same document at once and a rule must hold (a limit, a count), keep
  the rule in a pack's library: ClaxBot's runs write through it, pinned
  to what it read (guide `clax/packs`).

## Who reads and writes what

By default every viewer reads shared documents, everyone who may
interact writes them, and each viewer's `data/users/<id>/` is private
to them (`user.id()`, with `{"user": {}}` declared, gives the ID). To
change that, declare rules by path, each the lowest level that may read
or write there and below:

```json
{"capabilities": {"db": {"rules": [
  {"path": "", "read": "view", "write": "admin"},
  {"path": "data/users/{self}", "write": "interact"}
]}}}
```

Levels, lowest first: `public` (a visitor to a site open to the world),
`view`, `interact` (a viewer who entered a name), `admin` (the person's
own browser), `owner` (agents and scripts with the token, never a
browser: use `admin` for "only the person").

## Limits and mistakes

- At most 5000 documents per artifact.
- A document is a JSON object, at most 32 levels deep and 256 KiB.
- Rules that break the format are refused at publish
  (`invalid_capabilities`, naming the rule).

## Checking the work

`clax.draft.check()` checks the page. Read back what you seeded with
`clax.db.get` or `clax.db.list`, and make the page render a clear state
when `db` is `null`.
