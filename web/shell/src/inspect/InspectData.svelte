<svelte:options css="injected" />

<script lang="ts">
  // The Inspect page's Data: the clax's documents by collection, and its
  // long-lived states. The collections are listed with their counts where
  // the viewer may list them (`GET …/docs:collections`, the owner's); a
  // collection open (`c` in the address) shows its documents the viewer
  // may read (`GET …/docs`), a page at a time, each its path, version and
  // data as JSON text. The long-lived states (`GET …/kept`, for whoever may
  // start a run on them) show each state's name and its parts' names and
  // versions, never a value. A route that refuses the viewer shows
  // nothing, and nothing says what exists. Read-only.
  import { shownText } from "../caps/shown-text";
  import { collections, docs, kept } from "./api";
  import { type Doc, bytesText, docText } from "./model";

  let { id, collection, onCollection }: { id: string; collection: string | null; onCollection(c: string | null): void } = $props();
  let loaded = $state(false);
  let error = $state<string | null>(null);
  let cols = $state<Awaited<ReturnType<typeof collections>>>(null);
  let states = $state<Awaited<ReturnType<typeof kept>>>(null);
  $effect(() => {
    let gone = false;
    void Promise.all([collections(id), kept(id)]).then(([c, k]) => { if (gone) return; cols = c; states = k; loaded = true; }, e => { if (!gone) { error = `This part could not load: ${e instanceof Error ? e.message : String(e)}`; loaded = true; } });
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
      const p = await docs(id, c, cursor);
      if (mine !== token) return;
      if (!p) { refused = true; return; }
      list = cursor ? [...list, ...p.docs] : p.docs;
      next = p.next_cursor;
    } catch (e) {
      if (mine === token) docError = `The documents could not load: ${e instanceof Error ? e.message : String(e)}`;
    } finally {
      if (mine === token) reading = false;
    }
  }
  $effect(() => {
    const c = collection;
    list = []; next = null; refused = false; docError = null;
    if (c) void page(c, null);
  });
  const nothing = $derived(!cols?.collections.length && !states?.states.length && !collection);
</script>

{#if !loaded}
  <p class="inone">Loading…</p>
{:else if error}
  <p class="ierr" role="alert">{error}</p>
{:else if nothing}
  <p class="inone">Nothing to show here.</p>
{:else}
  {#if cols?.collections.length}
    <h3>Documents</h3>
    <ul class="icols" aria-label="Collections">
      {#each cols.collections as c (c.path)}
        <li><button type="button" class="ghost" aria-pressed={c.path === collection} onclick={() => onCollection(c.path === collection ? null : c.path)}><code>{shownText(c.path)}</code><small>{c.count} {c.count === 1 ? "document" : "documents"}</small></button></li>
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
          {#if !reading && !docError}<li class="inone">Nothing to show here.</li>{/if}
        {/each}
      </ul>
      {#if next}<button type="button" class="imore" disabled={reading} onclick={() => void page(collection!, next)}>{reading ? "Loading…" : "More"}</button>{/if}
    {:else}
      <p class="inone">Nothing to show here.</p>
    {/if}
  {/if}
  {#if states?.states.length}
    <h3>Long-lived states</h3>
    <ul class="ikept" aria-label="Long-lived states">
      {#each states.states as s (s.name)}
        <li>
          <p><strong>{shownText(s.name)}</strong><small>{bytesText(s.bytes)} · {s.parts.length} {s.parts.length === 1 ? "part" : "parts"}</small></p>
          <ul>{#each s.parts as part (part.part)}<li><code>{shownText(part.part)}</code> v{part.version}</li>{/each}</ul>
        </li>
      {/each}
    </ul>
  {/if}
{/if}

<style>
  .icols { list-style: none; margin: 0; padding: 0; display: flex; flex-wrap: wrap; gap: 6px; }
  .icols button { display: inline-flex; gap: 8px; align-items: baseline; border: 1px solid var(--border); }
  .icols button[aria-pressed="true"] { background: var(--accent-tint); border-color: var(--accent); }
  .icols code, .idocs code, .ikept code, h3 code { font: 13px var(--mono); overflow-wrap: anywhere; }
  small { color: var(--muted); font-size: 12px; margin-left: 8px; }
  .idocs { list-style: none; margin: 0; padding: 0; display: grid; gap: 6px; }
  .idocs details { border: 1px solid var(--border); border-radius: var(--radius-sm); background: var(--card); }
  .idocs summary { cursor: pointer; padding: 6px 10px; }
  .idocs pre { margin: 0 10px 8px; padding: 6px 8px; font: 12px/1.5 var(--mono); background: var(--hover); border-radius: var(--radius-xs); white-space: pre-wrap; overflow-wrap: anywhere; max-height: 320px; overflow: auto; }
  .imore { margin-top: 8px; }
  .ikept { list-style: none; margin: 0; padding: 0; display: grid; gap: 8px; }
  .ikept > li { border: 1px solid var(--border); border-radius: var(--radius-sm); background: var(--card); padding: 8px 12px; font-size: 13.5px; }
  .ikept p { margin: 0; overflow-wrap: anywhere; }
  .ikept ul { list-style: none; margin: 4px 0 0; padding: 0; display: grid; gap: 2px; font-size: 12.5px; color: var(--muted); }
</style>
