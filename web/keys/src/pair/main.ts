// The pairing page (`/pair`): a top-level key-origin tab, device B in the
// pairing (D2). It has no opener, and makes one network request: once
// paired, the PUT of this browser's restore blob (below); the person
// types the code here, never in the dashboard. It creates the passkey, and
// hands the code and the passkey to the SharedWorker, which pairs by way of
// the key frame and the dashboard (`worker/pairing.ts`).
//
// The dashboard opens it with `#user=<id>&machine=<id>`: who is pairing, and
// the machine showing the code (`pair.ts`'s `fromFragment`).
//
// When no code is waiting (D24: no pairing was open, or the one joined had
// ended), it says so, and asks the dashboard every 3 s, for up to 10 minutes,
// whether one has opened; when one does, it asks for that pairing's code, on
// the machine the dashboard names, with no reload. Once paired, and here
// where a browser may ask the person, it asks to keep its storage (D23).
//
// The pairing carries this browser's approval key (onboarding spec D9): the
// passkey's PRF under the approval salt, at its creation where the
// authenticator gives it, else in a prompt of its own, becomes the seed the
// worker hands the module, whose fingerprint the machine pairing this
// browser pins. Only that key ever approves a new machine from here. The
// module carries it only to a machine that says it reads one (its SPAKE2
// message); a machine on an older CLI pairs this browser without it.
//
// The same seed seals this browser's restore blob (the onboarding-link spec,
// D11): once paired, the page sends the worker's signed PUT of it, so a
// fresh browser with the synced passkey can be this one again; under lock
// mode the pairing machine says so, the module seals none, and nothing is
// sent.

import type { PairingPageEvent, Reply } from "gruntas-protocol";
import { createPasskey } from "../passkey/passkey";
import { connectWorker } from "../frame/worker.ts";
import { ApprovalUnfinished, approvalSeedOf, cannotPair, watch, deviceName, fromFragment, normalizeCode, pairedMessage, publishRestoreBlob, type RestoreBlob } from "./pair.ts";
import { registryOrigin } from "../worker/registry.ts";
import { BROWSER_KEY, remember } from "../assistant/person.ts";
import { approvalSeedFromPasskey, approvalSeedFromPrf } from "../approval/approval.ts";

const $ = <T extends HTMLElement>(id: string) => document.getElementById(id) as T;
const message = $("message");
const form = $<HTMLFormElement>("form");
const code = $<HTMLInputElement>("code");
const pair = $<HTMLButtonElement>("pair");
const cancel = $<HTMLButtonElement>("cancel");

const env = { userAgent: navigator.userAgent, platform: navigator.platform, uaPlatform: (navigator as unknown as { userAgentData?: { platform?: string } }).userAgentData?.platform, brave: "brave" in navigator };
const me = deviceName(env);
$("name").textContent = `This browser will be named “${me.name}”, with a number if you have another by that name.`;

function stop(why: string): void {
  message.textContent = why;
  form.hidden = true;
}

const link = fromFragment(location.hash);
// Pairing is only offered to a window the dashboard left no handle on.
const refusal =
  window.opener !== null
    ? "This page was opened with a link back to the page that opened it, so it won't pair. Open it again from Settings → Devices."
    : await cannotPair({ SharedWorker: window.SharedWorker, PublicKeyCredential: window.PublicKeyCredential, credentials: navigator.credentials });
if (refusal) stop(refusal);
else if (!link) stop("This page needs the link from the dashboard's Settings → Devices, which names you and the machine showing the code.");

let port: ReturnType<typeof connectWorker> | null = null;
const waiting = new Map<string, (r: Reply) => void>();
let n = 0;
let cancelled = false;
/** Stops the `pairCheck`s while no code is waiting; undefined when none run. */
let watching: (() => void) | undefined;

function ask(request: Record<string, unknown>, transfer: Transferable[] = []): Promise<Reply> {
  const id = String(++n);
  return new Promise((resolve) => {
    waiting.set(id, resolve);
    port!.postMessage({ ...request, id }, transfer);
  });
}

function connect(): void {
  if (port) return;
  port = connectWorker();
  port.onmessage = ({ data }) => {
    const m = data as Reply | PairingPageEvent;
    if ("kind" in m && m.kind === "pairing") return heard(m);
    const reply = m as Reply;
    waiting.get(reply.id)?.(reply);
    waiting.delete(reply.id);
  };
  port.postMessage({ hello: "pairing" });
}

function command(words: string, line: string): void {
  const c = document.createElement("code");
  c.textContent = line;
  message.replaceChildren(words, c);
}

/** D24: no code is waiting; the page asks until one is, then asks for it. */
function noCode(): void {
  command("No code is waiting. On one of your machines, run: ", "gruntas devices add");
  form.hidden = true;
  idle();
  stopWatching();
  watching = watch(
    () => void ask({ op: "pairCheck" }),
    () => {
      watching = undefined;
      command("Still no code. Run this on one of your machines, then open this page again from Settings → Devices: ", "gruntas devices add");
    },
  );
}

