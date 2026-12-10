import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { dispatchTrusted } from "../../../bridge/test/trusted";
import { settle } from "../people/fixtures";
import { flush, mount } from "../test/svelte";
import { agentWords, bytesText, deleteKeptWords, keptLines, leftOutWords, resultText, tierWords } from "./agent-run";
import { agentBotRun, agentRun, keptState, run } from "./fixtures";
import { forget } from "./me";
import RunPanel from "./RunPanel.svelte";
import { botView } from "./send.svelte";

const AID = "7q3k9mzx2b4t";
const RLO = "‮";
const click = (el: Element) => flush(() => { dispatchTrusted(el, new MouseEvent("click", { bubbles: true, cancelable: true, detail: 1 })); });
const button = (root: Element, text: string) => [...root.querySelectorAll("button")].find(b => b.textContent?.trim() === text)!;

/** A run's event stream the test writes to, one SSE event at a time. */
function sse() {
  let ctl!: ReadableStreamDefaultController<Uint8Array>;
  const body = new ReadableStream<Uint8Array>({ start(c) { ctl = c; } });
  const enc = new TextEncoder();
  return { body, send: (event: string, data: unknown) => ctl.enqueue(enc.encode(`event: ${event}\ndata: ${JSON.stringify(data)}\n\n`)) };
}

type Call = { url: string; method: string };
function daemon(routes: Record<string, () => Response>) {
  const calls: Call[] = [];
  vi.stubGlobal("fetch", vi.fn(async (url: string, init?: RequestInit) => {
    const method = init?.method ?? "GET";
    calls.push({ url, method });
    const r = routes[`${method} ${url}`];
    return r ? r() : new Response(JSON.stringify({ error: { code: "not_found", message: "not found" } }), { status: 404 });
  }));
  return calls;
}
const json = (v: unknown, status = 200) => () => new Response(JSON.stringify(v), { status });
const refused = (status: number, code: string, message: string) => json({ error: { code, message } }, status);

async function open(id: string, mine = true) {
  const m = mount(RunPanel, { aid: AID, runs: [], mine: () => mine });
  botView.open(id);
  flush();
  await settle();
  return { m, panel: document.querySelector<HTMLElement>("#bot-run-panel")! };
}

beforeEach(() => { forget(); botView.run = null; botView.started = []; botView.me = null; });
afterEach(() => { vi.unstubAllGlobals(); document.body.replaceChildren(); });

describe("the words of an agent's run", () => {
  it("names the agent of a pack, and a variant with its version", () => {
    expect(agentWords({ agent: "board/groomer" })).toBe("The agent “groomer” of the pack “board”");
    expect(agentWords({ agent: "clax:agents/triage-mine", variant: { path: "clax:agents/triage-mine", version: 4, sha256: "sha256:00" } })).toBe("The variant “triage-mine”, version 4");
    expect(agentWords({ agent: "clax:agents/triage-mine" })).toBe("The variant “triage-mine”");
    expect(agentWords({ agent: null })).toBe("Clax cannot say which agent this run is of.");
  });

  it("shows a name's reordering characters by their code points", () => {
    expect(agentWords({ agent: `board/gro${RLO}omer` })).toBe("The agent “gro⟨U+202E⟩omer” of the pack “board”");
    expect(leftOutWords({ name: `no​tes`, why: "tests_failed" })).toBe("“no⟨U+200B⟩tes”: its tests fail on this build of Clax");
  });

  it("says the tier with the model, and the model alone without one", () => {
    expect(tierWords("quick", "claude-haiku-5-5")).toBe("Quick tier · claude-haiku-5-5");
    expect(tierWords(null, "claude-haiku-5-5")).toBe("claude-haiku-5-5");
    expect(tierWords("huge" as never, "m")).toBe("m");
  });

  it("says why a pack was left out, and never a code it has no words for", () => {
    expect(leftOutWords({ name: "notes", why: "tests_failed" })).toBe("“notes”: its tests fail on this build of Clax");
    expect(leftOutWords({ name: "notes", why: "tests_inconclusive" })).toBe("“notes”: its tests have not passed on this build of Clax yet");
    expect(leftOutWords({ name: "notes", why: "some_new_code" })).toBe("“notes”: left out");
  });

  it("shows a result as text: a string as it is, anything else as JSON", () => {
    expect(resultText("Moved 3 cards.")).toBe("Moved 3 cards.");
    expect(resultText({ moved: 3 })).toBe('{\n  "moved": 3\n}');
    expect(resultText(`[click](javascript:alert(1)) ${RLO}`)).toBe("[click](javascript:alert(1)) ⟨U+202E⟩");
  });

  it("names the parts a step began with, read and committed, by version", () => {
    expect(keptLines({ name: "queue", began: [{ part: "items", version: 3 }, { part: "cursor", version: 7 }], read: [{ part: "items", version: 3 }], committed: [] }))
      .toEqual(["Began with: “items” v3, “cursor” v7", "Read: “items” v3", "Committed: none"]);
  });

  it("says sizes short, and what deleting a state does to its runs", () => {
    expect([bytesText(1), bytesText(812), bytesText(1536), bytesText(2 * 1024 * 1024)]).toEqual(["1 byte", "812 bytes", "1.5 KiB", "2 MiB"]);
    expect(deleteKeptWords("queue", 1)).toBe("Delete the state “queue” and its 1 part? Runs started on it are not stopped: they will find its parts gone, and a change they commit to a part they read before is refused. This cannot be undone.");
  });
});

