// D3, R-TG-1: the ring relay, the only holder of @gruntas_bot's token. A
// Cloudflare Worker with two routes and no dependencies:
//
//   POST /ring      the registry asks for a ring, under the shared secret;
//                   one fixed-template message with one Open button.
//   POST /telegram  the Bot API's webhook, under Telegram's secret-token
//                   header; any message gets the one fixed "Open Gruntas".
//
// Nothing a caller sends reaches a message but the machine's name, held to
// letters, digits, `.`, `_` and `-`; the fingerprint and the nonce reach the
// button's URL only as hex and base64url. It calls no Bot API method but
// sendMessage. Each chat gets at most one message a second and 30 an hour,
// counted by a Durable Object of its own (ChatLimiter), rings and replies
// together, since Telegram counts them together too.

/** The Worker's bindings: three secrets and the limiter's namespace. */
export interface Env {
  /** The bot's token, from BotFather. */
  BOT_TOKEN: string;
  /** The bearer the registry rings with. */
  RING_SECRET: string;
  /** setWebhook's secret_token, which Telegram sends back on every update. */
  WEBHOOK_SECRET: string;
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
export const REPLY = "Open Gruntas to see what needs you.";

/** A ring's body is small; anything bigger is refused before it is parsed. */
const RING_MAX_BYTES = 1024;
/** A Bot API update carries a message of up to 4096 characters and its entities. */
const UPDATE_MAX_BYTES = 64 * 1024;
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

/** The one reply to anything typed: fixed text and the Mini App's button. */
export function replyMessage(chat: number): Record<string, unknown> {
  return {
    chat_id: chat,
    text: REPLY,
    reply_markup: { inline_keyboard: [[{ text: "Open Gruntas", web_app: { url: MINI_APP } }]] },
  };
}

export default {
  async fetch(req: Request, env: Env): Promise<Response> {
    const path = new URL(req.url).pathname;
    if (path !== "/ring" && path !== "/telegram") return status(404);
    if (req.method !== "POST") return status(405);
    return path === "/ring" ? ring(req, env) : telegram(req, env);
  },
};

async function ring(req: Request, env: Env): Promise<Response> {
  if (!configured(env.RING_SECRET) || !configured(env.BOT_TOKEN)) return status(503);
  const auth = req.headers.get("authorization") ?? "";
  if (!auth.startsWith("Bearer ") || !(await same(auth.slice(7), env.RING_SECRET))) return status(401);
  const body = await read(req, RING_MAX_BYTES);
  const r = body === null ? null : parseRing(body);
  if (!r) return status(400);
  const retry = await take(env, r.chat);
  if (retry > 0) return new Response(null, { status: 429, headers: { "retry-after": String(retry) } });
  const sent = await send(env, ringMessage(r));
  return sent === 200 ? status(200) : Response.json({ error: "bot_api", status: sent }, { status: 502 });
}

async function telegram(req: Request, env: Env): Promise<Response> {
  if (!configured(env.WEBHOOK_SECRET) || !configured(env.BOT_TOKEN)) return status(503);
  if (!(await same(req.headers.get("x-telegram-bot-api-secret-token") ?? "", env.WEBHOOK_SECRET))) return status(401);
  const body = await read(req, UPDATE_MAX_BYTES);
  // Anything that is not a message in a private chat is acknowledged and
  // dropped: Telegram resends an update until it gets a 200.
  const chat = body === null ? null : privateChat(body);
  if (chat !== null && (await take(env, chat)) === 0) await send(env, replyMessage(chat));
  return status(200);
}

/** The private chat an update's message came from; what was typed is never read. */
function privateChat(body: string): number | null {
  try {
    const chat = JSON.parse(body)?.message?.chat;
    return chat?.type === "private" && isChat(chat.id) ? chat.id : null;
  } catch {
    return null;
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

/**
 * sendMessage, the one Bot API method the relay calls; the Bot API's HTTP
 * status, or 0 when it could not be reached. The error is dropped, never
 * thrown or logged: the URL it was raised over holds the token.
 */
async function send(env: Env, message: Record<string, unknown>): Promise<number> {
  try {
    const res = await fetch(`${API}/bot${env.BOT_TOKEN}/sendMessage`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(message),
    });
    return res.status;
  } catch {
    return 0;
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

  async fetch(_req: Request): Promise<Response> {
    const now = Date.now();
    const sent = ((await this.state.storage.get<number[]>("sent")) ?? []).filter((t) => now - t < 3_600_000);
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
