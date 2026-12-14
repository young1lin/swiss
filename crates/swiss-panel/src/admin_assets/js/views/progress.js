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

/* The Progress page (SPEC §progress.panel): the long tasks agents carry across sessions - each
 * one's plan as steps, where the work stands, what holds it up, and the handoff the next agent
 * starts from. A workspace, read left to right:
 *
 *   side   Overview, then the tasks under a band per project: a step mark, the title, done/total.
 *   main   the Overview (what needs the reader, what is under way, paused, recently finished)
 *          or one task: its head, the meter and the facts, a callout when it is held up or
 *          quiet, the plan as a flow, its documents and its record.
 *
 * Steps are counted, never a percentage; quiet (under way, no report for the store's quiet
 * threshold) is a reading of the clock, never a state the page claims - it does not say the
 * work stopped. The store notices every committed write on PROGRESS.TASK.CHANGED, so the page
 * re-reads on a notice and has no timer; clock() rewords the ages from the timestamps it holds
 * and repaints only when a task crosses the quiet line. `#progress?task=t-3` picks a task. */
import { $, api, targetEl, toast } from "../util.js";
                                      
import { fill, h } from "../h.js";
import { servedError, tk, tr, trn } from "../i18n.js";
import {
  btn, card, checkField, commitChips, commitWhere as commitWhereNode, copyText, diffNode, diffStatusWord, docHead, emptyNode, flow, flowToggle, groupNode, hint, htmlPage, retainHtmlPage, iconBtn, iconNode, kvRow,
  markdownNode, moreBtn, note, popupMenu, reading, refLink, relTime, row, scrollView, section, seg, sheet, showSheet, closeSheet, sideRow,
  openViewer, shotStrip, stepCallout, stepMark, stepMeter, stepTrack, stepWord, tag, timeline, timelineToggle, valueBlock, workspace, wsHead, wsScroll, wsSide,
} from "../ui/index.js";
                                                                                                                                
import { durShort } from "../ui/timeline.js";
import { busOn } from "../bus/bus.js";
import { coalescedRead } from "../bus/live.js";
import { Module, NoticeSchema } from "../bus/pb/swiss/bus/v1/bus_pb.js";
import { ProgressSub, ProgressTaskId } from "../bus/pb/swiss/bus/v1/progress_pb.js";
             
                                                                                                                                  
                                                                                            
                         

                   
                              
                      
                                              
                     
 

/** The record shows this many newest reports until the reader asks for the rest it holds. */
const LOG_SHOWN = 6;
/** Finished tasks the Overview lists; the side lists every one. */
const RECENT_DONE = 8;
/** The store's threshold, until a read brings the one it serves. */
const QUIET_FALLBACK_MS = 30 * 60 * 1000;
const FOLD_KEY = "swiss.progress.folded";

let active                 = null;
let list                         = null;
let detail                           = null;
/** Only the selected task's reported snapshot is retained, never resolved credentials. */
let pageBody                                                             = null;
let pageFailed = false;
/** A task the gateway said it does not have (deleted, or a stale link). */
let missing = "";
/** The gateway's clock minus ours: quiet is read against the time the store wrote. */
let skew = 0;
/** The task picked; "" is the Overview. */
let sel = "";
let showArchived = false;
/** The plan steps open, for the task `openFor`; a task seen for the first time opens where the work is. */
const open = new Set        ();
let openFor = "";
let openedCurrent = "";
const openReports = new Set        ();
let logAll = false;
/** What the last paint drew: the selection and every task's mark, so clock() knows when to repaint. */
let paintedSel                = null;
let paintedMarks = "";
let busy = false;
const folded = readFolded();

function current(s         )          { return active === s && !s.controller.signal.aborted; }

function readFolded()              {
  try {
    const raw          = JSON.parse(localStorage.getItem(FOLD_KEY) || "[]");
    return new Set(Array.isArray(raw) ? raw.filter((x)              => typeof x === "string") : []);
  } catch {
    return new Set();
  }
}

function saveFolded()       {
  try { localStorage.setItem(FOLD_KEY, JSON.stringify([...folded])); } catch { /* a convenience: the fold just is not remembered */ }
}

function serverNow()         { return Date.now() + skew; }

function quietMs()         { return list?.quietMs ?? detail?.quietMs ?? QUIET_FALLBACK_MS; }

/* ------------------------------------------------------------------ reading a task */

/** A task's mark: held up and quiet before its state, as the CLI's list reads it. */
function taskMark(t                                                     , cur                           , now        )            {
  if (t.state === "done") return "done";
  if (t.state === "archived") return "skipped";
  if (t.state === "paused") return "todo";
  if (cur && cur.state === "blocked") return "blocked";
  if (now - t.reportedAt > quietMs()) return "quiet";
  return "active";
}

function needsYou(m           )          { return m === "blocked" || m === "quiet"; }

/** The step under way shows as quiet while its task is. */
function shownStep(state           , mark           )            {
  return state === "active" && mark === "quiet" ? "quiet" : state;
}

function meterOf(steps                                            , mark           )              {
  return steps.map((s) => ({ state: shownStep(s.state, mark), title: s.title }));
}

/** Which top-level step the work is at, 1-based; the done count once nothing is left. */
function stepAt(r                )         {
  const id = r.current?.id.split(".")[0] ?? "";
  const i = r.steps.findIndex((s) => s.id === id);
  return i < 0 ? r.done : i + 1;
}

/** An age that clock() rewords: `rel` reads "5 min ago" (into `key`'s {when}), `dur` "5 min" ({d}). */
function ago(at        , now        , key         , mode                = "rel")              {
  return h("span", { data: { pat: String(at), patkey: key, patmode: mode }, title: new Date(at).toLocaleString() }, agoText(at, now, key, mode));
}

function agoText(at        , now        , key                    , mode        )         {
  if (mode === "dur") {
    const d = durShort(Math.max(0, now - at) / 1000);
    return key ? tr(key, { d }) : d;
  }
  const when = relTime(at, now);
  return key ? tr(key, { when }) : when;
}

/** The state a task's head and its side row say in words. */
function stateWord(t                                                     , mark           , now        )         {
  if (mark === "quiet") return ago(t.reportedAt, now, tk("progress.state.quiet"), "dur");
  if (t.state === "paused") return tr("progress.state.paused");
  if (t.state === "archived") return tr("progress.state.archived");
  return stepWord(mark);
}

function resumeText(t                 )         {
  return tr("progress.resumeText", { project: t.project.name, id: t.id, title: t.title });
}

/* ------------------------------------------------------------------ the side */

;                                                                  

function bands(rows                  )         {
  const out = new Map              ();
  for (const r of rows) {
    const b = out.get(r.project.id) ?? { id: r.project.id, name: r.project.name, rows: [] };
    b.rows.push(r);
    out.set(r.project.id, b);
  }
  // Open work first, then finished, then put away; the list's newest-first order inside each.
  const rank = (r                )         => (r.state === "archived" ? 2 : r.state === "done" ? 1 : 0);
  for (const b of out.values()) b.rows.sort((a, z) => rank(a) - rank(z));
  return [...out.values()];
}

function sideNode(l                 , now        )              {
  const needs = l.tasks.filter((r) => r.state === "active" && needsYou(taskMark(r, r.current, now))).length;
  const overview = sideRow({
    name: tr("progress.overview"),
    lead: iconNode("gauge"),
    badge: needs ? tag(String(needs), { tone: "warn", title: trn(needs, "progress.needsOne", "progress.needsOther", { n: String(needs) }) }) : null,
    selected: sel === "",
    data: { pgo: "" },
  });
  const groups = bands(l.tasks).map((b) => {
    const g = groupNode({ name: b.id, label: b.name, count: b.rows.length, density: "side", collapsed: folded.has(b.id) },
      ...b.rows.map((r) => {
        const mark = taskMark(r, r.current, now);
        return sideRow({
          name: r.title,
          lead: stepMark(mark, null),
          tail: r.total ? String(r.done) + "/" + String(r.total) : null,
          selected: sel === r.id,
          data: { pgo: r.id },
          title: r.title + "\n" + r.id + " · " + (mark === "quiet" ? tr("ui.step.quiet") : textOf(stateWord(r, mark, now))),
        });
      }));
    g.toggle.dataset.pband = b.id;
    return g.root;
  });
  return wsSide({
    cap: tr("progress.side"), id: "pgSide", overlay: true,
    tools: [iconBtn("folder", tr(showArchived ? "progress.hideArchived" : "progress.showArchived"), { ghost: true, pressed: showArchived, data: { parchived: "" } })],
  }, overview, ...groups);
}

