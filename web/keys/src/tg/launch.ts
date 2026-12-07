// What the Mini App reads from Telegram's launch, apart from the document,
// so node can test it (the Telegram spec, D2, D6): the platform it runs on,
// which names the device and says whether it can be one, and the start
// parameter, the pairing session's id from `gruntas telegram`'s QR.
//
// Telegram puts its launch parameters in the fragment after any of the
// page's own (`#…&tgWebAppData=…&tgWebAppPlatform=ios&tgWebAppVersion=…`);
// a t.me link's start parameter arrives as `tgWebAppStartParam`, and inside
// `tgWebAppData` as `start_param`.

export interface Launch {
  /** `ios`, `android`, `tdesktop`, `macos`, `web`, `weba`, …; empty outside Telegram. */
  platform: string;
  /** The pairing session's id, 32 lowercase hex digits, or null. */
  session: string | null;
  /** Telegram's theme (`tgWebAppThemeParams`), as it sent it: the Mini App's light or dark follows it. */
  theme: unknown;
  /**
   * Telegram's launch data (`tgWebAppData`, what `Telegram.WebApp.initData`
   * is), signed by Telegram, naming the Telegram user who opened the Mini App;
   * empty outside Telegram. The registry binds that user to the person with
   * it (D15).
   */
  initData: string;
}

const SESSION = /^[0-9a-f]{32}$/;

export function launchParams(hash: string): Launch {
  const p = new URLSearchParams(hash.replace(/^#/, ""));
  const platform = p.get("tgWebAppPlatform") ?? "";
  let start = p.get("tgWebAppStartParam");
  if (start === null) {
    const data = new URLSearchParams(p.get("tgWebAppData") ?? "");
    start = data.get("start_param");
  }
  let theme: unknown = null;
  try {
    theme = JSON.parse(p.get("tgWebAppThemeParams") ?? "null");
  } catch {
    // No theme: the system's scheme stands.
  }
  return { platform, session: start !== null && SESSION.test(start) ? start : null, theme, initData: p.get("tgWebAppData") ?? "" };
}

/** The device Telegram on `platform` pairs as (D2), or null where it can't be one. */
export function deviceFor(platform: string): { name: string; os: string } | null {
  if (platform === "ios") return { name: "Telegram on iPhone", os: "iOS" };
  if (platform === "android" || platform === "android_x") return { name: "Telegram on Android", os: "Android" };
  return null;
}

/**
 * `base`, or `base 2`, `base 3`…: the first that none of `taken` reads as
 * (a phone paired again, while its older pairing is still listed). The list
 * comes through the registry; a lie at worst names this phone oddly, and the
 * person confirms the name at the terminal.
 */
export function nameApart(base: string, taken: unknown): string {
  const names = new Set((Array.isArray(taken) ? taken : []).filter((n): n is string => typeof n === "string").map((n) => n.replace(/\s+/g, " ").trim().toLowerCase()));
  for (let i = 1; i < 100; i++) {
    const name = i === 1 ? base : `${base} ${i}`;
    if (!names.has(name.toLowerCase())) return name;
  }
  return base;
}

/** What Telegram Desktop and Web are told (D6, R-TG-4): they pair nothing. */
export const NOT_A_DEVICE = "Telegram on this computer can't hold your keys. Open Gruntas on your phone, or in your browser at keys.gruntas.com/inbox.";

export function hex(b: Uint8Array): string {
  return Array.from(b, (x) => x.toString(16).padStart(2, "0")).join("");
}

/** 64 hex digits as 32 bytes, or null. */
export function secretFromToken(token: unknown): Uint8Array<ArrayBuffer> | null {
  if (typeof token !== "string" || !/^[0-9a-f]{64}$/.test(token)) return null;
  return Uint8Array.from(token.match(/../g)!, (x) => parseInt(x, 16));
}
