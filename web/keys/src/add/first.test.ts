// B08 (the onboarding-link spec, D12, R-ONB2-16): a first-ever machine
// signed in through /add, on node's runner, with a fake identity provider
// (the registry's sign-in, which gives the tab a session), a fake registry
// that answers only that session, and a fake new machine on it that opens
// its pairing for the browser once signed in. The machine's own side, with
// the real crypto (the browser listed, its approval key pinned with the
// pairing as witness, the server finishing it, skipping), is
// crates/gruntas/tests/first_run.rs's b08_ tests; the SPAKE2 pairing under
// the link's code, a browser's only, is crates/gruntas-core/tests/pairing.rs's
// (b08_a_first_browser_pairs_under_the_links_code_and_only_a_browser_does).

import { test } from "node:test";
import { readFileSync } from "node:fs";
import assert from "node:assert/strict";
import { readFragment } from "./add.ts";
import { begin, FirstMachine, firstCopy, KEPT, KEPT_MS, kept, machineSignInAddress, restoreNote, SESSION_HEADER, SESSION_HEADER_VALUE, signInAddress, waiting, type FirstDeps, type FirstPage, type FirstView, type Paired, type PairingPort } from "./first.ts";
import { unpaired } from "./seam.ts";

/** The registry's API origin, which takes /add's keyless and signed calls, and none of these. */
const API = "https://api.gruntas.localhost";
const DEV = { protocol: "http:", hostname: "keys.gruntas.localhost", port: "8443" };
const PROD = { protocol: "https:", hostname: "keys.gruntas.com", port: "" };
/** The app origin for DEV: the dashboard's, where the session's cookie is, so every session call goes there. */
const APP = "http://app.gruntas.localhost:8443";
const ROUTE = "7k2m9x4hq3n8d";
const CODE = "ab3dk7pq";
const KEY = "bjy552dv0q9pbbhj";
const HASH = `#${ROUTE}-${CODE}-${KEY}`;
const SIGN_IN = "K7QF-2M9X";
const USER = "0192f5a0-7e1c-7cc3-9d1a-5b6f00000001";
const MACHINE = "a1".repeat(16);
const T0 = Date.parse("2026-12-17T10:00:00Z");

/** A tab's session storage. */
function storage(): FirstDeps["storage"] & { items: Map<string, string> } {
  const items = new Map<string, string>();
  return { items, getItem: (k) => items.get(k) ?? null, setItem: (k, v) => void items.set(k, v), removeItem: (k) => void items.delete(k) };
}

const hex = (b: Uint8Array) => Array.from(b, (x) => x.toString(16).padStart(2, "0")).join("");

/**
 * The registry and its identity provider: a sign-in gives the browser a
 * session (a cookie, which a fetch sends only with `credentials: include`);
 * the request reads and claims only on it, once, and says whether the
 * person had a machine. Once the claim's sign-in is approved (`signedIn`),
 * the new machine opens the person's pairing and answers each of the
 * browser's steps, as `gruntas setup` does.
 */
