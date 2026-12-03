// The Mini App's Gruntas tab (the Telegram spec, D9, D10, D11; the
// mockup's "Gruntas tab" and "Plan" screens): the conversation with the
// assistant, its plans and their review, the brief, the rules, the ledger
// and the settings. Every word an agent or a run wrote (a reply, a step's
// text, a rule's statement, a brief, the ledger) is drawn with textContent
// only (D5); the tab builds its elements and never parses markup.
//
// Step-up acts (approving a plan, accepting or deleting a rule, renewing
// the lease, resume) go through `Gruntas.write`, which asks the second
// Face ID at the moment of the act. The designated machine takes them only
// at `remote full` (D10): the tab asks it for a ledger page, which needs
// that level too, as it opens and again before each step-up; while it
// refuses, the tab says which machine needs `gruntas remote full`, and asks
// no Face ID for an act it would not count. As every key-origin action, a
// button arms only after it has been visible for 800 ms (D2).

import type { AssistantView, HostAnswer, LedgerEntry, RingPreferences } from "gruntas-wasm";
import { type Gruntas } from "./gruntas.ts";
import { ago, day, defaultPreferences, leaseLines, LOWERED, pauseLine, RING_CLASSES, ruleFields, ruleOf, stepLine, timeOf, type Names } from "./model.ts";

/** How long a button is visible before it acts (D2). */
export const ARM_MS = 800;

type Props = { id?: string; cls?: string; text?: string };

function el<K extends keyof HTMLElementTagNameMap>(tag: K, props: Props = {}, ...children: Node[]): HTMLElementTagNameMap[K] {
  const e = document.createElement(tag);
  if (props.id) e.id = props.id;
  if (props.cls) e.className = props.cls;
  if (props.text !== undefined) e.textContent = props.text;
  e.append(...children);
  return e;
}

/** How the tab names the device it runs on, and the proof a step-up asks of it. */
export interface Words {
  proof: string;
  device: string;
}

export const PHONE: Words = { proof: "Face ID", device: "phone" };

function button(text: string, id: string, onClick: () => unknown): HTMLButtonElement {
  const b = el("button", { id, text });
  b.type = "button";
  b.disabled = true;
  setTimeout(() => (b.disabled = false), ARM_MS);
  b.addEventListener("click", () => void onClick());
  return b;
}

function input(id: string, value: string, label: string, attrs: Record<string, string> = {}): HTMLLabelElement {
  const i = el("input", { id });
  i.value = value;
  for (const [k, v] of Object.entries(attrs)) i.setAttribute(k, v);
  return el("label", { text: `${label} ` }, i);
}

const value = (id: string) => (document.getElementById(id) as HTMLInputElement).value;
const checked = (id: string) => (document.getElementById(id) as HTMLInputElement).checked;

export interface Machine {
  id: string;
  name: string;
}

export class GruntasTab {
  private readonly root: HTMLElement;
  private readonly g: Gruntas;
  private readonly machines: Machine[];
  private fingerprint: string | null;
  private readonly names: Names;
  private view: AssistantView | null = null;
  /** The person's words each plan answered, for its review to quote. */
  private readonly intents = new Map<string, string>();
  private readonly talk: HTMLOListElement = el("ol", { id: "talk-log", cls: "talk" });
  private said: HTMLParagraphElement = el("p", { id: "gruntas-said" });
  private busy = false;
  private disposed = false;
  /** Whether the designated machine was asked, as the tab opened, if it takes what needs `remote full`. */
  private asked = false;
  /** Its refusal, as last answered: said at the top of the tab. */
  private remoteSaid: string | null = null;
  /** Counts the asks: only the latest answer is said. */
  private asks = 0;

  private readonly words: Words;
  /** The desktop's: its approval key's fingerprint, after a passkey ceremony of its own (TG10). */
  private readonly reveal: (() => Promise<string>) | null;

