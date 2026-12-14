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

//! The /api/progress routes (SPEC §progress.api).
//!
//! - `GET /api/progress[?archived=1]`: every task as a list row, with the gateway's clock and
//!   the quiet threshold, so the page reads "quiet" against the same time the store wrote.
//! - `POST /api/progress`: start a task from its plan.
//! - `GET /api/progress/{id}`: one task - its steps, documents and newest reports.
//! - `GET /api/progress/{id}/doc?path=`: one document's snapshot beside the file as it is now.
//! - `GET /api/progress/{id}/handoff`: the task as the Markdown the next agent reads.
//! - `POST /api/progress/{id}/report`: one report (SPEC §progress.report).
//! - `POST /api/progress/{id}/state`: pause, resume, finish or archive by hand.
//! - `POST /api/progress/{id}/images?step=&caption=&source=&agent=`: keep a screenshot for one
//!   step; the body is the image file itself (SPEC §progress.images).
//! - `GET /api/progress/{id}/images/{name}`: one kept screenshot.
//! - `DELETE /api/progress/{id}/images/{name}?agent=`: remove one kept screenshot; the record
//!   says so (SPEC §progress.images).
//! - `GET /api/progress/{id}/commits/{rev}`: a commit a step reported - what it changed and
//!   where it is now, or the copy kept when it was reported (SPEC §progress.commits).
//! - `DELETE /api/progress/{id}`: forget a task and everything it kept.
//!
//! The caller merges this router into the extra tree BEFORE build_app folds it under the
//! loopback guard and the plugin boundary, like every plugin's routes.

use std::collections::HashMap;
use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::Router;
use serde_json::{json, Value};

use swiss_host::reply::{admin_error, admin_error_code, admin_json, NodeBody};

use super::commits;
use super::image::IMAGE_MAX;
use super::store::{self, ImageIn, NewTask, ProgressError, ReportIn, Store};
use super::ProgressSlot;

pub fn mount(slot: Arc<ProgressSlot>) -> Router<()> {
    Router::new()
        .route("/api/progress", get(list).post(create))
        .route("/api/progress/{id}", get(detail).delete(remove))
        .route("/api/progress/{id}/doc", get(doc))
        .route("/api/progress/{id}/open-link", post(open_link))
        .route("/api/progress/{id}/handoff", get(handoff))
        .route("/api/progress/{id}/report", post(report))
        .route("/api/progress/{id}/state", post(set_state))
        // A screenshot is larger than any JSON request; this route alone lifts the limit.
        .route("/api/progress/{id}/images", post(add_image).layer(DefaultBodyLimit::max(IMAGE_MAX + 64 * 1024)))
        .route("/api/progress/{id}/images/{name}", get(image_file).delete(remove_image))
        .route("/api/progress/{id}/commits/{rev}", get(commit))
        .with_state(slot)
}

/// The defensive branch: the boundary answers a stopped plugin first, but a mounted router
/// never assumes its mounter.
fn not_running() -> Response {
    admin_error_code(StatusCode::SERVICE_UNAVAILABLE, "progress.off", "the progress plugin is not running")
}

// The Err is the refusal a handler returns as is, built once at the one place it happens.
#[allow(clippy::result_large_err)]
fn store_of(slot: &ProgressSlot) -> Result<Arc<Store>, Response> {
    slot.current().ok_or_else(not_running)
}

fn refusal(err: ProgressError) -> Response {
    match err {
        ProgressError::NotFound(m) => admin_error_code(StatusCode::NOT_FOUND, "progress.unknown", &m),
        ProgressError::Invalid(m) => admin_error_code(StatusCode::BAD_REQUEST, "progress.invalid", &m),
        // The reporter's view is stale: it gets the step as it stands, to report again from.
        ProgressError::Conflict { step, rev, message } => admin_json(
            StatusCode::CONFLICT,
            json!({ "error": message, "code": "progress.moved", "step": step, "rev": rev }),
        ),
        ProgressError::Store(m) => admin_error(StatusCode::INTERNAL_SERVER_ERROR, &m),
    }
}

