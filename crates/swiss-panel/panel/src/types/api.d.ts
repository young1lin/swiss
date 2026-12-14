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

import type { MemCommitDetail } from "./memory.js";

/* Every /api/* response the panel reads, ambient globals on purpose (SPEC §panel.toolchain): each
   interface is copied field-for-field from the Rust struct that serializes it - the comment
   above a type names that producer. Optional fields below are absent-not-null on the wire
   (Node-era JSON.stringify semantics the Rust side preserves with skip_serializing_if), and
   that is the contract the panel code is allowed to lean on. A field the panel reads that is
   missing HERE means a panel bug - it gets recorded, never papered over with a loose type. */

/* --- host chrome (src/adminapi.rs) -------------------------------------------------------------- */

/** GET /api/info - adminapi.rs, the boot handshake (token env name, panel stamp, build). */
export interface ApiBuildInfo {
  hash: string;
  time: string;
  /** Absent on a gateway older than the About section. The page shows what is there. */
  version?: string;
  /** The rustc target triple. Absent on an older gateway. */
  target?: string;
  /** The release channel (`release`, `dev`, ...). Absent on an older gateway. */
  channel?: string;
}

export interface ApiInfoResponse {
  tokenEnv: string;
  panelVersion: string;
  build: ApiBuildInfo;
}

/** GET /api/update/check. `latest` is null when the repository has published nothing. */
export interface ApiUpdateCheckResponse {
  current: string;
  currentVersion: string;
  latest: { tag: string; url: string } | null;
  newer: boolean;
  /** The download the CLI would name, when update.json named one. */
  plan?: { via: "patch" | "full"; bytes: number; full: number } | null;
}

/** GET /api/memory - swiss-host/src/mem.rs; polled for the footer readout. */
export interface ApiMemoryInfo {
  gatewayMb: number;
  heapUsedMb: number;
  heapTotalMb: number;
  externalMb: number;
  processCount: number;
  /* A BOOLEAN on the wire: swiss-host's mem.rs writes json!(true) / json!(false) for "the
   * child walk could not measure them". R3 typed it `number` and nothing caught it, because
   * the only reader is a truthy test and the only fixture lived in a test that reached the
   * value through an `any` — which R4's last slice closed. */
  childrenPending: boolean;
  at: string;
  childrenMb?: number;
  measuredAt?: string;
}

/** GET /api/autostart - src/autostart.rs AutoStartState::to_json. */
export interface ApiAutoStartResponse {
  enabled: boolean;
  detail: string;
  command: string;
}

/** GET /api/user-path - src/userpath.rs UserPathState::to_json. */
export interface ApiUserPathResponse {
  enabled: boolean;
  detail: string;
  dir: string;
}

/* --- MCP (src/adminapi.rs, swiss-mcp) ------------------------------------------------------------ */

/** GET /api/mcps - adminapi.rs:997: both lists the sidebar renders, groups in sidebar order. */
export interface ApiMcpListResponse {
  mcps: ApiMcpRow[];
  groups: string[];
}

/** One MCP row - adminapi.rs:949 builds it; latency/lastCheck/reason/startedAt/oauth are
 *  absent until first value (the Node undefined-drop the comment at adminapi.rs:972 names). */
/** GET /api/skills: shipped names only; null means a filesystem check was refused. */
export interface ApiSkillLocation {
  root: string;
  kind?: string;
  dir?: string;
  source?: string;
  path: string;
  installed: boolean | null;
  state?: string;
  error?: string;
}

export interface ApiSkillSeat {
  kind: string;
  dir: string;
  source: string;
  exists: boolean;
}

export interface ApiSkillStatus {
  name: string;
  description?: string;
  loadsByItself?: boolean;
  locations: ApiSkillLocation[];
}

/** The inspection, and the refresh answer which adds replaced and failed. */
export interface ApiSkillsResponse {
  seats?: ApiSkillSeat[];
  skills?: ApiSkillStatus[];
  /** Present only when skill-seats.json cannot be parsed: its seats are then missing above. */
  ledger?: { path: string; error: string };
  replaced?: string[];
  failed?: string[];
  /** POST /api/skills/refresh only: a missing seat or an unparseable ledger, left as it was. */
  skipped?: string[];
}

export type MachineSettingKey = "autostart" | "user-path";
export interface ApiMachineSetting { enabled: boolean; detail?: string; command?: string; dir?: string }

export interface ApiMcpRow {
  name: string;
  source: string;
  type: string;
  tag: string;
  description: string;
  lifecycle: string;
  state: string;
  /* Always present on the wire; optional here because the panel optimistically rewrites it
   * (or clears it) on a member move before the server's answer lands; the member PUT's
   * answer echoes null when the explicit entry was removed. */
  group?: string | null;
  latencyMs?: number;
  lastCheck?: string;
  reason?: string;
  startedAt?: string;
  oauth?: "authorized" | "needs-auth";
}

/** GET /api/mcps/{name}/details - adminapi.rs get_details; config is the masked def. */
export interface ApiMcpDetails {
  name: string;
  source: string;
  type: string;
  lifecycle: string;
  state: string;
  logs: string;
  config: Record<string, unknown>;
  tunnels: ApiMcpTunnelDep[];
  reason?: string;
  oauth?: "authorized" | "needs-auth";
}

/** One tunnel this MCP's traffic depends on - swiss-tunnels/src/tunnel/manager/links.rs
 *  tunnels_for_mcp: the rule's identity and target, its live state, and the pool-staleness
 *  flag the config tab warns on. Not the full /api/tunnels rule row (no counters). */
export interface ApiMcpTunnelDep {
  id: string;
  name: string;
  state: string;
  localPort: number;
  targetHost: string;
  targetPort: number;
  reason?: string;
  reconnectedAt?: string;
  stalePool?: boolean;
}

/** GET /api/mcps/{name}/revisions - adminapi.rs:1413: one parked definition per row, at is
 *  epoch millis (managed.rs RevisionRec.at: i64), note the operator's free text ("" when
 *  none), type the parked def's adapter kind. */
export interface ApiMcpRevisionRow {
  index: number;
  at: number;
  note: string;
  type: string;
}

export interface ApiMcpRevisionsResponse {
  revisions: ApiMcpRevisionRow[];
}

/** GET /api/mcps/{name}/{kind} (tools|resources|prompts) - adminapi.rs:2321: the page lives
 *  under the kind's own key; nextCursor/total are absent until the page carries them, and
 *  disabledTools (tools) / resourceEnabled (resources) ride their kinds only. */
