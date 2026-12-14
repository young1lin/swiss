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
// @vitest-environment happy-dom

/* SPEC §panel.assistant: the assistant's window on a real DOM, opened from the dock the shell
   mounts. With no swiss-assistant agent it says what one is and Make opens the Agents page's
   Add sheet preset to that runtime; with one it restores the server's open conversation, names
   the tool mode on a new conversation's first send and keeps it after, offers code mode off
   with its reason until its runner lands, shows the module lines the context route reports,
   puts an approval card under its tool's line, settles it cancelled on Stop, says a refusal in
   its own sentence, tells what a data_ask staged in one line per console while Data is not in
   front, and hands a message holding a credential back to the box under the paste guard
   (assistant-paste-guard has the rest of it). */

import { afterAll, beforeAll, beforeEach, describe, expect, it } from "vitest";
import { readFileSync } from "node:fs";
import { join, dirname } from "node:path";
import { fileURLToPath } from "node:url";
import { install, tr } from "../src/i18n.js";
import { fmtMs } from "../src/ui/timeline.js";
import zh from "../src/locales/zh.js";

const here = dirname(fileURLToPath(import.meta.url));

function shellSkeleton(): string {
  const html = readFileSync(join(here, "..", "..", "src", "admin_assets", "index.html"), "utf8");
  const ids = Array.from(html.matchAll(/id="([a-zA-Z0-9_-]+)"/g)).map((m) => m[1]);
  return Array.from(new Set(ids)).map((id) => '<div id="' + id + '"></div>').join("");
}

interface Call { method: string; path: string; body: unknown }
let calls: Call[] = [];
let route: (c: Call) => [number, unknown] | undefined = () => undefined;

function sseFrame(event: string, data: unknown): string {
  return "event: " + event + "\ndata: " + JSON.stringify(data) + "\n\n";
}

function sseBody(frames: string[]): ReadableStream<Uint8Array> {
  const encoder = new TextEncoder();
  return new ReadableStream<Uint8Array>({
    start(controller) {
      for (const frame of frames) controller.enqueue(encoder.encode(frame));
      controller.close();
    },
  });
}

/** A stream the test drives: frames go out when push() says. */
function liveBody(): { body: ReadableStream<Uint8Array>; push(event: string, data: unknown): void; end(): void } {
  const encoder = new TextEncoder();
  let ctl: ReadableStreamDefaultController<Uint8Array> | null = null;
  const body = new ReadableStream<Uint8Array>({ start(c) { ctl = c; }, cancel() { ctl = null; } });
  return {
    body,
    push: (event, data) => { ctl?.enqueue(encoder.encode(sseFrame(event, data))); },
    end: () => { ctl?.close(); ctl = null; },
  };
}

const INVENTORY = {
  revision: 1,
  plugins: [
    { id: "llm", kind: "builtin", label: "LLM", version: "1", enabled: true, state: "active", configRevision: 1, pages: [] },
    { id: "mcp", kind: "builtin", label: "MCP", version: "1", enabled: true, state: "active", configRevision: 1, pages: [] },
    { id: "remote", kind: "builtin", label: "Remote", version: "1", enabled: true, state: "active", configRevision: 1, pages: [] },
  ],
  pages: [],
};

const DESK = { name: "desk", runtime: "swiss-assistant", provider: "zhipu", model: "glm" };
let status: Record<string, unknown> = {};

function context(over: Record<string, unknown> = {}): Record<string, unknown> {
  return { bytes: 4000, cap: 400_000, system: 1000, tools: 2000, mode: "native", toolsCurrent: true, missing: [], off: [], changed: [], ...over };
}

function answer(c: Call): [number, unknown] {
  const mine = route(c);
  if (mine) return mine;
  if (c.path === "/api/plugins") return [200, INVENTORY];
  if (c.path === "/api/llm/status") return [200, status];
  if (c.path.startsWith("/api/llm/assistant/conversation?")) return [200, { ok: true, runId: null }];
  if (c.path.startsWith("/api/llm/assistant/context")) return [200, context()];
  return [200, { ok: true }];
}