function textOf(c        )         {
  return c instanceof HTMLElement ? c.textContent || "" : typeof c === "string" ? c : "";
}

/* ------------------------------------------------------------------ the Overview */

function overviewStep(r                , now        )           {
  const mark = taskMark(r, r.current, now);
  const cur = r.current;
  const summary = mark === "blocked" ? cur?.blocker || cur?.title || ""
    : r.state === "done" || r.state === "archived" ? ""
    : cur?.now || cur?.title || "";
  const where = r.total === 0 ? tr("progress.plan.noSteps") : r.state === "done" || r.state === "archived"
    ? trn(r.total, "progress.stepsOne", "progress.stepsOther", { n: String(r.total) })
    : tr("progress.stepOf", { i: String(stepAt(r)), n: String(r.total) });
  const at = r.state === "done" && r.endedAt != null ? r.endedAt : r.reportedAt;
  // A line that leads to the task: nothing opens under it, so where it stands rides in the meta.
  return {
    id: r.id,
    lead: stepMark(mark, mark === "quiet" ? textOf(stateWord(r, mark, now)) : undefined),
    title: r.title,
    summary,
    status: mark === "blocked" ? { text: stepWord("blocked"), tone: "warn" } : undefined,
    meta: [
      mark === "quiet" ? tag(textOf(stateWord(r, mark, now))) : null,
      h("span", { title: [r.project.name, r.agent].filter(Boolean).join(" · ") }, r.project.name + " · " + where),
      stepMeter(meterOf(r.steps, mark), { compact: true }),
      ago(at, now),
    ],
    live: mark === "active",
    leaf: true,
    data: { ptask: r.id },
  };
}

function sameDay(a        , b        )          { return new Date(a).toDateString() === new Date(b).toDateString(); }

function overviewNode(l                 , now        )           {
  if (!l.tasks.length) {
    return [wsScroll({ pad: true, overlay: true, id: "pgMain" },
      emptyNode({ icon: "list", title: tr("progress.none"), hint: tr("progress.noneHint") }))];
  }
  const marked = l.tasks.map((r) => ({ r, mark: taskMark(r, r.current, now) }));
  const needs = marked.filter((x) => x.r.state === "active" && needsYou(x.mark)).map((x) => x.r);
  const under = marked.filter((x) => x.r.state === "active" && !needsYou(x.mark)).map((x) => x.r);
  const paused = l.tasks.filter((r) => r.state === "paused");
  const finished = l.tasks.filter((r) => r.state === "done").sort((a, z) => (z.endedAt ?? 0) - (a.endedAt ?? 0));
  const archived = showArchived ? l.tasks.filter((r) => r.state === "archived") : [];
  const today = finished.filter((r) => r.endedAt != null && sameDay(r.endedAt, now)).length;
  const openCount = needs.length + under.length + paused.length;
  const part = (cap        , rows                  , noteText         )         => rows.length
    ? section({ cap: tr(cap, { n: String(rows.length) }), note: noteText }, flow(rows.map((r) => overviewStep(r, now))))
    : null;
  return [
    wsHead({
      title: tr("progress.overview"),
      sub: [
        trn(openCount, "progress.openOne", "progress.openOther", { n: String(openCount) }),
        trn(needs.length, "progress.needsOne", "progress.needsOther", { n: String(needs.length) }),
        today ? trn(today, "progress.doneTodayOne", "progress.doneTodayOther", { n: String(today) }) : null,
      ].filter(Boolean).join(" · "),
    }),
    wsScroll({ pad: true, overlay: true, id: "pgMain" },
      part(tk("progress.cap.needs"), needs, tr("progress.cap.needsNote", { d: durShort(quietMs() / 1000) })),
      part(tk("progress.cap.under"), under),
      part(tk("progress.cap.paused"), paused),
      part(tk("progress.cap.done"), finished.slice(0, RECENT_DONE)),
      part(tk("progress.cap.archived"), archived),
      openCount ? null : note(tr("progress.allQuiet"))),
  ];
}

/* ------------------------------------------------------------------ one task */

function subsOf(d                   , id        )                    {
  return d.steps.filter((s) => s.parent === id);
}

/** Where the work is: the current step and every ancestor on its path. */
function isHere(d                   , s                 )          {
  const cur = d.summary.current;
  return !!cur && (cur.id === s.id || cur.id.startsWith(s.id + "."));
}

function shotsOf(d                   , id        )                     {
  return (d.images ?? []).filter((i) => i.step === id);
}

function shotUrl(taskId        , img                  )         {
  return "/api/progress/" + encodeURIComponent(taskId) + "/images/" + encodeURIComponent(img.name);
}

function hasBody(d                   , s                 )          {
  return subsOf(d, s.id).length > 0 || !!s.note || s.commits.length > 0 || !!s.blocker || !!s.result || shotsOf(d, s.id).length > 0
    || (s.state === "active" && !!s.now)
    || (d.summary.current?.id.split(".")[0] === s.id && ongoing(d) && (!!d.task.next || !!d.task.caution));
}

function stepItem(d                   , s                 , mark           )           {
  const st = shownStep(s.state, mark);

  return {
    id: s.id,
    lead: stepMark(st),
    num: s.id,
    title: stepTitle(s.id, s.title),
    summary: s.state === "done" ? s.result : s.state === "blocked" ? s.blocker : "",
    meta: s.startedAt != null ? (s.endedAt != null ? durShort(Math.max(0, s.endedAt - s.startedAt) / 1000) : ago(s.startedAt, serverNow(), undefined, "dur")) : undefined,
    passive: !hasBody(d, s),
    status: s.state === "blocked" ? { text: stepWord("blocked"), tone: "warn" } : undefined,
    live: st === "active" && d.task.state === "active",
    leaf: !hasBody(d, s),
    data: { pstep: s.id },
  };
}

/** Older imported outlines kept their number in the title as well as the id. */
function stepTitle(id        , title        )         {
  const prefix = id + " ";
  return title.startsWith(prefix) ? title.slice(prefix.length) : title;
}

function ongoing(d                   )          { return d.task.state === "active" || d.task.state === "paused"; }

function nextNode(d                   )         {
  return ongoing(d) ? [
    d.task.next ? kvRow(tr("progress.kv.next"), markdownNode(d.task.next), { compact: true }) : null,
    d.task.caution ? kvRow(tr("progress.kv.caution"), markdownNode(d.task.caution), { compact: true }) : null,
  ] : null;
}

function stepBody(d                   , id        , mark           , now        )         {
  const s = d.steps.find((x) => x.id === id);
  if (!s) return null;
  const subs = subsOf(d, s.id);
  return [
    subs.length ? flow(subs.map((x) => stepItem(d, x, mark)), { multiline: true, open, body: (fs) => stepBody(d, fs.id, mark, now) }) : null,
    s.state === "active" && s.now ? kvRow(tr("progress.kv.now"), markdownNode(s.now), { compact: true }) : null,
    s.state === "blocked" && s.blocker ? kvRow(tr("progress.kv.blocker"), markdownNode(s.blocker), { compact: true }) : null,
    d.summary.current?.id.split(".")[0] === s.id ? nextNode(d) : null,
    s.note ? prose(tr("progress.plan.method"), s.note) : null,
    s.result ? prose(tr("progress.kv.result"), s.result) : null,
    stepShots(d, s.id),
    s.commits.length ? kvRow(tr("progress.kv.commits"), commitChips(s.commits, { title: tr("progress.commit.open"), data: (c) => ({ pcommit: c }) }), { compact: true }) : null,
  ];
}

