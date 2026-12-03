// The Gruntas Mini App, `keys.gruntas.com/tg/` (the Telegram spec, D2, D4,
// D5, D6): the key origin's own page, top-level in Telegram's webview, and
// a paired browser device named "Telegram on iPhone" or "Telegram on
// Android". This is its shell and its pairing; Needs you and Sessions
// (TG09) and the Gruntas tab (TG11) build on `Vault`, `Bridge` and
// `biometry.ts`.
//
// On open: Telegram is told the page is ready, and asked for its biometric
// store. Telegram Desktop and Web, which have none, are told they can't
// hold keys, and nothing pairs. A paired phone unlocks with one Face ID, no
// tap. An unpaired one, opened from `gruntas telegram`'s QR (the start
// parameter is the pairing session's id), asks for the code; the code goes
// to the worker alone, never into a URL. Agent-written text is drawn with
// textContent only.
//
// Unlocked, it opens the inbox (TG09, `inbox/inbox.ts`): Needs you and
// Sessions, on a ring's item when it was opened from one (`?m=&r=`). The
// person's user id, which the registry's paths name, is kept in this
// origin's localStorage at pairing: not a secret, and a wrong one opens
// nothing, since every record and answer is checked against the person.

import { Bridge, type BiometryInfo } from "./bridge.ts";
import { approvalSeed, info, newSecret } from "./biometry.ts";
import { deviceFor, launchParams, nameApart, normalizeCode, NOT_A_DEVICE } from "./launch.ts";
import { Relay, RelayError } from "./relay.ts";
import { lockWhenHidden, Vault } from "./vault.ts";
import { registryOrigin } from "../worker/registry.ts";
import { PAIRING_MS } from "../worker/pairing.ts";
import { Inbox } from "../inbox/inbox.ts";
import { ringOf } from "../inbox/model.ts";

/** Where the person's user id is kept, from pairing on. */
const USER_KEY = "gruntas-telegram-user";

const $ = <T extends HTMLElement>(id: string) => document.getElementById(id) as T;
const title = $("title");
const message = $("message");
const form = $<HTMLFormElement>("form");
const code = $<HTMLInputElement>("code");
const pair = $<HTMLButtonElement>("pair");
const unlockButton = $<HTMLButtonElement>("unlock");
const inboxRoot = $("inbox");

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

async function start(): Promise<void> {
  if (!bridge.present) return say("Gruntas", "Open this page from @GruntasBot in Telegram.");
  bridge.post("web_app_ready");
  bridge.post("web_app_expand");
  biometry = await info(bridge).catch(() => null);
  if (!device || !biometry?.available) return say("Not a device", NOT_A_DEVICE);
  const status = await vault.call<{ paired: boolean }>("status");
  paired = status.paired;
  if (paired) return unlock();
  if (!launch.session) return say("Pair this phone", "Run gruntas telegram on a machine you're signed into, and scan the QR it shows.");
  say("Pair this phone", "");
  form.hidden = false;
  code.focus();
}

async function unlock(): Promise<void> {
  unlockButton.hidden = true;
  say("Gruntas", "Unlocking with Face ID…");
  try {
    await vault.unlock(bridge);
    say("Gruntas", "One of your devices. Unlocked.");
  } catch (e) {
    vault.lock();
    say("Locked", `It didn't unlock: ${e instanceof Error ? e.message : String(e)}`);
    unlockButton.hidden = false;
    return;
  }
  const userId = localStorage.getItem(USER_KEY);
  if (!userId || !/^[A-Za-z0-9_-]{1,64}$/.test(userId)) return say("Gruntas", "Unlocked, but this phone doesn't know your account yet: pair it again with gruntas telegram.");
  title.hidden = message.hidden = true;
  inboxRoot.hidden = false;
  inbox?.close();
  inbox = new Inbox({ root: inboxRoot, call: (op, fields, transfer) => vault.call(op, fields, transfer), stepUp: (reason) => approvalSeed(bridge, reason), api: registryOrigin(), userId });
  try {
    await inbox.open(ringOf(location.search));
  } catch (e) {
    title.hidden = message.hidden = false;
    say("Gruntas", `The inbox didn't open: ${e instanceof Error ? e.message : String(e)}`);
  }
}

vault.onLock = () => {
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
lockWhenHidden(document, vault);
document.addEventListener("visibilitychange", () => {
  if (!document.hidden && paired && !unlockButton.hidden) void unlock();
});

// ---------------------------------------------------------------- pairing

function failed(why: string): void {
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
  let seed: Uint8Array | null = null;
  try {
    const served = await relay.read();
    const name = nameApart(device.name, served.names_taken);
    say("Pair this phone", "Allow Face ID for Gruntas, then look at your phone…");
    const made = await newSecret(bridge, biometry);
    seed = made.approvalSeed;
    await vault.call("enroll", { key: made.key });
    const deadline = Date.now() + PAIRING_MS;
    const done = carry(relay, deadline);
    await vault.call("pairBegin", { name, os: device.os, userId: served.user_id, aDevice: served.initiator_device.id, code: typed });
    say("Pair this phone", "Waiting for your terminal to confirm this phone…");
    await done;
    // The approval key, signed by the new device key, for the terminal's second yes to pin.
    const published = await vault.call<{ published: unknown }>("publishApprovalKey", { userId: served.user_id, seed }, [seed.buffer as ArrayBuffer]);
    seed = null;
    await relay.put("approval_key", "approval_key", new TextEncoder().encode(JSON.stringify(published.published))).catch(() => {});
    localStorage.setItem(USER_KEY, served.user_id);
    paired = true;
    say("This phone is paired", `${name} · one of your devices`);
    form.hidden = true;
  } catch (e) {
    failed(e instanceof Error ? e.message : String(e));
  } finally {
    seed?.fill(0);
  }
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
