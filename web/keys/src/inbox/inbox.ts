// The inbox (the Telegram spec, D9, R-TG-7): Needs you and Sessions, drawn
// in the key origin from what it opened itself. The page fetches the
// ciphertext from the registry (its CSP's connect-src), the worker opens it
// and signs (`gate.ts`); the page's own button is the confirmation (D2).
//
// What it needs is injected, so the Mini App (`tg/main.ts`, Telegram's
// bridge and Face ID) and the desktop inbox (TG10, the passkey) draw the
// same views: `call` reaches the worker's inbox ops, `stepUp` makes a fresh
// biometric's approval seed for an Allow.
//
// Agent-written text is drawn with textContent only (D5): this file never
// sets markup through any HTML sink. A button arms 800 ms after it shows while
// the page is visible, and again from zero after the page was hidden (D2).

import type { AssistantView, Board, CommandPost, HostAnswer, ListEntry, SignedRequest, State, StoredRecommendation } from "gruntas-wasm";
import { ARM_AFTER_MS } from "../popup/popup.ts";
import { clean, visible } from "../popup/confirmations.ts";
import { asked, listsOf, needsYou, optionLabel, outcome, sessionsOf, shortSession, type Card, type Decision, type Machine, type Opened, type Session } from "./model.ts";

export interface InboxDeps {
  /** Where the inbox draws: its tabs and panels go in here. */
  root: HTMLElement;
  /** One of the worker's inbox ops (`gate.ts`). */
  call<T>(op: string, fields?: Record<string, unknown>, transfer?: Transferable[]): Promise<T>;
  /** A fresh biometric, and the approval seed it derives: the caller's to wipe, which the worker does. */
  stepUp(reason: string): Promise<Uint8Array>;
  /** The registry's API origin (`registryOrigin()`). */
  api: string;
  /** The person's user id, as the registry names them. */
  userId: string;
  /** The Gruntas tab's section (TG11, `assistant/mount.ts`): shown in place of the panel when its tab is chosen. */
  gruntas?: HTMLElement;
  /** What a step-up asks for on this device: "Face ID", or "your passkey" at /inbox. */
  proof?: string;
  fetch?: typeof fetch;
  now?: () => number;
}

/** How long an act waits for the machine's answer. */
const ANSWER_MS = 30_000;
/** The most `lists` pages read from one machine. */
const LIST_PAGES = 8;

const unhex = (h: string) => Uint8Array.from(h.match(/../g) ?? [], (x) => parseInt(x, 16));

type Child = Node | string | null | undefined | false;

/** An element with text children as text nodes: the one way anything is drawn here. */
export function el<K extends keyof HTMLElementTagNameMap>(tag: K, props: { class?: string; data?: Record<string, string> } = {}, ...children: Child[]): HTMLElementTagNameMap[K] {
  const e = document.createElement(tag);
  if (props.class) e.className = props.class;
  for (const [k, v] of Object.entries(props.data ?? {})) e.dataset[k] = v;
  for (const c of children) if (c !== null && c !== undefined && c !== false) e.append(typeof c === "string" ? document.createTextNode(c) : c);
  return e;
}

/** What reaches the registry as this device: the worker's inbox ops, and where the registry is. */
export interface Link {
  call<T>(op: string, fields?: Record<string, unknown>, transfer?: Transferable[]): Promise<T>;
  api: string;
  userId: string;
  fetch?: typeof fetch;
  now?: () => number;
}

function sent(l: Link, r: SignedRequest): Promise<Response> {
  return (l.fetch ?? fetch.bind(globalThis))(l.api + r.target, { method: r.method, headers: r.headers, body: r.body ?? undefined, credentials: "omit", cache: "no-store" });
}

/** A GET the worker signed, sent. */
export async function signedGet(l: Link, target: string): Promise<Response> {
  return sent(l, await l.call<SignedRequest>("inboxSign", { target }));
}

