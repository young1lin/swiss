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

/* The gallery's scenes (SPEC §panel.ui): whole pages drawn from the library and nothing
 * else. A new design is a new scene here - composed from ui/, reviewed at
 * /admin/ui.html#scene-<id> in both themes, both languages and both widths - and only then
 * built into a page. The rules (test/ui-gallery.test.ts, G6):
 *
 *   - calls into ./ui/index.js, ./h.js and ./i18n.js only: no api, no state, no views;
 *   - no style, and no class that base.css or ui.css does not define - a scene that needs a
 *     shape the library lacks is the signal to add it to the library first;
 *   - the data is made up (no real host, database or server names), and every word a reader
 *     sees goes through tr() so the Chinese pass reads Chinese.
 *
 * Each scene returns the shell's body - a .shell holding a pane, and for the resource page the
 * source list beside it - so it renders exactly where a real page would. */
import type { HChild } from "./h.js";
import { h } from "./h.js";
import { tk, tr, trn } from "./i18n.js";
import {
  actionBtn, btn, card, decodeStrings, dot, emptyNode, filterInput, groupNode, iconBtn, iconNode, inlineForm, jsonCodeNode, moreBtn,
  pageFoot, pager, pane, paneHead, pickPanel, pickerRow, portChip, resHead, row, section, seg, setActionBusy, sideRow, sw, tag, timeline, timelineMeta, valueBlock,
  flow, flowIO, flowToggle, formFold, speaker, transcript, transcriptText, resultTable, resultChart,
  docHead, htmlPage, kvRow, markdownNode, reading, relTime, stepCallout, stepMark, stepMeter, stepTrack, stepWord, workspace, wsHead, wsScroll, wsSide,
} from "./ui/index.js";
import type { FlowStep, StepState, TimelineItem } from "./ui/index.js";

export interface Scene {
  id: string;
  /** The tab's word, a gallery.* key. */
  titleKey: string;
  /** The library functions the scene draws with - the gallery's coverage ledger (G6). */
  uses: string[];
  build: (now: number) => HTMLElement;
}

const MIN = 60 * 1000;

/* --- made-up data ---------------------------------------------------------------------------- */

const GROUPS = ["default", "staging"];

const TOKENS = [
  { group: "default", name: "ci-runner", key: "swk_…3f9a", age: 3 },
  { group: "default", name: "grafana", key: "swk_…c07e", age: 12 },
  { group: "staging", name: "load-test", key: "swk_…91d2", age: 40, revoked: true },
];

const SERVERS = [
  { group: "default", name: "orders-db", glyph: "pg", state: "up" as const },
  { group: "default", name: "cache", glyph: "redis", state: "up" as const },
  { group: "default", name: "docs-search", glyph: "globe", state: "idle" as const },
  { group: "tools", name: "design-files", glyph: "figma", state: "error" as const },
];

function calls(now: number): TimelineItem[] {
  return [
    { id: "c1", at: now - 2 * MIN, title: "query_orders", arg: '{"status":"open","limit":20}', ms: 38, same: "q-open" },
    { id: "c2", at: now - 3 * MIN, title: "query_orders", arg: '{"status":"open","limit":20}', ms: 41, same: "q-open" },
    { id: "c3", at: now - 4 * MIN, title: "query_orders", arg: '{"status":"open","limit":20}', ms: 36, same: "q-open" },
    { id: "c4", at: now - 9 * MIN, title: "list_tables", arg: "{}", ms: 1840 },
    { id: "c5", at: now - 26 * 60 * MIN, title: "query_orders", arg: '{"status":"lost"}', ms: 12,
      status: { text: tr("gallery.s.error"), tone: "bad" } },
  ];
}

