// A browser pairs against a real `gruntas devices add`, end to end (BRD-5,
// BRD-7, BRD-10; make keys-e2e): Chromium with a virtual authenticator (PRF)
// on the built site, served with _headers.development at
// keys.gruntas.localhost beside a stand-in dashboard at app.gruntas.localhost,
// against the stand-in registry and a machine on the person's list running the
// real binary (crates/gruntas/examples/browser_world.rs).
//
// The registry's session-held pairing relay is the registry train's to build
// (RB03, RB07), so the relay is this test's: the stand-in dashboard hands
// the key frame's pairing events to it, and it carries them to the stand-in
// registry on the browser's key, as `gruntas sync join` does. The key origin
// itself makes no request: everything it says goes out through the frame.
//
// Needs `make wasm-pkg`, `npm run build`, and the binary and the example:
// `cargo build -p gruntas --features harness --example browser_world`.
// CHROME names a Chromium or Chrome to run instead of Playwright's own.

import { test, before, after } from "node:test";
import assert from "node:assert/strict";
import { createServer, request } from "node:http";
import { spawn } from "node:child_process";
import { createInterface } from "node:readline";
import { existsSync, mkdtempSync, readFileSync, rmSync, statSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, dirname, extname, normalize } from "node:path";
import { fileURLToPath } from "node:url";
import { chromium } from "playwright-core";

const here = dirname(fileURLToPath(import.meta.url));
const dist = join(here, "../dist");
const world = join(here, "../../../target/debug/examples/browser_world");
const types = { ".html": "text/html; charset=utf-8", ".js": "text/javascript; charset=utf-8", ".css": "text/css; charset=utf-8" };

/** _headers.development's rules, as Cloudflare Pages applies them. */
function headersFor(path) {
  const rules = new Map();
  let current = null;
  for (const line of readFileSync(join(here, "../_headers.development"), "utf8").split("\n")) {
    if (line.trim() === "" || line.startsWith("#")) continue;
    if (!/^\s/.test(line)) rules.set(line.trim(), (current = []));
    else current.push(line.trim());
  }
  const out = new Map();
  for (const rule of ["/*", path]) {
    for (const l of rules.get(rule) ?? []) {
      if (l.startsWith("!")) out.delete(l.slice(1).trim().toLowerCase());
      else out.set(l.slice(0, l.indexOf(":")).toLowerCase(), l.slice(l.indexOf(":") + 1).trim());
    }
  }
  return Object.fromEntries(out);
}

let server;
let port;
let keysOrigin;
let appOrigin;

// The stand-in dashboard: the key frame in a hidden iframe, and a small bridge
// the test calls. Bytes cross as hex.
const dashboard = () => `<!doctype html><meta charset="utf-8"><title>dashboard</title>
<iframe id="f" src="${keysOrigin}/frame.html" allow="publickey-credentials-get"></iframe>
<script>
const hex = (u) => [...u].map((b) => b.toString(16).padStart(2, "0")).join("");
const unhex = (h) => Uint8Array.from(h.match(/../g) || [], (x) => parseInt(x, 16));
window.events = [];
let port, n = 0;
const waiting = new Map();
window.connect = () => new Promise((resolve) => {
  const c = new MessageChannel();
  port = c.port1;
  port.onmessage = ({ data }) => {
    if (data.kind === "ready") return resolve(data);
    if (data.kind === "event") return void window.events.push(data.event === "pairing" ? { event: "pairing", step: data.outgoing.step, message: hex(data.outgoing.message) } : data);
    waiting.get(data.id)?.(data);
    waiting.delete(data.id);
  };
  document.getElementById("f").contentWindow.postMessage({ channel: "gruntas/key-frame", version: 1 }, ${JSON.stringify(keysOrigin)}, [c.port2]);
});
window.ask = (m) => new Promise((resolve) => {
  const id = "d" + ++n;
  waiting.set(id, resolve);
  const x = { ...m, id };
  if (x.sealed) x.sealed = unhex(x.sealed);
  if (x.message) x.message = unhex(x.message);
  port.postMessage(x);
});
</script>`;

