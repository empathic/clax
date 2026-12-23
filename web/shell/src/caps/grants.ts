// Per-viewer, per-artifact permission state (permissions.d.ts). Grants persist
// in localStorage under `clax.grants.v1:<aid>:<viewer public ID>`, except
// `sample`'s, which the daemon keeps per app until the owner revokes it
// (caps/sample.ts reads and saves it), so here it lasts for the view; a
// denial or a dismissed prompt lasts for the page load only. One dialog at a
// time.
import { CAPABILITIES, type Declared, type Served, consentGated, isAvailable } from "./availability";

export type PermissionState = "granted" | "prompt" | "denied" | "unavailable";
/** What a prompt asks for: a capability (`comments` and `sample` asked
 * alone have their own), a download, or a read of another app's data. */
export type PromptKind = "capability" | "download" | "crossRead" | "sample" | "comments";
/** A consent prompt. `always`, the label of an "always" choice, is given
 * where an Allow is kept beyond this view (`ALWAYS`); the Clax app's host
 * may draw it, and its answer is an Allow (`app/native.ts`).
 * `passkeyAfter` is given only where an Allow grants nothing by itself, as
 * the owner's passkey touch always comes after it: the shell's dialog then
 * takes the Allow from a key or an assistive technology too. */
export type Prompt = { kind: PromptKind; title: string; body: string; allow: string; deny: string; always?: string; passkeyAfter?: true };
export type PromptAnswer = "allow" | "deny" | "dismiss";

/** The "always" choice's label, on prompts whose Allow is kept. */
export const ALWAYS = "Always for this app";

export const grantsKey = (aid: string, viewer: string) => `clax.grants.v1:${aid}:${viewer}`;

const ASKS: Record<string, string> = {
  comments: "post comments on this artifact under your name",
  sample: "send requests to Claude, paid for by this machine's Anthropic API key",
};

/** The dialog of a capability asked on its own. */
const ALONE: Record<string, Prompt> = {
  sample: {
    kind: "sample",
    title: "Let this app ask Claude?",
    body: "Each request this app sends to Claude is paid for by this machine's Anthropic API key, within a daily spending cap for the app. Clax keeps your answer for this app until you revoke it.",
    allow: "Allow",
    deny: "Don't allow",
    always: ALWAYS,
  },
};

/** Capabilities whose "Allow" lasts for this view only: never stored. */
const VIEW_ONLY = new Set(["sample"]);

function read(storage: Storage | null, key: string): string[] {
  try {
    const v: unknown = JSON.parse(storage?.getItem(key) ?? "[]");
    return Array.isArray(v) ? v.filter((x): x is string => typeof x === "string") : [];
  } catch {
    return [];
  }
}

function write(storage: Storage | null, key: string, names: string[]): void {
  try {
    storage?.setItem(key, JSON.stringify(names));
  } catch {
    // Storage unavailable: the grant lasts for this page load.
  }
}

export class Grants {
  private readonly granted: Set<string>;
  private readonly denied = new Set<string>();
  private readonly dismissed = new Set<string>();
  private chain: Promise<unknown> = Promise.resolve();

  constructor(
    private readonly key: string,
    private readonly storage: Storage | null,
    private declared: Declared,
    private readonly owner: boolean,
    private readonly ask: (p: Prompt) => Promise<PromptAnswer>,
    private readonly served: Served = {},
  ) {
    this.granted = new Set(read(storage, key).filter(n => !VIEW_ONLY.has(n)));
  }

  /** Judges every later state against `declared`, the declaration now in
   * force (an approval landed or was withdrawn while the view is open). */
  redeclare(declared: Declared): void {
    this.declared = declared;
  }

  state(name: string): PermissionState {
    if (name === "permissions" || !isAvailable(name, this.declared, this.owner, this.served)) return "unavailable";
    if (!consentGated(name, this.declared) || this.granted.has(name)) return "granted";
    if (this.denied.has(name) || this.dismissed.has(name)) return "denied";
    return "prompt";
  }

  /** Every available capability's state (unavailable ones omitted). */
  all(): Record<string, PermissionState> {
    const out: Record<string, PermissionState> = {};
    for (const n of CAPABILITIES) {
      const s = this.state(n);
      if (s !== "unavailable") out[n] = s;
    }
    return out;
  }

  /** Marks `name` granted for this view without asking (a grant kept
   * elsewhere, such as the daemon's for `sample`); never stored here. */
  allow(name: string): void {
    this.granted.add(name);
  }

  /** Drops this view's grant of `name`, so its next use asks again. */
  forget(name: string): void {
    this.granted.delete(name);
  }

  /** Takes back `name` for this viewer: the stored grant and this view's
   * answers about it go, so its next use asks again. */
  revoke(name: string): void {
    this.granted.delete(name);
    this.denied.delete(name);
    this.dismissed.delete(name);
    write(this.storage, this.key, [...this.granted].filter(n => !VIEW_ONLY.has(n)));
  }

  /** Why a consent-gated write cannot go ahead: `forbidden` after "Don't
   * allow", `consent_required` after a dismissed prompt; `null` otherwise. */
  refusal(name: string): "forbidden" | "consent_required" | null {
    if (this.denied.has(name)) return "forbidden";
    if (this.dismissed.has(name)) return "consent_required";
    return null;
  }

  /** Asks in one dialog for every name in `names` whose state is `prompt`;
   * names already decided this load are never asked again. */
  request(names: readonly string[]): Promise<void> {
    const run = async () => {
      const askable = [...new Set(names)].filter(n => this.state(n) === "prompt");
      if (!askable.length) return;
      const alone = askable.length === 1 ? ALONE[askable[0]] : undefined;
      // Allow is kept: in storage here, or by the daemon for sample.
      const answer = await this.ask(alone ?? {
        kind: askable.length === 1 && askable[0] === "comments" ? "comments" : "capability",
        title: "Allow this page to act as you?",
        body: `This page asks to ${askable.map(n => ASKS[n] ?? `use ${n}`).join(" and ")}.`,
        allow: "Allow",
        deny: "Don't allow",
        always: ALWAYS,
      });
      for (const n of askable) {
        if (answer === "allow") this.granted.add(n);
        else if (answer === "deny") this.denied.add(n);
        else this.dismissed.add(n);
      }
      if (answer === "allow") write(this.storage, this.key, [...this.granted].filter(n => !VIEW_ONLY.has(n)));
    };
    const p = this.chain.then(run, run);
    this.chain = p.catch(() => {});
    return p;
  }
}
