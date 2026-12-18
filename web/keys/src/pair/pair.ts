// The pairing page's own logic (D2, BRD-7, BRD-10), apart from the document
// it runs in, so node can test it: what this browser is called, what it takes
// from the link that opened the page, and whether it can pair at all.

/** The machine and the person the dashboard names in the link's fragment: `#user=<id>&machine=<32 hex digits>`. */
export function fromFragment(hash: string): { userId: string; aDevice: string } | null {
  const p = new URLSearchParams(hash.replace(/^#/, ""));
  const userId = p.get("user");
  const aDevice = p.get("machine");
  if (userId === null || aDevice === null || !/^[A-Za-z0-9_-]{1,64}$/.test(userId) || !/^[0-9a-f]{32}$/.test(aDevice)) return null;
  return { userId, aDevice };
}

export interface Environment {
  userAgent: string;
  platform?: string;
  /** `navigator.userAgentData.platform`, when there is one. */
  uaPlatform?: string;
  /** Whether `navigator.brave` is there: Brave's user agent is Chrome's, or Safari's on iOS. */
  brave?: boolean;
}

/** The browser's family, as a person would say it. A Chromium browser that says nowhere what it is (Arc) reads as Chrome. */
export function browserName({ userAgent, brave }: Pick<Environment, "userAgent" | "brave">): string {
  if (brave) return "Brave";
  if (/\bEdg(e|A|iOS)?\//.test(userAgent)) return "Edge";
  if (/\bOPR\/|\bOpera\b/.test(userAgent)) return "Opera";
  if (/\b(Firefox|FxiOS)\//.test(userAgent)) return "Firefox";
  if (/\b(Chrome|HeadlessChrome|CriOS)\//.test(userAgent)) return "Chrome";
  if (/\bSafari\//.test(userAgent)) return "Safari";
  return "Browser";
}

/** The operating system, as the CLI names its own (`Linux`, `macOS`, `Windows`): what the person reads, and what the device list keeps. */
export function osName(env: Environment): { label: string; os: string } {
  const p = `${env.uaPlatform ?? ""} ${env.platform ?? ""} ${env.userAgent}`;
  if (/Android/i.test(p)) return { label: "Android", os: "Android" };
  if (/iPhone|iPad|iPod|iOS/i.test(p)) return { label: "iOS", os: "iOS" };
  if (/CrOS|Chrome OS/i.test(p)) return { label: "ChromeOS", os: "ChromeOS" };
  if (/Mac/i.test(p)) return { label: "macOS", os: "macOS" };
  if (/Win/i.test(p)) return { label: "Windows", os: "Windows" };
  if (/Linux|X11/i.test(p)) return { label: "Linux", os: "Linux" };
  return { label: "an unknown system", os: "Unknown" };
}

/** `<browser> on <os>`, the name the device list shows, and the os it keeps. */
export function deviceName(env: Environment): { name: string; os: string } {
  const { label, os } = osName(env);
  return { name: `${browserName(env)} on ${label}`, os };
}

/** Why this browser cannot pair, or null: a SharedWorker holds the keys, and a passkey with PRF seals them (D6). */
export async function cannotPair(w: {
  SharedWorker?: unknown;
  PublicKeyCredential?: { getClientCapabilities?: () => Promise<Record<string, boolean>> };
  credentials?: unknown;
}): Promise<string | null> {
  if (typeof w.SharedWorker !== "function") return "This browser has no SharedWorker, which holds its keys for every tab, so it can't be paired as a device.";
  const pk = w.PublicKeyCredential;
  if (typeof pk !== "function" || !w.credentials) return "This browser has no passkeys, so it can't be paired as a device.";
  const caps = await (pk as { getClientCapabilities?: () => Promise<Record<string, boolean>> }).getClientCapabilities?.().catch(() => undefined);
  if (caps && caps["extension:prf"] === false) return "This browser's passkeys don't support the PRF extension, which seals this browser's keys, so it can't be paired as a device.";
  return null;
}

/** A code as typed: spaces gone, upper case. The module checks the rest. */
export function normalizeCode(typed: string): string {
  return typed.replace(/\s+/g, "").toUpperCase();
}

/** D24: how often the page asks whether a pairing has opened, while no code is waiting. */
export const CHECK_MS = 3000;
/** D24: how long it goes on asking: a code lasts 10 minutes. */
export const WATCH_MS = 10 * 60 * 1000;

/** The clock a watch runs on: the browser's, or a test's. */
export interface Clock {
  now(): number;
  every(f: () => void, ms: number): unknown;
  stop(timer: unknown): void;
}

const browserClock: Clock = { now: () => Date.now(), every: (f, ms) => setInterval(f, ms), stop: (t) => clearInterval(t as never) };

/**
 * D24: `check` every `CHECK_MS` until `WATCH_MS` have passed, then `gaveUp`
 * once. The answer comes some other way; the returned function stops it.
 */
export function watch(check: () => void, gaveUp: () => void, clock: Clock = browserClock): () => void {
  const until = clock.now() + WATCH_MS;
  const timer = clock.every(() => {
    if (clock.now() < until) return check();
    clock.stop(timer);
    gaveUp();
  }, CHECK_MS);
  return () => clock.stop(timer);
}

/**
 * What /pair says when the passkey's prompt for the approval key fails or is
 * cancelled. That comes before the hello, so the code was never sent and
 * still holds: the person types it again.
 */
export const APPROVAL_UNFINISHED = "Your passkey didn't finish, so nothing was paired. Type the code again.";

/** The approval key's prompt didn't finish: said as `APPROVAL_UNFINISHED`, never the passkey's own error. */
export class ApprovalUnfinished extends Error {
  constructor() {
    super(APPROVAL_UNFINISHED);
  }
}

/**
 * The approval seed this pairing carries (onboarding spec D9): from the PRF
 * output the passkey gave at its creation (`prf`, wiped whatever happens),
 * else from a prompt of its own. All or nothing: a browser whose passkey
 * can't give it pairs not at all, rather than without an approval key. Such
 * a passkey can't unlock this browser either (`unlockKey` asks it the same
 * way), and the code still holds, so the person loses nothing by trying
 * again; a browser paired without a key could only be made an approver at a
 * terminal later, which D9 keeps for the fallback.
 */
export async function approvalSeedOf(prf: Uint8Array<ArrayBuffer> | undefined, derive: { fromPrf(prf: Uint8Array<ArrayBuffer>): Promise<Uint8Array>; fromPasskey(): Promise<Uint8Array> }): Promise<Uint8Array> {
  try {
    const seed = prf ? await derive.fromPrf(prf) : await derive.fromPasskey();
    if (!(seed instanceof Uint8Array) || seed.length !== 32) throw new ApprovalUnfinished();
    return seed;
  } catch {
    throw new ApprovalUnfinished();
  } finally {
    if (prf && prf.byteLength > 0) prf.fill(0);
  }
}

/** How many times the pairing page offers the restore blob, and how long it waits between. */
export const PUBLISH_TRIES = 30;
export const PUBLISH_WAIT_MS = 2000;

/** A signed request, as the worker hands it out (`gruntas-wasm`'s `SignedRequest`). */
interface Signed {
  target: string;
  method: string;
  body: string | null;
  headers: Record<string, string>;
}

/**
 * D11: once paired, the restore blob the pairing sealed, kept by the
 * registry. `sign` is the worker's PUT of it (`restorePublish`), with the
 * module's own body, signed afresh each try; null under lock mode (the
 * pairing machine said so), and then nothing is sent. The machine adds this
 * browser to the list only once the pairing's acknowledgement reaches it,
 * so a refusal of the device (401, 403) or a busy registry is waited out;
 * any other refusal, `restore_locked` among them, ends it.
 */
export async function publishRestoreBlob(d: { sign(): Promise<Signed | null>; send(r: Signed): Promise<Response>; wait(ms: number): Promise<void> }): Promise<"kept" | "none" | "failed"> {
  for (let i = 0; i < PUBLISH_TRIES; i++) {
    const request = await d.sign();
    if (!request) return "none";
    const r = await d.send(request).catch(() => null);
    if (r?.ok) return "kept";
    if (r) {
      const code = ((await r.json().catch(() => null)) as { error?: { code?: unknown } } | null)?.error?.code;
      const passing = r.status === 401 || r.status === 429 || r.status >= 500 || (r.status === 403 && code !== "restore_locked");
      if (!passing) return "failed";
    }
    await d.wait(PUBLISH_WAIT_MS);
  }
  return "failed";
}

/** What a pairing did about the restore blob (`Paired.restore`), as the worker says it. */
export type RestoreBlob = "sealed" | "lockMode" | "noApprovalKey" | "tooLarge";

/**
 * What /pair says once paired, from what the pairing did about the restore
 * blob and how its PUT went: a blob not kept is said, never shown as plain
 * success. One sealed and not yet kept is sealed again at this browser's
 * next add (`AddPage.add`).
 */
export function pairedMessage(restore: RestoreBlob | undefined, outcome: "kept" | "none" | "failed", discoverable: boolean | null = null): string {
  // The passkey can't be found without its id (`credProps.rk` false): a new computer's browser can't find it to restore from.
  if (restore === "sealed" && discoverable === false) return "This browser is paired, but your passkey for it can't be found from a new computer, so it won't restore this browser there. You can close this tab.";
  if (restore === "lockMode") return "This browser is paired. Lock mode is on, so your passkey won't restore it on a new computer. You can close this tab.";
  if (restore === "tooLarge") return "This browser is paired, but your passkey can't restore it on a new computer: what it would keep is over the size the server holds. You can close this tab.";
  if (outcome === "failed") return "This browser is paired, but what your passkey restores it from wasn't saved yet. It is saved when you next add a machine from this browser. You can close this tab.";
  return "This browser is paired. You can close this tab.";
}
