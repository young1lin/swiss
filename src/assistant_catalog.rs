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

//! The tools of this build (SPEC §host.tools). Each one binds a route or a run that
//! already exists, except the four handlers: gateway status, the gateway log, and
//! the two tunnel controls, which choose between a rule and start-all or stop-all.
//!
//! Where the route and an earlier name disagree, the tool follows the route:
//! `mcp_details` is `GET /api/mcps/{name}/details` (`{kind}` lists tools, resources or
//! prompts only); `memory_search` is `GET /api/knowledge/search`; `remote_run_output`
//! is `GET /api/remote/runs/{id}/output`.

use std::io::{Read, Seek, SeekFrom};
use std::sync::Arc;
use std::time::Instant;

use serde_json::{json, Map, Value};

use swiss_host::host::{PluginHost, PluginState, ToolAnswer, ToolDecl, ToolEffect};
use swiss_host::services::tools::{handler_tool, route_tool, tool_error, ToolHandler};

const NONE: &[(&str, &str, &str)] = &[];
const NO: &[&str] = &[];

fn read(
    name: &str,
    label: &str,
    description: &str,
    method: &str,
    path: &str,
    properties: &[(&str, &str, &str)],
    required: &[&str],
) -> ToolDecl {
    route_tool(name, ToolEffect::Read, label, description, (method, path), properties, required)
}

fn operate(
    name: &str,
    label: &str,
    description: &str,
    method: &str,
    path: &str,
    properties: &[(&str, &str, &str)],
    required: &[&str],
) -> ToolDecl {
    route_tool(name, ToolEffect::Operate, label, description, (method, path), properties, required)
}

fn configure(
    name: &str,
    label: &str,
    description: &str,
    method: &str,
    path: &str,
    properties: &[(&str, &str, &str)],
    required: &[&str],
) -> ToolDecl {
    route_tool(name, ToolEffect::Configure, label, description, (method, path), properties, required)
}

fn exec_route(
    name: &str,
    label: &str,
    description: &str,
    method: &str,
    path: &str,
    properties: &[(&str, &str, &str)],
    required: &[&str],
) -> ToolDecl {
    route_tool(name, ToolEffect::Exec, label, description, (method, path), properties, required)
}

