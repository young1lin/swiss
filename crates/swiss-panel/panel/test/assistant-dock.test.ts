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

/* SPEC §panel.assistant: the dock the shell mounts over every page. The floating button (the
   ui/float.ts mechanism) toggles on a click, drags past 4 px and snaps to the nearer side, is
   clamped into the viewport, and works with no storage at all. The assistant's dock shows only
   while the llm module serves, reads nothing until the window opens, toggles on Ctrl+Shift+Space
   except inside a terminal, and repaints its name in the reader's language. */

import { afterAll, beforeAll, beforeEach, describe, expect, it } from "vitest";
import { readFileSync } from "node:fs";
import { join, dirname } from "node:path";
import { fileURLToPath } from "node:url";
import { install, paintChrome, tr } from "../src/i18n.js";
import zh from "../src/locales/zh.js";
import { floatDock } from "../src/ui/index.js";
import { h } from "../src/h.js";

const here = dirname(fileURLToPath(import.meta.url));

function shellSkeleton(): string {
  const html = readFileSync(join(here, "..", "..", "src", "admin_assets", "index.html"), "utf8");
  const ids = Array.from(html.matchAll(/id="([a-zA-Z0-9_-]+)"/g)).map((m) => m[1]);
  return Array.from(new Set(ids)).map((id) => '<div id="' + id + '"></div>').join("");
}

interface Call { method: string; path: string }
let calls: Call[] = [];
let llm = { enabled: true, state: "active" };

function inventory(): unknown {
  return {
    revision: 1,
    plugins: [{ id: "llm", kind: "builtin", label: "LLM", version: "1", ...llm, configRevision: 1, pages: [] }],
    pages: [],
  };
}

function answer(c: Call): [number, unknown] {
  if (c.path === "/api/plugins") return [200, inventory()];
  if (c.path === "/api/llm/status") return [200, { serving: true, providers: [], catalog: {}, agents: [] }];
  return [200, { ok: true }];
}