describe("an agent's run in the run panel", () => {
  it("says which agent ran, its kind, tier, the packs it was bound to at their hashes and those left out, with Stop for its person", async () => {
    const stream = sse();
    const calls = daemon({
      "GET /api/bot/runs/r5": json(agentBotRun()),
      "GET /api/bot/runs/r5/events": () => new Response(stream.body, { headers: { "content-type": "text/event-stream" } }),
      [`GET /api/artifacts/${AID}/agent-runs/r5`]: json({ run: agentRun() }),
      "POST /api/bot/runs/r5/cancel": json({ run: { ...agentBotRun(), status: "stopping" } }),
    });
    const { m, panel } = await open("r5");
    expect(panel.querySelector(".what")!.textContent).toBe("An agent's run · claude-haiku-5-5 · for Sam");
    const facts = panel.querySelector(".arun")!;
    expect(facts.querySelector("[data-agent]")!.textContent).toBe("The agent “groomer” of the pack “board”");
    expect(facts.querySelector("[data-model]")!.textContent).toBe("Quick tier · claude-haiku-5-5");
    expect(facts.textContent).toContain("board.groom");
    // The hash short, in full on demand.
    const hash = facts.querySelector<HTMLDetailsElement>('[data-pack="board"] details')!;
    expect(hash.open).toBe(false);
    expect(hash.querySelector("summary")!.textContent).toBe("sha256:9f2c4e1a7b3d");
    expect(hash.querySelector("summary")!.getAttribute("aria-label")).toBe("Hash sha256:9f2c4e1a7b3d: show it in full");
    expect(hash.querySelector(".full")!.textContent).toBe("sha256:9f2c4e1a7b3d5f60817263544a5b6c7d8e9f00112233445566778899aabbccdd");
    expect(facts.querySelector('[data-left-out="notes"]')!.textContent).toBe("“notes”: its tests fail on this build of Clax");
    expect(facts.querySelector('pre[aria-label="Result"]')).toBeNull();
    click(button(panel, "Stop"));
    await settle();
    expect(calls.filter(c => c.method === "POST").map(c => c.url)).toEqual(["/api/bot/runs/r5/cancel"]);
    m.unmount();
  });

  it("names a variant with its version and the hash of the copy it ran", async () => {
    daemon({
      "GET /api/bot/runs/r5": json(agentBotRun({ status: "finished" })),
      [`GET /api/artifacts/${AID}/agent-runs/r5`]: json({ run: agentRun({ status: "finished", agent: "clax:agents/triage-mine", variant: { path: "clax:agents/triage-mine", version: 4, sha256: "sha256:aaaabbbbccccddddeeee" }, tier: "default" }) }),
    });
    const { m, panel } = await open("r5");
    expect(panel.querySelector("[data-agent]")!.textContent).toBe("The variant “triage-mine”, version 4");
    expect(panel.querySelector("[data-variant] summary")!.textContent).toBe("sha256:aaaabbbbcccc");
    expect(panel.querySelector("[data-model]")!.textContent).toBe("Default tier · claude-haiku-5-5");
    m.unmount();
  });

  it("reads the run again when it ends, and shows its result as text, never markup", async () => {
    const stream = sse();
    let view = agentRun();
    const calls = daemon({
      "GET /api/bot/runs/r5": json(agentBotRun()),
      "GET /api/bot/runs/r5/events": () => new Response(stream.body, { headers: { "content-type": "text/event-stream" } }),
      [`GET /api/artifacts/${AID}/agent-runs/r5`]: () => new Response(JSON.stringify({ run: view })),
    });
    const { m, panel } = await open("r5");
    const hostile = { note: `<img src=x onerror=alert(1)> [link](https://evil.example) ${RLO}cba` };
    view = agentRun({ status: "finished", result: hostile });
    stream.send("run_end", { run: { status: "finished" } });
    await settle();
    expect(calls.filter(c => c.url === `/api/artifacts/${AID}/agent-runs/r5`)).toHaveLength(2);
    const pre = panel.querySelector('pre[aria-label="Result"]')!;
    expect(pre.textContent).toBe('{\n  "note": "<img src=x onerror=alert(1)> [link](https://evil.example) ⟨U+202E⟩cba"\n}');
    expect(pre.children).toHaveLength(0);
    expect(panel.querySelector(".arun img, .arun a")).toBeNull();
    expect(panel.querySelector(".stop")).toBeNull();
    m.unmount();
  });

  it("shows hostile names as text, their hiding characters by code point", async () => {
    daemon({
      "GET /api/bot/runs/r5": json(agentBotRun({ status: "finished" })),
      [`GET /api/artifacts/${AID}/agent-runs/r5`]: json({ run: agentRun({ status: "finished", agent: `bo<b>ard/gr${RLO}oomer`, kind: `bo⁦ard.groom`, packs: [{ name: `<i>x</i>${RLO}`, hash: "sha256:01" }], packs_left_out: [] }) }),
    });
    const { m, panel } = await open("r5");
    const facts = panel.querySelector(".arun")!;
    expect(facts.querySelector("[data-agent]")!.textContent).toBe("The agent “gr⟨U+202E⟩oomer” of the pack “bo<b>ard”");
    expect(facts.textContent).toContain("bo⟨U+2066⟩ard.groom");
    expect(facts.textContent).toContain("“<i>x</i>⟨U+202E⟩” at");
    expect(facts.querySelector("b, i")).toBeNull();
    expect(facts.querySelector("[data-left-out]")).toBeNull();
    m.unmount();
  });

  it("shows another person's run without Stop, and says no more than the view gives", async () => {
    const { steps: _s, ...summary } = agentBotRun({ status: "running" });
    daemon({
      "GET /api/bot/runs/r5": json(agentBotRun()),
      // As the daemon answers today: the agent, the kind and the result.
      [`GET /api/artifacts/${AID}/agent-runs/r5`]: json({ run: { ...summary, agent: "board/groomer", kind: "board.groom", result: null } }),
    });
    const { m, panel } = await open("r5", false);
    expect(panel.querySelector(".stop")).toBeNull();
    expect(panel.textContent).toContain("Sam's run: you can follow it, and only they can stop it.");
    const facts = panel.querySelector(".arun")!;
    expect([...facts.querySelectorAll("dt")].map(d => d.textContent)).toEqual(["Agent", "Kind", "Model"]);
    expect(facts.querySelector("[data-model]")!.textContent).toBe("claude-haiku-5-5");
    m.unmount();
  });

  it("says a refusal of the agent's run plainly, once", async () => {
    const calls = daemon({
      "GET /api/bot/runs/r5": json(agentBotRun({ status: "finished" })),
      [`GET /api/artifacts/${AID}/agent-runs/r5`]: refused(403, "not_permitted", "you may not read this clax's agents' runs"),
    });
    const { m, panel } = await open("r5");
    expect(panel.querySelector('.arun [role="alert"]')!.textContent).toBe("You may not read this clax's agents' runs.");
    await settle();
    expect(calls.filter(c => c.url.includes("/agent-runs/"))).toHaveLength(1);
    m.unmount();
  });

  it("says it cannot name the agent of a run the agents' route does not know", async () => {
    daemon({ "GET /api/bot/runs/r5": json(agentBotRun({ status: "finished" })) });
    const { m, panel } = await open("r5");
    expect(panel.querySelector(".arun")!.textContent!.trim()).toBe("Clax cannot say which agent this run is of.");
    m.unmount();
  });

  it("never asks the agents' route about a thread run", async () => {
    const calls = daemon({ "GET /api/bot/runs/r1": json(run({ status: "finished" })) });
    const { m, panel } = await open("r1");
    expect(panel.querySelector(".arun")).toBeNull();
    expect(calls.some(c => c.url.includes("/agent-runs/"))).toBe(false);
    m.unmount();
  });
});

