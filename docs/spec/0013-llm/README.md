# §llm — The model hub: providers, embedding, agents

Chapter 0013 of the [swiss specification](../../SPEC.md).

One plugin holds every model the toolbox asks, configured once: **providers** (named
endpoints), the **embedding** model, **agents** (who executes a tool-using task) and the
**telemetry** that reports their runs. A consumer names what it needs - memory's semantic tier
follows the embedding block, a sync run names an agent - and never restates an endpoint or a
key. Nothing here runs on its own: the plugin applies a row and serves its routes, and a
consumer asks at the moment it needs a model.

**Crate.** `swiss-llm` owns the row's check, the chat client (genai's adapters over the tree's
one reqwest), the `/embeddings` client, the builtin agent loop and the OTLP exporter; it
depends on `swiss-core` and `swiss-host` only - no axum, no peer crate. The plugin wrapper
(`crates/swiss-plugins/src/llm.rs`) and the routes (`crates/swiss-plugins/src/llm_api.rs`) live in `swiss-plugins`. The
applied row is one shared `LlmState` the composition root hands to each consumer: a consumer
reads it when it asks, and one that caches something derived from it (memory's embedder)
watches its generation, which every apply, start and stop moves. While the plugin is not
serving the state holds no row - a consumer says the llm plugin is not running, never runs on
a stale one (`consumers_see_the_row_only_while_it_serves`).

**Descriptor.** Id and kind `llm`, label `LLM`, version `0.1`, config schema version 1; three
pages, each layout `page` - `llm-providers` (Providers, order 85), `llm-embedding` (Embedding,
86), `llm-agents` (Agents, 87) - after Memory's 80; the default rail seats every served group
up to the cap (§panel.nav), so LLM rides it without a pin; route `/api/llm`;
`restart_on_config_change: false`; no `requires`. The capability probe answers `llm` while the
plugin serves; `memory` declares `requires: ["llm"]`, which is a badge on the Plugins page and
never a refusal - notes, search, the MCP and the CLI work without it (§host.plugins).

**Parts.** The sections live in five files beside this one, in reading order:

1. [The row and its endpoints](01-config.md) — the checked row, named endpoints, the embedding model
2. [Agents](02-agents.md) — named agents, their runtimes, prompts and the tool loop
3. [Reporting and the record](03-records.md) — OTLP reporting of agent runs, the call and conversation record
4. [Routes, the command line and the pages](04-surfaces.md) — the /api/llm routes, swiss agent, the four pages, what is not built
5. [The assistant](05-assistant.md) — the swiss-assistant runtime, its frozen tool loop and approvals
