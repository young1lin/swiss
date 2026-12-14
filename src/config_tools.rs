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

//! The assistant's configuration tools (SPEC §host.tools, §host.setup).
//!
//! Schema, show, plan and apply call setup's own core. A plan is remembered here, in this
//! process. Apply checks the displayed diff and the state on which each write depends.
//! Remove follows the kind's own delete route. A secret's value is
//! never an argument and never an answer.

use std::path::PathBuf;
use std::sync::Arc;

use serde_json::{json, Map, Value};

use swiss_host::services::tools::{tool_error, ToolHandler};
use swiss_plugins::llm_assistant::plans;

use crate::remote_cli::Gateway;
use crate::setup_cli::{assistant_at, manifest_schema, plugin_schema_at, show_at, Input};

const FRAGMENT_KEYS: [&str; 8] = [
    "version", "mcps", "mcpServers", "servers", "plugins", "tunnels", "remote", "clients",
];

const SHOW_SECTIONS: [&str; 6] = [
    "machine", "secrets", "plugins", "tunnels", "mcps", "remote",
];

const SECRET_SECTION: &str = "a secrets section is refused: values come through the secret request";

/// The sections a fragment may change, as setup's schema names them (`check_fragment` takes the
/// same ones and the aliases of `mcps`).
const SCHEMA_SECTIONS: [&str; 5] = ["mcps", "plugins", "tunnels", "remote", "clients"];

/// A live GLM walk first planned `tunnels.connections` as a list: the schema names an identity,
/// not the map it keys.
const SCHEMA_SHAPE: &str = "a section maps each definition's name (a remote target's id) to the definition, as tunnels.connections.<name>: an object, never a list";

/// What a fragment's sections take: setup's schema (§host.setup), less the sections a plan
/// refuses. `plugins.<id>` is the plugin's to say and goes to the gateway instead.
pub fn fragment_schema(section: Option<&str>) -> Result<Value, String> {
    match section {
        None => {
            let whole = manifest_schema(None)?;
            let sections: Map<String, Value> = whole["sections"]
                .as_object()
                .map(|all| {
                    all.iter()
                        .filter(|(name, _)| SCHEMA_SECTIONS.contains(&name.as_str()))
                        .map(|(name, schema)| (name.clone(), schema.clone()))
                        .collect()
                })
                .unwrap_or_default();
            Ok(json!({ "version": whole["version"], "shape": SCHEMA_SHAPE, "sections": sections }))
        }
        Some("secrets") => Err(SECRET_SECTION.into()),
        Some("machine") => Err(
            "a fragment does not set the machine section; swiss_path_set and swiss_autostart_set switch PATH and autostart, swiss_skill_install installs a skill"
                .into(),
        ),
        Some(name) => {
            let one = manifest_schema(Some(name))?;
            Ok(json!({ "version": one["version"], "section": name, "shape": SCHEMA_SHAPE, "schema": one["schema"] }))
        }
    }
}

/// The delete route for one kind, or why this kind has none.
///
/// Confirmed against the routes: `mcp` is `DELETE /api/mcps/{name}`, `job` is
/// `DELETE /api/jobs/{name}`, `connection` is `DELETE /api/tunnels/connections/{id}`,
/// `rule` is `DELETE /api/tunnels/rules/{id}`, `target` is `DELETE /api/remote/targets/{id}`.
/// `name` is that id. A process app, a plugin, a client and a secret have no delete
/// this tool will call.
pub fn remove_route(kind: &str, name: &str) -> Result<String, String> {
    let name = segment(name)?;
    let path = match kind {
        "mcp" => format!("/api/mcps/{name}"),
        "job" => format!("/api/jobs/{name}"),
        "connection" => format!("/api/tunnels/connections/{name}"),
        "rule" => format!("/api/tunnels/rules/{name}"),
        "target" => format!("/api/remote/targets/{name}"),
        other => return Err(format!("no delete route for {other}")),
    };
    Ok(path)
}

