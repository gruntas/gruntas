// The unlock page (`/unlock`): a top-level key-origin tab, for a browser
// that refuses a passkey prompt in the key frame. One passkey tap, handed to
// the SharedWorker like the frame's; every open key frame hears `unlocked`.

import { unlockKey } from "../passkey/passkey";
import { connectWorker } from "../frame/worker.ts";

const message = document.getElementById("message")!;
const button = document.getElementById("unlock") as HTMLButtonElement;

button.addEventListener("click", async () => {
  button.disabled = true;
  try {
    const key = await unlockKey();
    const worker = connectWorker();
    worker.onmessage = ({ data }) => {
      const reply = data as { ok: boolean; error?: { message: string } };
      message.textContent = reply.ok ? "This browser is unlocked. You can close this tab." : `It didn't unlock: ${reply.error?.message ?? ""}`;
      button.disabled = reply.ok;
    };
    worker.postMessage({ hello: "frame" });
    worker.postMessage({ id: "unlock", op: "unlock", key });
  } catch (e) {
    message.textContent = `It didn't unlock: ${e instanceof Error ? e.message : String(e)}`;
    button.disabled = false;
  }
});
