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

//! Moving the gateway to another port (SPEC §host.port).
//!
//! A gateway cannot rebind its listener in place: the port is in its session cookie's name and
//! signature, its pid file, its window's identity and every client entry that points at it. So
//! a move is a restart somewhere else, handed to a process that outlives this one. The gateway
//! checks the new port, spawns `swiss port <to> --from <from> --pid <self>` and shuts down; that
//! process waits for it to exit, starts the gateway on the new port (which saves the port),
//! points the client entries at it and files what happened in `port-move.json`.
//!
//! The panel's own preferences live in the browser per origin, and a new port is a new origin.
//! The page that asked hands its storage over with the move (`carry`); the gateway keeps it in
//! `port-move-carry.json` and the first panel that boots on the new port takes it, once.

use std::net::{Ipv4Addr, TcpListener};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use axum::extract::State;
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::Response;
use axum::routing::{get, post};
use axum::{Extension, Router};
use serde_json::{json, Value};

use crate::app::{admin_json, AppContext};
use crate::reply::admin_error_code;
use swiss_core::util::now_ms;
use swiss_core::log;
use swiss_host::services::tools::ToolCaller;

/// The lowest port a move takes: below it a port is the system's.
pub const MIN_PORT: u16 = 1024;
/// How long a move an assistant asked for waits for the sends under way to end.
const SEND_WAIT: Duration = Duration::from_secs(120);
/// How long the hand-off waits for the gateway it replaces to exit.
const EXIT_WAIT_MS: u64 = 300_000;
/// How long the terminal's `swiss port <to>` waits for the hand-off to finish.
const DONE_WAIT: Duration = Duration::from_secs(330);
/// Only the short negotiation for a worker the terminal started, before any shutdown.
const WORKER_WAIT: Duration = Duration::from_secs(30);
const RECORD: &str = "port-move.json";
const CARRY: &str = "port-move-carry.json";
/// How long a carried storage waits for a panel on the new port.
const CARRY_KEEP_MS: u64 = 15 * 60 * 1000;

pub const USAGE: &str = "usage: swiss port [--json]
       swiss port <port> [--no-clients]

  swiss port         the port this home's gateway listens on, its URL, and the last move
  swiss port <port>  move the gateway to <port>, 1024 to 65535: a running gateway restarts
                     there (its panel follows), the port is saved for every later start, and
                     the Claude Code, Codex and Cursor entries that point at the old port are
                     rewritten to the new one. --no-clients leaves those entries alone";

/// Why the gateway on `current` cannot move to `to`, or None when it can.
pub fn refusal(current: u16, host: &str, to: u16) -> Option<(StatusCode, &'static str, String)> {
    if to < MIN_PORT {
        return Some((
            StatusCode::BAD_REQUEST,
            "port.range",
            format!("{to} is not a port the gateway can use: pick one from {MIN_PORT} to 65535"),
        ));
    }
    if to == current {
        return Some((StatusCode::CONFLICT, "port.same", format!("the gateway already listens on {to}")));
    }
    if !free(host, to) {
        return Some((
            StatusCode::CONFLICT,
            "port.busy",
            format!("port {to} is in use or reserved on this machine: pick another"),
        ));
    }
    None
}

/// Nothing answers on the port and a bind takes it, on loopback and on the host the listener
/// binds. Both, because Windows reserves whole port ranges that answer nothing yet refuse a bind.
fn free(host: &str, port: u16) -> bool {
    if crate::daemon::port_accepts(port) || TcpListener::bind((Ipv4Addr::LOCALHOST, port)).is_err() {
        return false;
    }
    let loopback = host.is_empty() || host == "127.0.0.1" || host.eq_ignore_ascii_case("localhost");
    loopback || TcpListener::bind((host, port)).is_ok()
}

/// One move, as the gateway hands it off.
#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    pub from: u16,
    pub to: u16,
    pub clients: bool,
    /// The gateway's own process, which the hand-off waits out.
    pub pid: u32,
}

pub enum Spawned {
    Started,
    /// The gateway runs in a job that kills its children with it: a hand-off would die with it.
    CannotDetach,
}