export interface ApiMcpKindPage {
  pageSize: number;
  nextCursor?: string;
  total?: number;
  tools?: (ApiMcpTool | ApiMcpResource | ApiMcpPrompt)[];
  resources?: (ApiMcpTool | ApiMcpResource | ApiMcpPrompt)[];
  prompts?: (ApiMcpTool | ApiMcpResource | ApiMcpPrompt)[];
  disabledTools?: string[];
  resourceEnabled?: boolean;
}

/** The v2 view's trigger as def.rs trigger_json spells it: one discriminated union,
 *  exactly the three kinds the Rust side constructs. firstRun is Option - null when the
 *  interval rule leaves it to the default. */
export type ApiJobTrigger =
  | { kind: "manual" }
  | { kind: "interval"; everyMs: number; firstRun: string | null }
  | { kind: "cron"; expression: string; timezone: string };

/** One JSON-Schema node, the subset the panel walks: the Run form generates argument fields
 *  from type / description / enum / items / properties / required (run.ts argFieldsNode), and
 *  the terminal settings sheet reads a property's description off a plugin's config schema.
 *  Recursive through properties and items; no open signature - a key the panel does not
 *  read is a key it does not need to see. */
export interface JsonSchemaNode {
  type?: string;
  description?: string;
  default?: unknown;
  enum?: unknown[];
  items?: JsonSchemaNode;
  properties?: Record<string, JsonSchemaNode>;
  required?: string[];
  additionalProperties?: boolean | JsonSchemaNode;
}

/** A tool's inputSchema (the MCP spec's Tool.inputSchema, always type "object"). */
export type ToolInputSchema = JsonSchemaNode;

/** One property under a tool's inputSchema.properties. */
export type ToolSchemaProp = JsonSchemaNode;

/** A tools/list item as the MCP spec (2025-06-18) spells Tool. The gateway passes these
 *  through from the server verbatim (paging.rs PageOut.items is Vec<Value>), so the shape is
 *  the protocol's, not a Rust struct's; the fields are the spec's, the panel renders name,
 *  title, description and inputSchema. */
export interface ApiMcpTool {
  name: string;
  title?: string;
  description?: string;
  inputSchema?: ToolInputSchema;
  outputSchema?: JsonSchemaNode;
  annotations?: Record<string, unknown>;
}

/** One kind-page row, the three capabilities fused for the shared renderer (logs.ts kindBody):
 *  uri marks a resource, arguments a prompt, inputSchema a tool - the renderer branches on
 *  the kind, so one shape carries all three without a union at every property. */
export interface ApiMcpItem {
  name?: string;
  title?: string;
  uri?: string;
  description?: string;
  mimeType?: string;
  arguments?: { name: string; description?: string; required?: boolean }[];
  inputSchema?: ToolInputSchema;
}

/** A resources/list item (uri is the identity) - the MCP spec's Resource. */
export interface ApiMcpResource {
  uri: string;
  name: string;
  title?: string;
  description?: string;
  mimeType?: string;
  size?: number;
  annotations?: Record<string, unknown>;
}

/** A prompts/list item - the MCP spec's Prompt. */
export interface ApiMcpPrompt {
  name: string;
  title?: string;
  description?: string;
  arguments?: { name: string; title?: string; description?: string; required?: boolean }[];
}

/** GET /api/actions - swiss-host/src/services/api.rs list_actions, one row per registered
 *  capability (action.rs ActionInfo; stopped providers absent): the jobs sheet's action
 *  select and the schema its input form is generated from. Not an MCP tool, though the form
 *  generator is shared with the Run view. */
export interface ApiActionRow {
  type: string;
  title: string;
  provider: string;
  cancelable: boolean;
  schema: JsonSchemaNode;
}

export interface ApiActionsResponse {
  actions: ApiActionRow[];
}

/** GET /api/mcps/{name}/calls - swiss-mcp/src/calls.rs read_calls. */
export interface ApiMcpCallPage {
  calls: ApiMcpCallRow[];
  page: number;
  pageSize: number;
  more: boolean;
}

/** One recorded tool call - swiss-mcp/src/calls.rs CallEntry (camelCase serde). client,
 *  preview, body and bodyGone are absent-not-null. */
export interface ApiMcpCallRow {
  seq: number;
  at: string;
  tool: string;
  via: string;
  client?: string;
  ok: boolean;
  ms: number;
  args: string;
  output: string;
  chars: number;
  preview?: boolean;
  body?: boolean;
  bodyGone?: boolean;
}

/** GET /api/mcps/{name}/calls/{seq} - read_call: the same CallEntry with the full reply. */
export type ApiMcpCallFull = ApiMcpCallRow;

/** /tool-history contains bounded summaries, not full call bodies. */
export type ApiMcpToolHistoryRow = Pick<ApiMcpCallRow, "seq" | "at" | "via" | "client" | "ok" | "ms" | "args">;

/* --- traffic (swiss-mcp/src/traffic.rs) --------------------------------------------------------- */

/** GET /api/traffic - traffic.rs read_traffic: one newest-first page of the ring. */
export interface ApiTrafficPage {
  entries: ApiTrafficRow[];
  /* The whole ring's client fold rides every page (the panel keeps one state, not two). */
  clients?: ApiTrafficClientRow[];
  total: number;
  totalUnfiltered: number;
  page: number;
  pageSize: number;
  more: boolean;
}

/** One interaction row - traffic.rs TrafficEntry (camelCase serde) minus body/response
 *  (a page strips both) plus hasResponse. */
export interface ApiTrafficRow {
  seq: number;
  at: string;
  mcp: string;
  method: string;
  client?: string;
  clientName?: string;
  clientVersion?: string;
  params?: string;
  ok: boolean;
  ms: number;
  hasResponse: boolean;
}

/** GET /api/traffic/{seq} - traffic.rs read_traffic_entry: the raw redacted bodies, on expand. */
export interface ApiTrafficFull {
  /* gone: the ring rolled past this seq - the panel stores this marker for a 404 so the
   *  row says so instead of spinning forever. */
  gone?: boolean;
  body?: string;
  response?: string;
}

/** One folded client of the ring - traffic.rs read_clients (sorted by lastSeq). */
export interface ApiTrafficClientRow {
  key: string;
  label: string;
  tokens: string[];
  mcps: string[];
  count: number;
  lastAt: string;
  lastSeq: number;
}

/* --- tokens and the secret vault (src/adminapi.rs, swiss-host/src/token.rs) ---------------------- */

/** A token as the API ever shows it - swiss-host/src/token.rs PublicToken (no secret). */
export interface ApiTokenRow {
  id: string;
  label: string;
  createdAt: string;
}

