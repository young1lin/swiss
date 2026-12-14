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

//! A task as one Markdown handoff (SPEC §progress.handoff): what the next agent reads to pick
//! the work up, and what `swiss progress export` and the page's Export write.
//!
//! It says what is finished and what it produced, where the work is and what holds it up, what
//! comes next and what to watch out for, which documents to read (and which moved since they
//! were kept), and the newest reports. It never guesses: an estimate is quoted with who gave it
//! and when, and a task that has not reported for a while says so.

use std::path::Path;

use chrono::{Local, TimeZone};
use super::store::{current_step, Detail, Step, QUIET_MS};
use crate::memory_preview::git;

/// How many reports the handoff quotes, newest first.
const REPORTS_QUOTED: usize = 8;

fn mark(state: &str) -> &'static str {
    match state {
        "done" => "[x]",
        "active" => "◐ active",
        "blocked" => "⊖ blocked",
        "skipped" => "⊘ skipped",
        _ => "[ ]",
    }
}

/// Older imported outlines kept their number in the title as well as the id.
fn title(s: &Step) -> &str {
    s.title.strip_prefix(&format!("{} ", s.id)).unwrap_or(&s.title)
}

fn when(ms: i64) -> String {
    match Local.timestamp_millis_opt(ms).single() {
        Some(t) => t.format("%Y-%m-%d %H:%M").to_string(),
        None => "?".into(),
    }
}

/// 42 s, 12 min, 3 h 05 min, 2 d.
pub fn ago(ms: i64) -> String {
    let secs = (ms / 1000).max(0);
    match secs {
        0..=59 => format!("{secs} s"),
        60..=3599 => format!("{} min", secs / 60),
        3600..=86_399 => format!("{} h {:02} min", secs / 3600, (secs % 3600) / 60),
        _ => format!("{} d", secs / 86_400),
    }
}

fn step_line(s: &Step) -> String {
    let indent = "  ".repeat(s.id.matches('.').count());
    let mut line = format!("{indent}- {} {} {}", mark(&s.state), s.id, title(s));
    match s.state.as_str() {
        "blocked" if !s.blocker.is_empty() => line.push_str(&format!(" - held up: {}", s.blocker)),
        "active" if !s.now.is_empty() => line.push_str(&format!(" - now: {}", s.now)),
        _ if !s.result.is_empty() => line.push_str(&format!(" - {}", s.result)),
        _ => {}
    }
    if !s.commits.is_empty() {
        line.push_str(&format!(" ({})", s.commits.join(", ")));
    }
    line
}

/// One report as a line: who, when, and what moved.
fn report_line(r: &super::store::Report) -> String {
    let b = &r.body;
    let mut parts: Vec<String> = Vec::new();
    match r.kind.as_str() {
        "start" => parts.push(format!("started with {} steps", b["steps"].as_u64().unwrap_or(0))),
        "resume" => parts.push(format!("took over from {}", b["fromAgent"].as_str().filter(|a| !a.is_empty()).unwrap_or("nobody"))),
        "image" => {
            let img = &b["image"];
            let mut kept = format!("screenshot for {}", img["step"].as_str().unwrap_or("?"));
            if let Some(caption) = img["caption"].as_str().filter(|c| !c.is_empty()) {
                kept.push_str(&format!(" ({caption})"));
            }
            parts.push(kept);
        }
        "image-removed" => {
            let img = &b["imageRemoved"];
            let mut gone = format!("removed screenshot for {}", img["step"].as_str().unwrap_or("?"));
            if let Some(caption) = img["caption"].as_str().filter(|c| !c.is_empty()) {
                gone.push_str(&format!(" ({caption})"));
            }
            parts.push(gone);
        }
        _ => {}
    }
    for c in b["changes"].as_array().into_iter().flatten() {
        let mut moved = format!("{} {} -> {}", c["step"].as_str().unwrap_or("?"), c["from"].as_str().unwrap_or("?"), c["to"].as_str().unwrap_or("?"));
        if c["to"] == "blocked" {
            if let Some(why) = c["blocker"].as_str().filter(|w| !w.is_empty()) {
                moved.push_str(&format!(" ({why})"));
            }
        }
        parts.push(moved);
    }
    for a in b["added"].as_array().into_iter().flatten() {
        parts.push(format!("added {} {}", a["step"].as_str().unwrap_or("?"), a["title"].as_str().unwrap_or("")));
    }
    if let Some(t) = b["taskState"].as_object() {
        parts.push(format!("task {} -> {}", t["from"].as_str().unwrap_or("?"), t["to"].as_str().unwrap_or("?")));
    }
    for key in ["now", "next", "blocker", "eta"] {
        if let Some(text) = b[key].as_str() {
            parts.push(format!("{key}: {text}"));
        }
    }
    let who = if r.agent.is_empty() { "?" } else { &r.agent };
    format!("- {} {who}: {}", when(r.at), if parts.is_empty() { "reported".into() } else { parts.join("; ") })
}

