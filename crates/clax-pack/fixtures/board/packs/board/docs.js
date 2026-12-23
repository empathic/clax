// The board's documents as its operations read them.

// Every document of a collection, following the pages of db.list.
export async function allDocs(collection) {
  const docs = [];
  let cursor = null;
  do {
    const page = await clax.db.list(collection, cursor === null ? {} : { cursor });
    docs.push(...page.docs);
    cursor = page.next_cursor ?? null;
  } while (cursor !== null);
  return docs;
}

// The documents that are not archived.
export function live(docs) {
  return docs.filter((d) => !d.data.archived);
}

export function asCard(doc) {
  return { id: doc.id, title: doc.data.title, column: doc.data.column };
}
