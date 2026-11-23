<svelte:options css="injected" />

<script lang="ts">
  // The Fork dialog (spec 2026-10-11-clax-dev-hosted-design H11), loaded on
  // the first press of the top bar's Fork (or the more menu's Fork… at
  // phone width): it asks before version `n` of artifact `id` (`title`) is
  // forked, and says what the fork keeps (the version's files and title)
  // and what it does not (comments, saved data, sharing). Fork
  // sends one request: while it runs the button reads "Forking…" and takes
  // no second press, and Cancel, Escape and a click outside do nothing.
  // Made, the dialog says "Forked into “<title>”. Opening it…" and the shell
  // loads the fork, whose top bar says where it came from. Refused, the
  // dialog says why and Fork may be pressed again. A modal dialog: the rest
  // of the shell is inert while it is open, focus starts on Fork, Tab stays
  // inside, and focus goes back to where it was when it closes.
  import { onMount } from "svelte";
  import { nav } from "../nav";
  import { failureText } from "../trouble";
  import { FORK_FAILED, forkVersion } from "../view/fork";
  import { inertOutside, trapTab } from "./modal";

  let { id, n, title, onClose }: { id: string; n: number; title: string; onClose(): void } = $props();
  const back = document.activeElement as HTMLElement | null;
  let panel: HTMLElement | undefined = $state();
  let backdrop: HTMLElement | undefined = $state();
  let busy = $state(false);
  let error = $state("");
  // The fork's title once it is made: the dialog then says so while the
  // shell loads it.
  let made = $state<string | null>(null);
  const focus = (el: HTMLElement) => { el.focus(); };
  onMount(() => {
    const undo = backdrop ? inertOutside(backdrop) : () => {};
    return () => {
      undo();
      if (back?.isConnected) back.focus?.();
    };
  });

  async function fork() {
    if (busy || made !== null) return;
    busy = true;
    error = "";
    try {
      const f = await forkVersion(id, n);
      made = f.title || title;
      nav.assign(f.url);
    } catch (e) {
      error = failureText(FORK_FAILED, e);
    } finally { busy = false; }
  }

  /** Closes the dialog, unless a fork is being made or opened. */
  function cancel() { if (!busy && made === null) onClose(); }

  function keydown(e: KeyboardEvent) {
    if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); cancel(); return; }
    // The dialog's keys are its own, never the shell's.
    if (e.key.length === 1 && !e.ctrlKey && !e.metaKey && !e.altKey) e.stopPropagation();
    if (panel) trapTab(e, panel);
  }
</script>

<!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
<div class="fork-backdrop" bind:this={backdrop} onclick={e => { if (e.target === e.currentTarget) cancel(); }}>
  <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
  <div class="fork-panel" role="dialog" aria-modal="true" aria-labelledby="fork-title" aria-describedby="fork-body" tabindex="-1" bind:this={panel} onkeydown={keydown}>
    <h2 id="fork-title">Fork this version?</h2>
    <div id="fork-body">
      <p class="ask">Fork v{n} of “{title}” into an artifact of your own?</p>
      <p class="lede">The fork starts with this version’s files and title, and is yours to change; this artifact stays as it is. Comments, saved data and sharing don’t come with it.</p>
    </div>
    {#if error}<p class="error" role="alert">{error}</p>{/if}
    <p class="done" role="status">{made !== null ? `Forked into “${made}”. Opening it…` : ""}</p>
    <div class="acts">
      <button type="button" class="ghost" aria-disabled={busy || made !== null} onclick={cancel}>Cancel</button>
      <!-- aria-disabled, not disabled, while busy: focus stays on it, in the dialog. -->
      <button type="button" class="primary" aria-disabled={busy || made !== null} aria-busy={busy} {@attach focus} onclick={fork}>{made !== null ? "Opening…" : busy ? "Forking…" : "Fork"}</button>
    </div>
  </div>
</div>

<!-- The dialog's styles travel with its lazy chunk (injected on mount), so
     the artifact entry's eager CSS does not carry them. -->
<style>
  .fork-backdrop { position: fixed; inset: 0; z-index: 40; background: var(--scrim); display: grid; place-items: center; padding: var(--gutter, 16px); }
  .fork-panel { background: var(--raised); color: var(--fg); border: 1px solid var(--border-hover); border-radius: var(--radius); box-shadow: var(--elev-lg); width: min(440px, 100%); max-height: calc(100dvh - 32px); overflow: auto; padding: 16px 20px 20px; box-sizing: border-box; }
  h2 { margin: 0 0 8px; font-size: 17px; overflow-wrap: anywhere; }
  .ask { margin: 0 0 8px; font-size: 14px; line-height: 1.5; overflow-wrap: anywhere; }
  .lede { margin: 0; font-size: 13px; color: var(--muted); line-height: 1.6; }
  .error { margin: 10px 0 0; font-size: 12.5px; color: var(--danger); overflow-wrap: anywhere; }
  .done { margin: 10px 0 0; font-size: 13px; overflow-wrap: anywhere; }
  .done:empty { margin: 0; }
  .acts { display: flex; justify-content: flex-end; gap: 8px; margin-top: 16px; }
  .acts [aria-disabled="true"] { opacity: .6; cursor: default; }
  @media (max-width: 700px) {
    .fork-panel { padding: 14px 14px 16px; }
    .acts { flex-direction: column-reverse; }
    .acts button { width: 100%; }
  }
</style>
