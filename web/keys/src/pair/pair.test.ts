// The pairing page's own rules (BRD-7, D6): the browser's name, what it takes
// from the dashboard's link, and when it tells a browser it can't pair.

import { test } from "node:test";
import assert from "node:assert/strict";
import { browserName, cannotPair, deviceName, fromFragment, normalizeCode } from "./pair.ts";

const chromeLinux = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36";
const chromeMac = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36";
const safariMac = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.0 Safari/605.1.15";
const firefoxWin = "Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:140.0) Gecko/20100101 Firefox/140.0";
const edgeWin = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36 Edg/140.0.0.0";

test("a browser is named '<browser> on <os>', and the device list keeps the os as the CLI names it", () => {
  assert.deepEqual(deviceName({ userAgent: chromeLinux, platform: "Linux x86_64" }), { name: "Chrome on Linux", os: "Linux" });
  assert.deepEqual(deviceName({ userAgent: chromeMac, platform: "MacIntel" }), { name: "Chrome on macOS", os: "macOS" });
  assert.deepEqual(deviceName({ userAgent: safariMac, platform: "MacIntel" }), { name: "Safari on macOS", os: "macOS" });
  assert.deepEqual(deviceName({ userAgent: firefoxWin, platform: "Win32" }), { name: "Firefox on Windows", os: "Windows" });
  assert.deepEqual(deviceName({ userAgent: edgeWin, uaPlatform: "Windows" }), { name: "Edge on Windows", os: "Windows" });
  assert.equal(browserName({ userAgent: "HeadlessChrome/140.0.0.0" }), "Chrome");
});

test("Brave, whose user agent is Chrome's or Safari's, is named by navigator.brave", () => {
  assert.deepEqual(deviceName({ userAgent: chromeMac, platform: "MacIntel", brave: true }), { name: "Brave on macOS", os: "macOS" });
  assert.deepEqual(deviceName({ userAgent: safariMac, platform: "iPhone", brave: true }), { name: "Brave on iOS", os: "iOS" });
  assert.deepEqual(deviceName({ userAgent: chromeMac, platform: "MacIntel", brave: false }), { name: "Chrome on macOS", os: "macOS" });
});

test("the link names the person and the machine showing the code, or nothing", () => {
  const machine = "0123456789abcdef0123456789abcdef";
  assert.deepEqual(fromFragment(`#user=u_42&machine=${machine}`), { userId: "u_42", aDevice: machine });
  for (const bad of ["", "#", "#user=u_42", `#machine=${machine}`, `#user=a/b&machine=${machine}`, "#user=u&machine=XYZ", `#user=&machine=${machine}`]) assert.equal(fromFragment(bad), null, bad);
});

test("a browser without SharedWorker or PRF is told it can't pair", async () => {
  const pk = (caps?: Record<string, boolean>) => Object.assign(function () {}, caps ? { getClientCapabilities: async () => caps } : {});
  assert.match((await cannotPair({ PublicKeyCredential: pk(), credentials: {} })) ?? "", /SharedWorker/);
  assert.match((await cannotPair({ SharedWorker: function () {}, credentials: {} })) ?? "", /no passkeys/);
  assert.match((await cannotPair({ SharedWorker: function () {}, PublicKeyCredential: pk({ "extension:prf": false }), credentials: {} })) ?? "", /PRF/);
  assert.equal(await cannotPair({ SharedWorker: function () {}, PublicKeyCredential: pk({ "extension:prf": true }), credentials: {} }), null);
  assert.equal(await cannotPair({ SharedWorker: function () {}, PublicKeyCredential: pk(), credentials: {} }), null);
});

test("a typed code loses its spaces and its case", () => {
  assert.equal(normalizeCode(" abcd-efgh "), "ABCD-EFGH");
});
