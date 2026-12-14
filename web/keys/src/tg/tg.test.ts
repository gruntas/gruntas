// The Mini App's own logic (the Telegram spec, D2, D4, D5, D6), on node's
// runner: the bridge, the launch parameters, the 60-second lock and the
// relay's URLs. The page in a browser is test/e2e.test.mjs's.

import { test, mock } from "node:test";
import assert from "node:assert/strict";
import { Bridge, BridgeError, type BridgeWindow } from "./bridge.ts";
import { deviceFor, launchParams, nameApart, NOT_A_DEVICE, secretFromToken } from "./launch.ts";
import { lockWhenHidden, LOCK_AFTER_MS } from "./vault.ts";
import { Relay, RelayError } from "./relay.ts";
import { info, newSecret, unlockKey } from "./biometry.ts";

function fakeTelegram() {
  const sent: [string, unknown][] = [];
  const w: BridgeWindow = { TelegramWebviewProxy: { postEvent: (name, data) => void sent.push([name, JSON.parse(data)]) } };
  return { w, sent, bridge: new Bridge(w) };
}

test("the bridge sends over TelegramWebviewProxy, and hears every receiver Telegram calls, JSON or not", async () => {
  const { w, sent, bridge } = fakeTelegram();
  assert.ok(bridge.present);
  bridge.post("web_app_ready");
  assert.deepEqual(sent, [["web_app_ready", {}]]);
  const heard: unknown[] = [];
  bridge.on("biometry_info_received", (d) => heard.push(d));
  w.Telegram!.WebView!.receiveEvent!("biometry_info_received", '{"available":true}');
  w.TelegramGameProxy!.receiveEvent!("biometry_info_received", { available: false });
  w.TelegramGameProxy_receiveEvent!("biometry_info_received", "not json");
  assert.deepEqual(heard, [{ available: true }, { available: false }]);
  assert.throws(() => bridge.post("web_app_open_link" as never), BridgeError, "only the events the Mini App uses");
  assert.equal(new Bridge({}).present, false);
  assert.throws(() => new Bridge({}).post("web_app_ready"), BridgeError);
});

test("a request resolves with its answer", async () => {
  const { w, sent, bridge } = fakeTelegram();
  const asked = info(bridge);
  assert.equal(sent[0]![0], "web_app_biometry_get_info");
  w.Telegram!.WebView!.receiveEvent!("biometry_info_received", { available: true, type: "face" });
  assert.deepEqual(await asked, { available: true, type: "face" });
});

test("pairing writes a fresh secret, reads it back with one Face ID, and derives two keys from it; unlock reads it again", async () => {
  const { w, sent, bridge } = fakeTelegram();
  let token = "";
  w.TelegramWebviewProxy!.postEvent = (name, raw) => {
    const data = JSON.parse(raw);
    sent.push([name, data]);
    const answer = (ev: string, d: unknown) => queueMicrotask(() => w.Telegram!.WebView!.receiveEvent!(ev, JSON.stringify(d)));
    if (name === "web_app_biometry_request_access") answer("biometry_info_received", { available: true, access_granted: true });
    if (name === "web_app_biometry_update_token") ((token = data.token), answer("biometry_token_updated", { status: "updated" }));
    if (name === "web_app_biometry_request_auth") answer("biometry_auth_requested", { status: "authorized", token });
  };
  const made = await newSecret(bridge, { available: true, access_granted: false });
  assert.match(token, /^[0-9a-f]{64}$/);
  assert.deepEqual(sent.map(([n]) => n), ["web_app_biometry_request_access", "web_app_biometry_update_token", "web_app_biometry_request_auth"]);
  assert.equal(made.approvalSeed.length, 32);
  assert.deepEqual(made.key.usages.sort(), ["unwrapKey", "wrapKey"]);
  assert.equal(made.key.extractable, false);
  const daily = await unlockKey(bridge);
  assert.deepEqual(daily.usages, ["unwrapKey"]);
  // A token that is not a wrap secret opens nothing.
  token = "not a secret";
  await assert.rejects(unlockKey(bridge), BridgeError);
});

