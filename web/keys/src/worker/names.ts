// The machine names record in the worker (the machine names spec, R-NAME-1,
// R-NAME-3, R-NAME-10; MN05): what Settings → Devices asks the key frame,
// `namesOpen`, `namesWrite` and `namesConflict` (protocol.ts). The
// dashboard fetches and sends, as for every record: the key origin makes no
// network request. Here the record it brings is opened against the pin of
// the last good one this origin kept, and kept when it is good; a change is
// made with the module's rules, which are the CLI's (`BrowserDevice.names*`).
//
// The kept record is the registry's sealed bytes and their revision, in
// this origin's IndexedDB by person: nothing in it opens without the user
// keys, so it outlives a lock, as the pin it carries must.

import type { BrowserDevice, NamesChange, NamesOutcome, NamesView } from "gruntas-wasm";
import type { NamesRecord } from "../../../../crates/gruntas-wasm/ts/protocol.ts";
import type { Keys } from "./keys.ts";

/** Where the last good record is kept, per person. */
export interface NamesKept {
  load(userId: string): Promise<NamesRecord | null>;
  save(userId: string, record: NamesRecord): Promise<void>;
}

export interface NamesRequest {
  userId: string;
  record: NamesRecord | null;
  tailscale?: Record<string, string>;
}

/** Every names op, one after another: each loads, opens and saves the kept record whole, so two tabs cannot keep an older record over a newer one. */
let queue: Promise<unknown> = Promise.resolve();

/** The record the dashboard brought, opened against the kept one's pin, and kept when good; then `then`, on what it opened, in the same turn of the keys. */
function opened<T>(k: Keys, kept: NamesKept, m: NamesRequest, then: (view: NamesView, d: BrowserDevice) => T): Promise<T> {
  const run = queue.then(() => openedNow(k, kept, m, then));
  queue = run.catch(() => undefined);
  return run;
}

async function openedNow<T>(k: Keys, kept: NamesKept, m: NamesRequest, then: (view: NamesView, d: BrowserDevice) => T): Promise<T> {
  const last = await kept.load(m.userId);
  const [view, out] = await k.use((d) => {
    const view = d.namesOpen(m.userId, last?.sealed, last?.revision ?? 0, m.record?.sealed, m.record?.revision ?? 0, m.tailscale, Date.now());
    return [view, then(view, d)] as const;
  });
  if (view.refused === null && m.record) await kept.save(m.userId, m.record);
  return out;
}

export function namesOpen(k: Keys, kept: NamesKept, m: NamesRequest): Promise<NamesView> {
  return opened(k, kept, m, (view) => view);
}

export function namesWrite(k: Keys, kept: NamesKept, m: NamesRequest & { device: string; change: NamesChange }): Promise<NamesOutcome> {
  return opened(k, kept, m, (_, d) => d.namesWrite(m.userId, m.device, m.change, Date.now()));
}

export function namesConflict(k: Keys, kept: NamesKept, m: NamesRequest): Promise<NamesOutcome> {
  return opened(k, kept, m, (_, d) => d.namesRetry(m.userId, Date.now()));
}

/** The kept records in this origin's IndexedDB: one row a person. */
export const idbNames: NamesKept = {
  async load(userId) {
    const db = await openDb();
    try {
      return await new Promise((resolve, reject) => {
        const r = db.transaction("names").objectStore("names").get(userId);
        r.onsuccess = () => {
          const v = r.result as { sealed?: unknown; revision?: unknown } | undefined;
          resolve(v && v.sealed instanceof Uint8Array && typeof v.revision === "number" ? { sealed: v.sealed, revision: v.revision } : null);
        };
        r.onerror = () => reject(r.error);
      });
    } finally {
      db.close();
    }
  },
  async save(userId, record) {
    const db = await openDb();
    try {
      await new Promise<void>((resolve, reject) => {
        const t = db.transaction("names", "readwrite", { durability: "strict" });
        t.objectStore("names").put({ sealed: record.sealed, revision: record.revision }, userId);
        t.oncomplete = () => resolve();
        t.onerror = () => reject(t.error);
      });
    } finally {
      db.close();
    }
  },
};

function openDb(): Promise<IDBDatabase> {
  return new Promise((resolve, reject) => {
    const r = indexedDB.open("gruntas-machine-names", 1);
    r.onupgradeneeded = () => r.result.createObjectStore("names");
    r.onsuccess = () => resolve(r.result);
    r.onerror = () => reject(r.error);
  });
}