function traffic(now: number): TimelineItem[] {
  return [
    { id: "e1", at: now - 1 * MIN, title: "orders-db · query_orders", arg: '{"limit":5}', who: "claude-code", ms: 44 },
    { id: "e2", at: now - 5 * MIN, title: "cache · get", arg: '{"key":"session:42"}', who: "cursor", ms: 3, same: "get-42" },
    { id: "e3", at: now - 6 * MIN, title: "cache · get", arg: '{"key":"session:42"}', who: "cursor", ms: 2, same: "get-42" },
    { id: "e4", at: now - 30 * MIN, title: "design-files · export", arg: '{"frame":"hero"}', who: "claude-code", ms: 2400,
      status: { text: tr("gallery.s.timeout"), tone: "bad" } },
    { id: "e5", at: now - 25 * 60 * MIN, title: "docs-search · search", arg: '{"q":"retry policy"}', who: "cursor", ms: 820 },
    { id: "e6", at: now - 50 * 60 * MIN, title: "orders-db · list_tables", arg: "{}", who: "claude-code", ms: 96 },
  ];
}

/** An expanded call's body, as Logs draws it (SPEC §panel.pages): the meta the row left out, then
 *  the arguments (short: one line) and the reply, each with one Copy and a ⋯. */
function callBody(it: TimelineItem): HChild {
  const reply = { rows: [{ id: 1042, status: "open", total: "18.40" }], more: false, note: '{"cached":true}' };
  const tools = (): HChild[] => [iconBtn("copy", tr("gallery.s.copy"), { ghost: true }), moreBtn(tr("gallery.s.blockMore"))];
  return [
    timelineMeta([tr("gallery.s.viaMcp"), it.who ? tr("gallery.s.client", { who: it.who }) : null, tr("gallery.s.reply", { n: 118 })]),
    valueBlock({ label: tr("gallery.s.arguments"), tools: tools() }, jsonCodeNode(decodeStrings(JSON.parse(it.arg || "{}")), false, { oneLine: true }).node),
    valueBlock({ label: tr("gallery.s.result"), tools: tools() }, jsonCodeNode(decodeStrings(reply), false, { oneLine: true }).node),
  ];
}

/* --- the scenes ------------------------------------------------------------------------------- */

/** A content page (SPEC §panel.nav, the Content template): the pinned head, the inline create form, two groups of rows,
 *  the foot - the Tokens page's shape. */
function content(): HTMLElement {
  const groups = GROUPS.map((g) => {
    const members = TOKENS.filter((t) => t.group === g);
    return groupNode({
      name: g, count: members.length, density: "page",
      addTitle: tr("gallery.s.newIn", { g }), moreTitle: tr("gallery.s.groupActions"),
    }, members.map((t) => row({
      name: t.name,
      sub: [h("code", null, t.key), " · ", tr("gallery.s.createdDaysAgo", { n: t.age })],
      muted: !!t.revoked,
      cols: t.revoked ? [tag(tr("gallery.s.revoked"))] : [],
      primary: t.revoked ? undefined : actionBtn("copy", tr("gallery.s.copy"), { ghost: true }),
      more: moreBtn(tr("gallery.s.moreFor", { name: t.name })),
    }))).root;
  });
  return h("div", { class: "shell" },
    pane({ wide: true },
      paneHead({
        desc: tr("gallery.s.tokensDesc"),
        actions: [iconBtn("folder-plus", tr("gallery.s.newGroup"))],
      }),
      inlineForm(
        h("input", { placeholder: tr("gallery.s.tokenLabel"), aria: { label: tr("gallery.s.tokenLabel") } }),
        h("select", { aria: { label: tr("gallery.s.group") } },
          GROUPS.map((g) => h("option", { value: g }, g))),
        btn(tr("gallery.s.create"), { kind: "primary" })),
      groups,
      pageFoot({ note: tr("gallery.s.tokensFoot"), rev: "rev 14" })));
}

/** A resource page (SPEC §panel.nav, the Resource template): the source list, and the selected resource's pinned head,
 *  its sections as a seg, and its log as the event list with one call open. */
