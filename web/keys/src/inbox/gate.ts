// The inbox's side of the worker (the Telegram spec, D2, D9, D10): the ops
// the inbox page asks of the keys, behind the rule the browser device has
// always kept — a steer or an answer is signed only for what the key origin
// itself opened. A decision is answered only if a `lists` answer this worker
// opened from that machine holds it (and only with one of its options); a
// session is messaged, interrupted or read only if a board this worker
// opened from that machine lists it. Every command carries `via`.
//
// In the Mini App the page's own button is the confirmation (D2): there is
// no popup, so the gate signs at once what passes it. A permission prompt's
// Allow (D12) is a step-up: the approval is made here, over the input hash
// computed here from the prompt this worker opened, under the assistant
// epoch this worker opened, with the seed a fresh biometric just derived.
//
// The Mini App's worker (`tg/worker.ts`) runs it; the desktop inbox (TG10)
// can run it in the browser device's worker the same way.

import type { BrowserDevice, CommandPost, CommandRequest, HostAnswer, ListEntry } from "gruntas-wasm";
import type { Keys } from "../worker/keys.ts";
import { KeyError } from "../worker/keys.ts";
import { listsOf, sessionsOf, type Decision } from "./model.ts";
import { allowedTarget } from "../frame/allow.ts";

type Incoming = { op?: unknown; [field: string]: unknown };
const text = (v: unknown): v is string => typeof v === "string";
const bytes = (v: unknown): v is Uint8Array => v instanceof Uint8Array;
const bad = (what: string): never => {
  throw new KeyError("bad_request", what);
};
const refuse = (what: string): never => {
  throw new KeyError("refused", what);
};

/** What `via` the Mini App's commands carry (D10): a label, never authority. */
export const VIA_TELEGRAM = "telegram";

/** The ops the gate answers; the worker passes anything else on, or refuses it. */
export const INBOX_OPS = ["inboxState", "inboxSign", "inboxAdoptDeviceList", "inboxOpenBoard", "inboxOpenAnswer", "inboxOpenAssistant", "inboxCommand", "inboxStoreOpen", "inboxStoreKeys", "inboxStoreFeed", "inboxStoreView", "inboxStoreCache", "inboxStoreAnswer", "inboxStoreUnsent"] as const;

/** A board's or a record's GET, beyond the routes the key frame signs: what the inbox reads, the central store's feed and its id key among them. */
function inboxTarget(target: string): boolean {
  if (allowedTarget(target)) return true;
  return /^\/v1\/users\/[A-Za-z0-9_-]{1,64}\/(devices\/[0-9a-f]{32}\/status_board|records\/(notebook|assistantV2|approvalKeys|id_key)|state\/feed\?since=\d{1,18}&wait=\d{1,2})$/.test(target);
}

/** A revision or a cursor as the module takes it: a whole number, 0 for none. */
const whole = (v: unknown): number => (typeof v === "number" && Number.isSafeInteger(v) && v >= 0 ? v : 0);
const optBytes = (v: unknown): Uint8Array | undefined => (v === null || v === undefined ? undefined : bytes(v) ? v : bad("a record is its sealed bytes"));

export class InboxGate {
  /** Sessions by machine, from the boards opened. */
  private readonly sessions = new Map<string, Set<string>>();
  /** Decisions by machine, from the `lists` answers opened. */
  private readonly decisions = new Map<string, Map<string, Decision>>();
  /** The assistant record's epoch, as last opened: what a step-up is approved under. */
  private epoch: number | null = null;
  private readonly keys: Keys;
  private readonly via: string | null;
  private readonly now: () => number;

  constructor(keys: Keys, via: string | null, now: () => number = Date.now) {
    this.keys = keys;
    this.via = via;
    this.now = now;
  }

  /** The keys locked: what was opened before is forgotten, so nothing is signed on it after an unlock. */
  lock(): void {
    this.sessions.clear();
    this.decisions.clear();
    this.epoch = null;
  }

