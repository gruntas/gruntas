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
  /**
   * The account this browser joined, as the machine pairing it named it
   * inside the pairing (onboarding spec R-ONB2-13): what /add's title says.
   * The machine had it from the registry (its signed-in email), and the
   * pairing authenticates only that the machine sent it, so it is held to
   * an email's shape (`emailShaped`). Absent from an older pairing.
   */
  account?: string | null;
  /**
   * Whether this browser's pairing carried its approval key for the machine
   * pairing it to pin (D9, `Paired.approval`): without it every machine
   * refuses its approvals, and /add says so. Absent from a pairing before
   * it was kept, which carried none.
   */
  approval?: boolean;
  /**
   * Whether this browser keeps a restore blob (D11): its pairing sealed one
   * (`Paired.restore` is `sealed`: not under lock mode), or it was restored
   * from one. Only then does an add seal it again. Absent: none.
   */
  restore?: boolean;
}

/** One `@` between a local part and a domain, no space or control or format character, 254 characters at most: the module's rule (`pairing_payload::readable_account`). */
export function emailShaped(a: unknown): a is string {
  if (typeof a !== "string" || a.length > 254 || /[\s\p{Cc}\p{Cf}\p{Zl}\p{Zp}]/u.test(a)) return false;
  const at = a.indexOf("@");
  return at > 0 && at < a.length - 1 && a.indexOf("@", at + 1) === -1;
}

export function remember(p: Person, storage: Storage = localStorage, key: string = PHONE_KEY): void {
  storage.setItem(key, JSON.stringify(p));
}

export function remembered(storage: Storage = localStorage, key: string = PHONE_KEY): Person | null {
  try {
    const p = JSON.parse(storage.getItem(key) ?? "null") as Partial<Person> | null;
    if (typeof p?.userId !== "string" || !/^[A-Za-z0-9_-]{1,64}$/.test(p.userId)) return null;
    const account = emailShaped(p.account) ? p.account : null;
    return { userId: p.userId, fingerprint: typeof p.fingerprint === "string" ? p.fingerprint : null, pairedAt: typeof p.pairedAt === "string" ? p.pairedAt : null, account, approval: p.approval === true, restore: p.restore === true };
  } catch {
    return null;
  }
}
