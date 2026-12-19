# Purchase and refund terms: what Alex and Bryan supply

The page `docs/legal/purchases.md` holds placeholder text only. Alex and Bryan write the final wording. Nobody else does, and nothing here is legal advice.

Stripe asks a seller's website to show what is sold, by whom, a support contact, and a refund and dispute policy before live charges (https://support.stripe.com/questions/business-website-for-account-activation-faq). It also asks for the refund policy to be in the terms, agreed at checkout (https://docs.stripe.com/disputes/prevention/best-practices).

## What they supply
- The selling entity, and the statement descriptor (5-22 characters) that buyers see on card statements.
- What ClaxBot credits are, and what they may be used for.
- How prices and taxes are shown and handled.
- Whether credits expire.
- The refund policy: who may ask, within what time, for what, and how.
- What happens to credits while a payment is disputed, and after.
- What happens to unused credits when an account closes.
- The support contact: email, postal address and phone. It must match the Stripe Dashboard's public details.
- Whether the change needs everyone to agree again (bump `BUNDLED_LEGAL_VERSION` in crates/clax-core/src/config.rs).

The text must match what the code can do. A refund or a lost dispute takes back only the purchase's credits that are still unspent: the smaller of the order's credits and the purchased balance. Credits already spent cannot be taken back. So a policy of "a full refund within N days" pays back credits that were used. The review's suggested default is: a refund only while the purchase's credits are unspent. The admin refund will refuse with `credits_spent` unless forced. A Dashboard refund or a dispute records the shortfall.

## Turning it on (after their text lands, each step by a reviewed pull request)
1. Replace the placeholder text in `docs/legal/purchases.md`, and remove its PLACEHOLDER banner.
2. In one deploy, turn on `/purchases` (`Hosted::with_purchase_terms(true)`) and set `policies.pages` to `"final"` in the deployed payments config, with `refund_url` `/purchases`. The buy page links the page only while it is served. The live gate's `policies` step refuses to sell unless both are true (pay-live: `Facts.purchase_terms_served`).
3. Set the terms URL in the Stripe Dashboard, then send `consent_collection[terms_of_service]=required` at checkout.
