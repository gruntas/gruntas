// An unpaired browser on /add (the onboarding-link spec, D12, D11): the one
// seam the page hands it to. Two ways on, each a stub here, so the ticket
// that builds one fills it in without touching the page: a person's first
// machine, signed in through the link (B08), and this browser restored from
// a synced passkey (B09). Each says, in one line, what the page can do now.

import type { Fragment } from "./add.ts";
import { begin, type FirstDeps } from "./first.ts";

export interface Unpaired {
  /** The link's fragment, as the page read it. */
  fragment: Fragment;
  /** What a first machine's sign-in needs of the page (`first.ts`). */
  first?: FirstDeps;
}

export type Way = "firstMachine" | "restore";

/** Each way, by name: what it does, as one line for the page to say. */
export const unpaired: Record<Way, (u: Unpaired) => Promise<string>> = {
  // B08: signed in through the link (`first.ts`).
  firstMachine: async ({ fragment, first }) => (first ? begin(fragment, first) : "Signing in for your first machine needs the page."),
  restore: async () => "Restoring this browser from your passkey isn't ready yet.",
};
