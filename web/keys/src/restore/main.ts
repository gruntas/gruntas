// The restore page, `keys.gruntas.com/restore` (the onboarding-link spec,
// D25): a top-level key-origin window the dashboard opens for "Use your
// passkey", as it opens /pair. Its CSP and network rules are /pair's:
// connect-src the registry's API alone. It speaks to the SharedWorker on a
// port of its own (`hello: "restore"`), which answers only `status`, the
// restore's three ops and `addSign`'s reads of the list and its own key wrap.
//
// The logic is `restore.ts`; this file draws it, every word as text.

import type { Reply } from "gruntas-protocol";
import { connectWorker } from "../frame/worker.ts";
import { restorePasskey } from "../passkey/passkey";
import { registryOrigin } from "../worker/registry.ts";
import { BROWSER_KEY, remember } from "../assistant/person.ts";
import { cannotPair } from "../pair/pair.ts";
import { ARM_MS, RestorePage, copy, type View } from "./restore.ts";

const message = document.getElementById("message")!;
const button = document.getElementById("restore") as HTMLButtonElement;
const pair = document.getElementById("pair") as HTMLAnchorElement;

// A browser with no SharedWorker gets no port: `cannotPair` says why, before anything is asked of it.
const port = typeof window.SharedWorker === "function" ? (connectWorker() as unknown as { postMessage(m: unknown, transfer?: Transferable[]): void; onmessage: ((e: { data: unknown }) => void) | null }) : null;
const waiting = new Map<string, (r: Reply) => void>();
let n = 0;
if (port) {
  port.onmessage = ({ data }) => {
    // Only replies: the `locked` and `unlocked` events the port hears are not this page's.
    const m = data as Reply & { kind?: string };
    if (m.kind === "event" || !m.id) return;
    waiting.get(m.id)?.(m);
    waiting.delete(m.id);
  };
  port.postMessage({ hello: "restore" });
}

function call<T>(op: string, fields: Record<string, unknown> = {}, transfer: Transferable[] = []): Promise<T> {
  const id = `r${++n}`;
  return new Promise<T>((resolve, reject) => {
    if (!port) return reject(new Error("this browser has no SharedWorker"));
    waiting.set(id, (r) => (r.ok ? resolve(r.result as T) : reject(new Error(r.error?.message ?? "the keys refused it"))));
    port.postMessage({ ...fields, op, id }, transfer);
  });
}

let armTimer: ReturnType<typeof setTimeout> | undefined;
/** The button, disabled until `ARM_MS` after it shows, and again whenever the page comes back into view. */
function arm(): void {
  clearTimeout(armTimer);
  button.disabled = true;
  if (button.hidden || document.visibilityState !== "visible") return;
  const wait = (): void => {
    const left = page.armsIn();
    if (left === null) return;
    if (left <= 0) button.disabled = false;
    else armTimer = setTimeout(wait, left);
  };
  armTimer = setTimeout(wait, ARM_MS);
}

function show(v: View): void {
  const c = copy(v);
  message.textContent = c.message;
  button.hidden = c.button === null;
  if (c.button !== null) button.textContent = c.button;
  pair.hidden = c.pair === null;
  if (c.pair !== null && v.kind === "pair-instead" && v.pair !== null) {
    pair.textContent = c.pair;
    pair.href = v.pair;
  }
  // D23: restored here, a top-level tab, where a browser may ask the person.
  if (v.kind === "restored") void navigator.storage?.persist?.().catch(() => false);
  arm();
}

const page = new RestorePage({
  call,
  api: registryOrigin(),
  hash: location.hash,
  restorePasskey,
  remember: (p) => remember({ userId: p.userId, fingerprint: null, account: p.account, approval: true, restore: true }, localStorage, BROWSER_KEY),
  cannotPair: () => cannotPair({ SharedWorker: window.SharedWorker, PublicKeyCredential: window.PublicKeyCredential, credentials: navigator.credentials }),
  show,
});

document.addEventListener("visibilitychange", () => {
  page.rearm();
  arm();
});
button.addEventListener("click", () => void page.restore());
addEventListener("pagehide", () => page.abandon());
void page.open().catch(() => show({ kind: "failed", why: "Something went wrong. Open this page again from the dashboard." }));
