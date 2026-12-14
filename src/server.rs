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

//! The gateway's boot sequence — the port of `index.ts`, shared by `swiss serve` (foreground) and
//! the detached daemon: PATH repair, proc-PID reaping, tunnel boot (with the forward-port
//! first-run import), MCP registration, and the shutdown order (tunnels close before the
//! registry, so every forwarded local port is released while MCP connections still drain).

use std::sync::Arc;

use crate::app::{build_app, AppContext};
use crate::bootstrap::ensure_first_run;
use serde_json::json;
use swiss_core::log;
use swiss_core::secure::envstore::{env_store_path, inject_env_store};
use swiss_core::secure::secretstore::{inject_vault, secret_store_path};
use swiss_host::config::{config_path, load_config};
use swiss_host::managed::ManagedStore;
use swiss_host::token::TokenManager;
use swiss_mcp::adapters::make_adapter;
use swiss_mcp::registry::{Registry, Source};

pub async fn run_gateway() -> Result<(), String> {
    let booted = std::time::Instant::now();
    // A daemon's stdout and stderr ARE gateway-<port>.log, and a child spawned with stdio set
    // would inherit every inheritable handle this process holds - the log included - holding
    // its rotation hostage for the app's whole life (SPEC §host.daemon, §process.detached).
    // Before any spawn exists: the detaching `start` does the same on its side.
    swiss_core::platform::keep_std_handles_from_children();
    // Who started us - the attribution the 2026-09-14 deploy incident had to reconstruct
    // from session transcripts by hand (two sessions started the same production four
    // minutes apart, and neither daemon could say who had launched it). `swiss start`
    // hands its launcher's pid+argv over in SWISS_SPAWNER at spawn - the launcher exits
    // by design, so the environment is the only channel that outlives it. A foreground
    // `serve` has no handoff and falls back to the platform snapshot: parent pid + image
    // name, read while the starting shell is usually still alive.
    let spawner = std::env::var(swiss_core::env::SPAWNER_ENV)
        .ok()
        .and_then(|value| serde_json::from_str(&value).ok());
    // SAFETY: same argument as the PATH repair below - boot is single-threaded on the
    // current_thread runtime, and the removal keeps launcher attribution out of every
    // child this gateway will spawn.
    unsafe { std::env::remove_var(swiss_core::env::SPAWNER_ENV) };
    // Read while the variable still exists: this serve was detached by a `swiss start`
    // exactly when a launcher handed over its attribution (SPEC §process.apps — "start
    // with swiss" runs on a daemon only). Everything after boot sees only the copy.
    let is_daemon = spawner.is_some();
    let mut lineage = json!({ "pid": std::process::id() });
    if let Some(spawner) = spawner {
        lineage["started_by"] = spawner;
    }
    if let Some(parent) = swiss_core::platform::parent_process() {
        lineage["parent"] = json!({ "pid": parent.pid, "name": parent.name });
    }
    log::log("info", "gateway booted", Some(lineage));

    // A detached `swiss start` (and Cursor's agent shell) often inherit a PATH that is missing
    // user-level bins — uv/uvx live in ~/.local/bin. Put them back before any proc MCP spawns.
    // Safe to set here: boot is single-threaded on the current_thread runtime, before any task
    // that could read the environment concurrently has been spawned.
    let login_path = swiss_host::pathenv::login_path_from_env();
    unsafe { std::env::set_var("PATH", &login_path) };

    // Create the data dir, seed a default config, and guarantee a token exists — before
    // load_config reads that token. A no-op on every boot after the first.
    ensure_first_run();
    // Load the sealed env store into the in-process overlay (the .env replacement), then read
    // the config through it. The vault (SPEC §host.vault) loads the same way — into its own lookup
    // path, never into the env overlay: nothing merges vault values into a child environment.
    inject_env_store(&env_store_path());
    inject_vault(&secret_store_path());
    let cfg = load_config(&config_path())?;
    // One source of truth for plugin rows from here on: the store wraps the raw config as
    // loaded (legacy root rows work as-is; versioned plugins.<id> rows take precedence) and
    // every plugin enable/disable/config write goes through its revision-checked CAS. No
    // migration happens at boot — the file is only written when an operator changes something.
    let config_store =
        swiss_host::config_store::ConfigStore::from_loaded(config_path(), cfg.raw.clone());

    // Reap proc-MCP children a PREVIOUS instance orphaned when it was hard-killed (task /End,
    // crash) before close() could tree-kill them. Read from a persisted ledger of spawned PIDs,
    // so it catches ANY proc command. Runs before any proc MCP of ours starts. The ledger file
    // is PORT-scoped: pidfiles promise two instances on different ports coexist
    // (gateway-<port>.pid), and a shared ledger let instance B's reap kill instance A's LIVE
    // proc children — "alive and not my descendant" cannot tell an orphan from a neighbour's
    // child. (The Node build also ran a command-line sweep for known MCP packages here; it
    // needs WMI for command lines, which is not ported — the ledger covers every child this
    // build spawns.)
    swiss_host::proc_pids::set_proc_pid_file(swiss_host::proc_pids::proc_pid_file(cfg.port));
    // Probe the port BEFORE reaping: the pid ledger is port-scoped, so a live gateway on this
    // port shares the very file about to be swept — reaping under its feet would tree-kill ITS
    // proc children. Something answering means this boot fails at bind anyway; the ledger stays
    // with its live owner. (`0.0.0.0` is a bind-all, not a connectable peer.)
    let probe_host = probe_host(&cfg.host);
    if tokio::net::TcpStream::connect((probe_host.as_str(), cfg.port))
        .await
        .is_ok()
    {
        log::warn(
            "port is already in use — skipping the orphan-proc reap",
            Some(json!({ "host": cfg.host, "port": cfg.port })),
        );
    } else {
        swiss_host::proc_pids::reap_proc_pids(std::process::id());
    }

    // Own the port BEFORE anything later in this boot touches shared state. The session file
    // below is rewritten with a CLI key fresh for THIS process (§host.session), the MCP loops
    // spawn children, runs.seq renumbers — all of it belongs to whichever boot actually serves
    // the port, and this boot can still die here: a second serve on an occupied port (a
    // `swiss start` that raced one, a serve started by a script) fails this bind in
    // milliseconds. Dying AFTER those writes is how 2026-10-30 left a home's session.json
    // holding a dead boot's key — healthy gateway, every ticket mint 401. Holding the bound
    // listener until axum::serve accepts below costs nothing: connections queue in the
    // backlog exactly as refused ones retried, and /health answers only when serving starts.
    let listener = tokio::net::TcpListener::bind((cfg.host.as_str(), cfg.port))
        .await
        .map_err(|err| {
            log::error(
                "listen failed",
                Some(json!({ "host": cfg.host, "port": cfg.port, "err": err.to_string() })),
            );
            format!(
                "listen {host}:{port} failed: {err}",
                host = cfg.host,
                port = cfg.port
            )
        })?;

    // The ONE call log for this app (S2 instantiation): the registry, the adapters and the
    // admin API all share this instance, so what an adapter records is exactly what the Logs
    // tab reads - and nothing outside this app can see it.
    let call_log = std::sync::Arc::new(swiss_mcp::calls::CallLog::at(
        swiss_core::paths::data_path(&["logs", "calls"]),
    ));
    let registry = Registry::new(15_000, call_log.clone());
    let store = Arc::new(ManagedStore::open());

    // --- the composition point (host/builtin.rs carries the design) ----------------------------
    // Every subsystem below is a plugin wrapped in host/builtin.rs; whether it STARTS is the
    // plugin's lifecycle decision, read from its config row (default-on) and reconciled by the
    // host. The downstream objects are constructed unconditionally — they hold no sockets and
    // cost no I/O until their plugin starts — so a plugin enabled at runtime has something
    // real to start, and a disabled one stays a cheap wrapper around state files it never
    // touches. (The first-run tunnel import and the boot starts moved INTO the plugins.)

    // Tunnels come up BEFORE the MCP registration loops (Node index.ts's order): an SSH
    // handshake takes seconds and must never sit behind a slow MCP start, and an MCP whose
    // database is only reachable through a tunnel gets its tunnel first. The store loads before
    // requests are accepted so the panel sees persisted connections and rules.
    let tunnel_store = Arc::new(std::sync::Mutex::new(
        swiss_tunnels::tunnel::TunnelStore::new(
            swiss_core::paths::data_path(&["tunnels.json"]),
            cfg.port,
        ),
    ));
    let tunnel_manager = swiss_tunnels::tunnel::TunnelManager::new(
        tunnel_store.clone(),
        Some(crate::mcp_link::registry_view(registry.clone())),
    );
    let tunnels = Arc::new(swiss_tunnels::tunnel::Tunnels {
        store: tunnel_store,
        manager: tunnel_manager.clone(),
        mcp_display: Some(crate::mcp_link::registry_display(registry.clone())),
    });

    // The shared runtime services (SPEC §host.plugins, SPEC §jobs) — built BEFORE the MCP
    // registration loops, because a proc MCP's adapter needs the children registry its
    // spawned child will register into (SPEC §process.children). The action registry, the
    // bounded run pool and the one child-process supervisor are constructed here, owned by
    // no plugin — the /api/actions and /api/runs surface reads them even while every
    // provider is disabled.
    // The panel stamp is injected here so the bus crate never names the panel
    // (SPEC §bus.link). WELCOME and BUILD carry whatever this function returns.
    let services = swiss_host::services::RuntimeServices::with_stamp(
        swiss_host::services::BootInfo {
            port: cfg.port,
            is_daemon,
        },
        Arc::new(swiss_panel::admin::panel_version_stamp),
    );
    // Run numbering continues across restarts (SPEC §remote.history): the remote record is
    // keyed by run id, and a counter that restarted at 0 every boot filed two runs under
    // one number.
    services
        .runs
        .persist_sequence(swiss_core::paths::data_path(&["runs.seq"]));

    // Register + start every config-defined MCP; one failure must not take down the rest.
    for (name, def) in cfg.servers.clone() {
        register_one(
            &registry,
            &store,
            &services.children,
            &name,
            def,
            Source::Config,
            &call_log,
        )
        .await;
    }

    // Restore user-added MCPs from managed.json; start the ones marked enabled. An `override`
    // entry replaces a config-file MCP's def (edits to config MCPs persist here).
    for m in store.all() {
        if m.override_ && registry.has(&m.name) {
            // `start: m.enabled` — an override must not resurrect an MCP the user stopped, and
            // the config loop above already left a disabled one unstarted.
            let seat = swiss_mcp::adapters::McpChildSeat::new(
                std::sync::Arc::clone(&services.children),
                &m.name,
                &registry,
                &store,
            );
            let adapter = match make_adapter(&m.def, &m.name, &call_log, Some(seat)) {
                Ok(adapter) => adapter,
                Err(err) => {
                    log::error(
                        "config mcp override failed",
                        Some(json!({ "name": m.name, "err": err })),
                    );
                    continue;
                }
            };
            if let Err(err) = registry
                .update_def(&m.name, m.def.clone(), adapter, m.enabled)
                .await
            {
                log::error(
                    "config mcp override failed",
                    Some(json!({ "name": m.name, "err": err })),
                );
                continue;
            }
            log::log(
                "info",
                "config mcp override applied",
                Some(json!({ "name": m.name, "type": m.def.type_(), "enabled": m.enabled })),
            );
            continue;
        }
        if registry.has(&m.name) {
            continue; // never overwrite a config MCP with a non-override
        }
        register_one(
            &registry,
            &store,
            &services.children,
            &m.name,
            m.def.clone(),
            Source::Managed,
            &call_log,
        )
        .await;
    }

    // The terminal routes' state slot (SPEC §terminal.api): built before the host so the router
    // mounted below and the plugin instance that fills the slot share ONE seat, the
    // ctx.tunnel_links pattern — an empty slot is a live state (the plugin is not
    // serving), not a different router.
    let terminal_state = swiss_plugins::terminal_api::TerminalState::new();

    // The /api/remote routes' state slot (SPEC §remote): the same one-slot pattern as the
    // terminal state above - built before the host so the router mounted below and the
    // plugin instance that fills the slot share ONE seat.
    let remote_state = swiss_remote::api::RemoteState::new();

    // The lane's slot (SPEC §lane): the same one-slot pattern - the router mounted below and
    // the plugin instance that fills the slot share ONE seat.
    let lane_slot = swiss_plugins::lane::LaneSlot::new();

    // The progress store's slot (SPEC §progress): the same one-slot pattern.
    let progress_slot = swiss_plugins::progress::ProgressSlot::with_link_opener(Arc::new(crate::cli::try_open_in_browser));

    // The /api/process routes' state slot (SPEC §process.apps): the same one-slot
    // pattern a third time - the process plugin (registered with the built-ins, LAST,
    // so it starts FIRST) installs into it, and while it is off every route under
    // the prefix answers the structured 503 through the plugin boundary.
    let process_state = swiss_process::api::ProcessState::new();

    // Scheduled command jobs (a Rust-side subsystem; see src/jobs/mod.rs). One task ticking
    // once a second, no per-job tasks, and an empty jobs.json is a no-op - the feature costs
    // nothing until a job exists. Opened unconditionally; whether its scheduler tick runs is
    // the jobs plugin's lifecycle decision (host/builtin.rs), not a boot-time branch here.
    // Its runs go through the shared coordinator above: the scheduler decides WHEN, the
    // coordinator owns the run and the supervisor owns the child process.
    let jobs = swiss_jobs::jobs::JobSystem::open(
        swiss_core::paths::data_path(&["jobs.json"]),
        services.clone(),
        config_store.clone(),
    );

    // Named per-client tokens, seeded from the existing secret so clients already configured
    // keep authenticating (as the "default" token). A pre-multi-token rotation in managed.json
    // takes precedence over the .env seed.
    let tokens = Arc::new(TokenManager::new(
        store.clone(),
        swiss_host::managed::load_managed_token(&swiss_core::paths::data_path(&["managed.json"]))
            .as_deref()
            .or(Some(cfg.token.as_str())),
    ));

    // The ONE traffic ring for this app (S2 instantiation, beside the call log above): the
    // constructor restores the pre-restart tail synchronously, before the server accepts
    // requests, so the first panel poll sees the history that was there before the restart.
    let traffic = std::sync::Arc::new(swiss_mcp::traffic::TrafficLog::at(
        swiss_core::paths::data_path(&["logs"]),
    ));

    let ctx = AppContext::new(
        registry.clone(),
        tokens,
        store.clone(),
        call_log.clone(),
        traffic.clone(),
        cfg.token_env.clone(),
        cfg.port,
    );
    // The admin session (SPEC §host.session), before anything can accept a request: the signing key is
    // carried over (signed-in browsers stay signed in), the CLI key is fresh for this process.
    // A home whose session file cannot be sealed cannot authenticate anyone, and a gateway that
    // cannot authenticate must not serve its admin surface - so this is fatal, not a warning.
    let session = crate::session::AdminSession::load_or_create(
        &swiss_core::paths::data_path(&[crate::session::SESSION_FILE]),
        cfg.port,
    )?;
    let _ = ctx.session.set(session);
    // The machine-level settings: only the real gateway writes the OS (see AppContext).
    let _ = ctx.autostart.set(Arc::new(crate::autostart::OsAutoStart));
    let _ = ctx.user_path.set(Arc::new(crate::userpath::OsUserPath));
    let _ = ctx
        .update_check
        .set(Arc::new(crate::update_check::GithubUpdateCheck));
    let _ = ctx.update_apply.set(crate::update::real_spawner());
    let _ = ctx.port_move.set(crate::port_move::real(cfg.host.clone()));
    // A previous apply's parked exe is no longer needed once this process is the one
    // that came up. A live updater still holds the lock, and its `.old` stays until
    // that process exits. Off the accept path: the listener does not wait for the delete.
    let home = swiss_core::paths::data_dir();
    let _ = std::thread::Builder::new().name("update-cleanup".into()).spawn(move || {
        if let Ok(exe) = std::env::current_exe() {
            crate::update::replace::cleanup_after_boot(&exe, &home);
        }
    });
    if let Ok(mut links) = ctx.tunnel_links.write() {
        *links = Some(tunnel_manager.clone());
    }
    // The two tunnel scopes join the family table (SPEC §host.groups): conns and rules over the
    // one tunnels.json, siblings of the mcps scope AppContext registers natively. Registered
    // here - the composition point - because the host carries no per-scope arm, and a
    // disabled tunnels plugin must not take the family's other scopes down with it.
    swiss_tunnels::tunnel::register_tunnel_scopes(&ctx.group_scopes, &tunnels.store);
    // Jobs join the same table (SPEC §host.groups): one scope over the plugins.jobs.config row.
    // Every mutation lands through apply-in-place like any other config edit - never a
    // restart - which is what keeps moving a job between groups side-effect free.
    swiss_jobs::jobs::groups::register_job_scopes(&ctx.group_scopes, &jobs);
    // The /api/db routes lease through the SAME catalog instance the MCP plugin will
    // register into — set before build_app mounts the router (SPEC §host.seats).
    let _ = ctx.catalog.set(services.catalog.clone());
    // The same hub the plugins will register on (SPEC §bus). Set before the listener
    // accepts, like the catalog beside it.
    let _ = ctx.bus.set(services.bus.clone());
    // HOST.TOKENS (SPEC §host.tokens): create, rotate, remove and a tokens group
    // edit. Installed once the hub exists; a refused write never reaches it.
    let tokens_bus = services.bus.clone();
    let tokens_note = std::sync::Arc::new(move || {
        swiss_host::notice::publish(
            &tokens_bus,
            swiss_bus::pb::v1::HostSub::Tokens as u32,
            swiss_bus::pb::v1::TokensId::TokensChanged as u32,
        );
    });
    ctx.tokens.set_notice(Some(tokens_note.clone()));
    ctx.group_scopes.set_notice("tokens", tokens_note);
    // HOST.VAULT (SPEC §host.vault). The vault lives in swiss-core, which cannot
    // hold the bus, so the hook is process-wide. A secrets group edit is a
    // set_vault_groups write and publishes there; a second GroupScopes hook
    // would be a second frame for the same Ok.
    let vault_bus = services.bus.clone();
    swiss_core::secure::secretstore::set_vault_notice(Some(std::sync::Arc::new(move || {
        swiss_host::notice::publish(
            &vault_bus,
            swiss_bus::pb::v1::HostSub::Vault as u32,
            swiss_bus::pb::v1::VaultId::VaultChanged as u32,
        );
    })));
    // JOBS.LIST (SPEC §jobs.panel). A definition write and a settled run fact publish
    // from the jobs system. A group edit is that definition write.
    let jobs_bus = services.bus.clone();
    jobs.set_list_notice(Some(std::sync::Arc::new(move || {
        swiss_host::notice::publish_at(
            &jobs_bus,
            swiss_bus::pb::v1::Module::Jobs as u32,
            swiss_bus::pb::v1::JobsSub::List as u32,
            swiss_bus::pb::v1::JobsListId::JobsListChanged as u32,
        );
    })));
    // MCP.SERVERS (SPEC §mcp.registry). Lifecycle and probe changes publish from
    // the registry. A group edit is not one of those writes, so the route publishes it.
    let mcp_bus = services.bus.clone();
    let mcp_note = std::sync::Arc::new(move || {
        swiss_host::notice::publish_at(
            &mcp_bus,
            swiss_bus::pb::v1::Module::Mcp as u32,
            swiss_bus::pb::v1::McpSub::Servers as u32,
            swiss_bus::pb::v1::ServersId::ServersChanged as u32,
        );
    });
    registry.set_notice(Some(mcp_note.clone()));
    ctx.group_scopes.set_notice("mcps", mcp_note);
    let health = registry.clone();
    health.hold_while_demanded(services.bus.demand(
        swiss_bus::pb::v1::Module::Mcp as u32,
        swiss_bus::pb::v1::McpSub::Servers as u32,
    ));
    // TUNNELS.TABLE for a group edit (SPEC §tunnels.panel). A conns or rules write
    // lands in the store, not through the manager, so the route publishes it. The
    // manager's own hook covers state and definition writes.
    let tunnels_bus = services.bus.clone();
    let tunnels_note = std::sync::Arc::new(move || {
        swiss_host::notice::publish_at(
            &tunnels_bus,
            swiss_bus::pb::v1::Module::Tunnels as u32,
            swiss_bus::pb::v1::TunnelsSub::Table as u32,
            swiss_bus::pb::v1::TunnelsTableId::TunnelsTableChanged as u32,
        );
    });
    ctx.group_scopes.set_notice("conns", tunnels_note.clone());
    ctx.group_scopes.set_notice("rules", tunnels_note);
    // The consoles' history (SPEC §data.history): constructed closed here so the /api/db mount
    // can carry it; the Data plugin's start opens logs/data.db and its stop closes it.
    let data_history = swiss_data::history::DataHistory::new(swiss_core::paths::data_path(&["logs"]));
    let _ = ctx.data_history.set(data_history.clone());
    // The children registry of the shared services (SPEC §process.children): /api/memory
    // reads its roots from here, and every MCP seat built after this point carries it.
    let _ = ctx.children.set(services.children.clone());
    // HOST.MEMORY (SPEC §host.memory). One sample while any page holds the topic,
    // at once when the first subscriber arrives, then every 6 s. Nobody looking,
    // nothing is sampled.
    let memory_children = services.children.clone();
    swiss_host::mem::spawn_gateway_sampler(
        services.bus.clone(),
        services.bus.demand(
            swiss_bus::pb::v1::Module::Host as u32,
            swiss_bus::pb::v1::HostSub::Memory as u32,
        ),
        move || memory_children.roots(),
    );

    // The plugin host (SPEC §host.plugins). The four built-ins register in inventory/page order
    // (MCP+Traffic, Tunnels, Data, Jobs) and boot in the REVERSE, so tunnels come up before
    // the MCPs that may ride them — the old boot order, now expressed as data. A plugin whose
    // start fails is recorded on its inventory row and the boot continues: one plugin's
    // failure is a row, never a failed gateway.
    let mut host = swiss_host::host::PluginHost::new(config_store.clone());
    // HOST.PLUGINS (SPEC §host.plugins): the shell re-reads the inventory when a
    // plugin's state, last error or saved config moves. Installed before register
    // so a boot reconcile can publish.
    host.set_plugins_bus(services.bus.clone());
    // Declarations are collected at register (SPEC §host.tools). The router is bound
    // after build_app, once the routes exist to dispatch through.
    host.set_tools(services.tools.clone());
    services
        .tools
        .register_module("swiss", &crate::assistant_catalog::swiss_tools())
        .expect("the host tools register");
    let deps = crate::builtin::BuiltinDeps {
        registry: registry.clone(),
        managed: store.clone(),
        jobs: jobs.clone(),
        tunnels: tunnels.clone(),
        tunnel_manager: tunnel_manager.clone(),
        services: services.clone(),
        call_log: call_log.clone(),
        traffic: traffic.clone(),
        logs_dir: swiss_core::paths::data_path(&["logs"]),
        process_state: process_state.clone(),
        data_history,
    };
    crate::builtin::register_all(&mut host, &deps)
        .expect("the built-in plugins register without id or route conflicts");
    host.register(Arc::new(swiss_plugins::terminal::TerminalPlugin::new(
        services.clone(),
        terminal_state.clone(),
    )))
    .expect("the terminal plugin registers");
    // The lane plugin (SPEC §lane): the machine-wide queue for heavy commands.
    host.register(Arc::new(swiss_plugins::lane::LanePlugin::new(
        services.clone(),
        lane_slot.clone(),
    )))
    .expect("the lane plugin registers");
    // The progress plugin (SPEC §progress): what each agent's long task has done and is doing.
    host.register(Arc::new(swiss_plugins::progress::ProgressPlugin::new(
        services.clone(),
        progress_slot.clone(),
    )))
    .expect("the progress plugin registers");
    // The remote plugin (SPEC §remote): the #remote targets page, the /api/remote routes,
    // the actions and the builtin remote MCP (R7) - and deliberately no capability
    // requirement, so the target table stays editable while tunnels is off. The
    // registry + call log ride along so the plugin can mount /mcp/remote on the
    // same surfaces every other MCP uses.
    let remote_plugin = Arc::new(swiss_plugins::remote::RemotePlugin::new(
        services.clone(),
        remote_state.clone(),
        registry.clone(),
        call_log.clone(),
        swiss_core::paths::data_path(&["logs"]),
    ));
    // The llm plugin (SPEC §llm): the Providers, Embedding and Agents pages, the
    // /api/llm routes and the telemetry exporter. Its applied row is one shared state
    // every consumer reads at the moment it asks.
    let llm_state = swiss_llm::LlmState::new();
    // The Data agent's analysis ledger (SPEC §data.analysis): opened once, and reconciled here -
    // an execution the previous process left "running" is marked interrupted before any route can
    // report it as still going. The tree 0.2.0 left in ~/llm is adopted first (SPEC §core.home).
    swiss_plugins::analysis::AnalysisStore::adopt_stray_home();
    let analysis_store = swiss_plugins::analysis::AnalysisStore::home();
    let interrupted = analysis_store.reconcile();
    if interrupted > 0 {
        swiss_core::log::log("info", "analysis ledger recovered", Some(serde_json::json!({ "interrupted": interrupted })));
    }
    let console_store = swiss_plugins::db_consoles::ConsoleStore::at(
        analysis_store.root().with_file_name("consoles"), services.bus.clone());
    let llm_plugin = Arc::new(swiss_plugins::llm::LlmPlugin::new(services.clone(), llm_state.clone(), console_store.clone()));
    // The memory plugin (SPEC §memory): the #memory page, the /api/knowledge
    // routes and the builtin memory MCP (twelve tools under /mcp/memory, every one
    // scoped by the caller's cwd). It requires "llm" for the semantic tier and sync
    // runs only: notes, search and the offline CLI work without it.
    let memory_state = Arc::new(swiss_plugins::memory_api::MemoryState::with_llm(llm_state.clone()));
    let memory_plugin = Arc::new(swiss_plugins::memory::MemoryPlugin::new(
        memory_state.clone(),
        registry.clone(),
        call_log.clone(),
        services.clone(),
    ));
    // The targets scope joins the SPEC §host.groups family over the SAME sealed table the plugin
    // serves (SPEC §remote.targets) - registered at the composition point like conns/rules, so a
    // stopped remote plugin does not take its grouping off the air.
    swiss_remote::register_remote_scopes(&ctx.group_scopes, &remote_plugin.system());
    host.register(remote_plugin).expect("the remote plugin registers");
    host.register(llm_plugin).expect("the llm plugin registers");
    host.register(memory_plugin).expect("the memory plugin registers");
    // The capability probe the inventory's requiresMet answers through (SPEC §host.seats): one
    // closure over the shared services, so "connection-catalog" tracks the catalog's real
    // presence as MCP starts and stops.
    host.set_capability_probe({
        let catalog = services.catalog.clone();
        let shells = services.shells.clone();
        let remote = services.remote.clone();
        let llm = llm_state.clone();
        Arc::new(move |cap: &str| match cap {
            "connection-catalog" => catalog.has_provider(),
            // SPEC §terminal.remote: the terminal plugin does NOT declare requires:["ssh-shell"] —
            // a local session needs no SSH at all — but the probe still answers, so the
            // inventory can say honestly whether remote targets are reachable.
            "ssh-shell" => shells.has_provider(),
            // SPEC §remote: the remote plugin deliberately does NOT declare
            // requires:["remote-transport"] (the target table must stay editable while
            // tunnels is off), but the probe still answers, so the inventory can say
            // honestly whether remote exec is currently possible.
            "remote-transport" => remote.has_provider(),
            // SPEC §llm: memory requires it; the models are there while the plugin serves.
            "llm" => llm.serving(),
            _ => false,
        })
    });
    let host = Arc::new(host);
    services
        .tools
        .set_handler(
            "swiss",
            "swiss_status",
            crate::assistant_catalog::swiss_status_handler(host.clone(), booted, ctx.port),
        )
        .expect("swiss_status handler");
    services
        .tools
        .set_handler("swiss", "swiss_logs", crate::assistant_catalog::swiss_logs_handler(cfg.port))
        .expect("swiss_logs handler");
    services
        .tools
        .set_handler("swiss", "swiss_config_schema", crate::config_tools::swiss_config_schema_handler(cfg.port))
        .expect("swiss_config_schema handler");
    services
        .tools
        .set_handler("swiss", "swiss_config_show", crate::config_tools::swiss_config_show_handler(cfg.port))
        .expect("swiss_config_show handler");
    services
        .tools
        .set_handler("swiss", "swiss_config_plan", crate::config_tools::swiss_config_plan_handler(cfg.port))
        .expect("swiss_config_plan handler");
    services
        .tools
        .set_handler("swiss", "swiss_config_apply", crate::config_tools::swiss_config_apply_handler(cfg.port))
        .expect("swiss_config_apply handler");
    services
        .tools
        .set_handler("swiss", "swiss_config_remove", crate::config_tools::swiss_config_remove_handler(cfg.port))
        .expect("swiss_config_remove handler");
    swiss_plugins::llm_assistant::plans::set_preview(crate::config_tools::remove_preview(cfg.port));
    services
        .tools
        .set_handler(
            "swiss",
            "swiss_secret_request",
            Arc::new(|_args, _caller| {
                Box::pin(async {
                    Err(swiss_host::services::tools::tool_error(
                        "refused",
                        "a secret is requested through the assistant, which never takes the value",
                    ))
                })
            }),
        )
        .expect("swiss_secret_request handler");
    {
        let weak = Arc::downgrade(&host);
        services.tools.set_serving(Arc::new(move |module: &str| {
            module == "swiss" || weak.upgrade().is_some_and(|host| host.is_active(module))
        }));
    }
    let _ = ctx.plugin_host.set(host.clone());

    // The subsystem routers, folded in one piece. Mounted INSIDE build_app's loopback guard:
    // axum's layer() only covers routes present at the call, so merging an extra tree after
    // build_app would leave every one of its routes outside the boundary — and the guard is
    // the only auth those trees have. build_app also folds them under the host's plugin
    // boundary, which answers a structured 503 on every path of a plugin that is not serving
    // (replacing the boot-time absent_router stubs: absence is now a live state, not a
    // different router).
    let extra = swiss_tunnels::tunnel::api::mount(tunnels.clone())
        .merge(swiss_jobs::jobs::api::mount(jobs.clone()))
        .merge(swiss_host::services::api::mount(services.clone()))
        // Inside the SAME guard and plugin boundary as the trees above: the terminal
        // routes are owned by the terminal plugin (route_owner prefix /api/terminal),
        // so a disabled plugin answers the structured 503 with no 503 of its own here.
        .merge(swiss_plugins::terminal_api::mount(terminal_state))
        // Same guard and boundary: the /api/lane tree is owned by the lane plugin.
        .merge(swiss_plugins::lane::api::mount(lane_slot))
        // Same guard and boundary: the /api/progress tree is owned by the progress plugin.
        .merge(swiss_plugins::progress::api::mount(progress_slot))
        // Same guard and boundary: the /api/remote tree is owned by the remote plugin
        // (route_owner prefix /api/remote), so a disabled plugin answers the structured
        // 503 here too.
        .merge(swiss_remote::api::mount(remote_state))
        // Same guard and boundary: the /api/knowledge tree is owned by the memory
        // plugin (route_owner prefix /api/knowledge), so a disabled plugin answers
        // the structured 503 here too.
        .merge(swiss_plugins::memory_api::mount(memory_state))
        // Same guard and boundary: the /api/llm tree is owned by the llm plugin.
        .merge(swiss_plugins::llm_api::mount_with_analysis(llm_state, services.clone(), analysis_store.clone(), console_store))
        // The /api/analysis tree belongs to the same plugin (route_owner /api/analysis): the
        // analyses, their revisions, executions and paged results (SPEC §data.analysis).
        .merge(swiss_plugins::analysis_api::mount(analysis_store, services.clone()))
        // Same guard and boundary a third time: the /api/process tree is owned by the
        // process plugin (route_owner prefix /api/process), so a disabled plugin
        // answers the structured 503 naming it - and a started app keeps running.
        .merge(swiss_process::api::mount(process_state));
    let app = build_app(ctx.clone(), Some(extra));
    // Route-bound tools dispatch through this router. Unbind is services.shutdown,
    // which runs after the listener stops (SPEC §host.tools).
    services.tools.bind(app.clone());

    // The listener was bound at the top of boot, before any shared state was touched; serving
    // — and with it /health — starts here.
    log::log(
        "info",
        "gateway listening",
        Some(json!({ "host": cfg.host, "port": cfg.port, "paths": registry.names() })),
    );

    // The plugins start BEHIND the open port (2026-09-28). They used to start FIRST and the
    // port came up only once the last of them had, so one slow plugin was the whole gateway's
    // outage: the 11:14 boot spent 32 s refusing connections on 19999 while the mcp plugin ran
    // into its own 30 s start timeout, and a redeploy's downtime is exactly that window (the
    // owner: "每次重新部署的时候，应该尽量少让 19999 端口不可用"). Serving first costs no honesty -
    // a route whose plugin is not serving yet already answers build_app's structured 503, which
    // says more than a refused connection - and /health, the panel and the admin API answer
    // while the MCPs warm up. The start keeps its own order (reverse registration) inside.
    tokio::spawn({
        let host = host.clone();
        let started = std::time::Instant::now();
        async move {
            host.start_enabled().await;
            log::log(
                "info",
                "plugins started",
                Some(json!({ "ms": started.elapsed().as_millis() as u64 })),
            );
        }
    });

    // Retention runs on a boot sweep plus an hourly timer: the per-append check inside
    // record_call only ever fires for an MCP still being called, which is the opposite of the
    // log that needs ageing out.
    tokio::spawn({
        let jobs = jobs.clone();
        let services = services.clone();
        async move {
            loop {
                call_log.sweep_call_logs().await;
                // Job run logs age out on the same cadence and for the same reason: the
                // per-append check only ever fires for a job still running. Through the
                // system's OWN log (S2): there is no process-global run-log directory left.
                jobs.sweep_run_logs();
                // The module history databases (SPEC §host.history): each open store's
                // bounded maintenance pass and age sweep, through the seat its plugin
                // registered - a stopped module holds no hook and its closed database
                // is never opened by the timer.
                services.maintenance.run_all().await;
                tokio::time::sleep(std::time::Duration::from_secs(60 * 60)).await;
            }
        }
    });

    // The shutdown trigger, shared by the graceful-shutdown hook and the loop below: the admin
    // API's watch channel (the port of Node's process.emit("SIGTERM") — there is no deliverable
    // signal on Windows) or Ctrl-C.
    let mut shutdown_rx = ctx.shutdown.subscribe();
    let mut graceful_rx = ctx.shutdown.subscribe();
    // BYE SHUTDOWN goes out while the sockets are still the server's to write
    // (SPEC §bus.link). services.shutdown() repeats the wait after the listener is gone,
    // which returns at once when this one already drained the links.
    let bus = services.bus.clone();
    let server = axum::serve(
        listener,
        app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .with_graceful_shutdown(async move {
        tokio::select! {
            changed = graceful_rx.changed() => { let _ = changed; },
            _ = tokio::signal::ctrl_c() => {},
        }
        bus.shutdown().await;
    });
    // Run until the trigger fires, then give in-flight requests 3s to drain: a connected client
    // can hold a request open, and Node force-exited after 3s rather than wait.
    use std::future::IntoFuture as _;
    let mut server = Box::pin(server.into_future());
    tokio::select! {
        _ = &mut server => {}
        changed = shutdown_rx.changed() => {
            let _ = changed;
            if tokio::time::timeout(std::time::Duration::from_secs(3), &mut server).await.is_err() {
                log::warn("graceful shutdown timed out — continuing", None);
            }
        }
        _ = tokio::signal::ctrl_c() => {
            if tokio::time::timeout(std::time::Duration::from_secs(3), &mut server).await.is_err() {
                log::warn("graceful shutdown timed out — continuing", None);
            }
        }
    }

    log::info("shutting down");
    // Plugin teardown in reverse registration order — the jobs scheduler first, then data (a
    // no-op), then the tunnels (releases every local port, leaves each rule's `enabled` flag
    // alone so the next boot brings back exactly the set that was running), then every hosted
    // MCP. Tunnels close before the registry: forwarded local ports are released while MCP
    // connections still drain. A plugin that was never started contributes nothing; the
    // registry sweep below is idempotent for anything the mcp plugin did not own (e.g. when
    // its row was disabled at boot).
    host.shutdown_all().await;
    // Then the runs no plugin owned: a manual run outlives the provider's stop only until the
    // process itself goes down, and it goes down reaped, not orphaned.
    let stranded = services.shutdown().await;
    if stranded > 0 {
        log::log(
            "info",
            "canceled runs still in flight at shutdown",
            Some(json!({ "runs": stranded })),
        );
    }
    registry.close_all().await;
    ctx.calls.flush_calls(None).await; // the last calls before a restart are the ones worth having on disk
    ctx.traffic.flush_traffic().await; // and the last traffic rows
    Ok(())
}

/// Register one MCP — the shared body of the config boot loop and the managed-store restore.
/// REGISTRATION ONLY: the tool/resource toggles are applied here (they must be in place before
/// anything reads the adapter), but the START decision — honour a panel Stop, leave a lazy MCP
/// idle at boot — belongs to the MCP plugin's start (`host::builtin::start_hosted_mcps`), so a
/// boot with the mcp plugin's row disabled leaves every registered MCP idle.
async fn register_one(
    registry: &Arc<Registry>,
    store: &Arc<ManagedStore>,
    children: &std::sync::Arc<swiss_host::services::children::ChildRegistry>,
    name: &str,
    mut def: swiss_host::config::ServerDef,
    source: Source,
    log: &std::sync::Arc<swiss_mcp::calls::CallLog>,
) {
    let result = async {
        // Apply persisted tool toggles before the adapter captures the def, so a toggle survives
        // restart.
        let disabled = store.disabled_tools(name);
        if !disabled.is_empty() {
            def.set("disabledTools", json!(disabled));
        }
        // The proc adapter's child row (SPEC §process.children): the lifecycle stop, so a
        // stop from the Process page is the route's own stop-and-persist.
        let seat = swiss_mcp::adapters::McpChildSeat::new(
            std::sync::Arc::clone(children),
            name,
            registry,
            store,
        );
        let adapter = make_adapter(&def, name, log, Some(seat))?;
        let resource = store.resource_enabled(name);
        if let Some(on) = resource {
            if let Some(toggle) = adapter.resource_toggle() {
                toggle.store(on, std::sync::atomic::Ordering::SeqCst);
            }
        }
        registry.register(name, source, def.clone(), adapter)?;
        Ok::<(), String>(())
    }
    .await;
    if let Err(err) = result {
        log::error(
            &format!("{} init failed", source_label(source)),
            Some(json!({ "name": name, "err": err })),
        );
    }
}

fn source_label(source: Source) -> &'static str {
    match source {
        Source::Config => "config mcp",
        Source::Managed => "managed mcp",
    }
}

