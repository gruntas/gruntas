// A browser's pairing in the worker (D2, BRD-10): the order of its messages,
// the acknowledgement only after the keys are kept, and every way it ends.

import { test } from "node:test";
import assert from "node:assert/strict";
import type { PairingOutgoing, PairingPageEvent } from "../../../../crates/gruntas-wasm/ts/protocol.ts";
import { Pairing, PairingError } from "./pairing.ts";

const A = "0123456789abcdef0123456789abcdef";
const begin = { id: "1", op: "pairBegin" as const, name: "Chrome on Linux", os: "linux", userId: "u_1", aDevice: A, code: "ABCD-EFGH" };
const bytes = (...b: number[]) => new Uint8Array(b);

function setup(options: { frames?: boolean; reply?: "ok" | "refuse"; kept?: () => void; approval?: boolean } = {}) {
  const log: string[] = [];
  const seeds: unknown[] = [];
  const out: PairingOutgoing[] = [];
  const page: PairingPageEvent[] = [];
  let paired = 0;
  const device = {
    pairStart: (...a: unknown[]) => (log.push(`start ${a.slice(0, 5).join("|")}`), seeds.push(a[5] instanceof Uint8Array ? [...a[5]] : a[5]), bytes(1)),
    pairReceiveSpake: () => (log.push("spake"), bytes(2)),
    pairReceiveReply: () => {
      log.push("reply");
      if (options.reply === "refuse") throw new Error("the reply did not open");
      return {};
    },
    pairAcknowledge: () => (log.push("ack"), bytes(3)),
    pairCancel: () => void log.push("cancel"),
  };
  const timers: (() => void)[] = [];
  const pairing = new Pairing({
    keys: {
      use: async (f: (d: typeof device) => unknown) => {
        const r = f(device);
        // `use` resolves once the writes are committed.
        log.push("kept");
        return r;
      },
      completePairing: async (reply: Uint8Array, deliver: (a: Uint8Array) => void) => {
        device.pairReceiveReply(reply);
        log.push("kept");
        deliver(device.pairAcknowledge());
        return { account: "ada@example.com", approval: options.approval ?? true, restore: options.approval === false ? "noApprovalKey" : "sealed" };
      },
    } as never,
    outgoing: (m) => (out.push(m), options.frames !== false),
    page: (e) => void page.push(e),
    paired: () => void paired++,
    failure: (e) => (e instanceof PairingError ? { code: e.code, message: e.message } : { code: "refused", message: String(e instanceof Error ? e.message : e) }),
    timeout: (f) => timers.push(f),
    clear: () => {},
  });
  return { pairing, log, out, page, timers, seeds, paired: () => paired };
}

test("a pairing runs hello, confirmation, then keeps the keys and only then acknowledges", async () => {
  const t = setup();
  await t.pairing.begin(begin);
  assert.deepEqual(t.out, [{ step: "hello", message: bytes(1) }]);
  assert.equal(t.log[0], `start Chrome on Linux|linux|u_1|${A}|ABCD-EFGH`);
  await t.pairing.incoming({ id: "2", op: "pairingMessage", step: "spake", message: bytes(9) });
  assert.deepEqual(t.out[1], { step: "confirmation", message: bytes(2) });
  await t.pairing.incoming({ id: "3", op: "pairingMessage", step: "reply", message: bytes(8) });
  assert.deepEqual(t.out[2], { step: "acknowledgement", message: bytes(3) });
  // The writes were kept (`use` resolved) before the acknowledgement was asked for.
  assert.ok(t.log.indexOf("kept", t.log.indexOf("reply")) < t.log.indexOf("ack"), t.log.join());
  assert.deepEqual(t.page, [{ kind: "pairing", state: "waiting" }, { kind: "pairing", state: "paired", account: "ada@example.com", approval: true, restore: "sealed" }]);
  assert.equal(t.paired(), 1);
});

test("B06: a pairing that carried no approval key tells the page so", async () => {
  const t = setup({ approval: false });
  await t.pairing.begin(begin);
  await t.pairing.incoming({ id: "2", op: "pairingMessage", step: "spake", message: bytes(9) });
  await t.pairing.incoming({ id: "3", op: "pairingMessage", step: "reply", message: bytes(8) });
  assert.deepEqual(t.page.at(-1), { kind: "pairing", state: "paired", account: "ada@example.com", approval: false, restore: "noApprovalKey" });
});

