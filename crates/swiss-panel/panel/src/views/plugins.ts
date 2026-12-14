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

/* ================================================================================================
   Plugins — the host's own management view.

   Every other tab belongs to a plugin; this one belongs to the host, and that is why it is always
   reachable: a disabled plugin cannot serve the page that would switch it back on. An older
   gateway has no plugin host at all — page-registry.js only adds this tab once /api/plugins
   answers, so reaching mount() already means the inventory exists.

   Two writes, both revision-carrying: enable and disable send the revision the list was drawn
   from, so a second panel that changed something in between loses the race with a visible 409
   instead of silently overwriting it. A failed START is not a failed request — the row comes back
   state="failed" with its lastError, and the retry is pressing Enable again.

   Drawn from the library (SPEC §panel.settings): row() and sw() for the plugin list, section() + card()
   for their frames, pageFoot() for the revision.
   ================================================================================================ */
import type { ApiPluginRow, ApiPluginsResponse } from "../types/api.js";
import { $, apiJson, refocusIfIdle, targetEl, toast } from "../util.js";
import { fill, h } from "../h.js";
import type { HChild } from "../h.js";
import { onPluginInventory, pluginInventory, reloadPluginInventory } from "../page-registry.js";
import { tr, trn } from "../i18n.js";
import { card, dot, emptyNode, pageFoot, paneBody, paneHead, row, section, sw, tag } from "../ui/index.js";
import type { DotState } from "../ui/index.js";
import type { PageAction } from "../types/dom.js";
import { markRow, openAction } from "../assistant/page-actions.js";

let busy: Record<string, boolean> = {}; // plugin id -> true while its own toggle is in flight
let painted = ""; // the structural signature of the drawn list; a change means rebuild
let stopInventory: (() => void) | null = null;
/* The never-loaded fallback carries every field the inventory answers with, so an
   unreachable-empty list is still a truthful ApiPluginsResponse. */
function inv(): ApiPluginsResponse { return pluginInventory() || { plugins: [], revision: 0, pages: [] }; }
function rows(): ApiPluginRow[] { return inv().plugins || []; }
function signature(): string { return rows().map((p: ApiPluginRow): string => { return p.id; }).join("\n"); }

/** The dot a row needs, or null (SPEC §panel.settings). The switch already says on or off, so a plugin
 *  whose state agrees with it - on and serving, on and lazily idle, off - draws no dot at all:
 *  six green dots beside six "on" switches said the same thing twice. A dot appears only when
 *  the state is not what the switch promises: work in flight (the amber pulse) or a failed
 *  start (red, with the reason as the row's red line). An unmet requirement is not a dot: it
 *  is the "no provider" warn tag on the sub-line, beside the capability it names - a static
 *  amber dot would read as the pulse of a start. */
function stateDot(p: ApiPluginRow): DotState | null {
  if (busy[p.id] || p.state === "starting") return "starting";
  if (p.state === "stopping") return "stopping";
  if (p.state === "failed") return "error";
  return null;
}

/** What the dot says it is doing, in the host's own words - never a guess of our own. */
function stateLabel(p: ApiPluginRow): string {
  if (busy[p.id]) return tr("plugins.working");
  return p.enabled ? p.state : tr("plugins.disabled");
}

/** The dependency badge (SPEC §host.seats): the row ALWAYS names what a plugin requires -
 *  "requires connection-catalog" while the host reports the floor met, "needs X" with a
 *  "no provider" warn tag when it does not - so the build's dependency structure is visible
 *  at a glance, not only in the moment something breaks. Plugins that require nothing say
 *  nothing (null). Exported pure for the suite: the row JSON in, h() children out, so a
 *  capability name is a text node and cannot close anything (SPEC §panel.toolchain). The words carry no
 *  separator of their own: the sub-line puts the " · " between its parts (SPEC §panel.pages). */
