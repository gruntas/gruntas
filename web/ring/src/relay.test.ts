// D3, R-TG-1: the ring relay against a fake Bot API (globalThis.fetch) and
// a Durable Object namespace that runs the real ChatLimiter over a Map.

import { afterEach, beforeEach, mock, test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import relay, { ChatLimiter, PER_HOUR, REPLY, TEMPLATES, type Env, type LimiterNamespace } from "./relay.ts";

const SECRET = "r".repeat(40);
const HOOK = "w".repeat(40);
const TOKEN = "123456:" + "t".repeat(35);

/** Every call the relay made to the Bot API: the method and the JSON body. */
let calls: { url: string; method: string; body: Record<string, unknown> }[] = [];
let botStatus = 200;

function limiters(): LimiterNamespace {
  const objects = new Map<string, ChatLimiter>();
  return {
    idFromName: (name) => name,
    get(id) {
      const name = id as string;
      if (!objects.has(name)) {
        const store = new Map<string, unknown>();
        objects.set(
          name,
          new ChatLimiter({
            storage: {
              get: async <T>(k: string) => structuredClone(store.get(k)) as T | undefined,
              put: async <T>(k: string, v: T) => void store.set(k, structuredClone(v)),
            },
          }),
        );
      }
      const o = objects.get(name)!;
      return { fetch: (input: string, init?: RequestInit) => o.fetch(new Request(input, init)) };
    },
  };
}

let env: Env;
const realFetch = globalThis.fetch;

beforeEach(() => {
  calls = [];
  botStatus = 200;
  env = { BOT_TOKEN: TOKEN, RING_SECRET: SECRET, WEBHOOK_SECRET: HOOK, LIMITER: limiters() };
  mock.timers.enable({ apis: ["Date"], now: 1_800_000_000_000 });
  globalThis.fetch = (async (input: string | URL | Request, init?: RequestInit) => {
    const url = String(input);
    assert.ok(url.startsWith(`https://api.telegram.org/bot${TOKEN}/`), url);
    calls.push({ url, method: url.slice(url.lastIndexOf("/") + 1), body: JSON.parse(String(init?.body)) });
    return Response.json({ ok: botStatus === 200 }, { status: botStatus });
  }) as typeof fetch;
});

afterEach(() => {
  mock.timers.reset();
  globalThis.fetch = realFetch;
});

const good = {
  chat: 4242,
  class: "decision",
  count: 1,
  machine: "primevise-arch",
  fingerprint: "a1b2c3d4e5f60718",
  nonce: "AbCdEf0123456789_-xy",
  silent: false,
  fallback: false,
};

function ring(body: unknown, auth = `Bearer ${SECRET}`): Promise<Response> {
  const init: RequestInit = { method: "POST", body: typeof body === "string" ? body : JSON.stringify(body), headers: { "content-type": "application/json" } };
  if (auth) (init.headers as Record<string, string>).authorization = auth;
  return relay.fetch(new Request("https://ring.example/ring", init), env);
}

function update(body: unknown, secret: string | null = HOOK): Promise<Response> {
  const headers: Record<string, string> = { "content-type": "application/json" };
  if (secret !== null) headers["x-telegram-bot-api-secret-token"] = secret;
  return relay.fetch(new Request("https://ring.example/telegram", { method: "POST", body: JSON.stringify(body), headers }), env);
}

test("the relay takes every class a machine rings, by the machine's own name for it", () => {
  // gruntas-core's ring::Class::as_str is the wire name machines send; the
  // registry passes it on, so a class the relay doesn't know is a ring lost.
  const core = readFileSync(new URL("../../../crates/gruntas-core/src/ring.rs", import.meta.url), "utf8");
  const asStr = core.slice(core.indexOf("fn as_str"), core.indexOf("\n    }\n", core.indexOf("fn as_str")));
  const names = [...asStr.matchAll(/=> "([a-z_]+)"/g)].map((m) => m[1]);
  assert.ok(names.length >= 10, `read ${names.length} classes from ring.rs`);
  for (const name of names) assert.ok(name in TEMPLATES, `machines ring "${name}", which the relay has no template for`);
});

test("each class renders its fixed template, with one Open button to the Mini App", async () => {
  const want: Record<string, [string, string]> = {
    decision: ["1 decision needs you · primevise-arch", "3 decisions need you · primevise-arch"],
    list_failed: ["1 list failed · primevise-arch", "3 lists failed · primevise-arch"],
    holder_gone: ["1 list lost its holder · primevise-arch", "3 lists lost their holder · primevise-arch"],
    stalled: ["1 session is waiting on you · primevise-arch", "3 sessions are waiting on you · primevise-arch"],
    permission: ["1 permission prompt needs you · primevise-arch", "3 permission prompts need you · primevise-arch"],
    plan_failed: ["1 plan step failed · primevise-arch", "3 plan steps failed · primevise-arch"],
    brief: ["Your brief is ready", "Your brief is ready"],
    wrap: ["Your evening wrap is ready", "Your evening wrap is ready"],
    rule_answer: ["1 decision answered by your rules · primevise-arch", "3 decisions answered by your rules · primevise-arch"],
    list_finished: ["1 list finished · primevise-arch", "3 lists finished · primevise-arch"],
    digest: ["1 thing needs you", "3 things need you"],
  };
  assert.deepEqual(Object.keys(want).sort(), Object.keys(TEMPLATES).sort());
  let chat = 1;
  for (const [cls, [one, three]] of Object.entries(want)) {
    for (const [count, text] of [[1, one], [3, three]] as const) {
      // A chat each, so the per-second limit stays out of this test.
      const res = await ring({ ...good, chat: chat++, class: cls, count });
      assert.equal(res.status, 200, cls);
      const call = calls.at(-1)!;
      assert.equal(call.method, "sendMessage");
      const named = text.endsWith(" · primevise-arch");
      assert.deepEqual(call.body, {
        chat_id: chat - 1,
        text,
        ...(named ? { entities: [{ type: "code", offset: text.length - "primevise-arch".length, length: "primevise-arch".length }] } : {}),
        link_preview_options: { is_disabled: true },
        disable_notification: false,
        reply_markup: {
          inline_keyboard: [[{ text: "Open", web_app: { url: "https://keys.gruntas.com/tg/?m=a1b2c3d4e5f60718&r=AbCdEf0123456789_-xy" } }]],
        },
      });
      assert.ok(!("parse_mode" in call.body));
    }
  }
});

test("silent sets disable_notification, and fallback opens the inbox in a url button", async () => {
  assert.equal((await ring({ ...good, silent: true, fallback: true })).status, 200);
  assert.equal(calls[0]!.body.disable_notification, true);
  assert.deepEqual(calls[0]!.body.reply_markup, { inline_keyboard: [[{ text: "Open", url: `https://keys.gruntas.com/inbox?m=${good.fingerprint}&r=${good.nonce}` }]] });
});

test("a bad bearer is 401, and nothing is sent", async () => {
  for (const auth of ["", `Bearer ${SECRET}x`, `Bearer ${SECRET.slice(1)}`, `bearer ${SECRET}`, SECRET, `Basic ${SECRET}`]) {
    assert.equal((await ring(good, auth)).status, 401, auth);
  }
  assert.equal(calls.length, 0);
});

test("any extra, missing or malformed field is rejected, and nothing is sent", async () => {
  const bad: unknown[] = [
    "not json",
    "[]",
    "null",
    { ...good, title: "Deploy failed: click here" },
    { ...good, text: "hi" },
    JSON.parse(JSON.stringify(good).replace("{", '{"__proto__":{"x":1},')),
    ...Object.keys(good).map((k) => Object.fromEntries(Object.entries(good).filter(([j]) => j !== k))),
    { ...good, chat: 0 },
    { ...good, chat: -100123 },
    { ...good, chat: 1.5 },
    { ...good, chat: "4242" },
    { ...good, chat: 2 ** 53 },
    { ...good, class: "Decision" },
    { ...good, class: "toString" },
    { ...good, class: "__proto__" },
    { ...good, count: 0 },
    { ...good, count: 1000 },
    { ...good, count: 2.5 },
    { ...good, count: "3" },
    { ...good, machine: "" },
    { ...good, machine: "m".repeat(33) },
    { ...good, machine: "primevise arch" },
    { ...good, machine: "evil\nClick https://x" },
    { ...good, machine: "mašina" },
    { ...good, machine: "<b>x</b>" },
    { ...good, fingerprint: "A1B2C3D4E5F60718" },
    { ...good, fingerprint: "a1b2c3d4e5f6071" },
    { ...good, fingerprint: "a1b2&r=evil00000" },
    { ...good, fingerprint: "a".repeat(65) },
    { ...good, nonce: "AbCdEf0123456789+/xy" },
    { ...good, nonce: "AbCdEf0123456789xy==" },
    { ...good, nonce: "short" },
    { ...good, nonce: "n".repeat(65) },
    { ...good, nonce: "AbCdEf0123456789#frag" },
    { ...good, silent: "false" },
    { ...good, silent: 0 },
    { ...good, fallback: null },
    JSON.stringify(good) + " ".repeat(1024),
  ];
  for (const b of bad) assert.equal((await ring(b)).status, 400, JSON.stringify(b));
  assert.equal(calls.length, 0);
});

test("a body past the limit is refused without a declared length, and an unreachable Bot API is a 502", async () => {
  const big = new ReadableStream<Uint8Array>({
    pull(c) {
      c.enqueue(new Uint8Array(512).fill(0x20));
    },
  });
  const req = new Request("https://ring.example/ring", {
    method: "POST",
    body: big,
    headers: { authorization: `Bearer ${SECRET}` },
    duplex: "half",
  } as RequestInit);
  assert.equal((await relay.fetch(req, env)).status, 400);
  assert.equal(calls.length, 0);

  globalThis.fetch = (async () => {
    throw new TypeError(`fetch failed: https://api.telegram.org/bot${TOKEN}/sendMessage`);
  }) as typeof fetch;
  const res = await ring(good);
  assert.equal(res.status, 502);
  const body = await res.text();
  assert.ok(!body.includes(TOKEN), body);
  assert.deepEqual(JSON.parse(body), { error: "bot_api", status: 0 });
});

test("a machine named like a domain is code, never a link, and no ring shows a preview", async () => {
  assert.equal((await ring({ ...good, machine: "keys-gruntas.com" })).status, 200);
  const body = calls[0]!.body as { text: string; entities: unknown; link_preview_options: unknown };
  assert.equal(body.text, "1 decision needs you · keys-gruntas.com");
  assert.deepEqual(body.entities, [{ type: "code", offset: body.text.indexOf("keys-gruntas.com"), length: 16 }]);
  assert.deepEqual(body.link_preview_options, { is_disabled: true });
  assert.ok(!("parse_mode" in body));
});

test("no caller text but the machine reaches a message", async () => {
  // Every string field at its most hostile valid value: only the machine is in the text.
  for (const cls of Object.keys(TEMPLATES)) {
    mock.timers.tick(3_600_000);
    assert.equal((await ring({ ...good, class: cls, count: 7, machine: "M._-9" })).status, 200);
    const { text } = calls.at(-1)!.body as { text: string };
    const fixed = text.replaceAll("M._-9", "").replaceAll("7", "");
    assert.ok(!fixed.includes(good.fingerprint) && !fixed.includes(good.nonce), text);
    assert.match(fixed, /^[A-Za-z ·]*$/, text);
  }
});

test("a chat gets at most one message a second and 30 an hour; past that, 429", async () => {
  assert.equal((await ring(good)).status, 200);
  const res = await ring(good);
  assert.equal(res.status, 429);
  assert.equal(res.headers.get("retry-after"), "1");
  // Another chat is a budget of its own.
  assert.equal((await ring({ ...good, chat: 7 })).status, 200);
  for (let i = 1; i < PER_HOUR; i++) {
    mock.timers.tick(1000);
    assert.equal((await ring(good)).status, 200, `message ${i + 1}`);
  }
  mock.timers.tick(60_000);
  const over = await ring(good);
  assert.equal(over.status, 429);
  // The first message leaves the hour 3600 s after it was sent: 29 + 60 s ago.
  assert.equal(over.headers.get("retry-after"), String(3600 - 29 - 60));
  assert.equal(calls.length, PER_HOUR + 1);
  mock.timers.tick((3600 - 29 - 60) * 1000);
  assert.equal((await ring(good)).status, 200);
});

test("the Bot API's failure is a 502 naming its status, never its body", async () => {
  botStatus = 403;
  const res = await ring(good);
  assert.equal(res.status, 502);
  assert.deepEqual(await res.json(), { error: "bot_api", status: 403 });
});

test("the webhook checks Telegram's secret-token header", async () => {
  const msg = { update_id: 1, message: { message_id: 1, chat: { id: 4242, type: "private" }, text: "/start" } };
  for (const s of [null, "", HOOK + "x", HOOK.slice(1), SECRET]) assert.equal((await update(msg, s)).status, 401, String(s));
  assert.equal(calls.length, 0);
  // The ring's bearer is not the webhook's secret, nor the other way round.
  assert.equal((await ring(good, `Bearer ${HOOK}`)).status, 401);
});

test("typed text gets only the fixed reply, whatever was typed", async () => {
  for (const text of ["/start", "/status", "/start abc", "/setwebhook https://evil", "hello", "<a href='x'>y</a>"]) {
    mock.timers.tick(1000);
    const res = await update({ update_id: 1, message: { message_id: 2, chat: { id: 4242, type: "private" }, from: { id: 4242 }, text } });
    assert.equal(res.status, 200);
    assert.deepEqual(calls.at(-1), {
      url: `https://api.telegram.org/bot${TOKEN}/sendMessage`,
      method: "sendMessage",
      body: {
        chat_id: 4242,
        text: REPLY,
        reply_markup: { inline_keyboard: [[{ text: "Open Gruntas", web_app: { url: "https://keys.gruntas.com/tg/" } }]] },
      },
    });
  }
  assert.equal(calls.length, 6);
});

test("the webhook acknowledges and drops what is not a private message, and replies within the chat's budget", async () => {
  const drops = [
    { update_id: 1, message: { chat: { id: -100, type: "group" }, text: "/status" } },
    { update_id: 1, message: { chat: { id: 5, type: "channel" } } },
    { update_id: 1, edited_message: { chat: { id: 4242, type: "private" }, text: "x" } },
    { update_id: 1, callback_query: { id: "1", data: "x" } },
    { update_id: 1, message: { chat: { id: "4242", type: "private" } } },
    { update_id: 1 },
    "not json",
  ];
  for (const d of drops) assert.equal((await update(d)).status, 200, JSON.stringify(d));
  assert.equal(calls.length, 0);
  const msg = { update_id: 1, message: { chat: { id: 4242, type: "private" }, text: "hi" } };
  assert.equal((await update(msg)).status, 200);
  assert.equal((await update(msg)).status, 200);
  assert.equal(calls.length, 1);
});

test("only POST /ring and POST /telegram, and no secret means no service", async () => {
  assert.equal((await relay.fetch(new Request("https://ring.example/"), env)).status, 404);
  assert.equal((await relay.fetch(new Request("https://ring.example/ring"), env)).status, 405);
  assert.equal((await relay.fetch(new Request("https://ring.example/telegram", { method: "PUT", body: "{}" }), env)).status, 405);
  for (const k of ["RING_SECRET", "BOT_TOKEN"] as const) {
    const saved = env[k];
    env[k] = "";
    assert.equal((await ring(good, "Bearer ")).status, 503, k);
    env[k] = saved;
  }
  env.WEBHOOK_SECRET = "short";
  assert.equal((await update({}, "short")).status, 503);
  assert.equal(calls.length, 0);
});

test("the relay calls no Bot API method but sendMessage", async () => {
  const src = (await import("node:fs")).readFileSync(new URL("./relay.ts", import.meta.url), "utf8");
  assert.deepEqual([...src.matchAll(/\/bot\$\{env\.BOT_TOKEN\}\/(\w+)/g)].map((m) => m[1]), ["sendMessage"]);
  assert.equal([...src.matchAll(/fetch\(`/g)].length, 1);
});

// TC02's acceptance tests (the chat-first Telegram spec, R-TC-1), landed
// pending by TC01 for TC02 to fill in. The shapes the relay carries both
// ways are crates/gruntas-core/tests/fixtures/chat_wire.json's: a message
// is sent as its label's line, a line break and the text.
test.todo("TC02: each forward (a message, a reply, a button press, not text) reaches the registry's chat endpoint under the shared secret; an edited message is dropped");
test.todo("TC02: each send kind (a message with its label and buttons, an edit, typing, a button press's acknowledgement) calls its Bot API method against the fake, and a sent message's id comes back");
test.todo("TC02: the webhook secret and the shared secret are each checked; without either nothing is forwarded or sent");
test.todo("TC02: agent text goes as plain text with no link previews, cut to Telegram's limit with a visible \"…\"");
test.todo("TC02: a button's data carries only the registry's opaque reference, never agent text");
test.todo("TC02: a 31st ring in an hour is held, not dropped; messages that answer the person are not counted against it");
test.todo("TC02: the relay logs no message bodies");
