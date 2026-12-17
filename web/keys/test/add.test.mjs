// Adding a machine by link (Onboarding 2 spec, list B): the key origin's
// slices, landed pending by B01. Each ticket turns its own into a test.
import { test } from "node:test";

// B06: the /add page.
test.todo("B06: with a fake passkey, /add shows the request, signs and seals the act, and shows Done");
test.todo("B06: the fragment never appears in a request, and is cleared from history afterwards");
test.todo("B06: the Add button is inert for 800 ms");
test.todo("B06: the CSP test passes for /add");
test.todo("B06: the act and the code leave the page only inside the order's seal (network capture)");
test.todo("B06: the page refuses when the request's keys do not match the link's key hash prefix");
test.todo("B06: the page never signs an expiry more than 10 minutes ahead");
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
