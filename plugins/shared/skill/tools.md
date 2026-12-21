## Tools

Results are one JSON object in a text block, with a `feedback` array: comments
sent to you since your last tool call (usually empty). When it is not empty, a
second text block follows the JSON, starting with `---` and
`[clax] N comments sent to you:`; see "Comment loop". Failures are `{"error": {"code", "message", ...}}` with the
tool result marked as an error. Use absolute paths for every local file
argument.

### publish

Publishes an HTML page as a new artifact or as a new version of an existing one.

Arguments:

- `html` (string) or `file_path` (absolute path to a local HTML file): exactly
  one. Published as `index.html`.
- `files` (object, optional): supporting files keyed by published relative path.
  Each value is `{ "path": "<absolute local file>" }` or
  `{ "content": "...", "encoding": "utf8" | "base64" }` (exactly one of `path`
  and `content`), plus optional `content_type` (inferred from the extension
  otherwise). A `null` value removes a file carried forward from the previous
  version. `index.html` is not allowed here.
- `id` or `url` (string, optional, at most one): the artifact to update. Omit
  both to create a new artifact.
- `if_version` (integer, optional): the version the update is based on.
- `title` (string): required to create an artifact unless the page has a
  non-empty `<title>`, which is used instead; optional on updates, where
  omitting it keeps the current title.
- `description`, `icon` (one generic word such as `chart` or `map`), `label`
  (a short name for this version): all optional.
- `note` (string, optional): a short change note for the person, at most 280
  characters ("Two columns; third bullet dropped"). Shown as this version's
  changelog.
- `addresses` (array of thread IDs, optional): the comment threads this
  version addresses. Threads you were marked working on, background threads
  aside, are added for you. Listing a thread does not resolve it.
- `capabilities` (object, optional): the page's runtime capabilities
  declaration, as a full set, written as the version's `clax.json` (see
  "Runtime capabilities").
- `contract` (string, optional): the root contract the page is written
  against, `clax@1.0`, written as `"contract"` in the version's `clax.json`.
  A new artifact names one, here or in a `clax.json` among `files`; an
  update without one carries the previous version's. A page published
  before root contracts stays on the legacy runtime (`claude@0.3`:
  `window.claude`) until an update passes `clax@1.0`, with its calls
  ported to `window.clax`.
- `version_tags` (array of strings, optional): freeform per-artifact labels
  (1–64 characters, max 20) attached to this version atomically at publish time.

Returns `artifact_id`, `url` (for the person), `version` (the new version
number), `title`, `files` (the published paths), `note`, `note_truncated`,
`addressed` (the thread IDs linked to the new version), `version_tags` (when
non-empty), `waiting` when a declared capability awaits approval in Clax, and
`warnings` when the page's files still call `window.claude` (each line named;
the version is published).

Update workflow: the `version` from the last `publish` or `read` of that artifact
is the `if_version` for the next update. Pass it whenever you might not be the
only writer, and always after time has passed or the person may have edited.
When omitted it defaults to the current version, which silently builds on
whatever is there.

Conflict: if `if_version` is stale, the call fails with error code `conflict`,
`current` (the current version number), a `current_version` object (`n`,
`label`, `created_at`, `files`, `url`), and a `hint`. Call `read` for the
current version, merge your change into it, and publish again with
`if_version` set to the current number. Never overwrite blindly.

### read

Reads a published file of an artifact as stored (unwrapped, without any
serve-time additions).

Arguments: `url_or_id` (string, required; a URL naming a version such as
`/a/<id>/v/<n>` selects it), `path` (defaults to `index.html`), `version`
(defaults to the URL's version, else current), `max_bytes` (default 200000).

Returns `artifact_id`, `version`, `path`, `content_type`, `size`, `truncated`,
`tags` (the version's tags), and `content` for text or `content_base64` for
binary files under the cap.

### list

Arguments: `limit` (integer, optional), `scope` (`all`, the default, or `mine`
for artifacts this session created).

Returns `artifacts`: objects with `id`, `url`, `title`, `version`, `pinned`,
`updated_at`, `owner_session_id`. Pinned first, then most recently updated.

### delete

Argument: `url_or_id`. Deletes the artifact and all its versions permanently.
Returns `artifact_id` and `deleted: true`. Only delete when the person asks.

### open

Argument: `url_or_id`. Opens the artifact in the person's browser on this
machine. Returns `url` and `opened`: false when the browser opener could not
start or failed, so give the person the URL; true is best effort (the opener
started and did not fail within 1.5 s).

### pin and unpin

Argument: `url_or_id`. Pins to the top of the gallery or removes the pin.
Returns `artifact_id` and `pinned`.

### tag

Adds, removes, or replaces tags on an artifact or on a specific version.
Pass `url_or_id`, optional `version` (when set, tags that version with freeform
labels of 1–64 chars, max 20; without it, applies existing instance tags from
`tags`), and either `tags` (replaces; `[]` clears) or `add`/`remove`.

### asset_upload

Uploads local files (images, video, fonts, data) as assets of an artifact.

Arguments: `url_or_id` (required), and `file_path` or `file_paths`
(absolute paths). Returns `assets`: objects with `id`, `url`, `content_type`,
`size`. Reference an asset from a page by the `url` exactly as returned. Use
`files` in `publish` instead for files that belong to a version (styles,
scripts, small images).

### status

Optional `name`: name yourself (see "Working beside other agents and
people"). Returns `daemon_url`, `version`, `harness`, `session` (what
publishes are attributed to), `name` (your agent name), `person` (whom you
act for), `rights`, `watches`, and `push`, and `remote: true` when the
daemon is another machine's. Use it to confirm the daemon is reachable.
`watches` lists the artifacts this session follows and whether replies are
armed; `push` says whether comments can wake this session and why not.
