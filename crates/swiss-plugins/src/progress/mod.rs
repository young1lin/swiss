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

//! The progress plugin (SPEC §progress): what each agent's long task has done, is doing, and
//! is held up on, in one place every agent and the owner read.
//!
//! An agent starts a task from its plan (`swiss progress start --plan PLAN.md`), reports as it
//! goes (`swiss progress step`, `swiss progress report`), and another agent picks the task up
//! where the first one left it (`swiss progress resume`). The gateway keeps the record in
//! [store]; the page reads it through [api]. Nothing here runs or watches the work: a task
//! moves only when someone reports, and a task under way that stops reporting reads as quiet.
//!
//! The instance owns the [Store] and installs it in the [ProgressSlot] the routes read.

pub mod api;
pub mod commits;
pub mod handoff;
pub mod image;
pub mod plan;
pub mod store;

use std::path::PathBuf;
use std::sync::{Arc, RwLock};

use async_trait::async_trait;
use serde_json::{json, Value};

use swiss_host::host::descriptor::{PageDescriptor, PluginDescriptor};
use swiss_host::host::factory::{ApplyOutcome, PluginFactory, PluginInstance};
use swiss_host::host::scope::PluginScope;
use swiss_host::services::RuntimeServices;

pub use store::{ProgressError, Store};

/// The plugin id, also the config row key and the routes' owner.
pub const PLUGIN_ID: &str = "progress";

/// The seat the running instance's [Store] sits in. Built once at boot, handed to the factory
/// (which fills it) and to [api::mount] (which reads it).
pub struct ProgressSlot {
    store: RwLock<Option<Arc<Store>>>,
    link_opener: Option<LinkOpener>,
}

/// The composition's existing browser launcher; credentials never become an API answer.
pub type LinkOpener = Arc<dyn Fn(&str) -> Result<(), String> + Send + Sync>;

impl ProgressSlot {
    pub fn new() -> Arc<Self> {
        Arc::new(ProgressSlot { store: RwLock::new(None), link_opener: None })
    }

    pub fn with_link_opener(link_opener: LinkOpener) -> Arc<Self> {
        Arc::new(ProgressSlot { store: RwLock::new(None), link_opener: Some(link_opener) })
    }

    fn install(&self, store: Arc<Store>) {
        *self.store.write().unwrap_or_else(|e| e.into_inner()) = Some(store);
    }

    fn withdraw(&self) -> Option<Arc<Store>> {
        self.store.write().unwrap_or_else(|e| e.into_inner()).take()
    }

    /// The live store, or `None` while the plugin is not serving.
    pub fn current(&self) -> Option<Arc<Store>> {
        self.store.read().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

pub struct ProgressPlugin {
    services: Arc<RuntimeServices>,
    slot: Arc<ProgressSlot>,
    path: PathBuf,
}

impl ProgressPlugin {
    pub fn new(services: Arc<RuntimeServices>, slot: Arc<ProgressSlot>) -> Self {
        Self::at(services, slot, Store::default_path())
    }

    /// A plugin over the database at `path`: the tests' seam.
    pub fn at(services: Arc<RuntimeServices>, slot: Arc<ProgressSlot>, path: PathBuf) -> Self {
        ProgressPlugin { services, slot, path }
    }
}

/// The row holds nothing but the host's own `enabled`.
fn check(config: &Value) -> Result<(), String> {
    match config {
        Value::Null => Ok(()),
        Value::Object(obj) => match obj.keys().find(|k| k.as_str() != "enabled") {
            Some(key) => Err(format!("progress config has no {key:?} field")),
            None => Ok(()),
        },
        _ => Err("progress config must be an object".into()),
    }
}

#[async_trait]
impl PluginFactory for ProgressPlugin {
    fn descriptor(&self) -> PluginDescriptor {
        PluginDescriptor {
            id: PLUGIN_ID.into(),
            kind: "progress".into(),
            label: "Progress".into(),
            version: "0.1".into(),
            config_schema_version: 1,
            config_schema: json!({ "type": "object", "properties": {}, "additionalProperties": false }),
            // Before Lane (56) and Process (55)'s neighbours: what the agents are doing.
            pages: vec![PageDescriptor {
                id: "progress".into(),
                plugin_id: PLUGIN_ID.into(),
                label: "Progress".into(),
                order: 54,
                path: "#progress".into(),
                entry: "/admin/js/views/progress.js".into(),
                sidebar: false,
                // Two columns: the tasks by project beside the one picked (SPEC §progress.panel).
                layout: "workspace",
            }],
            routes: vec!["/api/progress".into()],
            restart_on_config_change: false,
            requires: Vec::new(),
            tools: crate::assistant_tools::progress_tools(),
        }
    }

    fn validate_config(&self, config: &Value) -> Result<(), String> {
        check(config)
    }

    async fn create(&self, config: &Value) -> Result<Arc<dyn PluginInstance>, String> {
        check(config)?;
        Ok(Arc::new(ProgressInstance {
            services: self.services.clone(),
            slot: self.slot.clone(),
            path: self.path.clone(),
        }))
    }
}

struct ProgressInstance {
    services: Arc<RuntimeServices>,
    slot: Arc<ProgressSlot>,
    path: PathBuf,
}

#[async_trait]
impl PluginInstance for ProgressInstance {
    async fn start(self: Arc<Self>, _scope: &mut PluginScope) -> Result<(), String> {
        // PROGRESS.TASK: one notice per committed write (SPEC §progress.panel).
        let bus = self.services.bus.clone();
        let notice: store::Notice = Arc::new(move || {
            swiss_host::notice::publish_at(
                &bus,
                swiss_bus::pb::v1::Module::Progress as u32,
                swiss_bus::pb::v1::ProgressSub::Task as u32,
                swiss_bus::pb::v1::ProgressTaskId::ProgressTaskChanged as u32,
            );
        });
        let store = Store::open(&self.path, Some(notice)).await.map_err(|err| err.to_string())?;
        self.slot.install(Arc::new(store));
        Ok(())
    }

    async fn stop(&self) {
        if let Some(store) = self.slot.withdraw() {
            store.close().await;
        }
    }

    async fn apply_config(&self, config: &Value) -> ApplyOutcome {
        match check(config) {
            Ok(()) => ApplyOutcome::Applied,
            Err(err) => ApplyOutcome::Failed(err),
        }
    }
}

#[cfg(test)]
mod tests;
