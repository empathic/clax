<svelte:options css="injected" />

<script lang="ts">
  // Settings, Buy ClaxBot credits: a step of Your ClaxBot's Usage, which it
  // links back to first. The packs on sale, one chosen by a radio where
  // there are several, and the button that opens the payment provider's
  // own page for the chosen one, where they pay. They come back
  // here: with `?purchase=<id>` it is confirmed and what came of it said
  // (added, already added, or not complete yet, with a button to check
  // again, and none to pay again meanwhile); with `?cancelled`, that they
  // did not pay. A route where the instance sells (`GET /api/me/bot`'s
  // `purchase`), never in the navigation.
  import { onMount, tick } from "svelte";
  import { refusal } from "../people/refusal";
  import { type MeBot, Refused, confirmPurchase, startPurchase } from "./api";
  import { refresh } from "./me";
  import { ORDER_OF_USE, credits, packName, packsOf, price } from "./model";
  import BotPage from "./BotPage.svelte";
  import { hostedMe } from "../hosted/legal";
  import type { HostedLegal } from "../hosted/api";
  import { holdReveal } from "../settings/first-data";

  const BACK = { label: "Usage", href: "/settings/claxbot" };
  /** Where they pay, by the instance's provider. */
  const PAID_WHERE: Record<string, string> = {
    stripe: "You pay on Stripe's page, then come back here.",
    fake: "This payment is simulated: no money is taken, and you come straight back here.",
  };
  let me = $state<MeBot | null>(null);
  let loaded = $state(false);
  let err = $state<string | null>(null);
  let busy = $state(false);
  // The checkout returned from, whether it is still to be confirmed, and what is said of it.
  let checkout = $state<string | null>(null);
  let unsettled = $state(false);
  let said = $state("");
  let saying = $state<HTMLElement>();
  const reveal = holdReveal();
  const pack = $derived(me?.purchase?.available ? me.purchase : null);
  // The packs on sale, and which is chosen: the first until they choose another.
  const packs = $derived(pack ? packsOf(pack) : []);
  let chosen = $state(0);
  const picked = $derived(packs[chosen] ?? packs[0]);

  /** Drops what the address said of a return, so a reload does not say it again. */
  function dropReturn() {
    const u = new URL(window.location.href);
    u.searchParams.delete("purchase"); u.searchParams.delete("cancelled");
    window.history.replaceState(window.history.state, "", u.pathname + u.search + u.hash);
  }
  /** Waits until the status line is on screen and no part of the page around
   * it is busy: a live region that fills before then is not read out. */
  async function heard() {
    await tick();
    const waiting = () => saying?.isConnected && saying.closest('[aria-busy="true"]');
    while (waiting()) await new Promise(r => setTimeout(r, 16));
  }
  // Not complete, or refused: the address keeps the checkout, so a reload asks again.
  async function confirm(id: string) {
    checkout = id; unsettled = true; err = null; said = "Checking your payment…";
    try {
      const r = await confirmPurchase(id);
      said = r.recorded
        ? `Payment complete. ${r.granted_milli != null ? `${credits(r.granted_milli)} credits` : "Your credits"} were added. You now have ${credits(r.week.purchased_milli ?? 0)} bought credits.`
        : `Those ${r.granted_milli != null ? `${credits(r.granted_milli)} credits` : "credits"} were already added. Nothing was added twice. You have ${credits(r.week.purchased_milli ?? 0)} bought credits.`;
      unsettled = false;
      dropReturn();
    } catch (e) {
      said = e instanceof Refused && e.code === "not_paid" ? "The payment is not complete yet. No credits were added." : "";
      if (!said) err = refusal(e);
      return;
    }
    await load();
    // Settled: a button pressed for it is gone, and what is said is what the page is for.
    await tick();
    saying?.focus();
  }
  async function load() {
    const b = await refresh();
    if (b) me = b;
    loaded = true;
  }
  // Busy, a button does nothing but keeps the focus, so it is `aria-disabled`.
  async function again() {
    if (!checkout || busy) return;
    busy = true;
    await confirm(checkout);
    busy = false;
  }
  async function buy() {
    if (busy) return;
    busy = true; err = null;
    try { const c = await startPurchase(picked?.id); window.location.assign(c.url); } catch (e) { err = refusal(e); busy = false; }
  }
  // The instance's Terms of Service and Privacy Policy, linked beside the
  // button (null on a Clax that shows none), and the purchase and refund
  // terms only while the instance serves them (`purchase_terms_url`; off
  // while their text is a placeholder). Stripe asks a seller to show
  // its terms, refund policy and contact before taking payment
  // (https://support.stripe.com/questions/business-website-for-account-activation-faq).
  let legal: HostedLegal | null = $state(null);
  onMount(() => {
    document.title = "Buy ClaxBot credits · Settings · Clax";
    void hostedMe().then(m => { legal = m?.legal ?? null; });
    const q = new URLSearchParams(window.location.search);
    const id = q.get("purchase");
    if (id) { checkout = id; unsettled = true; busy = true; }
    void load().finally(reveal).then(heard).then(async () => {
      if (id) { await confirm(id); busy = false; } else if (q.has("cancelled")) { said = "You came back without paying. No credits were added."; dropReturn(); }
    });
  });