/// Where an accepted move goes. The boot installs [`real`]; a test composition installs a
/// recorder or nothing, and then the route answers 503 and starts no process.
#[async_trait]
pub trait HandOff: Send + Sync {
    /// The host the listener binds, where the new port must be free too.
    fn host(&self) -> String;
    async fn spawn(&self, plan: &Plan) -> Result<Spawned, String>;
}

struct RealHandOff {
    host: String,
}

#[async_trait]
impl HandOff for RealHandOff {
    fn host(&self) -> String {
        self.host.clone()
    }

    async fn spawn(&self, plan: &Plan) -> Result<Spawned, String> {
        let mut args = vec![
            "port".to_string(),
            plan.to.to_string(),
            "--from".to_string(),
            plan.from.to_string(),
            "--pid".to_string(),
            plan.pid.to_string(),
        ];
        if !plan.clients {
            args.push("--no-clients".to_string());
        }
        let Some(mut child) = detached_worker(args).await? else {
            return Ok(Spawned::CannotDetach);
        };
        tokio::spawn(async move {
            let _ = child.wait().await;
        });
        Ok(Spawned::Started)
    }
}

async fn detached_worker(args: Vec<String>) -> Result<Option<tokio::process::Child>, String> {
    let exe = std::env::current_exe().map_err(|err| format!("cannot resolve this executable: {err}"))?;
    let spec = swiss_host::services::detached::DetachedSpec {
        program: exe.display().to_string(), args, cwd: None, env: Vec::new(),
        capture: swiss_core::paths::data_dir().join("port-move.log"),
    };
    let mut spawned = swiss_host::services::detached::spawn_detached(&spec).await.map_err(|err| err.to_string())?;
    if spawned.shares_job {
        let _ = spawned.child.kill().await;
        return Ok(None);
    }
    Ok(Some(spawned.child))
}

pub fn real(host: String) -> Arc<dyn HandOff> {
    Arc::new(RealHandOff { host })
}

/// The port this gateway is moving to, once a move was accepted.
#[derive(Default)]
pub struct Moving(Mutex<Option<u16>>);

impl Moving {
    pub fn to(&self) -> Option<u16> {
        *self.0.lock().unwrap_or_else(|err| err.into_inner())
    }

    /// Claim the move, or name the one already under way.
    fn begin(&self, to: u16) -> Result<(), u16> {
        let mut slot = self.0.lock().unwrap_or_else(|err| err.into_inner());
        match *slot {
            Some(going) => Err(going),
            None => {
                *slot = Some(to);
                Ok(())
            }
        }
    }

    fn clear(&self) {
        *self.0.lock().unwrap_or_else(|err| err.into_inner()) = None;
    }
}

/// `GET /api/gateway/port`, `POST /api/gateway/port`, `POST /api/gateway/port/follow` and
/// `GET /api/gateway/port/carry`.
pub fn routes(r: Router<Arc<AppContext>>) -> Router<Arc<AppContext>> {
    r.route("/api/gateway/port", get(read_route).post(move_route))
        .route("/api/gateway/port/follow", post(follow_route))
        .route("/api/gateway/port/carry", get(carry_route))
}

/// A refusal the panel words itself: `{error, code, params}` (SPEC §panel.i18n).
fn refused(status: StatusCode, code: &str, message: &str, params: Value) -> Response {
    admin_json(status, json!({ "error": message, "code": code, "params": params }))
}

/// The page's storage, when the body carries one: an object of strings.
#[allow(clippy::result_large_err)]
fn carry_of(body: &Value) -> Result<Option<Value>, Response> {
    match body.get("carry") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Object(map)) if map.values().all(Value::is_string) => Ok(Some(Value::Object(map.clone()))),
        Some(_) => Err(admin_error_code(StatusCode::BAD_REQUEST, "port.invalid", "carry is an object of strings")),
    }
}

fn carry_path() -> std::path::PathBuf {
    swiss_core::paths::data_dir().join(CARRY)
}

fn write_carry(from: u16, to: u16, storage: Value) {
    let body = json!({ "from": from, "to": to, "atMs": now_ms(), "storage": storage });
    let _ = std::fs::write(carry_path(), serde_json::to_vec(&body).unwrap_or_default());
}

