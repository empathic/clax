<svelte:options css="injected" />

<script lang="ts">
  // Settings' Payments screen for admins: orders, payment events, bought
  // credits and what is left of them, read-only. Gated like AdminPage's tabs:
  // anyone else is told the screen is for admins and fetches nothing more.
  // It becomes one of AdminPage's TABS once the buy-usage slice has landed.
  import { onMount } from "svelte";
  import type { Role } from "./api";
  import { isAdmin, myRole } from "./me";
  import BotPage from "./BotPage.svelte";
  import AdminPayments from "./AdminPayments.svelte";
  import { holdReveal } from "../settings/first-data";

  const title = "Payments";
  let role = $state<Role | null>(null);
  let broken = $state(false);
  const release = holdReveal();
  onMount(() => {
    document.title = `${title} · Settings · Clax`;
    void myRole().then(r => { role = r; release(); }, () => { broken = true; release(); });
  });
</script>

<BotPage {title} lede="Orders, payment events and bought credits, newest first.">
  {#if role !== null && !isAdmin(role)}
    <p class="note">This screen is for the owner and the admins they name. Your own ClaxBot usage is under <a href="/settings/claxbot">Your ClaxBot</a>.</p>
  {:else if role}
    <AdminPayments />
  {:else if broken}
    <p class="err" role="alert">This screen could not load. Reload to try again.</p>
  {:else}
    <p class="note" role="status">Loading…</p>
  {/if}
</BotPage>
