// A browser's pairing, as device B, in the SharedWorker (D2, BRD-10).
//
// The pairing page (`/pair`) types the code and creates the passkey; this is
// what happens behind it. The key origin makes no network request, so every
// message for A goes out as a `PairingOutgoing` event to the key frames, which
// pass it to the dashboard to relay through the registry on the person's
// session, and A's messages come back as the dashboard's `pairingMessage`:
//
//   pairBegin ──▶ hello ──▶ (A) ──▶ spake ──▶ confirmation ──▶ (A)
//   ──▶ reply ──▶ the keys sealed and kept ──▶ acknowledgement ──▶ (A)
//
// The acknowledgement goes out only once `Keys.use` has resolved after
// `pairReceiveReply`, which is when the writes are sealed and committed: A adds
// this browser to the device list on the strength of it, so it must never
// outlive a pairing this browser could not keep. Any failure ends the
// pairing, and the code with it: the page is told, and asks A for a new one.
//
// An end before A's SPAKE2 message (D24) is no failure of the code: no
// pairing was open for the hello, or the one it went to had ended, so A
// never saw it. The page hears `none` and says "No code is waiting"; it asks
// for `check`s until the dashboard answers `open` with a fresh pairing's
// machine, and then asks for that pairing's code.

import type { ErrorCode, PairingIncoming, PairingOutgoing, PairingPageEvent, PairingPageRequest } from "gruntas-protocol";
import type { Keys } from "./keys.ts";

/** A pairing that cannot go on, with the protocol's code for it. */
export class PairingError extends Error {
  readonly code: ErrorCode;
  constructor(code: ErrorCode, message: string) {
    super(message);
    this.code = code;
  }
}

/** How long a pairing may take, from the hello: the code is for people at two screens, not for an afternoon. */
export const PAIRING_MS = 10 * 60 * 1000;

export interface PairingDeps {
  keys: Keys;
  /** Hands a message to the key frames; false when no dashboard is listening. */
  outgoing(message: PairingOutgoing): boolean;
  /** Tells the pairing page. */
  page(event: PairingPageEvent): void;
  /** Tells the key frames the browser is paired and unlocked. */
  paired(): void;
  /** A thrown value as the protocol's error. */
  failure(e: unknown): { code: ErrorCode; message: string };
  timeout?(f: () => void, ms: number): unknown;
  clear?(t: unknown): void;
}

const text = (v: unknown, most: number): v is string => typeof v === "string" && v.length > 0 && v.length <= most;

export class Pairing {
  private open = false;
  /** A's SPAKE2 message has come: from here an end is the code's, not "no pairing". */
  private answered = false;
  /** Moves on every end, so a step still running when its pairing ended does nothing more. */
  private generation = 0;
  private timer: unknown;
  private readonly d: PairingDeps;

  constructor(deps: PairingDeps) {
    this.d = deps;
  }

  /** The pairing page's `pairBegin`: the module makes the hello, and it goes out to A. */
  async begin(m: Extract<PairingPageRequest, { op: "pairBegin" }>): Promise<null> {
    const { name, os, userId, aDevice, code, approvalSeed } = m;
    const seed = approvalSeed instanceof Uint8Array && approvalSeed.length === 32 ? approvalSeed : undefined;
    if (!text(name, 100) || !text(os, 64) || !text(userId, 64) || !/^[0-9a-f]{32}$/.test(String(aDevice)) || !text(code, 32) || (approvalSeed !== undefined && !seed)) {
      if (approvalSeed instanceof Uint8Array) approvalSeed.fill(0);
      throw new PairingError("bad_request", "pairing takes a name, an os, a user, the machine showing the code and the code, and may take a 32-byte approval seed");
    }
    this.end();
    this.open = true;
    this.answered = false;
    return this.run(async () => {
      const generation = this.generation;
      let hello: Uint8Array;
      try {
        hello = await this.d.keys.use((dev) => dev.pairStart(name, os, userId, aDevice, code, seed));
      } finally {
        seed?.fill(0);
      }
      if (generation !== this.generation) throw new PairingError("refused", "the pairing was cancelled");
      this.send({ step: "hello", message: hello });
      this.timer = (this.d.timeout ?? setTimeout)(() => void this.fail(new PairingError("expired", "the pairing took too long: its code is used up, so ask for a new one")), PAIRING_MS);
      this.d.page({ kind: "pairing", state: "waiting" });
      return null;
    });
  }

  /** The page's Cancel, or the dashboard's word that it ended: the code is used up. */
  async cancel(): Promise<null> {
    const was = this.open;
    this.end();
    if (was) await this.d.keys.use((dev) => dev.pairCancel()).catch(() => {});
    return null;
  }

  /** The page's `pairCheck`: asks the dashboard whether a pairing is open. No dashboard, no answer: the page asks again. */
  check(): null {
    this.d.outgoing({ step: "check" });
    return null;
  }

  /** A's message, from the dashboard. */
  async incoming(m: PairingIncoming): Promise<null> {
    if (m.step === "ended") {
      if (this.open && !this.answered) await this.fail(null);
      else if (this.open) await this.fail(new PairingError("refused", "the pairing ended at the other end: ask for a new code"));
      return null;
    }
    if (m.step === "open") {
      // Only to a page with no pairing of its own under way.
      if (!this.open) this.d.page({ kind: "pairing", state: "open", machine: m.machine });
      return null;
    }
    if (!this.open) throw new PairingError("refused", "no pairing is open");
    return this.run(async () => {
      if (m.step === "spake") {
        this.answered = true;
        const generation = this.generation;
        const confirmation = await this.d.keys.use((dev) => dev.pairReceiveSpake(m.message));
        if (generation !== this.generation) throw new PairingError("refused", "the pairing was cancelled");
        this.send({ step: "confirmation", message: confirmation });
        return null;
      }
      // One step: the reply kept (sealed and committed), and only then the acknowledgement handed on.
      const generation = this.generation;
      const { account, approval, restore } = await this.d.keys.completePairing(m.message, (ack) => {
        if (generation !== this.generation) throw new PairingError("refused", "the pairing was cancelled");
        this.send({ step: "acknowledgement", message: ack });
      });
      this.end();
      this.d.page({ kind: "pairing", state: "paired", account: account ?? null, approval, restore });
      this.d.paired();
      return null;
    });
  }

  private send(message: PairingOutgoing): void {
    if (!this.d.outgoing(message)) throw new PairingError("refused", "the dashboard is not open to carry the pairing: open it, and pair again");
  }

  private async run<T>(f: () => Promise<T>): Promise<T> {
    try {
      return await f();
    } catch (e) {
      await this.fail(e);
      throw e;
    }
  }

  /** Ends it; `null` is D24's "no pairing", which the page says without an error. */
  private async fail(e: unknown): Promise<void> {
    const was = this.open;
    this.end();
    if (!was) return;
    await this.d.keys.use((dev) => dev.pairCancel()).catch(() => {});
    this.d.page(e === null ? { kind: "pairing", state: "none" } : { kind: "pairing", state: "failed", error: this.d.failure(e) });
  }

  /** Whether a pairing is under way here: a restore then waits (D11), as it would wipe the pairing's keys. */
  underWay(): boolean {
    return this.open;
  }

  private end(): void {
    this.open = false;
    this.generation++;
    if (this.timer !== undefined) (this.d.clear ?? clearTimeout)(this.timer as never);
    this.timer = undefined;
  }
}
