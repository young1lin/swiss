/* Copyright 2026 young1lin. Licensed under the Apache License, Version 2.0. */

//! Exercise document batching through the real CLI against a small loopback receiver.

use std::sync::{Arc, Mutex};

use axum::{extract::State, routing::post, Json, Router};
use serde_json::{json, Value};
use swiss_host::host::factory::PluginFactory;
use swiss_host::host::scope::PluginScope;
use swiss_host::services::{BootInfo, RuntimeServices};
use swiss_plugins::progress::{api, ProgressPlugin, ProgressSlot};

#[tokio::test]
async fn moving_a_screenshot_preserves_copies_already_kept_by_progress() {
    let dir = std::env::temp_dir().join(format!("progress-move-{}", swiss_core::util::random_hex(8)));
    let home = dir.join("home");
    let slot = ProgressSlot::new();
    let factory = ProgressPlugin::at(RuntimeServices::new(BootInfo::default()), slot.clone(), home.join("progress/progress.db"));
    let instance = factory.create(&json!({})).await.unwrap();
    let mut scope = PluginScope::new("progress");
    instance.clone().start(&mut scope).await.unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let app = api::mount(slot);
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap(); });
    let run = |args: Vec<String>| {
        let mut command = tokio::process::Command::new(env!("CARGO_BIN_EXE_swiss"));
        command.arg("progress").args(args).current_dir(&dir).env("SWISS_HOME", &home)
            .env("SWISS_PORT", port.to_string()).stdin(std::process::Stdio::null());
        async move {
            let out = command.output().await.unwrap();
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
            serde_json::from_slice::<Value>(&out.stdout).unwrap()
        }
    };
    let words = |args: &[&str]| args.iter().map(|s| s.to_string()).collect();
    run(words(&["start", "--project", "atlas", "--title", "Captures", "--step", "Before", "--step", "After", "--json"])).await;
    let bytes = b"GIF89a saved screenshot";
    let source = dir.join("before.gif");
    std::fs::write(&source, bytes).unwrap();
    let upload = |step: &str, file: &std::path::Path| words(&["image", "t-1", step, file.to_str().unwrap(), "--move", "--json"]);
    let first = run(upload("1", &source)).await;
    let kept = std::path::Path::new(first["image"]["path"].as_str().unwrap());
    assert!(!source.exists(), "the agent's original is moved");
    let alias = kept.parent().unwrap().join(".").join(kept.file_name().unwrap());
    let again = run(upload("1", &alias)).await;
    assert_eq!(again["again"], true);
    assert_eq!(std::fs::read(kept).expect("the duplicate upload must retain the only copy"), bytes);
    let other = run(upload("2", kept)).await;
    assert_eq!(std::fs::read(other["image"]["path"].as_str().unwrap()).unwrap(), bytes);
    assert_eq!(std::fs::read(kept).expect("the first step still owns its screenshot"), bytes);
    server.abort();
    instance.stop().await;
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn cli_imports_and_exports_a_plan_at_the_full_task_depth() {
    let dir = std::env::temp_dir().join(format!("progress-deep-cli-{}", swiss_core::util::random_hex(8)));
    std::fs::create_dir_all(&dir).unwrap();
    let plan = |n: usize| format!("# Deep task\n\n## Steps\n\n{}", (0..n).map(|i| format!("{}- Level {}\n", "  ".repeat(i), i + 1)).collect::<String>());
    std::fs::write(dir.join("PLAN.md"), plan(200)).unwrap();
    let slot = ProgressSlot::new();
    let factory = ProgressPlugin::at(RuntimeServices::new(BootInfo::default()), slot.clone(), dir.join("progress.db"));
    let instance = factory.create(&json!({})).await.unwrap();
    let mut scope = PluginScope::new("progress");
    instance.clone().start(&mut scope).await.unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let app = api::mount(slot.clone());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap(); });
    for args in [
        vec!["start", "--plan", "PLAN.md", "--project", "atlas", "--json"],
        vec!["export", "t-1", "--out", "handoff.md"],
    ] {
        let out = tokio::process::Command::new(env!("CARGO_BIN_EXE_swiss"))
            .arg("progress").args(args).current_dir(&dir)
            .env("SWISS_HOME", dir.join("home")).env("SWISS_PORT", port.to_string())
            .stdin(std::process::Stdio::null()).output().await.unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    }
    let detail = slot.current().unwrap().detail("t-1").await.unwrap();
    assert_eq!(detail.steps.len(), 200);
    let deepest = std::iter::repeat_n("1", 200).collect::<Vec<_>>().join(".");
    assert_eq!(detail.steps[199].id, deepest);
    let handoff = std::fs::read_to_string(dir.join("handoff.md")).unwrap();
    assert!(handoff.contains(&format!("{}- [ ] {deepest} Level 200", "  ".repeat(199))));
    std::fs::write(dir.join("PLAN.md"), plan(201)).unwrap();
    let refused = tokio::process::Command::new(env!("CARGO_BIN_EXE_swiss"))
        .args(["progress", "start", "--plan", "PLAN.md", "--project", "atlas"])
        .current_dir(&dir).env("SWISS_HOME", dir.join("home")).env("SWISS_PORT", port.to_string())
        .stdin(std::process::Stdio::null()).output().await.unwrap();
    assert!(!refused.status.success());
    assert!(String::from_utf8_lossy(&refused.stderr).contains("at most 200 steps"));
    assert_eq!(slot.current().unwrap().list(true).await.unwrap().len(), 1);
    server.abort();
    instance.stop().await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn completion_regression_cli_batches_escaped_documents_with_retry_ids() {
    let dir = std::env::temp_dir().join(format!("progress-cli-{}", swiss_core::util::random_hex(8)));
    std::fs::create_dir_all(&dir).unwrap();
    for file in ["a.md", "b.md"] {
        std::fs::write(dir.join(file), "\\".repeat(512 * 1024)).unwrap();
    }
    let received = Arc::new(Mutex::new(Vec::<Value>::new()));
    async fn accept(State(received): State<Arc<Mutex<Vec<Value>>>>, Json(body): Json<Value>) -> Json<Value> {
        received.lock().unwrap().push(body);
        Json(json!({ "task": { "id": "t-1" }, "summary": { "total": 1 } }))
    }
    let app = Router::new().route("/api/progress", post(accept))
        .route("/api/progress/t-1/report", post(accept)).with_state(received.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap(); });
    for _ in 0..2 {
        let out = tokio::process::Command::new(env!("CARGO_BIN_EXE_swiss"))
            .args(["progress", "start", "--title", "Portable task", "--step", "Verify", "--project", "atlas",
                "--doc", "a.md", "--doc", "b.md", "--event", "retry-large-docs"])
            .current_dir(&dir).env("SWISS_HOME", dir.join("home")).env("SWISS_PORT", port.to_string())
            .stdin(std::process::Stdio::null()).output().await.unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    }
    server.abort();
    let calls = received.lock().unwrap();
    assert_eq!(calls.len(), 4, "one document per request, repeated identically");
    assert_eq!(calls[0]["eventId"], "retry-large-docs");
    assert!(calls[1]["eventId"].as_str().is_some_and(|id| !id.is_empty() && id != "retry-large-docs"));
    assert_eq!(calls[0]["eventId"], calls[2]["eventId"]);
    assert_eq!(calls[1]["eventId"], calls[3]["eventId"]);
    let _ = std::fs::remove_dir_all(&dir);
}
