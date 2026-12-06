// Confirm (the chat-first Telegram spec, D4, D10, D22, R-TC-8; design
// revision 2): the Mini App opened from a chat button on one item, the
// ring's `?m=<machine>&r=<nonce>`. The machine says what the nonce names
// (a hint, never authority: the item must be one this phone opens itself),
// and its `remote` level, which an older machine's answer lacks (D22).
//
// - A decision not marked reversible: its options, the recommended one
//   picked, and the button named for the pick. The device key signs the
//   `decide`, taken at `remote answer` or above.
// - A permission prompt's Allow, a plan, a rule to accept: a step-up, the
//   approval key after a fresh Face ID, taken at `remote full`; below it,
//   Confirm says so before any Face ID, with the command that raises it.
// - A rule to delete: a step-up too, at any level that opens the ring
//   (`answer` and up; it only narrows). At `off` the machine opens no ring,
//   and Confirm says what each kind of item needs, before any Face ID.
//
// Done says what happened, with a success haptic, and the Mini App closes
// itself. Agents' words (a question, an option, a step, a statement, a
// tool's input) are drawn with textContent only.

import type { AssistantView, HostAnswer, StoredRecommendation } from "gruntas-wasm";
import type { Bridge } from "./bridge.ts";
import { commandOn, listMachines, signedGet, type Link } from "../inbox/inbox.ts";
import { listsOf, type Decision, type Machine } from "../inbox/model.ts";
import { clean, visible } from "../popup/confirmations.ts";
import type { Gruntas } from "../assistant/gruntas.ts";
import { ruleFields, ruleOf } from "../assistant/model.ts";
import { ago, atLeast, isLevel, labelLine, planTitle, shortDay, shortSession, stepsWord, stepWords, type Level } from "./words.ts";
import { button, closeAfterSuccess, closeApp, command, done, el, head, screen } from "./ui.ts";

export interface ConfirmDeps {
  root: HTMLElement;
  bridge: Bridge;
  link: Link;
  gruntas: Gruntas;
  /** A fresh Face ID and the approval seed it derives, the worker's to wipe. */
  stepUp(reason: string): Promise<Uint8Array>;
  /** False once the keys locked: nothing still awaited draws then. */
  alive(): boolean;
}

/** How long Confirm waits on the machine's answer to what the ring names. */
const RING_MS = 30_000;
/** The most `lists` pages read looking for the decision. */
const LIST_PAGES = 8;

const words = (e: unknown) => clean(e instanceof Error ? e.message : String(e), 300);

export async function openConfirm(d: ConfirmDeps, ring: { machine: string; nonce: string }): Promise<void> {
  const show = (s: HTMLElement) => {
    if (d.alive()) d.root.replaceChildren(s);
  };
  const back = () => button("secondary", "Back to the chat", () => closeApp(d.bridge), { id: "back", arm: false });
  const notice = (headline: string, body: string, label: string | null = null) => show(screen("notice", [...head(label, headline), el("p", { cls: "body" }, body)], [back()]));
  show(screen("loading", [el("p", { cls: "body" }, "Opening…")]));

  const { machines } = await listMachines(d.link);
  const m = machines.find((x) => x.id === ring.machine);
  if (!m) return notice("Not one of your machines", "The button that opened this names a machine this phone doesn't know.");
  const a = await commandOn(d.link, m.id, { type: "ring", nonce: ring.nonce }, undefined, RING_MS).catch((e) => ({ type: "refused", code: "failed", message: words(e) }) as HostAnswer);
  if (a.type === "refused") {
    if (a.code === "unknown_ring") return notice("This is no longer open", `${m.name} rang nothing like it in the last week: it was answered, or it's gone.`);
    // At `off` a machine opens no ring at all (`ring` is an `answer` command), so what it names is unknown here:
    // the screen says what each kind of item needs, before any Face ID.
    if (a.code === "remote_too_low") return show(closed(m, back()));
    if (a.code === "no_answer") return notice(`${m.name} didn't answer`, "It may be asleep or offline. Tap the button in the chat again once it's back.");
    return notice(`${m.name} didn't open it`, clean(a.message, 300));
  }
  if (a.type !== "ring") return notice(`${m.name} didn't open it`, `It answered with ${a.type}.`);
  const item = a.item;
  const project = item.what === "decision" || item.what === "list" ? item.project : null;
  // An older machine says no level (D22): it takes no answers from the chat.
  if (!isLevel(a.remote)) return show(older(m, project, back()));
  const level = a.remote;
  const c = new Confirm(d, m, level, machines, show, back);
  switch (item.what) {
    case "decision":
      return c.decision(item.decision);
    case "plan":
      return c.plan(item.plan);
    case "ruleProposal":
      return c.proposal(item.proposal);
    case "rule":
      return c.rule(item.rule);
    default:
      return notice("Nothing to confirm here", "Answer it in the chat: reply to its message there.", labelLine(m.name, project));
  }
}