/// The address to probe for an existing gateway before reaping the port-scoped pid ledger.
///
/// A bind-all host is not a connectable peer, so it is asked about on loopback instead. Getting
/// this wrong is not cosmetic: the probe failing means "no gateway here", and the reap that
/// follows would tree-kill a LIVE gateway's proc children.
fn probe_host(host: &str) -> String {
    if host.is_empty() || host == "0.0.0.0" || host == "::" {
        "127.0.0.1".to_string()
    } else {
        host.to_string()
    }
}

#[cfg(test)]
mod tests {
    // The boot sequence itself binds a port and never returns; what is testable here — and what
    // the Node build's index.ts pins — is the per-MCP registration decision, which is where a
    // panel Stop, a tool toggle and the lazy rule all have to survive a restart.
    use super::*;
    use serde_json::Value;
    use swiss_mcp::registry::Lifecycle;

    /// A store of this test's own. The directory has to exist before anything writes: `open_at`
    /// does not create it, and a failed persist would silently drop the very Stop these tests set
    /// up, leaving them green for the wrong reason.
    fn scratch_store() -> Arc<ManagedStore> {
        // Pin the key before the first persist seals anything: these stores write for real, and
        // whichever other test happens to install the deterministic key mid-run would strand a
        // file sealed under the OS source — an explicit SWISS_MASTER_KEY never mixes with it.
        swiss_core::secure::key::use_test_master_key();
        let dir =
            std::env::temp_dir().join(format!("swiss-server-{}", swiss_core::util::random_hex(8)));
        std::fs::create_dir_all(&dir).expect("create the scratch directory");
        Arc::new(ManagedStore::open_at(dir.join("managed.json")))
    }