  constructor(root: HTMLElement, g: Gruntas, machines: Machine[], fingerprint: string | null, words: Words = PHONE, reveal: (() => Promise<string>) | null = null) {
    this.root = root;
    this.g = g;
    this.machines = machines;
    this.fingerprint = fingerprint;
    this.words = words;
    this.reveal = reveal;
    this.names = (id) => machines.find((m) => m.id === id)?.name ?? id;
  }

  /** Ends the tab: the keys locked, and nothing it still awaits draws again. */
  dispose(): void {
    this.disposed = true;
  }

  /** The tab, read afresh and drawn. */
  async show(): Promise<void> {
    let view: AssistantView | null;
    try {
      view = await this.g.view();
    } catch (e) {
      view = null;
      this.say(`The assistant could not be read: ${message(e)}`);
    }
    if (this.disposed) return;
    this.view = view;
    if (view?.designated && !this.asked) {
      this.asked = true;
      void this.askRemote(view.designated, 60_000);
    }
    this.draw();
  }

  /**
   * Whether the designated machine takes what needs `remote full`: its
   * refusal, said in the tab, or null when it takes it. No answer in time
   * (the machine offline) is null too: the act is written, and the machine
   * judges it when it is back.
   */
  private async askRemote(designated: string, waitMs: number): Promise<string | null> {
    const ask = ++this.asks;
    const answer = await this.g.command(designated, { type: "ledger" }, waitMs).catch(() => null);
    const refused = answer?.type === "refused" && answer.code === "remote_too_low" ? answer.message : null;
    // No answer says nothing new; a later ask's answer is the one said.
    if (answer && ask === this.asks && !this.disposed) {
      this.remoteSaid = refused;
      document.getElementById("remote-too-low")?.replaceChildren(refused ?? "");
    }
    return refused;
  }

  /** A step-up act, unless the machine, asked now, would refuse it: then its refusal, and no Face ID. */
  private async stepUp(f: () => Promise<string>): Promise<string> {
    const designated = this.view?.designated;
    if (designated) {
      this.say(`Asking ${this.names(designated)} whether it takes this…`);
      const refused = await this.askRemote(designated, 20_000);
      if (refused) throw new Error(refused);
    }
    // Locked while asking: the act belongs to a tab that is gone.
    if (this.disposed) throw new Error("Gruntas locked: open it again, then ask again");
    return f();
  }

  private say(text: string): void {
    this.said.textContent = text;
  }

  /** Runs one act at a time, then reads the tab again. */
  private async act(f: () => Promise<string>): Promise<void> {
    if (this.busy) return;
    this.busy = true;
    for (const b of this.root.querySelectorAll("button")) b.disabled = true;
    try {
      this.say(await f());
    } catch (e) {
      this.say(`It didn't go through: ${message(e)}`);
    } finally {
      this.busy = false;
      const said = this.said.textContent ?? "";
      await this.show();
      this.say(said);
      // The conversation is kept across draws: its buttons are armed again here.
      setTimeout(() => {
        for (const b of this.talk.querySelectorAll("button")) b.disabled = false;
      }, ARM_MS);
    }
  }

  private draw(): void {
    const v = this.view;
    if (this.disposed) return;
    this.said = el("p", { id: "gruntas-said", text: this.said.textContent ?? "" });
    this.root.replaceChildren(this.said, el("p", { id: "remote-too-low", text: this.remoteSaid ?? "" }), this.conversation(v));
    if (!v) return;
    if (v.notebookRefused) this.root.append(el("p", { cls: "hint", text: `Gruntas's notebook didn't open, so its plans, proposals and brief aren't shown: ${v.notebookRefused}` }));
    if (v.plans.length) this.root.append(this.plans(v));
    if (v.brief) this.root.append(this.brief(v));
    this.root.append(this.rules(v), this.ledger(), this.settings(v));
  }

  // ------------------------------------------------------------ conversation