function registry(o: { machines?: boolean; signIn?: string; machineOpens?: boolean; origin?: string } = {}) {
  // Only on the app origin: the session's cookie is the dashboard's, so nowhere else knows the person.
  const site = o.origin ?? APP;
  const pairing: Record<string, string | null> & { state: string } = { state: "open", joiner_message: null, initiator_message: null, joiner_confirmation: null, sealed_reply: null, joiner_ack: null };
  const r = {
    session: false,
    claimed: false,
    approver: null as boolean | null,
    signedIn: false,
    pairing,
    visited: [] as string[],
    calls: [] as { url: string; init: RequestInit }[],
    fetch: (async (url: string, init: RequestInit = {}) => {
      r.calls.push({ url, init });
      const reply = (status: number, body: unknown) => new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } });
      if (!r.session || init.credentials !== "include") return reply(401, { error: { code: "unauthorized" } });
      // A listed person's session alone is no browser device of theirs.
      if (o.machines && url.includes("/pairing_links/")) return reply(401, { error: { code: "signature_required" } });
      const link = { route: ROUTE, state: r.claimed ? "claimed" : "open", name: "studio-mac", os: "macOS", created_at: new Date(T0 - 30_000).toISOString(), expires_at: new Date(T0 + 570_000).toISOString() };
      if (url === `${site}/v1/pairing_links/${ROUTE}` && init.method === "GET") return reply(200, { pairing_link: { ...link, first_machine: !o.machines } });
      if (url === `${site}/v1/pairing_links/${ROUTE}/claim` && init.method === "POST") {
        if (r.claimed) return reply(409, { error: { code: "already_claimed" } });
        r.claimed = true;
        r.approver = (JSON.parse(String(init.body)) as { claim: { approver: boolean } }).claim.approver;
        return reply(200, { pairing_link: { ...link, state: "claimed", first_machine: true, user_id: USER, approver: r.approver, sign_in: o.signIn ?? SIGN_IN } });
      }
      const path = `${site}/v1/users/${USER}/pairing`;
      if (url === path && init.method === "GET") {
        if (!r.signedIn || o.machineOpens === false) return reply(404, { error: { code: "no_pairing" } });
        return reply(200, { id: "pai_1", initiator_device: { id: MACHINE, name: "studio-mac" }, ...pairing });
      }
      if (url.startsWith(`${path}/`) && init.method === "PUT") {
        const step = url.slice(path.length + 1);
        const sent = (JSON.parse(String(init.body)) as { pairing: Record<string, string> }).pairing;
        // The machine's side: each of the browser's steps answered in turn.
        if (step === "join" && pairing.joiner_message === null) Object.assign(pairing, sent, { initiator_message: "a0a1" });
        else if (step === "confirmation" && pairing.initiator_message) Object.assign(pairing, sent, { state: "confirmed", sealed_reply: "b0b1b2" });
        else if (step === "acknowledgement" && pairing.sealed_reply) Object.assign(pairing, sent, { state: "done" });
        else return reply(409, { error: { code: "pairing_out_of_turn" } });
        return reply(200, pairing);
      }
      return reply(404, { error: { code: "not_found" } });
    }) as typeof fetch,
  };
  return r;
}

/**
 * The worker's pairing port, faked: `enroll` keeps the passkey, and
 * `pairBegin` sends the hello; each message from the machine gets the
 * next step, and the reply makes it paired, as `worker/pairing.ts` does.
 */
function worker() {
  const w = {
    calls: [] as { op: string; fields: Record<string, unknown> }[],
    seedAtBegin: null as string | null,
    port: null as unknown as PairingPort,
  };
  const emit = (e: Record<string, unknown>) => queueMicrotask(() => w.port.onEvent(e));
  w.port = {
    onEvent: () => {},
    async call(op, fields = {}) {
      w.calls.push({ op, fields });
      if (op === "pairBegin") {
        w.seedAtBegin = hex(fields.approvalSeed as Uint8Array);
        emit({ kind: "event", event: "pairing", outgoing: { step: "hello", message: new Uint8Array([1, 2]) } });
      }
      if (op === "pairingMessage" && fields.step === "spake") emit({ kind: "event", event: "pairing", outgoing: { step: "confirmation", message: new Uint8Array([3]) } });
      if (op === "pairingMessage" && fields.step === "reply") {
        emit({ kind: "event", event: "pairing", outgoing: { step: "acknowledgement", message: new Uint8Array([4]) } });
        emit({ kind: "pairing", state: "paired", account: "person@example.test", approval: true, restore: "sealed" });
      }
      return null;
    },
  };
  return w;
}

interface Run {
  r: ReturnType<typeof registry>;
  w: ReturnType<typeof worker>;
  page: FirstPage & { storage: ReturnType<typeof storage>; views: FirstView[]; passkeys: string[]; kept: [string, string | null, string | undefined][] };
  flow: FirstMachine;
  clock: { t: number };
}

