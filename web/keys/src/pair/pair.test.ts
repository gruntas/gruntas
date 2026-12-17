// The pairing page's own rules (BRD-7, D6): the browser's name, what it takes
// from the dashboard's link, and when it tells a browser it can't pair.

import { readFileSync } from "node:fs";
import { test } from "node:test";
import assert from "node:assert/strict";
import { APPROVAL_UNFINISHED, ApprovalUnfinished, CHECK_MS, PUBLISH_TRIES, WATCH_MS, approvalSeedOf, browserName, cannotPair, deviceName, fromFragment, normalizeCode, pairedMessage, publishRestoreBlob, watch } from "./pair.ts";

const chromeLinux = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36";
const chromeMac = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36";
const safariMac = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.0 Safari/605.1.15";
const firefoxWin = "Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:140.0) Gecko/20100101 Firefox/140.0";
const edgeWin = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36 Edg/140.0.0.0";

test("a browser is named '<browser> on <os>', and the device list keeps the os as the CLI names it", () => {
  assert.deepEqual(deviceName({ userAgent: chromeLinux, platform: "Linux x86_64" }), { name: "Chrome on Linux", os: "Linux" });
  assert.deepEqual(deviceName({ userAgent: chromeMac, platform: "MacIntel" }), { name: "Chrome on macOS", os: "macOS" });
  assert.deepEqual(deviceName({ userAgent: safariMac, platform: "MacIntel" }), { name: "Safari on macOS", os: "macOS" });
  assert.deepEqual(deviceName({ userAgent: firefoxWin, platform: "Win32" }), { name: "Firefox on Windows", os: "Windows" });
  assert.deepEqual(deviceName({ userAgent: edgeWin, uaPlatform: "Windows" }), { name: "Edge on Windows", os: "Windows" });
  assert.equal(browserName({ userAgent: "HeadlessChrome/140.0.0.0" }), "Chrome");
});

test("Brave, whose user agent is Chrome's or Safari's, is named by navigator.brave", () => {
  assert.deepEqual(deviceName({ userAgent: chromeMac, platform: "MacIntel", brave: true }), { name: "Brave on macOS", os: "macOS" });
  assert.deepEqual(deviceName({ userAgent: safariMac, platform: "iPhone", brave: true }), { name: "Brave on iOS", os: "iOS" });
  assert.deepEqual(deviceName({ userAgent: chromeMac, platform: "MacIntel", brave: false }), { name: "Chrome on macOS", os: "macOS" });
});

test("the link names the person and the machine showing the code, or nothing", () => {
  const machine = "0123456789abcdef0123456789abcdef";
  assert.deepEqual(fromFragment(`#user=u_42&machine=${machine}`), { userId: "u_42", aDevice: machine });
  for (const bad of ["", "#", "#user=u_42", `#machine=${machine}`, `#user=a/b&machine=${machine}`, "#user=u&machine=XYZ", `#user=&machine=${machine}`]) assert.equal(fromFragment(bad), null, bad);
});

test("a browser without SharedWorker or PRF is told it can't pair", async () => {
  const pk = (caps?: Record<string, boolean>) => Object.assign(function () {}, caps ? { getClientCapabilities: async () => caps } : {});
  assert.match((await cannotPair({ PublicKeyCredential: pk(), credentials: {} })) ?? "", /SharedWorker/);
  assert.match((await cannotPair({ SharedWorker: function () {}, credentials: {} })) ?? "", /no passkeys/);
  assert.match((await cannotPair({ SharedWorker: function () {}, PublicKeyCredential: pk({ "extension:prf": false }), credentials: {} })) ?? "", /PRF/);
  assert.equal(await cannotPair({ SharedWorker: function () {}, PublicKeyCredential: pk({ "extension:prf": true }), credentials: {} }), null);
  assert.equal(await cannotPair({ SharedWorker: function () {}, PublicKeyCredential: pk(), credentials: {} }), null);
});

test("a typed code loses its spaces and its case", () => {
  assert.equal(normalizeCode(" abcd-efgh "), "ABCD-EFGH");
});

test("D24: while no code is waiting, it checks every 3 s for 10 minutes, then gives up once; stopped, it checks no more", () => {
  assert.deepEqual([CHECK_MS, WATCH_MS], [3000, 600_000]);
  let now = 0;
  let tick: (() => void) | null = null;
  const clock = { now: () => now, every: (f: () => void, ms: number) => (assert.equal(ms, CHECK_MS), (tick = f), 1), stop: () => void (tick = null) };
  let checks = 0;
  let gaveUp = 0;
  watch(() => void checks++, () => void gaveUp++, clock);
  while (tick) {
    now += CHECK_MS;
    (tick as () => void)();
  }
  assert.equal(checks, WATCH_MS / CHECK_MS - 1);
  assert.equal(gaveUp, 1);

  const stop = watch(() => void checks++, () => void gaveUp++, clock);
  stop();
  assert.equal(tick, null);
});

