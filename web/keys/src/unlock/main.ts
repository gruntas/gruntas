// The unlock page (`/unlock`): a top-level key-origin tab, for a browser
// that refuses a passkey prompt in the key frame. One passkey tap, handed to
// the SharedWorker like the frame's; every open key frame hears `unlocked`.
// It asks the browser to keep the key origin's storage, as the frames do (D23).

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
      // Only the reply: the frames' events (unlocked, locked, confirmations) are not this page's.
      const reply = data as { id?: string; ok: boolean; error?: { message: string } };
      if (reply.id !== "unlock") return;
      message.textContent = reply.ok ? "This browser is unlocked. You can close this tab." : `It didn't unlock: ${reply.error?.message ?? ""}`;
      // D23: here, a top-level tab, a browser may ask the person; the key frames ask too.
      if (reply.ok) void navigator.storage?.persist?.().catch(() => false);
      button.disabled = reply.ok;
      (worker as unknown as { close(): void }).close();
    };
    worker.postMessage({ hello: "frame" });
    worker.postMessage({ id: "unlock", op: "unlock", key });
  } catch (e) {
    message.textContent = `It didn't unlock: ${e instanceof Error ? e.message : String(e)}`;
    button.disabled = false;
  }
});
