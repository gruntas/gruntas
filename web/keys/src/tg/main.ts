// The Gruntas Mini App, `keys.gruntas.com/tg/` (the Telegram spec, D2, D4,
// D5, D6): the key origin's own page, top-level in Telegram's webview, and
// a paired browser device named "Telegram on iPhone" or "Telegram on
// Android". This is its shell and its pairing; Needs you and Sessions
// (TG09) and the Gruntas tab (TG11, `assistant/mount.ts`) build on
// `Vault`, `Bridge` and `biometry.ts`.
//
// On open: Telegram is told the page is ready, and asked for its biometric
// store. Telegram Desktop and Web, which have none, are told they can't
// hold keys, and nothing pairs. A paired phone unlocks with one Face ID, no
// tap. An unpaired one, opened from `gruntas telegram`'s QR (the start
// parameter is the pairing session's id), asks for the code; the code goes
// to the worker alone, never into a URL. Agent-written text is drawn with
// textContent only.
//
// Paired, it puts its approval key into the person's `approvalKeys` record
// (D1, D10), as the desktop inbox does (TG10), so `gruntas remote full` on
// any machine lists it to pin; the pairing terminal gets it through the
// pairing too. A put that fails leaves the pairing paired: the next unlock
// asks a second Face ID and tries again (once the registry answers, three
// times at most), until one lands.
//
// Unlocked, it opens the inbox (TG09, `inbox/inbox.ts`): Needs you and
// Sessions, on a ring's item when it was opened from one (`?m=&r=`), and
// the Gruntas tab. The person's user id, which the registry's paths name,
// is kept in this origin's localStorage at pairing (`assistant/person.ts`):
// not a secret, and a wrong one opens nothing, since every record and
// answer is checked against the person.

import { Bridge, type BiometryInfo } from "./bridge.ts";
import { approvalSeed, info, newSecret } from "./biometry.ts";
import { deviceFor, launchParams, nameApart, normalizeCode, NOT_A_DEVICE } from "./launch.ts";
import { Relay, RelayError } from "./relay.ts";
import { lockWhenHidden, Vault } from "./vault.ts";
import { registryOrigin } from "../worker/registry.ts";
import { PAIRING_MS } from "../worker/pairing.ts";
import { Inbox } from "../inbox/inbox.ts";
import { itemOf, ringOf } from "../inbox/model.ts";
import { idbCache } from "../inbox/store.ts";
import { mountGruntas, unmountGruntas } from "../assistant/mount.ts";
import { remember, remembered } from "../assistant/person.ts";
import { Registry, RegistryError, unhex } from "../assistant/gruntas.ts";
import type { ApprovalRecordPut, SignedRequest } from "gruntas-wasm";

const $ = <T extends HTMLElement>(id: string) => document.getElementById(id) as T;
const title = $("title");
const message = $("message");
const form = $<HTMLFormElement>("form");
const code = $<HTMLInputElement>("code");
const pair = $<HTMLButtonElement>("pair");
const unlockButton = $<HTMLButtonElement>("unlock");
const inboxRoot = $("inbox");
const gruntasRoot = $("gruntas");

const bridge = new Bridge(window as never);
const vault = new Vault();
const launch = launchParams(location.hash);
const device = deviceFor(launch.platform);

function say(heading: string, text: string): void {
  title.textContent = heading;
  message.textContent = text;
}

let biometry: BiometryInfo | null = null;
let inbox: Inbox | null = null;
let paired = false;
/** A pairing's outcome, said again after an unlock if a lock covered it. */
let outcome: string | null = null;
/** The step-up Face ID asked last, which the next waits for. */
let stepping: Promise<void> = Promise.resolve();

async function start(): Promise<void> {
  if (!bridge.present) return say("Gruntas", "Open this page from @GruntasBot in Telegram.");
  bridge.post("web_app_ready");
  bridge.post("web_app_expand");
  biometry = await info(bridge).catch(() => null);
  if (!device || !biometry?.available) return say("Not a device", NOT_A_DEVICE);
  const status = await vault.call<{ paired: boolean }>("status");
  paired = status.paired;
  // A new QR from `gruntas telegram` pairs again even over keys this phone
  // still holds (its token lost, or the device removed): the person ran it.
  if (paired && !launch.session) return unlock();
  if (!launch.session) return say("Pair this phone", "Run gruntas telegram on a machine you're signed into, and scan the QR it shows.");
  say("Pair this phone", paired ? "This phone holds keys already: pairing it again replaces them." : "");
  paired = false;
  form.hidden = false;
  code.focus();
}