/// Host-owned tools. The composition registers the handlers beside these declarations.
pub fn swiss_tools() -> Vec<ToolDecl> {
    vec![
        handler_tool(
            "swiss_status",
            ToolEffect::Read,
            "Gateway status",
            "Build, the port the gateway listens on, uptime and each module's state. An assistant caller also gets toolsCurrent, missing and off.",
            NONE,
            NO,
        ),
        operate(
            "swiss_module_enable",
            "Enable a module",
            "Enable one plugin and start it.",
            "POST",
            "/api/plugins/{id}/enable",
            &[("id", "string", "The plugin id, such as mcp or tunnels.")],
            &["id"],
        ),
        operate(
            "swiss_module_disable",
            "Disable a module",
            "Disable one plugin. A running child it owns is reaped with it.",
            "POST",
            "/api/plugins/{id}/disable",
            &[("id", "string", "The plugin id to disable.")],
            &["id"],
        ),
        handler_tool(
            "swiss_config_schema",
            ToolEffect::Read,
            "Config schema",
            "What a fragment for swiss_config_plan may say: each section's keys, required fields and rules. section is mcps, plugins, tunnels, remote or clients (an SSH connection is tunnels.connections, a remote target remote.targets); plugins.<id> is that plugin's own config, such as plugins.llm.",
            &[("section", "string", "One section, or plugins.<id>. Omit for every section.")],
            NO,
        ),
        handler_tool(
            "swiss_config_show",
            ToolEffect::Read,
            "Gateway config",
            "This gateway's state as a manifest, masked, with references kept. section names one of machine, secrets, plugins, tunnels, mcps or remote.",
            &[("section", "string", "One section. Omit for the whole manifest.")],
            NO,
        ),
        handler_tool(
            "swiss_config_plan",
            ToolEffect::Read,
            "Plan a change",
            "Check a manifest fragment and say what it would change. Writes nothing. A secrets section is refused.",
            &[(
                "fragment",
                "object",
                "A manifest fragment: mcps.<name>, plugins.<id> (enabled, config; an llm agent is plugins.llm.config.agents.<name>), tunnels, remote.targets or clients.<claude|codex|cursor>. swiss_config_schema says what each section takes.",
            )],
            &["fragment"],
        ),
        handler_tool(
            "swiss_config_apply",
            ToolEffect::Configure,
            "Apply a plan",
            "Apply a stored plan when the gateway still matches it. planId is the one swiss_config_plan returned.",
            &[("planId", "string", "The plan to apply.")],
            &["planId"],
        ),
        handler_tool(
            "swiss_config_remove",
            ToolEffect::Configure,
            "Remove a definition",
            "Delete one mcp, job, connection, rule or target through that kind's own route. A kind with no delete route is refused.",
            &[
                ("kind", "string", "mcp, job, connection, rule or target."),
                ("name", "string", "The definition's name, or its id for a connection, rule or target."),
            ],
            &["kind", "name"],
        ),
        secret_request_tool(),
        read(
            "swiss_secret_list",
            "Secret names",
            "Secret names, groups and update times. Never a value.",
            "GET",
            "/api/secrets",
            NONE,
            NO,
        ),
        configure(
            "swiss_secret_delete",
            "Delete a secret",
            "Delete one secret from the vault. Its value cannot be read back or restored, and a definition that still references it stops resolving; swiss_config_show finds the references.",
            "DELETE",
            "/api/secrets/{name}",
            &[
                ("name", "string", "The secret's name."),
                ("rev", "integer", "The vault revision swiss_secret_list answered as rev."),
            ],
            &["name", "rev"],
        ),
        handler_tool(
            "swiss_logs",
            ToolEffect::Read,
            "Gateway log",
            "The gateway log's tail, at most 200 lines. Lines are masked.",
            &[("lines", "integer", "How many lines to keep, from 1 to 200. Omit for 200.")],
            NO,
        ),
        read("swiss_runs", "Runs", "Runs on this gateway, newest first.", "GET", "/api/runs", NONE, NO),
        read(
            "swiss_run_output",
            "Run output",
            "One run's recorded output.",
            "GET",
            "/api/runs/{id}/output",
            &[
                ("id", "string", "The run id."),
                ("after", "string", "Return output after this byte cursor."),
                ("max", "string", "The most bytes to return."),
            ],
            &["id"],
        ),
        operate(
            "swiss_run_cancel",
            "Cancel a run",
            "Cancel one run that is still going.",
            "POST",
            "/api/runs/{id}/cancel",
            &[("id", "string", "The run id to cancel.")],
            &["id"],
        ),
        read("swiss_skills", "Skills", "Skill directories this gateway knows.", "GET", "/api/skills", NONE, NO),
        read(
            "swiss_update_check",
            "Update check",
            "Whether a newer release exists. Applying it stays the human's.",
            "GET",
            "/api/update/check",
            NONE,
            NO,
        ),
        configure(
            "swiss_port_set",
            "Move the gateway's port",
            "Move the gateway to another port, 1024 to 65535. It restarts there once this send has answered, so say so in the answer; the port is saved for every later start and the panel follows. The current port is in swiss_status.",
            "POST",
            "/api/gateway/port",
            &[
                ("port", "integer", "The new port."),
                ("clients", "boolean", "Rewrite the Claude Code, Codex and Cursor entries that point at the old port. Default true."),
            ],
            &["port"],
        ),
        configure(
            "swiss_skill_install",
            "Install a skill",
            "Install one shipped skill into a seat. Pass root for a default seat, or dir for a recorded seat, not both.",
            "POST",
            "/api/skills/install",
            &[
                ("name", "string", "The skill name this binary ships."),
                ("root", "string", "A default seat's root. Pass this or dir, not both."),
                ("dir", "string", "A recorded seat's directory. Pass this or root, not both."),
            ],
            &["name"],
        ),
        configure(
            "swiss_skills_refresh",
            "Refresh installed skills",
            "Rewrite every shipped skill already installed, in every seat, from this build. A skill never installed stays out.",
            "POST",
            "/api/skills/refresh",
            NONE,
            NO,
        ),
        configure(
            "swiss_autostart_set",
            "Start at sign-in",
            "Start swiss when this user signs in, or stop doing so. swiss_config_show section machine says whether it is on.",
            "PUT",
            "/api/autostart",
            &[("enabled", "boolean", "True to start at sign-in, false to stop.")],
            &["enabled"],
        ),
        configure(
            "swiss_path_set",
            "swiss on PATH",
            "Put the directory holding the swiss binary on this user's PATH, or take it off. A terminal opened earlier keeps its old PATH. swiss_config_show section machine says whether it is on.",
            "PUT",
            "/api/user-path",
            &[("enabled", "boolean", "True to put it on PATH, false to take it off.")],
            &["enabled"],
        ),
        grouped(configure(
            "swiss_groups_set",
            "Set a section's groups",
            "Replace one section's group list, in order: add a name to create a group, reorder to reorder. A group left out is deleted and its members move to the first group. The current list is the groups that section's list answers (mcp_list, tunnels_list connGroups and ruleGroups, jobs_list, swiss_secret_list).",
            "PUT",
            "/api/groups/{scope}",
            &[("scope", "string", "mcps, conns (SSH connections), rules (port forwards), jobs, secrets or tokens."), ("groups", "array", "Every group name, in order.")],
            &["scope", "groups"],
        )),
        grouped(configure(
            "swiss_group_rename",
            "Rename a group",
            "Rename one group in place; it keeps its position and its members.",
            "POST",
            "/api/groups/{scope}/rename",
            &[
                ("scope", "string", "mcps, conns (SSH connections), rules (port forwards), jobs, secrets or tokens."),
                ("from", "string", "The group's name now."),
                ("to", "string", "The new name."),
            ],
            &["scope", "from", "to"],
        )),
        grouped(configure(
            "swiss_group_move",
            "Move into a group",
            "Put one member into a group. id is the MCP, job or secret name, or the connection, rule or token id.",
            "PUT",
            "/api/groups/{scope}/members/{id}",
            &[
                ("scope", "string", "mcps, conns (SSH connections), rules (port forwards), jobs, secrets or tokens."),
                ("id", "string", "The member."),
                ("group", "string", "The group to put it in."),
            ],
            &["scope", "id", "group"],
        )),
    ]
}

