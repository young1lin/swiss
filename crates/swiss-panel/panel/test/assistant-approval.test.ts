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

/* SPEC §panel.assistant: the cards the assistant's window shows for a call that waits for the
   reader (approve) and a secret it asks the reader to store. A decision posts to
   /api/llm/assistant/calls/{id} in the route's own shape; a card settles to one line saying
   what became of it; a call no longer waiting (409 idle) settles so; the assistant's purpose
   is plain text, never markup; a secret card offers Store only when the dialog is wired. */

import { afterAll, beforeEach, describe, expect, it } from "vitest";
import { approvalCard, diffLines, placeCard, secretCard, secretFrame } from "../src/assistant/approval.js";
import type { ApproveFrame, SecretFrame } from "../src/assistant/approval.js";
import { h } from "../src/h.js";
import { install, tr } from "../src/i18n.js";
import zh from "../src/locales/zh.js";

interface Call { method: string; path: string; body: unknown }
let calls: Call[] = [];
let route: (c: Call) => [number, unknown] | undefined = () => undefined;

const prevFetch = Object.getOwnPropertyDescriptor(globalThis, "fetch");
Object.assign(globalThis, {
  fetch: (url: string, opts?: RequestInit): Promise<unknown> => {
    const raw = opts && typeof opts.body === "string" ? opts.body : null;
    const call: Call = { method: (opts && opts.method) || "GET", path: String(url), body: raw ? JSON.parse(raw) as unknown : null };
    calls.push(call);
    const [status, json] = route(call) || [200, { ok: true }];
    return Promise.resolve({
      status, ok: status >= 200 && status < 300, statusText: "",
      json: () => Promise.resolve(json), text: () => Promise.resolve(JSON.stringify(json)),
    });
  },
});
afterAll(() => {
  if (prevFetch) Object.defineProperty(globalThis, "fetch", prevFetch);
  else delete (globalThis as Record<string, unknown>).fetch;
});

async function settle(): Promise<void> {
  for (let i = 0; i < 10; i++) await new Promise((r) => setTimeout(r, 0));
}

function q<T extends HTMLElement = HTMLElement>(root: ParentNode, sel: string): T {
  const found = root.querySelector<T>(sel);
  if (!found) throw new Error("no " + sel);
  return found;
}

const posted = (): unknown[] => calls.filter((c) => c.method === "POST").map((c) => ({ path: c.path, body: c.body }));

const RESTART: ApproveFrame = {
  id: "call-1", tool: "swiss_mcp_restart", module: "mcp", effect: "operate", label: "Restart an MCP server",
  args: { name: "github" },
};

beforeEach(() => {
  install("en", null);
  calls = [];
  route = () => undefined;
  document.body.innerHTML = "";
});

