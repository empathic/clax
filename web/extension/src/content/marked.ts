// The parts of a page it marks with `data-clax-redact`, for the snapshot
// (which leaves them out) and the pick's screenshot (which covers them). The
// screenshot is of the drawn tab, so what is measured here is what a marked
// element draws, not only its own box: text and elements that overflow it,
// what is slotted into it, and the shadow roots inside it, closed ones too.
// Where that cannot be told the answer is null, and no screenshot is taken.
import { REDACT_ATTR, isOverlayHost } from "../../../bridge/src/anchor";
import { type Areas, MAX_AREAS, type Rect } from "../messages";

const MARKED = `[${REDACT_ATTR}]`;
/** Elements that show another document. */
const FRAMES = new Set(["iframe", "frame", "fencedframe", "object", "embed"]);
/** SVG elements whose content is drawn wherever something refers to them:
 * where cannot be told. */
const REPEATED = new Set(["pattern", "marker", "mask", "clipPath"]);
/** SVG elements that draw a copy of the element they refer to. */
const COPIES = new Set(["use", "feImage"]);
/** How long measuring may take before it gives up. */
export const MEASURE_MS = 500;
/** How far past its box a glyph's edge or an outline may reach, in CSS pixels. */
const OUTSET = 2;

/** `el`'s shadow root, closed or open: Chrome gives a content script both. */
export function shadowOf(el: Element): ShadowRoot | null {
  if (typeof chrome !== "undefined" && chrome.dom?.openOrClosedShadowRoot) {
    try {
      return chrome.dom.openOrClosedShadowRoot(el as HTMLElement) as ShadowRoot | null;
    } catch {
      // Not an element Chrome gives a root for.
    }
  }
  return el.shadowRoot;
}

export const isMarked = (el: Element) => el.hasAttribute(REDACT_ATTR);

/** The children of a shadow host that its root `root` draws inside a marked
 * part: they are in the page's own tree, outside the mark. A closed root is
 * read with the roots inside it, for a snapshot goes into none of them. */
export function slottedInMarked(root: ShadowRoot, deep = root.mode === "closed"): Node[] {
  const out = [...root.querySelectorAll<HTMLSlotElement>(`slot${MARKED}, ${MARKED} slot`)].flatMap(s => s.assignedNodes({ flatten: true }));
  if (deep) for (const el of root.querySelectorAll("*")) {
    const inner = shadowOf(el);
    if (inner) out.push(...slottedInMarked(inner, true));
  }
  return out;
}

/** The page's title, or "" when the page marks it. */
export function pageTitle(doc: Document): string {
  return doc.querySelector("title")?.closest(MARKED) ? "" : doc.title;
}

const UNSURE = Symbol("unsure");

/** Whether a computed shadow in `v` falls further from what casts it than a cover reaches. */
const far = (v: string | undefined) => [...(v ?? "").matchAll(/(-?[\d.]+)px (-?[\d.]+)px/g)].some(m => Math.abs(+m[1]) > OUTSET || Math.abs(+m[2]) > OUTSET);

