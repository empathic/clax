// Anchor creation and re-resolution (spec §9 "Anchors"). Resolution order:
// selector with a matching html_hash ("exact"), the selector alone
// ("selector"), the quote located by prefix and suffix ("quote"), a
// registered custom name ("custom"); otherwise the anchor is detached.

import { type Anchor, type AnchorRect, INDEX_FILE, type ResolveMethod } from "./protocol";
import { nameOf } from "./describe";
import { sendableText, touchesRedacted } from "./sendable";
import { sha256Hex } from "./sha256";

export const AFFIX = 32;
export const MAX_QUOTE = 2000;
/** The daemon's limit on selector length, in characters. */
export const MAX_SELECTOR = 1024;
/** The element the overlay's shadow roots hang from. White label (Addendum
 * 11): a host page's DOM never names Clax. */
export const OVERLAY_TAG = "feedback-overlay";
/** The host element's name before the white label. Still recognised (never
 * made) for one release, so a host made by an older bundle or extension in
 * the same page stays out of picks, renders and snapshots. */
export const LEGACY_OVERLAY_TAG = "clax-overlay";
/** A selector for every overlay host, current or legacy. */
export const OVERLAY_HOSTS = `${OVERLAY_TAG}, ${LEGACY_OVERLAY_TAG}`;
/** Whether `el` is itself an overlay host, current or legacy. */
export const isOverlayHost = (el: Element) => el.localName === OVERLAY_TAG || el.localName === LEGACY_OVERLAY_TAG;
/** Marks an element a page renders never shows (and comment mode never
 * picks): Clax's own interface carries it, and a host marks its own. */
export const IGNORE_ATTR = "data-clax-ignore";
/** Marks an element a page render draws as a solid block of its box, and
 * whose text no comment carries (./sendable.ts). */
export const REDACT_ATTR = "data-clax-redact";
/** Marks a field (or what holds fields) whose typed value a page render
 * shows; a password field's never is. */
export const SHOW_ATTR = "data-clax-show";
/** The elements page renders leave out and comment mode never picks:
 * Clax's overlay hosts and whatever carries `IGNORE_ATTR`. */
export const UNRENDERED = `${OVERLAY_HOSTS}, [${IGNORE_ATTR}]`;
const SKIP = new Set(["SCRIPT", "STYLE", "NOSCRIPT", "TEMPLATE"]);
const SIMPLE_TAG = /^[A-Za-z][A-Za-z0-9-]*$/;

const isHigh = (c: number) => c >= 0xd800 && c <= 0xdbff;
const isLow = (c: number) => c >= 0xdc00 && c <= 0xdfff;
/** `text.slice(start, end)`, narrowed so it never starts or ends inside a
 * surrogate pair (the daemon's JSON parser rejects lone surrogates). */
function cut(text: string, start: number, end: number): string {
  if (start > 0 && start < text.length && isLow(text.charCodeAt(start)) && isHigh(text.charCodeAt(start - 1))) start++;
  if (end > start && end < text.length && isHigh(text.charCodeAt(end - 1)) && isLow(text.charCodeAt(end))) end--;
  return text.slice(start, Math.max(start, end));
}

interface Piece { node: Text; start: number }
export interface TextIndex { text: string; pieces: Piece[] }
export interface Resolved { method: ResolveMethod; element: Element; range: Range | null }

/** The concatenated data of the text nodes under `root` that a reader sees
 * (not in scripts, styles, or the Clax overlay), with each node's offset. */
export function textIndex(root: Node): TextIndex {
  const doc = root.ownerDocument ?? (root as Document);
  const walker = doc.createTreeWalker(root, NodeFilter.SHOW_TEXT, {
    acceptNode: n => {
      const p = n.parentElement;
      return p && !SKIP.has(p.tagName) && !p.closest(OVERLAY_HOSTS) ? NodeFilter.FILTER_ACCEPT : NodeFilter.FILTER_REJECT;
    },
  });
  const pieces: Piece[] = [];
  let text = "";
  for (let n = walker.nextNode(); n; n = walker.nextNode()) {
    pieces.push({ node: n as Text, start: text.length });
    text += (n as Text).data;
  }
  return { text, pieces };
}

