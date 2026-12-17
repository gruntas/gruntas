// A passkey's credential id as the registry names a browser's restore blob
// (the onboarding-link spec, D11; add_link_wire.json, `blob_put`): unpadded
// base64url. Apart from `passkey.ts`, so the worker and node's tests read it
// without WebAuthn.

export function credentialName(id: Uint8Array): string {
  let s = "";
  for (const b of id) s += String.fromCharCode(b);
  return btoa(s).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}