/** Whether an element of style `cs` draws what is in it a second time, elsewhere. */
function redraws(cs: CSSStyleDeclaration): boolean {
  const reflect = (cs as { webkitBoxReflect?: string }).webkitBoxReflect;
  return far(cs.filter) || /url\(/.test(cs.filter ?? "") || !/^(none)?$/.test(reflect ?? "");
}

/** The element `el` is drawn in. */
const drawnIn = (el: Element): Element | null => el.assignedSlot ?? el.parentElement ?? (el.getRootNode() as Partial<ShadowRoot>).host ?? null;

/** What the SVG element `el` refers to in its own tree; null for nothing. */
function referred(el: Element): Element | null {
  const ref = el.getAttribute("href") ?? el.getAttribute("xlink:href") ?? "";
  const at = ref.indexOf("#");
  return at < 0 ? null : (el.getRootNode() as Document | ShadowRoot).getElementById(decodeURIComponent(ref.slice(at + 1)));
}

/** Whether `el` draws copies or generated text its boxes do not show: a
 * shadow of its text at a distance, or a pseudo-element's text moved or overflowing. */
function strays(el: Element, win: Window): boolean {
  const cs = win.getComputedStyle(el);
  if (redraws(cs) || far(cs.textShadow)) return true;
  for (const pseudo of ["::before", "::after"]) {
    const p = win.getComputedStyle(el, pseudo);
    if (/^(none|normal|""|'')?$/.test(p.content ?? "")) continue;
    if (cs.display === "contents" || !/^(static)?$/.test(p.position) || [p.transform, p.translate, p.rotate, p.scale].some(v => !/^(none)?$/.test(v ?? ""))
      || [p.marginTop, p.marginRight, p.marginBottom, p.marginLeft, p.textIndent].some(v => parseFloat(v ?? "") < 0) || el.scrollWidth > el.clientWidth || el.scrollHeight > el.clientHeight) return true;
  }
  return false;
}

/** The nodes drawn as `n`'s children. */
function drawnChildren(n: Element): Iterable<Node> {
  const root = shadowOf(n);
  if (root) return root.childNodes;
  const assigned = n.localName === "slot" ? (n as HTMLSlotElement).assignedNodes?.() ?? [] : [];
  return assigned.length ? assigned : n.childNodes;
}

/** The document `f` shows, when this page may read it. */
function documentIn(f: Element): Document | null {
  try {
    return (f as HTMLIFrameElement).contentDocument ?? null;
  } catch {
    return null;
  }
}

/** Whether the frame `f` draws anything. */
function shows(f: Element, win: Window): boolean {
  const r = f.getBoundingClientRect();
  if (r.width === 0 || r.height === 0) return false;
  return f.checkVisibility ? f.checkVisibility({ checkOpacity: true, checkVisibilityCSS: true }) : win.getComputedStyle(f).visibility !== "hidden";
}

/**
 * The boxes, in the viewport's CSS pixels, that cover everything `win`'s page
 * marks, as it is drawn now; null when they might not. A frame is covered
 * whole when it holds something marked, or when this page may not read it and
 * so cannot tell.
 */
export function markedAreas(win: Window, now: () => number = () => performance.now()): Areas | null {
  const started = now();
  let steps = 0;
  const step = () => { if ((++steps & 63) === 0 && now() - started > MEASURE_MS) throw UNSURE; };
  const w = win.innerWidth;
  const h = win.innerHeight;
  const boxes: Rect[] = [];
  /** What marked elements are in, once checked. */
  const around = new Set<Element>();

  const add = (r: DOMRect) => {
    if (r.width === 0 || r.height === 0) return;
    const x = Math.floor(r.left) - OUTSET;
    const y = Math.floor(r.top) - OUTSET;
    const right = Math.ceil(r.right) + OUTSET;
    const bottom = Math.ceil(r.bottom) + OUTSET;
    if (right <= 0 || bottom <= 0 || x >= w || y >= h) return;
    if (boxes.some(b => b.x <= x && b.y <= y && b.x + b.w >= right && b.y + b.h >= bottom)) return;
    if (boxes.length >= MAX_AREAS) throw UNSURE;
    boxes.push({ x, y, w: right - x, h: bottom - y });
  };
  /** The elements `el` draws copies of, those its copies refer to included. */
  const copied = (el: Element, all = new Set<Element>()): Set<Element> => {
    const of = COPIES.has(el.localName) ? referred(el) : null;
    if (of && !all.has(of)) for (const c of [of, ...of.querySelectorAll("*")]) {
      step();
      if (all.has(c)) continue;
      all.add(c);
      copied(c, all);
    }
    return all;
  };
  /** Whether `el` draws a copy of something marked, or in something marked. */
  const copiesMarked = (el: Element): boolean => {
    for (const c of copied(el)) for (let p: Element | null = c; p; p = drawnIn(p)) {
      step();
      if (isMarked(p)) return true;
    }
    return false;
  };
  /** Everything drawn in `n`, itself included. */
  const cover = (n: Node) => {
    step();
    if (n.nodeType === Node.TEXT_NODE) {
      if (!/\S/.test((n as Text).data)) return;
      const range = n.ownerDocument!.createRange();
      range.selectNodeContents(n);
      add(range.getBoundingClientRect());
    } else if (n.nodeType === Node.ELEMENT_NODE) {
      const el = n as Element;
      // Before `display`: what is not drawn itself may be drawn by reference.
      if (REPEATED.has(el.localName) || el.localName === "feImage") throw UNSURE;
      if (win.getComputedStyle(el).display === "none") return;
      if (strays(el, win)) throw UNSURE;
      for (const c of copied(el)) if (strays(c, win)) throw UNSURE;
      add(el.getBoundingClientRect());
      for (const c of drawnChildren(el)) cover(c);
    }
  };
  /** Whether nothing in `root` is marked, nor in a frame it cannot read. */
  const clear = (root: Document | ShadowRoot): boolean => {
    for (const el of root.querySelectorAll("*")) {
      step();
      if (isMarked(el)) return false;
      const shadow = shadowOf(el);
      if (shadow && !clear(shadow)) return false;
      if (FRAMES.has(el.localName) && shows(el, win) && !clearFrame(el)) return false;
    }
    return true;
  };
  const clearFrame = (f: Element) => { const d = documentIn(f); return d !== null && clear(d); };
  const visit = (root: Document | ShadowRoot) => {
    for (const el of root.querySelectorAll("*")) {
      step();
      if (isOverlayHost(el)) continue;
      if (isMarked(el) || (COPIES.has(el.localName) && copiesMarked(el))) {
        cover(el);
        for (let p = drawnIn(el); p && !around.has(p); p = drawnIn(p)) {
          step();
          if (REPEATED.has(p.localName) || redraws(win.getComputedStyle(p))) throw UNSURE;
          around.add(p);
        }
      }
      const shadow = shadowOf(el);
      if (shadow) visit(shadow);
      if (FRAMES.has(el.localName) && shows(el, win) && !clearFrame(el)) {
        if (redraws(win.getComputedStyle(el))) throw UNSURE;
        add(el.getBoundingClientRect());
      }
    }
  };

  try {
    visit(win.document);
  } catch {
    // Too much to measure, or a page that cannot be measured.
    return null;
  }
  // A pinch-zoomed tab shows a part of the viewport the boxes are measured in.
  if (boxes.length && Math.abs((win.visualViewport?.scale ?? 1) - 1) > 0.001) return null;
  return w > 0 && h > 0 ? { w, h, boxes } : null;
}
