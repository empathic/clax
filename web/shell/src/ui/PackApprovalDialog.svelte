<svelte:options css="injected" />
<script lang="ts">
  // The pack approval dialog: everything one pack asks to be approved for,
  // at the exact hash the current version carries (the Pack API reference,
  // 9.1): its state in plain words, what `needs` lets its library reach,
  // what this build knows of its tests (passed with the count, or
  // published anyway and by whom), its operations with the ones ClaxBot's thread runs may call ticked (the
  // route's default first), its agents with their model tier, the limits a
  // run of each may spend (and, given this Clax's `environment`, a tier it
  // has no model for or a limit above its own, which refuse a run) and
  // their words, what
  // changed since the hash approved last as a line diff, and every file the
  // approval keeps. Approve sends the version, the hash and the ticks shown;
  // the caller closes the dialog once the approval lands, and on a 409
  // passes the pack again as it now is with a `notice` that says it changed.
  // Every text of the pack is its author's: it is shown as text (never HTML
  // or Markdown), in full, each long one in a box that scrolls; characters
  // that reorder or hide text are shown by their code point. Without the
  // pack's files (`texts`) nothing can be shown, so nothing can be approved.
  // A modal as ApprovalDialog is: the rest of the document inert, Tab kept
  // inside, Escape or a click outside closes, and focus goes back where it
  // was. It opens at its top with focus on the dialog itself, which its
  // title names (as the shell's pages focus their heading): what it asks is
  // read before it is answered, and the first Tab reaches its first control.
  import { type PackEnvironment, type PackView, accessWords, approvalOf, defaultTicks, fileOrder, limitWords, needsLines, packAgents, refusedWords, shortHash, shownText, stateWords, testWords } from "../caps/pack-approval";
  import { dependsOnLines } from "../caps/pack-approval";
  import { untrack } from "svelte";
  import { lineDiff } from "./line-diff";
  import { inertOutside, trapTab } from "./modal";

  let { pack, version, title, busy, notice = null, environment = null, onApprove, onNotNow, onClose }: {
    pack: PackView; version: number; title: string; busy: boolean; notice?: string | null; environment?: PackEnvironment | null; onApprove(threadOps: string[]): void; onNotNow(): void; onClose(): void;
  } = $props();
  const back = document.activeElement as HTMLElement | null;
  let panel: HTMLElement | undefined = $state();
  const focus = (el: HTMLElement) => { el.focus({ preventScroll: true }); };
  const modal = (el: HTMLElement) => {
    const undo = inertOutside(el);
    return () => { undo(); if (back?.isConnected) back.focus?.(); };
  };
  function keydown(e: KeyboardEvent) {
    if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); onClose(); return; }
    if (panel) trapTab(e, panel);
  }
  // The ticks start at the route's default, and again for each new hash
  // shown; the same hash read again keeps them.
  const hash = $derived(pack.hash);
  let ticked = $derived.by(() => { void hash; return untrack(() => defaultTicks(pack)); });
  const tick = (name: string, on: boolean) => { ticked = on ? [...ticked.filter(n => n !== name), name] : ticked.filter(n => n !== name); };
  const ops = $derived(pack.operations ?? []);
  const texts = $derived(pack.texts);
  const agents = $derived(packAgents(texts));
  const since = $derived(pack.changes?.since ? approvalOf(pack, pack.changes.since) : null);
  const added = $derived(new Set(pack.changes?.since ? pack.changes.added : []));
  const day = (iso: string) => (Number.isNaN(Date.parse(iso)) ? iso : new Date(iso).toLocaleDateString("en-US", { month: "short", day: "numeric", year: "numeric", timeZone: "UTC" }));
  const mark = { same: "  ", del: "- ", add: "+ " } as const;
</script>

