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

//! The assistant's tool registry (SPEC §host.tools). Declarations are data collected at
//! plugin registration; a call is a route through the bound gateway router, a run on the
//! shared coordinator, or a handler the instance registered and loses at stop.
//!
//! The router is bound after `build_app` and unbound at teardown. Holding it is a cycle
//! (the router reaches this registry through `/api/tools`), so the lock is dropped before
//! the in-process request is awaited and the handle is cleared when the process stops.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use axum::http::{Method, Request};
use serde_json::{Map, Value};
use tower::util::ServiceExt;

use crate::host::descriptor::{ToolAnswer, ToolBinding, ToolDecl, ToolEffect};
use crate::services::runs::{RunCoordinator, RunState, SubmitError, SubmitRequest};

/// A handler a running instance registers. `Ok` is the result the answer projects.
/// `Err` is already a tool answer (`ok: false`), so a handler can refuse with a code.
pub type ToolHandler = Arc<
    dyn Fn(Value, String) -> Pin<Box<dyn Future<Output = Result<Value, Value>> + Send>>
        + Send
        + Sync,
>;

/// Who asked. The registry puts one on the in-process request; a run's actor is this
/// string, never an argument named `actor`.
#[derive(Clone, Debug)]
pub struct ToolCaller(pub String);

/// Whether a module is serving. The composition installs one over the plugin host.
/// Module `swiss` is always serving and does not consult this.
pub type ToolServing = Arc<dyn Fn(&str) -> bool + Send + Sync>;

const SWISS: &str = "swiss";

#[derive(Clone)]
struct Registered {
    module: String,
    decl: ToolDecl,
}

/// One declared tool and whether its module is serving (SPEC §host.tools).
#[derive(Clone, Debug)]
pub struct ListedTool {
    pub module: String,
    pub decl: ToolDecl,
    pub serving: bool,
}

/// One registry for the process (SPEC §host.tools). Held by [`super::RuntimeServices`].
pub struct ToolRegistry {
    runs: Arc<RunCoordinator>,
    decls: Mutex<Vec<Registered>>,
    handlers: Mutex<HashMap<String, ToolHandler>>,
    serving: Mutex<Option<ToolServing>>,
    router: Mutex<Option<axum::Router>>,
}

impl ToolRegistry {
    pub fn new(runs: Arc<RunCoordinator>) -> Arc<Self> {
        Arc::new(Self {
            runs,
            decls: Mutex::new(Vec::new()),
            handlers: Mutex::new(HashMap::new()),
            serving: Mutex::new(None),
            router: Mutex::new(None),
        })
    }

    /// The router `build_app` returned. Replaces any previous binding.
    pub fn bind(&self, router: axum::Router) {
        *self.router.lock().unwrap_or_else(|e| e.into_inner()) = Some(router);
    }

