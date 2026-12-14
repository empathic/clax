// What the framing shell grants of its capabilities (`window.clax`,
// clax.ts, and so `use()`, polyfill-claude.ts), in the lazy `caps` part: the namespace, its
// page-side members from localsFor (index.ts), which `buildNamespace`
// completes with calls to the shell, or, for `sample`, its own part's
// finished namespace; and the version in force, the `version` of the
// declared config the shell's answer carries (`1.0` when it has none). The
// page's own origin's capabilities are the `origin` part's (origin.ts), and
// a page that is not framed never loads this part.
import { type Local, buildNamespace, isCapabilityName, versionOf } from "../capabilities";
import type { Grant } from "../clax";
import type { SamplePart } from "../parts/types";
import type { Rpc } from "../rpc";
import type { CapsEnv } from "./comments";
import { localsFor } from "./index";

export type UseContext = {
  rpc: Rpc;
  sample(): Promise<SamplePart>;
  env: CapsEnv;
};

export async function resolveUse(name: string, o: UseContext): Promise<Grant> {
  if (!isCapabilityName(name)) return null;
  const grant = await o.rpc.use(name);
  if (!grant) return null;
  const version = versionOf(grant.config);
  if (name === "sample") return { ns: (await o.sample()).sampleNamespace(o.rpc), version };
  // `home`'s namespace is whole as caps/home.ts builds it.
  if (name === "home") return { ns: localsFor("home", o.rpc, grant.config, o.env), version };
  return { ns: buildNamespace(name as Exclude<typeof name, "room" | "sample" | "home">, o.rpc, localsFor(name as never, o.rpc, grant.config, o.env) as Local), version };
}
