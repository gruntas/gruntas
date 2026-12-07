// The Gruntas tab's operations in the Mini App's worker (the Telegram spec,
// D9, D10, D11): what `tg/worker.ts` answers for the tab, each through
// `Keys.use`, so they run only while the keys are unlocked.
//
//   gruntasCommand {userId, to, command}   an assistantRequest, ledger or lower, sealed and signed
//   gruntasSign {target}                   a GET the module signs (records, answers, preferences)
//   gruntasAnswer {command, host, sealed, record}  a host's answer, or its answer record, opened
//   gruntasOpen {userId, record, recordRevision, notebook, notebookRevision}  the assistant, opened
//   gruntasWrite {userId, sealed, revision, write, seed}  the assistant record changed, signed
//   gruntasPreferences {userId, preferences}  the ring preferences, signed
//   gruntasBindTelegram {userId, initData}    this Telegram account bound to the person (D15), signed
//
// A step-up write (a plan approved, a rule accepted or deleted, the lease
// renewed, resume) is refused here without the approval seed a second Face
// ID derived (`biometry.approvalSeed`), as the module refuses it; the seed
// is wiped whatever happens. The rest take no seed, and are refused one.

import type { CommandRequest, RecordWrite } from "gruntas-wasm";
import { KeyError, type Keys } from "../worker/keys";

/** The commands the tab sends; the other tabs send their own. */
export const TAB_COMMANDS = ["assistantRequest", "ledger", "lower"] as const;

/** The writes that widen what the assistant may do, or ask a Face ID all the same (a rule's deletion, D10). */
export const STEP_UP_WRITES = ["approvePlan", "acceptRule", "deleteRule", "renewLease", "resume"] as const;

const text = (v: unknown): v is string => typeof v === "string";
const revision = (v: unknown): v is number => typeof v === "number" && Number.isSafeInteger(v) && v >= 0;
const bytesOrNull = (v: unknown): v is Uint8Array | null => v === null || v instanceof Uint8Array;

function bad(what: string): never {
  throw new KeyError("bad_request", what);
}

/** The tab's operation `m`, answered; undefined for an operation that is not the tab's. */
export function gruntasOp(k: Keys, m: Record<string, unknown>): Promise<unknown> | undefined {
  switch (m.op) {
    case "gruntasCommand": {
      const { userId, to, command } = m;
      const c = command as CommandRequest | null;
      if (!text(userId) || !text(to) || typeof c !== "object" || c === null) bad("gruntasCommand takes a user, a machine and a command");
      if (!(TAB_COMMANDS as readonly string[]).includes(c.type)) throw new KeyError("refused", `the Gruntas tab sends no ${String(c.type)}`);
      return k.use((d) => d.sealHostCommand(userId, to, c, Date.now()));
    }
    case "gruntasSign": {
      const { target } = m;
      if (!text(target)) bad("gruntasSign takes a target");
      return k.use((d) => d.signRequest("GET", target, Date.now()));
    }
    case "gruntasAnswer": {
      const { command, host, sealed, record } = m;
      if (!text(command) || !text(host) || !(sealed instanceof Uint8Array)) bad("gruntasAnswer takes a command, a host and the sealed bytes");
      return k.use((d) => (record === true ? d.openAnswerRecord(command, host, sealed) : d.openAnswer(command, host, sealed)));
    }
    case "gruntasOpen": {
      const { userId, record, recordRevision, notebook, notebookRevision } = m;
      if (!text(userId) || !bytesOrNull(record) || !bytesOrNull(notebook) || !revision(recordRevision) || !revision(notebookRevision)) bad("gruntasOpen takes a user and the two records, each with its revision");
      return k.use((d) => d.openAssistant(userId, record ?? undefined, recordRevision, notebook ?? undefined, notebookRevision, Date.now()));
    }
    case "gruntasWrite":
      return write(k, m);
    case "gruntasPreferences": {
      const { userId, preferences } = m;
      if (!text(userId) || typeof preferences !== "object" || preferences === null) bad("gruntasPreferences takes a user and the preferences");
      return k.use((d) => d.signPreferences(userId, preferences as never, Date.now()));
    }
    case "gruntasBindTelegram": {
      const { userId, initData } = m;
      if (!text(userId) || !text(initData)) bad("gruntasBindTelegram takes a user and Telegram's launch data");
      return k.use((d) => d.signTelegramBinding(userId, initData, Date.now()));
    }
    default:
      return undefined;
  }
}

async function write(k: Keys, m: Record<string, unknown>): Promise<unknown> {
  const { userId, sealed, revision: rev, write: w, seed } = m;
  const given = seed instanceof Uint8Array ? seed : new Uint8Array();
  try {
    const change = w as RecordWrite | null;
    if (!text(userId) || !bytesOrNull(sealed) || !revision(rev) || typeof change !== "object" || change === null) bad("gruntasWrite takes a user, the record, its revision and the write");
    const stepUp = (STEP_UP_WRITES as readonly string[]).includes(change.type);
    if (stepUp && given.length !== 32) throw new KeyError("refused", "this needs a fresh Face ID: a step-up");
    if (!stepUp && given.length !== 0) throw new KeyError("refused", "this write takes no approval key");
    return await k.use((d) => d.recordWrite(userId, sealed ?? undefined, rev, change, given, Date.now()));
  } finally {
    given.fill(0);
  }
}
