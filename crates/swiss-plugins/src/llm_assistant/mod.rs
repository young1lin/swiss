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

//! The assistant's loop over one frozen tool set (SPEC §llm.assistant).
//!
//! A conversation freezes the declarations of the modules that are serving when it
//! opens. Later sends declare those same bytes. A module that starts afterwards is
//! absent; one that stops answers `module.off`; a declaration that changed answers
//! `tool.changed`. Operate, configure and exec park unless the send's policy allows
//! them. A secret request always asks the human.
//!
//! A conversation files its frozen declarations once, in the history's `run.frozen`, and
//! a send this process does not hold reads them back, so a restart declares the same
//! tools. `conversation::opened_with` recognizes the prompt plus the `# Environment`
//! snapshot, and the opening user turn's context records the frozen names.

pub mod page;
pub mod plans;
pub mod secrets;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

use async_trait::async_trait;
use axum::body::Bytes;
use axum::extract::{Extension, Path};
use axum::http::StatusCode;
use axum::response::sse::Event;
use axum::response::Response;
use serde_json::{json, Map, Value};
use swiss_host::host::{ToolAnswer as DeclAnswer, ToolBinding, ToolDecl, ToolEffect};
use swiss_host::reply::admin_error_code;
use swiss_host::services::tools::{tool_error, ToolRegistry};
use swiss_llm::agent::{
    approval_from_words, approval_words, environment_snapshot, AgentConfig, LoopOutcome, ToolAnswer, ToolSpec, Toolbox,
};
use swiss_llm::conversation::{self, LaneError};
use swiss_llm::history::{within, CancelFlag, LlmHistory, RunContext, RunRecorder, Steer};
use swiss_llm::provider::Chat;
use swiss_llm::telemetry::Session;
use swiss_llm::LlmState;
use tokio::sync::{mpsc, oneshot};

#[cfg(test)]
mod tests;

pub mod window;

pub(crate) const SEAT_SUFFIX: &str = "\u{1f}assistant";

/// The seat one assistant holds, window and CLI alike, so only one of them streams.
pub(crate) fn seat_key(name: &str) -> String {
    format!("{name}{SEAT_SUFFIX}")
}

/// Where the conversation is being driven.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Surface {
    Window,
    Cli,
}

/// What a headless run says when a call needed a person and none was there.
pub const NO_HUMAN: &str = "no human to approve: rerun with --yes operate or --allow configure,exec";

/// The task a CLI run files under.
pub(crate) const RUN_TASK: &str = "assistant.run";

/// What runs without a fresh approval. `human` false denies an uncovered call
/// at once instead of parking it.
#[derive(Clone, Debug)]
pub struct Policy {
    pub auto_operate: bool,
    pub allow: BTreeSet<String>,
    pub human: bool,
}

impl Policy {
    pub fn new(auto_operate: bool, allow: impl IntoIterator<Item = impl AsRef<str>>) -> Self {
        Self {
            auto_operate,
            allow: allow.into_iter().map(|word| word.as_ref().to_string()).collect(),
            human: true,
        }
    }

    /// A run with nobody to ask. An uncovered call is denied at once.
    pub fn headless(mut self) -> Self {
        self.human = false;
        self
    }

    pub(crate) fn approval(&self) -> Vec<String> {
        let mut names = Vec::new();
        if self.auto_operate || self.allow.contains("operate") {
            names.push("operate".to_string());
        }
        for word in ["configure", "exec"] {
            if self.allow.contains(word) {
                names.push(word.to_string());
            }
        }
        names
    }
}

/// What a window send asking for Full access allows: every class but `secret`, whose value
/// is the human's to type.
pub const FULL_ACCESS: [&str; 3] = ["operate", "configure", "exec"];

/// The lead before the approval a continued conversation now runs under (approval_note),
/// followed by approval_words.
pub const APPROVAL_LEAD: &str = "\n\nApproval now: ";

/// The reader's words, with the approval this send runs under appended when it is not the one
/// the model was last told: the latest user turn's recorded approval, else the Approval line
/// of the system the conversation opened under. `system` is None when the system is written
/// for this send, which already says it.
pub fn approval_note(prompt: &str, prior: &[Value], system: Option<&str>, approval: &[String]) -> String {
    let Some(system) = system else {
        return prompt.to_string();
    };
    let recorded = prior
        .iter()
        .rev()
        .filter(|entry| entry["role"] == "user")
        .find_map(|entry| entry["context"].get("approval").and_then(Value::as_array))
        .map(|words| words.iter().filter_map(Value::as_str).map(str::to_string).collect::<Vec<_>>());
    let told =
        recorded.or_else(|| system.lines().find_map(|line| line.strip_prefix("Approval: ")).and_then(approval_from_words));
    if told.as_deref() == Some(approval) {
        return prompt.to_string();
    }
    format!("{prompt}{APPROVAL_LEAD}{}", approval_words(approval))
}

/// Why opening or sending was refused, with the HTTP status the route answers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal {
    pub status: u16,
    pub code: &'static str,
    pub error: String,
}

/// A plan or a call that would change an assistant's own power (SPEC §llm.assistant).
pub fn power_refusal(name: &str, args: &Value) -> bool {
    if name == "swiss_module_disable" && args.get("id").and_then(Value::as_str) == Some("llm") {
        return true;
    }
    if name == "swiss_config_plan" || name == "swiss_config_apply" {
        return fragment_touches_assistant(args);
    }
    false
}

fn fragment_touches_assistant(value: &Value) -> bool {
    touches_assistant(value)
        || value.get("fragment").is_some_and(touches_assistant)
        || value.get("manifest").is_some_and(touches_assistant)
}

/// The agent keys that make an agent an assistant or set what one may do. A fragment is a
/// merge patch over the stored config, so an entry that names one of these may be changing a
/// running assistant even when it does not name the runtime.
const POWER_KEYS: [&str; 4] = ["runtime", "autoApprove", "systemPrompt", "provider"];

/// Agents live at `plugins.llm.config.agents.<name>` in a setup fragment (§host.setup).
fn touches_assistant(value: &Value) -> bool {
    let Some(llm) = value.pointer("/plugins/llm") else {
        return false;
    };
    if llm.is_null() || llm.get("enabled").and_then(Value::as_bool) == Some(false) {
        return true;
    }
    let Some(config) = llm.get("config") else {
        return false;
    };
    if config.is_null() {
        return true;
    }
    let Some(agents) = config.get("agents") else {
        return false;
    };
    // A null or a non-object here replaces every agent, the assistant among them.
    let Some(agents) = agents.as_object() else {
        return true;
    };
    agents.values().any(|agent| match agent.as_object() {
        // A null removes the agent, which may be the assistant itself.
        None => true,
        Some(entry) => POWER_KEYS.iter().any(|key| entry.contains_key(*key)),
    })
}

/// The declarations frozen at open, in name order. `bytes` is what a send declares.
#[derive(Clone, Debug)]
pub struct Manifest {
    tools: Vec<Frozen>,
    bytes: String,
}

#[derive(Clone, Debug)]
struct Frozen {
    module: String,
    decl: ToolDecl,
}

impl Manifest {
    /// Serving tools only, sorted by name. A module that is off is left out.
    pub fn freeze(tools: &ToolRegistry) -> Self {
        let mut rows: Vec<Frozen> = tools
            .listed()
            .into_iter()
            .filter(|row| row.serving)
            .map(|row| Frozen { module: row.module, decl: row.decl })
            .collect();
        rows.sort_by(|left, right| left.decl.name.cmp(&right.decl.name));
        let bytes = serde_json::to_string(&wire_tools(&rows)).unwrap_or_else(|_| "[]".to_string());
        Self { tools: rows, bytes }
    }

