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

//! `swiss progress` (SPEC §progress.cli): an agent's long task, reported as it goes.
//!
//! `start --plan PLAN.md` turns the plan the agent already wrote into a task; `step` and
//! `report` say what moved; `resume` hands the task to the agent running it now, here, and
//! prints what it needs to pick the work up; `export` writes that handoff to a file. Every
//! command talks to the gateway (the record lives in `~/.swiss/progress/progress.db`, which
//! only the gateway opens), and every refusal says what to do instead.
//!
//! Who is reporting comes from the calling agent (the same detection `swiss lane` uses) unless
//! `--agent` names it; where comes from the git checkout this runs in.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{json, Value};

use swiss_plugins::progress::plan;
use swiss_plugins::progress::store::{bare_title, is_status_mark, NewStep};

use crate::daemon::{resolve_port, with_cli_key};

const EXIT_USAGE: i32 = 2;
const EXIT_REFUSED: i32 = 1;
/// One request's documents stay under this, well inside the gateway's 2 MiB body limit.
const DOCS_PER_REQUEST: usize = 1024 * 1024;

fn usage() -> String {
    [
        "usage:",
        "  swiss progress [ls] [--all] [--json]",
        "      tasks under way, held up, quiet and finished (--all adds archived ones)",
        "  swiss progress start --plan FILE [--title T] [--goal G] [--doc PATH[:ROLE]]...",
        "  swiss progress start --title T --step S [--step S]... [--goal G] [--doc PATH[:ROLE]]...",
        "      start a task and print its id (t-12). A plan's steps are the items under its",
        "      Steps (or Plan, Tasks, 步骤) heading, else its checkboxes, else its first numbered",
        "      list; an indented item is a sub-step. The plan file is kept as the complete plan document",
        "  swiss progress show <task> [--json]",
        "  swiss progress step <task> <step> <todo|active|done|blocked|skipped>",
        "      [--result R] [--why WHY] [--now N] [--note N] [--commit REV]... [--rev N]",
        "      one step moved; blocked needs --why",
        "  swiss progress report <task> [--now N] [--next N] [--caution C] [--blocked WHY]",
        "      [--eta E] [--plan FILE] [--add TITLE]... [--add-under STEP TITLE]... [--doc PATH[:ROLE]]...",
        "      what is under way, what comes next, what holds the work up",
        "  swiss progress image <task> <step> FILE [--caption C] [--move]",
        "      keep a screenshot of a key step: Swiss copies the PNG, JPEG, GIF or WebP file (8 MiB",
        "      at most) to ~/.swiss/progress/<project>/<task>/images/ and shows it under the step.",
        "      --move removes your original after verifying the copy. Files already in Progress stay.",
        "  swiss progress image ls <task> [--step S] [--json]",
        "      the kept screenshots, each with the name image rm takes",
        "  swiss progress image rm <task> <name>...",
        "      remove screenshots by name (see image ls); the record says so. To replace a capture,",
        "      remove the old one and add the new one",
        "  swiss progress resume <task>     take the task over here: prints the handoff and",
        "      records who took it and where",
        "  swiss progress export <task> [--out FILE]   the handoff as Markdown",
        "  swiss progress state <task> <active|paused|done|archived>",
        "  swiss progress delete <task>",
        "",
        "  Every command takes --agent NAME (default: the calling agent). Start, step, report",
        "  and resume take --event ID (retry the identical command with that id). ROLE is plan, design, reference,",
        "  constraint or page. A page document is the agent-authored body shown directly in the task.",
        "  Use .html/.htm for a page with its own HTML, CSS and scripts; other page files render as Markdown.",
    ]
    .join("\n")
}

// ---- arguments ----------------------------------------------------------------------------------

#[derive(Debug, Default, PartialEq)]
struct Args {
    pos: Vec<String>,
    /// Flags with a value, in order; a repeatable flag appears once per use.
    flags: Vec<(String, String)>,
    /// `--add-under STEP TITLE`.
    add_under: Vec<(String, String)>,
    json: bool,
    all: bool,
    /// `--move`: the image command deletes the agent's file once the copy is kept.
    moved: bool,
}

const VALUE_FLAGS: [&str; 21] = [
    "plan", "title", "goal", "doc", "step", "result", "why", "now", "note", "commit", "rev", "next",
    "caution", "blocked", "eta", "add", "out", "agent", "event", "project", "caption",
];

impl Args {
    fn get(&self, name: &str) -> Option<&str> {
        self.flags.iter().rev().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }

    fn all_of(&self, name: &str) -> Vec<&str> {
        self.flags.iter().filter(|(k, _)| k == name).map(|(_, v)| v.as_str()).collect()
    }

    /// Refuse a flag this command does not read, naming it.
    fn only(&self, cmd: &str, allowed: &[&str]) -> Result<(), String> {
        for (k, _) in &self.flags {
            let event = k == "event" && matches!(cmd, "start" | "step" | "report" | "resume");
            if !allowed.contains(&k.as_str()) && k != "agent" && !event {
                return Err(format!("{cmd} takes no --{k}"));
            }
        }
        if !self.add_under.is_empty() && !allowed.contains(&"add-under") {
            return Err(format!("{cmd} takes no --add-under"));
        }
        if self.all && !allowed.contains(&"all") {
            return Err(format!("{cmd} takes no --all"));
        }
        if self.json && !allowed.contains(&"json") {
            return Err(format!("{cmd} takes no --json"));
        }
        if self.moved && !allowed.contains(&"move") {
            return Err(format!("{cmd} takes no --move"));
        }
        Ok(())
    }
}

fn parse_args(argv: &[String]) -> Result<Args, String> {
    let mut out = Args::default();
    let mut i = 0;
    while i < argv.len() {
        let arg = &argv[i];
        if arg == "--" {
            out.pos.extend(argv[i + 1..].iter().cloned());
            break;
        }
        let Some(flag) = arg.strip_prefix("--") else {
            out.pos.push(arg.clone());
            i += 1;
            continue;
        };
        let (name, inline) = match flag.split_once('=') {
            Some((n, v)) => (n, Some(v.to_string())),
            None => (flag, None),
        };
        match name {
            "json" => out.json = true,
            "all" => out.all = true,
            "move" => out.moved = true,
            "add-under" => {
                let step = argv.get(i + 1).cloned().ok_or("--add-under needs a step and a title")?;
                let title = argv.get(i + 2).cloned().ok_or("--add-under needs a step and a title")?;
                out.add_under.push((step, title));
                i += 2;
            }
            n if VALUE_FLAGS.contains(&n) => {
                let value = match inline {
                    Some(v) => v,
                    None => {
                        i += 1;
                        argv.get(i).cloned().ok_or_else(|| format!("--{n} needs a value"))?
                    }
                };
                out.flags.push((n.to_string(), value));
            }
            other => return Err(format!("unknown flag --{other}")),
        }
        i += 1;
    }
    Ok(out)
}

pub async fn main(argv: Vec<String>) -> i32 {
    let (cmd, rest) = match argv.first().map(String::as_str) {
        None => ("ls", &argv[..]),
        Some("help" | "-h" | "--help") => {
            println!("{}", usage());
            return 0;
        }
        Some(first) if first.starts_with("--") => ("ls", &argv[..]),
        Some(first) => (first, &argv[1..]),
    };
    let args = match parse_args(rest) {
        Ok(a) => a,
        Err(err) => return usage_error(&err),
    };
    let out = match cmd {
        "ls" | "list" => ls(&args).await,
        "start" => start(&args).await,
        "show" => show(&args).await,
        "step" => step(&args).await,
        "report" => report(&args).await,
        "image" => image(&args).await,
        "resume" => resume(&args).await,
        "export" => export(&args).await,
        "state" => state(&args).await,
        "delete" => delete(&args).await,
        other => return usage_error(&format!("unknown progress command: {other}")),
    };
    match out {
        Ok(()) => 0,
        Err(Failure::Usage(m)) => usage_error(&m),
        Err(Failure::Refused(m)) => {
            eprintln!("progress: {m}");
            EXIT_REFUSED
        }
    }
}

