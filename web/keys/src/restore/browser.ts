// A fresh browser restored from the person's synced passkey (the
// onboarding-link spec, D11), shared by the two pages that do it: /add,
// before it shows a machine's request, and /restore, which the dashboard
// opens (D25). Apart from any document, so node can test it.
//
// One prompt gives the credential id, the key a rest key is wrapped under and
// the approval seed. The blob kept by that id is read keyless
// (`GET /v1/browser_blobs/:credential_id`), opened in the worker with the
// seed (`addRestoreOpen`), whose restoring keys then sign the reads of the
// person's list and this browser's own key wrap; the worker holds the list to
// the head the blob sealed (a list rolled back from it, or one this browser
// was removed from, restores nothing) and takes up a rotated key before it
// keeps anything (`addRestoreFinish`). Any failure cancels the restore in the
// worker (`addRestoreCancel`), so the blob's keys leave its memory.
//
// The words are each page's: this file says why, as a `RestoreFailure`.

import type { ListEntry, Restored, SignedRequest, State } from "gruntas-wasm";
import { credentialName } from "../passkey/credential.ts";

/** Why a restore restored nothing. */
export type RestoreFailure =
  /** The prompt ended without a passkey, or one without PRF. */
  | "passkey"
  /** No blob is kept under the passkey's id: none was sealed (lock mode, a browser paired before D11), or it was dropped. */
  | "no-blob"
  /** The browser the blob restores was removed from the person's list. */
  | "removed"
  /** The list was started over since that browser was paired (or is another person's). */
  | "reset"
  /** The list didn't match the head the blob sealed: rolled back, or a read raced a change. */
  | "stale"
  /** Anything else: a blob that doesn't read or open, a read that failed. */
  | "failed";

export class RestoreError extends Error {
  readonly reason: RestoreFailure;
  constructor(reason: RestoreFailure) {
    super(`restore: ${reason}`);
    this.reason = reason;
  }
}

/** Why `e` restored nothing: a `RestoreError`'s reason, else the worker's codes in its message, never its text. */
export function restoreReason(e: unknown): RestoreFailure {
  if (e instanceof RestoreError) return e.reason;
  const m = e instanceof Error ? e.message : "";
  if (m.includes("device_removed")) return "removed";
  if (m.includes("device_list_reset")) return "reset";
  if (m.includes("device_list")) return "stale";
  return "failed";
}

/** The worker's `add` port, as a restore calls it. */
export type Call = <T>(op: string, fields?: Record<string, unknown>, transfer?: Transferable[]) => Promise<T>;

/** A registry request signed by the worker as this browser (`addSign`). */
export type Signed = (method: "GET" | "POST", target: string) => Promise<Response>;

/** A signed request, sent to the registry's API with no cookie. */
export function send(api: string, r: SignedRequest, f: typeof fetch = fetch.bind(globalThis)): Promise<Response> {
  const headers: Record<string, string> = { ...r.headers };
  if (r.body !== null) headers["content-type"] = "application/json";
  return f(api + r.target, { method: r.method, headers, body: r.body ?? undefined, credentials: "omit", cache: "no-store", referrerPolicy: "no-referrer" });
}

/** `addSign`'s request, sent. */
export function signer(call: Call, api: string, f?: typeof fetch): Signed {
  return async (method, target) => send(api, await call<SignedRequest>("addSign", { method, target }), f);
}

/** Every page of the person's device list, signed as this browser; `unread()` is thrown when any page doesn't read, or the list is empty. */
export async function deviceList(signed: Signed, userId: string, unread: () => Error): Promise<ListEntry[]> {
  const entries: ListEntry[] = [];
  let after: number | null = null;
  // Every page read, or nothing: a list known to be partial is no list.
  for (let i = 0; ; i++) {
    if (i === 64) throw unread();
    const r = await signed("GET", `/v1/users/${userId}/devices${after === null ? "" : `?after=${after}`}`);
    if (!r.ok) throw unread();
    const page = (await r.json().catch(() => null)) as { entries?: ListEntry[]; next?: number | null } | null;
    if (!page || !Array.isArray(page.entries)) throw unread();
    entries.push(...page.entries.map((e) => ({ entry: e.entry, signatures: e.signatures })));
    if (typeof page.next !== "number") break;
    after = page.next;
  }
  if (entries.length === 0) throw unread();
  return entries;
}

/**
 * This browser's own wrap of the newest user key generation, as
 * `GET …/devices/<me>/key` gives it, for a restore to take up when the
 * list names a generation the blob is behind: null when it doesn't read.
 */
