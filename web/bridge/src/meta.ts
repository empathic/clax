// The page's identity, read from the bridge's own script tag, and the hello
// that announces it to the shell.

import { type BridgeToShell, INDEX_FILE } from "./protocol";

/** The artifact, version, contract, and file (published path) of this page. */
export interface PageMeta { artifact: string; version: number; contract: string; file: string }

/** The page's identity from the bridge tag's `data-*` attributes; a tag
 * without `data-file` is the index's. */
export function readMeta(script: HTMLScriptElement | null): PageMeta {
  return {
    artifact: script?.dataset.artifact ?? "",
    version: Number(script?.dataset.version ?? "0"),
    contract: script?.dataset.contract ?? "",
    file: script?.dataset.file || INDEX_FILE,
  };
}

/** The value the daemon gave this load of the page (`data-load`, on a
 * trusted host's frame), or null. The tag loses it, and it is not part of
 * `PageMeta`: the bridge alone keeps it. */
export function takeLoad(script: HTMLScriptElement | null): string | null {
  const load = script?.dataset.load || null;
  script?.removeAttribute("data-load");
  return load;
}

/** The runtime contract a page's `data-contract` names: Clax's root,
 * `clax@<major>.<minor>`, or any other value (`0.3.0`, `0.2.61`, none),
 * which every page published before Clax's own root carries: legacy. */
export type Contract = { family: "clax"; major: number; minor: number } | { family: "legacy" };

export function parseContract(value: string): Contract {
  const m = /^clax@(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$/.exec(value);
  return m ? { family: "clax", major: Number(m[1]), minor: Number(m[2]) } : { family: "legacy" };
}

/** The message reporting the page's fragment `hash` to the shell. */
export function hashFor(hash: string): Extract<BridgeToShell, { type: "clax:hash" }> {
  return { type: "clax:hash", hash };
}

/** The `clax:hello` this page greets the shell with. */
export function helloFor(meta: PageMeta): Extract<BridgeToShell, { type: "clax:hello" }> {
  return { type: "clax:hello", artifact: meta.artifact, version: meta.version, file: meta.file };
}

/** Whether `src` is a bridge URL exactly as the daemon writes it: the bare
 * `/_clax/bridge.js` or `/_clax/bridge.js?v=<lowercase hex>`. */
export function isBridgeSrc(src: string | null): boolean {
  return src !== null && /^\/_clax\/bridge\.js(\?v=[0-9a-f]+)?$/.test(src);
}

/** Whether `script` is the first daemon bridge tag (bridge URL and
 * `data-artifact`) in its document. Another copy of the bridge in the same
 * document stands down; a script that cannot be identified (no
 * `currentScript`) is taken as the first. */
export function isFirstBridge(script: HTMLScriptElement | null): boolean {
  if (!script) return true;
  const first = Array.from(script.ownerDocument.querySelectorAll<HTMLScriptElement>("script[src][data-artifact]"))
    .find(s => isBridgeSrc(s.getAttribute("src")));
  return first === script;
}
