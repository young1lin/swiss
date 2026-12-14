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

/* SPEC §panel.assistant WebMCP: where the browser offers document.modelContext, the page's reach
   is mirrored there - the three page tools and each action the page in front offers - and runs
   through the window's own page calls. A page's actions are withdrawn when it leaves and the next
   page's register when it lands; mirrorOff withdraws everything, and a tool of a page that left
   is not run on the page that replaced it. Without modelContext nothing registers. */

import { afterEach, beforeEach, describe, expect, it } from "vitest";
import type { PageAction, PageModule } from "../src/types/dom.js";

const mirror = await import("../src/assistant/webmcp.js");
const { mirrorOff, mirrorOn, toolName } = mirror;
type MirrorDeps = import("../src/assistant/webmcp.js").MirrorDeps;
type ModelContext = import("../src/assistant/webmcp.js").ModelContext;
type WebTool = import("../src/assistant/webmcp.js").WebTool;
type WebAnswer = import("../src/assistant/webmcp.js").WebAnswer;

interface FakePage { id: string; title: string; module: PageModule; controller: AbortController }
interface Registered { tool: WebTool; signal: AbortSignal }

const PAGES = [{ id: "mcps", title: "MCP" }, { id: "tunnels", title: "Tunnels" }];
let front: FakePage | null = null;
let modules: Record<string, PageModule> = {};
let landed: Array<() => void> = [];
let registered: Registered[] = [];
let context: ModelContext | null = null;
let ran: Array<{ name: string; input: unknown }> = [];

function action(name: string, over: Partial<PageAction> = {}): PageAction {
  return {
    name,
    description: "Do " + name,
    inputSchema: { type: "object", properties: { name: { type: "string" } }, required: ["name"], additionalProperties: false },
    annotations: { readOnlyHint: true, untrustedContentHint: false },
    execute: async (input: unknown) => { ran.push({ name, input }); return { did: name, input }; },
    ...over,
  };
}

/** The registry lands a page: the one before leaves (its signal aborts), then watchers hear it. */
function land(id: string): void {
  front?.controller.abort();
  const row = PAGES.find((p) => p.id === id)!;
  front = { id, title: row.title, module: modules[id] || {}, controller: new AbortController() };
  for (const fn of landed) fn();
}

const deps: MirrorDeps = {
  here: () => (front ? { id: front.id, title: front.title, module: front.module, signal: front.controller.signal } : null),
  pages: () => PAGES,
  go: async (id: string): Promise<void> => { land(id); },
  landed: (fn) => { landed.push(fn); return () => { landed = landed.filter((f) => f !== fn); }; },
  context: () => context,
};

const fake: ModelContext = {
  registerTool: (tool: WebTool, options: { signal: AbortSignal }) => {
    registered.push({ tool, signal: options.signal });
    return Promise.resolve();
  },
};

/** The tools still registered: their signals have not aborted. */
const live = (): string[] => registered.filter((r) => !r.signal.aborted).map((r) => r.tool.name);
const tool = (name: string): Registered => registered.filter((r) => r.tool.name === name).at(-1)!;
const text = (a: WebAnswer): unknown => JSON.parse(a.content[0].text);

beforeEach(() => {
  front = null;
  landed = [];
  registered = [];
  ran = [];
  context = fake;
  modules = {
    mcps: { agentActions: () => [action("open"), action("pick server", { annotations: { readOnlyHint: false, untrustedContentHint: true } })] },
    tunnels: { agentActions: () => [action("open")] },
  };
});
afterEach(() => { mirrorOff(); });

