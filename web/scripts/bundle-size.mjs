// Gzip sizes of what must load before each shell entry can render (the HTML
// and its module script with that script's static imports, per the Vite
// manifest), of the eager bridge, of the app's transport script, of each
// of the bridge's lazy parts with the files it imports (per the parts
// build's manifest), and of the Chrome
// extension's release build (web/dist-extension: its worker and overlay
// scripts, and each page with the scripts and stylesheets it names), of the
// question module (`questions`: the `q` chunk, which the gallery loads
// through its lazy module, with what it imports that the gallery has not
// loaded by then), of the artifact view's Analytics panel (`analytics`: its chunk with
// what it imports beyond the artifact entry and the more menu), of Settings' People screen and the Queues page (`people`, `queues`: the
// chunks the gallery loads at `/settings/people` (Settings and its People screen) and `/queues`
// through its lazy module, with what they import that the gallery has not loaded by then), and of app mode's host chunk (`host`:
// what the artifact entry loads for `?app=1` beyond itself),
// of the embeddable overlay (`overlay`: dist/_clax/overlay.js, which loads
// nothing more), and of the SDK package's overlay entry (`sdkOverlay`:
// web/dist-sdk/overlay.js with the files it imports, unminified as the
// package ships it),
// against web/perf/bundle-budget.json. The shell sets its type in the
// system's faces, so the build may carry no font file and no entry may load
// one. The extension's release manifest may grant no host and declare no
// content script, and its build may carry no key file and no test hook.
// --record lowers the shell's and the bridge's budgets to the measured
// sizes plus 10%, never raising one, and adds one that is missing; the
// extension's, the question module's, the Analytics panel's, the People and Queues pages' and the
// SDK overlay's budgets are ceilings set by hand and are never recorded.
//
// Sizes are deflated by pako (a pinned JavaScript port of reference zlib), not
// node:zlib: Node links whichever zlib its build chose (the official builds
// carry Chromium's fork, Homebrew's the system zlib), and those give different
// bytes for the same input at the same level, so a budget measured on one
// machine failed on another by a hundred bytes. pako gives reference zlib's
// output on every platform and Node version.
import { appendFileSync, existsSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import pako from "pako";

const dist = new URL("../dist/", import.meta.url);
const budgetFile = new URL("../perf/bundle-budget.json", import.meta.url);
const read = p => readFileSync(new URL(p, dist));
// Every chunk's file name carries an 8-character hash of its content, and an
// entry names its lazy chunks: a change to a lazy chunk alone would move the
// entry's gzip size by a few bytes either way. Each name's hash is replaced by
// a fixed placeholder of the same length before measuring, so an entry's size
// moves only with its own code.
const unhashed = b => Buffer.from(b.toString("latin1").replace(/-[A-Za-z0-9_-]{8}\.(js|css)\b/g, "-________.$1"), "latin1");
const gz = p => pako.gzip(unhashed(read(p)), { level: 9 }).length;
const manifest = JSON.parse(read(".vite/manifest.json"));

function closure(key, seen = new Set()) {
  if (seen.has(key)) return seen;
  seen.add(key);
  for (const k of manifest[key].imports ?? []) closure(k, seen);
  return seen;
}
const entry = html => {
  const files = [...closure(html)].map(k => manifest[k].file);
  return gz(html) + files.reduce((n, f) => n + gz(f), 0);
};

for (const [html, markers] of [["index.html", ["<!--clax:boot-->"]], ["artifact.html", ["<script id=\"clax-early\">", "<!--clax:boot-->", "<!--clax:frame-->", "<title>Clax</title>", "<h1></h1>"]]]) {
  const text = read(html).toString();
  if (text.includes(`<link rel="stylesheet"`)) throw new Error(`dist/${html} links a stylesheet; the CSS must be inlined`);
  for (const m of markers) if (!text.includes(m)) throw new Error(`dist/${html} lost ${m}, which the daemon injects at or the shell needs`);
  // The early listener and its guard must run before the stage is parsed,
  // and before the bootstrap block.
  if (html === "artifact.html") {
    const early = text.indexOf(`<script id="clax-early">`);
    if (!(early < text.indexOf("<!--clax:boot-->") && early < text.indexOf("<body"))) throw new Error(`dist/${html}: the clax-early script must come before the bootstrap marker and <body>`);
  }
}

// The browser tests' clock hook (shell/src/clock.ts) is built only with
// CLAX_TEST_CLOCK=1: no file of the release bundle may carry it.
const filesIn = dir => readdirSync(dir, { withFileTypes: true }).flatMap(e => e.isDirectory() ? filesIn(new URL(`${e.name}/`, dir)) : [new URL(e.name, dir)]);
for (const f of filesIn(dist)) {
  const text = readFileSync(f, "latin1");
  if (text.includes("claxTestClock") || text.includes("clax.test-clock")) throw new Error(`${f.pathname} carries the test clock hook; web/dist must be built without CLAX_TEST_CLOCK`);
}

// Fonts: none. No font file anywhere in the build, and no entry preloads
// one or declares an @font-face that fetches one.
const FONT_FILE = /\.(woff2?|ttf|otf|eot)$/i;
for (const f of filesIn(dist)) {
  if (FONT_FILE.test(f.pathname)) throw new Error(`${f.pathname} is a font file; the shell uses the system's faces and ships none`);
}
for (const html of ["index.html", "artifact.html"]) {
  const text = read(html).toString();
  // Each <link> tag on its own, so attribute order and quoting do not matter.
  const preloadsFont = [...text.matchAll(/<link\b[^>]*>/gi)].some(([tag]) => /\brel\s*=\s*["']?[^"'>]*\bpreload\b/i.test(tag) && (/\bas\s*=\s*["']?font\b/i.test(tag) || /\.(woff2?|ttf|otf)\b/i.test(tag)));
  if (preloadsFont) throw new Error(`dist/${html} preloads a font; the shell uses the system's faces`);
  for (const face of text.matchAll(/@font-face\s*\{([^}]*)\}/g)) {
    if (/url\(/.test(face[1])) throw new Error(`dist/${html}: an @font-face fetches a font; the shell uses the system's faces`);
  }
}

