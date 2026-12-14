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

/* The Progress page (SPEC §progress.panel): the Overview's sections, the side's project bands,
 * one task's head, track, callout, plan, documents and record, the resume instruction, the
 * state menu, the handoff sheet, a re-read on each PROGRESS.TASK notice, and quiet read off
 * the clock with no request. Driven through the real fetch surface and a fake bus socket.
 * Every project, path and title here is invented. */

import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { installBus, type BusSocket } from "../src/bus/bus.js";
import { create, toBinary } from "../src/bus/codec.js";
import { FrameSchema, Kind, Module, NoticeSchema } from "../src/bus/pb/swiss/bus/v1/bus_pb.js";
import { ProgressSub, ProgressTaskId } from "../src/bus/pb/swiss/bus/v1/progress_pb.js";
import { closeMenu, menuOpen } from "../src/ui/menu.js";
import type * as ProgressView from "../src/views/progress.js";
import type {
  ApiProgressCommit, ApiProgressDetail, ApiProgressImage, ApiProgressList, ApiProgressReport, ApiProgressRow, ApiProgressStep, ApiProgressTask,
} from "../src/types/api.js";

const here = dirname(fileURLToPath(import.meta.url));
let view: typeof ProgressView;
let calls: { method: string; path: string; body?: string }[] = [];
let replies: Record<string, [number, unknown]> = {};
let copied = "";

function shellSkeleton(): string {
  const html = readFileSync(join(here, "..", "..", "src", "admin_assets", "index.html"), "utf8");
  const ids = Array.from(html.matchAll(/id="([a-zA-Z0-9_-]+)"/g)).map((m) => { return m[1]; });
  return Array.from(new Set(ids)).map((id) => { return '<div id="' + id + '"></div>'; }).join("");
}

const NOW = Date.now();
const MIN = 60_000;
const QUIET = 30 * MIN;

function task(o: Partial<ApiProgressTask> & Pick<ApiProgressTask, "id" | "title" | "state">, project: string): ApiProgressTask {
  return Object.assign({
    project: { id: project, name: project }, goal: "", checkout: "~/dev/" + project, branch: "", agent: "codex",
    next: "", caution: "", eta: null, createdAt: NOW - 180 * MIN, updatedAt: NOW - 4 * MIN, reportedAt: NOW - 4 * MIN,
    endedAt: null, rev: 1,
  }, o);
}

function listRow(t: ApiProgressTask, steps: ApiProgressRow["steps"], current: ApiProgressRow["current"]): ApiProgressRow {
  const { goal: _goal, ...rest } = t;
  const done = steps.filter((s) => s.state === "done" || s.state === "skipped").length;
  return Object.assign(rest, { steps, done, total: steps.length, current, docs: 0 });
}

const T3 = task({
  id: "t-3", title: "Report table migration", state: "active", branch: "feat/report-table",
  goal: "Move the report rows into their own table so the export reads them without the joins.",
  next: "Backfill the rows once the schema is settled", caution: "The export job reads the old view until step 3",
  eta: { text: "about 2 h", agent: "codex", at: NOW - 30 * MIN }, rev: 7,
}, "atlas");
const HELD = "Which schema should the report table follow?";
const ROW3 = listRow(T3, [
  { id: "1", title: "Read the brief", state: "done" },
  { id: "2", title: "Write the migration", state: "active" },
  { id: "3", title: "Backfill and switch the export", state: "todo" },
], { id: "2.1", title: "Pick the schema", state: "blocked", now: "", blocker: HELD, parent: { id: "2", title: "Write the migration" } });
const ROW4 = listRow(task({ id: "t-4", title: "Nightly export to the archive", state: "active", agent: "claude", reportedAt: NOW - 47 * MIN }, "orchard"), [
  { id: "1", title: "Map the fields", state: "done" },
  { id: "2", title: "Write the job", state: "done" },
  { id: "3", title: "Run the suite", state: "active" },
  { id: "4", title: "Schedule it", state: "todo" },
], { id: "3", title: "Run the suite", state: "active", now: "running the integration suite", blocker: "", parent: null });
const ROW6 = listRow(task({ id: "t-6", title: "Search index warm-up", state: "active", reportedAt: NOW - 2 * MIN }, "atlas"), [
  { id: "1", title: "Warm the shards", state: "active" },
  { id: "2", title: "Check the hit rate", state: "todo" },
], { id: "1", title: "Warm the shards", state: "active", now: "warming shard 2 of 5", blocker: "", parent: null });
const ROW5 = listRow(task({ id: "t-5", title: "Settings page copy pass", state: "paused", agent: "claude", reportedAt: NOW - 180 * MIN }, "nimbus"), [
  { id: "1", title: "List the strings", state: "done" },
  { id: "2", title: "Rewrite them", state: "todo" },
], null);
const ROW2 = listRow(task({ id: "t-2", title: "Rotate the staging keys", state: "done", reportedAt: NOW - 5 * MIN, endedAt: NOW - 5 * MIN }, "orchard"), [
  { id: "1", title: "Rotate", state: "done" },
  { id: "2", title: "Verify", state: "done" },
], null);

const LIST: ApiProgressList = { now: NOW, quietMs: QUIET, tasks: [ROW3, ROW4, ROW6, ROW5, ROW2] };

function step(o: Partial<ApiProgressStep> & Pick<ApiProgressStep, "id" | "title" | "state">): ApiProgressStep {
  return Object.assign({ parent: null, ord: 1, now: "", result: "", blocker: "", note: "", commits: [], startedAt: null, endedAt: null, rev: 1 }, o);
}

const REPORTS: ApiProgressReport[] = [
  { seq: 8, at: NOW - 4 * MIN, agent: "codex", session: "s-41", kind: "step",
    body: { changes: [{ step: "2.1", title: "Pick the schema", from: "active", to: "blocked", blocker: HELD }] } },
  ...[7, 6, 5, 4, 3, 2].map((seq): ApiProgressReport => ({ seq, at: NOW - (60 - seq) * MIN, agent: "codex", session: "s-41", kind: "report", body: { now: "pass " + seq } })),
  { seq: 1, at: NOW - 180 * MIN, agent: "codex", session: "s-40", kind: "start", body: { steps: 3 } },
];

const DETAIL: ApiProgressDetail = {
  now: NOW, quietMs: QUIET, task: T3, summary: ROW3,
  steps: [
    step({ id: "1", ord: 1, title: "Read the brief", state: "done", result: "two constraints noted", commits: ["a1b2c3d"], startedAt: NOW - 180 * MIN, endedAt: NOW - 162 * MIN }),
    step({ id: "2", ord: 2, title: "Write the migration", state: "active", startedAt: NOW - 160 * MIN }),
    step({ id: "2.1", parent: "2", ord: 1, title: "Pick the schema", state: "blocked", blocker: HELD }),
    step({ id: "2.2", parent: "2", ord: 2, title: "Write the up and down scripts", state: "todo" }),
    step({ id: "3", ord: 3, title: "Backfill and switch the export", state: "todo" }),
  ],
  docs: [{ path: "docs/report-table.md", role: "design", title: "Report table", sha256: "9f86d081884c7d65", bytes: 2048, addedAt: NOW - 180 * MIN, changed: true }],
  reports: REPORTS,
  reportsTotal: REPORTS.length,
};

