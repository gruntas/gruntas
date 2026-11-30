// The key origin's storage (D6, D7, BRD-5): IndexedDB on keys.gruntas.com,
// holding only sealed bytes and non-extractable WebCrypto keys. A slot's
// bytes (the keystore's own formats, as `BrowserDevice.takeWrites` hands them
// out) are never put here as they are.
//
// Two copies of every slot:
//
//  - **sealed**, at rest for as long as the browser is paired: sealed to the
//    rest key, a P-256 ECDH key pair made at pairing. Its public half is kept
//    here, so a write can be sealed without the passkey; its private half is
//    kept only wrapped under the key the passkey's PRF output derives
//    (`passkey/passkey.ts`), and is unwrapped, non-extractable, for the length
//    of an unlock and no longer. Each slot is sealed under a key of its own:
//    ECDH with a fresh ephemeral key, then HKDF (salt the ephemeral public
//    key, info naming the slot), then AES-256-GCM with the slot named in the
//    additional data, so one slot's blob never opens as another's.
//  - **unlocked**, for the 24 hours an unlock lasts: AES-256-GCM under the
//    wrap key, a non-extractable key made fresh at every unlock and kept here
//    with its expiry. Lock and expiry delete the wrap key and these copies
//    together; the sealed copies stay.
//
// What this does not defend (the threat model's browser-device section says
// so): script running on the key origin while it is unlocked can use the
// keys; the wrap key sits in the browser profile on disk for its 24 hours,
// and its expiry is this origin's own clock; and an older sealed blob put
// back by something that can write this origin's storage opens as well as
// the newest one did, since nothing here holds a counter outside it.

import type { SlotName } from "gruntas-wasm";

export const LABEL = "gruntas/browser-device/v1";

const DB_NAME = "gruntas-keys";
const DB_VERSION = 1;

/** The object stores, by what they hold. */
export const STORES = {
  /** The one `Enrollment`, under `ENROLLMENT`. */
  passkey: "passkey",
  /** `RestSealed` copies, by slot name. */
  sealed: "sealed",
  /** The one `UnlockRecord`, under `UNLOCK`. */
  unlock: "unlock",
  /** `WrapSealed` copies, by slot name. */
  unlocked: "unlocked",
} as const;

type StoreName = (typeof STORES)[keyof typeof STORES];

const ENROLLMENT = "enrollment";
const UNLOCK = "unlock";

/** The passkey that seals this browser's keys, and the rest key wrapped under it. Public values and ciphertext only. */
export interface Enrollment {
  /** The passkey's credential id, so an unlock asks for that one. */
  credentialId: Bytes;
  /** The rest key's public half: writes are sealed to it without the passkey. */
  restPublic: CryptoKey;
  /** The rest key's private half, PKCS #8, under AES-GCM with the passkey's key. */
  wrappedRest: Bytes;
  iv: Bytes;
}

/** A slot sealed to the rest key. */
export interface RestSealed {
  /** The ephemeral P-256 public key, uncompressed. */
  epk: Bytes;
  iv: Bytes;
  ct: Bytes;
}

/** A slot sealed under the wrap key. */
export interface WrapSealed {
  iv: Bytes;
  ct: Bytes;
}

/** An unlock: the wrap key, non-extractable, and when it lapses (ms since the Unix epoch). */
export interface UnlockRecord {
  key: CryptoKey;
  expiresAt: number;
}

/** Bytes over a plain ArrayBuffer, as WebCrypto takes them. */
export type Bytes = Uint8Array<ArrayBuffer>;

const subtle = crypto.subtle;
const text = new TextEncoder();

function additional(purpose: string, slot?: SlotName): Bytes {
  return text.encode(slot ? `${LABEL} ${purpose} ${slot}` : `${LABEL} ${purpose}`);
}

function random(n: number): Bytes {
  return crypto.getRandomValues(new Uint8Array(n));
}

const P256 = { name: "ECDH", namedCurve: "P-256" } as const;

// ------------------------------------------------------------------ the rest key

/**
 * A new rest key, its private half wrapped under the passkey's key at once:
 * the extractable private key exists only inside this function, and its
 * bytes never reach script (`wrapKey`). The private half comes back unwrapped
 * again, non-extractable, for the unlock pairing starts.
 */
export async function newRestKey(passkey: CryptoKey, credentialId: Uint8Array): Promise<{ enrollment: Enrollment; restPrivate: CryptoKey }> {
  const pair = await subtle.generateKey(P256, true, ["deriveBits"]);
  const iv = random(12);
  const wrappedRest = new Uint8Array(await subtle.wrapKey("pkcs8", pair.privateKey, passkey, { name: "AES-GCM", iv, additionalData: additional("rest key") }));
  const enrollment: Enrollment = { credentialId: new Uint8Array(credentialId), restPublic: pair.publicKey, wrappedRest, iv };
  return { enrollment, restPrivate: await openRestKey(passkey, enrollment) };
}

/** The rest key's private half, non-extractable. Throws when `passkey` is not the key it was wrapped under. */
export async function openRestKey(passkey: CryptoKey, e: Enrollment): Promise<CryptoKey> {
  return subtle.unwrapKey("pkcs8", e.wrappedRest, passkey, { name: "AES-GCM", iv: e.iv, additionalData: additional("rest key") }, P256, false, ["deriveBits"]);
}

