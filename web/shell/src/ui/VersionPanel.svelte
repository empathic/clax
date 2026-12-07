<svelte:options css="injected" />

<script lang="ts">
  // The version menu's panel (spec §8): the versions newest first, as a
  // changelog, with lightweight per-version tag chips and inline tag editing
  // for callers with `mayEdit`. Escape cancels an open inline tag editor
  // first, then closes the panel.
  import { fromStore } from "svelte/store";
  import { type RowInput, excerpt, versionRows } from "../view/version-rows";
  import { loadMarkdown } from "../view/md-load.svelte";
  import { addVersionTag, removeVersionTag, versionTagError } from "../view/version-tags-api";

  let { input, hrefFor, onChoose, onClose }: {
    input: RowInput;
    hrefFor(n: number): string;
    onChoose(n: number): void;
    onClose(): void;
  } = $props();
  // svelte-ignore state_referenced_locally
  const ctlView = input.ctl ? fromStore(input.ctl.state) : null;
  const ctlState = $derived(ctlView?.current ?? null);
  const effectiveInput = $derived(ctlState?.tags?.versions ? { ...input, versions: ctlState.tags.versions } : input);
  const rows = $derived(versionRows(effectiveInput));
  const artifactId = $derived(input.artifactId ?? input.ctl?.id);
  const canEdit = $derived(!!((input.mayEdit ?? (!!ctlState?.data?.artifact.may_edit && !ctlState?.deleted)) && artifactId));
  function applyVersionTags(n: number, tags: string[]) {
    if (input.onVersionTags) { input.onVersionTags(n, tags); return; }
    const ctl = input.ctl;
    if (!ctl) return;
    const s = ctl.state.get();
    const base = s.tags?.versions ?? s.data?.versions ?? input.versions;
    ctl.setTags(ctl.tagTicket(), {
      tags: s.tags?.tags ?? s.data?.artifact.tags ?? [],
      may: s.tags?.may ?? !!s.data?.artifact.may_tag,
      versions: base.map(v => (v.n === n ? { ...v, tags } : v)),
    });
  }
  // The addressed threads' titles show their first comments as text (`excerpt`).
  void loadMarkdown();
  const byId = $derived(new Map(input.threads.map(t => [t.id, t])));
  let panel: HTMLDivElement | undefined = $state();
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
    if (e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
    e.preventDefault();
    onChoose(n);
  }
  function outside(e: PointerEvent) { if (panel && !panel.contains(e.target as Node) && !(e.target as Element).closest?.(".vbtn")) onClose(); }

  function startEdit(n: number) {
    editing = n;
    draft = "";
    const nextErr = { ...errors };
    delete nextErr[n];
    errors = nextErr;
  }

  function cancelEdit() {
    if (editing !== null) {
      const nextErr = { ...errors };
      delete nextErr[editing];
      errors = nextErr;
    }
    editing = null;
    draft = "";
  }

  async function submitTag(e: SubmitEvent, n: number) {
    e.preventDefault();
    if (!artifactId || busy[n]) return;
    const raw = draft.trim();
    if (!raw) {
      errors = { ...errors, [n]: "Enter a tag name." };
      return;
    }
    busy = { ...busy, [n]: true };
    const cleared = { ...errors };
    delete cleared[n];
    errors = cleared;
    try {
      const tags = await addVersionTag(artifactId, n, raw);
      applyVersionTags(n, tags);
      draft = "";
      editing = null;
    } catch (err) {
      errors = { ...errors, [n]: versionTagError(err) };
    } finally {
      const nextBusy = { ...busy };
      delete nextBusy[n];
      busy = nextBusy;
    }
  }

  async function removeTag(n: number, tag: string) {
    if (!artifactId || busy[n]) return;
    busy = { ...busy, [n]: true };
    const cleared = { ...errors };
    delete cleared[n];
    errors = cleared;
    try {
      const tags = await removeVersionTag(artifactId, n, tag);
      applyVersionTags(n, tags);
    } catch (err) {
      errors = { ...errors, [n]: versionTagError(err) };
    } finally {
      const nextBusy = { ...busy };
      delete nextBusy[n];
      busy = nextBusy;
    }
  }
</script>

