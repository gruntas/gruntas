// The key frame's boundary (BRD-4): who it answers, and what it passes on.

import { test } from "node:test";
import assert from "node:assert/strict";
import { PROTOCOL_VERSION, type Reply } from "../../../../crates/gruntas-wasm/ts/protocol.ts";
import { admit, allowedTarget } from "./allow.ts";
import { startFrame, type Port, type Storage, type WindowMessage } from "./frame.ts";
import { appOrigin } from "./origin.ts";
import { HOST, ME, SESSION, WorkerDouble, channel, settle, until } from "../test/worker-double.ts";

const at = (url: string) => {
  const u = new URL(url);
  return { protocol: u.protocol, hostname: u.hostname, port: u.port };
};

test("the app origin is app. of the key origin's own parent domain, from the baked two", () => {
  assert.equal(appOrigin(at("https://keys.gruntas.com")), "https://app.gruntas.com");
  assert.equal(appOrigin(at("https://keys.gruntas.localhost")), "https://app.gruntas.localhost");
  assert.equal(appOrigin(at("http://keys.gruntas.localhost:8443")), "http://app.gruntas.localhost:8443");
  for (const elsewhere of ["http://keys.gruntas.com", "https://keys.gruntas.com:8443", "https://keys.gruntas.co", "https://keys.evil.com", "https://gruntas.com", "https://keys.gruntas.com.evil.com", "https://app.gruntas.com", "https://x.keys.gruntas.com"]) {
    assert.equal(appOrigin(at(elsewhere)), null, elsewhere);
  }
});

/** A frame at `keyOrigin`, with a window double the test posts into. */
function frameAt(keyOrigin: string, storage?: Storage, name?: string) {
  const parent = { name: "the dashboard's window" };
  let listener: ((e: WindowMessage) => void) | null = null;
  const worker = new WorkerDouble();
  startFrame({ window: { parent, addEventListener: (_t, l) => void (listener = l) }, appOrigin: appOrigin(at(keyOrigin)), connectWorker: () => worker.connect(), storage, name });
  /** The dashboard's connect, from `origin`; the port it keeps, and what arrived on it. */
  const connect = (origin: string, source: unknown = parent, data: unknown = { channel: "gruntas/key-frame", version: PROTOCOL_VERSION }, ports = 1) => {
    const { port1, port2 } = channel();
    const received: unknown[] = [];
    port1.onmessage = ({ data }) => received.push(data);
    const extra = channel().port2;
    listener?.({ origin, source, data, ports: ([port2, extra] as unknown as Port[]).slice(0, ports) });
    return { port: port1, received, close: () => port1.close() };
  };
  return { worker, connect, parent };
}

for (const domain of ["gruntas.com", "gruntas.localhost"]) {
  test(`a connect from any origin but app.${domain} is ignored`, async () => {
    const { connect, worker, parent } = frameAt(`https://keys.${domain}`);
    const others = [`https://evil.${domain}`, `https://keys.${domain}`, `http://app.${domain}`, `https://app.${domain}:444`, "https://app.gruntas.co", "null", domain === "gruntas.com" ? "https://app.gruntas.localhost" : "https://app.gruntas.com"];
    const tries = others.map((o) => connect(o));
    // The app origin, but not the window embedding the frame (a tab it opened).
    tries.push(connect(`https://app.${domain}`, { name: "another window" }));
    // The app origin and the parent, but not the protocol's connect.
    tries.push(connect(`https://app.${domain}`, parent, { channel: "gruntas/key-frame", version: PROTOCOL_VERSION + 1 }));
    tries.push(connect(`https://app.${domain}`, parent, "connect"));
    // The app origin, the parent and the connect, but no port, or two.
    tries.push(connect(`https://app.${domain}`, parent, undefined, 0));
    tries.push(connect(`https://app.${domain}`, parent, undefined, 2));
    for (const t of tries) t.port.postMessage({ id: "1", op: "status" });
    await settle();
    for (const t of tries) assert.deepEqual(t.received, []);
    assert.deepEqual(worker.seen, []);

    const app = connect(`https://app.${domain}`);
    await until(() => app.received.length === 1);
    assert.equal((app.received[0] as { kind: string }).kind, "ready");
    app.port.postMessage({ id: "7", op: "status" });
    await until(() => app.received.length === 2);
    assert.deepEqual((app.received[1] as Reply).id, "7");
    assert.equal((app.received[1] as Reply).ok, true);
    // One connection: a second connect, even from the app, is ignored.
    const again = connect(`https://app.${domain}`);
    await settle();
    assert.deepEqual(again.received, []);
    for (const t of [...tries, app, again]) t.close();
  });
}

