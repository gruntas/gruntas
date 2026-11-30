// The key frame's page script (`/frame`): the frame, wired to this window
// and the key origin's SharedWorker.

import { appOrigin } from "./origin.ts";
import { startFrame, type FrameOptions } from "./frame.ts";
import { connectWorker } from "./worker.ts";

startFrame({
  window: window as unknown as FrameOptions["window"],
  appOrigin: appOrigin(location),
  connectWorker,
});
