// A fresh `db` document ID: 20 letters and digits, as `collection.doc()`
// makes one (caps/db.ts, and window.clax's references before `db` is
// available, clax.ts).
export function newId(): string {
  const abc = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
  return Array.from(crypto.getRandomValues(new Uint8Array(20)), b => abc[b % abc.length]).join("");
}
