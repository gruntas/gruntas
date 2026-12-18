// A person's first-ever machine on /add (the onboarding-link spec, D12,
// R-ONB2-16), apart from the document, so node can test it. The browser is
// none of their devices, and they have no machine to add one, so the same
// link signs them in and makes this browser their first approver:
//
//   1. `begin`: the fragment is kept in this tab's session storage on the
//      key origin, with when it was kept, and the page goes to the
//      registry's sign-in for /add. That address is fixed: built from the
//      key origin's one app origin (`frame/origin.ts`) and a fixed path,
//      nothing in it from the link, so there is no open redirect and the
//      fragment is never in a return address. Kept ten minutes at most (a
//      link's life), and forgotten at every end.
//   2. `FirstMachine.open`: back on /add with no fragment, the kept one is
//      read, and the request read on the person's session. The registry
//      says there whether claiming it would add their first machine, so a
//      person with machines never spends the link. The page shows the
//      machine (name, OS, how long ago) and the warning, and claims nothing
//      until an armed click (R-ONB2-13's rule, here too).
//   3. `usePasskey` or `skip`: a passkey for this browser, made now, or
//      none. Then the claim, on the session, saying whether this browser
//      will pair (`claim.approver`); the new machine reads that in its
//      mailbox. The registry answers the new machine's own sign-in code,
//      which the page offers as a link to the registry's page for it,
//      ending on "Done. Go back to your terminal." (a new tab: this one
//      stays to pair).
//   4. With a passkey: once the new machine has signed in and registered
//      as the first on a new list, it opens today's pairing and runs A's
//      side under the link's own code; this page relays the worker's B side
//      (`carry`) on the session, as the dashboard relays /pair's. The
//      approval key the passkey gives rides in the pairing, and the machine
//      pins it (D9: the first browser is pinned automatically). Skipped:
//      the machine signs in and registers all the same, and the browser can
//      be paired later.
//
// What leaves the page: the route, in the request's read and claim; the
// claim's `approver`; the pairing's messages (SPAKE2, MAC'd and sealed), on
// the person's own pairing path. The pairing code and the key hash never
// leave this tab: the code goes to the worker alone.
//
// **Its network rule.** The rest of /add signs every request as this
// browser device and sends no cookie. Here the browser is no device yet,
// so the registry knows the person by their signed-in web session alone,
// which a fetch carries only with `credentials: "include"`. That cookie is
// the dashboard's (`__Host-`, on the app origin), so these calls go to the
// app origin (`appOrigin`), never the API's, where no cookie would reach;
// everything else /add sends stays on the API origin. Each such call
// carries the custom header `X-Gruntas-Add`, so it is never a simple
// request: the registry answers it only after a preflight from the key
// origin, and a same-site page can't make it on the person's cookie
// (docs/security/crypto.md, The add page's session calls).
//
// **What can't be checked here.** The new machine's sign-in code is the
// registry's: the machine never shows it, so the page has nothing to hold
// it against, and the registry is the sign-in's authority anyway (D12).
// What binds this browser to the machine that printed the link is the
// pairing: under the fragment's code, which only that machine and this tab
// hold, so a registry that sent the person to another machine's sign-in
// gets no approver out of it.

import { readFragment, WARNING, type Fragment } from "./add.ts";
import { appOrigin } from "../frame/origin.ts";
import { normalizeCode, type RestoreBlob } from "../pair/pair.ts";

/** Where this tab keeps the fragment across the sign-in: its session storage on the key origin. */
export const KEPT = "gruntas-add-first";
/** How long it is kept: a link's ten minutes. */
export const KEPT_MS = 10 * 60 * 1000;
/** The header every session call carries, so none is a simple request. */
export const SESSION_HEADER = "X-Gruntas-Add";
/** Its value, on every session call: add_link_wire.json's `session_header`. */
export const SESSION_HEADER_VALUE = "1";

/** The key origin's own address, as `location` gives it. */
export interface Place {
  protocol: string;
  hostname: string;
  port: string;
}

