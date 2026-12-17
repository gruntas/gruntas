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
import type { AddMachine, Approval, BrowserDevice, CommandPost, SignedRequest, State } from "gruntas-wasm";
import type { Status } from "gruntas-protocol";
import { AddPage, ARM_MS, copy, readFragment, type View } from "./add.ts";
import { AddGate, addTarget, lapse, MAX_LIFETIME_MS } from "./gate.ts";
import { unpaired } from "./seam.ts";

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
  signRequest(method: string, target: string): SignedRequest {
    return { method, target, body: null, headers: { "X-Krowk-Device": ME, "X-Krowk-Timestamp": "1", "X-Krowk-Signature": "00", "X-Krowk-Signature-Version": "2" } } as SignedRequest;
  }
  approveAddMachine(seed: Uint8Array, act: AddMachine, now: number): Approval {
    this.approved.push({ seed: [...seed], act, now });
    seed.fill(0);
    return { key: "ab".repeat(32), signature: SIGNATURE };
  }
  sealAddMachine(userId: string, to: string, act: AddMachine, approval: Approval, code: string): CommandPost {
    this.sealed.push({ userId, to, act, approval, code });
    const id = `c${this.sealed.length}`;
    return { commandId: id, to, request: { method: "POST", target: `/v1/users/${userId}/devices/${to}/commands`, body: JSON.stringify({ command: { id, sealed: SEALED } }), headers: { "X-Krowk-Device": ME } } } as CommandPost;
  }
}

interface Sent {
  url: string;
  method: string;
  headers: Record<string, string>;
  body: string | null;
  referrerPolicy?: string;
}

/** A page with the real gate in front of the module double, a fake passkey, a registry that answers, and every request captured. */
function world(o: { status?: Partial<Status>; link?: Record<string, unknown> | number; claim?: number | string; userId?: string | null; account?: string | null } = {}) {
  const module = new Module();
  let now = NOW;
  const gate = new AddGate({ use: async <T>(f: (d: BrowserDevice) => T) => f(module as unknown as BrowserDevice) }, () => now);
  const sent: Sent[] = [];
  const views: View[] = [];
  let cleared = 0;
  let passkeys = 0;
  const seeds: Uint8Array[] = [];
  const status: Status = { locked: false, paired: true, unlockedUntil: NOW + 1, state: null, ...o.status };
  const respond = (status: number, body: unknown) => new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } });
  const fetcher = (async (url: string, init: RequestInit) => {
    const s: Sent = { url, method: String(init.method), headers: { ...(init.headers as Record<string, string>) }, body: (init.body as string | undefined) ?? null, referrerPolicy: init.referrerPolicy };
    sent.push(s);
    const path = url.slice(API.length);
    if (path === `/v1/pairing_links/${ROUTE}`) {
      if (typeof o.link === "number") return respond(o.link, { error: { code: o.link === 410 ? "expired" : "not_found" } });
      return respond(200, { pairing_link: { route: ROUTE, state: "open", name: "studio-mac", os: "macOS", created_at: "2026-12-16T10:00:00Z", expires_at: "2026-12-16T10:10:00Z", ...o.link } });
    }
    if (path === `/v1/pairing_links/${ROUTE}/claim`) {
      if (o.claim !== undefined) return respond(typeof o.claim === "number" ? o.claim : 409, { error: { code: typeof o.claim === "string" ? o.claim : "x" } });
      return respond(200, { pairing_link: { route: ROUTE, state: "claimed" } });
    }
    if (path.startsWith(`/v1/users/${USER}/devices`) && !path.includes("commands")) return respond(200, { entries: [{ entry: "00", signatures: "00" }], next: null });
    if (/\/commands$/.test(path)) return respond(201, { command: { id: "x" } });
    return respond(404, {});
  }) as unknown as typeof fetch;
  const call = async <T>(op: string, fields: Record<string, unknown> = {}): Promise<T> => {
    if (op === "status") return status as T;
    // What crosses to the worker is cloned, as postMessage clones it.
    return (await gate.answer({ ...fields, op })) as T;
  };
  const page = new AddPage({
    call,
    api: API,
    userId: o.userId === undefined ? USER : o.userId,
    account: o.account === undefined ? "ada@example.com" : o.account,
    stepUp: async () => {
      passkeys++;
      const s = new Uint8Array(32).fill(9);
      seeds.push(s);
      return s;
    },
    clearFragment: () => void cleared++,
    show: (v) => void views.push(v),
    fetch: fetcher,
    now: () => now,
  });
  return { page, module, sent, views, seeds, last: () => views.at(-1)!, cleared: () => cleared, passkeys: () => passkeys, tick: (ms: number) => void (now += ms) };
}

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
  assert.ok(w.seeds.every((s) => s.every((b) => b === 0)), "and the seed is wiped");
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
  assert.match(readFileSync(new URL("./main.ts", import.meta.url), "utf8"), /setTimeout\(\(\) => \(addButton\.disabled = !page\.armed\(\)\), ARM_MS\)/);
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
  // One that lapses sooner is approved until it lapses.
  const soon = world();
  await soon.page.open(HASH);
  soon.tick(ARM_MS);
  await soon.page.add();
  assert.equal(act(soon).expires, "2026-12-16T10:10:00Z");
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
  }
  assert.deepEqual(readFragment(HASH), { route: ROUTE, code: CODE, keyHash: KEY });
  const lines: [Parameters<typeof world>[0], RegExp][] = [
    [{ link: 410 }, /expired/],
    [{ link: 404 }, /No machine is asking/],
    [{ link: { state: "claimed" } }, /already approved/],
    [{ link: { name: "\u202e" } }, /didn't read/],
  ];
  for (const [o, line] of lines) {
    const w = world(o);
    await w.page.open(HASH);
    const v = w.last();
    assert.ok(v.kind === "failed" && line.test(v.why) && !v.why.includes("\n"), JSON.stringify(v));
  }
  // A claim the registry refuses sends no order.
  for (const [claim, line] of [["already_claimed", /already approved/], ["link_approvals_locked", /Link approvals are off/], [410, /expired/]] as const) {
    const w = world({ claim });
    await w.page.open(HASH);
    w.tick(ARM_MS);
    await w.page.add();
    const v = w.last();
    assert.ok(v.kind === "failed" && line.test(v.why), JSON.stringify(v));
    assert.equal(w.sent.filter((s) => /\/commands$/.test(s.url)).length, 0);
    assert.equal(w.cleared(), 0);
  }
  // A name the registry gives is drawn as text, with controls taken out.
  const w = world({ link: { name: "evil\u0007-mac" } });
  await w.page.open(HASH);
  assert.equal((w.last() as { name: string }).name, "evil-mac");
});

