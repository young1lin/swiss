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

//! Reading a plan written in Markdown into a task's steps (SPEC §progress.plan).
//!
//! Agents already write their plan down before long work. `swiss progress start --plan F`
//! reads that file instead of asking for the steps again:
//!
//! - the title is the first `#` heading (else the first heading of any level);
//! - the goal is the prose between the title and the first list or heading;
//! - the steps are the list items under a heading named Steps, Plan, Tasks, Todo (or 步骤,
//!   计划, 任务); without one, every checkbox item in the file; without any, the first
//!   numbered list;
//! - indentation preserves every level of the plan's parent-child tree;
//! - `[x]` marks a step done and `[-]` or `[~]` skipped; `[ ]` and a bare item are to do.
//!
//! Fenced code never supplies steps; indented code and continuation prose stay in step notes.

use super::store::NewStep;

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Plan {
    pub title: Option<String>,
    pub goal: String,
    pub steps: Vec<NewStep>,
}

/// The longest step title a plan line keeps; the store's own limit is above it.
const TITLE_KEEP: usize = 240;

#[derive(Debug)]
struct Item {
    indent: usize,
    number: Option<String>,
    ordered: bool,
    /// `-`, `*`, `+`, `.` or `)`: a new marker at the top indent starts a new list.
    marker: char,
    checkbox: bool,
    state: Option<&'static str>,
    text: String,
    note: String,
    /// Remove the list's content indent, preserving relative Markdown indentation.
    content_indent: usize,
    /// Index of the heading section the item sits in (0 = before any heading).
    section: usize,
    /// Which run of consecutive list lines the item belongs to.
    block: usize,
}

pub fn parse(text: &str) -> Plan {
    let mut title: Option<String> = None;
    let mut first_heading: Option<String> = None;
    let mut goal: Vec<String> = Vec::new();
    let mut goal_open = true;
    let mut items: Vec<Item> = Vec::new();
    let mut step_sections: Vec<usize> = Vec::new();
    let mut section = 0usize;
    let mut block = 0usize;
    let mut in_list = false;
    let mut top_marker: Option<char> = None;
    let mut fence: Option<(char, usize)> = None;
    let mut fence_note = None;
    let mut prose_owner = None;

    for raw in text.lines() {
        let line = raw.trim_end();
        let trimmed = line.trim_start();
        if let Some((open, length)) = fence {
            if let Some(owner) = fence_note { append_note_at(&mut items, owner, line); }
            // CommonMark: only a run of the same character, at least as long and with nothing
            // after it, closes the block, so a ```` fence may quote ``` and list lines verbatim.
            if fence_of(trimmed).is_some_and(|(c, n)| c == open && n >= length && trimmed[n..].trim().is_empty()) {
                fence = None;
                fence_note = None;
            }
            continue;
        }
        if let Some(opened) = fence_of(trimmed) {
            fence_note = if in_list && indented(line) { note_owner(&items, line, prose_owner) } else { None };
            prose_owner = fence_note;
            if let Some(owner) = fence_note { append_note_at(&mut items, owner, line); }
            fence = Some(opened);
            goal_open = goal_open && goal.is_empty();
            continue;
        }
        if in_list && indented(line) && heading_of(trimmed).is_some() {
            append_note(&mut items, line, &mut prose_owner);
            continue;
        }
        if let Some((level, heading)) = heading_of(trimmed) {
            section += 1;
            in_list = false;
            prose_owner = None;
            if first_heading.is_none() {
                first_heading = Some(heading.clone());
            }
            if level == 1 && title.is_none() {
                title = Some(heading.clone());
                goal_open = true;
                goal.clear();
            } else {
                goal_open = false;
            }
            if is_steps_heading(&heading) {
                step_sections.push(section);
            }
            continue;
        }
        if let Some(item) = item_of(line) {
            // A blank line does not end a list, but a top-level item with another marker does
            // (CommonMark: `1.` after `-`, or `1)` after `1.`, is a new list).
            let new_kind = item.indent == 0 && top_marker.is_some_and(|m| m != item.marker);
            if !in_list || new_kind {
                block += 1;
                in_list = true;
                top_marker = None;
            }
            if item.indent == 0 {
                top_marker = Some(item.marker);
            }
            goal_open = false;
            items.push(Item { section, block, ..item });
            prose_owner = Some(items.len() - 1);
            continue;
        }
        if trimmed.is_empty() {
            if in_list { append_note(&mut items, "", &mut prose_owner); }
            // A blank line inside a list does not end it; one before prose does (below).
            if goal_open && !goal.is_empty() && goal.last().is_some_and(|l| !l.is_empty()) {
                goal.push(String::new());
            }
            continue;
        }
        if in_list && indented(line) {
            // Explanations are Markdown notes, not ever longer task titles.
            append_note(&mut items, line, &mut prose_owner);
            continue;
        }
        in_list = false;
        prose_owner = None;
        if goal_open {
            goal.push(trimmed.to_string());
        }
    }

    let chosen: Vec<&Item> = if !step_sections.is_empty() {
        items.iter().filter(|i| step_sections.contains(&i.section)).collect()
    } else if items.iter().any(|i| i.checkbox) {
        items.iter().filter(|i| i.checkbox).collect()
    } else {
        let first = items.iter().find(|i| i.ordered && i.indent == 0).map(|i| i.block);
        items.iter().filter(|i| Some(i.block) == first).collect()
    };

    Plan {
        title: title.or(first_heading),
        goal: goal.join("\n").trim().to_string(),
        steps: nest(&chosen),
    }
}

