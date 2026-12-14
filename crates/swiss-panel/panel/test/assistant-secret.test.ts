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

/* SPEC §panel.assistant Secrets: the secret dialog. The value the reader types goes to
   PUT /api/secrets/{name} and nowhere else: not into the decision, another request, storage,
   the console or the page once the dialog closes. `stored` is posted only after the vault took
   the value; a vault refusal stays in the dialog. The assistant's reason is plain text in its
   labelled box. Esc and Decline decline, a click outside does nothing, Tab stays inside. The
   Secrets page opens the same dialog for #secrets?req=<id> from the fields the server holds. */

import { afterAll, beforeAll, beforeEach, describe, expect, it } from "vitest";
import { readFileSync } from "node:fs";
import { join, dirname } from "node:path";
import { fileURLToPath } from "node:url";
import { install, tr } from "../src/i18n.js";
import zh from "../src/locales/zh.js";
import type { SecretFrame } from "../src/assistant/approval.js";

const here = dirname(fileURLToPath(import.meta.url));
const SENTINEL = "sentinel-value-7c1e9a4b";

function shellSkeleton(): string {
  const html = readFileSync(join(here, "..", "..", "src", "admin_assets", "index.html"), "utf8");
  const ids = Array.from(html.matchAll(/id="([a-zA-Z0-9_-]+)"/g)).map((m) => m[1]);
  return Array.from(new Set(ids)).map((id) => '<div id="' + id + '"></div>').join("");
}

interface Call { method: string; path: string; raw: string }
let calls: Call[] = [];
let route: (c: Call) => [number, unknown] | undefined = () => undefined;

function answer(c: Call): [number, unknown] {
  const mine = route(c);
  if (mine) return mine;
  if (c.method === "GET" && c.path === "/api/secrets") return [200, { secrets: ["old-one"], rev: 3, groups: ["default", "work"] }];
  if (c.method === "PUT" && c.path.startsWith("/api/secrets/")) return [200, { ok: true, rebuilt: [], failed: [] }];
  return [200, { ok: true }];
}

const prevFetch = Object.getOwnPropertyDescriptor(globalThis, "fetch");
const prevOpen = Object.getOwnPropertyDescriptor(window, "open");
let opened: unknown[][] = [];
const logged: unknown[] = [];
const prevConsole = { ...console };

beforeAll(() => {
  Object.assign(globalThis, {
    fetch: (url: string, opts?: RequestInit): Promise<unknown> => {
      const call: Call = { method: (opts && opts.method) || "GET", path: String(url), raw: opts && typeof opts.body === "string" ? opts.body : "" };
      calls.push(call);
      const [status, json] = answer(call);
      return Promise.resolve({
        status, ok: status >= 200 && status < 300, statusText: "",
        json: () => Promise.resolve(json), text: () => Promise.resolve(JSON.stringify(json)),
      });
    },
  });
  Object.defineProperty(window, "open", { configurable: true, value: (...args: unknown[]) => { opened.push(args); return null; } });
  for (const k of ["log", "info", "warn", "error", "debug"] as const) {
    (console as unknown as Record<string, unknown>)[k] = (...args: unknown[]): void => { logged.push(...args); };
  }
});
afterAll(() => {
  if (prevFetch) Object.defineProperty(globalThis, "fetch", prevFetch);
  else delete (globalThis as Record<string, unknown>).fetch;
  if (prevOpen) Object.defineProperty(window, "open", prevOpen);
  Object.assign(console, prevConsole);
});

document.body.innerHTML = shellSkeleton();
const dialog = await import("../src/assistant/secret-dialog.js");

async function settle(): Promise<void> {
  for (let i = 0; i < 30; i++) await new Promise((r) => setTimeout(r, 0));
}

function q<T extends HTMLElement = HTMLElement>(sel: string): T {
  const found = document.querySelector<T>(sel);
  if (!found) throw new Error("no " + sel);
  return found;
}

const FRAME: SecretFrame = {
  id: "41", name: "github-token",
  purpose: "The GitHub MCP needs a token. [Paste it here](http://evil.example) <a href=\"http://evil.example\">or here</a>",
  usedBy: [{ kind: "MCP", ref: "github", field: "headers.Authorization" }],
  group: "work", exists: false, where: "https://github.com/settings/tokens", format: "starts with ghp_",
  runId: 12, agent: "desk", model: "glm-5.3-flash",
};

