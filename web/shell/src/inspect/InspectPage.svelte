<svelte:options css="injected" />

<script lang="ts">
  // The Inspect page (`/inspect/<id>`, from the artifact view's more menu):
  // what a clax is, what it holds and what it has done, read-only, in four
  // parts, each a tab: Files (every file of a version, as a tree, each
  // opening to its stored contents), Declares (its capabilities, each in
  // force or waiting), Data (its documents by collection) and Runs (the
  // ClaxBot runs on it, each opening to its steps). Each part reads the daemon's routes
  // with the viewer's own rights: what they may not read is not shown, and
  // nothing says what exists. The address holds the part and what is open
  // in it (`model.ts` `inspectHref`), each choice a history entry, so a
  // view can be linked and reloaded.
  //
  // The page loads in its final shape, as the gallery's other pages do
  // (ui/Gallery.svelte keeps the skeleton until `onready`): it reports
  // ready once it shows the clax and the view its address names with that
  // view's first data (the open file's contents, an image drawn, a
  // collection's documents, a run's steps), or why it cannot. Loaded with
  // the daemon's bootstrap block (`boot`), the clax and the view's answers
  // are its (`Seeds`), and it shows them at once. Each view is a pane
  // (`InspectPane.svelte`) made when the address names it and laid out
  // unseen until its parts have their first data: moving to another view
  // marks the choice at once (the tab, the file, the collection, the run)
  // and keeps the view shown until the next one is ready, or
  // `VIEW_WAIT_MS` has passed (`view/view-wait.ts`), and then shows it in
  // its place; the gallery keeps the page's shape again each time.
  import { onDestroy } from "svelte";
  import { type Artifact, type Version, getArtifact } from "../api";
  import { after } from "../clock";
  import type { EventStream } from "../stream";
  import { ApiError } from "../trouble";
  import type { GalleryBoot } from "../view/gallery-boot";
  import { VIEW_WAIT_MS } from "../view/view-wait";
  import { Seeds, seededArtifact } from "./api";
  import { type InspectRoute, TABS, type Tab, inspectHref, parseInspect } from "./model";
  import InspectPane from "./InspectPane.svelte";

  /** `onready`: called once the page shows its first data, and again each time it shows another view in place. */
  const p: { stream: EventStream; onready?: () => void | Promise<void>; boot?: GalleryBoot | null } = $props();
  // svelte-ignore state_referenced_locally
  const seeds = new Seeds(p.boot ?? null);
  let route = $state<InspectRoute | null>(parseInspect(location.pathname, location.search));
  let artifact = $state<Artifact | null>(null);
  let versions = $state<Version[]>([]);
  let error = $state<string | null>(null);
  let gone = false;
  const REFUSED = "No such clax, or you may not read it.";

  /** Moves to `next` within the page, a history entry of its own. */
  function go(next: Partial<InspectRoute>) {
    if (!route) return;
    route = { ...route, ...next };
    history.pushState(history.state, "", inspectHref(route));
  }
  const tab = (t: Tab) => go({ tab: t, file: null, run: null, collection: null });
  const popped = () => { route = parseInspect(location.pathname, location.search); };

  /** The clax is in: its title names the page. */
  function show(a: { artifact: Artifact; versions: Version[] }) {
    artifact = a.artifact; versions = a.versions; document.title = `Inspect · ${a.artifact.title}`;
  }
  // The clax, from the block at once where it has it, else asked.
  // svelte-ignore state_referenced_locally
  const r0 = route;
  const known = seededArtifact(seeds);
  if (!r0) error = "This is no clax's address.";
  else if (known) show(known);
  else {
    void getArtifact(r0.id).then(
      a => { if (!gone) show(a); },
      e => { if (!gone) error = e instanceof ApiError && [401, 403, 404].includes(e.status) ? REFUSED : `This clax could not load: ${e instanceof Error ? e.message : String(e)}`; },
    );
  }

  // The views' panes: the one shown (ready) and the one the address names
  // while it gets its first data, each keyed by its address.
  type Pane = { key: string; route: InspectRoute; ready: boolean };
  let panes = $state<Pane[]>([]);
  let want = "";
  // The block's answers are the address the page loaded at's: any other view asks its own.
  const loadedAt = r0 ? inspectHref(r0) : "";
  $effect(() => {
    const r = route;
    if (!r || !artifact) return;
    const key = inspectHref(r);
    if (key === want) return;
    want = key;
    if (key !== loadedAt) seeds.drop();
    const kept = panes.filter(x => x.ready);
    panes = kept.some(x => x.key === key) ? kept.filter(x => x.key === key) : [...kept, { key, route: r, ready: false }];
  });
  // A pane shows at most `VIEW_WAIT_MS` after it is made, its data in or
  // not: its parts then show their placeholders where data is to come.
  const waiting = $derived(panes.find(x => !x.ready)?.key ?? null);
  $effect(() => { const key = waiting; if (key) return after(VIEW_WAIT_MS, () => paneReady(key)); });
  /** The pane `key` has its first data: it takes the shown one's place, unless the address has moved on since. */
  function paneReady(key: string) {
    if (gone || key !== want || panes.some(x => x.key === key && x.ready)) return;
    panes = panes.filter(x => x.key === key).map(x => ({ ...x, ready: true }));
    seeds.drop();
    void p.onready?.();
  }
  // A page that shows why it cannot show the clax is ready with it.
  $effect(() => { if (error) void p.onready?.(); });
  onDestroy(() => { gone = true; });
</script>

<svelte:window onpopstate={popped} />

<div class="insp">
  <!-- The heading is written once, with the clax or the line saying why it cannot show. -->
  {#if artifact || error}
    <header class="ih">
      <h2>Inspect{#if artifact}<span class="it">{artifact.title}</span>{/if}</h2>
      {#if route && artifact}<a class="iback" href={`/a/${encodeURIComponent(route.id)}`}>Open the clax</a>{/if}
    </header>
  {/if}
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
    {#each panes as pn (pn.key)}
      <div class={pn.ready ? "ipart" : "ipart iheld"} role="tabpanel" aria-label={TABS.find(t => t.id === pn.route.tab)?.label} aria-hidden={pn.ready ? undefined : "true"}>
        <InspectPane route={pn.route} want={route} {artifact} {versions} {seeds} {go} onready={() => paneReady(pn.key)} />
      </div>
    {/each}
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
  /* A view getting its first data: laid out, unseen and with no height, until it takes the shown one's place. */
  .ipart.iheld { height: 0; overflow: hidden; visibility: hidden; }
  :global(.insp .inone) { color: var(--muted); font-size: 13.5px; padding: 24px 0; }
  :global(.insp h3) { margin: 18px 0 8px; font-size: 15px; }
  :global(.insp .ierr) { color: var(--danger); font-size: 13px; }
  /* What a view shows where its data is still to come, once it has waited
     `VIEW_WAIT_MS`: lines in its place, and a status for assistive technology. */
  :global(.insp .isk) { display: grid; gap: 10px; padding: 12px 0; }
  :global(.insp .isk > span) { height: 14px; border-radius: var(--radius-sm); background: var(--hover); }
  :global(.insp .isk > span:nth-child(3)) { width: 72%; }
  :global(.insp .vh) { position: absolute; width: 1px; height: 1px; margin: 0; overflow: hidden; clip-path: inset(50%); white-space: nowrap; }
</style>