    pub fn bytes(&self) -> &str {
        &self.bytes
    }

    fn get(&self, name: &str) -> Option<&Frozen> {
        self.tools.iter().find(|tool| tool.decl.name == name)
    }

    fn modules(&self) -> BTreeSet<String> {
        self.tools.iter().map(|tool| tool.module.clone()).collect()
    }

    fn specs(&self) -> Vec<ToolSpec> {
        self.tools
            .iter()
            .map(|tool| ToolSpec {
                name: tool.decl.name.clone(),
                description: tool.decl.description.clone(),
                schema: tool.decl.schema.clone(),
            })
            .collect()
    }

    /// What the history files for this freeze (`run.frozen`): every frozen declaration,
    /// binding and answer ceiling included. [Self::from_record] reads it back.
    pub fn record(&self) -> String {
        let tools: Vec<Value> = self
            .tools
            .iter()
            .map(|tool| {
                let binding = match &tool.decl.binding {
                    ToolBinding::Route { method, path } => json!({ "route": { "method": method, "path": path } }),
                    ToolBinding::Run { action } => json!({ "run": action }),
                    ToolBinding::Handler => json!("handler"),
                };
                json!({
                    "module": tool.module,
                    "name": tool.decl.name,
                    "effect": tool.decl.effect.as_str(),
                    "label": tool.decl.label,
                    "description": tool.decl.description,
                    "schema": tool.decl.schema,
                    "binding": binding,
                    "answer": { "keep": tool.decl.answer.keep, "maxBytes": tool.decl.answer.max_bytes },
                })
            })
            .collect();
        json!({ "v": 1, "tools": tools }).to_string()
    }

    /// Read a [Self::record] back. None for anything it did not write: the caller refuses
    /// rather than guess (`assistant.freeze`). The `mode` a record filed while assistants
    /// had a code mode is not read.
    pub fn from_record(text: &str) -> Option<Self> {
        let record: Value = serde_json::from_str(text).ok()?;
        if record.get("v")?.as_u64()? != 1 {
            return None;
        }
        let mut rows = Vec::new();
        for tool in record.get("tools")?.as_array()? {
            let text = |key: &str| tool.get(key).and_then(Value::as_str).map(str::to_string);
            let effect = match tool.get("effect")?.as_str()? {
                "read" => ToolEffect::Read,
                "operate" => ToolEffect::Operate,
                "configure" => ToolEffect::Configure,
                "exec" => ToolEffect::Exec,
                "secret" => ToolEffect::Secret,
                _ => return None,
            };
            let binding = match tool.get("binding")? {
                Value::String(word) if word == "handler" => ToolBinding::Handler,
                Value::Object(obj) => match (obj.get("route"), obj.get("run")) {
                    (Some(route), None) => ToolBinding::Route {
                        method: route.get("method")?.as_str()?.to_string(),
                        path: route.get("path")?.as_str()?.to_string(),
                    },
                    (None, Some(Value::String(action))) => ToolBinding::Run { action: action.clone() },
                    _ => return None,
                },
                _ => return None,
            };
            let answer = tool.get("answer")?;
            let keep = answer
                .get("keep")?
                .as_array()?
                .iter()
                .map(|pointer| pointer.as_str().map(str::to_string))
                .collect::<Option<Vec<String>>>()?;
            let max_bytes = usize::try_from(answer.get("maxBytes")?.as_u64()?).ok()?;
            rows.push(Frozen {
                module: text("module")?,
                decl: ToolDecl {
                    name: text("name")?,
                    effect,
                    label: text("label")?,
                    description: text("description")?,
                    schema: tool.get("schema")?.clone(),
                    binding,
                    answer: DeclAnswer { keep, max_bytes },
                },
            });
        }
        rows.sort_by(|left, right| left.decl.name.cmp(&right.decl.name));
        let bytes = serde_json::to_string(&wire_tools(&rows)).ok()?;
        Some(Self { tools: rows, bytes })
    }
}

fn wire_tools(rows: &[Frozen]) -> Vec<Value> {
    rows.iter()
        .map(|tool| {
            json!({
                "name": tool.decl.name,
                "module": tool.module,
                "effect": tool.decl.effect.as_str(),
                "description": tool.decl.description,
                "schema": tool.decl.schema,
            })
        })
        .collect()
}

struct Live {
    manifest: Mutex<Manifest>,
    policy: Mutex<Policy>,
    /// Calls this send denied because nobody was there to approve them.
    needed: Mutex<Vec<Value>>,
    surface: Surface,
}

impl Live {
    fn new(manifest: Manifest, surface: Surface, policy: Policy) -> Self {
        Self {
            manifest: Mutex::new(manifest),
            policy: Mutex::new(policy),
            needed: Mutex::new(Vec::new()),
            surface,
        }
    }

    /// What `assistant/context` says about this freeze against the registry now.
    fn facts(&self, tools: &ToolRegistry) -> Value {
        let facts = status_facts(self, tools);
        json!({
            "toolsCurrent": facts.missing.is_empty(),
            "missing": facts.missing,
            "off": facts.off,
            "changed": changed_of(self, tools),
        })
    }
}

enum Decision {
    Approve,
    Deny(String),
    Cancel,
}

enum SecretEnd {
    Stored,
    Declined,
    Cancelled,
}

/// How many headless secret requests wait at once; past it the oldest is let go.
const HEADLESS_KEPT: usize = 32;

struct SecretRequest {
    run_id: i64,
    name: String,
    rev: u64,
    fields: Value,
    tx: Option<oneshot::Sender<SecretEnd>>,
}

struct Park {
    run_id: i64,
    tx: oneshot::Sender<Decision>,
}

/// A page call waiting on the window: the envelope the model reads goes back on `tx`.
struct PagePark {
    run_id: i64,
    tx: oneshot::Sender<Value>,
}

/// What a page call answers when a Stop or the reader leaving ends it.
fn page_cancelled() -> Value {
    json!({"ok": false, "code": "cancelled", "error": "cancelled"})
}

/// Parked calls and the open conversations, shared by the loop and `assistant/calls`.
pub struct Board {
    next: AtomicU64,
    parked: Mutex<HashMap<String, Park>>,
    pages: Mutex<HashMap<String, PagePark>>,
    secrets: Mutex<HashMap<String, SecretRequest>>,
    live: Mutex<HashMap<i64, Arc<Live>>>,
    /// The conversation each agent last sent on, per surface. A scope holds one open
    /// conversation, so the one it sent on before is closed.
    scopes: Mutex<HashMap<(String, Surface), i64>>,
    /// What a data_ask runs on, set once where the llm routes mount.
    data: OnceLock<crate::llm_db::DataAsk>,
    /// The db agent runs data_ask calls have under way, by the assistant run that asked: Stop
    /// ends them with it.
    asks: Mutex<Vec<(i64, Arc<CancelFlag>)>>,
}