function run(o: Parameters<typeof registry>[0] & { cancelPasskey?: boolean; restoreSaid?: string | null; at?: typeof DEV } = {}): Run {
  const r = registry(o);
  const w = worker();
  const clock = { t: T0 };
  const views: FirstView[] = [];
  const passkeys: string[] = [];
  const keptPerson: [string, string | null, string | undefined][] = [];
  const page = {
    storage: storage(),
    location: o.at ?? DEV,
    fetch: r.fetch,
    go: (url: string) => void r.visited.push(url),
    now: () => clock.t,
    // Time moves on as the page waits: the machine signs in a little later.
    sleep: async (ms: number) => {
      clock.t += ms;
      await new Promise((res) => setImmediate(res));
    },
    show: (v: FirstView) => void views.push(v),
    me: { name: "Chrome on Linux", os: "Linux" },
    port: w.port,
    async approver(name: string) {
      if (o.cancelPasskey) throw new Error("NotAllowedError");
      passkeys.push(name);
      await w.port.call("enroll", { credentialId: new Uint8Array([9]) });
      return new Uint8Array(32).fill(0x5a);
    },
    async paired(userId: string, p: Paired) {
      keptPerson.push([userId, p.account, p.restore]);
      return o.restoreSaid ?? null;
    },
    views,
    passkeys,
    kept: keptPerson,
  };
  return { r, w, page, flow: new FirstMachine(page), clock };
}

/** Steps 1 and 2: the unpaired seam keeps the fragment and leaves; the provider signs in; back on /add. */
async function signedInAndBack(x: Run): Promise<void> {
  const said = await unpaired.firstMachine({ fragment: readFragment(HASH)!, first: x.page });
  assert.ok(said.length > 0 && !said.includes("—"), said);
  x.r.session = true;
  x.clock.t += 20_000;
  assert.ok(await x.flow.open());
}

test("B08: with a fake identity provider, a fresh account signs in through the link, and is shown the machine before anything is claimed", async () => {
  const x = run();
  const said = await unpaired.firstMachine({ fragment: readFragment(HASH)!, first: x.page });
  assert.ok(said.length > 0);
  assert.deepEqual(x.r.visited, ["http://app.gruntas.localhost:8443/sign_in/add"], "the dev stack's scheme and port kept");
  assert.equal(JSON.parse(x.page.storage.items.get(KEPT)!).link, HASH.slice(1), "the fragment is kept in session storage");
  assert.equal(x.r.calls.length, 0, "nothing is read before the sign-in");
  x.r.session = true;
  assert.ok(waiting(x.page));
  assert.ok(await x.flow.open());
  assert.deepEqual(x.page.views.at(-1), { kind: "consent", name: "studio-mac", os: "macOS", askedSeconds: 30 });
  const c = firstCopy(x.page.views.at(-1)!);
  assert.match(c.message, /Only continue if you just installed gruntas on it yourself/);
  assert.equal(c.action, "Continue with studio-mac");
  assert.ok(!x.r.claimed, "no claim before the armed click");
  x.flow.confirm();
  assert.equal(x.page.views.at(-1)!.kind, "passkey");
  assert.ok(!x.r.claimed, "nor before the passkey's choice");
});

test("B08: the browser that signed a first machine in is paired as its first, pinned approver", async () => {
  const x = run();
  await signedInAndBack(x);
  x.flow.confirm();
  const pairing = x.flow.usePasskey();
  // The claim says this browser will pair; the machine's sign-in is offered in a new tab.
  for (let i = 0; i < 100 && !x.page.views.some((v) => v.kind === "sign-in"); i++) await new Promise((res) => setImmediate(res));
  assert.equal(x.r.approver, true);
  const signIn = x.page.views.find((v) => v.kind === "sign-in");
  assert.deepEqual(signIn, { kind: "sign-in", name: "studio-mac", href: `http://app.gruntas.localhost:8443/cli/${SIGN_IN}`, pairing: true });
  assert.equal(x.page.storage.items.size, 0, "the kept fragment is forgotten at the claim");
  // The person approves the machine's sign-in there; the machine opens its pairing.
  x.r.signedIn = true;
  await pairing;
  assert.deepEqual(x.page.views.at(-1), { kind: "done", name: "studio-mac", approver: true, restore: null });
  assert.deepEqual(x.page.passkeys, ["Chrome on Linux"], "one passkey, made for this browser");
  // The worker paired under the link's own code, with the machine that opened the pairing, carrying the approval key's seed.
  const begun = x.w.calls.find((c) => c.op === "pairBegin")!;
  assert.deepEqual({ ...begun.fields, approvalSeed: undefined }, { name: "Chrome on Linux", os: "Linux", userId: USER, aDevice: MACHINE, code: CODE.toUpperCase(), approvalSeed: undefined });
  assert.equal(x.w.seedAtBegin, "5a".repeat(32));
  assert.ok((begun.fields.approvalSeed as Uint8Array).every((b) => b === 0), "the seed wiped once handed on");
  // A pairing relay only while it pairs: from just before the hello to the end.
  assert.deepEqual(x.w.calls.map((c) => c.op), ["enroll", "pairRelay", "pairBegin", "pairingMessage", "pairingMessage", "pairUnrelay"]);
  // Every step relayed, in turn, on the person's own pairing.
  assert.equal(x.r.pairing.state, "done");
  assert.deepEqual([x.r.pairing.joiner_message, x.r.pairing.joiner_confirmation, x.r.pairing.joiner_ack], ["0102", "03", "04"]);
  assert.deepEqual(x.page.kept, [[USER, "person@example.test", "sealed"]], "whose browser this is, kept for /add and /inbox, with the restore blob its pairing sealed (D11)");
  // The network rule: the session alone, its header on every call, and neither the code nor the key hash anywhere.
  for (const c of x.r.calls) {
    assert.equal(c.init.credentials, "include", c.url);
    assert.equal((c.init.headers as Record<string, string>)[SESSION_HEADER], SESSION_HEADER_VALUE, c.url);
    const all = `${c.url}\n${String(c.init.body ?? "")}`;
    for (const secret of [CODE, CODE.toUpperCase(), KEY]) assert.ok(!all.includes(secret), `${secret} in ${c.url}`);
  }
});

