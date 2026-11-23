// The top bar's Fork (spec 2026-10-11-clax-dev-hosted-design H11): part of
// the Fork dialog's lazy chunk, so the artifact entry carries none of it.
import { getToken } from "../api";
import { ApiError, readJson } from "../trouble";

/** The error line of a fork the daemon did not make, before its reason. */
export const FORK_FAILED = "The fork was not made";

/** A fork the daemon made: its title and the address that opens it. */
export type Forked = { title: string; url: string };

/** Forks version `n` of artifact `id` into a new artifact of the viewer's
 * (`POST /api/artifacts/<id>/fork`). The owner's shell sends its token;
 * anyone else's request is their browser's. Rejects with the daemon's
 * refusal (an `ApiError`), or with what kept the request from it. */
export async function forkVersion(id: string, n: number): Promise<Forked> {
  const token = await getToken();
  const headers: Record<string, string> = { "content-type": "application/json" };
  if (token) headers.authorization = `Bearer ${token}`;
  const res = await fetch(`/api/artifacts/${encodeURIComponent(id)}/fork`, { method: "POST", headers, body: JSON.stringify({ version: n }) });
  const body = await readJson<{ url?: unknown; artifact?: { title?: unknown } }>(res);
  if (typeof body.url !== "string") throw new ApiError(res.status, "");
  return { url: body.url, title: typeof body.artifact?.title === "string" ? body.artifact.title : "" };
}
