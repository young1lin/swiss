# Routes, the command line and the pages

Part 04 of [§llm](README.md), chapter 0013 of the [swiss specification](../../SPEC.md).

## §llm.api — `/api/llm`

Inside the loopback guard, behind the admin session, JSON in and out; bodies are strict
(unknown fields refused); a stopped plugin answers 503. The row is saved through the host's
`PUT /api/plugins/llm/config`, never here.

- `GET status` → `{serving, providers, embedding, agents, telemetry, catalog, defaultPrompts}`:
  each provider as the row holds it (the key as its reference, its `models` with every kind
  and detail filled: `name`, `contextWindow` and `maxOutput` null when unstated, `image` and
  `thinking` their defaults) and the `url` its chat posts to; the embedding block in force with its defaults,
  `remote` and `fingerprint`; each agent with its resolved model, its limits, `systemPrompt`
  and `systemPromptDefault` (what goes ahead of it, alone when it is unset; null on a CLI), `tools` as
  written and `toolsInForce`, a builtin agent's `secrets` as written and `secretsInForce` (the
  stored names it reaches now), a swiss-assistant agent's `autoApprove`, and `reports` - `swiss`, `child` or `off` - and, for a spawned
  runtime, its `program` (or `programError` when the binary is not found); the exporter's
  counters; every runtime's tool catalog (`{name, summary}`, a db tool with `on`, the
  connection kind it serves: `sql`, `mongo`, `redis`) and default prompt.
- `GET tools?runtime&tool&kind?&agent?&cwd?` → `{ok, definitions}`: on-demand inspection of
  the execution toolbox, with each `{context, name, description, parameters}` taken from the
  same `Toolbox::specs()` and `agent::intentioned` used by the loop. DB variants name their
  connection kind; builtin variants distinguish interactive work, memory tasks and leads.
  The interactive shell uses its actual platform name and the selected test directory (home
  before one is selected); a saved agent supplies its secret-grant flag, never secret values.
  CLI-owned schemas are unavailable, never reconstructed from summaries.
- `POST providers/test` `{provider, model?, prompt?}` - one prompt to a saved provider,
  unreported (a provider is no agent), `model` one of its chat models (absent, the first) →
  `{ok, model, text | error, ms}`.
- `POST providers/models` `{provider}` - the saved provider's own listing (§llm.providers) →
  `{ok, url, models: [{id, kind}] | error, ms}`; nothing is written.
- `POST embedding/test` `{text?}` - one vector from the saved block → `{ok, model, dims, ms}`, or
  `ok: false` with why (a width other than the one asked for is a failure).
- `POST agents/test` `{agent, prompt?, tools?, cwd?}` - a builtin or chat agent answers one prompt through the
  (a db agent is refused here and on the stream: it is asked on the Data page, §data.agent; a swiss-assistant agent is refused the same way, §llm.assistant)
  session a real run gets (consumer `llm.test`), so with telemetry on it proves the whole path
  to the collector (`session` names the run to look for); a spawned runtime runs `<program>
  --version` and resolves its env (the names come back, never values).
- `POST agents/test/stream` `{agent, prompt?, runId?, tools?, cwd?}` - the same Test as a stream of
  server-sent events: the first event is `run` (`{runId, …}`), sent as soon as the run
  exists so the panel can offer Cancel; without `runId` a new conversation run starts, with
  it the prompt is that run's next user turn; the stream ends with a `done` event carrying
  the run's id. The outward event queue holds at most 32 queued loop events — a bound of
  this channel, independent of parser style, which the awaited provider sink applies to
  every native asking path, the genai fallback included; the raw byte and frame caps are
  the OpenAI transport's alone. A client disconnect cancels; no clock does (§llm.agents).
  A `steer` event (`{id, text}`)
  says the loop took words the reader queued: they went in as a user turn after a tool
  round's answers, before the next ask, and are filed as that run's user turn. A `usage`
  event (`{bytes, cap, system, tools, tokensIn, tokensCacheRead, tokensCacheWrite, tokensOut,
  ms, ttftMs?}`) closes each model round: the request's bytes as sent against the agent's
  budget (`maxContextKiB`), the system prompt's and the tool definitions' share of them,
  what the provider counted for the round - input never read from its cache, read from it,
  written to it, output - how long the round took and, when the stream said, how long its
  first output took. A `toolResult` event (`{name, ok, text, ms}`) carries how long the
  tool ran (`words_sent_mid_run_go_in_after_the_tool_answers`). Tool arguments, tool results
  and the final answer carry the same complete text as the recorded dialogue; streaming adds
  no separate preview limit. Tool-specific limits and the secret mask still apply before filing.
