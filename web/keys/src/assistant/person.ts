// Whose phone this is, kept beside its keys (the Telegram spec, D9): the
// person's id, which every registry path names, and this phone's approval
// key's fingerprint, which Settings shows (D10). Neither is a secret: the
// registry knows both. Kept in the key origin's own storage at pairing,
// since nothing else inside Telegram says them. The desktop browser device
// keeps its own (`BROWSER_KEY`, TG10): its user id from the pairing link,
// its fingerprint from its first approval ceremony.

export const PHONE_KEY = "gruntas-telegram-person";
export const BROWSER_KEY = "gruntas-browser-person";

export interface Person {
  userId: string;
  fingerprint: string | null;
  /** When this phone paired (RFC 3339), which the Mini App's Settings says (the chat-first Telegram spec, D10); absent from an older pairing. */
  pairedAt?: string | null;
}

export function remember(p: Person, storage: Storage = localStorage, key: string = PHONE_KEY): void {
  storage.setItem(key, JSON.stringify(p));
}

export function remembered(storage: Storage = localStorage, key: string = PHONE_KEY): Person | null {
  try {
    const p = JSON.parse(storage.getItem(key) ?? "null") as Partial<Person> | null;
    if (typeof p?.userId !== "string" || !/^[A-Za-z0-9_-]{1,64}$/.test(p.userId)) return null;
    return { userId: p.userId, fingerprint: typeof p.fingerprint === "string" ? p.fingerprint : null, pairedAt: typeof p.pairedAt === "string" ? p.pairedAt : null };
  } catch {
    return null;
  }
}
