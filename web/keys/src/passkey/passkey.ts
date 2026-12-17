// The passkey, in a key-origin document (D6, BRD-5). WebAuthn runs only in a
// window, never in the SharedWorker: the pairing page creates the passkey,
// and the key frame (or a top-level key-origin tab, where the browser
// refuses a prompt in a frame) asks for it to unlock. Either way the PRF
// output stays inside this file: it becomes a non-extractable AES-GCM key at
// once, and only that key goes to the worker, which uses it to unwrap the
// rest key (`worker/store.ts`) and for nothing else. That key opens the
// rest key whenever it is presented, so a page holds it only for the one
// message that carries it, and never keeps or forwards it.
//
// User verification is required, both at pairing and at every unlock: an
// authenticator's PRF output differs with and without it, so a mix would
// lock the person out, and presence alone should not open the keys.
//
// The relying party is the key origin's own host (`keys.gruntas.com`, or
// `keys.gruntas.localhost` in development), and the PRF input is the one
// fixed salt every browser device uses. A passkey without PRF cannot seal
// anything, so pairing refuses it, and says why.

import { LABEL, Store } from "../worker/store";
import { APPROVAL_PRF_SALT, approvalSeedFromPrf } from "../approval/approval";

/** The PRF input, the same for every browser device (D6). */
export const PRF_SALT = new TextEncoder().encode(LABEL);

export type PasskeyFailure = "no_prf" | "unsupported" | "not_paired" | "cancelled";

export class PasskeyError extends Error {
  constructor(
    readonly reason: PasskeyFailure,
    message: string,
  ) {
    super(message);
  }
}

export const NO_PRF_MESSAGE =
  "This passkey can't keep this browser's keys: it doesn't support the PRF extension, which is what seals them. " +
  "Pair again with a passkey provider or security key that supports PRF.";

function random(n: number): Uint8Array<ArrayBuffer> {
  return crypto.getRandomValues(new Uint8Array(n));
}

/**
 * The key the worker unwraps the rest key with, from the PRF output, which is
 * wiped. Only pairing's may also wrap (`wrapKey`); an unlock's only unwraps.
 */
export async function passkeyKey(prf: ArrayBuffer, uses: KeyUsage[] = ["unwrapKey"]): Promise<CryptoKey> {
  try {
    const ikm = await crypto.subtle.importKey("raw", prf, "HKDF", false, ["deriveKey"]);
    return await crypto.subtle.deriveKey(
      { name: "HKDF", hash: "SHA-256", salt: new Uint8Array(), info: new TextEncoder().encode(`${LABEL} passkey`) },
      ikm,
      { name: "AES-GCM", length: 256 },
      false,
      uses,
    );
  } finally {
    new Uint8Array(prf).fill(0);
  }
}

function supported(): void {
  if (typeof PublicKeyCredential === "undefined" || !navigator.credentials) throw new PasskeyError("unsupported", "This browser has no passkeys, so it can't be paired as a device.");
}

async function prfOutput(credentialId: Uint8Array<ArrayBuffer>): Promise<ArrayBuffer> {
  let credential: Credential | null;
  try {
    credential = await navigator.credentials.get({
      publicKey: {
        challenge: random(32),
        rpId: location.hostname,
        allowCredentials: [{ type: "public-key", id: credentialId }],
        userVerification: "required",
        extensions: { prf: { eval: { first: PRF_SALT } } },
      },
    });
  } catch (e) {
    throw new PasskeyError("cancelled", `The passkey prompt ended without a passkey: ${String(e)}`);
  }
  const first = (credential as PublicKeyCredential | null)?.getClientExtensionResults().prf?.results?.first;
  if (!first) throw new PasskeyError("no_prf", NO_PRF_MESSAGE);
  return copy(first);
}

function copy(b: BufferSource): ArrayBuffer {
  const view = b instanceof ArrayBuffer ? new Uint8Array(b) : new Uint8Array(b.buffer, b.byteOffset, b.byteLength);
  return view.slice().buffer;
}

/**
 * Creates this browser's passkey, at pairing, and returns what the worker's
 * `enroll` takes. Refused, with `NO_PRF_MESSAGE`, when the passkey has no PRF.
 * Where the authenticator evaluates the PRF at creation it also asks for the
 * approval salt's output (`approvalPrf`, the caller's to wipe), so the
 * pairing can carry the approval key without a second prompt; where it
 * gives none, the caller asks for it in a ceremony of its own.
 */
