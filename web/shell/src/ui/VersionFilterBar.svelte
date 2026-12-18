<svelte:options css="injected" />

<script lang="ts">
  // Version-tag filter bar modeled on Changeling's `DashFilterBar`:
  // a `Tag` facet picker opening a searchable multi-select combobox/listbox
  // with include & exclude (`not`, Shift+Enter, Alt/Shift+click), live counts,
  // removable active filter chips (`Tag: release ×`, `Tag: not wip ×`), `Clear`,
  // keyboard focus restoration, and a polite live summary.
  import { tick } from "svelte";
  import {
    NO_VERSION_TAG_FILTER,
    activeTagCount,
    setTagChoice,
    tagFacetSummary,
    toggleTagExclude,
    toggleTagInclude,
    versionFilterChips,
    type VersionTagFilter,
    type VersionTagOption,
  } from "../view/version-tag-filter";

  interface Props {
    filter: VersionTagFilter;
    options: readonly VersionTagOption[];
    shown: number;
    total: number;
    /** Singular item noun for screen readers ("version" or "snapshot"). */
    noun?: string;
    /** Spoken summary when filtered ("Showing 2 of 5 versions"). */
    summary?: string;
    /** Controlled open state of the Tag picker so the parent panel layers Escape cleanly. */
    open?: boolean;
    onchange: (next: VersionTagFilter) => void;
  }
  let {
    filter,
    options,
    shown,
    total,
    noun = "version",
    summary = "",
    open = $bindable(false),
    onchange,
  }: Props = $props();

  const uid = $props.id();
  const count = $derived(activeTagCount(filter));
  const chips = $derived(versionFilterChips(filter, options));
  const said = $derived(tagFacetSummary(filter, options));

  let query = $state("");
  let at = $state(0);
  let pickerBtn = $state<HTMLButtonElement | undefined>();
  let searchInput = $state<HTMLInputElement | undefined>();
  let chipsList = $state<HTMLUListElement | undefined>();
  let panelEl = $state<HTMLDivElement | undefined>();

  const listed = $derived.by(() => {
    const q = query.trim().toLowerCase();
    return options.filter(o => !q || o.label.toLowerCase().includes(q));
  });
  const active = $derived(listed.length ? Math.min(at, listed.length - 1) : -1);
  const optionId = (i: number) => `${uid}-opt-${i}`;

  function toggleOpen() {
    if (open) {
      close(false);
      return;
    }
    open = true;
    query = "";
    at = 0;
    void tick().then(() => searchInput?.focus());
  }

  /** Closes the Tag picker, optionally returning focus to its button. */
  export function close(refocus: boolean) {
    if (refocus) pickerBtn?.focus();
    open = false;
  }

  function pick(o: VersionTagOption, not = false) {
    onchange((not ? toggleTagExclude : toggleTagInclude)(filter, o.value));
  }

  function listKey(e: KeyboardEvent) {
    const move = (to: number) => {
      e.preventDefault();
      if (!listed.length) return;
      at = (to + listed.length) % listed.length;
      void tick().then(() => document.getElementById(optionId(at))?.scrollIntoView?.({ block: "nearest" }));
    };
    if (e.key === "ArrowDown") move(active + 1);
    else if (e.key === "ArrowUp") move(active - 1);
    else if (e.key === "Home" && !query) move(0);
    else if (e.key === "End" && !query) move(listed.length - 1);
    else if (e.key === "Enter") {
      e.preventDefault();
      if (active >= 0) pick(listed[active], e.shiftKey);
    } else if (e.key === "Escape") {
      e.preventDefault();
      e.stopPropagation();
      close(true);
    }
  }

  function panelFocusOut(e: FocusEvent) {
    const to = e.relatedTarget as Node | null;
    if (to && !panelEl?.contains(to) && !pickerBtn?.contains(to)) close(false);
  }

  function removeChip(value: string, i: number) {
    onchange(setTagChoice(filter, value, null));
    void tick().then(() => {
      const left = [...(chipsList?.querySelectorAll<HTMLElement>(".vf-chip") ?? [])];
      (left[Math.min(i, left.length - 1)] ?? pickerBtn)?.focus();
    });
  }

  function clear() {
    open = false;
    onchange(NO_VERSION_TAG_FILTER);
    void tick().then(() => pickerBtn?.focus());
  }