impl Board {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            next: AtomicU64::new(1),
            parked: Mutex::new(HashMap::new()),
            pages: Mutex::new(HashMap::new()),
            secrets: Mutex::new(HashMap::new()),
            live: Mutex::new(HashMap::new()),
            scopes: Mutex::new(HashMap::new()),
            data: OnceLock::new(),
            asks: Mutex::new(Vec::new()),
        })
    }

    /// Serve data_ask on these db agents and consoles (once; a second call is ignored).
    pub fn serve_data(&self, data: crate::llm_db::DataAsk) {
        let _ = self.data.set(data);
    }

    pub fn open(
        &self,
        run_id: i64,
        tools: &ToolRegistry,
        surface: Surface,
        policy: Policy,
    ) {
        self.hold(run_id, Manifest::freeze(tools), surface, policy);
    }

    /// Hold a conversation on a freeze it already has: one read back from the history.
    pub fn hold(&self, run_id: i64, manifest: Manifest, surface: Surface, policy: Policy) {
        let live = Arc::new(Live::new(manifest, surface, policy));
        self.live.lock().unwrap_or_else(|e| e.into_inner()).insert(run_id, live);
    }

    /// Drop a conversation this process holds: its freeze could not be filed, or it closed.
    fn release(&self, run_id: i64) {
        self.live.lock().unwrap_or_else(|e| e.into_inner()).remove(&run_id);
    }

    /// `agent` now sends on `run_id` from `surface`. The conversation that scope sent on
    /// before is closed and its freeze is filed (`run.frozen`), so the process stops holding
    /// it; only a remembered operate goes with it, as after a restart. A run that still has a
    /// parked call stays held.
    pub fn settle(&self, agent: &str, surface: Surface, run_id: i64) {
        let previous = self
            .scopes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert((agent.to_string(), surface), run_id);
        let Some(previous) = previous.filter(|previous| *previous != run_id) else {
            return;
        };
        let parked = self
            .parked
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .any(|park| park.run_id == previous);
        if !parked {
            self.release(previous);
        }
    }

    /// How many conversations this process holds.
    pub fn held(&self) -> usize {
        self.live.lock().unwrap_or_else(|e| e.into_inner()).len()
    }

    /// The record [Manifest::record] makes of a conversation this process holds.
    pub fn record_of(&self, run_id: i64) -> Option<String> {
        let live = self.live.lock().unwrap_or_else(|e| e.into_inner()).get(&run_id).cloned()?;
        let manifest = live.manifest.lock().unwrap_or_else(|e| e.into_inner());
        Some(manifest.record())
    }

    /// Whether this process still holds a conversation's freeze.
    pub fn holds(&self, run_id: i64) -> bool {
        self.live.lock().unwrap_or_else(|e| e.into_inner()).contains_key(&run_id)
    }

    /// Open a conversation, or keep its freeze and take this send's policy.
    /// An operate approval the conversation already remembered stays.
    pub fn begin(
        &self,
        run_id: i64,
        tools: &ToolRegistry,
        surface: Surface,
        mut policy: Policy,
    ) {
        let existing = self.live.lock().unwrap_or_else(|e| e.into_inner()).get(&run_id).cloned();
        if let Some(live) = existing {
            {
                let mut held = live.policy.lock().unwrap_or_else(|e| e.into_inner());
                policy.auto_operate |= held.auto_operate;
                *held = policy;
            }
            live.needed.lock().unwrap_or_else(|e| e.into_inner()).clear();
            return;
        }
        self.open(run_id, tools, surface, policy);
    }

    /// The calls the latest send denied for lack of a human.
    pub fn needed(&self, run_id: i64) -> Vec<Value> {
        let Some(live) = self.live.lock().unwrap_or_else(|e| e.into_inner()).get(&run_id).cloned() else {
            return Vec::new();
        };
        let needed = live.needed.lock().unwrap_or_else(|e| e.into_inner());
        needed.clone()
    }

    /// What `assistant/context` says about a conversation this process still holds.
    pub fn facts(&self, run_id: i64, tools: &ToolRegistry) -> Option<Value> {
        let live = self.live.lock().unwrap_or_else(|e| e.into_inner()).get(&run_id).cloned()?;
        Some(live.facts(tools))
    }

    /// Whether this conversation already remembers operate, so a new run can keep it.
    pub fn remembered_operate(&self, run_id: i64) -> bool {
        let Some(live) = self.live.lock().unwrap_or_else(|e| e.into_inner()).get(&run_id).cloned() else {
            return false;
        };
        let operate = live.policy.lock().unwrap_or_else(|e| e.into_inner()).auto_operate;
        operate
    }

    pub fn manifest_bytes(&self, run_id: i64) -> Option<String> {
        let live = self.live.lock().unwrap_or_else(|e| e.into_inner()).get(&run_id).cloned()?;
        let manifest = live.manifest.lock().unwrap_or_else(|e| e.into_inner());
        Some(manifest.bytes.clone())
    }

    /// A Stop settles every call this run has parked.
    pub fn cancel_run(&self, run_id: i64) {
        for (asker, cancel) in self.asks.lock().unwrap_or_else(|e| e.into_inner()).iter() {
            if *asker == run_id {
                cancel.request();
            }
        }
        let mut parked = self.parked.lock().unwrap_or_else(|e| e.into_inner());
        let ids: Vec<String> = parked
            .iter()
            .filter(|(_, park)| park.run_id == run_id)
            .map(|(id, _)| id.clone())
            .collect();
        for id in ids {
            if let Some(park) = parked.remove(&id) {
                let _ = park.tx.send(Decision::Cancel);
            }
        }
        drop(parked);
        let mut pages = self.pages.lock().unwrap_or_else(|e| e.into_inner());
        let page_ids: Vec<String> = pages
            .iter()
            .filter(|(_, park)| park.run_id == run_id)
            .map(|(id, _)| id.clone())
            .collect();
        for id in page_ids {
            if let Some(park) = pages.remove(&id) {
                let _ = park.tx.send(page_cancelled());
            }
        }
        drop(pages);
        let mut secrets = self.secrets.lock().unwrap_or_else(|e| e.into_inner());
        let secret_ids: Vec<String> = secrets
            .iter()
            .filter(|(_, request)| request.run_id == run_id && request.tx.is_some())
            .map(|(id, _)| id.clone())
            .collect();
        for id in secret_ids {
            if let Some(request) = secrets.remove(&id) {
                if let Some(tx) = request.tx {
                    let _ = tx.send(SecretEnd::Cancelled);
                }
            }
        }
    }

    fn forget(&self, id: &str) {
        self.parked.lock().unwrap_or_else(|e| e.into_inner()).remove(id);
        self.pages.lock().unwrap_or_else(|e| e.into_inner()).remove(id);
    }

    /// File a request nobody is there to answer (a headless run): the Secrets page answers it
    /// later through `#secrets?req=`. One request per name: a second ask for a name still waiting
    /// keeps its id and takes the newer fields. The newest HEADLESS_KEPT are kept.
    fn file_headless(&self, run_id: i64, name: &str, rev: u64, fields_of: impl FnOnce(&str) -> Value) -> String {
        let mut secrets = self.secrets.lock().unwrap_or_else(|e| e.into_inner());
        let same = secrets.iter().find(|(_, request)| request.tx.is_none() && request.name == name).map(|(id, request)| (id.clone(), request.rev));
        let (id, rev) = match same {
            Some(found) => found,
            None => {
                let mut kept: Vec<u64> = secrets
                    .iter()
                    .filter(|(_, request)| request.tx.is_none())
                    .filter_map(|(id, _)| id.parse().ok())
                    .collect();
                kept.sort_unstable();
                let over = (kept.len() + 1).saturating_sub(HEADLESS_KEPT);
                for oldest in kept.into_iter().take(over) {
                    secrets.remove(&oldest.to_string());
                }
                (self.next.fetch_add(1, Ordering::Relaxed).to_string(), rev)
            }
        };
        let fields = fields_of(&id);
        secrets.insert(id.clone(), SecretRequest { run_id, name: name.to_string(), rev, fields, tx: None });
        id
    }

    /// The public fields of an open secret request. No value.
    pub fn secret_fields(&self, id: &str) -> Option<Value> {
        self.secrets.lock().unwrap_or_else(|e| e.into_inner()).get(id).map(|request| request.fields.clone())
    }

    /// The surface's decision. A call that is not parked is 409 `idle`.
    pub fn decide(&self, id: &str, body: &Map<String, Value>) -> Result<(), Refusal> {
        if self.pages.lock().unwrap_or_else(|e| e.into_inner()).contains_key(id) {
            return self.decide_page(id, body);
        }
        // A page answer whose call already ended (a Stop, the run settled) is late, not wrong.
        if matches!(body.get("decision").and_then(Value::as_str), Some("result" | "error")) {
            return Err(Refusal { status: 409, code: "idle", error: "that call is not waiting".into() });
        }
        if PAGE_KEYS.iter().any(|key| body.contains_key(*key)) {
            return Err(Refusal {
                status: 400,
                code: "args.invalid",
                error: "result, error, code and actions answer a page call".into(),
            });
        }
        if self.secrets.lock().unwrap_or_else(|e| e.into_inner()).contains_key(id) {
            return self.decide_secret(id, body);
        }
        let decision = match body.get("decision").and_then(Value::as_str) {
            Some("approve") => Decision::Approve,
            Some("deny") => {
                let note = match body.get("note") {
                    None => "denied".to_string(),
                    Some(Value::String(text)) if !text.trim().is_empty() => text.trim().to_string(),
                    Some(Value::String(_)) => "denied".to_string(),
                    Some(_) => {
                        return Err(Refusal { status: 400, code: "args.invalid", error: "note must be a string".into() })
                    }
                };
                Decision::Deny(note)
            }
            Some(_) => {
                return Err(Refusal {
                    status: 400,
                    code: "args.invalid",
                    error: "decision must be approve or deny".into(),
                })
            }
            None => {
                return Err(Refusal { status: 400, code: "args.invalid", error: "decision is required".into() })
            }
        };
        if let Some(remember) = body.get("remember") {
            let word = remember.as_str().ok_or_else(|| Refusal {
                status: 400,
                code: "args.invalid",
                error: "remember must be a string".into(),
            })?;
            if word != "operate" {
                return Err(Refusal {
                    status: 400,
                    code: "args.invalid",
                    error: "remember can name only operate".into(),
                });
            }
            if !matches!(decision, Decision::Approve) {
                return Err(Refusal {
                    status: 400,
                    code: "args.invalid",
                    error: "remember belongs to an approval".into(),
                });
            }
        }
        let park = self
            .parked
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(id)
            .ok_or_else(|| Refusal { status: 409, code: "idle", error: "that call is not waiting".into() })?;
        if body.get("remember").and_then(Value::as_str) == Some("operate") {
            if let Some(live) = self.live.lock().unwrap_or_else(|e| e.into_inner()).get(&park.run_id) {
                live.policy.lock().unwrap_or_else(|e| e.into_inner()).auto_operate = true;
            }
        }
        let _ = park.tx.send(decision);
        Ok(())
    }

    /// The window's answer to a page call: `{decision: "result", result}` or
    /// `{decision: "error", error, code?, actions?}`, 16 KiB at most.
    fn decide_page(&self, id: &str, body: &Map<String, Value>) -> Result<(), Refusal> {
        let envelope = page::envelope_of(body).map_err(|error| Refusal { status: 400, code: "args.invalid", error })?;
        let park = self
            .pages
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(id)
            .ok_or_else(|| Refusal { status: 409, code: "idle", error: "that call is not waiting".into() })?;
        let _ = park.tx.send(envelope);
        Ok(())
    }

    fn decide_secret(&self, id: &str, body: &Map<String, Value>) -> Result<(), Refusal> {
        if body.contains_key("remember") || body.contains_key("note") {
            return Err(Refusal {
                status: 400,
                code: "args.invalid",
                error: "a secret request takes stored or declined".into(),
            });
        }
        let decision = body.get("decision").and_then(Value::as_str);
        let end = match decision {
            Some("declined") => SecretEnd::Declined,
            Some("stored") => SecretEnd::Stored,
            Some("approve") | Some("deny") => {
                return Err(Refusal {
                    status: 400,
                    code: "args.invalid",
                    error: "a secret request takes stored or declined".into(),
                })
            }
            _ => {
                return Err(Refusal {
                    status: 400,
                    code: "args.invalid",
                    error: "decision must be stored or declined".into(),
                })
            }
        };
        let (name, rev) = {
            let secrets = self.secrets.lock().unwrap_or_else(|e| e.into_inner());
            let Some(request) = secrets.get(id) else {
                return Err(Refusal { status: 409, code: "idle", error: "that call is not waiting".into() });
            };
            (request.name.clone(), request.rev)
        };
        if matches!(end, SecretEnd::Stored) {
            let moved = swiss_core::secure::secretstore::vault_rev() > rev;
            let held = swiss_core::secure::secretstore::vault_has(&name);
            if !moved || !held {
                return Err(Refusal { status: 409, code: "refused", error: secrets::VAULT_UNCHANGED.into() });
            }
        }
        let request = self
            .secrets
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(id)
            .ok_or_else(|| Refusal { status: 409, code: "idle", error: "that call is not waiting".into() })?;
        if let Some(tx) = request.tx {
            let _ = tx.send(end);
        }
        Ok(())
    }
}

