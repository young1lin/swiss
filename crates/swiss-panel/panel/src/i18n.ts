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

/* The panel's second language (SPEC §panel.i18n). Every visible string is a symbolic key
   (`<module>.<semanticId>`) wrapped in tr()/trn(); English (the locales/en.ts barrel over
   locales/en/*.ts, one file per area) is the always-loaded floor and Chinese is one flat
   dictionary fetched on demand. Nothing here probes navigator.language — the
   preference is per-browser (localStorage), exactly like the theme, because it describes
   this screen. Explicit choices follow across open pages through PANEL.PREFS.

   Module-scope state only (no window.*): the installed language and the dictionary are two
   lets. Module top level NEVER calls tr() (SPEC §panel.i18n): imported modules evaluate before
   main.ts's await loadLocale() resolves, so a top-level tr() would freeze English onto a
   Chinese screen. */
import { relayPrefs } from "./bus/prefs.js";
import { currentView } from "./ui-state.js";
import type * as PageRegistry from "./page-registry.js";

/* Local element lookup instead of util's $: util will import locale/tr from here for its
   own copy (dotTitle, whenLabel), and a cycle - even a benign call-time one - is not worth
   having when the helper is one line. */
function byId<T extends HTMLElement = HTMLElement>(id: string): T { return document.getElementById(id) as T; }

export type Lang = "en" | "zh-CN";
export const LANG_KEY = "swiss_lang"; // absent = "en"; the preference, like THEME_KEY

import enTable from "./locales/en.js";

let lang: Lang = "en";
let dict: Record<string, string> | null = null;
/* The last setLang() choice, kept in memory: when localStorage is blocked the stored
 * preference cannot exist, so this is the preference the loader falls back to and the
 * flip targets read (SPEC §panel.i18n's "the choice still applies to this page load"). */
let wanted: Lang = "en";
/* English is the fallback chain's floor and every language renders it, so its table is a
 * static leaf import (no cycle: locales import nothing); each locale above it stays lazy. */
let enDict: Record<string, string> = enTable;

/* --- preference --------------------------------------------------------------------------------- */

/** The stored preference (L4): anything absent or unrecognized answers "en" — no browser
 *  probing, an unset browser gets English, full stop. A blocked localStorage falls back to
 *  the last in-memory choice rather than to English, so a flip still takes effect for the
 *  page load even when nothing can be persisted. */
export function langPref(): Lang {
  try { return localStorage.getItem(LANG_KEY) === "zh-CN" ? "zh-CN" : "en"; }
  catch (e) { return wanted; }
}

/** The BCP-47 tag for Intl and toLocale* (L8): "en" | "zh-CN" for whatever is installed.
 *  Callers pass this where a bare toLocaleString() would otherwise follow the browser's
 *  language instead of the panel's choice. */
export function locale(): string { return lang; }

/* <html lang> follows the installed language everywhere it changes: browsers pick CJK
   glyph variants by it, so it is correctness, not decoration. Guarded for the node-env
   suite, which has no document. */
function syncHtmlLang(l: Lang): void {
  if (typeof document !== "undefined") document.documentElement.lang = l;
}

/** Store the choice ("en" removes the key — English is the unset default) and keep
 *  <html lang> in step. */
export function setLang(l: Lang): void {
  wanted = l;
  try {
    if (l === "en") localStorage.removeItem(LANG_KEY);
    else localStorage.setItem(LANG_KEY, l);
  } catch (e) { /* the choice still applies to this page load */ }
  syncHtmlLang(l);
}

/** The flip target of the 文/A button: en → zh-CN → en. Based on the CHOICE, not the
 *  installed state: while a first zh dictionary download is still in flight the choice is
 *  already zh-CN, so a second click correctly targets English — two rapid clicks land on
 *  English, they do not get swallowed as one flip. */
export function nextLang(): Lang { return langPref() === "en" ? "zh-CN" : "en"; }

/* --- lookup ------------------------------------------------------------------------------------- */

