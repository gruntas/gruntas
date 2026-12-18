// B06 (the onboarding-link spec, D7 steps 3–4, D8): the /add page's logic
// and the worker's add gate, on node's runner, with a fake passkey and a
// module double behind the real gate, and every request the page makes
// captured. That the sealed bytes carry the act and the code nowhere in
// the clear is the module's own test (crates/gruntas-wasm,
// `b05_an_add_is_sealed_to_a_machine_only`, natively and in WebAssembly);
// the headers' is src/headers.test.ts's.

import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import type { AddMachine, Approval, ApprovalRecordPut, BrowserDevice, CommandPost, SignedRequest, State } from "gruntas-wasm";
import type { Status } from "gruntas-protocol";
import { AddPage, addLinkFromScan, ARM_MS, copy, LINK_BASE, readFragment, UNPINNED, type View } from "./add.ts";
import { AddGate, addTarget, lapse, MAX_LIFETIME_MS } from "./gate.ts";
import { unpaired } from "./seam.ts";
import { remember, remembered } from "../assistant/person.ts";

const USER = "u_42";
const HOST = "0123456789abcdef0123456789abcdef";
const LAPTOP = "1123456789abcdef0123456789abcdef";
const ME = "00112233445566778899aabbccddeeff";
const API = "https://api.gruntas.localhost";
const ROUTE = "7k2m9x4hq3n8d";
const CODE = "ab3dk7pq";
const KEY = "bjy552dv0q9pbbhj";
const HASH = `#${ROUTE}-${CODE}-${KEY}`;
const NOW = Date.parse("2026-12-16T10:00:30Z");
const SIGNATURE = "5e".repeat(64);
/** What the module double seals: opaque, as a real seal is. */
const SEALED = "c0ffee".repeat(40);

/** The module, as the gate uses it: records what it approved and sealed. */
class Module {
  approved: { seed: number[]; act: AddMachine; now: number }[] = [];
  sealed: { userId: string; to: string; act: AddMachine; approval: Approval; code: string }[] = [];
  published: { userId: string; seed: number[]; record: number[] | null; revision: number }[] = [];
  /** Whether the record the registry serves holds this browser's key already. */
  holdsKey = false;
  state(): State {
    return {
      device: { id: ME, devicePublic: "", signingPublic: "" },
      paired: true,
      heldGeneration: 1,
      listGeneration: 1,
      listSeq: 3,
      devices: [
        { id: HOST, name: "studio", os: "macos", kind: "device", own: false },
        { id: LAPTOP, name: "laptop", os: "linux", kind: "device", own: false },
        { id: ME, name: "Chrome on macOS", os: "macos", kind: "browser", own: true },
        { id: "f".repeat(32), name: "kit", os: "", kind: "recovery", own: false },
      ],
    };
  }
  adoptDeviceList(): State {
    return this.state();
  }
  adopted: unknown[] = [];
  adoptKeyGeneration(wraps: unknown): State {
    this.adopted.push(wraps);
    return this.state();
  }
  signRequest(method: string, target: string): SignedRequest {
    return { method, target, body: null, headers: { "X-Krowk-Device": ME, "X-Krowk-Timestamp": "1", "X-Krowk-Signature": "00", "X-Krowk-Signature-Version": "2" } } as SignedRequest;
  }
  approvalKeyPut(userId: string, seed: Uint8Array, record: Uint8Array | undefined, revision: number): ApprovalRecordPut {
    this.published.push({ userId, seed: [...seed], record: record ? [...record] : null, revision });
    seed.fill(0);
    const request = { method: "PUT", target: `/v1/users/${userId}/records/approvalKeys`, body: JSON.stringify({ record: { sealed: "5ea1", revision: revision + 1, replaces: revision } }), headers: { "X-Krowk-Device": ME } } as SignedRequest;
    return { fingerprint: "f1".repeat(16), revision: revision + 1, replaces: revision, request, unchanged: this.holdsKey };
  }
  approveAddMachine(seed: Uint8Array, act: AddMachine, now: number): Approval {
    this.approved.push({ seed: [...seed], act, now });
    seed.fill(0);
    return { key: "ab".repeat(32), signature: SIGNATURE };
  }
  resealed: { userId: string; account: string | null | undefined; seed: number[]; credentialId: string }[] = [];
  signRestoreReseal(userId: string, account: string | null | undefined, seed: Uint8Array, credentialId: string): SignedRequest {
    this.resealed.push({ userId, account, seed: [...seed], credentialId });
    seed.fill(0);
    return { method: "PUT", target: `/v1/browser_blobs/${credentialId}`, body: JSON.stringify({ browser_blob: { sealed: "01ab" } }), headers: { "X-Krowk-Device": ME } } as SignedRequest;
  }
  sealAddMachine(userId: string, to: string, act: AddMachine, approval: Approval, code: string): CommandPost {
    this.sealed.push({ userId, to, act, approval, code });
    const id = `c${this.sealed.length}`;
    return { commandId: id, to, request: { method: "POST", target: `/v1/users/${userId}/devices/${to}/commands`, body: JSON.stringify({ command: { id, sealed: SEALED } }), headers: { "X-Krowk-Device": ME } } } as CommandPost;
  }
}

/** Wiped: zeros, or handed to the worker (transferred, so detached and empty here). */
const wiped = (s: Uint8Array): boolean => s.byteLength === 0 || s.every((b) => b === 0);

interface Sent {
  url: string;
  method: string;
  headers: Record<string, string>;
  body: string | null;
  referrerPolicy?: string;
}

/** A page with the real gate in front of the module double, a fake passkey, a registry that answers, and every request captured. */
/** A restore's fakes (D11): the blob the registry serves (hex, or a status), and what the worker's open and finish refuse with. */
interface RestoreWorld {
  blob?: string | number;
  /** What the registry serves for this browser's key wraps. */
  key?: unknown;
  open?: string;
  finish?: string;
}
const CREDENTIAL = new Uint8Array(16).fill(0xab);
const CREDENTIAL_NAME = "q6urq6urq6urq6urq6urqw";
const BLOB = "01" + "5e".repeat(80);