/** The verified device list, brought up to date: its machines, and why it was not brought up to date, if it was not. */
export async function listMachines(l: Link): Promise<{ machines: Machine[]; problem: string | null }> {
  const entries: ListEntry[] = [];
  let after: number | null = null;
  for (let i = 0; i < 64; i++) {
    const r = await signedGet(l, `/v1/users/${l.userId}/devices${after === null ? "" : `?after=${after}`}`);
    if (!r.ok) break;
    const page = (await r.json()) as { entries?: ListEntry[]; next?: number | null };
    entries.push(...(page.entries ?? []).map((e) => ({ entry: e.entry, signatures: e.signatures })));
    if (typeof page.next !== "number") break;
    after = page.next;
  }
  let problem: string | null = null;
  const state = entries.length
    ? await l.call<State>("inboxAdoptDeviceList", { entries }).catch(() => {
        problem = "Your device list didn't check out, so this shows the machines this phone knew.";
        return l.call<State>("inboxState");
      })
    : await l.call<State>("inboxState");
  return { machines: state.devices.filter((x) => x.kind === "device").map((x) => ({ id: x.id, name: clean(x.name, 64) })), problem };
}

/** A command to `machine`, signed by the worker, sent, and its answer opened, or a refusal in words when none comes by `waitMs`. */
export async function commandOn(l: Link, machine: string, command: Record<string, unknown>, seed?: Uint8Array, waitMs = ANSWER_MS): Promise<HostAnswer> {
  const now = l.now ?? Date.now;
  const post = await l.call<CommandPost>("inboxCommand", { userId: l.userId, to: machine, command, seed }, seed ? [seed.buffer as ArrayBuffer] : []);
  const out = await sent(l, post.request);
  if (!out.ok) return { type: "refused", code: "registry", message: `The registry didn't take it (${out.status}).` };
  const base = `/v1/users/${l.userId}/devices/${post.to}/commands/${post.commandId}`;
  const deadline = now() + waitMs;
  while (now() < deadline) {
    const r = await signedGet(l, base);
    if (r.ok) {
      const { command: c } = (await r.json()) as { command?: { answered?: boolean; answer?: string | null } };
      if (c?.answered && typeof c.answer === "string") {
        const a = await l.call<HostAnswer>("inboxOpenAnswer", { command: post.commandId, host: post.to, sealed: unhex(c.answer) });
        if (a.type !== "recorded") return a;
        const rec = await signedGet(l, `${base}/answer_record`);
        const { answer_record: ar } = (await rec.json()) as { answer_record?: { sealed?: string } };
        if (!ar?.sealed) break;
        return l.call<HostAnswer>("inboxOpenAnswer", { command: post.commandId, host: post.to, sealed: unhex(ar.sealed), record: true });
      }
    }
    await new Promise((res) => setTimeout(res, 400));
  }
  return { type: "refused", code: "no_answer", message: "The machine didn't answer. It may be asleep or offline." };
}

export class Inbox {
  private readonly d: InboxDeps;
  private readonly fetcher: typeof fetch;
  private readonly now: () => number;
  private machines: Opened[] = [];
  private recommendations: StoredRecommendation[] = [];
  private ringed: { machine: string; decision?: string; session?: string } | null = null;
  private readonly tabs: { needs: HTMLButtonElement; sessions: HTMLButtonElement; gruntas: HTMLButtonElement };
  private readonly panel: HTMLElement;
  private readonly arming = new Set<HTMLButtonElement>();
  /** The decisions and sessions whose act is waiting on its machine: their cards stay off, however often they are drawn. */
  private readonly waiting = new Set<string>();
  private armedAt = 0;
  private armTimer: ReturnType<typeof setTimeout> | undefined;
  private readonly visibility = () => this.rearm();
  /** The tab shown, once one is. */
  private tab: "needs" | "sessions" | "gruntas" | null = null;
  /** Why the device list was not brought up to date, if it was not. */
  private listProblem: string | null = null;

