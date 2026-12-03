// The Telegram spec, D5, TG10: no Telegram bridge code runs on /inbox. The
// desktop inbox's page reaches nothing under src/tg/, however deep its
// imports go, so the bundle esbuild makes of it holds none of it.

import { test } from "node:test";
import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const src = resolve(dirname(fileURLToPath(import.meta.url)), "..");

/** Every file under src/ that `entry` imports, directly or not (type-only imports too). */
function reached(entry: string): Set<string> {
  const seen = new Set<string>();
  const walk = (file: string) => {
    if (seen.has(file)) return;
    seen.add(file);
    for (const [, spec] of readFileSync(file, "utf8").matchAll(/^\s*(?:import|export)\b[^;]*?\bfrom\s+"(\.[^"]+)"/gms)) {
      const base = resolve(dirname(file), spec!);
      // The module's declarations, outside the site, hold no code of its.
      if (!base.startsWith(src + "/")) continue;
      const found = [base, `${base}.ts`].find((f) => f.endsWith(".ts") && existsSync(f));
      assert.ok(found, `${file} imports ${spec}, which isn't there`);
      walk(found);
    }
  };
  walk(entry);
  return seen;
}

test("/inbox's page imports no Telegram bridge code", () => {
  const files = reached(join(src, "inbox/main.ts"));
  assert.ok(files.has(join(src, "inbox/inbox.ts")) && files.has(join(src, "assistant/mount.ts")) && files.has(join(src, "passkey/passkey.ts")), "the walk follows the imports");
  const telegram = [...files].filter((f) => f.startsWith(join(src, "tg") + "/"));
  assert.deepEqual(telegram, [], "src/tg/ is the Mini App's alone");
});

test("the Mini App's page reaches its bridge (the walk can see one)", () => {
  assert.ok(reached(join(src, "tg/main.ts")).has(join(src, "tg/bridge.ts")));
});
