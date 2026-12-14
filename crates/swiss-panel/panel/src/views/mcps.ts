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

import { isMcpKind } from "../util.js";
import { loadList, mcpChipText } from "../polling.js";
import { loadCalls, loadMeta, loadPage, openDetail, pageState, showTab, stopCallWatch } from "../detail.js";
import { renderPane } from "../pane.js";
import { histClose } from "../run-history.js";
import { mcpDetail, mcpRows } from "../mcp-state.js";
import type { PageAction } from "../types/dom.js";
import { nameInput, notListed, showAction } from "../assistant/page-actions.js";
import { followMcpServers } from "../mcp-live.js";

let stopServers: (() => void) | null = null;

export async function mount() {
  if (stopServers) stopServers();
  stopServers = followMcpServers(() => loadList());
  await loadList();
  renderPane();
}
/** A manual refresh still re-reads the open logs page. The tick does not. */
async function reloadShown(): Promise<void> {
  await loadList();
  const d = mcpDetail();
  // SPEC §mcp.calls: only page 0 is live — an offset page is a reading position a refresh must not
  // drift, and a switch in flight owns the tab until it commits.
  if (d && d.tab === "logs" && d.callsPage === 0 && d.callsPendingPage == null) await loadCalls(d.name, true);
}
export async function refresh() {
  await reloadShown();
  const d = mcpDetail();
  if (!d) return;
  await loadMeta(d.name);
  if (isMcpKind(d.tab)) { d[d.tab] = pageState(); await loadPage(d.name, d.tab); }
}
export function countText() { return mcpChipText(); }

const DETAIL_TABS = ["tools", "resources", "prompts", "run", "config", "logs"];

/** SPEC §panel.assistant Page hooks: the servers with their state, and the detail in front. A
 *  server's failure reason stays off: it is the far side's words. */
export function agentContext(): Record<string, unknown> {
  const d = mcpDetail();
  return {
    servers: mcpRows().map((r) => ({
      name: r.name, type: r.type, lifecycle: r.lifecycle, state: r.state, group: r.group ?? null,
      ...(r.oauth ? { oauth: r.oauth } : {}),
    })),
    open: d ? { name: d.name, tab: d.tab } : null,
  };
}
export function agentActions(): PageAction[] {
  const tab = { type: "string", enum: DETAIL_TABS, description: "the detail's tab; Run shows the form and runs nothing" };
  return [showAction("open", "Show one MCP server's detail on this page, on a tab if named.", nameInput("MCP server", { tab }), (input) => {
    const name = typeof input.name === "string" ? input.name : "";
    if (!mcpRows().some((r) => r.name === name)) throw notListed("MCP server", name);
    openDetail(name);
    if (typeof input.tab === "string" && mcpDetail()?.tab !== input.tab) showTab(input.tab);
    return { tab: mcpDetail()?.tab ?? null };
  })];
}
export function unmount() {
  if (stopServers) stopServers();
  stopServers = null;
  stopCallWatch();
  histClose();
}