/// The storage a move carried here, once: it is gone after this answer. One carried for another
/// port stays until it expires, and an expired one is dropped.
async fn carry_route(State(ctx): State<Arc<AppContext>>) -> Response {
    let path = carry_path();
    let Ok(text) = std::fs::read_to_string(&path) else {
        return admin_json(StatusCode::OK, json!({ "storage": null }));
    };
    let carried = serde_json::from_str::<Value>(&text).unwrap_or(Value::Null);
    let fresh = carried["atMs"].as_u64().is_some_and(|at| now_ms().saturating_sub(at) <= CARRY_KEEP_MS);
    let here = carried["to"] == json!(ctx.port);
    if here || !fresh {
        let _ = std::fs::remove_file(&path);
    }
    let storage = if here && fresh { carried["storage"].clone() } else { Value::Null };
    admin_json(StatusCode::OK, json!({ "storage": storage }))
}

async fn read_route(State(ctx): State<Arc<AppContext>>) -> Response {
    admin_json(
        StatusCode::OK,
        json!({
            "port": ctx.port,
            "url": crate::daemon::url_for(ctx.port),
            "moving": ctx.port_moving.to(),
            "last": last_record(),
        }),
    )
}

async fn move_route(
    State(ctx): State<Arc<AppContext>>,
    caller: Option<Extension<ToolCaller>>,
    body: crate::reply::NodeBody,
) -> Response {
    let Some(hand_off) = ctx.port_move.get() else {
        return admin_error_code(
            StatusCode::SERVICE_UNAVAILABLE,
            "port.unmounted",
            "moving the port is not available in this composition",
        );
    };
    let body = body.0;
    let Some(to) = body.get("port").and_then(crate::port::as_listen_port_value) else {
        return admin_error_code(StatusCode::BAD_REQUEST, "port.invalid", "port is a number from 1024 to 65535");
    };
    let clients = match body.get("clients") {
        None | Some(Value::Null) => true,
        Some(Value::Bool(clients)) => *clients,
        Some(_) => return admin_error_code(StatusCode::BAD_REQUEST, "port.invalid", "clients is true or false"),
    };
    let carry = match carry_of(&body) {
        Ok(carry) => carry,
        Err(response) => return response,
    };
    if let Some((status, code, message)) = refusal(ctx.port, &hand_off.host(), to) {
        return refused(status, code, &message, json!({ "port": to }));
    }
    if let Err(going) = ctx.port_moving.begin(to) {
        let message = format!("the gateway is already moving to {going}");
        return refused(StatusCode::CONFLICT, "port.moving", &message, json!({ "port": going }));
    }
    let plan = Plan { from: ctx.port, to, clients, pid: std::process::id() };
    let spawned = match body.get("terminalHandoff") {
        Some(ticket) => accept_terminal_worker(ticket.as_str().unwrap_or_default(), &plan).map(|()| Spawned::Started),
        None => hand_off.spawn(&plan).await,
    };
    match spawned {
        Ok(Spawned::Started) => {}
        Ok(Spawned::CannotDetach) => {
            ctx.port_moving.clear();
            let message = format!("this gateway cannot start a process that outlives it: run swiss port {to} in a terminal");
            return refused(StatusCode::CONFLICT, "port.cannotDetach", &message, json!({ "port": to }));
        }
        Err(error) => {
            ctx.port_moving.clear();
            return admin_error_code(StatusCode::INTERNAL_SERVER_ERROR, "port.spawn", &error);
        }
    }
    if let Some(storage) = carry {
        write_carry(plan.from, to, storage);
    }
    let by = caller.map_or_else(|| "panel".to_string(), |Extension(ToolCaller(caller))| caller);
    log::log(
        "info",
        "gateway moving to another port",
        Some(json!({ "from": plan.from, "to": to, "clients": clients, "by": by })),
    );
    // The send that asked answers before the gateway goes; a person's click goes at once.
    let waits = by.starts_with("assistant:");
    let shutdown = ctx.shutdown.clone();
    tokio::spawn(async move {
        go_when_free(waits).await;
        let _ = shutdown.send(true);
    });
    let mut response = admin_json(
        StatusCode::ACCEPTED,
        json!({
            "from": plan.from,
            "port": to,
            "url": crate::daemon::url_for(to),
            "clients": clients,
            "restarting": true,
        }),
    );
    sign_in_there(&ctx, to, &mut response);
    response
}

