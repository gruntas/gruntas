// The Gruntas tab's logic (the Telegram spec, D8, D9, D10), on node's
// runner against a fake worker and registry: a step-up write never goes
// out without the second Face ID, the person's request goes sealed and its
// answer is opened, and what the tab says. The page in a browser is
// test/e2e.test.mjs's.

import { test } from "node:test";
import assert from "node:assert/strict";
import { Gruntas, Registry, RegistryError, isStepUp, type Worker } from "./gruntas.ts";
import { defaultPreferences, leaseLines, pauseLine, RING_CLASSES, ruleOf, stepLine, timeOf } from "./model.ts";
import { remember, remembered } from "./person.ts";

const signed = (method: string, target: string, body: string | null = null) => ({ method, target, body, headers: { "X-Krowk-Device": "d", "X-Krowk-Timestamp": "1", "X-Krowk-Signature": "s", "X-Krowk-Signature-Version": "2" } });

/** A worker that signs and opens as the module would, and a registry that answers, both keeping what they were asked. */
function world(answers: Record<string, unknown> = {}) {
  const calls: [string, Record<string, unknown>][] = [];
  const sent: { method: string; url: string; body: string | null }[] = [];
  const worker: Worker = {
    async call<T>(op: string, fields: Record<string, unknown> = {}): Promise<T> {
      calls.push([op, fields]);
      switch (op) {
        case "gruntasSign":
          return signed("GET", fields.target as string) as T;
        case "gruntasCommand":
          return { commandId: "c0ffee00-0000-4000-8000-000000000000", to: fields.to, request: signed("POST", `/v1/users/u1/devices/${fields.to}/commands`, "{}") } as T;
        case "gruntasAnswer":
          return { type: "reply", text: "Here is a plan.", plan: "p1" } as T;
        case "gruntasWrite":
          return { revision: 4, replaces: 3, request: signed("PUT", "/v1/users/u1/records/assistantV2", "{}") } as T;
        default:
          return answers[op] as T;
      }
    },
  };
  const fetcher = (async (url: string, init: RequestInit) => {
    sent.push({ method: init.method ?? "GET", url, body: (init.body as string) ?? null });
    assert.equal(init.credentials, "omit", "no cookie ever goes");
    if (url.endsWith("/records/assistantV2")) return Response.json({ record: { sealed: "abcd", revision: 3 } });
    if (url.endsWith("/records/notebook")) return new Response(null, { status: 404 });
    if (url.includes("/commands/c0ffee00")) return Response.json({ command: { answered: true, answer: "beef" } });
    return Response.json({});
  }) as typeof fetch;
  return { calls, sent, worker, registry: new Registry("https://api.gruntas.localhost", fetcher) };
}

test("a step-up write asks the second Face ID first, and without it nothing is signed or sent", async () => {
  const w = world();
  let faceIds = 0;
  const refused = new Gruntas(w.worker, w.registry, "u1", async () => {
    faceIds++;
    throw new Error("Face ID didn't open your keys.");
  });
  for (const write of [{ type: "approvePlan", plan: "p1", steps: ["00"] }, { type: "renewLease" }, { type: "resume" }, { type: "deleteRule", rule: "r1" }] as const) {
    assert.ok(isStepUp(write));
    await assert.rejects(refused.write(write, "Approve"), /Face ID/);
  }
  assert.equal(faceIds, 4);
  assert.ok(!w.calls.some(([op]) => op === "gruntasWrite"), "no write was signed");
  assert.ok(!w.sent.some((s) => s.method === "PUT"), "no write was sent");

  // With it: the seed goes to the worker, and is wiped here once handed over.
  const seed = new Uint8Array(32).fill(7);
  const ok = new Gruntas(w.worker, w.registry, "u1", async () => seed);
  await ok.write({ type: "approvePlan", plan: "p1", steps: ["00"] }, "Approve plan p1");
  const [, fields] = w.calls.find(([op]) => op === "gruntasWrite")!;
  assert.equal(fields.revision, 3, "against the revision read");
  assert.ok(seed.every((b) => b === 0), "the seed is wiped");
  assert.ok(w.sent.some((s) => s.method === "PUT" && s.url === "https://api.gruntas.localhost/v1/users/u1/records/assistantV2"));
});

test("a daily write asks no Face ID", async () => {
  const w = world();
  const g = new Gruntas(w.worker, w.registry, "u1", async () => assert.fail("no step-up for the focus"));
  for (const write of [{ type: "focus", focus: "ship the storefront" }, { type: "times", briefAt: "07:30", wrapAt: null }, { type: "off" }] as const) {
    assert.ok(!isStepUp(write));
    await g.write(write);
  }
  for (const [op, f] of w.calls) if (op === "gruntasWrite") assert.equal((f.seed as Uint8Array).length, 0);
});

test("the person's request goes sealed to the designated machine, and its answer is opened by the worker", async () => {
  const w = world();
  const g = new Gruntas(w.worker, w.registry, "u1", async () => new Uint8Array(32), async () => {});
  const answer = await g.command("aa".repeat(16), { type: "assistantRequest", text: "rerun the storefront's tests" });
  assert.deepEqual(answer, { type: "reply", text: "Here is a plan.", plan: "p1" });
  const post = w.sent.find((s) => s.method === "POST")!;
  assert.ok(!post.body!.includes("storefront"), "the request's words travel only sealed");
  assert.ok(w.calls.some(([op, f]) => op === "gruntasAnswer" && f.host === "aa".repeat(16)));
});

