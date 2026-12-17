// The key store in a real browser (BRD-5): Chromium with its virtual
// authenticator, with and without PRF, against the built site and the test
// harness (`npm test` builds both). The pages are served at
// keys.gruntas.localhost, which Chromium resolves to this machine, so the
// passkeys' relying party is the development key origin's own.
//
// CHROME names a Chromium or Chrome to run instead of Playwright's own.

import { test, before, after } from "node:test";
import assert from "node:assert/strict";
import { createServer } from "node:http";
import { existsSync, mkdtempSync, readFileSync, rmSync, statSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, dirname, extname, normalize } from "node:path";
import { fileURLToPath } from "node:url";
import { chromium } from "playwright-core";

const here = dirname(fileURLToPath(import.meta.url));
const roots = [join(here, "../dist"), join(here, "../dist-test")];
const types = { ".html": "text/html; charset=utf-8", ".js": "text/javascript; charset=utf-8" };

let server;
let origin;

before(async () => {
  server = createServer((req, res) => {
    const path = normalize(new URL(req.url, "http://x").pathname).replace(/^\/+/, "");
    const file = path.startsWith("..") ? undefined : roots.map((r) => join(r, path)).find((f) => existsSync(f) && statSync(f).isFile());
    if (!file) return res.writeHead(404).end();
    res.writeHead(200, { "content-type": types[extname(file)] ?? "application/octet-stream" }).end(readFileSync(file));
  });
  await new Promise((r) => server.listen(0, "127.0.0.1", r));
  origin = `http://keys.gruntas.localhost:${server.address().port}`;
});

after(() => server.close());

const profiles = [];
after(() => profiles.forEach((p) => rmSync(p, { recursive: true, force: true })));

function profile() {
  const p = mkdtempSync(join(tmpdir(), "gruntas-keys-"));
  profiles.push(p);
  return p;
}

async function launch(dir) {
  return chromium.launchPersistentContext(dir, {
    headless: true,
    executablePath: process.env.CHROME || undefined,
    args: ["--no-proxy-server", "--host-resolver-rules=MAP *.localhost 127.0.0.1"],
  });
}

/** A tab on the harness, with a virtual authenticator unless `prf` is null. */
async function tab(context, prf = true, resident = true) {
  const page = await context.newPage();
  const cdp = await context.newCDPSession(page);
  let authenticatorId;
  if (prf !== null) {
    await cdp.send("WebAuthn.enable");
    ({ authenticatorId } = await cdp.send("WebAuthn.addVirtualAuthenticator", {
      options: { protocol: "ctap2", ctap2Version: "ctap2_1", transport: "internal", hasResidentKey: resident, hasUserVerification: true, isUserVerified: true, automaticPresenceSimulation: true, hasPrf: prf },
    }));
  }
  page.on("pageerror", (e) => console.error("page error:", e));
  await page.goto(`${origin}/harness.html`);
  await page.waitForFunction(() => document.title === "ready");
  const h = (name, ...args) => page.evaluate(([n, a]) => window.harness[n](...a), [name, args]);
  const assertions = async () => (prf === null ? 0 : (await cdp.send("WebAuthn.getCredentials", { authenticatorId })).credentials.reduce((n, c) => n + c.signCount, 0));
  return { page, h, assertions };
}

/** Every byte string in a dump of the database, wherever it sits. */
function byteStrings(v, out = []) {
  if (v && typeof v === "object") {
    if (Array.isArray(v.bytes)) out.push(Buffer.from(v.bytes));
    else for (const x of Object.values(v)) byteStrings(x, out);
  }
  return out;
}

/** No 16-byte run of any slot's plaintext appears anywhere in the database. */
function assertSealed(dump, plaintext) {
  const stored = byteStrings(dump);
  for (const { slot, bytes } of plaintext) {
    const p = Buffer.from(bytes);
    for (let i = 0; i + 16 <= p.length; i++) {
      const run = p.subarray(i, i + 16);
      assert.ok(!stored.some((s) => s.includes(run)), `${slot}'s bytes ${i}..${i + 16} are in IndexedDB as they are`);
    }
  }
}

