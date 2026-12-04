// The confirmation gate (D5, BRD-4), on the worker's side. The module signs
// a steer or a decision answer on any call (`sealHostCommand`); this is
// what stands in front of it. The worker hands every `hostCommand` here:
// `ping` and `lists` are signed at once, `message`, `interrupt` and
// `decide` are staged, and signed only on `confirm` from the popup, which
// arrives on a popup's port and never on the frame's.
//
// What the popup shows is built here, from what the key origin verified
// itself: the machine from the verified device list (`state().devices`),
// the session's summary from a board it opened, the decision's question and
// the option's label from a `lists` answer it opened. Nothing the dashboard
// sent names anything; it only picks ids, and a steer is staged only for a
// session on a board the key origin opened from that machine, a decision
// answer only for a decision (and option) in a `lists` answer it opened from
// that machine, so the popup never shows an id the person cannot check.

import { confirmUrl, type CommandPost, type CommandRequest, type ConfirmationState, type ConfirmationView, type HostCommandResult, type PopupReply, type PopupRequest, type ProtocolError, type Board, type HostAnswer, type State } from "../../../../crates/gruntas-wasm/ts/protocol.ts";

/** The module, as far as the gate uses it. */
export interface Device {
  state(): State;
  sealHostCommand(userId: string, to: string, command: CommandRequest, nowMs: number): CommandPost;
}

export interface ConfirmationsOptions {
  /** The key origin's own origin, for the popup's URL. */
  keyOrigin: string;
  now(): number;
  /** An unguessable id: 128 random bits, in hex (the default). */
  randomId?(): string;
  /** A staged command's outcome, for the frame's `confirmation` event. */
  onOutcome(requestId: string, outcome: Exclude<ConfirmationState, { kind: "pending" }>): void;
  /** How long a staged command waits for the person. */
  ttlMs?: number;
  /** Runs `fn` after `ms`: the expiry's outcome is pushed when it falls due. */
  schedule?(fn: () => void, ms: number): void;
}

/** A label is an agent's words: cleaned as `lists::clean` cleans them, and capped. Shown as text, never HTML. */
export const MAX_LABEL = 200;
/** The most commands waiting for the person at once. */
export const MAX_STAGED = 16;
/** The most kept at all, settled ones included: the oldest settled go first. */
export const MAX_KEPT = 64;

// Unicode 16's Cc, Cf, Zl and Zp, as the device list refuses them in names
// (REFUSED_IN_NAMES in gruntas-core), and the line breaks `clean` turns to
// spaces.
const BREAKS = /[\u{a}\u{d}\u{9}\u{85}\u{2028}\u{2029}]/gu;
const REFUSED = /[\u{0}-\u{1f}\u{7f}-\u{9f}\u{ad}\u{600}-\u{605}\u{61c}\u{6dd}\u{70f}\u{890}-\u{891}\u{8e2}\u{180e}\u{200b}-\u{200f}\u{2028}-\u{202e}\u{2060}-\u{206f}\u{feff}\u{fff9}-\u{fffb}\u{110bd}\u{110cd}\u{13430}-\u{1343f}\u{1bca0}-\u{1bca3}\u{1d173}-\u{1d17a}\u{e0001}\u{e0020}-\u{e007f}]/gu;

export function clean(s: string, most = MAX_LABEL): string {
  const kept = s.replace(BREAKS, " ").replace(REFUSED, "").trim();
  const chars = [...kept];
  return chars.length <= most ? kept : `${chars.slice(0, most - 1).join("")}…`;
}

/** 128 random bits, in lowercase hex: a request id the dashboard cannot guess. */
export function randomId(): string {
  return Array.from(crypto.getRandomValues(new Uint8Array(16)), (b) => b.toString(16).padStart(2, "0")).join("");
}

/**
 * The person's own words, as they will be sent, with every control and
 * format character (a bidi override, a zero-width space) shown as its code
 * point, so what the popup shows reads as the bytes it signs. Line breaks
 * stay line breaks.
 */
export function visible(s: string): string {
  return s.replace(REFUSED, (c) => (c === "\n" ? c : `[U+${c.codePointAt(0)!.toString(16).toUpperCase().padStart(4, "0")}]`));
}