/// GET /api/llm/assistant/requests/{id}. The fields the human needs, never a value.
pub async fn secret_request(Path(id): Path<String>, Extension(board): Extension<Arc<Board>>) -> Response {
    match board.secret_fields(&id) {
        Some(fields) => swiss_host::reply::admin_json(StatusCode::OK, fields),
        None => admin_error_code(StatusCode::NOT_FOUND, "idle", "no such request"),
    }
}

/// POST /api/llm/assistant/calls/{id}
pub async fn decide(Path(id): Path<String>, Extension(board): Extension<Arc<Board>>, bytes: Bytes) -> Response {
    let body = match object_body(&bytes, &["decision", "note", "remember", "result", "error", "code", "actions"]) {
        Ok(body) => body,
        Err(error) => return admin_error_code(StatusCode::BAD_REQUEST, "args.invalid", &error),
    };
    match board.decide(&id, &body) {
        Ok(()) => swiss_host::reply::admin_json(StatusCode::OK, json!({ "ok": true })),
        Err(refusal) => {
            let status = StatusCode::from_u16(refusal.status).unwrap_or(StatusCode::BAD_REQUEST);
            admin_error_code(status, refusal.code, &refusal.error)
        }
    }
}

/// The keys only a page call's answer carries.
const PAGE_KEYS: [&str; 4] = ["result", "error", "code", "actions"];

fn object_body(bytes: &[u8], allowed: &[&str]) -> Result<Map<String, Value>, String> {
    if bytes.iter().all(u8::is_ascii_whitespace) {
        return Err("the body must be a JSON object".into());
    }
    let map = match serde_json::from_slice::<Value>(bytes) {
        Ok(Value::Object(map)) => map,
        Ok(_) => return Err("the body must be a JSON object".into()),
        Err(err) => return Err(format!("the body is not JSON: {err}")),
    };
    if let Some(key) = map.keys().find(|key| !allowed.contains(&key.as_str())) {
        return Err(format!("the body has no {key:?} field"));
    }
    Ok(map)
}

/// Assistant sends under way in this process, one per toolbox alive (SPEC §host.port): a
/// gateway moving to another port waits for none to be left, so the send that asked for the
/// move answers before the gateway goes.
static SENDS: AtomicUsize = AtomicUsize::new(0);