async function unlock(): Promise<void> {
  unlockButton.hidden = true;
  say("Gruntas", "Unlocking with Face ID…");
  try {
    await vault.unlock(bridge);
    if (outcome) say("This phone is paired", outcome);
    else say("Gruntas", "One of your devices. Unlocked.");
    outcome = null;
  } catch (e) {
    vault.lock();
    say("Locked", `It didn't unlock: ${e instanceof Error ? e.message : String(e)}`);
    unlockButton.hidden = false;
    return;
  }
  const person = remembered();
  if (!person) return say("Gruntas", "Unlocked, but this phone doesn't know your account yet: pair it again with gruntas telegram.");
  title.hidden = message.hidden = true;
  inboxRoot.hidden = false;
  inbox?.close();
  // One Face ID at a time: each answers its own act's reason, never two at once.
  const stepUp = (reason: string) => {
    const next = stepping.then(() => approvalSeed(bridge, reason));
    stepping = next.then(() => {}, () => {});
    return next;
  };
  inbox = new Inbox({ root: inboxRoot, call: (op, fields, transfer) => vault.call(op, fields, transfer), stepUp, api: registryOrigin(), userId: person.userId, gruntas: gruntasRoot, cache: idbCache });
  const gruntas = mountGruntas({ worker: vault, stepUp, person });
  republish(person.userId, stepUp);
  try {
    await inbox.open(ringOf(location.search), itemOf(location.search));
  } catch (e) {
    title.hidden = message.hidden = false;
    say("Gruntas", `The inbox didn't open: ${e instanceof Error ? e.message : String(e)}`);
  }
  await gruntas;
}

vault.onLock = () => {
  unmountGruntas();
  if (!paired) return;
  inbox?.close();
  inbox = null;
  inboxRoot.hidden = true;
  inboxRoot.replaceChildren();
  title.hidden = message.hidden = false;
  say("Locked", "Gruntas locked while it was hidden.");
  unlockButton.hidden = false;
};
unlockButton.addEventListener("click", () => void unlock());
// No lock while a pairing runs: the person is at the terminal, and the
// pairing ends on its own ten minutes, or on a failure, which ends it at the
// registry too.
let pairing = false;
lockWhenHidden(document, { lock: () => void (pairing || vault.lock()) });
document.addEventListener("visibilitychange", () => {
  if (!document.hidden && paired && !unlockButton.hidden) void unlock();
});

// ------------------------------------------------------- the approval key

/**
 * Kept while this phone's approval key is not yet in the person's
 * `approvalKeys` record: `{userId, tries}`, and each unlock tries again, up
 * to `TRIES` times, so a registry that refuses every write can't ask a
 * Face ID of every open. Only this origin writes it.
 */
const UNPUBLISHED = "gruntas-telegram-approval-unpublished";
const TRIES = 3;
export const NOT_LISTED = "Other machines can't list this phone yet, so gruntas remote full there can't pin its approval key: reopening the Mini App tries again.";

/** How long a put waits between tries while the registry doesn't take this phone yet. */
const RETRY_MS = 1000;

function unpublished(userId: string): number | null {
  try {
    const u = JSON.parse(localStorage.getItem(UNPUBLISHED) ?? "null") as { userId?: unknown; tries?: unknown } | null;
    return u?.userId === userId && typeof u.tries === "number" ? u.tries : null;
  } catch {
    return null;
  }
}
const markUnpublished = (userId: string, tries: number) => localStorage.setItem(UNPUBLISHED, JSON.stringify({ userId, tries }));

/**
 * This phone's approval key put into the person's `approvalKeys` record:
 * the record and its revision read with a request this device signs, the
 * key put in by the worker from the seed it holds, and the record written
 * back conditional on that revision. `held` runs once, after the first
 * read the registry answered and before the first put: for a seed asked
 * only once there is something to put it into. Until `until`, a refusal of
 * this device (the terminal adds it only after its yes) or a write that
 * crossed another is tried again. Its fingerprint.
 */
