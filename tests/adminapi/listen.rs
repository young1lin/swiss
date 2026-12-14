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

//! subscriptions/listen through the REAL router (SPEC §mcp.protocol): the answer is an
//! open-ended SSE stream, so the composition must hand it to the client unbuffered (app.rs
//! would otherwise hold every byte until the client hangs up), and the admin toggle routes
//! must fire the change signal the stream listens on (adapters/change.rs).

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use futures_util::StreamExt;
use serde_json::{json, Value};
use tower::ServiceExt;

use super::{setup, Harness, TOKEN};

/// Claude Code's 2026-07-28 listen frame — the exact request that reported -32601.
fn listen_frame() -> Value {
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

/// POST the listen frame through the router a hosted client hits. The answer returns with its
/// body still STREAMING — nothing may have buffered it whole first.
async fn listen(h: &Harness, path: &str) -> axum::http::Response<Body> {
    let mut req = Request::post(path)
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::ACCEPT, "application/json, text/event-stream")
        .header(header::AUTHORIZATION, format!("Bearer {TOKEN}"))
        .header("mcp-protocol-version", "2026-07-28")
        .header("mcp-method", "subscriptions/listen")
        .body(Body::from(listen_frame().to_string()))
        .expect("request builds");
    req.headers_mut()
        .entry(header::HOST)
        .or_insert(header::HeaderValue::from_static("127.0.0.1:19999"));
    // The deadline is the test: a composition that buffers the answer until the stream ends
    // never resolves this future at all.
    tokio::time::timeout(std::time::Duration::from_secs(5), h.app.clone().oneshot(req))
        .await
        .expect("a listen answer resolves while the stream is still open")
        .expect("the router answers")
}

/// Drain SSE chunks until `marker` shows up in what arrived (5 s deadline per chunk).
async fn until(
    stream: &mut axum::body::BodyDataStream,
    marker: &str,
    seen: &mut String,
) -> bool {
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

#[tokio::test]
async fn a_listen_stream_rides_the_router_unbuffered_and_carries_admin_toggles() {
    let h = setup();
    h.register_fixture("lx");
    h.registry.start("lx").await.expect("start");

    let res = listen(&h, "/mcp/lx").await;
    assert_eq!(res.status(), StatusCode::OK);
    let content_type = res
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_string();
    assert!(
        content_type.starts_with("text/event-stream"),
        "the listen answer is an SSE stream, got {content_type}"
    );
    let mut stream = res.into_body().into_data_stream();
    let mut seen = String::new();
    assert!(
        until(
            &mut stream,
            "notifications/subscriptions/acknowledged",
            &mut seen
        )
        .await,
        "the stream opens with the subscription acknowledgment; got: {seen}"
    );

    // A tool toggle through the ADMIN route must arrive on the held-open stream — the fire
    // call in the route is the only wiring between the two.
    let (status, _) = h
        .post("/api/mcps/lx/tools/echo", json!({ "enabled": false }))
        .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        until(&mut stream, "notifications/tools/list_changed", &mut seen).await,
        "an admin tool toggle pushes notifications/tools/list_changed; got: {seen}"
    );

    // The resources master switch pushes its own category.
    let (status, _) = h
        .post("/api/mcps/lx/resources-toggle", json!({ "enabled": false }))
        .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        until(
            &mut stream,
            "notifications/resources/list_changed",
            &mut seen
        )
        .await,
        "an admin resource toggle pushes notifications/resources/list_changed; got: {seen}"
    );
}