/// The sections that keep groups (SPEC §host.groups), as each one registers its scope.
const GROUP_SCOPES: [&str; 6] = ["mcps", "conns", "rules", "jobs", "secrets", "tokens"];

/// A group tool names its scope from a closed list, and a group list is names.
fn grouped(mut decl: ToolDecl) -> ToolDecl {
    let props = &mut decl.schema["properties"];
    props["scope"]["enum"] = json!(GROUP_SCOPES);
    if props.get("groups").is_some() {
        props["groups"]["items"] = json!({ "type": "string" });
    }
    decl
}

/// `swiss_secret_request`. The flat property list cannot say what a `usedBy` entry holds,
/// so its item shape and `ifExists`'s words are added here: a model that only sees
/// "array" learns the shape one refusal at a time.
fn secret_request_tool() -> ToolDecl {
    let mut decl = handler_tool(
        "swiss_secret_request",
        ToolEffect::Secret,
        "Request a secret",
        "Ask the human to store a secret. The value is never an argument and never comes back.",
        &[
            ("name", "string", "The vault name."),
            ("purpose", "string", "Why it is needed, in one or two sentences."),
            ("usedBy", "array", "Where the reference will be written, at most 8."),
            ("where", "string", "An https page the human can open to create it."),
            ("format", "string", "A short hint of the shape, with no example value."),
            ("group", "string", "The vault group. Defaults to default."),
            ("ifExists", "string", "keep, or replace."),
        ],
        &["name", "purpose"],
    );
    let props = &mut decl.schema["properties"];
    props["usedBy"]["maxItems"] = json!(8);
    props["usedBy"]["items"] = json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "kind": { "type": "string", "description": "The kind of definition: mcp, job, connection (an SSH connection, tunnels.connections) or target (a remote target, remote.targets)." },
            "ref": { "type": "string", "description": "That definition's name." },
            "field": { "type": "string", "description": "The field the reference goes in, e.g. headers.Authorization." },
        },
        "required": ["kind", "ref", "field"],
    });
    props["ifExists"]["enum"] = json!(["keep", "replace"]);
    decl
}

pub fn mcp_tools() -> Vec<ToolDecl> {
    vec![
        read("mcp_list", "MCP servers", "Every MCP server and its state.", "GET", "/api/mcps", NONE, NO),
        read(
            "mcp_details",
            "MCP details",
            "One MCP server's configuration and state. GET /api/mcps/{name}/details.",
            "GET",
            "/api/mcps/{name}/details",
            &[("name", "string", "The MCP server's name.")],
            &["name"],
        ),
        // mcp_details carries no tool names; a GLM walk guessed seventeen of them through
        // mcp_call before it found the three this server offers.
        read(
            "mcp_tools",
            "MCP tools",
            "One page of a started MCP server's tools: each tool's name, description and input schema, as clients see them. disabledTools names the ones hidden from clients; nextCursor, when present, fetches the next page.",
            "GET",
            "/api/mcps/{name}/tools",
            &[
                ("name", "string", "The MCP server's name."),
                ("cursor", "string", "The nextCursor a previous page answered. Omit for the first page."),
            ],
            &["name"],
        ),
        read(
            "mcp_calls",
            "MCP calls",
            "Recent calls to one MCP server.",
            "GET",
            "/api/mcps/{name}/calls",
            &[("name", "string", "The MCP server's name.")],
            &["name"],
        ),
        read(
            "mcp_revisions",
            "MCP revisions",
            "Saved revisions of one MCP server.",
            "GET",
            "/api/mcps/{name}/revisions",
            &[("name", "string", "The MCP server's name.")],
            &["name"],
        ),
        operate(
            "mcp_start",
            "Start an MCP",
            "Start one MCP server.",
            "POST",
            "/api/mcps/{name}/start",
            &[("name", "string", "The MCP server's name.")],
            &["name"],
        ),
        operate(
            "mcp_stop",
            "Stop an MCP",
            "Stop one MCP server.",
            "POST",
            "/api/mcps/{name}/stop",
            &[("name", "string", "The MCP server's name.")],
            &["name"],
        ),
        operate(
            "mcp_restart",
            "Restart an MCP",
            "Restart one MCP server.",
            "POST",
            "/api/mcps/{name}/restart",
            &[("name", "string", "The MCP server's name.")],
            &["name"],
        ),
        exec_route(
            "mcp_call",
            "Call an MCP tool",
            "Call one tool of a started MCP server. POST /api/mcps/{name}/call. The tool's own effects are not bounded here.",
            "POST",
            "/api/mcps/{name}/call",
            &[
                ("name", "string", "The MCP server's name."),
                ("tool", "string", "The tool name on that server."),
                ("arguments", "object", "The tool's arguments. Omit for none."),
            ],
            &["name", "tool"],
        ),
        configure(
            "mcp_restore",
            "Restore an MCP revision",
            "Put one saved revision back. POST /api/mcps/{name}/revisions/{index}/restore.",
            "POST",
            "/api/mcps/{name}/revisions/{index}/restore",
            &[
                ("name", "string", "The MCP server's name."),
                ("index", "integer", "The revision index."),
            ],
            &["name", "index"],
        ),
        // The route takes the new name as `name`, so the current one rides as `from`.
        configure(
            "mcp_rename",
            "Rename an MCP",
            "Rename one MCP server. Clients reach it under the new name from then on.",
            "POST",
            "/api/mcps/{from}/rename",
            &[
                ("from", "string", "The MCP server's name now."),
                ("name", "string", "The new name."),
            ],
            &["from", "name"],
        ),
        configure(
            "mcp_tool_toggle",
            "Turn an MCP tool on or off",
            "Offer one of an MCP server's tools to clients, or hide it. mcp_tools lists them.",
            "POST",
            "/api/mcps/{name}/tools/{tool}",
            &[
                ("name", "string", "The MCP server's name."),
                ("tool", "string", "The tool's name on that server."),
                ("enabled", "boolean", "True offers it, false hides it."),
            ],
            &["name", "tool", "enabled"],
        ),
        configure(
            "mcp_resources_toggle",
            "Turn MCP resources on or off",
            "Offer an MCP server's resources to clients, or hide them all.",
            "POST",
            "/api/mcps/{name}/resources-toggle",
            &[
                ("name", "string", "The MCP server's name."),
                ("enabled", "boolean", "True offers them, false hides them."),
            ],
            &["name", "enabled"],
        ),
        operate(
            "mcp_traffic_clear",
            "Clear MCP traffic",
            "Delete the recorded MCP traffic the Traffic tab shows: every client's, or one client's.",
            "DELETE",
            "/api/traffic",
            &[("client", "string", "One client's key, as the Traffic tab filters by. Omit for all traffic.")],
            NO,
        ),
    ]
}