/** GET /api/tokens - adminapi.rs:572: the management list plus the group scopes' names. */
export interface ApiTokensResponse {
  tokens: ApiTokenRow[];
  tokenEnv: string;
  groups: string[];
  tokenGroups: Record<string, string>;
}

/** POST /api/tokens - adminapi.rs:595: the one reply that carries a fresh secret. */
export interface ApiTokenCreated {
  id: string;
  label: string;
  secret: string;
  createdAt: string;
}

/** GET /api/tokens/{id}/secret - adminapi.rs:615 (copy-command support, never a listing). */
export interface ApiTokenSecret {
  id: string;
  label: string;
  secret: string;
}

/** GET /api/secrets - adminapi.rs:661: names and labels only; values never leave the vault
 *  (SPEC §host.vault). secretGroups is name -> sink-resolved group label. */
export interface ApiSecretsResponse {
  secrets: string[];
  rev: number;
  groups: string[];
  order: string[];
  secretGroups: Record<string, string>;
}

/** PUT/DELETE /api/secrets/{name} - adminapi.rs: the new rev after the write. A PUT also
 *  names the MCPs it rebuilt on the stored value and those whose rebuild failed (SPEC §host.vault,
 *  2026-09-27 addendum); a DELETE answers the rev alone. */
export interface ApiSecretWriteResponse {
  rev: number;
  refreshed?: string[];
  failed?: { name: string; error: string }[];
}

/* --- the group-scope family (src/adminapi.rs:817+, swiss-host/src/groups.rs) --------------------- */

/** PUT /api/groups/{scope} - set the whole list; a dropped group's members fall to the first. */
export interface ApiGroupsSetResponse {
  groups: string[];
}

/** POST /api/groups/{scope}/rename - moved counts the explicit members that rode along. */
export interface ApiGroupsRenameResponse {
  groups: string[];
  moved: number;
}

/** PUT /api/groups/{scope}/members/{id} - group is null when the explicit entry was removed. */
export interface ApiGroupAssignResponse {
  group: string | null;
}

/** PUT /api/groups/{scope}/order - adminapi.rs:917: the flat order as now stored. */
export interface ApiGroupsOrderResponse {
  order: string[];
}

/* --- runs and actions (swiss-host/src/services/api.rs, runs.rs) ---------------------------------- */
/* GET /api/actions (ApiActionRow / ApiActionsResponse) is declared beside JsonSchemaNode above:
   its schema field is the same JSON Schema the Run form generator walks. */

/** GET /api/runs - services/api.rs:83. */
export interface ApiRunsResponse {
  runs: ApiRunRow[];
  capacity: { maxConcurrentRuns: number; maxQueuedRuns: number };
}

/** One run - swiss-host/src/services/runs.rs:312 RunView::to_json (the fields after endedAt
 *  are absent until they exist). output rides only the single-run GET. */
export interface ApiRunRow {
  runId: number;
  owner: string;
  /** Who submitted the run (SPEC §remote.history): `cli:<user>@<host>`, `mcp:<token label>`,
   *  `panel`, `jobs` or `api`. Absent on rows an older gateway recorded. */
  actor?: string;
  label: string;
  action: string;
  state: string;
  queuedAt: string;
  startedAt?: string;
  endedAt?: string;
  ms?: number;
  pid?: number;
  exitCode?: number;
  timedOut?: boolean;
  canceled?: boolean;
  error?: string;
  chars?: number;
  outputTruncated?: boolean;
  meta?: Record<string, unknown>;
  output?: string;
}

/** POST /api/runs - services/api.rs:150: 202 with the queued run's row. */
export interface ApiRunSubmitted {
  runId: number;
  run: ApiRunRow;
}

/** GET /api/runs/{id}/output - services/api.rs run_output: the byte-cursor chunk the live
 *  reader and the run-history sheet share. */
export interface ApiRunOutputChunk {
  runId: number;
  state: string;
  cursor: number;
  nextCursor: number;
  output: string;
  truncated: boolean;
  terminal: boolean;
}

/* --- jobs (swiss-jobs/src/jobs) ----------------------------------------------------------------- */

/** GET /api/jobs - jobs/mod.rs:1230 all_views + the scope's group names. */
export interface ApiJobsResponse {
  jobs: ApiJobRow[];
  groups: string[];
}

/** One job row - def.rs:1103 to_v1_view + def.rs:1231 v2_view_fields + mod.rs:1200 runtime
 *  facts. everySec is absent for sub-second intervals; cron absent unless cron-triggered;
 *  v2 triggers leave both schedule fields absent rather than rounding a lie. */
export interface ApiJobRow {
  name: string;
  /* The v2 identity (SPEC §jobs.api): a human title and free-form labels on top of
   *  the id; optional because a v1-era config carries neither. */
  title?: string;
  labels?: string[];
  enabled: boolean;
  timeoutMs: number;
  command: string;
  everySec?: number;
  cron?: string;
  cwd?: string;
  env?: Record<string, string>;
  editableInV1: boolean;
  /* trigger/action are the VIEW shapes swiss-jobs def.rs trigger_json/action_json emit,
   * field-for-field (SPEC §panel.toolchain closed these two; the config-file spellings the v2 sheet
   * PUTs stay open in types/state.d.ts JobDef - unknown action fields must ride along). */
  trigger?: ApiJobTrigger;
  action?: { type: string; input: Record<string, unknown>; schemaVersion: number };
  source: string;
  group: string | null;
  actionAvailable: boolean;
  configRevision: number;
  lastRunAt?: string;
  lastOk?: boolean;
  running: boolean;
  nextDueAt?: string;
}

/** GET /api/jobs/{name}/runs - jobs/api.rs:263; nextBefore pages backwards. */
export interface ApiJobRunsResponse {
  runs: ApiJobRunRecord[];
  nextBefore?: number;
}

/** One recorded job run - jobs/api.rs ran_record: output is the clipped preview; runId is
 *  absent when the run never produced a tracked run (e.g. a refusal). */
export interface ApiJobRunRecord {
  at: string;
  trigger: string;
  ok: boolean;
  ms: number;
  outcome: string;
  /* the history meta line reads these when present (jobs-v2 historyMeta) */
  error?: string;
  reason?: string;
  missedCount?: number;
  timedOut?: boolean;
  canceled?: boolean;
  occurrenceKey?: string;
  attempt: number;
  attempts: number;
  runId?: number;
  pid?: number;
  exitCode?: number;
  preview?: boolean;
  output: string;
  chars: number;
}

/* --- tunnels (swiss-tunnels/src/tunnel) --------------------------------------------------------- */

/** GET /api/tunnels - tunnel/api.rs:409 manager.rows() + the two scope group lists + the
 *  live MCP name list (for the suggestion picker). */
