// The capability namespaces: each name `use()` and `window.clax` resolve,
// and the members its namespace carries, by name then major. The lists are
// checked against each capability's contract,
// web/contract/<name>/<major>.<minor>/<name>.d.ts
// (bridge/test/capabilities.test.ts). Every namespace the bridge builds today
// is its major 1's.
import type { Rpc } from "./rpc";

export const CAPABILITY_METHODS = {
  permissions: { 1: ["state", "request"] },
  artifact: { 1: ["publish", "edit", "sync"] },
  db: { 1: ["doc", "collection", "artifact"] },
  downloads: { 1: ["save"] },
  user: { 1: ["isOwner", "canEdit", "can", "me", "id", "profiles", "name", "avatarUrl", "search", "email"] },
  comments: { 1: ["openComposer", "anchorFor", "create", "reply", "sendToClaude", "canSendToClaude", "resolve", "delete", "customAnchors", "working", "onWorking"] },
  assets: { 1: ["upload", "list", "delete"] },
  // Clax's device capabilities, in the Clax app only.
  notify: { 1: ["schedule", "cancel", "list"] },
  share: { 1: ["text", "file"] },
  file: { 1: ["pick", "save"] },
  camera: { 1: ["take", "pick"] },
  location: { 1: ["current", "watch"] },
  // Clax's network, through the daemon.
  net: { 1: ["fetch"] },
  // Clax's own controls around the page.
  shell: { 1: ["highlight", "commentMode", "can", "address"] },
} as const satisfies Record<string, Readonly<Record<number, readonly string[]>>>;

export type CapabilityName = keyof typeof CAPABILITY_METHODS;

/** The members of the capabilities whose page side is a part of its own
 * (`room`, `sample`) or built whole in the caps part (`home`), by name then
 * major; `sample`'s besides the call itself. */
export const PART_METHODS = {
  room: { 1: ["emit", "on", "presence", "peers", "onPeers", "sendToClaudeSession", "canSendToClaudeSession", "join", "connected", "onConnection"] },
  sample: { 1: ["json", "limits"] },
  home: { 1: ["apps", "makes", "unread", "needsKey", "open", "openMake", "newApp", "menu", "openInbox", "openSettings", "importApp", "getApps", "shown", "tiles", "chrome", "on"] },
} as const satisfies Record<string, Readonly<Record<number, readonly string[]>>>;

/** The capabilities the page's own origin serves, framed or top-level
 * (caps/origin.ts, in the `origin` part); every other is the framing shell's. */
export const ORIGIN_CAPABILITIES: readonly string[] = ["db", "assets", "user", "room"];

/** Other spellings `use()` accepts, mapped to their canonical name. */
export const ALIASES: Readonly<Record<string, CapabilityName>> = Object.freeze({ self: "artifact" });

/** Capabilities whose page side is a lazy part of its own (parts/<name>.ts),
 * or `home`, built in the caps part (caps/home.ts): the part builds the
 * whole frozen namespace. */
export const PART_CAPABILITIES = ["room", "sample", "home"] as const;
export type PartCapabilityName = (typeof PART_CAPABILITIES)[number];
export type UsableName = CapabilityName | PartCapabilityName;

/** The members whose signature returns no promise, by name then major,
 * including those of the handles a namespace's builders return (`db`'s
 * references and queries). Before the capability's availability is known,
 * `window.clax` answers each at once (clax.ts): a subscription (one in
 * `SUBSCRIPTIONS`, namespaces.ts) with its unsubscribe, a member `BEFORE`
 * names with that value, and a builder with a handle. */
export const SYNC_MEMBERS: Readonly<Record<UsableName, Readonly<Record<number, readonly string[]>>>> = {
  permissions: { 1: [] },
  artifact: { 1: [] },
  db: { 1: ["doc", "collection", "artifact", "where", "orderBy", "limit", "onSnapshot"] },
  downloads: { 1: [] },
  user: { 1: [] },
  comments: { 1: [] },
  assets: { 1: [] },
  notify: { 1: [] },
  share: { 1: [] },
  file: { 1: [] },
  camera: { 1: [] },
  location: { 1: ["watch"] },
  net: { 1: [] },
  shell: { 1: [] },
  room: { 1: ["on", "peers", "onPeers", "connected", "onConnection"] },
  sample: { 1: [] },
  home: { 1: ["on"] },
};

/** The capability version a declaration's config puts in force: its
 * `version` key, `1.0` when it has none (every capability's first version). */
export function versionOf(config: unknown): string {
  const v = config && typeof config === "object" ? (config as { version?: unknown }).version : undefined;
  return typeof v === "string" ? v : "1.0";
}

export function isPartCapability(name: string): name is PartCapabilityName {
  return (PART_CAPABILITIES as readonly string[]).includes(name);
}

export function isCapabilityName(name: string): name is UsableName {
  return Object.prototype.hasOwnProperty.call(CAPABILITY_METHODS, name) || isPartCapability(name);
}

/** Members implemented in the page (validation, builders, DOM access) instead of a plain shell call. */
export type Local = Partial<Record<string, (...args: never[]) => unknown>>;

/** The frozen namespace of `name` at major 1: each member from `local`, else a call to the shell. */
export function buildNamespace(name: CapabilityName, rpc: Pick<Rpc, "call">, local: Local = {}): Readonly<Record<string, unknown>> {
  const ns: Record<string, unknown> = {};
  for (const m of CAPABILITY_METHODS[name][1]) ns[m] = local[m] ?? ((...args: unknown[]) => rpc.call(name, m, args));
  return Object.freeze(ns);
}