/** Substitute {name} placeholders; a var the caller did not provide stays literally in the
 *  text (never swallowed, never thrown) so a missing slot is visible in the string itself. */
function apply(s: string, vars?: Record<string, string | number>): string {
  if (!vars) return s;
  return s.replace(/\{([a-zA-Z][a-zA-Z0-9_]*)\}/g, (whole: string, name: string): string => {
    return Object.prototype.hasOwnProperty.call(vars, name) ? String(vars[name]) : whole;
  });
}

/** The one lookup (L1): a missing dictionary entry falls back to the English table, and
 *  a key carried by neither table renders as the key itself — visible in the string, never
 *  undefined, never swallowed. The completeness gate keeps the last state unreachable for
 *  literal keys; dynamically derived keys must stay within table bounds by construction. */
export function tr(key: string, vars?: Record<string, string | number>): string {
  const hit = dict !== null && Object.prototype.hasOwnProperty.call(dict, key) ? dict[key]
    : Object.prototype.hasOwnProperty.call(enDict, key) ? enDict[key]
    : key;
  return apply(hit, vars);
}

/** Plural-aware lookup (L2): Intl.PluralRules of the INSTALLED locale picks one/other, {n}
 *  is injected, and caller vars may override it. Chinese only ever selects "other", so the
 *  dictionary carries a single {n}-carrying entry per plural (L3). */
export function trn(n: number, one: string, other: string, vars?: Record<string, string | number>): string {
  const form = new Intl.PluralRules(locale()).select(n);
  return tr(form === "one" ? one : other, Object.assign({ n }, vars));
}

/** Identity (L7): marks an English string stored in a module-level table for a later tr()
 *  at paint time, so the completeness scanner sees the key while the table itself never
 *  freezes a translation at module-eval time. */
export function tk(key: string): string { return key; }

/** Labels for the assistant's tools (SPEC §host.tools). The declaration's English
 *  label is the fallback; the panel says the key in the reader's language. A name
 *  this build does not declare passes through. */