  constructor(deps: InboxDeps) {
    this.d = deps;
    this.fetcher = deps.fetch ?? fetch.bind(globalThis);
    this.now = deps.now ?? Date.now;
    const needs = el("button", { class: "tab", data: { tab: "needs" } }, "Needs you");
    const sessions = el("button", { class: "tab", data: { tab: "sessions" } }, "Sessions");
    const gruntas = el("button", { class: "tab", data: { tab: "gruntas" } }, "Gruntas");
    gruntas.disabled = deps.gruntas === undefined;
    needs.type = sessions.type = gruntas.type = "button";
    needs.addEventListener("click", () => this.show("needs"));
    sessions.addEventListener("click", () => this.show("sessions"));
    gruntas.addEventListener("click", () => this.showGruntas());
    this.tabs = { needs, sessions, gruntas };
    this.panel = el("section", { class: "panel" });
    this.panel.id = "panel";
    deps.root.replaceChildren(el("nav", { class: "tabs" }, needs, sessions, gruntas), this.panel);
    document.addEventListener("visibilitychange", this.visibility);
  }

  /** The inbox is put away (the keys locked): it stops listening. */
  close(): void {
    clearTimeout(this.armTimer);
    document.removeEventListener("visibilitychange", this.visibility);
  }

  // ------------------------------------------------------------ the registry

  private get(target: string): Promise<Response> {
    return signedGet(this.link, target);
  }

  private get link(): Link {
    return { call: this.d.call, api: this.d.api, userId: this.d.userId, fetch: this.fetcher, now: this.now };
  }

  /** The verified device list, brought up to date: its machines. */
  private async machinesListed(): Promise<Machine[]> {
    const { machines, problem } = await listMachines(this.link);
    this.listProblem = problem;
    return machines;
  }

  /** A command to `machine`, signed by the worker, sent, and its answer opened, or a refusal in words when it never comes. */
  command(machine: string, command: Record<string, unknown>, seed?: Uint8Array): Promise<HostAnswer> {
    return commandOn(this.link, machine, command, seed);
  }

  private async board(m: Machine): Promise<Board | null> {
    const r = await this.get(`/v1/users/${this.d.userId}/devices/${m.id}/status_board`);
    if (!r.ok) return null;
    const { status_board: b } = (await r.json()) as { status_board?: { sealed?: string } };
    return b?.sealed ? this.d.call<Board>("inboxOpenBoard", { host: m.id, sealed: unhex(b.sealed) }) : null;
  }

  private async record(kind: string): Promise<{ sealed: Uint8Array; revision: number } | null> {
    const r = await this.get(`/v1/users/${this.d.userId}/records/${kind}`);
    if (!r.ok) return null;
    const { record } = (await r.json()) as { record?: { sealed?: string; revision?: number } };
    return record?.sealed && typeof record.revision === "number" ? { sealed: unhex(record.sealed), revision: record.revision } : null;
  }

  private async assistant(): Promise<void> {
    const [record, notebook] = await Promise.all([this.record("assistantV2"), this.record("notebook")]);
    const view = await this.d
      .call<AssistantView>("inboxOpenAssistant", { userId: this.d.userId, record: record?.sealed, recordRevision: record?.revision ?? 0, notebook: notebook?.sealed, notebookRevision: notebook?.revision ?? 0 })
      .catch(() => ({ epoch: 0, recommendations: [] }) as Pick<AssistantView, "epoch" | "recommendations">);
    this.recommendations = view.recommendations;
  }

  /** A machine's lists and decisions, every page of them up to `LIST_PAGES`: decisions come after the lists in a page's budget. */
  private async lists(machine: Machine): Promise<Pick<Opened, "decisions" | "lists" | "problem">> {
    const out: Pick<Opened, "decisions" | "lists" | "problem"> = { decisions: [], lists: [], problem: null };
    let page: string | null = null;
    for (let i = 0; i < LIST_PAGES; i++) {
      const a: HostAnswer = await this.command(machine.id, { type: "lists", page }).catch((e) => ({ type: "refused", code: "failed", message: errorWords(e) }) as HostAnswer);
      if (a.type === "refused") return { ...out, problem: `${machine.name}: ${clean(a.message, 300)}` };
      const got = listsOf(a);
      out.decisions.push(...got.decisions);
      out.lists.push(...got.lists);
      page = a.type === "lists" && typeof a.next === "string" ? a.next : null;
      if (page === null) break;
    }
    return out;
  }