const partsManifest = JSON.parse(read("_clax/bridge/.vite/manifest.json"));
const partKeys = { comment: "partComment", clip: "partClip", caps: "partCaps", origin: "partOrigin", room: "partRoom", sample: "partSample", live: "partLive", pack: "partPack" };
function part(name) {
  const key = Object.keys(partsManifest).find(k => partsManifest[k].isEntry && partsManifest[k].name === name);
  if (!key) throw new Error(`dist/_clax/bridge has no ${name} part`);
  const seen = new Set();
  const walk = k => { if (seen.has(k)) return; seen.add(k); for (const i of partsManifest[k].imports ?? []) walk(i); };
  walk(key);
  return [...seen].reduce((n, k) => n + gz(`_clax/bridge/${partsManifest[k].file}`), 0);
}

// The gallery's lazy module's key in the manifest: its source, or its chunk
// when another chunk imports from it too (Vite then keys it by the chunk).
const lazyKey = () => Object.keys(manifest).find(m => m.endsWith("src/ui/gallery-working.ts"))
  ?? Object.keys(manifest).find(m => manifest[m].name === "gallery-working" && manifest[m].isDynamicEntry);

// The more menu's and the roster's keys in the manifest, which the artifact
// entry loads after its first paint: each one's source, or its chunk when
// another chunk imports from it too (Who's chunk holds the agent card's
// state, `ui/agent-card.svelte.ts`, which the sidebar's chunk imports).
const paintedKeys = () => [["src/ui/MoreMenu.svelte", "MoreMenu"], ["src/ui/Who.svelte", "Who"]]
  .map(([src, name]) => Object.keys(manifest).find(m => m.endsWith(src)) ?? Object.keys(manifest).find(m => manifest[m].name === name && !manifest[m].isEntry));