const text = (sel: string): string => document.querySelector(sel)?.textContent ?? "";
const settle = async (): Promise<void> => {
  for (let i = 0; i < 8; i++) await new Promise((r) => { setTimeout(r, 0); });
};

class Sock implements BusSocket {
  static all: Sock[] = [];
  binaryType: BinaryType = "blob";
  private listeners = new Map<string, Array<(ev: Event) => void>>();
  constructor() { Sock.all.push(this); }
  addEventListener(type: string, listener: (ev: Event) => void): void {
    const list = this.listeners.get(type) ?? [];
    list.push(listener);
    this.listeners.set(type, list);
  }
  removeEventListener(): void { /* unused */ }
  send(): void { /* unused */ }
  close(): void { /* unused */ }
  receive(bytes: Uint8Array): void {
    const copy = new Uint8Array(bytes);
    for (const fn of this.listeners.get("message") ?? []) fn(new MessageEvent("message", { data: copy.buffer }));
  }
}

function armBus(): Sock {
  Sock.all.length = 0;
  installBus({ socket: Sock, random: () => 0.5, reload: () => undefined, info: () => Promise.resolve(), notice: () => undefined, url: "ws://127.0.0.1/api/bus" });
  return Sock.all[Sock.all.length - 1];
}

async function taskNotice(sock: Sock): Promise<void> {
  vi.useFakeTimers();
  try {
    sock.receive(toBinary(FrameSchema, create(FrameSchema, {
      module: Module.PROGRESS, sub: ProgressSub.TASK, id: ProgressTaskId.PROGRESS_TASK_CHANGED,
      kind: Kind.EVENT, seq: 2, key: "", origin: "", body: toBinary(NoticeSchema, create(NoticeSchema, {})),
    })));
    await vi.advanceTimersByTimeAsync(200);
  } finally {
    vi.useRealTimers();
  }
}

function clickMenu(label: string): void {
  const rows = Array.from(document.querySelectorAll<HTMLElement>("#menu button"));
  const row = rows.find((r) => { return r.textContent === label; });
  if (!row) throw new Error("no menu row " + label + " in " + rows.map((r) => r.textContent).join(", "));
  row.click();
}

function menuLabels(): string[] {
  return Array.from(document.querySelectorAll<HTMLElement>("#menu button")).map((r) => r.textContent || "");
}

async function openTask(id = "t-3", _mode = "steps"): Promise<void> {
  history.replaceState(null, "", "#progress?task=" + id);
  await view.mount();
  await settle();
}

beforeAll(async () => {
  Object.assign(globalThis, {
    fetch: (url: string, opts?: RequestInit): Promise<unknown> => {
      const call: { method: string; path: string; body?: string } = { method: (opts && opts.method) || "GET", path: String(url) };
      if (opts && typeof opts.body === "string") call.body = opts.body;
      calls.push(call);
      const [status, json] = replies[(call.method === "GET" ? "" : call.method + " ") + call.path] ?? [500, { error: "no stub for " + call.path }];
      return Promise.resolve({
        status, ok: status >= 200 && status < 300,
        json: () => Promise.resolve(json),
        text: () => Promise.resolve(typeof json === "string" ? json : JSON.stringify(json)),
      });
    },
    confirm: () => { return true; },
  });
  Object.defineProperty(navigator, "clipboard", {
    configurable: true,
    value: { writeText: (t: string): Promise<void> => { copied = t; return Promise.resolve(); } },
  });
  document.body.innerHTML = shellSkeleton();
  view = await import("../src/views/progress.js");
});

beforeEach(() => {
  document.body.innerHTML = shellSkeleton();
  history.replaceState(null, "", "#progress");
  calls = [];
  copied = "";
  replies = { "/api/progress/t-3/handoff?documents=0": [200, "# Report table migration\n\nCheckout: ~/dev/atlas\nNext: backfill"], "/api/progress": [200, LIST], "/api/progress/t-3": [200, DETAIL], "/api/progress/t-3/doc?path=docs%2Freport-table.md": [200, { doc: DETAIL.docs[0], text: "# Migration approach", current: null }] };
  try { localStorage.clear(); } catch { /* no storage in this run */ }
});

afterEach(() => { view.unmount(); });