test("the device is named from Telegram's platform; Desktop and Web are not devices", () => {
  assert.deepEqual(deviceFor("ios"), { name: "Telegram on iPhone", os: "iOS" });
  assert.deepEqual(deviceFor("android"), { name: "Telegram on Android", os: "Android" });
  for (const p of ["tdesktop", "macos", "web", "weba", "webk", "unigram", ""]) assert.equal(deviceFor(p), null, p);
  assert.equal(nameApart("Telegram on iPhone", []), "Telegram on iPhone");
  assert.equal(nameApart("Telegram on iPhone", ["telegram  on iphone"]), "Telegram on iPhone 2", "a re-pair while the old one is listed");
  assert.equal(nameApart("Telegram on iPhone", ["Telegram on iPhone 2"]), "Telegram on iPhone");
  assert.equal(nameApart("Telegram on iPhone", "nonsense"), "Telegram on iPhone");
  assert.match(NOT_A_DEVICE, /^Telegram on this computer can't hold your keys\. Open Gruntas on your phone, or in your browser at keys\.gruntas\.com\/inbox\.$/);
});

test("the launch fragment gives the platform and the pairing session, from either place Telegram puts it", () => {
  const s = "0123456789abcdef0123456789abcdef";
  assert.deepEqual(launchParams(`#tgWebAppStartParam=${s}&tgWebAppPlatform=ios&tgWebAppVersion=9.6`), { platform: "ios", session: s, theme: null, initData: "" });
  const data = new URLSearchParams({ start_param: s, auth_date: "1", signature: "x" }).toString();
  assert.deepEqual(launchParams(`#tgWebAppData=${encodeURIComponent(data)}&tgWebAppPlatform=android`), { platform: "android", session: s, theme: null, initData: data });
  // The launch data is kept whole, as Telegram signed it, for the binding (D15).
  assert.equal(launchParams(`#tgWebAppData=${encodeURIComponent(data)}`).initData, data);
  assert.equal(launchParams(`#tgWebAppStartParam=ABCD-1234&tgWebAppPlatform=ios`).session, null, "a session id is 32 hex digits");
  assert.equal(secretFromToken("ab".repeat(32))?.length, 32);
  assert.equal(secretFromToken("ab".repeat(31)), null);
  assert.equal(secretFromToken(undefined), null);
});

test("the page locks once hidden for 60 seconds, by its timer or on its return", () => {
  mock.timers.enable({ apis: ["setTimeout"] });
  try {
    let now = 0;
    const listeners: (() => void)[] = [];
    const doc = { hidden: false, addEventListener: (_: string, f: () => void) => void listeners.push(f), removeEventListener: () => {} };
    let locks = 0;
    const stop = lockWhenHidden(doc as never, { lock: () => void locks++ }, LOCK_AFTER_MS, () => now);
    const set = (hidden: boolean) => ((doc.hidden = hidden), listeners.forEach((f) => f()));
    set(true);
    now = 59_000;
    mock.timers.tick(59_000);
    set(false);
    assert.equal(locks, 0, "59 seconds hidden keeps the keys");
    set(true);
    mock.timers.tick(LOCK_AFTER_MS);
    assert.equal(locks, 1, "the timer locks at 60 seconds");
    // A hidden page's timer may not run: the time is checked on return.
    set(false);
    set(true);
    const at = now;
    now = at + 61_000;
    set(false);
    assert.equal(locks, 2);
    stop();
  } finally {
    mock.timers.reset();
  }
});

test("the relay's URLs carry the session's id alone, never the code", async () => {
  const urls: string[] = [];
  const bodies: string[] = [];
  const fetcher = (async (url: string, init?: RequestInit) => {
    urls.push(url);
    if (init?.body) bodies.push(String(init.body));
    return new Response(JSON.stringify({ state: "open", user_id: "u", initiator_device: { id: "a" }, initiator_message: "0a0b", sealed_reply: null }), { status: 200 });
  }) as typeof fetch;
  const session = "f".repeat(32);
  const relay = new Relay("https://api.gruntas.com", session, fetcher, async () => {});
  await relay.read();
  await relay.put("join", "joiner_message", new Uint8Array([1, 2]));
  assert.deepEqual([...(await relay.await("initiator_message", Date.now() + 1000))], [10, 11]);
  assert.deepEqual(urls, [`https://api.gruntas.com/v1/telegram/pairing/${session}`, `https://api.gruntas.com/v1/telegram/pairing/${session}/join`, `https://api.gruntas.com/v1/telegram/pairing/${session}`]);
  assert.deepEqual(bodies, ['{"pairing":{"joiner_message":"0102"}}']);
});

test("a join refused for want of consent to going through Telegram says where to give it, and ends the pairing", async () => {
  const message = "Say yes to going through Telegram first: run `gruntas telegram` on one of your machines (gruntas 2026.12.25 or later).";
  const fetcher = (async () => Response.json({ error: { code: "telegram_consent_required", message } }, { status: 409 })) as typeof fetch;
  const relay = new Relay("https://api.gruntas.com", "f".repeat(32), fetcher, async () => {});
  await assert.rejects(relay.put("join", "joiner_message", new Uint8Array([1])), (e: unknown) => e instanceof RelayError && e.gone && e.message === message.slice(0, -1));
  // Any other 409 stays the registry's refusal, by status.
  const other = new Relay("https://api.gruntas.com", "f".repeat(32), (async () => new Response("{}", { status: 409 })) as typeof fetch, async () => {});
  await assert.rejects(other.put("join", "joiner_message", new Uint8Array([1])), (e: unknown) => e instanceof RelayError && e.gone && e.message === "the registry refused the pairing's join (409)");
});
