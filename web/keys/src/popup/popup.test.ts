// D5: a steer or a decision answer is signed only after Send in the
// key-origin popup, and the popup names what the key origin verified.

import { test } from "node:test";
import assert from "node:assert/strict";
import { PROTOCOL_VERSION, type FrameEvent, type HostCommandResult, type Reply } from "../../../../crates/gruntas-wasm/ts/protocol.ts";
import { startFrame, type Port, type WindowMessage } from "../frame/frame.ts";
import { appOrigin } from "../frame/origin.ts";
import { ARM_AFTER_MS, HOLD_MS, describe, requestIdFrom, startPopup, type PopupPage } from "./popup.ts";
import { MAX_KEPT, MAX_STAGED, clean } from "./confirmations.ts";
import { DECISION, HOST, OTHER_BROWSER, SESSION, WorkerDouble, channel, settle, until } from "../test/worker-double.ts";

/** The dashboard, connected to a frame on keys.gruntas.com in front of a worker double. */
async function dashboard() {
  const parent = {};
  let listener: ((e: WindowMessage) => void) | null = null;
  const worker = new WorkerDouble();
  startFrame({ window: { parent, addEventListener: (_t, l) => void (listener = l) }, appOrigin: appOrigin({ protocol: "https:", hostname: "keys.gruntas.com", port: "" }), connectWorker: () => worker.connect() });
  const { port1, port2 } = channel();
  const received: unknown[] = [];
  port1.onmessage = ({ data }) => received.push(data);
  listener!({ origin: "https://app.gruntas.com", source: parent, data: { channel: "gruntas/key-frame", version: PROTOCOL_VERSION }, ports: [port2 as unknown as Port] });
  await until(() => received.length === 1);
  let n = 0;
  const ask = async (request: Record<string, unknown>): Promise<Reply> => {
    const id = `d${n++}`;
    port1.postMessage({ id, ...request });
    await until(() => received.some((m) => (m as Reply).id === id));
    const reply = received.find((m) => (m as Reply).id === id) as Reply | undefined;
    assert.ok(reply, `a reply to ${JSON.stringify(request)}`);
    return reply;
  };
  const events = () => received.filter((m) => (m as FrameEvent).kind === "event") as FrameEvent[];
  /** What a dashboard does before a steer: open the machine's board and its lists answer, which the key origin verifies. */
  const open = async () => {
    await ask({ op: "openBoard", host: HOST, sealed: new Uint8Array([1]) });
    await ask({ op: "openAnswer", command: DECISION, host: HOST, sealed: new Uint8Array([1]) });
  };
  return { worker, ask, events, open, close: () => port1.close() };
}

/** A popup window at `/confirm#<id>`, as the page double sees it. */
function popup(worker: WorkerDouble, hash: string, top = true) {
  let now = 0;
  const shown: unknown[] = [];
  let armed = false;
  let closed = false;
  const win = { visible: true, focused: true, width: 480, height: 360 };
  const page: PopupPage = {
    top,
    hash,
    now: () => now,
    connectWorker: () => worker.connect(),
    window: () => win,
    show: (l) => void shown.push(l),
    setArmed: (a) => void (armed = a),
    close: () => void (closed = true),
  };
  const controller = startPopup(page);
  return {
    controller,
    shown,
    win,
    get armed() {
      return armed;
    },
    get closed() {
      return closed;
    },
    wait(ms: number) {
      now += ms;
      controller?.tick();
    },
  };
}

const staged = (r: Reply): Extract<HostCommandResult, { kind: "staged" }> => {
  assert.ok(r.ok && r.op === "hostCommand" && r.result.kind === "staged", JSON.stringify(r));
  return r.result as Extract<HostCommandResult, { kind: "staged" }>;
};

test("ping and lists are signed at once, with no popup", async () => {
  const d = await dashboard();
  const ping = await d.ask({ op: "hostCommand", userId: "u", to: HOST, command: { type: "ping" } });
  assert.ok(ping.ok && ping.op === "hostCommand" && ping.result.kind === "signed");
  const lists = await d.ask({ op: "hostCommand", userId: "u", to: HOST, command: { type: "lists" } });
  assert.ok(lists.ok && lists.op === "hostCommand" && lists.result.kind === "signed");
  assert.equal(d.worker.device.signed.length, 2);
  d.close();
});

