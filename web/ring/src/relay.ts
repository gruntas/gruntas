// D3, R-TG-1, R-TC-1: the ring relay, the only holder of @gruntas_bot's
// token. A Cloudflare Worker with three routes and no dependencies:
//
//   POST /ring      a machine's content-free ring, under the shared secret:
//                   one fixed-template message with one Open button (what a
//                   CLI before the chat sends, D22).
//   POST /send      the registry's chat send, under the shared secret: a
//                   message with its label and buttons, an edit of one, a
//                   pin of one, the typing action, or the acknowledgement of
//                   a button press.
//   POST /telegram  the Bot API's webhook, under Telegram's secret-token
//                   header: each update from a private chat (a message, a
//                   reply, a button press) is forwarded to the registry's
//                   chat endpoint under the shared secret.
//
// What reaches a message is only what the registry's request holds, each
// field shaped: agent text goes as plain text with no link preview and is cut
// to Telegram's limit with a visible "…"; a button's data is only an opaque
// reference. It calls only the Bot API methods those need, and logs nothing:
// no message body is ever written anywhere, and an error is dropped, never
// thrown or logged, since the URL it was raised over holds the token. Rings
// (the old /ring and a /send message that is a ring) get at most one a second
// and 30 an hour per chat, counted by a Durable Object of its own
// (ChatLimiter); a message that answers the person is limited only by
// Telegram.

/** The Worker's bindings: three secrets and the limiter's namespace. */
export interface Env {
  /** The bot's token, from BotFather. */
  BOT_TOKEN: string;
  /** The bearer the registry rings with. */
  RING_SECRET: string;
  /** setWebhook's secret_token, which Telegram sends back on every update. */
  WEBHOOK_SECRET: string;
  /** The registry's chat endpoint (https), where updates are forwarded. Not a secret. */
  CHAT_URL: string;
  LIMITER: LimiterNamespace;
}

/** The part of a Durable Object namespace the relay uses. */
export interface LimiterNamespace {
  idFromName(name: string): unknown;
  get(id: unknown): { fetch(input: string, init?: RequestInit): Promise<Response> };
}

/** The part of a Durable Object's state the limiter uses. */
export interface LimiterState {
  storage: { get<T>(key: string): Promise<T | undefined>; put<T>(key: string, value: T): Promise<void> };
}

const API = "https://api.telegram.org";
const MINI_APP = "https://keys.gruntas.com/tg/";
const INBOX = "https://keys.gruntas.com/inbox";

/** A ring's body is small; anything bigger is refused before it is parsed. */
const RING_MAX_BYTES = 1024;
/** A Bot API update carries a message of up to 4096 characters and its entities. */
const UPDATE_MAX_BYTES = 64 * 1024;
/** A /send request carries agent text, which is cut, not refused, at Telegram's limit. */
const SEND_MAX_BYTES = 64 * 1024;
/** Telegram's limit on a message's text, in UTF-16 units. */
export const TEXT_MAX = 4096;
/** A secret shorter than this is a deployment mistake: the relay refuses to run on it. */
const SECRET_MIN = 32;

export const PER_SECOND = 1;
export const PER_HOUR = 30;

/** A ring's text for a count and a machine: one fixed template per class. */
const plural = (n: number, one: string, many: string) => `${n} ${n === 1 ? one : many}`;
export const TEMPLATES = {
  decision: (n: number, m: string) => `${plural(n, "decision needs", "decisions need")} you · ${m}`,
  list_failed: (n: number, m: string) => `${plural(n, "list failed", "lists failed")} · ${m}`,
  holder_gone: (n: number, m: string) => `${plural(n, "list lost its holder", "lists lost their holder")} · ${m}`,
  stalled: (n: number, m: string) => `${plural(n, "session is waiting on you", "sessions are waiting on you")} · ${m}`,
  permission: (n: number, m: string) => `${plural(n, "permission prompt needs", "permission prompts need")} you · ${m}`,
  plan_failed: (n: number, m: string) => `${plural(n, "plan step failed", "plan steps failed")} · ${m}`,
  brief: () => "Your brief is ready",
  wrap: () => "Your evening wrap is ready",
  rule_answer: (n: number, m: string) => `${plural(n, "decision answered", "decisions answered")} by your rules · ${m}`,
  list_finished: (n: number, m: string) => `${plural(n, "list finished", "lists finished")} · ${m}`,
  machine_name: (n: number, m: string) => `${plural(n, "machine renamed", "machines renamed")} · ${m}`,
  digest: (n: number) => `${plural(n, "thing needs", "things need")} you`,
} as const;
export type RingClass = keyof typeof TEMPLATES;