    /// Drop the router so teardown can release the cycle.
    pub fn unbind(&self) {
        *self.router.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    pub fn set_serving(&self, probe: ToolServing) {
        *self.serving.lock().unwrap_or_else(|e| e.into_inner()) = Some(probe);
    }

    /// Collect one owner's declarations. A duplicate name, or a name outside `{module}_`,
    /// is refused. An empty list is a plugin that offers nothing and is not an error.
    pub fn register_module(&self, module: &str, decls: &[ToolDecl]) -> Result<(), String> {
        if decls.is_empty() {
            return Ok(());
        }
        let mut owned = self.decls.lock().unwrap_or_else(|e| e.into_inner());
        if owned.iter().any(|row| row.module == module) {
            return Err(format!("module {module} already registered its tools"));
        }
        let mut fresh = Vec::with_capacity(decls.len());
        for decl in decls {
            check_decl(module, decl)?;
            if owned.iter().any(|row| row.decl.name == decl.name)
                || fresh.iter().any(|row: &Registered| row.decl.name == decl.name)
            {
                return Err(format!("duplicate tool name {}", decl.name));
            }
            fresh.push(Registered {
                module: module.to_string(),
                decl: decl.clone(),
            });
        }
        owned.extend(fresh);
        Ok(())
    }

    /// Replace one live declaration. A call holding the previous one then answers
    /// `tool.changed` (SPEC §host.tools).
    pub fn replace_declaration(&self, module: &str, decl: ToolDecl) -> Result<(), String> {
        check_decl(module, &decl)?;
        let mut owned = self.decls.lock().unwrap_or_else(|e| e.into_inner());
        let Some(row) = owned.iter_mut().find(|row| row.decl.name == decl.name) else {
            return Err(format!("tool {} is not declared", decl.name));
        };
        if row.module != module {
            return Err(format!("tool {} belongs to {}, not {module}", decl.name, row.module));
        }
        row.decl = decl;
        Ok(())
    }

    /// Every declaration, with whether its module is serving now.
    pub fn listed(&self) -> Vec<ListedTool> {
        let rows = self.decls.lock().unwrap_or_else(|e| e.into_inner()).clone();
        rows.into_iter()
            .map(|row| {
                let serving = self.is_serving(&row.module);
                ListedTool { module: row.module, decl: row.decl, serving }
            })
            .collect()
    }

    /// The instance's half of a handler binding. Refused unless this module declared
    /// `name` as a handler tool.
    pub fn set_handler(&self, module: &str, name: &str, handler: ToolHandler) -> Result<(), String> {
        {
            let decls = self.decls.lock().unwrap_or_else(|e| e.into_inner());
            let Some(row) = decls.iter().find(|row| row.decl.name == name) else {
                return Err(format!("tool {name} is not declared"));
            };
            if row.module != module {
                return Err(format!("tool {name} belongs to {}, not {module}", row.module));
            }
            if row.decl.binding != ToolBinding::Handler {
                return Err(format!("tool {name} is not a handler tool"));
            }
        }
        self.handlers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(name.to_string(), handler);
        Ok(())
    }

    pub fn drop_handlers(&self, names: &[String]) {
        let mut handlers = self.handlers.lock().unwrap_or_else(|e| e.into_inner());
        for name in names {
            handlers.remove(name);
        }
    }

    pub fn has_handler(&self, name: &str) -> bool {
        self.handlers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains_key(name)
    }

    /// The first declared handler tool of `decls` that has no handler yet.
    pub fn missing_handler(&self, decls: &[ToolDecl]) -> Option<String> {
        decls.iter().find_map(|decl| {
            if decl.binding == ToolBinding::Handler && !self.has_handler(&decl.name) {
                Some(decl.name.clone())
            } else {
                None
            }
        })
    }

    /// Every declaration in this build, sorted by name.
    pub fn list(&self) -> Vec<Value> {
        let rows = self.decls.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let mut out: Vec<Value> = rows
            .iter()
            .map(|row| {
                json_tool(row, self.is_serving(&row.module))
            })
            .collect();
        out.sort_by(|a, b| {
            a.get("name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .cmp(b.get("name").and_then(Value::as_str).unwrap_or(""))
        });
        out
    }

    /// Dispatch one call. `frozen`, when the caller kept a declaration, must still match
    /// the live one or the answer is `tool.changed`. `caller` becomes the run's actor and
    /// the in-process request's [`ToolCaller`]; an `actor` argument is refused.
    pub async fn call(
        &self,
        name: &str,
        args: &Value,
        caller: &str,
        frozen: Option<&ToolDecl>,
    ) -> Value {
        let decl = match self.checked(name, args, frozen) {
            Ok(decl) => decl,
            Err(refused) => return refused,
        };
        let result = match &decl.binding {
            ToolBinding::Route { method, path } => self.dispatch_route(method, path, args, caller).await,
            ToolBinding::Run { action } => self.dispatch_run(action, args, caller).await,
            ToolBinding::Handler => self.dispatch_handler(&decl.name, args, caller).await,
        };
        Self::answered(&decl, result)
    }

    /// What [ToolRegistry::call] checks before it dispatches: the tool is declared, the frozen
    /// declaration is still the live one, its module serves, and the arguments fit the schema.
    /// A caller that runs a handler tool itself (the assistant's `data_ask`) checks the same way
    /// and answers through [ToolRegistry::answered]. Err is the failure envelope.
    pub fn checked(&self, name: &str, args: &Value, frozen: Option<&ToolDecl>) -> Result<ToolDecl, Value> {
        let Some(row) = self.find(name) else {
            return Err(failure("tool.unknown", format!("no tool {name}"), None, None));
        };
        if let Some(frozen) = frozen {
            if !same_declaration(&row.decl, frozen) {
                return Err(failure("tool.changed", "start a new conversation", None, None));
            }
        }
        if !self.is_serving(&row.module) {
            return Err(failure(
                "module.off",
                format!("module {} is not serving", row.module),
                Some("Plugins"),
                None,
            ));
        }
        let Some(obj) = args.as_object() else {
            return Err(failure("args.invalid", "/", None, None));
        };
        if obj.contains_key("actor") {
            return Err(failure("args.invalid", "/actor", None, None));
        }
        if let Err(pointer) = check_args(&row.decl.schema, args) {
            return Err(failure("args.invalid", pointer, None, None));
        }
        Ok(row.decl)
    }

    /// A call's envelope: a result projected, masked and bounded by the declaration's answer,
    /// or the failure as it came.
    pub fn answered(decl: &ToolDecl, result: Result<Value, Value>) -> Value {
        match result {
            Ok(value) => answer_ok(value, &decl.answer),
            Err(err) => err,
        }
    }

    fn find(&self, name: &str) -> Option<Registered> {
        self.decls
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .find(|row| row.decl.name == name)
            .cloned()
    }

    fn is_serving(&self, module: &str) -> bool {
        if module == SWISS {
            return true;
        }
        self.serving
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .is_some_and(|probe| probe(module))
    }

    async fn dispatch_route(
        &self,
        method: &str,
        path: &str,
        args: &Value,
        caller: &str,
    ) -> Result<Value, Value> {
        let filled = fill_route(method, path, args).map_err(|pointer| failure("args.invalid", pointer, None, None))?;
        let router = self
            .router
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let Some(router) = router else {
            return Err(failure("failed", "the router is not bound", None, None));
        };
        let request = filled_request(filled, caller).map_err(|err| failure("failed", err, None, None))?;
        let response = router
            .oneshot(request)
            .await
            .map_err(|err| failure("failed", err.to_string(), None, None))?;
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
            .await
            .map_err(|err| failure("failed", err.to_string(), None, None))?;
        let parsed = serde_json::from_slice::<Value>(&bytes)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into_owned()));
        if status == axum::http::StatusCode::SERVICE_UNAVAILABLE {
            let error = error_text(&parsed, "the module is not serving");
            return Err(failure("module.off", error, Some("Plugins"), None));
        }
        if status.is_client_error() {
            let error = error_text(&parsed, status.as_str());
            return Err(failure("refused", error, None, Some(status.as_u16())));
        }
        if status.is_server_error() {
            let error = error_text(&parsed, status.as_str());
            return Err(failure("failed", error, None, None));
        }
        Ok(parsed)
    }

