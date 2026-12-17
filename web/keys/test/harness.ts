// The browser tests' page (test/keys.test.mjs drives it): the key store,
// the passkey code and the worker's ports, reachable from Playwright as
// `window.harness`. Built into dist-test/ only, never into the site.

import { createPasskey, passkeyKey, unlockKey, PasskeyError } from "../src/passkey/passkey";
import { Keys, KeyError, UNLOCK_MS } from "../src/worker/keys";
import { BrowserDevice, loadModule, registryOrigin } from "../src/worker/module";
import { Store, STORES } from "../src/worker/store";

/** A clock the test moves. */
const clock = { now: Date.now() };

/** Every slot's bytes the module handed out, copied before they were sealed. */
const plaintext: { slot: string; bytes: number[] }[] = [];

function recordingDevice(): BrowserDevice {
  const d = new BrowserDevice(registryOrigin());
  const take = d.takeWrites.bind(d);
  d.takeWrites = () => {
    const writes = take();
    for (const w of writes) if (w.bytes) plaintext.push({ slot: w.slot, bytes: [...w.bytes] });
    return writes;
  };
  return d;
}

let keys: Keys | undefined;
let store: Store | undefined;

/** Anything IndexedDB holds, as plain data: bytes as numbers, a CryptoKey as what it says of itself. */
function plain(v: unknown): unknown {
  if (v instanceof CryptoKey) return { cryptoKey: { type: v.type, extractable: v.extractable, algorithm: v.algorithm.name, usages: v.usages } };
  if (v instanceof Uint8Array) return { bytes: [...v] };
  if (v instanceof ArrayBuffer) return { bytes: [...new Uint8Array(v)] };
  if (Array.isArray(v)) return v.map(plain);
  if (v && typeof v === "object") return Object.fromEntries(Object.entries(v).map(([k, x]) => [k, plain(x)]));
  return v;
}

async function dump(name: string): Promise<Record<string, Record<string, unknown>>> {
  const db = await new Promise<IDBDatabase>((resolve, reject) => {
    const r = indexedDB.open(name);
    r.onsuccess = () => resolve(r.result);
    r.onerror = () => reject(r.error);
  });
  const out: Record<string, Record<string, unknown>> = {};
  for (const s of db.objectStoreNames) {
    const st = db.transaction(s).objectStore(s);
    const [ks, vs] = await Promise.all(
      [st.getAllKeys(), st.getAll()].map((r) => new Promise<unknown[]>((resolve, reject) => ((r.onsuccess = () => resolve(r.result)), (r.onerror = () => reject(r.error))))),
    );
    out[s] = Object.fromEntries((ks ?? []).map((k, i) => [String(k), plain((vs ?? [])[i])]));
  }
  db.close();
  return out;
}

function error(e: unknown): { code?: string; reason?: string; message: string } {
  if (e instanceof KeyError) return { code: e.code, message: e.message };
  if (e instanceof PasskeyError) return { reason: e.reason, message: e.message };
  return { message: String(e) };
}

async function attempt<T>(f: () => Promise<T>): Promise<{ ok: true; value: T } | { ok: false; error: ReturnType<typeof error> }> {
  try {
    return { ok: true, value: await f() };
  } catch (e) {
    return { ok: false, error: error(e) };
  }
}

/** A port to the SharedWorker, as `role`, with requests answered in order. */
function worker(role: "frame" | "popup" | "pairing") {
  const w = new SharedWorker(new URL("/worker.js", location.origin), { type: "module", name: "gruntas-keys" });
  const events: unknown[] = [];
  const waiting = new Map<string, (r: unknown) => void>();
  let n = 0;
  w.port.onmessage = (e) => {
    const r = e.data as { id?: string; kind?: string };
    if (r.kind === "event") events.push(r);
    else waiting.get(r.id ?? "")?.(r), waiting.delete(r.id ?? "");
  };
  w.port.postMessage({ hello: role });
  return {
    events,
    ask(message: Record<string, unknown>): Promise<unknown> {
      const id = String(++n);
      return new Promise((resolve) => {
        waiting.set(id, resolve);
        w.port.postMessage({ ...message, id });
      });
    },
  };
}

let frame: ReturnType<typeof worker> | undefined;