  private conversation(v: AssistantView | null): HTMLElement {
    const tell = el("input", { id: "tell" });
    tell.placeholder = "Tell Gruntas…";
    tell.autocomplete = "off";
    const send = el("button", { id: "send", text: "Send" });
    send.type = "submit";
    send.disabled = true;
    setTimeout(() => (send.disabled = false), ARM_MS);
    const form = el("form", { id: "talk" }, tell, send);
    form.addEventListener("submit", (e) => {
      e.preventDefault();
      const text = tell.value.trim();
      if (!text || send.disabled) return;
      tell.value = "";
      void this.ask(text);
    });
    if (v && !v.on) this.say("The assistant is off. Turn it on at a terminal: gruntas assistant on.");
    return el("section", { cls: "conversation" }, this.talk, form);
  }

  private line(who: string, text: string): HTMLLIElement {
    const li = el("li", {}, el("strong", { text: `${who}: ` }), el("span", { text }));
    this.talk.append(li);
    return li;
  }

  private async ask(text: string): Promise<void> {
    const v = this.view;
    this.line("You", text);
    if (!v?.designated) {
      this.line("Gruntas", "The assistant is off. Turn it on at a terminal: gruntas assistant on.");
      return;
    }
    const waiting = this.line("Gruntas", "…");
    let answer: HostAnswer;
    try {
      answer = await this.g.command(v.designated, { type: "assistantRequest", text });
    } catch (e) {
      waiting.lastChild!.textContent = `It didn't reach ${this.names(v.designated)}: ${message(e)}`;
      return;
    }
    if (answer.type === "refused") {
      waiting.lastChild!.textContent = answer.message;
      return;
    }
    if (answer.type !== "reply") {
      waiting.lastChild!.textContent = `${this.names(v.designated)} answered with ${answer.type}, not a reply.`;
      return;
    }
    waiting.lastChild!.textContent = answer.text;
    if (answer.plan) {
      this.intents.set(answer.plan, text);
      await this.show();
      const plan = this.view?.plans.find((p) => p.id === answer.plan);
      if (plan) waiting.append(el("br"), button(`Review the plan (${plan.steps.length} ${plan.steps.length === 1 ? "step" : "steps"})`, `review-${plan.id}`, () => this.review(plan.id)));
    }
  }

  // ------------------------------------------------------------------ plans

  private plans(v: AssistantView): HTMLElement {
    const list = el("ul");
    for (const p of v.plans) {
      const approved = v.approved.includes(p.id);
      list.append(el("li", {}, el("span", { text: `Plan ${p.id} · proposed ${ago(p.proposedAt)}${approved ? " · approved" : ""} ` }), button(`Review the plan (${p.steps.length} ${p.steps.length === 1 ? "step" : "steps"})`, `open-${p.id}`, () => this.review(p.id))));
    }
    return el("section", { cls: "plans" }, el("h2", { text: "Plans" }), list);
  }

  /** The plan screen: the stored steps, exactly, and the approval. */
  private review(id: string): void {
    const p = this.view?.plans.find((x) => x.id === id);
    if (!p) return this.say(`Plan ${id} is no longer proposed: plans lapse 30 minutes after they are proposed.`);
    const steps = el("ol", { id: "plan-steps" });
    for (const s of p.steps) steps.append(el("li", { text: stepLine(s, this.names) }));
    const intent = this.intents.get(id);
    const approved = this.view!.approved.includes(p.id);
    const name = this.view?.designated ? this.names(this.view.designated) : "the designated machine";
    const screen = el(
      "section",
      { id: "plan", cls: "plan" },
      el("h2", { text: `Plan ${p.id} · proposed ${ago(p.proposedAt)}` }),
      ...(intent ? [el("blockquote", { text: intent })] : []),
      steps,
      el("p", { text: "Expires 30 min after approval. Each step runs once." }),
      el(
        "p",
        { cls: "actions" },
        // Approved once: approving again would only move its 30 minutes.
        ...(approved
          ? [el("span", { text: "Approved." })]
          : [
              button(`Approve with ${this.words.proof}`, "approve", () =>
                this.act(() =>
                  this.stepUp(async () => {
                    await this.g.write({ type: "approvePlan", plan: p.id, steps: p.hashes }, `Approve plan ${p.id}`);
                    return `Approved: ${name} carries out plan ${p.id}, each step once.`;
                  }),
                ),
              ),
            ]),
        button(approved ? "Back" : "Not now", "not-now", () => this.show()),
      ),
    );
    this.root.replaceChildren(this.said, screen);
  }

