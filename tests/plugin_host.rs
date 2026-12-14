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

//! Integration tests for the plugin host workstream (SPEC §host.plugins): default-on rows, a
//! disabled plugin never creating its instance, real resource release on stop, single-flight
//! starts, repeated enable/disable, failure isolation, the route guard over every mounted
//! route, config errors, and API compatibility for the trees the host now gates.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Body;
use axum::http::{header, HeaderValue, Request, StatusCode};
use serde_json::{json, Value};
use tower::util::ServiceExt;

use swiss::app::build_app;
use swiss::builtin;
use swiss_host::config::ServerDef;
use swiss_host::config_store::ConfigStore;
use swiss_host::host::descriptor::{PluginDescriptor, PluginState};
use swiss_host::host::factory::{PluginFactory, PluginInstance};
use swiss_host::host::scope::PluginScope;
use swiss_host::host::PluginHost;
use swiss_host::managed::ManagedStore;
use swiss_host::token::single_token_manager;
use swiss_jobs::jobs::JobSystem;
use swiss_mcp::adapters::make_adapter;
use swiss_mcp::registry::{Registry, Source};
use swiss_tunnels::tunnel::manager::TunnelManager;

const TOKEN: &str = "test-token-0123456789abcdef";

// --- a counting fake plugin: the generic factory contract under test -----------------------------

/// What a fake instance does to the world, shared with the test.
#[derive(Default)]
struct Counters {
    creates: AtomicUsize,
    stops: AtomicUsize,
    live: AtomicUsize,
    /// Set by the instance's scoped task when it observes the host's cancel signal.
    task_cleaned: AtomicBool,
}

struct FakeFactory {
    descriptor: PluginDescriptor,
    counters: Arc<Counters>,
    fail_start: AtomicBool,
    start_delay_ms: u64,
}

impl FakeFactory {
    #[allow(dead_code)]
    fn new(id: &str, counters: Arc<Counters>) -> Arc<Self> {
        Arc::new(Self {
            descriptor: PluginDescriptor {
                id: id.into(),
                kind: "fake".into(),
                label: id.into(),
                version: "0.1".into(),
                config_schema_version: 1,
                config_schema: json!({ "type": "object", "properties": {} }),
                pages: vec![],
                routes: vec![format!("/api/{id}")],
                restart_on_config_change: true,
                requires: Vec::new(),
                tools: Vec::new(),
            },
            counters,
            fail_start: AtomicBool::new(false),
            start_delay_ms: 0,
        })
    }
}

struct FakeInstance {
    counters: Arc<Counters>,
    start_delay_ms: u64,
    /// Read from the factory at build time: a later flip only affects the NEXT instance.
    fail_start: bool,
}

impl Drop for FakeInstance {
    fn drop(&mut self) {
        self.counters.live.fetch_sub(1, Ordering::SeqCst);
    }
}

#[async_trait::async_trait]
impl PluginFactory for FakeFactory {
    fn descriptor(&self) -> PluginDescriptor {
        self.descriptor.clone()
    }

    async fn create(&self, _config: &Value) -> Result<Arc<dyn PluginInstance>, String> {
        self.counters.creates.fetch_add(1, Ordering::SeqCst);
        self.counters.live.fetch_add(1, Ordering::SeqCst);
        Ok(Arc::new(FakeInstance {
            counters: self.counters.clone(),
            start_delay_ms: self.start_delay_ms,
            fail_start: self.fail_start.load(Ordering::SeqCst),
        }))
    }
}

#[async_trait::async_trait]
impl PluginInstance for FakeInstance {
    async fn start(self: Arc<Self>, scope: &mut PluginScope) -> Result<(), String> {
        if self.start_delay_ms > 0 {
            tokio::time::sleep(Duration::from_millis(self.start_delay_ms)).await;
        }
        if self.fail_start {
            return Err("boom: the fake plugin was told to fail its start".into());
        }
        let counters = self.counters.clone();
        let rx = scope.cancel_signal();
        if *rx.borrow() {
            return Err("stale scope: this instance was handed an already-cancelled scope".into());
        }
        scope.spawn(async move {
            let mut rx = rx;
            loop {
                tokio::select! {
                    changed = rx.changed() => {
                        if changed.is_err() || *rx.borrow() {
                            counters.task_cleaned.store(true, Ordering::SeqCst);
                            return;
                        }
                    }
                }
            }
        });
        Ok(())
    }

    async fn stop(&self) {
        self.counters.stops.fetch_add(1, Ordering::SeqCst);
    }
}

fn fake_descriptor(id: &str) -> PluginDescriptor {
    PluginDescriptor {
        id: id.into(),
        kind: "fake".into(),
        label: id.into(),
        version: "0.1".into(),
        config_schema_version: 1,
        config_schema: json!({ "type": "object", "properties": {} }),
        pages: vec![],
        routes: vec![format!("/api/{id}")],
        restart_on_config_change: true,
        requires: Vec::new(),
        tools: Vec::new(),
    }
}

// --- host-level lifecycle tests ------------------------------------------------------------------

fn new_host(raw: Value) -> (Arc<PluginHost>, Arc<Counters>) {
    let counters = Arc::new(Counters::default());
    let mut host = PluginHost::new(ConfigStore::memory(raw));
    host.register(Arc::new(FakeFactory {
        descriptor: fake_descriptor("alpha"),
        counters: counters.clone(),
        fail_start: AtomicBool::new(false),
        start_delay_ms: 0,
    }))
    .expect("registers");
    (Arc::new(host), counters)
}

fn host_with(raw: Value, factory: Arc<FakeFactory>) -> Arc<PluginHost> {
    let mut host = PluginHost::new(ConfigStore::memory(raw));
    host.register(factory).expect("registers");
    Arc::new(host)
}

#[tokio::test]
async fn rows_are_default_on_and_a_disabled_row_never_creates_its_instance() {
    // Default-on: an empty config leaves every registered plugin ON (the global rule).
    let (host, counters) = new_host(json!({}));
    host.start_enabled().await;
    let entry = host.plugin("alpha").expect("registered");
    assert_eq!(entry.state(), PluginState::Active);
    assert_eq!(counters.creates.load(Ordering::SeqCst), 1);
    let row = host.row(&entry);
    assert_eq!(row["enabled"], json!(true));
    assert_eq!(row["state"], json!("active"));

    // A literal disabled:true row: the factory is never even asked for an instance.
    let counters2 = Arc::new(Counters::default());
    let factory = Arc::new(FakeFactory {
        descriptor: fake_descriptor("alpha"),
        counters: counters2.clone(),
        fail_start: AtomicBool::new(false),
        start_delay_ms: 0,
    });
    let host2 = host_with(json!({ "alpha": { "disabled": true } }), factory);
    host2.start_enabled().await;
    let entry2 = host2.plugin("alpha").unwrap();
    assert_eq!(entry2.state(), PluginState::Disabled);
    assert_eq!(
        counters2.creates.load(Ordering::SeqCst),
        0,
        "a disabled plugin must not construct its instance"
    );
    assert_eq!(host2.row(&entry2)["enabled"], json!(false));
}

#[tokio::test]
async fn disable_really_releases_the_instance_and_its_scoped_tasks() {
    let (host, counters) = new_host(json!({}));
    host.start_enabled().await;
    assert_eq!(counters.live.load(Ordering::SeqCst), 1);

    let revision = host.revision();
    host.store()
        .set_plugin_disabled("alpha", revision, true)
        .expect("persist the disable");
    host.reconcile("alpha").await.expect("stops");

    // The instance's own release ran, the instance is DROPPED (not parked behind a flag),
    // and the task it spawned through its scope observed the cancel signal and exited.
    assert_eq!(counters.stops.load(Ordering::SeqCst), 1);
    assert_eq!(
        counters.live.load(Ordering::SeqCst),
        0,
        "the dropped instance must not be retained by the host"
    );
    assert!(
        counters.task_cleaned.load(Ordering::SeqCst),
        "the scoped task must be cancelled by the stop"
    );
    let entry = host.plugin("alpha").unwrap();
    assert_eq!(entry.state(), PluginState::Disabled);
}

#[tokio::test]
async fn concurrent_starts_are_single_flighted() {
    let counters = Arc::new(Counters::default());
    let factory = Arc::new(FakeFactory {
        descriptor: fake_descriptor("alpha"),
        counters: counters.clone(),
        fail_start: AtomicBool::new(false),
        // Two reconciles race; create() runs under the op queue, so the delay widens the
        // window the second caller would have to double-build in if the host were racy.
        start_delay_ms: 50,
    });
    let host = host_with(json!({}), factory);

    let (a, b) = tokio::join!(host.reconcile("alpha"), host.reconcile("alpha"));
    a.expect("first start");
    b.expect("second start");
    assert_eq!(
        counters.creates.load(Ordering::SeqCst),
        1,
        "a second concurrent start must join the first, never build a twin"
    );
    assert_eq!(host.plugin("alpha").unwrap().state(), PluginState::Active);
}

#[tokio::test]
async fn enable_disable_round_trips_are_repeatable() {
    let (host, counters) = new_host(json!({}));
    host.start_enabled().await;
    for round in 0..3u64 {
        let snapshot = host.store().snapshot();
        host.store()
            .set_plugin_disabled("alpha", snapshot.revision, true)
            .expect("disable persists");
        host.reconcile("alpha").await.expect("stops");
        assert_eq!(counters.live.load(Ordering::SeqCst), 0, "round {round}");

        let snapshot = host.store().snapshot();
        host.store()
            .set_plugin_disabled("alpha", snapshot.revision, false)
            .expect("enable persists");
        host.reconcile("alpha").await.expect("restarts");
        assert_eq!(
            counters.creates.load(Ordering::SeqCst),
            round as usize + 2,
            "each enable builds a FRESH instance"
        );
        assert_eq!(host.plugin("alpha").unwrap().state(), PluginState::Active);
    }
}

