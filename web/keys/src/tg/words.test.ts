import { test } from "node:test";
import assert from "node:assert/strict";
import { ago, budgets, budgetWord, clockWord, codeOf, grouped, labelLine, levelWord, lowerLevels, planTitle, projectName, RING_ROWS, rowOn, schemeOf, sessionFromScan, stepWords } from "./words.ts";

const names = (id: string) => (id === "aa" ? "studio" : id);

test("levels read as words, and a phone offers only the level it has and narrower ones", () => {
  assert.deepEqual(["off", "answer", "steer", "full"].map((l) => levelWord(l as never)), ["Off", "Answer only", "Answer and steer", "Everything"]);
  assert.deepEqual(lowerLevels("steer"), ["off", "answer", "steer"]);
  assert.deepEqual(lowerLevels("off"), ["off"]);
});

test("every ring class has its row, once", () => {
  const classes = RING_ROWS.flatMap((r) => r.classes).sort();
  assert.deepEqual(classes, ["brief", "decision", "holder_gone", "list_failed", "list_finished", "machine_name", "permission", "plan_failed", "rule_answer", "stalled", "wrap"]);
  assert.equal(rowOn({ list_failed: false, plan_failed: true, holder_gone: false }, RING_ROWS[3]!), true);
  assert.equal(rowOn({ brief: false, wrap: false }, RING_ROWS[6]!), false);
});

test("the sound limit's choices keep a budget set elsewhere", () => {
  assert.deepEqual(budgets(6), [2, 4, 6, 10, 20, 30, null]);
  assert.deepEqual(budgets(5), [2, 4, 5, 6, 10, 20, 30, null]);
  assert.equal(budgetWord(6), "6 an hour");
  assert.equal(budgetWord(null), "No limit");
  // Quiet hours read as the locale says a time.
  assert.equal(clockWord("22:00", "en-GB"), "22:00");
  assert.equal(clockWord("08:00", "en-US"), "08:00 AM");
});

test("labels, steps and plans in the design's words", () => {
  assert.equal(projectName("github.com/acme/storefront"), "storefront");
  assert.equal(labelLine("studio", "github.com/acme/storefront"), "studio · storefront");
  assert.equal(labelLine("studio", null), "studio");
  const step = { type: "message" as const, machine: "aa", session: "0f0f0f0f-0f0f", text: "Rerun the tests" };
  assert.deepEqual(stepWords(step, names), { text: "Rerun the tests", where: "studio · session 0f0f0f0f" });
  assert.equal(planTitle([step], names), "Rerun the tests");
  assert.equal(planTitle([step, step, step], names), "A plan of 3 steps");
  const now = Date.parse("2026-12-06T12:00:00Z");
  assert.equal(ago("2026-12-06T11:56:00Z", now), "4 min ago");
  assert.equal(ago("2026-12-06T12:00:00Z", now), "just now");
  assert.equal(grouped("7f3a91c2"), "7F3A 91C2");
});

test("a pairing code as the boxes hold it, and the session a scanned QR names", () => {
  assert.equal(codeOf("k7qm-4abx"), "K7QM4ABX");
  assert.equal(codeOf("K7QM 4ABX 99"), "K7QM4ABX", "eight at most");
  assert.equal(codeOf("I0O1"), "", "outside the alphabet");
  const s = "0123456789abcdef0123456789abcdef";
  assert.equal(sessionFromScan(`https://t.me/gruntas_bot?startapp=${s}`), s);
  for (const bad of [`http://t.me/gruntas_bot?startapp=${s}`, `https://evil.example/?startapp=${s}`, "https://t.me/gruntas_bot?startapp=xyz", "not a url", 7]) assert.equal(sessionFromScan(bad), null, String(bad));
});

test("Telegram's theme says light or dark", () => {
  assert.equal(schemeOf({ bg_color: "#ffffff" }), "light");
  assert.equal(schemeOf({ bg_color: "#17212b" }), "dark");
  assert.equal(schemeOf({}), null);
  assert.equal(schemeOf(null), null);
});
