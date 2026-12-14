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

//! Tools for the plugins that live in this crate (SPEC §host.tools). Each declaration
//! binds a route or a run the plugin already serves.

use swiss_host::host::{ToolDecl, ToolEffect};
use swiss_host::services::tools::{route_tool, run_tool};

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

pub fn process_tools() -> Vec<ToolDecl> {
    let name = ("name", "string", "The app's name.");
    vec![
        read("process_list", "Apps", "Managed apps and whether each is running.", "GET", "/api/process", NONE, NO),
        read(
            "process_children",
            "Gateway children",
            "Processes this gateway spawned.",
            "GET",
            "/api/process/children",
            NONE,
            NO,
        ),
        read(
            "process_log",
            "App log",
            "One app's log. Pass tail to keep that many lines; the route's default applies when it is omitted.",
            "GET",
            "/api/process/apps/{name}/log",
            &[
                name,
                ("tail", "integer", "How many lines to keep. Omit for the route's default."),
                ("source", "string", "capture or app. Omit for the captured log."),
                ("after", "integer", "Return lines after this cursor."),
            ],
            &["name"],
        ),
        operate(
            "process_start",
            "Start an app",
            "Start one managed app.",
            "POST",
            "/api/process/apps/{name}/start",
            &[name],
            &["name"],
        ),
        operate(
            "process_stop",
            "Stop an app",
            "Stop one managed app.",
            "POST",
            "/api/process/apps/{name}/stop",
            &[name],
            &["name"],
        ),
        operate(
            "process_restart",
            "Restart an app",
            "Restart one managed app.",
            "POST",
            "/api/process/apps/{name}/restart",
            &[name],
            &["name"],
        ),
        operate(
            "process_child_stop",
            "Stop a child",
            "Stop one process this gateway spawned.",
            "POST",
            "/api/process/children/{pid}/stop",
            &[("pid", "integer", "The child's process id.")],
            &["pid"],
        ),
    ]
}

pub fn lane_tools() -> Vec<ToolDecl> {
    vec![
        read("lane_list", "Lane", "What the lane is running, what is waiting and what finished.", "GET", "/api/lane", NONE, NO),
        operate(
            "lane_release",
            "Release a lane hold",
            "Release one lane hold so the next waiter can run.",
            "POST",
            "/api/lane/{id}/release",
            &[("id", "string", "The hold id.")],
            &["id"],
        ),
    ]
}

pub fn progress_tools() -> Vec<ToolDecl> {
    vec![
        read(
            "progress_list",
            "Progress",
            "Every agent task under way, paused or finished: its steps done out of all, the step it is on, what holds it up, and when it last reported.",
            "GET",
            "/api/progress",
            NONE,
            NO,
        ),
        read(
            "progress_task",
            "Progress task",
            "One task: its goal, every step with its result or blocker, the documents it keeps, and its newest reports.",
            "GET",
            "/api/progress/{id}",
            &[("id", "string", "The task id, like t-12.")],
            &["id"],
        ),
    ]
}

pub fn terminal_tools() -> Vec<ToolDecl> {
    vec![read(
        "terminal_sessions",
        "Terminal sessions",
        "Open terminal sessions. Opening one is a page action, and keystrokes are never a tool.",
        "GET",
        "/api/terminal/sessions",
        NONE,
        NO,
    )]
}

pub fn llm_tools() -> Vec<ToolDecl> {
    vec![
        read(
            "llm_status",
            "Model status",
            "Providers, the embedding tier and whether a model is configured. The answer is masked.",
            "GET",
            "/api/llm/status",
            NONE,
            NO,
        ),
        read(
            "llm_runs",
            "Agent runs",
            "Agent runs recorded in history.",
            "GET",
            "/api/llm/history/runs",
            NONE,
            NO,
        ),
    ]
}