/// A JSON body into one of the store's inputs; unknown fields are refused by name.
#[allow(clippy::result_large_err)]
fn parse<T: serde::de::DeserializeOwned>(body: Value) -> Result<T, Response> {
    serde_json::from_value(body).map_err(|err| admin_error_code(StatusCode::BAD_REQUEST, "progress.invalid", &format!("invalid request: {err}")))
}

fn detail_json(d: &store::Detail) -> Value {
    json!({
        "now": store::now_ms(),
        "quietMs": store::QUIET_MS,
        "task": d.task,
        "summary": d.summary(),
        "steps": d.steps,
        "docs": d.docs,
        "images": d.images,
        "reports": d.reports,
        "reportsTotal": d.reports_total,
    })
}

async fn list(State(slot): State<Arc<ProgressSlot>>, Query(q): Query<HashMap<String, String>>) -> Response {
    let store = match store_of(&slot) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let archived = q.get("archived").is_some_and(|v| v == "1" || v == "true");
    match store.list(archived).await {
        Ok(tasks) => admin_json(StatusCode::OK, json!({ "now": store::now_ms(), "quietMs": store::QUIET_MS, "tasks": tasks })),
        Err(err) => refusal(err),
    }
}

async fn create(State(slot): State<Arc<ProgressSlot>>, NodeBody(body): NodeBody) -> Response {
    let store = match store_of(&slot) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let input: NewTask = match parse(body) {
        Ok(i) => i,
        Err(r) => return r,
    };
    match store.create_with_retry(input).await {
        Ok((d, retry)) => {
            let mut body = detail_json(&d);
            body["retry"] = json!(retry);
            admin_json(StatusCode::OK, body)
        }
        Err(err) => refusal(err),
    }
}

async fn detail(State(slot): State<Arc<ProgressSlot>>, Path(id): Path<String>) -> Response {
    let store = match store_of(&slot) {
        Ok(s) => s,
        Err(r) => return r,
    };
    match store.detail(&id).await {
        Ok(d) => admin_json(StatusCode::OK, detail_json(&d)),
        Err(err) => refusal(err),
    }
}

async fn doc(
    State(slot): State<Arc<ProgressSlot>>,
    Path(id): Path<String>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let store = match store_of(&slot) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let Some(path) = q.get("path").filter(|p| !p.trim().is_empty()) else {
        return admin_error_code(StatusCode::BAD_REQUEST, "progress.invalid", "name the document: ?path=");
    };
    match store.doc(&id, path).await {
        Ok(v) => admin_json(StatusCode::OK, v),
        Err(err) => refusal(err),
    }
}

async fn handoff(State(slot): State<Arc<ProgressSlot>>, Path(id): Path<String>, Query(q): Query<HashMap<String, String>>) -> Response {
    let store = match store_of(&slot) {
        Ok(s) => s,
        Err(r) => return r,
    };
    if q.get("documents").is_some_and(|v| v != "0" && v != "1") {
        return admin_error_code(StatusCode::BAD_REQUEST, "progress.invalid", "documents must be 0 or 1");
    }
    match store.handoff_with_documents(&id, q.get("documents").is_none_or(|v| v == "1")).await {
        Ok(text) => (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "text/markdown; charset=utf-8"), (header::CACHE_CONTROL, "no-store")],
            text,
        )
            .into_response(),
        Err(err) => refusal(err),
    }
}

async fn add_image(
    State(slot): State<Arc<ProgressSlot>>,
    Path(id): Path<String>,
    Query(q): Query<HashMap<String, String>>,
    body: Bytes,
) -> Response {
    let store = match store_of(&slot) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let text = |key: &str| q.get(key).cloned().unwrap_or_default();
    let input = ImageIn { step: text("step"), bytes: body.to_vec(), caption: text("caption"), source: text("source"), agent: text("agent") };
    match store.add_image(&id, input).await {
        Ok((image, again)) => admin_json(StatusCode::OK, json!({ "image": image, "again": again })),
        Err(err) => refusal(err),
    }
}

