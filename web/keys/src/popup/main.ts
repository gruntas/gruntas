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
  // A click with no pointer (detail 0) is Enter or Space on the focused button.
  send.addEventListener("click", (e) => e.isTrusted && controller.send(e.detail === 0));
  send.addEventListener("pointerenter", (e) => e.isTrusted && controller.entered());
  cancel.addEventListener("click", () => controller.cancel());
  window.addEventListener("pagehide", () => controller.closing());
  for (const type of ["focus", "blur", "resize"] as const) window.addEventListener(type, controller.tick);
  document.addEventListener("visibilitychange", controller.tick);
  setInterval(controller.tick, 100);
}