/** The one request /ring accepts: these fields, all of them, and no other. */
export interface Ring {
  chat: number;
  class: RingClass;
  count: number;
  machine: string;
  fingerprint: string;
  nonce: string;
  silent: boolean;
  fallback: boolean;
}

const FIELDS = ["chat", "class", "count", "machine", "fingerprint", "nonce", "silent", "fallback"];
const MACHINE = /^[A-Za-z0-9._-]{1,32}$/;
const FINGERPRINT = /^[0-9a-f]{16,64}$/;
const NONCE = /^[A-Za-z0-9_-]{16,64}$/;

/** A ring from untrusted JSON, or null when anything about it is off. */
export function parseRing(body: string): Ring | null {
  let v: unknown;
  try {
    v = JSON.parse(body);
  } catch {
    return null;
  }
  if (typeof v !== "object" || v === null || Array.isArray(v)) return null;
  const o = v as Record<string, unknown>;
  const keys = Object.keys(o);
  if (keys.length !== FIELDS.length || !keys.every((k) => FIELDS.includes(k))) return null;
  const { chat, count, machine, fingerprint, nonce, silent, fallback } = o;
  const cls = o.class;
  if (!isChat(chat)) return null;
  if (typeof cls !== "string" || !Object.hasOwn(TEMPLATES, cls)) return null;
  if (typeof count !== "number" || !Number.isInteger(count) || count < 1 || count > 999) return null;
  if (typeof machine !== "string" || !MACHINE.test(machine)) return null;
  if (typeof fingerprint !== "string" || !FINGERPRINT.test(fingerprint)) return null;
  if (typeof nonce !== "string" || !NONCE.test(nonce)) return null;
  if (typeof silent !== "boolean" || typeof fallback !== "boolean") return null;
  return { chat, class: cls as RingClass, count, machine, fingerprint, nonce, silent, fallback };
}

/** A private chat's id is the user's: a positive integer below 2^53. */
function isChat(v: unknown): v is number {
  return typeof v === "number" && Number.isSafeInteger(v) && v > 0;
}

/**
 * The sendMessage a ring becomes. Its text is a template's, over the count
 * and the machine only. A machine may be named like a domain
 * ("keys-gruntas.com"), which Telegram would make a link above the real Open
 * button, so the name, always the text's tail, is marked as code, which
 * Telegram never links, and the message shows no link preview.
 */
export function ringMessage(r: Ring): Record<string, unknown> {
  // Either opens the ring's item: the Mini App, or the inbox in the system browser (D16).
  const item = `?m=${r.fingerprint}&r=${r.nonce}`;
  const button = r.fallback ? { text: "Open", url: `${INBOX}${item}` } : { text: "Open", web_app: { url: `${MINI_APP}${item}` } };
  const text = TEMPLATES[r.class](r.count, r.machine);
  // Offsets are UTF-16 units, as a JS string's length is.
  const named = text.endsWith(` · ${r.machine}`);
  return {
    chat_id: r.chat,
    text,
    ...(named ? { entities: [{ type: "code", offset: text.length - r.machine.length, length: r.machine.length }] } : {}),
    link_preview_options: { is_disabled: true },
    disable_notification: r.silent,
    reply_markup: { inline_keyboard: [[button]] },
  };
}

export default {
  async fetch(req: Request, env: Env): Promise<Response> {
    const path = new URL(req.url).pathname;
    const route = path === "/ring" ? ring : path === "/send" ? chatSend : path === "/telegram" ? telegram : null;
    if (!route) return status(404);
    if (req.method !== "POST") return status(405);
    return route(req, env);
  },
};

/** The registry's bearer, checked: null when it is right, else the answer to give. */
async function registry(req: Request, env: Env): Promise<Response | null> {
  if (!configured(env.RING_SECRET) || !configured(env.BOT_TOKEN)) return status(503);
  const auth = req.headers.get("authorization") ?? "";
  return auth.startsWith("Bearer ") && (await same(auth.slice(7), env.RING_SECRET)) ? null : status(401);
}

/** A ring held back: the chat's budget is spent, and `retry` seconds is when to ask again. */
const held = (retry: number) => new Response(null, { status: 429, headers: { "retry-after": String(retry) } });