    fn def_of(value: Value) -> swiss_host::config::ServerDef {
        swiss_host::config::ServerDef(value.as_object().cloned().expect("an object"))
    }

    /// An echo MCP: no child process, no port, no driver — so what is measured is the decision,
    /// not an adapter's startup.
    fn echo() -> swiss_host::config::ServerDef {
        def_of(json!({ "type": "echo" }))
    }

    /// Lazy without being a proc: `is_lazy` defaults to true for `proc` and follows an explicit
    /// `lazy` otherwise, so this exercises the boot rule with nothing to spawn.
    fn lazy_echo() -> swiss_host::config::ServerDef {
        def_of(json!({ "type": "echo", "lazy": true }))
    }

    fn lifecycle(registry: &Arc<Registry>, name: &str) -> Lifecycle {
        registry
            .get(name)
            .expect("the entry was registered")
            .data
            .read()
            .expect("readable")
            .lifecycle
    }

    fn def_in_registry(registry: &Arc<Registry>, name: &str) -> swiss_host::config::ServerDef {
        registry
            .get(name)
            .expect("the entry was registered")
            .data
            .read()
            .expect("readable")
            .def
            .clone()
    }

    /// A registry wired to the test binary's shared call log, the way boot wires one to
    /// the app's own.
    fn test_registry() -> Arc<Registry> {
        Registry::new(3_600_000, swiss_mcp::calls::test_log())
    }