function thumbOf(taskId        , img                  )            {
  return {
    src: shotUrl(taskId, img), alt: img.caption || tr("progress.shot.alt", { step: img.step }), caption: img.caption || undefined,
    title: img.caption || tr("progress.shot.open"), data: { pshot: img.name },
  };
}

/** A step's screenshots as thumbnails; each opens the large view. */
function stepShots(d                   , id        )                     {
  const shots = shotsOf(d, id);
  if (!shots.length) return null;
  return shotStrip(trn(shots.length, "progress.shot.capOne", "progress.shot.capOther", { n: String(shots.length) }),
    shots.map((img) => thumbOf(d.task.id, img)));
}

/** What the meter's hover card says of each top-level step. */
function detailMeter(d                   , mark           )              {
  return d.steps.filter((s) => s.parent == null).map((s) => {
    const st = shownStep(s.state, mark);
    const facts           = [];
    const subs = d.steps.filter((x) => x.id.startsWith(s.id + "."));
    if (subs.length) {
      const done = subs.filter((x) => x.state === "done" || x.state === "skipped").length;
      facts.push(tr("progress.tip.subs", { done: String(done), n: String(subs.length) }));
    }
    const shots = (d.images ?? []).filter((i) => i.step === s.id || i.step.startsWith(s.id + ".")).length;
    if (shots) facts.push(trn(shots, "progress.tip.shotsOne", "progress.tip.shotsOther", { n: String(shots) }));
    const commits = new Set([s, ...subs].flatMap((x) => x.commits)).size;
    if (commits) facts.push(trn(commits, "progress.tip.commitsOne", "progress.tip.commitsOther", { n: String(commits) }));
    if (s.startedAt != null) {
      facts.push(s.endedAt != null
        ? tr("progress.tip.took", { d: durShort(Math.max(0, s.endedAt - s.startedAt) / 1000) })
        : tr("progress.tip.for", { d: durShort(Math.max(0, serverNow() - s.startedAt) / 1000) }));
    }
    const detail = s.state === "blocked" ? s.blocker : s.state === "active" ? s.now || s.note : s.result || s.note;
    return { state: st, title: stepTitle(s.id, s.title), id: s.id, detail: detail.split("\n").find((line) => line.trim()) ?? "", facts };
  });
}

function factsNode(d                   , mark           , now        )              {
  const t = d.task, r = d.summary;
  const facts           = r.total === 0 ? [tr("progress.plan.noSteps"), ago(t.reportedAt, now, tk("progress.fact.reported"))] : r.done === r.total
    ? [
        trn(r.total, "progress.fact.allOne", "progress.fact.allOther", { n: String(r.total) }),
        t.endedAt != null ? tr("progress.fact.took", { d: durShort(Math.max(0, t.endedAt - t.createdAt) / 1000) }) : null,
        t.endedAt != null ? ago(t.endedAt, now, tk("progress.fact.ended")) : null,
      ]
    : [
        tr("progress.stepOf", { i: String(stepAt(r)), n: String(r.total) }),
        trn(r.done, "progress.fact.doneOne", "progress.fact.doneOther", { n: String(r.done) }),
        t.endedAt != null ? tr("progress.fact.took", { d: durShort(Math.max(0, t.endedAt - t.createdAt) / 1000) }) : ago(t.createdAt, now, tk("progress.fact.elapsed"), "dur"),
        t.eta && t.endedAt == null ? h("span", { title: tr("progress.fact.etaBy", { agent: t.eta.agent, when: new Date(t.eta.at).toLocaleString() }) }, tr("progress.fact.eta", { text: t.eta.text })) : null,
        ago(t.reportedAt, now, tk("progress.fact.reported")),
      ];
  return stepTrack(detailMeter(d, mark), facts, { label: tr("progress.cap.plan"), call: calloutNode(d, mark, now), interactive: true });
}

function calloutNode(d                   , mark           , now        )                     {
  const t = d.task, cur = d.summary.current;
  const agent = t.agent || tr("progress.someone");
  if (mark === "blocked" && cur) {
    return stepCallout("blocked", tr("progress.call.held", { why: cur.blocker || cur.title }),
      [tr("progress.call.heldBy", { agent, step: cur.id }), " · ", ago(t.reportedAt, now), ". ", tr("progress.call.heldDo")]);
  }
  if (mark === "quiet") {
    return stepCallout("quiet", ago(t.reportedAt, now, tk("progress.call.quiet"), "dur"),
      tr("progress.call.quietBare", { agent }));
  }
  return null;
}

function reportText(r                   )         {
  const b = r.body;
  const parts           = [];
  if (r.kind === "start") parts.push(trn(b.steps ?? 0, "progress.rep.startOne", "progress.rep.startOther", { n: String(b.steps ?? 0) }));
  if (r.kind === "resume") parts.push(tr("progress.rep.resume", { from: b.fromAgent || tr("progress.someone") }));
  if (b.image) parts.push(tr("progress.rep.image", { step: b.image.step }) + (b.image.caption ? ": " + b.image.caption : ""));
  if (b.imageRemoved) parts.push(tr("progress.rep.imageRemoved", { step: b.imageRemoved.step }) + (b.imageRemoved.caption ? ": " + b.imageRemoved.caption : ""));
  if (b.taskState) parts.push(tr("progress.rep.state", { to: taskStateWord(b.taskState.to) }));
  for (const c of b.changes ?? []) {
    const why = c.to === "blocked" ? c.blocker : c.to === "done" ? c.result : "";
    parts.push(c.step + " " + stepWord(c.to             ) + (why ? ": " + why : ""));
  }
  for (const a of b.added ?? []) parts.push(tr("progress.rep.added", { step: a.step, title: a.title }));
  if (b.now) parts.push(tr("progress.rep.now", { text: b.now }));
  if (b.blocker) parts.push(tr("progress.rep.blocker", { text: b.blocker }));
  if (b.eta) parts.push(tr("progress.rep.eta", { text: b.eta }));
  if (b.docs && b.docs.length) parts.push(trn(b.docs.length, "progress.rep.docsOne", "progress.rep.docsOther", { n: String(b.docs.length) }));
  return parts.length ? parts.join(" · ") : tr("progress.rep.ping");
}

function taskStateWord(state        )         {
  return ({ active: tr("ui.step.active"), paused: tr("progress.state.paused"), done: tr("ui.step.done"), archived: tr("progress.state.archived") }                          )[state] ?? state;
}

function reportBody(r                   )         {
  const b = r.body;
  const rows           = [];
  if (r.kind === "resume" && b.location) {
    const where = [b.location.checkout, b.location.branch ? tr("progress.branchIs", { branch: b.location.branch }) : ""].filter(Boolean).join(" · ");
    if (where) rows.push(kvRow(tr("progress.kv.place"), where, { mono: true }));
  }
  for (const c of b.changes ?? []) {
    const why = c.to === "blocked" ? c.blocker : c.result;
    rows.push(prose(c.step + " · " + c.title + " · " + stepWord(c.to             ), why || ""));
  }
  for (const a of b.added ?? []) rows.push(kvRow(a.step, tr("progress.rep.addedLine", { title: a.title })));
  if (b.now) rows.push(prose(tr("progress.kv.now"), b.now));
  if (b.next) rows.push(prose(tr("progress.kv.next"), b.next));
  if (b.caution) rows.push(prose(tr("progress.kv.caution"), b.caution));
  if (b.blocker) rows.push(prose(tr("progress.kv.blocker"), b.blocker));
  if (b.eta) rows.push(prose(tr("progress.kv.eta"), b.eta));
  if (b.docs && b.docs.length) rows.push(kvRow(tr("progress.kv.docs"), b.docs.join("  "), { mono: true }));
  const shot = b.image ? (detail?.images ?? []).find((i) => i.name === b.image?.name) : undefined;
  if (shot && detail) rows.push(shotStrip(null, [thumbOf(detail.task.id, shot)]));
  else if (b.image) rows.push(note(tr("progress.shot.gone")));
  if (b.imageRemoved) rows.push(note(tr("progress.shot.removed")));
  if (r.session) rows.push(kvRow(tr("progress.kv.session"), r.session, { mono: true }));
  return rows.length ? rows : note(tr("progress.rep.ping"));
}

