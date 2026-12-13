// What the Gruntas tab says (the Telegram spec, D9, the mockup's screens),
// apart from the document so node can test it. Everything returned is
// plain text, which the tab draws with textContent only (D5): a step's text,
// a rule's statement, a brief and the ledger are agents' words.

import type { AssistantView, Rule, RuleProposal, Step } from "gruntas-wasm";

/** The ring classes, as the registry names them (`ring::Class`), with how the tab says each. */
export const RING_CLASSES: [string, string][] = [
  ["decision", "A decision needs you"],
  ["rule_answer", "A rule answered for you"],
  ["list_finished", "A list finished"],
  ["list_failed", "A list failed"],
  ["holder_gone", "A list's session is gone"],
  ["stalled", "A session waits on input"],
  ["permission", "A tool asks permission"],
  ["brief", "The brief"],
  ["wrap", "The evening wrap"],
  ["plan_failed", "A plan's step failed"],
  ["machine_name", "A machine was renamed"],
];

/** The settings a phone may lower on a machine (D10, D11), narrowest value first. */
export const LOWERED: Record<"remote" | "steer" | "decide" | "permissions", string[]> = {
  remote: ["off", "answer", "steer", "full"],
  steer: ["children", "attended", "any"],
  decide: ["children", "attended", "any"],
  permissions: ["off", "deny", "allow"],
};

export type Names = (device: string) => string;

/** "4 min ago", "just now", from an RFC 3339 time. */
export function ago(at: string, now = Date.now()): string {
  const t = Date.parse(at);
  if (Number.isNaN(t)) return at;
  const min = Math.max(0, Math.round((now - t) / 60_000));
  if (min < 1) return "just now";
  if (min < 120) return `${min} min ago`;
  const h = Math.round(min / 60);
  return h < 48 ? `${h} h ago` : `${Math.round(h / 24)} days ago`;
}

/** A day as the tab says it: "12 Nov 2026". */
export function day(at: string): string {
  const t = new Date(at);
  if (Number.isNaN(t.getTime())) return at;
  return t.toLocaleDateString("en-GB", { day: "numeric", month: "short", year: "numeric", timeZone: "UTC" });
}

/** One step, exactly: what it sends, to which session on which machine. */
export function stepLine(s: Step, name: Names): string {
  switch (s.type) {
    case "message":
      return `Message session ${s.session} on ${name(s.machine)}: “${s.text}”`;
    case "interrupt":
      return `Interrupt session ${s.session} on ${name(s.machine)}`;
    case "delegate":
      return `Start work on ${name(s.machine)} in ${s.directory} (a clone of ${s.repository}), ${s.harness} on ${s.account} with ${s.model}: “${s.text}”`;
  }
}

/** A rule's or a proposal's fields, a line each, after its statement. */
export function ruleFields(r: Rule | RuleProposal): string[] {
  const list = "list" in r && r.list ? r.list : "any";
  return [`Project ${r.project}`, `Kind ${r.kind}`, `List ${list}`, `Options ${r.labels.map((l) => `“${l}”`).join(", ")}`, `Answers “${r.answer}”`];
}

/** The rule a proposal becomes when the person accepts it, as `gruntas rules accept` mints it. */
export function ruleOf(p: RuleProposal, now = new Date()): Rule {
  const id = `r${Array.from(crypto.getRandomValues(new Uint8Array(4)), (b) => b.toString(16).padStart(2, "0")).join("")}`;
  return { id, project: p.project, kind: p.kind, list: null, labels: [...p.labels], answer: p.answer, statement: p.statement, acceptedAt: now.toISOString().replace(/\.\d{3}Z$/, "Z") };
}

/** The lease's line, and the renewal's question when it is due (the CLI's words). */
export function leaseLines(v: AssistantView, name: Names): { lapses: string; question: string | null } {
  if (!v.on || !v.lapses) return { lapses: "The assistant is off. Turn it on at a terminal: gruntas assistant on.", question: null };
  const lapses = `The lease lapses ${day(v.lapses)}.`;
  const question = v.renewalDue && v.since && v.designated ? `The assistant has been on since ${day(v.since)} on ${name(v.designated)}. Keep it on for 30 more days?` : null;
  return { lapses, question };
}

/** Why a pause, said. */
export function pauseLine(v: AssistantView): string | null {
  if (!v.paused) return null;
  const why = v.paused.reason === "runs" ? "the day's runs reached their cap" : v.paused.reason === "ruleAnswers" ? "the day's rule answers reached their cap" : "a cap was reached";
  return `Gruntas is paused since ${ago(v.paused.since)}: ${why}.`;
}

/** A time of day as the record takes it, or null for none: `HH:MM`, 24-hour. */
export function timeOf(typed: string): string | null | undefined {
  const t = typed.trim();
  if (t === "") return null;
  return /^([01]\d|2[0-3]):[0-5]\d$/.test(t) ? t : undefined;
}

/** D8's defaults, in the phone's own time zone. */
export function defaultPreferences(timeZone: string) {
  return {
    classes: Object.fromEntries(RING_CLASSES.map(([c]) => [c, c !== "rule_answer" && c !== "list_finished"])),
    quiet: { from: "22:00", to: "08:00" },
    budget: 6,
    timeZone,
  };
}
