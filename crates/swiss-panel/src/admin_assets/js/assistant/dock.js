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

/* The assistant's dock (SPEC §panel.assistant): a round button at a viewport edge over every
   page, and the window it opens (ui/float.ts). Both show only while the llm module serves -
   the inventory's llm row enabled and active - and follow it as HOST.PLUGINS turns it on or
   off. Ctrl+Shift+Space opens or folds the window from anywhere but a terminal (whose keys
   are the shell's) and an IME composition.

   Nothing is built or read until the window first opens: the pane (window.ts) is made then,
   in place of an empty placeholder, and reads its agents. A language change rebuilds the
   pane's labels; the conversations, the queue and the words in the box carry over. */
import { h } from "../h.js";
import { setAssistantPainter, tr } from "../i18n.js";
import { floatDock } from "../ui/index.js";
                                                
                                                          
import { pluginInventory, watchInventory } from "../page-registry.js";
import { assistantDraft, assistantInventoryChanged, assistantPane, assistantPick, assistantShown, renderAssistant } from "./window.js";
import { mirrorOff, mirrorOn } from "./webmcp.js";

let root                     = null;
let dock                   = null;
let pane                     = null;
let serving = false;

/** Whether the inventory says the llm module serves (no inventory: no module, no assistant). */
function llmServes(rows                           )          {
  const row = rows?.plugins.find((p) => p.id === "llm");
  return !!row && row.enabled && row.state === "active";
}

/** The pane, built on the window's first open. */
function ensurePane()       {
  if (pane || !dock) return;
  const placeholder = dock.win.firstElementChild;
  pane = assistantPane({ fold: ()       => { dock?.close(); } });
  if (placeholder && !placeholder.classList.contains("float-grip")) placeholder.replaceWith(pane);
  else dock.win.prepend(pane);
}

function toggled(open         )       {
  if (open) ensurePane();
  assistantShown(open && serving);
}

function gate(rows                           )       {
  const on = llmServes(rows);
  const was = serving;
  serving = on;
  if (root) root.hidden = !on;
  if (on === was) {
    if (on) assistantInventoryChanged();
    return;
  }
  // The page's reach goes to WebMCP while the dock serves, where the browser offers it.
  if (on) mirrorOn();
  else mirrorOff();
  if (!dock) return;
  if (on) {
    if (dock.isOpen()) toggled(true);
    dock.place();
  } else {
    assistantShown(false);
  }
}

/** Repaint the labels in the new language: the button, the window's name, the pane. */
function repaint()       {
  if (!dock) return;
  const label = tr("assistant.open");
  dock.button.title = label;
  dock.button.setAttribute("aria-label", label);
  dock.win.setAttribute("aria-label", label);
  if (!pane) return;
  const draft = assistantDraft();
  const next = assistantPane({ fold: ()       => { dock?.close(); } });
  pane.replaceWith(next);
  pane = next;
  const ask = next.querySelector                     ("#asAsk");
  if (ask) ask.value = draft;
  renderAssistant();
}

function onKey(e               )       {
  if (!e.ctrlKey || !e.shiftKey || e.altKey || e.metaKey || e.isComposing) return;
  if (e.code !== "Space" && e.key !== " ") return;
  if (!serving || !dock) return;
  const at = e.target instanceof Element ? e.target : null;
  // A terminal's keys are its shell's.
  if (at?.closest(".xterm")) return;
  e.preventDefault();
  dock.toggle();
}

/** Put the dock on the page, hidden until the inventory says the llm module serves. Once. */
export function mountAssistant()       {
  if (root) return;
  dock = floatDock({
    key: "swiss.assistant.dock",
    id: "assistantWin",
    icon: "sparkles",
    label: tr("assistant.open"),
    body: h("div"),
    size: { w: 420, h: 640 },
    min: { w: 320, h: 400 },
    onToggle: toggled,
  });
  root = h("div", { id: "assistantDock", hidden: true }, dock.button, dock.win);
  document.body.appendChild(root);
  setAssistantPainter(repaint);
  document.addEventListener("keydown", onKey);
  watchInventory(gate);
  gate(pluginInventory());
}

/** Open the window, speaking with this agent when one is named (the Agents page's Open the
 *  assistant). Does nothing while the llm module does not serve. */
export function openAssistant(agent               )       {
  if (!dock || !serving) return;
  if (agent) assistantPick(agent);
  if (dock.isOpen()) { renderAssistant(); return; }
  dock.open();
}
