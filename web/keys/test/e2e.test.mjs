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
import { storageRefused } from "../../../crates/gruntas-wasm/ts/protocol.ts";

const here = dirname(fileURLToPath(import.meta.url));
const dist = join(here, "../dist");
const world = join(here, "../../../target/debug/examples/browser_world");
const types = { ".html": "text/html; charset=utf-8", ".js": "text/javascript; charset=utf-8", ".css": "text/css; charset=utf-8", ".woff2": "font/woff2" };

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
  const own = rules.has(path) ? path : [...rules.keys()].find((r) => r !== "/*" && r.endsWith("/*") && path.startsWith(r.slice(0, -1)));
  for (const rule of ["/*", own]) {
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
// the test calls. Bytes cross as hex. Its Settings → Devices says what the
// real one says when the browser may clear the keys (D23, storageRefused).
const dashboard = () => `<!doctype html><meta charset="utf-8"><title>dashboard</title>
<iframe id="f" src="${keysOrigin}/frame.html" allow="publickey-credentials-get"></iframe>
<section id="devices"><h2>Settings → Devices</h2><p id="storage"></p></section>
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
    if (data.kind === "event" && data.event === "storage") document.getElementById("storage").textContent = data.persisted ? "" : ${JSON.stringify(storageRefused(keysOrigin))};
    if (data.kind === "event") return void window.events.push(data.event === "pairing" ? { event: "pairing", step: data.outgoing.step, message: data.outgoing.message && hex(data.outgoing.message) } : data);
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
    const file = path.startsWith("..") ? undefined : [join(dist, path), join(dist, `${path}.html`), join(dist, path, "index.html")].find((f) => existsSync(f) && statSync(f).isFile());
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
  const ask = async (cmd, extra = {}) => (child.stdin.write(JSON.stringify({ cmd, ...extra }) + "\n"), next());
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

/** One browser profile, a dashboard tab with the key frame connected, and a key-origin tab with a virtual authenticator. `init` runs in every page first. */
async function scenario(init) {
  const profile = mkdtempSync(join(tmpdir(), "gruntas-e2e-"));
  const context = await chromium.launchPersistentContext(profile, {
    headless: true,
    executablePath: process.env.CHROME || undefined,
    args: ["--no-proxy-server", "--host-resolver-rules=MAP *.localhost 127.0.0.1"],
  });
  if (init) await context.addInitScript(init);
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
  const { authenticatorId } = await cdp.send("WebAuthn.addVirtualAuthenticator", {
    options: { protocol: "ctap2", ctap2Version: "ctap2_1", transport: "internal", hasResidentKey: true, hasUserVerification: true, isUserVerified: true, automaticPresenceSimulation: true, hasPrf: true },
  });
  /** The passkey ceremonies so far: the virtual authenticator's signature counts, added up. */
  const ceremonies = async () => (await cdp.send("WebAuthn.getCredentials", { authenticatorId })).credentials.reduce((n, c) => n + c.signCount, 0);
  const errors = [];
  keysTab.on("pageerror", (e) => errors.push(String(e)));
  const close = async () => {
    info.quit();
    await context.close();
    rmSync(profile, { recursive: true, force: true });
  };
  return { info, dash, ask, keysTab, errors, close, ceremonies };
}

/**
 * The relay: what the key frame hands the dashboard goes to the registry, and
 * what the registry holds for the browser comes back, until the pairing is
 * done or over. A hello the registry refuses (no pairing open, or the latest
 * one ended) ends it, as the dashboard does; a `check` (D24) is answered
 * `open`, with its machine, once a pairing waits for a browser, and the relay
 * returns "opened".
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
      if (e.step === "check") {
        const r = await registry(info, "GET", `/v1/users/${info.user}/pairing`);
        if (r.status !== 200 || r.json?.state !== "open" || r.json.joiner_message) continue;
        await ask({ op: "pairingMessage", step: "open", machine: r.json.initiator_device.id });
        return "opened";
      } else if (e.step === "hello") {
        if ((await put("join", "joiner_message", e.message)).status !== 200) return ended();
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
    const added = await info.ask("add", { answers: "y" });
    info.machine = added.machine;
    await pair(s, added.code);
    assert.equal(await relay(s), "acknowledged");
    await keysTab.waitForFunction(() => document.getElementById("message")?.textContent?.includes("This browser is paired"), null, { timeout: 15000 });
    const done = await info.ask("added");
    assert.ok(done.ok, done.said);
    assert.ok(done.said.includes("Add the client 'Chrome on Linux' (Linux)? [y/n] yes"), done.said);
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
    assert.deepEqual(opened.sessions, ["0f0f0f0f-0f0f-4f0f-8f0f-0f0f0f0f0f0f", "1e1e1e1e-1e1e-4e1e-8e1e-1e1e1e1e1e1e"]);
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

/**
 * The registry's API as /inbox reaches it: carried to the stand-in, as
 * the Mini App's is (`telegramScenario`). The browser device's
 * device-signed requests without a session are the registry train's
 * (RT03): until then this carriage adds the person's key to a request the
 * page signed, and answers the cross-origin checks the registry will.
 */
async function carryRegistry(context, world) {
  const base = world.api.replace(/\/v1$/, "");
  await context.route("https://api.gruntas.localhost/**", async (route) => {
    const r = route.request();
    const u = new URL(r.url());
    const cors = { "access-control-allow-origin": keysOrigin, "access-control-allow-methods": "GET, POST, PUT", "access-control-allow-headers": "content-type, x-krowk-device, x-krowk-timestamp, x-krowk-signature, x-krowk-signature-version" };
    if (r.method() === "OPTIONS") return route.fulfill({ status: 204, headers: cors });
    const person = r.headers()["x-krowk-signature"] !== undefined ? { authorization: `Bearer ${world.token}`, "x-forwarded-proto": "https" } : {};
    const answer = await new Promise((resolve, reject) => {
      const req = request(new URL(base + u.pathname + u.search), { method: r.method(), headers: { ...r.headers(), ...person, host: "api.gruntas.localhost" } }, (res) => {
        const chunks = [];
        res.on("data", (c) => chunks.push(c));
        res.on("end", () => resolve({ status: res.statusCode, headers: res.headers, body: Buffer.concat(chunks) }));
      });
      req.on("error", reject);
      req.end(r.postDataBuffer() ?? undefined);
    });
    await route.fulfill({ status: answer.status, headers: { ...Object.fromEntries(Object.entries(answer.headers).map(([k, v]) => [k, String(v)])), ...cors }, body: answer.body });
  });
}

/** A keyless call to the stand-in registry, as the new machine (B) makes it. */
function keyless(info, method, path, body) {
  const url = new URL(info.api.replace(/\/v1$/, "") + path);
  return new Promise((resolve, reject) => {
    const req = request(url, { method, headers: { host: "api.gruntas.localhost", "x-forwarded-proto": "https", "content-type": "application/json" } }, (res) => {
      const chunks = [];
      res.on("data", (c) => chunks.push(c));
      res.on("end", () => resolve({ status: res.statusCode, json: JSON.parse(Buffer.concat(chunks).toString() || "null") }));
    });
    req.on("error", reject);
    req.end(body);
  });
}

/** Writes a screenshot and a line of the transcript into $EVIDENCE, when it is set. */
async function evidence(page, name, lines) {
  const dir = process.env.EVIDENCE;
  if (!dir) return;
  const { appendFileSync, mkdirSync } = await import("node:fs");
  mkdirSync(dir, { recursive: true });
  await page.screenshot({ path: join(dir, `${name}.png`) });
  appendFileSync(join(dir, "add-page-e2e.txt"), `== ${name}\n${lines.join("\n")}\n`);
}

test("B06: a browser paired by `devices add` is pinned inside its pairing, and approves an add link on /add: the request names its account, one armed click and the passkey seal the act to the machine, Done, and the fragment is gone", async () => {
  const s = await scenario();
  try {
    const { info, keysTab, ask } = s;
    const added = await info.ask("add", { answers: "y" });
    info.machine = added.machine;
    await pair(s, added.code);
    assert.equal(await relay(s), "acknowledged");
    await keysTab.waitForFunction(() => document.getElementById("message")?.textContent?.includes("This browser is paired"), null, { timeout: 15000 });
    const done = await info.ask("added");
    assert.ok(done.ok, done.said);
    // D9: the machine pinned the approval key this pairing carried, signed, apart from step-up pins.
    const pins = done.config.approverPins ?? [];
    assert.equal(pins.length, 1, JSON.stringify(done.config));
    assert.equal(pins[0].machine, info.host);
    assert.match(pins[0].fingerprint, /^[0-9a-f]{32}$/);
    assert.equal(done.config.approvalPins, undefined, "no step-up pin from a pairing");
    // R-ONB2-13: the browser kept the account the pairing named.
    const person = JSON.parse(await keysTab.evaluate(() => localStorage.getItem("gruntas-browser-person")));
    assert.ok(typeof person.account === "string" && person.account.includes("@"), JSON.stringify(person));

    // B opens its keyless request by a route it drew; the link carries the route, the code and the key hash.
    const symbols = "0123456789abcdefghjkmnpqrstvwxyz";
    const draw = (n, from = symbols) => Array.from(crypto.getRandomValues(new Uint8Array(n)), (b) => from[b % from.length]).join("");
    const route = draw(13);
    const code = draw(8, "23456789abcdefghjkmnpqrstvwxyz");
    const keyHash = draw(16);
    const opened = await keyless(info, "POST", "/v1/pairing_links", JSON.stringify({ pairing_link: { route, name: "studio-mac", os: "macOS", sign_in: "ABCD-1234" } }));
    assert.equal(opened.status, 201, JSON.stringify(opened.json));

    // The page's calls go to the registry's API, as the stand-in serves it on the browser's key; every one captured.
    const sent = [];
    await keysTab.context().route("https://api.gruntas.localhost/**", async (r) => {
      const req = r.request();
      const url = new URL(req.url());
      const cors = { "access-control-allow-origin": keysOrigin };
      if (req.method() === "OPTIONS") return r.fulfill({ status: 204, headers: { ...cors, "access-control-allow-methods": "GET, POST, PUT", "access-control-allow-headers": req.headers()["access-control-request-headers"] ?? "*", "access-control-max-age": "600" } });
      const headers = Object.fromEntries(Object.entries(req.headers()).filter(([k]) => k.startsWith("x-krowk-")));
      sent.push({ method: req.method(), url: req.url(), headers, body: req.postData() ?? "" });
      const answer = await registry(info, req.method(), url.pathname + url.search, { body: req.postData() ?? undefined, headers });
      sent.at(-1).status = answer.status;
      await r.fulfill({ status: answer.status, contentType: "application/json", headers: cors, body: JSON.stringify(answer.json) });
    });
    const pageUrls = [];
    keysTab.on("request", (r) => pageUrls.push(r.url()));
    const ceremonies = await s.ceremonies();
    await keysTab.goto(`${keysOrigin}/add#${route}-${code}-${keyHash}`);
    await keysTab.waitForFunction(() => document.getElementById("detail")?.hidden === false, null, { timeout: 15000 });
    const title = await keysTab.textContent("#title");
    const detail = await keysTab.textContent("#detail");
    assert.equal(title, `Add a machine to ${person.account}?`);
    assert.match(detail, /^studio-mac · macOS · asked \d+ seconds ago$/);
    assert.equal(await keysTab.textContent("#add"), "Add studio-mac");
    assert.equal(await keysTab.isDisabled("#add"), true, "inert as it shows");
    await evidence(keysTab, "add-request", [`title: ${title}`, `detail: ${detail}`, `message: ${await keysTab.textContent("#message")}`, `add: ${await keysTab.textContent("#add")} (disabled: true)`]);
    await keysTab.waitForFunction(() => document.getElementById("add")?.disabled === false, null, { timeout: 5000 });
    await keysTab.click("#add");
    await keysTab.waitForFunction(() => /^Done\./.test(document.getElementById("message")?.textContent ?? ""), null, { timeout: 20000 });
    assert.equal(await keysTab.textContent("#message"), "Done. studio-mac is joining.");
    assert.equal(new URL(keysTab.url()).hash, "", "the fragment is gone from the address bar");
    assert.ok((await s.ceremonies()) > ceremonies, "the passkey was asked");

    // Network capture: the route in paths only; the code, the key hash and the act nowhere in the clear.
    const posts = sent.filter((x) => x.method === "POST").map((x) => new URL(x.url).pathname);
    assert.deepEqual(posts, [`/v1/pairing_links/${route}/claim`, `/v1/users/${info.user}/devices/${info.host}/commands`]);
    for (const x of [...sent, ...pageUrls.map((url) => ({ url, headers: {}, body: "" }))]) {
      const all = [x.url, JSON.stringify(x.headers), x.body].join("\n");
      for (const secret of [code, code.toUpperCase(), keyHash, "studio-mac\",\"os", "addMachine"]) assert.ok(!all.includes(secret), `${secret} in ${x.url}`);
    }
    const order = JSON.parse(sent.find((x) => x.url.endsWith("/commands")).body);
    assert.deepEqual(Object.keys(order.command).sort(), ["id", "sealed"]);
    // The registry took the claim and the order. (The dashboard's frame can't
    // read the link: only /add's gate signs it.)
    assert.deepEqual(sent.filter((x) => x.method === "POST").map((x) => x.status), [200, 201]);
    // D9: the first add published this browser's approval key, the one its pairing pinned, before the claim;
    // D11: once the add went through, its restore blob sealed again at the list the add took.
    for (let i = 0; i < 50 && !sent.some((x) => x.method === "PUT" && x.url.includes("/v1/browser_blobs/") && x.status); i++) await sleep(100);
    const writes = sent.filter((x) => x.method !== "GET").map((x) => `${x.method} ${new URL(x.url).pathname} ${x.status}`);
    assert.deepEqual(writes.slice(0, 3), [`PUT /v1/users/${info.user}/records/approvalKeys 200`, `POST /v1/pairing_links/${route}/claim 200`, `POST /v1/users/${info.user}/devices/${info.host}/commands 201`]);
    assert.match(writes[3] ?? "", /^PUT \/v1\/browser_blobs\/[A-Za-z0-9_-]{22,} 200$/);
    assert.equal(writes.length, 4);
    const browser = done.listed.find(([, kind]) => kind === "browser")?.[0];
    const published = await info.ask("pin", { name: browser });
    assert.equal(published.fingerprint, pins[0].fingerprint, "the key published is the key pinned at pairing");
    assert.equal((await ask({ op: "signRequest", method: "GET", target: `/v1/pairing_links/${route}` })).ok, false);
    await evidence(keysTab, "add-done", [`message: ${await keysTab.textContent("#message")}`, `url: ${keysTab.url()}`, `requests: ${JSON.stringify(sent.map((x) => `${x.method} ${new URL(x.url).pathname}`))}`, `code or key hash in any request: false`, `approverPins: ${JSON.stringify(pins.map((p) => ({ machine: p.machine, device: p.device, fingerprint: p.fingerprint })))}`]);
    assert.deepEqual(s.errors, []);
  } finally {
    await s.close();
  }
});

