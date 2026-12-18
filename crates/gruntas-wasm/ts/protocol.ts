// The key origin's message protocol (D4, D5, BRD-4): what the dashboard may
// ask the key frame, what the frame answers, and the confirmation handshake
// for anything that steers an agent. Types only: the worker, the frame and
// the dashboard each implement their side against this file, and
// `gruntas_wasm.d.ts` (the module's own typings, generated) for the values.
//
// Three channels, each a `MessagePort` and nothing else:
//
//   dashboard ──(Request / Reply / FrameEvent)──▶ key frame ──▶ SharedWorker
//   confirmation popup ──(PopupRequest / PopupReply)──▶ SharedWorker
//   pairing page ──(PairingPageRequest / PairingPageEvent)──▶ SharedWorker
//
// The frame is a hidden iframe at the key origin inside the dashboard; the
// popup and the pairing page are top-level key-origin windows. The key
// origin makes no network request (`connect-src 'none'`): ciphertext comes in
// from the dashboard, plaintext and signed requests go out to it. Nothing
// here carries a key, and a request carries no bytes to be signed: a command
// is typed fields, a registry request a method and a target the module checks
// against its allowlist.

import type { Announcement, Board, CommandPost, CommandRequest, HostAnswer, KeyWraps, ListEntry, NamesChange, NamesOutcome, NamesView, RestoreBlob, SignedRequest, State } from "./gruntas_wasm";

export type { Announcement, Board, CommandPost, CommandRequest, HostAnswer, KeyWraps, ListEntry, NamesChange, NamesOutcome, NamesView, SignedRequest, State };

/** Bumped when a shape below changes incompatibly. The connect message carries it, and the frame refuses another. */
export const PROTOCOL_VERSION = 1;

// ------------------------------------------------------------- the connection

/**
 * The dashboard's first message: `frame.contentWindow.postMessage(connect, keyOrigin, [port2])`,
 * with the key origin's own origin as the target, so nothing else receives the
 * port. The frame checks `event.origin` is the app origin it derives from its
 * own parent domain (D12), takes the port, and answers on it with `Ready`.
 * Every message afterwards travels on that port; neither side accepts
 * `window.postMessage` for anything else.
 */
export interface Connect {
  channel: "gruntas/key-frame";
  version: typeof PROTOCOL_VERSION;
}

/** The frame's first message on the port. */
export interface Ready {
  kind: "ready";
  version: typeof PROTOCOL_VERSION;
  status: Status;
  /**
   * D25: this browser's name as the pairing page would name it, `<browser>
   * on <os>` ("Brave on macOS", `pair.ts`'s `deviceName`), for the
   * dashboard's device bar while it isn't paired: "This is Brave on macOS —
   * not paired yet". A paired browser's name is the device list's. The
   * browser's own word (its user agent), not a verified one: draw it as
   * text. Absent from a key origin before D25.
   */
  name?: string;
}

// ------------------------------------------------------------------- requests

/**
 * What the dashboard asks of the frame: exactly D4's allowlist, plus
 * `status`, `unlock` and the confirmation's two reads (D5, D7). Anything else
 * is answered `refused`. `id` is the dashboard's own correlation id, echoed
 * on the reply.
 */
