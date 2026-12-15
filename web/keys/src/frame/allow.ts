// What the key frame passes on to the worker (D4, BRD-4): exactly the
// protocol's operations, each rebuilt from the fields it names and nothing
// else, so a field the dashboard adds (a machine's name, a body, an origin)
// never reaches the worker. A registry request is a GET of one of the four
// routes D4 allows; a command is one of the five types, as typed fields. The
// module checks all of it again (`allowed`, `command_of` in
// crates/gruntas-wasm): this is the frame's own refusal, in front of it.

import type { CommandRequest, ErrorCode, KeyWraps, ListEntry, NamesChange, NamesRecord, Request } from "../../../../crates/gruntas-wasm/ts/protocol.ts";

export type Admitted = { ok: true; request: Request } | { ok: false; id: string | null; code: ErrorCode; message: string };

/** The ops the frame passes on. Anything else is refused. */
export const OPS = [
  "status",
  "unlock",
  "lock",
  "openPresence",
  "openBoard",
  "openAnswer",
  "openAnswerRecord",
  "adoptDeviceList",
  "adoptKeyGeneration",
  "signRequest",
  "hostCommand",
  "confirmation",
  "cancelConfirmation",
  "pairingMessage",
  "namesOpen",
  "namesWrite",
  "namesConflict",
] as const satisfies readonly Request["op"][];

/** The largest sealed value the frame carries: far above a board's or a long answer's budget. */
const MAX_SEALED = 4 * 1024 * 1024;
/** The longest device list the frame carries, in entries. */
const MAX_ENTRIES = 4096;
const MAX_HEX = 64 * 1024;
const MAX_ID = 64;

class Refusal {
  readonly code: ErrorCode;
  readonly message: string;
  constructor(code: ErrorCode, message: string) {
    this.code = code;
    this.message = message;
  }
}

const bad = (message: string): never => {
  throw new Refusal("bad_request", message);
};
const refuse = (message: string): never => {
  throw new Refusal("refused", message);
};

type Fields = Record<string, unknown>;

function record(v: unknown, what: string): Fields {
  if (typeof v !== "object" || v === null || Array.isArray(v) || ArrayBuffer.isView(v)) bad(`${what} is not an object`);
  return v as Fields;
}

function string(v: unknown, what: string, most: number): string {
  if (typeof v !== "string" || v.length === 0 || v.length > most) bad(`${what} is not a string of 1 to ${most} characters`);
  return v as string;
}

function optional(v: unknown, what: string, most: number): string | null | undefined {
  return v === undefined || v === null ? v : string(v, what, most);
}

/** A device id: 32 lowercase hex digits. */
export const deviceShaped = (s: string): boolean => /^[0-9a-f]{32}$/.test(s);
/** A user id as a path segment: letters, digits, `_` and `-`. */
export const userShaped = (s: string): boolean => /^[A-Za-z0-9_-]{1,64}$/.test(s);
/** A command or a decision id: a lowercase UUID. */
export const uuidShaped = (s: string): boolean => /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/.test(s);
/** A session id as the core takes it: a UUID, either case. */
const sessionShaped = (s: string): boolean => /^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$/.test(s);

function id(v: unknown, what: string, shaped: (s: string) => boolean): string {
  const s = string(v, what, 64);
  if (!shaped(s)) bad(`${what} is not shaped as one`);
  return s;
}

function sealed(v: unknown): Uint8Array {
  if (!(v instanceof Uint8Array) || v.byteLength === 0 || v.byteLength > MAX_SEALED) bad("sealed is not a Uint8Array of 1 byte to 4 MiB");
  // A copy: the worker gets bytes no one else holds a view of.
  return new Uint8Array(v as Uint8Array);
}

function hex(v: unknown, what: string): string {
  const s = string(v, what, MAX_HEX);
  if (!/^(?:[0-9a-f]{2})+$/.test(s)) bad(`${what} is not lowercase hex`);
  return s;
}

