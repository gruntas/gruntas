// Adding a machine by link (Onboarding 2 spec, list B): the key origin's
// slices, landed pending by B01. Each ticket turns its own into a test.
import { test } from "node:test";

// B06: the /add page. Its tests run on node's runner, in make check:
// src/add/add.test.ts (the page and the worker's gate: the request shown,
// signed, sealed and Done with a fake passkey; the fragment in no request
// and cleared after; the 800 ms arming; the act and code only inside the
// seal; no expiry past 10 minutes; the unpaired seam), src/headers.test.ts
// (/add's CSP is /inbox's), and the module's own in crates/gruntas-wasm.
// The criterion as amended (the person's call, option a): the page signs the
// link's key hash unchanged into the act, and the adding machine refuses a
// mismatch. The page's half is src/add/add.test.ts ("the signed act's key
// hash is the fragment's, unchanged, for any key"); the machine's is B03's
// hostile case, PairA::with_code
// (crates/gruntas-core/tests/add_machine.rs,
// b01_pair_a_with_code_aborts_on_a_key_name_or_os_mismatch).
// The approval key pinned only inside its pairing (D9) is tested where it is
// built: the core's pairing carries the key's fingerprint under B's MAC
// (crates/gruntas-core/tests/pairing.rs, b06_a_browsers_pairing_carries_its_approval_key),
// a key published later is never pinned by it
// (tests/add_machine.rs, b06_a_key_published_after_the_pairing_is_not_pinned),
// the module carries it from the seed (crates/gruntas-wasm, b06_…), the worker
// hands it on and wipes it (src/worker/pairing.test.ts), and `devices add`
// signs and keeps the pin (crates/gruntas/tests/sync_pairing.rs, b06_…).

// B07: the Mini App's scan route. Its tests drive the Mini App with the fake
// Telegram bridge, in make keys-e2e: test/e2e.test.mjs, "B07: with the fake
// Telegram bridge, a scanned link shows the request, and Face ID signs and
// seals" and "B07: a scan of anything else is refused, with one line"; and
// on node's runner, src/add/add.test.ts (only an add link exactly as the new
// machine prints it opens the approval).

// B08: a first-ever machine. Its tests run on node's runner, in make check:
// src/add/first.test.ts (with a fake identity provider, a fresh account
// signs in through the link and the page sends it to the new machine's own
// sign-in; the return address can't be changed), and B registering as the
// first machine of the account that claimed the link is
// crates/gruntas/tests/first_run.rs's
// (b08_a_first_ever_machine_signs_in_through_the_add_link). Pairing that
// browser as the first, pinned approver, and the passkey it offers, are not
// built: the worker's pairing relays only through the dashboard's key
// frames, which /add has none of (D8), and the wire has no step for it.
test.todo("B08: the browser that signed a first machine in is paired as its first, pinned approver");
test.todo("B08: skipping the passkey still completes");

// B09: restore from a synced passkey.
test.todo("B09: restore and approve with exactly one passkey prompt");
test.todo("B09: a rolled-back list is refused");
test.todo("B09: a removed browser's blob restores nothing");
test.todo("B09: lock mode publishes nothing");
