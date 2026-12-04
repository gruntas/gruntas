// The approval key's seed (Telegram spec, D4, D10): the 32 bytes the
// module's `approve` turns into the Ed25519 key that signs step-up acts. It
// comes from an unlock of its own, never from the daily one:
//
// - In the Mini App, the wrap secret is read from Telegram's biometric token
//   after a successful authenticate. The daily unlock key and the approval
//   seed are derived from it by HKDF under two labels, and each derivation
//   wipes the secret it was given, so the approval seed needs the token read
//   again: a second Face ID.
// - In a desktop browser, the passkey's PRF is evaluated under a second salt
//   (`APPROVAL_PRF_SALT`), with user verification, in a ceremony of its own.
//   The daily unlock's PRF output (under `PRF_SALT`) says nothing about it.
//
// The seed is the caller's to wipe once `approve` has it.

/** The approval key's seed label: its HKDF info, and its PRF salt. */
export const APPROVAL_LABEL = "gruntas/browser-device/v1 approval-seed";
/** The label the Mini App's daily unlock key is derived under. */
export const UNLOCK_LABEL = "gruntas/browser-device/v1 telegram-unlock";

/** The PRF input for the approval key, apart from the daily unlock's `PRF_SALT`. */
export const APPROVAL_PRF_SALT = new TextEncoder().encode(APPROVAL_LABEL);

export class SpentSecret extends Error {
  constructor() {
    super("This secret was used and wiped: read it again with a fresh authenticate.");
  }
}

function spent(secret: Uint8Array): boolean {
  return secret.length !== 32 || secret.every((b) => b === 0);
}

async function hkdf(secret: Uint8Array<ArrayBuffer>, info: string, bits: number): Promise<ArrayBuffer> {
  if (spent(secret)) throw new SpentSecret();
  try {
    const ikm = await crypto.subtle.importKey("raw", secret, "HKDF", false, ["deriveBits"]);
    return await crypto.subtle.deriveBits({ name: "HKDF", hash: "SHA-256", salt: new Uint8Array(), info: new TextEncoder().encode(info) }, ikm, bits);
  } finally {
    secret.fill(0);
  }
}

/**
 * The Mini App's daily unlock key, from the biometric token's 32-byte wrap
 * secret, which is wiped: a non-extractable AES-GCM key that unwraps the
 * sealed blob and nothing else (pairing's also wraps it, `uses`).
 */
export async function unlockKeyFromToken(secret: Uint8Array<ArrayBuffer>, uses: KeyUsage[] = ["unwrapKey"]): Promise<CryptoKey> {
  const bits = new Uint8Array(await hkdf(secret, UNLOCK_LABEL, 256));
  try {
    return await crypto.subtle.importKey("raw", bits, { name: "AES-GCM" }, false, uses);
  } finally {
    bits.fill(0);
  }
}

/** The approval key's seed, from a freshly read wrap secret, which is wiped. */
export async function approvalSeedFromToken(secret: Uint8Array<ArrayBuffer>): Promise<Uint8Array> {
  return new Uint8Array(await hkdf(secret, APPROVAL_LABEL, 256));
}

/** The approval key's seed, from the passkey's PRF output under `APPROVAL_PRF_SALT`, which is wiped. */
export async function approvalSeedFromPrf(prf: Uint8Array<ArrayBuffer>): Promise<Uint8Array> {
  return new Uint8Array(await hkdf(prf, `${APPROVAL_LABEL} passkey`, 256));
}

/**
 * The desktop's approval ceremony: the passkey asked again, with user
 * verification, its PRF under the approval salt, for the approval seed.
 */
export async function approvalSeedFromPasskey(credentialId: Uint8Array<ArrayBuffer>): Promise<Uint8Array> {
  const credential = (await navigator.credentials.get({
    publicKey: {
      challenge: crypto.getRandomValues(new Uint8Array(32)),
      rpId: location.hostname,
      allowCredentials: [{ type: "public-key", id: credentialId }],
      userVerification: "required",
      extensions: { prf: { eval: { first: APPROVAL_PRF_SALT } } },
    },
  })) as PublicKeyCredential | null;
  const first = credential?.getClientExtensionResults().prf?.results?.first;
  if (!first) throw new Error("The passkey gave no PRF output for the approval key.");
  const view = first instanceof ArrayBuffer ? new Uint8Array(first) : new Uint8Array(first.buffer, first.byteOffset, first.byteLength);
  const prf = view.slice();
  view.fill(0);
  return approvalSeedFromPrf(prf);
}
