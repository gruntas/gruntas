// The /add page's own logic (the onboarding-link spec, D7 steps 3–4, D8,
// D9, D18), apart from the document it runs in, so node can test it.
//
// The new machine prints `gruntas.com/add#<route>-<code>-<key>`, a bare
// redirect to `keys.gruntas.com/add` carrying the fragment, which no server
// sees. This page reads the fragment, fetches the request by its route with
// a request the worker signed as this browser, and shows who is asking. One
// armed click, then the passkey's approval ceremony, and the worker signs
// the `AddMachine` act and seals it with the code to each of the person's
// machines as the `addMachine` command; the page claims the request and
// sends the sealed POSTs, says Done, and takes the fragment out of history.
//
// An unpaired browser with the person's synced passkey is restored here
// (D11), in one prompt: the prompt gives the credential id, the key a rest
// key is wrapped under and the approval seed; the blob kept by that id is
// read keyless, opened in the worker and held to the person's list; then the
// request is fetched and shown, and the armed click signs with the seed the
// prompt gave, asking for no passkey again.
//
// What leaves the page: the route, in the path of the request's read and its
// claim; the device list's reads; and the sealed commands. The code, the key
// hash and the act travel only inside the seal.

import type { CommandPost, ListEntry, Restored, SignedRequest, State } from "gruntas-wasm";
import type { Status } from "gruntas-protocol";
import { CODE, KEY_HASH, ROUTE } from "./gate.ts";
import { credentialName } from "../passkey/credential.ts";

/** A link's fragment, read: exact lengths and lowercase alphabets, or nothing (`add_link::Fragment`). */
export interface Fragment {
  route: string;
  code: string;
  keyHash: string;
}