function resource(now: number): HTMLElement {
  const stateWord: Record<string, string> = {
    up: tr("gallery.s.up"), idle: tr("gallery.s.idle"), error: tr("gallery.s.error"),
  };
  const bands = ["default", "tools"].map((g) => {
    const members = SERVERS.filter((s) => s.group === g);
    return groupNode({
      name: g, count: members.length, density: "side",
      addTitle: tr("gallery.s.newIn", { g }), moreTitle: tr("gallery.s.groupActions"),
    }, members.map((s) => sideRow({
      name: s.name, lead: dot(s.state, stateWord[s.state]), tail: iconNode(s.glyph, s.glyph),
      selected: s.name === "orders-db", data: { name: s.name },
    }))).root;
  });
  return h("div", { class: "shell" },
    h("aside", { class: "sidebar" },
      h("div", { class: "side-head" },
        h("input", { type: "search", placeholder: tr("gallery.s.search"), aria: { label: tr("gallery.s.search") } }),
        iconBtn("folder-plus", tr("gallery.s.newGroup"))),
      h("nav", { class: "side-list", role: "listbox", aria: { label: tr("gallery.s.servers") } }, bands)),
    pane({ wide: true },
      ...resHead({
        title: "orders-db",
        desc: tr("gallery.s.ordersDesc"),
        sub: [dot("up", stateWord.up), h("code", null, "/mcp/orders-db"), "·", stateWord.up + " · pg · 38 ms"],
        actions: [btn(tr("gallery.s.disable")), moreBtn(tr("gallery.s.moreFor", { name: "orders-db" }))],
        nav: seg([
          { id: "tools", label: tr("gallery.s.tools"), n: 4 },
          { id: "resources", label: tr("gallery.s.resources") },
          { id: "run", label: tr("gallery.s.run") },
          { id: "config", label: tr("gallery.s.config") },
          { id: "logs", label: tr("gallery.s.logs") },
        ], "logs", { label: tr("gallery.s.sections") }),
      }),
      section({
        cap: tr("gallery.s.toolCalls"),
        tools: [filterInput({ placeholder: tr("gallery.s.searchCalls"), label: tr("gallery.s.searchCalls") }), moreBtn(tr("gallery.s.logActions"))],
      },
      timeline(calls(now), { now, open: new Set(["c1"]), body: callBody }),
      pager({ label: tr("gallery.s.pages"), status: tr("gallery.s.pageN", { n: 1 }), prev: btn(tr("gallery.s.newer"), { disabled: true }), next: btn(tr("gallery.s.older")) })),
      section({ cap: tr("gallery.s.childProcess") },
        card(row({ lead: dot("up", stateWord.up), name: "postgres-mcp", sub: h("code", null, "npx -y @example/postgres-mcp"),
          toggle: sw(true, tr("gallery.s.enabled")) })))));
}

/** An event page: the event list across three days, with a folded run, several clients (so the
 *  who column earns its place) and a failure as a red tag on an ordinary row. */
function events(now: number): HTMLElement {
  return h("div", { class: "shell" },
    pane({ wide: true },
      paneHead({ desc: tr("traffic.desc"), sub: tr("traffic.nInteractions.other", { n: "6" }), actions: [
        seg([{ id: "actions", label: tr("traffic.actions") }, { id: "all", label: tr("traffic.everything") }], "actions", { label: tr("traffic.show") }),
        h("select", { aria: { label: tr("traffic.filterClient") } },
          h("option", { value: "" }, tr("traffic.allClients")),
          h("option", { value: "claude-code" }, tr("traffic.clientCount", { client: "claude-code", n: "3" })),
          h("option", { value: "cursor" }, tr("traffic.clientCount", { client: "cursor", n: "3" }))),
        moreBtn(tr("traffic.moreActivityActions")),
      ] }),
      timeline(traffic(now), { now, body: callBody })));
}

/** Process is two inventories with different lifetimes, not a task manager. The
 *  metadata strip leaves room for every port and the one natural row verb. */
