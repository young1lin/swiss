/*
 * Copyright 2026 young1lin
 *
 * Licensed under the Apache License, Version 2.0 (the "License");
 * you may not use this file except in compliance with the License.
 * You may obtain a copy of the License at
 *
 *     https://www.apache.org/licenses/LICENSE-2.0
 *
 * Unless required by applicable law or agreed to in writing, software
 * distributed under the License is distributed on an "AS IS" BASIS,
 * WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
 * See the License for the specific language governing permissions and
 * limitations under the License.
 */

import { $, api, apiJson, refocusIfIdle, targetEl, toast } from "../util.js";
import { fill, h } from "../h.js";
import { currentView } from "../ui-state.js";
import { desktopQuit } from "../desktop.js";
import { tr } from "../i18n.js";
import { btn, card, closeSheet, emptyNode, hint, paneBody, paneHead, row, section, sheet, showSheet, sw } from "../ui/index.js";
import { aboutSection, handleAboutClick, resetAbout, unwatchAbout, watchAbout } from "./system-about.js";
import { applySkills, handleSkillsClick, resetSkills, skillsSection } from "./system-skills.js";
import type { PageAction } from "../types/dom.js";
import { mark, openAction } from "../assistant/page-actions.js";
import type { ApiMachineSetting as MachineSetting, ApiSkillsResponse, MachineSettingKey as MachineKey } from "../types/api.js"; // Admin API contracts.
const machine: Record<MachineKey, MachineSetting | null> = { autostart: null, "user-path": null };
const busy = new Set<MachineKey>();
let generation = 0;

export function startupRowNode(a: MachineSetting | null): HTMLElement | null {
  return a ? row({
    name: tr("plugins.startSwissWhenYou"), sub: a.detail || null,
    toggle: sw(a.enabled, tr("plugins.toggleStartSign"), { data: { "autostart-toggle": true, "machine-toggle": "autostart" }, disabled: busy.has("autostart") }),
    data: { autostart: true }, title: a.command || undefined,
  }) : null;
}

export function pathRowNode(p: MachineSetting | null): HTMLElement | null {
  return p ? row({
    name: tr("plugins.swissOnYourPath"), sub: p.detail || null,
    toggle: sw(p.enabled, tr("plugins.togglePath"), { data: { "userpath-toggle": true, "machine-toggle": "user-path" }, disabled: busy.has("user-path") }),
    data: { userpath: true }, title: p.dir || undefined,
  }) : null;
}

async function readStatus<T>(path: string): Promise<T | null> {
  try { const r = await api(path); return r.ok ? await r.json() as T : null; }
  catch { return null; }
}

function patchMachine(): void {
  for (const key of ["autostart", "user-path"] as const) {
    const toggle = document.querySelector<HTMLButtonElement>('[data-machine-toggle="' + key + '"]');
    if (toggle) {
      toggle.disabled = busy.has(key);
      toggle.setAttribute("aria-checked", String(!!machine[key]?.enabled));
    }
  }
}

async function toggleMachine(key: MachineKey): Promise<void> {
  const current = machine[key];
  if (!current || busy.has(key)) return;
  const ticket = generation;
  const pressed = document.activeElement;
  busy.add(key); patchMachine();
  const next = await apiJson<MachineSetting>("/api/" + key, { method: "PUT", body: JSON.stringify({ enabled: !current.enabled }) });
  if (ticket !== generation || currentView() !== "system") return;
  busy.delete(key);
  if (next) { machine[key] = next; if (key === "user-path") toast(tr("plugins.pathNewTerminals")); }
  patchMachine(); refocusIfIdle(pressed);
}

/** The process action is deliberately a Settings page, not permanent app chrome: quitting the
 *  whole toolbox is destructive, rare, and belongs beside other host-owned controls.
 *
 *  Built with h() (SPEC §panel.toolchain): every string here is the panel's own prose, so the security
 *  face that moved the other views off innerHTML does not exist on this page - what the
 *  builders buy here is the ledger (the file joins the node side of the eventual ratchet)
 *  and a pane whose wiring survives its own repaint.
 *
 *  On the library since SPEC §panel.settings: paneHead, section + card, and the one row(). The Quit
 *  button keeps its red on the row - the prototype's call, and the exception rule 4 allows
 *  for a page whose ONE act is the destructive one: there is no overflow to hide it in, and
 *  the sheet it opens is the confirmation. */
function systemBodyNode(): HTMLElement {
  const controls = [startupRowNode(machine.autostart), pathRowNode(machine["user-path"])].filter((node): node is HTMLElement => node !== null);
  return paneBody({ wide: true },
    paneHead({ desc: tr("system.descOneLine") }),
    aboutSection(),
    controls.length ? section({ cap: tr("plugins.thisMachine") }, card(controls)) : null,
    skillsSection(),
    section({ cap: tr("system.runtime") },
      card(row({
        name: tr("system.quitSwiss"),
        sub: tr("system.gracefullyStopMcpsTunnels"),
        primary: btn(tr("system.quitSwiss"), { kind: "danger", id: "system-quit" }),
      }))));
}

