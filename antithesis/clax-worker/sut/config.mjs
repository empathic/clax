// Writes the wrangler configuration the container runs: wrangler.jsonc as
// crates/clax-worker/harness.mjs's writeConfig makes it for the local tests
// (no custom build, absolute paths), with the vars the environment gives.
import { readFileSync, writeFileSync } from "node:fs";

const text = readFileSync("/w/wrangler.jsonc", "utf8")
  .split("\n")
  .filter((l) => !/^\s*\/\//.test(l))
  .join("\n");
const config = JSON.parse(text);
delete config.$schema;
delete config.build;
config.main = "/w/bundle/index.js";
config.assets.directory = "/w/web-dist";
for (const name of Object.keys(process.env)) {
  if (name.startsWith("WORKER_VAR_")) config.vars[name.slice("WORKER_VAR_".length)] = process.env[name];
}
writeFileSync("/w/wrangler.json", JSON.stringify(config, null, 2));