before(async () => {
  server = createServer((req, res) => {
    const host = (req.headers.host ?? "").split(":")[0];
    const url = new URL(req.url, "http://x");
    if (host !== "keys.gruntas.localhost") return res.writeHead(200, { "content-type": types[".html"] }).end(dashboard());
    if (url.pathname === "/favicon.ico") return res.writeHead(204).end();
    const path = normalize(url.pathname).replace(/^\/+/, "");
    // Cloudflare Pages serves /pair from pair.html.
    const file = path.startsWith("..") ? undefined : [join(dist, path), join(dist, `${path}.html`)].find((f) => existsSync(f) && statSync(f).isFile());
    if (!file || !existsSync(file) || !statSync(file).isFile()) return res.writeHead(404).end();
    res.writeHead(200, { "content-type": types[extname(file)] ?? "application/octet-stream", ...headersFor(url.pathname) }).end(readFileSync(file));
  });
  await new Promise((r) => server.listen(0, "127.0.0.1", r));
  port = server.address().port;
  keysOrigin = `http://keys.gruntas.localhost:${port}`;
  appOrigin = `http://app.gruntas.localhost:${port}`;
});
after(() => server.close());

/** The machine on the person's list, and the stand-in registry: JSON lines with the example. */
function startWorld() {
  assert.ok(existsSync(world), `${world} is missing: cargo build -p gruntas --features harness --example browser_world`);
  const child = spawn(world, [], { stdio: ["pipe", "pipe", "inherit"] });
  const lines = createInterface({ input: child.stdout })[Symbol.asyncIterator]();
  const next = async () => JSON.parse((await lines.next()).value);
  const ask = async (cmd) => (child.stdin.write(JSON.stringify({ cmd }) + "\n"), next());
  return next().then((info) => ({ ...info, ask, quit: () => child.stdin.end(JSON.stringify({ cmd: "quit" }) + "\n") }));
}

/** A request to the stand-in registry as the dashboard's relay makes it: on the browser's key, addressed as the registry's own origin. */
function registry(info, method, path, { body, headers = {}, token = info.token } = {}) {
  const url = new URL(info.api.replace(/\/v1$/, "") + path);
  return new Promise((resolve, reject) => {
    const req = request(url, { method, headers: { authorization: `Bearer ${token}`, host: "api.gruntas.localhost", "x-forwarded-proto": "https", "content-type": "application/json", ...headers } }, (res) => {
      const chunks = [];
      res.on("data", (c) => chunks.push(c));
      res.on("end", () => resolve({ status: res.statusCode, json: (() => { try { return JSON.parse(Buffer.concat(chunks).toString()); } catch { return null; } })() }));
    });
    req.on("error", reject);
    req.end(body);
  });
}

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

/** One browser profile, a dashboard tab with the key frame connected, and a key-origin tab with a virtual authenticator. */
async function scenario() {
  const profile = mkdtempSync(join(tmpdir(), "gruntas-e2e-"));
  const context = await chromium.launchPersistentContext(profile, {
    headless: true,
    executablePath: process.env.CHROME || undefined,
    args: ["--no-proxy-server", "--host-resolver-rules=MAP *.localhost 127.0.0.1"],
  });
  const info = await startWorld();
  const dash = await context.newPage();
  await dash.goto(`${appOrigin}/`);
  await dash.frames().find((f) => f.url().startsWith(keysOrigin))?.waitForLoadState("load");
  await dash.waitForFunction(() => document.getElementById("f")?.contentWindow);
  await sleep(500);
  await dash.evaluate(() => window.connect());
  const ask = (m) => dash.evaluate((m) => window.ask(m), m);
  const keysTab = await context.newPage();
  const cdp = await context.newCDPSession(keysTab);
  await cdp.send("WebAuthn.enable");
  await cdp.send("WebAuthn.addVirtualAuthenticator", {
    options: { protocol: "ctap2", ctap2Version: "ctap2_1", transport: "internal", hasResidentKey: true, hasUserVerification: true, isUserVerified: true, automaticPresenceSimulation: true, hasPrf: true },
  });
  const errors = [];
  keysTab.on("pageerror", (e) => errors.push(String(e)));
  const close = async () => {
    info.quit();
    await context.close();
    rmSync(profile, { recursive: true, force: true });
  };
  return { info, dash, ask, keysTab, errors, close };
}

