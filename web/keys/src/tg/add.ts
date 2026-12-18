// Approving an add from the phone (the onboarding-link spec, D7, R-ONB2-14):
// the Mini App's scan route. Settings' "Scan a new machine's QR" opens
// Telegram's scanner; a new machine's add link opens the same approval as
// the key origin's /add page (`add/add.ts`, whose logic and words this
// reuses), drawn as a Mini App screen, with Face ID as the ceremony: one
// armed tap, a fresh Face ID for the approval seed, and the worker signs
// the `AddMachine` act and seals it with the code to each of the person's
// machines (`add/gate.ts`, which the Mini App's worker answers too).
// Anything else the scanner reads is refused, in one line, and nothing is
// fetched for it.
//
// The scanned link never enters the address bar or history, so there is no
// fragment to clear; it is held by the page's `AddPage` until the add ends.

import type { Bridge } from "./bridge.ts";
import { AddPage, PASSKEY_DIDNT_FINISH, addLinkFromScan, copy, type Copy, type Deps, type View } from "../add/add.ts";
import { registryOrigin } from "../worker/registry.ts";
import { button, closeAfterSuccess, closeApp, done, el, head, screen } from "./ui.ts";

export interface AddDeps {
  root: HTMLElement;
  bridge: Bridge;
  /** The Mini App's worker. */
  call: Deps["call"];
  userId: string;
  /** The account this phone's pairing named, when it kept one. */
  account: string | null;
  /** This phone's approval key's fingerprint, once published: without it no machine can have pinned it. */
  fingerprint: string | null;
  /** A fresh Face ID at the moment of the act, and the approval seed it reads. */
  stepUp(reason: string): Promise<Uint8Array>;
  /** False once a lock overtook the screen. */
  alive(): boolean;
  /** Says one line where the scan was asked. */
  said(line: string): void;
}

export const NOT_AN_ADD_LINK = "That QR isn't a new machine's add link, so nothing was opened.";
export const CANT_SCAN = "This Telegram can't scan: open the add link on the new machine in your browser instead.";

/** The scanner's listeners, while it is open: one pair at a time. */
let scanning: (() => void) | null = null;

/** Telegram's scanner, once: a new machine's add link opens its approval; anything else is refused in one line. */
export function scanToAdd(d: AddDeps): void {
  // A second tap, or a client that never said the scanner closed: the old pair goes before a new one comes.
  scanning?.();
  const stop = () => {
    offRead();
    offClosed();
    if (scanning === stop) scanning = null;
  };
  const offRead = d.bridge.on("qr_text_received", (data) => {
    stop();
    try {
      d.bridge.post("web_app_close_scan_qr_popup");
    } catch {
      // Closed already.
    }
    // A lock overtook the screen that asked: nothing opens behind it.
    if (!d.alive()) return;
    const hash = addLinkFromScan(data.data);
    if (!hash) return d.said(NOT_AN_ADD_LINK);
    void approve(d, hash);
  });
  const offClosed = d.bridge.on("scan_qr_popup_closed", stop);
  scanning = stop;
  try {
    d.bridge.post("web_app_open_scan_qr_popup", { text: "Scan the QR the new machine shows" });
  } catch {
    stop();
    d.said(CANT_SCAN);
  }
}

/** The approval for the link `hash` (`#<route>-<code>-<key>`), as /add shows it, in the Mini App. */
async function approve(d: AddDeps, hash: string): Promise<void> {
  /** The machine asking, for Face ID's reason. */
  let asking = "a machine";
  const page: AddPage = new AddPage({
    call: d.call,
    api: registryOrigin(),
    userId: d.userId,
    account: d.account,
    // The Mini App pairs with its approval key, unless it never got out (no fingerprint): then no machine pinned it.
    approval: false,
    fingerprint: d.fingerprint,
    // A Face ID that comes back after a lock overtook the screen is no approval of it (an unlock's Face ID may answer it).
    stepUp: async () => {
      const seed = await d.stepUp(`Add ${asking} to your machines`);
      if (!d.alive()) {
        seed.fill(0);
        throw new Error("locked");
      }
      return seed;
    },
    clearFragment: () => {},
    show: (v) => {
      if (v.kind === "request") asking = v.name;
      if (!d.alive()) return;
      d.root.replaceChildren(draw(d, page, v));
      if (v.kind === "done") closeAfterSuccess(d.bridge);
    },
  });
  await page.open(hash).catch(() => d.alive() && d.root.replaceChildren(draw(d, page, { kind: "failed", why: "Something went wrong. Scan the QR again." })));
}