pub fn sends_under_way() -> usize {
    SENDS.load(Ordering::SeqCst)
}

/// One count in [`SENDS`] for as long as the toolbox that holds it.
struct SendCount;

impl SendCount {
    fn new() -> Self {
        SENDS.fetch_add(1, Ordering::SeqCst);
        SendCount
    }
}

impl Drop for SendCount {
    fn drop(&mut self) {
        SENDS.fetch_sub(1, Ordering::SeqCst);
    }
}

struct Arm {
    board: Arc<Board>,
    id: String,
    live: bool,
}

impl Drop for Arm {
    fn drop(&mut self) {
        if self.live {
            self.board.forget(&self.id);
        }
    }
}

/// The loop's toolbox: the frozen set, and a park when the effect is not covered.
pub struct AssistantTools {
    board: Arc<Board>,
    tools: Arc<ToolRegistry>,
    run_id: i64,
    caller: String,
    frames: mpsc::UnboundedSender<Value>,
    /// The agent and model a secret request names as the asker.
    asker: Option<(String, String)>,
    /// The page in front as this send named it (the window's), recorded with the user turn.
    page: Option<Value>,
    _send: SendCount,
}

impl AssistantTools {
    pub fn new(
        board: Arc<Board>,
        tools: Arc<ToolRegistry>,
        run_id: i64,
        frames: mpsc::UnboundedSender<Value>,
    ) -> Self {
        Self {
            board,
            tools,
            caller: format!("assistant:{run_id}"),
            run_id,
            frames,
            asker: None,
            page: None,
            _send: SendCount::new(),
        }
    }

    /// The page in front as the window's send names it (null for none).
    pub fn on_page(mut self, page: Value) -> Self {
        self.page = Some(page);
        self
    }

    /// Name the agent and model a secret request says asked (the dialog's "Asked by" line).
    pub fn asked_by(mut self, agent: &str, model: &str) -> Self {
        self.asker = Some((agent.to_string(), model.to_string()));
        self
    }

    fn live(&self) -> Option<Arc<Live>> {
        self.board.live.lock().unwrap_or_else(|e| e.into_inner()).get(&self.run_id).cloned()
    }

    /// A page call (window only): park it, hand the window a `page` frame, and give the model
    /// what the window answers. No approval: it changes only what this browser shows.
    async fn page_call(&self, name: &str, args: &Value) -> ToolAnswer {
        let args = match page::checked_args(name, args) {
            Ok(args) => args,
            Err(error) => return answer_value(&json!({"ok": false, "code": "args.invalid", "error": error})),
        };
        let id = self.board.next.fetch_add(1, Ordering::Relaxed).to_string();
        let (tx, rx) = oneshot::channel();
        self.board
            .pages
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id.clone(), PagePark { run_id: self.run_id, tx });
        let _ = self.frames.send(json!({ "sse": "page", "id": id, "name": name, "args": args }));
        let mut arm = Arm { board: self.board.clone(), id, live: true };
        let envelope = rx.await.unwrap_or_else(|_| page_cancelled());
        arm.live = false;
        answer_value(&envelope)
    }

    async fn secret_call(&self, args: &Value, live: &Live) -> ToolAnswer {
        let ask = match secrets::parse(args) {
            Ok(ask) => ask,
            Err(error) => {
                return answer_value(&json!({"ok": false, "code": "args.invalid", "error": error}));
            }
        };
        if ask.keep && swiss_core::secure::secretstore::vault_has(&ask.name) {
            return answer_value(&secrets::answered(&ask.name, "exists"));
        }
        let rev = swiss_core::secure::secretstore::vault_rev();
        let exists = swiss_core::secure::secretstore::vault_has(&ask.name);
        let asker = secrets::Asker {
            run_id: self.run_id,
            agent: self.asker.as_ref().map(|(agent, _)| agent.as_str()),
            model: self.asker.as_ref().map(|(_, model)| model.as_str()),
        };
        let human = live.policy.lock().unwrap_or_else(|e| e.into_inner()).human;
        if !human {
            let id = self.board.file_headless(self.run_id, &ask.name, rev, |id| secrets::fields(id, &ask, exists, &asker));
            let mut needed = live.needed.lock().unwrap_or_else(|e| e.into_inner());
            if !needed.iter().any(|item| item["id"] == id.as_str()) {
                needed.push(json!({
                    "id": id,
                    "tool": "swiss_secret_request",
                    "effect": "secret",
                    "name": ask.name,
                }));
            }
            return answer_value(&secrets::answered(&ask.name, "pending"));
        }
        let id = self.board.next.fetch_add(1, Ordering::Relaxed).to_string();
        let fields = secrets::fields(&id, &ask, exists, &asker);
        let (tx, rx) = oneshot::channel();
        self.board.secrets.lock().unwrap_or_else(|e| e.into_inner()).insert(
            id.clone(),
            SecretRequest { run_id: self.run_id, name: ask.name.clone(), rev, fields: fields.clone(), tx: Some(tx) },
        );
        let mut frame = fields;
        frame["sse"] = json!("secret");
        let _ = self.frames.send(frame);
        let end = rx.await.unwrap_or(SecretEnd::Cancelled);
        let status = match end {
            SecretEnd::Stored => "stored",
            SecretEnd::Declined => "declined",
            SecretEnd::Cancelled => {
                return answer_value(&json!({"ok": false, "code": "cancelled", "error": "cancelled"}));
            }
        };
        answer_value(&secrets::answered(&ask.name, status))
    }

    /// data_ask (SPEC §llm.assistant): checked as every call is, then run here instead of by
    /// the data module's handler, so the db agent's `db` frames ride this conversation's
    /// stream, each tagged with its connection.
    async fn data_call(&self, args: &Value, frozen: &ToolDecl) -> Value {
        let decl = match self.tools.checked(crate::llm_db::DATA_ASK, args, Some(frozen)) {
            Ok(decl) => decl,
            Err(refused) => return refused,
        };
        let conn = args["conn"].as_str().unwrap_or_default().to_string();
        let question = args["question"].as_str().unwrap_or_default();
        if conn.is_empty() || question.trim().is_empty() {
            let at = if conn.is_empty() { "/conn" } else { "/question" };
            return json!({"ok": false, "code": "args.invalid", "error": at});
        }
        let Some(data) = self.board.data.get().cloned() else {
            return tool_error("failed", "no db agent runtime serves data_ask in this process");
        };
        let cancel = CancelFlag::new();
        self.board.asks.lock().unwrap_or_else(|e| e.into_inner()).push((self.run_id, cancel.clone()));
        let frames = self.frames.clone();
        let tagged = conn.clone();
        let result = data
            .ask(&conn, question, self.run_id, cancel.clone(), move |mut frame| {
                frame["sse"] = json!("db");
                frame["conn"] = json!(tagged);
                let _ = frames.send(frame);
            })
            .await;
        self.board.asks.lock().unwrap_or_else(|e| e.into_inner()).retain(|(_, flag)| !Arc::ptr_eq(flag, &cancel));
        ToolRegistry::answered(&decl, result)
    }

    /// One call through the whole pipeline (SPEC §llm.assistant): the power check, secret
    /// requests, page calls, the frozen manifest, effect and approval, data_ask, the registry
    /// as this run's actor.
    async fn run_tool(&self, name: &str, args: &Value) -> ToolAnswer {
        let Some(live) = self.live() else {
            return answer_value(&json!({"ok": false, "code": "failed", "error": "the conversation is gone"}));
        };
        if power_refusal(name, args) {
            return answer_value(&json!({
                "ok": false,
                "code": "assistant.self",
                "error": "that would change the assistant's own power"
            }));
        }
        if name == "swiss_secret_request" {
            return self.secret_call(args, &live).await;
        }
        if live.surface == Surface::Window && page::is_page_tool(name) {
            return self.page_call(name, args).await;
        }
        let frozen = {
            let manifest = live.manifest.lock().unwrap_or_else(|e| e.into_inner());
            match manifest.get(name) {
                Some(tool) => tool.decl.clone(),
                None => {
                    return answer_value(&json!({
                        "ok": false,
                        "code": "tool.unknown",
                        "error": format!("no tool {name}")
                    }));
                }
            }
        };
        let effect = frozen.effect;
        let module = live
            .manifest
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(name)
            .map(|tool| tool.module.clone())
            .unwrap_or_default();
        let policy = live.policy.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if parks(effect, &policy) {
            if !policy.human {
                live.needed.lock().unwrap_or_else(|e| e.into_inner()).push(json!({
                    "tool": name,
                    "effect": effect.as_str(),
                    "args": args,
                }));
                return answer_value(&json!({"ok": false, "code": "denied", "error": NO_HUMAN}));
            }
            let id = self.board.next.fetch_add(1, Ordering::Relaxed).to_string();
            let (tx, rx) = oneshot::channel();
            self.board.parked.lock().unwrap_or_else(|e| e.into_inner()).insert(
                id.clone(),
                Park { run_id: self.run_id, tx },
            );
            let mut frame = json!({
                "id": id,
                "tool": name,
                "module": module,
                "effect": effect.as_str(),
                "label": frozen.label,
                "args": args,
            });
            if name == "swiss_config_apply" {
                if let Some(plan_id) = args.get("planId").and_then(Value::as_str) {
                    if let Some(diff) = plans::diff_of(plan_id) {
                        frame["diff"] = diff;
                    }
                }
            } else if name == "swiss_config_remove" {
                if let Some(diff) = plans::preview_remove(args).await {
                    frame["diff"] = diff;
                }
            }
            let _ = self.frames.send(frame);
            let mut arm = Arm { board: self.board.clone(), id, live: true };
            let decision = rx.await.unwrap_or(Decision::Cancel);
            arm.live = false;
            match decision {
                Decision::Approve => {}
                Decision::Deny(note) => {
                    return answer_value(&json!({"ok": false, "code": "denied", "error": note}));
                }
                Decision::Cancel => {
                    return answer_value(&json!({"ok": false, "code": "cancelled", "error": "cancelled"}));
                }
            }
        }
        if name == crate::llm_db::DATA_ASK {
            return answer_value(&self.data_call(args, &frozen).await);
        }
        let mut envelope = self.tools.call(name, args, &self.caller, Some(&frozen)).await;
        if name == "swiss_status" && envelope.get("ok") == Some(&json!(true)) {
            patch_status(&mut envelope, &status_facts(&live, &self.tools));
        }
        answer_value(&envelope)
    }
}

