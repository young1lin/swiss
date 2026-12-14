/* Copyright 2026 young1lin. Licensed under the Apache License, Version 2.0. */
// @vitest-environment happy-dom

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import * as system from "../src/views/system.js";
import { adoptCarry, followAssistantMove, followGateway, storageCarry } from "../src/port-follow.js";
import { install } from "../src/i18n.js";
import { setCurrentView } from "../src/ui-state.js";

/* SPEC §host.port, the panel's half: the System page's port row and its sheet, the storage a
   move carries, and the page following the gateway to its new origin. */

interface Posted { path: string; body: Record<string, unknown> }
const posts: Posted[] = [];
const health: string[] = [];
/** What GET /api/gateway/port answers; `last` is the record the hand-off filed. */
let portDoc: Record<string, unknown> = {};
let moveReply: { status: number; body: unknown } = { status: 202, body: {} };
let carryReply: unknown = { storage: null };
/** Which origins answer /health right now. */
let up: { here: boolean; there: boolean } = { here: true, there: false };
const nav = { assign: vi.fn(), reload: vi.fn() };

function toastText(): string {
  return document.getElementById("toast")?.textContent ?? "";
}

beforeEach(() => {
  install("en", null);
  setCurrentView("system");
  document.body.innerHTML = '<main id="pane"></main><div id="sheet" hidden></div><div id="toast"></div>';
  posts.length = 0; health.length = 0;
  portDoc = { port: 19998, url: "http://127.0.0.1:19998", moving: null, last: null };
  moveReply = { status: 202, body: { from: 19998, port: 19996, url: "http://127.0.0.1:19996", clients: false, restarting: true } };
  carryReply = { storage: null };
  up = { here: true, there: false };
  nav.assign.mockReset(); nav.reload.mockReset();
  localStorage.clear();
  vi.stubGlobal("location", { protocol: "http:", hostname: "127.0.0.1", port: "19998", pathname: "/", search: "", hash: "#system", ...nav });
  vi.stubGlobal("fetch", async (path: string, init?: RequestInit) => {
    if (path.endsWith("/health")) {
      health.push(path);
      const answers = path.startsWith("http://127.0.0.1:19996") ? up.there : up.here;
      if (!answers) throw new TypeError("Failed to fetch");
      return new Response("", { status: 200 });
    }
    if (init?.method === "POST") {
      posts.push({ path, body: JSON.parse(String(init.body)) as Record<string, unknown> });
      if (path === "/api/gateway/port") return new Response(JSON.stringify(moveReply.body), { status: moveReply.status });
      return new Response(JSON.stringify({ port: 19996, url: "http://127.0.0.1:19996" }));
    }
    if (path === "/api/gateway/port") return new Response(JSON.stringify(portDoc));
    if (path === "/api/gateway/port/carry") return new Response(JSON.stringify(carryReply));
    if (path === "/api/autostart" || path === "/api/user-path") return new Response(JSON.stringify({ enabled: false, detail: "d", command: "c", dir: "/bin" }));
    if (path === "/api/skills") return new Response(JSON.stringify({ skills: [] }));
    return new Response("{}", { status: 404 });
  });
});
afterEach(() => {
  // A new follow retires the one a test left polling.
  up = { here: true, there: true };
  system.unmount();
  vi.unstubAllGlobals();
});

async function openSheet(): Promise<void> {
  await system.mount();
  const change = document.querySelector<HTMLButtonElement>("#system-port");
  expect(change).not.toBeNull();
  change?.click();
  expect(document.querySelector("#port-new")).not.toBeNull();
}

describe("System gateway port row", () => {
  it("names the address and one Change button, and is absent without an answer", () => {
    const row = system.portRowNode({ port: 19998, url: "http://127.0.0.1:19998", moving: null });
    expect(row?.textContent).toContain("Gateway port");
    expect(row?.textContent).toContain("http://127.0.0.1:19998");
    expect(row?.querySelector<HTMLButtonElement>("#system-port")?.disabled).toBe(false);
    expect(system.portRowNode(null)).toBeNull();
  });

  it("says where a move is going and holds the button while it runs", () => {
    const row = system.portRowNode({ port: 19998, url: "http://127.0.0.1:19998", moving: 19996 });
    expect(row?.textContent).toContain("Moving to port 19996");
    expect(row?.querySelector<HTMLButtonElement>("#system-port")?.disabled).toBe(true);
  });
});

