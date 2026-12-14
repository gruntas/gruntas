// Pairing's messages between the Mini App's worker and the registry (the
// Telegram spec, D6): under the pairing session's id alone, since no
// session cookie exists inside Telegram. The registry's route is
// `/v1/telegram/pairing/<session>` (the registry train builds it; the dev
// registry stands in), and every request is a simple one: a GET, or a POST
// of text, so no preflight goes out. Nothing here carries the code: the
// URLs hold the session's id, and the bodies the module's messages.

import { hex } from "./launch.ts";

export interface Served {
  state: string;
  user_id: string;
  initiator_device: { id: string; name?: string };
  initiator_message: string | null;
  sealed_reply: string | null;
  /** The Telegram devices' names already listed. */
  names_taken?: string[];
}

export class RelayError extends Error {
  readonly gone: boolean;
  constructor(gone: boolean, message: string) {
    super(message);
    this.gone = gone;
  }
}

const unhex = (h: string) => Uint8Array.from(h.match(/../g) ?? [], (x) => parseInt(x, 16));

export class Relay {
  private readonly api: string;
  private readonly session: string;
  private readonly fetcher: typeof fetch;
  private readonly sleep: (ms: number) => Promise<void>;

  constructor(api: string, session: string, fetcher: typeof fetch = fetch.bind(globalThis), sleep: (ms: number) => Promise<void> = (ms) => new Promise((r) => setTimeout(r, ms))) {
    this.api = api;
    this.session = session;
    this.fetcher = fetcher;
    this.sleep = sleep;
  }

  private url(step?: string): string {
    return `${this.api}/v1/telegram/pairing/${this.session}${step ? `/${step}` : ""}`;
  }

  /** The pairing as the registry holds it. */
  async read(): Promise<Served> {
    const r = await this.fetcher(this.url(), { credentials: "omit", cache: "no-store" });
    if (r.status === 404 || r.status === 410) throw new RelayError(true, "this pairing has ended: run gruntas telegram again for a new code");
    if (!r.ok) throw new RelayError(false, `the registry answered ${r.status}`);
    return (await r.json()) as Served;
  }

  /** One of B's steps: `join`, `confirmation`, `acknowledgement` or `approval_key`. */
  async put(step: string, field: string, message: Uint8Array): Promise<void> {
    const r = await this.fetcher(this.url(step), { method: "POST", credentials: "omit", headers: { "content-type": "text/plain" }, body: JSON.stringify({ pairing: { [field]: hex(message) } }) });
    if (r.ok) return;
    // No consent to going through Telegram yet: the registry's own words say
    // where to give it (`gruntas telegram` on a machine).
    const refusal: { code?: unknown; message?: unknown } | undefined = r.status === 409 ? await r.json().then((b) => b?.error, () => undefined) : undefined;
    // Without its full stop: the page says it inside a sentence of its own.
    if (refusal?.code === "telegram_consent_required" && typeof refusal.message === "string") throw new RelayError(true, refusal.message.replace(/\.$/, ""));
    throw new RelayError(r.status === 404 || r.status === 410 || r.status === 409, `the registry refused the pairing's ${step} (${r.status})`);
  }

  /** Waits for A's `field`, up to `deadline`. */
  async await(field: "initiator_message" | "sealed_reply", deadline: number, every = 700): Promise<Uint8Array> {
    while (Date.now() < deadline) {
      const p = await this.read();
      const v = p[field];
      if (typeof v === "string" && v.length > 0) return unhex(v);
      if (p.state === "dead") throw new RelayError(true, "the pairing ended at the other end");
      await this.sleep(every);
    }
    throw new RelayError(true, "the pairing took too long");
  }
}