    /// The boot-start half of the old register_one, which now lives in the MCP plugin:
    /// registration stops at `register_one`, then the plugin's start decides who actually
    /// comes up. Every lifecycle test below drives the same pair the boot sequence runs.
    async fn boot_mcps(registry: &Arc<Registry>, store: &Arc<ManagedStore>) {
        crate::builtin::start_hosted_mcps(registry, store).await;
    }

    /// The children registry tests register their MCP rows into: the real shape, never
    /// asserted on here — its rows are the Process page's contract, not this suite's.
    fn test_children() -> std::sync::Arc<swiss_host::services::children::ChildRegistry> {
        swiss_host::services::children::ChildRegistry::new()
    }

    #[tokio::test]
    async fn a_plain_config_mcp_boots_started() {
        let registry = test_registry();
        let store = scratch_store();
        register_one(
            &registry,
            &store,
            &test_children(),
            "echo",
            echo(),
            Source::Config,
            &swiss_mcp::calls::test_log(),
        )
        .await;
        boot_mcps(&registry, &store).await;
        assert_eq!(lifecycle(&registry, "echo"), Lifecycle::Started);
    }

    #[tokio::test]
    async fn a_lazy_mcp_is_registered_but_left_idle() {
        // The memory the gateway exists to save: an idle npx/uvx child is 50-150 MB of nothing,
        // so a lazy MCP waits for the first request instead of starting at boot.
        let registry = test_registry();
        let store = scratch_store();
        register_one(
            &registry,
            &store,
            &test_children(),
            "lazy",
            lazy_echo(),
            Source::Config,
            &swiss_mcp::calls::test_log(),
        )
        .await;
        boot_mcps(&registry, &store).await;
        assert!(registry.has("lazy"), "registered, so the route exists");
        assert_ne!(
            lifecycle(&registry, "lazy"),
            Lifecycle::Started,
            "a lazy MCP must not start at boot"
        );
    }

