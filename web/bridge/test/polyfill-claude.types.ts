// Compile-only: the polyfill's window.claude is a `Window["claude"]` of
// contract 0.2.61 with Clax's additions. `pnpm run typecheck` compiles it
// through tsconfig.polyfill-0.2.61.json, with web/contract/0.2.61/*.d.ts and
// web/contract/clax-extensions.d.ts alone: each contract version declares
// the global `Window["claude"]`, so two versions cannot share a compilation.
import type { Clax } from "../src/clax";
import { claudePolyfill } from "../src/polyfill-claude";

declare const clax: Clax;
export const claude: Window["claude"] = claudePolyfill(clax);