/** The offset in `idx.text` of the boundary point (`container`, `offset`). */
export function boundaryOffset(idx: TextIndex, container: Node, offset: number): number {
  if (container.nodeType === Node.TEXT_NODE) {
    const p = idx.pieces.find(x => x.node === container);
    if (p) return p.start + Math.min(offset, p.node.data.length);
  }
  const point = container.ownerDocument!.createRange();
  point.setStart(container, offset);
  point.collapse(true);
  for (const p of idx.pieces) if (point.comparePoint(p.node, 0) >= 0) return p.start;
  return idx.text.length;
}

/** A range over `idx.text` from `start` to `end`, or null for a page without text. */
export function rangeAt(idx: TextIndex, start: number, end: number): Range | null {
  if (!idx.pieces.length) return null;
  const locate = (off: number, atEnd: boolean) => {
    for (const p of idx.pieces) {
      const stop = p.start + p.node.data.length;
      if (off < stop || (atEnd && off === stop)) return { node: p.node, offset: off - p.start };
    }
    const lastPiece = idx.pieces[idx.pieces.length - 1];
    return { node: lastPiece.node, offset: lastPiece.node.data.length };
  };
  const s = locate(start, false);
  const e = locate(end, true);
  const r = s.node.ownerDocument!.createRange();
  r.setStart(s.node, s.offset);
  r.setEnd(e.node, e.offset);
  return r;
}

/** A selector from `body` (or the nearest ancestor with a unique, simple ID),
 * adding `:nth-of-type(k)` only where a parent has several children of the tag.
 * Element names keep their case (`linearGradient`), since selectors match
 * non-HTML names case-sensitively. A name that is not plain ASCII, or one too
 * long to fit within `MAX_SELECTOR`, becomes `:nth-child(k)`, so the selector never
 * holds control characters or line separators. A path longer than
 * `MAX_SELECTOR` keeps only its trailing steps (best effort: it may then match
 * an earlier element too). */
export function cssPath(el: Element): string {
  const full = fullPath(el);
  if (full.length <= MAX_SELECTOR) return full;
  const steps = full.split(" > ");
  while (steps.length > 1 && steps.join(" > ").length > MAX_SELECTOR) steps.shift();
  return steps.join(" > ");
}

function fullPath(el: Element): string {
  const doc = el.ownerDocument;
  const parts: string[] = [];
  let cur: Element | null = el;
  while (cur && cur !== doc.body && cur !== doc.documentElement) {
    if (cur.id && cur.id.length < MAX_SELECTOR && /^[A-Za-z][\w-]*$/.test(cur.id) && doc.querySelectorAll(`#${cur.id}`).length === 1) {
      parts.unshift(`#${cur.id}`);
      return parts.join(" > ");
    }
    const tag = cur.localName;
    const parent: Element | null = cur.parentElement;
    let step = tag;
    if (!SIMPLE_TAG.test(tag) || tag.length > MAX_SELECTOR - 32) {
      step = `:nth-child(${(parent ? Array.from(parent.children).indexOf(cur) : 0) + 1})`;
    } else if (parent) {
      const same = Array.from(parent.children).filter(c => c.localName === cur!.localName && c.namespaceURI === cur!.namespaceURI);
      if (same.length > 1) step += `:nth-of-type(${same.indexOf(cur) + 1})`;
    }
    parts.unshift(step);
    cur = parent;
  }
  return parts.length ? `body > ${parts.join(" > ")}` : "body";
}

/** `sha256:<hex>` of `el`'s outer HTML, Clax's own overlay hosts left out
 * (one sits in the page's open modal dialog, ./top-layer.ts). */
export const htmlHash = (el: Element) => `sha256:${sha256Hex(withoutOverlay(el).outerHTML)}`;