export async function createPasskey(name: string): Promise<{ credentialId: Uint8Array; key: CryptoKey; approvalPrf?: Uint8Array<ArrayBuffer>; discoverable: boolean | null }> {
  supported();
  let credential: Credential | null;
  try {
    credential = await navigator.credentials.create({
      publicKey: {
        rp: { id: location.hostname, name: "Gruntas keys" },
        user: { id: random(16), name, displayName: name },
        challenge: random(32),
        pubKeyCredParams: [
          { type: "public-key", alg: -8 },
          { type: "public-key", alg: -7 },
          { type: "public-key", alg: -257 },
        ],
        // Discoverable where the authenticator can: a fresh browser's
        // restore (D11) finds the passkey with no credential id to name it
        // by. Not required, which some authenticators refuse outright;
        // `credProps` says whether it is, and /pair says when it isn't.
        authenticatorSelection: { residentKey: "preferred", userVerification: "required" },
        extensions: { prf: { eval: { first: PRF_SALT, second: APPROVAL_PRF_SALT } }, credProps: true },
      },
    });
  } catch (e) {
    throw new PasskeyError("cancelled", `The passkey prompt ended without a passkey: ${String(e)}`);
  }
  if (!(credential instanceof PublicKeyCredential)) throw new PasskeyError("cancelled", "The passkey prompt ended without a passkey.");
  const results = credential.getClientExtensionResults() as AuthenticationExtensionsClientOutputs & { credProps?: { rk?: boolean } };
  const prf = results.prf;
  const credentialId = new Uint8Array(credential.rawId);
  // Whether a fresh browser's restore can find it (D11): null when the browser doesn't say.
  const discoverable = typeof results.credProps?.rk === "boolean" ? results.credProps.rk : null;
  // Some authenticators evaluate the PRF only on an assertion: enabled, with
  // no results yet, means one more prompt.
  const uses: KeyUsage[] = ["wrapKey", "unwrapKey"];
  if (prf?.results?.first) {
    const second = prf.results.second;
    const approvalPrf = second ? new Uint8Array(copy(second)) : undefined;
    return { credentialId, key: await passkeyKey(copy(prf.results.first), uses), ...(approvalPrf ? { approvalPrf } : {}), discoverable };
  }
  if (prf?.enabled !== true) throw new PasskeyError("no_prf", NO_PRF_MESSAGE);
  return { credentialId, key: await passkeyKey(await prfOutput(credentialId), uses), discoverable };
}

/** Asks for this browser's passkey, to unlock: the key the worker's `unlockWith` takes. */
export async function unlockKey(store?: Store): Promise<CryptoKey> {
  supported();
  const s = store ?? (await Store.open());
  try {
    const enrollment = await s.enrollment();
    if (!enrollment) throw new PasskeyError("not_paired", "This browser isn't paired, so there is nothing to unlock.");
    return await passkeyKey(await prfOutput(new Uint8Array(enrollment.credentialId)));
  } finally {
    if (!store) s.close();
  }
}

/**
 * A fresh browser's one prompt (the onboarding-link spec, D11): any of the
 * person's synced passkeys for this origin, with user verification, its PRF
 * under both salts. What it gives is all a restore takes: the credential id
 * the blob is kept by, the key a new rest key is wrapped under (as pairing's
 * is), and the approval seed, which opens the blob and signs the add, so the
 * armed click asks for nothing more. The seed is the caller's to wipe.
 */
export async function restorePasskey(): Promise<{ credentialId: Uint8Array<ArrayBuffer>; key: CryptoKey; seed: Uint8Array }> {
  supported();
  let credential: Credential | null;
  try {
    credential = await navigator.credentials.get({
      publicKey: {
        challenge: random(32),
        rpId: location.hostname,
        userVerification: "required",
        extensions: { prf: { eval: { first: PRF_SALT, second: APPROVAL_PRF_SALT } } },
      },
    });
  } catch (e) {
    throw new PasskeyError("cancelled", `The passkey prompt ended without a passkey: ${String(e)}`);
  }
  if (!(credential instanceof PublicKeyCredential)) throw new PasskeyError("cancelled", "The passkey prompt ended without a passkey.");
  const results = credential.getClientExtensionResults().prf?.results;
  const view = (b: BufferSource): Uint8Array => (b instanceof ArrayBuffer ? new Uint8Array(b) : new Uint8Array(b.buffer, b.byteOffset, b.byteLength));
  const second = results?.second ? new Uint8Array(copy(results.second)) : null;
  try {
    if (!results?.first || !second) throw new PasskeyError("no_prf", NO_PRF_MESSAGE);
    const key = await passkeyKey(copy(results.first), ["wrapKey", "unwrapKey"]);
    return { credentialId: new Uint8Array(credential.rawId).slice(), key, seed: await approvalSeedFromPrf(second) };
  } finally {
    // The authenticator's own outputs, and the copy a failure left unspent.
    if (results?.first) view(results.first).fill(0);
    if (results?.second) view(results.second).fill(0);
    second?.fill(0);
  }
}

