// The pairing page (`/pair`): a top-level key-origin tab, device B in the
// pairing (D2). It makes no network request and has no opener; the person
// types the code here, never in the dashboard. It creates the passkey, and
// hands the code and the passkey to the SharedWorker, which pairs by way of
// the key frame and the dashboard (`worker/pairing.ts`).
//
// The dashboard opens it with `#user=<id>&machine=<id>`: who is pairing, and
// the machine showing the code (`pair.ts`'s `fromFragment`).

import type { PairingPageEvent, Reply } from "gruntas-protocol";
import { createPasskey } from "../passkey/passkey";
import { connectWorker } from "../frame/worker.ts";
import { cannotPair, deviceName, fromFragment, normalizeCode } from "./pair.ts";
import { BROWSER_KEY, remember } from "../assistant/person.ts";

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

function ask(request: Record<string, unknown>): Promise<Reply> {
  const id = String(++n);
  return new Promise((resolve) => {
    waiting.set(id, resolve);
    port!.postMessage({ ...request, id });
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

function heard(e: PairingPageEvent): void {
  if (e.state === "failed" && "error" in e) {
    message.textContent = `It didn't pair: ${e.error.message}. Its code is used up: run gruntas devices add again for a new one.`;
    idle();
  } else if (e.state === "waiting") message.textContent = "Waiting for the machine to confirm this browser's name and finish…";
  else if (e.state === "paired") {
    // Whose browser it is, for the inbox at /inbox (TG10): not a secret.
    if (link) remember({ userId: link.userId, fingerprint: null }, localStorage, BROWSER_KEY);
    message.textContent = "This browser is paired. You can close this tab.";
    form.hidden = true;
  }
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
  try {
    message.textContent = "Creating this browser's passkey…";
    const passkey = await createPasskey(me.name);
    if (cancelled) return;
    connect();
    // The passkey first: the worker keeps nothing of the pairing until it has it.
    const enrolled = await ask({ op: "enroll", credentialId: passkey.credentialId, key: passkey.key });
    if (!enrolled.ok) throw new Error(enrolled.error.message);
    if (cancelled) return;
    const begun = await ask({ op: "pairBegin", name: me.name, os: me.os, userId: link.userId, aDevice: link.aDevice, code: typed });
    if (!begun.ok) throw new Error(begun.error.message);
  } catch (e) {
    message.textContent = `It didn't pair: ${e instanceof Error ? e.message : String(e)}`;
    idle();
  }
});

cancel.addEventListener("click", async () => {
  cancelled = true;
  if (port) await ask({ op: "pairCancel" });
  message.textContent = "Pairing was cancelled. Run gruntas devices add again for a new code.";
  idle();
});
