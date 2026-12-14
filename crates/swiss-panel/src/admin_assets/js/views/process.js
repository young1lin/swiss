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

/* Process owns two inventories with different lifetimes. Each mount owns its
 * requests and polling; the editor and log sheet own their own sessions. */
import { $, api, targetEl, toast } from "../util.js";
import { fill, h } from "../h.js";
import { tr, trn } from "../i18n.js";
import {  iconBtn, moreBtn } from "../ui/button.js";
import { actionBtn } from "../ui/action.js";
import { dot, tag } from "../ui/status.js";
import { card, emptyNode, note, paneBody, paneHead, section } from "../ui/page.js";
import { row } from "../ui/row.js";
import { groupNode } from "../ui/group.js";
import { popupMenu,               } from "../ui/menu.js";
import { durShort } from "../ui/timeline.js";
import { portChip } from "../ui/chip.js";
                                                                             
import { openLogs, disposeLogs } from "./process/logs.js";
import { openForm, deleteApp, disposeForm } from "./process/form.js";
                                                  
import { markRow, nameInput, notListed, openAction, showAction } from "../assistant/page-actions.js";

                       
                              
                                  
                                 
                                               
                
                     
 

let active                     = null;
let rows               = [];
let gateway                      = null;
let children             = [];
const foldedOwners = new Set        ();
const appSignatures = new Map                ();
const pendingApps = new Map                ();
const pendingChildren = new Set        ();
let childrenSignature = "";

function current(s             )          { return active === s && !s.controller.signal.aborted; }

/* Check ownership before reporting failure as well as before changing the DOM.
 * Leaving a page is cancellation, not a failed request on the next page. */
async function request   (s             , path        , options              = {})                    {
  if (!current(s)) return null;
  try {
    const response = await api(path, { ...options, signal: s.controller.signal });
    const body          = await response.json().catch(() => ({}));
    if (!current(s)) return null;
    if (!response.ok) {
      const message = body && typeof body === "object" && "error" in body && typeof body.error === "string" ? body.error : tr("util.httpN", { n: response.status });
      toast(message, true);
      return null;
    }
    return body     ;
  } catch {
    if (current(s)) toast(tr("util.requestFailedGatewayRunning"), true);
    return null;
  }
}

function statusWord(status                      )         {
  switch (status) {
    case "running": return tr("process.status.running");
    case "partial": return tr("process.status.partial");
    case "conflict": return tr("process.status.conflict");
    case "stopped": return tr("process.status.stopped");
    default: return tr("process.status.unknown");
  }
}

function actionWord(action        )         {
  switch (action) {
    case "start": return tr("process.action.start");
    case "stop": return tr("process.action.stop");
    case "restart": return tr("process.action.restart");
    default: return action;
  }
}

function busyWord(action        )         {
  switch (action) {
    case "start": return tr("process.busy.start");
    case "stop": return tr("process.busy.stop");
    case "restart": return tr("process.busy.restart");
    default: return tr("process.busyWord", { action: actionWord(action) });
  }
}

function busy(r            )                     { return pendingApps.get(r.name) || r.busy; }
function canStart(r            )          { return !busy(r) && (r.status === "stopped" || r.status === "unknown"); }
function canStop(r            )          { return !busy(r) && (r.status === "running" || r.status === "partial"); }

function dotState(r            )                            {
  const action = busy(r);
  if (action) return action === "start" ? "starting" : "stopping";
  if (r.status === "running") return "up";
  if (r.status === "partial" || r.status === "conflict") return "down";
  return r.status === "stopped" ? "idle" : "off";
}

function diagnostic(r            )         {
  if (r.status === "conflict") return r.reason || tr("process.conflictDetail", { pid: String(r.conflictPid ?? "?"), image: r.conflictImage ?? "?" });
  if (r.status === "partial") return r.reason || tr("process.downPorts", { ports: (r.downPorts || []).join(", ") });
  if (r.status === "unknown") return r.reason || "";
  return "";
}