/**
 * The relay: what the key frame hands the dashboard goes to the registry, and
 * what the registry holds for the browser comes back, until the pairing is
 * done or over.
 */
async function relay(s, deadlineMs = 60000) {
  const { info, dash, ask } = s;
  const deadline = Date.now() + deadlineMs;
  const field = async (name) => {
    while (Date.now() < deadline) {
      const r = await registry(info, "GET", `/v1/users/${info.user}/pairing`);
      if (r.status === 410 || r.status === 404) return null;
      if (r.json?.[name]) return r.json[name];
      await sleep(100);
    }
    return null;
  };
  const ended = async () => (await ask({ op: "pairingMessage", step: "ended" }), "ended");
  const put = (step, name, message) => registry(info, "PUT", `/v1/users/${info.user}/pairing/${step}`, { body: JSON.stringify({ pairing: { [name]: message } }) });
  while (Date.now() < deadline) {
    const events = await dash.evaluate(() => window.events.splice(0));
    for (const e of events) {
      if (e.event !== "pairing") continue;
      if (e.step === "hello") {
        assert.equal((await put("join", "joiner_message", e.message)).status, 200);
        const spake = await field("initiator_message");
        if (spake === null) return ended();
        await ask({ op: "pairingMessage", step: "spake", message: spake });
      } else if (e.step === "confirmation") {
        assert.equal((await put("confirmation", "joiner_confirmation", e.message)).status, 200);
        const reply = await field("sealed_reply");
        if (reply === null) return ended();
        await ask({ op: "pairingMessage", step: "reply", message: reply });
      } else if (e.step === "acknowledgement") {
        assert.equal((await put("acknowledgement", "joiner_ack", e.message)).status, 200);
        return "acknowledged";
      }
    }
    await sleep(100);
  }
  throw new Error("the pairing did not finish in time");
}

async function pair(s, code) {
  const { info, keysTab } = s;
  await keysTab.goto(`${keysOrigin}/pair#user=${info.user}&machine=${info.machine}`);
  assert.equal(await keysTab.isVisible("#code"), true, await keysTab.textContent("#message"));
  await keysTab.fill("#code", code.toLowerCase());
  await keysTab.click("#pair");
}

/** What the dashboard reads for the key frame: the registry's ciphertext, on the browser's signed GET. */
async function signedGet(s, target) {
  const signed = await s.ask({ op: "signRequest", method: "GET", target });
  assert.ok(signed.ok, JSON.stringify(signed));
  const r = await registry(s.info, "GET", target, { headers: signed.result.headers });
  assert.equal(r.status, 200, `${target}: ${JSON.stringify(r.json)}`);
  return r.json;
}