const TOOL_LABELS: Record<string, string> = {
  swiss_status: tk("assistant.tool.swiss_status"),
  swiss_module_enable: tk("assistant.tool.swiss_module_enable"),
  swiss_module_disable: tk("assistant.tool.swiss_module_disable"),
  swiss_secret_list: tk("assistant.tool.swiss_secret_list"),
  swiss_secret_delete: tk("assistant.tool.swiss_secret_delete"),
  swiss_logs: tk("assistant.tool.swiss_logs"),
  swiss_runs: tk("assistant.tool.swiss_runs"),
  swiss_run_output: tk("assistant.tool.swiss_run_output"),
  swiss_run_cancel: tk("assistant.tool.swiss_run_cancel"),
  swiss_skills: tk("assistant.tool.swiss_skills"),
  swiss_update_check: tk("assistant.tool.swiss_update_check"),
  swiss_config_schema: tk("assistant.tool.swiss_config_schema"),
  swiss_config_show: tk("assistant.tool.swiss_config_show"),
  swiss_config_plan: tk("assistant.tool.swiss_config_plan"),
  swiss_config_apply: tk("assistant.tool.swiss_config_apply"),
  swiss_config_remove: tk("assistant.tool.swiss_config_remove"),
  swiss_secret_request: tk("assistant.tool.swiss_secret_request"),
  swiss_skill_install: tk("assistant.tool.swiss_skill_install"),
  swiss_port_set: tk("assistant.tool.swiss_port_set"),
  swiss_skills_refresh: tk("assistant.tool.swiss_skills_refresh"),
  swiss_autostart_set: tk("assistant.tool.swiss_autostart_set"),
  swiss_path_set: tk("assistant.tool.swiss_path_set"),
  swiss_groups_set: tk("assistant.tool.swiss_groups_set"),
  swiss_group_rename: tk("assistant.tool.swiss_group_rename"),
  swiss_group_move: tk("assistant.tool.swiss_group_move"),
  mcp_list: tk("assistant.tool.mcp_list"),
  mcp_details: tk("assistant.tool.mcp_details"),
  mcp_tools: tk("assistant.tool.mcp_tools"),
  mcp_calls: tk("assistant.tool.mcp_calls"),
  mcp_revisions: tk("assistant.tool.mcp_revisions"),
  mcp_start: tk("assistant.tool.mcp_start"),
  mcp_stop: tk("assistant.tool.mcp_stop"),
  mcp_restart: tk("assistant.tool.mcp_restart"),
  mcp_call: tk("assistant.tool.mcp_call"),
  mcp_restore: tk("assistant.tool.mcp_restore"),
  mcp_rename: tk("assistant.tool.mcp_rename"),
  mcp_tool_toggle: tk("assistant.tool.mcp_tool_toggle"),
  mcp_resources_toggle: tk("assistant.tool.mcp_resources_toggle"),
  mcp_traffic_clear: tk("assistant.tool.mcp_traffic_clear"),
  tunnels_list: tk("assistant.tool.tunnels_list"),
  tunnels_test: tk("assistant.tool.tunnels_test"),
  tunnels_start: tk("assistant.tool.tunnels_start"),
  tunnels_stop: tk("assistant.tool.tunnels_stop"),
  tunnels_port: tk("assistant.tool.tunnels_port"),
  tunnels_port_free: tk("assistant.tool.tunnels_port_free"),
  tunnels_trust: tk("assistant.tool.tunnels_trust"),
  jobs_list: tk("assistant.tool.jobs_list"),
  jobs_runs: tk("assistant.tool.jobs_runs"),
  jobs_run: tk("assistant.tool.jobs_run"),
  jobs_save: tk("assistant.tool.jobs_save"),
  data_connections: tk("assistant.tool.data_connections"),
  data_ask: tk("assistant.tool.data_ask"),
  process_list: tk("assistant.tool.process_list"),
  process_children: tk("assistant.tool.process_children"),
  process_log: tk("assistant.tool.process_log"),
  process_start: tk("assistant.tool.process_start"),
  process_stop: tk("assistant.tool.process_stop"),
  process_restart: tk("assistant.tool.process_restart"),
  process_child_stop: tk("assistant.tool.process_child_stop"),
  lane_list: tk("assistant.tool.lane_list"),
  lane_release: tk("assistant.tool.lane_release"),
  progress_list: tk("assistant.tool.progress_list"),
  progress_task: tk("assistant.tool.progress_task"),
  terminal_sessions: tk("assistant.tool.terminal_sessions"),
  llm_status: tk("assistant.tool.llm_status"),
  llm_runs: tk("assistant.tool.llm_runs"),
  remote_targets: tk("assistant.tool.remote_targets"),
  remote_runs: tk("assistant.tool.remote_runs"),
  remote_run_output: tk("assistant.tool.remote_run_output"),
  remote_cat: tk("assistant.tool.remote_cat"),
  remote_exec: tk("assistant.tool.remote_exec"),
  remote_write: tk("assistant.tool.remote_write"),
  remote_sync: tk("assistant.tool.remote_sync"),
  remote_pull: tk("assistant.tool.remote_pull"),
  memory_search: tk("assistant.tool.memory_search"),
  memory_ask: tk("assistant.tool.memory_ask"),
  memory_sync_status: tk("assistant.tool.memory_sync_status"),
  page_context: tk("assistant.tool.page_context"),
  page_navigate: tk("assistant.tool.page_navigate"),
  page_act: tk("assistant.tool.page_act"),
};

/** The panel label for one declared tool. An unknown name is returned as itself. */
export function toolLabel(name: string): string {
  return Object.prototype.hasOwnProperty.call(TOOL_LABELS, name) ? tr(TOOL_LABELS[name]) : name;
}

/** The wire vocabulary (L9's one carve-out): the gateway serves nav group/page labels as
 *  English TEXT on /api/plugins, not as keys, so the panel maps served text -> wire.* key
 *  here. An unknown label (a plugin added after this build) passes through and renders as
 *  served. The wire test in i18n-complete.test.ts pins this list against the tables. */