export interface ApiTunnelsResponse {
  connections: ApiTunnelConnectionRow[];
  rules: ApiTunnelRuleRow[];
  ruleGroups: string[];
  connGroups: string[];
  mcps: string[];
}

/** One connection row - tunnel/manager/report.rs rows() builds it key by key (not from
 *  types.rs SshConnDef::to_json()): the frozen id..activeRules prefix, then the
 *  SPEC §tunnels.panel fields, keyPath and the two credentials, each absent when unset.
 *  A credential rides as the sentinel or as its reference, never as itself. */
export interface ApiTunnelConnectionRow {
  id: string;
  name: string;
  host: string;
  port: number;
  username: string;
  authType: string;
  keyPath?: string;
  hostKey?: string;
  /* group is absent when unset; the panel also stages a null locally before the assign
   *  round-trip lands the canonical name. */
  group?: string | null;
  state: string;
  reason?: string;
  ruleCount: number;
  activeRules: number;
  proxy?: string;
  proxyUsername?: string;
  proxyPassword?: string;
  jump?: string;
  passphrase?: string;
  password?: string;
}

/** One rule row - tunnel/manager/report.rs rule_row_of(): types.rs RuleDef::to_json() plus the
 *  live runtime columns. portOwner is absent while the local port is free. */
export interface ApiTunnelRuleRow {
  id: string;
  name: string;
  connectionId: string;
  localPort: number;
  targetHost: string;
  targetPort: number;
  remark: string;
  autoReconnect: boolean;
  reconnectInterval: number;
  enabled: boolean;
  mcps: string[];
  group?: string | null;
  state: string;
  reason?: string;
  connectionName: string;
  startedAt?: string;
  reconnectedAt?: string;
  sockets: number;
  bytesIn: number;
  bytesOut: number;
  channelFailures: number;
  portOwner?: { pid: number; name: string };
  mcpRows: { name: string; state: string; known: boolean }[];
}

/** GET /api/tunnels/keys - tunnel/api.rs:437: private keys found under ~/.ssh. */
export interface ApiTunnelsKeysResponse {
  keys: { path: string; name: string }[];
  defaultPath: string;
}

/** GET /api/tunnels/browse - tunnel/api.rs DirListing::to_json; error set on a bad dir. */
export interface ApiTunnelsBrowseResponse {
  dir: string;
  parent?: string | null;
  entries: ApiTunnelsBrowseEntry[];
  error?: string;
}

/** One row of that listing: a folder or a candidate key file. */
export interface ApiTunnelsBrowseEntry {
  name: string;
  path: string;
  dir: boolean;
}

/** GET /api/tunnels/suggest/{port} - tunnel/api.rs:473: MCPs pointing at this local port. */
export interface ApiTunnelsSuggestResponse {
  port: number;
  mcps: unknown[];
}

/** POST/PUT /api/tunnels/connections - the masked echo the sheet reads back once. */
export interface ApiTunnelConnMutation {
  connection: ApiTunnelConnectionRow;
}

/** POST/PUT /api/tunnels/rules - the created/updated rule echoed back. */
export interface ApiTunnelRuleMutation {
  rule?: ApiTunnelRuleRow;
}

/* The connection sheet's working copy (tunnel-sheets openConnSheet): the row when editing,
 *  the seed literal when creating. port-target fields are strings only in the seed. */
export interface ConnSheetDraft {
  id?: string;
  name: string;
  host: string;
  port: number;
  username: string;
  authType: string;
  keyPath?: string;
  passphrase?: string;
  password?: string;
  proxy?: string;
  proxyUsername?: string;
  proxyPassword?: string;
  jump?: string;
}

/* The rule sheet's working copy (openRuleSheet): same idea - the row, or the seed with
 *  empty string ports where a saved row carries numbers. */
export interface RuleSheetDraft {
  id?: string;
  name: string;
  connectionId: string;
  localPort: number | string;
  targetHost: string;
  targetPort: number | string;
  remark?: string;
  autoReconnect: boolean;
  reconnectInterval: number;
  mcps?: string[];
}

/* --- the Data browser (swiss-data/src/dbbrowser_api/, dbbrowser/) ------------------------------ */

/** GET /api/db - dbbrowser_api/mod.rs:97 browsable_connections (ordered like the sidebar). */
export interface ApiDbConnectionsResponse {
  connections: ApiDbConnectionRow[];
}

export interface ApiDbConnectionRow {
  name: string;
  dialect: string;
  label: string;
  state: string;
  group: string;
}

/** GET /api/db/{name}/tables - dbbrowser_api/mod.rs list_tables route. */
export interface ApiDbTablesResponse {
  tables: ApiDbTableRow[];
  total: number;
  page: number;
  limit: number;
  more: boolean;
}

export interface ApiDbTableRow {
  schema: string;
  name: string;
  /* optional: the FK column's jump (data-structure) opens a table with name+schema only */
  type?: string;
  approxRows?: number;
  size?: string;
}

/** GET /api/db/{name}/databases - dbbrowser_api/mod.rs databases (SPEC §data.databases). The configured
 *  database, the one the pool sits on, and every other database the instance will name.
 *  reason is a SERVER-GIVEN English sentence shown verbatim on the disabled row — the same
 *  rule as ApiDbDataPage.editNote. tables is optional (pg cannot count cross-database). */
export interface ApiDbDatabasesResponse {
  primary: string | null;
  current: string | null;
  databases: ApiDbDatabase[];
}

export interface ApiDbDatabase {
  name: string;
  primary: boolean;
  browsable: boolean;
  system: boolean;
  tables?: number;
  reason?: string;
  /* mongo (SPEC §data.mongo): sizeOnDisk in bytes, and the server's own "empty" flag. */
  size?: number;
  empty?: boolean;
}

/** GET /api/db/{name}/data - dbbrowser_api/mod.rs read_table route (the stub at :1196 spells it). */
export interface ApiDbDataPage {
  schema: string;
  table: string;
  columns: ApiDbColumn[];
  rows: Record<string, unknown>[];
  total: number;
  offset: number;
  limit: number;
  nextPage: boolean;
  primaryKey: string[];
  editable: boolean;
  /* the server's own sentence when editable is false ("no primary key" and friends). */
  editNote?: string;
}

export interface ApiDbColumn {
  name: string;
  dataType: string;
  nullable: boolean;
  isPrimaryKey: boolean;
  defaultValue: string | null;
  comment: string | null;
}