function statusTag(r            )              {
  const action = busy(r);
  const word = action ? busyWord(action) : statusWord(r.status);
  return tag(word, {
    // unknown is NOT stopped: it is an unverified claim (another gateway's
    // child, or a record without ports) - the amber of partial, so a restart
    // that wipes the last action still leaves it distinct from a clean stop.
    tone: action ? undefined : r.status === "conflict" ? "bad" : r.status === "partial" || r.status === "unknown" ? "warn" : undefined,
    title: action ? tr("process.busyTitle", { action: actionWord(action) }) : diagnostic(r) || word,
  });
}

function gatewayLine()         {
  return gateway ? tr("process.gatewayLine", { pid: String(gateway.pid), up: durShort(gateway.uptimeSec), mem: String(gateway.memMb) }) : "";
}

/* Occupancy first, promise second (SPEC §process.panel): the row's ports are
 * the LISTENER TABLE's fact - every port the row's pid actually holds, green,
 * whether the config declared it or not. What the config declared and the
 * pid does NOT hold rides after them as a red chip (a promise the running
 * app has not kept). An app with no pid holds nothing: its declared ports
 * show as quiet gray chips - the config's words, never a false alarm. */
function portChips(r            )                {
  const declared = new Set(r.ports);
  const heldSet = new Set(r.heldPorts || []);
  if (r.pid != null && (r.status === "running" || r.status === "partial")) {
    return [
      ...(r.heldPorts || []).map((p) => portChip(String(p), { tone: "up", title: tr(declared.has(p) ? "process.port.up" : "process.port.held", { port: String(p) }) })),
      ...r.ports.filter((p) => !heldSet.has(p)).map((p) => portChip(String(p), { tone: "down", title: tr("process.port.down", { port: String(p) }) })),
    ];
  }
  return r.ports.map((p) => portChip(String(p), {
    tone: r.status === "conflict" ? "down" : "held",
    title: tr(r.status === "conflict" ? "process.port.conflict" : "process.port.declared", { port: String(p) }),
  }));
}

function appRow(r            )              {
  const last = r.lastAction;
  const lastText = last ? tr("process.lastAction", { action: actionWord(last.action), message: last.message }) : "";
  const reason = diagnostic(r);
  const live = r.status === "running" || r.status === "partial";
  // The launcher pattern: a start can fail while the app heals - the launcher
  // exits before the window closes, its child binds the port right after. The
  // raw failure sentence on a running row reads as a contradiction; the row
  // says the port is held now, the sentence stays in the history sheet.
  const healedStart = last != null && !last.ok && last.action === "start" && r.status === "running";
  // The row's one action, the ACTION not the state (SPEC §panel.design rule 7): a live app offers
  // Stop (the stop square), a stopped one offers Start (play), and while a verb is in flight the button
  // names that verb instead of showing an ellipsis into a dead click.
  const inflight = busy(r);
  const click                   = live ? "stop" : "start";
  const glyph                               = inflight === "restart" ? "restart" : click;
  const word = inflight ? busyWord(inflight) : click === "stop" ? tr("process.action.stop") : tr("process.action.start");
  return row({
    lead: dot(dotState(r), busy(r) ? busyWord(busy(r) || "") : statusWord(r.status)),
    name: r.name,
    err: last && !last.ok && !healedStart && r.status !== "conflict" && r.status !== "partial" ? lastText : undefined,
    sub: reason || (last?.ok ? lastText : (healedStart ? tr("process.startRecovered") : undefined)),
    title: reason || lastText || undefined,
    meta: [
      ...portChips(r),
      r.pid != null ? h("code", null, tr("process.pid", { pid: String(r.pid) })) : null,
      r.uptimeSec != null ? h("span", { data: { pruptime: "" } }, tr("process.uptime", { up: durShort(r.uptimeSec) })) : null,
      r.autostart ? tag(tr("process.mark.autostart"), { title: tr("process.mark.autostartHint") }) : null,
      r.stopIsKill ? tag(tr("process.mark.stopIsKill"), { title: tr("process.mark.stopIsKillHint") }) : null,
    ],
    cols: [statusTag(r)],
    primary: actionBtn(glyph, word, {
      title: inflight ? word : click === "stop" ? tr("process.action.stopHint") : tr("process.action.startHint"),
      data: { pract: click, prname: r.name },
      disabled: !!inflight || (click === "stop" ? !canStop(r) : !canStart(r)),
    }),
    secondary: iconBtn("file", tr("process.logs.forApp", { name: r.name }), { ghost: true, data: { prlogs: r.name } }),
    more: moreBtn(tr("process.actionsFor", { name: r.name }), { data: { prmore: r.name } }),
    data: { prrow: r.name },
  });
}

