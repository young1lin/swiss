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

// Sample data uses invented projects (atlas, orchard, nimbus): never a real local project.

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use serde_json::{json, Value};
use tower::ServiceExt;

use super::plan::{self, Plan};
use super::store::{
    self, DocIn, NewStep, NewTask, ProgressError, ProjectRef, ReportIn, StepAdd, StepChange, Store,
};
use super::*;

fn scratch() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("swiss-progress-test-{}", swiss_core::util::random_hex(8)));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

async fn open() -> (Store, PathBuf) {
    let dir = scratch();
    let store = Store::open(&dir.join("progress.db"), None).await.unwrap();
    (store, dir)
}

fn step(title: &str) -> NewStep {
    NewStep { title: title.into(), ..Default::default() }
}

fn with_subs(title: &str, subs: &[&str]) -> NewStep {
    NewStep { title: title.into(), steps: subs.iter().map(|s| step(s)).collect(), ..Default::default() }
}

/// atlas: read, build the store (two sub-steps), walk it.
fn atlas_task() -> NewTask {
    NewTask {
        title: "Add a task progress module".into(),
        goal: "Agents report what they did; the owner reads it in one place.".into(),
        project: ProjectRef { id: "p-atlas".into(), name: "atlas".into() },
        checkout: String::new(),
        branch: "progress".into(),
        agent: "claude".into(),
        steps: vec![step("Read the plugin layer"), with_subs("Build the store", &["Schema", "Report transaction"]), step("Walk it")],
        ..Default::default()
    }
}

fn change(id: &str, state: &str) -> StepChange {
    StepChange { id: id.into(), state: Some(state.into()), ..Default::default() }
}

fn report(steps: Vec<StepChange>) -> ReportIn {
    ReportIn { agent: "claude".into(), steps, ..Default::default() }
}

fn states(d: &store::Detail) -> Vec<(String, String)> {
    d.steps.iter().map(|s| (s.id.clone(), s.state.clone())).collect()
}

fn pairs(list: &[(&str, &str)]) -> Vec<(String, String)> {
    list.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect()
}

// --- the plan and its numbering ---------------------------------------------------------------

#[tokio::test]
async fn completion_regression_imported_plan_and_reopened_child() {
    let (store, _dir) = open().await;
    let mut input = atlas_task();
    let mut child = step("Finished child");
    child.state = Some("done".into());
    input.steps = vec![NewStep { steps: vec![child], ..step("Parent") }];
    let d = store.create(input).await.unwrap();
    assert_eq!(d.steps[0].state, "done");
    assert_eq!(d.task.state, "done");
    assert!(d.task.ended_at.is_some());
    let (d, _) = store.report("t-1", report(vec![change("1.1", "todo")])).await.unwrap();
    assert_ne!(d.steps[0].state, "done");
    assert_eq!(d.task.state, "active");
    assert_eq!(d.summary()["done"], 0);
}

#[tokio::test]
async fn completion_regression_reopening_a_finished_child_reopens_its_parent() {
    let (store, _dir) = open().await;
    let mut input = atlas_task();
    input.steps = vec![with_subs("Parent", &["Child"])];
    store.create(input).await.unwrap();
    store.report("t-1", report(vec![change("1.1", "done")])).await.unwrap();
    let (d, _) = store.report("t-1", report(vec![change("1.1", "todo")])).await.unwrap();
    assert_eq!(d.task.state, "active");
    assert_eq!(d.summary()["done"], 0);
}

#[tokio::test]
async fn completion_regression_document_limit_counts_previous_reports() {
    let (store, _dir) = open().await;
    let mut input = atlas_task();
    input.docs = (0..50).map(|n| DocIn { path: format!("{n}.md"), text: "text".into(), ..Default::default() }).collect();
    store.create(input).await.unwrap();
    let mut update = report(Vec::new());
    update.docs = vec![DocIn { path: "0.md".into(), text: "updated".into(), ..Default::default() }];
    store.report("t-1", update.clone()).await.unwrap();
    update.docs[0].path = "overflow.md".into();
    assert!(matches!(store.report("t-1", update).await, Err(ProgressError::Invalid(_))));
    assert_eq!(store.detail("t-1").await.unwrap().docs.len(), 50);
}

#[tokio::test]
async fn completion_regression_handoff_keeps_full_document_text() {
    let (_slot, app, _dir) = serving().await;
    let mut body = start_body();
    body["docs"] = json!([{
        "path": "design.md", "role": "design", "text": "# Design\n\nFull portable context.\n\n```mermaid\ngraph LR\n A --> B\n```\n"
    }]);
    assert_eq!(call(&app, "POST", "/api/progress", Some(body)).await.0, 200);
    let response = app.oneshot(Request::builder().uri("/api/progress/t-1/handoff").body(Body::empty()).unwrap()).await.unwrap();
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20).await.unwrap();
    let text = String::from_utf8_lossy(&bytes);
    assert!(text.contains("Full portable context."), "{text}");
    assert!(text.contains("```mermaid\ngraph LR\n A --> B\n```"), "{text}");
}

#[tokio::test]
async fn handoff_can_omit_document_bodies_but_always_keeps_paths_and_checkout() {
    let (_slot, app, _dir) = serving().await;
    let mut body = start_body();
    body["checkout"] = json!("C:/work/atlas");
    body["docs"] = json!([{ "path": "docs/PLAN.md", "role": "plan", "text": "Portable plan body" }]);
    assert_eq!(call(&app, "POST", "/api/progress", Some(body)).await.0, 200);
    let response = app.oneshot(Request::builder().uri("/api/progress/t-1/handoff?documents=0").body(Body::empty()).unwrap()).await.unwrap();
    assert_eq!(response.status(), 200);
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20).await.unwrap();
    let text = String::from_utf8_lossy(&bytes);
    assert!(text.contains("C:/work/atlas"), "{text}");
    assert!(text.contains("docs/PLAN.md"), "{text}");
    assert!(!text.contains("Portable plan body"), "{text}");
}

#[tokio::test]
async fn completion_regression_state_refuses_unknown_fields() {
    let (_slot, app, _dir) = serving().await;
    call(&app, "POST", "/api/progress", Some(start_body())).await;
    let (status, _) = call(&app, "POST", "/api/progress/t-1/state", Some(json!({ "state": "paused", "typo": true }))).await;
    assert_eq!(status, 400);
}

#[tokio::test]
async fn completion_regression_start_reports_whether_it_was_a_retry() {
    let (_slot, app, _dir) = serving().await;
    let mut input = start_body();
    input["eventId"] = json!("start-once");
    let (_, first) = call(&app, "POST", "/api/progress", Some(input.clone())).await;
    let (_, retry) = call(&app, "POST", "/api/progress", Some(input)).await;
    assert_eq!(first["retry"], false);
    assert_eq!(retry["retry"], true);
    assert_eq!(first["task"]["id"], retry["task"]["id"]);
}

#[tokio::test]
async fn a_new_task_numbers_its_plan_and_counts_top_level_steps() {
    let (store, _dir) = open().await;
    let d = store.create(atlas_task()).await.unwrap();
    assert_eq!(d.task.id, "t-1");
    assert_eq!(d.task.state, "active");
    assert_eq!(d.task.project.name, "atlas");
    assert_eq!(
        states(&d),
        pairs(&[("1", "todo"), ("2", "todo"), ("2.1", "todo"), ("2.2", "todo"), ("3", "todo")])
    );
    let row = d.summary();
    assert_eq!(row["done"], 0);
    assert_eq!(row["total"], 3, "sub-steps do not count toward the meter");
    assert_eq!(row["current"]["id"], "1");
    assert!(row.get("goal").is_none(), "the list row leaves the goal to the task page");
    assert_eq!(d.reports.len(), 1);
    assert_eq!(d.reports[0].kind, "start");
    assert_eq!(d.reports[0].body["steps"], 3);
}

#[test]
fn a_step_title_reads_without_the_status_marks_at_its_ends() {
    assert_eq!(store::bare_title("F-04 Publish \u{2705}"), "F-04 Publish");
    assert_eq!(store::bare_title("\u{1F527} F-06 Sessions"), "F-06 Sessions");
    assert_eq!(store::bare_title("\u{2714}\u{FE0F} Shipped \u{23F3}"), "Shipped");
    assert_eq!(store::bare_title("Cut short \u{FFFD}"), "Cut short");
    // Inside the title a glyph is the author's text; a title of marks alone keeps them.
    assert_eq!(store::bare_title("Keep \u{2705} inside"), "Keep \u{2705} inside");
    assert_eq!(store::bare_title("\u{2705}"), "\u{2705}");
}

