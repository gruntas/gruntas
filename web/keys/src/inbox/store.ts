// The inbox's side of the central store (central state D18–D20, CS09): the
// cache the page keeps, and the one feed it follows. The worker opens and
// checks every record (`gate.ts`, the module's `store*` ops); this file only
// carries bytes: the cache to and from IndexedDB, the registry's answers to
// the worker.
//
// The cache holds sealed records, pins and the id key's record, sealed:
// nothing in it opens without the user keys the worker holds, so it is kept
// as it is. The inbox draws from it before the network answers, then from
// each page of the feed.

import type { SignedRequest, StoreView } from "gruntas-wasm";

/** How long a feed poll is held when nothing changed (the registry's most, `LONGEST_WAIT`). */
const WAIT_S = 25;
/** How long to rest after a poll that failed, before the next. */
const REST_MS = 5_000;

export interface StoreDeps {
  call<T>(op: string, fields?: Record<string, unknown>, transfer?: Transferable[]): Promise<T>;
  /** Sends a signed request to the registry. */
  send(r: SignedRequest, signal?: AbortSignal): Promise<Response>;
  userId: string;
  cache?: StoreCache;
}

/** Where the page keeps the store's cache, per person. */
export interface StoreCache {
  load(userId: string): Promise<Uint8Array | null>;
  save(userId: string, bytes: Uint8Array): Promise<void>;
}

const unhex = (h: string) => Uint8Array.from(h.match(/../g) ?? [], (x) => parseInt(x, 16));

/** The cache in the key origin's IndexedDB: one row a person, the bytes the worker gave. */
export const idbCache: StoreCache = {
  async load(userId) {
    const db = await openDb();
    try {
      return await new Promise((resolve, reject) => {
        const r = db.transaction("store").objectStore("store").get(userId);
        r.onsuccess = () => resolve(r.result instanceof Uint8Array ? r.result : null);
        r.onerror = () => reject(r.error);
      });
    } finally {
      db.close();
    }
  },
  async save(userId, bytes) {
    const db = await openDb();
    try {
      await new Promise<void>((resolve, reject) => {
        const t = db.transaction("store", "readwrite");
        t.objectStore("store").put(bytes, userId);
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
    const r = indexedDB.open("gruntas-inbox-store", 1);
    r.onupgradeneeded = () => r.result.createObjectStore("store");
    r.onsuccess = () => resolve(r.result);
    r.onerror = () => reject(r.error);
  });
}

/** The store as this page follows it. */
export class Store {
  private readonly d: StoreDeps;
  private stop = new AbortController();
  /** The registry holds a store this person's machines write to: their id key is there. */
  keyed = false;
  /** This page opened the worker's store for this person already. */
  private opened = false;

  constructor(deps: StoreDeps) {
    this.d = deps;
  }

  private get(target: string, signal?: AbortSignal): Promise<Response> {
    return this.d.call<SignedRequest>("inboxSign", { target }).then((r) => this.d.send(r, signal));
  }

  /** What the cache draws, before any network answer; null when it holds nothing to draw. */
  async cached(): Promise<StoreView | null> {
    // An open read again (the inbox refreshed) keeps what the worker holds for this person: its newer pins and Sent answers are saved first.
    if (this.opened) await this.save();
    this.opened = true;
    const bytes = await this.d.cache?.load(this.d.userId).catch(() => null);
    const view = await this.d.call<StoreView>("inboxStoreOpen", { userId: this.d.userId, cache: bytes ?? null });
    this.keyed = view.keyed;
    return view.keyed ? view : null;
  }

  /** The id key and the approval keys as the registry holds them, then the feed to its end: the view, or null when the registry holds no store for this person. */
  async catchUp(): Promise<StoreView | null> {
    const record = async (kind: string) => {
      const r = await this.get(`/v1/users/${this.d.userId}/records/${kind}`);
      if (!r.ok) return null;
      const { record: rec } = (await r.json()) as { record?: { sealed?: string; revision?: number } };
      return rec?.sealed && typeof rec.revision === "number" ? { sealed: unhex(rec.sealed), revision: rec.revision } : null;
    };
    const [idKey, approval] = await Promise.all([record("id_key"), record("approvalKeys")]);
    if (!idKey && !this.keyed) return null;
    let view = await this.d.call<StoreView>("inboxStoreKeys", { idKey: idKey?.sealed ?? null, idKeyRevision: idKey?.revision ?? 0, approvalKeys: approval?.sealed ?? null, approvalRevision: approval?.revision ?? 0 });
    this.keyed = view.keyed;
    view = (await this.page(view.cursor, 0)) ?? view;
    while (view.more) view = (await this.page(view.cursor, 0)) ?? { ...view, more: false };
    await this.save();
    return view;
  }

  /** One page of the feed after `since`, applied; null when the registry has no store. A cursor past its end starts again. */
  private async page(since: number, wait: number, signal?: AbortSignal): Promise<StoreView | null> {
    const r = await this.get(`/v1/users/${this.d.userId}/state/feed?since=${since}&wait=${wait}`, signal);
    if (r.status === 422) return this.page(0, 0, signal);
    if (!r.ok) return null;
    const body = new Uint8Array(await r.arrayBuffer());
    return this.d.call<StoreView>("inboxStoreFeed", { since, body });
  }

  private async save(): Promise<void> {
    if (!this.d.cache) return;
    const bytes = await this.d.call<Uint8Array>("inboxStoreCache").catch(() => null);
    if (bytes) await this.d.cache.save(this.d.userId, bytes).catch(() => {});
  }

  /** The store as it shows now: an offline holder's age moves with the clock. */
  view(): Promise<StoreView> {
    return this.d.call<StoreView>("inboxStoreView");
  }

  /** Follows the feed, held `WAIT_S` at a time, handing each page's view to `seen`, until `close`. */
  follow(from: number, seen: (v: StoreView) => void): void {
    const signal = this.stop.signal;
    void (async () => {
      let cursor = from;
      while (!signal.aborted) {
        try {
          const v = await this.page(cursor, WAIT_S, signal);
          if (signal.aborted) return;
          if (!v) {
            await rest(REST_MS, signal);
            continue;
          }
          if (v.cursor !== cursor || v.more) {
            seen(v);
            void this.save();
          }
          cursor = v.cursor;
        } catch {
          await rest(REST_MS, signal);
        }
      }
    })();
  }

  /** Stops following the feed. */
  close(): void {
    this.stop.abort();
    this.stop = new AbortController();
  }
}

function rest(ms: number, signal: AbortSignal): Promise<void> {
  return new Promise((resolve) => {
    const t = setTimeout(resolve, ms);
    signal.addEventListener("abort", () => {
      clearTimeout(t);
      resolve();
    });
  });
}
