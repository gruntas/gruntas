// The key origin's SharedWorker, `/worker.js` (D4, D7): one per browser,
// behind every key frame, confirmation popup and pairing page, holding the
// unlocked keys for all of them (`keys.ts`).
//
// Each port's first message says who is on it, `{ hello: "frame" | "popup" |
// "pairing" | "inbox" | "add" | "restore" }`, and the port answers only that one's messages:
//
//  - **frame**: protocol.ts's `Request`s, answered with `Reply`s, and
//    `FrameEvent`s pushed. `unlock` arrives with the key the frame derived
//    from the passkey (`passkey/passkey.ts`), as `key`. The machine names
//    record's ops (`namesOpen`, `namesWrite`, `namesConflict`) are
//    `names.ts`'s.
//  - **pairing**: `enroll`, with the new passkey's credential id and key,
//    then `pairBegin` and `pairCancel`, and `pairCheck` while no code is
//    waiting (`pairing.ts`); once paired, `restorePublish`, the signed PUT
//    of the restore blob the pairing sealed (D11), or null under lock mode. The frames carry
//    the pairing's messages to the dashboard and A's back (`pairingMessage`);
//    the page hears `PairingPageEvent`s. A key-origin page that relays a
//    pairing itself says `pairRelay` first: /add, pairing a first-ever
//    machine's browser on the person's session (the onboarding-link spec,
//    D12), where no dashboard is. Its port then gets the messages for the
//    machine, and hands the machine's back with `pairingMessage`, as a key
//    frame does; only a port that said `pairRelay` may. It says it just
//    before `pairBegin` and `pairUnrelay` once that pairing ends, so it
//    never takes a dashboard's frames while it isn't pairing.
//  - **popup**: the confirmation's, which the confirmation gate answers
//    (`popup/confirmations.ts`). The gate also takes every `hostCommand`:
//    a steer or a decision answer is signed only on a popup port's
//    `confirm`, never on a frame's word.
//  - **inbox**: the desktop inbox, `/inbox` (the Telegram spec, D9, TG10):
//    `status`, `unlock` with the passkey's key as the frame's, the inbox's
//    ops (`inbox/gate.ts`, one gate a port, so a steer or an answer is
//    signed only for what that page opened, on its own button: the page is
//    a top-level key-origin window, as the popup is), the Gruntas tab's
//    (`assistant/ops.ts`), and `approvalKeyPut {userId, seed, record?,
//    recordRevision}`: this browser's approval key, from the seed of a
//    passkey ceremony under the approval salt (wiped), put into the
//    person's `approvalKeys` record for `gruntas remote full` to list. It hears
//    `locked` and `unlocked` as the frames do.
//  - **add**: the add page, `/add` (the onboarding-link spec, D7): `status`,
//    `unlock` as the inbox's, and the add gate's ops (`add/gate.ts`): the
//    add link's request read and claimed, the device list, and the
//    `AddMachine` act approved with a passkey ceremony's seed (wiped) and
//    sealed to each machine; and a fresh browser's restore from the person's
//    synced passkey (`addRestoreOpen`, then `addRestoreFinish` or
//    `addRestoreCancel` with the token the open gave, D11). It hears
//    `locked` and `unlocked`.
//  - **restore**: the restore page, `/restore` (D25): the add port narrowed
//    to `RESTORE_OPS` (`add/gate.ts`'s `restoreAsks`): `status`, the
//    restore's three ops, and `addSign` for the reads of the list and its
//    own key wrap alone. Anything else is refused before the add port's own
//    checks. It hears `locked` and `unlocked`, and a restore it opened is
//    cancelled when it goes, as the add port's is.
//
// Only same-origin documents can reach a SharedWorker, so a port is always a
// key-origin page's; what the dashboard sends arrives through the frame.

import type { ErrorCode, FrameEvent, Op, PopupReply, PopupRequest, Reply, Results } from "gruntas-protocol";
import { BrowserDevice, loadModule, registryOrigin } from "./module";
import { KeyError, Keys } from "./keys";
import { Store } from "./store";
import { Pairing, PairingError } from "./pairing.ts";
import { ConfirmationError, Confirmations } from "../popup/confirmations.ts";
import { INBOX_OPS, InboxGate } from "../inbox/gate.ts";
import { ADD_OPS, AddError, AddGate, restoreAsks } from "../add/gate.ts";
import { gruntasOp } from "../assistant/ops.ts";
import { credentialName } from "../passkey/credential.ts";
import { idbNames, namesConflict, namesOpen, namesWrite } from "./names.ts";

type Role = "frame" | "popup" | "pairing" | "inbox" | "add" | "restore";
type Incoming = { id?: unknown; op?: unknown; [field: string]: unknown };