pub fn tunnels_tools() -> Vec<ToolDecl> {
    vec![
        read(
            "tunnels_list",
            "Tunnels",
            "SSH connections, forward rules and their state.",
            "GET",
            "/api/tunnels",
            NONE,
            NO,
        ),
        read(
            "tunnels_test",
            "Test a connection",
            "Open one saved SSH connection and report whether it answers.",
            "POST",
            "/api/tunnels/connections/{id}/test",
            &[("id", "string", "The connection id.")],
            &["id"],
        ),
        handler_tool(
            "tunnels_start",
            ToolEffect::Operate,
            "Start forwards",
            "Start one forward rule, or every rule when id is omitted.",
            &[("id", "string", "The rule id. Omit to start every rule.")],
            NO,
        ),
        handler_tool(
            "tunnels_stop",
            ToolEffect::Operate,
            "Stop forwards",
            "Stop one forward rule, or every rule when id is omitted.",
            &[("id", "string", "The rule id. Omit to stop every rule.")],
            NO,
        ),
        read(
            "tunnels_port",
            "Port holder",
            "Which process holds a local port.",
            "GET",
            "/api/tunnels/port/{port}",
            &[("port", "integer", "The local port to look up.")],
            &["port"],
        ),
        exec_route(
            "tunnels_port_free",
            "Free a port",
            "Kill the process holding a local port. POST /api/tunnels/port/{port}/free.",
            "POST",
            "/api/tunnels/port/{port}/free",
            &[("port", "integer", "The local port to free.")],
            &["port"],
        ),
        configure(
            "tunnels_trust",
            "Trust a host key",
            "Pin the host key the connection presented. POST /api/tunnels/connections/{id}/trust.",
            "POST",
            "/api/tunnels/connections/{id}/trust",
            &[("id", "string", "The connection id.")],
            &["id"],
        ),
    ]
}

/// The Data module's tools: its connections, and one question handed to a connection's db
/// agent. `data_ask` runs inside an assistant conversation, where the db agent's frames ride the
/// stream (SPEC §llm.assistant); its handler here refuses every other caller.
pub fn data_tools() -> Vec<ToolDecl> {
    let mut ask = handler_tool(
        "data_ask",
        ToolEffect::Read,
        "Ask the DB agent",
        "Hand one question about a database connection to its DB agent. It reads the data, stages any write in the connection's console for the human to run (it never runs one), and answers. Its answer and the statements it staged come back as data.",
        &[
            ("conn", "string", "The connection's name, as data_connections lists it."),
            ("question", "string", "What to find out or prepare, in the user's words."),
        ],
        &["conn", "question"],
    );
    // The db agent's answer runs to 12 000 characters, and the staged statements beside it.
    ask.answer = ToolAnswer { max_bytes: ToolAnswer::MAX_MAX_BYTES, ..ToolAnswer::default() };
    vec![
        read(
            "data_connections",
            "Connections",
            "The database connections the Data page works with: name, label, dialect and state.",
            "GET",
            "/api/db",
            NONE,
            NO,
        ),
        ask,
    ]
}

