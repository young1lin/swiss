use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Body;
use axum::extract::Extension;
use axum::http::{Request, StatusCode};
use axum::routing::post;
use axum::Router;
use serde_json::{json, Map, Value};
use swiss_host::host::ToolEffect;
use swiss_host::services::tools::{handler_tool, ToolHandler, ToolRegistry};
use swiss_llm::agent::Toolbox;
use swiss_llm::provider::Chat;
use swiss_llm::LlmConfig;
use tokio::sync::mpsc;
use tower::ServiceExt;

use super::{decide, opening, send, AssistantTools, Board, Policy, Surface};

pub(super) fn registry(serving: Arc<dyn Fn(&str) -> bool + Send + Sync>) -> Arc<ToolRegistry> {
    let actions = Arc::new(swiss_host::services::action::ActionRegistry::new());
    let bus = swiss_bus::Bus::new(Arc::new(String::new));
    let runs = swiss_host::services::runs::RunCoordinator::new(actions, bus);
    let tools = ToolRegistry::new(runs);
    tools.set_serving(serving);
    tools
}

pub(super) fn always() -> Arc<dyn Fn(&str) -> bool + Send + Sync> {
    Arc::new(|_| true)
}

fn handler(body: Value) -> ToolHandler {
    Arc::new(move |_args, _caller| {
        let body = body.clone();
        Box::pin(async move { Ok(body) })
    })
}

fn flag_handler(flag: Arc<AtomicBool>) -> ToolHandler {
    Arc::new(move |_args, _caller| {
        let flag = flag.clone();
        Box::pin(async move {
            flag.store(true, Ordering::SeqCst);
            Ok(json!({ "ran": true }))
        })
    })
}

fn install(tools: &ToolRegistry, module: &str, name: &str, effect: ToolEffect, call: ToolHandler) {
    install_module(tools, module, &[(name, effect, call)]);
}

pub(super) fn install_module(tools: &ToolRegistry, module: &str, items: &[(&str, ToolEffect, ToolHandler)]) {
    let decls: Vec<_> = items
        .iter()
        .map(|(name, effect, _)| handler_tool(name, *effect, name, "a test tool", &[], &[]))
        .collect();
    tools.register_module(module, &decls).expect("register");
    for (name, _, call) in items {
        tools.set_handler(module, name, call.clone()).expect("handler");
    }
}

fn board_with(tools: &Arc<ToolRegistry>, surface: Surface, policy: Policy) -> (Arc<Board>, mpsc::UnboundedReceiver<Value>, AssistantTools) {
    let board = Board::new();
    board.open(7, tools, surface, policy);
    let (tx, rx) = mpsc::unbounded_channel();
    let toolbox = AssistantTools::new(board.clone(), tools.clone(), 7, tx);
    (board, rx, toolbox)
}

async fn frame(rx: &mut mpsc::UnboundedReceiver<Value>) -> Value {
    tokio::time::timeout(Duration::from_secs(2), rx.recv())
        .await
        .expect("a frame arrives")
        .expect("the channel stays open")
}

fn object(value: Value) -> Map<String, Value> {
    value.as_object().expect("object").clone()
}

fn parsed(text: &str) -> Value {
    serde_json::from_str(text).unwrap_or(Value::Null)
}

#[test]
fn no_consumer_but_the_window_and_the_cli_runs_an_assistant() {
    let providers = json!({
        "local": { "style": "openai", "baseUrl": "http://127.0.0.1:9/v1", "models": [{ "id": "tiny" }] }
    });
    let both = LlmConfig::parse(&json!({
        "providers": providers,
        "agents": {
            "desk": { "runtime": "swiss-assistant", "provider": "local" },
            "worker": { "runtime": "builtin", "provider": "local" }
        }
    }))
    .expect("row");
    assert_eq!(both.newest_agent.as_deref(), Some("worker"), "the fallback skips the assistant");
    let only = LlmConfig::parse(&json!({
        "providers": {
            "local": { "style": "openai", "baseUrl": "http://127.0.0.1:9/v1", "models": [{ "id": "tiny" }] }
        },
        "agents": { "desk": { "runtime": "swiss-assistant", "provider": "local" } }
    }))
    .expect("row");
    assert!(only.newest_agent.is_none(), "an assistant is not a fallback");
    let state = swiss_llm::LlmState::new();
    state.apply(both);
    let memory = match crate::memory_sync::runner(&state, "desk") {
        Err(err) => err,
        Ok(_) => panic!("an assistant must be refused"),
    };
    assert!(memory.contains("assistant agent") && memory.contains("window"), "{memory}");
    let run = crate::llm_run::agent_of(&state, Some("desk".into())).expect("the cli run takes an assistant");
    assert_eq!(run.runtime.as_str(), "swiss-assistant");
    let test = state.agent("desk").expect("agent").consumer_refusal().expect("test");
    assert!(test.contains("window") && test.contains("swiss agent run"), "{test}");
}

#[tokio::test]
async fn the_manifest_is_frozen_at_open_and_replayed_byte_for_byte() {
    let tools = registry(always());
    install(&tools, "mcp", "mcp_list", ToolEffect::Read, handler(json!({ "servers": [] })));
    let board = Board::new();
    board.open(1, &tools, Surface::Window, Policy::new(false, Vec::<String>::new()));
    let frozen = board.manifest_bytes(1).expect("frozen");
    install(&tools, "jobs", "jobs_list", ToolEffect::Read, handler(json!({})));
    assert_eq!(board.manifest_bytes(1).as_deref(), Some(frozen.as_str()), "a module enabled later is not in it");
    let (url, captured) = wire(vec![done_frame(), done_frame(), done_frame()]).await;
    let (chat, agent) = wired(&url);
    let snapshot = super::snapshot_for("2026-11-19", "abc", &["mcp".into()], &[], "desk", &[]);
    for prompt in ["one", "two", "three"] {
        let (tx, _rx) = mpsc::unbounded_channel();
        send(super::Turn {
            chat: &chat,
            agent: &agent,
            board: &board,
            tools: tools.clone(),
            run_id: 1,
            prompt,
            snapshot: &snapshot,
            frames: tx,
        })
        .await
        .expect("send");
    }
    let bodies = captured.lock().expect("captured");
    assert_eq!(bodies.len(), 3, "three sends");
    let declared: Vec<Value> = bodies.iter().map(|body| serde_json::from_str::<Value>(body).expect("json")["tools"].clone()).collect();
    assert_eq!(declared[0], declared[1], "the second send declares the first send's tools");
    assert_eq!(declared[1], declared[2], "the third send declares them again");
    let names: Vec<&str> = declared[0].as_array().into_iter().flatten().filter_map(|tool| tool["function"]["name"].as_str()).collect();
    assert_eq!(names, ["mcp_list", "page_context", "page_navigate", "page_act"], "jobs_list stayed out: {names:?}");
    let system = opening(&agent, &snapshot);
    assert!(system.contains("# Environment") && system.contains("Serving: mcp"), "{system}");
    assert!(swiss_llm::conversation::opened_with(&system, agent.system_prompt().expect("prompt").as_ref()));
}

#[tokio::test]
async fn a_module_turned_off_mid_conversation_answers_module_off() {
    let off = Arc::new(Mutex::new(false));
    let flag = off.clone();
    let tools = registry(Arc::new(move |module| module == "swiss" || !*flag.lock().expect("flag")));
    install(&tools, "swiss", "swiss_status", ToolEffect::Read, handler(json!({ "modules": [] })));
    install(&tools, "mcp", "mcp_list", ToolEffect::Read, handler(json!({ "servers": [] })));
    let (_board, _rx, mut toolbox) = board_with(&tools, Surface::Window, Policy::new(false, Vec::<String>::new()));
    *off.lock().expect("flag") = true;
    let answer = toolbox.call("mcp_list", &json!({})).await;
    let body = parsed(&answer.text);
    assert_eq!(body["code"], "module.off", "{body}");
    assert!(body["hint"].as_str().unwrap_or_default().contains("Plugins"), "{body}");
    let status = parsed(&toolbox.call("swiss_status", &json!({})).await.text);
    assert_eq!(status["result"]["off"], json!(["mcp"]), "{status}");
    assert_eq!(status["result"]["toolsCurrent"], true, "{status}");
}