/**
 * A GET target the key origin signs (D4): the person's device list (a page
 * of it by `after`), a device's wrapped key (the module holds it to this
 * browser's own), a command's answer and answer record, and the person's
 * machine names record (MN05). Never a POST, never pairing, relay tickets,
 * API keys, leases or artifacts.
 */
export function allowedTarget(target: string): boolean {
  const [path, query, ...rest] = target.split("?");
  if (path === undefined || rest.length > 0) return false;
  const segs = path.split("/");
  if (segs.length === 6 && query === undefined && segs[0] === "" && segs[1] === "v1" && segs[2] === "users" && userShaped(segs[3]!) && segs[4] === "records" && segs[5] === "machine_names") return true;
  if (segs.length < 5 || segs[0] !== "" || segs[1] !== "v1" || segs[2] !== "users" || !userShaped(segs[3]!) || segs[4] !== "devices") return false;
  const tail = segs.slice(5);
  if (tail.length === 0) return query === undefined || /^after=[0-9]{1,18}$/.test(query);
  if (query !== undefined) return false;
  if (tail.length === 2 && tail[1] === "key") return deviceShaped(tail[0]!);
  if ((tail.length === 3 || (tail.length === 4 && tail[3] === "answer_record")) && tail[1] === "commands") return deviceShaped(tail[0]!) && uuidShaped(tail[2]!);
  return false;
}

function command(v: unknown): CommandRequest {
  const c = record(v, "command");
  switch (c.type) {
    case "ping": {
      const session = optional(c.session, "session", 128);
      return session === undefined ? { type: "ping" } : { type: "ping", session };
    }
    case "lists":
      return { type: "lists", project: optional(c.project, "project", 1200) ?? null, key: optional(c.key, "key", 400) ?? null, page: optional(c.page, "page", 128) ?? null };
    case "decide": {
      const choice = record(c.choice, "choice");
      const has = (k: string) => choice[k] !== undefined;
      if (has("option") === has("text")) bad("a choice is an option or a text, not both");
      const picked = has("option") ? { option: string(choice.option, "option", 1) } : { text: string(choice.text, "text", 4000) };
      return { type: "decide", decision: id(c.decision, "decision", uuidShaped), choice: picked };
    }
    case "message":
      return { type: "message", session: id(c.session, "session", sessionShaped), text: string(c.text, "text", 8 * 1024) };
    case "interrupt":
      return { type: "interrupt", session: id(c.session, "session", sessionShaped) };
    default:
      return refuse("the key origin signs only ping, lists, decide, message and interrupt");
  }
}

function entries(v: unknown): ListEntry[] {
  if (!Array.isArray(v) || v.length === 0 || v.length > MAX_ENTRIES) bad("entries is not a list of 1 to 4096 entries");
  return (v as unknown[]).map((e, i) => {
    const r = record(e, `entry ${i}`);
    return { entry: hex(r.entry, `entry ${i}`), signatures: hex(r.signatures, `entry ${i}'s signatures`) };
  });
}

function wraps(v: unknown): KeyWraps {
  const r = record(v, "wraps");
  if (typeof r.generation !== "number" || !Number.isSafeInteger(r.generation) || r.generation < 1) bad("generation is not a whole number from 1");
  if (!Array.isArray(r.links) || r.links.length > 4096) bad("links is not a list");
  return { generation: r.generation as number, wrappedKey: hex(r.wrappedKey, "wrappedKey"), links: (r.links as unknown[]).map((l, i) => hex(l, `link ${i}`)) };
}

/** The longest name or alias the frame carries: the module holds it to D5 (64 characters) and says so in the CLI's words. */
const MAX_NAME_TEXT = 1024;

/** Text the module refuses in its own words, an empty one too. */
function nameText(v: unknown, what: string): string {
  if (typeof v !== "string" || v.length > MAX_NAME_TEXT) bad(`${what} is not a string of at most ${MAX_NAME_TEXT} characters`);
  return v as string;
}

function namesRecord(v: unknown): NamesRecord | null {
  if (v === null) return null;
  const r = record(v, "record");
  if (typeof r.revision !== "number" || !Number.isSafeInteger(r.revision) || r.revision < 1) bad("a record's revision is a whole number from 1");
  return { sealed: sealed(r.sealed), revision: r.revision as number };
}