async function putApprovalKey(userId: string, until: number, held: () => Promise<void> = async () => {}): Promise<string> {
  const registry = new Registry(registryOrigin());
  const target = `/v1/users/${userId}/records/approvalKeys`;
  let seeded = false;
  for (;;) {
    try {
      const got = await registry.send<{ record?: { sealed?: unknown; revision?: unknown } }>(await vault.call<SignedRequest>("gruntasSign", { target }));
      const sealed = got?.record?.sealed;
      const revision = got?.record?.revision;
      if (got && (typeof sealed !== "string" || !/^(?:[0-9a-f]{2})+$/.test(sealed) || typeof revision !== "number")) throw new Error("the registry's approval keys record is malformed");
      if (!seeded) await held();
      seeded = true;
      const put = await vault.call<ApprovalRecordPut>("approvalKeyPut", { userId, record: got ? unhex(sealed as string) : null, recordRevision: got ? revision : 0 });
      await registry.send(put.request);
      return put.fingerprint;
    } catch (e) {
      if (!(e instanceof RegistryError) || ![401, 403, 409].includes(e.status) || Date.now() + RETRY_MS >= until) throw e;
      await new Promise((r) => setTimeout(r, RETRY_MS));
    }
  }
}

/** One publication at a time: two would forget or replace each other's seed in the worker. */
let publishing: Promise<void> | null = null;

/** `run`, then the held seed forgotten (in a worker still running: a lock ended it with its memory). */
function publication(run: () => Promise<void>): Promise<void> {
  publishing = (async () => {
    try {
      await run();
    } finally {
      if (vault.running) await vault.call("approvalSeedForget").catch(() => {});
      publishing = null;
    }
  })();
  return publishing;
}

/** A pairing's approval key into the record; the page says so if it didn't land. */
function publishToRecord(userId: string, until: number): Promise<void> {
  markUnpublished(userId, 0);
  return publication(async () => {
    try {
      const fingerprint = await putApprovalKey(userId, until);
      localStorage.removeItem(UNPUBLISHED);
      remember({ userId, fingerprint });
    } catch {
      // Said on the paired screen, and again after an unlock if a lock covered it.
      const add = (t: string) => (t.includes(NOT_LISTED) ? t : `${t} ${NOT_LISTED}`);
      if (title.textContent === "This phone is paired") message.textContent = add(message.textContent ?? "");
      if (outcome !== null) outcome = add(outcome);
    }
  });
}

/**
 * An unlock's retry, while the record lacks this phone's key: once the
 * registry answers the read, a second Face ID for the seed, which goes to
 * the worker (the page keeps no copy), then the put.
 */
function republish(userId: string, stepUp: (reason: string) => Promise<Uint8Array>): void {
  const tries = unpublished(userId);
  if (tries === null || tries >= TRIES || publishing) return;
  void publication(async () => {
    try {
      const fingerprint = await putApprovalKey(userId, Date.now() + 30_000, async () => {
        markUnpublished(userId, tries + 1);
        const seed = await stepUp("Publish this phone's approval key, so your other machines can pin it");
        await vault.call("approvalSeedHold", { seed }, [seed.buffer as ArrayBuffer]);
      });
      if (unpublished(userId) !== null) localStorage.removeItem(UNPUBLISHED);
      remember({ userId, fingerprint });
    } catch {
      // Kept for the next unlock.
    }
  });
}

// ---------------------------------------------------------------- pairing

function failed(why: string, relay: Relay): void {
  void relay.put("end", "end", new Uint8Array([0])).catch(() => {});
  vault.lock();
  say("Pair this phone", `It didn't pair: ${why}. Its code is used up: run gruntas telegram again for a new one.`);
  form.hidden = true;
}

