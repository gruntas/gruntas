// The Mini App page's handle on its worker (`tg/worker.ts`), and the
// 60-second lock (the Telegram spec, D4, R-TG-3). TG09 and TG11 reach the
// keys through `Vault.call`, and unlock with `Vault.unlock`.
//
// Locking terminates the worker: the module, the keys and everything the
// worker held leave memory with it, and the next unlock starts a fresh one
// that opens the sealed blob again.

import type { Bridge } from "./bridge.ts";
import { unlockKey } from "./biometry.ts";

export const WORKER_PATH = "/tg-worker.js";

/** How long the Mini App may be hidden before it locks. */
export const LOCK_AFTER_MS = 60_000;

interface TrustedTypes {
  createPolicy(name: string, rules: { createScriptURL(url: string): string }): { createScriptURL(url: string): unknown };
}

let policy: { createScriptURL(url: string): unknown } | null = null;

/** The worker, under the one Trusted Types policy the headers allow, which makes exactly its URL. */
function startWorker(): Worker {
  const tt = (globalThis as { trustedTypes?: TrustedTypes }).trustedTypes;
  if (tt && policy === null)
    policy = tt.createPolicy("keys-worker", {
      createScriptURL(url) {
        if (url !== WORKER_PATH) throw new TypeError(`${url} is not the Mini App's worker`);
        return url;
      },
    });
  const url = policy ? policy.createScriptURL(WORKER_PATH) : WORKER_PATH;
  return new Worker(url as string, { type: "module", name: "gruntas-telegram" });
}

export type Reply = { id: string; ok: true; result: unknown } | { id: string; ok: false; error: { code: string; message: string } };

export class VaultError extends Error {
  readonly code: string;
  constructor(code: string, message: string) {
    super(message);
    this.code = code;
  }
}

export class Vault {
  private worker: Worker | null = null;
  private readonly waiting = new Map<string, (r: Reply) => void>();
  private n = 0;
  /** Told of everything the worker pushes: pairing's messages and events, `locked`. */
  onEvent: (e: Record<string, unknown>) => void = () => {};
  /** Told when the vault locks. */
  onLock: () => void = () => {};

  private ensure(): Worker {
    if (this.worker) return this.worker;
    const w = startWorker();
    w.onmessage = ({ data }) => {
      const m = data as Reply | Record<string, unknown>;
      if (typeof m.id === "string" && "ok" in m) {
        this.waiting.get(m.id)?.(m as Reply);
        this.waiting.delete(m.id);
      } else this.onEvent(m as Record<string, unknown>);
    };
    this.worker = w;
    return w;
  }

  /** Whether a worker is running: false once locked, until the next call starts one. */
  get running(): boolean {
    return this.worker !== null;
  }

  /** One request to the worker; its result, or a `VaultError`. */
  call<T = unknown>(op: string, fields: Record<string, unknown> = {}, transfer: Transferable[] = []): Promise<T> {
    const w = this.ensure();
    const id = String(++this.n);
    return new Promise<T>((resolve, reject) => {
      this.waiting.set(id, (r) => (r.ok ? resolve(r.result as T) : reject(new VaultError(r.error.code, r.error.message))));
      w.postMessage({ ...fields, op, id }, transfer);
    });
  }

  /** One Face ID, and the keys in memory. */
  async unlock(bridge: Bridge): Promise<void> {
    const key = await unlockKey(bridge);
    await this.call("unlock", { key });
  }

  /** The keys out of memory: the worker ends. */
  lock(): void {
    if (!this.worker) return;
    this.worker.terminate();
    this.worker = null;
    for (const [, f] of this.waiting) f({ id: "", ok: false, error: { code: "locked", message: "the keys were locked" } });
    this.waiting.clear();
    this.onLock();
  }
}

/**
 * Locks `vault` once `doc` has been hidden for `ms`: a timer while hidden,
 * and the time checked again on return, since a hidden page's timers may
 * not run. Returns the listener's remover.
 */
export function lockWhenHidden(doc: Pick<Document, "hidden" | "addEventListener" | "removeEventListener">, vault: Pick<Vault, "lock">, ms = LOCK_AFTER_MS, now: () => number = Date.now): () => void {
  let hiddenAt: number | null = null;
  let timer: ReturnType<typeof setTimeout> | undefined;
  const changed = () => {
    if (doc.hidden) {
      hiddenAt ??= now();
      clearTimeout(timer);
      timer = setTimeout(() => vault.lock(), ms);
      return;
    }
    clearTimeout(timer);
    if (hiddenAt !== null && now() - hiddenAt >= ms) vault.lock();
    hiddenAt = null;
  };
  doc.addEventListener("visibilitychange", changed);
  return () => {
    clearTimeout(timer);
    doc.removeEventListener("visibilitychange", changed);
  };
}