/// `name` as one percent-encoded path segment. The request goes through a URL parser
/// that treats `\` as `/` and folds `.`, `..` and `%2e%2e`, so a name the model wrote could
/// otherwise reach another kind's delete route while the approval card names this one.
fn segment(name: &str) -> Result<String, String> {
    let separators = ['/', '\\', '?', '#'];
    if name.is_empty() || name == "." || name == ".." || name.contains(separators) || name.chars().any(char::is_control) {
        return Err("name must be one path segment".into());
    }
    let mut out = String::with_capacity(name.len());
    for byte in name.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => out.push(byte as char),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    Ok(out)
}

/// Refuse a fragment setup must not plan for the assistant. `Ok` is the fragment unchanged.
pub fn check_fragment(fragment: &Value) -> Result<(), String> {
    let Some(obj) = fragment.as_object() else {
        return Err("a fragment is one JSON object".into());
    };
    if obj.contains_key("secrets") {
        return Err(SECRET_SECTION.into());
    }
    for key in obj.keys() {
        if !FRAGMENT_KEYS.contains(&key.as_str()) {
            return Err(format!("unknown section {key}"));
        }
    }
    if !obj.keys().any(|key| *key != "version") {
        return Err("a fragment names nothing to change".into());
    }
    Ok(())
}

/// One section of a show document, or the whole document when `section` is absent.
pub fn shown_section(document: &Value, section: Option<&str>) -> Result<Value, String> {
    let Some(section) = section.filter(|section| !section.is_empty()) else {
        return Ok(document.clone());
    };
    if !SHOW_SECTIONS.contains(&section) {
        return Err(format!("unknown section {section}"));
    }
    let value = document
        .get("manifest")
        .and_then(|manifest| manifest.get(section))
        .cloned()
        .unwrap_or(Value::Null);
    Ok(json!({ "ok": true, "mode": "show", "section": section, "value": value }))
}

/// Rules in a `GET /api/tunnels` body that still point at this mcp or connection.
pub fn references_of(kind: &str, name: &str, tunnels: &Value) -> Vec<Value> {
    let Some(rules) = tunnels.get("rules").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for rule in rules {
        let points = match kind {
            "mcp" => rule
                .get("mcps")
                .and_then(Value::as_array)
                .is_some_and(|mcps| mcps.iter().any(|mcp| mcp.as_str() == Some(name))),
            "connection" => rule.get("connectionId").and_then(Value::as_str) == Some(name),
            _ => false,
        };
        if !points {
            continue;
        }
        let id = rule.get("id").and_then(Value::as_str).unwrap_or(name);
        found.push(json!({ "kind": "rule", "name": id }));
    }
    found
}

pub fn swiss_config_schema_handler(port: u16) -> ToolHandler {
    Arc::new(move |args, _caller| {
        Box::pin(async move {
            let section = args.get("section").and_then(Value::as_str).map(str::trim).filter(|section| !section.is_empty());
            let Some(id) = section.and_then(|section| section.strip_prefix("plugins.")) else {
                return fragment_schema(section).map_err(|error| tool_error("refused", error));
            };
            // The plugin's own validator says what its row takes; its rows stay out of the answer.
            let (mut document, code) = plugin_schema_at(port, id).await;
            if document.get("ok") == Some(&json!(true)) {
                if let Some(fields) = document.as_object_mut() {
                    fields.remove("ok");
                }
                return Ok(document);
            }
            let error = document.get("error").and_then(Value::as_str).unwrap_or("the plugin's schema is unavailable");
            Err(tool_error(if code == crate::setup_cli::EXIT_REFUSED { "refused" } else { "failed" }, error))
        })
    })
}