function processPage(): HTMLElement {
  const app = (name: string, state: "up" | "down" | "starting", word: string, ports: number[], click: "start" | "stop", disabled = false): HTMLElement => row({
    lead: dot(state, word), name,
    cols: [tag(word)],
    meta: [
      ...ports.map((p, i) => portChip(String(p), { tone: state === "down" && i ? "down" : "up", title: tr("process.port.up", { port: String(p) }) })),
      h("code", null, tr("process.pid", { pid: "4242" })),
      tr("process.uptime", { up: "12m" }),
      tag(tr("process.mark.autostart")),
    ],
    primary: actionBtn(click, tr(click === "stop" ? "process.action.stop" : "process.action.start"), {
      title: tr(click === "stop" ? "process.action.stopHint" : "process.action.startHint"), disabled,
    }),
    secondary: iconBtn("file", tr("process.logs.forApp", { name }), { ghost: true }),
    more: moreBtn(tr("process.actionsFor", { name })),
  });
  const children = groupNode({ name: "mcp", count: 1, density: "page" }, row({
    name: "design-tools", sub: tr("process.childKind.mcp"),
    meta: [h("code", null, tr("process.pid", { pid: "4243" })), tr("process.uptime", { up: "3m" }), tr("process.memMb", { n: "24" })],
    primary: actionBtn("stop", tr("process.action.stopChild")),
  }));
  children.toggle.onclick = () => {
    const folded = children.root.classList.toggle("collapsed");
    children.toggle.setAttribute("aria-expanded", String(!folded));
  };
  const pick = pickPanel(tr("gallery.s.pickPath"), tr("gallery.s.pickGo"), tr("gallery.s.pickUp"));
  pick.root.hidden = false;
  pick.path.value = "C:/Users/Developer/workspaces/local-services/example-with-a-long-project-name/build/bin";
  pick.list.append(pickerRow("dir", "bin", false), pickerRow("exe", "demo.exe", true), pickerRow("other", "readme.txt", false));
  return h("div", { class: "shell" }, pane({},
    paneHead({ desc: tr("process.desc"), sub: tr("process.gatewayLine", { pid: "4241", up: "1h", mem: "18" }), actions: [actionBtn("new", tr("process.addApp"))] }),
    section({ cap: tr("process.appsCap"), note: tr("process.appsNote") }, card(
      app("telemetry-demo", "up", tr("process.status.running"), [14317, 14318, 18899], "stop"),
      app("edge-relay-with-sixteen-listeners", "down", tr("process.status.partial"), Array.from({ length: 16 }, (_, i) => 18400 + i), "stop"),
      app("starting-demo", "starting", tr("process.busy.start"), [], "start", true))),
    section({ cap: tr("process.childrenCap"), note: tr("process.childrenNote") }, children.root),
    section({ cap: tr("gallery.s.pickPath") }, pick.root)));
}

/** An empty page: the one "nothing here" shape, with the action that fills it. */
function empty(): HTMLElement {
  return h("div", { class: "shell" },
    pane({},
      emptyNode({ icon: "plug", title: tr("gallery.s.emptyTitle"), hint: tr("gallery.s.emptyHint"), action: tr("gallery.s.emptyAction") })));
}

/** A dialogue keeps the request at the right and the work beneath one disclosure at the left. */
function conversation(): HTMLElement {
  const work = flow([{ id: "read", title: "read", lead: "file", mono: true, summary: "notes.md", meta: "35 ms" }], {
    eager: true, body: () => flowIO([
      { label: tr("llm.history.arguments"), body: transcriptText('{"path":"notes.md"}', { mono: true }) },
      { label: tr("llm.history.result"), body: transcriptText(tr("gallery.s.tSystem")) },
    ]),
  });
  work.onclick = (e): void => { if ((e.target as Element).closest(".fl-sum")) flowToggle(work, "read"); };
  return h("div", { class: "shell" }, pane({}, transcript([
    { side: "user", role: speaker("user"), text: tr("gallery.s.tUser") },
    { role: speaker("assistant"), code: [formFold({ summary: tr("llm.test.worked") }, work)] },
    { role: tr("gallery.s.roleFinal"), text: tr("gallery.s.tFinal"), markdown: true },
    { side: "user", role: speaker("user"), text: tr("gallery.s.tUser") },
    { role: speaker("assistant"), text: tr("gallery.s.tFinal"), markdown: true },
  ])));
}

