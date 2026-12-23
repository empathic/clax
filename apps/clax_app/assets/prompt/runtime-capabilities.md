## Runtime capabilities

A page reaches runtime capabilities through one global, `clax`
(`window.clax`): `clax.db`, `clax.user`, `clax.room` and every other
capability are there from the page's first script, whatever the view can
run. Beside its own members, each carries:

- `available`: a promise of whether this view can run the capability's
  code (`false` where it is not served, not declared, not granted, or its
  code failed to load). It answers for the moment it settles. A change
  while the page is open replaces it: `available` read after the change
  answers for the new state, and a promise read before keeps its answer.
- `onAvailable(cb)`: calls `cb` with each change while the page stays
  open, with no reload: `cb(true)` once an approval has landed and the
  capability is ready, `cb(false)` when it is withdrawn or revoked. Every
  call made after `cb(false)` rejects `not_granted`; calls already in
  flight finish or fail on their own. It returns a function that stops
  the calls. Only an approval or a withdrawal of a capability that needs
  approval reaches an open page this way, and only on the current
  version. A change of such a capability's configuration alone, such as a
  narrowed `net.hosts`, reaches it the same way but calls no `cb`: the
  capability stays available, `available` re-resolves `true`, and its
  calls follow the new configuration. Any other change to what is in
  force reloads the page when something is taken away; when something is
  only added, the top bar offers Reload, except while a newer version than
  the one shown exists (its version menu then offers the latest).
- `version`: the capability version the page declared, such as `"1.0"`
  (`"1.0"` when it declares none), not the minor the daemon serves; `null`
  until `available` resolves, and while it is `false`.

```js
if (await clax.db.available) {
  clax.db.collection("tasks").onSnapshot(render);
} else {
  renderWithoutDb(); // design for absence
}
```

A refused or failed call rejects an `Error` whose `name` is `"HostError"`,
with a `code` and a `retryable` flag: branch on `code`, never on `message`.
`not_granted` (`retryable: false`) means this view may not make the call:
every call of a capability whose `available` is `false` rejects it, and a
capability may refuse one call with it while `available` stays `true` (a
viewer who declined consent). `retryable` is `true` when the same call may
succeed if made again. Treat a code the page does not know as a failure of
that call. `clax.assetUrl(id)` and `clax.pack(name)` (below) are the
members outside the capabilities.

The type definitions are the contract. Before writing a page, fetch the
ones you use from your daemon, where `daemon_url` comes from the `status`
tool: the root, `<daemon_url>/_clax/contract/clax/1.1/clax.d.ts` (the
`clax` global, `HostError`, `available`, `onAvailable`, `version`,
`assetUrl`, `pack`; root 1.0's, without `pack`, stays served at
`<daemon_url>/_clax/contract/clax/1.0/clax.d.ts`), and each capability's,
`<daemon_url>/_clax/contract/<name>/<version>/<name>.d.ts` (names:
`permissions`, `artifact`, `db`, `downloads`, `user`, `comments`,
`assets`, `room`, `sample`, `net`, `shell`, `notify`, `share`, `file`,
`camera`, `location`, `home`; each is at version `1.0`).