    async fn dispatch_run(&self, action: &str, args: &Value, caller: &str) -> Result<Value, Value> {
        let submitted = self
            .runs
            .submit(SubmitRequest {
                owner: "tool".to_string(),
                label: action.to_string(),
                action_type: action.to_string(),
                input: args.clone(),
                timeout_ms: 60_000,
                queue_if_busy: false,
                actor: caller.to_string(),
            })
            .map_err(|err| match err {
                SubmitError::Action(message) | SubmitError::Capacity(message) => {
                    failure("failed", message, None, None)
                }
            })?;
        let view = submitted
            .done
            .await
            .map_err(|_| failure("failed", "the run ended without a result", None, None))?;
        if view.state != RunState::Succeeded {
            let error = view
                .error
                .clone()
                .unwrap_or_else(|| format!("run {}", view.state.as_str()));
            return Err(failure("failed", error, None, None));
        }
        Ok(view.to_json(true))
    }

    async fn dispatch_handler(&self, name: &str, args: &Value, caller: &str) -> Result<Value, Value> {
        let handler = self
            .handlers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(name)
            .cloned();
        let Some(handler) = handler else {
            return Err(failure("failed", format!("tool {name} has no handler"), None, None));
        };
        handler(args.clone(), caller.to_string()).await
    }

    /// One route, for a handler that chooses among a module's routes (SPEC §host.tools).
    /// The caller's schema check has already run. The answer is the route's JSON, or a
    /// tool answer when the route refuses or fails.
    pub async fn call_route(
        &self,
        method: &str,
        path: &str,
        args: &Value,
        caller: &str,
    ) -> Result<Value, Value> {
        self.dispatch_route(method, path, args, caller).await
    }
}

#[derive(Debug)]
struct Filled {
    method: Method,
    uri: String,
    body: Option<Value>,
}

fn filled_request(filled: Filled, caller: &str) -> Result<Request<axum::body::Body>, String> {
    let mut builder = Request::builder()
        .method(filled.method)
        .uri(&filled.uri)
        .header("host", "127.0.0.1");
    let body = if let Some(value) = filled.body {
        let bytes = serde_json::to_vec(&value).map_err(|err| err.to_string())?;
        builder = builder.header("content-type", "application/json");
        axum::body::Body::from(bytes)
    } else {
        axum::body::Body::empty()
    };
    let mut request = builder.body(body).map_err(|err| err.to_string())?;
    request.extensions_mut().insert(ToolCaller(caller.to_string()));
    Ok(request)
}

/// Percent-encode `text` for a path segment or a query component.
fn pct(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(byte as char);
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

fn fill_route(method: &str, path: &str, args: &Value) -> Result<Filled, String> {
    let mut rest = args.as_object().cloned().ok_or_else(|| "/".to_string())?;
    let filled_path = fill_path(path, &mut rest)?;
    let http_method = Method::from_bytes(method.as_bytes()).map_err(|_| "/".to_string())?;
    let (uri, body) = match method {
        "GET" | "DELETE" => {
            let query = query_string(&mut rest)?;
            let uri = if query.is_empty() {
                filled_path
            } else {
                format!("{filled_path}?{query}")
            };
            (uri, None)
        }
        "POST" | "PUT" => (filled_path, Some(Value::Object(rest))),
        _ => return Err("/".to_string()),
    };
    Ok(Filled {
        method: http_method,
        uri,
        body,
    })
}

fn fill_path(template: &str, args: &mut Map<String, Value>) -> Result<String, String> {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(start) = rest.find('{') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let end = after.find('}').ok_or_else(|| "/".to_string())?;
        let key = &after[..end];
        if key.is_empty() || !key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return Err("/".to_string());
        }
        let value = args.remove(key).ok_or_else(|| pointer("", key))?;
        let text = scalar(&value).ok_or_else(|| pointer("", key))?;
        out.push_str(&pct(&text));
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

fn query_string(rest: &mut Map<String, Value>) -> Result<String, String> {
    let mut keys: Vec<String> = rest.keys().cloned().collect();
    keys.sort();
    let mut pairs = Vec::with_capacity(keys.len());
    for key in keys {
        let value = rest.remove(&key).unwrap_or(Value::Null);
        let text = scalar(&value).ok_or_else(|| pointer("", &key))?;
        pairs.push(format!("{}={}", pct(&key), pct(&text)));
    }
    Ok(pairs.join("&"))
}

fn scalar(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(flag) => Some(flag.to_string()),
        _ => None,
    }
}

