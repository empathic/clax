<script lang="ts">
  import type { Summary } from "../view/working-model";
  let { s }: { s: Summary } = $props();
</script>

<!-- The roster's two lines; the live region that says them is Who.svelte's. -->
<span class="sum">
  <span class="lines"><b class={["l1", s.agent && "ag"]}>{s.line1}</b><small class="l2">{s.line2}</small></span>{#if s.elapsed}<small class="el" aria-hidden="true">{s.elapsed}</small>{/if}
</span>
