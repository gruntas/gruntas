// The Mini App's pieces (the chat-first Telegram spec, D10, D19; design
// revision 2): every element made here with the DOM's own calls, text as
// text nodes only, and never parsed from markup, so an agent's words stay
// words (D5). Styled by `tg.css`, from the design's tokens.

import type { Bridge } from "./bridge.ts";

/** How long a button that acts is visible before it acts (the Telegram spec, D2). */
export const ARM_MS = 800;

type Child = Node | string | null | undefined | false;

export function el<K extends keyof HTMLElementTagNameMap>(tag: K, props: { cls?: string; id?: string; data?: Record<string, string> } = {}, ...children: Child[]): HTMLElementTagNameMap[K] {
  const e = document.createElement(tag);
  if (props.cls) e.className = props.cls;
  if (props.id) e.id = props.id;
  for (const [k, v] of Object.entries(props.data ?? {})) e.dataset[k] = v;
  for (const c of children) if (c !== null && c !== undefined && c !== false) e.append(typeof c === "string" ? document.createTextNode(c) : c);
  return e;
}

const SVG = "http://www.w3.org/2000/svg";

/** An icon from the design's paths: `[tag, attributes]` each, stroked in `currentColor`. */
function icon(size: number | [number, number], viewBox: string, stroke: number, shapes: [string, Record<string, string>][], cls = "icon"): SVGSVGElement {
  const svg = document.createElementNS(SVG, "svg");
  const [w, h] = typeof size === "number" ? [size, size] : size;
  for (const [k, v] of Object.entries({ width: String(w), height: String(h), viewBox, "aria-hidden": "true", class: cls })) svg.setAttribute(k, v);
  for (const [tag, attrs] of shapes) {
    const s = document.createElementNS(SVG, tag);
    for (const [k, v] of Object.entries({ fill: "none", stroke: "currentColor", "stroke-width": String(stroke), "stroke-linecap": "round", "stroke-linejoin": "round", ...attrs })) s.setAttribute(k, v);
    svg.append(s);
  }
  return svg;
}

export const faceIdIcon = () =>
  icon(22, "0 0 24 24", 1.6, [
    ["path", { d: "M3 8V6a3 3 0 0 1 3-3h2M16 3h2a3 3 0 0 1 3 3v2M21 16v2a3 3 0 0 1-3 3h-2M8 21H6a3 3 0 0 1-3-3v-2" }],
    ["path", { d: "M8.5 9v1.5M15.5 9v1.5M12 9v4.2h-1M9 16.2c1.6 1.4 4.4 1.4 6 0" }],
  ]);
export const checkIcon = () => icon(26, "0 0 24 24", 2.2, [["path", { d: "M5 12.5l4.5 4.5L19 7.5" }]]);
export const chevronIcon = () => icon([8, 14], "0 0 8 14", 1.8, [["path", { d: "M1.5 1.5L6.5 7l-5 5.5" }]], "chevron");
export const qrIcon = () =>
  icon(20, "0 0 24 24", 1.7, [
    ["rect", { x: "3.5", y: "3.5", width: "6", height: "6", rx: "1" }],
    ["rect", { x: "14.5", y: "3.5", width: "6", height: "6", rx: "1" }],
    ["rect", { x: "3.5", y: "14.5", width: "6", height: "6", rx: "1" }],
    ["path", { d: "M14.5 14.5h2.5v2.5M20.5 14.5v0M14.5 20.5h6v-3" }],
  ]);
export const lockIcon = () =>
  icon(20, "0 0 24 24", 1.8, [
    ["rect", { x: "5", y: "11", width: "14", height: "10", rx: "2" }],
    ["path", { d: "M8 11V8a4 4 0 0 1 8 0v3" }],
  ]);

