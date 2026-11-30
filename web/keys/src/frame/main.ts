// The key frame's page script (`/frame`): the frame, wired to this window
// and the key origin's SharedWorker.

import { appOrigin } from "./origin.ts";
import { startFrame, type FrameOptions } from "./frame.ts";

startFrame({
  window: window as unknown as FrameOptions["window"],
  appOrigin: appOrigin(location),
  connectWorker: () => new SharedWorker(new URL("/worker.js", location.origin), { type: "module", name: "gruntas-keys" }).port as unknown as ReturnType<FrameOptions["connectWorker"]>,
});
