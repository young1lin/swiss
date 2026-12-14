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

//! Per-plugin supervised resources — the PluginScope of SPEC §host.lifecycle. A plugin may own any
//! number of tokio tasks, but never a DETACHED one: every task spawned through the scope is
//! tracked, hears the cancel signal, and is joined (then aborted) on shutdown. A stopped
//! plugin provably leaves nothing running, which is what "disable must really release" means
//! for background work.

use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::services::tools::{ToolHandler, ToolRegistry};

/// How long shutdown waits for each tracked task before aborting it. A task that misses this
/// window ignored the cancel signal — the abort is the host's promise that stop terminates,
/// not a suggestion.
const TASK_GRACE: Duration = Duration::from_secs(5);

pub struct PluginScope {
    plugin_id: String,
    /// Set to `true` when the host stops the plugin. Tasks `select!` on `changed()` of a
    /// `cancel_signal()` receiver and exit; no second cancellation mechanism is invented.
    cancel: tokio::sync::watch::Sender<bool>,
    tasks: Mutex<Vec<tokio::task::JoinHandle<()>>>,
    /// The process registry, when the host has one. Handler tools register into it and
    /// leave at shutdown (SPEC §host.tools).
    tools: Option<Arc<ToolRegistry>>,
    handlers: Vec<String>,
}

impl PluginScope {
    pub fn new(plugin_id: &str) -> Self {
        let (cancel, _) = tokio::sync::watch::channel(false);
        Self {
            plugin_id: plugin_id.to_string(),
            cancel,
            tasks: Mutex::new(Vec::new()),
            tools: None,
            handlers: Vec::new(),
        }
    }

    /// Attach the process registry before `start`, so the instance can register handlers.
    pub fn set_tools(&mut self, tools: Arc<ToolRegistry>) {
        self.tools = Some(tools);
    }

    /// Register the handler for a declared handler tool. The host drops it when this
    /// scope shuts down, which is the plugin's stop.
    pub fn tool(&mut self, name: &str, handler: ToolHandler) -> Result<(), String> {
        let Some(tools) = &self.tools else {
            return Err(format!(
                "plugin {} has no tool registry to register {name}",
                self.plugin_id
            ));
        };
        tools.set_handler(&self.plugin_id, name, handler)?;
        self.handlers.push(name.to_string());
        Ok(())
    }

    pub fn plugin_id(&self) -> &str {
        &self.plugin_id
    }

    /// A cloneable receiver for task loops: `select! { _ = rx.changed() => break, ... }`.
    pub fn cancel_signal(&self) -> tokio::sync::watch::Receiver<bool> {
        self.cancel.subscribe()
    }

    /// Whether shutdown has been requested — for checks between await points.
    pub fn cancelled(&self) -> bool {
        *self.cancel.borrow()
    }

    /// Track one background task. It runs to completion (or until cancelled); shutdown joins
    /// it and aborts it if it overstays the grace. A panicked task is just reaped — a plugin
    /// task must not take the host down (the one-failure-isolates rule).
    pub fn spawn(&self, fut: impl Future<Output = ()> + Send + 'static) {
        let handle = tokio::spawn(fut);
        if let Ok(mut tasks) = self.tasks.lock() {
            tasks.push(handle);
        }
    }

    /// Cancel, wait out the grace, and abort whatever is left. Consumes the scope: after
    /// this, nothing the plugin spawned through it can still be polled.
    pub async fn shutdown(self) {
        if let Some(tools) = &self.tools {
            tools.drop_handlers(&self.handlers);
        }
        let _ = self.cancel.send(true);
        let handles = self
            .tasks
            .lock()
            .map(|mut t| std::mem::take(&mut *t))
            .unwrap_or_default();
        for mut handle in handles {
            // JoinHandle is Unpin, so a `&mut` await works; the handle survives the timeout
            // and can still abort the task that ignored the signal.
            if tokio::time::timeout(TASK_GRACE, &mut handle).await.is_err() {
                handle.abort();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    #[tokio::test]
    async fn a_tracked_task_stops_when_the_scope_shuts_down() {
        let scope = PluginScope::new("test");
        let rx = scope.cancel_signal();
        let done = Arc::new(AtomicBool::new(false));
        let flag = done.clone();
        scope.spawn(async move {
            let mut rx = rx;
            loop {
                tokio::select! {
                    changed = rx.changed() => {
                        if changed.is_err() || *rx.borrow() {
                            flag.store(true, Ordering::SeqCst);
                            return;
                        }
                    }
                    _ = tokio::time::sleep(Duration::from_secs(60)) => {}
                }
            }
        });
        assert!(!scope.cancelled());
        scope.shutdown().await;
        assert!(
            done.load(Ordering::SeqCst),
            "the task observed the cancel signal"
        );
    }

    #[tokio::test]
    async fn a_panicked_task_does_not_break_shutdown() {
        // One plugin's task panicking must not take the shutdown (or the host) down: the
        // join result is deliberately ignored, and shutdown still terminates.
        let scope = PluginScope::new("panicky");
        scope.spawn(async {
            panic!("a plugin task died");
        });
        scope.spawn(async { /* finishes immediately */ });
        tokio::time::sleep(Duration::from_millis(20)).await; // let the panic land
        scope.shutdown().await;
    }
}