export async function ownWraps(signed: Signed, userId: string, me: string): Promise<{ generation: number; wrappedKey: string; links: string[] } | null> {
  const r = await signed("GET", `/v1/users/${userId}/devices/${me}/key`).catch(() => null);
  const body = r?.ok ? ((await r.json().catch(() => null)) as { generations?: { generation?: unknown; wrapped_previous?: unknown }[]; wraps?: { generation?: unknown; wrapped_key?: unknown }[] } | null) : null;
  const wraps = Array.isArray(body?.wraps) ? body.wraps : [];
  const newest = wraps.reduce<{ generation: number; wrappedKey: string } | null>((best, w) => (typeof w.generation === "number" && typeof w.wrapped_key === "string" && (!best || w.generation > best.generation) ? { generation: w.generation, wrappedKey: w.wrapped_key } : best), null);
  if (!newest) return null;
  // Each generation's wrap of the one before, as the CLI reads them
  // (`links_of`): generation 1 wraps none, and an empty one is none, so
  // neither is handed on as a link that would not open.
  const links = (Array.isArray(body?.generations) ? body.generations : [])
    .filter((g) => typeof g.generation === "number" && g.generation > 1)
    .map((g) => g.wrapped_previous)
    .filter((l): l is string => typeof l === "string" && l !== "");
  return { ...newest, links };
}

const HEX = /^(?:[0-9a-f]{2}){1,4096}$/;
const unhex = (h: string): Uint8Array => Uint8Array.from(h.match(/../g)!, (x) => parseInt(x, 16));

export interface RestoreDeps {
  call: Call;
  /** The registry's API origin. */
  api: string;
  fetch?: typeof fetch;
  /** The one prompt (`passkey.ts`'s `restorePasskey`). */
  restorePasskey(): Promise<{ credentialId: Uint8Array; key: CryptoKey; seed: Uint8Array }>;
  /** Told once the prompt gave a passkey, before anything is read. */
  prompted?(): void;
  /** Every page of the list; a page's own refusal when it doesn't read (`deviceList`). */
  list(userId: string): Promise<ListEntry[]>;
}

/** A browser restored: who it is now, and the approval seed the prompt gave, the caller's to use or wipe. */
export interface RestoredBrowser {
  userId: string;
  account: string | null;
  seed: Uint8Array;
}

/**
 * D11's restore, in one prompt, as the module above says: `run` once, and
 * `abandon` when the page goes.
 */
export class BrowserRestore {
  private readonly d: RestoreDeps;
  /** The token of a restore opened in the worker and not yet finished or cancelled. */
  private token: string | null = null;

  constructor(d: RestoreDeps) {
    this.d = d;
  }

  /**
   * Resolves once the worker kept the keys (it has told every key frame
   * `unlocked`); throws a `RestoreError`, the list's own refusal, or the
   * worker's error (its reason by `restoreReason`), having cancelled the
   * restore and wiped the seed.
   */
  async run(): Promise<RestoredBrowser> {
    const d = this.d;
    let seed: Uint8Array | null = null;
    try {
      let passkey: Awaited<ReturnType<RestoreDeps["restorePasskey"]>>;
      try {
        passkey = await d.restorePasskey();
      } catch {
        throw new RestoreError("passkey");
      }
      seed = passkey.seed;
      d.prompted?.();
      const r = await (d.fetch ?? fetch.bind(globalThis))(`${d.api}/v1/browser_blobs/${credentialName(passkey.credentialId)}`, { method: "GET", credentials: "omit", cache: "no-store", referrerPolicy: "no-referrer" });
      if (r.status === 404) throw new RestoreError("no-blob");
      const blob = r.ok ? ((await r.json().catch(() => null)) as { browser_blob?: { sealed?: unknown } } | null)?.browser_blob?.sealed : null;
      if (typeof blob !== "string" || !HEX.test(blob)) throw new RestoreError("failed");
      const copy = seed.slice();
      const opened = await d.call<Restored & { token: string }>("addRestoreOpen", { credentialId: passkey.credentialId, key: passkey.key, seed: copy, sealed: unhex(blob) }, [copy.buffer as ArrayBuffer]);
      this.token = opened.token;
      const entries = await d.list(opened.userId);
      const wraps = await ownWraps(signer(d.call, d.api, d.fetch), opened.userId, opened.device);
      // The page went meanwhile (`abandon`): cancelled, never finished.
      const token = this.token;
      if (token === null) throw new RestoreError("failed");
      this.token = null;
      await d.call<State>("addRestoreFinish", { token, entries, wraps });
      const restored = { userId: opened.userId, account: opened.account, seed };
      seed = null;
      return restored;
    } catch (e) {
      const token = this.token;
      this.token = null;
      if (token !== null) await d.call("addRestoreCancel", { token }).catch(() => null);
      throw e;
    } finally {
      if (seed && seed.byteLength > 0) seed.fill(0);
    }
  }

  /** The page went (`pagehide`): a restore opened and not yet finished is cancelled in the worker, so the blob's keys leave its memory now rather than at its timeout. */
  abandon(): void {
    const token = this.token;
    this.token = null;
    if (token !== null) void this.d.call("addRestoreCancel", { token }).catch(() => null);
  }
}
