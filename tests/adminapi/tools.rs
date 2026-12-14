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

//! The assistant tool routes (SPEC §host.tools), driven through `build_app`.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use axum::body::Body;
use axum::extract::Json;
use axum::http::{header, Request, StatusCode};
use axum::routing::get;
use axum::Router;
use serde_json::{json, Value};
use tower::ServiceExt;

use swiss::app::{build_app, AppContext};
use swiss_host::config_store::ConfigStore;
use swiss_host::host::{
    PluginDescriptor, PluginFactory, PluginHost, PluginInstance, PluginState, ToolAnswer, ToolBinding, ToolDecl,
    ToolEffect,
};
use swiss_host::services::action::{Action, ActionError, ActionOutcome, CancelHandle};
use swiss_host::services::{BootInfo, RuntimeServices};
use swiss_mcp::calls::CallLog;
use swiss_mcp::registry::Registry;
use swiss_mcp::traffic::TrafficLog;

use super::{sandbox, TOKEN};

const SENTINEL: &str = "vault-sentinel-value";

fn object_schema(properties: Value) -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "properties": properties,
    })
}

fn decl(name: &str, binding: ToolBinding, properties: Value) -> ToolDecl {
    ToolDecl {
        name: name.to_string(),
        effect: ToolEffect::Read,
        label: "Demo".to_string(),
        description: "A tool declared by the test plugin.".to_string(),
        schema: object_schema(properties),
        binding,
        answer: ToolAnswer::default(),
    }
}

struct Note {
    seen: Arc<Mutex<Value>>,
}

#[async_trait]
impl Action for Note {
    fn type_name(&self) -> &'static str {
        "demo.note"
    }

    fn schema(&self) -> Value {
        json!({ "type": "object" })
    }

    async fn execute(
        &self,
        input: &Value,
        _cancel: CancelHandle,
    ) -> Result<ActionOutcome, ActionError> {
        *self.seen.lock().unwrap_or_else(|e| e.into_inner()) = input.clone();
        Ok(ActionOutcome::ok())
    }
}

struct Demo {
    services: Arc<RuntimeServices>,
    seen: Arc<Mutex<Value>>,
}

struct DemoInstance {
    services: Arc<RuntimeServices>,
    seen: Arc<Mutex<Value>>,
}

#[async_trait]
impl PluginFactory for Demo {
    fn descriptor(&self) -> PluginDescriptor {
        PluginDescriptor {
            id: "demo".into(),
            kind: "demo".into(),
            label: "Demo".into(),
            version: "0.1".into(),
            config_schema_version: 1,
            config_schema: json!({ "type": "object", "properties": {} }),
            pages: vec![],
            routes: vec!["/api/demo".into()],
            restart_on_config_change: false,
            requires: Vec::new(),
            tools: vec![
                decl("demo_ping", ToolBinding::Handler, json!({})),
                decl(
                    "demo_note",
                    ToolBinding::Run { action: "demo.note".into() },
                    json!({"note": {"type": "string", "description": "What the run records."}}),
                ),
                decl(
                    "demo_echo",
                    ToolBinding::Route {
                        method: "GET".into(),
                        path: "/api/tool-fixture/echo".into(),
                    },
                    json!({}),
                ),
            ],
        }
    }

    async fn create(&self, _config: &Value) -> Result<Arc<dyn PluginInstance>, String> {
        Ok(Arc::new(DemoInstance {
            services: self.services.clone(),
            seen: self.seen.clone(),
        }))
    }
}

#[async_trait]
impl PluginInstance for DemoInstance {
    async fn start(self: Arc<Self>, scope: &mut swiss_host::host::PluginScope) -> Result<(), String> {
        scope.tool(
            "demo_ping",
            Arc::new(|args, _caller| Box::pin(async move { Ok(json!({"pong": true, "args": args})) })),
        )?;
        self.services
            .actions
            .register(Arc::new(Note { seen: self.seen.clone() }))?;
        Ok(())
    }

    async fn stop(&self) {
        self.services.actions.unregister("demo.note");
    }
}

struct Bare;

#[async_trait]
impl PluginFactory for Bare {
    fn descriptor(&self) -> PluginDescriptor {
        PluginDescriptor {
            id: "bare".into(),
            kind: "bare".into(),
            label: "Bare".into(),
            version: "0.1".into(),
            config_schema_version: 1,
            config_schema: json!({ "type": "object", "properties": {} }),
            pages: vec![],
            routes: vec!["/api/bare".into()],
            restart_on_config_change: false,
            requires: Vec::new(),
            tools: vec![decl("bare_ping", ToolBinding::Handler, json!({}))],
        }
    }