/// Explicit outline prefixes choose their parent; indentation supplies it for other items.
fn nest(items: &[&Item]) -> Vec<NewStep> {
    let mut out: Vec<NewStep> = Vec::new();
    let mut path: Vec<(usize, usize, Option<String>)> = Vec::new();
    let mut block = None;
    let mut kept = 0;
    // One beyond the task limit lets the store refuse an oversized plan without building an
    // arbitrarily deep tree from an untrusted file before that validation can run.
    for item in items {
        let step = NewStep { title: clean(&item.text), note: item.note.trim().to_string(), state: item.state.map(str::to_string), steps: Vec::new() };
        if step.title.is_empty() {
            continue;
        }
        if block != Some(item.block) {
            path.clear();
            block = Some(item.block);
        }
        let parent = item.number.as_deref().and_then(|n| n.rsplit_once('.')).map(|(p, _)| p);
        let explicit = parent.and_then(|p| path.iter().rposition(|(_, _, n)| n.as_deref() == Some(p)));
        if let Some(index) = explicit {
            path.truncate(index + 1);
        } else {
            while path.last().is_some_and(|(indent, _, _)| *indent >= item.indent) { path.pop(); }
        }
        let mut siblings = &mut out;
        for (_, index, _) in &path {
            siblings = &mut siblings[*index].steps;
        }
        let index = siblings.len();
        siblings.push(step);
        path.push((item.indent, index, item.number.clone()));
        kept += 1;
        if kept > super::store::STEPS_MAX { break; }
    }
    out
}

fn heading_of(line: &str) -> Option<(usize, String)> {
    let level = line.chars().take_while(|c| *c == '#').count();
    if level == 0 || level > 6 {
        return None;
    }
    let rest = &line[level..];
    if !rest.is_empty() && !rest.starts_with(' ') {
        return None;
    }
    let text = rest.trim().trim_end_matches('#').trim();
    Some((level, clean(text)))
}

fn is_steps_heading(heading: &str) -> bool {
    let h = heading.trim().to_lowercase();
    let h = h.trim_start_matches(|c: char| c.is_ascii_digit() || c == '.' || c == ' ');
    ["steps", "plan", "tasks", "todo", "implementation plan", "步骤", "计划", "任务", "实施步骤", "执行计划"]
        .iter()
        .any(|w| h == *w || h.starts_with(&format!("{w} ")) || h.starts_with(&format!("{w}:")) || h.starts_with(&format!("{w}：")))
}

/// `- [x] text`, `* text`, `1. text`, `2) text` with its indent; `None` for any other line.
fn item_of(line: &str) -> Option<Item> {
    let mut indent = cols(line);
    let t = line.trim_start();
    let (ordered, marker, rest, number) = if let Some(r) = t.strip_prefix("- ").or_else(|| t.strip_prefix("* ")).or_else(|| t.strip_prefix("+ ")) {
        (false, t.chars().next().unwrap_or('-'), r, None)
    } else {
        let end = t.find(char::is_whitespace)?;
        let number = t[..end].trim_end_matches(['.', ')']);
        let parts: Vec<&str> = number.split('.').collect();
        if parts.iter().any(|p| p.is_empty() || p.len() > 3 || !p.bytes().all(|b| b.is_ascii_digit())) { return None; }
        if parts.len() == 1 && !t[..end].ends_with(['.', ')']) { return None; }
        indent = indent.max(parts.len().saturating_sub(1) * 3);
        (true, if t[..end].ends_with(')') { ')' } else { '.' }, &t[end..], Some(number.to_string()))
    };
    let rest = rest.trim_start();
    let (checkbox, state, text) = match rest.get(..3) {
        Some("[ ]") => (true, None, &rest[3..]),
        Some("[x]") | Some("[X]") => (true, Some("done"), &rest[3..]),
        Some("[-]") | Some("[~]") => (true, Some("skipped"), &rest[3..]),
        _ => (false, None, rest),
    };
    // In columns, like `indent`, so a tab-indented continuation line finds its owner. Content
    // starts after the marker: a `[ ]` box is part of it, as in a GFM task list item.
    let content_indent = cols(line) + (t.len() - rest.len());
    Some(Item { indent, number, ordered, marker, checkbox, state, text: text.trim().to_string(), note: String::new(), content_indent, section: 0, block: 0 })
}