test("a browser pairs against `devices add`, unlocks, opens a board, and a ping's answer opens", async () => {
  const s = await scenario();
  try {
    const { info, keysTab, ask, dash } = s;
    const added = await info.ask("add");
    info.machine = added.machine;
    await pair(s, added.code);
    assert.equal(await relay(s), "acknowledged");
    await keysTab.waitForFunction(() => document.getElementById("message")?.textContent?.includes("This browser is paired"), null, { timeout: 15000 });
    const done = await info.ask("added");
    assert.ok(done.ok, done.said);
    assert.ok(done.said.includes("Add the browser 'Chrome on Linux' (Linux)"), done.said);
    assert.deepEqual(done.listed.find((d) => d[0] === "Chrome on Linux"), ["Chrome on Linux", "browser"]);

    // Paired is unlocked for the day; Lock, then one tap on /unlock.
    const status = (await ask({ op: "status" })).result;
    assert.deepEqual([status.paired, status.locked], [true, false]);
    assert.equal((await ask({ op: "lock" })).result.locked, true);
    assert.equal((await ask({ op: "openPresence", host: info.host, sealed: "00" })).error.code, "locked");
    await keysTab.goto(`${keysOrigin}/unlock`);
    await keysTab.click("#unlock");
    await keysTab.waitForFunction(() => document.getElementById("message")?.textContent?.includes("is unlocked"), null, { timeout: 15000 });
    assert.equal((await ask({ op: "status" })).result.locked, false);

    // The ciphertext the dashboard reads, opened by the key origin.
    const list = await signedGet(s, `/v1/users/${info.user}/devices`);
    const state = (await ask({ op: "adoptDeviceList", entries: list.entries })).result;
    assert.equal(state.paired, true);
    // The reads the session makes: the person's own key stands in for it.
    const read = await registry(info, "GET", `/v1/users/${info.user}/presences`, { token: info.reader });
    const presences = read.json?.presences;
    assert.ok(presences, JSON.stringify(read));
    const presence = presences.find((p) => p.device === info.host);
    assert.equal((await ask({ op: "openPresence", host: info.host, sealed: presence.sealed })).result.name, "studio");
    assert.equal((await ask({ op: "openPresence", host: info.host, sealed: presence.sealed })).result.form, "laptop");
    const board = (await registry(info, "GET", `/v1/users/${info.user}/devices/${info.host}/status_board`, { token: info.reader })).json.status_board;
    const opened = (await ask({ op: "openBoard", host: info.host, sealed: board.sealed })).result;
    assert.deepEqual(opened.sessions, ["0f0f0f0f-0f0f-4f0f-8f0f-0f0f0f0f0f0f"]);
    assert.deepEqual(opened.loadHistory.map((l) => l.percent), [25, 50]);

    // A ping, sealed and signed by the key origin; the host answers; the answer opens.
    const sent = await ask({ op: "hostCommand", userId: info.user, to: info.host, command: { type: "ping" } });
    assert.equal(sent.result?.kind, "signed", JSON.stringify(sent));
    const { commandId, request: post } = sent.result.post;
    const posted = await registry(info, "POST", post.target, { body: post.body, headers: post.headers });
    assert.ok(posted.status === 200 || posted.status === 201, JSON.stringify(posted));
    const target = `/v1/users/${info.user}/devices/${info.host}/commands/${commandId}`;
    let answer;
    for (let i = 0; i < 100 && !answer; i++) {
      answer = (await signedGet(s, target)).command.answer;
      if (!answer) await sleep(200);
    }
    assert.ok(answer, "the host answered the ping");
    assert.equal((await ask({ op: "openAnswer", command: commandId, host: info.host, sealed: answer })).result.type, "pong");
    assert.deepEqual(s.errors, []);
    void dash;
  } finally {
    await s.close();
  }
});

test("a wrong code ends the pairing on both sides, and the browser keeps nothing", async () => {
  const s = await scenario();
  try {
    const { info, keysTab, ask } = s;
    const added = await info.ask("add");
    info.machine = added.machine;
    const wrong = added.code === "2222-2222" ? "3333-3333" : "2222-2222";
    await pair(s, wrong);
    assert.equal(await relay(s), "ended");
    await keysTab.waitForFunction(() => document.getElementById("message")?.textContent?.includes("It didn't pair"), null, { timeout: 15000 });
    assert.ok((await keysTab.textContent("#message")).includes("used up"));
    const done = await info.ask("added");
    assert.ok(!done.ok, "the machine refused");
    assert.ok(!done.listed.some((d) => d[1] === "browser"), JSON.stringify(done.listed));
    const status = (await ask({ op: "status" })).result;
    assert.equal(status.paired, false);
  } finally {
    await s.close();
  }
});
