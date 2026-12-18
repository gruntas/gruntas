// D11: the key origin's headers, as the release ships them for production
// (_headers) and development (_headers.development).

import { test } from "node:test";
import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

/** Cloudflare Pages' _headers: a path at the line's start, then indented `Name: value` or `! Name` lines. */
function parse(file: string): Map<string, { set: Map<string, string>; detach: Set<string> }> {
  const rules = new Map<string, { set: Map<string, string>; detach: Set<string> }>();
  let current: { set: Map<string, string>; detach: Set<string> } | null = null;
  for (const line of readFileSync(new URL(`../${file}`, import.meta.url), "utf8").split("\n")) {
    if (line.trim() === "" || line.startsWith("#")) continue;
    if (!/^\s/.test(line)) {
      current = { set: new Map(), detach: new Set() };
      assert.ok(!rules.has(line.trim()), `${line} twice`);
      rules.set(line.trim(), current);
      continue;
    }
    assert.ok(current, `a header before any path in ${file}`);
    const l = line.trim();
    if (l.startsWith("!")) current.detach.add(l.slice(1).trim().toLowerCase());
    else {
      const i = l.indexOf(":");
      assert.ok(i > 0, l);
      assert.ok(!current.set.has(l.slice(0, i).toLowerCase()), `${l} twice`);
      current.set.set(l.slice(0, i).toLowerCase(), l.slice(i + 1).trim());
    }
  }
  return rules;
}

/** The headers a path gets: `/*`'s, then its own rule's (exact, or a `/dir/*` splat) detaching and setting. */
function headersFor(rules: ReturnType<typeof parse>, path: string): Map<string, string> {
  const all = new Map(rules.get("/*")!.set);
  const own = rules.get(path) ?? [...rules].find(([rule]) => rule !== "/*" && rule.endsWith("/*") && path.startsWith(rule.slice(0, -1)))?.[1];
  if (own) {
    for (const d of own.detach) all.delete(d);
    for (const [k, v] of own.set) all.set(k, v);
  }
  return all;
}

function csp(value: string | undefined): Map<string, string> {
  assert.ok(value, "a Content-Security-Policy");
  return new Map(value.split(";").map((d) => d.trim()).filter(Boolean).map((d) => [d.split(/\s+/)[0]!, d.split(/\s+/).slice(1).join(" ")]));
}

const files = [
  { file: "_headers", ancestors: "https://app.gruntas.com", api: "https://api.gruntas.com" },
  { file: "_headers.development", ancestors: "https://app.gruntas.localhost:* http://app.gruntas.localhost:*", api: "https://api.gruntas.localhost" },
];