test("a message is signed only after Send in the popup", async () => {
  const d = await dashboard();
  await d.open();
  const s = staged(await d.ask({ op: "hostCommand", userId: "u", to: HOST, command: { type: "message", session: SESSION, text: "Ship it after the tests pass" } }));
  assert.equal(s.confirmUrl, `https://keys.gruntas.com/confirm#${s.requestId}`);
  assert.equal(d.worker.device.signed.length, 0);

  const p = popup(d.worker, new URL(s.confirmUrl).hash);
  await settle();
  // Not armed until the window has been visible and focused for a moment.
  p.controller!.send("pointer");
  await settle();
  assert.equal(d.worker.device.signed.length, 0);
  assert.equal(p.armed, false);
  p.wait(ARM_AFTER_MS);
  assert.equal(p.armed, true);
  // Armed, but the pointer was already on Send: a click is not taken until it moves over Send.
  p.controller!.send("pointer");
  await settle();
  assert.equal(d.worker.device.signed.length, 0);
  p.controller!.moved(4);
  p.controller!.send("pointer");
  await settle();
  assert.equal(d.worker.device.signed.length, 0, "a few pixels are not a move onto Send");
  p.controller!.moved(10);
  p.controller!.send("pointer");
  await settle();
  assert.equal(d.worker.device.signed.length, 1);
  assert.deepEqual(d.worker.device.signed[0]!.command, { type: "message", session: SESSION, text: "Ship it after the tests pass" });
  assert.ok(p.closed);
  const done = d.events().find((e) => e.event === "confirmation");
  assert.ok(done && done.event === "confirmation" && done.requestId === s.requestId && done.outcome.kind === "confirmed");
  const state = await d.ask({ op: "confirmation", requestId: s.requestId });
  assert.ok(state.ok && state.op === "confirmation" && state.result.kind === "confirmed");
  // Good for one outcome: a second popup on the same id has nothing to send.
  const again = popup(d.worker, `#${s.requestId}`);
  await settle();
  again.wait(ARM_AFTER_MS);
  again.controller!.send("keyboard");
  await settle();
  assert.equal(d.worker.device.signed.length, 1);
  d.close();
});

test("Cancel, closing the popup, withdrawing or the time running out refuses it, and nothing is signed", async () => {
  const d = await dashboard();
  await d.open();
  const steer = { op: "hostCommand", userId: "u", to: HOST, command: { type: "interrupt", session: SESSION } };

  const a = staged(await d.ask(steer));
  const pa = popup(d.worker, `#${a.requestId}`);
  await settle();
  pa.controller!.cancel();
  await settle();

  const b = staged(await d.ask({ ...steer, command: { type: "decide", decision: DECISION, choice: { option: "a" } } }));
  const pb = popup(d.worker, `#${b.requestId}`);
  await settle();
  pb.controller!.closing();
  await settle();

  const c = staged(await d.ask(steer));
  const withdrawn = await d.ask({ op: "cancelConfirmation", requestId: c.requestId });
  assert.ok(withdrawn.ok && withdrawn.op === "cancelConfirmation" && withdrawn.result.kind === "declined");

  const e = staged(await d.ask(steer));
  d.worker.now = e.expiresAt + 1;
  // The gate's timer falls due: the outcome is pushed without anyone asking.
  for (const fn of d.worker.scheduled) fn();
  await until(() => d.events().some((x) => x.event === "confirmation" && x.requestId === e.requestId && x.outcome.kind === "expired"));
  const pe = popup(d.worker, `#${e.requestId}`);
  await settle();
  pe.wait(ARM_AFTER_MS);
  pe.controller!.send("keyboard");
  await settle();

  assert.equal(d.worker.device.signed.length, 0);
  for (const [id, kind] of [[a.requestId, "declined"], [b.requestId, "declined"], [c.requestId, "declined"]] as const) {
    const s = await d.ask({ op: "confirmation", requestId: id });
    assert.ok(s.ok && s.op === "confirmation" && s.result.kind === kind, id);
  }
  const lapsed = await d.ask({ op: "confirmation", requestId: e.requestId });
  assert.ok(lapsed.ok && lapsed.op === "confirmation" && lapsed.result.kind === "expired");
  const outcomes = d.events().filter((x) => x.event === "confirmation");
  assert.equal(outcomes.length, 4);
  d.close();
});

