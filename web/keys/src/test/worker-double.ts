// A stand-in for the key origin's SharedWorker, for the frame's and the
// popup's tests: the worker's side of protocol.ts, as far as they use it,
// with the real confirmation gate (popup/confirmations.ts) in front of a
// module double that records what it signed.

import { after } from "node:test";
import type { CommandPost, CommandRequest, PopupRequest, Reply, Request, State } from "../../../../crates/gruntas-wasm/ts/protocol.ts";
import { ConfirmationError, Confirmations, type Device } from "../popup/confirmations.ts";
import type { Port } from "../frame/frame.ts";

export const HOST = "0123456789abcdef0123456789abcdef";
export const OTHER_BROWSER = "fedcba9876543210fedcba9876543210";
export const ME = "00112233445566778899aabbccddeeff";
export const SESSION = "6f1c2d3e-4a5b-4c6d-8e7f-0a1b2c3d4e5f";
export const DECISION = "1b2c3d4e-5f60-4172-8394-a5b6c7d8e9f0";

export class DeviceDouble implements Device {
  signed: { userId: string; to: string; command: CommandRequest }[] = [];
  state(): State {
    return {
      device: { id: ME, devicePublic: "", signingPublic: "" },
      paired: true,
      heldGeneration: 1,
      listGeneration: 1,
      listSeq: 3,
      devices: [
        { id: HOST, name: "Studio", os: "macos", kind: "device", own: false },
        { id: OTHER_BROWSER, name: "Firefox on Linux", os: "linux", kind: "browser", own: false },
        { id: ME, name: "Chrome on macOS", os: "macos", kind: "browser", own: true },
      ],
    };
  }
  sealHostCommand(userId: string, to: string, command: CommandRequest): CommandPost {
    this.signed.push({ userId, to, command });
    return { commandId: `c${this.signed.length}`, to, request: { method: "POST", target: `/v1/users/${userId}/devices/${to}/commands`, body: "{}", headers: { "X-Krowk-Device": ME, "X-Krowk-Timestamp": "1", "X-Krowk-Signature": "00", "X-Krowk-Signature-Version": "2" } } };
  }
}

export class WorkerDouble {
  readonly device = new DeviceDouble();
  /** Every request a frame port carried to the worker, as it arrived. */
  readonly seen: unknown[] = [];
  now = 1_000_000;
  /** What the gate scheduled, for a test to run when it says the time has come. */
  readonly scheduled: (() => void)[] = [];
  readonly confirmations: Confirmations;
  private readonly frames: Port[] = [];

  constructor() {
    this.confirmations = new Confirmations({
      keyOrigin: "https://keys.gruntas.com",
      now: () => this.now,
      schedule: (fn) => void this.scheduled.push(fn),
      onOutcome: (requestId, outcome) => {
        for (const f of this.frames) f.postMessage({ kind: "event", event: "confirmation", requestId, outcome });
      },
    });
  }

  /** An event the worker pushes to every frame. */
  push(event: unknown): void {
    for (const f of this.frames) f.postMessage(event);
  }

  /** A new port to the worker, as `new SharedWorker(...).port` gives one. */
  connect(): Port {
    const { port1, port2 } = channel();
    let role: string | null = null;
    port2.onmessage = ({ data }) => {
      if (role === null) {
        role = (data as { hello?: string }).hello ?? "unknown";
        if (role === "frame") this.frames.push(port2 as unknown as Port);
        return;
      }
      if (role === "frame") {
        this.seen.push(data);
        port2.postMessage(this.frame(data as Request));
      } else if (role === "popup") port2.postMessage(this.confirmations.popup(data as PopupRequest, this.device));
    };
    return port1 as unknown as Port;
  }

  private frame(r: Request): Reply {
    try {
      switch (r.op) {
        case "status":
          return { id: r.id, ok: true, op: "status", result: { locked: false, paired: true, unlockedUntil: this.now + 86_400_000, state: this.device.state() } };
        case "hostCommand":
          return { id: r.id, ok: true, op: "hostCommand", result: this.confirmations.hostCommand(r.userId, r.to, r.command, this.device) };
        case "confirmation":
          return { id: r.id, ok: true, op: "confirmation", result: this.confirmations.confirmation(r.requestId) };
        case "cancelConfirmation":
          return { id: r.id, ok: true, op: "cancelConfirmation", result: this.confirmations.cancel(r.requestId) };
        case "openBoard": {
          const board = { device: r.host, publishedAt: "2026-11-30T00:00:00Z", sessions: [SESSION], tasks: [{ id: SESSION, status: { state: "TASK_STATE_WORKING" as const, message: { messageId: "m", role: "ROLE_AGENT", parts: [{ text: "storefront" }] }, timestamp: "2026-11-30T00:00:00Z" }, metadata: {} }], loadHistory: [{ at: "2026-11-30T00:00:00Z", inUse: 1, total: 4, percent: 25 }] };
          this.confirmations.sawBoard(r.host, board);
          return { id: r.id, ok: true, op: "openBoard", result: board };
        }
        case "openAnswer": {
          const answer = { type: "lists" as const, at: "2026-11-30T00:00:00Z", decisions: [{ id: DECISION, question: "Ship the release?", options: [{ id: "a", label: "Ship it" }, { id: "b", label: "Wait" }] }] };
          this.confirmations.sawAnswer(r.host, answer);
          return { id: r.id, ok: true, op: "openAnswer", result: answer };
        }
        default:
          return { id: r.id, ok: false, error: { code: "internal", message: `the double does not answer ${r.op}` } };
      }
    } catch (e) {
      if (e instanceof ConfirmationError) return { id: r.id, ok: false, error: e.error };
      throw e;
    }
  }
}

/** A `MessageChannel` whose ports do not keep the test process alive. */
export function channel(): MessageChannel {
  const c = new MessageChannel();
  open.push(c);
  return c;
}

const open: MessageChannel[] = [];
// An open port keeps node's test process alive: close them all once a file's tests ran.
after(() => {
  for (const c of open) c.port1.close();
});

/** Lets queued port messages land. */
export const settle = (): Promise<void> => new Promise((r) => setTimeout(r, 50));

/** Waits for `ready()` to hold, for up to five seconds. */
export async function until(ready: () => boolean): Promise<void> {
  for (let waited = 0; !ready(); waited += 10) {
    if (waited > 5000) throw new Error("timed out");
    await new Promise((r) => setTimeout(r, 10));
  }
}

// A port's first message takes node a while to set up: once here, not in a test's budget.
{
  const { port1, port2 } = new MessageChannel();
  await new Promise((r) => {
    port2.onmessage = r;
    port1.postMessage(0);
  });
  port1.close();
}