const prevFetch = Object.getOwnPropertyDescriptor(globalThis, "fetch");
Object.assign(globalThis, {
  fetch: (url: string, opts?: RequestInit): Promise<unknown> => {
    const call: Call = { method: (opts && opts.method) || "GET", path: String(url) };
    calls.push(call);
    const [code, json] = answer(call);
    return Promise.resolve({
      status: code, ok: code >= 200 && code < 300, statusText: "", body: null,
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

async function settle(): Promise<void> {
  for (let i = 0; i < 20; i++) await new Promise((r) => setTimeout(r, 0));
}

function q<T extends HTMLElement = HTMLElement>(sel: string): T {
  const found = document.querySelector<T>(sel);
  if (!found) throw new Error("no " + sel);
  return found;
}

function pointer(el: HTMLElement, type: string, x: number, y: number): void {
  el.dispatchEvent(new PointerEvent(type, { clientX: x, clientY: y, button: 0, pointerId: 1, bubbles: true }));
}

/** A press from (x0, y0) to (x1, y1) and its release, then the click the browser follows with. */
function drag(el: HTMLElement, x0: number, y0: number, x1: number, y1: number): void {
  pointer(el, "pointerdown", x0, y0);
  pointer(el, "pointermove", x1, y1);
  pointer(el, "pointerup", x1, y1);
  el.click();
}

const KEY = "test.float";

function fresh(): ReturnType<typeof floatDock> {
  const d = floatDock({ key: KEY, id: "floatWin", icon: "sparkles", label: "Float", body: h("div"), size: { w: 420, h: 640 }, min: { w: 320, h: 400 } });
  document.body.append(d.button, d.win);
  return d;
}

const stored = (): Record<string, unknown> => JSON.parse(localStorage.getItem(KEY) || "{}") as Record<string, unknown>;

beforeEach(() => {
  install("en", null);
  localStorage.clear();
  calls = [];
  Object.assign(window, { innerWidth: 1200, innerHeight: 800 });
});

describe("the floating button (SPEC §panel.assistant)", () => {
  it("disposes its elements and stops responding to resize", () => {
    const d = fresh();
    const top = d.button.style.top;
    d.dispose();
    expect(d.button.isConnected).toBe(false);
    expect(d.win.isConnected).toBe(false);
    Object.assign(window, { innerHeight: 180 });
    window.dispatchEvent(new Event("resize"));
    expect(d.button.style.top).toBe(top);
  });

  it("toggles on a press that moves under 4 px", () => {
    const d = fresh();
    drag(d.button, 1100, 600, 1102, 601);
    expect(d.isOpen(), "a 2 px wobble is a click").toBe(true);
    expect(d.button.getAttribute("aria-expanded")).toBe("true");
    d.button.click();
    expect(d.isOpen()).toBe(false);
  });

  it("drags past 4 px, snaps to the nearer side, and the drag's click does not toggle", () => {
    const d = fresh();
    drag(d.button, 1100, 600, 100, 300);
    expect(d.isOpen(), "the click after a drag is the drag's").toBe(false);
    expect(d.button.dataset.side).toBe("left");
    expect(stored().side).toBe("left");
    drag(d.button, 100, 300, 1000, 300);
    expect(d.button.dataset.side).toBe("right");
  });

  it("keeps the button inside the viewport, even dragged past its top", () => {
    const d = fresh();
    drag(d.button, 1100, 600, 1100, -5000);
    const y = stored().y as number;
    expect(y).toBeGreaterThanOrEqual(0);
    expect(y).toBeLessThanOrEqual(1);
    Object.assign(window, { innerHeight: 300 });
    window.dispatchEvent(new Event("resize"));
    const top = parseFloat(d.button.style.top);
    expect(top).toBeGreaterThanOrEqual(0);
    expect(top + 44).toBeLessThanOrEqual(300);
  });

  it("resizes from its inner side, its top and the corner, and keeps what it painted", () => {
    const d = fresh();
    d.open();
    const win = d.win;
    const grip = (cls: string): HTMLElement => win.querySelector<HTMLElement>("." + cls) as HTMLElement;
    // jsdom lays nothing out: the window's box is what place() painted.
    win.getBoundingClientRect = (): DOMRect => ({ width: parseFloat(win.style.width), height: parseFloat(win.style.height) } as DOMRect);
    expect(win.style.width).toBe("420px");
    // Docked right, the inner side is the left one: a drag to the left widens it.
    drag(grip("float-side"), 700, 400, 600, 300);
    expect(win.style.width).toBe("520px");
    expect(win.style.height, "the side leaves the height").toBe("640px");
    drag(grip("float-top"), 700, 100, 650, 60);
    expect(win.style.height).toBe("680px");
    expect(win.style.width, "the top leaves the width").toBe("520px");
    drag(grip("float-corner"), 600, 100, 650, 150);
    expect([win.style.width, win.style.height]).toEqual(["470px", "630px"]);
    expect([stored().w, stored().h]).toEqual([470, 630]);
    drag(grip("float-side"), 600, 400, 2000, 400);
    expect(win.style.width, "never under the least width").toBe("320px");
  });

  it("works with no storage: the default place, a toggle that still toggles", () => {
    const prev = Object.getOwnPropertyDescriptor(window, "localStorage");
    Object.defineProperty(window, "localStorage", { configurable: true, get: () => { throw new Error("blocked"); } });
    try {
      const d = fresh();
      expect(d.button.dataset.side).toBe("right");
      d.button.click();
      expect(d.isOpen()).toBe(true);
      drag(d.button, 1100, 600, 100, 300);
      expect(d.button.dataset.side).toBe("left");
    } finally {
      if (prev) Object.defineProperty(window, "localStorage", prev);
    }
  });
});

describe("the assistant's dock (SPEC §panel.assistant)", () => {
  beforeAll(async () => {
    llm = { enabled: true, state: "active" };
    await registry.reloadPluginInventory();
    dock.mountAssistant();
  });

  const root = (): HTMLElement => q("#assistantDock");
  const button = (): HTMLButtonElement => q<HTMLButtonElement>("#assistantDock .float-btn");

  it("reads nothing until the window opens, then reads the agents", async () => {
    expect(root().hidden).toBe(false);
    expect(q("#assistantWin").childElementCount, "an empty placeholder and the three grips").toBe(4);
    expect(document.querySelector("#asPane"), "the pane is built on the first open").toBeNull();
    button().click();
    await settle();
    expect(document.querySelector("#asPane")).not.toBeNull();
    expect(calls.map((c) => c.path)).toContain("/api/llm/status");
    button().click();
  });

  it("shows only while the llm module serves", async () => {
    llm = { enabled: true, state: "failed" };
    await registry.reloadPluginInventory();
    expect(root().hidden).toBe(true);
    llm = { enabled: false, state: "stopped" };
    await registry.reloadPluginInventory();
    expect(root().hidden).toBe(true);
    llm = { enabled: true, state: "active" };
    await registry.reloadPluginInventory();
    expect(root().hidden).toBe(false);
  });

  it("mirrors the page tools to WebMCP while the llm module serves, where the browser offers it", async () => {
    const seen: Array<{ name: string; signal: AbortSignal }> = [];
    llm = { enabled: false, state: "stopped" };
    await registry.reloadPluginInventory();
    Object.defineProperty(document, "modelContext", {
      configurable: true,
      value: { registerTool: (tool: { name: string }, o: { signal: AbortSignal }) => { seen.push({ name: tool.name, signal: o.signal }); return Promise.resolve(); } },
    });
    try {
      llm = { enabled: true, state: "active" };
      await registry.reloadPluginInventory();
      expect(seen.filter((s) => !s.signal.aborted).map((s) => s.name)).toEqual(["page_context", "page_navigate", "page_act"]);
      llm = { enabled: false, state: "stopped" };
      await registry.reloadPluginInventory();
      expect(seen.every((s) => s.signal.aborted)).toBe(true);
    } finally {
      Reflect.deleteProperty(document, "modelContext");
      llm = { enabled: true, state: "active" };
      await registry.reloadPluginInventory();
    }
  });

  it("toggles on Ctrl+Shift+Space, but not from inside a terminal", async () => {
    const key = (target: EventTarget): void => {
      target.dispatchEvent(new KeyboardEvent("keydown", { key: " ", code: "Space", ctrlKey: true, shiftKey: true, bubbles: true }));
    };
    key(document.body);
    await settle();
    expect(button().getAttribute("aria-expanded")).toBe("true");
    key(document.body);
    expect(button().getAttribute("aria-expanded")).toBe("false");
    const term = h("div", { class: "xterm" }, h("textarea"));
    document.body.appendChild(term);
    key(term.querySelector("textarea") as HTMLElement);
    expect(button().getAttribute("aria-expanded"), "a terminal's keys are its shell's").toBe("false");
    term.remove();
  });

  it("folds on Esc", async () => {
    button().click();
    await settle();
    q("#asAsk").dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    expect(button().getAttribute("aria-expanded")).toBe("false");
  });

  it("names itself in the reader's language", () => {
    install("zh-CN", zh);
    paintChrome();
    expect(button().getAttribute("aria-label")).toBe(tr("assistant.open"));
    expect(button().getAttribute("aria-label")).toContain("助手");
    expect(q("#assistantWin").getAttribute("aria-label")).toContain("助手");
  });
});