#[async_trait]
impl Toolbox for AssistantTools {
    fn specs(&self) -> Vec<ToolSpec> {
        let Some(live) = self.live() else {
            return Vec::new();
        };
        let manifest = live.manifest.lock().unwrap_or_else(|e| e.into_inner());
        let mut specs: Vec<ToolSpec> = manifest
            .tools
            .iter()
            .map(|tool| ToolSpec {
                name: tool.decl.name.clone(),
                description: tool.decl.description.clone(),
                schema: tool.decl.schema.clone(),
            })
            .collect();
        if live.surface == Surface::Window {
            specs.extend(page::specs());
        }
        specs
    }

    fn turn_context(&self) -> Option<Value> {
        let live = self.live()?;
        // The approval this turn ran under, so the next send knows what the model was told.
        let approval = live.policy.lock().unwrap_or_else(|e| e.into_inner()).approval();
        let manifest = live.manifest.lock().unwrap_or_else(|e| e.into_inner());
        let mut names: Vec<&str> = manifest.tools.iter().map(|tool| tool.decl.name.as_str()).collect();
        if live.surface == Surface::Window {
            names.extend(page::NAMES);
        }
        let mut context = json!({ "tools": names, "approval": approval });
        if let Some(page) = &self.page {
            context["page"] = page.clone();
        }
        Some(context)
    }

    async fn call(&mut self, name: &str, args: &Value) -> ToolAnswer {
        self.run_tool(name, args).await
    }
}

/// Whether a call waits for a human. `configure` and `exec` run only where the policy allows
/// them: a CLI run's flags, or a window send asking for Full access. A secret always waits.
fn parks(effect: ToolEffect, policy: &Policy) -> bool {
    match effect {
        ToolEffect::Read => false,
        ToolEffect::Operate => !policy.auto_operate && !policy.allow.contains("operate"),
        ToolEffect::Configure | ToolEffect::Exec => !policy.allow.contains(effect.as_str()),
        ToolEffect::Secret => true,
    }
}

struct StatusFacts {
    missing: Vec<String>,
    off: Vec<String>,
    approval: Vec<String>,
}

fn status_facts(live: &Live, tools: &ToolRegistry) -> StatusFacts {
    let manifest = live.manifest.lock().unwrap_or_else(|e| e.into_inner());
    let frozen = manifest.modules();
    let mut serving_now: BTreeSet<String> = BTreeSet::new();
    let mut off = BTreeSet::new();
    for row in tools.listed() {
        if row.serving {
            serving_now.insert(row.module);
        }
    }
    for module in &frozen {
        if !serving_now.contains(module) {
            off.insert(module.clone());
        }
    }
    let missing: Vec<String> = serving_now.difference(&frozen).cloned().collect();
    StatusFacts {
        missing,
        off: off.into_iter().collect(),
        approval: live.policy.lock().unwrap_or_else(|e| e.into_inner()).approval(),
    }
}

fn patch_status(envelope: &mut Value, facts: &StatusFacts) {
    let Some(result) = envelope.get_mut("result").and_then(Value::as_object_mut) else {
        return;
    };
    result.insert("toolsCurrent".into(), json!(facts.missing.is_empty()));
    result.insert("missing".into(), json!(facts.missing));
    result.insert("off".into(), json!(facts.off));
    result.insert("approval".into(), json!(facts.approval));
}

fn changed_of(live: &Live, tools: &ToolRegistry) -> Vec<String> {
    let manifest = live.manifest.lock().unwrap_or_else(|e| e.into_inner());
    let current: HashMap<String, swiss_host::host::ToolDecl> =
        tools.listed().into_iter().map(|row| (row.decl.name.clone(), row.decl)).collect();
    manifest
        .tools
        .iter()
        .filter_map(|frozen| {
            let now = current.get(&frozen.decl.name)?;
            let same = now.effect == frozen.decl.effect
                && now.schema == frozen.decl.schema
                && now.binding == frozen.decl.binding
                && now.answer == frozen.decl.answer;
            if same { None } else { Some(frozen.decl.name.clone()) }
        })
        .collect()
}

pub(crate) fn off_modules(tools: &ToolRegistry) -> Vec<String> {
    let mut modules: BTreeMap<String, bool> = BTreeMap::new();
    for row in tools.listed() {
        let on = modules.entry(row.module).or_insert(false);
        *on |= row.serving;
    }
    modules.into_iter().filter(|(_, on)| !*on).map(|(name, _)| name).collect()
}

fn answer_value(value: &Value) -> ToolAnswer {
    ToolAnswer {
        ok: value.get("ok") == Some(&json!(true)),
        text: value.to_string(),
    }
}