/** The registry's site for the key origin at `at`: its one app origin, scheme and port kept. */
function site(at: Place): string {
  const o = appOrigin(at);
  if (o === null) throw new Error(`the key origin is served from keys.gruntas.com or keys.gruntas.localhost, not ${at.hostname}`);
  return o;
}

/** The registry's sign-in for /add: one address, the same for every link and every page address (D12). */
export function signInAddress(at: Place): string {
  return `${site(at)}/sign_in/add`;
}

/** A sign-in's code as the registry gives one (1 to 32 letters, digits and `-`). */
const SIGN_IN = /^[A-Za-z0-9-]{1,32}$/;
/** A user id, as a path segment. */
const USER = /^[A-Za-z0-9_-]{1,64}$/;
/** A device id: 32 lowercase hex digits. */
const DEVICE = /^[0-9a-f]{32}$/;

/** The registry's page for the new machine's own sign-in, by its code. */
export function machineSignInAddress(at: Place, code: string): string {
  if (!SIGN_IN.test(code)) throw new Error("not a sign-in's code");
  return `${site(at)}/cli/${code}`;
}

export interface FirstDeps {
  /** This tab's session storage on the key origin. */
  storage: Pick<Storage, "getItem" | "setItem" | "removeItem">;
  /** The key origin's address, which names the registry: its app origin takes every session call. */
  location: Place;
  /** Leaves the page for `url`. */
  go(url: string): void;
  fetch?: typeof fetch;
  now?(): number;
  sleep?(ms: number): Promise<void>;
}

const now = (d: Pick<FirstDeps, "now">) => (d.now ?? Date.now)();

/** The fragment, kept for this tab with when. */
export function keep(fragment: Fragment, d: Pick<FirstDeps, "storage" | "now">): void {
  d.storage.setItem(KEPT, JSON.stringify({ link: `${fragment.route}-${fragment.code}-${fragment.keyHash}`, at: now(d) }));
}

/** Forgets the kept fragment: at every end. */
export function forget(d: Pick<FirstDeps, "storage">): void {
  d.storage.removeItem(KEPT);
}

/** The kept fragment, when it reads and is under ten minutes old; else forgotten. */
export function kept(d: Pick<FirstDeps, "storage" | "now">): Fragment | null {
  const raw = d.storage.getItem(KEPT);
  if (raw === null) return null;
  try {
    const v = JSON.parse(raw) as { link?: unknown; at?: unknown };
    const age = typeof v.at === "number" ? now(d) - v.at : NaN;
    const fragment = typeof v.link === "string" ? readFragment(v.link) : null;
    if (fragment && age >= 0 && age < KEPT_MS) return fragment;
  } catch {
    // Not ours: forgotten below.
  }
  forget(d);
  return null;
}

/** Whether this tab kept a fragment across a sign-in, still fresh. */
export function waiting(d: Pick<FirstDeps, "storage" | "now">): boolean {
  return kept(d) !== null;
}

/** Step 1: the fragment kept for this tab, and the page sent to sign in. */
export function begin(fragment: Fragment, d: FirstDeps): string {
  keep(fragment, d);
  d.go(signInAddress(d.location));
  return "Opening the sign-in…";
}

const AGAIN = "That didn't go through. On the new machine, run gruntas setup again for a new link.";
const HAS_MACHINES = "Your account has machines already, so one of them adds this one. Open the link in a browser you use gruntas on, or on your phone.";
const SIGNED_OUT = "You're not signed in here. Open the link from the new machine again.";
const UNPAIRED = "This browser didn't become an approver. Its sign-in still counts. To pair it later, run gruntas machines add on the new machine.";
// The machine opens its pairing only once it has signed in, so a pairing
// never opened says nothing about a sign-in: most often it wasn't approved.
const RESTORE_UNSAVED = "What your passkey restores this browser from wasn't saved yet: it is saved when you next add a machine from this browser.";

/**
 * What Done says of the restore blob (D11), from what the pairing did about
 * it and how its PUT went (`publishRestoreBlob`): /pair's cases, said on
 * /add; null when it was kept.
 */