export type Request = { id: string } & (
  /** Whether the keys are held, without opening anything. */
  | { op: "status" }
  /** Prompts for the passkey in the frame (a top-level key-origin tab when the frame cannot), then answers the new status. */
  | { op: "unlock" }
  /** Wipes the keys in the worker and the unlock window on disk. */
  | { op: "lock" }
  | { op: "openPresence"; host: string; sealed: Uint8Array }
  | { op: "openBoard"; host: string; sealed: Uint8Array }
  /** A command's answer, or its answer record (a long answer). */
  | { op: "openAnswer"; command: string; host: string; sealed: Uint8Array }
  | { op: "openAnswerRecord"; command: string; host: string; sealed: Uint8Array }
  /** The registry's device list, whole, from entry 0: verified against the kept one, then kept sealed on the key origin. */
  | { op: "adoptDeviceList"; entries: ListEntry[] }
  /** A rotated user key generation: this browser's wrap, then every generation's wrap of the one before. */
  | { op: "adoptKeyGeneration"; wraps: KeyWraps }
  /** A GET of the device list, this browser's own wrapped key, a command's answer or its answer record. Never a POST. */
  | { op: "signRequest"; method: "GET"; target: string }
  /**
   * A host command from typed fields; the key origin builds the body, sets
   * the person as origin, seals and signs it. `ping` and `lists` are signed
   * at once (`signed`). `message`, `interrupt` and `decide` are staged
   * (`staged`) and signed only once the popup confirms them.
   */
  | { op: "hostCommand"; userId: string; to: string; command: CommandRequest }
  /** Where a staged command stands: asked again after the dashboard reconnects, or in place of waiting for the event. */
  | { op: "confirmation"; requestId: string }
  /** Withdraws a staged command that has not been confirmed. */
  | { op: "cancelConfirmation"; requestId: string }
  /**
   * The registry's side of a browser's pairing (D2, BRD-10): A's SPAKE2
   * message, A's sealed reply, or word that the pairing ended at the
   * registry (A refused the code, the pairing expired or was cancelled), which
   * ends it here. The key origin answers the first two with a
   * `PairingOutgoing` event for the dashboard to relay.
   */
  | { op: "pairingMessage"; step: "spake" | "reply"; message: Uint8Array }
  | { op: "pairingMessage"; step: "ended" }
  /**
   * The answer to a `check` (D24): a fresh pairing is open, waiting for a
   * browser, on `machine` (its device id, as the registry's
   * `initiator_device.id`). The dashboard sends nothing while none is.
   */
  | { op: "pairingMessage"; step: "open"; machine: string }
  /**
   * The machine names record (the machine names spec, R-NAME-1, R-NAME-10),
   * for Settings → Devices: `record` is what `GET
   * /v1/users/:id/records/machine_names` (signed by `signRequest`) answered,
   * null on its `404 no_record`. The key origin opens it against the pin of
   * the last good one it kept, keeps it when it is good, and answers each
   * machine on the device list as its names show it; a rolled-back, forked
   * or unchained record is refused (`refused`) and the last good one shown.
   * `tailscale` gives a machine's MagicDNS name by device id, where the
   * dashboard knows it: its Tailscale default (D7).
   */
  | { op: "namesOpen"; userId: string; record: NamesRecord | null; tailscale?: Record<string, string> }
  /**
   * A change to the machine `device`'s names, made by the person in this
   * browser (D10: never asked; D11: recorded as a browser's), on `record`
   * as `namesOpen` takes it: `signed`, a PUT to send as it is, or `refused`
   * in the CLI's code and words. On the PUT's `409 conflict`, GET the record
   * again and send `namesConflict` (R-NAME-3).
   */
  | { op: "namesWrite"; userId: string; record: NamesRecord | null; tailscale?: Record<string, string>; device: string; change: NamesChange }
  /**
   * The registry answered the last `namesWrite`'s PUT `409 conflict`:
   * `record` is the one GET answered since. The same change is made again,
   * once, on it and checked again (`signed`, sent the same way); after a
   * second conflict this answers `refused` with code `conflict`.
   */
  | { op: "namesConflict"; userId: string; record: NamesRecord | null; tailscale?: Record<string, string> }
);

/** A person record as the registry serves it: its sealed bytes (from the answer's hex) and its revision. */
export interface NamesRecord {
  sealed: Uint8Array;
  revision: number;
}

export type Op = Request["op"];

/** What the key origin says of itself: public values only. */
export interface Status {
  /** No keys in the worker: nothing opens, signs or confirms until `unlock`. */
  locked: boolean;
  /** This browser holds a device (sealed at rest) and can be unlocked. */
  paired: boolean;
  /** When the unlock lapses, milliseconds since the Unix epoch; null while locked. */
  unlockedUntil: number | null;
  /** The module's `state()`; null while locked. */
  state: State | null;
}