/** GET /api/db/{name}/schema - describe_table: the Structure tabs' detail (W5.2's FK jump). */
export interface ApiDbTableDetail {
  schema: string;
  table: string;
  columns: ApiDbColumn[];
  primaryKey: string[];
  indexes: { name: string; unique: boolean; primary: boolean; columns: string[] }[];
  foreignKeys: ApiDbFkRow[];
  ddl: string;
}

/** GET /api/db/{name}/decode - dbbrowser_api/mod.rs decode over swiss-host module_db.rs
 *  DecodedCell (SPEC §data.sqlite "Decoded cells"). `decoded` false is "nothing decodes this
 *  cell": the grid's own view stands. `chunk` describes a sealed body part (`part` 0-based,
 *  `ofs` its first byte in the whole record body), `vectorFacts` an embedding vector. */
export interface ApiDbDecoded {
  decoded: boolean;
  kind?: "text" | "json" | "vector";
  text?: string;
  vector?: number[];
  record?: string;
  recordId?: string;
  chunk?: { part: number; parts: number; codec: string; sealed: boolean; plain: number; stored: number; ofs: number };
  vectorFacts?: { model: string; dims: number; norm: number };
}

/** One console run as the history files it (swiss-data history.rs Run::to_json, SPEC
 *  §data.history): `ts` in epoch ms, `conn` the connection name that ran it, `cut` when the
 *  statement was stored shortened, `rows` a SQL reply's row count, `error` a failure's words. */
export interface ApiDbHistoryRun {
  id: number;
  ts: number;
  conn: string;
  dialect: string;
  stmt: string;
  ok: boolean;
  cut?: boolean;
  error?: string;
  rows?: number;
  ms?: number;
}

/** GET /api/db/{name}/history: one page of a database's runs, newest first. `target` is the
 *  database they are filed under; `more` says an earlier page exists. */
export interface ApiDbHistoryPage {
  target: string;
  runs: ApiDbHistoryRun[];
  more: boolean;
}

/** One FK of the Structure tab's Foreign Keys list; the target name carries the jump. */
export interface ApiDbFkRow {
  name: string;
  column: string;
  refSchema: string;
  refTable: string;
  refColumn: string;
}

/** One console statement's reply - dbbrowser_api/mod.rs query route; elapsedMs is attached by
 *  the :744 helper. Used for sqlResult AND each entry of sqlResults. */
export interface DbQueryReply {
  columns: string[];
  rows: Record<string, unknown>[];
  rowCount: number;
  elapsedMs?: number;
  /** The row limit the server added to a statement without a LIMIT of its own, present only
   *  when it cut the rows (SPEC §data.console). */
  limitApplied?: number;
  /** A write the Data agent ran on its own and committed (SPEC §data.agent Writes): the rows it
   *  changed, and the id an insert took when it took one. */
  affectedRows?: number;
  insertId?: number;
  /* the panel's own annotations on a stored result (not on the wire): the console flags an
   *  EXPLAIN-prefixed run, names each result tab and keeps the text it sent (the tab's hover);
   *  note carries the reply's shape hint. */
  explained?: boolean;
  tabLabel?: string;
  stmt?: string;
  note?: string;
}

/** GET /api/db/{name}/key - one redis key's typed value view: type plus the type's own
 *  payload (value for string, entries for containers), the key's own name, length and ttl. */
export interface ApiDbRedisValue {
  key: string;
  type: string;
  ttl: number;
  /* the redis type's own payload: a string, a list page, a hash / set / zset map - null for
   * a missing key ("none"). Typed unknown because the type field decides its shape. */
  value?: unknown;
  /* containers only: the full length, and the cap notice when the page shows fewer. */
  length?: number;
  truncated?: boolean;
  note?: string;
}

/** One XREVRANGE entry (SPEC §data.streams): the id verbatim, the server-derived ISO 8601
 *  timestamp with milliseconds (the id's ms half — the panel never parses an id), and the
 *  entry's own fields, ragged as stored. */
export interface ApiDbStreamEntry {
  id: string;
  ts: string | null;
  fields: Record<string, string>;
}

/** GET /api/db/{name}/key on a stream key, and GET /api/db/{name}/stream — one
 *  newest-first window of a stream (SPEC §data.streams): entries strictly newest-first, columns
 *  the field union in first-seen-scanning-newest-first order, more = “the page was full”
 *  (a capped page says so; a full final page still flags it), firstId/lastId the XINFO
 *  STREAM ends, null on an empty stream. ttl rides only the /key fact read; the /stream
 *  answers carry no ttl of their own. */
export interface ApiDbStreamWindow extends ApiDbRedisValue {
  entries: ApiDbStreamEntry[];
  columns: string[];
  more: boolean;
  firstId: string | null;
  lastId: string | null;
  /* SPEC §data.streams: present only on a FILTERED window, because only a filter walks.
   *  scanned is how many entries the server examined to answer; scannedFrom is the
   *  newest id it reached (the follow tick's next cursor, so a quiet filter does not
   *  re-read the same thousands every second) and scannedTo the oldest (where Load
   *  earlier resumes). Absent means no walk happened, which is not the same as zero. */
  scanned?: number;
  scannedFrom?: string | null;
  scannedTo?: string | null;
}

/** One command as the CONNECTED redis describes it (SPEC §data.redis-console): COMMAND DOCS for the words
 *  (syntax built from its own argument spec, summary, since, group, the literal tokens it
 *  accepts) and COMMAND INFO for the numbers (arity and the key positions - first, last and
 *  step - that say which words of a line are key names). `container` marks a command that
 *  takes a subcommand rather than arguments; its subcommands are rows of their own, named
 *  the way somebody types them ("XINFO STREAM"). */
export interface ApiRedisCommand {
  name: string;
  syntax: string;
  summary: string;
  since: string;
  group: string;
  tokens: string[];
  container: boolean;
  arity?: number;
  firstKey?: number;
  lastKey?: number;
  step?: number;
  /** redis 7's key specifications (SPEC §data.redis-console) - present where the keys MOVE (XREAD's come
   *  after STREAMS, ZUNION's after a count), where first/last/step alone say "no key". */
  keySpecs?: ApiRedisKeySpec[];
}

/** One key specification, compacted by the gateway from COMMAND INFO's ninth cell: where the
 *  key search begins and how the keys are found from there. Argument 0 is the command. */
export interface ApiRedisKeySpec {
  begin: { type: "index"; index: number } | { type: "keyword"; keyword: string; startfrom: number };
  find:
    | { type: "range"; lastkey: number; keystep: number; limit: number }
    | { type: "keynum"; keynumidx: number; firstkey: number; keystep: number };
}

export interface ApiRedisCommandsResponse {
  commands: ApiRedisCommand[];
  /** False when the server has no COMMAND DOCS (redis < 7): names and key positions only. */
  documented: boolean;
}