  // ---------------------------------------------------------------- opening

  /** Everything read again, and drawn; on a ring (`?m=&r=`), its item opened if the machine names one this inbox holds (D7). */
  async open(ring: { machine: string; nonce: string } | null = null): Promise<void> {
    this.panel.replaceChildren(el("p", { class: "hint" }, "Reading your machines…"));
    const machines = await this.machinesListed();
    await this.assistant();
    this.machines = await Promise.all(
      machines.map(async (machine): Promise<Opened> => {
        const [board, read] = await Promise.all([this.board(machine).catch(() => null), this.lists(machine)]);
        return { machine, sessions: sessionsOf(board), ...read };
      }),
    );
    this.ringed = null;
    if (ring) {
      // A hint, never authority: the item opens only if it is among what this inbox opened from that machine.
      const m = this.machines.find((o) => o.machine.id === ring.machine);
      const a = m ? await this.command(m.machine.id, { type: "ring", nonce: ring.nonce }).catch(() => null) : null;
      if (m && a?.type === "ring") {
        const item = a.item;
        if (item.what === "decision" && m.decisions.some((d) => d.id === item.decision)) this.ringed = { machine: m.machine.id, decision: item.decision };
        else if (item.what === "session" && m.sessions.some((s) => s.id === item.session.toLowerCase())) this.ringed = { machine: m.machine.id, session: item.session.toLowerCase() };
      }
    }
    // The Gruntas tab, chosen while the machines were read, stays chosen.
    const chosen = this.tab;
    this.show(this.ringed?.session ? "sessions" : "needs");
    if (chosen === "gruntas") this.showGruntas();
  }

  // ---------------------------------------------------------------- drawing

  /** The Gruntas tab: its own section, drawn by `assistant/tab.ts`; the panel hidden meanwhile. */
  private showGruntas(): void {
    if (!this.d.gruntas) return;
    this.tab = "gruntas";
    this.tabs.needs.classList.remove("on");
    this.tabs.sessions.classList.remove("on");
    this.tabs.gruntas.classList.add("on");
    this.panel.hidden = true;
    this.d.gruntas.hidden = false;
  }

  private show(tab: "needs" | "sessions"): void {
    this.tab = tab;
    const cards = needsYou(this.machines, this.recommendations);
    this.tabs.needs.textContent = `Needs you · ${cards.length}`;
    this.tabs.needs.classList.toggle("on", tab === "needs");
    this.tabs.sessions.classList.toggle("on", tab === "sessions");
    this.tabs.gruntas.classList.remove("on");
    this.panel.hidden = false;
    if (this.d.gruntas) this.d.gruntas.hidden = true;
    this.arming.clear();
    const problems = [this.listProblem, ...this.machines.map((m) => m.problem)].filter((p): p is string => p !== null);
    const body = tab === "needs" ? this.needsYou(cards) : this.sessionsTab();
    this.panel.replaceChildren(...problems.map((p) => el("p", { class: "problem" }, p)), ...body);
    for (const card of this.panel.querySelectorAll<HTMLElement>("article")) if (this.waiting.has(waitKey(card))) this.busy(card);
    this.panel.dataset.tab = tab;
    this.rearm();
    this.panel.querySelector<HTMLElement>("[data-ringed]")?.scrollIntoView({ block: "center" });
  }

  private needsYou(cards: Card[]): Node[] {
    if (cards.length === 0) return [el("p", { class: "hint" }, "Nothing needs you.")];
    // The ring's decision first.
    const first = cards.findIndex((c) => (c.kind === "decision" || c.kind === "permission") && c.decision.id === this.ringed?.decision && c.machine.id === this.ringed.machine);
    if (first > 0) cards.unshift(...cards.splice(first, 1));
    return cards.map((c) => this.card(c));
  }