/// A kept screenshot, served as the image it was checked to be. Its name carries its content
/// hash, so a browser may keep it as long as it likes.
async fn image_file(State(slot): State<Arc<ProgressSlot>>, Path((id, name)): Path<(String, String)>) -> Response {
    let store = match store_of(&slot) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (mime, path) = match store.image_file(&id, &name).await {
        Ok(found) => found,
        Err(err) => return refusal(err),
    };
    let shown = path.display().to_string();
    match tokio::task::spawn_blocking(move || super::image::read(&path)).await.ok().flatten() {
        Some(bytes) => (
            StatusCode::OK,
            [
                (header::CONTENT_TYPE, mime),
                (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_string()),
                (header::CACHE_CONTROL, "private, max-age=31536000, immutable".to_string()),
            ],
            bytes,
        )
            .into_response(),
        None => admin_error_code(StatusCode::NOT_FOUND, "progress.imageGone", &format!("the kept file is gone: {shown}")),
    }
}

/// Remove one kept screenshot: its row and copy go, and the record says so (SPEC §progress.images).
async fn remove_image(State(slot): State<Arc<ProgressSlot>>, Path((id, name)): Path<(String, String)>, Query(q): Query<HashMap<String, String>>) -> Response {
    let store = match store_of(&slot) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let agent = q.get("agent").cloned().unwrap_or_default();
    match store.remove_image(&id, &name, &agent).await {
        Ok(image) => admin_json(StatusCode::OK, json!({ "ok": true, "image": image })),
        Err(err) => refusal(err),
    }
}

/// Resolve only a link the reader clicked in the exact reported page snapshot.
async fn open_link(State(slot): State<Arc<ProgressSlot>>, Path(id): Path<String>, NodeBody(body): NodeBody) -> Response {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct LinkIn { path: String, sha256: String, href: String }
    let store = match store_of(&slot) { Ok(s) => s, Err(r) => return r };
    let input: LinkIn = match parse(body) { Ok(i) => i, Err(r) => return r };
    let saved = match store.doc(&id, &input.path).await { Ok(d) => d, Err(e) => return refusal(e) };
    if saved["doc"]["role"] != "page" || saved["doc"]["sha256"] != input.sha256
        || input.href.is_empty() || !saved["text"].as_str().is_some_and(|s| contains_entry(s, &input.href)) {
        return admin_error_code(StatusCode::BAD_REQUEST, "progress.linkChanged", "the link is not in this saved task page; refresh and try again");
    }
    match resolve_entry_href(&input.href) {
        Ok(url) => {
            let Some(opener) = &slot.link_opener else {
                return admin_error_code(StatusCode::SERVICE_UNAVAILABLE, "progress.linkUnavailable", "no browser opener is available");
            };
            if opener(&url).is_err() {
                return admin_error_code(StatusCode::BAD_REQUEST, "progress.linkUnavailable", "the entry could not be opened in a browser");
            }
            let mut response = admin_json(StatusCode::OK, json!({ "opened": true }));
            response.headers_mut().insert(header::CACHE_CONTROL, axum::http::HeaderValue::from_static("no-store"));
            response
        }
        Err((code, message)) => admin_error_code(StatusCode::BAD_REQUEST, code, &message),
    }
}

/// Why a link carrying a reference was refused before anything was resolved.
const NOT_LOCAL: &str = "a link with a credential reference opens only on this machine: use 127.0.0.1, ::1 or localhost";

/// A resolved credential may only travel to this machine. The gateway cannot tell a reader's
/// click from a direct API call by any local agent, so the destination is the boundary: a page
/// that asks for `https://elsewhere/?k=${secret://...}` would otherwise send the value off the
/// machine, into that server's logs and the browser history. Every documented entry is a local
/// demo instance, so nothing legitimate needs more.
fn loopback_only(url: &str) -> Result<(), String> {
    let base = url.split(['?', '#']).next().unwrap_or("");
    let uri = base.parse::<axum::http::Uri>().map_err(|_| NOT_LOCAL.to_string())?;
    let local = matches!(uri.scheme_str(), Some("http" | "https"))
        && uri.host().is_some_and(swiss_host::local_only::is_loopback_name)
        && !uri.authority().is_some_and(|a| a.as_str().contains('@'));
    if local { Ok(()) } else { Err(NOT_LOCAL.into()) }
}

