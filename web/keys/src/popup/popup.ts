// The confirmation popup (D5, BRD-4): a top-level key-origin window the
// dashboard opens from the person's click, at `/confirm#<request id>`. It
// asks the SharedWorker for the staged command and shows what the key
// origin built from data it verified; Send signs it, Cancel or closing the
// window refuses it. The dashboard sent only the id.
//
// What keeps it the person's: it arms only as the top window (the page is
// served with `frame-ancestors 'none'` and COOP `same-origin` as well), Send
// arms only once the window is a usable size and has been visible and
// focused for a moment with no click or key in that time, and Send then
// takes a key, a click from a mouse or pen that moved over it after it
// armed, or a touch held on it (so a dashboard that opens it under a pointer
// already clicking or tapping gets nothing); every label is set as text,
// never HTML.

import type { ConfirmationView, PopupReply, PopupRequest } from "../../../../crates/gruntas-wasm/ts/protocol.ts";
import type { Port } from "../frame/frame.ts";
import { visible } from "./confirmations.ts";

/** The request id in the popup's URL fragment, or null. */
export function requestIdFrom(hash: string): string | null {
  if (!hash.startsWith("#")) return null;
  let id: string;
  try {
    id = decodeURIComponent(hash.slice(1));
  } catch {
    return null;
  }
  return /^[0-9a-f]{32}$/.test(id) ? id : null;
}

/** The popup's lines, as text: a heading, then what is sent. */
export function describe(view: ConfirmationView): { heading: string; details: string[] } {
  const machine = view.target.os ? `${view.target.name} (${view.target.os})` : view.target.name;
  const session = view.session ? (view.session.summary ? `${view.session.summary} session` : `session ${view.session.id}`) : null;
  const where = session ? `${machine} · ${session}` : machine;
  switch (view.action) {
    case "message":
      return { heading: `Send to ${where}`, details: [visible(view.text ?? "")] };
    case "interrupt":
      return { heading: `Interrupt ${where}`, details: ["The agent stops what it is doing."] };
    case "decide": {
      const decision = view.decision?.title ?? `decision ${view.decision?.id ?? ""}`;
      const choice = view.choice === undefined ? "" : "text" in view.choice ? visible(view.choice.text) : view.choice.label ? `${view.choice.option}: ${view.choice.label}` : `option ${view.choice.option}`;
      return { heading: `Answer on ${machine}`, details: [decision, choice] };
    }
  }
}

/** How long the window is visible and focused before Send arms. */
export const ARM_AFTER_MS = 800;
/** The smallest window Send arms in: one the person can read. */
export const MIN_SIZE = { width: 320, height: 200 } as const;

/** Whether Send is armed: re-armed from zero whenever the window is hidden, blurred or too small. */
export class Arming {
  private since: number | null = null;
  private readonly now: () => number;
  constructor(now: () => number) {
    this.now = now;
  }

  /** The window as it is now. */
  observe(w: { visible: boolean; focused: boolean; width: number; height: number }): void {
    const ok = w.visible && w.focused && w.width >= MIN_SIZE.width && w.height >= MIN_SIZE.height;
    if (!ok) this.since = null;
    else if (this.since === null) this.since = this.now();
  }

  /** A click or a key before Send armed: start over. */
  input(): void {
    if (!this.armed) this.since = null;
  }

  get armed(): boolean {
    return this.since !== null && this.now() - this.since >= ARM_AFTER_MS;
  }
}

export interface PopupPage {
  /** Whether this window is the top window. */
  top: boolean;
  hash: string;
  now(): number;
  connectWorker(): Port;
  window(): { visible: boolean; focused: boolean; width: number; height: number };
  show(lines: { heading: string; details: string[] } | { done: string }): void;
  /** Send is armed (or not): the page enables its button. */
  setArmed(armed: boolean): void;
  close(): void;
}

/** The popup's controller: returns `send`, `cancel` and `closing`, for the page's button and window events. */
/** How far a mouse or a pen moves over Send, once it armed, before a click on it counts. */
export const MOVE_PX = 8;
/** How long a touch holds Send, pressed after it armed, to send. */
export const HOLD_MS = 500;

export type SendBy = "keyboard" | "pointer" | "hold";

export function startPopup(page: PopupPage): { send(by: SendBy): void; cancel(): void; closing(): void; tick(): void; input(): void; moved(px: number): void; held(ms: number): void } | null {
  const requestId = requestIdFrom(page.hash);
  if (!page.top || requestId === null) {
    page.show({ done: "There is nothing to confirm here." });
    return null;
  }
  const worker = page.connectWorker();
  const arming = new Arming(page.now);
  let view: ConfirmationView | null = null;
  let answered = false;
  // A pointer that was already over Send when it armed has not chosen it: a
  // click counts once a mouse or pen has moved over Send since it armed. A
  // touch has no hover, so it holds Send instead, pressed after it armed.
  let travelled = 0;
  let pressedArmed = false;
  let next = 0;
  const ask = (op: PopupRequest["op"]): void => worker.postMessage({ id: String(next++), op, requestId } satisfies PopupRequest);

  worker.onmessage = ({ data }) => {
    const reply = data as PopupReply;
    if (!reply.ok) {
      answered = true;
      page.show({ done: reply.error.code === "locked" ? "The keys are locked. Unlock in Gruntas and send it again." : "This confirmation is over. Send it again from Gruntas." });
      return;
    }
    if (reply.op === "pending") {
      view = reply.result;
      page.show(describe(view));
      tick();
      return;
    }
    answered = true;
    page.show({ done: reply.result.kind === "confirmed" ? "Sent." : "Cancelled." });
    page.close();
  };
  worker.postMessage({ hello: "popup" });
  ask("pending");

  const tick = (): void => {
    arming.observe(page.window());
    if (!arming.armed) travelled = 0;
    page.setArmed(view !== null && !answered && arming.armed);
  };
  return {
    tick,
    input() {
      pressedArmed = arming.armed;
      arming.input();
      tick();
    },
    moved(px) {
      tick();
      if (arming.armed) travelled += px;
    },
    held(ms) {
      tick();
      if (pressedArmed && ms >= HOLD_MS) this.send("hold");
    },
    send(by) {
      tick();
      const chosen = by === "keyboard" || (by === "pointer" && travelled > MOVE_PX) || (by === "hold" && pressedArmed);
      if (view === null || answered || !arming.armed || !chosen) return;
      answered = true;
      page.setArmed(false);
      ask("confirm");
    },
    cancel() {
      if (answered) return;
      answered = true;
      ask("decline");
    },
    // Closing the window is Cancel, and so is reloading it. A popup that
    // never answers lapses at `expiresAt` as well.
    closing() {
      if (answered) return;
      answered = true;
      ask("decline");
    },
  };
}
