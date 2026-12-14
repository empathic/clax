<svelte:options css="injected" />

<script lang="ts">
  import { onMount } from "svelte";
  import { refusal } from "../people/refusal";
  import { type AdminPayments, adminPayments } from "./api-payments";
  import { credits, price } from "./model";
  import { holdReveal } from "../settings/first-data";

  let payments = $state<AdminPayments | null>(null);
  let err = $state<string | null>(null);
  const load = () => { err = null; return adminPayments().then(x => { payments = x; }, e => { err = refusal(e); }); };
  const release = holdReveal();
  onMount(() => { void load().finally(release); });
</script>

{#if err}<p class="err" role="alert">{err}</p>{/if}
{#if payments}
  <section class="bcard" aria-labelledby="pay-o">
    <h3 id="pay-o">Orders</h3>
    <div class="scroll"><table>
      <caption>Recent credit orders</caption>
      <thead><tr><th scope="col">When</th><th scope="col">Person</th><th scope="col">Credits</th><th scope="col">Price</th><th scope="col">State</th><th scope="col">Checkout</th></tr></thead>
      <tbody>{#each payments.orders as o (o.id)}
        <tr><td>{o.at}</td><td>{o.person}</td><td class="num">{credits(o.credits_milli)}</td><td class="num">{price(o)}</td><td>{o.state}</td><td>{o.provider_ref ?? "—"}</td></tr>
      {:else}<tr><td colspan="6" class="note">No credit orders.</td></tr>{/each}</tbody>
    </table></div>
  </section>
  <section class="bcard" aria-labelledby="pay-e">
    <h3 id="pay-e">Payment events</h3>
    <div class="scroll"><table>
      <caption>Recent provider payment events</caption>
      <thead><tr><th scope="col">When</th><th scope="col">Provider</th><th scope="col">Event</th><th scope="col">Kind</th><th scope="col">Checkout</th></tr></thead>
      <tbody>{#each payments.events as e (`${e.provider}:${e.event_id}`)}
        <tr><td>{e.at}</td><td>{e.provider}</td><td>{e.event_id}</td><td>{e.kind}</td><td>{e.provider_ref}</td></tr>
      {:else}<tr><td colspan="5" class="note">No payment events.</td></tr>{/each}</tbody>
    </table></div>
  </section>
  <section class="bcard" aria-labelledby="pay-p">
    <h3 id="pay-p">Purchases</h3>
    <div class="scroll"><table>
      <caption>Recent bought credits</caption>
      <thead><tr><th scope="col">When</th><th scope="col">Person</th><th scope="col">Credits</th><th scope="col">Price</th><th scope="col">Provider</th><th scope="col">Checkout</th></tr></thead>
      <tbody>{#each payments.purchases as p (`${p.provider}:${p.provider_ref}`)}
        <tr><td>{p.at}</td><td>{p.person}</td><td class="num">{credits(p.credits_milli)}</td><td class="num">{price(p)}</td><td>{p.provider}</td><td>{p.provider_ref}</td></tr>
      {:else}<tr><td colspan="6" class="note">No credit purchases.</td></tr>{/each}</tbody>
    </table></div>
  </section>
  <section class="bcard" aria-labelledby="pay-b">
    <h3 id="pay-b">Balances</h3>
    <div class="scroll"><table>
      <caption>Bought-credit balances by person</caption>
      <thead><tr><th scope="col">Person</th><th scope="col">Purchased</th><th scope="col">Used</th><th scope="col">Balance</th></tr></thead>
      <tbody>{#each payments.balances as b (b.person)}
        <tr><td>{b.person}</td><td class="num">{credits(b.purchased_milli)}</td><td class="num">{credits(b.used_milli)}</td><td class="num">{credits(b.balance_milli)}</td></tr>
      {:else}<tr><td colspan="4" class="note">No bought-credit balances.</td></tr>{/each}</tbody>
    </table></div>
  </section>
{:else if !err}
  <p class="note" role="status">Loading payments…</p>
{/if}
