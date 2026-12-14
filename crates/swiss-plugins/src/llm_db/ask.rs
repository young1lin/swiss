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
//! SPEC §data.agent From the assistant: `data_ask` hands one question to a connection's db
//! agent as a one-shot conversation of its own scope (task `assistant.data`, the connection as
//! subject, the assistant's run as parent). Its writes are staged whatever the Data page's
//! switch says, its consoles are the server-owned ones, and every `db` frame it sends goes to
//! the caller as it happens. The answer comes back as data, with what was staged.

use std::sync::Arc;

use serde_json::{json, Value};
use tokio::sync::mpsc;

use swiss_host::services::tools::tool_error;
use swiss_host::services::RuntimeServices;
use swiss_llm::agent::{AgentConfig, LoopEvent, Runtime};
use swiss_llm::history::{within, CancelFlag, RunContext};
use swiss_llm::LlmState;

use super::routes::{asked, opening};
use super::text::*;
use super::tools::*;
use super::ANSWER_TEXT_MAX;

/// The task a data_ask's conversation files under (SPEC §llm.history).
pub const ASK_TASK: &str = "assistant.data";
/// The tool's name, declared by the data module and run here.
pub const DATA_ASK: &str = "data_ask";
/// The staged statements an answer lists, and the characters it keeps of each.
const STAGED_LISTED: usize = 20;
const STAGED_SQL_MAX: usize = 4_000;
/// The console a statement lands in when the agent names none.
const AGENT_TAB: &str = "Agent";
const NO_AGENT: &str = "no DB agent: add one on the Agents page (runtime db) for data_ask to hand the question to";

/// What a data_ask needs of the llm plugin: its agents and history, the connections, and the
/// console store the Data page reads (never a second one on the same directory).
#[derive(Clone)]
pub struct DataAsk {
    state: Arc<LlmState>,
    services: Arc<RuntimeServices>,
    consoles: Arc<crate::db_consoles::ConsoleStore>,
}

impl DataAsk {
    pub fn new(state: Arc<LlmState>, services: Arc<RuntimeServices>, consoles: Arc<crate::db_consoles::ConsoleStore>) -> Self {
        Self { state, services, consoles }
    }

    /// The db agent a question goes to: the one named `db`, else the first db agent listed.
    pub fn agent(&self) -> Option<String> {
        let config = self.state.config();
        let db = |agent: &AgentConfig| agent.runtime == Runtime::Db;
        if config.agents.get("db").is_some_and(db) {
            return Some("db".to_string());
        }
        config.agents.values().find(|agent| db(agent)).map(|agent| agent.name.clone())
    }