function world(o: { restore?: RestoreWorld; status?: Partial<Status>; link?: Record<string, unknown> | number; claim?: number | string; userId?: string | null; account?: string | null; devices?: number[]; commands?: number; claimed?: Set<string>; keys?: number | { sealed: string; revision: number }; holdsKey?: boolean; keysPut?: number; approval?: boolean; fingerprint?: string | null; keepsBlob?: boolean; enrolled?: boolean; blobPut?: number; rememberThrows?: boolean } = {}) {
  const module = new Module();
  module.holdsKey = o.holdsKey ?? false;
  let now = NOW;
  const gate = new AddGate({ use: async <T>(f: (d: BrowserDevice) => T) => f(module as unknown as BrowserDevice), credential: async () => (o.enrolled === false ? null : CREDENTIAL) }, () => now);
  const sent: Sent[] = [];
  const views: View[] = [];
  let cleared = 0;
  let passkeys = 0;
  const seeds: Uint8Array[] = [];
  let status: Status = { locked: false, paired: true, unlockedUntil: NOW + 1, state: null, ...o.status };
  let restorePrompts = 0;
  const restoreSeeds: Uint8Array[] = [];
  const restoreCalls: { op: string; fields: Record<string, unknown> }[] = [];
  const remembered: { userId: string; account: string | null; restore: true }[] = [];
  const hooks: { onList?: () => void } = {};
  const respond = (status: number, body: unknown) => new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } });
  const fetcher = (async (url: string, init: RequestInit) => {
    const s: Sent = { url, method: String(init.method), headers: { ...(init.headers as Record<string, string>) }, body: (init.body as string | undefined) ?? null, referrerPolicy: init.referrerPolicy };
    sent.push(s);
    const path = url.slice(API.length);
    if (path === `/v1/browser_blobs/${CREDENTIAL_NAME}` && s.method === "PUT") return respond(o.blobPut ?? 200, {});
    if (path === `/v1/browser_blobs/${CREDENTIAL_NAME}`) {
      const b = o.restore?.blob ?? BLOB;
      return typeof b === "number" ? respond(b, { error: { code: "not_found" } }) : respond(200, { browser_blob: { credential_id: CREDENTIAL_NAME, sealed: b, updated_at: "2026-12-16T09:00:00Z" } });
    }
    if (path === `/v1/users/${USER}/devices/${ME}/key` && o.restore?.key !== undefined) return respond(200, o.restore.key);
    if (path === `/v1/users/${USER}/devices/${ME}/key`) return respond(200, { generations: [{ generation: 1, key_id: "00", wrapped_previous: null }, { generation: 2, key_id: "01", wrapped_previous: "aa" }], wraps: [{ generation: 1, wrapped_key: "b1" }, { generation: 2, wrapped_key: "b2" }] });
    if (path === `/v1/pairing_links/${ROUTE}`) {
      if (typeof o.link === "number") return respond(o.link, { error: { code: o.link === 410 ? "expired" : o.link === 404 ? "not_found" : "internal" } });
      return respond(200, { pairing_link: { route: ROUTE, state: "open", name: "studio-mac", os: "macOS", created_at: "2026-12-16T10:00:00Z", expires_at: "2026-12-16T10:10:00Z", ...o.link } });
    }
    if (path === `/v1/pairing_links/${ROUTE}/claim`) {
      if (o.claim !== undefined) return respond(typeof o.claim === "number" ? o.claim : 409, { error: { code: typeof o.claim === "string" ? o.claim : "x" } });
      return respond(200, { pairing_link: { route: ROUTE, state: "claimed" } });
    }
    if (path.startsWith(`/v1/users/${USER}/devices`) && !path.includes("commands")) hooks.onList?.();
    if (path.startsWith(`/v1/users/${USER}/devices`) && !path.includes("commands")) {
      // `devices`: each page's status, in order; the last page says no next.
      const pages = o.devices ?? [200];
      const at = path.includes("?after=") ? Number(path.split("?after=")[1]) : 0;
      const status = pages[at] ?? 200;
      return status === 200 ? respond(200, { entries: [{ entry: "00", signatures: "00" }], next: at + 1 < pages.length ? at + 1 : null }) : respond(status, { error: { code: "internal" } });
    }
    if (path === `/v1/users/${USER}/records/approvalKeys`) {
      // `keys`: the record the registry holds (none: 404), or its status; `keysPut`: the PUT's status.
      if (s.method === "PUT") return respond(o.keysPut ?? 200, {});
      if (o.keys === undefined) return respond(404, { error: { code: "no_record" } });
      return typeof o.keys === "number" ? respond(o.keys, { error: { code: "internal" } }) : respond(200, { record: { kind: "approvalKeys", ...o.keys } });
    }
    if (/\/commands$/.test(path)) return o.commands ? respond(o.commands, { error: { code: "internal", message: "boom 503" } }) : respond(201, { command: { id: "x" } });
    return respond(404, {});
  }) as unknown as typeof fetch;
  const call = async <T>(op: string, fields: Record<string, unknown> = {}, transfer: Transferable[] = []): Promise<T> => {
    if (op === "status") return status as T;
    // The worker's restore (worker.ts, keys.ts): the module's rules are crates/gruntas-wasm's to test.
    if (op === "addRestoreOpen" || op === "addRestoreFinish" || op === "addRestoreCancel") {
      const cloned = structuredClone(fields, { transfer });
      restoreCalls.push({ op, fields: cloned });
      if (op === "addRestoreOpen") {
        if (o.restore?.open) throw new Error(o.restore.open);
        return { userId: USER, account: "ada@example.com", device: ME, token: "t0ken" } as T;
      }
      if (op === "addRestoreCancel") return null as T;
      if (cloned.token !== "t0ken") throw new Error("no such restore is under way");
      if (o.restore?.finish) throw new Error(o.restore.finish);
      status = { locked: false, paired: true, unlockedUntil: NOW + 1, state: null };
      return module.state() as T;
    }
    // What crosses to the worker is cloned, as postMessage clones it, and what is transferred is detached here.
    return (await gate.answer(structuredClone({ ...fields, op }, { transfer }))) as T;
  };
  const page = new AddPage({
    call,
    api: API,
    userId: o.userId === undefined ? USER : o.userId,
    account: o.account === undefined ? "ada@example.com" : o.account,
    ...(o.approval === undefined ? {} : { approval: o.approval }),
    ...(o.fingerprint === undefined ? {} : { fingerprint: o.fingerprint }),
    ...(o.keepsBlob === undefined ? {} : { restore: o.keepsBlob }),
    ...(o.claimed ? { claimed: o.claimed } : {}),
    stepUp: async () => {
      passkeys++;
      const s = new Uint8Array(32).fill(9);
      seeds.push(s);
      return s;
    },
    restorePasskey: async () => {
      restorePrompts++;
      const seed = new Uint8Array(32).fill(7);
      restoreSeeds.push(seed);
      return { credentialId: CREDENTIAL.slice(), key: {} as CryptoKey, seed };
    },
    remember: (p) => {
      if (o.rememberThrows) throw new DOMException("The quota has been exceeded.", "QuotaExceededError");
      remembered.push(p);
    },
    clearFragment: () => void cleared++,
    show: (v) => void views.push(v),
    fetch: fetcher,
    now: () => now,
  });
  return { page, module, sent, views, seeds, hooks, restorePrompts: () => restorePrompts, restoreSeeds, restoreCalls, remembered, last: () => views.at(-1)!, cleared: () => cleared, passkeys: () => passkeys, tick: (ms: number) => void (now += ms) };
}

test("B07: the Mini App's scanner opens only an add link exactly as the new machine prints it", () => {
  const wire = JSON.parse(readFileSync(new URL("../../../../crates/gruntas-core/tests/fixtures/add_link_wire.json", import.meta.url), "utf8")).fragment as { link_base: string; valid: { link: string }[] };
  assert.equal(LINK_BASE, wire.link_base);
  for (const v of wire.valid) assert.equal(addLinkFromScan(v.link), v.link.slice(LINK_BASE.length), v.link);
  assert.equal(addLinkFromScan(`https://gruntas.com/add${HASH}`), HASH);
  for (const bad of [
    `http://gruntas.com/add${HASH}`,
    `https://gruntas.com.evil.example/add${HASH}`,
    `https://evil.example/?https://gruntas.com/add${HASH}`,
    `https://keys.gruntas.com/add${HASH}`,
    `https://gruntas.com/add?x=1${HASH}`,
    `https://gruntas.com/add${HASH}-x`,
    `https://gruntas.com/add${HASH.toUpperCase()}`,
    `https://gruntas.com/add#${ROUTE}-${CODE}`,
    `https://gruntas.com/add`,
    `https://t.me/gruntas_bot?startapp=${"0".repeat(32)}`,
    HASH,
    "",
    null,
    7,
  ])
    assert.equal(addLinkFromScan(bad), null, String(bad));
});