/** `el`, or a copy of it without the overlay hosts in it. */
function withoutOverlay(el: Element): Element {
  if (!el.querySelector(OVERLAY_HOSTS)) return el;
  const copy = el.cloneNode(true) as Element;
  for (const h of copy.querySelectorAll(OVERLAY_HOSTS)) h.remove();
  return copy;
}

function anchorRect(target: Element | Range, win: Window): AnchorRect {
  const r = typeof target.getBoundingClientRect === "function" ? target.getBoundingClientRect() : null;
  return { x: r?.x ?? 0, y: r?.y ?? 0, w: r?.width ?? 0, h: r?.height ?? 0, scrollX: win.scrollX, scrollY: win.scrollY, viewportW: win.innerWidth };
}

function span(idx: TextIndex, el: Element): [number, number] | null {
  const inside = idx.pieces.filter(p => el.contains(p.node));
  if (!inside.length) return null;
  const lastPiece = inside[inside.length - 1];
  return [inside[0].start, lastPiece.start + lastPiece.node.data.length];
}

/** The first part of `idx.text` from `from` to `to` that is more than blanks
 * and that a comment may carry (`ok`) without a break, so the page's text
 * still holds it word for word; null when there is none. Reads no further
 * than a quote reaches. */
function sentPart(idx: TextIndex, from: number, to: number, ok: (t: Text) => boolean): [number, number] | null {
  let a = from;
  let b = from;
  const some = () => /\S/.test(idx.text.slice(a, b));
  for (const { node, start } of idx.pieces) {
    const stop = start + node.data.length;
    if (start >= to || b - a >= MAX_QUOTE) break;
    if (stop <= from) continue;
    if (ok(node)) b = Math.min(to, stop);
    else if (some()) break;
    else a = b = Math.min(to, stop);
  }
  return some() ? [a, b] : null;
}

/** The `AFFIX` characters on each side of `quote`, stopping at text a comment
 * may not carry. */
function affixes(idx: TextIndex, start: number, quote: string, ok: (t: Text) => boolean) {
  const end = start + quote.length;
  let lo = Math.max(0, start - AFFIX);
  let hi = Math.min(idx.text.length, end + AFFIX);
  for (const p of idx.pieces) {
    const stop = p.start + p.node.data.length;
    if (p.start >= hi) break;
    if (stop <= lo || ok(p.node)) continue;
    if (p.start >= end) hi = p.start;
    else lo = Math.min(start, stop);
  }
  return { prefix: cut(idx.text, lo, start), suffix: cut(idx.text, end, hi) };
}

/** `quote`, `prefix`, `suffix` and `label` of an anchor on `idx.text` from
 * `from` to `to`: only what a comment may carry (`sentPart`). */
function quoted(idx: TextIndex, from: number, to: number): Pick<Anchor, "quote" | "prefix" | "suffix" | "label"> {
  const ok = sendableText();
  const part = sentPart(idx, from, to, ok);
  if (!part) return { quote: null, prefix: null, suffix: null };
  const quote = cut(idx.text, part[0], Math.min(part[1], part[0] + MAX_QUOTE));
  return { quote, ...affixes(idx, part[0], quote, ok), ...labelOf(idx, part[0], quote) };
}

/** `idx.text` from `start` to `end` as a reader sees it: a space between two
 * text nodes of different elements (unless the join has one, or the second
 * opens with closing punctuation), whitespace and control characters
 * collapsed to one space, trimmed, cut at `max` characters; null when empty.
 * With `ok`, only the text nodes it takes. */
