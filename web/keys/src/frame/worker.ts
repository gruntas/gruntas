// A port to the key origin's SharedWorker, for the frame and the popup.
// The site requires Trusted Types (`require-trusted-types-for 'script'`),
// under which a worker's URL must be a TrustedScriptURL; the one policy the
// headers allow (`trusted-types keys-worker`) makes exactly one: the
// worker's own path.

import type { Port } from "./frame.ts";

export const WORKER_PATH = "/worker.js";

interface TrustedTypes {
  createPolicy(name: string, rules: { createScriptURL(url: string): string }): { createScriptURL(url: string): unknown };
}

let policy: { createScriptURL(url: string): unknown } | null = null;

export function connectWorker(): Port {
  const tt = (globalThis as { trustedTypes?: TrustedTypes }).trustedTypes;
  if (tt && policy === null)
    policy = tt.createPolicy("keys-worker", {
      createScriptURL(url) {
        if (url !== WORKER_PATH) throw new TypeError(`${url} is not the key origin's worker`);
        return url;
      },
    });
  const url = policy ? policy.createScriptURL(WORKER_PATH) : WORKER_PATH;
  return new SharedWorker(url as string, { type: "module", name: "gruntas-keys" }).port as unknown as Port;
}
