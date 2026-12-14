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
   Rendering contract, and the reason this panel is not one big innerHTML template any more:
   the old panel rebuilt the whole table from a string every 6 seconds, which flickered, dropped text
   selection and scroll position, and — a real bug — wiped whatever you had typed into the edit form.

   So: a notice's re-read may ONLY patch the sidebar rows and the detail header (dot, subtitle,
   primary action). The tab body is rebuilt only in response to an explicit load or user action,
   never by that re-read, and never while it holds focus.

   This is the entry module: boot, appearance, and the toolbar/keyboard wiring. Every view lives
   in its own module next to this one; /admin/js/* is served with no-store, so a rebuilt emit
   reaches the browser on the next reload (SPEC §panel.toolchain).
   ================================================================================================ */
import { $, CODE_KEY, THEME_KEY, api, isTyping, toast } from "./util.js";
import { loadCollapsed } from "./groups.js";
import { initSelects } from "./ui/select.js";
import { clockPage, initPages, pageHasPendingChanges, pageUsesSidebar, watchPluginInventory } from "./page-registry.js";
import { openDetail } from "./detail.js";
import { patchSidebar } from "./menu.js";
import { loadMemory, refreshNow, watchMemoryChip } from "./polling.js";
import { exitImmersive, immersiveOn, initImmersive } from "./immersive.js";
import { histClose } from "./run-history.js";
import { navRows, nudgeSelected } from "./sidebar.js";
import { loadTokens, watchTokens } from "./views/tokens.js";
import { setFoldMap, setKnownPanelVersion, setListFilter } from "./ui-state.js";
import { setTunFolds } from "./tunnel-state.js";
import { setJobFolds } from "./job-state.js";
import { mcpDetail, selectedMcp, setGatewayInfo } from "./mcp-state.js";
import { initPrefs, relayPrefs } from "./bus/prefs.js";
import { busOnResync, installBus } from "./bus/bus.js";
import { mountBusLine, repaintBusLine } from "./bus/line.js";
import { applyLang, initLangButton, loadLocale, paintChrome, setBusLinePainter, tk, tr } from "./i18n.js";
import { closeMenu, menuOpen, popupMenu } from "./ui/menu.js";
import type { MenuItem } from "./ui/menu.js";
import { CODE_SCHEMES, codeSchemeFor } from "./ui/code-scheme.js";
import { UI_SCALES, scalePref, setScale } from "./ui/ui-scale.js";
import { closeSheet, initSheet, sheetOpen } from "./ui/sheet.js";
import { grip } from "./ui/grip.js";
import { initDesktop } from "./desktop.js";
import { mountAssistant } from "./assistant/dock.js";
import { adoptCarry } from "./port-follow.js";

/* The dictionary resolves before anything paints (SPEC §panel.i18n): this top-level await is
   the whole reason a Chinese screen never flashes English chrome — every statement below
   (theme wiring, fold maps, showApp) runs with the dictionary already installed. The views'
   modules have evaluated by import time already, which is exactly why they may only CALL
   tr() at paint time, never at module top level (L7). */
// A gateway that just moved here holds the moved page's storage: taken once, then a reload
// (SPEC §host.port). Asked beside the dictionary, so a boot with nothing carried waits for neither.
void adoptCarry();
await loadLocale();
paintChrome();
initDesktop();


/** A new panel build has landed (SPEC §bus.link). Reload in place — the same tab, never a
 *  new one — but only when the reload cannot destroy work: no buffered data-view edits, no
 *  open sheet, nothing being typed. Otherwise say so once; a later WELCOME or BUILD tries again. */
/* One-shot guard for the version toast, module-scoped (SPEC §panel.lint): it once rode on the
   function object itself (maybeReloadPanel._warned), typed by a Function augmentation. */
let warnedNewPanel = false;
function maybeReloadPanel(newVersion: string): void {
  const typing = isTyping();
  const busy = sheetOpen() || menuOpen();
  const edits = pageHasPendingChanges();
  if (typing || busy || edits) {
    if (!warnedNewPanel) {
      warnedNewPanel = true;
      toast(tr("main.newPanelVersionReady"));
    }
    return;
  }
  setKnownPanelVersion(newVersion); // remember before reload so a fast retry does not loop
  location.reload();
}

