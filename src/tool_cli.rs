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

//! `swiss tool list` and `swiss tool call` (SPEC §host.cli).
//!
//! A call prints one JSON document. Read never asks. Operate, configure and exec ask
//! `[y/N]` on the console (`CONIN$`, `/dev/tty`), not on stdin, so a piped body still
//! reaches the human. `--yes operate` and `--allow configure,exec` cover only the
//! classes they name. With no console, a class those flags do not cover exits 3 and
//! the call is on stderr. The actor is `cli`: the login name stays off the record.

use std::io::{BufRead, IsTerminal, Write};

use serde_json::Value;

use crate::daemon::resolve_port;
use crate::remote_cli::{decode_text, read_path_or_stdin, Gateway};

const USAGE: &str = "\
usage: swiss tool list [--json] [-p PORT]
       swiss tool call <name> [json | --body-file <path|->] [--yes operate] [--allow configure,exec] [-p PORT]

list prints every tool's name, module, effect, whether it is serving, and its label.
call prints the tool's answer as one JSON document. Exit 0: the tool answered ok.
1: the tool answered not ok, or the gateway did not answer. 2: refused before the call.
3: the call needed a human and there was no console.";

const ACTOR: &str = "cli";

#[derive(Debug)]
enum Command {
    Help,
    List { json: bool, port: Option<u16> },
    Call(Call),
}

#[derive(Debug)]
struct Call {
    name: String,
    args: Value,
    port: Option<u16>,
    yes_operate: bool,
    configure: bool,
    exec: bool,
}

/// The console a question is answered on (`CONIN$`, `/dev/tty`), when a person can see the
/// question. It is printed on stderr, so stderr must be a console too: on Windows a shell
/// an agent drives has a hidden console behind piped stdio, and a `[y/N]` there waits for
/// nobody.
pub(crate) fn human_console() -> Option<std::fs::File> {
    if !std::io::stderr().is_terminal() {
        return None;
    }
    let path = if cfg!(windows) { "CONIN$" } else { "/dev/tty" };
    let file = std::fs::OpenOptions::new().read(true).open(path).ok()?;
    file.is_terminal().then_some(file)
}

enum Answer {
    Yes,
    No,
    Absent,
}

trait Console {
    fn ask(&self, prompt: &str) -> Answer;
}

struct RealConsole;

impl Console for RealConsole {
    fn ask(&self, prompt: &str) -> Answer {
        let Some(file) = human_console() else {
            return Answer::Absent;
        };
        eprint!("{prompt}");
        let _ = std::io::stderr().flush();
        let mut line = String::new();
        if std::io::BufReader::new(file).read_line(&mut line).is_err() {
            return Answer::Absent;
        }
        let word = line.trim();
        if word.eq_ignore_ascii_case("y") || word.eq_ignore_ascii_case("yes") {
            Answer::Yes
        } else {
            Answer::No
        }
    }
}

trait ToolClient {
    fn tools(&self) -> impl std::future::Future<Output = Result<Value, String>> + Send;
    fn call(
        &self,
        name: &str,
        args: &Value,
    ) -> impl std::future::Future<Output = Result<Value, String>> + Send;
}

struct Live {
    gateway: Gateway,
}

impl ToolClient for Live {
    async fn tools(&self) -> Result<Value, String> {
        self.gateway.get("/api/tools").await
    }

    async fn call(&self, name: &str, args: &Value) -> Result<Value, String> {
        self.gateway
            .send(
                reqwest::Method::POST,
                &format!("/api/tools/{name}/call"),
                Some(serde_json::json!({"args": args, "actor": ACTOR})),
            )
            .await
    }
}

pub async fn main(argv: Vec<String>) -> i32 {
    let parsed = match parse(&argv, &mut std::io::stdin().lock()) {
        Ok(command) => command,
        Err(err) => {
            eprintln!("{err}");
            return 2;
        }
    };
    if matches!(parsed, Command::Help) {
        println!("{USAGE}");
        return 0;
    }
    let port = command_port(&parsed).unwrap_or_else(resolve_port);
    let live = Live { gateway: Gateway::at(port) };
    let mut out = std::io::stdout().lock();
    let mut err = std::io::stderr();
    dispatch(parsed, &RealConsole, &live, &mut out, &mut err).await
}

fn command_port(command: &Command) -> Option<u16> {
    match command {
        Command::Help => None,
        Command::List { port, .. } => *port,
        Command::Call(call) => call.port,
    }
}