fn check_decl(module: &str, decl: &ToolDecl) -> Result<(), String> {
    if !valid_tool_name(&decl.name) {
        return Err(format!(
            "tool name {} is not [a-z][a-z0-9_]{{0,63}}",
            decl.name
        ));
    }
    let prefix = format!("{module}_");
    if !decl.name.starts_with(&prefix) {
        return Err(format!(
            "tool {} is outside its owner's prefix {prefix}",
            decl.name
        ));
    }
    if decl.label.is_empty() || decl.label.chars().count() > 120 {
        return Err(format!("tool {} needs a short label", decl.name));
    }
    let words = decl.description.chars().count();
    if words == 0 || words > 1024 {
        return Err(format!("tool {} description must be 1 to 1024 characters", decl.name));
    }
    check_schema_decl(&decl.schema, &decl.name)?;
    let size = serde_json::to_vec(&decl.schema).map_err(|err| err.to_string())?.len();
    if size > 4096 {
        return Err(format!("tool {} schema is {size} bytes; the ceiling is 4096", decl.name));
    }
    match &decl.binding {
        ToolBinding::Route { method, path } => {
            if !matches!(method.as_str(), "GET" | "POST" | "PUT" | "DELETE") {
                return Err(format!("tool {} route method {method} is not GET, POST, PUT or DELETE", decl.name));
            }
            if !path.starts_with('/') {
                return Err(format!("tool {} route path must start with /", decl.name));
            }
        }
        ToolBinding::Run { action } => {
            if action.is_empty() {
                return Err(format!("tool {} names no action", decl.name));
            }
        }
        ToolBinding::Handler => {}
    }
    if decl.answer.max_bytes == 0 || decl.answer.max_bytes > ToolAnswer::MAX_MAX_BYTES {
        return Err(format!(
            "tool {} answer ceiling must be 1 to {} bytes",
            decl.name,
            ToolAnswer::MAX_MAX_BYTES
        ));
    }
    Ok(())
}