/** The page's calls to the registry's API, answered by the stand-in on the person's key (keyless when unsigned), every one captured. */
async function proxyApi(context, info) {
  const sent = [];
  await context.route("https://api.gruntas.localhost/**", async (r) => {
    const req = r.request();
    const url = new URL(req.url());
    const cors = { "access-control-allow-origin": keysOrigin };
    if (req.method() === "OPTIONS") return r.fulfill({ status: 204, headers: { ...cors, "access-control-allow-methods": "GET, POST, PUT", "access-control-allow-headers": req.headers()["access-control-request-headers"] ?? "*", "access-control-max-age": "600" } });
    const headers = Object.fromEntries(Object.entries(req.headers()).filter(([k]) => k.startsWith("x-krowk-")));
    sent.push({ method: req.method(), url: req.url(), headers, body: req.postData() ?? "" });
    const path = url.pathname + url.search;
    const answer = headers["x-krowk-device"] ? await registry(info, req.method(), path, { body: req.postData() ?? undefined, headers }) : await keyless(info, req.method(), path, req.postData() ?? undefined);
    sent.at(-1).status = answer.status;
    await r.fulfill({ status: answer.status, contentType: "application/json", headers: cors, body: JSON.stringify(answer.json) });
  });
  return sent;
}

test("B09: pairing publishes the restore blob; a browser with the synced passkey and no keys restores in one prompt, shows the request, and the armed click approves it with no second prompt", async () => {
  const s = await scenario();
  try {
    const { info, keysTab, dash } = s;
    const sent = await proxyApi(keysTab.context(), info);
    const added = await info.ask("add", { answers: "y" });
    info.machine = added.machine;
    await pair(s, added.code);
    assert.equal(await relay(s), "acknowledged");
    assert.ok((await info.ask("added")).ok);
    // D11: once the machine lists it, the pairing page's one request keeps the blob, signed as this browser.
    await keysTab.waitForFunction(() => document.getElementById("message")?.textContent === "This browser is paired. You can close this tab.", null, { timeout: 30000 });
    const puts = sent.filter((x) => x.method === "PUT" && new URL(x.url).pathname.startsWith("/v1/browser_blobs/"));
    assert.equal(puts.at(-1)?.status, 200, JSON.stringify(puts.map((x) => x.status)));
    assert.ok(puts.every((x) => x.headers["x-krowk-device"] && x.headers["x-krowk-signature"]), "signed as this browser");
    const credential = new URL(puts.at(-1).url).pathname.split("/").at(-1);
    const me = puts.at(-1).headers["x-krowk-device"];
    const kept = await keyless(info, "GET", `/v1/browser_blobs/${credential}`);
    assert.match(kept.json.browser_blob.sealed, /^01[0-9a-f]+$/, "sealed, its format byte first");
    const person = JSON.parse(await keysTab.evaluate(() => localStorage.getItem("gruntas-browser-person")));
    for (const word of [info.user, person.account]) assert.ok(!kept.json.browser_blob.sealed.includes(Buffer.from(word).toString("hex")), `nothing in the clear: ${word}`);
    assert.equal(person.restore, true, "it keeps a blob, which each add seals again");
    await evidence(keysTab, "restore-1-paired", [`message: ${await keysTab.textContent("#message")}`, `blob PUTs: ${JSON.stringify(puts.map((x) => `${x.method} ${new URL(x.url).pathname} ${x.status}`))}`, `kept: ${kept.json.browser_blob.sealed.length / 2} sealed bytes under ${credential}`]);

    // A machine removed since the pairing (the review's rotation case): the user key moves to generation 2, past the blob's.
    assert.equal((await info.ask("rotate")).generation, 2);

    // A fresh browser: the key origin's storage gone and its worker with it; the passkey, synced, stays.
    await dash.close();
    await keysTab.goto("about:blank");
    await sleep(1500);
    const cdp = await keysTab.context().newCDPSession(keysTab);
    await cdp.send("Storage.clearDataForOrigin", { origin: keysOrigin, storageTypes: "all" });
    sent.length = 0;

    const symbols = "0123456789abcdefghjkmnpqrstvwxyz";
    const draw = (n, from = symbols) => Array.from(crypto.getRandomValues(new Uint8Array(n)), (b) => from[b % from.length]).join("");
    const route = draw(13);
    const code = draw(8, "23456789abcdefghjkmnpqrstvwxyz");
    const keyHash = draw(16);
    assert.equal((await keyless(info, "POST", "/v1/pairing_links", JSON.stringify({ pairing_link: { route, name: "studio-mac", os: "macOS", sign_in: "ABCD-1234" } }))).status, 201);
    await keysTab.goto(`${keysOrigin}/add#${route}-${code}-${keyHash}`);
    await keysTab.waitForFunction(() => document.getElementById("restore")?.hidden === false, null, { timeout: 15000 });
    await evidence(keysTab, "restore-2-unpaired", [`title: ${await keysTab.textContent("#title")}`, `message: ${await keysTab.textContent("#message")}`]);
    const before = await s.ceremonies();
    await keysTab.click("#restore");
    await keysTab.waitForFunction(() => document.getElementById("detail")?.hidden === false, null, { timeout: 20000 });
    const title = await keysTab.textContent("#title");
    assert.match(title, /^Add a machine to .+@.+\?$/, "the account the blob kept");
    assert.match(await keysTab.textContent("#detail"), /^studio-mac · macOS · asked \d+ seconds ago$/);
    assert.equal((await s.ceremonies()) - before, 1, "one passkey prompt restored it");
    const reads = sent.map((x) => `${x.method} ${new URL(x.url).pathname}`);
    assert.deepEqual(reads, [`GET /v1/browser_blobs/${credential}`, `GET /v1/users/${info.user}/devices`, `GET /v1/users/${info.user}/devices/${me}/key`, `GET /v1/pairing_links/${route}`], "prompt, restore, fetch the request");
    assert.deepEqual(sent[0].headers, {}, "the blob is read keyless");
    await evidence(keysTab, "restore-3-request", [`title: ${title}`, `detail: ${await keysTab.textContent("#detail")}`, `passkey prompts so far: 1`, `requests: ${JSON.stringify(reads)}`]);
    await keysTab.waitForFunction(() => document.getElementById("add")?.disabled === false, null, { timeout: 5000 });
    await keysTab.click("#add");
    await keysTab.waitForFunction(() => /^Done\./.test(document.getElementById("message")?.textContent ?? ""), null, { timeout: 20000 });
    assert.equal((await s.ceremonies()) - before, 1, "and the armed click asked for no second one");
    const writes = sent.filter((x) => x.method !== "GET").map((x) => `${x.method} ${new URL(x.url).pathname} ${x.status}`);
    // The add went through, and then the blob was sealed again over the list it took (generation 2), as the restored browser.
    for (let i = 0; i < 50 && !sent.some((x) => x.method === "PUT" && x.url.includes("/v1/browser_blobs/") && x.status); i++) await sleep(100);
    const resealed = sent.filter((x) => x.method === "PUT" && x.url.includes("/v1/browser_blobs/"));
    assert.deepEqual(writes.slice(0, 3), [`PUT /v1/users/${info.user}/records/approvalKeys 200`, `POST /v1/pairing_links/${route}/claim 200`, `POST /v1/users/${info.user}/devices/${info.host}/commands 201`]);
    assert.equal(resealed.length, 1, JSON.stringify(writes));
    assert.equal(resealed[0].status, 200);
    assert.equal(resealed[0].headers["x-krowk-device"], me, "signed as the restored browser");
    const now = await keyless(info, "GET", `/v1/browser_blobs/${credential}`);
    assert.notEqual(now.json.browser_blob.sealed, kept.json.browser_blob.sealed, "sealed again, at the list's head now");
    await evidence(keysTab, "restore-4-done", [`message: ${await keysTab.textContent("#message")}`, `passkey prompts from Restore to Done: ${(await s.ceremonies()) - before}`, `writes: ${JSON.stringify(sent.filter((x) => x.method !== "GET").map((x) => `${x.method} ${new URL(x.url).pathname} ${x.status}`))}`, `user key generation at restore: 2 (rotated after the pairing)`]);
    assert.deepEqual(s.errors, []);
  } finally {
    await s.close();
  }
});

