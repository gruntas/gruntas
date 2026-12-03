// The Mini App's keys behind Telegram's biometrics (the Telegram spec, D4,
// R-TG-3). The wrap secret is a random 256-bit value in Telegram's
// biometric token, read only after a successful authenticate (one Face ID);
// the sealed blob is in this origin's IndexedDB (`worker/store.ts`). A
// swapped page gets the token and never the blob; a copy of the phone's
// files gets the blob and never the token.
//
// From each read of the token, `approval/approval.ts` derives the daily
// unlock key or the approval seed by HKDF under two labels, and the secret
// is wiped by the derivation. So a step-up needs the token read again: a
// second Face ID (`approvalSeed`), which TG11 calls at the moment of the act.

import { approvalSeedFromToken, unlockKeyFromToken } from "../approval/approval.ts";
import { BridgeError, type Bridge, type BiometryInfo } from "./bridge.ts";
import { hex, secretFromToken } from "./launch.ts";

export function info(bridge: Bridge): Promise<BiometryInfo> {
  return bridge.request("web_app_biometry_get_info", {}, "biometry_info_received", 10_000) as unknown as Promise<BiometryInfo>;
}

/** One authenticate, and the wrap secret it hands back; the caller derives from it, which wipes it. */
async function read(bridge: Bridge, reason: string): Promise<Uint8Array<ArrayBuffer>> {
  const r = await bridge.request("web_app_biometry_request_auth", { reason }, "biometry_auth_requested");
  if (r.status !== "authorized") throw new BridgeError("Face ID didn't open your keys.");
  const secret = secretFromToken(r.token);
  if (!secret) throw new BridgeError("Telegram's biometric store holds no keys of this phone's.");
  return secret;
}

/**
 * Pairing's: Telegram's Allow if it was not given, a fresh wrap secret
 * written to the token (no prompt on iOS), and then read back with one
 * Face ID. Returns the unlock key, which may also wrap (`enroll`), and the
 * approval seed, each from its own copy of the secret, both wiped.
 */
export async function newSecret(bridge: Bridge, known: BiometryInfo): Promise<{ key: CryptoKey; approvalSeed: Uint8Array }> {
  if (!known.access_granted) {
    const r = (await bridge.request("web_app_biometry_request_access", { reason: "Gruntas keeps this phone's keys behind Face ID." }, "biometry_info_received")) as unknown as BiometryInfo;
    if (!r.access_granted) throw new BridgeError("Telegram wasn't allowed to use Face ID, so this phone can't keep your keys.");
  }
  const secret = crypto.getRandomValues(new Uint8Array(32));
  const written = hex(secret);
  secret.fill(0);
  const u = await bridge.request("web_app_biometry_update_token", { token: written, reason: "Gruntas keeps this phone's keys behind Face ID." }, "biometry_token_updated");
  if (u.status !== "updated") throw new BridgeError("Telegram didn't keep this phone's key.");
  const back = await read(bridge, "Pair this phone with Gruntas");
  if (hex(back) !== written) {
    back.fill(0);
    throw new BridgeError("Telegram gave back another key than the one it was given.");
  }
  const copy = back.slice();
  const approvalSeed = await approvalSeedFromToken(copy);
  const key = await unlockKeyFromToken(back, ["wrapKey", "unwrapKey"]);
  return { key, approvalSeed };
}

/** The daily unlock: one Face ID, and the key that unwraps the blob. */
export async function unlockKey(bridge: Bridge): Promise<CryptoKey> {
  return unlockKeyFromToken(await read(bridge, "Unlock Gruntas"));
}

/** A step-up's (D10): a fresh Face ID at the moment of the act, and the approval seed, the caller's to wipe. */
export async function approvalSeed(bridge: Bridge, reason: string): Promise<Uint8Array> {
  return approvalSeedFromToken(await read(bridge, reason));
}