async function slotKey(shared: ArrayBuffer, epk: Bytes, slot: SlotName, use: KeyUsage): Promise<CryptoKey> {
  try {
    const ikm = await subtle.importKey("raw", shared, "HKDF", false, ["deriveKey"]);
    return await subtle.deriveKey({ name: "HKDF", hash: "SHA-256", salt: epk, info: additional("slot", slot) }, ikm, { name: "AES-GCM", length: 256 }, false, [use]);
  } finally {
    new Uint8Array(shared).fill(0);
  }
}

export async function sealToRest(restPublic: CryptoKey, slot: SlotName, bytes: Uint8Array): Promise<RestSealed> {
  const eph = await subtle.generateKey(P256, false, ["deriveBits"]);
  const epk = new Uint8Array(await subtle.exportKey("raw", eph.publicKey));
  const key = await slotKey(await subtle.deriveBits({ name: "ECDH", public: restPublic }, eph.privateKey, 256), epk, slot, "encrypt");
  const iv = random(12);
  const ct = new Uint8Array(await subtle.encrypt({ name: "AES-GCM", iv, additionalData: additional("slot", slot) }, key, bytes as Bytes));
  return { epk, iv, ct };
}

export async function openFromRest(restPrivate: CryptoKey, slot: SlotName, s: RestSealed): Promise<Uint8Array> {
  const epk = await subtle.importKey("raw", s.epk, P256, false, []);
  const key = await slotKey(await subtle.deriveBits({ name: "ECDH", public: epk }, restPrivate, 256), s.epk, slot, "decrypt");
  return new Uint8Array(await subtle.decrypt({ name: "AES-GCM", iv: s.iv, additionalData: additional("slot", slot) }, key, s.ct));
}

// ----------------------------------------------------------------- the wrap key

/** A fresh wrap key for one unlock: AES-256-GCM, non-extractable. */
export async function newWrapKey(): Promise<CryptoKey> {
  return subtle.generateKey({ name: "AES-GCM", length: 256 }, false, ["encrypt", "decrypt"]);
}

export async function sealUnder(wrap: CryptoKey, slot: SlotName, bytes: Uint8Array): Promise<WrapSealed> {
  const iv = random(12);
  const ct = new Uint8Array(await subtle.encrypt({ name: "AES-GCM", iv, additionalData: additional("unlocked", slot) }, wrap, bytes as Bytes));
  return { iv, ct };
}

export async function openUnder(wrap: CryptoKey, slot: SlotName, s: WrapSealed): Promise<Uint8Array> {
  return new Uint8Array(await subtle.decrypt({ name: "AES-GCM", iv: s.iv, additionalData: additional("unlocked", slot) }, wrap, s.ct));
}

// -------------------------------------------------------------------- IndexedDB

/** One change to the database. `value: undefined` deletes `key`; `clear` empties the store. */
export type Change = { store: StoreName; key: string; value: unknown } | { store: StoreName; clear: true };

function done(r: IDBRequest): Promise<unknown> {
  return new Promise((resolve, reject) => {
    r.onsuccess = () => resolve(r.result);
    r.onerror = () => reject(r.error);
  });
}

export class Store {
  private constructor(private readonly db: IDBDatabase) {}

  static async open(name: string = DB_NAME): Promise<Store> {
    const r = indexedDB.open(name, DB_VERSION);
    r.onupgradeneeded = () => {
      for (const s of Object.values(STORES)) if (!r.result.objectStoreNames.contains(s)) r.result.createObjectStore(s);
    };
    return new Store((await done(r)) as IDBDatabase);
  }

  close(): void {
    this.db.close();
  }

  private async get<T>(store: StoreName, key: string): Promise<T | undefined> {
    return (await done(this.db.transaction(store).objectStore(store).get(key))) as T | undefined;
  }

  private async all<T>(store: StoreName): Promise<Map<SlotName, T>> {
    const s = this.db.transaction(store).objectStore(store);
    const [keys, values] = await Promise.all([done(s.getAllKeys()), done(s.getAll())]);
    return new Map((keys as SlotName[]).map((k, i) => [k, (values as T[])[i] as T]));
  }

  enrollment(): Promise<Enrollment | undefined> {
    return this.get(STORES.passkey, ENROLLMENT);
  }

  sealed(): Promise<Map<SlotName, RestSealed>> {
    return this.all(STORES.sealed);
  }

  unlockRecord(): Promise<UnlockRecord | undefined> {
    return this.get(STORES.unlock, UNLOCK);
  }

  unlocked(): Promise<Map<SlotName, WrapSealed>> {
    return this.all(STORES.unlocked);
  }

  /** Every change in one transaction: all of them land, or none. Resolves once it is committed. */
  commit(changes: Change[]): Promise<void> {
    const stores = [...new Set(changes.map((c) => c.store))];
    if (stores.length === 0) return Promise.resolve();
    const tx = this.db.transaction(stores, "readwrite", { durability: "strict" });
    for (const c of changes) {
      const s = tx.objectStore(c.store);
      if ("clear" in c) s.clear();
      else if (c.value === undefined) s.delete(c.key);
      else s.put(c.value, c.key);
    }
    return new Promise((resolve, reject) => {
      tx.oncomplete = () => resolve();
      tx.onerror = () => reject(tx.error);
      tx.onabort = () => reject(tx.error ?? new Error("the key store's transaction was aborted"));
    });
  }
}

export const keyOf = { enrollment: ENROLLMENT, unlock: UNLOCK } as const;