const WIRE_LABELS: Record<string, string> = {
  "MCP": "wire.mcp", "Tunnels": "wire.tunnels", "Data": "wire.data", "Jobs": "wire.jobs",
  "Process": "wire.process", "Terminal": "wire.terminal", "Remote": "wire.remote",
  "Settings": "wire.settings", "Servers": "wire.servers", "Traffic": "wire.traffic",
  "Token": "wire.token", "SSH Connections": "wire.sshConnections",
  "Port Forwards": "wire.portForwards", "Targets": "wire.targets", "Runs": "wire.runs",
  "Plugins": "wire.plugins", "Secrets": "wire.secrets", "System": "wire.system",
  "Memory": "wire.memory", "LLM": "wire.llm", "Providers": "wire.providers",
  "Embedding": "wire.embedding", "Agents": "wire.agents", "History": "wire.history",
  "Lane": "wire.lane", "Progress": "wire.progress",
};

/** Map a gateway-served label to its key; unknown text passes through unchanged. */
export function wireLabel(served: string): string {
  return Object.prototype.hasOwnProperty.call(WIRE_LABELS, served) ? WIRE_LABELS[served] : served;
}

/** Gateway refusals by their wire code (SPEC §panel.i18n): a route that refuses answers
 *  `{error, code, params?}`, the English sentence for the CLI and the logs and a stable code
 *  this table turns into the reader's language. A code added on the server lands here, in
 *  both locales, in the same change. */
const SERVED_CODES: Record<string, string> = {
  "llm.tools.runtime": tk("served.llmToolsRuntime"),
  "llm.tools.tool": tk("served.llmToolsTool"),
  "llm.tools.directory": tk("served.llmToolsDirectory"),
  "llm.context.conversation": tk("served.llmContextConversation"),
  "console.exists": tk("served.consoleExists"),
  "console.removed": tk("served.consoleRemoved"),
  "console.changed": tk("served.consoleChanged"),
  "console.changedDelete": tk("served.consoleChangedDelete"),
  "console.tooLarge": tk("served.consoleTooLarge"),
  "console.connection": tk("served.consoleConnection"),
  "bus.unavailable": tk("served.busUnavailable"),
  "bus.unknown": tk("served.busUnknown"),
  "bus.badBody": tk("served.busBadBody"),
  "bus.notRelayable": tk("served.busNotRelayable"),
  "bus.limit": tk("served.busLimit"),
  "bus.offline": tk("served.busOffline"),
  "bus.timeout": tk("served.busTimeout"),
  "bus.tooLarge": tk("served.busTooLarge"),
  "update.unreachable": tk("served.updateUnreachable"),
  "skills.unknownDir": tk("served.skillsUnknownDir"),
  "skills.seatInvalid": tk("served.skillsSeatInvalid"),
  "skills.seatDefault": tk("served.skillsSeatDefault"),
  "skills.unknownSkill": tk("served.skillsUnknownSkill"),
  "update.devBuild": tk("served.updateDevBuild"),
  "update.bundle": tk("served.updateBundle"),
  "update.readOnly": tk("served.updateReadOnly"),
  "update.otherExe": tk("served.updateOtherExe"),
  "update.running": tk("served.updateRunning"),
  "update.cannotDetach": tk("served.updateCannotDetach"),
  "lane.unknown": tk("served.laneUnknown"),
  "progress.unknown": tk("served.progressUnknown"),
  "progress.moved": tk("served.progressMoved"),
  "progress.invalid": tk("served.progressInvalid"),
  "progress.linkChanged": tk("served.progressLinkChanged"),
  "progress.linkUnavailable": tk("served.progressLinkUnavailable"),
  "progress.linkNotLocal": tk("served.progressLinkNotLocal"),
  "progress.off": tk("served.progressOff"),
  "assistant.freeze": tk("served.assistantFreeze"),
  "prompt.secret": tk("served.promptSecret"),
  refused: tk("served.refused"),
  "args.invalid": tk("served.argsInvalid"),
  failed: tk("served.failed"),
  busy: tk("served.assistantBusy"),
  "port.invalid": tk("served.portInvalid"),
  "port.spawn": tk("served.portSpawn"),
  "port.unmounted": tk("served.portUnmounted"),
  "port.range": tk("served.portRange"),
  "port.same": tk("served.portSame"),
  "port.busy": tk("served.portBusy"),
  "port.moving": tk("served.portMoving"),
  "port.cannotDetach": tk("served.portCannotDetach"),
};

