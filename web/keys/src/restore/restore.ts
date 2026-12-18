// The restore page's own logic (`/restore`, the onboarding-link spec, D25,
// D11), apart from the document it runs in, so node can test it.
//
// The dashboard offers "Use your passkey" before "Pair this browser" and
// opens this page for it, as a top-level key-origin window, exactly as it
// opens /pair (`restoreUrl` in protocol.ts): the key frame keeps its
// allowlist, and no passkey prompt is delegated into it. One armed button,
// one prompt, and the browser is restored from the person's synced passkey
// as /add restores one (`browser.ts`): paired and unlocked, and every key
// frame hears `unlocked`. A passkey with nothing to restore (lock mode keeps
// no blob), or one whose browser was removed or whose list started over,
// says so in one line and offers "Pair this browser" instead.
//
// The fragment, when the dashboard gives one, is /pair's
// (`#user=<id>&machine=<id>`), handed on unread to the pairing page that the
// fallback links. What leaves the page: the keyless read of the blob by the
// passkey's credential id, and, signed as the restoring browser, the reads of
// the person's list and of its own key wrap.

import type { Status } from "gruntas-protocol";
import { fromFragment } from "../pair/pair.ts";
import { NO_PRF_MESSAGE } from "../passkey/credential.ts";
import { emailShaped } from "../assistant/person.ts";
import { BrowserRestore, deviceList, PAIRING_ELSEWHERE, READ_MS, restoreReason, signer, RestoreError, type Call, type RestoreDeps } from "./browser.ts";

/** What the page says. */
export type View =
  | { kind: "opening" }
  /** Unpaired: the one button. */
  | { kind: "ready" }
  | { kind: "restoring" }
  /** Restored: paired and unlocked. */
  | { kind: "restored"; account: string | null }
  /** Paired already: nothing to restore. */
  | { kind: "paired" }
  /** Nothing this passkey can restore: says why, and offers the pairing page. */
  | { kind: "pair-instead"; why: string; pair: string | null }
  /** It didn't go through, and trying again may: the button again. */
  | { kind: "retry"; why: string }
  /** The page itself didn't start (the worker didn't answer, or this browser can't hold keys): said, and nothing offered. */
  | { kind: "failed"; why: string };

/** A button arms this long after it shows (as /add's and the popup's do). */
export const ARM_MS = 800;

export const NO_BLOB = "Your passkey has no browser to restore: lock mode keeps none, and a browser paired before restore existed kept none.";
export const REMOVED = "The browser your passkey restores was removed from your list, so nothing was restored.";
export const RESET = "Your list of machines was started over since your passkey's browser was paired, so it can't be restored.";
export const STALE = "Your list of machines didn't match what your passkey's browser last saw, so nothing was restored. Try again.";
export const PASSKEY = "The passkey didn't finish, so nothing was restored. Try again.";
export const NOT_RESTORED = "This browser wasn't restored. Try again.";
export { NO_PRF_MESSAGE, PAIRING_ELSEWHERE };

/** What a view says: the message, the button's words when it shows, and the pairing link's when it shows. */
export interface Copy {
  message: string;
  button: string | null;
  pair: string | null;
}

export function copy(v: View): Copy {
  switch (v.kind) {
    case "opening":
      return { message: "Opening…", button: null, pair: null };
    case "ready":
      return { message: "Use the passkey you made on another browser, synced to this device, to make this browser one of your devices again.", button: "Use your passkey", pair: null };
    case "restoring":
      return { message: "Restoring this browser from your passkey…", button: null, pair: null };
    case "restored":
      return { message: `This browser is paired and unlocked${v.account ? ` for ${v.account}` : ""}. You can close this tab.`, button: null, pair: null };
    case "paired":
      return { message: "This browser is paired already, so there is nothing to restore. You can close this tab.", button: null, pair: null };
    case "pair-instead":
      return { message: v.pair === null ? `${v.why} Pair this browser from Settings → Devices instead.` : v.why, button: null, pair: v.pair === null ? null : "Pair this browser" };
    case "retry":
      return { message: v.why, button: "Use your passkey", pair: null };
    case "failed":
      return { message: v.why, button: null, pair: null };
  }
}

/** The pairing page the fallback links, with the fragment the dashboard gave this one (`pairUrl`'s), or null when it gave none. */
export function pairLink(hash: string): string | null {
  const link = fromFragment(hash);
  return link ? `/pair#user=${encodeURIComponent(link.userId)}&machine=${encodeURIComponent(link.aDevice)}` : null;
}