/* --- boot -------------------------------------------------------------------------------------- */
/** The server serves this shell only to a signed-in browser (SPEC §host.session: a one-time link from
 *  `swiss open` sets the session cookie), so reaching it means the sign-in is done — just start. */
function showApp(): void {
  void initPages();
  void loadInfo();
}

/** Host facts the panel needs once: the token's env var name, and the named-token list (no
 *  secrets) for the management view. Read at boot and after every WELCOME (SPEC §bus.link).
 *  The token list itself moves on HOST.TOKENS (SPEC §host.tokens). */
async function loadInfo(): Promise<void> {
  try {
    const r = await api("/api/info");
    if (r.ok) setGatewayInfo(await r.json());
    await loadTokens();
  } catch (e) { /* the token list just stays empty */ }
}
/* --- appearance ------------------------------------------------------------------------------- */
/* Three choices, not a two-state switch: "auto" has to stay reachable, because on a machine that
   turns dark at sunset the right answer changes twice a day and a toggle can only ever be wrong
   half of it. Preferences live in localStorage and explicit choices follow across open pages
   through PANEL.PREFS; boot and OS changes never relay (SPEC §panel.i18n). */
function themePref(): "light" | "dark" | "auto" {
  try { const v = localStorage.getItem(THEME_KEY); return v === "light" || v === "dark" ? v : "auto"; }
  catch (e) { return "auto"; }
}
function prefersDark(): boolean {
  return !!(window.matchMedia as unknown && matchMedia("(prefers-color-scheme: dark)").matches);
}
function applyTheme(): void {
  const p = themePref();
  const theme = p === "dark" || (p === "auto" && prefersDark()) ? "dark" : "light";
  document.documentElement.setAttribute("data-theme", theme);
  // The code scheme follows: "auto" and "github" resolve against the theme (SPEC §panel.code).
  document.documentElement.setAttribute("data-code", codeSchemeFor(codePref(), theme));
}
function setTheme(p: string): void {
  try { if (p === "auto") localStorage.removeItem(THEME_KEY); else localStorage.setItem(THEME_KEY, p); }
  catch (e) { /* the choice still applies to this page load */ }
  applyTheme();
}
/* One click, one flip: the button shows what clicking switches TO — a moon on the light theme
   (click → dark), a sun on the dark one (click → light). "Auto" stays the untouched default (no
   stored preference): the first explicit click pins the choice for this browser. */
function paintThemeBtn(): void {
  const dark = document.documentElement.getAttribute("data-theme") === "dark";
  const b = $("themeBtn");
  // The sprite swap (SPEC §panel.design): switch the referenced symbol, not the button's HTML.
  const use = b.querySelector("use");
  if (use) use.setAttribute("href", dark ? "#i-sun" : "#i-moon");
  b.title = dark ? tr("main.switchLight") : tr("main.switchDark");
}
/* The code colour scheme (SPEC §panel.code): a second, independent choice beside the theme -
   every code block, the SQL console, a DDL and a document card are painted in it. A menu rather
   than a flip, because there are five; the pick applies at once, so the open page is the preview. */