/// The browser that asked through the assistant gets its sign-in for the new port here, and
/// hands over its storage: the tool's own answer went to the model, not to the page.
async fn follow_route(State(ctx): State<Arc<AppContext>>, body: crate::reply::NodeBody) -> Response {
    let Some(to) = ctx.port_moving.to() else {
        return admin_error_code(StatusCode::CONFLICT, "port.none", "the gateway is not moving");
    };
    match carry_of(&body.0) {
        Ok(Some(storage)) => write_carry(ctx.port, to, storage),
        Ok(None) => {}
        Err(response) => return response,
    }
    let mut response = admin_json(StatusCode::OK, json!({ "port": to, "url": crate::daemon::url_for(to) }));
    sign_in_there(&ctx, to, &mut response);
    response
}

fn sign_in_there(ctx: &AppContext, to: u16, response: &mut Response) {
    let Some(session) = ctx.session.get() else {
        return;
    };
    if let Ok(cookie) = HeaderValue::from_str(&session.issue_cookie_for(to)) {
        response.headers_mut().append(header::SET_COOKIE, cookie);
    }
}

async fn go_when_free(waits_for_sends: bool) {
    if waits_for_sends {
        let deadline = Instant::now() + SEND_WAIT;
        while swiss_plugins::llm_assistant::sends_under_way() > 0 && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        // The ended send's last frames reach the page before the listener goes.
        tokio::time::sleep(Duration::from_millis(500)).await;
    } else {
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
}

fn record_path() -> std::path::PathBuf {
    swiss_core::paths::data_dir().join(RECORD)
}

/// The last move this home made: `{from, to, at, state, ok, error?, logTail?, back?, clients?}`.
pub fn last_record() -> Option<Value> {
    let text = std::fs::read_to_string(record_path()).ok()?;
    serde_json::from_str::<Value>(&text).ok().filter(Value::is_object)
}

fn write_record(body: &Value) {
    let _ = std::fs::write(record_path(), serde_json::to_vec_pretty(body).unwrap_or_default());
}

#[derive(Debug, PartialEq)]
enum Args {
    Show { json: bool },
    Move { to: u16, clients: bool },
    HandOff { to: u16, from: u16, pid: u32, clients: bool },
    TerminalWorker { to: u16, from: u16, ticket: String },
}

fn parse(argv: &[String]) -> Result<Args, String> {
    let mut to = None;
    let mut from = None;
    let mut pid = None;
    let mut ticket = None;
    let mut clients = true;
    let mut json = false;
    let mut words = argv.iter();
    while let Some(word) = words.next() {
        match word.as_str() {
            "--json" => json = true,
            "--no-clients" => clients = false,
            "--from" => from = Some(words.next().and_then(|v| crate::port::as_listen_port(v)).ok_or("--from needs a port")?),
            "--pid" => pid = Some(words.next().and_then(|v| v.parse::<u32>().ok()).ok_or("--pid needs a process id")?),
            "--terminal-worker" => ticket = Some(words.next().ok_or("--terminal-worker needs a handoff ticket")?.clone()),
            flag if flag.starts_with('-') => return Err(format!("unknown option {flag}")),
            value if to.is_none() => to = Some(crate::port::as_listen_port(value).ok_or_else(|| format!("{value} is not a port"))?),
            _ => return Err("port takes one port".into()),
        }
    }
    match (to, from, pid, ticket) {
        (None, None, None, None) if clients => Ok(Args::Show { json }),
        (Some(to), None, None, None) if !json => Ok(Args::Move { to, clients }),
        (Some(to), Some(from), Some(pid), None) if !json => Ok(Args::HandOff { to, from, pid, clients }),
        (Some(to), Some(from), None, Some(ticket)) if clients && !json => Ok(Args::TerminalWorker { to, from, ticket }),
        _ => Err("those options do not go together".into()),
    }
}

/// `swiss port …` (SPEC §host.cli).
pub async fn main(argv: Vec<String>) -> i32 {
    if matches!(argv.first().map(String::as_str), Some("help" | "-h" | "--help")) {
        println!("{USAGE}");
        return 0;
    }
    match parse(&argv) {
        Err(error) => {
            eprintln!("swiss port: {error}\n{USAGE}");
            2
        }
        Ok(Args::Show { json }) => show(json),
        Ok(Args::Move { to, clients }) => move_from_terminal(to, clients).await,
        Ok(Args::HandOff { to, from, pid, clients }) => hand_off(from, to, pid, clients, None).await,
        Ok(Args::TerminalWorker { to, from, ticket }) => match wait_for_terminal_move(from, to, &ticket).await {
            Ok(code) => code,
            Err(error) => { eprintln!("swiss port: {error}"); 1 }
        },
    }
}

fn show(as_json: bool) -> i32 {
    let port = crate::daemon::resolve_port();
    let last = last_record();
    if as_json {
        println!("{}", json!({ "port": port, "url": crate::daemon::url_for(port), "last": last }));
        return 0;
    }
    println!("port {port}");
    println!("url  {}", crate::daemon::url_for(port));
    if let Some(last) = last {
        let outcome = match (last["state"].as_str(), last["ok"].as_bool()) {
            (Some("moving"), _) => "under way".to_string(),
            (_, Some(true)) => "done".to_string(),
            _ => last["error"].as_str().unwrap_or("failed").to_string(),
        };
        println!("last {} -> {}, {}, {outcome}", last["from"], last["to"], last["at"].as_str().unwrap_or("?"));
        if let Some(tail) = last["logTail"].as_str().filter(|tail| !tail.is_empty()) {
            println!("{tail}");
        }
    }
    0
}

/// From a terminal: a running gateway is asked to move and this process waits for it, then
/// points the clients in THIS environment, whose client config homes are the ones the person
/// works in. A stopped gateway only has its port saved.
async fn move_from_terminal(to: u16, clients: bool) -> i32 {
    let from = crate::daemon::resolve_port();
    if let Some((_, _, message)) = refusal(from, "127.0.0.1", to) {
        eprintln!("swiss port: {message}");
        return 2;
    }
    if !crate::daemon::port_accepts(from) {
        crate::daemon::persist_listen_port(to);
        if crate::daemon::resolve_port() != to {
            eprintln!("swiss port: this home has no saved config yet, or SWISS_PORT names another port: start the gateway once with swiss start --port {to}");
            return 1;
        }
        println!("port {to} saved; the gateway starts there next time");
        if clients {
            println!("then run swiss connect <claude|codex|cursor> --replace to point a client at it");
        }
        return 0;
    }
    let before = last_record().and_then(|last| last["at"].as_str().map(str::to_string));
    let gw = crate::remote_cli::Gateway::at(from);
    match gw.exchange(reqwest::Method::POST, "/api/gateway/port", Some(json!({ "port": to, "clients": false }))).await {
        Ok((StatusCode::CONFLICT, body)) if body["code"] == "port.cannotDetach" => {
            return match move_with_terminal_worker(&gw, from, to, clients).await {
                Ok(code) => code,
                Err(error) => { eprintln!("swiss port: {error}"); 1 }
            };
        }
        Ok((status, _)) if status.is_success() => {}
        Ok((status, body)) => {
            eprintln!("swiss port: {status} {}", body["error"].as_str().unwrap_or("no detail"));
            return 1;
        }
        Err(error) => { eprintln!("swiss port: {error}"); return 1; }
    }
    println!("moving the gateway from {from} to {to}...");
    let deadline = Instant::now() + DONE_WAIT;
    let done = loop {
        if let Some(last) = last_record().filter(|last| {
            last["to"] == json!(to) && last["state"] == json!("done") && last["at"].as_str() != before.as_deref()
        }) {
            break last;
        }
        if Instant::now() >= deadline {
            eprintln!("swiss port: the move has not finished; swiss port shows it when it does");
            return 1;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    };
    if done["ok"] != json!(true) {
        eprintln!("swiss port: {}", done["error"].as_str().unwrap_or("the move failed"));
        if let Some(tail) = done["logTail"].as_str().filter(|tail| !tail.is_empty()) {
            eprintln!("{tail}");
        }
        return 1;
    }
    println!("listening on {}", crate::daemon::url_for(to));
    if !clients {
        return 0;
    }
    match crate::setup_cli::ConnectEnv::of_this_user() {
        Ok(env) => {
            let (report, code) = crate::setup_cli::repoint(from, to, &env).await;
            println!("{}", serde_json::to_string_pretty(&report).unwrap_or_default());
            code
        }
        Err(error) => {
            eprintln!("swiss port: the clients were not rewritten: {error}");
            1
        }
    }
}

/// A fresh ticket names files only inside this home. A waiting worker owns `.json`; a rename
/// to `.accepted` transfers the move to it. Removing `.json` cancels an unaccepted request,
/// even if the HTTP response was lost or the terminal closed while requesting the move.
fn terminal_path(ticket: &str) -> Result<PathBuf, String> {
    if ticket.len() != 32 || !ticket.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("invalid terminal handoff ticket".into());
    }
    Ok(swiss_core::paths::data_dir().join(format!("port-handoff-{ticket}.json")))
}

fn read_handoff(path: &Path) -> Result<Value, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("cannot read the terminal handoff: {e}"))?;
    serde_json::from_slice(&bytes).map_err(|e| format!("invalid terminal handoff: {e}"))
}