/// The specs a conversation that has not frozen yet would declare.
pub(crate) fn current_specs(tools: &ToolRegistry) -> Vec<ToolSpec> {
    Manifest::freeze(tools)
        .tools
        .iter()
        .map(|tool| ToolSpec {
            name: tool.decl.name.clone(),
            description: tool.decl.description.clone(),
            schema: tool.decl.schema.clone(),
        })
        .collect()
}

/// The snapshot a new conversation freezes from the registry as it stands.
pub(crate) fn snapshot_now(tools: &ToolRegistry, agent: &str, approval: &[String]) -> String {
    let mut modules: BTreeMap<String, bool> = BTreeMap::new();
    for row in tools.listed() {
        let on = modules.entry(row.module).or_insert(false);
        *on |= row.serving;
    }
    let mut serving = Vec::new();
    let mut off = Vec::new();
    for (module, on) in modules {
        if on {
            serving.push(module);
        } else {
            off.push(module);
        }
    }
    let date = chrono::Local::now().format("%Y-%m-%d").to_string();
    snapshot_for(&date, env!("CARGO_PKG_VERSION"), &serving, &off, agent, approval)
}

/// Where a send's freeze comes from (SPEC §llm.assistant): what this process holds, else
/// what the conversation filed when it opened, else (nothing filed) the registry as it
/// stands, filed now so a restart finds it. A filed freeze that cannot be read back stops
/// the send: it is never replaced by the registry.
pub(crate) async fn begin_send(
    board: &Board,
    history: &LlmHistory,
    tools: &ToolRegistry,
    run_id: i64,
    surface: Surface,
    policy: Policy,
) -> Result<(), Refusal> {
    if board.holds(run_id) {
        board.begin(run_id, tools, surface, policy);
        return Ok(());
    }
    if let Some(manifest) = filed_freeze(history, run_id).await? {
        board.hold(run_id, manifest, surface, policy);
        return Ok(());
    }
    let manifest = Manifest::freeze(tools);
    history.set_frozen(run_id, &manifest.record()).await.map_err(|why| Refusal {
        status: 503,
        code: "failed",
        error: format!("the conversation's tools could not be filed: {why}"),
    })?;
    board.hold(run_id, manifest, surface, policy);
    Ok(())
}

/// What the conversation filed when it opened. `Ok(None)`: it filed nothing (it predates
/// the column), so a send may freeze the registry. `Err`: something is filed and cannot be
/// read back, or the store cannot answer; the caller stops rather than guess.
async fn filed_freeze(history: &LlmHistory, run_id: i64) -> Result<Option<Manifest>, Refusal> {
    let unreadable = |error: String| Refusal { status: 409, code: "assistant.freeze", error };
    let Some(text) = history.frozen_of(run_id).await.map_err(|why| unreadable(format!("the conversation's tools could not be read: {why}")))? else {
        return Ok(None);
    };
    match Manifest::from_record(&text) {
        Some(found) => Ok(Some(found)),
        None => Err(unreadable("the conversation's filed tools are not in a form this build reads; start a new conversation".into())),
    }
}

/// The tools a conversation froze, without holding it: this process's freeze, else the one
/// it filed. `Ok(None)` for a conversation that froze nothing.
pub(crate) async fn frozen_view(
    board: &Board,
    history: &LlmHistory,
    run_id: i64,
    tools: &ToolRegistry,
) -> Result<Option<(Vec<ToolSpec>, Value)>, Refusal> {
    let held = board.live.lock().unwrap_or_else(|e| e.into_inner()).get(&run_id).cloned();
    let live = match held {
        Some(live) => live,
        None => match filed_freeze(history, run_id).await? {
            Some(manifest) => Arc::new(Live::new(manifest, Surface::Window, Policy::new(false, Vec::<String>::new()))),
            None => return Ok(None),
        },
    };
    let specs = live.manifest.lock().unwrap_or_else(|e| e.into_inner()).specs();
    Ok(Some((specs, live.facts(tools))))
}

fn refusal_response(refusal: Refusal) -> Response {
    let status = StatusCode::from_u16(refusal.status).unwrap_or(StatusCode::BAD_REQUEST);
    admin_error_code(status, refusal.code, &refusal.error)
}

fn lane_response(why: LaneError) -> Response {
    match why {
        LaneError::Refused { code, message } => crate::llm_api::refuse(code, message),
        LaneError::Unavailable(why) => swiss_host::reply::admin_error(StatusCode::SERVICE_UNAVAILABLE, &why),
    }
}

fn flag_bool(body: &Map<String, Value>, key: &str, default: bool) -> Result<bool, String> {
    match body.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(Value::Bool(value)) => Ok(*value),
        Some(_) => Err(format!("{key} must be a boolean")),
    }
}

fn class_list(body: &Map<String, Value>, key: &str, allowed: &[&str]) -> Result<Vec<String>, String> {
    let Some(value) = body.get(key).filter(|value| !value.is_null()) else {
        return Ok(Vec::new());
    };
    let Some(items) = value.as_array() else {
        return Err(format!("{key} must be a list"));
    };
    let mut out = Vec::new();
    for item in items {
        let Some(word) = item.as_str() else {
            return Err(format!("{key} must be a list of words"));
        };
        if !allowed.contains(&word) {
            return Err(format!("{key} cannot name {word}"));
        }
        if out.iter().any(|have| have == word) {
            return Err(format!("{key} lists {word} twice"));
        }
        out.push(word.to_string());
    }
    Ok(out)
}

