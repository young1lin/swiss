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

//! Plans the assistant has shown a human and not yet applied (SPEC §host.tools).
//!
//! A plan holds the fragment, its displayed diff and the saved state its edits depend on.
//! Apply checks that state again before writing. The store
//! keeps the 32 newest. A removal's preview is whatever the composition registered:
//! what would go, and what still points at it. Neither holds a secret value.

use std::collections::VecDeque;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use serde_json::Value;

/// How many plans this process remembers. A newer one drops the oldest.
pub const KEPT: usize = 32;

/// What apply says when the gateway is no longer the one the plan described.
pub use swiss_host::config_store::PLAN_CHANGED as CHANGED;

struct Plan {
    id: String,
    fragment: Value,
    diff: Value,
    basis: Value,
}

struct Stored {
    plans: VecDeque<Plan>,
    preview: Option<RemovePreview>,
}

/// What a removal would drop, computed by the composition before the call parks.
pub type RemovePreview = Arc<
    dyn Fn(Value) -> Pin<Box<dyn Future<Output = Value> + Send>> + Send + Sync,
>;

fn store() -> &'static Mutex<Stored> {
    static STORE: Mutex<Stored> = Mutex::new(Stored { plans: VecDeque::new(), preview: None });
    &STORE
}

fn lock() -> std::sync::MutexGuard<'static, Stored> {
    store().lock().unwrap_or_else(|err| err.into_inner())
}

fn push(plans: &mut VecDeque<Plan>, fragment: Value, diff: Value, basis: Value) -> String {
    let id = swiss_core::util::random_hex(8);
    if plans.len() == KEPT {
        plans.pop_front();
    }
    plans.push_back(Plan { id: id.clone(), fragment, diff, basis });
    id
}

/// Remember one plan and return its id. The oldest goes once [`KEPT`] are held.
pub fn remember(fragment: Value, diff: Value, basis: Value) -> String {
    let mut stored = lock();
    push(&mut stored.plans, fragment, diff, basis)
}

/// The fragment, its displayed diff and the write preconditions while this process holds the plan.
pub fn get(id: &str) -> Option<(Value, Value, Value)> {
    lock().plans.iter().find(|plan| plan.id == id).map(|plan| (plan.fragment.clone(), plan.diff.clone(), plan.basis.clone()))
}

/// The stored diff, for the approval frame.
pub fn diff_of(id: &str) -> Option<Value> {
    lock().plans.iter().find(|plan| plan.id == id).map(|plan| plan.diff.clone())
}

/// `None` when the fresh diff is the stored one. Otherwise the refusal sentence.
pub fn changed(stored: &Value, fresh: &Value) -> Option<&'static str> {
    (stored != fresh).then_some(CHANGED)
}

/// The composition's preview of a removal. Absent until it registers one.
pub fn set_preview(preview: RemovePreview) {
    lock().preview = Some(preview);
}

/// Drop the preview. Tests put one back to `None`.
pub fn clear_preview() {
    lock().preview = None;
}

/// The registered preview's answer, or nothing when the composition registered none.
pub async fn preview_remove(args: &Value) -> Option<Value> {
    let preview = lock().preview.clone();
    match preview {
        Some(preview) => Some(preview(args.clone()).await),
        None => None,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use super::*;
    use serde_json::json;

    #[test]
    fn a_plan_is_kept_until_thirty_two_newer_ones_replace_it() {
        let mut plans = VecDeque::new();
        let first = push(&mut plans, json!({"mcps": {"a": {}}}), json!(["first"]), json!({}));
        let mut newest = String::new();
        for n in 0..KEPT {
            newest = push(&mut plans, json!({ "n": n }), json!([n]), json!({}));
        }
        assert!(plans.iter().all(|plan| plan.id != first), "the oldest plan is gone");
        let kept = plans.iter().find(|plan| plan.id == newest).expect("the newest stays");
        assert_eq!(kept.fragment["n"], json!(KEPT - 1));
        assert_eq!(kept.diff, json!([KEPT - 1]));
        assert_eq!(plans.len(), KEPT);
    }

    #[test]
    fn an_apply_refuses_when_the_fresh_diff_differs() {
        let stored = json!([{"kind": "mcp", "name": "github", "status": "will-create"}]);
        assert!(changed(&stored, &stored).is_none());
        let fresh = json!([{"kind": "mcp", "name": "github", "status": "will-update"}]);
        assert_eq!(changed(&stored, &fresh), Some(CHANGED));
    }
}