#[tokio::test]
async fn a_stored_title_with_a_status_mark_reads_bare_and_the_state_stays_the_status() {
    let (store, dir) = open().await;
    let mut input = atlas_task();
    input.steps = vec![step("Read the plugin layer \u{2705}"), step("\u{1F527} Walk it")];
    let d = store.create(input).await.unwrap();
    let read: Vec<(String, String)> = d.steps.iter().map(|s| (s.title.clone(), s.state.clone())).collect();
    assert_eq!(read, pairs(&[("Read the plugin layer", "todo"), ("Walk it", "todo")]));
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn a_plan_without_a_title_or_project_is_refused() {
    let (store, _dir) = open().await;
    let mut bare = atlas_task();
    bare.title = "   ".into();
    assert!(matches!(store.create(bare).await, Err(ProgressError::Invalid(_))));
    let mut nameless = atlas_task();
    nameless.project.name = String::new();
    assert!(matches!(store.create(nameless).await, Err(ProgressError::Invalid(m)) if m.contains("project")));
}

#[tokio::test]
async fn a_retried_start_returns_the_task_the_first_one_made() {
    let (store, _dir) = open().await;
    let mut first = atlas_task();
    first.event_id = Some("ev-start-1".into());
    let a = store.create(first.clone()).await.unwrap();
    let b = store.create(first).await.unwrap();
    assert_eq!(a.task.id, b.task.id);
    assert_eq!(store.list(true).await.unwrap().len(), 1);
}

// --- reports ----------------------------------------------------------------------------------

#[tokio::test]
async fn a_sub_step_under_way_starts_its_parent_and_all_finished_finishes_it() {
    let (store, _dir) = open().await;
    store.create(atlas_task()).await.unwrap();
    let mut done = change("1", "done");
    done.result = Some("The plugin layer is a slot plus a router".into());
    let (d, retry) = store.report("t-1", report(vec![done, change("2.1", "active")])).await.unwrap();
    assert!(!retry);
    assert_eq!(states(&d), pairs(&[("1", "done"), ("2", "active"), ("2.1", "active"), ("2.2", "todo"), ("3", "todo")]));
    assert_eq!(d.summary()["current"]["id"], "2.1");
    assert_eq!(d.summary()["current"]["parent"]["id"], "2");
    assert_eq!(d.summary()["done"], 1);
    assert!(d.steps[0].ended_at.is_some());
    assert_eq!(d.steps[0].result, "The plugin layer is a slot plus a router");

    let (d, _) = store.report("t-1", report(vec![change("2.1", "done"), change("2.2", "skipped")])).await.unwrap();
    let parent = d.steps.iter().find(|s| s.id == "2").unwrap();
    assert_eq!(parent.state, "done", "every sub-step finished finishes the parent");
    assert_eq!(d.summary()["done"], 2, "skipped counts as finished");
    // The timeline names each move, the rolled-up parent included.
    let moves = d.reports[0].body["changes"].as_array().unwrap();
    assert!(moves.iter().any(|m| m["step"] == "2" && m["to"] == "done"), "{moves:?}");
}

#[tokio::test]
async fn a_held_up_step_must_say_why() {
    let (store, _dir) = open().await;
    store.create(atlas_task()).await.unwrap();
    let err = store.report("t-1", report(vec![change("1", "blocked")])).await.unwrap_err();
    assert!(matches!(err, ProgressError::Invalid(ref m) if m.contains("no reason")), "{err}");

    // A report-level blocker lands on the step under way.
    store.report("t-1", report(vec![change("1", "active")])).await.unwrap();
    let mut held = report(Vec::new());
    held.blocker = Some("Waiting for the owner to pick a storage engine".into());
    let (d, _) = store.report("t-1", held).await.unwrap();
    assert_eq!(d.steps[0].state, "blocked");
    assert_eq!(d.steps[0].blocker, "Waiting for the owner to pick a storage engine");
    assert_eq!(d.summary()["current"]["blocker"], "Waiting for the owner to pick a storage engine");

    // With nothing under way there is no step to hold up.
    let (store, _dir) = open().await;
    store.create(atlas_task()).await.unwrap();
    let mut nowhere = report(Vec::new());
    nowhere.blocker = Some("Nothing started".into());
    assert!(matches!(store.report("t-1", nowhere).await, Err(ProgressError::Invalid(m)) if m.contains("under way")));
}

#[tokio::test]
async fn a_sub_step_that_starts_releases_its_held_up_parent() {
    let (store, _dir) = open().await;
    store.create(atlas_task()).await.unwrap();
    store.report("t-1", report(vec![change("1", "done"), change("2.1", "active")])).await.unwrap();
    store.report("t-1", report(vec![change("2.1", "done")])).await.unwrap();
    // No leaf is under way now, so the report's blocker lands on the parent, step 2.
    let mut held = report(Vec::new());
    held.blocker = Some("Waiting for a schema review".into());
    let (d, _) = store.report("t-1", held).await.unwrap();
    assert_eq!(d.summary()["current"]["id"], "2");
    assert_eq!(d.summary()["current"]["state"], "blocked");

    // Starting the next sub-step moves the work on: the task no longer reads held up.
    let (d, _) = store.report("t-1", report(vec![change("2.2", "active")])).await.unwrap();
    let parent = d.steps.iter().find(|s| s.id == "2").unwrap();
    assert_eq!((parent.state.as_str(), parent.blocker.as_str()), ("active", ""));
    assert_eq!(d.summary()["current"]["id"], "2.2");
    let moves = d.reports[0].body["changes"].as_array().unwrap();
    assert!(moves.iter().any(|m| m["step"] == "2" && m["from"] == "blocked" && m["to"] == "active"), "{moves:?}");

    // A hold the same report names explicitly stands, even beside a sub-step under way.
    let mut parent_held = change("2", "blocked");
    parent_held.blocker = Some("The whole store waits for the review".into());
    let (d, _) = store.report("t-1", report(vec![parent_held])).await.unwrap();
    assert_eq!(d.summary()["current"]["id"], "2");
    // An unrelated later report does not quietly lift it either: no sub-step started.
    let mut later = report(Vec::new());
    later.next = Some("Ask again tomorrow".into());
    let (d, _) = store.report("t-1", later).await.unwrap();
    assert_eq!(d.steps.iter().find(|s| s.id == "2").unwrap().state, "blocked");
}

#[tokio::test]
async fn a_retried_report_changes_nothing() {
    let (store, _dir) = open().await;
    store.create(atlas_task()).await.unwrap();
    let mut once = report(vec![change("1", "done")]);
    once.event_id = Some("ev-7".into());
    let (a, retry_a) = store.report("t-1", once.clone()).await.unwrap();
    let (b, retry_b) = store.report("t-1", once).await.unwrap();
    assert!(!retry_a && retry_b);
    assert_eq!(a.reports_total, b.reports_total);
    assert_eq!(a.task.rev, b.task.rev);
}

#[tokio::test]
async fn a_change_from_a_stale_view_is_refused_with_the_step_as_it_stands() {
    let (store, _dir) = open().await;
    store.create(atlas_task()).await.unwrap();
    // Codex moves step 1 on; Claude still holds rev 1.
    store.report("t-1", report(vec![change("1", "active")])).await.unwrap();
    let mut stale = change("1", "skipped");
    stale.rev = Some(1);
    match store.report("t-1", report(vec![stale])).await {
        Err(ProgressError::Conflict { step, rev, .. }) => {
            assert_eq!(step, "1");
            assert_eq!(rev, 2);
        }
        other => panic!("expected a conflict, got {other:?}"),
    }
    // Nothing of the refused report landed.
    let d = store.detail("t-1").await.unwrap();
    assert_eq!(d.steps[0].state, "active");
    assert_eq!(d.reports_total, 2);
    // The current rev is accepted.
    let mut fresh = change("1", "done");
    fresh.rev = Some(2);
    store.report("t-1", report(vec![fresh])).await.unwrap();
}

#[tokio::test]
async fn the_task_follows_its_plan_to_done_and_back() {
    let (store, _dir) = open().await;
    store.create(atlas_task()).await.unwrap();
    let all = ["1", "2.1", "2.2", "3"].iter().map(|id| change(id, "done")).collect();
    let (d, _) = store.report("t-1", report(all)).await.unwrap();
    assert_eq!(d.task.state, "done");
    let ended = d.task.ended_at.expect("a finished task keeps when it ended");
    assert_eq!(d.reports[0].body["taskState"], json!({ "from": "active", "to": "done" }));

    // More work found: a new step reopens the task.
    let mut more = report(Vec::new());
    more.add = vec![StepAdd { title: "Fix what the walk found".into(), parent: None }];
    let (d, _) = store.report("t-1", more).await.unwrap();
    assert_eq!(d.task.state, "active");
    assert!(d.task.ended_at.is_none());
    assert_eq!(d.steps.last().unwrap().id, "4");
    assert!(ended > 0);
}

#[tokio::test]
async fn added_steps_number_past_their_siblings_at_any_depth() {
    let (store, _dir) = open().await;
    store.create(atlas_task()).await.unwrap();
    let mut add = report(Vec::new());
    add.add = vec![
        StepAdd { title: "Indexes".into(), parent: Some("2".into()) },
        StepAdd { title: "Write the SPEC".into(), parent: None },
    ];
    // A change in the same report may name a step it adds.
    add.steps = vec![change("2.3", "active")];
    let (d, _) = store.report("t-1", add).await.unwrap();
    let ids: Vec<&str> = d.steps.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(ids, ["1", "2", "2.1", "2.2", "2.3", "3", "4"]);
    assert_eq!(d.steps[4].state, "active");
    assert_eq!(d.steps[1].state, "active", "the new sub-step under way starts its parent");

    let mut deep = report(Vec::new());
    deep.add = vec![
        StepAdd { title: "Schema".into(), parent: Some("2.1".into()) },
        StepAdd { title: "Columns".into(), parent: Some("2.1.1".into()) },
    ];
    deep.steps = vec![change("2.1.1.1", "active")];
    let (d, _) = store.report("t-1", deep).await.unwrap();
    let ids: Vec<&str> = d.steps.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(ids, ["1", "2", "2.1", "2.1.1", "2.1.1.1", "2.2", "2.3", "3", "4"]);
    assert_eq!(d.summary()["current"]["id"], "2.1.1.1");
    for id in ["2", "2.1", "2.1.1"] {
        assert_eq!(d.steps.iter().find(|s| s.id == id).unwrap().state, "active");
    }
}

#[tokio::test]
async fn deep_plan_creation_completion_reopening_and_handoff_preserve_every_level() {
    let (store, _dir) = open().await;
    let mut task = atlas_task();
    let mut nested = step("Leaf");
    for title in ["Grandchild", "Child", "Parent"] {
        nested = NewStep { steps: vec![nested], ..step(title) };
    }
    task.steps = vec![nested];
    let d = store.create(task).await.unwrap();
    assert_eq!(d.steps.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), ["1", "1.1", "1.1.1", "1.1.1.1"]);
    assert_eq!(d.steps[3].parent.as_deref(), Some("1.1.1"));
    let (done, _) = store.report("t-1", report(vec![change("1.1.1.1", "done")])).await.unwrap();
    assert!(done.steps.iter().all(|s| s.state == "done"));
    assert_eq!(done.task.state, "done");
    assert_eq!(done.summary()["done"], 1);
    let (reopened, _) = store.report("t-1", report(vec![change("1.1.1.1", "todo")])).await.unwrap();
    assert!(reopened.steps.iter().all(|s| s.state == "todo"));
    assert_eq!(reopened.task.state, "active");
    assert_eq!(reopened.summary()["done"], 0);
    assert!(store.handoff("t-1").await.unwrap().contains("      - [ ] 1.1.1.1 Leaf"));
}