test("B08: the three session calls go to the app origin, where the session's cookie is, never the API's", async () => {
  for (const [at, app] of [[DEV, APP], [PROD, "https://app.gruntas.com"]] as const) {
    const x = run({ at, origin: app });
    await signedInAndBack(x);
    x.flow.confirm();
    x.r.signedIn = true;
    await x.flow.usePasskey();
    assert.equal(x.page.views.at(-1)!.kind, "done", app);
    const said = x.r.calls.map((c) => `${String(c.init.method)} ${c.url}`);
    // fetch_first, claim_first and first_browser_pairing (add_link_wire.json, session_header.on), each on the app origin.
    assert.equal(said[0], `GET ${app}/v1/pairing_links/${ROUTE}`, "fetch_first");
    assert.ok(said.includes(`POST ${app}/v1/pairing_links/${ROUTE}/claim`), "claim_first");
    for (const step of ["join", "confirmation", "acknowledgement"]) assert.ok(said.includes(`PUT ${app}/v1/users/${USER}/pairing/${step}`), `first_browser_pairing: ${step}`);
    assert.ok(said.includes(`GET ${app}/v1/users/${USER}/pairing`), "first_browser_pairing: its read");
    for (const c of x.r.calls) {
      assert.equal(new URL(c.url).origin, app, c.url);
      assert.ok(!c.url.startsWith(API) && !c.url.startsWith("https://api.gruntas.com"), c.url);
    }
  }
});

test("B08: skipping the passkey still completes", async () => {
  const x = run();
  await signedInAndBack(x);
  x.flow.confirm();
  await x.flow.skip();
  assert.equal(x.r.approver, false, "the machine is told not to wait for this browser");
  assert.deepEqual(x.page.views.at(-1), { kind: "sign-in", name: "studio-mac", href: `http://app.gruntas.localhost:8443/cli/${SIGN_IN}`, pairing: false });
  assert.match(firstCopy(x.page.views.at(-1)!).message, /go back to your terminal/);
  assert.deepEqual(x.page.passkeys, [], "no passkey made");
  assert.deepEqual(x.w.calls, [], "the worker is never asked");
  assert.ok(!x.r.calls.some((c) => c.url.includes("/users/")), "no pairing looked for");
  assert.equal(x.page.storage.items.size, 0);
  // A reload starts nothing again.
  assert.equal(await run().flow.open(), false);
});

test("B08: a passkey that didn't finish claims nothing, and skipping is still open", async () => {
  const x = run({ cancelPasskey: true });
  await signedInAndBack(x);
  x.flow.confirm();
  await x.flow.usePasskey();
  assert.equal(x.page.views.at(-1)!.kind, "passkey");
  assert.ok(!x.r.claimed);
  assert.ok(waiting(x.page), "the fragment is still kept");
});