function recordNode(d                   , now        )              {
  const shown = logAll ? d.reports : d.reports.slice(0, LOG_SHOWN);
  const items                 = shown.map((r) => ({
    id: String(r.seq), at: r.at, title: r.agent || "?", arg: reportText(r), data: { preport: String(r.seq) },
  }));
  const byId = new Map(shown.map((r) => [String(r.seq), r]));
  const more = !logAll && d.reports.length > shown.length
    ? btn(trn(d.reports.length - shown.length, "progress.rep.moreOne", "progress.rep.moreOther", { n: String(d.reports.length - shown.length) }), { kind: "ghost", data: { plogall: "" } })
    : null;
  const kept = logAll && d.reportsTotal > d.reports.length
    ? note(trn(d.reportsTotal - d.reports.length, "progress.rep.olderOne", "progress.rep.olderOther", { n: String(d.reportsTotal - d.reports.length) }))
    : null;
  return section({ cap: tr("progress.cap.record", { n: String(d.reportsTotal) }) },
    items.length ? timeline(items, { open: openReports, dayHeads: true, now, showWho: false, body: (it) => { const r = byId.get(it.id); return r ? reportBody(r) : null; } }) : note(tr("progress.rep.none")),
    more, kept);
}

function roleWord(role                        )         {
  return tr(role === "page" ? "progress.doc.page" : role === "plan" ? "progress.doc.plan" : role === "design" ? "progress.doc.design" : role === "constraint" ? "progress.doc.constraint" : "progress.doc.reference");
}

function docRow(doc                , now        )              {
  return row({
    lead: iconNode("file"),
    name: h("code", null, doc.path),
    sub: doc.title || undefined,
    title: doc.path,
    meta: [
      tag(roleWord(doc.role)),
      doc.changed === true ? tag(tr("progress.doc.changed"), { tone: "warn", title: tr("progress.doc.changedHint") }) : null,
      doc.changed === null ? tag(tr("progress.doc.unread"), { title: tr("progress.doc.unreadHint") }) : null,
      h("span", { title: doc.sha256 }, tr("progress.doc.kept", { sha: doc.sha256.slice(0, 7) })),
      ago(doc.addedAt, now),
    ],
    primary: btn(tr("progress.doc.read"), { kind: "ghost", data: { pdoc: doc.path } }),
    data: { pdocrow: doc.path },
  });
}

/** The saved plan is a document, not a lossy outline of its list items. */
function savedPlan(d                   )                             {
  return d.docs.filter((doc) => doc.role === "plan").sort((a, b) => b.addedAt - a.addedAt)[0]
    ?? d.docs.find((doc) => doc.role === "design");
}

function prose(label        , text        )              {
  return section({ cap: label }, markdownNode(text));
}

function savedPage(d                   )                             {
  return d.docs.filter(doc => doc.role === "page").sort((a, b) => b.addedAt - a.addedAt || a.path.localeCompare(b.path))[0];
}

function pageNode(d                   )         {
  const doc = savedPage(d);
  if (!doc) return null;
  const kept = pageBody;
  if (!kept || kept.task !== d.task.id || kept.doc.path !== doc.path || kept.doc.sha256 !== doc.sha256) {
    return note(tr(pageFailed ? "progress.page.failed" : "progress.page.loading"));
  }
  return section({}, authoredPage(d.task.id, doc, kept.text));
}

function authoredPage(taskId        , doc                , text        )              {
  if (!/\.html?$/i.test(doc.path)) return pageMarkdown(taskId, doc, text);
  const frame = htmlPage(text, {
    title: doc.path,
    onLink: href => { if (active && sel === taskId) void openReferencedLink(active, taskId, doc, href); },
    onImage: (images, at) => { if (active && sel === taskId && detail?.task.id === taskId) openPageImage(detail.task, doc, images, at); },
  });
  frame.dataset.ppage = doc.path;
  frame.dataset.pageKey = JSON.stringify([taskId, doc.path, doc.sha256]);
  return frame;
}

function pageMarkdown(taskId        , doc                , text        )              {
  const body = markdownNode(text);
  body.dataset.ppage = doc.path;
  for (const a of Array.from(body.querySelectorAll                   ("a"))) {
    let href        ;
    try { href = (a.getAttribute("href") || "").replace(/(?:\$|%24)%7B(.*?)%7D/gi, (_, body        ) => "${" + decodeURIComponent(body) + "}"); } catch { continue; }
    if (!href.includes("${")) continue;
    const follow = (ev            )       => {
      if (ev.type === "auxclick" && ev.button !== 1) return;
      ev.preventDefault(); ev.stopPropagation();
      if (active && sel === taskId) void openReferencedLink(active, taskId, doc, href);
    };
    a.addEventListener("click", follow);
    a.addEventListener("auxclick", follow);
  }
  return body;
}

function taskNode(d                   , now        )           {
  const t = d.task;
  const mark = taskMark(t, d.summary.current, now);
  if (openFor !== t.id) {
    openFor = t.id;
    open.clear();
    openReports.clear();
    logAll = false;
    openedCurrent = "";
    for (const s of d.steps) if ((s.state === "active" || s.state === "blocked" || isHere(d, s)) && hasBody(d, s)) open.add(s.id);
  }
  const current = d.steps.find((s) => s.id === d.summary.current?.id);
  const currentKey = current ? current.id + ":" + current.state + ":" + hasBody(d, current) : "";
  if (openedCurrent !== currentKey) {
    openedCurrent = currentKey;
    for (const s of d.steps) if (isHere(d, s) && hasBody(d, s)) open.add(s.id);
  }
  const top = d.steps.filter((s) => s.parent == null);
  const doc = savedPlan(d);
  return [wsScroll({ pad: true, overlay: true, id: "pgMain" }, reading(
    docHead({
      actionsAside: true,
      tags: [stepMark(mark, null), h("span", null, stateWord(t, mark, now))],
      title: t.title,
      lede: t.goal ? markdownNode(t.goal) : null,
      meta: [
        h("code", null, t.id),
        t.project.name,
        t.branch ? [tr("progress.branch"), " ", h("code", null, t.branch)] : null,
        t.agent || null,
        ago(t.createdAt, now, tk("progress.started")),
      ],
      actions: [
        btn(tr("progress.copyResume"), { kind: "primary", icon: "copy", title: tr("progress.copyResumeHint"), data: { pcopy: t.id } }),
        moreBtn(tr("progress.actions", { id: t.id }), { data: { pmore: t.id } }),
      ],
    }),
    factsNode(d, mark, now),
    pageNode(d),
    section({ cap: d.summary.total ? tr("progress.cap.planN", { done: String(d.summary.done), n: String(d.summary.total) }) : tr("progress.cap.plan"),
      tools: doc ? [btn(tr("progress.plan.view"), { kind: "ghost", icon: "file", data: { pdoc: doc.path } })] : [] },
      top.length
        ? flow(top.map((s) => stepItem(d, s, mark)), { multiline: true, open, body: (fs) => stepBody(d, fs.id, mark, now) })
        : note(tr("progress.plan.noSteps")),
      !d.summary.current ? nextNode(d) : null),
    d.docs.length ? section({ cap: tr("progress.cap.docs", { n: String(d.docs.length) }) }, card(...d.docs.map((doc) => docRow(doc, now)))) : null,
    recordNode(d, now)))];
}

