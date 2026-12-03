# Pack API 1.0: reference

Status: proposal. Nothing here is built. This document specifies what the
design `docs/superpowers/specs/2026-11-30-claxbot-packs-design.md`, section 5
("Packs: the unit of functionality"), describes by example, so that an author can write a valid pack
from it alone and an implementer can write the validator and the library
runtime. Where the design is silent this document decides, and section 14
lists every such decision with the alternative.

This text is Pack API 1.0. A manifest names a version as `major.minor` only
(`"clax_pack": "1.0"`). Patch numbers belong to the specification's text: a
correction of these words is published as text revision 1.0.1, 1.0.2 and so
on, never changes what a pack means, and never appears in a manifest, so it
never changes a pack's hash or asks for approval again.

Terms. A *clax* is a page Clax hosts (plural *claxen*). A *pack* is one
directory of a clax holding one piece of functionality: a surface, the code
that answers it, skills, agents and cases. Everything in it is data, typed
values and the plain text they name, apart from one file of code, `lib.js`.
A *surface* is a set of typed operations and request kinds written in the
`.d.ts` notation of `crates/clax-surface/src/lib.rs` ("The `.d.ts`
notation"). An *operation's dotted name* is the surface's name, then its
namespaces and its own name, joined by `.` (`board.columns.list`); its *name
below the surface* leaves the surface's name out (`columns.list`), as the
manifest notation writes it (`crates/clax-surface/src/lib.rs`, "Operations
are listed flat"). A *variant* is a document that narrows one of a pack's
agents (section 6).

The *environment* is the Clax instance's settings. Every size and count below
is the environment's setting, with the default given; none is compiled into
ClaxBot. A pack valid under one environment's settings may be refused under
smaller ones.

Throughout, "refused with `code`" names the stable code of section 11.

---

## 1. The directory layout

### 1.1 Where packs live

A clax lists its packs once, in `clax.json`, and each pack is the directory
`packs/<name>/` of the clax:

```json
{ "bot": { "packs": ["board"] } }
```

`bot.packs` is an array of pack names, each once. Every name listed has a
directory `packs/<name>/`, and every directory directly under `packs/` is
listed. A directory that holds no file, at any depth, is not part of a
clax's packs (a publish carries files, not directories; section 10 says the
same of the hash): a listed pack whose directory holds no file has none
(`missing_pack`), and an empty directory is neither refused nor listed. A
publish checks a clax's packs only when `bot.packs` lists one: a clax whose
`clax.json` lists none (no `bot`, or an empty `bot.packs`) has no packs, and
its `packs/` directory, if any, is its page's own files. `clax pack check`,
asked of a directory, checks it as written. The other members of
`clax.json` are not part of the Pack API, but `clax.json` must be one a
publish takes (`clax_core::manifest::read` and the capabilities'
validator), or the check refuses it (A1).

### 1.2 Inside a pack

```text
packs/<pack>/
  pack.json              fixed name, required
  surface.d.ts           fixed name, required
  lib.js                 fixed name; required exactly when the library answers an operation
  skills/                fixed name, optional
    <skill>.json         one skill per file; the file's name is the skill's name
    <text files>         referenced by a skill's "text": {"file": ...}
  agents/                fixed name, optional
    <agent>.json         one agent per file; the file's name is the agent's name
    <text files>         referenced by an agent's "words": {"file": ...}
  cases/                 fixed name, optional
    <case>.json          one case per file; the file's name is the case's name
```

Fixed: `pack.json`, `surface.d.ts`, `lib.js`, and the three directories
`skills/`, `agents/`, `cases/`. Free: the names of skills, agents and cases,
and the names and subdirectories of referenced text files.

- **Entries.** Every file directly in `skills/`, `agents/` or `cases/` whose
  name ends in `.json` is an entry: a skill, an agent or a case. A `.json` file
  anywhere else in the pack, other than `pack.json`, is refused
  (`unexpected_file`).
- **Referenced text files.** Every other file under `skills/`, `agents/` or
  `cases/`, at any depth, is a text file that an entry of the same directory
  references (sections 4 and 5). Its name ends in `.md` or `.txt`. A text file
  no entry references is refused (`unexpected_file`). In 1.0 cases reference
  no files, so `cases/` holds only entries.
- **Nothing else.** A file at the pack's root other than the three fixed ones,
  a directory at the root other than the three fixed ones, and any file or
  directory whose name starts with `.` are refused (`unexpected_file`). A pack
  holds regular files only: a symbolic link or any other file that is not
  a regular file is refused (`unexpected_file`), not followed, and its pack
  has no hash. A directory that holds no file is not part of the pack.
- **Paths.** Every segment of every path in a pack is made of ASCII letters,
  digits, `_`, `-` and `.`, does not start with `.`, and is at most 64 bytes;
  a path has at most 8 segments below the pack's directory. Anything else is
  refused (`unexpected_file`).
- **Text.** Every file of a pack is UTF-8 text with no byte-order mark, no
  carriage return (U+000D), no control character other than tab (U+0009) and
  line feed (U+000A) (`not_text`), and no character that shows nothing or
  changes the direction of text, as `clax_surface::hidden` decides
  (`crates/clax-surface/src/lib.rs`, "The checks", the table of code points),
  and no line separator or paragraph separator (U+2028, U+2029), at which
  JavaScript ends a line though an editor may show it going on, so that a
  `//` comment would end there and the code after it run
  (`hidden_character`). This holds for `lib.js` and the JSON files as much as
  for the text files: what a model or a library reads is what a reviewer sees.

### 1.3 Name grammars

| Name | Grammar | Longest | Other rules |
|---|---|---|---|
| Pack | `^[a-z][a-z0-9]*$` (one lowercase word) | 64 bytes | Equals the surface's name (`declare const <name>`). Not a reserved name: `clax`, `core`, `rules`, `runs`, `content`, or a top-level namespace of Clax's own surface (`artifact`, `artifacts`, `files`, `draft`, `db`, `threads`, `web`), as `clax_surface::Reserved::of` computes them (`crates/clax-surface/src/check.rs:71-97`), with `core` and `rules` from `PROMPT_PREFIXES` (`check.rs:27`); not a name a run's step keeps a field under (`STEP_FIELDS`, `check.rs:41`); not a JavaScript reserved or strict-mode word (`check.rs:976-986`). These are the surface crate's own rules for a host's surface name (`lib.rs`, "The checks"), applied to the directory. |
| Skill | `^[a-z][a-z0-9]*(-[a-z0-9]+)*$` | 59 bytes | The file `skills/<name>.json`. |
| Agent | `^[a-z][a-z0-9]*(-[a-z0-9]+)*$` | 59 bytes | The file `agents/<name>.json`. An agent is named through its pack: `board/groomer`. |
| Case | `^[a-z][a-z0-9]*(-[a-z0-9]+)*$` | 59 bytes | The file `cases/<name>.json`. |

A skill's, an agent's or a case's name is at most 59 bytes because its file,
`<name>.json`, is one path segment, at most 64 bytes (1.2): 64 less the 5 of
`.json`. A longer name is refused `invalid_name`, not `unexpected_file`.

A file name that breaks its grammar is refused (`invalid_name`).

### 1.4 File references

A skill's `text` and an agent's `words` may name a file: `{"file": "<path>"}`.
The path is relative to the directory of the entry that holds it
(`agents/groomer.json`'s `"groomer.txt"` is `agents/groomer.txt`), uses `/`
between segments, follows the path rules of 1.2, never contains `.` or `..` as
a segment, never starts with `/`, and ends in `.md` or `.txt`. It may name a
subdirectory (`"words/groomer.txt"`). A path that breaks these rules is
refused (`invalid_reference`); one that names no file of the pack is refused
(`missing_reference`). Several entries may reference one file.

### 1.5 Environment settings that bound a pack

| Setting | Default | Refusal |
|---|---|---|
| Packs in one clax | 7 (the joined surfaces a run binds, `crates/clax-bot/src/joins.rs:31-33`) | `too_many_packs` |
| `pack.json`, each skill and agent file | 64 KiB | `too_large` |
| Each case file | 1 MiB | `too_large` |
| `surface.d.ts` | 64 KiB (`clax_surface::Limits::file_bytes`) | `too_large` |
| `lib.js` | 256 KiB | `too_large` |
| Patterns in `needs.db.read`, and in `needs.db.write` | 64 each | `too_large` |
| Skills in one pack | 32 | `too_many_skills` |
| Agents in one pack | 1024 | `too_many_agents` |
| A skill's `description` | 256 bytes | `too_large` |
| A skill's text, inline or in its file | 16 KiB | `too_large` |
| An agent's words, inline or in their file | 16 KiB | `too_large` |
| A variant's words (6.2) | 4 KiB | `too_large`, at write |
| Refusals one check reports | 64 | (the report says how many files' refusals it leaves out) |
| How deep the arrays and objects of a JSON file of a pack nest | 128 (what `serde_json` reads from text by default) | `invalid_json` |

---

## 2. `pack.json`

The manifest. It says which version of the Pack API the pack is written
against, what the library may reach, which shape of stored data the library
writes, and which operations the open page answers. It has no name and no
description: the pack's name is its directory's (and the surface's), its
description the doc comment of the surface's `declare const`.

### 2.1 Fields

| Field | Type | Required | Left out, it means | Rules |
|---|---|---|---|---|
| `clax_pack` | string | yes | | The Pack API version, `major.minor` (2.3). |
| `needs` | object | no | `{}`: the library reaches no documents, calls no other pack, and can only compute | Members: `db` and `packs`. |
| `needs.packs` | object | no | `{}`: the library calls no other pack | Each key is the name of another pack of this clax; its value is an array of names below that pack's surface, each once: the operations of that pack this library may call (8.10). |
| `needs.db` | object | no | The library reaches no documents | Members: `read`, `write`. A pack whose `read` or `write` names any pattern needs the clax's `clax.json` to declare the `db` capability (`"capabilities": {"db": {…}}`), without which the clax's site refuses every document call (`missing_capability`). |
| `needs.db.read` | array of strings | no | `[]` | Collection patterns (section 3) the library may read: `db.collections`, `db.list`, `db.get`, `db.query`. Each pattern once. |
| `needs.db.write` | array of strings | no | `[]` | Collection patterns the library may write, through its one `db.batch` a call (8.6). Each pattern once. Writing does not include reading: a collection the library both reads and writes is listed in both. |
| `data` | whole number | no | `0` | The version of the shape of what the library stores, from 0 to 2,147,483,647. The author raises it when the library changes that shape. A hash whose `data` is lower than the in-force hash's may read and may not write (9.4). |
| `page` | array of strings | no | `[]`: the page answers only the `@waits` operations | Names below the surface of operations the open page answers. Each names an operation of the surface (`unknown_operation`), once (`duplicate_entry`), and not one tagged `@waits`, which is the page's without being listed (`page_lists_waits`). |

Every object in `pack.json` refuses a member the table does not name
(`unknown_field`), judged by the version the pack names (2.3). Every member is
given once (a JSON text that repeats a key is refused, `invalid_json`). `null`
is not "left out": a member whose value is `null` is refused
(`invalid_field`).

Who answers each operation follows from `page`: an operation tagged `@waits`,
or listed in `page`, is the open page's; every other operation is the
library's. So no operation has two answerers or none.

### 2.2 JSON Schema

The schema says the shape. The rules it cannot say (which versions are
spoken, private paths, operations that exist) are the validator's, in
section 11.

```json
{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "$id": "urn:clax:pack-api:1.0:pack",
  "title": "pack.json, Pack API 1.0",
  "type": "object",
  "required": ["clax_pack"],
  "additionalProperties": false,
  "properties": {
    "clax_pack": {
      "type": "string",
      "pattern": "^(0|[1-9][0-9]{0,8})\\.(0|[1-9][0-9]{0,8})$"
    },
    "needs": {
      "type": "object",
      "additionalProperties": false,
      "properties": {
        "db": {
          "type": "object",
          "additionalProperties": false,
          "properties": {
            "read": { "$ref": "#/$defs/patterns" },
            "write": { "$ref": "#/$defs/patterns" }
          }
        },
        "packs": {
          "type": "object",
          "propertyNames": { "pattern": "^[a-z][a-z0-9]*$", "maxLength": 64 },
          "additionalProperties": {
            "type": "array",
            "uniqueItems": true,
            "items": {
              "type": "string",
              "maxLength": 1024,
              "pattern": "^[A-Za-z_$][A-Za-z0-9_$]*(\\.[A-Za-z_$][A-Za-z0-9_$]*)*$"
            }
          }
        }
      }
    },
    "data": {
      "type": "integer",
      "minimum": 0,
      "maximum": 2147483647,
      "default": 0
    },
    "page": {
      "type": "array",
      "uniqueItems": true,
      "items": {
        "type": "string",
        "maxLength": 1024,
        "pattern": "^[A-Za-z_$][A-Za-z0-9_$]*(\\.[A-Za-z_$][A-Za-z0-9_$]*)*$"
      }
    }
  },
  "$defs": {
    "patterns": {
      "type": "array",
      "uniqueItems": true,
      "items": {
        "type": "string",
        "maxLength": 1000,
        "pattern": "^(\\*|(?!\\.\\.?(/|$))[A-Za-z0-9_.~:@+-]{1,200})(/(\\*|(?!\\.\\.?(/|$))[A-Za-z0-9_.~:@+-]{1,200})/(\\*|(?!\\.\\.?(/|$))[A-Za-z0-9_.~:@+-]{1,200})){0,7}$"
      }
    }
  }
}
```

### 2.3 `clax_pack`: the version of the Pack API

`clax_pack` is the version of the Pack API the pack is written against, not a
version of the pack's contents (a pack's identity is its hash, section 10). It
is two numbers in decimal, `major.minor`, without leading zeros, each at most
nine digits. Three parts (`"1.0.0"`), a suffix (`"1.0-rc"`) or a number in
place of a string is refused (`invalid_version`), and the message says to
write `major.minor`.

A Clax speaks a set of majors, and for each the highest minor it has. A Clax
that implements this text speaks major 1 up to minor 0. A Clax compares a
pack's version with what it speaks so, in this order:

1. **Major.** A major the Clax does not speak is refused
   (`unsupported_version`), and the message names the versions it speaks. A
   Clax goes on serving every major it has shipped. A major is retired only
   when no unended run pins it; a run left on a retired major ends `failed`
   with the reason `pack_api_retired`.
2. **Minor.** Within a spoken major, a minor at or below the highest it has is
   accepted as it is. A higher minor is refused (`unsupported_version`), since
   the pack may use what this Clax lacks; the message says which minor this
   Clax has and that a Clax speaking `major.minor` is needed.

What each part means:

| Part | Changes when | Where it is written |
|---|---|---|
| Major (2.0) | A pack that was valid may stop being valid or behave differently: a field removed or given a new meaning, a library operation changed. | In the manifest |
| Minor (1.5) | Something is added and nothing else changes: a new optional field, a new library operation, a new assertion in cases. | In the manifest |
| Patch (1.4.1) | The words of the specification are corrected; no pack changes validity or behaviour. | In the specification's text only, never in a manifest |

A pack is checked as the version it names, not as the newest the Clax speaks:
a field added in 1.3 is an unknown field, and refused, in a pack that says
1.2. An author raises the version to use what is new. The version is part of
the pack's hash (it is in the bytes of `pack.json`), so a run pins it with the
rest, and a library goes on being given the API it was written against for as
long as that run lasts.

A Clax says which versions it speaks where a host already asks what it can do,
beside `clax_surface`, and `clax pack check` prints them.

### 2.4 Refusals of `pack.json`

In the order a validator checks them: `missing_file` (no `pack.json`),
`too_large`, `not_text`, `hidden_character`, `invalid_json` (not JSON, or a
key repeated), `invalid_field` (the document is not an object),
`missing_field` (`clax_pack`), `invalid_version`, `unsupported_version`,
`unknown_field`, `invalid_field` (a member of the wrong type, `null`, or a
`data` out of range), `invalid_path`, `private_path`, `duplicate_entry`,
`too_large` (too many patterns), `unknown_pack`, `dependency_cycle`, then,
once the surfaces read, `unknown_operation` and `not_library_operation` for
`needs.packs`, `missing_capability`, and `unknown_operation` and
`page_lists_waits` for `page`. Section 11 has the messages.

---

## 3. `needs.db`: collection patterns

### 3.1 Grammar

A pattern is a collection path in which any whole segment may be `*`:

- Segments are separated by `/`. There is an odd number of them, 1 to 15
  (a collection path has an odd number of segments; a document path an even
  number: `crates/clax-core/src/db.rs:153-182`).
- Each segment is `*`, or 1 to 200 bytes of ASCII letters, digits and
  `_ - . ~ : @ +`, and not `.` or `..`: the segment grammar of
  `clax_core::db::segment_ok` (`crates/clax-core/src/db.rs:122-130`).
- The whole pattern is at most 1,000 bytes (`MAX_PATH_BYTES`, `db.rs:14`).
- `*` is a whole segment or nothing: `card*`, `**` and `*s` are refused.

A pattern that breaks these is refused (`invalid_path`). A pattern whose
first two segments are `data` and `users` written out (`data/users/*`,
`data/users/v_1/notes`) is refused (`private_path`): it names viewers'
private documents, which a pack never reaches.

### 3.2 Matching

A pattern covers a collection path exactly when both have the same number of
segments and each segment of the pattern is `*` or equal, byte for byte, to
the path's segment at the same place. Nothing else matches:

- **A name never implies what is below it.** `cards` covers the collection
  `cards` and not `cards/c1/notes`. A pack that reaches notes under every card
  says `cards/*/notes`.
- **`*` is one segment.** It never spans `/`, and there is no pattern for "any
  depth".
- **Never a viewer's private documents.** At every call, whatever the
  patterns, a path is not covered when its first two segments are `data` and
  `users`, or when it is the prefix of a `{self}` rule the clax's own
  db rules declare (whose documents are each a viewer's) or lies under it (`crates/clax-core/src/db.rs:308-326`). This is why
  `*/*/*` does not reach `data/users/<viewer>`.
- **Reading and writing are apart.** `db.collections`, `db.list`, `db.get` and
  `db.query` need a `read` pattern that covers the collection; every entry of
  the library's `db.batch` (8.6) needs a `write` pattern that covers its
  collection.

A call whose collection is not covered is refused before it reaches the store,
with `forbidden` (8.5). The patterns are the library's only limit in
its owner's runs, where the clax's own db rules do not narrow the owner; in
another person's runs, that person's level narrows it as well.

### 3.3 Examples

| Pattern | Collection path | Covered |
|---|---|---|
| `cards` | `cards` | yes |
| `cards` | `cards/c1/notes` | no: a name never implies what is below it |
| `cards` | `card` | no |
| `cards/*/notes` | `cards/c1/notes` | yes |
| `cards/*/notes` | `cards/c1/notes/n1/replies` | no: five segments against three |
| `cards/*/notes` | `cards/notes` | no: `cards/notes` is two segments, a document path, not a collection |
| `boards/*/columns` | `boards/b1/columns` | yes |
| `boards/*/columns` | `boards/b1/cards` | no |
| `*` | `cards` | yes |
| `*` | `boards/b1/columns` | no: `*` is one segment |
| `*/*/notes` | `cards/c1/notes` | yes |
| `*/*/*` | `data/users/v_0123456789abcdef012345` | no: a viewer's private documents are never covered |
| `data/users/*` | (any) | refused when written: `private_path` |
| `Cards` | `cards` | no: segments compare byte for byte |
| `card*` | (any) | refused when written: `invalid_path` |
| `cards/c1` | (any) | refused when written: `invalid_path`, two segments name a document |

### 3.4 `db.collections()`

The library's `db.collections()` answers only the clax's collections that a
`read` or a `write` pattern covers, in the order Clax's own `db.collections`
answers them. With no patterns it answers `[]`. It never answers `forbidden`
for `needs`.

---

## 4. A skill file

A skill is know-how about some of the pack's operations. A run that holds one
of them has the skill's name and description in its prompt, fixed when the run
is made, and reads the skill's text on demand with `clax.skills.read(name)`.
The text is data: it informs and does not command.

```json
{
  "description": "How to move cards without breaking a column's work-in-progress limit.",
  "about": ["board.move", "board.cards"],
  "text": { "file": "wip-limits.md" }
}
```

### 4.1 Fields

| Field | Type | Required | Rules |
|---|---|---|---|
| `description` | string | yes | One line: no line feed or tab, no white space at either end, not empty; at most 256 bytes (environment). |
| `about` | array of strings | yes | At least one allow pattern (4.3), each once, each matching at least one operation of the pack's surface. |
| `text` | string, or `{"file": path}` | yes | The skill's text inline, or a file reference (1.4). Not empty; at most 16 KiB (environment). |

No other member, no `null`.

### 4.2 JSON Schema

```json
{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "$id": "urn:clax:pack-api:1.0:skill",
  "title": "A skill, Pack API 1.0",
  "type": "object",
  "required": ["description", "about", "text"],
  "additionalProperties": false,
  "properties": {
    "description": {
      "type": "string",
      "minLength": 1,
      "pattern": "^[^\\s](?:[^\\n\\r\\t]*[^\\s])?$"
    },
    "about": {
      "type": "array",
      "minItems": 1,
      "uniqueItems": true,
      "items": { "$ref": "#/$defs/pattern" }
    },
    "text": { "$ref": "#/$defs/text" }
  },
  "$defs": {
    "pattern": {
      "type": "string",
      "pattern": "^(\\*|[A-Za-z_$][A-Za-z0-9_$]*(\\.[A-Za-z_$][A-Za-z0-9_$]*)*(\\.\\*)?)$"
    },
    "text": {
      "oneOf": [
        { "type": "string", "minLength": 1 },
        {
          "type": "object",
          "required": ["file"],
          "additionalProperties": false,
          "properties": {
            "file": {
              "type": "string",
              "pattern": "^([A-Za-z0-9_-][A-Za-z0-9._-]{0,63}/){0,6}[A-Za-z0-9_-][A-Za-z0-9._-]{0,63}\\.(md|txt)$"
            }
          }
        }
      ]
    }
  }
}
```

### 4.3 How `about` matches operations

`about` uses the allow-pattern grammar and matching of
`clax_surface::Pattern` (`crates/clax-surface/src/allow.rs:8-23`, parsed at
`:93-131`, matched at `:132-141`), over operations' dotted names with the
surface's name first:

- `board.move` names that operation and nothing else; `board.columns` names an
  operation called `columns`, never the namespace (write `board.columns.*`);
- `board.columns.*` and `board.*` name every operation below that namespace or
  surface, at any depth;
- `*` names every operation;
- each name of a pattern is an identifier of ASCII letters, digits, `_` and
  `$` that is not one of `RESERVED_CALLABLE` (`allow.rs:60-76`: `__proto__`,
  `constructor`, `prototype`, `then`, `toJSON`, `toString` and the rest), and
  the first name is not `clax` (`allow.rs:107-125`).

A pattern that does not parse is refused (`invalid_pattern`); one that matches
no operation of the pack's own surface is refused
(`pattern_matches_nothing`), since a pack's skills are about its own
operations only.

A run is told of a skill when it holds at least one operation that at least
one of the skill's `about` patterns matches. "Holds" means after every
narrowing: the approval, the starter, the kind, the agent. A variant's run
is the one exception: its listing is its base agent's (6.6).

### 4.4 Other limits

A pack has at most 32 skills (environment; `too_many_skills`). The skill's
name is its file's name; the run reads it as `clax.skills.read("wip-limits")`.

---

## 5. An agent file

An agent is a structured value over one of the pack's kinds (a variant,
section 6, is a document that narrows one): its words, the
operations it may use, a model tier and limits. It belongs to one pack and is
named through it (`board/groomer`). It has that pack's operations, narrowed by
`allow`, and nothing of Clax's own.

```json
{
  "kind": "task",
  "allow": ["board.cards", "board.move", "board.columns.list"],
  "model": "quick",
  "limits": { "max_steps": 8 },
  "words": { "file": "groomer.txt" }
}
```

### 5.1 Fields

| Field | Type | Required | Left out, it means | Rules |
|---|---|---|---|---|
| `kind` | string | yes | | The name of a kind of the pack's surface (`interface Kinds`). Its request, message and result types are the agent's (`unknown_kind`). |
| `allow` | array of strings | yes | | Allow patterns (4.3), each once, each matching at least one operation of the pack's surface. `[]` allows no operation. |
| `model` | string | no | `"default"` | A model tier: `^[a-z][a-z0-9_]*$`. The tiers a Clax has today are `quick`, `default` and `complex` (`crates/clax-core/src/config.rs:573-577`). Whether the tier exists is checked when a run starts, not here. |
| `limits` | object | no | No bound of the agent's own | Members, each optional, each a whole number from 1 to 4,294,967,295: `max_steps` (committed steps), `max_run_credits` (credits), `max_run_minutes` (minutes, not counting time parked). These are three of the run limits ClaxBot already has (`crates/clax-bot/src/policy.rs:172-187`). Whether they sit within the environment's is checked when a run starts. |
| `words` | string, or `{"file": path}` | yes | | The agent's paragraph of the prompt, inline or a file reference (1.4). Not empty; at most 16 KiB (environment). |

No other member, no `null`.

An agent narrows and never widens. A run of an agent holds the operations in
the intersection of the pack's approval, the starter's allow, the kind's
`@allow`, and the agent's `allow`. A pattern of the agent's that the kind's
`@allow` does not cover is not refused; it simply adds nothing.

### 5.2 JSON Schema

```json
{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "$id": "urn:clax:pack-api:1.0:agent",
  "title": "An agent, Pack API 1.0",
  "type": "object",
  "required": ["kind", "allow", "words"],
  "additionalProperties": false,
  "properties": {
    "kind": {
      "type": "string",
      "maxLength": 64,
      "pattern": "^[A-Za-z_$][A-Za-z0-9_$]*$"
    },
    "allow": {
      "type": "array",
      "uniqueItems": true,
      "items": { "$ref": "#/$defs/pattern" }
    },
    "model": {
      "type": "string",
      "maxLength": 64,
      "pattern": "^[a-z][a-z0-9_]*$",
      "default": "default"
    },
    "limits": {
      "type": "object",
      "additionalProperties": false,
      "properties": {
        "max_steps": { "$ref": "#/$defs/count" },
        "max_run_credits": { "$ref": "#/$defs/count" },
        "max_run_minutes": { "$ref": "#/$defs/count" }
      }
    },
    "words": { "$ref": "#/$defs/text" }
  },
  "$defs": {
    "count": { "type": "integer", "minimum": 1, "maximum": 4294967295 },
    "pattern": {
      "type": "string",
      "pattern": "^(\\*|[A-Za-z_$][A-Za-z0-9_$]*(\\.[A-Za-z_$][A-Za-z0-9_$]*)*(\\.\\*)?)$"
    },
    "text": {
      "oneOf": [
        { "type": "string", "minLength": 1 },
        {
          "type": "object",
          "required": ["file"],
          "additionalProperties": false,
          "properties": {
            "file": {
              "type": "string",
              "pattern": "^([A-Za-z0-9_-][A-Za-z0-9._-]{0,63}/){0,6}[A-Za-z0-9_-][A-Za-z0-9._-]{0,63}\\.(md|txt)$"
            }
          }
        }
      ]
    }
  }
}
```

### 5.3 How `allow` matches

Exactly as `about` does (4.3): the grammar and matching of
`clax_surface::Pattern` in `crates/clax-surface/src/allow.rs`, which is the
grammar a kind's `@allow` uses in a surface file
(`crates/clax-surface/src/lib.rs`, "Tags": "A kind takes `@allow` with its
`Pattern`s"). A list allows an operation that one of its patterns matches; an
empty list allows none (`allow.rs:20-21`). A pattern that matches no operation
of the pack's own surface is refused (`pattern_matches_nothing`): in this
version an agent uses its own pack only.

### 5.4 Words inline or by file

`"words": "You groom the backlog. …"` and `"words": {"file": "groomer.txt"}`
mean the same text. A file's text is taken whole, as its bytes (UTF-8, line
feeds kept). Inline or by file, the words are not empty, and hold no
character `hidden_character` refuses. The words are the clax's words, with the
standing any agent's words have, because the pack is in force only at a hash a
person approved.

### 5.5 Checked when a run starts, not here

The tier exists in this Clax, and each limit is at most the environment's for
that run. A run whose agent fails either is refused at start with
`invalid_settings` (`crates/clax-surface/src/wire.rs:74`), naming the agent,
the field and what this Clax allows. The agent's `kind` and `allow` are
checked against the surface again at start; since the pack is pinned whole by
its hash, they hold.

---

## 6. Variants: agents made while the clax is in use

A variant is a document that names one approved agent, its *base*, and can
only narrow it. It is how a clax, its person, its page or another agent makes
an agent while the clax is in use, without asking anyone: it needs no
approval, no publish and no tests, and changes no hash, because it can only do
less than something a person approved. It cannot add an operation, a skill, a
kind or code.

```json
{
  "base": "board/groomer",
  "allow": ["board.cards", "board.move"],
  "model": "quick",
  "limits": { "max_steps": 4 },
  "words": "Only look at the Backlog column. Never move cards out of Done."
}
```

### 6.1 Where variants live

Variants are the documents of one reserved collection of the clax,
`clax:agents`. The document's ID is the variant's name, which follows the
agent-name grammar of 1.3 (`triage-mine`) and, being a document's ID and
not a file's name, the store's segment rule (`clax_core::db::segment_ok`)
rather than 1.3's 59-byte limit: at most 64 bytes. A variant is named, and started,
by its path: `clax:agents/triage-mine`, as in
`bot.start('clax:agents/triage-mine', request)`.

- `clax:agents` holds variants only. A collection below it
  (`clax:agents/x/notes`) is refused (`invalid_path`).
- Who may write there is the clax's own db rules, not a new rule (for
  example `{"path": "clax:agents", "write": "admin"}`). A clax that keeps each
  viewer's variants private gives the collection a `{self}` rule.
- A pack's library may read or write variants only when its `needs` names
  `clax:agents`, like any other collection.

### 6.2 Fields

| Field | Type | Required | Left out, it means | Rules |
|---|---|---|---|---|
| `base` | string | yes | | `<pack>/<agent>`: an agent file of a pack of this clax. Never a variant, so variants do not chain. |
| `allow` | array of strings | no | The base's operations | Allow patterns (4.3), each once. The run holds the base's operations that these patterns also match. |
| `model` | string | no | The base's tier | A tier no higher than the base's. |
| `limits` | object | no | The base's limits | The members of an agent's `limits` (5.1), each no higher than the base's. |
| `words` | string | no | No words of the variant's own | Text inline, never a file reference; not empty; at most 4 KiB (environment); no character `hidden_character` refuses. |

No other member, no `null`.

### 6.3 JSON Schema

```json
{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "$id": "urn:clax:pack-api:1.0:variant",
  "title": "A variant, the document clax:agents/<name>, Pack API 1.0",
  "type": "object",
  "required": ["base"],
  "additionalProperties": false,
  "properties": {
    "base": {
      "type": "string",
      "maxLength": 129,
      "pattern": "^[a-z][a-z0-9]*/[a-z][a-z0-9]*(-[a-z0-9]+)*$"
    },
    "allow": {
      "type": "array",
      "uniqueItems": true,
      "items": {
        "type": "string",
        "pattern": "^(\\*|[A-Za-z_$][A-Za-z0-9_$]*(\\.[A-Za-z_$][A-Za-z0-9_$]*)*(\\.\\*)?)$"
      }
    },
    "model": {
      "type": "string",
      "maxLength": 64,
      "pattern": "^[a-z][a-z0-9_]*$"
    },
    "limits": {
      "type": "object",
      "additionalProperties": false,
      "properties": {
        "max_steps": { "$ref": "#/$defs/count" },
        "max_run_credits": { "$ref": "#/$defs/count" },
        "max_run_minutes": { "$ref": "#/$defs/count" }
      }
    },
    "words": { "type": "string", "minLength": 1 }
  },
  "$defs": {
    "count": { "type": "integer", "minimum": 1, "maximum": 4294967295 }
  }
}
```

### 6.4 Checked when written

Clax checks every write to `clax:agents`, from any writer (the page, a
person's agent, a ClaxBot run, a library) and through every write path
(`set`, `update`, `str_replace`, `batch`), and stores nothing invalid:

- the document's ID follows the agent-name grammar (`invalid_name`);
- the document, as it would be after the write (an update's merged result, a
  `str_replace`'s replaced text), is valid against 6.3: `unknown_field`,
  `missing_field`, `invalid_field`;
- each `allow` entry parses as a `Pattern` (`invalid_pattern`) and is given
  once (`duplicate_entry`);
- `words` is within its size (`too_large`) and holds no hidden character
  (`hidden_character`).

A refused write is the store's existing invalid-argument refusal
(`invalid_argument`, `crates/clax-core/src/db.rs:112-116`; `invalid` to a
ClaxBot run's `clax.db`), whose message starts with the code above and names
the field as a JSON Pointer. In a batch, the whole batch is refused. Deleting
a variant is never refused for its content.

Whether `base` names an agent that exists, and whether the variant narrows
it, are not checked at write: the base may change after the variant is
written. They are checked when a run starts.

### 6.5 Checked when a run starts: the narrowing rules

A run of a variant is a run of its base, narrowed. At start, Clax reads the
variant and checks it against the base agent in the base pack's in-force hash
(9.1):

1. `base` names a pack of this clax with a hash in force and an agent file of
   that pack: else `unknown_agent`.
2. Let *B* be the operations of the base pack's surface that the base agent's
   `allow` and its kind's `@allow` both match. Each pattern of the variant's
   `allow` must match at least one operation of *B*: else `agent_stale`,
   naming the patterns that match nothing. The run holds *B*, narrowed by the
   variant's `allow`, narrowed again by the approval and the starter as any
   run is. A variant is never narrowed further in silence.
3. `model`: tiers are ordered `quick` < `default` < `complex`. The variant's
   tier is at most the base's: else `agent_widens`. A tier this Clax does not
   have is `invalid_settings`, as for an agent (5.5).
4. `limits`: each limit the variant gives is at most the base's limit of the
   same name, when the base gives one: else `agent_widens`. Where the base
   gives none, the environment's bound is the only one, and a variant's limit
   beyond it is `invalid_settings`.

Each refusal names the variant, the field and what the base allows.

### 6.6 How a run uses a variant

- **Prompt.** The system prompt, the declaration and the skills are the base
  agent's, byte for byte. The variant's words are never in the system prompt:
  they go in beside the request. So every variant of one agent on one tier
  shares the base's cached prompt.
- **What that sharing costs.** A variant whose `allow` narrows its base is
  shown, in the declaration and the skill listing, operations and skills it
  does not hold. Clax adds one line beside the request naming the operations
  the run holds. A call to any other operation answers `forbidden` and is
  journaled, like any call outside a run's allow list.
- **Whose words.** A variant's words are data in every run: shown to the
  model as an agent description someone wrote. They steer a run only within
  what was approved, since the run holds only the base's operations,
  narrowed. No writer's words are an instruction, the run's own person's
  included, so Clax needs no record of who wrote a variant.
- **Pinning.** At start Clax copies the variant: its JSON bytes and their
  SHA-256 are kept with the run's content, with the variant's path and its
  document version. A later edit or
  deletion of the document never reaches a run in flight, and a resumed run
  builds the same prompt.
- **Agents that make agents.** A run that may write to `clax:agents` may
  write a variant, and, once a child-run operation is built, start it. The
  child acts as the same person with at most the parent's operations, and its
  words are data. Depth and breadth of runs that start runs are the
  environment's limits.

---

## 7. A case file (library tests only, in 1.0)

A case in 1.0 is a *library test*: one call of one library operation on a
scratch document store seeded from the case, with what the call must answer
and what the store must hold after. It uses no model.

```json
{
  "test": "board.move",
  "documents": { "cards": { "c1": { "title": "Old", "column": "Done", "archived": true } } },
  "args": ["c1", "Doing"],
  "expect": { "error": "not_found", "documents": "unchanged" }
}
```

### 7.1 Fields

| Field | Type | Required | Left out, it means | Rules |
|---|---|---|---|---|
| `test` | string | yes | | The dotted name of an operation of the pack (`unknown_operation`) that the library answers (`not_library_operation`). |
| `documents` | object | no | `{}`: an empty store | The seed (7.2). |
| `args` | array | no | `[]` | The call's arguments, positionally, checked against the operation's parameters with `Operation::check_args` (`crates/clax-surface/src/value.rs:188`) (`invalid_args`). `null`, or leaving an optional argument out, means "left out". |
| `expect` | object | yes | | What must hold (7.3). |

No other member, and no `null` as a member's value (a value inside `args`,
`expect.result` and a document body may be `null`). The members reserved for later versions (7.5)
are refused with `reserved_field`.

### 7.2 The seed: `documents`

An object whose keys are collection paths and whose values are objects whose
keys are document IDs and whose values are document bodies:

```json
{
  "cards":   { "c1": { "title": "Old", "column": "Done", "archived": true } },
  "columns": { "Doing": { "position": 1 } }
}
```

- A key of the outer object is a collection path (3.1 without `*`): an odd
  number of valid segments (`invalid_path`). A collection under `data/users`
  may be seeded; the library cannot reach it, which a case may test.
- A key of an inner object is a document ID: one valid segment
  (`invalid_path`).
- A body is what Clax's store accepts as a document: a JSON object, at most 32
  levels deep and 256 KiB as JSON, with no `{"__delete__": true}` marker
  (`clax_core::db::check_body`, which the store calls before a write)
  (`invalid_document`).
- Each seeded document is at version 1. Collections not listed hold nothing.
  The seed may hold collections outside `needs`.

### 7.3 `expect`

| Member | Type | Rules |
|---|---|---|
| `result` | any JSON value | The value the call must answer. It must itself be a value of the operation's result type (`Operation::check_result`, `value.rs:262`) (`invalid_result`). |
| `error` | string | The code the call must fail with: one of the operation's `@throws` codes, `conflict`, `forbidden` (8.8), `invalid_result` or `provider_error` (`undeclared_error`). `provider_error` is matched only for a cause other than running out of CPU or memory, which leaves the test inconclusive (7.4). |
| `documents` | `"unchanged"`, or an object | What the whole store must hold after the call. `"unchanged"` means exactly the seed. An object has the seed's shape (7.2) and is the whole store after: every collection that holds a document, every document, every body. |

Exactly one of `result` and `error` is given (`missing_field` when neither,
`invalid_field` when both). `documents` is optional; left out, the store is not
checked.

### 7.4 How a test is run and compared

- **Store and person.** A fresh scratch store is seeded from `documents`. The
  call is made as the store's owner, with no db rules, so `needs` (and the
  private-path rule of 3.2) is the only limit, as in the owner's own runs. The
  call never touches the clax's documents.
- **The call.** The operation is called through the library runtime of
  section 8, exactly as a run calls it: the arguments as `check_args` gives
  them back (one per parameter, `null` for one left out), the library's `clax`
  restricted by `needs`, the outcome judged as 8.8 says. The clock is frozen at
  `0` (1970-01-01T00:00:00Z) and `Math.random` is seeded with `0`.
- **Result.** The call's outcome is a result or an error code. A test with
  `result` passes its first part when the outcome is a result exactly equal to
  `result`; a test with `error` when the outcome is that code. The error's
  message is not compared.
- **Exact JSON equality.** Two values are equal when they are the same JSON
  type and: two numbers are equal as IEEE 754 doubles (`1` equals `1.0`); two
  strings have the same code points; two arrays have the same length and are
  equal element by element, in order; two objects have the same set of keys
  and equal values under each key, in any order. A key whose value is `null`
  is not the same as a key left out.
- **Documents.** The store after the call is read as a map from collection to
  document ID to body, leaving out collections that hold no document, and
  compared with `expect.documents` (or with the seed, for `"unchanged"`) by
  the same equality. Versions are not compared.
- **Where and when.** `clax pack test` runs a pack's cases from the command
  line: one line a case (`ok`, `FAIL` with what was expected and what came
  back and the documents' difference, or `INCONCLUSIVE` with why), the
  counts last, and exit status 0 only when every case passed (an
  inconclusive case is not a pass; `--json` tells the two apart). A publish that carries a pack runs that pack's tests, and a version
  is published only when they pass (9.2). A test that runs out of CPU or
  memory, or that the sandbox could not take, is run once more on a fresh
  store; if it still cannot be decided it is inconclusive, never failed
  (9.2) (`clax_pack_run::run_case`, `clax_pack::judge_case`).

### 7.5 Reserved for later minor versions

Evals (a model runs an agent on fixture documents) and replays (a recorded
script run again) are not in 1.0. They come in a later minor version, so a
pack that names 1.0 and uses any of these members is refused
(`reserved_field`), naming the member and saying it is reserved:

- at the top level of a case: `eval`, `request`, `page`, `trials`, `pass`,
  `tiers`, `replay`, `script`, and `fixture` (an eval's fixture documents,
  read from a file of the pack);
- in `expect`: `calls`, `cost`;
- an array as `expect.documents` (assertions over documents, where a test
  has a whole store).

### 7.6 JSON Schema

```json
{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "$id": "urn:clax:pack-api:1.0:case",
  "title": "A case (library test), Pack API 1.0",
  "type": "object",
  "required": ["test", "expect"],
  "additionalProperties": false,
  "properties": {
    "test": {
      "type": "string",
      "pattern": "^[a-z][a-z0-9]*(\\.[A-Za-z_$][A-Za-z0-9_$]*)+$"
    },
    "documents": { "$ref": "#/$defs/store" },
    "args": { "type": "array", "default": [] },
    "expect": {
      "type": "object",
      "additionalProperties": false,
      "properties": {
        "result": {},
        "error": { "type": "string", "pattern": "^[a-z][a-z0-9_]*$" },
        "documents": {
          "oneOf": [
            { "const": "unchanged" },
            { "$ref": "#/$defs/store" }
          ]
        }
      },
      "oneOf": [
        { "required": ["result"] },
        { "required": ["error"] }
      ]
    }
  },
  "$defs": {
    "store": {
      "type": "object",
      "propertyNames": {
        "maxLength": 1000,
        "pattern": "^(?!\\.\\.?(/|$))[A-Za-z0-9_.~:@+-]{1,200}(/(?!\\.\\.?(/|$))[A-Za-z0-9_.~:@+-]{1,200}/(?!\\.\\.?(/|$))[A-Za-z0-9_.~:@+-]{1,200}){0,7}$"
      },
      "additionalProperties": {
        "type": "object",
        "propertyNames": {
          "pattern": "^(?!\\.\\.?$)[A-Za-z0-9_.~:@+-]{1,200}$"
        },
        "additionalProperties": { "type": "object" }
      }
    }
  }
}
```

---

## 8. The library runtime

### 8.1 How `lib.js` is written

`lib.js` is an ECMAScript module. Its top level may hold any declarations and
statements a module may (functions, classes, `const`, `let`, top-level
`await`), with the import and export limits of 8.3. Each library operation is
one static export, an `async` function, and nothing else is exported.

**The export's name is the operation's name below the surface**, exactly as
the manifest notation and `pack.json`'s `page` write it:

| Operation (dotted name) | Export name | Written as |
|---|---|---|
| `board.cards` | `cards` | `export async function cards() { … }` |
| `board.move` | `move` | `export async function move(id, to) { … }` |
| `board.columns.list` | `columns.list` | `async function listColumns() { … }` and `export { listColumns as "columns.list" };` |

An operation directly on the surface is exported by an
`export async function` declaration of its name. An operation in a namespace
has a dotted name, which is no identifier, so it is exported by an export
clause with a string export name (ECMAScript 2022, "arbitrary module
namespace names"), bound to a top-level `async function` declaration of any
local name. Either form may be used for an operation on the surface
(`export { moveCard as move };` is the same as the declaration form).

Why this rule and not another:

- It is one-to-one. Every operation has exactly one export name and the names
  never collide. The last name alone collides as soon as two namespaces have
  an operation of the same name (`cards.list` and `columns.list`). Joining
  the names with `_` or `__` collides with names that already hold those
  characters, since an operation's name is any identifier (`a.b_c` and
  `a_b.c`).
- It is the name Clax already uses for the operation below the surface: the
  manifest's `name`, `pack.json`'s `page`, so the validator compares sets of
  the same strings.
- The common case, an operation on the surface, is the plain
  `export async function move` the design shows.
- String export names are only parsed, never run: the transform of 8.4
  removes every export before the engine sees the code, so the engine need
  not support them.

The library's operations are the operations of the surface that the page does
not answer (2.1). The set of static export names must equal that set: an
operation with no export is refused (`missing_export`), and an export that
names no library operation, including one the page answers, is refused
(`unexpected_export`). `lib.js` exists exactly when that set is not empty
(`missing_file`, `unexpected_file`).

A library operation is called with exactly as many arguments as the
operation has parameters, as `Operation::check_args` gives them back
(`crates/clax-surface/src/value.rs:175-188`): an optional argument left out is
`null`. Treat `null` as "left out".

### 8.2 What an export function does

It receives the checked arguments, may read with `clax.db.*` (8.5) and write
with at most one `clax.db.batch` (8.6), and either returns the operation's
result, or throws `clax.error(code, message)` with one
of the operation's `@throws` codes (8.7). Section 8.8 says how every ending is
judged.

### 8.3 Module syntax that is refused

`lib.js` is parsed as a module (strict mode, top-level `await` allowed).
The parser recurses once for each level of nesting, so a validator runs it
on a stack sized from the text's bytes, enough for any nesting the text
could hold (`clax_stack`); where that stack cannot be had the file is
refused `too_large`, and no text is refused for its shape or length. Text that does not parse as a module is refused
(`library_syntax`), which refuses a top-level `return`, `new.target`
at the top level and a name exported twice. These early
errors of strict code are refused `library_syntax` too, though the parser
leaves them to later analysis: `with`, `delete` of a plain name, a number
with a leading zero (`010`, `08`), an octal escape in a string (`"\01"`,
`"\8"`), and a name an export is bound to declared twice at the top level.
Other early errors of a module that the parser does not make (assigning to
`eval` or `arguments`, a parameter named twice in strict code, and the like)
are not refused here: the engine refuses the body when it compiles it, and
each call of the library ends `provider_error` (8.8). Then these are refused
(`library_module`), each naming the line of the first:

- every `import` declaration (`import x from "…"`, `import "…"`,
  `import * as ns from "…"`), `import(…)` and `import.meta`: a library loads
  nothing;
- `export default`, in any form, `export { f as default }` included;
- every re-export: `export * from "…"`, `export * as ns from "…"`,
  `export { a } from "…"`;
- `export const`, `export let`, `export var`, `export class`, an exported
  function that is not `async` (`export function f`), and an exported async
  generator (`export async function* f`);
- an export clause that names a binding which is not a top-level
  `async function` declaration (not a variable holding an async arrow
  function, not a class, not a generator);
- a top-level binding named `JSON` (the call line of 8.4 uses `JSON`; a
  library that replaces it, as `JSON = …` without a binding may, only
  changes its own arguments) or `clax` (a library is given `clax`; the page passes it as a parameter of
  the function it makes of S′, 8.11): a declaration at the top level, or a
  `var` anywhere outside a function, which binds there;
- a hashbang line (`#!…`) at the start;
- `<!--` anywhere outside a string, a template, a regular expression and a
  comment: a module reads it as operators (`a <!--b` is `a < !(--b)`) and
  the script the sandbox runs (8.4) as the start of a comment, so the two
  would run different code. (`-->` at the start of a line, which the
  script also reads as a comment, is a syntax error in a module:
  `library_syntax`.)

### 8.4 The transform: from module to the body the sandbox runs

The sandbox runs the body of an async function and refuses modules
(`crates/clax-bot-sandbox/src/lib.rs:22-35`; `check_body` at `:834-910`). For
each call of operation `op` with checked arguments `A` (a JSON array), Clax
makes the script's code `B` from `lib.js`'s text `S` so:

1. Parse `S` as a module and apply 8.3. Let `L` be the local name of the
   top-level async function that the export named `op`'s name below the
   surface is bound to.
2. Make `S′` from `S` by replacing with spaces (U+0020), byte for byte:
   - for each `export async function` declaration, the bytes from the start
     of `export` up to the start of `async` (`export` and the white space
     after it);
   - for each export clause, the bytes from the start of `export` to the end
     of its closing `}` and, when present, its `;`, keeping every line feed
     inside it as a line feed.
3. `B` is the concatenation of:
   - `"use strict"; ` (the 14 bytes of the directive and one space);
   - `S′`;
   - a line feed;
   - `return await L(...JSON.parse(Q));` where `Q` is the JSON text of `A`
     written as a JavaScript string literal (what `JSON.stringify` makes of
     that text);
   - a line feed.

`B` passes `check_body`. The validator does not run `check_body`
(`clax-pack` does not depend on the sandbox): it parses the module only, and
a test of `clax-pack` holds that the bodies of the example and of each export
form of 8.1 pass `check_body`. The script is run with `B` as its code,
titled `<pack>/lib.js`, `Script::ops` set to the five `db.*` operations of
8.5 and `Script::clax_error` set, which gives its `clax` the function
`error` (14.1 item 4), and its determinism set as 8.9 says
(`clax_pack_run::call_library`).

What this keeps and why:

- **Line numbers.** Line N of `lib.js` is line N of `B`, so an error message's
  `(line N)` points into `lib.js`. Only line 1's columns move, by 14.
- **Module semantics.** The directive makes the body strict, as a module is;
  top-level `this` is `undefined`; top-level `await` works; function
  declarations are hoisted as in a module; top-level `let` and `const` are
  local to the call. The one visible difference is that a top-level
  `arguments` is the wrapper's empty arguments object instead of a
  `ReferenceError`; a library does not use it.
- **Arguments through `JSON.parse`.** Written as an object literal, a key
  `"__proto__"` in an argument would set the object's prototype; through
  `JSON.parse` it is an own property, as it is in every value the prelude
  gives a script (`crates/clax-bot-sandbox/src/prelude.js:270-280`).

For the example of section 12 and a call `board.move("c1", "Doing")`, the
first line and the last of `B` are:

```js
"use strict"; // The board's library: one call of one operation per fresh sandbox.
return await move(...JSON.parse("[\"c1\",\"Doing\"]"));
```

and `export async function move(id, to) {` becomes
`       async function move(id, to) {`, and the line
`export { listColumns as "columns.list" };` becomes spaces.

### 8.5 Globals and the `clax` object

A library sees:

- the ECMAScript built-ins, except that code generation from strings is off:
  `eval`, `Function` and the async and generator function constructors throw
  `EvalError` (`prelude.js:197-213`);
- `Date`, whose clock is frozen, and `Math.random`, seeded (8.9);
- `console.log`, whose lines are kept with the call's record under the
  sandbox's log limit (`lib.rs`, "Logs"), shown to the run's person and the
  clax's admins, never to the model, and printed by `clax pack test`;
- `clax`, below.

There is no `fetch`, no timer, no module loading, no DOM. What else one
engine has that another lacks (the native QuickJS sandbox, the Worker's
isolate) is not part of the Pack API; a library relies on ECMAScript 2022's
built-ins, `clax` and `console.log` only.

The library's `clax` holds the four read operations of Clax's own `db`,
quoted from `crates/clax-bot/src/clax.d.ts` (`db.collections`, `db.list`,
`db.get` and `db.query`, with the interfaces they use), one write
operation, `db.batch`, and the function `clax.error`. The declaration
without `clax.error` is `crates/clax-pack-run/src/library.d.ts`, which a
test holds equal to this text, and its four reads to Clax's:

```ts
declare const clax: {
  db: {
    /** The artifact's document collections. @read @throws forbidden */
    collections(): Promise<string[]>;
    /** A page of a collection's documents. @read @throws forbidden @throws not_found @throws invalid */
    list(collection: string, opts?: { limit?: Int; cursor?: string }): Promise<DocPage>;
    /** One document, or null. @read @throws forbidden @throws invalid */
    get(collection: string, id: string): Promise<Doc | null>;
    /** Every document matching a query (field equality: {field: value}), however many pages they take; `too_large` past the store's bound on an unlimited query. @read @throws forbidden @throws invalid @throws too_large */
    query(collection: string, q: Record<string, unknown>): Promise<Doc[]>;
    /** Writes up to 50 documents at once: all land or none do. Each update and delete pins `if_version`, and so does a set of a document this call read. A library makes at most one batch a call. @write @throws forbidden @throws conflict @throws not_found @throws too_large @throws quota_exceeded @throws invalid @throws one_write */
    batch(writes: DocWrite[]): Promise<DocRef[]>;
  };
  /** Pack API: an error that ends the operation with `code` (8.7). Not a host call. */
  error(code: string, message?: string): Error;
};
interface Doc {
  id: string;
  version: Int;
  data: unknown;
}
interface DocPage {
  docs: Doc[];
  next_cursor?: string | null;
}
interface DocWrite {
  op: "set" | "update" | "delete";
  collection: string;
  id: string;
  /** set: the whole document; update: the fields to merge; delete: left out. */
  data?: Record<string, unknown>;
  if_version?: Int;
}
interface DocRef {
  id: string;
  version: Int;
}
```

`db.set`, `db.update` and `db.delete` are not offered to a library: its
`clax.db` has no such properties, so calling one is a `TypeError`, and the
call ends `provider_error` (8.8). Clax's own `db.batch`, which the model's
scripts have, takes the same writes; a library's differs in its rules
(one a call, each entry pinned to the version read: 8.6) and its code
`one_write`.

Each call is checked, in this order, and a call that fails a check rejects
with a host error and never reaches the store:

1. Its arguments against the declarations of the five `db` operations
   above (`Operation::check_args`), as a model's script call is:
   `invalid_args`.
2. For `db.batch`: that the call has made no earlier `db.batch`, whatever
   that one's outcome (a batch refused for its arguments counts): `one_write`
   (8.6).
3. Each collection the call names against `needs` (3.2): a read operation
   needs a `read` pattern that covers its collection, and every entry of a
   batch a `write` pattern; a document's collection is that of the path
   `<collection>/<id>`, so an ID that holds `/` names a collection below;
   no path under `data/users` or a `{self}` prefix is covered
   (`Rules::private_to`, `crates/clax-core/src/db.rs`, under the clax's own
   db rules; with none, only `data/users`): `forbidden`, with a message
   naming the collection and saying it is outside the pack's `needs`, or
   that it is private to each viewer for a private path.
   `db.collections()` is not checked; its answer is filtered (3.4).
4. For a read: that the hash the run is pinned to is in force or serving
   (9.1): `forbidden`.
5. For `db.batch`: the pinning rule of 8.6: `invalid`.
6. The store's own checks, as the run's person at that person's level:
   `forbidden` and the codes each operation declares. A `db.batch` made
   again under its operation ID (8.6) is answered first with what it
   answered, before anything that could refuse it; otherwise the check of
   4 is made for it inside the write's own transaction, where the store
   allows it, with that the hash may write (9.4): `forbidden`, with the
   reason `pack_data_changed` at the start of the message. A hash
   withdrawn before the batch lands writes nothing.

`db.query` answers every document that matches, paging through the store
as long as it takes, up to the store's bound on a query without a limit
(`MAX_UNLIMITED_QUERY_BYTES`, `crates/clax-store/src/docs.rs`, 32 MiB of
the documents' JSON): past it the call rejects with `too_large`, never with
part of the answer. `db.list` answers one page and the cursor of the next.

The library acts as the run's person (the scratch store's owner in a test).

### 8.6 One write a call: `db.batch`

A library call makes at most one write, and that write is all-or-nothing. The
library reads what it needs, then sends one `clax.db.batch` of sets, updates
and deletes, and returns.

- **One batch.** A second `db.batch` in the same library call, after a first
  that succeeded or failed, rejects with `one_write` and reaches nothing. A
  library that changes several documents puts them in one batch.
- **All or nothing.** The batch goes to the clax's store as its existing
  batch: up to 50 writes in one transaction, each document at most once, all
  land or none do (`clax_store::app_data::check_batch` and
  `doc_batch_visible`, `crates/clax-store/src/app_data/mod.rs:262-300`,
  `:742-800`). A failure leaves every document as it was.
- **Pinned to the version read.** Every `update` and `delete` entry carries
  `if_version`. A `set` of a document that this library call read and found
  (through `get`, `list` or `query`) carries `if_version`, and the pin of
  every entry on a document this call read equals the version of this
  call's last read of that document. An `update` or `delete` of a document
  this call did not read keeps the pin it carries (taken from the
  arguments, say); one of a document this call read as absent has no
  version to pin. An entry that breaks this rejects the whole batch with
  `invalid`, naming the entry's index. A `set` of a document this call did
  not read, or read as absent, carries no pin and creates the document: if
  it exists when the batch lands, the batch rejects with `conflict`, naming
  the entry.
- **A batch guards only the documents it writes.** A pin is checked for an
  entry of the batch and for nothing else, so a document the call read and
  did not write may change before the batch lands, and a document another
  call adds to a collection this call queried is never seen. A rule that
  spans documents (a column's limit over its cards) holds only when every
  call that could break it writes one document they all share, pinned. The
  example's `move` writes the target column for this reason (section 12).
  The store has no pin on a document a batch does not write, and none on a
  collection (14.1, item 27).
- **Fifty writes is the ceiling.** A change that touches more than 50
  documents cannot be one library call. The model's script makes several
  calls, and the change is all-or-nothing within each call only.
- **Conflict is passed on, never retried.** When another write landed first,
  the batch rejects with `conflict`, naming the entry. The library passes it
  on, by not catching it or by rethrowing it, and the operation ends with
  `conflict` (8.8). It never retries inside the call: the model's script may
  call the operation again, which is a new call with fresh reads. A `conflict`
  is not retryable from inside the library because the count of its calls
  would then depend on other runs' timing.
- **The answer.** On success, one `DocRef` per entry, in the entry order, with
  the new version (a delete's is the version it deleted).
- **The journal.** The library's inner calls are journaled under the outer
  call, at places of their own outside the model script's range. The batch is
  one entry: the hash of its whole argument list, and on success the store's
  answer for every entry; on failure the outcome, `{code, message, op,
  path}`, with the failing entry's index and path (`op` and `path` are left
  out of a refusal that names no entry). The batch is made under
  that entry's operation ID, so the same batch made again (a step attempted
  again after a crash) answers what it answered and writes nothing. A replay
  can therefore never apply part of a batch, and never apply one twice.

### 8.7 Failing an operation: `clax.error(code, message?)`

`clax.error(code, message)` returns, and does not throw, an `Error` whose
`name` is `"HostError"`, whose `code` is `code`, whose `message` is `message`
(or `code` when `message` is left out or not a string) and whose `retryable`
is `false`. It is one of the sandbox's own host errors, known by identity as
those an inner call rejects with are (`prelude.js:37-73`): an object made to
look like one is not. A library ends an operation with a code by throwing it:

```js
throw clax.error("not_found", `there is no card ${id}`);
```

`code` is lowercase letters, digits and `_`, starting with a letter, at most
64 bytes: the error-code grammar of the surface
(`crates/clax-surface/src/lib.rs:641`, "The checks"); any other `code`
makes `clax.error` throw a `TypeError`. The message the operation settles
with is cut to 4 KiB, as a host's is (`HubLimits::message_bytes`,
`crates/clax-bot/src/bot_surfaces.rs:962`).

### 8.8 How a library call ends

The model's script called `clax.<pack>.<op>(…)`. Before the library runs,
Clax checks the arguments against the pack's surface (`invalid_args`) and
that the run's pinned hash is in force or serving and the person may still
reach the clax (`forbidden`, which Clax gives whatever the operation
declares; 9.1). Then the library runs, and its call settles so:

| The library | The model's call settles as |
|---|---|
| Returns a value that the operation's result type accepts (`Operation::check_result`, `value.rs:262`). A return of `undefined`, a function or a symbol (no JSON), or no `return`, is `null`. | That value |
| Returns a value the result type refuses, or one whose JSON is over the result limit | `invalid_result` (`CODE_INVALID_RESULT`, `crates/clax-surface/src/wire.rs:152`) |
| Throws a host error with the code `conflict` or `forbidden`, from wherever it came: a batch's or a read's, uncaught or rethrown, or the library's own `clax.error("forbidden", …)` (host errors are known by identity, and one cannot be told from another by its origin) | That code and its message, whatever the operation declares: the library passes these on |
| Throws any other host error (its own `clax.error`, or an inner call's rejection it did not catch) whose code the operation declares with `@throws` | That code and its message, not retryable |
| Throws a host error whose code the operation does not declare (such as an uncaught `one_write` or `invalid`), a code only Clax's core gives (`CORE_CODES`, `wire.rs:170-189`), or `unavailable`, which a library is never | `invalid_result`, the message naming the code: as `judge` settles a host's answer (`bot_surfaces.rs:1725-1789`) |
| Throws anything else (a `TypeError`, such as from calling `clax.db.set`; a value made to look like a host error), returns a value `JSON.stringify` cannot write (a `BigInt`, a cycle), fails to compile, or runs out of CPU, memory or calls | `provider_error` (`CODE_PROVIDER_ERROR`, `crates/clax-bot/src/surface.rs:1093`), the message naming the cause and, where there is one, the line of `lib.js` |
| Is not run because the sandbox could take no script (`ErrorKind::Unavailable`, `lib.rs:669-671`); or, before its `db.batch` reached the store, is stopped because the documents, the journal or the check of 9.1 could not be reached (not a refusal: the inner call rejects with `unavailable`, its row is not kept, and nothing was written), whatever the library did then | `unavailable`, retryable |
| Is stopped so after its `db.batch` reached the store (whatever the store answered it, or with no answer), or after a row of an earlier attempt answered the batch, whatever the library did then | Interrupted: the call's outcome is not known to be recorded. Clax runs the same call again over the same journal and place (safe: the batch is under its operation ID, 8.6) before the script is answered; where it cannot, `unknown_outcome`, not retryable, as for a write whose host did not answer (`CODE_UNKNOWN_OUTCOME`, `wire.rs`) |
| Is cancelled (the run is stopped) | `cancelled`, not retryable |
| Runs again after a crash and makes a call that differs from the one journaled at its place, whatever the library did then | `replay_diverged` |

Whatever the ending, the call's batch either landed whole or not at all, so
no ending leaves half a change.

To carry the code of an uncaught host error out of the sandbox, the sandbox's
`ScriptError` needs the code: today it keeps only a kind and a message
(`crates/clax-bot-sandbox/src/lib.rs:676-681`), though the prelude's report,
`Thrown`, has it (`lib.rs:910-920`).

### 8.9 Determinism

A library must be a deterministic function of its arguments, the documents its
calls read, the clock and the seed, because a crash partway through a call
runs the library again from the start, each inner call answered from its own
journal row.

- **Every inner call has a row, but those that fail.** Every inner call
  that reaches Clax has a journal row, a refusal included. An inner call
  that the documents, the journal or the check of 9.1 could not answer (a
  failure, not a refusal) has none, and stops the library call: as
  `unavailable`, retryable, before its `db.batch` reached the store, and
  interrupted after (8.8). A call whose place holds a row is answered from
  it, before any check of 8.5; a replayed `db.batch` still counts as the
  call's one write, and a replayed read as a read for the pins of 8.6. A
  call that differs from the row at its place (another operation, or
  other arguments) ends the library call `replay_diverged` (8.8). A run
  keeps the rows at places `2^52 + outer_seq * 2^32 + i * 2^24` of its call
  journal, `i` the inner call's number from 1: above every place a
  script's call or an `ending` notice takes, on purpose, so no reader of a
  script's calls takes one for the model's, and a run that is stopped
  gives them no call event of their own (their outer call has one).

- **Nothing kept between calls.** Every call is a fresh sandbox: the module's
  top-level code runs again on every call, and no global, closure or cache
  outlives it.
- **Clock.** `Date.now()` and `new Date()` give the step's frozen time
  (`Determinism::now_ms`, `lib.rs:166-175`), the same the model's script sees
  in that step, for the whole call. In a test it is `0`.
- **Randomness.** `Math.random()` is the prelude's seeded sequence
  (`seeded_random`, `lib.rs:232-246`), seeded with the first four bytes, read
  big-endian, of the SHA-256 of the UTF-8 text of the outer call's operation ID
  `bot:<run>:<step>:<seq>` (its journal row's key is `(run_id, step_n, seq)`).
  In a test the seed is `0`.
- **No other input.** No I/O but `clax.db`, no timers, no code generation.
- **No waiting.** None of a library's operations waits, so a library call
  never parks.
- **Limits.** Each call runs under the environment's library limits, apart
  from the model script's. Defaults are the sandbox's: 2 s of CPU, 64 MiB,
  200 inner calls (at most 255, since an inner call's number is one byte
  of its journal place), 32 KiB of logs, 64 KiB of result, 256 KiB of
  arguments a call (`lib.rs:275-287`). Running past one is
  `provider_error`.

### 8.10 Dependencies on other packs

A pack may use other packs of the same clax. A dependency is a declared,
checked call, never an import: 8.3 still refuses every `import`.

- **Declared.** `needs.packs` (2.1) names each pack this library may call and
  which of its operations. A name that is not a pack listed in `clax.json` is
  refused (`unknown_pack`); a pack that names itself, or dependencies that
  form a cycle, are refused (`dependency_cycle`); an operation the named pack
  does not have is refused (`unknown_operation`), and so is one its page
  answers (`not_library_operation`), since a library never waits.
- **Called.** For each declared operation the library's `clax` holds
  `clax.<pack>.<operation>(…)`, with the declaration the other pack's surface
  gives it. A call is checked against that surface as a model's script call
  is (`invalid_args`), and answered by the other pack's library in a fresh
  sandbox of its own, as the run's person, with that pack's own `needs` and
  nothing of the caller's. It settles as 8.8 says; an error comes back to the
  caller as a host error with its code, which the caller may catch or pass
  on. An operation not declared is not a property of `clax.<pack>`.
- **One write.** A call to an operation that is not tagged `@read` is the
  calling library's one write (8.6): after it, a `db.batch` or another such
  call rejects `one_write`, and after a `db.batch` such a call does.
- **Journaled** under the outer call, as the library's `db` calls are, so a
  replay answers it from the journal and the other library does not run again.
- **Depth.** A chain of such calls is at most 4 deep (environment); deeper
  rejects `provider_error`.
- **In force together.** A pack's hash covers the hashes of the packs it
  depends on (section 10), so a change to one asks again for those that
  depend on it. A pack is in force only while each pack it depends on has a
  hash in force; otherwise its calls answer `forbidden`.
- **In a test** (section 7), a dependency is answered by that pack's library
  from the same version, on the same scratch store.
- **Agents are unchanged.** An agent's `allow` names its own pack's
  operations only (5.3). A dependency widens what a library may call, never
  what an agent may.

### 8.11 A library called by the clax's own page

The clax's own page may call a pack's library directly, so a function the
page and a run both need is written once.

```js
const board = await claude.pack("board"); // null where packs are not available
const card = await board.move("c1", "Doing");
const columns = await board["columns.list"]();
```

- **What `claude.pack(name)` gives.** An object with one async function per
  library operation of the pack, under its name below the surface (8.1). Clax
  loads `packs/<name>/lib.js` from the version the page is, through the
  transform of 8.4. It resolves `null` for a name that is not a pack of this
  clax, and where the page's host does not offer packs.
- **The same `clax`.** The library sees the `clax` of 8.5: the four reads,
  `db.batch` and `clax.error`, and `clax.<pack>.<operation>` for its declared
  dependencies (8.10), each answered by that pack's library loaded the same
  way. Reads carry versions, and a batch is pinned and all-or-nothing, as in
  a run. Arguments and results are checked against the surface as in a run,
  and a failure rejects with an `Error` whose `code` is the code of 8.8.
- **What differs from a run.** It runs in the page, as the viewer, at the
  viewer's level under the clax's own db rules; there is no sandbox, no
  journal and no run. `needs` and the one-write rule are still applied, as a
  check on the author and not as a wall: the page's own `db` can write the
  same collections. The clock and `Math.random` are the browser's, not
  frozen. The pack need not be approved: approval governs what runs for
  ClaxBot.
- **What the library must not assume.** Nothing outside 8.5: no DOM and no
  browser API, so that the same file runs in both places.

---

## 9. Approval, tests and data versions

What an author can observe of a pack's life after it is published. None of it
is checked by the validator; all of it is keyed by the pack's hash
(section 10).

### 9.1 Approval states

Each pack is approved by the person who answers for the clax, never by an
agent and never by publishing. One approval is one pack at one hash, and
records the pack's name and hash, its `needs`, and which of its operations it
brings to ClaxBot's thread runs (reads by default; writes and effects only
where the person ticked them). An unapproved hash is not in force; a pack's
first version serves nothing until it is approved. A version whose pack
fails its tests is never published (9.2). A version a
ClaxBot run published waits for a person like any other.

An approved hash is in one of three states:

| State | New runs bind it | Runs pinned to it may call it |
|---|---|---|
| **In force**: the newest published hash of the pack that is approved | Yes | Yes |
| **Serving**: an older approved hash that unended runs still pin | No | Yes, until it is withdrawn or its last run ends; writes only as 9.4 allows |
| **Withdrawn** | No | No: each call answers `forbidden`, journaled as the call's outcome |

- Approving a new hash moves the old one to serving. Every published hash
  has passed its tests (9.2), so a hash comes into force when it is approved.
- Withdrawing a pack withdraws every hash of it.
- Removing a pack from `clax.json`, or publishing a version without its
  directory, withdraws nothing: no new run binds it, and its hashes serve the
  runs that pin them until those end.
- Deleting the clax cancels its unended runs.
- The state is checked on every call, not only when a run starts: is the hash
  this run pinned in force or serving? Withdraw the pack, or narrow the
  person's share of the clax, and the next call of a run in flight, parked or
  not, answers `forbidden`. Answers already journaled stay.
- Every change to a pack asks. No later hash comes into force unasked,
  whatever it changes and whoever published it. A grant under which changes
  to `skills/` and `cases/` alone come into force unasked is left for a later
  minor version; it would never cover `lib.js`, `surface.d.ts`, `pack.json`
  or a file under `agents/`.

### 9.2 Tests

A version is published only when its packs pass. A publish that carries a
pack runs that pack's library tests (section 7) before it accepts the
version.

- **Refused with the failures.** If a test fails, the publish is refused with
  `tests_failed`, naming each failing case, what was expected and what came
  back, and the documents' difference. Whoever published fixes the pack and
  publishes again. The previous version stays the artifact's current one,
  page and pack together.
- **Failed, inconclusive.** Only an assertion that does not hold is a
  failure. A test that runs out of CPU or memory, or a suite that outlasts
  the time a publish may spend on tests (environment), is inconclusive: it is
  run once more, and if it still cannot be decided the publish is refused
  with `tests_inconclusive` and says why, and the person may publish the
  version anyway. A busy machine can delay a publish and never fail a pack.
- **Kept by hash, API version and Clax build.** A result is kept under
  `(pack hash, Pack API major.minor, Clax build)`, so a publish that carries
  an unchanged pack does not run its tests again on the same build.
- **A new Clax build.** Tests use scratch stores, so a new build runs the
  tests of every hash in force before it serves anything: on a person's own
  Clax before the upgrade is taken, on a hosted Clax before a deploy. A hash
  that fails on a build already serving has no earlier version to fall back
  on: it is out of force, its calls answer `forbidden`, until a version whose
  packs pass is published.

### 9.3 Runs pin what they started with

A run records the artifact, the version, and each pack's hash, and keeps the
pack's files in its own content, so a parked run resumes after the clax is
republished, and its library goes on being given the Pack API version its
pack names.

### 9.4 `data`: when the stored shape changes

Documents have no schema, and a new library meets what an old one wrote.
`data` (2.1) tells Clax which hashes write the same shape:

- A hash that is serving and whose `data` is lower than the in-force hash's
  may read and may not write. Its library's `db.batch` answers `forbidden`
  with the reason `pack_data_changed`, so a run parked on the old library
  cannot write the old shape over the new one. Its reads go on.
- A hash whose `data` equals the in-force hash's writes as before.
- Clax never migrates documents and never adds a field to them. A library
  reads every shape written since the oldest `data` still present in the
  documents, and upgrades a document when it writes it. A library test may
  seed documents of an older shape to prove it.

---

## 10. The pack hash

Approval and runs name a pack by its hash. Two implementations agree on it
so:

1. Take every file of the pack. After validation (1.2) these are regular
   files only, every path ASCII, every file UTF-8 with line feeds only, no
   byte-order mark and no carriage return.
2. For each file, `P` is its path relative to the pack's directory, segments
   joined by `/`, with no leading `./` (`agents/groomer.json`), and `D` is the
   SHA-256 of its bytes exactly as stored, in 64 lowercase hex digits.
3. Sort the files by `P`, comparing bytes (for ASCII paths, the order of
   `LC_ALL=C sort`).
4. The listing is, for each file in that order, `D`, two spaces, `P` and a
   line feed: the format of `shasum -a 256`'s output. A pack with
   dependencies (`needs.packs`, 8.10) has, before its files' lines, one line
   for each pack it depends on, in the byte order of their names: that pack's
   own hash in hex, two spaces, `@` and its name, and a line feed. `@` cannot
   start a path of a pack (1.2). A pack with no dependencies has no such
   line, so its hash is the hash of its files alone.
5. The pack hash is the SHA-256 of the listing's bytes, in lowercase hex,
   shown as `sha256:<hex>`.

Text encoding and line endings are not normalised, because they cannot vary:
a file that is not UTF-8, carries a byte-order mark or holds a carriage
return is refused before any hash is taken (`not_text`). So a checkout that
turns line feeds into CRLF is refused rather than hashed as a different pack.
No Unicode normalisation is applied to contents; paths are ASCII.

The hash covers `pack.json` (so the Pack API version), the surface (so the
pack's name), the library, every skill, agent, case and referenced text file.
It does not cover `clax.json` or anything outside `packs/<name>/`. Directories
are not listed: a directory with no file is not part of the pack.

The listing can be made with standard tools:

```text
cd packs/board
find . -type f | sed 's|^\./||' | LC_ALL=C sort |
  while read -r p; do printf '%s  %s\n' "$(shasum -a 256 "$p" | cut -d' ' -f1)" "$p"; done |
  shasum -a 256
```

---

## 11. Every refusal, in the order a validator checks

A publish that carries packs, and `clax pack check`, run these checks. Each
refusal names the file (its path from the clax's root, such as
`packs/board/agents/groomer.json`), the place in it (a JSON Pointer such as
`/needs/db/read/2`, or a line of `lib.js` or `surface.d.ts`), and what is
wrong, showing any value it quotes cut short and escaped.

The validator reports every refusal it finds, up to 64 (environment), then
how many files have a refusal it leaves out. Within one file it stops at that file's
first refusal. A check that needs an earlier stage's result is skipped when
that stage failed: no answerer, skill, agent or case of a pack is checked
when its `pack.json` or surface fails. C14 and C15 read the other pack's
surface and `page`, so every surface is read (D) before them, and a
dependency on a pack whose surface is refused is not checked. E1 and E2
refuse `pack.json`, E3 to E8 `lib.js` and E9 `surface.d.ts`.

| # | Code | Refused when | The message names |
|---|---|---|---|
| **A** | | **The clax** | |
| A1 | `invalid_field` | `clax.json`'s `bot.packs` is not an array of strings, or a publish refuses `clax.json` (`clax_core::manifest::read`, `clax_core::capabilities::validate`: a member it does not have, a `bot` without `packs`, a declaration it refuses). A key given twice is refused here `invalid_json`, though Clax's reader takes the last | The member, or the reader's message |
| A2 | `duplicate_entry` | A name is listed twice in `bot.packs` | The name |
| A3 | `invalid_name` | A listed name breaks the pack grammar (1.3) | The name, the grammar |
| A4 | `missing_pack` | A listed name has no directory `packs/<name>/` holding a file | The name |
| A5 | `unlisted_pack` | A directory under `packs/` is not listed | The directory |
| A6 | `too_many_packs` | More packs than the environment allows (default 7) | The count, the limit |
| **B** | | **A pack's files** | |
| B1 | `unexpected_file` | A path breaks 1.2's path rules (a segment starting with `.`, a character outside the set, too deep), or a file or directory is in no place the layout has, or a `.json` file outside `skills/`, `agents/`, `cases/` and the root's `pack.json`, or a path is not a regular file (a symbolic link) | The path |
| B2 | `missing_file` | `pack.json` or `surface.d.ts` is missing | The file |
| B3 | `invalid_name` | An entry's file name breaks the skill, agent or case grammar | The path, the grammar |
| B4 | `too_large` | A file is over its size limit (1.5) | The path, its size, the limit |
| B5 | `not_text` | A file is not UTF-8, starts with a byte-order mark, or holds a carriage return or a control character other than tab and line feed | The path, the line, the byte's code |
| B6 | `hidden_character` | A file holds a character `clax_surface::hidden` refuses | The path, the line, the code point (never the character) |
| **C** | | **`pack.json`** | |
| C1 | `invalid_json` | It is not JSON, or an object repeats a key | The line |
| C2 | `invalid_field` | The document is not an object | The pointer `""` |
| C3 | `missing_field` | `clax_pack` is missing | The member |
| C4 | `invalid_version` | `clax_pack` is not `major.minor` (2.3): three parts, a suffix, a leading zero, not a string | The value, "write major.minor" |
| C5 | `unsupported_version` | The major is not spoken, or the minor is higher than this Clax has (2.3). Reuses `CODE_UNSUPPORTED_VERSION`, `wire.rs:70` | The version; the versions this Clax speaks; for a minor, the Clax version needed |
| C6 | `unknown_field` | A member the named version does not have | The pointer |
| C7 | `invalid_field` | A member of the wrong type, `null`, a `data` out of range, or a `page` entry, a key of `needs.packs` or an operation it names that breaks its grammar (2.2) | The pointer, the type expected |
| C8 | `invalid_path` | A `needs.db` pattern breaks the grammar of 3.1 | The pointer, the pattern |
| C9 | `private_path` | A pattern starts with `data/users` | The pointer, the pattern |
| C10 | `duplicate_entry` | A pattern repeated in one list, or a name repeated in `page` | The pointer |
| C11 | `too_large` | More patterns in a list than the environment allows | The list, the limit |
| C12 | `unknown_pack` | A key of `needs.packs` is not a pack listed in `clax.json` | The pointer, the name |
| C13 | `dependency_cycle` | A pack names itself in `needs.packs`, or the dependencies form a cycle | The packs of the cycle, in order |
| C14 | `unknown_operation` | `needs.packs` names an operation the other pack does not have | The pointer, the name |
| C15 | `not_library_operation` | `needs.packs` names an operation the other pack's page answers | The pointer, the operation |
| C16 | `missing_capability` | `needs.db` names a pattern and `clax.json` declares no `db` capability (2.1), as the capabilities' validator reads it (`{"db": null}` declares none) | The pointer `/needs/db`, the capability |
| C17 | `dependency_refused` | A pack that passed its own checks depends on a pack that is refused, or that is in a cycle of others | The pointer `/needs/packs/<pack>`, the pack |
| **D** | | **`surface.d.ts`** | |
| D1 | `reserved_name` | The pack's name is reserved (1.3). Checked on the directory's name before the file is read: the surface crate refuses a surface of a reserved name itself, as `invalid_definition` | The name, why it is reserved |
| D2 | `invalid_definition` | It does not read as a host's surface (`clax_surface::parse` and its checks, as `Author::Host`). Reuses `CODE_INVALID_DEFINITION`, `wire.rs:68` | The surface crate's message and line |
| D3 | `name_mismatch` | Its `declare const` name is not the directory's. Reuses `CODE_NAME_MISMATCH`, `wire.rs:72` | Both names |
| **E** | | **Who answers** | |
| E1 | `unknown_operation` | A `page` entry names no operation of the surface | The pointer, the name |
| E2 | `page_lists_waits` | A `page` entry names an operation tagged `@waits` | The pointer, the operation |
| E3 | `missing_file` | The library answers an operation and there is no `lib.js` | The operations |
| E4 | `unexpected_file` | There is a `lib.js` and the library answers no operation | `lib.js` |
| E5 | `library_syntax` | `lib.js` does not parse as a module, or holds an early error of strict code 8.3 lists. `too_large` at this step when the system will not give the stack its parse needs (8.3) | The parser's message, the line |
| E6 | `library_module` | `lib.js` uses module syntax 8.3 refuses, HTML-like comments included | The construct, the line |
| E7 | `missing_export` | A library operation has no export of its name below the surface | The operation |
| E8 | `unexpected_export` | An export names no library operation (or one the page answers) | The export name, the line |
| E9 | `library_content` | A library operation's result type holds `Content` or `Image`, written there or in an interface it reaches, which a library cannot make. A refusal of `surface.d.ts` | The operation |
| **F** | | **Each skill** | |
| F1 | `invalid_json` | Not JSON, or a key repeated | The line |
| F2 | `unknown_field` | A member 4.1 does not name | The pointer |
| F3 | `missing_field` | `description`, `about` or `text` is missing | The member |
| F4 | `invalid_field` | A member of the wrong type, `null`, an empty `about`, a `description` that is not one line | The pointer |
| F5 | `invalid_pattern` | An `about` entry does not parse as a `Pattern` | The pointer, the parser's message |
| F6 | `duplicate_entry` | An `about` entry repeated | The pointer |
| F7 | `pattern_matches_nothing` | An `about` entry matches no operation of the pack | The pointer, the pattern |
| F8 | `invalid_reference` | `text.file` breaks 1.4 | The pointer, the path |
| F9 | `missing_reference` | `text.file` names no file of the pack | The pointer, the resolved path |
| F10 | `too_large` | The description or the text is over its limit | The pointer, the size, the limit |
| F11 | `too_many_skills` | More skills than the environment allows | The count, the limit |
| **G** | | **Each agent** | |
| G1 | `invalid_json` | Not JSON, or a key repeated | The line |
| G2 | `unknown_field` | A member 5.1 does not name, here or in `limits` | The pointer |
| G3 | `missing_field` | `kind`, `allow` or `words` is missing | The member |
| G4 | `invalid_field` | A member of the wrong type, `null`, a bad `model` name, a limit out of range | The pointer |
| G5 | `unknown_kind` | `kind` is not a kind of the surface | The kind; the kinds there are |
| G6 | `invalid_pattern` | An `allow` entry does not parse | The pointer, the parser's message |
| G7 | `duplicate_entry` | An `allow` entry repeated | The pointer |
| G8 | `pattern_matches_nothing` | An `allow` entry matches no operation of the pack | The pointer, the pattern |
| G9 | `invalid_reference` | `words.file` breaks 1.4 | The pointer, the path |
| G10 | `missing_reference` | `words.file` names no file | The pointer, the resolved path |
| G11 | `too_large` | The words are over their limit | The size, the limit |
| G12 | `too_many_agents` | More agents than the environment allows | The count, the limit |
| **H** | | **Each case** | |
| H1 | `invalid_json` | Not JSON, or a key repeated | The line |
| H2 | `reserved_field` | A member reserved for a later version (7.5) | The member, "reserved for evals and replays in a later minor version" |
| H3 | `unknown_field` | Any other member 7.1 or 7.3 does not name | The pointer |
| H4 | `missing_field` | `test` or `expect` is missing, or `expect` has neither `result` nor `error` | The member |
| H5 | `invalid_field` | A member of the wrong type, `null`, or both `result` and `error` | The pointer |
| H6 | `unknown_operation` | `test` names no operation of the pack | The name |
| H7 | `not_library_operation` | `test` names an operation the page answers | The operation |
| H8 | `invalid_path` | A seeded or expected collection path, or document ID, breaks its grammar | The pointer |
| H9 | `invalid_document` | A seeded or expected body is not a document the store takes (7.2) | The pointer, the store's message |
| H10 | `invalid_args` | `args` fails the operation's `check_args` | The surface crate's message |
| H11 | `invalid_result` | `expect.result` is not a value of the operation's result type | The surface crate's message |
| H12 | `undeclared_error` | `expect.error` is not a `@throws` code of the operation, `conflict`, `forbidden`, `invalid_result` or `provider_error` | The code, the codes allowed |
| **I** | | **The whole pack** | |
| I1 | `unexpected_file` | A text file under `skills/` or `agents/` that no entry references, or any non-entry file under `cases/` | The path |

Four refusals share a row's step with another code: a `clax.json` that is
not JSON is refused `invalid_json` at A1; a skill's description or text, or
an agent's words, written inline and holding a character
`hidden_character` refuses (5.4) is refused so at F4 or G4; a file
reference to an empty file is refused `invalid_field` at F9 or G10; and a
file directly in `packs/` is refused `unexpected_file` with B1. A text file
under `skills/` or `agents/` is held at B4 to the limit of a skill's text or
an agent's words, so F10 and G11 hold text written inline. I1 is checked for
`skills/` and for `agents/` only when every entry there was read without a
refusal, since a refused entry's reference is not known.

Not checked here, because the files cannot decide them: whether the tests
pass (the publish runs them before it accepts the version, 9.2); whether the
hash is in force or serving and the person may reach its collections (on
every call, `forbidden`, 9.1); whether an agent's tier exists and its limits
fit this Clax (at run start, `invalid_settings`); whether there are credits
(at every step).

### 11.1 A write to `clax:agents` (section 6)

Checked on every write, from any writer. The write is refused with the
store's invalid-argument error, whose message starts with the code.

| # | Code | Refused when | The message names |
|---|---|---|---|
| V1 | `invalid_path` | The write names a collection below `clax:agents` | The path |
| V2 | `invalid_name` | The document's ID breaks the agent-name grammar | The ID |
| V3 | `invalid_field` | The document after the write is not an object, or a member has the wrong type or is `null`, or `base` is not `<pack>/<agent>` | The pointer |
| V4 | `missing_field` | `base` is missing | The member |
| V5 | `unknown_field` | A member 6.2 does not name, here or in `limits` | The pointer |
| V6 | `invalid_pattern` | An `allow` entry does not parse | The pointer, the parser's message |
| V7 | `duplicate_entry` | An `allow` entry repeated | The pointer |
| V8 | `too_large` | `words` over its limit | The size, the limit |
| V9 | `hidden_character` | `words` holds a character `hidden_character` refuses | The code point |

### 11.2 When a run starts

| # | Code | Refused when | The message names |
|---|---|---|---|
| S1 | `unknown_agent` | The agent, or a variant's `base`, names no agent of a pack of this clax with a hash in force | The name |
| S2 | `agent_stale` | A variant's `allow` pattern matches no operation the base allows (6.5) | The variant, the patterns |
| S3 | `agent_widens` | A variant's `model` or a limit is above the base's (6.5) | The variant, the field, the base's value |
| S4 | `invalid_settings` | A tier this Clax does not have, or a limit beyond the environment's (5.5, 6.5). Reuses `CODE_INVALID_SETTINGS`, `wire.rs:74` | The agent or variant, the field, what this Clax allows |

A run already started on a major of the Pack API that is later retired ends
`failed` with the reason `pack_api_retired` (2.3).

### 11.3 When a library is called (section 8)

Not refusals of the validator, listed for one place to find them:
`invalid_args`, `forbidden` (outside `needs`, a withdrawn hash, a person who
may no longer reach the clax, and `pack_data_changed` for a write), `one_write`
(a second `db.batch` in one call), `invalid` (a batch entry not pinned to the
version read), `conflict` (passed on, never retried), and the settlements of
8.8: `invalid_result`, `provider_error`, `unavailable`, `replay_diverged`.

---

## 12. A complete example: the `board` pack

A kanban board. Cards are documents of `cards` (ID: the card's; body:
`title`, `column`, and `archived` when archived). Columns are documents of
`columns` (ID: the column's name; body: `position`, `wip_limit` when the
column has one, and `revision`, which a move into a limited column raises). The library answers `cards`, `move` and `columns.list`; the
page answers `selection` (listed) and `ask` (tagged `@waits`). One variant
narrows the pack's agent.

### `clax.json`

```json
{"capabilities": {"db": {}}, "bot": {"packs": ["board"]}}
```

### `packs/board/pack.json`

```json
{
  "clax_pack": "1.0",
  "needs": {
    "db": { "read": ["cards", "columns"], "write": ["cards", "columns"] }
  },
  "data": 1,
  "page": ["selection"]
}
```

### `packs/board/surface.d.ts`

```ts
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
  /** A column's name is its document ID; columns are shown by `position`. */
  columns: {
    /** Every column, in order, with its work-in-progress limit when it has one. @read */
    list(): Promise<Column[]>;
  };
};
interface Card {
  id: string;
  title: string;
  column: string;
}
interface Column {
  name: string;
  /** The most cards the column may hold; none when left out. */
  wip_limit?: Int;
}
interface Kinds {
  /**
   * The request is a task about the board, in the person's words.
   * @allow board.*
   */
  task(request: Task, message?: Followup): Outcome;
}
interface Task {
  ask: Instruction;
  cards?: string[];
}
interface Followup {
  ask: Instruction;
}
interface Outcome {
  summary: string;
  moved: string[];
}
```

### `packs/board/lib.js`

```js
// The board's library: one call of one operation per fresh sandbox.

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

function asCard(doc) {
  return { id: doc.id, title: doc.data.title, column: doc.data.column };
}

export async function cards() {
  const docs = await allDocs("cards");
  return docs.filter((d) => !d.data.archived).map(asCard);
}

export async function move(id, to) {
  const card = await clax.db.get("cards", id);
  if (card === null || card.data.archived) {
    throw clax.error("not_found", `there is no card ${id}`);
  }
  const column = await clax.db.get("columns", to);
  if (column === null) {
    throw clax.error("not_found", `there is no column ${to}`);
  }
  const writes = [
    { op: "update", collection: "cards", id, data: { column: to }, if_version: card.version },
  ];
  const limit = column.data.wip_limit;
  if (card.data.column !== to && typeof limit === "number") {
    const held = (await clax.db.query("cards", { column: to })).filter((d) => !d.data.archived);
    if (held.length >= limit) {
      throw clax.error("wip_limit", `${to} holds ${held.length} cards; its limit is ${limit}`);
    }
    // The limit spans documents, and a batch guards only what it writes.
    // Every move into a limited column also writes the column, pinned, so
    // two such moves at once cannot both land.
    writes.push({
      op: "update",
      collection: "columns",
      id: to,
      data: { revision: (column.data.revision ?? 0) + 1 },
      if_version: column.version,
    });
  }
  // The call's one write: a batch, pinned to the versions read. A conflict
  // (another run moved the card, or moved a card into the column, first)
  // ends the call with that code, which move declares; the library never
  // retries.
  await clax.db.batch(writes);
  return { id, title: card.data.title, column: to };
}

async function listColumns() {
  const docs = await allDocs("columns");
  docs.sort((a, b) => a.data.position - b.data.position);
  return docs.map((d) =>
    typeof d.data.wip_limit === "number" ? { name: d.id, wip_limit: d.data.wip_limit } : { name: d.id },
  );
}

export { listColumns as "columns.list" };
```

### `packs/board/skills/wip-limits.json`

```json
{
  "description": "How to move cards without breaking a column's work-in-progress limit.",
  "about": ["board.move", "board.cards"],
  "text": { "file": "wip-limits.md" }
}
```

### `packs/board/skills/wip-limits.md`

```text
# Work-in-progress limits

A column with a `wip_limit` holds at most that many cards that are not
archived. Read the columns with `board.columns.list()` before moving
several cards into one column, and move cards out of a full column
before moving others in.

`board.move` throws `wip_limit` when the column is full. Do not retry
the same move: tell the person which column is full and what you left
where it was.
```

### `packs/board/agents/groomer.json`

```json
{
  "kind": "task",
  "allow": ["board.cards", "board.move", "board.columns.list"],
  "model": "quick",
  "limits": { "max_steps": 8 },
  "words": { "file": "groomer.txt" }
}
```

### `packs/board/agents/groomer.txt`

```text
You groom the board. Read the cards and the columns. Move each card
whose title starts with "Done:" to the column Done, within every
column's work-in-progress limit, and say in your summary what you moved
and what you could not move.
```

### `packs/board/cases/move-archived.json`

```json
{
  "test": "board.move",
  "documents": {
    "cards": { "c1": { "title": "Old", "column": "Done", "archived": true } },
    "columns": { "Doing": { "position": 1 }, "Done": { "position": 2 } }
  },
  "args": ["c1", "Doing"],
  "expect": { "error": "not_found", "documents": "unchanged" }
}
```

### `packs/board/cases/move-to-doing.json`

```json
{
  "test": "board.move",
  "documents": {
    "cards": {
      "c1": { "title": "Write the spec", "column": "Backlog" },
      "c2": { "title": "Review", "column": "Doing" }
    },
    "columns": {
      "Backlog": { "position": 0 },
      "Doing": { "position": 1, "wip_limit": 2 },
      "Done": { "position": 2 }
    }
  },
  "args": ["c1", "Doing"],
  "expect": {
    "result": { "id": "c1", "title": "Write the spec", "column": "Doing" },
    "documents": {
      "cards": {
        "c1": { "title": "Write the spec", "column": "Doing" },
        "c2": { "title": "Review", "column": "Doing" }
      },
      "columns": {
        "Backlog": { "position": 0 },
        "Doing": { "position": 1, "wip_limit": 2, "revision": 1 },
        "Done": { "position": 2 }
      }
    }
  }
}
```

### The variant `clax:agents/triage-mine` (a document of the clax, not a file of the pack)

```json
{
  "base": "board/groomer",
  "allow": ["board.cards", "board.move"],
  "model": "quick",
  "limits": { "max_steps": 4 },
  "words": "Only look at the Backlog column. Never move cards out of Done."
}
```

### The pack hash

The listing of section 10 for these files:

```text
510e3c889a13026241442be0f79306b5fa20d244635b6f082558687ef46c1e29  agents/groomer.json
008fba5f2360a7fb765c99fb56097714e6f1bcaac7d6fa7a1d31c1717631cd6b  agents/groomer.txt
75cadcbb90debe6d6d8e4c313e5758c0e3d8bb213b9e9a23a00c95c46e4c90e7  cases/move-archived.json
0ba94caf61228b847215d0398762d415eb8f6e701d1af80e4e76cf12285b9cb4  cases/move-to-doing.json
1ff597ac7b4f3852fe09887b89198bed6f38a341f2f1af56f7e1abb53bf8b44b  lib.js
127530d57fbcfabb317e5b7aa2ccc2e0bb45332b8a13fd212dcb94cc3c795529  pack.json
b61f02ab922064132b5a8fd9af116a8e8d82d87f469701d7e2206af2b3d0cb63  skills/wip-limits.json
e463a6d738cdc27762a7e565ca1b0da2b5923ee3b85f2b3155286e029abd3764  skills/wip-limits.md
f43f9339d589a18160862ef7665fd443da9cc19083a84c091eae2f8f16ae4590  surface.d.ts
```

and the pack hash, the SHA-256 of those bytes: `sha256:cf89c818baf895c740d247276018525cf23ffcdab0980aa8d245df974d017771`. The variant is not part of it.

### The example checked against the rules

- **Layout (1).** Three fixed root files, entries directly in `skills/`,
  `agents/`, `cases/`; the two text files are referenced (`wip-limits.md` by
  `wip-limits.json`, `groomer.txt` by `groomer.json`); no other file. Names
  `board`, `wip-limits`, `groomer`, `move-archived`, `move-to-doing` fit their
  grammars. Every file is ASCII with line feeds only.
- **`pack.json` (2, 3).** `clax_pack` is `1.0`, two parts. `data` is 1.
  `cards` and `columns` are one-segment collection patterns, each in `read`
  and in `write`. `page` names
  `selection`, an operation not tagged `@waits`. `ask` is tagged `@waits`, so
  it is the page's unlisted.
- **Surface.** One `declare const board`, every operation documented with
  one access tag, `@throws` codes in the grammar and none a core code;
  `Card`, `Column`, `Task`, `Followup` and `Outcome` are declared;
  `Instruction` appears only in the kind's request and message and in the
  result of the `@waits` operation `ask`; the kind's result `Outcome` is an
  interface; `task` has `@allow board.*`.
- **Answerers (8.1).** Library operations: `cards`, `move`, `columns.list`.
  Static exports: `cards`, `move` (declarations) and `columns.list` (clause,
  bound to the top-level `async function listColumns`). They are equal. No
  library operation's result holds `Content`.
- **Library calls against `needs` and the one-write rule (8.5, 8.6).**
  `cards` and `columns.list` only read (`db.list` of `cards`, of `columns`).
  `move` reads `cards` and `columns` (`get`, `query`), then makes its one
  write: a `db.batch` of an `update` of `cards/<id>` and, when the target
  column has a limit, an `update` of `columns/<to>`, each pinned to the
  version it read. `cards` and `columns` are in `write`. Two moves into one
  limited column both write that column, so the second answers `conflict`
  and the limit holds. No library calls `set`, `update` or `delete`.
- **Skill (4).** `board.move` and `board.cards` each match an operation.
  Text by file, under 16 KiB.
- **Agent (5).** `task` is a kind; each `allow` pattern names an operation;
  `quick` fits the tier grammar; `max_steps` is 8.
- **`move-archived` (7).** `board.move` is a library operation; `["c1",
  "Doing"]` fits `(id: string, to: string)`. The library reads `cards/c1`,
  finds it archived and throws `clax.error("not_found", …)`; `move` declares
  `not_found`, so the outcome is `not_found`. No batch was sent, so the store
  equals the seed: `"unchanged"` holds.
- **`move-to-doing` (7).** `cards/c1` exists at version 1 and is not
  archived; `columns/Doing` exists with `wip_limit` 2; `c1` is in `Backlog`,
  so the limit is checked: `db.query("cards", {column: "Doing"})` answers
  `c2` alone, 1 is below 2; the batch updates `cards/c1` with
  `{column: "Doing"}` and `columns/Doing` with `{revision: 1}`, each with
  `if_version: 1`, the version read. The result
  `{"id": "c1", "title": "Write the spec", "column": "Doing"}` is a `Card`
  (three required strings, no other field) and equals `expect.result`. The
  store after differs from the seed only in `cards/c1`'s `column` and
  `columns/Doing`'s `revision`, which is `expect.documents`.
- **The variant (6).** At write: an object with `base` of the form
  `<pack>/<agent>`, known members only, two parsing patterns, 62 bytes of
  words. At start: `board/groomer` exists; *B* is `board.cards`, `board.move`
  and `board.columns.list` (the agent's `allow`, all inside the kind's
  `board.*`); `board.cards` and `board.move` each match an operation of *B*;
  `quick` is not above `quick`; `max_steps` 4 is not above 8. The run holds
  `board.cards` and `board.move`, on `quick`, for at most 4 steps.

---

## 13. Run state and long-lived state

What the scripts of a run may keep, from one script to the next and from one
run to the next. None of it is a file of a pack. It is here because a pack's
author needs it to know what a run of the pack's agent can remember, and
because a pack's library has none of it (13.9).

The names `state` and `kept`, and the start option `kept`, are placeholders
(14.2). *Run state* is defined by the browser design
(`docs/superpowers/specs/2026-11-19-claxbot-browser-design.md`, section 17, on
the branch of pull request 144, not merged); this text relies on it and
changes none of it.

### 13.1 The levels

| Level | Lives for | Written by | Written how |
|---|---|---|---|
| A script's own variables | One script | That script | Ordinary JavaScript |
| Run state: the global `state` | One run, from script to script | The run | Plain assignment, written out when a script ends and committed with its step |
| Long-lived state: the global `kept` | From run to run, until deleted | Any number of runs at once | Transactions over its parts (13.5) |
| Documents | Until deleted | Any number of runs, and the page | Pinned batches, through a pack's library (8.6) |

A run always has run state. It has long-lived state only when it was started
on one (13.2). Both hold the same kinds of value (13.3).

### 13.2 Naming a long-lived state

A long-lived state belongs to one clax and has a name: one or more segments
joined by `/`, each a segment of the store's own grammar
(`clax_core::db::segment_ok`, `crates/clax-core/src/db.rs:122-130`: 1 to 200
bytes of ASCII letters, digits and `_ - . ~ : @ +`, not `.` or `..`), the
whole name within the store's path limits (`MAX_PATH_BYTES`, `db.rs:14`, and
16 segments, `MAX_SEGMENTS`, `db.rs:16`):
`triage`, `triage/c1`. A name that breaks this is refused (`invalid_name`).

- **A run is started on at most one,** named by the start message's `kept`
  member, a string: `bot.start("board/groomer", request, { kept: "triage/c1" })`.
  An agent file and a variant do not name one: whoever starts the run does.
- **It needs no creating.** A name nothing was committed to reads as a state
  with no parts.
- **Without it,** the run's scripts have no global `kept`.
- **Starting on a state takes a grant** (13.8). A start without one is
  refused `forbidden`.

### 13.3 What either level may hold

What run state keeps: JSON values (`null`, booleans, finite numbers, strings,
arrays, plain objects) and Clax's handles, such as a browser `Page`, each
kept as a reference to a handle entry and restored as a working object.
Nothing else: no function, symbol, `bigint`, cycle, `Date`, `Map`, `Set`,
class instance or error, no member named `$clax`, nothing nested deeper than
64 levels.

| | Run state | Long-lived state |
|---|---|---|
| Size | 64 KiB encoded | 64 KiB encoded for each part, the cap run state has. A state has no limit of its own on parts or total size: each part counts as one document against the clax's document quota (`MAX_DOCS`, 5,000 an artifact, a constant of `crates/clax-store/src/docs.rs`) |
| A value that cannot be kept | Left out, and listed in the script's result with its path and why | The transaction is refused `invalid`, naming the path and why; nothing is written |

Neither drops a value silently.

### 13.4 Parts, and reading them

A long-lived state's *parts* are its top-level members. Each part has a
version of its own, a whole number from 1 that every commit of the part
raises. A part's name is one segment of the store's grammar (13.2), and not
`update`, which is the method's. A change anywhere inside a part is a change
to the part.

- **A script reads a snapshot.** Before a script runs, `kept` is set to an
  object holding every part as it was last committed. It does not change
  while the script runs, whatever other runs commit and whatever this script
  commits: what `kept.update` answers is the way to see a new value.
- **It cannot be assigned to.** `kept` and its parts are frozen: assigning
  to `kept`, to a part, or inside one throws a `TypeError`, as does
  `delete`. Long-lived state is written only by `kept.update` (13.5).
- **A step keeps the snapshot it began with,** as the parts' names and
  versions, so a step executed again (a crash, a park, a failed commit)
  begins with the same `kept` and makes the calls it made. A version a step
  still names is kept until that step is committed or its run ends.

### 13.5 `kept.update`: a transaction over parts

```ts
/** Replaces one part with what `fn` returns for its committed value. */
update<T>(part: string, fn: (value: unknown) => T): Promise<T>;
/** Replaces several parts, all or none. `fn` returns one value for each, in order. */
update<T extends unknown[]>(parts: string[], fn: (values: unknown[]) => T): Promise<T>;
```

```js
await kept.update("seen", (seen) => [...(seen ?? []), card.id]);

const [queue, claims] = await kept.update(["queue", "claims"], ([queue, claims]) => {
  const [next, ...rest] = queue ?? [];
  return [rest, { ...(claims ?? {}), [next]: me }];
});
```

- **The parts.** One name, or an array of names, each once, as many as one
  batch of the store takes (50 writes,
  `clax_store::app_data::check_batch`): a transaction is one batch. A part
  that does not exist has the value `undefined`.
- **The function.** `fn` is called with the committed value of the one part,
  or with an array of the committed values in the order named. It returns
  the new value, or an array of as many new values. Returning `undefined`
  for a part deletes the part.
- **`fn` is synchronous.** A function that returns a promise or any
  thenable rejects the update with a `TypeError` and writes nothing. So `fn`
  cannot make a call or wait on anything, and it is safe to call again.
- **All or nothing.** Every part named is replaced together, or none is.
- **A conflict is retried.** If another run committed one of the parts
  between the read and the commit, `fn` is called again with the fresh
  values. `fn` may therefore be called several times and must depend only on
  the values it is given. There is no count of tries of its own: each try is
  two host calls (below), and a script already has a limit on its calls. An
  update whose next try the script's remaining calls cannot cover rejects
  with the host error `conflict` instead of making it.
- **It commits at the call.** A committed update stands whatever the script
  does next: it is not undone when the script throws, is stopped, or its
  step is not committed.
- **The answer** is what was committed: the one new value, or the array.
- **If `fn` throws,** the update rejects with what it threw and writes
  nothing.

How it is carried out, which fixes its replay:

1. The prelude makes the host call `kept.read(parts)`, answered with each
   part's value and version.
2. It calls `fn`, and encodes what `fn` returned as run state is encoded
   (13.3). A value that cannot be kept rejects the update with `invalid`.
3. It makes the host call `kept.commit(parts, versions, values)`. The host
   writes the parts in one batch of the store, each pinned to the version
   read, under the call's operation ID: all land or none do, and the same
   call made again answers what it answered and writes nothing.
4. On `conflict`, back to 1.

Each host call is journaled at its own place, as every call of a script is,
and counts against the script's call limit: an update that succeeds at once
is two calls. A step executed again is answered from the journal, in the
same order, so `fn` is called as many times as it was and nothing is written
twice.

Refusals of a host call, each a host error the update rejects with:
`invalid_args` (a name that breaks 13.4, a name repeated, more parts than a
batch takes, as many values as parts not returned), `invalid` (a value that
cannot be kept, or a part over its size), `conflict` (the script's calls
cannot cover another try), `forbidden` (the run may no longer use the state,
13.8), and the store's own refusal when the clax's document quota is full.

### 13.6 Runs at once

Any number of runs may be on one long-lived state at once. There is no lock
and no queue.

- Runs that update different parts never meet.
- Runs that update the same part take turns, in the order their commits
  land. Each transaction sees the values the one before it committed.
- **A transaction is isolated only over the parts it names.** Inside `fn`,
  a read of `kept` is the script's snapshot (13.4), which may be older. A
  result that depends on a part must name that part.

So runs can coordinate through a shared state: of two runs taking the first
item of a queue in one update, each gets a different item.

### 13.7 Capabilities, and what people are shown

- **Either level may hold a handle,** and holding one gives nothing. A handle
  carries its own conditions, checked at every call. A browser page's root
  capability holds for the run that opened it only, so another run that
  finds it in a long-lived state is refused when it uses it, and a page
  whose session has ended answers that it has. Authority passes between runs
  by a grant, never by being stored.
- **Shown redacted.** People who may read a run see its run state and the
  long-lived parts its steps read and committed, each handle as
  `"<browser page>"` or `"<browser locator>"`. The handle entries never
  leave the store.
- **Not documents.** Neither level is in the clax's document collections,
  and the page's `db` does not reach either. To show something in the page,
  a pack's library writes a document.

### 13.8 Authority

- **A run starts with no long-lived state.** Being started on one takes a
  grant that names the clax and the state's name. The shape of that grant is
  not defined here (14.2).
- **A child run** may be started on a state only if its parent could be.
- **Checked at every call.** A revoked grant makes the next `kept.read` or
  `kept.commit` answer `forbidden`; what was committed before stands.
- **A run records the state it was started on,** beside its artifact, its
  version and each pack's hash (9.3).

### 13.9 What a pack's library has

Neither level. A library's sandbox has no global `state` and no global
`kept`: nothing is kept between its calls (8.9). This holds for a library
called by a run and for one called by the page (8.11). A library that must
remember something writes a document.

A library test (section 7) therefore involves no state.

---

## 14. Open in this version

### 14.1 Decided here, where the design is silent

Each item is the choice this document made, then the alternative.

1. **Export names.** An operation is exported under its name below the
   surface; a nested one through a string export name
   (`export { listColumns as "columns.list" }`). Alternative: the last name
   only (collides across namespaces), or names joined with `__` (collides
   with identifiers holding `__`).
2. **Export forms.** Only `export async function` declarations and local
   export clauses bound to top-level async function declarations.
   Alternative: also `export const f = async () => …`.
3. **The transform.** `"use strict"; ` on line 1, export syntax replaced by
   spaces, a call line `return await L(...JSON.parse(Q));` at the end.
   Alternative: the arguments as a JSON literal in the code, which turns a
   `"__proto__"` key into a prototype.
4. **`clax.error`** returns a host error, known by identity. It needs a
   prelude option for library scripts, and the code of an uncaught host error
   carried out of the sandbox: `ScriptError`
   (`crates/clax-bot-sandbox/src/lib.rs:676-681`) keeps only a kind and a
   message today, though `Thrown` has the code (`lib.rs:910-920`).
   Alternative: a plain `Error` subclass read by `name`, which a script could
   forge.
5. **`conflict` and `forbidden` pass through** whatever the operation
   declares; other undeclared and core codes settle `invalid_result`, as
   `judge` does. Alternative: require every library `@write` operation to
   declare `@throws conflict`.
6. **Every other library failure** settles `provider_error`, reusing
   `surface.rs:1093` and widening its documented meaning. Alternative: a new
   core code `library_error`.
7. **A second batch** rejects with the new code `one_write`, catchable, and
   any write attempt counts, failed or not. Alternative: end the library at
   once, uncatchable.
8. **Pinning in a batch.** Entries on documents the call read and found pin
   the version of the last read, else `invalid`; a `set` of a document not
   read, or read as absent, carries no pin and creates the document
   (`conflict` when it exists when the batch lands); an `update` or `delete`
   of a document not read keeps the pin it carries.
9. **`data`** defaults to `0`; a write refused for it is `forbidden` with the
   reason `pack_data_changed`, not a code of its own, because `forbidden` is
   what `db.batch` declares.
10. **Writing does not include reading.** Alternative: `write` implies
    `read`.
11. **Private documents.** A pattern written as `data/users/…` is refused; at
    call time no pattern covers `data/users/…` or a `{self}` prefix.
12. **`page` listing a `@waits` operation** is refused, under rule 7.
13. **`lib.js`** exists exactly when the library answers an operation.
14. **Strict files.** Unreferenced files, dotfiles and files outside the
    layout are refused; every file is UTF-8 with line feeds, no byte-order
    mark, no hidden characters; paths ASCII. Alternative: ignore dotfiles and
    normalise line endings before hashing.
15. **File references** are relative to the referencing entry's directory,
    with no `..`, ending in `.md` or `.txt`.
16. **A skill's `text`** may be inline as well as by file.
17. **Agent fields.** `allow` is required and may be empty; `model` defaults
    to `"default"`; `limits` are `max_steps`, `max_run_credits`,
    `max_run_minutes`; beyond the environment's, `invalid_settings` at start.
    Alternative: clamp to the environment's.
18. **Name grammars** for skills, agents, cases and variants: lowercase
    words joined by `-`.
19. **Variants.** The collection `clax:agents` alone is reserved, not every
    `clax:` name; collections below it are refused; `words` is optional; the
    tier order is `quick` < `default` < `complex`; a base limit left out
    leaves the variant bounded only by the environment; a missing base is
    `unknown_agent`, a widening `agent_widens`, beside the design's
    `agent_stale`. Write refusals reuse the store's invalid-argument error
    with the code at the start of its message.
20. **Cases.** One call per file; `args` defaults to `[]`, `documents` to
    `{}`; exactly one of `result` and `error`; `expect.documents` is the whole
    store, versions not compared; a missing return is `null`; a test runs as
    the scratch store's owner with no db rules, clock `0`, seed `0`.
21. **Library clock and seed.** The step's `now_ms`; the seed from the
    SHA-256 of the outer call's journal key.
22. **The hash** is SHA-256 over a `shasum`-format listing sorted by path
    bytes, with no header line, cases included.
23. **A library operation's result may not hold `Content` or `Image`.**
24. **Directories under `packs/` not listed in `clax.json`** are refused.
25. **The validator** reports every refusal up to 64, one per file.
26. **Environment defaults** (1.5): 7 packs, 32 skills, 1,024 agents, 16 KiB
    of skill or agent text, 4 KiB of a variant's words.
27. **A batch guards only what it writes** (8.6). A rule that spans documents
    is kept by writing a shared document, pinned, in the same batch.
    Alternative: a batch entry that pins a document without writing it, and a
    version on a collection that a query could pin; the store has neither.
28. **Dependencies are calls, not imports** (8.10): declared per operation,
    acyclic, each answered in the other pack's own sandbox with its own
    `needs`, and a writing call is the caller's one write. Alternative: a
    library imports another pack's library, which shares a realm and makes
    the caller's reach the union of both packs'.
29. **A pack's hash covers its dependencies' hashes** (section 10), so a
    change to a pack asks again for its dependents. Alternative: a dependent
    keeps its approval, and a person approves a core pack's change once.
30. **The page reaches a library through `claude.pack(name)`** (8.11), which
    loads the file and supplies its `clax`. Alternative: the page imports
    `lib.js` itself and Clax supplies a global `clax`.
31. **In the page, `needs` and the one-write rule are checks, not walls**
    (8.11), since the page's own `db` reaches the same collections.
32. **A long-lived state's parts are its top-level members** (13.4), each
    with a version. Alternative: any path into the state is a part.
33. **`kept` is a frozen snapshot, written only by `kept.update`** (13.4,
    13.5), and an update does not change the snapshot. Alternative: plain
    assignment committed with the step, as run state is, which loses one of
    two runs' writes.
34. **A value that cannot be kept refuses the transaction** (13.3), where
    run state leaves it out and lists it. A transaction is all or nothing, so
    it does not commit part of what `fn` returned.
35. **Every limit is borrowed, none is new** (13.2 to 13.5): a part's size
    is run state's 64 KiB; the parts of one transaction are the store's batch
    limit; the parts of a state count against the clax's document quota; the
    tries of an update are bounded by the script's call limit; names follow
    the store's segment grammar and path limit. Alternative: limits of this
    section's own, which would be numbers with no rule behind them.
36. **An update is two journaled host calls a try** (13.5), so that a
    replay calls `fn` as often as the first run did. Alternative: one host
    call that carries the function's source, which the host cannot run.
37. **A pack that reaches documents needs the `db` capability** (2.1,
    C16), checked against `clax.json` with the pack, since the clax's site
    refuses every document call without it. Alternative: accept the pack and
    let each library call answer `forbidden`.
38. **The module's early errors of strict code** that a parser leaves to
    later analysis (`with`, `delete` of a name, legacy octals, a function
    an export is bound to declared twice) are refused by the validator
    (8.3); the rest of a module's early errors are the engine's, at each
    call. Alternative: a full semantic analysis in the validator.
39. **`lib.js` is parsed on a stack sized from its bytes** (8.3), on a
    thread of its own, as a ClaxBot script is: no text is refused for how
    deep it nests, and one the system cannot reserve the stack for is
    refused `too_large`. Alternative: a bound on nesting checked by a scan
    before the parser, which would have to read JavaScript as the parser
    does and refuses texts the parser takes. On wasm32, which has no
    threads, the parse runs where it is.
40. **HTML-like comments are refused in `lib.js`** (8.3), since a module
    and the script of 8.4 read them differently. Alternative: refuse only
    those the module and the script read differently.
41. **A top-level binding named `clax` is refused** (8.3), beside `JSON`,
    since the page passes `clax` to the function it makes of S′ (8.11)
    and a library is given it. Alternative: let a library shadow `clax`,
    and call the library's copy, not Clax's.
42. **A JSON file of a pack nests at most 128 deep** (1.5), what
    `serde_json` reads by default. Alternative: 32, the depth of a stored
    document.
43. **The count a report gives beyond its refusals is of files** (11), the
    files with a refusal it leaves out, one refusal at most for each.
    Alternative: the count of refusals left out, which one refusal a file
    makes the same number.
44. **A reference to an empty file is refused `invalid_field`** at F9 or
    G10 (11), since a skill's text and an agent's words are not empty.
    Alternative: `missing_reference`.
45. **`clax.json` is read as a publish reads it**, and more strictly: a key
    given twice is refused (A1). Alternative: read only `bot.packs`, which
    passes a file a publish refuses.
46. **U+2028 and U+2029 are refused in every file of a pack** (1.2).
    Alternative: refuse them in `lib.js` only.
47. **A pack is refused for a refused pack it depends on** (C17), with a
    refusal of its own naming that pack. Alternative: withhold its hash
    and say nothing of it.
48. **A skill's, an agent's or a case's name is at most 59 bytes** (1.3),
    so that its file is one segment of 1.2. Alternative: let a segment be
    69 bytes for an entry's file.
49. **A path that is not a regular file is refused inside the check**
    (1.2, B1), so its pack has no hash, and a directory holding no file is
    not part of a clax's packs (1.1). Alternative: refuse an empty
    directory.

### 14.2 Left open by the design

The design settles these, and this text follows it: one write a call is
enforced (8.6); a raised `data` stops the writes of serving hashes (9.4); a
variant's words are data in every run (6.6); every change to a pack asks
(9.1); the page may call a pack's library, and a pack may call other packs
of its clax (8.10, 8.11); a version is published only when its packs pass
(9.2); a run has run state and may be started on a long-lived state, which
is written by transactions over its parts (section 13).

Still open:

- **The names** of the two levels and of the start option (the design's section 9, "Open"). This text writes `state` and `kept`.
- **The grant** that lets a run be started on a long-lived state (13.8): its
  access type and actions, and who may issue it.
- **Who deletes a long-lived state,** and when one nothing has read for a
  long time may be removed.
- **Run state is not merged.** Section 13 relies on pull request 144's
  `state`; if that changes before it lands, 13.3 and 13.7 change with it.

- **Whether cases are inside the approved hash.** This text keeps them
  inside, so editing a test asks for approval again; the alternative gives
  cases a hash of their own that keys results only.
- **Depth and breadth limits** for runs that start runs, and the child-run
  operation itself, which does not exist (`clax.d.ts` has no `runs`
  namespace).
- **`db.batch` on Clax's own surface** for the model's scripts: the design
  notes it is missing and this text gives it to libraries only.
- **Whether a deleted clax's runs are cancelled** is stated by the design but
  not built: deleting an artifact deletes its documents and leaves its runs.

### 14.3 Where this text and the design were made to agree

- The manifest's version is `major.minor`; patch numbers are the text's.
- A skill's `about` names operations or allow patterns of the pack; the
  design's example is `["board.move", "board.cards"]`, which this text's
  example uses. An exact pattern still names an operation, never a namespace
  (`allow.rs:8-21`), so `board.columns` alone would match nothing here.
- The surface of the design's section 3 declares `Card`, `Column` and
  `Followup`; this text's example declares the same three.
- Rule 1 reads "data: typed values and the plain text they name", which
  covers the `.md` and `.txt` files skills and agents reference.
- An eval's fixture is reserved as `fixture`, so a case's `documents` has one
  shape: an inline store.
- Approval has three states (9.1).

### 14.4 Where the design or its findings disagree with the code

- **`conflict` is not a core code.** The review behind the one-write rule
  says a library needs no `@throws conflict` because `conflict` is a core
  code; `CORE_CODES` (`crates/clax-surface/src/wire.rs:170-189`) does not hold
  it. This text makes `conflict` pass through by its own rule (14.1, item 5).
- **Document errors already lose their codes.** ClaxBot's `host_error`
  (`crates/clax-bot/src/host.rs:60-70`) maps every store document error but
  `Invalid` and `NotFound` to `internal`: a single `db.update` that fails its
  pin answers `internal` today
  (`crates/clax-bot/tests/scenarios/script.writes-the-host-refuses.json`),
  against `clax.d.ts`'s `@throws conflict`. `DocConflict`, `DocPinRequired`,
  `DocNotFound` and `InBatch` (unwrapped to its inner error, keeping its
  entry's index and path) must map to their codes before 8.6 holds.
- **The sandbox runs no modules.** The design writes `lib.js` as a module and
  the sandbox runs a sloppy-mode function body (`check_body`,
  `crates/clax-bot-sandbox/src/lib.rs:834-910`); 8.4 specifies the
  transform.
- **Uncaught errors carry no code out of the sandbox** (14.1, item 4).

