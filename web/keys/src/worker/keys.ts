// What the SharedWorker holds for every tab (D4, D6, D7, BRD-5): the module
// with this browser's keys in memory while unlocked, and nothing while
// locked. Every key reaches storage only through `store.ts`, sealed.
//
// - **Pairing** (`enroll`): the pairing page creates the passkey and hands
//   over the key its PRF output derives; a rest key is made and wrapped under
//   it, and the browser is unlocked for 24 hours with no slots yet, so the
//   pairing's writes are sealed as they are taken.
// - **Unlock** (`unlockWith`): one passkey tap's key opens the rest key and
//   every sealed slot; the slots go into the module and are sealed again
//   under a fresh wrap key kept with a 24-hour expiry.
// - **Reopening** (`resume`, run before anything else a fresh worker does):
//   an unlock record still inside its 24 hours opens the unlocked copies,
//   with no tap.
// - **Lock and expiry** (`lock`): the module forgets every key, and the wrap
//   key and the unlocked copies are deleted. Every operation checks the
//   expiry before it runs, and a timer locks at the expiry itself.
//
// Everything runs one at a time (`serial`), so two tabs never interleave an
// operation with the writes another one is keeping.
//
// The Telegram Mini App's keys (`remember: false`, the Telegram spec, D4)
// skip the 24-hour copy: no unlock record and no unlocked copies are ever
// written, so the keys live in memory only while the Mini App is open, and
// every opening unwraps the sealed blob again.

import type { BrowserDevice, RestoreBlob, SlotName, State } from "gruntas-wasm";
import type { ErrorCode, Status } from "gruntas-protocol";
import { newRestKey, newWrapKey, openFromRest, openRestKey, openUnder, sealToRest, sealUnder, STORES, keyOf, type Change, type Enrollment, type Store, type UnlockRecord } from "./store";

/** How long one unlock lasts (D7). */
export const UNLOCK_MS = 24 * 60 * 60 * 1000;

export class KeyError extends Error {
  constructor(
    readonly code: ErrorCode,
    message: string,
  ) {
    super(message);
  }
}

interface Held {
  device: BrowserDevice;
  wrap: CryptoKey;
  until: number;
  /** The rest key's public half, which every write is sealed to. */
  restPublic: CryptoKey;
}

/** A key the frame or the pairing page derived from the passkey: AES-GCM, unable to leave WebCrypto, with `use` among what it may do. */
function passkeyShaped(k: unknown, use: KeyUsage): k is CryptoKey {
  return k instanceof CryptoKey && k.algorithm.name === "AES-GCM" && !k.extractable && k.usages.includes(use);
}

/** Paired, or part of the way there: the module refuses to pair again over either slot, and so does `enroll`. */
function pairedIn(sealed: Map<SlotName, unknown>): boolean {
  return sealed.has("user-keys") || sealed.has("device-list");
}

/** A module that holds nothing any more. */
function drop(device: BrowserDevice): void {
  try {
    device.lock();
  } finally {
    device.free();
  }
}

/** How long a restore may stay opened before it is cancelled (`Keys.restoreOpen`): the page reads two lists in that time. */
export const RESTORE_MS = 2 * 60 * 1000;

export class Keys {
  private held: Held | null = null;
  private timer: ReturnType<typeof setTimeout> | undefined;
  private queue: Promise<unknown>;
  /** The restore under way (`restoreOpen`), by the token its page holds: only that page's `restoreFinish` or `restoreCancel` ends it. */
  private restoring: string | null = null;
  private restoreTimer: ReturnType<typeof setTimeout> | undefined;
  /** How long an opened restore waits for its finish before it is cancelled: its page went, or never came back. */
  restoreTimeoutMs = RESTORE_MS;

  /**
   * @param makeDevice a fresh module, holding nothing.
   * @param now the clock the expiry is held to.
   * @param onLock told when the keys leave memory without being asked (the expiry, a storage failure).
   * @param remember whether an unlock is kept for 24 hours (the browser device), or only in memory (the Mini App).
   */
  constructor(
    private readonly store: Store,
    private readonly makeDevice: () => BrowserDevice,
    private readonly now: () => number = Date.now,
    private readonly onLock: () => void = () => {},
    private readonly remember: boolean = true,
  ) {
    this.queue = (remember ? this.resume() : this.wipe()).catch(() => {});
  }

  /** Runs `f` after everything asked before it has finished. */
  private serial<T>(f: () => Promise<T>): Promise<T> {
    const run = this.queue.then(f, f);
    this.queue = run.catch(() => {});
    return run;
  }