/// `POST agents/run/stream` for an assistant agent (SPEC §llm.assistant). `cwd`,
/// `write` and `tools` are refused. `human` false denies an uncovered call at
/// once and lists it on the closing frame as `needsHuman`.
pub(crate) async fn run_stream(
    state: Arc<LlmState>,
    tools: Arc<ToolRegistry>,
    board: Arc<Board>,
    agent: AgentConfig,
    body: Map<String, Value>,
) -> Response {
    for key in ["cwd", "write", "tools"] {
        if body.get(key).is_some_and(|value| !value.is_null()) {
            return crate::llm_api::bad(format!("an assistant run does not take {key}"));
        }
    }
    let prompt = match crate::llm_api::field(&body, "prompt") {
        Ok(Some(prompt)) if prompt.chars().count() <= crate::llm_run::PROMPT_MAX => prompt,
        Ok(Some(_)) => return crate::llm_api::bad(format!("prompt: at most {} characters", crate::llm_run::PROMPT_MAX)),
        Ok(None) => return crate::llm_api::bad("prompt is required: the task the agent works on"),
        Err(why) => return crate::llm_api::bad(why),
    };
    if let Some(refused) = secrets::prompt_refusal(&prompt) {
        return refused.response();
    }
    let named = match crate::llm_api::field(&body, "label") {
        Ok(named) => named,
        Err(why) => return crate::llm_api::bad(why),
    };
    let cont = match flag_bool(&body, "continue", false) {
        Ok(cont) => cont,
        Err(why) => return crate::llm_api::bad(why),
    };
    // The label is the scope's subject. Without one the subject is the prompt's first line,
    // which names a new conversation almost every time, so a continue would silently open one.
    if cont && named.is_none() {
        return crate::llm_api::bad("continue rejoins the conversation a label names: pass a label");
    }
    let label = match named {
        Some(label) => crate::llm_api::clip(&label, 200),
        None => crate::llm_api::clip(prompt.lines().find(|line| !line.trim().is_empty()).unwrap_or("").trim(), 120),
    };
    let human = match flag_bool(&body, "human", true) {
        Ok(human) => human,
        Err(why) => return crate::llm_api::bad(why),
    };
    let yes = match class_list(&body, "yes", &["operate"]) {
        Ok(yes) => yes,
        Err(why) => return crate::llm_api::bad(why),
    };
    let allow = match class_list(&body, "allow", &["configure", "exec"]) {
        Ok(allow) => allow,
        Err(why) => return crate::llm_api::bad(why),
    };
    let config = state.config();
    let chat = match agent.chat(&config.providers) {
        Ok(chat) => chat,
        Err(err) => return crate::llm_api::bad(err),
    }
    .recording(state.history(), Some(&agent.name));
    let Some(history) = state.history() else {
        return swiss_host::reply::admin_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "the llm history is not open: the plugin is off or failed to open its store",
        );
    };
    let cancel = CancelFlag::new();
    let steer = Steer::new();
    steer.close();
    let Some(seat) = state.reserve_seat(seat_key(&agent.name), cancel.clone(), steer) else {
        return crate::llm_api::refuse("busy", "this assistant is already streaming");
    };
    let scope = RunContext {
        task: Some(RUN_TASK.into()),
        subject: Some(label.clone()).filter(|text| !text.is_empty()),
        ..RunContext::default()
    };
    let open_id = if cont {
        within(scope.clone(), history.continuable_open(&agent.name)).await
    } else {
        None
    };
    let base = agent.system_prompt().map(|text| text.into_owned()).unwrap_or_default();
    let lane = match within(
        scope.clone(),
        conversation::join(&history, open_id, &agent.name, agent.runtime.as_str(), &chat, &base),
    )
    .await
    {
        Ok(lane) => lane,
        Err(why) => return lane_response(why),
    };
    let conversation::Lane { mut run, run_id, continued, prior, system: noted } = lane;
    if !seat.attach_run(run_id) {
        run.release();
        return crate::llm_api::refuse("busy", "this assistant is already streaming");
    }
    run.set_cancel(cancel.clone());
    let mut policy = Policy::new(agent.auto_approve.iter().any(|word| word == "operate") || yes.iter().any(|word| word == "operate"), allow);
    if !human {
        policy = policy.headless();
    }
    let approval = policy.approval();
    if let Err(refusal) = begin_send(&board, &history, &tools, run_id, Surface::Cli, policy).await {
        run.release();
        return refusal_response(refusal);
    }
    board.settle(&agent.name, Surface::Cli, run_id);
    let prompt = approval_note(&prompt, &prior, noted.as_deref(), &approval);
    let system = match noted {
        Some(noted) => noted,
        None => opening(&agent, &snapshot_now(&tools, &agent.name, &approval)),
    };
    let session = state.session(&agent, RUN_TASK);
    let (tx, rx) = mpsc::channel::<Event>(crate::llm_api::SSE_FRAMES);
    let (approve_tx, mut approve_rx) = mpsc::unbounded_channel();
    crate::llm_api::sse_send(&tx, "run", json!({
        "runId": run_id, "agent": agent.name, "provider": chat.provider, "model": chat.model,
        "continued": continued, "task": RUN_TASK, "label": label, "human": human,
    }));
    let started = Instant::now();
    let toolbox = AssistantTools::new(board.clone(), tools, run_id, approve_tx).asked_by(&agent.name, &chat.model);
    tokio::spawn(within(scope, async move {
        let mut toolbox = toolbox;
        let mut on_event = crate::llm_api::awaited_sink(&tx, &cancel);
        let driven = {
            let looped = swiss_llm::agent::run_loop_continued(
                &chat, &system, &prior, &prompt, &mut toolbox, true, &session, &mut run, &mut on_event,
            );
            tokio::pin!(looped);
            let mut approvals_open = true;
            loop {
                let frame = async {
                    if approvals_open {
                        approve_rx.recv().await
                    } else {
                        std::future::pending().await
                    }
                };
                tokio::select! {
                    _ = tx.closed(), if !cancel.requested() => {
                        cancel.request();
                        board.cancel_run(run_id);
                    }
                    frame = frame => match frame {
                        Some(frame) => {
                            let mut frame = frame;
                            let event = frame
                                .as_object_mut()
                                .and_then(|obj| obj.remove("sse"))
                                .and_then(|name| name.as_str().map(str::to_string))
                                .unwrap_or_else(|| "approve".to_string());
                            let _ = tx.send(Event::default().event(event).data(frame.to_string())).await;
                        }
                        None => approvals_open = false,
                    },
                    outcome = &mut looped => break outcome,
                }
            }
        };
        if cancel.requested() {
            board.cancel_run(run_id);
        }
        let mut answer = done_frame(driven, &chat, run.id(), started);
        let needed = board.needed(run_id);
        if !needed.is_empty() {
            answer["needsHuman"] = json!(needed);
        }
        drop(seat);
        let _ = tx.send(Event::default().event("done").data(answer.to_string())).await;
    }));
    crate::llm_api::sse_of(rx)
}

fn done_frame(driven: Result<LoopOutcome, String>, chat: &Chat, run_id: Option<i64>, started: Instant) -> Value {
    let ms = started.elapsed().as_millis() as u64;
    let mut answer = match driven {
        Ok(outcome) if outcome.cancelled => json!({
            "ok": false, "cancelled": true, "error": "cancelled", "ms": ms, "turns": outcome.turns,
            "tokensIn": outcome.tokens.input, "tokensOut": outcome.tokens.output,
        }),
        Ok(outcome) => json!({
            "ok": true, "text": outcome.summary, "cut": outcome.cut, "ms": ms, "turns": outcome.turns,
            "provider": chat.provider, "model": chat.model,
            "tokensIn": outcome.tokens.input, "tokensCacheRead": outcome.tokens.cache_read,
            "tokensCacheWrite": outcome.tokens.cache_creation, "tokensOut": outcome.tokens.output,
        }),
        Err(err) => json!({ "ok": false, "error": err, "ms": ms }),
    };
    if let Some(id) = run_id {
        answer["runId"] = json!(id);
    }
    answer
}

/// One send of an open conversation. The system is the agent's prompt and the snapshot.
pub struct Turn<'a> {
    pub chat: &'a Chat,
    pub agent: &'a AgentConfig,
    pub board: &'a Arc<Board>,
    pub tools: Arc<ToolRegistry>,
    pub run_id: i64,
    pub prompt: &'a str,
    pub snapshot: &'a str,
    pub frames: mpsc::UnboundedSender<Value>,
}

pub async fn send(turn: Turn<'_>) -> Result<LoopOutcome, String> {
    let system = opening(turn.agent, turn.snapshot);
    let mut toolbox =
        AssistantTools::new(turn.board.clone(), turn.tools, turn.run_id, turn.frames).asked_by(&turn.agent.name, &turn.chat.model);
    let session = Session::disabled();
    let mut run = RunRecorder::none();
    let mut sink = |_event| {};
    swiss_llm::agent::run_loop(turn.chat, &system, turn.prompt, &mut toolbox, true, &session, &mut run, &mut sink).await
}

/// The prompt in force, then the frozen snapshot, the form `conversation::opened_with` recognizes.
pub fn opening(agent: &AgentConfig, snapshot: &str) -> String {
    let base = agent.system_prompt().map(|text| text.into_owned()).unwrap_or_default();
    if snapshot.is_empty() {
        base
    } else {
        format!("{base}\n\n{snapshot}")
    }
}

/// The snapshot a conversation freezes. The same inputs are the same bytes.
pub fn snapshot_for(
    date: &str,
    build: &str,
    serving: &[String],
    off: &[String],
    agent: &str,
    approval: &[String],
) -> String {
    environment_snapshot(date, build, serving, off, agent, approval)
}