fn usage_error(err: &str) -> i32 {
    eprintln!("{}", usage());
    eprintln!("{err}");
    EXIT_USAGE
}

enum Failure {
    Usage(String),
    Refused(String),
}

impl From<String> for Failure {
    fn from(m: String) -> Self {
        Failure::Refused(m)
    }
}

fn usage_of(m: impl Into<String>) -> Failure {
    Failure::Usage(m.into())
}

// ---- the gateway --------------------------------------------------------------------------------

fn base() -> String {
    format!("http://127.0.0.1:{}", resolve_port())
}

/// The task a route names: `/api/progress/t-3/report` → `t-3`. A 409 body carries the step and
/// its rev but not the task, so the hint takes the task from the path that was refused.
fn task_in(path: &str) -> Option<&str> {
    path.strip_prefix("/api/progress/")?.split(['/', '?']).next().filter(|t| !t.is_empty())
}

fn refusal(status: u16, path: &str, body: &Value) -> String {
    let said = body["error"].as_str().unwrap_or("no reason given");
    match (status, body["code"].as_str()) {
        (503, _) => "the progress plugin is off: turn it on on the Plugins page".into(),
        (404, Some("progress.unknown")) => said.into(),
        (404, _) => "this gateway has no progress (an older build): update swiss".into(),
        (409, _) => format!("{said} (swiss progress show {})", task_in(path).unwrap_or("<task>")),
        (400, _) => said.into(),
        _ => format!("the gateway answered {status}: {said}"),
    }
}

async fn call(method: reqwest::Method, path: &str, body: Option<&Value>) -> Result<Value, String> {
    let client = crate::daemon::loopback_client();
    let mut req = with_cli_key(client.request(method, format!("{}{path}", base()))).timeout(Duration::from_secs(20));
    if let Some(body) = body {
        req = req.json(body);
    }
    let res = req.send().await.map_err(|_| format!("cannot reach the gateway on port {} (swiss start)", resolve_port()))?;
    let status = res.status();
    let text = res.text().await.unwrap_or_default();
    if status.is_success() {
        return Ok(serde_json::from_str(&text).unwrap_or(Value::String(text)));
    }
    Err(refusal(status.as_u16(), path, &serde_json::from_str(&text).unwrap_or(Value::Null)))
}

/// POST a file's bytes as the request body; the answer is read like [call]'s.
async fn send_bytes(path: &str, bytes: Vec<u8>, mime: &str) -> Result<Value, String> {
    let client = crate::daemon::loopback_client();
    let req = with_cli_key(client.post(format!("{}{path}", base())))
        .timeout(Duration::from_secs(60))
        .header(reqwest::header::CONTENT_TYPE, mime)
        .body(bytes);
    let res = req.send().await.map_err(|_| format!("cannot reach the gateway on port {} (swiss start)", resolve_port()))?;
    let status = res.status();
    let text = res.text().await.unwrap_or_default();
    if status.is_success() {
        return Ok(serde_json::from_str(&text).unwrap_or(Value::String(text)));
    }
    let body: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    // An older gateway answers the unknown route with its plain 404 (no progress code).
    if status.as_u16() == 404 && body["code"].is_null() {
        return Err("this gateway keeps no screenshots (an older build): update swiss".into());
    }
    if status.as_u16() == 413 {
        return Err("the gateway refused the file as too large for a screenshot".into());
    }
    Err(refusal(status.as_u16(), path, &body))
}

/// A query value as a URL carries it: every byte but the unreserved ones percent-encoded.
fn query_value(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

async fn get_text(path: &str) -> Result<String, String> {
    match call(reqwest::Method::GET, path, None).await? {
        Value::String(text) => Ok(text),
        other => Ok(other.to_string()),
    }
}

fn print_json(v: &Value) {
    println!("{}", serde_json::to_string_pretty(v).unwrap_or_else(|_| v.to_string()));
}

/// `t-12`, `12` or `#12` to the route's id.
fn task_arg(args: &Args, cmd: &str) -> Result<String, Failure> {
    task_at(args, 0, cmd)
}

/// The task id at positional `index`, for commands whose first word is a subcommand.
fn task_at(args: &Args, index: usize, cmd: &str) -> Result<String, Failure> {
    let raw = args.pos.get(index).ok_or_else(|| usage_of(format!("{cmd} needs a task id like t-12")))?;
    parse_task(raw)
}

fn parse_task(raw: &str) -> Result<String, Failure> {
    let digits = raw.trim().trim_start_matches('#');
    let digits = digits.strip_prefix("t-").unwrap_or(digits);
    if digits.is_empty() || !digits.chars().all(|c| c.is_ascii_digit()) {
        return Err(usage_of(format!("{raw} is not a task id: they read like t-12")));
    }
    Ok(format!("t-{digits}"))
}

// ---- who and where ------------------------------------------------------------------------------

struct Caller {
    agent: String,
    session: String,
}

fn caller(args: &Args) -> Caller {
    let origin = crate::remote_cli::origin::detect();
    let agent = args
        .get("agent")
        .map(str::to_string)
        .or_else(|| origin.as_ref().map(|o| o.agent.clone()))
        .unwrap_or_else(|| "cli".into());
    let session = origin.and_then(|o| o.session).unwrap_or_default();
    Caller { agent, session }
}

fn event_id(args: &Args) -> String {
    args.get("event").map(str::to_string).unwrap_or_else(|| format!("cli-{}", swiss_core::util::random_hex(12)))
}

fn git(dir: &Path, words: &[&str]) -> Option<String> {
    let out = std::process::Command::new("git").args(words).current_dir(dir).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!text.is_empty()).then_some(text)
}

struct Place {
    /// The checkout's top directory (or this directory outside git).
    checkout: PathBuf,
    branch: String,
    /// The main checkout's directory name: a worktree belongs to the project it was made from.
    project_dir: String,
}

fn place_here() -> Place {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let checkout = git(&cwd, &["rev-parse", "--show-toplevel"]).map(PathBuf::from).unwrap_or_else(|| cwd.clone());
    let branch = git(&cwd, &["rev-parse", "--abbrev-ref", "HEAD"]).filter(|b| b != "HEAD").unwrap_or_default();
    let common = git(&cwd, &["rev-parse", "--path-format=absolute", "--git-common-dir"]).map(PathBuf::from);
    let main = common.as_deref().and_then(Path::parent).map(Path::to_path_buf).unwrap_or_else(|| checkout.clone());
    let project_dir = main.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "project".into());
    Place { checkout, branch, project_dir }
}

/// The memory project this directory belongs to, as `swiss brief` finds it; else the main
/// checkout's directory name.
async fn project_here(place: &Place, named: Option<&str>) -> Value {
    if let Some(name) = named {
        return json!({ "name": name });
    }
    use swiss_memory::service::{MemoryService, Target};
    let path = MemoryService::default_path();
    if path.exists() {
        let service = MemoryService::at(&path);
        let target = Target::dir(place.checkout.display().to_string());
        let found = tokio::time::timeout(Duration::from_secs(3), service.resolve(&target)).await;
        service.close().await;
        if let Ok(Ok(Some(project))) = found {
            return json!({ "id": project.id, "name": project.name });
        }
    }
    json!({ "name": place.project_dir })
}

