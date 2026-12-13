// What the Mini App's three screens say (the chat-first Telegram spec, D10,
// D19; design revision 2, Paper `gruntas/ui` · `telegram.mini-app g6.1`),
// apart from the document so node can test it. Everything returned is plain
// text, drawn with textContent only: a step's text, a question, an option and
// a rule's statement are agents' words.

import type { Step } from "gruntas-wasm";

/** A machine's `remote` levels, narrowest first (`remote::Remote`). */
export const LEVELS = ["off", "answer", "steer", "full"] as const;
export type Level = (typeof LEVELS)[number];

export const isLevel = (v: unknown): v is Level => typeof v === "string" && (LEVELS as readonly string[]).includes(v);

/** A level as Settings says it. */
export function levelWord(l: Level): string {
  return { off: "Off", answer: "Answer only", steer: "Answer and steer", full: "Everything" }[l];
}

/** The levels a phone may set from `current`: it, and every narrower one (D10: lowered only). */
export function lowerLevels(current: Level): Level[] {
  return LEVELS.slice(0, LEVELS.indexOf(current) + 1);
}

/** Whether `have` admits what needs `need`. */
export const atLeast = (have: Level, need: Level): boolean => LEVELS.indexOf(have) >= LEVELS.indexOf(need);

/** Settings' "Ring me when" rows, each the ring classes it turns on and off together (`ring::Class`'s wire names). */
export const RING_ROWS: { label: string; detail?: string; classes: string[] }[] = [
  { label: "A decision needs me", classes: ["decision"] },
  { label: "A tool asks permission", classes: ["permission"] },
  { label: "A session is waiting for a reply", classes: ["stalled"] },
  { label: "Something fails", detail: "A list, or a step of a plan", classes: ["list_failed", "plan_failed", "holder_gone"] },
  { label: "Gruntas answers for me", detail: "When one of my rules applies", classes: ["rule_answer"] },
  { label: "A list finishes", classes: ["list_finished"] },
  { label: "Morning brief and evening wrap", classes: ["brief", "wrap"] },
  { label: "A machine is renamed", detail: "Its name or aliases, by you, an agent or a browser", classes: ["machine_name"] },
];

/** A row is on while any of its classes is. */
export const rowOn = (classes: Record<string, boolean>, row: { classes: string[] }): boolean => row.classes.some((c) => classes[c] ?? true);

/** The loud rings an hour Settings offers, and the one kept, if it is another. */
export function budgets(kept: number | null): (number | null)[] {
  const offered: (number | null)[] = [2, 4, 6, 10, 20, 30, null];
  return kept === null || offered.includes(kept) ? offered : [...offered.slice(0, -1), kept, null].sort((a, b) => (a ?? Infinity) - (b ?? Infinity));
}

/** A quiet-hours time ("22:00", as `<input type=time>` holds it) as the locale says it: "22:00", or "10:00 PM". */
export function clockWord(value: string, locale?: string): string {
  const m = /^(\d{2}):(\d{2})/.exec(value);
  if (!m) return value;
  return new Date(2000, 0, 1, Number(m[1]), Number(m[2])).toLocaleTimeString(locale, { hour: "2-digit", minute: "2-digit" });
}

export const budgetWord = (n: number | null): string => (n === null ? "No limit" : `${n} an hour`);

/** A project as a label says it: the repository's last part ("github.com/acme/storefront" → "storefront"). */
export function projectName(project: string): string {
  const parts = project.split("/").filter(Boolean);
  return parts.length ? parts[parts.length - 1]! : project;
}

/** The label line above a headline: "<machine> · <project>". */
export function labelLine(machine: string, project?: string | null): string {
  return project ? `${machine} · ${projectName(project)}` : machine;
}

/** "4 min ago", "just now", "2 h ago", from an RFC 3339 time. */
export function ago(at: string, now = Date.now()): string {
  const t = Date.parse(at);
  if (Number.isNaN(t)) return "a while ago";
  const min = Math.max(0, Math.round((now - t) / 60_000));
  if (min < 1) return "just now";
  if (min < 120) return `${min} min ago`;
  const h = Math.round(min / 60);
  return h < 48 ? `${h} h ago` : `${Math.round(h / 24)} days ago`;
}

/** A session named by its id's first eight. */
export const shortSession = (id: string): string => id.slice(0, 8) || "a session";

/** One step of a plan, as Confirm lists it: what it does, and where. */
export function stepWords(s: Step, name: (device: string) => string): { text: string; where: string } {
  switch (s.type) {
    case "message":
      return { text: s.text, where: `${name(s.machine)} · session ${shortSession(s.session)}` };
    case "interrupt":
      return { text: "Stop the session", where: `${name(s.machine)} · session ${shortSession(s.session)}` };
    case "delegate":
      return { text: s.text, where: `${name(s.machine)} · ${projectName(s.repository)}` };
  }
}

/** A plan's headline: what its one step does, or, a plan carrying no title of its own, how many steps it has. */
export function planTitle(steps: Step[], name: (device: string) => string): string {
  return steps.length === 1 ? stepWords(steps[0]!, name).text : `A plan of ${stepsWord(steps.length)}`;
}

export const stepsWord = (n: number): string => `${n} ${n === 1 ? "step" : "steps"}`;

/** A fingerprint in fours, upper case, to read against a terminal's. */
export function grouped(fingerprint: string): string {
  return (fingerprint.toUpperCase().match(/.{1,4}/g) ?? []).join(" ");
}

/** "6 Dec", from an RFC 3339 time. */
export function shortDay(at: string): string | null {
  const t = new Date(at);
  return Number.isNaN(t.getTime()) ? null : t.toLocaleDateString("en-GB", { day: "numeric", month: "short" });
}

/** The pairing session's id in what Telegram's scanner read: `gruntas telegram`'s QR, `https://t.me/gruntas_bot?startapp=<session>`. */
export function sessionFromScan(text: unknown): string | null {
  if (typeof text !== "string") return null;
  let url: URL;
  try {
    url = new URL(text.trim());
  } catch {
    return null;
  }
  if (url.protocol !== "https:" || url.hostname !== "t.me") return null;
  const s = url.searchParams.get("startapp");
  return s && /^[0-9a-f]{32}$/.test(s) ? s : null;
}

/** The pairing code's alphabet (`pairing::ALPHABET`) and length. */
export const CODE_ALPHABET = "23456789ABCDEFGHJKMNPQRSTVWXYZ";
export const CODE_LEN = 8;

/** What was typed or pasted, as the eight boxes hold it: the alphabet's characters only, upper case, eight at most. */
export function codeOf(typed: string): string {
  return [...typed.toUpperCase()].filter((c) => CODE_ALPHABET.includes(c)).slice(0, CODE_LEN).join("");
}

/** Light or dark, from Telegram's theme: its background colour's lightness. */
export function schemeOf(theme: unknown): "light" | "dark" | null {
  const bg = theme && typeof theme === "object" ? (theme as Record<string, unknown>).bg_color : undefined;
  if (typeof bg !== "string" || !/^#[0-9a-fA-F]{6}$/.test(bg)) return null;
  const [r, g, b] = [1, 3, 5].map((i) => parseInt(bg.slice(i, i + 2), 16));
  return 0.2126 * r! + 0.7152 * g! + 0.0722 * b! < 128 ? "dark" : "light";
}