  private card(c: Card): HTMLElement {
    const where = c.machine.name;
    switch (c.kind) {
      case "decision": {
        const d = c.decision;
        const card = el("article", { class: "card", data: { kind: "decision", decision: d.id } }, el("p", { class: "kind" }, `Decision · ${d.project} · ${where}`), el("h2", {}, d.question), el("p", { class: "meta" }, asked(d, this.now())));
        if (d.id === this.ringed?.decision) card.dataset.ringed = "";
        if (c.recommendation) card.append(el("p", { class: "gruntas" }, `Gruntas recommends ${c.recommendation.option}. ${clean(c.recommendation.why, 600)}`));
        if (d.suggests) card.append(el("p", { class: "agent" }, `The agent suggests ${d.suggests.option}. ${d.suggests.why}`));
        card.append(this.options(c.machine, d, card), this.ownWords(c.machine, d, card));
        return card;
      }
      case "override": {
        const d = c.decision;
        const card = el("article", { class: "card", data: { kind: "override", decision: d.id } }, el("p", { class: "kind" }, `Rule answer · ${d.project} · ${where}`), el("h2", {}, d.question), el("p", { class: "meta" }, `Your rule answered: ${d.answer?.text ?? optionLabel(d, d.answer?.option ?? null)}`));
        const override = this.button("Override", () => {
          override.remove();
          card.append(this.options(c.machine, d, card));
          this.rearm();
        });
        card.append(el("p", { class: "actions" }, override));
        return card;
      }
      case "permission": {
        const d = c.decision;
        const p = d.permission!;
        // The whole input an Allow approves, every control and format character shown as its code point: nothing cut, nothing hidden.
        const input = p.input === null ? "Its input is too long to show here, so it can only be denied from a phone." : visible(JSON.stringify(p.input, null, 2));
        const card = el("article", { class: "card", data: { kind: "permission", decision: d.id } }, el("p", { class: "kind" }, `Permission · ${d.project} · ${where}`), el("h2", {}, `${visible(p.tool.slice(0, 200))} wants to run`), el("pre", { class: "input" }, input), el("p", { class: "meta" }, asked(d, this.now())));
        if (d.id === this.ringed?.decision) card.dataset.ringed = "";
        const deny = this.button("Deny", () => this.decide(c.machine, d, card, { option: "b" }, "Deny"));
        const actions = el("p", { class: "actions" }, deny);
        if (!p.denyOnly) actions.append(this.button(`Allow with ${this.d.proof ?? "Face ID"}`, () => this.allow(c.machine, d, card)));
        card.append(actions);
        return card;
      }
      case "failed": {
        const l = c.list;
        const card = el("article", { class: "card", data: l.holder ? { kind: "failed", session: l.holder } : { kind: "failed" } }, el("p", { class: "kind" }, `List failed · ${where}`), el("h2", {}, l.title || l.key), el("p", { class: "meta" }, l.project));
        if (l.holder) card.append(el("p", { class: "actions" }, this.button("Read the transcript", () => this.read(c.machine, l.holder, card)), this.button("Message the session", () => this.compose(c.machine, l.holder, card))));
        return card;
      }
      case "stalled": {
        const s = c.session;
        const card = el("article", { class: "card", data: { kind: "stalled", session: s.id } }, el("p", { class: "kind" }, `Waiting for you · ${where}`), el("h2", {}, s.summary || `Session ${shortSession(s.id)} needs input`));
        card.append(el("p", { class: "actions" }, this.button("Read the transcript", () => this.read(c.machine, s.id, card)), this.button("Message the session", () => this.compose(c.machine, s.id, card))));
        return card;
      }
    }
  }

  private options(m: Machine, d: Decision, card: HTMLElement): HTMLElement {
    return el("p", { class: "actions options" }, ...d.options.map((o) => this.button(`${o.id}: ${o.label}`, () => this.decide(m, d, card, { option: o.id }, o.label))));
  }

