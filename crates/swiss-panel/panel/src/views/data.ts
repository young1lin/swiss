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
import { dbConnLabel, dbDropAllEdits, dbOkToLeave, dbPendingAll, dbSessionPinned, dbSwitchConn, loadDbView } from "../data-view.js";
import { dbConsolesRelease } from "../data-tabs.js";
import { dbConn, dbSuspendView, dbTab } from "../db-state.js";
import type { PageAction } from "../types/dom.js";
import { openAction } from "../assistant/page-actions.js";
import { dbPubsubStop } from "../data-pubsub.js";
import { dbSqlHighlightClear } from "../data-filters.js";
import { dbGridTrack } from "../data-columns.js";
export function mount() { return loadDbView(); }
export function refresh() { return loadDbView(); }
/* SPEC §data.tabs: the page-leave guards ask the WHOLE strip, not the object in front. A buffer
   parked on a background tab is exactly the edit a single-record guard used to let walk out
   of the page unmentioned, and canLeave() asks once with the total rather than once per tab. */
export function hasPendingChanges() { return dbPendingAll() > 0; }
export function canLeave() { return !dbPendingAll() || dbOkToLeave(); }

/** SPEC §panel.assistant Page hooks: the connections and the one in front; open switches to a
 *  connection as its drawer does. Queries and edits stay the human's (or the db agent's, staged). */
export function agentContext(): Record<string, unknown> {
  const d = dbConn();
  return {
    connections: d.conns.map((c) => ({ name: c.name, label: c.label, dialect: c.dialect, state: c.state, group: c.group })),
    connection: d.conn,
    database: d.database || null,
    tab: d.conn ? dbTab().kind : null,
  };
}
export function agentActions(): PageAction[] {
  return [openAction("connection", () => dbConn().conns.map((c) => c.name), async (name) => {
    await dbSwitchConn(name);
    return { connection: dbConn().conn };
  })];
}
export function unmount() {
  dbSqlHighlightClear();
  dbGridTrack(null);
  // SPEC §data.sessions: the leave PARKS the session, so the page comes back on the same connection with
  // its strip, rows and catalog. The buffered writes go: canLeave() asked about them, and once
  // the page is gone no guard would count them.
  dbDropAllEdits();
  // A live pub/sub feed is a subscription on the server: it ends with the page (SPEC §data.pubsub).
  dbPubsubStop();
  dbConsolesRelease();
  dbSuspendView(dbSessionPinned);
  // Take the workspace framing back off (data-view.js's renderDbView adds it) so the next
  // page — whatever it is — starts from the pane's ordinary padding.
  const pane = $("pane");
  if (pane) pane.classList.remove("db-host", "full");
}
/* The context bar's count chip. It used to return "Data", which the location label one slot
   left already says — the bar read "Data … Data". It names the connection being browsed instead,
   in the dropdown's own words (dbConnLabel, one builder for both), and renders nothing when
   no connection is selected rather than repeating the page name. */
export function countText() {
  const d = dbConn();
  if (!d.conn) return "";
  const c = d.conns.find((x) => { return x.name === d.conn; });
  return c ? dbConnLabel(c) : "";
}