export const FACE_ID_DIDNT_FINISH = "Face ID didn't finish, so nothing was added. Scan the QR again.";

/** /add's words where the person is: a phone that scanned a QR, with Face ID, not a browser opening a link with a passkey. */
export function phoneCopy(v: View): Copy {
  const plain = (message: string, title = "Gruntas"): Copy => ({ title, detail: null, message, add: null });
  switch (v.kind) {
    case "bad-link":
      return plain("That QR isn't a whole add link. Scan it again from the new machine.");
    case "unpaired":
      return plain("This phone isn't one of your devices yet.", "Add a machine");
    case "locked":
      return plain("Unlock Gruntas with Face ID to add the machine.");
    case "no-account":
      return plain("This phone doesn't know your account yet: pair it again with gruntas telegram.");
    case "unpinned":
      return plain("This phone's approval key never reached your machines, so they won't take its approval yet. Open the Mini App again to publish it, then pin it on one of your machines with gruntas remote full.");
    case "failed":
      return plain(
        v.why === PASSKEY_DIDNT_FINISH
          ? FACE_ID_DIDNT_FINISH
          : v.why
              .replace("This browser's approval key", "This phone's approval key")
              .replace("Try the link again.", "Scan the QR again.")
              .replace("Open the link again to retry.", "Scan the QR again to retry."),
      );
    default:
      return copy(v);
  }
}

const back = (d: AddDeps) => button("secondary", "Back to the chat", () => closeApp(d.bridge), { id: "back", arm: false });

/** Scan again, from a screen that ended: a refusal said on this screen. */
const again = (d: AddDeps) =>
  button(
    "primary",
    "Scan again",
    () =>
      scanToAdd({
        ...d,
        said: (line) => {
          const m = d.root.querySelector("#message");
          if (m) m.textContent = line;
        },
      }),
    { id: "scan-again", arm: false },
  );

/** A view as a Mini App screen: /add's words, as a phone says them, the Add button behind Face ID. */
function draw(d: AddDeps, page: AddPage, v: View): HTMLElement {
  if (v.kind === "done") return done("Approved", `${v.name} is joining.`);
  const c = phoneCopy(v);
  const content = [...head(null, c.title), c.detail === null ? null : el("p", { cls: "meta", id: "detail" }, c.detail), el("p", { cls: "body", id: "message" }, c.message)].filter((x): x is HTMLElement => x !== null);
  if (c.add === null) {
    if (v.kind === "working" || v.kind === "opening") return screen("add", content, []);
    // Ended or held back: scan the QR again (a new link, or the same one once the trouble passes), or leave.
    const retry = v.kind === "failed" || v.kind === "cancelled" || v.kind === "bad-link";
    return screen("add", content, retry ? [again(d), back(d)] : [back(d)]);
  }
  // Armed with the screen (800 ms, as the page holds it too): a tap the page's clock still holds back waits it out.
  const add = button(
    "primary",
    c.add,
    async () => {
      const left = page.armsIn();
      if (left !== null && left > 0) await new Promise((r) => setTimeout(r, left));
      await page.add();
    },
    { id: "add", faceId: true },
  );
  return screen("add", content, [add, button("secondary", "Cancel", () => page.cancel(), { id: "cancel", arm: false })]);
}
