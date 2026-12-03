// The Gruntas tab, put in the Mini App once its keys are unlocked
// (`tg/main.ts`), and taken out when they lock: the tab's section of the
// page, `#gruntas`, which the inbox's third tab shows, with the registry
// reached as this device.

import type { Status } from "gruntas-protocol";
import type { Bridge } from "../tg/bridge.ts";
import { approvalSeed } from "../tg/biometry.ts";
import type { Vault } from "../tg/vault.ts";
import { registryOrigin } from "../worker/registry.ts";
import { Gruntas, Registry } from "./gruntas.ts";
import { remembered } from "./person.ts";
import { GruntasTab } from "./tab.ts";

const section = () => document.getElementById("gruntas") as HTMLElement;

/** The tab shown now: a lock ends it, so nothing it still awaits draws over the next. */
let shown: GruntasTab | null = null;
/** Counts mounts and locks: a mount a lock overtook draws nothing. */
let generation = 0;

export async function mountGruntas(vault: Vault, bridge: Bridge): Promise<void> {
  shown?.dispose();
  shown = null;
  const mine = ++generation;
  const root = section();
  const person = remembered();
  // Shown when the inbox's Gruntas tab is chosen (`inbox/inbox.ts`).
  if (!person) {
    root.textContent = "This phone doesn't know whose it is: pair it again with gruntas telegram.";
    return;
  }
  let status: Status;
  try {
    status = await vault.call<Status>("status");
  } catch (e) {
    if (mine === generation) root.textContent = `The Gruntas tab didn't open: ${e instanceof Error ? e.message : String(e)}`;
    return;
  }
  if (mine !== generation) return;
  try {
    const machines = (status.state?.devices ?? []).filter((d) => d.kind === "device").map((d) => ({ id: d.id, name: d.name }));
    // A step-up's second Face ID, at the moment of the act (D10).
    const stepUp = (reason: string) => approvalSeed(bridge, reason);
    const g = new Gruntas(vault, new Registry(registryOrigin()), person.userId, stepUp);
    shown = new GruntasTab(root, g, machines, person.fingerprint);
    await shown.show();
  } catch (e) {
    if (mine === generation) root.textContent = `The Gruntas tab didn't open: ${e instanceof Error ? e.message : String(e)}`;
  }
}

export function unmountGruntas(): void {
  generation++;
  shown?.dispose();
  shown = null;
  const root = section();
  root.hidden = true;
  root.replaceChildren();
}