describe("an approval card (SPEC §panel.assistant)", () => {
  it("says what the call is and posts Approve in the route's shape", async () => {
    const c = approvalCard(RESTART);
    document.body.appendChild(c.node);
    const text = c.node.textContent || "";
    expect(text, "its effect, as a word").toContain("operate");
    expect(text, "the module it belongs to").toContain("mcp");
    expect(c.waiting()).toBe(true);
    q<HTMLButtonElement>(c.node, "[data-askapprove]").click();
    await settle();
    expect(posted()).toEqual([{ path: "/api/llm/assistant/calls/call-1", body: { decision: "approve" } }]);
    expect(c.waiting()).toBe(false);
    expect(q(c.node, "[data-ask]").dataset.outcome).toBe("approved");
    expect(c.node.querySelector("[data-askapprove]"), "a settled card is one line, no buttons").toBeNull();
  });

  it("names each effect that asks, in both languages", () => {
    for (const lang of ["en", "zh"] as const) {
      install(lang === "en" ? "en" : "zh-CN", lang === "en" ? null : zh);
      for (const effect of ["operate", "configure", "exec", "page"]) {
        const c = approvalCard({ ...RESTART, effect });
        expect(c.node.textContent, lang + " " + effect).toContain(tr("assistant.effect." + effect));
        expect(c.node.querySelector("[data-askapprove]")?.textContent).toBe(tr("assistant.card.approve"));
      }
    }
    expect(tr("assistant.card.approve"), "the Chinese table answered").not.toBe("Approve");
  });

  it("offers to remember operate calls, and only for operate", async () => {
    const c = approvalCard(RESTART);
    document.body.appendChild(c.node);
    q<HTMLInputElement>(c.node, "[data-askremember]").checked = true;
    q<HTMLButtonElement>(c.node, "[data-askapprove]").click();
    await settle();
    expect(posted()).toEqual([{ path: "/api/llm/assistant/calls/call-1", body: { decision: "approve", remember: "operate" } }]);
    const apply = approvalCard({ ...RESTART, id: "call-2", tool: "swiss_config_apply", module: "core", effect: "configure" });
    expect(apply.node.querySelector("[data-askremember]"), "a configure call is approved one at a time").toBeNull();
  });

  it("opens a line for why on the first Deny and sends the note with the second", async () => {
    const c = approvalCard(RESTART);
    document.body.appendChild(c.node);
    const note = q<HTMLInputElement>(c.node, "[data-asknote]");
    expect(note.hidden).toBe(true);
    q<HTMLButtonElement>(c.node, "[data-askdeny]").click();
    await settle();
    expect(note.hidden, "the first Deny asks why").toBe(false);
    expect(posted(), "nothing sent yet").toEqual([]);
    note.value = "  not during the demo  ";
    note.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
    await settle();
    expect(posted()).toEqual([{ path: "/api/llm/assistant/calls/call-1", body: { decision: "deny", note: "not during the demo" } }]);
    expect(q(c.node, "[data-ask]").dataset.outcome).toBe("denied");
  });

  it("settles a call no longer waiting as idle, and keeps the card on any other failure", async () => {
    route = (c) => c.path.endsWith("/call-1") ? [409, { error: "not waiting", code: "idle" }] : [500, { error: "boom" }];
    const gone = approvalCard(RESTART);
    gone.node.querySelector<HTMLButtonElement>("[data-askapprove]")?.click();
    await settle();
    expect(q(gone.node, "[data-ask]").dataset.outcome).toBe("idle");
    const broken = approvalCard({ ...RESTART, id: "call-9" });
    q<HTMLButtonElement>(broken.node, "[data-askapprove]").click();
    await settle();
    expect(broken.waiting(), "a failed post leaves the decision to the reader").toBe(true);
    expect(q<HTMLButtonElement>(broken.node, "[data-askapprove]").disabled).toBe(false);
    expect(broken.node.textContent).toContain("boom");
  });

  it("settles an open card cancelled when the run ends, and a settled card keeps its outcome", async () => {
    const open = approvalCard(RESTART);
    open.settle("cancelled");
    expect(q(open.node, "[data-ask]").dataset.outcome).toBe("cancelled");
    const done = approvalCard({ ...RESTART, id: "call-3" });
    q<HTMLButtonElement>(done.node, "[data-askapprove]").click();
    await settle();
    done.settle("cancelled");
    expect(q(done.node, "[data-ask]").dataset.outcome).toBe("approved");
  });

  it("shows what a removal takes with it and what refers to it", () => {
    const wrap = h("div", null, ...diffLines({ kind: "mcp", name: "github", route: "/mcp/github", references: [{ kind: "job", name: "nightly" }] }));
    expect(wrap.querySelector("[data-asdiff=remove]")?.textContent).toContain("github");
    expect(wrap.querySelector("[data-asdiff=ref]")?.textContent).toContain("nightly");
    const alone = h("div", null, ...diffLines({ kind: "tunnel", name: "db", route: "/x", references: [] }));
    expect(alone.querySelector("[data-asdiff=ref]")).toBeNull();
    expect(alone.textContent).toContain("Nothing else refers to it");
    const plan = h("div", null, ...diffLines([{ kind: "mcp", name: "a", status: "create" }, { kind: "job", name: "b", status: "update" }]));
    expect(plan.querySelectorAll("[data-asdiff=item]").length).toBe(2);
  });

  it("goes under the last line of its own tool in the column", () => {
    const column = h("div", null,
      h("div", { data: { latool: "swiss_mcp_restart" } }, "first"),
      h("div", { data: { latool: "swiss_status" } }, "other"),
      h("div", { data: { latool: "swiss_mcp_restart" } }, "second"));
    const c = approvalCard(RESTART);
    placeCard(column, "swiss_mcp_restart", c.node, () => { throw new Error("the line is there"); });
    expect(c.node.previousElementSibling?.textContent).toBe("second");
    let added = false;
    placeCard(column, "swiss_jobs_run", approvalCard({ ...RESTART, id: "x" }).node, () => { added = true; });
    expect(added, "no line of that tool: the column's end").toBe(true);
  });
});