// ---- documents ----------------------------------------------------------------------------------

/// `PATH[:ROLE]`: the file read here, its path kept relative to the checkout when inside it.
fn read_doc(spec: &str, checkout: &Path, default_role: &str) -> Result<Value, String> {
    let (path, role) = match spec.rsplit_once(':') {
        // A drive letter (C:\x) is not a role.
        Some((p, r)) if ["plan", "design", "reference", "constraint", "page"].contains(&r) => (p, r),
        _ => (spec, default_role),
    };
    let file = Path::new(path);
    let text = std::fs::read_to_string(file).map_err(|e| format!("cannot read {path}: {e}"))?;
    if text.len() > 512 * 1024 {
        return Err(format!("{path} exceeds the 512 KiB document limit: split it before attaching"));
    }
    let abs = std::fs::canonicalize(file).unwrap_or_else(|_| file.to_path_buf());
    let top = std::fs::canonicalize(checkout).unwrap_or_else(|_| checkout.to_path_buf());
    let kept = match abs.strip_prefix(&top) {
        Ok(rel) => rel.to_string_lossy().replace('\\', "/"),
        Err(_) => strip_verbatim(&abs.to_string_lossy()),
    };
    let title = plan::parse(&text).title.unwrap_or_default();
    let doc = json!({ "path": kept, "role": role, "title": title, "text": text });
    // Leave space for the plan, goal and caller even when this document needs its own batch.
    if doc.to_string().len() > 1280 * 1024 {
        return Err(format!("{path} leaves too little request space after JSON escaping: split it before attaching"));
    }
    Ok(doc)
}

/// `\\?\C:\x` (what canonicalize returns on Windows) to `C:\x`.
fn strip_verbatim(p: &str) -> String {
    p.strip_prefix(r"\\?\").unwrap_or(p).to_string()
}

/// Documents split so each request stays under [DOCS_PER_REQUEST]; the first batch rides with
/// the command itself.
fn batches(docs: Vec<Value>) -> Vec<Vec<Value>> {
    let mut out: Vec<Vec<Value>> = vec![Vec::new()];
    let mut size = 0usize;
    for doc in docs {
        // JSON can double backslashes (or expand control characters sixfold). Count the wire
        // representation, not the source text; a single valid document may exceed the target.
        let n = doc.to_string().len() + 1;
        if size + n > DOCS_PER_REQUEST && !out.last().is_some_and(Vec::is_empty) {
            out.push(Vec::new());
            size = 0;
        }
        size += n;
        out.last_mut().unwrap().push(doc);
    }
    out
}

async fn send_rest(id: &str, rest: Vec<Vec<Value>>, who: &Caller, event: &str) -> Result<Option<Value>, String> {
    let mut last = None;
    for (index, docs) in rest.into_iter().filter(|b| !b.is_empty()).enumerate() {
        let body = json!({ "agent": who.agent, "session": who.session, "docs": docs, "eventId": format!("{event}:docs:{}", index + 1) });
        last = Some(call(reqwest::Method::POST, &format!("/api/progress/{id}/report"), Some(&body)).await?);
    }
    Ok(last)
}

// ---- the commands -------------------------------------------------------------------------------

async fn ls(args: &Args) -> Result<(), Failure> {
    args.only("ls", &["all", "json", "project"])?;
    if let Some(extra) = args.pos.first() {
        return Err(usage_of(format!("ls takes no {extra}")));
    }
    let path = if args.all { "/api/progress?archived=1" } else { "/api/progress" };
    let mut body = call(reqwest::Method::GET, path, None).await?;
    if let Some(project) = args.get("project") {
        if let Some(tasks) = body["tasks"].as_array_mut() {
            tasks.retain(|t| t["project"]["name"] == project || t["project"]["id"] == project);
        }
    }
    if args.json {
        print_json(&body);
        return Ok(());
    }
    for line in list_lines(&body) {
        println!("{line}");
    }
    Ok(())
}

/// What a row reads as: held up and quiet before the task's own state.
fn row_state(t: &Value, now: i64, quiet_ms: i64) -> &'static str {
    let state = t["state"].as_str().unwrap_or("");
    if state == "active" && t["current"]["state"] == "blocked" {
        return "held up";
    }
    if state == "active" && now - t["reportedAt"].as_i64().unwrap_or(now) > quiet_ms {
        return "quiet";
    }
    match state {
        "active" => "under way",
        "paused" => "paused",
        "done" => "done",
        "archived" => "archived",
        _ => "?",
    }
}

pub(crate) fn list_lines(body: &Value) -> Vec<String> {
    let now = body["now"].as_i64().unwrap_or(0);
    let quiet = body["quietMs"].as_i64().unwrap_or(swiss_plugins::progress::store::QUIET_MS);
    let tasks = body["tasks"].as_array().cloned().unwrap_or_default();
    if tasks.is_empty() {
        return vec!["no tasks: swiss progress start --plan PLAN.md".into()];
    }
    tasks
        .iter()
        .map(|t| {
            let state = row_state(t, now, quiet);
            let at = match t["current"].as_object() {
                Some(c) if state == "held up" => format!("{} {}: {}", c["id"].as_str().unwrap_or(""), c["title"].as_str().unwrap_or(""), c["blocker"].as_str().unwrap_or("")),
                Some(c) => format!("{} {}", c["id"].as_str().unwrap_or(""), c["title"].as_str().unwrap_or("")),
                None => String::new(),
            };
            let ago = swiss_plugins::progress::handoff::ago(now - t["reportedAt"].as_i64().unwrap_or(now));
            format!(
                "{:<6} {:<12} {:<9} {:>2}/{:<2} {}  ({}, {} ago){}",
                t["id"].as_str().unwrap_or("?"),
                t["project"]["name"].as_str().unwrap_or("?"),
                state,
                t["done"].as_u64().unwrap_or(0),
                t["total"].as_u64().unwrap_or(0),
                t["title"].as_str().unwrap_or(""),
                t["agent"].as_str().filter(|a| !a.is_empty()).unwrap_or("?"),
                ago,
                if at.is_empty() { String::new() } else { format!("\n       at {at}") },
            )
        })
        .collect()
}