fn accept_terminal_worker(ticket: &str, plan: &Plan) -> Result<(), String> {
    let path = terminal_path(ticket)?;
    let ready = read_handoff(&path)?;
    let worker = ready["worker"].as_u64().and_then(|n| u32::try_from(n).ok()).filter(|pid| *pid != 0);
    if ready["from"] != plan.from || ready["to"] != plan.to || !worker.is_some_and(|pid| {
        swiss_core::platform::pid_alive(pid) && ready["createdAt"] == json!(swiss_core::platform::process_created_at(pid))
    }) {
        return Err("no matching terminal worker is waiting for this move".into());
    }
    // Only the gateway supplies its binary and PID. A terminal can run a different build and
    // a foreground `swiss serve` legitimately has no pid file.
    let exe = std::env::current_exe().map_err(|err| format!("cannot resolve this executable: {err}"))?;
    let entry = exe.to_str().ok_or("the gateway executable path cannot be recorded as text")?;
    let plan_file = path.with_extension("plan");
    swiss_core::atomic_json::write_json_atomic(&plan_file, &json!({ "pid": plan.pid, "entry": entry, "clients": plan.clients }))?;
    if let Err(err) = std::fs::rename(&path, path.with_extension("accepted")) {
        let _ = std::fs::remove_file(plan_file);
        return Err(format!("the terminal handoff could not be claimed: {err}"));
    }
    Ok(())
}