/** The result of each op, by name. */
export interface Results {
  status: Status;
  unlock: Status;
  lock: Status;
  openPresence: Announcement;
  openBoard: Board;
  openAnswer: HostAnswer;
  openAnswerRecord: HostAnswer;
  adoptDeviceList: State;
  adoptKeyGeneration: State;
  signRequest: SignedRequest;
  hostCommand: HostCommandResult;
  confirmation: ConfirmationState;
  cancelConfirmation: ConfirmationState;
  /** Nothing to report: what comes next arrives as a `pairing` event. */
  pairingMessage: null;
  namesOpen: NamesView;
  namesWrite: NamesOutcome;
  namesConflict: NamesOutcome;
}

/** Every `Request` has a `Results` entry, and the reverse. */
export type _OpsMatch = [Exclude<Op, keyof Results>, Exclude<keyof Results, Op>] extends [never, never] ? true : never;

export type HostCommandResult =
  | { kind: "signed"; post: CommandPost }
  | {
      kind: "staged";
      /** The id the popup is opened by, and `confirmation` is asked by. Unguessable; good for one confirmation. */
      requestId: string;
      /** The popup's URL on the key origin: `confirmUrl(keyOrigin, requestId)`, built by the key origin. */
      confirmUrl: string;
      /** The staged command lapses, milliseconds since the Unix epoch. */
      expiresAt: number;
    };

// -------------------------------------------------------------------- replies

export type Reply = {
  [K in Op]: { id: string; ok: true; op: K; result: Results[K] };
}[Op] | { id: string; ok: false; error: ProtocolError };

export interface ProtocolError {
  code: ErrorCode;
  /** The module's words, for a log and not a person: it may be a core refusal. */
  message: string;
}

export type ErrorCode =
  /** No keys held: `unlock`, then ask again. */
  | "locked"
  /** The browser holds no device, or the list does not name it. */
  | "not_paired"
  /** Not on the allowlist (an op, a request target, a command, a recipient). */
  | "refused"
  /** The request does not read: a field missing or of the wrong shape. */
  | "bad_request"
  /** The list names a newer user key generation than the one held: `adoptKeyGeneration`. */
  | "user_key_behind"
  /** The list was started over, or no longer names this browser. */
  | "device_list_refused"
  /** A staged command no one confirmed in time, or one that is not (any longer) staged. */
  | "expired"
  /** The module or the sealed storage failed. */
  | "internal";

/** Pushed on the port with no request: what changed without being asked. */
export type FrameEvent =
  | { kind: "event"; event: "confirmation"; requestId: string; outcome: Exclude<ConfirmationState, { kind: "pending" }> }
  /** The keys left the worker: Lock, sign-out, or the 24 hours. */
  | { kind: "event"; event: "locked" }
  | { kind: "event"; event: "unlocked"; status: Status }
  /** Pairing wants a message carried to the registry: see `PairingOutgoing`. */
  | { kind: "event"; event: "pairing"; outgoing: PairingOutgoing }
  /**
   * Whether the browser keeps the key origin's storage (D23): the frame asks
   * (`navigator.storage.persist()`) at every unlock, pairing's included, and
   * reads the browser's answer (`persisted()`) when it connects to a paired
   * browser. `false`: the browser may clear this browser's keys, and Settings
   * → Devices says `storageRefused(keyOrigin)`.
   */
  | { kind: "event"; event: "storage"; persisted: boolean };

/** What Settings → Devices says while the key origin's storage is not kept (D23). */
export function storageRefused(keyOrigin: string): string {
  return `This browser may clear gruntas's keys. Keep site data for ${new URL(keyOrigin).hostname} to stay paired.`;
}

// ------------------------------------------------- the confirmation handshake