/** A machine at `remote off`: nothing it rang opens from this phone until it is raised there. */
function closed(m: Machine, back: HTMLElement): HTMLElement {
  return screen(
    "remote-low",
    [
      ...head(m.name, `${m.name} is closed to this phone`),
      el("p", { cls: "body lead" }, `To answer its questions from here, run this on ${m.name}:`),
      command("gruntas remote answer"),
      el("p", { cls: "body after" }, "Approving a plan, accepting a rule or allowing a tool needs gruntas remote full. Then tap the button in the chat again."),
    ],
    [back],
  );
}

/** D22's state: the machine named, and the command that brings it up to date. */
function older(m: Machine, project: string | null, back: HTMLElement): HTMLElement {
  return screen(
    "older",
    [
      ...head(labelLine(m.name, project), `Update ${m.name} first`),
      el("p", { cls: "body lead" }, `It runs an older Gruntas that can’t take answers from your phone. On ${m.name}, run:`),
      command("gruntas upgrade"),
      el("p", { cls: "body after" }, `Answer this one on ${m.name}. Later questions will arrive with buttons.`),
    ],
    [back],
  );
}

class Confirm {
  private readonly d: ConfirmDeps;
  private readonly m: Machine;
  private readonly level: Level;
  private readonly machines: Machine[];
  private readonly show: (s: HTMLElement) => void;
  private readonly back: () => HTMLButtonElement;

  constructor(d: ConfirmDeps, m: Machine, level: Level, machines: Machine[], show: (s: HTMLElement) => void, back: () => HTMLButtonElement) {
    this.d = d;
    this.m = m;
    this.level = level;
    this.machines = machines;
    this.show = show;
    this.back = back;
  }

  private readonly name = (id: string) => this.machines.find((x) => x.id === id)?.name ?? shortSession(id);

  private notice(headline: string, body: string, label: string | null = null): void {
    this.show(screen("notice", [...head(label, headline), el("p", { cls: "body" }, body)], [this.back()]));
  }

  /** Below the level an act needs: said before any Face ID, with the command that raises it (R-TC-8). */
  private tooLow(project: string | null, need: Level, tap: string): void {
    const what = need === "answer" ? "Answers" : "Approvals";
    this.show(
      screen(
        "remote-low",
        [...head(labelLine(this.m.name, project), `${what} are off on ${this.m.name}`), el("p", { cls: "body lead" }, `Turn them on from ${this.m.name} itself:`), command(`gruntas remote ${need}`), el("p", { cls: "body after" }, `Then tap ${tap} in the chat again.`)],
        [this.back()],
      ),
    );
  }

  /** The act's outcome: done, the machine's refusal said in place, or the level it needs. */
  private async act(problem: HTMLElement, run: () => Promise<HostAnswer | null>, ok: () => HTMLElement, project: string | null, need: Level, tap: string): Promise<void> {
    problem.textContent = "";
    let a: HostAnswer | null;
    try {
      a = await run();
    } catch (e) {
      problem.textContent = `It didn't go through: ${words(e)}`;
      return;
    }
    if (a?.type === "refused") {
      if (a.code === "remote_too_low") return this.tooLow(project, need, tap);
      problem.textContent = clean(a.message, 300) || `${this.m.name} refused it.`;
      return;
    }
    this.show(ok());
    if (this.d.alive()) closeAfterSuccess(this.d.bridge);
  }

  private notNow(): HTMLButtonElement {
    return button("plain", "Not now", () => closeApp(this.d.bridge), { id: "not-now", arm: false });
  }

  // ------------------------------------------------------------ decisions

  /** The decision as the machine's `lists` holds it, which the worker's gate also needs to have opened before it signs a `decide`. */
  private async find(id: string): Promise<Decision | null> {
    let page: string | null = null;
    for (let i = 0; i < LIST_PAGES; i++) {
      const a = await commandOn(this.d.link, this.m.id, { type: "lists", page });
      if (a.type === "refused") throw new Error(clean(a.message, 300));
      const found = listsOf(a).decisions.find((x) => x.id === id);
      if (found) return found;
      page = a.type === "lists" && typeof a.next === "string" ? a.next : null;
      if (page === null) return null;
    }
    return null;
  }

