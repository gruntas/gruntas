// The key origin's SharedWorker, `/worker.js` (D4, D7): one per browser,
// behind every key frame, confirmation popup and pairing page, holding the
// unlocked keys for all of them (`keys.ts`).
//
// Each port's first message says who is on it, `{ hello: "frame" | "popup" |
// "pairing" }`, and the port answers only that one's messages:
//
//  - **frame**: protocol.ts's `Request`s, answered with `Reply`s, and
//    `FrameEvent`s pushed. `unlock` arrives with the key the frame derived
//    from the passkey (`passkey/passkey.ts`), as `key`.
//  - **pairing**: `enroll`, with the new passkey's credential id and key.
//    The pairing operations themselves are the pairing page's to add.
//  - **popup**: the confirmation's, which the confirmation gate answers.
//
// Only same-origin documents can reach a SharedWorker, so a port is always a
// key-origin page's; what the dashboard sends arrives through the frame.

import type { ErrorCode, FrameEvent, Op, Reply, Results } from "gruntas-protocol";
import { BrowserDevice, loadModule, registryOrigin } from "./module";
import { KeyError, Keys } from "./keys";
import { Store } from "./store";

type Role = "frame" | "popup" | "pairing";
type Incoming = { id?: unknown; op?: unknown; [field: string]: unknown };

const frames = new Set<MessagePort>();

function broadcast(event: FrameEvent): void {
  for (const port of frames) port.postMessage(event);
}

const keys: Promise<Keys> = (async () => {
  await loadModule();
  const origin = registryOrigin();
  return new Keys(await Store.open(), () => new BrowserDevice(origin), Date.now, () => broadcast({ kind: "event", event: "locked" }));
})();

/** A module refusal's code, from the words it starts with. */
function codeOf(message: string): ErrorCode {
  if (message.startsWith("user_key_behind")) return "user_key_behind";
  if (/^device_(list_refused|list_reset|removed)/.test(message)) return "device_list_refused";
  if (message.includes("not paired")) return "not_paired";
  return "refused";
}

function failure(e: unknown): { code: ErrorCode; message: string } {
  if (e instanceof KeyError) return { code: e.code, message: e.message };
  const message = e instanceof Error ? e.message : String(e);
  return { code: codeOf(message), message };
}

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
      const status = await k.lock();
      broadcast({ kind: "event", event: "locked" });
      return status;
    }
    case "openPresence":
    case "openBoard": {
      const { host, sealed } = m;
      if (!text(host) || !bytes(sealed)) bad(`${m.op} takes a host and the sealed bytes`);
      return k.use((d) => (m.op === "openPresence" ? d.openPresence(host, sealed) : d.openBoard(host, sealed)));
    }
    case "openAnswer":
    case "openAnswerRecord": {
      const { command, host, sealed } = m;
      if (!text(command) || !text(host) || !bytes(sealed)) bad(`${m.op} takes a command, a host and the sealed bytes`);
      return k.use((d) => (m.op === "openAnswer" ? d.openAnswer(command, host, sealed) : d.openAnswerRecord(command, host, sealed)));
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
    default:
      // hostCommand, confirmation and cancelConfirmation are the
      // confirmation gate's; anything else is not on the allowlist.
      throw new KeyError("refused", `${String(m.op)} is not an operation the key frame answers`);
  }
}

async function pairing(k: Keys, m: Incoming): Promise<unknown> {
  if (m.op === "enroll") {
    if (!bytes(m.credentialId)) bad("enroll takes the passkey's credential id");
    return k.enroll(m.credentialId, m.key);
  }
  throw new KeyError("refused", `${String(m.op)} is not an operation the pairing page has`);
}

function serve(port: MessagePort, role: Role): void {
  if (role === "frame") {
    frames.add(port);
    port.addEventListener("close", () => frames.delete(port));
  }
  port.onmessage = async (event: MessageEvent) => {
    const m = (event.data ?? {}) as Incoming;
    const id = text(m.id) ? m.id : "";
    try {
      const k = await keys;
      const result = role === "frame" ? await frame(k, m) : role === "pairing" ? await pairing(k, m) : bad("the confirmation popup is answered by the confirmation gate");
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
    if (hello === "frame" || hello === "popup" || hello === "pairing") serve(port, hello);
    else port.close();
  };
  port.start();
};
