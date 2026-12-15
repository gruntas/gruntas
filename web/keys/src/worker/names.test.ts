// The worker's machine names ops (MN05; the machine names spec, R-NAME-1,
// R-NAME-3), on node's runner against a module double: the record the
// dashboard brings is opened against the kept one and kept only when the
// module takes it; a write and a conflict's retry are the module's, in the
// same turn of the keys as the opening. The module's own rules are
// crates/gruntas-wasm's tests, natively and in WebAssembly.

import { test } from "node:test";
import assert from "node:assert/strict";
import type { NamesRecord } from "../../../../crates/gruntas-wasm/ts/protocol.ts";
import type { Keys } from "./keys.ts";
import { namesConflict, namesOpen, namesWrite, type NamesKept } from "./names.ts";

const USER = "u_42";
const HOST = "0123456789abcdef0123456789abcdef";

function world(refused: string | null = null) {
  const calls: unknown[][] = [];
  const device = {
    namesOpen(...args: unknown[]) {
      calls.push(["namesOpen", ...args.slice(0, 6)]);
      return { revision: 3, machines: [], refused };
    },
    namesWrite(...args: unknown[]) {
      calls.push(["namesWrite", ...args.slice(0, 3)]);
      return { outcome: "refused", code: "name_taken", message: "\"studio\" is already an alias of MacBook-Pro.local." };
    },
    namesRetry(...args: unknown[]) {
      calls.push(["namesRetry", args[0]]);
      return { outcome: "refused", code: "conflict", message: "another change to your machine names landed while this one was written (now revision 3); run it again" };
    },
  };
  let turns = 0;
  const keys = { use: async <T>(op: (d: typeof device) => T) => (turns++, op(device)) } as unknown as Keys;
  const rows = new Map<string, NamesRecord>();
  const kept: NamesKept = { load: async (u) => rows.get(u) ?? null, save: async (u, r) => void rows.set(u, r) };
  return { calls, keys, rows, kept, turns: () => turns };
}

const record = (revision: number): NamesRecord => ({ sealed: new Uint8Array([revision]), revision });

test("MN05: the record brought is opened against the kept one and kept when the module takes it", async () => {
  const w = world();
  w.rows.set(USER, record(2));
  const view = await namesOpen(w.keys, w.kept, { userId: USER, record: record(3), tailscale: { [HOST]: "studio.tail8b1d70.ts.net" } });
  assert.equal(view.revision, 3);
  assert.deepEqual(w.calls[0], ["namesOpen", USER, record(2).sealed, 2, record(3).sealed, 3, { [HOST]: "studio.tail8b1d70.ts.net" }]);
  assert.deepEqual(w.rows.get(USER), record(3));
  // None served: nothing kept over the last good one.
  await namesOpen(w.keys, w.kept, { userId: USER, record: null });
  assert.deepEqual(w.rows.get(USER), record(3));
});

test("MN05: two tabs' opens run one after the other, each against what the one before kept", async () => {
  const w = world();
  w.rows.set(USER, record(2));
  // Saves that resolve slowly: interleaved, the second open would load revision 2 too.
  const save = w.kept.save;
  w.kept.save = async (u, r) => {
    await new Promise((done) => setTimeout(done, 5));
    return save(u, r);
  };
  await Promise.all([namesOpen(w.keys, w.kept, { userId: USER, record: record(5) }), namesOpen(w.keys, w.kept, { userId: USER, record: record(3) })]);
  const kept = w.calls.filter((c) => c[0] === "namesOpen").map((c) => c[3]);
  assert.deepEqual(kept, [2, 5], "the second opened against the first's kept record");
});

test("MN05: a refused record leaves the last good one kept", async () => {
  const w = world("the machine names the registry serves are refused, and the last good ones kept: the registry served version 1 of a record this device has seen at version 2");
  w.rows.set(USER, record(2));
  const view = await namesOpen(w.keys, w.kept, { userId: USER, record: record(1) });
  assert.match(view.refused ?? "", /refused/);
  assert.deepEqual(w.rows.get(USER), record(2));
});

test("MN05: a write and a conflict's retry are made on the record just opened, in one turn of the keys", async () => {
  const w = world();
  const out = await namesWrite(w.keys, w.kept, { userId: USER, record: null, device: HOST, change: { op: "aliasAdd", alias: "Studio" } });
  assert.deepEqual(out, { outcome: "refused", code: "name_taken", message: "\"studio\" is already an alias of MacBook-Pro.local." });
  assert.deepEqual(w.calls.map((c) => c[0]), ["namesOpen", "namesWrite"]);
  assert.deepEqual(w.calls[1], ["namesWrite", USER, HOST, { op: "aliasAdd", alias: "Studio" }]);
  assert.equal(w.turns(), 1);
  const again = await namesConflict(w.keys, w.kept, { userId: USER, record: record(3) });
  assert.equal(again.outcome === "refused" && again.code, "conflict");
  assert.deepEqual(w.calls.slice(2).map((c) => c[0]), ["namesOpen", "namesRetry"]);
  assert.equal(w.turns(), 2);
});