<svelte:window onpointerdown={outside} />
<!-- Escape closes the dialog (unless an inline tag editor consumes it first). -->
<!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
<div class="vmenu" role="dialog" aria-label={input.live ? "Snapshots" : "Versions"} tabindex="-1" bind:this={panel}
  onkeydown={e => { if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); onClose(); } }}>
  <ol>
    {#each rows as r (r.n)}
      <li class={["vrow", r.current && "cur"]}>
        <a href={hrefFor(r.n)} aria-current={r.current ? "page" : undefined} onclick={e => choose(e, r.n)}>
          <span class="g">v{r.n}</span>
          <span class="h">{r.who}<small>{r.when}{r.label ? ` · ${r.label}` : ""}</small></span>
          {#if r.chips.length}<span class="cl">Addressed {#each r.chips as c (c.id)}<span class={["pc", c.open && "open"]} title={byId.get(c.id) ? excerpt(byId.get(c.id)!) : undefined}><i>{c.n ?? "•"}</i></span>{/each}</span>{/if}
          {#if r.did}<span class="cl">{r.did}</span>{/if}
          {#if r.note}<span class="cl note">{r.note}</span>{/if}
        </a>
        {#if r.tags.length > 0 || canEdit}
          <div class="vtags" data-version-tags={r.n}>
            {#each r.tags as tag (tag)}
              <span class="vtag">
                <span>{tag}</span>
                {#if canEdit}
                  <button type="button" class="vtag-x" disabled={!!busy[r.n]} aria-label={`Remove tag ${tag} from v${r.n}`} onclick={() => void removeTag(r.n, tag)}>×</button>
                {/if}
              </span>
            {/each}
            {#if canEdit}
              {#if editing === r.n}
                <form class="vtag-form" onsubmit={e => void submitTag(e, r.n)}>
                  <input type="text" class="vtag-in" maxlength="64" placeholder="Add tag…" aria-label={`Add tag to v${r.n}`}
                    disabled={!!busy[r.n]} bind:this={tagInput} bind:value={draft}
                    onkeydown={e => { if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); cancelEdit(); } }} />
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
</div>

<!-- The panel's styles travel with its lazy chunk. -->
<style>
  :global {
    .vmenu { position: absolute; right: 0; top: calc(100% + 8px); z-index: 20; width: 440px; max-height: 70vh; overflow: auto; background: var(--raised); border: 1px solid var(--border-hover); border-radius: var(--radius); box-shadow: var(--elev-lg); padding: 6px 0; }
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
    .vtags { display: flex; flex-wrap: wrap; align-items: center; gap: 5px 6px; padding: 0 16px 9px 74px; }
    .vtag { display: inline-flex; align-items: center; gap: 3px; font: 500 11px/18px var(--font); padding: 0 7px; border-radius: 999px; background: var(--card); border: 1px solid var(--border); color: var(--fg); max-width: 100%; }
    .vtag span { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
    .vtag-x { all: unset; cursor: pointer; display: inline-flex; align-items: center; justify-content: center; width: 14px; height: 14px; margin-right: -3px; border-radius: 50%; font-size: 12px; line-height: 1; color: var(--muted); }
    .vtag-x:hover, .vtag-x:focus-visible { color: var(--fg); background: var(--hover); outline: none; }
    .vtag-x:disabled, .vtag-add:disabled { opacity: 0.5; cursor: default; }
    .vtag-add { all: unset; cursor: pointer; font: 500 11px/18px var(--font); padding: 0 7px; border-radius: 999px; border: 1px dashed var(--border-hover); color: var(--muted); }
    .vtag-add:hover, .vtag-add:focus-visible { color: var(--fg); border-color: var(--fg); outline: none; }
    .vtag-form { display: inline-flex; align-items: center; }
    .vtag-in { font: 400 11px/18px var(--font); height: 20px; width: 112px; padding: 0 7px; border-radius: 999px; border: 1px solid var(--border-hover); background: var(--card); color: var(--fg); }
    .vtag-in:focus { outline: none; border-color: var(--agent); }
    .vtag-err { flex-basis: 100%; margin: 2px 0 0; font: 400 11px/1.35 var(--font); color: var(--danger, #c62828); }
    .pc i { font-style: normal; display: inline-block; width: 17px; height: 17px; border-radius: 50%; font: 600 10px/17px var(--font); text-align: center; background: var(--card); color: var(--fg); box-shadow: inset 0 0 0 1.5px var(--agent); }
    .pc.open i { box-shadow: inset 0 0 0 1.5px var(--you); }
    @media (max-width: 700px) { .vmenu { position: fixed; left: 0; right: 0; top: 56px; bottom: 52px; width: auto; max-height: none; box-shadow: none; border-width: 1px 0 0; border-radius: 0; } }
  }
</style>