/** One row of the read-only consumer-group fold (SPEC §data.streams): pending is the group's
 *  PEL size, lag the entries-append gap (null on a redis older than 7.0, where XINFO
 *  GROUPS does not report it), last-delivered-id the group's own cursor. */
export interface ApiDbStreamGroupRow {
  name: string;
  consumers: number;
  pending: number;
  lag: number | null;
  "last-delivered-id": string | null;
}

/** GET /api/db/{name}/keys - the redis SCAN page (one page of the key grid). */
export interface ApiDbRedisKeysResponse {
  keys: ApiDbRedisKeyRow[];
  /* redis cursors travel as strings (big unsigned numbers the panel compares against "0"). */
  cursor: string;
  done: boolean;
  total: number;
}

/** One SCAN row - redis_browser.rs scan_keys builds exactly these three per key. */
export interface ApiDbRedisKeyRow {
  key: string;
  type: string;
  ttl: number;
  /** The name is not UTF-8 (2026-09-29): `key` is redis-cli's printing of its bytes, which
   *  addresses nothing - the panel shows the row and acts on none of it. */
  binary?: boolean;
}

/** GET /api/db/{name}/pubsub - redis_pubsub.rs list_channels (SPEC §data.pubsub): the channels
 *  with a SUBSCRIBE subscriber right now under `pattern`, sorted by name and cut at 1000. */
export interface ApiDbPubsubChannels {
  pattern: string;
  channels: ApiDbPubsubChannel[];
  /** How many channels matched before the cut. */
  total: number;
  truncated: boolean;
  /** PUBSUB NUMPAT: pattern subscriptions on the server, whose channels are not listed. */
  patterns: number;
}

export interface ApiDbPubsubChannel {
  name: string;
  /** The name is not UTF-8: `name` is redis-cli's printing, which subscribes to nothing. */
  binary?: boolean;
  subscribers: number;
}

/** One line of POST /api/db/{name}/pubsub/subscribe's NDJSON body (redis_pubsub.rs, pubsub_api.rs). */
export type ApiDbPubsubEvent =
  | { event: "subscribed"; channels: string[]; patterns: string[] }
  | ApiDbPubsubMessage
  | { event: "dropped"; count: number }
  | { event: "tick"; at: number }
  | { event: "closed"; reason: string };

/** A delivered message (redis_pubsub.rs message_event): the payload as text, at most 16 KiB of it;
 *  `binary` when it is redis-cli's printing of bytes that are not UTF-8; `size` the real length. */
export interface ApiDbPubsubMessage {
  event: "message";
  channel: string;
  channelBinary?: boolean;
  /** The PSUBSCRIBE pattern that matched, absent for a SUBSCRIBE channel. */
  pattern?: string;
  payload: string;
  binary?: boolean;
  size: number;
  truncated?: boolean;
  at: number;
}

/** GET /api/db/{name}/activity - the 5s Activity poll while the pane is open. */
export interface ApiDbActivityReply {
  rows: ApiDbActivityRow[];
}

/** One session row from swiss-host/src/dbbrowser/activity.rs activity_sql, passed through activity_row:
 *  both dialects alias their catalog columns to this one key set, so the shape is closed. own
 *  marks the row this panel's own polling session is, seconds feeds the duration column.
 *  pid, seconds and own are the three the panel computes on, and the three activity_row types
 *  - the browsers answer through the grid's query() path, which renders BIGINT cells as text,
 *  and before the normalizer mysql shipped pid "88", seconds "12", own "0"/"1" (SPEC §panel.toolchain,
 *  walked 2026-09-20: "0" is truthy, so every mysql row read as the panel's own). */
export interface ApiDbActivityRow {
  /* Goes back to POST activity-kill, whose `as_i64` refuses a digit string. */
  pid: number;
  /* pg usename is NULL for background workers; mysql USER never is. */
  user: string | null;
  /* COALESCE'd to "" on both dialects, never null. */
  state: string;
  wait: string;
  seconds: number;
  /* pg LEFT(query, 2000) keeps a NULL; mysql COALESCEs INFO to "". */
  query: string | null;
  /* pg `pid = pg_backend_pid()`; mysql `ID = CONNECTION_ID()`, a 0/1 activity_row turns into a bool. */
  own: boolean;
  /* pg only: array_to_string(pg_blocking_pids(pid)) - "" when nothing blocks. Absent on mysql. */
  blockedBy?: string;
}

/** POST /api/db/{conn}/completion - one candidate the console's suggest list shows. */
export interface ApiDbCompletionItem {
  label: string;
  kind: string;
  detail?: string;
}

export interface ApiDbCompletionReply {
  items: ApiDbCompletionItem[];
}

/* --- remote (swiss-remote/src/api.rs, target.rs) ------------------------------------------------ */

/** GET /api/remote/targets - api.rs:295: rows are target.rs:171 to_json. */
export interface ApiRemoteTargetsResponse {
  targets: ApiRemoteTargetRow[];
  groups: string[];
}

export interface ApiRemoteTargetRow {
  id: string;
  label: string;
  endpoint: string;
  workspaceRoot: string;
  shell: string;
  capabilities: string[];
  defaultTimeoutMs: number;
  group: string;
}

/** GET /api/remote/endpoints - api.rs:262: the transport's live endpoints + presence. */
export interface ApiRemoteEndpointsResponse {
  presence: string;
  provider: string | null;
  endpoints: { id: string; label: string; state: string }[];
}

/** GET /api/remote/runs - api.rs:145: the history page. Active rows carry the run's input. */
export interface ApiRemoteRunsResponse {
  runs: ApiRunRow[];
  active: (ApiRunRow & { input?: Record<string, unknown> })[];
  /** auditWindowMs (SPEC §remote.history): lines this young are never dropped by a budget. */
  limits: { maxAgeMs: number; maxTotalBytes: number; maxRuns: number; maxOutputBytes: number; auditWindowMs?: number };
  usage: { bytes: number; runs: number };
  nextBefore?: number;
}

/** GET /api/remote/runs/{id}/output - api.rs run_output: the shared chunk shape + total. */
export interface ApiRemoteRunOutput {
  runId: number;
  cursor: number;
  nextCursor: number;
  output: string;
  total: number;
  truncated: boolean;
  terminal: boolean;
}

/* --- terminal (swiss-plugins terminal_api.rs, swiss-terminal) ----------------------------------- */

/** GET /api/terminal/targets - terminal/session.rs TargetsView (camelCase serde). */
export interface ApiTerminalTargets {
  local: {
    enabled: boolean;
    shell: string;
    shells: { program: string; label: string }[];
  };
  remote: {
    presence: string;
    reason?: string;
    targets: { id: string; label: string; host: string; port: number; username: string; state: string }[];
  };
}