async fn move_with_terminal_worker(gw: &crate::remote_cli::Gateway, from: u16, to: u16, clients: bool) -> Result<i32, String> {
    let ticket = swiss_core::util::random_hex(16);
    let path = terminal_path(&ticket)?;
    let args = vec![
        "port".into(), to.to_string(), "--from".into(), from.to_string(),
        "--terminal-worker".into(), ticket.clone(),
    ];
    let Some(mut child) = detached_worker(args).await? else {
        let _ = std::fs::remove_file(&path);
        return Err("this terminal cannot start a worker that outlives it; use an independent terminal".into());
    };
    let deadline = Instant::now() + WORKER_WAIT;
    while !path.is_file() {
        if child.try_wait().map_err(|e| e.to_string())?.is_some() || Instant::now() >= deadline {
            return Err("the terminal worker did not become ready; see port-move.log".into());
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let request = json!({ "port": to, "clients": clients, "terminalHandoff": ticket });
    if let Err(error) = gw.send(reqwest::Method::POST, "/api/gateway/port", Some(request)).await {
        // If the gateway already renamed the file, the worker owns the move even when the
        // HTTP response never reached us. Never send it a kill or stop the gateway by PID.
        if std::fs::remove_file(&path).is_ok() {
            return Err(error);
        }
    }
    println!("moving the gateway from {from} to {to}...");
    let result = child.wait().await.map_err(|e| format!("cannot wait for the terminal worker: {e}"))?;
    let code = result.code().unwrap_or(1);
    if let Some(record) = last_record().filter(|r| r["terminalHandoff"] == ticket && r["state"] == "done") {
        println!("{}", serde_json::to_string_pretty(&record).unwrap_or_default());
    } else if !result.success() {
        eprintln!("swiss port: the terminal worker exited before completing its handoff; see port-move.log");
    }
    Ok(code)
}

async fn wait_for_terminal_move(from: u16, to: u16, ticket: &str) -> Result<i32, String> {
    let path = terminal_path(ticket)?;
    let worker = std::process::id();
    let ready = json!({ "from": from, "to": to, "worker": worker, "createdAt": swiss_core::platform::process_created_at(worker) });
    swiss_core::atomic_json::write_json_atomic(&path, &ready)?;
    let accepted = path.with_extension("accepted");
    let deadline = Instant::now() + WORKER_WAIT;
    while !accepted.is_file() {
        if Instant::now() >= deadline || !path.is_file() {
            // The gateway's rename and the cancellation race on the same source name. If it
            // won, the plan is complete and this independent process must finish the move.
            match std::fs::remove_file(&path) {
                Ok(()) => return Err("the terminal handoff expired before acceptance".into()),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                    if accepted.is_file() {
                        break;
                    }
                    return Err("the terminal handoff was cancelled".into());
                }
                // A Windows file scanner can briefly share-deny the unlink. While the ready
                // name still exists it can still be claimed, so the worker must stay alive.
                Err(_) => {}
            }
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let plan_file = path.with_extension("plan");
    let plan = read_handoff(&plan_file)?;
    let pid = plan["pid"].as_u64().and_then(|n| u32::try_from(n).ok())
        .filter(|pid| *pid != 0).ok_or("missing gateway PID")?;
    let exe = plan["entry"].as_str().map(PathBuf::from).filter(|p| p.is_absolute()).ok_or("missing gateway executable")?;
    let clients = plan["clients"].as_bool().ok_or("missing client migration choice")?;
    let _ = std::fs::remove_file(accepted);
    let _ = std::fs::remove_file(plan_file);
    Ok(hand_off(from, to, pid, clients, Some((ticket, exe))).await)
}

/// The gateway's own hand-off: wait it out, start on the new port, and come back to the old
/// one when the new one fails, so a failed move never leaves the machine without a gateway.
async fn hand_off(from: u16, to: u16, pid: u32, clients: bool, terminal: Option<(&str, PathBuf)>) -> i32 {
    let mut record = json!({ "from": from, "to": to, "at": log::iso_now(), "state": "moving", "ok": false });
    let entry = terminal.map(|(ticket, exe)| {
        record["terminalHandoff"] = json!(ticket);
        exe
    });
    write_record(&record);
    let code = finish_move(&mut record, from, to, pid, clients, entry).await;
    record["state"] = json!("done");
    record["done"] = json!(log::iso_now());
    write_record(&record);
    println!("{}", serde_json::to_string_pretty(&record).unwrap_or_default());
    code
}

async fn finish_move(record: &mut Value, from: u16, to: u16, pid: u32, clients: bool, entry: Option<PathBuf>) -> i32 {
    use crate::daemon::{start_daemon, StartOptions, StartResult};
    if !crate::daemon::wait_until_dead(pid, EXIT_WAIT_MS).await {
        record["error"] = json!(format!(
            "the gateway on {from} did not exit within five minutes, so nothing was started on {to}"
        ));
        return 1;
    }
    crate::daemon::drop_own_pid_file(from, pid);
    let started = start_daemon(StartOptions { port: Some(to), entry: entry.clone(), timeout_ms: Some(60_000), ..Default::default() }).await;
    if let StartResult::Failed { log_tail, .. } = started {
        let log_tail = startup_diagnostic(&log_tail);
        let back = start_daemon(StartOptions { port: Some(from), entry, timeout_ms: Some(60_000), ..Default::default() }).await;
        let back = !matches!(back, StartResult::Failed { .. });
        record_start_failure(record, from, to, back, log_tail);
        return 1;
    }
    record["ok"] = json!(true);
    if clients {
        match crate::setup_cli::ConnectEnv::of_this_user() {
            Ok(env) => {
                let (report, code) = crate::setup_cli::repoint(from, to, &env).await;
                record["clients"] = report;
                return code;
            }
            Err(error) => { record["clientsError"] = json!(error); return 1; }
        }
    }
    0
}

fn record_start_failure(record: &mut Value, from: u16, to: u16, back: bool, log_tail: Option<String>) {
    record["back"] = json!(back);
    record["error"] = json!(if back {
        format!("the gateway did not start on {to}, so it is back on {from}; see swiss logs -p {to}")
    } else {
        format!("the gateway did not start on {to}, nor again on {from}; see swiss logs -p {to}")
    });
    if let Some(log_tail) = log_tail {
        record["logTail"] = json!(log_tail);
    }
}

/// The hand-off process has no boot vault of its own. Load it before the fallback
/// daemon starts, and leave the tail to the log reader if the vault is unreadable.
fn startup_diagnostic(log_tail: &str) -> Option<String> {
    use swiss_core::secure::secretstore;
    if log_tail.trim().is_empty() {
        return None;
    }
    let path = secretstore::secret_store_path();
    let (rev, names) = secretstore::stored_names(&path).ok()?;
    secretstore::inject_vault(&path);
    if rev != secretstore::vault_rev() || names.iter().any(|name| !secretstore::vault_has(name)) {
        return None;
    }
    Some(mask_log_tail(log_tail, &secretstore::mask_values()))
}

fn mask_log_tail(log_tail: &str, values: &[String]) -> String {
    let mut masked = log_tail.trim().to_owned();
    let mask = swiss_core::secure::literal::MASK;
    for value in values {
        masked = masked.replace(value, mask);
        // Startup diagnostics can also be structured log lines with an escaped value.
        if let Ok(quoted) = serde_json::to_string(value) {
            let escaped = &quoted[1..quoted.len() - 1];
            if escaped != value {
                masked = masked.replace(escaped, mask);
            }
        }
    }
    swiss_memory::secrets::redact(&masked)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_failure_record_keeps_masked_startup_diagnostics() {
        let mut record = json!({ "ok": false });
        let value = "demo\"slash\\tail";
        let log = format!("start failed\npassword=Example-7-only\n{}", json!({ "detail": value }));
        let tail = mask_log_tail(&log, &[value.to_string()]);
        record_start_failure(&mut record, 19998, 45501, true, Some(tail));
        assert_eq!(record["back"], true);
        let tail = record["logTail"].as_str().expect("a log tail");
        assert!(tail.contains("start failed"));
        assert!(!tail.contains("Example-7-only"));
        assert!(!tail.contains("demo"));
        assert!(record["error"].as_str().is_some_and(|error| error.contains("swiss logs -p 45501")));
    }

    fn argv(words: &[&str]) -> Vec<String> {
        words.iter().map(|w| w.to_string()).collect()
    }

    #[test]
    fn the_command_reads_a_show_a_move_and_the_gateways_hand_off() {
        assert_eq!(parse(&argv(&[])), Ok(Args::Show { json: false }));
        assert_eq!(parse(&argv(&["--json"])), Ok(Args::Show { json: true }));
        assert_eq!(parse(&argv(&["20431"])), Ok(Args::Move { to: 20431, clients: true }));
        assert_eq!(parse(&argv(&["20431", "--no-clients"])), Ok(Args::Move { to: 20431, clients: false }));
        assert_eq!(
            parse(&argv(&["20431", "--from", "19998", "--pid", "4242"])),
            Ok(Args::HandOff { to: 20431, from: 19998, pid: 4242, clients: true })
        );
        for bad in [&["x"][..], &["1", "2"], &["--no-clients"], &["20431", "--json"], &["20431", "--from", "19998"], &["20431", "--pid", "1"], &["--port", "1"]] {
            assert!(parse(&argv(bad)).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_move_takes_only_a_free_port_a_gateway_can_use() {
        let held = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("a port to hold");
        let taken = held.local_addr().expect("its address").port();
        let current = 19998;
        let code = |to: u16| refusal(current, "127.0.0.1", to).map(|(status, code, _)| (status.as_u16(), code));
        assert_eq!(code(80), Some((400, "port.range")));
        assert_eq!(code(1023), Some((400, "port.range")));
        assert_eq!(code(current), Some((409, "port.same")));
        assert_eq!(code(taken), Some((409, "port.busy")));
        drop(held);
        let free_now = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("a free port").local_addr().expect("addr").port();
        assert_eq!(code(free_now), None, "a port nothing holds");
    }

    #[test]
    fn one_move_at_a_time() {
        let moving = Moving::default();
        assert_eq!(moving.to(), None);
        assert_eq!(moving.begin(20431), Ok(()));
        assert_eq!(moving.begin(20432), Err(20431));
        assert_eq!(moving.to(), Some(20431));
        moving.clear();
        assert_eq!(moving.begin(20432), Ok(()));
    }
}
