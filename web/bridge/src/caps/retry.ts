// How long a page waits before it asks its site again after the site could
// not answer (`unavailable`): the first time, then every later one. Shared by
// the `db` subscriptions' refetches (origin.ts) and the `bot` capability's
// serve loop (bot.ts), each in its own part.
export const RETRY_MS = [5_000, 30_000] as const;