/** The desktop's first resource page has useful entry points without a selected server. */
function desktopOverview(): HTMLElement {
  return h("div", { class: "shell" }, pane({},
    paneHead({ title: tr("desktop.workspace"), desc: tr("desktop.workspaceHint"), actions: [actionBtn("new", tr("pane.addMcp"))] }),
    section({ cap: tr("desktop.servers") }, card(...SERVERS.map(server => row({
      name: server.name, sub: server.glyph, lead: dot(server.state, server.state), primary: btn(tr("desktop.open")),
    }))))));
}

/** A resource list with many rows running at once. Every row's one action is its Stop, so the
 *  square is the only action colour a row carries (SPEC §panel.design rules 2 and 4): fourteen of them read
 *  as a quiet column, not fourteen red buttons. Three rows are what a list meets in practice: one is
 *  in flight (its square greys, the dot and the word say the wait), one stop failed and is back as a
 *  Stop beside a failure tag, and one cannot be stopped from here (greyed, the reason in its tooltip). */
function runningPage(): HTMLElement {
  const BUSY = 10, FAILED = 11, UNSTOPPABLE = 12;
  const names = ["telemetry-demo", "orders-db-replica", "cache-warmer", "docs-search", "build-agent-01",
    "build-agent-02", "etl-nightly", "report-renderer", "mail-relay", "queue-worker-a", "queue-worker-b",
    "feature-flags", "pdf-export", "search-indexer"];
  const idle = { label: tr("process.action.stop"), title: tr("process.action.stopHint") };
  const rows = names.map((name, i) => {
    const stop = actionBtn("stop", idle.label, {
      title: i === UNSTOPPABLE ? tr("gallery.running.unstoppable") : idle.title,
      disabled: i === UNSTOPPABLE,
    });
    if (i === BUSY) setActionBusy(stop, "stop", idle, tr("process.busy.stop"));
    return row({
      lead: i === BUSY ? dot("stopping", tr("process.busy.stop")) : dot("up", tr("process.status.running")),
      name,
      cols: i === FAILED ? [tag(tr("gallery.running.failed"), { tone: "bad" })] : undefined,
      meta: [h("code", null, tr("process.pid", { pid: String(4100 + i) })), tr("process.uptime", { up: `${3 + i * 4}m` })],
      primary: stop,
      more: moreBtn(tr("process.actionsFor", { name })),
    });
  });
  return h("div", { class: "shell" }, pane({},
    paneHead({ desc: tr("gallery.running.desc"), actions: [moreBtn(tr("gallery.s.trafficActions"))] }),
    section({ cap: tr("gallery.running.cap") }, card(...rows))));
}

/* --- the Progress page (SPEC §progress.panel) ------------------------------------------------ */

/** One made-up task: its project, the mark the side and the Overview show, its steps' states
 *  (a quiet task's step reads quiet), what it last said, minutes since that report. */
interface PgTask {
  id: string;
  project: string;
  title: string;
  mark: StepState;
  state: "active" | "paused" | "done";
  steps: StepState[];
  said?: string;
  ago: number;
}

const PG_TASKS: PgTask[] = [
  { id: "t-3", project: "atlas", title: tk("gallery.pg.t3"), mark: "blocked", state: "active", steps: ["done", "active", "todo"], said: tk("gallery.pg.held"), ago: 4 },
  { id: "t-4", project: "orchard", title: tk("gallery.pg.t4"), mark: "quiet", state: "active", steps: ["done", "done", "quiet", "todo"], said: tk("gallery.pg.t4now"), ago: 47 },
  { id: "t-6", project: "atlas", title: tk("gallery.pg.t6"), mark: "active", state: "active", steps: ["active", "todo"], said: tk("gallery.pg.t6now"), ago: 2 },
  { id: "t-5", project: "nimbus", title: tk("gallery.pg.t5"), mark: "todo", state: "paused", steps: ["done", "todo"], ago: 180 },
  { id: "t-2", project: "orchard", title: tk("gallery.pg.t2"), mark: "done", state: "done", steps: ["done", "done"], ago: 5 },
];

function pgMin(n: number): string {
  return trn(n, "ui.min.one", "ui.min.other", { n: String(n) });
}