</script>

<div class="vfilter" role="group" aria-label={`Filter ${noun}s by tag`}>
  <p class="vf-sr" role="status" aria-live="polite">{summary}</p>
  <div class="vf-row">
    <span class="vf-eyebrow" aria-hidden="true">Filter</span>
    <button
      type="button"
      class="vf-facet"
      class:on={count > 0}
      bind:this={pickerBtn}
      aria-haspopup="listbox"
      aria-expanded={open}
      aria-controls={open ? `${uid}-list` : undefined}
      aria-label={said}
      title={count ? said : undefined}
      onclick={toggleOpen}
    >Tag{#if count}<span class="vf-n" aria-hidden="true">{count}</span>{/if}<span class="vf-caret" aria-hidden="true"></span></button>
    {#if count > 0}
      <span class="vf-tally" aria-hidden="true">{shown} of {total}</span>
    {/if}
  </div>

  {#if open}
    <div class="vf-panel" bind:this={panelEl} role="group" aria-label="Filter by Tag" onfocusout={panelFocusOut}>
      <input
        type="text"
        class="vf-search"
        role="combobox"
        aria-label="Find in Tag"
        aria-expanded="true"
        aria-controls={`${uid}-list`}
        aria-autocomplete="list"
        aria-activedescendant={active >= 0 ? optionId(active) : undefined}
        aria-describedby={`${uid}-hint`}
        placeholder="Find tag…"
        autocomplete="off"
        spellcheck="false"
        bind:this={searchInput}
        bind:value={query}
        oninput={() => { at = 0; }}
        onkeydown={listKey}
      />
      <ul class="vf-list" role="listbox" id={`${uid}-list`} aria-label="Tag" aria-multiselectable="true">
        {#each listed as o, i (o.value)}
          <!-- Keyboard selection is driven from the combobox via aria-activedescendant. -->
          <!-- svelte-ignore a11y_click_events_have_key_events -->
          <li
            class="vf-option"
            class:active={i === active}
            class:excluded={o.excluded}
            role="option"
            id={optionId(i)}
            tabindex="-1"
            aria-selected={o.selected}
            onpointerdown={e => e.preventDefault()}
            onpointermove={() => { at = i; }}
            onclick={e => pick(o, e.altKey || e.shiftKey)}
          >
            <span class="vf-check" aria-hidden="true">{o.selected ? "✓" : o.excluded ? "✕" : ""}</span>
            <span class="vf-name">
              {#if o.colour}<span class="vf-dot" data-c={o.colour} aria-hidden="true"></span>{/if}
              {#if o.excluded}<span class="vf-not">not</span>{" "}{/if}{o.label}
            </span>
            <span class="vf-count" aria-hidden="true">{o.count}</span>
            <span class="vf-sr">, {o.count} {noun}{o.count === 1 ? "" : "s"}{o.excluded ? ", excluded" : ""}</span>
            <button
              type="button"
              class="vf-exclude"
              tabindex="-1"
              aria-hidden="true"
              aria-pressed={o.excluded}
              title={o.excluded ? `Stop excluding ${o.label}` : `Exclude ${o.label}`}
              onclick={e => {
                e.stopPropagation();
                pick(o, true);
              }}
            >not</button>
          </li>
        {:else}
          <li class="vf-none" role="presentation">{options.length ? "Nothing matches." : "No tags yet."}</li>
        {/each}
      </ul>
      <p class="vf-hint" id={`${uid}-hint`}>Enter or click includes; Shift+Enter or <span class="vf-hint-not">not</span> excludes.</p>
    </div>
  {/if}

  {#if chips.length}
    <ul class="vf-chips" bind:this={chipsList} role="list" aria-label="Active tag filters">
      {#each chips as c, i (`${c.excluded ? "-" : ""}${c.value}`)}
        <li>
          <button
            type="button"
            class="vf-chip"
            class:excluded={c.excluded}
            title="Remove this filter"
            aria-label={`Remove filter ${c.text}`}
            onclick={() => removeChip(c.value, i)}
          >
            {#if c.colour && !c.excluded}<span class="vf-dot" data-c={c.colour} aria-hidden="true"></span>{/if}
            <span class="vf-chip-facet">Tag:</span>
            {#if c.excluded}<span class="vf-chip-not">not</span> {c.name}{:else}{c.label}{/if}
            <span class="vf-chip-x" aria-hidden="true">×</span>
          </button>
        </li>
      {/each}
      <li>
        <button type="button" class="vf-clear" aria-label="Clear all tag filters" onclick={clear}>Clear</button>
      </li>
    </ul>
  {/if}
</div>

<style>
  .vfilter {
    padding: 8px 14px 9px;
    border-bottom: 1px solid var(--border);
    font: 400 12px/1.4 var(--font);
  }
  .vf-sr {
    position: absolute;
    width: 1px;
    height: 1px;
    margin: 0;
    overflow: hidden;
    clip-path: inset(50%);
    white-space: nowrap;
  }
  .vf-row {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 6px;
  }
  .vf-eyebrow {
    font-size: 10.5px;
    font-weight: 600;
    letter-spacing: 0.05em;
    text-transform: uppercase;
    color: var(--muted);
    margin-right: 2px;
  }
  div.vfilter button.vf-facet {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    min-height: 0;
    height: 24px;
    padding: 0 8px;
    border: 1px solid var(--border-hover);
    border-radius: 6px;
    background: var(--card);
    color: var(--fg);
    font: 500 12px/1 var(--font);
    cursor: pointer;
  }
  div.vfilter button.vf-facet:hover {
    background: var(--hover);
    border-color: var(--border-strong);
  }
  div.vfilter button.vf-facet:focus-visible {
    outline: 2px solid var(--focus);
    outline-offset: 1px;
  }
  div.vfilter button.vf-facet.on,
  div.vfilter button.vf-facet[aria-expanded="true"] {
    border-color: var(--accent);
  }
  .vf-n {
    min-width: 16px;
    padding: 0 4px;
    border-radius: 9px;
    background: var(--accent);
    color: var(--on-accent);
    font: 600 10.5px/15px ui-monospace, SFMono-Regular, Consolas, monospace;
    text-align: center;
  }
  .vf-caret {
    width: 5px;
    height: 5px;
    margin: -2px 1px 0 1px;
    border: solid var(--muted);
    border-width: 0 1.5px 1.5px 0;
    transform: rotate(45deg);
  }
  .vf-tally {
    margin-left: auto;
    color: var(--muted);
    font: 500 11px/1 ui-monospace, SFMono-Regular, Consolas, monospace;
    font-variant-numeric: tabular-nums;
  }

  .vf-panel {
    margin-top: 8px;
    padding: 6px;
    border: 1px solid var(--border-hover);
    border-radius: 8px;
    background: var(--card);
  }
  .vf-search {
    box-sizing: border-box;
    width: 100%;
    height: 28px;
    padding: 0 8px;
    border: 1px solid var(--border-hover);
    border-radius: 6px;
    background: var(--raised);
    color: var(--fg);
    font: 400 12.5px/1 var(--font);
  }
  .vf-search:focus {
    outline: none;
    border-color: var(--focus);
  }
  .vf-list {
    max-height: 196px;
    overflow: auto;
    margin: 6px 0 0;
    padding: 0;
    list-style: none;
  }
  .vf-option {
    display: grid;
    grid-template-columns: 14px minmax(0, 1fr) auto auto;
    align-items: center;
    gap: 6px;
    padding: 5px 7px;
    border-radius: 6px;
    font-size: 12.5px;
    cursor: pointer;
  }
  .vf-option.active {
    background: var(--hover);
  }
  .vf-option[aria-selected="true"] .vf-name,
  .vf-option.excluded .vf-name {
    font-weight: 600;
  }
  .vf-check {
    color: var(--accent-ink);
    font-size: 11.5px;
    text-align: center;
  }
  .vf-option.excluded .vf-check {
    color: var(--danger);
  }
  .vf-name {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    min-width: 0;
    overflow-wrap: anywhere;
  }
  .vf-dot {
    flex: none;
    width: 8px;
    height: 8px;
    border-radius: 50%;
    background: var(--dot, var(--muted));
  }
  .vf-dot[data-c="red"] { --dot: var(--tag-red-fg); }
  .vf-dot[data-c="orange"] { --dot: var(--tag-orange-fg); }
  .vf-dot[data-c="yellow"] { --dot: var(--tag-yellow-fg); }
  .vf-dot[data-c="green"] { --dot: var(--tag-green-fg); }
  .vf-dot[data-c="teal"] { --dot: var(--tag-teal-fg); }
  .vf-dot[data-c="blue"] { --dot: var(--tag-blue-fg); }
  .vf-dot[data-c="purple"] { --dot: var(--tag-purple-fg); }
  .vf-dot[data-c="pink"] { --dot: var(--tag-pink-fg); }
  .vf-dot[data-c="brown"] { --dot: var(--tag-brown-fg); }

  .vf-not,
  .vf-chip-not {
    color: var(--danger);
    font-weight: 600;
  }
  .vf-count {
    color: var(--muted);
    font: 400 11px/1 ui-monospace, SFMono-Regular, Consolas, monospace;
    font-variant-numeric: tabular-nums;
  }
  div.vfilter button.vf-exclude {
    min-height: 0;
    height: 18px;
    border: 1px solid var(--border-hover);
    border-radius: 4px;
    padding: 0 5px;
    background: transparent;
    color: var(--muted);
    font: 500 10.5px/16px var(--font);
    cursor: pointer;
  }
  div.vfilter button.vf-exclude:hover,
  div.vfilter button.vf-exclude[aria-pressed="true"] {
    border-color: var(--danger);
    color: var(--danger);
  }
  div.vfilter button.vf-exclude[aria-pressed="true"] {
    background: var(--danger-tint);
  }
  .vf-none {
    padding: 6px 7px;
    color: var(--muted);
    font-size: 12px;
  }
  .vf-hint {
    margin: 6px 2px 0;
    color: var(--muted);
    font-size: 11px;
  }
  .vf-hint-not {
    border: 1px solid var(--border-hover);
    border-radius: 4px;
    padding: 0 4px;
  }

  .vf-chips {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 5px;
    margin: 8px 0 0;
    padding: 0;
    list-style: none;
  }
  div.vfilter button.vf-chip {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    min-height: 0;
    max-width: 100%;
    padding: 2px 7px 2px 9px;
    border: 1px solid var(--border-hover);
    border-radius: 30px;
    background: var(--hover);
    color: var(--fg);
    font: 500 11.5px/1.4 var(--font);
    overflow-wrap: anywhere;
    text-align: left;
    cursor: pointer;
  }
  div.vfilter button.vf-chip:hover {
    background: var(--hover);
    border-color: var(--accent);
  }
  div.vfilter button.vf-chip:focus-visible {
    outline: 2px solid var(--focus);
    outline-offset: 1px;
  }
  div.vfilter button.vf-chip.excluded {
    border-color: var(--danger);
    background: var(--danger-tint);
  }
  .vf-chip-facet {
    color: var(--muted);
    font-weight: 400;
  }
  .vf-chip-x {
    margin-left: 1px;
    color: var(--muted);
    font-size: 13px;
    line-height: 1;
  }
  div.vfilter button.vf-chip:hover .vf-chip-x {
    color: var(--accent-ink);
  }
  div.vfilter button.vf-chip.excluded:hover .vf-chip-x {
    color: var(--danger);
  }
  div.vfilter button.vf-clear {
    min-height: 0;
    border: 0;
    background: none;
    padding: 2px 4px;
    color: var(--accent-ink);
    font: 500 11.5px/1.4 var(--font);
    text-decoration: underline;
    text-underline-offset: 2px;
    cursor: pointer;
  }
  div.vfilter button.vf-clear:hover {
    background: none;
    border-color: transparent;
  }
  div.vfilter button.vf-clear:focus-visible {
    outline: 2px solid var(--focus);
    outline-offset: 1px;
    border-radius: 4px;
  }
</style>