describe("the Progress page (SPEC §progress.panel)", () => {
  it("renders a saved HTML page with its own CSS and interactions before the execution outline", async () => {
    const doc = { ...DETAIL.docs[0], path: "status.html", role: "page", sha256: "html-v1" };
    const html = '<!doctype html><html><style>body{background:beige}</style><button id="try">Try</button><script>document.querySelector("#try").onclick=()=>document.body.dataset.tried="yes";</script></html>';
    replies["/api/progress/t-3"] = [200, { ...DETAIL, docs: [...DETAIL.docs, doc] }];
    replies["/api/progress/t-3/doc?path=status.html"] = [200, { doc, text: html, current: "Unreported HTML edit" }];
    await openTask();
    const frame = document.querySelector<HTMLIFrameElement>("#pgMain iframe[data-ppage]");
    expect(frame).not.toBeNull();
    expect(frame!.srcdoc).toContain("body{background:beige}");
    expect(frame!.srcdoc).toContain('document.querySelector("#try").onclick');
    expect(frame!.srcdoc).not.toContain("Unreported HTML edit");
    expect(frame!.getAttribute("sandbox")).not.toContain("allow-same-origin");
    expect(frame!.compareDocumentPosition(document.querySelector("[data-pstep='1']")!) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });

  it("renders a task's Markdown goal rather than leaking its markup", async () => {
    replies["/api/progress/t-3"] = [200, { ...DETAIL, task: { ...T3, goal: "**Parity first**\n\n- [x] Small fixture\n- [ ] Canary" } }];
    await openTask();
    expect(text(".doc-lede strong")).toBe("Parity first");
    expect(document.querySelectorAll(".doc-lede input[type=checkbox]")).toHaveLength(2);
    expect(document.querySelector("p.doc-lede > div")).toBeNull();
  });

  it("shows an agent-authored page and its three entry links before the execution outline", async () => {
    const sock = armBus();
    const doc = { ...DETAIL.docs[0], path: "STATUS.md", role: "page", sha256: "page-v1" };
    const body = "## Ready for a walkthrough\n\n| Instance | Entry |\n|---|---|\n" +
      [3082, 3083, 3084].map(p => `| Demo ${p} | [Open ${p}](http://127.0.0.1:${p}/?token=\${secret://demo-${p}}) |`).join("\n");
    replies["/api/progress/t-3"] = [200, { ...DETAIL, docs: [...DETAIL.docs, doc] }];
    replies["/api/progress/t-3/doc?path=STATUS.md"] = [200, { doc, text: body, current: "Unreported disk edit" }];
    await openTask();
    expect(text("[data-ppage] h2")).toBe("Ready for a walkthrough");
    expect(document.querySelectorAll("[data-ppage] a")).toHaveLength(3);
    expect(text("#pgMain")).not.toContain("Unreported disk edit");
    expect(document.querySelector("[data-ppage]")!.compareDocumentPosition(document.querySelector("[data-pstep='1']")!) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    replies["/api/progress/t-3"] = [200, { ...DETAIL, docs: [...DETAIL.docs, { ...doc, sha256: "page-v2" }] }];
    replies["/api/progress/t-3/doc?path=STATUS.md"] = [200, { doc: { ...doc, sha256: "page-v2" }, text: "## Canary passed", current: null }];
    await taskNotice(sock);
    await settle();
    expect(text("[data-ppage] h2")).toBe("Canary passed");
  });

  it("opens a private entry only on a click without receiving its credential", async () => {
    const doc = { ...DETAIL.docs[0], path: "STATUS.md", role: "page", sha256: "page-v1" };
    const href = "http://127.0.0.1:3082/my%20demo?label=a%25b&token=${secret://demo}";
    replies["/api/progress/t-3"] = [200, { ...DETAIL, docs: [doc] }];
    replies["/api/progress/t-3/doc?path=STATUS.md"] = [200, { doc, text: `[Studio](${href})`, current: null }];
    const popup = vi.spyOn(window, "open");
    try {
      await openTask();
      expect(calls.some(c => c.path.endsWith("open-link"))).toBe(false);
      replies["POST /api/progress/t-3/open-link"] = [200, { opened: true }];
      document.querySelector<HTMLAnchorElement>("[data-ppage] a")!.click();
      await settle();
      expect(JSON.parse(calls.find(c => c.path.endsWith("open-link"))!.body!)).toEqual({ path: "STATUS.md", sha256: "page-v1", href });
      expect(popup).not.toHaveBeenCalled();
      expect(text("#toast")).toBe("Opened in your default browser.");
      replies["POST /api/progress/t-3/open-link"] = [400, { code: "progress.invalid", error: "missing reference" }];
      document.querySelector<HTMLAnchorElement>("[data-ppage] a")!.click();
      await settle();
      expect(popup).not.toHaveBeenCalled();
    } finally { popup.mockRestore(); }
  });

  it("says in its own words why a credential link pointing off this machine stayed closed", async () => {
    const doc = { ...DETAIL.docs[0], path: "STATUS.md", role: "page", sha256: "page-v1" };
    const href = "https://example.com/?token=${secret://demo}";
    replies["/api/progress/t-3"] = [200, { ...DETAIL, docs: [doc] }];
    replies["/api/progress/t-3/doc?path=STATUS.md"] = [200, { doc, text: `[Elsewhere](${href})`, current: null }];
    const popup = vi.spyOn(window, "open");
    try {
      await openTask();
      replies["POST /api/progress/t-3/open-link"] = [400, { code: "progress.linkNotLocal", error: "a link with a credential reference opens only on this machine" }];
      document.querySelector<HTMLAnchorElement>("[data-ppage] a")!.click();
      await settle();
      expect(JSON.parse(calls.find(c => c.path.endsWith("open-link"))!.body!).href).toBe(href);
      expect(popup).not.toHaveBeenCalled();
      expect(text("#toast")).toBe("This entry carries a saved credential and points off this machine, so it was not opened. Credential links open only on 127.0.0.1, ::1 or localhost.");
    } finally { popup.mockRestore(); }
  });

  it("shows a legacy title's explicit step number only once without changing unrelated numbers", async () => {
    replies["/api/progress/t-3"] = [200, { ...DETAIL, steps: DETAIL.steps.map(s => ({ ...s, title: s.id === "3" ? "Version 1.1 compatibility" : s.id + " " + s.title })) }];
    await openTask();
    expect(document.querySelector("[data-pstep='2.1'] > .fl-row .fl-title")?.textContent).toBe("Pick the schema");
    expect(document.querySelector("[data-pstep='1'] > .fl-row .fl-title")?.textContent).toBe("Read the brief");
    expect(document.querySelector("[data-pstep='3'] > .fl-row .fl-title")?.textContent).toBe("Version 1.1 compatibility");
  });

  it("ignores a late task-page body after selection changes", async () => {
    await openTask();
    const doc = { ...DETAIL.docs[0], path: "STATUS.md", role: "page", sha256: "page-v1" };
    replies["/api/progress/t-3"] = [200, { ...DETAIL, docs: [doc] }];
    replies["/api/progress/t-3/doc?path=STATUS.md"] = [200, { doc, text: "## Stale page", current: null }];
    replies["/api/progress/t-4"] = [200, { ...DETAIL, task: task({ id: "t-4", title: "Other task", state: "active" }, "orchard"), docs: [], summary: ROW4 }];
    const fetch = globalThis.fetch;
    const release: Array<() => void> = [];
    const spy = vi.spyOn(globalThis, "fetch").mockImplementation((url, init) => {
      const response = fetch(url, init);
      return String(url).includes("doc?path=STATUS.md")
        ? new Promise<Response>(resolve => { release.push(() => { void response.then(resolve); }); }) : response;
    });
    try {
      const pending = view.refresh();
      await settle();
      history.replaceState(null, "", "#progress?task=t-4");
      window.dispatchEvent(new Event("hashchange"));
      await settle();
      for (const finish of release) finish();
      await pending;
      await settle();
      expect(text(".doc-title")).toBe("Other task");
      expect(text("#pgMain")).not.toContain("Stale page");
      expect(document.querySelector("[data-ppage]")).toBeNull();
    } finally { for (const finish of release) finish(); spy.mockRestore(); }
  });

  it("keeps execution readable when a task-page snapshot cannot load", async () => {
    const doc = { ...DETAIL.docs[0], path: "STATUS.md", role: "page", sha256: "page-v1" };
    replies["/api/progress/t-3"] = [200, { ...DETAIL, docs: [doc] }];
    replies["/api/progress/t-3/doc?path=STATUS.md"] = [500, { error: "failed to read snapshot" }];
    await openTask();
    expect(text("#pgMain")).toContain("The task page could not be loaded");
    expect(document.querySelector("[data-pstep='1']")).not.toBeNull();
  });
  it("starts with the prototype task tree, with actions beside the title and details under the current step", async () => {
    await openTask();
    expect(document.querySelector(".doc-top .doc-acts [data-pcopy]")).not.toBeNull();
    expect(document.querySelector("[data-pview]")).toBeNull();
    expect(document.querySelector("[data-pplan]")).toBeNull();
    expect(document.querySelector("[data-pcontext]")).toBeNull();
    expect(text("[data-pstep='2'] > .fl-body > .kv")).toContain(T3.next);
    expect(text("[data-pstep='2.1'] > .fl-body")).not.toContain(T3.next);
    expect(text("[data-pstep='2'] > .fl-body")).toContain(T3.caution);
    expect(document.querySelector("[data-pdocrow]")).not.toBeNull();
    expect(document.querySelector("[data-preport]")).not.toBeNull();
  });

  it("copies portable context by default and can include the saved document contents", async () => {
    replies["/api/progress/t-3/handoff?documents=0"] = [200, "# Context\n\nCheckout: C:/work/atlas\n\n## Documents\n- plan: docs/PLAN.md\nNext: backfill\n"];
    replies["/api/progress/t-3/handoff"] = [200, "# Context\n\nCheckout: C:/work/atlas\n\n## Saved document text\nFull portable plan reasoning\n"];
    await openTask();
    document.querySelector<HTMLElement>("[data-pcopy]")!.click();
    await settle();
    expect(copied).toContain("C:/work/atlas");
    expect(copied).toContain("docs/PLAN.md");
    expect(copied).toContain("swiss progress resume t-3");
    expect(copied).not.toContain("Full portable plan reasoning");
    document.querySelector<HTMLElement>("[data-pmore]")!.click();
    clickMenu("Preview handoff");
    await settle();
    document.querySelector<HTMLInputElement>("[data-pinclude]")!.click();
    await settle();
    document.querySelector<HTMLElement>("#sheet [data-pcopy]")!.click();
    await settle();
    expect(copied).toContain("Full portable plan reasoning");
  });

  it("keeps a quiet task's last reported action in one readable place", async () => {
    // SPEC §progress.panel: the silence warning does not repeat the full action paragraph.
    const said = "Comparing invoice and audit records before choosing a safe publication protocol.";
    const current = { ...ROW3.current!, state: "active" as const, blocker: "", now: said };
    replies["/api/progress/t-3"] = [200, { ...DETAIL,
      task: { ...T3, reportedAt: NOW - 45 * MIN }, summary: { ...ROW3, current },
      steps: DETAIL.steps.map((s) => s.id === "2.1" ? { ...s, state: "active", blocker: "", now: said } : s),
    }];
    await openTask();
    expect(text("#pgMain .step-call")).toContain("No report for");
    expect(text("#pgMain").split(said)).toHaveLength(2);
  });

  it("prefers the latest explicit plan and honestly shows a free-form task with no execution outline", async () => {
    // SPEC §progress.plan: narrative planning does not require manufacturing a checklist.
    const doc = { ...DETAIL.docs[0]!, path: "PLAN.md", role: "plan" as const, sha256: "new-plan", addedAt: NOW };
    const old = { ...doc, path: "old-plan.md", sha256: "old-plan", addedAt: NOW - MIN };
    replies["/api/progress/t-3"] = [200, { ...DETAIL, steps: [], docs: [...DETAIL.docs, old, doc], summary: { ...ROW3, current: null, total: 0, done: 0 } }];
    replies["/api/progress/t-3/doc?path=PLAN.md"] = [200, { doc, text: "# Approach\n\nInvestigate publication guarantees before choosing the migration protocol.", current: null }];
    await openTask("t-3", "plan");
    expect(text("#pgMain")).not.toContain("0/0");
    document.querySelector<HTMLElement>(".sec-tools [data-pdoc]")!.click();
    await settle();
    expect(text("#sheet")).toContain("Investigate publication guarantees");
    expect(text("#pgMain .step-track")).toContain("No execution steps reported yet");
    expect(text("#pgMain .step-track")).not.toContain("step 0 of 0");
    expect(calls.some((c) => c.path.includes("old-plan.md"))).toBe(false);
  });

  it("keeps execution first and reads the latest saved plan on demand after a bus update", async () => {
    const path = "notes/approach.md";
    const doc = { path, role: "design" as const, title: "Approach", sha256: "aaa", bytes: 120, addedAt: NOW, changed: false };
    const body = "# Why this order\n\nFix **authorization first**, then issue credentials.";
    replies["/api/progress/t-3"] = [200, { ...DETAIL, docs: [doc] }];
    replies["/api/progress/t-3/doc?path=" + encodeURIComponent(path)] = [200, { doc, text: body, current: null }];
    const sock = armBus();
    await openTask();
    expect(document.querySelector(".fl.multiline")).not.toBeNull();
    expect(document.querySelector("[data-pview]")).toBeNull();
    expect(calls.some((c) => c.path.includes("/doc?"))).toBe(false);
    const moved = { ...doc, sha256: "bbb" };
    replies["/api/progress/t-3"] = [200, { ...DETAIL, docs: [moved] }];
    replies["/api/progress/t-3/doc?path=" + encodeURIComponent(path)] = [200, { doc: moved, text: body + "\n\nUpdated decision.", current: null }];
    await taskNotice(sock);
    await settle();
    document.querySelector<HTMLElement>(".sec-tools [data-pdoc]")!.click();
    await settle();
    expect(text("#sheet")).toContain("Updated decision.");
    expect(document.querySelector("#sheet strong")?.textContent).toBe("authorization first");
  });

  it("opens the whole current path at any depth and keeps the top-level position", async () => {
    const grandchild: ApiProgressStep = { ...DETAIL.steps[0]!, id: "2.1.1", parent: "2.1", title: "Grandchild", state: "active" };
    const leaf: ApiProgressStep = { ...grandchild, id: "2.1.1.1", parent: "2.1.1", title: "Deep leaf", state: "blocked", blocker: HELD };
    const steps = DETAIL.steps.map((s) => s.id === "2.1" ? Object.assign({}, s, { state: "active" as const, blocker: "" }) : s);
    steps.push(grandchild, leaf);
    const current = { id: leaf.id, title: leaf.title, state: leaf.state, now: "", blocker: HELD, parent: { id: grandchild.id, title: grandchild.title } };
    replies["/api/progress/t-3"] = [200, Object.assign({}, DETAIL, { steps, summary: Object.assign({}, ROW3, { current }) })];
    await openTask();
    expect(text("#pgMain .step-track")).toContain("step 2 of 3");
    expect(document.querySelector("[data-fl-id='2.1.1.1'] .fl-title")?.textContent).toBe("Deep leaf");
    for (const id of ["2", "2.1", "2.1.1"]) {
      expect(document.querySelector("[data-fl-id='" + id + "'] > .fl-row .fl-sum")?.getAttribute("aria-expanded")).toBe("true");
    }
    const root = document.querySelector<HTMLElement>("[data-fl-id='2'] > .fl-row .fl-sum")!;
    root.click();
    expect(root.getAttribute("aria-expanded")).toBe("false");
    root.click();
    expect(document.querySelector("[data-fl-id='2.1.1.1'] .fl-title")?.textContent).toBe("Deep leaf");
  });

  it("opens the first action when the current step id has not changed", async () => {
    const sock = armBus();
    const current = { id: "3", title: "Backfill and switch the export", state: "todo" as const, now: "", blocker: "", parent: null };
    const bare = { ...DETAIL, task: { ...T3, next: "", caution: "" }, summary: { ...ROW3, current } };
    replies["/api/progress/t-3"] = [200, bare];
    await openTask();
    expect(document.querySelector("[data-pstep='3']")!.classList.contains("leaf")).toBe(true);
    replies["/api/progress/t-3"] = [200, { ...bare, summary: { ...ROW3, current: { ...current, state: "active", now: "First actual action" } }, steps: DETAIL.steps.map(s => s.id === "3" ? { ...s, state: "active", now: "First actual action" } : s) }];
    await taskNotice(sock);
    await settle();
    expect(text("[data-pstep='3'] > .fl-body")).toContain("First actual action");
  });

  it("shows the complete source even when a document contains nested Markdown fences", async () => {
    const source = "# Saved plan\n\n````markdown\n# Quoted heading\n- [x] Quoted checkbox\n````\nTail";
    replies["/api/progress/t-3/doc?path=docs%2Freport-table.md"] = [200, { doc: DETAIL.docs[0], text: source, current: null }];
    await openTask();
    document.querySelector<HTMLElement>("[data-pdoc]")!.click();
    await settle();
    document.querySelector<HTMLElement>("[data-pdocmode='source']")!.click();
    expect(text("#sheet pre code")).toBe(source);
    expect(document.querySelector("#sheet .md h1")).toBeNull();
  });

  it("opens a newly current step after a bus report while respecting a manual fold on unchanged work", async () => {
    const sock = armBus();
    await openTask();
    document.querySelector<HTMLElement>("[data-pstep='2'] > .fl-row .fl-sum")!.click();
    await taskNotice(sock);
    await settle();
    expect(document.querySelector("[data-pstep='2']")!.classList.contains("open")).toBe(false);
    const current = { id: "3", title: "Backfill and switch the export", state: "active" as const, now: "Verifying backfill", blocker: "", parent: null };
    replies["/api/progress/t-3"] = [200, { ...DETAIL, summary: { ...ROW3, current }, steps: DETAIL.steps.map(s => s.id === "3" ? { ...s, state: "active", now: current.now } : s) }];
    await taskNotice(sock);
    await settle();
    expect(text("[data-pstep='3'] > .fl-body")).toContain("Verifying backfill");
  });

  it("manual completion keeps the reported step count", async () => {
    replies["/api/progress/t-3"] = [200, Object.assign({}, DETAIL, {
      task: Object.assign({}, T3, { state: "done", endedAt: NOW }),
      summary: Object.assign({}, ROW3, { state: "done", endedAt: NOW }),
    })];
    await openTask();
    const track = text("#pgMain .step-track");
    expect(track).toContain("1 done");
    expect(track).not.toContain("all 3 steps done");
    expect(track).toContain("took 3 hr");
  });

  it("the Overview puts what needs the reader first, then what is under way, paused and done; no percentage anywhere", async () => {
    await view.mount();
    await settle();
    expect(calls).toEqual([{ method: "GET", path: "/api/progress" }]);
    const caps = Array.from(document.querySelectorAll("#pgMain .sec-cap")).map((c) => c.textContent);
    expect(caps).toEqual(["Needs you · 2", "Under way · 1", "Paused · 1", "Recently done · 1"]);
    const needs = document.querySelectorAll("#pgMain .sec")[0]!;
    expect(Array.from(needs.querySelectorAll<HTMLElement>("[data-ptask]")).map((n) => n.dataset.ptask)).toEqual(["t-3", "t-4"]);
    const held = document.querySelector("#pgMain [data-ptask='t-3']")!;
    expect(held.textContent).toContain("Report table migration");
    expect(held.textContent).toContain(HELD);
    expect(held.textContent).toContain("atlas · step 2 of 3");
    expect(held.querySelector(".fl-flag .tag")?.textContent).toBe("Held up");
    const quiet = document.querySelector("#pgMain [data-ptask='t-4']")!;
    expect(quiet.textContent).toContain("quiet for 47 min");
    expect(quiet.textContent).toContain("running the integration suite");
    // A line that leads to the task opens nothing in place.
    expect(held.classList.contains("leaf")).toBe(true);
    expect(held.querySelector(".fl-sum")!.hasAttribute("aria-expanded")).toBe(false);
    expect(text("#pane .ws-head")).toContain("4 open · 2 need you · 1 done today");
    expect(text("#countChip")).toBe("4 open · 2 need you");
    expect(text("#pane")).not.toMatch(/\d\s*%/);
  });

  it("the side lists the Overview with its needs-you count, then a band per project with each task's done/total", async () => {
    await view.mount();
    await settle();
    const overview = document.querySelector<HTMLElement>("#pgSide [data-pgo='']")!;
    expect(overview.getAttribute("aria-selected")).toBe("true");
    expect(overview.textContent).toContain("Overview");
    expect(overview.querySelector(".tag")?.textContent).toBe("2");
    const bands = Array.from(document.querySelectorAll<HTMLElement>("#pgSide [data-group]"));
    expect(bands.map((b) => b.dataset.group)).toEqual(["atlas", "orchard", "nimbus"]);
    expect(bands.map((b) => b.querySelector(".grp-n")?.textContent)).toEqual(["2", "2", "1"]);
    // Open work first inside a band: orchard's finished key rotation sits under its export.
    expect(Array.from(bands[1]!.querySelectorAll<HTMLElement>("[data-pgo]")).map((n) => n.dataset.pgo)).toEqual(["t-4", "t-2"]);
    expect(document.querySelector("#pgSide [data-pgo='t-3']")?.textContent).toContain("1/3");
  });

  it("a band folds and stays folded across a repaint", async () => {
    await view.mount();
    await settle();
    document.querySelector<HTMLElement>("#pgSide [data-pband='atlas']")!.click();
    expect(document.querySelector("#pgSide [data-group='atlas']")!.classList.contains("collapsed")).toBe(true);
    await view.refresh();
    expect(document.querySelector("#pgSide [data-group='atlas']")!.classList.contains("collapsed")).toBe(true);
    expect(document.querySelector("#pgSide [data-group='orchard']")!.classList.contains("collapsed")).toBe(false);
  });

  it("an Overview line leads to its task through the hash; a hashchange opens the task", async () => {
    await view.mount();
    await settle();
    document.querySelector<HTMLElement>("#pgMain [data-ptask='t-3'] .fl-sum")!.click();
    expect(location.hash).toBe("#progress?task=t-3");
    await settle();
    // Some runtimes fire hashchange on that assignment and some do not: fire it once more,
    // which the page must take as the same pick, not a second read.
    window.dispatchEvent(new Event("hashchange"));
    await settle();
    expect(calls.filter((c) => c.path === "/api/progress/t-3")).toHaveLength(1);
    expect(text("#pgMain .doc-head")).toContain("Report table migration");
    expect(document.querySelector("#pgSide [data-pgo='t-3']")!.getAttribute("aria-selected")).toBe("true");
  });

  it("a task shows its head, the track with the callout, the plan numbered and open where the work is", async () => {
    await openTask();
    expect(calls).toEqual([{ method: "GET", path: "/api/progress" }, { method: "GET", path: "/api/progress/t-3" }]);
    const head = document.querySelector("#pgMain .doc-head")!;
    expect(head.textContent).toContain("Report table migration");
    expect(head.textContent).toContain("Move the report rows into their own table");
    expect(head.textContent).toContain("t-3");
    expect(head.textContent).toContain("feat/report-table");
    expect(head.querySelector("[data-pcopy='t-3']")?.textContent).toBe("Copy resume instruction");
    const track = document.querySelector("#pgMain .step-track")!;
    // The plan's meter is a row of buttons here, so its count is in its name, not a progressbar value.
    expect(track.querySelector(".meter")!.getAttribute("role")).toBe("group");
    expect(track.querySelector(".meter")!.getAttribute("aria-label")).toContain("1 of 3 steps done");
    const facts = Array.from(track.querySelectorAll(".fl-fact")).map((f) => f.textContent);
    expect(facts.slice(0, 2)).toEqual(["step 2 of 3", "1 done"]);
    expect(facts).toContain("estimate: about 2 h");
    expect(track.querySelector(".step-call[data-state='blocked'] .step-call-title")?.textContent).toBe("Held up: " + HELD);
    expect(text("#pgMain .step-call-sub")).toContain("codex at step 2.1");
    const plan = document.querySelector("#pgMain .fl.multiline")!.closest(".sec")!;
    expect(plan.querySelector(".sec-cap")?.textContent).toBe("Plan · 1/3");
    const tops = Array.from(plan.querySelectorAll<HTMLElement>(":scope > .fl > .fl-step"));
    expect(tops.map((s) => s.querySelector(".fl-num")?.textContent)).toEqual(["1", "2", "3"]);
    // Step 2 holds the work: open, its sub-steps nested; step 3 has nothing to say yet.
    expect(tops[1]!.classList.contains("open")).toBe(true);
    expect(Array.from(tops[1]!.querySelectorAll<HTMLElement>(".fl-body > .fl > .fl-step")).map((s) => s.dataset.flId)).toEqual(["2.1", "2.2"]);
    expect(text("[data-pstep='2'] > .fl-body")).toContain("Backfill the rows once the schema is settled");
    expect(text("#pgMain").split(T3.next)).toHaveLength(2);
    expect(tops[2]!.classList.contains("leaf")).toBe(true);
    expect(tops[0]!.classList.contains("open")).toBe(false);
  });

  it("a done step opens in place to its result and commits; a second click closes it", async () => {
    await openTask();
    const one = (): HTMLElement => document.querySelector<HTMLElement>("#pgMain [data-pstep='1']")!;
    one().querySelector<HTMLElement>(".fl-sum")!.click();
    expect(one().classList.contains("open")).toBe(true);
    expect(one().textContent).toContain("two constraints noted");
    expect(one().textContent).toContain("a1b2c3d");
    one().querySelector<HTMLElement>(".fl-sum")!.click();
    expect(one().classList.contains("open")).toBe(false);
  });

  it("the plan meter grows the segment under the pointer, says what that step is, and a click opens the step", async () => {
    await openTask();
    const track = document.querySelector("#pgMain .step-track")!;
    const segs = Array.from(track.querySelectorAll<HTMLButtonElement>("button.meter-seg"));
    expect(segs.map((b) => b.dataset.meterStep)).toEqual(["1", "2", "3"]);
    const tip = track.querySelector<HTMLElement>(".meter-tip")!;
    const hot = (): string[] => segs.filter((b) => b.dataset.hot != null).map((b) => b.dataset.meterStep ?? "");
    expect(hot()).toEqual([]);
    expect(tip.dataset.open).toBeUndefined();

    segs[0]!.dispatchEvent(new Event("pointerover", { bubbles: true }));
    expect(hot()).toEqual(["1"]);
    expect(tip.dataset.open).toBe("");
    expect(tip.textContent).toContain("Read the brief");
    expect(tip.textContent).toContain("two constraints noted");
    expect(tip.textContent).toContain("1 commit");
    // Moving to the next segment moves the emphasis with it.
    segs[2]!.dispatchEvent(new Event("pointerover", { bubbles: true }));
    expect(hot()).toEqual(["3"]);
    expect(tip.textContent).toContain("Backfill and switch the export");
    expect(tip.textContent).not.toContain("Read the brief");
    track.querySelector(".meter")!.dispatchEvent(new Event("pointerleave"));
    expect(hot()).toEqual([]);
    expect(tip.dataset.open).toBeUndefined();

    const one = (): HTMLElement => document.querySelector<HTMLElement>("#pgMain [data-pstep='1']")!;
    expect(one().classList.contains("open")).toBe(false);
    segs[0]!.click();
    expect(one().classList.contains("open")).toBe(true);
    expect(one().textContent).toContain("two constraints noted");
    expect(one().dataset.flash).toBe("");
    // A second click on the meter keeps it open: the meter shows a step, it never folds one.
    document.querySelector<HTMLButtonElement>("#pgMain button.meter-seg[data-meter-step='1']")!.click();
    expect(one().classList.contains("open")).toBe(true);
  });

  it("a step's screenshots show as thumbnails the gateway serves; one opens large with where it is kept", async () => {
    const shot: ApiProgressImage = {
      name: "1-0123456789ab.png", step: "1", mime: "image/png", bytes: 48_000, caption: "The brief's two limits, highlighted",
      source: "C:/Users/dev/Desktop/brief.png", agent: "codex", addedAt: NOW - 170 * MIN, path: "~/.swiss/progress/atlas/t-3/images/1-0123456789ab.png",
    };
    const said: ApiProgressReport = { seq: 9, at: NOW - 170 * MIN, agent: "codex", session: "s-41", kind: "image", body: { image: { step: "1", name: shot.name, caption: shot.caption } } };
    replies["/api/progress/t-3"] = [200, { ...DETAIL, images: [shot], reports: [said, ...REPORTS], reportsTotal: REPORTS.length + 1 }];
    await openTask();
    document.querySelector<HTMLElement>("#pgMain button.meter-seg[data-meter-step='1']")!.dispatchEvent(new Event("pointerover", { bubbles: true }));
    expect(text("#pgMain .meter-tip")).toContain("1 screenshot");
    const one = document.querySelector<HTMLElement>("#pgMain [data-pstep='1']")!;
    one.querySelector<HTMLElement>(".fl-sum")!.click();
    const thumb = document.querySelector<HTMLElement>("#pgMain [data-pstep='1'] button.shot[data-pshot]")!;
    expect(thumb.querySelector("img")!.getAttribute("src")).toBe("/api/progress/t-3/images/1-0123456789ab.png");
    expect(thumb.textContent).toContain("The brief's two limits, highlighted");
    expect(text("#pgMain")).toContain("screenshot for 1: The brief's two limits, highlighted");

    thumb.click();
    // Over the whole window, not in a sheet: the image, its caption as the title, its step beside it.
    const viewer = document.querySelector<HTMLElement>("body > .viewer[role=dialog]")!;
    expect(document.querySelector("#sheet .sheet")).toBeNull();
    expect(viewer.querySelector(".viewer-stage img")!.getAttribute("src")).toBe("/api/progress/t-3/images/1-0123456789ab.png");
    expect(viewer.querySelector(".viewer-title")!.textContent).toBe(shot.caption);
    expect(viewer.querySelector(".viewer-sub")!.textContent).toContain("1");
    const info = viewer.querySelector<HTMLElement>(".viewer-info")!;
    expect(info.textContent).toContain(shot.path);
    expect(info.textContent).toContain(shot.source);
    info.querySelector<HTMLElement>("[data-pcopypath]")!.click();
    await settle();
    expect(copied).toBe(shot.path);
    viewer.querySelector<HTMLElement>("[data-vdo=close]")!.click();
    expect(document.querySelector(".viewer")).toBeNull();
  });

  it("a removed screenshot leaves the record saying so, with no thumbnail left to open", async () => {
    const removed: ApiProgressReport = {
      seq: 10, at: NOW - 5 * MIN, agent: "codex", session: "s-41", kind: "image-removed",
      body: { imageRemoved: { step: "1", name: "1-0123456789ab.png", caption: "The old brief" } },
    };
    replies["/api/progress/t-3"] = [200, { ...DETAIL, images: [], reports: [removed, ...REPORTS], reportsTotal: REPORTS.length + 1 }];
    await openTask();
    expect(text("#pgMain")).toContain("screenshot removed for 1: The old brief");
    expect(document.querySelector("#pgMain button.shot[data-pshot]")).toBeNull();
  });

  it("a reported commit opens what it changed and says where it is now: another worktree, a kept copy, or nowhere", async () => {
    const commit = {
      hash: "a1b2c3d4e5f60718293a4b5c6d7e8f9012345678", short: "a1b2c3d", author: "Dana Field", dateMs: NOW - 165 * MIN,
      subject: "Note the brief's constraints", root: "~/dev/atlas-wt", body: "Two limits the export must keep.", parents: ["0f0e0d0c"],
      files: [{ path: "docs/brief.md", status: "M", additions: 3, deletions: 1 }],
      patch: "diff --git a/docs/brief.md b/docs/brief.md\n--- a/docs/brief.md\n+++ b/docs/brief.md\n@@ -1 +1,3 @@\n-old\n+new\n+two\n+three\n",
      truncated: false,
    };
    const searched = [{ path: "~/dev/atlas", present: true }, { path: "~/dev/atlas-wt", present: true }];
    const elsewhere: ApiProgressCommit = {
      rev: "a1b2c3d", state: "elsewhere", checkout: "~/dev/atlas-wt", commit,
      placement: { head: "feat/brief", inHead: true, branches: [{ name: "feat/brief", worktree: "~/dev/atlas-wt" }], branchesTotal: 1 }, searched,
    };
    replies["/api/progress/t-3/commits/a1b2c3d"] = [200, elsewhere];
    await openTask();
    document.querySelector<HTMLElement>("#pgMain [data-pstep='1'] .fl-sum")!.click();
    const chip = document.querySelector<HTMLElement>("#pgMain [data-pstep='1'] button.commit-chip[data-pcommit='a1b2c3d']")!;
    expect(chip.textContent).toBe("a1b2c3d");
    chip.click();
    await settle();
    expect(calls.map((c) => c.path)).toContain("/api/progress/t-3/commits/a1b2c3d");
    const sheet = (): HTMLElement => document.querySelector<HTMLElement>("#sheet .sheet")!;
    expect(sheet().querySelector("h2")!.textContent).toBe("Note the brief's constraints");
    expect(sheet().textContent).toContain("Found in another checkout of this project");
    expect(sheet().textContent).toContain("feat/brief");
    expect(sheet().textContent).toContain("Two limits the export must keep.");
    expect(sheet().querySelector(".diff-file[data-dpath='docs/brief.md']")).not.toBeNull();
    sheet().querySelector<HTMLElement>("[data-pcopyhash]")!.click();
    await settle();
    expect(copied).toBe(commit.hash);

    // Squash-merged away: git no longer has it, the copy kept at report time answers.
    replies["/api/progress/t-3/commits/a1b2c3d"] = [200, {
      rev: "a1b2c3d", state: "saved", commit, savedAt: NOW - 164 * MIN, searched,
      similar: [{ hash: "9e8d7c6b5a4", short: "9e8d7c6", dateMs: NOW - 60 * MIN, subject: commit.subject, checkout: "~/dev/atlas" }],
    } satisfies ApiProgressCommit];
    chip.click();
    await settle();
    expect(sheet().textContent).toContain("Git no longer has this commit");
    expect(sheet().textContent).toContain("9e8d7c6");
    expect(sheet().querySelector(".diff-file[data-dpath='docs/brief.md']")).not.toBeNull();

    replies["/api/progress/t-3/commits/a1b2c3d"] = [200, { rev: "a1b2c3d", state: "missing", commit: null, similar: [], searched } satisfies ApiProgressCommit];
    chip.click();
    await settle();
    expect(sheet().textContent).toContain("No checkout of this project has this commit");
    expect(sheet().textContent).toContain("~/dev/atlas-wt");
  });

  it("a commit sheet closed while git answers stays closed", async () => {
    let answer: (v: unknown) => void = () => undefined;
    const real = globalThis.fetch;
    await openTask();
    document.querySelector<HTMLElement>("#pgMain [data-pstep='1'] .fl-sum")!.click();
    globalThis.fetch = ((): Promise<unknown> => new Promise((r) => { answer = r; })) as typeof fetch;
    try {
      document.querySelector<HTMLElement>("#pgMain button.commit-chip[data-pcommit='a1b2c3d']")!.click();
      expect(document.querySelector("#sheet .sheet")).not.toBeNull();
      document.querySelector<HTMLElement>("#sheet [data-pclose]")!.click();
      expect(document.querySelector("#sheet .sheet")).toBeNull();
      answer({ status: 200, ok: true, json: () => Promise.resolve({ rev: "a1b2c3d", state: "missing", commit: null, similar: [], searched: [] }) });
      await settle();
      expect(document.querySelector("#sheet .sheet")).toBeNull();
    } finally {
      globalThis.fetch = real;
    }
  });

  it("the documents list the kept copy and say when the checkout's file changed; the record shows the newest six", async () => {
    await openTask("t-3", "record");
    const doc = document.querySelector("#pgMain [data-pdocrow='docs/report-table.md']")!;
    expect(doc.textContent).toContain("design");
    expect(doc.textContent).toContain("changed");
    expect(doc.textContent).toContain("kept 9f86d08");
    expect(document.querySelectorAll("#pgMain .tl-item")).toHaveLength(6);
    const first = document.querySelector("#pgMain .tl-item")!;
    expect(first.textContent).toContain("2.1 Held up: " + HELD);
    const more = document.querySelector<HTMLElement>("#pgMain [data-plogall]")!;
    expect(more.textContent).toBe("Show 2 older reports");
    more.click();
    expect(document.querySelectorAll("#pgMain .tl-item")).toHaveLength(8);
    expect(text("#pgMain")).toContain("started with 3 steps");
  });

  it("Copy resume instruction puts the instruction and current context on the clipboard", async () => {
    await openTask();
    document.querySelector<HTMLElement>("[data-pcopy='t-3']")!.click();
    await settle();
    expect(copied.split("\n").length).toBeGreaterThan(3);
    expect(copied).toContain("Resume progress task t-3 in atlas: Report table migration");
    expect(copied).toContain("swiss progress resume t-3");
    expect(text("#toast")).toBe("Resume instruction for t-3 copied");
  });

  it("the task menu keeps its opening click away from the shell's outside-click dismissal", async () => {
    await openTask();
    const dismiss = (): void => { if (menuOpen()) closeMenu(); };
    document.addEventListener("click", dismiss);
    try {
      document.querySelector("[data-pmore='t-3'] svg")!.dispatchEvent(new MouseEvent("click", { bubbles: true }));
      expect(menuLabels()).toContain("Preview handoff");
    } finally {
      document.removeEventListener("click", dismiss);
      closeMenu();
    }
  });

  it("the menu offers what the state allows; Pause posts the state as the panel and reads again", async () => {
    replies["POST /api/progress/t-3/state"] = [200, Object.assign({}, DETAIL, { task: Object.assign({}, T3, { state: "paused" }) })];
    await openTask();
    calls = [];
    document.querySelector<HTMLElement>("[data-pmore='t-3']")!.click();
    expect(menuLabels()).toEqual(["Preview handoff", "Export handoff (.md)", "Pause", "Mark done", "Archive", "Delete…"]);
    clickMenu("Pause");
    await settle();
    expect(calls[0]).toEqual({ method: "POST", path: "/api/progress/t-3/state", body: JSON.stringify({ state: "paused", agent: "panel" }) });
    expect(calls.slice(1).map((c) => c.path)).toEqual(["/api/progress", "/api/progress/t-3"]);
    expect(text("#toast")).toBe("t-3 is now Paused");
  });

  it("Preview handoff shows the resume instruction over the handoff the next agent reads", async () => {
    replies["/api/progress/t-3/handoff"] = [200, "# Report table migration\n\nHeld up at 2.1 Pick the schema: " + HELD + "\n"];
    await openTask();
    document.querySelector<HTMLElement>("[data-pmore='t-3']")!.click();
    clickMenu("Preview handoff");
    await settle();
    const sheet = document.getElementById("sheet")!;
    expect(sheet.hidden).toBe(false);
    expect(sheet.textContent).toContain("swiss progress resume t-3");
    expect(sheet.querySelector(".md h1")?.textContent).toBe("Report table migration");
  });

  it.each(["document", "handoff"] as const)("ignores a delayed %s sheet after selecting another task", async (kind) => {
    replies["/api/progress/t-3/handoff"] = [200, "# Old task handoff"];
    replies["/api/progress/t-4"] = [200, { ...DETAIL, task: task({ id: "t-4", title: ROW4.title, state: "active" }, "orchard"), summary: ROW4 }];
    await openTask();
    const fetch = globalThis.fetch;
    const release: Array<() => void> = [];
    const spy = vi.spyOn(globalThis, "fetch").mockImplementation((url, init) => {
      const response = fetch(url, init);
      if (String(url).startsWith("/api/progress/t-3/" + (kind === "document" ? "doc?" : "handoff"))) {
        return new Promise<Response>((resolve) => { release.push(() => { void response.then(resolve); }); });
      }
      return response;
    });
    try {
      if (kind === "document") document.querySelector<HTMLElement>(".sec-tools [data-pdoc]")!.click();
      else {
        document.querySelector<HTMLElement>("[data-pmore='t-3']")!.click();
        clickMenu("Preview handoff");
      }
      await settle();
      expect(release.length).toBe(kind === "document" ? 1 : 2);
      document.querySelector<HTMLElement>("[data-pgo='t-4']")!.click();
      await settle();
      expect(text(".doc-title")).toBe(ROW4.title);
      release.forEach((fn) => { fn(); });
      await settle();
      expect(text("#sheet")).toBe("");
    } finally { spy.mockRestore(); }
  });

  it("a task the gateway does not have says so and leads back to the Overview", async () => {
    replies["/api/progress/t-9"] = [404, { error: "no task t-9", code: "progress.unknown" }];
    await openTask("t-9");
    expect(text("#pgMain")).toContain("t-9 is not here");
    document.querySelector<HTMLElement>("#pgMain [data-empty-action]")!.click();
    expect(location.hash).toBe("#progress");
  });

  it("a PROGRESS.TASK notice re-reads the list and the open task, and repaints", async () => {
    const sock = armBus();
    await openTask();
    const done = Object.assign({}, ROW3, { state: "done", endedAt: NOW, current: null });
    replies["/api/progress"] = [200, Object.assign({}, LIST, { tasks: [done, ROW4, ROW6, ROW5, ROW2] })];
    replies["/api/progress/t-3"] = [200, Object.assign({}, DETAIL, { task: Object.assign({}, T3, { state: "done", endedAt: NOW }), summary: done })];
    calls = [];
    await taskNotice(sock);
    await settle();
    expect(calls).toEqual([{ method: "GET", path: "/api/progress" }, { method: "GET", path: "/api/progress/t-3" }]);
    expect(document.querySelector("#pgMain .step-call")).toBeNull();
    expect(text("#countChip")).toBe("3 open · 1 need you");
  });

  it("clock moves a task into Needs you when it crosses the quiet line, with no request", async () => {
    const near = Object.assign({}, ROW6, { reportedAt: NOW - QUIET + 2_000 });
    replies["/api/progress"] = [200, Object.assign({}, LIST, { tasks: [ROW3, ROW4, near, ROW5, ROW2] })];
    await view.mount();
    await settle();
    expect(text("#pgMain .sec-cap")).toBe("Needs you · 2");
    calls = [];
    const real = Date.now();
    const spy = vi.spyOn(Date, "now").mockReturnValue(real + 5_000);
    try {
      view.clock();
    } finally {
      spy.mockRestore();
    }
    expect(text("#pgMain .sec-cap")).toBe("Needs you · 3");
    expect(calls).toEqual([]);
  });
});