/**
 * D5. A command that steers (message, interrupt) or answers a decision is
 * signed only after a click in a top-level key-origin popup, which the
 * dashboard cannot draw over, shrink or fake. The sequence:
 *
 *  1. The dashboard sends `hostCommand` for it. The key origin checks it
 *     against what it has verified and opened itself, stages it in the
 *     SharedWorker and answers `{ kind: "staged", requestId, confirmUrl, expiresAt }`.
 *     Nothing is signed.
 *  2. The dashboard shows its own "Confirm in the key window" control. The
 *     person's click on it opens `confirmUrl` with `window.open` *from that
 *     click* (a hidden frame cannot open windows). The URL carries the
 *     request id and nothing else: never the text, the target or the choice.
 *  3. The popup connects to the SharedWorker and sends `pending` with the
 *     id; the worker answers a `ConfirmationView`, whose labels the key
 *     origin built from the device list, the board and the `lists` answer it
 *     verified, never from what the dashboard sent.
 *  4. The person clicks Send or Cancel: the popup sends `confirm` or
 *     `decline`. On `confirm` the worker seals and signs the command, and the
 *     frame pushes `FrameEvent` `confirmation` to the dashboard with the
 *     `CommandPost`, which the dashboard then sends. On `decline` or after
 *     `expiresAt` the outcome is `declined` or `expired` and nothing was
 *     signed. A request id is good for one outcome.
 *
 * The dashboard may ask `confirmation` for the state at any time, and
 * `cancelConfirmation` to withdraw before the click.
 *
 * What makes the popup the person's and not the dashboard's (BRD-4), all of it
 * the key origin's to ship and to test:
 *
 *  - `/confirm` is served with `Content-Security-Policy: frame-ancestors 'none'`
 *    and `Cross-Origin-Opener-Policy: same-origin`, so the dashboard cannot
 *    frame it, overlay it or keep a handle on it; the dashboard opens it with
 *    `noopener`, and the page refuses to arm itself unless `window.top === window`.
 *  - Its Send does not arm until the window is at least a usable size and has
 *    been visible and focused for a moment, and takes a deliberate input (a
 *    key, or a typed word), not one stray click.
 *  - Every label is inert text: the session summary and the decision title are
 *    an agent's words (from the board and the `lists` answer), so they are
 *    cleaned as `lists::clean` cleans them, capped, and never HTML.
 *  - The module cannot enforce any of this: `BrowserDevice.sealHostCommand`
 *    signs a steer or a decision answer on any call. The gate is the worker,
 *    which seals a staged command only after `confirm` from the popup and
 *    never on the frame's word.
 */
export type ConfirmationState =
  | { kind: "pending" }
  | { kind: "confirmed"; post: CommandPost }
  | { kind: "declined" }
  | { kind: "expired" };

/** What the popup shows: every label from data the key origin verified. */
export interface ConfirmationView {
  requestId: string;
  action: "message" | "interrupt" | "decide";
  /** The machine the command goes to, as the verified device list names it. */
  target: { id: string; name: string; os: string };
  /** The session, for a message or an interrupt: its id, and its summary as the verified board gives it. */
  session?: { id: string; summary?: string };
  /** The decision, for a decide: its id, and its title as the verified `lists` answer gives it. */
  decision?: { id: string; title?: string };
  /** The message text, exactly as it will be sent. */
  text?: string;
  /** The answer chosen, exactly as it will be sent; `label` is the option's text from the verified decision. */
  choice?: { option: string; label?: string } | { text: string };
  expiresAt: number;
}

/** Popup → SharedWorker. */
export type PopupRequest = { id: string } & (
  | { op: "pending"; requestId: string }
  | { op: "confirm"; requestId: string }
  | { op: "decline"; requestId: string }
);

export type PopupReply =
  | { id: string; ok: true; op: "pending"; result: ConfirmationView }
  | { id: string; ok: true; op: "confirm" | "decline"; result: { kind: "confirmed" | "declined" } }
  | { id: string; ok: false; error: ProtocolError };

/** The popup's URL on the key origin, carrying the request id and nothing else. */
export function confirmUrl(keyOrigin: string, requestId: string): string {
  return `${keyOrigin}/confirm#${encodeURIComponent(requestId)}`;
}