/** The side: the Overview with its needs-you count, then a band per project, open work first. */
function pgSide(selected: string): HTMLElement {
  const bands = ["atlas", "orchard", "nimbus"].map((p) => {
    const members = PG_TASKS.filter((t) => t.project === p);
    return groupNode({ name: p, count: members.length, density: "side" }, ...members.map((t) => sideRow({
      name: tr(t.title),
      lead: stepMark(t.mark, null),
      tail: String(t.steps.filter((s) => s === "done").length) + "/" + String(t.steps.length),
      selected: t.id === selected,
      data: { pgo: t.id },
    }))).root;
  });
  return wsSide({ cap: tr("progress.side"), overlay: true, tools: [iconBtn("folder", tr("progress.showArchived"), { ghost: true })] },
    sideRow({ name: tr("progress.overview"), lead: iconNode("gauge"), badge: tag("2", { tone: "warn" }), selected: selected === "", data: { pgo: "" } }),
    ...bands);
}

/** One Overview line: it leads to its task, so where the task stands rides in the meta. */
function pgLine(t: PgTask, now: number): FlowStep {
  const n = t.steps.length;
  const at = t.steps.findIndex((s) => s !== "done");
  const where = t.state === "done"
    ? trn(n, "progress.stepsOne", "progress.stepsOther", { n: String(n) })
    : tr("progress.stepOf", { i: String(at < 0 ? n : at + 1), n: String(n) });
  const quiet = t.mark === "quiet" ? tr("progress.state.quiet", { d: pgMin(t.ago) }) : "";
  return {
    id: t.id,
    lead: stepMark(t.mark, quiet || undefined),
    title: tr(t.title),
    summary: t.said ? tr(t.said) : "",
    status: t.mark === "blocked" ? { text: stepWord("blocked"), tone: "warn" } : undefined,
    meta: [
      quiet ? tag(quiet) : null,
      h("span", null, t.project + " · " + where),
      stepMeter(t.steps.map((state) => ({ state })), { compact: true }),
      relTime(now - t.ago * MIN, now),
    ],
    live: t.mark === "active",
    leaf: true,
  };
}

/** The Overview: what needs the reader first (held up, or quiet past the line), then what is
 *  under way, paused, recently done. Counted steps, never a percentage. */
function progressOverview(now: number): HTMLElement {
  const part = (cap: string, ids: string[], noteText?: string): HTMLElement =>
    section({ cap: tr(cap, { n: String(ids.length) }), note: noteText },
      flow(PG_TASKS.filter((t) => ids.includes(t.id)).map((t) => pgLine(t, now))));
  return h("div", { class: "shell" }, pane({ full: true }, workspace(pgSide(""),
    wsHead({
      title: tr("progress.overview"),
      sub: [
        trn(4, "progress.openOne", "progress.openOther", { n: "4" }),
        trn(2, "progress.needsOne", "progress.needsOther", { n: "2" }),
        trn(1, "progress.doneTodayOne", "progress.doneTodayOther", { n: "1" }),
      ].join(" · "),
    }),
    wsScroll({ pad: true, overlay: true },
      part(tk("progress.cap.needs"), ["t-3", "t-4"], tr("progress.cap.needsNote", { d: pgMin(30) })),
      part(tk("progress.cap.under"), ["t-6"]),
      part(tk("progress.cap.paused"), ["t-5"]),
      part(tk("progress.cap.done"), ["t-2"])))));
}

/** One task: its head with the resume instruction, the track and the callout for what holds it
 *  up, the plan numbered and open where the work is, the documents it keeps, the record. */
