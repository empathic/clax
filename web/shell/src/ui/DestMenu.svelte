<svelte:options css="injected" />

<script lang="ts">
  // Where a thread card's Send goes, chosen for that card: `@agent` (any
  // agent here: the first one free takes it), each agent the Send menu
  // lists (view/send-menu.ts `sendGroups`: ClaxBot's group, yours, then
  // other people's, saying who approves first), or no one. It takes the
  // focus as it opens (the checked item, else the first); the arrow keys,
  // Home and End move through it; Escape, or a choice, closes it and gives
  // the focus back to the button that opened it; Tab out of it closes it.
  import type { AgentView } from "../view/working-model";
  import { type AskFirsts, firstsVia, sendGroups } from "../view/send-menu";
  import { type Dest, destLabel } from "../view/card-model";
  import { agentLabel } from "../view/mention-model";

  let { agents, names, me, own = me, aid, threads, current, onChoose, onClose }: {
    agents: AgentView[]; names?: Map<string, string>; me?: string | null; own?: string | null; aid?: string; threads?: string[];
    /** The Send the button makes now. */
    current: Dest | null;
    onChoose(d: Dest): void; onClose(): void;
  } = $props();
  const ask: AskFirsts = firstsVia.ask ?? ((a, ts) =>
    fetch(`/api/artifacts/${encodeURIComponent(a)}/approves-first?threads=${ts.map(encodeURIComponent).join(",")}`)
      .then(r => (r.ok ? r.json() : null)).then(b => (Array.isArray(b?.approves_first) ? b.approves_first : null)));
  let firsts = $state<(string | null)[]>([]);
  $effect(() => {
    if (!aid || !threads?.length) return;
    let live = true;
    void ask(aid, threads).then(f => { if (live && f) firsts = f; }, () => {});
    return () => { live = false; };
  });
  const groups = $derived(sendGroups(agents, me, firsts, names));
  // Unheaded, and its agents untagged, when it lists only the viewer's own
  // agents, or only those a Send takes as its own (`own`), as the Send menu.
  const pool = $derived(groups.length === 1 && agents.every(a => !a.live || !a.person || a.person.public_id === own));
  const headed = $derived(groups.length > 1 || !(groups[0]?.mine || pool));
  const nameOf = (handle: string, shown: string) => { const a = agents.find(x => x.handle === handle); return a?.name && !a.builtin ? agentLabel(a.name) : shown; };
  const is = (d: Dest) => !!current && current.kind === d.kind && (d.kind !== "agent" || (current.kind === "agent" && current.handle === d.handle));
  let menu: HTMLElement | undefined = $state();
  const opener = document.activeElement instanceof HTMLElement ? document.activeElement : null;
  const items = () => [...(menu?.querySelectorAll<HTMLElement>('[role="menuitemradio"]') ?? [])];
  $effect(() => { const all = items(); (all.find(i => i.getAttribute("aria-checked") === "true") ?? all[0])?.focus(); });
  function close() { onClose(); opener?.focus(); }
  function pick(d: Dest) { onChoose(d); close(); }
  function key(e: KeyboardEvent) {
    const all = items();
    const at = all.indexOf(document.activeElement as HTMLElement);
    const to = e.key === "ArrowDown" ? (at + 1) % all.length : e.key === "ArrowUp" ? (at <= 0 ? all.length - 1 : at - 1) : e.key === "Home" ? 0 : e.key === "End" ? all.length - 1 : -1;
    if (to >= 0 && all.length) { e.preventDefault(); all[to].focus(); }
    else if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); close(); }
  }
  const out = (e: FocusEvent) => { const to = e.relatedTarget as Node | null; if (to && !menu?.parentElement?.contains(to)) onClose(); };
</script>

<!-- svelte-ignore a11y_interactive_supports_focus, a11y_click_events_have_key_events -->
<div class="send-menu dest-menu" role="menu" aria-label="Send it to" tabindex="-1" bind:this={menu} onkeydown={key} onfocusout={out} onclick={e => e.stopPropagation()}>
  <button type="button" role="menuitemradio" class="ghost" tabindex="-1" aria-checked={is({ kind: "any" })} onclick={() => pick({ kind: "any" })}
    ><span class="send-name">{destLabel({ kind: "any" })}</span><small class="send-line">Any agent on this clax: the first one free takes it</small></button>
  {#each groups as g (g.label)}
    <div role="group" aria-label={g.label}>
      {#if headed}<p class="send-group-h" aria-hidden="true">{g.label}</p>{/if}
      {#each g.agents as a (a.handle)}
        {@const v = agents.find(x => x.handle === a.handle)}
        {@const d = { kind: "agent" as const, handle: a.handle, name: v?.name ?? a.name, plain: v?.builtin || !v?.name }}
        <button type="button" role="menuitemradio" class="ghost" tabindex="-1" aria-checked={is(d)} aria-disabled={a.off || undefined} onclick={() => { if (!a.off) pick(d); }}
          ><span class="send-name">{nameOf(a.handle, a.name)}</span>{#if a.person && headed}{" "}<small class="send-person">{a.person}</small>{/if}{#if a.first}{" "}<small class="send-first">{a.first}</small>{/if}{#if a.line}<small class="send-line">{a.line}</small>{/if}</button>
      {/each}
    </div>
  {/each}
  <div role="group" aria-label="No one">
    <button type="button" role="menuitemradio" class="ghost" tabindex="-1" aria-checked={current?.kind === "none"} onclick={() => pick({ kind: "none" })}
      ><span class="send-name">No one</span><small class="send-line">Post the reply; send it later</small></button>
  </div>
</div>

<style>
  :global {
    .send-menu.dest-menu { position: absolute; right: 0; top: auto; bottom: calc(100% + 6px); z-index: 20; min-width: 220px; max-width: min(320px, calc(100vw - 32px)); max-height: 60vh; overflow: auto; background: var(--raised); border: 1px solid var(--border-hover); border-radius: var(--radius); box-shadow: var(--elev-lg); display: flex; flex-direction: column; padding: 4px 0; text-align: start; }
    .dest-menu [role="group"] { border-top: 1px solid var(--border); margin-top: 4px; padding-top: 4px; }
    .dest-menu .send-group-h { margin: 4px 12px 2px; font: 600 11.5px var(--font); color: var(--muted); }
    .dest-menu button { width: 100%; justify-content: flex-start; flex-wrap: wrap; gap: 0 8px; border: 0; border-radius: 0; min-height: 32px; text-align: start; color: var(--fg); }
    .dest-menu button[aria-checked="true"]::before { content: "✓" / ""; margin-right: -2px; }
    .dest-menu .send-name { font-weight: 600; min-width: 0; overflow-wrap: anywhere; }
    .dest-menu :is(.send-person, .send-first) { font: 400 11.5px var(--font); color: var(--muted); }
    .dest-menu .send-person + .send-first::before { content: "· "; }
    .dest-menu .send-line { flex-basis: 100%; font: 400 11.5px/1.35 var(--font); color: var(--muted); padding-bottom: 4px; }
    .dest-menu button[aria-disabled="true"] { cursor: default; }
    .dest-menu button[aria-disabled="true"] .send-name { color: var(--muted); }
    @media (max-width: 700px) { .dest-menu button { min-height: 40px; } }
  }
</style>