async function ring(req: Request, env: Env): Promise<Response> {
  const refused = await registry(req, env);
  if (refused) return refused;
  const body = await read(req, RING_MAX_BYTES);
  const r = body === null ? null : parseRing(body);
  if (!r) return status(400);
  const retry = await take(env, r.chat);
  if (retry > 0) return held(retry);
  const sent = await call(env, "sendMessage", ringMessage(r));
  if (sent.status !== 200) await giveBack(env, r.chat);
  return sent.status === 200 ? status(200) : botError(sent.status, sent.retry);
}

/**
 * What the Bot API refused: its HTTP status, never its body. Telegram's own
 * flood limit is a 429 with its wait, as the ring budget's is, so the
 * registry holds the message rather than losing it.
 */
function botError(code: number, retry?: number): Response {
  if (code === 429 && retry) return held(retry);
  return Response.json({ error: "bot_api", status: code }, { status: 502 });
}

// --- /send: what the registry asks the relay to put in the chat (R-TC-1) ---

/** A message's label: the project, machine, session and kind a line names it by (D8). */
export interface Label {
  machine: string;
  project?: string;
  session?: string;
  kind: string;
}

export type Button = { kind: "press"; text: string; reference: string } | { kind: "faceId"; text: string; nonce: string };

/** The requests /send takes: these fields per kind, all that are listed and no other. */
export type Send =
  | { kind: "message"; chat: number; label?: Label; text: string; buttons: Button[]; fingerprint?: string; ring?: RingClass; silent: boolean }
  | { kind: "edit"; chat: number; message: number; label?: Label; text: string }
  | { kind: "pin"; chat: number; message: number; replaces?: number }
  | { kind: "typing"; chat: number }
  | { kind: "ack"; callback: string; text?: string };

/**
 * A button's text or a label's part: one line of visible characters, 1 to 64
 * code points. Line separators and every format, control, private-use and
 * unassigned character are refused (a right-to-left override could make a
 * label or a button read as another), except the joiners and variation
 * selectors a ZWJ emoji is made of.
 */
const SHORT = /^(?:[^\p{C}\u2028\u2029]|[\u200C\u200D\uFE0E\uFE0F])+$/u;
const short = (v: unknown): v is string => typeof v === "string" && SHORT.test(v) && [...v].length <= 64;
/** A button's reference: the machine's own, 1 to 32 of `A–Z a–z 0–9 : _ -`, opaque to the relay. */
const REFERENCE = /^[A-Za-z0-9:_-]{1,32}$/;
/** Telegram's callback query ids are digits. */
const CALLBACK = /^[0-9]{1,32}$/;
const MAX_BUTTONS = 8;
const ACK_MAX = 200;

const only = (o: Record<string, unknown>, ...keys: string[]) => Object.keys(o).every((k) => keys.includes(k));
const isMessageId = (v: unknown): v is number => typeof v === "number" && Number.isSafeInteger(v) && v > 0;

function parseLabel(v: unknown): Label | null {
  if (typeof v !== "object" || v === null || Array.isArray(v)) return null;
  const o = v as Record<string, unknown>;
  if (!only(o, "machine", "project", "session", "kind")) return null;
  for (const k of ["machine", "kind"]) if (!short(o[k])) return null;
  for (const k of ["project", "session"]) if (k in o && !short(o[k])) return null;
  return { machine: o.machine as string, kind: o.kind as string, ...("project" in o ? { project: o.project as string } : {}), ...("session" in o ? { session: o.session as string } : {}) };
}

function parseButton(v: unknown): Button | null {
  if (typeof v !== "object" || v === null || Array.isArray(v)) return null;
  const o = v as Record<string, unknown>;
  if (!short(o.text)) return null;
  if (o.kind === "press" && only(o, "kind", "text", "reference") && typeof o.reference === "string" && REFERENCE.test(o.reference)) {
    return { kind: "press", text: o.text, reference: o.reference };
  }
  if (o.kind === "faceId" && only(o, "kind", "text", "nonce") && typeof o.nonce === "string" && NONCE.test(o.nonce)) {
    return { kind: "faceId", text: o.text, nonce: o.nonce };
  }
  return null;
}