export function spacedText(idx: TextIndex, start: number, end: number, max: number, ok: (t: Text) => boolean = () => true): string | null {
  let out = "";
  let prev: Element | null = null;
  for (const { node, start: s } of idx.pieces) {
    if (s >= end) break;
    if (s + node.data.length <= start || !ok(node)) continue;
    const data = node.data.slice(Math.max(0, start - s), end - s);
    const parent = node.parentElement;
    out += (prev && parent !== prev && !/^[\s.,;:!?)\]}]/.test(data) ? " " : "") + data;
    prev = parent;
    if (out.length > 4 * max) break;
  }
  const t = [...out.replace(/[\s\p{Cc}\u2028\u2029]+/gu, " ").trim()].slice(0, max).join("");
  return t || null;
}

/** `{ label }`, the quote at `start` as a reader sees it (`spacedText`), when
 * that differs from the quote with its whitespace collapsed; else nothing. */
function labelOf(idx: TextIndex, start: number, quote: string): { label?: string } {
  const label = spacedText(idx, start, start + quote.length, MAX_QUOTE);
  return label && label !== quote.replace(/\s+/g, " ").trim() ? { label } : {};
}

/** `{ name }`, what `el` is called (`nameOf`), when it has a name; else nothing. */
export function named(el: Element): { name?: string } {
  const name = nameOf(el);
  return name ? { name } : {};
}

/** An anchor on `el` of the page published at `file`. */
export function buildElementAnchor(doc: Document, el: Element, file: string = INDEX_FILE): Anchor {
  const idx = textIndex(doc.body);
  const [from, to] = span(idx, el) ?? [0, 0];
  return { kind: "element", selector: cssPath(el), ...quoted(idx, from, to), html_hash: sentHash(el), rect: anchorRect(el, doc.defaultView!), custom_name: null, file, ...named(el) };
}

/** `htmlHash(el)` for a new anchor, or null where `el` is in, or holds, what
 * the page redacts. Such an anchor is found again by its selector, then its
 * quote. */
export const sentHash = (el: Element): string | null => (touchesRedacted(el) ? null : htmlHash(el));

/** An anchor on `range` of the page published at `file`. */
export function buildRangeAnchor(doc: Document, range: Range, file: string = INDEX_FILE): Anchor {
  const idx = textIndex(doc.body);
  const start = boundaryOffset(idx, range.startContainer, range.startOffset);
  const end = Math.max(start, boundaryOffset(idx, range.endContainer, range.endOffset));
  const c = range.commonAncestorContainer;
  const el = c.nodeType === Node.ELEMENT_NODE ? (c as Element) : c.parentElement!;
  return { kind: "range", selector: cssPath(el), ...quoted(idx, start, end), html_hash: sentHash(el), rect: anchorRect(range, doc.defaultView!), custom_name: null, file, ...named(el) };
}

const commonSuffix = (a: string, b: string) => { let n = 0; while (n < a.length && n < b.length && a[a.length - 1 - n] === b[b.length - 1 - n]) n++; return n; };
const commonPrefix = (a: string, b: string) => { let n = 0; while (n < a.length && n < b.length && a[n] === b[n]) n++; return n; };

/** The occurrence of `quote` in `idx.text` (inside `within` when given) whose
 * surroundings best match `prefix` and `suffix`; the first on a tie. */
export function findQuote(idx: TextIndex, quote: string, prefix: string, suffix: string, within?: [number, number]): [number, number] | null {
  if (!quote) return null;
  const [lo, hi] = within ?? [0, idx.text.length];
  let best: [number, number] | null = null;
  let bestScore = -1;
  for (let i = idx.text.indexOf(quote, lo); i !== -1 && i + quote.length <= hi; i = idx.text.indexOf(quote, i + 1)) {
    const score = commonSuffix(idx.text.slice(Math.max(0, i - prefix.length), i), prefix)
      + commonPrefix(idx.text.slice(i + quote.length, i + quote.length + suffix.length), suffix);
    if (score > bestScore) { best = [i, i + quote.length]; bestScore = score; }
  }
  return best;
}

function query(doc: Document, selector: string): Element | null {
  try { return doc.querySelector(selector); } catch { return null; }
}

/** Characters of an element's text an area fingerprint keeps. */
export const FINGERPRINT_TEXT = 32;