  /** The assistant, opened in the worker's gate: its epoch, which an Allow is approved under, and Gruntas's recommendations. */
  private async assistant(): Promise<Pick<AssistantView, "recommendations">> {
    const l = this.d.link;
    const record = async (kind: string) => {
      const r = await signedGet(l, `/v1/users/${l.userId}/records/${kind}`);
      if (!r.ok) return null;
      const { record: x } = (await r.json()) as { record?: { sealed?: string; revision?: number } };
      return x?.sealed && typeof x.revision === "number" ? { sealed: Uint8Array.from(x.sealed.match(/../g) ?? [], (h) => parseInt(h, 16)), revision: x.revision } : null;
    };
    const [rec, notebook] = await Promise.all([record("assistantV2"), record("notebook")]);
    return l.call<AssistantView>("inboxOpenAssistant", { userId: l.userId, record: rec?.sealed, recordRevision: rec?.revision ?? 0, notebook: notebook?.sealed, notebookRevision: notebook?.revision ?? 0 }).catch(() => ({ recommendations: [] }));
  }

  async decision(id: string): Promise<void> {
    let found: Decision | null;
    let view: Pick<AssistantView, "recommendations">;
    try {
      [found, view] = await Promise.all([this.find(id), this.assistant()]);
    } catch (e) {
      return this.notice(`${this.m.name} didn't open it`, words(e));
    }
    if (!found) return this.notice("This is no longer open", `${this.m.name} holds no such question any more.`);
    const d = found;
    if (d.state !== "open") return this.notice("Already answered", d.answer?.text ?? d.options.find((o) => o.id === d.answer?.option)?.label ?? "Someone answered it before you.", labelLine(this.m.name, d.project));
    if (d.permission) return this.permission(d);
    if (!atLeast(this.level, "answer")) return this.tooLow(d.project, "answer", "the button");
    const rec: StoredRecommendation | undefined = view.recommendations.find((r) => r.machine === this.m.id && r.decision === d.id && d.options.some((o) => o.id === r.option));
    const recommended = rec ? { option: rec.option, why: clean(rec.why, 300) } : d.suggests;
    let picked = recommended?.option ?? d.options[0]?.id ?? "";
    const label = () => d.options.find((o) => o.id === picked)?.label ?? "";
    const meta = d.reversible ? [`Asked ${ago(d.openedAt)} by session ${shortSession(d.openedBy)}`] : [el("span", { cls: "strong" }, "Can’t be undone"), ` · asked ${ago(d.openedAt)} by session ${shortSession(d.openedBy)}`];
    const choiceLabel = el("span", { cls: "choice" }, label());
    const problem = el("p", { cls: "problem", id: "problem" });
    const options = el("div", { cls: "group options", id: "options" });
    for (const o of d.options) {
      const input = el("input", {});
      input.type = "radio";
      input.name = "option";
      input.value = o.id;
      input.checked = o.id === picked;
      input.addEventListener("change", () => {
        picked = o.id;
        choiceLabel.textContent = label();
      });
      const why = recommended?.option === o.id ? `Recommended${recommended.why ? ` · ${recommended.why}` : ""}` : null;
      options.append(el("label", { cls: "row option", data: { option: o.id } }, input, el("span", { cls: "radio" }), el("span", { cls: "words" }, el("span", { cls: "text" }, o.label), why ? el("span", { cls: "detail" }, why) : null)));
    }
    const answer = button("primary", choiceLabel, () => this.act(problem, () => commandOn(this.d.link, this.m.id, { type: "decide", decision: d.id, choice: { option: picked } }), () => done("Answered", `${label()}. The run carries on.`), d.project, "answer", "the button"), { id: "confirm", faceId: true });
    this.show(screen("decision", [...head(labelLine(this.m.name, d.project), d.question, meta), options], [problem, answer, this.notNow()]));
  }

  private permission(d: Decision): void {
    const p = d.permission!;
    // The tool's name as the approval names it, one string wherever it shows: every hidden character and line break
    // spelled as its code point, and a name past 200 characters cut with a "…" that says so.
    const chars = [...p.tool];
    const tool = visible(chars.slice(0, 200).join("")).replace(/\n/g, "[U+000A]") + (chars.length > 200 ? "…" : "");
    // Telegram's Face ID prompt takes 128 characters of reason: the same name, cut where it says so.
    if (!atLeast(this.level, "full")) return this.tooLow(d.project, "full", "Allow");
    if (p.denyOnly || p.input === null) return this.notice("This can only be denied", "Its input is too long to show here, so it can't be allowed from a phone. Deny it in the chat.", labelLine(this.m.name, d.project));
    const input = p.input as Record<string, unknown>;
    // The whole input an Allow approves, every control and format character shown as its code point: nothing cut, nothing hidden.
    const shown = input && typeof input === "object" && Object.keys(input).length === 1 && typeof input.command === "string" ? visible(input.command) : visible(JSON.stringify(p.input, null, 2));
    const problem = el("p", { cls: "problem", id: "problem" });
    const allow = button(
      "primary",
      "Allow with Face ID",
      () =>
        this.act(
          problem,
          async () => commandOn(this.d.link, this.m.id, { type: "decide", decision: d.id, choice: { option: "a" } }, await this.d.stepUp(`Allow ${[...tool].length > 60 ? `${[...tool].slice(0, 59).join("")}…` : tool} on ${this.m.name}`)),
          () => done("Allowed", `${tool} runs once on ${this.m.name}.`),
          d.project,
          "full",
          "Allow",
        ),
      { id: "confirm", faceId: true },
    );
    this.show(screen("permission", [...head(labelLine(this.m.name, d.project), `${tool} wants to run`, `Asked ${ago(d.openedAt)} by session ${shortSession(d.openedBy)}`), el("pre", { cls: "input", id: "input" }, shown)], [problem, allow, this.notNow()]));
  }

