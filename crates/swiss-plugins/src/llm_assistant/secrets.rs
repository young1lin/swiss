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

//! A request for a secret (SPEC §llm.assistant). The model names the slot. The
//! human types the value into the vault. Nothing here holds the value, its
//! length, or a quote of a prompt that contained one.

use axum::http::StatusCode;
use axum::response::Response;
use serde_json::{json, Value};

use swiss_core::secure::secretstore::{self, valid_name};

pub const VAULT_UNCHANGED: &str = "the vault does not hold it";

/// What the model asked for. No value.
#[derive(Debug)]
pub struct Ask {
    pub name: String,
    pub purpose: String,
    pub used_by: Value,
    pub where_url: Option<String>,
    pub format: Option<String>,
    pub group: String,
    pub keep: bool,
}

/// Why a prompt was refused and where: the span as byte offsets into the prompt, never its text.
#[derive(Debug)]
pub struct PromptRefusal {
    pub error: String,
    pub start: usize,
    pub end: usize,
}

impl PromptRefusal {
    /// 400 `prompt.secret` with the span, so a surface can mark it in the words it kept.
    pub fn response(&self) -> Response {
        swiss_host::reply::admin_json(
            StatusCode::BAD_REQUEST,
            json!({
                "error": self.error,
                "code": "prompt.secret",
                "span": { "start": self.start, "end": self.end },
            }),
        )
    }
}

/// Refuse a prompt that looks like a credential or that contains a stored value.
/// The sentence names offsets and a rule, never the span.
pub fn prompt_refusal(prompt: &str) -> Option<PromptRefusal> {
    if let Some((start, end, rule)) = swiss_memory::secrets::first_span(prompt) {
        return Some(PromptRefusal { error: format!("a credential ({rule}) spans bytes {start}..{end}"), start, end });
    }
    if let Some((start, end)) = secretstore::stored_span(prompt) {
        return Some(PromptRefusal { error: format!("a stored secret spans bytes {start}..{end}"), start, end });
    }
    None
}

pub fn parse(args: &Value) -> Result<Ask, String> {
    let obj = args.as_object().ok_or("arguments must be an object")?;
    let name = text(obj, "name", true)?.unwrap_or_default();
    if !valid_name(&name) {
        return Err("name must be a lowercase letter, then lowercase letters, digits or -, 64 at most".into());
    }
    let purpose = text(obj, "purpose", true)?.unwrap_or_default();
    let chars = purpose.chars().count();
    if !(1..=500).contains(&chars) {
        return Err("purpose must be 1 to 500 characters".into());
    }
    let used_by = match obj.get("usedBy") {
        None => json!([]),
        Some(value) => check_used_by(value)?,
    };
    let where_url = match text(obj, "where", false)? {
        None => None,
        Some(url) if url.starts_with("https://") && !url.chars().any(char::is_whitespace) => Some(url),
        Some(_) => return Err("where must be an https url".into()),
    };
    let format = match text(obj, "format", false)? {
        None => None,
        Some(hint) if (1..=80).contains(&hint.chars().count()) => Some(hint),
        Some(_) => return Err("format must be 1 to 80 characters".into()),
    };
    let group = text(obj, "group", false)?.unwrap_or_else(|| "default".into());
    if !secretstore::vault_groups().iter().any(|known| known == &group) {
        return Err(format!("unknown group {group}"));
    }
    let keep = match text(obj, "ifExists", false)?.as_deref() {
        None | Some("keep") => true,
        Some("replace") => false,
        Some(_) => return Err("ifExists must be keep or replace".into()),
    };
    for key in obj.keys() {
        if !matches!(key.as_str(), "name" | "purpose" | "usedBy" | "where" | "format" | "group" | "ifExists") {
            return Err(format!("unknown argument {key}"));
        }
    }
    Ok(Ask { name, purpose, used_by, where_url, format, group, keep })
}

fn text(obj: &serde_json::Map<String, Value>, key: &str, required: bool) -> Result<Option<String>, String> {
    match obj.get(key) {
        None if required => Err(format!("{key} is required")),
        None => Ok(None),
        Some(Value::String(text)) if !text.trim().is_empty() => Ok(Some(text.trim().to_string())),
        Some(Value::String(_)) if !required => Ok(None),
        Some(_) => Err(format!("{key} must be a string")),
    }
}

fn check_used_by(value: &Value) -> Result<Value, String> {
    let Some(items) = value.as_array() else {
        return Err("usedBy must be a list".into());
    };
    if items.len() > 8 {
        return Err("usedBy holds at most 8 places".into());
    }
    for item in items {
        let Some(obj) = item.as_object() else {
            return Err("usedBy entries are objects".into());
        };
        for key in ["kind", "ref", "field"] {
            let Some(text) = obj.get(key).and_then(Value::as_str) else {
                return Err(format!("usedBy.{key} is required"));
            };
            if text.is_empty() || text.chars().count() > 64 {
                return Err(format!("usedBy.{key} must be 1 to 64 characters"));
            }
        }
        if obj.len() != 3 {
            return Err("usedBy entries take kind, ref and field".into());
        }
    }
    Ok(value.clone())
}

/// Who asked: the conversation, and the agent and model when the run named them.
pub struct Asker<'a> {
    pub run_id: i64,
    pub agent: Option<&'a str>,
    pub model: Option<&'a str>,
}

/// The fields a surface may see. No value and no length.
pub fn fields(id: &str, ask: &Ask, exists: bool, asker: &Asker<'_>) -> Value {
    let mut out = json!({
        "id": id,
        "name": ask.name,
        "purpose": ask.purpose,
        "usedBy": ask.used_by,
        "group": ask.group,
        "exists": exists,
        "runId": asker.run_id,
    });
    if let Some(agent) = asker.agent {
        out["agent"] = json!(agent);
    }
    if let Some(model) = asker.model {
        out["model"] = json!(model);
    }
    if let Some(url) = &ask.where_url {
        out["where"] = json!(url);
    }
    if let Some(hint) = &ask.format {
        out["format"] = json!(hint);
    }
    out
}

/// What the model is told. The reference is a name, never a value.
pub fn answered(name: &str, status: &str) -> Value {
    json!({
        "ok": true,
        "name": name,
        "status": status,
        "ref": format!("${{secret://{name}}}"),
    })
}
