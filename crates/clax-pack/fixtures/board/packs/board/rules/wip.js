// A column's work-in-progress limit: the most cards that are not
// archived it may hold, when its `wip_limit` gives one.
import { live } from "../docs.js";

// Why one more card may not move into `column` (a document of
// `columns`), or null when it may.
export async function overLimit(column) {
  const limit = column.data.wip_limit;
  if (typeof limit !== "number") {
    return null;
  }
  const held = live(await clax.db.query("cards", { column: column.id }));
  return held.length >= limit ? `${column.id} holds ${held.length} cards; its limit is ${limit}` : null;
}