test("D9: the approval key's seed, or one fixed sentence when its prompt fails or is cancelled; the PRF output is wiped either way", async () => {
  const seed = new Uint8Array(32).fill(7);
  // Given at creation: derived from it, with no prompt, and it is wiped.
  let prompts = 0;
  const prf = new Uint8Array(32).fill(1);
  const fromPrf = async (p: Uint8Array) => (assert.ok(p.some((b) => b === 1)), seed);
  assert.equal(await approvalSeedOf(prf, { fromPrf, fromPasskey: async () => (prompts++, seed) }), seed);
  assert.equal(prompts, 0);
  assert.ok(prf.every((b) => b === 0), "wiped");
  // Not given: a prompt of its own.
  assert.equal(await approvalSeedOf(undefined, { fromPrf, fromPasskey: async () => (prompts++, seed) }), seed);
  assert.equal(prompts, 1);
  // Cancelled, no PRF output, or a failure deriving it: one fixed sentence, never the passkey's own words.
  for (const fail of [new DOMException("The operation either timed out or was not allowed.", "NotAllowedError"), new Error("The passkey gave no PRF output for the approval key.")]) {
    await assert.rejects(approvalSeedOf(undefined, { fromPrf, fromPasskey: async () => Promise.reject(fail) }), (e) => e instanceof ApprovalUnfinished && (e as Error).message === APPROVAL_UNFINISHED);
  }
  const failing = new Uint8Array(32).fill(1);
  await assert.rejects(approvalSeedOf(failing, { fromPrf: async () => Promise.reject(new Error("hkdf")), fromPasskey: async () => seed }), ApprovalUnfinished);
  assert.ok(failing.every((b) => b === 0), "wiped when it fails too");
  await assert.rejects(approvalSeedOf(undefined, { fromPrf, fromPasskey: async () => new Uint8Array(31) }), ApprovalUnfinished, "a seed of the wrong size");
  assert.match(APPROVAL_UNFINISHED, /^[^\n]{1,100}$/);
});

// B09 (the onboarding-link spec, D11): once paired, the restore blob the pairing sealed is kept.
const PUT = { method: "PUT", target: "/v1/browser_blobs/q1Yt0r2c9x8wPZb7mL4kHg", body: '{"browser_blob":{"sealed":"01ab"}}', headers: { "X-Krowk-Device": "00".repeat(16) } };
const answer = (status: number, code?: string) => new Response(JSON.stringify(code ? { error: { code } } : { browser_blob: {} }), { status });

test("B09: lock mode publishes nothing: the worker signs no PUT, and the page sends none", async () => {
  let sent = 0;
  const outcome = await publishRestoreBlob({ sign: async () => null, send: async () => (sent++, answer(200)), wait: async () => {} });
  assert.equal(outcome, "none");
  assert.equal(sent, 0);
});

test("B09: the blob's PUT waits out the list taking this browser, signed afresh each try, and stops at any other refusal", async () => {
  const run = async (answers: Response[]) => {
    const sent: unknown[] = [];
    let signed = 0;
    const outcome = await publishRestoreBlob({ sign: async () => (signed++, PUT), send: async (r) => (sent.push(r), answers.shift() ?? answer(200)), wait: async () => {} });
    return { outcome, sent: sent.length, signed };
  };
  assert.deepEqual(await run([answer(403, "not_a_browser"), answer(401, "unauthorized"), answer(503, "internal")]), { outcome: "kept", sent: 4, signed: 4 });
  assert.deepEqual(await run([answer(403, "restore_locked")]), { outcome: "failed", sent: 1, signed: 1 }, "the registry's lock mode ends it");
  assert.deepEqual(await run([answer(409, "too_many_blobs")]), { outcome: "failed", sent: 1, signed: 1 });
  const never = await run(new Array(PUBLISH_TRIES + 5).fill(0).map(() => answer(403, "not_a_browser")));
  assert.deepEqual(never, { outcome: "failed", sent: PUBLISH_TRIES, signed: PUBLISH_TRIES }, "bounded");
});

test("B09 (review): /pair says what became of the restore blob: lock mode and a blob too large are said, never shown as plain success", () => {
  const plain = "This browser is paired. You can close this tab.";
  assert.equal(pairedMessage("sealed", "kept"), plain);
  assert.equal(pairedMessage("noApprovalKey", "none"), plain);
  assert.match(pairedMessage("lockMode", "none"), /Lock mode is on, so your passkey won't restore it/);
  assert.match(pairedMessage("tooLarge", "none"), /can't restore it on a new computer/);
  assert.match(pairedMessage("sealed", "failed"), /wasn't saved yet\. It is saved when you next add a machine/);
  for (const r of ["lockMode", "tooLarge"] as const) assert.notEqual(pairedMessage(r, "none"), plain, r);
  // A passkey that can't be found without its id (credProps.rk false) is said at pairing, not found out at restore.
  assert.match(pairedMessage("sealed", "kept", false), /can't be found from a new computer/);
  assert.equal(pairedMessage("sealed", "kept", true), plain);
  assert.equal(pairedMessage("sealed", "kept", null), plain, "a browser that doesn't say is taken at its word");
  for (const r of ["sealed", "lockMode", "noApprovalKey", "tooLarge"] as const) for (const o of ["kept", "none", "failed"] as const) assert.doesNotMatch(pairedMessage(r, o), /device/i);
  const main = readFileSync(new URL("./main.ts", import.meta.url), "utf8");
  assert.match(main, /restore: e\.restore === "sealed"/, "only a sealed blob is kept as one an add seals again");
});