/// data_ask outside an assistant conversation: refused, since no stream carries the db agent's
/// frames to a page.
pub fn data_ask_refusal() -> ToolHandler {
    Arc::new(|_args, _caller| {
        Box::pin(async {
            Err(tool_error("refused", "data_ask runs inside a swiss-assistant conversation, which carries the DB agent's work to the Data page"))
        })
    })
}

pub fn jobs_tools() -> Vec<ToolDecl> {
    vec![
        read("jobs_list", "Jobs", "Scheduled jobs and when each last ran.", "GET", "/api/jobs", NONE, NO),
        read(
            "jobs_runs",
            "Job runs",
            "Recent runs of one job.",
            "GET",
            "/api/jobs/{name}/runs",
            &[
                ("name", "string", "The job's name."),
                ("limit", "integer", "How many runs to return."),
            ],
            &["name"],
        ),
        exec_route(
            "jobs_run",
            "Run a job",
            "Run one job now. POST /api/jobs/{name}/run. async true returns the run id without waiting.",
            "POST",
            "/api/jobs/{name}/run",
            &[
                ("name", "string", "The job's name."),
                ("async", "boolean", "True returns the run id without waiting for the job."),
            ],
            &["name"],
        ),
        // Exec, not configure: a saved job runs its command later with no one asked again.
        exec_route(
            "jobs_save",
            "Save a job",
            "Create a scheduled job, or replace the one with this name: every field you leave out takes its default, so send the whole job. A credential in command or env is a ${secret://name} reference, never a value. swiss_config_remove kind job deletes one.",
            "PUT",
            "/api/jobs/{name}",
            &[
                ("name", "string", "The job's name."),
                ("command", "string", "The shell command it runs."),
                ("everySec", "integer", "Run every this many seconds. Give this or cron, or neither for a job only run by hand."),
                ("cron", "string", "A cron expression, in place of everySec."),
                ("cwd", "string", "The working directory. Omit for the default."),
                ("env", "object", "Environment variables, name to string value."),
                ("enabled", "boolean", "False saves it switched off. Default true."),
                ("timeoutMs", "integer", "Stop a run after this many milliseconds."),
            ],
            &["name", "command"],
        ),
    ]
}

/// `verb` is `start` or `stop`. An id uses the rule route; none uses start-all or stop-all.
pub fn tunnel_switch(tools: Arc<swiss_host::services::tools::ToolRegistry>, verb: &'static str) -> ToolHandler {
    Arc::new(move |args, caller| {
        let tools = tools.clone();
        let caller = caller.clone();
        Box::pin(async move {
            let path = match args.get("id") {
                None => format!("/api/tunnels/{verb}-all"),
                Some(Value::String(id)) if !id.is_empty() => format!("/api/tunnels/rules/{{id}}/{verb}"),
                _ => return Err(tool_error("args.invalid", "/id")),
            };
            let forwarded = match args.get("id") {
                Some(Value::String(id)) if !id.is_empty() => json!({"id": id}),
                _ => json!({}),
            };
            tools.call_route("POST", &path, &forwarded, &caller).await
        })
    })
}

pub fn swiss_status_handler(host: Arc<PluginHost>, booted: Instant, port: u16) -> ToolHandler {
    Arc::new(move |_args, caller| {
        let host = host.clone();
        let caller = caller.clone();
        Box::pin(async move { Ok(status_body(&host, booted, port, &caller)) })
    })
}

fn status_body(host: &PluginHost, booted: Instant, port: u16, caller: &str) -> Value {
    let mut rows: Vec<(String, Value)> = host
        .plugins()
        .iter()
        .map(|entry| {
            let id = entry.descriptor().id.clone();
            let mut row = Map::new();
            row.insert("id".into(), json!(id));
            row.insert("state".into(), json!(entry.state().as_str()));
            if let Some(err) = entry.last_error().filter(|err| !err.is_empty()) {
                row.insert("lastError".into(), json!(err));
            }
            (id, Value::Object(row))
        })
        .collect();
    rows.sort_by(|left, right| left.0.cmp(&right.0));
    let mut off: Vec<String> = host
        .plugins()
        .iter()
        .filter(|entry| entry.state() != PluginState::Active)
        .map(|entry| entry.descriptor().id.clone())
        .collect();
    off.sort();
    let uptime_ms = u64::try_from(booted.elapsed().as_millis()).unwrap_or(u64::MAX);
    let mut body = Map::new();
    body.insert("build".into(), crate::app::build_info());
    body.insert("port".into(), json!(port));
    body.insert("uptimeMs".into(), json!(uptime_ms));
    body.insert(
        "modules".into(),
        Value::Array(rows.into_iter().map(|(_, row)| row).collect()),
    );
    // Registry facts for an assistant caller. A running assistant replaces them
    // with its frozen conversation's tool and approval facts.
    if caller.starts_with("assistant:") {
        body.insert("toolsCurrent".into(), json!(true));
        body.insert("missing".into(), json!([]));
        body.insert("off".into(), json!(off));
    }
    Value::Object(body)
}