function childKind(kind        )         {
  switch (kind) {
    case "mcp": return tr("process.childKind.mcp");
    case "run": return tr("process.childKind.run");
    case "terminal": return tr("process.childKind.terminal");
    default: return kind;
  }
}

function childrenCard()              {
  if (!children.length) return note(tr("process.childrenNone"));
  const owners = Array.from(new Set(children.map((c) => c.owner))).sort();
  return h("div", { class: "pr-children" }, ...owners.map((owner) => {
    const mine = children.filter((c) => c.owner === owner).sort((a, b) => a.label.localeCompare(b.label));
    const parts = groupNode({ name: owner, count: mine.length, density: "page", collapsed: foldedOwners.has(owner) },
      ...mine.map((c) => row({
        name: c.label, sub: childKind(c.kind),
        meta: [h("code", null, tr("process.pid", { pid: String(c.pid) })), tr("process.uptime", { up: durShort(c.uptimeSec) }), c.memMb != null ? tr("process.memMb", { n: String(c.memMb) }) : null],
        primary: c.stoppable ? actionBtn("stop", tr(pendingChildren.has(c.pid) ? "process.busy.stop" : "process.action.stopChild"), {
          disabled: pendingChildren.has(c.pid), data: { prstopchild: String(c.pid) },
          title: pendingChildren.has(c.pid) ? tr("process.busy.stop") : tr("process.action.stopChildTitle", { label: c.label }),
        }) : undefined,
        data: { prchild: String(c.pid) },
      })));
    parts.toggle.onclick = () => {
      const folded = parts.root.classList.toggle("collapsed");
      if (folded) foldedOwners.add(owner); else foldedOwners.delete(owner);
      parts.toggle.setAttribute("aria-expanded", String(!folded));
    };
    return parts.root;
  }));
}

function appSection()              {
  const content = rows.length ? card(...rows.map(appRow)) : emptyNode({ icon: "activity", title: tr("process.emptyTitle"), hint: tr("process.emptyHint"), action: tr("process.addApp") });
  content.id = "prAppList";
  const result = section({ cap: tr("process.appsCap"), note: tr("process.appsNote") }, content);
  result.id = "prApps";
  return result;
}

/* The structural signature decides replacement ONLY. The uptime text is
 * deliberately absent: durShort re-words a running row every few seconds, and
 * a replaceWith on that cadence destroys a control the keyboard just focused
 * inside that row. reconcile patches the uptime text in place instead. */
function rowSignature(r            )         {
  return JSON.stringify({ ...r, uptimeSec: null, pending: pendingApps.get(r.name) });
}
function childSignature()         {
  return JSON.stringify([children.map((c) => ({ ...c, uptimeSec: durShort(c.uptimeSec) })), Array.from(pendingChildren)]);
}

function rememberPaint()       {
  appSignatures.clear();
  rows.forEach((r) => appSignatures.set(r.name, rowSignature(r)));
  childrenSignature = childSignature();
}

function paint()       {
  const childBody = h("div", { id: "prChildren" }, childrenCard());
  fill($("pane"), paneBody({},
    paneHead({ desc: tr("process.desc"), sub: h("span", { id: "prGateway" }, gatewayLine()), actions: [actionBtn("new", tr("process.addApp"), { id: "prAdd" })] }),
    appSection(),
    section({ cap: tr("process.childrenCap"), note: tr("process.childrenNote") }, childBody)));
  rememberPaint();
  $("countChip").textContent = countText();
}

/* Memory-only changes patch the gateway line, never the buttons under a pointer;
 * an uptime-only change patches the row's own text, never the row itself.
 * A structurally changed app replaces only its own row; a child-only response paints immediately. */