/** The first `FINGERPRINT_TEXT` characters of the text a reader sees in `el`
 * (as quotes read it), its text nodes joined by spaces, whitespace collapsed
 * and trimmed. Read from `idx`, the page's shared text index, when given
 * (re-anchoring many threads), else by walking only as much of `el` as that
 * needs (drawing one area), calling `read` with each text node; both give the
 * same text. */
export function textPrefix(el: Element, idx?: TextIndex, read: (t: Text) => void = () => {}): string {
  let out = "";
  const add = (t: Text) => { out = `${out} ${t.data.slice(0, 4000)}`.replace(/\p{Cc}/gu, " ").replace(/\s+/g, " ").trimStart(); };
  if (idx) {
    // The pieces inside `el` are consecutive in document order.
    let inside = false;
    for (const p of idx.pieces) {
      if (el.contains(p.node)) { inside = true; add(p.node); if (out.length > FINGERPRINT_TEXT) break; } else if (inside) break;
    }
  } else {
    const walker = el.ownerDocument.createTreeWalker(el, NodeFilter.SHOW_TEXT, {
      acceptNode: n => {
        const p = n.parentElement;
        return p && !SKIP.has(p.tagName) && !p.closest(OVERLAY_HOSTS) ? NodeFilter.FILTER_ACCEPT : NodeFilter.FILTER_REJECT;
      },
    });
    for (let n = walker.nextNode(); n && out.length < FINGERPRINT_TEXT + 1; n = walker.nextNode()) { add(n as Text); read(n as Text); }
  }
  return cut(out.trim(), 0, FINGERPRINT_TEXT);
}

/** An area's element fingerprint: its local name, text prefix, and child
 * element count. No text where a comment may not carry all of the prefix: it
 * is compared with the page's whole text, so part of it would not match. */
export function fingerprint(el: Element): { tag: string; text?: string; children: number } {
  const ok = sendableText();
  let all = true;
  const text = textPrefix(el, undefined, t => { all &&= ok(t); });
  return { tag: tagOf(el), ...(all ? { text } : {}), children: ownChildren(el) };
}

/** `el`'s child elements but Clax's overlay hosts. */
const ownChildren = (el: Element) => el.childElementCount - [...el.children].filter(isOverlayHost).length;

/** `el`'s local name, at most 64 UTF-16 units, never ending inside a surrogate pair. */
const tagOf = (el: Element) => cut(el.localName, 0, 64);

/** How alike two texts must be (`textSimilarity`) to count as the same. */
export const TEXT_ALIKE = 0.5;

/** How alike `a` and `b` are, from 0 to 1: the Dice coefficient of their
 * lower-cased character pairs (1 for two equal texts, empty ones included).
 * A changed number or word keeps two texts well above `TEXT_ALIKE`. */
export function textSimilarity(a: string, b: string): number {
  const x = a.toLowerCase();
  const y = b.toLowerCase();
  if (x === y) return 1;
  if (x.length < 2 || y.length < 2) return 0;
  const pairs = new Map<string, number>();
  for (let i = 0; i < x.length - 1; i++) { const p = x.slice(i, i + 2); pairs.set(p, (pairs.get(p) ?? 0) + 1); }
  let shared = 0;
  for (let i = 0; i < y.length - 1; i++) {
    const p = y.slice(i, i + 2);
    const n = pairs.get(p) ?? 0;
    if (n > 0) { shared++; pairs.set(p, n - 1); }
  }
  return (2 * shared) / (x.length - 1 + y.length - 1);
}

/** Whether `el` still passes for the element area anchor `a` was drawn on:
 * it has the same tag, and its child element count or its text (at least
 * `TEXT_ALIKE` similar to the recorded prefix) still agrees; only an element
 * that differs in both is another one, so live text or a changed row count
 * alone never detaches an area. Holds when no fingerprint was recorded. */
