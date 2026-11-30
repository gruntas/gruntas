// The key frame and the confirmation popup in a real browser (BRD-4, D11):
// the built site served with _headers.development applied as Cloudflare
// Pages applies it, at keys.gruntas.localhost, beside a stand-in dashboard
// at app.gruntas.localhost and a stranger at evil.gruntas.localhost on the
// same port. Under the site's own CSP and Trusted Types the frame reaches
// the worker and answers the app, and only the app; the popup reaches the
// worker and cannot be framed. (The frame's and the gate's rules
// themselves are src/**/*.test.ts's, against a worker double.)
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
const dist = join(here, "../dist");
const types = { ".html": "text/html; charset=utf-8", ".js": "text/javascript; charset=utf-8", ".css": "text/css; charset=utf-8" };

/** _headers' rules: `/*`, then the path's own rule, detaching (`! Name`) before setting. */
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
const page = (body) => `<!doctype html><meta charset="utf-8"><title>page</title>${body}`;

before(async () => {
  server = createServer((req, res) => {
    const host = (req.headers.host ?? "").split(":")[0];
    const url = new URL(req.url, "http://x");
    if (host !== "keys.gruntas.localhost") {
      // The dashboard, and a stranger: the same page, embedding the key origin.
      const src = url.searchParams.get("frame") ?? "/frame.html";
      return res.writeHead(200, { "content-type": types[".html"] }).end(page(`<iframe id="f" src="http://keys.gruntas.localhost:${port}${src}"></iframe>`));
    }
    if (url.pathname === "/favicon.ico") return res.writeHead(204).end();
    const path = normalize(url.pathname).replace(/^\/+/, "");
    const file = path.startsWith("..") ? undefined : join(dist, path);
    if (!file || !existsSync(file) || !statSync(file).isFile()) return res.writeHead(404).end();
    res.writeHead(200, { "content-type": types[extname(file)] ?? "application/octet-stream", ...headersFor(url.pathname) }).end(readFileSync(file));
  });
  await new Promise((r) => server.listen(0, "127.0.0.1", r));
  port = server.address().port;
});
after(() => server.close());

let context;
let profile;
before(async () => {
  profile = mkdtempSync(join(tmpdir(), "gruntas-frame-"));
  context = await chromium.launchPersistentContext(profile, {
    headless: true,
    executablePath: process.env.CHROME || undefined,
    args: ["--no-proxy-server", "--host-resolver-rules=MAP *.localhost 127.0.0.1"],
  });
});
after(async () => {
  await context?.close();
  rmSync(profile, { recursive: true, force: true });
});

/** A tab at `origin`'s page with the key frame in it; its connect to the frame, and what came back in `ms`. */
async function connectFrom(origin, ms = 3000) {
  const tab = await context.newPage();
  const errors = [];
  tab.on("console", (m) => m.type() === "error" && errors.push(m.text()));
  await tab.goto(`${origin}/`);
  await tab.waitForFunction(() => document.getElementById("f")?.contentWindow);
  await tab.waitForTimeout(300);
  const received = await tab.evaluate(
    ([keys, ms]) =>
      new Promise((resolve) => {
        const { port1, port2 } = new MessageChannel();
        const got = [];
        port1.onmessage = ({ data }) => {
          got.push(data);
          if (data.kind === "ready") port1.postMessage({ id: "a", op: "signRequest", method: "POST", target: "/v1/users/u/devices" });
          else resolve(got);
        };
        document.getElementById("f").contentWindow.postMessage({ channel: "gruntas/key-frame", version: 1 }, keys, [port2]);
        setTimeout(() => resolve(got), ms);
      }),
    [`http://keys.gruntas.localhost:${port}`, ms],
  );
  await tab.close();
  return { received, errors };
}

test("in Chromium, under the site's CSP and Trusted Types, the key frame answers the app origin and no other", async () => {
  const app = await connectFrom(`http://app.gruntas.localhost:${port}`);
  assert.equal(app.received[0]?.kind, "ready", JSON.stringify(app));
  assert.equal(app.received[0].status.locked, true);
  assert.equal(app.received[1]?.id, "a");
  assert.equal(app.received[1].error.code, "refused");
  assert.deepEqual(app.errors, []);

  // A stranger can't even embed it (frame-ancestors); if it could, the frame would not answer.
  const evil = await connectFrom(`http://evil.gruntas.localhost:${port}`, 1500);
  assert.deepEqual(evil.received, []);
});

test("in Chromium, the popup reaches the worker on its own, and can't be framed", async () => {
  const tab = await context.newPage();
  const errors = [];
  tab.on("console", (m) => m.type() === "error" && errors.push(m.text()));
  await tab.goto(`http://keys.gruntas.localhost:${port}/confirm.html#${"ab".repeat(16)}`);
  await tab.waitForFunction(() => document.getElementById("heading").textContent !== "Loading…");
  assert.equal(await tab.textContent("#heading"), "This confirmation is over. Send it again from Gruntas.");
  assert.deepEqual(errors, []);
  await tab.close();

  // The dashboard tries to frame the popup: the browser refuses it, so no popup script runs in it.
  const app = await context.newPage();
  await app.goto(`http://app.gruntas.localhost:${port}/?frame=${encodeURIComponent(`/confirm.html#${"ab".repeat(16)}`)}`);
  await app.waitForTimeout(800);
  const framed = app.frames().find((f) => f.url().includes("/confirm"));
  const ran = framed ? await framed.evaluate(() => document.getElementById("heading")?.textContent ?? null).catch(() => null) : null;
  assert.equal(ran, null);
  await app.close();
});
