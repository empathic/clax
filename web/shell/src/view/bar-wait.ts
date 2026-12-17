// The top bar's cap on its wait for what decides its optional controls, on
// the shell's clock (`../clock` `after`): a module of its own, plain, so
// the browser tests read it too (e2e/artifact-smooth.spec.ts).

/** The longest the top bar keeps its controls from view once the view is
 * ready (ui/TopbarIsland.svelte) for what decides its optional controls
 * (`barDecided`, ./deciders.svelte.ts: the daemon's own routes, which
 * answer at once): one that comes later takes its late place then (ui/topbar-gate.svelte.ts), and
 * the essential controls (Comment, Threads, the versions, the more menu)
 * never wait longer. The controls' code, preloaded with the page, is
 * waited for, not capped. As long as the thread list's caps
 * (`QUESTIONS_WAIT_MS`, `APPROVALS_WAIT_MS`). */
export const BAR_WAIT_MS = 3000;