  private ownWords(m: Machine, d: Decision, card: HTMLElement): HTMLElement {
    const open = this.button("Answer in your own words", () => {
      const area = el("textarea", { class: "words" });
      area.maxLength = 4000;
      area.setAttribute("aria-label", "Your answer");
      const send = this.button("Send", () => {
        const words = area.value.trim();
        if (words) void this.decide(m, d, card, { text: words }, words);
      });
      wrap.replaceChildren(area, el("p", { class: "actions" }, send));
      area.focus();
      this.rearm();
    });
    const wrap = el("div", { class: "own" }, open);
    return wrap;
  }

  private sessionsTab(): Node[] {
    const out: Node[] = [];
    for (const o of this.machines) {
      out.push(el("h2", { class: "machine" }, o.machine.name));
      if (o.sessions.length === 0) out.push(el("p", { class: "hint" }, "No sessions."));
      for (const s of o.sessions) out.push(this.sessionCard(o.machine, s));
    }
    return out.length ? out : [el("p", { class: "hint" }, "No machines.")];
  }

  private sessionCard(m: Machine, s: Session): HTMLElement {
    const card = el("article", { class: "card", data: { kind: "session", session: s.id } }, el("p", { class: "kind" }, `${stateWord(s.state)} · ${shortSession(s.id)}`), el("p", {}, s.summary || "No word from it yet."));
    if (s.id === this.ringed?.session && m.id === this.ringed.machine) card.dataset.ringed = "";
    card.append(el("p", { class: "actions" }, this.button("Read", () => this.read(m, s.id, card)), this.button("Message", () => this.compose(m, s.id, card)), this.button("Interrupt", () => this.steer(m, card, { type: "interrupt", session: s.id }, "Interrupted."))));
    return card;
  }

  // ------------------------------------------------------------------ acts

  /** A button that arms 800 ms after it shows (D2): disabled until then. */
  private button(label: string, act: () => unknown): HTMLButtonElement {
    const b = el("button", {}, label);
    b.type = "button";
    b.disabled = true;
    b.dataset.arming = "";
    this.arming.add(b);
    b.addEventListener("click", () => {
      if (b.disabled) return;
      void act();
    });
    return b;
  }

  /** Every button waiting to arm starts its 800 ms again, and arms only while the page is visible. */
  private rearm(): void {
    clearTimeout(this.armTimer);
    // A card waiting on its machine keeps its buttons off until it settles.
    for (const b of this.panel.querySelectorAll<HTMLButtonElement>("button[data-arming]")) {
      b.disabled = true;
      if (b.closest("[data-busy]")) this.arming.delete(b);
      else this.arming.add(b);
    }
    if (document.hidden) return;
    this.armedAt = this.now();
    const at = this.armedAt;
    this.armTimer = setTimeout(() => {
      if (document.hidden || at !== this.armedAt) return;
      for (const b of this.arming) if (!b.closest("[data-busy]")) b.disabled = false;
      this.arming.clear();
    }, ARM_AFTER_MS);
  }

  private settle(card: HTMLElement, a: HostAnswer, label: string): void {
    const { ok, line } = outcome(a, label);
    const key = waitKey(card);
    this.waiting.delete(key);
    // The card it was sent from, and the one drawn in its place since (a tab switched meanwhile).
    const now = key ? [...this.panel.querySelectorAll<HTMLElement>("article[data-busy]")].find((c) => waitKey(c) === key) : undefined;
    for (const c of new Set([card, ...(now ? [now] : [])])) {
      c.querySelectorAll(".actions, .own, .reply").forEach((n) => n.remove());
      delete c.dataset.busy;
      c.append(el("p", { class: ok ? "done" : "refused" }, line));
    }
  }

  private busy(card: HTMLElement): void {
    if (waitKey(card)) this.waiting.add(waitKey(card));
    card.dataset.busy = "";
    card.querySelectorAll<HTMLButtonElement>("button").forEach((b) => (b.disabled = true));
  }

