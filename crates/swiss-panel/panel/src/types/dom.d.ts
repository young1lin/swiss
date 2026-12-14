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

/* Small cross-module DOM shapes, ambient globals on purpose (SPEC §panel.toolchain). These are
   panel-side conventions, not API shapes - menu items and empty states are built by one
   module and read by many, so the shape lives where both sides can see it. The built-in
   augmentations this file once carried (Function, EventTarget, RegExp) are retired by
   SPEC §panel.lint: handlers read e.currentTarget, guards narrow with instanceof, and the
   module-scoped singletons live in their modules now. */

/** The popupMenu row shapes live with the menu itself now (ui/menu.ts, SPEC §panel.ui); the
 *  re-export keeps every "import type { MenuItem } from ./types/dom.js" site compiling. */
import type { ApiMcpRow } from "./api.js";
import type { MenuItem } from "../ui/menu.js";
export type { MenuItem, MenuItemAction, MenuItemSep } from "../ui/menu.js";

/** A switcher-menu item before its click handler is attached (pageMenuItems' output): the
 *  caller binds fn per item (page-registry) before popupMenu takes over. */
export interface PageMenuItemSpec {
  label: string;
  title?: string;
  pick?: boolean;
  on?: boolean;
  fn?: (ev?: MouseEvent) => void;
}

/** One thing the assistant may do on the page in front (SPEC §panel.assistant Page hooks), in
 *  the WebMCP tool shape so a mirror is not a rewrite. It opens, filters, highlights or prefills
 *  a draft; it never submits one. */
export interface PageAction {
  /** A stable id, e.g. "open_mcp". */
  name: string;
  /** English, model-facing. */
  description: string;
  inputSchema: Record<string, unknown>;
  annotations: { readOnlyHint: boolean; untrustedContentHint: boolean };
  execute(input: unknown, options: { signal: AbortSignal }): Promise<unknown>;
}

/** The module contract every page entry exports (SPEC §panel.nav): mount owns the pane while
 *  mounted; the optional hooks are called by the shell exactly when present. */
export interface PageModule {
  mount?: (ctx: { signal: AbortSignal }) => void | Promise<void>;
  unmount?: () => void | Promise<void>;
  clock?: () => void; // relative times only, no network
  refresh?: () => void | Promise<void>;
  canLeave?: () => boolean;
  countText?: () => string;
  hasPendingChanges?: () => boolean;
  /** What is in front for the assistant: what the page lists, the selection, bounded by the
   *  page-tools answer. Data only, from what the page already holds. */
  agentContext?: () => Record<string, unknown>;
  /** What the assistant may do here (page_act), read fresh on each call. */
  agentActions?: () => PageAction[];
}

/** One empty state - util.ts emptyHtml opts (SPEC §panel.design): every view's nothing-here is
 *  this shape. action, when present, renders the ghost button and names the data-empty-action
 *  the owning view wires. */
/** One page descriptor as the registry stores it after valid(): the server rows plus the
 *  client-side pages, order normalised to a finite number. pluginId/path/sidebar/layout ride
 *  when the contributing side sent them (ApiPluginPage's shape, host/descriptor.rs
 *  PageDescriptor::to_json); a client-side page may leave them out. */
export interface PageDescriptor {
  id: string;
  label: string;
  entry: string;
  order: number;
  pluginId?: string;
  path?: string;
  sidebar?: boolean;
  layout?: string;
}

/** What replace() accepts - the unvalidated wire/input form valid() checks and throws on.
 *  Fixed optional fields only: an index signature would reject the ApiPluginPage interface
 *  (interfaces carry no implicit index signatures), and the wire rows all land here. */
export interface PageInput {
  id?: string;
  label?: string;
  entry?: string;
  order?: number;
  pluginId?: string;
  path?: string;
  sidebar?: boolean;
  layout?: string;
}

/** One sidebar page group - page-registry's groupPages output (grouped by plugin). */
export interface PageGroup {
  id: string;
  label: string;
  order: number;
  pages: PageDescriptor[];
}


/** A grouped list's slice (group-logic slice): every group in stored order, each holding its
 *  members in the caller's flat order. Empty groups keep their slot - a group you just made
 *  has to stay visible. */
export interface GroupSlice<Row> {
  name: string;
  rows: Row[];
}

/** A row carrying the one field grouping reads: the stored group name (absent when unset). */
export interface GroupedRow {
  group?: string | null;
}

/** The phantom row a pane renders when the selected MCP has no live registry row yet: the
 *  fields every renderer reads, absent the ones only a real row carries. */