pub fn swiss_config_show_handler(port: u16) -> ToolHandler {
    Arc::new(move |args, _caller| {
        Box::pin(async move {
            let section = args.get("section").and_then(Value::as_str);
            let (document, _code) = show_at(port).await;
            if document.get("ok") != Some(&json!(true)) {
                let error = document.get("error").and_then(Value::as_str).unwrap_or("show failed");
                return Err(tool_error("failed", error));
            }
            shown_section(&document, section).map_err(|error| tool_error("refused", error))
        })
    })
}

pub fn swiss_config_plan_handler(port: u16) -> ToolHandler {
    Arc::new(move |args, _caller| {
        Box::pin(async move {
            let fragment = args.get("fragment").cloned().unwrap_or(Value::Null);
            check_fragment(&fragment).map_err(|error| tool_error("refused", error))?;
            let document = plan_owned(port, fragment.clone()).await?;
            if let Some(missing) = missing_secrets(&document) {
                return Err(tool_error(
                    "refused",
                    format!("the vault has no secret {missing}; request it first"),
                ));
            }
            if document.get("items").is_none() {
                let error = problem_text(&document);
                return Err(tool_error("refused", error));
            }
            let diff = document.get("items").cloned().unwrap_or(json!([]));
            let plan_id = plans::remember(fragment, diff.clone(), document["basis"].clone());
            Ok(json!({
                "planId": plan_id,
                "diff": diff,
                "summary": document.get("summary").cloned().unwrap_or(Value::Null),
                "warnings": document.get("warnings").cloned().unwrap_or(json!([])),
            }))
        })
    })
}

pub fn swiss_config_apply_handler(port: u16) -> ToolHandler {
    Arc::new(move |args, _caller| {
        Box::pin(async move {
            let plan_id = args.get("planId").and_then(Value::as_str).unwrap_or("");
            let Some((fragment, stored, basis)) = plans::get(plan_id) else {
                return Err(tool_error("refused", format!("no plan {plan_id}: plan again")));
            };
            if swiss_plugins::llm_assistant::power_refusal(
                "swiss_config_plan",
                &json!({ "fragment": fragment.clone() }),
            ) {
                return Err(tool_error("assistant.self", "that would change the assistant's own power"));
            }
            let document = plan_owned(port, fragment.clone()).await?;
            if document.get("items").is_none() {
                return Err(tool_error("failed", problem_text(&document)));
            }
            let fresh = document.get("items").cloned().unwrap_or(json!([]));
            if let Some(error) = plans::changed(&stored, &fresh).or_else(|| plans::changed(&basis, &document["basis"])) {
                return Err(tool_error("refused", error));
            }
            let applied = assistant_at(port, &input_of(&fragment)?, Some(&basis)).await;
            if applied["error"] == plans::CHANGED {
                return Err(tool_error("refused", plans::CHANGED));
            }
            if applied.get("ok") != Some(&Value::Bool(true)) {
                return Err(apply_failure(&applied));
            }
            Ok(applied)
        })
    })
}

pub fn swiss_config_remove_handler(port: u16) -> ToolHandler {
    Arc::new(move |args, _caller| {
        Box::pin(async move {
            let kind = args.get("kind").and_then(Value::as_str).unwrap_or("");
            let name = args.get("name").and_then(Value::as_str).unwrap_or("");
            let path = remove_route(kind, name).map_err(|error| tool_error("refused", error))?;
            let gw = Gateway::at(port);
            let (status, value) = gw
                .exchange(reqwest::Method::DELETE, &path, None)
                .await
                .map_err(|error| tool_error("failed", error))?;
            if status.is_success() {
                return Ok(value);
            }
            let error = value.get("error").and_then(Value::as_str).unwrap_or("delete failed");
            let code = if status.is_client_error() { "refused" } else { "failed" };
            Err(tool_error(code, error))
        })
    })
}