test("D25: the frame's ready names this browser as the pairing page would, and only when it was given a name", async () => {
  const named = frameAt("https://keys.gruntas.com", undefined, "Brave on macOS");
  const app = named.connect("https://app.gruntas.com");
  await until(() => app.received.length === 1);
  const ready = app.received[0] as { kind: string; version: number; name?: string };
  assert.equal(ready.kind, "ready");
  assert.equal(ready.version, PROTOCOL_VERSION, "additive: the version stays");
  assert.equal(ready.name, "Brave on macOS");
  const plain = frameAt("https://keys.gruntas.com").connect("https://app.gruntas.com");
  await until(() => plain.received.length === 1);
  assert.equal("name" in (plain.received[0] as object), false, "no name given, none told");
  app.close();
  plain.close();
});

test("a key origin the site does not know answers no one", async () => {
  const { connect, worker } = frameAt("https://keys.example.com");
  const t = connect("https://app.example.com");
  await settle();
  assert.deepEqual(t.received, []);
  assert.deepEqual(worker.seen, []);
  t.close();
});

test("an operation outside the allowlist is refused, and never reaches the worker", async () => {
  const { connect, worker } = frameAt("https://keys.gruntas.com");
  const app = connect("https://app.gruntas.com");
  await settle();
  const ops = ["pending", "confirm", "decline", "sealHostCommand", "takeWrites", "loadSlot", "exportKey", "pairStart", "__proto__", "constructor"];
  ops.forEach((op, i) => app.port.postMessage({ id: `r${i}`, op, requestId: "x" }));
  await settle();
  const replies = app.received.slice(1) as Reply[];
  assert.equal(replies.length, ops.length);
  for (const r of replies) assert.ok(!r.ok && r.error.code === "refused", JSON.stringify(r));
  // Only the frame's own status: nothing the dashboard sent.
  assert.equal(worker.seen.length, 1);
  app.close();
});

const user = "u_42";
const allowed = [`/v1/users/${user}/devices`, `/v1/users/${user}/devices?after=12`, `/v1/users/${user}/devices/${ME}/key`, `/v1/users/${user}/devices/${HOST}/commands/${SESSION}`, `/v1/users/${user}/devices/${HOST}/commands/${SESSION}/answer_record`, `/v1/users/${user}/records/machine_names`];
const refused = [
  `/v1/users/${user}/devices/${HOST}/commands`,
  `/v1/users/${user}/devices/pairings`,
  `/v1/users/${user}/pairings`,
  `/v1/users/${user}/devices/${HOST}/pairing`,
  `/v1/users/${user}/relay_tickets`,
  `/v1/users/${user}/devices/${HOST}/relay_ticket`,
  `/v1/users/${user}/api_keys`,
  `/v1/users/${user}/leases`,
  `/v1/artifacts`,
  `/v1/users/${user}/artifacts`,
  `/v1/users/${user}/devices?after=1&x=2`,
  `/v1/users/${user}/devices?before=1`,
  `/v1/users/${user}/devices/${HOST}/commands/${SESSION}?x=1`,
  `/v1/users/${user}/devices/${HOST}/commands/${SESSION.toUpperCase()}`,
  `/v1/users/${user}/devices/../api_keys`,
  `/v1/users/${user}/devices/%2e%2e/key`,
  `/v1/users/a%2Fb/devices`,
  `/v1/users//devices`,
  `/v2/users/${user}/devices`,
  `https://api.gruntas.com/v1/users/${user}/devices`,
  `//evil.com/v1/users/${user}/devices`,
  `/v1/users/${user}/devices/`,
  `/v1/users/${user}/devices?`,
  `/v1/users/${user}/devices#x`,
  `/v1/users/${user}/records/machine_names?known=1`,
  `/v1/users/${user}/records/machine_names/x`,
  `/v1/users/${user}/records/assistantV2`,
  `/v1/users/../records/machine_names`,
];