- `POST agents/test/cancel` `{runId}` → `{ok: true, cancelled}` - stops the in-flight
  stream; the run and the turns already filed stay filed.
- `POST agents/test/steer` `{runId, id, text}` → `{ok: true, queued: true}` - words for a
  stream in flight: the run's inbox (16 at most, else 409 `full`; `id` the client's, at most
  64 characters; `text` the Test prompt's cap) holds them until the loop's next round, which
  takes them all in order - only a round that follows a tool round takes any, so nothing is
  taken without a model ask after it. The inbox closes when the loop returns, before `done`:
  a run not streaming, or one that has ended, is 409 `idle` (send it as the next turn), and
  whatever the closing round never reached is dropped there. Every `steer` event precedes
  `done` on the one stream, so a client counts an id with no `steer` event by `done` as
  unread. `POST agents/test/steer/withdraw` `{runId, id}` → `{ok: true, withdrawn}` takes
  one back while it waits (false once taken or unknown).
- `POST agents/run/stream` `{agent?, prompt, cwd, write?, tools?, label?}` - one task for a
  builtin agent with nobody at the panel (§llm.cli), streamed in the Test's frames and filed
  under task `agent.run`, the label (else the prompt's first line) as subject. read, glob and
  grep reach `cwd` (under home); write and edit only the `write` directories (inside `cwd`),
  never a dot-named entry below one, and are not offered without one. No `agent` is the newest
  builtin; a DB or spawned agent is a 400. `continue`, `yes`, `allow` and `human` do not
  belong on a builtin run. `agents/test/cancel` stops it by run id; no clock or budget
  does (`a_run_streams_its_steps_changes_only_the_write_directories_and_files_in_history`).
- `POST agents/run/stream` with an assistant agent takes `{agent, prompt, label?, continue?,
  yes?, allow?, human?}` and refuses `cwd`, `write` and `tools`. It opens an
  `assistant.run` conversation, the label (else the prompt's first line) as subject.
  `continue` true rejoins that scope's open conversation, and needs a `label` (400
  without one: the prompt's first line would name a new scope). `yes` is `["operate"]`. `allow`
  names `configure` and `exec`. `human` false denies a call the policy does not cover at
  once, the note `no human to approve: rerun with --yes operate or --allow configure,exec`,
  and the `done` frame lists those calls as `needsHuman`. One assistant streams at a time
  (409 `busy`). `agents/test/cancel` stops it and settles a parked call as cancelled
  (`a_headless_assistant_run_denies_an_uncovered_call_and_lists_it`).
- `POST assistant/calls/{id}` `{decision: "approve" | "deny", note?, remember?: "operate"}` —
  the surface's answer to a parked call (§llm.assistant). `remember` is only `operate`, and
  only on an approval. A call that is not parked is 409 `idle`. A page call takes
  `{decision: "result", result}` or `{decision: "error", error, code?, actions?}`, 16 KiB at
  most (400 past it). `result`, `error`, `code` and `actions` on any other decision are 400
  `args.invalid`.
- `POST assistant/stream` `{agent, prompt, runId?, page?, provider?, model?, effort?, access?}`
  is the window's send. It opens under task `assistant`, one conversation per agent, beside
  the CLI's `assistant.run`. The stream carries the Test's frames plus `approve`, `secret`,
  `page` and `db`. One assistant streams at a time (409 `busy`), the same seat as the CLI.
  `GET assistant/conversation?agent` → `{ok, runId}`. `GET assistant/conversations?agent&page`
  is the history page. `GET assistant/context?agent&runId` → `{ok, bytes, cap, system, tools,
  toolsCurrent, missing, off, changed}`. `POST assistant/reopen` and
  `POST assistant/compact` follow the Data agent's shapes without a connection.
  Assistant prompts, messages posted to `agents/test/steer` and a compact request's
  `focus` each refuse credential spans with 400 `prompt.secret`
  (`the_window_keeps_its_own_conversation`).
- `POST db/stream` `{agent, conn, prompt, runId?, schema?, rowLimit?, provider?, model?,
  effort?, writes?, consoleStore?}` - one send of the Data
  agent's conversation on a MySQL, PostgreSQL, MongoDB or Redis connection (§data.agent), a
  db agent only (§llm.agents): the Test stream's frames plus `db` for each statement or
  command the agent runs (`{kind: "run", sql, db?, reply | error, wrote?}`, the whole result;
  `wrote` a write committed in auto mode, its reply carrying `affectedRows` and `insertId`) or
  stages (`{kind: "stage", sql, db?, held?}`, `held` why an auto write did not run) - `sql` the statement, the MongoDB command document's
  JSON (with `db`, the database it ran on) or the Redis line; a MongoDB reply is `{reply,
  more?, limitApplied?, elapsedMs}`, a Redis one `{reply, elapsedMs}`. `schema` is the
  schema, or on MongoDB the database, in view. It opens under
  the db runtime's prompt, the agent's own after it, and the connection's snapshot, files under task `data.agent` with the
  connection as subject, and holds one stream per agent and connection (409 `busy`); a run
  id of another scope is 409 `gone`, a fresh send beside an open run 409 `open-run-exists`.
  `agents/test/cancel` stops it by run id. `GET db/conversation?agent&conn` → `{ok, runId}`
  - that connection's open conversation, null when none. `GET db/context?agent&conn&runId`
  → `{ok, bytes, cap, system, tools}` - how full that conversation's next request starts:
  the system it opened under, the connection kind's tool definitions and the dialogue it
  replays (nothing for a run that cannot go on), in bytes against the agent's budget; 400
  for an invalid `runId`. Without one, only the base prompt and tools are weighed, with no
  database or model I/O. `inspect=true` also returns `systemPrompt` (the exact saved opening
  when available, including connection and memory context) and `snapshotPending` (true before
  that opening is saved); inspection never rebuilds the snapshot. `promptChanged` compares the
  recorded base with the latest default and agent prompts, returned as `latestSystemPrompt`
  only when different. `toolsChanged` compares the last sealed request's complete canonical
  tool definitions with the current definitions (null when no readable baseline exists).
  Differences never disable Send or Continue; the latest prompt is available in a closed
  comparison fold. `provider`, `model` and `effort` are the pane's pick (§data.agent
  Model and effort), each absent the agent's own; another provider clears the agent's model
  to that provider's default. An unknown provider, a model the provider does not list as a
  chat model, or another effort is a 400. A send that names a provider or model on a run
  moves the conversation to them before the guards (`retarget_conversation`). `writes` is the
  pane's switch on a SQL connection (§data.agent Writes): `stage`, the default, or `auto`;
  another word, or `auto` on a MongoDB or Redis connection, is a 400. `consoleStore` true,
  once the page has read the console store, makes the tools reload and save those records
  (§data.agent); absent or false, the send's `consoleTabs` snapshot is what the tools read.
- `GET db/consoles?conn=` → `{consoles}` — that connection's server-owned consoles
  (§data.agent). `POST db/consoles` `{conn, console, mode?}` saves one: `mode` is `auto`
  (absent), `create` or `update`, then a revision compare-and-swap; a conflict is 409 and the
  body says which. `DELETE db/consoles?conn=&id=&revision=` removes one record when the
  revision matches (409 when it has moved; `{removed: false}` when the id is already gone).
  `DELETE db/consoles?conn=&closed=true` removes only the closed records and answers
  `{cleared}`; open consoles stay.
- `GET db/conversations?agent&conn&page` → `{ok, runs, page, pageSize, more}` - that
  connection's conversations with the agent, newest first, 20 to a page, open, closed and
  failed alike, in the history's run shape. `POST db/reopen` `{agent, conn, runId,
  provider?, model?, effort?}` →
  `{ok, runId}` carries a closed one on: the open one closes and `runId` reopens
  (§llm.history); 409 `busy` while a send works the connection, `gone` for a run that
  cannot go on; prompt and tool updates do not prevent reopening. A pick moves the reopened run to
  it, and a refusal puts its row back. `POST db/compact` `{agent, conn, runId, focus?,
  provider?, model?, effort?}` (`focus` at most 2 000 characters) compacts the open conversation
  (§llm.agents Compaction) as events: `run` `{runId: the new conversation, from,
  compacting: true}`, the checkpoint's thinking and deltas, `final`, then `done` `{ok,
  compacted, runId, from}` - `runId` the conversation open after it: the new one, the old
  one again on a failure, null when that could not reopen. `agents/test/cancel` stops it by
  the new run id, and the old one reopens.
- `GET db/memory?conn` → `{ok, dir, notes: [{name, description, updated, chars}]}` - the
  connection's memory (§data.agent Memory), its notes by name and the folder they live in.
  `GET db/memory/note?conn&name` → the note's head and its `body`; 400 for a name the
  connection keeps no note under. `POST db/memory/save` `{conn, name, description, body}` →
  `{ok, name, replaced}` saves one as the agent's `save_memory` does (the name as its slug,
  400 past a bound); `POST db/memory/delete` `{conn, name}` → `{ok, deleted}`. On `db/stream`
  a save or delete of the agent's is a `db` frame `{kind: "memory", op: "saved" | "deleted",
  name}`.
- `POST history/runs/{id}/close` - a neutral reset: the open conversation closes so the
  next Test starts fresh, and the closed run and its audit are retained, nothing deleted.
  Whether an open conversation exists is asked of the EXISTING list route - `GET
  history/runs?agent=<name>&open=true&page=0&pageSize=1`, the same envelope; there is
  deliberately no `test/open` route.
- `POST telemetry/test` - one **empty** export to the saved collector: every OTLP collector
  accepts it and none stores it, so it proves the endpoint, the wire and the headers without
  writing a row anywhere → `{ok, protocol, endpoint, ms | error}`.
- `GET history/calls` `?page&pageSize&kind&q` - one newest-first page of the §llm.history
  calls (kind `chat`/`embedding`, a contains-search over provider, model and agent the SERVER
  runs) → `{calls, page, pageSize, more}`; every call row, here and in the run-scoped listing
  below, carries `runId` - the stored `call.run_id` itself, a PRESENT key that is JSON null
  exactly when the call has no run linkage (a legacy backfilled call may carry one); `GET
  history/calls/{id}/body` - one body in full; `GET history/runs` `?page&pageSize&agent&open`
  (the agent's newest open conversation without a task is where the Test dialogue
  resumes; a run with one is another surface's, §data.agent) and `GET
  history/runs/{id}/turns` - the conversations; `GET history/runs/{id}/calls` - the provider
  calls inside one run as `{calls}` alone, newest last so they read in dialogue order, no
  paging envelope; `GET history/turns/{runId}/{seq}/body` - one turn in full. Flush-then-read;
  a store that is
  not open is the honest 503, a missing row a 404 and a failed read a 500, never an invented
  empty list. The body twins say gone only when the row EXISTS and its chain will not open -
  an opened-but-empty body (the all-tool-calls turn) answers empty, not gone.

A builtin Test offers every tool in its runtime catalog, narrowed by the saved agent and
optionally by the request’s `tools` list (including `[]`); duplicate, unknown or agent-disabled
names refuse before any provider ask. `cwd` selects a real directory inside the user’s home,
relative to it or absolute, defaulting to the home. File tools stay inside this directory,
never following a path out of it and refusing credential files: `write {path, content}`
creates or replaces a whole file (≤ 1 MiB, missing directories made); `edit {path, old_string,
new_string, replace_all?}` replaces an exact string that occurs once, or every occurrence,
in a UTF-8 file ≤ 4 MiB, keeping CRLF line ends; `glob {pattern, path?}` lists matching files
newest first (≤ 500) and `grep {pattern, path?, glob?, output_mode?, ignore_case?, context?,
head_limit?}` searches contents by regular expression - files (the default), lines or counts -
skipping binary and oversized files and redacting secret-shaped text; both skip `.git`,
`node_modules`, `target` and like trees unless the pattern names them, and stop at a walk
budget, saying so (`write_creates_or_replaces_a_pinned_file_and_never_a_credential`,
`edit_replaces_a_unique_string_or_every_one_and_keeps_crlf`,
`glob_finds_files_newest_first_and_skips_dependency_trees`,
`grep_lists_shows_and_counts_matches_skipping_what_it_must`);
interactive `bash` executes real shell commands, including pipelines, redirection and `git -C`:
Bash on macOS and Linux; on Windows PowerShell - pwsh 7 when installed, else the built-in
Windows PowerShell 5.1 - never Git Bash or the WSL launcher, so the tool works on a bare Windows.
There the model meets it as `powershell`, told the edition (5.1 has no `&&`/`||`) and the
idioms that replace Bash habits; `bash` stays the selection key (agent config, the picker,
`tools`), and a call named `bash` is refused rather than reaching memory's read-only Git. Each
call is `-NoLogo -NoProfile -NonInteractive -Command` (no -EncodedCommand or -ExecutionPolicy,
which antivirus heuristics flag) with a prelude - UTF-8 output, no progress bars or ANSI colour -
and a trailer that exits with the last native exit code where PowerShell would say 1, as Bash's
`-c` does. It accepts `command`, optional `description`,
`workdir` (or `cwd`, mutually exclusive), `timeoutMs` (default 120000, range 1–7200000),
and `run_in_background`. A per-call directory may be absolute or relative to the test directory.
The deadline kills the process tree in either mode. Background execution requires selected
`job_output` and returns a `job_id`; `job_output {job_id,cursor?,timeoutMs?}` reads bounded
incremental output (wait 0–30000 ms), and `job_kill {job_id}` cancels and reaps the tree.
Jobs use the host coordinator and supervisor through the LLM action `llm.test.shell`, belong
to their conversation, and survive sends until Stop, New/close, deadline or plugin shutdown.
A disconnected/canceled turn cancels its conversation's jobs; store-less requests use a unique
scope and release jobs when the request ends. No shell or polling worker starts at boot.
Automatic Memory tasks retain their separate read-only Git tool. The Test reuses the file, proposal
validation and delegation implementations: `sync` collects a test proposal without applying
it to project memory; `delegate` asks a real single-request worker on this agent’s model,
with no recursive tools.

A builtin Test conversation **opens with an environment snapshot** closing its system prompt
(`# Environment` after the agent's prompt, a blank line between): the working directory, the
Git repository it sits in and its branch (or detached commit), read from `.git` files, the
home directory, the platform, the shell and the tool that reaches it (when `bash` is taken),
today's date, and which agent, model and provider it is; then `# Tools`, what each taken tool
reaches - so the model never spends calls finding out. It is taken once, as the conversation
opens: a continuation replays the system it noted byte for byte, including after a default or
agent prompt update; tool updates apply to the next request without discarding the dialogue. When a later
send's directory is not the one the dialogue last told the model, that user turn closes with an
`<environment>` note naming the new one; a send from the same directory adds nothing. A chat
agent's Test asks under its prompt alone
(`a_continuation_replays_the_snapshot_its_dialogue_opened_with`,
`a_moved_directory_is_told_in_the_turn_and_a_kept_one_is_not`,
`a_streamed_conversation_opens_with_its_snapshot_and_replays_it`).

