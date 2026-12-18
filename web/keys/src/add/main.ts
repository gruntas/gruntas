// The add page, `keys.gruntas.com/add` (the onboarding-link spec, D7 steps
// 3–4, D8): a top-level key-origin tab, never the dashboard's, since a
// hostile registry could change a dashboard page and add a machine of its
// own. Its CSP and network rules are /inbox's: connect-src the registry's
// API alone, and every request signed by the worker as this browser,
// except a first-ever machine's (`first.ts`): no device yet, that browser
// reads, claims and pairs on the person's session, with a custom header.
//
// The logic is `add.ts`; this file draws it. An unpaired browser goes to
// the one seam (`seam.ts`) for a first machine, or is restored from the
// person's synced passkey here (`AddPage.restore`, D11).

import type { Reply } from "gruntas-protocol";
import { connectWorker } from "../frame/worker.ts";
import { restorePasskey, unlockKey, createPasskey } from "../passkey/passkey";
import { approvalSeedFromPasskey, approvalSeedFromPrf } from "../approval/approval.ts";
import { approvalSeedOf, deviceName, publishRestoreBlob } from "../pair/pair.ts";
import { Store } from "../worker/store";
import { registryOrigin } from "../worker/registry.ts";
import { BROWSER_KEY, emailShaped, remember, remembered } from "../assistant/person.ts";
import { AddPage, ARM_MS, copy, readFragment, type View } from "./add.ts";
import { unpaired } from "./seam.ts";
import { FirstMachine, firstCopy, forget, restoreNote, waiting as keptForSignIn, type FirstDeps, type FirstView, type PairingPort } from "./first.ts";

const $ = <T extends HTMLElement>(id: string) => document.getElementById(id) as T;
const title = $("title");
const detail = $("detail");
const message = $("message");
const addButton = $<HTMLButtonElement>("add");
const cancelButton = $<HTMLButtonElement>("cancel");
const unlockButton = $<HTMLButtonElement>("unlock");
const firstButton = $<HTMLButtonElement>("first");
const restoreButton = $<HTMLButtonElement>("restore");
const skipButton = $<HTMLButtonElement>("skip");
const passkeyButton = $<HTMLButtonElement>("passkey");
const signInLink = $<HTMLAnchorElement>("signin");

// ------------------------------------------------------------------ worker

