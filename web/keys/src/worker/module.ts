// The browser device's module (crates/gruntas-wasm), compiled into the
// script that loads it: the key origin makes no network request
// (`connect-src 'none'`), so the WebAssembly bytes are not fetched but
// carried in the worker's own file, which the release hashes with the rest.

import init, { BrowserDevice } from "gruntas-wasm";
import bytes from "gruntas-wasm-bytes";

let ready: Promise<unknown> | undefined;

export function loadModule(): Promise<unknown> {
  ready ??= init({ module_or_path: bytes });
  return ready;
}

export { registryOrigin } from "./registry.ts";

export { BrowserDevice };