#[tokio::test]
async fn one_plugin_failing_is_a_row_never_a_failed_boot() {
    let counters_bad = Arc::new(Counters::default());
    let counters_good = Arc::new(Counters::default());
    let mut host = PluginHost::new(ConfigStore::memory(json!({})));
    host.register(Arc::new(FakeFactory {
        descriptor: fake_descriptor("broken"),
        counters: counters_bad.clone(),
        fail_start: AtomicBool::new(true),
        start_delay_ms: 0,
    }))
    .expect("registers");
    host.register(Arc::new(FakeFactory {
        descriptor: fake_descriptor("works"),
        counters: counters_good.clone(),
        fail_start: AtomicBool::new(false),
        start_delay_ms: 0,
    }))
    .expect("registers");
    let host = Arc::new(host);

    host.start_enabled().await;

    // The failure is explicit: state failed, lastError present in the inventory row.
    let broken = host.plugin("broken").unwrap();
    assert_eq!(broken.state(), PluginState::Failed);
    let row = host.row(&broken);
    assert_eq!(row["state"], json!("failed"));
    assert_eq!(row["enabled"], json!(true), "desired state still stands");
    assert!(
        row["lastError"]
            .as_str()
            .unwrap_or_default()
            .contains("boom"),
        "the failure names itself: {row}"
    );

    // ...and the healthy plugin next to it came up anyway.
    assert_eq!(host.plugin("works").unwrap().state(), PluginState::Active);
    assert_eq!(counters_good.creates.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_failed_plugin_can_be_retried_by_enabling_again() {
    let counters = Arc::new(Counters::default());
    let factory = Arc::new(FakeFactory {
        descriptor: fake_descriptor("alpha"),
        counters: counters.clone(),
        fail_start: AtomicBool::new(true),
        start_delay_ms: 0,
    });
    let host = host_with(json!({}), factory.clone());
    host.start_enabled().await;
    assert_eq!(host.plugin("alpha").unwrap().state(), PluginState::Failed);

    // The condition clears (config fixed, dependency back); one enable retries the start.
    factory.fail_start.store(false, Ordering::SeqCst);
    host.reconcile("alpha").await.expect("retry");
    assert_eq!(host.plugin("alpha").unwrap().state(), PluginState::Active);
    assert_eq!(counters.creates.load(Ordering::SeqCst), 2, "a fresh build");
    let row = host.row(&host.plugin("alpha").unwrap());
    assert!(
        row.get("lastError").is_none(),
        "a recovered plugin carries no stale error: {row}"
    );
}

#[tokio::test]
async fn config_driven_restart_only_for_plugins_that_declare_it() {
    let counters = Arc::new(Counters::default());
    let factory = Arc::new(FakeFactory {
        descriptor: fake_descriptor("alpha"),
        counters: counters.clone(),
        fail_start: AtomicBool::new(false),
        start_delay_ms: 0,
    });
    let host = host_with(json!({}), factory);
    host.start_enabled().await;
    let before = host.plugin("alpha").unwrap().config_revision();

    let snapshot = host
        .store()
        .update_plugin("alpha", host.revision(), json!({ "tuned": true }))
        .expect("config update");
    host.reconcile("alpha").await.expect("reconciles");

    // restart_on_config_change: the instance is recycled on the new config.
    assert_eq!(counters.stops.load(Ordering::SeqCst), 1);
    assert_eq!(counters.creates.load(Ordering::SeqCst), 2);
    assert_eq!(
        host.plugin("alpha").unwrap().config_revision(),
        snapshot.revision
    );
    assert_ne!(snapshot.revision, before, "the row moved the revision");

    // ...and a plugin that does NOT declare it keeps the instance it has. The revision still
    // advances to the current one — the host records what the row says, it just does not
    // bounce a plugin that never asked to be bounced (SPEC §host.lifecycle: apply vs restart is an
    // explicit per-plugin decision, never a universal hot reload).
    let counters = Arc::new(Counters::default());
    let mut descriptor = fake_descriptor("beta");
    descriptor.restart_on_config_change = false;
    let host = host_with(
        json!({}),
        Arc::new(FakeFactory {
            descriptor,
            counters: counters.clone(),
            fail_start: AtomicBool::new(false),
            start_delay_ms: 0,
        }),
    );
    host.start_enabled().await;
    let snapshot = host
        .store()
        .update_plugin("beta", host.revision(), json!({ "tuned": true }))
        .expect("config update");
    host.reconcile("beta").await.expect("reconciles");
    assert_eq!(counters.stops.load(Ordering::SeqCst), 0, "no bounce");
    assert_eq!(
        counters.creates.load(Ordering::SeqCst),
        1,
        "the same instance"
    );
    assert_eq!(
        host.plugin("beta").unwrap().config_revision(),
        snapshot.revision
    );
}

// --- the full composition: the real app with the host booted --------------------------------------

/// Pin this test binary to one deterministic master key, so the sealed state files never
/// reach DPAPI or the machine id. The key module reads the variable fresh on every seal, so
/// installing it once here covers every later store in the process.
fn test_master_key() {
    static ONCE: std::sync::OnceLock<()> = std::sync::OnceLock::new();
    ONCE.get_or_init(|| {
        // Safety: one write, under a OnceLock, of a variable nothing in this binary caches.
        unsafe { std::env::set_var(swiss_core::secure::key::MASTER_KEY_ENV_SWISS, "ab".repeat(32)) }
    });
}

fn scratch_dir(tag: &str) -> std::path::PathBuf {
    // The sealed state files (managed.json, jobs.json, tunnels.json) need a test master key,
    // and every write must stay inside this test's own directory.
    test_master_key();
    // The process plugin's history database and tracked-record file live in the DATA home,
    // which the whole binary shares - point it at the one scratch home like the other
    // host-level test files, so nothing here reads or writes the real ~/.swiss.
    let _ = swiss_core::paths::test_home();
    let dir = std::env::temp_dir().join(format!(
        "swiss-plugins-{tag}-{}",
        swiss_core::util::random_hex(8)
    ));
    std::fs::create_dir_all(&dir).expect("scratch directory");
    dir
}

fn echo_def() -> ServerDef {
    ServerDef(json!({ "type": "echo" }).as_object().cloned().unwrap())
}

/// The boot sequence in miniature — the exact composition server.rs runs, minus the port:
/// one echo MCP registered (NOT started: that is the mcp plugin's job now), tunnels and jobs
/// opened unconditionally and wrapped by the built-in plugins, the host booted, the boundary
/// layered over every merged tree.
async fn full_app(tag: &str, raw: Value) -> (axum::Router, Arc<PluginHost>, Arc<Registry>) {
    let dir = scratch_dir(tag);
    let config_store = ConfigStore::memory(raw.clone());
    full_app_with_store(dir, config_store, false).await
}

/// The same boot WITH the remote plugin composed - plan D7 / L6 needs both modules'
/// storages live in one app to prove disable isolation.
async fn full_app_with_remote(
    tag: &str,
    raw: Value,
) -> (axum::Router, Arc<PluginHost>, Arc<Registry>) {
    let dir = scratch_dir(tag);
    let config_store = ConfigStore::memory(raw.clone());
    full_app_with_store(dir, config_store, true).await
}

/// The same boot over a FILE-BACKED config store: what the migration tests need, since a
/// memory store cannot fail a persist. `config_relative` is the store file's path
/// relative to the scratch dir (e.g. "gateway.config.json", or "gone/gateway.config.json"
/// to make every config write fail while jobs.json itself stays real). `v1_jobs`, when
/// given, is sealed into the tree's jobs.json BEFORE the host boots - the state an old
/// binary would have left behind.
async fn full_app_file_backed(
    tag: &str,
    raw: Value,
    config_relative: &str,
    v1_jobs: Option<Value>,
) -> (
    axum::Router,
    Arc<PluginHost>,
    Arc<Registry>,
    std::path::PathBuf,
) {
    use swiss_core::secure::statefile::write_secure_json;
    let dir = scratch_dir(tag); // scratch_dir sets the test master key
    if let Some(v1) = v1_jobs {
        write_secure_json(&dir.join("jobs.json"), &v1).expect("the v1 file writes");
    }
    let config_store = ConfigStore::from_loaded(dir.join(config_relative), raw.clone());
    let (app, host, registry) = full_app_with_store(dir.clone(), config_store, false).await;
    (app, host, registry, dir)
}

async fn full_app_with_store(
    dir: std::path::PathBuf,
    config_store: Arc<ConfigStore>,
    remote: bool,
) -> (axum::Router, Arc<PluginHost>, Arc<Registry>) {
    let calls = Arc::new(swiss_mcp::calls::CallLog::at(dir.join("calls")));
    let registry = Registry::new(3_600_000, calls.clone());
    let managed = Arc::new(ManagedStore::open_at(dir.join("managed.json")));
    let adapter = make_adapter(&echo_def(), "echo", &calls, None).expect("echo adapter");
    registry
        .register("echo", Source::Config, echo_def(), adapter)
        .expect("register echo");

    let services = swiss_host::services::RuntimeServices::new(swiss_host::services::BootInfo::default());
    let jobs = JobSystem::open(
        dir.join("jobs.json"),
        services.clone(),
        config_store.clone(),
    );
    let tunnel_store = Arc::new(Mutex::new(swiss_tunnels::tunnel::TunnelStore::new(
        dir.join("tunnels.json"),
        19998,
    )));
    let tunnel_manager = TunnelManager::new(tunnel_store.clone(), None);
    let tunnels = Arc::new(swiss_tunnels::tunnel::api::Tunnels {
        store: tunnel_store,
        manager: tunnel_manager.clone(),
        mcp_display: Some(swiss::mcp_link::registry_display(registry.clone())),
    });

    let traffic = Arc::new(swiss_mcp::traffic::TrafficLog::memory());
    let ctx = swiss::app::AppContext::new(
        registry.clone(),
        Arc::new(single_token_manager(TOKEN)),
        managed.clone(),
        calls.clone(),
        traffic.clone(),
        "SWISS_TOKEN",
        19998,
    );
    // The /api/db routes and the inventory's requiresMet read the SAME catalog instance
    // the mcp plugin registers into (SPEC §host.seats) — set both before the router is built.
    let _ = ctx.catalog.set(services.catalog.clone());
    // The process routes' state slot (SPEC §process.apps): the same one-seat
    // pattern as the server boot - the slot exists before the host, the plugin
    // installs into it, the mounted router reads it.
    let process_state = swiss_process::api::ProcessState::new();
    let mut host = PluginHost::new(config_store);
    host.set_tools(services.tools.clone());
    let deps = builtin::BuiltinDeps {
        registry: registry.clone(),
        managed: managed.clone(),
        jobs: jobs.clone(),
        tunnels: tunnels.clone(),
        tunnel_manager: tunnel_manager.clone(),
        services: services.clone(),
        call_log: calls,
        traffic,
        logs_dir: dir.join("logs"),
        process_state: process_state.clone(),
        data_history: swiss_data::history::DataHistory::new(dir.join("logs")),
    };
    builtin::register_all(&mut host, &deps).expect("the built-ins register without conflicts");
    if remote {
        // The remote plugin is composed beside the built-ins exactly as the server does
        // (the swiss-plugins crate's remote.rs): one module db under the same logs root.
        host.register(Arc::new(swiss_plugins::remote::RemotePlugin::new(
            services.clone(),
            swiss_remote::api::RemoteState::new(),
            registry.clone(),
            deps.call_log.clone(),
            dir.join("logs"),
        )))
        .expect("register remote");
    }
    host.set_capability_probe({
        let catalog = services.catalog.clone();
        Arc::new(move |cap: &str| cap == "connection-catalog" && catalog.has_provider())
    });
    let host = Arc::new(host);
    // One data home serves the whole binary, so the process plugin's history database is
    // shared by every concurrent boot. On a fresh home (a CI runner's always is) the first
    // boots raced the file's creation and WAL switch, and a loser failed its plugin start
    // with "database is locked" - its actions then answered 400 for that whole test. The
    // boots serialize on the same DATA_DIR_LOCK the other home-sharing files use; once the
    // home exists an open is a read, and a contended history append drops with a warning.
    let _boot = swiss_core::paths::DATA_DIR_LOCK.lock().await;
    host.start_enabled().await;
    assert!(ctx.plugin_host.set(host.clone()).is_ok(), "host set once");

    let extra = swiss_tunnels::tunnel::api::mount(tunnels)
        .merge(swiss_jobs::jobs::api::mount(jobs))
        .merge(swiss_host::services::api::mount(services))
        .merge(swiss_process::api::mount(process_state));
    let app = build_app(ctx, Some(extra));
    (app, host, registry)
}

async fn send(app: &axum::Router, req: Request<Body>) -> (StatusCode, Option<Value>, String) {
    let response = app.clone().oneshot(req).await.expect("router answers");
    let status = response.status();
    let text = String::from_utf8_lossy(
        &axum::body::to_bytes(response.into_body(), 8 * 1024 * 1024)
            .await
            .expect("body"),
    )
    .into_owned();
    let json = serde_json::from_str::<Value>(&text).ok();
    (status, json, text)
}

/// A local request: loopback Host, bearer when the route is token-gated.
fn local(method: &str, uri: &str) -> Request<Body> {
    Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, "127.0.0.1:19999")
        .header(
            header::AUTHORIZATION,
            HeaderValue::from_str(&format!("Bearer {TOKEN}")).unwrap(),
        )
        .body(Body::empty())
        .expect("a request")
}

fn json_body(method: &str, uri: &str, body: Value) -> Request<Body> {
    Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, "127.0.0.1:19999")
        .header(
            header::AUTHORIZATION,
            HeaderValue::from_str(&format!("Bearer {TOKEN}")).unwrap(),
        )
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(serde_json::to_vec(&body).unwrap()))
        .expect("a request")
}

