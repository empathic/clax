// What Chromium says when one of its processes dies under a test: a tab's
// renderer that crashes ("Page crashed" in a call log says only that it did)
// or the whole browser. Each test that saw one attaches `chromium-crash.txt`
// to its results (under Bazel, with the test's outputs, which CI keeps for a
// failed run): the crashed pages and the last lines of their consoles, how
// each process ended as the browser reports it (its termination status, and
// for a crash its error code: the signal on macOS, 128 plus the signal on
// Linux. A failed CHECK or an out-of-memory abort is SIGTRAP: 5 on macOS
// arm64, 133 on Linux x86-64; a segfault is 11, or 139; a process the
// kernel's out-of-memory killer ends reads "killed"), and, for a browser
// launched `withChromiumLog`, the end of Chromium's own log. Its renderers
// write there too, but the pinned build (Chrome for Testing, an official
// build) logs nothing when a CHECK fails or memory is exhausted
// (chrome://checkcrash and chrome://memory-exhaust leave only their own
// "Intentionally" line), so a SIGTRAP with a silent log is either; the log
// does name a renderer's V8 out-of-memory death ("V8 javascript OOM").
import type { Browser, BrowserContext, LaunchOptions, Page, TestInfo } from "@playwright/test";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";

/** Chromium's own log, one per worker process (each browser it launches
 * starts it anew). */
const CHROMIUM_LOG = join(process.env.TEST_TMPDIR ?? tmpdir(), `chromium-${process.pid}.log`);

/** `options` with Chromium's own log written to this worker's file. Only
 * full Chromium (`channel: "chromium"`) writes it: the headless shell, the
 * default browser of the tests, ignores `--log-file`. */
export function withChromiumLog(options: LaunchOptions = {}): LaunchOptions {
  return { ...options, args: [...(options.args ?? []), "--enable-logging", `--log-file=${CHROMIUM_LOG}`] };
}

/** One process's end, as it was seen: a page's crash, a target's
 * termination as the browser reports it, or the browser gone. */
type Seen = { at: number; what: string };
const seen: Seen[] = [];
const note = (what: string) => { seen.push({ at: Date.now(), what }); };

/** How many lines of each page's console a crash report keeps. */
const CONSOLE_LINES = 40;

/** Keeps the last lines of `page`'s console (and its uncaught errors), and
 * notes its crash with them. */
export function watchPage(page: Page): void {
  const lines: string[] = [];
  const keep = (line: string) => { lines.push(line); if (lines.length > CONSOLE_LINES) lines.shift(); };
  // Where each line came from (for a failed load, the resource).
  page.on("console", m => keep(`[${m.type()}] ${m.text()} (${m.location().url})`));
  page.on("pageerror", e => keep(`[pageerror] ${e.message}`));
  page.on("crash", p => {
    note(`page crashed: ${p.url()}\n  its console, last ${lines.length} lines:\n${lines.map(l => `    ${l}`).join("\n")}`);
    process.stderr.write(`page crashed: ${p.url()} (chromium-crash.txt in the test's results says how)\n`);
  });
}

const watched = new WeakSet<BrowserContext>();

/** Watches every page `context` opens (once, however often it is asked). */
export function watchContext(context: BrowserContext): void {
  if (watched.has(context)) return;
  watched.add(context);
  for (const p of context.pages()) watchPage(p);
  context.on("page", watchPage);
}

/** Notes each target of `browser` that the browser reports terminated
 * (`Target.targetCrashed`: its termination status, and its signal or exit
 * code), with the URL it last had, and the browser's own end. */
export async function watchBrowser(browser: Browser): Promise<void> {
  browser.on("disconnected", () => note("the browser disconnected (its process ended, or its connection did)"));
  const cdp = await browser.newBrowserCDPSession();
  const targets = new Map<string, string>();
  cdp.on("Target.targetCreated", e => { targets.set(e.targetInfo.targetId, `${e.targetInfo.type} ${e.targetInfo.url}`); });
  cdp.on("Target.targetInfoChanged", e => { targets.set(e.targetInfo.targetId, `${e.targetInfo.type} ${e.targetInfo.url}`); });
  cdp.on("Target.targetCrashed", e => note(`target terminated: ${targets.get(e.targetId) ?? e.targetId}: status ${e.status}, error code ${e.errorCode}`));
  await cdp.send("Target.setDiscoverTargets", { discover: true });
}

/** How many lines of Chromium's log a crash report keeps. */
const LOG_LINES = 200;

/** Attaches `chromium-crash.txt` to `testInfo` when a process died since
 * `from` (an index `crashMark()` gave). */
export async function report(testInfo: TestInfo, from: number): Promise<void> {
  const mine = seen.slice(from);
  if (!mine.length) return;
  const log = existsSync(CHROMIUM_LOG) ? readFileSync(CHROMIUM_LOG, "utf8").split("\n").slice(-LOG_LINES).join("\n") : "(none: the browser was not launched withChromiumLog, or is the headless shell)";
  const body = [
    ...mine.map(s => `${new Date(s.at).toISOString()} ${s.what}`),
    "",
    `Chromium's log (${CHROMIUM_LOG}), last ${LOG_LINES} lines:`,
    log,
  ].join("\n");
  // A file in the test's own output directory, so it is kept as one beside
  // the failure's screenshot and error context.
  const path = testInfo.outputPath("chromium-crash.txt");
  mkdirSync(dirname(path), { recursive: true });
  writeFileSync(path, body);
  await testInfo.attach("chromium-crash.txt", { path, contentType: "text/plain" });
}

/** Where the record of process ends stands now. */
export const crashMark = () => seen.length;