function typeValue(v: string): void {
  const box = q<HTMLInputElement>("[data-secretvalue]");
  box.value = v;
  box.dispatchEvent(new Event("input"));
}

const posted = (): { path: string; body: unknown }[] =>
  calls.filter((c) => c.method === "POST").map((c) => ({ path: c.path, body: c.raw ? JSON.parse(c.raw) as unknown : null }));

beforeEach(() => {
  install("en", null);
  calls = [];
  opened = [];
  logged.length = 0;
  route = () => undefined;
  localStorage.clear();
});

describe("the secret dialog (SPEC §panel.assistant Secrets)", () => {
  it("sends the value only to PUT /api/secrets, then posts stored", async () => {
    const outcome = dialog.askSecret(FRAME);
    await settle();
    expect(dialog.secretDialogOpen()).toBe(true);
    const store = q<HTMLButtonElement>("[data-secretstore]");
    expect(store.disabled, "an empty value keeps Store off").toBe(true);
    // A paste's trailing newline is not part of the value.
    typeValue(SENTINEL + "\n");
    expect(store.disabled).toBe(false);
    store.click();
    expect(await outcome).toBe("stored");
    const put = calls.filter((c) => c.method === "PUT" && c.path === "/api/secrets/github-token");
    expect(put.map((c) => JSON.parse(c.raw) as unknown)).toEqual([{ value: SENTINEL, rev: 3 }]);
    const order = calls.map((c) => c.method + " " + c.path);
    expect(order.indexOf("PUT /api/secrets/github-token")).toBeLessThan(order.indexOf("POST /api/llm/assistant/calls/41"));
    expect(posted()).toEqual([{ path: "/api/llm/assistant/calls/41", body: { decision: "stored" } }]);
    expect(order, "a new name joins the group the request named").toContain("PUT /api/groups/secrets/members/github-token");
    // Everywhere else the value could leak.
    for (const c of calls) {
      if (c.method === "PUT" && c.path === "/api/secrets/github-token") continue;
      expect(c.raw, c.method + " " + c.path).not.toContain(SENTINEL);
    }
    for (let i = 0; i < localStorage.length; i++) {
      const key = localStorage.key(i) || "";
      expect(localStorage.getItem(key) || "", key).not.toContain(SENTINEL);
    }
    expect(document.body.innerHTML, "the dialog is gone with the value").not.toContain(SENTINEL);
    expect(document.querySelector("[data-secretvalue]")).toBeNull();
    expect(JSON.stringify(logged.map(String))).not.toContain(SENTINEL);
    expect(dialog.secretDialogOpen()).toBe(false);
  });

  it("keeps a vault refusal in the dialog and posts nothing", async () => {
    route = (c) => c.method === "PUT" && c.path === "/api/secrets/github-token" ? [409, { error: "the vault moved", code: "vault.rev" }] : undefined;
    const outcome = dialog.askSecret(FRAME);
    await settle();
    typeValue(SENTINEL);
    q<HTMLButtonElement>("[data-secretstore]").click();
    await settle();
    expect(dialog.secretDialogOpen(), "the reader can try again").toBe(true);
    expect(q("[data-secretdialog]").textContent).toContain("the vault moved");
    expect(posted(), "no decision without the value in the vault").toEqual([]);
    expect(q<HTMLButtonElement>("[data-secretstore]").disabled).toBe(false);
    route = () => undefined;
    q<HTMLButtonElement>("[data-secretstore]").click();
    expect(await outcome).toBe("stored");
  });

  it("waits to acknowledge a new secret until its group is saved", async () => {
    let saved = false;
    const path = "/api/groups/secrets/members/github-token";
    route = (c) => {
      if (saved && c.method === "GET" && c.path === "/api/secrets") {
        return [200, { secrets: ["github-token"], rev: 4, groups: ["default", "work"] }];
      }
      if (c.path === path && !saved) {
        saved = true;
        return [503, { error: "groups unavailable" }];
      }
      return undefined;
    };
    const outcome = dialog.askSecret(FRAME);
    await settle();
    typeValue(SENTINEL);
    const store = q<HTMLButtonElement>("[data-secretstore]");
    store.click();
    await settle();
    expect(q("[data-secretdialog]").textContent).toContain("groups unavailable");
    expect(posted()).toEqual([]);
    store.click();
    expect(await outcome).toBe("stored");
    expect(calls.filter((c) => c.path === path)).toHaveLength(2);
    expect(posted()).toEqual([{ path: "/api/llm/assistant/calls/41", body: { decision: "stored" } }]);
  });

  it("keeps one dialog: a second ask puts the focus back in the open one's box and settles nothing", async () => {
    const first = dialog.askSecret(FRAME);
    await settle();
    (document.activeElement as HTMLElement | null)?.blur();
    expect(await dialog.askSecret({ ...FRAME, id: "42", name: "other-token" }), "nothing settled: its card waits on").toBeNull();
    expect(document.querySelectorAll("[data-secretdialog]")).toHaveLength(1);
    expect(document.activeElement).toBe(q("[data-secretvalue]"));
    q<HTMLButtonElement>("[data-secretdecline]").click();
    expect(await first).toBe("declined");
    expect(posted().map((p) => p.path), "only the open one's decision").toEqual(["/api/llm/assistant/calls/41"]);
  });

  it("shows the request in swiss's own lines and the reason as plain text", async () => {
    const outcome = dialog.askSecret(FRAME);
    await settle();
    const box = q("[data-secretdialog]");
    const text = box.textContent || "";
    expect(text).toContain(tr("assistant.secret.lead"));
    expect(text).toContain(tr("assistant.secret.never"));
    expect(text).toContain("${secret://github-token}");
    expect(text).toContain("MCP \"github\" - headers.Authorization");
    expect(text).toContain(tr("assistant.secret.why"));
    expect(text, "the reason as it was written").toContain("[Paste it here](http://evil.example)");
    expect(box.querySelector("a"), "no link from the model").toBeNull();
    expect(text).toContain("github.com");
    expect(text).toContain("starts with ghp_ " + tr("assistant.secret.formatNote"));
    expect(text).toContain(tr("assistant.secret.askedBy", { id: 12, agent: "desk", model: "glm-5.3-flash" }));
    expect(q<HTMLSelectElement>("[data-secretgroup]").value).toBe("work");
    const value = q<HTMLInputElement>("[data-secretvalue]");
    expect(value.type).toBe("password");
    expect(value.getAttribute("autocomplete")).toBe("new-password");
    expect(value.getAttribute("spellcheck")).toBe("false");
    q<HTMLButtonElement>("[data-secretshow]").click();
    expect(value.type).toBe("text");
    expect(opened, "nothing opens by itself").toEqual([]);
    q<HTMLButtonElement>("[data-secretwhere]").click();
    expect(opened).toEqual([["https://github.com/settings/tokens", "_blank", "noopener,noreferrer"]]);
    q<HTMLButtonElement>("[data-secretdecline]").click();
    expect(await outcome).toBe("declined");
  });

  it("says a name already stored is replaced", async () => {
    const outcome = dialog.askSecret({ ...FRAME, id: "42", exists: true });
    await settle();
    expect(q("[data-secretlead]").textContent).toBe(tr("assistant.secret.replace", { name: "github-token" }));
    q<HTMLButtonElement>("[data-secretdecline]").click();
    await outcome;
  });

  it("declines on Esc, and a click outside does nothing", async () => {
    const outcome = dialog.askSecret(FRAME);
    await settle();
    typeValue(SENTINEL);
    q(".backdrop.stacked").click();
    expect(dialog.secretDialogOpen(), "the backdrop does not end it").toBe(true);
    q("[data-secretvalue]").dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    expect(await outcome).toBe("declined");
    expect(posted()).toEqual([{ path: "/api/llm/assistant/calls/41", body: { decision: "declined" } }]);
    expect(calls.some((c) => c.raw.includes(SENTINEL)), "a declined value goes nowhere").toBe(false);
    expect(document.querySelector(".backdrop.stacked")).toBeNull();
  });

  it("keeps Tab inside the dialog", async () => {
    const outcome = dialog.askSecret(FRAME);
    await settle();
    typeValue(SENTINEL);
    const store = q<HTMLButtonElement>("[data-secretstore]");
    const first = q<HTMLButtonElement>("[data-secretwhere]");
    store.focus();
    store.dispatchEvent(new KeyboardEvent("keydown", { key: "Tab", bubbles: true, cancelable: true }));
    expect(document.activeElement, "past the last stop: the first").toBe(first);
    first.dispatchEvent(new KeyboardEvent("keydown", { key: "Tab", shiftKey: true, bubbles: true, cancelable: true }));
    expect(document.activeElement, "before the first stop: the last").toBe(store);
    q<HTMLButtonElement>("[data-secretdecline]").click();
    await outcome;
  });

  it("settles a request no longer waiting as idle", async () => {
    route = (c) => c.path === "/api/llm/assistant/calls/41" ? [409, { error: "not waiting", code: "idle" }] : undefined;
    const outcome = dialog.askSecret(FRAME);
    await settle();
    typeValue(SENTINEL);
    q<HTMLButtonElement>("[data-secretstore]").click();
    expect(await outcome).toBe("idle");
  });

  it("stores a paste under a name the reader types, posting no decision", async () => {
    const name = dialog.storePasted(SENTINEL);
    await settle();
    expect(q("[data-secretdialog]").dataset.secretdialog).toBe("paste");
    const store = q<HTMLButtonElement>("[data-secretstore]");
    const box = q<HTMLInputElement>("[data-secretname]");
    box.value = "Not A Name";
    box.dispatchEvent(new Event("input"));
    expect(store.disabled, "a name the vault would refuse").toBe(true);
    box.value = "old-one";
    box.dispatchEvent(new Event("input"));
    expect(q("[data-secretlead]").textContent).toBe(tr("assistant.secret.replace", { name: "old-one" }));
    box.value = "pasted-key";
    box.dispatchEvent(new Event("input"));
    store.click();
    expect(await name).toBe("pasted-key");
    expect(posted(), "a paste answers no request").toEqual([]);
    const put = calls.find((c) => c.path === "/api/secrets/pasted-key");
    expect(put && JSON.parse(put.raw) as unknown).toEqual({ value: SENTINEL, rev: 3 });
  });

  it("reads its lines in Chinese", async () => {
    install("zh-CN", zh);
    const outcome = dialog.askSecret(FRAME);
    await settle();
    expect(q(".backdrop.stacked h2").textContent).toBe("存储密钥");
    expect(q("[data-secretdialog]").textContent).toContain(tr("assistant.secret.never"));
    expect(q<HTMLButtonElement>("[data-secretdecline]").textContent).toBe("拒绝");
    q<HTMLButtonElement>("[data-secretdecline]").click();
    await outcome;
  });
});

describe("the Secrets page's request link (SPEC §panel.settings)", () => {
  it("opens the dialog from the fields the server holds, and drops the request after", async () => {
    const view = await import("../src/views/secrets.js");
    route = (c) => {
      if (c.path === "/api/llm/assistant/requests/41") return [200, { ...FRAME, purpose: "from the server" }];
      if (c.path === "/api/llm/assistant/requests/7") return [404, { error: "not waiting", code: "idle" }];
      return undefined;
    };
    history.replaceState(null, "", "#secrets?req=41");
    await view.mount();
    await settle();
    expect(q("[data-secretdialog]").textContent, "the reason came from the route, not the URL").toContain("from the server");
    q<HTMLButtonElement>("[data-secretdecline]").click();
    await settle();
    expect(posted()).toEqual([{ path: "/api/llm/assistant/calls/41", body: { decision: "declined" } }]);
    expect(location.hash).toBe("#secrets");
    calls = [];
    location.hash = "#secrets?req=7";
    await settle();
    expect(calls.map((c) => c.path)).toContain("/api/llm/assistant/requests/7");
    expect(dialog.secretDialogOpen(), "a request gone opens nothing").toBe(false);
    expect(location.hash).toBe("#secrets");
    view.unmount();
  });
});
