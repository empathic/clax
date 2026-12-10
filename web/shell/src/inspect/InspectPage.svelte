<svelte:options css="injected" />

<script lang="ts">
  // The Inspect page (`/inspect/<id>`, from the artifact view's more menu):
  // what a clax is, what it holds and what it has done, read-only, in five
  // parts, each a tab: Files (every file of a version, as a tree, each
  // opening to its stored contents, or compared with another version),
  // Checks (the current version's checks on this build, and each proposed
  // version with its checks, what they cost, and its files compared with
  // its base),
  // Declares (its capabilities, each in force or waiting, and its packs:
  // the current version's, and older ones running runs still use), Data (its documents by collection, and its
  // long-lived states) and Runs (every ClaxBot run on it the viewer may
  // see, each opening to its steps). Each part reads the daemon's routes
  // with the viewer's own rights: what they may not read is not shown, and
  // nothing says what exists. The address holds the part and what is open
  // in it (`model.ts` `inspectHref`), each choice a history entry, so a
  // view can be linked and reloaded.
  import { onMount } from "svelte";
  import { type Artifact, type Version, getArtifact } from "../api";
  import type { EventStream } from "../stream";
  import { ApiError } from "../trouble";
  import { type InspectRoute, TABS, type Tab, inspectHref, parseInspect } from "./model";
  import InspectData from "./InspectData.svelte";
  import InspectDeclares from "./InspectDeclares.svelte";
  import InspectFiles from "./InspectFiles.svelte";
  import InspectRuns from "./InspectRuns.svelte";
  import InspectChecks from "./InspectChecks.svelte";

  /** `onready`: called once the page shows its first data. */
  const p: { stream: EventStream; onready?: () => void | Promise<void> } = $props();
  let route = $state<InspectRoute | null>(parseInspect(location.pathname, location.search));
  let artifact = $state<Artifact | null>(null);
  let versions = $state<Version[]>([]);
  let error = $state<string | null>(null);

  /** Moves to `next` within the page, a history entry of its own. */
  function go(next: Partial<InspectRoute>) {
    if (!route) return;
    route = { ...route, ...next };
    history.pushState(history.state, "", inspectHref(route));
  }
  const tab = (t: Tab) => go({ tab: t, file: null, compare: null, run: null, collection: null, candidate: null });
  /** Opens file `path` of version `n` in Files. */
  const openFile = (n: number, path: string) => go({ tab: "files", version: n === artifact?.current_version ? null : n, compare: null, file: path, run: null, collection: null });
  const popped = () => { route = parseInspect(location.pathname, location.search); };

  onMount(() => {
    const r = route;
    if (!r) { error = "This is no clax's address."; void p.onready?.(); return; }
    void getArtifact(r.id).then(
      a => { artifact = a.artifact; versions = a.versions; document.title = `Inspect · ${a.artifact.title}`; },
      e => { error = e instanceof ApiError && [401, 403, 404].includes(e.status) ? "No such clax, or you may not read it." : `This clax could not load: ${e instanceof Error ? e.message : String(e)}`; },
    ).finally(() => { void p.onready?.(); });
  });
</script>

<svelte:window onpopstate={popped} />

<div class="insp">
  <header class="ih">
    <h2>Inspect{#if artifact}<span class="it">{artifact.title}</span>{/if}</h2>
    {#if route && artifact}<a class="iback" href={`/a/${encodeURIComponent(route.id)}`}>Open the clax</a>{/if}
  </header>
  {#if error}
    <p class="ierr" role="alert">{error}</p>
  {:else if route && artifact}
    <p class="isub">v{artifact.current_version} current · {versions.length} {versions.length === 1 ? "version" : "versions"} · read-only</p>
    <div class="itabs" role="tablist" aria-label="Inspect">
      {#each TABS as t (t.id)}
        <a role="tab" href={inspectHref({ id: route.id, tab: t.id })} aria-selected={route.tab === t.id}
          onclick={e => { if (e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return; e.preventDefault(); tab(t.id); }}>{t.label}</a>
      {/each}
    </div>
    <div class="ipart" role="tabpanel" aria-label={TABS.find(t => t.id === route!.tab)?.label}>
      {#if route.tab === "files"}
        <InspectFiles id={route.id} {versions} current={artifact.current_version} version={route.version} compare={route.compare} file={route.file} onFile={f => go({ file: f })} onVersion={n => go({ version: n === artifact!.current_version ? null : n, file: route!.file })} onCompare={n => go({ compare: n })} />
      {:else if route.tab === "checks"}
        <InspectChecks id={route.id} {versions} current={artifact.current_version} candidate={route.candidate} file={route.file} stream={p.stream} onCandidate={c => go({ candidate: c, file: null })} onFile={f => go({ file: f })} />
      {:else if route.tab === "declares"}
        <InspectDeclares id={route.id} onOpen={openFile} />
      {:else if route.tab === "data"}
        <InspectData id={route.id} collection={route.collection} onCollection={c => go({ collection: c })} />
      {:else}
        <InspectRuns id={route.id} run={route.run} onRun={r => go({ run: r })} />
      {/if}
    </div>
  {/if}
</div>

<style>
  .insp { max-width: 1100px; margin: 0 auto; min-width: 0; }
  .ih { display: flex; flex-wrap: wrap; align-items: baseline; gap: 6px 12px; padding-bottom: 10px; border-bottom: 1px solid var(--border); }
  .ih h2 { margin: 0; font-size: 22px; line-height: 1.2; min-width: 0; overflow-wrap: anywhere; }
  .it { margin-left: 10px; font-weight: 400; color: var(--muted); }
  .iback { margin-left: auto; color: var(--accent-ink); font-size: 13.5px; text-decoration: underline; }
  .isub { margin: 8px 0 0; color: var(--muted); font-size: 13px; }
  .ierr { margin: 16px 0; color: var(--danger); }
  .itabs { display: flex; gap: 4px; margin: 14px 0 12px; border-bottom: 1px solid var(--border); overflow-x: auto; }
  .itabs a { padding: 8px 12px; font: 500 14px var(--font); color: var(--muted); border-bottom: 2px solid transparent; margin-bottom: -1px; white-space: nowrap; }
  .itabs a:hover { color: var(--fg); }
  .itabs a[aria-selected="true"] { color: var(--fg); border-bottom-color: var(--accent); }
  .ipart { min-width: 0; }
  :global(.insp .inone) { color: var(--muted); font-size: 13.5px; padding: 24px 0; }
  :global(.insp h3) { margin: 18px 0 8px; font-size: 15px; }
  :global(.insp .ierr) { color: var(--danger); font-size: 13px; }
</style>
