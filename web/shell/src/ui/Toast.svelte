<svelte:options css="injected" />

<script lang="ts">
  // The toast's host (toasts.svelte.ts): a status region at the foot of the
  // window, always in the document once mounted, so each new toast is
  // announced. Escape inside it takes it away.
  import { actToast, dismissToast, holdToast, toast } from "./toasts.svelte";
  let box: HTMLElement | undefined = $state();
  const leave = () => { if (!box?.matches(":hover") && !box?.contains(document.activeElement)) holdToast(false); };
</script>

<div class="toast-host" role="status" aria-live="polite">
  {#if toast.current}
    {@const t = toast.current}
    <!-- svelte-ignore a11y_no_static_element_interactions -->
    <div class="toast" bind:this={box} data-toast={t.id} onpointerenter={() => holdToast(true)} onpointerleave={leave} onfocusin={() => holdToast(true)}
      onfocusout={e => { if (!box?.contains(e.relatedTarget as Node | null)) leave(); }}
      onkeydown={e => { if (e.key === "Escape") { e.stopPropagation(); dismissToast(t.id); } }}>
      <span class="toast-text">{t.text}</span>
      {#if t.action}<button type="button" class="toast-act" onclick={actToast}>{t.action.label}</button>{/if}
      <button type="button" class="toast-x" aria-label="Dismiss" onclick={() => dismissToast(t.id)}>×</button>
    </div>
  {/if}
</div>

<style>
  :global {
    .toast-host { position: fixed; left: 50%; bottom: 18px; transform: translateX(-50%); z-index: 60; pointer-events: none; }
    .toast-host .toast { pointer-events: auto; display: flex; align-items: center; gap: 10px; padding: 6px 6px 6px 14px; border-radius: 999px; background: var(--fg); color: var(--bg); font: 400 13px/1.3 var(--font); box-shadow: var(--elev-lg); white-space: nowrap; max-width: calc(100vw - 24px); }
    .toast-host .toast-text { overflow: hidden; text-overflow: ellipsis; }
    .toast-host .toast-act { min-height: 26px; padding: 3px 12px; border-radius: 999px; background: var(--bg); color: var(--fg); border: 1px solid var(--bg); font-weight: 600; }
    .toast-host .toast-act:not(:disabled):hover { background: var(--bg); opacity: .9; }
    .toast-host .toast-x { width: 26px; min-height: 26px; padding: 0; background: none; border-color: transparent; color: var(--bg); font-size: 16px; }
    .toast-host .toast-x:not(:disabled):hover { background: none; opacity: .7; }
    @media (prefers-reduced-motion: no-preference) { .toast-host .toast { animation: toast-in .18s ease-out; } }
    @keyframes toast-in { from { opacity: 0; transform: translateY(8px); } }
  }
</style>
