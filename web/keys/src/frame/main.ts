// The key frame's page script (`/frame`): the frame, wired to this window,
// the key origin's SharedWorker and the passkey prompt.

import { PasskeyError, unlockKey } from "../passkey/passkey";
import { appOrigin } from "./origin.ts";
import { startFrame, type FrameOptions } from "./frame.ts";
import { connectWorker } from "./worker.ts";
import { deviceName } from "../pair/pair.ts";

startFrame({
  window: window as unknown as FrameOptions["window"],
  appOrigin: appOrigin(location),
  connectWorker,
  storage: navigator.storage,
  // D25: the name the pairing page would give this browser, for the dashboard's device bar.
  name: deviceName({ userAgent: navigator.userAgent, platform: navigator.platform, uaPlatform: (navigator as unknown as { userAgentData?: { platform?: string } }).userAgentData?.platform, brave: "brave" in navigator }).name,
  // In the frame (`allow="publickey-credentials-get"` on the iframe). Where
  // the browser refuses a passkey prompt in a frame, the answer is `locked`
  // with the key origin's `/unlock` page, which the dashboard opens as a
  // top-level tab from the person's click.
  async unlock() {
    try {
      return { key: await unlockKey() };
    } catch (e) {
      const notPaired = e instanceof PasskeyError && e.reason === "not_paired";
      throw { code: notPaired ? "not_paired" : "locked", message: notPaired ? e.message : `unlock in a tab: ${location.origin}/unlock (${e instanceof Error ? e.message : String(e)})` };
    }
  },
});