function codePref(): string {
  try { const v = localStorage.getItem(CODE_KEY); return v && CODE_SCHEMES.includes(v) ? v : "auto"; }
  catch (e) { return "auto"; }
}
function setCodeScheme(id: string): void {
  try { if (id === "auto") localStorage.removeItem(CODE_KEY); else localStorage.setItem(CODE_KEY, id); }
  catch (e) { /* the choice still applies to this page load */ }
  applyTheme();
}
const CODE_LABELS: Record<string, string> = {
  auto: tk("main.codeAuto"), "intellij-light": tk("main.codeIntellijLight"), darcula: tk("main.codeDarcula"),
  "intellij-dark": tk("main.codeIntellijDark"), github: tk("main.codeGithub"),
};
function paintCodeBtn(): void {
  $("codeBtn").title = tr("main.codeColors");
  $("codeBtn").setAttribute("aria-label", tr("main.codeColors"));
}
$("codeBtn").onclick = (e) => {
  e.stopPropagation();
  const cur = codePref();
  const items: MenuItem[] = [{ label: tr("main.codeColors"), heading: true, fn: (): void => { /* a heading */ } }];
  CODE_SCHEMES.forEach((id: string): void => {
    items.push({
      label: tr(CODE_LABELS[id]), pick: true, on: id === cur,
      fn: (): void => {
        setCodeScheme(id);
        relayPrefs({ codeScheme: id });
      },
    });
  });
  popupMenu($("codeBtn").getBoundingClientRect(), items);
};
paintCodeBtn();
/* The interface size (SPEC §panel.scale): the panel's own zoom beside the theme and the code
   scheme, so a small 1080p screen reads without zooming the browser. A menu of steps; the pick
   applies at once, so the open page is the preview. */
function paintScaleBtn(): void {
  $("scaleBtn").title = tr("main.uiScale");
  $("scaleBtn").setAttribute("aria-label", tr("main.uiScale"));
}
$("scaleBtn").onclick = (e) => {
  e.stopPropagation();
  const cur = scalePref();
  const items: MenuItem[] = [{ label: tr("main.uiScale"), heading: true, fn: (): void => { /* a heading */ } }];
  UI_SCALES.forEach((step: string): void => {
    items.push({
      label: tr(step === "100" ? "main.uiScaleDefault" : "main.uiScalePct", { n: step }), pick: true, on: step === cur,
      fn: (): void => {
        setScale(step);
        relayPrefs({ uiScale: step });
      },
    });
  });
  popupMenu($("scaleBtn").getBoundingClientRect(), items);
};
paintScaleBtn();
$("themeBtn").onclick = (e) => {
  e.stopPropagation();
  const dark = document.documentElement.getAttribute("data-theme") === "dark";
  const theme = dark ? "light" : "dark";
  setTheme(theme);
  paintThemeBtn();
  relayPrefs({ theme });
};
paintThemeBtn();
/** The MCP list's right edge (ui/grip.ts): the reader widens it or folds it away. Built again
 *  on a language flip, so its labels follow. Its default is base.css's .sidebar width. */
function mountSideGrip(): void {
  const side = document.querySelector<HTMLElement>(".shell > .sidebar");
  if (!side) return;
  const shell = side.parentElement;
  if (!shell) return;
  const old = side.nextElementSibling;
  if (old && old.classList.contains("grip")) old.remove();
  shell.insertBefore(grip(side, { axis: "x", key: "side", min: 180, max: 560, label: tr("i18n.mcps"), fold: true }), side.nextSibling);
}
mountSideGrip();
initLangButton((): void => { paintThemeBtn(); paintCodeBtn(); paintScaleBtn(); mountSideGrip(); }); // the 文/A flip (SPEC §panel.i18n): hands over the chrome repainters so it stays whole
// Every dropdown in the panel becomes the shared custom control: what is in the DOM now, plus
// whatever the views create later (observed), so no view ever opts in or out.
initSelects();
// A sheet is modal: the keys pressed in it stay in it, Escape aside (ui/sheet.ts initSheet).
initSheet();
// Only matters while the preference is "auto"; a fixed choice is not the OS's business.
if (window.matchMedia as unknown) {
  const mq = matchMedia("(prefers-color-scheme: dark)");
  const onOsChange = () => { if (themePref() === "auto") { applyTheme(); paintThemeBtn(); } };
  if (mq.addEventListener) mq.addEventListener("change", onOsChange);
  else if (mq.addListener) mq.addListener(onOsChange);   // Safari < 14
}


/* Navigation and deep links are owned by the page registry. */

/* Relative times, every 6 s while the document is visible. clock() reads nothing
   (SPEC §panel). The bus reconnects on its own when the page is shown (SPEC §bus.link). */