/** GET /api/terminal/sessions - terminal_api.rs list_sessions: a bare array of SessionView. */
export type ApiTerminalSessionsResponse = ApiTerminalSessionRow[];

/** terminal/session.rs SessionView. recording is the cast export URL (/api/terminal/recordings/{sid}/cast) while the recording is on; null when recording is off or the history store could not open (ADR-035). */
export interface ApiTerminalSessionRow {
  id: string;
  target: string;
  label: string;
  opened: string;
  bytesOut: number;
  attached: boolean;
  recording: string | null;
}

/** POST /api/terminal/sessions - session.rs Opened: the id plus the one-time ticket. */
export interface ApiTerminalOpened {
  id: string;
  ticket: string;
  recording: string | null;
}

/** POST /api/terminal/sessions/{id}/ticket - a fresh one-time ticket. */
export interface ApiTerminalTicket {
  ticket: string;
}

/* --- plugins (swiss-host/src/host) -------------------------------------------------------------- */

/** GET /api/plugins - engine.rs:457 inventory: rows plus every contributed page. */
export interface ApiPluginsResponse {
  revision: number;
  plugins: ApiPluginRow[];
  pages: ApiPluginPage[];
}

/** engine.rs:471 row() - lastError when there is one, requires/requiresMet as a pair and
 *  only when the plugin needs anything. */
export interface ApiPluginRow {
  id: string;
  kind: string;
  label: string;
  version: string;
  enabled: boolean;
  state: string;
  configRevision: number;
  pages: string[];
  lastError?: string;
  requires?: string[];
  requiresMet?: boolean;
}

/** host/descriptor.rs:55 PageDescriptor::to_json - the page registry's wire shape. */
export interface ApiPluginPage {
  id: string;
  pluginId: string;
  label: string;
  order: number;
  path: string;
  entry: string;
  sidebar: boolean;
  layout: string;
}

/** GET /api/plugins/{id}/config - host/api.rs get_config. */
export interface ApiPluginConfigResponse {
  revision: number;
  config: Record<string, unknown>;
  schema: Record<string, unknown> | null;
}

/** PUT /api/plugins/{id}/config - host/api.rs put_config: applied:false means the running
 *  instance has not taken the row yet; error carries the apply failure when it has not. */
export interface ApiPluginConfigPutResponse extends ApiPluginConfigResponse {
  warnings: string[];
  applied: boolean;
  error?: string;
}

/** PUT /api/plugins/{id} (enable/disable) - {revision, plugin: row}. */
export interface ApiPluginToggleResponse {
  revision: number;
  plugin: ApiPluginRow;
}

/* --- every admin error body ---------------------------------------------------------------------- */

/** The one error shape every route answers with - adminapi.rs admin_error. */
/** POST /api/mcpdefs/import - the .mcp.json importer's answer: what landed (rows by name)
 *  and what was refused (reasons live server-side; the toast counts only). */
export interface ApiMcpDefsImportResponse {
  imported?: { name: string }[];
  skipped?: unknown[];
}

export interface ApiErrorBody {
  error: string;
}

/* --- MongoDB (SPEC §data.mongo) --------------------------------------------------------------------
   Every document and every value inside one is canonical Extended JSON (mongo-ejson.ts reads and
   writes it): typed unknown here because the wrapper documents are the values. */

/** GET /api/db/{name}/mongo/info - mongo_browser.rs server_info. */
export interface ApiMongoInfo {
  version: string;
  topology: string;
  setName: string | null;
  maxWireVersion: number;
  transactions: boolean;
  allowDestructive: boolean;
  defaultDb: string | null;
}

/** One row of GET /mongo/collections - mongo.rs collection_row + the $collStats numbers. */
export interface ApiMongoColl {
  name: string;
  type: string;
  count?: number;
  size?: number;
  storageSize?: number;
  avgObjSize?: number;
  indexes?: number;
  indexSize?: number;
  capped?: boolean;
  readOnly?: boolean;
  viewOn?: string;
  pipeline?: unknown[];
  validator?: Record<string, unknown>;
  validationLevel?: string;
  validationAction?: string;
  timeseries?: Record<string, unknown>;
  expireAfterSeconds?: number;
}

export interface ApiMongoCollsResponse {
  db: string;
  collections: ApiMongoColl[];
  statsOmitted: number;
}

/** POST /mongo/find. */
export interface ApiMongoFindReply {
  docs: Record<string, unknown>[];
  offset: number;
  limit: number;
  more: boolean;
  elapsedMs?: number;
}

/** POST /mongo/count. */
export interface ApiMongoCountReply {
  total: number | null;
  estimated: boolean;
  timedOut?: boolean;
}

/** POST /mongo/aggregate. */
export interface ApiMongoAggReply {
  docs: Record<string, unknown>[];
  more: boolean;
  wrote?: string;
  elapsedMs?: number;
}

/** One stage row of the explain summary (mongobrowser.rs explain_summary). */
export interface ApiMongoPlanRow {
  depth: number;
  stage: string;
  indexName?: string;
  keyPattern?: unknown;
  direction?: string;
  filter?: unknown;
  nReturned?: number;
  executionTimeMillisEstimate?: number;
  keysExamined?: number;
  docsExamined?: number;
}

/** POST /mongo/explain. */
export interface ApiMongoExplainReply {
  explain: unknown;
  summary: {
    engine?: string;
    namespace?: string;
    rejectedPlans?: number;
    nReturned?: number;
    executionTimeMillis?: number;
    totalKeysExamined?: number;
    totalDocsExamined?: number;
    collscan: boolean;
    inMemorySort: boolean;
    indexes: string[];
    stages: ApiMongoPlanRow[];
    pipeline?: { stage: string; nReturned?: number; executionTimeMillisEstimate?: number }[];
    sharded?: boolean;
  };
}

/** One type of one field in a schema analysis (mongobrowser.rs infer_schema). */
export interface ApiMongoSchemaType {
  type: string;
  count: number;
  probability: number;
  values?: unknown[];
  top?: { value: unknown; count: number }[];
  distinct?: number;
  distinctCapped?: boolean;
  min?: unknown;
  max?: unknown;
  lengths?: { min: number; max: number; avg?: number };
  fields?: ApiMongoSchemaField[];
  fieldsCapped?: boolean;
  elements?: { count: number; types: ApiMongoSchemaType[] };
}

export interface ApiMongoSchemaField {
  name: string;
  path: string;
  count: number;
  missing: number;
  probability: number;
  types: ApiMongoSchemaType[];
}