  answer(m: Incoming): Promise<unknown> {
    switch (m.op) {
      case "inboxState":
        return this.keys.use((d) => d.state());
      case "inboxSign": {
        const { target } = m;
        if (!text(target) || !inboxTarget(target)) refuse(`the inbox signs no GET ${String(target)}`);
        return this.keys.use((d) => d.signRequest("GET", target as string, this.now()));
      }
      case "inboxAdoptDeviceList":
        if (!Array.isArray(m.entries)) bad("the device list's entries, please");
        return this.keys.use((d) => d.adoptDeviceList(m.entries as ListEntry[]));
      case "inboxOpenBoard": {
        const { host, sealed } = m;
        if (!text(host) || !bytes(sealed)) bad("a board takes a host and the sealed bytes");
        return this.keys.use((d) => {
          const board = d.openBoard(host as string, sealed as Uint8Array);
          this.sessions.set(host as string, new Set(sessionsOf(board).map((s) => s.id)));
          return board;
        });
      }
      case "inboxOpenAnswer": {
        const { command, host, sealed, record } = m;
        if (!text(command) || !text(host) || !bytes(sealed)) bad("an answer takes a command, a host and the sealed bytes");
        return this.keys.use((d) => {
          const a = record === true ? d.openAnswerRecord(command as string, host as string, sealed as Uint8Array) : d.openAnswer(command as string, host as string, sealed as Uint8Array);
          this.saw(host as string, a);
          return a;
        });
      }
      case "inboxOpenAssistant": {
        const { userId, record, recordRevision, notebook, notebookRevision } = m;
        if (!text(userId)) bad("the assistant's records take a user");
        const opt = (v: unknown) => (v === null || v === undefined ? undefined : bytes(v) ? v : bad("a record is its sealed bytes"));
        const rev = (v: unknown) => (typeof v === "number" ? v : 0);
        return this.keys.use((d) => {
          const view = d.openAssistant(userId as string, opt(record), rev(recordRevision), opt(notebook), rev(notebookRevision), this.now());
          this.epoch = view.epoch;
          return view;
        });
      }
      case "inboxCommand":
        return this.command(m);
      // The central store (central state D20): opened from the cache the page kept, keyed, caught up, drawn, kept.
      case "inboxStoreOpen": {
        if (!text(m.userId)) bad("the store opens for a user");
        return this.keys.use((d) => d.storeOpen(m.userId as string, optBytes(m.cache), this.now()));
      }
      case "inboxStoreKeys":
        return this.keys.use((d) => d.storeKeys(optBytes(m.idKey), whole(m.idKeyRevision), optBytes(m.approvalKeys), whole(m.approvalRevision), this.now()));
      case "inboxStoreFeed":
        if (!bytes(m.body)) bad("a feed page is the registry's answer, as bytes");
        return this.keys.use((d) => d.storeFeed(whole(m.since), m.body as Uint8Array, this.now()));
      case "inboxStoreView":
        return this.keys.use((d) => d.storeView(this.now()));
      case "inboxStoreCache":
        return this.keys.use((d) => d.storeCache());
      case "inboxStoreAnswer":
        return this.storeAnswer(m);
      case "inboxStoreUnsent":
        if (!text(m.answer)) bad("an answer is named by its id");
        return this.keys.use((d) => d.storeUnsent(m.answer as string));
      default:
        return refuse(`${String(m.op)} is not an operation the inbox has`);
    }
  }

  private saw(host: string, a: HostAnswer): void {
    if (a.type === "lists") {
      // Pages add up: each holds a part of the machine's decisions.
      const m = this.decisions.get(host) ?? new Map<string, Decision>();
      for (const d of listsOf(a).decisions) m.set(d.id, d);
      this.decisions.set(host, m);
    } else if (a.type === "decided") {
      const d = listsOf({ type: "lists", decisions: [a as never] } as HostAnswer).decisions[0];
      if (d) this.decisions.get(host)?.set(d.id, d);
    }
  }

