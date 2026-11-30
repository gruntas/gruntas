// The confirmation popup's page script (`/confirm`): the controller, wired
// to this window, its two buttons and the key origin's SharedWorker. Every
// label is `textContent`; the page has no other way to write markup.

import { startPopup } from "./popup.ts";
import { connectWorker } from "../frame/worker.ts";

const heading = document.getElementById("heading")!;
const details = document.getElementById("details")!;
const send = document.getElementById("send") as HTMLButtonElement;
const cancel = document.getElementById("cancel") as HTMLButtonElement;

const controller = startPopup({
  top: window.top === window,
  hash: location.hash,
  now: () => performance.now(),
  connectWorker,
  window: () => ({ visible: document.visibilityState === "visible", focused: document.hasFocus(), width: window.innerWidth, height: window.innerHeight }),
  show(lines) {
    if ("done" in lines) {
      heading.textContent = lines.done;
      details.replaceChildren();
      send.hidden = cancel.hidden = true;
      return;
    }
    heading.textContent = lines.heading;
    details.replaceChildren(
      ...lines.details.map((d) => {
        const p = document.createElement("p");
        p.textContent = d;
        return p;
      }),
    );
  },
  setArmed: (armed) => void (send.disabled = !armed),
  close: () => window.close(),
});

if (controller) {
  // Before anything else sees it: a click or a key while Send is not yet armed restarts the wait.
  window.addEventListener("pointerdown", controller.input, true);
  window.addEventListener("keydown", controller.input, true);
  // A click with no pointer (detail 0) is Enter or Space on the focused
  // button; a touch's click is ignored, since a touch sends by holding.
  let touch = false;
  send.addEventListener("click", (e) => e.isTrusted && (e.detail === 0 ? controller.send("keyboard") : !touch && controller.send("pointer")));
  send.addEventListener("pointermove", (e) => e.isTrusted && e.pointerType !== "touch" && controller.moved(Math.hypot(e.movementX, e.movementY)));
  let downAt: number | null = null;
  send.addEventListener("pointerdown", (e) => {
    touch = e.pointerType === "touch";
    downAt = e.isTrusted && touch ? performance.now() : null;
  });
  send.addEventListener("pointerup", (e) => {
    if (e.isTrusted && downAt !== null && e.pointerType === "touch") controller.held(performance.now() - downAt);
    downAt = null;
  });
  send.addEventListener("pointercancel", () => void (downAt = null));
  send.addEventListener("contextmenu", (e) => e.preventDefault());
  cancel.addEventListener("click", () => controller.cancel());
  window.addEventListener("pagehide", () => controller.closing());
  for (const type of ["focus", "blur", "resize"] as const) window.addEventListener(type, controller.tick);
  document.addEventListener("visibilitychange", controller.tick);
  setInterval(controller.tick, 100);
}