  // --------------------------------------------------------------- status

  status(): Promise<Status> {
    return this.serial(async () => {
      await this.expire();
      return this.describe();
    });
  }

  private async describe(): Promise<Status> {
    const paired = (await this.store.enrollment()) !== undefined && pairedIn(await this.store.sealed());
    if (!this.held) return { locked: true, paired, unlockedUntil: null, state: null };
    return { locked: false, paired, unlockedUntil: this.held.until, state: this.held.device.state() as State };
  }

  // -------------------------------------------------------------- pairing

  /**
   * A new passkey for this browser, from the pairing page. Refused while the
   * browser is paired: removing it from Settings and pairing again is how a
   * passkey is replaced (D6). Anything an unfinished pairing left is wiped.
   */
  enroll(credentialId: Uint8Array, passkey: unknown): Promise<Status> {
    return this.serial(async () => {
      if (!passkeyShaped(passkey, "wrapKey") || !(credentialId instanceof Uint8Array) || credentialId.length === 0) throw new KeyError("bad_request", "pairing takes the passkey's credential id and the key its PRF output derives");
      if (pairedIn(await this.store.sealed())) throw new KeyError("refused", "this browser is paired already — remove it from Settings, then pair it again");
      // A pairing's passkey replaces a restore's: that restore is over, and
      // its late finish or cancel is refused by its token, wiping nothing.
      this.endRestore();
      // Nothing is sealed yet: the pairing's writes are sealed to the rest key's public half.
      const enrollment = await newRestKey(passkey, credentialId);
      const wrap = await newWrapKey();
      const until = this.now() + UNLOCK_MS;
      await this.store.commit([
        { store: STORES.sealed, clear: true },
        { store: STORES.unlocked, clear: true },
        { store: STORES.passkey, key: keyOf.enrollment, value: enrollment },
        ...(this.remember ? [{ store: STORES.unlock, key: keyOf.unlock, value: { key: wrap, expiresAt: until } satisfies UnlockRecord }] : []),
      ]);
      this.forget();
      this.hold(this.makeDevice(), wrap, until, enrollment.restPublic);
      return this.describe();
    });
  }

  /**
   * Everything this browser holds, gone: memory and storage. The Mini App's
   * pairing again, which the person started with `gruntas telegram`.
   */
  forgetAll(): Promise<void> {
    return this.serial(async () => {
      this.forget();
      await this.store.commit([
        { store: STORES.sealed, clear: true },
        { store: STORES.unlocked, clear: true },
        { store: STORES.passkey, clear: true },
        { store: STORES.unlock, clear: true },
      ]);
    });
  }

  /** The credential id this browser's passkey has; null when it has none. */
  credential(): Promise<Uint8Array | null> {
    return this.serial(async () => {
      const e = await this.store.enrollment();
      return e ? new Uint8Array(e.credentialId) : null;
    });
  }

  // -------------------------------------------------------------- restore

  /**
   * A fresh browser restored from the person's synced passkey (the
   * onboarding-link spec, D11): the passkey's key enrolled as pairing's is
   * (refused while paired), then `open`, the blob opened in the module with
   * nothing kept. Resolves with what `open` gave and the restore's token,
   * which only the page that holds it finishes or cancels with. A failure
   * leaves this browser holding nothing.
   */
  async restoreOpen<T>(credentialId: Uint8Array, passkey: unknown, open: (device: BrowserDevice) => T): Promise<{ opened: T; token: string }> {
    await this.enroll(credentialId, passkey);
    try {
      const opened = await this.use(open);
      const token = Array.from(crypto.getRandomValues(new Uint8Array(16)), (b) => b.toString(16).padStart(2, "0")).join("");
      this.restoring = token;
      // An abandoned restore (its tab closed, its port gone) leaves memory.
      this.restoreTimer = setTimeout(() => void this.restoreCancel(token), this.restoreTimeoutMs);
      return { opened, token };
    } catch (e) {
      await this.forgetUnpaired();
      throw e;
    }
  }

  /** The restore `token` names, finished by `finish`, which keeps the keys; a failure leaves this browser holding nothing. */
  async restoreFinish<T>(token: unknown, finish: (device: BrowserDevice) => T): Promise<T> {
    if (this.restoring === null || token !== this.restoring) throw new KeyError("refused", "no such restore is under way");
    this.endRestore();
    try {
      return await this.use(finish);
    } catch (e) {
      await this.forgetUnpaired();
      throw e;
    }
  }

