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

/* SPEC §panel.assistant: the paste guard. A message the server refuses as holding a credential
   (400 prompt.secret with the span as UTF-8 byte offsets) goes back to the box with the span
   selected, and a line under it says why and offers Store as a secret. That opens the secret
   dialog with the value in it and a name to type; the value goes only to PUT /api/secrets,
   and the span becomes its reference for the reader to send again. */

import { afterAll, beforeAll, beforeEach, describe, expect, it } from "vitest";
import { readFileSync } from "node:fs";
import { join, dirname } from "node:path";
import { fileURLToPath } from "node:url";
import { install, tr } from "../src/i18n.js";
import zh from "../src/locales/zh.js";

const here = dirname(fileURLToPath(import.meta.url));
const TOKEN = "ghp_abcdefghijklmnopqrstuvwxyz0123456789";
// Characters before the token that are wider in UTF-8 than in UTF-16, and one past the BMP.
const WORDS = "用这个 🔑 token: " + TOKEN + " please";

function shellSkeleton(): string {
  const html = readFileSync(join(here, "..", "..", "src", "admin_assets", "index.html"), "utf8");
  const ids = Array.from(html.matchAll(/id="([a-zA-Z0-9_-]+)"/g)).map((m) => m[1]);
  return Array.from(new Set(ids)).map((id) => '<div id="' + id + '"></div>').join("");
}

/** The span the server would name: byte offsets into the prompt as UTF-8. */
function byteSpan(text: string, part: string): { start: number; end: number } {
  const enc = new TextEncoder();
  const start = enc.encode(text.slice(0, text.indexOf(part))).length;
  return { start, end: start + enc.encode(part).length };
}

interface Call { method: string; path: string; raw: string }
let calls: Call[] = [];
let refuse = true;
let pauseStream: Promise<void> | null = null;

const INVENTORY = {
  revision: 1,
  plugins: [{ id: "llm", kind: "builtin", label: "LLM", version: "1", enabled: true, state: "active", configRevision: 1, pages: [] }],
  pages: [],
};
const STATUS = { serving: true, providers: [], embedding: null, catalog: {}, defaultPrompts: {}, telemetry: {}, agents: [{ name: "desk", runtime: "swiss-assistant", provider: "p", model: "m" }] };

function answer(c: Call): [number, unknown] {
  if (c.path === "/api/plugins") return [200, INVENTORY];
  if (c.path === "/api/llm/status") return [200, STATUS];
  if (c.path.startsWith("/api/llm/assistant/conversation?")) return [200, { ok: true, runId: null }];
  if (c.path === "/api/secrets" && c.method === "GET") return [200, { secrets: [], rev: 3, groups: ["default"] }];
  if (c.path === "/api/llm/assistant/stream" && refuse) {
    const prompt = (JSON.parse(c.raw) as { prompt: string }).prompt;
    return [400, { error: "a credential (github) spans bytes", code: "prompt.secret", span: byteSpan(prompt, TOKEN) }];
  }
  if (c.path === "/api/llm/assistant/stream") return [400, { error: "this assistant is already streaming", code: "busy" }];
  return [200, { ok: true }];
}

const prevFetch = Object.getOwnPropertyDescriptor(globalThis, "fetch");
beforeAll(() => {
  Object.assign(globalThis, {
    fetch: async (url: string, opts?: RequestInit): Promise<unknown> => {
      const call: Call = { method: (opts && opts.method) || "GET", path: String(url), raw: opts && typeof opts.body === "string" ? opts.body : "" };
      calls.push(call);
      if (call.path === "/api/llm/assistant/stream" && pauseStream) await pauseStream;
      const [status, json] = answer(call);
      return {
        status, ok: status >= 200 && status < 300, statusText: "", body: null,
        json: () => Promise.resolve(json), text: () => Promise.resolve(JSON.stringify(json)),
      };
    },
  });
});
afterAll(() => {
  if (prevFetch) Object.defineProperty(globalThis, "fetch", prevFetch);
  else delete (globalThis as Record<string, unknown>).fetch;
});

document.body.innerHTML = shellSkeleton();
const registry = await import("../src/page-registry.js");
const dock = await import("../src/assistant/dock.js");
const win = await import("../src/assistant/window.js");

async function settle(): Promise<void> {
  for (let i = 0; i < 30; i++) await new Promise((r) => setTimeout(r, 0));
}

function q<T extends HTMLElement = HTMLElement>(sel: string): T {
  const found = document.querySelector<T>(sel);
  if (!found) throw new Error("no " + sel);
  return found;
}

const box = (): HTMLTextAreaElement => q<HTMLTextAreaElement>("#asAsk");