async fn start(args: &Args) -> Result<(), Failure> {
    args.only("start", &["plan", "title", "goal", "doc", "step", "json", "project"])?;
    if let Some(extra) = args.pos.first() {
        return Err(usage_of(format!("start takes no {extra}: name the plan with --plan")));
    }
    let place = place_here();
    let mut docs = Vec::new();
    let mut sent: Vec<(Option<String>, String)> = Vec::new();
    let (mut title, mut goal, steps) = match args.get("plan") {
        Some(file) => {
            if !args.all_of("step").is_empty() {
                return Err(usage_of("--plan and --step: the steps come from one of them"));
            }
            let text = std::fs::read_to_string(file).map_err(|e| format!("cannot read {file}: {e}"))?;
            let p = plan::parse(&text);
            plan_titles(&p.steps, None, &mut sent);
            docs.push(read_doc(&format!("{file}:plan"), &place.checkout, "plan")?);
            let flat = swiss_plugins::progress::store::wire_plan(&p.steps).map_err(|err| usage_of(err.to_string()))?;
            (p.title.unwrap_or_default(), p.goal, serde_json::to_value(flat).unwrap_or(Value::Null))
        }
        None => {
            let listed: Vec<Value> = args.all_of("step").iter().map(|s| json!({ "title": s })).collect();
            sent.extend(args.all_of("step").iter().enumerate().map(|(i, s)| (Some((i + 1).to_string()), s.to_string())));
            if listed.is_empty() {
                return Err(usage_of("start needs --plan FILE or at least one --step"));
            }
            (String::new(), String::new(), Value::Array(listed))
        }
    };
    if let Some(t) = args.get("title") {
        title = t.to_string();
    }
    if let Some(g) = args.get("goal") {
        goal = g.to_string();
    }
    if title.trim().is_empty() {
        return Err(usage_of("the task needs a title: the plan has no # heading, so pass --title"));
    }
    for spec in args.all_of("doc") {
        docs.push(read_doc(spec, &place.checkout, "reference")?);
    }
    let mut rest = batches(docs);
    let first = rest.remove(0);
    let who = caller(args);
    let mut body = json!({
        "title": title,
        "goal": goal,
        "project": project_here(&place, args.get("project")).await,
        "checkout": place.checkout.display().to_string(),
        "branch": place.branch,
        "agent": who.agent,
        "session": who.session,
        "eventId": event_id(args),
        "flatSteps": steps,
        "docs": first,
    });
    defer_start_docs(&mut body, &mut rest);
    let mut made = call(reqwest::Method::POST, "/api/progress", Some(&body)).await?;
    let id = made["task"]["id"].as_str().unwrap_or("?").to_string();
    if let Some(last) = send_rest(&id, rest, &who, body["eventId"].as_str().unwrap_or("")).await? {
        made = last;
    }
    if args.json {
        print_json(&made);
    } else {
        let total = made["summary"]["total"].as_u64().unwrap_or(0);
        println!("{id}: {title} ({total} steps)");
        if total > 0 { println!("report as you go: swiss progress step {id} 1 active"); }
        else { println!("add execution steps when ready: swiss progress report {id} --add \"Step\""); }
    }
    warn(&id, &sent, &body, &made);
    Ok(())
}

/// A plan's titles with the ids the gateway gives them: each step's place among its siblings.
fn plan_titles(steps: &[NewStep], parent: Option<&str>, out: &mut Vec<(Option<String>, String)>) {
    for (i, s) in steps.iter().enumerate() {
        let id = parent.map(|p| format!("{p}.{}", i + 1)).unwrap_or_else(|| (i + 1).to_string());
        out.push((Some(id.clone()), s.title.clone()));
        plan_titles(&s.steps, Some(&id), out);
    }
}

/// Marks that claim a step is finished.
const DONE_MARKS: [char; 4] = ['\u{2705}', '\u{2714}', '\u{2611}', '\u{2713}'];

/// The status marks at either end of a title, as written (the variation selector aside).
fn edge_marks(title: &str) -> Vec<char> {
    let edge = |c: &char| c.is_whitespace() || is_status_mark(*c);
    let lead: Vec<char> = title.chars().take_while(edge).collect();
    let rest = title.chars().count() - lead.len();
    let trail: Vec<char> = title.chars().rev().take(rest).take_while(edge).collect();
    lead.into_iter().chain(trail).filter(|c| is_status_mark(*c) && *c != '\u{FE0F}' && *c != '\u{FFFD}').collect()
}

/// Status written into titles instead of reported. Swiss reads a title without its marks, so a
/// mark is either what the state already says or a claim the task contradicts: the second kind
/// is named, with what is still open under it.
fn title_mark_lines(id: &str, sent: &[(Option<String>, String)], after: &Value) -> Vec<String> {
    let marked: Vec<&(Option<String>, String)> = sent.iter().filter(|(_, t)| !edge_marks(t).is_empty()).collect();
    if marked.is_empty() {
        return Vec::new();
    }
    let steps = after["steps"].as_array().map(Vec::as_slice).unwrap_or_default();
    let finished = |s: &Value| matches!(s["state"].as_str(), Some("done" | "skipped"));
    let parents: std::collections::HashSet<&str> = steps.iter().filter_map(|s| s["parent"].as_str()).collect();
    let mut glyphs: Vec<char> = marked.iter().flat_map(|(_, t)| edge_marks(t)).collect();
    glyphs.sort_unstable();
    glyphs.dedup();
    let mut lines = vec![format!(
        "note: {} step title(s) carry status marks ({}). Swiss shows titles without them: a step's state is its only status, reported with swiss progress step {id} <step> active|done|blocked|skipped",
        marked.len(),
        glyphs.iter().collect::<String>()
    )];
    let mut contradicted = 0;
    for (sid, title) in marked {
        let Some(sid) = sid else { continue };
        let Some(step) = steps.iter().find(|s| s["id"] == sid.as_str()) else { continue };
        if finished(step) || !edge_marks(title).iter().any(|c| DONE_MARKS.contains(c)) {
            continue;
        }
        contradicted += 1;
        if contradicted > 8 {
            continue;
        }
        let under = format!("{sid}.");
        let open: Vec<&str> = steps
            .iter()
            .filter(|s| !finished(s))
            .filter_map(|s| s["id"].as_str())
            .filter(|x| x.starts_with(&under) && !parents.contains(x))
            .collect();
        let state = step["state"].as_str().unwrap_or("?");
        let what = if open.is_empty() {
            format!("if it is finished: swiss progress step {id} {sid} done")
        } else {
            let shown: Vec<&str> = open.iter().take(4).copied().collect();
            format!("still open: {}{}", shown.join(", "), if open.len() > shown.len() { ", ..." } else { "" })
        };
        lines.push(format!("  {sid} {}: marked done but {state}; {what}", bare_title(title)));
    }
    if contradicted > 8 {
        lines.push(format!("  ... and {} more", contradicted - 8));
    }
    lines
}

/// A replacement character in what was sent: text cut mid-character before it reached swiss.
fn replacement_line(sent: &Value) -> Option<String> {
    let n = sent.to_string().matches('\u{FFFD}').count();
    (n > 0).then(|| format!("note: what was sent holds {n} U+FFFD (\u{FFFD}): a character was cut in half before it reached swiss; fix the source text and send it again"))
}

/// What the agent should fix in what it sent, on stderr so --json output stays one document.
fn warn(id: &str, sent: &[(Option<String>, String)], body: &Value, after: &Value) {
    for line in title_mark_lines(id, sent, after).into_iter().chain(replacement_line(body)) {
        eprintln!("{line}");
    }
}

/// Imported notes share the start request's budget; keep a large snapshot in a later report.
fn defer_start_docs(body: &mut Value, rest: &mut Vec<Vec<Value>>) {
    if body.to_string().len() >= 2 * 1024 * 1024 {
        if let Some(docs) = body["docs"].as_array_mut() {
            if !docs.is_empty() { rest.insert(0, std::mem::take(docs)); }
        }
    }
}

async fn show(args: &Args) -> Result<(), Failure> {
    args.only("show", &["json"])?;
    let id = task_arg(args, "show")?;
    if args.json {
        print_json(&call(reqwest::Method::GET, &format!("/api/progress/{id}"), None).await?);
    } else {
        print!("{}", get_text(&format!("/api/progress/{id}/handoff")).await?);
    }
    Ok(())
}