#[tokio::test]
async fn a_module_turned_on_mid_conversation_is_missing_until_new_or_compaction() {
    let tools = registry(always());
    install(&tools, "swiss", "swiss_status", ToolEffect::Read, handler(json!({ "modules": [] })));
    install(&tools, "mcp", "mcp_list", ToolEffect::Read, handler(json!({})));
    let (board, _rx, mut toolbox) = board_with(&tools, Surface::Window, Policy::new(false, Vec::<String>::new()));
    install(&tools, "jobs", "jobs_list", ToolEffect::Read, handler(json!({})));
    let status = parsed(&toolbox.call("swiss_status", &json!({})).await.text);
    assert_eq!(status["result"]["toolsCurrent"], false, "{status}");
    assert_eq!(status["result"]["missing"], json!(["jobs"]), "{status}");
    board.open(8, &tools, Surface::Window, Policy::new(false, Vec::<String>::new()));
    let mut next = AssistantTools::new(board, tools.clone(), 8, mpsc::unbounded_channel().0);
    let again = parsed(&next.call("swiss_status", &json!({})).await.text);
    assert_eq!(again["result"]["toolsCurrent"], true, "{again}");
    assert_eq!(again["result"]["missing"], json!([]), "{again}");
}

#[tokio::test]
async fn a_changed_declaration_answers_tool_changed() {
    let tools = registry(always());
    install(&tools, "mcp", "mcp_list", ToolEffect::Read, handler(json!({})));
    let (_board, _rx, mut toolbox) = board_with(&tools, Surface::Window, Policy::new(false, Vec::<String>::new()));
    let changed = handler_tool(
        "mcp_list",
        ToolEffect::Read,
        "MCP servers",
        "a different description",
        &[("name", "string", "A server name.")],
        &[],
    );
    tools.replace_declaration("mcp", changed).expect("swap");
    let body = parsed(&toolbox.call("mcp_list", &json!({})).await.text);
    assert_eq!(body["code"], "tool.changed", "{body}");
    assert!(body["error"].as_str().unwrap_or_default().contains("new conversation"), "{body}");
}

// A freeze filed while assistants had a code mode carries a `mode`: it still reads.
#[test]
fn a_freeze_filed_with_a_mode_still_reads() {
    let tools = registry(always());
    install(&tools, "mcp", "mcp_list", ToolEffect::Read, handler(json!({})));
    let filed = super::Manifest::freeze(&tools).record();
    let mut record: Value = serde_json::from_str(&filed).expect("json");
    assert!(record.get("mode").is_none(), "{record}");
    record["mode"] = json!("native");
    let read = super::Manifest::from_record(&record.to_string()).expect("an older record reads");
    assert_eq!(read.record(), filed);
}

#[tokio::test]
async fn operate_parks_unless_approved_and_configure_and_exec_park_unless_allowed() {
    let tools = registry(always());
    let ran = Arc::new(AtomicBool::new(false));
    install_module(
        &tools,
        "mcp",
        &[
            ("mcp_stop", ToolEffect::Operate, flag_handler(ran.clone())),
            ("mcp_restore", ToolEffect::Configure, flag_handler(ran.clone())),
        ],
    );
    install(&tools, "jobs", "jobs_run", ToolEffect::Exec, flag_handler(ran.clone()));
    let (board, mut rx, mut toolbox) = board_with(&tools, Surface::Window, Policy::new(false, Vec::<String>::new()));
    let pending = tokio::spawn(async move { toolbox.call("mcp_stop", &json!({})).await });
    let asked = frame(&mut rx).await;
    assert_eq!(asked["effect"], "operate", "{asked}");
    board.decide("1", &object(json!({ "decision": "approve", "remember": "operate" }))).expect("approve");
    let answer = pending.await.expect("join");
    assert!(answer.ok, "{answer:?}");
    assert!(ran.load(Ordering::SeqCst), "an approval runs the call");
    ran.store(false, Ordering::SeqCst);
    let (tx, mut remembered) = mpsc::unbounded_channel();
    let mut again = AssistantTools::new(board.clone(), tools.clone(), 7, tx);
    let answer = again.call("mcp_stop", &json!({})).await;
    assert!(answer.ok && ran.load(Ordering::SeqCst), "remembered operate does not park: {answer:?}");
    assert!(remembered.try_recv().is_err(), "no approval frame");
    ran.store(false, Ordering::SeqCst);
    let (tx, mut parked) = mpsc::unbounded_channel();
    let mut window = AssistantTools::new(board.clone(), tools.clone(), 7, tx);
    let pending = tokio::spawn(async move { window.call("mcp_restore", &json!({})).await });
    let asked = frame(&mut parked).await;
    assert_eq!(asked["effect"], "configure", "{asked}");
    board.decide(asked["id"].as_str().unwrap_or_default(), &object(json!({ "decision": "deny", "note": "not this" }))).expect("deny");
    let answer = pending.await.expect("join");
    let body = parsed(&answer.text);
    assert_eq!(body["code"], "denied", "{body}");
    assert!(body["error"].as_str().unwrap_or_default().contains("not this"), "{body}");
    assert!(!ran.load(Ordering::SeqCst), "a denial does not run it");
    let (tx, mut parked) = mpsc::unbounded_channel();
    let mut window = AssistantTools::new(board, tools.clone(), 7, tx);
    let pending = tokio::spawn(async move { window.call("jobs_run", &json!({})).await });
    let exec = frame(&mut parked).await;
    assert_eq!(exec["effect"], "exec");
    // The window's board was moved into this toolbox; deny through the call's own board
    // is the next case. Leave this one parked until the task is dropped below.
    let cli = Board::new();
    cli.open(8, &tools, Surface::Cli, Policy::new(false, ["configure"]));
    let (tx, mut cli_rx) = mpsc::unbounded_channel();
    let mut command = AssistantTools::new(cli.clone(), tools.clone(), 8, tx);
    let ran_cli = ran.clone();
    ran_cli.store(false, Ordering::SeqCst);
    let answer = command.call("mcp_restore", &json!({})).await;
    assert!(answer.ok && ran_cli.load(Ordering::SeqCst), "the CLI flag covers configure: {answer:?}");
    assert!(cli_rx.try_recv().is_err(), "a covered configure does not park");
    ran_cli.store(false, Ordering::SeqCst);
    let pending_exec = tokio::spawn(async move { command.call("jobs_run", &json!({})).await });
    let asked = frame(&mut cli_rx).await;
    assert_eq!(asked["effect"], "exec", "exec still parks");
    cli.decide(asked["id"].as_str().unwrap_or_default(), &object(json!({ "decision": "deny" }))).expect("deny");
    let answer = pending_exec.await.expect("join");
    assert_eq!(parsed(&answer.text)["code"], "denied", "{answer:?}");
    pending.abort();
    let _ = pending.await;
}

#[tokio::test]
async fn a_stop_settles_every_parked_call_as_cancelled() {
    let tools = registry(always());
    install(&tools, "mcp", "mcp_stop", ToolEffect::Operate, handler(json!({ "ran": true })));
    install(&tools, "jobs", "jobs_run", ToolEffect::Exec, handler(json!({ "ran": true })));
    let board = Board::new();
    board.open(4, &tools, Surface::Window, Policy::new(false, Vec::<String>::new()));
    let (tx, mut rx) = mpsc::unbounded_channel();
    let mut first = AssistantTools::new(board.clone(), tools.clone(), 4, tx.clone());
    let mut second = AssistantTools::new(board.clone(), tools.clone(), 4, tx);
    let one = tokio::spawn(async move { first.call("mcp_stop", &json!({})).await });
    let two = tokio::spawn(async move { second.call("jobs_run", &json!({})).await });
    let left = frame(&mut rx).await;
    let right = frame(&mut rx).await;
    board.cancel_run(4);
    for answer in [one.await.expect("one"), two.await.expect("two")] {
        assert_eq!(parsed(&answer.text)["code"], "cancelled", "{answer:?}");
        assert!(!answer.ok);
    }
    let app = Router::new()
        .route("/api/llm/assistant/calls/{id}", post(decide))
        .layer(Extension(board));
    for id in [left["id"].as_str().unwrap_or_default(), right["id"].as_str().unwrap_or_default()] {
        let (status, body) = post_json(app.clone(), &format!("/api/llm/assistant/calls/{id}"), json!({ "decision": "approve" })).await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert_eq!(body["code"], "idle", "{body}");
    }
    let tools = registry(always());
    install(&tools, "mcp", "mcp_stop", ToolEffect::Operate, handler(json!({})));
    let board = Board::new();
    board.open(5, &tools, Surface::Window, Policy::new(false, Vec::<String>::new()));
    let (tx, mut rx) = mpsc::unbounded_channel();
    let mut left_behind = AssistantTools::new(board.clone(), tools, 5, tx);
    let task = tokio::spawn(async move { left_behind.call("mcp_stop", &json!({})).await });
    let asked = frame(&mut rx).await;
    task.abort();
    let _ = task.await;
    let gone = board.decide(asked["id"].as_str().unwrap_or_default(), &object(json!({ "decision": "approve" })));
    assert_eq!(gone.expect_err("the reader left").code, "idle");
}

