// The Mini App's scan route (onboarding spec R-ONB2-14) on node's runner:
// the scanner's listeners, a Telegram that can't scan, and /add's words as
// a phone says them. The route in a browser is test/e2e.test.mjs's.

import { test } from "node:test";
import assert from "node:assert/strict";
import { Bridge, type BridgeWindow } from "./bridge.ts";
import { CANT_SCAN, FACE_ID_DIDNT_FINISH, NOT_AN_ADD_LINK, phoneCopy, scanToAdd, type AddDeps } from "./add.ts";
import { PASSKEY_DIDNT_FINISH, type View } from "../add/add.ts";

function telegram(scans = true) {
  const sent: string[] = [];
  const w: BridgeWindow = {
    TelegramWebviewProxy: {
      postEvent: (name) => {
        if (!scans && name === "web_app_open_scan_qr_popup") throw new Error("unsupported");
        sent.push(name);
      },
    },
  };
  const bridge = new Bridge(w);
  const read = (data: string) => w.Telegram!.WebView!.receiveEvent!("qr_text_received", JSON.stringify({ data }));
  return { bridge, sent, read };
}

function deps(bridge: Bridge, alive = () => true) {
  const said: string[] = [];
  const d: AddDeps = {
    root: null as never,
    bridge,
    call: () => Promise.reject(new Error("no worker")),
    userId: "u",
    account: null,
    fingerprint: null,
    stepUp: () => Promise.reject(new Error("no Face ID")),
    alive,
    said: (line) => void said.push(line),
  };
  return { d, said };
}

test("B07: a second tap while the scanner is open leaves one listener pair: one read, one answer", () => {
  const t = telegram();
  const { d, said } = deps(t.bridge);
  scanToAdd(d);
  scanToAdd(d);
  t.read("hello");
  assert.deepEqual(said, [NOT_AN_ADD_LINK]);
  // And none left once read.
  t.read("hello");
  assert.deepEqual(said, [NOT_AN_ADD_LINK]);
  assert.deepEqual(t.sent, ["web_app_open_scan_qr_popup", "web_app_open_scan_qr_popup", "web_app_close_scan_qr_popup"]);
});

test("B07: a Telegram that can't scan says so in one line, and keeps no listener", () => {
  const t = telegram(false);
  const { d, said } = deps(t.bridge);
  scanToAdd(d);
  assert.deepEqual(said, [CANT_SCAN]);
  t.read("hello");
  assert.deepEqual(said, [CANT_SCAN]);
});

test("B07: a read after a lock overtook the screen opens nothing and says nothing", () => {
  const t = telegram();
  const { d, said } = deps(t.bridge, () => false);
  scanToAdd(d);
  t.read("hello");
  assert.deepEqual(said, []);
});

test("B07: the phone says /add's words with Face ID and a QR, never a passkey, a browser or a link to open again", () => {
  const views: View[] = [
    { kind: "bad-link" },
    { kind: "unpaired" },
    { kind: "locked" },
    { kind: "no-account" },
    { kind: "unpinned" },
    { kind: "failed", why: PASSKEY_DIDNT_FINISH },
    { kind: "failed", why: "The request didn't go through. Try the link again." },
    { kind: "failed", why: "None of your machines could be reached. Open the link again to retry." },
    { kind: "failed", why: "This browser's approval key couldn't be published, so nothing was added. Try the link again." },
    { kind: "cancelled" },
  ];
  for (const v of views) {
    const c = phoneCopy(v);
    assert.doesNotMatch(c.message, /passkey|browser|link again|the link/i, c.message);
  }
  assert.equal(phoneCopy({ kind: "failed", why: PASSKEY_DIDNT_FINISH }).message, FACE_ID_DIDNT_FINISH);
  assert.equal(phoneCopy({ kind: "failed", why: "The request didn't go through. Try the link again." }).message, "The request didn't go through. Scan the QR again.");
  assert.equal(phoneCopy({ kind: "request", name: "m", os: "macOS", askedSeconds: 3, account: "a@b.c" }).title, "Add a machine to a@b.c?");
});
