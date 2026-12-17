// The Gruntas Mini App, `keys.gruntas.com/tg/` (the Telegram spec, D2, D4,
// D5, D6): the key origin's own page, top-level in Telegram's webview, and
// a paired browser device named "Telegram on iPhone" or "Telegram on
// Android". Since the chat became the interface (the chat-first Telegram
// spec, D1, D10), it has three screens, built from the approved design
// (D19): Confirm, opened from a chat button on one item (`confirm.ts`);
// Settings, opened from the bot's menu (`settings.ts`); and Pairing, here.
// Light and dark follow Telegram's colour scheme.
//
// On open: Telegram is told the page is ready, and asked for its biometric
// store. Telegram Desktop and Web, which have none, are told they can't
// hold keys, and nothing pairs. A paired phone unlocks with one Face ID, no
// tap. An unpaired one, opened from `gruntas telegram`'s QR (the start
// parameter is the pairing session's id), asks for the code, and pairs as
// its eighth character is typed; opened otherwise, Telegram's scanner reads
// the QR for the session. The code goes to the worker alone, never into a
// URL. Agent-written text is drawn with textContent only. Paired, Settings
// scans a new machine's add link and approves it with Face ID (`add.ts`).
//
// Paired, it puts its approval key into the person's `approvalKeys` record
// (D1, D10), as the desktop inbox does (TG10), so `gruntas remote full` on
// any machine lists it to pin; the pairing terminal gets it through the
// pairing too. A put that fails leaves the pairing paired: the next unlock
// asks a second Face ID and tries again (once the registry answers, three
// times at most), until one lands. The person's user id, which the
// registry's paths name, is kept in this origin's localStorage at pairing
// (`assistant/person.ts`): not a secret, and a wrong one opens nothing,
// since every record and answer is checked against the person.

import { Bridge, type BiometryInfo } from "./bridge.ts";
import { approvalSeed, info, newSecret } from "./biometry.ts";
import { deviceFor, launchParams, nameApart, NOT_A_DEVICE } from "./launch.ts";
import { Relay, RelayError } from "./relay.ts";
import { lockWhenHidden, Vault } from "./vault.ts";
import { registryOrigin } from "../worker/registry.ts";
import { PAIRING_MS } from "../worker/pairing.ts";
import { ringOf } from "../inbox/model.ts";
import type { Link } from "../inbox/inbox.ts";
import { emailShaped, remember, remembered } from "../assistant/person.ts";
import { Gruntas, Registry, RegistryError, unhex } from "../assistant/gruntas.ts";
import type { ApprovalRecordPut, SignedRequest } from "gruntas-wasm";
import { openConfirm } from "./confirm.ts";
import { openSettings } from "./settings.ts";
import { scanToAdd } from "./add.ts";
import { button, closeApp, el, head, lockIcon, mono, qrIcon, screen } from "./ui.ts";
import { CODE_LEN, codeOf, schemeOf, sessionFromScan } from "./words.ts";

const root = document.getElementById("app") as HTMLElement;
const bridge = new Bridge(window as never);
const vault = new Vault();
const launch = launchParams(location.hash);
const device = deviceFor(launch.platform);
const ring = ringOf(location.search);

/** A screen in place of whatever showed. */
function show(s: HTMLElement): void {
  root.replaceChildren(s);
}

/** A screen of words: a headline and a line, and an action when there is one. */
function say(heading: string, text: string, actions: HTMLElement[] = []): void {
  show(screen("message", [...head(null, heading), el("p", { cls: "body", id: "message" }, text)], actions));
}

// ------------------------------------------------------------------ theme

/** Light or dark, as Telegram's theme is, and its chrome in the screens' paper. */
function scheme(theme: unknown): void {
  const s = schemeOf(theme) ?? (matchMedia("(prefers-color-scheme: dark)").matches ? "dark" : "light");
  document.documentElement.dataset.scheme = s;
  const paper = s === "dark" ? "#171717" : "#fbfbfa";
  try {
    bridge.post("web_app_set_header_color", { color: paper });
    bridge.post("web_app_set_background_color", { color: paper });
  } catch {
    // Outside Telegram.
  }
}
bridge.on("theme_changed", (d) => scheme(d.theme_params));

let biometry: BiometryInfo | null = null;
let paired = false;
/** A pairing's trouble (its approval key not delivered), said again after an unlock if a lock covered it. */
let outcome: string | null = null;
/** Whether the paired screen says such trouble. */
let troubled = false;
/** The step-up Face ID asked last, which the next waits for. */
let stepping: Promise<void> = Promise.resolve();
/** Counts unlocks and locks: a screen a lock overtook draws nothing. */
let generation = 0;