for (const { file, ancestors, api } of files) {
  // The app origin(s) the frame answers, which /add's session calls go to (first.ts).
  const app = ancestors;
  test(`${file} carries every header D11 lists`, () => {
    const rules = parse(file);
    assert.deepEqual([...rules.keys()].sort(), ["/*", "/add", "/add.html", "/frame", "/frame.html", "/inbox", "/inbox.html", "/pair", "/pair.html", "/restore", "/restore.html", "/tg/*"]);
    const strict = (p: Map<string, string>) => {
      assert.equal(p.get("default-src"), "'none'");
      assert.equal(p.get("script-src"), "'self' 'wasm-unsafe-eval'", "no inline script");
      assert.equal(p.get("connect-src"), "'none'");
      assert.equal(p.get("require-trusted-types-for"), "'script'");
      assert.equal(p.get("trusted-types"), "keys-worker", "one policy: the worker's URL");
      assert.equal(p.get("base-uri"), "'none'");
      for (const v of p.values()) assert.ok(!/unsafe-inline|(?<!wasm-)unsafe-eval|\*|data:|blob:/.test(v.replace(/:\*/g, "")), v);
    };
    // Every top-level page: the confirmation popup, the pairing page, and any other path.
    for (const path of ["/confirm", "/confirm.html", "/", "/worker.js", "/tg-worker.js", "/tg", "/anything"]) {
      const h = headersFor(rules, path);
      const p = csp(h.get("content-security-policy"));
      strict(p);
      assert.equal(p.get("frame-ancestors"), "'none'", path);
      assert.equal(h.get("cross-origin-opener-policy"), "same-origin", path);
      assert.equal(h.get("origin-agent-cluster"), "?1", path);
    }
    // The key frame: embeddable by the app origin only.
    for (const path of ["/frame", "/frame.html"]) {
      const h = headersFor(rules, path);
      const p = csp(h.get("content-security-policy"));
      strict(p);
      assert.equal(p.get("frame-ancestors"), ancestors, path);
      assert.equal(h.get("origin-agent-cluster"), "?1", path);
      assert.ok(rules.get(path)!.detach.has("content-security-policy"), "the frame replaces the CSP rather than adding a second one");
      assert.match(h.get("permissions-policy") ?? "", /publickey-credentials-get=\(self\)/);
    }
  });

  // The Telegram spec, D5, R-TG-2: the Mini App's page talks to the
  // registry's API and nothing else; everything else stays as it was.
  // The onboarding-link spec, D7, D8: /add's CSP and network rules are /inbox's,
  // but for the app origin beside the API, for a first-ever machine's session
  // calls (D12), on the dashboard's cookie; D11: /pair's are /inbox's, for the
  // restore blob's one PUT; D25: and /restore's, for the blob's keyless read
  // and the restoring browser's signed reads.
  test(`${file} gives /tg/, /inbox, /pair and /restore connect-src the registry's API alone, and /add the API and the app origin`, () => {
    const rules = parse(file);
    for (const path of ["/tg/", "/tg/index.html", "/inbox", "/inbox.html", "/add", "/add.html", "/pair", "/pair.html", "/restore", "/restore.html"]) {
      const h = headersFor(rules, path);
      const p = csp(h.get("content-security-policy"));
      assert.equal(p.get("connect-src"), path.startsWith("/add") ? `${api} ${app}` : api, path);
      assert.equal(p.get("frame-ancestors"), "'none'", path);
      assert.equal(p.get("default-src"), "'none'");
      assert.equal(p.get("script-src"), "'self' 'wasm-unsafe-eval'", "no inline script");
      assert.equal(p.get("worker-src"), "'self'");
      assert.equal(p.get("require-trusted-types-for"), "'script'");
      assert.equal(p.get("trusted-types"), "keys-worker");
      assert.equal(h.get("cross-origin-opener-policy"), "same-origin", path);
      assert.ok((rules.get(path) ?? rules.get("/tg/*"))!.detach.has("content-security-policy"), `${path} replaces the CSP rather than adding a second one`);
      assert.equal(h.get("origin-agent-cluster"), "?1", path);
      assert.equal(h.get("x-content-type-options"), "nosniff", path);
      assert.equal(h.get("referrer-policy"), "no-referrer", path);
      // Development's app origin is on any port, as the frame's ancestors are; nothing else is a wildcard.
      for (const v of p.values()) assert.ok(!/unsafe-inline|(?<!wasm-)unsafe-eval|\*|data:|blob:/.test(v.replace(/:\*/g, "")), v);
    }
    // The Mini App's fonts, its own (the chat-first spec's design); no other page loads any.
    for (const path of ["/tg/", "/tg/index.html"]) assert.equal(csp(headersFor(rules, path).get("content-security-policy")).get("font-src"), "'self'", path);
    for (const path of ["/inbox", "/add", "/frame", "/pair", "/restore", "/confirm"]) assert.equal(csp(headersFor(rules, path).get("content-security-policy")).get("font-src"), undefined, path);
    // /add's headers are /inbox's, header for header, but for the app origin in its connect-src.
    const appless = (h: Map<string, string>) => new Map([...h].map(([k, v]) => [k, k === "content-security-policy" ? v.replace(`connect-src ${api} ${app};`, `connect-src ${api};`) : v]));
    assert.deepEqual(appless(headersFor(rules, "/add")), headersFor(rules, "/inbox"));
    assert.deepEqual(appless(headersFor(rules, "/add.html")), headersFor(rules, "/inbox.html"));
    assert.deepEqual(headersFor(rules, "/pair"), headersFor(rules, "/inbox"));
    assert.deepEqual(headersFor(rules, "/pair.html"), headersFor(rules, "/inbox.html"));
    // /restore's are /pair's, header for header.
    assert.deepEqual(headersFor(rules, "/restore"), headersFor(rules, "/pair"));
    assert.deepEqual(headersFor(rules, "/restore.html"), headersFor(rules, "/pair.html"));
    // The key frame, the workers and every other page keep connect-src 'none'.
    for (const path of ["/frame", "/frame.html", "/worker.js", "/inbox.js", "/add.js", "/pair.js", "/restore.js", "/unlock"]) assert.equal(csp(headersFor(rules, path).get("content-security-policy")).get("connect-src"), "'none'", path);
  });
}

// R-TG-2: no script from any other origin, anywhere on the key origin, and
// telegram.org's own script never.
test("every page loads its scripts from the key origin itself", () => {
  const src = fileURLToPath(new URL(".", import.meta.url));
  const files = readdirSync(src, { recursive: true, withFileTypes: true }).filter((d) => d.isFile() && /\.(html|ts)$/.test(d.name));
  let pages = 0;
  for (const d of files) {
    const text = readFileSync(join(d.parentPath, d.name), "utf8");
    if (!d.name.endsWith(".test.ts")) assert.ok(!/["'`](?:https?:)?\/\/[^"'`\n]*telegram\.org|["'`][^"'`\n]*telegram-web-app\.js/.test(text), `${d.name} loads telegram.org's script`);
    if (!d.name.endsWith(".html")) continue;
    pages++;
    for (const m of text.matchAll(/<(script|link|img|iframe)\b[^>]*>/gi)) {
      const tag = m[0];
      assert.ok(!/<script\b(?![^>]*\bsrc=)/i.test(tag), `${d.name}: an inline script`);
      for (const [, url] of tag.matchAll(/\b(?:src|href)="([^"]*)"/g)) assert.match(url!, /^\/(?!\/)/, `${d.name}: ${url} is not on the key origin`);
    }
  }
  assert.ok(pages >= 5, "the pages were found");
});
