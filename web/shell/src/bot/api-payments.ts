// The admin Payments screen's one call. It lives apart from `api.ts` only
// while that file ships whole in an earlier slice; fold it in once that
// slice has landed.
import { getToken } from "../api";
import { Refused } from "../held";
import { ApiError, reasonText } from "../trouble";

/** `GET /api/admin/payments`: the 100 most recent orders, payment events and
 * purchases, and each person's bought-credit balance. */
export type AdminPayments = {
  orders: { id: string; person: string; provider: string; credits_milli: number; amount_minor: number; currency: string; label: string; state: "new" | "open" | "refused" | "paid"; provider_ref: string | null; at: string }[];
  events: { provider: string; event_id: string; kind: string; provider_ref: string; at: string }[];
  purchases: { provider: string; provider_ref: string; person: string; credits_milli: number; amount_minor: number; currency: string; at: string }[];
  balances: { person: string; purchased_milli: number; used_milli: number; balance_milli: number }[];
};

/** Reads the Payments screen, refusing as `api.ts`'s calls do. */
export async function adminPayments(): Promise<AdminPayments> {
  const t = await getToken();
  const res = await fetch("/api/admin/payments", { cache: "no-store", headers: t ? { authorization: `Bearer ${t}` } : {} });
  if (res.ok) return (await res.json()) as AdminPayments;
  let b: { error?: { code?: string; message?: string } } = {};
  try { b = await res.json(); } catch { /* not json */ }
  const code = b.error?.code ?? null;
  throw new Refused(res.status, b.error?.message ?? reasonText(new ApiError(res.status, "", code)), code);
}
