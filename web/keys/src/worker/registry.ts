// The registry's origin, apart from the module so a page can name it without
// carrying the WebAssembly.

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
