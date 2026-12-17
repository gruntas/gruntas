// Settings (the chat-first Telegram spec, D10; design revision 2): what
// rings, when they're silent, and what this phone may do on each machine.
//
// The ring preferences are the registry's (the Telegram spec, D8), signed by
// this device and saved as they change. Each machine's `remote` level is
// read from its answer to a ping, and only ever lowered from here: a phone
// is offered the level a machine has and the narrower ones, and raising one
// takes `gruntas remote` on that machine. An older machine's ping names no
// level, so its row says it needs an update.
//
// Below them, "Scan a new machine's QR" opens the scan route (`add.ts`,
// onboarding spec R-ONB2-14): a new machine's add link, approved with Face ID.

import type { RingPreferences } from "gruntas-wasm";
import type { Bridge } from "./bridge.ts";
import { commandOn, listMachines, type Link } from "../inbox/inbox.ts";
import type { Machine } from "../inbox/model.ts";
import { clean } from "../popup/confirmations.ts";
import type { Gruntas } from "../assistant/gruntas.ts";
import { defaultPreferences } from "../assistant/model.ts";
import { budgets, budgetWord, clockWord, grouped, isLevel, levelWord, lowerLevels, RING_ROWS, rowOn, shortDay, type Level } from "./words.ts";
import { button, chevronIcon, el, mono, qrIcon, row, toggle } from "./ui.ts";

export interface SettingsDeps {
  root: HTMLElement;
  bridge: Bridge;
  link: Link;
  gruntas: Gruntas;
  /** This phone: its name, when it was paired, and its approval key's fingerprint, each when known. */
  phone: { name: string; pairedAt: string | null; fingerprint: string | null };
  alive(): boolean;
  /** The scan route: Telegram's scanner, for a new machine's add link; `said` takes the line a scan is refused with. */
  addMachine(said: (line: string) => void): void;
}

/** How long a machine's ping is waited on before its row says it is offline. */
const PING_MS = 20_000;

const words = (e: unknown) => clean(e instanceof Error ? e.message : String(e), 300);