async fn dispatch(
    command: Command,
    console: &impl Console,
    client: &impl ToolClient,
    out: &mut impl Write,
    err: &mut impl Write,
) -> i32 {
    match command {
        Command::Help => 0,
        Command::List { json, .. } => match client.tools().await {
            Ok(body) => render_list(&body, json, out, err),
            Err(message) => {
                let _ = writeln!(err, "{message}");
                1
            }
        },
        Command::Call(call) => call_one(call, console, client, out, err).await,
    }
}

fn render_list(body: &Value, json: bool, out: &mut impl Write, err: &mut impl Write) -> i32 {
    let Some(tools) = body.get("tools").and_then(Value::as_array) else {
        let _ = writeln!(err, "the gateway did not list its tools");
        return 1;
    };
    let rows: Vec<Value> = tools.iter().map(row_of).collect();
    if json {
        match serde_json::to_string(&rows) {
            Ok(text) => {
                let _ = writeln!(out, "{text}");
                0
            }
            Err(message) => {
                let _ = writeln!(err, "{message}");
                1
            }
        }
    } else {
        for row in &rows {
            let _ = writeln!(
                out,
                "{}\t{}\t{}\t{}\t{}",
                row["name"].as_str().unwrap_or(""),
                row["module"].as_str().unwrap_or(""),
                row["effect"].as_str().unwrap_or(""),
                if row["serving"].as_bool().unwrap_or(false) { "yes" } else { "no" },
                row["label"].as_str().unwrap_or(""),
            );
        }
        0
    }
}

fn row_of(tool: &Value) -> Value {
    serde_json::json!({
        "name": tool["name"].as_str().unwrap_or(""),
        "module": tool["module"].as_str().unwrap_or(""),
        "effect": tool["effect"].as_str().unwrap_or(""),
        "serving": tool["serving"].as_bool().unwrap_or(false),
        "label": tool["label"].as_str().unwrap_or(""),
    })
}

async fn call_one(
    call: Call,
    console: &impl Console,
    client: &impl ToolClient,
    out: &mut impl Write,
    err: &mut impl Write,
) -> i32 {
    let listed = match client.tools().await {
        Ok(body) => body,
        Err(message) => {
            let _ = writeln!(err, "{message}");
            return 1;
        }
    };
    let Some(effect) = effect_of(&listed, &call.name) else {
        let _ = writeln!(err, "no tool {}", call.name);
        return 2;
    };
    if effect == "secret" {
        let _ = writeln!(err, "a secret is requested through the assistant, which never takes the value");
        return 2;
    }
    if !covered(&effect, &call) {
        let args = serde_json::to_string(&call.args).unwrap_or_else(|_| "{}".to_string());
        let prompt = format!("{name} is {effect}.\n{args}\nproceed? [y/N] ", name = call.name);
        match console.ask(&prompt) {
            Answer::Yes => {}
            Answer::No => {
                let _ = writeln!(err, "refused");
                return 2;
            }
            Answer::Absent => {
                let _ = writeln!(
                    err,
                    "{name} needs a human ({effect}) and there is no console",
                    name = call.name
                );
                let _ = writeln!(err, "call: {name} {args}", name = call.name);
                return 3;
            }
        }
    }
    match client.call(&call.name, &call.args).await {
        Ok(answer) => {
            match serde_json::to_string(&answer) {
                Ok(text) => {
                    let _ = writeln!(out, "{text}");
                }
                Err(message) => {
                    let _ = writeln!(err, "{message}");
                    return 1;
                }
            }
            if answer.get("ok").and_then(Value::as_bool) == Some(true) { 0 } else { 1 }
        }
        Err(message) => {
            let _ = writeln!(err, "{message}");
            1
        }
    }
}

fn effect_of(body: &Value, name: &str) -> Option<String> {
    body.get("tools")?.as_array()?.iter().find_map(|tool| {
        (tool["name"].as_str() == Some(name)).then(|| tool["effect"].as_str().unwrap_or("").to_string())
    })
}

/// Read is always covered. The flags cover only the classes they name.
fn covered(effect: &str, call: &Call) -> bool {
    match effect {
        "read" => true,
        "operate" => call.yes_operate,
        "configure" => call.configure,
        "exec" => call.exec,
        _ => false,
    }
}

fn parse(argv: &[String], stdin: &mut dyn std::io::Read) -> Result<Command, String> {
    if argv.is_empty() || matches!(argv.first().map(String::as_str), Some("-h" | "--help" | "help")) {
        return Ok(Command::Help);
    }
    match argv[0].as_str() {
        "list" => parse_list(&argv[1..]),
        "call" => parse_call(&argv[1..], stdin),
        other => Err(format!("unknown command {other}\n{USAGE}")),
    }
}