    #[tokio::test]
    async fn a_config_mcp_the_panel_stopped_stays_stopped_across_a_boot() {
        // gateway.config.json is the user's committed file and the panel does not rewrite it, so
        // a config MCP's run state lives in managed.json. Starting unconditionally made Stop last
        // only until the next boot.
        let registry = test_registry();
        let store = scratch_store();
        store.set_enabled("echo", false).expect("record the Stop");

        register_one(
            &registry,
            &store,
            &test_children(),
            "echo",
            echo(),
            Source::Config,
            &swiss_mcp::calls::test_log(),
        )
        .await;
        boot_mcps(&registry, &store).await;
        assert!(registry.has("echo"), "still registered, just not started");
        assert_ne!(lifecycle(&registry, "echo"), Lifecycle::Started);
    }

    #[tokio::test]
    async fn a_managed_mcp_the_panel_stopped_stays_stopped_too() {
        // The same rule for a panel-added MCP, whose flag lives on its own managed entry rather
        // than in the side-map. Node gates its managed restore on `m.enabled && !isLazy(m.def)`;
        // qualifying the Rust gate with `source == Source::Config` let a Stop here last only
        // until the next boot.
        let registry = test_registry();
        let store = scratch_store();
        store
            .add(swiss_host::managed::ManagedEntry {
                name: "added".into(),
                def: echo(),
                enabled: false,
                override_: false,
            })
            .expect("add a stopped managed entry");

        register_one(
            &registry,
            &store,
            &test_children(),
            "added",
            echo(),
            Source::Managed,
            &swiss_mcp::calls::test_log(),
        )
        .await;
        boot_mcps(&registry, &store).await;
        assert!(registry.has("added"));
        assert_ne!(
            lifecycle(&registry, "added"),
            Lifecycle::Started,
            "a managed MCP the user stopped must not come back started"
        );
    }