/// How much of git's status listing one handoff reads; a longer listing counts as "at least".
const STATUS_CAP: usize = 1024 * 1024;

/// What git says about the task's checkout now. It is read when the handoff is built and never
/// stored: a reader needs the checkout as it is at that moment, not as the last report left it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum CheckoutNow {
    /// Not read on this path: the task names no checkout, or the detail was read without a handoff.
    #[default]
    NotRead,
    /// The named path is not a readable git checkout here: it is missing, not a repository, or git did not answer.
    Unreadable,
    /// git's own account of the checkout.
    Read(Live),
}

/// A checkout's HEAD, branch and changed files, as `git status --porcelain=v2 --branch` gives them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Live {
    /// The short hash HEAD names; `None` before the first commit.
    pub head: Option<String>,
    /// The branch HEAD is on; `None` when HEAD is detached.
    pub branch: Option<String>,
    /// Changed, renamed and untracked files.
    pub dirty: usize,
    /// The listing was cut at [STATUS_CAP], so `dirty` is a lower bound.
    pub capped: bool,
}

/// Read git's status for a checkout through the preview's read-only runner (10 s timeout, no
/// external diff). An empty checkout means none was named, so there is nothing to read.
pub async fn read_checkout(checkout: &str) -> CheckoutNow {
    if checkout.trim().is_empty() {
        return CheckoutNow::NotRead;
    }
    match git(Path::new(checkout), &["status", "--porcelain=v2", "--branch"], STATUS_CAP).await {
        Ok(out) => CheckoutNow::Read(parse_status(&out.text(), out.truncated)),
        Err(_) => CheckoutNow::Unreadable,
    }
}

/// The header lines of `git status --porcelain=v2 --branch`: `# branch.oid` names HEAD and
/// `# branch.head` names the branch. Every other non-empty line is one changed or untracked path.
fn parse_status(porcelain: &str, capped: bool) -> Live {
    let mut live = Live { head: None, branch: None, dirty: 0, capped };
    for line in porcelain.lines() {
        if let Some(oid) = line.strip_prefix("# branch.oid ") {
            live.head = (oid != "(initial)").then(|| oid.chars().take(7).collect());
        } else if let Some(name) = line.strip_prefix("# branch.head ") {
            live.branch = (name != "(detached)").then(|| name.to_string());
        } else if !line.is_empty() && !line.starts_with('#') {
            live.dirty += 1;
        }
    }
    live
}

/// The checkout lines of the header: what git reads now, and what that says about the record.
/// Empty when nothing was read.
fn checkout_lines(recorded_branch: &str, now: &CheckoutNow) -> Vec<String> {
    let live = match now {
        CheckoutNow::NotRead => return Vec::new(),
        CheckoutNow::Unreadable => {
            return vec!["Checkout now: not readable here (the path is missing or not a git checkout, or git did not answer).".to_string()];
        }
        CheckoutNow::Read(live) => live,
    };
    let place = match (&live.branch, &live.head) {
        (Some(branch), Some(head)) => format!("on `{branch}` at {head}"),
        (Some(branch), None) => format!("on `{branch}`, with no commit yet"),
        (None, Some(head)) => format!("detached at {head}"),
        (None, None) => "with no commit yet".to_string(),
    };
    let files = match (live.dirty, live.capped) {
        (0, false) => "clean".to_string(),
        (n, false) => format!("{n} uncommitted or untracked {}", if n == 1 { "file" } else { "files" }),
        (n, true) => format!("at least {n} uncommitted or untracked files"),
    };
    let mut lines = vec![format!("Checkout now: {place}, {files}")];
    let recorded = recorded_branch.trim();
    if !recorded.is_empty() && live.branch.as_deref() != Some(recorded) {
        let actual = match &live.branch {
            Some(branch) => format!("on `{branch}`"),
            None => "detached".to_string(),
        };
        lines.push(format!(
            "> The task records branch `{recorded}`, but the checkout is {actual}. Confirm which branch holds the work before you change anything."
        ));
    }
    if live.dirty > 0 || live.capped {
        lines.push(format!("> The checkout has {files}, which this record does not cover. Read `git status` before you change anything."));
    }
    lines
}

