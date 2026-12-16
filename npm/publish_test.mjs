// Tests for npm/publish.mjs: which credentials it publishes with, and that it
// refuses to publish with none. A fake `npm` on PATH records each call, so
// nothing reaches the registry.
//
//   node --test npm/publish_test.mjs

import { spawn, spawnSync } from "node:child_process";
import http from "node:http";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { test } from "node:test";
import assert from "node:assert/strict";
import { fileURLToPath } from "node:url";

const script = path.join(path.dirname(fileURLToPath(import.meta.url)), "publish.mjs");

// `npm --version` answers FAKE_NPM_VERSION, `npm view` finds only what
// FAKE_NPM_PUBLISHED lists (name@version, space-separated), `npm whoami` exits
// FAKE_NPM_WHOAMI_STATUS and `npm publish` exits FAKE_NPM_PUBLISH_STATUS.
// Every call is logged.
const FAKE_NPM = `#!/bin/sh
echo "$*" >> "$FAKE_NPM_LOG"
case "$1" in
  --version) echo "$FAKE_NPM_VERSION" ;;
  view)
    case " $FAKE_NPM_PUBLISHED " in
      *" $2 "*) echo "\${2##*@}" ;;
      *) exit 1 ;;
    esac ;;
  whoami) exit "\${FAKE_NPM_WHOAMI_STATUS:-0}" ;;
  publish) exit "\${FAKE_NPM_PUBLISH_STATUS:-0}" ;;
esac
`;

const CLI_ONLY = [{ name: "@gruntas/cli", dir: "cli" }];

// Runs publish.mjs against a fake npm. `run` waits for it synchronously;
// `runAsync` lets this process serve HTTP to it meanwhile.
function run(opts) {
  const { work, log, argv, env } = setUp(opts);
  const ran = spawnSync(process.execPath, argv, { encoding: "utf8", env });
  return finish(work, log, ran);
}

function runAsync(opts) {
  const { work, log, argv, env } = setUp(opts);
  return new Promise((resolve) => {
    const child = spawn(process.execPath, argv, { env });
    let stdout = "", stderr = "";
    child.stdout.on("data", (d) => (stdout += d));
    child.stderr.on("data", (d) => (stderr += d));
    child.on("close", (status) => resolve(finish(work, log, { status, stdout, stderr })));
  });
}

function finish(work, log, ran) {
  const calls = fs.existsSync(log) ? fs.readFileSync(log, "utf8").trim().split("\n") : [];
  fs.rmSync(work, { recursive: true, force: true });
  return { ...ran, calls, publishes: calls.filter((c) => c.startsWith("publish")) };
}

function setUp({ env = {}, args = [], packages = CLI_ONLY } = {}) {
  const work = fs.mkdtempSync(path.join(os.tmpdir(), "publish-test-"));
  const bin = path.join(work, "bin");
  const staged = path.join(work, "npm");
  fs.mkdirSync(bin);
  for (const p of packages) fs.mkdirSync(path.join(staged, p.dir), { recursive: true });
  fs.writeFileSync(path.join(bin, "npm"), FAKE_NPM, { mode: 0o755 });
  fs.writeFileSync(
    path.join(staged, "manifest.json"),
    JSON.stringify({ version: "2026.11.0", prerelease: false, packages }),
  );
  const log = path.join(work, "npm.log");

  const base = { ...process.env };
  for (const name of [
    "NODE_AUTH_TOKEN", "NPM_TOKEN", "ACTIONS_ID_TOKEN_REQUEST_URL", "ACTIONS_ID_TOKEN_REQUEST_TOKEN",
    "GITHUB_ACTIONS", "NPM_CONFIG_PROVENANCE",
  ]) delete base[name];

  return {
    work,
    log,
    argv: [script, "--dir", staged, ...args],
    env: {
      ...base,
      PATH: bin + path.delimiter + process.env.PATH,
      FAKE_NPM_LOG: log,
      FAKE_NPM_VERSION: "11.21.3",
      ...env,
    },
  };
}