#[tokio::test]
async fn a_report_keeps_next_caution_and_the_reporters_own_estimate() {
    let (store, _dir) = open().await;
    store.create(atlas_task()).await.unwrap();
    let mut r = report(vec![change("1", "active")]);
    r.now = Some("Reading  the slot\npattern".into());
    r.next = Some("Write the schema".into());
    r.caution = Some("Do not run two cargo builds at once".into());
    r.eta = Some("about two hours".into());
    let (d, _) = store.report("t-1", r).await.unwrap();
    assert_eq!(d.steps[0].now, "Reading the slot pattern", "now is one line");
    assert_eq!(d.task.next, "Write the schema");
    assert_eq!(d.task.caution, "Do not run two cargo builds at once");
    let eta = d.task.eta.as_ref().unwrap();
    assert_eq!((eta.text.as_str(), eta.agent.as_str()), ("about two hours", "claude"));

    // A later report that says nothing of them keeps them; an empty eta clears it.
    let (d, _) = store.report("t-1", report(vec![change("1", "done")])).await.unwrap();
    assert_eq!(d.task.next, "Write the schema");
    assert!(d.task.eta.is_some());
    assert!(d.steps[0].now.is_empty(), "a finished step has nothing under way");
    let mut clear = report(Vec::new());
    clear.eta = Some(String::new());
    let (d, _) = store.report("t-1", clear).await.unwrap();
    assert!(d.task.eta.is_none());
}

#[tokio::test]
async fn a_resume_records_who_took_over_and_where() {
    let (store, _dir) = open().await;
    store.create(atlas_task()).await.unwrap();
    let r = ReportIn {
        agent: "codex".into(),
        kind: Some("resume".into()),
        checkout: Some("~/dev/atlas/.worktrees/progress".into()),
        ..Default::default()
    };
    let (d, _) = store.report("t-1", r).await.unwrap();
    assert_eq!(d.task.agent, "codex");
    assert_eq!(d.task.checkout, "~/dev/atlas/.worktrees/progress");
    assert_eq!(d.task.branch, "progress", "an unnamed branch keeps the one it had");
    assert_eq!(d.reports[0].kind, "resume");
    assert_eq!(d.reports[0].body["fromAgent"], "claude");
    assert_eq!(d.reports[0].body["location"]["checkout"], "~/dev/atlas/.worktrees/progress");
}

#[tokio::test]
async fn a_paused_task_goes_back_under_way_on_a_report_and_an_archived_one_stays() {
    let (store, _dir) = open().await;
    store.create(atlas_task()).await.unwrap();
    let d = store.set_state("t-1", "paused", "owner").await.unwrap();
    assert_eq!(d.task.state, "paused");
    let (d, _) = store.report("t-1", report(vec![change("1", "active")])).await.unwrap();
    assert_eq!(d.task.state, "active");

    store.set_state("t-1", "archived", "owner").await.unwrap();
    let (d, _) = store.report("t-1", report(vec![change("1", "done")])).await.unwrap();
    assert_eq!(d.task.state, "archived");
    assert!(store.list(false).await.unwrap().is_empty(), "the list leaves archived tasks out");
    assert_eq!(store.list(true).await.unwrap().len(), 1);
    assert!(matches!(store.set_state("t-1", "finished", "").await, Err(ProgressError::Invalid(_))));
}

// --- documents --------------------------------------------------------------------------------

#[tokio::test]
async fn a_document_only_report_keeps_the_explicit_task_state() {
    let (store, _dir) = open().await;
    store.create(atlas_task()).await.unwrap();
    for state in ["active", "paused", "done", "archived"] {
        let before = store.set_state("t-1", state, "owner").await.unwrap();
        let input = ReportIn {
            agent: "page-author".into(),
            docs: vec![DocIn { path: "status.html".into(), role: Some("page".into()), title: String::new(), text: format!("<h1>{state}</h1>") }],
            ..Default::default()
        };
        let (after, retry) = store.report("t-1", input).await.unwrap();
        assert!(!retry);
        assert_eq!(after.task.state, state, "publishing a document must preserve {state}");
        assert_eq!(after.task.ended_at, before.task.ended_at);
        assert_eq!(serde_json::to_value(&after.steps).unwrap(), serde_json::to_value(&before.steps).unwrap());
    }
    store.set_state("t-1", "paused", "owner").await.unwrap();
    let (resumed, _) = store.report("t-1", ReportIn { kind: Some("resume".into()), ..Default::default() }).await.unwrap();
    assert_eq!(resumed.task.state, "active", "an explicit resume still resumes work");
}

#[tokio::test]
async fn a_document_is_kept_as_it_was_and_compared_with_the_file_now() {
    let (store, dir) = open().await;
    let checkout = dir.join("orchard");
    std::fs::create_dir_all(checkout.join("docs")).unwrap();
    std::fs::write(checkout.join("docs/design.md"), "# Design\n\nv1\n").unwrap();
    let mut t = atlas_task();
    t.project = ProjectRef { id: String::new(), name: "orchard".into() };
    t.checkout = checkout.to_string_lossy().into_owned();
    t.docs = vec![DocIn { path: "docs\\design.md".into(), role: Some("design".into()), title: "Design".into(), text: "# Design\n\nv1\n".into() }];
    let d = store.create(t).await.unwrap();
    assert_eq!(d.task.project.id, "orchard", "an unnamed project id falls back to its name");
    assert_eq!(d.docs.len(), 1);
    assert_eq!(d.docs[0].path, "docs/design.md", "paths are kept with forward slashes");
    assert_eq!(d.docs[0].changed, Some(false));

    std::fs::write(checkout.join("docs/design.md"), "# Design\n\nv2\n").unwrap();
    let d = store.detail("t-1").await.unwrap();
    assert_eq!(d.docs[0].changed, Some(true));
    let v = store.doc("t-1", "docs/design.md").await.unwrap();
    assert_eq!(v["text"], "# Design\n\nv1\n");
    assert_eq!(v["current"], "# Design\n\nv2\n");

    std::fs::remove_file(checkout.join("docs/design.md")).unwrap();
    let d = store.detail("t-1").await.unwrap();
    assert_eq!(d.docs[0].changed, None, "an unreadable file is not called changed");
    assert!(matches!(store.doc("t-1", "docs/missing.md").await, Err(ProgressError::NotFound(_))));

    let mut bad = report(Vec::new());
    bad.docs = vec![DocIn { path: "a.md".into(), role: Some("wish".into()), title: String::new(), text: String::new() }];
    assert!(matches!(store.report("t-1", bad).await, Err(ProgressError::Invalid(m)) if m.contains("role")));
}