/** A refusal's words: its code's own copy, filled from `params`; a code this build does not
 *  know yet, or a body with none (an engine error), shows the server's `error` as sent, and
 *  a body without even that, `fallback`. */
export function servedError(body: unknown, fallback: string): string {
  const b = body && typeof body === "object" ? body as { error?: unknown; code?: unknown; params?: unknown } : {};
  const key = typeof b.code === "string" && Object.prototype.hasOwnProperty.call(SERVED_CODES, b.code) ? SERVED_CODES[b.code] : null;
  if (key) {
    const vars: Record<string, string | number> = {};
    if (b.params && typeof b.params === "object") {
      for (const [k, v] of Object.entries(b.params)) if (typeof v === "string" || typeof v === "number") vars[k] = v;
    }
    return tr(key, vars);
  }
  return typeof b.error === "string" && b.error ? b.error : fallback;
}

/** A bus fault uses the same code table as an HTTP refusal (SPEC §bus.wire, SPEC §panel.i18n). */
export function servedFault(fault: { code?: string; message?: string; params?: { [key: string]: string } } | null | undefined): string {
  if (!fault) return "";
  return servedError({ error: fault.message, code: fault.code, params: fault.params }, fault.message || "");
}

const QUERY_ONLY_HEAD = "this connection is query-only (";
const QUERY_ONLY_TAIL = "): a write would change this module's own database";
const READ_HEAD = "only a read runs here (SELECT, WITH, TABLE, VALUES, SHOW, DESCRIBE, EXPLAIN), not ";
const READ_OUTFILE = "only a read runs here: INTO OUTFILE and INTO DUMPFILE write a server file";
const ANALYZE_WRITES = "ANALYZE writes sqlite_stat1";
const NOT_THERE_HEAD = "this module database is not there yet (";
const NO_SESSIONS = "this connection is query-only and has no sessions to cancel";
const IMPORT_WRITES = "sqlite is query-only — an import would write the built-in memory store";

/** The module-database refusals the gateway writes in English (SPEC §data.sqlite). A known
 *  sentence is the panel's own copy; an engine error, or any other sentence, passes through. */
export function moduleDbMessage(served: string): string {
  if (served === NO_SESSIONS) return tr("dataSqlite.noSessions");
  if (served === IMPORT_WRITES) return tr("dataSqlite.importWrites");
  if (served.startsWith(NOT_THERE_HEAD) && served.endsWith(")")) {
    return tr("dataSqlite.notThere", { label: served.slice(NOT_THERE_HEAD.length, -1) });
  }
  if (served.startsWith(QUERY_ONLY_HEAD)) {
    const tailAt = served.indexOf(QUERY_ONLY_TAIL);
    if (tailAt > QUERY_ONLY_HEAD.length) {
      const label = served.slice(QUERY_ONLY_HEAD.length, tailAt);
      const rest = served.slice(tailAt + QUERY_ONLY_TAIL.length);
      if (rest === "") return tr("dataSqlite.queryOnly", { label });
      if (rest.startsWith(" (") && rest.endsWith(")")) {
        const raw = rest.slice(2, -1);
        return tr("dataSqlite.queryOnlyReason", { label, reason: readReason(raw) ?? raw });
      }
    }
  }
  return readReason(served) ?? served;
}