const prevFetch = Object.getOwnPropertyDescriptor(globalThis, "fetch");
Object.assign(globalThis, {
  fetch: (url: string, opts?: RequestInit): Promise<unknown> => {
    const raw = opts && typeof opts.body === "string" ? opts.body : null;
    const call: Call = { method: (opts && opts.method) || "GET", path: String(url), body: raw ? JSON.parse(raw) as unknown : null };
    calls.push(call);
    const [code, json] = answer(call);
    const box = json && typeof json === "object" ? json as { __sse?: string[]; __live?: ReadableStream<Uint8Array> } : null;
    const body = box && box.__sse ? sseBody(box.__sse) : box && box.__live ? box.__live : null;
    return Promise.resolve({
      status: code, ok: code >= 200 && code < 300, statusText: "", body,
      json: () => Promise.resolve(json), text: () => Promise.resolve(JSON.stringify(json)),
    });
  },
});
afterAll(() => {
  if (prevFetch) Object.defineProperty(globalThis, "fetch", prevFetch);
  else delete (globalThis as Record<string, unknown>).fetch;
});

document.body.innerHTML = shellSkeleton();
const registry = await import("../src/page-registry.js");
const dock = await import("../src/assistant/dock.js");
const win = await import("../src/assistant/window.js");
const core = await import("../src/views/llm-core.js");
const menu = await import("../src/ui/menu.js");
const accessNotes = await import("../src/assistant/access.js");
const pageTools = await import("../src/assistant/page-tools.js");

async function settle(): Promise<void> {
  for (let i = 0; i < 30; i++) await new Promise((r) => setTimeout(r, 0));
}

function q<T extends HTMLElement = HTMLElement>(sel: string): T {
  const found = document.querySelector<T>(sel);
  if (!found) throw new Error("no " + sel);
  return found;
}

const dockBtn = (): HTMLButtonElement => q<HTMLButtonElement>("#assistantDock .float-btn");

async function openWindow(): Promise<void> {
  if (dockBtn().getAttribute("aria-expanded") !== "true") dockBtn().click();
  await settle();
}

async function ask(text: string): Promise<void> {
  q<HTMLTextAreaElement>("#asAsk").value = text;
  q<HTMLButtonElement>("#asSend").click();
  await settle();
}

const sent = (path: string): unknown[] => calls.filter((c) => c.method === "POST" && c.path === path).map((c) => c.body);

beforeAll(async () => {
  await registry.reloadPluginInventory();
  dock.mountAssistant();
});

beforeEach(() => {
  install("en", null);
  if (dockBtn().getAttribute("aria-expanded") === "true") dockBtn().click();
  localStorage.clear();
  calls = [];
  route = () => undefined;
  status = { serving: true, providers: [], embedding: null, catalog: {}, defaultPrompts: {}, telemetry: {}, agents: [DESK, { name: "db", runtime: "db" }] };
  win.assistantForget();
});

