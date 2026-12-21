<svelte:options css="injected" />

<script lang="ts">
  // The version menu's panel (spec §8): the versions newest first, as a
  // changelog, with Changeling-style clickable label chips, a searchable
  // include/exclude Tag filter bar, and inline tag editing for callers with
  // `mayEdit`. Escape cancels an open inline tag editor first, then closes the
  // filter picker, then closes the panel.
  import { tick } from "svelte";
  import { fromStore } from "svelte/store";
  import { type RowInput, excerpt, versionRows } from "../view/version-rows";
  import { loadMarkdown } from "../view/md-load.svelte";
  import { addVersionTag, removeVersionTag, versionTagError } from "../view/version-tags-api";
  import {
    NO_VERSION_TAG_FILTER,
    filterVersionRows,
    isTagFilterActive,
    tagChoiceOf,
    toggleTagExclude,
    toggleTagInclude,
    versionFilterSummary,
    versionTagOptions,
    type VersionTagFilter,
  } from "../view/version-tag-filter";
  import VersionFilterBar from "./VersionFilterBar.svelte";
  import VersionTagChip from "./VersionTagChip.svelte";

  /** Tags shown per version row before "+N" (Changeling LabelList pattern). */
  const ROW_TAGS = 4;

  let { input, hrefFor, onChoose, onClose }: {
    input: RowInput;
    hrefFor(n: number): string;
    onChoose(n: number): void;
    onClose(): void;
  } = $props();
  // svelte-ignore state_referenced_locally
  const ctlView = input.ctl ? fromStore(input.ctl.state) : null;
  const ctlState = $derived(ctlView?.current ?? null);
  // Keep one version list (`input.versions` from `s.data.versions`); layer only
  // live per-version tag overrides (`s.tags.versionTags`) on top.
  const effectiveInput = $derived(
    ctlState?.tags?.versionTags
      ? { ...input, versionTags: { ...input.versionTags, ...ctlState.tags.versionTags } }
      : input,
  );
  const allRows = $derived(versionRows(effectiveInput));
  const artifactId = $derived(input.artifactId ?? input.ctl?.id);
  const canEdit = $derived(!!((input.mayEdit ?? (!!ctlState?.data?.artifact.may_edit && !ctlState?.deleted)) && artifactId));
  const noun = $derived(input.live ? "snapshot" : "version");

  // Version tag filter state (Changeling DashFilterBar + LabelChip contract).
  let tagFilter = $state<VersionTagFilter>(NO_VERSION_TAG_FILTER);
  let filterOpen = $state(false);
  let expandedRows: Record<number, boolean> = $state({});

  const filtered = $derived(isTagFilterActive(tagFilter));
  const hasAnyTags = $derived(allRows.some(r => r.tags.length > 0) || filtered);
  const filterOptions = $derived(versionTagOptions(allRows, tagFilter));
  const rows = $derived(filterVersionRows(allRows, tagFilter));
  const filterSummary = $derived(versionFilterSummary(rows.length, allRows.length, filtered, noun));

  function applyVersionTags(n: number, tags: string[], ticket?: number) {
    if (input.onVersionTags) { input.onVersionTags(n, tags); return; }
    const ctl = input.ctl;
    if (!ctl || ctl.disposed) return;
    const s = ctl.state.get();
    const base: Record<number, string[]> = { ...s.tags?.versionTags };
    for (const v of s.data?.versions ?? input.versions) {
      if (!(v.n in base)) base[v.n] = v.tags ?? [];
    }
    base[n] = tags;
    ctl.setTags(ticket ?? ctl.tagTicket(), {
      tags: s.tags?.tags ?? s.data?.artifact.tags ?? [],
      may: s.tags?.may ?? !!s.data?.artifact.may_tag,
      versionTags: base,
    });
  }

  // The addressed threads' titles show their first comments as text (`excerpt`).
  void loadMarkdown();
  const byId = $derived(new Map(input.threads.map(t => [t.id, t])));
  let panel: HTMLDivElement | undefined = $state();
  let filterBar: { close(refocus: boolean): void } | undefined = $state();
  let editing: number | null = $state(null);
  let draft = $state("");
  let tagInput: HTMLInputElement | undefined = $state();
  let busy: Record<number, boolean> = $state({});
  let errors: Record<number, string> = $state({});

  $effect(() => { panel?.querySelector<HTMLElement>("a[aria-current=page]")?.focus(); });
  $effect(() => { if (editing !== null) tagInput?.focus(); });

  function choose(e: MouseEvent, n: number) {
    // A plain click moves through the controller, as the select did; a
    // modified click keeps the link's own behaviour (a new tab).
    if (e.metaKey || e.ctrlKey || e.shiftKey || e.altKey || e.button !== 0) return;
    e.preventDefault();
    onChoose(n);
  }
  function outside(e: PointerEvent) { if (panel && !panel.contains(e.target as Node) && !(e.target as Element).closest?.(".vbtn")) onClose(); }

  function pickTag(tag: string, not: boolean) {
    tagFilter = (not ? toggleTagExclude : toggleTagInclude)(tagFilter, tag);
  }

  function focusRowControl(n: number, preferredSelector?: string) {
    void tick().then(() => {
      const container = panel?.querySelector<HTMLElement>(`[data-version-tags='${n}']`);
      const target =
        (preferredSelector ? container?.querySelector<HTMLElement>(preferredSelector) : null)
        ?? container?.querySelector<HTMLElement>(".vtag-add")
        ?? container?.closest("li")?.querySelector<HTMLElement>("a");
      target?.focus();
    });
  }

  function startEdit(n: number) {
    editing = n;
    draft = "";
    const nextErr = { ...errors };
    delete nextErr[n];
    errors = nextErr;
  }

  function cancelEdit(refocus = false) {
    const prev = editing;
    if (prev !== null) {
      const nextErr = { ...errors };
      delete nextErr[prev];
      errors = nextErr;
    }
    editing = null;
    draft = "";
    if (refocus && prev !== null) focusRowControl(prev, ".vtag-add");
  }

  async function submitTag(e: SubmitEvent, n: number) {
    e.preventDefault();
    if (!artifactId || busy[n]) return;
    const raw = draft.trim();
    if (!raw) {
      errors = { ...errors, [n]: "Enter a tag name." };
      tagInput?.focus();
      return;
    }
    busy = { ...busy, [n]: true };
    const nextErr = { ...errors };
    delete nextErr[n];
    errors = nextErr;
    // Take the ticket before the request so a concurrent SSE refetch is never dropped.
    const ticket = input.ctl?.tagTicket();
    try {
      const tags = await addVersionTag(artifactId, n, raw);
      applyVersionTags(n, tags, ticket);
      draft = "";
      editing = null;
      focusRowControl(n, ".vtag-add");
    } catch (err) {
      errors = { ...errors, [n]: versionTagError(err) };
      void tick().then(() => tagInput?.focus());
    } finally {
      const nextBusy = { ...busy };
      delete nextBusy[n];
      busy = nextBusy;
    }
  }

  async function removeTag(n: number, tag: string, index: number) {
    if (!artifactId || busy[n]) return;
    busy = { ...busy, [n]: true };
    const nextErr = { ...errors };
    delete nextErr[n];
    errors = nextErr;
    const ticket = input.ctl?.tagTicket();
    try {
      const tags = await removeVersionTag(artifactId, n, tag);
      applyVersionTags(n, tags, ticket);
      void tick().then(() => {
        const container = panel?.querySelector<HTMLElement>(`[data-version-tags='${n}']`);
        const removes = [...(container?.querySelectorAll<HTMLElement>(".vchip-x") ?? [])];
        const next = removes[Math.min(index, removes.length - 1)] ?? container?.querySelector<HTMLElement>(".vtag-add") ?? container?.closest("li")?.querySelector<HTMLElement>("a");
        next?.focus();
      });
    } catch (err) {
      errors = { ...errors, [n]: versionTagError(err) };
    } finally {
      const nextBusy = { ...busy };
      delete nextBusy[n];
      busy = nextBusy;
    }
  }

  function panelKey(e: KeyboardEvent) {
    if (e.key !== "Escape") return;
    e.preventDefault();
    e.stopPropagation();
    if (editing !== null) cancelEdit(true);
    else if (filterOpen) filterBar?.close(true);
    else onClose();
  }