describe("the WebMCP mirror (SPEC §panel.assistant)", () => {
  it("registers nothing where the browser offers no model context", () => {
    context = null;
    land("mcps");
    mirrorOn(deps);
    expect(registered).toEqual([]);
    expect(landed).toEqual([]);
  });

  it("registers the three page tools and the actions of the page in front, with their schemas and hints", () => {
    land("mcps");
    mirrorOn(deps);
    expect(live()).toEqual(["page_context", "page_navigate", "page_act", "mcps_open", "mcps_pick_server"]);
    expect(tool("page_context").tool.annotations).toEqual({ readOnlyHint: true, untrustedContentHint: true });
    expect(tool("page_navigate").tool.inputSchema.required).toEqual(["page"]);
    expect(tool("mcps_open").tool.inputSchema).toEqual(action("open").inputSchema);
    expect(tool("mcps_pick_server").tool.annotations).toEqual({ readOnlyHint: false, untrustedContentHint: true });
    expect(tool("mcps_open").tool.description).toBe("Do open");
    expect(toolName("data.agent", "open console")).toBe("data_agent_open_console");
  });

  it("runs an action through the window's page call and answers in MCP's content shape", async () => {
    land("mcps");
    mirrorOn(deps);
    const done = await tool("mcps_open").tool.execute({ name: "github" });
    expect(done.isError).toBeUndefined();
    expect(text(done)).toEqual({ did: "open", input: { name: "github" } });
    // The action's own schema is checked, as page_act checks it.
    const wrong = await tool("mcps_open").tool.execute({});
    expect(wrong.isError).toBe(true);
    expect(text(wrong)).toMatchObject({ code: "args.invalid", error: "name is required" });
    expect(text(await tool("mcps_open").tool.execute([1]))).toMatchObject({ code: "args.invalid" });
    // An untrusted action's answer is wrapped as the window wraps it.
    expect(text(await tool("mcps_pick_server").tool.execute({ name: "x" }))).toEqual({ untrusted: true, data: { did: "pick server", input: { name: "x" } } });
  });

  it("checks a page tool's arguments as the server does", async () => {
    land("mcps");
    mirrorOn(deps);
    const nav = tool("page_navigate").tool;
    expect(text(await nav.execute({}))).toMatchObject({ code: "args.invalid", error: "page is required" });
    expect(text(await nav.execute({ page: "x".repeat(65) }))).toMatchObject({ code: "args.invalid", error: "page must be 1 to 64 characters" });
    expect(text(await nav.execute({ page: "mcps", extra: 1 }))).toMatchObject({ code: "args.invalid" });
    expect(text(await nav.execute({ page: "nope" }))).toMatchObject({ code: "page.unknown" });
    const ctx = text(await tool("page_context").tool.execute(undefined)) as Record<string, unknown>;
    expect(ctx.page).toEqual({ id: "mcps", title: "MCP" });
  });

  it("withdraws a page's actions when it leaves and registers the next page's", async () => {
    land("mcps");
    mirrorOn(deps);
    const old = tool("mcps_open");
    const went = await tool("page_navigate").tool.execute({ page: "tunnels" });
    expect(text(went)).toEqual({ page: { id: "tunnels", title: "Tunnels" } });
    expect(old.signal.aborted).toBe(true);
    expect(live()).toEqual(["page_context", "page_navigate", "page_act", "tunnels_open"]);
    // A tool of the page that left is not run on the page that replaced it, though both say "open".
    const stale = await old.tool.execute({ name: "github" });
    expect(text(stale)).toMatchObject({ code: "page.changed" });
    expect(ran).toEqual([]);
  });

  it("aborts an action in flight when its page leaves", async () => {
    let saw = false;
    modules.mcps = { agentActions: () => [action("wait", {
      inputSchema: { type: "object", properties: {} },
      execute: (_input, { signal }) => new Promise((resolve) => { signal.addEventListener("abort", () => { saw = true; resolve("late"); }, { once: true }); }),
    })] };
    land("mcps");
    mirrorOn(deps);
    const pending = tool("mcps_wait").tool.execute({});
    land("tunnels");
    const answer = await pending;
    expect(saw).toBe(true);
    expect(text(answer)).toMatchObject({ code: "aborted" });
  });

  it("withdraws everything on mirrorOff and registers again on the next mirrorOn", () => {
    land("mcps");
    mirrorOn(deps);
    mirrorOn(deps); // once until mirrorOff
    expect(registered.length).toBe(5);
    mirrorOff();
    expect(live()).toEqual([]);
    expect(landed).toEqual([]);
    mirrorOn(deps);
    expect(live()).toEqual(["page_context", "page_navigate", "page_act", "mcps_open", "mcps_pick_server"]);
  });

  it("keeps the rest when the browser refuses one tool", () => {
    context = { registerTool: (t: WebTool, o: { signal: AbortSignal }) => {
      if (t.name === "page_act") throw new Error("taken");
      registered.push({ tool: t, signal: o.signal });
      return Promise.reject(new Error("later refusal, swallowed"));
    } };
    land("tunnels");
    mirrorOn(deps);
    expect(live()).toEqual(["page_context", "page_navigate", "tunnels_open"]);
  });
});
