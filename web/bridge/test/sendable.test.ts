import { afterEach, describe, expect, it } from "vitest";
import { buildElementAnchor, buildRangeAnchor, fingerprint, htmlHash, resolveAnchor } from "../src/anchor";
import { buildAreaAnchor } from "../src/area";
import { describeElement } from "../src/describe";
import type { Anchor } from "../src/protocol";

const at = (sel: string) => document.querySelector(sel)!;
/** The anchor of a pick of `#t` in `html`. */
const pick = (html: string): Anchor => {
  document.body.innerHTML = html;
  return buildElementAnchor(document, at("#t"));
};
/** The anchor of a selection from the start of `from` to the end of `to`. */
const select = (from: Node, to: Node): Anchor => {
  const r = document.createRange();
  r.setStart(from, 0);
  r.setEnd(to, to.childNodes.length || (to as Text).length);
  return buildRangeAnchor(document, r)!;
};
/** All that goes with a comment on `a`, as it is sent. */
const sent = (a: Anchor) => JSON.stringify(a);

afterEach(() => { document.body.innerHTML = ""; });

describe("a comment's text", () => {
  it.each([
    ["redacted", `<i data-clax-redact>SECRET</i>`],
    ["in a redaction", `<i data-clax-redact><b>SECRET</b></i>`],
    ["ignored", `<i data-clax-ignore>SECRET</i>`],
    ["not displayed", `<i style="display: none">SECRET</i>`],
    ["in what is not displayed", `<i style="display: none"><b style="display: block">SECRET</b></i>`],
    ["hidden", `<i style="visibility: hidden">SECRET</i>`],
    ["collapsed", `<i style="visibility: collapse">SECRET</i>`],
    ["see-through", `<i style="opacity: 0"><b style="opacity: 1">SECRET</b></i>`],
    ["in a closed <details>", `<details><summary>More</summary><b>SECRET</b></details>`],
    ["straight in a closed <details>", `<details><summary>More</summary>SECRET</details>`],
    ["typed in the page", `<i contenteditable>SECRET</i>`],
    ["typed in a field", `<textarea>SECRET</textarea>`],
    ["choices of a field", `<select><option>SECRET</option></select>`],
    ["a canvas's stand-in", `<canvas>SECRET</canvas>`],
  ])("leaves out text that is %s: in the pick, beside it, in a selection and in an area", (_what, hidden) => {
    expect(sent(pick(`<div id="t">${hidden}</div>`))).not.toContain("SECRET");
    expect(sent(pick(`<div id="t">Open ${hidden} text</div>`))).not.toContain("SECRET");
    expect(sent(pick(`<div>${hidden}<p id="t">Open</p>${hidden}</div>`))).not.toContain("SECRET");
    const part = pick(`<div><p id="t">Open</p>${hidden}<p id="u">Shut</p></div>`);
    expect(part.quote).toBe("Open");
    expect(sent(select(at("#t"), at("#u")))).not.toContain("SECRET");
    expect(sent(buildAreaAnchor(document, { left: 0, top: 0, width: 50, height: 50 }, "index.html", at("div")))).not.toContain("SECRET");
    expect(JSON.stringify(describeElement(at("div")))).not.toContain("SECRET");
  });

  it.each([
    ["shown in a hidden element", `<i style="visibility: hidden"><b style="visibility: visible">OPEN</b></i>`],
    ["in an open <details>", `<details open><summary>More</summary><b>OPEN</b></details>`],
    ["the summary of a closed <details>", `<details><summary>OPEN</summary></details>`],
    ["not editable in what is", `<div contenteditable><b contenteditable="false">OPEN</b></div>`],
    ["typed where the page shows it", `<div data-clax-show><p contenteditable>OPEN</p></div>`],
  ])("keeps text that is %s", (_what, html) => {
    expect(pick(`<div id="t">${html}</div>`).quote).toContain("OPEN");
  });

  it("leaves out all of a pick inside a redaction, however deep", () => {
    const a = pick(`<h2>Card</h2><section data-clax-redact aria-label="SECRET"><div><p id="t" title="SECRET">SECRET</p></div></section>`);
    expect(a).toMatchObject({ kind: "element", quote: null, prefix: null, suffix: null, html_hash: null });
    expect(sent(a)).not.toContain("SECRET");
  });

  it("leaves out text slotted into a redaction", () => {
    document.body.innerHTML = `<div id="host"><p id="t">SECRET</p></div><p id="after">Open</p>`;
    at("#host").attachShadow({ mode: "open" }).innerHTML = `<div data-clax-redact><slot></slot></div>`;
    expect(buildElementAnchor(document, at("#t"))).toMatchObject({ quote: null, html_hash: null });
    expect(sent(buildElementAnchor(document, at("#after")))).not.toContain("SECRET");
  });

  it("leaves out text its parent's shadow root gives no slot", () => {
    document.body.innerHTML = `<div id="host"><p id="t">SECRET</p></div>`;
    at("#host").attachShadow({ mode: "open" }).innerHTML = `<p>Something else</p>`;
    expect(sent(buildElementAnchor(document, at("#t")))).not.toContain("SECRET");
  });

  it("stops beside the pick at what it leaves out, and keeps what is nearer", () => {
    expect(pick(`<p>far</p><p data-clax-redact>SECRET</p><p>near</p><p id="t">Open</p><p>next</p><p data-clax-redact>SECRET</p><p>far</p>`))
      .toMatchObject({ quote: "Open", prefix: "near", suffix: "next" });
  });

  it("leaves out the names of an element that holds a redaction", () => {
    const a = pick(`<div id="t" role="group" aria-label="SECRET" title="SECRET">Card <b data-clax-redact>SECRET</b></div>`);
    expect(sent(a)).not.toContain("SECRET");
    expect(a.quote).toBe("Card ");
  });

  it("sends a selection with nothing left as a place without words", () => {
    document.body.innerHTML = `<p id="t" data-clax-redact>SECRET</p>`;
    expect(select(at("#t").firstChild!, at("#t").firstChild!)).toMatchObject({ kind: "range", quote: null, prefix: null, suffix: null, html_hash: null });
  });
});

