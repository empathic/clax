<svelte:options css="injected" />

<script lang="ts">
  // The top bar's ⋯ menu: wider than a phone, where the bar has no Activity
  // button (the closed sidebar's strip and this item reach the drawer; the
  // phone has its Activity tab), it leads with Show activity or Hide activity
  // (`threads`), as the sidebar is, with the open threads' count, which
  // shows or hides the sidebar and closes the menu with focus back on its
  // button; while an agent's question about the artifact is open and the
  // sidebar is closed, its button carries a dot (`asking.svelte.ts`), laid
  // over its corner, and says so in its name; there, where nothing else in
  // the bar names the threads, its button is what a page's
  // `shell.highlight("threads")` points at when no strip shows
  // (`shell-controls.ts`). Then open raw and copy link, and Versions at phone width,
  // where the version button is hidden; Versions closes the menu and opens
  // the version menu (`onVersions`), and Fork (`onFork`, when the viewer may
  // fork) opens the Fork dialog for the shown version. On a live page (`pageHref`, the page's
  // URL) phone width also lists Open page, and Versions reads Snapshots; where
  // the viewer may clone the artifact (`onClone`), it lists Clone with git at
  // every width (the bar has no Clone button), which opens the Clone dialog;
  // where the viewer may share the artifact on a hosted Clax (`onShare`),
  // phone width lists Share; where the owner may publish the artifact to a
  // public Clax (`onPublish`), 900 px wide and narrower, where the bar hides
  // Publish's buttons, it lists Publish; on an app's page
  // (`getHref`, its get page), it lists Get in Clax first. Phone width, where
  // the bar hides the roster, lists People and agents (`onPeople`, the
  // people panel), and 900 px and narrower, where the bar hides the ClaxBot
  // button, while the artifact has runs, ClaxBot (`onBot`, the run panel).
  // While ClaxBot is
  // on for the viewer (`usage`), it lists Usage at every width, with the
  // week's credits, linking to the page that details them. Where the viewer administers the artifact on
  // a hosted Clax (`onAnalytics`), it lists Analytics…. On a hosted
  // Clax that shows Terms of Service and a Privacy Policy (`legal`), it ends
  // with links to both and to Clax's source on GitHub. At every width,
  // before Open raw (after the phone's items), it lists Hide pins or Show
  // pins (`pins`, the Pins switch, also in the Activity drawer's tab row)
  // with how many pins the page has, which closes the menu with focus back
  // on its button. A menu button: opening
  // focuses the first item; Up, Down, Home and End move between the items;
  // Escape, Open raw and Copy link close it with focus back on the button; a
  // press outside, or Tab or focus leaving it, closes it. The items are out of
  // the Tab order (`tabindex="-1"`), and a disabled item stays focusable. While
  // it is open no key typed in it reaches the shell's keys: the keys it
  // handles, and every printable key (so C and ? do nothing there). In the
  // Clax app (`onHost`) it has no Open raw or Copy link, whose addresses
  // are the app's own (the app's bar shares the artifact's link), and so
  // shows at phone width only, where it holds the bar's hidden items, unless
  // it holds Clone with git or Usage, which have no other home in the bar.
  // At full width in the app it then lists those, Permissions… and the legal links.
  // Inspect (`inspectHref`, the clax's Inspect page) is listed at every
  // width outside the app, for a browser that may open it.
  import { tick } from "svelte";
  import { onHost } from "../transport";
  import { ASKING, asking } from "./asking.svelte";
  import type { PinsSwitch } from "../view/pins-model";
  import type { PublishOpener, ThreadsItem, UsageItem } from "./more-menu.svelte";

  let { rawHref, canCopy, onCopy, onVersions, pageHref = null, getHref = null, onFork, onClone = null, onShare = null, onPublish = null, onPermissions = null, onAnalytics = null, onPeople = null, onBot = null, usage = null, legal = null, inspectHref = null, threads = null, pins = null }: { rawHref: string | null; canCopy: boolean; onCopy(): void; onVersions?(): void; pageHref?: string | null; getHref?: string | null; onFork?: (() => void) | null; onClone?: (() => void) | null; onShare?: (() => void) | null; onPublish?: { label: string; open(): void } | null; onPermissions?: (() => void) | null; onAnalytics?: (() => void) | null; onPeople?: (() => void) | null; onBot?: PublishOpener | null; usage?: UsageItem | null; legal?: { terms_url: string; privacy_url: string } | null; inspectHref?: string | null; threads?: ThreadsItem | null; pins?: PinsSwitch | null } = $props();
  let open = $state(false);
  const app = onHost();
  // Phone width, as the bar's `hide-sm` rule draws it; read on each open.
  let phone = $state(false);
  // 900 px wide and narrower, where the bar hides Publish and the ClaxBot button (`hide-nr`).
  let narrow = $state(false);
  let button: HTMLButtonElement | undefined = $state();
  let menu: HTMLDivElement | undefined = $state();
  async function toggle() {
    open = !open;
    phone = (!!onVersions || !!threads) && typeof matchMedia === "function" && matchMedia("(max-width: 700px)").matches;
    narrow = !!onVersions && typeof matchMedia === "function" && matchMedia("(max-width: 900px)").matches;
    if (open) { await tick(); menu?.querySelector<HTMLElement>("a, button")?.focus(); }
  }
  function close() { open = false; button?.focus(); }
  // The app's own bar has Threads: in the app the menu has no Threads item.
  const reach = $derived(!!threads && !app);
  // A question waits while the threads are hidden. At phone width the Threads tab carries the dot (the styles hide this one there).
  const asks = $derived(reach && !threads!.open && asking.current);
  const narrowNow = () => typeof matchMedia === "function" && matchMedia("(max-width: 700px)").matches;
  function outside(e: PointerEvent) {
    if (open && !menu?.contains(e.target as Node) && !button?.contains(e.target as Node)) open = false;
  }
  function key(e: KeyboardEvent) {
    if (!open) return;
    // Tab leaves for the next control, and focusout closes the menu; Shift+Tab
    // reaches the button, so it closes the menu there.
    if (e.key === "Tab") { if (e.shiftKey && menu?.contains(document.activeElement)) { e.preventDefault(); close(); } return; }
    const items = Array.from(menu?.querySelectorAll<HTMLElement>("a, button") ?? []);
    const i = items.indexOf(document.activeElement as HTMLElement);
    const n = items.length;
    const to = { ArrowDown: (i + 1) % n, ArrowUp: (i - 1 + n) % n, Home: 0, End: n - 1 }[e.key];
    if (e.key !== "Escape" && (to === undefined || !n)) {
      // A printable key (C, ?) is the menu's, not the shell's.
      if (e.key.length === 1 && !e.ctrlKey && !e.metaKey && !e.altKey) e.stopPropagation();
      return;
    }
    e.preventDefault();
    e.stopPropagation();
    if (e.key === "Escape") close(); else items[to!].focus();
  }
  function leave(e: FocusEvent) {
    if (open && !(e.currentTarget as HTMLElement).contains(e.relatedTarget as Node | null)) open = false;
  }