export function requiresBadge(p: ApiPluginRow): HChild {
  const requires = p.requires || [];
  if (!requires.length) return null;
  if (p.requiresMet === false) {
    return [tr("plugins.needsList", { list: requires.join(", ") }), " ", tag(tr("plugins.provider"), { tone: "warn" })];
  }
  return tr("plugins.requiresList", { list: requires.join(", ") });
}

/** "3 pages", with the list itself on hover: the ids are for the curious, the count is what
 *  a row has room for (SPEC §panel.settings; "pages: mcps, traffic, tokens" ran every row long). */
function pagesNode(p: ApiPluginRow): HChild {
  const pages = p.pages || [];
  return pages.length
    ? h("span", { title: pages.join(", ") }, trn(pages.length, "plugins.nPages.one", "plugins.nPages.other"))
    : tr("plugins.noPage");
}

/** One plugins row: row() with the name, the id in mono and what the plugin serves and needs
 *  on the sub-line, and the panel's switch. The version rides the row title. The state dot
 *  sits after the name, not in the lead column, because most rows have none (stateDot): a
 *  lead on one row in six would push that one name out of line with the rest. A failed
 *  start's reason replaces the sub-line as the row's one red line. Exported pure; every
 *  server string is a text node or an attribute value (SPEC §panel.toolchain). */
export function rowNode(p: ApiPluginRow): HTMLElement {
  const name = p.label || p.id;
  const state = stateDot(p);
  const reqs = requiresBadge(p);
  return row({
    name: state ? [name, " ", dot(state, stateLabel(p))] : name,
    sub: [h("code", null, p.id), " · ", pagesNode(p), reqs ? [" · ", reqs] : null],
    err: p.lastError || undefined,
    toggle: sw(p.enabled, tr("plugins.toggleName", { name }), { data: { toggle: true }, disabled: !!busy[p.id] }),
    data: { plugin: p.id },
    title: p.version ? "v" + p.version : undefined,
  });
}

function chipText(): string {
  const all = rows();
  const on = all.filter((p: ApiPluginRow): boolean => { return p.enabled; }).length;
  const failed = all.filter((p: ApiPluginRow): boolean => { return p.state === "failed"; }).length;
  return failed
    ? trn(all.length, "plugins.nPluginsBadFailed.one", "plugins.nPluginsBadFailed.other", { on, bad: failed })
    : trn(all.length, "plugins.nPlugins.one", "plugins.nPlugins.other", { on });
}

function revText(): string { return tr("plugins.revisionN", { n: inv().revision }); }

function render(): void {
  painted = signature();
  const all = rows();
  // No location title: the context bar already says "Settings / Plugins", and its chip is
  // the count the foot used to repeat (rule 25) - the foot keeps the revision alone.
  fill($("pane"), paneBody({ wide: true },
    paneHead({ desc: tr("plugins.descOneLine") }),
    section({ cap: tr("plugins.installed") },
      all.length
        ? card(all.map(rowNode))
        : emptyNode({ icon: "power", title: tr("plugins.plugins"), hint: tr("plugins.gatewayReportsEmptyInventory") })),
    pageFoot({ rev: revText() })));
  wire();
}

/** Bring a drawn row up to a freshly built one without replacing it: the text block (name,
 *  dot, sub-line or red line) is swapped only when it reads differently, and the switch is
 *  the SAME node with its state moved - so a notice never steals keyboard focus from the switch
 *  a hand just pressed, and a hover title under the pointer does not flicker every tick. */
function patchRow(node: Element, fresh: HTMLElement): void {
  const main = node.querySelector(".lrow-main");
  const next = fresh.querySelector(".lrow-main");
  if (main && next && main.outerHTML !== next.outerHTML) main.replaceWith(next);
  if (fresh.title) node.setAttribute("title", fresh.title); else node.removeAttribute("title");
  const was = node.querySelector<HTMLButtonElement>(".sw");
  const now = fresh.querySelector<HTMLButtonElement>(".sw");
  if (was && now) {
    was.disabled = now.disabled;
    was.setAttribute("aria-checked", now.getAttribute("aria-checked") || "false");
    was.setAttribute("aria-label", now.getAttribute("aria-label") || "");
  }
}