describe("a comment on or around redacted text", () => {
  const CARD = `<main><h2>Card</h2><p id="t">Card number <b data-clax-redact>4111</b></p></main>`;

  it("carries no hash in or around a redaction", () => {
    expect(pick(CARD).html_hash).toBeNull();
    expect(pick(`<p id="t">Open</p>`).html_hash).toBe(htmlHash(at("#t")));
  });

  it("finds its place by the selector, also once the redacted text changes", () => {
    const a = pick(CARD);
    expect(resolveAnchor(document, a)).toMatchObject({ method: "selector", element: at("#t") });
    at("b").textContent = "5500";
    expect(resolveAnchor(document, a)).toMatchObject({ method: "selector", element: at("#t") });
  });

  it("finds its place by the words left when the selector finds nothing", () => {
    const a = pick(CARD);
    document.body.innerHTML = `<article><div>Card number <b data-clax-redact>4111</b></div></article>`;
    expect(resolveAnchor(document, a)).toMatchObject({ method: "quote" });
  });

  it("is detached when the selector finds nothing and there were no words", () => {
    const a = pick(`<main><p id="t" data-clax-redact>4111</p></main>`);
    document.body.innerHTML = `<article><div data-clax-redact>4111</div></article>`;
    expect(resolveAnchor(document, a)).toBeNull();
  });

  it("made before this still finds its place, by its hash and by its words", () => {
    document.body.innerHTML = CARD;
    const old: Anchor = { ...buildElementAnchor(document, at("#t")), quote: "Card number 4111", html_hash: htmlHash(at("#t")) };
    expect(resolveAnchor(document, old)).toMatchObject({ method: "exact", element: at("#t") });
    document.body.innerHTML = `<article><div>Card number <b data-clax-redact>4111</b></div></article>`;
    expect(resolveAnchor(document, old)).toMatchObject({ method: "quote" });
  });

  it("on an area carries no text of the element, whose place is still found", () => {
    document.body.innerHTML = `<main><section id="s">Card number <b data-clax-redact>4111</b></section></main>`;
    const s = at("#s");
    s.getBoundingClientRect = () => ({ left: 0, top: 0, width: 100, height: 100, right: 100, bottom: 100, x: 0, y: 0, toJSON() {} }) as DOMRect;
    expect(fingerprint(s)).toEqual({ tag: "section", children: 1 });
    const a = buildAreaAnchor(document, { left: 0, top: 0, width: 50, height: 50 }, "index.html", s);
    expect(a.html_hash).toBeNull();
    expect(resolveAnchor(document, a)?.element).toBe(s);
  });
});
