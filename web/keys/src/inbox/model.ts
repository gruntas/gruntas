// The inbox's model (the Telegram spec, D9): what Needs you and Sessions
// show, from what the key origin opened itself — each machine's status
// board and `lists` answer, and the notebook's recommendations. No DOM and
// no Telegram here: the Mini App (`tg/`) and the desktop inbox (TG10) draw
// it alike (`inbox.ts`).
//
// Everything a machine relays is an agent's words: read defensively here,
// cleaned (`clean`), and drawn with textContent only.

import type { Board, HostAnswer, StoredRecommendation } from "gruntas-wasm";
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
  if (answer.type === "delivered") return { ok: true, line: label };
  return { ok: false, line: "The machine answered something else." };
}

/** A ring's launch: `?m=<fingerprint>&r=<nonce>` (D7), each as it must be shaped, or null. */
export function ringOf(search: string): { machine: string; nonce: string } | null {
  const p = new URLSearchParams(search);
  const m = p.get("m");
  const r = p.get("r");
  return m && r && /^[0-9a-f]{32}$/.test(m) && /^[0-9a-f]{32}$/.test(r) ? { machine: m, nonce: r } : null;
}