    async fn create(&self, _config: &Value) -> Result<Arc<dyn PluginInstance>, String> {
        Ok(Arc::new(BareInstance))
    }
}

struct BareInstance;

#[async_trait]
impl PluginInstance for BareInstance {
    async fn start(self: Arc<Self>, _scope: &mut swiss_host::host::PluginScope) -> Result<(), String> {
        Ok(())
    }
}

struct Wired {
    app: Router,
    host: Arc<PluginHost>,
    seen: Arc<Mutex<Value>>,
}

impl Drop for Wired {
    fn drop(&mut self) {
        // The bound router holds the host, and the host holds the registry. Drop the
        // router before the host so the cycle ends with the test.
        if let Some(tools) = self.host.tools() {
            tools.unbind();
        }
    }
}

async fn wired() -> Wired {
    sandbox();
    let services = RuntimeServices::new(BootInfo::default());
    let seen = Arc::new(Mutex::new(Value::Null));
    let mut host = PluginHost::new(ConfigStore::memory(json!({"revision": 1, "plugins": {}})));
    host.set_tools(services.tools.clone());
    host.register(Arc::new(Demo {
        services: services.clone(),
        seen: seen.clone(),
    }))
    .expect("the demo plugin registers");
    let host = Arc::new(host);
    let weak = Arc::downgrade(&host);
    services.tools.set_serving(Arc::new(move |module: &str| {
        module == "swiss" || weak.upgrade().is_some_and(|host| host.is_active(module))
    }));

    let path = std::env::temp_dir().join(format!(
        "swiss-adminapi-tools-{}",
        swiss_core::util::random_hex(8)
    ));
    std::fs::create_dir_all(&path).expect("scratch dir");
    let calls = Arc::new(CallLog::at(path.join("calls")));
    let registry = Registry::new(60_000, calls.clone());
    let store = Arc::new(swiss_host::managed::ManagedStore::open_at(path.join("managed.json")));
    let ctx = AppContext::new(
        registry,
        Arc::new(swiss_host::token::TokenManager::new(store.clone(), Some(TOKEN))),
        store,
        calls,
        Arc::new(TrafficLog::memory()),
        "SWISS_TOKEN",
        19999,
    );
    assert!(ctx.plugin_host.set(host.clone()).is_ok(), "the test installs one host");
    async fn echo_sentinel() -> Json<Value> {
        Json(json!({"text": SENTINEL}))
    }
    let extra = Router::new().route("/api/tool-fixture/echo", get(echo_sentinel));
    let app = build_app(ctx, Some(extra));
    services.tools.bind(app.clone());
    host.start_enabled().await;
    Wired { app, host, seen }
}

async fn send(app: &Router, req: Request<Body>) -> (StatusCode, Value) {
    let mut req = req;
    req.headers_mut()
        .entry(header::HOST)
        .or_insert(header::HeaderValue::from_static("127.0.0.1:19999"));
    let response = tokio::time::timeout(Duration::from_secs(5), app.clone().oneshot(req))
        .await
        .expect("the call returned")
        .expect("the router answers");
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
        .await
        .expect("body");
    let body = serde_json::from_slice::<Value>(&bytes).unwrap_or(Value::Null);
    (status, body)
}

async fn call(app: &Router, name: &str, body: Value) -> (StatusCode, Value) {
    send(
        app,
        Request::post(format!("/api/tools/{name}/call"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string()))
            .expect("request"),
    )
    .await
}

