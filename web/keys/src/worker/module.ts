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

/**
 * The registry's API origin, which the module puts in every signing input:
 * `api.` of the key origin's parent domain, from the two it is ever served
 * under (D12). Anywhere else, nothing signs.
 */
export function registryOrigin(host: string = location.hostname): string {
  if (host === "keys.gruntas.com") return "https://api.gruntas.com";
  if (host === "keys.gruntas.localhost") return "https://api.gruntas.localhost";
  throw new Error(`the key origin is served from keys.gruntas.com or keys.gruntas.localhost, not ${host}`);
}

export { BrowserDevice };