  /** The restore `token` names, ended with nothing kept: the opened blob leaves memory. Nothing when no such restore is under way. */
  async restoreCancel(token: unknown): Promise<void> {
    if (this.restoring === null || token !== this.restoring) return;
    this.endRestore();
    await this.forgetUnpaired();
  }

  private endRestore(): void {
    clearTimeout(this.restoreTimer);
    this.restoreTimer = undefined;
    this.restoring = null;
  }

  /** Everything forgotten, unless this browser is paired (a pairing in another tab finished meanwhile): a restore's way out never wipes a paired browser. */
  private forgetUnpaired(): Promise<void> {
    return this.serial(async () => {
      if (pairedIn(await this.store.sealed())) return;
      this.forget();
      await this.store.commit([
        { store: STORES.sealed, clear: true },
        { store: STORES.unlocked, clear: true },
        { store: STORES.passkey, clear: true },
        { store: STORES.unlock, clear: true },
      ]);
    });
  }

  // --------------------------------------------------------------- unlock

  /** One passkey tap: every sealed slot opened, kept in memory, and sealed again under a fresh wrap key for 24 hours. */
  unlockWith(passkey: unknown): Promise<Status> {
    return this.serial(async () => {
      if (!passkeyShaped(passkey, "unwrapKey")) throw new KeyError("bad_request", "unlock takes the key the passkey's PRF output derives");
      const enrollment = await this.store.enrollment();
      if (!enrollment) throw new KeyError("not_paired", "this browser holds no device: pair it first");
      let restPrivate: CryptoKey;
      try {
        restPrivate = await openRestKey(passkey, enrollment);
      } catch {
        throw new KeyError("refused", "that passkey is not the one this browser's keys are sealed under");
      }
      const slots: [SlotName, Uint8Array][] = [];
      let device: BrowserDevice | undefined;
      try {
        for (const [slot, sealed] of await this.store.sealed()) slots.push([slot, await openFromRest(restPrivate, slot, sealed)]);
        device = this.makeDevice();
        for (const [slot, bytes] of slots) device.loadSlot(slot, bytes);
        const wrap = await newWrapKey();
        const until = this.now() + UNLOCK_MS;
        const changes: Change[] = [{ store: STORES.unlocked, clear: true }];
        if (this.remember) {
          for (const [slot, bytes] of slots) changes.push({ store: STORES.unlocked, key: slot, value: await sealUnder(wrap, slot, bytes) });
          changes.push({ store: STORES.unlock, key: keyOf.unlock, value: { key: wrap, expiresAt: until } satisfies UnlockRecord });
        }
        // One transaction replaces the unlock and its copies: until it lands,
        // an earlier unlock stays whole, in memory and on disk.
        await this.store.commit(changes);
        this.forget();
        this.hold(device, wrap, until, enrollment.restPublic);
        device = undefined;
      } finally {
        for (const [, bytes] of slots) bytes.fill(0);
        if (device) drop(device);
      }
      return this.describe();
    });
  }

  /** A fresh worker picks up an unlock still inside its 24 hours; anything else is wiped. */
  private async resume(): Promise<void> {
    const record = await this.store.unlockRecord();
    if (!record) return;
    const now = this.now();
    // An expiry further out than one unlock lasts was not written by `unlockWith`.
    if (!(record.key instanceof CryptoKey) || !(now < record.expiresAt && record.expiresAt <= now + UNLOCK_MS)) return this.wipe();
    const enrollment = await this.store.enrollment();
    if (!enrollment) return this.wipe();
    const slots: [SlotName, Uint8Array][] = [];
    let device: BrowserDevice | undefined;
    try {
      for (const [slot, sealed] of await this.store.unlocked()) slots.push([slot, await openUnder(record.key, slot, sealed)]);
      device = this.makeDevice();
      for (const [slot, bytes] of slots) device.loadSlot(slot, bytes);
      this.hold(device, record.key, record.expiresAt, enrollment.restPublic);
      device = undefined;
    } catch {
      await this.wipe();
    } finally {
      for (const [, bytes] of slots) bytes.fill(0);
      if (device) drop(device);
    }
  }

  // ----------------------------------------------------------------- lock

  /** Lock (D7): the keys leave memory, and the wrap key and the unlocked copies are deleted. */
  lock(): Promise<Status> {
    return this.serial(async () => {
      await this.lockNow();
      return this.describe();
    });
  }

  private async lockNow(): Promise<void> {
    this.endRestore();
    this.forget();
    await this.wipe();
  }