const LOG_TAIL: usize = 200;
const LOG_WINDOW: u64 = 1024 * 1024;

pub fn swiss_logs_handler(port: u16) -> ToolHandler {
    Arc::new(move |args, _caller| {
        Box::pin(async move {
            let lines = match args.get("lines") {
                None => LOG_TAIL,
                Some(Value::Number(number)) => match number.as_u64() {
                    Some(n) if (1u64..=200).contains(&n) => usize::try_from(n).unwrap_or(LOG_TAIL),
                    _ => return Err(tool_error("args.invalid", "/lines")),
                },
                Some(_) => return Err(tool_error("args.invalid", "/lines")),
            };
            match tail_log(port, lines) {
                Ok(None) => Ok(json!({"lines": [], "absent": true})),
                Ok(Some(kept)) => Ok(json!({"lines": kept})),
                Err(_) => Err(tool_error("failed", "the gateway log could not be read")),
            }
        })
    })
}

/// The last `lines` of `gateway-<port>.log`. `None` means the file is not there
/// (a foreground serve that has not redirected its streams). The path stays out
/// of the answer.
fn tail_log(port: u16, lines: usize) -> std::io::Result<Option<Vec<String>>> {
    let path = crate::pidfile::log_file_path(port);
    let file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err),
    };
    let len = file.metadata()?.len();
    tail_lines(file, len, lines).map(Some)
}

fn tail_lines(mut file: impl Read + Seek, len: u64, lines: usize) -> std::io::Result<Vec<String>> {
    let start = len.saturating_sub(LOG_WINDOW);
    file.seek(SeekFrom::Start(start))?;
    let mut bytes = Vec::new();
    file.take(LOG_WINDOW).read_to_end(&mut bytes)?;
    let skip = if start > 0 { bytes.iter().position(|byte| *byte == b'\n').map_or(0, |cut| cut + 1) } else { 0 };
    let text = String::from_utf8_lossy(&bytes[skip..]);
    let kept: Vec<String> = text.lines().rev().take(lines).map(str::to_string).collect();
    Ok(kept.into_iter().rev().collect())
}

