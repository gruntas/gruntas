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
// src/add/first.test.ts, with a fake identity provider, a fake registry on
// the person's session and a fake new machine on it: a fresh account signs
// in through the link, is shown the machine (name, OS, how long ago, the
// warning) and claims nothing before an armed click; "the browser that
// signed a first machine in is paired as its first, pinned approver" (its
// passkey made, the pairing relayed on the session under the link's own
// code, the approval key's seed handed to the worker and wiped); "skipping
// the passkey still completes" (the claim tells the machine not to wait, and
// no passkey or pairing follows); the return address can't be changed; a
// person with machines is told before any claim; the kept fragment lives ten
// minutes and is forgotten at every end. The machine's side, with the real
// crypto, is crates/gruntas/tests/first_run.rs's:
// b08_a_first_ever_machine_signs_in_through_the_add_link_and_pairs_its_browser
// (registered, the browser listed, its approval key pinned with the pairing
// as witness), b08_skipping_the_passkey_still_completes,
// b08_the_server_finishes_a_first_machines_sign_in_and_pairs_its_browser and
// b08_a_cancelled_first_sign_in_says_so; the pairing under the link's code,
// a browser's only, is crates/gruntas-core/tests/pairing.rs's
// b08_a_first_browser_pairs_under_the_links_code_and_only_a_browser_does.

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