async function refused(): Promise<void> {
  const dockBtn = q<HTMLButtonElement>("#assistantDock .float-btn");
  if (dockBtn.getAttribute("aria-expanded") !== "true") dockBtn.click();
  await settle();
  box().value = WORDS;
  q<HTMLButtonElement>("#asSend").click();
  await settle();
}

beforeAll(async () => {
  await registry.reloadPluginInventory();
  dock.mountAssistant();
});

beforeEach(() => {
  install("en", null);
  const dockBtn = q<HTMLButtonElement>("#assistantDock .float-btn");
  if (dockBtn.getAttribute("aria-expanded") === "true") dockBtn.click();
  calls = [];
  refuse = true;
  pauseStream = null;
  win.assistantForget();
});

describe("the paste guard (SPEC §panel.assistant)", () => {
  it("keeps the words in the box with the credential selected, and says why", async () => {
    await refused();
    expect(box().value).toBe(WORDS);
    const at = WORDS.indexOf(TOKEN);
    expect([box().selectionStart, box().selectionEnd], "byte offsets read as the box's own").toEqual([at, at + TOKEN.length]);
    expect(q("#asGuard").hidden).toBe(false);
    expect(q("#asGuard").textContent).toContain(tr("assistant.guard.said"));
    expect(q("#asBody").textContent, "the column keeps no turn of the words").not.toContain(TOKEN);
  });

  it("stores the span as a secret and writes its reference in its place", async () => {
    await refused();
    q<HTMLButtonElement>("[data-asguardstore]").click();
    await settle();
    expect(q("[data-secretdialog]").dataset.secretdialog).toBe("paste");
    expect(q<HTMLInputElement>("[data-secretvalue]").value, "the value is prefilled").toBe(TOKEN);
    expect(q<HTMLInputElement>("[data-secretvalue]").type).toBe("password");
    const name = q<HTMLInputElement>("[data-secretname]");
    name.value = "gh-token";
    name.dispatchEvent(new Event("input"));
    const before = calls.length;
    q<HTMLButtonElement>("[data-secretstore]").click();
    await settle();
    expect(box().value).toBe(WORDS.replace(TOKEN, "${secret://gh-token}"));
    expect(q("#asGuard").hidden, "the guard is done").toBe(true);
    const after = calls.slice(before);
    const put = after.filter((c) => c.method === "PUT" && c.path === "/api/secrets/gh-token");
    expect(put.map((c) => JSON.parse(c.raw) as unknown)).toEqual([{ value: TOKEN, rev: 3 }]);
    for (const c of after) {
      if (c === put[0]) continue;
      expect(c.raw, c.method + " " + c.path).not.toContain(TOKEN);
    }
    expect(after.some((c) => c.path.startsWith("/api/llm/assistant/calls/")), "a paste answers no request").toBe(false);
    // The reader sends again: the reference goes, the value does not.
    refuse = false;
    calls = [];
    q<HTMLButtonElement>("#asSend").click();
    await settle();
    const sent = calls.filter((c) => c.path === "/api/llm/assistant/stream");
    expect(sent.length).toBe(1);
    expect(sent[0].raw).toContain("${secret://gh-token}");
    expect(sent[0].raw).not.toContain(TOKEN);
  });

  it("leaves the words as they are when the reader cancels", async () => {
    await refused();
    q<HTMLButtonElement>("[data-asguardstore]").click();
    await settle();
    q<HTMLButtonElement>("[data-secretdecline]").click();
    await settle();
    expect(box().value).toBe(WORDS);
    expect(q("#asGuard").hidden, "the guard stays for another try").toBe(false);
    expect(calls.some((c) => c.method === "PUT"), "nothing stored").toBe(false);
  });

  it("finds the span again when the words moved", async () => {
    await refused();
    box().value = "first: " + WORDS;
    q<HTMLButtonElement>("[data-asguardstore]").click();
    await settle();
    const name = q<HTMLInputElement>("[data-secretname]");
    name.value = "gh-token";
    name.dispatchEvent(new Event("input"));
    q<HTMLButtonElement>("[data-secretstore]").click();
    await settle();
    expect(box().value).toBe("first: " + WORDS.replace(TOKEN, "${secret://gh-token}"));
  });

  it("keeps a newer draft when an earlier send is refused", async () => {
    let release = (): void => {};
    pauseStream = new Promise<void>((resolve) => { release = resolve; });
    await refused();
    box().value = "a newer draft";
    release();
    await settle();
    expect(box().value).toBe("a newer draft");
    expect(q(".chat-queue-row").textContent).toContain(WORDS);
    expect(q("#asBody").textContent).not.toContain(TOKEN);
  });

  it("says why in Chinese", async () => {
    install("zh-CN", zh);
    await refused();
    expect(q("#asGuard").textContent).toContain("这看起来像凭据，发送会让它进入对话记录。");
    expect(q("[data-asguardstore]").textContent).toBe(tr("assistant.guard.store"));
  });
});