#[tokio::test]
async fn inventory_shape_is_exact_and_the_mcp_plugin_started_the_mcps() {
    let (app, host, registry) = full_app("shape", json!({})).await;

    // The plugin did the boot-start the old register_one did: the echo MCP is up.
    let lifecycle = registry.get("echo").unwrap().data.read().unwrap().lifecycle;
    assert_eq!(
        swiss_mcp::registry::Lifecycle::Started,
        lifecycle,
        "the mcp plugin boots eligible MCPs"
    );

    let (status, body, _) = send(&app, local("GET", "/api/plugins")).await;
    assert_eq!(status, StatusCode::OK);
    let body = body.expect("JSON");
    let mut keys: Vec<&str> = body
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(keys, vec!["pages", "plugins", "revision"]);

    let ids: Vec<&str> = body["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["id"].as_str().unwrap())
        .collect();
    // The process plugin is in the inventory WITH a page now (SPEC §process.apps): the
    // #process apps view at order 55, before Terminal's 70 - its routes are proven by
    // the off-503 test below, the row here carries the version that grew them.
    assert_eq!(ids, vec!["mcp", "tunnels", "data", "jobs", "process"]);
    for plugin in body["plugins"].as_array().unwrap() {
        assert_eq!(plugin["enabled"], json!(true), "{plugin}");
        assert_eq!(plugin["state"], json!("active"), "{plugin}");
        assert_eq!(plugin["configRevision"], body["revision"], "{plugin}");
        assert!(
            plugin.get("lastError").is_none(),
            "absent when clean: {plugin}"
        );
    }

    // Pages in registration order; the fixed view table of this build. The layout column
    // pins the adaptive-shell contract (SPEC §panel.nav, as revised): resource = master-detail
    // with the panel sidebar, page = ordinary content body, workspace = full-bleed body
    // (the shell still draws its chrome around it). Tunnels contributes two sibling L2
    // pages; #tunnels keeps its saved-link meaning (SSH Connections).
    let pages: Vec<(String, String, String, bool, i64, String)> = body["pages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| {
            (
                p["id"].as_str().unwrap().to_string(),
                p["pluginId"].as_str().unwrap().to_string(),
                p["path"].as_str().unwrap().to_string(),
                p["sidebar"].as_bool().unwrap(),
                p["order"].as_i64().unwrap(),
                p["layout"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    assert_eq!(
        pages,
        vec![
            (
                "mcps".into(),
                "mcp".into(),
                "#mcps".into(),
                true,
                10,
                "resource".into()
            ),
            (
                "traffic".into(),
                "mcp".into(),
                "#mcps-traffic".into(),
                false,
                20,
                "page".into()
            ),
            (
                "tokens".into(),
                "mcp".into(),
                "#mcps-tokens".into(),
                false,
                30,
                "page".into()
            ),
            (
                "tunnels".into(),
                "tunnels".into(),
                "#tunnels".into(),
                false,
                30,
                "page".into()
            ),
            (
                "tunnel-forwards".into(),
                "tunnels".into(),
                "#tunnel-forwards".into(),
                false,
                35,
                "page".into()
            ),
            (
                "data".into(),
                "data".into(),
                "#data".into(),
                false,
                40,
                "workspace".into()
            ),
            (
                "jobs".into(),
                "jobs".into(),
                "#jobs".into(),
                false,
                50,
                "page".into()
            ),
            (
                "process".into(),
                "process".into(),
                "#process".into(),
                false,
                55,
                "page".into()
            ),
        ],
    );
    let entries: Vec<String> = body["pages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["entry"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(
        entries,
        vec![
            "/admin/js/views/mcps.js",
            "/admin/js/views/traffic.js",
            "/admin/js/views/tokens.js",
            "/admin/js/views/tunnels.js",
            "/admin/js/views/tunnel-forwards.js",
            "/admin/js/views/data.js",
            "/admin/js/views/jobs.js",
            "/admin/js/views/process.js",
        ]
    );

    // The host knows its own revision straight from the store.
    assert_eq!(body["revision"], json!(host.revision()));
}

#[tokio::test]
async fn boot_disabled_plugins_guard_every_route_they_own() {
    let (app, _host, registry) = full_app(
        "guarded",
        json!({
            "mcp": { "disabled": true },
            "tunnels": { "disabled": true },
            "data": { "disabled": true },
            "jobs": { "disabled": true },
        }),
    )
    .await;

    // Nothing started: the registry is populated (routes stable) but idle.
    let lifecycle = registry.get("echo").unwrap().data.read().unwrap().lifecycle;
    assert_ne!(
        swiss_mcp::registry::Lifecycle::Started,
        lifecycle,
        "a disabled mcp plugin must not boot MCPs"
    );

    // EVERY mounted route of every disabled plugin answers the same structured 503, naming
    // the plugin and its config row — deep paths and every method included.
    for (method, uri, plugin) in [
        ("GET", "/api/mcps", "mcp"),
        ("GET", "/api/mcps/echo/details", "mcp"),
        ("POST", "/api/mcps/echo/start", "mcp"),
        ("GET", "/api/traffic", "mcp"),
        ("GET", "/api/tunnels", "tunnels"),
        ("GET", "/api/tunnels/some-conn/rules", "tunnels"),
        ("POST", "/api/tunnels/connections", "tunnels"),
        ("GET", "/api/db", "data"),
        ("GET", "/api/db/conn/table/rows?table=t", "data"),
        ("GET", "/api/jobs", "jobs"),
        ("PUT", "/api/jobs/nightly", "jobs"),
        ("POST", "/api/jobs/nightly/run", "jobs"),
        ("GET", "/api/jobs/nightly/runs", "jobs"),
    ] {
        let (status, body, _) = send(&app, local(method, uri)).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{method} {uri}");
        let msg = body.expect("JSON")["error"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        assert!(msg.contains(plugin), "{method} {uri} names {plugin}: {msg}");
        assert!(msg.contains("disabled"), "{method} {uri}: {msg}");
    }

    // The client catch-all is guarded by its handler (no static prefix to match): a bearer
    // client POSTing an MCP path gets the plugin 503, and no lazy proc spawns behind it.
    let (status, body, _) = send(
        &app,
        json_body(
            "POST",
            "/mcp/echo",
            json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert!(body.unwrap()["error"]
        .as_str()
        .unwrap()
        .contains("mcp plugin is disabled"),);

    // Host-owned routes are untouched, and the new management surface is reachable.
    for uri in ["/health", "/api/plugins"] {
        let (status, _, _) = send(&app, local("GET", uri)).await;
        assert_eq!(status, StatusCode::OK, "{uri}");
    }

    // ...and the loopback boundary still answers BEFORE any plugin state: the /api/plugins
    // routes are behind the same guard as everything else.
    let req = Request::get("/api/plugins")
        .header(header::HOST, "evil.test:19999")
        .body(Body::empty())
        .unwrap();
    let (status, _, _) = send(&app, req).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn enable_disable_over_the_api_is_live_and_repeatable() {
    let (app, _host, _registry) = full_app("toggle", json!({})).await;

    // Enabled at boot: the jobs API answers its normal shape.
    let (status, body, _) = send(&app, local("GET", "/api/jobs")).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        body.unwrap().get("jobs").is_some(),
        "the jobs shape is unchanged"
    );

    for round in 0..2 {
        // Disable: persisted (the row moves), reconciled (the API goes away) — same answer
        // shape subsystems.rs used to give for boot-time absence.
        let (status, body, _) = send(&app, local("POST", "/api/plugins/jobs/disable")).await;
        assert_eq!(status, StatusCode::OK, "round {round}");
        let body = body.expect("JSON");
        assert_eq!(body["plugin"]["enabled"], json!(false));
        assert_eq!(body["plugin"]["state"], json!("disabled"));
        let (status, body, _) = send(&app, local("GET", "/api/jobs")).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert!(body.unwrap()["error"]
            .as_str()
            .unwrap()
            .contains("jobs plugin is disabled"));

        // Enable: the SAME routes come back serving, no restart anywhere.
        let (status, body, _) = send(&app, local("POST", "/api/plugins/jobs/enable")).await;
        assert_eq!(status, StatusCode::OK, "round {round}");
        assert_eq!(body.expect("JSON")["plugin"]["state"], json!("active"));
        let (status, body, _) = send(&app, local("GET", "/api/jobs")).await;
        assert_eq!(status, StatusCode::OK);
        assert!(body.unwrap().get("jobs").is_some());
    }
}

#[tokio::test]
async fn unknown_plugins_and_stale_revisions_are_refused() {
    let (app, _host, _registry) = full_app("cas", json!({})).await;

    for uri in [
        "/api/plugins/ghost/enable",
        "/api/plugins/ghost/disable",
        "/api/plugins/ghost/config",
    ] {
        let (status, _, _) = send(&app, local("POST", uri)).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{uri}");
    }

    // A stale revision is a conflict, not a silent overwrite (the store's CAS).
    let (_, body, _) = send(&app, local("GET", "/api/plugins")).await;
    let stale = body.unwrap()["revision"].as_u64().unwrap();
    let (_, body, _) = send(
        &app,
        json_body("PUT", "/api/plugins/jobs/config", json!({ "config": {} })),
    )
    .await;
    let fresh = body.unwrap()["revision"].as_u64().unwrap();
    assert_ne!(fresh, stale);
    // The body must be a config the v2 model accepts; the CAS is what this tests.
    let (status, body, _) = send(
        &app,
        json_body(
            "PUT",
            "/api/plugins/jobs/config",
            json!({ "revision": stale, "config": { "maxConcurrentRuns": 3 } }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert!(body.unwrap()["error"]
        .as_str()
        .unwrap()
        .contains("configuration changed"));
    let (status, _, _) = send(
        &app,
        json_body(
            "POST",
            "/api/plugins/jobs/disable",
            json!({ "revision": stale }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
}

#[tokio::test]
async fn config_api_validates_before_persisting_and_serves_the_schema() {
    let (app, _host, _registry) = full_app("config", json!({})).await;

    // GET: revision + config + schema, one shape.
    let (status, body, _) = send(&app, local("GET", "/api/plugins/jobs/config")).await;
    assert_eq!(status, StatusCode::OK);
    let body = body.expect("JSON");
    let keys: Vec<String> = body.as_object().unwrap().keys().cloned().collect();
    assert_eq!(keys, vec!["revision", "config", "schema"]);
    assert_eq!(body["config"], json!({}));
    assert_eq!(body["schema"]["type"], json!("object"));

    // PUT a value the plugin's validator rejects: nothing is persisted, the revision holds.
    let before = body["revision"].as_u64().unwrap();
    let (status, body, _) = send(
        &app,
        json_body(
            "PUT",
            "/api/plugins/jobs/config",
            json!({ "config": { "definitions": { "a": "not an object" } } }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body.unwrap()["error"]
        .as_str()
        .unwrap()
        .contains("definitions.a"));
    let (_, body, _) = send(&app, local("GET", "/api/plugins/jobs/config")).await;
    assert_eq!(
        body.unwrap()["revision"],
        json!(before),
        "nothing persisted"
    );

    // A valid PUT persists, bumps the revision, and echoes the round-trip. The
    // definition is a v2 one (SPEC §jobs.config): the row's validator is the v2 model now, and
    // a v1-shaped body would be refused as an unknown field.
    let (status, body, _) = send(
        &app,
        json_body(
            "PUT",
            "/api/plugins/jobs/config",
            json!({ "config": { "definitions": { "nightly": {
                "trigger": { "kind": "cron", "expression": "30 3 * * *" },
                "action": { "type": "process.legacy-command", "input": { "command": "x" } },
            } } } }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let body = body.expect("JSON");
    assert_ne!(body["revision"], json!(before));
    assert_eq!(
        body["config"]["definitions"]["nightly"]["action"]["input"]["command"],
        json!("x"),
    );
    assert_eq!(body["schema"]["type"], json!("object"));

    // And a non-object config is refused by the store itself (shape gate).
    let (status, _, _) = send(
        &app,
        json_body(
            "PUT",
            "/api/plugins/data/config",
            json!({ "config": [1, 2] }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

// SPEC §host.config: `?dryRun=1` "validates and returns the warnings without persisting".
#[tokio::test]
async fn a_dry_run_answers_as_a_save_would_and_nothing_moves() {
    let (app, host, _registry) = full_app("dryrun", json!({})).await;
    let before = host.revision();
    let job = json!({ "config": { "definitions": { "nightly": {
        "trigger": { "kind": "manual" },
        "action": { "type": "no.such.capability" },
    } } } });

    let (status, body, text) = send(&app, json_body("PUT", "/api/plugins/jobs/config?dryRun=1", job.clone())).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let body = body.expect("JSON");
    assert_eq!(body["dryRun"], json!(true));
    assert_eq!(body["revision"], json!(before));
    assert!(body["warnings"][0].as_str().expect("a warning").contains("no.such.capability"), "{body}");
    assert!(body.get("config").is_none(), "a dry run hands nothing back: {body}");
    assert_eq!(host.revision(), before);
    assert_eq!(host.store().plugin_config("jobs"), json!({}));

    // What a save would refuse, this refuses, in the same words.
    let bad = json!({ "config": { "zz-unknown": 1 } });
    let (dry_status, dry_body, _) = send(&app, json_body("PUT", "/api/plugins/jobs/config?dryRun=1", bad.clone())).await;
    let (real_status, real_body, _) = send(&app, json_body("PUT", "/api/plugins/jobs/config", bad)).await;
    assert_eq!(dry_status, StatusCode::BAD_REQUEST);
    assert_eq!(real_status, StatusCode::BAD_REQUEST);
    assert_eq!(dry_body, real_body);
    let (status, _, _) = send(&app, json_body("PUT", "/api/plugins/data/config?dryRun=1", json!({ "config": [1, 2] }))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(host.revision(), before);

    // Only `1` is the question: anything else is the save it always was.
    let (status, _, text) = send(&app, json_body("PUT", "/api/plugins/jobs/config?dryRun=0", job)).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    assert_ne!(host.revision(), before);
}

// SPEC §host.config: a plugin that reads nothing from its row refuses every key, and a row an older
// build saved does not stop it starting.
#[tokio::test]
async fn a_plugin_with_no_settings_refuses_a_key_and_still_boots_past_an_old_one() {
    let (app, _host, _registry) = full_app("nokeys", json!({})).await;
    for id in ["mcp", "tunnels", "data"] {
        let uri = format!("/api/plugins/{id}/config");
        let (status, body, _) = send(&app, json_body("PUT", &uri, json!({ "config": { "zz-unknown": 1 } }))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{id}");
        assert!(body.expect("JSON")["error"].as_str().expect("an error").contains("zz-unknown"), "{id}");
        let (status, _, text) = send(&app, json_body("PUT", &uri, json!({ "config": {} }))).await;
        assert_eq!(status, StatusCode::OK, "{id}: {text}");
    }

    let old = json!({ "plugins": { "mcp": { "config": { "left": 1 } }, "tunnels": { "config": { "left": 1 } }, "data": { "config": { "left": 1 } } } });
    let (_app, host, _registry) = full_app("oldrows", old).await;
    for id in ["mcp", "tunnels", "data"] {
        let entry = host.plugin(id).expect("registered");
        assert_eq!(entry.state(), PluginState::Active, "{id}: {:?}", entry.last_error());
    }
}

// SPEC §host.plugins: the plugins start behind the open port, so a row nobody disabled must not be
// reported as disabled while the boot has yet to reach it.
#[tokio::test]
async fn a_plugin_the_boot_has_not_reached_does_not_read_as_disabled() {
    let message = |response: axum::response::Response| async move {
        let bytes = axum::body::to_bytes(response.into_body(), 64 * 1024).await.expect("a body");
        String::from_utf8_lossy(&bytes).into_owned()
    };
    let (host, _counters) = new_host(json!({}));
    assert_eq!(host.plugin("alpha").expect("registered").state(), PluginState::Disabled);
    let told = message(swiss_host::host::api::unavailable(&host, "alpha")).await;
    assert!(told.contains("has not started yet"), "{told}");
    assert!(!told.contains("disabled"), "{told}");

    let (host, _counters) = new_host(json!({ "plugins": { "alpha": { "disabled": true } } }));
    host.start_enabled().await;
    let told = message(swiss_host::host::api::unavailable(&host, "alpha")).await;
    assert!(told.contains("disabled by gateway.config.json"), "{told}");
}

/// SPEC §jobs.config+S5: the jobs config row is validated against the v2 definition model,
/// and the refusal is honest about what is wrong. The S1 stage-gate refusals (misfire
/// "run-once" and friends) OPENED at S5: what was a 400 naming the stage now saves and
/// persists, while structural refusals still carry their dotted field paths and persist
/// nothing. Before S1 the validator only checked that each definitions entry was an
/// object, so invalid bodies saved fine and silently did nothing.
#[tokio::test]
async fn jobs_config_put_is_validated_against_the_v2_model() {
    let (app, _host, _registry) = full_app("v2model", json!({})).await;

    let (_, body, _) = send(&app, local("GET", "/api/plugins/jobs/config")).await;
    let before = body.unwrap()["revision"].as_u64().unwrap();

    // The S5 semantics now execute, so they now SAVE (SPEC §arch.rules discharged).
    let (status, body, _) = send(
        &app,
        json_body(
            "PUT",
            "/api/plugins/jobs/config",
            json!({ "config": { "definitions": { "nightly": {
                "trigger": { "kind": "manual" },
                "action": { "type": "process.legacy-command", "input": { "command": "echo hi" } },
                "misfire": "run-once",
                "retry": { "maxAttempts": 2, "delayMs": 500 },
                "overlap": "queue-one",
                "output": { "capture": "none" },
            } } } }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body:?}");
    let (_, body, _) = send(&app, local("GET", "/api/plugins/jobs/config")).await;
    let after = body.clone().unwrap();
    // The store's revision is a content hash: unordered, but it changes whenever the
    // content does - and the content round-trip below is the persistence proof.
    assert_ne!(
        after["revision"].as_u64().unwrap(),
        before,
        "a changed row carries a changed revision: {after:?}"
    );
    assert_eq!(
        after["config"]["definitions"]["nightly"]["misfire"],
        json!("run-once")
    );

    // Structural refusals carry their field paths: a required trigger field...
    let (status, body, _) = send(
        &app,
        json_body(
            "PUT",
            "/api/plugins/jobs/config",
            json!({ "config": { "definitions": { "nightly": {
                "trigger": { "kind": "interval" },
                "action": { "type": "process.legacy-command", "input": { "command": "echo hi" } },
            } } } }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let msg = body.unwrap()["error"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert!(msg.contains("definitions.nightly.trigger.everyMs"), "{msg}");

    // ...and an unknown field, listing the layer's legal ones.
    let (status, body, _) = send(
        &app,
        json_body(
            "PUT",
            "/api/plugins/jobs/config",
            json!({ "config": { "definitions": { "nightly": {
                "trigger": { "kind": "manual" },
                "action": { "type": "process.legacy-command", "input": { "command": "echo hi" } },
                "command": "v1-style",
            } } } }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let msg = body.unwrap()["error"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert!(msg.contains("definitions.nightly.command"), "{msg}");
    assert!(msg.contains("trigger"), "{msg}");

    // The failed PUTs persisted nothing more; the revision still stands at the one
    // bump the successful S5-semantics PUT made.
    let (_, body, _) = send(&app, local("GET", "/api/plugins/jobs/config")).await;
    assert_eq!(
        body.unwrap()["revision"],
        after["revision"],
        "nothing persisted"
    );
    let (status, body, _) = send(
        &app,
        json_body(
            "PUT",
            "/api/plugins/jobs/config",
            json!({ "config": { "definitions": { "nightly": {
                "trigger": { "kind": "cron", "expression": "30 3 * * *" },
                "action": { "type": "process.legacy-command", "input": { "command": "echo hi" } },
            } } } }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{}", body.unwrap());
    let (_, body, _) = send(&app, local("GET", "/api/plugins/jobs/config")).await;
    let body = body.unwrap();
    assert_ne!(body["revision"], json!(before));
    assert_eq!(
        body["config"]["definitions"]["nightly"]["trigger"]["expression"],
        json!("30 3 * * *"),
    );
}

/// SPEC §jobs.migrate, §jobs, end to end over a real boot: a v1 jobs.json sitting next to a
/// file-backed config migrates when the jobs plugin starts - before the first tick, so
/// the migrated job is simply part of the table the panel already reads. A second boot
/// of the same tree (marker present) is a no-op.
#[tokio::test]
async fn a_v1_jobs_table_migrates_at_boot_and_a_reboot_is_a_no_op() {
    let v1 = json!({ "jobs": [ {
        "name": "daily",
        "command": "cmd /c echo hi",
        "everySec": 3600,
        "enabled": true,
        "timeoutMs": 30000,
        "lastRunAt": "2026-09-01T03:30:00.000Z",
        "lastOk": true,
    } ] });

    let (app, _host, _registry, dir) = full_app_file_backed(
        "migrate-boot",
        json!({ "plugins": { "jobs": {} } }),
        "gateway.config.json",
        Some(v1.clone()),
    )
    .await;

    // The migrated definition is live through the normal v1 surface, facts included.
    let (status, body, _) = send(&app, local("GET", "/api/jobs")).await;
    assert_eq!(status, StatusCode::OK, "{body:?}");
    let jobs = body.unwrap()["jobs"].as_array().cloned().unwrap();
    assert_eq!(jobs.len(), 1, "exactly the migrated definition");
    assert_eq!(jobs[0]["name"], json!("daily"));
    assert_eq!(jobs[0]["everySec"], json!(3600));
    assert_eq!(jobs[0]["source"], json!("config"));
    assert_eq!(jobs[0]["lastOk"], json!(true), "the v1 run fact survived");
    assert!(
        dir.join("jobs.json.v1.bak").exists(),
        "the sealed backup exists"
    );

    // The first boot persisted the merged row into the (sealed) config FILE: unseal
    // it and confirm the definition is there as the store wrote it - what a second
    // boot of the same tree would load.
    use swiss_core::secure::statefile::read_secure_json;
    let raw_on_disk = read_secure_json(&dir.join("gateway.config.json"))
        .expect("the sealed config reads")
        .expect("still there");
    assert!(
        raw_on_disk["plugins"]["jobs"]["config"]["definitions"]["daily"]
            .get("trigger")
            .is_some(),
        "the first boot persisted the merged row: {raw_on_disk}"
    );

    // And jobs.json now carries the marker, sealed: a re-boot is the no-op the unit
    // tests pin; here the observable is simply that the rows are gone from the file.
    let after = read_secure_json(&dir.join("jobs.json"))
        .expect("the sealed file reads")
        .expect("still there");
    assert_eq!(after["jobs"], json!([]), "the v1 rows are emptied: {after}");
    assert!(after["migratedAt"].as_str().is_some(), "{after}");
}

/// SPEC §jobs.migrate: a migration that cannot persist fails the PLUGIN with the reason in
/// lastError, the scheduler never starts (no occurrence is ever claimed), and jobs.json
/// stays untouched and unmarked for the next boot to retry.
#[tokio::test]
async fn a_failed_migration_fails_the_plugin_and_never_schedules() {
    let v1 = json!({ "jobs": [ {
        "name": "daily",
        "command": "cmd /c echo hi",
        "everySec": 3600,
        "enabled": true,
        "timeoutMs": 30000,
    } ] });

    // jobs.json is real, but the config file sits under a missing parent: the merged
    // row cannot persist, so the migration stops in place at step 4.
    let (app, _host, _registry, dir) = full_app_file_backed(
        "migrate-fail",
        json!({ "plugins": { "jobs": {} } }),
        "gone/gateway.config.json",
        Some(v1),
    )
    .await;

    let (_, body, _) = send(&app, local("GET", "/api/plugins")).await;
    let jobs_row = body.expect("JSON")["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == json!("jobs"))
        .cloned()
        .unwrap();
    assert_eq!(jobs_row["state"], json!("failed"), "{jobs_row}");
    assert!(
        jobs_row["lastError"]
            .as_str()
            .unwrap_or_default()
            .contains("jobs.json"),
        "the lastError names the step: {jobs_row}"
    );

    // The scheduler never started: /api/jobs is unreachable (a failed plugin owns no
    // routes), and no run history or state facts exist for the v1 job anywhere in the
    // tree - nothing was claimed, nothing executed.
    let (status, _, _) = send(&app, local("GET", "/api/jobs")).await;
    assert_eq!(
        status,
        StatusCode::SERVICE_UNAVAILABLE,
        "the boundary guards a failed plugin's routes"
    );
    assert!(
        !dir.join("logs").join("jobs").join("daily.jsonl").exists(),
        "no occurrence was ever claimed"
    );
    assert!(
        !dir.join("jobs-state.json").exists() || {
            // state may exist as an empty table; what must NOT be there is a claim for
            // the v1 job. The sealed file's absence-or-emptiness is the observable.
            std::fs::metadata(dir.join("jobs-state.json"))
                .map(|m| m.len() < 512)
                .unwrap_or(true)
        },
        "no run facts were seeded by a failed migration"
    );
    // jobs.json untouched and unmarked: the migration's backup exists (step 2 ran
    // before the failure), but the original file still decrypts with its rows.
    assert!(dir.join("jobs.json.v1.bak").exists());
    use swiss_core::secure::statefile::read_secure_json;
    let raw = read_secure_json(&dir.join("jobs.json"))
        .expect("the sealed file reads")
        .expect("still there");
    assert!(raw.get("migratedAt").is_none(), "unmarked: {raw}");
    assert_eq!(
        raw["jobs"].as_array().map(Vec::len),
        Some(1),
        "untouched: {raw}"
    );
}

/// SPEC §jobs.apply, the regression that matters most: editing a definition through
/// PUT /api/plugins/jobs/config applies IN PLACE. The plugin does not restart - which
/// for Jobs would mean cancelling every run it owns mid-flight - and a run already in
/// flight finishes under the definition it claimed.
#[tokio::test]
async fn editing_a_config_definition_applies_in_place_without_killing_in_flight_runs() {
    let command = if cfg!(windows) {
        "ping -n 4 127.0.0.1"
    } else {
        "sleep 3"
    };
    let (app, _host, _registry) = full_app(
        "applyinplace",
        json!({
            "plugins": { "jobs": { "config": { "definitions": {
                "slow": {
                    "trigger": { "kind": "interval", "everyMs": 3600000 },
                    "action": { "type": "process.legacy-command", "input": { "command": command } },
                    "timeoutMs": 30000
                },
                "other": {
                    "trigger": { "kind": "cron", "expression": "30 3 * * *" },
                    "action": { "type": "process.legacy-command", "input": { "command": "echo hi" } }
                }
            } } } }
        }),
    )
    .await;

    // Start a run and wait until the scheduler reports it in flight.
    let run_app = app.clone();
    let running = tokio::spawn(async move {
        send(&run_app, json_body("POST", "/api/jobs/slow/run", json!({}))).await
    });
    let mut in_flight = false;
    for _ in 0..300 {
        let (_, body, _) = send(&app, local("GET", "/api/jobs")).await;
        if body
            .as_ref()
            .and_then(|b| b["jobs"].as_array())
            .and_then(|jobs| jobs.iter().find(|j| j["name"] == json!("slow")))
            .is_some_and(|j| j["running"] == json!(true))
        {
            in_flight = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert!(in_flight, "the run reached the pool before the edit");

    // Read the row, edit the OTHER definition, PUT it back with the fresh revision.
    let (_, body, _) = send(&app, local("GET", "/api/plugins/jobs/config")).await;
    let body = body.expect("the config row");
    let revision = body["revision"].as_u64().expect("a revision");
    let mut config = body["config"].clone();
    config["definitions"]["other"]["disabled"] = json!(true);
    let (status, body, _) = send(
        &app,
        json_body(
            "PUT",
            "/api/plugins/jobs/config",
            json!({ "revision": revision, "config": config }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{}", body.as_ref().unwrap());
    let body = body.unwrap();
    assert_eq!(
        body["applied"],
        json!(true),
        "the row applied in place: {body}"
    );
    assert_eq!(body["warnings"], json!([]), "every action resolves: {body}");

    // The plugin never bounced: the inventory row stays active with no lastError, and
    // the run survived the edit - it completes on its own terms, not canceled.
    let (_, body, _) = send(&app, local("GET", "/api/plugins")).await;
    let entry = body.expect("JSON")["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == json!("jobs"))
        .expect("the jobs row")
        .clone();
    assert_eq!(entry["state"], json!("active"), "{entry}");
    assert!(
        entry.get("lastError").is_none() || entry["lastError"].is_null(),
        "{entry}"
    );

    let (status, body, _) = running.await.expect("the run task");
    assert_eq!(status, StatusCode::OK, "{body:?}");
    assert_eq!(
        body.unwrap()["run"]["ok"],
        json!(true),
        "not canceled by the edit"
    );

    // And the edit IS live: the disabled definition no longer reports a next firing.
    let (_, body, _) = send(&app, local("GET", "/api/jobs")).await;
    let other = body.unwrap()["jobs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|j| j["name"] == json!("other"))
        .cloned()
        .unwrap();
    assert_eq!(other["enabled"], json!(false));
    assert!(other.get("nextDueAt").is_none());
}

/// SPEC §jobs.config, §jobs.migrate S3: a definition whose action provider is not registered SAVES - the
/// PUT carries a warning, the listing reports actionAvailable: false, and running it is
/// a visible refusal, not a silent skip.
#[tokio::test]
async fn an_unregistered_action_saves_with_a_warning_and_refuses_to_run() {
    let (app, _host, _registry) = full_app("noaction", json!({ "plugins": { "jobs": {} } })).await;
    let (_, body, _) = send(&app, local("GET", "/api/plugins/jobs/config")).await;
    let revision = body.unwrap()["revision"].as_u64().expect("a revision");
    let (status, body, _) = send(
        &app,
        json_body(
            "PUT",
            "/api/plugins/jobs/config",
            json!({ "revision": revision, "config": { "definitions": {
                "ghosted": {
                    "trigger": { "kind": "interval", "everyMs": 60000 },
                    "action": { "type": "no.such.action", "input": {} }
                }
            } } }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{}", body.as_ref().unwrap());
    let body = body.unwrap();
    assert!(
        body["warnings"][0]
            .as_str()
            .unwrap_or_default()
            .contains("no.such.action is not registered"),
        "{body}"
    );

    let (_, body, _) = send(&app, local("GET", "/api/jobs")).await;
    let job = &body.unwrap()["jobs"][0];
    assert_eq!(job["actionAvailable"], json!(false), "{job}");
    assert_eq!(
        job["editableInV1"],
        json!(false),
        "v1 cannot spell it: {job}"
    );

    // Running it is a visible missing-dependency refusal.
    let (status, body, _) = send(&app, json_body("POST", "/api/jobs/ghosted/run", json!({}))).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{:?}", body);
}

/// SPEC §jobs.api, §jobs.migrate S3: the config write keeps the revision CAS. A PUT against a stale
/// revision is a 409, not a silent overwrite of someone else's edit.
#[tokio::test]
async fn a_stale_jobs_config_revision_is_a_conflict() {
    let (app, _host, _registry) = full_app("staleconf", json!({ "plugins": { "jobs": {} } })).await;
    let (_, body, _) = send(&app, local("GET", "/api/plugins/jobs/config")).await;
    let revision = body.unwrap()["revision"].as_u64().expect("a revision");
    let (status, _, _) = send(
        &app,
        json_body(
            "PUT",
            "/api/plugins/jobs/config",
            json!({ "revision": revision.wrapping_add(7), "config": { "definitions": {} } }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
}

/// The S1 follow-up pair, end to end: a config row holding an old placeholder
/// definition (`{"x": {}}` - exactly what the pre-v2 validator accepted) must NOT
/// fail the jobs plugin at boot (one stale entry must not take the scheduler down for
/// every job), while PUTting that same row back must stay a 400 - a human saving it
/// now is writing new config, and accepting it would be the accepted-but-unexecuted
/// lie. The boot warn itself is asserted at the def.rs unit level (parse_boot reports
/// the drops that feed it); log output is println and not capturable from here.
#[tokio::test]
async fn a_placeholder_definition_boots_lenient_but_a_manual_save_is_strict() {
    let (app, _host, _registry) = full_app(
        "bootlenient",
        json!({ "plugins": { "jobs": { "config": { "definitions": { "x": {} } } } } }),
    )
    .await;

    // The plugin booted Active despite the placeholder: the scheduler runs.
    let (status, body, _) = send(&app, local("GET", "/api/plugins")).await;
    assert_eq!(status, StatusCode::OK);
    let row = body.unwrap()["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == json!("jobs"))
        .cloned()
        .expect("the jobs row");
    assert_eq!(row["state"], json!("active"), "{row}");
    assert!(row.get("lastError").is_none(), "{row}");

    // Saving the same definitions by hand is still refused.
    let (status, body, _) = send(
        &app,
        json_body(
            "PUT",
            "/api/plugins/jobs/config",
            json!({ "config": { "definitions": { "x": {} } } }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let msg = body.unwrap()["error"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert!(msg.contains("definitions.x"), "{msg}");
}
#[tokio::test]
async fn enabled_plugins_keep_every_api_shape_they_had() {
    let (app, _host, _registry) = full_app("compat", json!({})).await;

    // The trees the host now gates answer exactly as before when their plugin serves —
    // the boundary is invisible to an enabled plugin's clients.
    let (status, body, _) = send(&app, local("GET", "/api/jobs")).await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.unwrap().get("jobs").is_some());

    let (status, _, _) = send(&app, local("GET", "/api/tunnels")).await;
    assert_eq!(status, StatusCode::OK);

    let (status, body, _) = send(&app, local("GET", "/api/db")).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        body.unwrap().get("connections").is_some(),
        "the /api/db shape"
    );

    let (status, body, _) = send(&app, local("GET", "/api/mcps")).await;
    assert_eq!(status, StatusCode::OK);
    let rows = body.expect("JSON");
    assert!(
        rows["mcps"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["name"] == json!("echo") && m["lifecycle"] == json!("started")),
        "echo is listed and started: {rows}",
    );

    // The MCP endpoint itself still serves (bearer, JSON-RPC) — the plugin boundary passed
    // it through because the mcp plugin is active.
    let (status, _, _) = send(
        &app,
        json_body(
            "POST",
            "/mcp/echo",
            json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" }),
        ),
    )
    .await;
    assert_ne!(
        status,
        StatusCode::SERVICE_UNAVAILABLE,
        "an active plugin's client path is never 503",
    );
    assert_ne!(status, StatusCode::UNAUTHORIZED, "the bearer was valid");
}

#[test]
fn route_ownership_is_longest_prefix_at_segment_boundaries() {
    let dir = scratch_dir("owner");
    let _ = dir;
    let services = swiss_host::services::RuntimeServices::new(swiss_host::services::BootInfo::default());
    let mut host = PluginHost::new(ConfigStore::memory(json!({})));
    host.set_tools(services.tools.clone());
    builtin::register_all(
        &mut host,
        &builtin::BuiltinDeps {
            registry: Registry::new(
                60_000,
                Arc::new(swiss_mcp::calls::CallLog::at(dir.join("calls"))),
            ),
            managed: Arc::new(ManagedStore::open_at(dir.join("managed.json"))),
            jobs: JobSystem::open(
                dir.join("jobs.json"),
                swiss_host::services::RuntimeServices::new(swiss_host::services::BootInfo::default()),
                ConfigStore::memory(json!({})),
            ),
            tunnels: Arc::new(swiss_tunnels::tunnel::api::Tunnels {
                store: Arc::new(Mutex::new(swiss_tunnels::tunnel::TunnelStore::new(
                    dir.join("tunnels.json"),
                    19998,
                ))),
                manager: TunnelManager::new(
                    Arc::new(Mutex::new(swiss_tunnels::tunnel::TunnelStore::new(
                        dir.join("tunnels2.json"),
                        19998,
                    ))),
                    None,
                ),
                mcp_display: None,
            }),
            tunnel_manager: TunnelManager::new(
                Arc::new(Mutex::new(swiss_tunnels::tunnel::TunnelStore::new(
                    dir.join("tunnels3.json"),
                    19998,
                ))),
                None,
            ),
            services,
            call_log: Arc::new(swiss_mcp::calls::CallLog::at(dir.join("calls"))),
            traffic: Arc::new(swiss_mcp::traffic::TrafficLog::memory()),
            logs_dir: dir.join("logs"),
            process_state: swiss_process::api::ProcessState::new(),
            data_history: swiss_data::history::DataHistory::new(dir.join("logs")),
        },
    )
    .expect("built-ins register");
    let host = host;
    assert_eq!(host.route_owner("/api/jobs"), Some("jobs".into()));
    assert_eq!(host.route_owner("/api/jobs/x/run"), Some("jobs".into()));
    assert_eq!(host.route_owner("/api/jobsx"), None, "segment boundary");
    // The process plugin owns its whole prefix now (SPEC §process.apps): the
    // boundary folds it into the 503-while-off discipline like terminal's.
    assert_eq!(host.route_owner("/api/process"), Some("process".into()));
    assert_eq!(
        host.route_owner("/api/process/apps/x/start"),
        Some("process".into())
    );
    assert_eq!(host.route_owner("/api/traffic"), Some("mcp".into()));
    assert_eq!(host.route_owner("/api/mcps/a/calls"), Some("mcp".into()));
    assert_eq!(host.route_owner("/api/db"), Some("data".into()));
    assert_eq!(host.route_owner("/api/plugins"), None, "host-owned");
    assert_eq!(host.route_owner("/health"), None);
}
// --- the shared execution surface: /api/actions and /api/runs (SPEC §host.actions) -----------------

/// An echo through whichever process capability this platform can spell.
fn echo_input(text: &str) -> Value {
    if cfg!(windows) {
        json!({ "program": "cmd", "args": ["/c", "echo", text] })
    } else {
        json!({ "program": "sh", "args": ["-c", format!("echo {text}")] })
    }
}

/// Poll a run to its terminal state, the way the panel does. Fails loudly rather than hanging
/// the suite: a run that never finishes is the bug this whole layer exists to prevent.
async fn await_run(app: &axum::Router, run_id: u64) -> Value {
    for _ in 0..600 {
        let (status, body, text) = send(app, local("GET", &format!("/api/runs/{run_id}"))).await;
        assert_eq!(status, StatusCode::OK, "{text}");
        let view = body.expect("JSON run view");
        let state = view["state"].as_str().unwrap_or_default().to_string();
        if !matches!(state.as_str(), "queued" | "running") {
            return view;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("run {run_id} never reached a terminal state");
}

#[tokio::test]
async fn the_execution_surface_lists_capabilities_and_runs_them() {
    let (app, _host, _registry) = full_app("actions", json!({})).await;

    let (status, body, text) = send(&app, local("GET", "/api/actions")).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let actions = body.expect("JSON")["actions"].as_array().cloned().unwrap();
    let types: Vec<&str> = actions
        .iter()
        .map(|a| a["type"].as_str().unwrap())
        .collect();
    assert_eq!(
        types,
        vec!["process.exec", "process.legacy-command"],
        "the capabilities of this build, in id order: the process plugin's two",
    );
    for action in &actions {
        assert_eq!(action["provider"], json!("process"), "{action}");
        assert_eq!(action["cancelable"], json!(true), "{action}");
        assert!(
            action["schema"]["properties"].is_object(),
            "a capability publishes the schema a form is written against: {action}"
        );
        assert!(
            action["title"].as_str().unwrap_or_default().len() > 4,
            "{action}"
        );
    }

    // A submission is answered NOW with a runId; the work outlives the request.
    let (status, body, text) = send(
        &app,
        json_body(
            "POST",
            "/api/runs",
            json!({ "action": "process.exec", "label": "greeting", "input": echo_input("hi-from-run") }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{text}");
    let body = body.expect("JSON");
    let run_id = body["runId"].as_u64().expect("a runId");
    assert_eq!(body["run"]["label"], json!("greeting"));
    assert_eq!(body["run"]["owner"], json!("manual"));

    let view = await_run(&app, run_id).await;
    assert_eq!(view["state"], json!("succeeded"), "{view}");
    assert_eq!(view["exitCode"], json!(0), "{view}");
    assert!(
        view["output"]
            .as_str()
            .unwrap_or_default()
            .contains("hi-from-run"),
        "the captured tail is readable: {view}"
    );
    assert!(view["ms"].as_u64().is_some(), "{view}");

    // ?output=0 is the poller's read: state without the tail.
    let (status, body, _) = send(&app, local("GET", &format!("/api/runs/{run_id}?output=0"))).await;
    assert_eq!(status, StatusCode::OK);
    let lean = body.expect("JSON");
    assert_eq!(lean["state"], json!("succeeded"));
    assert!(lean.get("output").is_none(), "the tail is opt-out: {lean}");

    // The list carries the pool's bounds next to the rows — a panel can show the ceiling it
    // will be refused at before it submits.
    let (status, body, _) = send(&app, local("GET", "/api/runs")).await;
    assert_eq!(status, StatusCode::OK);
    let body = body.expect("JSON");
    let ids: Vec<u64> = body["runs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["runId"].as_u64().unwrap())
        .collect();
    assert_eq!(ids, vec![run_id]);
    assert!(body["capacity"]["maxConcurrentRuns"].as_u64().unwrap() >= 1);
    assert!(body["capacity"]["maxQueuedRuns"].as_u64().is_some());
}

#[tokio::test]
async fn a_submission_refusal_is_typed_and_leaves_no_run_behind() {
    let (app, _host, _registry) = full_app("refusals", json!({})).await;

    let cases: Vec<(Value, StatusCode, &str)> = vec![
        (json!({}), StatusCode::BAD_REQUEST, "action is required"),
        (
            json!({ "action": "process.nope", "input": {} }),
            StatusCode::BAD_REQUEST,
            "/api/actions",
        ),
        (
            json!({ "action": "process.exec", "input": echo_input("x"), "timeoutMs": 0 }),
            StatusCode::BAD_REQUEST,
            "timeoutMs",
        ),
    ];
    for (body, expected, needle) in cases {
        let (status, json, text) = send(&app, json_body("POST", "/api/runs", body.clone())).await;
        assert_eq!(status, expected, "{body} -> {text}");
        let message = json.expect("JSON")["error"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        assert!(message.contains(needle), "{body} -> {message}");
    }

    let (_, body, _) = send(&app, local("GET", "/api/runs")).await;
    assert!(
        body.expect("JSON")["runs"].as_array().unwrap().is_empty(),
        "a refused submission never becomes a row"
    );

    for uri in ["/api/runs/12345", "/api/runs/not-a-number"] {
        let (status, body, text) = send(&app, local("GET", uri)).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{uri} -> {text}");
        assert!(body.expect("JSON")["error"]
            .as_str()
            .unwrap()
            .contains("no run"));
    }
    let (status, _, _) = send(&app, local("POST", "/api/runs/12345/cancel")).await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "cancelling nothing is not a success"
    );
}

#[tokio::test]
async fn disabling_the_process_plugin_withdraws_its_capabilities_but_keeps_the_history() {
    let (app, _host, _registry) = full_app("withdraw", json!({})).await;

    let (_, body, _) = send(
        &app,
        json_body(
            "POST",
            "/api/runs",
            json!({ "action": "process.exec", "input": echo_input("before-disable") }),
        ),
    )
    .await;
    let run_id = body.expect("JSON")["runId"].as_u64().expect("a runId");
    let view = await_run(&app, run_id).await;
    assert_eq!(view["state"], json!("succeeded"), "{view}");

    let (status, _, text) = send(&app, local("POST", "/api/plugins/process/disable")).await;
    assert_eq!(status, StatusCode::OK, "{text}");

    // The capability list is the LIVE truth, not a compiled-in catalogue...
    let (status, body, _) = send(&app, local("GET", "/api/actions")).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "the surface itself is host-owned and stays up"
    );
    let remaining = body.expect("JSON")["actions"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let remaining: Vec<&str> = remaining
        .iter()
        .map(|a| a["type"].as_str().unwrap_or(""))
        .collect();
    // A stopped provider's capabilities leave the listing entirely; the surface itself
    // is host-owned and stays up.
    assert_eq!(remaining, Vec::<&str>::new());

    // ...so a submission against a withdrawn capability is refused, not silently dropped.
    let (status, body, _) = send(
        &app,
        json_body(
            "POST",
            "/api/runs",
            json!({ "action": "process.exec", "input": echo_input("after-disable") }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body.expect("JSON")["error"]
        .as_str()
        .unwrap()
        .contains("process.exec"));

    // The history of runs whose provider has since been disabled stays readable in full.
    let (status, body, _) = send(&app, local("GET", &format!("/api/runs/{run_id}"))).await;
    assert_eq!(status, StatusCode::OK);
    let view = body.expect("JSON");
    assert_eq!(view["state"], json!("succeeded"));
    assert!(view["output"].as_str().unwrap().contains("before-disable"));

    // Enabling brings the same capabilities back, and the pool accepts work again.
    let (status, _, text) = send(&app, local("POST", "/api/plugins/process/enable")).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let (_, body, _) = send(&app, local("GET", "/api/actions")).await;
    let types: Vec<String> = body.expect("JSON")["actions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["type"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(types, vec!["process.exec", "process.legacy-command"]);

    let (status, body, _) = send(
        &app,
        json_body(
            "POST",
            "/api/runs",
            json!({ "action": "process.legacy-command", "input": { "command": legacy_echo("after-enable") } }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    let run_id = body.expect("JSON")["runId"].as_u64().expect("a runId");
    let view = await_run(&app, run_id).await;
    assert_eq!(view["state"], json!("succeeded"), "{view}");
    assert!(
        view["output"].as_str().unwrap().contains("after-enable"),
        "{view}"
    );
}

/// The same echo, spelled as the pre-v2 "command" string the legacy capability tokenizes.
fn legacy_echo(text: &str) -> String {
    if cfg!(windows) {
        format!("cmd /c echo {text}")
    } else {
        format!("sh -c \"echo {text}\"")
    }
}

#[tokio::test]
async fn a_long_run_is_cancelable_over_the_api_and_reaped_before_the_answer() {
    let (app, _host, _registry) = full_app("cancel", json!({})).await;
    let input = if cfg!(windows) {
        // A sleep that needs no shell built-in: ping's interval is the portable Windows wait.
        json!({ "program": "cmd", "args": ["/c", "ping", "-n", "60", "127.0.0.1"] })
    } else {
        json!({ "program": "sh", "args": ["-c", "sleep 60"] })
    };
    let (status, body, text) = send(
        &app,
        json_body(
            "POST",
            "/api/runs",
            json!({ "action": "process.exec", "label": "slow", "input": input }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{text}");
    let run_id = body.expect("JSON")["runId"].as_u64().expect("a runId");

    // Wait until it is actually running, so the cancel races the child and not the spawn.
    for _ in 0..300 {
        let (_, body, _) = send(&app, local("GET", &format!("/api/runs/{run_id}?output=0"))).await;
        if body.expect("JSON")["state"] == json!("running") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    let (status, body, text) =
        send(&app, local("POST", &format!("/api/runs/{run_id}/cancel"))).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let view = body.expect("JSON");
    assert_eq!(
        view["state"],
        json!("canceled"),
        "cancel WAITS: when it answers, the run is terminal and its child reaped: {view}"
    );

    // First-wins: a second cancel reports the same terminal view rather than an error.
    let (status, body, _) = send(&app, local("POST", &format!("/api/runs/{run_id}/cancel"))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body.expect("JSON")["state"], json!("canceled"));
}

/// A page contribution is a PROMISE that a module exists at that URL. The panel discovers pages
/// from this inventory and dynamically imports their entry; a descriptor pointing at a file the
/// build does not embed is a tab that can only fail when clicked.
#[tokio::test]
async fn every_contributed_page_entry_is_actually_served() {
    let (app, _host, _registry) = full_app("entries", json!({})).await;

    let (_, body, _) = send(&app, local("GET", "/api/plugins")).await;
    let body = body.expect("JSON");
    let mut entries: Vec<String> = body["pages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["entry"].as_str().unwrap().to_string())
        .collect();
    assert!(!entries.is_empty(), "this build contributes pages");
    // The host contributes no management page of its own: page-registry.js appends the Plugins
    // tab whenever /api/plugins answers, so a plugin-aware gateway must serve this one too.
    entries.push("/admin/js/views/plugins.js".into());

    for entry in entries {
        let (status, _, _) = send(&app, local("GET", &entry)).await;
        assert_eq!(
            status,
            StatusCode::OK,
            "a page descriptor points at {entry}, which this build does not serve"
        );
    }

    // The management view draws rows from these fields; an id is not a label.
    for plugin in body["plugins"].as_array().unwrap() {
        assert!(
            plugin["label"].as_str().unwrap_or_default().len() > 1,
            "{plugin}"
        );
        assert!(plugin["version"].as_str().is_some(), "{plugin}");
        assert!(plugin["kind"].as_str().is_some(), "{plugin}");
    }
}
// --- W3: the connection catalog contract (SPEC §host.seats) -----------------------------------------------

/// The plugin_row helper for the W3 assertions: find one plugin's inventory row.
async fn plugin_row(app: &axum::Router, id: &str) -> Value {
    let (status, body, text) = send(app, local("GET", "/api/plugins")).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let body = body.expect("JSON");
    body["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == id)
        .unwrap_or_else(|| panic!("no {id} row: {body}"))
        .clone()
}

#[tokio::test]
async fn disabling_mcp_503s_api_db_and_marks_datas_requirement_unmet() {
    let (app, _host, _registry) = full_app("w3-off", json!({})).await;

    // Baseline: MCP serves the catalog. The echo MCP is registered but not browsable.
    // The rows are the databases the plugins this harness started opened themselves.
    let (status, body, _) = send(&app, local("GET", "/api/db")).await;
    assert_eq!(status, StatusCode::OK);
    assert_module_databases(&body.expect("JSON"));

    // The requirement is stated on the row with a met verdict; plugins that need nothing
    // carry no requires keys at all (absent-not-null).
    let data = plugin_row(&app, "data").await;
    assert_eq!(data["requires"], json!(["connection-catalog"]));
    assert_eq!(data["requiresMet"], json!(true));
    let mcp = plugin_row(&app, "mcp").await;
    assert!(mcp.get("requires").is_none(), "{mcp}");
    assert!(mcp.get("requiresMet").is_none(), "{mcp}");

    // Disable the provider: /api/db names WHO is missing (SPEC §host.seats's acceptance), and
    // the inventory's data row flips to unmet.
    let (status, _, text) = send(&app, local("POST", "/api/plugins/mcp/disable")).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let (status, body, _) = send(&app, local("GET", "/api/db")).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(
        body.expect("JSON")["error"],
        "the mcp plugin provides database connections and is currently disabled"
    );
    let data = plugin_row(&app, "data").await;
    assert_eq!(data["requiresMet"], json!(false), "{data}");
    assert_eq!(data["requires"], json!(["connection-catalog"]));

    // Data itself stays active — only its floor is gone. Disabling DATA answers through
    // the host boundary instead (its own 503), which is a different, plugin-scoped thing.
    let data = plugin_row(&app, "data").await;
    assert_eq!(data["state"], json!("active"), "{data}");
    let (status, _, text) = send(&app, local("POST", "/api/plugins/data/disable")).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let (status, _body, _) = send(&app, local("GET", "/api/db")).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{text}");

    // Data's leases die with its requests, so its stop touches nothing on the provider
    // side: bringing MCP back while Data is STILL disabled leaves it active and serving
    // its catalog — the provider never noticed the consumer left.
    let (status, _, text) = send(&app, local("POST", "/api/plugins/mcp/enable")).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let mcp = plugin_row(&app, "mcp").await;
    assert_eq!(mcp["state"], json!("active"), "{mcp}");
    let data = plugin_row(&app, "data").await;
    assert_eq!(data["state"], json!("disabled"), "{data}");
    assert_eq!(data["requiresMet"], json!(true), "provider is back: {data}");

    // And with both back, /api/db serves again — the seat re-registered cleanly.
    let (status, _, text) = send(&app, local("POST", "/api/plugins/data/enable")).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let (status, body, _) = send(&app, local("GET", "/api/db")).await;
    assert_eq!(status, StatusCode::OK);
    assert_module_databases(&body.expect("JSON"));
    let data = plugin_row(&app, "data").await;
    assert_eq!(data["requiresMet"], json!(true), "{data}");
}

#[tokio::test]
async fn the_catalog_seat_survives_a_hundred_mcp_restarts() {
    // SPEC §jobs.migrate's restart-churn acceptance, at the W3 seam: every disable drains and
    // frees the catalog seat; every enable re-registers it. If a stop ever failed to
    // clear, the 2nd enable would fail loudly (duplicate provider) and the mcp row would
    // read "failed" — the loop is the leak detector.
    let (app, _host, _registry) = full_app("w3-churn", json!({})).await;
    for i in 0..100 {
        let (status, _, text) = send(&app, local("POST", "/api/plugins/mcp/disable")).await;
        assert_eq!(status, StatusCode::OK, "round {i}: {text}");
        let (status, _, text) = send(&app, local("POST", "/api/plugins/mcp/enable")).await;
        assert_eq!(status, StatusCode::OK, "round {i}: {text}");
    }
    let mcp = plugin_row(&app, "mcp").await;
    assert_eq!(mcp["state"], json!("active"), "no leaked seat: {mcp}");
    let data = plugin_row(&app, "data").await;
    assert_eq!(data["requiresMet"], json!(true), "{data}");
    let (status, body, _) = send(&app, local("GET", "/api/db")).await;
    assert_eq!(status, StatusCode::OK);
    assert_module_databases(&body.expect("JSON"));
}

/// The sqlite rows this harness's started plugins publish: Data, MCP and Process.
/// Echo stays out (dialect none). Names only — the home path stays off the wire.
fn assert_module_databases(body: &Value) {
    let rows = body["connections"].as_array().expect("connections");
    let mut names: Vec<&str> = rows.iter().map(|c| c["name"].as_str().unwrap()).collect();
    names.sort();
    assert_eq!(names, vec!["swiss-data", "swiss-mcp", "swiss-process"]);
    assert!(rows.iter().all(|c| c["dialect"] == "sqlite"), "{body}");
}
// --- W4: the touchstone plugin (SPEC §host.seats) ---------------------------------------------------------

/// Drive one recorded echo call whose stored body carries the needle: the body must
/// pass the 2 KiB preview line, or the deep scan has nothing to find (SPEC §mcp.calls).
async fn l6_recorded_call_with_needle(app: &axum::Router, needle: &str) {
    let msg = format!("{}{needle}{}", "L".repeat(2600), "T".repeat(400));
    // The MCP endpoint is Streamable HTTP: it negotiates through Accept, so the plain
    // json_body helper's single content type is refused with 406 (SPEC §mcp.endpoint).
    let req = Request::builder()
        .method("POST")
        .uri("/mcp/echo")
        .header(header::HOST, "127.0.0.1:19999")
        .header(
            header::AUTHORIZATION,
            HeaderValue::from_str(&format!("Bearer {TOKEN}")).unwrap(),
        )
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::ACCEPT, "application/json, text/event-stream")
        .body(Body::from(
            serde_json::to_vec(&json!({
                "jsonrpc": "2.0",
                "id": 7,
                "method": "tools/call",
                "params": { "name": "echo", "arguments": { "msg": msg } },
            }))
            .unwrap(),
        ))
        .expect("a request");
    let (status, _body, text) = send(app, req).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    // The answer may arrive as JSON or as an SSE frame; the RECORD is what this helper
    // needs, and the history query below proves it landed.
}

#[tokio::test]
async fn disabling_mcp_keeps_remote_and_jobs_logging_live() {
    // SPEC §host.history (plan D7 / L6): one module's disable may never close another
    // module's log storage. Stopping the mcp plugin unregisters ITS adapter; the remote
    // module's database stays open and answering, and the host-owned run history of
    // jobs keeps both writing and reading.
    let (app, _host, _registry) = full_app_with_remote("l6-mcp-off", json!({})).await;
    l6_recorded_call_with_needle(&app, "L6-MCP-NEEDLE").await;

    // A jobs-produced run records through the host history before the disable.
    let (_, body, _) = send(
        &app,
        json_body(
            "POST",
            "/api/runs",
            json!({ "action": "process.exec", "input": echo_input("l6-job-before") }),
        ),
    )
    .await;
    let run_id = body.expect("JSON")["runId"].as_u64().expect("a runId");
    let view = await_run(&app, run_id).await;
    assert_eq!(view["state"], json!("succeeded"), "{view}");

    let (status, _, text) = send(&app, local("POST", "/api/plugins/mcp/disable")).await;
    assert_eq!(status, StatusCode::OK, "{text}");

    // The cross-module query answers for BOTH owners: mcp is skipped BY NAME (its
    // adapter is gone with the plugin — an honest absence, never a rescan and never an
    // error), while remote scans its live empty store to completion.
    let (status, body, text) = send(
        &app,
        json_body(
            "POST",
            "/api/history/query",
            json!({ "q": "L6-MCP-NEEDLE", "modules": ["mcp", "remote"], "limit": 20 }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let page = body.expect("JSON");
    assert_eq!(page["complete"], json!(true), "remote finished live: {page}");
    assert_eq!(page["errors"], json!([]), "a stopped module is not an error: {page}");
    let skipped = page["skipped"].as_array().cloned().unwrap_or_default();
    assert!(
        skipped.iter().any(|m| m == "mcp"),
        "mcp is named as skipped: {page}"
    );
    assert!(
        !skipped.iter().any(|m| m == "remote"),
        "remote stayed live: {page}"
    );

    // And the jobs history both WRITES and READS after the mcp disable.
    let (_, body, _) = send(
        &app,
        json_body(
            "POST",
            "/api/runs",
            json!({ "action": "process.exec", "input": echo_input("l6-job-after") }),
        ),
    )
    .await;
    let run2 = body.expect("JSON")["runId"].as_u64().expect("a runId");
    let view = await_run(&app, run2).await;
    assert_eq!(view["state"], json!("succeeded"), "{view}");
    assert!(view["output"].as_str().unwrap().contains("l6-job-after"));
    let (status, body, _) = send(&app, local("GET", &format!("/api/runs/{run_id}"))).await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.expect("JSON")["output"]
        .as_str()
        .unwrap()
        .contains("l6-job-before"));
}

#[tokio::test]
async fn disabling_remote_keeps_mcp_logging_live() {
    // The mirror of L6 (SPEC §host.history, plan D7): stopping the remote plugin may
    // never close the mcp module's database — the recorded call stays searchable in
    // full through the cross-module seat.
    let (app, _host, _registry) = full_app_with_remote("l6-remote-off", json!({})).await;
    l6_recorded_call_with_needle(&app, "L6-REMOTE-NEEDLE").await;

    let (status, _, text) = send(&app, local("POST", "/api/plugins/remote/disable")).await;
    assert_eq!(status, StatusCode::OK, "{text}");

    let (status, body, text) = send(
        &app,
        json_body(
            "POST",
            "/api/history/query",
            json!({ "q": "L6-REMOTE-NEEDLE", "modules": ["mcp", "remote"], "limit": 20 }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let page = body.expect("JSON");
    let hits = page["hits"].as_array().cloned().unwrap_or_default();
    assert_eq!(hits.len(), 1, "the mcp body is found in full: {page}");
    assert_eq!(hits[0]["module"], json!("mcp"));
    assert_eq!(page["complete"], json!(true), "{page}");
    assert_eq!(page["errors"], json!([]), "{page}");
    let skipped = page["skipped"].as_array().cloned().unwrap_or_default();
    assert!(
        skipped.iter().any(|m| m == "remote"),
        "remote is named as skipped: {page}"
    );

    // The body endpoint serves the same record bounded, through mcp's still-live store.
    let id = hits[0]["runId"].as_u64().expect("a call id") as i64;
    let (status, body, text) = send(
        &app,
        local("GET", &format!("/api/history/mcp/records/{id}/body?after=0&max=8192")),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let slice = body.expect("JSON");
    assert!(slice["text"].as_str().unwrap().contains("L6-REMOTE-NEEDLE"));
}
