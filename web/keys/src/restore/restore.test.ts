// D25 (the onboarding-link spec): the /restore page's logic, on node's
// runner, with a fake passkey, the real add gate in front of a module double
// for the signed reads, the worker's restore ops faked as add.test.ts fakes
// them, and every request captured. The restore itself (`browser.ts`) is
// /add's too, and add.test.ts holds it to D11's order and wiping; this holds
// the page to its one button, one prompt, and the fallback to pairing.

import { test } from "node:test";
import assert from "node:assert/strict";
import type { BrowserDevice, SignedRequest, State } from "gruntas-wasm";
import type { Status } from "gruntas-protocol";
import { restoreUrl } from "../../../../crates/gruntas-wasm/ts/protocol.ts";
import { AddGate } from "../add/gate.ts";
import { restoreAsks, RESTORE_OPS } from "../add/gate.ts";
import { ARM_MS, copy, NO_BLOB, NO_PRF_MESSAGE, NOT_RESTORED, PAIRING_ELSEWHERE, pairLink, REMOVED, RESET, RestorePage, STALE, PASSKEY, type View } from "./restore.ts";
import { restoreReason, RestoreError } from "./browser.ts";

const USER = "u_42";
const ME = "00112233445566778899aabbccddeeff";
const MACHINE = "0123456789abcdef0123456789abcdef";
const API = "https://api.gruntas.localhost";
const CREDENTIAL = new Uint8Array(16).fill(0xab);
const CREDENTIAL_NAME = "q6urq6urq6urq6urq6urqw";
const BLOB = "01" + "5e".repeat(80);
const NOW = Date.parse("2026-12-18T10:00:00Z");

const module = {
  state: (): State => ({ device: { id: ME, devicePublic: "", signingPublic: "" }, paired: true, heldGeneration: 1, listGeneration: 1, listSeq: 3, devices: [] }),
  signRequest: (method: string, target: string): SignedRequest => ({ method, target, body: null, headers: { "X-Krowk-Device": ME, "X-Krowk-Signature": "00" } }) as SignedRequest,
};

const wiped = (s: Uint8Array): boolean => s.byteLength === 0 || s.every((b) => b === 0);