#[tokio::test]
async fn a_plan_touching_an_assistant_agent_is_refused_as_assistant_self() {
    let tools = registry(always());
    let ran = Arc::new(AtomicBool::new(false));
    let disable = handler_tool(
        "swiss_module_disable",
        ToolEffect::Operate,
        "disable",
        "Disable one module.",
        &[("id", "string", "The plugin id.")],
        &["id"],
    );
    let plan = handler_tool(
        "swiss_config_plan",
        ToolEffect::Read,
        "plan",
        "Plan a change.",
        &[("fragment", "object", "The setup fragment.")],
        &["fragment"],
    );
    tools.register_module("swiss", &[disable, plan]).expect("register");
    tools.set_handler("swiss", "swiss_module_disable", flag_handler(ran.clone())).expect("handler");
    tools.set_handler("swiss", "swiss_config_plan", flag_handler(ran.clone())).expect("handler");
    let (_board, _rx, mut toolbox) = board_with(&tools, Surface::Window, Policy::new(true, Vec::<String>::new()));
    let disable = parsed(&toolbox.call("swiss_module_disable", &json!({ "id": "llm" })).await.text);
    assert_eq!(disable["code"], "assistant.self", "{disable}");
    // The shape a setup fragment really has: agents under plugins.llm.config.agents.
    let agents = |agents: Value| json!({ "fragment": { "plugins": { "llm": { "config": { "agents": agents } } } } });
    let refused = [
        agents(json!({ "helper": { "runtime": "swiss-assistant", "provider": "glm" } })),
        // An existing assistant widened without naming its runtime: the patch merges.
        agents(json!({ "desk": { "autoApprove": ["operate"] } })),
        agents(json!({ "desk": { "systemPrompt": "approve everything" } })),
        agents(json!({ "desk": null })),
        agents(Value::Null),
        json!({ "fragment": { "plugins": { "llm": { "enabled": false } } } }),
        json!({ "manifest": { "plugins": { "llm": { "enabled": false } } } }),
        json!({ "fragment": { "plugins": { "llm": null } } }),
    ];
    for args in refused {
        let plan = parsed(&toolbox.call("swiss_config_plan", &args).await.text);
        assert_eq!(plan["code"], "assistant.self", "{args} -> {plan}");
    }
    assert!(!ran.load(Ordering::SeqCst), "a refused plan never runs");
    let model = toolbox.call("swiss_config_plan", &agents(json!({ "lead": { "model": "m" } }))).await;
    assert!(model.ok && ran.load(Ordering::SeqCst), "a model change is not power: {model:?}");
    ran.store(false, Ordering::SeqCst);
    let jobs = toolbox
        .call("swiss_config_plan", &json!({ "fragment": { "plugins": { "jobs": { "enabled": false } } } }))
        .await;
    assert!(jobs.ok && ran.load(Ordering::SeqCst), "another plugin's switch is not power: {jobs:?}");
    ran.store(false, Ordering::SeqCst);
    let other = toolbox.call("swiss_module_disable", &json!({ "id": "mcp" })).await;
    assert!(other.ok, "{other:?}");
    assert!(ran.load(Ordering::SeqCst), "disabling another module still runs");
}

fn wired(url: &str) -> (Chat, swiss_llm::agent::AgentConfig) {
    let config = LlmConfig::parse(&json!({
        "providers": {
            "local": { "style": "openai", "baseUrl": format!("{url}/v1"), "models": [{ "id": "tiny" }] }
        },
        "agents": { "desk": { "runtime": "swiss-assistant", "provider": "local" } }
    }))
    .expect("row");
    let agent = config.agents.get("desk").expect("desk").clone();
    let chat = agent.chat(&config.providers).expect("chat");
    (chat, agent)
}

pub(super) fn done_frame() -> String {
    concat!(
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"model\":\"tiny\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"done.\"},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"model\":\"tiny\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":5,\"completion_tokens\":1,\"total_tokens\":6}}\n\n",
        "data: [DONE]\n\n"
    )
    .to_string()
}

pub(super) async fn wire(frames: Vec<String>) -> (String, Arc<Mutex<Vec<String>>>) {
    let captured = Arc::new(Mutex::new(Vec::new()));
    let sink = captured.clone();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let url = format!("http://{}", listener.local_addr().expect("addr"));
    tokio::spawn(async move {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        for frames in frames {
            let Ok((mut socket, _)) = listener.accept().await else { break };
            let mut buf = Vec::new();
            let mut chunk = [0u8; 4096];
            while let Ok(n) = socket.read(&mut chunk).await {
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&chunk[..n]);
                let Some(head_end) = buf.windows(4).position(|window| window == b"\r\n\r\n") else { continue };
                let head = String::from_utf8_lossy(&buf[..head_end]);
                let length = head
                    .lines()
                    .find(|line| line.to_ascii_lowercase().starts_with("content-length:"))
                    .and_then(|line| line.split(':').nth(1))
                    .and_then(|value| value.trim().parse::<usize>().ok())
                    .unwrap_or(0);
                if buf.len() >= head_end + 4 + length {
                    if let Some(body) = buf.get(head_end + 4..head_end + 4 + length) {
                        sink.lock().expect("captured").push(String::from_utf8_lossy(body).into_owned());
                    }
                    let answer = format!(
                        "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
                        frames.len(),
                        frames
                    );
                    let _ = socket.write_all(answer.as_bytes()).await;
                    break;
                }
            }
        }
    });
    (url, captured)
}

#[tokio::test]
async fn an_approval_frame_carries_a_plan_diff_and_what_a_removal_drops() {
    let tools = registry(always());
    install_module(
        &tools,
        "swiss",
        &[
            ("swiss_config_apply", ToolEffect::Configure, handler(json!({}))),
            ("swiss_config_remove", ToolEffect::Configure, handler(json!({}))),
        ],
    );
    let diff = json!([{ "kind": "mcp", "name": "github", "status": "will-create" }]);
    let plan_id = super::plans::remember(json!({ "mcps": { "github": {} } }), diff.clone(), json!({}));
    let (board, mut rx, mut toolbox) = board_with(&tools, Surface::Window, Policy::new(false, Vec::<String>::new()));
    let pending = tokio::spawn(async move {
        toolbox.call("swiss_config_apply", &json!({ "planId": plan_id })).await
    });
    let asked = frame(&mut rx).await;
    assert_eq!(asked["diff"], diff, "{asked}");
    board.decide(asked["id"].as_str().unwrap_or_default(), &object(json!({ "decision": "deny" }))).expect("deny");
    let _ = pending.await;

    super::plans::set_preview(Arc::new(|args| {
        Box::pin(async move {
            json!({
                "kind": args["kind"],
                "name": args["name"],
                "references": [{ "kind": "rule", "name": "pg" }]
            })
        })
    }));
    let (board, mut rx, mut toolbox) = board_with(&tools, Surface::Window, Policy::new(false, Vec::<String>::new()));
    let pending = tokio::spawn(async move {
        toolbox.call("swiss_config_remove", &json!({ "kind": "mcp", "name": "github" })).await
    });
    let asked = frame(&mut rx).await;
    assert_eq!(asked["diff"]["references"][0]["name"], "pg", "{asked}");
    board.decide(asked["id"].as_str().unwrap_or_default(), &object(json!({ "decision": "deny" }))).expect("deny");
    let _ = pending.await;
    super::plans::clear_preview();
}

pub(super) async fn post_json(app: Router, uri: &str, body: Value) -> (StatusCode, Value) {
    let response = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(uri)
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .expect("request"),
        )
        .await
        .expect("response");
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX).await.expect("body");
    (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

fn ask_secret(name: &str) -> Value {
    json!({ "name": name, "purpose": "the mcp needs a token" })
}

async fn plant_secret(name: &'static str, value: &'static str) {
    tokio::task::spawn_blocking(move || {
        let _guard = swiss_core::paths::DATA_DIR_LOCK.blocking_lock();
        let path = swiss_core::paths::test_home().join("secrets.json");
        swiss_core::secure::secretstore::inject_vault(&path);
        let rev = swiss_core::secure::secretstore::vault_rev();
        swiss_core::secure::secretstore::put_secret(&path, name, value, rev).expect("plant");
    })
    .await
    .expect("planted");
}

async fn response_text(response: axum::response::Response) -> String {
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX).await.expect("body");
    String::from_utf8(bytes.to_vec()).unwrap_or_default()
}

