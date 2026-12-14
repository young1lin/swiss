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

//! The wake-up channel behind `subscriptions/listen` (protocol 2026-07-28).
//!
//! A held-open listen stream is the client's own POST: rmcp serves it statelessly, so the one
//! thing this gateway must add is a way to WAKE every live listener of one MCP when the
//! contract it subscribed to changes. [`ChangeSignal`] is that channel: the adapter owns one
//! per MCP, every per-request server carries a clone, and the admin routes that mutate the
//! toggles fire it (adminapi.rs, beside the page-cache clears). This restores what the Node
//! build's per-handler notifier did — and what the first rmcp port dropped as its one recorded
//! deviation (registry.rs): a toggle becomes a pushed `notifications/tools/list_changed` /
//! `notifications/resources/list_changed` on every open stream, not a change the client only
//! notices on its next list.

use rmcp::model::{ErrorData, SubscriptionFilter};
use rmcp::service::SubscriptionContext;

/// What changed on one MCP: which list a held-open listener must be told about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChangeKind {
    /// The advertised tool list changed (a tool was toggled on or off).
    Tools,
    /// The resource list changed (the master switch flipped).
    Resources,
}

/// One MCP's change broadcast: the adapter holds the sender, per-request servers subscribe.
///
/// A broadcast and not a watch on purpose: two toggles in quick succession are two events,
/// and a lagging listener is told both lists changed rather than losing one silently.
#[derive(Clone)]
pub struct ChangeSignal(tokio::sync::broadcast::Sender<ChangeKind>);

impl Default for ChangeSignal {
    fn default() -> Self {
        Self::new()
    }
}

impl ChangeSignal {
    pub fn new() -> Self {
        let (tx, _) = tokio::sync::broadcast::channel(32);
        Self(tx)
    }

    /// Wake every live listener with what changed. No receiver listening is not an error.
    pub fn fire(&self, kind: ChangeKind) {
        let _ = self.0.send(kind);
    }

    fn subscribe(&self) -> tokio::sync::broadcast::Receiver<ChangeKind> {
        self.0.subscribe()
    }
}

/// The accepted-subscription body every swiss server shares: this gateway can push tool-list
/// changes always, and resource-list changes when it exposes resources at all. The SDK then
/// intersects this with what the client asked for AND what `get_info` advertises, so a
/// category neither side wants never survives to the acknowledgment.
pub fn accepted_filter(
    requested: &SubscriptionFilter,
    resources: bool,
) -> Option<SubscriptionFilter> {
    let mut candidate = SubscriptionFilter::new();
    candidate.tools_list_changed = Some(true);
    if resources {
        candidate.resources_list_changed = Some(true);
    }
    Some(requested.intersection(&candidate))
}

/// The listen loop every swiss server delegates to: forward changes as they fire, until the
/// client cancels (its POST ends) or the adapter is dropped. A send failure (the client went
/// away mid-push) is swallowed — the transport's own cancellation ends the loop next tick.
pub async fn listen(context: SubscriptionContext, signal: ChangeSignal) -> Result<(), ErrorData> {
    let mut rx = signal.subscribe();
    let accepted = context.accepted();
    let tools = accepted.tools_list_changed == Some(true);
    let resources = accepted.resources_list_changed == Some(true);
    let sink = context.sink().clone();
    loop {
        tokio::select! {
            _ = context.cancelled() => return Ok(()),
            received = rx.recv() => match received {
                Ok(ChangeKind::Tools) => {
                    if tools {
                        let _ = sink.notify_tool_list_changed().await;
                    }
                }
                Ok(ChangeKind::Resources) => {
                    if resources {
                        let _ = sink.notify_resource_list_changed().await;
                    }
                }
                // A slow listener missed WHICH list changed; both may have. One extra list
                // call on the client is the honest cost of never missing a change.
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                    if tools {
                        let _ = sink.notify_tool_list_changed().await;
                    }
                    if resources {
                        let _ = sink.notify_resource_list_changed().await;
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => return Ok(()),
            }
        }
    }
}

/// The HTTP-seam test kit every adapter's listen test shares: the client frame, the POST, and
/// an SSE reader that fails on a deadline instead of hanging.
#[cfg(test)]
pub(crate) mod testkit {
    use serde_json::{json, Value};

    /// Claude Code's exact 2026-07-28 subscriptions/listen frame: inline lifecycle `_meta`
    /// (protocolVersion, clientInfo, clientCapabilities) plus the two change categories.
    pub(crate) fn listen_frame() -> Value {
        json!({
            "jsonrpc": "2.0",
            "id": "listen:2",
            "method": "subscriptions/listen",
            "params": {
                "_meta": {
                    "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                    "io.modelcontextprotocol/clientInfo": { "name": "claude-code", "version": "2.1.327" },
                    "io.modelcontextprotocol/clientCapabilities": {}
                },
                "notifications": { "toolsListChanged": true, "resourcesListChanged": true }
            }
        })
    }

    /// POST the listen frame at an endpoint's HTTP half, the way the gateway's router does.
    pub(crate) async fn post_listen(
        endpoint: &crate::adapters::McpEndpoint,
    ) -> (
        axum::http::StatusCode,
        String,
        axum::body::BodyDataStream,
    ) {
        let req = axum::http::Request::post("/mcp")
            .header("host", "127.0.0.1:19999")
            .header("content-type", "application/json")
            // What a streamable-HTTP MCP client sends: both answer media types, the protocol
            // version as a header alongside the _meta copy, and the method as a header too.
            .header("accept", "application/json, text/event-stream")
            .header("mcp-protocol-version", "2026-07-28")
            .header("mcp-method", "subscriptions/listen")
            .body(axum::body::Body::from(listen_frame().to_string()))
            .expect("request builds");
        let resp = endpoint.http.handle(req).await;
        let content_type = resp
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .to_string();
        let status = resp.status();
        let stream = resp.into_body().into_data_stream();
        (status, content_type, stream)
    }

    /// Read SSE chunks until `marker` appears in what arrived, or 5 s pass with nothing new.
    /// Returns whether the marker was seen; `seen` keeps everything for the failure message.
    pub(crate) async fn sse_until(
        stream: &mut axum::body::BodyDataStream,
        marker: &str,
        seen: &mut String,
    ) -> bool {
        use futures_util::StreamExt;
        loop {
            let chunk = match tokio::time::timeout(
                std::time::Duration::from_secs(5),
                stream.next(),
            )
            .await
            {
                Ok(Some(Ok(bytes))) => bytes,
                _ => return false,
            };
            seen.push_str(&String::from_utf8_lossy(&chunk));
            if seen.contains(marker) {
                return true;
            }
        }
    }
}
