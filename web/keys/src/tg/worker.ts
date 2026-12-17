// The Mini App's worker, `/tg-worker.js` (the Telegram spec, D4): a
// dedicated Worker of /tg/'s own, holding this phone's keys in memory while
// the Mini App is open, and nothing on disk but the sealed blob. Locking
// is the page terminating it (`main.ts`): the memory goes with it.
//
// Its own IndexedDB database (`gruntas-telegram`), apart from the browser
// device's, and its own messages, one reply per request by id:
//
//   status · reset {key, approvalSeed} · unlock {key} · pairBegin {name, os, userId,
//   aDevice, code} · pairingMessage {step, message?} · pairCancel ·
//   publishApprovalKey {userId} · approvalKeyPut {userId, record?,
//   recordRevision} · approvalSeedHold {seed} · approvalSeedForget
//
// The approval seed is held here alone (the page transfers it in and keeps
// no copy): from a pairing's `reset`, or a step-up's `approvalSeedHold`,
// until `approvalSeedForget` or the lock, which ends this worker. Each use
// hands the module a copy, which the module wipes.
//
// and the inbox's (TG09, `inbox/gate.ts`): inboxState · inboxSign {target}
// · inboxAdoptDeviceList {entries} · inboxOpenBoard {host, sealed} ·
// inboxOpenAnswer {command, host, sealed, record?} · inboxOpenAssistant
// {userId, record?, recordRevision, notebook?, notebookRevision} ·
// inboxCommand {userId, to, command, seed?}, every command carrying
// `via: "telegram"`; the Gruntas tab's, `assistant/ops.ts` (`gruntas…`);
// and the add page's (onboarding spec R-ONB2-14, `add/gate.ts`): addSign ·
// addState · addAdoptDeviceList · addApprove · addPublish, for the scan
// route's approval (`add.ts`), each approval seed handed in by the page from
// its own Face ID and wiped.
//
// Pairing's outgoing messages and the pairing page's events are pushed as
// `{ kind: "event", event: "pairing", outgoing }` and `{ kind: "pairing", … }`:
// the page carries them to the registry under the pairing session's id,
// since this worker, under `connect-src 'none'`, makes no request.

import type { ErrorCode } from "gruntas-protocol";
import { BrowserDevice, loadModule, registryOrigin } from "../worker/module";
import { KeyError, Keys } from "../worker/keys";
import { Store } from "../worker/store";
import { Pairing, PairingError } from "../worker/pairing.ts";
import { INBOX_OPS, InboxGate, VIA_TELEGRAM } from "../inbox/gate.ts";
import { gruntasOp } from "../assistant/ops.ts";
import { ADD_OPS, AddError, AddGate } from "../add/gate.ts";

/** The Mini App's enrollment names no passkey: its key comes from Telegram's biometric token. */
const TOKEN_CREDENTIAL = new TextEncoder().encode("telegram-biometric-token");

const post = (m: unknown) => (self as unknown as Worker).postMessage(m);

function failure(e: unknown): { code: ErrorCode; message: string } {
  if (e instanceof KeyError || e instanceof PairingError || e instanceof AddError) return { code: e.code, message: e.message };
  const message = e instanceof Error ? e.message : String(e);
  return { code: message.includes("not paired") ? "not_paired" : "refused", message };
}

const keys: Promise<Keys> = (async () => {
  await loadModule();
  const origin = registryOrigin();
  return new Keys(await Store.open("gruntas-telegram"), () => new BrowserDevice(origin), Date.now, () => post({ kind: "event", event: "locked" }), false);
})();

let pairing: Pairing | undefined;
let inbox: InboxGate | undefined;
let add: AddGate | undefined;
/** The approval seed (a pairing's one Face ID, or a step-up's), until the page says it is done with it. */
let approvalSeed: Uint8Array | null = null;
function forgetSeed(): void {
  approvalSeed?.fill(0);
  approvalSeed = null;
}
/** `use` given a copy of the held seed, wiped after (the module wipes it too). */
async function withSeed<T>(use: (seed: Uint8Array) => Promise<T>): Promise<T> {
  const seed = approvalSeed!.slice();
  try {
    return await use(seed);
  } finally {
    seed.fill(0);
  }
}
const pairingOf = (k: Keys) =>
  (pairing ??= new Pairing({
    keys: k,
    outgoing(outgoing) {
      post({ kind: "event", event: "pairing", outgoing });
      return true;
    },
    page: (event) => post(event),
    paired: () => {},
    failure,
  }));