function progressTask(now: number): HTMLElement {
  const held = tr("gallery.pg.held");
  const sub = (id: string, state: StepState, title: string, summary = ""): FlowStep => ({
    id, lead: stepMark(state), num: id, title: tr(title), summary, leaf: true,
    status: state === "blocked" ? { text: stepWord("blocked"), tone: "warn" } : undefined,
  });
  const plan = flow([
    { id: "1", lead: stepMark("done"), num: "1", title: tr("gallery.pg.longStep") },
    { id: "2", lead: stepMark("active"), num: "2", title: tr("gallery.pg.s2"), meta: tr("progress.step.started", { when: relTime(now - 160 * MIN, now) }), live: true },
    { id: "3", lead: stepMark("todo"), num: "3", title: tr("gallery.pg.s3"), leaf: true },
  ], {
    multiline: true, open: new Set(["2"]),
    body: (s) => s.id === "2"
      ? [
          flow([sub("2.1", "blocked", tk("gallery.pg.s21"), held), sub("2.2", "todo", tk("gallery.pg.s22"))], { multiline: true }),
          kvRow(tr("progress.kv.next"), tr("gallery.pg.next"), { compact: true }),
          kvRow(tr("progress.kv.caution"), tr("gallery.pg.caution"), { compact: true }),
          markdownNode(tr("gallery.pg.fullPlan")),
        ]
      : [kvRow(tr("progress.kv.result"), tr("gallery.pg.s1res")), kvRow(tr("progress.kv.commits"), "a1b2c3d", { mono: true })],
  });
  const record: TimelineItem[] = [
    { id: "8", at: now - 4 * MIN, title: "codex", arg: "2.1 " + stepWord("blocked") + ": " + held },
    { id: "7", at: now - 25 * MIN, title: "codex", arg: tr("progress.rep.now", { text: tr("gallery.pg.repNow") }) },
    { id: "6", at: now - 70 * MIN, title: "codex", arg: "2 " + stepWord("active") },
    { id: "5", at: now - 162 * MIN, title: "codex", arg: "1 " + stepWord("done") + ": " + tr("gallery.pg.s1res") },
    { id: "1", at: now - 180 * MIN, title: "codex", arg: trn(3, "progress.rep.startOne", "progress.rep.startOther", { n: "3" }) },
  ];
  return h("div", { class: "shell" }, pane({ full: true }, workspace(pgSide("t-3"),
    wsScroll({ pad: true, overlay: true }, reading(
      docHead({
        actionsAside: true,
        tags: [stepMark("blocked", null), h("span", null, stepWord("blocked"))],
        title: tr("gallery.pg.t3"),
        lede: markdownNode(tr("gallery.pg.goal")),
        meta: [h("code", null, "t-3"), "atlas", [tr("progress.branch"), " ", h("code", null, "feat/report-table")], "codex",
          tr("progress.started", { when: relTime(now - 180 * MIN, now) })],
        actions: [btn(tr("progress.copyResume"), { kind: "primary", icon: "copy" }), moreBtn(tr("progress.actions", { id: "t-3" }))],
      }),
      stepTrack([{ state: "done", title: tr("gallery.pg.s1") }, { state: "active", title: tr("gallery.pg.s2") }, { state: "todo", title: tr("gallery.pg.s3") }], [
        tr("progress.stepOf", { i: "2", n: "3" }),
        trn(1, "progress.fact.doneOne", "progress.fact.doneOther", { n: "1" }),
        tr("progress.fact.elapsed", { d: trn(3, "ui.hr.one", "ui.hr.other", { n: "3" }) }),
        tr("progress.fact.eta", { text: tr("gallery.pg.eta") }),
        tr("progress.fact.reported", { when: relTime(now - 4 * MIN, now) }),
      ], {
        label: tr("progress.cap.plan"),
        call: stepCallout("blocked", tr("progress.call.held", { why: held }),
          [tr("progress.call.heldBy", { agent: "codex", step: "2.1" }), " · ", relTime(now - 4 * MIN, now), ". ", tr("progress.call.heldDo")]),
      }),
      section({}, htmlPage('<!doctype html><html><style>body{margin:0;padding:20px;font:16px/1.6 system-ui;color:#243428;background:#f1f5ef}html[data-theme=dark] body{color:#d8e9da;background:#223026}h2{margin:0 0 8px;font-size:22px}summary{cursor:pointer}</style><h2>' + tr("gallery.pg.repNow") + '</h2><p>' + tr("gallery.pg.next") + '</p><details><summary>' + tr("progress.cap.record", { n: "1" }) + '</summary><p>' + tr("gallery.pg.s1res") + '</p></details></html>', { title: tr("progress.doc.page") })),
      section({ cap: tr("progress.cap.planN", {done: "1", n: "3"}) }, plan),
      section({ cap: tr("progress.cap.docs", { n: "1" }) }, card(row({
        lead: iconNode("file"),
        name: h("code", null, "docs/report-table.md"),
        sub: tr("gallery.pg.docTitle"),
        meta: [tag(tr("progress.doc.design")), tag(tr("progress.doc.changed"), { tone: "warn" }), tr("progress.doc.kept", { sha: "9f86d08" }), relTime(now - 180 * MIN, now)],
        primary: btn(tr("progress.doc.read"), { kind: "ghost" }),
      }))),
      section({ cap: tr("progress.cap.record", { n: "8" }) }, timeline(record, { now, dayHeads: true, showWho: false })))))));
}