function world(o: { paired?: boolean; blob?: string | number; blobBody?: unknown; open?: string; finish?: string; prompt?: "cancel" | "no_prf"; hash?: string; list?: number; hang?: "blob" | "list" | "key"; rememberThrows?: boolean; cannotPair?: string; account?: string | null } = {}) {
  const hooks: { onList?: () => void } = {};
  let now = NOW;
  const gate = new AddGate({ use: async <T>(f: (d: BrowserDevice) => T) => f(module as unknown as BrowserDevice) }, () => now);
  let status: Status = { locked: true, paired: o.paired ?? false, unlockedUntil: null, state: null };
  const views: View[] = [];
  const sent: { method: string; path: string; headers: Record<string, string>; credentials?: string; signal?: AbortSignal }[] = [];
  const calls: { op: string; fields: Record<string, unknown> }[] = [];
  const seeds: Uint8Array[] = [];
  const remembered: { userId: string; account: string | null }[] = [];
  let prompts = 0;
  const respond = (s: number, body: unknown) => new Response(JSON.stringify(body), { status: s, headers: { "content-type": "application/json" } });
  // A registry that never answers: only the read's own timeout ends it.
  // (`AbortSignal.timeout`'s timer doesn't hold node's loop open, so the test holds it until the abort.)
  const hang = (init: RequestInit) =>
    new Promise<Response>((_, reject) => {
      const alive = setInterval(() => {}, 1000);
      init.signal?.addEventListener("abort", () => {
        clearInterval(alive);
        reject(init.signal!.reason);
      });
    });
  const fetcher = (async (url: string, init: RequestInit) => {
    const path = url.slice(API.length);
    sent.push({ method: String(init.method), path, headers: { ...(init.headers as Record<string, string>) }, credentials: init.credentials, signal: init.signal ?? undefined });
    if (path === `/v1/browser_blobs/${CREDENTIAL_NAME}`) {
      if (o.hang === "blob") return hang(init);
      if (o.blobBody !== undefined) return respond(200, o.blobBody);
      const b = o.blob ?? BLOB;
      return typeof b === "number" ? respond(b, { error: { code: "not_found" } }) : respond(200, { browser_blob: { credential_id: CREDENTIAL_NAME, sealed: b } });
    }
    if (path === `/v1/users/${USER}/devices`) hooks.onList?.();
    if (path === `/v1/users/${USER}/devices` && o.hang === "list") return hang(init);
    if (path === `/v1/users/${USER}/devices/${ME}/key` && o.hang === "key") return hang(init);
    if (path === `/v1/users/${USER}/devices`) return o.list ? respond(o.list, {}) : respond(200, { entries: [{ entry: "00", signatures: "00" }], next: null });
    if (path === `/v1/users/${USER}/devices/${ME}/key`) return respond(200, { generations: [{ generation: 1 }], wraps: [{ generation: 1, wrapped_key: "b1" }] });
    return respond(404, {});
  }) as unknown as typeof fetch;
  const call = async <T>(op: string, fields: Record<string, unknown> = {}, transfer: Transferable[] = []): Promise<T> => {
    const cloned = structuredClone(fields, { transfer });
    calls.push({ op, fields: cloned });
    if (op === "status") return status as T;
    if (op === "addRestoreOpen") {
      if (o.open) throw new Error(o.open);
      return { userId: USER, account: o.account === undefined ? "ada@example.com" : o.account, device: ME, token: "t0ken" } as T;
    }
    if (op === "addRestoreCancel") return null as T;
    if (op === "addRestoreFinish") {
      if (cloned.token !== "t0ken") throw new Error("no such restore is under way");
      if (o.finish) throw new Error(o.finish);
      status = { locked: false, paired: true, unlockedUntil: NOW + 1, state: null };
      return module.state() as T;
    }
    return (await gate.answer({ ...cloned, op })) as T;
  };
  const page = new RestorePage({
    call,
    api: API,
    hash: o.hash ?? "",
    async restorePasskey() {
      prompts++;
      if (o.prompt === "cancel") throw new Error("NotAllowedError");
      // `passkey.ts`'s `PasskeyError("no_prf", …)`, by its shape.
      if (o.prompt === "no_prf") throw Object.assign(new Error(NO_PRF_MESSAGE), { reason: "no_prf" });
      const seed = new Uint8Array(32).fill(7);
      seeds.push(seed);
      return { credentialId: CREDENTIAL.slice(), key: {} as CryptoKey, seed };
    },
    remember: (p) => {
      if (o.rememberThrows) throw new DOMException("The quota has been exceeded.", "QuotaExceededError");
      remembered.push(p);
    },
    ...(o.cannotPair === undefined ? {} : { cannotPair: async () => o.cannotPair! }),
    show: (v) => void views.push(v),
    fetch: fetcher,
    now: () => now,
    readTimeoutMs: 20,
  });
  return { page, hooks, views, sent, calls, seeds, remembered, prompts: () => prompts, status: () => status, last: () => views.at(-1)!, tick: (ms: number) => void (now += ms) };
}

test("D25: restoreUrl is the key origin's /restore, carrying /pair's fragment only when the dashboard gives one", () => {
  assert.equal(restoreUrl("https://keys.gruntas.com"), "https://keys.gruntas.com/restore");
  assert.equal(restoreUrl("https://keys.gruntas.com", { userId: USER, machineId: MACHINE }), `https://keys.gruntas.com/restore#user=${USER}&machine=${MACHINE}`);
  assert.equal(restoreUrl("https://keys.gruntas.com", { userId: "a b&c", machineId: MACHINE }), `https://keys.gruntas.com/restore#user=a%20b%26c&machine=${MACHINE}`);
});

test("D25: the fallback links the pairing page with the fragment it was given, and only a well-formed one", () => {
  assert.equal(pairLink(`#user=${USER}&machine=${MACHINE}`), `/pair#user=${USER}&machine=${MACHINE}`);
  for (const bad of ["", "#", `#user=${USER}`, `#user=${USER}&machine=xyz`, `#user=<b>&machine=${MACHINE}`, "#user=u&machine=https://evil.example"]) assert.equal(pairLink(bad), null, bad);
});