export async function openSettings(d: SettingsDeps): Promise<void> {
  const zone = Intl.DateTimeFormat().resolvedOptions().timeZone || "UTC";
  const [prefs, listed] = await Promise.all([d.gruntas.preferences().catch(() => null), listMachines(d.link).catch(() => ({ machines: [] as Machine[], problem: null }))]);
  if (!d.alive()) return;
  const p: RingPreferences = prefs ?? defaultPreferences(zone);
  const said = el("p", { cls: "problem", id: "settings-said" });

  // ------------------------------------------------------------- rings
  const classes: Record<string, boolean> = { ...p.classes };
  let timer: ReturnType<typeof setTimeout> | undefined;
  const save = () => {
    clearTimeout(timer);
    timer = setTimeout(() => {
      const quietOn = quiet.querySelector("input")!.checked;
      const next: RingPreferences = { classes: { ...classes }, quiet: quietOn ? { from: from.value || "22:00", to: to.value || "08:00" } : null, budget: budget.value === "" ? null : Number(budget.value), timeZone: zone };
      d.gruntas.savePreferences(next).then(
        () => (said.textContent = ""),
        (e) => (said.textContent = `It wasn't saved: ${words(e)}`),
      );
    }, 300);
  };
  const ringRows = el("div", { cls: "group" });
  RING_ROWS.forEach((r, i) => {
    const on = rowOn(classes, r);
    ringRows.append(
      row(
        r.label,
        r.detail ?? null,
        toggle(`ring-${i}`, on, (now) => {
          for (const c of r.classes) classes[c] = now;
          save();
        }),
      ),
    );
  });

  // ------------------------------------------------------------- sound
  // The platform's own time input over each time, which reads as the locale says it (22:00, or 10:00 PM).
  const time = (id: string, value: string) => {
    const t = el("input", { id, cls: "time" });
    t.type = "time";
    t.value = value;
    t.setAttribute("aria-label", id === "quiet-from" ? "Quiet from" : "Quiet until");
    let last = value;
    const shown = el("span", {}, clockWord(value));
    // A desktop webview's click opens the picker too, rather than an invisible field to type in.
    t.addEventListener("click", () => {
      try {
        t.showPicker();
      } catch {
        // Opened already, or no picker here: the field takes typing.
      }
    });
    t.addEventListener("change", () => {
      // A picker's Clear leaves no time, and nothing to tap: the last one stays.
      if (!t.value) t.value = last;
      last = t.value;
      shown.textContent = clockWord(t.value);
      save();
    });
    return { input: t, shown: el("span", { cls: "clock" }, shown, t) };
  };
  const { input: from, shown: fromShown } = time("quiet-from", p.quiet?.from ?? "22:00");
  const { input: to, shown: toShown } = time("quiet-to", p.quiet?.to ?? "08:00");
  const hours = row("Hours", null, el("span", { cls: "value" }, el("span", {}, fromShown, " – ", toShown), chevronIcon()), "hours");
  hours.hidden = p.quiet === null;
  const quiet = toggle("quiet", p.quiet !== null, (on) => {
    hours.hidden = !on;
    save();
  });
  const budget = el("select", { id: "budget", cls: "picker" });
  budget.setAttribute("aria-label", "Sound limit");
  for (const n of budgets(p.budget)) budget.append(new Option(budgetWord(n), n === null ? "" : String(n), false, n === p.budget));
  const budgetShown = el("span", { cls: "shown" }, budgetWord(p.budget));
  budget.addEventListener("change", () => {
    budgetShown.textContent = budgetWord(budget.value === "" ? null : Number(budget.value));
    save();
  });
  const sound = el("div", { cls: "group" }, row("Quiet hours", "Rings come without sound", quiet), hours, row("Sound limit", "After that, one silent summary every 15 min", el("span", { cls: "value" }, budgetShown, chevronIcon(), budget), "pick"));

  // ---------------------------------------------------- what this phone may do
  const remote = el("div", { cls: "group", id: "machines" });
  for (const m of listed.machines) remote.append(machineRow(d, m, said));
  if (!listed.machines.length) remote.append(row("No machines yet", null, null));

  const phone = d.phone;
  const paired = phone.pairedAt ? shortDay(phone.pairedAt) : null;
  const key = phone.fingerprint ? ["approval key ", mono(grouped(phone.fingerprint))] : [];
  const sub = paired ? [`Paired ${paired}`, ...(key.length ? [" · ", ...key] : [])] : key.length ? ["Approval key ", mono(grouped(phone.fingerprint!))] : [];

  // ------------------------------------------------------- add a machine
  // Its refusal said right under the button the person just tapped, at the foot of a long scroll, and brought into view.
  const scanSaid = el("p", { cls: "problem", id: "scan-said" });
  const scanAdd = button(
    "plain",
    [qrIcon(), "Scan a new machine's QR"],
    () => {
      scanSaid.textContent = "";
      d.addMachine((line) => {
        scanSaid.textContent = line;
        scanSaid.scrollIntoView({ block: "nearest" });
      });
    },
    { id: "scan-add", arm: false },
  );
  scanAdd.classList.add("scan");

  d.root.replaceChildren(
    el(
      "section",
      { cls: "screen settings", data: { screen: "settings" } },
      el(
        "div",
        { cls: "content" },
        el("h1", { id: "title" }, "Settings"),
        said,
        el("h2", {}, "Ring me when"),
        ringRows,
        el("h2", {}, "Sound"),
        sound,
        el("h2", {}, "What this phone may do"),
        remote,
        el("p", { cls: "footnote" }, "Your phone can only lower these. To raise one, run ", mono("gruntas remote"), " on that machine."),
        el("div", { cls: "device", id: "device" }, el("p", { cls: "text" }, phone.name), sub.length ? el("p", { cls: "detail", id: "fingerprint" }, ...sub) : null),
        scanAdd,
        scanSaid,
      ),
    ),
  );
}

/** A machine's row: its level once its ping answers, and the narrower ones to pick from. */
function machineRow(d: SettingsDeps, m: Machine, said: HTMLElement): HTMLElement {
  const shown = el("span", { cls: "shown" }, "…");
  const picker = el("select", { id: `level-${m.id}`, cls: "picker" });
  picker.setAttribute("aria-label", `What this phone may do on ${m.name}`);
  picker.disabled = true;
  const r = row(m.name, null, el("span", { cls: "value" }, shown, chevronIcon(), picker), "pick");
  r.dataset.machine = m.id;
  const offer = (level: Level) => {
    shown.textContent = levelWord(level);
    r.dataset.level = level;
    picker.replaceChildren(...lowerLevels(level).map((l) => new Option(levelWord(l), l, false, l === level)));
    picker.disabled = level === "off";
  };
  picker.addEventListener("change", async () => {
    const was = r.dataset.level as Level;
    const value = picker.value;
    picker.disabled = true;
    shown.textContent = "Lowering…";
    const a = await d.gruntas.command(m.id, { type: "lower", setting: "remote", value }, 60_000).catch((e) => ({ type: "refused", code: "failed", message: words(e) }) as const);
    if (a.type === "lowered" && isLevel(a.value)) return offer(a.value);
    said.textContent = a.type === "refused" ? `${m.name}: ${clean(a.message, 300)}` : `${m.name} answered with ${a.type}.`;
    offer(was);
  });
  void commandOn(d.link, m.id, { type: "ping" }, undefined, PING_MS)
    .catch(() => null)
    .then((a) => {
      if (!d.alive()) return;
      if (a?.type === "pong" && isLevel(a.remote)) return offer(a.remote);
      r.classList.add("unknown");
      shown.textContent = a?.type === "pong" ? "Needs an update" : a?.type === "refused" && a.code !== "no_answer" ? "Unreachable" : "Offline";
    });
  return r;
}