The Test sheet exposes every catalog tool as a checkbox, disabled
when excluded by the agent, and the directory under one settings disclosure. The Test sheet has
a bounded flex column: only its dialogue scrolls; the composer and action bar remain at the bottom
as streamed output grows or tool details expand. The UI gallery includes this conversation sheet.

A Test asks the **saved** row, never a body's endpoint: a request carries names, never URLs or
keys. A provider's refusal is the answer (`ok: false` and why, 200), not a failure of the route;
a name the row lacks is a 400 (`status_shows_the_row_with_references_and_how_agents_report`,
`tests_name_saved_entries_and_say_why_they_fail`, `the_telemetry_test_needs_a_block`).
The stream routes fail closed the same way: an agent, provider, model or system the row
does not resolve, a body that is gone, or a row over the byte bounds is a rejection
naming it, never a clipped answer.

## §llm.cli — `swiss agent`

```text
swiss agent run [--agent NAME] [--cwd DIR] [--write DIR]... [--tools a,b] [--label TEXT]
                [--prompt TEXT | --prompt-file FILE|-] [--json] [--quiet]
                [--continue] [--yes operate] [--allow configure,exec]
```

A script hands an agent a task (`agents/run/stream`) from `--prompt`, `--prompt-file` or
stdin. A builtin agent works over `--cwd` (else here). The CLI runs an assistant named
by `--agent` through the tool registry and omits the working directory unless one was
passed. It sends `human` false when there is no console (§host.cli: stderr must be a
terminal too). `--continue` rejoins that label's open conversation and needs `--label`. `--yes operate`
covers operate. `--allow` covers configure and exec. At a console, a parked call asks
`[y/N]` on the console (`CONIN$`, `/dev/tty`), not on stdin, and the CLI posts the decision
to `assistant/calls/{id}`. A decision that the gateway refuses or a secret write that fails
ends the CLI run with an error. Each step is a line on stderr, and a last one names the outcome,
time, turns and tokens; stdout gets the answer whole, or with
`--json` the outcome as one JSON line (`ok`, `text`, `cut`, `runId`, token counts, `error`,
and `needsHuman` when a call was denied for lack of a person). Exit 0 done, 1 failed or cut
short, 2 refused, 3 needed a human, 130 stopped. The first Ctrl-C cancels the run and waits
for its last frame, a second leaves; a killed CLI drops the stream, which cancels too
(`the_outcome_reads_as_a_line_and_an_exit_code`,
`a_cli_run_without_a_human_denies_and_lists_what_needed_one`).