describe("a run on a long-lived state", () => {
  const kept = { name: "queue", began: [{ part: "items", version: 40 }], read: [{ part: "items", version: 40 }], committed: [{ part: "items", version: 41 }] };

  it("names the state, and each script step's parts by version", async () => {
    daemon({ "GET /api/bot/runs/r1": json(run({ status: "finished", steps: [
      { n: 1, kind: "script", status: "done", started_at: "x", credits_milli: 0, title: "Take the next item", calls: [], kept },
      { n: 2, kind: "script", status: "done", started_at: "x", credits_milli: 0, title: "Look", calls: [] },
    ] })) });
    const { m, panel } = await open("r1");
    expect(panel.querySelector("[data-state]")!.textContent).toBe("On the long-lived state “queue”");
    const lists = panel.querySelectorAll(".kept-step");
    expect(lists).toHaveLength(1);
    expect(lists[0].getAttribute("aria-label")).toBe("Long-lived state “queue”");
    expect([...lists[0].querySelectorAll("li")].map(l => l.textContent)).toEqual(["Began with: “items” v40", "Read: “items” v40", "Committed: “items” v41"]);
    m.unmount();
  });

  it("shows an agent's run's state among its facts", async () => {
    daemon({
      "GET /api/bot/runs/r5": json(agentBotRun({ status: "finished", steps: [{ n: 1, kind: "script", status: "done", started_at: "x", credits_milli: 0, title: "Take", calls: [], kept: { ...kept, name: `q${RLO}` } }] })),
      [`GET /api/artifacts/${AID}/agent-runs/r5`]: json({ run: agentRun({ status: "finished", kept: null }) }),
    });
    const { m, panel } = await open("r5");
    expect(panel.querySelector(".arun [data-state]")!.textContent).toBe("“q⟨U+202E⟩”");
    expect(panel.querySelector("p[data-state]")).toBeNull();
    m.unmount();
  });
});