const frames = new Set<MessagePort>();
const pairingPages = new Set<MessagePort>();
const inboxes = new Set<MessagePort>();
/** The add pages' ports and the restore pages'. */
const addPages = new Set<MessagePort>();
/** Pairing ports that relay a pairing themselves (`pairRelay`): /add's, for a first machine's browser. */
const relays = new Set<MessagePort>();
/** Each inbox port's gate: what that page opened, forgotten at every lock. */
const inboxGates = new Set<InboxGate>();

function broadcast(event: FrameEvent): void {
  for (const port of frames) port.postMessage(event);
  if (event.event === "locked") for (const g of inboxGates) g.lock();
  if (event.event === "locked" || event.event === "unlocked") for (const port of [...inboxes, ...addPages]) port.postMessage(event);
}

const gate = new Confirmations({
  keyOrigin: location.origin,
  now: Date.now,
  onOutcome: (requestId, outcome) => broadcast({ kind: "event", event: "confirmation", requestId, outcome }),
});

const keys: Promise<Keys> = (async () => {
  await loadModule();
  const origin = registryOrigin();
  return new Keys(await Store.open(), () => new BrowserDevice(origin), Date.now, () => {
    gate.lock();
    broadcast({ kind: "event", event: "locked" });
  });
})();

/** A module refusal's code, from the words it starts with. */
function codeOf(message: string): ErrorCode {
  if (message.startsWith("user_key_behind")) return "user_key_behind";
  if (/^device_(list_refused|list_reset|removed)/.test(message)) return "device_list_refused";
  if (message.includes("not paired")) return "not_paired";
  return "refused";
}

function failure(e: unknown): { code: ErrorCode; message: string } {
  if (e instanceof KeyError || e instanceof PairingError || e instanceof AddError) return { code: e.code, message: e.message };
  if (e instanceof ConfirmationError) return e.error;
  const message = e instanceof Error ? e.message : String(e);
  return { code: codeOf(message), message };
}

const pairingOf = (k: Keys) =>
  (pairings ??= new Pairing({
    keys: k,
    outgoing(outgoing) {
      // One relay carries a pairing, so the registry never sees a step
      // twice: a page relaying its own first, else one dashboard.
      const relay = relays.values().next().value ?? frames.values().next().value;
      relay?.postMessage({ kind: "event", event: "pairing", outgoing } satisfies FrameEvent);
      return relay !== undefined;
    },
    page(event) {
      for (const p of pairingPages) p.postMessage(event);
    },
    paired: () => void k.status().then((status) => broadcast({ kind: "event", event: "unlocked", status })),
    failure,
  }));
let pairings: Pairing | undefined;

const text = (v: unknown): v is string => typeof v === "string";
const bytes = (v: unknown): v is Uint8Array => v instanceof Uint8Array;

function bad(what: string): never {
  throw new KeyError("bad_request", what);
}

/** A frame `Request`, answered. Everything needing the keys goes through `Keys.use`. */
async function frame(k: Keys, m: Incoming): Promise<Results[Op]> {
  switch (m.op) {
    case "status":
      return k.status();
    case "unlock": {
      const status = await k.unlockWith(m.key);
      broadcast({ kind: "event", event: "unlocked", status });
      return status;
    }
    case "lock": {
      gate.lock();
      const status = await k.lock();
      broadcast({ kind: "event", event: "locked" });
      return status;
    }
    case "openPresence":
    case "openBoard": {
      const { host, sealed } = m;
      if (!text(host) || !bytes(sealed)) bad(`${m.op} takes a host and the sealed bytes`);
      if (m.op === "openPresence") return k.use((d) => d.openPresence(host, sealed));
      const board = await k.use((d) => d.openBoard(host, sealed));
      gate.sawBoard(host, board);
      return board;
    }
    case "openAnswer":
    case "openAnswerRecord": {
      const { command, host, sealed } = m;
      if (!text(command) || !text(host) || !bytes(sealed)) bad(`${m.op} takes a command, a host and the sealed bytes`);
      const answer = await k.use((d) => (m.op === "openAnswer" ? d.openAnswer(command, host, sealed) : d.openAnswerRecord(command, host, sealed)));
      gate.sawAnswer(host, answer);
      return answer;
    }
    case "adoptDeviceList":
      if (!Array.isArray(m.entries)) bad("adoptDeviceList takes the list's entries");
      return k.use((d) => d.adoptDeviceList(m.entries as never));
    case "adoptKeyGeneration":
      if (typeof m.wraps !== "object" || m.wraps === null) bad("adoptKeyGeneration takes the wraps");
      return k.use((d) => d.adoptKeyGeneration(m.wraps as never));
    case "signRequest": {
      const { method, target } = m;
      if (method !== "GET" || !text(target)) throw new KeyError("refused", "only a GET is signed this way");
      return k.use((d) => d.signRequest(method, target, Date.now()));
    }
    case "hostCommand": {
      const { userId, to, command } = m;
      if (!text(userId) || !text(to) || typeof command !== "object" || command === null) bad("hostCommand takes a user, a device and a command");
      return k.use((d) => gate.hostCommand(userId, to, command as never, d));
    }
    case "pairingMessage":
      return pairingOf(k).incoming(m as never);
    case "confirmation":
    case "cancelConfirmation":
      if (!text(m.requestId)) bad(`${m.op} takes a request id`);
      return m.op === "confirmation" ? gate.confirmation(m.requestId) : gate.cancel(m.requestId);
    // The frame rebuilt each from its fields (`frame/allow.ts`); the module
    // holds every one to its rules again.
    case "namesOpen":
      return namesOpen(k, idbNames, m as never);
    case "namesWrite":
      return namesWrite(k, idbNames, m as never);
    case "namesConflict":
      return namesConflict(k, idbNames, m as never);
    default:
      throw new KeyError("refused", `${String(m.op)} is not an operation the key frame answers`);
  }
}