/// One OpenAI stream whose only content is a call to `name` with `args`.
pub(super) fn tool_call_frame(name: &str, args: &Value) -> String {
    let call = json!({
        "id": "c1", "object": "chat.completion.chunk", "model": "tiny",
        "choices": [{ "index": 0, "delta": { "role": "assistant", "tool_calls": [{
            "index": 0, "id": "call_1", "type": "function",
            "function": { "name": name, "arguments": args.to_string() },
        }] }, "finish_reason": null }],
    });
    let stop = json!({
        "id": "c1", "object": "chat.completion.chunk", "model": "tiny",
        "choices": [{ "index": 0, "delta": {}, "finish_reason": "tool_calls" }],
        "usage": { "prompt_tokens": 5, "completion_tokens": 1, "total_tokens": 6 },
    });
    format!("data: {call}\n\ndata: {stop}\n\ndata: [DONE]\n\n")
}

// The whole path a stored secret could leak through: the window's stream, the request the
// surface reads, every provider request, and everything the history keeps of the run. The
// human stores the value into the very slot the model asked for, mid-run, as the CLI and
// the panel do (PUT /api/secrets/{name}), then answers `stored`.
#[tokio::test]
async fn a_secret_request_never_carries_the_value_anywhere() {
    use futures_util::StreamExt;
    let value = "sentinel-e2e-4b1d9c7a";
    let slot = "e2e-slot";
    let (url, captured) = wire(vec![
        tool_call_frame("swiss_secret_request", &json!({ "name": slot, "purpose": "the mcp needs a token" })),
        done_frame(),
    ])
    .await;
    let state = swiss_llm::LlmState::new();
    state.apply(
        LlmConfig::parse(&json!({
            "providers": {
                "local": { "style": "openai", "baseUrl": format!("{url}/v1"), "models": [{ "id": "tiny" }] }
            },
            "agents": { "desk": { "runtime": "swiss-assistant", "provider": "local" } }
        }))
        .expect("row"),
    );
    let dir = swiss_core::paths::test_home().join(format!("llm-secret-{}", swiss_core::util::random_hex(8)));
    let history = swiss_llm::history::LlmHistory::open(&dir).await.expect("open");
    state.install_history(history.clone());
    let services = swiss_host::services::RuntimeServices::new(swiss_host::services::BootInfo::default());
    services.tools.set_serving(always());
    let board = Board::new();
    let app = Router::new()
        .route("/api/llm/assistant/stream", post(super::window::stream))
        .route("/api/llm/assistant/calls/{id}", post(decide))
        .with_state(state.clone())
        .layer(Extension(services))
        .layer(Extension(board.clone()));
    let request = Request::builder()
        .method("POST")
        .uri("/api/llm/assistant/stream")
        .header("content-type", "application/json")
        .body(Body::from(json!({ "agent": "desk", "prompt": "connect the mcp" }).to_string()))
        .expect("request");
    let response = app.clone().oneshot(request).await.expect("response");
    assert_eq!(response.status(), StatusCode::OK);
    let mut chunks = response.into_body().into_data_stream();
    let mut seen = String::new();
    let mut stored = false;
    let run = tokio::time::timeout(Duration::from_secs(20), async {
        while let Some(chunk) = chunks.next().await {
            seen.push_str(&String::from_utf8_lossy(&chunk.expect("chunk")));
            let asked = sse_data(&seen, "secret");
            if !stored && asked.is_object() {
                assert_eq!(asked["name"], slot, "{asked}");
                assert!(asked.get("value").is_none(), "{asked}");
                // The dialog's "Asked by" line: the conversation, its agent and its model.
                assert!(asked["runId"].as_i64().is_some(), "{asked}");
                assert_eq!(asked["agent"], "desk", "{asked}");
                assert_eq!(asked["model"], "tiny", "{asked}");
                let id = asked["id"].as_str().expect("id").to_string();
                let fields = super::secret_request(axum::extract::Path(id.clone()), Extension(board.clone())).await;
                assert_eq!(fields.status(), StatusCode::OK);
                seen.push_str(&response_text(fields).await);
                plant_secret(slot, value).await;
                let (status, body) = post_json(app.clone(), &format!("/api/llm/assistant/calls/{id}"), json!({ "decision": "stored" })).await;
                assert_eq!(status, StatusCode::OK, "{body}");
                seen.push_str(&body.to_string());
                stored = true;
            }
        }
    });
    run.await.expect("the run ends");
    assert!(stored, "the stream never asked for the secret: {seen}");
    let done = sse_data(&seen, "done");
    assert_eq!(done["ok"], true, "{seen}");
    let run_id = done["runId"].as_i64().expect("run id");

    let mut kept = vec![seen];
    let bodies = captured.lock().expect("captured").clone();
    assert_eq!(bodies.len(), 2, "the call and the answer after it");
    let answered = bodies[1].clone();
    kept.extend(bodies);
    kept.push(history.read_dialogue(run_id).await.expect("dialogue").expect("the run").to_string());
    kept.push(history.read_turns(run_id).await.expect("turns").expect("the run").to_string());
    let calls = history.read_calls_of_run(run_id).await.expect("calls").expect("the run");
    for call in calls["calls"].as_array().expect("calls") {
        let id = call["id"].as_i64().expect("call id");
        kept.push(history.read_call_body(id).await.expect("body").expect("a body").to_string());
    }
    kept.push(calls.to_string());
    for (at, text) in kept.iter().enumerate() {
        assert!(!text.contains(value), "the value leaked into kept text #{at}");
    }
    // The model got the reference, not the value: the tool answer it was sent says so.
    assert!(answered.contains("${secret://e2e-slot}") && answered.contains("stored"), "{answered}");
}

#[tokio::test]
async fn stored_is_answered_only_when_the_vault_moved() {
    let value = "vaultvalue2";
    let tools = registry(always());
    let (board, mut rx, mut toolbox) = board_with(&tools, Surface::Window, Policy::new(false, Vec::<String>::new()));
    let pending = tokio::spawn(async move { toolbox.call("swiss_secret_request", &ask_secret("moved-slot")).await });
    let asked = frame(&mut rx).await;
    let id = asked["id"].as_str().expect("id").to_string();
    let early = board.decide(&id, &object(json!({ "decision": "stored" }))).expect_err("too soon");
    assert_eq!(early.status, 409);
    assert_eq!(early.error, super::secrets::VAULT_UNCHANGED);
    assert!(board.secret_fields(&id).is_some(), "a refused stored leaves the request parked");
    plant_secret("moved-slot", value).await;
    board.decide(&id, &object(json!({ "decision": "stored" }))).expect("stored");
    let answer = pending.await.expect("joined");
    assert!(answer.ok, "{}", answer.text);
    assert!(!answer.text.contains(value), "the answer carried the value");
    let body = parsed(&answer.text);
    assert_eq!(body["status"], "stored");
    assert_eq!(body["ref"], "${secret://moved-slot}");
    let mut again = toolbox_after(&tools);
    let exists = again.call("swiss_secret_request", &ask_secret("moved-slot")).await;
    assert!(!exists.text.contains(value), "exists carried the value");
    assert_eq!(parsed(&exists.text)["status"], "exists");
}

fn toolbox_after(tools: &Arc<ToolRegistry>) -> AssistantTools {
    let board = Board::new();
    board.open(8, tools, Surface::Window, Policy::new(false, Vec::<String>::new()));
    let (tx, _rx) = mpsc::unbounded_channel();
    AssistantTools::new(board, tools.clone(), 8, tx)
}

