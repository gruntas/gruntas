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
// What leaves the page: the route, in the path of the request's read and its
// claim; the device list's reads; and the sealed commands. The code, the key
// hash and the act travel only inside the seal.

import type { CommandPost, ListEntry, SignedRequest, State } from "gruntas-wasm";
import type { Status } from "gruntas-protocol";
import { CODE, KEY_HASH, ROUTE } from "./gate.ts";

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
  | { kind: "request"; name: string; os: string; askedSeconds: number; account: string | null }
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

const WARNING = "It will read every session on your machines. Only continue if you just installed gruntas on it yourself. Nobody at Gruntas will send you this link.";

/**
 * The page's words for `v` (the spec's approved copy, R-ONB2-13). The
 * account is the one this browser's pairing named (`Person.account`), never
 * the registry's answer; a browser paired before it was kept says "your
 * account".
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
    case "request":
      return { title: `Add a machine to ${v.account ?? "your account"}?`, detail: `${v.name} · ${v.os} · asked ${v.askedSeconds} seconds ago`, message: WARNING, add: `Add ${v.name}` };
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
  /** The approval ceremony: a passkey asked with user verification, and the seed it derives. */
  stepUp(): Promise<Uint8Array>;
  /** Takes the fragment out of the address bar and the history entry. */
  clearFragment(): void;
  /** Draws a view. */
  show(v: View): void;
  fetch?: typeof fetch;
  now?: () => number;
}

class Refused extends Error {}

/** The registry's refusals of a read or a claim, in the page's words. */
function refusal(status: number, code: string): string {
  if (code === "expired" || status === 410) return "This link has expired. On the new machine, run gruntas again for a new one.";
  if (code === "already_claimed") return "This machine was already approved.";
  if (code === "link_approvals_locked") return "Link approvals are off for your account. Add the machine with a code.";
  if (code === "not_found" || status === 404) return "No machine is asking with this link. It may have been approved elsewhere, or it has lapsed.";
  return `The request didn't go through (${status}). Try the link again.`;
}

export class AddPage {
  private readonly d: Deps;
  private fragment: Fragment | null = null;
  private request: Request | null = null;
  private shownAt = 0;
  private busy = false;

  constructor(d: Deps) {
    this.d = d;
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
    const body = (await r.json().catch(() => ({}))) as { error?: { code?: unknown } };
    const code = typeof body.error?.code === "string" ? body.error.code : "";
    throw new Refused(refusal(r.status, code));
  }

  /** The page opened with `hash`: the link read, the keys' state asked, the request fetched and shown. */
  async open(hash: string): Promise<void> {
    this.d.show({ kind: "opening" });
    this.fragment = readFragment(hash);
    if (!this.fragment) return this.d.show({ kind: "bad-link" });
    const status = await this.d.call<Status>("status");
    if (!status.paired) return this.d.show({ kind: "unpaired" });
    if (status.locked) return this.d.show({ kind: "locked" });
    if (!this.d.userId) return this.d.show({ kind: "no-account" });
    try {
      const r = await this.signed("GET", `/v1/pairing_links/${this.fragment.route}`);
      if (!r.ok) await this.refused(r);
      const l = ((await r.json()) as { pairing_link?: Record<string, unknown> }).pairing_link ?? {};
      const name = clean(l.name, 64);
      const os = clean(l.os, 32);
      const createdAt = typeof l.created_at === "string" ? l.created_at : "";
      const expiresAt = typeof l.expires_at === "string" ? l.expires_at : "";
      if (l.state !== "open") throw new Refused(l.state === "claimed" ? "This machine was already approved." : "This link has expired. On the new machine, run gruntas again for a new one.");
      if (!name || !os || !Number.isFinite(Date.parse(createdAt)) || !Number.isFinite(Date.parse(expiresAt))) throw new Refused("The request didn't read. Try the link again.");
      this.request = { name, os, createdAt, expiresAt };
      this.shownAt = this.now();
      this.d.show({ kind: "request", name, os, askedSeconds: Math.max(0, Math.round((this.now() - Date.parse(createdAt)) / 1000)), account: this.d.account ?? null });
    } catch (e) {
      this.d.show({ kind: "failed", why: e instanceof Refused ? e.message : "The request didn't load. Try the link again." });
    }
  }

  /** Whether the Add button is armed: shown `ARM_MS` ago, a request on screen, nothing under way. */
  armed(): boolean {
    return this.request !== null && !this.busy && this.now() - this.shownAt >= ARM_MS;
  }

  /** The page came back into view: the Add button waits `ARM_MS` again. */
  rearm(): void {
    if (this.request) this.shownAt = this.now();
  }

  /** The Add button. Inert until armed; then the passkey, the act sealed to each machine, the claim and the commands sent. */
  async add(): Promise<void> {
    if (!this.armed() || !this.fragment || !this.request || !this.d.userId) return;
    this.busy = true;
    const { route, code, keyHash } = this.fragment;
    const { name, os, expiresAt } = this.request;
    const userId = this.d.userId;
    let seed: Uint8Array | null = null;
    try {
      seed = await this.d.stepUp();
      this.d.show({ kind: "working" });
      await this.machines(userId);
      const posts = await this.d.call<CommandPost[]>("addApprove", { userId, route, code, keyHash, name, os, expires: expiresAt, seed }, [seed.buffer as ArrayBuffer]);
      seed = null;
      const claim = await this.signed("POST", `/v1/pairing_links/${route}/claim`);
      if (!claim.ok) await this.refused(claim);
      let sent = 0;
      for (const post of posts) if ((await this.send(post.request).catch(() => null))?.ok) sent++;
      if (sent === 0) throw new Refused("None of your machines could be reached. Try the link again.");
      this.forget();
      this.d.show({ kind: "done", name });
    } catch (e) {
      this.busy = false;
      this.d.show({ kind: "failed", why: e instanceof Refused ? e.message : `It wasn't added: ${e instanceof Error ? e.message : String(e)}` });
    } finally {
      seed?.fill(0);
    }
  }

  /** Cancel: nothing is signed, and the link is forgotten. */
  cancel(): void {
    this.forget();
    this.d.show({ kind: "cancelled" });
  }

  private forget(): void {
    this.request = null;
    this.fragment = null;
    this.d.clearFragment();
  }

  /** The device list brought up to date, so the order goes to every machine on it now. */
  private async machines(userId: string): Promise<State> {
    const entries: ListEntry[] = [];
    let after: number | null = null;
    for (let i = 0; i < 64; i++) {
      const r = await this.signed("GET", `/v1/users/${userId}/devices${after === null ? "" : `?after=${after}`}`);
      if (!r.ok) break;
      const page = (await r.json()) as { entries?: ListEntry[]; next?: number | null };
      entries.push(...(page.entries ?? []).map((e) => ({ entry: e.entry, signatures: e.signatures })));
      if (typeof page.next !== "number") break;
      after = page.next;
    }
    return entries.length ? this.d.call<State>("addAdoptDeviceList", { entries }) : this.d.call<State>("addState");
  }
}