/** D25: the key origin's storage gone, and its worker with it (no key-origin page open); the passkey, synced, stays. */
async function freshBrowser(s) {
  await s.dash.close();
  await s.keysTab.goto("about:blank");
  await sleep(1500);
  const cdp = await s.keysTab.context().newCDPSession(s.keysTab);
  await cdp.send("Storage.clearDataForOrigin", { origin: keysOrigin, storageTypes: "all" });
}

/** D25: a dashboard tab with the key frame connected again: its page, and the frame's `ready`. */
async function dashboardAgain(context) {
  const dash = await context.newPage();
  await dash.goto(`${appOrigin}/`);
  await dash.waitForFunction(() => document.getElementById("f")?.contentWindow);
  await sleep(500);
  return { dash, ready: await dash.evaluate(() => window.connect()) };
}

test("D25: a fresh browser's dashboard hears its name; /restore restores it from the synced passkey in one prompt, and the frame hears it paired", async () => {
  const s = await scenario();
  try {
    const { info, keysTab } = s;
    const sent = await proxyApi(keysTab.context(), info);
    const added = await info.ask("add", { answers: "y" });
    info.machine = added.machine;
    await pair(s, added.code);
    assert.equal(await relay(s), "acknowledged");
    assert.ok((await info.ask("added")).ok);
    await keysTab.waitForFunction(() => document.getElementById("message")?.textContent === "This browser is paired. You can close this tab.", null, { timeout: 30000 });
    const credential = new URL(sent.filter((x) => x.method === "PUT" && x.url.includes("/v1/browser_blobs/")).at(-1).url).pathname.split("/").at(-1);

    await freshBrowser(s);
    sent.length = 0;
    // The dashboard's device bar: "This is Chrome on Linux — not paired yet".
    const { dash, ready } = await dashboardAgain(keysTab.context());
    assert.equal(ready.name, "Chrome on Linux", "named as the pairing page names it");
    assert.deepEqual([ready.status.paired, ready.status.locked], [false, true]);

    await keysTab.goto(`${keysOrigin}/restore#user=${info.user}&machine=${info.machine}`);
    await keysTab.waitForFunction(() => document.getElementById("restore")?.hidden === false && document.getElementById("restore")?.disabled === false, null, { timeout: 15000 });
    assert.equal(await keysTab.textContent("#restore"), "Use your passkey");
    await evidence(keysTab, "restore-page-1-offered", [`message: ${await keysTab.textContent("#message")}`, `frame ready: ${JSON.stringify({ name: ready.name, paired: ready.status.paired })}`]);
    const before = await s.ceremonies();
    await keysTab.click("#restore");
    await keysTab.waitForFunction(() => /^This browser is paired and unlocked for .+@.+\. You can close this tab\.$/.test(document.getElementById("message")?.textContent ?? ""), null, { timeout: 20000 });
    assert.equal((await s.ceremonies()) - before, 1, "one passkey prompt");
    assert.equal(await keysTab.isVisible("#restore"), false);
    assert.deepEqual(sent.map((x) => `${x.method} ${new URL(x.url).pathname}`), [`GET /v1/browser_blobs/${credential}`, `GET /v1/users/${info.user}/devices`, `GET /v1/users/${info.user}/devices/${sent[2]?.headers["x-krowk-device"]}/key`]);
    assert.deepEqual(sent[0].headers, {}, "the blob is read keyless");
    // Every key frame hears it: the dashboard's frame is told `unlocked`, paired.
    await dash.waitForFunction(() => window.events.some((e) => e.event === "unlocked" && e.status.paired), null, { timeout: 10000 });
    const status = (await dash.evaluate(() => window.ask({ op: "status" }))).result;
    assert.deepEqual([status.paired, status.locked], [true, false]);
    const person = JSON.parse(await keysTab.evaluate(() => localStorage.getItem("gruntas-browser-person")));
    assert.deepEqual([person.userId, person.approval, person.restore], [info.user, true, true]);
    await evidence(keysTab, "restore-page-2-restored", [`message: ${await keysTab.textContent("#message")}`, `passkey prompts: ${(await s.ceremonies()) - before}`, `requests: ${JSON.stringify(sent.map((x) => `${x.method} ${new URL(x.url).pathname}`))}`]);
    assert.deepEqual(s.errors, []);
  } finally {
    await s.close();
  }
});

test("D25: /restore with a passkey that has no blob (lock mode) says so in one line and links Pair this browser", async () => {
  const s = await scenario();
  try {
    const { info, keysTab } = s;
    const sent = await proxyApi(keysTab.context(), info);
    assert.equal((await info.ask("lock")).locked, true);
    const added = await info.ask("add", { answers: "y" });
    info.machine = added.machine;
    await pair(s, added.code);
    assert.equal(await relay(s), "acknowledged");
    assert.ok((await info.ask("added")).ok);
    await keysTab.waitForFunction(() => /Lock mode is on/.test(document.getElementById("message")?.textContent ?? ""), null, { timeout: 30000 });

    await freshBrowser(s);
    sent.length = 0;
    await keysTab.goto(`${keysOrigin}/restore#user=${info.user}&machine=${info.machine}`);
    await keysTab.waitForFunction(() => document.getElementById("restore")?.disabled === false, null, { timeout: 15000 });
    await keysTab.click("#restore");
    await keysTab.waitForFunction(() => document.getElementById("pair")?.hidden === false, null, { timeout: 20000 });
    assert.equal(await keysTab.textContent("#message"), "Your passkey has no browser to restore: lock mode keeps none, and a browser paired before restore existed kept none.");
    assert.equal(await keysTab.textContent("#pair"), "Pair this browser");
    assert.equal(await keysTab.getAttribute("#pair", "href"), `/pair#user=${info.user}&machine=${info.machine}`);
    assert.equal(await keysTab.isVisible("#restore"), false);
    assert.deepEqual(sent.map((x) => `${x.method} ${new URL(x.url).pathname} ${x.status}`), [`GET /v1/browser_blobs/${sent[0]?.url.split("/").at(-1)} 404`], "the one keyless read, and nothing else");
    await evidence(keysTab, "restore-page-3-no-blob", [`message: ${await keysTab.textContent("#message")}`, `link: ${await keysTab.getAttribute("#pair", "href")}`]);
    // The link opens the pairing page, which asks for the code.
    await keysTab.click("#pair");
    await keysTab.waitForURL(`${keysOrigin}/pair#user=${info.user}&machine=${info.machine}`);
    await keysTab.waitForFunction(() => document.getElementById("code") !== null);
    assert.deepEqual(s.errors, []);
  } finally {
    await s.close();
  }
});

test("B09 (review): under lock mode at the machine, a real devices add pairs the browser with no restore blob, and /pair says so", async () => {
  const s = await scenario();
  try {
    const { info, keysTab } = s;
    const sent = await proxyApi(keysTab.context(), info);
    assert.equal((await info.ask("lock")).locked, true);
    const added = await info.ask("add", { answers: "y" });
    info.machine = added.machine;
    await pair(s, added.code);
    assert.equal(await relay(s), "acknowledged");
    assert.ok((await info.ask("added")).ok);
    const said = "This browser is paired. Lock mode is on, so your passkey won't restore it on a new computer. You can close this tab.";
    await keysTab.waitForFunction((t) => document.getElementById("message")?.textContent === t, said, { timeout: 30000 });
    await sleep(1500);
    assert.deepEqual(sent.filter((x) => x.url.includes("/v1/browser_blobs/")), [], "no blob sealed, so none sent");
    const person = JSON.parse(await keysTab.evaluate(() => localStorage.getItem("gruntas-browser-person")));
    assert.equal(person.restore, false, "and no add seals one later");
    await evidence(keysTab, "lock-mode-paired", [`message: ${await keysTab.textContent("#message")}`, `blob requests: 0`, `Person.restore: ${person.restore}`]);
    assert.deepEqual(s.errors, []);
  } finally {
    await s.close();
  }
});

