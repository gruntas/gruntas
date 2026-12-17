// Adding a machine by link (Onboarding 2 spec, list B): the key origin's
// slices, landed pending by B01. Each ticket turns its own into a test.
import { test } from "node:test";

// B06: the /add page. Its tests run on node's runner, in make check:
// src/add/add.test.ts (the page and the worker's gate: the request shown,
// signed, sealed and Done with a fake passkey; the fragment in no request
// and cleared after; the 800 ms arming; the act and code only inside the
// seal; no expiry past 10 minutes; the unpaired seam), src/headers.test.ts
// (/add's CSP is /inbox's), and the module's own in crates/gruntas-wasm.
// One stays pending, with the person: the registry's request carries no keys
// (add_link_wire.json, `fetch`), so the page has none to hold to the link's
// key hash; the page signs the link's key hash unchanged into the act, and
// the adding machine's pairing refuses a mismatch (PairA::with_code, B03).
test.todo("B06: the page refuses when the request's keys do not match the link's key hash prefix");
// The approval key pinned only inside its pairing (D9) is tested where it is
// built: the core's pairing carries the key's fingerprint under B's MAC
// (crates/gruntas-core/tests/pairing.rs, b06_a_browsers_pairing_carries_its_approval_key),
// a key published later is never pinned by it
// (tests/add_machine.rs, b06_a_key_published_after_the_pairing_is_not_pinned),
// the module carries it from the seed (crates/gruntas-wasm, b06_…), the worker
// hands it on and wipes it (src/worker/pairing.test.ts), and `devices add`
// signs and keeps the pin (crates/gruntas/tests/sync_pairing.rs, b06_…).

// B07: the Mini App's scan route.
test.todo("B07: with the fake Telegram bridge, a scanned link shows the request, and Face ID signs and seals");
test.todo("B07: a scan of anything else is refused, with one line");

// B08: a first-ever machine.
test.todo("B08: with a fake identity provider, a fresh account signs in through the link, B registers, and the browser is a pinned approver");
test.todo("B08: the return address can't be changed");
test.todo("B08: skipping the passkey still completes");

// B09: restore from a synced passkey. Its tests run on node's runner, in
// make check: src/add/add.test.ts (restore and approve with exactly one
// passkey prompt; a rolled-back list is refused; a removed browser's blob
// restores nothing; a forged, swapped or withheld blob restores nothing),
// src/pair/pair.test.ts (lock mode publishes nothing: the worker signs no
// PUT and the page sends none), src/headers.test.ts (/pair's one request);
// the rules themselves in the module, natively and in WebAssembly
// (crates/gruntas-wasm/tests/common/mod.rs, b09_…: the blob held to the
// list's head, a removed browser, lock mode, a swapped or forged blob), and
// the core's seal (crates/gruntas/tests/add_by_link.rs, b11_hostile_a_…_blob).