test("D25: one armed button, one prompt; the browser is restored, paired and unlocked, and kept", async () => {
  const w = world();
  await w.page.open();
  assert.deepEqual(w.last(), { kind: "ready" });
  assert.equal(copy(w.last()).button, "Use your passkey");
  // Inert until armed.
  assert.equal(w.page.armed(), false);
  await w.page.restore();
  assert.equal(w.prompts(), 0, "a click before the button arms does nothing");
  w.tick(ARM_MS);
  assert.equal(w.page.armed(), true);
  await w.page.restore();
  assert.equal(w.prompts(), 1, "exactly one passkey prompt");
  assert.deepEqual(w.views.map((v) => v.kind), ["opening", "ready", "restoring", "restored"]);
  assert.deepEqual(w.last(), { kind: "restored", account: "ada@example.com" });
  assert.equal(copy(w.last()).message, "This browser is paired and unlocked for ada@example.com. You can close this tab.");
  assert.deepEqual([w.status().paired, w.status().locked], [true, false], "paired and unlocked: every key frame hears `unlocked` from the worker");
  // B09's order: the blob keyless, then the list and its own wrap signed as the restoring browser.
  assert.deepEqual(w.sent.map((s) => `${s.method} ${s.path}`), [`GET /v1/browser_blobs/${CREDENTIAL_NAME}`, `GET /v1/users/${USER}/devices`, `GET /v1/users/${USER}/devices/${ME}/key`]);
  assert.deepEqual(w.sent[0]!.headers, {}, "the blob is read keyless");
  assert.ok(w.sent.slice(1).every((s) => s.headers["X-Krowk-Device"] === ME), "the rest signed as the restoring browser");
  assert.ok(w.sent.every((s) => s.credentials === "omit"), "no cookie");
  assert.deepEqual(w.calls.map((c) => c.op).filter((op) => op.startsWith("addRestore")), ["addRestoreOpen", "addRestoreFinish"]);
  assert.deepEqual(w.calls.find((c) => c.op === "addRestoreFinish")!.fields.wraps, { generation: 1, wrappedKey: "b1", links: [] });
  assert.deepEqual(w.remembered, [{ userId: USER, account: "ada@example.com" }]);
  assert.ok(w.seeds.every(wiped), "the seed the prompt gave is wiped: this page approves nothing");
  // Done: the button doesn't show or arm again.
  assert.equal(copy(w.last()).button, null);
  w.tick(ARM_MS);
  assert.equal(w.page.armed(), false);
});

test("D25: a paired browser is told so, and offered nothing", async () => {
  const w = world({ paired: true });
  await w.page.open();
  assert.deepEqual(w.last(), { kind: "paired" });
  w.tick(ARM_MS);
  await w.page.restore();
  assert.equal(w.prompts(), 0);
});

test("D25: no blob (lock mode keeps none), a removed browser, or a started-over list: one line, and Pair this browser instead", async () => {
  const hash = `#user=${USER}&machine=${MACHINE}`;
  for (const [o, why] of [
    [{ blob: 404 }, NO_BLOB],
    [{ finish: "device_removed: this browser is no longer on the list" }, REMOVED],
    [{ open: "device_list_reset: the list was started over" }, RESET],
  ] as const) {
    const w = world({ ...o, hash });
    await w.page.open();
    w.tick(ARM_MS);
    await w.page.restore();
    assert.deepEqual(w.last(), { kind: "pair-instead", why, pair: `/pair#user=${USER}&machine=${MACHINE}` });
    const c = copy(w.last());
    assert.equal(c.message, why);
    assert.ok(!c.message.includes("\n") && c.message.split(". ").length <= 2, "one line");
    assert.deepEqual([c.button, c.pair], [null, "Pair this browser"]);
    assert.equal(w.page.armed(), false, "nothing to try again");
    assert.deepEqual(w.remembered, []);
    assert.ok(w.seeds.every(wiped));
  }
  // With no fragment from the dashboard, it points to Settings → Devices, and links nothing.
  const w = world({ blob: 404 });
  await w.page.open();
  w.tick(ARM_MS);
  await w.page.restore();
  assert.deepEqual(copy(w.last()), { message: `${NO_BLOB} Pair this browser from Settings → Devices instead.`, button: null, pair: null });
});

