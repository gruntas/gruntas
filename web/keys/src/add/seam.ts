// An unpaired browser on /add (the onboarding-link spec, D12): the seam the
// page hands it to for a person's first machine, signed in through the link
// (B08, `first.ts`). It says, in one line, what the page can do now. The
// other way on, this browser restored from a synced passkey (D11), goes on
// in the page itself (`AddPage.restore`): after it the page shows the request.

import type { Fragment } from "./add.ts";
import { begin, type FirstDeps } from "./first.ts";

export interface Unpaired {
  /** The link's fragment, as the page read it. */
  fragment: Fragment;
  /** What a first machine's sign-in needs of the page (`first.ts`). */
  first?: FirstDeps;
}

export type Way = "firstMachine";

/** Each way, by name: what it does, as one line for the page to say. */
export const unpaired: Record<Way, (u: Unpaired) => Promise<string>> = {
  // B08: signed in through the link (`first.ts`).
  firstMachine: async ({ fragment, first }) => (first ? begin(fragment, first) : "Signing in for your first machine needs the page."),
};