const harness = {
  UNLOCK_MS,
  STORES,
  dump,
  plaintext,
  setClock(ms: number) {
    clock.now = ms;
  },
  advance(ms: number) {
    clock.now += ms;
  },
  /** A `Keys` over its own database, on the test's clock: one per simulated worker. */
  async open(db: string) {
    await loadModule();
    store?.close();
    store = await Store.open(db);
    keys = new Keys(store, recordingDevice, () => clock.now);
    return keys.status();
  },
  createPasskey: (name: string) => attempt(() => createPasskey(name).then((p) => ({ credentialLength: p.credentialId.length, keyExtractable: p.key.extractable, discoverable: p.discoverable }))),
  async enroll(name: string) {
    return attempt(async () => {
      const p = await createPasskey(name);
      return keys!.enroll(p.credentialId, p.key);
    });
  },
  unlock: () => attempt(async () => keys!.unlockWith(await unlockKey(store))),
  lock: () => attempt(() => keys!.lock()),
  status: () => attempt(() => keys!.status()),
  /** Pairing as far as a browser goes alone: its device and signing keys made and kept. */
  pairStart: (code: string) => attempt(() => keys!.use((d) => d.pairStart("Chromium on Linux", "linux", "user", "00112233445566778899aabbccddeeff", code).length)),
  /** An operation that needs the keys: `locked` while they are, a refusal of the bytes otherwise. */
  openBoard: () => attempt(() => keys!.use((d) => d.openBoard("00112233445566778899aabbccddeeff", new Uint8Array([1, 2, 3])))),
  state: () => attempt(() => keys!.use((d) => d.state())),
  /** The real worker, through a frame port and a pairing port. */
  async workerEnroll(name: string) {
    return attempt(async () => {
      const p = await createPasskey(name);
      return worker("pairing").ask({ op: "enroll", credentialId: p.credentialId, key: p.key });
    });
  },
  async workerUnlock() {
    return attempt(async () => (frame ??= worker("frame")).ask({ op: "unlock", key: await unlockKey() }));
  },
  frameAsk(message: Record<string, unknown>) {
    return (frame ??= worker("frame")).ask(message);
  },
  frameEvents: () => (frame ??= worker("frame")).events,
  popupAsk: (message: Record<string, unknown>) => worker("popup").ask(message),
  /** Moves the stored unlock's expiry, as time passing (or a hand on the store) would, for the next worker to read. */
  async setStoredExpiry(db: string, at: number) {
    const s = await Store.open(db);
    const r = await s.unlockRecord();
    if (r) await s.commit([{ store: STORES.unlock, key: "unlock", value: { ...r, expiresAt: at } }]);
    s.close();
    return r !== undefined;
  },
  /**
   * D11: a restore opened in `Keys` (`worker.ts`'s `addRestoreOpen`), with a
   * fresh passkey. `blob`: "garbage" has the real module open bytes that are
   * no blob, which it refuses; "ok" stands for a blob that opened (the
   * module's own tests open real ones), so the lifecycle around it is real.
   */
  restoreOpen: (blob: "ok" | "garbage") =>
    attempt(async () => {
      const p = await createPasskey("Chromium on Linux");
      const r = await keys!.restoreOpen(p.credentialId, p.key, (d) => (blob === "ok" ? d.state().paired : d.restoreOpen(new Uint8Array(32).fill(7), new Uint8Array(120).fill(1))));
      return r.token;
    }),
  /** The restore `token` names, finished: here the module's `state`, standing for its `restoreFinish`. */
  restoreFinish: (token: unknown) => attempt(() => keys!.restoreFinish(token, (d) => d.state().paired)),
  restoreCancel: (token: unknown) => attempt(() => keys!.restoreCancel(token)),
  setRestoreTimeout(ms: number) {
    keys!.restoreTimeoutMs = ms;
  },
  /** Another tab's pairing, as far as storage goes: its passkey enrolled, then its reply's user keys and list kept. */
  async pairElsewhere(db: string) {
    return attempt(async () => {
      const p = await createPasskey("Chromium on Linux");
      await keys!.enroll(p.credentialId, p.key);
      const s = await Store.open(db);
      await s.commit([
        { store: STORES.sealed, key: "user-keys", value: { ct: new Uint8Array(8), epk: new Uint8Array(65), iv: new Uint8Array(12) } },
        { store: STORES.sealed, key: "device-list", value: { ct: new Uint8Array(8), epk: new Uint8Array(65), iv: new Uint8Array(12) } },
      ]);
      s.close();
      return true;
    });
  },
  /** An unlock with a key from some other passkey's PRF output. */
  unlockWithAnother: () => attempt(async () => keys!.unlockWith(await passkeyKey(crypto.getRandomValues(new Uint8Array(32)).buffer))),
};

(window as unknown as { harness: typeof harness }).harness = harness;
document.title = "ready";
