# Plugins, routes and the wire

Part 01 of [§host](README.md), chapter 0004 of the [swiss specification](../../SPEC.md).

## §host.plugins — The plugin contract

Every plugin contributes seven things and owns one scope:

1. **Descriptor** — id, kind, label, version, config schema version, default-enabled,
   `requires` (capability names), `restart_on_config_change`.
2. **Config** — a typed schema with defaults, validation and migration; the schema is data the
   panel can render. The backend is the authority; the panel is not a validator.
3. **Services / actions** — capabilities registered by stable name, scoped to the plugin.
4. **Routes** — its own API prefixes, always inside the host's boundary (§host.routes).
5. **Pages** — zero or more page contributions (§panel.nav): id, label, order, path, entry,
   sidebar, layout. A page is not a backend module boundary.
6. **Lifecycle** — create / start / apply_config / stop, plus health, last error and resource
   counts.
7. **Tools** — declarations an assistant calls (§host.tools). Empty when the plugin offers
   none. The descriptor carries them; a handler tool's function is registered at start and
   lost at stop.

`PluginScope` owns the resources: supervised task handles, the cancel signal, registration
tokens, connection leases, child-process ownership, caches. Many tasks per plugin are fine;
losing a task's owner is not. The descriptor is resident; the instance is not — a disabled
plugin keeps nothing expensive. Public contracts are typed traits and DTOs; `serde_json::Value`
appears only at the config and admin boundary.

**Registration.** `src/builtin.rs` is the one composition table (the built-ins in
`register_all`, process the last line, §process; the terminal, remote, llm and memory
factories, from `crates/swiss-plugins/`, register in `server.rs`, and process's factory lives in
`crates/swiss-plugins/src/process.rs`, its register line inside `register_all`). Adding a
plugin is one factory plus one register line — no
match arm in the host, no edit under `crates/swiss-host/src/host/`. Duplicate ids, route
prefixes, action names and page ids are refused loudly at registration; a silent shadow route
is a boundary hole.

**Plugins that need plugins** are expressed as data, never as crate edges:

- `requires` names a capability; the host's capability probe answers met/unmet and the
  inventory carries `requires` + `requiresMet`. A route of a plugin whose requirement is unmet
  gets a refusal naming the dependency. There is no blocking `WaitingDependency` state.
- **Capability seats** (§host.seats) — a provider registers, a consumer leases. Seats live in
  `RuntimeServices` and outlive both plugin instances.