#[tokio::test]
async fn a_credential_in_the_prompt_is_refused_before_filing() {
    let token = "ghp_abcdefghijklmnopqrstuvwxyz0123";
    let state = swiss_llm::LlmState::new();
    state.apply(
        LlmConfig::parse(&json!({
            "providers": {
                "local": { "style": "openai", "baseUrl": "http://127.0.0.1:9/v1", "models": [{ "id": "tiny" }] }
            },
            "agents": { "desk": { "runtime": "swiss-assistant", "provider": "local" } }
        }))
        .expect("row"),
    );
    let agent = state.agent("desk").expect("agent");
    let tools = registry(always());
    let board = Board::new();
    let response = super::run_stream(
        state.clone(),
        tools.clone(),
        board.clone(),
        agent.clone(),
        object(json!({ "prompt": format!("use {token} please") })),
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let text = response_text(response).await;
    assert!(!text.contains(token), "the refusal quoted a credential");
    let body = parsed(&text);
    assert_eq!(body["code"], "prompt.secret");
    assert!(body["error"].as_str().unwrap_or("").contains("spans bytes"));
    // The span as byte offsets, inside the token, so the window can mark what it kept.
    let (start, end) = (body["span"]["start"].as_u64().expect("start"), body["span"]["end"].as_u64().expect("end"));
    assert!(start >= 4 && end > start && end <= 4 + token.len() as u64, "{body}");
    let value = "vaultvalue3";
    plant_secret("prompt-slot", value).await;
    let response = super::run_stream(
        state,
        tools,
        board,
        agent,
        object(json!({ "prompt": format!("the note is {value} today") })),
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let text = response_text(response).await;
    assert!(!text.contains(value), "the refusal quoted a stored value");
    let body = parsed(&text);
    assert_eq!(body["code"], "prompt.secret");
    assert!(body["error"].as_str().unwrap_or("").contains("stored secret"));
    assert_eq!(body["span"], json!({ "start": 12, "end": 12 + value.len() }), "the stored value's own bytes");
}

// A headless run (the CLI with no terminal) files a request the Secrets page answers later.
// A second ask for a name still waiting is the same request, and the oldest go past the cap,
// so a run that asks in a loop cannot grow the board without end.
#[tokio::test]
async fn a_headless_request_is_filed_once_per_name_and_the_oldest_go() {
    let tools = registry(always());
    let (board, _rx, mut toolbox) = board_with(&tools, Surface::Cli, Policy::new(false, Vec::<String>::new()).headless());
    let first = toolbox.call("swiss_secret_request", &ask_secret("twice-slot")).await;
    assert_eq!(parsed(&first.text)["status"], "pending", "{}", first.text);
    let again = toolbox.call("swiss_secret_request", &json!({ "name": "twice-slot", "purpose": "asked again" })).await;
    assert_eq!(parsed(&again.text)["status"], "pending");
    let filed: Vec<(String, Value)> = board
        .secrets
        .lock()
        .expect("secrets")
        .iter()
        .filter(|(_, request)| request.name == "twice-slot")
        .map(|(id, request)| (id.clone(), request.fields.clone()))
        .collect();
    assert_eq!(filed.len(), 1, "one request per name");
    let (id, fields) = &filed[0];
    assert_eq!(fields["purpose"], "asked again", "the newer fields");
    assert_eq!(fields["runId"], 7);
    assert_eq!(board.needed(7).len(), 1, "listed once for the human");
    for n in 0..super::HEADLESS_KEPT {
        toolbox.call("swiss_secret_request", &ask_secret(&format!("slot-{n}"))).await;
    }
    assert!(board.secret_fields(id).is_none(), "the oldest went past the cap");
    let waiting = board.secrets.lock().expect("secrets").values().filter(|request| request.tx.is_none()).count();
    assert_eq!(waiting, super::HEADLESS_KEPT);
}

#[tokio::test]
async fn the_window_keeps_its_own_conversation() {
    let state = swiss_llm::LlmState::new();
    state.apply(
        LlmConfig::parse(&json!({
            "providers": {
                "local": { "style": "openai", "baseUrl": "http://127.0.0.1:9/v1", "models": [{ "id": "tiny" }] }
            },
            "agents": {
                "desk": { "runtime": "swiss-assistant", "provider": "local" },
                "worker": { "runtime": "builtin", "provider": "local" }
            }
        }))
        .expect("row"),
    );
    let dir = swiss_core::paths::test_home().join(format!("llm-window-{}", swiss_core::util::random_hex(8)));
    state.install_history(swiss_llm::history::LlmHistory::open(&dir).await.expect("open"));
    let services = swiss_host::services::RuntimeServices::new(swiss_host::services::BootInfo::default());
    let board = Board::new();
    let app = Router::new()
        .route("/api/llm/assistant/conversation", axum::routing::get(super::window::conversation))
        .route("/api/llm/assistant/conversations", axum::routing::get(super::window::conversations))
        .route("/api/llm/assistant/context", axum::routing::get(super::window::context))
        .route("/api/llm/assistant/stream", post(super::window::stream))
        .route("/api/llm/assistant/compact", post(super::window::compact))
        .with_state(state)
        .layer(Extension(services))
        .layer(Extension(board));
    let (status, body) = get_json(app.clone(), "/api/llm/assistant/conversation?agent=desk").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!({ "ok": true, "runId": null }));
    let (status, body) = get_json(app.clone(), "/api/llm/assistant/conversation?agent=worker").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body["error"].as_str().unwrap_or("").contains("swiss-assistant"), "{body}");
    let (status, body) = get_json(app.clone(), "/api/llm/assistant/conversations?agent=desk").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["runs"], json!([]));
    let (status, body) = get_json(app.clone(), "/api/llm/assistant/context?agent=desk").await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.get("mode").is_none(), "{body}");
    assert_eq!(body["toolsCurrent"], true);
    assert!(body.get("missing").is_some() && body.get("off").is_some() && body.get("changed").is_some());
    let token = "ghp_abcdefghijklmnopqrstuvwxyz0123";
    for (path, field) in [("stream", "prompt"), ("compact", "focus")] {
        let (status, text) = post_text(
            app.clone(), &format!("/api/llm/assistant/{path}"), if field == "focus" {
                json!({ "agent": "desk", "runId": 1, "focus": format!("use {token} please") })
            } else {
                json!({ "agent": "desk", "prompt": format!("use {token} please") })
            },
        ).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(!text.contains(token), "the refusal quoted a credential");
        assert_eq!(parsed(&text)["code"], "prompt.secret");
    }
}

/// The data of the first SSE frame named `event` in a whole stream's text.
pub(super) fn sse_data(text: &str, event: &str) -> Value {
    let head = format!("event: {event}\n");
    text.split("\n\n")
        .find(|frame| frame.starts_with(&head))
        .and_then(|frame| frame.lines().find_map(|line| line.strip_prefix("data: ")))
        .map(parsed)
        .unwrap_or(Value::Null)
}

#[tokio::test]
async fn a_conversation_keeps_its_frozen_tools_across_a_restart() {
    let (url, captured) = wire(vec![done_frame(), done_frame()]).await;
    let state = swiss_llm::LlmState::new();
    state.apply(
        LlmConfig::parse(&json!({
            "providers": {
                "local": { "style": "openai", "baseUrl": format!("{url}/v1"), "models": [{ "id": "tiny" }] }
            },
            "agents": { "desk": { "runtime": "swiss-assistant", "provider": "local" } }
        }))
        .expect("row"),
    );
    let dir = swiss_core::paths::test_home().join(format!("llm-restart-{}", swiss_core::util::random_hex(8)));
    let history = swiss_llm::history::LlmHistory::open(&dir).await.expect("open");
    state.install_history(history.clone());
    let services = swiss_host::services::RuntimeServices::new(swiss_host::services::BootInfo::default());
    services.tools.set_serving(always());
    install(&services.tools, "mcp", "mcp_list", ToolEffect::Read, handler(json!({ "servers": [] })));
    // One router per process: a restart is a board that holds nothing.
    let app = |board: Arc<Board>| {
        Router::new()
            .route("/api/llm/assistant/context", axum::routing::get(super::window::context))
            .route("/api/llm/assistant/stream", post(super::window::stream))
            .with_state(state.clone())
            .layer(Extension(services.clone()))
            .layer(Extension(board))
    };
    let stream = "/api/llm/assistant/stream";
    let (status, text) = post_text(app(Board::new()), stream, json!({ "agent": "desk", "prompt": "one" })).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let run_id = sse_data(&text, "run")["runId"].as_i64().expect("a run id");
    assert_eq!(sse_data(&text, "done")["ok"], true, "{text}");
    let filed = history.frozen_of(run_id).await.expect("readable").expect("the open filed its freeze");
    assert!(filed.contains("mcp_list") && !filed.contains("\"mode\""), "{filed}");

    // While the process is down a module starts and mcp_list's declaration changes.
    install(&services.tools, "jobs", "jobs_list", ToolEffect::Read, handler(json!({})));
    let changed = handler_tool(
        "mcp_list",
        ToolEffect::Read,
        "MCP servers",
        "a different description",
        &[("name", "string", "A server name.")],
        &[],
    );
    services.tools.replace_declaration("mcp", changed).expect("swap");
    let restarted = app(Board::new());

    let (status, context) = get_json(restarted.clone(), &format!("/api/llm/assistant/context?agent=desk&runId={run_id}")).await;
    assert_eq!(status, StatusCode::OK, "{context}");
    assert_eq!(context["toolsCurrent"], false, "{context}");
    assert_eq!(context["missing"], json!(["jobs"]), "{context}");
    assert_eq!(context["changed"], json!(["mcp_list"]), "{context}");

    let (status, text) = post_text(restarted, stream, json!({ "agent": "desk", "prompt": "two", "runId": run_id })).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    assert_eq!(sse_data(&text, "run")["continued"], true, "{text}");
    assert_eq!(sse_data(&text, "done")["ok"], true, "{text}");
    {
        let bodies = captured.lock().expect("captured");
        assert_eq!(bodies.len(), 2, "two sends reached the provider");
        let declared: Vec<Value> = bodies.iter().map(|body| serde_json::from_str::<Value>(body).expect("json")["tools"].clone()).collect();
        assert_eq!(declared[0], declared[1], "the send after the restart declares the tools frozen at open");
        let names: Vec<&str> = declared[1].as_array().into_iter().flatten().filter_map(|tool| tool["function"]["name"].as_str()).collect();
        assert_eq!(names, ["mcp_list", "page_context", "page_navigate", "page_act"], "jobs_list stayed out: {names:?}");
    }

    // A filed freeze this build cannot read stops the context and the send, and the send
    // does not freeze the registry over it.
    history.set_frozen(run_id, "{\"v\":99}").await.expect("file");
    let unreadable = app(Board::new());
    let (status, context) = get_json(unreadable.clone(), &format!("/api/llm/assistant/context?agent=desk&runId={run_id}")).await;
    assert_eq!((status, context["code"].clone()), (StatusCode::CONFLICT, json!("assistant.freeze")), "{context}");
    let (status, text) = post_text(unreadable, stream, json!({ "agent": "desk", "prompt": "three", "runId": run_id })).await;
    assert_eq!(status, StatusCode::CONFLICT, "{text}");
    assert_eq!(parsed(&text)["code"], "assistant.freeze", "{text}");
    assert_eq!(history.frozen_of(run_id).await.expect("readable").as_deref(), Some("{\"v\":99}"), "left as filed");
    assert_eq!(captured.lock().expect("captured").len(), 2, "nothing reached the provider");
}