describe("the clax's long-lived states", () => {
  const base = () => ({ "GET /api/bot/runs/r1": json(run({ status: "finished" })) });

  it("lists each state with its parts by name, version and size, and deletes one once confirmed", async () => {
    const calls = daemon({
      ...base(),
      [`GET /api/artifacts/${AID}/kept`]: json({ states: [keptState(), keptState({ name: "thread/t1", bytes: 10, parts: [{ part: "seen", version: 3, bytes: 10, updated_at: "2026-12-01T08:00:00Z" }] })] }),
      [`DELETE /api/artifacts/${AID}/kept/thread/t1`]: json({ name: "thread/t1", parts: 1 }),
    });
    const { m, panel } = await open("r1");
    const kept = panel.querySelector(".kept")!;
    expect(kept.querySelector("h3")!.textContent).toBe("Long-lived state");
    const q = kept.querySelector('[data-kept="queue"]')!;
    expect(q.querySelector("strong")!.textContent).toBe("“queue”");
    expect(q.querySelector("summary")!.textContent).toContain("2 parts · 2.5 KiB");
    expect([...q.querySelectorAll(".parts li")].map(l => l.textContent)).toEqual(["itemsv41 · 2 KiB", "cursorv7 · 512 bytes"]);
    const t = kept.querySelector('[data-kept="thread/t1"]')!;
    const del = t.querySelector<HTMLButtonElement>("button.del")!;
    click(del);
    const confirm = t.querySelector('.confirm[role="group"]')!;
    expect(confirm.textContent).toContain("Delete the state “thread/t1” and its 1 part? Runs started on it are not stopped: they will find its parts gone");
    expect(document.activeElement).toBe(button(confirm, "Cancel"));
    expect(del.getAttribute("aria-expanded")).toBe("true");
    expect(calls.some(c => c.method === "DELETE")).toBe(false);
    click(button(confirm, "Delete"));
    await settle();
    expect(calls.filter(c => c.method === "DELETE").map(c => c.url)).toEqual([`/api/artifacts/${AID}/kept/thread/t1`]);
    expect(kept.querySelector('[data-kept="thread/t1"]')).toBeNull();
    expect(kept.querySelector('[data-kept="queue"]')).not.toBeNull();
    expect(kept.querySelector('[aria-live="polite"]')!.textContent).toBe("Deleted the state “thread/t1”.");
    expect(document.activeElement).toBe(kept.querySelector("h3"));
    m.unmount();
  });

  it("cancels on Escape, keeping the panel open and the focus on Delete…", async () => {
    const calls = daemon({ ...base(), [`GET /api/artifacts/${AID}/kept`]: json({ states: [keptState()] }) });
    const { m, panel } = await open("r1");
    const del = panel.querySelector<HTMLButtonElement>('[data-kept="queue"] button.del')!;
    click(del);
    flush(() => document.activeElement!.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true })));
    expect(panel.querySelector(".confirm")).toBeNull();
    expect(document.querySelector("#bot-run-panel")).not.toBeNull();
    expect(document.activeElement).toBe(del);
    expect(calls.some(c => c.method === "DELETE")).toBe(false);
    m.unmount();
  });

  it("says a refused delete plainly, keeps the state and does not try again", async () => {
    const calls = daemon({
      ...base(),
      [`GET /api/artifacts/${AID}/kept`]: json({ states: [keptState()] }),
      [`DELETE /api/artifacts/${AID}/kept/queue`]: refused(403, "forbidden", "the person this run acts for may not use this clax's long-lived state: that takes clax-db write at level admin"),
    });
    const { m, panel } = await open("r1");
    click(panel.querySelector('[data-kept="queue"] button.del')!);
    click(button(panel.querySelector(".confirm")!, "Delete"));
    await settle();
    expect(panel.querySelector('.kept [role="alert"]')!.textContent).toBe("The person this run acts for may not use this clax's long-lived state: that takes clax-db write at level admin.");
    expect(panel.querySelector('[data-kept="queue"]')).not.toBeNull();
    expect(panel.querySelector(".confirm")).toBeNull();
    expect(calls.filter(c => c.method === "DELETE")).toHaveLength(1);
    m.unmount();
  });

  it("shows no list and no control to whoever the route refuses", async () => {
    for (const r of [refused(403, "forbidden", "that takes clax-db write at level admin"), refused(404, "not_found", "not found"), refused(401, "unauthorized", "sign in")]) {
      daemon({ ...base(), [`GET /api/artifacts/${AID}/kept`]: r });
      const { m, panel } = await open("r1");
      expect(panel.querySelector(".kept")).toBeNull();
      expect(panel.textContent).not.toContain("Delete");
      m.unmount();
      document.body.replaceChildren();
      botView.run = null;
    }
  });

  it("says any other failure of the list as it is", async () => {
    daemon({ ...base(), [`GET /api/artifacts/${AID}/kept`]: refused(500, "internal", "the artifact's store could not be read") });
    const { m, panel } = await open("r1");
    expect(panel.querySelector('.kept [role="alert"]')!.textContent).toBe("The artifact's store could not be read.");
    m.unmount();
  });

  it("shows nothing when the clax keeps none, and shows hostile names as text", async () => {
    daemon({ ...base(), [`GET /api/artifacts/${AID}/kept`]: json({ states: [] }) });
    let { m, panel } = await open("r1");
    expect(panel.querySelector(".kept")).toBeNull();
    m.unmount();
    document.body.replaceChildren();
    botView.run = null;
    daemon({ ...base(), [`GET /api/artifacts/${AID}/kept`]: json({ states: [keptState({ name: `<b>q</b>${RLO}`, parts: [{ part: `it​ems`, version: 1, bytes: 2, updated_at: "x" }] })] }) });
    ({ m, panel } = await open("r1"));
    const kept = panel.querySelector(".kept")!;
    expect(kept.querySelector("strong")!.textContent).toBe("“<b>q</b>⟨U+202E⟩”");
    expect(kept.querySelector(".parts code")!.textContent).toBe("it⟨U+200B⟩ems");
    expect(kept.querySelector("strong b")).toBeNull();
    m.unmount();
  });
});