export function restoreNote(restore: RestoreBlob | undefined, outcome: "kept" | "none" | "failed"): string | null {
  if (restore === "lockMode") return "Lock mode is on, so your passkey won't restore this browser on a new computer.";
  if (restore === "tooLarge") return "Your passkey can't restore this browser on a new computer: what it would keep is over the size the server holds.";
  if (restore === "sealed" && outcome !== "kept") return RESTORE_UNSAVED;
  return null;
}

const NOT_SIGNED_IN = "The new machine didn't finish signing in in time. On it, run gruntas setup again.";

/** The person's session, on the registry's app origin, where its cookie is: JSON, the cookie, the custom header, no referrer. */
async function session(d: FirstDeps, method: "GET" | "POST" | "PUT" | "DELETE", target: string, body?: unknown): Promise<{ status: number; json: Record<string, unknown> | null }> {
  const r = await (d.fetch ?? fetch.bind(globalThis))(site(d.location) + target, {
    method,
    credentials: "include",
    cache: "no-store",
    referrerPolicy: "no-referrer",
    headers: { [SESSION_HEADER]: SESSION_HEADER_VALUE, ...(body === undefined ? {} : { "content-type": "application/json" }) },
    ...(body === undefined ? {} : { body: JSON.stringify(body) }),
  });
  const json = (await r.json().catch(() => null)) as Record<string, unknown> | null;
  return { status: r.status, json };
}

const errorCode = (json: Record<string, unknown> | null): unknown => (json?.error as { code?: unknown } | undefined)?.code;

/** Untrusted text from the registry, drawn with textContent: printable, one line, bounded. */
function clean(s: unknown, most: number): string | null {
  if (typeof s !== "string") return null;
  const t = s.replace(/[\p{Cc}\p{Cf}\p{Zl}\p{Zp}]/gu, "").trim();
  return t.length > 0 && t.length <= most ? t : null;
}

const hex = (b: Uint8Array) => Array.from(b, (x) => x.toString(16).padStart(2, "0")).join("");
const unhex = (h: string) => Uint8Array.from(h.match(/../g) ?? [], (x) => parseInt(x, 16));

/** The relay's trouble: `gone` when the pairing has ended and the worker should hear it. */
export class RelayError extends Error {
  readonly gone: boolean;
  constructor(gone: boolean, message: string) {
    super(message);
    this.gone = gone;
  }
}

/**
 * The person's one pairing, on their session, as the dashboard relays
 * /pair's: `GET /v1/users/<id>/pairing` finds the one the new machine
 * opened, and the browser's steps are `PUT …/pairing/<step>`.
 */
export class SessionRelay {
  private readonly d: FirstDeps;
  private readonly user: string;

  constructor(d: FirstDeps, user: string) {
    this.d = d;
    this.user = user;
  }

  private get path(): string {
    return `/v1/users/${this.user}/pairing`;
  }

  private sleep(ms: number): Promise<void> {
    return (this.d.sleep ?? ((t) => new Promise((r) => setTimeout(r, t))))(ms);
  }

  /** The machine whose pairing waits for this browser, once it has opened one, by `deadline`. */
  async opened(deadline: number, every = 1000): Promise<string> {
    while (now(this.d) < deadline) {
      const r = await session(this.d, "GET", this.path).catch(() => null);
      const p = r?.status === 200 ? r.json : null;
      const machine = (p?.initiator_device as { id?: unknown } | undefined)?.id;
      if (p?.state === "open" && !p.joiner_message && typeof machine === "string" && DEVICE.test(machine)) return machine;
      await this.sleep(every);
    }
    throw new RelayError(false, "the new machine didn't open its pairing in time");
  }

  async put(step: string, field: string, message: Uint8Array): Promise<void> {
    const r = await session(this.d, "PUT", `${this.path}/${step}`, { pairing: { [field]: hex(message) } });
    if (r.status !== 200) throw new RelayError(r.status === 404 || r.status === 409 || r.status === 410, `the registry refused the pairing's ${step} (${r.status})`);
  }

