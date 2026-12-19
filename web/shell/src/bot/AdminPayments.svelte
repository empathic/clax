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
  {#if payments.checkout && (payments.checkout.paused || payments.checkout.tripped)}
  <section class="bcard" aria-labelledby="pay-k">
    <h3 id="pay-k">Checkout is off</h3>
    <p class="note" role="alert">{payments.checkout.tripped
      ? `${payments.checkout.per_hour} checkouts started within an hour, the most allowed, so every new checkout is refused until the server restarts. Check the orders below for card testing before restarting it.`
      : "Checkout is paused in the server's settings (checkout_paused): every new checkout is refused. Payments already made still arrive."}</p>
  </section>
  {/if}
  {#if payments.alerts?.length}
  <section class="bcard" aria-labelledby="pay-d">
    <h3 id="pay-d">Disputes and fraud warnings</h3>
    <p class="note">Answer each in the Stripe dashboard before its deadline. Nothing here moves credits.</p>
    <div class="scroll"><table>
      <caption>Disputes and early fraud warnings</caption>
      <thead><tr><th scope="col">When</th><th scope="col">Kind</th><th scope="col">Charge</th><th scope="col">Amount</th><th scope="col">Reason</th><th scope="col">Answer by</th><th scope="col">Order</th><th scope="col">Person</th></tr></thead>
      <tbody>{#each payments.alerts as a (`${a.provider}:${a.event_id}`)}
        <tr><td>{a.at}</td><td>{a.kind === "charge.dispute.created" ? "Dispute" : "Early fraud warning"}</td><td>{a.charge}</td><td class="num">{a.amount_minor != null && a.currency ? price({ amount_minor: a.amount_minor, currency: a.currency }) : "—"}</td><td>{a.reason ?? "—"}</td><td>{a.due_by ?? "—"}</td><td>{a.order ?? (a.order_note ? `— (${a.order_note})` : "—")}</td><td>{a.person ?? "—"}</td></tr>
      {/each}</tbody>
    </table></div>
  </section>
  {/if}
  {#if payments.refused.length}
  <section class="bcard" aria-labelledby="pay-r">
    <h3 id="pay-r">Paid, not granted</h3>
    <p class="note">Paid at the provider, but the checkout did not match its order, so no credits were granted. Settle each by hand, for example by refunding it in the provider's dashboard.</p>
    <div class="scroll"><table>
      <caption>Refused payments</caption>
      <thead><tr><th scope="col">When</th><th scope="col">Person</th><th scope="col">Credits</th><th scope="col">Paid</th><th scope="col">Order</th><th scope="col">Checkout</th><th scope="col">Event</th></tr></thead>
      <tbody>{#each payments.refused as r (`${r.provider}:${r.event_id}`)}
        <tr><td>{r.at}</td><td>{r.person}</td><td class="num">{credits(r.credits_milli)}</td><td class="num">{price(r)}</td><td>{r.order}</td><td>{r.provider_ref}</td><td>{r.event_id}</td></tr>
      {/each}</tbody>
    </table></div>
  </section>
  {/if}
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