  // ------------------------------------------------------ plans and rules

  private async view(): Promise<AssistantView | null> {
    try {
      return await this.d.gruntas.view();
    } catch (e) {
      this.notice("Gruntas didn't open", words(e));
      return null;
    }
  }

  async plan(id: string): Promise<void> {
    const v = await this.view();
    if (!v) return;
    const p = v.plans.find((x) => x.id === id);
    if (!p) return this.notice("This is no longer open", "Plans lapse 30 minutes after Gruntas proposes them. Ask Gruntas again in the chat.");
    if (v.approved.includes(p.id)) return this.notice("Already approved", `${this.m.name} carries it out, each step once.`, this.m.name);
    if (!atLeast(this.level, "full")) return this.tooLow(null, "full", "Approve");
    const title = planTitle(p.steps, this.name);
    const steps = el("ol", { cls: "group steps", id: "steps" });
    p.steps.forEach((s, i) => {
      const w = stepWords(s, this.name);
      steps.append(el("li", { cls: "row step" }, el("span", { cls: "n" }, String(i + 1)), el("span", { cls: "words" }, el("span", { cls: "text" }, w.text), el("span", { cls: "detail" }, w.where))));
    });
    const problem = el("p", { cls: "problem", id: "problem" });
    const approve = button(
      "primary",
      "Approve with Face ID",
      () =>
        this.act(
          problem,
          async () => (await this.d.gruntas.write({ type: "approvePlan", plan: p.id, steps: p.hashes }, `Approve the plan on ${this.m.name}`), null),
          () => done("Approved", p.steps.length === 1 ? `Starting ${title} on ${this.m.name}.` : `Starting the plan on ${this.m.name}.`),
          null,
          "full",
          "Approve",
        ),
      { id: "confirm", faceId: true },
    );
    this.show(screen("plan", [...head(this.m.name, title, `${stepsWord(p.steps.length)} · proposed by Gruntas ${ago(p.proposedAt)}`), steps], [problem, approve, this.notNow()]));
  }

  async proposal(id: string): Promise<void> {
    const v = await this.view();
    if (!v) return;
    const p = v.proposals.find((x) => x.id === id);
    if (!p) return this.notice("This is no longer open", "Gruntas no longer proposes this rule: it was accepted, or it lapsed.");
    if (!atLeast(this.level, "full")) return this.tooLow(p.project, "full", "Approve");
    const problem = el("p", { cls: "problem", id: "problem" });
    const accept = button(
      "primary",
      "Accept with Face ID",
      () =>
        this.act(problem, async () => (await this.d.gruntas.write({ type: "acceptRule", rule: ruleOf(p) }, "Accept a rule"), null), () => done("Accepted", "Gruntas answers by it from now on."), p.project, "full", "Approve"),
      { id: "confirm", faceId: true },
    );
    this.show(screen("rule", [...head(labelLine(this.m.name, p.project), p.statement, `Proposed by Gruntas ${ago(p.proposedAt)}`), fields(ruleFields(p))], [problem, accept, this.notNow()]));
  }

  async rule(id: string): Promise<void> {
    const v = await this.view();
    if (!v) return;
    const r = v.rules.find((x) => x.id === id);
    if (!r) return this.notice("This is no longer open", "That rule is gone already.");
    const problem = el("p", { cls: "problem", id: "problem" });
    // A deletion only narrows: every machine honours it, at any level (the Telegram spec, D14).
    const remove = button("primary", "Delete with Face ID", () => this.act(problem, async () => (await this.d.gruntas.write({ type: "deleteRule", rule: r.id }, "Delete a rule"), null), () => done("Deleted", "Gruntas no longer answers by it."), r.project, "off", "Approve"), { id: "confirm", faceId: true });
    const since = shortDay(r.acceptedAt);
    this.show(screen("rule", [...head(labelLine(this.m.name, r.project), r.statement, since ? `Your rule since ${since}` : "Your rule"), fields(ruleFields(r))], [problem, remove, this.notNow()]));
  }
}

function fields(lines: string[]): HTMLElement {
  return el("ul", { cls: "group fields" }, ...lines.map((l) => el("li", { cls: "row" }, el("span", { cls: "text" }, l))));
}