form.addEventListener("submit", async (event) => {
  event.preventDefault();
  if (pair.disabled || !launch.session || !device || !biometry) return;
  const typed = normalizeCode(code.value);
  code.value = "";
  if (typed === "") return;
  pair.disabled = code.disabled = true;
  const relay = new Relay(registryOrigin(), launch.session);
  pairing = true;
  let acknowledged = false;
  let published: Promise<void> = Promise.resolve();
  try {
    const served = await relay.read();
    const name = nameApart(device.name, served.names_taken);
    say("Pair this phone", "Allow Face ID for Gruntas, then look at your phone…");
    const made = await newSecret(bridge, biometry);
    // The approval seed goes to the worker at once (connect-src 'none'), and
    // the page keeps no copy: the transfer empties it here.
    await vault.call("reset", { key: made.key, approvalSeed: made.approvalSeed }, [made.approvalSeed.buffer as ArrayBuffer]);
    const deadline = Date.now() + PAIRING_MS;
    const done = carry(relay, deadline);
    done.catch(() => {});
    await vault.call("pairBegin", { name, os: device.os, userId: served.user_id, aDevice: served.initiator_device.id, code: typed });
    say("Pair this phone", "Waiting for your terminal to confirm this phone…");
    await done;
    acknowledged = true;
    // Whose phone it is, for the inbox (its fingerprint once published).
    remember({ userId: served.user_id, fingerprint: null });
    paired = true;
    say("This phone is paired", `${name} · one of your devices`);
    form.hidden = true;
    // The approval key, signed by the new device key, for the terminal's second yes to pin.
    try {
      const published = await vault.call<{ published: unknown; fingerprint: string }>("publishApprovalKey", { userId: served.user_id });
      remember({ userId: served.user_id, fingerprint: published.fingerprint });
      await relay.put("approval_key", "approval_key", new TextEncoder().encode(JSON.stringify(published.published)));
    } catch {
      message.textContent = `${name} · one of your devices. Its approval key didn't reach your terminal: run gruntas remote full there to pin it.`;
    }
    // And into the person's record, for every other machine's gruntas remote full.
    published = publishToRecord(served.user_id, deadline);
  } catch (e) {
    if (!acknowledged) failed(e instanceof Error ? e.message : String(e), relay);
  }
  // Nor while its approval key goes into the record, which waits on the
  // terminal's yes, until the pairing's ten minutes at most.
  await published;
  if (paired) outcome = message.textContent;
  pairing = false;
  // A lock skipped while the pairing ran is not re-armed by any event:
  // hidden still, it locks now.
  if (document.hidden) vault.lock();
});

/**
 * Carries the worker's pairing messages to the registry and A's back,
 * until the acknowledgement is out (resolves) or the pairing ends (rejects).
 */
function carry(relay: Relay, deadline: number): Promise<void> {
  return new Promise((resolve, reject) => {
    const queue: Record<string, unknown>[] = [];
    let busy = false;
    const step = async (e: Record<string, unknown>) => {
      if (e.kind === "pairing" && e.state === "failed") throw new Error((e.error as { message?: string })?.message ?? "the pairing failed");
      if (e.event !== "pairing") return;
      const { step, message: m } = e.outgoing as { step: string; message: Uint8Array };
      if (step === "hello") {
        await relay.put("join", "joiner_message", m);
        await vault.call("pairingMessage", { step: "spake", message: await relay.await("initiator_message", deadline) });
      } else if (step === "confirmation") {
        await relay.put("confirmation", "joiner_confirmation", m);
        await vault.call("pairingMessage", { step: "reply", message: await relay.await("sealed_reply", deadline) });
      } else if (step === "acknowledgement") {
        await relay.put("acknowledgement", "joiner_ack", m);
        resolve();
      }
    };
    const drain = async () => {
      if (busy) return;
      busy = true;
      try {
        while (queue.length) await step(queue.shift()!);
      } catch (e) {
        vault.onEvent = () => {};
        queue.length = 0;
        if (e instanceof RelayError && e.gone) await vault.call("pairingMessage", { step: "ended" }).catch(() => {});
        reject(e);
      } finally {
        busy = false;
      }
    };
    vault.onEvent = (e) => {
      queue.push(e);
      void drain();
    };
  });
}

void start().catch((e) => say("Gruntas", `Something went wrong: ${e instanceof Error ? e.message : String(e)}`));