async fn step(args: &Args) -> Result<(), Failure> {
    args.only("step", &["result", "why", "now", "note", "commit", "rev", "json"])?;
    let id = task_arg(args, "step")?;
    let (Some(step_id), Some(state)) = (args.pos.get(1), args.pos.get(2)) else {
        return Err(usage_of("step needs <task> <step> <state>, like: swiss progress step t-3 2.1 done"));
    };
    if !swiss_plugins::progress::store::STEP_STATES.contains(&state.as_str()) {
        return Err(usage_of(format!("{state} is not a step state: todo, active, done, blocked or skipped")));
    }
    if state == "blocked" && args.get("why").is_none() {
        return Err(usage_of("a held-up step says why: --why \"waiting for ...\""));
    }
    if let Some(extra) = args.pos.get(3) {
        return Err(usage_of(format!("step takes no {extra}: quote a sentence, or pass it with --result")));
    }
    let place = place_here();
    let commits: Vec<String> = args
        .all_of("commit")
        .iter()
        .map(|rev| git(&place.checkout, &["rev-parse", "--short", rev]).unwrap_or_else(|| rev.to_string()))
        .collect();
    let mut change = json!({ "id": step_id, "state": state, "commits": commits });
    for (flag, key) in [("result", "result"), ("why", "blocker"), ("now", "now"), ("note", "note")] {
        if let Some(v) = args.get(flag) {
            change[key] = json!(v);
        }
    }
    if let Some(rev) = args.get("rev") {
        change["rev"] = json!(rev.parse::<i64>().map_err(|_| usage_of(format!("--rev takes a number, got {rev}")))?);
    }
    let who = caller(args);
    let body = json!({ "agent": who.agent, "session": who.session, "eventId": event_id(args), "kind": "step", "steps": [change] });
    let after = call(reqwest::Method::POST, &format!("/api/progress/{id}/report"), Some(&body)).await?;
    if args.json {
        print_json(&after);
    } else {
        println!("{}", after_line(&id, &after));
    }
    warn(&id, &[], &body, &after);
    Ok(())
}

/// What a report left: the count, the task's state and where the work is now.
fn after_line(id: &str, after: &Value) -> String {
    let s = &after["summary"];
    let mut line = format!("{id}: {} of {} steps", s["done"].as_u64().unwrap_or(0), s["total"].as_u64().unwrap_or(0));
    if s["state"] != "active" {
        line.push_str(&format!(", {}", s["state"].as_str().unwrap_or("?")));
    }
    if let Some(c) = s["current"].as_object() {
        let verb = match c["state"].as_str() {
            Some("blocked") => "held up at",
            Some("active") => "on",
            _ => "next",
        };
        line.push_str(&format!("; {verb} {} {}", c["id"].as_str().unwrap_or(""), c["title"].as_str().unwrap_or("")));
    }
    if after["retry"] == true {
        line.push_str(" (already reported: nothing changed)");
    }
    line
}

async fn report(args: &Args) -> Result<(), Failure> {
    args.only("report", &["now", "next", "caution", "blocked", "eta", "add", "add-under", "plan", "doc", "json"])?;
    let id = task_arg(args, "report")?;
    if let Some(extra) = args.pos.get(1) {
        return Err(usage_of(format!("report takes no {extra}: say it with --now, --next or --blocked")));
    }
    let place = place_here();
    let who = caller(args);
    let mut body = json!({ "agent": who.agent, "session": who.session, "eventId": event_id(args) });
    for (flag, key) in [("now", "now"), ("next", "next"), ("caution", "caution"), ("blocked", "blocker"), ("eta", "eta")] {
        if let Some(v) = args.get(flag) {
            body[key] = json!(v);
        }
    }
    let mut add: Vec<Value> = args.all_of("add").iter().map(|t| json!({ "title": t })).collect();
    add.extend(args.add_under.iter().map(|(parent, t)| json!({ "title": t, "parent": parent })));
    let sent: Vec<(Option<String>, String)> = add.iter().map(|a| (None, a["title"].as_str().unwrap_or("").to_string())).collect();
    if !add.is_empty() {
        body["add"] = Value::Array(add);
    }
    let mut docs = args.all_of("doc").iter().map(|spec| read_doc(spec, &place.checkout, "reference")).collect::<Result<Vec<_>, _>>()?;
    if let Some(file) = args.get("plan") {
        docs.push(read_doc(&format!("{file}:plan"), &place.checkout, "plan")?);
    }
    let mut batches = batches(docs).into_iter();
    body["docs"] = Value::Array(batches.next().unwrap_or_default());
    if body.as_object().is_some_and(|o| o.len() == 4 && body["docs"].as_array().is_some_and(Vec::is_empty)) {
        return Err(usage_of("report says something: --now, --next, --caution, --blocked, --eta, --add, --plan or --doc"));
    }
    let mut after = call(reqwest::Method::POST, &format!("/api/progress/{id}/report"), Some(&body)).await?;
    if let Some(last) = send_rest(&id, batches.collect(), &who, body["eventId"].as_str().unwrap_or("")).await? {
        after = last;
    }
    if args.json {
        print_json(&after);
    } else {
        println!("{}", after_line(&id, &after));
    }
    warn(&id, &sent, &body, &after);
    Ok(())
}

/// `image <task> <step> FILE`: the file's bytes go to the gateway, which keeps its own copy
/// under the progress folder; the agent's file stays where it is unless `--move` says otherwise.
async fn image(args: &Args) -> Result<(), Failure> {
    match args.pos.first().map(String::as_str) {
        Some("rm") => return image_rm(args).await,
        Some("ls") => return image_ls(args).await,
        _ => {}
    }
    use swiss_plugins::progress::image::{sniff, step_id_ok, IMAGE_MAX};
    args.only("image", &["caption", "move", "json"])?;
    let id = task_arg(args, "image")?;
    let (Some(step_id), Some(file)) = (args.pos.get(1), args.pos.get(2)) else {
        return Err(usage_of("image needs <task> <step> <file>, like: swiss progress image t-3 2.1 shots/login.png --caption \"the signed-in home page\""));
    };
    if let Some(extra) = args.pos.get(3) {
        return Err(usage_of(format!("image takes one file per call; {extra} is one too many")));
    }
    if !step_id_ok(step_id) {
        return Err(usage_of(format!("{step_id} is not a step id like 2 or 2.1")));
    }
    let path = Path::new(file);
    let meta = std::fs::metadata(path).map_err(|err| format!("cannot read {file}: {err}"))?;
    if !meta.is_file() {
        return Err(format!("{file} is not a file").into());
    }
    if meta.len() as usize > IMAGE_MAX {
        return Err(format!(
            "{file} is {:.1} MiB; a screenshot holds at most {} MiB: crop it, or save it as WebP or JPEG",
            meta.len() as f64 / 1_048_576.0,
            IMAGE_MAX / 1_048_576
        )
        .into());
    }
    let bytes = std::fs::read(path).map_err(|err| format!("cannot read {file}: {err}"))?;
    let Some((mime, _)) = sniff(&bytes) else {
        return Err(format!("{file} is not a PNG, JPEG, GIF or WebP image (SVG and PDF are not kept as screenshots)").into());
    };
    let source = std::path::absolute(path).map(|p| strip_verbatim(&p.display().to_string())).unwrap_or_else(|_| file.clone());
    let who = caller(args);
    let query = format!(
        "step={}&caption={}&source={}&agent={}",
        query_value(step_id),
        query_value(args.get("caption").unwrap_or("")),
        query_value(&source),
        query_value(&who.agent)
    );
    let answer = send_bytes(&format!("/api/progress/{id}/images?{query}"), bytes, mime).await?;
    let kept = answer["image"]["path"].as_str().unwrap_or("");
    let moved = args.moved && remove_image_source(path, Path::new(kept))?;
    if args.json {
        print_json(&answer);
    } else {
        let said = if answer["again"] == true { "already kept" } else { "kept" };
        println!("{id} {step_id}: {said} {kept}{}", if moved { " (your file was moved)" } else { "" });
    }
    Ok(())
}