/* ------------------------------------------------------------------ painting */

function framePane()              {
  const pane = $("pane");
  pane.classList.add("full");
  return pane;
}

function viewOf(id        )                     {
  const host = document.getElementById(id);
  if (!host) return null;
  const area = host.classList.contains("os") ? host : host.querySelector             (":scope > .os");
  return area ? scrollView(area) : host;
}

function marksNow(now        )         {
  const rows = list ? list.tasks.map((r) => r.id + ":" + taskMark(r, r.current, now)) : [];
  if (detail) rows.push("|" + taskMark(detail.task, detail.summary.current, now));
  return rows.join(",");
}

function paint()       {
  const l = list;
  if (!l || !active) return;
  const now = serverNow();
  const pane = framePane();
  const mainTop = paintedSel === sel ? viewOf("pgMain")?.scrollTop ?? 0 : 0;
  const sideTop = viewOf("pgSide")?.scrollTop ?? 0;
  let main          ;
  if (!sel) main = overviewNode(l, now);
  else if (detail && detail.task.id === sel) main = taskNode(detail, now);
  else if (missing === sel) {
    main = [wsScroll({ pad: true, overlay: true, id: "pgMain" },
      emptyNode({ icon: "list", title: tr("progress.gone", { id: sel }), hint: tr("progress.goneHint"), action: tr("progress.toOverview") }))];
  } else main = [wsScroll({ pad: true, overlay: true, id: "pgMain" }, note(tr("progress.loading"), { busy: true }))];
  const previousPage = pane.querySelector                   ("iframe[data-ppage]");
  const next = workspace(sideNode(l, now), ...main);
  // Both documents stay connected during moveBefore, preserving the old frame's state.
  pane.append(next);
  retainHtmlPage(previousPage, next);
  for (const child of Array.from(pane.childNodes)) if (child !== next) child.remove();
  const mainView = viewOf("pgMain"), sideView = viewOf("pgSide");
  if (mainView) mainView.scrollTop = mainTop;
  if (sideView) sideView.scrollTop = sideTop;
  paintedSel = sel;
  paintedMarks = marksNow(now);
  $("countChip").textContent = countText();
}

/* ------------------------------------------------------------------ reads and writes */

async function readJson(s         , path        , init              = {})                                                                 {
  try {
    const response = await api(path, Object.assign({ signal: s.controller.signal }, init));
    const body          = await response.json().catch(() => ({}));
    if (!current(s)) return null;
    return { ok: response.ok, status: response.status, body };
  } catch {
    if (current(s)) toast(tr("util.requestFailedGatewayRunning"), true);
    return null;
  }
}

function refused(got                                   )       {
  toast(servedError(got.body, tr("util.httpN", { n: got.status })), true);
}

async function loadList(s         )                {
  const got = await readJson(s, "/api/progress" + (showArchived ? "?archived=1" : ""));
  if (!got) return;
  if (!got.ok) { refused(got); return; }
  list = got.body                   ;
  skew = list.now - Date.now();
}

async function loadDetail(s         , id        )                {
  const got = await readJson(s, "/api/progress/" + encodeURIComponent(id));
  if (!got || sel !== id) return;
  if (got.status === 404) { detail = null; missing = id; return; }
  if (!got.ok) { refused(got); return; }
  detail = got.body                     ;
  missing = "";
  const doc = savedPage(detail);
  if (!doc) { pageBody = null; pageFailed = false; return; }
  if (pageBody?.task === id && pageBody.doc.path === doc.path && pageBody.doc.sha256 === doc.sha256) return;
  pageBody = null;
  pageFailed = false;
  const body = await readJson(s, "/api/progress/" + encodeURIComponent(id) + "/doc?path=" + encodeURIComponent(doc.path));
  if (!current(s) || sel !== id || !detail || detail.task.id !== id || savedPage(detail)?.path !== doc.path || savedPage(detail)?.sha256 !== doc.sha256) return;
  const value = body?.body                                  ;
  if (body?.ok && value?.doc.sha256 === doc.sha256) pageBody = { task: id, doc, text: value.text };
  else { pageFailed = true; if (body && !body.ok) refused(body); }
}

async function openReferencedLink(s         , id        , doc                , href        )                {
  const got = await readJson(s, "/api/progress/" + encodeURIComponent(id) + "/open-link", {
    method: "POST", body: JSON.stringify({ path: doc.path, sha256: doc.sha256, href }),
  });
  if (!got || !current(s) || sel !== id) return;
  if (!got.ok || !(got.body                        ).opened) {
    if (!got.ok) refused(got); else toast(tr("progress.page.openFailed"), true);
    return;
  }
  toast(tr("progress.page.opened"));
}

async function load(s         )                {
  if (!current(s)) return;
  const id = sel;
  await Promise.all([loadList(s), id ? loadDetail(s, id) : Promise.resolve()]);
  if (current(s)) paint();
}

async function setState(s         , t                 , state                      )                {
  if (busy) return;
  busy = true;
  try {
    const got = await readJson(s, "/api/progress/" + encodeURIComponent(t.id) + "/state", { method: "POST", body: JSON.stringify({ state, agent: "panel" }) });
    if (!got) return;
    if (!got.ok) { refused(got); return; }
    if (sel === t.id) detail = got.body                     ;
    toast(tr("progress.stateSet", { id: t.id, state: taskStateWord(state) }));
  } finally {
    busy = false;
  }
  await load(s);
}

async function remove(s         , t                 )                {
  if (busy || !confirm(tr("progress.confirmDelete", { id: t.id, title: t.title }))) return;
  busy = true;
  try {
    const got = await readJson(s, "/api/progress/" + encodeURIComponent(t.id), { method: "DELETE" });
    if (!got) return;
    // A 404 is progress.unknown: it was gone already, which is what Delete wanted.
    if (!got.ok && got.status !== 404) { refused(got); return; }
    toast(tr("progress.deleted", { id: t.id }));
  } finally {
    busy = false;
  }
  if (sel === t.id) go("");
  await load(s);
}

async function handoffText(s         , id        , documents = true)                         {
  try {
    const response = await api("/api/progress/" + encodeURIComponent(id) + "/handoff" + (documents ? "" : "?documents=0"), { signal: s.controller.signal });
    if (!current(s)) return null;
    if (!response.ok) { refused({ status: response.status, body: await response.json().catch(() => ({})) }); return null; }
    return await response.text();
  } catch {
    if (current(s)) toast(tr("util.requestFailedGatewayRunning"), true);
    return null;
  }
}

async function exportHandoff(s         , id        )                {
  const text = await handoffText(s, id);
  if (text == null) return;
  const name = id + "-handoff.md";
  const a = document.createElement("a");
  a.href = URL.createObjectURL(new Blob([text], { type: "text/markdown;charset=utf-8" }));
  a.download = name;
  document.body.appendChild(a);
  a.click();
  a.remove();
  setTimeout(()       => { URL.revokeObjectURL(a.href); }, 1000);
  toast(tr("progress.exported", { name }));
}

async function copyResume(s         , t                 , documents = false)                {
  const context = await handoffText(s, t.id, documents);
  if (context == null || !current(s)) return;
  const ok = await copyText(resumeText(t) + "\n\n" + context);
  toast(ok ? tr("progress.copied", { id: t.id }) : tr("ui.copyFailed"), !ok);
}

/* ------------------------------------------------------------------ sheets and the menu */

function closeBtn()                    { return btn(tr("progress.close"), { data: { pclose: "" } }); }

