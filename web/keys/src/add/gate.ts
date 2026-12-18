// The /add page's side of the worker (the onboarding-link spec, D7 steps
// 3–4, D9): the few things the page may ask of the keys, and no more.
//
// - `addSign`: a GET of the person's device list (to seal to each of their
//   machines), a GET of the add link's request by its route, and the POST
//   that claims it. The module refuses any other target as well.
// - `addAdoptDeviceList`, `addState`: the list brought up to date, verified.
// - `addApprove`: the `AddMachine` act built here from the link's route and
//   key hash and the request's name, OS and lapse, never ending more than
//   10 minutes from now, approved by the approval key from `seed` (wiped),
//   then sealed with the code to each machine on the list as the
//   `addMachine` command. The page gets back the POSTs to send and nothing
//   of the act: no approval, no code, no key hash, only sealed bytes.
// - `addPublish`: this browser's approval key, from the same ceremony's
//   `seed` (wiped), put into the person's `approvalKeys` record as the
//   registry holds it (read with `addSign`), where the machines read it
//   (D9): a browser pinned at its pairing publishes its key here, at its
//   first add, since /pair's one request is the restore blob's. Nothing to send when
//   the record holds it already.
// - `addReseal`: this browser's restore blob (D11) sealed again over the
//   list and keys it holds now, under the key from the same ceremony's
//   `seed` (wiped), as the PUT that keeps it under its passkey's credential
//   id: so a registry that rolls a restoring browser's list back can hide
//   no more than what came after this add. Null when this browser has no
//   passkey enrolled.

import type { AddMachine, ApprovalRecordPut, BrowserDevice, CommandPost, ListEntry, SignedRequest } from "gruntas-wasm";
import type { ErrorCode } from "gruntas-protocol";
import { credentialName } from "../passkey/credential.ts";

type Incoming = { op?: unknown; [field: string]: unknown };

/** The worker's keys, as far as the gate uses them (`worker/keys.ts`'s `Keys`). */
export interface Keys {
  use<T>(op: (device: BrowserDevice) => T): Promise<T>;
  /** The passkey this browser's keys are enrolled under (`worker/keys.ts`); none: nothing to re-seal a blob under. */
  credential?(): Promise<Uint8Array | null>;
}

/** A refusal, with the protocol's code for it. */
export class AddError extends Error {
  readonly code: ErrorCode;
  constructor(code: ErrorCode, message: string) {
    super(message);
    this.code = code;
  }
}

const bad = (what: string): never => {
  throw new AddError("bad_request", what);
};
const refuse = (what: string): never => {
  throw new AddError("refused", what);
};
const text = (v: unknown, most: number): v is string => typeof v === "string" && v.length > 0 && v.length <= most;
const bytes = (v: unknown): v is Uint8Array => v instanceof Uint8Array;

/** The ops the gate answers. */
export const ADD_OPS = ["addSign", "addState", "addAdoptDeviceList", "addApprove", "addPublish", "addReseal"] as const;

/** An add link's parts (`gruntas_core::add_link`): route and key hash in base32, the code lowercase. */
export const ROUTE = /^[0-9a-hjkmnp-tv-z]{13}$/;
export const KEY_HASH = /^[0-9a-hjkmnp-tv-z]{16}$/;
export const CODE = /^[2-9a-hjkmnp-tv-z]{8}$/;
const USER = /^[A-Za-z0-9_-]{1,64}$/;

/** The longest an add's act is good for, from when it is signed (D7, `add_machine::MAX_LIFETIME`). */
export const MAX_LIFETIME_MS = 10 * 60 * 1000;

/** What the page may have the worker sign: the device list's pages, the approval keys' record, and the request's read and claim. */
export function addTarget(method: string, target: string): boolean {
  if (method === "GET" && /^\/v1\/users\/[A-Za-z0-9_-]{1,64}\/devices(\?after=\d{1,18})?$/.test(target)) return true;
  if (method === "GET" && /^\/v1\/users\/[A-Za-z0-9_-]{1,64}\/records\/approvalKeys$/.test(target)) return true;
  // This browser's own key wrap, which a restore reads (D11): the module signs only its own.
  if (method === "GET" && /^\/v1\/users\/[A-Za-z0-9_-]{1,64}\/devices\/[0-9a-f]{32}\/key$/.test(target)) return true;
  const m = /^\/v1\/pairing_links\/([^/?]+)(\/claim)?$/.exec(target);
  return m !== null && ROUTE.test(m[1]!) && (method === "GET" ? m[2] === undefined : method === "POST" && m[2] === "/claim");
}

/**
 * D25: what the restore page, `/restore`, may ask on its own port (`hello:
 * "restore"`): `status`, the restore's three ops, and `addSign` for just the
 * two reads a restore makes, the person's device list and this browser's own
 * key wrap. Nothing that approves, publishes or seals.
 */
export const RESTORE_OPS = ["status", "addRestoreOpen", "addRestoreFinish", "addRestoreCancel", "addSign"] as const;

/** Whether the restore page's port answers `m` at all (`RESTORE_OPS`); the add page's own checks then apply as well. */
export function restoreAsks(m: { op?: unknown; method?: unknown; target?: unknown }): boolean {
  if (!(RESTORE_OPS as readonly unknown[]).includes(m.op)) return false;
  if (m.op !== "addSign") return true;
  return m.method !== "POST" && typeof m.target === "string" && (/^\/v1\/users\/[A-Za-z0-9_-]{1,64}\/devices(\?after=\d{1,18})?$/.test(m.target) || /^\/v1\/users\/[A-Za-z0-9_-]{1,64}\/devices\/[0-9a-f]{32}\/key$/.test(m.target));
}