async function start(): Promise<void> {
  scheme(launch.theme);
  if (!bridge.present) return say("Gruntas", "Open this page from @gruntas_bot in Telegram.");
  bridge.post("web_app_ready");
  bridge.post("web_app_expand");
  biometry = await info(bridge).catch(() => null);
  if (!device || !biometry?.available) return say("Not a device", NOT_A_DEVICE);
  const status = await vault.call<{ paired: boolean }>("status");
  paired = status.paired;
  // A new QR from `gruntas telegram` pairs again even over keys this phone
  // still holds (its token lost, or the device removed): the person ran it.
  if (paired && !launch.session) return unlock();
  const again = paired;
  paired = false;
  pairingScreen(launch.session, again);
}

/** One step-up at a time: each Face ID answers its own act's reason, never two at once. */
function stepUp(reason: string): Promise<Uint8Array> {
  const next = stepping.then(() => approvalSeed(bridge, reason));
  stepping = next.then(
    () => {},
    () => {},
  );
  return next;
}

async function unlock(): Promise<void> {
  const mine = ++generation;
  say("Gruntas", "Unlocking with Face ID…");
  try {
    await vault.unlock(bridge);
  } catch (e) {
    vault.lock();
    return locked(`It didn't unlock: ${e instanceof Error ? e.message : String(e)}`);
  }
  if (mine !== generation) return;
  const person = remembered();
  if (!person) return say("Gruntas", "Unlocked, but this phone doesn't know your account yet: pair it again with gruntas telegram.");
  republish(person.userId, stepUp);
  bindTelegram(person.userId);
  if (outcome) {
    // A pairing's trouble a lock covered, said once.
    const said = outcome;
    outcome = null;
    return say("This phone is paired", said, [button("secondary", "Continue", () => route(person.userId, person.fingerprint, person.pairedAt ?? null), { id: "continue" })]);
  }
  await route(person.userId, person.fingerprint, person.pairedAt ?? null);
}

/**
 * This Telegram account bound to the person (D7, D15), once an unlock:
 * Telegram's launch data, signed by this device, which the registry checks
 * and binds; it replaces an earlier binding, so each open may do it. Until it
 * is bound, the bot treats the person as a stranger and rings nobody. Not
 * waited on: a refusal or a registry that can't be reached is tried again at
 * the next unlock.
 */
let bound = false;
function bindTelegram(userId: string): void {
  if (bound || !launch.initData) return;
  bound = true;
  void (async () => {
    try {
      const signed = await vault.call<SignedRequest>("gruntasBindTelegram", { userId, initData: launch.initData });
      await new Registry(registryOrigin()).send(signed);
    } catch {
      bound = false;
    }
  })();
}

/** The screen the launch asks for: Confirm on a ring's item, else Settings. */
async function route(userId: string, fingerprint: string | null, pairedAt: string | null): Promise<void> {
  const mine = generation;
  const alive = () => mine === generation;
  const link: Link = { call: (op, fields, transfer) => vault.call(op, fields, transfer), api: registryOrigin(), userId };
  const gruntas = new Gruntas(vault, new Registry(registryOrigin()), userId, stepUp);
  try {
    if (ring) await openConfirm({ root, bridge, link, gruntas, stepUp, alive }, ring);
    else {
      // The scan route (onboarding spec R-ONB2-14): a new machine's QR, approved here with Face ID.
      const addMachine = (said: (line: string) => void) => scanToAdd({ root, bridge, call: (op, fields, transfer) => vault.call(op, fields, transfer), userId, account: remembered()?.account ?? null, fingerprint: remembered()?.fingerprint ?? fingerprint, stepUp, alive, said });
      await openSettings({ root, bridge, link, gruntas, alive, addMachine, phone: { name: device?.name ?? "This phone", pairedAt, fingerprint } });
    }
  } catch (e) {
    if (alive()) say("Gruntas", `It didn't open: ${e instanceof Error ? e.message : String(e)}`, [button("secondary", "Back to the chat", () => closeApp(bridge), { id: "back", arm: false })]);
  }
}

function locked(why: string): void {
  show(screen("locked", [...head(null, "Locked"), el("p", { cls: "body", id: "message" }, why)], [button("primary", "Unlock with Face ID", () => unlock(), { id: "unlock", faceId: true, arm: false })]));
}