#[tokio::test]
async fn deleting_a_task_forgets_its_steps_reports_and_unshared_snapshots() {
    let (store, _dir) = open().await;
    let mut a = atlas_task();
    a.docs = vec![DocIn { path: "PLAN.md".into(), role: None, title: String::new(), text: "shared".into() }];
    let mut b = atlas_task();
    b.project = ProjectRef { id: "p-nimbus".into(), name: "nimbus".into() };
    b.docs = a.docs.clone();
    store.create(a).await.unwrap();
    store.create(b).await.unwrap();
    store.delete("t-1").await.unwrap();
    assert!(matches!(store.detail("t-1").await, Err(ProgressError::NotFound(_))));
    // The second task still reads the snapshot the two shared.
    assert_eq!(store.doc("t-2", "PLAN.md").await.unwrap()["text"], "shared");
    assert!(matches!(store.delete("t-1").await, Err(ProgressError::NotFound(_))));
}

// --- the store file ---------------------------------------------------------------------------

#[tokio::test]
async fn a_newer_schema_is_left_untouched() {
    let dir = scratch();
    let path = dir.join("progress.db");
    let store = Store::open(&path, None).await.unwrap();
    store.create(atlas_task()).await.unwrap();
    sqlx::raw_sql("PRAGMA user_version = 99").execute(&mut *store_conn(&store).await).await.unwrap();
    store.close().await;
    match Store::open(&path, None).await {
        Err(ProgressError::Store(m)) => assert!(m.contains("schema version 99"), "{m}"),
        Ok(_) => panic!("a newer schema opened"),
        Err(other) => panic!("{other}"),
    }
}

async fn store_conn(store: &Store) -> sqlx::pool::PoolConnection<sqlx::Sqlite> {
    store.pool_for_tests().acquire().await.unwrap()
}

#[tokio::test]
async fn every_committed_write_notices_and_a_retry_does_not() {
    let dir = scratch();
    let count = Arc::new(AtomicUsize::new(0));
    let seen = count.clone();
    let notice: store::Notice = Arc::new(move || {
        seen.fetch_add(1, Ordering::SeqCst);
    });
    let store = Store::open(&dir.join("progress.db"), Some(notice)).await.unwrap();
    store.create(atlas_task()).await.unwrap();
    let mut r = report(vec![change("1", "active")]);
    r.event_id = Some("ev-1".into());
    store.report("t-1", r.clone()).await.unwrap();
    store.report("t-1", r).await.unwrap();
    let _ = store.report("t-1", report(vec![change("1", "blocked")])).await;
    store.set_state("t-1", "active", "").await.unwrap();
    assert_eq!(count.load(Ordering::SeqCst), 2, "a start and one report; the retry, the refusal and a no-op state did not notice");
}

// --- config -----------------------------------------------------------------------------------

#[test]
fn the_row_holds_nothing_but_enabled() {
    assert!(check(&Value::Null).is_ok());
    assert!(check(&json!({})).is_ok());
    assert!(check(&json!({ "enabled": true })).is_ok());
    assert!(check(&json!({ "dir": "x" })).unwrap_err().contains("dir"));
    assert!(check(&json!([])).is_err());
}

// --- the routes -------------------------------------------------------------------------------

// SPEC §progress.panel: a task's page is free Markdown, kept independently of execution.
#[tokio::test]
async fn an_agent_page_is_saved_updated_and_exported_without_changing_steps() {
    let (store, _dir) = open().await;
    let opened = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let capture = opened.clone();
    let slot = ProgressSlot::with_link_opener(Arc::new(move |url| {
        capture.lock().unwrap().push(url.to_owned()); Ok(())
    }));
    slot.install(Arc::new(store));
    let app = api::mount(slot);
    let mut body = start_body();
    body["docs"] = json!([{ "path": "STATUS.md", "role": "page", "text": "## Demo\n\n[Studio](http://127.0.0.1:3082/?token=${secret://demo-token})" }]);
    let (status, made) = call(&app, "POST", "/api/progress", Some(body)).await;
    assert_eq!(status, StatusCode::OK, "{made}");
    assert_eq!(made["docs"][0]["role"], "page");
    let href = "http://127.0.0.1:3082/?token=${secret://demo-token}";
    let (_, unregistered) = call(&app, "POST", "/api/progress/t-1/open-link", Some(json!({
        "path": "STATUS.md", "sha256": made["docs"][0]["sha256"], "href": "http://127.0.0.1:3083/"
    }))).await;
    assert_eq!(unregistered["code"], "progress.linkChanged");
    let (status, _) = call(&app, "POST", "/api/progress/t-1/open-link", Some(json!({
        "path": "STATUS.md", "sha256": "stale", "href": href
    }))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, updated) = call(&app, "POST", "/api/progress/t-1/report", Some(json!({
        "docs": [{ "path": "STATUS.md", "role": "page", "text": "## Ready for canary" }]
    }))).await;
    assert_eq!(status, StatusCode::OK, "{updated}");
    assert_eq!(updated["steps"], made["steps"]);
    let (_, doc) = call(&app, "GET", "/api/progress/t-1/doc?path=STATUS.md", None).await;
    assert_eq!(doc["text"], "## Ready for canary");
    let href = "http://127.0.0.1:3082/?token=${secret://progress-route-fixture-absent:fixture-only}";
    let (_, updated) = call(&app, "POST", "/api/progress/t-1/report", Some(json!({
        "docs": [{ "path": "STATUS.md", "role": "page", "text": format!("[Demo]({href})") }]
    }))).await;
    let request = Request::builder().method("POST").uri("/api/progress/t-1/open-link")
        .body(Body::from(json!({ "path": "STATUS.md", "sha256": updated["docs"][0]["sha256"], "href": href }).to_string())).unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["cache-control"], "no-store");
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20).await.unwrap();
    assert_eq!(serde_json::from_slice::<Value>(&bytes).unwrap(), json!({ "opened": true }));
    assert_eq!(*opened.lock().unwrap(), vec!["http://127.0.0.1:3082/?token=fixture-only"]);
}

async fn serving() -> (Arc<ProgressSlot>, axum::Router, PathBuf) {
    let (store, dir) = open().await;
    let slot = ProgressSlot::with_link_opener(Arc::new(|_| Ok(())));
    slot.install(Arc::new(store));
    let app = api::mount(slot.clone());
    (slot, app, dir)
}

async fn call(app: &axum::Router, method: &str, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
    let request = Request::builder()
        .method(method)
        .uri(uri)
        .body(body.map(|b| Body::from(b.to_string())).unwrap_or_else(Body::empty))
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 22).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

fn start_body() -> Value {
    json!({
        "title": "Rule files sync",
        "project": { "name": "nimbus" },
        "agent": "rule-sync",
        "steps": [{ "title": "Read the rules" }, { "title": "Align them", "steps": [{ "title": "Drop stale ones" }] }]
    })
}

