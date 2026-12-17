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
import { AddPage, addLinkFromScan, copy, type Deps, type View } from "../add/add.ts";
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
  /** A fresh Face ID at the moment of the act, and the approval seed it reads. */
  stepUp(reason: string): Promise<Uint8Array>;
  /** False once a lock overtook the screen. */
  alive(): boolean;
  /** Says one line where the scan was asked. */
  said(line: string): void;
}

export const NOT_AN_ADD_LINK = "That QR isn't a new machine's add link, so nothing was opened.";
export const CANT_SCAN = "This Telegram can't scan: open the add link on the new machine in your browser instead.";

/** Telegram's scanner, once: a new machine's add link opens its approval; anything else is refused in one line. */
export function scanToAdd(d: AddDeps): void {
  const stop = () => {
    offRead();
    offClosed();
  };
  const offRead = d.bridge.on("qr_text_received", (data) => {
    stop();
    try {
      d.bridge.post("web_app_close_scan_qr_popup");
    } catch {
      // Closed already.
    }
    const hash = addLinkFromScan(data.data);
    if (!hash) return d.said(NOT_AN_ADD_LINK);
    void approve(d, hash);
  });
  const offClosed = d.bridge.on("scan_qr_popup_closed", stop);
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
    stepUp: () => d.stepUp(`Add ${asking} to your machines`),
    clearFragment: () => {},
    show: (v) => {
      if (v.kind === "request") asking = v.name;
      if (d.alive()) d.root.replaceChildren(draw(d, page, v));
    },
  });
  await page.open(hash).catch(() => d.alive() && d.root.replaceChildren(draw(d, page, { kind: "failed", why: "Something went wrong. Scan the QR again." })));
}

const back = (d: AddDeps) => button("secondary", "Back to the chat", () => closeApp(d.bridge), { id: "back", arm: false });

/** A view as a Mini App screen: /add's words, the Add button behind Face ID. */
function draw(d: AddDeps, page: AddPage, v: View): HTMLElement {
  const c = copy(v);
  if (v.kind === "done") {
    closeAfterSuccess(d.bridge);
    return done("Approved", `${v.name} is joining.`);
  }
  const content = [...head(null, c.title), c.detail === null ? null : el("p", { cls: "meta", id: "detail" }, c.detail), el("p", { cls: "body", id: "message" }, c.message)].filter((x): x is HTMLElement => x !== null);
  if (c.add === null) return screen("add", content, v.kind === "working" || v.kind === "opening" ? [] : [back(d)]);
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
