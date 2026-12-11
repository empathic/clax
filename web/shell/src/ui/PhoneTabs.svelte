<script lang="ts">
  // The phone's Page | Threads switch at the foot of the view: two toggle
  // buttons, rendered after the sidebar so the Tab order follows the screen.
  // Threads carries the open threads' count as plain text and, when some
  // wait on a person (`need`, view/needs.svelte.ts), their count in the
  // bubble: "Threads 9 open, 2 need you".
  import { needsYou } from "../view/needs.svelte";
  let { panel, open, need = 0, onPage, onThreads }: { panel: boolean; open: number; need?: number; onPage(): void; onThreads(): void } = $props();
</script>

<div class="phone-tabs" role="group" aria-label="Page or threads">
  <button type="button" aria-pressed={!panel} onclick={onPage}>Page</button>
  <button type="button" data-shell-control="threads" aria-pressed={panel} onclick={onThreads}>Threads <span class="threads-n">{open}<span class="sr">{" open"}</span></span>{#if need}<span class="cnt"><span class="sr">{", "}</span>{need}<span class="sr">{` ${needsYou(need)}`}</span></span>{/if}</button>
</div>