describe("the assistant's window (SPEC §panel.assistant)", () => {
  it("with no assistant agent says what one is, and Make opens the Add sheet preset to it", async () => {
    status = { ...status, agents: [{ name: "db", runtime: "db" }, { name: "lead", runtime: "builtin" }] };
    await openWindow();
    const none = q("#asNone");
    expect(none.textContent).toContain(tr("assistant.noAgentTitle"));
    q<HTMLButtonElement>("#asNone [data-empty-action]").click();
    expect(core.takeAgentPreset()).toEqual({ runtime: "swiss-assistant", name: "assistant" });
    expect(location.hash).toBe("#llm-agents");
    expect(dockBtn().getAttribute("aria-expanded"), "the window folds for the page").toBe("false");
  });

  it("carries a conversation on after its first send, naming no tool mode", async () => {
    route = (c) => c.path === "/api/llm/assistant/stream" ? [200, { __sse: [
      sseFrame("run", { runId: 31, agent: "desk", continued: false, task: "assistant" }),
      sseFrame("final", { text: "All is well." }),
      sseFrame("done", { ok: true, runId: 31, ms: 10, turns: 1 }),
    ] }] : undefined;
    await openWindow();
    await ask("how is the gateway?");
    await ask("and the tunnels?");
    const bodies = sent("/api/llm/assistant/stream") as Record<string, unknown>[];
    expect(bodies.length).toBe(2);
    expect(bodies[0]).toMatchObject({ agent: "desk", prompt: "how is the gateway?" });
    expect(bodies[0].runId).toBeUndefined();
    expect(bodies[1]).toMatchObject({ runId: 31 });
    expect(bodies.some((b) => "toolMode" in b), "an assistant has one way to call tools").toBe(false);
  });

  it("opens the model menu over the shell's document click, and the effort it picks rides the send", async () => {
    status = { ...status, providers: [{ name: "zhipu", models: [{ id: "glm", kind: "chat" }, { id: "glm-air", kind: "chat" }] }] };
    // The shell's own closer (connect.ts): any click that reaches the document shuts an open menu.
    const closer = (): void => { if (menu.menuOpen()) menu.closeMenu(); };
    document.addEventListener("click", closer);
    try {
      await openWindow();
      const model = q<HTMLButtonElement>("#asModel");
      // The button reads the model, then its effort in the muted tone.
      expect(q("#asModel .pick-name").textContent).toBe("glm");
      expect(q("#asModel .pick-effort").textContent).toBe("Max");
      model.click();
      const rows = (): HTMLButtonElement[] => Array.from(document.querySelectorAll<HTMLButtonElement>("#menu button"));
      expect(rows().length, "the menu stays open after the click that opened it").toBe(2);
      // DSH's two rows: each its label, the value it holds, and a chevron.
      expect(rows().map((b) => [b.querySelector(".menu-label")?.textContent, b.querySelector(".menu-value")?.textContent]))
        .toEqual([["Model", "glm"], ["Effort", "Max"]]);
      expect(rows().every((b) => b.lastElementChild?.matches("svg.ic")), "a row that opens a list ends in its chevron").toBe(true);
      rows()[1].click();
      expect(rows().map((b) => b.textContent)).toEqual(["Low", "Medium", "High", "Max"]);
      // Escape in a list goes back to the two rows, and Escape there to the button.
      q("#menu").dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
      expect(rows().map((b) => b.querySelector(".menu-label")?.textContent)).toEqual(["Model", "Effort"]);
      q("#menu").dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
      expect(document.querySelector("#menu")).toBeNull();
      expect(document.activeElement).toBe(model);
      model.click();
      rows()[1].click();
      rows()[0].click();
      expect(document.querySelector("#menu")).toBeNull();
      expect(q("#asModel .pick-effort").textContent).toBe("Low");
      expect(model.getAttribute("aria-label")).toBe("glm · Low");
      await ask("hi");
      expect(sent("/api/llm/assistant/stream")[0]).toMatchObject({ provider: "zhipu", model: "glm", effort: "low" });
    } finally {
      document.removeEventListener("click", closer);
    }
  });

  it("asks first by default, and Full access holds only after its dialog says yes", async () => {
    route = (c) => c.path === "/api/llm/assistant/stream" ? [200, { __sse: [
      sseFrame("run", { runId: 33, agent: "desk", continued: false, task: "assistant" }),
      sseFrame("final", { text: "Done." }),
      sseFrame("done", { ok: true, runId: 33, ms: 10, turns: 1 }),
    ] }] : undefined;
    const closer = (): void => { if (menu.menuOpen()) menu.closeMenu(); };
    document.addEventListener("click", closer);
    const rows = (): HTMLButtonElement[] => Array.from(document.querySelectorAll<HTMLButtonElement>("#menu button"));
    try {
      await openWindow();
      const access = q<HTMLButtonElement>("#asAccess");
      expect(access.hidden).toBe(false);
      expect(access.textContent).toBe(tr("assistant.access.ask"));
      await ask("one");
      access.click();
      expect(rows().map((b) => b.textContent)).toEqual([tr("assistant.access.ask"), tr("assistant.access.full")]);
      rows()[1].click();
      expect(q("[data-accessconfirm]").textContent).toBe(tr("assistant.access.confirmBody"));
      const cancel = Array.from(document.querySelectorAll<HTMLButtonElement>(".backdrop.stacked button")).find((b) => b.textContent === tr("ui.cancel"));
      cancel?.click();
      expect(document.querySelector("[data-accessconfirm]")).toBeNull();
      expect(access.textContent, "Cancel keeps Ask first").toBe(tr("assistant.access.ask"));
      access.click();
      rows()[1].click();
      q<HTMLButtonElement>("[data-accessenable]").click();
      expect(document.querySelector("[data-accessconfirm]")).toBeNull();
      expect(access.textContent).toBe(tr("assistant.access.full"));
      expect(access.getAttribute("data-access")).toBe("full");
      await ask("two");
      access.click();
      rows()[0].click();
      expect(document.querySelector("[data-accessconfirm]"), "Ask first needs no dialog").toBeNull();
      await ask("three");
      const bodies = sent("/api/llm/assistant/stream") as Record<string, unknown>[];
      expect(bodies.map((b) => b.access)).toEqual(["ask", "full", "ask"]);
      expect(bodies[1]).toMatchObject({ runId: 33 });
    } finally {
      document.removeEventListener("click", closer);
    }
  });

  it("takes off only the server's own approval note", () => {
    const lead = accessNotes.APPROVAL_LEAD;
    expect(accessNotes.withoutApprovalNote("go" + lead + "runs without asking: read; asks the human first: operate, configure, exec, secret")).toBe("go");
    expect(accessNotes.withoutApprovalNote("go" + lead + "runs without asking: read, operate, exec; asks the human first: configure, secret")).toBe("go");
    expect(accessNotes.withoutApprovalNote("plain words")).toBe("plain words");
    for (const words of ["everything", "none", "runs without asking: read, secret; asks the human first: operate"]) {
      const typed = "go" + lead + words;
      expect(accessNotes.withoutApprovalNote(typed), "only the server's exact shape is a note").toBe(typed);
    }
  });

  it("restores the open conversation and says which modules changed since it froze its tools", async () => {
    route = (c) => {
      if (c.path.startsWith("/api/llm/assistant/conversation?")) return [200, { ok: true, runId: 12 }];
      if (c.path === "/api/llm/history/runs/12/dialogue") {
        // The server's notes ride the words; the column shows what the reader typed.
        const typed = "list my tunnels" + accessNotes.APPROVAL_LEAD + "runs without asking: read, operate, configure, exec; asks the human first: secret" + pageTools.PAGE_LEAD + '{"page":"tunnels"}';
        return [200, { runId: 12, turns: [{ seq: 1, at: "2026-11-20T08:00:00Z", role: "user", text: typed }, { seq: 2, at: "2026-11-20T08:00:01Z", role: "assistant", text: "You have two." }], calls: [] }];
      }
      if (c.path.startsWith("/api/llm/assistant/context")) return [200, context({ missing: ["remote"], off: ["mcp"], changed: ["swiss_mcp_list"] })];
      return undefined;
    };
    await openWindow();
    expect(q("#asBody").textContent).toContain("You have two.");
    expect(q("#asBody").textContent).toContain("list my tunnels");
    expect(q("#asBody").textContent).not.toContain("Approval now");
    expect(q("#asBody").textContent).not.toContain("page in front");
    const lines = q("#asModules").textContent || "";
    expect(lines).toContain(tr("assistant.modules.on", { module: "Remote" }));
    expect(lines).toContain(tr("assistant.modules.off", { module: "MCP" }));
    expect(lines).toContain("1 tool changed");
    expect(calls.some((c) => c.path.includes("/api/llm/assistant/context?agent=desk&runId=12"))).toBe(true);
  });

  it("shows no module lines for a conversation not yet started", async () => {
    route = (c) => c.path.startsWith("/api/llm/assistant/context") ? [200, context({ off: ["mcp"] })] : undefined;
    await openWindow();
    expect(q("#asModules").textContent).toBe("");
  });

  it("puts an approval card under its tool's line and settles it cancelled on Stop", async () => {
    const wire = liveBody();
    route = (c) => c.path === "/api/llm/assistant/stream" ? [200, { __live: wire.body }] : undefined;
    await openWindow();
    await ask("restart github");
    wire.push("run", { runId: 44, agent: "desk", continued: false, task: "assistant", mode: "native" });
    wire.push("tool", { name: "swiss_mcp_restart", arguments: JSON.stringify({ name: "github" }) });
    wire.push("approve", { id: "c-1", tool: "swiss_mcp_restart", module: "mcp", effect: "operate", label: "Restart", args: { name: "github" } });
    await settle();
    const card = q("[data-ask=approve]");
    const line = q("#asBody [data-latool=swiss_mcp_restart]");
    expect(line.nextElementSibling?.contains(card), "the card stands under the call").toBe(true);
    q<HTMLButtonElement>("#asSend").click(); // the box is empty while it streams: Stop
    await settle();
    expect(sent("/api/llm/agents/test/cancel")).toEqual([{ runId: 44 }]);
    expect(card.dataset.outcome).toBe("cancelled");
    wire.end();
  });

  it("opens the secret dialog once when a request arrives live, and its card settles as the dialog ends", async () => {
    const wire = liveBody();
    route = (c) => c.path === "/api/llm/assistant/stream" ? [200, { __live: wire.body }] : undefined;
    await openWindow();
    await ask("add a github token");
    wire.push("run", { runId: 47, agent: "desk", continued: false, task: "assistant" });
    wire.push("tool", { name: "swiss_secret_request", arguments: JSON.stringify({ name: "github-token" }) });
    wire.push("secret", { id: "s-1", name: "github-token", purpose: "for the MCP server", usedBy: [], group: null, exists: false });
    await settle();
    const card = q("[data-ask=secret]");
    expect(q("#asBody [data-latool=swiss_secret_request]").nextElementSibling?.contains(card)).toBe(true);
    expect(document.querySelectorAll("[data-secretdialog]"), "the dialog is up without a click").toHaveLength(1);
    expect(document.activeElement).toBe(q("[data-secretvalue]"));
    expect(q<HTMLButtonElement>("[data-askstore]").disabled, "the card waits on the dialog").toBe(true);
    q<HTMLButtonElement>("[data-secretdecline]").click();
    await settle();
    expect(sent("/api/llm/assistant/calls/s-1")).toEqual([{ decision: "declined" }]);
    expect(card.dataset.outcome).toBe("declined");
    expect(document.querySelector("[data-secretdialog]")).toBeNull();
    wire.end();
  });

  it("names the page in front on a send, and answers a page call over the calls route", async () => {
    const wire = liveBody();
    route = (c) => c.path === "/api/llm/assistant/stream" ? [200, { __live: wire.body }] : undefined;
    await openWindow();
    await ask("what is on screen");
    const [body] = sent("/api/llm/assistant/stream") as { page?: string }[];
    expect(body.page).toBe(registry.activePage()?.id);
    wire.push("run", { runId: 45, agent: "desk", continued: false, task: "assistant" });
    wire.push("tool", { name: "page_context", arguments: "{}" });
    wire.push("page", { id: "p-1", name: "page_context", args: {} });
    await settle();
    const [answer] = sent("/api/llm/assistant/calls/p-1") as { decision: string; result: { pages: { id: string }[] } }[];
    expect(answer.decision).toBe("result");
    expect(answer.result.pages.length, "the pages this panel has").toBeGreaterThan(0);
    expect(q("#asBody [data-latool=page_context]")).toBeTruthy();
    expect(document.querySelector("#asBody [data-ask]"), "a page call asks the reader nothing").toBeNull();
    wire.end();
  });

  it("tells what a data_ask staged in one line per console while Data is not in front", async () => {
    const wire = liveBody();
    route = (c) => c.path === "/api/llm/assistant/stream" ? [200, { __live: wire.body }] : undefined;
    await openWindow();
    expect(registry.activePage()?.id).not.toBe("data");
    await ask("tidy the posts on mm");
    wire.push("run", { runId: 46, agent: "desk", continued: false, task: "assistant", mode: "native" });
    wire.push("tool", { name: "data_ask", arguments: JSON.stringify({ conn: "mm", question: "tidy the posts" }) });
    wire.push("db", { kind: "run", conn: "mm", sql: "SELECT id FROM posts", tab: "Report", tabId: "report" });
    wire.push("db", { kind: "stage", conn: "mm", sql: "-- Retitle\nUPDATE posts SET title = 'x'", tab: "Report", tabId: "report" });
    wire.push("db", { kind: "stage", conn: "mm", sql: "-- Retitle\nUPDATE posts SET title = 'y'", tab: "Report", tabId: "report" });
    wire.push("db", { kind: "console", conn: "mm", sql: "DELETE FROM posts WHERE id = 'p2'", tab: "Cleanup", tabId: "c-1", create: true });
    wire.push("db", { kind: "console", conn: "mm", tab: "Empty", tabId: "c-2", create: true });
    wire.push("db", { kind: "stage", conn: "mm", sql: "SELECT 1" });
    await settle();
    const lines = Array.from(document.querySelectorAll("#asBody [data-asstaged]")).map((n) => n.textContent || "");
    expect(lines.length, "one line per console, kept current").toBe(3);
    expect(lines[0]).toContain(tr("assistant.data.staged.other", { n: 2, tab: "Report", conn: "mm" }));
    expect(lines[1]).toContain(tr("assistant.data.staged.one", { n: 1, tab: "Cleanup", conn: "mm" }));
    expect(lines[2], "no named console is the Agent console").toContain(tr("assistant.data.staged.one", { n: 1, tab: "Agent", conn: "mm" }));
    expect(q("#asBody").textContent, "the statements stay on the Data page").not.toContain("UPDATE");
    install("zh-CN", zh);
    expect(tr("assistant.data.staged.other", { n: 2, tab: "Report", conn: "mm" })).toBe("已在 mm 的控制台 Report 暂存 2 条语句");
    wire.end();
  });

  it("tells the db agent's steps under the data_ask line as it works, by tool alone", async () => {
    const wire = liveBody();
    route = (c) => c.path === "/api/llm/assistant/stream" ? [200, { __live: wire.body }] : undefined;
    await openWindow();
    await ask("how many posts on mm");
    wire.push("run", { runId: 48, agent: "desk", continued: false, task: "assistant", mode: "native" });
    wire.push("tool", { name: "data_ask", arguments: JSON.stringify({ conn: "mm", question: "How many posts are there?" }) });
    await settle();
    const holder = q("#asBody [data-latool=data_ask]");
    expect(holder.querySelector(".fl-sum")?.textContent, "the question, as prose").toContain("How many posts are there?");
    expect(holder.textContent, "an awaited result runs, it is not checked").toContain(tr("llm.stream.running"));
    wire.push("db", { kind: "step", conn: "mm", tool: "list_tables" });
    wire.push("db", { kind: "stepDone", conn: "mm", tool: "list_tables", ok: true, ms: 12 });
    wire.push("db", { kind: "step", conn: "mm", tool: "run_sql" });
    wire.push("db", { kind: "run", conn: "mm", sql: "SELECT count(*) FROM posts", tab: "Report", tabId: "report" });
    wire.push("db", { kind: "stepDone", conn: "mm", tool: "run_sql", ok: false, ms: 1500 });
    wire.push("db", { kind: "step", conn: "mm", tool: "run_sql" });
    await settle();
    const steps = q("#asBody [data-asdbsteps=mm]");
    expect(holder.nextElementSibling, "right under the data_ask line").toBe(steps);
    const lines = Array.from(steps.querySelectorAll<HTMLElement>(".fl-step"));
    expect(lines.map((n) => n.dataset.asdbstep)).toEqual(["list_tables", "run_sql", "run_sql"]);
    expect(lines[0].textContent).toContain(fmtMs(12));
    expect(lines[0].classList.contains("live")).toBe(false);
    expect(lines[1].textContent, "a failure is tagged").toContain(tr("llm.history.toolError"));
    expect(lines[2].classList.contains("live"), "the call in flight shimmers").toBe(true);
    expect(q("#asBody").textContent, "no statement in the window").not.toContain("SELECT");
    wire.push("toolResult", { name: "data_ask", ok: true, text: "{\"ok\":true}", ms: 2000 });
    await settle();
    expect(steps.querySelectorAll(".fl-step.live").length, "the data_ask answered: nothing in flight").toBe(0);
    install("zh-CN", zh);
    expect(tr("llm.stream.running")).toBe("运行中……");
    wire.end();
  });

  it("keeps a refused steer editable and removes it when the stream takes it", async () => {
    const wire = liveBody();
    let rejected = true;
    const steer = "/api/llm/agents/test/steer";
    route = (c) => {
      if (c.path === "/api/llm/assistant/stream") return [200, { __live: wire.body }];
      if (c.path === steer && rejected) return [409, { error: "inbox is full", code: "full" }];
      return undefined;
    };
    await openWindow();
    await ask("check the demo");
    wire.push("run", { runId: 52, agent: "desk" });
    await settle();
    await ask("also count the rows");
    const row = q(".chat-queue-row");
    const steerNow = (): void => q<HTMLButtonElement>('.chat-queue-row button[aria-label="' + tr("ui.chat.queueSteer") + '"]').click();
    steerNow();
    await settle();
    expect(row.hasAttribute("data-steered")).toBe(false);
    expect(row.textContent).toContain("also count the rows");
    rejected = false;
    steerNow();
    await settle();
    expect(row.hasAttribute("data-steered")).toBe(true);
    const body = { runId: 52, id: row.dataset.queued, text: "also count the rows" };
    expect(sent(steer)).toEqual([body, body]);
    wire.push("steer", { id: body.id, text: body.text });
    wire.push("done", { ok: true, runId: 52 });
    wire.end();
    await settle();
    expect(row.isConnected).toBe(false);
    expect(q("#asBody [data-assteered]").textContent).toContain(body.text);
  });

  it("says a refusal in its own sentence", async () => {
    route = (c) => c.path === "/api/llm/assistant/stream" ? [409, { error: "freeze unreadable", code: "assistant.freeze" }] : undefined;
    await openWindow();
    await ask("again");
    expect(q("#asBody").textContent).toContain(tr("served.assistantFreeze"));
  });

  it("hands a message holding a credential back to the box, and keeps it out of the column", async () => {
    const words = "use token ghp_abcdefghijklmnopqrstuvwxyz0123456789";
    route = (c) => c.path === "/api/llm/assistant/stream" ? [400, { error: "looks like a secret", code: "prompt.secret" }] : undefined;
    await openWindow();
    await ask(words);
    expect(q<HTMLTextAreaElement>("#asAsk").value).toBe(words);
    expect(q("#asBody").textContent).not.toContain("ghp_");
    expect(q("#asGuard").hidden, "the paste guard says why it did not go").toBe(false);
    expect(q("#asGuard").textContent).toContain(tr("assistant.guard.said"));
  });

  it("reads its lines in Chinese", async () => {
    install("zh-CN", zh);
    route = (c) => {
      if (c.path.startsWith("/api/llm/assistant/conversation?")) return [200, { ok: true, runId: 12 }];
      if (c.path === "/api/llm/history/runs/12/dialogue") return [200, { runId: 12, turns: [], calls: [] }];
      if (c.path.startsWith("/api/llm/assistant/context")) return [200, context({ off: ["mcp"] })];
      return undefined;
    };
    await openWindow();
    expect(q("#asAccess").textContent).toBe("先问我");
    const line = q("#asModules").textContent || "";
    expect(line).toBe(tr("assistant.modules.off", { module: "MCP" }));
    expect(line).not.toBe("MCP is off: its tools answer module off");
  });
});