test("B08: the machine never opening its pairing claims no sign-in happened, and says to start again", async () => {
  const x = run({ machineOpens: false });
  await signedInAndBack(x);
  x.flow.confirm();
  await x.flow.usePasskey();
  const last = x.page.views.at(-1)!;
  assert.equal(last.kind, "failed");
  const why = (last as { why: string }).why;
  assert.doesNotMatch(why, /sign-in still counts/);
  assert.match(why, /didn't finish signing in in time\. On it, run gruntas setup again\./);
  // Never a pairing relay: nothing to relay.
  assert.deepEqual(x.w.calls.map((c) => c.op), ["enroll"]);
});

test("B08: a pairing that fails after the machine opened it says the sign-in counts, and stops relaying", async () => {
  const x = run();
  await signedInAndBack(x);
  x.flow.confirm();
  x.r.signedIn = true;
  const refuse = x.w.port.call.bind(x.w.port);
  x.w.port.call = async (op, fields) => {
    if (op === "pairBegin") {
      x.w.calls.push({ op, fields: fields ?? {} });
      queueMicrotask(() => x.w.port.onEvent({ kind: "pairing", state: "failed", error: { message: "the code didn't match" } }));
      return null;
    }
    return refuse(op, fields);
  };
  await x.flow.usePasskey();
  const last = x.page.views.at(-1)!;
  assert.equal(last.kind, "failed");
  assert.match((last as { why: string }).why, /sign-in still counts/);
  assert.deepEqual(x.w.calls.map((c) => c.op), ["enroll", "pairRelay", "pairBegin", "pairUnrelay"]);
});

test("B08: the return address can't be changed", async () => {
  // One address, whatever the link or the page's own address: no return, no fragment, no route.
  assert.equal(signInAddress(PROD), "https://app.gruntas.com/sign_in/add");
  assert.equal(signInAddress(DEV), "http://app.gruntas.localhost:8443/sign_in/add");
  assert.equal(signInAddress({ ...DEV, protocol: "https:", port: "" }), "https://app.gruntas.localhost/sign_in/add");
  const u = new URL(signInAddress(PROD));
  assert.equal(u.search + u.hash, "");
  for (const hash of [HASH, "#0000000000000-22222222-zzzzzzzzzzzzzzzz"]) {
    const x = run();
    begin(readFragment(hash)!, x.page);
    assert.deepEqual(x.r.visited, ["http://app.gruntas.localhost:8443/sign_in/add"], hash);
  }
  // Served anywhere else, or production off https or on a port, it names no registry at all.
  for (const at of [{ ...PROD, hostname: "evil.example" }, { ...PROD, protocol: "http:" }, { ...PROD, port: "8443" }, { ...DEV, protocol: "javascript:" }]) {
    assert.throws(() => signInAddress(at), JSON.stringify(at));
    assert.throws(() => machineSignInAddress(at, SIGN_IN));
  }
  // A registry's sign-in code that is anything but a code is never offered.
  for (const hostile of ["https://evil.example/x", "../../evil", "a?return=https://evil.example", "x".repeat(33), ""]) {
    const x = run({ signIn: hostile });
    await signedInAndBack(x);
    x.flow.confirm();
    await x.flow.skip();
    assert.equal(x.page.views.at(-1)!.kind, "failed", hostile);
    assert.ok(!x.page.views.some((v) => v.kind === "sign-in"), `${hostile}: no sign-in offered`);
  }
});

test("B08: a person with machines already is told so before anything is claimed, and the link stays unspent", async () => {
  const x = run({ machines: true });
  await signedInAndBack(x);
  const last = x.page.views.at(-1)!;
  assert.equal(last.kind, "failed");
  assert.match((last as { why: string }).why, /machines already/);
  assert.ok(!x.r.calls.some((c) => c.url.endsWith("/claim")), "never claimed");
  assert.equal(x.page.storage.items.size, 0, "forgotten");
});

test("B08: not signed in on return, the page says so in one line, claims nothing and leaves for nothing", async () => {
  const x = run();
  begin(readFragment(HASH)!, x.page);
  assert.ok(await x.flow.open());
  const last = x.page.views.at(-1) as { kind: string; why: string };
  assert.equal(last.kind, "failed");
  assert.ok(!last.why.includes("\n"));
  assert.equal(x.r.visited.length, 1);
  assert.ok(!x.r.claimed);
});

test("B08: the kept fragment lives ten minutes, and is forgotten at every end", async () => {
  // Past its ten minutes: nothing, and gone.
  const x = run();
  begin(readFragment(HASH)!, x.page);
  x.clock.t += KEPT_MS;
  assert.equal(kept(x.page), null);
  assert.equal(x.page.storage.items.size, 0);
  assert.equal(await x.flow.open(), false);
  // Not ours, or not a link: forgotten, and nothing read.
  for (const raw of ["https://evil.example", JSON.stringify({ link: "https://evil.example", at: T0 }), JSON.stringify({ link: HASH.slice(1) }), JSON.stringify({ link: HASH.slice(1), at: T0 + 60_000 })]) {
    const y = run();
    y.page.storage.setItem(KEPT, raw);
    y.r.session = true;
    assert.equal(await y.flow.open(), false, raw);
    assert.equal(y.page.storage.items.size, 0, raw);
    assert.equal(y.r.calls.length, 0);
  }
  // Cancelled at the consent: forgotten, nothing claimed.
  const z = run();
  await signedInAndBack(z);
  z.flow.cancel();
  assert.equal(z.page.views.at(-1)!.kind, "cancelled");
  assert.equal(z.page.storage.items.size, 0);
  assert.ok(!z.r.claimed);
});

test("B08: the page's session header is the wire's, and the wire states it for every session call the page makes", () => {
  const wire = JSON.parse(readFileSync(new URL("../../../../crates/gruntas-core/tests/fixtures/add_link_wire.json", import.meta.url), "utf8"));
  const h = wire.session_header as { name: string; value: string; on: string[] };
  assert.deepEqual([h.name, h.value], [SESSION_HEADER, SESSION_HEADER_VALUE]);
  // The read, the claim and the pairing's steps: every call the page makes on the session.
  assert.deepEqual(h.on, ["fetch_first", "claim_first", "first_browser_pairing"]);
  for (const e of h.on) {
    const endpoint = wire.endpoints[e];
    assert.ok(endpoint, e);
    assert.equal(endpoint.request.headers?.[SESSION_HEADER], SESSION_HEADER_VALUE, e);
    assert.match(endpoint.rule, /session_header/, `${e} states the rule`);
  }
  assert.ok(!JSON.stringify(wire).includes(`${SESSION_HEADER}: claim`), "no other value named");
  // And the page's calls are exactly those: a run's every path is one of them.
  return (async () => {
    const x = run();
    await signedInAndBack(x);
    x.flow.confirm();
    x.r.signedIn = true;
    await x.flow.usePasskey();
    for (const c of x.r.calls) assert.match(new URL(c.url).pathname, /^\/v1\/(pairing_links\/[^/]+(\/claim)?|users\/[^/]+\/pairing(\/(join|confirmation|acknowledgement))?)$/, c.url);
  })();
});

test("B08 with B09: a first machine's browser keeps its restore blob as /pair does, and Done says when it wasn't kept", async () => {
  assert.equal(restoreNote("sealed", "kept"), null);
  assert.match(restoreNote("sealed", "failed")!, /wasn't saved yet: it is saved when you next add a machine/);
  assert.match(restoreNote("lockMode", "none")!, /^Lock mode is on/);
  assert.match(restoreNote("tooLarge", "none")!, /over the size the server holds/);
  assert.equal(restoreNote("noApprovalKey", "none"), null);
  const said = restoreNote("sealed", "failed");
  const x = run({ restoreSaid: said });
  await signedInAndBack(x);
  x.flow.confirm();
  const pairing = x.flow.usePasskey();
  for (let i = 0; i < 100 && !x.page.views.some((v) => v.kind === "sign-in"); i++) await new Promise((res) => setImmediate(res));
  x.r.signedIn = true;
  await pairing;
  const done = x.page.views.at(-1)!;
  assert.deepEqual(done, { kind: "done", name: "studio-mac", approver: true, restore: said });
  assert.equal(firstCopy(done).message, `Done. studio-mac is signed in, and this browser approves your new machines. ${said}`);
});