test("B06: the gate signs only the add link's read and claim and the device list, and seals to machines only", async () => {
  assert.ok(addTarget("GET", `/v1/pairing_links/${ROUTE}`));
  assert.ok(addTarget("POST", `/v1/pairing_links/${ROUTE}/claim`));
  assert.ok(addTarget("GET", `/v1/users/${USER}/devices`) && addTarget("GET", `/v1/users/${USER}/devices?after=3`));
  for (const [m, t] of [["POST", `/v1/pairing_links/${ROUTE}`], ["GET", `/v1/pairing_links/${ROUTE}/claim`], ["GET", `/v1/pairing_mailboxes/${ROUTE}`], ["GET", `/v1/pairing_links/${ROUTE}?code=${CODE}`], ["GET", `/v1/pairing_links/${ROUTE.toUpperCase()}`], ["POST", `/v1/users/${USER}/devices`], ["GET", `/v1/users/${USER}/records/approvalKeys`]] as const) assert.ok(!addTarget(m, t), `${m} ${t}`);
  const gate = new AddGate({ use: async <T>(f: (d: BrowserDevice) => T) => f(new Module() as unknown as BrowserDevice) }, () => NOW);
  await assert.rejects(gate.answer({ op: "addSign", method: "GET", target: `/v1/users/${USER}/records/approvalKeys` }), /signs no/);
  await assert.rejects(gate.answer({ op: "inboxCommand" }), /not an operation/);
  const fields = { op: "addApprove", userId: USER, route: ROUTE, code: CODE, keyHash: KEY, name: "studio-mac", os: "macOS", expires: "2026-12-16T10:10:00Z" };
  await assert.rejects(gate.answer(fields), /passkey/, "no seed, nothing approved");
  for (const bad of [{ code: "ab3dk7p1" }, { keyHash: "6bfc2d4420fbe029" + "00".repeat(24) }, { route: "x" }, { userId: "../u" }]) await assert.rejects(gate.answer({ ...fields, ...bad, seed: new Uint8Array(32) }), JSON.stringify(bad));
});

test("an unpaired browser reaches the seam, and both stubs say so in one line", async () => {
  const w = world({ status: { paired: false, locked: true } });
  await w.page.open(HASH);
  assert.deepEqual(w.last(), { kind: "unpaired" });
  assert.equal(w.sent.length, 0);
  const fragment = readFragment(HASH)!;
  for (const way of ["firstMachine", "restore"] as const) {
    const line = await unpaired[way]({ fragment });
    assert.ok(line.length > 0 && line.length <= 120 && !line.includes("\n") && !line.includes("—"), line);
  }
  assert.match(await unpaired.firstMachine({ fragment }), /first machine/);
  assert.match(await unpaired.restore({ fragment }), /passkey/);
  // Locked, it asks for the passkey; paired but with no account kept, it says so; neither fetches.
  for (const [o, kind] of [[{ status: { locked: true } }, "locked"], [{ userId: null }, "no-account"]] as const) {
    const x = world(o);
    await x.page.open(HASH);
    assert.equal(x.last().kind, kind);
    assert.equal(x.sent.length, 0);
  }
});
