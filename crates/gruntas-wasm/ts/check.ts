// Type-checked, never run (`make wasm-check`): the typings accept what the
// worker, the frame and the dashboard will send, and each switch below is
// exhaustive, so a shape added to the protocol fails here until it is
// handled.

import { confirmUrl, PROTOCOL_VERSION, type ConfirmationState, type HostCommandResult, type Reply, type Request, type _OpsMatch } from "./protocol";
import { BrowserDevice } from "./gruntas_wasm";

const opsMatch: _OpsMatch = true;

export function handle(r: Request): string {
  switch (r.op) {
    case "status":
    case "unlock":
    case "lock":
      return r.op;
    case "openPresence":
    case "openBoard":
      return r.host;
    case "openAnswer":
    case "openAnswerRecord":
      return r.command;
    case "adoptDeviceList":
      return String(r.entries.length);
    case "adoptKeyGeneration":
      return String(r.wraps.generation);
    case "signRequest":
      return r.target;
    case "hostCommand":
      return r.command.type;
    case "confirmation":
    case "cancelConfirmation":
      return r.requestId;
    case "pairingMessage":
      return r.step;
    case "namesOpen":
    case "namesConflict":
      return r.userId;
    case "namesWrite":
      return r.change.op;
  }
}

export function show(reply: Reply): string {
  if (!reply.ok) return reply.error.code;
  switch (reply.op) {
    case "hostCommand":
      return (reply.result satisfies HostCommandResult).kind;
    case "openPresence":
      return reply.result.name;
    case "openBoard":
      return reply.result.publishedAt;
    case "signRequest":
      return reply.result.headers["X-Krowk-Signature"];
    case "namesWrite":
    case "namesConflict":
      return reply.result.outcome === "signed" ? reply.result.request.target : reply.result.outcome === "refused" ? reply.result.code : reply.result.message;
    default:
      return reply.op;
  }
}

export function outcome(c: ConfirmationState): string {
  switch (c.kind) {
    case "pending":
    case "declined":
    case "expired":
      return c.kind;
    case "confirmed":
      return c.post.commandId;
  }
}

// The module, as the worker uses it.
export function pair(device: BrowserDevice, code: string): Uint8Array {
  const hello = device.pairStart("Firefox on Linux", "linux", "user", "00112233445566778899aabbccddeeff", code);
  for (const w of device.takeWrites()) if (w.bytes) w.bytes.byteLength;
  return hello;
}

export const sample: Request[] = [
  { id: "1", op: "hostCommand", userId: "u", to: "d", command: { type: "ping" } },
  { id: "2", op: "hostCommand", userId: "u", to: "d", command: { type: "decide", decision: "x", choice: { option: "a" } } },
  { id: "3", op: "signRequest", method: "GET", target: "/v1/users/u/devices" },
];

// @ts-expect-error a POST is never signed through `signRequest`
export const post: Request = { id: "4", op: "signRequest", method: "POST", target: "/v1/users/u/devices" };
// @ts-expect-error a host command carries typed fields, not a start
export const start: Request = { id: "5", op: "hostCommand", userId: "u", to: "d", command: { type: "start", cwd: "/" } };

export const version: 1 = PROTOCOL_VERSION;
export const url: string = confirmUrl("https://keys.gruntas.com", "abc");
