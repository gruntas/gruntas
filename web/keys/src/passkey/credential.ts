// A passkey's credential id as the registry names a browser's restore blob
// (the onboarding-link spec, D11; add_link_wire.json, `blob_put`): unpadded
// base64url. Apart from `passkey.ts`, so the worker and node's tests read it
// without WebAuthn. `NO_PRF_MESSAGE` lives here for the same reason: the
// restore page's logic says it (D25), and `passkey.ts` re-exports it.

export const NO_PRF_MESSAGE =
  "This passkey can't keep this browser's keys: it doesn't support the PRF extension, which is what seals them. " +
  "Pair again with a passkey provider or security key that supports PRF.";

export function credentialName(id: Uint8Array): string {
  let s = "";
  for (const b of id) s += String.fromCharCode(b);
  return btoa(s).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}