fn parse_list(argv: &[String]) -> Result<Command, String> {
    let mut json = false;
    let mut port = None;
    let mut i = 0;
    while i < argv.len() {
        match argv[i].as_str() {
            "--json" => json = true,
            "-h" | "--help" => return Ok(Command::Help),
            "-p" | "--port" => {
                port = Some(port_after(argv, &mut i)?);
            }
            other => return Err(format!("unknown or misplaced: {other}\n{USAGE}")),
        }
        i += 1;
    }
    Ok(Command::List { json, port })
}

fn parse_call(argv: &[String], stdin: &mut dyn std::io::Read) -> Result<Command, String> {
    let mut name = None;
    let mut inline: Option<String> = None;
    let mut body_file: Option<String> = None;
    let mut port = None;
    let mut yes_operate = false;
    let mut configure = false;
    let mut exec = false;
    let mut i = 0;
    while i < argv.len() {
        let arg = argv[i].as_str();
        match arg {
            "-h" | "--help" => return Ok(Command::Help),
            "-p" | "--port" => port = Some(port_after(argv, &mut i)?),
            "--yes" => {
                i += 1;
                let Some(class) = argv.get(i).map(String::as_str) else {
                    return Err(format!("--yes needs operate\n{USAGE}"));
                };
                if class != "operate" {
                    return Err(format!("--yes covers operate only, not {class}\n{USAGE}"));
                }
                yes_operate = true;
            }
            "--allow" => {
                i += 1;
                let Some(list) = argv.get(i).map(String::as_str) else {
                    return Err(format!("--allow needs configure, exec, or both\n{USAGE}"));
                };
                if list.is_empty() {
                    return Err(format!("--allow needs configure, exec, or both\n{USAGE}"));
                }
                for class in list.split(',') {
                    match class.trim() {
                        "operate" => yes_operate = true,
                        "configure" => configure = true,
                        "exec" => exec = true,
                        other => {
                            return Err(format!("--allow does not cover {other}\n{USAGE}"));
                        }
                    }
                }
            }
            "--body-file" => {
                i += 1;
                let Some(spec) = argv.get(i).map(String::as_str) else {
                    return Err("--body-file needs a path, or - for stdin".into());
                };
                if body_file.is_some() {
                    return Err("--body-file was given twice".into());
                }
                body_file = Some(spec.to_string());
            }
            other if other.starts_with('-') => {
                return Err(format!("unknown option {other}\n{USAGE}"));
            }
            other => {
                if name.is_none() {
                    if !valid_name(other) {
                        return Err(format!("not a tool name: {other}\n{USAGE}"));
                    }
                    name = Some(other.to_string());
                } else if inline.is_none() {
                    inline = Some(other.to_string());
                } else {
                    return Err(format!("unexpected argument {other}\n{USAGE}"));
                }
            }
        }
        i += 1;
    }
    let Some(name) = name else {
        return Err(USAGE.into());
    };
    if inline.is_some() && body_file.is_some() {
        return Err("pass the arguments as JSON or --body-file, not both".into());
    }
    let text = if let Some(spec) = body_file.as_deref() {
        let raw = read_path_or_stdin(spec, stdin)?;
        let from = if spec == "-" { "stdin" } else { spec };
        Some(decode_text(&raw).ok_or_else(|| format!("{from} is not UTF-8 text"))?)
    } else {
        inline
    };
    let args = match text {
        None => serde_json::json!({}),
        Some(text) => serde_json::from_str::<Value>(&text).map_err(|err| format!("the arguments are not JSON: {err}"))?,
    };
    if !args.is_object() {
        return Err("the arguments must be a JSON object".into());
    }
    Ok(Command::Call(Call { name, args, port, yes_operate, configure, exec }))
}

fn port_after(argv: &[String], i: &mut usize) -> Result<u16, String> {
    *i += 1;
    let Some(text) = argv.get(*i) else {
        return Err("--port needs a number between 1 and 65535".into());
    };
    match text.parse::<u16>() {
        Ok(port) if port > 0 => Ok(port),
        _ => Err("--port needs a number between 1 and 65535".into()),
    }
}