</script>

<svelte:window onpointerdown={outside} />

<div class="vmenu" role="dialog" aria-label={input.live ? "Snapshots" : "Versions"} tabindex="-1" bind:this={panel} onkeydown={panelKey}>
  {#if hasAnyTags}
    <VersionFilterBar
      bind:this={filterBar}
      bind:open={filterOpen}
      filter={tagFilter}
      options={filterOptions}
      shown={rows.length}
      total={allRows.length}
      {noun}
      summary={filterSummary}
      onchange={next => { tagFilter = next; }}
    />
  {/if}

  {#if rows.length === 0 && filtered}
    <div class="vempty">
      <p>No {noun}s match the active tag filter.</p>
      <button type="button" class="vempty-clear" onclick={() => { tagFilter = NO_VERSION_TAG_FILTER; void tick().then(() => panel?.querySelector<HTMLElement>(".vf-facet")?.focus()); }}>Clear filter</button>
    </div>
  {:else}
    <ol>
      {#each rows as r (r.n)}
        {@const showAll = !!expandedRows[r.n] || editing === r.n}
        {@const shownTags = showAll ? r.tags : r.tags.slice(0, ROW_TAGS)}
        {@const hiddenTags = showAll ? [] : r.tags.slice(ROW_TAGS)}
        <li class={["vrow", r.current && "cur"]}>
          <a href={hrefFor(r.n)} aria-current={r.current ? "page" : undefined} onclick={e => choose(e, r.n)}>
            <span class="g">v{r.n}</span>
            <span class="h">{r.who}{#if r.label} · {r.label}{/if}<small>{r.when}{r.latest ? " · latest" : ""}</small></span>
            {#if r.chips.length}<span class="cl">{#each r.chips as c (c.id)}<span class={["pc", c.open && "open"]} title={byId.get(c.id) ? excerpt(byId.get(c.id)!) : undefined}><i>{c.n ?? "•"}</i></span>{/each}</span>{/if}
            {#if r.did}<span class="cl">{r.did}</span>{/if}
            {#if r.note}<span class="cl note">{r.note}</span>{/if}
          </a>
          {#if r.tags.length > 0 || canEdit}
            <div class="vtags" data-version-tags={r.n} role="list" aria-label={`Tags on v${r.n}`}>
              {#each shownTags as tag, idx (tag)}
                {@const choice = tagChoiceOf(tagFilter, tag)}
                <span role="listitem" class="vtag-item">
                  <VersionTagChip
                    {tag}
                    version={r.n}
                    active={choice === "in"}
                    excluded={choice === "out"}
                    busy={!!busy[r.n]}
                    onpick={pickTag}
                    onremove={canEdit ? () => void removeTag(r.n, tag, idx) : undefined}
                  />
                </span>
              {/each}
              {#if hiddenTags.length > 0}
                <span role="listitem" class="vtag-item">
                  <button
                    type="button"
                    class="vtag-more"
                    title={hiddenTags.join(", ")}
                    aria-label={`Show ${hiddenTags.length} more tag${hiddenTags.length === 1 ? "" : "s"} on v${r.n}`}
                    onclick={e => {
                      e.preventDefault();
                      e.stopPropagation();
                      expandedRows = { ...expandedRows, [r.n]: true };
                    }}
                  >+{hiddenTags.length}</button>
                </span>
              {/if}
              {#if canEdit}
                {#if editing === r.n}
                  <form class="vtag-form" onsubmit={e => void submitTag(e, r.n)}>
                    <input
                      type="text"
                      class="vtag-in"
                      maxlength="64"
                      placeholder="Add tag…"
                      aria-label={`Add tag to v${r.n}`}
                      readonly={!!busy[r.n]}
                      aria-busy={!!busy[r.n]}
                      bind:this={tagInput}
                      bind:value={draft}
                      onkeydown={e => { if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); cancelEdit(true); } }}
                    />
                  </form>
                {:else}
                  <button type="button" class="vtag-add" disabled={!!busy[r.n]} aria-label={`Add tag to v${r.n}`} onclick={() => startEdit(r.n)}>+ Tag</button>
                {/if}
              {/if}
              {#if errors[r.n]}<p class="vtag-err" role="alert">{errors[r.n]}</p>{/if}
            </div>
          {/if}
        </li>
      {/each}
    </ol>
  {/if}
</div>

<!-- The panel's styles travel with its lazy chunk. -->
<style>
  :global {
    .vmenu { position: absolute; right: 0; top: calc(100% + 8px); z-index: 20; width: 440px; max-height: 70vh; overflow: auto; background: var(--raised); border: 1px solid var(--border-hover); border-radius: var(--radius); box-shadow: var(--elev-lg); padding: 0 0 6px; }
    .vmenu ol { list-style: none; margin: 0; padding: 0; }
    .vrow { border-bottom: 1px solid var(--border); }
    .vrow:last-child { border-bottom: 0; }
    .vrow.cur { background: var(--accent-tint); }
    .vrow a { display: grid; grid-template-columns: 48px 1fr; gap: 2px 10px; padding: 9px 16px; }
    .vrow a:hover, .vrow a:focus-visible { background: var(--hover); outline: none; }
    .vrow .g { font-size: 18px; line-height: 1.1; grid-row: span 4; font-variant-numeric: tabular-nums; }
    .vrow.cur .g { color: var(--agent-ink); }
    .vrow .h { font: 600 14px var(--font); } .vrow .h small { font: 400 12px var(--font); color: var(--muted); margin-left: 6px; }
    .vrow .cl { display: flex; flex-wrap: wrap; gap: 4px 10px; font-size: 12px; color: var(--muted); align-items: center; }
    .vtags { display: flex; flex-wrap: wrap; align-items: center; gap: 4px 5px; padding: 0 16px 9px 74px; }
    .vtag-item { display: inline-flex; min-width: 0; }
    .vtag-more { all: unset; cursor: pointer; padding: 0 4px; color: var(--muted); font: 500 11px/20px var(--font); border-radius: 4px; }
    .vtag-more:hover, .vtag-more:focus-visible { color: var(--fg); background: var(--hover); outline: none; }
    .vtag-more:focus-visible { outline: 2px solid var(--focus); outline-offset: 1px; }
    .vtag-add { all: unset; cursor: pointer; font: 500 11px/18px var(--font); padding: 0 7px; border-radius: 30px; border: 1px dashed var(--border-hover); color: var(--muted); }
    .vtag-add:hover, .vtag-add:focus-visible { color: var(--fg); border-color: var(--fg); outline: none; }
    .vtag-add:focus-visible { outline: 2px solid var(--focus); outline-offset: 1px; }
    .vtag-add:disabled { opacity: 0.5; cursor: default; }
    .vtag-form { display: inline-flex; align-items: center; }
    .vtag-in { font: 400 11px/18px var(--font); height: 20px; width: 112px; padding: 0 7px; border-radius: 30px; border: 1px solid var(--border-hover); background: var(--card); color: var(--fg); }
    .vtag-in:focus { outline: none; border-color: var(--focus); }
    .vtag-in[readonly] { opacity: 0.65; }
    .vtag-err { flex-basis: 100%; margin: 2px 0 0; font: 400 11px/1.35 var(--font); color: var(--danger, #c62828); }
    .vempty { padding: 18px 16px; text-align: center; color: var(--muted); font: 400 12.5px/1.5 var(--font); }
    .vempty p { margin: 0 0 8px; }
    .vmenu .vempty .vempty-clear { min-height: 0; border: 1px solid var(--border-hover); border-radius: 6px; padding: 4px 10px; background: var(--card); color: var(--fg); font: 500 12px/1.3 var(--font); cursor: pointer; }
    .vmenu .vempty .vempty-clear:hover { background: var(--hover); border-color: var(--accent); }
    .pc i { font-style: normal; display: inline-block; width: 17px; height: 17px; border-radius: 50%; font: 600 10px/17px var(--font); text-align: center; background: var(--card); color: var(--fg); box-shadow: inset 0 0 0 1.5px var(--agent); }
    .pc.open i { box-shadow: inset 0 0 0 1.5px var(--you); }
    @media (max-width: 700px) { .vmenu { position: fixed; left: 0; right: 0; top: 56px; bottom: 52px; width: auto; max-height: none; box-shadow: none; border-width: 1px 0 0; border-radius: 0; } }
  }
</style>