  async await(field: "initiator_message" | "sealed_reply", deadline: number, every = 500): Promise<Uint8Array> {
    while (now(this.d) < deadline) {
      const r = await session(this.d, "GET", this.path);
      if (r.status === 404 || r.status === 410) throw new RelayError(true, "the pairing has ended");
      const v = r.json?.[field];
      if (typeof v === "string" && v.length > 0) return unhex(v);
      if (r.json?.state === "dead") throw new RelayError(true, "the pairing ended at the other end");
      await this.sleep(every);
    }
    throw new RelayError(true, "the pairing took too long");
  }
}

/** What the worker said once paired: the account the machine named, and what the pairing did about the restore blob (D11). */
export interface Paired {
  account: string | null;
  restore: RestoreBlob | undefined;
}

/** The worker's pairing port, as the page holds it: requests, and the events it pushes. */
export interface PairingPort {
  call(op: string, fields?: Record<string, unknown>, transfer?: Transferable[]): Promise<unknown>;
  /** Set by `carry`: every event the worker pushes on this port. */
  onEvent: (e: Record<string, unknown>) => void;
}

/**
 * Carries the worker's pairing messages to the registry and the machine's
 * back, until the acknowledgement is out and the worker says it paired
 * (resolves, with the account the machine named and what the pairing did
 * about the restore blob, D11), or the pairing ends
 * (rejects). The Mini App's `carry`, on the session's relay.
 */
export function carry(relay: SessionRelay, port: PairingPort, deadline: number): Promise<Paired> {
  return new Promise((resolve, reject) => {
    const queue: Record<string, unknown>[] = [];
    let busy = false;
    let acked = false;
    let paired: Paired | null = null;
    const step = async (e: Record<string, unknown>) => {
      if (e.kind === "pairing" && e.state === "failed") throw new Error((e.error as { message?: string } | undefined)?.message ?? "the pairing failed");
      if (e.kind === "pairing" && e.state === "paired") {
        paired = { account: typeof e.account === "string" ? e.account : null, restore: typeof e.restore === "string" ? (e.restore as RestoreBlob) : undefined };
        if (acked) resolve(paired);
        return;
      }
      if (e.event !== "pairing") return;
      const { step, message: m } = e.outgoing as { step: string; message: Uint8Array };
      if (step === "hello") {
        await relay.put("join", "joiner_message", m);
        await port.call("pairingMessage", { step: "spake", message: await relay.await("initiator_message", deadline) });
      } else if (step === "confirmation") {
        await relay.put("confirmation", "joiner_confirmation", m);
        await port.call("pairingMessage", { step: "reply", message: await relay.await("sealed_reply", deadline) });
      } else if (step === "acknowledgement") {
        await relay.put("acknowledgement", "joiner_ack", m);
        acked = true;
        if (paired) resolve(paired);
      }
    };
    const drain = async () => {
      if (busy) return;
      busy = true;
      try {
        while (queue.length) await step(queue.shift()!);
      } catch (e) {
        port.onEvent = () => {};
        queue.length = 0;
        if (e instanceof RelayError && e.gone) await port.call("pairingMessage", { step: "ended" }).catch(() => {});
        reject(e);
      } finally {
        busy = false;
      }
    };
    port.onEvent = (e) => {
      queue.push(e);
      void drain();
    };
  });
}

/** What the first-machine page shows. */
export type FirstView =
  | { kind: "opening" }
  /** The request, before the armed click: nothing claimed yet. */
  | { kind: "consent"; name: string; os: string; askedSeconds: number }
  /** The passkey for this browser, or none. */
  | { kind: "passkey"; name: string }
  | { kind: "working"; message: string }
  /** The new machine's sign-in, to approve in a new tab; `pairing` while this browser waits to pair. */
  | { kind: "sign-in"; name: string; href: string; pairing: boolean }
  /** `restore`: what the page says of a restore blob not kept (D11), null when it was. */
  | { kind: "done"; name: string; approver: boolean; restore?: string | null }
  | { kind: "cancelled" }
  | { kind: "failed"; why: string };

