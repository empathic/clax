<svelte:options css="injected" />

<script lang="ts">
  // A version tag rendered as a Changeling-style label chip: deterministic
  // light/dark WCAG-AA theme colours (`data-c`), truncated at 22ch with the
  // full name on hover and expanded on keyboard focus (`:focus-visible`).
  // Clicking the chip filters the version list by that tag (Shift/Alt+click
  // excludes it); when `onremove` is provided, a trailing × removes the tag
  // without toggling the filter.
  import { versionTagColour, type VersionTagColour } from "../view/version-tag-filter";

  interface Props {
    tag: string;
    version: number;
    /** Included in the active tag filter. */
    active?: boolean;
    /** Excluded from the active tag filter. */
    excluded?: boolean;
    /** Disables the remove action while a mutation is in flight. */
    busy?: boolean;
    /** Click handler to filter by this tag (`not` when Shift/Alt held). */
    onpick: (tag: string, not: boolean) => void;
    /** Optional remove handler for callers with edit permission. */
    onremove?: () => void;
  }
  let { tag, version, active = false, excluded = false, busy = false, onpick, onremove }: Props = $props();

  const colour: VersionTagColour = $derived(versionTagColour(tag));
  const tip = $derived(
    active
      ? `${tag}\nFiltering by this tag — click to remove`
      : excluded
        ? `${tag}\nExcluded from filter — click to include`
        : `${tag}\nClick to filter by this tag (Shift-click to exclude)`,
  );
</script>

<span class="vchip" class:active class:excluded class:editable={!!onremove} data-c={colour}>
  <button
    type="button"
    class="vchip-btn"
    title={tip}
    aria-label={`Filter by tag ${tag}`}
    aria-pressed={active}
    onclick={e => {
      e.preventDefault();
      e.stopPropagation();
      onpick(tag, e.altKey || e.shiftKey);
    }}
  >{#if active}<span class="vchip-mark" aria-hidden="true">✓</span>{:else if excluded}<span class="vchip-mark" aria-hidden="true">✕</span>{/if}<span class="vchip-name">{tag}</span></button>
  {#if onremove}
    <button
      type="button"
      class="vchip-x"
      disabled={busy}
      aria-label={`Remove tag ${tag} from v${version}`}
      title={`Remove tag ${tag}`}
      onclick={e => {
        e.preventDefault();
        e.stopPropagation();
        onremove();
      }}
    >×</button>
  {/if}
</span>

<style>
  .vchip {
    --tb: var(--tag-gray-bg);
    --tf: var(--tag-gray-fg);
    --td: var(--tag-gray-bd);
    display: inline-flex;
    align-items: center;
    box-sizing: border-box;
    max-width: 100%;
    height: 20px;
    border: 1px solid var(--td);
    border-radius: 30px;
    background: var(--tb);
    color: var(--tf);
    font: 500 11px/18px var(--font);
    vertical-align: middle;
  }
  .vchip[data-c="red"] { --tb: var(--tag-red-bg); --tf: var(--tag-red-fg); --td: var(--tag-red-bd); }
  .vchip[data-c="orange"] { --tb: var(--tag-orange-bg); --tf: var(--tag-orange-fg); --td: var(--tag-orange-bd); }
  .vchip[data-c="yellow"] { --tb: var(--tag-yellow-bg); --tf: var(--tag-yellow-fg); --td: var(--tag-yellow-bd); }
  .vchip[data-c="green"] { --tb: var(--tag-green-bg); --tf: var(--tag-green-fg); --td: var(--tag-green-bd); }
  .vchip[data-c="teal"] { --tb: var(--tag-teal-bg); --tf: var(--tag-teal-fg); --td: var(--tag-teal-bd); }
  .vchip[data-c="blue"] { --tb: var(--tag-blue-bg); --tf: var(--tag-blue-fg); --td: var(--tag-blue-bd); }
  .vchip[data-c="purple"] { --tb: var(--tag-purple-bg); --tf: var(--tag-purple-fg); --td: var(--tag-purple-bd); }
  .vchip[data-c="pink"] { --tb: var(--tag-pink-bg); --tf: var(--tag-pink-fg); --td: var(--tag-pink-bd); }
  .vchip[data-c="brown"] { --tb: var(--tag-brown-bg); --tf: var(--tag-brown-fg); --td: var(--tag-brown-bd); }

  .vchip.active {
    border-color: var(--tf);
    box-shadow: inset 0 0 0 1px var(--tf);
  }
  .vchip.excluded {
    border-style: dashed;
    border-color: var(--danger);
    background: var(--danger-tint);
    color: var(--danger);
  }

  .vchip-btn {
    all: unset;
    cursor: pointer;
    display: inline-flex;
    align-items: center;
    gap: 3px;
    max-width: 22ch;
    height: 100%;
    padding: 0 7px;
    border-radius: 30px;
    color: inherit;
    font: inherit;
    white-space: nowrap;
  }
  .vchip.editable .vchip-btn {
    padding-right: 4px;
    border-radius: 30px 0 0 30px;
  }
  .vchip-btn:hover {
    text-decoration: underline;
  }
  /* Under keyboard focus, reveal the full tag name (Changeling LabelChip contract). */
  .vchip-btn:focus-visible {
    max-width: none;
    outline: 2px solid var(--focus);
    outline-offset: 1px;
  }
  .vchip-mark {
    flex: none;
    font-size: 10px;
    line-height: 1;
  }
  .vchip-name {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .vchip-x {
    all: unset;
    cursor: pointer;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 16px;
    height: 16px;
    margin-right: 2px;
    border-radius: 50%;
    color: inherit;
    opacity: 0.78;
    font-size: 12px;
    line-height: 1;
  }
  .vchip-x:hover,
  .vchip-x:focus-visible {
    opacity: 1;
    background: rgba(127, 127, 127, 0.22);
    outline: none;
  }
  .vchip-x:focus-visible {
    outline: 2px solid var(--focus);
    outline-offset: 1px;
  }
  .vchip-x:disabled {
    opacity: 0.4;
    cursor: default;
  }
</style>