function assertShapes(dump) {
  const e = dump.passkey.enrollment;
  assert.equal(e.restPublic.cryptoKey.type, "public");
  assert.equal(e.iv.bytes.length, 12);
  for (const [slot, s] of Object.entries(dump.sealed)) {
    assert.deepEqual(Object.keys(s).sort(), ["ct", "epk", "iv"], slot);
    assert.equal(s.epk.bytes.length, 65);
  }
  for (const [slot, s] of Object.entries(dump.unlocked)) assert.deepEqual(Object.keys(s).sort(), ["ct", "iv"], slot);
  const u = dump.unlock.unlock;
  if (u) assert.deepEqual(u.key.cryptoKey, { type: "secret", extractable: false, algorithm: "AES-GCM", usages: ["encrypt", "decrypt"] });
}

test("keys are never written to IndexedDB unsealed, through pairing, lock and unlock", { timeout: 60_000 }, async () => {
  const context = await launch(profile());
  try {
    const { h, page } = await tab(context);
    await h("open", "sealed");
    const enrolled = await h("enroll", "Chromium on Linux");
    assert.ok(enrolled.ok, JSON.stringify(enrolled));
    const paired = await h("pairStart", "2345-6789");
    assert.ok(paired.ok, JSON.stringify(paired));

    const plaintext = await h("dump", "sealed");
    const taken = await page.evaluate(() => window.harness.plaintext);
    assert.deepEqual([...new Set(taken.map((w) => w.slot))].sort(), ["device", "signing"]);
    assert.deepEqual(Object.keys(plaintext.sealed).sort(), ["device", "signing"]);
    assert.deepEqual(Object.keys(plaintext.unlocked).sort(), ["device", "signing"]);
    assertShapes(plaintext);
    assertSealed(plaintext, taken);

    assert.ok((await h("lock")).ok);
    const locked = await h("dump", "sealed");
    assert.deepEqual(locked.unlock, {});
    assert.deepEqual(locked.unlocked, {});
    assert.deepEqual(Object.keys(locked.sealed).sort(), ["device", "signing"]);

    const unlocked = await h("unlock");
    assert.ok(unlocked.ok, JSON.stringify(unlocked));
    assert.equal(unlocked.value.state.device.id.length, 32);
    const again = await h("dump", "sealed");
    assertShapes(again);
    assertSealed(again, taken);
  } finally {
    await context.close();
  }
});

