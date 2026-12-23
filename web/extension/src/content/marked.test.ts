// What a page marks, measured for the screenshot. jsdom has no layout, so an
// element's box is its `data-at="x y w h"`, and its text's is `data-text`
// (its box when it has none).
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { MAX_AREAS } from "../messages";
import { MEASURE_MS, markedAreas, pageTitle } from "./marked";

const rect = (at: string | null | undefined) => {
  const [x, y, w, h] = (at ?? "0 0 0 0").split(" ").map(Number);
  return { x, y, width: w, height: h, left: x, top: y, right: x + w, bottom: y + h } as DOMRect;
};
const range = Range.prototype as { getBoundingClientRect?: () => DOMRect };
/** Styles jsdom does not compute, by element ID (and pseudo-element). */
let styles: Record<string, Partial<CSSStyleDeclaration>>;
/** Closed shadow roots, as Chrome gives them to a content script. */
let closed: Map<Element, ShadowRoot>;

beforeEach(() => {
  styles = {};
  closed = new Map();
  document.body.innerHTML = "";
  vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(function (this: Element) { return rect(this.getAttribute("data-at")); });
  range.getBoundingClientRect = function (this: Range) { const p = this.startContainer.parentElement; return rect(p?.getAttribute("data-text") ?? p?.getAttribute("data-at")); };
  const real = window.getComputedStyle.bind(window);
  vi.spyOn(window, "getComputedStyle").mockImplementation((el, pseudo) => {
    const own = styles[`${el.id}${pseudo ?? ""}`];
    if (pseudo) return { content: "none", position: "static", transform: "none", ...own } as CSSStyleDeclaration;
    const cs = real(el);
    return { display: cs.display, visibility: cs.visibility, filter: "none", textShadow: "none", ...own } as CSSStyleDeclaration;
  });
  vi.stubGlobal("chrome", { dom: { openOrClosedShadowRoot: (el: Element) => closed.get(el) ?? el.shadowRoot } });
});
afterEach(() => { delete range.getBoundingClientRect; vi.unstubAllGlobals(); vi.restoreAllMocks(); });

const boxes = () => markedAreas(window, () => 0)?.boxes;
const byId = (id: string) => document.getElementById(id)!;
/** The box that covers `x y w h`: 2 px past it on every side. */
const over = (x: number, y: number, w: number, h: number) => ({ x: x - 2, y: y - 2, w: w + 4, h: h + 4 });

