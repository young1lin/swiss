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

//! The assistant window's routes (SPEC §llm.assistant). One conversation per agent,
//! task `assistant`, beside the CLI's `assistant.run`. The seat is the same one the
//! CLI holds, so only one of them streams.

#![allow(clippy::result_large_err)]

use std::sync::Arc;
use std::time::Instant;

use axum::body::Bytes;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::sse::Event;
use axum::response::Response;
use axum::Extension;
use serde_json::{json, Map, Value};
use swiss_host::services::RuntimeServices;
use swiss_llm::agent::{AgentConfig, Effort, Runtime};
use swiss_llm::conversation::{self, COMPACT_FRAMING};
use swiss_llm::history::{within, CancelFlag, LlmHistory, RunContext, Steer};
use swiss_llm::provider::{Chat, ModelKind};
use swiss_llm::LlmState;
use tokio::sync::mpsc;

use super::{seat_key, Board, Policy, Surface};

pub const TASK: &str = "assistant";
const FOCUS_MAX: usize = 2_000;
const HISTORY_PAGE: i64 = 20;
const BUSY: &str = "this assistant is already streaming";
const COMPACT_INSTRUCTION: &str = "Condense the conversation above into a checkpoint the next turn can continue from. Keep the decisions, the open work and the names of things. Leave out tool output that can be read again.";

fn scope() -> RunContext {
    RunContext { task: Some(TASK.into()), ..RunContext::default() }
}

fn bad(message: impl AsRef<str>) -> Response {
    crate::llm_api::bad(message)
}

struct Pick {
    provider: Option<String>,
    model: Option<String>,
    effort: Option<Effort>,
}

impl Pick {
    fn of(body: &Map<String, Value>) -> Result<Self, String> {
        let effort = match crate::llm_api::field(body, "effort")? {
            None => None,
            Some(word) => Some(Effort::parse(&word).ok_or_else(|| format!("effort must be low, medium, high or max, got {word:?}"))?),
        };
        Ok(Self {
            provider: crate::llm_api::field(body, "provider")?,
            model: crate::llm_api::field(body, "model")?,
            effort,
        })
    }

    fn moves(&self) -> bool {
        self.provider.is_some() || self.model.is_some()
    }
}

struct Desk {
    agent: AgentConfig,
    base: String,
    history: Arc<LlmHistory>,
    chat: Chat,
    seat: String,
}

fn assistant_of(state: &LlmState, name: &str) -> Result<AgentConfig, Response> {
    let agent = state.agent(name).map_err(bad)?;
    if agent.runtime != Runtime::Assistant {
        return Err(bad(format!(
            "{name} is a {} agent; the window runs a swiss-assistant",
            agent.runtime.as_str()
        )));
    }
    Ok(agent)
}

fn desk(state: &LlmState, name: &str, pick: &Pick) -> Result<Desk, Response> {
    let mut agent = assistant_of(state, name)?;
    let base = agent.system_prompt().map(|prompt| prompt.into_owned()).unwrap_or_default();
    let Some(history) = state.history() else {
        return Err(swiss_host::reply::admin_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "the llm history is not open: the plugin is off or failed to open its store",
        ));
    };
    let config = state.config();
    if let Some(provider) = &pick.provider {
        if !config.providers.contains_key(provider) {
            return Err(bad(format!("provider: swiss has no provider {provider:?}")));
        }
        if agent.provider.as_ref() != Some(provider) {
            agent.model = None;
        }
        agent.provider = Some(provider.clone());
    }
    if let Some(model) = &pick.model {
        let provider = agent.provider.clone().unwrap_or_default();
        let served = config
            .providers
            .get(&provider)
            .is_some_and(|entry| entry.models_of(ModelKind::Chat).any(|one| one == model));
        if !served {
            return Err(bad(format!("model: {model:?} is not a chat model of provider {provider:?}")));
        }
        agent.model = Some(model.clone());
    }
    if pick.effort.is_some() {
        agent.effort = pick.effort;
    }
    let chat = agent.chat(&config.providers).map_err(bad)?.recording(Some(history.clone()), Some(&agent.name));
    Ok(Desk { agent, base, history, chat, seat: seat_key(name) })
}

fn required_name(body: &Map<String, Value>) -> Result<String, Response> {
    match crate::llm_api::field(body, "agent") {
        Ok(Some(name)) => Ok(name),
        Ok(None) => Err(bad("agent is required")),
        Err(why) => Err(bad(why)),
    }
}