/** A popup's request, answered by the gate: only `confirm` needs the keys, and signs with them. */
async function popup(k: Keys, m: Incoming): Promise<PopupReply> {
  const id = text(m.id) ? m.id : "";
  const op = m.op;
  if ((op !== "pending" && op !== "confirm" && op !== "decline") || !text(m.requestId)) return { id, ok: false, error: { code: "refused", message: "the popup asks pending, confirm or decline, by request id" } };
  const request: PopupRequest = { id, op, requestId: m.requestId };
  if (op !== "confirm") return gate.popup(request, null);
  try {
    return await k.use((d) => gate.popup(request, d));
  } catch (e) {
    if (e instanceof KeyError && e.code === "locked") return gate.popup(request, null);
    throw e;
  }
}

async function pairing(k: Keys, m: Incoming, port: MessagePort): Promise<unknown> {
  if (m.op === "pairRelay") {
    relays.add(port);
    port.addEventListener("close", () => relays.delete(port));
    return null;
  }
  // The page's pairing has ended: a dashboard relays the next one.
  if (m.op === "pairUnrelay") {
    relays.delete(port);
    return null;
  }
  if (m.op === "pairingMessage") {
    if (!relays.has(port)) throw new KeyError("refused", "only a page that relays the pairing hands it the machine's messages");
    return pairingOf(k).incoming(m as never);
  }
  if (m.op === "enroll") {
    if (!bytes(m.credentialId)) bad("enroll takes the passkey's credential id");
    return k.enroll(m.credentialId, m.key);
  }
  if (m.op === "pairBegin") return pairingOf(k).begin(m as never);
  if (m.op === "pairCancel") return pairingOf(k).cancel();
  if (m.op === "pairCheck") return pairingOf(k).check();
  if (m.op === "restorePublish") {
    // The restore blob the pairing sealed (D11), as the signed PUT that keeps it: null when none was (lock mode).
    const id = await k.credential();
    if (!id) throw new KeyError("not_paired", "this browser has no passkey");
    return k.use((d) => d.signRestoreBlob(credentialName(id), Date.now()));
  }
  throw new KeyError("refused", `${String(m.op)} is not an operation the pairing page has`);
}

/** The desktop inbox's request, answered: what it opened is held to its port (`gate`). */
async function inbox(k: Keys, m: Incoming, gate: InboxGate): Promise<unknown> {
  switch (m.op) {
    case "status":
      return k.status();
    case "unlock": {
      const status = await k.unlockWith(m.key);
      broadcast({ kind: "event", event: "unlocked", status });
      return status;
    }
    case "approvalKeyPut": {
      const { userId, seed, record, recordRevision } = m;
      try {
        if (!text(userId) || !bytes(seed) || seed.length !== 32 || !(record === null || record === undefined || bytes(record)) || typeof recordRevision !== "number") bad("approvalKeyPut takes a user, the approval seed, and the record with its revision");
        return await k.use((d) => d.approvalKeyPut(userId, seed, record ?? undefined, recordRevision, Date.now()));
      } finally {
        if (bytes(seed)) seed.fill(0);
      }
    }
    default: {
      if ((INBOX_OPS as readonly unknown[]).includes(m.op)) return gate.answer(m);
      const tab = gruntasOp(k, m);
      if (tab) return tab;
      throw new KeyError("refused", `${String(m.op)} is not an operation the inbox has`);
    }
  }
}