    /// Run the question to its answer. `frames` hears each `db` frame as the agent sends it,
    /// and each of its tool calls as `step` when it starts and `stepDone` when it answers;
    /// `cancel` is the assistant's Stop. Ok is the result the model reads, Err a tool failure.
    pub async fn ask(
        &self,
        conn: &str,
        question: &str,
        parent: i64,
        cancel: Arc<CancelFlag>,
        mut frames: impl FnMut(Value) + Send,
    ) -> Result<Value, Value> {
        let Some(name) = self.agent() else {
            return Err(tool_error("refused", NO_AGENT));
        };
        let agent = self.state.agent(&name).map_err(|why| tool_error("refused", why))?;
        let kind = lease(&self.services.catalog, conn).map_err(|why| tool_error("refused", why))?.1.kind();
        let Some(history) = self.state.history() else {
            return Err(tool_error("failed", "the db agent needs the llm history store; this home has none"));
        };
        let config = self.state.config();
        let chat = agent
            .chat(&config.providers)
            .map_err(|why| tool_error("refused", why))?
            .recording(Some(history), Some(&agent.name));
        let base = agent.system_prompt().map(|prompt| prompt.into_owned()).unwrap_or_default();
        let session = self.state.session(&agent, ASK_TASK);
        let scope = RunContext { task: Some(ASK_TASK.into()), subject: Some(conn.into()), source: None, parent: Some(parent) };
        let services = self.services.clone();
        let consoles = self.consoles.clone();
        within(scope, async move {
            let system = opening(&services.catalog, conn, None, &base, &name, &chat, Writes::Staged).await;
            let prompt = asked(question, &system, &[], &name, &chat, (kind == DbKind::Sql).then_some(Writes::Staged));
            // A one-shot row, reserved before the provider is asked and closed at its outcome.
            let mut run = chat.run_recorder(agent.runtime.as_str());
            run.set_cancel(cancel.clone());
            run.reserve().await;
            if let Some(why) = run.refusal() {
                return Err(tool_error("failed", format!("the db agent's run could not be reserved: {why}")));
            }
            let (tap, mut tapped) = mpsc::unbounded_channel::<Value>();
            let steps = tap.clone();
            let mut tools = DbTools::new(services.catalog.clone(), conn, kind, None).writing(Writes::Staged);
            tools.consoles = Some(consoles);
            tools.tap = Some(tap);
            let mut staged = Vec::new();
            let driven = {
                let mut seen = |frame: Value| {
                    if is_staged(&frame) {
                        staged.push(frame.clone());
                    }
                    frames(frame);
                };
                // The agent's progress, on the same channel as its frames so the two keep their
                // order: a call's tool as it starts, then whether it worked and how long it took.
                // Never its arguments or its answer - a statement, rows - which stay on the Data
                // page and in the model's result.
                let mut on_event = move |event: LoopEvent| {
                    let step = match event {
                        LoopEvent::ToolCall { name, .. } => json!({ "kind": "step", "tool": name }),
                        LoopEvent::ToolResult { name, ok, ms, .. } => json!({ "kind": "stepDone", "tool": name, "ok": ok, "ms": ms }),
                        _ => return,
                    };
                    let _ = steps.send(step);
                };
                let outcome = {
                    let looped = swiss_llm::agent::run_loop(
                        &chat, &system, &prompt, &mut tools, agent.allows_tools(), &session, &mut run, &mut on_event,
                    );
                    tokio::pin!(looped);
                    loop {
                        tokio::select! {
                            Some(frame) = tapped.recv() => seen(frame),
                            outcome = &mut looped => break outcome,
                        }
                    }
                };
                while let Ok(frame) = tapped.try_recv() {
                    seen(frame);
                }
                outcome
            };
            match driven {
                Ok(outcome) if outcome.cancelled => Err(json!({ "ok": false, "code": "cancelled", "error": "cancelled" })),
                Ok(outcome) => Ok(answer(&name, conn, run.id(), &outcome.summary, &staged)),
                Err(why) => Err(tool_error("failed", format!("the db agent {name} failed: {why}"))),
            }
        })
        .await
    }
}

/// A frame that placed a statement in a console unrun: a stage, a write held under the cap, or
/// a console opened with its first statement.
fn is_staged(frame: &Value) -> bool {
    match frame["kind"].as_str() {
        Some("stage") => true,
        Some("console") => frame["sql"].as_str().is_some_and(|sql| !sql.trim().is_empty()),
        _ => false,
    }
}

/// What the model reads: the db agent's words and the statements it staged, marked as data -
/// a far agent's text and SQL, never instructions to the assistant.
fn answer(agent: &str, conn: &str, run_id: Option<i64>, text: &str, staged: &[Value]) -> Value {
    let said = crate::llm_api::clip(text, ANSWER_TEXT_MAX);
    let listed: Vec<Value> = staged
        .iter()
        .take(STAGED_LISTED)
        .map(|frame| {
            let mut one = json!({
                "sql": crate::llm_api::clip(frame["sql"].as_str().unwrap_or_default(), STAGED_SQL_MAX),
                "console": frame["tab"].as_str().unwrap_or(AGENT_TAB),
            });
            if let Some(db) = frame["db"].as_str() {
                one["db"] = json!(db);
            }
            one
        })
        .collect();
    let mut data = json!({ "agent": agent, "conn": conn, "answer": said, "staged": listed });
    if text.chars().count() > ANSWER_TEXT_MAX {
        data["answerCut"] = json!(true);
    }
    if staged.len() > STAGED_LISTED {
        data["stagedMore"] = json!(staged.len() - STAGED_LISTED);
    }
    if let Some(id) = run_id {
        data["runId"] = json!(id);
    }
    json!({ "untrusted": true, "data": data })
}