test("B08: a first-ever machine's plain `gruntas setup` signs in through its link in a fresh browser, which pairs as the person's first approver, pinned, with its passkey", async () => {
  const s = await scenario();
  try {
    const { info, keysTab } = s;
    const started = await info.ask("first");
    assert.ok(started.link, started.said);
    const fragment = started.link.split("#")[1];
    const [, code, keyHash] = fragment.split("-");
    // The person, signed in by the fake identity provider: a session that speaks for no device, with no machine yet.
    const session = "krowk_sk_e2efirst#browser";
    const context = keysTab.context();
    const sent = [];
    // The stand-in registry on both of its origins: the session calls on the app origin, where the dashboard's cookie is; the signed ones on the API.
    const standIn = async (r) => {
      const req = r.request();
      const url = new URL(req.url());
      const cors = { "access-control-allow-origin": keysOrigin, "access-control-allow-credentials": "true" };
      if (req.method() === "OPTIONS") return r.fulfill({ status: 204, headers: { ...cors, "access-control-allow-methods": "GET, POST, PUT, DELETE", "access-control-allow-headers": req.headers()["access-control-request-headers"] ?? "*", "access-control-max-age": "600" } });
      const headers = req.headers();
      const signed = Object.fromEntries(Object.entries(headers).filter(([k]) => k.startsWith("x-krowk-")));
      sent.push({ method: req.method(), url: req.url(), header: headers["x-gruntas-add"], signed, body: req.postData() ?? "" });
      const answer = await registry(info, req.method(), url.pathname + url.search, { body: req.postData() ?? undefined, headers: signed, token: session });
      sent.at(-1).status = answer.status;
      await r.fulfill({ status: answer.status, contentType: "application/json", headers: cors, body: JSON.stringify(answer.json) });
    };
    await context.route("https://api.gruntas.localhost/**", standIn);
    await context.route(`${appOrigin}/v1/**`, standIn);
    // The registry's fixed sign-in for /add signs the person in and comes back to /add; the new machine's sign-in page approves it.
    const visited = [];
    await context.route(`${appOrigin}/sign_in/add`, (r) => (visited.push(r.request().url()), r.fulfill({ status: 200, contentType: "text/html", body: `<meta http-equiv="refresh" content="0;url=${keysOrigin}/add">` })));
    await context.route(`${appOrigin}/cli/**`, async (r) => {
      const signIn = new URL(r.request().url()).pathname.split("/").pop();
      visited.push(r.request().url());
      const approved = await registry(info, "POST", `/_approve/cli/authorizations/${signIn}/approval`, { token: session });
      await r.fulfill({ status: 200, contentType: "text/html", body: approved.status === 200 ? "Done. Go back to your terminal." : "No." });
    });
    const ceremonies = await s.ceremonies();
    await keysTab.goto(`${keysOrigin}/add#${fragment}`);
    await keysTab.waitForSelector("#first:not([hidden])", { timeout: 15000 });
    await keysTab.click("#first");
    // Back from the sign-in: the machine shown, nothing claimed before the armed click.
    await keysTab.waitForFunction(() => document.getElementById("title")?.textContent === "Add your first machine?", null, { timeout: 15000 });
    assert.equal(new URL(keysTab.url()).hash, "", "the fragment never left in an address");
    assert.deepEqual(visited, [`${appOrigin}/sign_in/add`]);
    assert.match(await keysTab.textContent("#detail"), /^studio-first · Linux · asked \d+ seconds ago$/);
    assert.equal(await keysTab.isDisabled("#add"), true, "inert as it shows");
    assert.ok(!sent.some((x) => x.method === "POST"), "no claim yet");
    await evidence(keysTab, "first-consent", [`title: ${await keysTab.textContent("#title")}`, `detail: ${await keysTab.textContent("#detail")}`, `message: ${await keysTab.textContent("#message")}`]);
    await keysTab.waitForFunction(() => document.getElementById("add")?.disabled === false, null, { timeout: 5000 });
    await keysTab.click("#add");
    await keysTab.waitForSelector("#passkey:not([hidden])");
    await keysTab.click("#passkey");
    // Claimed, saying this browser will pair; the machine's own sign-in offered in a new tab.
    await keysTab.waitForSelector("#signin:not([hidden])", { timeout: 15000 });
    const [signInTab] = await Promise.all([context.waitForEvent("page"), keysTab.click("#signin")]);
    await signInTab.waitForLoadState();
    assert.match(await signInTab.textContent("body"), /Done\. Go back to your terminal\./);
    await keysTab.waitForFunction(() => /^Done\./.test(document.getElementById("message")?.textContent ?? ""), null, { timeout: 60000 }).catch(async (e) => {
      const said = (await info.ask("first-done")).said;
      throw new Error(`${e.message}\npage: ${await keysTab.textContent("#message")}\nrequests: ${sent.map((x) => `${x.method} ${new URL(x.url).pathname} ${x.status}`).join(", ")}\nsetup: ${said}\nerrors: ${s.errors}`);
    });
    assert.equal(await keysTab.textContent("#message"), "Done. studio-first is signed in, and this browser approves your new machines.");
    assert.ok((await s.ceremonies()) > ceremonies, "the passkey was made");
    const done = await info.ask("first-done");
    assert.ok(done.ok, done.said);
    assert.match(done.said, /Signed in as /);
    assert.match(done.said, /can approve your new machines\./);
    assert.deepEqual(done.listed.map(([, kind]) => kind).sort(), ["browser", "device"], JSON.stringify(done.listed));
    // D9: the first browser pinned automatically, with its pairing as witness.
    const pins = done.config.approverPins ?? [];
    assert.equal(pins.length, 1, JSON.stringify(done.config));
    assert.match(pins[0].fingerprint, /^[0-9a-f]{32}$/);
    // D11 (B09): once paired, the blob its pairing sealed is kept, as /pair keeps it: signed as this browser, not on the session.
    const blobs = sent.filter((x) => new URL(x.url).pathname.startsWith("/v1/browser_blobs/"));
    assert.deepEqual(blobs.map((x) => `${x.method} ${x.status}`).slice(-1), ["PUT 200"], JSON.stringify(blobs.map((x) => `${x.method} ${x.status}`)));
    assert.ok(blobs.every((x) => x.header === undefined && x.signed["x-krowk-device"] && x.signed["x-krowk-signature"]), "the blob's PUT is the browser's, with no session header");
    // The network: the session alone with its header; the claim said it pairs; neither the code nor the key hash anywhere.
    assert.ok(sent.filter((x) => !blobs.includes(x)).every((x) => x.header === "1"), JSON.stringify(sent.map((x) => x.url)));
    // The session calls on the app origin, where the session's cookie is (the page's CSP lets them through); the blob's signed PUT on the API.
    assert.ok(sent.filter((x) => !blobs.includes(x)).every((x) => new URL(x.url).origin === appOrigin), JSON.stringify(sent.map((x) => x.url)));
    assert.ok(blobs.every((x) => new URL(x.url).origin === "https://api.gruntas.localhost"), JSON.stringify(blobs.map((x) => x.url)));
    const claim = sent.find((x) => x.url.endsWith("/claim"));
    assert.deepEqual(JSON.parse(claim.body), { claim: { approver: true } });
    for (const x of sent) for (const secret of [code, code.toUpperCase(), keyHash]) assert.ok(!`${x.url}\n${x.body}`.includes(secret), `${secret} in ${x.url}`);
    const person = JSON.parse(await keysTab.evaluate(() => localStorage.getItem("gruntas-browser-person")));
    assert.equal(person.approval, true);
    assert.equal(person.restore, true, "it keeps a restore blob, which each add seals again");
    await evidence(keysTab, "first-done", [`message: ${await keysTab.textContent("#message")}`, `setup said: ${done.said.split("\n").filter((l) => /Signed in|approve/.test(l)).join(" | ")}`, `listed: ${JSON.stringify(done.listed)}`, `approverPins: ${JSON.stringify(pins.map((p) => ({ machine: p.machine, device: p.device, fingerprint: p.fingerprint })))}`, `requests: ${JSON.stringify(sent.map((x) => `${x.method} ${new URL(x.url).pathname} ${x.status}`))}`]);
    assert.deepEqual(s.errors, []);
  } finally {
    await s.close();
  }
});

test("the desktop inbox, /inbox: unpaired it points at pairing; the passkey unlocks it; a ring's link opens its item; a decision is answered; a plan is approved in a second ceremony, which the machine checks", async () => {
  const s = await scenario();
  try {
    const { info, keysTab, ask } = s;
    await carryRegistry(keysTab.context(), info);
    const OPEN = "5b1c7f9e-2a4d-4e6f-8a1b-3c5d7e9f1a2b";
    const SECOND = "8e4fa2b3-5d7a-4b92-9d4e-6f8a0b2c4d5e";
    const said = (text, timeout = 30000) =>
      keysTab.waitForFunction((t) => document.body.textContent.includes(t), text, { timeout }).catch(async (e) => {
        throw new Error(`${e.message}\nwaiting for: ${text}\nthe page says: ${await keysTab.textContent("body").catch(() => "(closed)")}`);
      });

    // Not paired: it says so, and links the pairing page.
    await keysTab.goto(`${keysOrigin}/inbox`);
    await said("Pair this browser to see what your machines are doing.");
    assert.equal(await keysTab.isVisible("a#pair[href='/pair']"), true);

    // Paired with `gruntas devices add`, then locked: /inbox, opened from a ring's url button, asks for the passkey.
    const added = await info.ask("add", { answers: "y" });
    info.machine = added.machine;
    await pair(s, added.code);
    assert.equal(await relay(s), "acknowledged");
    await keysTab.waitForFunction(() => document.getElementById("message")?.textContent?.includes("This browser is paired"), null, { timeout: 15000 });
    assert.ok((await info.ask("added")).ok);
    assert.equal((await ask({ op: "lock" })).result.locked, true);
    const response = await keysTab.goto(`${keysOrigin}/inbox?m=${info.host}&r=00112233445566778899aabbccddeeff`);
    const csp = response.headers()["content-security-policy"];
    assert.match(csp, /connect-src https:\/\/api\.gruntas\.localhost;/);
    assert.match(csp, /frame-ancestors 'none'/);
    assert.match(csp, /require-trusted-types-for 'script'/);
    await keysTab.waitForSelector("#unlock", { state: "visible" });
    let before = await s.ceremonies();
    await keysTab.click("#unlock");

    // Unlocked: the ring's decision first, the three tabs, and no Telegram anywhere on the page.
    await keysTab.waitForSelector(`#panel article[data-decision="${OPEN}"]`, { timeout: 60000 });
    assert.equal(await s.ceremonies(), before + 1, "one passkey ceremony unlocked it");
    assert.equal((await ask({ op: "status" })).result.locked, false, "the browser's keys, unlocked for every tab");
    assert.equal(await keysTab.getAttribute("#panel article >> nth=0", "data-decision"), OPEN, "the ring's decision is first");
    assert.notEqual(await keysTab.getAttribute(`#panel article[data-decision="${OPEN}"]`, "data-ringed"), null);
    assert.deepEqual(await keysTab.locator("nav .tab").allTextContents(), ["Needs you · 7", "Sessions", "Gruntas"]);
    assert.equal(await keysTab.evaluate(() => typeof window.Telegram + typeof window.TelegramWebviewProxy), "undefinedundefined");
    assert.ok(!(await keysTab.evaluate(() => [...document.scripts].map((x) => x.src).join(" "))).includes("tg"), "only /inbox.js");
    assert.equal(await keysTab.locator("#panel img, #panel b, #panel i, #panel script").count(), 0, "markup only ever as text");
    assert.match(await keysTab.locator(`#panel article[data-kind="permission"] >> nth=0`).innerText(), /Allow with your passkey/);

    // A decision answered, on the page's own button once armed: no popup.
    await keysTab.waitForFunction(() => [...document.querySelectorAll("#panel button")].every((b) => !b.disabled), null, { timeout: 5000 });
    await keysTab.locator(`#panel article[data-decision="${SECOND}"]`).getByRole("button", { name: "b: new_checkout" }).click();
    await said("Answered: new_checkout. The run carries on.");
    const heard = (await info.ask("heard")).heard.find((c) => c.type === "decide" && c.decision === SECOND);
    assert.deepEqual(heard.choice, { option: "b" });
    assert.equal(heard.origin.kind, "person");
    assert.equal(heard.origin.via ?? null, null, "a desktop's command says no via");

    // The Gruntas tab: this browser's approval key, published after a ceremony of its own into the
    // person's approvalKeys record, which a machine lists and pins as `gruntas remote full` does.
    await info.ask("remote", { level: "full" });
    await keysTab.click('nav .tab[data-tab="gruntas"]');
    await keysTab.waitForSelector("#fingerprint-show", { state: "visible", timeout: 30000 });
    await keysTab.waitForFunction(() => !document.getElementById("fingerprint-show")?.disabled);
    before = await s.ceremonies();
    await keysTab.click("#fingerprint-show");
    await keysTab.waitForFunction(() => /^Approval key \S+$/.test(document.getElementById("fingerprint")?.textContent ?? ""), null, { timeout: 30000 });
    assert.equal(await s.ceremonies(), before + 1);
    const fingerprint = (await keysTab.textContent("#fingerprint")).replace("Approval key ", "");
    assert.deepEqual(await info.ask("pin", { name: "Chrome on Linux" }), { pins: 1, fingerprint });

    // A plan, approved with a second passkey ceremony under the approval salt; the machine checks it under the key it pinned.
    await keysTab.fill("#tell", "Rerun the storefront's tests");
    await keysTab.click("#send");
    await said("I can do that: one message to the storefront session. Review the plan.");
    await keysTab.click("#review-p1");
    await keysTab.waitForSelector("#approve");
    assert.equal(await keysTab.textContent("#approve"), "Approve with your passkey");
    await keysTab.waitForFunction(() => !document.getElementById("approve")?.disabled);
    before = await s.ceremonies();
    await keysTab.click("#approve");
    await said("Approved: studio carries out plan p1, each step once.");
    assert.equal(await s.ceremonies(), before + 1, "the approval took a ceremony of its own");
    await until(info, (a) => a.carried.includes("p1"));
    assert.deepEqual(s.errors, []);
  } finally {
    await s.close();
  }
});