// The app's transport (`transport`), a classic script of its own that only
// the shell documents an embedded core serves load, before their entry.
const sizes = { gallery: entry("index.html"), artifact: entry("artifact.html"), bridge: gz("_clax/bridge.js"), transport: gz("_clax/transport.js") };
// The question module: its chunk and what it imports beyond what its host
// has loaded by then, for the larger of its two hosts: the gallery (its entry
// and its lazy module, through which the module loads) and the artifact view
// (its entry, the more menu and roster it loads as it starts, its stream's
// lazy module, and its question surfaces' module, which loads it as the view
// becomes ready; that module counts here). The module is the host's dynamic
// import named `index` (Vite keys it by its chunk when another chunk also
// imports from it). What the module itself loads on demand is not counted.
{
  const key = k => Object.keys(manifest).find(m => m.endsWith(k));
  const lazy = lazyKey();
  const stream = key("src/view/artifact-stream.ts");
  // The artifact entry loads these as it starts, before its stream opens;
  // its question surfaces' module asks for the question module.
  const painted = paintedKeys();
  const surfaces = key("src/view/artifact-questions.ts");
  const q = lazy && (manifest[lazy].dynamicImports ?? []).find(k => manifest[k].name === "index");
  if (!q || !stream || !surfaces || painted.some(k => !k)) throw new Error("dist has no question module, gallery-working, artifact-stream or artifact-questions chunk");
  const files = keys => new Set(keys.flatMap(h => [...closure(h)].map(k => manifest[k].file)));
  const beyond = hosts => { const loaded = files(hosts); return [...files([q])].filter(f => !loaded.has(f)).reduce((n, f) => n + gz(f), 0); };
  sizes.questions = Math.max(beyond(["index.html", lazy]), beyond(["artifact.html", stream, surfaces, ...painted]));
}
// Settings' People screen and the Queues page: their chunks and what they
// import beyond the gallery's entry and its lazy module, through which
// `/settings/people` (Settings, which loads its People screen) and
// `/queues` load them.
{
  const lazy = lazyKey();
  if (!lazy) throw new Error("dist has no gallery-working chunk");
  const loaded = new Set([...closure("index.html"), ...closure(lazy)].map(k => manifest[k].file));
  for (const [key, srcs] of [["people", ["src/settings/Settings.svelte", "src/people/People.svelte"]], ["queues", ["src/queues/Queues.svelte"]]]) {
    // A page another chunk also imports from is keyed by its chunk, under its name.
    const named = src => Object.keys(manifest).find(m => manifest[m].isDynamicEntry && manifest[m].name === src.replace(/^.*\/|\.\w+$/g, ""));
    const pages = srcs.map(src => Object.keys(manifest).find(m => m.endsWith(src)) ?? named(src));
    if (pages.some(p => !p)) throw new Error(`dist has no ${srcs.join(" or ")} chunk`);
    sizes[key] = [...new Set(pages.flatMap(page => [...closure(page)].map(k => manifest[k].file)))].filter(f => !loaded.has(f)).reduce((n, f) => n + gz(f), 0);
  }
}
// The Analytics panel (`analytics`): its chunk and what it imports beyond
// what the artifact entry has loaded by the time it is opened (the entry and
// the more menu and roster it loads after its first paint). The top bar
// loads it for whoever administers a hosted clax.
{
  const key = k => Object.keys(manifest).find(m => m.endsWith(k));
  const panel = key("src/ui/AnalyticsPanel.svelte") ?? Object.keys(manifest).find(m => manifest[m].isDynamicEntry && manifest[m].name === "AnalyticsPanel");
  const painted = ["artifact.html", ...paintedKeys()];
  if (!panel || painted.some(k => !k)) throw new Error("dist has no AnalyticsPanel, MoreMenu or Who chunk");
  const loaded = new Set(painted.flatMap(h => [...closure(h)].map(k => manifest[k].file)));
  sizes.analytics = [...closure(panel)].map(k => manifest[k].file).filter(f => !loaded.has(f)).reduce((n, f) => n + gz(f), 0);
}
for (const [name, key] of Object.entries(partKeys)) sizes[key] = part(name);
// The embeddable overlay (`overlay`): one classic script, loaded whole, and
// its ES module twin, which must be one file too (no import of its own).
sizes.overlay = gz("_clax/overlay.js");
{
  const mjs = read("_clax/overlay.mjs").toString();
  // Static imports start a statement; a dynamic one would be `import(`.
  if (/(^|[;}\n])\s*import\s*[{*"'\w]|\bimport\(/.test(mjs)) throw new Error("dist/_clax/overlay.mjs imports another file; the overlay is one file");
  if (!/\bexport\s*\{[^}]*\boverlay\b/.test(mjs)) throw new Error("dist/_clax/overlay.mjs does not export overlay");
  if (!existsSync(new URL("_clax/overlay.d.ts", dist))) throw new Error("dist/_clax/overlay.d.ts is missing; the overlay's types are served beside it");
}
// App mode's host (`/a/<id>?app=1`): the chunk the artifact entry imports
// for it, with what it imports (scripts and stylesheets) that the entry has
// not loaded. The host's first `ready`, which ends the Clax app's
// say-usable time, waits for it.
{
  const key = Object.keys(manifest).find(k => k.endsWith("src/app/host.ts"));
  if (!key || !(manifest["artifact.html"].dynamicImports ?? []).includes(key)) throw new Error("dist has no app host chunk imported by artifact.html");
  const files = k => [...closure(k)].flatMap(c => [manifest[c].file, ...(manifest[c].css ?? [])]);
  const loaded = new Set(files("artifact.html"));
  sizes.host = [...new Set(files(key))].filter(f => !loaded.has(f)).reduce((n, f) => n + gz(f), 0);
}

// The extension's release build.
const ext = new URL("../dist-extension/", import.meta.url);
const extGz = f => pako.gzip(readFileSync(new URL(f, ext)), { level: 9 }).length;
const extManifest = JSON.parse(readFileSync(new URL("manifest.json", ext), "utf8"));
for (const k of ["host_permissions", "content_scripts"]) {
  if (k in extManifest) throw new Error(`dist-extension/manifest.json declares ${k}; the release build grants hosts only at runtime`);
}
// The worker's test hook (`globalThis.claxTest`, built only when
// __CLAX_EXT_TEST__ is true) belongs to dist-extension-test alone.
for (const f of filesIn(ext)) {
  const text = readFileSync(f, "latin1");
  if (text.includes("claxTest") || text.includes("__CLAX_EXT_TEST__")) throw new Error(`${f.pathname} carries the extension's test hook; dist-extension must be built with __CLAX_EXT_TEST__ false`);
}
for (const f of filesIn(ext)) {
  if (/(^|\/)key(\/|\.pub)/.test(f.pathname.slice(ext.pathname.length))) throw new Error(`${f.pathname} is a key file; the key reaches the build only as the manifest's key`);
}
sizes.extOverlay = extGz("overlay.js");
sizes.extWorker = extGz("sw.js");
// The worker is minified whole (build-extension.mjs): no line of it is indented, and it is a few lines at most.
{
  const sw = readFileSync(new URL("sw.js", ext), "utf8").split("\n");
  if (sw.length > 20 || sw.some(l => /^\s/.test(l))) throw new Error(`dist-extension/sw.js is not minified whole (${sw.length} lines)`);
}
// The pages: the HTML and every script and stylesheet in assets/ it names.
for (const [key, html] of [["extComposer", "composer.html"], ["extPanel", "sidepanel.html"]]) {
  const text = readFileSync(new URL(html, ext), "utf8");
  const files = [...text.matchAll(/(?:src|href)="\.\/(assets\/[^"]+)"/g)].map(m => m[1]);
  sizes[key] = extGz(html) + files.reduce((n, f) => n + extGz(f), 0);
}
// The SDK package's overlay entry, with every file it imports.
{
  const sdk = new URL("../dist-sdk/", import.meta.url);
  const seen = new Set();
  const walk = f => {
    if (seen.has(f)) return;
    seen.add(f);
    const text = readFileSync(new URL(f, sdk), "utf8");
    for (const [, spec] of text.matchAll(/^(?:import|export)\b[^"']*?from\s*["'](\.[^"']+)["']/gm)) walk(new URL(spec, new URL(f, sdk)).pathname.slice(sdk.pathname.length));
  };
  walk("overlay.js");
  sizes.sdkOverlay = [...seen].reduce((n, f) => n + pako.gzip(readFileSync(new URL(f, sdk)), { level: 9 }).length, 0);
}
console.log(`gzip bytes: gallery ${sizes.gallery}, artifact ${sizes.artifact}, questions ${sizes.questions}, people ${sizes.people}, queues ${sizes.queues}, analytics ${sizes.analytics}, eager bridge ${sizes.bridge}, app host ${sizes.host}, transport ${sizes.transport}, parts: comment ${sizes.partComment}, clip ${sizes.partClip}, caps ${sizes.partCaps}, origin ${sizes.partOrigin}, room ${sizes.partRoom}, sample ${sizes.partSample}, live ${sizes.partLive}, pack ${sizes.partPack}, embed ${sizes.overlay}, extension: overlay ${sizes.extOverlay}, worker ${sizes.extWorker}, composer ${sizes.extComposer}, panel ${sizes.extPanel}, sdk package: overlay entry ${sizes.sdkOverlay}`);

const RECORDED = ["gallery", "artifact", "host", "bridge", "transport", "overlay", ...Object.values(partKeys)];
const EXTENSION = ["extOverlay", "extWorker", "extComposer", "extPanel", "questions", "people", "queues", "analytics", "sdkOverlay"];
const MEASURED = [...RECORDED, ...EXTENSION];
const KEYS = [...MEASURED, "bridgeBaseline"];
const budget = existsSync(budgetFile) ? JSON.parse(readFileSync(budgetFile, "utf8")) : null;
// Each size beside its budget, for the perf log (scripts/perf-log.sh).
if (process.env.CLAX_PERF_JSON) {
  appendFileSync(process.env.CLAX_PERF_JSON, Object.entries(sizes).map(([k, v]) =>
    JSON.stringify({ name: `bundle: ${k}`, value: v, budget: Number.isFinite(budget?.[k]) ? budget[k] : null, unit: "B" }) + "\n").join(""));
}
// A missing or non-numeric budget would turn its check off; refuse it instead.
// Recording may add a missing recorded budget, never the baseline or an
// extension ceiling.
const bad = (budget ? KEYS.filter(k => !Number.isFinite(budget[k])) : []).filter(k => !process.argv.includes("--record") || !RECORDED.includes(k));
if (bad.length) {
  console.error(`web/perf/bundle-budget.json lacks a numeric budget for: ${bad.join(", ")}`);
  process.exit(1);
}
if (process.argv.includes("--record")) {
  const up = n => Math.floor(n * 1.1);
  const next = { ...(budget ?? { bridgeBaseline: sizes.bridge }) };
  for (const k of RECORDED) next[k] = Math.min(up(sizes[k]), Number.isFinite(budget?.[k]) ? budget[k] : Infinity);
  writeFileSync(budgetFile, JSON.stringify(next, null, 2) + "\n");
  process.exit(0);
}
if (!budget) throw new Error("web/perf/bundle-budget.json is missing; run node scripts/bundle-size.mjs --record");
let failed = false;
for (const k of MEASURED) {
  if (sizes[k] > budget[k]) { console.error(`${k}: ${sizes[k]} gzip bytes, over its budget of ${budget[k]}`); failed = true; }
}
if (failed) process.exit(1);
