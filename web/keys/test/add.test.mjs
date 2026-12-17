// Adding a machine by link (Onboarding 2 spec, list B): the key origin's
// slices, landed pending by B01. Each ticket turns its own into a test.
import { test } from "node:test";

// B06: the /add page. Its tests run on node's runner, in make check:
// src/add/add.test.ts (the page and the worker's gate: the request shown,
// signed, sealed and Done with a fake passkey; the fragment in no request
// and cleared after; the 800 ms arming; the act and code only inside the
// seal; no expiry past 10 minutes; the unpaired seam), src/headers.test.ts
// (/add's CSP is /inbox's), and the module's own in crates/gruntas-wasm.
// Two stay pending, returned by B06 to be decided:
// - the registry's request carries no keys (add_link_wire.json, `fetch`), so
//   the page has none to hold to the link's key hash; the adding machine's
//   pairing does (PairA::with_code).
// - no pairing carries a browser's approval key yet: the browser's pairing
//   (core, CLI and /pair) would carry it, and the pins' record is B03's.
test.todo("B06: the page refuses when the request's keys do not match the link's key hash prefix");
test.todo("B06: a browser's approval key reaches the machine pairing it inside that pairing, which pins it; a key published later by the daily device key is not auto-pinned");

// B07: the Mini App's scan route.
test.todo("B07: with the fake Telegram bridge, a scanned link shows the request, and Face ID signs and seals");
test.todo("B07: a scan of anything else is refused, with one line");

// B08: a first-ever machine.
test.todo("B08: with a fake identity provider, a fresh account signs in through the link, B registers, and the browser is a pinned approver");
test.todo("B08: the return address can't be changed");
test.todo("B08: skipping the passkey still completes");

// B09: restore from a synced passkey.
test.todo("B09: restore and approve with exactly one passkey prompt");
test.todo("B09: a rolled-back list is refused");
test.todo("B09: a removed browser's blob restores nothing");
test.todo("B09: lock mode publishes nothing");
