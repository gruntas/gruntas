// The key origin's own origin, and the one app origin it answers (D12).
// The site is the same files on `keys.gruntas.com` and, in development, on
// `keys.gruntas.localhost`; it takes its app origin as `app.` of its own
// parent domain, from this baked list and nothing else. Anywhere else the
// frame answers no one.

/** The parent domains the key origin is served under. */
export const DOMAINS = ["gruntas.com", "gruntas.localhost"] as const;

/**
 * The app origin for a key origin at `location`, or null when the key origin
 * is not one it knows. Production is `https` on the default port. In
 * development (`gruntas.localhost`) the scheme and the port are the key
 * origin's own: the app is served beside it, on the same port.
 */
export function appOrigin(location: { protocol: string; hostname: string; port: string }): string | null {
  const { protocol, hostname, port } = location;
  for (const domain of DOMAINS) {
    if (hostname !== `keys.${domain}`) continue;
    if (domain === "gruntas.com") return protocol === "https:" && port === "" ? `https://app.${domain}` : null;
    if (protocol !== "https:" && protocol !== "http:") return null;
    return `${protocol}//app.${domain}${port === "" ? "" : `:${port}`}`;
  }
  return null;
}
