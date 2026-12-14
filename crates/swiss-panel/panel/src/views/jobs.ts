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

import { $ } from "../util.js";
import { fill } from "../h.js";
import { jobsChipText, loadJobs } from "../polling.js";
import { openRunsSheet, patchJobs, probeJobs } from "../jobs.js";
import { busOn } from "../bus/bus.js";
import { coalescedRead } from "../bus/live.js";
import { Module, NoticeSchema } from "../bus/pb/swiss/bus/v1/bus_pb.js";
import { HostSub, RunChangedSchema, RunsId } from "../bus/pb/swiss/bus/v1/host_pb.js";
import type { RunChanged } from "../bus/pb/swiss/bus/v1/host_pb.js";
import { JobsListId, JobsSub } from "../bus/pb/swiss/bus/v1/jobs_pb.js";
import { pluginInventory } from "../page-registry.js";
import { clearJobsView, jobRows } from "../job-state.js";
import type { PageAction } from "../types/dom.js";
import { markRow, nameInput, notListed, openAction, showAction } from "../assistant/page-actions.js";
import { tr } from "../i18n.js";
import { emptyNode } from "../ui/page.js";

/** On a gateway without the jobs subsystem (no inventory API and a failed probe) the view says
 *  so once instead of parking on its loading placeholder — the row the tab could still show.
 *  The library's one empty-state shape (SPEC §panel.design), the last two ui.css tokens in a view. */
function unavailable() {
  fill($("pane"), emptyNode({
    icon: "clock",   // the sprite's own clock (i-calendar does not exist)
    title: tr("jobs.jobsUnavailable"),
    hint: tr("jobs.gatewayServeJobsSubsystem"),
  }));
}

let stopList: (() => void) | null = null;
let stopRuns: (() => void) | null = null;
let jobsRead: { push(): void; stop(): void } | null = null;

/** JOBS.LIST, and HOST.RUNS whose owner is jobs, coalesced into one list read (SPEC §jobs.panel). */
export function followJobs(): void {
  if (stopList) return;
  const read = coalescedRead(() => loadJobs(true));
  jobsRead = read;
  stopList = busOn(
    { module: Module.JOBS, sub: JobsSub.LIST, key: "" },
    JobsListId.JOBS_LIST_CHANGED,
    NoticeSchema,
    () => { read.push(); },
  );
  stopRuns = busOn(
    { module: Module.HOST, sub: HostSub.RUNS, key: "" },
    RunsId.RUNS_CHANGED,
    RunChangedSchema,
    (msg: RunChanged) => { if (msg.owner === "jobs") read.push(); },
  );
}

export async function mount() {
  if (!pluginInventory() && !(await probeJobs())) { unavailable(); return; }
  followJobs();
  await loadJobs();
}
export function refresh() { return loadJobs(); }
/** Relative last/next, from the rows already held. No request (SPEC §jobs.panel). */
export function clock(): void { patchJobs(); }
export function countText() { return jobsChipText(); }

/** SPEC §panel.assistant Page hooks: the jobs with their trigger and last run, never a command
 *  or its environment; open marks one, history opens its runs. Run and edit stay the human's. */
export function agentContext(): Record<string, unknown> {
  return {
    jobs: jobRows().map((j) => ({
      name: j.name, ...(j.title ? { title: j.title } : {}), enabled: j.enabled, trigger: j.trigger ?? null,
      running: j.running, lastOk: j.lastOk ?? null, lastRunAt: j.lastRunAt ?? null, nextDueAt: j.nextDueAt ?? null, group: j.group,
    })),
  };
}
export function agentActions(): PageAction[] {
  return [
    openAction("job", () => jobRows().map((j) => j.name), (name) => markRow("job", name)),
    showAction("history", "Open one job's run history on this page, for the human to read.", nameInput("job"), async (input) => {
      const name = typeof input.name === "string" ? input.name : "";
      if (!jobRows().some((j) => j.name === name)) throw notListed("job", name);
      await openRunsSheet(name);
      return { opened: name };
    }),
  ];
}
export function unmount() {
  clearJobsView();
  if (stopList) stopList();
  if (stopRuns) stopRuns();
  stopList = null;
  stopRuns = null;
  if (jobsRead) jobsRead.stop();
  jobsRead = null;
}
