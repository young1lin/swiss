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

//! Plugin declarations: descriptors and page contributions. Declarative data only — no
//! behavior, so descriptors can be compared, logged and served as inventory verbatim.

use serde_json::{json, Value};

/// One page a plugin contributes to the shell (SPEC §panel.nav). The shell renders the inventory's
/// page list; it never learns a plugin by name. `path` is the in-panel hash route, `entry` the
/// ES module the shell dynamic-imports on first click.
#[derive(Clone, Debug)]
pub struct PageDescriptor {
    /// Stable page id — the shell's routing key ("mcps", "traffic", ...).
    pub id: String,
    /// The plugin that contributes the page.
    pub plugin_id: String,
    /// Nav label.
    pub label: String,
    /// Nav sort key. Registration order breaks ties; the inventory lists pages in
    /// registration order regardless of this value.
    pub order: i64,
    /// Hash route inside the panel ("#mcps").
    pub path: String,
    /// Module the shell lazy-loads ("/admin/js/views/mcps.js").
    pub entry: String,
    /// Whether the page appears in the sidebar (vs. a secondary view).
    pub sidebar: bool,
    /// How the shell frames the PAGE BODY (SPEC §panel.nav, as revised): "resource" (a
    /// master-detail page that owns the panel's sidebar), "page" (an ordinary content
    /// body) or "workspace" (a full-bleed, dense body - the terminal, the data
    /// explorer). Workspace changes body framing ONLY: the shell always draws its own
    /// chrome (rail and context bar) around it. Additive wire metadata: an older panel
    /// ignores it, and a newer panel reading an older gateway falls back to deriving it
    /// from sidebar (true = resource, false = page), so sidebar stays the compatibility
    /// contract.
    pub layout: &'static str,
}

impl PageDescriptor {
    /// The inventory wire shape — one JSON object, camelCase, absent-not-null.
    pub fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "pluginId": self.plugin_id,
            "label": self.label,
            "order": self.order,
            "path": self.path,
            "entry": self.entry,
            "sidebar": self.sidebar,
            "layout": self.layout,
        })
    }
}

/// How much a tool call may change (SPEC §host.tools). `page` is the runtime's own and is
/// not declared here. `secret` is declared only by `swiss_secret_request`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolEffect {
    /// Changes nothing. It may spend a model.
    Read,
    /// Moves a running state and persists nothing beyond that state.
    Operate,
    /// Writes a definition, a host-key trust or a skill.
    Configure,
    /// Runs something whose effects swiss cannot bound.
    Exec,
    /// Asks a human for a secret. The value never enters the tool's arguments or its answer.
    Secret,
}

impl ToolEffect {
    pub fn as_str(self) -> &'static str {
        match self {
            ToolEffect::Read => "read",
            ToolEffect::Operate => "operate",
            ToolEffect::Configure => "configure",
            ToolEffect::Exec => "exec",
            ToolEffect::Secret => "secret",
        }
    }
}

/// Where a call goes (SPEC §host.tools). The handler itself is not part of the declaration:
/// the running instance registers it and loses it at stop.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ToolBinding {
    /// An existing route. `{name}` in the path is argument `name`, percent-encoded.
    Route { method: String, path: String },
    /// A run submitted to the coordinator and awaited to its terminal state.
    Run { action: String },
    /// Registered through [`crate::host::scope::PluginScope::tool`] while the instance runs.
    Handler,
}

/// What a route's answer keeps (SPEC §host.tools). An empty `keep` keeps the whole answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolAnswer {
    /// JSON pointers retained from the route's body. Empty means the whole body.
    pub keep: Vec<String>,
    /// The byte ceiling. 16 KiB unless a declaration sets its own, never above 64 KiB.
    pub max_bytes: usize,
}

impl ToolAnswer {
    pub const DEFAULT_MAX_BYTES: usize = 16 * 1024;
    pub const MAX_MAX_BYTES: usize = 64 * 1024;
}