test("a passkey without PRF is refused at pairing, with the reason, and nothing is kept", { timeout: 60_000 }, async () => {
  const context = await launch(profile());
  try {
    const { h } = await tab(context, false);
    await h("open", "no-prf");
    const created = await h("createPasskey", "Chromium on Linux");
    assert.equal(created.ok, false);
    assert.equal(created.error.reason, "no_prf");
    assert.match(created.error.message, /doesn't support the PRF extension/);
    const enrolled = await h("enroll", "Chromium on Linux");
    assert.equal(enrolled.ok, false);
    assert.equal(enrolled.error.reason, "no_prf");
    assert.deepEqual((await h("dump", "no-prf")).passkey, {});
  } finally {
    await context.close();
  }
});

test("an unlock lasts 24 hours, a fresh worker inside them needs no tap, and Lock or the expiry ends it", { timeout: 60_000 }, async () => {
  const context = await launch(profile());
  try {
    const { h, assertions } = await tab(context);
    const t0 = 1_800_000_000_000;
    await h("setClock", t0);
    await h("open", "expiry");
    assert.ok((await h("enroll", "Chromium on Linux")).ok);
    assert.ok((await h("pairStart", "2345-6789")).ok);
    assert.equal((await h("status")).value.unlockedUntil, t0 + 24 * 3600 * 1000);

    assert.ok((await h("lock")).ok);
    assert.equal((await h("status")).value.locked, true);
    assert.equal((await h("openBoard")).error.code, "locked");

    assert.equal((await h("unlockWithAnother")).error.code, "refused");
    const before = await assertions();
    const u = await h("unlock");
    assert.ok(u.ok, JSON.stringify(u));
    assert.equal(await assertions(), before + 1, "one tap");
    const opened = await h("openBoard");
    assert.notEqual(opened.error.code, "locked", "unlocked, the bytes are what is refused");

    await h("advance", 24 * 3600 * 1000 - 1);
    await h("open", "expiry"); // a fresh worker: the browser reopened
    const resumed = await h("status");
    assert.equal(resumed.value.locked, false);
    assert.equal(resumed.value.state.device.id, u.value.state.device.id);
    assert.equal(await assertions(), before + 1, "no tap");

    await h("advance", 1);
    assert.equal((await h("openBoard")).error.code, "locked");
    assert.equal((await h("status")).value.locked, true);
    const dump = await h("dump", "expiry");
    assert.deepEqual(dump.unlock, {});
    assert.deepEqual(dump.unlocked, {});
    assert.deepEqual(Object.keys(dump.sealed).sort(), ["device", "signing"]);
    await h("open", "expiry");
    assert.equal((await h("status")).value.locked, true);

    // An expiry further out than an unlock lasts was not written by an unlock.
    assert.ok((await h("unlock")).ok);
    await h("setStoredExpiry", "expiry", t0 + 24 * 3600 * 1000 * 3);
    await h("open", "expiry");
    assert.equal((await h("status")).value.locked, true);
    assert.deepEqual((await h("dump", "expiry")).unlock, {});
  } finally {
    await context.close();
  }
});

test("the SharedWorker: one unlock serves every tab, reopening the browser needs no tap, Lock and the expiry lock every tab", { timeout: 60_000 }, async () => {
  const dir = profile();
  let context = await launch(dir);
  try {
    const one = await tab(context);
    const enrolled = await one.h("workerEnroll", "Chromium on Linux");
    assert.ok(enrolled.ok && enrolled.value.ok, JSON.stringify(enrolled));
    assert.equal(enrolled.value.result.locked, false);

    const two = await tab(context, null);
    const status = await two.h("frameAsk", { op: "status" });
    assert.equal(status.result.locked, false, "the other tab is unlocked too");

    // What the worker refuses: an unlock without the passkey's key, the
    // pairing's and the popup's operations on a frame port, and anything off the list.
    assert.equal((await two.h("frameAsk", { op: "unlock" })).error.code, "bad_request");
    assert.equal((await two.h("frameAsk", { op: "enroll", credentialId: new Uint8Array(4) })).error.code, "refused");
    assert.equal((await two.h("frameAsk", { op: "export" })).error.code, "refused");
    assert.equal((await two.h("frameAsk", { op: "signRequest", method: "POST", target: "/v1/devices" })).error.code, "refused");
    // The confirmation gate answers a popup port: a request id nothing staged has no outcome left.
    assert.equal((await two.h("popupAsk", { op: "pending", requestId: "x" })).error.code, "expired");

    assert.equal((await one.h("frameAsk", { op: "lock" })).result.locked, true);
    assert.equal((await two.h("frameAsk", { op: "openBoard", host: "00112233445566778899aabbccddeeff", sealed: new Uint8Array(3) })).error.code, "locked");
    assert.ok((await two.h("frameEvents")).some((e) => e.event === "locked"), "the other tab heard it lock");

    const unlocked = await one.h("workerUnlock");
    assert.ok(unlocked.ok && unlocked.value.ok, JSON.stringify(unlocked));
    assert.equal((await two.h("frameAsk", { op: "status" })).result.locked, false);

    // The browser closes and opens again, with no authenticator at all.
    await context.close();
    context = await launch(dir);
    const three = await tab(context, null);
    assert.equal((await three.h("frameAsk", { op: "status" })).result.locked, false, "no tap inside the 24 hours");
    const op = await three.h("frameAsk", { op: "openBoard", host: "00112233445566778899aabbccddeeff", sealed: new Uint8Array(3) });
    assert.notEqual(op.error.code, "locked");

    // 24 hours later, as the store says, the browser opens locked.
    assert.ok(await three.h("setStoredExpiry", "gruntas-keys", Date.now() - 1));
    await context.close();
    context = await launch(dir);
    const four = await tab(context, null);
    assert.equal((await four.h("frameAsk", { op: "status" })).result.locked, true);
    assert.equal((await four.h("frameAsk", { op: "openBoard", host: "00112233445566778899aabbccddeeff", sealed: new Uint8Array(3) })).error.code, "locked");
    const dump = await four.h("dump", "gruntas-keys");
    assert.deepEqual(dump.unlock, {});
    assert.deepEqual(dump.unlocked, {});
  } finally {
    await context.close();
  }
});

// D11, the review's Major: the worker's restore lifecycle against the real
// module and IndexedDB. A restore is ended only by the token its open gave;
// a way out never wipes a browser that paired meanwhile.
test("a restore: a wrong or stale token is refused and wipes nothing; a pairing elsewhere survives the restore's end; a lock ends it; a failed open keeps no passkey; an abandoned one times out", { timeout: 60_000 }, async () => {
  const context = await launch(profile());
  try {
    const { h } = await tab(context);
    const db = "restore";
    const enrolled = async () => Object.keys((await h("dump", db)).passkey).length > 0;

    // A wrong token, then a stale one, are refused and wipe nothing.
    await h("open", db);
    const opened = await h("restoreOpen", "ok");
    assert.ok(opened.ok, JSON.stringify(opened));
    const token = opened.value;
    for (const wrong of ["0".repeat(32), "", null, token.toUpperCase()]) {
      const r = await h("restoreFinish", wrong);
      assert.equal(r.ok, false, String(wrong));
      assert.equal(r.error.code, "refused");
      assert.ok(await enrolled(), `${wrong}: the restore's passkey still enrolled`);
      await h("restoreCancel", wrong);
      assert.ok(await enrolled(), `${wrong}: a cancel by it wipes nothing`);
    }
    assert.ok((await h("restoreFinish", token)).ok, "its own token finishes it");
    assert.equal((await h("restoreFinish", token)).ok, false, "once");
    await h("restoreCancel", token);
    assert.ok(await enrolled(), "a stale token's cancel wipes nothing");

    // Another tab paired while this restore was open: the restore's late cancel or finish leaves that pairing whole.
    await h("open", "restore-2");
    const second = await h("restoreOpen", "ok");
    assert.ok(second.ok);
    assert.ok((await h("pairElsewhere", "restore-2")).ok);
    const before = await h("dump", "restore-2");
    assert.ok(before.sealed["user-keys"] && before.sealed["device-list"] && Object.keys(before.passkey).length > 0);
    assert.equal((await h("restoreFinish", second.value)).ok, false, "the pairing's passkey ended the restore");
    await h("restoreCancel", second.value);
    const after = await h("dump", "restore-2");
    assert.deepEqual(Object.keys(after.sealed).sort(), Object.keys(before.sealed).sort(), "the paired store intact");
    assert.deepEqual(after.passkey, before.passkey, "its enrollment intact");

    // A lock during a restore ends it: the finish is refused.
    await h("open", "restore-3");
    const third = await h("restoreOpen", "ok");
    assert.ok(third.ok);
    assert.ok((await h("lock")).ok);
    const late = await h("restoreFinish", third.value);
    assert.equal(late.ok, false);
    assert.equal(late.error.code, "refused");

    // The module refuses the bytes: the open fails, and no passkey is left enrolled for an unpaired browser.
    await h("open", "restore-4");
    const failed = await h("restoreOpen", "garbage");
    assert.equal(failed.ok, false);
    const dump = await h("dump", "restore-4");
    assert.deepEqual([dump.passkey, dump.sealed, dump.unlocked, dump.unlock], [{}, {}, {}, {}], "nothing kept");
    assert.equal((await h("status")).value.paired, false);

    // Abandoned (its page never came back): cancelled at its timeout, keeping nothing.
    await h("open", "restore-5");
    await h("setRestoreTimeout", 200);
    const fifth = await h("restoreOpen", "ok");
    assert.ok(fifth.ok);
    await new Promise((r) => setTimeout(r, 600));
    assert.equal((await h("restoreFinish", fifth.value)).ok, false, "timed out");
    const gone = await h("dump", "restore-5");
    assert.deepEqual([gone.passkey, gone.sealed], [{}, {}], "its passkey and keys gone");
  } finally {
    await context.close();
  }
});

test("D11: a passkey a fresh browser couldn't find (not discoverable) is refused at pairing, not discovered missing at restore", { timeout: 60_000 }, async () => {
  const context = await launch(profile());
  try {
    const { h } = await tab(context, true, false);
    const r = await h("createPasskey", "Chromium on Linux");
    assert.equal(r.ok, false, JSON.stringify(r));
    assert.equal(r.error.reason, "cancelled");
    const ok = await tab(context, true, true);
    assert.ok((await ok.h("createPasskey", "Chromium on Linux")).ok, "a discoverable one is made");
  } finally {
    await context.close();
  }
});
