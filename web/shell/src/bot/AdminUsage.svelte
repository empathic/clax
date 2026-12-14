<svelte:options css="injected" />

<script lang="ts">
  // Settings, Usage (spec 2026-10-21-claxbot §7, §10): one week's credits, the
  // revenue the paid ones stand for (credits × price), what they cost, what
  // the free tier cost, and the gross margin before and after the free
  // tier; then the totals by person and by cost line. The week is
  // `?week=<start>`, else this one; the arrows walk back and forward.
  import { onMount } from "svelte";
  import { refusal } from "../people/refusal";
  import { type AdminUsage, type AdminPayments, adminUsage, adminPayments } from "./api";
  import { BASE_UNITS, credits, margins, money, percent, rangeFrom, tokens } from "./model";
  import { holdReveal } from "../settings/first-data";

  let { now }: { now?: () => Date } = $props();
  let u = $state<AdminUsage | null>(null);
  let err = $state<string | null>(null);
  let week = $state(new URLSearchParams(location.search).get("week") ?? undefined);
  let payments = $state<AdminPayments | null>(null);
  let paymentError = $state<string | null>(null);
  let paymentOffset = $state(0);
  const loadPayments = () => { paymentError = null; return adminPayments(paymentOffset).then(x => { payments = x; }, e => { paymentError = refusal(e); }); };
  function paymentPage(by: number) { paymentOffset += by * 50; void loadPayments(); }
  const m = $derived(u ? margins(u) : null);
  const day = 86_400_000;
  const load = () => { err = null; return adminUsage(week).then(x => { u = x; }, e => { err = refusal(e); }); };
  function walk(by: number) {
    const start = u?.week.start ?? rangeFrom("week", now?.() ?? new Date())!;
    week = new Date(new Date(start).getTime() + by * 7 * day).toISOString();
    const q = new URLSearchParams(location.search);
    q.set("week", week);
    history.replaceState(history.state, "", `${location.pathname}?${q}`);
    void load();
  }
  const fmtDay = (iso: string) => new Date(iso).toLocaleDateString("en-US", { month: "short", day: "numeric", timeZone: "UTC" });
  // Shown in Settings, the screen waits for the week's usage.
  const release = holdReveal();
  onMount(() => { void Promise.all([load(), loadPayments()]).finally(release); });
</script>