</script>

<svelte:window onpointerdown={outside} />

<!-- svelte-ignore a11y_no_static_element_interactions -->
<div class="more" class:phone-only={app && !onClone && !usage} class:asks onkeydown={key} onfocusout={leave}>
  <button type="button" class="icon" bind:this={button} data-shell-fallback={reach ? "threads" : undefined} aria-label={asks && !narrowNow() ? `More, ${ASKING}` : "More"} aria-haspopup="menu" aria-expanded={open} onclick={toggle}>
    <svg viewBox="0 0 16 16" aria-hidden="true"><circle cx="3" cy="8" r="1.4" fill="currentColor"/><circle cx="8" cy="8" r="1.4" fill="currentColor"/><circle cx="13" cy="8" r="1.4" fill="currentColor"/></svg>
  </button>
  {#if open}
    <div class="more-menu" role="menu" bind:this={menu}>
      {#if reach && !phone}<button type="button" role="menuitem" tabindex="-1" class="ghost threads-item" aria-label={`${threads!.open ? "Hide" : "Show"} activity, ${threads!.count} open${asks ? `, ${ASKING}` : ""}`} onclick={() => { close(); threads!.toggle(); }}>{threads!.open ? "Hide" : "Show"} activity <span class="usage-n">{threads!.count}</span></button>{/if}
      {#if phone && getHref}<a role="menuitem" tabindex="-1" href={getHref} onclick={close}>Get in Clax</a>{/if}
      {#if phone && onVersions}<button type="button" role="menuitem" tabindex="-1" class="ghost" onclick={() => { open = false; onVersions(); }}>{pageHref ? "Snapshots" : "Versions"}</button>{/if}
      {#if phone && onPeople}<button type="button" role="menuitem" tabindex="-1" class="ghost" onclick={() => { open = false; onPeople(); }}>People and agents</button>{/if}
      {#if narrow && onBot}<button type="button" role="menuitem" tabindex="-1" class="ghost" onclick={() => { open = false; onBot.open(); }}>{onBot.label}</button>{/if}
      {#if phone && onFork}<button type="button" role="menuitem" tabindex="-1" class="ghost" onclick={() => { open = false; onFork(); }}>Fork…</button>{/if}
      {#if phone && pageHref && /^https?:\/\//.test(pageHref)}<a role="menuitem" tabindex="-1" href={pageHref} target="_blank" rel="noopener noreferrer" onclick={close}>Open page</a>{/if}
      {#if pins}<button type="button" role="menuitem" tabindex="-1" class="ghost pins-item" aria-label={`${pins.on ? "Hide" : "Show"} pins, ${pins.count} on the page`} onclick={() => { close(); pins.toggle(); }}>{pins.on ? "Hide" : "Show"} pins <span class="usage-n">{pins.count}</span></button>{/if}
      {#if app}
        <!-- The app's bar has Share. -->
      {:else if rawHref}
        <a role="menuitem" tabindex="-1" href={rawHref} target="_blank" rel="noopener" onclick={close}>Open raw</a>
      {:else}
        <button type="button" role="menuitem" tabindex="-1" class="ghost muted" aria-disabled="true">Open raw</button>
      {/if}
      {#if canCopy && !app}<button type="button" role="menuitem" tabindex="-1" class="ghost" onclick={() => { onCopy(); close(); }}>Copy link</button>{/if}
      {#if onClone}<button type="button" role="menuitem" tabindex="-1" class="ghost" onclick={() => { open = false; onClone(); }}>Clone with git…</button>{/if}
      {#if phone && onShare}<button type="button" role="menuitem" tabindex="-1" class="ghost" onclick={() => { open = false; onShare(); }}>Share…</button>{/if}
      {#if narrow && onPublish}<button type="button" role="menuitem" tabindex="-1" class="ghost" onclick={() => { open = false; onPublish.open(); }}>{onPublish.label}</button>{/if}
      {#if onPermissions}<button type="button" role="menuitem" tabindex="-1" class="ghost" onclick={() => { open = false; onPermissions(); }}>Permissions…</button>{/if}
      {#if inspectHref && !app}<a role="menuitem" tabindex="-1" href={inspectHref} onclick={close}>Inspect</a>{/if}
      {#if usage}<a role="menuitem" tabindex="-1" class="usage" class:warn={usage.warn} class:out={usage.out} href={usage.href} aria-label={`Usage: ${usage.label}`} title={usage.title} onclick={close}>Usage <span class="usage-n">{usage.text}</span></a>{/if}
      {#if onAnalytics}<button type="button" role="menuitem" tabindex="-1" class="ghost" onclick={() => { open = false; onAnalytics(); }}>Analytics…</button>{/if}
      {#if legal}
        <hr />
        <a role="menuitem" tabindex="-1" href={legal.terms_url} target="_blank" rel="noopener" onclick={close}>Terms of Service</a>
        <a role="menuitem" tabindex="-1" href={legal.privacy_url} target="_blank" rel="noopener" onclick={close}>Privacy Policy</a>
        <a role="menuitem" tabindex="-1" href="https://github.com/empathic/clax" target="_blank" rel="noopener" onclick={close}>Source on GitHub</a>
      {/if}
    </div>
  {/if}
</div>

<!-- The menu's styles travel with its lazy chunk (injected on mount), so the
     artifact entry's eager CSS does not carry them. -->
<style>
  .more { position: relative; }
  @media (min-width: 701px) { .more.phone-only { display: none; } }
  .more-menu { position: absolute; right: 0; top: calc(100% + 8px); z-index: 20; min-width: 180px; background: var(--raised); border: 1px solid var(--border-hover); border-radius: var(--radius); box-shadow: var(--elev-lg); padding: 6px 0; display: flex; flex-direction: column; }
  .more-menu > a, .more-menu > button { display: block; width: 100%; padding: 8px 14px; text-align: left; font: 500 14px/1.2 var(--font); justify-content: flex-start; min-height: 0; border: 0; border-radius: 0; }
  .more-menu > a:hover, .more-menu > button:not([aria-disabled]):hover { background: var(--hover); }
  .more-menu > button[aria-disabled]:hover { background: none; }
  .more-menu > button[aria-disabled] { cursor: default; }
  .more-menu > a.usage, .more-menu > button.threads-item, .more-menu > button.pins-item { display: flex; justify-content: space-between; gap: 12px; }
  /* The question's dot, over the button's corner: it takes no room. */
  .more.asks > button.icon::after { content: ""; position: absolute; top: 3px; right: 3px; width: 7px; height: 7px; border-radius: 50%; background: var(--you); box-shadow: 0 0 0 2px var(--bg); pointer-events: none; }
  @media (max-width: 700px) { .more.asks > button.icon::after { display: none; } }
  .usage-n { font: 500 12.5px var(--font); color: var(--muted); font-variant-numeric: tabular-nums; white-space: nowrap; }
  .usage.warn .usage-n { color: var(--tag-yellow-fg); }
  .usage.out .usage-n { color: var(--danger); }
  .more-menu > hr { border: 0; border-top: 1px solid var(--border); margin: 6px 0; }
</style>
