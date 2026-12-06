// The Telegram bridge (the Telegram spec, D5, R-TG-2): a minimal one,
// written here and shipped inside the release, in place of telegram.org's
// telegram-web-app.js, which the key origin never loads. It speaks only the
// events the Mini App uses:
//
//   web_app_ready, web_app_expand, web_app_close,
//   web_app_biometry_get_info, web_app_biometry_request_access,
//   web_app_biometry_request_auth, web_app_biometry_update_token,
//   web_app_open_scan_qr_popup, web_app_close_scan_qr_popup,
//   web_app_trigger_haptic_feedback (Confirm's done), and
//   web_app_set_header_color, web_app_set_background_color (Telegram's
//   chrome in the screens' paper, the chat-first spec's design)
//
// Out, over `window.TelegramWebviewProxy.postEvent(name, JSON)`, which the
// iOS and Android clients both inject. In, through the receivers those
// clients call with `(name, data)`, `data` an object or a JSON string:
// `Telegram.WebView.receiveEvent`, `TelegramGameProxy.receiveEvent` and
// `TelegramGameProxy_receiveEvent` (the TG01 spike on iOS defined all three).
// Telegram Web would speak through a parent frame, which /tg/'s
// `frame-ancestors 'none'` never lets exist: it is not a device (D6).
//
// TG09 and TG11 build on this: `Bridge.post`, `Bridge.request` and `Bridge.on`.

/** The events the Mini App may send: nothing else leaves through the bridge. */
export const OUTGOING = [
  "web_app_ready",
  "web_app_expand",
  "web_app_close",
  "web_app_request_viewport",
  "web_app_biometry_get_info",
  "web_app_biometry_request_access",
  "web_app_biometry_request_auth",
  "web_app_biometry_update_token",
  "web_app_open_scan_qr_popup",
  "web_app_close_scan_qr_popup",
  "web_app_trigger_haptic_feedback",
  "web_app_set_header_color",
  "web_app_set_background_color",
] as const;

export type Outgoing = (typeof OUTGOING)[number];

/** Telegram's biometric store, as `biometry_info_received` reports it. */
export interface BiometryInfo {
  available: boolean;
  type?: string;
  access_requested?: boolean;
  access_granted?: boolean;
  token_saved?: boolean;
}

/** What the client injects to send. */
interface Proxy {
  postEvent(name: string, data: string): void;
}

/** The window the bridge works in: the page's own, or a test's stand-in. */
export interface BridgeWindow {
  TelegramWebviewProxy?: Proxy;
  Telegram?: { WebView?: { receiveEvent?: Receiver } };
  TelegramGameProxy?: { receiveEvent?: Receiver };
  TelegramGameProxy_receiveEvent?: Receiver;
}

type Receiver = (name: string, data?: unknown) => void;
type Handler = (data: Record<string, unknown>) => void;

export class BridgeError extends Error {}

export class Bridge {
  private readonly handlers = new Map<string, Set<Handler>>();
  private readonly w: BridgeWindow;

  constructor(w: BridgeWindow) {
    this.w = w;
    const receive: Receiver = (name, data) => this.receive(name, data);
    const tg = (w.Telegram ??= {});
    tg.WebView = { ...(tg.WebView ?? {}), receiveEvent: receive };
    w.TelegramGameProxy = { ...(w.TelegramGameProxy ?? {}), receiveEvent: receive };
    w.TelegramGameProxy_receiveEvent = receive;
  }

  /** Inside a Telegram client that can carry events. */
  get present(): boolean {
    return typeof this.w.TelegramWebviewProxy?.postEvent === "function";
  }

  /** Sends one of `OUTGOING`, with its parameters. */
  post(name: Outgoing, data: Record<string, unknown> = {}): void {
    if (!OUTGOING.includes(name)) throw new BridgeError(`${name} is not an event the Mini App sends`);
    const proxy = this.w.TelegramWebviewProxy;
    if (!proxy) throw new BridgeError("this page is not open inside Telegram");
    proxy.postEvent(name, JSON.stringify(data));
  }

  /** Calls `f` with every `name` event's data until the returned function is called. */
  on(name: string, f: Handler): () => void {
    let set = this.handlers.get(name);
    if (!set) this.handlers.set(name, (set = new Set()));
    set.add(f);
    return () => set.delete(f);
  }

  /** Sends `name` and resolves with the first `answer` event after it. */
  request(name: Outgoing, data: Record<string, unknown>, answer: string, timeoutMs = 120_000): Promise<Record<string, unknown>> {
    return new Promise((resolve, reject) => {
      const off = this.on(answer, (d) => {
        off();
        clearTimeout(timer);
        resolve(d);
      });
      const timer = setTimeout(() => {
        off();
        reject(new BridgeError(`Telegram did not answer ${name}`));
      }, timeoutMs);
      try {
        this.post(name, data);
      } catch (e) {
        off();
        clearTimeout(timer);
        reject(e);
      }
    });
  }

  private receive(name: unknown, data: unknown): void {
    if (typeof name !== "string") return;
    let d = data;
    if (typeof d === "string") {
      try {
        d = JSON.parse(d);
      } catch {
        return;
      }
    }
    const payload = d && typeof d === "object" ? (d as Record<string, unknown>) : {};
    for (const f of [...(this.handlers.get(name) ?? [])]) f(payload);
  }
}
