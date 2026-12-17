// B08 (the onboarding-link spec, D12, R-ONB2-16): a first-ever machine
// signed in through /add, on node's runner, with a fake identity provider
// (the registry's sign-in, which gives the tab a session) and a fake
// registry that answers only that session. That the new machine then
// collects its sign-in and registers as the first machine of the account
// that claimed it is crates/gruntas/tests/first_run.rs's
// (b08_a_first_ever_machine_signs_in_through_the_add_link).

import { test } from "node:test";
import assert from "node:assert/strict";
import { readFragment } from "./add.ts";
import { begin, KEPT, machineSignInAddress, resume, signInAddress, waiting, type FirstDeps } from "./first.ts";
import { unpaired } from "./seam.ts";

const API = "https://api.gruntas.localhost";
const HOST = "keys.gruntas.localhost";
const ROUTE = "7k2m9x4hq3n8d";
const CODE = "ab3dk7pq";
const KEY = "bjy552dv0q9pbbhj";
const HASH = `#${ROUTE}-${CODE}-${KEY}`;
const SIGN_IN = "K7QF-2M9X";

/** A tab's session storage. */
function storage(): FirstDeps["storage"] & { items: Map<string, string> } {
  const items = new Map<string, string>();
  return { items, getItem: (k) => items.get(k) ?? null, setItem: (k, v) => void items.set(k, v), removeItem: (k) => void items.delete(k) };
}

/**
 * The registry and its identity provider: a sign-in gives the browser a
 * session (a cookie, which a fetch sends only with `credentials: include`);
 * the request reads and claims only on it, once, and says whether the
 * person had a machine.
 */
function registry(o: { machines?: boolean; signIn?: string } = {}) {
  const r = {
    session: false,
    claimed: false,
    visited: [] as string[],
    calls: [] as { url: string; init: RequestInit }[],
    fetch: (async (url: string, init: RequestInit = {}) => {
      r.calls.push({ url, init });
      const reply = (status: number, body: unknown) => new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } });
      if (!r.session || init.credentials !== "include") return reply(401, { error: { code: "unauthorized" } });
      const link = { route: ROUTE, state: r.claimed ? "claimed" : "open", name: "studio-mac", os: "macOS" };
      if (url === `${API}/v1/pairing_links/${ROUTE}` && init.method === "GET") return reply(200, { pairing_link: link });
      if (url === `${API}/v1/pairing_links/${ROUTE}/claim` && init.method === "POST") {
        if (r.claimed) return reply(409, { error: { code: "already_claimed" } });
        r.claimed = true;
        return reply(200, { pairing_link: { ...link, state: "claimed", first_machine: !o.machines, sign_in: o.signIn ?? SIGN_IN } });
      }
      return reply(404, { error: { code: "not_found" } });
    }) as typeof fetch,
  };
  return r;
}

function deps(r: ReturnType<typeof registry>, s = storage()): FirstDeps & { storage: ReturnType<typeof storage> } {
  return { storage: s, host: HOST, api: API, fetch: r.fetch, go: (url) => void r.visited.push(url) };
}

test("B08: with a fake identity provider, a fresh account signs in through the link, and the page sends it to the new machine's sign-in", async () => {
  const r = registry();
  const d = deps(r);
  // The unpaired seam's first way: kept in this tab, off to the sign-in.
  const said = await unpaired.firstMachine({ fragment: readFragment(HASH)!, first: d });
  assert.ok(said.length > 0 && !said.includes("—"), said);
  assert.deepEqual(r.visited, ["https://app.gruntas.localhost/sign_in/add"]);
  assert.equal(d.storage.items.get(KEPT), HASH.slice(1), "the fragment is kept in session storage");
  assert.equal(r.calls.length, 0, "nothing is read before the sign-in");
  // The identity provider signs the person in and returns to /add.
  r.session = true;
  assert.ok(waiting(d));
  assert.deepEqual(await resume(d), { kind: "signing-in" });
  assert.ok(r.claimed, "claimed on the session");
  assert.deepEqual(r.visited.at(-1), `https://app.gruntas.localhost/cli/${SIGN_IN}`);
  assert.ok(r.calls.every((c) => c.init.credentials === "include" && !c.url.includes(CODE) && !c.url.includes(KEY)), "the session only, the code and key hash never sent");
  // Once: kept no longer, so a reload starts nothing again.
  assert.ok(!waiting(d) && d.storage.items.size === 0);
  assert.deepEqual(await resume(d), { kind: "nothing" });
});

test("B08: the return address can't be changed", async () => {
  // One address, whatever the link or the page's own address: no return, no fragment, no route.
  const fixed = signInAddress(HOST);
  assert.equal(fixed, "https://app.gruntas.localhost/sign_in/add");
  assert.equal(signInAddress("keys.gruntas.com"), "https://app.gruntas.com/sign_in/add");
  const u = new URL(fixed);
  assert.equal(u.search + u.hash, "");
  for (const hash of [HASH, "#0000000000000-22222222-zzzzzzzzzzzzzzzz"]) {
    const r = registry();
    begin(readFragment(hash)!, deps(r));
    assert.deepEqual(r.visited, [fixed], hash);
  }
  // Served anywhere else, it names no registry at all.
  assert.throws(() => signInAddress("evil.example"));
  assert.throws(() => machineSignInAddress("evil.example", SIGN_IN));
  // A registry's sign-in code that is anything but a code is never followed.
  for (const hostile of ["https://evil.example/x", "../../evil", "a?return=https://evil.example", "x".repeat(33), ""]) {
    const r = registry({ signIn: hostile });
    const d = deps(r);
    begin(readFragment(HASH)!, d);
    r.session = true;
    const got = await resume(d);
    assert.equal(got.kind, "failed", hostile);
    assert.deepEqual(r.visited, [fixed], `${hostile}: no page left for`);
  }
  // A kept value that isn't a link starts nothing.
  const r = registry();
  const s = storage();
  s.setItem(KEPT, "https://evil.example");
  r.session = true;
  assert.equal((await resume(deps(r, s))).kind, "failed");
  assert.equal(r.calls.length + r.visited.length, 0);
});

test("B08: a person with machines already is told to approve from a browser of theirs", async () => {
  const r = registry({ machines: true });
  const d = deps(r);
  begin(readFragment(HASH)!, d);
  r.session = true;
  const got = await resume(d);
  assert.equal(got.kind, "failed");
  assert.match((got as { why: string }).why, /machines already/);
  assert.equal(r.visited.length, 1, "not sent to a sign-in for the machine");
});

test("B08: not signed in on return, the page says so in one line and leaves for nothing", async () => {
  const r = registry();
  const d = deps(r);
  begin(readFragment(HASH)!, d);
  const got = await resume(d);
  assert.equal(got.kind, "failed");
  assert.ok(!(got as { why: string }).why.includes("\n"));
  assert.equal(r.visited.length, 1);
});