function readReason(reason: string): string | null {
  if (reason === READ_OUTFILE) return tr("dataSqlite.readOutfile");
  if (reason === ANALYZE_WRITES) return tr("dataSqlite.analyzeWrites");
  if (!reason.startsWith(READ_HEAD)) return null;
  const statement = reason.slice(READ_HEAD.length);
  if (!statement) return null;
  return tr("dataSqlite.readOnly", {
    statement: statement === "an empty statement" ? tr("dataSqlite.emptyStatement") : statement,
  });
}

/* --- install / load ----------------------------------------------------------------------------- */

/** Swap the active language in memory. Tests and loadLocale are the callers; setLang is the
 *  preference write, install is the state write — null is English (no dictionary). */
export function install(l: Lang, table: Record<string, string> | null): void {
  lang = l;
  dict = table;
  syncHtmlLang(l);
}

/** Test seam: hand the chain a substitute English table (the shipped one loads with the
 *  module; only the vitest suite ever calls this). */
export function installEnglish(table: Record<string, string>): void { enDict = table; }

/** Resolve the preference into memory at boot (and again after a flip): the Chinese
 *  dictionary is fetched only when the preference is Chinese — an English browser downloads
 *  none of it (SPEC §panel.i18n, the "ruthlessly small" row). */
export async function loadLocale(): Promise<void> {
  if (langPref() === "zh-CN") {
    try {
      const table: { default: Record<string, string> } = await import("./locales/zh.js");
      /* A flip back to English may have landed while this download was in flight (the
       * module var, not storage, is the tiebreaker when storage is blocked): installing a
       * dictionary the user has already clicked away from would be a lost update. */
      if (langPref() === "zh-CN") install("zh-CN", table.default);
    } catch (e) {
      /* The dictionary failed to arrive (a stale-embed build serving an old asset tree is
       * the realistic way): fall back to the English floor instead of rejecting — boot's
       * top-level await would otherwise take the whole panel down with it. */
      console.warn("zh dictionary unavailable, staying on English", e);
      install("en", null);
    }
  } else {
    install("en", null);
  }
}

/* --- the 文/A button and the static chrome ------------------------------------------------------- */

/* main.ts hands paintThemeBtn over at wiring time: the theme button's title is dynamic
   chrome (it names the theme clicking switches TO), so the repaint must re-run it after a
   language flip. i18n cannot import main.ts — the entry module — so the callback is the one
   edge, and it is the same single source for those two strings. */
let repaintThemeBtn: (() => void) | null = null;
let repaintBusLine: (() => void) | null = null;

/** The reconnecting line is chrome too (SPEC §bus.link). main.ts owns the node. */
export function setBusLinePainter(fn: () => void): void { repaintBusLine = fn; }

let repaintAssistant: (() => void) | null = null;

/** The assistant's dock is chrome over every page (SPEC §panel.assistant): assistant/dock.ts
 *  owns it and hands its repaint over when it mounts. */
export function setAssistantPainter(fn: () => void): void { repaintAssistant = fn; }

/** Repaint the static chrome index.html carries in English (SPEC §panel.i18n): in English this
 *  writes the same strings back (a no-op); in Chinese it swaps them. The 文/A button's own
 *  title is NOT here — see paintLangBtn. */
export function paintChrome(): void {
  const filter = byId<HTMLInputElement>("filter");
  filter.placeholder = tr("i18n.search");
  filter.setAttribute("aria-label", tr("i18n.filterMcps"));
  const add = byId("addBtn");
  add.title = tr("i18n.newGroup");
  add.setAttribute("aria-label", tr("i18n.newGroup"));
  byId("themeBtn").setAttribute("aria-label", tr("i18n.appearance"));
  const expand = byId("expandBtn");
  expand.title = tr("i18n.focusModeHideApp");
  expand.setAttribute("aria-label", tr("i18n.focusMode"));
  byId("langBtn").setAttribute("aria-label", tr("i18n.language"));
  byId("sideCap").textContent = tr("i18n.mcps");
  // The loading placeholder too: the first /api/memory answer overwrites it in both
  // languages (polling.ts owns the real reading).
  byId("memChip").textContent = tr("i18n.mem");
  byId("memChip").title = tr("i18n.swissResidentSet");
  const rail = document.querySelector("aside.rail");
  if (rail) rail.setAttribute("aria-label", tr("i18n.plugins"));
  byId("railNav").setAttribute("aria-label", tr("i18n.plugins"));
  byId("list").setAttribute("aria-label", tr("i18n.hostedMcps"));
  // Not index.html's, but chrome all the same: the shell builds it once at boot (pane-scroll.ts).
  const top = document.getElementById("toTop");
  if (top) {
    top.title = tr("ui.toTop");
    top.setAttribute("aria-label", tr("ui.toTop"));
  }
  if (repaintThemeBtn) repaintThemeBtn();
  if (repaintBusLine) repaintBusLine();
  if (repaintAssistant) repaintAssistant();
}