  // ------------------------------------------------------------------ brief

  private brief(v: AssistantView): HTMLElement {
    const b = v.brief!;
    return el("section", { cls: "brief" }, el("h2", { text: b.wrap ? "The evening wrap" : "The brief" }), el("p", { cls: "agent", text: b.text }), el("p", { cls: "hint", text: ago(b.at) }));
  }

  // ------------------------------------------------------------------ rules

  private rules(v: AssistantView): HTMLElement {
    const section = el("section", { cls: "rules" }, el("h2", { text: "Rules" }));
    const fields = (lines: string[]) => el("ul", { cls: "fields" }, ...lines.map((l) => el("li", { text: l })));
    for (const p of v.proposals) {
      section.append(
        el(
          "div",
          { cls: "rule proposal" },
          el("p", { text: `Proposed: ${p.statement}` }),
          fields(ruleFields(p)),
          button(`Accept with ${this.words.proof}`, `accept-${p.id}`, () =>
            this.act(() =>
              this.stepUp(async () => {
                const rule = ruleOf(p);
                await this.g.write({ type: "acceptRule", rule }, "Accept a rule");
                return `Rule ${rule.id} accepted: ${rule.statement}`;
              }),
            ),
          ),
        ),
      );
    }
    for (const r of v.rules) {
      section.append(
        el(
          "div",
          { cls: "rule" },
          el("p", { text: `Rule ${r.id}: ${r.statement}` }),
          fields(ruleFields(r)),
          button(`Delete with ${this.words.proof}`, `delete-${r.id}`, () =>
            this.act(async () => {
              // A deletion only narrows (D14): every machine honours it, at any level.
              await this.g.write({ type: "deleteRule", rule: r.id }, "Delete a rule");
              return `Rule ${r.id} deleted: Gruntas no longer answers by it.`;
            }),
          ),
        ),
      );
    }
    if (!v.proposals.length && !v.rules.length) section.append(el("p", { text: "No rules, and none proposed." }));
    return section;
  }

  // ----------------------------------------------------------------- ledger

  private ledger(): HTMLElement {
    const list = el("ol", { id: "ledger", cls: "ledger" });
    const section = el("section", { cls: "ledger" }, el("h2", { text: "What Gruntas did" }), list);
    const more = (page: string | null) =>
      button(page ? "More" : "Show the ledger", page ? "ledger-more" : "ledger-show", async () => {
        const v = this.view;
        if (!v?.designated) return this.say("The assistant is off: there is no ledger to read.");
        section.querySelector("#ledger-more, #ledger-show")?.remove();
        const answer = await this.g.command(v.designated, { type: "ledger", page }).catch((e) => ({ type: "refused", code: "", message: message(e) }) as HostAnswer);
        if (answer.type !== "ledger") return this.say(answer.type === "refused" ? answer.message : `${this.names(v.designated)} answered with ${answer.type}.`);
        for (const e of answer.entries as LedgerEntry[]) list.append(el("li", { text: `${day(e.at)} · ${e.tool} · ${e.summary} · ${e.outcome}${e.why ? ` — ${e.why}` : ""}` }));
        if (!answer.entries.length && !page) list.append(el("li", { text: "Nothing yet." }));
        if (answer.next) section.append(more(answer.next));
      });
    section.append(more(null));
    return section;
  }