export interface Deps {
  /** The worker's `restore` port, which answers only `status`, the restore's three ops and `addSign`'s two reads. */
  call: Call;
  /** The registry's API origin. */
  api: string;
  /** The page's fragment, as the dashboard opened it. */
  hash: string;
  /** The one prompt (`passkey.ts`'s `restorePasskey`). */
  restorePasskey: RestoreDeps["restorePasskey"];
  /** Keeps who this browser is now (`assistant/person.ts`), as /add does once restored. It may throw (storage blocked or full): the browser is restored all the same. */
  remember(p: { userId: string; account: string | null }): void;
  /** Why this browser can't hold keys at all (`pair.ts`'s `cannotPair`), or null; checked before the button is offered, as /pair checks it. */
  cannotPair?(): Promise<string | null>;
  /** Draws a view. */
  show(v: View): void;
  fetch?: typeof fetch;
  now?: () => number;
  /** How long each registry read may take (`READ_MS`). */
  readTimeoutMs?: number;
}

export class RestorePage {
  private readonly d: Deps;
  private shownAt = 0;
  private offered = false;
  private busy = false;
  private run: BrowserRestore | null = null;

  constructor(d: Deps) {
    this.d = d;
  }

  private now(): number {
    return (this.d.now ?? Date.now)();
  }

  private offer(v: Extract<View, { kind: "ready" | "retry" }>): void {
    this.offered = true;
    this.shownAt = this.now();
    this.d.show(v);
  }

  /** The page opened: a paired browser is told so; an unpaired one is offered the button. */
  async open(): Promise<void> {
    this.d.show({ kind: "opening" });
    const refusal = (await this.d.cannotPair?.()) ?? null;
    if (refusal !== null) {
      this.offered = false;
      return this.d.show({ kind: "failed", why: refusal });
    }
    const status = await this.d.call<Status>("status");
    if (status.paired) {
      this.offered = false;
      return this.d.show({ kind: "paired" });
    }
    this.offer({ kind: "ready" });
  }

  /** Whether the button is armed: shown `ARM_MS` ago, nothing under way. */
  armed(): boolean {
    return this.offered && !this.busy && this.now() - this.shownAt >= ARM_MS;
  }

  /** How long until the button arms, in ms (0 or less: armed); null while it can't. */
  armsIn(): number | null {
    if (!this.offered || this.busy) return null;
    return ARM_MS - (this.now() - this.shownAt);
  }

  /** The page came back into view: the button waits `ARM_MS` again. */
  rearm(): void {
    if (this.offered) this.shownAt = this.now();
  }

  /** The button: inert until armed; then the one prompt, and the restore. */
  async restore(): Promise<void> {
    if (!this.armed()) return;
    this.busy = true;
    const d = this.d;
    const readMs = d.readTimeoutMs ?? READ_MS;
    const run = (this.run = new BrowserRestore({
      call: d.call,
      api: d.api,
      fetch: d.fetch,
      restorePasskey: d.restorePasskey,
      prompted: () => d.show({ kind: "restoring" }),
      list: (userId) => deviceList(signer(d.call, d.api, d.fetch, readMs), userId, () => new RestoreError("failed")),
      // This page approves nothing: the seed the prompt gave goes once the worker has its copy.
      keepSeed: false,
      readTimeoutMs: readMs,
    }));
    let restored: Awaited<ReturnType<BrowserRestore["run"]>>;
    try {
      restored = await run.run();
    } catch (e) {
      const reason = restoreReason(e);
      if (reason === "no-blob" || reason === "removed" || reason === "reset" || reason === "no-prf") {
        this.offered = false;
        d.show({ kind: "pair-instead", why: reason === "no-blob" ? NO_BLOB : reason === "removed" ? REMOVED : reason === "reset" ? RESET : NO_PRF_MESSAGE, pair: pairLink(d.hash) });
      } else this.offer({ kind: "retry", why: reason === "passkey" ? PASSKEY : reason === "stale" ? STALE : reason === "pairing" ? PAIRING_ELSEWHERE : NOT_RESTORED });
      return;
    } finally {
      this.busy = false;
      if (this.run === run) this.run = null;
    }
    // The worker kept the keys: restored, whether or not it can be remembered here.
    this.offered = false;
    // The account the worker read, kept and said only when it is an email's shape, as /pair keeps it.
    const account = emailShaped(restored.account) ? restored.account : null;
    try {
      d.remember({ userId: restored.userId, account });
    } catch {
      // Storage blocked or full: the next visit asks the worker instead.
    }
    d.show({ kind: "restored", account });
  }

  /** The page went (`pagehide`): a restore opened and not yet finished is cancelled in the worker. */
  abandon(): void {
    this.run?.abandon();
  }
}