const OIDC = {
  ACTIONS_ID_TOKEN_REQUEST_URL: "https://token.actions.example/request",
  ACTIONS_ID_TOKEN_REQUEST_TOKEN: "request-token",
};

test("a token publishes with it, with provenance when there is an OIDC token", () => {
  const ran = run({ env: { NODE_AUTH_TOKEN: "npm_secret", ...OIDC } });
  assert.equal(ran.status, 0, ran.stderr);
  assert.match(ran.stdout, /publishing with token/);
  assert.deepEqual(ran.publishes, ["publish --access public --tag latest --provenance"]);
});

test("NPM_TOKEN counts as a token too", () => {
  const ran = run({ env: { NPM_TOKEN: "npm_secret" } });
  assert.equal(ran.status, 0, ran.stderr);
  assert.match(ran.stdout, /publishing with token/);
  assert.deepEqual(ran.publishes, ["publish --access public --tag latest"]);
});

test("without a token it publishes through OIDC, with provenance", () => {
  const ran = run({ env: OIDC });
  assert.equal(ran.status, 0, ran.stderr);
  assert.match(ran.stdout, /publishing with trusted publishing \(OIDC\)/);
  assert.deepEqual(ran.publishes, ["publish --access public --tag latest --provenance"]);
});

test("OIDC with an npm too old for trusted publishing fails before publishing", () => {
  const ran = run({ env: { ...OIDC, FAKE_NPM_VERSION: "10.9.2" } });
  assert.equal(ran.status, 1);
  assert.match(ran.stderr, /npm 10\.9\.2 cannot publish through OIDC/);
  assert.deepEqual(ran.publishes, []);
});

test("an OIDC publish npm rejects fails and names the trusted publisher", () => {
  const ran = run({ env: { ...OIDC, FAKE_NPM_PUBLISH_STATUS: "1" } });
  assert.equal(ran.status, 1);
  assert.match(ran.stderr, /npm publish failed for @gruntas\/cli@2026\.11\.0/);
  assert.match(ran.stderr, /trusted publisher on @gruntas\/cli/);
});

test("neither a token nor OIDC fails loudly instead of skipping", () => {
  const ran = run();
  assert.equal(ran.status, 1);
  assert.match(ran.stderr, /no way to publish 2026\.11\.0/);
  assert.deepEqual(ran.publishes, []);
});

test("a dry run needs no credentials", () => {
  const ran = run({ args: ["--dry-run"] });
  assert.equal(ran.status, 0, ran.stderr);
  assert.deepEqual(ran.publishes, ["publish --access public --tag latest --dry-run"]);
});

test("a package the build holds back is not published, and the run says why", () => {
  const packages = [...CLI_ONLY, { name: "@gruntas/pi", dir: "pi", held: "no trusted publisher yet" }];
  const ran = run({ env: OIDC, packages });
  assert.equal(ran.status, 0, ran.stderr);
  assert.deepEqual(ran.publishes, ["publish --access public --tag latest --provenance"]);
  assert.match(ran.stdout, /@gruntas\/pi@2026\.11\.0 is held back: no trusted publisher yet/);
  assert.match(ran.stdout, /published 1 npm packages/);
});

const ALL = [
  { name: "@gruntas/cli-linux-x64", dir: "cli-linux-x64" },
  { name: "@gruntas/cli", dir: "cli" },
  { name: "@gruntas/mcp", dir: "mcp" },
];

test("a re-run of a half-published release publishes only the packages npm lacks", () => {
  const ran = run({
    env: { ...OIDC, FAKE_NPM_PUBLISHED: "@gruntas/cli-linux-x64@2026.11.0 @gruntas/cli@2026.11.0" },
    packages: ALL,
  });
  assert.equal(ran.status, 0, ran.stderr);
  assert.match(ran.stdout, /@gruntas\/cli-linux-x64@2026\.11\.0 is already published, skipping/);
  assert.match(ran.stdout, /@gruntas\/cli@2026\.11\.0 is already published, skipping/);
  assert.match(ran.stdout, /publishing @gruntas\/mcp@2026\.11\.0/);
  assert.deepEqual(ran.publishes, ["publish --access public --tag latest --provenance"]);
});

