// D3, R-TG-1: the ring relay against a fake Bot API (globalThis.fetch) and
// a Durable Object namespace that runs the real ChatLimiter over a Map.

import { afterEach, beforeEach, mock, test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import relay, { ChatLimiter, draw, PER_HOUR, TEXT_MAX, TEMPLATES, type Entity, type Env, type LimiterNamespace } from "./relay.ts";

const SECRET = "r".repeat(40);
const HOOK = "w".repeat(40);
const TOKEN = "123456:" + "t".repeat(35);
const CHAT_URL = "https://registry.example/v1/chat/updates";

/** Every call the relay made to the Bot API: the method and the JSON body. */
let calls: { url: string; method: string; body: Record<string, unknown> }[] = [];
let botStatus = 200;
/** What the relay forwarded to the registry, and the status the fake registry answers with. */
let forwards: { auth: string | null; body: Record<string, unknown> }[] = [];
let registryStatus = 200;
let nextId = 100;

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
  env = { BOT_TOKEN: TOKEN, RING_SECRET: SECRET, WEBHOOK_SECRET: HOOK, CHAT_URL, LIMITER: limiters() };
  forwards = [];
  registryStatus = 200;
  nextId = 100;
  mock.timers.enable({ apis: ["Date"], now: 1_800_000_000_000 });
  globalThis.fetch = (async (input: string | URL | Request, init?: RequestInit) => {
    const url = String(input);
    if (url === CHAT_URL) {
      forwards.push({ auth: new Headers(init?.headers).get("authorization"), body: JSON.parse(String(init?.body)) });
      return new Response(null, { status: registryStatus });
    }
    assert.ok(url.startsWith(`https://api.telegram.org/bot${TOKEN}/`), url);
    calls.push({ url, method: url.slice(url.lastIndexOf("/") + 1), body: JSON.parse(String(init?.body)) });
    return Response.json({ ok: botStatus === 200, result: { message_id: nextId++ } }, { status: botStatus });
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
    machine_name: ["1 machine renamed · primevise-arch", "3 machines renamed · primevise-arch"],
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

test("only POST /ring, /send and /telegram, and no secret means no service", async () => {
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
  env.WEBHOOK_SECRET = HOOK;
  for (const url of ["", "http://registry.example/chat", "not a url"]) {
    env.CHAT_URL = url;
    assert.equal((await update({ update_id: 1 })).status, 503, url);
  }
  env.CHAT_URL = CHAT_URL;
  assert.equal((await send({ kind: "typing", chat: 1 }, "")).status, 401);
  env.RING_SECRET = "short";
  assert.equal((await send({ kind: "typing", chat: 1 })).status, 503);
  assert.equal(calls.length, 0);
});


// --- R-TC-1: the chat both ways ---

function send(body: unknown, auth = `Bearer ${SECRET}`): Promise<Response> {
  const headers: Record<string, string> = { "content-type": "application/json" };
  if (auth) headers.authorization = auth;
  return relay.fetch(new Request("https://ring.example/send", { method: "POST", body: typeof body === "string" ? body : JSON.stringify(body), headers }), env);
}

const label = { machine: "studio", project: "storefront", kind: "Decision" };
const priv = { id: 4242, type: "private" };
const person = { id: 4242 };

test("a message, a reply, /start and what is not text are each forwarded to the registry under the shared secret", async () => {
  const sent: [unknown, unknown][] = [
    [{ update_id: 1, message: { message_id: 812, chat: priv, from: person, text: "what's stuck?" } }, { kind: "text", update: 1, chat: 4242, from: 4242, message: 812, text: "what's stuck?" }],
    [
      { update_id: 2, message: { message_id: 813, chat: priv, from: person, text: "Stripe", reply_to_message: { message_id: 790, text: "studio · storefront · Decision\nWhich?" } } },
      { kind: "reply", update: 2, chat: 4242, from: 4242, message: 813, to: 790, text: "Stripe", quoted: "studio · storefront · Decision\nWhich?" },
    ],
    // A reply to a message with no text (a photo, say) has no quoted text.
    [{ update_id: 3, message: { message_id: 814, chat: priv, from: person, text: "x", reply_to_message: { message_id: 5 } } }, { kind: "reply", update: 3, chat: 4242, from: 4242, message: 814, to: 5, text: "x" }],
    [{ update_id: 4, message: { message_id: 815, chat: priv, from: person, text: "/start" } }, { kind: "start", update: 4, chat: 4242, from: 4242, message: 815 }],
    [{ update_id: 5, message: { message_id: 816, chat: priv, from: person, text: "/start ref" } }, { kind: "start", update: 5, chat: 4242, from: 4242, message: 816 }],
    [{ update_id: 5, message: { message_id: 816, chat: priv, from: person, text: "/start@gruntas_bot" } }, { kind: "start", update: 5, chat: 4242, from: 4242, message: 816 }],
    [{ update_id: 5, message: { message_id: 816, chat: priv, from: person, text: "/starting" } }, { kind: "text", update: 5, chat: 4242, from: 4242, message: 816, text: "/starting" }],
    // /status and the like are text for Gruntas, not commands of the relay's.
    [{ update_id: 6, message: { message_id: 817, chat: priv, from: person, text: "/status" } }, { kind: "text", update: 6, chat: 4242, from: 4242, message: 817, text: "/status" }],
  ];
  for (const kind of ["voice", "photo", "sticker", "document", "video_note"]) {
    sent.push([{ update_id: 7, message: { message_id: 820, chat: priv, from: person, [kind]: {}, caption: "see" } }, { kind: "not_text", update: 7, chat: 4242, from: 4242, message: 820 }]);
  }
  for (const [u, want] of sent) {
    forwards = [];
    const res = await update(u);
    assert.equal(res.status, 200, JSON.stringify(u));
    assert.deepEqual(forwards, [{ auth: `Bearer ${SECRET}`, body: want }]);
  }
  // Nothing is sent to the Bot API for an update: the registry decides what to say.
  assert.equal(calls.length, 0);
});

test("a button press is forwarded with its message and its opaque reference", async () => {
  const press = { update_id: 9, callback_query: { id: "1234567890", from: person, message: { message_id: 790, chat: priv }, data: "option:b" } };
  assert.equal((await update(press)).status, 200);
  assert.deepEqual(forwards, [{ auth: `Bearer ${SECRET}`, body: { kind: "button", update: 9, chat: 4242, from: 4242, callback: "1234567890", to: 790, reference: "option:b" } }]);
  assert.equal(calls.length, 0);
});

test("edited messages, other chats and malformed updates are dropped with a 200", async () => {
  const drops = [
    { update_id: 1, edited_message: { message_id: 1, chat: priv, from: person, text: "x" } },
    // The note Telegram adds when the relay, or the person, pins a message.
    { update_id: 1, message: { message_id: 1, chat: priv, from: person, pinned_message: { message_id: 790, chat: priv, text: "0 need you" } } },
    { update_id: 1, message: { message_id: 1, chat: { id: -100, type: "group" }, from: person, text: "/status" } },
    { update_id: 1, message: { message_id: 1, chat: { id: 5, type: "channel" } } },
    { update_id: 1, message: { message_id: 1, chat: { id: "4242", type: "private" }, from: person, text: "x" } },
    { update_id: 1, message: { chat: priv, from: person, text: "x" } },
    { update_id: 1, message: { message_id: 1, chat: priv, text: "no sender" } },
    { update_id: 1, callback_query: { id: "1", from: person, message: { message_id: 1, chat: { id: -1, type: "group" } }, data: "stop" } },
    { update_id: 1, callback_query: { id: "1", from: person, message: { message_id: 1, chat: priv }, data: "Open the pod bay doors" } },
    { update_id: 1, callback_query: { id: "1", from: person, data: "stop" } },
    { text: "no update id", message: { message_id: 1, chat: priv, from: person, text: "x" } },
    { update_id: 1 },
    "not json",
    "[]",
  ];
  for (const d of drops) assert.equal((await update(d)).status, 200, JSON.stringify(d));
  assert.equal(forwards.length, 0);
  assert.equal(calls.length, 0);
});

test("the webhook's secret and the shared secret are each checked; without either nothing is forwarded or sent", async () => {
  const msg = { update_id: 1, message: { message_id: 1, chat: priv, from: person, text: "hi" } };
  for (const s of [null, "", HOOK + "x", HOOK.slice(1), SECRET]) assert.equal((await update(msg, s)).status, 401, String(s));
  assert.equal(forwards.length, 0);
  // The ring's bearer is not the webhook's secret, nor the other way round.
  assert.equal((await ring(good, `Bearer ${HOOK}`)).status, 401);
  assert.equal((await send({ kind: "typing", chat: 4242 }, `Bearer ${HOOK}`)).status, 401);
  for (const auth of ["", `Bearer ${SECRET}x`, `bearer ${SECRET}`, SECRET, `Basic ${SECRET}`]) {
    assert.equal((await send({ kind: "message", chat: 4242, text: "hi" }, auth)).status, 401, auth);
  }
  assert.equal(calls.length, 0);
  // What reaches the registry carries the shared secret, and only it.
  assert.equal((await update(msg)).status, 200);
  assert.equal(forwards[0]!.auth, `Bearer ${SECRET}`);
});

test("a registry that is down or misdeployed is a 502 so Telegram resends; any other answer is final", async () => {
  const msg = { update_id: 1, message: { message_id: 1, chat: priv, from: person, text: "hi" } };
  registryStatus = 503;
  assert.equal((await update(msg)).status, 502);
  // A secret or route not in place yet is the deployment's fault, not the update's.
  for (const code of [401, 404, 408, 429]) {
    registryStatus = code;
    assert.equal((await update(msg)).status, 502, String(code));
  }
  // A refusal of this update is final, a 403 included: Telegram would resend it for a day.
  for (const code of [400, 403, 422]) {
    registryStatus = code;
    assert.equal((await update(msg)).status, 200, String(code));
  }
  const real = globalThis.fetch;
  globalThis.fetch = (async () => {
    throw new TypeError(`fetch failed: ${CHAT_URL}`);
  }) as typeof fetch;
  assert.equal((await update(msg)).status, 502);
  globalThis.fetch = real;
});

test("a message is sent as its label's line, a line break and the text, with its buttons, and its id comes back", async () => {
  const res = await send({
    kind: "message",
    chat: 4242,
    label,
    text: "Which payment provider?",
    buttons: [
      { kind: "press", text: "Stripe", reference: "option:a" },
      { kind: "press", text: "Adyen", reference: "option:b" },
      { kind: "press", text: "Neither", reference: "option:c" },
    ],
    ring: "decision",
    silent: true,
  });
  assert.equal(res.status, 200);
  assert.deepEqual(await res.json(), { message: 100 });
  assert.deepEqual(calls.at(-1), {
    url: `https://api.telegram.org/bot${TOKEN}/sendMessage`,
    method: "sendMessage",
    body: {
      chat_id: 4242,
      text: "studio · storefront · Decision\nWhich payment provider?",
      link_preview_options: { is_disabled: true },
      disable_notification: true,
      reply_markup: {
        inline_keyboard: [[{ text: "Stripe", callback_data: "option:a" }], [{ text: "Adyen", callback_data: "option:b" }], [{ text: "Neither", callback_data: "option:c" }]],
      },
    },
  });
  // A session's part sits between the project and the kind; a label is optional; no buttons, no keyboard.
  await send({ kind: "message", chat: 4242, label: { machine: "studio", project: "storefront", session: "checkout", kind: "Finished" }, text: "Done." });
  assert.equal((calls.at(-1)!.body as { text: string }).text, "studio · storefront · checkout · Finished\nDone.");
  assert.ok(!("reply_markup" in calls.at(-1)!.body));
  await send({ kind: "message", chat: 4242, text: "Nothing is stuck." });
  assert.equal((calls.at(-1)!.body as { text: string }).text, "Nothing is stuck.");
  assert.equal((calls.at(-1)!.body as { disable_notification: boolean }).disable_notification, false);
});

test("a permission prompt's Deny and Allow with Face ID sit side by side; Face ID opens the Mini App on the ring's item", async () => {
  const fingerprint = "a1b2c3d4e5f60718";
  const nonce = "fedcba9876543210fedcba9876543210";
  const res = await send({
    kind: "message",
    chat: 4242,
    label: { machine: "studio", project: "storefront", session: "checkout", kind: "Permission" },
    text: "Bash: npm publish",
    buttons: [
      { kind: "press", text: "Deny", reference: "deny" },
      { kind: "faceId", text: "Allow with Face ID", nonce },
    ],
    fingerprint,
    ring: "permission",
  });
  assert.equal(res.status, 200);
  assert.deepEqual((calls.at(-1)!.body as { reply_markup: unknown }).reply_markup, {
    inline_keyboard: [[{ text: "Deny", callback_data: "deny" }, { text: "Allow with Face ID", web_app: { url: `https://keys.gruntas.com/tg/?m=${fingerprint}&r=${nonce}` } }]],
  });
});

test("an edit shows the answer and drops the buttons, typing and a press's acknowledgement call their methods", async () => {
  const edit = await send({ kind: "edit", chat: 4242, message: 790, label, text: "Answered: Stripe. The run carries on." });
  assert.equal(edit.status, 200);
  assert.deepEqual(await edit.json(), { message: 100 });
  assert.deepEqual(calls.at(-1), {
    url: `https://api.telegram.org/bot${TOKEN}/editMessageText`,
    method: "editMessageText",
    body: {
      chat_id: 4242,
      message_id: 790,
      text: "studio · storefront · Decision\nAnswered: Stripe. The run carries on.",
      link_preview_options: { is_disabled: true },
      reply_markup: { inline_keyboard: [] },
    },
  });
  assert.equal((await send({ kind: "typing", chat: 4242 })).status, 200);
  assert.deepEqual(calls.at(-1)!.body, { chat_id: 4242, action: "typing" });
  assert.equal(calls.at(-1)!.method, "sendChatAction");
  assert.equal((await send({ kind: "ack", callback: "1234567890" })).status, 200);
  assert.deepEqual(calls.at(-1), { url: `https://api.telegram.org/bot${TOKEN}/answerCallbackQuery`, method: "answerCallbackQuery", body: { callback_query_id: "1234567890" } });
  assert.equal((await send({ kind: "ack", callback: "1234567890", text: "This was already answered." })).status, 200);
  assert.deepEqual(calls.at(-1)!.body, { callback_query_id: "1234567890", text: "This was already answered." });
});

/** The Bot API answering each method as `answers` says, else 200; what it was asked, in order. */
function botAnswers(answers: Record<string, { status: number; description?: string; retry?: number }>): [string, unknown][] {
  const asked: [string, unknown][] = [];
  globalThis.fetch = (async (input: string, init?: RequestInit) => {
    const method = input.slice(input.lastIndexOf("/") + 1);
    asked.push([method, JSON.parse(String(init?.body))]);
    const a = answers[method] ?? { status: 200 };
    return Response.json({ ok: a.status === 200, result: true, description: a.description, ...(a.retry ? { parameters: { retry_after: a.retry } } : {}) }, { status: a.status });
  }) as typeof fetch;
  return asked;
}

test("a pin pins the message without a notification, and unpins the one it replaces", async () => {
  let asked = botAnswers({});
  const first = await send({ kind: "pin", chat: 4242, message: 790 });
  assert.equal(first.status, 200);
  assert.deepEqual(await first.json(), { pinned: true });
  assert.deepEqual(asked, [["pinChatMessage", { chat_id: 4242, message_id: 790, disable_notification: true }]]);
  asked = botAnswers({});
  const next = await send({ kind: "pin", chat: 4242, message: 801, replaces: 790 });
  assert.deepEqual([next.status, await next.json()], [200, { pinned: true }]);
  assert.deepEqual(asked, [
    ["pinChatMessage", { chat_id: 4242, message_id: 801, disable_notification: true }],
    ["unpinChatMessage", { chat_id: 4242, message_id: 790 }],
  ]);
});

test("a chat that refuses a pin is an answer, not an error to try again, and what was pinned stays", async () => {
  for (const no of [{ status: 400, description: "Bad Request: message to pin not found" }, { status: 403, description: "Forbidden: bot was blocked by the user" }]) {
    const asked = botAnswers({ pinChatMessage: no });
    const res = await send({ kind: "pin", chat: 4242, message: 801, replaces: 790 });
    assert.deepEqual([res.status, await res.json()], [200, { pinned: false }], no.description);
    assert.equal(asked.length, 1, "nothing was unpinned");
  }
});

test("a pin sent again is safe: one already pinned is pinned, one no longer pinned is no error", async () => {
  for (const description of ["Bad Request: CHAT_NOT_MODIFIED", "Bad Request: chat is not modified"]) {
    const asked = botAnswers({ pinChatMessage: { status: 400, description }, unpinChatMessage: { status: 400, description: "Bad Request: message to unpin not found" } });
    const res = await send({ kind: "pin", chat: 4242, message: 801, replaces: 790 });
    assert.deepEqual([res.status, await res.json()], [200, { pinned: true }], description);
    assert.equal(asked.length, 2);
  }
});

test("a pin Telegram could not take now is worth another try, the unpin included", async () => {
  for (const method of ["pinChatMessage", "unpinChatMessage"]) {
    botAnswers({ [method]: { status: 429, retry: 7 } });
    const held = await send({ kind: "pin", chat: 4242, message: 801, replaces: 790 });
    assert.deepEqual([held.status, held.headers.get("retry-after")], [429, "7"], method);
    botAnswers({ [method]: { status: 500 } });
    const down = await send({ kind: "pin", chat: 4242, message: 801, replaces: 790 });
    assert.deepEqual([down.status, await down.json()], [502, { error: "bot_api", status: 500 }], method);
  }
});

test("agent text is never markup: no parse mode, no preview, no hidden link; only bold, italic and code are drawn", async () => {
  const hostile = "<a href='https://evil.example'>Click</a> *bold* [x](https://evil.example) https://evil.example";
  assert.equal((await send({ kind: "message", chat: 4242, label, text: hostile, buttons: [{ kind: "press", text: "<b>Stripe</b>", reference: "option:a" }] })).status, 200);
  const body = calls.at(-1)!.body as { text: string; entities: Entity[] } & Record<string, unknown>;
  // The HTML stays as it was typed; a link's target is in sight, never behind its text.
  assert.equal(body.text, "studio · storefront · Decision\n<a href='https://evil.example'>Click</a> bold x (https://evil.example) https://evil.example");
  assert.deepEqual(body.link_preview_options, { is_disabled: true });
  assert.ok(!("parse_mode" in body));
  assert.deepEqual(body.entities, [{ type: "italic", offset: body.text.indexOf("bold"), length: 4 }]);
  assert.ok(body.entities.every((e) => ["bold", "italic", "code", "pre"].includes(e.type)));
  // A text with nothing to draw carries no entities.
  await send({ kind: "message", chat: 4242, text: "Nothing is stuck." });
  assert.ok(!("entities" in (calls.at(-1)!.body as object)));
});

test("Gruntas's markdown is drawn as Telegram's formatting, in UTF-16 offsets, and what doesn't pair stays as typed", () => {
  const d = draw("**3 decisions need you.**\n- Fix *now* ★\n* `cp -R` 👍 is **bold**\n2 * 3 * 4 and snake_case_name and **unpaired", 4096);
  assert.equal(d.text, "3 decisions need you.\n• Fix now ★\n• cp -R 👍 is bold\n2 * 3 * 4 and snake_case_name and **unpaired");
  const at = (t: string, s: string) => ({ offset: d.text.indexOf(s), length: s.length, type: t });
  assert.deepEqual(d.entities.map((e) => ({ offset: e.offset, length: e.length, type: e.type })).sort((a, b) => a.offset - b.offset),
    [at("bold", "3 decisions need you."), at("italic", "now"), at("code", "cp -R"), at("bold", "bold")]);
  // The emoji is two UTF-16 units, so what follows it counts them.
  assert.equal(d.text.indexOf("bold") - d.text.indexOf("👍"), 6);
  const fenced = draw("Run:\n```\nmake check\nmake signoff\n```\nThen push.", 4096);
  assert.equal(fenced.text, "Run:\nmake check\nmake signoff\nThen push.");
  assert.deepEqual(fenced.entities, [{ type: "pre", offset: 5, length: "make check\nmake signoff".length }]);
  assert.equal(draw("# Status", 4096).text, "Status");
  // Cut: an entity the cut reaches is shortened, one past it dropped.
  const long = draw(`**${"a".repeat(20)}** *tail*`, 10);
  assert.equal(long.text, `${"a".repeat(9)}…`);
  assert.deepEqual(long.entities, [{ type: "bold", offset: 0, length: 9 }]);
});

test("agent text is cut to Telegram's limit with a visible …, and a text that fits is whole", async () => {
  assert.equal(TEXT_MAX, 4096);
  const prefix = "studio · storefront · Decision\n";
  const fits = "x".repeat(TEXT_MAX - prefix.length);
  await send({ kind: "message", chat: 4242, label, text: fits });
  assert.equal((calls.at(-1)!.body as { text: string }).text, prefix + fits);
  await send({ kind: "message", chat: 4242, label, text: fits + "y" });
  let text = (calls.at(-1)!.body as { text: string }).text;
  assert.equal(text.length, TEXT_MAX);
  assert.ok(text.startsWith(prefix) && text.endsWith("x…"), text.slice(-5));
  // The cut never splits an emoji's surrogate pair; a label alone is never cut away.
  await send({ kind: "message", chat: 4242, label, text: "😀".repeat(TEXT_MAX) });
  text = (calls.at(-1)!.body as { text: string }).text;
  assert.ok(text.length <= TEXT_MAX && text.endsWith("😀…"), text.slice(-4));
  assert.ok(text.startsWith(prefix));
  await send({ kind: "edit", chat: 4242, message: 1, text: "z".repeat(60_000) });
  text = (calls.at(-1)!.body as { text: string }).text;
  assert.equal(text.length, TEXT_MAX);
  assert.ok(text.endsWith("z…"));
  await send({ kind: "ack", callback: "1", text: "q".repeat(500) });
  assert.equal((calls.at(-1)!.body as { text: string }).text.length, 200);
});

test("a button's data is only the machine's opaque reference, never agent text", async () => {
  const text = "Pay with Stripe, whose key is sk_live_secret";
  await send({ kind: "message", chat: 4242, label, text, buttons: [{ kind: "press", text, reference: "option:a" }] });
  const data = (calls.at(-1)!.body as { reply_markup: { inline_keyboard: { callback_data: string }[][] } }).reply_markup.inline_keyboard[0]![0]!.callback_data;
  assert.equal(data, "option:a");
  // A reference that is not one's shape is refused, so text can't ride there; the button's text isn't data.
  const before = calls.length;
  for (const reference of ["", "option b; rm -rf", text, "x".repeat(33), "ö", "a\nb", "a/b"]) {
    assert.equal((await send({ kind: "message", chat: 4242, text: "x", buttons: [{ kind: "press", text: "b", reference }] })).status, 400, reference);
  }
  assert.equal(calls.length, before);
});

test("a send request that is off in any field is a 400, and nothing is sent", async () => {
  const press = { kind: "press", text: "Stop", reference: "stop" };
  const face = { kind: "faceId", text: "Approve with Face ID", nonce: "0123456789abcdef0123456789abcdef" };
  const bad: unknown[] = [
    "not json",
    "[]",
    "null",
    {},
    { kind: "nope", chat: 1, text: "x" },
    { kind: "message", chat: 0, text: "x" },
    { kind: "message", chat: "4242", text: "x" },
    { kind: "message", chat: -100, text: "x" },
    { kind: "message", chat: 1, text: "" },
    { kind: "message", chat: 1, text: "   " },
    { kind: "message", chat: 1, text: 5 },
    { kind: "message", chat: 1, text: "x", parse_mode: "HTML" },
    { kind: "message", chat: 1, text: "x", reply_markup: {} },
    { kind: "message", chat: 1, text: "x", label: { machine: "studio\nfake", kind: "Decision" } },
    { kind: "message", chat: 1, text: "x", label: { machine: "studio\u2028fake", kind: "Decision" } },
    { kind: "message", chat: 1, text: "x", label: { machine: "studio" } },
    { kind: "message", chat: 1, text: "x", label: { machine: "", kind: "D" } },
    { kind: "message", chat: 1, text: "x", label: { machine: "m", kind: "D", extra: "x" } },
    { kind: "message", chat: 1, text: "x", label: "studio" },
    { kind: "message", chat: 1, text: "x", buttons: "none" },
    { kind: "message", chat: 1, text: "x", buttons: Array.from({ length: 9 }, () => press) },
    { kind: "message", chat: 1, text: "x", buttons: [{ ...press, extra: 1 }] },
    { kind: "message", chat: 1, text: "x", buttons: [{ kind: "url", text: "x", url: "https://evil.example" }] },
    { kind: "message", chat: 1, text: "x", buttons: [{ kind: "press", text: "", reference: "stop" }] },
    { kind: "message", chat: 1, text: "x", buttons: [{ ...face, nonce: "xyz" }], fingerprint: "a1b2c3d4e5f60718" },
    // Face ID needs the machine, and the machine needs a Face ID button.
    { kind: "message", chat: 1, text: "x", buttons: [face] },
    { kind: "message", chat: 1, text: "x", buttons: [press], fingerprint: "a1b2c3d4e5f60718" },
    { kind: "message", chat: 1, text: "x", buttons: [face], fingerprint: "A1B2&r=evil" },
    { kind: "message", chat: 1, text: "x", ring: "Decision" },
    { kind: "message", chat: 1, text: "x", ring: "__proto__" },
    { kind: "message", chat: 1, text: "x", silent: "yes" },
    { kind: "edit", chat: 1, text: "x" },
    { kind: "edit", chat: 1, message: 0, text: "x" },
    { kind: "edit", chat: 1, message: 5, text: "x", buttons: [press] },
    { kind: "pin", chat: 1 },
    { kind: "pin", message: 5 },
    { kind: "pin", chat: 1, message: 0 },
    { kind: "pin", chat: 1, message: "5" },
    { kind: "pin", chat: 1, message: 5, text: "x" },
    { kind: "pin", chat: 1, message: 5, silent: false },
    { kind: "pin", chat: 1, message: 5, replaces: 0 },
    { kind: "pin", chat: 1, message: 5, replaces: null },
    { kind: "pin", chat: 1, message: 5, replaces: 5 },
    { kind: "typing" },
    { kind: "typing", chat: 1, text: "x" },
    { kind: "ack" },
    { kind: "ack", callback: "abc" },
    { kind: "ack", callback: "1", chat: 1 },
    { kind: "ack", callback: "1", text: 5 },
    JSON.stringify({ kind: "message", chat: 1, text: "x".repeat(70_000) }),
  ];
  for (const b of bad) assert.equal((await send(b)).status, 400, JSON.stringify(b)?.slice(0, 120));
  assert.equal(calls.length, 0);
});

test("the Bot API's failure on a send is a 502 naming its status, and no id comes back", async () => {
  botStatus = 400;
  const res = await send({ kind: "edit", chat: 4242, message: 1, text: "x" });
  assert.equal(res.status, 502);
  assert.deepEqual(await res.json(), { error: "bot_api", status: 400 });
  globalThis.fetch = (async () => {
    throw new TypeError(`fetch failed: https://api.telegram.org/bot${TOKEN}/sendMessage`);
  }) as typeof fetch;
  const down = await send({ kind: "typing", chat: 4242 });
  assert.equal(down.status, 502);
  const body = await down.text();
  assert.ok(!body.includes(TOKEN), body);
  // An answer from the Bot API that holds no message id for a message is no success.
  globalThis.fetch = (async () => Response.json({ ok: true })) as typeof fetch;
  assert.equal((await send({ kind: "message", chat: 4242, text: "x" })).status, 502);
});

test("Telegram's own flood limit is held with its wait, and an edit to the text it has is done", async () => {
  globalThis.fetch = (async () => Response.json({ ok: false, parameters: { retry_after: 7 } }, { status: 429 })) as typeof fetch;
  const res = await send({ kind: "message", chat: 4242, text: "x" });
  assert.equal(res.status, 429);
  assert.equal(res.headers.get("retry-after"), "7");
  assert.equal((await ring(good)).status, 429);
  globalThis.fetch = (async () => Response.json({ ok: false, description: "Bad Request: message is not modified" }, { status: 400 })) as typeof fetch;
  const edit = await send({ kind: "edit", chat: 4242, message: 790, text: "Answered" });
  assert.equal(edit.status, 200);
  assert.deepEqual(await edit.json(), { message: 790 });
  // Any other 400 is a refusal.
  globalThis.fetch = (async () => Response.json({ ok: false, description: "Bad Request: chat not found" }, { status: 400 })) as typeof fetch;
  assert.equal((await send({ kind: "edit", chat: 4242, message: 790, text: "x" })).status, 502);
});

test("labels and buttons may hold a ZWJ emoji, but no character that changes how the line reads", async () => {
  const family = "👨‍👩‍👧 shop";
  assert.equal((await send({ kind: "message", chat: 4242, label: { machine: "studio", project: family, kind: "Decision" }, text: "x", buttons: [{ kind: "press", text: family, reference: "a" }] })).status, 200);
  assert.equal((await send({ kind: "message", chat: 4242, text: "x", buttons: [{ kind: "press", text: "☀️ Sunny", reference: "a" }] })).status, 200);
  const before = calls.length;
  // A right-to-left override, a bidi isolate, a zero-width space, a byte-order mark, a private-use character.
  for (const bad of ["Keep\u202Eti pord", "a\u2066b\u2069", "a\u200Bb", "\uFEFFstudio", "a\uE000"]) {
    assert.equal((await send({ kind: "message", chat: 4242, label: { machine: "studio", project: bad, kind: "Decision" }, text: "x" })).status, 400, `label ${JSON.stringify(bad)}`);
    assert.equal((await send({ kind: "message", chat: 4242, text: "x", buttons: [{ kind: "press", text: bad, reference: "a" }] })).status, 400, `button ${JSON.stringify(bad)}`);
  }
  // Still 64 code points at most.
  assert.equal((await send({ kind: "message", chat: 4242, text: "x", buttons: [{ kind: "press", text: "a".repeat(65), reference: "a" }] })).status, 400);
  assert.equal(calls.length, before, "nothing was sent");
});

test("a ring Telegram doesn't send gives its slot back, so a retried ring spends one slot", async () => {
  const ringSend = { kind: "message", chat: 4242, label, text: "Which?", ring: "decision" };
  const real = globalThis.fetch;
  globalThis.fetch = (async () => Response.json({ ok: false, parameters: { retry_after: 1 } }, { status: 429 })) as typeof fetch;
  // Thirty refused tries, a second apart, spend nothing of the hour's budget...
  for (let i = 0; i < PER_HOUR; i++) {
    assert.equal((await send(ringSend)).status, 429, `try ${i + 1}`);
    assert.equal((await ring(good)).status, 429);
    mock.timers.tick(1000);
  }
  globalThis.fetch = real;
  // ...so the ring goes once Telegram takes it.
  assert.equal((await send(ringSend)).status, 200);
});

test("a 31st ring in an hour is held with its wait, not dropped; messages that answer the person are not counted", async () => {
  const ringSend = { kind: "message", chat: 4242, label, text: "Which?", ring: "decision" };
  assert.equal((await send(ringSend)).status, 200);
  // Messages that answer the person spend nothing, even many in one second.
  for (let i = 0; i < 40; i++) assert.equal((await send({ kind: "message", chat: 4242, label, text: `reply ${i}` })).status, 200);
  assert.equal((await send({ kind: "edit", chat: 4242, message: 1, text: "Answered" })).status, 200);
  assert.equal((await send({ kind: "typing", chat: 4242 })).status, 200);
  assert.equal((await send({ kind: "ack", callback: "1" })).status, 200);
  // A ring in the same second is held, and the old /ring shares the budget.
  assert.equal((await send(ringSend)).status, 429);
  assert.equal((await ring(good)).status, 429);
  for (let i = 1; i < PER_HOUR; i++) {
    mock.timers.tick(1000);
    assert.equal((await send(ringSend)).status, 200, `ring ${i + 1}`);
  }
  mock.timers.tick(60_000);
  const before = calls.length;
  const over = await send(ringSend);
  assert.equal(over.status, 429);
  assert.equal(over.headers.get("retry-after"), String(3600 - 29 - 60));
  assert.equal(calls.length, before, "the held ring sent nothing");
  // An answer still goes while the rings wait.
  assert.equal((await send({ kind: "message", chat: 4242, label, text: "Done." })).status, 200);
  // Held, not dropped: asked again when the hour has moved on, it goes.
  mock.timers.tick((3600 - 29 - 60) * 1000);
  assert.equal((await send(ringSend)).status, 200);
  // Another chat has a budget of its own.
  assert.equal((await send({ ...ringSend, chat: 7 })).status, 200);
});

test("the relay logs no message bodies", async () => {
  // Nothing in the source writes to a console, and no console method is
  // called through every route, including the failures.
  const src = readFileSync(new URL("./relay.ts", import.meta.url), "utf8");
  assert.ok(!/console\./.test(src), "relay.ts writes to a console");
  const logged: unknown[][] = [];
  const spies = (["log", "info", "warn", "error", "debug", "trace"] as const).map((m) => mock.method(console, m, (...a: unknown[]) => void logged.push(a)));
  const secret = "SECRET-WORDS-the-person-typed";
  await update({ update_id: 1, message: { message_id: 1, chat: priv, from: person, text: secret } });
  await update({ update_id: 2, message: { message_id: 1, chat: priv, from: person, text: secret, reply_to_message: { message_id: 2, text: secret } } });
  registryStatus = 500;
  await update({ update_id: 3, message: { message_id: 1, chat: priv, from: person, text: secret } });
  await send({ kind: "message", chat: 4242, label, text: secret });
  await send({ kind: "message", chat: 4242, label, text: secret, ring: "decision" });
  await send({ kind: "message", chat: 4242, label, text: secret, ring: "decision" });
  await send({ kind: "edit", chat: 4242, message: 1, text: secret });
  await send({ kind: "message", chat: 4242, text: secret, buttons: "bad" });
  botStatus = 500;
  await send({ kind: "message", chat: 4242, text: secret });
  globalThis.fetch = (async () => {
    throw new TypeError(`fetch failed ${secret}`);
  }) as typeof fetch;
  await send({ kind: "message", chat: 4242, text: secret });
  await update({ update_id: 4, message: { message_id: 1, chat: priv, from: person, text: secret } });
  for (const s of spies) s.mock.restore();
  assert.deepEqual(logged, []);
  const wrangler = readFileSync(new URL("../wrangler.toml", import.meta.url), "utf8");
  assert.ok(!/observability|logpush|tail_consumers/.test(wrangler), "the relay's config turns logging on");
});

test("the relay calls only the Bot API methods the chat needs, each through one call site", () => {
  const src = readFileSync(new URL("./relay.ts", import.meta.url), "utf8");
  assert.deepEqual([...src.matchAll(/(?:call|plainIfRefused)\(env, "(\w+)"/g)].map((m) => m[1]).sort(), ["answerCallbackQuery", "editMessageText", "pinChatMessage", "sendChatAction", "sendMessage", "sendMessage", "unpinChatMessage"]);
  // The one call by a method's name is the formatting's fallback, which sends the method it was given.
  assert.equal([...src.matchAll(/call\(env, method,/g)].length, 2);
  // The Bot API is reached in one place, and the registry in one.
  assert.equal([...src.matchAll(/fetch\(`/g)].length, 1);
  assert.equal([...src.matchAll(/fetch\(env\.CHAT_URL/g)].length, 1);
});

test("lines starting > are a quote and >> a collapsed one, each run of lines one entity, its inside still drawn", () => {
  const d = draw("**2 things need you**\n- mintis: credentials\n>> Why: the first ship\n>> needs **them** now.\n> said before\nend\n>>\n>> again", 4096);
  assert.equal(d.text, "2 things need you\n• mintis: credentials\nWhy: the first ship\nneeds them now.\nsaid before\nend\n\nagain");
  const of = (type: string) => d.entities.filter((e) => e.type === type).map((e) => d.text.slice(e.offset, e.offset + e.length));
  assert.deepEqual(of("expandable_blockquote"), ["Why: the first ship\nneeds them now.", "\nagain"]);
  assert.deepEqual(of("blockquote"), ["said before"]);
  assert.deepEqual(of("bold"), ["2 things need you", "them"]);
  // A > inside a line, or with no space after it, is text.
  assert.deepEqual(draw("a > b\n>x", 4096), { text: "a > b\n>x", entities: [] });
});

test("a formatting Telegram refuses is sent again as the same text with none: the message is never lost", async () => {
  const seen: Record<string, unknown>[] = [];
  globalThis.fetch = (async (_: string, init?: RequestInit) => {
    const body = JSON.parse(String(init?.body)) as Record<string, unknown>;
    seen.push(body);
    return "entities" in body
      ? Response.json({ ok: false, description: "Bad Request: can't parse entities: wrong offset" }, { status: 400 })
      : Response.json({ ok: true, result: { message_id: 7 } });
  }) as typeof fetch;
  const res = await send({ kind: "message", chat: 4242, text: "**Nothing needs you.**" });
  assert.equal(res.status, 200);
  assert.deepEqual(await res.json(), { message: 7 });
  assert.equal(seen.length, 2);
  assert.equal(seen[1]!.text, "Nothing needs you.");
  // Any other refusal is not retried.
  seen.length = 0;
  globalThis.fetch = (async (_: string, init?: RequestInit) => {
    seen.push(JSON.parse(String(init?.body)) as Record<string, unknown>);
    return Response.json({ ok: false, description: "Forbidden: bot was blocked by the user" }, { status: 403 });
  }) as typeof fetch;
  assert.notEqual((await send({ kind: "message", chat: 4242, text: "**x**" })).status, 200);
  assert.equal(seen.length, 1);
});