fn valid_tool_name(name: &str) -> bool {
    let mut chars = name.chars();
    if !matches!(chars.next(), Some(c) if c.is_ascii_lowercase()) {
        return false;
    }
    name.len() <= 64 && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

fn check_schema_decl(schema: &Value, at: &str) -> Result<(), String> {
    let Some(obj) = schema.as_object() else {
        return Err(format!("{at} schema is not an object"));
    };
    if obj.get("type").and_then(Value::as_str) != Some("object") {
        return Err(format!("{at} schema type must be object"));
    }
    if obj.get("additionalProperties") != Some(&Value::Bool(false)) {
        return Err(format!("{at} schema must set additionalProperties to false"));
    }
    let Some(props) = obj.get("properties").and_then(Value::as_object) else {
        return Err(format!("{at} schema needs a properties object"));
    };
    for (key, prop) in props {
        if key == "actor" {
            return Err(format!("{at} schema must not declare actor"));
        }
        let described = prop.get("description").and_then(Value::as_str).is_some_and(|d| !d.is_empty());
        if !described {
            return Err(format!("{at} property {key} has no description"));
        }
        // A nested object with additionalProperties true is an open map: env names
        // and a called tool's arguments are not known here. A closed nested object
        // still has to satisfy the same rules as the tool's own object.
        if prop.get("type").and_then(Value::as_str) == Some("object")
            && prop.get("additionalProperties") != Some(&Value::Bool(true))
        {
            check_schema_decl(prop, &format!("{at}.{key}"))?;
        }
        if let Some(items) = prop.get("items") {
            if items.get("type").and_then(Value::as_str) == Some("object") {
                check_schema_decl(items, &format!("{at}.{key}[]"))?;
            }
        }
    }
    Ok(())
}

fn check_args(schema: &Value, args: &Value) -> Result<(), String> {
    check_node(schema, args, "")
}

fn check_node(schema: &Value, value: &Value, pointer: &str) -> Result<(), String> {
    let here = if pointer.is_empty() { "/".to_string() } else { pointer.to_string() };
    if let Some(entries) = schema.get("enum").and_then(Value::as_array) {
        if !entries.iter().any(|item| item == value) {
            return Err(here);
        }
    }
    match schema.get("type").and_then(Value::as_str) {
        Some("object") => check_object(schema, value, pointer),
        Some("string") => value.is_string().then_some(()).ok_or(here),
        Some("number") => value.is_number().then_some(()).ok_or(here),
        Some("integer") => match value.as_number() {
            Some(number) if number.is_i64() || number.is_u64() => Ok(()),
            _ => Err(here),
        },
        Some("boolean") => value.is_boolean().then_some(()).ok_or(here),
        Some("null") => value.is_null().then_some(()).ok_or(here),
        Some("array") => {
            let Some(items) = value.as_array() else {
                return Err(here);
            };
            if let Some(item_schema) = schema.get("items") {
                for (index, item) in items.iter().enumerate() {
                    check_node(item_schema, item, &format!("{pointer}/{index}"))?;
                }
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

fn check_object(schema: &Value, value: &Value, pointer: &str) -> Result<(), String> {
    let here = if pointer.is_empty() { "/".to_string() } else { pointer.to_string() };
    let Some(obj) = value.as_object() else {
        return Err(here);
    };
    let props = schema.get("properties").and_then(Value::as_object);
    let additional = schema.get("additionalProperties").and_then(Value::as_bool).unwrap_or(true);
    if !additional {
        for key in obj.keys() {
            if !props.is_some_and(|props| props.contains_key(key)) {
                return Err(pointer_join(pointer, key));
            }
        }
    }
    if let Some(required) = schema.get("required").and_then(Value::as_array) {
        for item in required {
            let Some(key) = item.as_str() else {
                continue;
            };
            if !obj.contains_key(key) {
                return Err(pointer_join(pointer, key));
            }
        }
    }
    if let Some(props) = props {
        for (key, prop) in props {
            if let Some(child) = obj.get(key) {
                check_node(prop, child, &pointer_join(pointer, key))?;
            }
        }
    }
    Ok(())
}

fn pointer(base: &str, key: &str) -> String {
    pointer_join(base, key)
}

fn pointer_join(base: &str, key: &str) -> String {
    format!("{base}/{}", key.replace('~', "~0").replace('/', "~1"))
}

fn same_declaration(live: &ToolDecl, frozen: &ToolDecl) -> bool {
    live.name == frozen.name
        && live.effect == frozen.effect
        && live.schema == frozen.schema
        && live.binding == frozen.binding
        && live.answer == frozen.answer
}

fn answer_ok(result: Value, answer: &ToolAnswer) -> Value {
    let projected = project(&result, &answer.keep);
    let masked = mask_value(projected);
    let (bounded, truncated) = bound(masked, answer.max_bytes);
    let mut env = serde_json::json!({"ok": true, "result": bounded});
    if truncated {
        env["truncated"] = serde_json::json!(true);
    }
    mask_value(env)
}

fn failure(code: &str, error: impl Into<String>, hint: Option<&str>, status: Option<u16>) -> Value {
    let mut body = serde_json::json!({"ok": false, "code": code, "error": error.into()});
    if let Some(hint) = hint {
        body["hint"] = serde_json::json!(hint);
    }
    if let Some(status) = status {
        body["status"] = serde_json::json!(status);
    }
    mask_value(body)
}

fn error_text(parsed: &Value, fallback: &str) -> String {
    parsed
        .get("error")
        .and_then(Value::as_str)
        .unwrap_or(fallback)
        .to_string()
}

fn project(value: &Value, keep: &[String]) -> Value {
    if keep.is_empty() {
        return value.clone();
    }
    let mut out = serde_json::json!({});
    for pointer in keep {
        if let Some(found) = lookup(value, pointer) {
            insert_pointer(&mut out, pointer, found);
        }
    }
    out
}

fn lookup(value: &Value, pointer: &str) -> Option<Value> {
    if pointer.is_empty() || pointer == "/" {
        return Some(value.clone());
    }
    let mut current = value;
    for segment in pointer.trim_start_matches('/').split('/') {
        let key = segment.replace("~1", "/").replace("~0", "~");
        current = current.get(key)?;
    }
    Some(current.clone())
}

fn insert_pointer(dest: &mut Value, pointer: &str, found: Value) {
    if pointer.is_empty() || pointer == "/" {
        *dest = found;
        return;
    }
    let segments: Vec<String> = pointer
        .trim_start_matches('/')
        .split('/')
        .map(|segment| segment.replace("~1", "/").replace("~0", "~"))
        .collect();
    let mut cursor = dest;
    for (index, segment) in segments.iter().enumerate() {
        if index + 1 == segments.len() {
            if let Some(obj) = cursor.as_object_mut() {
                obj.insert(segment.clone(), found);
            }
            return;
        }
        if !cursor.get(segment).is_some_and(Value::is_object) {
            if let Some(obj) = cursor.as_object_mut() {
                obj.insert(segment.clone(), serde_json::json!({}));
            }
        }
        cursor = match cursor.get_mut(segment) {
            Some(next) => next,
            None => return,
        };
    }
}

/// The longest leading part of `value` whose JSON fits `max` bytes: the first entries of an
/// object or an array, the first characters of a string. Each entry is measured once and a
/// string's cut is found by halving, so a large answer costs about its own size.
fn bound(value: Value, max: usize) -> (Value, bool) {
    if json_len(&value) <= max {
        return (value, false);
    }
    match value {
        Value::Object(map) => {
            let mut kept = serde_json::Map::new();
            let mut used = 2;
            for (key, item) in map {
                let cost = str_json_len(&key) + 1 + json_len(&item) + usize::from(!kept.is_empty());
                if used + cost > max {
                    break;
                }
                used += cost;
                kept.insert(key, item);
            }
            (Value::Object(kept), true)
        }
        Value::Array(items) => {
            let mut kept = Vec::new();
            let mut used = 2;
            for item in items {
                let cost = json_len(&item) + usize::from(!kept.is_empty());
                if used + cost > max {
                    break;
                }
                used += cost;
                kept.push(item);
            }
            (Value::Array(kept), true)
        }
        Value::String(text) => {
            // ends[n - 1] is the byte end of the first n characters.
            let ends: Vec<usize> = text.char_indices().skip(1).map(|(at, _)| at).chain(std::iter::once(text.len())).collect();
            let (mut low, mut high) = (0usize, ends.len());
            while low < high {
                let mid = (low + high).div_ceil(2);
                if str_json_len(&text[..ends[mid - 1]]) <= max {
                    low = mid;
                } else {
                    high = mid - 1;
                }
            }
            let end = if low == 0 { 0 } else { ends[low - 1] };
            (Value::String(text[..end].to_string()), true)
        }
        _ => (Value::Null, true),
    }
}

fn str_json_len(text: &str) -> usize {
    serde_json::to_string(text).map(|json| json.len()).unwrap_or(usize::MAX)
}

fn json_len(value: &Value) -> usize {
    value.to_string().len()
}

fn mask_value(value: Value) -> Value {
    let secrets = swiss_core::secure::secretstore::mask_values();
    if secrets.is_empty() { value } else { mask_json(value, &secrets) }
}

/// Mask text before JSON escapes it, including credentials in dynamic object keys.
fn mask_json(value: Value, secrets: &[String]) -> Value {
    let mask = |mut text: String| {
        for secret in secrets {
            if text.contains(secret) {
                text = text.replace(secret, swiss_core::secure::literal::MASK);
            }
        }
        text
    };
    match value {
        Value::String(text) => Value::String(mask(text)),
        Value::Array(items) => Value::Array(items.into_iter().map(|item| mask_json(item, secrets)).collect()),
        Value::Object(fields) => Value::Object(
            fields.into_iter().map(|(key, value)| (mask(key), mask_json(value, secrets))).collect(),
        ),
        Value::Number(number) => {
            let text = number.to_string();
            if secrets.iter().any(|secret| text.contains(secret)) {
                Value::String(mask(text))
            } else {
                Value::Number(number)
            }
        }
        other => other,
    }
}

fn json_tool(row: &Registered, serving: bool) -> Value {
    serde_json::json!({
        "name": row.decl.name,
        "module": row.module,
        "effect": row.decl.effect.as_str(),
        "label": row.decl.label,
        "description": row.decl.description,
        "schema": row.decl.schema,
        "serving": serving,
    })
}

/// A tool answer a handler returns as `Err`. Masked, like every other answer.
pub fn tool_error(code: &str, error: impl Into<String>) -> Value {
    failure(code, error, None, None)
}

/// A partial result keeps the same projection, vault masking and byte ceiling as a success.
pub fn tool_error_with_result(code: &str, error: String, result: Value, answer: &ToolAnswer) -> Value {
    let mut envelope = answer_ok(result, answer);
    envelope["ok"] = Value::Bool(false);
    envelope["code"] = Value::String(code.into());
    envelope["error"] = mask_value(Value::String(error));
    envelope
}

/// A JSON Schema object with `additionalProperties: false`. Each property is
/// `(name, type, description)`. A property of type `object` is an open map.
/// `required` lists the names that must be present.
pub fn tool_schema(properties: &[(&str, &str, &str)], required: &[&str]) -> Value {
    let mut props = Map::new();
    for (name, kind, description) in properties {
        let mut node = serde_json::json!({"type": kind, "description": description});
        if *kind == "object" {
            node["additionalProperties"] = serde_json::json!(true);
        }
        props.insert((*name).to_string(), node);
    }
    let mut schema = serde_json::json!({
        "type": "object",
        "additionalProperties": false,
        "properties": Value::Object(props),
    });
    if !required.is_empty() {
        schema["required"] = serde_json::json!(required);
    }
    schema
}

fn declared(
    name: &str,
    effect: ToolEffect,
    label: &str,
    description: &str,
    schema: Value,
    binding: ToolBinding,
) -> ToolDecl {
    ToolDecl {
        name: name.to_string(),
        effect,
        label: label.to_string(),
        description: description.to_string(),
        schema,
        binding,
        answer: ToolAnswer::default(),
    }
}

/// A route-bound tool. `route` is `(method, path)`. `properties` are
/// `(name, json type, description)`.
pub fn route_tool(
    name: &str,
    effect: ToolEffect,
    label: &str,
    description: &str,
    route: (&str, &str),
    properties: &[(&str, &str, &str)],
    required: &[&str],
) -> ToolDecl {
    declared(
        name,
        effect,
        label,
        description,
        tool_schema(properties, required),
        ToolBinding::Route { method: route.0.to_string(), path: route.1.to_string() },
    )
}

/// A run-bound tool. The arguments are the action's input.
pub fn run_tool(
    name: &str,
    effect: ToolEffect,
    label: &str,
    description: &str,
    action: &str,
    properties: &[(&str, &str, &str)],
    required: &[&str],
) -> ToolDecl {
    declared(
        name,
        effect,
        label,
        description,
        tool_schema(properties, required),
        ToolBinding::Run { action: action.to_string() },
    )
}

/// A handler-bound tool. The instance registers the handler at start.
pub fn handler_tool(
    name: &str,
    effect: ToolEffect,
    label: &str,
    description: &str,
    properties: &[(&str, &str, &str)],
    required: &[&str],
) -> ToolDecl {
    declared(
        name,
        effect,
        label,
        description,
        tool_schema(properties, required),
        ToolBinding::Handler,
    )
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::{bound, check_args, fill_route, json_len, ToolRegistry};
    use crate::host::descriptor::{ToolAnswer, ToolBinding, ToolDecl, ToolEffect};
    use crate::services::action::ActionRegistry;
    use crate::services::runs::RunCoordinator;
    use serde_json::Value;
    use axum::extract::{Json, Path};
    use axum::routing::post;
    use serde_json::json;

    #[test]
    fn output_masking_covers_escaped_values_and_dynamic_keys() {
        let sample = "quote\"slash\\line\nend";
        let mask = swiss_core::secure::literal::MASK;
        let value = json!({ (sample): [sample, { "message": format!("around {sample} text") }], "count": 7 });
        assert_eq!(
            super::mask_json(value, &[sample.to_string()]),
            json!({ (mask): [mask, { "message": format!("around {mask} text") }], "count": 7 }),
        );
    }

    fn schema(properties: Value) -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": properties,
        })
    }

    fn decl(name: &str, binding: ToolBinding) -> ToolDecl {
        ToolDecl {
            name: name.to_string(),
            effect: ToolEffect::Read,
            label: "Ping".to_string(),
            description: "Answers a ping.".to_string(),
            schema: schema(json!({
                "name": {"type": "string", "description": "The path segment."},
                "note": {"type": "string", "description": "A note carried in the body or query."}
            })),
            binding,
            answer: ToolAnswer::default(),
        }
    }

    fn registry() -> Arc<ToolRegistry> {
        let actions = Arc::new(ActionRegistry::new());
        let bus = swiss_bus::Bus::new(Arc::new(String::new));
        let runs = RunCoordinator::new(actions, bus);
        let tools = ToolRegistry::new(runs);
        tools.set_serving(Arc::new(|_| true));
        tools
    }

    #[test]
    fn a_duplicate_or_foreign_prefixed_tool_name_is_refused_at_registration() {
        let tools = registry();
        let dup = tools
            .register_module("demo", &[decl("demo_a", ToolBinding::Handler), decl("demo_a", ToolBinding::Handler)])
            .expect_err("a repeated name");
        assert!(dup.contains("duplicate"), "{dup}");
        let foreign = tools
            .register_module("demo", &[decl("mcp_stop", ToolBinding::Handler)])
            .expect_err("another owner's prefix");
        assert!(foreign.contains("prefix"), "{foreign}");
        tools
            .register_module("demo", &[decl("demo_a", ToolBinding::Handler)])
            .expect("the first owner");
        let again = tools.register_module("other", &[decl("demo_a", ToolBinding::Handler)]);
        assert!(again.is_err(), "a second owner cannot take the name");
    }

    #[test]
    fn arguments_the_schema_refuses_answer_args_invalid_with_the_pointer() {
        let properties = json!({
            "note": {"type": "string", "description": "A note."}
        });
        let err = check_args(&schema(properties), &json!({"note": "ok", "extra": 1})).expect_err("an extra key");
        assert_eq!(err, "/extra");
        let err = check_args(
            &schema(json!({"note": {"type": "string", "description": "A note."}})),
            &json!({"note": 3}),
        )
        .expect_err("a number where a string is required");
        assert_eq!(err, "/note");
    }

    #[tokio::test]
    async fn a_route_tool_fills_its_path_and_body_from_the_arguments() {
        let filled = fill_route(
            "POST",
            "/api/item/{name}",
            &json!({"name": "a b/c", "note": "x"}),
        )
        .expect("the placeholder is present");
        assert_eq!(filled.uri, "/api/item/a%20b%2Fc");
        assert_eq!(filled.body, Some(json!({"note": "x"})));
        let listed = fill_route("GET", "/api/item/{name}", &json!({"name": "a b", "note": "1 2"})).expect("query");
        assert_eq!(listed.uri, "/api/item/a%20b?note=1%202");
        assert!(listed.body.is_none());
        let missing = fill_route("POST", "/api/item/{name}", &json!({"note": "x"})).expect_err("no placeholder");
        assert_eq!(missing, "/name");

        let tools = registry();
        tools
            .register_module("demo", &[decl(
                "demo_item",
                ToolBinding::Route { method: "POST".into(), path: "/api/item/{name}".into() },
            )])
            .expect("register");
        async fn posted(Path(name): Path<String>, Json(body): Json<Value>) -> Json<Value> {
            Json(json!({"name": name, "body": body}))
        }
        tools.bind(axum::Router::new().route("/api/item/{name}", post(posted)));
        let answer = tools
            .call("demo_item", &json!({"name": "a b", "note": "x"}), "api", None)
            .await;
        assert_eq!(answer["ok"], json!(true), "{answer}");
        assert_eq!(answer["result"]["name"], json!("a b"));
        assert_eq!(answer["result"]["body"]["note"], json!("x"));
    }

    #[tokio::test]
    async fn a_changed_declaration_answers_tool_changed() {
        let tools = registry();
        let live = decl("demo_a", ToolBinding::Handler);
        tools.register_module("demo", std::slice::from_ref(&live)).expect("register");
        let mut frozen = live.clone();
        frozen.schema["properties"]["note"]["description"] = json!("Different.");
        // A description is not the declaration the call compares. The schema object is,
        // so a changed description is a changed schema.
        let answer = tools.call("demo_a", &json!({"note": "x"}), "api", Some(&frozen)).await;
        assert_eq!(answer["code"], json!("tool.changed"), "{answer}");
        assert_eq!(answer["error"], json!("start a new conversation"));
        let same = tools.call("demo_a", &json!({"note": "x"}), "api", Some(&live)).await;
        assert_eq!(same["code"], json!("failed"), "a matching declaration is dispatched, and this one has no handler: {same}");
    }

    // SPEC §host.tools: an answer over its ceiling keeps its longest leading part, and a
    // large answer is cut in about its own size (each entry measured once).
    #[test]
    fn an_answer_over_its_ceiling_keeps_the_longest_part_that_fits() {
        for max in 0..40 {
            let text = "ab\"c\u{1}é\n€xyz".repeat(3);
            let (cut, truncated) = bound(json!(text), max);
            let kept = cut.as_str().expect("a string").to_string();
            assert!(truncated && text.starts_with(&kept), "{max}: {kept:?}");
            assert!(json_len(&cut) <= max || kept.is_empty(), "{max}: {kept:?}");
            if let Some(next) = text[kept.len()..].chars().next() {
                let longer = format!("{kept}{next}");
                assert!(json_len(&json!(longer)) > max, "{max}: {kept:?} could keep one more");
            }
            let items: Vec<Value> = (0..12).map(|n| json!({ "n": n, "s": "x".repeat(n) })).collect();
            let (cut, _) = bound(json!(items), max + 20);
            let kept = cut.as_array().expect("an array");
            assert!(json_len(&cut) <= max + 20 || kept.is_empty(), "{max}: {cut}");
            assert_eq!(kept[..], items[..kept.len()], "a leading part");
            if kept.len() < items.len() {
                assert!(json_len(&json!(items[..=kept.len()])) > max + 20, "{max}: one more item would fit");
            }
            let map: serde_json::Map<String, Value> = (0..12).map(|n| (format!("k{n:02}"), json!("v".repeat(n)))).collect();
            let (cut, _) = bound(Value::Object(map.clone()), max + 20);
            let kept = cut.as_object().expect("an object");
            assert!(json_len(&cut) <= max + 20 || kept.is_empty(), "{max}: {cut}");
            let leading: serde_json::Map<String, Value> = map.clone().into_iter().take(kept.len()).collect();
            assert_eq!(kept, &leading, "a leading part");
            if kept.len() < map.len() {
                let more: serde_json::Map<String, Value> = map.clone().into_iter().take(kept.len() + 1).collect();
                assert!(json_len(&Value::Object(more)) > max + 20, "{max}: one more entry would fit");
            }
        }
        // Two megabytes of text and two hundred thousand items: the old per-character and
        // per-item re-serialization would not finish here.
        let (cut, _) = bound(json!("y".repeat(2 << 20)), 16 * 1024);
        assert_eq!(json_len(&cut), 16 * 1024);
        let (cut, _) = bound(json!(vec![1; 200_000]), 16 * 1024);
        assert!(json_len(&cut) <= 16 * 1024 && cut.as_array().is_some_and(|kept| kept.len() > 8000));
    }
}