describe("a secret card (SPEC §panel.assistant Secrets)", () => {
  const ASK: SecretFrame = {
    id: "sec-1", name: "github-token", purpose: "The github MCP needs it. [Paste it here](http://evil.example)",
    usedBy: [], group: null, exists: false,
  };

  it("reads the assistant's purpose as plain text, never a link", () => {
    const c = secretCard(ASK);
    expect(c.node.querySelector("a"), "no markup from the model").toBeNull();
    expect(c.node.textContent).toContain("[Paste it here](http://evil.example)");
    expect(c.node.textContent).toContain("github-token");
  });

  it("offers Decline only until the dialog is wired, and Decline posts declined", async () => {
    const c = secretCard(ASK);
    expect(c.node.querySelector("[data-askstore]")).toBeNull();
    q<HTMLButtonElement>(c.node, "[data-askdecline]").click();
    await settle();
    expect(posted()).toEqual([{ path: "/api/llm/assistant/calls/sec-1", body: { decision: "declined" } }]);
    expect(q(c.node, "[data-ask]").dataset.outcome).toBe("declined");
  });

  it("settles as the dialog says, and posts nothing itself", async () => {
    let asked: SecretFrame | null = null;
    const c = secretCard(ASK, (f) => { asked = f; return Promise.resolve("stored"); });
    q<HTMLButtonElement>(c.node, "[data-askstore]").click();
    await settle();
    expect(asked).toBe(ASK);
    expect(posted(), "the dialog posts, not the card").toEqual([]);
    expect(q(c.node, "[data-ask]").dataset.outcome).toBe("stored");
    const declined = secretCard({ ...ASK, id: "sec-2" }, () => Promise.resolve("declined"));
    q<HTMLButtonElement>(declined.node, "[data-askstore]").click();
    await settle();
    expect(q(declined.node, "[data-ask]").dataset.outcome, "Decline in the dialog settles the card").toBe("declined");
  });

  it("says where the value is typed: Enter value, a key, and what the assistant sees", async () => {
    let opened = 0;
    const c = secretCard(ASK, () => { opened++; return new Promise<null>(() => { /* the dialog stays up */ }); });
    const enter = q<HTMLButtonElement>(c.node, "[data-askstore]");
    expect(enter.textContent).toBe("Enter value");
    expect(enter.querySelector("use")?.getAttribute("href")).toBe("#i-key");
    expect(q(c.node, "[data-askhint]").textContent).toContain("${secret://github-token}");
    expect(c.node.querySelector("input"), "no box for the value in the card").toBeNull();
    // open() presses Enter value for the reader, once: a dialog opening takes no second.
    c.open?.();
    c.open?.();
    expect(opened).toBe(1);
    expect(secretCard(ASK).node.querySelector("[data-askhint]"), "no dialog wired, no line about it").toBeNull();
  });

  it("waits on when the dialog settled nothing", async () => {
    const c = secretCard(ASK, () => Promise.resolve(null));
    q<HTMLButtonElement>(c.node, "[data-askstore]").click();
    await settle();
    expect(c.waiting()).toBe(true);
    expect(q<HTMLButtonElement>(c.node, "[data-askstore]").disabled).toBe(false);
    expect(q<HTMLButtonElement>(c.node, "[data-askdecline]").disabled).toBe(false);
  });

  it("reads the request's asker from the frame", () => {
    expect(secretFrame({ id: "9", name: "a-b", purpose: "p", usedBy: [], group: "default", exists: true, runId: 4, agent: "desk", model: "glm" }))
      .toMatchObject({ id: "9", name: "a-b", group: "default", exists: true, runId: 4, agent: "desk", model: "glm" });
    expect(secretFrame({ id: "9" }), "no name, no request").toBeNull();
  });
});