/// A handoff can supply an already-kept screenshot, including one owned by a different step.
/// Resolve both paths before unlinking anything, and keep an original edited during the upload.
fn remove_image_source(source: &Path, kept: &Path) -> Result<bool, String> {
    let images = kept.parent().filter(|p| p.file_name() == Some("images".as_ref()))
        .ok_or_else(|| format!("cannot identify the screenshot directory for {}", kept.display()))?;
    let root = images.ancestors().nth(3).ok_or_else(|| format!("cannot identify the progress directory for {}", kept.display()))?
        .canonicalize().map_err(|err| format!("cannot confirm the progress directory: {err}"))?;
    let images = images.canonicalize().map_err(|err| format!("cannot confirm the screenshot directory: {err}"))?;
    let kept = kept.canonicalize().map_err(|err| format!("cannot confirm the kept screenshot at {}: {err}", kept.display()))?;
    let entry = std::path::absolute(source).map_err(|err| err.to_string())?;
    // A project or images directory can be a junction onto another volume. Its logical
    // ancestors still belong to Progress even if the file's resolved path is outside it.
    for path in entry.ancestors() {
        let resolved = path.canonicalize().map_err(|err| format!("cannot confirm {}: {err}", path.display()))?;
        if resolved == kept || resolved.starts_with(&root) || resolved.starts_with(&images) {
            return Ok(false);
        }
    }
    let copy = swiss_plugins::progress::image::read(&kept).ok_or_else(|| format!("cannot read the kept screenshot at {}", kept.display()))?;
    // A capture tool can publish the next frame to the same name after the upload. Take the
    // directory entry before comparing its bytes, and only unlink the entry we took.
    let claimed = entry.with_file_name(format!(".swiss-move-{}", swiss_core::util::random_hex(12)));
    std::fs::File::create_new(&claimed).map_err(|err| format!("cannot reserve {}: {err}", claimed.display()))?;
    if let Err(err) = std::fs::rename(&entry, &claimed) {
        let _ = std::fs::remove_file(&claimed);
        return Err(format!("kept the copy, but could not move {}: {err}", entry.display()));
    }
    finish_image_move(&entry, &claimed, &copy)
}

fn finish_image_move(source: &Path, claimed: &Path, copy: &[u8]) -> Result<bool, String> {
    if swiss_plugins::progress::image::read(claimed).as_deref() == Some(copy) {
        std::fs::remove_file(claimed).map_err(|err| format!("kept the copy, but could not delete {}: {err}", claimed.display()))?;
        return Ok(true);
    }
    // Restore the changed file only if the original name is free. A link creates that name
    // without replacing a newer capture. Keep the claimed file if the volume cannot link it.
    if std::fs::hard_link(claimed, source).is_ok() {
        std::fs::remove_file(claimed).map_err(|err| format!("restored {}, but could not delete {}: {err}", source.display(), claimed.display()))?;
        Err(format!("the source {} differs from the kept copy. Both files were preserved", source.display()))
    } else {
        Err(format!("the source {} changed during upload. Its contents were preserved at {}", source.display(), claimed.display()))
    }
}

/// `image rm <task> <name>...`: remove kept screenshots by the names `image ls` prints. Each name's
/// shape is checked before the first removal; each removal is its own request and report, and a
/// name the gateway does not keep stops the run there.
async fn image_rm(args: &Args) -> Result<(), Failure> {
    args.only("image rm", &[])?;
    let id = task_at(args, 1, "image rm")?;
    let names = args.pos.get(2..).unwrap_or(&[]);
    if names.is_empty() {
        return Err(usage_of("image rm needs a task and the names of its screenshots, as image ls prints them"));
    }
    for name in names {
        if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-') {
            return Err(usage_of(format!("{name} is not a screenshot name: image ls prints them")));
        }
    }
    let who = caller(args);
    for name in names {
        let path = format!("/api/progress/{id}/images/{name}?agent={}", query_value(&who.agent));
        let answer = call(reqwest::Method::DELETE, &path, None).await?;
        println!("{id} {}: removed {name}", answer["image"]["step"].as_str().unwrap_or("?"));
    }
    Ok(())
}

/// `image ls <task> [--step S] [--json]`: the kept screenshots, each with the name `image rm` takes.
async fn image_ls(args: &Args) -> Result<(), Failure> {
    args.only("image ls", &["step", "json"])?;
    let id = task_at(args, 1, "image ls")?;
    let detail = call(reqwest::Method::GET, &format!("/api/progress/{id}"), None).await?;
    let wanted = args.get("step");
    let images: Vec<&Value> = detail["images"].as_array().into_iter().flatten().filter(|img| wanted.is_none_or(|s| img["step"] == s)).collect();
    if args.json {
        print_json(&Value::Array(images.into_iter().cloned().collect()));
        return Ok(());
    }
    if images.is_empty() {
        println!("{id}: no screenshots kept{}", wanted.map(|s| format!(" for step {s}")).unwrap_or_default());
        return Ok(());
    }
    for img in images {
        let caption = img["caption"].as_str().filter(|c| !c.is_empty()).map(|c| format!(" - {c}")).unwrap_or_default();
        println!("{}  step {}{caption}", img["name"].as_str().unwrap_or("?"), img["step"].as_str().unwrap_or("?"));
    }
    Ok(())
}

async fn resume(args: &Args) -> Result<(), Failure> {
    args.only("resume", &["json"])?;
    let id = task_arg(args, "resume")?;
    let place = place_here();
    let who = caller(args);
    let body = json!({
        "agent": who.agent,
        "session": who.session,
        "eventId": event_id(args),
        "kind": "resume",
        "checkout": place.checkout.display().to_string(),
        "branch": place.branch,
    });
    let after = call(reqwest::Method::POST, &format!("/api/progress/{id}/report"), Some(&body)).await?;
    if args.json {
        print_json(&after);
        return Ok(());
    }
    print!("{}", get_text(&format!("/api/progress/{id}/handoff")).await?);
    println!();
    println!("{id} is yours now ({}). Report as you go: swiss progress step {id} <step> active", who.agent);
    Ok(())
}

async fn export(args: &Args) -> Result<(), Failure> {
    args.only("export", &["out"])?;
    let id = task_arg(args, "export")?;
    let text = get_text(&format!("/api/progress/{id}/handoff")).await?;
    match args.get("out") {
        Some(file) => {
            std::fs::write(file, &text).map_err(|e| format!("cannot write {file}: {e}"))?;
            println!("{id}: handoff written to {file}");
        }
        None => print!("{text}"),
    }
    Ok(())
}

async fn state(args: &Args) -> Result<(), Failure> {
    args.only("state", &["json"])?;
    let id = task_arg(args, "state")?;
    let Some(to) = args.pos.get(1) else {
        return Err(usage_of("state needs <task> <active|paused|done|archived>"));
    };
    if !swiss_plugins::progress::store::TASK_STATES.contains(&to.as_str()) {
        return Err(usage_of(format!("{to} is not a task state: active, paused, done or archived")));
    }
    let who = caller(args);
    let after = call(reqwest::Method::POST, &format!("/api/progress/{id}/state"), Some(&json!({ "state": to, "agent": who.agent }))).await?;
    if args.json {
        print_json(&after);
    } else {
        println!("{id}: {}", after["task"]["state"].as_str().unwrap_or("?"));
    }
    Ok(())
}

