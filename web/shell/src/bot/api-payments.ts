// The admin payments call, read by the Usage screen. Not paged: the server sends the 100 most recent rows.
import { getToken } from "../api";
import { Refused } from "../held";
import { ApiError, reasonText } from "../trouble";

/** `GET /api/admin/payments`: the 100 most recent orders, payment events,
 * refused payments and purchases, and each person's bought-credit balance.
 * A refused payment was paid at the provider and granted nothing, because the
 * checkout did not match its order: the owner settles it by hand. */
export type AdminPayments = {
  orders: { id: string; person: string; provider: string; credits_milli: number; amount_minor: number; currency: string; label: string; state: "new" | "open" | "refused" | "paid"; provider_ref: string | null; at: string }[];
  events: { provider: string; event_id: string; kind: string; provider_ref: string; at: string }[];
  refused: { provider: string; event_id: string; kind: string; provider_ref: string; order: string; code: string; person: string; credits_milli: number; amount_minor: number; currency: string; at: string }[];
  purchases: { provider: string; provider_ref: string; person: string; credits_milli: number; amount_minor: number; currency: string; at: string }[];
  balances: { person: string; purchased_milli: number; used_milli: number; balance_milli: number }[];
  /** The checkout kill switch on a hosted instance (null on a local daemon):
   * paused by the owner (`[hosted] checkout_paused`), or tripped when the
   * hourly ceiling was reached, and the hourly limits. */
  /** Disputes and early fraud warnings, newest first, for the owner to answer
   * in the provider's dashboard. */
  alerts?: { provider: string; event_id: string; kind: string; charge: string; payment_intent: string | null; order: string | null; person: string | null; amount_minor: number | null; currency: string | null; reason: string | null; due_by: string | null; order_note?: string | null; at: string }[];
  checkout?: { paused: boolean; tripped: boolean; per_person_hour: number; per_address_hour: number; per_hour: number } | null;
};

/** Reads the admin payments, refusing as `api.ts`'s calls do. */
export async function adminPayments(): Promise<AdminPayments> {
  const t = await getToken();
  const res = await fetch("/api/admin/payments", { cache: "no-store", headers: t ? { authorization: `Bearer ${t}` } : {} });
  if (res.ok) return (await res.json()) as AdminPayments;
  let b: { error?: { code?: string; message?: string } } = {};
  try { b = await res.json(); } catch { /* not json */ }
  const code = b.error?.code ?? null;
  throw new Refused(res.status, b.error?.message ?? reasonText(new ApiError(res.status, "", code)), code);
}