/** The button's title is the one string in the panel written in the TARGET language
 *  (SPEC §panel.i18n): on an English screen only "切换到中文" tells a Chinese reader where to
 *  click, and vice versa — a reader fluent in the current language needs no label at all.
 *  This pair deliberately stays out of the dictionary (the scanner never sees it). */
function paintLangBtn(): void {
  byId("langBtn").title = lang === "en" ? "切换到中文" : "Switch to English";
}

/** One click on 文/A (L6): a canLeave veto aborts BEFORE the preference is written — an
 *  unsaved form must not cost the user their language. Then setLang → loadLocale (the
 *  dictionary download happens on the flip into Chinese) → repaint the chrome → remount the
 *  current page. No reload: it would drop form state and cut the terminal stream for a
 *  cosmetic change. page-registry loads at click time because its graph imports this module
 *  back once its labels go through tr() — a static edge would close that cycle. */
export function toggleLang(): Promise<void> { return changeLang(null, true); }

/** Apply a received choice through the same guarded repaint, without echo (SPEC §panel.i18n).
 *  The language already on screen and stored changes nothing, so it neither repaints nor
 *  remounts: a remount would drop the page's scroll and form state for no visible change. A
 *  flip still in flight has stored its target, so a choice that undoes it goes through. */
export function applyLang(choice: Lang): Promise<void> {
  if (choice === lang && langPref() === choice) return Promise.resolve();
  return changeLang(choice, false);
}

// Only the latest asynchronous choice may announce itself (SPEC §panel.i18n).
let langChange = 0;
async function changeLang(choice: Lang | null, relay: boolean): Promise<void> {
  const reg: typeof PageRegistry = await import("./page-registry.js");
  if (reg.pageHasPendingChanges()) {
    // The remount at the end of this function would drop those changes, so the flip refuses.
    // It used to refuse in silence, which reads as a broken button: found live during a
    // second-language pass (SPEC §data.tabs), where one buffered cell edit on any Data tab made 文/A
    // answer every click with nothing. util is imported here rather than at the top for the
    // same reason page-registry is: a static edge would close a cycle back into this module.
    const { toast } = await import("./util.js");
    toast(tr("i18n.pendingBlocksSwitch"), true);
    return;
  }
  const generation = ++langChange;
  const target = choice ?? nextLang();
  setLang(target);
  await loadLocale();
  if (generation !== langChange) return;
  /* The zh download failed (loadLocale stayed on English): revert the preference so it
   * stops disagreeing with the screen every boot — the flip becomes a visible no-op that
   * the next click can retry once the asset tree is consistent again. */
  if (langPref() === "zh-CN" && lang === "en") setLang("en");
  paintChrome();
  await reg.navigatePage(currentView(), true);
  paintLangBtn();
  if (relay && generation === langChange && langPref() === target && lang === target) relayPrefs({ lang: target });
}

/** Wire the button (called once from main.ts, which also hands over paintThemeBtn so the
 *  chrome repaint can refresh the theme title through its own tr() calls). */
export function initLangButton(onThemeRepaint?: () => void): void {
  repaintThemeBtn = onThemeRepaint ?? null;
  const b = byId("langBtn");
  b.onclick = (e) => { e.stopPropagation(); void toggleLang(); };
  paintLangBtn();
}