/// Every read and operate declaration in this build, with the module that owns it.
pub fn every_module() -> Vec<(&'static str, Vec<ToolDecl>)> {
    vec![
        ("swiss", swiss_tools()),
        ("mcp", mcp_tools()),
        ("tunnels", tunnels_tools()),
        ("jobs", jobs_tools()),
        ("data", data_tools()),
        ("process", swiss_plugins::assistant_tools::process_tools()),
        ("lane", swiss_plugins::assistant_tools::lane_tools()),
        ("progress", swiss_plugins::assistant_tools::progress_tools()),
        ("terminal", swiss_plugins::assistant_tools::terminal_tools()),
        ("llm", swiss_plugins::assistant_tools::llm_tools()),
        ("remote", swiss_plugins::assistant_tools::remote_tools()),
        ("memory", swiss_plugins::assistant_tools::memory_tools()),
    ]
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use serde_json::json;

    use super::{every_module, swiss_status_handler, swiss_tools, tunnel_switch, tunnels_tools};

    #[test]
    fn log_tail_starts_after_a_partial_utf8_line() {
        let mut bytes = "首行\n最后一行\n".as_bytes().to_vec();
        bytes.resize(super::LOG_WINDOW as usize + 1, b'x');
        let len = bytes.len() as u64;
        let lines = super::tail_lines(std::io::Cursor::new(bytes), len, 2).expect("read the tail");
        assert_eq!(lines[0], "最后一行");
        assert!(lines[1].starts_with('x'));
    }

    fn names() -> Vec<String> {
        let mut names = Vec::new();
        for (module, decls) in every_module() {
            for decl in decls {
                assert!(
                    decl.name.starts_with(&format!("{module}_")),
                    "{} is outside {module}",
                    decl.name
                );
                names.push(decl.name);
            }
        }
        names.sort();
        names
    }

    fn locale_names(text: &str) -> Vec<String> {
        let mut names = Vec::new();
        let mut rest = text;
        let needle = "\"assistant.tool.";
        while let Some(at) = rest.find(needle) {
            let after = &rest[at + 1..];
            let end = after.find('"').expect("a closed key");
            let key = &after[..end];
            names.push(key.trim_start_matches("assistant.tool.").to_string());
            rest = &after[end + 1..];
        }
        names.sort();
        names
    }

    #[test]
    fn the_exec_and_configure_tools_bind_the_routes_they_name() {
        use swiss_host::host::{ToolBinding, ToolEffect};
        let found = |name: &str| {
            every_module()
                .into_iter()
                .flat_map(|(_, decls)| decls)
                .find(|decl| decl.name == name)
                .unwrap_or_else(|| panic!("{name} is declared"))
        };
        let route = |decl: &swiss_host::host::ToolDecl, effect: ToolEffect, method: &str, path: &str| {
            assert_eq!(decl.effect, effect, "{}", decl.name);
            match &decl.binding {
                ToolBinding::Route { method: got_method, path: got_path } => {
                    assert_eq!((got_method.as_str(), got_path.as_str()), (method, path), "{}", decl.name);
                }
                other => panic!("{} binds {other:?}, not a route", decl.name),
            }
        };
        route(&found("mcp_call"), ToolEffect::Exec, "POST", "/api/mcps/{name}/call");
        route(&found("mcp_restore"), ToolEffect::Configure, "POST", "/api/mcps/{name}/revisions/{index}/restore");
        route(&found("jobs_run"), ToolEffect::Exec, "POST", "/api/jobs/{name}/run");
        route(&found("tunnels_port_free"), ToolEffect::Exec, "POST", "/api/tunnels/port/{port}/free");
        route(&found("tunnels_trust"), ToolEffect::Configure, "POST", "/api/tunnels/connections/{id}/trust");
        route(&found("swiss_skill_install"), ToolEffect::Configure, "POST", "/api/skills/install");
        route(&found("swiss_port_set"), ToolEffect::Configure, "POST", "/api/gateway/port");
        route(&found("swiss_secret_delete"), ToolEffect::Configure, "DELETE", "/api/secrets/{name}");
        route(&found("swiss_skills_refresh"), ToolEffect::Configure, "POST", "/api/skills/refresh");
        route(&found("swiss_autostart_set"), ToolEffect::Configure, "PUT", "/api/autostart");
        route(&found("swiss_path_set"), ToolEffect::Configure, "PUT", "/api/user-path");
        route(&found("swiss_groups_set"), ToolEffect::Configure, "PUT", "/api/groups/{scope}");
        route(&found("swiss_group_rename"), ToolEffect::Configure, "POST", "/api/groups/{scope}/rename");
        route(&found("swiss_group_move"), ToolEffect::Configure, "PUT", "/api/groups/{scope}/members/{id}");
        route(&found("mcp_tools"), ToolEffect::Read, "GET", "/api/mcps/{name}/tools");
        route(&found("mcp_rename"), ToolEffect::Configure, "POST", "/api/mcps/{from}/rename");
        route(&found("mcp_tool_toggle"), ToolEffect::Configure, "POST", "/api/mcps/{name}/tools/{tool}");
        route(&found("mcp_resources_toggle"), ToolEffect::Configure, "POST", "/api/mcps/{name}/resources-toggle");
        route(&found("mcp_traffic_clear"), ToolEffect::Operate, "DELETE", "/api/traffic");
        route(&found("jobs_save"), ToolEffect::Exec, "PUT", "/api/jobs/{name}");
        for (name, action) in [
            ("remote_exec", "remote.exec"),
            ("remote_write", "remote.write"),
            ("remote_sync", "remote.sync"),
            ("remote_pull", "remote.pull"),
        ] {
            let decl = found(name);
            assert_eq!(decl.effect, ToolEffect::Exec, "{name}");
            assert!(
                matches!(&decl.binding, ToolBinding::Run { action: got } if got == action),
                "{name} binds {:?}",
                decl.binding
            );
        }
    }

    #[test]
    fn every_tool_has_a_label_in_both_locales() {
        let mut names = names();
        assert_eq!(names.len(), 77, "{names:?}");
        // The window's page tools are the runtime's own, labelled beside the modules' tools.
        names.extend(swiss_plugins::llm_assistant::page::NAMES.iter().map(|name| name.to_string()));
        names.sort();
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let en = std::fs::read_to_string(
            root.join("crates/swiss-panel/panel/src/locales/en/assistant.ts"),
        )
        .expect("the English labels");
        let zh = std::fs::read_to_string(
            root.join("crates/swiss-panel/panel/src/locales/zh/assistant.ts"),
        )
        .expect("the Chinese labels");
        assert_eq!(locale_names(&en), names, "en");
        assert_eq!(locale_names(&zh), names, "zh");
    }

    #[test]
    fn the_catalog_registers() {
        let actions = Arc::new(swiss_host::services::action::ActionRegistry::new());
        let bus = swiss_bus::Bus::new(Arc::new(String::new));
        let runs = swiss_host::services::runs::RunCoordinator::new(actions, bus);
        let tools = swiss_host::services::tools::ToolRegistry::new(runs);
        for (module, decls) in every_module() {
            tools.register_module(module, &decls).unwrap_or_else(|err| {
                panic!("{module} did not register: {err}");
            });
        }
        assert_eq!(tools.list().len(), 77);
    }

    #[tokio::test]
    async fn the_secret_request_declares_what_a_used_by_entry_holds() {
        // A bare "array" left a live GLM run guessing the entry's shape over five refusals.
        let swiss = swiss_tools();
        let decl = swiss.iter().find(|decl| decl.name == "swiss_secret_request").expect("declared");
        let used_by = &decl.schema["properties"]["usedBy"];
        assert_eq!(used_by["items"]["required"], json!(["kind", "ref", "field"]), "{used_by}");
        assert_eq!(used_by["items"]["additionalProperties"], json!(false), "{used_by}");
        assert_eq!(decl.schema["properties"]["ifExists"]["enum"], json!(["keep", "replace"]));

        let actions = Arc::new(swiss_host::services::action::ActionRegistry::new());
        let bus = swiss_bus::Bus::new(Arc::new(String::new));
        let runs = swiss_host::services::runs::RunCoordinator::new(actions, bus);
        let tools = swiss_host::services::tools::ToolRegistry::new(runs);
        tools.set_serving(Arc::new(|_| true));
        tools.register_module("swiss", &swiss).expect("swiss");
        let seen: swiss_host::services::tools::ToolHandler =
            Arc::new(|args, _caller| Box::pin(async move { Ok(json!({ "seen": args })) }));
        tools.set_handler("swiss", "swiss_secret_request", seen).expect("handler");
        let place = json!({ "kind": "mcp", "ref": "github", "field": "headers.Authorization" });
        let asked = json!({ "name": "github-token", "purpose": "the GitHub MCP", "usedBy": [place] });
        let ok = tools.call("swiss_secret_request", &asked, "api", None).await;
        assert_eq!(ok["result"]["seen"]["usedBy"][0]["ref"], json!("github"), "{ok}");
        let short = json!({ "name": "github-token", "purpose": "the GitHub MCP", "usedBy": [{ "kind": "mcp", "ref": "github" }] });
        let refused = tools.call("swiss_secret_request", &short, "api", None).await;
        assert_eq!(refused["code"], json!("args.invalid"), "{refused}");
        let odd = json!({ "name": "github-token", "purpose": "the GitHub MCP", "ifExists": "overwrite" });
        let refused = tools.call("swiss_secret_request", &odd, "api", None).await;
        assert_eq!(refused["error"], json!("/ifExists"), "{refused}");
    }

    #[tokio::test]
    async fn swiss_status_names_modules_and_leaves_approval_to_the_runtime() {
        let host = Arc::new(swiss_host::host::PluginHost::new(
            swiss_host::config_store::ConfigStore::memory(json!({"revision": 1, "plugins": {}})),
        ));
        let handler = swiss_status_handler(host, std::time::Instant::now(), 19998);
        let api = handler(json!({}), "api".to_string()).await.expect("status");
        assert!(api.get("toolsCurrent").is_none(), "{api}");
        assert!(api.get("approval").is_none(), "{api}");
        assert!(api["build"]["version"].is_string(), "{api}");
        assert_eq!(api["modules"], json!([]), "{api}");
        let assistant = handler(json!({}), "assistant:3".to_string()).await.expect("status");
        assert_eq!(assistant["toolsCurrent"], json!(true), "{assistant}");
        assert_eq!(assistant["missing"], json!([]), "{assistant}");
        assert_eq!(assistant["off"], json!([]), "{assistant}");
        assert!(assistant.get("approval").is_none(), "{assistant}");
    }

    #[tokio::test]
    async fn tunnels_start_uses_start_all_without_an_id_and_the_rule_with_one() {
        let actions = Arc::new(swiss_host::services::action::ActionRegistry::new());
        let bus = swiss_bus::Bus::new(Arc::new(String::new));
        let runs = swiss_host::services::runs::RunCoordinator::new(actions, bus);
        let tools = swiss_host::services::tools::ToolRegistry::new(runs);
        tools.set_serving(Arc::new(|_| true));
        tools.register_module("tunnels", &tunnels_tools()).expect("tunnels");
        tools
            .set_handler("tunnels", "tunnels_start", tunnel_switch(tools.clone(), "start"))
            .expect("start");
        tools
            .set_handler("tunnels", "tunnels_stop", tunnel_switch(tools.clone(), "stop"))
            .expect("stop");
        let app = axum::Router::new()
            .route(
                "/api/tunnels/start-all",
                axum::routing::post(|| async { axum::Json(json!({"which": "all"})) }),
            )
            .route(
                "/api/tunnels/stop-all",
                axum::routing::post(|| async { axum::Json(json!({"which": "none"})) }),
            )
            .route(
                "/api/tunnels/rules/{id}/start",
                axum::routing::post(|axum::extract::Path(id): axum::extract::Path<String>| async move {
                    axum::Json(json!({"which": id}))
                }),
            )
            .route(
                "/api/tunnels/rules/{id}/stop",
                axum::routing::post(|axum::extract::Path(id): axum::extract::Path<String>| async move {
                    axum::Json(json!({"which": id}))
                }),
            );
        tools.bind(app);
        let all = tools.call("tunnels_start", &json!({}), "api", None).await;
        assert_eq!(all["result"]["which"], json!("all"), "{all}");
        let one = tools.call("tunnels_start", &json!({"id": "rule 1"}), "api", None).await;
        assert_eq!(one["result"]["which"], json!("rule 1"), "{one}");
        let stopped = tools.call("tunnels_stop", &json!({}), "api", None).await;
        assert_eq!(stopped["result"]["which"], json!("none"), "{stopped}");
        let empty = tools.call("tunnels_start", &json!({"id": ""}), "api", None).await;
        assert_eq!(empty["code"], json!("args.invalid"), "{empty}");
        assert_eq!(empty["error"], json!("/id"), "{empty}");
        tools.unbind();
    }
}