function clockTick(): void {
  if (document.visibilityState !== "visible") return;
  clockPage();
}

setBusLinePainter(repaintBusLine);
installBus({
  reload: maybeReloadPanel,
  info: () => api("/api/info"),
  notice: mountBusLine,
});
watchPluginInventory(); // HOST.PLUGINS for the life of the page (SPEC §host.plugins)
mountAssistant(); // the dock over every page, shown while the llm module serves (SPEC §panel.assistant)
watchTokens(); // HOST.TOKENS for the life of the page (SPEC §host.tokens)
watchMemoryChip(); // HOST.MEMORY while this document is visible (SPEC §host.memory)
busOnResync(() => { void loadInfo(); }); // /api/info once per WELCOME (SPEC §bus.link)
initPrefs({ lang: applyLang, theme: (theme) => { setTheme(theme); paintThemeBtn(); }, codeScheme: setCodeScheme, uiScale: setScale });

setInterval(clockTick, 6000);
document.addEventListener("visibilitychange", () => { if (document.visibilityState === "visible") clockPage(); });
// Closing the page with buffered (uncommitted) edits would lose them silently; the native
// dialog is the only hook available for beforeunload, so it is plain by necessity.
window.addEventListener("beforeunload", (e) => {
  if (pageHasPendingChanges()) {
    e.preventDefault(); // Chrome needs this; the returnValue fallback covers the rest
    e.returnValue = "";
  }
});

// The toolbar refresh button is gone. The memory chip's click re-reads memory only
// (polling.js refreshMemoryNow — a reading is not a reload button); the one explicit view
// refresh left is the r key below, which keeps Data's manual reload alive.

$<HTMLInputElement>("filter").oninput = (e) => { setListFilter((e.currentTarget as HTMLInputElement).value); patchSidebar(); };
initImmersive(); // the context bar's focus control: the page body can take the whole window

/* Keyboard: arrows move through the sidebar, / focuses search, Escape closes the sheet/menu,
   then the history popover, and leaves immersive mode last — the outermost layer goes last. */
document.addEventListener("keydown", (e) => {
  if (e.key === "Escape") {
    if (sheetOpen()) { closeSheet(); return; }
    if (menuOpen()) { closeMenu(); return; }
    const hd = mcpDetail();
    if (hd && hd.run && hd.run.histOpen) { histClose(); return; }
    if (immersiveOn()) { exitImmersive(); return; }
  }
  const typing = isTyping();
  if (typing) return;
  if (e.key === "r") { refreshNow(); return; }
  if (!pageUsesSidebar()) return;
  if (e.key === "/") { e.preventDefault(); $("filter").focus(); return; }
  // Alt+arrows move the selected MCP through the list (the drag-free path to the same reorder).
  if (e.altKey && (e.key === "ArrowDown" || e.key === "ArrowUp")) {
    e.preventDefault();
    nudgeSelected(e.key === "ArrowUp");
    return;
  }
  if (e.key !== "ArrowDown" && e.key !== "ArrowUp") return;
  // navRows, not visibleMcps: the arrows walk what is actually on screen, so a folded group is
  // stepped over rather than selected into.
  const rows = navRows();
  if (!rows.length) return;
  e.preventDefault();
  const i = rows.findIndex((m) => { return m.name === selectedMcp(); });
  let nextIndex = e.key === "ArrowDown" ? Math.min(rows.length - 1, i + 1) : Math.max(0, i - 1);
  if (i < 0) nextIndex = 0;
  openDetail(rows[nextIndex].name);
});

setFoldMap(loadCollapsed("mcps")); // before the first paint, so folded groups never flash open
setTunFolds(loadCollapsed("conns"), loadCollapsed("rules")); // same, per tunnels page scope
setJobFolds(loadCollapsed("jobs")); // the jobs scope's own fold map (SPEC §host.groups)
showApp();
// Ask for the child walk on the first paint, so the chip is not a gateway-only total until
// the first HOST.MEMORY reading.
void loadMemory(true);
