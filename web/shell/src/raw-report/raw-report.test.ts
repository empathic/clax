// The report page of a Clax page opened at its own address: what it takes
// from the address, where the queue comes from, what is shown and sent, and
// that nothing is minted before Send (fetch stubbed).
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, describe, expect, it, vi } from "vitest";
import RawReport from "./RawReport.svelte";
import { pageUrl, queueOf, seenOf } from "./model";

const AID = "dwk4qx5764r0";
const QID = "01MAD02N2G05WXPMPKSY280S36";
const O = location.origin;
const tag = (attrs: string, src = "/_clax/overlay.js") => `<!doctype html><h1>Hi</h1><script src="${src}" ${attrs}></script>`;
const PAGE = tag(`data-container="${QID}" data-auth="clax:page"`);

describe("seenOf", () => {
  it("reads the artifact, version and file", () => {
    expect(seenOf(`/report/${AID}`, "?v=6")).toEqual({ id: AID, version: 6, file: "index.html" });
    expect(seenOf(`/report/${AID}`, "?v=6&file=a%20b%2Ftwo.html")).toEqual({ id: AID, version: 6, file: "a b/two.html" });
  });
  it.each([
    [`/report/${AID}`, ""], [`/report/${AID}`, "?v=0"], [`/report/${AID}`, "?v=1/../2"], ["/report/..%2Fqueues", "?v=1"], [`/report/${AID}/x`, "?v=1"],
    [`/report/${AID}`, "?v=1&file=../../../../queues"], [`/report/${AID}`, "?v=1&file=a//b"], [`/report/${AID}`, "?v=1&file=a%5Cb"], [`/report/${AID}`, "?v=1&file=/a"], [`/report/${AID}`, "?v=1&file=a%00"],
  ])("refuses %s%s", (path, search) => expect(seenOf(path, search)).toBeNull());
  it("escapes a file, so an escaped dot segment stays a name", () => {
    expect(pageUrl(O, { id: AID, version: 6, file: "%2e%2e/a?b#c" })).toBe(`${O}/_clax/frame/${AID}/_clax/v/6/%252e%252e/a%3Fb%23c`);
    expect(pageUrl(O, { id: AID, version: 6, file: "index.html" })).toBe(`${O}/_clax/frame/${AID}/_clax/v/6/`);
  });
});

describe("queueOf", () => {
  it("is the stored tag's queue: data-queue over data-container", () => {
    expect(queueOf(PAGE, O)).toBe(QID);
    expect(queueOf(tag(`data-container="c" data-queue="${QID}" data-auth="clax:page"`, `${O}/_clax/overlay.js`), O)).toBe(QID);
  });
  it("is none for another instance's tag, a site's own token route, an odd ID, or no tag", () => {
    expect(queueOf(tag(`data-container="${QID}" data-auth="clax:page"`, "https://other.example/_clax/overlay.js"), O)).toBeNull();
    expect(queueOf(tag(`data-container="${QID}" data-auth="/token"`), O)).toBeNull();
    expect(queueOf(tag(`data-container="../x" data-auth="clax:page"`), O)).toBeNull();
    expect(queueOf("<p>none</p>", O)).toBeNull();
  });
});

const json = (b: unknown, status = 200) => new Response(JSON.stringify(b), { status, headers: { "content-type": "application/json" } });
const MINT = `/api/queues/${QID}/page-reporter-token`;
function serve(over: Record<string, () => Response> = {}) {
  const calls: { path: string; init?: RequestInit }[] = [];
  vi.stubGlobal("fetch", vi.fn(async (u: string, init?: RequestInit) => {
    const path = u.replace(O, "");
    calls.push({ path, init });
    const answers: Record<string, () => Response> = {
      [`/api/artifacts/${AID}`]: () => json({ artifact: { title: "Plan <b>x</b>" } }),
      [`/api/artifacts/${AID}/versions/6/files/index.html`]: () => new Response(PAGE),
      "/api/queues": () => json({ queues: [{ id: QID, name: "Clax pages" }] }),
      "/api/viewers/me": () => json({ viewer: { display_name: "Sam" } }),
      [MINT]: () => json({ token: "t", expires_at: new Date(Date.now() + 6e5).toISOString() }),
      [`/api/queues/${QID}/reporter/reports`]: () => json({ report: { id: "r1" } }, 201),
      ...over,
    };
    return answers[path]?.() ?? json({ error: { code: "not_found", message: "Not found." } }, 404);
  }));
  return calls;
}
const open = (search = "?v=6") => { history.replaceState(null, "", `/report/${AID}${search}`); render(RawReport); };
const type = async (words: string) => { const box = await screen.findByRole("textbox", { name: "Report" }); await fireEvent.input(box, { target: { value: words } }); return box as HTMLTextAreaElement; };
afterEach(() => { cleanup(); vi.unstubAllGlobals(); history.replaceState(null, "", "/"); });

