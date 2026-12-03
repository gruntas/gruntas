// The Gruntas tab, put in the inbox once its keys are unlocked (`tg/main.ts`
// in the Mini App, `inbox/main.ts` at /inbox), and taken out when they
// lock: the tab's section of the page, `#gruntas`, with the registry reached
// as this device. Which section shows is the inbox's tabs' to say.

import type { Status } from "gruntas-protocol";
import { registryOrigin } from "../worker/registry.ts";
import { Gruntas, Registry, type Worker } from "./gruntas.ts";
import type { Person } from "./person.ts";
import { GruntasTab, PHONE, type Words } from "./tab.ts";

const section = () => document.getElementById("gruntas") as HTMLElement;

/** The tab shown now: a lock ends it, so nothing it still awaits draws over the next. */
let shown: GruntasTab | null = null;
/** Counts mounts and locks: a mount a lock overtook draws nothing. */
let generation = 0;

export interface Mount {
  worker: Worker;
  /** A step-up's fresh biometric or passkey ceremony at the moment of the act (D10), and the approval seed it derives. */
  stepUp(reason: string): Promise<Uint8Array>;
  person: Person | null;
  words?: Words;
  /** The desktop's approval key's fingerprint, after a ceremony of its own. */
  reveal?: () => Promise<string>;
}

export async function mountGruntas(m: Mount): Promise<void> {
  shown?.dispose();
  shown = null;
  const mine = ++generation;
  const root = section();
  const person = m.person;
  if (!person) {
    root.textContent = `This ${(m.words ?? PHONE).device} doesn't know whose it is: pair it again.`;
    return;
  }
  let status: Status;
  try {
    status = await m.worker.call<Status>("status");
  } catch (e) {
    if (mine === generation) root.textContent = `The Gruntas tab didn't open: ${e instanceof Error ? e.message : String(e)}`;
    return;
  }
  if (mine !== generation) return;
  try {
    const machines = (status.state?.devices ?? []).filter((d) => d.kind === "device").map((d) => ({ id: d.id, name: d.name }));
    const g = new Gruntas(m.worker, new Registry(registryOrigin()), person.userId, (reason) => m.stepUp(reason));
    shown = new GruntasTab(root, g, machines, person.fingerprint, m.words, m.reveal ?? null);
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
