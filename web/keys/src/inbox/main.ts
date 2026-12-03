// The desktop inbox, `keys.gruntas.com/inbox` (the Telegram spec, D9, D10,
// D16, TG10): the Mini App's three tabs (Needs you, Sessions, Gruntas) in a
// top-level key-origin tab, for a desk and for a phone whose Telegram
// storage failed the spike, where the ring relay's url button lands here
// with `?m=&r=`.
//
// It is the browser device's page: its keys are the SharedWorker's
// (`worker/worker.ts`, the `inbox` port), unlocked by the browser's passkey
// for the shipped 24 hours. A step-up act unwraps the approval key in a
// passkey ceremony of its own, with user verification, under the approval
// salt (`approval/approval.ts`), at the moment of the act; the seed goes to
// the worker and is wiped there. No Telegram bridge code is in this page.
//
// The person's user id, which the registry's paths name, is the pairing
// link's (`pair/main.ts` keeps it), or the dashboard's link's `#user=`:
// not a secret, and a wrong one opens nothing, since every record and
// answer is checked against the person's keys.

import type { Status } from "gruntas-protocol";
import { connectWorker } from "../frame/worker.ts";
import { unlockKey } from "../passkey/passkey";
import { approvalSeedFromPasskey } from "../approval/approval.ts";
import { Store } from "../worker/store";
import { registryOrigin } from "../worker/registry.ts";
import { mountGruntas, unmountGruntas } from "../assistant/mount.ts";
import { BROWSER_KEY, remember, remembered, type Person } from "../assistant/person.ts";
import { Inbox } from "./inbox.ts";
import { ringOf } from "./model.ts";

export const NOT_PAIRED = "Pair this browser to see what your machines are doing.";
const PROOF = "your passkey";

const $ = <T extends HTMLElement>(id: string) => document.getElementById(id) as T;
const title = $("title");
const message = $("message");
const pairLink = $<HTMLAnchorElement>("pair");
const unlockButton = $<HTMLButtonElement>("unlock");
const inboxRoot = $("inbox");
const gruntasRoot = $("gruntas");

function say(heading: string, text: string): void {
  title.textContent = heading;
  message.textContent = text;
}

const words = (e: unknown) => (e instanceof Error ? e.message : String(e));

// ------------------------------------------------------------------ worker

type Reply = { id?: string; ok: boolean; result?: unknown; error?: { message: string } };
const port = connectWorker() as unknown as { postMessage(m: unknown, transfer?: Transferable[]): void; onmessage: ((e: { data: unknown }) => void) | null };
const waiting = new Map<string, (r: Reply) => void>();
let n = 0;
port.onmessage = ({ data }) => {
  const m = data as Reply & { kind?: string; event?: string };
  if (m.kind === "event") {
    if (m.event === "locked") locked();
    return;
  }
  if (m.id) waiting.get(m.id)?.(m);
  if (m.id) waiting.delete(m.id);
};
port.postMessage({ hello: "inbox" });

const worker = {
  call<T = unknown>(op: string, fields: Record<string, unknown> = {}, transfer: Transferable[] = []): Promise<T> {
    const id = `i${++n}`;
    return new Promise<T>((resolve, reject) => {
      waiting.set(id, (r) => (r.ok ? resolve(r.result as T) : reject(new Error(r.error?.message ?? "the keys refused it"))));
      port.postMessage({ ...fields, op, id }, transfer);
    });
  },
};

// --------------------------------------------------------------- the person

/** Whose browser this is: the dashboard's `#user=` taken and kept, else what pairing kept. */
function person(): Person | null {
  const fromLink = new URLSearchParams(location.hash.slice(1)).get("user");
  const kept = remembered(localStorage, BROWSER_KEY);
  if (fromLink && /^[A-Za-z0-9_-]{1,64}$/.test(fromLink) && fromLink !== kept?.userId) remember({ userId: fromLink, fingerprint: null }, localStorage, BROWSER_KEY);
  return remembered(localStorage, BROWSER_KEY);
}

/** A step-up's passkey ceremony (D10): user verification, the approval salt, and the seed it derives. */
async function stepUp(_reason: string): Promise<Uint8Array> {
  const store = await Store.open();
  try {
    const enrollment = await store.enrollment();
    if (!enrollment) throw new Error("This browser isn't paired, so it has no approval key.");
    return await approvalSeedFromPasskey(new Uint8Array(enrollment.credentialId));
  } finally {
    store.close();
  }
}

// ------------------------------------------------------------------ opening

let inbox: Inbox | null = null;

function locked(): void {
  unmountGruntas();
  inbox?.close();
  inbox = null;
  inboxRoot.hidden = true;
  inboxRoot.replaceChildren();
  title.hidden = message.hidden = false;
  say("Locked", "This browser's keys locked. Unlock them with your passkey.");
  unlockButton.hidden = false;
}

async function open(): Promise<void> {
  const status = await worker.call<Status>("status");
  if (!status.paired) {
    say("Gruntas", NOT_PAIRED);
    pairLink.hidden = false;
    return;
  }
  if (status.locked) {
    say("Gruntas", "Unlock this browser's keys with your passkey: they stay unlocked for 24 hours.");
    unlockButton.hidden = false;
    return;
  }
  const me = person();
  if (!me) return say("Gruntas", "This browser doesn't know your account yet: open the inbox from your dashboard.");
  title.hidden = message.hidden = true;
  unlockButton.hidden = true;
  inboxRoot.hidden = false;
  inbox?.close();
  inbox = new Inbox({ root: inboxRoot, call: (op, fields, transfer) => worker.call(op, fields, transfer), stepUp, api: registryOrigin(), userId: me.userId, gruntas: gruntasRoot, proof: PROOF });
  const reveal = async () => {
    const seed = await stepUp("Show this browser's approval key");
    const r = await worker.call<{ fingerprint: string }>("publishApprovalKey", { userId: me.userId, seed }, [seed.buffer as ArrayBuffer]);
    remember({ userId: me.userId, fingerprint: r.fingerprint }, localStorage, BROWSER_KEY);
    return r.fingerprint;
  };
  const gruntas = mountGruntas({ worker, stepUp, person: me, words: { proof: PROOF, device: "browser" }, reveal });
  try {
    await inbox.open(ringOf(location.search));
  } catch (e) {
    title.hidden = message.hidden = false;
    say("Gruntas", `The inbox didn't open: ${words(e)}`);
  }
  await gruntas;
}

unlockButton.addEventListener("click", async () => {
  unlockButton.disabled = true;
  try {
    const key = await unlockKey();
    await worker.call("unlock", { key });
    await open();
  } catch (e) {
    say("Locked", `It didn't unlock: ${words(e)}`);
  } finally {
    unlockButton.disabled = false;
  }
});

void open().catch((e) => say("Gruntas", `Something went wrong: ${words(e)}`));