export function readFragment(hash: string): Fragment | null {
  const parts = hash.replace(/^#/, "").split("-");
  if (parts.length !== 3) return null;
  const [route, code, keyHash] = parts as [string, string, string];
  return ROUTE.test(route) && CODE.test(code) && KEY_HASH.test(keyHash) ? { route, code, keyHash } : null;
}

/** The one link the new machine prints and shows as its QR (`add_link::LINK_BASE`). */
export const LINK_BASE = "https://gruntas.com/add";

/**
 * The fragment, `#<route>-<code>-<key>`, of what a scanner read (the Mini
 * App's scan route, R-ONB2-14), when it is exactly an add link as the new
 * machine prints it; null for anything else.
 */
export function addLinkFromScan(text: unknown): string | null {
  if (typeof text !== "string" || !text.startsWith(`${LINK_BASE}#`)) return null;
  const hash = text.slice(LINK_BASE.length);
  return readFragment(hash) ? hash : null;
}

/** The registry's request, as `GET /v1/pairing_links/:route` gives it (add_link_wire.json, `fetch`). */
export interface Request {
  name: string;
  os: string;
  createdAt: string;
  expiresAt: string;
}

/** What the page says. */
export type View =
  | { kind: "opening" }
  | { kind: "bad-link" }
  | { kind: "unpaired" }
  | { kind: "locked" }
  | { kind: "no-account" }
  | { kind: "unpinned" }
  | { kind: "request"; name: string; os: string; askedSeconds: number; account: string | null }
  | { kind: "restoring" }
  | { kind: "working" }
  | { kind: "done"; name: string }
  | { kind: "cancelled" }
  | { kind: "failed"; why: string };

/** What a view says: the title, the request's line, the message, and the Add button's words when it shows. */
export interface Copy {
  title: string;
  detail: string | null;
  message: string;
  add: string | null;
}

/**
 * A browser paired without its approval key that never published one: no
 * machine can have pinned it (D9), so it asks for no passkey, and says the
 * two ways to approve from it.
 */
export const UNPINNED = "This browser was paired without its approval key, so your machines won't take its approval yet. To approve from it, remove it in Settings and pair it again, or publish its key in Settings and pin it on one of your machines with gruntas remote full.";

export const WARNING = "It will read every session on your machines. Only continue if you just installed gruntas on it yourself. Nobody at Gruntas will send you this link.";

/**
 * The page's words for `v` (the spec's approved copy, R-ONB2-13). The
 * account is the one this browser's pairing named (`Person.account`): the
 * pairing machine's word, which it had from the registry at pairing, held
 * to an email's shape; never an answer the registry gives this page. A
 * browser paired before it was kept says "your account".
 */
export function copy(v: View): Copy {
  const plain = (message: string, title = "Gruntas"): Copy => ({ title, detail: null, message, add: null });
  switch (v.kind) {
    case "opening":
      return plain("Opening…");
    case "bad-link":
      return plain("This isn't a whole add link. Copy it again from the new machine.");
    case "unpaired":
      return plain("This browser isn't one of your devices yet.", "Add a machine");
    case "locked":
      return plain("Unlock this browser's keys with your passkey to add the machine.");
    case "no-account":
      return plain("This browser doesn't know your account yet. Open your inbox once, then the link again.");
    case "unpinned":
      return plain(UNPINNED);
    case "request":
      return { title: `Add a machine to ${v.account ?? "your account"}?`, detail: `${v.name} · ${v.os} · asked ${v.askedSeconds} seconds ago`, message: WARNING, add: `Add ${v.name}` };
    case "restoring":
      return plain("Restoring this browser from your passkey…");
    case "working":
      return plain("Adding…");
    case "done":
      return plain(`Done. ${v.name} is joining.`);
    case "cancelled":
      return plain("Cancelled. Nothing was added.");
    case "failed":
      return plain(v.why);
  }
}

/** A button arms this long after it shows (as /inbox's and the popup's do). */
export const ARM_MS = 800;

/** Untrusted text from the registry, as the page may draw it: printable, one line, bounded. */
export function clean(s: unknown, most: number): string | null {
  if (typeof s !== "string") return null;
  const t = s.replace(/[\p{Cc}\p{Cf}\p{Zl}\p{Zp}]/gu, "").trim();
  return t.length > 0 && t.length <= most ? t : null;
}

export interface Deps {
  /** The worker's `add` port. */
  call<T>(op: string, fields?: Record<string, unknown>, transfer?: Transferable[]): Promise<T>;
  /** The registry's API origin. */
  api: string;
  /** The person, as pairing kept them; null when nothing is kept. */
  userId: string | null;
  /** The account this browser's pairing named (`Person.account`); null for a browser paired before it was kept. */
  account?: string | null;
  /**
   * Whether this browser's pairing carried its approval key for the machine
   * to pin (`Person.approval`). Absent: taken as carried.
   */
  approval?: boolean;
  /**
   * The approval key's fingerprint this browser published (`Person.fingerprint`),
   * null when it never did. A published key may be pinned at a terminal
   * (`approvalPins`, which the machines count), so only a browser with
   * neither a carried key nor a published one is told it can't approve.
   */
  fingerprint?: string | null;
  /** Whether this browser keeps a restore blob (`Person.restore`), which an add seals again; absent: none. */
  restore?: boolean;
  /** The approval ceremony: a passkey asked with user verification, and the seed it derives. */
  stepUp(): Promise<Uint8Array>;
  /** A restore's one prompt (D11, `passkey.ts`'s `restorePasskey`): the credential id, the passkey's key, and the approval seed. */
  restorePasskey?(): Promise<{ credentialId: Uint8Array; key: CryptoKey; seed: Uint8Array }>;
  /** Keeps who this browser is now, once restored (`assistant/person.ts`). */
  remember?(p: { userId: string; account: string | null; restore: true }): void;
  /** Takes the fragment out of the address bar and the history entry. */
  clearFragment(): void;
  /** Draws a view. */
  show(v: View): void;
  /**
   * The routes this tab claimed (the key origin's session storage): a
   * claimed request it reads again is its own, to send again, not someone
   * else's approval. Kept in memory when not given.
   */
  claimed?: { has(route: string): boolean; add(route: string): void };
  fetch?: typeof fetch;
  now?: () => number;
}

/**
 * A failure the page says in fixed words. `final`: the link can't be used
 * again, so the fragment leaves the address bar and history.
 */
class Refused extends Error {
  readonly final: boolean;
  constructor(message: string, final: boolean) {
    super(message);
    this.final = final;
  }
}

const EXPIRED = "This link has expired. On the new machine, run gruntas again for a new one.";
const USED = "This link was already used. If the new machine isn't joining, run gruntas on it again for a new link.";
const TRY_AGAIN = "The request didn't go through. Try the link again.";
const NO_BLOB = "This passkey has no browser to restore. Add this machine with a code instead, from one of your machines: gruntas devices add";
const REMOVED = "The browser this passkey restores was removed from your list, so nothing was restored. Add this machine with a code instead, from one of your machines: gruntas devices add";
const STALE = "Your list of machines didn't match what this passkey's browser last saw, so nothing was restored. Try again.";
/** The list was started over since this browser was paired (or is another person's): a retry can't help. */
const RESET = "Your list of machines was started over since this passkey's browser was paired, so it can't be restored. Pair this browser again, from one of your machines: gruntas devices add";
const NOT_RESTORED = "This browser wasn't restored. Try again.";

/** A restore's refusal in the page's words: the worker's codes, never its text. */
function restoreRefusal(e: unknown): Refused {
  if (e instanceof Refused) return e;
  const m = e instanceof Error ? e.message : "";
  if (m.includes("device_removed")) return new Refused(REMOVED, false);
  if (m.includes("device_list_reset")) return new Refused(RESET, false);
  if (m.includes("device_list")) return new Refused(STALE, false);
  return new Refused(NOT_RESTORED, false);
}

const HEX = /^(?:[0-9a-f]{2}){1,4096}$/;
const unhex = (h: string): Uint8Array => Uint8Array.from(h.match(/../g)!, (x) => parseInt(x, 16));
/** The approval ceremony didn't finish (the Mini App says it with Face ID's name). */
export const PASSKEY_DIDNT_FINISH = "The passkey didn't finish, so nothing was added. Try the link again.";

/** The registry's refusals of a read or a claim, in the page's words: never its status or its text. */
function refusal(status: number, code: string): Refused {
  if (code === "expired" || status === 410) return new Refused(EXPIRED, true);
  if (code === "already_claimed") return new Refused(USED, true);
  if (code === "link_approvals_locked") return new Refused("Link approvals are off for your account. Add the machine with a code.", true);
  if (code === "not_found" || status === 404) return new Refused("No machine is asking with this link. It may have been approved elsewhere, or it has lapsed.", true);
  return new Refused(TRY_AGAIN, false);
}

/** The registry's error code in a refusal's body, or "". */
async function errorCode(r: Response): Promise<string> {
  const body = (await r.json().catch(() => ({}))) as { error?: { code?: unknown } };
  return typeof body.error?.code === "string" ? body.error.code : "";
}

/** In-memory `Deps.claimed`. */
function claimedHere(): NonNullable<Deps["claimed"]> {
  const routes = new Set<string>();
  return { has: (r) => routes.has(r), add: (r) => void routes.add(r) };
}

export class AddPage {
  private readonly d: Deps;
  private fragment: Fragment | null = null;
  private request: Request | null = null;
  private shownAt = 0;
  private busy = false;
  /** Done, cancelled, or failed for good: nothing re-opens it. */
  private ended = false;
  private readonly claimed: NonNullable<Deps["claimed"]>;
  private userId: string | null;
  private account: string | null;
  /** Whether this browser's pairing carried its approval key (`Deps.approval`); a restored browser's did, its blob being sealed under that key's seed. */
  private approval: boolean | undefined;
  /** Whether this browser keeps a restore blob to seal again at an add (`Deps.restore`); a restored browser does. */
  private restoring: boolean;
  /** The approval seed a restore's one prompt gave, for the armed click (D11); wiped when the page forgets the link. */
  private held: Uint8Array | null = null;
  /** The token of a restore opened in the worker and not yet finished or cancelled (`restore`). */
  private restoreToken: string | null = null;
  private wipeTimer: ReturnType<typeof setTimeout> | undefined;

  constructor(d: Deps) {
    this.d = d;
    this.claimed = d.claimed ?? claimedHere();
    this.userId = d.userId;
    this.account = d.account ?? null;
    this.approval = d.approval;
    this.restoring = d.restore === true;
  }

  private now(): number {
    return (this.d.now ?? Date.now)();
  }

  private async send(r: SignedRequest): Promise<Response> {
    const headers: Record<string, string> = { ...r.headers };
    if (r.body !== null) headers["content-type"] = "application/json";
    return (this.d.fetch ?? fetch.bind(globalThis))(this.d.api + r.target, { method: r.method, headers, body: r.body ?? undefined, credentials: "omit", cache: "no-store", referrerPolicy: "no-referrer" });
  }

  private async signed(method: "GET" | "POST", target: string): Promise<Response> {
    return this.send(await this.d.call<SignedRequest>("addSign", { method, target }));
  }

  private async refused(r: Response): Promise<never> {
    throw refusal(r.status, await errorCode(r));
  }

  /** Says `e` in fixed words; one the link can't come back from also takes the fragment out of history. */
  private failed(e: unknown, otherwise: string): void {
    this.wipeHeld();
    const final = e instanceof Refused && e.final;
    if (final) {
      this.ended = true;
      this.forget();
    }
    this.d.show({ kind: "failed", why: e instanceof Refused ? e.message : otherwise });
  }

  /**
   * The keys locked (the worker's `locked` event): the page asks again only
   * while it waits on the person (a request or the unlock on screen), never
   * over an add under way or one that ended.
   */
  async locked(hash: string): Promise<void> {
    if (this.busy || this.ended) return;
    this.wipeHeld();
    await this.open(hash);
  }

  /** The page opened with `hash`: the link read, the keys' state asked, the request fetched and shown. */
  async open(hash: string): Promise<void> {
    this.d.show({ kind: "opening" });
    this.request = null;
    this.fragment = readFragment(hash);
    if (!this.fragment) {
      this.ended = true;
      this.d.clearFragment();
      return this.d.show({ kind: "bad-link" });
    }
    const status = await this.d.call<Status>("status");
    if (!status.paired) return this.d.show({ kind: "unpaired" });
    if (status.locked) return this.d.show({ kind: "locked" });
    if (!this.userId) return this.d.show({ kind: "no-account" });
    if (this.approval === false && !this.d.fingerprint) return this.d.show({ kind: "unpinned" });
    try {
      const r = await this.signed("GET", `/v1/pairing_links/${this.fragment.route}`);
      if (!r.ok) await this.refused(r);
      const l = ((await r.json()) as { pairing_link?: Record<string, unknown> }).pairing_link ?? {};
      const name = clean(l.name, 64);
      const os = clean(l.os, 32);
      const createdAt = typeof l.created_at === "string" ? l.created_at : "";
      const expiresAt = typeof l.expires_at === "string" ? l.expires_at : "";
      // Claimed by this tab, whose orders didn't all go out: its to send again.
      const ours = l.state === "claimed" && this.claimed.has(this.fragment.route);
      if (l.state !== "open" && !ours) throw new Refused(l.state === "claimed" ? USED : EXPIRED, true);
      if (!name || !os || !Number.isFinite(Date.parse(createdAt)) || !Number.isFinite(Date.parse(expiresAt))) throw new Refused("The request didn't read. Try the link again.", false);
      this.request = { name, os, createdAt, expiresAt };
      this.shownAt = this.now();
      this.d.show({ kind: "request", name, os, askedSeconds: Math.max(0, Math.round((this.now() - Date.parse(createdAt)) / 1000)), account: this.account });
    } catch (e) {
      this.failed(e, "The request didn't load. Try the link again.");
    }
  }

  /** Whether the Add button is armed: shown `ARM_MS` ago, a request on screen, nothing under way. */
  armed(): boolean {
    return this.request !== null && !this.busy && this.now() - this.shownAt >= ARM_MS;
  }

  /** How long until the Add button arms, in ms (0 or less: armed); null while it can't (no request on screen, or an add under way). */
  armsIn(): number | null {
    if (this.request === null || this.busy) return null;
    return ARM_MS - (this.now() - this.shownAt);
  }

  /** The page came back into view: the Add button waits `ARM_MS` again. */
  rearm(): void {
    if (this.request) this.shownAt = this.now();
  }

  /** The Add button. Inert until armed; then the passkey, the act sealed to each machine, the claim and the commands sent. */
  async add(): Promise<void> {
    if (!this.armed() || !this.fragment || !this.request || !this.userId) return;
    this.busy = true;
    const { route, code, keyHash } = this.fragment;
    const { name, os, expiresAt } = this.request;
    const userId = this.userId;
    // A restore's prompt gave the seed already (D11): the click asks for no passkey.
    let seed: Uint8Array | null = this.held;
    this.held = null;
    try {
      try {
        seed ??= await this.d.stepUp();
      } catch {
        throw new Refused(PASSKEY_DIDNT_FINISH, false);
      }
      this.d.show({ kind: "working" });
      await this.machines(userId);
      await this.publish(userId, seed.slice());
      // The restore blob sealed again over the list just taken (D11), sent
      // once the add went through: a registry rolling a restoring browser's
      // list back can then hide nothing from before this add.
      const reseal = this.restoring ? await this.reseal(userId, seed.slice()) : null;
      const posts = await this.d.call<CommandPost[]>("addApprove", { userId, route, code, keyHash, name, os, expires: expiresAt, seed }, [seed.buffer as ArrayBuffer]);
      seed = null;
      // Claimed once. A claim that reads `already_claimed` is taken as made
      // (its answer may have been lost) and the orders go out: each machine
      // takes a request once, and only the claim's machine pairs, so a
      // second order adds nothing.
      if (!this.claimed.has(route)) {
        const claim = await this.signed("POST", `/v1/pairing_links/${route}/claim`);
        const refused = claim.ok ? "" : await errorCode(claim);
        if (!claim.ok && refused !== "already_claimed") throw refusal(claim.status, refused);
        this.claimed.add(route);
      }
      let sent = 0;
      for (const post of posts) if ((await this.send(post.request).catch(() => null))?.ok) sent++;
      if (sent === 0) throw new Refused("None of your machines could be reached. Open the link again to retry.", false);
      this.ended = true;
      this.busy = false;
      this.forget();
      this.d.show({ kind: "done", name });
      // The add stands whether or not it is kept: the next add seals it again.
      if (reseal) await this.send(reseal).catch(() => null);
    } catch (e) {
      this.busy = false;
      this.failed(e, "It wasn't added. Try the link again.");
    } finally {
      // Handed to the worker it is detached (empty) here, and filling that would throw.
      if (seed && seed.byteLength > 0) seed.fill(0);
    }
  }

  /** Cancel: nothing is signed, and the link is forgotten. */
  cancel(): void {
    if (this.busy) return;
    this.ended = true;
    this.forget();
    this.d.show({ kind: "cancelled" });
  }

  private forget(): void {
    this.request = null;
    this.fragment = null;
    this.wipeHeld();
    this.d.clearFragment();
  }

  /**
   * D11: this unpaired browser restored from the person's synced passkey, in
   * one prompt. The blob kept by the prompt's credential id is read keyless
   * and opened with the prompt's approval seed in the worker, whose restoring
   * keys sign the person's list and their own key wrap; the worker holds the
   * list to the blob (a list rolled back from the head it sealed, or one this
   * browser was removed from, restores nothing) and takes up a rotated key
   * before it keeps anything. Then who this browser is is kept, the request
   * fetched and shown, and the seed waits for the armed click. Any failure
   * cancels the restore in the worker and wipes the seed.
   */
  async restore(hash: string): Promise<void> {
    if (this.busy || this.ended || !this.d.restorePasskey) return;
    this.busy = true;
    let seed: Uint8Array | null = null;
    try {
      let passkey: Awaited<ReturnType<NonNullable<Deps["restorePasskey"]>>>;
      try {
        passkey = await this.d.restorePasskey();
      } catch {
        throw new Refused("The passkey didn't finish, so nothing was restored. Try again.", false);
      }
      seed = passkey.seed;
      this.d.show({ kind: "restoring" });
      const r = await (this.d.fetch ?? fetch.bind(globalThis))(`${this.d.api}/v1/browser_blobs/${credentialName(passkey.credentialId)}`, { method: "GET", credentials: "omit", cache: "no-store", referrerPolicy: "no-referrer" });
      if (r.status === 404) throw new Refused(NO_BLOB, false);
      const blob = r.ok ? ((await r.json().catch(() => null)) as { browser_blob?: { sealed?: unknown } } | null)?.browser_blob?.sealed : null;
      if (typeof blob !== "string" || !HEX.test(blob)) throw new Refused(NOT_RESTORED, false);
      const copy = seed.slice();
      const opened = await this.d.call<Restored & { token: string }>("addRestoreOpen", { credentialId: passkey.credentialId, key: passkey.key, seed: copy, sealed: unhex(blob) }, [copy.buffer as ArrayBuffer]);
      this.restoreToken = opened.token;
      const entries = await this.list(opened.userId);
      const wraps = await this.ownWraps(opened.userId, opened.device);
      const token = this.restoreToken;
      if (token === null) throw new Refused(NOT_RESTORED, false);
      this.restoreToken = null;
      await this.d.call<State>("addRestoreFinish", { token, entries, wraps });
      this.userId = opened.userId;
      this.account = opened.account;
      this.approval = true;
      this.restoring = true;
      this.d.remember?.({ userId: opened.userId, account: opened.account, restore: true });
      this.held = seed;
      seed = null;
    } catch (e) {
      const token = this.restoreToken;
      this.restoreToken = null;
      if (token !== null) await this.d.call("addRestoreCancel", { token }).catch(() => null);
      this.busy = false;
      this.failed(restoreRefusal(e), NOT_RESTORED);
      return;
    } finally {
      if (seed && seed.byteLength > 0) seed.fill(0);
    }
    this.busy = false;
    await this.open(hash);
    if (this.request) {
      // The seed waits no longer than the request it is for.
      const left = Date.parse(this.request.expiresAt) - this.now();
      this.wipeTimer = setTimeout(() => this.wipeHeld(), Math.max(0, left));
    } else {
      this.wipeHeld();
    }
  }

  /**
   * The page went (`pagehide`): the held seed wiped, and a restore opened
   * and not yet finished cancelled in the worker, so the blob's keys leave
   * its memory now rather than at its timeout.
   */
  abandon(): void {
    this.wipeHeld();
    const token = this.restoreToken;
    this.restoreToken = null;
    if (token !== null) void this.d.call("addRestoreCancel", { token }).catch(() => null);
  }

  /** The seed a restore's prompt gave, wiped: the page went away, the keys locked, or its request ended. */
  wipeHeld(): void {
    clearTimeout(this.wipeTimer);
    this.held?.fill(0);
    this.held = null;
  }

  /**
   * This browser's approval key, from `seed` (wiped), in the person's
   * `approvalKeys` record, where the machines take approvers from (D9): a
   * browser pinned at its pairing publishes it here, at its first add. A
   * record that holds it already is left as it is. Any failure fails the add
   * before anything is signed.
   */
  private async publish(userId: string, seed: Uint8Array): Promise<void> {
    const unpublished = new Refused("This browser's approval key couldn't be published, so nothing was added. Try the link again.", false);
    try {
      const r = await this.signed("GET", `/v1/users/${userId}/records/approvalKeys`);
      if (!r.ok && r.status !== 404) throw unpublished;
      const held = r.ok ? ((await r.json().catch(() => null)) as { record?: { sealed?: unknown; revision?: unknown } } | null) : null;
      const sealed = typeof held?.record?.sealed === "string" && /^([0-9a-f]{2})+$/.test(held.record.sealed) ? held.record.sealed : null;
      const revision = typeof held?.record?.revision === "number" ? held.record.revision : null;
      if (r.ok && (sealed === null || revision === null)) throw unpublished;
      const record = sealed === null ? null : Uint8Array.from(sealed.match(/../g)!, (h) => parseInt(h, 16));
      const put = await this.d.call<{ request: SignedRequest | null }>("addPublish", { userId, seed, record, recordRevision: revision ?? 0 }, [seed.buffer as ArrayBuffer]);
      if (put.request && !(await this.send(put.request).catch(() => null))?.ok) throw unpublished;
    } catch {
      throw unpublished;
    } finally {
      // Handed to the worker, it is detached here, and filling it would throw.
      if (seed.byteLength > 0) seed.fill(0);
    }
  }

  /** The restore blob's PUT, sealed again under the key from `seed` (wiped); null when it can't be (no passkey, a key behind its list): the add goes on. */
  private async reseal(userId: string, seed: Uint8Array): Promise<SignedRequest | null> {
    try {
      return await this.d.call<SignedRequest | null>("addReseal", { userId, account: this.account, seed }, [seed.buffer as ArrayBuffer]);
    } catch {
      return null;
    } finally {
      if (seed.byteLength > 0) seed.fill(0);
    }
  }

  /**
   * This browser's own wrap of the newest user key generation, as
   * `GET …/devices/<me>/key` gives it, for a restore to take up when the
   * list names a generation the blob is behind: null when it doesn't read.
   */
  private async ownWraps(userId: string, me: string): Promise<{ generation: number; wrappedKey: string; links: string[] } | null> {
    const r = await this.signed("GET", `/v1/users/${userId}/devices/${me}/key`).catch(() => null);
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

  /** The device list brought up to date, so the order goes to every machine on it now. */
  private async machines(userId: string): Promise<State> {
    return this.d.call<State>("addAdoptDeviceList", { entries: await this.list(userId) });
  }

  /** Every page of the person's device list, signed as this browser. */
  private async list(userId: string): Promise<ListEntry[]> {
    const entries: ListEntry[] = [];
    let after: number | null = null;
    // Every page read, or the add fails: an order sealed to a list known to
    // be stale could miss a machine added since.
    const unread = new Refused("Your machines' list didn't load, so nothing was added. Try the link again.", false);
    for (let i = 0; ; i++) {
      if (i === 64) throw unread;
      const r = await this.signed("GET", `/v1/users/${userId}/devices${after === null ? "" : `?after=${after}`}`);
      if (!r.ok) throw unread;
      const page = (await r.json().catch(() => null)) as { entries?: ListEntry[]; next?: number | null } | null;
      if (!page || !Array.isArray(page.entries)) throw unread;
      entries.push(...page.entries.map((e) => ({ entry: e.entry, signatures: e.signatures })));
      if (typeof page.next !== "number") break;
      after = page.next;
    }
    if (entries.length === 0) throw unread;
    return entries;
  }
}