test("a reply that does not open ends the pairing with no acknowledgement", async () => {
  const t = setup({ reply: "refuse" });
  await t.pairing.begin(begin);
  await t.pairing.incoming({ id: "2", op: "pairingMessage", step: "spake", message: bytes(9) });
  await assert.rejects(t.pairing.incoming({ id: "3", op: "pairingMessage", step: "reply", message: bytes(8) }));
  assert.ok(!t.log.includes("ack"));
  assert.ok(t.log.includes("cancel"));
  assert.equal(t.page.at(-1)?.state, "failed");
  assert.equal(t.paired(), 0);
  await assert.rejects(t.pairing.incoming({ id: "4", op: "pairingMessage", step: "reply", message: bytes(8) }), /no pairing is open/);
});

test("the registry ending it, the page cancelling and the clock all end it, and the code is used up", async () => {
  for (const how of ["ended", "cancel", "clock"] as const) {
    const t = setup();
    await t.pairing.begin(begin);
    // After A answered: an end before it is D24's "no code waiting", below.
    if (how === "ended") {
      await t.pairing.incoming({ id: "2", op: "pairingMessage", step: "spake", message: bytes(9) });
      await t.pairing.incoming({ id: "2", op: "pairingMessage", step: "ended" });
    }
    else if (how === "cancel") await t.pairing.cancel();
    else t.timers[0]!();
    await new Promise((r) => setTimeout(r, 0));
    assert.ok(t.log.includes("cancel"), how);
    await assert.rejects(t.pairing.incoming({ id: "3", op: "pairingMessage", step: "spake", message: bytes(9) }), /no pairing is open/, how);
    if (how !== "cancel") assert.equal(t.page.at(-1)?.state, "failed", how);
  }
});

test("with no dashboard to carry the hello, it ends at once", async () => {
  const t = setup({ frames: false });
  await assert.rejects(t.pairing.begin(begin), /dashboard is not open/);
  assert.equal(t.page.at(-1)?.state, "failed");
});

test("a pairing begun again replaces the one before; fields that do not read are refused", async () => {
  const t = setup();
  await t.pairing.begin(begin);
  await t.pairing.begin(begin);
  assert.equal(t.log.filter((l) => l.startsWith("start")).length, 2);
  await assert.rejects(t.pairing.begin({ ...begin, aDevice: "nope" }), /pairing takes/);
  await assert.rejects(t.pairing.begin({ ...begin, code: "" }), /pairing takes/);
});

test("D24: an end before A answered is no code waiting, not a failure; a check asks the dashboard, and an open pairing reaches only an idle page", async () => {
  const t = setup();
  await t.pairing.begin(begin);
  await t.pairing.incoming({ id: "2", op: "pairingMessage", step: "ended" });
  assert.deepEqual(t.page.at(-1), { kind: "pairing", state: "none" });
  assert.ok(t.log.includes("cancel"));
  assert.equal(t.pairing.check(), null);
  assert.deepEqual(t.out.at(-1), { step: "check" });
  await t.pairing.incoming({ id: "3", op: "pairingMessage", step: "open", machine: A });
  assert.deepEqual(t.page.at(-1), { kind: "pairing", state: "open", machine: A });

  // A pairing under way hears no `open`; once A has answered, an end is the code's.
  await t.pairing.begin(begin);
  const heard = t.page.length;
  await t.pairing.incoming({ id: "4", op: "pairingMessage", step: "open", machine: A });
  assert.equal(t.page.length, heard);
  await t.pairing.incoming({ id: "5", op: "pairingMessage", step: "spake", message: bytes(9) });
  await t.pairing.incoming({ id: "6", op: "pairingMessage", step: "ended" });
  assert.equal(t.page.at(-1)?.state, "failed");
});

test("D9: the approval seed goes to the module with the hello, and is wiped; a seed that is not 32 bytes is refused, and wiped", async () => {
  const t = setup();
  const seed = new Uint8Array(32).fill(7);
  await t.pairing.begin({ ...begin, approvalSeed: seed });
  assert.deepEqual(t.seeds, [Array(32).fill(7)], "the module got the seed");
  assert.ok(seed.every((b) => b === 0), "and the worker's copy is wiped");
  const short = new Uint8Array(31).fill(7);
  await assert.rejects(t.pairing.begin({ ...begin, approvalSeed: short }), /approval seed/);
  assert.ok(short.every((b) => b === 0));
  const plain = setup();
  await plain.pairing.begin(begin);
  assert.deepEqual(plain.seeds, [undefined], "a pairing without one carries none");
});
