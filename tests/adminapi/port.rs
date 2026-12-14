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

//! The gateway's port routes (SPEC §host.port) through a recording hand-off: no process starts
//! and no listener moves.

use std::net::{Ipv4Addr, TcpListener};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use axum::http::StatusCode;
use serde_json::json;
use swiss::port_move::{HandOff, Plan, Spawned};

use super::{setup, setup_with, Harness};

struct Recorder {
    plans: Mutex<Vec<Plan>>,
    detach: bool,
}

#[async_trait]
impl HandOff for Recorder {
    fn host(&self) -> String {
        "127.0.0.1".into()
    }

    async fn spawn(&self, plan: &Plan) -> Result<Spawned, String> {
        self.plans.lock().unwrap().push(plan.clone());
        Ok(if self.detach { Spawned::CannotDetach } else { Spawned::Started })
    }
}

fn mount(detach: bool) -> (Harness, Arc<Recorder>, tokio::sync::watch::Receiver<bool>) {
    let recorder = Arc::new(Recorder { plans: Mutex::new(Vec::new()), detach });
    let seam = recorder.clone();
    let slot = Arc::new(Mutex::new(None));
    let rx = slot.clone();
    let h = setup_with(move |ctx| {
        let installed: Arc<dyn HandOff> = seam;
        let _ = ctx.port_move.set(installed);
        *rx.lock().unwrap() = Some(ctx.shutdown.subscribe());
    });
    let shutdown = slot.lock().unwrap().take().expect("the shutdown signal");
    (h, recorder, shutdown)
}

/// A port nothing holds once this returns.
fn free_port() -> u16 {
    TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("a free port").local_addr().expect("its address").port()
}

#[tokio::test]
async fn unset_port_move_answers_503_and_the_read_still_answers() {
    let h = setup();
    let (status, body) = h.post("/api/gateway/port", json!({ "port": free_port() })).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body["code"], json!("port.unmounted"));
    let (status, body) = h.get("/api/gateway/port").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["port"], json!(19999));
    assert_eq!(body["url"], json!("http://127.0.0.1:19999/"));
    assert_eq!(body["moving"], json!(null));
}

#[tokio::test]
async fn a_move_hands_off_once_and_the_page_can_follow() {
    let (h, recorder, mut shutdown) = mount(false);
    for (port, code) in [(json!(80), "port.range"), (json!("x"), "port.invalid"), (json!(19999), "port.same")] {
        let (status, body) = h.post("/api/gateway/port", json!({ "port": port })).await;
        assert!(status.is_client_error(), "{port}: {status}");
        assert_eq!(body["code"], json!(code), "{port}");
    }
    let held = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("a port to hold");
    let busy = held.local_addr().expect("its address").port();
    let (status, body) = h.post("/api/gateway/port", json!({ "port": busy })).await;
    assert_eq!((status, body["code"].clone()), (StatusCode::CONFLICT, json!("port.busy")));
    assert_eq!(body["params"], json!({ "port": busy }), "the panel words it with the port");
    drop(held);
    let (status, body) = h.post("/api/gateway/port", json!({ "port": free_port(), "clients": "yes" })).await;
    assert_eq!((status, body["code"].clone()), (StatusCode::BAD_REQUEST, json!("port.invalid")));
    let (status, body) = h.post("/api/gateway/port/follow", json!({})).await;
    assert_eq!((status, body["code"].clone()), (StatusCode::CONFLICT, json!("port.none")));
    assert!(recorder.plans.lock().unwrap().is_empty(), "nothing refused was handed off");

    let to = free_port();
    let (status, body) = h.post("/api/gateway/port", json!({ "port": to, "clients": false })).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    assert_eq!(body["from"], json!(19999));
    assert_eq!(body["port"], json!(to));
    assert_eq!(body["url"], json!(format!("http://127.0.0.1:{to}/")));
    assert_eq!(
        *recorder.plans.lock().unwrap(),
        [Plan { from: 19999, to, clients: false, pid: std::process::id() }]
    );

    let (status, body) = h.post("/api/gateway/port", json!({ "port": free_port() })).await;
    assert_eq!((status, body["code"].clone()), (StatusCode::CONFLICT, json!("port.moving")));
    assert_eq!(recorder.plans.lock().unwrap().len(), 1, "one move at a time");
    let (status, body) = h.post("/api/gateway/port/follow", json!({ "carry": { "swiss.lang": 1 } })).await;
    assert_eq!((status, body["code"].clone()), (StatusCode::BAD_REQUEST, json!("port.invalid")), "storage holds strings");
    let (status, body) = h.post("/api/gateway/port/follow", json!({ "carry": { "swiss.lang": "zh-CN" } })).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["port"], json!(to));
    // The storage waits for the panel on the new port: this one is not it.
    let (_, body) = h.get("/api/gateway/port/carry").await;
    assert_eq!(body["storage"], json!(null));
    let carried: serde_json::Value = serde_json::from_slice(&std::fs::read(carry_file()).expect("carried")).expect("json");
    assert_eq!((carried["from"].clone(), carried["to"].clone()), (json!(19999), json!(to)));
    assert_eq!(carried["storage"], json!({ "swiss.lang": "zh-CN" }));
    let (_, body) = h.get("/api/gateway/port").await;
    assert_eq!(body["moving"], json!(to));

    // A person's move goes at once: the gateway is asked to shut down for the hand-off.
    tokio::time::timeout(Duration::from_secs(3), shutdown.changed()).await.expect("shut down in time").expect("a signal");
    assert!(*shutdown.borrow());
}