fn note_owner(items: &[Item], line: &str, from: Option<usize>) -> Option<usize> {
    let last = from.or_else(|| items.len().checked_sub(1))?;
    if line.trim().is_empty() { return Some(last); }
    let spaces = cols(line);
    let mut owner = last;
    loop {
        let item = &items[owner];
        if item.content_indent <= spaces { return Some(owner); }
        let prefix = item.number.as_deref().and_then(|n| n.rsplit_once('.')).map(|(p, _)| p);
        let parent = prefix.and_then(|p| items[..owner].iter().rposition(|i| i.block == item.block && i.number.as_deref() == Some(p)))
            .or_else(|| items[..owner].iter().rposition(|i| i.block == item.block && i.indent < item.indent));
        match parent {
            Some(index) => owner = index,
            // Tolerate a short continuation indent, but never borrow an earlier sibling.
            None => return Some(last),
        }
    }
}

fn append_note(items: &mut [Item], line: &str, current: &mut Option<usize>) {
    if let Some(owner) = note_owner(items, line, *current) {
        *current = Some(owner);
        append_note_at(items, owner, line);
    }
}

fn append_note_at(items: &mut [Item], owner: usize, line: &str) {
    if let Some(last) = items.get_mut(owner) {
        last.note.push_str(&strip_cols(line, last.content_indent));
        last.note.push('\n');
    }
}

/// A line indented by a space or a tab: inside a list, it continues the item above.
fn indented(line: &str) -> bool {
    line.starts_with([' ', '\t'])
}

/// The leading indentation in columns, with tab stops of 4 as CommonMark counts them.
fn cols(line: &str) -> usize {
    let mut col = 0;
    for c in line.chars() {
        match c {
            ' ' => col += 1,
            '\t' => col += 4 - col % 4,
            _ => break,
        }
    }
    col
}

/// `line` without up to `n` columns of leading indentation. A tab that straddles column `n`
/// leaves its remaining columns as spaces, so the note keeps the line's relative indent.
fn strip_cols(line: &str, n: usize) -> String {
    let mut col = 0;
    for (i, c) in line.char_indices() {
        if col >= n {
            return line[i..].to_string();
        }
        match c {
            ' ' => col += 1,
            '\t' => {
                let next = col + 4 - col % 4;
                if next > n {
                    return format!("{}{}", " ".repeat(next - n), &line[i + 1..]);
                }
                col = next;
            }
            _ => return line[i..].to_string(),
        }
    }
    String::new()
}

/// The fence character and run length when a trimmed line starts with three or more
/// backticks or tildes.
fn fence_of(trimmed: &str) -> Option<(char, usize)> {
    let c = trimmed.chars().next().filter(|c| *c == '`' || *c == '~')?;
    let n = trimmed.chars().take_while(|x| *x == c).count();
    (n >= 3).then_some((c, n))
}

/// A plan line as a step title: emphasis and code marks dropped, links kept as their text,
/// whitespace folded, and clipped at a character boundary.
fn clean(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '*' | '`' => {}
            '_' if out.ends_with(' ') || out.is_empty() || chars.peek().is_some_and(|n| *n == ' ' || *n == '_') => {}
            '[' => {
                // [text](url) -> text
                let mut label = String::new();
                let mut closed = false;
                for n in chars.by_ref() {
                    if n == ']' {
                        closed = true;
                        break;
                    }
                    label.push(n);
                }
                out.push_str(&label);
                if closed && chars.peek() == Some(&'(') {
                    for n in chars.by_ref() {
                        if n == ')' {
                            break;
                        }
                    }
                }
            }
            _ => out.push(c),
        }
    }
    let folded = out.split_whitespace().collect::<Vec<_>>().join(" ");
    if folded.len() <= TITLE_KEEP {
        return folded;
    }
    let mut cut = TITLE_KEEP;
    while !folded.is_char_boundary(cut) {
        cut -= 1;
    }
    format!("{}…", folded[..cut].trim_end())
}