/// What a removal would drop, for the approval frame. The value stays out of the model
/// until the human approves and the handler runs.
pub fn remove_preview(port: u16) -> plans::RemovePreview {
    Arc::new(move |args| {
        Box::pin(async move {
            let kind = args.get("kind").and_then(Value::as_str).unwrap_or("");
            let name = args.get("name").and_then(Value::as_str).unwrap_or("");
            match remove_preview_of(port, kind, name).await {
                Ok(diff) => diff,
                Err(error) => json!({ "kind": kind, "name": name, "error": error }),
            }
        })
    })
}

async fn remove_preview_of(port: u16, kind: &str, name: &str) -> Result<Value, String> {
    let path = remove_route(kind, name)?;
    let gw = Gateway::at(port);
    let one = segment(name)?;
    let goes = match kind {
        "mcp" => gw.get(&format!("/api/mcps/{one}/details")).await.ok(),
        "job" => gw.get(&format!("/api/jobs/{one}")).await.ok(),
        "target" => gw.get(&format!("/api/remote/targets/{one}")).await.ok(),
        "connection" | "rule" => None,
        _ => None,
    };
    let tunnels = gw.get("/api/tunnels").await.unwrap_or(Value::Null);
    let references = references_of(kind, name, &tunnels);
    let mut diff = json!({ "kind": kind, "name": name, "route": path, "references": references });
    if let Some(goes) = goes {
        diff["goes"] = goes;
    } else if kind == "connection" || kind == "rule" {
        diff["goes"] = row_of(&tunnels, kind, name);
    }
    Ok(diff)
}

fn row_of(tunnels: &Value, kind: &str, name: &str) -> Value {
    let key = if kind == "connection" { "connections" } else { "rules" };
    tunnels
        .get(key)
        .and_then(Value::as_array)
        .and_then(|rows| rows.iter().find(|row| row.get("id").and_then(Value::as_str) == Some(name)).cloned())
        .unwrap_or(Value::Null)
}

/// Its own function so setup's check future is not nested inside the tool handler's.
async fn plan_owned(port: u16, fragment: Value) -> Result<Value, Value> {
    let input = input_of(&fragment)?;
    Ok(assistant_at(port, &input, None).await)
}

fn input_of(fragment: &Value) -> Result<Input, Value> {
    let text = serde_json::to_string(fragment).map_err(|err| tool_error("failed", err.to_string()))?;
    let base = std::env::current_dir().unwrap_or_else(|_| PathBuf::new());
    Ok(Input { text, base, file: "fragment".into() })
}

fn missing_secrets(document: &Value) -> Option<String> {
    let names: Vec<&str> = document
        .get("items")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter(|item| item.get("code").and_then(Value::as_str) == Some("secret.missing"))
                .filter_map(|item| item.get("name").and_then(Value::as_str))
                .collect()
        })
        .unwrap_or_default();
    if names.is_empty() {
        None
    } else {
        Some(names.join(", "))
    }
}

fn problem_text(document: &Value) -> String {
    if let Some(error) = document.get("error").and_then(Value::as_str) {
        return error.to_string();
    }
    if let Some(problems) = document.get("problems").and_then(Value::as_array) {
        let text: Vec<String> = problems
            .iter()
            .filter_map(|problem| {
                let path = problem.get("path").and_then(Value::as_str).unwrap_or("");
                let message = problem.get("message").or_else(|| problem.get("error")).and_then(Value::as_str)?;
                Some(if path.is_empty() { message.to_string() } else { format!("{path}: {message}") })
            })
            .collect();
        if !text.is_empty() {
            return text.join("; ");
        }
    }
    "the plan was refused".into()
}

