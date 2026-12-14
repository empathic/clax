// The test harness (`harness.ts`): loaded only when the app's inspect view
// asks a draft's page to run its tests or an app bundle's migration.
import { type HarnessTimers, answerMigration, answerTests } from "../harness";
import type { Clax } from "../clax";
import type { BridgeToShell, ShellToBridge } from "../protocol";

/** The bridge's `clax:test` order `m`, answered on `post`; each test file is
 * imported as a module. */
export const test = (win: Window, m: Extract<ShellToBridge, { type: "clax:test" }>, post: (m: BridgeToShell) => void, clock: HarnessTimers & { now(): number }): Promise<void> =>
  answerTests(win, m, post, { timers: clock, now: () => clock.now(), load: u => import(/* @vite-ignore */ u) });

/** The bridge's `clax:migrate` order `m`, answered on `post`: the file is
 * imported as a module and given the page's `db`, the bridge's own
 * `clax.db` once its `available` resolves true (null when it does not).
 * The bridge's object, never `win.clax`: a page may define its own. */
export const migrate = (win: Window, m: Extract<ShellToBridge, { type: "clax:migrate" }>, post: (m: BridgeToShell) => void, clock: HarnessTimers & { now(): number }, clax: Clax): Promise<void> =>
  answerMigration(win, m, post, {
    timers: clock,
    now: () => clock.now(),
    load: u => import(/* @vite-ignore */ u),
    db: async () => {
      const db = clax.db as { available: Promise<boolean> };
      return (await db.available) ? db : null;
    },
  });
