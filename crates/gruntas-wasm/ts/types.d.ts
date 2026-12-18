// The values `BrowserDevice` takes and returns (BRD-2). Spliced into the
// generated declarations (src/lib.rs); camelCase throughout, as the module
// writes them. A field the core marks optional is absent or null.

/** The slots a browser device keeps: the keystore's own, minus the account key it never holds. */
export type SlotName = "device" | "signing" | "user-keys" | "device-list";

/** One slot as the keystore wrote it, for the caller to seal and keep before it relies on it. `null`: the slot was emptied. */
export interface SlotWrite {
  slot: SlotName;
  bytes: Uint8Array | null;
}

/** Public values only; never a key. */
export interface Identity {
  /** This device's id, 32 lowercase hex digits. */
  id: string;
  devicePublic: string;
  signingPublic: string;
}

export type DeviceKind = "device" | "recovery" | "browser";

/** A device on the verified list, as a confirmation names it. */
export interface DeviceSummary {
  id: string;
  name: string;
  os: string;
  kind: DeviceKind;
  /** This browser. */
  own: boolean;
}

/** What the module holds. `paired` means the user keys and the device list are held and agree. */
export interface State {
  device: Identity | null;
  paired: boolean;
  heldGeneration: number | null;
  /** Above `heldGeneration` after a rotation: fetch this browser's wrap and call `adoptKeyGeneration`. */
  listGeneration: number | null;
  listSeq: number | null;
  devices: DeviceSummary[];
}

/** A pairing whose reply checked and was kept in memory. Seal and keep `takeWrites()`, then `pairAcknowledge()` and send that to A. */
export interface Paired {
  seq: number;
  generation: number;
  devices: DeviceSummary[];
  /** The account the pairing machine is signed in as, as the pairing authenticated it; null when it sent none. */
  account: string | null;
  /** Whether the pairing carried this browser's approval key for the machine to pin: false from an older CLI, or the byte stripped. */
  approval: boolean;
  /**
   * What the pairing did about the restore blob (onboarding-link spec D11): `sealed`, for `signRestoreBlob` to publish;
   * else none, and why: `lockMode` (the machine said lock mode is on), `noApprovalKey`, or `tooLarge` (over the registry's 4096 bytes).
   */
  restore: RestoreBlob;
}

/** What a pairing did about this browser's restore blob (`Paired.restore`). */
export type RestoreBlob = "sealed" | "lockMode" | "noApprovalKey" | "tooLarge";

/** Who a restore blob says this browser is (`restoreOpen`): the person, whose device list to read next, and the account its pairing named. */
export interface Restored {
  userId: string;
  account: string | null;
  /** The browser it restores: its own key wrap is the other read the restore signs. */
  device: string;
}

/** One entry of the registry's device list, as it serves it (hex). */
export interface ListEntry {
  entry: string;
  signatures: string;
}

/** This browser's wrap of the generation the list names, and every generation's `wrapped_previous` (hex, generation 1 has none). */
export interface KeyWraps {
  generation: number;
  wrappedKey: string;
  links: string[];
}

/** What the dashboard may ask of a host, as typed fields. The origin is the person's, set by the module. */
export type CommandRequest =
  | { type: "ping"; session?: string | null }
  | { type: "lists"; project?: string | null; key?: string | null; page?: string | null }
  | { type: "decide"; decision: string; choice: { option: string } | { text: string }; approval?: Approval; via?: string | null }
  | { type: "message"; session: string; text: string; via?: string | null }
  | { type: "interrupt"; session: string; via?: string | null }
  | { type: "read"; session: string; page?: string | null }
  | { type: "ring"; nonce: string }
  | { type: "assistantRequest"; text: string }
  | { type: "ledger"; page?: string | null }
  | { type: "lower"; setting: "remote" | "steer" | "decide" | "permissions"; value: string }
  | { type: "continue"; session: string; project: string; via?: string | null };

/** A signed request, for the dashboard to send as it is. */
export interface SignedRequest {
  method: "GET" | "POST" | "PUT";
  /** Path and query as sent, with the API's `/v1`. */
  target: string;
  /** The body as sent; null for a GET. */
  body: string | null;
  headers: {
    "X-Krowk-Device": string;
    "X-Krowk-Timestamp": string;
    "X-Krowk-Signature": string;
    "X-Krowk-Signature-Version": "2";
  };
}

/** A sealed command, signed as the POST that carries it. Poll its answer by `commandId`. */
export interface CommandPost {
  commandId: string;
  to: string;
  request: SignedRequest;
}

/** JSON the core leaves open (a tool's input, a provider's blob). */
export type Json = null | boolean | number | string | Json[] | { [key: string]: Json };

