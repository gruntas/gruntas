// An unpaired browser on /add (the onboarding-link spec, D12): the seam the
// page hands it to for a person's first machine, signed in through the link
// (B08), a stub here, so that ticket fills it in without touching the page.
// It says, in one line, what the page can do now. The other way on, this
// browser restored from a synced passkey (D11), goes on in the page itself
// (`AddPage.restore`): after it the page shows the request.

import type { Fragment } from "./add.ts";

export interface Unpaired {
  /** The link's fragment, as the page read it. */
  fragment: Fragment;
}

export type Way = "firstMachine";

/** Each way, by name: what it does, as one line for the page to say. */
export const unpaired: Record<Way, (u: Unpaired) => Promise<string>> = {
  firstMachine: async () => "Adding your first machine from this browser isn't ready yet.",
};
