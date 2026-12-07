// What `use(name)` resolves of the framing shell's capabilities (use.ts), in
// the lazy `caps` part: granted by the shell, their page-side members from
// localsFor (index.ts), which `buildNamespace` completes with calls to the
// shell, or, for `sample`, its own part's finished namespace. The page's own
// origin's capabilities are the `origin` part's (origin.ts), and a page that
// is not framed never loads this part.
import { buildNamespace, isCapabilityName, isPartCapability } from "../capabilities";
import type { SamplePart } from "../parts/types";
import type { Rpc } from "../rpc";
import type { CapsEnv } from "./comments";
import { type AppCapName, appNamespace } from "./home";
import { localsFor } from "./index";

export type UseContext = {
  rpc: Rpc;
  sample(): Promise<SamplePart>;
  env: CapsEnv;
};

export async function resolveUse(name: string, o: UseContext): Promise<unknown> {
  if (!isCapabilityName(name)) return null;
  const grant = await o.rpc.use(name);
  if (!grant) return null;
  if (name === "sample") return (await o.sample()).sampleNamespace(o.rpc);
  // `home`, `apps`, and `edit_apps` namespaces are built whole in caps/home.ts.
  if (isPartCapability(name)) return appNamespace(name as AppCapName, o.rpc);
  return buildNamespace(name, o.rpc, localsFor(name, o.rpc, grant.config, o.env));
}
