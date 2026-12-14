## Page contract

Every page follows this contract so it renders well in the gallery, in light and
dark mode, and on a phone:

- A `<title>` element with a short name (two to four words). A new artifact
  needs a title: pass `title` on the first publish or give the page a
  non-empty `<title>`, which the tools then use.
- Colors and other design values are CSS custom properties (tokens) on `:root`.
- Dark mode is provided twice, so both the system setting and the person's
  explicit choice work:
  - under `@media (prefers-color-scheme: dark)`, guarded by
    `:root:not([data-theme="light"])`;
  - again under `:root[data-theme="dark"]`.
- `body` has an explicit background (and text color) taken from the tokens.
- The layout works at phone width: a 16 px side gutter, no horizontal page
  scroll.
- Browser storage (`localStorage`, `sessionStorage`, IndexedDB) is optional
  convenience only. Wrap every read and write in `try/catch` and make the page
  render correctly without it.
- `window.clax` is the entry point for runtime capabilities (see "Runtime
  capabilities"): `clax.db`, `clax.user` and every other capability are
  there before any page script runs, and `await clax.<name>.available`
  says whether this view can run one. It is `false` for undeclared names
  (other than `permissions` and `user`) and outside the viewer, except that
  `db`, `assets`, `user` and `room` also work on the artifact's own site
  opened directly in a browser (in the Clax app a room's `join` rejects
  `capability_disabled`: the app opens no WebSocket), so pages must handle
  `false` and errors and work without them. Declare no top-level `clax` of
  your own: it hides `window.clax`.
- Every version names the root contract its page is written against,
  `clax@1.0`, as `"contract"` in its `clax.json` (a publish writes it from
  its `contract` argument, and a later version carries the previous one's).
  Name it: a new page that names none is given one, `clax@1.0`, or the
  legacy `claude@0.3` (`window.claude`) when its text calls that.
- Supporting files (stylesheets, scripts, images, data) are referenced with
  relative paths, for example `<link rel="stylesheet" href="style.css">`, and
  published under the same relative path in `files`. Do not use absolute
  `/...` paths or hard-coded hosts.
- By default a page loads and fetches only its own files, its assets,
  `data:` and `blob:` URLs: no scripts, styles, fonts or images from CDNs
  or other sites, and no `fetch`, `XMLHttpRequest`, `WebSocket` or
  `EventSource` to anywhere else. The daemon's content policy refuses the
  rest. Data from the web comes through the `net` capability. A page that
  needs more bundles those files with it, or its person serves the clax
  without Clax's Content Security Policy (`content_security_policy:
  "unrestricted"`, see "Security model"; an agent asks with
  `publish_public`'s `content_security_policy`): its pages may then load
  from, connect to and post to any site, and register a service worker of
  their own.
- On a hosted Clax the bridge reports one page view per page load to the
  site's own `/_clax/api/analytics`; a page needs to do nothing.
- `icon.svg` at the top of the files is the app's icon, a square
  full-bleed design. Every publish refuses one that breaks these rules
  (`invalid_icon`), and a version a git push makes leaves it out, naming
  it in the version's note; restoring or forking a version copies its icon
  as it is. The rules: at most 32 KB of well-formed XML without a
  `<!DOCTYPE>`, its elements nested at most 64 deep; an `<svg>` root with
  a square `viewBox` of four numbers, such as `0 0 1024 1024`; only the
  elements `svg`, `g`, `defs`, `title`, `desc`, `path`, `rect`, `circle`,
  `ellipse`, `line`, `polyline`, `polygon`, `linearGradient`,
  `radialGradient`, `stop`, `clipPath`, `mask`, `use`, `symbol`, `text`
  and `tspan`; no `on*` attribute and no `filter` attribute; `href` (or
  `xlink:href`, its prefix declared) only to `#id` within the file, and
  every `url()` a `url(#id)`; no animation, filter or `@` rule in a
  `style`; `<use>`s drawing at most 64 copies, nested at most 3 deep.
  Other `.svg` files are ordinary files.

Minimal skeleton:

```html
<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Example Page</title>
<style>
  :root { --bg: #ffffff; --fg: #1a1a1a; --accent: #2b5fd9; }
  @media (prefers-color-scheme: dark) {
    :root:not([data-theme="light"]) { --bg: #14161a; --fg: #ececec; --accent: #7aa2ff; }
  }
  :root[data-theme="dark"] { --bg: #14161a; --fg: #ececec; --accent: #7aa2ff; }
  body { margin: 0; padding: 16px; background: var(--bg); color: var(--fg); font: 16px/1.5 system-ui, sans-serif; }
  a { color: var(--accent); }
</style>
</head>
<body>
<h1>Example Page</h1>
</body>
</html>
```

