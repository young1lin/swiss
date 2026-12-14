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

/* How the window's calls are approved (SPEC §panel.assistant): Ask first, the default, where a
 * call that changes or runs something waits for the reader's card, or Full access, where
 * operate, configure and exec run without one and only a secret still asks. The pick is the
 * reader's per agent, remembered per browser, and a send names it; it holds from the next
 * send. Picking Full access asks once, in its own dialog, before it holds.
 *
 * The server tells the model when a send's approval moved by appending it to the reader's
 * words (APPROVAL_LEAD, mod.rs approval_note); a restored turn shows the words without it. */
import { fill, h } from "../h.js";
import { tr } from "../i18n.js";
import { btn, iconNode, popupMenu, stackSheet } from "../ui/index.js";

                                    

const KEY = "swiss.assistant.access.";
/** The lead the server writes before a moved approval (mod.rs APPROVAL_LEAD). */
export const APPROVAL_LEAD = "\n\nApproval now: ";
const APPROVAL_WORDS = /^runs without asking: read(?:, (?:operate|configure|exec))*; asks the human first: (?:(?:operate|configure|exec), )*secret$/;

/** The picks this page made: they hold even where the browser keeps nothing. */
const held = new Map                ();

export function readAccess(agent        )         {
  const mine = held.get(agent);
  if (mine) return mine;
  try {
    return localStorage.getItem(KEY + agent) === "full" ? "full" : "ask";
  } catch {
    return "ask";
  }
}

function writeAccess(agent        , access        )       {
  held.set(agent, access);
  try { localStorage.setItem(KEY + agent, access); } catch { /* held for this page */ }
}

function accessWord(access        )         {
  return tr(access === "full" ? "assistant.access.full" : "assistant.access.ask");
}

function accessIcon(access        )         {
  return access === "full" ? "shield-alert" : "shield";
}

function accessTip(access        )         {
  return tr(access === "full" ? "assistant.access.fullTip" : "assistant.access.askTip");
}

/** The button as the agent's pick stands, hidden without an agent. */
export function paintAccess(b                   , agent               )       {
  b.hidden = !agent;
  if (!agent) return;
  const access = readAccess(agent);
  fill(b, iconNode(accessIcon(access)), h("span", null, accessWord(access)), iconNode("chevron-up"));
  b.setAttribute("data-access", access);
  b.title = accessTip(access);
}

/** The dialog Full access opens before it holds: Cancel keeps Ask first. */
function confirmFull(yes            )       {
  const layer = stackSheet();
  const cancel = btn(tr("ui.cancel"), { kind: "ghost" });
  const enable = btn(tr("assistant.access.enable"), { kind: "danger", data: { accessenable: "" } });
  cancel.onclick = ()       => { layer.close(); };
  enable.onclick = ()       => { layer.close(); yes(); };
  layer.paint({
    title: tr("assistant.access.confirmTitle"),
    body: h("p", { data: { accessconfirm: "" } }, tr("assistant.access.confirmBody")),
    foot: [h("span", { class: "grow" }), cancel, enable],
  });
  cancel.focus();
}

/** The button's menu: Ask first and Full access, the agent's pick checked. */
export function accessMenu(b                   , agent        , changed            )       {
  const now = readAccess(agent);
  const choose = (next        )       => { writeAccess(agent, next); paintAccess(b, agent); changed(); };
  popupMenu(b.getBoundingClientRect(), [
    {
      label: accessWord("ask"), icon: accessIcon("ask"), title: accessTip("ask"), pick: true, on: now === "ask",
      fn: ()       => { choose("ask"); },
    },
    {
      label: accessWord("full"), icon: accessIcon("full"), title: accessTip("full"), pick: true, on: now === "full",
      fn: ()       => { if (readAccess(agent) !== "full") confirmFull(()       => { choose("full"); }); },
    },
  ]);
}

/** The reader's words without the approval note the server appended to them. Only the
 *  server's exact shape at the very end is a note. */
export function withoutApprovalNote(text        )         {
  const at = text.lastIndexOf(APPROVAL_LEAD);
  if (at < 0) return text;
  return APPROVAL_WORDS.test(text.slice(at + APPROVAL_LEAD.length)) ? text.slice(0, at) : text;
}