## §llm.panel — The Providers, Embedding, Agents and History pages

Four `page` layouts under one rail seat (glyph `sparkles`). Providers, Agents and Embedding
re-read `/api/llm/status` on LLM.CONFIG; Agents also on LLM.TELEMETRY (the export counters)
and HOST.VAULT (`secretsInForce`). Embedding never replaces a form under the operator's
hands: with unsaved changes only the in-force card repaints. History re-reads its calls and
runs lists on LLM.HISTORY and patches them; an open run's dialogue still follows every 3 s
while it is live. The three editing pages read
`GET /api/llm/status` for what is in force and edit the **row** through the host's config API -
a fresh GET for the revision, the one block changed, the CAS PUT - so a default the status
filled in is never written back as if the operator had typed it. The History page edits nothing:
it reads the history routes below. A credential field is checked before
the PUT (a reference or nothing) and the server checks again.

- **Providers** (`#llm-providers`): one row per provider - its wire, base URL, key reference,
  how many chat and embedding models it lists and who uses it - opening in place to its
  endpoint (wire, base URL, key reference, proxy) and its models, one line each - the id, then
  its kind and what it states (name, window, output, image input, thinking) - the default (the
  first of each kind) marked; *Test* (a chat model picked from the list,
  one prompt, the answer and its time) and a ⋯ menu (edit, delete). The sheet edits the model
  list: a line per model - the id, its kind, the default's mark, *Details*, *Move up*, *Remove* -
  with a quiet line under it of what the model states, which *Details* opens into its fields
  (dsh's model catalog): *Display name*, and for a chat model *Context window* and *Max output
  tokens* (digits, or a number with K or M: `1M`, `256K`, `131072`; a stored count shows back
  as the same count), *Input types* (Text, always; Image) and *Thinking* (takes a thinking
  effort). A new line opens on its fields, and so does a line Save refuses (a count that reads
  as none, out of bounds, an output past the window). *Add model*; *Fill known details* gives
  every line whose id a preset lists what its vendor states, and *Discover*'s take brings it
  with a known id; *Discover* (a saved provider) lists what the endpoint serves that the sheet lacks, as
  checks with the guessed kind to confirm. A save that would leave the embedding block or an
  agent on a model the list dropped, or a default-taker with no model of its kind, is refused
  naming them, as the server would. *Add* offers presets, each named as the vendor writes itself, its key
  `${secret://<preset>}` (the key itself is the operator's to put in the vault) and its models
  the vendor's wire ids as of 2026-10, the everyday one first, each with what its vendor states
  (its pages and OpenRouter's catalog; a count nobody states stays unset - Doubao's window,
  Kimi's output - and Qwen3.8 Flash and MiniMax M3 take no effort):

  | Preset | Wire | Base URL | Chat models | Embedding |
  |---|---|---|---|---|
  | Ollama | OpenAI | `http://127.0.0.1:11434/v1` (no key) | `qwen3.5:4b` | `qwen3-embedding:0.6b` |
  | OpenAI | OpenAI | `https://api.openai.com/v1` | `gpt-6.1-terra`, `gpt-6-astra`, `gpt-6.1-sol`, `gpt-6-luna` | `text-embedding-3-small` |
  | Anthropic | Anthropic | `https://api.anthropic.com` | `claude-sonnet-5-5`, `claude-opus-5-5`, `claude-haiku-5-5`, `claude-fable-5-1` | - |
  | Gemini | OpenAI | `https://generativelanguage.googleapis.com/v1beta/openai` | `gemini-3.8-flash`, `gemini-4-argon` | `gemini-embedding-2` |
  | DeepSeek | OpenAI | `https://api.deepseek.com` | `deepseek-flash` (V4.1 Flash), `deepseek-v4-pro` | - |
  | GLM (Zhipu) | Anthropic | `https://open.bigmodel.cn/api/anthropic` | `glm-5.3-flash`, `glm-5.3` | - |
  | Kimi (Moonshot) | Anthropic | `https://api.moonshot.cn/anthropic` | `kimi-k3.1-pro`, `kimi-k3.1-pro-highspeed`, `kimi-k3` | - |
  | Qwen (Model Studio) | OpenAI | `https://dashscope.aliyuncs.com/compatible-mode/v1` | `qwen3.8-flash`, `qwen3.8-max` | `text-embedding-v4` |
  | MiniMax | Anthropic | `https://api.minimax.cn/anthropic` | `MiniMax-M3.1-Flash`, `MiniMax-M3` | - |
  | Doubao (Volcengine Ark) | OpenAI | `https://ark.cn-beijing.volces.com/api/v3` | `doubao-seed-2-1-lite-260915`, `doubao-seed-2-1-pro-260915` | - |
  | OpenRouter | OpenAI | `https://openrouter.ai/api/v1` | `deepseek/deepseek-v4.1-flash`, `moonshotai/kimi-k3.1-pro`, `z-ai/glm-5.3`, `qwen/qwen3.8-flash`, `minimax/minimax-m3`, `anthropic/claude-sonnet-5.5`, `openai/gpt-6.1-terra`, `google/gemini-3.8-flash` | `openai/text-embedding-3-small` |

  A Chinese vendor sits at its China mainland host, whose keys are not its international
  site's. Kimi and MiniMax take the Anthropic wire, which carries their signed thinking back
  between tool calls; DeepSeek the OpenAI wire, whose reasoning replay is verified on its host
  (§llm.providers). A name apart from a listed one only in case is taken, as the server would say. A provider the embedding block or an agent names cannot be
  deleted until those name another; the refusal names them. A remote endpoint says where text
  goes.
- **Embedding** (`#llm-embedding`): the form beside the block in force (model, width,
  fingerprint, whether text leaves the machine and for which host; above the form when the pane
  is narrow). The form is three sections - *Model* (provider: the openai-style entries, an
  anthropic one listed disabled, saying why; the model picked from its embedding models, the
  provider's default first; dimensions), *Retrieval* (the similarity floor, the two prefixes)
  and *Throughput* (batch, timeout) - with *Test* and *Save* at its foot. A pick the provider no
  longer lists shows as such and is refused. *Test* asks the saved block and refuses while the
  form holds an unsaved edit. Choosing off keeps the stored fields for later.
- **Agents** (`#llm-agents`): one row per agent - runtime, provider and model or program, the
  tools in force (a swiss-assistant agent's read *the modules' tools*: it has no catalog), and who reports its runs (swiss, the child, nobody) - opening in place to its
  setup (runtime, provider or program, model, limits), its system prompt in force (the
  runtime's default marked so with its own after it, or the CLI's own with the agent's appended) and every tool of its runtime, the ones it
  left out marked. System prompts start collapsed in create/edit sheets and expanded rows.
  Each tool's short summary expands, initially closed, to the model-facing name, complete
  description and parameter JSON Schema, including nested properties, descriptions, required
  fields and constraints. Definitions load only on expansion, via `GET tools`, and context
  variants are labelled; external CLI definitions say they are unavailable. A db agent's row has *Open Data* (the Data page) where the others have
  *Test*, and the Add sheet opens preset to the db runtime when the Data page sent the reader
  to make one; *Test* (a builtin runtime's dialogue streams and continues the open
  conversation until it is closed; once an open id is known, New closes it even while the
  dialogue is still loading, and a late retired restore cannot resurrect old turns or a
  dead id; starting any Ask retires the opening restore before its first frame and after
  completion, so late discovery cannot replace the conversation identity; the work streams
  in the order said - each round's thinking, then its words, then its tool asks, the words
  standing in the work as prose and the closing answer once below it; words render as the
  markdown they are while they stream (at most one render per 80 ms, a piece between two
  shown as it came at the end of the last block; a code block's Copy and a diagram wait for
  the whole answer), so the final never re-lays them out; thinking streams into
  its *Think* line (the brain, the first line, the whole thought one click away), live until
  the next frame and then its span, and work lines carry no role word above them; a turn's
  speaker is a mark, not a word: a person for the reader, a robot (in the accent) for the
  model, the localized word kept as the mark's name and tooltip, set in the column's margin
  (the robot left of the model's turns, the person right of the reader's bubble) so it takes
  no row of its own; model requests are labelled **steps** throughout live and restored work
  (Chinese: 步), matching the footer; **turns** still count user sends. The work fold's summary
  is one line - steps, tool calls (none said when
  none), tokens in / out, time - the same line a restored ask reads, counted live from each
  round's `usage` frame and the tool frames (a runtime that sends no usage gives the run's
  totals from `done`), a steer folding what came before on its own line, and the fold's
  chevron stays; while the model is silent -
  after an ask, after a round's last tool answers, after a steer - a quiet spinner line at the
  column's end counts the wait once it passes 3 s (a normal first token never flashes it) and,
  past 20 s, says Stop cancels the round; the model's next frame, Stop or the end takes it
  away; while a reply
  streams Ask is *Queue*: each queued message waits in a queue above the prompt box
  (`chatQueue`, §panel.ui) to be edited, deleted or steered - ↑ for one, Ctrl/Cmd+Enter for
  all - and a steered one posts to the run's inbox once the run frame names the run, paints as
  the reader's turn when its `steer` event arrives, the work before it folded, and Delete
  withdraws it; after a clean `done` the first queued message goes as the next ask on its own,
  one per turn, a steered one never read waiting first in line, while Stop, a failure or a lock
  leaves the queue to the reader and ↑ then sends one) and a ⋯ menu. The sheet shows
  only the runtime's own fields (a switch drops the others and keeps the timeout): builtin and
  chat pick one of the provider's chat models (the default named) and a thinking effort (the
  model's default first), every runtime a concurrency (the runtime's default as the placeholder);
  a builtin, chat or db agent's
  sheet shows the runtime's default read-only above the system prompt box inside the collapsed
  System prompt fold, which adds to it (a
  box that only repeats the default saves none); the tools are the
  runtime's catalog as checks, all checked unless the agent narrowed them; a builtin agent's
  *Secrets* takes its grant comma-separated (a name, `group:<group>`, `*`), its row showing the
  grant and how many stored names it reaches. A claude or pi
  agent's env is a name/value list that takes references only for credential names; *Report* is
  off and disabled for pi, saying why. The **Reporting** card under the list shows the exporter -
  protocol, endpoint, sent, queued and dropped, the last error - with *Set up* or *Edit*, *Test*
  (the empty export) and *Remove*; its sheet offers cc-otel's two listeners as presets (gRPC
  `http://127.0.0.1:4317`, HTTP `http://127.0.0.1:4318`), the protocol, the headers
  (references for credential names), the service name and whether prompt text is sent.

- **History** (`#llm-history`, order 88): the §llm.history record, read-only - *Calls*
  (every provider round trip, chat and embedding, newest first: who asked, the model, ok or
  failed, the tokens, the time; a kind filter and a contains-search the server runs; a row
  opens in a sheet with the meta and the sealed body) and *Conversations* (every run: the
  agent, the runtime, the turns, the outcome; a row opens the dialogue turn by turn, each
  turn's full text one expand away). A provider call opened from a conversation uses a
  stacked sheet: Close, Escape and the backdrop return to the existing conversation with
  its scroll, disclosures and focus preserved, without fetching it again. A store that is
  not open is the honest 503 with a Retry.

Every visible string goes through `tr()` in both locales (§panel.i18n); the page suites are
`test/admin-llm.test.ts` and `test/admin-llm-history.test.ts`.

## §llm.roadmap — Not built yet

Deliberately not invented - each is a decision to defer, not an omission: agent **goals**,
provider **preset catalogs** beyond the panel's three Add offers, context **compaction** of
the Agents Test's conversations (the Data page's is built, §llm.agents Compaction), and **native opaque signatures** for spawned agents' messages. The
provider-safety fix has its parser decided: `sse-stream` 0.2.6, a direct dependency of
swiss-llm (human-approved). `eventsource` 0.2.3 was rejected — a verified BOM panic — and
genai's own source is not reused here; swiss's wrapper owns the bounds, the EOF and the
framed `done`, over a strict parser that is not WHATWG-lenient. The fix is built on
that choice: the bounded raw adapter owns the OpenAI stream's byte, frame and EOF
bounds and the framed `done`. No logging subscriber exists today (`RUST_LOG` is inert,
ADR-007), so no
key can leak through one; a guard for a hypothetical FUTURE logger was rejected as
speculation — any logger that does arrive owes this review a key-leak check.