async function openHandoff(s         , t                 )                {
  // Both variants are transactionally rendered by the gateway. Never splice Markdown on headings.
  const [brief, full] = await Promise.all([handoffText(s, t.id, false), handoffText(s, t.id)]);
  if (brief == null || full == null || !current(s) || sel !== t.id) return;
  const include = h("input", { type: "checkbox", data: { pinclude: "" } });
  const preview = markdownNode(resumeText(t) + "\n\n" + brief);
  include.onchange = ()       => { fill(preview, ...Array.from(markdownNode(resumeText(t) + "\n\n" + (include.checked ? full : brief)).childNodes)); };
  const node = sheet({
    title: tr("progress.handoff.title"), sub: t.id + " · " + t.title, wide: true,
    body: [checkField({ label: tr("progress.handoff.includeDocuments"), control: include,
      hint: tr("progress.handoff.includeHint") }), preview],
    foot: [
      btn(tr("progress.export"), { icon: "download", data: { pexport: "" } }),
      h("span", { class: "grow" }), closeBtn(),
      btn(tr("progress.copyResume"), { kind: "primary", icon: "copy", data: { pcopy: "" } }),
    ],
  });
  node.onclick = (event            )       => {
    const el = targetEl(event);
    if (!el) return;
    if (el.closest("[data-pclose]")) closeSheet();
    else if (el.closest("[data-pcopy]")) void copyResume(s, t, include.checked);
    else if (el.closest("[data-pexport]")) void exportHandoff(s, t.id);
  };
  showSheet(node);
}

;                                        