  private forget(): void {
    clearTimeout(this.timer);
    this.timer = undefined;
    const held = this.held;
    this.held = null;
    try {
      if (held) drop(held.device);
    } catch {
      // Freed all the same: nothing here holds it any longer.
    }
  }

  private wipe(): Promise<void> {
    return this.store.commit([
      { store: STORES.unlock, key: keyOf.unlock, value: undefined },
      { store: STORES.unlocked, clear: true },
    ]);
  }

  private hold(device: BrowserDevice, wrap: CryptoKey, until: number, restPublic: CryptoKey): void {
    this.held = { device, wrap, until, restPublic };
    this.arm(until);
  }

  /** Locks when the 24 hours are up, and says so; a timer that fired early is set again. */
  private async expire(): Promise<void> {
    if (!this.held) return;
    if (this.now() >= this.held.until) {
      await this.lockNow();
      this.onLock();
    } else {
      this.arm(this.held.until);
    }
  }

  private arm(until: number): void {
    clearTimeout(this.timer);
    this.timer = setTimeout(() => void this.serial(() => this.expire()), Math.max(0, until - this.now()));
  }

  // ----------------------------------------------------------------- use

  /**
   * Runs an operation that needs the keys, then seals and keeps whatever the
   * keystore wrote, whether the operation went through or not. `locked` when
   * nothing is held. Resolves only once the writes are committed: a pairing
   * acknowledgement goes out after this, never before.
   */
  use<T>(op: (device: BrowserDevice) => T): Promise<T> {
    return this.serial(async () => {
      await this.expire();
      const held = this.held;
      if (!held) throw new KeyError((await this.store.enrollment()) ? "locked" : "not_paired", "this browser's keys are locked: unlock, then ask again");
      try {
        return op(held.device);
      } finally {
        await this.keep(held);
      }
    });
  }

  /**
   * A's reply, kept and acknowledged as one step: nothing else runs between
   * the module taking the reply, the writes being sealed and committed, and
   * the acknowledgement being handed on (`deliver`). If anything after the
   * reply fails, the keys it brought are removed from storage and memory, so
   * the browser is not left holding keys A never added it for.
   */
  /** Resolves with the account the pairing machine named (null when none), whether the pairing carried the approval key, and what it did about the restore blob. */
  completePairing(reply: Uint8Array, deliver: (acknowledgement: Uint8Array) => void): Promise<{ account: string | null; approval: boolean; restore: RestoreBlob }> {
    return this.serial(async () => {
      await this.expire();
      const held = this.held;
      if (!held) throw new KeyError("not_paired", "this browser's keys are locked: pair it again");
      try {
        const paired = held.device.pairReceiveReply(reply);
        await this.keep(held);
        deliver(held.device.pairAcknowledge());
        const restore: RestoreBlob = paired?.restore === "sealed" || paired?.restore === "lockMode" || paired?.restore === "tooLarge" ? paired.restore : "noApprovalKey";
        return { account: typeof paired?.account === "string" ? paired.account : null, approval: paired?.approval === true, restore };
      } catch (e) {
        this.forget();
        await this.store
          .commit([
            { store: STORES.sealed, key: "user-keys", value: undefined },
            { store: STORES.sealed, key: "device-list", value: undefined },
            { store: STORES.unlocked, clear: true },
            { store: STORES.unlock, key: keyOf.unlock, value: undefined },
          ])
          .catch(() => {});
        throw e;
      }
    });
  }

  private async keep(held: Held): Promise<void> {
    const writes = held.device.takeWrites();
    try {
      const changes: Change[] = [];
      for (const w of writes) {
        if (w.bytes === null) {
          changes.push({ store: STORES.sealed, key: w.slot, value: undefined }, { store: STORES.unlocked, key: w.slot, value: undefined });
        } else {
          changes.push({ store: STORES.sealed, key: w.slot, value: await sealToRest(held.restPublic, w.slot, w.bytes) });
          if (this.remember) changes.push({ store: STORES.unlocked, key: w.slot, value: await sealUnder(held.wrap, w.slot, w.bytes) });
        }
      }
      await this.store.commit(changes);
    } catch (e) {
      // Memory and storage disagree now: drop what memory holds, so nothing
      // is relied on that a reopened browser would not have.
      this.forget();
      await this.wipe().catch(() => {});
      this.onLock();
      throw new KeyError("internal", `the sealed storage failed, so the keys were locked: ${String(e)}`);
    } finally {
      for (const w of writes) w.bytes?.fill(0);
    }
  }
}

export type { Enrollment };