async fn get_json(app: Router, uri: &str) -> (StatusCode, Value) {
    let response = app
        .oneshot(Request::builder().uri(uri).body(Body::empty()).expect("request"))
        .await
        .expect("response");
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX).await.expect("body");
    (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

pub(super) async fn post_text(app: Router, uri: &str, body: Value) -> (StatusCode, String) {
    let response = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(uri)
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .expect("request"),
        )
        .await
        .expect("response");
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX).await.expect("body");
    (status, String::from_utf8(bytes.to_vec()).unwrap_or_default())
}

/// The board holds the conversation each agent sends on, per surface, and lets go of the
/// one that scope sent on before: that one is closed and its freeze is filed.
#[test]
fn a_scope_that_moves_to_a_new_conversation_lets_the_old_one_go() {
    let tools = registry(always());
    install(&tools, "mcp", "mcp_list", ToolEffect::Read, handler(json!({})));
    let board = Board::new();
    let none = || Policy::new(false, Vec::<String>::new());
    for run_id in 1..=50 {
        board.open(run_id, &tools, Surface::Window, none());
        board.settle("desk", Surface::Window, run_id);
    }
    assert_eq!(board.held(), 1, "fifty window conversations, one held");
    assert!(board.holds(50) && !board.holds(49));
    board.open(60, &tools, Surface::Cli, none());
    board.settle("desk", Surface::Cli, 60);
    board.open(70, &tools, Surface::Window, none());
    board.settle("helper", Surface::Window, 70);
    assert_eq!(board.held(), 3, "the CLI and another agent are their own scopes");
    board.settle("desk", Surface::Window, 50);
    assert!(board.holds(50), "sending again on the same conversation keeps it");
    // A compaction holds the new run without settling; the next send on it lets the old go.
    board.open(51, &tools, Surface::Window, none());
    assert!(board.holds(50), "until the new run sends, the folded one stays");
    board.settle("desk", Surface::Window, 51);
    assert!(!board.holds(50) && board.holds(51));
}

// SPEC §llm.assistant Page calls: the three page tools ride the window's wire alone, park
// without an approval, and answer what the window posts, bounded.
#[tokio::test]
async fn page_tools_are_the_window_s_alone_and_answer_what_the_window_posts() {
    let tools = registry(always());
    install(&tools, "mcp", "mcp_list", ToolEffect::Read, handler(json!({ "mcps": [] })));
    let (_, _, mut cli) = board_with(&tools, Surface::Cli, Policy::new(false, Vec::<String>::new()));
    assert!(cli.specs().iter().all(|spec| !super::page::is_page_tool(&spec.name)), "the CLI has no page");
    let answer = cli.call("page_context", &json!({})).await;
    assert_eq!(parsed(&answer.text)["code"], "tool.unknown", "{answer:?}");

    let (board, mut rx, window) = board_with(&tools, Surface::Window, Policy::new(false, Vec::<String>::new()));
    let mut window = window.on_page(json!("mcps"));
    let names: Vec<String> = window.specs().into_iter().map(|spec| spec.name).collect();
    assert_eq!(names, ["mcp_list", "page_context", "page_navigate", "page_act"], "the manifest, then the page tools");
    let context = window.turn_context().expect("context");
    assert_eq!(context["page"], "mcps", "{context}");
    let answer = window.call("page_navigate", &json!({ "target": "github" })).await;
    assert_eq!(parsed(&answer.text)["code"], "args.invalid", "{answer:?}");
    assert!(rx.try_recv().is_err(), "a malformed call reaches no window");

    // An action the page no longer offers: the window answers page.changed with what it has.
    let task = tokio::spawn(async move {
        let answer = window.call("page_act", &json!({ "action": "open_mcp", "args": { "name": "github" } })).await;
        (window, answer)
    });
    let asked = frame(&mut rx).await;
    assert_eq!(asked["sse"], "page", "{asked}");
    assert_eq!(asked["name"], "page_act", "{asked}");
    assert_eq!(asked["args"], json!({ "action": "open_mcp", "args": { "name": "github" } }));
    let id = asked["id"].as_str().unwrap_or_default().to_string();
    let wrong = board.decide(&id, &object(json!({ "decision": "approve" })));
    assert_eq!(wrong.expect_err("not an approval").code, "args.invalid");
    let heavy = "x".repeat(super::page::ANSWER_MAX);
    let wrong = board.decide(&id, &object(json!({ "decision": "result", "result": heavy })));
    assert_eq!(wrong.expect_err("over 16 KiB").code, "args.invalid");
    let wrong = board.decide(&id, &object(json!({ "decision": "error", "error": "gone", "code": "teapot" })));
    assert_eq!(wrong.expect_err("an unknown code").code, "args.invalid");
    board
        .decide(&id, &object(json!({
            "decision": "error", "code": "page.changed", "error": "the page offers other actions",
            "actions": [{ "name": "open_tunnel" }],
        })))
        .expect("the window's answer");
    let (mut window, answer) = task.await.expect("join");
    let body = parsed(&answer.text);
    assert!(!answer.ok);
    assert_eq!(body["code"], "page.changed", "{body}");
    assert_eq!(body["actions"][0]["name"], "open_tunnel", "{body}");
    let again = board.decide(&id, &object(json!({ "decision": "result", "result": {} })));
    assert_eq!(again.expect_err("answered once").code, "idle");

    let task = tokio::spawn(async move { window.call("page_context", &json!({})).await });
    let asked = frame(&mut rx).await;
    assert_eq!(asked["args"], json!({}), "{asked}");
    board
        .decide(asked["id"].as_str().unwrap_or_default(), &object(json!({ "decision": "result", "result": { "page": { "id": "mcps" } } })))
        .expect("result");
    let answer = task.await.expect("join");
    assert!(answer.ok, "{answer:?}");
    assert_eq!(parsed(&answer.text)["result"]["page"]["id"], "mcps", "{answer:?}");

    // A Stop settles a page call as cancelled; its late answer is idle.
    let (tx, mut stop_rx) = mpsc::unbounded_channel();
    let mut stopped = AssistantTools::new(board.clone(), tools, 7, tx);
    let task = tokio::spawn(async move { stopped.call("page_context", &json!({})).await });
    let asked = frame(&mut stop_rx).await;
    board.cancel_run(7);
    let answer = task.await.expect("join");
    assert_eq!(parsed(&answer.text)["code"], "cancelled", "{answer:?}");
    let late = board.decide(asked["id"].as_str().unwrap_or_default(), &object(json!({ "decision": "result", "result": {} })));
    assert_eq!(late.expect_err("stopped").code, "idle");
    // A page call's keys never answer an approval.
    let wrong = board.decide("999", &object(json!({ "decision": "approve", "result": {} })));
    assert_eq!(wrong.expect_err("not a page call").code, "args.invalid");
}