describe("markedAreas", () => {
  it("gives the viewport and no box for a page that marks nothing", () => {
    document.body.innerHTML = `<p data-at="1 2 3 4">x</p>`;
    expect(markedAreas(window, () => 0)).toEqual({ w: innerWidth, h: innerHeight, boxes: [] });
  });

  it("covers a marked element, and what it draws outside its own box", () => {
    document.body.innerHTML = `<div data-clax-redact data-at="10 10 100 20" data-text="10 10 300 20">long text<b data-at="50 200 40 10">out</b><i data-at="12 12 5 5">in</i></div>`;
    expect(boxes()).toEqual([over(10, 10, 100, 20), over(10, 10, 300, 20), over(50, 200, 40, 10)]);
  });

  it("covers what a marked element with no box of its own draws", () => {
    document.body.innerHTML = `<div data-clax-redact style="display: contents"><b data-at="50 60 40 10">x</b></div>`;
    expect(boxes()).toEqual([over(50, 60, 40, 10)]);
  });

  it("rounds a box outwards and leaves out what is not in view", () => {
    document.body.innerHTML = `<p data-clax-redact data-at="10.6 10.6 9.6 9.6">x</p><p data-clax-redact data-at="10 5000 9 9">y</p><p data-clax-redact style="display: none" data-at="70 70 9 9">z</p>`;
    expect(boxes()).toEqual([{ x: 8, y: 8, w: 15, h: 15 }]);
  });

  it("covers a mark inside shadow roots, open and closed", () => {
    document.body.innerHTML = `<x-open id="o"></x-open><x-closed id="c"></x-closed>`;
    byId("o").attachShadow({ mode: "open" }).innerHTML = `<p data-clax-redact data-at="10 10 9 9">x</p>`;
    const root = byId("c").attachShadow({ mode: "closed" });
    root.innerHTML = `<p data-clax-redact data-at="50 50 9 9">y</p>`;
    closed.set(byId("c"), root);
    expect(boxes()).toEqual([over(10, 10, 9, 9), over(50, 50, 9, 9)]);
  });

  it("covers what a marked slot draws, which is in the page's own tree", () => {
    document.body.innerHTML = `<x-card id="o"><b data-at="50 60 40 10">x</b></x-card>`;
    byId("o").attachShadow({ mode: "open" }).innerHTML = `<div data-clax-redact data-at="10 10 9 9"><slot></slot></div>`;
    expect(boxes()).toEqual([over(10, 10, 9, 9), over(50, 60, 40, 10)]);
  });

  it("covers a frame whole when it holds a mark or cannot be read, and not when it is clear or hidden", () => {
    document.body.innerHTML = `<iframe id="clear" data-at="0 0 50 50"></iframe><iframe id="marks" data-at="100 100 50 50"></iframe>
      <iframe id="other" data-at="200 200 50 50"></iframe><iframe id="hidden" style="visibility: hidden" data-at="300 300 50 50"></iframe>`;
    (byId("clear") as HTMLIFrameElement).contentDocument!.body.innerHTML = "<p>x</p>";
    (byId("marks") as HTMLIFrameElement).contentDocument!.body.innerHTML = "<p data-clax-redact>x</p>";
    for (const id of ["other", "hidden"]) Object.defineProperty(byId(id), "contentDocument", { value: null });
    expect(boxes()).toEqual([over(100, 100, 50, 50), over(200, 200, 50, 50)]);
  });

  it("is not sure of text drawn away from its box", () => {
    document.body.innerHTML = `<div id="card"><x-card id="o"></x-card></div>`;
    byId("o").attachShadow({ mode: "open" }).innerHTML = `<p id="m" data-clax-redact data-at="10 10 9 9">x</p>`;
    const sure = [over(10, 10, 9, 9)];
    for (const [key, style, want] of [
      ["card", { filter: "drop-shadow(rgb(0, 0, 0) 0px 1px 2px)" }, sure],
      ["card", { filter: "drop-shadow(rgb(0, 0, 0) 400px 0px 0px)" }, undefined],
      ["card", { filter: `url("#moved")` }, undefined],
      ["m", { textShadow: "rgb(0, 0, 0) 1px 1px 2px" }, sure],
      ["m", { textShadow: "rgb(0, 0, 0) 400px 0px 0px" }, undefined],
      ["m", { filter: "drop-shadow(rgb(0, 0, 0) 400px 0px 0px)" }, undefined],
      ["m::before", { content: `"name"` }, sure],
      ["m::before", { content: `"name"`, position: "absolute" }, undefined],
      ["m::after", { content: `"name"`, transform: "matrix(1, 0, 0, 1, 400, 0)" }, undefined],
      ["m::after", { content: `"name"`, translate: "400px" }, undefined],
      ["m::after", { content: `"name"`, rotate: "90deg" }, undefined],
      ["m::after", { content: `"name"`, scale: "3" }, undefined],
      ["m::before", { content: `"name"`, marginLeft: "4px" }, sure],
      ["m::before", { content: `"name"`, marginLeft: "-400px" }, undefined],
      ["m::before", { content: `"name"`, marginTop: "-40px" }, undefined],
      ["m::before", { content: `"name"`, textIndent: "-400px" }, undefined],
    ] as const) {
      styles = { [key]: style };
      expect(boxes(), JSON.stringify([key, style])).toEqual(want);
    }
  });

  it("covers an SVG copy of something marked, and no other copy", () => {
    const copy = `<svg><use href="#s" data-at="50 60 40 10"></use></svg>`;
    const copies = [over(50, 60, 40, 10)];
    for (const [svg, want] of [
      [`<symbol id="s"><path></path></symbol>`, []],
      [`<symbol id="s" data-clax-redact><text>x</text></symbol>`, copies],
      [`<symbol id="s"><text data-clax-redact>x</text></symbol>`, copies],
      [`<g data-clax-redact><symbol id="s"><text>x</text></symbol></g>`, copies],
      [`<symbol id="s"><use href="#t"></use></symbol><symbol id="t"><path></path></symbol>`, []],
      [`<symbol id="s"><use href="#t"></use></symbol><symbol id="t" data-clax-redact><text>x</text></symbol>`, copies],
      [`<use id="s" href="#t"></use><symbol id="t" data-clax-redact><text>x</text></symbol>`, copies],
      [`<symbol id="s"><use href="#s"></use></symbol>`, []],
    ] as const) {
      document.body.innerHTML = `<svg style="display: none">${svg}</svg>${copy}`;
      expect(boxes(), svg).toEqual(want);
    }
    document.body.innerHTML = `<svg><symbol id="s" data-clax-redact></symbol><use xlink:href="#s" data-at="50 60 40 10"></use></svg>`;
    expect(boxes()).toEqual(copies);
  });

  it("is not sure of a mark that SVG draws elsewhere, nor of a copy drawn away from its box", () => {
    const marks = `<text data-clax-redact data-at="10 10 9 9">x</text>`;
    const symbol = `<symbol id="s"><text data-clax-redact>x</text></symbol>`;
    for (const name of ["pattern", "marker", "mask", "clipPath"]) {
      for (const svg of [`<${name}>${marks}</${name}>`, `<${name} data-clax-redact></${name}>`, `<g data-clax-redact><${name}></${name}></g>`, `${symbol}<${name}><use href="#s"></use></${name}>`]) {
        document.body.innerHTML = `<svg>${svg}</svg>`;
        expect(boxes(), svg).toBeUndefined();
      }
      document.body.innerHTML = `<svg><${name}><path></path></${name}>${marks}</svg>`;
      expect(boxes(), name).toEqual([over(10, 10, 9, 9)]);
    }
    document.body.innerHTML = `<svg>${symbol}<filter><feImage href="#s"></feImage></filter></svg>`;
    expect(boxes()).toBeUndefined();
    document.body.innerHTML = `<svg style="display: none">${symbol}</svg><svg><use href="#s" data-at="50 60 40 10"></use></svg>`;
    expect(boxes()).toEqual([over(50, 60, 40, 10)]);
    styles = { s: { textShadow: "rgb(0, 0, 0) 400px 0px 0px" } };
    expect(boxes()).toBeUndefined();
  });

  it("is not sure of a frame it covers that is drawn a second time", () => {
    document.body.innerHTML = `<iframe id="f" data-at="100 100 50 50"></iframe>`;
    Object.defineProperty(byId("f"), "contentDocument", { value: null });
    expect(boxes()).toEqual([over(100, 100, 50, 50)]);
    styles = { f: { filter: "drop-shadow(rgb(0, 0, 0) 400px 0px 0px)" } };
    expect(boxes()).toBeUndefined();
  });

  it("is not sure when there are too many boxes, no time, no layout, or a pinch zoom", () => {
    const many = (n: number) => { document.body.innerHTML = Array.from({ length: n }, (_, i) => `<i data-clax-redact data-at="${(i % 100) * 10} ${Math.floor(i / 100) * 10} 1 1"></i>`).join(""); };
    many(MAX_AREAS);
    expect(boxes()).toHaveLength(MAX_AREAS);
    many(MAX_AREAS + 1);
    expect(boxes()).toBeUndefined();

    many(100);
    let t = 0;
    expect(markedAreas(window, () => (t += MEASURE_MS + 1))).toBeNull();

    document.body.innerHTML = `<p data-clax-redact data-at="10 10 9 9">x</p>`;
    vi.stubGlobal("visualViewport", { scale: 2 });
    expect(boxes()).toBeUndefined();
    vi.stubGlobal("visualViewport", { scale: 1 });
    expect(boxes()).toHaveLength(1);
    range.getBoundingClientRect = () => { throw new Error("no layout"); };
    expect(boxes()).toBeUndefined();
  });
});

describe("pageTitle", () => {
  it("is empty when the title, or the head it is in, is marked", () => {
    const page = (html: string) => pageTitle(new DOMParser().parseFromString(html, "text/html"));
    expect(page("<title>T</title>")).toBe("T");
    expect(page("<title data-clax-redact>T</title>")).toBe("");
    expect(page("<head data-clax-redact><title>T</title></head>")).toBe("");
    expect(page("<p>x</p>")).toBe("");
  });
});
