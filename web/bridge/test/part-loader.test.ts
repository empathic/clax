import { describe, expect, it } from "vitest";
import { type Clock, PART_TIMEOUT_MS, RETRY_MS, type Showing, TRY_AGAIN_MS, retrying } from "../src/part-loader";

/** A clock the test moves by hand. */
function manualClock() {
  let t = 0;
  const timers = new Map<number, { at: number; f: () => void }>();
  let seq = 0;
  const clock: Clock = {
    now: () => t,
    setTimeout: (f, ms) => { timers.set(++seq, { at: t + ms, f }); return seq; },
    clearTimeout: id => { timers.delete(id as number); },
  };
  const advance = (ms: number) => {
    t += ms;
    for (const [id, x] of [...timers]) if (x.at <= t && timers.delete(id)) x.f();
  };
  return { clock, advance, timers };
}
/** A page the test hides and shows. */
function page(shown = true) {
  const listeners = new Set<() => void>();
  const showing: Showing = { now: () => shown, onChange: f => { listeners.add(f); return () => { listeners.delete(f); }; } };
  const show = (on: boolean) => { shown = on; for (const f of [...listeners]) f(); };
  return { showing, show, listeners };
}
/** Loads the test settles by hand, in the order they were started. */
function manualLoads() {
  const loads: { n: number; ok: (v: string) => void; fail: (e: unknown) => void }[] = [];
  return { loads, load: (n: number) => new Promise<string>((ok, fail) => { loads.push({ n, ok, fail }); }) };
}
const tick = () => new Promise(r => setTimeout(r, 0));