/** POST /mongo/schema. */
export interface ApiMongoSchema {
  sampled: number;
  requested?: number;
  fields: ApiMongoSchemaField[];
  fieldsCapped?: boolean;
  paths: string[];
  elapsedMs?: number;
}

/** One index of GET /mongo/indexes (mongo.rs indexes). */
export interface ApiMongoIndex {
  name: string;
  key: Record<string, unknown>;
  unique?: boolean;
  sparse?: boolean;
  hidden?: boolean;
  expireAfterSeconds?: number;
  partialFilterExpression?: Record<string, unknown>;
  collation?: Record<string, unknown>;
  size?: number;
  ops?: number;
  since?: string;
  [extra: string]: unknown;
}

export interface ApiMongoIndexesResponse {
  indexes: ApiMongoIndex[];
  statsError?: string;
}

/** POST /mongo/import. */
export interface ApiMongoImportReply {
  inserted: number;
  errorCount: number;
  errors: { index?: number; message: string }[];
}

/* --- the lane (swiss-plugins/src/lane, SPEC §lane.api) ------------------------------------------- */

/** One entry - queue.rs entry_json. startedAt is absent while it waits; endedAt, outcome and
 *  exit ride only on a recent row. */
export interface ApiLaneEntry {
  id: number;
  cmd: string;
  cwd: string;
  by: string;
  session?: string;
  pid?: number;
  enteredAt: number;
  startedAt?: number;
  resumed?: boolean;
  endedAt?: number;
  outcome?: "exit" | "gone" | "released";
  /** With outcome "exit": the code; absent when a signal took the command. */
  exit?: number;
}

/** GET /api/lane - queue.rs Lane::snapshot. running and waiting in arrival order, recent newest first. */
export interface ApiLaneResponse {
  capacity: number;
  env: Record<string, string>;
  revision: number;
  running: ApiLaneEntry[];
  waiting: ApiLaneEntry[];
  recent: ApiLaneEntry[];
}

/* --- /api/progress (SPEC §progress.api) ------------------------------------------------------- */

export type ApiProgressStepState = "todo" | "active" | "done" | "blocked" | "skipped";
export type ApiProgressTaskState = "active" | "paused" | "done" | "archived";

export interface ApiProgressEta {
  text: string;
  agent: string;
  at: number;
}

export interface ApiProgressTask {
  id: string;
  project: { id: string; name: string };
  title: string;
  goal: string;
  state: ApiProgressTaskState;
  checkout: string;
  branch: string;
  agent: string;
  next: string;
  caution: string;
  eta: ApiProgressEta | null;
  createdAt: number;
  updatedAt: number;
  reportedAt: number;
  endedAt: number | null;
  rev: number;
}

export interface ApiProgressCurrent {
  id: string;
  title: string;
  state: ApiProgressStepState;
  now: string;
  blocker: string;
  parent: { id: string; title: string } | null;
}

/** A list row: the task without its goal, its top-level steps for the meter, and where it is. */
export interface ApiProgressRow extends Omit<ApiProgressTask, "goal"> {
  steps: Array<{ id: string; title: string; state: ApiProgressStepState }>;
  done: number;
  total: number;
  current: ApiProgressCurrent | null;
  docs: number;
}

export interface ApiProgressList {
  now: number;
  quietMs: number;
  tasks: ApiProgressRow[];
}

export interface ApiProgressStep {
  id: string;
  parent: string | null;
  ord: number;
  title: string;
  state: ApiProgressStepState;
  now: string;
  result: string;
  blocker: string;
  note: string;
  commits: string[];
  startedAt: number | null;
  endedAt: number | null;
  rev: number;
}

export interface ApiProgressDoc {
  path: string;
  role: "plan" | "design" | "reference" | "constraint" | "page";
  title: string;
  sha256: string;
  bytes: number;
  addedAt: number;
  /** Whether the file in the checkout differs from the kept copy; null when it is not readable. */
  changed: boolean | null;
}

export interface ApiProgressChange {
  step: string;
  title: string;
  from: string;
  to: string;
  result?: string;
  blocker?: string;
}

export interface ApiProgressReport {
  seq: number;
  at: number;
  agent: string;
  session: string;
  kind: "start" | "report" | "step" | "resume" | "state" | "image" | "image-removed";
  body: {
    steps?: number;
    changes?: ApiProgressChange[];
    added?: Array<{ step: string; title: string }>;
    now?: string;
    next?: string;
    caution?: string;
    blocker?: string;
    eta?: string;
    docs?: string[];
    fromAgent?: string;
    location?: { checkout?: string; branch?: string };
    taskState?: { from: string; to: string };
    image?: { step: string; name: string; caption: string };
    imageRemoved?: { step: string; name: string; caption: string };
  };
}

/** A screenshot an agent kept for a step (SPEC §progress.images); served at
 *  /api/progress/{task}/images/{name}. */
export interface ApiProgressImage {
  name: string;
  step: string;
  mime: string;
  bytes: number;
  caption: string;
  /** The path the agent named. */
  source: string;
  agent: string;
  addedAt: number;
  /** Where Swiss keeps its copy on this machine. */
  path: string;
}

export interface ApiProgressDetail {
  now: number;
  quietMs: number;
  task: ApiProgressTask;
  summary: ApiProgressRow;
  steps: ApiProgressStep[];
  docs: ApiProgressDoc[];
  /** Absent from a gateway older than screenshots. */
  images?: ApiProgressImage[];
  reports: ApiProgressReport[];
  reportsTotal: number;
}

/** GET /api/progress/{task}/commits/{rev} (SPEC §progress.commits). `here`: the task's
 *  checkout has it; `elsewhere`: another checkout of the project does; `saved`: no checkout
 *  has it now and the copy kept when it was reported answers; `missing`: neither. */
export interface ApiProgressCommit {
  rev: string;
  state: "here" | "elsewhere" | "saved" | "missing";
  /** The checkout git answered in (here and elsewhere). */
  checkout?: string;
  commit: MemCommitDetail | null;
  placement?: {
    head: string;
    inHead: boolean;
    branches: Array<{ name: string; worktree: string | null }>;
    branchesTotal: number;
  };
  savedAt?: number;
  /** Commits that now carry the saved copy's subject: a rebase or squash merge of it. */
  similar?: Array<{ hash: string; short: string; dateMs: number; subject: string; checkout: string }>;
  searched: Array<{ path: string; present: boolean }>;
}

export interface ApiProgressDocBody {
  doc: ApiProgressDoc;
  text: string;
  /** The file's text now, when it is readable and differs from the kept copy. */
  current: string | null;
}