/** A button that arms `ARM_MS` after it shows (D2); `act` runs once per tap, never while it runs. */
export function button(kind: "primary" | "secondary" | "plain", label: Child | Child[], act: () => unknown, opts: { id?: string; faceId?: boolean; arm?: boolean } = {}): HTMLButtonElement {
  const b = el("button", { cls: `btn ${kind}`, id: opts.id }, ...(opts.faceId ? [faceIdIcon()] : []), ...(Array.isArray(label) ? label : [label]));
  b.type = "button";
  if (opts.arm !== false) {
    b.disabled = true;
    b.dataset.arming = "";
    setTimeout(() => {
      delete b.dataset.arming;
      if (!b.dataset.busy) b.disabled = false;
    }, ARM_MS);
  }
  b.addEventListener("click", async () => {
    if (b.disabled || b.dataset.busy) return;
    b.dataset.busy = "";
    b.disabled = true;
    try {
      await act();
    } finally {
      delete b.dataset.busy;
      if (b.isConnected && b.dataset.arming === undefined) b.disabled = false;
    }
  });
  return b;
}

/** The top of a screen: its label line, headline and secondary line, each when given. */
export function head(label: string | null, headline: string, meta?: Child | Child[]): HTMLElement[] {
  const out: HTMLElement[] = [];
  if (label) out.push(el("p", { cls: "label" }, label));
  out.push(el("h1", { id: "title" }, headline));
  if (meta) out.push(el("p", { cls: "meta" }, ...(Array.isArray(meta) ? meta : [meta])));
  return out;
}

export const mono = (text: string) => el("span", { cls: "mono" }, text);

/** A literal command, with its Copy (a 44-pixel target whose label reads "Copied" for 1.5 s). */
export function command(text: string): HTMLElement {
  const copy = el("button", { cls: "copy" }, "Copy");
  copy.type = "button";
  let timer: ReturnType<typeof setTimeout> | undefined;
  copy.addEventListener("click", () => {
    void navigator.clipboard?.writeText(text).catch(() => {});
    copy.textContent = "Copied";
    clearTimeout(timer);
    timer = setTimeout(() => (copy.textContent = "Copy"), 1500);
  });
  return el("div", { cls: "command" }, el("code", {}, text), copy);
}

/** A screen: its content, and its actions at thumb height. */
export function screen(name: string, content: Child[], actions: Child[] = []): HTMLElement {
  const s = el("section", { cls: "screen", data: { screen: name } }, el("div", { cls: "content" }, ...content));
  if (actions.length) s.append(el("div", { cls: "actions" }, ...actions));
  return s;
}

/** A row of a group: its words on the left, `end` on the right. */
export function row(label: string, detail: string | null, end: Child, cls = ""): HTMLElement {
  return el("div", { cls: `row ${cls}`.trim() }, el("div", { cls: "words" }, el("span", { cls: "text" }, label), detail ? el("span", { cls: "detail" }, detail) : null), end);
}

/** An on/off switch: a real checkbox, drawn as the design's. */
export function toggle(id: string, on: boolean, change: (on: boolean) => void): HTMLLabelElement {
  const input = el("input", { id });
  input.type = "checkbox";
  input.setAttribute("role", "switch");
  input.checked = on;
  input.addEventListener("change", () => change(input.checked));
  return el("label", { cls: "switch" }, input, el("span", { cls: "track" }, el("span", { cls: "knob" })));
}

/** The person's Telegram, felt: a success haptic, then the Mini App closes itself after `ms`. */
export function closeAfterSuccess(bridge: Bridge, ms = 1200): void {
  try {
    bridge.post("web_app_trigger_haptic_feedback", { type: "notification", notification_type: "success" });
  } catch {
    // Outside Telegram: nothing to feel.
  }
  setTimeout(() => closeApp(bridge), ms);
}

export function closeApp(bridge: Bridge): void {
  try {
    bridge.post("web_app_close");
  } catch {
    // Outside Telegram: nothing to close.
  }
}

/** The done screen: the check, what happened, and nothing to tap (it closes itself). */
export function done(headline: string, body: string): HTMLElement {
  return el("section", { cls: "screen done", data: { screen: "done" } }, el("div", { cls: "check" }, checkIcon()), el("h1", { id: "title" }, headline), el("p", { cls: "body" }, body));
}