test("D25: a cancelled prompt, a stale list or a list that doesn't read offer the button again, armed anew", async () => {
  for (const [o, why] of [
    [{ prompt: "cancel" }, PASSKEY],
    [{ finish: "device_list_refused: the machine list ends at entry 3" }, STALE],
    [{ list: 500 }, "This browser wasn't restored. Try again."],
  ] as const) {
    const w = world(o);
    await w.page.open();
    w.tick(ARM_MS);
    await w.page.restore();
    assert.deepEqual(w.last(), { kind: "retry", why });
    assert.equal(copy(w.last()).button, "Use your passkey");
    assert.equal(w.page.armed(), false, "not at once");
    w.tick(ARM_MS);
    assert.equal(w.page.armed(), true);
    if (o.hasOwnProperty("list")) assert.deepEqual(w.calls.filter((c) => c.op.startsWith("addRestore")).map((c) => [c.op, c.fields.token ?? null]), [["addRestoreOpen", null], ["addRestoreCancel", "t0ken"]], "cancelled in the worker, never finished");
    assert.ok(w.seeds.every(wiped));
  }
});

test("D25: a page that goes mid-restore cancels it in the worker and never finishes it", async () => {
  const w = world();
  await w.page.open();
  w.tick(ARM_MS);
  // The page goes while the list is read.
  w.hooks.onList = () => w.page.abandon();
  await w.page.restore();
  assert.deepEqual(w.calls.filter((c) => c.op.startsWith("addRestore")).map((c) => [c.op, c.fields.token ?? null]), [["addRestoreOpen", null], ["addRestoreCancel", "t0ken"]], "cancelled once, never finished");
  assert.deepEqual(w.remembered, []);
  assert.ok(w.seeds.every(wiped));
});

test("the restore's reasons: the worker's codes, never its text", () => {
  assert.equal(restoreReason(new RestoreError("no-blob")), "no-blob");
  assert.equal(restoreReason(new Error("device_removed: x")), "removed");
  assert.equal(restoreReason(new Error("device_list_reset: x")), "reset");
  assert.equal(restoreReason(new Error("device_list_refused: x")), "stale");
  assert.equal(restoreReason(new Error("anything else")), "failed");
  assert.equal(restoreReason("not an error"), "failed");
});

test("sec review: a restore that went through is reported restored even when remembering it throws (storage blocked or full)", async () => {
  const w = world({ rememberThrows: true });
  await w.page.open();
  w.tick(ARM_MS);
  await w.page.restore();
  assert.deepEqual(w.last(), { kind: "restored", account: "ada@example.com" });
  assert.equal(copy(w.last()).button, null, "no button: a retry would only be refused, paired already");
  assert.deepEqual(w.calls.filter((c) => c.op.startsWith("addRestore")).map((c) => c.op), ["addRestoreOpen", "addRestoreFinish"], "finished, never cancelled");
  assert.ok(w.seeds.every(wiped));
  w.tick(ARM_MS);
  assert.equal(w.page.armed(), false);
});

test("sec review: /restore wipes the approval seed as soon as the worker has its copy, before any signed read", async () => {
  const w = world();
  let atList: boolean | null = null;
  w.hooks.onList = () => void (atList = w.seeds.every(wiped));
  await w.page.open();
  w.tick(ARM_MS);
  await w.page.restore();
  assert.equal(atList, true, "wiped before the list is read");
  assert.equal(w.last().kind, "restored");
  // Every registry read is bounded by its own timeout.
  assert.equal(w.sent.length, 3);
  assert.ok(w.sent.every((s) => s.signal instanceof AbortSignal), "each read carries a timeout signal");
});

test("sec review: a registry that hangs a read, or garbles or withholds the blob, offers the button again, wipes the seed and never finishes", async () => {
  for (const o of [{ hang: "blob" }, { hang: "list" }, { blob: "zz" }, { blob: "abc" }, { blobBody: { nothing: true } }, { blobBody: { browser_blob: { sealed: 42 } } }, { blob: 500 }, { open: "the restore blob does not open" }] as const) {
    const w = world(o);
    await w.page.open();
    w.tick(ARM_MS);
    await w.page.restore();
    const what = JSON.stringify(o);
    assert.deepEqual(w.last(), { kind: "retry", why: NOT_RESTORED }, what);
    assert.ok(w.seeds.every(wiped), `${what}: the seed wiped`);
    assert.ok(!w.calls.some((c) => c.op === "addRestoreFinish"), `${what}: never finished`);
    const opened = w.calls.some((c) => c.op === "addRestoreOpen") && !("open" in o);
    assert.deepEqual(w.calls.filter((c) => c.op === "addRestoreCancel").length, opened ? 1 : 0, `${what}: an opened restore is cancelled`);
    assert.deepEqual(w.remembered, []);
  }
});