pub fn render(d: &Detail, now: i64) -> String {
    let t = &d.task;
    let top: Vec<&Step> = d.steps.iter().filter(|s| s.parent.is_none()).collect();
    let done = top.iter().filter(|s| s.state == "done" || s.state == "skipped").count();
    let quiet = t.state == "active" && now - t.reported_at > QUIET_MS;
    let mut out = String::new();
    let mut line = |s: &str| {
        out.push_str(s);
        out.push('\n');
    };

    line(&format!("# {}", t.title));
    line("");
    line(&format!(
        "{} · {} · {} · {}",
        t.project.name,
        if quiet { "quiet" } else { t.state.as_str() },
        if top.is_empty() { "no execution steps reported".into() } else { format!("{done} of {} steps finished", top.len()) },
        t.id
    ));
    let mut place = Vec::new();
    if !t.checkout.is_empty() {
        place.push(format!("checkout {}", t.checkout));
    }
    if !t.branch.is_empty() {
        place.push(format!("branch {}", t.branch));
    }
    if !t.agent.is_empty() {
        place.push(format!("last agent {}", t.agent));
    }
    place.push(format!("last report {} ({} ago)", when(t.reported_at), ago(now - t.reported_at)));
    line(&place.join(" · "));
    for checkout_line in checkout_lines(&t.branch, &d.checkout_now) {
        line("");
        line(&checkout_line);
    }
    if quiet {
        line("");
        line(&format!("> No report for {}: the work may have stopped. Check before you assume it is still running.", ago(now - t.reported_at)));
    }

    if !t.goal.is_empty() {
        line("");
        line("## Goal");
        line("");
        line(&t.goal);
    }

    line("");
    line("## Where it is");
    line("");
    match current_step(&d.steps) {
        Some(s) if s.state == "blocked" => line(&format!("Held up at {} {}: {}", s.id, title(s), s.blocker)),
        Some(s) if s.state == "active" => {
            line(&format!("Under way: {} {}{}", s.id, title(s), if s.now.is_empty() { String::new() } else { format!(" - {}", s.now) }))
        }
        Some(s) => line(&format!("Next up: {} {}", s.id, title(s))),
        None if d.steps.is_empty() => line("No execution steps reported yet. Read the plan and latest reports before proceeding."),
        None => line("Every step is finished."),
    }
    if !t.next.is_empty() {
        line("");
        line(&format!("Next: {}", t.next));
    }
    if !t.caution.is_empty() {
        line("");
        line(&format!("Watch out: {}", t.caution));
    }
    if let Some(eta) = &t.eta {
        line("");
        line(&format!("Estimate: {} (said by {} at {})", eta.text, if eta.agent.is_empty() { "?" } else { &eta.agent }, when(eta.at)));
    }

    line("");
    line("## Steps");
    line("");
    if d.steps.is_empty() {
        line("No execution outline yet; saved planning documents are listed below when present.");
    }
    for s in &d.steps {
        line(&step_line(s));
    }

    if !d.docs.is_empty() {
        line("");
        line("## Documents");
        line("");
        line("Paths are relative to the checkout above unless already absolute. Saved text is available in the full handoff even when the checkout is missing.");
        line("");
        for doc in &d.docs {
            let moved = match doc.changed {
                Some(true) => " - changed since it was kept: read the file, then the kept copy",
                None => " - the file is not readable here; the kept copy is on the task page",
                Some(false) => "",
            };
            let title = if doc.title.is_empty() { String::new() } else { format!(" ({})", doc.title) };
            line(&format!("- {}: {}{title}{moved}", doc.role, doc.path));
        }
    }

    if !d.images.is_empty() {
        line("");
        line("## Screenshots");
        line("");
        line("Copies Swiss keeps of the captures agents reported; open one to see what its step showed.");
        line("");
        for img in &d.images {
            let step = d.steps.iter().find(|s| s.id == img.step).map(title).unwrap_or("");
            let caption = if img.caption.is_empty() { String::new() } else { format!(" - {}", img.caption) };
            line(&format!("- {} {step}: {}{caption}", img.step, img.path));
        }
    }

    let notes: Vec<&Step> = d.steps.iter().filter(|s| !s.note.is_empty()).collect();
    if !notes.is_empty() {
        line("");
        line("## Step notes");
        for s in notes {
            line("");
            line(&format!("### {} {}", s.id, title(s)));
            line("");
            line(&s.note);
        }
    }

    if !d.reports.is_empty() {
        line("");
        line("## Newest reports");
        line("");
        for r in d.reports.iter().take(REPORTS_QUOTED) {
            line(&report_line(r));
        }
        let more = d.reports_total as usize - d.reports.len().min(REPORTS_QUOTED);
        if more > 0 {
            line(&format!("- ... {more} older on the task page"));
        }
    }
    out
}