function reconcile()       {
  const line = document.getElementById("prGateway");
  const sectionNode = document.getElementById("prApps");
  if (!line || !sectionNode) return;
  line.textContent = gatewayLine();
  const names = rows.map((r) => r.name);
  if (JSON.stringify(names) !== JSON.stringify(Array.from(appSignatures.keys()))) {
    sectionNode.replaceWith(appSection());
    appSignatures.clear();
  } else {
    const nodes = Array.from(sectionNode.querySelectorAll             ("[data-prrow]"));
    for (const r of rows) {
      const node = nodes.find((n) => n.dataset.prrow === r.name);
      if (appSignatures.get(r.name) === rowSignature(r)) {
        // Text-only churn (the uptime words moved): patch them in place so
        // the row node - and the focus inside it - survives the sample.
        if (node && r.uptimeSec != null) {
          const up = node.querySelector             ("[data-pruptime]");
          const text = tr("process.uptime", { up: durShort(r.uptimeSec) });
          if (up && up.textContent !== text) up.textContent = text;
        }
        continue;
      }
      node?.replaceWith(appRow(r));
    }
  }
  rows.forEach((r) => appSignatures.set(r.name, rowSignature(r)));
  if (childrenSignature !== childSignature()) {
    document.getElementById("prChildren")?.replaceChildren(childrenCard());
    childrenSignature = childSignature();
  }
  $("countChip").textContent = countText();
}

function load()                {
  const s = active;
  if (!s || !current(s)) return Promise.resolve();
  if (s.inventory) return s.inventory;
  s.inventory = (async () => {
    const body = await request                                                 (s, "/api/process");
    if (!body || !current(s)) return;
    rows = body.apps || [];
    gateway = body.gateway || null;
    reconcile();
  })().finally(() => { s.inventory = null; });
  return s.inventory;
}

function loadChildren()                {
  const s = active;
  if (!s || !current(s)) return Promise.resolve();
  if (s.children) return s.children;
  s.children = (async () => {
    const body = await request                           (s, "/api/process/children");
    if (!body || !current(s)) return;
    children = body.children || [];
    reconcile();
  })().finally(() => { s.children = null; });
  return s.children;
}

async function act(name        , verb                              , force = false)                {
  const s = active;
  if (!s || pendingApps.has(name)) return;
  pendingApps.set(name, verb);
  reconcile();
  await request(s, "/api/process/apps/" + encodeURIComponent(name) + "/" + verb, { method: "POST", body: JSON.stringify(force ? { force: true } : {}) });
  if (!current(s)) return;
  if (s.inventory) await s.inventory;
  pendingApps.delete(name);
  await load();
  reconcile();
}

async function forceStop(r            )                {
  const port = r.ports.length ? String(r.ports[0]) : "...";
  const image = r.conflictImage || "...";
  const pid = String(r.pid ?? r.conflictPid ?? "...");
  if (confirm(tr("process.confirm.force", { name: r.name, pid, image, port }))) await act(r.name, "stop", true);
}

async function stopChild(c          )                {
  const s = active;
  if (!s || pendingChildren.has(c.pid)) return;
  const ask = c.kind === "mcp" ? tr("process.confirm.stopMcp", { label: c.label }) : tr("process.confirm.stopChild", { label: c.label });
  if (!confirm(ask)) return;
  pendingChildren.add(c.pid);
  reconcile();
  const answer = await request                                    (s, "/api/process/children/" + c.pid + "/stop", { method: "POST", body: "{}" });
  if (!current(s)) return;
  pendingChildren.delete(c.pid);
  if (answer) toast(answer.message || tr("process.childStopped", { label: c.label }), !answer.ok);
  await loadChildren();
  reconcile();
}

function edit(name               )       { disposeLogs(); void openForm(name, load); }
function logs(r            )       { disposeForm(); void openLogs(r); }