// The registry's request carries no keys (add_link_wire.json, `fetch`), so
// the page has none to hold to the link's key hash: it signs the fragment's
// key hash unchanged into the act, and the adding machine's pairing refuses
// a B whose keys don't hash to it (`PairA::with_code`, B03's hostile case:
// crates/gruntas-core/tests/add_machine.rs,
// b01_pair_a_with_code_aborts_on_a_key_name_or_os_mismatch).
test("B06: a browser paired without its approval key says so on /add, and asks for no passkey", async () => {
  const w = world({ approval: false, fingerprint: null });
  await w.page.open(HASH);
  assert.deepEqual(w.last(), { kind: "unpinned" }, "unpinned by its pairing and never published");
  assert.deepEqual(copy(w.last()), { title: "Gruntas", detail: null, message: UNPINNED, add: null });
  assert.match(UNPINNED, /pair it again/, "how to make it approve: pair it again");
  assert.match(UNPINNED, /gruntas remote full\.$/, "or pin it at a terminal, the command alone at the end");
  w.tick(ARM_MS);
  await w.page.add();
  assert.equal(w.passkeys(), 0, "no passkey asked");
  assert.deepEqual(w.module.approved, [], "nothing signed");
  assert.deepEqual(w.sent.filter((s) => s.method === "POST"), [], "nothing claimed or sent");
  assert.equal(w.cleared(), 0, "the link stays, for a machine that can approve it");
  const carried = world({ approval: true });
  await carried.page.open(HASH);
  assert.equal(carried.last().kind, "request", "one that carried it is asked as before");
});

test("B06: a browser paired without its approval key but that published one is asked as before: a terminal may have pinned it", async () => {
  const published = world({ approval: false, fingerprint: "ab12cd34" });
  await published.page.open(HASH);
  assert.equal(published.last().kind, "request", "approvalPins count as a machine's pin");
  // An older Person, kept before `approval` was: no flag, a published key.
  const kept = new Map<string, string>();
  const storage = { getItem: (k: string) => kept.get(k) ?? null, setItem: (k: string, v: string) => void kept.set(k, v) } as Storage;
  kept.set("older", JSON.stringify({ userId: USER, fingerprint: "ab12cd34" }));
  const older = remembered(storage, "older")!;
  assert.equal(older.approval, false);
  const w = world({ approval: older.approval === true, fingerprint: older.fingerprint });
  await w.page.open(HASH);
  assert.equal(w.last().kind, "request", "an older browser that published its key is asked");
  w.tick(ARM_MS);
  await w.page.add();
  assert.deepEqual(w.last(), { kind: "done", name: "studio-mac" });
  remember({ userId: USER, fingerprint: null, pairedAt: null, account: null }, storage, "never");
  const never = remembered(storage, "never")!;
  const u = world({ approval: never.approval === true, fingerprint: never.fingerprint });
  await u.page.open(HASH);
  assert.equal(u.last().kind, "unpinned", "an older browser that never published one is told");
});

test("B06: the signed act's key hash is the fragment's, unchanged, for any key", async () => {
  const alphabet = "0123456789abcdefghjkmnpqrstvwxyz";
  const keys = ["0000000000000000", "zzzzzzzzzzzzzzzz", "bjy552dv0q9pbbhk"];
  for (let i = 0; i < 20; i++) keys.push(Array.from({ length: 16 }, () => alphabet[Math.floor(Math.random() * 32)]).join(""));
  for (const key of keys) {
    const w = world();
    await w.page.open(`#${ROUTE}-${CODE}-${key}`);
    w.tick(ARM_MS);
    await w.page.add();
    assert.deepEqual(w.last(), { kind: "done", name: "studio-mac" }, key);
    assert.equal(w.module.approved.length, 1, key);
    assert.equal(w.module.approved[0]!.act.keyHash, key, "signed as the fragment gave it");
    assert.ok(w.module.sealed.every((s) => s.act.keyHash === key), "and sealed so");
  }
});

test("B06: with a fake passkey, /add shows the request, signs and seals the act, and shows Done", async () => {
  const w = world();
  await w.page.open(HASH);
  assert.deepEqual(w.last(), { kind: "request", name: "studio-mac", os: "macOS", askedSeconds: 30, account: "ada@example.com" });
  w.tick(ARM_MS);
  await w.page.add();
  assert.equal(w.passkeys(), 1, "one passkey ceremony");
  assert.deepEqual(w.last(), { kind: "done", name: "studio-mac" });
  // The act: this person, the link's route and key hash, the request's name and OS.
  assert.equal(w.module.approved.length, 1);
  const { act, seed } = w.module.approved[0]!;
  assert.deepEqual({ ...act, expires: undefined }, { person: USER, request: ROUTE, kind: "machine", keyHash: KEY, name: "studio-mac", os: "macOS", expires: undefined });
  assert.deepEqual(seed, new Array(32).fill(9), "approved with the passkey's seed");
  assert.ok(w.seeds.every(wiped), "and the seed is wiped");
  // Sealed to each machine on the list, and to no browser or kit.
  assert.deepEqual(w.module.sealed.map((s) => s.to), [HOST, LAPTOP]);
  assert.ok(w.module.sealed.every((s) => s.code === CODE && s.approval.signature === SIGNATURE && s.userId === USER));
  // Claimed once, then each order sent.
  const posts = w.sent.filter((s) => s.method === "POST").map((s) => s.url.slice(API.length));
  assert.deepEqual(posts, [`/v1/pairing_links/${ROUTE}/claim`, `/v1/users/${USER}/devices/${HOST}/commands`, `/v1/users/${USER}/devices/${LAPTOP}/commands`]);
});

test("R-ONB2-13: the request reads as the approved copy, naming the account this browser's pairing kept", async () => {
  const w = world({ link: { name: "studio-mac", os: "macOS", account: "mallory@evil.example", email: "mallory@evil.example" } });
  await w.page.open(HASH);
  assert.deepEqual(copy(w.last()), {
    title: "Add a machine to ada@example.com?",
    detail: "studio-mac · macOS · asked 30 seconds ago",
    message: "It will read every session on your machines. Only continue if you just installed gruntas on it yourself. Nobody at Gruntas will send you this link.",
    add: "Add studio-mac",
  });
  assert.ok(!JSON.stringify(copy(w.last())).includes("mallory"), "never the registry's word for the account");
  // A browser paired before the account was kept says "your account".
  const old = world({ account: null });
  await old.page.open(HASH);
  assert.equal(copy(old.last()).title, "Add a machine to your account?");
  // Done, in the approved words.
  w.tick(ARM_MS);
  await w.page.add();
  assert.deepEqual(copy(w.last()), { title: "Gruntas", detail: null, message: "Done. studio-mac is joining.", add: null });
  // main.ts draws `copy` and nothing of its own.
  assert.match(readFileSync(new URL("./main.ts", import.meta.url), "utf8"), /const c = copy\(v\);/);
});