export const SCENES: Scene[] = [
  { id: "analysis", titleKey: tk("analysis.result"), uses: ["pane", "paneHead", "section", "resultTable", "resultChart"], build: () => h("div", { class: "shell" }, pane({ wide: true },
    paneHead({ title: tr("analysis.result"), desc: tr("analysis.scope") }),
    section({ cap: tr("analysis.result") }, resultTable({ columns: ["customer_id", "orders"], rows: [{ customer_id: "C01", orders: 4 }, { customer_id: "C02", orders: 7 }],
      ids: ["r1:0", "r1:1"], selected: new Set(), label: tr("analysis.result"), selectLabel: row => tr("analysis.selectRow", { row }), onSelect: () => {} }),
      resultChart({ title: tr("analysis.chart"), kind: "bar", points: [{ label: "C01", value: 4 }, { label: "C02", value: 7 }] })))) },
  { id: "desktop-overview", titleKey: tk("gallery.scene.desktopOverview"), build: desktopOverview,
    uses: ["pane", "paneHead", "btn", "section", "card", "row", "dot"] },
  { id: "conversation", titleKey: tk("gallery.c.transcript"), build: conversation,
    uses: ["pane", "transcript", "transcriptText", "flow", "flowIO", "formFold"] },
  { id: "content", titleKey: tk("gallery.scene.content"), build: content,
    uses: ["pane", "paneHead", "iconBtn", "inlineForm", "btn", "groupNode", "row", "tag", "moreBtn", "pageFoot"] },
  { id: "resource", titleKey: tk("gallery.scene.resource"), build: resource,
    uses: ["sideRow", "dot", "iconNode", "groupNode", "pane", "paneBody", "resHead", "btn", "moreBtn", "seg", "section", "filterInput", "card", "timeline", "timelineMeta", "valueBlock", "jsonCodeNode", "pager", "row", "sw"] },
  { id: "event", titleKey: tk("gallery.scene.event"), build: events,
    uses: ["pane", "paneHead", "seg", "moreBtn", "timeline"] },
  { id: "empty", titleKey: tk("gallery.scene.empty"), build: empty,
    uses: ["pane", "emptyNode"] },
  { id: "process", titleKey: tk("gallery.scene.process"), build: processPage,
    uses: ["pane", "paneHead", "section", "card", "row", "dot", "tag", "actionBtn", "btn", "iconBtn", "moreBtn", "groupNode", "portChip", "pickPanel", "pickerRow"] },
  { id: "running", titleKey: tk("gallery.scene.running"), build: runningPage,
    uses: ["pane", "paneHead", "section", "card", "row", "dot", "tag", "actionBtn", "setActionBusy", "moreBtn"] },
  { id: "progress", titleKey: tk("gallery.scene.progress"), build: progressOverview,
    uses: ["pane", "workspace", "wsSide", "wsHead", "wsScroll", "sideRow", "groupNode", "iconBtn", "iconNode", "tag", "stepMark", "stepMeter", "flow", "section"] },
  { id: "progress-task", titleKey: tk("gallery.scene.progressTask"), build: progressTask,
    uses: ["pane", "workspace", "wsSide", "wsScroll", "sideRow", "groupNode", "docHead", "btn", "moreBtn", "stepMark", "stepTrack", "stepCallout", "flow", "reading", "htmlPage", "markdownNode", "kvRow", "section", "card", "row", "iconNode", "tag", "timeline"] },
];