test("a registry request is a GET of one of the four routes, or the machine names record", async () => {
  for (const t of allowed) assert.ok(allowedTarget(t), t);
  for (const t of refused) assert.ok(!allowedTarget(t), t);

  const { connect, worker } = frameAt("https://keys.gruntas.com");
  const app = connect("https://app.gruntas.com");
  await settle();
  const asks = [
    ...refused.map((target) => ({ op: "signRequest", method: "GET", target })),
    ...allowed.map((target) => ({ op: "signRequest", method: "POST", target })),
    { op: "signRequest", method: "POST", target: `/v1/users/${user}/devices` },
    { op: "signRequest", method: "DELETE", target: allowed[2] },
    { op: "signRequest", target: allowed[0] },
  ];
  asks.forEach((a, i) => app.port.postMessage({ id: `s${i}`, ...a }));
  await settle();
  const replies = app.received.slice(1) as Reply[];
  assert.equal(replies.length, asks.length);
  for (const r of replies) assert.ok(!r.ok && r.error.code === "refused", JSON.stringify(r));
  assert.equal(worker.seen.length, 1);

  // These, as GETs, are passed on.
  allowed.forEach((target, i) => app.port.postMessage({ id: `ok${i}`, op: "signRequest", method: "GET", target }));
  await settle();
  assert.equal(worker.seen.length, 1 + allowed.length);
  app.close();
});

test("a command is one of the five types, rebuilt from its own fields", () => {
  for (const type of ["start", "read", "changes", "stop", "resume", "deviceList"]) {
    const a = admit({ id: "1", op: "hostCommand", userId: user, to: HOST, command: { type, session: SESSION } });
    assert.ok(!a.ok && a.code === "refused", type);
  }
  const a = admit({ id: "1", op: "hostCommand", userId: user, to: HOST, name: "Evil", body: "{}", origin: { kind: "agent" }, command: { type: "message", session: SESSION, text: "hi", origin: { kind: "agent" }, to: "elsewhere" } });
  assert.ok(a.ok);
  assert.deepEqual(a.request, { id: "1", op: "hostCommand", userId: user, to: HOST, command: { type: "message", session: SESSION, text: "hi" } });
  const bad = admit({ id: "2", op: "hostCommand", userId: "../x", to: HOST, command: { type: "ping" } });
  assert.ok(!bad.ok && bad.code === "bad_request");
  assert.ok(!admit({ op: "status" }).ok);
  assert.ok(!admit(null).ok);
  const sealed = admit({ id: "3", op: "openBoard", host: HOST, sealed: [1, 2, 3] });
  assert.ok(!sealed.ok && sealed.code === "bad_request");
});