export function fingerprintHolds(a: Anchor, el: Element, index?: () => TextIndex): boolean {
  const f = a.area;
  if (!f || f.tag === undefined) return true;
  if (tagOf(el) !== f.tag) return false;
  const childrenAgree = f.children === undefined || ownChildren(el) === f.children;
  // The text is read only when the child count alone does not settle it.
  if (childrenAgree) return true;
  const textAgrees = f.text === undefined || textSimilarity(textPrefix(el, index?.()), f.text) >= TEXT_ALIKE;
  return childrenAgree || textAgrees;
}

/** How far, as a share, an area's element may have changed width since the
 * area was drawn and still be taken for the same element when only its
 * selector matched. */
export const AREA_WIDTH_SLACK = 0.25;

/** Whether `el`'s width is within `AREA_WIDTH_SLACK` of the width area anchor
 * `a`'s element had at draw time (`rect.w / area.w`). Holds when that is not
 * known, for the document (`html`), and when the viewport's width changed by
 * more than 5% since (a responsive element may then legitimately differ). */
export function areaWidthHolds(a: Anchor, el: Element, doc: Document): boolean {
  if (!a.area || !a.rect || !(a.area.w > 0) || el === doc.documentElement) return true;
  const vw = doc.defaultView?.innerWidth ?? 0;
  if (!a.rect.viewportW || Math.abs(vw - a.rect.viewportW) > 0.05 * a.rect.viewportW) return true;
  const then = a.rect.w / a.area.w;
  const now = el.getBoundingClientRect().width;
  return then <= 0 || Math.abs(now - then) <= AREA_WIDTH_SLACK * then;
}

/** Where `a` is in `doc`, the page published at `file`; null when it is
 * detached, or when it is on another page (its `file` differs). `index`
 * supplies the body's text index when one is needed, so callers resolving
 * many anchors against an unchanged page can share one walk. */
export function resolveAnchor(doc: Document, a: Anchor, custom: Map<string, Element> = new Map(), file: string = INDEX_FILE, index?: () => TextIndex, sameVersion = false): Resolved | null {
  if ((a.file || INDEX_FILE) !== file) return null;
  if (a.kind === "custom") {
    const el = a.custom_name ? custom.get(a.custom_name) : undefined;
    return el ? { method: "custom", element: el, range: null } : null;
  }
  // A parse stopped in <head> (window.stop()) leaves no <body> to anchor in.
  const body = doc.body;
  if (!body) return null;
  let walked: TextIndex | null = null;
  const text = () => walked ??= index ? index() : textIndex(body);
  const el = a.selector ? query(doc, a.selector) : null;
  if (el) {
    const method: ResolveMethod = a.html_hash && htmlHash(el) === a.html_hash ? "exact" : "selector";
    // An area has no text to confirm a selector-only match: one on an element
    // whose width moved away from its width at draw time is on other content.
    // The fingerprint only on another version than the area was drawn on:
    // on its own version the element's content may be live.
    if (method === "selector" && a.kind === "area" && el !== doc.documentElement && (!areaWidthHolds(a, el, doc) || (!sameVersion && !fingerprintHolds(a, el, text)))) return null;
    let range: Range | null = null;
    if (a.kind === "range" && a.quote) {
      const idx = text();
      const s = span(idx, el);
      const hit = s && findQuote(idx, a.quote, a.prefix ?? "", a.suffix ?? "", s);
      range = hit ? rangeAt(idx, hit[0], hit[1]) : null;
    }
    return { method, element: el, range };
  }
  if (a.quote) {
    const idx = text();
    const hit = findQuote(idx, a.quote, a.prefix ?? "", a.suffix ?? "");
    const range = hit && rangeAt(idx, hit[0], hit[1]);
    if (range) {
      const c = range.commonAncestorContainer;
      const element = c.nodeType === Node.ELEMENT_NODE ? (c as Element) : c.parentElement!;
      return { method: "quote", element, range: a.kind === "range" ? range : null };
    }
  }
  return null;
}