{#if err}<p class="err" role="alert">{err}</p>{/if}
{#if u}
  <div class="acts uw">
    <button type="button" class="icon" aria-label="The week before" onclick={() => walk(-1)}>‹</button>
    <b>Week of {fmtDay(u.week.start)} – {fmtDay(new Date(new Date(u.week.end).getTime() - day).toISOString())}</b>
    <button type="button" class="icon" aria-label="The week after" onclick={() => walk(1)}>›</button>
  </div>
  <div class="stats">
    <div class="stat"><b>{credits(u.paid_milli)}</b><span>Credits spent (paid) · {money(u.revenue_micro_usd)} revenue</span></div>
    <div class="stat"><b>{credits(u.free_milli)}</b><span>Credits spent (free tier) · {money(u.free_cost_micro_usd)} our cost</span></div>
    <div class="stat"><b>{money(u.cost_micro_usd)}</b><span>Our cost of the paid credits</span></div>
    <div class="stat"><b>{u.runs ?? 0}</b><span>Runs · {u.refused ?? 0} refused at the limit</span></div>
    <div class="stat"><b>{m?.before === null || !m ? "—" : percent(m.before)}</b><span>Gross margin · after the free tier: {m?.after === null || !m ? "—" : percent(m.after)}</span></div>
  </div>
  <section class="bcard" aria-labelledby="us-p">
    <h3 id="us-p">By person</h3>
    <div class="scroll">
      <table>
        <thead><tr><th>Person</th><th class="num">Runs</th><th class="num">Tokens</th><th class="num">Credits</th><th class="num">Of which free</th><th class="num">Our cost</th></tr></thead>
        <tbody>
          {#each u.by_person as r (r.person)}
            <tr><td>{r.name ?? r.person}</td><td class="num">{r.runs}</td><td class="num">{tokens(r.tokens)}</td><td class="num">{credits(r.credits_milli)}</td><td class="num">{credits(r.free_milli)}</td><td class="num">{money(r.cost_micro_usd)}</td></tr>
          {:else}<tr><td colspan="6" class="note">No one used ClaxBot this week.</td></tr>{/each}
        </tbody>
      </table>
    </div>
  </section>
  <section class="bcard" aria-labelledby="us-l">
    <h3 id="us-l">By cost line</h3>
    <div class="scroll">
      <table>
        <thead><tr><th>Cost line</th><th class="num">Quantity</th><th class="num">Credits</th><th class="num">Our cost</th></tr></thead>
        <tbody>
          {#each u.by_line as l (l.line)}
            <tr><td>{l.label}</td><td class="num">{l.qty.toLocaleString("en-US")} <small>{BASE_UNITS[l.unit] ?? l.unit}</small></td><td class="num">{credits(l.credits_milli)}</td><td class="num">{money(l.cost_micro_usd)}</td></tr>
          {:else}<tr><td colspan="4" class="note">Nothing was metered this week.</td></tr>{/each}
        </tbody>
      </table>
    </div>
  </section>
{:else if !err}
  <p class="note" role="status">Loading this week's usage…</p>
{/if}

<section class="bcard" aria-labelledby="payments">
  <h3 id="payments">Orders and payments</h3>
  <p class="note">Payment events are those recorded by Clax, not all delivery attempts. Refunds are not recorded here yet.</p>
  {#if paymentError}<p class="err" role="alert">{paymentError}</p>{/if}
  {#if payments}
    <h4>Orders</h4>
    <div class="scroll"><table><thead><tr><th>When</th><th>Person</th><th>Order</th><th>State</th><th>Checkout</th><th>Price</th><th>Credits</th></tr></thead><tbody>
      {#each payments.orders as o (o.id)}<tr><td>{o.at}</td><td>{o.person}</td><td>{o.id}</td><td>{o.state}</td><td>{o.provider} {o.provider_ref ?? "—"}</td><td>{o.amount_minor} {o.currency} minor units</td><td>{credits(o.credits_milli)}</td></tr>{:else}<tr><td colspan="7">No orders on this page.</td></tr>{/each}
    </tbody></table></div>
    <h4>Recorded payment events</h4>
    <div class="scroll"><table><thead><tr><th>When</th><th>Provider</th><th>Event</th><th>Kind</th><th>Checkout</th></tr></thead><tbody>
      {#each payments.events as e (`${e.provider}:${e.id}`)}<tr><td>{e.at}</td><td>{e.provider}</td><td>{e.id}</td><td>{e.kind}</td><td>{e.provider_ref}</td></tr>{:else}<tr><td colspan="5">No recorded events on this page.</td></tr>{/each}
    </tbody></table></div>
    <h4>Purchased credits by person</h4>
    <div class="scroll"><table><thead><tr><th>Person</th><th>Granted</th><th>Spent</th><th>Remaining</th></tr></thead><tbody>
      {#each payments.balances as b (b.person)}<tr><td>{b.person}</td><td>{credits(b.granted_milli)}</td><td>{credits(b.spent_milli)}</td><td>{credits(b.balance_milli)}</td></tr>{:else}<tr><td colspan="4">No purchased balances on this page.</td></tr>{/each}
    </tbody></table></div>
    <div class="acts"><button type="button" disabled={paymentOffset === 0} onclick={() => paymentPage(-1)}>Previous</button><span>Page {paymentOffset / 50 + 1}</span><button type="button" disabled={!payments.more} onclick={() => paymentPage(1)}>Next</button></div>
  {:else if !paymentError}<p role="status">Loading payments…</p>{/if}
</section>

<style>
  :global { .uw b { font-size: 14px; } }
</style>