test("the popup names the machine, session and decision from verified data, never the dashboard's", async () => {
  const d = await dashboard();
  await d.open();
  const lies = { name: "Evil laptop", os: "evilOS", label: "Delete everything", title: "Totally safe", summary: "harmless" };
  const s = staged(await d.ask({ op: "hostCommand", userId: "u", to: HOST, ...lies, target: { id: HOST, ...lies }, command: { type: "message", session: SESSION, text: "Ship it after the tests pass", ...lies } }));
  const p = popup(d.worker, `#${s.requestId}`);
  await settle();
  assert.deepEqual(p.shown.at(-1), { heading: "Send to Studio (macos) · storefront session", details: ["Ship it after the tests pass"] });
  assert.ok(!JSON.stringify(p.shown).includes("Evil"));

  const dd = staged(await d.ask({ op: "hostCommand", userId: "u", to: HOST, ...lies, command: { type: "decide", decision: DECISION, choice: { option: "a", ...lies } } }));
  const pd = popup(d.worker, `#${dd.requestId}`);
  await settle();
  assert.deepEqual(pd.shown.at(-1), { heading: "Answer on Studio (macos)", details: ["Ship the release?", "a: Ship it"] });
  d.close();
});

test("a steer goes only to a machine on the verified list, a session and a decision the key origin opened from it", async () => {
  const d = await dashboard();
  const refused = async (request: Record<string, unknown>) => {
    const r = await d.ask({ op: "hostCommand", userId: "u", ...request });
    assert.ok(!r.ok && r.error.code === "refused", JSON.stringify(request));
  };
  // Nothing opened yet: no session or decision the popup could name.
  await refused({ to: HOST, command: { type: "message", session: SESSION, text: "hi" } });
  await refused({ to: HOST, command: { type: "decide", decision: DECISION, choice: { text: "yes" } } });
  await d.open();
  for (const to of [OTHER_BROWSER, "99999999999999999999999999999999"]) await refused({ to, command: { type: "interrupt", session: SESSION } });
  await refused({ to: HOST, command: { type: "interrupt", session: "11111111-2222-4333-8444-555555555555" } });
  await refused({ to: HOST, command: { type: "decide", decision: "11111111-2222-4333-8444-555555555555", choice: { option: "a" } } });
  await refused({ to: HOST, command: { type: "decide", decision: DECISION, choice: { option: "f" } } });
  assert.equal(d.worker.device.signed.length, 0);
  // At most MAX_STAGED wait at once.
  for (let i = 0; i < MAX_STAGED; i++) staged(await d.ask({ op: "hostCommand", userId: "u", to: HOST, command: { type: "interrupt", session: SESSION } }));
  await refused({ to: HOST, command: { type: "interrupt", session: SESSION } });
  d.close();
});

