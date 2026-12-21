<script lang="ts">
  // What the stage shows in place of the frame when the page cannot sign
  // in there. With `href`, the page opens in a tab, where it signs in on
  // its own. `cookiesBlocked` is true when the browser blocked the frame's
  // cookies; otherwise Clax refused the frame's code. Without `href`, the
  // shell is reached from another machine, and a local daemon's pages open
  // on its machine only.
  let { href, cookiesBlocked = false }: { href: string | null; cookiesBlocked?: boolean } = $props();
</script>

{#if href && cookiesBlocked}
  <p class="empty" role="status">This browser blocks the page's cookies inside Clax, so the page cannot open here. <a {href} target="_blank" rel="noopener">Open in a tab</a></p>
{:else if href}
  <p class="empty" role="status">This browser would not open the page here. <a {href} target="_blank" rel="noopener">Open in a tab</a></p>
{:else}
  <p class="empty" role="status">This page opens only on the machine that runs Clax.</p>
{/if}