<!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
<div class="pack-backdrop" {@attach modal} onclick={e => { if (e.target === e.currentTarget) onClose(); }}>
  <!-- Escape closes the dialog; Tab cycles inside it. -->
  <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
  <div class="pack-panel" role="dialog" aria-modal="true" aria-labelledby="pack-title" aria-describedby="pack-state" tabindex="-1" bind:this={panel} {@attach focus} onkeydown={keydown} data-pack={pack.name}>
    <h2 id="pack-title">Let ClaxBot use the pack “{pack.name}” on “{title}”?</h2>
    <p class="sub">Version {version} carries it at <code class="hash" data-hash>{pack.hash}</code></p>
    {#if notice}<p class="notice" role="alert">{notice}</p>{/if}
    <p class="state" id="pack-state" data-state={pack.state}>{stateWords(pack)}</p>
    {#if testWords(pack)}<p class="tests" data-tests={pack.tests?.accepted ? "accepted" : (pack.tests?.status ?? "none")}>{testWords(pack)}</p>{/if}

    {#if !texts}
      <p class="muted">Clax could not read this pack's files here, so there is nothing to approve.</p>
    {:else}
      <section aria-labelledby="pack-needs">
        <h3 id="pack-needs">What its library reaches</h3>
        <ul class="plain">{#each needsLines(pack.needs) as l, i (i)}<li>{shownText(l)}</li>{/each}</ul>
      </section>

      {#if pack.depends_on?.length}
        <section aria-labelledby="pack-deps">
          <h3 id="pack-deps">Packs it calls</h3>
          <ul class="plain">{#each dependsOnLines(pack.depends_on) as l, i (i)}<li data-dep>{shownText(l)}</li>{/each}</ul>
        </section>
      {/if}

      <section aria-labelledby="pack-ops">
        <h3 id="pack-ops">Operations</h3>
        <p class="muted" data-ticks>Runs started from a comment thread may call the ticked ones, for anyone whose comment they answer. Reads that do not wait are ticked first; tick a write only if ClaxBot may make that change. The ticks do not limit the agents below.</p>
        <ul class="ops">
          {#each ops as op (op.name)}
            <li data-op={op.name}>
              {#if op.answered_by === "library"}
                <label><input type="checkbox" name="thread_op" value={op.name} checked={ticked.includes(op.name)} onchange={e => tick(op.name, e.currentTarget.checked)} /> <code>{op.name}</code> <span>{accessWords(op)}</span></label>
              {:else}
                <span class="noop"><code>{op.name}</code> <span>{accessWords(op)}; thread runs cannot call it</span></span>
              {/if}
            </li>
          {:else}
            <li class="muted">It declares no operation.</li>
          {/each}
        </ul>
      </section>

      {#if agents.length}
        <section aria-labelledby="pack-agents">
          <h3 id="pack-agents">Agents</h3>
          <p class="muted" data-agents-note>Anyone who may send this clax's threads to ClaxBot can start each agent below. It may call the operations shown for it, acting as that person under this clax's document rules and on their credits.</p>
          {#each agents as a (a.name)}
            <div class="agent" data-agent={a.name}>
              <p><strong>{a.name}</strong> <span class="muted">{a.model === null ? "tier not known" : `${a.model} tier`}; may call {a.allow.length ? a.allow.join(", ") : "nothing"}</span></p>
              {#if a.model !== null}<p class="limits" data-limits>{limitWords(a.limits)}</p>{/if}
              {#each refusedWords(a, environment) as r, i (i)}<p class="refused" data-refused>{r}</p>{/each}
              {#if a.words !== null}
                <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
                <pre class="text" tabindex="0" aria-label={`${a.name}'s words`}>{shownText(a.words)}</pre>
              {/if}
            </div>
          {/each}
        </section>
      {/if}

      <section aria-labelledby="pack-changes">
        <h3 id="pack-changes">What changed</h3>
        {#if !pack.changes?.since}
          <p class="muted">No other hash of this pack was approved before: every file below is new to you.</p>
        {:else}
          {@const c = pack.changes}
          <p class="muted">Since the hash approved{since ? ` on ${day(since.approved_at)}` : ""} ({shortHash(c.since ?? "")}){since?.withdrawn_at ? ", since withdrawn" : ""}.</p>
          {#if !c.added.length && !c.removed.length && !c.changed.length}<p class="muted">No file changed.</p>{/if}
          {#if c.added.length}<p>New files: {#each c.added as p, i (p)}{i ? ", " : ""}<code>{p}</code>{/each} (shown in full below)</p>{/if}
          {#if c.removed.length}<p>Removed files: {#each c.removed as p, i (p)}{i ? ", " : ""}<code>{p}</code>{/each}</p>{/if}
          {#each c.changed as ch (ch.path)}
            <h4><code>{ch.path}</code></h4>
            {#if texts[ch.path] !== undefined && texts[ch.path].length > ch.after.length}<p class="muted">The change is shown up to 64 KiB; the whole file is below.</p>{/if}
            <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
            <pre class="text diff" tabindex="0" aria-label={`Changes to ${ch.path}`} data-diff={ch.path}>{#each lineDiff(ch.before, ch.after) as l, i (i)}<span class={l.kind}>{mark[l.kind]}{shownText(l.text)}{"\n"}</span>{/each}</pre>
          {/each}
        {/if}
      </section>

      <section aria-labelledby="pack-files">
        <h3 id="pack-files">Files at this hash</h3>
        {#each fileOrder(Object.keys(texts)) as path (path)}
          <h4><code>{path}</code>{#if added.has(path)} <span class="new">new</span>{/if}</h4>
          <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
          <pre class="text" tabindex="0" aria-label={path} data-file={path}>{shownText(texts[path])}</pre>
        {/each}
      </section>
    {/if}

    <div class="foot">
      <button type="button" onclick={() => { onClose(); onNotNow(); }}>Not now</button>
      <button type="button" class="primary" disabled={busy || !texts} onclick={() => onApprove(ops.filter(o => ticked.includes(o.name)).map(o => o.name))}>Approve</button>
    </div>
  </div>
</div>

<style>
  .pack-backdrop { position: fixed; inset: 0; z-index: 40; background: var(--scrim); display: grid; place-items: center; padding: var(--gutter); }
  .pack-panel { background: var(--raised); border: 1px solid var(--border-hover); border-radius: var(--radius); box-shadow: var(--elev-lg); width: min(640px, 100%); max-height: calc(100dvh - 32px); overflow: auto; padding: 18px 20px 20px; font-size: 13px; }
  .pack-panel h2 { margin: 0 0 4px; font-size: 17px; overflow-wrap: anywhere; }
  .pack-panel:focus { outline: none; }
  .pack-panel h3 { margin: 16px 0 6px; font-size: 13px; font-weight: 600; }
  .pack-panel h4 { margin: 10px 0 4px; font-size: 12px; font-weight: 600; overflow-wrap: anywhere; }
  .pack-panel p { margin: 0 0 6px; overflow-wrap: anywhere; }
  .pack-panel .sub, .pack-panel .muted { color: var(--muted); }
  .pack-panel .sub { font-size: 12px; }
  .pack-panel code { font-family: var(--mono); font-size: 12px; overflow-wrap: anywhere; }
  .pack-panel .hash { user-select: all; }
  .pack-panel .notice { background: var(--danger-tint); border: 1px solid var(--danger); border-radius: var(--radius-sm); padding: 8px 10px; }
  .pack-panel .refused { color: var(--danger); }
  .pack-panel .state { font-weight: 600; }
  .pack-panel .tests { color: var(--muted); }
  .pack-panel ul { list-style: none; margin: 0; padding: 0; display: grid; gap: 6px; }
  .pack-panel .ops label, .pack-panel .noop { display: flex; flex-wrap: wrap; gap: 4px 6px; align-items: baseline; }
  .pack-panel .ops input { margin: 0; align-self: center; }
  .pack-panel .ops span span, .pack-panel .ops label span { color: var(--muted); }
  .pack-panel .agent { margin-bottom: 8px; }
  .pack-panel .new { font-family: var(--font); font-weight: 500; color: var(--tag-green-fg); background: var(--tag-green-bg); border-radius: var(--radius-xs); padding: 0 4px; }
  .pack-panel pre.text { margin: 0 0 6px; max-height: 240px; overflow: auto; background: var(--bg); border: 1px solid var(--border); border-radius: var(--radius-sm); padding: 8px 10px; font-family: var(--mono); font-size: 12px; line-height: 1.45; white-space: pre-wrap; overflow-wrap: anywhere; }
  .pack-panel pre.text:focus-visible { outline: 2px solid var(--focus); outline-offset: 1px; }
  .pack-panel .diff .add { background: var(--tag-green-bg); color: var(--tag-green-fg); }
  .pack-panel .diff .del { background: var(--tag-red-bg); color: var(--tag-red-fg); }
  .pack-panel .foot { margin-top: 16px; display: flex; gap: 8px; justify-content: flex-end; }
</style>
