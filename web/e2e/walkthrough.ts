// Captures for a pull request's walkthrough (docs/pr-walkthrough.md). A
// browser test that shows a change photographs the states a reviewer would
// ask to see with `walkthroughShot`, which writes nothing unless
// CLAX_WALKTHROUGH_SHOTS is set. Set to an absolute directory, the captures
// go there; set to anything else (`1`) under Bazel, they go to the test's
// undeclared outputs (`TEST_UNDECLARED_OUTPUTS_DIR`, under `walkthrough/`),
// which Bazel brings back from wherever the test ran, a remote worker
// included, to `bazel-testlogs/<target>/test.outputs/outputs.zip`:
//
//   bazelisk test --config=remote-linux //web:e2e_rest \
//     --test_arg=--grep --test_arg=inspect-page --test_env=CLAX_WALKTHROUGH_SHOTS=1
//   unzip -o bazel-testlogs/web/e2e_rest/test.outputs/outputs.zip 'walkthrough/*' -d target/
import { mkdirSync } from "node:fs";
import { isAbsolute, join } from "node:path";
import type { Locator, Page } from "@playwright/test";

const ENV = process.env.CLAX_WALKTHROUGH_SHOTS ?? "";
const OUTPUTS = process.env.TEST_UNDECLARED_OUTPUTS_DIR ?? "";

/** The directory captures go to, or null when none is asked for. */
export const WALKTHROUGH_DIR: string | null = !ENV ? null : isAbsolute(ENV) ? ENV : OUTPUTS ? join(OUTPUTS, "walkthrough") : null;

/** Writes `<dir>/<name>.png` of the page (the whole page, scrolled) or of
 * `clip` (one element, with `pad` CSS pixels around it), when captures are
 * asked for; else does nothing. `name` is a file name, `[a-z0-9-]`. */
export async function walkthroughShot(page: Page, name: string, opts: { clip?: Locator; pad?: number } = {}): Promise<void> {
  if (!WALKTHROUGH_DIR) return;
  if (!/^[a-z0-9-]+$/.test(name)) throw new Error(`a walkthrough shot's name is [a-z0-9-]: ${name}`);
  mkdirSync(WALKTHROUGH_DIR, { recursive: true });
  const path = join(WALKTHROUGH_DIR, `${name}.png`);
  if (!opts.clip) {
    await page.screenshot({ path, fullPage: true, animations: "disabled" });
    return;
  }
  const box = await opts.clip.boundingBox();
  if (!box) throw new Error(`the walkthrough shot ${name}'s element is not shown`);
  const pad = opts.pad ?? 12;
  await page.screenshot({
    path,
    animations: "disabled",
    clip: { x: Math.max(0, box.x - pad), y: Math.max(0, box.y - pad), width: box.width + 2 * pad, height: box.height + 2 * pad },
  });
}