/** The page's words for a view: title, the request's line, the message, and its one action's words. */
export function firstCopy(v: FirstView): { title: string; detail: string | null; message: string; action: string | null } {
  const plain = (message: string, title = "Gruntas") => ({ title, detail: null, message, action: null });
  switch (v.kind) {
    case "opening":
      return plain("Opening…");
    case "consent":
      return { title: "Add your first machine?", detail: `${v.name} · ${v.os} · asked ${v.askedSeconds} seconds ago`, message: WARNING, action: `Continue with ${v.name}` };
    case "passkey":
      return { title: "Approve your next machines from here?", detail: null, message: "A passkey lets this browser approve the machines you add later. You can skip it and pair a browser later.", action: "Use a passkey" };
    case "working":
      return plain(v.message);
    case "sign-in":
      return { title: `Sign in ${v.name}`, detail: null, message: v.pairing ? "Approve its sign-in in the tab that opens. Keep this tab open: it becomes your approver once the machine is signed in." : "Approve its sign-in in the tab that opens, then go back to your terminal.", action: `Approve ${v.name}'s sign-in` };
    case "done":
      return plain((v.approver ? `Done. ${v.name} is signed in, and this browser approves your new machines.` : `Done. ${v.name} is signed in.`) + (v.restore ? ` ${v.restore}` : ""));
    case "cancelled":
      return plain("Cancelled. Nothing was added.");
    case "failed":
      return plain(v.why);
  }
}

/** What the page lends the flow: the session, the worker's pairing port and the passkey. */
export interface FirstPage extends FirstDeps {
  show(v: FirstView): void;
  /** This browser's name and OS, as /pair names one. */
  me: { name: string; os: string };
  /** The worker's pairing port. */
  port: PairingPort;
  /**
   * Makes this browser's passkey, enrolls it in the worker, and answers the
   * approval key's seed (32 bytes, the caller's to wipe once handed on).
   * Throws when the person cancels it.
   */
  approver(name: string): Promise<Uint8Array>;
  /**
   * Kept once paired: whose browser this is, for /add and /inbox, and
   * whether it keeps a restore blob; then the blob the pairing sealed is
   * published, as /pair does (D11). Answers what the page says of a blob
   * not kept, null when it was.
   */
  paired(userId: string, p: Paired): Promise<string | null>;
}

/** The first-machine flow on /add, from the return from the sign-in to Done. */
export class FirstMachine {
  private fragment: Fragment | null = null;
  private name = "";
  private claimedAt = 0;
  private busy = false;
  private readonly p: FirstPage;

  constructor(p: FirstPage) {
    this.p = p;
  }

  private fail(why: string): void {
    forget(this.p);
    this.p.show({ kind: "failed", why });
  }

  /** Step 2: the kept fragment, the request read and shown. False when nothing was kept. */
  async open(): Promise<boolean> {
    const fragment = kept(this.p);
    if (!fragment) return false;
    this.fragment = fragment;
    this.p.show({ kind: "opening" });
    try {
      const r = await session(this.p, "GET", `/v1/pairing_links/${fragment.route}`);
      const code = errorCode(r.json);
      if (r.status === 401 && code === "unauthorized") return (this.fail(SIGNED_OUT), true);
      // A person with a list is answered only as a browser device of theirs.
      if ((r.status === 401 || r.status === 403) && code !== "unauthorized") return (this.fail(HAS_MACHINES), true);
      if (r.status === 410) return (this.fail("This link has expired. On the new machine, run gruntas setup again for a new one."), true);
      const l = r.status === 200 ? (r.json?.pairing_link as Record<string, unknown> | undefined) : undefined;
      if (!l || l.state !== "open") return (this.fail(AGAIN), true);
      if (l.first_machine !== true) return (this.fail(HAS_MACHINES), true);
      const name = clean(l.name, 64);
      const os = clean(l.os, 32);
      const created = typeof l.created_at === "string" ? Date.parse(l.created_at) : NaN;
      if (!name || !os || Number.isNaN(created)) return (this.fail(AGAIN), true);
      this.name = name;
      this.p.show({ kind: "consent", name, os, askedSeconds: Math.max(0, Math.round((now(this.p) - created) / 1000)) });
    } catch {
      this.fail(AGAIN);
    }
    return true;
  }