fn carry_file() -> std::path::PathBuf {
    swiss_core::paths::data_dir().join("port-move-carry.json")
}

#[tokio::test]
async fn a_carried_storage_reaches_the_port_it_went_to_once() {
    let h = setup();
    let now = swiss_core::util::now_ms();
    let write = |to: u16, at: u64| {
        let body = json!({ "from": 4242, "to": to, "atMs": at, "storage": { "swiss.theme": "dark" } });
        std::fs::write(carry_file(), body.to_string()).expect("write the carry");
    };
    write(19999, now);
    let (status, body) = h.get("/api/gateway/port/carry").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["storage"], json!({ "swiss.theme": "dark" }));
    let (_, body) = h.get("/api/gateway/port/carry").await;
    assert_eq!(body["storage"], json!(null), "taken once");
    write(19999, now - 16 * 60 * 1000);
    let (_, body) = h.get("/api/gateway/port/carry").await;
    assert_eq!(body["storage"], json!(null), "an old carry is dropped");
    assert!(!carry_file().exists());
}

#[tokio::test(start_paused = true)]
async fn a_hand_off_that_cannot_detach_leaves_the_gateway_where_it_is() {
    let (h, recorder, shutdown) = mount(true);
    let (status, body) = h.post("/api/gateway/port", json!({ "port": free_port() })).await;
    assert_eq!((status, body["code"].clone()), (StatusCode::CONFLICT, json!("port.cannotDetach")));
    assert!(recorder.plans.lock().unwrap()[0].clients, "clients default to true");
    let (_, body) = h.get("/api/gateway/port").await;
    assert_eq!(body["moving"], json!(null), "nothing is under way");
    tokio::time::advance(Duration::from_millis(600)).await;
    tokio::task::yield_now().await;
    assert!(!*shutdown.borrow(), "the gateway keeps running");
}

#[tokio::test(start_paused = true)]
async fn a_detached_terminal_worker_can_move_a_gateway_that_cannot_detach() {
    let (h, recorder, mut shutdown) = mount(true);
    let to = free_port();
    let (status, response) = h.post("/api/gateway/port", json!({ "port": to })).await;
    assert_eq!((status, &response["code"]), (StatusCode::CONFLICT, &json!("port.cannotDetach")));

    // The independent terminal has started its worker, which is waiting in this home.
    let ticket = swiss_core::util::random_hex(16);
    let path = swiss_core::paths::data_dir().join(format!("port-handoff-{ticket}.json"));
    let worker = std::process::id();
    let ready = json!({ "from": 19999, "to": to, "worker": worker, "createdAt": swiss_core::platform::process_created_at(worker) });
    swiss_core::atomic_json::write_json_atomic(&path, &ready).expect("ready worker");
    let (status, response) = h.post("/api/gateway/port", json!({ "port": to, "terminalHandoff": ticket })).await;
    assert_eq!(status, StatusCode::ACCEPTED, "the terminal already owns the worker: {response}");
    assert_eq!(recorder.plans.lock().unwrap().len(), 1, "the gateway did not need to spawn again");
    let plan_file = path.with_extension("plan");
    let plan: serde_json::Value = serde_json::from_slice(&std::fs::read(&plan_file).expect("handoff plan")).expect("json");
    assert_eq!(plan["pid"], json!(std::process::id()), "the worker waits for this gateway");
    assert_eq!(plan["entry"], json!(std::env::current_exe().expect("gateway executable")), "the worker restarts this binary");
    let (status, body) = h.post("/api/gateway/port", json!({ "port": free_port() })).await;
    assert_eq!((status, &body["code"]), (StatusCode::CONFLICT, &json!("port.moving")));
    tokio::time::timeout(Duration::from_secs(3), shutdown.changed()).await.expect("shuts down").expect("signal");
    assert!(*shutdown.borrow());
    std::fs::remove_file(path.with_extension("accepted")).expect("the terminal claimed the move");
    std::fs::remove_file(plan_file).expect("the worker consumes the plan");
}

#[tokio::test(start_paused = true)]
async fn a_cancelled_terminal_handoff_cannot_shut_down_the_gateway() {
    let (h, recorder, shutdown) = mount(false);
    let ticket = swiss_core::util::random_hex(16);
    let (status, body) = h.post("/api/gateway/port", json!({ "port": free_port(), "terminalHandoff": ticket })).await;
    assert!(!status.is_success(), "a terminal that left before the handoff gives up the move: {body}");
    assert!(recorder.plans.lock().unwrap().is_empty(), "no replacement was spawned by the gateway");
    let (_, body) = h.get("/api/gateway/port").await;
    assert_eq!(body["moving"], json!(null), "another move may try again");
    tokio::time::advance(Duration::from_secs(1)).await;
    tokio::task::yield_now().await;
    assert!(!*shutdown.borrow());
}