describe("System port sheet", () => {
  it("posts the port, the client choice and this origin's storage, then follows the gateway", async () => {
    localStorage.setItem("swiss.theme", "dark");
    const ipc = { postMessage: vi.fn() };
    vi.stubGlobal("__SWISS_DESKTOP__", true);
    vi.stubGlobal("ipc", ipc);
    await openSheet();
    const input = document.querySelector<HTMLInputElement>("#port-new")!;
    expect(input.value).toBe("19998");
    input.value = "19996";
    document.querySelector<HTMLInputElement>("#port-clients")!.checked = false;
    document.querySelector<HTMLButtonElement>("#port-confirm")!.click();
    await vi.waitFor(() => { expect(posts).toHaveLength(1); });
    expect(posts[0]).toEqual({ path: "/api/gateway/port", body: { port: 19996, clients: false, carry: { "swiss.theme": "dark" } } });
    await vi.waitFor(() => { expect(document.getElementById("pane")?.textContent).toContain("Moving to port 19996"); });
    expect(document.getElementById("sheet")?.hidden).toBe(true);
    expect(toastText()).toBe("Moving to port 19996");
    up.there = true;
    await vi.waitFor(() => { expect(ipc.postMessage).toHaveBeenCalledWith("move:19996"); }, { timeout: 4000 });
    expect(health).toContain("http://127.0.0.1:19996/health");
    expect(nav.assign).not.toHaveBeenCalled();
  });

  it("checks the range itself and posts nothing for a port the gateway cannot take", async () => {
    await openSheet();
    document.querySelector<HTMLInputElement>("#port-new")!.value = "80";
    document.querySelector<HTMLButtonElement>("#port-confirm")!.click();
    expect(toastText()).toContain("1024 to 65535");
    expect(posts).toHaveLength(0);
  });

  it("says a refusal in the panel's words and leaves the sheet to try again", async () => {
    moveReply = { status: 409, body: { error: "port 19996 is in use", code: "port.busy", params: { port: 19996 } } };
    await openSheet();
    document.querySelector<HTMLInputElement>("#port-new")!.value = "19996";
    const confirm = document.querySelector<HTMLButtonElement>("#port-confirm")!;
    confirm.click();
    await vi.waitFor(() => { expect(toastText()).toBe("Port 19996 is in use or reserved on this machine. Pick another."); });
    expect(confirm.disabled).toBe(false);
    expect(document.getElementById("sheet")?.hidden).toBe(false);
    expect(health).toHaveLength(0);
  });
});

describe("Following the gateway (SPEC §host.port)", () => {
  it("opens the same page on the new origin in a browser tab", async () => {
    up.there = true;
    followGateway(19996);
    await vi.waitFor(() => { expect(nav.assign).toHaveBeenCalledWith("http://127.0.0.1:19996/#system"); });
  });

  it("says the move came back when the old gateway answers again after it went", async () => {
    portDoc = { ...portDoc, last: { to: 19996, back: true } };
    const failed = vi.fn();
    up.here = false;
    followGateway(19996, { onFailed: failed });
    await vi.waitFor(() => { expect(health.filter((h) => h === "/health").length).toBeGreaterThan(0); });
    up.here = true;
    await vi.waitFor(() => { expect(failed).toHaveBeenCalled(); }, { timeout: 4000 });
    expect(toastText()).toContain("did not start on port 19996, so it is back on this one");
    expect(nav.assign).not.toHaveBeenCalled();
  });

  it("an assistant's move signs in there and hands the storage over before following", async () => {
    localStorage.setItem("swiss.lang", "zh");
    up.there = true;
    // The text is what the model read: the route's body inside the tools' envelope.
    followAssistantMove(JSON.stringify({ ok: true, result: { from: 19998, port: 19996, url: "http://127.0.0.1:19996/", clients: false, restarting: true } }));
    await vi.waitFor(() => { expect(nav.assign).toHaveBeenCalled(); });
    expect(posts).toEqual([{ path: "/api/gateway/port/follow", body: { carry: { "swiss.lang": "zh" } } }]);
    expect(toastText()).toContain("Moving to port 19996");
  });

  it("an assistant's answer without a port moves nothing", () => {
    followAssistantMove("not json");
    followAssistantMove(JSON.stringify({ ok: false, error: "port.busy" }));
    // A bare body is not what the tools hand the model; only the envelope moves the page.
    followAssistantMove(JSON.stringify({ from: 19998, port: 19996 }));
    expect(posts).toHaveLength(0);
  });
});

describe("The carried storage (SPEC §host.port)", () => {
  it("takes the storage a move handed over in place of this origin's, then reloads", async () => {
    localStorage.setItem("left.over", "1");
    carryReply = { storage: { "swiss.theme": "dark", "swiss.lang": "zh" } };
    expect(await adoptCarry()).toBe(true);
    expect(storageCarry()).toEqual({ "swiss.theme": "dark", "swiss.lang": "zh" });
    expect(nav.reload).toHaveBeenCalledTimes(1);
  });

  it("leaves storage alone and does not reload when nothing was carried", async () => {
    localStorage.setItem("swiss.theme", "light");
    expect(await adoptCarry()).toBe(false);
    expect(storageCarry()).toEqual({ "swiss.theme": "light" });
    expect(nav.reload).not.toHaveBeenCalled();
  });
});
