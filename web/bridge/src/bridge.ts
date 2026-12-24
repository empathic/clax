/**
 * Runtime bridge injected into every published page.
 * It exposes `window.clax` (clax.ts), each capability's namespace under the
 * root contract the page's tag names (`data-contract`), and on a page whose
 * tag names no `clax@` root (every page published before it) also the
 * `claude` global of contract 0.3.0, whose `use(name)` is a polyfill over
 * `window.clax` that resolves
 * the namespace of each capability this view gets and `null` for the rest
 * (see `polyfill-claude.ts`); both share one grant per capability.
 * `db`, `assets`, `user` and `room` call the page's own origin
 * (`/_clax/api/…`, caps/origin.ts), framed or top-level, as does the
 * page-view report a tag with `data-count="1"` asks for (`count.ts`, one per
 * load, on a hosted Clax); the others are the
 * framing shell's, and unframed they resolve `null`. Calls to the shell and
 * its answers travel as `clax:use`/`call`/`event` messages (see `protocol.ts`),
 * queued until the shell's welcome; a change of what the shell grants while
 * the page is open (an approval, a withdrawal) arrives as `clax:available`
 * and reaches the page as `onAvailable`, with no reload. When framed, it greets the shell with `clax:hello`
 * (target "*"; artifact, version, and the page's published file, no page
 * content), then takes orders only from `window.parent` at
 * an origin in `shellOrigins` of its tag's `data-origin` (the daemon's
 * public origin, or the Clax app's shell origin), and replies to that
 * origin only:
 * comment mode (hover outline, element and range picks with anchors and PNG
 * clips within the budget in `clip.ts`, drawn areas clipped to exactly the
 * rectangle, rendered only once the shell's composer for the pick has focus,
 * Option widening with keys the shell forwards), anchor
 * resolution (an area's rectangle projected onto its element's current box),
 * the dashed outline of the focused thread's area, scroll-to, and the live
 * layers (`live.ts`: this viewer's pointer and selection out as `clax:cursor`,
 * other people's drawn from `clax:peers`, open threads' quotes highlighted;
 * see `protocol.ts`). Every HTML
 * page of a version carries the bridge; anchors it builds name this page's
 * file, and anchors on other files never resolve here. Once welcomed, a plain
 * click on a link to another page of the version that the page did not cancel
 * is cancelled and handed to the shell (`clax:navigate`), which follows it
 * with one history entry; a link to this page under another spelling of its
 * path (`index.html` for `/v/<n>/`) is followed in place (`followInPlace`). After the welcome and
 * on every `hashchange` it reports the page's fragment (`clax:hash`). After
 * a welcome with `app: true` (the Clax app's shell) it reports the page's
 * scroll position as it scrolls (`clax:scroll`), and scrolls the page to the
 * position the welcome carries (`restoreScroll`), with `scroll.ts` from the
 * caps part, loaded on that welcome, so a page outside the app loads none of
 * it; with `routes.ts` from the same part it reports the page's own
 * `history.pushState` routes (`clax:route`) and takes the shell back among
 * them (`clax:back`). On
 * `pagehide` it says `clax:bye`, and the shell stops sending until the next
 * document greets. Framed, it tells the shell what Clax's lockdown refused
 * the page from other origins (`clax:blocked`, `blocked.ts`: each directive
 * and origin once, no path or query), after every welcome. In a frame the shell named `INSPECT_FRAME` it keeps the
 * page's errors from before its first script (`inspect.ts`); it answers the
 * app's inspect view's `clax:inspect` with the clip part's inspection
 * (`clax:inspection`), and there only, its `clax:test` with the test part's
 * run of the draft's test files (`clax:tests`). In a frame named
 * `MIGRATE_FRAME` it ends the page's markup before any of it runs, and
 * answers `clax:migrate` with the test part's run of an app bundle's
 * migration (`clax:migration`).
 * The daemon serves it right after the doctype (first in the skeleton's
 * `<head>` for a fragment), and only the document's first bridge tag runs, so
 * `window.clax` (and a legacy page's `claude` global) exists before any page script; shell
 * orders that read the page's content wait until the document has parsed.
 * While the page holds a `comments.customAnchors` registration, the bridge's
 * own comment mode, anchor resolution, and scroll-to stand down: the page
 * places the pins, and its placements are re-sent on scroll and resize.
 *
 * Comment mode with anchoring and areas, clip rendering, and the
 * capabilities' page-side members are lazy parts (parts/*.ts) imported from
 * beside this script, never before the page has parsed: comment mode on the
 * first shell order that needs it (in practice right after the welcome),
 * clips when comment mode turns on, on the page's first request for an
 * origin capability (the polyfill's `use()`, or a window.clax member or `available`)
 * the `origin` part (the site's client, those
 * capabilities' members and the room's socket), on a framed page's first
 * request for a shell capability the `caps` part (an unframed page gets
 * null for those without loading anything), and `room` and `sample` each a
 * part of their own once granted. A part that cannot load is reported to the
 * shell once (clax:degraded). Waiting for the parse keeps the parts' module
 * loads from ever coming before the page's own import maps; the shell hears
 * of the first need that waits for it and of the parse's end (clax:wait),
 * so a page slow to parse can be named as the wait.
 */
