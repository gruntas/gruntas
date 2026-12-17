// The add page, `keys.gruntas.com/add` (the onboarding-link spec, D7 steps
// 3–4, D8): a top-level key-origin tab, never the dashboard's, since a
// hostile registry could change a dashboard page and add a machine of its
// own. Its CSP and network rules are /inbox's: connect-src the registry's
// API alone, and every request signed by the worker as this browser.
//
// The logic is `add.ts`; this file draws it. An unpaired browser goes to
// the one seam (`seam.ts`).

import type { Reply } from "gruntas-protocol";
import { connectWorker } from "../frame/worker.ts";
import { unlockKey } from "../passkey/passkey";
import { approvalSeedFromPasskey } from "../approval/approval.ts";
import { Store } from "../worker/store";
import { registryOrigin } from "../worker/registry.ts";
import { BROWSER_KEY, remembered } from "../assistant/person.ts";
import { AddPage, ARM_MS, readFragment, type View } from "./add.ts";
import { unpaired } from "./seam.ts";

const $ = <T extends HTMLElement>(id: string) => document.getElementById(id) as T;
const title = $("title");
const detail = $("detail");
const message = $("message");
const addButton = $<HTMLButtonElement>("add");
const cancelButton = $<HTMLButtonElement>("cancel");
const unlockButton = $<HTMLButtonElement>("unlock");
const firstButton = $<HTMLButtonElement>("first");
const restoreButton = $<HTMLButtonElement>("restore");

// ------------------------------------------------------------------ worker

const port = connectWorker() as unknown as { postMessage(m: unknown, transfer?: Transferable[]): void; onmessage: ((e: { data: unknown }) => void) | null };
const waiting = new Map<string, (r: Reply) => void>();
let n = 0;
port.onmessage = ({ data }) => {
  const m = data as Reply & { kind?: string; event?: string };
  if (m.kind === "event") {
    if (m.event === "locked") void page.open(location.hash);
    return;
  }
  if (m.id) waiting.get(m.id)?.(m);
  if (m.id) waiting.delete(m.id);
};
port.postMessage({ hello: "add" });

function call<T>(op: string, fields: Record<string, unknown> = {}, transfer: Transferable[] = []): Promise<T> {
  const id = `a${++n}`;
  return new Promise<T>((resolve, reject) => {
    waiting.set(id, (r) => (r.ok ? resolve(r.result as T) : reject(new Error(r.error?.message ?? "the keys refused it"))));
    port.postMessage({ ...fields, op, id }, transfer);
  });
}

/** The approval ceremony (D10): the passkey asked again, with user verification, under the approval salt. */
async function stepUp(): Promise<Uint8Array> {
  const store = await Store.open();
  try {
    const enrollment = await store.enrollment();
    if (!enrollment) throw new Error("This browser isn't paired, so it has no approval key.");
    return await approvalSeedFromPasskey(new Uint8Array(enrollment.credentialId));
  } finally {
    store.close();
  }
}

// ------------------------------------------------------------------ drawing

let armTimer: ReturnType<typeof setTimeout> | undefined;

/** The Add button, disabled until `ARM_MS` after it shows, and again whenever the page comes back into view. */
function arm(): void {
  clearTimeout(armTimer);
  addButton.disabled = true;
  if (addButton.hidden || document.visibilityState !== "visible") return;
  armTimer = setTimeout(() => (addButton.disabled = !page.armed()), ARM_MS);
}
document.addEventListener("visibilitychange", () => {
  page.rearm();
  arm();
});

function show(v: View): void {
  for (const b of [addButton, cancelButton, unlockButton, firstButton, restoreButton]) b.hidden = true;
  detail.hidden = true;
  title.textContent = "Gruntas";
  switch (v.kind) {
    case "opening":
      message.textContent = "Opening…";
      break;
    case "bad-link":
      message.textContent = "This isn't a whole add link. Copy it again from the new machine.";
      break;
    case "unpaired":
      title.textContent = "Add a machine";
      message.textContent = "This browser isn't one of your devices yet.";
      firstButton.hidden = restoreButton.hidden = false;
      break;
    case "locked":
      message.textContent = "Unlock this browser's keys with your passkey to add the machine.";
      unlockButton.hidden = false;
      break;
    case "no-account":
      message.textContent = "This browser doesn't know your account yet. Open your inbox once, then the link again.";
      break;
    case "request":
      title.textContent = "Add a machine to your account?";
      detail.textContent = `${v.name} · ${v.os} · asked ${v.askedSeconds} seconds ago`;
      detail.hidden = false;
      message.textContent = "It will read every session on your machines. Only continue if you just installed gruntas on it yourself. Nobody at Gruntas will send you this link.";
      addButton.textContent = `Add ${v.name}`;
      addButton.hidden = cancelButton.hidden = false;
      break;
    case "working":
      message.textContent = "Adding…";
      break;
    case "done":
      message.textContent = `Done. ${v.name} is joining.`;
      break;
    case "cancelled":
      message.textContent = "Cancelled. Nothing was added.";
      break;
    case "failed":
      message.textContent = v.why;
      break;
  }
  arm();
}

const page = new AddPage({ call, api: registryOrigin(), userId: remembered(localStorage, BROWSER_KEY)?.userId ?? null, stepUp, show, clearFragment: () => history.replaceState(null, "", location.pathname + location.search) });

addButton.addEventListener("click", () => void page.add());
cancelButton.addEventListener("click", () => page.cancel());
unlockButton.addEventListener("click", async () => {
  unlockButton.disabled = true;
  try {
    await call("unlock", { key: await unlockKey() });
    await page.open(location.hash);
  } catch (e) {
    message.textContent = `It didn't unlock: ${e instanceof Error ? e.message : String(e)}`;
  } finally {
    unlockButton.disabled = false;
  }
});
for (const [button, way] of [[firstButton, "firstMachine"], [restoreButton, "restore"]] as const) {
  button.addEventListener("click", async () => {
    const fragment = readFragment(location.hash);
    if (fragment) message.textContent = await unpaired[way]({ fragment });
  });
}

void page.open(location.hash).catch((e) => show({ kind: "failed", why: `Something went wrong: ${e instanceof Error ? e.message : String(e)}` }));