/** A host's presence (`presence::Announcement`). */
export interface Announcement {
  device: string;
  name: string;
  os: string;
  version: string;
  onlineSinceMs: number;
  instances: AnnouncedInstance[];
  directories: string[];
  sessions: string[];
  capacity?: Capacity | null;
  repositories: { directory: string; origin: string }[];
  accepting: boolean;
  /** What kind of machine it is, where its OS says so; absent when not known (and for a value this module does not know). */
  form?: Form;
  /** Its auto-upgrade; absent from a machine older than auto-upgrade, which shows nothing, never off. */
  autoUpgrade?: AutoUpgrade;
}

/** A machine's auto-upgrade, as its presence announces it (`presence::AutoUpgrade`). */
export interface AutoUpgrade {
  /** `other` for a state this module does not know. */
  state: "on" | "asap" | "off" | "paused" | "blocked" | "unsupported" | "other";
  /** Why it is blocked or unsupported. */
  reason?: string;
  /** The release staged, waiting for a restart. */
  staged?: string;
  /** When the restart onto it is due at the earliest, ms since the Unix epoch. */
  restartDueMs?: number;
}

/** The shape of a machine, as its presence announces it (`presence::Form`). */
export type Form = "desktop" | "laptop" | "mini";

export interface AnnouncedInstance {
  name: string;
  kind: string;
  ready: boolean;
  state: string;
  fix?: string | null;
  models: string[];
  limit?: Json | null;
}

export interface Capacity {
  cores: number;
  load1m: number;
  freeMemory: number;
  memoryPressure?: number | null;
  buildSlots: { inUse: number; total: number };
  agentSlots: { inUse: number; total: number };
}

export type TaskState =
  | "TASK_STATE_SUBMITTED"
  | "TASK_STATE_WORKING"
  | "TASK_STATE_COMPLETED"
  | "TASK_STATE_FAILED"
  | "TASK_STATE_CANCELED"
  | "TASK_STATE_INPUT_REQUIRED"
  | "TASK_STATE_REJECTED"
  | "TASK_STATE_AUTH_REQUIRED"
  | "TASK_STATE_UNSPECIFIED";

/** An A2A Message as far as status uses it (`status::Message`); the extension's report rides in `metadata`. */
export interface TaskMessage {
  messageId: string;
  role?: Json;
  parts?: Json;
  metadata?: Json;
  [key: string]: Json | undefined;
}

/** A session's A2A Task (`status::Task`). */
export interface Task {
  /** The session id. */
  id: string;
  status: { state: TaskState; message?: TaskMessage | null; timestamp: string };
  history?: TaskMessage[];
  metadata: Json;
}

/** A machine's status board (`status::Board`). */
export interface Board {
  device: string;
  publishedAt: string;
  sessions: string[];
  tasks: Task[];
  /** The machine's processor load over the last six hours, oldest first, a sample every ten minutes (at most 37). Absent when it has none. */
  loadHistory?: LoadSample[];
}

/** One sample of a machine's load (`status::LoadSample`): in use ÷ in all, as a whole percent; its processor's 1-minute load average over its cores, in hundredths. */
export interface LoadSample {
  /** When it was taken, RFC 3339, the machine's clock. */
  at: string;
  inUse: number;
  total: number;
  /** 0 to 100. */
  percent: number;
}

/** A host's answer to a command (`host_command::HostAnswer`). `lists` and `decided` carry the `lists` module's shapes, left open here. */
export type HostAnswer =
  | { type: "started"; sessionId: string }
  | { type: "taken"; sessionId: string }
  | { type: "refused"; code: string; message: string }
  | { type: "pong"; session?: { health: string; lastActivity?: string | null; at: string } | null; remote?: "off" | "answer" | "steer" | "full" }
  | { type: "recorded" }
  | { type: "page"; session: string; text: string; next?: string | null }
  | { type: "changes"; since: string; at: string; changes: Json[] }
  | { type: "delivered"; session: string }
  | { type: "lists"; [key: string]: Json }
  | { type: "decided"; [key: string]: Json }
  | { type: "ring"; class: string; item: RingItem; at: string; remote?: "off" | "answer" | "steer" | "full" }
  | { type: "reply"; text: string; plan?: string | null; brief?: string | null }
  | { type: "ledger"; entries: LedgerEntry[]; next?: string | null }
  | { type: "lowered"; setting: string; value: string }
  | { type: "addEnded"; outcome: string };

/** What a ring's nonce named, on the machine that rang (`ring::Item`): a hint for what to open, never authority. */
export type RingItem =
  | { what: "decision"; decision: string; project: string; list: string }
  | { what: "list"; project: string; list: string }
  | { what: "session"; session: string }
  | { what: "brief"; brief: string }
  | { what: "wrap"; wrap: string }
  | { what: "planStep"; plan: string; step: number }
  | { what: "plan"; plan: string }
  | { what: "ruleProposal"; proposal: string }
  | { what: "rule"; rule: string };