/// Setup can save part of a manifest before another item fails or needs a human. Keep the
/// report under the same masking and byte ceiling as a successful tool result.
fn apply_failure(document: &Value) -> Value {
    let Some(items) = document["items"].as_array() else {
        return tool_error("failed", problem_text(document));
    };
    let conflict = items.iter().filter_map(|item| item["error"].as_str())
        .any(|error| error == plans::CHANGED || error.strip_prefix("409 ") == Some(plans::CHANGED));
    let (code, message) = if conflict { ("refused", plans::CHANGED) }
        else { ("failed", "setup did not complete every item; see the item results") };
    let envelope = |result| swiss_host::services::tools::tool_error_with_result(code, message.into(), result, &Default::default());
    let full = envelope(document.clone());
    if full["result"]["items"].is_array() {
        return full;
    }
    // The common byte limit treats an array inside an object as one field. When all items
    // do not fit, retain the outcome counts and identify the first incomplete items.
    let mut incomplete = Vec::new();
    for item in items {
        let check_failed = item["check"]["ok"] == false;
        if !check_failed && !matches!(item["status"].as_str(), Some("failed" | "blocked" | "needs-input")) {
            continue;
        }
        let mut row = Map::new();
        for key in ["kind", "name", "status", "code"] {
            if let Some(text) = item[key].as_str().filter(|s| s.len() <= 128) {
                row.insert(key.into(), json!(text));
            }
        }
        if check_failed { row.insert("check".into(), json!({ "ok": false })); }
        incomplete.push(Value::Object(row));
        if incomplete.len() == 8 { break; }
    }
    let mut brief = envelope(json!({ "ok": false, "summary": document["summary"], "items": incomplete }));
    brief["truncated"] = Value::Bool(true);
    brief
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oversized_assistant_config_failure_keeps_the_counts_and_the_item_to_fix() {
        let report = json!({ "ok": false, "items": [
            { "kind": "mcp", "name": "big", "status": "created", "detail": "a".repeat(32768) },
            { "kind": "mcp", "name": "repair", "status": "updated", "check": { "ok": false } }
        ], "summary": { "created": 1, "updated": 1 } });
        let failure = apply_failure(&report);
        assert_eq!(failure["ok"], false);
        assert_eq!(failure["truncated"], true);
        assert_eq!(failure["result"]["summary"], report["summary"]);
        assert_eq!(failure["result"]["items"], json!([report["items"][1]]));
        assert!(failure.to_string().len() < 16384);
    }

    #[test]
    fn a_config_fragment_with_secrets_is_refused_before_a_plan() {
        let secrets = json!({ "secrets": { "github-token": "ask" }, "mcps": {} });
        let error = check_fragment(&secrets).expect_err("secrets");
        assert!(error.contains("secret request"), "{error}");
        assert!(check_fragment(&json!({ "machine": { "path": true } })).unwrap_err().contains("unknown section"));
        assert!(check_fragment(&json!({ "version": 1 })).unwrap_err().contains("nothing"));
        assert!(check_fragment(&json!("no")).unwrap_err().contains("JSON object"));
        assert!(check_fragment(&json!({ "mcps": { "github": { "type": "http" } } })).is_ok());
    }

    // SPEC §host.tools: swiss_config_schema serves the sections a plan takes, and says why the
    // other two are not set through one.
    #[test]
    fn a_config_schema_names_what_a_fragment_may_say() {
        let whole = fragment_schema(None).expect("every section");
        let names: Vec<&str> = whole["sections"].as_object().expect("sections").keys().map(String::as_str).collect();
        assert_eq!(names.len(), SCHEMA_SECTIONS.len(), "{names:?}");
        assert!(SCHEMA_SECTIONS.iter().all(|name| names.contains(name)), "{names:?}");
        assert!(whole["shape"].as_str().expect("shape").contains("never a list"));
        let tunnels = fragment_schema(Some("tunnels")).expect("tunnels");
        assert_eq!(tunnels["section"], "tunnels");
        assert_eq!(tunnels["shape"], whole["shape"]);
        let connection = &tunnels["schema"]["connections"];
        assert!(connection["required"].as_array().expect("required").contains(&json!("host")), "{connection}");
        assert!(connection["authType"].as_str().expect("auth").contains("password"), "{connection}");
        assert!(fragment_schema(Some("secrets")).unwrap_err().contains("secret request"));
        assert!(fragment_schema(Some("machine")).unwrap_err().contains("machine"));
        assert!(fragment_schema(Some("tunnel")).unwrap_err().contains("did you mean tunnels"));
    }

    #[test]
    fn a_config_remove_refuses_a_kind_with_no_delete_route() {
        assert_eq!(remove_route("mcp", "github").expect("mcp"), "/api/mcps/github");
        assert_eq!(remove_route("job", "backup").expect("job"), "/api/jobs/backup");
        assert_eq!(remove_route("connection", "jump").expect("connection"), "/api/tunnels/connections/jump");
        assert_eq!(remove_route("rule", "pg").expect("rule"), "/api/tunnels/rules/pg");
        assert_eq!(remove_route("target", "dev").expect("target"), "/api/remote/targets/dev");
        for kind in ["plugin", "client", "secret", "process", "agent"] {
            let error = remove_route(kind, "name").expect_err(kind);
            assert!(error.contains("no delete route"), "{kind}: {error}");
        }
        assert!(remove_route("mcp", "a/b").is_err());
    }

    // SPEC §llm.assistant: the route a removal's card names is the route the delete takes.
    // The loopback client parses the URL, which folds `..` and `%2e%2e` and reads `\` as
    // `/`, so a name must stay one segment under its own kind after that parse.
    #[test]
    fn a_config_remove_name_cannot_reach_another_kinds_route() {
        for name in [".", "..", "x\\..\\..\\jobs\\nightly", "a\\b", "a?b", "a#b", "a\nb", ""] {
            assert!(remove_route("mcp", name).is_err(), "{name:?} was let through");
        }
        for name in ["%2e%2e", "%2E%2e", ".%2e", "a b", "über", "%5c..%5cjobs%5cnightly", "a..b", "..."] {
            let path = remove_route("mcp", name).expect(name);
            let url = reqwest::Url::parse(&format!("http://127.0.0.1:1{path}")).expect("url");
            let segments: Vec<&str> = url.path_segments().expect("segments").collect();
            assert_eq!(segments.len(), 3, "{name:?} became {}", url.path());
            assert_eq!(&segments[..2], ["api", "mcps"], "{name:?} became {}", url.path());
            assert_eq!(percent_decoded(segments[2]), name, "the server reads back the name the card showed");
        }
    }

    /// What a path extractor reads back from one segment.
    fn percent_decoded(segment: &str) -> String {
        let bytes = segment.as_bytes();
        let mut out = Vec::with_capacity(bytes.len());
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'%' && i + 2 < bytes.len() {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).expect("ascii");
                out.push(u8::from_str_radix(hex, 16).expect("hex"));
                i += 3;
            } else {
                out.push(bytes[i]);
                i += 1;
            }
        }
        String::from_utf8(out).expect("utf-8")
    }

    #[test]
    fn a_removal_preview_names_the_rules_that_still_point_at_it() {
        let tunnels = json!({
            "connections": [{ "id": "jump", "host": "example" }],
            "rules": [
                { "id": "pg", "connectionId": "jump", "mcps": ["github"] },
                { "id": "other", "connectionId": "elsewhere", "mcps": [] }
            ]
        });
        assert_eq!(references_of("mcp", "github", &tunnels), vec![json!({ "kind": "rule", "name": "pg" })]);
        assert_eq!(references_of("connection", "jump", &tunnels), vec![json!({ "kind": "rule", "name": "pg" })]);
        assert!(references_of("job", "backup", &tunnels).is_empty());
        let shown = shown_section(
            &json!({ "ok": true, "manifest": { "mcps": { "github": {} } } }),
            Some("mcps"),
        ).expect("section");
        assert_eq!(shown["section"], "mcps");
        assert!(shown_section(&json!({}), Some("nope")).is_err());
        assert!(shown_section(&json!({}), Some("clients")).is_err());
    }
}
