// The Gruntas tab's work (the Telegram spec, D9, D10, D11, D15): the
// registry reached from the Mini App with requests the module signed as
// this device (no session exists inside Telegram), the person's request to
// the assistant sealed end to end as a host command, and the assistant
// record changed through the module's attributed writes.
//
// Nothing here holds a key. The worker seals, signs and opens
// (`assistant/ops.ts`); a step-up act asks `stepUp` for the approval seed,
// which a second Face ID derives, at the moment of the act, and hands it to
// the worker, which wipes it. No step-up write is sent without it.

import type { AssistantView, CommandPost, CommandRequest, HostAnswer, RecordPut, RecordWrite, RingPreferences, SignedRequest } from "gruntas-wasm";

/** What the tab asks of the worker: `Vault.call`. */
export interface Worker {
  call<T = unknown>(op: string, fields?: Record<string, unknown>, transfer?: Transferable[]): Promise<T>;
}

export class RegistryError extends Error {
  readonly status: number;
  readonly code: string;
  constructor(status: number, code: string, message: string) {
    super(message);
    this.status = status;
    this.code = code;
  }
}

export const unhex = (h: string): Uint8Array => Uint8Array.from(h.match(/../g) ?? [], (x) => parseInt(x, 16));

/** The writes that ask a second Face ID (D10). */
const STEP_UP = new Set<RecordWrite["type"]>(["approvePlan", "acceptRule", "deleteRule", "renewLease", "resume"]);

export const isStepUp = (w: RecordWrite): boolean => STEP_UP.has(w.type);

/** How long the tab waits on an answer: an assistant run takes minutes. */
const ANSWER_MS = 15 * 60_000;

/** The registry, as the Mini App reaches it: each request as the module signed it, no cookie. */
export class Registry {
  private readonly api: string;
  private readonly fetcher: typeof fetch;

  constructor(api: string, fetcher: typeof fetch = fetch.bind(globalThis)) {
    this.api = api;
    this.fetcher = fetcher;
  }

  /**
   * `r` sent; its JSON, or null for a read that found nothing (204, 404).
   * A refusal is said by its status and code alone: the registry's own
   * words are never drawn in the key origin's page.
   */
  async send<T>(r: SignedRequest): Promise<T | null> {
    const headers: Record<string, string> = { ...r.headers };
    if (r.body !== null) headers["content-type"] = "application/json";
    const res = await this.fetcher(this.api + r.target, { method: r.method, credentials: "omit", cache: "no-store", headers, body: r.body ?? undefined });
    if (r.method === "GET" && (res.status === 204 || res.status === 404)) return null;
    const body = (await res.json().catch(() => ({}))) as { error?: { code?: unknown } };
    if (!res.ok) {
      const code = typeof body.error?.code === "string" && /^[a-z_]{1,40}$/.test(body.error.code) ? body.error.code : "refused";
      throw new RegistryError(res.status, code, `the registry refused it (${res.status} ${code})`);
    }
    return body as T;
  }
}

interface Stored {
  sealed: Uint8Array | null;
  revision: number;
}

export class Gruntas {
  private readonly worker: Worker;
  private readonly registry: Registry;
  private readonly userId: string;
  private readonly stepUp: (reason: string) => Promise<Uint8Array>;
  private readonly sleep: (ms: number) => Promise<void>;

  /**
   * @param stepUp a fresh Face ID and the approval seed it derives (`biometry.approvalSeed`).
   */
  constructor(worker: Worker, registry: Registry, userId: string, stepUp: (reason: string) => Promise<Uint8Array>, sleep: (ms: number) => Promise<void> = (ms) => new Promise((r) => setTimeout(r, ms))) {
    this.worker = worker;
    this.registry = registry;
    this.userId = userId;
    this.stepUp = stepUp;
    this.sleep = sleep;
  }

  private async get<T>(target: string): Promise<T | null> {
    return this.registry.send<T>(await this.worker.call<SignedRequest>("gruntasSign", { target }));
  }

  private async record(kind: "assistantV2" | "notebook"): Promise<Stored> {
    const r = await this.get<{ record: { sealed: string; revision: number } }>(`/v1/users/${this.userId}/records/${kind}`);
    return r ? { sealed: unhex(r.record.sealed), revision: r.record.revision } : { sealed: null, revision: 0 };
  }

  /** The assistant as it stands: the record and the notebook, opened. */
  async view(): Promise<AssistantView> {
    const [record, notebook] = await Promise.all([this.record("assistantV2"), this.record("notebook")]);
    return this.worker.call<AssistantView>("gruntasOpen", { userId: this.userId, record: record.sealed, recordRevision: record.revision, notebook: notebook.sealed, notebookRevision: notebook.revision });
  }

  /** `command` to machine `to`, and its answer when it comes. */
  async command(to: string, command: CommandRequest, waitMs = ANSWER_MS): Promise<HostAnswer> {
    const post = await this.worker.call<CommandPost>("gruntasCommand", { userId: this.userId, to, command });
    await this.registry.send(post.request);
    const at = `/v1/users/${this.userId}/devices/${post.to}/commands/${post.commandId}`;
    const deadline = Date.now() + waitMs;
    for (let every = 500; Date.now() < deadline; every = Math.min(every * 1.5, 3000)) {
      const r = await this.get<{ command: { answered: boolean; answer: string | null } }>(at);
      if (r?.command.answered && r.command.answer) {
        const answer = await this.worker.call<HostAnswer>("gruntasAnswer", { command: post.commandId, host: post.to, sealed: unhex(r.command.answer) });
        if (answer.type !== "recorded") return answer;
        const rec = await this.get<{ answer_record: { sealed: string } }>(`${at}/answer_record`);
        if (!rec) throw new RegistryError(404, "no_answer_record", "the answer was too big for the registry to keep");
        return this.worker.call<HostAnswer>("gruntasAnswer", { command: post.commandId, host: post.to, sealed: unhex(rec.answer_record.sealed), record: true });
      }
      await this.sleep(every);
    }
    throw new RegistryError(408, "no_answer", "the machine did not answer in time: it may be off, or offline");
  }

  /**
   * The assistant record changed as `w` says, against the revision read
   * now. A step-up write asks the second Face ID first (`reason` is what
   * Telegram's dialog says), and nothing is written without it. Another
   * write landing first is read again and the change made once more.
   */
  async write(w: RecordWrite, reason = ""): Promise<void> {
    for (let attempt = 0; ; attempt++) {
      const record = await this.record("assistantV2");
      const seed = isStepUp(w) ? await this.stepUp(reason) : new Uint8Array();
      let put: RecordPut;
      try {
        put = await this.worker.call<RecordPut>("gruntasWrite", { userId: this.userId, sealed: record.sealed, revision: record.revision, write: w, seed }, seed.length ? [seed.buffer as ArrayBuffer] : []);
      } finally {
        // Handed over, its buffer moved to the worker, which wipes it; else wiped here.
        if (seed.buffer.byteLength) seed.fill(0);
      }
      try {
        await this.registry.send(put.request);
        return;
      } catch (e) {
        if (!(e instanceof RegistryError && e.code === "record_conflict") || attempt > 0) throw e;
      }
    }
  }

  async preferences(): Promise<RingPreferences | null> {
    return (await this.get<{ preferences: RingPreferences }>(`/v1/users/${this.userId}/ring_preferences`))?.preferences ?? null;
  }

  async savePreferences(p: RingPreferences): Promise<void> {
    await this.registry.send(await this.worker.call<SignedRequest>("gruntasPreferences", { userId: this.userId, preferences: p }));
  }
}