vault.onLock = () => {
  generation++;
  if (!paired) return;
  locked("Gruntas locked while it was hidden.");
};
// No lock while a pairing runs: the person is at the terminal, and the
// pairing ends on its own ten minutes, or on a failure, which ends it at the
// registry too.
let pairing = false;
lockWhenHidden(document, { lock: () => void (pairing || vault.lock()) });
document.addEventListener("visibilitychange", () => {
  if (!document.hidden && paired && root.querySelector('[data-screen="locked"]')) void unlock();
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
function publishToRecord(userId: string, until: number, pairedAt: string): Promise<void> {
  markUnpublished(userId, 0);
  return publication(async () => {
    try {
      const fingerprint = await putApprovalKey(userId, until);
      localStorage.removeItem(UNPUBLISHED);
      remember({ userId, fingerprint, pairedAt, account: remembered()?.account ?? null });
    } catch {
      // Said on the paired screen, and again after an unlock if a lock covered it.
      const add = (t: string) => (t.includes(NOT_LISTED) ? t : `${t} ${NOT_LISTED}`);
      sayAgain(add(document.getElementById("message")?.textContent ?? ""));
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
      remember({ userId, fingerprint, pairedAt: remembered()?.pairedAt ?? null, account: remembered()?.account ?? null });
    } catch {
      // Kept for the next unlock.
    }
  });
}

// ---------------------------------------------------------------- pairing

/**
 * The pairing screen: eight boxes over one real input (upper case, a paste
 * fills all eight), which pairs by itself on the eighth character, a small
 * spinner in place of the scan row while it runs. "Scan the code instead"
 * opens Telegram's own scanner, for the session `gruntas telegram`'s QR
 * names when the launch carried none.
 */
function pairingScreen(session: string | null, again: boolean): void {
  let current = session;
  const input = el("input", { id: "code" });
  input.setAttribute("inputmode", "text");
  input.setAttribute("autocapitalize", "characters");
  input.setAttribute("autocomplete", "one-time-code");
  input.setAttribute("aria-label", "The code your terminal shows");
  input.spellcheck = false;
  const boxes = Array.from({ length: CODE_LEN }, () => el("span", { cls: "box" }));
  const code = el("div", { cls: "code" }, el("span", { cls: "half" }, ...boxes.slice(0, 4)), el("span", { cls: "dash" }, "–"), el("span", { cls: "half" }, ...boxes.slice(4)), input);
  const draw = () => {
    const v = input.value;
    boxes.forEach((b, i) => {
      b.textContent = v[i] ?? "";
      b.classList.toggle("current", document.activeElement === input && !input.disabled && i === Math.min(v.length, CODE_LEN - 1));
    });
  };
  const scan = button("plain", [qrIcon(), "Scan the code instead"], () => scanQr(), { id: "scan", arm: false });
  scan.classList.add("scan");
  const statusRow = el("div", { cls: "status", id: "status" }, scan);
  const working = (text: string) => statusRow.replaceChildren(el("span", { cls: "spinner", data: { spinner: "" } }), el("span", { id: "status-text" }, text));
  const said = (text: string) => statusRow.replaceChildren(el("span", { id: "status-text", cls: "said" }, text));

  const scanQr = () => {
    try {
      bridge.post("web_app_open_scan_qr_popup", { text: "Scan the QR code gruntas telegram shows" });
    } catch {
      said("This Telegram can't scan: open the QR's link from the camera instead.");
    }
  };
  bridge.on("qr_text_received", (d) => {
    const s = sessionFromScan(d.data);
    if (!s) return;
    current = s;
    try {
      bridge.post("web_app_close_scan_qr_popup");
    } catch {
      // Closed already.
    }
    if (input.value.length === CODE_LEN) void submit();
    else input.focus();
  });

  const submit = async () => {
    if (input.disabled || input.value.length !== CODE_LEN) return;
    // Opened without a session: the QR names it.
    if (!current) return scanQr();
    const typed = input.value;
    input.disabled = true;
    input.blur();
    draw();
    await pairWith(current, typed, working, said);
  };
  input.addEventListener("input", () => {
    const v = codeOf(input.value);
    if (input.value !== v) input.value = v;
    draw();
    if (v.length === CODE_LEN) void submit();
  });
  input.addEventListener("focus", draw);
  input.addEventListener("blur", draw);

  show(
    screen("pairing", [
      ...head(null, "Pair this phone"),
      el("p", { cls: "body lead" }, "Type the code your terminal shows after ", mono("gruntas telegram"), "."),
      again ? el("p", { cls: "meta", id: "message" }, "This phone holds keys already: pairing it again replaces them.") : null,
      code,
      statusRow,
      el("div", { cls: "notice" }, lockIcon(), el("p", {}, "Only pair if you just ran ", mono("gruntas telegram"), " yourself. If not, close this.")),
    ].filter((x): x is HTMLElement => x !== null)),
  );
  draw();
  input.focus();
}

async function pairWith(session: string, typed: string, working: (text: string) => void, said: (text: string) => void): Promise<void> {
  if (!device || !biometry) return;
  const relay = new Relay(registryOrigin(), session);
  pairing = true;
  let acknowledged = false;
  let published: Promise<void> = Promise.resolve();
  working("Checking the code…");
  try {
    const served = await relay.read();
    const name = nameApart(device.name, served.names_taken);
    working("Allow Face ID for Gruntas, then look at your phone…");
    const made = await newSecret(bridge, biometry);
    // The approval seed goes to the worker at once (connect-src 'none'), and
    // the page keeps no copy: the transfer empties it here.
    await vault.call("reset", { key: made.key, approvalSeed: made.approvalSeed }, [made.approvalSeed.buffer as ArrayBuffer]);
    const deadline = Date.now() + PAIRING_MS;
    const done = carry(relay, deadline);
    done.catch(() => {});
    await vault.call("pairBegin", { name, os: device.os, userId: served.user_id, aDevice: served.initiator_device.id, code: typed });
    working("Waiting for your terminal to confirm this phone…");
    const account = await done;
    acknowledged = true;
    const pairedAt = new Date().toISOString();
    // Whose phone it is (its fingerprint once published), and the account the machine named, which an add's request says.
    remember({ userId: served.user_id, fingerprint: null, pairedAt, account });
    paired = true;
    say("This phone is paired", `${name} · one of your devices`, [button("secondary", "Back to the chat", () => closeApp(bridge), { id: "back", arm: false })]);
    // The approval key, signed by the new device key, for the terminal's second yes to pin.
    try {
      const out = await vault.call<{ published: unknown; fingerprint: string }>("publishApprovalKey", { userId: served.user_id });
      remember({ userId: served.user_id, fingerprint: out.fingerprint, pairedAt, account });
      await relay.put("approval_key", "approval_key", new TextEncoder().encode(JSON.stringify(out.published)));
    } catch {
      sayAgain(`${name} · one of your devices. Its approval key didn't reach your terminal: run gruntas remote full there to pin it.`);
    }
    // And into the person's record, for every other machine's gruntas remote full.
    published = publishToRecord(served.user_id, deadline, pairedAt);
  } catch (e) {
    if (!acknowledged) {
      void relay.put("end", "end", new Uint8Array([0])).catch(() => {});
      vault.lock();
      said(`It didn't pair: ${e instanceof Error ? e.message : String(e)}. Its code is used up: run gruntas telegram again for a new one.`);
    }
  }
  // Nor while its approval key goes into the record, which waits on the
  // terminal's yes, until the pairing's ten minutes at most.
  await published;
  if (paired && troubled) outcome = document.getElementById("message")?.textContent ?? null;
  pairing = false;
  // A lock skipped while the pairing ran is not re-armed by any event:
  // hidden still, it locks now.
  if (document.hidden) vault.lock();
}

/** The paired screen's line, said anew. */
function sayAgain(text: string): void {
  const m = document.getElementById("message");
  if (m && document.getElementById("title")?.textContent === "This phone is paired") {
    m.textContent = text;
    troubled = true;
  }
}

/**
 * Carries the worker's pairing messages to the registry and A's back,
 * until the acknowledgement is out and the worker says it paired (resolves,
 * with the account the machine named, held to an email's shape), or the
 * pairing ends (rejects).
 */
function carry(relay: Relay, deadline: number): Promise<string | null> {
  return new Promise((resolve, reject) => {
    const queue: Record<string, unknown>[] = [];
    let busy = false;
    let acked = false;
    let paired: { account: string | null } | null = null;
    const step = async (e: Record<string, unknown>) => {
      if (e.kind === "pairing" && e.state === "failed") throw new Error((e.error as { message?: string })?.message ?? "the pairing failed");
      if (e.kind === "pairing" && e.state === "paired") {
        paired = { account: emailShaped(e.account) ? e.account : null };
        if (acked) resolve(paired.account);
        return;
      }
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
        acked = true;
        if (paired) resolve(paired.account);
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