    #[tokio::test]
    async fn an_enabled_managed_mcp_does_boot_started() {
        // The other half of the gate: it must not have turned into "never start a managed MCP".
        let registry = test_registry();
        let store = scratch_store();
        store
            .add(swiss_host::managed::ManagedEntry {
                name: "added".into(),
                def: echo(),
                enabled: true,
                override_: false,
            })
            .expect("add an enabled managed entry");

        register_one(
            &registry,
            &store,
            &test_children(),
            "added",
            echo(),
            Source::Managed,
            &swiss_mcp::calls::test_log(),
        )
        .await;
        boot_mcps(&registry, &store).await;
        assert_eq!(lifecycle(&registry, "added"), Lifecycle::Started);
    }

    #[tokio::test]
    async fn tool_toggles_reach_the_def_before_the_adapter_captures_it() {
        // The adapter reads disabledTools when it is built, so the toggle has to be written into
        // the def first or it silently does not survive a restart.
        let registry = test_registry();
        let store = scratch_store();
        store
            .set_disabled_tools("echo", &["echo".to_string()])
            .expect("record the toggle");

        register_one(
            &registry,
            &store,
            &test_children(),
            "echo",
            echo(),
            Source::Config,
            &swiss_mcp::calls::test_log(),
        )
        .await;
        let def = def_in_registry(&registry, "echo");
        assert_eq!(
            def.get("disabledTools"),
            Some(&json!(["echo"])),
            "the persisted toggle rode into the def"
        );
    }