test("B06: the fragment never appears in a request, and is cleared from history afterwards", async () => {
  const w = world();
  await w.page.open(HASH);
  assert.equal(w.cleared(), 0);
  w.tick(ARM_MS);
  await w.page.add();
  assert.equal(w.cleared(), 1, "cleared once Done shows");
  assert.ok(w.sent.length >= 4);
  for (const s of w.sent) {
    const all = [s.url, JSON.stringify(s.headers), s.body ?? ""].join("\n");
    for (const secret of [HASH.slice(1), CODE, CODE.toUpperCase(), KEY]) assert.ok(!all.includes(secret), `${secret} in ${s.method} ${s.url}`);
    assert.ok(s.url.startsWith(`${API}/v1/`), "to the registry's API only");
    assert.equal(s.referrerPolicy, "no-referrer");
  }
  // Cancel forgets it too, and signs nothing.
  const c = world();
  await c.page.open(HASH);
  c.page.cancel();
  assert.equal(c.cleared(), 1);
  assert.deepEqual(c.last(), { kind: "cancelled" });
  c.tick(ARM_MS);
  await c.page.add();
  assert.equal(c.module.approved.length + c.passkeys(), 0);
});

test("B06: the Add button is inert for 800 ms", async () => {
  const w = world();
  await w.page.open(HASH);
  assert.equal(w.page.armed(), false);
  await w.page.add();
  w.tick(ARM_MS - 1);
  assert.equal(w.page.armed(), false);
  await w.page.add();
  assert.equal(w.passkeys(), 0, "no ceremony, nothing signed, before it arms");
  // Back into view: it waits again.
  w.tick(1);
  assert.equal(w.page.armed(), true);
  w.page.rearm();
  assert.equal(w.page.armed(), false);
  w.tick(ARM_MS);
  assert.equal(w.page.armed(), true);
  // A double click adds once.
  await Promise.all([w.page.add(), w.page.add()]);
  assert.equal(w.passkeys(), 1);
  assert.equal(w.module.approved.length, 1);
  // The DOM's own arming (main.ts) is held to the same 800 ms.
  assert.match(readFileSync(new URL("./main.ts", import.meta.url), "utf8"), /armTimer = setTimeout\(wait, ARM_MS\)/);
  assert.match(readFileSync(new URL("./add.html", import.meta.url), "utf8"), /<button id="add" type="button" hidden disabled>/);
});

test("B06: the act and the code leave the page only inside the order's seal (network capture)", async () => {
  const w = world();
  await w.page.open(HASH);
  w.tick(ARM_MS);
  await w.page.add();
  const posts = w.sent.filter((s) => /\/commands$/.test(s.url));
  assert.equal(posts.length, 2);
  for (const s of w.sent) {
    const all = [s.url, JSON.stringify(s.headers), s.body ?? ""].join("\n");
    for (const secret of [CODE, CODE.toUpperCase(), KEY, SIGNATURE, act(w).expires]) assert.ok(!all.includes(secret), `${secret} outside the seal: ${s.method} ${s.url}`);
  }
  for (const s of posts) assert.deepEqual(Object.keys(JSON.parse(s.body!).command).sort(), ["id", "sealed"], "an order is its id and the sealed bytes");
  // The claim carries no body at all.
  const claim = w.sent.find((s) => s.url.endsWith("/claim"))!;
  assert.equal(claim.body, null);
  // The gate hands the page sealed POSTs only: no approval, no act.
  const back = await new AddGate({ use: async <T>(f: (d: BrowserDevice) => T) => f(new Module() as unknown as BrowserDevice) }, () => NOW).answer({ op: "addApprove", userId: USER, route: ROUTE, code: CODE, keyHash: KEY, name: "studio-mac", os: "macOS", expires: "2026-12-16T10:10:00Z", seed: new Uint8Array(32).fill(1) });
  assert.ok(!JSON.stringify(back).includes(SIGNATURE) && !JSON.stringify(back).includes(CODE) && !JSON.stringify(back).includes(KEY));
});

const act = (w: ReturnType<typeof world>) => w.module.approved[0]!.act;

test("B06: the page never signs an expiry more than 10 minutes ahead", async () => {
  // A request that says it lasts an hour is approved for ten minutes.
  const w = world({ link: { expires_at: "2026-12-16T11:00:00Z" } });
  await w.page.open(HASH);
  w.tick(ARM_MS);
  await w.page.add();
  const ahead = Date.parse(act(w).expires) - w.module.approved[0]!.now;
  assert.ok(ahead <= MAX_LIFETIME_MS && ahead > MAX_LIFETIME_MS - 1000, `${ahead} ms ahead`);
  assert.match(act(w).expires, /^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ$/, "RFC 3339 in UTC, whole seconds");
  // One whose request lapses sooner is still signed for ten minutes from
  // the click: the claim gives B ten more minutes from it (B11, advisor m1).
  const soon = world();
  await soon.page.open(HASH);
  soon.tick(ARM_MS);
  await soon.page.add();
  const soonAhead = Date.parse(act(soon).expires) - soon.module.approved[0]!.now;
  assert.ok(soonAhead <= MAX_LIFETIME_MS && soonAhead > MAX_LIFETIME_MS - 1000, `${soonAhead} ms ahead`);
  assert.ok(Date.parse(act(soon).expires) > Date.parse("2026-12-16T10:10:00Z"), "past the request's own lapse");
  // Never past ten minutes, never once lapsed.
  for (let at = 0; at < 3; at++) assert.ok(Date.parse(lapse("2027-01-01T00:00:00Z", NOW + at * 777)) <= NOW + at * 777 + MAX_LIFETIME_MS);
  assert.throws(() => lapse("2026-12-16T10:00:30Z", NOW), /expired/);
  assert.throws(() => lapse("soon", NOW));
});