import { loadParts } from "clax-bridge-parts";
import { now } from "../../shell/src/clock";
import type { Resolved } from "./anchor";
import { acceptFromShell, forwardedKey, pageShortcut, shellOrigins } from "./channel";
import { type Blocked, BlockedLog, lockdownRefusal } from "./blocked";
import { commentsContext } from "./comments-context";
import { type CountWorld, count } from "./count";
import { type ErrorRing, installErrorRing } from "./inspect";
import { hashFor, helloFor, isFirstBridge, parseContract, readMeta, takeLoad } from "./meta";
import { followInPlace, linkOutside, linkToHandOver } from "./nav";
import type { CommentPart, Parts } from "./parts/types";
import { type Clock, PART_TIMEOUT_MS, type Showing, TRY_AGAIN_MS, afterShowing, retrying } from "./part-loader";
import { PickFlow } from "./pick";
import { type Anchor, type AnchorResult, type Box, type BridgeToShell, type CallRequest, INSPECT_FRAME, MIGRATE_FRAME } from "./protocol";
import { Rpc } from "./rpc";
import type { Routes } from "./routes";
import { whenParsed } from "./parsed";
import { ORIGIN_CAPABILITIES } from "./capabilities";
import { type Grant, installGlobals, makeClax } from "./clax";
import { installClaudePolyfill } from "./polyfill-claude";

/** How long the focus outline flashes after a scroll-to (`showFocus` with
 * `flash` in comment-mode.ts: two 0.9 s pulses). */
const FOCUS_FLASH_MS = 1800;

/** How often, at most, anchors are resolved again while the page scrolls or resizes. */
const REFLOW_MS = 50;

/** The most the inspect view's tests wait for the page's use() calls. */
const USES_MS = 5000;

type Mode = InstanceType<CommentPart["CommentMode"]>;
type Cache = InstanceType<CommentPart["AnchorCache"]>;
type Hook = InstanceType<CommentPart["LiveHook"]>;
/** Comment mode and the live layers' hand-off once their part has loaded. */
type Live = { part: CommentPart; mode: Mode; layer: Hook; cache(): Cache; reset(): void };
type PartName = keyof Parts;