test("sec review: a key-wrap read that hangs ends at its timeout, and the restore finishes without the wrap, as an unreadable wrap does", async () => {
  const w = world({ hang: "key" });
  await w.page.open();
  w.tick(ARM_MS);
  await w.page.restore();
  assert.equal(w.last().kind, "restored");
  const finish = w.calls.find((c) => c.op === "addRestoreFinish");
  assert.equal(finish?.fields.wraps, null, "no wrap handed on");
  assert.ok(w.seeds.every(wiped));
});

test("corr review: a passkey without PRF offers pairing instead, never Try again; a pairing in another tab is named", async () => {
  const hash = `#user=${USER}&machine=${MACHINE}`;
  const w = world({ prompt: "no_prf", hash });
  await w.page.open();
  w.tick(ARM_MS);
  await w.page.restore();
  assert.deepEqual(w.last(), { kind: "pair-instead", why: NO_PRF_MESSAGE, pair: `/pair#user=${USER}&machine=${MACHINE}` });
  assert.equal(copy(w.last()).button, null);
  w.tick(ARM_MS);
  assert.equal(w.page.armed(), false, "nothing to try again");
  assert.ok(!w.calls.some((c) => c.op.startsWith("addRestore")));

  const busy = world({ open: "a pairing is under way in another tab: finish or cancel it first" });
  await busy.page.open();
  busy.tick(ARM_MS);
  await busy.page.restore();
  assert.deepEqual(busy.last(), { kind: "retry", why: PAIRING_ELSEWHERE });
  assert.match(copy(busy.last()).message, /another tab/);
  assert.equal(restoreReason(new Error("a pairing is under way in another tab: finish or cancel it first")), "pairing");
});

test("corr review: a browser that can't hold keys is told why when the page opens, and offered no button", async () => {
  const why = "This browser's passkeys don't support the PRF extension, which seals this browser's keys, so it can't be paired as a device.";
  const w = world({ cannotPair: why });
  await w.page.open();
  assert.deepEqual(w.last(), { kind: "failed", why });
  assert.deepEqual(w.calls, [], "the worker isn't asked");
  w.tick(ARM_MS);
  await w.page.restore();
  assert.equal(w.prompts(), 0);
});

test("sec/corr review: the restore page's own port answers only status, the restore's three ops and addSign's two reads", () => {
  assert.deepEqual([...RESTORE_OPS], ["status", "addRestoreOpen", "addRestoreFinish", "addRestoreCancel", "addSign"]);
  for (const op of ["status", "addRestoreOpen", "addRestoreFinish", "addRestoreCancel"]) assert.equal(restoreAsks({ op }), true, op);
  for (const op of ["unlock", "addApprove", "addPublish", "addReseal", "addState", "addAdoptDeviceList", "enroll", "pairBegin", undefined]) assert.equal(restoreAsks({ op }), false, String(op));
  assert.equal(restoreAsks({ op: "addSign", method: "GET", target: `/v1/users/${USER}/devices` }), true);
  assert.equal(restoreAsks({ op: "addSign", method: "GET", target: `/v1/users/${USER}/devices?after=3` }), true);
  assert.equal(restoreAsks({ op: "addSign", method: "GET", target: `/v1/users/${USER}/devices/${ME}/key` }), true);
  for (const [method, target] of [
    ["POST", `/v1/users/${USER}/devices`],
    ["GET", `/v1/users/${USER}/records/approvalKeys`],
    ["GET", "/v1/pairing_links/0123456789abc"],
    ["POST", "/v1/pairing_links/0123456789abc/claim"],
    ["GET", `/v1/users/${USER}/devices/${ME}/key?x=1`],
    ["GET", 42],
  ] as const)
    assert.equal(restoreAsks({ op: "addSign", method, target }), false, `${method} ${String(target)}`);
});

test("corr review: an account the worker read is kept and said only when it is an email's shape, as /pair keeps it", async () => {
  for (const [account, kept] of [["ada@example.com", "ada@example.com"], ["not an email", null], ["a@b@c", null], ["ada@example.com\u202e", null], [null, null]] as const) {
    const w = world({ account });
    await w.page.open();
    w.tick(ARM_MS);
    await w.page.restore();
    assert.deepEqual(w.last(), { kind: "restored", account: kept }, String(account));
    assert.deepEqual(w.remembered, [{ userId: USER, account: kept }], String(account));
  }
});