impl Default for ToolAnswer {
    fn default() -> Self {
        Self {
            keep: Vec::new(),
            max_bytes: Self::DEFAULT_MAX_BYTES,
        }
    }
}

/// One tool a plugin offers (SPEC §host.tools). Data only: the registry collects these at
/// registration, and the instance supplies a handler later if the binding asks for one.
#[derive(Clone, Debug)]
pub struct ToolDecl {
    /// `[a-z][a-z0-9_]{0,63}`, the owner's id and `_` first.
    pub name: String,
    pub effect: ToolEffect,
    /// A few English words. The panel's fallback when a locale key is missing.
    pub label: String,
    /// Model-facing English, static, at most 1024 characters.
    pub description: String,
    /// A JSON Schema object with `additionalProperties: false`. No `actor` property.
    pub schema: Value,
    pub binding: ToolBinding,
    pub answer: ToolAnswer,
}

/// The static declaration of one plugin (SPEC §host.lifecycle, contribution 1+5). Built by its factory
/// at registration and frozen there: descriptors describe what IS linked into this binary.
#[derive(Clone, Debug)]
pub struct PluginDescriptor {
    /// Stable instance id, also the config row key ("mcp", "tunnels", ...).
    pub id: String,
    /// Which built-in kind implements it. Same as `id` for every built-in of this build;
    /// distinct the day one kind serves several configured instances.
    pub kind: String,
    /// Human label for logs and future UI.
    pub label: String,
    pub version: String,
    pub config_schema_version: u32,
    /// Schema-lite metadata served by GET /api/plugins/{id}/config so a form can be built
    /// without the backend inventing a runtime for it (SPEC §host.config).
    pub config_schema: Value,
    /// Pages contributed, in contribution order.
    pub pages: Vec<PageDescriptor>,
    /// API path prefixes this plugin OWNS. The host boundary answers 503 on every one of them
    /// while the plugin is not serving, and lets them through the moment it is. Client paths
    /// that cannot be a static prefix (the one-segment MCP catch-all) are guarded by their
    /// handler instead — see `crate::host::api::client_path_guard`.
    pub routes: Vec<String>,
    /// Whether a config PUT reconciles by restarting the running instance. `false` means the
    /// config is read at start only: a PUT is validated, persisted and noted (the revision
    /// moves) but the instance is not bounced — honest for plugins whose runtime reads
    /// nothing from the row today.
    pub restart_on_config_change: bool,
    /// CAPABILITY names (not plugin ids) this plugin needs at run time to be fully
    /// functional (SPEC §host.seats). The inventory surfaces them with a met/unmet verdict so
    /// the panel can say "Data depends on connection-catalog, currently no provider" —
    /// a dependency stated as data, not discovered by reading another plugin's source.
    pub requires: Vec<String>,
    /// Tools the assistant may call (SPEC §host.tools). Empty for a plugin that offers none.
    /// Declarations stay listed while the plugin is off; handlers do not.
    pub tools: Vec<ToolDecl>,
}

/// The lifecycle of one plugin (SPEC §host.lifecycle). `Idle` is reserved for plugins that are enabled
/// but keep no eager instance until first use; the P1 built-ins all run straight to `Active`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PluginState {
    /// Config row says off. No instance exists.
    Disabled,
    /// Enabled, but nothing eager is running yet.
    Idle,
    /// A start is underway (single-flighted — one at a time per plugin).
    Starting,
    /// Serving. Routes pass the boundary.
    Active,
    /// A stop is underway; the instance is already out of the route slot.
    Stopping,
    /// Last start failed; `lastError` on the inventory row says why. A retry is one
    /// POST /api/plugins/{id}/enable away.
    Failed,
}

impl PluginState {
    pub fn as_str(&self) -> &'static str {
        match self {
            PluginState::Disabled => "disabled",
            PluginState::Idle => "idle",
            PluginState::Starting => "starting",
            PluginState::Active => "active",
            PluginState::Stopping => "stopping",
            PluginState::Failed => "failed",
        }
    }
}