  private async decide(m: Machine, d: Decision, card: HTMLElement, choice: { option: string } | { text: string }, label: string): Promise<void> {
    this.busy(card);
    const a = await this.command(m.id, { type: "decide", decision: d.id, choice }).catch((e) => ({ type: "refused", code: "failed", message: errorWords(e) }) as HostAnswer);
    this.decided(m, a);
    this.settle(card, a, label);
  }

  /** The decision as the machine answered it, kept, so it shows answered from now on. */
  private decided(m: Machine, a: HostAnswer): void {
    if (a.type !== "decided") return;
    const now = listsOf({ type: "lists", decisions: [a as never] } as HostAnswer).decisions[0];
    const o = this.machines.find((x) => x.machine.id === m.id);
    if (!now || !o) return;
    o.decisions = o.decisions.map((x) => (x.id === now.id ? now : x));
    this.tabs.needs.textContent = `Needs you · ${needsYou(this.machines, this.recommendations).length}`;
  }

  /** A permission prompt's Allow (D12): a second Face ID now, and the approval key's signature over the prompt's input hash. */
  private async allow(m: Machine, d: Decision, card: HTMLElement): Promise<void> {
    this.busy(card);
    let a: HostAnswer;
    try {
      const seed = await this.d.stepUp(`Allow ${clean(d.permission!.tool, 60)} on ${m.name}`);
      a = await this.command(m.id, { type: "decide", decision: d.id, choice: { option: "a" } }, seed);
      this.decided(m, a);
    } catch (e) {
      a = { type: "refused", code: "failed", message: `It wasn't allowed: ${errorWords(e)}` };
    }
    this.settle(card, a, "Allow once");
  }

  private async steer(m: Machine, card: HTMLElement, command: Record<string, unknown>, done: string): Promise<void> {
    this.busy(card);
    const a = await this.command(m.id, command).catch((e) => ({ type: "refused", code: "failed", message: errorWords(e) }) as HostAnswer);
    this.settle(card, a, done);
  }

  private compose(m: Machine, session: string, card: HTMLElement): void {
    card.querySelector(".reply")?.remove();
    const area = el("textarea", { class: "words" });
    area.maxLength = 8000;
    area.setAttribute("aria-label", "Your message");
    const send = this.button("Send", () => {
      const text = area.value.trim();
      if (text) void this.steer(m, card, { type: "message", session, text }, "Sent to the session.");
    });
    card.append(el("div", { class: "reply" }, area, el("p", { class: "actions" }, send)));
    area.focus();
    this.rearm();
  }

  /** A page of the session's redacted transcript (needs remote full there); older pages on request. */
  private async read(m: Machine, session: string, card: HTMLElement, page: string | null = null): Promise<void> {
    const a = await this.command(m.id, { type: "read", session, page }).catch((e) => ({ type: "refused", code: "failed", message: errorWords(e) }) as HostAnswer);
    card.querySelector(".transcript")?.remove();
    if (a.type !== "page") {
      card.append(el("p", { class: "transcript refused" }, outcome(a, "").line));
      return;
    }
    const box = el("div", { class: "transcript" }, el("pre", {}, a.text));
    if (a.next) box.append(el("p", { class: "actions" }, this.button("Older", () => this.read(m, session, card, a.next ?? null))));
    card.append(box);
    this.rearm();
  }
}

function stateWord(state: string): string {
  switch (state) {
    case "TASK_STATE_WORKING":
      return "Working";
    case "TASK_STATE_INPUT_REQUIRED":
      return "Waiting for you";
    case "TASK_STATE_COMPLETED":
      return "Done";
    case "TASK_STATE_FAILED":
      return "Failed";
    default:
      return "Session";
  }
}

/** What a card acts on, `decision:<id>` or `session:<id>`, the same in either tab; empty for a card that acts on neither. */
function waitKey(card: HTMLElement): string {
  if (card.dataset.decision) return `decision:${card.dataset.decision}`;
  return card.dataset.session ? `session:${card.dataset.session}` : "";
}

function errorWords(e: unknown): string {
  return clean(e instanceof Error ? e.message : String(e), 300);
}