function stopWatching(): void {
  watching?.();
  watching = undefined;
}

function heard(e: PairingPageEvent): void {
  if (e.state === "none") noCode();
  else if (e.state === "open") {
    if (watching === undefined || !link) return;
    stopWatching();
    link.aDevice = e.machine;
    message.textContent = "A code is waiting: type the code your machine shows.";
    form.hidden = false;
    code.focus();
  } else if (e.state === "failed" && "error" in e) {
    message.textContent = `It didn't pair: ${e.error.message}. Its code is used up: run gruntas devices add again for a new one.`;
    idle();
  } else if (e.state === "waiting") message.textContent = "Waiting for the machine to confirm this browser's name and finish…";
  else if (e.state === "paired") {
    // Whose browser it is, for the inbox at /inbox (TG10): not a secret.
    // And the account it joined, as the machine named it inside the pairing:
    // what /add asks to add a machine to (R-ONB2-13).
    // And whether it keeps a restore blob, which each add then seals again (D11).
    if (link) remember({ userId: link.userId, fingerprint: null, account: typeof e.account === "string" ? e.account : null, approval: e.approval === true, restore: e.restore === "sealed" }, localStorage, BROWSER_KEY);
    message.textContent = e.restore === "sealed" ? "This browser is paired. Saving what your passkey restores it from…" : pairedMessage(e.restore, "none");
    form.hidden = true;
    void navigator.storage?.persist?.().catch(() => false);
    if (e.restore === "sealed") void publish(e.restore);
  }
}

/** The restore blob kept (D11), and the page says how it went. */
/** Whether this tab's passkey can be found without its id (`credProps.rk`), as its creation said; null: unsaid. */
let discoverable: boolean | null = null;

async function publish(restore: RestoreBlob): Promise<void> {
  const api = registryOrigin();
  const outcome = await publishRestoreBlob({
    async sign() {
      const r = await ask({ op: "restorePublish" });
      if (!r.ok) throw new Error(r.error.message);
      return r.result as never;
    },
    send: (r) => fetch(api + r.target, { method: r.method, headers: { ...r.headers, "content-type": "application/json" }, body: r.body ?? undefined, credentials: "omit", cache: "no-store", referrerPolicy: "no-referrer" }),
    wait: (ms) => new Promise((done) => setTimeout(done, ms)),
  }).catch(() => "failed" as const);
  message.textContent = pairedMessage(restore, outcome, discoverable);
}

function idle(): void {
  pair.disabled = false;
  code.disabled = false;
  cancel.hidden = true;
}

form.addEventListener("submit", async (event) => {
  event.preventDefault();
  if (!link || pair.disabled) return;
  const typed = normalizeCode(code.value);
  code.value = "";
  if (typed === "") return;
  pair.disabled = code.disabled = true;
  cancel.hidden = false;
  cancelled = false;
  // The approval key's PRF output, when the passkey gave it at creation:
  // wiped on every way out, the early ones included.
  let approvalPrf: Uint8Array<ArrayBuffer> | undefined;
  try {
    message.textContent = "Creating this browser's passkey…";
    const passkey = await createPasskey(me.name);
    discoverable = passkey.discoverable;
    approvalPrf = passkey.approvalPrf;
    if (cancelled) return;
    connect();
    // The passkey first: the worker keeps nothing of the pairing until it has it.
    const enrolled = await ask({ op: "enroll", credentialId: passkey.credentialId, key: passkey.key });
    if (!enrolled.ok) throw new Error(enrolled.error.message);
    if (cancelled) return;
    if (!passkey.approvalPrf) message.textContent = "Use your passkey once more, for the key that approves new machines…";
    const approvalSeed = await approvalSeedOf(approvalPrf, { fromPrf: approvalSeedFromPrf, fromPasskey: () => approvalSeedFromPasskey(new Uint8Array(passkey.credentialId)) });
    if (cancelled) {
      approvalSeed.fill(0);
      return;
    }
    const begun = await ask({ op: "pairBegin", name: me.name, os: me.os, userId: link.userId, aDevice: link.aDevice, code: typed, approvalSeed }, [approvalSeed.buffer as ArrayBuffer]);
    if (!begun.ok) throw new Error(begun.error.message);
  } catch (e) {
    message.textContent = e instanceof ApprovalUnfinished ? e.message : `It didn't pair: ${e instanceof Error ? e.message : String(e)}`;
    idle();
  } finally {
    if (approvalPrf && approvalPrf.byteLength > 0) approvalPrf.fill(0);
  }
});

cancel.addEventListener("click", async () => {
  cancelled = true;
  if (port) await ask({ op: "pairCancel" });
  message.textContent = "Pairing was cancelled. Run gruntas devices add again for a new code.";
  idle();
});
