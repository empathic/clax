// How the eager bridge loads one lazy part: on need, with a time limit, and,
// after a failure, again on a later need once a backoff has passed (a
// network blip, or a daemon restarted under an open tab), never in a loop.
// Every failed attempt is reported; a need inside the backoff fails at once,
// with the last error, and reports nothing, unless it is the viewer's own
// press, which always tries again. The limit, and the waits between an
// attempt's tries, count only while the page shows: a browser may stop a
// hidden page and its requests.

/** How long one attempt, with all its tries, may take before it counts as
 * failed; whole again each time the page comes back into view. */
export const PART_TIMEOUT_MS = 15_000;
/** The wait after the first failure before a need tries again; it doubles
 * with each further failure, up to `RETRY_MAX_MS`. */
export const RETRY_MS = 2_000;
export const RETRY_MAX_MS = 60_000;
/** The waits before a part's further tries within one attempt. */
export const TRY_AGAIN_MS: readonly number[] = [500, 1_500];

export type Clock = { now(): number; setTimeout(f: () => void, ms: number): unknown; clearTimeout(t: unknown): void };

/** Whether the page shows, and `onChange`, which calls `f` as that changes
 * until the function it returns is called. */
export type Showing = { now(): boolean; onChange(f: () => void): () => void };

/** Runs `f` once the page has shown for `ms` on end: the time stops as the
 * page hides, and starts whole again as it shows. Returns its cancel. */
export function afterShowing(clock: Omit<Clock, "now">, showing: Showing, ms: number, f: () => void): () => void {
  let timer: unknown;
  const follow = () => {
    clock.clearTimeout(timer);
    if (showing.now()) timer = clock.setTimeout(() => { stop(); f(); }, ms);
  };
  const unlisten = showing.onChange(follow);
  const stop = () => { clock.clearTimeout(timer); unlisten(); };
  follow();
  return stop;
}

/** A loader for one part: `load(n)` starts try number `n` (0 first, counted
 * over every attempt); `onFail` hears each failed attempt. An attempt whose
 * load fails tries again after each of `waits`. A need made with `press` (the
 * viewer asked) skips the backoff; every need shares the attempt under way. */
export function retrying<T>(name: string, load: (n: number) => Promise<T>, onFail: (e: unknown) => void, clock: Clock, showing: Showing, waits: readonly number[] = []): (press?: boolean) => Promise<T> {
  let current: Promise<T> | null = null;
  let tries = 0;
  let failures = 0;
  let failedAt = 0;
  let lastError: unknown = null;
  let failed = false;
  const attempt = () => new Promise<T>((resolve, reject) => {
    let waited = 0;
    let done = false;
    let stopWait = () => {};
    // Once only: what an attempt's load does after its end changes nothing.
    const end = (settle: () => void) => {
      if (done) return;
      done = true;
      stopLimit();
      stopWait();
      settle();
    };
    const start = () => {
      load(tries++).then(v => end(() => resolve(v)), e => {
        if (done) return;
        if (waited === waits.length) end(() => reject(e));
        else stopWait = afterShowing(clock, showing, waits[waited++], start);
      });
    };
    const stopLimit = afterShowing(clock, showing, PART_TIMEOUT_MS, () => end(() => reject(new Error(`the ${name} part did not load within ${PART_TIMEOUT_MS / 1000} s`))));
    start();
  });
  return (press = false) => {
    if (current && !failed) return current;
    if (failed && !press && clock.now() - failedAt < Math.min(RETRY_MS * 2 ** (failures - 1), RETRY_MAX_MS)) return Promise.reject(lastError);
    failed = false;
    const p = attempt();
    current = p;
    p.catch(e => {
      if (current !== p) return;
      failed = true;
      failures++;
      failedAt = clock.now();
      lastError = e;
      onFail(e);
    });
    return p;
  };
}
