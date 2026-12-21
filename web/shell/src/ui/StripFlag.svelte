<svelte:options css="injected" />

<script lang="ts" module>
  /** How long the box stays after it appears, or after what it says changes. */
  export const FLAG_MS = 6000;
  /** How long it takes to fade once it goes. */
  export const FLAG_FADE_MS = 350;
</script>

<script lang="ts">
  // The box beside the collapsed Activity drawer's strip (ShellRail.svelte):
  // what just happened while the drawer stayed collapsed, and the one next
  // step: "Send to @…" for a comment posted and sent to no one, and Show,
  // which opens the drawer there. It goes `FLAG_MS` after it appears (or
  // after what it says changes), fading, unless the pointer or the keyboard's
  // focus is in it; then it goes once both have left. × takes it away at
  // once. Its timer is the shell's clock (`closeAfter`, clock.ts), which a
  // test advances. The strip's mark of what is new stays after it goes. Its
  // caller holds the status region it is announced in (ShellRail.svelte).
  import { closeAfter } from "../clock";
  import type { Flag } from "../view/strip-model";

  type Props = {
    /** What it says; a new `key` is a new message, and starts its time again. */
    flag: Flag & { key: number };
    side: "left" | "right";
    sendLabel: string;
    onSend(): void; onShow(): void;
    /** It has gone (faded, or dismissed). */
    onGone(): void;
  };
  let p: Props = $props();
  let pointer = false;
  let focused = false;
  let due = false;
  let fading = $state(false);
  let unfade: (() => void) | null = null;
  const fade = () => {
    if (fading) return;
    fading = true;
    unfade = closeAfter(typeof matchMedia === "function" && matchMedia("(prefers-reduced-motion: reduce)").matches ? 0 : FLAG_FADE_MS, () => p.onGone(), "strip-flag-fade");
  };
  const maybe = () => { if (due && !pointer && !focused) fade(); };
  $effect(() => {
    void p.flag.key;
    due = false;
    fading = false;
    unfade?.();
    unfade = null;
    const cancel = closeAfter(FLAG_MS, () => { due = true; maybe(); }, "strip-flag");
    return () => cancel();
  });
  $effect(() => () => unfade?.());
  const leave = (e: FocusEvent) => {
    if ((e.currentTarget as HTMLElement).contains(e.relatedTarget as Node | null)) return;
    focused = false;
    maybe();
  };
</script>

<!-- svelte-ignore a11y_no_static_element_interactions -->
<div class={["strip-flag", p.side, fading && "strip-flag-out"]}
  onpointerenter={() => { pointer = true; }} onpointerleave={() => { pointer = false; maybe(); }}
  onfocusin={() => { focused = true; }} onfocusout={leave}>
  <button type="button" class="ghost strip-flag-x" aria-label="Dismiss" onclick={() => p.onGone()}>×</button>
  <p>{p.flag.text}</p>
  <div class="strip-flag-acts">
    {#if p.flag.send}<button type="button" class="strip-flag-send" title={p.sendLabel} onclick={() => p.onSend()}>{p.sendLabel}</button>{/if}
    <button type="button" class="primary" onclick={() => p.onShow()}>Show</button>
  </div>
</div>

<style>
  :global {
    /* As wide as what it says, within its most: the buttons wrap under one another rather than leave the box, and only a name wider than the box ends in an ellipsis. */
    .strip-flag { position: absolute; top: 44px; box-sizing: border-box; width: max-content; min-width: 220px; max-width: min(380px, calc(100vw - 96px)); z-index: 3; padding: 10px 12px; text-align: left; font: 400 13px/1.4 var(--font); color: var(--fg);
      background: var(--raised); border: 1px solid var(--you); border-radius: var(--radius); box-shadow: var(--elev-lg); transition: opacity .35s; }
    .strip-flag.right { right: calc(100% + 8px); } .strip-flag.left { left: calc(100% + 8px); }
    /* Its point, toward the strip. */
    .strip-flag::after { content: ""; position: absolute; top: 16px; width: 10px; height: 10px; background: var(--raised); border: solid var(--you); }
    .strip-flag.right::after { right: -6px; border-width: 1px 1px 0 0; transform: rotate(45deg); }
    .strip-flag.left::after { left: -6px; border-width: 0 0 1px 1px; transform: rotate(45deg); }
    .strip-flag.strip-flag-out { opacity: 0; }
    @media (prefers-reduced-motion: no-preference) { .strip-flag { animation: strip-flag-in .22s ease-out; } }
    @keyframes strip-flag-in { from { opacity: 0; } }
    .strip-flag p { margin: 0 22px 8px 0; }
    .strip-flag-acts { display: flex; flex-wrap: wrap; gap: 6px; justify-content: flex-end; min-width: 0; }
    .strip-flag-acts > button { flex: none; max-width: 100%; }
    /* A block, so a long name ends in an ellipsis (a centred flex button clips both ends). */
    .strip-flag-acts > .strip-flag-send { display: block; flex: 0 1 auto; min-width: 0; overflow: hidden; text-overflow: ellipsis; }
    .strip-flag .strip-flag-x { position: absolute; top: 4px; right: 4px; width: 22px; height: 22px; min-height: 0; padding: 0; color: var(--muted); }
  }
</style>
