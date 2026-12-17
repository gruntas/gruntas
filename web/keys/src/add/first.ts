// A person's first-ever machine on /add (the onboarding-link spec, D12,
// R-ONB2-16), apart from the document, so node can test it. The browser is
// none of their devices, and they have no machine to add one, so the same
// link signs them in:
//
//   1. `begin`: the fragment is kept in this tab's session storage on the
//      key origin, and the page goes to the registry's sign-in for /add.
//      That address is fixed: nothing in it comes from the link or the
//      page's address, and where the sign-in returns (this origin's /add)
//      is the registry's to know, never a parameter, so there is no open
//      redirect and the fragment is never in a return address.
//   2. `resume`: back on /add with no fragment, the kept one is taken (and
//      forgotten), the request read and claimed with the person's session
//      alone, as a listless person does (add_link_wire.json, `claim`).
//   3. The registry says whether they had no machine (`first_machine`):
//      then the page goes to the registry's sign-in for the new machine's
//      own code (`sign_in`), which ends on "Done. Go back to your
//      terminal." The new machine collects its key and registers as the
//      first on a new list.
//
// What leaves the page: the route, in the request's read and claim, and the
// new machine's sign-in code in the registry's address for it. The pairing
// code and the key hash stay in this tab.

import { readFragment, type Fragment } from "./add.ts";

/** Where this tab keeps the fragment across the sign-in: its session storage on the key origin. */
export const KEPT = "gruntas-add-first";

/** The registry's site for the key origin it serves, from the two it is ever served under. */
function site(host: string): string {
  if (host === "keys.gruntas.com") return "https://app.gruntas.com";
  if (host === "keys.gruntas.localhost") return "https://app.gruntas.localhost";
  throw new Error(`the key origin is served from keys.gruntas.com or keys.gruntas.localhost, not ${host}`);
}

/** The registry's sign-in for /add: one address, the same for every link and every page address (D12). */
export function signInAddress(host: string): string {
  return `${site(host)}/sign_in/add`;
}

/** A sign-in's code as the registry gives one (1 to 32 letters, digits and `-`). */
const SIGN_IN = /^[A-Za-z0-9-]{1,32}$/;

/** The registry's page for the new machine's own sign-in, by its code. */
export function machineSignInAddress(host: string, code: string): string {
  if (!SIGN_IN.test(code)) throw new Error("not a sign-in's code");
  return `${site(host)}/cli/${code}`;
}

export interface FirstDeps {
  /** This tab's session storage on the key origin. */
  storage: Pick<Storage, "getItem" | "setItem" | "removeItem">;
  /** The key origin's host name, which names the registry. */
  host: string;
  /** The registry's API origin. */
  api: string;
  /** Leaves the page for `url`. */
  go(url: string): void;
  fetch?: typeof fetch;
}

/** What `resume` came to, in the page's words, or that it left for the registry. */
export type Resumed = { kind: "nothing" } | { kind: "signing-in" } | { kind: "failed"; why: string };

const AGAIN = "That didn't go through. On the new machine, run gruntas setup again for a new link.";
const HAS_MACHINES = "Your account has machines already. Open the link in a browser you use gruntas on, or on your phone.";

/** Step 1: the fragment kept for this tab, and the page sent to sign in. */
export function begin(fragment: Fragment, d: FirstDeps): string {
  d.storage.setItem(KEPT, `${fragment.route}-${fragment.code}-${fragment.keyHash}`);
  d.go(signInAddress(d.host));
  return "Opening the sign-in…";
}

/** Whether this tab kept a fragment across a sign-in. */
export function waiting(d: Pick<FirstDeps, "storage">): boolean {
  return d.storage.getItem(KEPT) !== null;
}

/**
 * Steps 2 and 3, on /add with no fragment: the kept one taken and
 * forgotten, the request claimed on the person's session, and, for their
 * first machine, the page sent to its sign-in.
 */
export async function resume(d: FirstDeps): Promise<Resumed> {
  const kept = d.storage.getItem(KEPT);
  if (kept === null) return { kind: "nothing" };
  // Once: a reload, or a sign-in that came back twice, starts nothing again.
  d.storage.removeItem(KEPT);
  const fragment = readFragment(kept);
  if (!fragment) return { kind: "failed", why: AGAIN };
  const call = (method: "GET" | "POST", target: string) =>
    (d.fetch ?? fetch.bind(globalThis))(d.api + target, { method, credentials: "include", cache: "no-store", referrerPolicy: "no-referrer" });
  try {
    const path = `/v1/pairing_links/${fragment.route}`;
    const read = await call("GET", path);
    if (!read.ok) return { kind: "failed", why: AGAIN };
    const claim = await call("POST", `${path}/claim`);
    if (!claim.ok) return { kind: "failed", why: AGAIN };
    const l = ((await claim.json().catch(() => null)) as { pairing_link?: { first_machine?: unknown; sign_in?: unknown } } | null)?.pairing_link;
    if (l?.first_machine !== true) return { kind: "failed", why: HAS_MACHINES };
    if (typeof l.sign_in !== "string" || !SIGN_IN.test(l.sign_in)) return { kind: "failed", why: AGAIN };
    d.go(machineSignInAddress(d.host, l.sign_in));
    return { kind: "signing-in" };
  } catch {
    return { kind: "failed", why: AGAIN };
  }
}
