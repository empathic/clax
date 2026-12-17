// The board's operations. Reading the documents is docs.js's, and a
// column's work-in-progress limit rules/wip.js's.
import { allDocs, asCard, live } from "./docs.js";
import { overLimit } from "./rules/wip.js";

export async function cards() {
  return live(await allDocs("cards")).map(asCard);
}

export async function move(id, to) {
  const card = await clax.db.get("cards", id);
  if (card === null || card.data.archived) {
    throw clax.error("not_found", `there is no card ${id}`);
  }
  const column = await clax.db.get("columns", to);
  if (column === null) {
    throw clax.error("not_found", `there is no column ${to}`);
  }
  const writes = [
    { op: "update", collection: "cards", id, data: { column: to }, if_version: card.version },
  ];
  if (card.data.column !== to) {
    const over = await overLimit(column);
    if (over !== null) {
      throw clax.error("wip_limit", over);
    }
    if (typeof column.data.wip_limit === "number") {
      // The limit spans documents, and a batch guards only what it
      // writes. Every move into a limited column also writes the column,
      // pinned, so two such moves at once cannot both land.
      writes.push({
        op: "update",
        collection: "columns",
        id: to,
        data: { revision: (column.data.revision ?? 0) + 1 },
        if_version: column.version,
      });
    }
  }
  // The call's one write: a batch, pinned to the versions read. A conflict
  // (someone moved the card, or moved a card into the column, first) ends
  // the call with that code, which move declares; the library never
  // retries.
  await clax.db.batch(writes);
  return { id, title: card.data.title, column: to };
}

async function listColumns() {
  const docs = await allDocs("columns");
  docs.sort((a, b) => a.data.position - b.data.position);
  return docs.map((d) =>
    typeof d.data.wip_limit === "number" ? { name: d.id, wip_limit: d.data.wip_limit } : { name: d.id },
  );
}

export { listColumns as "columns.list" };
