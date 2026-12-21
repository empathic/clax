<script lang="ts">
  // One view of the Inspect page (`InspectPage.svelte`): the part its
  // address names, mounted with a reveal of its own (`first-data.ts`), so
  // the pane says it is ready (`onready`) once each of its parts that
  // fetches what it first shows has that on screen. `want` is the address
  // the page is moving to: the shown pane marks the choice it names (a
  // file, a collection, a run) at once, while the next pane gets its data.
  import { onMount } from "svelte";
  import type { Artifact, Version } from "../api";
  import { Reveal, provideReveal } from "../settings/first-data";
  import type { Seeds } from "./api";
  import type { InspectRoute } from "./model";
  import InspectData from "./InspectData.svelte";
  import InspectDeclares from "./InspectDeclares.svelte";
  import InspectFiles from "./InspectFiles.svelte";
  import InspectRuns from "./InspectRuns.svelte";

  const p: { route: InspectRoute; want: InspectRoute | null; artifact: Artifact; versions: Version[]; seeds: Seeds; go(next: Partial<InspectRoute>): void; onready(): void } = $props();
  // svelte-ignore state_referenced_locally
  const reveal = new Reveal(p.onready);
  provideReveal(reveal);
  onMount(() => reveal.arm());
  // svelte-ignore state_referenced_locally
  const r = p.route;
  // What the address moved to names in this part, else this pane's own.
  const picked = <K extends "file" | "collection" | "run">(k: K): InspectRoute[K] => (p.want && p.want.tab === r.tab ? p.want[k] : r[k]);
</script>

{#if r.tab === "files"}
  <InspectFiles id={r.id} versions={p.versions} current={p.artifact.current_version} version={r.version} file={r.file} pick={picked("file")} onFile={f => p.go({ file: f })} onVersion={n => p.go({ version: n === p.artifact.current_version ? null : n, file: r.file })} />
{:else if r.tab === "declares"}
  <InspectDeclares id={r.id} seeds={p.seeds} />
{:else if r.tab === "data"}
  <InspectData id={r.id} collection={r.collection} pick={picked("collection")} seeds={p.seeds} onCollection={c => p.go({ collection: c })} />
{:else}
  <InspectRuns id={r.id} run={r.run} pick={picked("run")} seeds={p.seeds} onRun={x => p.go({ run: x })} />
{/if}