/** An RFC 3339 time in UTC, whole seconds, as the act carries it. */
export function rfc3339(ms: number): string {
  return new Date(Math.floor(ms / 1000) * 1000).toISOString().replace(/\.000Z$/, "Z");
}

/**
 * When the act lapses: `MAX_LIFETIME_MS` from `now`, the click, for a
 * request that hasn't lapsed. The claim that follows the click gives B and
 * the registry ten more minutes from it, so an act bounded by the request
 * instead would lapse while B still waits for an offline machine (B11,
 * advisor m1). The machine refuses one further ahead, whatever the page
 * signed.
 */
export function lapse(requestExpires: string, now: number): string {
  const at = Date.parse(requestExpires);
  if (!Number.isFinite(at)) bad("the request's expiry is not a time");
  if (at <= now) refuse("this add link has expired: on the new machine, run gruntas again for a new one");
  return rfc3339(now + MAX_LIFETIME_MS);
}

export class AddGate {
  private readonly keys: Keys;
  private readonly now: () => number;

  constructor(keys: Keys, now: () => number = Date.now) {
    this.keys = keys;
    this.now = now;
  }

  async answer(m: Incoming): Promise<unknown> {
    switch (m.op) {
      case "addSign": {
        const method = m.method === "POST" ? "POST" : "GET";
        if (!text(m.target, 200) || !addTarget(method, m.target)) refuse(`the add page signs no ${method} ${String(m.target)}`);
        return this.keys.use((d) => d.signRequest(method, m.target as string, this.now()) as SignedRequest);
      }
      case "addState":
        return this.keys.use((d) => d.state());
      case "addAdoptDeviceList":
        if (!Array.isArray(m.entries)) bad("the device list's entries, please");
        return this.keys.use((d) => d.adoptDeviceList(m.entries as ListEntry[]));
      case "addApprove":
        return this.approve(m);
      case "addPublish":
        return this.publish(m);
      case "addReseal":
        return this.reseal(m);
      default:
        return refuse(`${String(m.op)} is not an operation the add page has`);
    }
  }

  /** This browser's approval key from `seed` (wiped) put into `record` (as the registry holds it at `recordRevision`; null: none): the PUT, or null when the record holds the key already. */
  private async publish(m: Incoming): Promise<{ request: SignedRequest | null; fingerprint: string }> {
    const { userId, seed, record, recordRevision } = m;
    try {
      if (!text(userId, 64) || !USER.test(userId)) bad("publishing names the person");
      if (!bytes(seed) || seed.length !== 32) refuse("the approval key is published with your passkey: confirm it first");
      if (!(record === null || record === undefined || bytes(record)) || typeof recordRevision !== "number") bad("publishing takes the record as the registry holds it, and its revision");
      const put = await this.keys.use((d) => d.approvalKeyPut(userId as string, seed as Uint8Array, (record as Uint8Array | null) ?? undefined, recordRevision as number, this.now()) as ApprovalRecordPut);
      return { request: put.unchanged ? null : put.request, fingerprint: put.fingerprint };
    } finally {
      if (bytes(seed)) seed.fill(0);
    }
  }

  /** This browser's restore blob sealed again under the key from `seed` (wiped): the PUT, or null with no passkey enrolled. */
  private async reseal(m: Incoming): Promise<SignedRequest | null> {
    const { userId, account, seed } = m;
    try {
      if (!text(userId, 64) || !USER.test(userId)) bad("a re-seal names the person");
      if (!(account === null || account === undefined || text(account, 254))) bad("a re-seal's account is an email or null");
      if (!bytes(seed) || seed.length !== 32) refuse("a restore blob is sealed with your passkey: confirm it first");
      const id = (await this.keys.credential?.()) ?? null;
      if (!id) return null;
      return await this.keys.use((d) => d.signRestoreReseal(userId as string, (account as string | null) ?? undefined, seed as Uint8Array, credentialName(id), this.now()) as SignedRequest);
    } finally {
      if (bytes(seed)) seed.fill(0);
    }
  }

  /** The act approved with `seed` (wiped) and sealed to each machine on the list. */
  private async approve(m: Incoming): Promise<CommandPost[]> {
    const { userId, route, code, keyHash, name, os, expires, seed } = m;
    try {
      if (!text(userId, 64) || !USER.test(userId)) bad("an add names the person");
      if (!text(route, 13) || !ROUTE.test(route) || !text(code, 8) || !CODE.test(code) || !text(keyHash, 16) || !KEY_HASH.test(keyHash)) bad("an add takes the link's route, code and key hash");
      if (!text(name, 64) || !text(os, 32) || !text(expires, 40)) bad("an add takes the request's name, OS and expiry");
      if (!bytes(seed) || seed.length !== 32) refuse("an add is approved with your passkey: confirm it first");
      const now = this.now();
      const act: AddMachine = { person: userId as string, request: route as string, kind: "machine", keyHash: keyHash as string, name: name as string, os: os as string, expires: lapse(expires as string, now) };
      return await this.keys.use((d) => {
        const machines = d.state().devices.filter((x) => x.kind === "device");
        if (machines.length === 0) refuse("you have no machine on your list to add it");
        const approval = d.approveAddMachine(seed as Uint8Array, act, now);
        return machines.map((x) => d.sealAddMachine(userId as string, x.id, act, approval, code as string, now));
      });
    } finally {
      if (bytes(seed)) seed.fill(0);
    }
  }
}