fn contains_entry(text: &str, href: &str) -> bool {
    if text.contains(href) { return true; }
    // CommonMark removes escaped punctuation and decodes ampersands; markdown-it also
    // percent-encodes UTF-8 destinations. Preserve existing ASCII percent escapes verbatim.
    let Ok(escape) = regex::Regex::new(r"\\([[:punct:]])") else { return false };
    let unescaped = escape.replace_all(text, "$1").replace("&amp;", "&");
    let mut normalized = String::new();
    for byte in unescaped.bytes() {
        if byte.is_ascii() { normalized.push(byte as char); }
        else { normalized.push_str(&format!("%{byte:02X}")); }
    }
    normalized.contains(href)
}

/// The href with its references resolved, or the refusal's `(code, message)`.
fn resolve_entry_href(href: &str) -> Result<String, (&'static str, String)> {
    const UNAVAILABLE: &str = "progress.linkUnavailable";
    let unavailable = |m: &str| (UNAVAILABLE, m.to_string());
    let pattern = regex::Regex::new(r"\$\{[^}]*\}").map_err(|_| unavailable("cannot read entry references"))?;
    let query = href.find('?').filter(|q| href.find('#').is_none_or(|f| *q < f));
    let referenced = pattern.is_match(href);
    // Everything before the query is literal, so the destination is checked before the vault
    // is touched. A reference placed there is refused by the loop below with its own reason.
    if let Some(q) = query.filter(|_| referenced) {
        if !href[..q].contains("${") {
            loopback_only(&href[..q]).map_err(|m| ("progress.linkNotLocal", m))?;
        }
    }
    let mut expanded = String::new();
    let mut at = 0;
    for reference in pattern.find_iter(href) {
        query.filter(|q| *q < reference.start()).ok_or_else(|| unavailable("entry references belong in query values"))?;
        expanded.push_str(&href[at..reference.start()]);
        let prefix = expanded.split_once('?').map(|(_, q)| q).unwrap_or("");
        if !prefix.rsplit('&').next().unwrap_or("").contains('=') || prefix.contains('#') {
            return Err(unavailable("entry references belong in query values"));
        }
        let (value, _) = swiss_core::secure::refs::resolve_strict_collect(reference.as_str()).map_err(|m| (UNAVAILABLE, m))?;
        for byte in value.bytes() {
            if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) { expanded.push(byte as char); }
            else { expanded.push_str(&format!("%{byte:02X}")); }
        }
        at = reference.end();
    }
    expanded.push_str(&href[at..]);
    if expanded.contains("${") { return Err(unavailable("the entry reference is malformed")); }
    let url = resolved_link(&expanded, |s| Ok(s.into())).map_err(|m| (UNAVAILABLE, m))?;
    // The same check on the final URL, so no later edit above can let a value leave the machine.
    if referenced {
        loopback_only(&url).map_err(|m| ("progress.linkNotLocal", m))?;
    }
    Ok(url)
}

fn resolved_link(href: &str, resolve: impl FnOnce(&str) -> Result<String, String>) -> Result<String, String> {
    let url = resolve(href)?;
    let uri = url.split('#').next().unwrap_or("").parse::<axum::http::Uri>().map_err(|_| "the task link is not a valid HTTP(S) URL")?;
    if !matches!(uri.scheme_str(), Some("http" | "https")) || uri.host().is_none()
        || uri.authority().is_some_and(|a| a.as_str().contains('@')) || url.chars().any(char::is_control) {
        return Err("the task link must be an HTTP(S) URL without userinfo".into());
    }
    Ok(url)
}