  // --------------------------------------------------------------- settings

  private settings(v: AssistantView): HTMLElement {
    const s = el("section", { cls: "settings" }, el("h2", { text: "Settings" }));
    const lease = leaseLines(v, this.names);
    s.append(el("p", { id: "lease", text: lease.lapses }));
    if (v.on) {
      if (lease.question) s.append(el("p", { id: "renewal", text: lease.question }));
      s.append(el("p", { cls: "actions" }, button(lease.question ? `Keep it on with ${this.words.proof}` : `Renew the lease with ${this.words.proof}`, "renew", () => this.act(() => this.stepUp(async () => (await this.g.write({ type: "renewLease" }, "Keep Gruntas on for 30 more days"), "Renewed: the assistant stays on for 30 more days."))))));
      const paused = pauseLine(v);
      if (paused) s.append(el("p", { id: "paused", text: paused }), el("p", { cls: "actions" }, button(`Resume with ${this.words.proof}`, "resume", () => this.act(() => this.stepUp(async () => (await this.g.write({ type: "resume" }, "Resume Gruntas"), "Resumed: Gruntas runs again today."))))));
      s.append(el("p", { cls: "actions" }, button("Turn Gruntas off", "off", () => this.act(async () => (await this.g.write({ type: "off" }), "Gruntas is off. Turn it on again at a terminal: gruntas assistant on.")))));
    }

    // Focus, and the brief's and wrap's times: the daily Face ID's (D11).
    s.append(
      el("h3", { text: "Focus" }),
      el("p", {}, input("focus", v.focus ?? "", "Focus", { maxlength: "200" })),
      el("p", { cls: "actions" }, button("Save the focus", "save-focus", () => this.act(async () => {
        const focus = value("focus").trim() || null;
        await this.g.write({ type: "focus", focus });
        return focus ? `Focus: ${focus}` : "No focus.";
      }))),
      el("h3", { text: "The brief and the wrap" }),
      el("p", {}, input("brief-at", v.briefAt ?? "", "Brief at", { placeholder: "as set", inputmode: "numeric" }), input("wrap-at", v.wrapAt ?? "", "Wrap at", { placeholder: "off", inputmode: "numeric" })),
      el("p", { cls: "actions" }, button("Save the times", "save-times", () => this.act(async () => {
        const [briefAt, wrapAt] = [timeOf(value("brief-at")), timeOf(value("wrap-at"))];
        if (briefAt === undefined || wrapAt === undefined) throw new Error("give a time as HH:MM, 24-hour, or leave it empty");
        await this.g.write({ type: "times", briefAt, wrapAt });
        return `The brief at ${briefAt ?? "its usual time"}, the wrap ${wrapAt ? `at ${wrapAt}` : "off"}.`;
      }))),
    );
    const fingerprint = el("p", { id: "fingerprint", text: this.fingerprint ? `Approval key ${this.fingerprint}` : `This ${this.words.device}'s approval key was made before it was remembered here.` });
    if (!this.fingerprint && this.reveal) {
      const reveal = this.reveal;
      fingerprint.textContent = "";
      fingerprint.append(button(`Show its approval key with ${this.words.proof}`, "fingerprint-show", () => this.act(async () => {
        this.fingerprint = await reveal();
        return "Published: pin it on a machine with gruntas remote full.";
      })));
    }
    s.append(this.lower(), this.rings(), el("h3", { text: `This ${this.words.device}` }), fingerprint);
    return s;
  }