type Steer = Extract<CommandRequest, { type: "message" | "interrupt" | "decide" }>;

interface Staged {
  userId: string;
  to: string;
  command: Steer;
  view: ConfirmationView;
  state: ConfirmationState;
}

interface Decision {
  question: string;
  options: Map<string, string>;
}

const fail = (code: ProtocolError["code"], message: string): ProtocolError => ({ code, message });

export class ConfirmationError extends Error {
  readonly error: ProtocolError;
  constructor(error: ProtocolError) {
    super(error.message);
    this.error = error;
  }
}

export class Confirmations {
  private readonly staged = new Map<string, Staged>();
  /** Session summaries by host, from the boards the key origin opened. */
  private readonly sessions = new Map<string, Map<string, string>>();
  /** Decisions by host, from the `lists` answers the key origin opened. */
  private readonly decisions = new Map<string, Map<string, Decision>>();
  private readonly ttlMs: number;
  private readonly options: ConfirmationsOptions;

  constructor(options: ConfirmationsOptions) {
    this.options = options;
    this.ttlMs = options.ttlMs ?? 5 * 60_000;
  }

  /** A board the worker opened for `host`: its sessions' summaries, for the popup. */
  sawBoard(host: string, board: Board): void {
    const m = new Map<string, string>();
    for (const t of board.tasks) {
      const parts = t.status.message?.parts;
      const text = Array.isArray(parts) ? parts.map((p) => (typeof p === "object" && p !== null && !Array.isArray(p) && typeof p.text === "string" ? p.text : "")).join("") : "";
      m.set(t.id.toLowerCase(), clean(text));
    }
    for (const id of board.sessions) if (!m.has(id.toLowerCase())) m.set(id.toLowerCase(), "");
    this.sessions.set(host, m);
  }

  /** An answer the worker opened from `host`: a `lists` page's decisions, for the popup. */
  sawAnswer(host: string, answer: HostAnswer): void {
    if (answer.type !== "lists" || !Array.isArray(answer.decisions)) return;
    const m = this.decisions.get(host) ?? new Map<string, Decision>();
    for (const d of answer.decisions) {
      if (typeof d !== "object" || d === null || Array.isArray(d) || typeof d.id !== "string" || typeof d.question !== "string") continue;
      const options = new Map<string, string>();
      if (Array.isArray(d.options)) for (const o of d.options) if (typeof o === "object" && o !== null && !Array.isArray(o) && typeof o.id === "string" && typeof o.label === "string") options.set(o.id, clean(o.label));
      m.set(d.id, { question: clean(d.question), options });
    }
    this.decisions.set(host, m);
  }

  /** A `hostCommand`: ping and lists signed now, a steer or a decision answer staged. Throws `ConfirmationError`. */
  hostCommand(userId: string, to: string, command: CommandRequest, device: Device): HostCommandResult {
    if (command.type === "ping" || command.type === "lists") return { kind: "signed", post: device.sealHostCommand(userId, to, command, this.options.now()) };
    // The person's request to the assistant, its ledger and a lower are the
    // Mini App's own (the Telegram spec, D9), and so are the inbox's read
    // and ring (TG09, `inbox/gate.ts`): never sealed on a frame's word.
    if (command.type !== "message" && command.type !== "interrupt" && command.type !== "decide") throw new ConfirmationError(fail("refused", `the key frame sends no ${String(command.type)}`));
    const target = device.state().devices.find((d) => d.id === to);
    if (target === undefined) throw new ConfirmationError(fail("refused", "that device is not on your verified device list"));
    if (target.kind !== "device") throw new ConfirmationError(fail("refused", "a command goes to a machine, not to a browser or the recovery kit"));
    const pending = [...this.staged.values()].filter((s) => s.state.kind === "pending").length;
    if (pending >= MAX_STAGED) throw new ConfirmationError(fail("refused", "too many commands are waiting for confirmation"));
    const requestId = this.options.randomId?.() ?? randomId();
    const expiresAt = this.options.now() + this.ttlMs;
    const view: ConfirmationView = { requestId, action: command.type, target: { id: target.id, name: clean(target.name), os: clean(target.os) }, expiresAt };
    if (command.type === "message" || command.type === "interrupt") {
      const summary = this.sessions.get(to)?.get(command.session.toLowerCase());
      if (summary === undefined) throw new ConfirmationError(fail("refused", "that session is on no board this browser opened from that machine"));
      view.session = summary === "" ? { id: command.session } : { id: command.session, summary };
      if (command.type === "message") view.text = command.text;
    } else {
      const decision = this.decisions.get(to)?.get(command.decision);
      if (decision === undefined) throw new ConfirmationError(fail("refused", "that decision is in no lists answer this browser opened from that machine"));
      view.decision = { id: command.decision, title: decision.question };
      if ("option" in command.choice) {
        const label = decision.options.get(command.choice.option);
        if (label === undefined) throw new ConfirmationError(fail("refused", "that decision has no such option"));
        view.choice = { option: command.choice.option, label };
      } else view.choice = { text: command.choice.text };
    }
    // Declined and expired first: a confirmed one holds the post a frame may still ask for.
    for (const keep of ["confirmed", "pending"]) {
      for (const [id, old] of this.staged) {
        if (this.staged.size < MAX_KEPT) break;
        if (old.state.kind !== "pending" && old.state.kind !== keep) this.staged.delete(id);
      }
    }
    this.staged.set(requestId, { userId, to, command, view, state: { kind: "pending" } });
    (this.options.schedule ?? ((fn, ms) => void setTimeout(fn, ms)))(() => void this.current(requestId), this.ttlMs + 1);
    return { kind: "staged", requestId, confirmUrl: confirmUrl(this.options.keyOrigin, requestId), expiresAt };
  }