async fn report(State(slot): State<Arc<ProgressSlot>>, Path(id): Path<String>, NodeBody(body): NodeBody) -> Response {
    let store = match store_of(&slot) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let input: ReportIn = match parse(body) {
        Ok(i) => i,
        Err(r) => return r,
    };
    let revs: Vec<String> = input.steps.iter().flat_map(|c| c.commits.iter().cloned()).collect();
    match store.report(&id, input).await {
        Ok((d, retry)) => {
            if !revs.is_empty() && !retry {
                // While the checkout surely has them: a rebase, a squash merge or a removed
                // worktree may take them away later.
                tokio::spawn(keep_commits(store.clone(), id.clone(), revs));
            }
            let mut v = detail_json(&d);
            v["retry"] = json!(retry);
            admin_json(StatusCode::OK, v)
        }
        Err(err) => refusal(err),
    }
}

/// Keep a copy of each reported commit git can show now; one it cannot show is left for the
/// reader's own lookup to report.
async fn keep_commits(store: Arc<Store>, id: String, revs: Vec<String>) {
    for rev in revs {
        let rev = rev.trim().to_ascii_lowercase();
        if !commits::rev_ok(&rev) || matches!(store.saved_commit(&id, &rev).await, Ok(Some(_))) {
            continue;
        }
        let Ok((_, places)) = store.commit_places(&id, &rev).await else { continue };
        if let (Some(found), _) = commits::find(&places, &rev).await {
            let _ = store.save_commit(&id, &rev, &found.detail).await;
        }
    }
}

/// A reported commit: git's view when a place the project was worked in still has it, else the
/// copy kept when it was reported, with any commit that now carries its subject.
async fn commit(State(slot): State<Arc<ProgressSlot>>, Path((id, rev)): Path<(String, String)>) -> Response {
    let store = match store_of(&slot) {
        Ok(s) => s,
        Err(r) => return r,
    };
    if !commits::rev_ok(&rev) {
        return admin_error_code(StatusCode::BAD_REQUEST, "progress.invalid", "a commit is named by its hash: 4 to 64 hex digits");
    }
    let (checkout, places) = match store.commit_places(&id, &rev).await {
        Ok(found) => found,
        Err(err) => return refusal(err),
    };
    let (found, searched) = commits::find(&places, &rev).await;
    if let Some(found) = found {
        let _ = store.save_commit(&id, &rev, &found.detail).await;
        let here = !checkout.is_empty() && found.checkout == std::path::Path::new(&checkout);
        return admin_json(
            StatusCode::OK,
            json!({
                "rev": rev,
                "state": if here { "here" } else { "elsewhere" },
                "checkout": found.checkout.display().to_string(),
                "commit": found.detail,
                "placement": found.placement,
                "searched": searched,
            }),
        );
    }
    let saved = store.saved_commit(&id, &rev).await.ok().flatten();
    let (subject, hash) = saved.as_ref().map(|(v, _)| (v["subject"].as_str().unwrap_or(""), v["hash"].as_str().unwrap_or(""))).unwrap_or_default();
    let similar = commits::same_subject(&places, subject, if hash.is_empty() { &rev } else { hash }).await;
    let body = match &saved {
        Some((detail, at)) => json!({ "rev": rev, "state": "saved", "commit": detail, "savedAt": at, "similar": similar, "searched": searched }),
        None => json!({ "rev": rev, "state": "missing", "commit": null, "similar": similar, "searched": searched }),
    };
    admin_json(StatusCode::OK, body)
}

async fn set_state(State(slot): State<Arc<ProgressSlot>>, Path(id): Path<String>, NodeBody(body): NodeBody) -> Response {
    let store = match store_of(&slot) {
        Ok(s) => s,
        Err(r) => return r,
    };
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct StateIn {
        state: String,
        #[serde(default)]
        agent: String,
    }
    let input: StateIn = match parse(body) {
        Ok(input) => input,
        Err(response) => return response,
    };
    match store.set_state(&id, &input.state, &input.agent).await {
        Ok(d) => admin_json(StatusCode::OK, detail_json(&d)),
        Err(err) => refusal(err),
    }
}