fn run_id_of(body: &Map<String, Value>) -> Result<Option<i64>, &'static str> {
    match body.get("runId") {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value.as_i64().map(Some).ok_or("runId must be an integer"),
    }
}

fn history_of(state: &LlmState) -> Result<Arc<LlmHistory>, Response> {
    state.history().ok_or_else(|| {
        swiss_host::reply::admin_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "the llm history is not open: the plugin is off or failed to open its store",
        )
    })
}

/// POST /api/llm/assistant/stream
pub async fn stream(
    State(state): State<Arc<LlmState>>,
    Extension(services): Extension<Arc<RuntimeServices>>,
    Extension(board): Extension<Arc<Board>>,
    bytes: Bytes,
) -> Response {
    let body = match crate::llm_api::body_of(&bytes, &["agent", "prompt", "runId", "page", "provider", "model", "effort", "access"]) {
        Ok(body) => body,
        Err(why) => return bad(why),
    };
    let name = match required_name(&body) {
        Ok(name) => name,
        Err(refused) => return refused,
    };
    let prompt = match crate::llm_api::field(&body, "prompt") {
        Ok(Some(prompt)) if prompt.chars().count() <= crate::llm_run::PROMPT_MAX => prompt,
        Ok(Some(_)) => return bad(format!("prompt: at most {} characters", crate::llm_run::PROMPT_MAX)),
        Ok(None) => return bad("prompt is required"),
        Err(why) => return bad(why),
    };
    if let Some(refused) = super::secrets::prompt_refusal(&prompt) {
        return refused.response();
    }
    // The page in front: it rides the reader's words when it moved (super::page::note).
    let page = match body.get("page") {
        None | Some(Value::Null) => Value::Null,
        Some(Value::String(page)) if !page.is_empty() && page.len() <= 64 => json!(page),
        _ => return bad("page must be a page id"),
    };
    let joining = match run_id_of(&body) {
        Ok(id) => id,
        Err(why) => return bad(why),
    };
    let pick = match Pick::of(&body) {
        Ok(pick) => pick,
        Err(why) => return bad(why),
    };
    // Ask first (the default) or Full access: how this send's calls are approved.
    let full = match crate::llm_api::field(&body, "access") {
        Ok(None) => false,
        Ok(Some(word)) if word == "ask" => false,
        Ok(Some(word)) if word == "full" => true,
        Ok(Some(word)) => return bad(format!("access must be ask or full, got {word:?}")),
        Err(why) => return bad(why),
    };
    let Desk { agent, base, history, chat, seat } = match desk(&state, &name, &pick) {
        Ok(desk) => desk,
        Err(refused) => return refused,
    };
    let cancel = CancelFlag::new();
    let steer = Steer::new();
    let Some(seat) = state.reserve_seat(seat, cancel.clone(), steer.clone()) else {
        return crate::llm_api::refuse("busy", BUSY);
    };
    if let Some(id) = joining.filter(|_| pick.moves()) {
        if let Err(why) = within(scope(), conversation::retarget(&history, id, &name, &chat)).await {
            return super::lane_response(why);
        }
    }
    let lane = match within(scope(), conversation::join(&history, joining, &name, agent.runtime.as_str(), &chat, &base)).await {
        Ok(lane) => lane,
        Err(why) => return super::lane_response(why),
    };
    let conversation::Lane { mut run, run_id, continued, prior, system: noted } = lane;
    if !seat.attach_run(run_id) {
        run.release();
        return crate::llm_api::refuse("busy", BUSY);
    }
    run.set_cancel(cancel.clone());
    run.set_steer(steer.clone());
    let allow: &[&str] = if full { &super::FULL_ACCESS } else { &[] };
    let mut policy = Policy::new(agent.auto_approve.iter().any(|word| word == "operate"), allow);
    if board.remembered_operate(run_id) {
        policy.auto_operate = true;
    }
    if let Err(refusal) = super::begin_send(&board, &history, &services.tools, run_id, Surface::Window, policy.clone()).await {
        run.release();
        return super::refusal_response(refusal);
    }
    board.settle(&name, Surface::Window, run_id);
    let approval = policy.approval();
    let prompt = super::approval_note(&prompt, &prior, noted.as_deref(), &approval);
    let system = match noted {
        Some(noted) => noted,
        None => super::opening(&agent, &super::snapshot_now(&services.tools, &agent.name, &approval)),
    };
    let session = state.session(&agent, TASK);
    let (tx, rx) = mpsc::channel::<Event>(crate::llm_api::SSE_FRAMES);
    let (approve_tx, mut approve_rx) = mpsc::unbounded_channel();
    crate::llm_api::sse_send(&tx, "run", json!({
        "runId": run_id, "agent": agent.name, "provider": chat.provider, "model": chat.model,
        "continued": continued, "task": TASK,
    }));
    let started = Instant::now();
    let asked_text = super::page::note(&prompt, &prior, &page);
    let toolbox = super::AssistantTools::new(board.clone(), services.tools.clone(), run_id, approve_tx)
        .asked_by(&agent.name, &chat.model)
        .on_page(page);
    tokio::spawn(within(scope(), async move {
        let mut toolbox = toolbox;
        let mut on_event = crate::llm_api::awaited_sink(&tx, &cancel);
        let driven = {
            let looped = swiss_llm::agent::run_loop_continued(
                &chat, &system, &prior, &asked_text, &mut toolbox, true, &session, &mut run, &mut on_event,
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
                            let event = frame.as_object_mut()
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
        steer.close();
        let answer = super::done_frame(driven, &chat, run.id(), started);
        drop(seat);
        let _ = tx.send(Event::default().event("done").data(answer.to_string())).await;
    }));
    crate::llm_api::sse_of(rx)
}

/// GET /api/llm/assistant/conversation?agent
pub async fn conversation(
    State(state): State<Arc<LlmState>>,
    Query(params): Query<std::collections::HashMap<String, String>>,
) -> Response {
    let Some(name) = params.get("agent").filter(|name| !name.is_empty()) else {
        return bad("agent is required");
    };
    if let Err(refused) = assistant_of(&state, name) {
        return refused;
    }
    let history = match history_of(&state) {
        Ok(history) => history,
        Err(refused) => return refused,
    };
    let open = within(scope(), history.continuable_open(name)).await;
    crate::llm_api::ok(json!({ "ok": true, "runId": open }))
}

/// GET /api/llm/assistant/conversations?agent&page
pub async fn conversations(
    State(state): State<Arc<LlmState>>,
    Query(params): Query<std::collections::HashMap<String, String>>,
) -> Response {
    let Some(name) = params.get("agent").filter(|name| !name.is_empty()) else {
        return bad("agent is required");
    };
    if let Err(refused) = assistant_of(&state, name) {
        return refused;
    }
    let page = match params.get("page").map(|page| page.parse::<i64>()) {
        None => 0,
        Some(Ok(page)) if page >= 0 => page,
        Some(_) => return bad("page must be a whole number"),
    };
    let history = match history_of(&state) {
        Ok(history) => history,
        Err(refused) => return refused,
    };
    match within(scope(), history.read_conversations(name, page, HISTORY_PAGE)).await {
        Ok(mut found) => {
            found["ok"] = json!(true);
            crate::llm_api::ok(found)
        }
        Err(why) => swiss_host::reply::admin_error(StatusCode::SERVICE_UNAVAILABLE, &why),
    }
}

/// GET /api/llm/assistant/context?agent&runId
pub async fn context(
    State(state): State<Arc<LlmState>>,
    Extension(services): Extension<Arc<RuntimeServices>>,
    Extension(board): Extension<Arc<Board>>,
    Query(params): Query<std::collections::HashMap<String, String>>,
) -> Response {
    let Some(name) = params.get("agent").filter(|name| !name.is_empty()) else {
        return bad("agent is required");
    };
    let run_id = match params.get("runId") {
        Some(id) => match id.parse::<i64>() {
            Ok(id) => Some(id),
            Err(_) => return bad("runId must be an integer"),
        },
        None => None,
    };
    let Desk { base, history, chat, .. } = match desk(&state, name, &Pick { provider: None, model: None, effort: None }) {
        Ok(desk) => desk,
        Err(refused) => return refused,
    };
    let (system, prior) = if let Some(run_id) = run_id {
        within(scope(), async {
            let system = history.system_note_of(run_id).await.unwrap_or_else(|| base.clone());
            let prior = match history.replay_state(run_id).await {
                swiss_llm::history::ReplayState::Continuable { prior } => prior,
                _ => Vec::new(),
            };
            (system, prior)
        })
        .await
    } else {
        (base, Vec::new())
    };
    let frozen = match run_id {
        Some(id) => match super::frozen_view(&board, &history, id, &services.tools).await {
            Ok(view) => view,
            Err(refusal) => return super::refusal_response(refusal),
        },
        None => None,
    };
    let (mut specs, held) = match frozen {
        Some((specs, facts)) => (specs, Some(facts)),
        None => (super::current_specs(&services.tools), None),
    };
    // The window's wire carries its page tools beside the freeze.
    specs.extend(super::page::specs());
    let tools_bytes = swiss_llm::agent::tools_bytes(&specs);
    let dialogue = serde_json::to_vec(&prior).map(|bytes| bytes.len()).unwrap_or(0);
    let shown = json!({
        "ok": true,
        "bytes": system.len() + tools_bytes + dialogue,
        "cap": chat.context_cap(),
        "system": system.len(),
        "tools": tools_bytes,
        "toolsCurrent": held.as_ref().and_then(|facts| facts.get("toolsCurrent")).cloned().unwrap_or(json!(true)),
        "missing": held.as_ref().and_then(|facts| facts.get("missing")).cloned().unwrap_or(json!([])),
        "off": held.as_ref().and_then(|facts| facts.get("off")).cloned().unwrap_or_else(|| json!(super::off_modules(&services.tools))),
        "changed": held.as_ref().and_then(|facts| facts.get("changed")).cloned().unwrap_or(json!([])),
    });
    crate::llm_api::ok(shown)
}

/// POST /api/llm/assistant/reopen
pub async fn reopen(State(state): State<Arc<LlmState>>, bytes: Bytes) -> Response {
    let body = match crate::llm_api::body_of(&bytes, &["agent", "runId", "provider", "model", "effort"]) {
        Ok(body) => body,
        Err(why) => return bad(why),
    };
    let name = match required_name(&body) {
        Ok(name) => name,
        Err(refused) => return refused,
    };
    let run_id = match run_id_of(&body) {
        Ok(Some(id)) => id,
        Ok(None) => return bad("runId is required: the conversation to carry on"),
        Err(why) => return bad(why),
    };
    let pick = match Pick::of(&body) {
        Ok(pick) => pick,
        Err(why) => return bad(why),
    };
    let Desk { agent, base, history, chat, seat } = match desk(&state, &name, &pick) {
        Ok(desk) => desk,
        Err(refused) => return refused,
    };
    let shut = Steer::new();
    shut.close();
    let Some(_seat) = state.reserve_seat(seat, CancelFlag::new(), shut) else {
        return crate::llm_api::refuse("busy", BUSY);
    };
    let reopened = within(
        scope(),
        conversation::reopen(&history, run_id, &name, agent.runtime.as_str(), &chat, &base, pick.moves()),
    )
    .await;
    match reopened {
        Ok(()) => crate::llm_api::ok(json!({ "ok": true, "runId": run_id })),
        Err(why) => super::lane_response(why),
    }
}

/// POST /api/llm/assistant/compact
pub async fn compact(
    State(state): State<Arc<LlmState>>,
    Extension(services): Extension<Arc<RuntimeServices>>,
    Extension(board): Extension<Arc<Board>>,
    bytes: Bytes,
) -> Response {
    let body = match crate::llm_api::body_of(&bytes, &["agent", "runId", "focus", "provider", "model", "effort"]) {
        Ok(body) => body,
        Err(why) => return bad(why),
    };
    let name = match required_name(&body) {
        Ok(name) => name,
        Err(refused) => return refused,
    };
    let joining = match run_id_of(&body) {
        Ok(Some(id)) => id,
        Ok(None) => return bad("runId is required: the conversation to compact"),
        Err(why) => return bad(why),
    };
    let focus = match crate::llm_api::field(&body, "focus") {
        Ok(focus) if focus.as_ref().is_none_or(|focus| focus.chars().count() <= FOCUS_MAX) => focus,
        Ok(_) => return bad(format!("focus: at most {FOCUS_MAX} characters")),
        Err(why) => return bad(why),
    };
    if let Some(refused) = focus.as_deref().and_then(super::secrets::prompt_refusal) {
        return refused.response();
    }
    let pick = match Pick::of(&body) {
        Ok(pick) => pick,
        Err(why) => return bad(why),
    };
    let Desk { agent, base, history, chat, seat } = match desk(&state, &name, &pick) {
        Ok(desk) => desk,
        Err(refused) => return refused,
    };
    let cancel = CancelFlag::new();
    let shut = Steer::new();
    shut.close();
    let Some(seat) = state.reserve_seat(seat, cancel.clone(), shut) else {
        return crate::llm_api::refuse("busy", BUSY);
    };
    if pick.moves() {
        if let Err(why) = within(scope(), conversation::retarget(&history, joining, &name, &chat)).await {
            return super::lane_response(why);
        }
    }
    let fold = match within(scope(), conversation::fold(&history, joining, &name, agent.runtime.as_str(), &chat, &base)).await {
        Ok(fold) => fold,
        Err(why) => return super::lane_response(why),
    };
    let conversation::Fold { lane, prior, system, from } = fold;
    let conversation::Lane { mut run, run_id, .. } = lane;
    if !seat.attach_run(run_id) {
        run.release();
        let _ = within(scope(), conversation::undo_fold(&history, run_id, from, &name)).await;
        return crate::llm_api::refuse("busy", BUSY);
    }
    run.set_cancel(cancel.clone());
    // The checkpoint request replays the old conversation, so it declares the tools that
    // conversation froze. The new run freezes the registry as it stands.
    let mut tools = match super::frozen_view(&board, &history, from, &services.tools).await {
        Ok(Some((specs, _))) => specs,
        Ok(None) => super::current_specs(&services.tools),
        Err(refusal) => {
            run.release();
            let _ = within(scope(), conversation::undo_fold(&history, run_id, from, &name)).await;
            return super::refusal_response(refusal);
        }
    };
    tools.extend(super::page::specs());
    let mut policy = Policy::new(agent.auto_approve.iter().any(|word| word == "operate"), Vec::<String>::new());
    policy.auto_operate |= board.remembered_operate(from);
    let begun = super::begin_send(&board, &history, &services.tools, run_id, Surface::Window, policy).await;
    if let Err(refusal) = begun {
        run.release();
        let _ = within(scope(), conversation::undo_fold(&history, run_id, from, &name)).await;
        return super::refusal_response(refusal);
    }
    let session = state.session(&agent, TASK);
    let instruction = match &focus {
        Some(focus) => format!("{COMPACT_INSTRUCTION}\n\nThe reader asks the checkpoint to keep in particular: {focus}"),
        None => COMPACT_INSTRUCTION.to_string(),
    };
    let (tx, rx) = mpsc::channel::<Event>(crate::llm_api::SSE_FRAMES);
    crate::llm_api::sse_send(&tx, "run", json!({
        "runId": run_id, "from": from, "agent": name, "provider": chat.provider, "model": chat.model, "compacting": true,
    }));
    let started = Instant::now();
    tokio::spawn(async move {
        let mut on_event = crate::llm_api::awaited_sink(&tx, &cancel);
        let driven = {
            let looped = swiss_llm::agent::run_compaction(
                &chat, &system, &prior, &instruction, COMPACT_FRAMING, tools, &session, &mut run, &mut on_event,
            );
            tokio::pin!(looped);
            loop {
                tokio::select! {
                    _ = tx.closed(), if !cancel.requested() => cancel.request(),
                    outcome = &mut looped => break outcome,
                }
            }
        };
        let spoiled = match &driven {
            Ok(outcome) if outcome.cancelled => None,
            Ok(outcome) if outcome.cut => Some("the checkpoint stopped at the model's output limit (maxTokens): nothing was compacted"),
            Ok(outcome) if outcome.summary.trim().is_empty() => Some("the model wrote no checkpoint: nothing was compacted"),
            _ => None,
        };
        let landed = matches!(&driven, Ok(outcome) if !outcome.cancelled) && spoiled.is_none();
        let mut answer = super::done_frame(driven, &chat, run.id(), started);
        if let Some(why) = spoiled {
            run.fail(why);
            answer = json!({ "ok": false, "error": why, "ms": answer["ms"], "runId": answer["runId"] });
        }
        answer["from"] = json!(from);
        answer["compacted"] = json!(landed);
        if landed {
            board.settle(&name, Surface::Window, run_id);
        } else {
            board.release(run_id);
            let back = within(scope(), conversation::undo_fold(&history, run_id, from, &name)).await;
            answer["runId"] = if matches!(back, Ok(true)) { json!(from) } else { Value::Null };
        }
        drop(seat);
        let _ = tx.send(Event::default().event("done").data(answer.to_string())).await;
    });
    crate::llm_api::sse_of(rx)
}