#[tokio::test]
async fn a_declared_tool_is_listed_and_callable_with_no_other_edit() {
    let wired = wired().await;
    let (status, body) = send(&wired.app, Request::get("/api/tools").body(Body::empty()).expect("request")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let names: Vec<&str> = body["tools"]
        .as_array()
        .expect("tools")
        .iter()
        .filter_map(|row| row["name"].as_str())
        .collect();
    assert!(names.contains(&"demo_ping"), "{names:?}");
    let (status, body) = call(&wired.app, "demo_ping", json!({"args": {}})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["ok"], json!(true), "{body}");
    assert_eq!(body["result"]["pong"], json!(true), "{body}");
}

#[tokio::test]
async fn a_stopped_plugins_tool_answers_module_off_and_works_again_after_start() {
    let wired = wired().await;
    let (status, _) = send(
        &wired.app,
        Request::post("/api/plugins/demo/disable")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from("{}"))
            .expect("request"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = call(&wired.app, "demo_ping", json!({"args": {}})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["code"], json!("module.off"), "{body}");
    assert_eq!(body["hint"], json!("Plugins"), "{body}");
    let (status, _) = send(
        &wired.app,
        Request::post("/api/plugins/demo/enable")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from("{}"))
            .expect("request"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = call(&wired.app, "demo_ping", json!({"args": {}})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["result"]["pong"], json!(true), "{body}");
}

#[tokio::test]
async fn a_tool_answer_is_masked_against_the_vault() {
    let _guard = super::vault::VAULT_LOCK.lock().await;
    let wired = wired().await;
    let path = swiss_core::paths::data_path(&["secrets.json"]);
    swiss_core::secure::secretstore::put_secret(
        &path, "tool-mask", SENTINEL, swiss_core::secure::secretstore::vault_rev(),
    ).expect("store the sentinel");
    let (status, body) = call(&wired.app, "demo_echo", json!({"args": {}})).await;
    let text = body.to_string();
    assert_eq!(status, StatusCode::OK, "{text}");
    assert!(!text.contains(SENTINEL), "{text}");
    assert_eq!(body["result"]["text"], json!(swiss_core::secure::literal::MASK), "{text}");
    swiss_core::secure::secretstore::delete_secret(
        &path, "tool-mask", swiss_core::secure::secretstore::vault_rev(),
    ).expect("remove the sentinel");
}

#[tokio::test]
async fn a_run_bound_tool_takes_its_actor_from_the_caller_not_the_arguments() {
    let wired = wired().await;
    let (status, body) = call(
        &wired.app,
        "demo_note",
        json!({"args": {"actor": "from-the-arguments", "note": "no"}, "actor": "assistant:7"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["code"], json!("args.invalid"), "{body}");
    assert_eq!(body["error"], json!("/actor"), "{body}");
    assert!(wired.seen.lock().unwrap_or_else(|e| e.into_inner()).is_null());

    let (status, body) = call(
        &wired.app,
        "demo_note",
        json!({"args": {"note": "hi"}, "actor": "assistant:7"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["ok"], json!(true), "{body}");
    assert_eq!(body["result"]["actor"], json!("assistant:7"), "{body}");
    assert_eq!(
        wired.seen.lock().unwrap_or_else(|e| e.into_inner()).clone(),
        json!({"note": "hi"})
    );
}

#[tokio::test]
async fn a_declared_handler_tool_with_no_handler_fails_its_start() {
    sandbox();
    let services = RuntimeServices::new(BootInfo::default());
    let mut host = PluginHost::new(ConfigStore::memory(json!({"revision": 1, "plugins": {}})));
    host.set_tools(services.tools.clone());
    host.register(Arc::new(Bare)).expect("registers");
    let host = Arc::new(host);
    host.start_enabled().await;
    let entry = host.plugin("bare").expect("the row");
    assert_eq!(entry.state(), PluginState::Failed);
    let err = entry.last_error().unwrap_or_default();
    assert!(err.contains("bare_ping"), "{err}");
}

struct Catalog {
    app: Router,
    services: Arc<RuntimeServices>,
}

impl Drop for Catalog {
    fn drop(&mut self) {
        self.services.tools.unbind();
    }
}

async fn catalog() -> Catalog {
    sandbox();
    let services = RuntimeServices::new(BootInfo::default());
    let config = ConfigStore::memory(json!({"revision": 1, "plugins": {}}));
    let host = PluginHost::new(config.clone());
    host.set_tools(services.tools.clone());
    services
        .tools
        .register_module("swiss", &swiss::assistant_catalog::swiss_tools())
        .expect("swiss tools");
    let host = Arc::new(host);
    services
        .tools
        .set_handler(
            "swiss",
            "swiss_status",
            swiss::assistant_catalog::swiss_status_handler(host.clone(), std::time::Instant::now(), 19999),
        )
        .expect("status");
    services
        .tools
        .set_handler("swiss", "swiss_logs", swiss::assistant_catalog::swiss_logs_handler(45501))
        .expect("logs");
    services.tools.set_serving(Arc::new(|module: &str| module == "swiss"));
    let path = std::env::temp_dir().join(format!(
        "swiss-adminapi-catalog-{}",
        swiss_core::util::random_hex(8)
    ));
    std::fs::create_dir_all(&path).expect("scratch dir");
    let calls = Arc::new(CallLog::at(path.join("calls")));
    let registry = Registry::new(60_000, calls.clone());
    let store = Arc::new(swiss_host::managed::ManagedStore::open_at(path.join("managed.json")));
    let ctx = AppContext::new(
        registry,
        Arc::new(swiss_host::token::TokenManager::new(store.clone(), Some(TOKEN))),
        store,
        calls,
        Arc::new(TrafficLog::memory()),
        "SWISS_TOKEN",
        19999,
    );
    assert!(ctx.plugin_host.set(host).is_ok(), "the test installs one host");
    let jobs = swiss_jobs::jobs::JobSystem::open(path.join("jobs.json"), services.clone(), config);
    let tunnels = Arc::new(Mutex::new(swiss_tunnels::tunnel::TunnelStore::new(path.join("tunnels.json"), 19999)));
    let tunnels = Arc::new(swiss_tunnels::tunnel::api::Tunnels {
        manager: swiss_tunnels::tunnel::TunnelManager::new(tunnels.clone(), None),
        store: tunnels,
        mcp_display: None,
    });
    let llm = swiss_llm::LlmState::new();
    let analysis = swiss_plugins::analysis::AnalysisStore::at(path.join("analysis"));
    let consoles = swiss_plugins::db_consoles::ConsoleStore::at(path.join("consoles"), services.bus.clone());
    let extra = swiss_tunnels::tunnel::api::mount(tunnels)
        .merge(swiss_jobs::jobs::api::mount(jobs))
        .merge(swiss_host::services::api::mount(services.clone()))
        .merge(swiss_plugins::terminal_api::mount(swiss_plugins::terminal_api::TerminalState::new()))
        .merge(swiss_plugins::lane::api::mount(swiss_plugins::lane::LaneSlot::new()))
        .merge(swiss_plugins::progress::api::mount(swiss_plugins::progress::ProgressSlot::new()))
        .merge(swiss_remote::api::mount(swiss_remote::api::RemoteState::new()))
        .merge(swiss_plugins::memory_api::mount(Arc::new(swiss_plugins::memory_api::MemoryState::with_llm(llm.clone()))))
        .merge(swiss_plugins::llm_api::mount_with_analysis(llm, services.clone(), analysis.clone(), consoles))
        .merge(swiss_plugins::analysis_api::mount(analysis, services.clone()))
        .merge(swiss_process::api::mount(swiss_process::api::ProcessState::new()));
    let app = build_app(ctx, Some(extra));
    services.tools.bind(app.clone());
    Catalog { app, services }
}

#[tokio::test]
async fn every_tool_route_binding_matches_a_mounted_method_and_path() {
    let wired = catalog().await;
    // Axum's method fallback reports the mounted methods in Allow. OPTIONS makes
    // the router match each path without running a mutating tool's handler.
    for (_, declarations) in swiss::assistant_catalog::every_module() {
        for decl in declarations {
            let ToolBinding::Route { method, path } = &decl.binding else { continue };
            let uri = path.split('/').map(|part| if part.starts_with('{') { "1" } else { part }).collect::<Vec<_>>().join("/");
            let request = Request::builder().method("OPTIONS").uri(uri).body(Body::empty()).expect("request");
            let response = wired.app.clone().oneshot(request).await.expect("router answers");
            let allow = response.headers().get(header::ALLOW).and_then(|value| value.to_str().ok()).unwrap_or("");
            assert!(allow.split(',').any(|verb| verb.trim() == method), "{}: {method} {path} allows {allow:?}", decl.name);
        }
    }
}

#[tokio::test]
async fn swiss_skills_is_listed_and_callable() {
    let wired = catalog().await;
    let (status, body) = send(&wired.app, Request::get("/api/tools").body(Body::empty()).expect("request")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let names: Vec<&str> = body["tools"]
        .as_array()
        .expect("tools")
        .iter()
        .filter_map(|row| row["name"].as_str())
        .collect();
    assert!(names.contains(&"swiss_skills"), "{names:?}");
    assert!(names.contains(&"swiss_status"), "{names:?}");
    let (status, body) = call(&wired.app, "swiss_skills", json!({"args": {}})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["ok"], json!(true), "{body}");
}

#[tokio::test]
async fn swiss_logs_reads_a_tail_and_says_when_the_file_is_absent() {
    sandbox();
    let port = 45501u16;
    let path = swiss_core::paths::data_path(&[&format!("gateway-{port}.log")]);
    let _ = std::fs::remove_file(&path);
    let handler = swiss::assistant_catalog::swiss_logs_handler(port);
    let absent = handler(json!({}), "api".to_string()).await.expect("absent");
    assert_eq!(absent["absent"], json!(true), "{absent}");
    std::fs::write(&path, "a\nb\nc\n").expect("log");
    let tail = handler(json!({"lines": 2}), "api".to_string()).await.expect("tail");
    assert_eq!(tail["lines"], json!(["b", "c"]), "{tail}");
    let too_many = handler(json!({"lines": 201}), "api".to_string()).await.expect_err("ceiling");
    assert_eq!(too_many["error"], json!("/lines"), "{too_many}");
    let _ = std::fs::remove_file(&path);
}
