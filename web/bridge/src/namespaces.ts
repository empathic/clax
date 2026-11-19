// What window.clax (clax.ts) builds each capability's namespace from: its
// members at each major the bridge serves, and how a synchronous member
// answers before the capability's availability is known. Only the eager
// bridge reads this; the lazy parts take the lists they need from
// capabilities.ts.
import { CAPABILITY_METHODS, PART_METHODS, SYNC_MEMBERS, type UsableName } from "./capabilities";

/** The synchronous members that subscribe: each returns its unsubscribe. */
export const SUBSCRIPTIONS: ReadonlySet<string> = new Set(["onSnapshot", "on", "onPeers", "onConnection", "watch"]);

/** What a synchronous member that reads a value answers while its
 * capability's availability is unknown or it is unavailable: `room` has no
 * peers and is not connected. */
export const BEFORE: Readonly<Record<string, unknown>> = Object.freeze({ peers: Object.freeze([]), connected: false });

/** Capabilities whose namespace is itself the call (`sample(input)`). */
export const CALLABLE: ReadonlySet<string> = new Set(["sample"]);

/** One major of a namespace: its members, and those that return no promise. */
export type NamespaceShape = { readonly members: readonly string[]; readonly sync: readonly string[] };
/** Each capability's served majors. */
export type Namespaces = Readonly<Record<string, Readonly<Record<number, NamespaceShape>>>>;

const MEMBERS: Readonly<Record<UsableName, Readonly<Record<number, readonly string[]>>>> = { ...CAPABILITY_METHODS, ...PART_METHODS };

/** Every capability's namespace at each major the bridge serves. */
export const NAMESPACES: Namespaces = Object.fromEntries(Object.entries(MEMBERS).map(([name, majors]) => [
  name,
  Object.fromEntries(Object.entries(majors).map(([major, members]) => [major, { members, sync: SYNC_MEMBERS[name as UsableName][Number(major)] ?? [] }])),
]));