Declare the contract the page is written against and what it uses in
`clax.json` at its root,
`{"contract": "clax@1.0", "capabilities": {"db": {}, "user": {"scopes": ["profile"]}}}`,
or pass `contract` and the inner object as `capabilities` on `publish` and
Clax writes the file; a page that calls `clax.pack` declares `clax@1.1`.
The `capabilities` object is the full set: passing it
replaces the stored one, omitting it (and any `clax.json`) keeps it, and
`{}` clears it. Every new version names the contract: a new page names
it (in `clax.json` or as `contract`), a later publish naming neither
carries the previous version's, and a version that would be left without
one is given one (the publish's `warnings` say which). With a `clax.json`
sent, the file is the declaration: a `capabilities` argument that differs
from it is not followed (the `warnings` say so), and a `contract` argument
that differs from the one it names is refused (`manifest_mismatch`). A capability's config may name its
`version`, `"<major>.<minor>"`: written against that major, needing at
least that minor, as `{"db": {"version": "1.0"}}`. Omitted, it is `1.0`,
the capability's first version, never the latest: declare one only to opt
into a later version. `version` means nothing else in any capability, and
it needs a root contract, declared or carried. Publishing refuses a contract
or a version the daemon does not serve (`contract_unsupported`). Render
without a capability first and light features up when its `available`
resolves `true`: it is `false` for a name the page did not declare and
outside the Clax viewer (on the artifact's own site opened directly, `db`,
`assets`, `user` and `room` still work). `permissions` and `user` need no
declaration.

A page published before root contracts, which declares no `contract`, still gets `window.claude` beside `window.clax`, as on claude.ai: its `use(name)` resolves a namespace or `null` (contract 0.3.0, `<daemon_url>/_clax/contract/0.3.0/<name>.d.ts`). Its next version must declare one, whether or not it has a `clax.json` yet, and declaring `clax@1.0` removes `window.claude`, so port the page's calls in that version: `await window.claude.use("x")` becomes `window.clax.x` once `await clax.x.available` is true, and `claude.assetUrl(id)` becomes `clax.assetUrl(id)`. A publish whose files still call `window.claude` answers `warnings` naming each line.

A capability that reaches past the page (`net`, `sample`, `shell`, `notify`, `share`, `file`, `camera`, `location`) is in force only once the person who answers for the artifact approves (on your own Clax, its owner; on a hosted Clax, the page's maker) the version that first declares it, a new `net` host, or a new major `version` of it, in Clax. Until then its `available` is `false`, and the version before keeps what was approved; a new minor needs no approval. Publishing never approves, whoever publishes; the publish result says what waits. Tell the person to approve it in Clax.

- `artifact`: `publish(html)` saves a complete document
  (starting `<!doctype html>`) as a new version, and every open view reloads
  to it. Only the person's own browser can publish; other views reject
  `not_writer`.
- `db`: shared JSON documents at paths such as `tasks/t1`, live through
  `onSnapshot`; page writes are last-writer-wins (a pack's library writes
  pinned instead: `clax.pack` below). `data/users/<id>/` is
  private to the viewer whose `user.id()` is `<id>`. Levels: agents and
  scripts with the token are `owner`, the person's browser is `admin`, a
  viewer on another machine who entered a name is `interact`, one who did
  not is `view`. On a site open to the world (`publish_public` with
  `site_access: "world"`, once the person approves), a visitor who is not
  signed in is `public`, below `view`, with a `data/users/<id>/` of their
  browser's: they read and write only where a rule names `public`, as
  `{"path": "data/guestbook", "read": "public", "write": "public"}`.
- `downloads`: `save({filename, data})` saves once the viewer accepts.
- `user`: `isOwner()`, `canEdit()`, `can(name)`, and `me()` need no
  declaration; `id()` and `profiles(ids)` need `{"user": {}}`; names and
  `search(q)` need `{"user": {"scopes": ["profile"]}}`. IDs are opaque. The
  person is one user in all their browsers on this machine: `id()` is the
  same in Chrome and Safari (and is who the CLI acts as), and `isOwner()` is
  true in each.
- `comments`: `openComposer({element})` opens the viewer's composer; with
  `{}` (not `{"composer_only": true}`) the page may also `create`, `reply`,
  `resolve`, `delete`, and `sendToClaude` as the viewer after one consent;
  `{"customAnchors": true}` lets a canvas-like page place pins itself.
- `assets`: `upload`, `list`, `delete`, in the person's browser only. An
  asset is served at `/_clax/blob/<id>` on the artifact's own site. Use
  an asset's `url` as given; to show an asset whose ID a page stored,
  `clax.assetUrl(id)` (any viewer), never `"/_blob/" + id`: assets are
  served per app, and a page loads only its own.
- `room`: `emit`, `on`, `presence`, `peers`, `onPeers`, `join`, `connected`,
  and `onConnection` reach every view of the artifact that is open now;
  nothing is stored. Presence works for every viewer. A topic declared
  `{"room": {"topics": {"<topic>": "interact"}}}` may be sent on by a viewer
  on another machine who entered a name; every other topic only by the
  person's browser.
- `sample`: `sample(input, options)`, `sample.json`, and `sample.limits` ask
  Claude with the API key configured on the person's machine, and only in
  the person's own browser: everywhere else, and when no key is configured,
  `clax.sample.available` is `false`. The first call asks the person to allow
  it, once per app: the daemon keeps the grant until the person revokes it.
  Each app may spend up to `daily_cost_cap_usd` a day (default $0.50); past
  it, calls reject `rate_limited`.
- `net` (Clax's own): `fetch(url, {method, headers, body})` resolves
  `{status, ok, url, headers, text(), json()}`, made by the daemon (the
  page itself cannot connect). Declare every host,
  `{"net": {"hosts": ["api.example.com"]}}`; only `https` URLs on those
  hosts are fetched, at most 5 MB each way and 20 s. The person is asked
  once per app for its host list. Only the person's own views get it:
  elsewhere `clax.net.available` is `false`. Types:
  `net/1.0/net.d.ts`.
- `shell` (Clax's own): `highlight(control)` rings one of Clax's controls,
  `"comment"`, `"threads"`, `"versions"`, `"publish"`, `"fork"` or
  `"send"`, for 6 s or until the viewer presses anywhere in Clax's own bar or panels or presses Escape there (a press in the page does not reach Clax: call `highlight` again to move the ring, or let it lapse), and resolves `false` when that control is not shown to them now
  (on a phone, versions, publish and fork are in a menu); `can(control)`
  answers the same without drawing; `commentMode(on)` turns comment mode on or off, only from a click or key press in the page (while comment mode is on, a click in the page picks what to comment on and never reaches the page, so leave it from a key press; the viewer's Escape or Comment button also leaves it); `address()` resolves `{origin, url, hosted}`, the Clax that frames the page, the page's address there (`<origin>/a/<ID>`), and whether that Clax is a hosted one, or `null` in the Clax app: a page's site sends no referrer, so this is how a page learns them. Declare `{"shell": {}}`.
  Only the owner and editors get it: elsewhere `clax.shell.available` is
  `false`. Types: `shell/1.0/shell.d.ts`.
- `notify`, `share`, `file`, `camera`, `location`: Clax's device
  capabilities, served only in the Clax app and unavailable everywhere
  else; each has its own types (`notify/1.0/notify.d.ts` and so on). Call
  them from a click handler (all but `notify.list` and `notify.cancel`
  reject `no_gesture` otherwise). `location.watch` follows the device only
  while the app is on screen. See "Device capabilities in the Clax app"
  below.
- `home` (Clax's own): the Clax app's home screen. Declaring it grants
  nothing: the app serves it to the one app it shows as its home screen,
  and `clax.home.available` is `false` for every other app, in a browser and
  in the draft preview. `apps()`, `makes()`, `unread()`, `needsKey()`, the
  actions `open`, `openMake`, `newApp`, `menu`, `openInbox`,
  `openSettings`, `importApp` and `getApps` (from a click handler, as for
  the device capabilities; `getApps` only where `chrome().getApps` is
  `true`), `shown()` once the home screen is drawn, `tiles(list)`
  after each render that moves its tiles, `chrome()` (the window's form
  and the pointer in use), and `on(name, fn)`. Types: `home/1.0/home.d.ts`.
  See "The home screen's capability" below.
- `permissions`: `state()` and `request()`; the only prompt is the consent
  to the first page-written comment.

A clax that carries packs (`packs/<name>/`, listed in `clax.json`'s
`packs`) lets its page call a pack's library:
`const board = await clax.pack("board")` (root `clax@1.1`) resolves an
object with one async function per operation of the pack's `lib.js` (by its
name below the surface: `board.move(id, to)`, `board["columns.list"]()`),
loaded from the version the page is, or `null` (no such pack, a page that
cannot load it); it never rejects. The library runs in the viewer's
browser, as the viewer, at the viewer's level under the clax's db rules:
its reads carry versions, and its one `db` batch a call is pinned to the
versions it read and all-or-nothing, so a second tab's move of the same
card rejects `conflict` (never last-writer-wins). Arguments and results are
checked against the pack's `surface.d.ts`, and a failure rejects a
`HostError` whose `code` is a `PackErrorCode` (in the root's file) or one
the operation declares with `@throws`: `conflict` and `unavailable` are
`retryable`, `unknown_outcome` (its batch was sent and may have landed) is
not, and a `provider_error` for an error the library threw names the pack's
file and line. A pack is part of the clax's source: nothing is approved,
and every viewer gets it. `needs` and the one write are checks on the
library's author, not walls: the page's own `db` reaches the same
collections.

The viewer's gesture: `openComposer` and `compose` open the composer only
within about five seconds of the viewer's input in the page, with focus in
the page and the pointer moved onto it (or a Tab into it) since their last
input to the Clax window; otherwise they resolve `{opened: false}`.
`create`, `reply`, `resolve`, `delete`, `sendToClaude`, and
`artifact.publish` also need no input to the Clax window (its buttons, name
field, composer, dialogs) in the last 5.5 seconds: inside that time they
reject `shell_input_recent` with nothing written, so show a message and let
the viewer click again. That code is Clax's own: the `artifact` and
`comments` files list it. Call these only from a click or key press in the page,
never on load or a timer.

### Differences from claude.ai

What a page written for claude.ai meets in Clax, beyond the gesture rules:

- Everywhere: nobody is a guest and there are no organizations; an
  artifact's site opened to the world is its only public view, and its
  comments stay with those it is shared with.
- `permissions`: allowing is remembered in the viewer's browser for the
  artifact, across reloads and versions. "Don't allow" lasts until the Clax
  tab is reloaded or shows another version; there is no standing refusal.
- `artifact`: `publish` needs the viewer's gesture (above); one tab may
  publish an artifact once every 2 seconds and 10 times a minute, then gets
  `rate_limited`. Called from a page other than `index.html`, it replaces
  that page's file and carries the others forward. The files form rejects
  `capability_disabled`; `edit` and `sync` reject `invalid_content`.
- `db`: no latency compensation: `hasPendingWrites` and `fromCache` are
  always `false`, and a page's own write shows in its snapshots once the
  daemon confirms it. The person's browser is `admin`, not `owner`, though
  `isOwner()` is true there: a rule at `owner` shuts out every browser,
  theirs included, so use `admin` for "only the person". The only quota is
  5000 documents per artifact.
- `user`: `can()` is fixed at its first call: after a viewer on another
  machine enters a name, it keeps its old answer until the page reloads,
  though their writes already succeed, so reload or try the write.
  `profiles()` caches names for the life of the page and never refreshes
  them. `can()` answers `null` only when the site cannot say who the viewer
  is, `email` is always `null`, and
  `search()` works only in the person's browser.
- `downloads`: at most one prompt at a time and 3 per 30 seconds;
  `request` (export answers) always rejects `request_unknown`.
- `comments`: `canSendToClaude()` answers `available` while the publishing
  agent session is live, `no_session` otherwise (never `writers_only`), and
  `off` under `composer_only`. There is no batch form of `sendToClaude`: one
  call sends one comment. `reply`, `resolve`, `delete`, and
  `sendToClaude({threadId})` act only on threads the page created in the
  current page load (`not_found` otherwise). On another machine, reopening
  and `delete` need the viewer to have entered a name (`forbidden`
  otherwise). Page-written comments show "via the page", and an `@agent` in
  them sends nothing. Per tab, composer opens are limited to 5 per 10
  seconds, page writes to 10 a minute, and gesture refusals to 20 a minute.
- `room`: there are no agent peers (`kind` is always `"viewer"`);
  `sendToClaudeSession` rejects `claude_unavailable` and
  `canSendToClaudeSession` answers `"off"`. A new version does not empty
  the room: each view stays on its version until it reloads. A viewer's
  level is fixed per connection; entering a name reconnects at the new level.
- `sample`: the person's own API key pays for every call, not the viewer's
  account, so only their browser can call it. Allowing lasts for the app
  until revoked, not for the view. Answers are cached per browser in the
  daemon and forgotten, with the day's call counts, when it restarts; the
  day's spend against the cost cap is stored and survives a restart. A daemon
  restart under an open tab ends its calls with `session_expired`.