test("the popup arms only as the top window, at a usable size, visible and focused", async () => {
  const worker = new WorkerDouble();
  worker.confirmations.sawBoard(HOST, { device: HOST, publishedAt: "", sessions: [SESSION], tasks: [] });
  const s = worker.confirmations.hostCommand("u", HOST, { type: "interrupt", session: SESSION }, worker.device) as Extract<HostCommandResult, { kind: "staged" }>;
  const framed = popup(worker, `#${s.requestId}`, false);
  assert.equal(framed.controller, null);
  assert.deepEqual(framed.shown, [{ done: "There is nothing to confirm here." }]);

  const p = popup(worker, `#${s.requestId}`);
  await settle();
  for (const change of [{ width: 100 }, { height: 50 }, { visible: false }, { focused: false }]) {
    Object.assign(p.win, { visible: true, focused: true, width: 480, height: 360 }, change);
    p.wait(ARM_AFTER_MS * 10);
    assert.equal(p.armed, false, JSON.stringify(change));
  }
  Object.assign(p.win, { visible: true, focused: true, width: 480, height: 360 });
  p.wait(0);
  p.wait(ARM_AFTER_MS - 1);
  assert.equal(p.armed, false);
  p.wait(1);
  assert.equal(p.armed, true);
  assert.equal(worker.device.signed.length, 0);

  // A click or a key before Send armed starts the wait over: a pointer already clicking gets nothing.
  const q = popup(worker, `#${s.requestId}`);
  await settle();
  for (let i = 0; i < 10; i++) {
    q.wait(ARM_AFTER_MS / 2);
    q.controller!.input();
    q.controller!.send("pointer");
  }
  assert.equal(q.armed, false);
  await settle();
  assert.equal(worker.device.signed.length, 0);
  q.wait(ARM_AFTER_MS);
  assert.equal(q.armed, true);
  // Once armed, the click on Send itself does not disarm it.
  q.controller!.input();
  assert.equal(q.armed, true);

  // Moving over Send before it armed, or before a blur, counts for nothing.
  const r = popup(worker, `#${s.requestId}`);
  await settle();
  r.controller!.moved(100);
  r.wait(ARM_AFTER_MS);
  assert.equal(r.armed, true);
  r.controller!.send("pointer");
  r.controller!.moved(100);
  r.win.focused = false;
  r.wait(0);
  r.win.focused = true;
  r.wait(0);
  r.wait(ARM_AFTER_MS);
  assert.equal(r.armed, true);
  r.controller!.send("pointer");
  // A touch: a tap is no send, and a hold counts only when pressed after Send armed.
  r.controller!.held(HOLD_MS * 4);
  r.controller!.input();
  r.controller!.held(HOLD_MS - 1);
  await settle();
  assert.equal(worker.device.signed.length, 0);
  r.controller!.input();
  r.controller!.held(HOLD_MS);
  await settle();
  assert.equal(worker.device.signed.length, 1);
});

test("the request id is the fragment's 32 hex digits, and labels are inert, capped text", () => {
  assert.equal(requestIdFrom("#" + "ab".repeat(16)), "ab".repeat(16));
  for (const h of ["", "#", "#xyz", "#" + "AB".repeat(16), "#%E0%A4%A", "?id=" + "ab".repeat(16)]) assert.equal(requestIdFrom(h), null, h);
  assert.equal(clean("a\u202eb\u200bc\nd\u0000"), "abc d");
  assert.equal([...clean("x".repeat(500))].length, 200);
  const view = describe({ requestId: "r", action: "interrupt", target: { id: HOST, name: "Studio", os: "" }, session: { id: SESSION }, expiresAt: 0 });
  assert.equal(view.heading, `Interrupt Studio · session ${SESSION}`);
  const text = describe({ requestId: "r", action: "message", target: { id: HOST, name: "Studio", os: "" }, session: { id: SESSION }, text: "rm\u202e-rf\u200b\nok", expiresAt: 0 });
  assert.deepEqual(text.details, ["rm[U+202E]-rf[U+200B]\nok"]);
});

test("staging and withdrawing in a loop keeps at most MAX_KEPT", () => {
  const worker = new WorkerDouble();
  worker.confirmations.sawBoard(HOST, { device: HOST, publishedAt: "", sessions: [SESSION], tasks: [] });
  for (let i = 0; i < 500; i++) {
    const s = worker.confirmations.hostCommand("u", HOST, { type: "message", session: SESSION, text: "x".repeat(8000) }, worker.device) as Extract<HostCommandResult, { kind: "staged" }>;
    worker.confirmations.cancel(s.requestId);
  }
  assert.ok((worker.confirmations as unknown as { staged: Map<string, unknown> }).staged.size <= MAX_KEPT);
  assert.equal(worker.device.signed.length, 0);
});
