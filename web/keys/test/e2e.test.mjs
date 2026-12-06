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
    const added = await info.ask("add");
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

// ------------------------------------------------- the Telegram Mini App (TG08)

/**
 * Telegram, faked (the Telegram spec, D4, D5): `TelegramWebviewProxy`
 * injected into the page as the iOS client does, answering through the
 * receivers the bridge defines, and a biometric store that lives here, in
 * the test, as Telegram's lives in the app and not in the page's origin.
 */
function fakeTelegram(native = { available: true, granted: false, token: "", auths: 0 }) {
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
      default:
        return null;
    }
  };
  return { native, script, answer };
}

/** The inbox's third tab, Gruntas, once the inbox has opened and enabled it. */
async function gruntasTab(page) {
  await page.waitForSelector('nav .tab[data-tab="gruntas"]:not([disabled])', { timeout: 60000 });
  await page.click('nav .tab[data-tab="gruntas"]');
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
  const context = await chromium.launchPersistentContext(profile, {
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
    const started = await info.ask("telegram", { answers: "y|y" });
    assert.match(started.session ?? "", /^[0-9a-f]{32}$/);
    assert.ok(started.code);
    const launch = `tgWebAppStartParam=${started.session}&tgWebAppPlatform=ios&tgWebAppVersion=9.6`;
    const page = await s.open(launch);
    await page.waitForSelector("#code", { state: "visible" });
    assert.ok((await page.textContent("main")).includes("Pair this phone"));
    await page.fill("#code", started.code.toLowerCase());
    await page.click("#pair");
    await s.said(page, "This phone is paired", 60000);
    assert.ok((await page.textContent("main")).includes("Telegram on iPhone · one of your devices"));
    const done = await info.ask("added");
    assert.ok(done.ok, done.said);
    const phone = done.listed.find((d) => d[0] === "Telegram on iPhone");
    assert.deepEqual(phone, ["Telegram on iPhone", "browser"]);
    // The second yes: remote full, and the approval key the phone published pinned.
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
    await s.said(again, "Unlocked");
    assert.equal(s.tg.native.auths, 2);
    // Hidden for 59 seconds keeps them; for 60, the page locks, and Face ID opens it again on return.
    await again.clock.install();
    await again.evaluate(() => window.__setHidden(true));
    await again.clock.fastForward(59_000);
    await again.evaluate(() => window.__setHidden(false));
    assert.ok((await again.textContent("main")).includes("Unlocked"));
    assert.equal(s.tg.native.auths, 2);
    await again.evaluate(() => window.__setHidden(true));
    await again.clock.fastForward(61_000);
    await s.said(again, "Gruntas locked while it was hidden.");
    await again.evaluate(() => window.__setHidden(false));
    await s.said(again, "Unlocked");
    assert.equal(s.tg.native.auths, 3);
    await again.close();

    // The blob without the token: another token (a swapped page's, or none) unwraps nothing.
    const kept = s.tg.native.token;
    for (const token of ["ab".repeat(32), ""]) {
      s.tg.native.token = token;
      const p = await s.open(opened);
      await s.said(p, "It didn't unlock");
      assert.ok(!(await p.textContent("main")).includes("Unlocked"));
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
    await s.said(bare, "Run gruntas telegram on a machine you're signed into");
    assert.equal(s.tg.native.auths, auths, "nothing to unwrap, so no Face ID was asked");
    assert.deepEqual(s.errors, []);
  } finally {
    info.quit();
    await s?.close();
  }
});

// ------------------------------------------------- Needs you and Sessions (TG09)

test("the Mini App's inbox: every card, each act reaching the host, a transcript, a permission denied and allowed, a ring's item, remote steer's refusal, and markup only ever as text", async () => {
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
    const started = await info.ask("telegram", { answers: "y|y" });
    const launch = `tgWebAppStartParam=${started.session}&tgWebAppPlatform=ios&tgWebAppVersion=9.6`;
    const pairing = await s.open(launch);
    await pairing.waitForSelector("#code", { state: "visible" });
    await pairing.fill("#code", started.code);
    await pairing.click("#pair");
    await s.said(pairing, "This phone is paired", 60000);
    const added = await info.ask("added");
    assert.equal(added.config.remote, "full", added.said);
    await s.said(pairing, "Other machines can't list this phone yet, so gruntas remote full there can't pin its approval key: reopening the Mini App tries again.");
    assert.equal(await listedKey(info, "Telegram on iPhone", 1000), null, "not in the record");
    await pairing.close();
    refuseRecord = false;
    // Opened again as a ring's button or the bot's opens it: no pairing
    // session in the launch, which would start a new pairing (TG08).
    const opened = "tgWebAppPlatform=ios&tgWebAppVersion=9.6";

    const OPEN = "5b1c7f9e-2a4d-4e6f-8a1b-3c5d7e9f1a2b";
    const SECOND = "8e4fa2b3-5d7a-4b92-9d4e-6f8a0b2c4d5e";
    const RULED = "6c2d8a0f-3b5e-4f70-9b2c-4d6e8f0a2b3c";
    const PROMPT = "7d3e9b1a-4c6f-4a81-8c3d-5e7f9a1b3c4d";
    const SECOND_PROMPT = "9f50b3c4-6e8b-4ca3-8e5f-7a9b1c3d5e6f";
    const WORKING = "0f0f0f0f-0f0f-4f0f-8f0f-0f0f0f0f0f0f";
    const STALLED = "1e1e1e1e-1e1e-4e1e-8e1e-1e1e1e1e1e1e";
    const card = (page, sel) => page.locator(`#panel article${sel}`);
    const allArmed = (page) => page.waitForFunction(() => [...document.querySelectorAll("#panel button")].every((b) => !b.disabled), null, { timeout: 5000 });

    // Opened from a ring: the machine resolves the nonce, and its decision opens, first.
    const page = await s.open(opened, `?m=${info.host}&r=00112233445566778899aabbccddeeff`);
    // Watched from the page itself: when the cards show, and when a button first arms.
    await page.evaluate(() => {
      window.__arming = {};
      new MutationObserver(() => {
        const a = window.__arming;
        const buttons = [...document.querySelectorAll("#panel article button")];
        if (a.shown === undefined && buttons.length) ((a.shown = performance.now()), (a.disabled = buttons.every((b) => b.disabled)));
        if (a.shown !== undefined && a.armed === undefined && buttons.some((b) => !b.disabled)) a.armed = performance.now();
      }).observe(document.body, { subtree: true, childList: true, attributes: true, attributeFilter: ["disabled"] });
    });
    await page.waitForSelector(`#panel article[data-decision="${OPEN}"]`, { timeout: 60000 });
    assert.equal(await listedKey(info, "Telegram on iPhone"), added.config.approvalPins[0].fingerprint, "the unlock put it in the record");
    assert.equal(s.tg.native.auths, 3, "pairing's Face ID, the unlock's, and the retry's second");
    await allArmed(page);
    // Not armed before 800 ms: every button is disabled as the cards show, and arms 800 ms on.
    const arming = await page.evaluate(() => window.__arming);
    assert.equal(arming.disabled, true, "nothing is armed as it shows");
    // The observer sees the cards a moment after they are drawn, more so on a loaded machine.
    assert.ok(arming.armed - arming.shown >= 700, `armed ${arming.armed - arming.shown} ms after it showed`);
    assert.equal(await page.getAttribute("#panel article >> nth=0", "data-decision"), OPEN, "the ring's decision is first");
    assert.notEqual(await card(page, `[data-decision="${OPEN}"]`).getAttribute("data-ringed"), null);
    assert.equal(await page.textContent("nav .tab >> nth=0"), "Needs you · 7");

    // Each card renders.
    const open = await card(page, `[data-decision="${OPEN}"]`).innerText();
    assert.match(open, /Decision · github\.com\/acme\/storefront · studio/);
    assert.ok(open.includes('<img src=x onerror="window.pwned=1">Which payment provider for <b>checkout</b>?'), open);
    assert.match(open, /Asked 5 min ago by 0f0f0f0f/);
    assert.match(open, /Gruntas recommends b\. Adyen already settles the EU accounts\./);
    assert.match(open, /The agent suggests a\. Stripe has the SDK we already use\./);
    assert.match(open, /Answer in your own words/);
    assert.ok(open.includes("b: Adyen <i>EU</i>"), open);
    assert.match(await card(page, `[data-kind="override"]`).innerText(), /Rule answer · .* · studio[\s\S]*Retry the flaky payment test\?[\s\S]*Your rule answered: Retry[\s\S]*Override/);
    assert.match(await card(page, `[data-decision="${PROMPT}"]`).innerText(), /Permission · .* · studio[\s\S]*Bash wants to run[\s\S]*rm -rf node_modules[\s\S]*Deny[\s\S]*Allow with Face ID/);
    assert.match(await card(page, `[data-kind="failed"]`).innerText(), /List failed · studio[\s\S]*Migrate the orders table[\s\S]*Read the transcript[\s\S]*Message the session/);
    assert.match(await card(page, `[data-kind="stalled"]`).innerText(), /Waiting for you · studio[\s\S]*Which staging database should I migrate\?/);
    // Markup in a question, an option and a board stays text: no element was made from it, and nothing ran.
    assert.equal(await page.locator("#panel img, #panel b, #panel i, #panel script").count(), 0);
    assert.equal(await page.evaluate(() => window.pwned), undefined);

    // An answer, an own-words answer and an override reach the host.
    await card(page, `[data-decision="${SECOND}"]`).getByRole("button", { name: "b: new_checkout" }).click();
    await s.said(page, "Answered: new_checkout. The run carries on.");
    await card(page, `[data-decision="${OPEN}"]`).getByRole("button", { name: "Answer in your own words" }).click();
    await allArmed(page);
    await card(page, `[data-decision="${OPEN}"]`).locator("textarea").fill("Adyen, behind a flag");
    await card(page, `[data-decision="${OPEN}"]`).getByRole("button", { name: "Send" }).click();
    await s.said(page, "Answered: Adyen, behind a flag. The run carries on.");
    await card(page, `[data-kind="override"]`).getByRole("button", { name: "Override" }).click();
    await allArmed(page);
    await card(page, `[data-kind="override"]`).getByRole("button", { name: "b: Skip" }).click();
    await s.said(page, "Answered: Skip. The run carries on.");

    // A permission prompt denied in one tap, and another allowed with a second Face ID.
    const auths = s.tg.native.auths;
    await card(page, `[data-decision="${PROMPT}"]`).getByRole("button", { name: "Deny" }).click();
    await s.said(page, "Answered: Deny. The run carries on.");
    assert.equal(s.tg.native.auths, auths, "Deny takes no Face ID");
    await card(page, `[data-decision="${SECOND_PROMPT}"]`).getByRole("button", { name: "Allow with Face ID" }).click();
    await s.said(page, "Answered: Allow once. The run carries on.");
    assert.equal(s.tg.native.auths, auths + 1, "Allow took a second Face ID");

    // Sessions: Message, Interrupt, and a transcript page.
    await page.click("nav .tab >> text=Sessions");
    await allArmed(page);
    const working = card(page, `[data-session="${WORKING}"]`);
    assert.match(await working.innerText(), /Working · 0f0f0f0f[\s\S]*Wiring the <b>checkout<\/b> form/);
    await working.getByRole("button", { name: "Read" }).click();
    await page.waitForSelector(".transcript pre");
    assert.ok((await working.locator(".transcript pre").innerText()).includes("<script>alert(1)</script> is escaped"));
    await working.getByRole("button", { name: "Message" }).click();
    await allArmed(page);
    await working.locator("textarea").fill("Ship it after the tests pass");
    await working.getByRole("button", { name: "Send" }).click();
    await s.said(page, "Sent to the session.");
    await card(page, `[data-session="${STALLED}"]`).getByRole("button", { name: "Interrupt" }).click();
    await s.said(page, "Interrupted.");
    assert.equal(await page.locator("#panel script, #panel b").count(), 0);
    // What was answered stays answered: back on Needs you, only the failed list and the stalled session wait.
    await page.click("nav .tab >> nth=0");
    assert.equal(await page.textContent("nav .tab >> nth=0"), "Needs you · 2");
    assert.deepEqual(await page.locator("#panel article").evaluateAll((a) => a.map((x) => x.dataset.kind)), ["failed", "stalled"]);

    const heard = (await info.ask("heard")).heard;
    const decided = (id) => heard.find((c) => c.type === "decide" && c.decision === id);
    assert.deepEqual(decided(SECOND).choice, { option: "b" });
    assert.deepEqual(decided(OPEN).choice, { text: "Adyen, behind a flag" });
    assert.deepEqual(decided(RULED).choice, { option: "b" });
    assert.deepEqual(decided(PROMPT).choice, { option: "b" });
    assert.ok(!decided(PROMPT).approval, "a Deny carries no approval");
    assert.deepEqual(decided(SECOND_PROMPT).choice, { option: "a" });
    assert.match(decided(SECOND_PROMPT).approval?.signature ?? "", /^[0-9a-f]{128}$/, "the Allow carries the approval key's signature");
    assert.deepEqual(heard.find((c) => c.type === "message"), { type: "message", session: WORKING, text: "Ship it after the tests pass", origin: heard.find((c) => c.type === "message").origin });
    assert.ok(heard.some((c) => c.type === "interrupt" && c.session === STALLED));
    assert.ok(heard.some((c) => c.type === "read" && c.session === WORKING));
    assert.ok(heard.some((c) => c.type === "ring" && c.nonce === "00112233445566778899aabbccddeeff"));
    // Every command carries via: telegram, and the person as its origin.
    for (const c of heard.filter((c) => c.origin)) assert.deepEqual([c.origin.kind, c.origin.via], ["person", "telegram"], JSON.stringify(c));
    await page.close();

    // An unknown nonce opens Needs you, with nothing ringed.
    const unknown = await s.open(opened, `?m=${info.host}&r=ffffffffffffffffffffffffffffffff`);
    await unknown.waitForSelector("#panel article", { timeout: 60000 });
    assert.equal(await unknown.getAttribute("#panel", "data-tab"), "needs");
    assert.equal(await unknown.locator("[data-ringed]").count(), 0);
    await unknown.close();

    // At remote steer, reading a transcript is refused, naming the command that raises it.
    assert.equal((await info.ask("remote", { level: "steer" })).remote, "steer");
    const steer = await s.open(opened);
    await steer.waitForSelector("#panel article", { timeout: 60000 });
    await steer.click("nav .tab >> text=Sessions");
    await allArmed(steer);
    await card(steer, `[data-session="${WORKING}"]`).getByRole("button", { name: "Read" }).click();
    await s.said(steer, "studio doesn't take this from a phone. On studio, run gruntas remote full.");
    await steer.close();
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

// ------------------------------------------- the Gruntas tab (TG11)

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

test("the Gruntas tab talks to Gruntas, and approves its plans and rules with a second Face ID, which the machine checks", async () => {
  const info = await startWorld();
  let s;
  try {
    s = await telegramScenario(info, { asPerson: true });
    const started = await info.ask("telegram", { answers: "y|y" });
    const launch = `tgWebAppStartParam=${started.session}&tgWebAppPlatform=ios&tgWebAppVersion=9.6`;
    const pairing = await s.open(launch);
    await pairing.waitForSelector("#code", { state: "visible" });
    await pairing.fill("#code", started.code);
    await pairing.click("#pair");
    await s.said(pairing, "This phone is paired", 60000);
    const done = await info.ask("added");
    assert.ok(done.ok && done.config.remote === "full" && done.config.approvalPins?.length === 1, JSON.stringify(done.config));
    assert.equal(await listedKey(info, "Telegram on iPhone"), done.config.approvalPins[0].fingerprint, "the phone published its approval key");
    await pairing.close();

    // Opened again as a ring's Open opens it: no pairing session.
    const opened = "tgWebAppPlatform=ios&tgWebAppVersion=9.6";
    const page = await s.open(opened);
    await gruntasTab(page);
    await page.waitForSelector("#tell", { state: "visible", timeout: 30000 });
    const faceIds = () => s.tg.native.auths;
    let before = await until(info, (a) => a.on);
    const machine = "studio";

    // The person's request, and its reply, which links the plan it proposed.
    await page.fill("#tell", "Rerun the storefront's tests");
    await page.click("#send");
    await s.said(page, "I can do that: one message to the storefront session. Review the plan.");
    await page.click("#review-p1");
    await page.waitForSelector("#plan");
    const plan = await page.textContent("#plan");
    for (const line of ["Plan p1 · proposed just now", "Rerun the storefront's tests", `Message session 0f0f0f0f-0f0f-4f0f-8f0f-0f0f0f0f0f0f on ${machine}: “Do as the person asked: Rerun the storefront's tests”`, "Expires 30 min after approval. Each step runs once."]) assert.ok(plan.includes(line), `${line} in ${plan}`);

    // Approved with the second Face ID, and carried out on the machine, which checked it under the key it pinned.
    let auths = faceIds();
    await page.click("#approve");
    await s.said(page, `Approved: ${machine} carries out plan p1, each step once.`);
    assert.equal(faceIds(), auths + 1, "the approval took a second Face ID");
    await until(info, (a) => a.carried.includes("p1"));

    // A step-up never completes without the second authenticate: a Face ID that fails writes nothing.
    s.tg.native.granted = false;
    await page.click("#accept-q1");
    await s.said(page, "It didn't go through: Face ID didn't open your keys.");
    s.tg.native.granted = true;
    await sleep(1500);
    assert.deepEqual((await info.ask("assistant")).rules, []);
    // A rule accepted, then deleted.
    auths = faceIds();
    await page.click("#accept-q1");
    await s.said(page, "accepted: Merge a patch bump of a dependency once its checks pass.");
    const accepted = await until(info, (a) => a.rules.length === 1);
    await page.click(`#delete-${accepted.rules[0]}`);
    await s.said(page, `Rule ${accepted.rules[0]} deleted`);
    await until(info, (a) => a.rules.length === 0);
    assert.equal(faceIds(), auths + 2);

    // A brief asked for shows the brief.
    await page.fill("#tell", "Give me the brief");
    await page.click("#send");
    await s.said(page, "Your brief: 4 answered by your rules overnight, 2 waiting on you.");

    // The lease, due: renewed with a Face ID.
    await page.waitForSelector("#renewal");
    assert.match(await page.textContent("#renewal"), new RegExp(`^The assistant has been on since .+ on ${machine}\\. Keep it on for 30 more days\\?$`));
    auths = faceIds();
    await page.click("#renew");
    await s.said(page, "Renewed: the assistant stays on for 30 more days.");
    await until(info, (a) => Date.parse(a.lapses) > Date.parse(before.lapses) + 20 * 86400_000);
    // Resume, from a cap pause, with a Face ID.
    assert.ok((await page.textContent("#paused")).startsWith("Gruntas is paused since"));
    await page.click("#resume");
    await s.said(page, "Resumed: Gruntas runs again today.");
    await until(info, (a) => a.resumedAt !== null);
    assert.equal(faceIds(), auths + 2);

    // Focus and the times: the daily unlock's, no Face ID.
    auths = faceIds();
    await page.fill("#focus", "Ship the storefront");
    await page.click("#save-focus");
    await s.said(page, "Focus: Ship the storefront");
    await page.fill("#brief-at", "07:30");
    await page.fill("#wrap-at", "18:30");
    await page.click("#save-times");
    await s.said(page, "The brief at 07:30, the wrap at 18:30.");
    await until(info, (a) => a.focus === "Ship the storefront" && a.briefAt === "07:30" && a.wrapAt === "18:30");
    assert.equal(faceIds(), auths);

    // The ledger: what Gruntas did, the plan's step among it.
    await page.click("#ledger-show");
    await page.waitForFunction(() => document.getElementById("ledger")?.textContent.includes("assistant_plan_step"));

    // Ring preferences, kept by the registry.
    await page.waitForSelector("#ring-stalled");
    await page.uncheck("#ring-stalled");
    await page.fill("#budget", "4");
    await page.click("#save-rings");
    await s.said(page, "Ring preferences saved.");

    // A setting lowered, and the tab saying which machine needs gruntas remote full.
    await page.selectOption("#lower-setting", "remote");
    await page.selectOption("#lower-value", "steer");
    await page.click("#lower");
    await s.said(page, `On ${machine}, remote is steer now.`);
    await until(info, (a) => a.remote === "steer");
    const refusal = `${machine} doesn't take this from a phone. On ${machine}, run gruntas remote full.`;
    await page.waitForFunction((t) => document.getElementById("remote-too-low")?.textContent === t, refusal, { timeout: 30000 });
    await page.fill("#tell", "Rerun them once more");
    await page.click("#send");
    await page.waitForFunction((t) => document.getElementById("talk-log")?.textContent.endsWith(t), refusal, { timeout: 30000 });
    // A step-up the machine would not count asks no Face ID, and says why.
    auths = faceIds();
    await page.click("#renew");
    await page.waitForFunction((t) => document.getElementById("gruntas-said")?.textContent === `It didn't go through: ${t}`, refusal, { timeout: 30000 });
    assert.equal(faceIds(), auths);

    // Off.
    await page.click("#off");
    await s.said(page, "Gruntas is off.");
    await until(info, (a) => !a.on);
    await page.close();

    // Opened again: the preferences as saved; the phone's own approval key under Settings.
    const again = await s.open(opened);
    await gruntasTab(again);
    await again.waitForSelector("#ring-stalled");
    assert.equal(await again.isChecked("#ring-stalled"), false);
    assert.equal(await again.inputValue("#budget"), "4");
    assert.match(await again.textContent("#fingerprint"), /^Approval key \S+/);
    assert.deepEqual(s.errors, []);
  } finally {
    info.quit();
    await s?.close();
  }
});

// TC07's acceptance tests (the chat-first Telegram spec, D4, D10, D22),
// landed pending by TC01 for TC07 to fill in with the fake Telegram bridge.
test.todo("TC07: a plan ring's \"Approve with Face ID\" opens Confirm on that plan; one Face ID approves it and the chat shows \"Answered: approved.\"");
test.todo("TC07: a decision not marked reversible is answered from Confirm at remote answer");
test.todo("TC07: \"Deny\" on a permission prompt denies it in one tap");
test.todo("TC07: the tabs are gone: Confirm, Settings and Pairing are the three screens, and an older machine's ring opens Confirm naming the machine and `gruntas upgrade`");