  /** The armed click: on to the passkey. Nothing is claimed yet. */
  confirm(): void {
    if (!this.fragment) return;
    this.p.show({ kind: "passkey", name: this.name });
  }

  cancel(): void {
    this.fragment = null;
    forget(this.p);
    this.p.show({ kind: "cancelled" });
  }

  /** Step 3, with a passkey; then step 4 once the machine is signed in. */
  async usePasskey(): Promise<void> {
    if (!this.fragment || this.busy) return;
    this.busy = true;
    let seed: Uint8Array | undefined;
    let relaying = false;
    try {
      this.p.show({ kind: "working", message: "Creating this browser's passkey…" });
      try {
        seed = await this.p.approver(this.p.me.name);
      } catch {
        // The passkey didn't finish: nothing is claimed, and skipping is still open.
        this.p.show({ kind: "passkey", name: this.name });
        return;
      }
      const claimed = await this.claim(true);
      if (!claimed) return;
      const deadline = this.claimedAt + KEPT_MS;
      const relay = new SessionRelay(this.p, claimed.userId);
      let machine: string;
      try {
        machine = await relay.opened(deadline);
      } catch {
        return this.p.show({ kind: "failed", why: NOT_SIGNED_IN });
      }
      // This page relays the pairing only while it runs one: registered
      // now, and dropped at its end, so a dashboard's /pair in the same
      // worker is never handed this page's frames, or this one its.
      await this.p.port.call("pairRelay");
      relaying = true;
      const done = carry(relay, this.p.port, deadline);
      const fragment = this.fragment;
      const approvalSeed = seed;
      seed = undefined;
      try {
        // Transferred to the worker, which wipes it; wiped here too, for a port that copies.
        await this.p.port.call("pairBegin", { name: this.p.me.name, os: this.p.me.os, userId: claimed.userId, aDevice: machine, code: normalizeCode(fragment.code), approvalSeed }, [approvalSeed.buffer as ArrayBuffer]);
      } finally {
        // A transferred buffer is detached: nothing left here to wipe.
        if (approvalSeed.byteLength > 0) approvalSeed.fill(0);
      }
      const paired = await done;
      const restore = await this.p.paired(claimed.userId, paired).catch(() => RESTORE_UNSAVED);
      this.fragment = null;
      this.p.show({ kind: "done", name: this.name, approver: true, restore });
    } catch {
      this.p.show({ kind: "failed", why: UNPAIRED });
    } finally {
      if (seed && seed.byteLength > 0) seed.fill(0);
      if (relaying) await this.p.port.call("pairUnrelay").catch(() => {});
      this.busy = false;
    }
  }

  /** Step 3, skipped: the claim says this browser won't pair, and the machine signs in all the same. */
  async skip(): Promise<void> {
    if (!this.fragment || this.busy) return;
    this.busy = true;
    try {
      if (await this.claim(false)) this.fragment = null;
    } finally {
      this.busy = false;
    }
  }

  /** The claim, once, on the session; then the machine's sign-in offered. Null when it failed (said). */
  private async claim(approver: boolean): Promise<{ userId: string } | null> {
    const fragment = this.fragment!;
    // Once: whatever comes of the claim, the link is spent, and a reload starts nothing.
    forget(this.p);
    try {
      const r = await session(this.p, "POST", `/v1/pairing_links/${fragment.route}/claim`, { claim: { approver } });
      const l = r.status === 200 ? (r.json?.pairing_link as Record<string, unknown> | undefined) : undefined;
      if (!l) return (this.fail(AGAIN), null);
      if (l.first_machine !== true) return (this.fail(HAS_MACHINES), null);
      if (typeof l.sign_in !== "string" || !SIGN_IN.test(l.sign_in) || typeof l.user_id !== "string" || !USER.test(l.user_id)) return (this.fail(AGAIN), null);
      this.claimedAt = now(this.p);
      this.p.show({ kind: "sign-in", name: this.name, href: machineSignInAddress(this.p.location, l.sign_in), pairing: approver });
      return { userId: l.user_id };
    } catch {
      return (this.fail(AGAIN), null);
    }
  }
}
