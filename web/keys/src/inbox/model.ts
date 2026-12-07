// The inbox's model (the Telegram spec, D9): what Needs you and Sessions
// show, from what the key origin opened itself — each machine's status
// board and `lists` answer, and the notebook's recommendations. No DOM and
// no Telegram here: the Mini App (`tg/`) and the desktop inbox (TG10) draw
// it alike (`inbox.ts`).
//
// Everything a machine relays is an agent's words: read defensively here,
// cleaned (`clean`), and drawn with textContent only.

import type { Board, HostAnswer, Progress, StoredRecommendation, StoreView } from "gruntas-wasm";
import { clean } from "../popup/confirmations.ts";

/** A machine on the verified device list. */
export interface Machine {
  id: string;
  name: string;
}

export interface Option {
  id: string;
  label: string;
}

/** A decision as a `lists` answer carries it, as far as the inbox reads it. */
export interface Decision {
  id: string;
  project: string;
  list: string;
  question: string;
  options: Option[];
  /** The asking agent's own. */
  suggests: { option: string; why: string } | null;
  openedBy: string;
  openedAt: string;
  state: string;
  kind: string | null;
  /** Whether the asking agent marked it reversible: one not marked takes Face ID from the chat (the chat-first Telegram spec, D3, D4). */
  reversible: boolean;
  /** The answer's choice, and whether a rule gave it (the assistant answered). */
  answer: { option: string | null; text: string | null; byRule: boolean } | null;
  /** A permission prompt's tool and input as the machine holds them (D12), uncleaned: `input` null when it can only be denied. */
  permission: { tool: string; input: unknown; denyOnly: boolean } | null;
  /** Read from the central store: answered there as a signed intent, not with a `decide` command (central state D12, D19). */
  store?: InStore;
}

/** A decision as the central store holds it: its list, its holder's machine, and every answer's progress (D18, D19). */
export interface InStore {
  /** The list record's id, hex. */
  list: string;
  project: string;
  /** The holder session. */
  session: string;
  holder: string | null;
  holderDevice: string | null;
  holderOnline: boolean;
  offlineMs: number | null;
  continueOffered: boolean;
  effective: Progress | null;
  answers: Progress[];
}

export interface ListSummary {
  project: string;
  key: string;
  title: string;
  state: string;
  holder: string;
}

export interface Session {
  id: string;
  state: string;
  summary: string;
  /** Its machine's head is stale (central state R-CST-7): how long ago it was last known, in words; its state is not live. */
  lastKnown?: string;
}

/** One machine, as the inbox opened it. */
export interface Opened {
  machine: Machine;
  sessions: Session[];
  decisions: Decision[];
  lists: ListSummary[];
  /** Why its lists or board are missing, in words. */
  problem: string | null;
}

export type Card =
  | { kind: "decision"; machine: Machine; decision: Decision; recommendation: StoredRecommendation | null }
  | { kind: "override"; machine: Machine; decision: Decision }
  | { kind: "permission"; machine: Machine; decision: Decision }
  | { kind: "failed"; machine: Machine; list: ListSummary }
  | { kind: "stalled"; machine: Machine; session: Session };

type J = Record<string, unknown>;
const obj = (v: unknown): v is J => typeof v === "object" && v !== null && !Array.isArray(v);
const str = (v: unknown, most = 400): string => (typeof v === "string" ? clean(v, most) : "");
const raw = (v: unknown): string => (typeof v === "string" ? v : "");

/** A board's sessions: each task's state and the agent's last words. */
export function sessionsOf(board: Board | null): Session[] {
  if (!board) return [];
  const out = new Map<string, Session>();
  for (const t of Array.isArray(board.tasks) ? board.tasks : []) {
    if (!obj(t) || typeof t.id !== "string") continue;
    const parts = t.status?.message?.parts;
    const summary = Array.isArray(parts) ? parts.map((p) => (obj(p) ? str(p.text, 600) : "")).join("") : "";
    out.set(t.id.toLowerCase(), { id: t.id.toLowerCase(), state: raw(t.status?.state), summary: clean(summary) });
  }
  for (const id of Array.isArray(board.sessions) ? board.sessions : []) if (typeof id === "string" && !out.has(id.toLowerCase())) out.set(id.toLowerCase(), { id: id.toLowerCase(), state: "", summary: "" });
  return [...out.values()];
}