export type PhantomMcpRow = Partial<ApiMcpRow> & { name: string; state: string; type: string; source: string; lifecycle: string };

/** The one grouped-list component's configuration (groups.ts mountGroup, SPEC §panel.groups):
 *  everything a scope owns - row markup, ids, its own moves - while the component owns the
 *  band, the folds, the drags and the /api/groups/{scope} family. Row-generic: mcps, conns,
 *  rules, jobs, secrets, tokens and targets all pass their own row type through it. */
/* drag/dragGroup/rowId/onMoveRow/onAssign are optional: scopes without the row-drag
 *  contract (tokens: creation time is the order) omit them and gate everything behind
 *  draggable: false, so the wiring that would read them never runs. */
export interface GroupCfg<Row> {
  scope: string;
  density: "side" | "page";
  names: string[];
  collapsed: Record<string, boolean>;
  noun: string;
  addTitle?: (group: string) => string;
  onAdd?: (group: string) => void;
  /* SPEC §data.tabs (the Data tree): optional gates and overrides for scopes whose bands are
   *  DERIVED from data rather than named by the operator. label renames a band for display
   *  without touching the collapse key; canAdd gates the header + per band; moreItems
   *  replaces the stock Move/Rename/Delete list (null = this band gets no ellipsis at all,
   *  moreTitle its button's title); emptyText replaces the drop-target line a read-only
   *  tree cannot honor; countOf answers what the band's count badge numbers (a nested band
   *  counts its ROWS, not its inner bands). */
  label?: (group: string) => string;
  canAdd?: (group: string) => boolean;
  moreItems?: (group: string) => MenuItem[] | null;
  moreTitle?: (group: string) => string;
  emptyText?: (group: string) => string;
  countOf?: (slice: { name: string; rows: unknown[] }) => number;
  /* SPEC §data.tabs (the 200-row wall): optional render cap for bands whose rows run into
   *  the thousands. Given the band's FULL row list, answer how many to paint and the note
   *  row to append under them (null = paint everything, no note). The band's count badge
   *  still numbers the full list - the cap is a DOM budget, not a redefinition of what the
   *  band holds. */
  capRows?: (rows: Row[]) => { keep: number; note: HTMLElement | null };
  reload: () => void | Promise<void>;
  render?: () => void;
  afterDrag?: () => void;
  drag?: { get(): string | null | undefined; set(value: string | null): void };
  dragGroup?: { get(): string | null | undefined; set(value: string | null): void };
  /* The row builder every scope supplies (SPEC §panel.toolchain): the component wires click + drag on
   * the node it hands back. The pre-R5 rowsHtml + rowSel string path retired with the last
   * unconverted scope. */
  rowNode?: (row: Row) => HTMLElement;
  wireRow?: (node: HTMLElement, row: Row) => void;
  rowId?: (row: Row) => string;
  rowsById: () => Row[];
  groupOfRow: (row: Row) => string;
  onMoveRow?: (id: string, targetId: string, before: boolean) => unknown;
  onAssign?: (id: string, group: string | null) => unknown;
  draggable?: boolean;
  /* optional: only the sidebar's filtered scope sets it; absent means the full list */
  filtered?: boolean;
}

/** One form field's schema (fields.ts TYPE_FIELDS rows): k is the def key, bool/num/area/
 *  kv/json pick the input kind, half pairs it into two columns, def is the checkbox default. */
export interface FieldSpec {
  k: string;
  label: string;
  ph?: string;
  hint?: string;
  bool?: boolean;
  num?: boolean;
  area?: boolean;
  kv?: boolean;
  json?: boolean;
  half?: boolean;
  def?: boolean;
}

/** A pg url decomposed into the form's parts (fields.ts parsePgUrl; SPEC §mcp.panel). */
export interface PgUrlParts {
  host: string;
  port: string;
  user: string;
  password: string;
  database: string;
  params: string;
}

/** A registry group decorated with plugin availability (page-registry's decoratedGroups
 *  output, the palette's rows): off = every page's plugin is currently unavailable. */
export interface PaletteGroup {
  id: string;
  label: string;
  pages: PageDescriptor[];
  off?: boolean;
  offDetail?: string;
}

/** One palette section (plugin-palette paletteRows): Pinned / All plugins, empties dropped. */
export interface PaletteSection {
  section: string;
  groups: PaletteGroup[];
}

export interface EmptyStateSpec {
  icon: string;
  title: string;
  hint?: string;
  action?: string;
}
/** The window-only WebView bridge; absent in ordinary browsers. */
export interface DesktopWindow extends Window {
  __SWISS_DESKTOP__?: boolean;
  ipc?: { postMessage(message: string): void };
}