type Incoming = { id?: unknown; op?: unknown; [field: string]: unknown };
const text = (v: unknown): v is string => typeof v === "string";

async function answer(k: Keys, m: Incoming): Promise<unknown> {
  switch (m.op) {
    case "status":
      return k.status();
    case "reset": {
      // A pairing's start: whatever this phone held before is wiped (the
      // person ran gruntas telegram and typed its code), the new key enrolled,
      // and the approval seed kept here until the device can publish it.
      const seed = m.approvalSeed;
      if (!(seed instanceof Uint8Array) || seed.length !== 32) throw new KeyError("bad_request", "reset takes the unlock key and the approval seed");
      forgetSeed();
      try {
        await k.forgetAll();
        const status = await k.enroll(TOKEN_CREDENTIAL, m.key);
        approvalSeed = seed;
        return status;
      } catch (e) {
        seed.fill(0);
        throw e;
      }
    }
    case "unlock":
      return k.unlockWith(m.key);
    case "pairBegin":
      // The approval key the reset holds rides in the pairing, for the
      // machine pairing this phone to pin (onboarding spec D9).
      return pairingOf(k).begin({ ...m, ...(approvalSeed ? { approvalSeed: approvalSeed.slice() } : {}) } as never);
    case "pairingMessage":
      return pairingOf(k).incoming(m as never);
    case "pairCancel":
      return pairingOf(k).cancel();
    case "publishApprovalKey": {
      // The approval key, signed by the new device key, for the pairing terminal's second yes.
      const { userId } = m;
      if (!text(userId) || !approvalSeed) throw new KeyError("bad_request", "publishApprovalKey takes a user, after a pairing's reset");
      return withSeed((seed) => k.use((d) => d.publishApprovalKey(userId, seed)));
    }
    case "approvalKeyPut": {
      // The approval key put into the person's approvalKeys record, where
      // `gruntas remote full` on any machine lists it (D1, D10).
      const { userId, record, recordRevision } = m;
      if (!text(userId) || !(record === null || record === undefined || record instanceof Uint8Array) || typeof recordRevision !== "number" || !approvalSeed)
        throw new KeyError("bad_request", "approvalKeyPut takes a user and the record with its revision, with an approval seed held");
      return withSeed((seed) => k.use((d) => d.approvalKeyPut(userId, seed, record ?? undefined, recordRevision, Date.now())));
    }
    case "approvalSeedHold": {
      // A step-up's seed, from its own Face ID, held for a retried publication.
      const { seed } = m;
      if (!(seed instanceof Uint8Array) || seed.length !== 32) {
        if (seed instanceof Uint8Array) seed.fill(0);
        throw new KeyError("bad_request", "approvalSeedHold takes the approval seed");
      }
      forgetSeed();
      approvalSeed = seed;
      return {};
    }
    case "approvalSeedForget":
      forgetSeed();
      return {};
    default: {
      if ((INBOX_OPS as readonly unknown[]).includes(m.op)) return (inbox ??= new InboxGate(k, VIA_TELEGRAM)).answer(m);
      if ((ADD_OPS as readonly unknown[]).includes(m.op)) return (add ??= new AddGate(k)).answer(m);
      const tab = gruntasOp(k, m);
      if (tab) return tab;
      throw new KeyError("refused", `${String(m.op)} is not an operation the Mini App's worker has`);
    }
  }
}

self.onmessage = async (event: MessageEvent) => {
  const m = (event.data ?? {}) as Incoming;
  const id = text(m.id) ? m.id : "";
  try {
    post({ id, ok: true, result: await answer(await keys, m) });
  } catch (e) {
    post({ id, ok: false, error: failure(e) });
  }
};