(() => {
  // One bridge per document: any bridge tag after the document's first one
  // (a copy the page carried in, or a second injection) stands down.
  const script = document.currentScript as HTMLScriptElement | null;
  if (!isFirstBridge(script)) return;
  // Taken first, and kept in this scope alone.
  const load = takeLoad(script);
  // In the app's migration view the page runs none of its own markup: the
  // bridge, its first script, turns the rest of the document into hidden
  // text before the parser reaches any of it, so only the migration writes.
  const migrateFrame = window.parent !== window && window.name === MIGRATE_FRAME;
  if (migrateFrame && document.readyState === "loading") document.write("<plaintext hidden>");
  const meta = readMeta(script);
  (window as any).__clax = meta;
  commentsContext.version = meta.version;
  commentsContext.file = meta.file;
  // The parts' URLs are fixed now, before any page script could change the
  // tag. No part is requested before the page has parsed; the listener for
  // that goes on now, ahead of the page's own.
  const loaders = loadParts(script?.src || location.href);
  let parsed = document.readyState !== "loading";
  const whenDone = new Promise<void>(resolve => whenParsed(document, () => { parsed = true; resolve(); }));
  // The timers and clock as they are now: a page replacing them later can
  // only hold up or hurry its own parts. (`now` is the shell's clock module,
  // which a test build lets the browser tests advance.)
  const clock: Clock = { now, setTimeout: setTimeout.bind(window), clearTimeout: clearTimeout.bind(window) as (t: unknown) => void };

  // The shell's window as it is when the bridge loads: a page script that
  // later replaces `window.parent` can neither read nor alter what the
  // bridge posts, nor pose as the shell.
  const shellWin = window.parent;
  const framed = shellWin !== window;
  // In a frame the shell named for inspection, the page's errors from its
  // first script on (`inspect.ts`); the observer the settle wait uses, as it
  // is now.
  const inspectFrame = framed && window.name === INSPECT_FRAME;
  const ring: ErrorRing = inspectFrame ? installErrorRing(window) : [[], []];
  const Observer = MutationObserver;
  let shellOrigin: string | null = null;
  // On a trusted host's frame every message says this load's value, and goes
  // to a parent on this page's own host, where the shell is
  // (`location.origin`, which names the host in a sandbox too).
  const host = location.origin;
  const post = (m: BridgeToShell, transfer: Transferable[] = []) =>
    load === null ? shellWin.postMessage(m, shellOrigin ?? "*", transfer) : shellWin.postMessage({ ...m, load }, host, transfer);
  /** Reports a failed attempt to load `part`: to the shell once it has
   * welcomed this page (every part is first asked for after that). */
  const failed = (part: PartName) => (e: unknown) => {
    console.warn(`clax: the ${part} part of the bridge could not load`, e);
    if (framed && shellOrigin !== null) post({ type: "clax:degraded", part, message: e instanceof Error ? e.message : String(e) });
  };
  // Each part loads on need, never before the page has parsed (so never
  // before the page's own import maps), within a time limit, and again on a
  // later need after a failure (part-loader.ts). The shell hears of the
  // first need that waits for the parse, and of the parse's end
  // (`clax:wait`). The Clax app's WebView may treat the page as hidden while
  // the app shows it, so there it always counts as showing, also while the
  // app is covered or in the background: a load's limit may run out there.
  const onShowing = new Set<() => void>();
  const showing: Showing = {
    now: () => appShell || document.visibilityState !== "hidden",
    onChange: f => {
      onShowing.add(f);
      document.addEventListener("visibilitychange", f);
      return () => { onShowing.delete(f); document.removeEventListener("visibilitychange", f); };
    },
  };
  let waited = false;
  const wait = () => {
    if (waited || shellOrigin === null) return;
    waited = true;
    post({ type: "clax:wait", waiting: true });
    void whenDone.then(() => post({ type: "clax:wait", waiting: false }));
  };
  const onNeed = <T>(name: PartName, request: (attempt: number) => Promise<T>) => {
    // Only comment mode tries again by itself: a capability's caller hears at once.
    const next = retrying(name, request, failed(name), clock, showing, name === "comment" ? TRY_AGAIN_MS : []);
    return (press?: boolean) => parsed ? next(press) : (wait(), whenDone.then(() => next(press)));
  };
  const parts = Object.fromEntries(Object.entries(loaders).map(([name, request]) => [name, onNeed(name as PartName, request as (attempt: number) => Promise<unknown>)])) as unknown as { [K in PartName]: (press?: boolean) => ReturnType<Parts[K]> };
  const clips = () => parts.clip();
  const rpc = new Rpc(m => post(m));
  // The origin's capabilities load the `origin` part, framed or not; the
  // shell's load the `caps` part, framed only: unframed they are null at once.
  // A page the Clax app serves sends its site API writes by the shell
  // (`data-api="shell"`, read now, before any page script runs).
  // A trusted host's frame (`data-api="frame"`: sandboxed on a path of the
  // shell's host, its origin opaque, so it keeps no site cookie) sends
  // every site API call by the shell, reads included.
  const relayAll = framed && script?.dataset.api === "frame";
  const relay = framed && (script?.dataset.api === "shell" || relayAll);
  const noCookie = () => post({ type: "clax:no-cookie" });
  const resolveUse = (name: string): Promise<Grant | undefined> | null => ORIGIN_CAPABILITIES.includes(name)
    ? parts.origin().then(o => o.originUse(name, framed && rpc, parts.room, relay ? o.relayedSite(rpc, noCookie, relayAll) : undefined, noCookie))
    : framed ? parts.caps().then(c => c.resolveUse(name, { rpc, sample: parts.sample, env: { ctx: commentsContext, clip: clips } })) : null;
  // The page's requests for a capability (the polyfill's use(), window.clax) not yet
  // answered: the inspect view's tests start once they have
  // (`usesSettled`), as a page that wires its controls after its first
  // request is ready only then. One grant per name serves both globals.
  const using = new Set<Promise<unknown>>();
  const grants = new Map<string, Promise<Grant>>();
  const grantOf = (name: string): Promise<Grant> => {
    let g = grants.get(name);
    if (!g) {
      const p = resolveUse(name);
      g = p ? p.then(r => r ?? null) : Promise.resolve(null);
      const kept: Promise<unknown> = g.then(() => {}, () => {}).finally(() => { using.delete(kept); });
      using.add(kept);
      grants.set(name, g);
    }
    return g;
  };
  // Which runtime the page was written against: a `clax@` root gets
  // window.clax alone; any other value (every page published before Clax's
  // own root) gets the polyfill's `claude` global beside it.
  const contract = parseContract(meta.contract);
  // The shell reports a change of what it grants (`clax:available`, an
  // approval landing or one withdrawn): the grant kept for that name goes,
  // so window.clax asks again and reports the change to onAvailable.
  let changed!: (name: string, available: boolean) => void;
  const clax = makeClax(grantOf, l => { changed = l; }, contract.family === "clax" ? meta.contract : "clax@1.0");
  /** Once every use() asked so far has answered and the page has had a
   * turn after, or `ms` passed. */
  const usesSettled = (ms: number) => Promise.race([
    Promise.all([...using]).then(() => new Promise(r => setTimeout(r, 0))),
    new Promise(r => setTimeout(r, ms)),
  ]);

  // A page that already defined a non-configurable window.clax or
  // `claude` keeps its own, with a warning. The polyfill is over the
  // bridge's clax, so a page's own window.clax leaves the polyfill working.
  installGlobals(window, clax);
  if (contract.family === "legacy") installClaudePolyfill(clax, window);

  // One page-view report per load when the tag asks for it (`count.ts`),
  // with `fetch` as it is now, before any page script.
  count({
    data: script?.dataset, meta, framed, name: window.name, origin: location.origin, win: window,
    nav: navigator as CountWorld["nav"], doc: document, perf: performance, Observer: self.PerformanceObserver,
    fetch: fetch.bind(window), clock,
  });

  if (!framed) return; // opened directly: there is no shell

  // The feedback overlay's report calls (web/overlay/src/page-relay.ts), posted to this window by a script of this page.
  addEventListener("message", e => {
    const m = e.data as Partial<CallRequest> | null;
    if (e.source !== window || m?.type !== "clax:call" || m.ns !== "reporter" || m.method !== "fetch") return;
    if (typeof m.id !== "string" || !m.id.startsWith("overlay:") || !Array.isArray(m.args)) return;
    rpc.forward({ type: "clax:call", id: m.id, ns: "reporter", method: "fetch", args: m.args });
  });

  // The tag names the shell's origin (`data-origin`): the page's own URL,
  // on its site, does not.
  const origins = shellOrigins(script?.dataset.origin);
  const box = (t: Element | Range): Box => { const r = t.getBoundingClientRect(); return { x: r.x, y: r.y, w: r.width, h: r.height }; };

  /** Where a resolved anchor is now: an area's rectangle projected onto its
   * element, else the range or element. */
  const placeOf = (l: Live, anchor: Anchor, r: Resolved): Box => {
    if (anchor.kind === "area" && anchor.area) return l.part.placeArea(anchor, r.element);
    return box(r.range ?? r.element);
  };

  // Anchors are resolved once per shell request; scroll and resize only
  // re-measure, unless the DOM under a resolved element changed since.
  let anchors: { id: string; anchor: Anchor; sameVersion?: boolean; highlight?: boolean }[] = [];
  let latestResolve: unknown = null;
  // The thread the shell focuses (hovered in its list, or selected); its
  // area, if it is one, is outlined dashed.
  let focusId: string | null = null;
  // The shell's comment mode; the bridge's own hit testing follows it unless
  // a custom-anchors registration is live.
  let shellMode = false;
  let welcomed = false;
  // Welcomed by the Clax app's shell, whose host attests the viewer's finger:
  // a hold-then-drag picks on its release, with no chip to confirm it.
  let appShell = false;
  // The page's own pushState routes, watched once the app shell welcomed.
  let routes: Routes | undefined;

  // What the lockdown refused the page from other origins (`blocked.ts`),
  // heard from before any page script runs, told to the shell once it has
  // welcomed this page, and all of it again after each welcome.
  const blocked = new BlockedLog();
  const tell = (b: Blocked) => { if (welcomed) post({ type: "clax:blocked", ...b }); };
  document.addEventListener("securitypolicyviolation", e => {
    const b = lockdownRefusal(e, location.origin);
    if (b && blocked.add(b)) tell(b);
  }, true);

  // A pick's clip is rendered only once the shell's composer for it has
  // focus (see `pick.ts`).
  const picks = new PickFlow(window, post, meta.version);

  let live: Promise<Live> | null = null;
  /** Runs `f` with comment mode once its part has loaded; calls run in the
   * order they were made. With `press`, a part that failed is loaded again
   * at once (part-loader.ts). */
  const withComment = (f: (l: Live) => void, press = false) => {
    if (!live) {
      const loading: Promise<Live> = parts.comment(press).then(part => {
        // One cache for resolving and focusing. A detached thread is retried
        // when the page changes (content rendered late), not only on scroll or resize.
        let resolutions: Cache | null = null;
        // The live layers (spec 2026-10-11-clax-dev-hosted-design §16.3):
        // this viewer's pointer and selection out, other people's in, from
        // a part of their own loaded on need.
        const layer: Hook = new part.LiveHook(document, post, clock, parts.live);
        const mode: Mode = new part.CommentMode(document, {
          hover: t => post({ type: "clax:hover", selector: t ? part.cssPath(t instanceof Element ? t : part.blockAncestor(t.commonAncestorContainer, window)) : null, rect: t ? box(t) : null }),
          pickElement: el => { void picks.start(part.buildElementAnchor(document, el, meta.file), () => clips().then(c => c.renderTargetClip(el)), part.desc(el)).finally(() => mode.captured()); },
          pickRange: r => { void picks.start(part.buildRangeAnchor(document, r, meta.file), () => clips().then(c => c.renderTargetClip(r))).finally(() => mode.captured()); },
          // The clip is the drawn rectangle, placed on its element at release,
          // cropped out of a render of that element. The rectangle stays drawn
          // (as capturing) until the pick is posted.
          pickArea: r => {
            const el = part.containingElement(document, r);
            const anchor = part.buildAreaAnchor(document, r, meta.file, el);
            const at = part.areaBox(anchor.area!, part.boxOf(el));
            void picks.start(anchor, () => clips().then(c => c.renderAreaClip(el, at))).finally(() => mode.captured());
          },
          cancel: () => { mode.set(false); post({ type: "clax:cancel" }); },
          live: layer,
        }, { confirmDrag: () => !appShell });
        commentsContext.liveChanged = () => mode.set(shellMode && !commentsContext.live);
        return {
          part,
          mode,
          layer,
          cache: () => resolutions ??= new part.AnchorCache(document, undefined, meta.file, () => reflow()),
          reset: () => resolutions?.reset(),
        };
      });
      // A failed load is reported by the loader; the next need tries again.
      loading.catch(() => { if (live === loading) live = null; });
      live = loading;
    }
    live.then(f, () => {});
  };

  /** The pending steps of the last scroll-to's flash. */
  const flashTimers: ReturnType<typeof setTimeout>[] = [];
  const updateFocus = (l: Live, flash = false) => {
    const f = focusId === null || commentsContext.live ? undefined : anchors.find(a => a.id === focusId);
    const r = f?.anchor.kind === "area" ? l.cache().resolve(f.id, f.anchor, f.sameVersion === true) : null;
    l.mode.showFocus(f && r ? placeOf(l, f.anchor, r) : null, flash);
  };
  const resolveAll = (l: Live, requestId: string | null) => {
    const resolved = l.cache();
    const results: AnchorResult[] = anchors.map(({ id, anchor, sameVersion }) => {
      const r = resolved.resolve(id, anchor, sameVersion === true);
      return r ? { id, found: true, method: r.method, rect: placeOf(l, anchor, r) } : { id, found: false, method: null, rect: null };
    });
    // Open threads' quotes stay highlighted in the page (spec §16.3).
    l.layer.quotes(anchors, resolved);
    post({ type: "clax:anchors", requestId, results });
    updateFocus(l);
  };
  let reflowing = false;
  // Anchors are resolved again at most every REFLOW_MS of scrolling or
  // resizing, by a timer: a document the browser treats as hidden (the Clax
  // app's WebView, while the app shows it) runs no animation frames.
  const reflow = () => {
    // While the page anchors threads itself (comments.customAnchors), it
    // re-reports its placements, and the shell's anchors are not resolved.
    commentsContext.reflow?.();
    if (commentsContext.live || !anchors.length || reflowing) return;
    reflowing = true;
    setTimeout(() => { reflowing = false; withComment(l => resolveAll(l, null)); }, REFLOW_MS);
  };
  addEventListener("scroll", reflow, { passive: true, capture: true });
  addEventListener("resize", reflow);

  /** Turns the bridge's comment mode to follow the shell's. The clip part
   * starts loading once comment mode is on, so a pick's screenshot does not
   * wait for it, and a page whose comment part cannot load reports that, not
   * the clip part. Comment mode that never loaded is off already. `press`:
   * the shell says the viewer pressed Comment, or welcomes the page with
   * comment mode on, having heard of no failure. The part waits for the
   * page's parse, which has no end of its own: comment mode that has waited
   * for it as long as a load may take is reported as one that failed. The
   * shell then turns it off, and turning it on again waits anew. */
  let stopParseLimit = () => {};
  const followMode = (press: boolean) => {
    stopParseLimit();
    if (shellMode && !parsed) stopParseLimit = afterShowing(clock, showing, PART_TIMEOUT_MS, () => {
      if (!parsed) failed("comment")(new Error(`the page was not parsed within ${PART_TIMEOUT_MS / 1000} s`));
    });
    if (shellMode || live) withComment(l => {
      l.mode.set(shellMode && !commentsContext.live);
      if (shellMode) void clips().catch(() => {});
    }, press);
  };

  /** Once the page has parsed after the shell's welcome, comment mode loads
   * and is set up (still off), in a task of its own, so it is ready when the
   * viewer turns it on. A part that cannot load is reported then, not only
   * when the viewer presses Comment. */
  let prefetched = false;
  const prefetch = () => {
    if (prefetched) return;
    prefetched = true;
    whenParsed(document, () => setTimeout(() => withComment(() => {})));
  };

  // Bubble phase on the window: the page's own handlers run first, and comment
  // mode's capture-phase handler stops a click before it gets here.
  addEventListener("click", e => {
    const outside = load === null ? null : linkOutside(e, location.href);
    if (outside !== null) {
      e.preventDefault();
      window.open(outside, "_blank", "noopener");
      return;
    }
    const link = linkToHandOver(e, { welcomed, pageUrl: location.href, file: meta.file });
    if (!link) return;
    e.preventDefault();
    if (link.kind === "page") post({ type: "clax:navigate", file: link.file, ...(link.hash ? { hash: link.hash } : {}) });
    else followInPlace(link.hash, location);
  });

  // The viewer's C in the page is the shell's C (`pageShortcut`), told to the
  // shell once welcomed, and only if the page has not cancelled it a task
  // later, when every listener of the page's, on the window too, has run.
  if (framed) addEventListener("keydown", e => {
    const key = welcomed ? pageShortcut(e) : null;
    if (key) setTimeout(() => { if (!e.defaultPrevented) post({ type: "clax:shortcut", key }); });
  });

  // The shell keeps its address bar's fragment in step with the page's.
  addEventListener("hashchange", () => { if (welcomed) post(hashFor(location.hash)); });

  // The shell's light/dark choice on the page's root (the page contract's
  // `:root[data-theme]`); the system again removes only a theme the shell set,
  // never one the page set itself.
  let themed = false;
  const theme = (t: "light" | "dark" | null) => {
    const root = document.documentElement;
    if (t) { root.dataset.theme = t; themed = true; } else if (themed) { delete root.dataset.theme; themed = false; }
  };

  addEventListener("message", e => {
    const m = acceptFromShell(e, shellWin, origins);
    if (!m) return;
    shellOrigin = e.origin;
    switch (m.type) {
      case "clax:welcome":
        theme(m.theme ?? null);
        // The app's word makes a page the document calls hidden count as
        // showing: the loads under way hear it, as no event says so.
        if (m.app === true && !appShell) { appShell = true; for (const f of [...onShowing]) f(); }
        welcomed = true; appShell = m.app === true; shellMode = m.mode === "comment"; followMode(shellMode); rpc.connect(); post(hashFor(location.hash));
        for (const b of blocked.all) tell(b);
        prefetch();
        if (m.app) void parts.caps().then(c => { routes = c.app(window, post, meta.file, m.restoreScroll); }, () => {});
        break;
      case "clax:use-result": case "clax:call-result": case "clax:event": rpc.accept(m); break;
      case "clax:available": grants.delete(m.name); changed(m.name, m.available === true); break;
      case "clax:comment-mode": shellMode = m.on; followMode(m.press === true); break;
      case "clax:theme": theme(m.theme); break;
      // In place, with no entry of its own, and only ever its fragment: the
      // URL up to `#` is the page's own (absolute, so no <base> moves it).
      case "clax:hash": location.replace(location.href.split("#")[0] + "#" + m.hash.slice(1)); break;
      case "clax:greet": post({ ...helloFor(meta), again: true }); routes?.report(); break;
      case "clax:back": routes?.back(m.depth); break;
      // After this page reported clax:no-cookie: granted, the shell starts
      // the handshake again.
      case "clax:storage-access":
        Promise.resolve(document.requestStorageAccess?.()).then(() => !!document.requestStorageAccess, () => false)
          .then(granted => post({ type: "clax:storage-access", granted }));
        break;
      case "clax:resolve-anchors": {
        if (commentsContext.live) break;
        // The anchors take effect (for reflows too) once the page has parsed,
        // and only the latest request's.
        latestResolve = m;
        whenParsed(document, () => {
          // No threads, and none resolved before: answered without loading
          // comment mode (nothing is focused or outlined either).
          if (!m.anchors.length && !live) {
            if (latestResolve !== m || commentsContext.live) return;
            anchors = [];
            post({ type: "clax:anchors", requestId: m.requestId, results: [] });
            return;
          }
          withComment(l => {
            if (latestResolve !== m || commentsContext.live) return;
            anchors = m.anchors; l.reset(); resolveAll(l, m.requestId);
          });
        });
        break;
      }
      case "clax:scroll-to": whenParsed(document, () => withComment(l => {
        if (commentsContext.live) return;
        // A later scroll-to replaces an earlier one's flash.
        for (const t of flashTimers.splice(0)) clearTimeout(t);
        const r = l.part.resolveAnchor(document, m.anchor, undefined, meta.file, undefined, m.sameVersion === true);
        if (!r) return;
        const behavior: ScrollBehavior = self.matchMedia?.("(prefers-reduced-motion: reduce)").matches ? "auto" : "smooth";
        if (m.anchor.kind === "area" && m.anchor.area) {
          // The drawn area is centred, not its element (often far taller).
          const a = placeOf(l, m.anchor, r);
          scrollBy({ left: a.x + a.w / 2 - innerWidth / 2, top: a.y + a.h / 2 - innerHeight / 2, behavior });
          // After its flash the outline follows the focused thread again:
          // it stays only while the shell focuses this thread.
          flashTimers.push(setTimeout(() => {
            l.mode.showFocus(placeOf(l, m.anchor, r), true);
            flashTimers.push(setTimeout(() => updateFocus(l), FOCUS_FLASH_MS));
          }, 350));
        } else {
          r.element.scrollIntoView({ block: "center", behavior });
          flashTimers.push(setTimeout(() => l.mode.flash(r.range ?? r.element), 350));
        }
      })); break;
      // The focused thread's area is outlined once the page has parsed.
      // Only a resolved thread can be outlined, so comment mode not yet loaded has none to show.
      case "clax:focus": focusId = typeof m.id === "string" ? m.id : null; whenParsed(document, () => { if (live) withComment(l => updateFocus(l)); }); break;
      // Other people's pointers and selections, drawn once the page has parsed.
      // (The comment part loads only once the page has parsed.)
      case "clax:peers": withComment(l => l.layer.peers(m)); break;
      case "clax:pick-refused": if (typeof m.pickId === "string") picks.answer(m.pickId, false); break;
      case "clax:composer-ready": if (typeof m.pickId === "string") picks.answer(m.pickId, true); break;
      // The app's inspect view asks what the page looks like once it settles
      // (`inspect.ts`), with the clip part; the answer goes to the shell only.
      case "clax:inspect": void clips().then(c => c.inspect(window, ring, m, post, clock, Observer), () => {}); break;
      // The inspect view asks the draft's page to run its test files
      // (`harness.ts`), with the test part, only in the frame it named.
      case "clax:test": if (inspectFrame && typeof m.requestId === "string") {
        const requestId = m.requestId;
        void usesSettled(USES_MS).then(() => parts.test()).then(t => t.test(window, m, post, clock), err => post({ type: "clax:tests", requestId, error: `the test harness did not load: ${err instanceof Error ? err.message : String(err)}` }));
      } break;
      // And, only in the migration view's frame, an app bundle's migration
      // (`harness.ts`), the same way.
      case "clax:migrate": if (migrateFrame && typeof m.requestId === "string") {
        const requestId = m.requestId;
        void parts.test().then(t => t.migrate(window, m, post, clock, clax), err => post({ type: "clax:migration", requestId, ok: false, error: `the test harness did not load: ${err instanceof Error ? err.message : String(err)}` }));
      } break;
      case "clax:key": {
        const k = forwardedKey(m);
        // Keys count only in comment mode, which loads as it turns on.
        if (k && live) withComment(l => l.mode.key(k.key, k.down));
        break;
      }
    }
  });
  // Before the frame shows another document (a link to another site, say),
  // so the shell sends this page's data to nothing that comes next. A page
  // kept whole in the back/forward cache (`persisted`, with the shell around
  // it) comes back as it was, so it says nothing.
  addEventListener("pagehide", e => { if (!e.persisted) post({ type: "clax:bye" }); });
  post(helloFor(meta));
})();