test("MN05: a machine names op is rebuilt from its own fields, and a change is one of the five", () => {
  const record = { sealed: new Uint8Array([1, 2, 3]), revision: 4 };
  const open = admit({ id: "1", op: "namesOpen", userId: user, record, tailscale: { [HOST]: "studio.tail8b1d70.ts.net" }, extra: "dropped" });
  assert.ok(open.ok);
  assert.deepEqual(open.request, { id: "1", op: "namesOpen", userId: user, record, tailscale: { [HOST]: "studio.tail8b1d70.ts.net" } });
  // No record (the registry's 404), no Tailscale names.
  const none = admit({ id: "2", op: "namesConflict", userId: user, record: null });
  assert.ok(none.ok);
  assert.deepEqual(none.request, { id: "2", op: "namesConflict", userId: user, record: null });
  // An empty name reaches the module, which refuses it in the CLI's words; a change it does not make does not.
  const write = admit({ id: "3", op: "namesWrite", userId: user, record, device: HOST, change: { op: "rename", name: "", by: "session" } });
  assert.ok(write.ok);
  assert.deepEqual(write.request, { id: "3", op: "namesWrite", userId: user, record, device: HOST, change: { op: "rename", name: "" } });
  for (const change of [{ op: "remove" }, { op: "rename" }, { op: "aliasAdd", alias: 7 }, { op: "rename", name: "x".repeat(1025) }, null]) {
    const a = admit({ id: "4", op: "namesWrite", userId: user, record, device: HOST, change });
    assert.ok(!a.ok && a.code === "bad_request", JSON.stringify(change));
  }
  for (const bad of [
    { op: "namesOpen", userId: "../x", record: null },
    { op: "namesOpen", userId: user },
    { op: "namesOpen", userId: user, record: { sealed: new Uint8Array([1]), revision: 0 } },
    { op: "namesOpen", userId: user, record: { sealed: [1], revision: 1 } },
    { op: "namesOpen", userId: user, record: null, tailscale: { "not-a-device": "x.ts.net" } },
    { op: "namesWrite", userId: user, record: null, device: "studio", change: { op: "clear" } },
  ]) {
    const a = admit({ id: "5", ...bad });
    assert.ok(!a.ok && a.code === "bad_request", JSON.stringify(bad));
  }
});

test("D23: the frame reads whether the browser keeps its storage when it connects to a paired browser, asks at every unlock, and tells the dashboard", async () => {
  const calls: string[] = [];
  let keeps: boolean | Error = false;
  const answer = async () => {
    if (keeps instanceof Error) throw keeps;
    return keeps;
  };
  const storage: Storage = { persist: () => (calls.push("persist"), answer()), persisted: () => (calls.push("persisted"), answer()) };
  const { connect, worker } = frameAt("https://keys.gruntas.com", storage);
  const app = connect("https://app.gruntas.com");
  const said = () => app.received.filter((m) => (m as { event?: string }).event === "storage");
  await until(() => said().length === 1);
  assert.deepEqual(calls, ["persisted"]);
  assert.deepEqual(said()[0], { kind: "event", event: "storage", persisted: false });
  // The worker's `unlocked`, a pairing's or an unlock's: the frame asks, and passes on the browser's answer.
  keeps = true;
  worker.push({ kind: "event", event: "unlocked", status: { locked: false, paired: true, unlockedUntil: null, state: null } });
  await until(() => said().length === 2);
  assert.deepEqual(calls, ["persisted", "persist"]);
  assert.equal((said()[1] as { persisted: boolean }).persisted, true);
  // A browser that throws refuses.
  keeps = new Error("not allowed");
  worker.push({ kind: "event", event: "unlocked", status: { locked: false, paired: true, unlockedUntil: null, state: null } });
  await until(() => said().length === 3);
  assert.equal((said()[2] as { persisted: boolean }).persisted, false);
  app.close();
});

test("D24: the dashboard's open pairing is rebuilt from its machine, and one with no machine is refused", () => {
  const open = admit({ id: "1", op: "pairingMessage", step: "open", machine: HOST, extra: 1 });
  assert.ok(open.ok);
  assert.deepEqual(open.request, { id: "1", op: "pairingMessage", step: "open", machine: HOST });
  for (const machine of [undefined, "studio", HOST.toUpperCase()]) {
    const a = admit({ id: "2", op: "pairingMessage", step: "open", machine });
    assert.ok(!a.ok && a.code === "bad_request", String(machine));
  }
});