describe("the report page", () => {
  it("focuses the box, says what will be sent, and mints and files only on Send", async () => {
    const calls = serve();
    open();
    const box = await screen.findByRole("textbox", { name: "Report" });
    await waitFor(() => expect(document.activeElement).toBe(box));
    expect(box).toHaveProperty("value", "");
    expect(document.getElementById(box.getAttribute("aria-describedby")!)!.textContent).toBe("About “Plan <b>x</b>”, version 6. It goes to the queue Clax pages.");
    const sendIt = screen.getByRole("button", { name: "Send report" }) as HTMLButtonElement;
    expect(sendIt.disabled).toBe(true);
    await type("  The table is cut off.  ");
    expect([...document.querySelectorAll("dd")].map(d => d.textContent)).toEqual([
      "The table is cut off.", `Plan <b>x</b>, ID ${AID}, version 6, file index.html`, `${O}/_clax/frame/${AID}/_clax/v/6/`, "Clax pages", "Sam, with the name and GitHub login Clax has for you",
    ]);
    expect(calls.every(c => !c.init?.method)).toBe(true);
    await fireEvent.click(sendIt);
    const h = await screen.findByRole("heading", { name: "Report sent to Clax pages" });
    await waitFor(() => expect(document.activeElement).toBe(h));
    expect(screen.getByRole("link", { name: "Open the report" }).getAttribute("href")).toBe(`/queues/${QID}/r1`);
    const [mint, filed, ...more] = calls.filter(c => c.init?.method === "POST");
    expect([mint.path, filed.path, more.length]).toEqual([MINT, `/api/queues/${QID}/reporter/reports`, 0]);
    const sent = new TextDecoder().decode(filed.init!.body as Uint8Array);
    for (const [name, value] of [["url", `${O}/_clax/frame/${AID}/_clax/v/6/`], ["title", "Plan <b>x</b>"], ["body", "The table is cut off."], ["revision", "6"], ["metadata", `{"artifact":"${AID}","version":6,"file":"index.html"}`]]) {
      expect(sent).toContain(`name="${name}"`);
      expect(sent).toContain(`\r\n\r\n${value}\r\n`);
    }
  });
  it("links the report only for one of the queue's own people", async () => {
    serve({ "/api/queues": () => json({ queues: [] }) });
    open();
    await type("Words");
    await fireEvent.click(screen.getByRole("button", { name: "Send report" }));
    await screen.findByRole("heading", { name: `Report sent to ${QID}` });
    expect(screen.queryByRole("link")).toBeNull();
  });
  it("keeps the words and says why when the queue refuses Clax's origin", async () => {
    serve({ [MINT]: () => json({ error: { code: "wrong_origin", message: "no" } }, 403) });
    open();
    const box = await type("Kept");
    await fireEvent.click(screen.getByRole("button", { name: "Send report" }));
    await waitFor(() => expect(screen.getByRole("status").textContent).toBe("Not sent: This page may not report into this queue. Your words are still here."));
    expect(box.value).toBe("Kept");
  });
  it.each([
    ["an address that names nothing", "?v=x", {}, "names no Clax page"],
    ["a page with no tag", "?v=6", { [`/api/artifacts/${AID}/versions/6/files/index.html`]: () => new Response("<p>x") }, "names no queue"],
    ["no session", "?v=6", { [`/api/artifacts/${AID}`]: () => json({}, 401) }, "not signed in"],
    ["a version Clax lacks", "?v=7", {}, "could not read version 7"],
  ])("offers no form for %s", async (_n, search, over, words) => {
    serve(over);
    open(search);
    expect((await screen.findByRole("alert")).textContent).toContain(words);
    expect(screen.queryByRole("textbox")).toBeNull();
  });
});