</script>

<!-- Back from the provider's page through the browser's history: the button works again. -->
<svelte:window onpageshow={e => { if (e.persisted) busy = false; }} />

<BotPage title="Buy ClaxBot credits" back={BACK}>
  <p class="buy-said" role="status" tabindex="-1" bind:this={saying}>{said}</p>
  {#if err}<p class="err" role="alert">{err}</p>{/if}
  {#if checkout}<p class="note">Payment reference: <code class="buy-ref">{checkout}</code>{#if err && unsettled}. If you were charged and checking again does not settle it, give this reference to the owner of this Clax.{/if}</p>{/if}
  {#if checkout && !unsettled}<p class="note"><a href={BACK.href}>Back to Usage</a></p>{/if}
  {#if unsettled}<button type="button" aria-disabled={busy ? "true" : undefined} onclick={again}>Check the payment again</button>{/if}
  {#if me}
    {#if pack && !unsettled}
      <section class="bcard" aria-labelledby="buy-what">
        <h3 id="buy-what">What you get</h3>
        {#if packs.length > 1}
          <!-- One radio per pack, its credits and price its name; the first is chosen to begin with. -->
          <fieldset class="buy-packs">
            <legend>Choose a pack</legend>
            {#each packs as k, i (k.id ?? i)}
              <label class="buy-pack"><input type="radio" name="buy-pack" value={i} bind:group={chosen} /><span>{packName(k)}</span></label>
            {/each}
          </fieldset>
        {:else}
          <p class="buy-price">{packName(picked)}</p>
        {/if}
        {#if picked}<p class="note">Total: {price(picked)}. Bought credits never expire.</p>{/if}
        <p>{ORDER_OF_USE}</p>
        <p>{PAID_WHERE[pack.provider ?? ""] ?? "You pay on the payment provider's page, then come back here."}</p>
        <p class="note buy-terms">Prices are in {picked.currency.toUpperCase()}. This is a one-time payment, not a subscription.</p>
        {#if legal}<p class="note buy-legal">By continuing you agree to the <a href={legal.terms_url} target="_blank" rel="noopener">Terms of Service</a>{#if legal.purchase_terms_url}, the <a href={legal.purchase_terms_url} target="_blank" rel="noopener">purchase and refund terms</a>,{/if} and our <a href={legal.privacy_url} target="_blank" rel="noopener">Privacy Policy</a>.</p>{/if}
        <button type="button" aria-disabled={busy ? "true" : undefined} onclick={buy}>{`Continue to payment, ${price(picked)}`}</button>
      </section>
    {:else if !pack}
      <p class="note">This Clax does not sell ClaxBot credits.</p>
    {/if}
  {:else if loaded}
    <p class="note">Your ClaxBot could not be read. Reload to try again.</p>
  {/if}
</BotPage>

<style>
  :global {
    .bpg .buy-said { margin: 0; color: var(--fg); font-size: 15px; font-weight: 600; }
    .bpg .bcard > .buy-price { color: var(--fg); font-size: 22px; font-weight: 600; }
    .bpg .buy-ref { overflow-wrap: anywhere; }
    .bpg .buy-packs { display: grid; gap: 8px; margin: 0; padding: 0; border: 0; }
    .bpg .buy-packs > legend { padding: 0; margin-bottom: 4px; color: var(--fg); font-weight: 600; }
    .bpg .buy-pack { display: flex; gap: 8px; align-items: center; color: var(--fg); font-size: 18px; cursor: pointer; }
    .bpg button[aria-disabled="true"] { opacity: .5; cursor: default; }
  }
</style>