/** A send request from untrusted JSON, or null when anything about it is off. */
export function parseSend(body: string): Send | null {
  let v: unknown;
  try {
    v = JSON.parse(body);
  } catch {
    return null;
  }
  if (typeof v !== "object" || v === null || Array.isArray(v)) return null;
  const o = v as Record<string, unknown>;
  if (o.kind === "ack") {
    if (!only(o, "kind", "callback", "text") || typeof o.callback !== "string" || !CALLBACK.test(o.callback)) return null;
    if ("text" in o && typeof o.text !== "string") return null;
    return { kind: "ack", callback: o.callback, ...(typeof o.text === "string" ? { text: cut(o.text, ACK_MAX) } : {}) };
  }
  if (!isChat(o.chat)) return null;
  if (o.kind === "typing") return only(o, "kind", "chat") ? { kind: "typing", chat: o.chat } : null;
  if (o.kind === "pin") {
    if (!only(o, "kind", "chat", "message", "replaces") || !isMessageId(o.message)) return null;
    if (!("replaces" in o)) return { kind: "pin", chat: o.chat, message: o.message };
    // One replacing itself would end up unpinned.
    return isMessageId(o.replaces) && o.replaces !== o.message ? { kind: "pin", chat: o.chat, message: o.message, replaces: o.replaces } : null;
  }
  if (typeof o.text !== "string" || o.text.trim() === "") return null;
  let label: Label | undefined;
  if ("label" in o) {
    const l = parseLabel(o.label);
    if (!l) return null;
    label = l;
  }
  if (o.kind === "edit") {
    if (!only(o, "kind", "chat", "message", "label", "text") || !isMessageId(o.message)) return null;
    return { kind: "edit", chat: o.chat, message: o.message, text: o.text, ...(label ? { label } : {}) };
  }
  if (o.kind !== "message" || !only(o, "kind", "chat", "label", "text", "buttons", "fingerprint", "ring", "silent")) return null;
  const raw = o.buttons ?? [];
  if (!Array.isArray(raw) || raw.length > MAX_BUTTONS) return null;
  const buttons = raw.map(parseButton);
  if (buttons.some((b) => b === null)) return null;
  const bs = buttons as Button[];
  // A Face ID button opens the Mini App on a ring's item, which `m` and `r` name.
  const needsMachine = bs.some((b) => b.kind === "faceId");
  if (needsMachine !== ("fingerprint" in o)) return null;
  if ("fingerprint" in o && (typeof o.fingerprint !== "string" || !FINGERPRINT.test(o.fingerprint))) return null;
  if ("ring" in o && (typeof o.ring !== "string" || !Object.hasOwn(TEMPLATES, o.ring))) return null;
  if ("silent" in o && typeof o.silent !== "boolean") return null;
  return {
    kind: "message",
    chat: o.chat,
    text: o.text,
    buttons: bs,
    silent: o.silent === true,
    ...(label ? { label } : {}),
    ...(typeof o.fingerprint === "string" ? { fingerprint: o.fingerprint } : {}),
    ...(typeof o.ring === "string" ? { ring: o.ring as RingClass } : {}),
  };
}

/**
 * `s` within `max` UTF-16 units: whole when it fits, else cut with a visible
 * "…" as the last unit, never in the middle of a surrogate pair.
 */
export function cut(s: string, max: number): string {
  if (s.length <= max) return s;
  let end = max - 1;
  const last = s.charCodeAt(end - 1);
  if (last >= 0xd800 && last <= 0xdbff) end--;
  return `${s.slice(0, end)}…`;
}

/** A message's text as the relay sends it: its label's line, a line break, the text; drawn, and cut. */
function chatText(label: Label | undefined, text: string): Drawn {
  const line = label ? [label.machine, label.project, label.session, label.kind].filter((p) => p !== undefined).join(" · ") : null;
  return draw(line === null ? text : `${line}\n${text}`, TEXT_MAX);
}

/** A Telegram MessageEntity of the kinds the relay draws: presentation only, never a link. */
export interface Entity {
  type: "bold" | "italic" | "code" | "pre" | "blockquote" | "expandable_blockquote";
  offset: number;
  length: number;
}

/** A message's text with its formatting as Telegram's entities, offsets in UTF-16 code units. */
export interface Drawn {
  text: string;
  entities: Entity[];
}

/** Telegram draws at most this many entities in a message. */
const ENTITIES_MAX = 100;

/**
 * The few markdown marks Gruntas and the agents write, drawn as Telegram's own
 * formatting rather than shown as symbols: `**bold**`, `*italic*`,
 * `` `code` ``, ``` fenced blocks ```, a line's leading `- ` or `* ` as a
 * bullet, lines starting `> ` as a quote and lines starting `>> ` as a
 * collapsed quote the person taps open. Only presentation: no link, no mention, nothing that acts; a mark
 * without its pair stays as it was written. `[text](url)` becomes
 * "text (url)", so a link's target is always in sight. Then cut to `max`,
 * dropping or shortening what the cut reaches.
 */