  /** Where a staged command stands. */
  confirmation(requestId: string): ConfirmationState {
    const s = this.current(requestId);
    return s === undefined ? { kind: "expired" } : s.state;
  }

  /** The dashboard withdraws a staged command before the click. */
  cancel(requestId: string): ConfirmationState {
    const s = this.current(requestId);
    if (s === undefined) return { kind: "expired" };
    if (s.state.kind === "pending") this.settle(requestId, s, { kind: "declined" });
    return s.state;
  }

  /** A request on a popup's port. `device` is null while locked. */
  popup(request: PopupRequest, device: Device | null): PopupReply {
    const s = this.current(request.requestId);
    if (s === undefined || s.state.kind !== "pending") return { id: request.id, ok: false, error: fail("expired", "this confirmation is over: send it again from the dashboard") };
    switch (request.op) {
      case "pending":
        return { id: request.id, ok: true, op: "pending", result: s.view };
      case "decline":
        this.settle(request.requestId, s, { kind: "declined" });
        return { id: request.id, ok: true, op: "decline", result: { kind: "declined" } };
      case "confirm": {
        if (device === null) return { id: request.id, ok: false, error: fail("locked", "unlock, then send it again") };
        let post: CommandPost;
        try {
          post = device.sealHostCommand(s.userId, s.to, s.command, this.options.now());
        } catch (e) {
          this.settle(request.requestId, s, { kind: "declined" });
          return { id: request.id, ok: false, error: fail("refused", e instanceof Error ? e.message : String(e)) };
        }
        this.settle(request.requestId, s, { kind: "confirmed", post });
        return { id: request.id, ok: true, op: "confirm", result: { kind: "confirmed" } };
      }
    }
  }

  /** Lock: every staged command lapses, and what was seen is forgotten. */
  lock(): void {
    for (const [id, s] of this.staged) if (s.state.kind === "pending") this.settle(id, s, { kind: "expired" });
    this.staged.clear();
    this.sessions.clear();
    this.decisions.clear();
  }

  /** The staged command, expired first when its time is up; forgotten a while after its outcome. */
  private current(requestId: string): Staged | undefined {
    const now = this.options.now();
    for (const [id, s] of this.staged) {
      if (s.state.kind === "pending" && now > s.view.expiresAt) this.settle(id, s, { kind: "expired" });
      if (now > s.view.expiresAt + this.ttlMs) this.staged.delete(id);
    }
    return this.staged.get(requestId);
  }

  private settle(requestId: string, s: Staged, outcome: Exclude<ConfirmationState, { kind: "pending" }>): void {
    s.state = outcome;
    this.options.onOutcome(requestId, outcome);
  }
}
