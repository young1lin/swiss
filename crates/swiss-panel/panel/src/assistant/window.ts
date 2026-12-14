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
   The assistant's window (SPEC §panel.assistant): a conversation with a swiss-assistant agent,
   inside the floating dock (dock.ts), over every page. The reader asks in their own words; the
   agent reads this gateway through the tools each module declares and asks before anything
   that changes it - each such call a card under its tool line (approval.ts).

   One conversation per agent, the server's open run (GET /api/llm/assistant/conversation)
   restored when the window first opens. A send streams over POST /api/llm/assistant/stream;
   words typed while it streams queue above the box, go one per turn after a clean answer, or
   are steered into the live answer (the Agents Test's steer routes). Stop cancels by run id
   and settles every card still open; New closes the run; Compact (/compact [focus] in the
   box, or Compact conversation in the context ring's card) condenses it into a checkpoint it
   carries on from; History lists the agent's conversations and carries one on
   (POST .../reopen).

   In the box: how calls are approved, Ask first or Full access (access.ts), which each send
   names. Under the box: the model and effort (model-pick.ts) and the account with its context
   ring (usage.ts), weighed by GET .../context, which also
   says which modules changed since the conversation froze its tools: a module turned on is a
   line saying a new conversation can use it, one turned off a line saying its tools answer
   module off.

   Each send names the page in front, and the agent's page calls (page_context, page_navigate,
   page_act) run here against it (page-tools.ts): a `page` frame, answered over the same calls
   route. Stop aborts one still running. The server appends the page to the words when it moved;
   a restored turn shows them without it.

   Nothing here is read before the window opens: the dock builds the pane when it first does.
   ================================================================================================ */
import { fill, h } from "../h.js";
import { locale, servedError, tr, trn, wireLabel } from "../i18n.js";
import { targetEl, toast } from "../util.js";
import {
  btn, chatAfterWrite, chatFollow, chatPane, chatQueue, chatStats, dot, emptyNode, flow, flowNest, fmtMs, formActions, formCap, formFold, hint,
  iconBtn, note, relTime, setIconBtn, transcript, transcriptTurn,
} from "../ui/index.js";
import type { ChatContext, ChatQueue, ChatQueued, ChatStats, ChatUsage, FlowStep, TranscriptTurn } from "../ui/index.js";
import { call, loadStatus, presetAgent } from "../views/llm-core.js";
import { conversationNode, firstLine, promptTurn, runHow, sourceLabel, toolIcon } from "../views/llm-history.js";
import type { LlmDialogue, LlmRunRow } from "../views/llm-history.js";
import { streamAsk } from "../views/llm-stream.js";
import { followAssistantMove } from "../port-follow.js";
import { activePage, pluginInventory } from "../page-registry.js";
import { modelPicker } from "../chat/model-pick.js";
import type { ModelOwn } from "../chat/model-pick.js";
import { TOKENS_A_KIB, accountFrom, contextLimitOf, noUsage, tallyFrame } from "../chat/usage.js";
import { approvalCard, placeCard, postDecision, secretCard, secretFrame } from "./approval.js";
import type { ApproveFrame, AskCard } from "./approval.js";
import { askSecret, secretDialogOpen, storePasted } from "./secret-dialog.js";
import { pageCall, withoutPageNote } from "./page-tools.js";
import { accessMenu, paintAccess, readAccess, withoutApprovalNote } from "./access.js";

const PICK_KEY = "swiss.assistant.agent";
const ASK_MAX = 20_000;
const COMPACT_RE = /^\/compact(?:\s+([\s\S]*))?$/;

/** One conversation: the window's, with one agent. */
interface Talk {
  agent: string;
  /** The server's open run this column speaks in (null: none yet). */
  runId: number | null;
  /** Bumped by Stop, New and Continue: a frame of an older send paints nothing. */
  gen: number;
  live: boolean;
  compacting: boolean;
  stopping: boolean;
  /** A send has painted here: the opening restore is retired whole. */
  asked: boolean;
  restoring: boolean;
  restored: boolean;
  controller: AbortController | null;
  /** The column, kept across repaints. */
  out: HTMLElement;
  named: boolean;
  queue: ChatQueue;
  waiting: boolean;
  /** The History in place of the column while the reader looks there (null: the column). */
  hist: HTMLElement | null;
  lang: string;
  usage: ChatUsage;
  perByte: number | null;
  used: number | null;
  /** What changed since the conversation froze its tools (the context route's word). */
  facts: { missing: string[]; off: string[]; changed: number };
  /** The asks the live send painted, settled when it ends. */
  cards: AskCard[];
}

const talks = new Map<string, Talk>();
let agents: string[] | null = null;
let agentsWhy = "";
let agentsLoading = false;
const picker = modelPicker("swiss.assistant.model.");
let stats: ChatStats | null = null;
/** Whether the dock shows the window: a closed window paints nothing and reads nothing. */
let shown = false;
/** The dock's fold, for the head's button. */
let foldWindow: (() => void) | null = null;

function byId<T extends HTMLElement = HTMLElement>(id: string): T | null {
  return document.getElementById(id) as T | null;
}

function talkOf(agent: string): Talk {
  let t = talks.get(agent);
  if (!t) {
    const queue = chatQueue({
      max: ASK_MAX,
      onSteer: (q: ChatQueued): void => { steerNow(talk, q); },
      onDelete: (q: ChatQueued): void => {
        if (q.steered && talk.live && talk.named && talk.runId != null) void call("POST", "/api/llm/agents/test/steer/withdraw", { runId: talk.runId, id: q.id });
      },
      onEdited: (): void => {
        if (talk.waiting && !talk.live) { talk.waiting = false; sendNext(talk); }
      },
    });
    const talk: Talk = {
      agent, runId: null, gen: 0, live: false, compacting: false, stopping: false, asked: false, restoring: false, restored: false,
      controller: null, out: h("div"), named: false, queue, waiting: false, hist: null, lang: locale(), usage: noUsage(), perByte: null,
      used: null, facts: { missing: [], off: [], changed: 0 }, cards: [],
    };
    t = talk;
    talks.set(agent, t);
  }
  return t;
}

function readPick(): string {
  try { return localStorage.getItem(PICK_KEY) || ""; } catch { return ""; }
}

function writePick(name: string): void {
  try { localStorage.setItem(PICK_KEY, name); } catch { /* the pick holds for this page */ }
}

/** The agent the window speaks with: the reader's pick while it is still an assistant, else the first. */
function picked(): string | null {
  if (!agents || !agents.length) return null;
  const mine = readPick();
  return agents.includes(mine) ? mine : agents[0];
}

/** A module's name as the inventory gives it, else its id. */
function moduleLabel(id: string): string {
  const row = pluginInventory()?.plugins.find((p) => p.id === id);
  return tr(wireLabel(row?.label || id));
}

function inFront(talk: Talk): boolean {
  return shown && picked() === talk.agent && !!byId("asPane");
}

function front(): Talk | null {
  const agent = picked();
  return agent ? talkOf(agent) : null;
}

function paintStats(talk: Talk): void {
  if (!stats || !inFront(talk)) return;
  const u = talk.usage;
  const context: ChatContext | null = u.context && {
    ...u.context,
    limit: contextLimitOf(u.context.cap, picker.window(talk.agent)),
    used: talk.used ?? undefined,
    perByte: talk.perByte ?? TOKENS_A_KIB / 1024,
  };
  stats.set({ ...u, context });
}

function tally(talk: Talk, p: Record<string, unknown>, carries = true): void {
  tallyFrame(talk, p, carries);
  paintStats(talk);
}

/** The lines over the box: what changed since the conversation froze its tools. A new
 *  conversation has frozen nothing, so it shows none. */
function paintModules(talk: Talk): void {
  const slot = byId("asModules");
  if (!slot || !inFront(talk)) return;
  if (talk.runId == null || talk.hist) { fill(slot); return; }
  const f = talk.facts;
  fill(slot,
    ...f.missing.map((m) => hint(tr("assistant.modules.on", { module: moduleLabel(m) }))),
    ...f.off.map((m) => hint(tr("assistant.modules.off", { module: moduleLabel(m) }))),
    f.changed > 0 ? hint(trn(f.changed, "assistant.modules.changed.one", "assistant.modules.changed.other")) : null);
}

function strings(v: unknown): string[] {
  return Array.isArray(v) ? v.filter((x): x is string => typeof x === "string") : [];
}

interface ContextReply extends Partial<ChatContext> {
  missing?: unknown;
  off?: unknown;
  changed?: unknown;
}

/** How full the next request starts and what changed since the tools froze, as the server
 *  weighs it: after a send, for a conversation restored or carried on, and when a module
 *  turns on or off. */
async function weigh(talk: Talk, prompt = 0): Promise<void> {
  const id = talk.runId, gen = talk.gen;
  const r = await call<ContextReply>("GET", "/api/llm/assistant/context?agent=" + encodeURIComponent(talk.agent) + (id == null ? "" : "&runId=" + id));
  const c = r.data;
  if (!c || typeof c.bytes !== "number" || typeof c.cap !== "number" || talk.runId !== id || talk.gen !== gen || talk.live) return;
  if (talk.perByte == null && prompt > 0 && c.bytes > 0) talk.perByte = prompt / c.bytes;
  talk.usage.context = { bytes: c.bytes, cap: c.cap, system: c.system || 0, tools: c.tools || 0 };
  talk.facts = id == null ? { missing: [], off: [], changed: 0 } : { missing: strings(c.missing), off: strings(c.off), changed: strings(c.changed).length };
  paintStats(talk);
  paintModules(talk);
}

function account(talk: Talk, d: LlmDialogue): void {
  const prompt = accountFrom(talk, d);
  paintStats(talk);
  void weigh(talk, prompt);
}

function noAgentNode(): HTMLElement {
  const node = emptyNode({ icon: "sparkles", title: tr("assistant.noAgentTitle"), hint: tr("assistant.noAgent"), action: tr("assistant.make") });
  node.id = "asNone";
  const make = node.querySelector<HTMLButtonElement>("[data-empty-action]");
  if (make) {
    make.onclick = (): void => {
      presetAgent({ runtime: "swiss-assistant", name: "assistant" });
      location.hash = "#llm-agents";
      foldWindow?.();
    };
  }
  return node;
}

function stopsReply(talk: Talk | null): boolean {
  if (!talk || !talk.live) return false;
  if (talk.compacting) return true;
  const ask = byId<HTMLTextAreaElement>("asAsk");
  return !ask || ask.value.trim() === "";
}

function controls(talk: Talk | null): void {
  const send = byId<HTMLButtonElement>("asSend");
  const fresh = byId<HTMLButtonElement>("asNew");
  const history = byId<HTMLButtonElement>("asHistory");
  const ask = byId<HTMLTextAreaElement>("asAsk");
  const live = !!talk && talk.live;
  const queues = live && !talk.compacting;
  if (send) {
    if (stopsReply(talk)) {
      send.disabled = !!talk?.stopping;
      setIconBtn(send, "stop", tr(talk?.stopping ? "memory.sync.run.stopping" : "assistant.stop"));
    } else {
      send.disabled = !talk || talk.compacting;
      setIconBtn(send, "arrow-up", queues ? tr("llm.test.queue") : tr("assistant.send"), queues ? tr("llm.test.queueTip") : tr("assistant.send"));
    }
  }
  if (ask) ask.placeholder = queues ? tr("ui.chat.queuePh") : tr("assistant.askPh");
  if (fresh) fresh.disabled = !talk || live;
  if (history) {
    history.disabled = !talk;
    history.setAttribute("aria-pressed", String(!!talk?.hist));
  }
  stats?.compactable(!!talk && !live && talk.runId != null);
}

async function loadAgents(): Promise<void> {
  agentsLoading = true;
  const r = await loadStatus();
  agentsLoading = false;
  if (!r.data) { agentsWhy = r.err || tr("util.requestFailedGatewayRunning"); renderAssistant(); return; }
  const all = Array.isArray(r.data.agents) ? r.data.agents : [];
  const mine = all.filter((a) => a.runtime === "swiss-assistant");
  agents = mine.map((a) => a.name);
  const owns = new Map<string, ModelOwn>();
  for (const a of mine) owns.set(a.name, { provider: a.provider, model: a.model, effort: a.effort ?? null });
  picker.set(owns, (Array.isArray(r.data.providers) ? r.data.providers : [])
    .map((p) => ({ provider: p.name, models: p.models.filter((m) => m.kind !== "embedding") })));
  agentsWhy = "";
  renderAssistant();
}

function column(talk: Talk): HTMLElement {
  if (!talk.out.firstElementChild) fill(talk.out, transcript([]));
  return talk.out.firstElementChild as HTMLElement;
}

function hasTurns(talk: Talk): boolean {
  const col = talk.out.firstElementChild;
  return !!col && col.childElementCount > 0;
}

function follow(talk: Talk, force = false): void {
  if (!inFront(talk) || talk.hist) return;
  const empty = byId("asEmpty");
  if (empty && hasTurns(talk)) empty.hidden = true;
  const pane = byId("asPane");
  if (pane) chatFollow(pane, force);
}

function addTurn(talk: Talk, t: TranscriptTurn): HTMLElement {
  const node = transcriptTurn(t);
  column(talk).appendChild(node);
  follow(talk);
  return node;
}

async function openRun(talk: Talk): Promise<number | null | undefined> {
  const r = await call<{ runId?: number | null }>("GET", "/api/llm/assistant/conversation?agent=" + encodeURIComponent(talk.agent));
  if (!r.data) return undefined;
  return typeof r.data.runId === "number" ? r.data.runId : null;
}

/** A conversation's column: each user turn as the reader typed it, without the server's notes. */
function columnOf(d: LlmDialogue): HTMLElement {
  return conversationNode(d, undefined, (text: string) => promptTurn(withoutApprovalNote(withoutPageNote(text))));
}

async function dialogueOf(id: number): Promise<{ d: LlmDialogue | null; why: string }> {
  const r = await call<LlmDialogue>("GET", "/api/llm/history/runs/" + id + "/dialogue");
  return r.data ? { d: r.data, why: "" } : { d: null, why: r.err };
}

async function restore(talk: Talk): Promise<void> {
  talk.restoring = true;
  const myGen = talk.gen;
  const retired = (): boolean => talk.gen !== myGen || talk.asked;
  try {
    const id = await openRun(talk);
    if (id === undefined) return;
    talk.restored = true;
    if (retired()) return;
    if (id === null) { void weigh(talk); return; }
    talk.runId = id;
    const { d } = await dialogueOf(id);
    if (!d || retired()) return;
    if (d.turns.length > 0) {
      fill(talk.out, columnOf(d));
      if (inFront(talk)) renderAssistant();
    }
    account(talk, d);
  } finally {
    talk.restoring = false;
  }
}

async function onSend(steerAll = false): Promise<void> {
  const ask = byId<HTMLTextAreaElement>("asAsk");
  const talk = front();
  if (!ask || !talk || talk.compacting) return;
  const text = ask.value.trim();
  if (steerAll && talk.live) {
    if (COMPACT_RE.test(text)) { toast(tr("assistant.compactLive"), true); return; }
    ask.value = "";
    if (text) talk.queue.add(text);
    for (const q of talk.queue.items()) {
      if (!q.steered && talk.queue.editing() !== q) steerNow(talk, q);
    }
    return;
  }
  if (!text) return;
  const command = COMPACT_RE.exec(text);
  if (command) {
    if (talk.live) { toast(tr("assistant.compactLive"), true); return; }
    if (talk.runId == null) { toast(tr("assistant.compactNone"), true); return; }
    ask.value = "";
    await compact(talk, (command[1] || "").trim());
    return;
  }
  if (talk.live) { talk.queue.add(text); ask.value = ""; return; }
  ask.value = "";
  if (!(await send(talk, text))) {
    if (ask.value || !inFront(talk)) talk.queue.add(text);
    else { ask.value = text; ask.focus(); }
  }
}

function steerNow(talk: Talk, q: ChatQueued): void {
  if (talk.compacting) return;
  if (!talk.live) {
    talk.queue.remove(q.id);
    void send(talk, q.text).then((ok) => { if (!ok) talk.queue.add(q.text); });
    return;
  }
  talk.queue.steer(q.id, true);
  if (talk.named) post(talk, q);
}

function post(talk: Talk, q: ChatQueued): void {
  const runId = talk.runId;
  if (runId == null) return;
  const gen = talk.gen;
  void call("POST", "/api/llm/agents/test/steer", { runId, id: q.id, text: q.text }).then((r) => {
    if (r.data || talk.gen !== gen || !talk.live || !q.steered || !talk.queue.items().includes(q)) return;
    // A lost reply can still leave a message queued on the server, so keep Withdraw.
    if (r.status !== undefined) talk.queue.steer(q.id, false);
    if (inFront(talk)) toast(r.err, true);
  });
}

function sendNext(talk: Talk): boolean {
  const q = talk.queue.items()[0] as ChatQueued | undefined;
  if (!q) { talk.waiting = false; return false; }
  if (talk.queue.editing() === q) { talk.waiting = true; return false; }
  talk.waiting = false;
  talk.queue.remove(q.id);
  void send(talk, q.text, false).then((ok) => { if (!ok) talk.queue.add(q.text); });
  return true;
}

function unsteer(talk: Talk): void {
  for (const q of talk.queue.items()) talk.queue.steer(q.id, false);
}

/** Every ask the send left open ends with it: the server let go of its parked calls. */
function settleCards(talk: Talk): void {
  for (const c of talk.cards) if (c.waiting()) c.settle("cancelled");
  talk.cards = [];
}

function str(v: unknown): string {
  return typeof v === "string" ? v : "";
}

/** An `approve` or `secret` frame: its card under its tool's line. */
function askCard(talk: Talk, name: string, p: Record<string, unknown>): AskCard | null {
  const id = str(p.id);
  if (!id) return null;
  let card: AskCard;
  let tool: string;
  if (name === "approve") {
    const f: ApproveFrame = { id, tool: str(p.tool), module: str(p.module), effect: str(p.effect), label: str(p.label), args: p.args, diff: p.diff };
    card = approvalCard(f);
    tool = f.tool;
  } else {
    const f = secretFrame(p);
    if (!f) return null;
    card = secretCard(f, askSecret);
    tool = "swiss_secret_request";
  }
  talk.cards.push(card);
  placeCard(column(talk), tool, card.node, (node) => { addTurn(talk, { role: null, code: [node] }); });
  follow(talk, true);
  return card;
}

/** Whether the reader sees this conversation: in front, its window unfolded (or a pane
 *  outside the dock). */
function windowShown(talk: Talk): boolean {
  const col = column(talk);
  if (!col.isConnected) return false;
  const win = col.closest<HTMLElement>(".float-win");
  return !win || !win.hidden;
}

/** What one send's data_ask frames share: the Data page's result grouping, the line each
 *  console's staged count is told in, the order they apply in, and the db agent's steps under
 *  the data_ask asking it, one list per connection until that data_ask answers. */
interface DbSend {
  ran: Set<string>;
  lines: Map<string, { node: HTMLElement; n: number }>;
  chain: Promise<void>;
  steps: Map<string, DbSteps>;
}

interface DbSteps {
  node: HTMLElement;
  items: { tool: string; step: FlowStep }[];
}

function paintSteps(list: DbSteps): void {
  fill(list.node, flow(list.items.map((one) => one.step)));
}

/** A step of the db agent's (`step` as a call starts, `stepDone` as it answers): one quiet
 *  flow line each under the data_ask line, by its tool alone - live until it answers, then
 *  how long it took, a failure as its tag. The frames carry no arguments and no answer. */
function dbStep(talk: Talk, conn: string, p: Record<string, unknown>, send: DbSend): void {
  const tool = str(p.tool);
  if (!tool) return;
  let list = send.steps.get(conn);
  if (!list) {
    list = { node: flowNest({ asdbsteps: conn }), items: [] };
    send.steps.set(conn, list);
    // Under the data_ask line, after any card it asked the reader through.
    const holders = Array.from(column(talk).querySelectorAll<HTMLElement>("[data-latool]")).filter((el) => el.dataset.latool === "data_ask");
    let at: Element | undefined = holders.pop();
    while (at?.nextElementSibling?.matches("[data-ask]")) at = at.nextElementSibling;
    if (at) at.after(list.node);
    else addTurn(talk, { role: null, code: [list.node] });
  }
  if (p.kind === "step") {
    list.items.push({ tool, step: { id: String(list.items.length), lead: toolIcon(tool), title: tool, mono: true, live: true, data: { asdbstep: tool } } });
  } else {
    const at = list.items.find((one) => one.step.live && one.tool === tool);
    if (!at) return;
    at.step.live = false;
    if (typeof p.ms === "number") at.step.meta = fmtMs(p.ms);
    if (p.ok === false) at.step.status = { text: tr("llm.history.toolError"), tone: "bad" };
  }
  paintSteps(list);
  follow(talk);
}

/** The data_ask answered, or the send ended: its steps stop pulsing, and a next data_ask on
 *  the same connection starts its own list. */
function settleSteps(send: DbSend): void {
  for (const list of send.steps.values()) {
    if (!list.items.some((one) => one.step.live)) continue;
    for (const one of list.items) one.step.live = false;
    paintSteps(list);
  }
  send.steps.clear();
}

/** A `db` frame of a data_ask (SPEC §panel.assistant): the db agent's steps are told under the
 *  data_ask line; the Data page applies the rest when that connection is in front; otherwise a
 *  statement the db agent staged is told in one quiet line per console and connection, its
 *  count kept current. */
function dbFrame(talk: Talk, p: Record<string, unknown>, send: DbSend): void {
  const conn = str(p.conn);
  if (!conn) return;
  if (p.kind === "step" || p.kind === "stepDone") { dbStep(talk, conn, p, send); return; }
  send.chain = send.chain.then(async () => {
    if (activePage()?.id === "data") {
      const { assistantDbFrame } = await import("../chat/data-agent.js");
      if (assistantDbFrame(conn, p, send.ran)) return;
    }
    // A stage, or a console opened with its first statement: both wait unrun for the human.
    if (p.kind !== "stage" && !(p.kind === "console" && str(p.sql).trim())) return;
    // A statement the agent placed in no named console lands in its Agent console.
    const tab = str(p.tab) || "Agent";
    const key = conn + "\u0000" + tab;
    let line = send.lines.get(key);
    if (!line) {
      line = { node: h("div", { data: { asstaged: conn } }), n: 0 };
      send.lines.set(key, line);
      addTurn(talk, { role: null, code: [line.node] });
    }
    line.n++;
    fill(line.node, note(trn(line.n, "assistant.data.staged.one", "assistant.data.staged.other", { tab, conn })));
    follow(talk);
  }).catch(() => { /* one frame failing to apply leaves the stream going */ });
}

/** A `page` frame: the page call runs here and its answer goes back over the calls route. An
 *  answer the server refuses (too large, malformed) becomes an error the model reads; a call no
 *  longer waiting (Stop, the run ended) answers nothing. */
async function answerPage(p: Record<string, unknown>, stop: AbortSignal): Promise<void> {
  const id = str(p.id);
  if (!id) return;
  const answer = await pageCall(str(p.name), p.args, stop);
  const r = await postDecision(id, answer);
  if (!r.ok && !r.idle) {
    await postDecision(id, { decision: "error", code: "failed", error: "the page's answer could not be sent: it was too large or malformed" });
  }
}

/** A refusal before the stream: its code's sentence when the panel knows it. */
function refusal(code: string | undefined, error: string): string {
  return code ? servedError({ code, error }, error) : error;
}

/** A refusal's byte span as UTF-16 offsets into the same words (the server counts UTF-8 bytes). */
function utf16Span(text: string, span: { start: number; end: number }): { start: number; end: number } | null {
  let bytes = 0;
  let start = -1;
  for (let i = 0; i <= text.length;) {
    if (bytes === span.start && start < 0) start = i;
    if (bytes === span.end) return start >= 0 && i > start ? { start, end: i } : null;
    if (i === text.length || bytes > span.end) return null;
    const cp = text.codePointAt(i) ?? 0;
    bytes += cp < 0x80 ? 1 : cp < 0x800 ? 2 : cp < 0x10000 ? 3 : 4;
    i += cp > 0xffff ? 2 : 1;
  }
  return null;
}

function clearGuard(): void {
  const slot = byId("asGuard");
  if (slot) { slot.hidden = true; fill(slot); }
}

/** The paste guard (SPEC §panel.assistant): the words of a message refused as holding a
 *  credential go back to the box with the span selected, and a line under it offers to store
 *  the span as a secret. Stored, the span becomes its reference and the reader sends again. */
function guard(box: HTMLTextAreaElement, text: string, span: { start: number; end: number } | undefined): void {
  box.value = text;
  box.dispatchEvent(new Event("input"));
  const at = span ? utf16Span(text, span) : null;
  box.focus();
  if (at) box.setSelectionRange(at.start, at.end);
  const slot = byId("asGuard");
  if (!slot) return;
  const store = btn(tr("assistant.guard.store"), { kind: "ghost", icon: "key", data: { asguardstore: "" } });
  store.hidden = !at;
  store.onclick = async (): Promise<void> => {
    if (!at) return;
    const taken = text.slice(at.start, at.end);
    const name = await storePasted(taken);
    if (!name) { box.focus(); return; }
    // The reader may have edited the words meanwhile: the span is found again before it goes.
    const now = box.value;
    const from = now.slice(at.start, at.end) === taken ? at.start : now.indexOf(taken);
    if (from >= 0) box.value = now.slice(0, from) + "${secret://" + name + "}" + now.slice(from + taken.length);
    box.dispatchEvent(new Event("input"));
    clearGuard();
    box.focus();
  };
  slot.hidden = false;
  fill(slot, hint(tr("assistant.guard.said"), { bad: true, live: true }), store);
}

async function send(talk: Talk, text: string, reveal = true): Promise<boolean> {
  clearGuard();
  talk.hist = null;
  talk.asked = true;
  talk.live = true;
  talk.named = false;
  talk.waiting = false;
  const myGen = ++talk.gen;
  const mine = new AbortController();
  talk.controller = mine;
  talk.usage.turns++;
  if (inFront(talk)) renderAssistant();
  const asked = addTurn(talk, { side: "user", role: null, text });
  if (reveal) follow(talk, true);
  const body: Record<string, unknown> = { agent: talk.agent, prompt: text, ...picker.body(talk.agent), access: readAccess(talk.agent) };
  const here = activePage();
  if (here) body.page = here.id;
  if (talk.runId != null) body.runId = talk.runId;
  const dbSend: DbSend = { ran: new Set(), lines: new Map(), chain: Promise.resolve(), steps: new Map() };
  const outcome = await streamAsk("/api/llm/assistant/stream", body, {
    alive: (): boolean => talk.gen === myGen,
    onPaint: (): void => { follow(talk); },
    onRunId: (id: number): void => {
      if (talk.gen !== myGen) return;
      talk.runId = id;
      if (!talk.named) {
        talk.named = true;
        talk.queue.items().filter((q) => q.steered).forEach((q) => { post(talk, q); });
      }
    },
    onSteer: (id: string, said: string): void => {
      if (talk.gen !== myGen) return;
      talk.queue.remove(id);
      talk.usage.turns++;
      paintStats(talk);
      addTurn(talk, { side: "user", role: null, text: said }).setAttribute("data-assteered", "");
    },
    onToolResult: (payload: Record<string, unknown>): void => {
      if (talk.gen !== myGen) return;
      if (payload.name === "data_ask") settleSteps(dbSend);
      // The gateway goes once this send has answered; the page follows it (SPEC §host.port).
      if (payload.name === "swiss_port_set" && payload.ok !== false) followAssistantMove(String(payload.text || ""));
      if (typeof payload.ms !== "number") return;
      talk.usage.toolMs += payload.ms;
      paintStats(talk);
    },
    onFrame: (name: string, payload: Record<string, unknown>): void => {
      if (talk.gen !== myGen) return;
      if (name === "usage") { tally(talk, payload); return; }
      if (name === "approve" || name === "secret") {
        const card = askCard(talk, name, payload);
        // A live request opens its dialog once, where the value is typed; a dialog already
        // up keeps the reader there, and the card's Enter value opens it later.
        if (name === "secret" && card && windowShown(talk) && !secretDialogOpen()) card.open?.();
      }
      else if (name === "page") void answerPage(payload, mine.signal);
      else if (name === "db") dbFrame(talk, payload, dbSend);
    },
  }, (t: TranscriptTurn): HTMLElement => (talk.gen === myGen ? addTurn(talk, t) : h("span")), mine.signal);
  if (talk.gen !== myGen) return true;
  talk.live = false;
  talk.controller = null;
  settleCards(talk);
  settleSteps(dbSend);
  // A message that carries a credential never went: its words leave the column and go back to
  // the box with the span marked (the server recorded nothing). The column keeps no turn of them.
  if (outcome.code === "prompt.secret") {
    asked.remove();
    talk.usage.turns--;
    if (inFront(talk)) controls(talk);
    const box = byId<HTMLTextAreaElement>("asAsk");
    if (box && inFront(talk) && !box.value) { guard(box, text, outcome.span); return true; }
    // The reader is typing something else: the words wait in the queue, the refusal says why.
    addTurn(talk, { role: tr("llm.history.role.error"), text: refusal(outcome.code, outcome.error || "") });
    return false;
  }
  if (outcome.cancelled) addTurn(talk, { role: null, text: tr("llm.test.cancelled"), dim: true });
  else if (outcome.error) addTurn(talk, { role: tr("llm.history.role.error"), text: refusal(outcome.code, outcome.error), mono: !outcome.code });
  if (outcome.ended) addTurn(talk, { role: tr("llm.history.role.error"), text: tr("llm.test.streamEnded"), mono: true });
  if (outcome.locked) {
    const id = await openRun(talk);
    if (id !== undefined) talk.runId = id;
  }
  void weigh(talk);
  unsteer(talk);
  const clean = !outcome.cancelled && !outcome.error && !outcome.ended;
  if (clean && sendNext(talk)) return true;
  if (inFront(talk)) {
    controls(talk);
    byId<HTMLTextAreaElement>("asAsk")?.focus();
  }
  return true;
}

async function compact(talk: Talk, focus: string): Promise<void> {
  if (talk.live || talk.runId == null) return;
  const from = talk.runId;
  talk.hist = null;
  talk.asked = true;
  talk.live = true;
  talk.compacting = true;
  talk.stopping = false;
  talk.named = false;
  const myGen = ++talk.gen;
  if (inFront(talk)) renderAssistant();
  const streamed = h("div");
  const box = h("div", { data: { ascompact: String(from) } }, note(tr("assistant.compacting"), { busy: true }), streamed);
  addTurn(talk, { role: null, code: [box] });
  const body: Record<string, unknown> = { agent: talk.agent, runId: from, ...picker.body(talk.agent) };
  if (focus) body.focus = focus;
  const outcome = await streamAsk("/api/llm/assistant/compact", body, {
    alive: (): boolean => talk.gen === myGen,
    onRunId: (id: number): void => {
      if (talk.gen !== myGen) return;
      talk.runId = id;
      if (!talk.named) {
        talk.named = true;
        if (talk.stopping) cancelRun(id);
      }
    },
    onFrame: (name: string, payload: Record<string, unknown>): void => {
      if (name === "usage" && talk.gen === myGen) tally(talk, payload, false);
    },
  }, (t: TranscriptTurn): HTMLElement => {
    if (talk.gen !== myGen) return h("span");
    const node = transcriptTurn(t);
    streamed.appendChild(node);
    follow(talk);
    return node;
  }, new AbortController().signal);
  if (talk.gen !== myGen) return;
  talk.live = false;
  talk.compacting = false;
  talk.stopping = false;
  if (!outcome.cancelled && !outcome.error && !outcome.ended) {
    fill(box, note(tr("assistant.compacted")),
      formFold({ summary: tr("llm.history.checkpoint") }, ...Array.from(streamed.childNodes)));
  } else {
    const id = await openRun(talk);
    if (id !== undefined) talk.runId = id;
    fill(box, outcome.cancelled
      ? note(tr("assistant.compactCancelled"))
      : note(refusal(outcome.code, outcome.error || tr("llm.test.streamEnded")), { err: true }));
  }
  void weigh(talk);
  if (inFront(talk)) {
    controls(talk);
    byId<HTMLTextAreaElement>("asAsk")?.focus();
  }
}

function cancelRun(id: number): void {
  void call("POST", "/api/llm/agents/test/cancel", { runId: id });
}

function onStop(): void {
  const talk = front();
  if (!talk || !talk.live) return;
  if (talk.compacting) {
    if (talk.stopping) return;
    talk.stopping = true;
    if (talk.named && talk.runId != null) cancelRun(talk.runId);
    controls(talk);
    return;
  }
  talk.gen++;
  talk.live = false;
  talk.controller?.abort();
  talk.controller = null;
  unsteer(talk);
  settleCards(talk);
  if (talk.runId != null) cancelRun(talk.runId);
  addTurn(talk, { role: null, text: tr("llm.test.cancelled"), dim: true });
  controls(talk);
}

async function onNew(): Promise<void> {
  const talk = front();
  if (!talk || talk.live) return;
  const id = talk.runId;
  if (id != null) {
    const r = await call("POST", "/api/llm/history/runs/" + id + "/close");
    // Gone already (404) is closed all the same.
    if (!r.data && !/404/.test(r.err)) { toast(r.err, true); return; }
  }
  talk.runId = null;
  talk.gen++;
  talk.restored = true;
  talk.hist = null;
  talk.facts = { missing: [], off: [], changed: 0 };
  talk.usage = noUsage();
  talk.used = null;
  talk.perByte = null;
  fill(talk.out);
  void weigh(talk);
  if (inFront(talk)) {
    renderAssistant();
    byId<HTMLTextAreaElement>("asAsk")?.focus();
  }
}

function onHistory(): void {
  const talk = front();
  if (!talk) return;
  if (talk.hist) talk.hist = null;
  else void showHistory(talk);
  renderAssistant();
}

function historyStep(r: LlmRunRow, open: number | null): FlowStep {
  const state = r.live ? dot("starting", tr("llm.history.running"))
    : r.ok === false ? dot("down", tr("llm.history.failed"))
    : r.atEnd == null ? dot("up", tr("llm.history.runOpen"))
    : dot("off", tr("llm.history.runClosed"));
  const head = firstLine(r.head || "").slice(0, 120);
  const from = sourceLabel(r.source);
  return {
    id: String(r.id),
    lead: state,
    title: head || from || tr("llm.history.conversation"),
    summary: [head ? from : "", runHow(r), r.id === open ? tr("assistant.current") : ""].filter(Boolean).join(" · "),
    meta: relTime(Date.parse(r.at) || 0),
    data: { ashist: String(r.id) },
  };
}

async function showHistory(talk: Talk): Promise<void> {
  const list = h("div", { data: { ashistlist: "" } });
  const more = btn(tr("assistant.historyMore"), { kind: "ghost", hidden: true });
  const back = btn(tr("assistant.back"), { icon: "chevron-left", kind: "ghost", data: { ashistback: "" } });
  const view = h("div", { id: "asHist" }, formActions(back, h("span", { class: "grow" }), formCap(tr("assistant.history"))), list, more);
  back.onclick = (): void => { talk.hist = null; if (inFront(talk)) renderAssistant(); };
  talk.hist = view;
  let page = 0;
  const rows: LlmRunRow[] = [];
  const load = async (): Promise<void> => {
    more.hidden = true;
    const r = await call<{ runs: LlmRunRow[]; more: boolean }>("GET", "/api/llm/assistant/conversations?agent=" + encodeURIComponent(talk.agent) + "&page=" + page);
    if (talk.hist !== view) return;
    if (!r.data) { list.appendChild(hint(r.err, { bad: true })); return; }
    rows.push(...r.data.runs);
    fill(list, rows.length ? flow(rows.map((row) => historyStep(row, talk.runId))) : hint(tr("assistant.historyEmpty")));
    more.hidden = !r.data.more;
    page++;
  };
  more.onclick = (): void => { void load(); };
  list.onclick = (e): void => {
    const step = targetEl(e)?.closest<HTMLElement>("[data-ashist]");
    const row = step && rows.find((x) => String(x.id) === step.dataset.ashist);
    if (row) void showHistoryRun(talk, row);
  };
  fill(list, note(tr("assistant.loading"), { busy: true }));
  await load();
}

async function showHistoryRun(talk: Talk, r: LlmRunRow): Promise<void> {
  const list = talk.hist;
  if (!list) return;
  const back = btn(tr("assistant.back"), { icon: "chevron-left", kind: "ghost" });
  const cont = btn(tr("assistant.continue"), { kind: "primary", data: { ascontinue: String(r.id) }, hidden: r.ok === false });
  const said = h("div", null, note(tr("assistant.loading"), { busy: true }));
  const view = h("div", { id: "asHist", data: { ashistrun: String(r.id) } },
    formActions(back, h("span", { class: "grow" }), cont),
    r.ok === false ? hint(tr("assistant.historyFailed")) : null,
    said);
  back.onclick = (): void => { talk.hist = list; if (inFront(talk)) renderAssistant(); };
  cont.onclick = (): void => { void carryOn(talk, r.id, cont); };
  talk.hist = view;
  if (inFront(talk)) renderAssistant();
  const { d, why } = await dialogueOf(r.id);
  if (talk.hist !== view) return;
  fill(said, d ? columnOf(d) : hint(why, { bad: true }));
}

async function carryOn(talk: Talk, id: number, button: HTMLButtonElement): Promise<void> {
  if (talk.live) { toast(tr("assistant.compactLive"), true); return; }
  if (id !== talk.runId) {
    button.disabled = true;
    const r = await call<{ runId: number }>("POST", "/api/llm/assistant/reopen", { agent: talk.agent, runId: id, ...picker.body(talk.agent) });
    button.disabled = false;
    if (!r.data) { toast(r.err, true); return; }
    const { d, why } = await dialogueOf(id);
    talk.gen++;
    talk.asked = true;
    talk.restored = true;
    talk.runId = id;
    if (d) { fill(talk.out, columnOf(d)); account(talk, d); }
    else { fill(talk.out); talk.usage = noUsage(); talk.used = null; toast(why, true); }
  }
  talk.hist = null;
  if (inFront(talk)) {
    renderAssistant();
    follow(talk);
    byId<HTMLTextAreaElement>("asAsk")?.focus();
  }
}

/** The language changed since the column was drawn: read it again in the new words (a live
 *  answer is left alone - its frames draw it). */
function relocalize(talk: Talk): void {
  const now = locale();
  if (talk.lang === now || talk.live) return;
  talk.lang = now;
  talk.hist = null;
  const id = talk.runId;
  if (id == null || talk.restoring || !hasTurns(talk)) return;
  const myGen = talk.gen;
  const turns = column(talk).childElementCount;
  void dialogueOf(id).then(({ d }) => {
    if (!d || talk.gen !== myGen || talk.live || talk.runId !== id || talk.lang !== now) return;
    if (column(talk).childElementCount !== turns) return;
    fill(talk.out, columnOf(d));
    if (inFront(talk)) renderAssistant();
  });
}

/** Paint the window for the agent in front: its conversation (or its History), or why there
 *  is none. A closed window paints nothing. */
export function renderAssistant(): void {
  if (!shown) return;
  const body = byId("asBody");
  if (!body) return;
  if (agents === null && !agentsLoading && !agentsWhy) { void loadAgents(); }
  const pick = byId<HTMLSelectElement>("asPick");
  const queued = byId("asQueued");
  const agent = picked();
  if (pick) {
    fill(pick, (agents || []).map((a) => h("option", { value: a, selected: a === agent }, a)));
    pick.hidden = !agents || agents.length < 2;
  }
  const model = byId<HTMLButtonElement>("asModel");
  if (model) picker.paint(model, agent);
  const access = byId<HTMLButtonElement>("asAccess");
  if (access) paintAccess(access, agent);
  if (!agent) {
    fill(body, agents === null
      ? (agentsWhy ? hint(tr("assistant.noLlm", { why: agentsWhy }), { bad: true }) : note(tr("assistant.loading"), { busy: true }))
      : noAgentNode());
    if (queued) fill(queued);
    const modules = byId("asModules");
    if (modules) fill(modules);
    stats?.set(null);
    controls(null);
    return;
  }
  const talk = talkOf(agent);
  relocalize(talk);
  const changed = !body.contains(talk.out);
  if (talk.hist) fill(body, talk.hist);
  else fill(body, h("div", { id: "asEmpty", hidden: hasTurns(talk) }, hint(tr("assistant.start"))), talk.out);
  if (queued) fill(queued, talk.queue.node);
  paintStats(talk);
  paintModules(talk);
  controls(talk);
  if (!talk.hist) follow(talk, changed);
  if (!talk.restored && !talk.restoring) void restore(talk);
}

/** The window's content: built once by the dock, rebuilt after a language change (the column,
 *  the queue and the History are the conversation's own and carry over). */
export function assistantPane(o: { fold(): void }): HTMLElement {
  foldWindow = o.fold;
  const ask = h("textarea", { id: "asAsk", rows: 2, maxLength: ASK_MAX, placeholder: tr("assistant.askPh"), aria: { label: tr("assistant.askPh") } });
  const pane = chatPane({
    id: "asPane",
    cap: tr("assistant.name"),
    heading: h("select", { id: "asPick", aria: { label: tr("assistant.pick") } }),
    tools: [
      iconBtn("history", tr("assistant.history"), { id: "asHistory", ghost: true, pressed: false }),
      iconBtn("plus", tr("assistant.new"), { id: "asNew", ghost: true }),
      iconBtn("chevron-down", tr("assistant.fold"), { id: "asFold", ghost: true }),
    ],
    body: h("div", { id: "asBody" }),
    queued: h("div", { id: "asQueued" }),
    context: [h("div", { id: "asGuard", hidden: true }), h("div", { id: "asModules" })],
    input: ask,
    commands: [{ name: "compact", arg: tr("assistant.cmdCompactArg"), hint: tr("assistant.cmdCompact") }],
    controls: [btn("", { id: "asAccess", kind: "ghost", icon: "shield", hidden: true })],
    actions: [
      btn("", { id: "asModel", kind: "ghost", icon: "chevron-up", hidden: true }),
      iconBtn("arrow-up", tr("assistant.send"), { id: "asSend", kind: "primary" }),
    ],
    stats: (stats = chatStats({ id: "asStats", note: tr("assistant.ctxNote"), compact: (): void => { const talk = front(); if (talk) void compact(talk, ""); } })).node,
  });
  const at = (id: string): HTMLButtonElement | null => pane.querySelector<HTMLButtonElement>("#" + id);
  const pick = pane.querySelector<HTMLSelectElement>("#asPick");
  if (pick) pick.onchange = (): void => { writePick(pick.value); renderAssistant(); };
  const model = at("asModel");
  if (model) {
    model.setAttribute("aria-haspopup", "menu");
    model.onclick = (ev: MouseEvent): void => {
      // The shell closes any open menu on a document click (connect.ts): this click opens one.
      ev.stopPropagation();
      const agent = picked();
      if (agent) picker.menu(model, agent, (): void => { /* the next send names the pick */ });
    };
  }
  const access = at("asAccess");
  if (access) {
    access.setAttribute("aria-haspopup", "menu");
    access.onclick = (ev: MouseEvent): void => {
      ev.stopPropagation();
      const agent = picked();
      if (agent) accessMenu(access, agent, (): void => { /* the next send names the pick */ });
    };
  }
  const send = at("asSend");
  if (send) send.onclick = (): void => { if (stopsReply(front())) onStop(); else void onSend(); };
  chatAfterWrite(ask, (): void => { controls(front()); });
  const fresh = at("asNew");
  if (fresh) fresh.onclick = (): void => { void onNew(); };
  const history = at("asHistory");
  if (history) history.onclick = onHistory;
  const fold = at("asFold");
  if (fold) fold.onclick = (): void => { foldWindow?.(); };
  ask.addEventListener("keydown", (e: KeyboardEvent): void => {
    if (e.key !== "Enter" || e.shiftKey || e.isComposing) return;
    e.preventDefault();
    void onSend(e.ctrlKey || e.metaKey);
  });
  return pane;
}

/** The dock opened or folded the window. Opening reads the agents again (one may have been
 *  made meanwhile) and paints; folding keeps every conversation as it is. */
export function assistantShown(open: boolean): void {
  shown = open;
  if (!open) return;
  if (!agentsLoading) { agents = null; agentsWhy = ""; }
  renderAssistant();
  byId<HTMLTextAreaElement>("asAsk")?.focus();
}

/** Speak with this agent from now on (the Agents page's Open the assistant). */
export function assistantPick(agent: string | null): void {
  if (agent) writePick(agent);
  renderAssistant();
}

/** A module turned on or off: the conversation in front weighs again (its module lines). */
export function assistantInventoryChanged(): void {
  const talk = shown ? front() : null;
  if (talk && !talk.live && talk.runId != null) void weigh(talk);
}

/** Whether an answer streams: the dock keeps the pane while one does. */
export function assistantLive(): boolean {
  for (const t of talks.values()) if (t.live) return true;
  return false;
}

/** The box's words, carried over a rebuild. */
export function assistantDraft(): string {
  return byId<HTMLTextAreaElement>("asAsk")?.value || "";
}

/** For tests: forget every conversation and agent read (a fresh page; the pane stays). */
export function assistantForget(): void {
  for (const t of talks.values()) t.controller?.abort();
  talks.clear();
  agents = null;
  agentsWhy = "";
  agentsLoading = false;
}