    #[tokio::test]
    async fn an_mcp_that_cannot_be_built_is_logged_and_the_boot_carries_on() {
        // One bad entry in a config file must not take down every other MCP with it — the boot
        // loop calls this once per MCP and never sees an error back.
        let registry = test_registry();
        let store = scratch_store();
        register_one(
            &registry,
            &store,
            &test_children(),
            "broken",
            def_of(json!({ "type": "no-such-adapter-kind" })),
            Source::Config,
            &swiss_mcp::calls::test_log(),
        )
        .await;
        assert!(!registry.has("broken"), "nothing half-registered was left");

        // And the next MCP still boots normally.
        register_one(
            &registry,
            &store,
            &test_children(),
            "echo",
            echo(),
            Source::Config,
            &swiss_mcp::calls::test_log(),
        )
        .await;
        boot_mcps(&registry, &store).await;
        assert_eq!(lifecycle(&registry, "echo"), Lifecycle::Started);
    }

    #[test]
    fn the_source_label_names_the_file_the_mcp_came_from() {
        // It is the log prefix an operator greps for, and it feeds the failure message too.
        assert_eq!(source_label(Source::Config), "config mcp");
        assert_eq!(source_label(Source::Managed), "managed mcp");
    }

    #[test]
    fn a_bind_all_host_is_probed_on_loopback() {
        // A failed probe means "no gateway here", and the reap that follows tree-kills proc
        // children. Probing 0.0.0.0 — which is not a connectable peer — would fail every time and
        // let a booting instance reap a LIVE gateway's children.
        assert_eq!(probe_host("0.0.0.0"), "127.0.0.1");
        assert_eq!(probe_host("::"), "127.0.0.1");
        assert_eq!(probe_host(""), "127.0.0.1");
        // A real host is asked about as itself.
        assert_eq!(probe_host("127.0.0.1"), "127.0.0.1");
        assert_eq!(probe_host("192.168.1.10"), "192.168.1.10");
        assert_eq!(probe_host("::1"), "::1");
    }
}