/** The assistant's recommendation for one open decision, from the notebook (`assistant::StoredRecommendation`). */
export interface StoredRecommendation {
  /** The machine that owns the decision, hex. */
  machine: string;
  decision: string;
  option: string;
  why: string;
  evidence?: string[];
}

/** One entry of the assistant's ledger: a call a run made. `summary` and `why` are a run's words, untrusted. */
export interface LedgerEntry {
  seq: number;
  at: string;
  run: string;
  tool: string;
  summary: string;
  outcome: string;
  why?: string | null;
  prev?: string | null;
}

/** A rule of the assistant record, as an approval signs it. */
export interface Rule {
  id: string;
  project: string;
  kind: string;
  list?: string | null;
  labels: string[];
  answer: string;
  statement: string;
  acceptedAt: string;
}

/** A step-up act (Telegram spec, D10), as the approval key signs it. Hashes are 64 lowercase hex digits. */
export type Act =
  | { type: "plan"; steps: string[]; approvedAt: string }
  | { type: "ruleAccept"; rule: Rule }
  | { type: "ruleDelete"; rule: Rule }
  | { type: "lease"; lapses: string }
  | { type: "resume"; day: string }
  | { type: "permission"; inputHash: string };

/** An approval: the approval key's public half and its signature over the act, each lowercase hex. */
export interface Approval {
  key: string;
  signature: string;
}

/**
 * The `AddMachine` act (the onboarding-link spec, D7 step 3), as the approval key signs it: the person, the add
 * link's request (its route), the kind (only a machine is signed), the link's key hash (16 symbols), the new
 * machine's proposed name and OS, and when it lapses, RFC 3339 in UTC in whole seconds, at most 10 minutes ahead.
 */
export interface AddMachine {
  person: string;
  request: string;
  kind: "machine";
  keyHash: string;
  name: string;
  os: string;
  expires: string;
}

/** A browser's write of the assistant record (Telegram spec, D11, D14). Step-up writes (approvePlan, acceptRule, deleteRule, renewLease, resume) are made with the approval key; times are `HH:MM`, 24-hour. */
export type RecordWrite =
  | { type: "approvePlan"; plan: string; steps: string[] }
  | { type: "acceptRule"; rule: Rule }
  | { type: "deleteRule"; rule: string }
  | { type: "renewLease" }
  | { type: "resume" }
  | { type: "off" }
  | { type: "focus"; focus: string | null }
  | { type: "times"; briefAt: string | null; wrapAt: string | null };

/** A write of the assistant record, ready to send: the revision it writes, the one it replaces, and the signed PUT. */
export interface RecordPut {
  revision: number;
  replaces: number;
  request: SignedRequest;
}

/** An approval key published: the entry for the person's `approvalKeys` record (hex), and the key's fingerprint, which the device shows under Settings. */
export interface ApprovalPublication {
  published: { device: string; key: string; signature: string };
  fingerprint: string;
}

/** The desktop's approval key put into the person's `approvalKeys` record: the signed PUT, the revision it writes and the one it replaces, and the key's fingerprint. */
export interface ApprovalRecordPut {
  fingerprint: string;
  revision: number;
  replaces: number;
  request: SignedRequest;
  /** The record already holds this key as this device published it: the PUT changes nothing, and needn't be sent. */
  unchanged: boolean;
}

/** One step of a plan, exactly what the designated machine sends, to whom. `machine` is a device id. */
export type Step =
  | { type: "message"; machine: string; session: string; text: string }
  | { type: "interrupt"; machine: string; session: string }
  | { type: "delegate"; machine: string; repository: string; directory: string; harness: string; account: string; model: string; text: string };

/** A rule the assistant proposes: every field but the statement derived from two answers. */
export interface RuleProposal {
  id: string;
  project: string;
  kind: string;
  labels: string[];
  answer: string;
  statement: string;
  from: string[];
  proposedAt: string;
}

/** The assistant as the Mini App's Gruntas tab shows it (`openAssistant`, Telegram spec D9). */
export interface AssistantView {
  revision: number;
  epoch: number;
  on: boolean;
  designated: string | null;
  reach: string[];
  since: string | null;
  lapses: string | null;
  renewalDue: boolean;
  focus: string | null;
  briefAt: string | null;
  wrapAt: string | null;
  paused: { reason: string; since: string } | null;
  rules: Rule[];
  proposals: RuleProposal[];
  plans: { id: string; proposedAt: string; steps: Step[]; hashes: string[] }[];
  approved: string[];
  brief: { id: string; at: string; text: string; wrap?: boolean } | null;
  notebookRefused: string | null;
  /** Gruntas's recommendations for open decisions, from the notebook (the inbox's Needs you). */
  recommendations: StoredRecommendation[];
}

