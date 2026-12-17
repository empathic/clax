<svelte:options css="injected" />

<script lang="ts">
  // The Inspect page's Data: the clax's documents by collection. The collections are listed with their counts where
  // the viewer may list them (`GET …/docs:collections`, the owner's); a
  // collection open (`c` in the address) shows its documents the viewer
  // may read (`GET …/docs`), a page at a time, each its path, version and
  // data as JSON text. A route that refuses the viewer shows
  // nothing, and nothing says what exists. Read-only. It holds its pane's
  // reveal until the collections and the open collection's first page are
  // on screen, read from the page's bootstrap block (`seeds`) where it has
  // them; `pick` is the collection the page is moving to, marked at once.
  import { shownText } from "../caps/shown-text";
  import { holdReveal } from "../settings/first-data";
  import { type Seeds, collections, docs } from "./api";
  import { type Doc, docText } from "./model";
  import InspectWait from "./InspectWait.svelte";

  let { id, collection, pick = collection, seeds = null, onCollection }: { id: string; collection: string | null; pick?: string | null; seeds?: Seeds | null; onCollection(c: string | null): void } = $props();
  let loaded = $state(false);
  let error = $state<string | null>(null);
  let cols = $state<Awaited<ReturnType<typeof collections>>>(null);
  const listed = holdReveal();
  // svelte-ignore state_referenced_locally
  const paged = collection ? holdReveal() : () => {};
  $effect(() => {
    let gone = false;
    void collections(id, seeds).then(c => { if (gone) return; cols = c; loaded = true; listed(); }, (e: unknown) => { if (!gone) { error = `This part could not load: ${e instanceof Error ? e.message : String(e)}`; loaded = true; listed(); } });
    return () => { gone = true; };
  });

  // The open collection's documents, a page at a time.
  let list = $state<Doc[]>([]);
  let next = $state<string | null>(null);
  let reading = $state(false);
  let refused = $state(false);
  let docError = $state<string | null>(null);
  let token = 0;
  async function page(c: string, cursor: string | null) {
    const mine = ++token;
    reading = true; docError = null;
    try {
      const p = await docs(id, c, cursor, seeds);
      if (mine !== token) return;
      if (!p) { refused = true; return; }
      list = cursor ? [...list, ...p.docs] : p.docs;
      next = p.next_cursor;
    } catch (e) {
      if (mine === token) docError = `The documents could not load: ${e instanceof Error ? e.message : String(e)}`;
    } finally {
      if (mine === token) { reading = false; paged(); }
    }
  }
  $effect(() => {
    const c = collection;
    list = []; next = null; refused = false; docError = null;
    if (c) void page(c, null);
  });
  const nothing = $derived(!cols?.collections.length && !collection);
</script>

{#if !loaded}
  <InspectWait />
{:else if error}
  <p class="ierr" role="alert">{error}</p>
{:else if nothing}
  <p class="inone">Nothing to show here.</p>
{:else}
  {#if cols?.collections.length}
    <h3>Documents</h3>
    <ul class="icols" aria-label="Collections">
      {#each cols.collections as c (c.path)}
        <li><button type="button" class="ghost" aria-pressed={c.path === pick} onclick={() => onCollection(c.path === pick ? null : c.path)}><code>{shownText(c.path)}</code><small>{c.count} {c.count === 1 ? "document" : "documents"}</small></button></li>
      {/each}
    </ul>
  {/if}
  {#if collection}
    <h3>In <code>{shownText(collection)}</code></h3>
    {#if docError}<p class="ierr" role="alert">{docError}</p>{/if}
    {#if !refused}
      <ul class="idocs" aria-label="Documents">
        {#each list as d (d.path)}
          <li><details><summary><code>{shownText(d.path)}</code><small>v{d.version}</small></summary><pre>{shownText(docText(d.data))}</pre></details></li>
        {:else}
          {#if reading}<li><InspectWait /></li>{:else if !docError}<li class="inone">Nothing to show here.</li>{/if}
        {/each}
      </ul>
      {#if next}<button type="button" class="imore" disabled={reading} aria-busy={reading ? "true" : undefined} onclick={() => void page(collection!, next)}>More</button>{/if}
    {:else}
      <p class="inone">Nothing to show here.</p>
    {/if}
  {/if}
{/if}

<style>
  .icols { list-style: none; margin: 0; padding: 0; display: flex; flex-wrap: wrap; gap: 6px; }
  .icols button { display: inline-flex; gap: 8px; align-items: baseline; border: 1px solid var(--border); }
  .icols button[aria-pressed="true"] { background: var(--accent-tint); border-color: var(--accent); }
  .icols code, .idocs code, h3 code { font: 13px var(--mono); overflow-wrap: anywhere; }
  small { color: var(--muted); font-size: 12px; margin-left: 8px; }
  .idocs { list-style: none; margin: 0; padding: 0; display: grid; gap: 6px; }
  .idocs details { border: 1px solid var(--border); border-radius: var(--radius-sm); background: var(--card); }
  .idocs summary { cursor: pointer; padding: 6px 10px; }
  .idocs pre { margin: 0 10px 8px; padding: 6px 8px; font: 12px/1.5 var(--mono); background: var(--hover); border-radius: var(--radius-xs); white-space: pre-wrap; overflow-wrap: anywhere; max-height: 320px; overflow: auto; }
  .imore { margin-top: 8px; }
</style>