pub fn remote_tools() -> Vec<ToolDecl> {
    vec![
        read(
            "remote_targets",
            "Remote targets",
            "Remote targets and whether each endpoint answers.",
            "GET",
            "/api/remote/endpoints",
            NONE,
            NO,
        ),
        read("remote_runs", "Remote runs", "Remote runs recorded on this gateway.", "GET", "/api/remote/runs", NONE, NO),
        read(
            "remote_run_output",
            "Remote run output",
            "One remote run's recorded output. GET /api/remote/runs/{id}/output; the record itself is GET /api/remote/runs/{id}.",
            "GET",
            "/api/remote/runs/{id}/output",
            &[
                ("id", "string", "The remote run id."),
                ("after", "string", "Return output after this byte cursor."),
                ("max", "string", "The most bytes to return."),
            ],
            &["id"],
        ),
        run_tool(
            "remote_cat",
            ToolEffect::Read,
            "Read a remote file",
            "Print one file on a remote target. The path is workspace-relative unless it is absolute.",
            "remote.cat",
            &[
                ("target", "string", "The remote target's name."),
                ("remote", "string", "The file path on that target."),
            ],
            &["target", "remote"],
        ),
        run_tool(
            "remote_exec",
            ToolEffect::Exec,
            "Run a remote command",
            "Run one command on a remote target. argv is an array, never a shell string. why is one sentence saying which request this serves.",
            "remote.exec",
            &[
                ("target", "string", "The remote target's name."),
                ("argv", "array", "The command and its arguments, one string each."),
                ("env", "object", "Extra environment variables, NAME to value."),
                ("cwd", "string", "The working directory. A relative one is under the target's workspace."),
                ("stdin", "string", "Bytes for the command's stdin, at most 1 MiB."),
                ("timeoutMs", "integer", "How long the command may run, in milliseconds."),
                ("why", "string", "One sentence: which request this run serves."),
            ],
            &["target", "argv", "why"],
        ),
        run_tool(
            "remote_write",
            ToolEffect::Exec,
            "Write a remote file",
            "Create or overwrite one file on a remote target with the whole content. why is one sentence saying which request this serves.",
            "remote.write",
            &[
                ("target", "string", "The remote target's name."),
                ("remote", "string", "The file path on that target."),
                ("content", "string", "The file's whole content."),
                ("why", "string", "One sentence: which request this run serves."),
            ],
            &["target", "remote", "content", "why"],
        ),
        run_tool(
            "remote_sync",
            ToolEffect::Exec,
            "Upload to a remote",
            "Upload a local tree, or one file when to names it remotely.",
            "remote.sync",
            &[
                ("target", "string", "The remote target's name."),
                ("source", "string", "The local file or directory to upload."),
                ("exclude", "array", "Patterns to leave out."),
                ("verbose", "boolean", "True reports each path."),
                ("to", "string", "The remote path when source is one file."),
                ("delta", "boolean", "False sends the whole tree instead of a delta."),
                ("base", "string", "The previous tree a delta is against."),
                ("why", "string", "One sentence: which request this run serves."),
            ],
            &["target", "source"],
        ),
        run_tool(
            "remote_pull",
            ToolEffect::Exec,
            "Download from a remote",
            "Download one file or a directory tree from a remote target.",
            "remote.pull",
            &[
                ("target", "string", "The remote target's name."),
                ("remote", "string", "The file or directory on that target."),
                ("to", "string", "The local path to write. Omit for the default."),
                ("verbose", "boolean", "True reports each path."),
                ("why", "string", "One sentence: which request this run serves."),
            ],
            &["target", "remote"],
        ),
    ]
}

pub fn memory_tools() -> Vec<ToolDecl> {
    vec![
        read(
            "memory_search",
            "Search memory",
            "Search one project's memory. GET /api/knowledge/search.",
            "GET",
            "/api/knowledge/search",
            &[
                ("project", "string", "The project id. Omit when the route can infer it."),
                ("q", "string", "The search text."),
                ("kind", "string", "Comma-separated record kinds."),
                ("history", "boolean", "Include history when true."),
                ("limit", "integer", "How many hits to return."),
                ("domain", "string", "Limit the search to one domain."),
                ("semantic", "string", "on or off. off is words only."),
            ],
            NO,
        ),
        read(
            "memory_ask",
            "Ask memory",
            "Ask one project's memory in words. This spends a model.",
            "POST",
            "/api/knowledge/ask",
            &[
                ("question", "string", "The question."),
                ("project", "string", "The project id. Pass this or cwd, not both."),
                ("cwd", "string", "A directory the project is bound to. Pass this or project, not both."),
                ("scope", "string", "project or global, with cwd."),
                ("agent", "string", "The agent name, when the caller has one."),
                ("worktree", "string", "The worktree, when the caller has one."),
            ],
            &["question"],
        ),
        read(
            "memory_sync_status",
            "Memory sync status",
            "Whether a memory sync is running and what the last one did.",
            "GET",
            "/api/knowledge/sync",
            NONE,
            NO,
        ),
    ]
}