// GitHub's OIDC token endpoint and npm's token exchange in one: the exchange
// succeeds for the packages in `trusted` only, as npm's does for packages whose
// trusted publisher names the workflow. Its audience is the registry's host,
// here 127.0.0.1.
async function fakeOidc(trusted) {
  const server = http.createServer((req, res) => {
    const url = new URL(req.url, "http://x");
    if (url.pathname === "/token") {
      const ok = url.searchParams.get("audience") === "npm:127.0.0.1" &&
        req.headers.authorization === "Bearer request-token";
      res.writeHead(ok ? 200 : 403).end(JSON.stringify({ value: "id-token" }));
      return;
    }
    // npm's escaped form, @scope%2fname: an unescaped slash matches nothing.
    const name = url.pathname.replace("/-/npm/v1/oidc/token/exchange/package/", "").replace("%2f", "/");
    const ok = req.method === "POST" && req.headers.authorization === "Bearer id-token" && trusted.includes(name);
    res.writeHead(ok ? 201 : 404).end(JSON.stringify({ token: "short-lived" }));
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  const base = "http://127.0.0.1:" + server.address().port;
  return {
    server,
    env: {
      ACTIONS_ID_TOKEN_REQUEST_URL: base + "/token?api-version=2.0",
      ACTIONS_ID_TOKEN_REQUEST_TOKEN: "request-token",
      NPM_CONFIG_REGISTRY: base + "/",
    },
  };
}

test("--check fails before anything is published when npm rejects the token and a package has no trusted publisher", async () => {
  const oidc = await fakeOidc(["@gruntas/cli-linux-x64"]);
  try {
    const ran = await runAsync({
      env: { ...oidc.env, NODE_AUTH_TOKEN: "npm_expired", FAKE_NPM_WHOAMI_STATUS: "1" },
      args: ["--check"],
      packages: ALL,
    });
    assert.equal(ran.status, 1);
    assert.match(ran.stderr, /npm would refuse @gruntas\/cli, @gruntas\/mcp at 2026\.11\.0/);
    assert.match(ran.stderr, /npm whoami rejects the token/);
    assert.deepEqual(ran.publishes, []);
  } finally {
    oidc.server.close();
  }
});

test("--check passes when every package has a trusted publisher, whatever the token", async () => {
  const oidc = await fakeOidc(ALL.map((p) => p.name));
  try {
    const ran = await runAsync({
      env: { ...oidc.env, NODE_AUTH_TOKEN: "npm_expired", FAKE_NPM_WHOAMI_STATUS: "1" },
      args: ["--check"],
      packages: ALL,
    });
    assert.equal(ran.status, 0, ran.stderr);
    assert.match(ran.stdout, /npm will take 3 packages/);
    assert.deepEqual(ran.publishes, []);
  } finally {
    oidc.server.close();
  }
});

test("--check passes on a token npm accepts, and only asks about packages still to publish", async () => {
  const oidc = await fakeOidc([]);
  try {
    const ran = await runAsync({
      env: { ...oidc.env, NODE_AUTH_TOKEN: "npm_secret", FAKE_NPM_PUBLISHED: "@gruntas/cli@2026.11.0" },
      args: ["--check"],
      packages: ALL,
    });
    assert.equal(ran.status, 0, ran.stderr);
    assert.match(ran.stdout, /npm will take 2 packages/);
    assert.deepEqual(ran.publishes, []);
  } finally {
    oidc.server.close();
  }
});

test("--check without a token fails when a package has no trusted publisher", async () => {
  const oidc = await fakeOidc(["@gruntas/cli"]);
  try {
    const ran = await runAsync({ env: oidc.env, args: ["--check"], packages: ALL });
    assert.equal(ran.status, 1);
    assert.match(ran.stderr, /npm would refuse @gruntas\/cli-linux-x64, @gruntas\/mcp/);
    assert.match(ran.stderr, /there is no token/);
    assert.ok(!ran.calls.includes("whoami"), "no token, so nothing to ask npm about");
  } finally {
    oidc.server.close();
  }
});
