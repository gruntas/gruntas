// TG03 (Telegram spec, D4, D10): the approval key's seed needs an unlock of
// its own. In the Mini App the token's secret is wiped by the daily unlock,
// so the seed takes a second read (a second Face ID); on a desktop the
// passkey's PRF under the daily salt derives another seed than under the
// approval salt, so only the approval ceremony yields it. Telegram's
// biometric gate on reading the token is the platform's, not testable here:
// `read()` stands in for one successful authenticate.

import { test } from "node:test";
import assert from "node:assert/strict";
import { createHmac, randomBytes } from "node:crypto";
import { APPROVAL_PRF_SALT, SpentSecret, approvalSeedFromPrf, approvalSeedFromToken, unlockKeyFromToken } from "./approval.ts";
import { readFileSync } from "node:fs";

/** The daily unlock's PRF input: passkey.ts's `PRF_SALT`, store.ts's `LABEL`
 * (neither file loads under node's type stripping, so read from source). */
const LABEL = /export const LABEL = "([^"]+)";/.exec(readFileSync(new URL("../worker/store.ts", import.meta.url), "utf8"))?.[1] ?? "";
const DAILY_PRF_SALT = new TextEncoder().encode(LABEL);

function secret(bytes: Uint8Array): Uint8Array<ArrayBuffer> {
  return new Uint8Array(bytes);
}

test("the Mini App's daily unlock wipes the token's secret: the approval seed needs the token read again", async () => {
  const token = secret(randomBytes(32));
  const read = () => secret(token);
  const once = read();
  const unlock = await unlockKeyFromToken(once);
  assert.equal(unlock.extractable, false, "the daily key never leaves as bytes");
  assert.deepEqual([...unlock.usages], ["unwrapKey"]);
  assert.ok(once.every((b) => b === 0), "wiped");
  await assert.rejects(approvalSeedFromToken(once), SpentSecret, "the daily unlock's read does not open the approval key");

  const second = read();
  const seed = await approvalSeedFromToken(second);
  assert.equal(seed.length, 32);
  assert.ok(second.every((b) => b === 0), "wiped after the approval too");
  assert.deepEqual(await approvalSeedFromToken(read()), seed, "the same key at every fresh read");
  await assert.rejects(unlockKeyFromToken(second), SpentSecret);
});

test("on a desktop only the approval salt's PRF derives the approval seed, never the daily one's", async () => {
  // A passkey's PRF: a secret of the credential's, keyed over the salt.
  const credential = randomBytes(32);
  const prf = (salt: Uint8Array) => secret(createHmac("sha256", credential).update(salt).digest());
  assert.match(readFileSync(new URL("../passkey/passkey.ts", import.meta.url), "utf8"), /PRF_SALT = new TextEncoder\(\)\.encode\(LABEL\)/);
  assert.ok(LABEL.length > 0);
  assert.notDeepEqual(APPROVAL_PRF_SALT, DAILY_PRF_SALT, "two salts");
  const approval = await approvalSeedFromPrf(prf(APPROVAL_PRF_SALT));
  const fromDaily = await approvalSeedFromPrf(prf(DAILY_PRF_SALT));
  assert.notDeepEqual(fromDaily, approval, "the daily unlock's PRF output is no approval key");
  assert.deepEqual(await approvalSeedFromPrf(prf(APPROVAL_PRF_SALT)), approval, "the approval ceremony derives it every time");
  const used = prf(APPROVAL_PRF_SALT);
  await approvalSeedFromPrf(used);
  assert.ok(used.every((b) => b === 0), "the PRF output is wiped");
});