function rowMenu(anchor             , r            )       {
  const items             = [
    { label: tr("process.action.start"), disabled: !canStart(r), fn: () => { void act(r.name, "start"); } },
    { label: tr("process.action.stop"), disabled: !canStop(r), fn: () => { void act(r.name, "stop"); } },
    { label: tr("process.action.restart"), disabled: !canStop(r), fn: () => { void act(r.name, "restart"); } },
  ];
  if (r.ui) items.push({ label: tr("process.action.openUi"), disabled: !!busy(r) || (r.status !== "running" && r.status !== "partial"), fn: () => { window.open(r.ui, "_blank", "noopener"); } });
  items.push({ sep: true },
    { label: tr("process.action.logs"), fn: () => { logs(r); } },
    { label: tr("process.action.edit"), disabled: !!busy(r), fn: () => { edit(r.name); } });
  items.push({ sep: true });
  if (r.lastAction?.canForce) items.push({ label: tr("process.action.force"), danger: true, disabled: !!busy(r), fn: () => { void forceStop(r); } });
  items.push({ label: tr("process.action.delete"), danger: true, disabled: !!busy(r), fn: () => { void deleteApp(r.name, load); } });
  popupMenu(anchor.getBoundingClientRect(), items);
}

export async function mount(options                           = {})                {
  unmount();
  if (options.signal?.aborted) return;
  const s              = { controller: new AbortController(), inventory: null, children: null, timer: null, ticks: 0, detach: () => {} };
  active = s;
  const abort = ()       => { if (active === s) unmount(); };
  options.signal?.addEventListener("abort", abort, { once: true });
  s.detach = () => { options.signal?.removeEventListener("abort", abort); };
  await Promise.all([load(), loadChildren()]);
  if (!current(s)) return;
  paint();
  s.timer = setInterval(() => {
    if (!current(s) || document.hidden) return;
    s.ticks++;
    if (s.ticks % (rows.some((r) => !!busy(r)) ? 1 : 4) === 0) void load();
    if (s.ticks % 10 === 0) void loadChildren();
  }, 500);
  $("pane").onclick = (event            )       => {
    const t = targetEl(event);
    if (!t || !current(s)) return;
    if (t.closest("[data-empty-action], #prAdd")) { edit(null); return; }
    const action = t.closest             ("[data-pract]");
    if (action && !(action                     ).disabled) { void act(action.dataset.prname || "", action.dataset.pract === "stop" ? "stop" : "start"); return; }
    const child = t.closest             ("[data-prstopchild]");
    if (child) { const c = children.find((x) => x.pid === Number(child.dataset.prstopchild)); if (c) void stopChild(c); return; }
    const log = t.closest             ("[data-prlogs]");
    if (log) { const r = rows.find((x) => x.name === log.dataset.prlogs); if (r) logs(r); return; }
    const more = t.closest             ("[data-prmore]");
    if (more) { event.stopPropagation(); const r = rows.find((x) => x.name === more.dataset.prmore); if (r) rowMenu(more, r); }
  };
}

export async function refresh()                {
  const s = active;
  if (!s) return;
  await Promise.all([load(), loadChildren()]);
  if (current(s)) paint();
}
export function countText()         { return trn(rows.length, "process.appsOne", "process.appsOther", { n: String(rows.length) }); }

/** SPEC §panel.assistant Page hooks: the apps with their state; open marks one, logs opens its
 *  log viewer for the human. Start, stop and restart stay the human's. */
export function agentContext()                          {
  return {
    apps: rows.map((r) => ({ name: r.name, status: r.status, ports: r.ports, ...(r.pid ? { pid: r.pid } : {}), autostart: r.autostart })),
  };
}
export function agentActions()               {
  return [
    openAction("app", () => rows.map((r) => r.name), (name) => markRow("prrow", name)),
    showAction("logs", "Open one app's log viewer on this page, for the human to read.", nameInput("app"), (input) => {
      const r = rows.find((x) => x.name === input.name);
      if (!r) throw notListed("app", typeof input.name === "string" ? input.name : "");
      logs(r);
      return { opened: r.name };
    }),
  ];
}

export function unmount()       {
  const s = active;
  active = null;
  if (s) { s.controller.abort(); s.detach(); if (s.timer != null) clearInterval(s.timer); }
  disposeLogs();
  disposeForm();
  $("pane").onclick = null;
  rows = []; gateway = null; children = [];
  pendingApps.clear(); pendingChildren.clear(); appSignatures.clear();
  childrenSignature = "";
}