/** The restore each add or restore port opened, by its token: cancelled when the port closes (its tab went). */
const addRestores = new Map<MessagePort, string>();

/** The add page's request, answered; the restore page's, only within `RESTORE_OPS`. */
async function add(k: Keys, m: Incoming, gate: AddGate, port: MessagePort, role: "add" | "restore"): Promise<unknown> {
  if (role === "restore" && !restoreAsks(m)) throw new KeyError("refused", `${String(m.op)} is not an operation the restore page has`);
  switch (m.op) {
    case "status":
      return k.status();
    case "unlock": {
      const status = await k.unlockWith(m.key);
      broadcast({ kind: "event", event: "unlocked", status });
      return status;
    }
    // A fresh browser restored from its passkey (D11): the blob opened with
    // the prompt's approval seed (wiped), then the person's list held to it.
    case "addRestoreOpen": {
      const { credentialId, key, seed, sealed } = m;
      try {
        if (!bytes(credentialId) || credentialId.length === 0 || !bytes(seed) || seed.length !== 32 || !bytes(sealed)) bad("a restore takes the passkey's credential id and key, the approval seed and the blob");
        // A pairing under way in another tab would lose its keys to the restore's passkey, and its code is spent.
        if (pairings?.underWay()) throw new KeyError("refused", "a pairing is under way in another tab: finish or cancel it first");
        const { opened, token } = await k.restoreOpen(credentialId, key, (d) => d.restoreOpen(seed, sealed));
        addRestores.set(port, token);
        return { ...opened, token };
      } finally {
        if (bytes(seed)) seed.fill(0);
      }
    }
    case "addRestoreFinish": {
      if (!Array.isArray(m.entries) || (m.wraps !== null && (typeof m.wraps !== "object" || m.wraps === undefined))) bad("a restore takes the device list's entries, and this browser's key wraps or null");
      if (addRestores.get(port) === m.token) addRestores.delete(port);
      const state = await k.restoreFinish(m.token, (d) => d.restoreFinish(m.entries as never, m.wraps as never));
      void k.status().then((status) => broadcast({ kind: "event", event: "unlocked", status }));
      return state;
    }
    case "addRestoreCancel":
      if (addRestores.get(port) === m.token) addRestores.delete(port);
      await k.restoreCancel(m.token);
      return null;
    default:
      if ((ADD_OPS as readonly unknown[]).includes(m.op)) return gate.answer(m);
      throw new KeyError("refused", `${String(m.op)} is not an operation the add page has`);
  }
}

function gateFor(k: Keys): InboxGate {
  const g = new InboxGate(k, null);
  inboxGates.add(g);
  return g;
}

function serve(port: MessagePort, role: Role): void {
  if (role === "frame") {
    frames.add(port);
    port.addEventListener("close", () => frames.delete(port));
  }
  if (role === "pairing") pairingPages.add(port);
  if (role === "add" || role === "restore") {
    addPages.add(port);
    port.addEventListener("close", () => {
      addPages.delete(port);
      // The tab went with a restore opened: it ends, keeping nothing.
      const token = addRestores.get(port);
      addRestores.delete(port);
      if (token !== undefined) void keys.then((k) => k.restoreCancel(token)).catch(() => {});
    });
  }
  let gate: InboxGate | null = null;
  if (role === "inbox") {
    inboxes.add(port);
    port.addEventListener("close", () => {
      inboxes.delete(port);
      if (gate) inboxGates.delete(gate);
    });
  }
  port.onmessage = async (event: MessageEvent) => {
    const m = (event.data ?? {}) as Incoming;
    const id = text(m.id) ? m.id : "";
    try {
      const k = await keys;
      if (role === "popup") {
        port.postMessage(await popup(k, m));
        return;
      }
      const result = role === "frame" ? await frame(k, m) : role === "inbox" ? await inbox(k, m, (gate ??= gateFor(k))) : role === "add" || role === "restore" ? await add(k, m, new AddGate(k), port, role) : await pairing(k, m, port);
      port.postMessage({ id, ok: true, op: m.op, result } as Reply);
    } catch (e) {
      port.postMessage({ id, ok: false, error: failure(e) });
    }
  };
}

(self as unknown as { onconnect: (e: MessageEvent) => void }).onconnect = (e: MessageEvent) => {
  const port = e.ports[0];
  if (!port) return;
  port.onmessage = (first: MessageEvent) => {
    const hello = (first.data as { hello?: unknown } | null)?.hello;
    if (hello === "frame" || hello === "popup" || hello === "pairing" || hello === "inbox" || hello === "add" || hello === "restore") serve(port, hello);
    else port.close();
  };
  port.start();
};
