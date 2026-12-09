// The Start here page (web/quickstart) straight from disk, in each place it
// runs (`just quickstart-preview [--port <port>]`):
//
//   node demo/quickstart-preview.ts [--port <port>]
//
// http://localhost:<port>/ links to each:
// - the landing page, a hosted Clax's `/start/`: a stand-in of the shell's
//   landing chrome around `/start/index.html`, with no `window.claude`;
// - a copy on clax.dev, on another hosted Clax and on a local Clax: the page
//   at the root of a site of its own, `<ID>.localhost:<port>`, as a Clax
//   serves an artifact, with a stand-in `window.claude` whose `shell`
//   answers `address()` for that Clax (`?origin=` names the hosted or local
//   one), a signed-in person for `user`, and a `db` kept in memory.
//
// Each request reads the files again, as they ship
// (web/scripts/build-quickstart.mjs: only its SHIPPED files, index.html
// without the ideas data and the tabs), and a change under web/quickstart
// reloads the pages open on it. Nothing here is under web/ or crates/, so it
// is never embedded in a build.

import { watch } from "node:fs";
import { readFile } from "node:fs/promises";
import { createServer, type ServerResponse } from "node:http";
import { type AddressInfo } from "node:net";
import { dirname, extname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";
import { IDEAS_TAG, SHIPPED, TABS } from "../web/scripts/build-quickstart.mjs";

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const PAGE = join(ROOT, "web/quickstart");
const DEFAULT_PORT = 8770;

const { values: opts } = parseArgs({ options: { port: { type: "string" }, help: { type: "boolean", short: "h" } } });
if (opts.help === true) {
  console.log("usage: just quickstart-preview [--port <port>]");
  process.exit(0);
}

/** A copy of the page in a Clax: the artifact ID its site is named after, and that Clax as `address()` says it. */
interface Copy {
  id: string;
  label: string;
  origin: string;
  hosted: boolean;
}
const COPIES: Copy[] = [
  { id: "claxdevcopy", label: "A copy on clax.dev", origin: "https://clax.dev", hosted: true },
  { id: "hostedcopy", label: "A copy on another hosted Clax", origin: "http://localhost:8788", hosted: true },
  { id: "localcopy", label: "A copy on a local Clax", origin: "http://localhost:7480", hosted: false },
];

const TYPES: Record<string, string> = {
  ".html": "text/html; charset=utf-8",
  ".css": "text/css; charset=utf-8",
  ".js": "text/javascript; charset=utf-8",
  ".json": "application/json",
  ".svg": "image/svg+xml",
};

const RELOAD = `<script>new EventSource("/__preview/events").onmessage = () => location.reload();</script>`;

/** The stand-in `window.claude` for `copy`: what the page calls of `user`, `db` and `shell`. */
function runtime(copy: Copy): string {
  return `<script>
(() => {
  const copy = ${JSON.stringify(copy)};
  const origin = new URLSearchParams(location.search).get("origin") || copy.origin;
  const docs = {};
  let badge;
  const show = (text) => {
    console.info("[preview]", text);
    badge ||= Object.assign(document.body.appendChild(document.createElement("div")), { style: "position:fixed;left:12px;bottom:12px;z-index:9999;padding:6px 10px;border-radius:6px;background:#222;color:#fff;font:12px system-ui" });
    badge.textContent = "Preview: " + text;
    clearTimeout(badge.t);
    badge.t = setTimeout(() => { badge.remove(); badge = null; }, 2500);
  };
  const caps = {
    user: { me: async () => ({ id: "preview", name: "preview" }), profiles: async () => ({ preview: { name: "Preview Person", guest: false } }), id: async () => "preview" },
    db: {
      doc: (path) => ({ get: async () => ({ exists: path in docs, data: () => docs[path] }), set: async (v) => { docs[path] = v; } }),
      collection: () => ({ onSnapshot: (next) => { next({ docs: [] }); return () => {}; } }),
    },
    shell: {
      can: async () => true,
      highlight: async (control) => { show("Clax rings its " + control + " control"); return true; },
      commentMode: async (on) => { show("comment mode " + (on ? "on" : "off")); return true; },
      address: async () => ({ origin, url: origin + "/a/" + copy.id, hosted: copy.hosted, public: origin === "https://clax.dev" }),
    },
  };
  window.claude = { use: async (name) => { if (caps[name]) return caps[name]; throw new Error("no " + name); } };
})();
</script>`;
}

/** The page's file at `rel` as it ships, `inject` before `</head>` of index.html; null when it does not ship. */
async function shipped(rel: string, inject: string): Promise<string | Buffer | null> {
  if (rel === "") rel = "index.html";
  if (rel.split("/").includes("..") || !SHIPPED.some((s: string) => (s.endsWith("/") ? rel.startsWith(s) : rel === s))) return null;
  const file = join(PAGE, rel);
  if (rel !== "index.html") return readFile(file).catch(() => null);
  const html = (await readFile(file, "utf8")).replace(IDEAS_TAG, "").replace(TABS, "");
  return html.replace("</head>", `${inject}</head>`);
}

const esc = (s: string) => s.replace(/&/g, "&amp;").replace(/"/g, "&quot;").replace(/</g, "&lt;");
const page = (title: string, body: string) =>
  `<!doctype html><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1"><title>${title}</title>` +
  `<style>:root{color-scheme:light dark}body{font:15px/1.5 system-ui;max-width:40rem;margin:3rem auto;padding:0 16px}li{margin:.6rem 0}input{font:inherit;width:14rem}.note{color:GrayText}</style>${body}`;

function index(port: number): string {
  const site = (c: Copy) => `http://${c.id}.localhost:${port}/`;
  const copies = COPIES.map((c) =>
    c.id === "claxdevcopy"
      ? `<li><a href="${site(c)}">${c.label}</a></li>`
      : `<li><form action="${site(c)}">${c.label}: <input name="origin" value="${esc(c.origin)}" aria-label="Its origin"> <button>Open</button></form></li>`,
  ).join("");
  return page(
    "Start here preview",
    `<h1>Start here, from disk</h1><p>The page in web/quickstart as each place serves it. Reload to see an edit; open pages reload when a file changes.</p>` +
      `<ul><li><a href="http://localhost:${port}/start/">The landing page</a> (a hosted Clax's /start/)</li>${copies}</ul>` +
      `<p class="note">Not faithful: the landing page's chrome is a stand-in and names this preview, not clax.dev; Show me, comment mode, the signed-in person and the page's data are faked; there is no reel.</p>`,
  );
}

/** The shell's landing chrome, a header and the page in a frame (web/shell/src/hosted/Landing.svelte). */
const LANDING = page(
  "Start here",
  `<style>body{margin:0;max-width:none;padding:0;display:flex;flex-direction:column;height:100dvh}header{display:flex;gap:8px;padding:10px 16px;border-bottom:1px solid #8884}header span{flex:1}iframe{flex:1;border:0;width:100%}</style>` +
    `<header><b>Clax</b><span></span><a href="/signin" target="_top">Sign in</a></header><iframe src="/start/index.html" title="Start here: Clax in five minutes"></iframe>`,
);

function signIn(port: number): string {
  const after = `http://hostedcopy.localhost:${port}/?origin=${encodeURIComponent(`http://localhost:${port}`)}`;
  return page(
    "Sign in",
    `<h1>No sign-in here</h1><p>On a hosted Clax this signs in with GitHub and lands on the person's own copy of the page. <a href="${esc(after)}">See that copy</a>.</p>`,
  );
}

const clients = new Set<ServerResponse>();
let settle: ReturnType<typeof setTimeout> | undefined;
watch(PAGE, { recursive: true }, (_, file) => {
  if (file && /\.qual$/.test(file.toString())) return;
  clearTimeout(settle);
  settle = setTimeout(() => {
    for (const c of clients) c.write("data: reload\n\n");
  }, 100);
});

let port = DEFAULT_PORT;
const server = createServer(async (req, res) => {
  const url = new URL(req.url ?? "/", "http://localhost");
  const host = (req.headers.host ?? "").replace(/:\d+$/, "");
  const send = (status: number, type: string, body: string | Buffer) =>
    res.writeHead(status, { "content-type": type, "cache-control": "no-store" }).end(body);
  if (url.pathname === "/__preview/events") {
    res.writeHead(200, { "content-type": "text/event-stream", "cache-control": "no-store" });
    res.write(": open\n\n");
    clients.add(res);
    req.on("close", () => clients.delete(res));
    return;
  }
  const copy = COPIES.find((c) => host === `${c.id}.localhost`);
  let body: string | Buffer | null = null;
  let rel = url.pathname.slice(1);
  if (copy) {
    body = await shipped(rel, runtime(copy) + RELOAD);
  } else if (url.pathname === "/") {
    return send(200, TYPES[".html"]!, index(port));
  } else if (url.pathname === "/start/") {
    return send(200, TYPES[".html"]!, LANDING);
  } else if (url.pathname === "/start") {
    return res.writeHead(301, { location: "/start/" }).end();
  } else if (url.pathname === "/signin" || url.pathname === "/auth/github") {
    return send(200, TYPES[".html"]!, signIn(port));
  } else if (url.pathname.startsWith("/start/")) {
    rel = rel.slice("start/".length);
    body = await shipped(rel, RELOAD);
  }
  if (body === null) return send(404, "text/plain; charset=utf-8", "not found\n");
  send(200, TYPES[extname(rel || "index.html")] ?? "application/octet-stream", body);
});

function listen(p: number): Promise<number> {
  return new Promise((ok, fail) => {
    server.once("error", fail);
    server.listen(p, "127.0.0.1", () => ok((server.address() as AddressInfo).port));
  });
}
try {
  port = await listen(opts.port === undefined ? DEFAULT_PORT : Number(opts.port));
} catch (e) {
  if (opts.port !== undefined || (e as NodeJS.ErrnoException).code !== "EADDRINUSE") throw e;
  port = await listen(0);
}
console.log(`Start here, from web/quickstart: http://localhost:${port}/\nCtrl-C stops it.`);
