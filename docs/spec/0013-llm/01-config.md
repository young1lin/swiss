# The row and its endpoints

Part 01 of [§llm](README.md), chapter 0013 of the [swiss specification](../../SPEC.md).

## §llm.config — The row

One row, checked whole by `LlmConfig::parse` at validation, create and apply:
`{enabled?, providers?, embedding?, agents?, telemetry?}`; any other key is refused. The blocks
reference each other by **name** only - the embedding block and every provider-asking agent
name a provider - and every reference is checked here, so a row naming a provider it lacks is
refused at the PUT, never discovered by the first run. Names are 1..32 chars of `[a-z0-9-]`
starting with a letter or digit; a provider's may take capitals too (`[A-Za-z0-9-]`: `GLM`,
`DeepSeek`, `OpenRouter`), and two provider names apart only in case (`glm` and `GLM`) are
refused, since a model menu could not tell them apart. Every error names its place (`agents.distiller.provider …`)
and none quotes a credential. On top of the crate's check the composition runs memory's
secrets check (`swiss_memory::secrets::scan`) over every agent env value and telemetry header
value, so a pasted token under an innocent name is refused too, unquoted. Every block applies
in place: the state swaps the row and bumps its generation, no restart. The row travels
through the host's `GET|PUT /api/plugins/llm/config` (a GET for the revision, the CAS PUT);
`/api/llm` never writes it (`a_row_parses_into_its_four_blocks`,
`the_row_refuses_what_it_does_not_define_and_dangling_names`,
`names_urls_and_details_are_checked_once_for_every_block`,
`a_pasted_credential_is_refused_under_any_name`,
`a_row_applies_in_place_and_stop_takes_it_off_the_air`).

## §llm.providers — Named endpoints

`providers: {name: entry}`, at most 16. **Entry**: `style` (required) - `openai` (`POST
{baseUrl}/chat/completions`: OpenAI, Ollama, vLLM, DeepSeek, GLM's `/api/paas/v4`; the base
URL carries its own version segment) or `anthropic` (`POST {baseUrl}/v1/messages`: Anthropic,
GLM's `/api/anthropic`); `baseUrl` (required; http or https with a host and no credentials,
query or fragment, a trailing slash dropped); `apiKey` - a `${secret://name}` or `${ENV_VAR}`
reference only, refused as a literal without being echoed, absent for a keyless local server;
`models` - the models the endpoint serves, `[{id, kind, name, contextWindow, maxOutput, image,
thinking}]` (≤ 64; `id` ≤ 200 printable chars, each once; `kind` `chat`, the default, or
`embedding` - an anthropic-style entry lists chat models only, its wire has no embeddings; the
rest what the vendor states about the model, each optional: `name` (≤ 80 printable chars) what a
menu shows, the id when absent, and a chat model's alone - an embedding model carrying one is
refused - `contextWindow` (1024..100 000 000 tokens), `maxOutput` (256..100 000 000, never past
its `contextWindow`), `image` (it reads images beside text; false) and `thinking` (it takes a
thinking effort; true). A chat on a listed model asks at most its `maxOutput` - an agent's
`maxTokens` past it is cut to it, never refused - and one listed `thinking: false` is sent no
effort (**Effort** below); `a_model_states_its_window_output_image_and_thinking`); `proxy` (http, https or socks5, this provider only;
credentials in it only as references). Literal userinfo is checked independently of references
in other URL components: a path/query reference or a referenced username never excuses a literal
password. Invalid references are refused without echoing their contents.

**Models are picked, never typed.** Every consumer names a provider and one of its listed models
of the kind it needs - an agent a chat model, the embedding block an embedding model - or none,
and then gets the first listed model of that kind. A model the entry does not list, or lists
under the other kind, is refused with the ids it does list; a consumer that names none of a
provider listing no model of its kind is refused too. So the row never points at a model the
provider was not said to serve, and a model id changes in one place. **Discovery** asks a saved
provider for its own listing - `GET {endpoint}models` (`/v1/models` on the Anthropic wire, with
its version header), the answer's `data[].id`, at most 500, 20 s - and guesses each id's kind
from its name (`embed`, `bge*`, `minilm`, `gte-*`, `e5-*` on an openai-style entry): a guess the
panel prefills and the operator confirms, never written by itself.