/**
 * D25: the restore page's URL on the key origin, `/restore`, which the
 * dashboard opens as a top-level window from the person's click on "Use your
 * passkey" (offered before "Pair this browser"), as it opens the pairing
 * page: with `noopener`, never in the key frame, which prompts for no
 * passkey to restore. The page restores this browser from the person's
 * synced passkey in one prompt (D11); once it is restored, the frame pushes
 * `unlocked`, whose status is paired. When nothing restores (lock mode keeps
 * no blob, or the browser was removed), the page offers "Pair this browser":
 * `pair`, when given, is what the dashboard would open the pairing page
 * with (the person, and the machine showing a code), carried in the fragment
 * as /pair's is, so the page links straight to it; without it, the page
 * points the person to Settings → Devices. `pair.userId` is the person's
 * registry user id, and `pair.machineId` must be the 32-hex (lowercase)
 * device id of the machine showing the code, exactly as /pair expects: the
 * page drops a fragment that isn't, and links nothing.
 */
export function restoreUrl(keyOrigin: string, pair?: { userId: string; machineId: string }): string {
  return pair ? `${keyOrigin}/restore#user=${encodeURIComponent(pair.userId)}&machine=${encodeURIComponent(pair.machineId)}` : `${keyOrigin}/restore`;
}

// ------------------------------------------------------------------- pairing

/**
 * D2, BRD-10. The pairing page (a top-level key-origin tab, device B) makes
 * no network request: it hands its pairing messages to the worker, the frame
 * pushes them to the dashboard as `PairingOutgoing`, and the dashboard relays
 * them through the registry on the person's session. A's messages come back
 * the other way as `Request`-shaped `pairingMessage`s on the frame's port.
 */
export type PairingOutgoing =
  | { step: "hello" | "confirmation" | "acknowledgement"; message: Uint8Array }
  /**
   * D24: is a pairing open? Asked every 3 s, for up to 10 minutes, once the
   * page has said "No code is waiting". The dashboard looks (the registry's
   * `GET /v1/users/:id/pairing`) and, when one is open and no browser has
   * joined it, answers `pairingMessage` `open` with its machine. So the
   * dashboard goes on relaying the frame's `check`s after it has sent
   * `ended`.
   */
  | { step: "check" };

/** Dashboard → frame, with A's message as the registry served it. */
export type PairingIncoming = Extract<Request, { op: "pairingMessage" }>;

/** Pairing page → SharedWorker. The code is typed on the key origin and goes nowhere else. */
export type PairingPageRequest = { id: string } & (
  /** The new passkey's credential id and the key its PRF output derives: the first message, before the worker keeps anything. */
  | { op: "enroll"; credentialId: Uint8Array; key: CryptoKey }
  /**
   * `approvalSeed`: this browser's approval key's seed (the passkey's PRF
   * under the approval salt), whose fingerprint rides in the pairing for the
   * machine to pin (onboarding spec D9). Wiped once the hello is made.
   */
  | { op: "pairBegin"; name: string; os: string; userId: string; aDevice: string; code: string; approvalSeed?: Uint8Array }
  | { op: "pairCancel" }
  /** D24: after `none`, asks the dashboard whether a pairing has opened (`PairingOutgoing` `check`). */
  | { op: "pairCheck" }
  /** Once paired: the signed PUT of the restore blob the pairing sealed (the onboarding-link spec, D11), or null when it sealed none (lock mode). */
  | { op: "restorePublish" }
);

export type PairingPageEvent =
  | { kind: "pairing"; state: "waiting" }
  /** Paired: `account` is the one the pairing machine named, as the pairing authenticated it (R-ONB2-13); null when it named none. */
  /** `approval`: whether the pairing carried this browser's approval key for the machine to pin (D9). */
  /** `restore`: what the pairing did about the restore blob (D11, `Paired.restore`), for the page to say. */
  | { kind: "pairing"; state: "paired"; account?: string | null; approval?: boolean; restore?: RestoreBlob }
  /**
   * D24: the pairing ended before A answered the hello: no pairing was open,
   * or the one the dashboard joined had ended. No code is waiting; the code
   * typed was never checked.
   */
  | { kind: "pairing"; state: "none" }
  /** D24: a fresh pairing opened, on `machine`: the page asks for its code. */
  | { kind: "pairing"; state: "open"; machine: string }
  /** Ended: the code is used up, and the person asks A for a new one. */
  | { kind: "pairing"; state: "failed"; error: ProtocolError };
