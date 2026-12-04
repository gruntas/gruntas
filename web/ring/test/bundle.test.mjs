// R-TG-1: the release's relay bundle, as scripts/ring_relay.sh writes it:
// its SHA-256 file names the archive's own hash, the archive holds the built
// worker and its wrangler.toml and nothing else, the worker is the source
// with its types erased, and two builds are the same bytes.

import { test } from "node:test";
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../../../", import.meta.url));

function build(out) {
  execFileSync(join(root, "scripts/ring_relay.sh"), ["0.0.0-test"], {
    env: { ...process.env, RING_OUT: out, SOURCE_DATE_EPOCH: "1700000000" },
    stdio: "pipe",
  });
  return readFileSync(join(out, "gruntas-ring_0.0.0-test.tar.gz"));
}

/** The archive is GNU tar's form; off CI, a machine without it (macOS without gtar) skips. */
function gnuTar() {
  for (const t of ["gtar", "tar"]) {
    try {
      if (execFileSync(t, ["--version"], { encoding: "utf8", stdio: ["ignore", "pipe", "ignore"] }).includes("GNU tar")) return true;
    } catch {}
  }
  return false;
}
const skip = !gnuTar() && !process.env.CI ? "no GNU tar here (CI has it)" : false;

test("the bundle's SHA-256 file matches the bundle, and the bundle is the relay", { skip }, async () => {
  const a = mkdtempSync(join(tmpdir(), "ring-a-"));
  const b = mkdtempSync(join(tmpdir(), "ring-b-"));
  try {
    const bytes = build(a);
    const sha = createHash("sha256").update(bytes).digest("hex");
    assert.equal(readFileSync(join(a, "gruntas-ring_0.0.0-test.tar.gz.sha256"), "utf8"), `${sha}  gruntas-ring_0.0.0-test.tar.gz\n`);
    assert.ok(build(b).equals(bytes), "two builds differ");

    const list = execFileSync("tar", ["-tzf", join(a, "gruntas-ring_0.0.0-test.tar.gz")], { encoding: "utf8" });
    assert.deepEqual(list.trim().split("\n"), ["worker.js", "wrangler.toml"]);
    const worker = execFileSync("tar", ["-xzOf", join(a, "gruntas-ring_0.0.0-test.tar.gz"), "worker.js"], { encoding: "utf8" });
    const source = readFileSync(join(root, "web/ring/src/relay.ts"), "utf8");
    assert.equal(worker.length, source.length, "erasing types moves no character");
    assert.match(worker, /export class ChatLimiter/);
    assert.match(worker, /export default \{/);

    // The built worker runs as the source does: a ring with a bad bearer is refused.
    const mod = await import(`data:text/javascript;base64,${Buffer.from(worker).toString("base64")}`);
    const env = { BOT_TOKEN: "t".repeat(40), RING_SECRET: "r".repeat(40), WEBHOOK_SECRET: "w".repeat(40), LIMITER: null };
    const res = await mod.default.fetch(new Request("https://ring.example/ring", { method: "POST", body: "{}", headers: { authorization: "Bearer x" } }), env);
    assert.equal(res.status, 401);
  } finally {
    rmSync(a, { recursive: true, force: true });
    rmSync(b, { recursive: true, force: true });
  }
});
