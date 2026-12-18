// The key frame (D4, BRD-4): the key origin's hidden page inside the
// dashboard. It takes one `MessagePort` from the app origin, and only from
// it, and passes on to the SharedWorker only what `admit` lets through:
// D4's operations, rebuilt from their own fields. Replies come back by the
// frame's own ids, so the dashboard can neither answer for the worker nor
// see another caller's reply; events (a confirmation's outcome, lock,
// unlock, pairing) are passed on as the worker pushed them.
//
// The frame also asks the browser to keep the key origin's storage, where a
// paired browser's sealed keys live (D23): at every `unlocked` the worker
// pushes (a pairing ends in one), and it reads the browser's answer when it
// connects to a paired browser. Either way the dashboard hears a `storage`
// event, so Settings → Devices can say when the browser may clear the keys.
//
// Its `ready` names this browser as the pairing page would ("Brave on
// macOS"), so the dashboard's device bar can say which browser is not paired
// yet (the onboarding-link spec, D25).
//
// The frame holds no key and signs nothing: the worker does, and a steer or
// a decision answer only after the confirmation popup (popup/).

import { PROTOCOL_VERSION, type FrameEvent, type ProtocolError, type Ready, type Reply, type Request } from "../../../../crates/gruntas-wasm/ts/protocol.ts";
import { admit } from "./allow.ts";

/** A `MessagePort` as the frame uses one, the worker's or the dashboard's. */
export interface Port {
  postMessage(message: unknown, transfer?: Transferable[]): void;
  onmessage: ((event: { data: unknown }) => void) | null;
}

/** The `message` event a window gets, as far as the frame reads it. */
export interface WindowMessage {
  origin: string;
  source: unknown;
  data: unknown;
  ports: readonly Port[];
}

export interface FrameOptions {
  /** The frame's window: where the dashboard's connect arrives. */
  window: { parent: unknown; addEventListener(type: "message", listener: (event: WindowMessage) => void): void };
  /** The app origin (`appOrigin(location)`); null answers no one. */
  appOrigin: string | null;
  /** A port to the SharedWorker, introduced as a frame. */
  connectWorker(): Port;
  /**
   * The passkey prompt, which a worker cannot run: what `unlock` carries to
   * the worker besides the op (the key the passkey derives, `{ key }`). A
   * refusal is the dashboard's reply. By default `unlock` carries nothing.
   */
  unlock?(): Promise<Record<string, unknown>>;
  /** The browser's storage manager, as far as D23 asks it (`navigator.storage`); none, no `storage` events. */
  storage?: Storage;
  /** This browser's name as the pairing page names it (`pair.ts`'s `deviceName`), told the dashboard in `Ready` (D25); none, not told. */
  name?: string;
}

/** `navigator.storage`'s two calls the frame makes. */
export interface Storage {
  /** Asks the browser to keep the origin's storage; true once it will. */
  persist(): Promise<boolean>;
  /** Whether it keeps it now, asking nothing. */
  persisted(): Promise<boolean>;
}

/** A frame's id for a worker request: never the dashboard's, which is only echoed back. */
const ID_PREFIX = "frame:";
/** The most requests waiting on the worker at once: more are refused. */
export const MAX_IN_FLIGHT = 256;

export function startFrame(options: FrameOptions): void {
  const { window: win, appOrigin } = options;
  if (appOrigin === null) return;
  let connected = false;

  win.addEventListener("message", (event) => {
    // Only the app origin, and only the window that embeds this frame: a
    // tab or a popup the dashboard opened on the app origin is not it.
    if (connected || event.origin !== appOrigin || event.source !== win.parent) return;
    const data = event.data as { channel?: unknown; version?: unknown } | null;
    if (typeof data !== "object" || data === null || data.channel !== "gruntas/key-frame" || data.version !== PROTOCOL_VERSION) return;
    const dashboard = event.ports[0];
    if (event.ports.length !== 1 || dashboard === undefined) return;
    connected = true;
    relay(dashboard, options);
  });
}

function relay(dashboard: Port, options: FrameOptions): void {
  const worker = options.connectWorker();
  const pending = new Map<string, string | null>();
  let next = 0;
  /** D23: the browser's answer, to the dashboard; a call that throws is a refusal. */
  const storage = (ask: boolean): void => {
    const s = options.storage;
    if (!s) return;
    (ask ? s.persist() : s.persisted()).then(
      (persisted) => persisted === true,
      () => false,
    ).then((persisted) => dashboard.postMessage({ kind: "event", event: "storage", persisted } satisfies FrameEvent));
  };
  const send = (request: Request, dashboardId: string | null): void => {
    if (pending.size >= MAX_IN_FLIGHT) {
      dashboard.postMessage({ id: request.id, ok: false, error: { code: "refused", message: "too many requests in flight" } } satisfies Reply);
      return;
    }
    const id = `${ID_PREFIX}${next++}`;
    pending.set(id, dashboardId);
    const forwarded = { ...request, id };
    if (forwarded.op !== "unlock" || !options.unlock) {
      worker.postMessage(forwarded);
      return;
    }
    // The key goes to the worker in this one message, and the frame keeps no reference to it.
    options.unlock().then(
      (extra) => worker.postMessage({ ...extra, ...forwarded }),
      (e: { code?: ProtocolError["code"]; message?: string }) => {
        pending.delete(id);
        dashboard.postMessage({ id: request.id, ok: false, error: { code: e.code ?? "locked", message: e.message ?? String(e) } } satisfies Reply);
      },
    );
  };

  worker.onmessage = ({ data }) => {
    if (typeof data !== "object" || data === null) return;
    const m = data as { kind?: unknown; id?: unknown };
    if (m.kind === "event") {
      dashboard.postMessage(data);
      if ((data as FrameEvent).event === "unlocked") storage(true);
      return;
    }
    if (typeof m.id !== "string" || !pending.has(m.id)) return;
    const dashboardId = pending.get(m.id)!;
    pending.delete(m.id);
    const reply = data as Reply;
    if (dashboardId === null) {
      // The frame's own status, asked before the first request is taken.
      const ready: Ready = { kind: "ready", version: PROTOCOL_VERSION, status: reply.ok && reply.op === "status" ? reply.result : { locked: true, paired: false, unlockedUntil: null, state: null }, ...(options.name ? { name: options.name } : {}) };
      dashboard.postMessage(ready);
      if (ready.status.paired) storage(false);
      dashboard.onmessage = ({ data }) => {
        const admitted = admit(data);
        if (admitted.ok) send(admitted.request, admitted.request.id);
        else if (admitted.id !== null) dashboard.postMessage({ id: admitted.id, ok: false, error: { code: admitted.code, message: admitted.message } } satisfies Reply);
      };
      return;
    }
    dashboard.postMessage({ ...reply, id: dashboardId });
  };
  worker.postMessage({ hello: "frame" });
  send({ id: "", op: "status" }, null);
}