The key resolves when a client is built and lives only in that value: never stored resolved,
never logged, and a reference that resolves to nothing is an error naming the reference. An
anthropic-style entry sends the key on both `x-api-key` (what Anthropic reads) and
`Authorization: Bearer` (the only header GLM's Anthropic endpoint accepts). Both wires are
swiss's own - the request body and the reading of the streamed answer (OpenAI's chunks,
Anthropic's named SSE events); genai's types carry the conversation (messages, tool calls,
usage). genai's Anthropic adapter speaks thinking only to the Claude models it lists, so an
Anthropic-compatible endpoint (GLM, Kimi, DeepSeek) could never be told an effort through it. A provider's error is scrubbed of the resolved key and clipped
before it is stored or shown. Token counts follow Claude's semantics wherever they are shown
or reported: input tokens exclude the cache, cache reads and cache creation counted apart
(`providers_parse_named_entries`, `providers_refuse_the_shape_mistakes`,
`a_consumer_picks_a_listed_model_of_its_kind`, `discover_reads_the_listing_and_guesses_the_kind`,
`ask_speaks_the_openai_wire`, `ask_speaks_the_anthropic_wire_with_both_key_headers`,
`a_refusal_names_the_status_and_never_the_key`, `tokens_take_the_cache_back_out_of_the_prompt`).

**Prompt caching.** Every Anthropic-style chat request defaults to top-level
`cache_control: {type: "ephemeral", ttl: "5m"}`: automatic caching follows the growing
conversation with a five-minute lifetime. OpenAI-style requests carry no Anthropic field.
This requests caching; actual eligibility, cache hits and usage are the endpoint's, and are
never inferred from the setting alone (`cache_context_defaults_to_five_minutes_on_the_anthropic_wire_only`).

**Effort.** An agent's `effort` (§llm.agents) rides each request. The OpenAI wire sends it as
`reasoning_effort`, and the answer's cap as `max_completion_tokens` to OpenAI's reasoning
models (`o1`, `o3`, `o4` and every `gpt-<N>` from 5 on, which refuse `max_tokens`) and as
`max_tokens` to every other model. The Anthropic wire sends `thinking: {type: "adaptive"}` with
`output_config: {effort}` - what GLM, Kimi and DeepSeek behind an Anthropic-compatible
endpoint and a Claude from the 4.6 generation read (GLM ignores `budget_tokens`) - and to an older Claude
`thinking: {type: "enabled", budget_tokens}` (low 1024, medium 8000, high and max 24 000, kept
under `max_tokens`; a ceiling too small to think in asks without thinking). No effort sends
neither: the model thinks as it does by default (GLM always does). A model its entry lists with
`thinking: false` (Qwen3.8 Flash, MiniMax M3: they refuse an effort) is sent none, whatever the
agent asks (`openai_preflight_normalizes_model_options_without_network`). A round's signed thinking
blocks are kept with the round (a `ThoughtSignature` part) and replayed first in its assistant
turn on the Anthropic wire, so a thinking model's tool turn keeps its signature chain; the
OpenAI wire drops them (`effort_maps_to_adaptive_thinking_except_on_an_older_claude`,
`budget_thinking_is_told_by_the_claude_generation`,
`payload_spells_turns_tools_and_signed_thinking_the_wire_way`,
`stream_reads_thinking_text_and_tool_calls_with_their_signature`,
`signed_thinking_rides_the_log_back_ahead_of_its_calls`).

**Thinking models keep their reasoning in the replay.** DeepSeek's official OpenAI-style
thinking mode, run with tools, requires the `reasoning_content` of every previous assistant
turn to ride back in the conversation — even turns that precede a later user message
(provider-verified). DSH's native signed thinking is likewise replayed across user turns
the target provider and model say it belongs, checked by provenance — what the gating
avoids is replaying a foreign opaque signature from some other provider. v1 gates this on
the exact official DeepSeek host with its currently verified model and tools; an explicit
capability for proxies and local aliases is deferred and unverified, with no UI knob.

## §llm.embedding — The embedding model

`embedding: {provider, model, dimensions?, batch?, timeoutMs?, queryPrefix?, documentPrefix?,
minSimilarity?}` - the one embedding model every consumer shares. Absent, or `provider:
"off"`: no semantic tier anywhere. `provider` names an **openai-style** entry - the wire is
OpenAI's `POST {baseUrl}/embeddings` (a hosted API, a relay, or a local server holding BGE-M3
or a MiniLM); an anthropic-style entry is refused, that wire has no embeddings - and the block
takes its base URL, key reference and proxy from it, so a local Ollama that chats and embeds is
configured once. `model` - one of the entry's embedding models; absent, its first (§llm.providers);
`dimensions` (1..8192, sent as the request's
`dimensions`); `batch` (1..256 texts per request, 16); `timeoutMs` (1000..120 000, 30 000);
`queryPrefix` / `documentPrefix` (≤ 200 chars, kept as typed, for E5-style models);
`minSimilarity` (0..1) - the least cosine that counts as close in meaning, query-time only;
absent, the consumer's default (memory's is 0.3, §memory.embedding).

`remote` says whether text leaves the machine: the endpoint's host is not loopback
(`localhost`, `127.*`, `[::1]`). The **fingerprint** a consumer keys its stored vectors by is
`openai:<model>:<dims>:ep-HASH`, plus `:doc-HASH` when a document prefix is set - `dims` the
requested width or `native`, each HASH 8 hex of a SHA-256 (of the base URL as parsed - scheme
and host lowercased, the default port and a trailing slash dropped - and of the prefix). The
provider's *name*, the proxy and the query prefix change no stored vector and are not part of
it: renaming a provider re-embeds nothing, moving its endpoint re-embeds once (ADR-032). The
client answers vectors in the provider's index order and scrubs the key from every error; what
a vector means - normalization, the width check, the floor - is the consumer's
(`a_block_resolves_its_provider_and_fills_defaults`, `a_block_refuses_what_it_cannot_embed_with`,
`the_fingerprint_names_the_endpoint_not_the_provider_name`, `answers_are_read_in_index_order`,
`the_client_posts_to_the_providers_embeddings_path`).