export function draw(source: string, max: number): Drawn {
  let out = "";
  const entities: Entity[] = [];
  const lines = source.split("\n");
  // The quote the line before was in, if any: the next line of the same kind joins it.
  let quote = null as Entity | null;
  for (let i = 0; i < lines.length; i++) {
    let line = lines[i]!;
    if (i > 0) out += "\n";
    const q = /^(>>?)(?: |$)/.exec(line);
    const type = q ? (q[1] === ">>" ? "expandable_blockquote" : "blockquote") : null;
    if (q) line = line.slice(q[0].length);
    if (type === null || quote?.type !== type) quote = null;
    // A fenced block: its lines whole, as code.
    if (/^\s*```/.test(line)) {
      let j = i + 1;
      while (j < lines.length && !/^\s*```\s*$/.test(lines[j]!)) j++;
      if (j < lines.length) {
        const block = lines.slice(i + 1, j).join("\n");
        if (block.length) entities.push({ type: "pre", offset: out.length, length: block.length });
        out += block;
        i = j;
        continue;
      }
    }
    line = line.replace(/^(\s*)[-*] (?=\S)/, "$1• ").replace(/^#{1,6} (.+)$/, "**$1**");
    line = line.replace(/\[([^\]\n]{1,200})\]\((https?:\/\/[^\s)]{1,500})\)/g, "$1 ($2)");
    const start = out.length;
    out += inline(line, start, entities);
    if (type !== null) {
      if (quote) quote.length = out.length - quote.offset;
      else entities.push((quote = { type, offset: start, length: out.length - start }));
    }
  }
  // A quote of nothing draws nothing.
  for (let k = entities.length - 1; k >= 0; k--) if (entities[k]!.length === 0) entities.splice(k, 1);
  return fit({ text: out, entities: entities.slice(0, ENTITIES_MAX) }, max);
}