async fn remove(State(slot): State<Arc<ProgressSlot>>, Path(id): Path<String>) -> Response {
    let store = match store_of(&slot) {
        Ok(s) => s,
        Err(r) => return r,
    };
    match store.delete(&id).await {
        Ok(()) => admin_json(StatusCode::OK, json!({ "ok": true })),
        Err(err) => refusal(err),
    }
}

#[cfg(test)]
mod link_tests {
    use super::{contains_entry, resolved_link, resolve_entry_href};

    #[test]
    fn the_route_resolves_real_vault_references_and_encodes_the_query_value() {
        // An invented default exercises the real resolver without changing the shared vault.
        let href = "http://127.0.0.1:3082/?token=${secret://progress-entry-fixture-absent:fixture+a&b#c}";
        assert_eq!(resolve_entry_href(href).unwrap(), "http://127.0.0.1:3082/?token=fixture%2Ba%26b%23c");
        assert!(resolve_entry_href("http://127.0.0.1:3082/?token=${secret://progress-entry-missing-no-default}").is_err());
        assert!(contains_entry(r"[Demo](http://127.0.0.1/my\(demo\)%20v2?token=${secret://demo})", "http://127.0.0.1/my(demo)%20v2?token=${secret://demo}"));
    }

    #[test]
    fn credential_links_resolve_at_use_and_refuse_active_schemes_and_userinfo() {
        let href = "http://127.0.0.1:3082/?token=${secret://demo}";
        assert_eq!(resolved_link(href, |s| Ok(s.replace("${secret://demo}", "fixture-token"))).unwrap(),
            "http://127.0.0.1:3082/?token=fixture-token");
        for bad in ["javascript:alert(1)", "file:///C:/secret", "https://user:password@example.com/", "https://example.com/\r\nX: a"] {
            assert!(resolved_link(bad, |s| Ok(s.into())).is_err());
        }
        let error = resolved_link(href, |_| Err("secret reference is unavailable".into())).unwrap_err();
        assert_eq!(error, "secret reference is unavailable");
    }

    #[test]
    fn a_credential_reference_resolves_only_toward_this_machine() {
        // Every loopback spelling is accepted; the default stands in for an absent vault name.
        for local in ["http://127.0.0.1:3082/", "https://localhost/app", "http://[::1]:8080/", "http://127.1.2.3/"] {
            let href = format!("{local}?token=${{secret://progress-local-fixture-absent:ok}}");
            assert_eq!(resolve_entry_href(&href).unwrap(), format!("{local}?token=ok"), "{local}");
        }
        // Off the machine, or a host that only looks local, is refused before the vault is read.
        for remote in [
            "https://example.com/?k=${secret://progress-remote-fixture-absent:value}",
            "http://127.0.0.1.example.com/?k=${secret://progress-remote-fixture-absent:value}",
            "http://localhost.example.com/?k=${secret://progress-remote-fixture-absent:value}",
            "http://10.0.0.5:3082/?k=${ENV_THAT_IS_NOT_SET}",
        ] {
            let (code, message) = resolve_entry_href(remote).unwrap_err();
            assert_eq!(code, "progress.linkNotLocal", "{remote}");
            assert!(!message.contains("value"), "{message}");
        }
        // A link with no reference carries no credential and may go anywhere.
        assert_eq!(resolve_entry_href("https://example.com/docs?x=1").unwrap(), "https://example.com/docs?x=1");
        // A misplaced reference keeps its own reason.
        assert_eq!(resolve_entry_href("http://${secret://progress-host-fixture:h}/?a=1").unwrap_err().0, "progress.linkUnavailable");
    }

    #[test]
    fn markdown_destinations_keep_unicode_paths_entities_and_query_boundaries() {
        assert!(contains_entry("[Demo](http://127.0.0.1/中文?x=1&amp;token=${secret://demo})",
            "http://127.0.0.1/%E4%B8%AD%E6%96%87?x=1&token=${secret://demo}"));
        assert!(resolve_entry_href("http://example/#/login?token=${secret://fixture:demo}").is_err());
    }
}