  /** Lower a setting on any machine (D10, D11): narrows only, so every level takes it. */
  private lower(): HTMLElement {
    const machine = el("select", { id: "lower-machine" });
    for (const m of this.machines) machine.append(new Option(m.name, m.id));
    const setting = el("select", { id: "lower-setting" });
    for (const k of Object.keys(LOWERED)) setting.append(new Option(k, k));
    const to = el("select", { id: "lower-value" });
    const values = () => to.replaceChildren(...LOWERED[setting.value as keyof typeof LOWERED].map((x) => new Option(x, x)));
    setting.addEventListener("change", values);
    values();
    return el(
      "div",
      { cls: "lower" },
      el("h3", { text: "Lower a setting" }),
      el("p", { cls: "hint", text: "A phone only narrows a setting; raising one takes a terminal." }),
      el("p", {}, el("label", { text: "Machine " }, machine), el("label", { text: " Setting " }, setting), el("label", { text: " To " }, to)),
      el("p", { cls: "actions" }, button("Lower", "lower", () => this.act(async () => {
        const name = this.names(machine.value);
        const answer = await this.g.command(machine.value, { type: "lower", setting: setting.value as keyof typeof LOWERED, value: to.value }, 60_000);
        // What the designated machine takes may have changed: asked again.
        this.asked = false;
        if (answer.type === "lowered") return `On ${name}, ${answer.setting} is ${answer.value} now.`;
        throw new Error(answer.type === "refused" ? answer.message : `${name} answered with ${answer.type}`);
      }))),
    );
  }

  /** Ring preferences (D8): each class, the quiet hours and the budget, kept by the registry. */
  private rings(): HTMLElement {
    const box = el("div", { id: "rings", cls: "rings" }, el("h3", { text: "Rings" }), el("p", { text: "Reading your ring preferences…" }));
    const zone = Intl.DateTimeFormat().resolvedOptions().timeZone || "UTC";
    void this.g
      .preferences()
      .catch(() => null)
      .then((p) => {
        const prefs = p ?? defaultPreferences(zone);
        const classes = el("ul", { cls: "classes" });
        for (const [c, said] of RING_CLASSES) {
          const i = el("input", { id: `ring-${c}` });
          i.type = "checkbox";
          i.checked = prefs.classes[c] ?? true;
          classes.append(el("li", {}, el("label", {}, i, document.createTextNode(` ${said}`))));
        }
        const toggle = (id: string, on: boolean, text: string) => {
          const i = el("input", { id });
          i.type = "checkbox";
          i.checked = on;
          return el("label", {}, i, document.createTextNode(text));
        };
        box.replaceChildren(
          el("h3", { text: "Rings" }),
          classes,
          el("p", {}, toggle("quiet-on", prefs.quiet !== null, " Quiet hours "), input("quiet-from", prefs.quiet?.from ?? "22:00", "from"), input("quiet-to", prefs.quiet?.to ?? "08:00", "to")),
          el("p", {}, toggle("budget-on", prefs.budget !== null, " At most "), input("budget", String(prefs.budget ?? 6), "loud rings an hour", { inputmode: "numeric", size: "3" })),
          el("p", { cls: "actions" }, button("Save the rings", "save-rings", () => this.act(async () => {
            const quiet = { from: timeOf(value("quiet-from")), to: timeOf(value("quiet-to")) };
            if (checked("quiet-on") && (!quiet.from || !quiet.to)) throw new Error("give the quiet hours as HH:MM, 24-hour");
            const budget = Number(value("budget"));
            if (checked("budget-on") && !(Number.isInteger(budget) && budget >= 1 && budget <= 60)) throw new Error("the budget is 1 to 60 loud rings an hour");
            const next: RingPreferences = {
              classes: Object.fromEntries(RING_CLASSES.map(([c]) => [c, checked(`ring-${c}`)])),
              quiet: checked("quiet-on") ? { from: quiet.from!, to: quiet.to! } : null,
              budget: checked("budget-on") ? budget : null,
              timeZone: zone,
            };
            await this.g.savePreferences(next);
            return "Ring preferences saved.";
          }))),
        );
      });
    return box;
  }
}

function message(e: unknown): string {
  return e instanceof Error ? e.message : String(e);
}