const port = connectWorker() as unknown as { postMessage(m: unknown, transfer?: Transferable[]): void; onmessage: ((e: { data: unknown }) => void) | null };
const waiting = new Map<string, (r: Reply) => void>();
let n = 0;
port.onmessage = ({ data }) => {
  const m = data as Reply & { kind?: string; event?: string };
  if (m.kind === "event") {
    if (m.event === "locked") void page.locked(location.hash);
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

/**
 * The Add button, disabled until `ARM_MS` after it shows, and again whenever
 * the page comes back into view. A timer that fires early (its clock isn't
 * `Date.now`'s) waits out the rest, so the button never stays dead.
 */
function arm(): void {
  clearTimeout(armTimer);
  addButton.disabled = true;
  if (addButton.hidden || document.visibilityState !== "visible") return;
  const wait = (): void => {
    const left = page.armsIn();
    if (left === null) return;
    if (left <= 0) addButton.disabled = false;
    else armTimer = setTimeout(wait, left);
  };
  armTimer = setTimeout(wait, ARM_MS);
}
document.addEventListener("visibilitychange", () => {
  if (firstFlow) return armFirst();
  page.rearm();
  arm();
});
/** The first-machine flow, when this tab came back from its sign-in (B08). */
let firstFlow: FirstMachine | null = null;

function show(v: View): void {
  for (const b of [addButton, cancelButton, unlockButton, firstButton, restoreButton, skipButton, passkeyButton, signInLink]) b.hidden = true;
  const c = copy(v);
  title.textContent = c.title;
  detail.textContent = c.detail ?? "";
  detail.hidden = c.detail === null;
  message.textContent = c.message;
  if (c.add !== null) {
    addButton.textContent = c.add;
    addButton.hidden = cancelButton.hidden = false;
  }
  if (v.kind === "unpaired") firstButton.hidden = restoreButton.hidden = false;
  if (v.kind === "locked") unlockButton.hidden = false;
  arm();
}

const person = remembered(localStorage, BROWSER_KEY);
/** The routes this tab claimed, so a retry after its orders failed sends again (`Deps.claimed`). */
const CLAIMED = "gruntas-add-claimed";
const claimedRoutes = (): string[] => {
  try {
    const r = JSON.parse(sessionStorage.getItem(CLAIMED) ?? "[]") as unknown;
    return Array.isArray(r) ? r.filter((x): x is string => typeof x === "string") : [];
  } catch {
    return [];
  }
};
const claimed = { has: (route: string) => claimedRoutes().includes(route), add: (route: string) => sessionStorage.setItem(CLAIMED, JSON.stringify([...claimedRoutes(), route].slice(-8))) };
const page = new AddPage({
  call,
  api: registryOrigin(),
  userId: person?.userId ?? null,
  account: person?.account ?? null,
  approval: person?.approval === true,
  fingerprint: person?.fingerprint ?? null,
  restore: person?.restore === true,
  claimed,
  stepUp,
  restorePasskey,
  remember: (p) => remember({ userId: p.userId, fingerprint: null, account: p.account, approval: true, restore: p.restore }, localStorage, BROWSER_KEY),
  show,
  clearFragment: () => history.replaceState(null, "", location.pathname + location.search),
});

addButton.addEventListener("click", () => {
  if (firstFlow) {
    if (!addButton.disabled) firstFlow.confirm();
  } else void page.add();
});
cancelButton.addEventListener("click", () => (firstFlow ? firstFlow.cancel() : page.cancel()));
unlockButton.addEventListener("click", async () => {
  unlockButton.disabled = true;
  try {
    await call("unlock", { key: await unlockKey() });
    await page.open(location.hash);
  } catch (e) {
    message.textContent = "It didn't unlock. Try your passkey again.";
  } finally {
    unlockButton.disabled = false;
  }
});
// A first machine's sign-in (B08): this tab's session storage, and the
// registry's fixed addresses, from the key origin's own.
const first: FirstDeps = { storage: sessionStorage, location, api: registryOrigin(), go: (url) => location.assign(url) };
firstButton.addEventListener("click", async () => {
  const fragment = readFragment(location.hash);
  if (fragment) {
    // Out of the address bar before the page leaves: kept in this tab alone.
    history.replaceState(null, "", location.pathname + location.search);
    message.textContent = await unpaired.firstMachine({ fragment, first });
  }
});
restoreButton.addEventListener("click", () => void page.restore(location.hash));
// A restore's seed waits for the click in this page only while it is open.
addEventListener("pagehide", () => page.abandon());

/** The worker's pairing port, for a first machine's browser: this page relays its pairing while one runs (`pairRelay`). */
function pairingPort(): PairingPort {
  const p = connectWorker() as unknown as { postMessage(m: unknown, transfer?: Transferable[]): void; onmessage: ((e: { data: unknown }) => void) | null };
  const answers = new Map<string, (r: Reply) => void>();
  let i = 0;
  const port: PairingPort = {
    call(op, fields = {}, transfer = []) {
      const id = `p${++i}`;
      return new Promise((resolve, reject) => {
        answers.set(id, (r) => (r.ok ? resolve(r.result) : reject(new Error(r.error?.message ?? "the keys refused it"))));
        p.postMessage({ ...fields, op, id }, transfer);
      });
    },
    onEvent: () => {},
  };
  p.onmessage = ({ data }) => {
    const m = data as Record<string, unknown>;
    if (typeof m.id === "string" && answers.has(m.id)) {
      answers.get(m.id)!(m as unknown as Reply);
      answers.delete(m.id);
    } else port.onEvent(m);
  };
  p.postMessage({ hello: "pairing" });
  // Not a relay yet: `FirstMachine` says `pairRelay` once a pairing runs, and `pairUnrelay` at its end.
  return port;
}

let firstArm: ReturnType<typeof setTimeout> | undefined;
/** The consent's button, armed as the Add button is (R-ONB2-13): inert as it shows, and again whenever the page comes back into view. */
function armFirst(): void {
  clearTimeout(firstArm);
  addButton.disabled = true;
  if (addButton.hidden || document.visibilityState !== "visible") return;
  firstArm = setTimeout(() => (addButton.disabled = document.visibilityState !== "visible"), ARM_MS);
}
function showFirst(v: FirstView): void {
  for (const b of [addButton, cancelButton, unlockButton, firstButton, restoreButton, skipButton, passkeyButton, signInLink]) b.hidden = true;
  const c = firstCopy(v);
  title.textContent = c.title;
  detail.textContent = c.detail ?? "";
  detail.hidden = c.detail === null;
  message.textContent = c.message;
  if (v.kind === "consent") {
    addButton.textContent = c.action;
    addButton.hidden = cancelButton.hidden = false;
  }
  armFirst();
  if (v.kind === "passkey") passkeyButton.hidden = skipButton.hidden = false;
  if (v.kind === "sign-in") {
    signInLink.href = v.href;
    signInLink.textContent = c.action;
    signInLink.hidden = false;
  }
}

// Back from the sign-in, with no fragment: the one this tab kept. A page
// opened with a fragment starts afresh: anything kept before is forgotten.
if (location.hash !== "") forget(first);
if (location.hash === "" && keptForSignIn(first)) {
  const me = deviceName({ userAgent: navigator.userAgent, platform: navigator.platform, uaPlatform: (navigator as unknown as { userAgentData?: { platform?: string } }).userAgentData?.platform, brave: "brave" in navigator });
  const relay = pairingPort();
  const flow = (firstFlow = new FirstMachine({
    ...first,
    show: showFirst,
    me,
    port: relay,
    async approver(name) {
      const passkey = await createPasskey(name);
      let prf = passkey.approvalPrf;
      try {
        await relay.call("enroll", { credentialId: passkey.credentialId, key: passkey.key });
        if (!prf) message.textContent = "Use your passkey once more, for the key that approves new machines…";
        const seed = await approvalSeedOf(prf, { fromPrf: approvalSeedFromPrf, fromPasskey: () => approvalSeedFromPasskey(new Uint8Array(passkey.credentialId)) });
        prf = undefined;
        return seed;
      } finally {
        if (prf && prf.byteLength > 0) prf.fill(0);
      }
    },
    async paired(userId, { account, restore }) {
      // And whether it keeps a restore blob, which each add then seals again (D11).
      remember({ userId, fingerprint: null, account: emailShaped(account) ? account : null, approval: true, restore: restore === "sealed" }, localStorage, BROWSER_KEY);
      void navigator.storage?.persist?.().catch(() => false);
      if (restore !== "sealed") return restoreNote(restore, "none");
      // The blob the pairing sealed, kept as /pair keeps it: the worker's signed PUT, on no cookie.
      const api = registryOrigin();
      const outcome = await publishRestoreBlob({
        sign: () => relay.call("restorePublish") as never,
        send: (r) => fetch(api + r.target, { method: r.method, headers: { ...r.headers, "content-type": "application/json" }, body: r.body ?? undefined, credentials: "omit", cache: "no-store", referrerPolicy: "no-referrer" }),
        wait: (ms) => new Promise((done) => setTimeout(done, ms)),
      }).catch(() => "failed" as const);
      return restoreNote(restore, outcome);
    },
  }));
  passkeyButton.addEventListener("click", () => void flow.usePasskey());
  skipButton.addEventListener("click", () => void flow.skip());
  void flow.open().catch(() => show({ kind: "failed", why: "Something went wrong. Open the link again." }));
} else void page.open(location.hash).catch(() => show({ kind: "failed", why: "Something went wrong. Open the link again." }));
