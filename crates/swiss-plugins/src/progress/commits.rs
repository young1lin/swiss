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

//! A commit a step reported, shown as what it changed (SPEC §progress.commits).
//!
//! A step records short hashes. Where the commit is now is not fixed: it may sit on a branch
//! another worktree has checked out, be merged into the main line, or be gone after a rebase or
//! a squash merge, and the checkout that made it may have been removed. So the lookup asks each
//! place the task's project was worked in, the task's own checkout first: every worktree of a
//! repository shares its objects, so any of them can show a commit made in another. When git
//! has it, the answer says which branches hold it and whether the checkout's HEAD does. When
//! none has it, the copy kept at report time answers, with commits that share its subject (a
//! rebase or squash keeps the subject) offered in its place.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::memory_preview::{self, git};

/// How many branches an answer names.
const BRANCHES_SHOWN: usize = 12;
/// Branch, worktree and log listings.
const LIST_MAX: usize = 64 * 1024;

/// A step's commit token as git may look it up: 4 to 64 hex digits.
pub fn rev_ok(rev: &str) -> bool {
    memory_preview::revision(rev).is_ok()
}

/// Where the commit was found and how it sits there.
pub struct Found {
    pub checkout: PathBuf,
    pub detail: Value,
    pub placement: Value,
}

/// The first place, in order, whose git knows `rev`. A place that is not there, or not a git
/// checkout, is passed over; the second value lists each one and whether it was there.
pub async fn find(places: &[String], rev: &str) -> (Option<Found>, Vec<Value>) {
    let mut searched = Vec::new();
    for place in places {
        let dir = PathBuf::from(place);
        let present = tokio::fs::metadata(&dir).await.is_ok_and(|m| m.is_dir());
        searched.push(json!({ "path": place, "present": present }));
        if !present {
            continue;
        }
        if let Ok(detail) = memory_preview::commit(&dir, rev, None).await {
            let hash = detail.commit.hash.clone();
            let placement = placement(&dir, &hash).await;
            let detail = serde_json::to_value(&detail).unwrap_or(Value::Null);
            return (Some(Found { checkout: dir, detail, placement }), searched);
        }
    }
    (None, searched)
}

/// Which branches hold the commit (with the worktree each is checked out in), the checkout's
/// own branch, and whether its HEAD holds the commit.
async fn placement(dir: &Path, hash: &str) -> Value {
    let head = git(dir, &["rev-parse", "--abbrev-ref", "HEAD"], 1024).await.map(|o| o.text().trim().to_string()).unwrap_or_default();
    let in_head = git(dir, &["merge-base", "--is-ancestor", hash, "HEAD"], 1024).await.is_ok();
    let worktrees = git(dir, &["worktree", "list", "--porcelain"], LIST_MAX).await.map(|o| worktree_branches(&o.text())).unwrap_or_default();
    let listed = git(dir, &["branch", "--all", "--contains", hash, "--format=%(refname:short)"], LIST_MAX).await.map(|o| o.text()).unwrap_or_default();
    let names: Vec<&str> = listed.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('(') && !l.ends_with("/HEAD")).collect();
    let branches: Vec<Value> = names
        .iter()
        .take(BRANCHES_SHOWN)
        .map(|name| {
            let worktree = worktrees.iter().find(|(b, _)| b == name).map(|(_, path)| path.clone());
            json!({ "name": name, "worktree": worktree })
        })
        .collect();
    json!({ "head": head, "inHead": in_head, "branches": branches, "branchesTotal": names.len() })
}

/// `git worktree list --porcelain` as (branch, path) pairs; a detached worktree names none.
fn worktree_branches(porcelain: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut path = String::new();
    for line in porcelain.lines() {
        if let Some(p) = line.strip_prefix("worktree ") {
            path = p.to_string();
        } else if let Some(b) = line.strip_prefix("branch ") {
            out.push((b.strip_prefix("refs/heads/").unwrap_or(b).to_string(), path.clone()));
        }
    }
    out
}

/// Commits in any present place whose subject is `subject`: what a rebase or squash merge of
/// the reported commit most likely became.
pub async fn same_subject(places: &[String], subject: &str, except: &str) -> Vec<Value> {
    let subject = subject.trim();
    if subject.is_empty() {
        return Vec::new();
    }
    let grep = format!("--grep={subject}");
    let mut seen: Vec<String> = Vec::new();
    let mut out = Vec::new();
    for place in places {
        let dir = PathBuf::from(place);
        if !tokio::fs::metadata(&dir).await.is_ok_and(|m| m.is_dir()) {
            continue;
        }
        // A fixed string matches anywhere in a message; only the same subject counts.
        let args = ["log", "--all", "--fixed-strings", "-n", "20", "--format=%H%x1f%h%x1f%at%x1f%s", grep.as_str()];
        let Ok(listed) = git(&dir, &args, LIST_MAX).await else { continue };
        for line in listed.text().lines() {
            let f: Vec<&str> = line.splitn(4, '\x1f').collect();
            let [hash, short, at, subj] = f[..] else { continue };
            if !same_title(subj, subject) || hash.starts_with(except) || seen.iter().any(|h| h == hash) {
                continue;
            }
            seen.push(hash.to_string());
            out.push(json!({ "hash": hash, "short": short, "dateMs": at.parse::<i64>().unwrap_or(0) * 1000, "subject": subj, "checkout": place }));
        }
        if !out.is_empty() {
            break;
        }
    }
    out
}

/// The same subject, or the same with the pull request number a squash merge appends
/// ("fix: x (#123)").
fn same_title(candidate: &str, subject: &str) -> bool {
    let candidate = candidate.trim();
    if candidate == subject {
        return true;
    }
    candidate
        .strip_prefix(subject)
        .and_then(|rest| rest.strip_prefix(" (#"))
        .and_then(|rest| rest.strip_suffix(')'))
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_squash_keeps_the_subject_and_may_add_its_pull_request() {
        assert!(same_title("fix: keep the copy", "fix: keep the copy"));
        assert!(same_title("fix: keep the copy (#128)", "fix: keep the copy"));
        for other in ["fix: keep the copy again", "fix: keep the copy (#)", "fix: keep the copy (#12a)", "fix: keep"] {
            assert!(!same_title(other, "fix: keep the copy"), "{other}");
        }
    }

    #[test]
    fn a_commit_token_is_hex_only() {
        assert!(rev_ok("de74e9c") && rev_ok("44BE011"));
        for bad in ["HEAD", "main", "--output=x", "abc", "de74e9c~1"] {
            assert!(!rev_ok(bad), "{bad}");
        }
    }

    #[test]
    fn worktrees_name_the_branch_each_has_checked_out() {
        let porcelain = "worktree C:/work/atlas\nHEAD 1\nbranch refs/heads/main\n\nworktree C:/work/atlas-fix\nHEAD 2\nbranch refs/heads/fix/a\n\nworktree C:/tmp/x\nHEAD 3\ndetached\n";
        assert_eq!(
            worktree_branches(porcelain),
            vec![("main".to_string(), "C:/work/atlas".to_string()), ("fix/a".to_string(), "C:/work/atlas-fix".to_string())]
        );
    }
}