- Read-only bridges between subsystems (tunnels seeing the registry's MCP names) live in the
  composition crate behind read-only traits (`src/mcp_link.rs`).

**The built-ins and their relations:** `mcp` (registry, catalog provider), `tunnels` (shell
and remote-transport provider), `data` (pure consumer, `requires: ["connection-catalog"]`),
`jobs` (a producer on the shared run pool, owner `jobs`), `process` (the capability provider of
`process.exec`, plus the Process page: managed apps and the children view — §process),
`terminal` and `remote` (the public-contract plugins; remote
deliberately declares no `requires`, so its target table stays editable while tunnels is off),
`llm` (§llm: providers, the embedding model, agents and their telemetry, one shared state its
consumers read) and `memory` (§memory: mounts its own built-in MCP entry the way remote does;
`requires: ["llm"]` for the semantic tier and sync runs — a badge, never a refusal).

**Inventory on the bus.** A lifecycle pass that leaves a plugin in a different state, or with a
different last error, publishes HOST.PLUGINS (module 4, sub 3, an empty `Notice`, keyed by the
plugin id) once, when the pass returns — the row `GET /api/plugins` answers. Starting and
Stopping inside that pass are not separate notices. A pass that sets the state the plugin
already holds publishes nothing. A saved config publishes once after the file holds the row,
including when the pass moved nothing; a refused save publishes nothing. The shell subscribes
for the life of the page and re-reads `GET /api/plugins`. The Plugins page paints from that
read and has no poll of its own.

**The acceptance test for the contract:** a new tool is added without touching host business
logic, the jobs scheduler or the panel shell. Disabling it makes jobs that reference its
action show dependency-unavailable while everything else keeps working. Loading third-party
code at runtime (DLL, WASM, a Node plugin host) is out of scope (ADR-001); a new backend
implementation needs a rebuild.

## §host.lifecycle — States, start, stop, config changes

States: `Disabled` / `Idle` / `Starting` / `Active` / `Stopping` / `Failed`
(`host/descriptor.rs`). Enabled, running and visible are three different things.

- **Single-flight.** One tokio mutex per plugin serializes lifecycle operations; a concurrent
  second start queues, re-reads the world and joins the first result.
- **Start** = `validate_config_for_start` → create → `scope.start`, under `START_TIMEOUT` 30 s.
  Timeout or failure shuts the scope down and records `Failed` + `lastError`. **One failing
  plugin is a status row, never a failed boot**; only the host's own security or config being
  unusable fails the boot.
- **Stop really releases.** Leave the route slot first (in-flight requests now see
  not-serving) → stop new triggers → `instance.stop()` under `STOP_TIMEOUT` 10 s → drain or
  cancel in-flight work → reap children and join readers → flush bounded logs → unregister
  contributions and release leases → `scope.shutdown()` (cancel, 5 s grace per task, abort) →
  drop the instance. Consumers stop before providers. Routes never capture an expensive
  instance behind an `enabled` bool: paths stay mounted and dispatch asks live state.
- **The honesty rule.** A plugin wrapper may stop short of a full unload (the MCP registry and
  the tunnel store stay constructed; they hold no sockets), but its comment says item by item
  what disable really does, and the inventory never claims more. Re-enabling replays the start
  decisions: a panel Stop and a lazy MCP stay as they were.
- **Config change** — the running instance has first claim: `apply_config` applies in place
  (jobs: an edit neither bounces the instance nor cancels runs); `Failed` keeps the instance
  running, the revision unmoved and answers `applied: false`; `NotApplicable` restarts when the
  descriptor says `restart_on_config_change` (tunnels, terminal) and otherwise only records the
  revision (mcp, data, jobs).

**Boot order** (`src/server.rs::run_gateway`; launcher noise is already scrubbed,
§host.daemon): log who started the gateway → PATH repair → first run → inject the env store
and the vault (two lookup paths; vault values never enter the env overlay) → load config →
port probe **before** orphan reaping → call log, registry, managed store → config and managed
MCPs registered, not started (the start decision is the mcp plugin's) → runtime services →
job system → tokens → traffic restore → the admin session (fatal if it cannot be sealed) →
group scopes → plugins registered (process last among the built-ins, so it starts first:
providers before consumers) → **bind** → `start_enabled()` spawned behind the open port in
reverse registration order → the hourly log sweep. Plugins start after the
bind so one slow plugin is never the whole gateway's outage; a request to a plugin still
starting gets the boundary's structured 503.

**Teardown:** `POST /api/shutdown` (Windows has no SIGTERM; a watch channel is the signal) or
ctrl-c → 3 s for in-flight requests → plugins stop in reverse registration order (tunnels
before the registry, so forwarded ports release while MCP connections drain) → runtime
services (unowned runs too) → registry close → flush the call log and traffic.

## §host.routes — Route trees and host-owned routes

Two trees — the main tree (panel, health, `/api/*` admin, `/api/db`, `/mcp/*`) and the extra
tree (tunnels, jobs, actions and runs, terminal, remote, knowledge, llm, process) — each carry the
same layers, outermost first: the **loopback guard** (§host.boundary) → the **admin session gate**
(§host.session) → the **plugin boundary** (a prefix owned by a plugin that is not serving → a
structured 503 naming it; the longest owned prefix wins). Security answers before plugin state
does. Both trees also carry a 2 MiB body limit (413 `request body exceeds N bytes`). An axum layer
covers only the routes that exist when it is attached, so each tree gets its layers separately
(`src/app.rs::build_app`). Unknown paths and wrong methods both answer 404 `{error: "no route
for …"}`, never axum's bare 405; the old root spelling of a known MCP gets a moved-hint 404.

**Registration refuses conflicts, loudly.** A duplicate plugin id, a route prefix that overlaps
a host-owned route, and one that overlaps another plugin's prefix are all errors at
registration (`host/engine.rs`): a silently shadowed route would be a boundary hole.

**Host-owned routes** (a plugin may not claim them; `/api/plugins`, `/api/tools`, `/api/actions` and
`/api/runs` stay answerable while their providers are stopped):

| Route | Contract |
|---|---|
| `GET /api/plugins` | `{revision, plugins[], pages[]}`; each row `{id, kind, label, version, enabled, state, configRevision, pages[], lastError?, requires?, requiresMet?}`. Compiled (the descriptor), desired (the store row) and actual (`configRevision`) drifting apart is the visible gap of a restart or apply that has not happened |
| `POST /api/plugins/{id}/enable\|disable` | write the row, then reconcile; disable really stops the instance |
| `GET/PUT /api/plugins/{id}/config` | GET `{config, schema, revision}`; PUT validates (400, nothing persisted), CAS-writes (409), reconciles, answers `{revision, config, schema, warnings, applied[, error]}`. `PUT …?dryRun=1` validates the same way and answers `{dryRun, revision, warnings}`, persisting nothing |
| `GET /api/tools`, `POST /api/tools/{name}/call` | §host.tools |
| `/api/actions`, `/api/runs…` | §host.actions |
| `/api/tokens…` | §host.tokens — host-owned though the Token page sits in the MCP group, so disabling MCP takes the page off the air but leaves the credential API and CLI serving |
| `/api/secrets…` | §host.vault |
| `/api/groups/{scope}…` | §host.groups |
| `GET /api/info` | `tokenEnv`, `panelVersion`, `build` `{hash, time, version, target, channel}` — the panel reloads itself when the build changes |
| `GET /api/update/check` | `{current, currentVersion, latest: {tag, url} \| null, newer, plan: {via, bytes, full} \| null}`. 503 when the composition mounted no checker; 502 `update.unreachable` when GitHub cannot be reached. No download |
| `GET /api/bus` | the event-bus upgrade (SPEC §bus): one WebSocket per page, one protobuf frame per message. Behind the session gate, and the upgrade must carry an `Origin` naming this `Host` (SPEC §bus.security) |
| `GET/PUT /api/autostart`, `GET/PUT /api/user-path` | the two OS-level settings (§host.cli); 503 in a composition that mounted no provider |
| `GET /api/memory[?tree=1]` | §host.memory |
| `POST /api/shutdown` | answers first, then signals |
| `POST /api/session/ticket` | §host.session |
| `GET /health`, `/health/check` | unauthenticated; carries `build` (a short hash on loopback is acceptable) |

`GET /` serves the embedded panel shell with `no-store`, `GET /admin/*` its assets with `no-cache`
and an ETag (§panel). The MCP client
endpoints `/mcp/{name}` are the MCP plugin's domain (ADR-018, §mcp.endpoint).

## §host.wire — HTTP wire rules

Every `/api/*` response is a contract with the panel and with scripts that call it.

- **camelCase everywhere** (`#[serde(rename_all = "camelCase")]`).
- **Absent is not null.** The panel tests `undefined` in places (`bodyGone`, `childrenMb`,
  `measuredAt`): optional fields use `skip_serializing_if = "Option::is_none"`.
- **Numbers keep their shape.** `gatewayMb: 117.5` is a float with one decimal.
- **Error shapes differ by route on purpose.** MCP endpoints answer JSON-RPC
  (`{jsonrpc, error: {code: -32603, message}, id: null}`); admin routes answer
  `{error: "..."}`. Each refusal returns its route's own shape; do not unify them behind one
  axum error type.
- **Revisions.** A mutation of shared config names the `rev` it was planned against and fails
  with 409 on a mismatch, so two panels never silently overwrite each other (§host.config).

The golden capture of every `/api/*` response (asserting the shapes above wholesale) is still
open; today the shapes are pinned by the per-route tests.

## §host.tools — Tools a plugin offers the assistant

A plugin may declare tools an assistant calls. They are data on its descriptor, like its pages
and route prefixes, so the catalog is whole while the plugin is off. `ToolRegistry`
(`crates/swiss-host/src/services/tools.rs`, held by `RuntimeServices`) collects them at
registration and dispatches every call. Module `swiss` is always serving, which is where
host-owned tools live. The composition registers that module's declarations and handlers;
it is not a plugin, so a missing swiss handler is `failed` on the call rather than a
failed start. A handler's `Err` is already an answer. `ToolRegistry::call_route` is how a
handler reaches one of its module's routes after choosing among them.

**A declaration** is `ToolDecl {name, effect, label, description, schema, binding, answer}`:

- **`name`** is `[a-z][a-z0-9_]{0,63}`, the owner's id and `_` first (`mcp_stop`,
  `swiss_status`). A duplicate, or a name outside its owner's prefix, is refused at
  registration, as a duplicate route is. No dots: a function name on the wires the assistant
  speaks is `[a-zA-Z0-9_-]`.
- **`effect`** is `read` (changes nothing; it may spend a model), `operate` (moves a running
  state and persists nothing beyond that state), `configure` (writes a definition, a host-key
  trust or a skill) or `exec` (runs something whose effects swiss cannot bound). The higher one
  when in doubt. `page` and `secret` are not declared by a plugin.
- **`label`** is a few English words, the panel's fallback. **`description`** is model-facing
  English, at most 1 024 characters, static bytes.
- **`schema`** is a JSON Schema object, `additionalProperties: false`, every property described,
  at most 4 KiB. A property of type `object` is an open map (`additionalProperties: true`):
  environment names and a called tool's arguments are not known when the tool is declared.
  None has an `actor` property. The checker is the registry's own subset
  (object, properties, required, additional properties, type, items, enum), not a schema crate.
- **`binding`** is one of three:
  - `route {method, path}`. Each `{x}` in the path comes from argument `x`, percent-encoded, and
    an absent one is refused. The other arguments are the JSON body (POST, PUT) or the query
    (GET, DELETE).
  - `run {action}`. A run is submitted to the coordinator (§host.actions) with the arguments as
    its input and awaited to its terminal state. The answer is the run's wire shape, output
    included. Its actor is the caller (`assistant:<run id>`, `cli`, or `api`),
    never an argument.
  - `handler`. The running instance registers it through `PluginScope::tool` and loses it at
    stop. A declared handler tool with no handler after `start` returns is a failed start.
- **`answer`** lists the JSON pointers kept from a route's body (the whole body, when none) and
  a byte ceiling: 16 KiB by default, 64 KiB at most. A cut answer says `truncated: true`.

**Dispatch.** A route-bound call is a request through the router `build_app` returned. The
composition binds that router once after building it and drops it in `RuntimeServices::shutdown`,
which breaks the cycle the handle makes. The request carries no `ConnectInfo`, so it passes the
loopback guard and the session gate (§host.boundary, §host.session), and the plugin boundary
still answers for a plugin that is not serving (§host.routes). The registry puts the caller on
the request as a `ToolCaller` extension, and `POST /api/runs` records that caller as the run's
actor over any `actor` in the body. Arguments are checked against the schema before
dispatch; an `actor` key is `args.invalid` at `/actor`. Every answer then passes the vault mask
(every stored value of 8 bytes or more, §host.vault). The answer is `{ok: true, result}` or
`{ok: false, code, error, hint?}`. `POST /api/tools/{name}/call` answers 200 for both; 400 is
only a body that is not `{args, actor?}`.

| `code` | When |
|---|---|
| `module.off` | The owner is not serving. `hint` is `Plugins` |
| `tool.unknown` | No tool by that name in this build |
| `tool.changed` | The caller's frozen declaration differs from the live one. `error` is `start a new conversation` |
| `args.invalid` | The schema refused the arguments, a path placeholder was absent, or `actor` was one. `error` is the JSON pointer |
| `refused` | The route's own 4xx. `error` is its text and `status` its status |
| `failed` | A 5xx, a failed or timed-out run, a missing handler, or a handler's error |

Replacing a module's live declaration, same name and same module, is what makes a caller
still holding the previous one answer `tool.changed`.

**Routes** (host-owned, the table above):

- `GET /api/tools` → `{tools: [{name, module, effect, label, description, schema, serving}]}`,
  sorted by name, every declaration in this build.
- `POST /api/tools/{name}/call` `{args, actor?}`. Omitted `actor` is `api`. The caller holds the
  admin session, as for every `/api/*`. There is no server-side approval on this route: its
  caller can already reach every route the tools wrap.

**The registered tools.** The table lists read, operate, configure, exec and secret
tools. Route bindings follow the mounted API:

- `mcp_details` is `GET /api/mcps/{name}/details`. `GET /api/mcps/{name}/{kind}` lists tools,
  resources or prompts only.
- `memory_search` is `GET /api/knowledge/search`.
- `remote_run_output` is `GET /api/remote/runs/{id}/output`. `GET /api/remote/runs/{id}` is
  the record.
- `tunnels_start` and `tunnels_stop` are handlers. An `id` starts or stops that rule; no
  `id` is `POST /api/tunnels/start-all` or `stop-all`.
- `process_log` is `GET /api/process/apps/{name}/log`. `tail` is the route's own query;
  omitted, the route's default applies.
- `swiss_status` reports `build`, `uptimeMs`, `port` and `modules` (`id`, `state`,
  `lastError` when there is one). Within an assistant conversation it also compares the
  frozen tools with the current registry. `missing` lists serving modules absent from the
  freeze, `toolsCurrent` is true when that list is empty, `off` lists frozen modules that
  have stopped serving, and `approval` lists the classes that run without asking
  (§llm.assistant).
- `swiss_logs` reads the tail of `gateway-<port>.log`, at most 200 lines, then the answer
  is masked. A foreground serve that has not redirected its streams answers `absent: true`.
- `swiss_config_schema`, `swiss_config_show`, `swiss_config_plan` and `swiss_config_apply`
  call setup's core (§host.setup). A fragment may name `mcps`, `plugins`, `tunnels`, `remote`
  (its `targets`) or `clients`. A `secrets` section is refused. `swiss_config_schema
  {section?}` is `swiss setup schema` over those five, one section or all five. Its `shape`
  line says a section maps names to definitions, never a list; a GLM walk first planned a
  list. `secrets` and `machine` answer `refused` with why a plan does not set them, and
  `plugins.<id>` is that plugin's row schema as the gateway answers it
  (`config_tools::tests::a_config_schema_names_what_a_fragment_may_say`). This process keeps the
  32 newest plans. Each holds its fragment, displayed diff and the state its edits depend on.
  Apply checks both the diff and that state before writing. Each owning store also checks the
  approved state at the write. MCP definitions, tunnel connections and rules, and remote targets
  are checked individually. A planned creation needs a free name. Tunnel names used for
  updates must still be unique. A plugin merge patch checks the fields it touches and a requested
  toggle checks the enable flag, so concurrent edits to other fields can still merge. Client
  configuration only adds missing entries. A conflict answers `refused` and asks for a new plan.
  If any item fails, is blocked, or still needs input, the tool answers `ok: false` and includes
  the masked, size-limited item report in `result`, including work that already succeeded.
  When the item list exceeds the response limit, the report keeps the counts and identifies
  up to eight incomplete items.
  `swiss_config_show {section?}` reads the masked
  gateway manifest. Its sections are `machine`, `secrets`, `plugins`, `tunnels`, `mcps`
  and `remote`. `swiss_config_remove` takes `{kind, name}` and
  calls that kind's delete route: `mcp`, `job`, `connection`, `rule`, `target`. A kind
  with none is refused. `name` is one path segment, percent-encoded: an empty name, `.`,
  `..`, a control character or any of `/ \ ? #` is refused, so the URL parser of the
  loopback request cannot fold it into another kind's route while the card names this
  one. The approval frame carries the plan's diff, or for a removal what goes and the
  rules that still point at it.

| Module | Tool | Effect | Binding |
|---|---|---|---|
| `swiss` | `swiss_status` | read | handler |
| | `swiss_module_enable`, `swiss_module_disable` | operate | `POST /api/plugins/{id}/enable`, `…/disable` |
| | `swiss_config_schema` | read | handler: setup's schema, one fragment section or all, or `plugins.<id>` |
| | `swiss_config_show` | read | handler: setup's show, one section or all |
| | `swiss_config_plan` | read | handler: a fragment planned by setup; answers `planId` and the diff |
| | `swiss_config_apply` | configure | handler: applies the stored fragment when the diff still matches |
| | `swiss_config_remove` | configure | handler: `DELETE` of an mcp, job, connection, rule or target |
| | `swiss_secret_request` | secret | handler: asks the human; the value is never an argument or an answer |
| | `swiss_secret_list` | read | `GET /api/secrets` |
| | `swiss_secret_delete` | configure | `DELETE /api/secrets/{name}?rev=` |
| | `swiss_logs` | read | handler |
| | `swiss_runs`, `swiss_run_output` | read | `GET /api/runs`, `GET /api/runs/{id}/output` |
| | `swiss_run_cancel` | operate | `POST /api/runs/{id}/cancel` |
| | `swiss_skills` | read | `GET /api/skills` |
| | `swiss_update_check` | read | `GET /api/update/check` |
| | `swiss_skill_install` | configure | `POST /api/skills/install` |
| | `swiss_port_set` | configure | `POST /api/gateway/port` (§host.port) |
| | `swiss_skills_refresh` | configure | `POST /api/skills/refresh` |
| | `swiss_autostart_set`, `swiss_path_set` | configure | `PUT /api/autostart`, `PUT /api/user-path` |
| | `swiss_groups_set`, `swiss_group_rename`, `swiss_group_move` | configure | `PUT /api/groups/{scope}`, `POST …/rename`, `PUT …/members/{id}` (§host.groups) |
| `mcp` | `mcp_list` | read | `GET /api/mcps` |
| | `mcp_details`, `mcp_calls`, `mcp_revisions` | read | `GET /api/mcps/{name}/details`, `…/calls`, `…/revisions` |
| | `mcp_tools` | read | `GET /api/mcps/{name}/tools`: names, schemas and `disabledTools`, paged by `cursor` |
| | `mcp_start`, `mcp_stop`, `mcp_restart` | operate | `POST /api/mcps/{name}/start`, `…/stop`, `…/restart` |
| | `mcp_call` | exec | `POST /api/mcps/{name}/call` |
| | `mcp_restore` | configure | `POST /api/mcps/{name}/revisions/{index}/restore` |
| | `mcp_rename` | configure | `POST /api/mcps/{from}/rename`; the new name is the body's `name` |
| | `mcp_tool_toggle`, `mcp_resources_toggle` | configure | `POST /api/mcps/{name}/tools/{tool}`, `…/resources-toggle` |
| | `mcp_traffic_clear` | operate | `DELETE /api/traffic` |
| `tunnels` | `tunnels_list` | read | `GET /api/tunnels` |
| | `tunnels_test` | read | `POST /api/tunnels/connections/{id}/test` |
| | `tunnels_start`, `tunnels_stop` | operate | handler |
| | `tunnels_port` | read | `GET /api/tunnels/port/{port}` |
| | `tunnels_port_free` | exec | `POST /api/tunnels/port/{port}/free` |
| | `tunnels_trust` | configure | `POST /api/tunnels/connections/{id}/trust` |
| `jobs` | `jobs_list`, `jobs_runs` | read | `GET /api/jobs`, `GET /api/jobs/{name}/runs` |
| | `jobs_run` | exec | `POST /api/jobs/{name}/run` |
| | `jobs_save` | exec | `PUT /api/jobs/{name}`; a saved job runs its command later unasked |
| `data` | `data_connections` | read | `GET /api/db` |
| | `data_ask` | read | handler: asks a database agent within an assistant conversation (§llm.assistant) |
| `process` | `process_list`, `process_children`, `process_log` | read | `GET /api/process`, `…/children`, `…/apps/{name}/log` |
| | `process_start`, `process_stop`, `process_restart` | operate | `POST /api/process/apps/{name}/start`, `…/stop`, `…/restart` |
| | `process_child_stop` | operate | `POST /api/process/children/{pid}/stop` |
| `terminal` | `terminal_sessions` | read | `GET /api/terminal/sessions` |
| `llm` | `llm_status`, `llm_runs` | read | `GET /api/llm/status`, `GET /api/llm/history/runs` |
| `remote` | `remote_targets`, `remote_runs`, `remote_run_output` | read | `GET /api/remote/endpoints`, `…/runs`, `…/runs/{id}/output` |
| | `remote_cat` | read | run `remote.cat` |
| | `remote_exec`, `remote_write`, `remote_sync`, `remote_pull` | exec | runs `remote.exec`, `remote.write`, `remote.sync`, `remote.pull` |
| `memory` | `memory_search`, `memory_sync_status` | read | `GET /api/knowledge/search`, `GET /api/knowledge/sync` |
| | `memory_ask` | read | `POST /api/knowledge/ask` |
| `lane` | `lane_list` | read | `GET /api/lane` |
| | `lane_release` | operate | `POST /api/lane/{id}/release` |
| `progress` | `progress_list`, `progress_task` | read | `GET /api/progress`, `GET /api/progress/{id}` |

`POST /api/lane/{id}/done` is the lane client's own report of an exit code, so no tool
binds it; `lane_release` is the operator's way to free a hold. Group tools name the scope
from `mcps`, `conns`, `rules`, `jobs`, `secrets` and `tokens`. The machine section is read
through `swiss_config_show` and switched by `swiss_autostart_set` and `swiss_path_set`, since
a fragment does not set it.