describe("a part's loader", () => {
  it("loads once on success, and every later need shares that load", async () => {
    const { clock } = manualClock();
    const attempts: number[] = [];
    const next = retrying("comment", async a => { attempts.push(a); return "part"; }, () => {}, clock, page().showing);
    await expect(next()).resolves.toBe("part");
    await expect(next()).resolves.toBe("part");
    await expect(next(true)).resolves.toBe("part");
    expect(attempts).toEqual([0]);
  });

  it("reports each failed attempt, fails at once within the backoff, and tries again after it", async () => {
    const { clock, advance } = manualClock();
    const attempts: number[] = [];
    const fails: unknown[] = [];
    let ok = false;
    const next = retrying("clip", async a => { attempts.push(a); if (!ok) throw new Error(`blocked ${a}`); return "part"; }, e => fails.push(e), clock, page().showing);
    await expect(next()).rejects.toThrow("blocked 0");
    await tick();
    expect(fails).toHaveLength(1);
    // Inside the backoff: the same error, no new attempt, nothing reported.
    advance(RETRY_MS - 1);
    await expect(next()).rejects.toThrow("blocked 0");
    await tick();
    expect(attempts).toEqual([0]);
    expect(fails).toHaveLength(1);
    // After it: a new attempt, numbered, whose failure doubles the backoff.
    advance(1);
    await expect(next()).rejects.toThrow("blocked 1");
    await tick();
    expect(fails).toHaveLength(2);
    advance(RETRY_MS);
    await expect(next()).rejects.toThrow("blocked 1");
    ok = true;
    advance(RETRY_MS);
    await expect(next()).resolves.toBe("part");
    expect(attempts).toEqual([0, 1, 2]);
    expect(fails).toHaveLength(2);
  });

  it("fails an attempt that does not finish in time, and reports it", async () => {
    const { clock, advance, timers } = manualClock();
    const { showing, listeners } = page();
    const fails: unknown[] = [];
    const next = retrying("caps", () => new Promise<string>(() => {}), e => fails.push(e), clock, showing);
    const p = next();
    expect(listeners.size).toBe(1);
    advance(PART_TIMEOUT_MS);
    await expect(p).rejects.toThrow(`the caps part did not load within ${PART_TIMEOUT_MS / 1000} s`);
    await tick();
    expect(fails).toHaveLength(1);
    expect(timers.size).toBe(0);
    expect(listeners.size).toBe(0);
  });

  it("tries again at once for a press inside the backoff, and every press meanwhile shares that load", async () => {
    const { clock } = manualClock();
    const { loads, load } = manualLoads();
    const fails: unknown[] = [];
    const next = retrying("comment", load, e => fails.push(e), clock, page().showing);
    const first = next();
    loads[0].fail(new Error("gone"));
    await expect(first).rejects.toThrow("gone");
    // A press that fails is reported again.
    const second = next(true);
    loads[1].fail(new Error("gone again"));
    await expect(second).rejects.toThrow("gone again");
    await tick();
    expect(fails).toHaveLength(2);
    const third = next(true);
    expect(next(true)).toBe(third);
    expect(next()).toBe(third);
    expect(loads.map(l => l.n)).toEqual([0, 1, 2]);
    loads[2].ok("part");
    await expect(third).resolves.toBe("part");
    expect(fails).toHaveLength(2);
  });

  it("tries a failed load again after each wait, then fails the attempt once, and leaves nothing behind", async () => {
    const { clock, advance, timers } = manualClock();
    const { showing, listeners } = page();
    const { loads, load } = manualLoads();
    const fails: unknown[] = [];
    const next = retrying("comment", load, e => fails.push(e), clock, showing, TRY_AGAIN_MS);
    const p = next();
    for (const [i, ms] of TRY_AGAIN_MS.entries()) {
      loads[i].fail(new Error(`gone ${i}`));
      await tick();
      advance(ms - 1);
      expect(loads).toHaveLength(i + 1);
      advance(1);
      expect(loads).toHaveLength(i + 2);
    }
    expect(fails).toHaveLength(0);
    loads[TRY_AGAIN_MS.length].fail(new Error("gone for good"));
    await expect(p).rejects.toThrow("gone for good");
    await tick();
    expect(loads.map(l => l.n)).toEqual([0, 1, 2]);
    expect(fails).toHaveLength(1);
    expect(timers.size).toBe(0);
    expect(listeners.size).toBe(0);
    // One failed attempt, however many tries: the first backoff.
    advance(RETRY_MS);
    void next();
    expect(loads.at(-1)!.n).toBe(3);
  });

  it("a further try that loads ends the attempt well, with nothing reported or left behind", async () => {
    const { clock, advance, timers } = manualClock();
    const { showing, listeners } = page();
    const { loads, load } = manualLoads();
    const fails: unknown[] = [];
    const p = retrying("comment", load, e => fails.push(e), clock, showing, TRY_AGAIN_MS)();
    loads[0].fail(new Error("gone"));
    await tick();
    advance(TRY_AGAIN_MS[0]);
    loads[1].ok("part");
    await expect(p).resolves.toBe("part");
    expect(fails).toHaveLength(0);
    expect(timers.size).toBe(0);
    expect(listeners.size).toBe(0);
  });

  it("counts the limit only while the page shows, whole again each time it does", async () => {
    const { clock, advance, timers } = manualClock();
    const { showing, show, listeners } = page();
    const fails: unknown[] = [];
    const p = retrying("comment", () => new Promise<string>(() => {}), e => fails.push(e), clock, showing)();
    advance(PART_TIMEOUT_MS - 1);
    show(false);
    expect(timers.size).toBe(0);
    advance(PART_TIMEOUT_MS * 10);
    show(true);
    advance(PART_TIMEOUT_MS - 1);
    await tick();
    expect(fails).toHaveLength(0);
    expect(timers.size).toBe(1);
    advance(1);
    await expect(p).rejects.toThrow("did not load within");
    expect(timers.size).toBe(0);
    expect(listeners.size).toBe(0);
  });

  it("starts the limit of a load begun in a hidden page once the page shows", async () => {
    const { clock, advance, timers } = manualClock();
    const { showing, show } = page(false);
    const fails: unknown[] = [];
    const p = retrying("comment", () => new Promise<string>(() => {}), e => fails.push(e), clock, showing)();
    expect(timers.size).toBe(0);
    advance(PART_TIMEOUT_MS);
    await tick();
    expect(fails).toHaveLength(0);
    show(true);
    expect(timers.size).toBe(1);
    advance(PART_TIMEOUT_MS);
    await expect(p).rejects.toThrow("did not load within");
  });

  it("holds a further try while the page is hidden, whether it hid before or during the wait", async () => {
    const { clock, advance } = manualClock();
    const { showing, show } = page();
    const { loads, load } = manualLoads();
    const p = retrying("comment", load, () => {}, clock, showing, TRY_AGAIN_MS)();
    show(false);
    loads[0].fail(new Error("gone"));
    await tick();
    advance(TRY_AGAIN_MS[0]);
    expect(loads).toHaveLength(1);
    show(true);
    advance(TRY_AGAIN_MS[0]);
    expect(loads).toHaveLength(2);
    loads[1].fail(new Error("gone"));
    await tick();
    show(false);
    advance(TRY_AGAIN_MS[1]);
    expect(loads).toHaveLength(2);
    show(true);
    advance(TRY_AGAIN_MS[1]);
    expect(loads).toHaveLength(3);
    loads[2].ok("part");
    await expect(p).resolves.toBe("part");
  });

  it("ignores a load that ends after its attempt timed out", async () => {
    const { clock, advance, timers } = manualClock();
    const { loads, load } = manualLoads();
    const fails: unknown[] = [];
    const next = retrying("comment", load, e => fails.push(e), clock, page().showing, TRY_AGAIN_MS);
    const first = next();
    advance(PART_TIMEOUT_MS);
    await expect(first).rejects.toThrow("did not load within");
    const second = next(true);
    advance(PART_TIMEOUT_MS);
    await expect(second).rejects.toThrow("did not load within");
    // A late failure starts no further try, and a late success is not the part.
    loads[0].fail(new Error("late"));
    loads[1].ok("late part");
    await tick();
    expect(timers.size).toBe(0);
    const third = next(true);
    expect(loads).toHaveLength(3);
    loads[2].ok("part");
    await expect(third).resolves.toBe("part");
    await expect(next()).resolves.toBe("part");
    expect(fails).toHaveLength(2);
  });
});