test("B06: what the page refuses, and says in one line", async () => {
  for (const hash of ["", "#", `#${ROUTE}-${CODE}`, `#${ROUTE.toUpperCase()}-${CODE}-${KEY}`, `#${ROUTE}-ab3d-k7pq-${KEY}`, `#${ROUTE}-${CODE}-${KEY}?x=1`, `#${ROUTE}-${CODE}-${KEY}o`]) {
    const w = world();
    await w.page.open(hash);
    assert.deepEqual(w.last(), { kind: "bad-link" }, hash);
    assert.equal(w.sent.length, 0, "nothing is fetched for a link that doesn't read");
    assert.equal(w.cleared(), 1, "and it leaves history");
  }
  assert.deepEqual(readFragment(HASH), { route: ROUTE, code: CODE, keyHash: KEY });
  const lines: [Parameters<typeof world>[0], RegExp][] = [
    [{ link: 410 }, /expired/],
    [{ link: 404 }, /No machine is asking/],
    [{ link: { state: "claimed" } }, /already used/],
    [{ link: { name: "\u202e" } }, /didn't read/],
  ];
  for (const [o, line] of lines) {
    const w = world(o);
    await w.page.open(HASH);
    const v = w.last();
    assert.ok(v.kind === "failed" && line.test(v.why) && !v.why.includes("\n"), JSON.stringify(v));
    assert.equal(w.cleared(), /didn't read/.test(v.why) ? 0 : 1, `${v.why}: cleared when final`);
  }
  // A claim the registry refuses sends no order, and the link is done with.
  for (const [claim, line] of [["link_approvals_locked", /Link approvals are off/], [410, /expired/], ["not_found", /No machine is asking/]] as const) {
    const w = world({ claim });
    await w.page.open(HASH);
    w.tick(ARM_MS);
    await w.page.add();
    const v = w.last();
    assert.ok(v.kind === "failed" && line.test(v.why), JSON.stringify(v));
    assert.equal(w.sent.filter((s) => /\/commands$/.test(s.url)).length, 0);
    assert.equal(w.cleared(), 1, "the fragment leaves history on a failure the link can't come back from");
  }
  // A name the registry gives is drawn as text, with controls taken out.
  const w = world({ link: { name: "evil\u0007-mac" } });
  await w.page.open(HASH);
  assert.equal((w.last() as { name: string }).name, "evil-mac");
});

test("B06: the gate signs only the add link's read and claim, the device list and the approval keys' record, and seals to machines only", async () => {
  assert.ok(addTarget("GET", `/v1/pairing_links/${ROUTE}`));
  assert.ok(addTarget("POST", `/v1/pairing_links/${ROUTE}/claim`));
  assert.ok(addTarget("GET", `/v1/users/${USER}/devices`) && addTarget("GET", `/v1/users/${USER}/devices?after=3`));
  for (const [m, t] of [["POST", `/v1/pairing_links/${ROUTE}`], ["GET", `/v1/pairing_links/${ROUTE}/claim`], ["GET", `/v1/pairing_mailboxes/${ROUTE}`], ["GET", `/v1/pairing_links/${ROUTE}?code=${CODE}`], ["GET", `/v1/pairing_links/${ROUTE.toUpperCase()}`], ["POST", `/v1/users/${USER}/devices`], ["PUT", `/v1/users/${USER}/records/approvalKeys`], ["GET", `/v1/users/${USER}/records/assistantV2`], ["GET", `/v1/users/../records/approvalKeys`]] as const) assert.ok(!addTarget(m, t), `${m} ${t}`);
  assert.ok(addTarget("GET", `/v1/users/${USER}/records/approvalKeys`), "the approval keys' record, read to publish this browser's key");
  const gate = new AddGate({ use: async <T>(f: (d: BrowserDevice) => T) => f(new Module() as unknown as BrowserDevice) }, () => NOW);
  await assert.rejects(gate.answer({ op: "addSign", method: "GET", target: `/v1/users/${USER}/records/assistantV2` }), /signs no/);
  await assert.rejects(gate.answer({ op: "addPublish", userId: USER, record: null, recordRevision: 0 }), /passkey/, "no seed, nothing published");
  const wiped = new Uint8Array(32).fill(3);
  await assert.rejects(gate.answer({ op: "addPublish", userId: "../u", seed: wiped, record: null, recordRevision: 0 }), /names the person/);
  assert.ok(wiped.every((b) => b === 0), "a refused publish wipes its seed");
  await assert.rejects(gate.answer({ op: "inboxCommand" }), /not an operation/);
  const fields = { op: "addApprove", userId: USER, route: ROUTE, code: CODE, keyHash: KEY, name: "studio-mac", os: "macOS", expires: "2026-12-16T10:10:00Z" };
  await assert.rejects(gate.answer(fields), /passkey/, "no seed, nothing approved");
  for (const bad of [{ code: "ab3dk7p1" }, { keyHash: "6bfc2d4420fbe029" + "00".repeat(24) }, { route: "x" }, { userId: "../u" }]) await assert.rejects(gate.answer({ ...fields, ...bad, seed: new Uint8Array(32) }), JSON.stringify(bad));
});

test("an unpaired browser is offered the seam and the restore, and the seam's stub says so in one line", async () => {
  const w = world({ status: { paired: false, locked: true } });
  await w.page.open(HASH);
  assert.deepEqual(w.last(), { kind: "unpaired" });
  assert.equal(w.sent.length, 0);
  const fragment = readFragment(HASH)!;
  const line = await unpaired.firstMachine({ fragment });
  assert.ok(line.length > 0 && line.length <= 120 && !line.includes("\n") && !line.includes("—"), line);
  assert.match(line, /first machine/);
  // Locked, it asks for the passkey; paired but with no account kept, it says so; neither fetches.
  for (const [o, kind] of [[{ status: { locked: true } }, "locked"], [{ userId: null }, "no-account"]] as const) {
    const x = world(o);
    await x.page.open(HASH);
    assert.equal(x.last().kind, kind);
    assert.equal(x.sent.length, 0);
  }
});

test("B06 (review): a retry after a successful claim sends again, never says the machine was approved", async () => {
  // Every order fails: the claim stands, the link stays, and the page says to open it again.
  const claimed = new Set<string>();
  const w = world({ commands: 503, claimed });
  await w.page.open(HASH);
  w.tick(ARM_MS);
  await w.page.add();
  let v = w.last();
  assert.ok(v.kind === "failed" && /Open the link again/.test(v.why) && !/approved|503|boom/.test(v.why), JSON.stringify(v));
  assert.equal(w.cleared(), 0, "kept, to retry");
  assert.deepEqual([...claimed], [ROUTE]);
  // Opened again in this tab: the request reads claimed, and is this tab's own.
  const again = world({ link: { state: "claimed" }, claimed });
  await again.page.open(HASH);
  assert.equal(again.last().kind, "request");
  again.tick(ARM_MS);
  await again.page.add();
  assert.deepEqual(again.last(), { kind: "done", name: "studio-mac" });
  assert.deepEqual(again.sent.filter((s) => s.method === "POST").map((s) => s.url.slice(API.length)), [`/v1/users/${USER}/devices/${HOST}/commands`, `/v1/users/${USER}/devices/${LAPTOP}/commands`], "no second claim");
  // A claim that reads already_claimed (its answer lost) is taken as made, and the orders go out.
  const lost = world({ claim: "already_claimed" });
  await lost.page.open(HASH);
  lost.tick(ARM_MS);
  await lost.page.add();
  assert.deepEqual(lost.last(), { kind: "done", name: "studio-mac" });
  assert.equal(lost.sent.filter((s) => /\/commands$/.test(s.url)).length, 2);
  // Claimed by someone else, read on opening: used, not "approved".
  v = (await (async () => { const x = world({ link: { state: "claimed" } }); await x.page.open(HASH); return x.last(); })());
  assert.ok(v.kind === "failed" && /already used/.test(v.why) && !/approved/.test(v.why), JSON.stringify(v));
});

test("B06 (review): a lock re-opens only a page waiting on the person", async () => {
  // Done: the lock changes nothing.
  const w = world();
  await w.page.open(HASH);
  w.tick(ARM_MS);
  await w.page.add();
  const n = w.views.length;
  await w.page.locked("");
  assert.equal(w.views.length, n);
  assert.deepEqual(w.last(), { kind: "done", name: "studio-mac" });
  // Cancelled: nor here.
  const c = world();
  await c.page.open(HASH);
  c.page.cancel();
  await c.page.locked(HASH);
  assert.deepEqual(c.last(), { kind: "cancelled" });
  // Mid-add: not drawn over "Adding…".
  let release!: () => void;
  const b = world();
  await b.page.open(HASH);
  b.tick(ARM_MS);
  const slow = new AddPage({ ...(b.page as unknown as { d: ConstructorParameters<typeof AddPage>[0] }).d, stepUp: () => new Promise<Uint8Array>((r) => (release = () => r(new Uint8Array(32).fill(9)))) });
  await slow.open(HASH);
  b.tick(ARM_MS);
  const adding = slow.add();
  const before = b.views.length;
  await slow.locked(HASH);
  assert.equal(b.views.length, before, "nothing redrawn mid-add");
  release();
  await adding;
  assert.equal(b.last().kind, "done");
  // A request on screen: the lock asks for the passkey.
  const r = world();
  await r.page.open(HASH);
  await r.page.locked(HASH);
  assert.equal(r.last().kind, "request", "a request on screen is read again");
});

test("B06 (review): the Add button arms after the rest of 800 ms when its timer fires early", async () => {
  const w = world();
  await w.page.open(HASH);
  assert.equal(w.page.armsIn(), ARM_MS);
  w.tick(ARM_MS - 1);
  assert.equal(w.page.armsIn(), 1, "a timer that fired at 799 ms waits 1 ms more");
  w.tick(1);
  assert.ok(w.page.armsIn()! <= 0 && w.page.armed());
  w.page.cancel();
  assert.equal(w.page.armsIn(), null, "nothing to arm once the request is gone");
});

test("B06 (review): a device list that doesn't load fails the add, and seals nothing", async () => {
  for (const devices of [[500], [200, 503]]) {
    const w = world({ devices });
    await w.page.open(HASH);
    w.tick(ARM_MS);
    await w.page.add();
    const v = w.last();
    assert.ok(v.kind === "failed" && /list didn't load/.test(v.why) && !/500|503/.test(v.why), JSON.stringify(v));
    assert.equal(w.module.sealed.length, 0, `${devices}: nothing sealed`);
    assert.equal(w.sent.filter((s) => s.method === "POST").length, 0, `${devices}: nothing claimed or sent`);
    assert.equal(w.cleared(), 0, "the link is kept, to try again");
  }
  // Two pages read whole are both adopted.
  const two = world({ devices: [200, 200] });
  await two.page.open(HASH);
  two.tick(ARM_MS);
  await two.page.add();
  assert.equal(two.last().kind, "done");
});

test("B06 (review): no status or internal error reaches the screen", async () => {
  const w = world({ link: 500 });
  await w.page.open(HASH);
  assert.deepEqual(w.last(), { kind: "failed", why: "The request didn't go through. Try the link again." });
  const c = world({ claim: 502 });
  await c.page.open(HASH);
  c.tick(ARM_MS);
  await c.page.add();
  assert.deepEqual(c.last(), { kind: "failed", why: "The request didn't go through. Try the link again." });
  // The keys refusing (the gate's or the module's own sentence) reads as one fixed line.
  const k = world();
  await k.page.open(HASH);
  (k.module as unknown as { approveAddMachine: () => never }).approveAddMachine = () => {
    throw new Error("the key origin signs no POST /v1/whatever: it signs only …");
  };
  k.tick(ARM_MS);
  await k.page.add();
  assert.deepEqual(k.last(), { kind: "failed", why: "It wasn't added. Try the link again." });
  // A passkey that didn't finish.
  const p = new AddPage({ ...(k.page as unknown as { d: ConstructorParameters<typeof AddPage>[0] }).d, stepUp: () => Promise.reject(new Error("NotAllowedError: the operation timed out")) });
  await p.open(HASH);
  k.tick(ARM_MS);
  await p.add();
  assert.deepEqual(k.last(), { kind: "failed", why: "The passkey didn't finish, so nothing was added. Try the link again." });
  // main.ts puts no error's own text on screen.
  const main = readFileSync(new URL("./main.ts", import.meta.url), "utf8");
  assert.doesNotMatch(main, /e\.message|String\(e\)/);
});

test("B06 (review): the page reads every fragment of the shared wire vectors as the core does", () => {
  const wire = JSON.parse(readFileSync(new URL("../../../../crates/gruntas-core/tests/fixtures/add_link_wire.json", import.meta.url), "utf8")) as {
    fragment: { valid: { name: string; fragment: string; route: string; code: string; key_hash: string }[]; invalid: { name: string; fragment: string }[] };
  };
  assert.ok(wire.fragment.valid.length >= 2 && wire.fragment.invalid.length >= 10);
  for (const v of wire.fragment.valid) {
    const f = readFragment(v.fragment);
    assert.ok(f, v.name);
    assert.deepEqual({ route: f.route, code: f.code.toUpperCase(), keyHash: f.keyHash }, { route: v.route, code: v.code, keyHash: v.key_hash }, v.name);
  }
  for (const v of wire.fragment.invalid) assert.equal(readFragment(v.fragment), null, v.name);
});

test("B06 (D9): the first add publishes this browser's approval key, from the same passkey, before anything is signed", async () => {
  // No record yet: published as the first, before the claim and the orders.
  const w = world();
  await w.page.open(HASH);
  w.tick(ARM_MS);
  await w.page.add();
  assert.deepEqual(w.last(), { kind: "done", name: "studio-mac" });
  assert.equal(w.passkeys(), 1, "no second passkey for publishing");
  assert.deepEqual(w.module.published, [{ userId: USER, seed: new Array(32).fill(9), record: null, revision: 0 }]);
  const order = w.sent.map((r) => `${r.method} ${r.url.slice(API.length)}`);
  const put = order.indexOf(`PUT /v1/users/${USER}/records/approvalKeys`);
  assert.ok(put > order.indexOf(`GET /v1/users/${USER}/records/approvalKeys`) && put < order.indexOf(`POST /v1/pairing_links/${ROUTE}/claim`), order.join("\n"));
  assert.ok(w.seeds.every(wiped), "every seed wiped");

  // A record held: put into it at its revision.
  const held = world({ keys: { sealed: "abcd", revision: 4 } });
  await held.page.open(HASH);
  held.tick(ARM_MS);
  await held.page.add();
  assert.deepEqual(held.module.published.map((p) => [p.record, p.revision]), [[[0xab, 0xcd], 4]]);
  assert.equal(held.last().kind, "done");

  // Holding this key already: nothing written.
  const again = world({ keys: { sealed: "abcd", revision: 5 }, holdsKey: true });
  await again.page.open(HASH);
  again.tick(ARM_MS);
  await again.page.add();
  assert.equal(again.last().kind, "done");
  assert.ok(!again.sent.some((r) => r.method === "PUT"), "the record holds it: no PUT");

  // The record unreadable, or the write refused: nothing approved, claimed or sent, in one fixed sentence.
  for (const o of [{ keys: 500 }, { keysPut: 409 }, { keys: { sealed: "zz", revision: 1 } }]) {
    const x = world(o);
    await x.page.open(HASH);
    x.tick(ARM_MS);
    await x.page.add();
    assert.deepEqual(x.last(), { kind: "failed", why: "This browser's approval key couldn't be published, so nothing was added. Try the link again." }, JSON.stringify(o));
    assert.equal(x.module.approved.length, 0, "nothing signed");
    assert.ok(!x.sent.some((r) => r.url.endsWith("/claim") || r.url.endsWith("/commands")), "nothing claimed or sent");
    assert.ok(x.seeds.every(wiped), "the seed wiped");
  }
});

// ------------------------------------------------------------------- B09

test("B09 (review): a restore hands on only the links the CLI reads: never generation 1's, never an empty one", async () => {
  // The stand-in's shape after two rotations: generation 1 wraps nothing
  // ("" or null), each later one its predecessor.
  const key = {
    generations: [
      { generation: 1, key_id: "00", wrapped_previous: "" },
      { generation: 2, key_id: "01", wrapped_previous: "a2" },
      { generation: 3, key_id: "02", wrapped_previous: "a3" },
      { generation: 4, key_id: "03", wrapped_previous: "" },
      { key_id: "04", wrapped_previous: "ff" },
    ],
    wraps: [{ generation: 3, wrapped_key: "b3" }, { generation: 4, wrapped_key: "b4" }, { generation: 1, wrapped_key: "b1" }],
  };
  const w = world({ status: { paired: false, locked: true }, userId: null, account: null, restore: { key } });
  await w.page.open(HASH);
  await w.page.restore(HASH);
  assert.equal(w.last().kind, "request");
  assert.deepEqual(w.restoreCalls[1]!.fields.wraps, { generation: 4, wrappedKey: "b4", links: ["a2", "a3"] });
  w.page.wipeHeld();
});

test("B09: restore and approve with exactly one passkey prompt", async () => {
  const w = world({ status: { paired: false, locked: true }, userId: null, account: null });
  await w.page.open(HASH);
  assert.deepEqual(w.last(), { kind: "unpaired" });
  await w.page.restore(HASH);
  // The order D11 names: prompt, restore, fetch the request, show it.
  const kinds = w.views.map((v) => v.kind);
  assert.deepEqual(kinds.slice(kinds.indexOf("restoring")), ["restoring", "opening", "request"]);
  assert.deepEqual(w.last(), { kind: "request", name: "studio-mac", os: "macOS", askedSeconds: 30, account: "ada@example.com" });
  // The blob read keyless by the prompt's credential id; the list read as the restored browser; then the request.
  const reads = w.sent.map((s) => `${s.method} ${s.url.slice(API.length)}`);
  assert.deepEqual(reads, [`GET /v1/browser_blobs/${CREDENTIAL_NAME}`, `GET /v1/users/${USER}/devices`, `GET /v1/users/${USER}/devices/${ME}/key`, `GET /v1/pairing_links/${ROUTE}`]);
  assert.deepEqual(w.sent[0]!.headers, {}, "the blob's read carries no key and no signature");
  assert.equal(w.sent[1]!.headers["X-Krowk-Device"], ME);
  // The worker had the credential id, the seed and the blob's bytes; the list's entries finished it.
  assert.deepEqual(w.restoreCalls.map((c) => c.op), ["addRestoreOpen", "addRestoreFinish"]);
  assert.equal(w.restoreCalls[1]!.fields.token, "t0ken", "finished by the token its open gave");
  // This browser's own wrap of the newest generation, for the worker to take up before it keeps anything.
  assert.deepEqual(w.restoreCalls[1]!.fields.wraps, { generation: 2, wrappedKey: "b2", links: ["aa"] });
  const opened = w.restoreCalls[0]!.fields;
  assert.deepEqual([...(opened.credentialId as Uint8Array)], [...CREDENTIAL]);
  assert.deepEqual([...(opened.seed as Uint8Array)], new Array(32).fill(7));
  assert.equal((opened.sealed as Uint8Array).length, BLOB.length / 2);
  assert.deepEqual(w.remembered, [{ userId: USER, account: "ada@example.com", restore: true }], "who this browser is, kept for the next visit, and that it keeps a blob");
  // The armed click signs with the seed the prompt gave: no second passkey.
  w.tick(ARM_MS);
  await w.page.add();
  assert.deepEqual(w.last(), { kind: "done", name: "studio-mac" });
  assert.equal(w.restorePrompts() + w.passkeys(), 1, "exactly one passkey prompt");
  assert.deepEqual(w.module.approved[0]!.seed, new Array(32).fill(7));
  assert.deepEqual(w.module.published[0]!.seed, new Array(32).fill(7), "and it publishes that approval key, as a first add does");
  assert.deepEqual(w.module.sealed.map((x) => x.to), [HOST, LAPTOP]);
  // Its blob sealed again with the same seed, over the list the add took, and kept once the add went through.
  assert.deepEqual(w.module.resealed, [{ userId: USER, account: "ada@example.com", seed: new Array(32).fill(7), credentialId: CREDENTIAL_NAME }]);
  const writes = w.sent.filter((x) => x.method !== "GET").map((x) => `${x.method} ${x.url.slice(API.length)}`);
  assert.equal(writes.at(-1), `PUT /v1/browser_blobs/${CREDENTIAL_NAME}`, "after the orders went out");
  assert.ok(w.restoreSeeds.every(wiped), "the seed is wiped once used");
});

test("B09 (review): an add re-seals the restore blob of a browser that keeps one, after the add went through, and only then", async () => {
  // A paired browser whose pairing sealed one: the add's own ceremony seals it again.
  const w = world({ keepsBlob: true });
  await w.page.open(HASH);
  w.tick(ARM_MS);
  await w.page.add();
  assert.deepEqual(w.last(), { kind: "done", name: "studio-mac" });
  assert.equal(w.passkeys(), 1, "no second prompt for it");
  assert.deepEqual(w.module.resealed.map((r) => [r.userId, r.account, r.credentialId]), [[USER, "ada@example.com", CREDENTIAL_NAME]]);
  assert.deepEqual(w.module.resealed[0]!.seed, new Array(32).fill(9), "under the add's own approval seed");
  assert.ok(w.seeds.every(wiped), "wiped");
  const order = w.sent.map((x) => `${x.method} ${x.url.slice(API.length)}`);
  assert.equal(order.at(-1), `PUT /v1/browser_blobs/${CREDENTIAL_NAME}`);
  assert.ok(order.indexOf(`PUT /v1/browser_blobs/${CREDENTIAL_NAME}`) > order.indexOf(`POST /v1/pairing_links/${ROUTE}/claim`), "only once the registry took the claim");
  // A PUT the registry refuses leaves the add done: the next add seals it again.
  const refused = world({ keepsBlob: true, blobPut: 503 });
  await refused.page.open(HASH);
  refused.tick(ARM_MS);
  await refused.page.add();
  assert.deepEqual(refused.last(), { kind: "done", name: "studio-mac" });
  // None for a browser that keeps none (lock mode at its pairing, or paired before B09), or has no passkey enrolled.
  for (const o of [{ keepsBlob: false }, {}, { keepsBlob: true, enrolled: false }]) {
    const n = world(o);
    await n.page.open(HASH);
    n.tick(ARM_MS);
    await n.page.add();
    assert.deepEqual(n.last(), { kind: "done", name: "studio-mac" }, JSON.stringify(o));
    assert.ok(!n.sent.some((x) => x.url.includes("browser_blobs")), JSON.stringify(o));
  }
  // An add the registry refused (lock mode refuses a link's claim) keeps nothing.
  const locked = world({ keepsBlob: true, claim: "link_approvals_locked" });
  await locked.page.open(HASH);
  locked.tick(ARM_MS);
  await locked.page.add();
  assert.equal(locked.last().kind, "failed");
  assert.ok(!locked.sent.some((x) => x.method === "PUT" && x.url.includes("browser_blobs")), "no blob kept for an add that didn't go through");
});

test("B09: a restore's seed is wiped when the keys lock, the page goes, or the person cancels", async () => {
  for (const end of ["locked", "pagehide", "cancel"] as const) {
    const w = world({ status: { paired: false, locked: true }, userId: null });
    await w.page.restore(HASH);
    assert.equal(w.last().kind, "request");
    const held = (w.page as unknown as { held: Uint8Array | null }).held!;
    assert.ok(held && !wiped(held), "held for the click");
    if (end === "locked") await w.page.locked(HASH);
    else if (end === "pagehide") w.page.abandon();
    else w.page.cancel();
    assert.ok(wiped(held), end);
  }
});

test("sec review: a restore whose remembering throws still wipes the approval seed: held first, then wiped by the failure", async () => {
  const w = world({ status: { paired: false, locked: true }, userId: null, rememberThrows: true });
  await w.page.restore(HASH);
  assert.equal(w.last().kind, "failed");
  assert.equal((w.page as unknown as { held: Uint8Array | null }).held, null, "nothing held");
  assert.ok(w.restoreSeeds.every(wiped), "the seed the prompt gave is wiped");
});

test("B09 (review): a page that goes between a restore's open and its finish cancels it in the worker, by its token", async () => {
  const w = world({ status: { paired: false, locked: true }, userId: null });
  w.hooks.onList = () => w.page.abandon();
  await w.page.restore(HASH);
  assert.deepEqual(w.restoreCalls.map((c) => [c.op, c.fields.token]), [["addRestoreOpen", undefined], ["addRestoreCancel", "t0ken"]], "cancelled once, never finished");
  assert.ok(w.restoreSeeds.every(wiped), "the seed wiped");
  // Gone after its finish, there is nothing to cancel.
  const done = world({ status: { paired: false, locked: true }, userId: null });
  await done.page.restore(HASH);
  done.page.abandon();
  assert.deepEqual(done.restoreCalls.map((c) => c.op), ["addRestoreOpen", "addRestoreFinish"]);
});

test("B09: a restore that fails after the blob opened cancels it in the worker, by its token", async () => {
  const w = world({ status: { paired: false, locked: true }, userId: null, devices: [500] });
  await w.page.restore(HASH);
  assert.equal(w.last().kind, "failed");
  assert.deepEqual(w.restoreCalls.map((c) => [c.op, c.fields.token ?? null]), [["addRestoreOpen", null], ["addRestoreCancel", "t0ken"]]);
  assert.ok(w.restoreSeeds.every(wiped));
});

test("B09: a rolled-back list is refused", async () => {
  const w = world({ status: { paired: false, locked: true }, userId: null, restore: { finish: "device_list_refused: the machine list ends at entry 3, older than entry 4 this machine last verified" } });
  await w.page.restore(HASH);
  assert.deepEqual(w.last(), { kind: "failed", why: "Your list of machines didn't match what this passkey's browser last saw, so nothing was restored. Try again." });
  assert.ok(!w.sent.some((s) => s.url.includes("pairing_links")), "no request is fetched");
  assert.deepEqual(w.remembered, []);
  assert.ok(w.restoreSeeds.every(wiped), "the seed is wiped");
  // Nothing armed: the Add button does nothing.
  w.tick(ARM_MS);
  await w.page.add();
  assert.equal(w.module.approved.length, 0);
});

test("B09 (review): a restore's refusals in the page's words: no device, the command alone after a colon, and a started-over list told apart from a retry", async () => {
  const said = async (finish: string): Promise<string> => {
    const w = world({ status: { paired: false, locked: true }, userId: null, restore: { finish } });
    await w.page.restore(HASH);
    return copy(w.last()).message;
  };
  const reset = await said("device_list_reset: the device list was started over — this browser is not on a list it was paired to");
  assert.match(reset, /started over/);
  assert.doesNotMatch(reset, /Try again/, "a retry can't help it");
  const stale = await said("device_list_refused: older than the head");
  assert.match(stale, /Try again\.$/);
  const removed = await said("device_removed: no longer listed");
  const none = world({ status: { paired: false, locked: true }, userId: null, restore: { blob: 404 } });
  await none.page.restore(HASH);
  for (const m of [reset, stale, removed, copy(none.last()).message]) {
    assert.doesNotMatch(m, /\bdevices?\b(?! add)/i, m);
    if (m.includes("gruntas")) assert.match(m, /: gruntas devices add$/, `the command alone, after a colon: ${m}`);
  }
});

test("B09: a removed browser's blob restores nothing", async () => {
  const w = world({ status: { paired: false, locked: true }, userId: null, restore: { finish: "device_removed: the browser this passkey restores is no longer on the device list" } });
  await w.page.restore(HASH);
  assert.match(copy(w.last()).message, /^The browser this passkey restores was removed from your list, so nothing was restored\./);
  assert.ok(!w.sent.some((s) => s.url.includes("pairing_links")));
  assert.deepEqual(w.remembered, []);
});

test("B09 (B11's hostile cases): a forged, swapped or withheld blob restores nothing and opens no request", async () => {
  for (const [restore, why] of [
    [{ blob: 404 }, /^This passkey has no browser to restore\./],
    [{ blob: 503 }, /^This browser wasn't restored\./],
    [{ blob: "not hex" }, /^This browser wasn't restored\./],
    [{ open: "the restore blob does not open with this passkey: it is another's, or it was changed" }, /^This browser wasn't restored\./],
  ] as const) {
    const w = world({ status: { paired: false, locked: true }, userId: null, restore });
    await w.page.restore(HASH);
    assert.match(copy(w.last()).message, why, JSON.stringify(restore));
    assert.ok(!w.sent.some((s) => s.url.includes("pairing_links")), "no request is fetched");
    assert.ok(!w.restoreCalls.some((c) => c.op === "addRestoreFinish"), "nothing is kept");
    assert.ok(w.restoreSeeds.every(wiped));
    assert.ok(!JSON.stringify(w.views).includes("blob does not open"), "never the worker's words");
  }
  // A prompt that ends without a passkey restores nothing and reads nothing.
  const w = world({ status: { paired: false, locked: true }, userId: null });
  const page = w.page as unknown as { d: { restorePasskey: () => Promise<never> } };
  page.d.restorePasskey = async () => Promise.reject(new Error("NotAllowedError"));
  await w.page.restore(HASH);
  assert.match(copy(w.last()).message, /passkey didn't finish/);
  assert.equal(w.sent.length, 0);
});