#[tokio::test]
async fn the_routes_start_list_read_and_report() {
    let (_slot, app, _dir) = serving().await;
    let (status, made) = call(&app, "POST", "/api/progress", Some(start_body())).await;
    assert_eq!(status, StatusCode::OK, "{made}");
    assert_eq!(made["task"]["id"], "t-1");
    assert_eq!(made["quietMs"], store::QUIET_MS);
    assert_eq!(made["steps"][2]["id"], "2.1");

    let (status, list) = call(&app, "GET", "/api/progress", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list["tasks"][0]["project"]["name"], "nimbus");
    assert_eq!(list["tasks"][0]["total"], 2);
    assert!(list["now"].as_i64().unwrap() >= list["tasks"][0]["reportedAt"].as_i64().unwrap());

    let body = json!({ "agent": "rule-sync", "eventId": "e1", "steps": [{ "id": "1", "state": "done", "result": "12 rules read" }] });
    let (status, after) = call(&app, "POST", "/api/progress/t-1/report", Some(body.clone())).await;
    assert_eq!(status, StatusCode::OK, "{after}");
    assert_eq!(after["retry"], false);
    assert_eq!(after["steps"][0]["result"], "12 rules read");
    let (_, again) = call(&app, "POST", "/api/progress/t-1/report", Some(body)).await;
    assert_eq!(again["retry"], true);

    let (status, one) = call(&app, "GET", "/api/progress/t-1", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(one["summary"]["done"], 1);
    assert_eq!(one["reportsTotal"], 2);
}

#[tokio::test]
async fn the_routes_refuse_in_their_own_words() {
    let (_slot, app, _dir) = serving().await;
    call(&app, "POST", "/api/progress", Some(start_body())).await;

    let (status, body) = call(&app, "GET", "/api/progress/t-9", None).await;
    assert_eq!((status, body["code"].as_str()), (StatusCode::NOT_FOUND, Some("progress.unknown")));
    let (status, _) = call(&app, "GET", "/api/progress/nonsense", None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (status, body) = call(&app, "POST", "/api/progress/t-1/report", Some(json!({ "stepz": [] }))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body["error"].as_str().unwrap().contains("stepz"), "an unknown field is named: {body}");

    call(&app, "POST", "/api/progress/t-1/report", Some(json!({ "steps": [{ "id": "1", "state": "active" }] }))).await;
    let (status, body) = call(&app, "POST", "/api/progress/t-1/report", Some(json!({ "steps": [{ "id": "1", "rev": 1, "state": "done" }] }))).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!((body["code"].as_str(), body["step"].as_str(), body["rev"].as_i64()), (Some("progress.moved"), Some("1"), Some(2)));

    let (status, _) = call(&app, "GET", "/api/progress/t-1/doc", None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = call(&app, "POST", "/api/progress/t-1/state", Some(json!({}))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, body) = call(&app, "POST", "/api/progress/t-1/state", Some(json!({ "state": "paused" }))).await;
    assert_eq!((status, body["task"]["state"].as_str()), (StatusCode::OK, Some("paused")));

    let (status, _) = call(&app, "DELETE", "/api/progress/t-1", None).await;
    assert_eq!(status, StatusCode::OK);
    let (_, list) = call(&app, "GET", "/api/progress", None).await;
    assert_eq!(list["tasks"], json!([]));
}

#[tokio::test]
async fn flat_plan_import_supports_the_full_task_depth_without_deep_json() {
    let (_slot, app, _dir) = serving().await;
    let mut id = String::new();
    let mut flat = Vec::new();
    for i in 0..200 {
        let parent = if id.is_empty() { None } else { Some(id.clone()) };
        flat.push(json!({ "title": format!("Level {}", i + 1), "parent": parent }));
        id = if id.is_empty() { "1".into() } else { format!("{id}.1") };
    }
    let body = json!({ "title": "Deep import", "project": { "name": "atlas" }, "flatSteps": flat });
    let (status, made) = call(&app, "POST", "/api/progress", Some(body)).await;
    assert_eq!(status, StatusCode::OK, "{made}");
    assert_eq!(made["steps"].as_array().unwrap().len(), 200);
    assert_eq!(made["steps"][199]["id"], id);
    let (status, done) = call(&app, "POST", "/api/progress/t-1/report", Some(json!({ "steps": [{ "id": id, "state": "done" }] }))).await;
    assert_eq!(status, StatusCode::OK, "{done}");
    assert_eq!(done["task"]["state"], "done");
    assert!(done["steps"].as_array().unwrap().iter().all(|s| s["state"] == "done"));
    let (status, refused) = call(&app, "POST", "/api/progress/t-1/report", Some(json!({ "add": [{ "title": "Too many", "parent": id }] }))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
    let (_, detail) = call(&app, "GET", "/api/progress/t-1", None).await;
    assert_eq!(detail["steps"].as_array().unwrap().len(), 200, "oversized changes roll back");
}

#[tokio::test]
async fn a_stopped_plugin_answers_503() {
    let app = api::mount(ProgressSlot::new());
    let (status, _) = call(&app, "GET", "/api/progress", None).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
}

// --- reading a Markdown plan ------------------------------------------------------------------

fn titles(p: &Plan) -> Vec<String> {
    p.steps
        .iter()
        .flat_map(|s| std::iter::once(s.title.clone()).chain(s.steps.iter().map(|c| format!("  {}", c.title))))
        .collect()
}

#[test]
fn a_plan_keeps_deep_indentation_and_returns_to_the_right_sibling() {
    let p = plan::parse("# Deep plan\n## Steps\n1. Parent\n  - Child\n    - Grandchild\n      - Leaf\n    - Grandchild sibling\n  - Child sibling\n2. Next\n");
    assert_eq!(p.steps.len(), 2);
    let child = &p.steps[0].steps[0];
    assert_eq!(child.steps[0].steps[0].title, "Leaf");
    assert_eq!(child.steps[1].title, "Grandchild sibling");
    assert_eq!(p.steps[0].steps[1].title, "Child sibling");
    assert_eq!(p.steps[1].title, "Next");
}

// SPEC §progress.plan: dotted outline numbers are steps, not title continuations.
#[test]
fn a_dotted_plan_keeps_every_level_without_joining_child_titles() {
    let p = plan::parse("# Security hardening\n## Steps\n1. Host authorization\n   1.1 Decide the operation class\n      1.1.1 Check read-only grants\n   1.2 Wire every handler\n2. Hub credentials\n2.1 Refuse duplicate identities\n");
    assert_eq!(p.steps[0].title, "Host authorization");
    assert_eq!(p.steps[0].steps.len(), 2);
    assert_eq!(p.steps[0].steps[0].steps[0].title, "Check read-only grants");
    assert_eq!(p.steps[1].steps[0].title, "Refuse duplicate identities");
}

// SPEC §progress.plan: an explicit dotted parent survives mixed whitespace indentation.
#[test]
fn a_dotted_parent_prefix_wins_over_inconsistent_visual_indentation() {
    let p = plan::parse("# Plan\n## Steps\n1. Parent\n        1.1 Child\n1.1.1 Grandchild\n1.2 Sibling\n2. Next\n");
    assert_eq!(p.steps[0].steps[0].steps[0].title, "Grandchild");
    assert_eq!(p.steps[0].steps[1].title, "Sibling");
}

// SPEC §progress.plan: prose dedented after a child resumes its parent's note.
#[test]
fn a_parent_note_resumes_after_its_child_without_moving_acceptance_to_the_child() {
    let p = plan::parse("# Plan\n## Steps\n1. Parent\n   Parent approach.\n   1.1 Child\n       Child approach.\n   Parent acceptance.\n   ```text\n   1. example, not a task\n   ```\n2. Next\n");
    assert!(p.steps[0].note.contains("Parent acceptance."));
    assert!(p.steps[0].note.contains("1. example, not a task"));
    assert_eq!(p.steps[0].steps[0].note, "Child approach.");
    let p = plan::parse("# Plan\n## Steps\n9. Previous sibling\n10. Current sibling\n   Current sibling explanation.\n");
    assert!(p.steps[0].note.is_empty());
    assert_eq!(p.steps[1].note, "Current sibling explanation.");
    let p = plan::parse("# Plan\n## Steps\n1. Parent\n   - Child\n   Parent acceptance:\n\n       assert publication_is_atomic\n2. Next\n");
    assert!(p.steps[0].note.contains("\n    assert publication_is_atomic"));
    assert!(p.steps[0].steps[0].note.is_empty());
}

// SPEC §progress.plan: method and acceptance prose survive the shallow CLI wire format.
#[tokio::test]
async fn a_plan_keeps_markdown_notes_and_can_change_without_resetting_execution() {
    let (store, _dir) = open().await;
    let text = "# Migration\n\n## Steps\n1. Verify publication\n   Compare **every record**, not only counts.\n\n   ```text\n   1. this is evidence, not a task\n   ```\n2. Switch readers\n";
    let p = plan::parse(text);
    assert_eq!(p.steps.len(), 2);
    assert!(p.steps[0].note.contains("**every record**"));
    assert!(p.steps[0].note.contains("```text\n1. this is evidence, not a task\n```"));
    let mut input = atlas_task();
    input.steps.clear();
    input.flat_steps = store::wire_plan(&p.steps).unwrap();
    input.docs = vec![DocIn { path: "PLAN.md".into(), role: Some("plan".into()), text: text.into(), ..Default::default() }];
    let d = store.create(input).await.unwrap();
    assert_eq!(d.steps[0].note, p.steps[0].note);
    let (d, _) = store.report("t-1", report(vec![change("1", "active")])).await.unwrap();
    let mut r = report(Vec::new());
    r.docs = vec![DocIn { path: "PLAN.md".into(), role: Some("plan".into()), text: "# Revised\n\nUse independent versions; transaction support is absent.".into(), ..Default::default() }];
    let (after, _) = store.report("t-1", r).await.unwrap();
    assert_eq!(serde_json::to_value(after.steps).unwrap(), serde_json::to_value(d.steps).unwrap());
    assert_ne!(after.docs[0].sha256, d.docs[0].sha256);
}

#[test]
fn a_plan_reads_its_title_goal_and_the_steps_section() {
    let p = plan::parse(
        "# Query helper on SQLite\n\nLet the query helper open a SQLite file\nlike the other four engines.\n\n\
         ## Constraints\n\n- No new dependency\n- Fake names in tests\n\n\
         ## Steps\n\n1. Read the connection layer\n2. Build the **adapter**\n   - Schema read\n   - Query run\n3. Walk it on a [test instance](http://x)\n",
    );
    assert_eq!(p.title.as_deref(), Some("Query helper on SQLite"));
    assert_eq!(p.goal, "Let the query helper open a SQLite file\nlike the other four engines.");
    assert_eq!(
        titles(&p),
        ["Read the connection layer", "Build the adapter", "  Schema read", "  Query run", "Walk it on a test instance"]
    );
}

#[test]
fn without_a_steps_section_checkboxes_are_the_plan_and_carry_their_state() {
    let p = plan::parse("# Orchard cleanup\n\n- note, not a step\n\n- [x] Drop the old cache\n- [ ] Move the config\n  - [~] Rename keys\n- [-] Rewrite the docs\n");
    let got: Vec<(String, Option<String>)> = p.steps.iter().map(|s| (s.title.clone(), s.state.clone())).collect();
    assert_eq!(
        got,
        [
            ("Drop the old cache".to_string(), Some("done".to_string())),
            ("Move the config".to_string(), None),
            ("Rewrite the docs".to_string(), Some("skipped".to_string())),
        ]
    );
    assert_eq!(p.steps[1].steps[0].state.as_deref(), Some("skipped"));
}

#[test]
fn without_either_the_first_numbered_list_is_the_plan() {
    let p = plan::parse("Nimbus release\n\n- loose bullet\n\n1. Tag it\n2. Build it\n\n1) A second list\n");
    assert_eq!(p.title, None);
    assert_eq!(titles(&p), ["Tag it", "Build it"]);
}

#[test]
fn a_fenced_example_and_a_chinese_heading_read_right() {
    let p = plan::parse("# 构建队列页\n\n## 步骤\n\n```md\n1. not a step\n```\n\n1. 读现有队列\n2. 写面板页\n   继续写第二行\n");
    assert_eq!(p.title.as_deref(), Some("构建队列页"));
    assert_eq!(titles(&p), ["读现有队列", "写面板页"]);
    assert_eq!(p.steps[1].note, "继续写第二行");
    let long = format!("# T\n\n## Plan\n\n1. {}\n", "长".repeat(200));
    let p = plan::parse(&long);
    assert!(p.steps[0].title.ends_with('…'));
    assert!(p.steps[0].title.len() <= 244);
}

// SPEC §progress.plan: a tab indents like four columns, for items and continuation prose alike.
#[test]
fn a_tab_indented_plan_keeps_its_tree_and_its_notes() {
    let p = plan::parse("# Plan\n## Steps\n- [ ] Parent\n\tParent note in a tab.\n\t- [ ] Child\n\t\tChild note.\n- [ ] Next\n");
    assert_eq!(titles(&p), ["Parent", "  Child", "Next"]);
    assert_eq!(p.steps[0].note, "Parent note in a tab.");
    assert_eq!(p.steps[0].steps[0].note, "Child note.");
    // A note deeper than the child's marker but short of its text still belongs to the child.
    let p = plan::parse("# Plan\n## Steps\n- [ ] Parent\n  - [ ] Child\n     Child detail.\n- [ ] Next\n");
    assert_eq!(p.steps[0].steps[0].note, "Child detail.");
    assert!(p.steps[0].note.is_empty());
}

// SPEC §progress.plan: only a fence of the same character, at least as long, closes a block.
#[test]
fn a_longer_fence_quotes_a_shorter_one_without_adding_steps() {
    let p = plan::parse("# Plan\n## Steps\n1. Write the guide\n   ````md\n   ```bash\n   - [ ] not a step\n   ```\n   2. still the example\n   ````\n2. Ship it\n");
    assert_eq!(titles(&p), ["Write the guide", "Ship it"]);
    assert!(p.steps[0].note.contains("- [ ] not a step\n```\n2. still the example\n````"), "{}", p.steps[0].note);
    // Outside a list, and with tildes around backticks.
    let p = plan::parse("# Plan\n\n````md\n```\n- [ ] not a step\n```\n````\n\n~~~\n```\n- [ ] nor this\n~~~\n\n- [ ] Real\n");
    assert_eq!(titles(&p), ["Real"]);
    // A run followed by text is an opening line's info string, never a close.
    let p = plan::parse("# Plan\n\n```\n``` still code\n- [ ] hidden\n```\n\n- [ ] Shown\n");
    assert_eq!(titles(&p), ["Shown"]);
}

// --- the handoff ------------------------------------------------------------------------------

#[tokio::test]
async fn handoff_renders_legacy_numbered_titles_once_and_labels_non_checkbox_states() {
    let (store, _dir) = open().await;
    store.create(atlas_task()).await.unwrap();
    let mut d = store.detail("t-1").await.unwrap();
    let first = &mut d.steps[0];
    first.title = format!("{} Read the plugin layer", first.id);
    first.state = "skipped".into();
    let text = handoff::render(&d, d.task.reported_at);
    assert!(text.contains("- ⊘ skipped 1 Read the plugin layer"), "{text}");
    assert!(!text.contains("1 1 Read"), "{text}");
    assert!(!text.contains("[-]"), "{text}");
    d.steps[0].state = "active".into();
    let text = handoff::render(&d, d.task.reported_at);
    assert!(text.contains("- ◐ active 1 Read the plugin layer"), "{text}");
    assert!(!text.contains("Under way: 1 1 Read"), "{text}");
}

#[tokio::test]
async fn the_handoff_says_where_the_work_is_what_holds_it_and_what_came_before() {
    let (store, _dir) = open().await;
    store.create(atlas_task()).await.unwrap();
    let mut done = change("1", "done");
    done.result = Some("A slot plus a router".into());
    done.commits = vec!["4c1e9a07".into()];
    let mut r = report(vec![done, change("2.1", "active")]);
    r.next = Some("Write the report transaction".into());
    r.caution = Some("One cargo build at a time".into());
    r.eta = Some("tonight".into());
    store.report("t-1", r).await.unwrap();
    let mut held = report(Vec::new());
    held.blocker = Some("Waiting for the schema review".into());
    store.report("t-1", held).await.unwrap();

    let d = store.detail("t-1").await.unwrap();
    let text = handoff::render(&d, d.task.reported_at + 60_000);
    assert!(text.starts_with("# Add a task progress module\n"), "{text}");
    assert!(text.contains("atlas · active · 1 of 3 steps finished · t-1"), "the completed count must not claim to be the current step: {text}");
    assert!(text.contains("Held up at 2.1 Schema: Waiting for the schema review"), "{text}");
    assert!(text.contains("- [x] 1 Read the plugin layer - A slot plus a router (4c1e9a07)"), "{text}");
    assert!(text.contains("  - ⊖ blocked 2.1 Schema - held up: Waiting for the schema review"), "{text}");
    assert!(text.contains("Next: Write the report transaction"));
    assert!(text.contains("Watch out: One cargo build at a time"));
    assert!(text.contains("Estimate: tonight (said by claude at"));
    assert!(text.contains("2.1 active -> blocked (Waiting for the schema review)"), "{text}");
    assert!(!text.contains("No report for"), "a minute is not quiet");

    let late = handoff::render(&d, d.task.reported_at + store::QUIET_MS + 1);
    assert!(late.contains("atlas · quiet ·"), "{late}");
    assert!(late.contains("> No report for 30 min"), "{late}");

    let (_slot, app, _dir2) = serving().await;
    call(&app, "POST", "/api/progress", Some(start_body())).await;
    let request = Request::builder().uri("/api/progress/t-1/handoff").body(Body::empty()).unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert!(response.headers()["content-type"].to_str().unwrap().starts_with("text/markdown"));
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20).await.unwrap();
    assert!(String::from_utf8_lossy(&bytes).contains("- [ ] 2.1 Drop stale ones"));
}

// ---- screenshots (SPEC §progress.images) -------------------------------------------------------

fn png(tag: &str) -> Vec<u8> {
    let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
    bytes.extend_from_slice(tag.as_bytes());
    bytes
}

fn shot(step: &str, bytes: Vec<u8>, caption: &str) -> store::ImageIn {
    store::ImageIn { step: step.into(), bytes, caption: caption.into(), source: "/work/shots/capture.png".into(), agent: "claude".into() }
}

#[tokio::test]
async fn a_screenshot_is_kept_under_its_project_and_task_beside_its_step() {
    let (store, dir) = open().await;
    store.create(atlas_task()).await.unwrap();
    let (img, again) = store.add_image("t-1", shot("2.1", png("schema"), "the schema migrated")).await.unwrap();
    assert!(!again);
    assert_eq!((img.step.as_str(), img.mime.as_str()), ("2.1", "image/png"));
    assert!(img.name.starts_with("2.1-") && img.name.ends_with(".png"), "{}", img.name);
    let expected = dir.join("atlas").join("t-1").join("images").join(&img.name);
    assert_eq!(PathBuf::from(&img.path), expected);
    assert_eq!(std::fs::read(&expected).unwrap(), png("schema"));

    // The same capture again is the same image; a new caption is all it can change.
    let (same, again) = store.add_image("t-1", shot("2.1", png("schema"), "")).await.unwrap();
    assert!(again);
    assert_eq!(same.caption, "the schema migrated");
    let (same, _) = store.add_image("t-1", shot("2.1", png("schema"), "schema v1 in place")).await.unwrap();
    assert_eq!(same.caption, "schema v1 in place");

    let d = store.detail("t-1").await.unwrap();
    assert_eq!(d.images.len(), 1);
    assert_eq!(d.reports.iter().filter(|r| r.kind == "image").count(), 1);
    let (mime, path) = store.image_file("t-1", &img.name).await.unwrap();
    assert_eq!((mime.as_str(), path), ("image/png", expected.clone()));
    let handoff = store.handoff("t-1").await.unwrap();
    assert!(handoff.contains(&format!("- 2.1 Schema: {} - schema v1 in place", expected.display())), "{handoff}");
    assert!(handoff.contains("screenshot for 2.1 (the schema migrated)"), "{handoff}");
    store.close().await;
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn a_screenshot_must_be_an_image_of_a_step_the_task_has() {
    let (store, dir) = open().await;
    store.create(atlas_task()).await.unwrap();
    let svg = b"<svg xmlns='http://www.w3.org/2000/svg'><script>alert(1)</script></svg>".to_vec();
    assert!(matches!(store.add_image("t-1", shot("1", svg, "")).await, Err(ProgressError::Invalid(_))));
    assert!(matches!(store.add_image("t-1", shot("9", png("x"), "")).await, Err(ProgressError::NotFound(_))));
    assert!(matches!(store.add_image("t-1", shot("../1", png("x"), "")).await, Err(ProgressError::Invalid(_))));
    assert!(matches!(store.add_image("t-7", shot("1", png("x"), "")).await, Err(ProgressError::NotFound(_))));
    assert!(matches!(store.image_file("t-1", "../progress.db").await, Err(ProgressError::NotFound(_))));
    assert!(!dir.join("atlas").exists(), "a refused capture writes nothing");
    store.close().await;
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn deleting_a_task_removes_its_screenshots_and_nothing_beside_them() {
    let (store, dir) = open().await;
    store.create(atlas_task()).await.unwrap();
    store.create(atlas_task()).await.unwrap();
    let (gone, _) = store.add_image("t-1", shot("1", png("first"), "")).await.unwrap();
    let (kept, _) = store.add_image("t-2", shot("1", png("second"), "")).await.unwrap();
    let foreign = dir.join("atlas").join("t-1").join("notes.txt");
    std::fs::write(&foreign, "the owner's own file").unwrap();
    store.delete("t-1").await.unwrap();
    assert!(!PathBuf::from(&gone.path).exists());
    assert!(!dir.join("atlas").join("t-1").join("images").exists(), "the emptied folder goes");
    assert!(foreign.exists(), "a file the store did not write stays");
    assert!(PathBuf::from(&kept.path).exists(), "another task's screenshot stays");
    store.close().await;
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn the_image_routes_take_a_large_capture_and_serve_it_back_as_an_image() {
    let (_slot, app, dir) = serving().await;
    assert_eq!(call(&app, "POST", "/api/progress", Some(start_body())).await.0, 200);
    // Every route sits under the gateway's 2 MiB limit, as build_app folds it.
    let app = app.layer(axum::extract::DefaultBodyLimit::max(2 * 1024 * 1024));
    let upload = |bytes: Vec<u8>, query: &str| {
        Request::builder().method("POST").uri(format!("/api/progress/t-1/images?{query}")).body(Body::from(bytes)).unwrap()
    };
    let mut big = png("large");
    big.resize(3 * 1024 * 1024, 0);
    let response = app.clone().oneshot(upload(big.clone(), "step=2.1&caption=%E7%99%BB%E5%BD%95&agent=rule-sync")).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body: Value = serde_json::from_slice(&axum::body::to_bytes(response.into_body(), 1 << 20).await.unwrap()).unwrap();
    assert_eq!(body["image"]["caption"], "登录");
    let name = body["image"]["name"].as_str().unwrap().to_string();

    let response = app.clone().oneshot(Request::builder().uri(format!("/api/progress/t-1/images/{name}")).body(Body::empty()).unwrap()).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["content-type"], "image/png");
    assert_eq!(response.headers()["x-content-type-options"], "nosniff");
    assert_eq!(axum::body::to_bytes(response.into_body(), 1 << 23).await.unwrap().len(), big.len());

    let mut huge = png("huge");
    huge.resize(image::IMAGE_MAX + 128 * 1024, 0);
    assert_eq!(app.clone().oneshot(upload(huge, "step=1")).await.unwrap().status(), StatusCode::PAYLOAD_TOO_LARGE);

    let (status, detail) = call(&app, "GET", "/api/progress/t-1", None).await;
    assert_eq!(status, 200);
    assert_eq!(detail["images"].as_array().map(Vec::len), Some(1));
    assert_eq!(call(&app, "GET", "/api/progress/t-1/images/..%2Fprogress.db", None).await.0, 404);
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn a_removed_screenshot_leaves_the_record_and_its_file_goes_with_it() {
    let (store, dir) = open().await;
    store.create(atlas_task()).await.unwrap();
    let (old, _) = store.add_image("t-1", shot("2.1", png("old"), "the old login screen")).await.unwrap();
    let (kept, _) = store.add_image("t-1", shot("2.1", png("new"), "the new login screen")).await.unwrap();
    let old_file = PathBuf::from(&old.path);
    assert!(old_file.exists());

    let removed = store.remove_image("t-1", &old.name, "claude").await.unwrap();
    assert_eq!((removed.name.as_str(), removed.step.as_str()), (old.name.as_str(), "2.1"));
    assert!(!old_file.exists(), "the kept file goes with its row");
    assert!(PathBuf::from(&kept.path).exists(), "the capture that replaces it stays");

    let d = store.detail("t-1").await.unwrap();
    let names: Vec<&str> = d.images.iter().map(|i| i.name.as_str()).collect();
    assert_eq!(names, [kept.name.as_str()]);
    assert_eq!(d.reports[0].kind, "image-removed", "the record says it was removed, newest first");
    assert_eq!(d.reports[0].body["imageRemoved"]["caption"], "the old login screen");
    assert!(matches!(store.image_file("t-1", &old.name).await, Err(ProgressError::NotFound(_))));
    assert!(matches!(store.remove_image("t-1", &old.name, "claude").await, Err(ProgressError::NotFound(_))), "a second removal finds nothing");
    assert!(matches!(store.remove_image("t-1", "../progress.db", "claude").await, Err(ProgressError::NotFound(_))));

    let handoff = store.handoff("t-1").await.unwrap();
    assert!(handoff.contains("removed screenshot for 2.1 (the old login screen)"), "{handoff}");
    assert!(!handoff.contains(&old.path), "{handoff}");
    store.close().await;
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn a_screenshot_reattached_after_removal_commits_keeps_its_bytes() {
    let (writer, dir) = open().await;
    writer.create(atlas_task()).await.unwrap();
    let (old, _) = writer.add_image("t-1", shot("2.1", png("capture"), "")).await.unwrap();
    let database = dir.join("progress.db");
    let committed = Arc::new(tokio::sync::Notify::new());
    let resume = Arc::new(std::sync::Barrier::new(2));
    let notice = {
        let (committed, resume) = (committed.clone(), resume.clone());
        Arc::new(move || {
            committed.notify_one();
            resume.wait();
        })
    };
    let remover = Store::open(&database, Some(notice)).await.unwrap();
    let runtime = tokio::runtime::Handle::current();
    let remove = tokio::task::spawn_blocking(move || runtime.block_on(async move {
        let removed = remover.remove_image("t-1", &old.name, "agent").await;
        remover.close().await;
        removed
    }));
    committed.notified().await;
    // A second gateway writes the same content after the removal is visible and before
    // its caller returns. Finishing that older removal must never delete the newer copy.
    let added = writer.add_image("t-1", shot("2.1", png("capture"), "reattached")).await;
    resume.wait();
    remove.await.unwrap().unwrap();
    let (kept, again) = added.unwrap();
    assert!(!again);
    let (_, path) = writer.image_file("t-1", &kept.name).await.unwrap();
    assert_eq!(std::fs::read(path).expect("the reattached row must have a file"), png("capture"));
    writer.close().await;
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn the_image_route_removes_one_screenshot_and_answers_a_second_removal_unknown() {
    let (_slot, app, dir) = serving().await;
    assert_eq!(call(&app, "POST", "/api/progress", Some(start_body())).await.0, StatusCode::OK);
    let upload = Request::builder()
        .method("POST")
        .uri("/api/progress/t-1/images?step=2.1&caption=login&agent=rule-sync")
        .body(Body::from(png("v1")))
        .unwrap();
    let response = app.clone().oneshot(upload).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body: Value = serde_json::from_slice(&axum::body::to_bytes(response.into_body(), 1 << 20).await.unwrap()).unwrap();
    let name = body["image"]["name"].as_str().unwrap().to_string();
    let uri = format!("/api/progress/t-1/images/{name}");

    let (status, removed) = call(&app, "DELETE", &format!("{uri}?agent=rule-sync"), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(removed["image"]["name"], name.as_str());
    assert_eq!(call(&app, "GET", &uri, None).await.0, StatusCode::NOT_FOUND);
    let (_, detail) = call(&app, "GET", "/api/progress/t-1", None).await;
    assert_eq!(detail["images"].as_array().map(Vec::len), Some(0));

    let (status, again) = call(&app, "DELETE", &uri, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(again["code"], "progress.unknown");
    let _ = std::fs::remove_dir_all(dir);
}

// ---- the checkout as git reads it now (SPEC §progress.handoff) -----------------------------------

/// A repository on `main` with one commit, one modified file and one untracked file.
/// Returns the repository's path and the short hash of its commit.
fn repo_with_changes(dir: &std::path::Path) -> (PathBuf, String) {
    let repo = dir.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    git_in(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("a.txt"), "one\n").unwrap();
    git_in(&repo, &["add", "."]);
    git_in(&repo, &["commit", "-q", "-m", "first"]);
    let head = git_in(&repo, &["rev-parse", "--short", "HEAD"]);
    std::fs::write(repo.join("a.txt"), "two\n").unwrap();
    std::fs::write(repo.join("b.txt"), "new\n").unwrap();
    (repo, head)
}

#[tokio::test]
async fn the_handoff_says_what_git_reads_in_the_checkout_now() {
    let (store, dir) = open().await;
    let (repo, head) = repo_with_changes(&dir);
    let mut task = atlas_task();
    task.checkout = repo.display().to_string();
    task.branch = "main".into();
    store.create(task).await.unwrap();
    let text = store.handoff("t-1").await.unwrap();
    assert!(text.contains(&format!("Checkout now: on `main` at {head}, 2 uncommitted or untracked files")), "{text}");
    assert!(text.contains("> The checkout has 2 uncommitted or untracked files, which this record does not cover."), "{text}");
    assert!(!text.contains("records branch"), "{text}");
}

#[tokio::test]
async fn a_recorded_branch_the_checkout_is_not_on_is_named() {
    let (store, dir) = open().await;
    let (repo, _) = repo_with_changes(&dir);
    let mut task = atlas_task();
    task.checkout = repo.display().to_string();
    task.branch = "drc/main".into();
    store.create(task).await.unwrap();
    let text = store.handoff("t-1").await.unwrap();
    assert!(text.contains("> The task records branch `drc/main`, but the checkout is on `main`."), "{text}");
}

#[tokio::test]
async fn a_clean_detached_checkout_says_so_and_a_missing_one_says_it_is_not_readable() {
    let (store, dir) = open().await;
    let (repo, head) = repo_with_changes(&dir);
    git_in(&repo, &["checkout", "-q", "--", "a.txt"]);
    std::fs::remove_file(repo.join("b.txt")).unwrap();
    git_in(&repo, &["checkout", "-q", "--detach"]);
    let mut task = atlas_task();
    task.checkout = repo.display().to_string();
    store.create(task).await.unwrap();
    let text = store.handoff("t-1").await.unwrap();
    assert!(text.contains(&format!("Checkout now: detached at {head}, clean")), "{text}");
    assert!(!text.contains("uncommitted"), "{text}");

    let mut gone = atlas_task();
    gone.checkout = dir.join("gone").display().to_string();
    store.create(gone).await.unwrap();
    let text = store.handoff("t-2").await.unwrap();
    assert!(text.contains("Checkout now: not readable here"), "{text}");

    // A task that names no checkout has nothing to read, so the header says nothing about one.
    store.create(atlas_task()).await.unwrap();
    let text = store.handoff("t-3").await.unwrap();
    assert!(!text.contains("Checkout now"), "{text}");
}

// ---- reported commits (SPEC §progress.commits) ---------------------------------------------------

fn git_in(dir: &std::path::Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=Atlas Test", "-c", "user.email=atlas@example.invalid", "-c", "commit.gpgsign=false"])
        .args(args)
        .output()
        .expect("git runs");
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

#[tokio::test]
async fn a_reported_commit_opens_where_git_has_it_and_from_its_copy_once_gone() {
    let (_slot, app, dir) = serving().await;
    let repo = dir.join("atlas-repo");
    std::fs::create_dir_all(&repo).unwrap();
    git_in(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("store.rs"), "fn schema() {}\n").unwrap();
    git_in(&repo, &["add", "."]);
    git_in(&repo, &["commit", "-q", "-m", "feat(store): add the schema"]);
    git_in(&repo, &["switch", "-q", "-c", "feature"]);
    std::fs::write(repo.join("store.rs"), "fn schema() {}\nfn report() {}\n").unwrap();
    git_in(&repo, &["commit", "-q", "-am", "feat(store): the report transaction"]);
    let rev = git_in(&repo, &["rev-parse", "--short", "HEAD"]);
    git_in(&repo, &["switch", "-q", "main"]);

    // The task's own checkout has the commit, on a branch its HEAD does not hold.
    let mut body = start_body();
    body["checkout"] = json!(repo.display().to_string());
    assert_eq!(call(&app, "POST", "/api/progress", Some(body)).await.0, 200);
    let report = json!({ "agent": "rule-sync", "steps": [{ "id": "1", "state": "done", "commits": [rev] }] });
    assert_eq!(call(&app, "POST", "/api/progress/t-1/report", Some(report)).await.0, 200);
    let (status, got) = call(&app, "GET", &format!("/api/progress/t-1/commits/{rev}"), None).await;
    assert_eq!(status, 200, "{got}");
    assert_eq!(got["state"], "here");
    assert_eq!(got["commit"]["subject"], "feat(store): the report transaction");
    assert!(got["commit"]["patch"].as_str().unwrap().contains("+fn report() {}"));
    assert_eq!(got["placement"]["head"], "main");
    assert_eq!(got["placement"]["inHead"], false);
    assert_eq!(got["placement"]["branches"][0]["name"], "feature");

    // A commit no step reported is not looked up.
    let main_rev = git_in(&repo, &["rev-parse", "--short", "main"]);
    assert_eq!(call(&app, "GET", &format!("/api/progress/t-1/commits/{main_rev}"), None).await.0, 404);
    assert_eq!(call(&app, "GET", "/api/progress/t-1/commits/HEAD", None).await.0, 400);

    // The checkout moved: another task of the same project still knows where git has it.
    let mut moved = start_body();
    moved["checkout"] = json!(dir.join("removed-worktree").display().to_string());
    assert_eq!(call(&app, "POST", "/api/progress", Some(moved)).await.0, 200);
    let report = json!({ "agent": "rule-sync", "steps": [{ "id": "1", "state": "done", "commits": [rev] }] });
    assert_eq!(call(&app, "POST", "/api/progress/t-2/report", Some(report)).await.0, 200);
    let (_, got) = call(&app, "GET", &format!("/api/progress/t-2/commits/{rev}"), None).await;
    assert_eq!(got["state"], "elsewhere", "{got}");
    assert_eq!(got["searched"][0]["present"], false);

    // Squash-merged and deleted: the copy kept when it was seen answers, and the squash (its
    // subject with the pull request a squash merge appends) is offered in its place. The suffix
    // also keeps the squash from being byte-for-byte the same commit within the same second.
    git_in(&repo, &["merge", "-q", "--squash", "feature"]);
    git_in(&repo, &["commit", "-q", "-m", "feat(store): the report transaction (#12)"]);
    git_in(&repo, &["branch", "-q", "-D", "feature"]);
    git_in(&repo, &["reflog", "expire", "--expire=now", "--all"]);
    git_in(&repo, &["gc", "-q", "--prune=now"]);
    let (_, got) = call(&app, "GET", &format!("/api/progress/t-1/commits/{rev}"), None).await;
    assert_eq!(got["state"], "saved", "{got}");
    assert_eq!(got["commit"]["subject"], "feat(store): the report transaction");
    assert!(got["savedAt"].as_i64().is_some());
    let squash = git_in(&repo, &["rev-parse", "HEAD"]);
    assert_eq!(got["similar"][0]["hash"], squash);
    let _ = std::fs::remove_dir_all(dir);
}