fn valid_name(name: &str) -> bool {
    let mut chars = name.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_lowercase())
        && name.len() <= 64
        && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use serde_json::{json, Value};

    use super::{dispatch, parse, Answer, Call, Command, Console, ToolClient, USAGE};

    struct Script {
        terminal: bool,
        yes: bool,
        seen: Mutex<String>,
    }

    impl Console for Script {
        fn ask(&self, prompt: &str) -> Answer {
            *self.seen.lock().unwrap_or_else(|e| e.into_inner()) = prompt.to_string();
            if !self.terminal {
                Answer::Absent
            } else if self.yes {
                Answer::Yes
            } else {
                Answer::No
            }
        }
    }

    struct Fake {
        effect: &'static str,
        called: Mutex<Option<Value>>,
    }

    impl ToolClient for Fake {
        async fn tools(&self) -> Result<Value, String> {
            Ok(json!({"tools": [{
                "name": "demo_stop",
                "module": "demo",
                "effect": self.effect,
                "serving": true,
                "label": "Stop",
            }]}))
        }

        async fn call(&self, name: &str, args: &Value) -> Result<Value, String> {
            *self.called.lock().unwrap_or_else(|e| e.into_inner()) = Some(json!({"name": name, "args": args}));
            Ok(json!({"ok": true, "result": {}}))
        }
    }

    fn argv(words: &[&str]) -> Vec<String> {
        words.iter().map(|w| (*w).to_string()).collect()
    }

    fn call_of(command: Command) -> Call {
        match command {
            Command::Call(call) => call,
            Command::Help | Command::List { .. } => panic!("expected a call"),
        }
    }

    async fn run(effect: &'static str, words: &[&str], terminal: bool, yes: bool) -> (i32, String, String, Option<Value>, String) {
        let parsed = parse(&argv(words), &mut std::io::empty()).expect("parses");
        let call = call_of(parsed);
        let console = Script { terminal, yes, seen: Mutex::new(String::new()) };
        let client = Fake { effect, called: Mutex::new(None) };
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = dispatch(Command::Call(call), &console, &client, &mut out, &mut err).await;
        let called = client.called.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let seen = console.seen.lock().unwrap_or_else(|e| e.into_inner()).clone();
        (
            code,
            String::from_utf8(out).unwrap_or_default(),
            String::from_utf8(err).unwrap_or_default(),
            called,
            seen,
        )
    }

    #[tokio::test]
    async fn tool_call_asks_on_the_console_and_refuses_without_one() {
        let (code, out, err, called, _) = run("operate", &["call", "demo_stop", "{\"id\":\"mcp\"}"], false, false).await;
        assert_eq!(code, 3, "{err}");
        assert!(out.is_empty(), "{out}");
        assert!(called.is_none(), "{called:?}");
        assert!(err.contains("call: demo_stop {\"id\":\"mcp\"}"), "{err}");
        assert!(err.contains("no console"), "{err}");

        let (code, out, err, called, seen) = run("operate", &["call", "demo_stop", "{\"id\":\"mcp\"}"], true, false).await;
        assert_eq!(code, 2, "{err}");
        assert!(out.is_empty(), "{out}");
        assert!(called.is_none(), "{called:?}");
        assert!(seen.contains("[y/N]"), "{seen}");
        assert!(seen.contains("{\"id\":\"mcp\"}"), "{seen}");
        assert!(err.contains("refused"), "{err}");

        let (code, out, _, called, seen) = run("operate", &["call", "demo_stop", "{\"id\":\"mcp\"}"], true, true).await;
        assert_eq!(code, 0, "{out}");
        assert!(seen.contains("[y/N]"), "{seen}");
        assert!(called.is_some(), "a yes reaches the gateway");
        assert!(out.contains("\"ok\":true"), "{out}");

        let (code, _, _, called, seen) = run("operate", &["call", "demo_stop", "--yes", "operate"], false, false).await;
        assert_eq!(code, 0);
        assert!(seen.is_empty(), "a covered class does not ask");
        assert!(called.is_some());

        let (code, _, err, called, _) = run("configure", &["call", "demo_stop", "--yes", "operate"], false, false).await;
        assert_eq!(code, 3, "{err}");
        assert!(called.is_none(), "--yes operate does not cover configure");
        assert!(err.contains("call: demo_stop"), "{err}");

        let (code, _, err, called, _) = run("exec", &["call", "demo_stop", "--allow", "configure"], false, false).await;
        assert_eq!(code, 3, "{err}");
        assert!(called.is_none(), "--allow configure does not cover exec");

        let (code, _, _, called, seen) = run("exec", &["call", "demo_stop", "--allow", "configure,exec"], false, false).await;
        assert_eq!(code, 0);
        assert!(seen.is_empty(), "{seen}");
        assert!(called.is_some());

        let (code, _, _, called, seen) = run("read", &["call", "demo_stop"], false, false).await;
        assert_eq!(code, 0);
        assert!(seen.is_empty(), "a read never asks");
        assert_eq!(called.unwrap()["args"], json!({}));

        let refused = parse(&argv(&["call", "demo_stop", "--yes", "exec"]), &mut std::io::empty());
        let message = refused.expect_err("yes is operate only");
        assert!(message.contains("operate only"), "{message}");
        assert!(USAGE.contains("exit 3") || USAGE.contains("3:"));
    }
}