/** How long a detached anchor that has missed `misses` times in a row waits
 * before a change to the page retries it: the first retry is immediate, then
 * the wait doubles up to about a second. */
export function retryDelay(misses: number): number {
  return misses <= 1 ? 0 : Math.min(1_000, 100 * 2 ** (misses - 2));
}

interface Entry {
  anchor: Anchor;
  res: Resolved | null;
  /** Consecutive misses of a detached anchor since the last `reset`. */
  misses: number;
  /** When a change may next retry it (`performance.now()` milliseconds). */
  retryAt: number;
  /** The page changed since it last missed. */
  changed: boolean;
  /** Its retry is due: the next `resolve` resolves it afresh. */
  due: boolean;
}

/** Resolutions of the shell's anchors by thread ID, kept until the DOM under
 * the resolved element changes or `reset` is called (a new request from the
 * shell), so scroll and resize only re-measure. A detached anchor is retried
 * after a change under `body`, so content a page renders late is found
 * without a scroll: `retry` is called when retries fall due. The first retry
 * is immediate; after repeated misses retries back off ([`retryDelay`]), so a
 * page that changes every frame does not re-resolve a detached anchor every
 * frame. The body's text index is built at most once per unchanged page and
 * shared by every anchor resolved against it. */
export class AnchorCache {
  private readonly entries = new Map<string, Entry>();
  private readonly observer: MutationObserver;
  private index: TextIndex | null = null;
  private timer: ReturnType<typeof setTimeout> | null = null;

  constructor(private readonly doc: Document, private readonly custom: Map<string, Element> = new Map(), private readonly file: string = INDEX_FILE, private readonly retry: () => void = () => {}) {
    const win = doc.defaultView ?? window;
    this.observer = new win.MutationObserver(records => this.invalidate(records));
    const root = doc.body ?? doc.documentElement;
    if (root) this.observer.observe(root, { subtree: true, childList: true, characterData: true, attributes: true });
  }

  /** `sameVersion`: the anchor's thread was made on the version shown. */
  resolve(id: string, anchor: Anchor, sameVersion = false): Resolved | null {
    // Changes not yet delivered to the observer still invalidate.
    const pending = this.observer.takeRecords();
    if (pending.length) this.invalidate(pending);
    const hit = this.entries.get(id);
    const same = hit?.anchor === anchor;
    if (hit && same && !hit.due) return hit.res;
    const res = resolveAnchor(this.doc, anchor, this.custom, this.file, () => this.index ??= textIndex(this.doc.body!), sameVersion);
    const misses = res ? 0 : (same ? hit.misses : 0) + 1;
    this.entries.set(id, { anchor, res, misses, retryAt: performance.now() + retryDelay(misses), changed: false, due: false });
    return res;
  }

  reset(): void {
    this.entries.clear();
    this.index = null;
    this.clearTimer();
  }

  disconnect(): void {
    this.observer.disconnect();
    this.reset();
  }

  private clearTimer(): void {
    if (this.timer !== null) clearTimeout(this.timer);
    this.timer = null;
  }

  private invalidate(records: MutationRecord[]): void {
    this.index = null;
    for (const [id, e] of this.entries) {
      if (!e.res) { e.changed = true; continue; }
      const el = e.res.element;
      if (!el.isConnected || records.some(r => el.contains(r.target))) this.entries.delete(id);
    }
    this.releaseDue();
  }

  /** Marks due every changed detached anchor whose wait is over, calls
   * `retry` when any fell due, and waits for the next one still waiting. */
  private releaseDue(): void {
    this.clearTimer();
    const now = performance.now();
    let fell = false;
    let next = Infinity;
    for (const e of this.entries.values()) {
      if (e.res || e.due || !e.changed) continue;
      if (e.retryAt <= now) { e.due = true; fell = true; } else next = Math.min(next, e.retryAt);
    }
    if (next !== Infinity) this.timer = setTimeout(() => { this.timer = null; this.releaseDue(); }, next - now);
    if (fell) this.retry();
  }
}