/** MagicDNS names by device id. */
function tailscale(v: unknown): Record<string, string> | undefined {
  if (v === undefined || v === null) return undefined;
  const r = record(v, "tailscale");
  const entries = Object.entries(r);
  if (entries.length > MAX_ENTRIES) bad("tailscale names too many machines");
  return Object.fromEntries(entries.map(([d, dns]) => [id(d, "a tailscale device", deviceShaped), string(dns, "a MagicDNS name", 253)]));
}

function change(v: unknown): NamesChange {
  const c = record(v, "change");
  switch (c.op) {
    case "rename":
      return { op: "rename", name: nameText(c.name, "name") };
    case "clear":
    case "undo":
      return { op: c.op };
    case "aliasAdd":
    case "aliasRemove":
      return { op: c.op, alias: nameText(c.alias, "alias") };
    default:
      return bad("a change is a rename, clear, undo, aliasAdd or aliasRemove");
  }
}

/** The dashboard's message, as the worker may see it, or why not. */
export function admit(data: unknown): Admitted {
  let rid: string | null = null;
  try {
    const m = record(data, "the request");
    rid = string(m.id, "id", MAX_ID);
    const op = m.op;
    if (typeof op !== "string" || !(OPS as readonly string[]).includes(op)) refuse(`${String(op)} is not an operation the key origin answers`);
    const request = build(rid, op as Request["op"], m);
    return { ok: true, request };
  } catch (e) {
    if (e instanceof Refusal) return { ok: false, id: rid, code: e.code, message: e.message };
    return { ok: false, id: rid, code: "bad_request", message: "the request does not read" };
  }
}

function build(id_: string, op: Request["op"], m: Fields): Request {
  switch (op) {
    case "status":
    case "unlock":
    case "lock":
      return { id: id_, op };
    case "openPresence":
    case "openBoard":
      return { id: id_, op, host: id(m.host, "host", deviceShaped), sealed: sealed(m.sealed) };
    case "openAnswer":
    case "openAnswerRecord":
      return { id: id_, op, command: id(m.command, "command", uuidShaped), host: id(m.host, "host", deviceShaped), sealed: sealed(m.sealed) };
    case "adoptDeviceList":
      return { id: id_, op, entries: entries(m.entries) };
    case "adoptKeyGeneration":
      return { id: id_, op, wraps: wraps(m.wraps) };
    case "signRequest": {
      if (m.method !== "GET") refuse("the key origin signs only a GET; a command's POST is a hostCommand");
      const target = string(m.target, "target", 512);
      if (!allowedTarget(target)) refuse(`the key origin signs no GET ${target}`);
      return { id: id_, op, method: "GET", target };
    }
    case "hostCommand":
      return { id: id_, op, userId: id(m.userId, "userId", userShaped), to: id(m.to, "to", deviceShaped), command: command(m.command) };
    case "confirmation":
    case "cancelConfirmation":
      return { id: id_, op, requestId: string(m.requestId, "requestId", MAX_ID) };
    case "pairingMessage": {
      if (m.step === "ended") return { id: id_, op, step: "ended" };
      if (m.step === "open") return { id: id_, op, step: "open", machine: id(m.machine, "machine", deviceShaped) };
      if (m.step !== "spake" && m.step !== "reply") bad("a pairing message is a spake, a reply, an end or an open pairing");
      return { id: id_, op, step: m.step as "spake" | "reply", message: sealed(m.message) };
    }
    case "namesOpen":
    case "namesConflict": {
      const ts = tailscale(m.tailscale);
      return { id: id_, op, userId: id(m.userId, "userId", userShaped), record: namesRecord(m.record), ...(ts ? { tailscale: ts } : {}) };
    }
    case "namesWrite": {
      const ts = tailscale(m.tailscale);
      return { id: id_, op, userId: id(m.userId, "userId", userShaped), record: namesRecord(m.record), ...(ts ? { tailscale: ts } : {}), device: id(m.device, "device", deviceShaped), change: change(m.change) };
    }
  }
}