function decisionOf(d: unknown): Decision | null {
  if (!obj(d) || typeof d.id !== "string" || typeof d.question !== "string") return null;
  const options = (Array.isArray(d.options) ? d.options : []).filter(obj).filter((o) => typeof o.id === "string").map((o) => ({ id: raw(o.id), label: str(o.label, 200) }));
  const rec = obj(d.recommendation) ? { option: raw(d.recommendation.option), why: str(d.recommendation.why, 600) } : null;
  const a = obj(d.answer) ? d.answer : null;
  const choice = a && obj(a.choice) ? a.choice : null;
  const by = a && obj(a.by) ? a.by : null;
  const p = obj(d.permission) ? d.permission : null;
  return {
    id: d.id,
    project: str(d.project),
    list: str(d.list),
    question: str(d.question, 2000),
    options,
    suggests: rec && options.some((o) => o.id === rec.option) ? rec : null,
    openedBy: raw(d.openedBy),
    openedAt: raw(d.openedAt),
    state: raw(d.state),
    kind: typeof d.kind === "string" ? d.kind : null,
    reversible: d.reversible === true,
    answer: a ? { option: choice && typeof choice.option === "string" ? choice.option : null, text: choice && typeof choice.text === "string" ? clean(choice.text, 600) : null, byRule: by?.role === "assistant" } : null,
    // The tool and input exactly as the machine holds them: an Allow is approved over their hash. Shown cleaned.
    permission: p ? { tool: raw(p.tool), input: p.denyOnly === true ? null : (p.input ?? null), denyOnly: p.denyOnly === true || p.input === undefined || p.input === null } : null,
  };
}

/** A `lists` answer's decisions and lists. Anything else gives none. */
export function listsOf(answer: HostAnswer | null): { decisions: Decision[]; lists: ListSummary[] } {
  if (!answer || answer.type !== "lists") return { decisions: [], lists: [] };
  const decisions = (Array.isArray(answer.decisions) ? (answer.decisions as unknown[]) : []).map(decisionOf).filter((d): d is Decision => d !== null);
  const lists = (Array.isArray(answer.lists) ? (answer.lists as unknown[]) : [])
    .filter(obj)
    .map((l) => ({ project: str(l.project), key: str(l.key), title: str(l.title), state: raw(l.state), holder: obj(l.holder) ? raw(l.holder.session).toLowerCase() : "" }));
  return { decisions, lists };
}

/** Needs you, in the order it shows: open decisions, permission prompts, rule answers to override, failed lists, stalled sessions. */
export function needsYou(machines: Opened[], recommendations: StoredRecommendation[]): Card[] {
  const out: Card[] = [];
  const recFor = (m: Machine, d: Decision) => recommendations.find((r) => r.machine === m.id && r.decision === d.id && d.options.some((o) => o.id === r.option)) ?? null;
  for (const o of machines) for (const d of o.decisions) if (d.state === "open" && !d.permission) out.push({ kind: "decision", machine: o.machine, decision: d, recommendation: recFor(o.machine, d) });
  for (const o of machines) for (const d of o.decisions) if (d.state === "open" && d.permission) out.push({ kind: "permission", machine: o.machine, decision: d });
  for (const o of machines) for (const d of o.decisions) if (d.state === "answered" && d.answer?.byRule && !d.permission) out.push({ kind: "override", machine: o.machine, decision: d });
  for (const o of machines) for (const l of o.lists) if (l.state === "failed") out.push({ kind: "failed", machine: o.machine, list: l });
  for (const o of machines) for (const s of o.sessions) if (s.state === "TASK_STATE_INPUT_REQUIRED") out.push({ kind: "stalled", machine: o.machine, session: s });
  return out;
}

/** "Asked 5 min ago by 0f0f0f0f": a session named by its id's first eight. */
export function asked(d: Decision, now: number): string {
  const at = Date.parse(d.openedAt);
  const min = Number.isFinite(at) ? Math.max(0, Math.round((now - at) / 60_000)) : null;
  return `Asked ${min === null ? "a while" : `${min} min`} ago by ${shortSession(d.openedBy)}`;
}

export function shortSession(id: string): string {
  return id.slice(0, 8) || "a session";
}

export function optionLabel(d: Decision, id: string | null): string {
  return d.options.find((o) => o.id === id)?.label ?? id ?? "";
}

/** What a host's answer to an act says, for the card: the decision answered, the steer delivered, or the refusal in words. */
export function outcome(answer: HostAnswer, label: string): { ok: boolean; line: string } {
  if (answer.type === "refused") return { ok: false, line: clean(answer.message, 600) || `It was refused (${clean(answer.code, 64)}).` };
  if (answer.type === "decided") return { ok: true, line: `Answered: ${label}. The run carries on.` };
  if (answer.type === "delivered" || answer.type === "taken") return { ok: true, line: label };
  return { ok: false, line: "The machine answered something else." };
}

