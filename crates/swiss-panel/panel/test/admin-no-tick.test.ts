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

/* SPEC §panel: every page module exports no poll, and clock() reads nothing. */

import { beforeAll, describe, expect, it, vi } from "vitest";
// These pages wire chrome at module evaluation. Build the DOM before their static import
// graph; dynamic entry into its cycles deadlocks in the test module runner.
await vi.hoisted(async () => {
  const { readFileSync } = await import("node:fs");
  const html = readFileSync("../src/admin_assets/index.html", "utf8");
  const ids = [...new Set([...html.matchAll(/id="([a-zA-Z0-9_-]+)"/g)].map(m => m[1]))];
  document.body.innerHTML = ids.map(id => '<div id="' + id + '"></div>').join("");
  document.getElementById("filter")!.outerHTML = '<input id="filter">';
});

import * as mcpView from "../src/views/mcps.js";
import * as dataView from "../src/views/data.js";

/* The entries the page registry actually loads: the shell's legacy and host pages,
   plus each plugin descriptor's view. */
// Literal imports let Vite resolve the .js-to-.ts seam before running the checks.
const pages = {
  "mcps": async () => mcpView,
  "traffic": () => import("../src/views/traffic.js"),
  "tokens": () => import("../src/views/tokens.js"),
  "tunnels": () => import("../src/views/tunnels.js"),
  "tunnel-forwards": () => import("../src/views/tunnel-forwards.js"),
  "data": async () => dataView,
  "jobs": () => import("../src/views/jobs.js"),
  "plugins": () => import("../src/views/plugins.js"),
  "secrets": () => import("../src/views/secrets.js"),
  "system": () => import("../src/views/system.js"),
  "process": () => import("../src/views/process.js"),
  "memory": () => import("../src/views/memory.js"),
  "terminal": () => import("../src/views/terminal.js"),
  "remote": () => import("../src/views/remote.js"),
  "remote-runs": () => import("../src/views/remote-runs.js"),
  "llm-providers": () => import("../src/views/llm-providers.js"),
  "llm-embedding": () => import("../src/views/llm-embedding.js"),
  "llm-agents": () => import("../src/views/llm-agents.js"),
  "llm-history": () => import("../src/views/llm-history.js"),
  "progress": () => import("../src/views/progress.js"),
};
const fetches: string[] = [];

beforeAll(() => {
  vi.stubGlobal("fetch", async (input: RequestInfo | URL) => {
    fetches.push(String(input));
    return { ok: true, status: 200, json: async () => ({}) };
  });
});

describe("no page is on a shell tick (SPEC §panel)", () => {
  for (const [id, load] of Object.entries(pages)) {
    it(id + " exports no poll", async () => {
      const view = await load() as { poll?: unknown };
      expect(view.poll, id).toBeUndefined();
    });
  }

  // The shell's minute clock calls the active page's clock() (page-registry). A page that
  // shows a relative time or an uptime exports one; none of them reads.
  it("every clock() asks for nothing", async () => {
    const ticking: string[] = [];
    for (const [id, load] of Object.entries(pages)) {
      const view = await load() as { clock?: () => void };
      if (typeof view.clock !== "function") continue;
      ticking.push(id);
      const before = fetches.length;
      view.clock();
      expect(fetches.length, id).toBe(before);
    }
    expect(ticking).toEqual(expect.arrayContaining(["jobs", "remote", "llm-agents", "llm-history"]));
  });
});