async fn delete(args: &Args) -> Result<(), Failure> {
    args.only("delete", &[])?;
    let id = task_arg(args, "delete")?;
    call(reqwest::Method::DELETE, &format!("/api/progress/{id}"), None).await?;
    println!("{id}: deleted, with its steps, reports and kept documents");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moving_a_screenshot_preserves_the_next_source_generation() {
        let dir = std::env::temp_dir().join(format!("progress-generation-{}", swiss_core::util::random_hex(8)));
        std::fs::create_dir(&dir).unwrap();
        let source = dir.join("capture.gif");
        let claimed = dir.join("claimed");
        std::fs::write(&claimed, b"GIF89a first").unwrap();
        std::fs::write(&source, b"GIF89a second").unwrap();
        assert!(finish_image_move(&source, &claimed, b"GIF89a first").unwrap());
        assert_eq!(std::fs::read(&source).unwrap(), b"GIF89a second");
        assert!(!claimed.exists());

        std::fs::rename(&source, &claimed).unwrap();
        assert!(finish_image_move(&source, &claimed, b"GIF89a first").is_err());
        assert_eq!(std::fs::read(&source).unwrap(), b"GIF89a second");
        assert!(!claimed.exists());

        std::fs::rename(&source, &claimed).unwrap();
        std::fs::write(&source, b"GIF89a third").unwrap();
        let error = finish_image_move(&source, &claimed, b"GIF89a first").unwrap_err();
        assert!(error.contains(claimed.to_str().unwrap()));
        assert_eq!(std::fs::read(&claimed).unwrap(), b"GIF89a second");
        assert_eq!(std::fs::read(&source).unwrap(), b"GIF89a third");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn moving_a_screenshot_preserves_copies_under_a_linked_images_directory() {
        let dir = std::env::temp_dir().join(format!("progress-linked-{}", swiss_core::util::random_hex(8)));
        let task = dir.join("progress/project/t-1");
        let volume = dir.join("volume");
        std::fs::create_dir_all(&task).unwrap();
        std::fs::create_dir(&volume).unwrap();
        let images = task.join("images");
        std::os::unix::fs::symlink(&volume, &images).unwrap();
        let first = images.join("first.gif");
        let second = images.join("second.gif");
        std::fs::write(&first, b"GIF89a original").unwrap();
        std::fs::copy(&first, &second).unwrap();
        assert!(!remove_image_source(&first, &second).unwrap());
        assert!(!remove_image_source(&volume.join("first.gif"), &second).unwrap());
        assert_eq!(std::fs::read(&first).unwrap(), b"GIF89a original");
        std::fs::remove_dir_all(dir).unwrap();
    }

    fn argv(words: &[&str]) -> Vec<String> {
        words.iter().map(|w| w.to_string()).collect()
    }

    #[test]
    fn flags_take_values_inline_or_next_and_repeat() {
        let a = parse_args(&argv(&["t-3", "--add", "Index", "--add=Docs", "--add-under", "2", "Sub", "--json", "--now", "reading"])).unwrap();
        assert_eq!(a.pos, ["t-3"]);
        assert_eq!(a.all_of("add"), ["Index", "Docs"]);
        assert_eq!(a.add_under, [("2".to_string(), "Sub".to_string())]);
        assert_eq!(a.get("now"), Some("reading"));
        assert!(a.json);
        assert!(parse_args(&argv(&["--wat"])).unwrap_err().contains("--wat"));
        assert!(parse_args(&argv(&["--now"])).unwrap_err().contains("--now needs a value"));
        assert!(parse_args(&argv(&["--add-under", "2"])).is_err());
    }

    #[test]
    fn a_command_refuses_a_flag_it_does_not_read() {
        let a = parse_args(&argv(&["t-1", "--plan", "x.md"])).unwrap();
        assert_eq!(a.only("report", &["now"]).unwrap_err(), "report takes no --plan");
        let a = parse_args(&argv(&["t-1", "--agent", "codex", "--event", "e"])).unwrap();
        assert!(a.only("delete", &[]).unwrap_err().contains("--event"));
        assert!(a.only("report", &[]).is_ok());
    }

    #[test]
    fn the_image_command_reads_its_caption_and_move_flags() {
        let a = parse_args(&argv(&["t-3", "2.1", "shot.png", "--caption", "signed in", "--move"])).unwrap();
        assert_eq!(a.pos, ["t-3", "2.1", "shot.png"]);
        assert_eq!(a.get("caption"), Some("signed in"));
        assert!(a.moved);
        assert!(a.only("image", &["caption", "move", "json"]).is_ok());
        assert_eq!(a.only("step", &["caption"]).unwrap_err(), "step takes no --move");
    }

    #[test]
    fn image_removal_and_listing_take_their_own_flags() {
        let rm = parse_args(&argv(&["rm", "t-9", "7.3.4-0e81671d811d.png"])).unwrap();
        assert_eq!(rm.pos, ["rm", "t-9", "7.3.4-0e81671d811d.png"]);
        assert!(rm.only("image rm", &[]).is_ok());
        let with_caption = parse_args(&argv(&["rm", "t-9", "x.png", "--caption", "c"])).unwrap();
        assert_eq!(with_caption.only("image rm", &[]).unwrap_err(), "image rm takes no --caption");

        let ls = parse_args(&argv(&["ls", "t-9", "--step", "7.3.4", "--json"])).unwrap();
        assert!(ls.only("image ls", &["step", "json"]).is_ok());
        assert_eq!(ls.get("step"), Some("7.3.4"));
        assert_eq!(ls.only("image ls", &["step"]).unwrap_err(), "image ls takes no --json");
    }

    #[test]
    fn a_task_id_is_read_from_the_position_it_is_given_in() {
        assert_eq!(parse_task("t-9").ok().as_deref(), Some("t-9"));
        assert_eq!(parse_task("#9").ok().as_deref(), Some("t-9"));
        assert!(parse_task("english").is_err());
        assert!(parse_task("../t-9").is_err());
    }

    #[test]
    fn a_title_that_claims_done_is_named_with_what_is_still_open() {
        let after = json!({ "steps": [
            { "id": "1", "state": "done" },
            { "id": "2", "state": "active" },
            { "id": "2.1", "parent": "2", "state": "done" },
            { "id": "2.2", "parent": "2", "state": "todo" },
            { "id": "3", "state": "todo" },
            { "id": "4", "state": "active" },
        ]});
        let sent = vec![
            (Some("1".to_string()), "Read \u{2705}".to_string()),
            (Some("2".to_string()), "Build \u{2705}\u{FE0F}".to_string()),
            (Some("3".to_string()), "\u{2714} Verify".to_string()),
            (Some("4".to_string()), "\u{1F527} Ship".to_string()),
            (None, "Plain".to_string()),
        ];
        let lines = title_mark_lines("t-6", &sent, &after);
        assert!(lines[0].starts_with("note: 4 step title(s) carry status marks"), "{lines:?}");
        assert!(lines[0].contains("swiss progress step t-6 <step>"));
        // Done and marked done agrees; under way and marked with a wrench claims nothing finished.
        assert_eq!(lines[1..], [
            "  2 Build: marked done but active; still open: 2.2".to_string(),
            "  3 Verify: marked done but todo; if it is finished: swiss progress step t-6 3 done".to_string(),
        ]);
        assert!(title_mark_lines("t-6", &[(Some("1".into()), "Read".into())], &after).is_empty());
        assert_eq!(edge_marks("\u{2705} a \u{2705} b \u{23F3}"), ['\u{2705}', '\u{23F3}']);
        assert_eq!(edge_marks("\u{2705}"), ['\u{2705}']);
        assert!(replacement_line(&json!({ "title": "ok" })).is_none());
        assert!(replacement_line(&json!({ "steps": ["a\u{FFFD}", "\u{FFFD}b"] })).unwrap().contains("holds 2 U+FFFD"));
    }

    #[test]
    fn query_values_survive_any_text() {
        assert_eq!(query_value("2.1"), "2.1");
        assert_eq!(query_value("a b&c=d"), "a%20b%26c%3Dd");
        assert_eq!(query_value("登录"), "%E7%99%BB%E5%BD%95");
        assert_eq!(query_value(r"C:\shots\a.png"), "C%3A%5Cshots%5Ca.png");
    }

    #[test]
    fn task_ids_read_in_three_spellings() {
        for raw in ["t-12", "12", "#12"] {
            let a = parse_args(&argv(&[raw])).unwrap();
            assert_eq!(task_arg(&a, "show").ok(), Some("t-12".to_string()));
        }
        let a = parse_args(&argv(&["atlas"])).unwrap();
        assert!(matches!(task_arg(&a, "show"), Err(Failure::Usage(m)) if m.contains("t-12")));
    }

    #[test]
    fn documents_batch_under_the_body_limit() {
        let doc = |n: usize| json!({ "path": "a.md", "text": "x".repeat(n) });
        let b = batches(vec![doc(600_000), doc(600_000), doc(10)]);
        assert_eq!(b.iter().map(Vec::len).collect::<Vec<_>>(), [1, 2]);
        assert_eq!(batches(Vec::new()), vec![Vec::<Value>::new()]);
    }

    // SPEC §progress.cli: rich notes and a full snapshot cannot overflow the start envelope.
    #[test]
    fn a_large_plan_defers_its_snapshot_without_losing_document_batches() {
        let doc = json!({ "path": "PLAN.md", "text": "x".repeat(1100 * 1024) });
        let mut body = json!({ "flatSteps": [{ "title": "Verify", "note": "x".repeat(1100 * 1024) }], "docs": [doc.clone()] });
        let mut rest = vec![vec![json!({ "path": "evidence.md", "text": "kept" })]];
        defer_start_docs(&mut body, &mut rest);
        assert!(body.to_string().len() < 2 * 1024 * 1024);
        assert_eq!(body["docs"], json!([]));
        assert_eq!(rest[0], vec![doc]);
        assert_eq!(rest[1][0]["path"], "evidence.md");
    }

    // SPEC §progress.plan: a plan is the complete document even before an outline is settled.
    #[test]
    fn a_free_form_plan_snapshot_keeps_its_role_and_full_reasoning() {
        let dir = std::env::temp_dir().join(format!("progress-plan-{}", swiss_core::util::random_hex(8)));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("approach.md");
        let text = "# Export migration\n\nFirst investigate publication guarantees.\n\n## Trade-off\n\nA separate version avoids exposing incomplete batches.\n";
        std::fs::write(&path, text).unwrap();
        let doc = read_doc(&format!("{}:plan", path.display()), &dir, "reference").unwrap();
        assert_eq!(doc["role"], "plan");
        assert_eq!(doc["text"], text);
        assert!(plan::parse(text).steps.is_empty());
        let page = read_doc(&format!("{}:page", path.display()), &dir, "reference").unwrap();
        assert_eq!(page["role"], "page");
        assert_eq!(page["text"], text);
        std::fs::remove_file(&path).unwrap();
        std::fs::remove_dir(&dir).unwrap();
    }

    #[test]
    fn completion_regression_document_batches_count_json_escaping() {
        let doc = || json!({ "path": "a.md", "text": "\\".repeat(512 * 1024) });
        for docs in batches(vec![doc(), doc()]) {
            let body = json!({ "docs": docs, "agent": "codex", "eventId": "one" });
            assert!(serde_json::to_vec(&body).unwrap().len() < 2 * 1024 * 1024);
        }
    }

    #[test]
    fn completion_regression_single_document_rejects_oversized_json() {
        let dir = std::env::temp_dir().join(format!("progress-escaped-{}", swiss_core::util::random_hex(8)));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("control.md");
        std::fs::write(&path, "\u{1}".repeat(512 * 1024)).unwrap();
        let result = read_doc(&path.to_string_lossy(), &dir, "reference");
        let _ = std::fs::remove_dir_all(dir);
        assert!(result.is_err_and(|message| message.contains("JSON")));
    }

    #[test]
    fn a_list_row_reads_held_up_and_quiet_before_its_state() {
        let now = 10_000_000;
        let body = json!({
            "now": now, "quietMs": 1_800_000,
            "tasks": [
                { "id": "t-2", "project": { "name": "orchard" }, "state": "active", "title": "Rule files sync", "agent": "rule-sync",
                  "done": 1, "total": 4, "reportedAt": now - 60_000,
                  "current": { "id": "2", "title": "Align them", "state": "blocked", "blocker": "Waiting for the owner" } },
                { "id": "t-1", "project": { "name": "atlas" }, "state": "active", "title": "Progress module", "agent": "claude",
                  "done": 3, "total": 6, "reportedAt": now - 3_600_000,
                  "current": { "id": "4", "title": "Panel page", "state": "active" } },
            ]
        });
        let lines = list_lines(&body);
        assert!(lines[0].starts_with("t-2    orchard      held up    1/4  Rule files sync  (rule-sync, 1 min ago)"), "{}", lines[0]);
        assert!(lines[0].ends_with("at 2 Align them: Waiting for the owner"), "{}", lines[0]);
        assert!(lines[1].contains("quiet"), "{}", lines[1]);
        assert_eq!(list_lines(&json!({ "tasks": [] })), ["no tasks: swiss progress start --plan PLAN.md"]);
    }

    #[test]
    fn after_a_report_the_line_says_the_count_and_where_the_work_is() {
        let after = json!({ "retry": true, "summary": { "done": 2, "total": 5, "state": "active",
            "current": { "id": "3", "title": "Walk it", "state": "todo" } } });
        assert_eq!(after_line("t-4", &after), "t-4: 2 of 5 steps; next 3 Walk it (already reported: nothing changed)");
        let done = json!({ "summary": { "done": 5, "total": 5, "state": "done", "current": null } });
        assert_eq!(after_line("t-4", &done), "t-4: 5 of 5 steps, done");
    }

    #[test]
    fn a_refusal_says_what_to_do() {
        assert!(refusal(503, "/api/progress", &Value::Null).contains("Plugins page"));
        assert!(refusal(404, "/api/progress", &Value::Null).contains("older build"));
        assert_eq!(refusal(404, "/api/progress/t-9", &json!({ "error": "no task t-9", "code": "progress.unknown" })), "no task t-9");
        assert!(refusal(500, "/api/progress", &json!({ "error": "disk full" })).contains("500: disk full"));
        // A moved step names the task that refused the report, which its body does not carry.
        let moved = json!({ "error": "step 2 moved on since rev 1", "code": "progress.moved", "step": "2", "rev": 3 });
        assert_eq!(refusal(409, "/api/progress/t-7/report", &moved), "step 2 moved on since rev 1 (swiss progress show t-7)");
        assert!(refusal(409, "/api/progress/t-7?x=1", &moved).ends_with("(swiss progress show t-7)"));
        assert!(refusal(409, "/api/progress", &moved).ends_with("(swiss progress show <task>)"));
    }
}