function quitSheetNode(): HTMLElement {
  return sheet({
    title: tr("system.quitSwiss2"),
    label: tr("system.quitSwiss"),
    body: [
      h("p", null, tr("system.disconnectsEveryMcpClient")),
      hint([tr("system.configurationLogsKeptStart"), h("code", null, "swiss start"), tr("system.startAgainTail")]),
    ],
    foot: [
      btn(tr("system.cancel"), { id: "quit-cancel" }),
      btn(tr("system.quitSwiss"), { kind: "danger", id: "quit-confirm" }),
    ],
  });
}

function openQuitSheet(): void {
  // showSheet unhides the host BEFORE it paints (the house sheet idiom) and claims the
  // backdrop click. Per-open wiring of the two buttons IS the idiom (ui/sheet.ts, the
  // one-field sheet): #sheet is a shared shell host that outlives this view, so its controls
  // are claimed here and only here - not delegated from the pane, which does not own the sheet.
  showSheet(quitSheetNode());
  $("quit-cancel").onclick = closeSheet;
  $("quit-confirm").onclick = () => { void requestQuit(); };
  $("quit-cancel").focus();
}

async function requestQuit(): Promise<void> {
  const button = $<HTMLButtonElement>("quit-confirm");
  if (button) { button.disabled = true; button.textContent = tr("system.quitting"); }
  const stopped = await apiJson("/api/shutdown", { method: "POST" });
  if (!stopped) {
    if (button) { button.disabled = false; button.textContent = tr("system.quitSwiss"); }
    return;
  }
  closeSheet();
  // The window goes with the gateway in the desktop app (SPEC §host.gui): the page it would show
  // next can never load again, and leaving the shell standing held the single-instance claim
  // hostage. A browser tab keeps the "stopping" page below.
  if (desktopQuit()) return;
  // A slow response must not overwrite a different page reached while the sheet was open.
  if (currentView() === "system") {
    fill($("pane"), emptyNode({
      icon: "power",
      title: tr("system.swissStopping"),
      hint: tr("system.localProcessClosingGracefully"),
    }));
  }
}

async function mount(): Promise<void> {
  const ticket = ++generation;
  busy.clear();
  const [startup, path, checked] = await Promise.all([
    readStatus<MachineSetting>("/api/autostart"), readStatus<MachineSetting>("/api/user-path"),
    readStatus<ApiSkillsResponse>("/api/skills"),
  ]);
  if (ticket !== generation || currentView() !== "system") return;
  machine.autostart = startup; machine["user-path"] = path; applySkills(checked);
  fill($("pane"), systemBodyNode());
  watchAbout();
  // One delegated claim on the pane (SPEC §panel.toolchain): the quit button is reached through the
  // pane's own listener, so the wiring survives any repaint of the pane's children.
  $("pane").onclick = (event: MouseEvent): void => {
    const hit = targetEl(event);
    if (hit && handleAboutClick(hit)) return;
    if (hit && handleSkillsClick(hit)) return;
    if (hit?.closest("#system-quit")) openQuitSheet();
    const key = targetEl(event)?.closest("[data-machine-toggle]")?.getAttribute("data-machine-toggle");
    if (key === "autostart" || key === "user-path") void toggleMachine(key);
  };
}

/** The sections the page draws now, by the name the assistant uses, found by their caption. */
function sectionsDrawn(): Map<string, HTMLElement> {
  const caps: [string, string][] = [
    ["about", tr("system.about")], ["machine", tr("plugins.thisMachine")],
    ["skills", tr("system.skills")], ["runtime", tr("system.runtime")],
  ];
  const out = new Map<string, HTMLElement>();
  const pane = document.getElementById("pane");
  for (const sec of Array.from(pane ? pane.querySelectorAll<HTMLElement>("section") : [])) {
    const cap = sec.querySelector(".sec-cap")?.textContent || "";
    const hit = caps.find(([, words]) => words === cap);
    if (hit && !out.has(hit[0])) out.set(hit[0], sec);
  }
  return out;
}

/** SPEC §panel.assistant Page hooks: the sections and the two machine switches; open marks a
 *  section. Quit, the switches and the skill buttons stay the human's. */
function agentContext(): Record<string, unknown> {
  return {
    sections: Array.from(sectionsDrawn().keys()),
    startup: machine.autostart ? machine.autostart.enabled : null,
    userPath: machine["user-path"] ? machine["user-path"].enabled : null,
  };
}
function agentActions(): PageAction[] {
  return [openAction("section", () => Array.from(sectionsDrawn().keys()), (name) => {
    const sec = sectionsDrawn().get(name);
    if (sec) mark(sec);
    return { highlighted: !!sec };
  })];
}

function unmount(): void {
  generation++;
  unwatchAbout();
  resetAbout();
  resetSkills();
  busy.clear();
  machine.autostart = null;
  machine["user-path"] = null;
}

export { agentActions, agentContext, mount, mount as refresh, unmount, openQuitSheet, quitSheetNode, requestQuit, systemBodyNode };