  /**
   * A person's answer to a decision in the store (central state D12, D15): an intent the module seals only
   * for a list it opened, approved by the key from `seed`, which a fresh passkey or Face ID ceremony derived.
   * With no seed there is nothing to approve it with, so nothing is sealed: free text or an option alike.
   */
  private async storeAnswer(m: Incoming): Promise<unknown> {
    const { userId, list, decision, choice, seed } = m;
    try {
      if (!text(userId) || !text(list) || !text(decision) || typeof choice !== "object" || choice === null) bad("an answer takes a user, a list, a decision and a choice");
      if (!bytes(seed) || seed.length !== 32) refuse("an answer from here is approved with your passkey or Face ID: confirm it first");
      const c = choice as Record<string, unknown>;
      const typed = text(c.option) ? { option: c.option } : text(c.text) ? { text: c.text } : refuse("an answer is one of the options, or words of your own");
      return await this.keys.use((d) => d.storeAnswer(userId as string, list as string, decision as string, typed, seed as Uint8Array, this.via ?? undefined, this.now()));
    } finally {
      if (bytes(seed)) seed.fill(0);
    }
  }

  /** A command for `to`, held to what this worker opened from it; a permission Allow approved with `seed`, which is wiped. */
  private async command(m: Incoming): Promise<CommandPost> {
    const { userId, to, command, seed } = m;
    try {
      if (!text(userId) || !text(to) || typeof command !== "object" || command === null) bad("a command takes a user, a machine and the command");
      const c = command as Record<string, unknown>;
      const session = () => {
        if (!text(c.session) || !this.sessions.get(to as string)?.has(c.session.toLowerCase())) refuse("that session is not on a board the inbox opened from that machine");
        return c.session as string;
      };
      let request: CommandRequest;
      let allow: Decision | null = null;
      switch (c.type) {
        case "lists":
          request = { type: "lists", page: text(c.page) ? c.page : null };
          break;
        case "ping":
          // What the Mini App's Settings reads a machine's remote level from (the chat-first Telegram spec, D10).
          request = { type: "ping", session: null };
          break;
        case "ring":
          if (!text(c.nonce)) bad("a ring names its nonce");
          request = { type: "ring", nonce: c.nonce as string };
          break;
        case "message":
          if (!text(c.text)) bad("a message is text");
          request = { type: "message", session: session(), text: c.text as string, via: this.via };
          break;
        case "interrupt":
          request = { type: "interrupt", session: session(), via: this.via };
          break;
        case "read":
          request = { type: "read", session: session(), page: text(c.page) ? c.page : null };
          break;
        case "decide": {
          const d = text(c.decision) ? this.decisions.get(to as string)?.get(c.decision) : undefined;
          if (!d) return refuse("that decision is not in a lists answer the inbox opened from that machine");
          const choice = c.choice as Record<string, unknown> | undefined;
          if (text(choice?.option)) {
            if (!d.options.some((o) => o.id === choice.option)) refuse("that is not one of the decision's options");
            if (d.permission && choice.option === "a") allow = d;
            request = { type: "decide", decision: d.id, choice: { option: choice.option }, via: this.via };
          } else if (text(choice?.text) && !d.permission) {
            request = { type: "decide", decision: d.id, choice: { text: choice.text }, via: this.via };
          } else {
            return refuse("an answer is one of the options, or words of your own where the question takes them");
          }
          break;
        }
        case "continue":
          // A list's holder, its machine asleep, continued here from its synced log (central state D18): the module
          // seals it only for a holder of a list of that project in the store it opened.
          if (!text(c.session) || !text(c.project)) bad("a continue names the session and its list's project");
          request = { type: "continue", session: c.session as string, project: c.project as string, via: this.via };
          break;
        default:
          return refuse("the inbox sends only ping, lists, ring, decide, continue, message, interrupt and read");
      }
      if (allow && !bytes(seed)) refuse("Allow is a step-up: it needs a fresh Face ID");
      return await this.keys.use((d: BrowserDevice) => {
        if (allow && request.type === "decide") {
          const p = allow.permission!;
          if (p.denyOnly || p.input === null) refuse(`${p.tool}'s prompt can only be denied from a phone`);
          if (this.epoch === null) refuse("the assistant record was not read, so there is no epoch to approve under");
          const inputHash = d.permissionInputHash(allow.openedBy, p.tool, p.input);
          request.approval = d.approve(seed as Uint8Array, { type: "permission", inputHash }, this.epoch!) as never;
        }
        return d.sealHostCommand(userId as string, to as string, request, this.now());
      });
    } finally {
      if (bytes(seed)) seed.fill(0);
    }
  }
}