/** A ring's launch: `?m=<fingerprint>&r=<nonce>` (D7), each as it must be shaped, or null. */
export function ringOf(search: string): { machine: string; nonce: string } | null {
  const p = new URLSearchParams(search);
  const m = p.get("m");
  const r = p.get("r");
  return m && r && /^[0-9a-f]{32}$/.test(m) && /^[0-9a-f]{32}$/.test(r) ? { machine: m, nonce: r } : null;
}

/** "4 min", "3 h", "2 days": how long, in words. */
export function age(ms: number): string {
  const min = Math.max(0, Math.round(ms / 60_000));
  if (min < 60) return `${min} min`;
  const h = Math.round(min / 60);
  return h < 48 ? `${h} h` : `${Math.round(h / 24)} days`;
}

/**
 * What the store shows (central state D18–D20): each machine with a head in it read from it, its sessions from its
 * records and its lists' decisions with their answers' progress; the machines without one, for the caller to read
 * through their boards and `lists` answers (D22). A list whose holder's machine is unknown goes under none of them.
 */
export function fromStore(view: StoreView, now: number = Date.now()): { opened: Opened[]; capable: Set<string> } {
  const capable = new Set(view.machines.filter((m) => m.capable).map((m) => m.device));
  // A machine whose head is stale shows its sessions as last known, never live (R-CST-7).
  const sessions = (m: StoreView["machines"][number]): Session[] => (m.fresh || m.headMs === null ? sessionsOf(m.board) : sessionsOf(m.board).map((s) => ({ ...s, lastKnown: age(now - (m.headMs as number)) })));
  const opened: Opened[] = view.machines.filter((m) => m.capable).map((m) => ({ machine: { id: m.device, name: clean(m.name, 64) }, sessions: sessions(m), decisions: [], lists: [], problem: null }));
  for (const l of view.lists) {
    const list = obj(l.list) ? l.list : {};
    const holder = obj(list.holder) ? raw(list.holder.session).toLowerCase() : "";
    const summary: ListSummary = { project: str(list.project), key: str(list.key), title: str(list.title), state: raw(list.state), holder };
    let at = opened.find((o) => o.machine.id === l.holderDevice);
    if (!at) {
      at = { machine: { id: "", name: "an unknown machine" }, sessions: [], decisions: [], lists: [], problem: null };
      opened.push(at);
    }
    at.lists.push(summary);
    for (const sd of l.decisions) {
      const d = decisionOf(sd.decision);
      if (!d) continue;
      d.store = { list: l.id, project: raw(list.project), session: holder, holder: l.holderName === null ? null : clean(l.holderName, 64), holderDevice: l.holderDevice, holderOnline: l.holderOnline, offlineMs: l.holderOfflineMs, continueOffered: l.continueOffered, effective: sd.effective, answers: sd.answers };
      at.decisions.push(d);
    }
  }
  return { opened: opened.filter((o) => o.machine.id !== "" || o.decisions.length > 0), capable };
}

/** An answer's progress in words (D19): Sent, Queued for the holder's machine (Waiting for it while it is offline), Accepted or Refused by it. */
export function progressLine(p: Progress, s: InStore): string {
  const machine = s.holder ?? "the holder's machine";
  switch (p.state) {
    case "sent":
      return "Sent";
    case "queued":
      return s.holderOnline || s.offlineMs === null ? `Queued for ${machine}` : `Waiting for ${machine} (offline ${age(s.offlineMs)})`;
    case "accepted":
      return `Accepted by ${machine}`;
    case "refused":
      return `Refused by ${machine}: ${clean(p.reason ?? "", 300) || "no reason given"}`;
    case "replaced":
      return "Replaced by a later answer";
    case "set_aside":
      return `Not counted: ${clean(p.reason ?? "", 300) || "no reason given"}`;
  }
}

/** What a store decision's card says of its answers: this browser's own progress, else who answered. */
export function storeLines(d: Decision): string[] {
  const s = d.store;
  if (!s) return [];
  const mine = s.answers.filter((a) => a.mine);
  const out = mine.map((a) => progressLine(a, s));
  if (s.effective && !s.effective.mine && s.effective.by === "agent") out.push("Answered by an agent");
  if (!s.holderOnline && s.offlineMs !== null && mine.length === 0) out.push(`Waiting for ${s.holder ?? "the holder's machine"} (offline ${age(s.offlineMs)})`);
  return out;
}

/** A push's link, `?item=<record id>` (central state D10): 64 lowercase hex digits, or null. */
export function itemOf(search: string): string | null {
  const i = new URLSearchParams(search).get("item");
  return i && /^[0-9a-f]{64}$/.test(i) ? i : null;
}