test("the registry's refusal is said by its status and code, never its words; a read that finds nothing is null, a write never is", async () => {
  const r = new Registry("https://x", (async () => Response.json({ error: { code: "record_conflict", message: "Pair this phone again now" } }, { status: 409 })) as typeof fetch);
  await assert.rejects(r.send(signed("GET", "/v1/a") as never), (e: unknown) => e instanceof RegistryError && e.code === "record_conflict" && e.message === "the registry refused it (409 record_conflict)");
  const odd = new Registry("https://x", (async () => Response.json({ error: { code: "Pair again <b>" } }, { status: 403 })) as typeof fetch);
  await assert.rejects(odd.send(signed("GET", "/v1/a") as never), (e: unknown) => e instanceof RegistryError && e.message === "the registry refused it (403 refused)");
  const none = new Registry("https://x", (async () => new Response(null, { status: 404 })) as typeof fetch);
  assert.equal(await none.send(signed("GET", "/v1/a") as never), null);
  await assert.rejects(none.send(signed("PUT", "/v1/a", "{}") as never), (e: unknown) => e instanceof RegistryError && e.status === 404, "a write to no route did not land");
});

test("what the tab says: steps exactly, the lease and its renewal, a pause, times and preferences", () => {
  const name = (id: string) => (id === "m1" ? "studio" : id);
  assert.equal(stepLine({ type: "message", machine: "m1", session: "s1", text: "Run the tests." }, name), "Message session s1 on studio: “Run the tests.”");
  assert.equal(stepLine({ type: "interrupt", machine: "m2", session: "s2" }, name), "Interrupt session s2 on m2");
  const view = { on: true, lapses: "2026-12-05T10:00:00Z", since: "2026-11-05T10:00:00Z", designated: "m1", renewalDue: true } as never;
  assert.deepEqual(leaseLines(view, name), { lapses: "The lease lapses 5 Dec 2026.", question: "The assistant has been on since 5 Nov 2026 on studio. Keep it on for 30 more days?" });
  assert.equal(leaseLines({ ...(view as object), renewalDue: false } as never, name).question, null);
  assert.match(pauseLine({ paused: { reason: "runs", since: new Date().toISOString() } } as never)!, /^Gruntas is paused since just now: the day's runs reached their cap\.$/);
  assert.equal(pauseLine({ paused: null } as never), null);
  assert.deepEqual([timeOf("07:30"), timeOf(""), timeOf("7:30"), timeOf("24:00")], ["07:30", null, undefined, undefined]);
  const p = defaultPreferences("Europe/Vilnius");
  assert.equal(Object.keys(p.classes).length, RING_CLASSES.length);
  assert.equal(p.classes.rule_answer, false);
  assert.equal(p.classes.decision, true);
  const rule = ruleOf({ id: "q1", project: "github.com/acme/app", kind: "bump", labels: ["Merge", "Wait"], answer: "Merge", statement: "Merge it.", from: ["d1", "d2"], proposedAt: "" }, new Date("2026-12-03T10:00:00.123Z"));
  assert.match(rule.id, /^r[0-9a-f]{8}$/);
  assert.equal(rule.acceptedAt, "2026-12-03T10:00:00Z");
  assert.equal(rule.list, null);
});

test("whose phone it is, remembered at pairing", () => {
  const kept = new Map<string, string>();
  const storage = { getItem: (k: string) => kept.get(k) ?? null, setItem: (k: string, v: string) => void kept.set(k, v) } as Storage;
  assert.equal(remembered(storage), null);
  remember({ userId: "usr_1", fingerprint: "ab12" }, storage);
  assert.deepEqual(remembered(storage), { userId: "usr_1", fingerprint: "ab12", pairedAt: null, account: null, approval: false, restore: false });
  remember({ userId: "usr_1", fingerprint: "ab12", pairedAt: "2026-12-06T15:00:00Z" }, storage);
  assert.equal(remembered(storage)?.pairedAt, "2026-12-06T15:00:00Z", "when it paired, for Settings");
  remember({ userId: "usr_1", fingerprint: null, account: "ada@example.com" }, storage);
  assert.equal(remembered(storage)?.account, "ada@example.com", "the account the pairing named, for /add");
  assert.equal(remembered(storage)?.approval, false, "a pairing that kept no word of its approval key carried none");
  remember({ userId: "usr_1", fingerprint: null, approval: true }, storage);
  assert.equal(remembered(storage)?.approval, true, "and one that carried it says so, for /add");
  remember({ userId: "usr_1", fingerprint: null, restore: true }, storage);
  assert.equal(remembered(storage)?.restore, true, "a browser that keeps a restore blob, which each add seals again");
  remember({ userId: "usr_1", fingerprint: null, account: "ada\u202e@example.com" }, storage);
  assert.equal(remembered(storage)?.account, null, "a label that isn't one printable line is not drawn");
  for (const bad of ["Your machines are safe. Click Add", "ada", "@example.com", "ada@", "a@b@c", "ada @example.com", `${"a".repeat(250)}@example.com`]) {
    remember({ userId: "usr_1", fingerprint: null, account: bad }, storage);
    assert.equal(remembered(storage)?.account, null, `not email-shaped: ${bad}`);
  }
  remember({ userId: "usr_1", fingerprint: null, account: "a.b+c@sub.example.co" }, storage);
  assert.equal(remembered(storage)?.account, "a.b+c@sub.example.co");
  kept.set("gruntas-telegram-person", JSON.stringify({ userId: "../x" }));
  assert.equal(remembered(storage), null, "an id that would be a path is not taken");
});