/** The person's ring preferences (Telegram spec D8): each class on or off by its wire name, quiet hours (`HH:MM`) and the loud rings an hour; null turns either off. */
export interface RingPreferences {
  classes: Record<string, boolean>;
  quiet: { from: string; to: string } | null;
  budget: number | null;
  timeZone: string;
}

/**
 * An answer's progress (central state D19): sent, queued for the holder's machine, accepted or refused by it; or,
 * said by this reader and never by the holder, replaced by a later answer or set aside (expired, retracted, not
 * verifying).
 */
export interface Progress {
  /** The answer id, hex. */
  answer: string;
  state: "sent" | "queued" | "accepted" | "refused" | "replaced" | "set_aside";
  /** A person's answer, or an agent's; null when unknown. */
  by: "person" | "agent" | null;
  choice: { option: string } | { text: string } | null;
  /** This browser gave it. */
  mine: boolean;
  /** Why it was refused, replaced or set aside, in words. */
  reason: string | null;
}

/** One decision of a list in the store, folded. `decision` is the `lists` module's shape, left open here. */
export interface StoreDecision {
  decision: Record<string, unknown>;
  effective: Progress | null;
  answers: Progress[];
}

/** A list in the store. `list` is the `lists` module's shape, left open here. */
export interface StoreList {
  /** Its record id, hex. */
  id: string;
  list: Record<string, unknown>;
  decisions: StoreDecision[];
  holderDevice: string | null;
  holderName: string | null;
  holderOnline: boolean;
  /** How long the holder's machine has been offline, ms. */
  holderOfflineMs: number | null;
  /** Offline ten minutes or more: Continue on another machine is offered. */
  continueOffered: boolean;
}

/** A machine as the store shows it. */
export interface StoreMachine {
  device: string;
  name: string;
  /** It has a head in the store. */
  capable: boolean;
  /** Its head was written within the presence lapse. */
  fresh: boolean;
  headMs: number | null;
  board: Board;
}

/** What the inbox draws from the central store. */
export interface StoreView {
  /** The feed's cursor, to ask with next. */
  cursor: number;
  /** A page was cut at its size: ask again at once. */
  more: boolean;
  /** The store's id key is held, so lists and sessions read. */
  keyed: boolean;
  machines: StoreMachine[];
  lists: StoreList[];
  problems: string[];
}

/** An answer intent, signed as the PUT that writes it. */
export interface AnswerPut {
  answer: string;
  request: SignedRequest;
}

/** A change to one machine's names (the machine names spec, D9, D11): what Settings → Devices asks. An alias is kept as its handle. */
export type NamesChange =
  | { op: "rename"; name: string }
  | { op: "clear" }
  | { op: "undo" }
  | { op: "aliasAdd"; alias: string }
  | { op: "aliasRemove"; alias: string };

/** One machine on the device list, as its names show it (R-NAME-4, R-NAME-10). */
export interface NamesMachine {
  device: string;
  /** The display name, else the Tailscale default, else the chain name. */
  name: string;
  /** `name` is one the person chose. */
  chosen: boolean;
  /** What is typed to reach it; null when nothing usable is left of its name, and it answers to its chain name. */
  handle: string | null;
  aliases: string[];
  /** Handles a change replaced, still answered to for 7 days (D11). */
  retired: string[];
  /** The name it joined the device list with, which never changes. */
  chainName: string;
  /** The first label of its MagicDNS name, when it was given one. */
  tailscale: string | null;
  /** The last change to it can be undone, once. */
  undo: boolean;
}

/** The machine names record as this browser holds it. */
export interface NamesView {
  /** The revision held; 0: none was ever written. */
  revision: number;
  machines: NamesMachine[];
  /** Why the record the registry serves was refused (a rollback, a fork, a broken chain), the last good one shown instead; null when it was taken. */
  refused: string | null;
}

/** A names write: signed, for the caller to send as it is; or refused, in the CLI's words. */
export type NamesOutcome =
  | {
      outcome: "signed";
      revision: number;
      replaces: number;
      request: SignedRequest;
      /** What the change says: `Renamed old-box to "Elvinas' Mac" (elvinas-mac).` */
      message: string;
      /** What the ring says (D11), naming a browser as who made it. */
      ring: string;
    }
  /** The change changes nothing (an alias the machine has, the name it shows): nothing to send, nothing rung. */
  | { outcome: "unchanged"; message: string }
  | {
      outcome: "refused";
      /** A name's refusal (`name_taken`, `reserved_handle`, …, as the shared vectors name them), `names_refused` (the record held is refused), `unsealed` (this browser could not seal it) or `conflict` (another write landed first twice running, R-NAME-3). */
      code: string;
      message: string;
    };
