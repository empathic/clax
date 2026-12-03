// The board's library: one call of one operation per fresh sandbox.

// Every document of a collection, following the pages of db.list.
async function allDocs(collection) {
  const docs = [];
  let cursor = null;
  do {
    const page = await clax.db.list(collection, cursor === null ? {} : { cursor });
    docs.push(...page.docs);
    cursor = page.next_cursor ?? null;
  } while (cursor !== null);
  return docs;
}

function asCard(doc) {
  return { id: doc.id, title: doc.data.title, column: doc.data.column };
}

export async function cards() {
  const docs = await allDocs("cards");
  return docs.filter((d) => !d.data.archived).map(asCard);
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
  const limit = column.data.wip_limit;
  if (card.data.column !== to && typeof limit === "number") {
    const held = (await clax.db.query("cards", { column: to })).filter((d) => !d.data.archived);
    if (held.length >= limit) {
      throw clax.error("wip_limit", `${to} holds ${held.length} cards; its limit is ${limit}`);
    }
    // The limit spans documents, and a batch guards only what it writes.
    // Every move into a limited column also writes the column, pinned, so
    // two such moves at once cannot both land.
    writes.push({
      op: "update",
      collection: "columns",
      id: to,
      data: { revision: (column.data.revision ?? 0) + 1 },
      if_version: column.version,
    });
  }
  // The call's one write: a batch, pinned to the versions read. A conflict
  // (another run moved the card, or moved a card into the column, first)
  // ends the call with that code, which move declares; the library never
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