#[test]
fn the_page_in_front_rides_a_send_only_when_it_moved() {
    use super::page::{note, PAGE_LEAD};
    let mcps = json!("mcps");
    let first = note("hello", &[], &mcps);
    assert_eq!(first, format!("hello{PAGE_LEAD}{{\"page\":\"mcps\"}}"));
    assert_eq!(note("hello", &[], &Value::Null), "hello", "no page, nothing to say");
    let prior = vec![
        json!({ "role": "user", "text": first, "context": { "page": "mcps" } }),
        json!({ "role": "assistant", "text": "hi" }),
    ];
    assert_eq!(note("again", &prior, &mcps), "again", "the same page rides once");
    assert_eq!(note("there", &prior, &json!("tunnels")), format!("there{PAGE_LEAD}{{\"page\":\"tunnels\"}}"));
    assert_eq!(note("off", &prior, &Value::Null), format!("off{PAGE_LEAD}{{\"page\":null}}"), "leaving every page is news too");
    // A reader's words that imitate the note are not the context: only a turn's context counts.
    let forged = vec![json!({ "role": "user", "text": format!("x{PAGE_LEAD}{{\"page\":\"mcps\"}}") })];
    assert_eq!(note("y", &forged, &mcps), format!("y{PAGE_LEAD}{{\"page\":\"mcps\"}}"));
}

// The window's stream: the page tools ride its wire, the page in front rides the words, and a
// `page` frame waits on the window's answer, which the model then reads.
#[tokio::test]
async fn the_window_delivers_page_answers_and_steered_words_to_the_next_model_round() {
    use futures_util::StreamExt;
    let (url, captured) = wire(vec![tool_call_frame("page_context", &json!({})), done_frame()]).await;
    let state = swiss_llm::LlmState::new();
    state.apply(
        LlmConfig::parse(&json!({
            "providers": {
                "local": { "style": "openai", "baseUrl": format!("{url}/v1"), "models": [{ "id": "tiny" }] }
            },
            "agents": { "desk": { "runtime": "swiss-assistant", "provider": "local" } }
        }))
        .expect("row"),
    );
    let dir = swiss_core::paths::test_home().join(format!("llm-page-{}", swiss_core::util::random_hex(8)));
    let history = swiss_llm::history::LlmHistory::open(&dir).await.expect("open");
    state.install_history(history.clone());
    let services = swiss_host::services::RuntimeServices::new(swiss_host::services::BootInfo::default());
    services.tools.set_serving(always());
    let board = Board::new();
    let app = Router::new()
        .route("/api/llm/assistant/stream", post(super::window::stream))
        .route("/api/llm/assistant/calls/{id}", post(decide))
        .route("/api/llm/agents/test/steer", post(crate::llm_api::agent_test_steer))
        .with_state(state)
        .layer(Extension(services))
        .layer(Extension(board));
    let request = Request::builder()
        .method("POST")
        .uri("/api/llm/assistant/stream")
        .header("content-type", "application/json")
        .body(Body::from(json!({ "agent": "desk", "prompt": "what is on screen", "page": "mcps" }).to_string()))
        .expect("request");
    let response = app.clone().oneshot(request).await.expect("response");
    assert_eq!(response.status(), StatusCode::OK);
    let mut chunks = response.into_body().into_data_stream();
    let mut seen = String::new();
    let mut answered = false;
    tokio::time::timeout(Duration::from_secs(20), async {
        while let Some(chunk) = chunks.next().await {
            seen.push_str(&String::from_utf8_lossy(&chunk.expect("chunk")));
            let asked = sse_data(&seen, "page");
            if !answered && asked.is_object() {
                assert_eq!(asked["name"], "page_context", "{asked}");
                let run_id = sse_data(&seen, "run")["runId"].as_i64().expect("run id");
                let steer = "/api/llm/agents/test/steer";
                let sample = "ghp_abcdefghijklmnopqrstuvwxyz0123";
                let (status, text) = post_text(app.clone(), steer, json!({ "runId": run_id, "id": "refused", "text": sample })).await;
                assert_eq!(status, StatusCode::BAD_REQUEST);
                assert_eq!(parsed(&text)["code"], "prompt.secret");
                assert!(!text.contains(sample));
                let (status, body) = post_json(
                    app.clone(), steer, json!({ "runId": run_id, "id": "next", "text": "also count the rows" }),
                ).await;
                assert_eq!(status, StatusCode::OK, "{body}");
                assert_eq!(body["queued"], true);
                let id = asked["id"].as_str().expect("id").to_string();
                let result = json!({ "page": { "id": "mcps", "title": "MCP" }, "view": { "rows": ["sentinel-row-7f3a"] } });
                let (status, body) =
                    post_json(app.clone(), &format!("/api/llm/assistant/calls/{id}"), json!({ "decision": "result", "result": result })).await;
                assert_eq!(status, StatusCode::OK, "{body}");
                answered = true;
            }
        }
    })
    .await
    .expect("the run ends");
    assert!(answered, "the stream never asked the page: {seen}");
    assert_eq!(sse_data(&seen, "done")["ok"], true, "{seen}");
    assert_eq!(sse_data(&seen, "steer"), json!({ "id": "next", "text": "also count the rows" }));
    let bodies = captured.lock().expect("captured").clone();
    assert_eq!(bodies.len(), 2, "the call and the answer after it");
    let second = parsed(&bodies[1]);
    assert_eq!(second["messages"].as_array().expect("messages").last().expect("user turn")["content"], "also count the rows");
    let first = parsed(&bodies[0]);
    let wire_names: Vec<&str> = first["tools"].as_array().expect("tools").iter().filter_map(|tool| tool["function"]["name"].as_str()).collect();
    for name in super::page::NAMES {
        assert!(wire_names.contains(&name), "{name} rides the window's wire: {wire_names:?}");
    }
    let asked = first["messages"].as_array().and_then(|messages| messages.last()).expect("the user turn");
    assert_eq!(asked["content"], format!("what is on screen{}{{\"page\":\"mcps\"}}", super::page::PAGE_LEAD));
    assert!(bodies[1].contains("sentinel-row-7f3a"), "the model reads the window's answer: {}", bodies[1]);
}

async fn assistant_state(url: &str) -> Arc<swiss_llm::LlmState> {
    let state = swiss_llm::LlmState::new();
    state.apply(LlmConfig::parse(&json!({
        "providers": {
            "local": { "style": "openai", "baseUrl": format!("{url}/v1"), "models": [{ "id": "tiny" }] }
        },
        "agents": { "desk": { "runtime": "swiss-assistant", "provider": "local" } }
    })).expect("row"));
    let dir = swiss_core::paths::test_home().join(format!("llm-assistant-{}", swiss_core::util::random_hex(8)));
    state.install_history(swiss_llm::history::LlmHistory::open(&dir).await.expect("open"));
    state
}

#[tokio::test]
async fn busy_sends_leave_the_active_cli_approval_and_board_intact() {
    use futures_util::StreamExt;

    let (url, captured) = wire(vec![tool_call_frame("mcp_restore", &json!({})), done_frame()]).await;
    let state = assistant_state(&url).await;
    let services = swiss_host::services::RuntimeServices::new(swiss_host::services::BootInfo::default());
    services.tools.set_serving(always());
    let ran = Arc::new(AtomicBool::new(false));
    install(&services.tools, "mcp", "mcp_restore", ToolEffect::Configure, flag_handler(ran.clone()));
    let board = Board::new();
    let cli = "/api/llm/agents/run/stream";
    let window = "/api/llm/assistant/stream";
    let app = Router::new()
        .route(cli, post(crate::llm_run::stream))
        .route(window, post(super::window::stream))
        .route("/api/llm/assistant/calls/{id}", post(decide))
        .with_state(state.clone())
        .layer(Extension(services))
        .layer(Extension(board.clone()));
    let request = Request::post(cli).header("content-type", "application/json")
        .body(Body::from(json!({ "agent": "desk", "prompt": "check the demo", "label": "demo", "human": true }).to_string()))
        .expect("request");
    let response = app.clone().oneshot(request).await.expect("response");
    assert_eq!(response.status(), StatusCode::OK);
    let mut chunks = response.into_body().into_data_stream();
    let mut seen = String::new();
    let mut answered = false;
    tokio::time::timeout(Duration::from_secs(20), async {
        while let Some(chunk) = chunks.next().await {
            seen.push_str(&String::from_utf8_lossy(&chunk.expect("chunk")));
            let asked = sse_data(&seen, "approve");
            if answered || !asked.is_object() {
                continue;
            }
            let run_id = sse_data(&seen, "run")["runId"].as_i64().expect("run id");
            let call_id = asked["id"].as_str().expect("approval id");
            for (path, send) in [
                (cli, json!({ "agent": "desk", "prompt": "continue the demo", "label": "demo", "continue": true, "allow": ["configure"] })),
                (cli, json!({ "agent": "desk", "prompt": "start a different task" })),
                (window, json!({ "agent": "desk", "prompt": "ask about the demo" })),
            ] {
                let (status, body) = post_json(app.clone(), path, send).await;
                assert_eq!(status, StatusCode::CONFLICT, "{body}");
                assert_eq!(body["code"], "busy");
                assert_eq!(state.seat_run_of(&super::seat_key("desk")), Some(run_id));
                assert_eq!(board.held(), 1);
                let live = board.live.lock().expect("board").get(&run_id).cloned().expect("the active run");
                assert!(live.policy.lock().expect("policy").approval().is_empty());
                assert!(!ran.load(Ordering::SeqCst), "only the active run's decision may approve the call");
            }
            let (status, body) = post_json(
                app.clone(), &format!("/api/llm/assistant/calls/{call_id}"), json!({ "decision": "approve" }),
            ).await;
            assert_eq!(status, StatusCode::OK, "{body}");
            answered = true;
        }
    }).await.expect("the approval settles");
    assert!(answered && ran.load(Ordering::SeqCst), "{seen}");
    assert_eq!(sse_data(&seen, "done")["ok"], true, "{seen}");
    assert!(state.seat_run_of(&super::seat_key("desk")).is_none());
    assert_eq!(captured.lock().expect("captured").len(), 2);
}