test("a wrong code ends the pairing on both sides, and the browser keeps nothing", async () => {
  const s = await scenario();
  try {
    const { info, keysTab, ask } = s;
    const added = await info.ask("add", { answers: "y" });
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

test("D23, D24: with no pairing, or an ended one, the page says no code is waiting and asks for the next pairing's code with no reload; paired, the browser is asked to keep its storage, and a refusal is said on Settings → Devices", async () => {
  // The browser refuses to keep the storage, in every page and frame, and counts the asks.
  const s = await scenario(() => {
    StorageManager.prototype.persist = async function () {
      window.__persist = (window.__persist ?? 0) + 1;
      return false;
    };
    StorageManager.prototype.persisted = async () => false;
  });
  try {
    const { info, keysTab, dash } = s;
    const said = (text) => keysTab.waitForFunction((t) => document.getElementById("message")?.textContent?.includes(t), text, { timeout: 30000 });
    const noCode = "No code is waiting. On one of your machines, run: gruntas devices add";
    const prompt = async () => {
      assert.equal(await relay(s), "opened");
      await said("A code is waiting");
      assert.equal(await keysTab.isVisible("#code"), true);
    };
    const type = async (code) => {
      await keysTab.fill("#code", code);
      await keysTab.click("#pair");
    };

    // No pairing open at all: the registry has none for the hello.
    info.machine = info.host;
    await pair(s, "2222-2222");
    assert.equal(await relay(s), "ended");
    await said(noCode);
    assert.equal(await keysTab.isVisible("#code"), false);
    await keysTab.evaluate(() => (window.__sameDocument = true));

    // A pairing opens: the page asks for its code. A wrong one ends it on both sides.
    const first = await info.ask("add", { answers: "y" });
    await prompt();
    await type(first.code === "2222-2222" ? "3333-3333" : "2222-2222");
    assert.equal(await relay(s), "ended");
    await said("It didn't pair");
    assert.ok(!(await info.ask("added")).ok);

    // The latest pairing has ended: the hello finds it gone, and no code is waiting again, never "has ended".
    await type("4444-4444");
    assert.equal(await relay(s), "ended");
    await said(noCode);
    assert.ok(!(await keysTab.textContent("#message")).includes("has ended"));

    // A fresh pairing, perhaps on another machine: its code pairs, in the same document.
    const second = await info.ask("add", { answers: "y" });
    await prompt();
    await type(second.code);
    assert.equal(await relay(s), "acknowledged");
    await said("This browser is paired");
    assert.ok((await info.ask("added")).ok);
    assert.equal(await keysTab.evaluate(() => window.__sameDocument), true, "no reload");

    // Asked to keep its storage, in the pairing tab and in the key frame; refused, so Settings → Devices says so.
    await keysTab.waitForFunction(() => window.__persist >= 1, null, { timeout: 15000 });
    const frame = dash.frames().find((f) => f.url().startsWith(keysOrigin));
    await frame.waitForFunction(() => window.__persist >= 1, null, { timeout: 15000 });
    await dash.waitForFunction((line) => document.getElementById("storage").textContent === line, storageRefused(keysOrigin), { timeout: 15000 });
    assert.equal(storageRefused(keysOrigin), "This browser may clear gruntas's keys. Keep site data for keys.gruntas.localhost to stay paired.");
    assert.deepEqual(s.errors, []);
  } finally {
    await s.close();
  }
});

// ------------------------------------------------- the Telegram Mini App (TG08)

/**
 * Telegram, faked (the Telegram spec, D4, D5): `TelegramWebviewProxy`
 * injected into the page as the iOS client does, answering through the
 * receivers the bridge defines, and a biometric store that lives here, in
 * the test, as Telegram's lives in the app and not in the page's origin.
 */
function fakeTelegram(native = { available: true, granted: false, token: "", auths: 0, posted: [], qr: null }) {
  const script = () => {
    let hidden = false;
    Object.defineProperty(document, "hidden", { get: () => hidden });
    Object.defineProperty(document, "visibilityState", { get: () => (hidden ? "hidden" : "visible") });
    window.__setHidden = (h) => {
      hidden = h;
      document.dispatchEvent(new Event("visibilitychange"));
    };
    window.TelegramWebviewProxy = {
      postEvent(name, data) {
        window.tgNative(name, data).then((answer) => {
          if (answer) window.Telegram.WebView.receiveEvent(answer[0], JSON.stringify(answer[1]));
        });
      },
    };
  };
  const answer = (name, raw) => {
    const data = JSON.parse(raw);
    native.posted.push(name);
    const about = () => ({ available: native.available, type: "face", access_requested: native.granted, access_granted: native.granted, token_saved: native.token !== "" });
    switch (name) {
      case "web_app_biometry_get_info":
        return ["biometry_info_received", about()];
      case "web_app_biometry_request_access":
        native.granted = native.available;
        return ["biometry_info_received", about()];
      case "web_app_biometry_update_token":
        native.token = data.token;
        return ["biometry_token_updated", { status: "updated" }];
      case "web_app_biometry_request_auth":
        native.auths++;
        return ["biometry_auth_requested", native.granted ? { status: "authorized", token: native.token } : { status: "failed" }];
      // Telegram's scanner, reading the QR the test holds up.
      case "web_app_open_scan_qr_popup":
        return native.qr ? ["qr_text_received", { data: native.qr }] : null;
      default:
        return null;
    }
  };
  return { native, script, answer };
}

/**
 * A Telegram page on the key origin: the fake bridge, the registry's API
 * carried to the stand-in, every URL kept. The Mini App's device-signed
 * requests (D15) are the registry train's to take without a session
 * (RT03): until then this carriage stands in for it, adding the person's
 * key to a request the Mini App signed (`asPerson`), which the stand-in
 * takes as the session's, and answering the cross-origin checks the
 * registry will.
 */
/**
 * The approval key the browser device `name` put into the person's approvalKeys record, as
 * `gruntas remote full` lists it (opened, and the key held to its device's signature), once there.
 */
async function listedKey(info, name, ms = 30000) {
  let listed;
  for (const until = Date.now() + ms; Date.now() < until; await new Promise((r) => setTimeout(r, 300))) {
    listed = await info.ask("pin", { name });
    if (listed.fingerprint) return listed.fingerprint;
  }
  return null;
}

async function telegramScenario(world, { asPerson = false } = {}) {
  const profile = mkdtempSync(join(tmpdir(), "gruntas-tg-"));
  // An iPhone's screen, 390 × 844 points at 2x, less Telegram's own 91 points of status bar and header above the Mini App.
  const context = await chromium.launchPersistentContext(profile, {
    viewport: { width: 390, height: 753 },
    deviceScaleFactor: 2,
    locale: "en-GB",
    headless: true,
    executablePath: process.env.CHROME || undefined,
    args: ["--no-proxy-server", "--host-resolver-rules=MAP *.localhost 127.0.0.1"],
  });
  const tg = fakeTelegram();
  await context.exposeFunction("tgNative", tg.answer);
  await context.addInitScript(tg.script);
  const urls = [];
  context.on("request", (r) => urls.push(r.url()));
  if (world) {
    const base = world.api.replace(/\/v1$/, "");
    await context.route("https://api.gruntas.localhost/**", async (route) => {
      const r = route.request();
      const u = new URL(r.url());
      const cors = { "access-control-allow-origin": keysOrigin, "access-control-allow-methods": "GET, POST, PUT", "access-control-allow-headers": "content-type, x-krowk-device, x-krowk-timestamp, x-krowk-signature, x-krowk-signature-version" };
      const signed = asPerson && r.headers()["x-krowk-signature"] !== undefined;
      if (asPerson && r.method() === "OPTIONS" && !u.pathname.startsWith("/v1/telegram/")) return route.fulfill({ status: 204, headers: cors });
      const person = signed ? { authorization: `Bearer ${world.token}`, "x-forwarded-proto": "https" } : {};
      const answer = await new Promise((resolve, reject) => {
        const req = request(new URL(base + u.pathname + u.search), { method: r.method(), headers: { ...r.headers(), ...person, host: "api.gruntas.localhost" } }, (res) => {
          const chunks = [];
          res.on("data", (c) => chunks.push(c));
          res.on("end", () => resolve({ status: res.statusCode, headers: res.headers, body: Buffer.concat(chunks) }));
        });
        req.on("error", reject);
        req.end(r.postDataBuffer() ?? undefined);
      });
      const headers = Object.fromEntries(Object.entries(answer.headers).map(([k, v]) => [k, String(v)]));
      await route.fulfill({ status: answer.status, headers: signed ? { ...headers, ...cors } : headers, body: answer.body });
    });
  }
  const errors = [];
  const open = async (fragment, search = "") => {
    const page = await context.newPage();
    page.on("pageerror", (e) => errors.push(String(e)));
    await page.goto(`${keysOrigin}/tg/${search}#${fragment}`);
    return page;
  };
  const said = (page, text, timeout = 30000) =>
    page.waitForFunction((t) => document.body.textContent.includes(t), text, { timeout }).catch(async (e) => {
      throw new Error(`${e.message}\nwaiting for: ${text}\nthe page says: ${await page.textContent("body").catch(() => "(closed)")}`);
    });
  const close = async () => {
    await context.close();
    rmSync(profile, { recursive: true, force: true });
  };
  return { context, tg, urls, errors, open, said, close };
}

test("the Mini App pairs to a dev host through `gruntas telegram`, unlocks with Face ID, locks after 60 seconds hidden, and unwraps nothing from half its keys", async () => {
  const info = await startWorld();
  let s;
  try {
    s = await telegramScenario(info, { asPerson: true });
    const started = await info.ask("telegram", { answers: "y|y|y" });
    assert.match(started.session ?? "", /^[0-9a-f]{32}$/);
    assert.ok(started.code);
    const launch = `tgWebAppStartParam=${started.session}&tgWebAppPlatform=ios&tgWebAppVersion=9.6`;
    const page = await s.open(launch);
    await page.waitForSelector("#code", { state: "visible" });
    assert.ok((await page.textContent("main")).includes("Pair this phone"));
    // The eighth character pairs: no Continue.
    await page.fill("#code", started.code.toLowerCase());
    await s.said(page, "This phone is paired", 60000);
    assert.ok((await page.textContent("main")).includes("Telegram on iPhone · one of your devices"));
    const done = await info.ask("added");
    assert.ok(done.ok, done.said);
    const phone = done.listed.find((d) => d[0] === "Telegram on iPhone");
    assert.deepEqual(phone, ["Telegram on iPhone", "browser"]);
    // The last yes (after consent and adding the phone): remote full, and the approval key the phone published pinned.
    assert.equal(done.config.remote, "full", JSON.stringify(done.config));
    assert.equal(done.config.approvalPins?.length, 1, JSON.stringify(done.config));
    assert.ok(done.said.includes("is pinned"), done.said);
    assert.equal(s.tg.native.auths, 1, "pairing took one Face ID");
    assert.match(s.tg.native.token, /^[0-9a-f]{64}$/);
    // And the phone's key is in the person's approvalKeys record, signed by its device key, where
    // `gruntas remote full` on any other machine lists it: the same key the pairing terminal pinned.
    assert.equal(await listedKey(info, "Telegram on iPhone"), done.config.approvalPins[0].fingerprint);
    assert.ok(!(await page.textContent("main")).includes("can't list this phone"));

    // The code never travels in a URL: not the page's, not the CLI's link.
    const forms = [started.code, started.code.replace(/-/g, ""), started.code.toLowerCase(), started.code.replace(/-/g, "").toLowerCase()];
    for (const url of s.urls) for (const f of forms) assert.ok(!url.includes(f), `${url} carries the code`);
    assert.ok(s.urls.some((u) => u.startsWith(`https://api.gruntas.localhost/v1/telegram/pairing/${started.session}`)));
    for (const line of done.said.split("\n").filter((l) => l.includes("startapp="))) for (const f of forms) assert.ok(!line.includes(f), line);
    await page.close();

    // Opening again: one Face ID, no tap, and the keys are in memory.
    // From the bot's Open button, with no start parameter.
    const opened = "tgWebAppPlatform=ios&tgWebAppVersion=9.6";
    const again = await s.open(opened);
    await s.said(again, "Ring me when");
    assert.equal(s.tg.native.auths, 2);
    // Hidden for 59 seconds keeps them; for 60, the page locks, and Face ID opens it again on return.
    await again.clock.install();
    await again.evaluate(() => window.__setHidden(true));
    await again.clock.fastForward(59_000);
    await again.evaluate(() => window.__setHidden(false));
    assert.ok((await again.textContent("main")).includes("Ring me when"));
    assert.equal(s.tg.native.auths, 2);
    await again.evaluate(() => window.__setHidden(true));
    await again.clock.fastForward(61_000);
    await s.said(again, "Gruntas locked while it was hidden.");
    await again.evaluate(() => window.__setHidden(false));
    await s.said(again, "Ring me when");
    assert.equal(s.tg.native.auths, 3);
    await again.close();

    // Opened by Telegram with its launch data: once unlocked, this Telegram
    // account is bound to the person (D15), by one PUT this device signed,
    // carrying the launch data whole; without launch data, nothing is bound.
    assert.ok(!s.urls.some((u) => u.includes("/telegram_binding")), "no launch data, no binding");
    const initData = "query_id=AAH&user=%7B%22id%22%3A4242%7D&auth_date=1800000000&signature=sig&hash=0";
    const bindings = [];
    s.context.on("request", (r) => { if (r.url().endsWith("/telegram_binding")) bindings.push({ method: r.method(), body: r.postData(), signed: r.headers()["x-krowk-signature"] !== undefined }); });
    const launched = await s.open(`tgWebAppData=${encodeURIComponent(initData)}&${opened}`);
    await s.said(launched, "Ring me when");
    await launched.waitForFunction(() => true);
    for (let i = 0; i < 50 && !bindings.length; i++) await new Promise((r) => setTimeout(r, 100));
    assert.deepEqual(bindings.map((b) => ({ ...b, body: JSON.parse(b.body) })), [{ method: "PUT", body: { telegram_binding: { init_data: initData } }, signed: true }]);
    await launched.close();

    // The blob without the token: another token (a swapped page's, or none) unwraps nothing.
    const kept = s.tg.native.token;
    for (const token of ["ab".repeat(32), ""]) {
      s.tg.native.token = token;
      const p = await s.open(opened);
      await s.said(p, "It didn't unlock");
      assert.ok(!(await p.textContent("main")).includes("Ring me when"));
      await p.close();
    }
    // A new QR still pairs over keys the phone can't open: the person ran gruntas telegram.
    const repair = await s.open(`tgWebAppStartParam=${"e".repeat(32)}&${opened}`);
    await s.said(repair, "pairing it again replaces them");
    assert.ok(await repair.isVisible("#code"));
    await repair.close();
    // The token without the blob: the key origin's storage gone, the token unwraps nothing, and the phone is unpaired.
    s.tg.native.token = kept;
    const wiper = await s.context.newPage();
    await wiper.goto(`${keysOrigin}/pair`);
    await wiper.evaluate(() => new Promise((resolve, reject) => {
      const r = indexedDB.deleteDatabase("gruntas-telegram");
      r.onsuccess = resolve;
      r.onerror = reject;
    }));
    await wiper.close();
    const auths = s.tg.native.auths;
    const bare = await s.open(`tgWebAppPlatform=ios&tgWebAppVersion=9.6`);
    await s.said(bare, "Pair this phone");
    assert.ok(await bare.isVisible("#scan"), "Telegram's scanner reads the QR for the session");
    assert.equal(s.tg.native.auths, auths, "nothing to unwrap, so no Face ID was asked");
    assert.deepEqual(s.errors, []);
  } finally {
    info.quit();
    await s?.close();
  }
});

// ------------------------------------- the Mini App's three screens (TC07)

const IOS = "tgWebAppPlatform=ios&tgWebAppVersion=9.6";
/** Telegram's dark theme, as its launch carries it: the Mini App follows it. */
const DARK = `tgWebAppThemeParams=${encodeURIComponent(JSON.stringify({ bg_color: "#17212b", text_color: "#f5f5f5" }))}`;
/** The studio's rings (crates/gruntas/examples/browser_world.rs). */
const NONCE = {
  open: "00112233445566778899aabbccddeeff",
  prompt: "10112233445566778899aabbccddeeff",
  secondPrompt: "11112233445566778899aabbccddeeff",
  plan: "20112233445566778899aabbccddeeff",
  proposal: "30112233445566778899aabbccddeeff",
  older: "40112233445566778899aabbccddeeff",
};
const OPEN = "5b1c7f9e-2a4d-4e6f-8a1b-3c5d7e9f1a2b";
const SECOND_PROMPT = "9f50b3c4-6e8b-4ca3-8e5f-7a9b1c3d5e6f";

/**
 * Evidence for the PR, never committed: each screen as a 390 × 844 @2x iPhone shows it below Telegram's header, when
 * TC07_SHOTS names a directory to keep them in.
 */
async function shot(page, name, fullPage = name.startsWith("settings")) {
  const dir = process.env.TC07_SHOTS;
  if (!dir) return;
  await page.evaluate(() => document.fonts.ready);
  await page.waitForFunction(() => ![...document.querySelectorAll("button")].some((b) => b.dataset.arming !== undefined), null, { timeout: 5000 });
  await page.screenshot({ path: join(dir, `tc07-${name}.png`), fullPage });
}

/** Paired through `gruntas telegram`, its last yes setting remote full and pinning the phone's approval key. */
async function pairedPhone(info, s, { scan = false } = {}) {
  const started = await info.ask("telegram", { answers: "y|y|y" });
  if (scan) s.tg.native.qr = `https://t.me/gruntas_bot?startapp=${started.session}`;
  const launch = scan ? IOS : `tgWebAppStartParam=${started.session}&${IOS}`;
  const page = await s.open(launch);
  await page.waitForSelector("#code", { state: "visible" });
  if (!scan) {
    // Five characters typed, as the design shows it: the sixth box is the current one.
    const partly = started.code.replace(/-/g, "").slice(0, 5);
    await page.type("#code", partly);
    await shot(page, "pairing-light");
    const dark = await s.open(`${launch}&${DARK}`);
    await dark.waitForSelector("#code", { state: "visible" });
    await dark.type("#code", partly);
    await shot(dark, "pairing-dark");
    await dark.close();
  }
  await page.fill("#code", started.code);
  await s.said(page, "This phone is paired", 60000);
  const added = await info.ask("added");
  assert.ok(added.ok && added.config.remote === "full" && added.config.approvalPins?.length === 1, JSON.stringify(added.config));
  assert.equal(await listedKey(info, "Telegram on iPhone"), added.config.approvalPins[0].fingerprint, "the phone published its approval key");
  await page.close();
  return started;
}

/** What the designated machine follows now, once `ok` holds of it (or the last, failing). */
async function until(info, ok, ms = 30000) {
  const deadline = Date.now() + ms;
  let seen;
  while (Date.now() < deadline) {
    seen = await info.ask("assistant");
    if (ok(seen)) return seen;
    await sleep(300);
  }
  assert.fail(`the designated machine never got there: ${JSON.stringify(seen)}`);
}

/** Confirm, opened from a ring's Face ID button on `nonce`, its screen shown. */
async function confirmOn(s, info, nonce, screen, fragment = IOS) {
  const page = await s.open(fragment, `?m=${info.host}&r=${nonce}`);
  await page.waitForSelector(`[data-screen="${screen}"]`, { timeout: 60000 });
  return page;
}

/** Every button that acts has armed (800 ms after it showed). */
const armed = (page) => page.waitForFunction(() => [...document.querySelectorAll("button")].every((b) => b.dataset.arming === undefined && !b.disabled), null, { timeout: 5000 });

test("TC07: a plan ring's \"Approve with Face ID\" opens Confirm on that plan; one Face ID approves it, which the machine checks, and the Mini App closes itself", async () => {
  const info = await startWorld();
  let s;
  try {
    s = await telegramScenario(info, { asPerson: true });
    await pairedPhone(info, s);

    // The plan, as Gruntas proposed it, every step exactly; buttons arm only after 800 ms.
    const page = await confirmOn(s, info, NONCE.plan, "plan");
    assert.equal(await page.textContent(".label"), "studio");
    assert.equal(await page.textContent("#title"), "A plan of 2 steps");
    assert.match(await page.textContent(".meta"), /^2 steps · proposed by Gruntas (just now|\d+ min ago)$/);
    assert.deepEqual(await page.locator("#steps .text").allTextContents(), ["Replace the card form with Stripe Elements", "Run the checkout tests and fix what fails"]);
    assert.deepEqual(await page.locator("#steps .detail").allTextContents(), ["studio · session 0f0f0f0f", "studio · session 0f0f0f0f"]);
    assert.equal(await page.isDisabled("#confirm"), true, "not armed as it shows");
    await armed(page);
    assert.equal((await page.textContent("#confirm")).trim(), "Approve with Face ID");
    assert.equal((await page.textContent("#not-now")).trim(), "Not now");
    await shot(page, "confirm-plan-light");

    // A Face ID that fails writes nothing, and says why.
    s.tg.native.granted = false;
    await page.click("#confirm");
    await s.said(page, "It didn't go through: Face ID didn't open your keys.");
    s.tg.native.granted = true;
    await page.close();

    // Light and dark follow Telegram's theme. One Face ID approves it; the machine carries it out under the key it pinned.
    const dark = await confirmOn(s, info, NONCE.plan, "plan", `${IOS}&${DARK}`);
    assert.equal(await dark.getAttribute("html", "data-scheme"), "dark");
    await armed(dark);
    await shot(dark, "confirm-plan-dark");
    const auths = s.tg.native.auths;
    const posted = s.tg.native.posted.length;
    await dark.click("#confirm");
    await dark.waitForSelector('[data-screen="done"]');
    assert.equal(await dark.textContent("#title"), "Approved");
    assert.equal(await dark.textContent(".done .body"), "Starting the plan on studio.");
    assert.equal(s.tg.native.auths, auths + 1, "one Face ID");
    await shot(dark, "confirm-done-dark");
    await until(info, (a) => a.carried.includes("p7"));
    // A success haptic, then the Mini App closes itself.
    for (let i = 0; i < 50 && !s.tg.native.posted.slice(posted).includes("web_app_close"); i++) await sleep(100);
    const after = s.tg.native.posted.slice(posted);
    assert.ok(after.includes("web_app_trigger_haptic_feedback") && after.indexOf("web_app_trigger_haptic_feedback") < after.indexOf("web_app_close"), after.join(", "));
    await dark.close();

    // Opened again, it says so, and asks nothing.
    const again = await confirmOn(s, info, NONCE.plan, "notice");
    assert.equal(await again.textContent("#title"), "Already approved");
    await again.close();

    // A rule Gruntas proposed, accepted the same way.
    const rule = await confirmOn(s, info, NONCE.proposal, "rule");
    assert.equal(await rule.textContent("#title"), "Merge a patch bump of a dependency once its checks pass.");
    assert.equal(await rule.textContent(".label"), "studio · storefront");
    await armed(rule);
    const before = s.tg.native.auths;
    await rule.click("#confirm");
    await rule.waitForSelector('[data-screen="done"]');
    assert.equal(await rule.textContent("#title"), "Accepted");
    assert.equal(s.tg.native.auths, before + 1);
    await shot(rule, "confirm-done-light");
    await until(info, (a) => a.rules.length === 1);
    assert.deepEqual(s.errors, []);
  } finally {
    info.quit();
    await s?.close();
  }
});

test("TC07: a decision not marked reversible is answered from Confirm at remote answer; a permission's Allow and a plan below remote full say so before any Face ID", async () => {
  const info = await startWorld();
  let s;
  try {
    s = await telegramScenario(info, { asPerson: true });
    // The registry refuses the approval key's record write at pairing: the phone is paired all the
    // same, says other machines can't list it yet, and the next unlock puts it there after a second Face ID.
    let refuseRecord = true;
    await s.context.route("https://api.gruntas.localhost/v1/users/*/records/approvalKeys", (route) =>
      refuseRecord && route.request().method() === "PUT" ? route.fulfill({ status: 503, headers: { "access-control-allow-origin": keysOrigin }, body: "{}" }) : route.fallback(),
    );
    const started = await info.ask("telegram", { answers: "y|y|y" });
    const pairing = await s.open(`tgWebAppStartParam=${started.session}&${IOS}`);
    await pairing.waitForSelector("#code", { state: "visible" });
    await pairing.fill("#code", started.code);
    await s.said(pairing, "Other machines can't list this phone yet, so gruntas remote full there can't pin its approval key: reopening the Mini App tries again.", 60000);
    const added = await info.ask("added");
    assert.equal(added.config.remote, "full", added.said);
    await pairing.close();
    refuseRecord = false;
    assert.equal((await info.ask("remote", { level: "answer" })).remote, "answer");

    // The ring's decision: its question and options as text, the recommended option picked, the button named for it.
    const page = await confirmOn(s, info, NONCE.open, "decision");
    assert.equal(await listedKey(info, "Telegram on iPhone"), added.config.approvalPins[0].fingerprint, "the unlock put it in the record");
    assert.equal(await page.textContent(".label"), "studio · storefront");
    assert.equal(await page.textContent("#title"), '<img src=x onerror="window.pwned=1">Which payment provider for <b>checkout</b>?');
    assert.match(await page.textContent(".meta"), /^Can’t be undone · asked \d+ min ago by session 0f0f0f0f$/);
    assert.deepEqual(await page.locator("#options .text").allTextContents(), ["Stripe", "Adyen <i>EU</i>"]);
    assert.equal(await page.isChecked('[data-option="b"] input'), true, "Gruntas's recommendation is picked");
    assert.equal(await page.textContent('[data-option="b"] .detail'), "Recommended · Adyen already settles the EU accounts.");
    await armed(page);
    assert.equal((await page.textContent("#confirm")).trim(), "Adyen <i>EU</i>");
    assert.equal(await page.locator("#app img, #app b, #app i, #app script").count(), 0, "markup stays text");
    await shot(page, "confirm-decision-light");
    const dark = await confirmOn(s, info, NONCE.open, "decision", `${IOS}&${DARK}`);
    await shot(dark, "confirm-decision-dark");
    await dark.close();
    // The whole row picks, and the button follows.
    await page.click('[data-option="a"]');
    assert.equal((await page.textContent("#confirm")).trim(), "Stripe");
    const auths = s.tg.native.auths;
    await page.click("#confirm");
    await page.waitForSelector('[data-screen="done"]');
    assert.equal(await page.textContent("#title"), "Answered");
    assert.equal(await page.textContent(".done .body"), "Stripe. The run carries on.");
    assert.equal(s.tg.native.auths, auths, "the unlock's Face ID opened the device key that signs it");
    await page.close();
    const heard = (await info.ask("heard")).heard;
    const decided = heard.find((c) => c.type === "decide" && c.decision === OPEN);
    assert.deepEqual(decided.choice, { option: "a" });
    assert.deepEqual([decided.origin.kind, decided.origin.via], ["person", "telegram"]);
    assert.ok(heard.some((c) => c.type === "ring" && c.nonce === NONCE.open));

    // At remote answer, a permission's Allow and a plan need full: said before any Face ID, with the command.
    for (const [nonce, tap] of [[NONCE.secondPrompt, "Allow"], [NONCE.plan, "Approve"]]) {
      const opened = s.tg.native.auths;
      const low = await confirmOn(s, info, nonce, "remote-low");
      assert.equal(s.tg.native.auths, opened + 1, "the unlock's, and no Face ID for an act the machine wouldn't count");
      assert.equal(await low.textContent("#title"), "Approvals are off on studio");
      assert.equal(await low.textContent(".command code"), "gruntas remote full");
      assert.equal(await low.textContent(".after"), `Then tap ${tap} in the chat again.`);
      if (tap === "Approve") {
        await shot(low, "confirm-remote-low-light");
        const lowDark = await confirmOn(s, info, nonce, "remote-low", `${IOS}&${DARK}`);
        await shot(lowDark, "confirm-remote-low-dark");
        await lowDark.close();
      }
      // Copy says Copied for a moment; Back to the chat closes the Mini App.
      await low.click(".copy");
      assert.equal(await low.textContent(".copy"), "Copied");
      const n = s.tg.native.posted.length;
      await low.click("#back");
      for (let i = 0; i < 20 && !s.tg.native.posted.slice(n).includes("web_app_close"); i++) await sleep(50);
      assert.ok(s.tg.native.posted.slice(n).includes("web_app_close"));
      await low.close();
    }

    // At remote off the machine opens no ring: Confirm says what each kind of item needs, before any Face ID.
    assert.equal((await info.ask("remote", { level: "off" })).remote, "off");
    const opened = s.tg.native.auths;
    const closed = await confirmOn(s, info, NONCE.secondPrompt, "remote-low");
    assert.equal(await closed.textContent("#title"), "studio is closed to this phone");
    assert.equal(await closed.textContent(".command code"), "gruntas remote answer");
    assert.equal(s.tg.native.auths, opened + 1, "the unlock's only");
    await closed.close();

    // At full, the Allow: one Face ID, the approval key's signature over the prompt's input.
    assert.equal((await info.ask("remote", { level: "full" })).remote, "full");
    const allow = await confirmOn(s, info, NONCE.secondPrompt, "permission");
    assert.equal(await allow.textContent("#title"), "Bash wants to run");
    assert.equal(await allow.textContent("#input"), "npm test -- --grep checkout");
    await armed(allow);
    const before = s.tg.native.auths;
    await allow.click("#confirm");
    await allow.waitForSelector('[data-screen="done"]');
    assert.equal(await allow.textContent("#title"), "Allowed");
    assert.equal(s.tg.native.auths, before + 1, "Allow took a second Face ID");
    const allowed = (await info.ask("heard")).heard.find((c) => c.type === "decide" && c.decision === SECOND_PROMPT);
    assert.deepEqual(allowed.choice, { option: "a" });
    assert.match(allowed.approval?.signature ?? "", /^[0-9a-f]{128}$/, "the Allow carries the approval key's signature");
    assert.equal(await allow.evaluate(() => window.pwned), undefined);
    assert.deepEqual(s.errors, []);
  } finally {
    info.quit();
    await s?.close();
  }
});

// "Deny" on a permission prompt denies it in one tap: the ring's Deny button,
// answered on the machine at remote answer with no Face ID. The Mini App has
// no part in it, so it is tested on the machine:
// crates/gruntas-harness/tests/chat.rs, tc08_deny_on_a_permission_prompt_denies_it_in_one_tap.

test("TC07: the tabs are gone: Confirm, Settings and Pairing are the three screens, and an older machine's ring opens Confirm naming the machine and `gruntas upgrade`", async () => {
  const info = await startWorld();
  let s;
  try {
    s = await telegramScenario(info, { asPerson: true });
    // Opened from the bot, with no pairing session: Telegram's scanner reads the QR.
    await pairedPhone(info, s, { scan: true });
    assert.ok(s.tg.native.posted.includes("web_app_open_scan_qr_popup"));
    assert.ok(s.tg.native.posted.includes("web_app_close_scan_qr_popup"));

    // Settings, from the bot's menu: no tabs, the ring classes in plain words, each machine's level.
    const page = await s.open(IOS);
    await page.waitForSelector('[data-screen="settings"]', { timeout: 60000 });
    for (const gone of ["Needs you", "Sessions", "Tell Gruntas"]) assert.ok(!(await page.textContent("body")).includes(gone), gone);
    assert.equal(await page.locator("nav, .tab").count(), 0);
    assert.deepEqual(await page.locator("h2").allTextContents(), ["Ring me when", "Sound", "What this phone may do"]);
    assert.deepEqual(await page.locator(".settings .group").first().locator(".text").allTextContents(), [
      "A decision needs me",
      "A tool asks permission",
      "A session is waiting for a reply",
      "Something fails",
      "Gruntas answers for me",
      "A list finishes",
      "Morning brief and evening wrap",
      "A machine is renamed",
    ]);
    // The defaults: a rule's answer and a finished list ring silently off.
    assert.deepEqual(await Promise.all([0, 1, 2, 3, 4, 5, 6, 7].map((i) => page.isChecked(`#ring-${i}`))), [true, true, true, true, false, false, true, true]);
    const studio = page.locator(`[data-machine="${info.host}"]`);
    await page.waitForFunction((id) => document.querySelector(`[data-machine="${id}"]`)?.dataset.level === "full", info.host, { timeout: 30000 });
    assert.match(await studio.innerText(), /studio\s+Everything/);
    assert.match(await page.textContent("#fingerprint"), /^Paired \d+ \w+ · approval key [0-9A-F]{4}( [0-9A-F]{4}){7}$/);
    assert.equal(await page.textContent("#device .text"), "Telegram on iPhone");
    // Quiet hours as the locale says a time (en-GB: 24 hours), over the platform's own time inputs.
    assert.equal(await page.textContent(".hours .value"), "22:00 – 08:00");
    await shot(page, "settings-light");
    const dark = await s.open(`${IOS}&${DARK}`);
    await dark.waitForFunction((id) => document.querySelector(`[data-machine="${id}"]`)?.dataset.level === "full", info.host, { timeout: 30000 });
    await shot(dark, "settings-dark");
    await dark.close();

    // A switch saves at once; quiet hours off hides its hours.
    let saved = page.waitForRequest((r) => r.url().endsWith("/ring_preferences") && r.method() !== "GET");
    await page.click('label:has(#ring-2)');
    await saved;
    saved = page.waitForRequest((r) => r.url().endsWith("/ring_preferences") && r.method() !== "GET");
    await page.click('label:has(#quiet)');
    await saved;
    assert.equal(await page.isVisible(".hours"), false);
    saved = page.waitForRequest((r) => r.url().endsWith("/ring_preferences") && r.method() !== "GET");
    await page.selectOption("#budget", "4");
    await saved;

    // The level only goes down: the studio offers its own and narrower ones.
    assert.deepEqual(await page.locator(`#level-${info.host} option`).evaluateAll((o) => o.map((x) => x.textContent)), ["Off", "Answer only", "Answer and steer", "Everything"]);
    await page.selectOption(`#level-${info.host}`, "steer");
    await page.waitForFunction((id) => document.querySelector(`[data-machine="${id}"]`)?.dataset.level === "steer", info.host, { timeout: 60000 });
    await until(info, (a) => a.remote === "steer");
    assert.deepEqual(await page.locator(`#level-${info.host} option`).evaluateAll((o) => o.map((x) => x.value)), ["off", "answer", "steer"]);
    await page.close();

    // Opened again: as saved.
    const again = await s.open(IOS);
    await again.waitForSelector('[data-screen="settings"]', { timeout: 60000 });
    assert.equal(await again.isChecked("#ring-2"), false);
    assert.equal(await again.isChecked("#quiet"), false);
    assert.equal(await again.inputValue("#budget"), "4");
    await again.close();

    // An older machine's ring: Confirm names it and the command that brings it up to date.
    const older = await confirmOn(s, info, NONCE.older, "older");
    assert.equal(await older.textContent(".label"), "studio · storefront");
    assert.equal(await older.textContent("#title"), "Update studio first");
    assert.equal(await older.textContent(".command code"), "gruntas upgrade");
    assert.equal(await older.textContent(".after"), "Answer this one on studio. Later questions will arrive with buttons.");
    await shot(older, "confirm-older-light");
    const olderDark = await confirmOn(s, info, NONCE.older, "older", `${IOS}&${DARK}`);
    await shot(olderDark, "confirm-older-dark");
    await olderDark.close();
    await older.close();

    // A nonce the machine never rang.
    const unknown = await confirmOn(s, info, "ffffffffffffffffffffffffffffffff", "notice");
    assert.equal(await unknown.textContent("#title"), "This is no longer open");
    await unknown.close();
    assert.deepEqual(s.errors, []);
  } finally {
    info.quit();
    await s?.close();
  }
});

// ------------------------------------- the Mini App's scan route (B07)

/** A new machine's keyless add request at the stand-in registry, and the link its QR shows. */
async function addRequest(info, name = "studio-mac") {
  const symbols = "0123456789abcdefghjkmnpqrstvwxyz";
  const draw = (n, from = symbols) => Array.from(crypto.getRandomValues(new Uint8Array(n)), (b) => from[b % from.length]).join("");
  const route = draw(13);
  const code = draw(8, "23456789abcdefghjkmnpqrstvwxyz");
  const keyHash = draw(16);
  const opened = await keyless(info, "POST", "/v1/pairing_links", JSON.stringify({ pairing_link: { route, name, os: "macOS", sign_in: "ABCD-1234" } }));
  assert.equal(opened.status, 201, JSON.stringify(opened.json));
  return { route, code, keyHash, link: `https://gruntas.com/add#${route}-${code}-${keyHash}` };
}

/** Whether `selector` lies wholly within the viewport. */
function onScreen(page, selector) {
  return page.evaluate((sel) => {
    const r = document.querySelector(sel)?.getBoundingClientRect();
    return !!r && r.height > 0 && r.top >= 0 && r.bottom <= window.innerHeight && r.left >= 0 && r.right <= window.innerWidth;
  }, selector);
}

/** Every request the Mini App sends the registry, with its answer's status once it comes. */
function capture(s) {
  const sent = [];
  s.context.on("request", (r) => {
    if (r.url().startsWith("https://api.gruntas.localhost/") && r.method() !== "OPTIONS") sent.push({ r, method: r.method(), url: r.url(), headers: r.headers(), body: r.postData() ?? "" });
  });
  s.context.on("response", (a) => {
    const x = sent.find((y) => y.r === a.request());
    if (x) x.status = a.status();
  });
  return sent;
}

test("B07: with the fake Telegram bridge, a scanned link shows the request, and Face ID signs and seals", async () => {
  const info = await startWorld();
  let s;
  try {
    s = await telegramScenario(info, { asPerson: true });
    await pairedPhone(info, s);
    const { route, code, keyHash, link } = await addRequest(info);
    const sent = capture(s);

    // Settings scans: Telegram's scanner reads the new machine's QR, and the Mini App shows its request.
    const page = await s.open(IOS);
    await page.waitForSelector('[data-screen="settings"]', { timeout: 60000 });
    // Settings pings each machine as it opens (its row's level): that command is Settings', not the scan's.
    await page.waitForFunction((id) => document.querySelector(`[data-machine="${id}"]`)?.dataset.level === "full", info.host, { timeout: 30000 });
    const before = sent.length;
    s.tg.native.qr = link;
    const auths = s.tg.native.auths;
    const posted = s.tg.native.posted.length;
    await page.click("#scan-add");
    await page.waitForSelector('[data-screen="add"] #add', { timeout: 30000 });
    assert.deepEqual(s.tg.native.posted.slice(posted, posted + 2), ["web_app_open_scan_qr_popup", "web_app_close_scan_qr_popup"]);
    const title = await page.textContent("#title");
    const detail = await page.textContent("#detail");
    // R-ONB2-13: the account the pairing machine named, which the phone kept at its pairing.
    const person = JSON.parse(await page.evaluate(() => localStorage.getItem("gruntas-telegram-person")));
    assert.ok(typeof person.account === "string" && person.account.includes("@"), JSON.stringify(person));
    assert.equal(title, `Add a machine to ${person.account}?`);
    assert.match(detail, /^studio-mac · macOS · asked \d+ seconds ago$/);
    assert.equal(await page.textContent("#message"), "It will read every session on your machines. Only continue if you just installed gruntas on it yourself. Nobody at Gruntas will send you this link.");
    assert.equal((await page.textContent("#add")).trim(), "Add studio-mac");
    assert.equal(await page.isDisabled("#add"), true, "inert as it shows");
    await evidence(page, "b07-scan-request", [`scanned: https://gruntas.com/add#<route>-<code>-<key>`, `title: ${title}`, `detail: ${detail}`, `add: ${(await page.textContent("#add")).trim()} (disabled: true)`]);
    assert.equal(s.tg.native.auths, auths, "no Face ID until the tap");

    // One armed tap, one Face ID: the act signed and sealed to the machine, the request claimed.
    await armed(page);
    await page.click("#add");
    await page.waitForSelector('[data-screen="done"]', { timeout: 30000 });
    assert.equal(await page.textContent("#title"), "Approved");
    assert.equal(await page.textContent(".done .body"), "studio-mac is joining.");
    assert.equal(s.tg.native.auths, auths + 1, "one Face ID");
    for (let i = 0; i < 50 && !s.tg.native.posted.slice(posted).includes("web_app_close"); i++) await sleep(100);
    assert.ok(s.tg.native.posted.slice(posted).includes("web_app_close"), "the Mini App closes itself");

    // Network capture: the route in paths only; the code, the key hash and the act nowhere in the clear.
    const writes = sent.slice(before).filter((x) => x.method !== "GET" && !x.url.endsWith("/ring_preferences") && !x.url.endsWith("/telegram_binding"));
    assert.deepEqual(writes.map((x) => `${x.method} ${new URL(x.url).pathname} ${x.status}`), [`POST /v1/pairing_links/${route}/claim 200`, `POST /v1/users/${info.user}/devices/${info.host}/commands 201`]);
    for (const x of [...sent, ...s.urls.map((url) => ({ url, headers: {}, body: "" }))]) {
      const all = [x.url, JSON.stringify(x.headers), x.body].join("\n");
      for (const secret of [code, code.toUpperCase(), keyHash, "addMachine"]) assert.ok(!all.includes(secret), `${secret} in ${x.url}`);
    }
    const order = JSON.parse(writes[1].body);
    assert.deepEqual(Object.keys(order.command).sort(), ["id", "sealed"]);
    await evidence(page, "b07-scan-done", [`title: ${await page.textContent("#title")}`, `body: ${await page.textContent(".done .body")}`, `Face IDs for the add: 1`, `writes: ${JSON.stringify(writes.map((x) => `${x.method} ${new URL(x.url).pathname} ${x.status}`))}`, `code or key hash in any request: false`]);
    assert.deepEqual(s.errors, []);
  } finally {
    info.quit();
    await s?.close();
  }
});

test("B07: a Face ID that doesn't finish adds nothing, says so with Face ID's name, and the person can scan again", async () => {
  const info = await startWorld();
  let s;
  try {
    s = await telegramScenario(info, { asPerson: true });
    await pairedPhone(info, s);
    const { link } = await addRequest(info);
    const sent = capture(s);
    const page = await s.open(IOS);
    await page.waitForSelector('[data-screen="settings"]', { timeout: 60000 });
    await page.waitForFunction((id) => document.querySelector(`[data-machine="${id}"]`)?.dataset.level === "full", info.host, { timeout: 30000 });
    const before = sent.length;
    s.tg.native.qr = link;
    await page.click("#scan-add");
    await page.waitForSelector('[data-screen="add"] #add', { timeout: 30000 });

    // Face ID refused at the act: nothing signed, claimed or sent.
    await armed(page);
    const auths = s.tg.native.auths;
    s.tg.native.granted = false;
    await page.click("#add");
    await page.waitForSelector("#scan-again", { timeout: 30000 });
    s.tg.native.granted = true;
    assert.equal(s.tg.native.auths, auths + 1, "one Face ID asked");
    const message = await page.textContent("#message");
    assert.equal(message, "Face ID didn't finish, so nothing was added. Scan the QR again.");
    assert.ok(await page.isVisible("#back"), "and Back to the chat");
    const writes = sent.slice(before).filter((x) => x.method !== "GET" && !x.url.endsWith("/ring_preferences") && !x.url.endsWith("/telegram_binding"));
    assert.deepEqual(writes.map((x) => `${x.method} ${new URL(x.url).pathname}`), [], "no claim, no command");
    await evidence(page, "b07-scan-faceid-failed", [`message: ${message}`, `buttons: ${(await page.$$eval("button", (bs) => bs.map((b) => b.textContent.trim()))).join(" | ")}`, `writes: []`]);

    // Scan again: anything else is refused on this screen; the link opens its request again.
    s.tg.native.qr = "hello";
    await page.click("#scan-again");
    await page.waitForFunction((line) => document.getElementById("message")?.textContent === line, "That QR isn't a new machine's add link, so nothing was opened.", { timeout: 10000 });
    s.tg.native.qr = link;
    await page.click("#scan-again");
    await page.waitForSelector('[data-screen="add"] #add', { timeout: 30000 });
    assert.match(await page.textContent("#detail"), /^studio-mac · macOS · asked \d+ seconds ago$/);
    assert.deepEqual(s.errors, []);
  } finally {
    info.quit();
    await s?.close();
  }
});

test("B07: a scan of anything else is refused, with one line", async () => {
  const info = await startWorld();
  let s;
  try {
    s = await telegramScenario(info, { asPerson: true });
    await pairedPhone(info, s);
    const { route, code, keyHash } = await addRequest(info);
    const sent = capture(s);
    const page = await s.open(IOS);
    await page.waitForSelector('[data-screen="settings"]', { timeout: 60000 });
    const scans = [
      `https://t.me/gruntas_bot?startapp=${"0".repeat(32)}`,
      `https://gruntas.com.evil.example/add#${route}-${code}-${keyHash}`,
      `https://keys.gruntas.com/add#${route}-${code}-${keyHash}`,
      `https://gruntas.com/add#${route}-${code}`,
      "hello",
    ];
    for (const qr of scans) {
      s.tg.native.qr = qr;
      const posted = s.tg.native.posted.length;
      await page.click("#scan-add");
      await page.waitForFunction(() => document.getElementById("scan-said")?.textContent !== "", null, { timeout: 10000 });
      assert.equal(await page.textContent("#scan-said"), "That QR isn't a new machine's add link, so nothing was opened.", qr);
      // Seen where the person tapped: under the button, on screen, not at the top of the scroll.
      assert.ok(await page.isVisible("#scan-said"), "the line shows");
      assert.ok(await onScreen(page, "#scan-said"), "the line is in view");
      assert.ok(await onScreen(page, "#scan-add"), "beside the button tapped");
      assert.equal(await page.textContent("#settings-said"), "", "nothing said at the top");
      assert.equal(await page.locator('[data-screen="settings"]').count(), 1, "Settings stays");
      assert.deepEqual(s.tg.native.posted.slice(posted), ["web_app_open_scan_qr_popup", "web_app_close_scan_qr_popup"]);
    }
    await evidence(page, "b07-scan-refused", [`scanned: ${scans.join(" | ")}`, `said (under the scan button, in view): ${await page.textContent("#scan-said")}`]);
    assert.ok(!sent.some((x) => x.url.includes("/pairing_links")), "nothing was fetched for a refused scan");
    assert.equal(await page.evaluate(() => window.pwned), undefined);
    assert.deepEqual(s.errors, []);
  } finally {
    info.quit();
    await s?.close();
  }
});

test("Telegram Desktop and Web are not devices: the Mini App says so and pairs nothing", async () => {
  const s = await telegramScenario(null);
  try {
    s.tg.native.available = false;
    for (const platform of ["tdesktop", "macos", "weba"]) {
      const page = await s.open(`tgWebAppStartParam=${"0".repeat(32)}&tgWebAppPlatform=${platform}&tgWebAppVersion=9.6`);
      await s.said(page, "Telegram on this computer can't hold your keys. Open Gruntas on your phone, or in your browser at keys.gruntas.com/inbox.");
      assert.equal(await page.isVisible("#code"), false, platform);
      await page.close();
    }
    // A phone's platform with no biometric store is refused the same way.
    const page = await s.open(`tgWebAppStartParam=${"0".repeat(32)}&tgWebAppPlatform=ios&tgWebAppVersion=9.6`);
    await s.said(page, "can't hold your keys");
    assert.ok(!s.urls.some((u) => u.includes("api.gruntas.localhost")), "nothing went to the registry");
    assert.deepEqual(s.errors, []);
  } finally {
    await s.close();
  }
});
