// The inbox's model (the Telegram spec, D7, D9), on node's runner: what
// Needs you holds and in what order, what a refusal says, and a ring's
// launch read only as it must be shaped. The page in a browser is
// test/e2e.test.mjs's.

import { test } from "node:test";
import assert from "node:assert/strict";
import type { HostAnswer } from "gruntas-wasm";
import { asked, listsOf, needsYou, outcome, ringOf, sessionsOf, type Opened } from "./model.ts";

const machine = { id: "a".repeat(32), name: "studio" };
const decision = (id: string, extra: Record<string, unknown> = {}) => ({ id, key: id, project: "github.com/acme/app", list: "l", question: `Q ${id}`, options: [{ id: "a", label: "One" }, { id: "b", label: "Two" }], openedBy: "0F0F0F0F-0f0f-4f0f-8f0f-0f0f0f0f0f0f", openedAt: "2026-12-03T10:00:00Z", state: "open", ...extra });

test("Needs you: open decisions, permission prompts, rule answers to override, failed lists, stalled sessions, in that order", () => {
  const answer = {
    type: "lists",
    at: "x",
    lists: [{ project: "p", key: "k", title: "T", state: "failed", holder: { session: "S1" } }, { project: "p", key: "w", title: "W", state: "working", holder: { session: "S2" } }],
    decisions: [
      decision("ruled", { state: "answered", answer: { choice: { option: "a" }, by: { role: "assistant" } } }),
      decision("person", { state: "answered", answer: { choice: { option: "a" }, by: { kind: "person" } } }),
      decision("perm", { kind: "permission", permission: { tool: "Bash", input: { command: "ls" } } }),
      decision("open", { recommendation: { option: "b", why: "because" } }),
      decision("ruled-perm", { state: "answered", permission: { tool: "Bash", denyOnly: true }, answer: { choice: { option: "b" }, by: { role: "assistant" } } }),
      { id: 7, question: "not a decision" },
    ],
  } as unknown as HostAnswer;
  const { decisions, lists } = listsOf(answer);
  assert.equal(decisions.length, 5, "one that does not read is left out");
  const board = { device: machine.id, publishedAt: "", sessions: ["S3"], tasks: [{ id: "S4", status: { state: "TASK_STATE_INPUT_REQUIRED", timestamp: "", message: { messageId: "m", parts: [{ text: "Which?‮" }] } }, metadata: {} }] } as never;
  const opened: Opened = { machine, sessions: sessionsOf(board), decisions, lists, problem: null };
  const rec = { machine: machine.id, decision: "open", option: "a", why: "Gruntas's" };
  const cards = needsYou([opened], [rec, { ...rec, decision: "open", option: "z" }]);
  assert.deepEqual(cards.map((c) => c.kind), ["decision", "permission", "override", "failed", "stalled"]);
  const first = cards[0]!;
  assert.ok(first.kind === "decision" && first.recommendation?.option === "a" && first.decision.suggests?.why === "because");
  const stalled = cards[4]!;
  assert.ok(stalled.kind === "stalled" && stalled.session.id === "s4" && stalled.session.summary === "Which?", "a bidi override is taken out of an agent's words");
  // A permission prompt keeps its tool and input exactly as the machine holds them: an Allow is approved over their hash.
  const perm = decisions.find((d) => d.id === "perm")!;
  assert.deepEqual(perm.permission, { tool: "Bash", input: { command: "ls" }, denyOnly: false });
  assert.equal(perm.openedBy, "0F0F0F0F-0f0f-4f0f-8f0f-0f0f0f0f0f0f");
  assert.deepEqual(decisions.find((d) => d.id === "ruled-perm")!.permission, { tool: "Bash", input: null, denyOnly: true });
  assert.equal(asked(perm, Date.parse("2026-12-03T10:05:00Z")), "Asked 5 min ago by 0F0F0F0F");
});

test("markup in an agent's words is kept as the characters it is, for textContent to draw", () => {
  const { decisions } = listsOf({ type: "lists", decisions: [decision("x", { question: '<img src=x onerror="alert(1)">Pick' })] } as unknown as HostAnswer);
  assert.equal(decisions[0]!.question, '<img src=x onerror="alert(1)">Pick');
});

test("an act's outcome: answered, delivered, or the refusal in the machine's words", () => {
  assert.deepEqual(outcome({ type: "decided" } as HostAnswer, "Two"), { ok: true, line: "Answered: Two. The run carries on." });
  assert.deepEqual(outcome({ type: "delivered", session: "s" }, "Sent."), { ok: true, line: "Sent." });
  const line = "studio doesn't take this from a phone. On studio, run gruntas remote full.";
  assert.deepEqual(outcome({ type: "refused", code: "remote_too_low", message: line }, ""), { ok: false, line });
  assert.equal(outcome({ type: "pong" }, "").ok, false);
});

test("a ring's launch is read only as it is shaped: a fingerprint and a nonce, each 32 lowercase hex digits", () => {
  const m = "0123456789abcdef0123456789abcdef";
  const r = "fedcba9876543210fedcba9876543210";
  assert.deepEqual(ringOf(`?m=${m}&r=${r}`), { machine: m, nonce: r });
  assert.equal(ringOf(`?m=${m}`), null);
  assert.equal(ringOf(`?m=${m.toUpperCase()}&r=${r}`), null);
  assert.equal(ringOf(`?m=${m}&r=${r}x`), null);
  assert.equal(ringOf(""), null);
});

test("the inbox and the Mini App never set HTML: agent-written text is drawn with textContent only (D5)", async () => {
  const { readFile } = await import("node:fs/promises");
  for (const f of ["./inbox.ts", "./model.ts", "./gate.ts", "../tg/main.ts"]) {
    const src = await readFile(new URL(f, import.meta.url), "utf8");
    assert.doesNotMatch(src, /innerHTML|outerHTML|insertAdjacentHTML|document\.write|createContextualFragment|DOMParser|setHTML/, f);
  }
});