/** Notice-safe update: every row's words, dot and switch, and the revision.
 *  Structure - a plugin appearing or going - is a rebuild. The shell's inventory
 *  read is what calls this (SPEC §host.plugins); the page does not read again. */
function patch(): void {
  const pane = $("pane");
  const rev = pane.querySelector(".page-foot-rev");
  if (!rev || signature() !== painted) { render(); return; }
  rev.textContent = revText();
  Array.prototype.forEach.call(pane.querySelectorAll("[data-plugin]"), (node: Element): void => {
    const p = rows().find((cand: ApiPluginRow): boolean => { return cand.id === node.getAttribute("data-plugin"); });
    if (p) patchRow(node, rowNode(p));
  });

}

function wire(): void {
  const pane = $("pane");
  pane.onclick = (event: MouseEvent): void => {
    const button = targetEl(event)?.closest("[data-toggle]");
    if (!button) return;
    const prow = button.closest("[data-plugin]");
    if (prow) void toggle(prow.getAttribute("data-plugin"));
  };
}

/** Enable or disable one plugin, then redraw from the host's answer - never from our guess of
 *  what the click should have done. The revision goes with the request so a stale list is
 *  refused rather than applied. */
async function toggle(id: string | null): Promise<void> {
  const p = rows().find((cand: ApiPluginRow): boolean => { return cand.id === id; });
  if (!p || !id || busy[id]) return;
  const action = p.enabled ? "disable" : "enable";
  const pressed = document.activeElement;
  busy[id] = true;
  patch();
  const reply = await apiJson<{ plugin?: ApiPluginRow }>("/api/plugins/" + encodeURIComponent(id) + "/" + action, {
    method: "POST",
    body: JSON.stringify({ revision: inv().revision }),
  });
  delete busy[id];
  // Reload either way: a refused write means our copy is stale, and a successful one changed
  // the page list the tab strip is drawn from.
  try { await reloadPluginInventory(); }
  catch (error) { /* reloadPluginInventory already toasted; keep the old rows on screen */ }
  patch(); // in place: the pressed switch is the same node, so its focus can come back
  refocusIfIdle(pressed);
  $("countChip").textContent = chipText();
  // The enable stood and the START failed: a 200 whose row carries a lastError. The row already
  // shows it, but the click deserves an answer of its own - otherwise pressing Enable on a
  // plugin that cannot start looks like nothing happened.
  if (reply && reply.plugin && reply.plugin.lastError) toast(reply.plugin.lastError, true);
}

/** Paint from the inventory the shell just read. No request of our own. */
function followInventory(): void {
  patch();
  const chip = document.getElementById("countChip");
  if (chip) chip.textContent = chipText();
}

export async function mount(): Promise<void> {
  busy = {};
  stopInventory = onPluginInventory(followInventory);
  try { await reloadPluginInventory(); } catch (error) { /* the toast is enough; draw what we have */ }
  render();
}
export async function refresh(): Promise<void> { await mount(); }
export function countText(): string { return chipText(); }

/** SPEC §panel.assistant Page hooks: the plugins by id with their state; open marks one. */
export function agentContext(): Record<string, unknown> {
  return {
    plugins: rows().map((p) => ({
      name: p.id, label: p.label, kind: p.kind, version: p.version, enabled: p.enabled, state: p.state, pages: p.pages,
      ...(p.requiresMet === false ? { requires: p.requires || [] } : {}),
    })),
  };
}
export function agentActions(): PageAction[] {
  return [openAction("plugin", () => rows().map((p) => p.id), (id) => markRow("plugin", id))];
}
export function unmount() {
  if (stopInventory) stopInventory();
  stopInventory = null;
  busy = {};
  painted = "";
}