/** One line's inline marks drawn: its text, with each mark's entity pushed at `base` onwards. */
function inline(line: string, base: number, entities: Entity[]): string {
  let out = "";
  let i = 0;
  const word = (c: string | undefined) => c !== undefined && /[\p{L}\p{N}]/u.test(c);
  while (i < line.length) {
    const rest = line.slice(i);
    // `code`: nothing inside it is a mark.
    let m = /^`([^`\n]+)`/.exec(rest);
    if (m) {
      entities.push({ type: "code", offset: base + out.length, length: m[1]!.length });
      out += m[1];
      i += m[0].length;
      continue;
    }
    // **bold**, its inside drawn too.
    m = /^\*\*(?=\S)([^\n]*?\S)\*\*/.exec(rest);
    if (m) {
      const start = out.length;
      out += inline(m[1]!, base + start, entities);
      entities.push({ type: "bold", offset: base + start, length: out.length - start });
      i += m[0].length;
      continue;
    }
    // *italic*: not inside a word (2 * 3 * 4 stays as it is).
    m = /^\*(?=[^\s*])([^*\n]*?[^\s*])\*/.exec(rest);
    if (m && !word(line[i - 1]) && !word(line[i + m[0].length])) {
      const start = out.length;
      out += inline(m[1]!, base + start, entities);
      entities.push({ type: "italic", offset: base + start, length: out.length - start });
      i += m[0].length;
      continue;
    }
    out += line[i];
    i++;
  }
  return out;
}

/** `d` cut to `max` code units with a visible "…"; entities past the cut dropped, those across it shortened. */
function fit(d: Drawn, max: number): Drawn {
  const text = cut(d.text, max);
  if (text === d.text) return d;
  const end = text.length - 1;
  const entities = d.entities.filter((e) => e.offset < end).map((e) => ({ ...e, length: Math.min(e.length, end - e.offset) })).filter((e) => e.length > 0);
  return { text, entities };
}

/** A message's `text` and its `entities`, as the Bot API takes them: no parse mode, so nothing in the text is read as markup. */
function said(label: Label | undefined, text: string): { text: string; entities?: Entity[] } {
  const d = chatText(label, text);
  return d.entities.length ? { text: d.text, entities: d.entities } : { text: d.text };
}

/** The inline keyboard: a pair of buttons side by side, more one to a row. */
function keyboard(buttons: Button[], fingerprint: string | undefined): unknown[][] {
  const rows = buttons.map((b) =>
    b.kind === "press"
      ? { text: b.text, callback_data: b.reference }
      : { text: b.text, web_app: { url: `${MINI_APP}?m=${fingerprint}&r=${b.nonce}` } },
  );
  return rows.length <= 2 ? (rows.length ? [rows] : []) : rows.map((r) => [r]);
}

/**
 * Sent with its formatting; sent again as the same text with none when
 * Telegram refuses the formatting, so a drawing the relay got wrong costs
 * the person the bold, never the message.
 */
async function plainIfRefused(env: Env, method: string, text: { text: string; entities?: Entity[] }, rest: Record<string, unknown>): Promise<Called> {
  const sent = await call(env, method, { ...rest, ...text });
  if (sent.status === 400 && text.entities && /entit/i.test(sent.description ?? "")) return call(env, method, { ...rest, text: text.text });
  return sent;
}

/** Whether Telegram's refusal of a pin is the chat's own, the same however often it is asked. */
const refusedByChat = (c: Called) => c.status === 400 || c.status === 403;

/**
 * A message pinned without a notification, then the one it replaces unpinned,
 * so the chat has one pinned count. A chat that refuses the pin is an answer
 * (`pinned: false`), not an error to try again, and what was pinned stays.
 * Safe to send again: a message pinned already is pinned, and one Telegram
 * refuses to unpin (gone, or unpinned by the person) is taken to be no longer
 * in the way: asking again would change nothing.
 */
async function pin(env: Env, r: Extract<Send, { kind: "pin" }>): Promise<Response> {
  const on = await call(env, "pinChatMessage", { chat_id: r.chat, message_id: r.message, disable_notification: true });
  const already = on.status === 400 && /not[ _]modified/i.test(on.description ?? "");
  if (on.status !== 200 && !already) return refusedByChat(on) ? Response.json({ pinned: false }) : botError(on.status, on.retry);
  if (r.replaces !== undefined) {
    const off = await call(env, "unpinChatMessage", { chat_id: r.chat, message_id: r.replaces });
    if (off.status !== 200 && !refusedByChat(off)) return botError(off.status, off.retry);
  }
  return Response.json({ pinned: true });
}

async function chatSend(req: Request, env: Env): Promise<Response> {
  const refused = await registry(req, env);
  if (refused) return refused;
  const body = await read(req, SEND_MAX_BYTES);
  const r = body === null ? null : parseSend(body);
  if (!r) return status(400);
  if (r.kind === "pin") return pin(env, r);
  let sent: Called;
  switch (r.kind) {
    case "message": {
      // Only a ring spends the chat's budget; what answers the person is
      // limited only by Telegram.
      if (r.ring) {
        const retry = await take(env, r.chat);
        if (retry > 0) return held(retry);
      }
      sent = await plainIfRefused(env, "sendMessage", said(r.label, r.text), {
        chat_id: r.chat,
        link_preview_options: { is_disabled: true },
        disable_notification: r.silent,
        ...(r.buttons.length ? { reply_markup: { inline_keyboard: keyboard(r.buttons, r.fingerprint) } } : {}),
      });
      if (r.ring && sent.status !== 200) await giveBack(env, r.chat);
      break;
    }
    case "edit":
      // An edit with an empty keyboard drops the message's buttons.
      sent = await plainIfRefused(env, "editMessageText", said(r.label, r.text), {
        chat_id: r.chat,
        message_id: r.message,
        link_preview_options: { is_disabled: true },
        reply_markup: { inline_keyboard: [] },
      });
      break;
    case "typing":
      sent = await call(env, "sendChatAction", { chat_id: r.chat, action: "typing" });
      break;
    case "ack":
      sent = await call(env, "answerCallbackQuery", { callback_query_id: r.callback, ...(r.text ? { text: r.text } : {}) });
      break;
  }
  // An edit to the text it already has is done: Telegram says so with a 400.
  if (r.kind === "edit" && sent.status === 400 && sent.description?.includes("message is not modified")) return Response.json({ message: r.message });
  if (sent.status !== 200) return botError(sent.status, sent.retry);
  // A message and an edit return the message's id, which the registry keeps to route a reply.
  const id = (sent.result as { message_id?: unknown } | undefined)?.message_id;
  if (r.kind === "message" || r.kind === "edit") {
    return isMessageId(id) ? Response.json({ message: id }) : botError(0);
  }
  return Response.json({});
}

// --- /telegram: the webhook, forwarded to the registry (R-TC-1) ---

/** An update, as the registry's chat endpoint takes it: the sender, the chat message and what it holds. */
export type Forward =
  | { kind: "text"; update: number; chat: number; from: number; message: number; text: string }
  | { kind: "reply"; update: number; chat: number; from: number; message: number; to: number; text: string; quoted?: string }
  | { kind: "button"; update: number; chat: number; from: number; callback: string; to: number; reference: string }
  | { kind: "not_text"; update: number; chat: number; from: number; message: number }
  | { kind: "start"; update: number; chat: number; from: number; message: number };

type Obj = Record<string, unknown>;
const obj = (v: unknown): Obj | null => (typeof v === "object" && v !== null && !Array.isArray(v) ? (v as Obj) : null);

/**
 * What to forward for an update, or null to drop it: anything but a message
 * or a button press in a private chat, an edited message, the note that a
 * message was pinned, a press whose data is not a reference. What was typed is read only to be forwarded.
 */
export function forwardOf(body: string): Forward | null {
  let u: Obj | null;
  try {
    u = obj(JSON.parse(body));
  } catch {
    return null;
  }
  if (!u || !isMessageId(u.update_id)) return null;
  const update = u.update_id;
  const press = obj(u.callback_query);
  if (press) {
    const msg = obj(press.message);
    const chat = obj(msg?.chat);
    const from = obj(press.from);
    if (!msg || chat?.type !== "private" || !isChat(chat.id) || !isChat(from?.id) || !isMessageId(msg.message_id)) return null;
    if (typeof press.id !== "string" || !CALLBACK.test(press.id) || typeof press.data !== "string" || !REFERENCE.test(press.data)) return null;
    return { kind: "button", update, chat: chat.id, from: from.id, callback: press.id, to: msg.message_id, reference: press.data };
  }
  const msg = obj(u.message);
  const chat = obj(msg?.chat);
  const from = obj(msg?.from);
  if (!msg || chat?.type !== "private" || !isChat(chat.id) || !isChat(from?.id) || !isMessageId(msg.message_id)) return null;
  const at = { update, chat: chat.id, from: from.id, message: msg.message_id };
  // Telegram's own note that a message was pinned is nothing the person said.
  if ("pinned_message" in msg) return null;
  if (typeof msg.text !== "string") return { kind: "not_text", ...at };
  if (/^\/start(@\w+)?(\s|$)/.test(msg.text)) return { kind: "start", ...at };
  const to = obj(msg.reply_to_message);
  if (!to || !isMessageId(to.message_id)) return { kind: "text", ...at, text: msg.text };
  return { kind: "reply", ...at, to: to.message_id, text: msg.text, ...(typeof to.text === "string" ? { quoted: to.text } : {}) };
}

async function telegram(req: Request, env: Env): Promise<Response> {
  if (!configured(env.WEBHOOK_SECRET) || !configured(env.RING_SECRET) || !validUrl(env.CHAT_URL)) return status(503);
  if (!(await same(req.headers.get("x-telegram-bot-api-secret-token") ?? "", env.WEBHOOK_SECRET))) return status(401);
  const body = await read(req, UPDATE_MAX_BYTES);
  // Anything that is not worth forwarding is acknowledged and dropped:
  // Telegram resends an update until it gets a 200.
  const f = body === null ? null : forwardOf(body);
  if (!f) return status(200);
  // The registry down, unreachable or not answering as itself (a secret or a
  // route not yet in place) is a 502, so Telegram resends; it deduplicates on
  // `update`. Anything else it answers is final: a 200.
  try {
    const res = await fetch(env.CHAT_URL, {
      method: "POST",
      headers: { "content-type": "application/json", authorization: `Bearer ${env.RING_SECRET}` },
      body: JSON.stringify(f),
      signal: AbortSignal.timeout(10_000),
    });
    return status(RESEND.has(res.status) || res.status >= 500 ? 502 : 200);
  } catch {
    return status(502);
  }
}

/**
 * The registry's answers that say the deployment, not the update, is wrong:
 * a secret it doesn't know (401), its route not in place (404), a timeout
 * (408), its rate limit (429), and any 5xx. Every other answer is final; the
 * registry takes an update it won't act on (a stranger's) with a 200.
 */
const RESEND = new Set([401, 404, 408, 429]);

function validUrl(u: string | undefined): boolean {
  try {
    return typeof u === "string" && new URL(u).protocol === "https:";
  } catch {
    return false;
  }
}

function configured(secret: string | undefined): boolean {
  return typeof secret === "string" && secret.length >= SECRET_MIN;
}

/**
 * The body as UTF-8 text, or null past `max` bytes or when it is not UTF-8.
 * Read a chunk at a time and abandoned at the limit, so a body that declares
 * no length is never held whole.
 */
async function read(req: Request, max: number): Promise<string | null> {
  if (Number(req.headers.get("content-length") ?? "0") > max) return null;
  if (!req.body) return "";
  const reader = req.body.getReader();
  const chunks: Uint8Array[] = [];
  let size = 0;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    size += value.byteLength;
    if (size > max) {
      await reader.cancel().catch(() => {});
      return null;
    }
    chunks.push(value);
  }
  const bytes = new Uint8Array(size);
  let at = 0;
  for (const c of chunks) {
    bytes.set(c, at);
    at += c.byteLength;
  }
  try {
    return new TextDecoder("utf-8", { fatal: true }).decode(bytes);
  } catch {
    return null;
  }
}

/** Two secrets compared in constant time: their SHA-256s, byte by byte. */
async function same(a: string, b: string): Promise<boolean> {
  const enc = new TextEncoder();
  const [x, y] = await Promise.all([a, b].map((s) => crypto.subtle.digest("SHA-256", enc.encode(s))));
  const p = new Uint8Array(x!);
  const q = new Uint8Array(y!);
  let d = 0;
  for (let i = 0; i < p.length; i++) d |= p[i]! ^ q[i]!;
  return d === 0;
}

/** One message's worth of the chat's budget: 0 when taken, else seconds to wait. */
async function take(env: Env, chat: number): Promise<number> {
  const stub = env.LIMITER.get(env.LIMITER.idFromName(String(chat)));
  const res = await stub.fetch("https://limiter/take", { method: "POST" });
  return res.status === 200 ? 0 : Number(res.headers.get("retry-after") ?? "1");
}

/** A ring's slot given back when Telegram didn't send it, so a retried ring spends one slot, not one per try. */
async function giveBack(env: Env, chat: number): Promise<void> {
  const stub = env.LIMITER.get(env.LIMITER.idFromName(String(chat)));
  await stub.fetch("https://limiter/give", { method: "POST" });
}

/** What a Bot API call came to: its HTTP status (0 when it could not be reached) and its result. */
interface Called {
  status: number;
  result?: unknown;
  /** The Bot API's own wait (`parameters.retry_after`) when it answered 429. */
  retry?: number;
  /** Its error description. */
  description?: string;
}

/**
 * A Bot API method. The error is dropped, never thrown or logged: the URL it
 * was raised over holds the token.
 */
async function call(env: Env, method: string, body: Record<string, unknown>): Promise<Called> {
  try {
    const res = await fetch(`${API}/bot${env.BOT_TOKEN}/${method}`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(body),
    });
    const j = (await res.json().catch(() => null)) as { result?: unknown; description?: unknown; parameters?: { retry_after?: unknown } } | null;
    const retry = j?.parameters?.retry_after;
    return {
      status: res.status,
      result: j?.result,
      ...(typeof retry === "number" && retry > 0 ? { retry: Math.ceil(retry) } : {}),
      ...(typeof j?.description === "string" ? { description: j.description } : {}),
    };
  } catch {
    return { status: 0 };
  }
}

function status(code: number): Response {
  return new Response(null, { status: code });
}

/**
 * The Durable Object one chat's budget lives in: the times of its messages in
 * the last hour. One object per chat runs one request at a time, so two rings
 * at once can't both take the last message.
 */
export class ChatLimiter {
  private readonly state: LimiterState;

  constructor(state: LimiterState) {
    this.state = state;
  }

  async fetch(req: Request): Promise<Response> {
    const now = Date.now();
    const sent = ((await this.state.storage.get<number[]>("sent")) ?? []).filter((t) => now - t < 3_600_000);
    if (new URL(req.url).pathname === "/give") {
      sent.pop();
      await this.state.storage.put("sent", sent);
      return new Response(null, { status: 200 });
    }
    const last = sent[sent.length - 1];
    let wait = 0;
    if (last !== undefined && now - last < 1000 / PER_SECOND) wait = 1000 / PER_SECOND - (now - last);
    if (sent.length >= PER_HOUR) wait = Math.max(wait, 3_600_000 - (now - sent[0]!));
    if (wait > 0) return new Response(null, { status: 429, headers: { "retry-after": String(Math.ceil(wait / 1000)) } });
    sent.push(now);
    await this.state.storage.put("sent", sent);
    return new Response(null, { status: 200 });
  }
}