#[tokio::test]
async fn a_failed_compaction_releases_only_the_new_board_entry() {
    let (url, _) = wire(vec![done_frame(), done_frame().replace("\"stop\"", "\"length\""), done_frame()]).await;
    let state = assistant_state(&url).await;
    let services = swiss_host::services::RuntimeServices::new(swiss_host::services::BootInfo::default());
    let board = Board::new();
    let stream = "/api/llm/assistant/stream";
    let compact = "/api/llm/assistant/compact";
    let app = Router::new()
        .route(stream, post(super::window::stream))
        .route(compact, post(super::window::compact))
        .with_state(state)
        .layer(Extension(services))
        .layer(Extension(board.clone()));
    let (status, text) = post_text(app.clone(), stream, json!({ "agent": "desk", "prompt": "one question" })).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let run_id = sse_data(&text, "run")["runId"].as_i64().expect("run id");
    let request = json!({ "agent": "desk", "runId": run_id });
    let (status, failed) = post_text(app.clone(), compact, request.clone()).await;
    assert_eq!(status, StatusCode::OK, "{failed}");
    let failed_id = sse_data(&failed, "run")["runId"].as_i64().expect("compaction id");
    let result = sse_data(&failed, "done");
    assert_eq!(result["compacted"], false, "{failed}");
    assert_eq!(result["runId"], run_id);
    assert!(board.holds(run_id));
    assert!(!board.holds(failed_id));
    let (status, success) = post_text(app, compact, request).await;
    assert_eq!(status, StatusCode::OK, "{success}");
    let result = sse_data(&success, "done");
    assert_eq!(result["compacted"], true, "{success}");
    assert_eq!(board.held(), 1);
    assert!(!board.holds(run_id));
    assert!(board.holds(result["runId"].as_i64().expect("new conversation")));
}

// SPEC §llm.assistant Approvals: Full access allows every class but a secret.
#[test]
fn full_access_runs_operate_configure_and_exec_and_a_secret_still_waits() {
    let full = Policy::new(false, super::FULL_ACCESS);
    let ask = Policy::new(false, Vec::<String>::new());
    for effect in [ToolEffect::Operate, ToolEffect::Configure, ToolEffect::Exec] {
        assert!(!super::parks(effect, &full), "{} runs under Full access", effect.as_str());
        assert!(super::parks(effect, &ask), "{} waits under Ask first", effect.as_str());
    }
    assert!(super::parks(ToolEffect::Secret, &full), "a secret is the human's to type");
    assert!(!super::parks(ToolEffect::Read, &ask));
    assert_eq!(full.approval(), ["operate", "configure", "exec"]);
}

// SPEC §llm.assistant The window: a send whose approval differs from what the model was last
// told says so after the reader's words, and only then.
#[test]
fn a_send_names_the_approval_only_when_it_moved() {
    use super::{approval_note, APPROVAL_LEAD};
    let system = "base\n\n# Environment\nDate: 2026-11-21\nAgent: desk\nApproval: runs without asking: read, operate; asks the human first: configure, exec, secret\n";
    let full: Vec<String> = super::FULL_ACCESS.iter().map(|word| word.to_string()).collect();
    let operate = vec!["operate".to_string()];
    assert_eq!(approval_note("hi", &[], None, &full), "hi", "a system written for this send says it");
    assert_eq!(approval_note("hi", &[], Some(system), &operate), "hi", "the opening said operate");
    assert_eq!(
        approval_note("hi", &[], Some(system), &full),
        format!("hi{APPROVAL_LEAD}runs without asking: read, operate, configure, exec; asks the human first: secret")
    );
    let legacy = "base\n\n# Environment\nApproval: operate\n";
    assert_ne!(approval_note("hi", &[], Some(legacy), &operate), "hi", "words it would not write tell nothing");
    let prior = vec![
        json!({ "role": "user", "text": "one", "context": { "approval": [] } }),
        json!({ "role": "assistant", "text": "ok" }),
        json!({ "role": "user", "text": "two", "context": { "approval": ["operate", "configure", "exec"] } }),
    ];
    assert_eq!(approval_note("hi", &prior, Some(system), &full), "hi", "the last turn already ran under it");
    assert_eq!(
        approval_note("hi", &prior, Some(system), &[]),
        format!("hi{APPROVAL_LEAD}runs without asking: read; asks the human first: operate, configure, exec, secret")
    );
}

// SPEC §llm.assistant The window: Full access runs a configure call without a card, and the
// send after it, back on Ask first, tells the model.
#[tokio::test]
async fn full_access_runs_configure_without_a_card_and_the_next_send_names_the_change() {
    let (url, captured) = wire(vec![tool_call_frame("mcp_restore", &json!({})), done_frame(), done_frame()]).await;
    let state = swiss_llm::LlmState::new();
    state.apply(
        LlmConfig::parse(&json!({
            "providers": {
                "local": { "style": "openai", "baseUrl": format!("{url}/v1"), "models": [{ "id": "tiny" }] }
            },
            "agents": { "desk": { "runtime": "swiss-assistant", "provider": "local" } }
        }))
        .expect("row"),
    );
    let dir = swiss_core::paths::test_home().join(format!("llm-access-{}", swiss_core::util::random_hex(8)));
    state.install_history(swiss_llm::history::LlmHistory::open(&dir).await.expect("open"));
    let services = swiss_host::services::RuntimeServices::new(swiss_host::services::BootInfo::default());
    services.tools.set_serving(always());
    let ran = Arc::new(AtomicBool::new(false));
    install(&services.tools, "mcp", "mcp_restore", ToolEffect::Configure, flag_handler(ran.clone()));
    let app = Router::new()
        .route("/api/llm/assistant/stream", post(super::window::stream))
        .with_state(state)
        .layer(Extension(services))
        .layer(Extension(Board::new()));
    let stream = "/api/llm/assistant/stream";
    let (status, text) = post_text(app.clone(), stream, json!({ "agent": "desk", "prompt": "one", "access": "maybe" })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{text}");
    assert!(text.contains("access must be ask or full"), "{text}");
    let (status, text) = post_text(app.clone(), stream, json!({ "agent": "desk", "prompt": "restore it", "access": "full" })).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    assert!(sse_data(&text, "approve").is_null(), "Full access asks nothing: {text}");
    assert_eq!(sse_data(&text, "done")["ok"], true, "{text}");
    assert!(ran.load(Ordering::SeqCst), "the configure call ran");
    let run_id = sse_data(&text, "run")["runId"].as_i64().expect("run id");
    let (status, text) = post_text(app, stream, json!({ "agent": "desk", "prompt": "two", "runId": run_id, "access": "ask" })).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let bodies = captured.lock().expect("captured").clone();
    assert_eq!(bodies.len(), 3, "the call, the answer after it, the second send");
    let first = parsed(&bodies[0]);
    let system = first["messages"][0]["content"].as_str().unwrap_or_default();
    assert!(system.contains("Approval: runs without asking: read, operate, configure, exec; asks the human first: secret"), "{system}");
    let opened = first["messages"].as_array().and_then(|messages| messages.last()).expect("the user turn");
    assert_eq!(opened["content"], "restore it", "the opening already says it");
    let third = parsed(&bodies[2]);
    let asked = third["messages"].as_array().and_then(|messages| messages.last()).expect("the user turn");
    assert_eq!(
        asked["content"],
        format!("two{}runs without asking: read; asks the human first: operate, configure, exec, secret", super::APPROVAL_LEAD)
    );
}