function docSheet(s         , t                 , got                    , mode         )       {
  const doc = got.doc;
  const text = mode === "now" && got.current != null ? got.current : got.text;
  let fence = "````";
  for (const run of text.matchAll(/`+/g)) if (run[0].length >= fence.length) fence = "`".repeat(run[0].length + 1);
  // A page's inline images are base64 runs of many kilobytes: the source shows each folded to
  // its size, and Copy source still gives the whole file.
  let folded = 0;
  const shown = mode === "source"
    ? text.replace(/(data:[\w.+-]+\/[\w.+-]+;base64,)[A-Za-z0-9+/=\s]{256,}/g, (run        , head        ) => {
      folded++;
      return head + "… " + tr("progress.doc.folded", { size: sizeWords(Math.floor((run.length - head.length) * 3 / 4)) });
    })
    : text;
  const body = mode === "source" ? markdownNode(fence + "text\n" + shown + "\n" + fence, { copy: true })
    : doc.role === "page" ? authoredPage(t.id, doc, text) : markdownNode(text);
  const node = sheet({
    title: h("code", null, doc.path),
    label: doc.path,
    sub: roleWord(doc.role) + " · " + tr("progress.doc.kept", { sha: doc.sha256.slice(0, 7) }),
    wide: true,
    body: [
      seg([
        { id: "read", label: tr("progress.doc.modeRead") },
        { id: "source", label: tr("progress.doc.modeSource") },
        { id: "now", label: tr("progress.doc.modeNow"), hidden: got.current == null, title: tr("progress.doc.changedHint") },
      ], mode, { key: "pdocmode", label: tr("progress.doc.modes") }),
      kvRow(tr("progress.doc.where"), docWhere(t, doc), { mono: true, compact: true }),
      mode === "now" ? note(tr("progress.doc.nowNote")) : null,
      folded ? note(trn(folded, "progress.doc.foldedOne", "progress.doc.foldedOther", { n: String(folded) })) : null,
      body,
    ],
    foot: [
      btn(tr("progress.doc.copyPath"), { icon: "copy", data: { pcopypath: "" } }),
      mode === "source" ? btn(tr("progress.doc.copySource"), { icon: "copy", data: { pcopysource: "" } }) : null,
      h("span", { class: "grow" }),
      closeBtn(),
    ],
  });
  node.onclick = (event            )       => {
    const el = targetEl(event);
    if (!el) return;
    const pick = el.closest             ("[data-pdocmode]");
    if (pick) { docSheet(s, t, got, (pick.dataset.pdocmode || "read")           ); return; }
    if (el.closest("[data-pclose]")) closeSheet();
    else if (el.closest("[data-pcopypath]")) void copyText(docWhere(t, doc)).then((ok) => { toast(ok ? tr("ui.copied") : tr("ui.copyFailed"), !ok); });
    else if (el.closest("[data-pcopysource]")) void copyText(text).then((ok) => { toast(ok ? tr("ui.copied") : tr("ui.copyFailed"), !ok); });
  };
  showSheet(node);
}

async function openDoc(s         , t                 , path        , mode          = "read")                {
  const got = await readJson(s, "/api/progress/" + encodeURIComponent(t.id) + "/doc?path=" + encodeURIComponent(path));
  if (!got || sel !== t.id) return;
  if (!got.ok) { refused(got); return; }
  docSheet(s, t, got.body                      , mode);
}

/** The task's screenshots over the whole window, from `name`: each with its step, its caption in
 *  full, where it is kept and where it was taken from, and Copy path. */
function openShot(d                   , name        )       {
  const all = d.steps.flatMap((st) => shotsOf(d, st.id));
  for (const img of d.images ?? []) if (!all.includes(img)) all.push(img);
  const at = all.findIndex((i) => i.name === name);
  const first = all[at];
  if (!first) return;
  openViewer({
    label: tr("progress.shot.title", { step: first.step }),
    at,
    images: all.map((img)              => {
      const step = d.steps.find((x) => x.id === img.step);
      return {
        src: shotUrl(d.task.id, img),
        alt: img.caption || tr("progress.shot.alt", { step: img.step }),
        title: img.caption || tr("progress.shot.title", { step: img.step }),
        sub: img.step + (step ? " · " + stepTitle(step.id, step.title) : ""),
        caption: img.caption || undefined,
        facts: [
          kvRow(tr("progress.shot.kept"), img.path, { mono: true, compact: true }),
          img.source && img.source !== img.path ? kvRow(tr("progress.shot.source"), img.source, { mono: true, compact: true }) : null,
          kvRow(tr("progress.shot.by"), [img.agent || "?", " · ", relTime(img.addedAt, serverNow()), " · ", sizeWords(img.bytes)], { compact: true }),
        ],
        actions: btn(tr("progress.doc.copyPath"), { icon: "copy", data: { pcopypath: img.path } }),
      };
    }),
    onAction: (el) => {
      const path = el.closest             ("[data-pcopypath]")?.dataset.pcopypath;
      if (path) void copyText(path).then((ok) => { toast(ok ? tr("ui.copied") : tr("ui.copyFailed"), !ok); });
    },
  });
}

/** The task page's images over the whole window, from the one clicked: what the page says about
 *  each and where its bytes come from. */
function openPageImage(t                 , doc                , images             , at        )       {
  if (!images[at]) return;
  openViewer({
    label: doc.title || doc.path,
    at,
    images: images.map((img, i)              => {
      // A figure's caption often opens with the image's own name: say it once, as the title.
      const rest = img.alt && img.caption.startsWith(img.alt) ? img.caption.slice(img.alt.length).trim() : img.caption;
      const title = img.alt || rest || tr("progress.pageImage.title", { i: String(i + 1) });
      const inline = inlineImage(img.src);
      return {
        src: img.src,
        alt: img.alt || title,
        title,
        // The page's own name on the bar; where it lives on disk is in the details.
        sub: doc.title || doc.path.split(/[\\/]/).pop() || doc.path,
        caption: rest && rest !== title ? rest : undefined,
        remote: !inline,
        facts: [
          inline
            ? kvRow(tr("progress.pageImage.file"), [inline.kind, " · ", sizeWords(inline.bytes), " · ", tr("progress.pageImage.inline")], { compact: true })
            : kvRow(tr("progress.pageImage.source"), img.src, { mono: true, compact: true }),
          kvRow(tr("progress.pageImage.page"), docWhere(t, doc), { mono: true, compact: true }),
        ],
      };
    }),
  });
}

/** A data: image's type and decoded size, read off its header and its length. */
function inlineImage(src        )                                         {
  const m = /^data:image\/([\w.+-]+)((?:;[^,;]*)*),/i.exec(src);
  if (!m) return null;
  const body = src.length - m[0].length;
  const base64 = /;base64/i.test(m[2] ?? "");
  const pad = base64 ? (src.endsWith("==") ? 2 : src.endsWith("=") ? 1 : 0) : 0;
  return { kind: (m[1] ?? "").replace(/\+xml$/i, "").toUpperCase(), bytes: base64 ? Math.floor(body * 3 / 4) - pad : body };
}

/** Where a document is on disk: a path its agent reported relative to the checkout, joined to it. */
function docWhere(t                 , doc                )         {
  if (/^(?:[A-Za-z]:[\\/]|[\\/]|~[\\/])/.test(doc.path) || !t.checkout) return doc.path;
  return t.checkout.replace(/[\\/]+$/, "") + "/" + doc.path.replace(/^\.[\\/]/, "");
}

function sizeWords(bytes        )         {
  return bytes >= 1024 * 1024 ? (bytes / 1048576).toFixed(1) + " MiB" : String(Math.max(1, Math.round(bytes / 1024))) + " KiB";
}

/** Git prints a worktree with forward slashes; the task keeps the path its agent reported. */
function samePath(a        , b        )          {
  const norm = (x        )         => x.replace(/\\/g, "/").replace(/\/+$/, "").toLowerCase();
  return norm(a) === norm(b);
}

function changeWord(letter        )         {
  switch (letter.charAt(0)) {
    case "A": return diffStatusWord("added");
    case "D": return diffStatusWord("deleted");
    case "M": return diffStatusWord("modified");
    case "R": return diffStatusWord("renamed");
    default: return letter;
  }
}

/** Where the commit is now, in words: the checkout git answered in, the branches that hold it,
 *  whether the checkout's HEAD does - or why only the kept copy answers. */
function whereNow(c                   , t                 )         {
  if (c.state === "missing") {
    return stepCallout("blocked", tr("progress.commit.missing"), [tr("progress.commit.missingHint"), " ",
      c.searched.map((p) => p.path + (p.present ? "" : " " + tr("progress.commit.absent"))).join(" · ")]);
  }
  if (c.state === "saved") {
    const like = c.similar ?? [];
    return stepCallout("quiet", tr("progress.commit.saved", { when: c.savedAt ? new Date(c.savedAt).toLocaleString() : "?" }), [
      tr("progress.commit.savedHint"),
      like.length ? [" ", tr("progress.commit.similar", { list: like.map((x) => x.short + " (" + new Date(x.dateMs).toLocaleDateString() + ")").join(", ") })] : null,
    ]);
  }
  const p = c.placement;
  const branches = p ? p.branches.map((b) => b.name + (b.worktree && !samePath(b.worktree, c.checkout ?? "") ? " → " + b.worktree : "")) : [];
  const more = p && p.branchesTotal > p.branches.length ? " " + tr("progress.commit.moreBranches", { n: String(p.branchesTotal - p.branches.length) }) : "";
  return commitWhereNode(
    c.state === "elsewhere"
      ? stepCallout("quiet", tr("progress.commit.elsewhere"), tr("progress.commit.elsewhereHint", { path: t.checkout || "?" }))
      : null,
    kvRow(tr("progress.commit.checkout"), c.checkout ?? "", { mono: true, compact: true }),
    p ? kvRow(tr("progress.commit.head"), p.inHead
      ? tr("progress.commit.inHead", { head: p.head })
      : tr("progress.commit.notInHead", { head: p.head }), { compact: true }) : null,
    p ? kvRow(tr("progress.commit.branches"), branches.length ? branches.join(", ") + more : tr("progress.commit.noBranch"), { mono: branches.length > 0, compact: true }) : null);
}

async function openCommit(s         , d                   , rev        )                {
  const t = d.task;
  const shell = (body        , c                    )                 => {
    const commit = c?.commit;
    const node = sheet({
      title: commit ? commit.subject : tr("progress.commit.title"),
      label: tr("progress.commit.title"),
      sub: (commit ? commit.short : rev) + " · " + t.id,
      wide: true,
      body,
      foot: [
        btn(tr("progress.commit.copyHash"), { icon: "copy", data: { pcopyhash: commit?.hash ?? rev } }),
        h("span", { class: "grow" }),
        closeBtn(),
      ],
    });
    node.onclick = (event            )       => {
      const el = targetEl(event);
      if (!el) return;
      const copy = el.closest             ("[data-pcopyhash]");
      if (copy) { void copyText(copy.dataset.pcopyhash || rev).then((ok) => { toast(ok ? tr("ui.copied") : tr("ui.copyFailed"), !ok); }); return; }
      const jump = el.closest             ("[data-pcjump]");
      if (jump) {
        const fold = Array.from(node.querySelectorAll                    (".diff-file")).find((x) => x.dataset.dpath === jump.dataset.pcjump);
        if (fold) { fold.open = true; fold.scrollIntoView({ block: "start" }); }
        return;
      }
      if (el.closest("[data-pclose]")) closeSheet();
    };
    return node;
  };
  const waiting = shell(hint(tr("progress.commit.loading")));
  showSheet(waiting);
  const got = await readJson(s, "/api/progress/" + encodeURIComponent(t.id) + "/commits/" + encodeURIComponent(rev));
  // Closed or replaced while git answered: the reply has no sheet to fill.
  if (!got || !waiting.isConnected) return;
  if (!got.ok) {
    showSheet(shell(hint(got.status === 404 && servedError(got.body, "") === "" ? tr("progress.commit.olderGateway") : servedError(got.body, tr("util.httpN", { n: got.status })), { bad: true })));
    return;
  }
  const c = got.body                     ;
  const commit = c.commit;
  const merge = commit && commit.parents.length > 1 ? tr("progress.commit.merge", { parents: commit.parents.map((x) => x.slice(0, 7)).join(", ") }) : null;
  showSheet(shell([
    whereNow(c, t),
    commit ? hint([commit.author, " · ", new Date(commit.dateMs).toLocaleString(), merge ? " · " + merge : null]) : null,
    commit && commit.body ? valueBlock({ label: tr("progress.commit.message"), text: commit.body }) : null,
    commit ? valueBlock({ label: trn(commit.files.length, "progress.commit.filesOne", "progress.commit.filesOther", { n: String(commit.files.length) }) },
      card(commit.files.map((f) => row({
        name: refLink(f.path, { code: true, data: { pcjump: f.path } }),
        cols: [
          tag(changeWord(f.status)),
          { v: f.additions == null ? tr("progress.commit.binary") : "+" + String(f.additions) + " −" + String(f.deletions), w: "s", mono: true },
        ],
      })))) : null,
    commit && commit.patch ? diffNode(commit.patch, { open: null }) : null,
    commit && commit.truncated ? hint(tr("progress.commit.truncated")) : null,
  ], c));
}

/** The meter's click: the step opened in the plan, brought into view and marked for a moment. */
function revealStep(s         , d                   , id        )       {
  const step = d.steps.find((x) => x.id === id);
  if (!step) return;
  const pane = $("pane");
  if (hasBody(d, step) && !open.has(id)) {
    const mark = taskMark(d.task, d.summary.current, serverNow());
    if (flowToggle(pane, id, stepBody(d, id, mark, serverNow()))) open.add(id);
  }
  const item = Array.from(pane.querySelectorAll             ("[data-fl-id]")).find((el) => el.dataset.flId === id && el.dataset.pstep != null);
  if (!item || !current(s)) return;
  item.scrollIntoView({ block: "start", behavior: matchMedia("(prefers-reduced-motion: reduce)").matches ? "auto" : "smooth" });
  delete item.dataset.flash;
  void item.offsetWidth;
  item.dataset.flash = "";
  item.addEventListener("animationend", () => { delete item.dataset.flash; }, { once: true });
  item.querySelector             (":scope > .fl-row > button.fl-sum")?.focus({ preventScroll: true });
}

function openMenu(s         , anchor             , d                   )       {
  const t = d.task;
  const put = (state                      ) => ()       => { void setState(s, t, state); };
  const page = savedPage(d);
  const items                         = [
    { label: tr("progress.menu.handoff"), icon: "eye", fn: ()       => { void openHandoff(s, t); } },
    { label: tr("progress.menu.export"), icon: "download", fn: ()       => { void exportHandoff(s, t.id); } },
    // The page as its agent wrote it: where the file is and its source, not only its rendering.
    page ? { label: tr("progress.menu.source", { kind: /\.html?$/i.test(page.path) ? "HTML" : "Markdown" }), icon: "file", fn: ()       => { void openDoc(s, t, page.path, "source"); } } : null,
    { sep: true },
    t.state === "active" ? { label: tr("progress.menu.pause"), icon: "pause", fn: put("paused") } : null,
    t.state === "paused" ? { label: tr("progress.menu.resume"), icon: "play", fn: put("active") } : null,
    t.state === "active" || t.state === "paused" ? { label: tr("progress.menu.done"), icon: "check", fn: put("done") } : null,
    t.state === "done" ? { label: tr("progress.menu.reopen"), icon: "rotate-cw", fn: put("active") } : null,
    t.state === "archived"
      // Put back where it can be read: finished when every step is, else paused until someone picks it up.
      ? { label: tr("progress.menu.restore"), icon: "undo", fn: put(d.summary.total > 0 && d.summary.done === d.summary.total ? "done" : "paused") }
      : { label: tr("progress.menu.archive"), icon: "folder", fn: put("archived") },
    { sep: true },
    { label: tr("progress.menu.delete"), icon: "trash", danger: true, fn: ()       => { void remove(s, t); } },
  ];
  popupMenu(anchor.getBoundingClientRect(), items.filter((x)                => x != null), { opener: anchor });
}

/* ------------------------------------------------------------------ navigation */

function hashTask()         {
  const raw = location.hash.replace(/^#\/?/, "");
  const q = raw.indexOf("?");
  return q < 0 ? "" : new URLSearchParams(raw.slice(q + 1)).get("task") || "";
}

/** Through the hash, so Back returns to the Overview and a link opens the task. */
function go(id        )       {
  const want = id ? "#progress?task=" + encodeURIComponent(id) : "#progress";
  if (location.hash !== want) location.hash = want;
  else if (active) select(active, id);
}

function select(s         , id        )       {
  if (id === sel && (id === "" || detail?.task.id === id)) return;
  sel = id;
  if (detail && detail.task.id !== id) detail = null;
  paint();
  if (id) void loadDetail(s, id).then(() => { if (current(s) && sel === id) paint(); });
}

function onClick(s         , event            )       {
  const el = targetEl(event);
  if (!el || !current(s)) return;
  const band = el.closest             ("[data-pband]");
  if (band) {
    const id = band.dataset.pband || "";
    if (folded.has(id)) folded.delete(id); else folded.add(id);
    saveFolded();
    const root = band.closest             ("[data-group]");
    root?.classList.toggle("collapsed", folded.has(id));
    band.setAttribute("aria-expanded", String(!folded.has(id)));
    return;
  }
  const pick = el.closest             ("[data-pgo]");
  if (pick) { go(pick.dataset.pgo || ""); return; }
  if (el.closest("[data-parchived]")) {
    showArchived = !showArchived;
    void load(s);
    return;
  }
  if (el.closest("[data-empty-action]")) { go(""); return; }
  const task = el.closest             ("[data-ptask]");
  if (task) { go(task.dataset.ptask || ""); return; }
  const d = detail;
  if (!d || d.task.id !== sel) return;
  if (el.closest("[data-pcopy]")) { void copyResume(s, d.task); return; }
  const more = el.closest             ("[data-pmore]");
  // The shell dismisses menus on a document click; the opening click belongs to this menu.
  if (more) { event.stopPropagation(); openMenu(s, more, d); return; }
  const doc = el.closest             ("[data-pdoc]");
  if (doc) { void openDoc(s, d.task, doc.dataset.pdoc || ""); return; }
  if (el.closest("[data-plogall]")) { logAll = true; paint(); return; }
  const seg = el.closest             ("[data-meter-step]");
  if (seg) { revealStep(s, d, seg.dataset.meterStep || ""); return; }
  const shot = el.closest             ("[data-pshot]");
  if (shot) { openShot(d, shot.dataset.pshot || ""); return; }
  const commit = el.closest             ("[data-pcommit]");
  if (commit) { void openCommit(s, d, commit.dataset.pcommit || ""); return; }
  // A step's or a report's line opens it in place (a leaf's line claims no expanded state, so it
  // never matches); a click inside the opened body does not.
  const sum = el.closest             ("button[aria-expanded]");
  if (!sum) return;
  const step = sum.closest             ("[data-fl-id]");
  if (step && step.dataset.pstep != null) {
    const id = step.dataset.flId || "";
    const mark = taskMark(d.task, d.summary.current, serverNow());
    const now = flowToggle($("pane"), id, open.has(id) ? undefined : stepBody(d, id, mark, serverNow()));
    if (now) open.add(id); else open.delete(id);
    return;
  }
  const rep = sum.closest             ("[data-tl-id]");
  if (rep && rep.dataset.preport != null) {
    const id = rep.dataset.tlId || "";
    const r = d.reports.find((x) => String(x.seq) === id);
    const now = timelineToggle($("pane"), id, openReports.has(id) || !r ? undefined : reportBody(r));
    if (now) openReports.add(id); else openReports.delete(id);
  }
}

/* ------------------------------------------------------------------ the page module */

export async function mount(options                           = {})                {
  unmount();
  if (options.signal?.aborted) return;
  const s          = { controller: new AbortController(), stopBus: () => {}, read: null, detach: () => {} };
  active = s;
  sel = hashTask();
  const abort = ()       => { if (active === s) unmount(); };
  const onHash = ()       => {
    if (!current(s) || !/^#\/?progress(\?|$)/.test(location.hash)) return;
    select(s, hashTask());
  };
  options.signal?.addEventListener("abort", abort, { once: true });
  window.addEventListener("hashchange", onHash);
  s.detach = () => {
    options.signal?.removeEventListener("abort", abort);
    window.removeEventListener("hashchange", onHash);
  };
  const read = coalescedRead(() => load(s));
  s.read = read;
  s.stopBus = busOn({ module: Module.PROGRESS, sub: ProgressSub.TASK, key: "" }, ProgressTaskId.PROGRESS_TASK_CHANGED, NoticeSchema, () => { read.push(); });
  $("pane").onclick = (event            )       => { onClick(s, event); };
  framePane();
  await load(s);
}

export async function refresh()                {
  if (active) await load(active);
}

/** The ages, reworded from the timestamps already held; a repaint only when a task crossed the
 *  quiet line. No request (SPEC §progress.panel). */
export function clock()       {
  if (!list || !active) return;
  const now = serverNow();
  if (marksNow(now) !== paintedMarks) { paint(); return; }
  for (const node of Array.from(document.querySelectorAll             ("#pane [data-pat]"))) {
    const text = agoText(Number(node.dataset.pat), now, node.dataset.patkey, node.dataset.patmode || "rel");
    if (node.textContent !== text) node.textContent = text;
  }
}

export function countText()         {
  if (!list) return "";
  const now = serverNow();
  const live = list.tasks.filter((r) => r.state === "active" || r.state === "paused");
  const needs = live.filter((r) => r.state === "active" && needsYou(taskMark(r, r.current, now))).length;
  return tr("progress.count", { open: String(live.length), needs: String(needs) });
}

export function unmount()       {
  const s = active;
  active = null;
  if (s) {
    s.controller.abort();
    s.detach();
    s.stopBus();
    s.read?.stop();
  }
  const pane = document.getElementById("pane");
  if (pane) {
    pane.onclick = null;
    pane.classList.remove("full");
  }
  list = null;
  detail = null;
  pageBody = null;
  pageFailed = false;
  missing = "";
  sel = "";
  open.clear();
  openFor = "";
  openedCurrent = "";
  openReports.clear();
  logAll = false;
  paintedSel = null;
  paintedMarks = "";
  busy = false;
}
